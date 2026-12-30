//! 공유 폴더(계획 194 2부) 가운데 Orbivisor가 만들지 않은 CephFS와 NFS의 것: `{풀}/shares/{id}`. 관리자 키가 없어 크기 제한과
//! 스냅샷은 없다. 폴더의 주인은 게스트의 root가 옮겨지는 번호([`SHARE_UID`])다. 서버가 root를 막으면(`root_squash`·`all_squash`)
//! 그 번호의 사용자로 만들고 지운다. 모두 멱등이다.

use std::io::ErrorKind;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};

use rustix::fs::{self, AtFlags, Mode, OFlags};

use crate::ceph::subvolume::SHARE_UID;
use crate::error::DriverError;

/// 풀 안에서 공유 폴더들을 두는 디렉터리
pub(super) const DIR: &str = "shares";
/// 쓸 수 있는지 볼 때 만들었다 지우는 폴더
const PROBE: &str = ".orbivisor-probe";

/// 폴더의 주인이 될 사용자와, 그 사용자로 명령을 부르는 도구
pub(super) struct Owner {
    pub uid: u32,
    pub gid: u32,
    pub setpriv: PathBuf,
}

impl Default for Owner {
    fn default() -> Self {
        Self {
            uid: SHARE_UID,
            gid: SHARE_UID,
            setpriv: "setpriv".into(),
        }
    }
}

impl Owner {
    /// `dir` 안에서 이 사용자로 명령을 부른다. 이 사용자는 `dir`의 위를 지나지 못할 수 있으므로 인자는 `dir`에서 본 이름이다.
    async fn run(&self, dir: &Path, tool: &'static str, args: &[&str]) -> Result<(), DriverError> {
        let mut cmd = tokio::process::Command::new(&self.setpriv);
        cmd.args([
            format!("--reuid={}", self.uid),
            format!("--regid={}", self.gid),
            "--clear-groups".into(),
            "--".into(),
            tool.into(),
        ]);
        done(cmd.args(args).current_dir(dir), tool).await
    }
}

async fn done(cmd: &mut tokio::process::Command, tool: &'static str) -> Result<(), DriverError> {
    let out = cmd
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output()
        .await?;
    if out.status.success() {
        return Ok(());
    }
    Err(DriverError::ToolFailed {
        tool,
        stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
    })
}

/// `at` 안의 디렉터리 `name`을 없으면 만들고 연다. 저장소 서버의 다른 사용자가 그 자리에 심어 둔 심볼릭 링크는 따라가지 않는다:
/// 따라가면 root가 노드의 디렉터리의 주인과 권한을 바꾼다.
fn make(at: &OwnedFd, name: &str) -> std::io::Result<OwnedFd> {
    match fs::mkdirat(at, name, Mode::from_raw_mode(0o700)) {
        Err(rustix::io::Errno::EXIST) => {}
        r => r?,
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    match fs::openat(at, name, flags, Mode::empty()) {
        Err(rustix::io::Errno::LOOP | rustix::io::Errno::NOTDIR) => Err(std::io::Error::other(
            format!("{name:?} in the storage pool is not a directory"),
        )),
        r => Ok(r?),
    }
}

fn mode(dir: &OwnedFd, mode: u16) -> std::io::Result<()> {
    Ok(fs::fchmod(dir, Mode::from_raw_mode(mode.into()))?)
}

/// root로 만든 결과
enum Made {
    /// 주인까지 바꿨다.
    Owned,
    /// 서버가 root를 막는다. 그 사용자로 만들어야 한다.
    Squashed,
}

fn make_as_root(root: &Path, name: &str, uid: u32, gid: u32) -> std::io::Result<Made> {
    let new = root.join(DIR).symlink_metadata().is_err();
    let root = std::fs::File::open(root)?.into();
    let shares = make(&root, DIR)?;
    if new {
        // 이름(id)을 다른 사용자가 훑어보지 못한다.
        mode(&shares, 0o711)?;
    }
    let made = make(&shares, name).and_then(|dir| {
        std::os::unix::fs::fchown(&dir, Some(uid), Some(gid))?;
        mode(&dir, 0o755)
    });
    match made {
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            // 앞 시도가 그 사용자로 만들어 둔 폴더면 비어 있지 않을 수 있다. 빈 것만 지운다.
            let _ = fs::unlinkat(&shares, name, AtFlags::REMOVEDIR);
            // 그 사용자가 여기에 만들 수 있게 한다. 끈적한 비트가 있어 남의 폴더는 지우지 못한다.
            mode(&shares, 0o1777)?;
            Ok(Made::Squashed)
        }
        r => r.map(|()| Made::Owned),
    }
}

/// `root/shares/name`을 만든다. `owner`가 쓸 수 없으면 까닭을 말하고 빈 폴더를 지운다.
pub(super) async fn create(root: &Path, name: &str, owner: &Owner) -> Result<(), DriverError> {
    let shares = root.join(DIR);
    let dir = shares.join(name);
    let (top, new) = (root.to_path_buf(), name.to_string());
    let (uid, gid) = (owner.uid, owner.gid);
    let made = tokio::task::spawn_blocking(move || make_as_root(&top, &new, uid, gid))
        .await
        .map_err(std::io::Error::other)??;
    let usable = async {
        if matches!(made, Made::Squashed) {
            owner.run(&shares, "mkdir", &["-p", "--", name]).await?;
        }
        let probe = format!("{name}/{PROBE}");
        owner.run(&shares, "mkdir", &["-p", "--", &probe]).await?;
        owner.run(&shares, "rmdir", &["--", &probe]).await
    };
    if let Err(e) = usable.await {
        let _ = std::fs::remove_dir(&dir);
        return Err(DriverError::InvalidSpec(format!(
            "the storage server does not let user {} write in a shared folder ({e})",
            owner.uid
        )));
    }
    Ok(())
}

/// `root/shares/name`을 안의 파일과 함께 지운다. 없으면 할 일이 없다. 심볼릭 링크는 따라가지 않는다.
pub(super) async fn remove(root: &Path, name: &str, owner: &Owner) -> Result<(), DriverError> {
    let shares = root.join(DIR);
    let dir = shares.join(name);
    let args = ["-rf", "--", name];
    let mut rm = tokio::process::Command::new("rm");
    let Err(first) = done(rm.args(args).current_dir(&shares), "rm").await else {
        return Ok(());
    };
    if !shares.exists() {
        return Ok(());
    }
    // 서버가 root를 막는다. 주인인 사용자로 비우고, 폴더 자신은 누구든 지울 수 있는 쪽이 지운다.
    let second = owner.run(&shares, "rm", &args).await;
    let _ = std::fs::remove_dir(&dir);
    if dir.symlink_metadata().is_ok() {
        return Err(second.err().unwrap_or(first));
    }
    Ok(())
}

/// CephFS 폴더가 쓰는 크기. MDS가 하위 폴더까지 모아 둔 값이라 훑지 않는다.
#[cfg(target_os = "linux")]
pub(super) fn used(dir: &Path) -> std::io::Result<Option<u64>> {
    let mut buf = [0u8; 32];
    let n = fs::lgetxattr(dir, "ceph.dir.rbytes", &mut buf)?;
    let text = std::str::from_utf8(&buf[..n]).unwrap_or_default();
    Ok(text.trim_end_matches('\0').parse().ok())
}

#[cfg(not(target_os = "linux"))]
pub(super) fn used(_dir: &Path) -> std::io::Result<Option<u64>> {
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// 사용자를 바꾸지 않고 명령만 부르는 `setpriv`. 부른 명령을 `log`에 적는다.
    fn owner(dir: &Path, uid: u32, body: &str) -> Owner {
        let setpriv = dir.join("setpriv");
        let log = dir.join("log");
        std::fs::write(
            &setpriv,
            format!(
                "#!/bin/sh\nshift 4\necho \"$@\" >> {}\n{body}\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&setpriv, std::fs::Permissions::from_mode(0o755)).unwrap();
        Owner {
            uid,
            gid: my_group(),
            setpriv,
        }
    }

    fn my_group() -> u32 {
        // SAFETY: 인자가 없고 실패하지 않는다.
        unsafe { libc::getegid() }
    }

    fn me() -> u32 {
        // SAFETY: 인자가 없고 실패하지 않는다.
        unsafe { libc::geteuid() }
    }

    fn mode_of(p: &Path) -> u32 {
        p.metadata().unwrap().permissions().mode() & 0o7777
    }

    #[tokio::test]
    async fn a_folder_is_made_once_and_kept_when_made_again() {
        let t = tempfile::tempdir().unwrap();
        let owner = owner(t.path(), me(), "exec \"$@\"");
        create(t.path(), "a", &owner).await.unwrap();
        let dir = t.path().join("shares/a");
        assert_eq!(mode_of(&dir), 0o755);
        assert_eq!(mode_of(&t.path().join("shares")), 0o711);
        std::fs::write(dir.join("kept"), "x").unwrap();
        create(t.path(), "a", &owner).await.unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    }

    /// 시험은 root가 아니므로 남의 번호로 `chown`하면 NFS의 `root_squash`처럼 막힌다.
    #[tokio::test]
    async fn a_server_that_refuses_root_gets_the_folder_from_its_owner() {
        if me() == 0 {
            return;
        }
        let t = tempfile::tempdir().unwrap();
        let owner = owner(t.path(), 100_000, "exec \"$@\"");
        create(t.path(), "a", &owner).await.unwrap();
        assert!(t.path().join("shares/a").is_dir());
        assert_eq!(mode_of(&t.path().join("shares")), 0o1777);
        assert_eq!(
            std::fs::read_to_string(t.path().join("log")).unwrap(),
            "mkdir -p -- a\nmkdir -p -- a/.orbivisor-probe\nrmdir -- a/.orbivisor-probe\n"
        );
    }

    /// 서버에 쓸 수 있는 다른 사용자가 폴더 자리에 링크를 먼저 만들어 두어도, 가리키는 디렉터리의 주인과 권한은 그대로다.
    #[tokio::test]
    async fn a_link_planted_in_the_pool_is_refused() {
        let t = tempfile::tempdir().unwrap();
        let owner = owner(t.path(), me(), "exec \"$@\"");
        create(t.path(), "a", &owner).await.unwrap();
        let victim = t.path().join("victim");
        std::fs::create_dir(&victim).unwrap();
        std::fs::set_permissions(&victim, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink(&victim, t.path().join("shares/b")).unwrap();
        let e = create(t.path(), "b", &owner).await.unwrap_err();
        assert!(e.to_string().contains("not a directory"), "{e}");
        assert_eq!(mode_of(&victim), 0o700);

        let other = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(&victim, other.path().join("shares")).unwrap();
        assert!(create(other.path(), "a", &owner).await.is_err());
        assert_eq!(mode_of(&victim), 0o700);
        assert_eq!(std::fs::read_dir(&victim).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn a_folder_nobody_can_write_is_refused_and_removed() {
        let t = tempfile::tempdir().unwrap();
        let owner = owner(t.path(), me(), "echo denied >&2; exit 1");
        let e = create(t.path(), "a", &owner).await.unwrap_err();
        assert!(e.to_string().contains("denied"), "{e}");
        assert!(!t.path().join("shares/a").exists());
    }

    #[tokio::test]
    async fn removing_empties_the_folder_but_not_what_its_links_point_at() {
        let t = tempfile::tempdir().unwrap();
        let owner = owner(t.path(), me(), "exec \"$@\"");
        remove(t.path(), "a", &owner).await.unwrap();
        create(t.path(), "a", &owner).await.unwrap();
        create(t.path(), "b", &owner).await.unwrap();
        let shares = t.path().join("shares");
        std::fs::write(shares.join("b/kept"), "x").unwrap();
        std::fs::create_dir(shares.join("a/in")).unwrap();
        std::os::unix::fs::symlink(shares.join("b"), shares.join("a/in/link")).unwrap();
        remove(t.path(), "a", &owner).await.unwrap();
        assert!(!shares.join("a").exists());
        assert!(shares.join("b/kept").exists());
        remove(t.path(), "a", &owner).await.unwrap();
    }
}
