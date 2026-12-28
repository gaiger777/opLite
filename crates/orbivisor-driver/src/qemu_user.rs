//! VM QEMU의 사용자 내리기(계획 98-5). QEMU는 root로 떠서 디스크·tap·소켓을 다 연 뒤(`-run-with user=`, 옛 QEMU는
//! `-runas`) 권한 없는 사용자가 된다. 그 뒤 QEMU가 경로로 여는 것(이주 TLS 자격 증명, 받는 소켓 디렉터리, 통로 소켓)은
//! 그 사용자의 그룹에만 연다([`grant`]).

use std::path::Path;

/// VM QEMU가 돌 사용자
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum QemuUser {
    /// root 그대로(설정이 비었거나, opld가 root가 아니거나, Linux가 아님)
    #[default]
    Root,
    /// 켠 뒤 이 사용자로 내린다
    Drop {
        name: String,
        uid: u32,
        gid: u32,
        /// `-run-with user=`(QEMU 9.1+)를 받는다. 아니면 `-runas`.
        run_with: bool,
    },
    /// 설정한 사용자로 내릴 수 없다(사용자가 없음, QEMU가 못 함): VM을 켜지 않는다(몰래 root로 돌리지 않는다).
    Unavailable(String),
}

impl QemuUser {
    /// 내리는 사용자의 그룹
    pub fn gid(&self) -> Option<u32> {
        match self {
            Self::Drop { gid, .. } => Some(*gid),
            _ => None,
        }
    }

    /// QEMU 명령줄에 더할 인자
    pub(crate) fn args(&self) -> Vec<String> {
        match self {
            // 숫자로 준다: 이름이면 QEMU가 내리기 전에 NSS(systemd userdb)를 묻는데, SELinux로 가른 QEMU(계획 98-6)에는
            // 그 소켓이 닫혀 있다.
            Self::Drop {
                uid,
                gid,
                run_with: true,
                ..
            } => vec!["-run-with".into(), format!("user={uid}:{gid}")],
            Self::Drop { name, .. } => vec!["-runas".into(), name.clone()],
            _ => Vec::new(),
        }
    }
}

/// 설정한 사용자 `name`(빈 문자열 = root 그대로)을 이 노드의 QEMU `qemu`로 내릴 수 있는지 본다. Linux에서 opld가 root일
/// 때만 내린다.
pub async fn resolve(qemu: &Path, name: &str) -> QemuUser {
    if name.is_empty() || !cfg!(target_os = "linux") || !rustix::process::geteuid().is_root() {
        return QemuUser::Root;
    }
    let Some((uid, gid)) = lookup(name) else {
        return QemuUser::Unavailable(format!(
            "the QEMU user {name:?} does not exist on this node (create it with `useradd --system --no-create-home --shell /usr/sbin/nologin {name}`, or set [hypervisor] qemu_user = \"\" to run QEMU as root)"
        ));
    };
    if uid == 0 {
        return QemuUser::Root;
    }
    let accepts = crate::file_restore::qemu_accepts;
    let run_with = accepts(qemu, &["-run-with", &format!("user={name}")]).await;
    if !run_with && !accepts(qemu, &["-runas", name]).await {
        return QemuUser::Unavailable(format!(
            "this QEMU cannot run VMs as {name:?} (neither -run-with nor -runas works); set [hypervisor] qemu_user = \"\" to run QEMU as root"
        ));
    }
    QemuUser::Drop {
        name: name.into(),
        uid,
        gid,
        run_with,
    }
}

/// 이 노드의 사용자 `name`의 번호
pub(crate) fn uid(name: &str) -> Option<u32> {
    lookup(name).map(|(uid, _)| uid)
}

/// 사용자 `name`의 uid·gid(passwd)
fn lookup(name: &str) -> Option<(u32, u32)> {
    let c = std::ffi::CString::new(name).ok()?;
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buf = vec![0 as libc::c_char; 4096];
    let mut out: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: 버퍼와 결과 포인터는 이 함수 안에서 살아 있고, 성공하면 `out`은 `pw`를 가리킨다.
    let rc =
        unsafe { libc::getpwnam_r(c.as_ptr(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) };
    (rc == 0 && !out.is_null()).then_some((pw.pw_uid, pw.pw_gid))
}

/// `path`를 root:`gid`, 권한 `mode`로 둔다: 내린 QEMU가 그룹으로 읽거나(이주 TLS) 소켓을 만들거나(받는 디렉터리) 붙는다
/// (통로 소켓). 조상 디렉터리도 지나갈 수 있게 한다([`traverse`]).
pub(crate) fn grant(path: &Path, gid: u32, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    traverse(path, gid)?;
    std::os::unix::fs::chown(path, Some(0), Some(gid))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

/// `path`의 조상 디렉터리를 그룹 `gid`가 지나갈 수 있게 한다: 남이 지나갈 수 없는(o+x 없음) 디렉터리는 그룹을 `gid`로
/// 바꾸고 g+x를 더한다(읽기는 주지 않는다).
fn traverse(path: &Path, gid: u32) -> std::io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    for dir in path
        .ancestors()
        .skip(1)
        .filter(|d| !d.as_os_str().is_empty())
    {
        let meta = std::fs::metadata(dir)?;
        let mode = meta.mode() & 0o7777;
        if mode & 0o001 != 0 || (meta.gid() == gid && mode & 0o010 != 0) {
            continue;
        }
        std::os::unix::fs::chown(dir, None, Some(gid))?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode | 0o010))?;
    }
    Ok(())
}

/// 이주·NBD TLS 자격 증명 `src`(데이터 디렉터리 안 — 내린 QEMU는 닿지 못한다)를 `dst`(root:`gid` 0750, 파일 0640)에
/// 복사한다. 읽는 QEMU가 반쯤 쓴 파일을 보지 않게 파일마다 새 이름으로 쓴 뒤 바꾼다.
pub(crate) fn copy_tls(src: &Path, dst: &Path, gid: u32) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    grant(dst, gid, 0o750)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        let tmp = dst.join(format!(".{}.tmp", name.to_string_lossy()));
        std::fs::copy(entry.path(), &tmp)?;
        grant(&tmp, gid, 0o640)?;
        std::fs::rename(&tmp, dst.join(&name))?;
    }
    Ok(())
}

/// Ceph 클라이언트 `user`(`client.` 없이)의 키(base64). 키링 자리는 `ceph-conf`가 설정 `conf`(없으면 Ceph 기본)로 푼 것
/// 가운데 처음 읽히는 것이다. 사용자를 내린 QEMU에 실행 중 붙이는 RBD 디스크에 쓴다(켤 때는 root인 QEMU가 키링을 읽는다).
pub(crate) async fn rbd_key(user: &str, conf: Option<&str>) -> Result<String, crate::DriverError> {
    let mut cmd = tokio::process::Command::new("ceph-conf");
    cmd.args(["--name", &format!("client.{user}")]);
    if let Some(conf) = conf {
        cmd.args(["-c", conf]);
    }
    let out = cmd
        .args(["--lookup", "keyring"])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output()
        .await?;
    if !out.status.success() {
        return Err(crate::DriverError::ToolFailed {
            tool: "ceph-conf",
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    let paths = String::from_utf8_lossy(&out.stdout);
    for path in paths
        .trim()
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        if let Ok(text) = std::fs::read_to_string(path)
            && let Some(key) = keyring_key(&text, user)
        {
            return Ok(key);
        }
    }
    Err(crate::DriverError::Rbd(format!(
        "no key for client.{user} in its keyrings ({})",
        paths.trim()
    )))
}

/// 키링 글 `text`에서 `[client.<user>]`의 `key`
fn keyring_key(text: &str, user: &str) -> Option<String> {
    let section = format!("[client.{user}]");
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line == section;
        } else if inside
            && let Some((name, value)) = line.split_once('=')
            && name.trim() == "key"
        {
            return Some(value.trim().to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_key_of_the_client_section() {
        let text = "[client.admin]\n\tkey = QUFB\n\tcaps mon = \"allow *\"\n[client.orbivisor]\n\tkey = QkJC==\n";
        assert_eq!(keyring_key(text, "orbivisor").as_deref(), Some("QkJC=="));
        assert_eq!(keyring_key(text, "admin").as_deref(), Some("QUFB"));
        assert_eq!(keyring_key(text, "other"), None);
    }

    #[test]
    fn drop_arguments() {
        let user = |run_with| QemuUser::Drop {
            name: "orbivisor-qemu".into(),
            uid: 990,
            gid: 990,
            run_with,
        };
        assert_eq!(user(true).args(), ["-run-with", "user=990:990"]);
        assert_eq!(user(false).args(), ["-runas", "orbivisor-qemu"]);
        assert!(QemuUser::Root.args().is_empty());
        assert_eq!(user(true).gid(), Some(990));
        assert_eq!(QemuUser::Unavailable("x".into()).gid(), None);
    }

    #[test]
    fn root_is_found_and_strangers_are_not() {
        assert_eq!(lookup("root"), Some((0, 0)));
        assert_eq!(lookup("no-such-user-98"), None);
    }

    #[tokio::test]
    async fn an_empty_name_keeps_root() {
        assert_eq!(
            resolve(Path::new("/nonexistent/qemu"), "").await,
            QemuUser::Root
        );
    }
}
