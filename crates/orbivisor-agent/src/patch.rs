//! OS 보안 패치(계획 199): `orbivisor-patch-check`(확인), `orbivisor-patch-apply`(설치), `orbivisor-patch-status`(진행·결과). 확인과 설치는
//! 오래 걸리므로 스레드에서 돌고 호스트가 상태를 물어 본다. 한 번에 하나만 돈다.
//!
//! 셸 없이 정해진 프로그램만 argv로 돌린다. 호스트가 고르는 것은 범위(`security`·`all`)와 붙은 패치 디스크를 쓸지뿐이다. 패키지는 게스트에
//! 이미 있는 배포판의 키로 확인한다. 정책 파일의 `deny = ["orbivisor-patch-apply"]`로 막는다.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Value, json};

use crate::proto::CmdError;

/// 호스트(orbivisor-types)와 함께 쓰는 명령 줄. 그 크레이트에 기대지 않으려고 파일만 넣는다.
#[path = "../../orbivisor-types/src/os_patch_cmd.rs"]
pub mod cmd;

use cmd::{OsName, PATCH_DISK_SERIAL, Repos};

/// 확인 명령 하나의 한도. 저장소 목록을 새로 받을 때 가장 오래 걸린다. 설치는 도중에 끊으면 패키지가 반만 깔리므로 한도가 없다.
const CHECK_TIMEOUT: Duration = Duration::from_secs(600);
/// 명령 하나의 출력에서 담는 양
const MAX_OUTPUT: usize = 8 << 20;
/// 상태에 싣는 마지막 출력
const MAX_LOG: usize = 2 << 10;
/// 결과를 한 번에 주는 양(base64로 답 1 MiB 안)
const CHUNK: usize = 512 << 10;
/// 붙인 디스크가 보일 때까지 기다리는 시간
const DISK_WAIT: Duration = Duration::from_secs(20);
/// 설치가 도는 systemd scope. 다시 시작한 에이전트가 이것으로 아직 도는지 안다.
const SCOPE: &str = "orbivisor-patch";
/// 다시 시작한 에이전트가 앞의 설치가 끝났는지 보는 간격
const LEFT_POLL: Duration = Duration::from_secs(2);
const PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// 프로그램과 파일의 자리(시험은 바꾼다)
#[derive(Debug, Clone)]
pub struct Tools {
    pub dnf: PathBuf,
    pub apt_get: PathBuf,
    pub rpm: PathBuf,
    pub dpkg_query: PathBuf,
    pub mount: PathBuf,
    pub umount: PathBuf,
    /// 설치를 에이전트의 서비스 밖에서 돌린다: 설치하는 동안 에이전트가 다시 시작해도 끊기지 않는다. 없으면 바로 돌린다.
    pub systemd_run: PathBuf,
    pub systemctl: PathBuf,
    pub os_release: PathBuf,
    pub keys: PathBuf,
    pub disks: PathBuf,
    /// 마운트 지점과 apt 목록을 두는 폴더(root만)
    pub work: PathBuf,
    pub running_kernel: PathBuf,
    pub reboot_flag: PathBuf,
    pub kernel_links: Vec<PathBuf>,
    pub boot_id: PathBuf,
}

impl Default for Tools {
    fn default() -> Self {
        Self {
            dnf: "/usr/bin/dnf".into(),
            apt_get: "/usr/bin/apt-get".into(),
            rpm: "/usr/bin/rpm".into(),
            dpkg_query: "/usr/bin/dpkg-query".into(),
            mount: "/usr/bin/mount".into(),
            umount: "/usr/bin/umount".into(),
            systemd_run: "/usr/bin/systemd-run".into(),
            systemctl: "/usr/bin/systemctl".into(),
            os_release: "/etc/os-release".into(),
            keys: "/etc/pki/rpm-gpg".into(),
            disks: "/dev/disk/by-id".into(),
            work: "/run/orbivisor-patch".into(),
            running_kernel: "/proc/sys/kernel/osrelease".into(),
            reboot_flag: "/run/reboot-required".into(),
            kernel_links: vec!["/boot/vmlinuz".into(), "/vmlinuz".into()],
            boot_id: "/proc/sys/kernel/random/boot_id".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Check,
    Apply { security: bool },
}

/// 도는 일이나 마지막 일
#[derive(Debug, Default)]
struct State {
    op: Option<&'static str>,
    running: bool,
    error: Option<String>,
    done: Found,
}

/// 확인한 것. 글은 호스트가 읽는다.
#[derive(Debug, Default)]
struct Found {
    manager: Option<&'static str>,
    os: Option<String>,
    /// 패치 디스크에 보안 공지가 없다(배포판의 설치 DVD).
    advisories_missing: bool,
    /// 패치 디스크를 만든 시각
    source_made: Option<String>,
    reboot_required: bool,
    sections: BTreeMap<&'static str, String>,
}

#[derive(Debug, Default)]
pub struct Patcher {
    tools: Arc<Tools>,
    state: Arc<Mutex<State>>,
}

impl Patcher {
    pub fn new(tools: Tools) -> Self {
        Self {
            tools: Arc::new(tools),
            state: Arc::default(),
        }
    }

    /// 에이전트가 켤 때: 앞의 에이전트가 시작한 설치가 아직 돌면 그것이 끝날 때까지 "도는 중"이라고 답한다. 그동안 호스트가 패치 디스크를
    /// 떼거나 VM을 멈추지 않는다. 결과는 앞의 에이전트만 받을 수 있었으므로 모른다고 답한다.
    pub fn resume(&self) {
        if !self.tools.install_runs() {
            return;
        }
        *self.state.lock().unwrap() = State {
            op: Some("apply"),
            running: true,
            ..State::default()
        };
        let (tools, state) = (self.tools.clone(), self.state.clone());
        std::thread::spawn(move || {
            let _ended = End(state.clone());
            while tools.install_runs() {
                std::thread::sleep(LEFT_POLL);
            }
            tools.forget_mount();
            state.lock().unwrap().error = Some(RESTARTED.into());
        });
    }

    /// `orbivisor-patch-check {disk}`
    pub fn check(&self, a: &Value) -> Result<Value, CmdError> {
        self.start(Op::Check, a)
    }

    /// `orbivisor-patch-apply {scope, disk}`
    pub fn apply(&self, a: &Value) -> Result<Value, CmdError> {
        let security = match a["scope"].as_str() {
            Some("security") => true,
            Some("all") => false,
            _ => return Err(CmdError::param("scope")),
        };
        self.start(Op::Apply { security }, a)
    }

    fn start(&self, op: Op, a: &Value) -> Result<Value, CmdError> {
        let disk = a["disk"].as_bool().ok_or_else(|| CmdError::param("disk"))?;
        if self.tools.manager().is_none() {
            return Err(CmdError::generic(NO_MANAGER));
        }
        let mut s = self.state.lock().unwrap();
        if s.running {
            return Err(CmdError::generic("another patch operation is running"));
        }
        *s = State {
            op: Some(match op {
                Op::Check => "check",
                Op::Apply { .. } => "apply",
            }),
            running: true,
            ..State::default()
        };
        drop(s);
        let (tools, state) = (self.tools.clone(), self.state.clone());
        std::thread::spawn(move || {
            let ended = End(state.clone());
            let done = tools.run(op, disk).map_err(|e| (e, tools.known()));
            let mut s = state.lock().unwrap();
            match done {
                Ok(found) => s.done = found,
                Err((e, known)) => {
                    s.error = Some(e);
                    s.done = known;
                }
            }
            drop(s);
            drop(ended);
        });
        Ok(json!({}))
    }

    /// `orbivisor-patch-status {section?, offset?}`: 상태, 또는 확인한 글 하나의 조각
    pub fn status(&self, a: &Value) -> Result<Value, CmdError> {
        if let Some(name) = a["section"].as_str() {
            let s = self.state.lock().unwrap();
            let text = (s.done.sections.get(name)).ok_or_else(|| CmdError::param("section"))?;
            let from = usize::try_from(a["offset"].as_u64().unwrap_or(0)).unwrap_or(usize::MAX);
            let rest = (text.as_bytes().get(from..)).ok_or_else(|| CmdError::param("offset"))?;
            let piece = &rest[..rest.len().min(CHUNK)];
            return Ok(json!({ "data": B64.encode(piece), "size": text.len() }));
        }
        // 명령을 돌리는 동안 잠그지 않는다.
        let idle = !self.state.lock().unwrap().running;
        let kernel_waits = idle && self.tools.kernel_waits();
        let boot = std::fs::read_to_string(&self.tools.boot_id).unwrap_or_default();
        let s = self.state.lock().unwrap();
        let log = (s.op == Some("apply")).then(|| self.tools.log_end());
        Ok(json!({
            "op": s.op,
            "running": s.running,
            "error": s.error,
            "log": log.unwrap_or_default(),
            "boot_id": boot.trim(),
            "kernel_waits": kernel_waits,
            "manager": s.done.manager,
            "os": s.done.os,
            "advisories_missing": s.done.advisories_missing,
            "source_made": s.done.source_made,
            "reboot_required": s.done.reboot_required,
            "sections": s.done.sections.keys().collect::<Vec<_>>(),
        }))
    }
}

const NO_MANAGER: &str = "this OS has neither dnf nor apt";
const RESTARTED: &str = "the guest agent restarted during the installation, so its result is not known; check this guest again";

/// 스레드가 어떻게 끝나든 "도는 중"을 푼다.
struct End(Arc<Mutex<State>>);

impl Drop for End {
    fn drop(&mut self) {
        let mut s = match self.0.lock() {
            Ok(s) => s,
            Err(e) => e.into_inner(),
        };
        s.running = false;
        if std::thread::panicking() {
            s.error = Some("the patch operation broke off".into());
        }
    }
}

/// 마운트한 패치 디스크. 버리면 푼다.
struct Mounted<'a> {
    tools: &'a Tools,
    at: PathBuf,
}

impl Drop for Mounted<'_> {
    fn drop(&mut self) {
        let _ = self.tools.text(&self.tools.umount, [&self.at]);
        let _ = std::fs::remove_dir(&self.at);
    }
}

impl Tools {
    /// 저장소에 닿지 못해도 아는 것: OS와 설치된 패키지의 이름
    fn known(&self) -> Found {
        let manager = self.manager();
        let names = match manager {
            Some("dnf") => self.text(&self.rpm, cmd::RPM_NAMES),
            _ => self.text(&self.dpkg_query, cmd::DPKG_NAMES),
        };
        Found {
            manager,
            os: self.os().map(|o| o.slug()),
            sections: names.into_iter().map(|n| ("names", n)).collect(),
            ..Found::default()
        }
    }

    fn manager(&self) -> Option<&'static str> {
        if self.dnf.exists() {
            Some("dnf")
        } else if self.apt_get.exists() {
            Some("apt")
        } else {
            None
        }
    }

    fn os(&self) -> Option<OsName> {
        let text = std::fs::read_to_string(&self.os_release).ok()?;
        OsName::parse(&text, std::env::consts::ARCH)
    }

    /// 앞에서 시작한 설치가 도는지
    fn install_runs(&self) -> bool {
        self.systemctl.exists()
            && self
                .command(&self.systemctl)
                .args(["is-active", "--quiet", &format!("{SCOPE}.scope")])
                .status()
                .is_ok_and(|s| s.success())
    }

    fn log_path(&self) -> PathBuf {
        self.work.join("log")
    }

    /// 설치 명령이 낸 글의 끝
    fn log_end(&self) -> String {
        let read = || -> std::io::Result<Vec<u8>> {
            let mut f = std::fs::File::open(self.log_path())?;
            let len = f.metadata()?.len();
            f.seek(SeekFrom::Start(len.saturating_sub(MAX_LOG as u64)))?;
            let mut out = Vec::new();
            f.take(MAX_LOG as u64).read_to_end(&mut out)?;
            Ok(out)
        };
        String::from_utf8_lossy(&read().unwrap_or_default()).into_owned()
    }

    fn run(&self, op: Op, disk: bool) -> Result<Found, String> {
        let manager = self.manager().ok_or(NO_MANAGER)?;
        let os = self.os();
        let mut source = Vec::new();
        let mut advisories_missing = false;
        let mut source_made = None;
        let mut _mounted = None;
        if disk {
            let os = os.as_ref().ok_or("cannot tell which OS this is")?;
            let mounted = self.mount_disk()?;
            (source, advisories_missing) = self.repositories(&mounted.at, os)?;
            source_made = cmd::made_at(&mounted.at);
            _mounted = Some(mounted);
        }
        let mut sections = BTreeMap::new();
        match op {
            Op::Check => {
                sections = self.check(manager, &source)?;
                advisories_missing |= manager == "dnf" && self.no_advisories(&source, &sections)?;
            }
            Op::Apply { security } => self.install(manager, &source, security)?,
        }
        Ok(Found {
            manager: Some(manager),
            os: os.map(|o| o.slug()),
            advisories_missing,
            source_made,
            reboot_required: self.reboot_required(manager),
            sections,
        })
    }

    /// serial이 [`PATCH_DISK_SERIAL`]인 디스크를 읽기 전용으로 마운트한다.
    fn mount_disk(&self) -> Result<Mounted<'_>, String> {
        let deadline = Instant::now() + DISK_WAIT;
        let disk = loop {
            // 한 장치에 이름이 여럿일 수 있다: 가리키는 장치로 센다.
            let mut found: BTreeSet<PathBuf> = std::fs::read_dir(&self.disks)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| {
                    let name = e.file_name();
                    name.to_string_lossy().ends_with(PATCH_DISK_SERIAL)
                })
                .filter_map(|e| e.path().canonicalize().ok())
                .collect();
            if found.len() > 1 {
                return Err(format!(
                    "more than one disk has the serial {PATCH_DISK_SERIAL:?}; the patch disk cannot be told apart"
                ));
            }
            match found.pop_first() {
                Some(disk) => break disk,
                None if Instant::now() >= deadline => {
                    return Err("the guest did not find the attached patch disk".into());
                }
                None => std::thread::sleep(Duration::from_millis(200)),
            }
        };
        private_dir(&self.work)?;
        let at = self.work.join("mnt");
        self.forget_mount();
        std::fs::create_dir(&at).map_err(|e| format!("the patch disk is still in use: {e}"))?;
        let mounted = Mounted {
            tools: self,
            at: at.clone(),
        };
        self.text(&self.mount, cmd::mount_args(&disk, &at, false))
            .map_err(|e| format!("cannot open the patch disk: {e}"))?;
        Ok(mounted)
    }

    /// 앞서 끊긴 일이 남긴 마운트를 푼다.
    fn forget_mount(&self) {
        let at = self.work.join("mnt");
        if at.exists() && std::fs::remove_dir(&at).is_err() {
            let _ = self.text(&self.umount, [&at]);
            let _ = std::fs::remove_dir(&at);
        }
    }

    /// 올릴 패키지는 있는데 저장소에 보안 공지 정보가 없는지(사내 미러)
    fn no_advisories(
        &self,
        source: &[String],
        sections: &BTreeMap<&'static str, String>,
    ) -> Result<bool, String> {
        let text = |name: &str| sections.get(name).map_or("", String::as_str);
        if !cmd::dnf_without_advisories(text("list"), text("upgrades")) {
            return Ok(false);
        }
        let any = self.text(&self.dnf, with(source, cmd::DNF_ANY))?;
        Ok(any.trim().is_empty())
    }

    /// 패치 디스크만 쓰게 하는 인자와, 보안 공지가 없는지
    fn repositories(&self, at: &Path, os: &OsName) -> Result<(Vec<String>, bool), String> {
        match cmd::find_repos(at, os)? {
            Repos::Dnf(dirs) => Ok((
                cmd::dnf_source_args(&dirs, &cmd::rpm_keys(&self.keys)),
                !cmd::has_advisories(&dirs),
            )),
            Repos::Apt(repos) => {
                let apt = self.work.join("apt");
                let (sources, lists) = (apt.join("sources.list"), apt.join("lists"));
                let _ = std::fs::remove_dir_all(&apt);
                std::fs::create_dir_all(lists.join("partial"))
                    .and_then(|()| {
                        std::fs::write(&sources, cmd::apt_sources(&repos, cmd::apt_keyring(os)))
                    })
                    .map_err(|e| format!("cannot prepare the patch disk: {e}"))?;
                let secure = repos.iter().any(|r| r.release.ends_with("-security"));
                Ok((cmd::apt_source_args(&sources, &lists), !secure))
            }
        }
    }

    fn check(
        &self,
        manager: &str,
        source: &[String],
    ) -> Result<BTreeMap<&'static str, String>, String> {
        let from = |program, args: &[&str]| self.text(program, with(source, args));
        Ok(if manager == "dnf" {
            BTreeMap::from([
                ("list", from(&self.dnf, cmd::DNF_LIST)?),
                ("info", from(&self.dnf, cmd::DNF_INFO)?),
                ("upgrades", from(&self.dnf, cmd::DNF_UPGRADES)?),
                ("names", self.text(&self.rpm, cmd::RPM_NAMES)?),
            ])
        } else {
            from(&self.apt_get, cmd::APT_UPDATE)?;
            BTreeMap::from([
                ("simulated", from(&self.apt_get, cmd::APT_SIMULATE)?),
                ("names", self.text(&self.dpkg_query, cmd::DPKG_NAMES)?),
            ])
        })
    }

    fn install(&self, manager: &str, source: &[String], security: bool) -> Result<(), String> {
        if manager == "dnf" {
            let args = with(source, &cmd::dnf_upgrade_args(security));
            return self.change(&self.dnf, args);
        }
        let from = |args: &[&str]| self.text(&self.apt_get, with(source, args));
        from(cmd::APT_UPDATE)?;
        let simulated = from(cmd::APT_SIMULATE)?;
        let updates = cmd::apt_updates(&simulated);
        let names = updates.iter().filter(|u| u.security || !security);
        match cmd::apt_upgrade_args(names.map(|u| u.name)) {
            Some(args) => self.change(&self.apt_get, with(source, &args)),
            None => Ok(()),
        }
    }

    fn command(&self, program: &Path) -> Command {
        let mut c = Command::new(program);
        c.env("PATH", PATH)
            .env("LANG", "C")
            .env("LC_ALL", "C")
            .env("DEBIAN_FRONTEND", "noninteractive")
            .stdin(Stdio::null())
            .process_group(0);
        c
    }

    /// 시스템을 바꾸지 않는 명령의 표준 출력. 시간이 넘으면 끊는다.
    fn text<A: AsRef<std::ffi::OsStr>>(
        &self,
        program: &Path,
        args: impl IntoIterator<Item = A>,
    ) -> Result<String, String> {
        let name = program.file_name().unwrap_or_default().to_string_lossy();
        let mut child = self
            .command(program)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot run {name}: {e}"))?;
        let out = child.stdout.take().map(|o| gather(o, MAX_OUTPUT));
        let err = child.stderr.take().map(|e| gather(e, MAX_LOG * 8));
        let deadline = Instant::now() + CHECK_TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                _ => {
                    crate::exec::kill_group(&child);
                    let _ = child.wait();
                    return Err(format!("{name} did not finish in time"));
                }
            }
        };
        let read = |h: Option<std::thread::JoinHandle<Vec<u8>>>| {
            let bytes = h.and_then(|h| h.join().ok()).unwrap_or_default();
            String::from_utf8_lossy(&bytes).into_owned()
        };
        let (out, err) = (read(out), read(err));
        if status.success() {
            Ok(out)
        } else {
            Err(format!("{name} failed ({status}): {}", last_lines(&err)))
        }
    }

    /// 패키지를 바꾸는 명령. 끝날 때까지 기다린다. 출력은 파일로 받는다: 에이전트가 다시 시작해도 명령이 쓸 곳을 잃지 않는다.
    fn change(&self, program: &Path, args: Vec<String>) -> Result<(), String> {
        let name = program.file_name().unwrap_or_default().to_string_lossy();
        let cannot = |e: std::io::Error| format!("cannot run {name}: {e}");
        private_dir(&self.work)?;
        let log = std::fs::File::create(self.log_path()).map_err(cannot)?;
        let mut c = if self.systemd_run.exists() {
            let mut c = self.command(&self.systemd_run);
            c.args(["--scope", "--quiet", "--collect"])
                .arg(format!("--unit={SCOPE}"))
                .arg("--")
                .arg(program);
            c
        } else {
            self.command(program)
        };
        let status = c
            .args(args)
            .stdout(log.try_clone().map_err(cannot)?)
            .stderr(log)
            .status()
            .map_err(cannot)?;
        if status.success() {
            return Ok(());
        }
        let log = self.log_end();
        Err(format!("{name} failed ({status}): {}", last_lines(&log)))
    }

    fn kernel_waits(&self) -> bool {
        let running = std::fs::read_to_string(&self.running_kernel).unwrap_or_default();
        match self.manager() {
            Some("dnf") => {
                let last = self.text(&self.rpm, cmd::RPM_KERNELS).unwrap_or_default();
                cmd::rpm_kernel_waits(&running, &last)
            }
            _ => cmd::linked_kernel_waits(&running, &self.kernel_links),
        }
    }

    fn reboot_required(&self, manager: &str) -> bool {
        let says = if manager == "dnf" {
            // 재부팅이 필요하면 1로 끝난다: 끝난 값을 보지 않고 글로 본다.
            let out = self
                .command(&self.dnf)
                .args(cmd::DNF_NEEDS_RESTARTING)
                .stderr(Stdio::null())
                .output();
            out.is_ok_and(|o| cmd::says_reboot(&String::from_utf8_lossy(&o.stdout)))
        } else {
            self.reboot_flag.exists()
        };
        says || self.kernel_waits()
    }
}

fn with(source: &[String], args: &[&str]) -> Vec<String> {
    let args = args.iter().map(|a| a.to_string());
    source.iter().cloned().chain(args).collect()
}

/// 끝까지 읽되 `max`까지만 담는다.
fn gather(r: impl Read + Send + 'static, max: usize) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut r = r;
        let mut out = Vec::new();
        let _ = (&mut r).take(max as u64).read_to_end(&mut out);
        let _ = std::io::copy(&mut r, &mut std::io::sink());
        out
    })
}

fn last_lines(text: &str) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(5)..].join("\n")
}

fn private_dir(dir: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    let cannot = |e: std::io::Error| format!("cannot use {}: {e}", dir.display());
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let m = std::fs::symlink_metadata(dir).map_err(cannot)?;
            // SAFETY: geteuid는 언제나 성공하고 메모리를 건드리지 않는다.
            if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } {
                return Err(format!("{} belongs to someone else", dir.display()));
            }
            Ok(())
        }
        r => r.map_err(cannot),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    struct Guest {
        dir: tempfile::TempDir,
        tools: Tools,
    }

    impl Guest {
        fn new(os_release: &str) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let at = |n: &str| dir.path().join(n);
            let tools = Tools {
                dnf: at("dnf"),
                apt_get: at("apt-get"),
                rpm: at("rpm"),
                dpkg_query: at("dpkg-query"),
                mount: at("mount"),
                umount: at("umount"),
                systemd_run: at("systemd-run"),
                systemctl: at("systemctl"),
                os_release: at("os-release"),
                keys: at("keys"),
                disks: at("by-id"),
                work: at("work"),
                running_kernel: at("osrelease"),
                reboot_flag: at("reboot-required"),
                kernel_links: vec![at("vmlinuz")],
                boot_id: at("boot_id"),
            };
            std::fs::write(&tools.os_release, os_release).unwrap();
            std::fs::write(&tools.boot_id, "b-1\n").unwrap();
            Self { dir, tools }
        }

        fn program(&self, path: &Path, body: &str) {
            let log = self.dir.path().join("calls");
            let name = path.file_name().unwrap().to_string_lossy();
            let text = format!(
                "#!/bin/sh\necho \"{name} $*\" >> '{}'\n{body}\n",
                log.display()
            );
            std::fs::write(path, text).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        fn calls(&self) -> String {
            std::fs::read_to_string(self.dir.path().join("calls")).unwrap_or_default()
        }
    }

    fn wait(p: &Patcher) -> Value {
        for _ in 0..500 {
            let s = p.status(&json!({})).unwrap();
            if s["running"] == false {
                return s;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("still running");
    }

    fn section(p: &Patcher, name: &str) -> String {
        let v = p.status(&json!({ "section": name })).unwrap();
        String::from_utf8(B64.decode(v["data"].as_str().unwrap()).unwrap()).unwrap()
    }

    const ROCKY: &str = "ID=\"rocky\"\nVERSION_ID=\"10.3\"\n";
    const DEBIAN: &str = "ID=debian\nVERSION_ID=\"13\"\n";

    #[test]
    fn a_dnf_guest_is_checked_and_patched_in_the_background() {
        let g = Guest::new(ROCKY);
        g.program(
            &g.tools.dnf,
            r#"case "$*" in
*"updateinfo list"*) echo "RLSA-1 Important/Sec. openssl-3.0-2.el10.x86_64";;
*needs-restarting*) echo "Reboot is required"; exit 1;;
*upgrade\ --security) echo Complete!;;
esac"#,
        );
        g.program(&g.tools.rpm, "echo bash");
        let p = Patcher::new(g.tools.clone());
        assert_eq!(
            p.check(&json!({})).unwrap_err().desc,
            "Invalid parameter 'disk'"
        );
        p.check(&json!({ "disk": false })).unwrap();
        let s = wait(&p);
        assert_eq!(s["error"], Value::Null, "{s}");
        assert_eq!(
            (
                &s["op"],
                &s["manager"],
                &s["boot_id"],
                &s["reboot_required"]
            ),
            (&json!("check"), &json!("dnf"), &json!("b-1"), &json!(true))
        );
        assert!(s["os"].as_str().unwrap().starts_with("rocky-10-"));
        assert!(section(&p, "list").starts_with("RLSA-1"));
        assert_eq!(section(&p, "names"), "bash\n");
        assert!(p.status(&json!({ "section": "/etc/shadow" })).is_err());
        assert!(
            p.status(&json!({ "section": "names", "offset": 99 }))
                .is_err()
        );

        let e = p.apply(&json!({ "scope": "$(reboot)", "disk": false }));
        assert_eq!(e.unwrap_err().desc, "Invalid parameter 'scope'");
        // 설치는 에이전트의 서비스 밖에서 돈다.
        g.program(
            &g.tools.systemd_run,
            "while [ \"$1\" != -- ]; do shift; done; shift; exec \"$@\"",
        );
        p.apply(&json!({ "scope": "security", "disk": false }))
            .unwrap();
        let s = wait(&p);
        assert_eq!(
            (&s["error"], &s["log"]),
            (&Value::Null, &json!("Complete!\n"))
        );
        let calls = g.calls();
        assert!(calls.contains("systemd-run --scope "), "{calls}");
        assert!(calls.contains(" --unit=orbivisor-patch -- "), "{calls}");
        assert!(calls.contains("--setopt=*.gpgcheck=1") && calls.contains("--exclude=orbivisor*"));
    }

    /// 폐쇄망의 첫 확인은 늘 실패한다. 그래도 OS와 설치된 패키지는 알린다(패치 파일을 만드는 스크립트에 든다).
    #[test]
    fn a_failed_check_still_tells_the_os_and_the_packages() {
        let g = Guest::new(ROCKY);
        g.program(
            &g.tools.dnf,
            "echo 'Error: Failed to download metadata for repo' >&2; exit 1",
        );
        g.program(&g.tools.rpm, "echo bash");
        let p = Patcher::new(g.tools.clone());
        p.check(&json!({ "disk": false })).unwrap();
        let s = wait(&p);
        assert!(s["error"].as_str().unwrap().contains("metadata"), "{s}");
        assert!(s["os"].as_str().unwrap().starts_with("rocky-10-"), "{s}");
        assert_eq!(s["manager"], "dnf");
        assert_eq!(section(&p, "names"), "bash\n");
        assert!(p.status(&json!({ "section": "list" })).is_err());
    }

    #[test]
    fn a_failed_install_tells_why_and_the_next_one_can_start() {
        let g = Guest::new(ROCKY);
        g.program(
            &g.tools.dnf,
            "echo Downloading; echo 'Error: GPG check FAILED' >&2; exit 1",
        );
        let p = Patcher::new(g.tools.clone());
        for _ in 0..2 {
            p.apply(&json!({ "scope": "all", "disk": false })).unwrap();
            let s = wait(&p);
            let e = s["error"].as_str().unwrap();
            assert!(
                e.starts_with("dnf failed") && e.ends_with("GPG check FAILED"),
                "{e}"
            );
        }
    }

    #[test]
    fn a_restarted_agent_waits_for_the_installation_it_lost() {
        let g = Guest::new(ROCKY);
        g.program(&g.tools.dnf, "true");
        g.program(&g.tools.rpm, "true");
        std::fs::create_dir_all(g.tools.work.join("mnt/repos")).unwrap();
        g.program(&g.tools.umount, "rm -r \"$1\"/*");
        let flag = g.dir.path().join("active");
        std::fs::write(&flag, "").unwrap();
        g.program(&g.tools.systemctl, &format!("test -e '{}'", flag.display()));
        let p = Patcher::new(g.tools.clone());
        p.resume();
        let s = p.status(&json!({})).unwrap();
        assert_eq!((&s["op"], &s["running"]), (&json!("apply"), &json!(true)));
        assert!(p.check(&json!({ "disk": false })).is_err());
        std::fs::remove_file(&flag).unwrap();
        let s = wait(&p);
        assert!(s["error"].as_str().unwrap().contains("restarted"), "{s}");
        assert!(!g.tools.work.join("mnt").exists());
        // 도는 설치가 없으면 아무 일도 없다.
        let p = Patcher::new(g.tools.clone());
        p.resume();
        assert_eq!(p.status(&json!({})).unwrap()["op"], Value::Null);
    }

    #[test]
    fn a_mirror_without_advisories_is_not_called_up_to_date() {
        let g = Guest::new(ROCKY);
        g.program(&g.tools.rpm, "true");
        g.program(
            &g.tools.dnf,
            r#"case "$*" in *repoquery*) echo bash;; esac"#,
        );
        let p = Patcher::new(g.tools.clone());
        p.check(&json!({ "disk": false })).unwrap();
        assert_eq!(wait(&p)["advisories_missing"], json!(true));
        g.program(
            &g.tools.dnf,
            r#"case "$*" in *repoquery*) echo bash;; *--all*) echo "i RLSA-1 Low/Sec. a-1-2.x";; esac"#,
        );
        p.check(&json!({ "disk": false })).unwrap();
        assert_eq!(wait(&p)["advisories_missing"], json!(false));
    }

    #[test]
    fn two_disks_with_the_serial_are_refused() {
        let g = Guest::new(ROCKY);
        g.program(&g.tools.dnf, "true");
        std::fs::create_dir(&g.tools.disks).unwrap();
        for (disk, names) in [
            (
                "sda",
                &["scsi-0_orbivisor-patch", "scsi-S_orbivisor-patch"][..],
            ),
            ("sdb", &["virtio-orbivisor-patch"][..]),
        ] {
            let disk = g.dir.path().join(disk);
            std::fs::write(&disk, "").unwrap();
            for n in names {
                std::os::unix::fs::symlink(&disk, g.tools.disks.join(n)).unwrap();
            }
        }
        let p = Patcher::new(g.tools.clone());
        p.check(&json!({ "disk": true })).unwrap();
        let e = wait(&p)["error"].as_str().unwrap().to_string();
        assert!(e.starts_with("more than one disk"), "{e}");
    }

    #[test]
    fn only_one_operation_runs_and_other_systems_are_refused() {
        let g = Guest::new(ROCKY);
        g.program(&g.tools.dnf, "sleep 1");
        g.program(&g.tools.rpm, "true");
        let p = Patcher::new(g.tools.clone());
        p.check(&json!({ "disk": false })).unwrap();
        let e = p
            .apply(&json!({ "scope": "all", "disk": false }))
            .unwrap_err();
        assert_eq!(e.desc, "another patch operation is running");
        wait(&p);
        let none = Guest::new("ID=alpine\nVERSION_ID=3\n");
        let p = Patcher::new(none.tools.clone());
        assert_eq!(
            p.check(&json!({ "disk": false })).unwrap_err().desc,
            NO_MANAGER
        );
    }

    #[test]
    fn a_debian_guest_uses_only_the_attached_disk() {
        let g = Guest::new(DEBIAN);
        std::fs::create_dir(&g.tools.disks).unwrap();
        std::fs::write(g.tools.disks.join("virtio-other"), "").unwrap();
        std::fs::write(g.tools.disks.join("virtio-orbivisor-patch"), "").unwrap();
        let arch = std::env::consts::ARCH;
        g.program(
            &g.tools.mount,
            &format!(
                "for at; do :; done; mkdir -p \"$at/repos\"\n\
                 echo 'os debian 13 {arch}' > \"$at/orbivisor-patch\"\n\
                 echo '0 trixie-security main' > \"$at/repos/apt-sources\""
            ),
        );
        g.program(&g.tools.umount, "rm -r \"$1\"/*");
        g.program(
            &g.tools.apt_get,
            r#"case "$*" in *dist-upgrade*)
echo "Inst openssl [3.0] (3.1 Debian-Security:13/stable-security [amd64])"
echo "Inst tzdata [1] (2 Debian:13/stable [all])";; esac"#,
        );
        g.program(&g.tools.dpkg_query, "echo openssl");
        let p = Patcher::new(g.tools.clone());
        p.apply(&json!({ "scope": "security", "disk": true }))
            .unwrap();
        let s = wait(&p);
        assert_eq!(s["error"], Value::Null, "{s}");
        let calls = g.calls();
        assert!(
            calls.contains("mount -t iso9660 -o ro,nosuid,nodev,noexec "),
            "{calls}"
        );
        assert!(calls.contains("/virtio-orbivisor-patch "), "{calls}");
        let install = calls
            .lines()
            .find(|l| l.contains("--only-upgrade"))
            .unwrap();
        assert!(install.contains("Dir::Etc::sourceparts=-"), "{install}");
        assert!(install.ends_with("--only-upgrade openssl"), "{install}");
        assert!(!g.tools.work.join("mnt").exists());
    }

    #[test]
    fn a_disk_for_another_os_is_refused_and_unmounted() {
        let g = Guest::new(ROCKY);
        g.program(&g.tools.dnf, "exit 9");
        std::fs::create_dir(&g.tools.disks).unwrap();
        std::fs::write(
            g.tools
                .disks
                .join("scsi-0QEMU_QEMU_HARDDISK_orbivisor-patch"),
            "",
        )
        .unwrap();
        g.program(
            &g.tools.mount,
            "for at; do :; done; echo 'os debian 13 x86_64' > \"$at/orbivisor-patch\"",
        );
        g.program(&g.tools.umount, "rm -r \"$1\"/*");
        let p = Patcher::new(g.tools.clone());
        p.check(&json!({ "disk": true })).unwrap();
        let e = wait(&p)["error"].as_str().unwrap().to_string();
        assert!(e.starts_with("this patch file is for debian 13"), "{e}");
        assert!(!g.tools.work.join("mnt").exists());
    }
}
