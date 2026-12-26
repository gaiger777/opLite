//! 이미지 묶음(tar)을 새 루트에 풀고 이 컨테이너에 맞게 고친다. 권한 없는 이름공간 안에서 그 루트로 `chroot`한 도우미가 부른다
//! ([`super::build`]). 여기의 검사는 그 안쪽의 한 겹이다.

use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Component, Path};

use tar::EntryType;

use super::build::RootfsRequest;

/// 묶음 하나의 파일 수 상한
pub(super) const MAX_FILES: u64 = 2_000_000;

/// `archive`를 `root` 아래에 푼다. `own`이면 주인과 확장 속성도 되살린다.
pub(super) fn unpack(archive: impl Read, root: &Path, limit: u64, own: bool) -> io::Result<()> {
    let mut archive = tar::Archive::new(archive);
    archive.set_preserve_permissions(true);
    archive.set_preserve_ownerships(own);
    archive.set_unpack_xattrs(own);
    for (n, entry) in archive.entries()?.enumerate() {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let bad = |why: &str| Err(refused(format!("{why}: {:?}", path.display().to_string())));
        if n as u64 >= limit {
            return bad("the image has too many files");
        }
        if !stays_inside(&path) {
            return bad("the image has a file outside its root");
        }
        // 컨테이너는 자기 `/dev`를 따로 받는다.
        let mut parts = path.components().filter(|c| *c != Component::CurDir);
        if parts.next() == Some(Component::Normal("dev".as_ref())) && parts.next().is_some() {
            continue;
        }
        match entry.header().entry_type() {
            EntryType::Regular
            | EntryType::Continuous
            | EntryType::GNUSparse
            | EntryType::Directory
            | EntryType::Symlink => {}
            EntryType::Link => {
                if !entry.link_name()?.is_some_and(|l| stays_inside(&l)) {
                    return bad("the image links to a file outside its root");
                }
            }
            _ => return bad("the image has a device or another special file"),
        }
        if !entry.unpack_in(root)? {
            return bad("the image has a file outside its root");
        }
    }
    Ok(())
}

fn stays_inside(path: &Path) -> bool {
    path.components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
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

/// 따로 적지 않은 NIC(켠 뒤 더한 것)
const OTHER_NICS: &str = "[Match]
Name=eth*

[Network]
DHCP=yes
";

/// `/etc/hosts`를 이어 쓰는 크기의 상한
const MAX_HOSTS: u64 = 1 << 20;

/// 루트에 호스트 이름과 네트워크를 적고 이 컨테이너만의 id를 갖게 한다. 묶음에서 막 푼 루트면 로그인과 부팅 설정도 적는다.
pub(super) fn personalise(root: &Path, req: &RootfsRequest) -> io::Result<()> {
    if !root.join("usr/lib/systemd/systemd").exists() && !root.join("lib/systemd/systemd").exists()
    {
        return Err(refused(
            "the image has no systemd; use a system image, not an application image",
        ));
    }
    let put = |name: &str, text: &str, mode: u32| put(&root.join(name), text, mode);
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
            fs::remove_file(entry.path())?;
        }
    }
    for (i, text) in req.networks.iter().enumerate() {
        if let Some(text) = text {
            let name = format!("etc/systemd/network/10-orbivisor-eth{i}.network");
            put(&name, text, 0o644)?;
        }
    }
    if req.archive.is_none() {
        return Ok(());
    }

    // VM 디스크의 이름표를 찾는 줄이 남으면 부팅이 실패한다.
    put("etc/fstab", "", 0o644)?;
    put("etc/cloud/cloud-init.disabled", "", 0o644)?;
    let units = Path::new("etc/systemd/system");
    let wants = root.join(units).join("multi-user.target.wants");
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
    let system = Path::new("usr/lib/systemd/system");
    for name in MASKED {
        if root.join(system).join(name).exists() {
            link("/dev/null", &root.join(units).join(name))?;
        }
    }

    put(
        "etc/systemd/network/99-orbivisor-default.network",
        OTHER_NICS,
        0o644,
    )?;
    if root.join(system).join("systemd-networkd.service").exists() {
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
fn put(path: &Path, text: &str, mode: u32) -> io::Result<()> {
    remove(path)?;
    let mut file = fs::File::options()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)?;
    file.write_all(text.as_bytes())?;
    file.set_permissions(fs::Permissions::from_mode(mode))
}

fn link(target: &str, path: &Path) -> io::Result<()> {
    remove(path)?;
    symlink(target, path)
}

fn remove(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::MetadataExt;

    use tar::{Builder, Header};

    use super::*;

    /// (이름, 종류, 내용이나 링크 대상)
    fn archive(entries: &[Item]) -> Vec<u8> {
        let mut tar = Builder::new(Vec::new());
        for (name, kind, text) in entries {
            let mut h = Header::new_gnu();
            h.set_entry_type(*kind);
            h.set_mode(0o755);
            // 라이브러리가 막는 이름도 그대로 적는다.
            h.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            let link = matches!(kind, EntryType::Symlink | EntryType::Link);
            if link {
                h.as_old_mut().linkname[..text.len()].copy_from_slice(text.as_bytes());
            }
            let body = if link { "" } else { text };
            h.set_size(body.len() as u64);
            h.set_cksum();
            tar.append(&h, body.as_bytes()).unwrap();
        }
        tar.into_inner().unwrap()
    }

    type Item<'a> = (&'a str, EntryType, &'a str);

    const FILE: EntryType = EntryType::Regular;
    const LINK: EntryType = EntryType::Symlink;

    fn try_unpack(root: &Path, entries: &[Item], limit: u64) -> io::Result<()> {
        unpack(archive(entries).as_slice(), root, limit, false)
    }

    #[test]
    fn bad_archives_are_refused_and_write_nothing_outside() {
        let hard = EntryType::Link;
        let cases: &[(&str, &[Item])] = &[
            ("up", &[("../out", FILE, "x")]),
            ("up inside", &[("a/../../out", FILE, "x")]),
            ("absolute", &[("/out", FILE, "x")]),
            (
                "through a link",
                &[("d", LINK, "OUTSIDE"), ("d/out", FILE, "x")],
            ),
            (
                "through a relative link",
                &[("d", LINK, ".."), ("d/out", FILE, "x")],
            ),
            ("hard link", &[("h", hard, "../secret"), ("h", FILE, "x")]),
            ("absolute hard link", &[("h", hard, "/etc/passwd")]),
            ("char device", &[("etc/mem", EntryType::Char, "")]),
            ("block device", &[("disk", EntryType::Block, "")]),
            ("fifo", &[("pipe", EntryType::Fifo, "")]),
        ];
        for (what, entries) in cases {
            let dir = tempfile::tempdir().unwrap();
            let outside = dir.path().canonicalize().unwrap();
            let root = outside.join("root");
            fs::create_dir(&root).unwrap();
            fs::write(outside.join("secret"), "keep").unwrap();
            let entries: Vec<_> = entries
                .iter()
                .map(|&(n, k, t)| (n, k, t.replace("OUTSIDE", outside.to_str().unwrap())))
                .collect();
            let entries: Vec<_> = entries
                .iter()
                .map(|(n, k, t)| (*n, *k, t.as_str()))
                .collect();
            let result = try_unpack(&root, &entries, 100);
            assert!(result.is_err(), "{what} was accepted");
            let mut left: Vec<_> = fs::read_dir(&outside)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            left.sort();
            assert_eq!(left, ["root", "secret"], "{what}");
            assert_eq!(fs::read_to_string(outside.join("secret")).unwrap(), "keep");
        }
    }

    #[test]
    fn too_many_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let files = [("a", FILE, ""), ("b", FILE, ""), ("c", FILE, "")];
        assert!(try_unpack(dir.path(), &files, 3).is_ok());
        let e = try_unpack(dir.path(), &files, 2).unwrap_err();
        assert!(e.to_string().contains("too many files"), "{e}");
    }

    /// 배포판의 묶음에는 `/dev`의 장치 파일이 들어 있다. 컨테이너는 자기 `/dev`를 따로 받는다.
    #[test]
    fn a_system_archive_is_unpacked_without_its_devices() {
        let dir = tempfile::tempdir().unwrap();
        let entries = [
            ("./", EntryType::Directory, ""),
            ("dev/", EntryType::Directory, ""),
            ("dev/null", EntryType::Char, ""),
            ("usr/bin/", EntryType::Directory, ""),
            ("bin", LINK, "usr/bin"),
            ("usr/bin/sh", FILE, "shell"),
            ("usr/bin/bash", EntryType::Link, "usr/bin/sh"),
            ("etc/localtime", LINK, "/usr/share/zoneinfo/UTC"),
        ];
        try_unpack(dir.path(), &entries, 100).unwrap();
        assert!(dir.path().join("dev").is_dir() && !dir.path().join("dev/null").exists());
        assert_eq!(
            fs::read_to_string(dir.path().join("bin/bash")).unwrap(),
            "shell"
        );
        assert_eq!(
            fs::metadata(dir.path().join("bin/sh")).unwrap().mode() & 0o777,
            0o755
        );
        let time = fs::read_link(dir.path().join("etc/localtime")).unwrap();
        assert_eq!(time, Path::new("/usr/share/zoneinfo/UTC"));
    }

    fn request() -> RootfsRequest {
        RootfsRequest {
            archive: Some("/img.tar.xz".into()),
            volume: "/vol.raw".into(),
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
    }

    /// 복제하거나 되살린 루트: 이름과 id, 준 네트워크만 바꾸고 사용자가 고친 것은 둔다.
    #[test]
    fn a_copied_root_gets_a_new_identity_and_keeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        system(root);
        personalise(root, &request()).unwrap();
        let write = |p: &str, text: &str| {
            remove(&root.join(p)).unwrap();
            fs::write(root.join(p), text).unwrap();
        };
        write("etc/hosts", "127.0.1.1 web-1\n10.0.0.9 db\n");
        write("etc/fstab", "tmpfs /tmp tmpfs defaults 0 0\n");
        write("etc/shadow", "root:$6$mine:1:0:99999:7:::\n");
        write("etc/machine-id", "0123456789abcdef0123456789abcdef\n");
        write("etc/ssh/ssh_host_rsa_key", "of the source");
        let copy = RootfsRequest {
            archive: None,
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

    #[test]
    fn an_application_image_is_refused_with_the_reason() {
        let dir = tempfile::tempdir().unwrap();
        let e = personalise(dir.path(), &request()).unwrap_err();
        assert!(e.to_string().contains("no systemd"), "{e}");
    }
}
