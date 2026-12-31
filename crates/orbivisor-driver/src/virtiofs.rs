//! 공유 폴더(계획 194 2부)를 게스트에 잇는 virtiofsd. 폴더마다 유닛 하나 `opl-fs-<vm>-<n>.service`이고, 노드의 파일을 여는 것은 이
//! 유닛뿐이다. 폴더 하나만 보고 네트워크가 없다. 게스트의 모든 사용자는 [`USER`]에게 준 번호(2,000,000,000번부터) 안으로 옮겨져, 게스트의
//! root가 노드의 root가 되지 못한다.
//!
//! 소켓은 유닛의 실행 디렉터리(`0700`)에 있다. QEMU는 그 경로에 닿지 않고, 데몬이 이은 연결을 넘겨받는다. virtiofsd는 연결 하나만
//! 받고 그것이 끊기면 끝나므로, QEMU가 끝나거나 뜨지 못하면 유닛도 끝난다.
//!
//! Orbivisor가 만든 CephFS의 폴더는 켤 때 여기서 마운트하고, 쓰는 VM이 없으면 opld의 풀 고리가 뗀다([`hold_mounts`]).

use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use orbivisor_types::numa::CpuSet;
use orbivisor_types::share::{RuntimeShare, ShareMount};
use tokio::process::Command;
use uuid::Uuid;

use crate::error::DriverError;
use crate::mounts::{
    MOUNTINFO, cephfs_mount_args, cephfs_mount_error, cephfs_mount_points, cephfs_secret_file,
};

/// virtiofsd(Rocky·Debian `virtiofsd` 꾸러미)
pub const VIRTIOFSD: &str = "/usr/libexec/virtiofsd";
/// 유닛의 사용자. 꾸러미가 만들고 `/etc/subuid`·`/etc/subgid`에 2,000,000,000번부터 65,536개를 준다.
pub const USER: &str = "orbivisor-share";
/// 실시간 마이그레이션(`find-paths`)과 주인 하나로 보이기(`--translate-uid`)를 함께 확인한 가장 낮은 버전
const MIN_VERSION: (u32, u32) = (1, 13);
/// 따로 마운트한 폴더들을 두는 디렉터리(`{mount_root}/shares/{공유 폴더 id}`)
pub const SHARES_DIR: &str = "shares";
/// `mount`를 기다리는 시간
const MOUNT_TIMEOUT: Duration = Duration::from_secs(30);
/// 소켓이 생기기를 기다리는 시간
const START_TIMEOUT: Duration = Duration::from_secs(5);
/// 유닛 안에서 공유 폴더가 보이는 자리. 데이터 디렉터리는 root만 들어갈 수 있으므로(0700) [`USER`]는 풀의 경로를 지나지 못한다.
/// systemd가 유닛을 띄우며 폴더 하나만 여기에 붙인다.
const INSIDE: &str = "/mnt";
/// 번호 옮기기에서 "모든 번호"
const EVERY_ID: u32 = u32::MAX;

/// 마운트를 보고 virtiofsd를 띄우는 일과 마운트를 떼는 일이 겹치지 않게 한다. 겹치면 막 뗀 빈 폴더를 게스트에 보이고, 게스트가 쓴 것은
/// 노드의 디스크에 남는다.
static MOUNTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn name(vm: Uuid, index: usize) -> String {
    format!("opl-fs-{vm}-{index}")
}

fn socket(unit: &str) -> PathBuf {
    Path::new("/run").join(unit).join("s")
}

/// VM `vm`의 `index`번째 공유 폴더의 virtiofsd를 띄우고 이은 연결을 준다. 남은 유닛은 먼저 끝낸다. `cpus`는 고정한 VM의 도우미
/// 스레드가 도는 CPU다. `label`은 이 연결을 물려받을 QEMU의 SELinux 문맥(가르지 않으면 없음)이다: opld 문맥의 소켓이면 커널이 QEMU를
/// 띄울 때 감사 기록 없이 /dev/null로 바꾼다.
pub(crate) async fn start(
    vm: Uuid,
    index: usize,
    share: &RuntimeShare,
    cpus: Option<&CpuSet>,
    label: Option<&str>,
) -> Result<OwnedFd, DriverError> {
    let unit = name(vm, index);
    stop(&unit).await;
    let failed =
        |why: String| DriverError::StartFailed(format!("shared folder {:?}: {why}", share.tag));
    let _guard = MOUNTS.lock().await;
    if let Some(m) = &share.mount {
        mount(m, &share.dir).await.map_err(failed)?;
    }
    check_dir(&share.dir).await.map_err(failed)?;
    let out = Command::new("systemd-run")
        .args(unit_args(&unit, share, cpus))
        .arg(VIRTIOFSD)
        .args(daemon_args(&unit, share))
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| failed(format!("cannot run systemd-run: {e}")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(failed(stderr.trim().to_string()));
    }
    let path = socket(&unit);
    let connected = tokio::time::timeout(START_TIMEOUT, async {
        loop {
            // 이 노드의 소켓이라 바로 붙거나 실패한다. vhost-user는 QEMU와 virtiofsd가 막히는 소켓으로 주고받는다.
            match crate::selinux::with_socket_label(label, || UnixStream::connect(&path)) {
                Ok(s) => return s,
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    });
    match connected.await {
        Ok(stream) => Ok(stream.into()),
        Err(_) => {
            let why = last_words(&unit).await;
            stop(&unit).await;
            Err(failed(format!("virtiofsd did not start: {why}")))
        }
    }
}

/// 폴더 자리가 심볼릭 링크가 아닌 디렉터리인지. 저장소 서버의 다른 사용자가 링크로 바꿔 두면 노드의 디렉터리를 게스트에 보이게 된다.
async fn check_dir(dir: &Path) -> Result<(), String> {
    let meta = tokio::time::timeout(MOUNT_TIMEOUT, tokio::fs::symlink_metadata(dir))
        .await
        .map_err(|_| "the storage does not respond".to_string())?
        .map_err(|e| format!("cannot open the folder in its storage pool: {e}"))?;
    if !meta.is_dir() {
        return Err("its place in the storage pool is not a directory".into());
    }
    Ok(())
}

/// `m`을 `dir`에 마운트한다. 이미 마운트했으면(다른 VM이 쓰는 중) 그대로 쓴다.
async fn mount(m: &ShareMount, dir: &Path) -> Result<(), String> {
    let mounts = std::fs::read_to_string(MOUNTINFO).map_err(|e| format!("{MOUNTINFO}: {e}"))?;
    // mountinfo는 실제 경로를 적는다. 마운트 지점은 stat하지 않고(MDS가 멈추면 끝나지 않는다) 그 위의 로컬 디렉터리만 바꾼다.
    let real = dir
        .parent()
        .and_then(|p| std::fs::canonicalize(p).ok())
        .zip(dir.file_name())
        .map(|(parent, name)| parent.join(name));
    if cephfs_mount_points(&mounts).contains(real.as_deref().unwrap_or(dir)) {
        return Ok(());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let secret = cephfs_secret_file(m.conf.as_deref(), &m.user);
    let secret = secret.exists().then_some(secret.as_path());
    let conf = m.conf.as_deref();
    let args = cephfs_mount_args(&m.fs, Some(&m.path), &m.user, conf, secret, dir);
    let mut cmd = Command::new("mount");
    cmd.args(args);
    let out = cmd.stdin(Stdio::null()).kill_on_drop(true).output();
    let out = tokio::time::timeout(MOUNT_TIMEOUT, out)
        .await
        .map_err(|_| "mount timed out".to_string())?
        .map_err(|e| format!("cannot run mount: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    Err(cephfs_mount_error(stderr.trim().to_string()))
}

/// 공유 폴더의 마운트를 떼고 그 자리를 지우는 동안 쥔다. 켜는 중인 VM이 있으면 기다린다.
pub async fn hold_mounts() -> tokio::sync::MutexGuard<'static, ()> {
    MOUNTS.lock().await
}

/// VM `vm`에 남은 virtiofsd들을 끝낸다. 보통은 QEMU와 함께 이미 끝났다.
pub(crate) async fn terminate(vm: Uuid) {
    let prefix = format!("opl-fs-{vm}-");
    let dirs = std::fs::read_dir("/run").into_iter().flatten().flatten();
    for unit in dirs.filter_map(|d| d.file_name().into_string().ok()) {
        if unit.starts_with(&prefix) {
            stop(&unit).await;
        }
    }
}

/// VM `vm`의 공유 폴더 `count`개 가운데 유닛이 끝난 것. systemd가 유닛과 함께 실행 디렉터리를 지운다.
pub(crate) fn stopped(vm: Uuid, count: usize) -> Vec<usize> {
    let gone = |i: &usize| !Path::new("/run").join(name(vm, *i)).exists();
    (0..count).filter(gone).collect()
}

async fn stop(unit: &str) {
    crate::qemu::clear_stale_scope(&format!("{unit}.service")).await;
}

/// 뜨지 못한 유닛이 남긴 마지막 말
async fn last_words(unit: &str) -> String {
    let out = Command::new("journalctl")
        .args(["-u", unit, "-n", "3", "-o", "cat", "--no-pager"])
        .stdin(Stdio::null())
        .output()
        .await;
    let text = out.map_or(String::new(), |o| {
        String::from_utf8_lossy(&o.stdout).into_owned()
    });
    let words: Vec<&str> = text.lines().map(str::trim).collect();
    words.join(" | ")
}

/// 유닛의 속성. `NoNewPrivileges`·`ProtectKernelLogs`·`ProtectKernelTunables`·`ProtectHostname`은 쓸 수 없다: 앞의 것은
/// `newuidmap`의 파일 권한을, 나머지는 virtiofsd가 이름공간 안에 `/proc`을 새로 마운트하는 것을 막아 뜨지 않는다(설계 §7의 실험).
/// 대신 가질 수 있는 권한을 `newuidmap`이 쓰는 둘로 줄인다.
fn unit_args(unit: &str, share: &RuntimeShare, cpus: Option<&CpuSet>) -> Vec<String> {
    let dir = share.dir.display();
    let bind = if share.read_only {
        format!("BindReadOnlyPaths={dir}:{INSIDE}")
    } else {
        format!("BindPaths={dir}:{INSIDE}")
    };
    let mut args = vec![
        "--quiet".into(),
        "--collect".into(),
        format!("--unit={unit}"),
    ];
    args.extend(
        [
            &format!("User={USER}"),
            &format!("RuntimeDirectory={unit}"),
            "RuntimeDirectoryMode=0700",
            "CapabilityBoundingSet=CAP_SETUID CAP_SETGID",
            "ProtectSystem=strict",
            &bind,
            "ProtectHome=yes",
            "ProtectProc=invisible",
            "ProtectControlGroups=yes",
            "ProtectKernelModules=yes",
            "ProtectClock=yes",
            "PrivateTmp=yes",
            "PrivateNetwork=yes",
            "PrivateIPC=yes",
            "DevicePolicy=closed",
            "RestrictAddressFamilies=AF_UNIX",
            "RestrictNamespaces=user mnt pid net",
            "RestrictRealtime=yes",
            "RestrictSUIDSGID=yes",
            "LockPersonality=yes",
            "MemoryDenyWriteExecute=yes",
            "SystemCallFilter=@system-service @mount @setuid",
            // 죽이지 않고 거절한다: 파일 핸들이 있는 파일 시스템(CephFS 등)에서 virtiofsd가 시작할 때 `open_by_handle_at`이 되는지
            // 불러 본다. 필터가 없어도 커널이 같은 `EPERM`을 준다.
            "SystemCallErrorNumber=EPERM",
            "MemoryMax=512M",
            "TasksMax=64",
            "LimitNOFILE=1000000",
            // QEMU의 스코프와 같다: 노드가 꺼질 때 VM보다 먼저, 망이 끊긴 뒤에 멈추지 않는다.
            "Before=orbivisord.service",
            "After=network-online.target remote-fs.target",
        ]
        .map(|p| format!("--property={p}")),
    );
    args.extend(cpus.map(|c| format!("--property=CPUAffinity={c}")));
    args
}

/// virtiofsd의 인자
fn daemon_args(unit: &str, share: &RuntimeShare) -> Vec<String> {
    let map = format!(":0:{}:65536:", crate::ceph::subvolume::SHARE_UID);
    let mut args = vec![
        format!("--socket-path={}", socket(unit).display()),
        format!("--shared-dir={INSIDE}"),
        "--sandbox=namespace".into(),
        format!("--uid-map={map}"),
        format!("--gid-map={map}"),
        // 열어 둔 파일을 받는 쪽이 경로로 다시 연다. 그사이 없어진 파일만 게스트에 오류가 나고 이동은 이어 간다.
        "--migration-mode=find-paths".into(),
        "--migration-on-error=guest-error".into(),
    ];
    if share.read_only {
        args.push("--readonly".into());
    }
    // 주인 하나로 보이기: 게스트의 누가 만들어도 폴더의 주인(이름공간 안의 0번)이 되고, 게스트에는 모두 이 번호로 보인다.
    if let Some(owner) = share.owner {
        for (kind, id) in [("uid", owner.uid), ("gid", owner.gid)] {
            args.push(format!("--translate-{kind}=squash-guest:0:0:{EVERY_ID}"));
            args.push(format!("--translate-{kind}=squash-host:0:{id}:{EVERY_ID}"));
        }
    }
    args
}

/// 이 노드가 공유 폴더를 쓸 수 있는지. 아니면 까닭.
pub async fn supported() -> Result<(), String> {
    let out = Command::new(VIRTIOFSD)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| format!("cannot run {VIRTIOFSD}: {e}; install the virtiofsd package"))?;
    check_version(&String::from_utf8_lossy(&out.stdout))?;
    for file in ["/etc/subuid", "/etc/subgid"] {
        check_ids(&std::fs::read_to_string(file).unwrap_or_default(), file)?;
    }
    Ok(())
}

fn check_version(text: &str) -> Result<(), String> {
    let version = text.split_whitespace().last().unwrap_or_default();
    let mut parts = version.split('.').map(|p| p.parse::<u32>().ok());
    let read = parts.next().flatten().zip(parts.next().flatten());
    let (major, minor) = MIN_VERSION;
    match read {
        Some(v) if v >= MIN_VERSION => Ok(()),
        Some(_) => Err(format!(
            "virtiofsd {version} is too old; shared folders need {major}.{minor} or newer"
        )),
        None => Err(format!("cannot read the virtiofsd version from {text:?}")),
    }
}

/// `/etc/subuid`·`/etc/subgid`가 [`USER`]에게 쓸 번호를 주었는지
fn check_ids(text: &str, file: &str) -> Result<(), String> {
    let first = crate::ceph::subvolume::SHARE_UID;
    let given = text.lines().any(|line| {
        let mut f = line.split(':');
        let user = f.next();
        let start = f.next().and_then(|n| n.parse::<u32>().ok());
        let count = f.next().and_then(|n| n.trim().parse::<u32>().ok());
        user == Some(USER) && start == Some(first) && count.is_some_and(|c| c >= 65_536)
    });
    if given {
        return Ok(());
    }
    Err(format!("{file} does not give {USER} the ids from {first}"))
}

#[cfg(test)]
mod tests {
    use orbivisor_types::share::ShareOwner;

    use super::*;

    fn share() -> RuntimeShare {
        RuntimeShare {
            tag: "data".into(),
            dir: "/var/lib/orbivisor/pools/p/shares/s".into(),
            mount: None,
            read_only: false,
            owner: None,
        }
    }

    #[test]
    fn the_unit_sees_one_folder_and_no_network() {
        let cpus = "0-1".parse().unwrap();
        let args = unit_args("opl-fs-x-0", &share(), Some(&cpus));
        for want in [
            "--unit=opl-fs-x-0",
            "--property=User=orbivisor-share",
            "--property=RuntimeDirectoryMode=0700",
            "--property=CapabilityBoundingSet=CAP_SETUID CAP_SETGID",
            "--property=ProtectSystem=strict",
            "--property=BindPaths=/var/lib/orbivisor/pools/p/shares/s:/mnt",
            "--property=PrivateNetwork=yes",
            "--property=DevicePolicy=closed",
            "--property=SystemCallErrorNumber=EPERM",
            "--property=MemoryMax=512M",
            "--property=Before=orbivisord.service",
            "--property=CPUAffinity=0-1",
        ] {
            assert!(args.iter().any(|a| a == want), "{want}");
        }
        // virtiofsd가 뜨지 않는 속성들
        for bad in [
            "NoNewPrivileges",
            "ProtectKernelLogs",
            "ProtectKernelTunables",
            "ProtectHostname",
        ] {
            assert!(!args.iter().any(|a| a.contains(bad)), "{bad}");
        }
    }

    #[test]
    fn guest_ids_stay_inside_the_ids_of_the_share_user() {
        assert_eq!(
            daemon_args("opl-fs-x-0", &share()),
            [
                "--socket-path=/run/opl-fs-x-0/s",
                "--shared-dir=/mnt",
                "--sandbox=namespace",
                "--uid-map=:0:2000000000:65536:",
                "--gid-map=:0:2000000000:65536:",
                "--migration-mode=find-paths",
                "--migration-on-error=guest-error",
            ]
        );
    }

    #[test]
    fn read_only_and_one_owner_are_kept_by_the_daemon() {
        let mut s = share();
        s.read_only = true;
        s.owner = Some(ShareOwner {
            uid: 1000,
            gid: 1001,
        });
        let args = daemon_args("u", &s);
        assert_eq!(
            args[7..],
            [
                "--readonly",
                "--translate-uid=squash-guest:0:0:4294967295",
                "--translate-uid=squash-host:0:1000:4294967295",
                "--translate-gid=squash-guest:0:0:4294967295",
                "--translate-gid=squash-host:0:1001:4294967295",
            ]
        );
        let unit = unit_args("u", &s, None);
        assert!(!unit.iter().any(|a| a.contains("=BindPaths")));
        assert!(unit.iter().any(|a| a.contains("=BindReadOnlyPaths")));
    }

    #[tokio::test]
    async fn a_link_in_the_place_of_the_folder_is_refused() {
        let t = tempfile::tempdir().unwrap();
        assert!(check_dir(t.path()).await.is_ok());
        let link = t.path().join("link");
        std::os::unix::fs::symlink("/etc", &link).unwrap();
        let e = check_dir(&link).await.unwrap_err();
        assert!(e.contains("not a directory"), "{e}");
        assert!(check_dir(&t.path().join("none")).await.is_err());
    }

    #[test]
    fn an_old_virtiofsd_is_refused_with_its_version() {
        assert!(check_version("virtiofsd 1.13.3\n").is_ok());
        assert!(check_version("virtiofsd 2.0.0\n").is_ok());
        let e = check_version("virtiofsd 1.12.0\n").unwrap_err();
        assert!(e.contains("1.12.0") && e.contains("1.13"), "{e}");
        assert!(check_version("").is_err());
    }

    #[test]
    fn the_share_user_needs_its_ids() {
        let ok = "admin:524288:65536\norbivisor-share:2000000000:65536\n";
        assert!(check_ids(ok, "/etc/subuid").is_ok());
        for bad in [
            "",
            "admin:2000000000:65536\n",
            "orbivisor-share:2000000000:1\n",
            "orbivisor-share:200000:65536\n",
        ] {
            let e = check_ids(bad, "/etc/subuid").unwrap_err();
            assert!(e.contains("/etc/subuid"), "{e}");
        }
    }
}
