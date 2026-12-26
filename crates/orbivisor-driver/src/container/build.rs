//! 컨테이너의 루트 볼륨 만들기: 포맷하고, 이미지 묶음을 풀고, 다 되면 이름표를 붙인다. 묶음은 믿지 않는다. 푸는 프로세스는 컨테이너와 같은
//! 권한 없는 사용자 이름공간에서 새 루트로 `chroot`한 뒤에 읽기 시작하므로, 무엇이 들었든 그 볼륨 밖에는 쓸 곳이 없다.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use crate::error::DriverError;

/// 도우미의 하위 명령(`orbivisord container-unpack`). 표준 입력으로 [`RootfsRequest`]를 받는다.
pub const CONTAINER_UNPACK_COMMAND: &str = "container-unpack";
/// 만들기 하나의 시간 한도(초)
const TIME_LIMIT_S: u32 = 600;

/// 루트 하나를 만드는 데 드는 것
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RootfsRequest {
    /// 체크섬을 확인한 이미지 묶음(`tar`, `tar.xz`, `tar.gz`). 없으면 볼륨에 이미 있는 루트(복제·복원한 것)를 고친다.
    pub archive: Option<PathBuf>,
    /// 볼륨의 파일이나 블록 장치. `archive`가 있으면 있던 내용은 지워진다.
    pub volume: PathBuf,
    pub hostname: String,
    /// root의 SSH 공개 키(`archive`가 있을 때만)
    pub ssh_keys: Vec<String>,
    /// root 비밀번호의 crypt 해시(`archive`가 있을 때만). 없으면 비밀번호로 들어가지 못한다.
    pub password_hash: Option<String>,
    /// NIC마다 systemd-networkd 설정(`eth0`부터). None이면 루트에 있는 것을 둔다.
    pub networks: Vec<Option<String>>,
}

/// 볼륨 `volume_id`에 루트를 만들거나 있는 루트를 고친다. 만들다 실패하거나 도중에 죽으면 볼륨에 이름표가 없어 켜지지 않는다. `exe`는
/// `orbivisord`다.
pub async fn build_rootfs(
    exe: &Path,
    volume_id: Uuid,
    req: &RootfsRequest,
) -> Result<(), DriverError> {
    let unit = format!("opl-rootfs-{volume_id}.service");
    // 앞 데몬이 하던 것이 남아 있으면 멈추고 처음부터 한다.
    crate::qemu::clear_stale_scope(&unit).await;
    let mut child = tokio::process::Command::new("systemd-run")
        .args(service_args(&unit))
        .arg("--")
        .arg(exe)
        .arg(CONTAINER_UNPACK_COMMAND)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let request = serde_json::to_vec(req).map_err(std::io::Error::other)?;
    if let Some(mut stdin) = child.stdin.take() {
        // 도우미가 먼저 죽었으면 까닭은 아래 stderr에 있다.
        let _ = stdin.write_all(&request).await;
    }
    let out = child.wait_with_output().await?;
    if out.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&out.stderr);
    let why = text
        .lines()
        .find_map(|l| l.strip_prefix(FAILED))
        .map_or_else(
            || {
                format!(
                    "the helper ended early ({}; the limit is {TIME_LIMIT_S} s)",
                    out.status
                )
            },
            str::to_string,
        );
    Err(DriverError::ToolFailed {
        tool: "building the container root",
        stderr: why,
    })
}

/// 앞 데몬이 띄운 도우미를 멈춘다.
pub(super) async fn stop_unfinished() {
    let _ = tokio::process::Command::new("systemctl")
        .args(["stop", "--quiet", "opl-rootfs-*.service"])
        .stderr(Stdio::null())
        .status()
        .await;
}

/// 도우미가 까닭을 적는 줄의 앞
const FAILED: &str = "orbivisor: ";

fn service_args(unit: &str) -> Vec<String> {
    [
        "--quiet".into(),
        "--collect".into(),
        "--wait".into(),
        "--pipe".into(),
        format!("--unit={unit}"),
        format!("--property=RuntimeMaxSec={TIME_LIMIT_S}"),
        // 마운트할 자리. 도우미가 죽어도 systemd가 치운다. 컨테이너의 사용자가 지나가야 해 0711이다.
        format!(
            "--property=RuntimeDirectory={}",
            unit.trim_end_matches(".service")
        ),
        "--property=RuntimeDirectoryMode=0711".into(),
        "--property=PrivateNetwork=yes".into(),
        "--property=PrivateMounts=yes".into(),
        "--property=NoNewPrivileges=yes".into(),
        "--property=MemoryMax=1G".into(),
        "--property=TasksMax=64".into(),
        "--property=SystemCallFilter=~@module @reboot @swap @clock @raw-io @debug @obsolete bpf"
            .into(),
        "--property=SystemCallErrorNumber=EPERM".into(),
    ]
    .into()
}

/// 도우미의 본체. 표준 입력에서 할 일을 읽고, 실패하면 까닭을 표준 오류에 적는다.
#[cfg(target_os = "linux")]
pub fn unpack_helper() -> Result<(), String> {
    helper::run().inspect_err(|e| eprintln!("{FAILED}{e}"))
}

#[cfg(target_os = "linux")]
mod helper {
    use std::fs::File;
    use std::io::{self, Read, Seek, Write};
    use std::process::Command;

    use rustix::process::{WaitOptions, waitpid};

    use super::super::ids::{UID_COUNT, UidRanges};
    use super::super::rootfs::{FINISHED_LABEL, finished, mount_args};
    use super::super::unpack::{MAX_FILES, personalise, unpack};
    use super::*;

    pub(super) fn run() -> Result<(), String> {
        let req: RootfsRequest =
            serde_json::from_reader(io::stdin()).map_err(|e| format!("bad request: {e}"))?;
        let archive = match &req.archive {
            Some(path) => {
                Some(File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?)
            }
            // 우리가 만들지 않은 파일 시스템은 마운트하지 않는다.
            None if !finished(&req.volume).map_err(|e| e.to_string())? => {
                return Err("the volume does not hold a container root".into());
            }
            None => None,
        };
        let base = UidRanges::of_host()
            .for_unpacking()
            .ok_or("this node has no free user ID range")?;
        let is_file = req.volume.metadata().map_err(|e| e.to_string())?.is_file();
        if archive.is_some() {
            tool(
                Command::new("mkfs.ext4")
                    .args(["-q", "-F", "-m", "0"])
                    .arg(&req.volume),
            )?;
        }
        let mount = std::env::var_os("RUNTIME_DIRECTORY")
            .map(PathBuf::from)
            .ok_or("the helper has no runtime directory")?;
        tool(Command::new("mount").args(mount_args(&req.volume, is_file, base, None, &mount)))?;
        let fresh = archive.is_some();
        let unpacked = confined(base, || match archive {
            Some(archive) => inside(archive, &mount, &req),
            None => {
                enter(&mount)?;
                personalise(Path::new("/"), &req).map_err(|e| e.to_string())
            }
        });
        // 내려야 다 쓰인다. 실패했어도 내린다.
        let down = tool(Command::new("umount").arg(&mount));
        unpacked?;
        down?;
        if fresh {
            tool(Command::new("e2label").arg(&req.volume).arg(FINISHED_LABEL))?;
        }
        let volume = File::open(&req.volume).map_err(|e| e.to_string())?;
        volume.sync_all().map_err(|e| e.to_string())
    }

    fn enter(mount: &Path) -> Result<(), String> {
        std::os::unix::fs::chroot(mount).map_err(|e| format!("chroot: {e}"))?;
        std::env::set_current_dir("/").map_err(|e| e.to_string())
    }

    /// 묶음을 풀고 고친다(권한 없는 이름공간 안).
    fn inside(archive: File, mount: &Path, req: &RootfsRequest) -> Result<(), String> {
        // 압축은 `chroot`하기 전에 노드의 프로그램으로 푼다. 그 프로그램도 이 이름공간의 권한뿐이다.
        let (mut plain, mut child) = decompress(archive).map_err(|e| e.to_string())?;
        enter(mount)?;
        let root = Path::new("/");
        let unpacked = unpack(&mut plain, root, MAX_FILES, true);
        // 묶음 뒤의 채움까지 읽어야 압축 프로그램이 정상으로 끝난다.
        let drained = unpacked.and_then(|()| io::copy(&mut plain, &mut io::sink()));
        drop(plain);
        let status = child.as_mut().map(|c| c.wait()).transpose();
        match drained {
            Err(e) if e.raw_os_error() == Some(libc::ENOSPC) => {
                return Err("the image does not fit in the volume; use a larger disk".into());
            }
            Err(e) => return Err(full_reason(&e)),
            Ok(_) => {}
        }
        match status {
            Ok(Some(s)) if !s.success() => return Err("the image archive is damaged".into()),
            Err(e) => return Err(e.to_string()),
            _ => {}
        }
        personalise(root, req).map_err(|e| e.to_string())
    }

    /// `tar`는 바깥 오류에 "무엇을 하다"만 적고 까닭은 안에 둔다.
    fn full_reason(e: &io::Error) -> String {
        let mut text = e.to_string();
        let mut source = std::error::Error::source(e);
        while let Some(s) = source {
            let s_text = s.to_string();
            if s_text.contains("No space left") {
                return "the image does not fit in the volume; use a larger disk".into();
            }
            if !text.contains(&s_text) {
                text += &format!(": {s_text}");
            }
            source = s.source();
        }
        text
    }

    type Plain = (Box<dyn Read>, Option<std::process::Child>);

    fn decompress(mut archive: File) -> io::Result<Plain> {
        let mut magic = [0u8; 6];
        let n = archive.read(&mut magic)?;
        archive.rewind()?;
        let tool = match &magic[..n] {
            [0xfd, b'7', b'z', b'X', b'Z', 0] => "xz",
            [0x1f, 0x8b, ..] => "gzip",
            _ => return Ok((Box::new(archive), None)),
        };
        let mut child = Command::new(tool)
            .arg("-dc")
            .stdin(archive)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| io::Error::new(e.kind(), format!("cannot run {tool}: {e}")))?;
        let out = child.stdout.take().expect("piped");
        Ok((
            Box::new(io::BufReader::with_capacity(1 << 20, out)),
            Some(child),
        ))
    }

    fn tool(command: &mut Command) -> Result<(), String> {
        let name = command.get_program().to_string_lossy().into_owned();
        let out = command
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("cannot run {name}: {e}"))?;
        if out.status.success() {
            return Ok(());
        }
        Err(format!(
            "{name} failed: {}",
            crate::net::failure_text(&out.stderr, out.status)
        ))
    }

    /// `work`를 새 사용자 이름공간의 자식에서 돌린다. 안의 0~65535번이 노드에서는 `base`부터이고, 노드의 다른 UID는 없다.
    fn confined(base: u32, work: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        let pipe = || io::pipe().map_err(|e| e.to_string());
        let ((mut ready, mut unshared), (mut mapped, mut map)) = (pipe()?, pipe()?);
        let (mut why, mut tell) = pipe()?;
        // SAFETY: 이 프로세스에는 스레드가 하나뿐이다(하위 명령이 런타임을 띄우기 전에 여기로 온다). 자식은 평범한 코드를 돌리고
        // `_exit`로 끝난다.
        let child = unsafe { libc::fork() };
        if child == 0 {
            drop((ready, map, why));
            let result = (|| {
                // SAFETY: 스레드가 하나뿐인 자식에서 부른다.
                if unsafe { libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWIPC) } != 0 {
                    let e = io::Error::last_os_error();
                    return Err(format!("cannot create a user namespace: {e}"));
                }
                unshared.write_all(b"1").map_err(|e| e.to_string())?;
                mapped.read_exact(&mut [0]).map_err(|e| e.to_string())?;
                become_root().map_err(|e| format!("cannot switch the user: {e}"))?;
                work()
            })();
            if let Err(e) = &result {
                let _ = tell.write_all(e.as_bytes());
            }
            // SAFETY: 부모의 정리 코드를 돌리지 않고 끝낸다.
            unsafe { libc::_exit(result.is_err().into()) }
        }
        if child < 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        drop((unshared, mapped, tell));
        if ready.read_exact(&mut [0]).is_ok() {
            for file in ["uid_map", "gid_map"] {
                std::fs::write(
                    format!("/proc/{child}/{file}"),
                    format!("0 {base} {UID_COUNT}"),
                )
                .map_err(|e| format!("cannot map the user IDs: {e}"))?;
            }
            map.write_all(b"1").map_err(|e| e.to_string())?;
        }
        let mut text = String::new();
        let _ = why.read_to_string(&mut text);
        let pid = rustix::process::Pid::from_raw(child).expect("fork gives a positive pid");
        let status = waitpid(Some(pid), WaitOptions::empty()).map_err(|e| e.to_string())?;
        match status.and_then(|(_, s)| s.exit_status()) {
            Some(0) => Ok(()),
            _ if text.is_empty() => Err("the unpacking process was killed".into()),
            _ => Err(text),
        }
    }

    fn become_root() -> io::Result<()> {
        // SAFETY: 스레드가 하나뿐인 자식의 사용자를 바꾼다.
        let done = unsafe {
            libc::setgroups(0, std::ptr::null()) == 0
                && libc::setresgid(0, 0, 0) == 0
                && libc::setresuid(0, 0, 0) == 0
        };
        if done {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 푸는 도우미의 격리. 하나라도 빠지면 받은 묶음을 노드의 권한으로 다룬다.
    #[test]
    fn the_helper_is_confined() {
        let args = service_args("orbivisor-rootfs-1.service");
        for want in [
            "--unit=orbivisor-rootfs-1.service",
            "--property=RuntimeMaxSec=600",
            "--property=RuntimeDirectory=orbivisor-rootfs-1",
            "--property=PrivateNetwork=yes",
            "--property=PrivateMounts=yes",
            "--property=NoNewPrivileges=yes",
            "--property=MemoryMax=1G",
            "--property=TasksMax=64",
        ] {
            assert!(args.iter().any(|a| a == want), "{want}");
        }
        let calls = args
            .iter()
            .find(|a| a.contains("SystemCallFilter=~"))
            .unwrap();
        for group in ["@module", "@reboot", "@raw-io", "bpf"] {
            assert!(calls.contains(group), "{group}");
        }
    }
}
