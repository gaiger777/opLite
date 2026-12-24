//! 게스트 에이전트를 꺼진 Linux 디스크에 넣기(계획 96-8). 호스트는 파일의 종류([`InjectFile`])와 내용만 보내고, 놓을 자리는
//! 모두 여기 고정이다 — `packaging/guest-tools/linux/install.sh`의 `install_oga`와 같은 자리. 이미지는 믿을 수 없는 입력이라
//! 경로는 [`Root`]로만 연다: 조각마다 `O_NOFOLLOW`로 내려가고 심볼릭 링크는 루트 안에서 스스로 푼다(chroot와 같은 뜻).

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::path::Path;

use rustix::fs::{AtFlags, FileType, Mode, OFlags, XattrFlags};
use rustix::io::Errno;

use super::short;
use crate::proto::{AgentError, ErrorCode, InitSystem, InjectFile};

/// 경로 하나를 풀 때 따라가는 심볼릭 링크 수 상한(커널과 같음)
const MAX_LINKS: usize = 40;
/// `/etc/os-release`·`/etc/fstab`에서 읽는 상한
const MAX_TEXT_FILE: u64 = 256 << 10;
const SELINUX: &str = "security.selinux";
const AGENT: &str = "usr/local/sbin/orbivisor-agent";
const POLICY: &str = "etc/orbivisor-agent/policy.toml";
const UNIT: &str = "orbivisor-agent.service";
/// 첫 부팅에 `preset-all`을 도는 배포판(RHEL 계열은 `disable *`)이 우리 서비스를 끄지 않게
const PRESET: &[u8] = b"enable orbivisor-agent.service\n";

/// 넣은 결과
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Injected {
    /// `/etc/os-release`의 `PRETTY_NAME`(없으면 `ID`)
    pub os: String,
    pub init: InitSystem,
}

fn failed(what: &str, e: &io::Error) -> AgentError {
    AgentError::new(ErrorCode::Io, short(format!("{what}: {e}")))
}

fn refuse(msg: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::NotInjectable, short(msg.into()))
}

fn dir_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

/// 게스트 루트 디렉터리
pub struct Root {
    root: OwnedFd,
}

impl Root {
    pub fn open(dir: &Path) -> io::Result<Self> {
        let root = rustix::fs::open(dir, dir_flags(), Mode::empty())?;
        Ok(Root { root })
    }

    /// `path`(루트에서, 앞 `/` 없이)의 (부모 디렉터리, 마지막 이름). 링크는 마지막 조각까지 루트 안에서 푼다. `create`면 없는
    /// 가운데 디렉터리를 만든다(0755). 마지막 조각은 없어도 된다.
    fn locate(&self, path: &str, create: bool) -> io::Result<(OwnedFd, Vec<u8>)> {
        let split = |p: &[u8]| -> Vec<Vec<u8>> {
            p.split(|b| *b == b'/')
                .filter(|c| !c.is_empty() && *c != b".")
                .rev()
                .map(<[u8]>::to_vec)
                .collect()
        };
        let top = || rustix::fs::openat(&self.root, c".", dir_flags(), Mode::empty());
        // `..`는 쌓은 부모로 돌아간다(루트의 `..`는 루트).
        let mut dirs = vec![top()?];
        let mut todo = split(path.as_bytes());
        let mut links = 0;
        while let Some(name) = todo.pop() {
            if name == b".." {
                if dirs.len() > 1 {
                    dirs.pop();
                }
                continue;
            }
            let dir = dirs.last().expect("the root stays");
            let kind = match rustix::fs::statat(dir, &name[..], AtFlags::SYMLINK_NOFOLLOW) {
                Ok(st) => Some(FileType::from_raw_mode(st.st_mode as _)),
                Err(Errno::NOENT) => None,
                Err(e) => return Err(e.into()),
            };
            if kind == Some(FileType::Symlink) {
                links += 1;
                if links > MAX_LINKS {
                    return Err(Errno::LOOP.into());
                }
                let target = rustix::fs::readlinkat(dir, &name[..], Vec::new())?.into_bytes();
                if target.starts_with(b"/") {
                    dirs = vec![top()?];
                }
                todo.extend(split(&target));
                continue;
            }
            if todo.is_empty() {
                return Ok((dirs.pop().expect("the root stays"), name));
            }
            if kind.is_none() {
                if !create {
                    return Err(Errno::NOENT.into());
                }
                make_dir(dir, &name)?;
            }
            let next = rustix::fs::openat(dir, &name[..], dir_flags(), Mode::empty())?;
            dirs.push(next);
        }
        // 루트 자신을 가리킨다.
        Err(Errno::ISDIR.into())
    }

    fn kind(&self, path: &str) -> Option<FileType> {
        let (dir, name) = self.locate(path, false).ok()?;
        let st = rustix::fs::statat(&dir, &name[..], AtFlags::SYMLINK_NOFOLLOW).ok()?;
        Some(FileType::from_raw_mode(st.st_mode as _))
    }

    fn is_file(&self, path: &str) -> bool {
        self.kind(path) == Some(FileType::RegularFile)
    }

    fn is_dir(&self, path: &str) -> bool {
        self.kind(path) == Some(FileType::Directory)
    }

    /// 일반 파일의 앞 `max` 바이트
    fn read(&self, path: &str, max: u64) -> io::Result<Vec<u8>> {
        let (dir, name) = self.locate(path, false)?;
        // FIFO·장치에서 막히지 않게 O_NONBLOCK, 연 뒤 종류를 본다.
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let fd = rustix::fs::openat(&dir, &name[..], flags, Mode::empty())?;
        let st = rustix::fs::fstat(&fd)?;
        if FileType::from_raw_mode(st.st_mode as _) != FileType::RegularFile {
            return Err(Errno::INVAL.into());
        }
        let mut out = Vec::new();
        File::from(fd).take(max).read_to_end(&mut out)?;
        Ok(out)
    }

    fn text(&self, path: &str) -> io::Result<String> {
        Ok(String::from_utf8_lossy(&self.read(path, MAX_TEXT_FILE)?).into_owned())
    }

    fn mkdir(&self, path: &str) -> io::Result<()> {
        let (dir, name) = self.locate(path, true)?;
        match make_dir(&dir, &name) {
            Err(e) if e.raw_os_error() == Some(Errno::EXIST.raw_os_error()) => Ok(()),
            r => r,
        }
    }

    /// `path`의 (부모 디렉터리 — 없으면 만든다, 마지막 이름). 마지막 조각은 링크여도 풀지 않는다.
    fn parent<'a>(&self, path: &'a str) -> io::Result<(OwnedFd, &'a str)> {
        let (parent, name) = path.rsplit_once('/').expect("a path with a directory");
        self.mkdir(parent)?;
        let (dir, last) = self.locate(parent, false)?;
        let dir = rustix::fs::openat(&dir, &last[..], dir_flags(), Mode::empty())?;
        Ok((dir, name))
    }

    /// 파일을 원자적으로 놓는다(`.new` → rename). 있던 것은 바뀐다 — 링크면(`/dev/null`로 막은 유닛) 가리키는 곳이 아니라 링크가.
    fn put(&self, path: &str, data: &[u8], mode: u32) -> io::Result<()> {
        let (dir, name) = self.parent(path)?;
        let tmp = format!("{name}.new");
        let (name, tmp) = (name.as_bytes(), tmp.as_bytes());
        remove(&dir, tmp)?;
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let fd = rustix::fs::openat(&dir, tmp, flags, Mode::RUSR | Mode::WUSR)?;
        inherit_label(&dir, &fd)?;
        rustix::fs::fchmod(&fd, Mode::from_raw_mode(mode as _))?;
        let mut file = File::from(fd);
        file.write_all(data)?;
        file.sync_all()?;
        rustix::fs::renameat(&dir, tmp, &dir, name)?;
        Ok(())
    }

    /// 심볼릭 링크를 놓는다. 이미 무엇이 있으면 그대로 둔다(게스트가 켜 둔 것).
    fn link(&self, path: &str, target: &str) -> io::Result<()> {
        let (dir, name) = self.parent(path)?;
        match rustix::fs::symlinkat(target, &dir, name) {
            Ok(()) => label_link(&dir, name),
            Err(Errno::EXIST) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

fn remove(dir: &OwnedFd, name: &[u8]) -> io::Result<()> {
    match rustix::fs::unlinkat(dir, name, AtFlags::empty()) {
        Ok(()) | Err(Errno::NOENT) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn make_dir(parent: &OwnedFd, name: &[u8]) -> io::Result<()> {
    let mode = Mode::from_raw_mode(0o755);
    rustix::fs::mkdirat(parent, name, mode)?;
    let fd = rustix::fs::openat(parent, name, dir_flags(), Mode::empty())?;
    rustix::fs::fchmod(&fd, mode)?;
    inherit_label(parent, &fd)
}

/// 디렉터리의 SELinux 레이블(없으면 SELinux를 쓰지 않는 게스트)
fn label(dir: &OwnedFd) -> io::Result<Option<Vec<u8>>> {
    let mut buf = vec![0u8; 4096];
    match rustix::fs::fgetxattr(dir, SELINUX, &mut buf[..]) {
        Ok(n) => {
            buf.truncate(n);
            Ok(Some(buf))
        }
        #[cfg(target_os = "linux")]
        Err(Errno::NODATA | Errno::NOTSUP) => Ok(None),
        #[cfg(not(target_os = "linux"))]
        Err(_) => Ok(None),
        #[cfg(target_os = "linux")]
        Err(e) => Err(e.into()),
    }
}

/// 새 항목에 부모의 레이블을 준다 — 정책을 든 커널이 하는 것과 같다. 도우미 커널에는 정책이 없어 그대로 두면 `unlabeled_t`라
/// enforcing 게스트가 서비스를 돌리지 못한다.
fn inherit_label(parent: &OwnedFd, item: &OwnedFd) -> io::Result<()> {
    if let Some(l) = label(parent)? {
        rustix::fs::fsetxattr(item, SELINUX, &l, XattrFlags::empty())?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn label_link(dir: &OwnedFd, name: &str) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    if let Some(l) = label(dir)? {
        // 링크 자신에 다는 fd 호출이 없다: `/proc/self/fd`로 부모를 고정한다.
        let path = format!("/proc/self/fd/{}/{name}", dir.as_raw_fd());
        rustix::fs::lsetxattr(path, SELINUX, &l, XattrFlags::empty())?;
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn label_link(_: &OwnedFd, _: &str) -> io::Result<()> {
    Ok(())
}

/// Linux 시스템의 루트인지
pub fn is_system_root(root: &Root) -> bool {
    root.is_file("etc/os-release") && root.is_dir("usr")
}

/// `/etc/os-release`의 이름
fn os_name(text: &str) -> String {
    let get = |key: &str| {
        text.lines().find_map(|l| {
            let v = l.trim().strip_prefix(key)?.strip_prefix('=')?;
            let v = v.trim_matches(['"', '\'']);
            (!v.is_empty()).then(|| super::probe::clip(v))
        })
    };
    get("PRETTY_NAME")
        .or_else(|| get("ID"))
        .unwrap_or_else(|| "Linux".into())
}

/// fstab이 우리가 쓰는 자리를 다른 볼륨으로 덮으면 그 붙이는 자리
fn covering_mount(fstab: &str) -> Option<String> {
    fstab
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_whitespace().nth(1))
        .map(|m| m.trim_end_matches('/'))
        .find(|m| {
            matches!(
                *m,
                "/usr" | "/usr/local" | "/usr/local/sbin" | "/usr/local/bin" | "/etc"
            )
        })
        .map(Into::into)
}

/// ELF의 (비트 수 칸, 기계 번호 칸)
fn elf_machine(head: &[u8]) -> Option<(u8, [u8; 2])> {
    (head.len() >= 20 && head.starts_with(b"\x7fELF")).then(|| (head[4], [head[18], head[19]]))
}

fn detect_init(root: &Root) -> Option<InitSystem> {
    let any = |paths: &[&str]| paths.iter().any(|p| root.is_file(p));
    if any(&["usr/lib/systemd/systemd", "lib/systemd/systemd"]) {
        Some(InitSystem::Systemd)
    } else if any(&["sbin/openrc-run", "usr/sbin/openrc-run"]) {
        Some(InitSystem::Openrc)
    } else if root.is_dir("etc/init.d") && root.is_dir("etc/rc3.d") {
        Some(InitSystem::Sysv)
    } else {
        None
    }
}

/// 받은 파일들을 게스트 루트에 놓는다. 다시 해도 같다(정책 파일은 있으면 그대로 둔다).
pub fn inject(root: &Root, files: &HashMap<InjectFile, Vec<u8>>) -> Result<Injected, AgentError> {
    let need = |f: InjectFile| {
        files
            .get(&f)
            .map(Vec::as_slice)
            .ok_or_else(|| AgentError::new(ErrorCode::BadRequest, format!("{f:?} was not sent")))
    };
    let agent = need(InjectFile::Agent)?;
    let policy = need(InjectFile::Policy)?;
    let agent_machine = elf_machine(agent)
        .ok_or_else(|| AgentError::new(ErrorCode::BadRequest, "the agent is not an ELF binary"))?;

    // 1. 넣을 수 있는지 먼저 모두 본다(아직 쓰지 않음).
    let os = os_name(
        &root
            .text("etc/os-release")
            .map_err(|e| failed("cannot read /etc/os-release", &e))?,
    );
    match root.text("etc/fstab") {
        Ok(fstab) => {
            if let Some(m) = covering_mount(&fstab) {
                return Err(refuse(format!(
                    "{os} keeps {m} on a separate volume; install the agent inside the VM instead"
                )));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(failed("cannot read /etc/fstab", &e)),
    }
    if let Some(guest) = root
        .read("bin/sh", 64)
        .ok()
        .as_deref()
        .and_then(elf_machine)
        && guest != agent_machine
    {
        return Err(refuse(format!(
            "{os} is built for a different CPU architecture than this node's agent"
        )));
    }
    let init = detect_init(root).ok_or_else(|| {
        refuse(format!(
            "{os} uses an init system that is not supported (systemd, OpenRC and SysV init are)"
        ))
    })?;
    let service = need(match init {
        InitSystem::Systemd => InjectFile::SystemdUnit,
        InitSystem::Openrc => InjectFile::OpenrcScript,
        InitSystem::Sysv => InjectFile::SysvScript,
    })?;

    // 2. 쓴다. 서비스를 켜는 링크가 맨 나중이다.
    let write = || -> io::Result<()> {
        for d in ["hooks.d/pre-freeze", "hooks.d/post-thaw", "health.d"] {
            root.mkdir(&format!("etc/orbivisor-agent/{d}"))?;
        }
        root.put(AGENT, agent, 0o755)?;
        if root.kind(POLICY).is_none() {
            root.put(POLICY, policy, 0o644)?;
        }
        match init {
            InitSystem::Systemd => {
                let unit = format!("etc/systemd/system/{UNIT}");
                root.put(&unit, service, 0o644)?;
                root.put(
                    "etc/systemd/system-preset/80-orbivisor-agent.preset",
                    PRESET,
                    0o644,
                )?;
                root.link(
                    &format!("etc/systemd/system/multi-user.target.wants/{UNIT}"),
                    &format!("/{unit}"),
                )
            }
            InitSystem::Openrc => {
                root.put("etc/init.d/orbivisor-agent", service, 0o755)?;
                root.link(
                    "etc/runlevels/default/orbivisor-agent",
                    "/etc/init.d/orbivisor-agent",
                )
            }
            InitSystem::Sysv => {
                root.put("etc/init.d/orbivisor-agent", service, 0o755)?;
                for (levels, prefix) in [("016", "K01"), ("2345", "S99")] {
                    for level in levels.chars() {
                        let dir = format!("etc/rc{level}.d");
                        if root.is_dir(&dir) {
                            root.link(
                                &format!("{dir}/{prefix}orbivisor-agent"),
                                "../init.d/orbivisor-agent",
                            )?;
                        }
                    }
                }
                Ok(())
            }
        }
    };
    write().map_err(|e| failed(&format!("cannot write the agent into {os}"), &e))?;
    Ok(Injected { os, init })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;

    use super::*;

    fn elf(machine: u8) -> Vec<u8> {
        let mut v = b"\x7fELF\x02\x01\x01".to_vec();
        v.resize(18, 0);
        v.extend([machine, 0]);
        v.resize(64, 0);
        v
    }

    fn files() -> HashMap<InjectFile, Vec<u8>> {
        HashMap::from([
            (InjectFile::Agent, elf(183)),
            (InjectFile::Policy, b"deny = []\n".to_vec()),
            (InjectFile::SystemdUnit, b"[Unit]\n".to_vec()),
            (InjectFile::OpenrcScript, b"#!/sbin/openrc-run\n".to_vec()),
            (InjectFile::SysvScript, b"#!/bin/sh\n".to_vec()),
        ])
    }

    struct Guest {
        _tmp: tempfile::TempDir,
        dir: PathBuf,
    }

    impl Guest {
        /// 바깥 디렉터리 안의 루트 — 루트 밖으로 새는지 볼 수 있다
        fn new(present: &[(&str, &[u8])]) -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().join("root");
            let g = Guest { _tmp: tmp, dir };
            g.file(
                "usr/lib/os-release",
                b"ID=test\nPRETTY_NAME=\"Test Linux 1\"\n",
            );
            fs::create_dir_all(g.dir.join("etc")).unwrap();
            symlink("../usr/lib/os-release", g.dir.join("etc/os-release")).unwrap();
            g.file("usr/bin/sh", &elf(183));
            symlink("usr/bin", g.dir.join("bin")).unwrap();
            for (p, data) in present {
                g.file(p, data);
            }
            g
        }

        fn file(&self, path: &str, data: &[u8]) {
            let p = self.dir.join(path);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, data).unwrap();
        }

        fn inject(&self) -> Result<Injected, AgentError> {
            let root = Root::open(&self.dir).unwrap();
            assert!(is_system_root(&root));
            inject(&root, &files())
        }

        fn mode(&self, path: &str) -> u32 {
            fs::metadata(self.dir.join(path))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777
        }

        fn target(&self, path: &str) -> String {
            let t = fs::read_link(self.dir.join(path)).unwrap();
            t.to_string_lossy().into_owned()
        }
    }

    const SYSTEMD: (&str, &[u8]) = ("usr/lib/systemd/systemd", b"x");

    #[test]
    fn systemd_guest_gets_the_agent_and_an_enabled_unit() {
        let g = Guest::new(&[SYSTEMD]);
        let got = g.inject().unwrap();
        assert_eq!(got.os, "Test Linux 1");
        assert_eq!(got.init, InitSystem::Systemd);
        assert_eq!(fs::read(g.dir.join(AGENT)).unwrap(), elf(183));
        assert_eq!(g.mode(AGENT), 0o755);
        assert_eq!(g.mode(POLICY), 0o644);
        assert_eq!(
            g.target("etc/systemd/system/multi-user.target.wants/orbivisor-agent.service"),
            "/etc/systemd/system/orbivisor-agent.service"
        );
        assert!(
            g.dir
                .join("etc/systemd/system-preset/80-orbivisor-agent.preset")
                .exists()
        );
        assert!(
            g.dir
                .join("etc/orbivisor-agent/hooks.d/pre-freeze")
                .is_dir()
        );
        assert!(!g.dir.join("usr/local/sbin/orbivisor-agent.new").exists());
    }

    /// 다시 넣으면 바이너리는 바뀌고 게스트 주인의 정책은 남는다.
    #[test]
    fn injecting_again_replaces_the_binary_and_keeps_the_policy() {
        let g = Guest::new(&[
            SYSTEMD,
            (AGENT, b"old"),
            (POLICY, b"deny = [\"guest-exec\"]\n"),
        ]);
        g.inject().unwrap();
        g.inject().unwrap();
        assert_eq!(fs::read(g.dir.join(AGENT)).unwrap(), elf(183));
        assert_eq!(
            fs::read(g.dir.join(POLICY)).unwrap(),
            b"deny = [\"guest-exec\"]\n"
        );
    }

    /// 막아 둔 유닛(`/dev/null` 링크)은 링크를 바꾸고 `/dev/null` 자리에는 쓰지 않는다.
    #[test]
    fn a_masked_unit_is_replaced_not_followed() {
        let g = Guest::new(&[SYSTEMD, ("dev/null", b"")]);
        let unit = g.dir.join("etc/systemd/system/orbivisor-agent.service");
        fs::create_dir_all(unit.parent().unwrap()).unwrap();
        symlink("/dev/null", &unit).unwrap();
        g.inject().unwrap();
        assert!(unit.symlink_metadata().unwrap().is_file());
        assert_eq!(fs::read(g.dir.join("dev/null")).unwrap(), b"");
    }

    #[test]
    fn openrc_and_sysv_guests() {
        let g = Guest::new(&[("sbin/openrc-run", b"x")]);
        assert_eq!(g.inject().unwrap().init, InitSystem::Openrc);
        assert_eq!(g.mode("etc/init.d/orbivisor-agent"), 0o755);
        assert_eq!(
            g.target("etc/runlevels/default/orbivisor-agent"),
            "/etc/init.d/orbivisor-agent"
        );
        // RHEL 6 꼴: /etc/init.d와 /etc/rcN.d가 rc.d 아래를 가리키는 링크
        let g = Guest::new(&[
            ("etc/rc.d/init.d/functions", b"x"),
            ("etc/rc.d/rc3.d/S10network", b"x"),
            ("etc/rc.d/rc6.d/K90network", b"x"),
        ]);
        for d in ["init.d", "rc3.d", "rc6.d"] {
            symlink(format!("rc.d/{d}"), g.dir.join("etc").join(d)).unwrap();
        }
        assert_eq!(g.inject().unwrap().init, InitSystem::Sysv);
        assert_eq!(
            g.target("etc/rc.d/rc3.d/S99orbivisor-agent"),
            "../init.d/orbivisor-agent"
        );
        assert!(
            g.dir
                .join("etc/rc.d/rc6.d/K01orbivisor-agent")
                .symlink_metadata()
                .is_ok()
        );
        assert!(g.dir.join("etc/rc.d/init.d/orbivisor-agent").is_file());
    }

    /// 이미지의 링크가 루트 밖(절대 경로·`..`)을 가리켜도 루트 안에 쓴다.
    #[test]
    fn links_never_lead_outside_the_root() {
        let g = Guest::new(&[SYSTEMD]);
        let outside = g.dir.parent().unwrap().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::create_dir_all(g.dir.join("usr/local")).unwrap();
        symlink("../../../../../outside", g.dir.join("usr/local/sbin")).unwrap();
        symlink(&outside, g.dir.join("etc/orbivisor-agent")).unwrap();
        g.inject().unwrap();
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        assert!(g.dir.join("outside/orbivisor-agent").is_file());
        // 끝없는 링크는 오류다.
        fs::remove_file(g.dir.join("usr/local/sbin")).unwrap();
        symlink("sbin", g.dir.join("usr/local/sbin")).unwrap();
        assert_eq!(g.inject().unwrap_err().code, ErrorCode::Io);
    }

    #[test]
    fn refuses_what_would_not_run_and_writes_nothing() {
        type Present<'a> = &'a [(&'a str, &'a [u8])];
        let cases: [(Present, &str); 4] = [
            (
                &[
                    SYSTEMD,
                    ("etc/fstab", b"# /usr\nUUID=1 / xfs\nUUID=2 /usr/ xfs\n"),
                ],
                "separate volume",
            ),
            (
                &[
                    SYSTEMD,
                    (
                        "usr/bin/sh",
                        b"\x7fELF\x01\x01\x01\0\0\0\0\0\0\0\0\0\x02\0\x03\0",
                    ),
                ],
                "architecture",
            ),
            (&[], "init system"),
            (
                &[
                    SYSTEMD,
                    ("etc/fstab", b"UUID=2 /usr/local btrfs subvol=@/usr/local\n"),
                ],
                "/usr/local",
            ),
        ];
        for (present, want) in cases {
            let g = Guest::new(present);
            let e = g.inject().unwrap_err();
            assert_eq!(e.code, ErrorCode::NotInjectable);
            assert!(e.message.contains(want), "{}", e.message);
            assert!(!g.dir.join(AGENT).exists());
            assert!(!g.dir.join("etc/orbivisor-agent").exists());
        }
    }
}
