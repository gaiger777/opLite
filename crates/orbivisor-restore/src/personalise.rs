//! 컨테이너의 루트를 그 컨테이너에 맞게 고친다. 루트에는 믿지 못하는 것이 들어 있으므로 부르는 쪽이 그 안으로 `chroot`한 뒤 부른다: 노드의
//! 권한 없는 이름공간(일반)이나 쓰기 도우미 VM(강한 격리, 계획 176).

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
use std::path::Path;

use serde::{Deserialize, Serialize};

/// 루트에 적을 것
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub hostname: String,
    /// root의 SSH 공개 키(`fresh`일 때만)
    pub ssh_keys: Vec<String>,
    /// root 비밀번호의 crypt 해시(`fresh`일 때만). 없으면 비밀번호로 들어가지 못한다.
    pub password_hash: Option<String>,
    /// NIC마다 systemd-networkd 설정(`eth0`부터). None이면 루트에 있는 것을 둔다.
    pub networks: Vec<Option<String>>,
    /// 묶음에서 막 푼 루트. 로그인과 부팅 설정도 적는다.
    pub fresh: bool,
    /// 노드의 커널이 아니라 자기 커널로 켠다.
    pub own_kernel: bool,
}

fn refused(why: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.into())
}

/// 처음 켤 때 이 컨테이너만의 SSH 호스트 키를 만든다(cloud-init이 하던 일).
const HOST_KEYS: &str = "[Unit]
Description=Create the SSH host keys of this container
Before=ssh.service sshd.service
ConditionPathExists=/usr/bin/ssh-keygen

[Service]
Type=oneshot
ExecStart=/usr/bin/ssh-keygen -A

[Install]
WantedBy=multi-user.target
";
/// 컨테이너에서는 돌지 않는 서비스. snapd는 스냅 이미지를 마운트하지 못하고, 끌 때 30초를 기다리게 한다.
const MASKED: [&str; 3] = ["snapd.service", "snapd.socket", "snapd.seeded.service"];
/// 자기 커널을 쓰는 컨테이너에서 실패하는 서비스. 이미지의 udev 규칙이 가상 디스크에 멀티패스를 띄우는데 그 모듈이 없다.
/// 새로 만드는 것은 나중에 강한 격리로 올릴 수 있으므로 늘 가린다.
const OWN_KERNEL_MASKED: [&str; 2] = ["multipathd.service", "multipathd.socket"];

const SYSTEM_UNITS: &str = "usr/lib/systemd/system";
const LOCAL_UNITS: &str = "etc/systemd/system";

/// 따로 적지 않은 NIC(켠 뒤 더한 것)
const OTHER_NICS: &str = "[Match]
Name=eth*

[Network]
DHCP=yes
";

/// 주소를 기다리는 시간. 그대로 두면 받지 못할 때 로그인 화면이 2분 뒤에 뜬다.
const NETWORK_WAIT: &str = "[Service]
TimeoutStartSec=20
";

/// `/etc/hosts`를 이어 쓰는 크기의 상한
const MAX_HOSTS: u64 = 1 << 20;

/// 루트에 호스트 이름과 네트워크를 적고 이 컨테이너만의 id를 갖게 한다. 묶음에서 막 푼 루트면 로그인과 부팅 설정도 적는다.
pub fn personalise(root: &Path, req: &Settings) -> io::Result<()> {
    if !root.join("usr/lib/systemd/systemd").exists() && !root.join("lib/systemd/systemd").exists()
    {
        return Err(refused(
            "the image has no systemd; use a system image, not an application image",
        ));
    }
    let put = |name: &str, text: &str, mode: u32| put(root, &root.join(name), text, mode);
    let link = |target: &str, path: &Path| link(root, target, path);
    let host = &req.hostname;
    put("etc/hostname", &format!("{host}\n"), 0o644)?;
    // 복제한 루트의 것은 원본 컨테이너가 썼다: 파이프거나 터무니없이 크면 읽지 않는다.
    let hosts = root.join("etc/hosts");
    let plain = fs::symlink_metadata(&hosts).is_ok_and(|m| m.is_file() && m.len() <= MAX_HOSTS);
    let hosts = plain.then(|| fs::read_to_string(&hosts).unwrap_or_default());
    let hosts: String = hosts
        .unwrap_or_default()
        .lines()
        .filter(|l| l.split_whitespace().next() != Some("127.0.1.1"))
        .map(|l| format!("{l}\n"))
        .collect();
    put("etc/hosts", &format!("{hosts}127.0.1.1 {host}\n"), 0o644)?;
    // 빈 파일이면 systemd가 처음 켤 때 새로 정한다.
    put("etc/machine-id", "", 0o444)?;
    for entry in fs::read_dir(root.join("etc/ssh")).into_iter().flatten() {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with("ssh_host_") {
            remove(root, &entry.path())?;
        }
    }
    for (i, text) in req.networks.iter().enumerate() {
        if let Some(text) = text {
            let name = format!("etc/systemd/network/10-orbivisor-eth{i}.network");
            put(&name, text, 0o644)?;
        }
    }
    if req.own_kernel || req.fresh {
        mask(root, &OWN_KERNEL_MASKED)?;
    }
    if !req.fresh {
        return Ok(());
    }

    // VM 디스크의 이름표를 찾는 줄이 남으면 부팅이 실패한다.
    put("etc/fstab", "", 0o644)?;
    put("etc/cloud/cloud-init.disabled", "", 0o644)?;
    let wants = root.join(LOCAL_UNITS).join("multi-user.target.wants");
    fs::create_dir_all(&wants)?;
    put(
        "etc/systemd/system/orbivisor-host-keys.service",
        HOST_KEYS,
        0o644,
    )?;
    link(
        "../orbivisor-host-keys.service",
        &wants.join("orbivisor-host-keys.service"),
    )?;
    mask(root, &MASKED)?;

    put(
        "etc/systemd/network/99-orbivisor-default.network",
        OTHER_NICS,
        0o644,
    )?;
    put(
        "etc/systemd/system/systemd-networkd-wait-online.service.d/orbivisor.conf",
        NETWORK_WAIT,
        0o644,
    )?;
    if root
        .join(SYSTEM_UNITS)
        .join("systemd-networkd.service")
        .exists()
    {
        link(
            "/usr/lib/systemd/system/systemd-networkd.service",
            &wants.join("systemd-networkd.service"),
        )?;
    }

    if !req.ssh_keys.is_empty() {
        let dir = root.join("root/.ssh");
        fs::create_dir_all(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        let keys = req.ssh_keys.join("\n") + "\n";
        put("root/.ssh/authorized_keys", &keys, 0o600)?;
    }
    let shadow = fs::read_to_string(root.join("etc/shadow"))?;
    let shadow = with_password(&shadow, req.password_hash.as_deref())?;
    put("etc/shadow", &shadow, 0o600)
}

/// 있는 서비스만 가린다.
fn mask(root: &Path, names: &[&str]) -> io::Result<()> {
    for name in names {
        if root.join(SYSTEM_UNITS).join(name).exists() {
            link(root, "/dev/null", &root.join(LOCAL_UNITS).join(name))?;
        }
    }
    Ok(())
}

/// `shadow`에서 root의 비밀번호를 `hash`로 바꾼다. 없으면 비밀번호로 못 들어가게 한다.
fn with_password(shadow: &str, hash: Option<&str>) -> io::Result<String> {
    let valid = |h: &str| h.starts_with('$') && !h.contains([':', '\n']);
    if !hash.is_none_or(valid) {
        return Err(refused("the password is not a crypt hash"));
    }
    let hash = hash.unwrap_or("*");
    Ok(shadow
        .lines()
        .map(|line| match line.strip_prefix("root:") {
            Some(rest) => {
                let others = rest.split_once(':').map_or("::::::", |(_, r)| r);
                format!("root:{hash}:{others}\n")
            }
            None => format!("{line}\n"),
        })
        .collect())
}

/// 있던 것(링크도)을 지우고 새 파일로 쓴다.
fn put(root: &Path, path: &Path, text: &str, mode: u32) -> io::Result<()> {
    remove(root, path)?;
    let write = || {
        let mut file = fs::File::options()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(path)?;
        file.write_all(text.as_bytes())?;
        file.set_permissions(fs::Permissions::from_mode(mode))
    };
    write().map_err(at(path))
}

fn link(root: &Path, target: &str, path: &Path) -> io::Result<()> {
    remove(root, path)?;
    symlink(target, path).map_err(at(path))
}

/// `root` 안의 `path`를 비운다. 디렉터리면 지우지 않고 옆으로 옮긴다.
fn remove(root: &Path, path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        for dir in parent.ancestors().take_while(|d| d.starts_with(root)) {
            unlock(dir);
        }
        fs::create_dir_all(parent).map_err(at(parent))?;
    }
    let removed = match fs::symlink_metadata(path) {
        Err(e) => Err(e),
        Ok(m) => {
            if !m.is_symlink() {
                unlock(path);
            }
            if m.is_dir() {
                let mut aside = path.as_os_str().to_owned();
                aside.push(".orbivisor-old");
                fs::rename(path, aside)
            } else {
                fs::remove_file(path)
            }
        }
    };
    match removed {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(at(path)(e)),
        _ => Ok(()),
    }
}

/// 어느 파일에서 실패했는지 적는다.
fn at(path: &Path) -> impl Fn(io::Error) -> io::Error {
    move |e| io::Error::new(e.kind(), format!("{}: {e}", path.display()))
}

/// 자기 커널의 root는 `chattr +i`·`+a`를 걸 수 있다. 풀지 않으면 고치지 못한다. 못 풀면 뒤의 일이 까닭을 알린다.
#[cfg(target_os = "linux")]
fn unlock(path: &Path) {
    use rustix::fs::{IFlags, Mode, OFlags, ioctl_getflags, ioctl_setflags, open};
    let how = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let locks = IFlags::IMMUTABLE | IFlags::APPEND;
    if let Ok(file) = open(path, how, Mode::empty())
        && let Ok(flags) = ioctl_getflags(&file)
        && flags.intersects(locks)
    {
        let _ = ioctl_setflags(&file, flags - locks);
    }
}

#[cfg(not(target_os = "linux"))]
fn unlock(_: &Path) {}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::MetadataExt;

    use super::*;

    fn request() -> Settings {
        Settings {
            fresh: true,
            own_kernel: false,
            hostname: "web-1".into(),
            ssh_keys: vec!["ssh-ed25519 AAAA a".into(), "ssh-ed25519 BBBB b".into()],
            password_hash: None,
            networks: vec![Some("first\n".into()), Some("second\n".into())],
        }
    }

    /// Ubuntu 묶음에서 우리가 고치는 곳
    fn system(root: &Path) {
        for d in [
            "etc/ssh",
            "etc/systemd/system",
            "root",
            "usr/lib/systemd/system",
            "usr/bin",
        ] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        for (name, text) in [
            ("usr/lib/systemd/systemd", ""),
            ("usr/lib/systemd/system/systemd-networkd.service", ""),
            ("usr/lib/systemd/system/snapd.service", ""),
            ("etc/fstab", "LABEL=cloudimg-rootfs / ext4 defaults 0 1\n"),
            ("etc/hostname", "ubuntu\n"),
            ("etc/hosts", "127.0.0.1 localhost\n"),
            ("etc/machine-id", "0123456789abcdef0123456789abcdef\n"),
            ("etc/ssh/ssh_host_rsa_key", "shared"),
            (
                "etc/shadow",
                "root:$6$old:19000:0:99999:7:::\ndaemon:*:19000:0:99999:7:::\n",
            ),
        ] {
            fs::write(root.join(name), text).unwrap();
        }
    }

    #[test]
    fn the_root_becomes_this_container() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        system(root);
        personalise(root, &request()).unwrap();
        let read = |p: &str| fs::read_to_string(root.join(p)).unwrap();
        assert_eq!(read("etc/hostname"), "web-1\n");
        assert_eq!(read("etc/hosts"), "127.0.0.1 localhost\n127.0.1.1 web-1\n");
        // 두 컨테이너가 같은 id나 같은 SSH 호스트 키를 갖지 않는다.
        assert_eq!(
            (read("etc/fstab"), read("etc/machine-id")),
            ("".into(), "".into())
        );
        assert!(!root.join("etc/ssh/ssh_host_rsa_key").exists());
        assert!(read("etc/systemd/system/orbivisor-host-keys.service").contains("ssh-keygen -A"));
        assert!(root.join("etc/cloud/cloud-init.disabled").exists());
        // 비밀번호를 주지 않으면 이미지의 것도 못 쓴다.
        assert!(read("etc/shadow").starts_with("root:*:19000:"));
        assert!(read("etc/shadow").contains("\ndaemon:*:"));
        let keys = root.join("root/.ssh/authorized_keys");
        assert_eq!(fs::read_to_string(&keys).unwrap().lines().count(), 2);
        assert_eq!(fs::metadata(&keys).unwrap().mode() & 0o777, 0o600);
        assert_eq!(
            fs::metadata(root.join("root/.ssh")).unwrap().mode() & 0o777,
            0o700
        );
        for (i, text) in request().networks.iter().enumerate() {
            let name = format!("etc/systemd/network/10-orbivisor-eth{i}.network");
            assert_eq!(Some(read(&name)), *text);
        }
        // 나중에 더한 NIC도 주소를 받는다.
        let others = read("etc/systemd/network/99-orbivisor-default.network");
        assert!(others.contains("Name=eth*") && others.contains("DHCP=yes"));
        let wants = root.join("etc/systemd/system/multi-user.target.wants");
        assert!(fs::symlink_metadata(wants.join("systemd-networkd.service")).is_ok());
        // 컨테이너에서는 되지 않고 끄기만 30초 늦춘다.
        let masked = fs::read_link(root.join("etc/systemd/system/snapd.service")).unwrap();
        assert_eq!(masked, Path::new("/dev/null"));
        // 주소를 받지 못해도 로그인 화면을 2분 기다리게 하지 않는다.
        let wait = read("etc/systemd/system/systemd-networkd-wait-online.service.d/orbivisor.conf");
        assert_eq!(wait, "[Service]\nTimeoutStartSec=20\n");
    }

    /// 복제하거나 되살린 루트: 이름과 id, 준 네트워크만 바꾸고 사용자가 고친 것은 둔다.
    #[test]
    fn a_copied_root_gets_a_new_identity_and_keeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        system(root);
        personalise(root, &request()).unwrap();
        let write = |p: &str, text: &str| {
            remove(root, &root.join(p)).unwrap();
            fs::write(root.join(p), text).unwrap();
        };
        write("etc/hosts", "127.0.1.1 web-1\n10.0.0.9 db\n");
        write("etc/fstab", "tmpfs /tmp tmpfs defaults 0 0\n");
        write("etc/shadow", "root:$6$mine:1:0:99999:7:::\n");
        write("etc/machine-id", "0123456789abcdef0123456789abcdef\n");
        write("etc/ssh/ssh_host_rsa_key", "of the source");
        let copy = Settings {
            fresh: false,
            hostname: "web-2".into(),
            ssh_keys: Vec::new(),
            networks: vec![None, Some("new\n".into())],
            ..request()
        };
        personalise(root, &copy).unwrap();
        let read = |p: &str| fs::read_to_string(root.join(p)).unwrap();
        assert_eq!(read("etc/hostname"), "web-2\n");
        assert_eq!(read("etc/hosts"), "10.0.0.9 db\n127.0.1.1 web-2\n");
        assert_eq!(read("etc/machine-id"), "");
        assert!(!root.join("etc/ssh/ssh_host_rsa_key").exists());
        assert!(read("etc/fstab").contains("/tmp"));
        assert!(read("etc/shadow").starts_with("root:$6$mine:"));
        assert!(read("root/.ssh/authorized_keys").contains("AAAA a"));
        let network = |i| read(&format!("etc/systemd/network/10-orbivisor-eth{i}.network"));
        assert_eq!((network(0), network(1)), ("first\n".into(), "new\n".into()));
    }

    /// 원본 컨테이너가 심은 파이프나 큰 파일을 읽느라 멈추지 않는다.
    #[test]
    fn a_strange_hosts_file_is_replaced_without_reading_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        system(root);
        let hosts = root.join("etc/hosts");
        for huge in [true, false] {
            fs::remove_file(&hosts).unwrap();
            if huge {
                fs::write(&hosts, "10.0.0.9 db\n".repeat(100_000)).unwrap();
            } else {
                let made = std::process::Command::new("mkfifo").arg(&hosts).status();
                assert!(made.unwrap().success());
            }
            let (done, wait) = std::sync::mpsc::channel();
            let to = root.to_path_buf();
            std::thread::spawn(move || {
                personalise(&to, &request()).unwrap();
                done.send(()).unwrap();
            });
            wait.recv_timeout(std::time::Duration::from_secs(10))
                .expect("it waits for the pipe");
            assert_eq!(fs::read_to_string(&hosts).unwrap(), "127.0.1.1 web-1\n");
        }
    }

    /// 새로 만드는 것은 나중에 강한 격리로 올릴 수 있으므로 멀티패스도 가린다. 복제한 것은 자기 커널이 있을 때만이다.
    #[test]
    fn multipath_is_masked_where_it_would_fail() {
        for (own_kernel, fresh) in [(false, false), (false, true), (true, true), (true, false)] {
            let dir = tempfile::tempdir().unwrap();
            system(dir.path());
            let unit = "systemd/system/multipathd.service";
            fs::write(dir.path().join("usr/lib").join(unit), "").unwrap();
            let settings = Settings {
                own_kernel,
                fresh,
                ..request()
            };
            personalise(dir.path(), &settings).unwrap();
            let masked = fs::read_link(dir.path().join("etc").join(unit)).is_ok();
            assert_eq!(masked, own_kernel || fresh, "{own_kernel} {fresh}");
        }
    }

    #[test]
    fn a_password_is_set_only_as_a_hash() {
        let dir = tempfile::tempdir().unwrap();
        system(dir.path());
        let mut req = request();
        req.password_hash = Some("$6$salt$hash".into());
        personalise(dir.path(), &req).unwrap();
        let shadow = fs::read_to_string(dir.path().join("etc/shadow")).unwrap();
        assert!(shadow.starts_with("root:$6$salt$hash:19000:"));
        for bad in ["$6$a:0", "$6$a\nx:y", "plain"] {
            req.password_hash = Some(bad.into());
            assert!(personalise(dir.path(), &req).is_err(), "{bad:?}");
        }
    }

    /// 이미지가 심어 둔 링크를 따라가지 않고 파일을 새로 만든다.
    #[test]
    fn links_in_the_image_are_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        fs::create_dir(&root).unwrap();
        system(&root);
        let victim = dir.path().join("victim");
        fs::write(&victim, "keep").unwrap();
        for name in ["etc/hostname", "etc/fstab", "etc/machine-id"] {
            fs::remove_file(root.join(name)).unwrap();
            symlink(&victim, root.join(name)).unwrap();
        }
        personalise(&root, &request()).unwrap();
        assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
        assert_eq!(
            fs::read_to_string(root.join("etc/hostname")).unwrap(),
            "web-1\n"
        );
    }

    /// 손님이 파일 자리에 디렉터리를 두어도 복제와 복원이 된다. 그 안의 것은 옆에 남는다.
    #[test]
    fn a_directory_in_the_way_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        system(root);
        for name in ["etc/hostname", "etc/ssh/ssh_host_rsa_key"] {
            fs::remove_file(root.join(name)).unwrap();
            fs::create_dir(root.join(name)).unwrap();
            fs::write(root.join(name).join("mine"), "x").unwrap();
        }
        personalise(root, &request()).unwrap();
        let read = |p: &str| fs::read_to_string(root.join(p)).unwrap();
        assert_eq!(read("etc/hostname"), "web-1\n");
        assert_eq!(read("etc/hostname.orbivisor-old/mine"), "x");
        assert!(!root.join("etc/ssh/ssh_host_rsa_key").exists());
    }

    #[test]
    fn a_failure_names_the_file() {
        let dir = tempfile::tempdir().unwrap();
        system(dir.path());
        fs::write(dir.path().join("etc/systemd/network"), "").unwrap();
        let e = personalise(dir.path(), &request()).unwrap_err();
        assert!(e.to_string().contains("etc/systemd/network"), "{e}");
    }

    #[test]
    fn an_application_image_is_refused_with_the_reason() {
        let dir = tempfile::tempdir().unwrap();
        let e = personalise(dir.path(), &request()).unwrap_err();
        assert!(e.to_string().contains("no systemd"), "{e}");
    }
}
