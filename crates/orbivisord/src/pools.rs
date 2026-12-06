//! 노드별 풀 상태. 이 노드가 쓸 수 있는 풀마다 준비 여부와 용량을 `NodeStatus.pools`에 적는다.
//! NFS 풀은 `{data_dir}/pools/{풀 id}`에 마운트하고, 이 노드가 쓸 수 없게 된 NFS 풀은 언마운트한다.
//! LVM-thin 풀은 `lvs`로 thin pool을, ZFS 풀은 `zfs get`으로 데이터셋을, RBD 풀은 `rbd ls`와
//! `ceph df`로 Ceph 풀을(그 전에 QEMU의 rbd 블록 드라이버를) 확인한다. 공유 LVM 풀은 iSCSI에
//! 로그인하고(있으면) VG 잠금을 시작한 뒤 `vgs`로 공유 VG를 확인한다.
//! opld가 내려가도 마운트는 그대로 둔다.
//!
//! 풀이 놓인 파일시스템·장치(`PoolState.device` — dir 풀은 경로의 `st_dev`, LVM-thin은 VG/thin pool, ZFS는 데이터셋)와
//! 풀 자체의 자료 크기(`data_bytes` — dir 풀은 5분마다 풀 디렉터리 아래를 따로 재고, LVM-thin·ZFS는 사용)도 적는다.
//! `GET /capacity`가 같은 디스크의 풀을 한 번만 센다.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use orbivisor_cluster::types::{NodeId, Rejection};
use orbivisor_cluster::watch::{Watch, WatchEvent};
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_driver::{Capacity, LvInfo, RbdSpace, VgInfo, ZfsDataset};
use orbivisor_types::node::{NodeSpec, NodeStatus, PoolState, SharedVgState};
use orbivisor_types::resource::Kind;
use orbivisor_types::storage::{
    IscsiTarget, PoolBackend, StoragePool, StoragePoolSpec, USAGE_MIN_CHANGE, VolumeSpec, is_shared,
};
use orbivisor_types::vm::{VmPhase, VmSpec};
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use uuid::Uuid;

use crate::metrics::history::PoolLevels;

/// `mount`·`umount`를 기다리는 시간
pub const MOUNT_TIMEOUT: Duration = Duration::from_secs(30);
/// 쓰기 확인과 용량 읽기(LVM-thin은 `lvs`, ZFS는 `zfs get`, RBD는 `rbd ls`와 `ceph df`)를 기다리는 시간. NFS 서버가 멈추면 이 작업이 멈춘다.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
const NFS_UNSUPPORTED: &str = "nfs pools are not supported on macOS";
const LVM_UNSUPPORTED: &str = "lvm-thin pools are not supported on macOS";
const ZFS_UNSUPPORTED: &str = "zfs pools are not supported on macOS";
const RBD_UNSUPPORTED: &str = "rbd pools are not supported on macOS";
const LVM_SHARED_UNSUPPORTED: &str = "lvm-shared pools are not supported on macOS";
/// iSCSI 로그인이나 VG 잠금 시작이 확인 시간 안에 끝나지 않았다(처음 잠금 시작은 오래 걸린다).
const LVM_SHARED_STARTING: &str = "iscsi login or vg lock start in progress";
const QEMU_NO_RBD: &str = "qemu has no rbd block driver";
const LVS_TIMED_OUT: &str = "lvs timed out";
const ZFS_TIMED_OUT: &str = "zfs timed out";
const RBD_TIMED_OUT: &str = "rbd timed out";
const VGS_TIMED_OUT: &str = "vgs timed out";
/// `iscsiadm`의 종료 코드: 세션이 이미 있다(ISCSI_ERR_SESS_EXISTS).
const ISCSI_SESSION_EXISTS: i32 = 15;
/// `iscsiadm -m session`의 종료 코드: 세션이 하나도 없다(ISCSI_ERR_NO_OBJS_FOUND).
const ISCSI_NO_SESSIONS: i32 = 21;
const NFS_NOT_RESPONDING: &str = "nfs server not responding";
const DIR_NOT_RESPONDING: &str = "pool directory not responding";
const MOUNT_IN_PROGRESS: &str = "mount in progress";
/// 마운트에 실패한 뒤 다시 시도하기까지 처음 기다리는 시간. 실패할 때마다 두 배로 늘린다.
const MOUNT_BACKOFF_INITIAL: Duration = Duration::from_secs(15);
const MOUNT_BACKOFF_MAX: Duration = Duration::from_secs(300);
/// 용량이 앞서 적은 값과 이만큼 바뀌어야 노드 상태를 다시 쓴다.
const GIB: u64 = 1 << 30;
/// dir 풀 디렉터리 아래 자료 크기를 다시 재는 간격(디렉터리를 다 도는 일이라 풀 확인보다 드물게)
pub const DATA_EVERY: Duration = Duration::from_secs(300);

/// 풀 디렉터리 확인의 결과: 그 파일시스템의 용량과 장치
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirSpace {
    pub capacity: Capacity,
    /// 그 디렉터리가 놓인 장치(`dev:{st_dev}`). 모르면 없다.
    pub device: Option<String>,
}

/// 마운트와 풀 디렉터리 확인. 테스트는 가짜로 바꾼다.
#[async_trait]
pub trait MountOps: Send + Sync + 'static {
    /// `/proc/self/mountinfo`의 내용
    fn mountinfo(&self) -> std::io::Result<String>;
    /// `mount <args>`. 실패하면 stderr.
    async fn mount(&self, args: &[OsString]) -> Result<(), String>;
    /// `umount <dir>`. 실패하면 stderr.
    async fn umount(&self, dir: &Path) -> Result<(), String>;
    /// `dir`에 `probe` 파일을 만들고 지운 뒤 용량과 장치를 읽는다. 블로킹이고, 멈춘 NFS에서는 끝나지 않을 수 있다.
    fn check(&self, dir: &Path, probe: &str) -> std::io::Result<DirSpace>;
    /// `dir` 아래 파일이 디스크에 차지한 바이트(할당 블록 합, `du`처럼). 같은 장치 안만 돌고 심볼릭 링크를 따르지 않으며
    /// `skip`(같은 파일시스템의 다른 풀)은 세지 않는다. 블로킹이다.
    fn du(&self, dir: &Path, skip: &[PathBuf]) -> std::io::Result<u64>;
    /// `lvs`로 읽은 VG `vg`의 LV `thinpool`. 실패하면 stderr.
    async fn lvm_pool(&self, vg: &str, thinpool: &str) -> Result<LvInfo, String>;
    /// `zfs get`으로 읽은 데이터셋 `dataset`. 실패하면 stderr.
    async fn zfs_dataset(&self, dataset: &str) -> Result<ZfsDataset, String>;
    /// Ceph 풀 `pool`(네임스페이스 `namespace`)에 `rbd ls`로 접근해 보고 `ceph df`로 읽은 공간.
    /// 클라이언트 id `user`, ceph.conf `conf`로 접속한다. 실패하면 stderr.
    async fn rbd_pool(
        &self,
        pool: &str,
        namespace: Option<&str>,
        user: &str,
        conf: Option<&str>,
    ) -> Result<RbdSpace, String>;
    /// Ceph 클러스터의 fsid(`ceph fsid`, 계획 90 §8.4 — 같은 저장소 판정). 클라이언트 id `user`, ceph.conf `conf`로
    /// 접속한다. 읽지 못하면 그 까닭(풀 준비는 막지 않는다).
    async fn ceph_fsid(&self, _user: &str, _conf: Option<&str>) -> Result<String, String> {
        Err("not supported".into())
    }
    /// QEMU에 rbd 블록 드라이버가 있는지. 없으면 그 이유.
    async fn qemu_rbd(&self) -> Result<(), String>;
    /// 타깃 `target`의 세션이 없으면 포털 `portal`에서 찾아 로그인한다. 실패하면 stderr.
    async fn iscsi_login(&self, portal: &str, target: &str) -> Result<(), String>;
    /// VG `vg`의 잠금을 시작한다(`vgchange --lockstart`). 실패하면 stderr.
    async fn lvm_lockstart(&self, vg: &str) -> Result<(), String>;
    /// `vgs`로 읽은 VG `vg`(UUID 포함). 실패하면 stderr.
    async fn lvm_vg(&self, vg: &str) -> Result<VgInfo, String>;
    /// 이 노드의 lvmlockd host_id(`lvmconfig --typeconfig current local/host_id`, 계획 91-4 — 같은 VG를 보는 호스트끼리
    /// 겹치면 안 된다). 정해지지 않았거나 읽지 못하면 그 까닭(풀 준비는 막지 않는다).
    async fn lvm_host_id(&self) -> Result<u16, String> {
        Err("not supported".into())
    }
}

/// 실제 명령과 파일시스템
pub struct SystemMount {
    /// VM을 실행하는 QEMU(rbd 블록 드라이버를 확인한다)
    pub qemu_binary: PathBuf,
}

#[async_trait]
impl MountOps for SystemMount {
    fn mountinfo(&self) -> std::io::Result<String> {
        std::fs::read_to_string(orbivisor_driver::mounts::MOUNTINFO)
    }

    async fn mount(&self, args: &[OsString]) -> Result<(), String> {
        run("mount", args).await
    }

    async fn umount(&self, dir: &Path) -> Result<(), String> {
        run("umount", &[dir.as_os_str().to_owned()]).await
    }

    fn check(&self, dir: &Path, probe: &str) -> std::io::Result<DirSpace> {
        let file = dir.join(probe);
        std::fs::write(&file, b"opl")?;
        std::fs::remove_file(&file)?;
        let st = rustix::fs::statvfs(dir)?;
        let dev = std::os::unix::fs::MetadataExt::dev(&std::fs::metadata(dir)?);
        Ok(DirSpace {
            capacity: Capacity {
                total_bytes: st.f_blocks * st.f_frsize,
                available_bytes: st.f_bavail * st.f_frsize,
            },
            // 같은 파일시스템이면 같은 이름(디스크 묶기의 열쇠): 마운트 원본(`/dev/mapper/rl-root`), 모르면 번호
            device: Some(
                self.mountinfo()
                    .ok()
                    .and_then(|info| {
                        let (major, minor) = orbivisor_driver::mounts::split_dev(dev);
                        orbivisor_driver::mounts::mount_source(&info, major, minor)
                    })
                    .unwrap_or_else(|| format!("dev:{dev}")),
            ),
        })
    }

    fn du(&self, dir: &Path, skip: &[PathBuf]) -> std::io::Result<u64> {
        du(dir, skip)
    }

    async fn lvm_pool(&self, vg: &str, thinpool: &str) -> Result<LvInfo, String> {
        let out = tokio::process::Command::new("lvs")
            .args(["--reportformat", "json", "--units", "b", "--nosuffix", "-o"])
            .arg("lv_name,lv_attr,lv_size,data_percent")
            .arg(format!("{vg}/{thinpool}"))
            // 숫자를 `.`로 쓰고, 물려받은 파일 기술자 경고를 stderr에 섞지 않는다.
            .env("LC_ALL", "C")
            .env("LVM_SUPPRESS_FD_WARNINGS", "1")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|e| format!("cannot run lvs: {e}"))?;
        if !out.status.success() {
            return Err(failure("lvs", &out));
        }
        orbivisor_driver::parse_lvs(&out.stdout)
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|lv| lv.name == thinpool)
            .ok_or_else(|| format!("{vg}/{thinpool} not found"))
    }

    async fn zfs_dataset(&self, dataset: &str) -> Result<ZfsDataset, String> {
        let out = tokio::process::Command::new("zfs")
            .args(["get", "-Hp", "-o", "value", "available,used,type", dataset])
            .env("LC_ALL", "C")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|e| format!("cannot run zfs: {e}"))?;
        if !out.status.success() {
            return Err(failure("zfs", &out));
        }
        orbivisor_driver::parse_zfs_dataset(&out.stdout).map_err(|e| e.to_string())
    }

    async fn rbd_pool(
        &self,
        pool: &str,
        namespace: Option<&str>,
        user: &str,
        conf: Option<&str>,
    ) -> Result<RbdSpace, String> {
        let mut ls = vec!["ls", "--format", "json", "--pool", pool];
        if let Some(ns) = namespace {
            ls.extend(["--namespace", ns]);
        }
        ceph("rbd", user, conf, &ls).await?;
        let df = ceph("ceph", user, conf, &["df", "detail", "--format", "json"]).await?;
        orbivisor_driver::parse_ceph_df(&df, pool).map_err(|e| e.to_string())
    }

    async fn ceph_fsid(&self, user: &str, conf: Option<&str>) -> Result<String, String> {
        let out = ceph("ceph", user, conf, &["fsid", "--format", "json"]).await?;
        orbivisor_driver::parse_ceph_fsid(&out).map_err(|e| e.to_string())
    }

    /// 빠진 인자(풀)로 rbd 드라이브를 열어 본다. 드라이버가 있으면 인자 오류로, 없으면(Homebrew
    /// QEMU, Ubuntu에서 `qemu-block-extra`가 없음) `Unknown driver 'rbd'`로 곧바로 끝난다
    /// ([`qemu_rbd_result`]). `-blockdev`는 드라이버를 찾기 전에 인자를 검사하므로 `-drive`를 쓴다.
    async fn qemu_rbd(&self) -> Result<(), String> {
        let out = tokio::process::Command::new(&self.qemu_binary)
            .args(["-M", "none", "-nodefaults", "-display", "none", "-S"])
            .args(["-drive", RBD_PROBE_DRIVE])
            .env("LC_ALL", "C")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|e| format!("cannot run {}: {e}", self.qemu_binary.display()))?;
        qemu_rbd_result(&String::from_utf8_lossy(&out.stderr))
    }

    /// 세션이 있으면 그대로 둔다. 없으면 sendtargets로 찾은 뒤 로그인하고, 장치 노드가 생길 때까지
    /// 기다린다. 그 사이 다른 쪽이 로그인했으면(세션이 이미 있음) 성공이다. 시간 제한으로 죽이지
    /// 않는다(iscsiadm이 스스로 시간 제한을 둔다).
    async fn iscsi_login(&self, portal: &str, target: &str) -> Result<(), String> {
        let out = run_to_end("iscsiadm", &["-m", "session"]).await?;
        if out.status.code() != Some(ISCSI_NO_SESSIONS) {
            if !out.status.success() {
                return Err(failure("iscsiadm", &out));
            }
            if iscsi_session_present(&String::from_utf8_lossy(&out.stdout), target) {
                return Ok(());
            }
        }
        let discovery = ["-m", "discovery", "-t", "sendtargets", "-p", portal];
        let out = run_to_end("iscsiadm", &discovery).await?;
        if !out.status.success() {
            return Err(failure("iscsiadm", &out));
        }
        let login = ["-m", "node", "-T", target, "-p", portal, "--login"];
        let out = run_to_end("iscsiadm", &login).await?;
        if !out.status.success() && out.status.code() != Some(ISCSI_SESSION_EXISTS) {
            return Err(failure("iscsiadm", &out));
        }
        let out = run_to_end("udevadm", &["settle"]).await?;
        if !out.status.success() {
            return Err(failure("udevadm", &out));
        }
        Ok(())
    }

    /// 처음에는 sanlock 임대 때문에 오래 걸릴 수 있다. 이미 시작했으면 곧바로 끝난다. 시간 제한으로
    /// 죽이지 않는다.
    async fn lvm_lockstart(&self, vg: &str) -> Result<(), String> {
        let out = run_to_end("vgchange", &["--lockstart", vg]).await?;
        if !out.status.success() {
            return Err(failure("vgchange", &out));
        }
        Ok(())
    }

    async fn lvm_vg(&self, vg: &str) -> Result<VgInfo, String> {
        let out = tokio::process::Command::new("vgs")
            .args(["--reportformat", "json", "--units", "b", "--nosuffix", "-o"])
            .arg("vg_name,vg_lock_type,vg_size,vg_free,vg_uuid")
            .arg(vg)
            .env("LC_ALL", "C")
            .env("LVM_SUPPRESS_FD_WARNINGS", "1")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|e| format!("cannot run vgs: {e}"))?;
        if !out.status.success() {
            return Err(failure("vgs", &out));
        }
        orbivisor_driver::parse_vgs(&out.stdout)
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|v| v.name == vg)
            .ok_or_else(|| format!("volume group {vg} not found"))
    }

    async fn lvm_host_id(&self) -> Result<u16, String> {
        let out = run_to_end("lvmconfig", &["--typeconfig", "current", "local/host_id"]).await?;
        if !out.status.success() {
            return Err(failure("lvmconfig", &out));
        }
        parse_lvm_host_id(&String::from_utf8_lossy(&out.stdout))
            .ok_or_else(|| "local/host_id is not set to 1-2000".into())
    }
}

/// `lvmconfig local/host_id`의 출력(`host_id=3`)에서 host_id(1~2000 — lvmlockd sanlock이 받는 범위). 없거나 범위 밖이면 없음.
fn parse_lvm_host_id(out: &str) -> Option<u16> {
    out.lines()
        .filter_map(|l| l.trim().strip_prefix("host_id"))
        .filter_map(|rest| rest.trim_start().strip_prefix('='))
        .filter_map(|v| v.trim().parse::<u16>().ok())
        .find(|id| (1..=2000).contains(id))
}

/// `iscsiadm -m session`의 출력(`tcp: [1] 10.0.0.9:3260,1 iqn.… (non-flash)`)에 타깃 `target`의
/// 세션이 있는지. 포털은 보지 않는다(호스트 이름 포털도 세션에는 주소로 보인다).
fn iscsi_session_present(sessions: &str, target: &str) -> bool {
    sessions
        .lines()
        .any(|l| l.split_whitespace().nth(3) == Some(target))
}

/// 명령을 끝까지 실행해 결과를 돌려준다. 바꾸는 명령이므로 버려져도 죽이지 않는다.
async fn run_to_end(program: &str, args: &[&str]) -> Result<std::process::Output, String> {
    tokio::process::Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .env("LVM_SUPPRESS_FD_WARNINGS", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(|e| format!("cannot run {program}: {e}"))
}

/// QEMU rbd 드라이버 확인에 여는 드라이브(풀·이미지가 빠졌다)
const RBD_PROBE_DRIVE: &str = "driver=rbd,if=none";

/// QEMU rbd 드라이버 확인의 stderr를 읽는다. `Unknown driver 'rbd'`면 드라이버가 없다. rbd 드라이버가
/// 빠진 인자를 알렸으면(QEMU 8.2: `Parameter 'pool' is missing`) 있다. 그 밖의 결과는 확인하지 못한
/// 것이다(있다고 기억하지 않으므로 다음 새로 고침에서 다시 확인한다).
fn qemu_rbd_result(stderr: &str) -> Result<(), String> {
    if stderr.contains("Unknown driver 'rbd'") {
        return Err(QEMU_NO_RBD.into());
    }
    if ["pool", "image"]
        .iter()
        .any(|p| stderr.contains(&format!("Parameter '{p}' is missing")))
    {
        return Ok(());
    }
    let line = stderr
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("no error from qemu");
    Err(format!("cannot check the qemu rbd block driver: {line}"))
}

/// Ceph 명령 `program --id user [--conf conf] args`를 실행해 stdout을 돌려준다. 실패하면 stderr.
async fn ceph(
    program: &str,
    user: &str,
    conf: Option<&str>,
    args: &[&str],
) -> Result<Vec<u8>, String> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(["--id", user]);
    if let Some(conf) = conf {
        cmd.args(["--conf", conf]);
    }
    let out = cmd
        .args(args)
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| format!("cannot run {program}: {e}"))?;
    if !out.status.success() {
        return Err(failure(program, &out));
    }
    Ok(out.stdout)
}

/// `dir` 아래(그 자신 포함) 할당 블록의 합. 장치가 다른 것(마운트)·`skip`·심볼릭 링크는 들어가지 않고, 도는 사이
/// 지워진 것·읽지 못하는 것은 넘어간다. 같은 파일을 가리키는 하드 링크는 한 번만 센다.
pub fn du(dir: &Path, skip: &[PathBuf]) -> std::io::Result<u64> {
    use std::os::unix::fs::MetadataExt;
    let root = std::fs::symlink_metadata(dir)?;
    let dev = root.dev();
    let mut seen = HashSet::new();
    let mut total = root.blocks() * 512;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.dev() != dev || skip.iter().any(|s| s == &path) {
                continue;
            }
            if meta.nlink() > 1 && !meta.is_dir() && !seen.insert(meta.ino()) {
                continue;
            }
            total += meta.blocks() * 512;
            if meta.is_dir() {
                stack.push(path);
            }
        }
    }
    Ok(total)
}

/// 명령을 실행한다. 시간 제한으로 버려지면 프로세스를 죽인다.
async fn run(program: &str, args: &[OsString]) -> Result<(), String> {
    let out = tokio::process::Command::new(program)
        .args(args)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| format!("cannot run {program}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    Err(failure(program, &out))
}

/// 실패한 명령의 stderr 첫 줄. 비어 있으면 종료 상태.
fn failure(program: &str, out: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&out.stderr);
    stderr
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map_or_else(
            || format!("{program} failed: {}", out.status),
            str::to_string,
        )
}

/// `mount -t nfs -o nosuid,nodev,noexec,retry=0[,options] server:export dir`의 인자. 풀에는 이미지
/// 파일만 두므로 setuid·장치 파일·실행을 늘 막는다. `retry=0`은 시간 제한으로 `mount`를 끝낸 뒤
/// mount.nfs가 앞에서 계속 다시 시도하지 않게 한다(다시 시도는 마운터가 한다). 사용자 옵션은 그
/// 뒤에 붙어 `retry`도 바꿀 수 있다. IPv6 서버는 `[...]`로 감싼다.
pub fn mount_args(server: &str, export: &str, options: Option<&str>, dir: &Path) -> Vec<OsString> {
    let source = if server.contains(':') {
        format!("[{server}]:{export}")
    } else {
        format!("{server}:{export}")
    };
    let mut opts = String::from("nosuid,nodev,noexec,retry=0");
    if let Some(options) = options {
        opts.push(',');
        opts.push_str(options);
    }
    vec![
        "-t".into(),
        "nfs".into(),
        "-o".into(),
        opts.into(),
        source.into(),
        dir.as_os_str().to_owned(),
    ]
}

/// 풀 상태를 주기적으로 새로 고치는 작업
pub struct PoolMounter {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl PoolMounter {
    /// 새로 고칠 때마다 이 노드에서 `ready`인 풀의 용량을 `levels`에 넣는다(지표 기록, 계획 60).
    pub fn spawn(
        cluster: Arc<Cluster>,
        mount_root: PathBuf,
        qemu_binary: PathBuf,
        refresh: Duration,
        levels: Arc<PoolLevels>,
    ) -> Self {
        let mut pools = Pools::new(cluster, mount_root, Arc::new(SystemMount { qemu_binary }));
        pools.levels = Some(levels);
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run_pools(pools, refresh, rx)),
        }
    }

    /// 멈춘다. 마운트는 그대로 둔다.
    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

async fn run_pools(mut pools: Pools, refresh: Duration, mut shutdown: oneshot::Receiver<()>) {
    let done = pools.done.clone();
    let mut interval = tokio::time::interval(refresh);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut watch = None;
    loop {
        // 풀이 바뀌면(만들기·지우기) 곧바로 새로 고친다. 배치와 볼륨 Task는 준비된 노드만 고른다.
        tokio::select! {
            _ = &mut shutdown => return,
            // 마운트·언마운트가 끝나면 곧바로 결과를 적는다.
            () = done.notified() => {}
            _ = interval.tick() => {}
            () = pool_changed(&mut watch) => {}
        }
        // 이 새로 고침이 읽을 목록 뒤의 변경을 놓치지 않게 먼저 구독한다.
        if watch.is_none() {
            watch = pools
                .cluster
                .list::<StoragePoolSpec>()
                .ok()
                .and_then(|(revision, _)| pools.cluster.watch(revision).ok());
        }
        // 마운트·기록이 오래 걸릴 수 있으므로 종료 요청과 겨룬다.
        tokio::select! {
            _ = &mut shutdown => return,
            r = pools.tick() => if let Err(e) = r {
                tracing::warn!(error = format!("{e:#}"), "cannot refresh storage pool states");
            }
        }
    }
}

/// 풀 리소스가 바뀔 때까지 기다린다. 구독이 끊기면(뒤처짐, 스냅샷 설치) 구독을 버리고 돌아가 새로
/// 고친 뒤 다시 구독하게 한다. 구독이 없으면 기다리기만 한다.
async fn pool_changed(watch: &mut Option<Watch>) {
    let Some(w) = watch else {
        return std::future::pending().await;
    };
    loop {
        match w.next().await {
            Ok(
                WatchEvent::Put {
                    kind: Kind::StoragePool,
                    ..
                }
                | WatchEvent::Deleted {
                    kind: Kind::StoragePool,
                    ..
                },
            ) => return,
            Ok(WatchEvent::Reset { .. }) | Err(_) => {
                *watch = None;
                return;
            }
            Ok(_) => {}
        }
    }
}

/// 한 번의 새로 고침에 필요한 것
struct Pools {
    cluster: Arc<Cluster>,
    node: Uuid,
    /// NFS 풀을 마운트하는 디렉터리(`{data_dir}/pools`)
    mount_root: PathBuf,
    ops: Arc<dyn MountOps>,
    /// 이 OS가 NFS 마운트를 지원하는지(Linux)
    nfs_supported: bool,
    /// 이 OS가 LVM을 지원하는지(Linux)
    lvm_supported: bool,
    /// 이 OS가 ZFS를 지원하는지(Linux)
    zfs_supported: bool,
    /// 이 OS가 RBD를 지원하는지(Linux)
    rbd_supported: bool,
    /// QEMU에 rbd 블록 드라이버가 있음을 확인했는지. 확인한 뒤에는 다시 확인하지 않는다.
    qemu_rbd: Arc<AtomicBool>,
    mount_timeout: Duration,
    check_timeout: Duration,
    /// 시간 안에 끝나지 않은 확인 작업(풀 id별). 끝날 때까지 그 풀은 건너뛴다.
    stuck: HashMap<Uuid, JoinHandle<std::io::Result<DirSpace>>>,
    /// dir 풀의 자료 크기 재기(풀 id별)
    data: HashMap<Uuid, DataUsage>,
    /// 자료 크기를 다시 재는 간격([`DATA_EVERY`])
    data_every: Duration,
    /// 시간 안에 끝나지 않은 공유 LVM 풀 확인(풀 id별). 끝날 때까지 새로 시작하지 않는다.
    lvm_shared_checks: HashMap<Uuid, JoinHandle<PoolState>>,
    /// 진행 중인 마운트(풀 id)와 언마운트(마운트 지점). 풀마다 따로 돌고, 끝나기 전에는 같은 풀의
    /// 마운트·언마운트를 새로 시작하지 않는다.
    mounting: HashSet<Uuid>,
    unmounting: HashSet<PathBuf>,
    /// 끝난 마운트·언마운트의 결과. 작업이 넣고 `done`으로 알린다.
    finished: Arc<Mutex<Vec<Finished>>>,
    /// 마운트·언마운트가 끝났음을 알린다. 새로 고침이 주기를 기다리지 않고 결과를 적는다.
    done: Arc<Notify>,
    /// 마운트에 실패한 풀의 다음 시도 시각(풀 id별)
    backoff: HashMap<Uuid, Backoff>,
    /// 마지막 언마운트 실패(같은 실패를 tick마다 기록하지 않는다)
    umount_errors: HashMap<PathBuf, String>,
    /// 지표 기록에 넘길 풀 용량(1 GiB 거르기 전 값)
    levels: Option<Arc<PoolLevels>>,
}

/// dir 풀 하나의 자료 크기 재기
#[derive(Default)]
struct DataUsage {
    /// 마지막으로 재기를 마친 시각과 그 값(실패했으면 앞 값)
    measured: Option<(Instant, Option<u64>)>,
    running: Option<JoinHandle<std::io::Result<u64>>>,
}

/// 끝난 마운트·언마운트 작업
enum Finished {
    Mount(Uuid, Result<(), String>),
    Unmount(PathBuf, Result<(), String>),
}

/// 마운트 실패 뒤 다음 시도를 미룬다. 그동안 그 풀의 상태는 마지막 오류다.
struct Backoff {
    until: Instant,
    delay: Duration,
    error: String,
}

/// 풀 하나를 이번 새로 고침에서 어떻게 할지
enum Step {
    /// 상태가 정해졌다(마운트 실패, 마운트 중 등).
    State(PoolState),
    /// 이 디렉터리를 확인한다. 멈추면 이 오류를 적는다.
    Check(PathBuf, &'static str),
    /// VG의 thin pool을 `lvs`로 확인한다.
    Lvm(String, String),
    /// ZFS 데이터셋을 `zfs get`으로 확인한다.
    Zfs(String),
    /// Ceph 풀(네임스페이스)을 `rbd ls`와 `ceph df`로 확인한다. 사용자는 기본값을 채웠다.
    Rbd {
        pool: String,
        namespace: Option<String>,
        user: String,
        conf: Option<String>,
    },
    /// iSCSI에 로그인하고(있으면) VG 잠금을 시작한 뒤 공유 VG를 `vgs`로 확인한다.
    LvmShared(String, Option<IscsiTarget>),
}

/// 마운트에 실패한 뒤 다음 시도까지 기다리는 시간: 15초부터 실패할 때마다 두 배, 최대 5분
fn next_backoff(prev: Option<Duration>) -> Duration {
    prev.map_or(MOUNT_BACKOFF_INITIAL, |d| (d * 2).min(MOUNT_BACKOFF_MAX))
}

impl Pools {
    fn new(cluster: Arc<Cluster>, mount_root: PathBuf, ops: Arc<dyn MountOps>) -> Self {
        let NodeId(node) = cluster.id();
        Self {
            cluster,
            node,
            mount_root,
            ops,
            nfs_supported: cfg!(target_os = "linux"),
            lvm_supported: cfg!(target_os = "linux"),
            zfs_supported: cfg!(target_os = "linux"),
            rbd_supported: cfg!(target_os = "linux"),
            qemu_rbd: Arc::default(),
            mount_timeout: MOUNT_TIMEOUT,
            check_timeout: CHECK_TIMEOUT,
            stuck: HashMap::new(),
            data: HashMap::new(),
            data_every: DATA_EVERY,
            lvm_shared_checks: HashMap::new(),
            mounting: HashSet::new(),
            unmounting: HashSet::new(),
            finished: Arc::default(),
            done: Arc::default(),
            backoff: HashMap::new(),
            umount_errors: HashMap::new(),
            levels: None,
        }
    }

    /// 풀 상태를 새로 고친다. 마운트·언마운트는 기다리지 않고(끝나면 `done`이 알린다), 확인은 풀마다
    /// 동시에 해 한 풀이 다른 풀의 상태 기록을 늦추지 않는다.
    async fn tick(&mut self) -> anyhow::Result<()> {
        let Some(me) = self.cluster.get::<NodeSpec>(self.node)? else {
            // 아직 Node 리소스를 기록하지 않았다.
            return Ok(());
        };
        let (_, pools) = self.cluster.list::<StoragePoolSpec>()?;
        let usable: Vec<&StoragePool> = pools
            .iter()
            .filter(|p| p.spec.nodes.is_empty() || p.spec.nodes.contains(&self.node))
            .collect();
        // mountinfo는 실제 경로를 적으므로 마운트 지점도 실제 경로로 비교한다.
        std::fs::create_dir_all(&self.mount_root)?;
        self.mount_root = std::fs::canonicalize(&self.mount_root)?;
        // 끝난 마운트를 먼저 거둔다. 그 뒤에 읽는 mountinfo에 성공한 마운트가 보인다.
        let mut mount_results = self.collect_finished();
        let mounted = if self.nfs_supported {
            orbivisor_driver::mounts::nfs_mount_points(&self.ops.mountinfo()?)
        } else {
            BTreeSet::new()
        };
        self.backoff
            .retain(|id, _| usable.iter().any(|p| p.id == *id));
        // 쓸 수 없게 된 풀의 확인도 끝날 때까지 둔다(다시 쓸 수 있게 되면 그것을 기다린다).
        self.lvm_shared_checks
            .retain(|id, task| !task.is_finished() || usable.iter().any(|p| p.id == *id));
        let deadline = Instant::now() + self.check_timeout;
        let mut states = BTreeMap::new();
        let mut checks = Vec::new();
        let mut block_checks = Vec::new();
        let mut lvm_shared_checks = Vec::new();
        for pool in &usable {
            match self.step(pool, &mounted, mount_results.remove(&pool.id)) {
                Step::State(state) => {
                    states.insert(pool.name.clone(), state);
                }
                Step::Check(dir, not_responding) => checks.push((*pool, dir, not_responding)),
                Step::Lvm(vg, thinpool) => {
                    block_checks.push((*pool, self.spawn_lvm_check(pool.id, vg, thinpool)));
                }
                Step::Zfs(dataset) => {
                    block_checks.push((*pool, self.spawn_zfs_check(pool.id, dataset)));
                }
                Step::Rbd {
                    pool: ceph_pool,
                    namespace,
                    user,
                    conf,
                } => {
                    let task = self.spawn_rbd_check(pool.id, ceph_pool, namespace, user, conf);
                    block_checks.push((*pool, task));
                }
                Step::LvmShared(vg, iscsi) => {
                    let task = self.lvm_shared_check(pool.id, vg, iscsi);
                    lvm_shared_checks.push((*pool, task));
                }
            }
        }
        for (pool, state) in self.check_all(checks).await {
            let state = match state {
                Some(state) => state,
                // 앞 확인이 아직 멈춰 있다. 같은 풀(id)의 지난 상태를 그대로 둔다.
                None => me
                    .status
                    .pools
                    .get(&pool.name)
                    .filter(|s| s.pool_id == pool.id)
                    .cloned()
                    .unwrap_or_else(|| not_ready(pool.id, NFS_NOT_RESPONDING.into())),
            };
            states.insert(pool.name.clone(), state);
        }
        for (pool, task) in block_checks {
            let state = task
                .await
                .unwrap_or_else(|e| not_ready(pool.id, e.to_string()));
            states.insert(pool.name.clone(), state);
        }
        // 공유 LVM 확인은 죽이지 않는다. 시간 안에 끝나지 않으면 두고 다음에 결과를 거둔다.
        for (pool, mut task) in lvm_shared_checks {
            let state = match tokio::time::timeout_at(deadline, &mut task).await {
                Ok(state) => state.unwrap_or_else(|e| not_ready(pool.id, e.to_string())),
                Err(_) => {
                    self.lvm_shared_checks.insert(pool.id, task);
                    not_ready(pool.id, LVM_SHARED_STARTING.into())
                }
            };
            states.insert(pool.name.clone(), state);
        }
        self.measure_data(&usable, &mut states).await;
        if self.nfs_supported {
            self.unmount_unused(&pools, &usable, &mounted)?;
        }
        for (name, state) in &states {
            if me.status.pools.get(name).map(|s| (s.ready, &s.error))
                != Some((state.ready, &state.error))
            {
                match &state.error {
                    None => tracing::info!(pool = %name, "storage pool is ready"),
                    Some(error) => {
                        tracing::warn!(pool = %name, %error, "storage pool is not ready")
                    }
                }
            }
        }
        if let Some(levels) = &self.levels {
            levels.set(ready_levels(&states));
        }
        self.write(states).await
    }

    /// 풀 하나를 이번에 어떻게 할지 정한다. 마운트되지 않은 NFS 풀은 마운트를 시작한다.
    /// `mount_result`는 이번에 거둔 이 풀의 마운트 결과다.
    fn step(
        &mut self,
        pool: &StoragePool,
        mounted: &BTreeSet<PathBuf>,
        mount_result: Option<Result<(), String>>,
    ) -> Step {
        let (server, export, options) = match &pool.spec.backend {
            PoolBackend::Dir { path } => return Step::Check(path.clone(), DIR_NOT_RESPONDING),
            PoolBackend::LvmThin { vg, thinpool } => {
                if !self.lvm_supported {
                    return Step::State(not_ready(pool.id, LVM_UNSUPPORTED.into()));
                }
                return Step::Lvm(vg.clone(), thinpool.clone());
            }
            PoolBackend::Zfs { dataset } => {
                if !self.zfs_supported {
                    return Step::State(not_ready(pool.id, ZFS_UNSUPPORTED.into()));
                }
                return Step::Zfs(dataset.clone());
            }
            PoolBackend::Rbd {
                pool: ceph_pool,
                namespace,
                user,
                conf,
            } => {
                if !self.rbd_supported {
                    return Step::State(not_ready(pool.id, RBD_UNSUPPORTED.into()));
                }
                return Step::Rbd {
                    pool: ceph_pool.clone(),
                    namespace: namespace.clone(),
                    user: user
                        .clone()
                        .unwrap_or_else(|| orbivisor_driver::RBD_DEFAULT_USER.into()),
                    conf: conf.clone(),
                };
            }
            PoolBackend::LvmShared { vg, iscsi } => {
                if !self.lvm_supported {
                    return Step::State(not_ready(pool.id, LVM_SHARED_UNSUPPORTED.into()));
                }
                return Step::LvmShared(vg.clone(), iscsi.clone());
            }
            PoolBackend::Nfs {
                server,
                export,
                options,
            } => (server, export, options),
        };
        if !self.nfs_supported {
            return Step::State(not_ready(pool.id, NFS_UNSUPPORTED.into()));
        }
        let dir = self.mount_root.join(pool.id.to_string());
        // 언마운트 중이면 mountinfo에 아직 보여도 곧 풀린다. 끝난 뒤에 다시 마운트한다.
        if self.unmounting.contains(&dir) {
            return Step::State(not_ready(pool.id, MOUNT_IN_PROGRESS.into()));
        }
        if mounted.contains(&dir) {
            self.backoff.remove(&pool.id);
            return Step::Check(dir, NFS_NOT_RESPONDING);
        }
        if let Some(result) = mount_result {
            // 마운트가 실패했다(성공했다면 mountinfo에 보였다). 다음 시도를 미룬다.
            let error = result
                .err()
                .unwrap_or_else(|| format!("{} is not mounted after mount", dir.display()));
            let delay = next_backoff(self.backoff.get(&pool.id).map(|b| b.delay));
            tracing::debug!(pool = %pool.name, %error, ?delay, "nfs mount failed; retrying later");
            let backoff = Backoff {
                until: Instant::now() + delay,
                delay,
                error: error.clone(),
            };
            self.backoff.insert(pool.id, backoff);
            return Step::State(not_ready(pool.id, error));
        }
        if self.mounting.contains(&pool.id) {
            return Step::State(not_ready(pool.id, MOUNT_IN_PROGRESS.into()));
        }
        if let Some(backoff) = self.backoff.get(&pool.id)
            && Instant::now() < backoff.until
        {
            return Step::State(not_ready(pool.id, backoff.error.clone()));
        }
        // 마운트되지 않은 지점만 건드린다(멈춘 NFS 마운트 지점은 stat도 멈춘다).
        if let Err(e) = std::fs::create_dir_all(&dir) {
            return Step::State(not_ready(
                pool.id,
                format!("cannot create {}: {e}", dir.display()),
            ));
        }
        let args = mount_args(server, export, options.as_deref(), &dir);
        self.mounting.insert(pool.id);
        let (ops, finished, done) = (self.ops.clone(), self.finished.clone(), self.done.clone());
        let (id, name, timeout) = (pool.id, pool.name.clone(), self.mount_timeout);
        tokio::spawn(async move {
            let result = tokio::time::timeout(timeout, ops.mount(&args))
                .await
                .unwrap_or_else(|_| Err(format!("mount timed out after {}s", timeout.as_secs())));
            if result.is_ok() {
                tracing::info!(pool = %name, dir = %dir.display(), "mounted nfs pool");
            }
            finished.lock().unwrap().push(Finished::Mount(id, result));
            done.notify_one();
        });
        Step::State(not_ready(pool.id, MOUNT_IN_PROGRESS.into()))
    }

    /// 준비된 로컬 dir 풀마다 풀 디렉터리 아래 자료 크기를 [`DATA_EVERY`]마다 따로(blocking 작업) 잰다. 끝난 재기를 거두고
    /// 마지막 값을 상태(`data_bytes`)에 넣는다 — 재는 동안은 앞 값이다. 끝나면 `done`으로 알려 곧바로 적게 한다.
    async fn measure_data(
        &mut self,
        usable: &[&StoragePool],
        states: &mut BTreeMap<String, PoolState>,
    ) {
        self.data.retain(|id, _| usable.iter().any(|p| p.id == *id));
        let dirs: Vec<PathBuf> = usable
            .iter()
            .filter_map(|p| match &p.spec.backend {
                PoolBackend::Dir { path } => Some(path.clone()),
                _ => None,
            })
            .collect();
        for pool in usable {
            let PoolBackend::Dir { path } = &pool.spec.backend else {
                continue;
            };
            // 공유 dir 풀은 클러스터에서 한 번 센다 — 노드마다 재지 않는다.
            if is_shared(pool) {
                continue;
            }
            let Some(state) = states.get_mut(&pool.name).filter(|s| s.ready) else {
                continue;
            };
            let entry = self.data.entry(pool.id).or_default();
            if entry.running.as_ref().is_some_and(JoinHandle::is_finished) {
                let task = entry.running.take().expect("checked above");
                let bytes = match task.await {
                    Ok(Ok(bytes)) => Some(bytes),
                    Ok(Err(e)) => {
                        tracing::debug!(pool = %pool.name, error = %e, "cannot measure pool data");
                        None
                    }
                    Err(e) => {
                        tracing::debug!(pool = %pool.name, error = %e, "pool data task failed");
                        None
                    }
                };
                let previous = entry.measured.and_then(|(_, b)| b);
                entry.measured = Some((Instant::now(), bytes.or(previous)));
            }
            let due = entry
                .measured
                .is_none_or(|(at, _)| at.elapsed() >= self.data_every);
            if entry.running.is_none() && due {
                let skip: Vec<PathBuf> = dirs.iter().filter(|d| *d != path).cloned().collect();
                let (ops, dir, done) = (self.ops.clone(), path.clone(), self.done.clone());
                entry.running = Some(tokio::task::spawn_blocking(move || {
                    let r = ops.du(&dir, &skip);
                    done.notify_one();
                    r
                }));
            }
            state.data_bytes = entry.measured.and_then(|(_, b)| b);
        }
    }

    /// `lvs`로 thin pool을 확인하는 작업을 시작한다. 시간 제한이 지나면 `lvs`를 죽인다.
    fn spawn_lvm_check(&self, id: Uuid, vg: String, thinpool: String) -> JoinHandle<PoolState> {
        let (ops, timeout) = (self.ops.clone(), self.check_timeout);
        tokio::spawn(async move {
            match tokio::time::timeout(timeout, ops.lvm_pool(&vg, &thinpool)).await {
                Ok(Ok(lv)) if lv.is_thin_pool() => PoolState {
                    pool_id: id,
                    ready: true,
                    error: None,
                    total_bytes: lv.size_bytes,
                    available_bytes: lv.size_bytes - lv.used_bytes(),
                    device: Some(format!("lvm-thin:{vg}/{thinpool}")),
                    data_bytes: Some(lv.used_bytes()),
                    ceph_fsid: None,
                    shared_vg: None,
                },
                Ok(Ok(_)) => not_ready(id, format!("{vg}/{thinpool} is not a thin pool")),
                Ok(Err(e)) => not_ready(id, e),
                Err(_) => not_ready(id, LVS_TIMED_OUT.into()),
            }
        })
    }

    /// `zfs get`으로 데이터셋을 확인하는 작업을 시작한다. zvol이 아닌 데이터셋이면 준비됐고, 용량은
    /// `available`+`used`와 `available`이다. 시간 제한이 지나면 `zfs`를 죽인다.
    fn spawn_zfs_check(&self, id: Uuid, dataset: String) -> JoinHandle<PoolState> {
        let (ops, timeout) = (self.ops.clone(), self.check_timeout);
        tokio::spawn(async move {
            match tokio::time::timeout(timeout, ops.zfs_dataset(&dataset)).await {
                Ok(Ok(ds)) if ds.kind != "volume" => PoolState {
                    pool_id: id,
                    ready: true,
                    error: None,
                    total_bytes: ds.space.available_bytes.saturating_add(ds.space.used_bytes),
                    available_bytes: ds.space.available_bytes,
                    device: Some(format!("zfs:{dataset}")),
                    data_bytes: Some(ds.space.used_bytes),
                    ceph_fsid: None,
                    shared_vg: None,
                },
                Ok(Ok(_)) => not_ready(
                    id,
                    format!("{dataset} is a volume, not a filesystem dataset"),
                ),
                Ok(Err(e)) => not_ready(id, e),
                Err(_) => not_ready(id, ZFS_TIMED_OUT.into()),
            }
        })
    }

    /// QEMU의 rbd 블록 드라이버(아직 확인하지 않았으면)와 Ceph 풀을 확인하는 작업을 시작한다. 접근할
    /// 수 있으면 준비됐고, 용량은 `max_avail`+`stored`와 `max_avail`이다. 시간 제한이 지나면 명령을
    /// 죽인다.
    fn spawn_rbd_check(
        &self,
        id: Uuid,
        pool: String,
        namespace: Option<String>,
        user: String,
        conf: Option<String>,
    ) -> JoinHandle<PoolState> {
        let (ops, timeout, qemu_rbd) =
            (self.ops.clone(), self.check_timeout, self.qemu_rbd.clone());
        tokio::spawn(async move {
            let check = async {
                if !qemu_rbd.load(Ordering::SeqCst) {
                    ops.qemu_rbd().await?;
                    qemu_rbd.store(true, Ordering::SeqCst);
                }
                let space = ops
                    .rbd_pool(&pool, namespace.as_deref(), &user, conf.as_deref())
                    .await?;
                // 계획 90: 같은 저장소 판정의 정체. 읽지 못해도 풀은 준비됐다(정체가 없으면 늘 복사).
                let fsid = ops.ceph_fsid(&user, conf.as_deref()).await.ok();
                Ok::<_, String>((space, fsid))
            };
            match tokio::time::timeout(timeout, check).await {
                Ok(Ok((space, ceph_fsid))) => PoolState {
                    pool_id: id,
                    ready: true,
                    error: None,
                    total_bytes: space.available_bytes.saturating_add(space.stored_bytes),
                    available_bytes: space.available_bytes,
                    ceph_fsid,
                    ..Default::default()
                },
                Ok(Err(e)) => not_ready(id, e),
                Err(_) => not_ready(id, RBD_TIMED_OUT.into()),
            }
        })
    }

    /// 공유 LVM 풀 확인 작업. 앞 작업이 아직 돌고 있으면 그것을, 아니면 새 작업을 돌려준다.
    /// iSCSI 로그인(있으면)과 잠금 시작은 시간 제한 없이 기다리고, `vgs`는 시간 제한이 지나면 죽인다.
    /// 잠금 종류가 `sanlock`·`dlm`인 공유 VG면 준비됐고, 용량은 VG의 크기와 남은 공간이다. VG UUID를 읽었으면 그
    /// 정체·잠금 종류와 이 노드의 host_id(읽지 못하면 없음)를 `shared_vg`에 적는다(계획 91-4 — 같은 저장소 판정).
    fn lvm_shared_check(
        &mut self,
        id: Uuid,
        vg: String,
        iscsi: Option<IscsiTarget>,
    ) -> JoinHandle<PoolState> {
        if let Some(task) = self.lvm_shared_checks.remove(&id) {
            return task;
        }
        let (ops, timeout) = (self.ops.clone(), self.check_timeout);
        tokio::spawn(async move {
            let prepare = async {
                if let Some(t) = &iscsi {
                    ops.iscsi_login(&t.portal, &t.target).await?;
                }
                ops.lvm_lockstart(&vg).await
            };
            if let Err(e) = prepare.await {
                return not_ready(id, e);
            }
            let check = async {
                let info = ops.lvm_vg(&vg).await?;
                let shared_vg = if info.uuid.is_empty() {
                    None
                } else {
                    Some(SharedVgState {
                        uuid: info.uuid.clone(),
                        lock_type: info.lock_type.clone(),
                        host_id: ops.lvm_host_id().await.ok(),
                    })
                };
                Ok::<_, String>((info, shared_vg))
            };
            match tokio::time::timeout(timeout, check).await {
                Ok(Ok((info, shared_vg)))
                    if matches!(info.lock_type.as_str(), "sanlock" | "dlm") =>
                {
                    PoolState {
                        pool_id: id,
                        ready: true,
                        error: None,
                        total_bytes: info.size_bytes,
                        available_bytes: info.free_bytes,
                        shared_vg,
                        ..Default::default()
                    }
                }
                Ok(Ok(_)) => not_ready(
                    id,
                    format!("volume group {vg} is not a shared (lvmlockd) VG"),
                ),
                Ok(Err(e)) => not_ready(id, e),
                Err(_) => not_ready(id, VGS_TIMED_OUT.into()),
            }
        })
    }

    /// 끝난 마운트·언마운트를 거둔다. 마운트 결과는 풀 id별로 돌려주고, 언마운트 결과는 기록한다.
    fn collect_finished(&mut self) -> HashMap<Uuid, Result<(), String>> {
        let mut mounts = HashMap::new();
        for finished in std::mem::take(&mut *self.finished.lock().unwrap()) {
            match finished {
                Finished::Mount(pool, result) => {
                    self.mounting.remove(&pool);
                    mounts.insert(pool, result);
                }
                Finished::Unmount(dir, result) => {
                    self.unmounting.remove(&dir);
                    match result {
                        Ok(()) => {
                            tracing::info!(dir = %dir.display(), "unmounted nfs pool no longer used on this node");
                            self.umount_errors.remove(&dir);
                        }
                        Err(e) => {
                            if self.umount_errors.get(&dir) != Some(&e) {
                                tracing::warn!(dir = %dir.display(), error = %e, "cannot unmount nfs pool");
                            }
                            self.umount_errors.insert(dir, e);
                        }
                    }
                }
            }
        }
        mounts
    }

    /// 쓰기 확인과 용량을 풀마다 별도 blocking 작업으로 한꺼번에 시작하고, 모두 같은 시간 제한
    /// 안에서 기다린다. 앞 확인이 아직 멈춰 있어 건너뛴 풀은 `None`.
    async fn check_all<'a>(
        &mut self,
        checks: Vec<(&'a StoragePool, PathBuf, &'static str)>,
    ) -> Vec<(&'a StoragePool, Option<PoolState>)> {
        let deadline = Instant::now() + self.check_timeout;
        let mut out = Vec::new();
        let mut running = Vec::new();
        for (pool, dir, not_responding) in checks {
            if let Some(task) = self.stuck.get(&pool.id) {
                if !task.is_finished() {
                    out.push((pool, None));
                    continue;
                }
                self.stuck.remove(&pool.id);
            }
            let ops = self.ops.clone();
            let probe = format!(".opl-check-{}", self.node);
            let checked = dir.clone();
            let task = tokio::task::spawn_blocking(move || ops.check(&checked, &probe));
            running.push((pool, dir, not_responding, task));
        }
        for (pool, dir, not_responding, mut task) in running {
            let state = match tokio::time::timeout_at(deadline, &mut task).await {
                Ok(Ok(Ok(space))) => PoolState {
                    pool_id: pool.id,
                    ready: true,
                    error: None,
                    total_bytes: space.capacity.total_bytes,
                    available_bytes: space.capacity.available_bytes,
                    device: space.device,
                    data_bytes: None,
                    ceph_fsid: None,
                    shared_vg: None,
                },
                Ok(Ok(Err(e))) => not_ready(pool.id, format!("{}: {e}", dir.display())),
                Ok(Err(e)) => not_ready(pool.id, format!("{}: {e}", dir.display())),
                Err(_) => {
                    self.stuck.insert(pool.id, task);
                    not_ready(pool.id, not_responding.into())
                }
            };
            out.push((pool, Some(state)));
        }
        out
    }

    /// 이 노드가 쓸 수 없게 된 NFS 풀(지워졌거나 `nodes`에서 빠짐)의 언마운트를 시작한다. 끝나면
    /// 마운트 지점을 지운다. 그 풀의 디스크를 쓰는 VM이 이 노드에서 돌고 있거나 앞 언마운트가 아직
    /// 끝나지 않았으면 다음 tick으로 미룬다. `umount -f`는 쓰지 않는다(쓰던 데이터를 잃을 수 있다).
    fn unmount_unused(
        &mut self,
        pools: &[StoragePool],
        usable: &[&StoragePool],
        mounted: &BTreeSet<PathBuf>,
    ) -> anyhow::Result<()> {
        let keep: BTreeSet<PathBuf> = usable
            .iter()
            .filter(|p| matches!(p.spec.backend, PoolBackend::Nfs { .. }))
            .map(|p| self.mount_root.join(p.id.to_string()))
            .collect();
        let pool_dir = |path: &Path| {
            path.parent() == Some(self.mount_root.as_path())
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| Uuid::try_parse(n).is_ok())
        };
        let unused: Vec<PathBuf> = mounted
            .iter()
            .filter(|p| pool_dir(p) && !keep.contains(*p) && !self.unmounting.contains(*p))
            .cloned()
            .collect();
        if !unused.is_empty() {
            let busy = self.busy_pool_dirs(pools)?;
            for dir in unused {
                if busy.contains(&dir) {
                    tracing::debug!(dir = %dir.display(), "a running VM uses this nfs pool; not unmounting yet");
                    continue;
                }
                self.unmounting.insert(dir.clone());
                let (ops, finished, done) =
                    (self.ops.clone(), self.finished.clone(), self.done.clone());
                let timeout = self.mount_timeout;
                tokio::spawn(async move {
                    let result = tokio::time::timeout(timeout, ops.umount(&dir))
                        .await
                        .unwrap_or_else(|_| Err("umount timed out".into()));
                    if result.is_ok() {
                        let _ = std::fs::remove_dir(&dir);
                    }
                    finished
                        .lock()
                        .unwrap()
                        .push(Finished::Unmount(dir, result));
                    done.notify_one();
                });
            }
        }
        // 마운트되지 않은 남은 마운트 지점(빈 디렉터리)을 지운다.
        for entry in std::fs::read_dir(&self.mount_root)?.flatten() {
            let path = entry.path();
            if pool_dir(&path) && !keep.contains(&path) && !mounted.contains(&path) {
                let _ = std::fs::remove_dir(&path);
            }
        }
        Ok(())
    }

    /// 이 노드에서 도는 VM의 디스크가 있는 풀의 마운트 지점
    fn busy_pool_dirs(&self, pools: &[StoragePool]) -> anyhow::Result<BTreeSet<PathBuf>> {
        let (_, vms) = self.cluster.list::<VmSpec>()?;
        let (_, volumes) = self.cluster.list::<VolumeSpec>()?;
        let mut dirs = BTreeSet::new();
        let running = vms.iter().filter(|vm| {
            vm.status.node == Some(self.node)
                && matches!(
                    vm.status.phase,
                    VmPhase::Starting | VmPhase::Running | VmPhase::Stopping
                )
        });
        for disk in running.flat_map(|vm| &vm.spec.disks) {
            let pool = volumes
                .iter()
                .find(|v| v.name == disk.volume)
                .and_then(|v| pools.iter().find(|p| p.name == v.spec.pool));
            if let Some(pool) = pool {
                dirs.insert(self.mount_root.join(pool.id.to_string()));
            }
        }
        Ok(dirs)
    }

    /// 바뀌었으면(용량은 1 GiB 넘게, [`keep_capacity`]) `NodeStatus.pools`에 쓴다. 다른 쪽이 그 사이
    /// status를 썼으면 다시 읽고 쓴다.
    async fn write(&self, pools: BTreeMap<String, PoolState>) -> anyhow::Result<()> {
        loop {
            let Some(node) = self.cluster.get::<NodeSpec>(self.node)? else {
                return Ok(());
            };
            let pools = keep_capacity(&node.status.pools, pools.clone());
            if node.status.pools == pools {
                return Ok(());
            }
            let status = NodeStatus {
                pools,
                ..node.status
            };
            match self
                .cluster
                .update_status_checked::<NodeSpec>(self.node, node.revision, &status)
                .await
            {
                Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => return Ok(()),
                Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
                Err(e) => return Err(e.into()),
            }
        }
    }
}

/// 앞서 적은 상태와 용량만 1 GiB 넘게 바뀌지 않았으면 앞 용량을 둔다. 쓰기·지우기로 조금씩 바뀌는
/// 용량 때문에 tick마다 노드 상태를 다시 쓰지 않게 한다. 풀 자료 크기(`data_bytes`)는 64 MiB·1 % 가운데 큰 것보다 적게
/// 바뀌었으면 앞 값을 두고, 아직 재지 않았으면(다시 켠 뒤) 앞 값을 이어 쓴다.
fn keep_capacity(
    old: &BTreeMap<String, PoolState>,
    mut new: BTreeMap<String, PoolState>,
) -> BTreeMap<String, PoolState> {
    for (name, state) in &mut new {
        if let Some(prev) = old.get(name)
            && prev.pool_id == state.pool_id
            && prev.ready == state.ready
            && prev.error == state.error
            && prev.total_bytes.abs_diff(state.total_bytes) < GIB
            && prev.available_bytes.abs_diff(state.available_bytes) < GIB
        {
            state.total_bytes = prev.total_bytes;
            state.available_bytes = prev.available_bytes;
        }
        if let Some(prev) = old.get(name)
            && prev.pool_id == state.pool_id
            && state.ready
            && let Some(before) = prev.data_bytes
        {
            match state.data_bytes {
                None => state.data_bytes = Some(before),
                Some(now) if before.abs_diff(now) <= USAGE_MIN_CHANGE.max(before / 100) => {
                    state.data_bytes = Some(before);
                }
                Some(_) => {}
            }
        }
    }
    new
}

/// 준비된 풀의 (풀 id → 전체·남은 바이트)
fn ready_levels(states: &BTreeMap<String, PoolState>) -> HashMap<Uuid, (u64, u64)> {
    (states.values())
        .filter(|s| s.ready)
        .map(|s| (s.pool_id, (s.total_bytes, s.available_bytes)))
        .collect()
}

fn not_ready(pool: Uuid, error: String) -> PoolState {
    PoolState {
        pool_id: pool,
        ready: false,
        error: Some(error),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicU64;

    use orbivisor_driver::ZfsSpace;
    use orbivisor_types::resource::Resource;
    use orbivisor_types::vm::VmStatus;

    use super::*;
    use crate::bootstrap::tests::single_node;

    #[test]
    fn builds_mount_arguments() {
        let dir = Path::new("/var/lib/orbivisor/pools/p1");
        // 사용자 옵션이 있든 없든 nosuid,nodev,noexec,retry=0을 먼저 붙인다(사용자 옵션이 이긴다).
        assert_eq!(
            mount_args("nas.lan", "/srv/vm", None, dir),
            [
                "-t",
                "nfs",
                "-o",
                "nosuid,nodev,noexec,retry=0",
                "nas.lan:/srv/vm",
                "/var/lib/orbivisor/pools/p1"
            ]
        );
        assert_eq!(
            mount_args("10.0.0.5", "/srv/vm", Some("vers=4.2,hard"), dir),
            [
                "-t",
                "nfs",
                "-o",
                "nosuid,nodev,noexec,retry=0,vers=4.2,hard",
                "10.0.0.5:/srv/vm",
                "/var/lib/orbivisor/pools/p1"
            ]
        );
        assert_eq!(
            mount_args("fd00::5", "/srv/vm", None, dir)[4],
            "[fd00::5]:/srv/vm"
        );
    }

    /// 마운트를 메모리에만 기록하는 가짜
    #[derive(Default)]
    struct FakeMount {
        mounted: Mutex<BTreeSet<PathBuf>>,
        calls: Mutex<Vec<String>>,
        mount_error: Mutex<Option<String>>,
        /// 참이면 확인이 풀릴 때까지 멈춘다(멈춘 NFS 서버).
        hang: AtomicBool,
        /// 참이면 `/srv/slow` 마운트가 풀릴 때까지 멈춘다.
        hang_slow_mount: AtomicBool,
        checks: Mutex<usize>,
        /// 용량에 더하는 바이트(쓰기·지우기로 조금씩 바뀌는 용량)
        extra: AtomicU64,
        /// 확인이 알리는 장치
        device: Mutex<Option<String>>,
        /// `du`가 돌려주는 바이트(없으면 실패)
        data: Mutex<Option<u64>>,
        /// `du` 호출(디렉터리, 건너뛴 것)
        du_calls: Mutex<Vec<(PathBuf, Vec<PathBuf>)>>,
        /// VG별 LV
        lvs: Mutex<BTreeMap<String, Vec<LvInfo>>>,
        /// 참이면 `lvs`가 풀릴 때까지 멈춘다.
        hang_lvs: AtomicBool,
        /// 이름별 ZFS 데이터셋
        datasets: Mutex<BTreeMap<String, ZfsDataset>>,
        /// 참이면 `zfs`가 풀릴 때까지 멈춘다.
        hang_zfs: AtomicBool,
        /// `{pool}[/{namespace}]`별 Ceph 풀 공간
        rbd: Mutex<BTreeMap<String, RbdSpace>>,
        /// 참이면 `rbd`가 풀릴 때까지 멈춘다.
        hang_rbd: AtomicBool,
        /// `ceph fsid`의 답(없으면 실패)
        ceph_fsid: Mutex<Option<String>>,
        /// 참이면 QEMU에 rbd 블록 드라이버가 없다.
        no_qemu_rbd: AtomicBool,
        /// 이름별 VG
        vgs: Mutex<BTreeMap<String, VgInfo>>,
        /// iSCSI 로그인 오류
        iscsi_error: Mutex<Option<String>>,
        /// 참이면 잠금 시작이 풀릴 때까지 멈춘다.
        hang_lockstart: AtomicBool,
        /// `lvmconfig local/host_id`의 답(없으면 실패)
        host_id: Mutex<Option<u16>>,
    }

    impl FakeMount {
        fn calls(&self) -> Vec<String> {
            std::mem::take(&mut self.calls.lock().unwrap())
        }
    }

    #[async_trait]
    impl MountOps for FakeMount {
        fn mountinfo(&self) -> std::io::Result<String> {
            let mounted = self.mounted.lock().unwrap();
            Ok(mounted
                .iter()
                .map(|p| format!("40 22 0:45 / {} rw - nfs4 nas:/srv rw\n", p.display()))
                .collect())
        }

        async fn mount(&self, args: &[OsString]) -> Result<(), String> {
            let args: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
            self.calls
                .lock()
                .unwrap()
                .push(format!("mount {}", args.join(" ")));
            while self.hang_slow_mount.load(Ordering::SeqCst)
                && args.iter().any(|a| a.ends_with(":/srv/slow"))
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            if let Some(e) = self.mount_error.lock().unwrap().clone() {
                return Err(e);
            }
            self.mounted
                .lock()
                .unwrap()
                .insert(PathBuf::from(args.last().unwrap().as_ref()));
            Ok(())
        }

        async fn umount(&self, dir: &Path) -> Result<(), String> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("umount {}", dir.display()));
            self.mounted.lock().unwrap().remove(dir);
            Ok(())
        }

        async fn lvm_pool(&self, vg: &str, thinpool: &str) -> Result<LvInfo, String> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("lvs {vg}/{thinpool}"));
            while self.hang_lvs.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let lvs = self.lvs.lock().unwrap();
            let lvs = lvs
                .get(vg)
                .ok_or_else(|| format!("Volume group \"{vg}\" not found"))?;
            lvs.iter()
                .find(|lv| lv.name == thinpool)
                .cloned()
                .ok_or_else(|| format!("Failed to find logical volume \"{vg}/{thinpool}\""))
        }

        async fn zfs_dataset(&self, dataset: &str) -> Result<ZfsDataset, String> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("zfs get {dataset}"));
            while self.hang_zfs.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            self.datasets
                .lock()
                .unwrap()
                .get(dataset)
                .cloned()
                .ok_or_else(|| format!("cannot open '{dataset}': dataset does not exist"))
        }

        async fn rbd_pool(
            &self,
            pool: &str,
            namespace: Option<&str>,
            user: &str,
            conf: Option<&str>,
        ) -> Result<RbdSpace, String> {
            let spec = namespace.map_or_else(|| pool.to_string(), |ns| format!("{pool}/{ns}"));
            let conf = conf.map(|c| format!(" --conf {c}")).unwrap_or_default();
            self.calls
                .lock()
                .unwrap()
                .push(format!("rbd ls {spec} --id {user}{conf}"));
            while self.hang_rbd.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            self.rbd.lock().unwrap().get(&spec).copied().ok_or_else(|| {
                format!("rbd: error opening pool '{pool}': (2) No such file or directory")
            })
        }

        async fn ceph_fsid(&self, _user: &str, _conf: Option<&str>) -> Result<String, String> {
            self.ceph_fsid
                .lock()
                .unwrap()
                .clone()
                .ok_or_else(|| "no fsid".into())
        }

        async fn qemu_rbd(&self) -> Result<(), String> {
            self.calls.lock().unwrap().push("qemu rbd".into());
            if self.no_qemu_rbd.load(Ordering::SeqCst) {
                return Err(QEMU_NO_RBD.into());
            }
            Ok(())
        }

        async fn iscsi_login(&self, portal: &str, target: &str) -> Result<(), String> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("iscsiadm login {target} -p {portal}"));
            match self.iscsi_error.lock().unwrap().clone() {
                Some(e) => Err(e),
                None => Ok(()),
            }
        }

        async fn lvm_lockstart(&self, vg: &str) -> Result<(), String> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("vgchange --lockstart {vg}"));
            while self.hang_lockstart.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            if !self.vgs.lock().unwrap().contains_key(vg) {
                return Err(format!("Volume group \"{vg}\" not found"));
            }
            Ok(())
        }

        async fn lvm_host_id(&self) -> Result<u16, String> {
            self.host_id
                .lock()
                .unwrap()
                .ok_or_else(|| "Configuration node local/host_id not found".into())
        }

        async fn lvm_vg(&self, vg: &str) -> Result<VgInfo, String> {
            self.calls.lock().unwrap().push(format!("vgs {vg}"));
            self.vgs
                .lock()
                .unwrap()
                .get(vg)
                .cloned()
                .ok_or_else(|| format!("Volume group \"{vg}\" not found"))
        }

        fn check(&self, dir: &Path, probe: &str) -> std::io::Result<DirSpace> {
            *self.checks.lock().unwrap() += 1;
            while self.hang.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(probe.starts_with(".opl-check-"));
            if !dir.is_dir() {
                return Err(std::io::ErrorKind::NotFound.into());
            }
            let extra = self.extra.load(Ordering::SeqCst);
            Ok(DirSpace {
                capacity: Capacity {
                    total_bytes: 100 * GIB + extra,
                    available_bytes: 40 * GIB + extra,
                },
                device: self.device.lock().unwrap().clone(),
            })
        }

        /// `data`가 없으면 잴 수 없다(기존 시험의 상태에 `data_bytes`가 없게).
        fn du(&self, dir: &Path, skip: &[PathBuf]) -> std::io::Result<u64> {
            self.du_calls
                .lock()
                .unwrap()
                .push((dir.to_path_buf(), skip.to_vec()));
            (*self.data.lock().unwrap()).ok_or_else(|| std::io::Error::other("no data"))
        }
    }

    struct Setup {
        _dir: tempfile::TempDir,
        cluster: Arc<Cluster>,
        node: Uuid,
        root: PathBuf,
        local: PathBuf,
        fake: Arc<FakeMount>,
        pools: Pools,
    }

    async fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, NodeId(node)) = single_node(&dir.path().join("cluster")).await;
        let cluster = Arc::new(cluster);
        let mut me = Resource::new(
            "n1",
            NodeSpec {
                sdn: None,
                host_resources: None,
                address: "h:8006".into(),
                maintenance: false,
                witness: false,
                roles: None,
            },
        );
        me.id = node;
        cluster.create(&me).await.unwrap();
        let root = dir.path().canonicalize().unwrap().join("pools");
        let local = dir.path().join("local");
        std::fs::create_dir(&local).unwrap();
        let fake = Arc::new(FakeMount::default());
        let mut pools = Pools::new(cluster.clone(), root.clone(), fake.clone());
        pools.nfs_supported = true;
        pools.lvm_supported = true;
        pools.zfs_supported = true;
        pools.rbd_supported = true;
        pools.check_timeout = Duration::from_millis(200);
        Setup {
            _dir: dir,
            cluster,
            node,
            root,
            local,
            fake,
            pools,
        }
    }

    impl Pools {
        /// 새로 고치고, 그때 시작한 마운트·언마운트가 끝나면 한 번 더 새로 고친다.
        async fn settle(&mut self) {
            self.tick().await.unwrap();
            while self.finished.lock().unwrap().len() < self.mounting.len() + self.unmounting.len()
            {
                tokio::time::timeout(Duration::from_secs(10), self.done.notified())
                    .await
                    .expect("mount or unmount did not finish");
            }
            self.tick().await.unwrap();
        }
    }

    impl Setup {
        async fn pool(&self, name: &str, backend: PoolBackend, nodes: Vec<Uuid>) -> StoragePool {
            let pool = Resource::new(
                name,
                StoragePoolSpec {
                    backend,
                    nodes,
                    shared: false,
                    backups: false,
                    folder: None,
                    backup_lock_days: None,
                },
            );
            self.cluster.create(&pool).await.unwrap();
            pool
        }

        fn states(&self) -> BTreeMap<String, PoolState> {
            self.cluster
                .get::<NodeSpec>(self.node)
                .unwrap()
                .unwrap()
                .status
                .pools
        }
    }

    fn nfs() -> PoolBackend {
        PoolBackend::Nfs {
            server: "nas".into(),
            export: "/srv/vm".into(),
            options: Some("vers=4.2".into()),
        }
    }

    fn ready(pool: &StoragePool) -> PoolState {
        PoolState {
            pool_id: pool.id,
            ready: true,
            error: None,
            total_bytes: 100 * GIB,
            available_bytes: 40 * GIB,
            ..Default::default()
        }
    }

    /// dir 풀은 그 경로의 장치를 적고, 자료 크기는 따로 잰 뒤(재기가 끝나면 알림) 적는다. 다른 dir 풀 경로는 건너뛰라고
    /// 넘긴다. 64 MiB·1 % 넘게 바뀌어야 다시 쓰고, 다시 재는 사이(다시 켠 뒤 등)는 앞 값을 이어 쓴다.
    #[tokio::test]
    async fn dir_pools_record_their_device_and_data() {
        let mut s = setup().await;
        *s.fake.device.lock().unwrap() = Some("dev:42".into());
        *s.fake.data.lock().unwrap() = Some(3 * GIB);
        let other = s.local.with_file_name("bk");
        std::fs::create_dir_all(&other).unwrap();
        s.pool(
            "local",
            PoolBackend::Dir {
                path: s.local.clone(),
            },
            vec![],
        )
        .await;
        s.pool(
            "bk",
            PoolBackend::Dir {
                path: other.clone(),
            },
            vec![],
        )
        .await;
        // 첫 새로 고침은 재기를 시작만 한다.
        s.pools.tick().await.unwrap();
        assert_eq!(s.states()["local"].device.as_deref(), Some("dev:42"));
        assert_eq!(s.states()["local"].data_bytes, None);
        tokio::time::timeout(Duration::from_secs(10), s.pools.done.notified())
            .await
            .unwrap();
        while s
            .pools
            .data
            .values()
            .any(|d| d.running.as_ref().is_some_and(|t| !t.is_finished()))
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        s.pools.tick().await.unwrap();
        assert_eq!(s.states()["local"].data_bytes, Some(3 * GIB));
        assert_eq!(s.states()["bk"].data_bytes, Some(3 * GIB));
        let calls = s.fake.du_calls.lock().unwrap().clone();
        let local_call = calls.iter().find(|(d, _)| d == &s.local).unwrap();
        assert_eq!(local_call.1, std::slice::from_ref(&other));

        // 작게 바뀌면(64 MiB 안) 다시 쓰지 않는다
        s.pools.data_every = Duration::ZERO;
        *s.fake.data.lock().unwrap() = Some(3 * GIB + 60 * (1 << 20));
        let revision = s.cluster.get::<NodeSpec>(s.node).unwrap().unwrap().revision;
        s.pools.tick().await.unwrap();
        for _ in 0..200 {
            if s.pools
                .data
                .values()
                .all(|d| d.running.as_ref().is_some_and(JoinHandle::is_finished))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        s.pools.tick().await.unwrap();
        assert_eq!(s.states()["local"].data_bytes, Some(3 * GIB));
        assert_eq!(
            s.cluster.get::<NodeSpec>(s.node).unwrap().unwrap().revision,
            revision
        );

        // 다시 켜면(재기 전) 앞 값을 이어 쓴다
        let fresh = Pools::new(s.cluster.clone(), s.root.clone(), s.fake.clone());
        s.pools = fresh;
        *s.fake.data.lock().unwrap() = None;
        s.pools.tick().await.unwrap();
        assert_eq!(s.states()["local"].data_bytes, Some(3 * GIB));
    }

    #[test]
    fn data_bytes_change_needs_the_threshold() {
        let id = Uuid::now_v7();
        let state = |data: Option<u64>| PoolState {
            pool_id: id,
            ready: true,
            total_bytes: 100 * GIB,
            available_bytes: 40 * GIB,
            device: Some("dev:1".into()),
            data_bytes: data,
            ..Default::default()
        };
        let old = BTreeMap::from([("p".to_string(), state(Some(10 * GIB)))]);
        let kept = |data| keep_capacity(&old, BTreeMap::from([("p".to_string(), state(data))]));
        // 1 %(102 MiB)가 64 MiB보다 크다
        assert_eq!(
            kept(Some(10 * GIB + 100 * (1 << 20)))["p"].data_bytes,
            Some(10 * GIB)
        );
        assert_eq!(
            kept(Some(10 * GIB + 110 * (1 << 20)))["p"].data_bytes,
            Some(10 * GIB + 110 * (1 << 20))
        );
        assert_eq!(kept(None)["p"].data_bytes, Some(10 * GIB));
        // 준비되지 않으면 잇지 않는다
        let mut down = state(None);
        down.ready = false;
        let after = keep_capacity(&old, BTreeMap::from([("p".to_string(), down)]));
        assert_eq!(after["p"].data_bytes, None);
    }

    /// `du`: 할당 블록을 세고, 건너뛸 경로와 심볼릭 링크 너머는 세지 않는다.
    #[test]
    fn du_counts_allocated_blocks_and_skips_other_pools() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("pool");
        let nested = root.join("bk");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(root.join("sub/a"), vec![1u8; 1 << 20]).unwrap();
        std::fs::write(nested.join("b"), vec![1u8; 4 << 20]).unwrap();
        // 성긴 파일: 크기는 크지만 할당은 작다
        let sparse = std::fs::File::create(root.join("sparse")).unwrap();
        sparse.set_len(1 << 30).unwrap();
        std::os::unix::fs::symlink(&nested, root.join("link")).unwrap();
        let all = du(&root, &[]).unwrap();
        let without = du(&root, std::slice::from_ref(&nested)).unwrap();
        assert!(all >= 5 << 20, "{all}");
        assert!(all < 64 << 20, "{all}");
        assert!((1 << 20..4 << 20).contains(&without), "{without}");
    }

    #[tokio::test]
    async fn records_dir_and_nfs_pools_usable_on_this_node() {
        let mut s = setup().await;
        let local = s
            .pool(
                "local",
                PoolBackend::Dir {
                    path: s.local.clone(),
                },
                vec![],
            )
            .await;
        let missing = s
            .pool(
                "missing",
                PoolBackend::Dir {
                    path: s.root.join("nope"),
                },
                vec![s.node],
            )
            .await;
        // 다른 노드만 쓰는 풀은 적지 않는다.
        s.pool("elsewhere", nfs(), vec![Uuid::now_v7()]).await;
        let nas = s.pool("nas", nfs(), vec![]).await;
        let mount_dir = s.root.join(nas.id.to_string());

        s.pools.settle().await;
        assert_eq!(
            s.fake.calls(),
            [format!(
                "mount -t nfs -o nosuid,nodev,noexec,retry=0,vers=4.2 nas:/srv/vm {}",
                mount_dir.display()
            )]
        );
        let states = s.states();
        assert_eq!(
            states.keys().collect::<Vec<_>>(),
            ["local", "missing", "nas"]
        );
        // 상태마다 어느 풀의 것인지(id) 적는다.
        assert_eq!(states["local"], ready(&local));
        assert_eq!(states["nas"], ready(&nas));
        assert_eq!(states["missing"].pool_id, missing.id);
        assert!(!states["missing"].ready);
        assert!(states["missing"].error.as_ref().unwrap().contains("nope"));

        // 이미 마운트돼 있으면 다시 마운트하지 않고, 바뀐 것이 없으면 쓰지 않는다.
        let revision = s.cluster.get::<NodeSpec>(s.node).unwrap().unwrap().revision;
        s.pools.tick().await.unwrap();
        assert_eq!(s.fake.calls(), Vec::<String>::new());
        let after = s.cluster.get::<NodeSpec>(s.node).unwrap().unwrap().revision;
        assert_eq!(after, revision);

        // 용량이 1 GiB 넘게 바뀌지 않았으면 다시 쓰지 않는다. 지표 기록에는 거르기 전 값과 준비된 풀만 넘긴다.
        let levels = Arc::new(PoolLevels::default());
        s.pools.levels = Some(levels.clone());
        s.fake.extra.store(GIB - 1, Ordering::SeqCst);
        s.pools.tick().await.unwrap();
        let after = s.cluster.get::<NodeSpec>(s.node).unwrap().unwrap().revision;
        assert_eq!(after, revision);
        assert_eq!(s.states()["nas"], ready(&nas));
        let levels = levels.get();
        assert_eq!(
            levels.keys().copied().collect::<BTreeSet<_>>(),
            BTreeSet::from([local.id, nas.id])
        );
        assert_eq!(levels[&nas.id].0, ready(&nas).total_bytes + GIB - 1);
        s.fake.extra.store(GIB, Ordering::SeqCst);
        s.pools.tick().await.unwrap();
        let state = &s.states()["nas"];
        assert_eq!(state.total_bytes, 101 * GIB);
        assert_eq!(state.available_bytes, 41 * GIB);
        s.cluster.shutdown().await.unwrap();
    }

    fn lvm(vg: &str, thinpool: &str) -> PoolBackend {
        PoolBackend::LvmThin {
            vg: vg.into(),
            thinpool: thinpool.into(),
        }
    }

    fn lv(name: &str, attr: &str, size_bytes: u64, data_percent: Option<f64>) -> LvInfo {
        LvInfo {
            name: name.into(),
            attr: attr.into(),
            size_bytes,
            data_percent,
        }
    }

    /// LVM-thin 풀은 `lvs`로 thin pool을 확인해 크기와 데이터 사용률로 용량을 적는다. VG나 LV가
    /// 없거나 thin pool이 아니면 이유와 함께 준비되지 않았다.
    #[tokio::test]
    async fn records_lvm_thin_pool_states() {
        let mut s = setup().await;
        s.fake.lvs.lock().unwrap().insert(
            "vg0".into(),
            vec![
                lv("tp", "twi-aotz--", 100 * GIB, Some(60.0)),
                lv("data", "-wi-a-----", 10 * GIB, None),
            ],
        );
        let tp = s.pool("tp", lvm("vg0", "tp"), vec![]).await;
        let plain = s.pool("plain", lvm("vg0", "data"), vec![]).await;
        let gone = s.pool("gone", lvm("vg0", "nope"), vec![]).await;
        let novg = s.pool("novg", lvm("vg1", "tp"), vec![]).await;

        s.pools.settle().await;
        let states = s.states();
        // 장치는 VG/thin pool, 풀 자료는 thin pool의 사용
        assert_eq!(
            states["tp"],
            PoolState {
                device: Some("lvm-thin:vg0/tp".into()),
                data_bytes: Some(60 * GIB),
                ..ready(&tp)
            }
        );
        assert_eq!(
            states["plain"],
            not_ready(plain.id, "vg0/data is not a thin pool".into())
        );
        assert_eq!(
            states["gone"],
            not_ready(gone.id, "Failed to find logical volume \"vg0/nope\"".into())
        );
        assert_eq!(
            states["novg"],
            not_ready(novg.id, "Volume group \"vg1\" not found".into())
        );
        // 마운트하지 않는다.
        let mut calls = s.fake.calls();
        calls.sort();
        calls.dedup();
        assert_eq!(
            calls,
            ["lvs vg0/data", "lvs vg0/nope", "lvs vg0/tp", "lvs vg1/tp"]
        );
        s.cluster.shutdown().await.unwrap();
    }

    /// 멈춘 `lvs`는 시간 제한 뒤 준비되지 않았다고 적고, 다른 풀의 기록을 막지 않는다.
    #[tokio::test]
    async fn hung_lvs_times_out() {
        let mut s = setup().await;
        let local = PoolBackend::Dir {
            path: s.local.clone(),
        };
        let local = s.pool("local", local, vec![]).await;
        let tp = s.pool("tp", lvm("vg0", "tp"), vec![]).await;
        s.fake.hang_lvs.store(true, Ordering::SeqCst);
        let started = Instant::now();
        s.pools.tick().await.unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(s.states()["local"], ready(&local));
        assert_eq!(s.states()["tp"], not_ready(tp.id, LVS_TIMED_OUT.into()));
        s.cluster.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn lvm_thin_is_not_checked_where_unsupported() {
        let mut s = setup().await;
        s.pools.lvm_supported = false;
        let tp = s.pool("tp", lvm("vg0", "tp"), vec![]).await;
        s.pools.tick().await.unwrap();
        assert_eq!(s.fake.calls(), Vec::<String>::new());
        assert_eq!(
            s.states()["tp"],
            not_ready(tp.id, "lvm-thin pools are not supported on macOS".into())
        );
        s.cluster.shutdown().await.unwrap();
    }

    fn zfs(dataset: &str) -> PoolBackend {
        PoolBackend::Zfs {
            dataset: dataset.into(),
        }
    }

    fn dataset(kind: &str, available_bytes: u64, used_bytes: u64) -> ZfsDataset {
        ZfsDataset {
            kind: kind.into(),
            space: ZfsSpace {
                available_bytes,
                used_bytes,
            },
        }
    }

    /// ZFS 풀은 `zfs get`으로 데이터셋을 확인해 `available`+`used`를 전체로, `available`을 남은
    /// 용량으로 적는다. 데이터셋이 없거나 zvol이면 이유와 함께 준비되지 않았다.
    #[tokio::test]
    async fn records_zfs_pool_states() {
        let mut s = setup().await;
        {
            let mut datasets = s.fake.datasets.lock().unwrap();
            datasets.insert("tank/opl".into(), dataset("filesystem", 40 * GIB, 60 * GIB));
            datasets.insert("tank/vol".into(), dataset("volume", 40 * GIB, 10 * GIB));
            datasets.insert("tank/huge".into(), dataset("filesystem", u64::MAX, GIB));
        }
        let z = s.pool("z", zfs("tank/opl"), vec![]).await;
        let huge = s.pool("huge", zfs("tank/huge"), vec![]).await;
        let vol = s.pool("vol", zfs("tank/vol"), vec![]).await;
        let gone = s.pool("gone", zfs("tank/gone"), vec![]).await;

        s.pools.settle().await;
        let states = s.states();
        // 장치는 데이터셋, 풀 자료는 그 `used`
        assert_eq!(
            states["z"],
            PoolState {
                device: Some("zfs:tank/opl".into()),
                data_bytes: Some(60 * GIB),
                ..ready(&z)
            }
        );
        // 합이 넘치면 가장 큰 값이다.
        assert_eq!(
            states["huge"],
            PoolState {
                total_bytes: u64::MAX,
                available_bytes: u64::MAX,
                device: Some("zfs:tank/huge".into()),
                data_bytes: Some(GIB),
                ..ready(&huge)
            }
        );
        assert_eq!(
            states["vol"],
            not_ready(
                vol.id,
                "tank/vol is a volume, not a filesystem dataset".into()
            )
        );
        assert_eq!(
            states["gone"],
            not_ready(
                gone.id,
                "cannot open 'tank/gone': dataset does not exist".into()
            )
        );
        // 마운트하지 않는다.
        let mut calls = s.fake.calls();
        calls.sort();
        calls.dedup();
        assert_eq!(
            calls,
            [
                "zfs get tank/gone",
                "zfs get tank/huge",
                "zfs get tank/opl",
                "zfs get tank/vol"
            ]
        );
        s.cluster.shutdown().await.unwrap();
    }

    /// 멈춘 `zfs`는 시간 제한 뒤 준비되지 않았다고 적고, 다른 풀의 기록을 막지 않는다.
    #[tokio::test]
    async fn hung_zfs_times_out() {
        let mut s = setup().await;
        let local = PoolBackend::Dir {
            path: s.local.clone(),
        };
        let local = s.pool("local", local, vec![]).await;
        let z = s.pool("z", zfs("tank/opl"), vec![]).await;
        s.fake.hang_zfs.store(true, Ordering::SeqCst);
        let started = Instant::now();
        s.pools.tick().await.unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(s.states()["local"], ready(&local));
        assert_eq!(s.states()["z"], not_ready(z.id, ZFS_TIMED_OUT.into()));
        s.cluster.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn zfs_is_not_checked_where_unsupported() {
        let mut s = setup().await;
        s.pools.zfs_supported = false;
        let z = s.pool("z", zfs("tank/opl"), vec![]).await;
        s.pools.tick().await.unwrap();
        assert_eq!(s.fake.calls(), Vec::<String>::new());
        assert_eq!(
            s.states()["z"],
            not_ready(z.id, "zfs pools are not supported on macOS".into())
        );
        s.cluster.shutdown().await.unwrap();
    }

    fn rbd(
        pool: &str,
        namespace: Option<&str>,
        user: Option<&str>,
        conf: Option<&str>,
    ) -> PoolBackend {
        PoolBackend::Rbd {
            pool: pool.into(),
            namespace: namespace.map(Into::into),
            user: user.map(Into::into),
            conf: conf.map(Into::into),
        }
    }

    fn space(available_bytes: u64, stored_bytes: u64) -> RbdSpace {
        RbdSpace {
            available_bytes,
            stored_bytes,
        }
    }

    /// RBD 풀은 `rbd ls`로 풀(네임스페이스)에 접근할 수 있으면 준비됐고, 용량은 `ceph df`의
    /// `max_avail`+`stored`와 `max_avail`이다. 사용자가 없으면 `admin`으로 접속한다. 접근할 수
    /// 없으면 이유와 함께 준비되지 않았다. 마운트하지 않는다.
    #[tokio::test]
    async fn records_rbd_pool_states() {
        let mut s = setup().await;
        {
            let mut rbd = s.fake.rbd.lock().unwrap();
            rbd.insert("rbd".into(), space(40 * GIB, 60 * GIB));
            rbd.insert("rbd/opl".into(), space(40 * GIB, 60 * GIB));
            rbd.insert("huge".into(), space(u64::MAX, GIB));
        }
        let r = s.pool("r", rbd("rbd", None, None, None), vec![]).await;
        let ns = rbd("rbd", Some("opl"), Some("opl"), Some("/etc/ceph/opl.conf"));
        let ns = s.pool("ns", ns, vec![]).await;
        let huge = s.pool("huge", rbd("huge", None, None, None), vec![]).await;
        let gone = s.pool("gone", rbd("gone", None, None, None), vec![]).await;

        s.pools.settle().await;
        let states = s.states();
        assert_eq!(states["r"], ready(&r));
        assert_eq!(states["ns"], ready(&ns));
        // 합이 넘치면 가장 큰 값이다.
        assert_eq!(
            states["huge"],
            PoolState {
                total_bytes: u64::MAX,
                available_bytes: u64::MAX,
                ..ready(&huge)
            }
        );
        assert_eq!(
            states["gone"],
            not_ready(
                gone.id,
                "rbd: error opening pool 'gone': (2) No such file or directory".into()
            )
        );
        let mut calls = s.fake.calls();
        calls.sort();
        calls.dedup();
        assert_eq!(
            calls,
            [
                "qemu rbd",
                "rbd ls gone --id admin",
                "rbd ls huge --id admin",
                "rbd ls rbd --id admin",
                "rbd ls rbd/opl --id opl --conf /etc/ceph/opl.conf",
            ]
        );
        // QEMU의 rbd 드라이버는 한 번 확인하면 다시 확인하지 않는다.
        s.pools.tick().await.unwrap();
        assert!(!s.fake.calls().contains(&"qemu rbd".to_string()));
        s.cluster.shutdown().await.unwrap();
    }

    /// 계획 90: RBD 풀을 확인할 때 Ceph fsid를 읽어 같은 저장소 판정의 정체로 적는다(읽지 못하면 없음 — 위 시험).
    #[tokio::test]
    async fn records_the_ceph_fsid_of_rbd_pools() {
        let mut s = setup().await;
        s.fake
            .rbd
            .lock()
            .unwrap()
            .insert("rbd".into(), space(40 * GIB, 60 * GIB));
        *s.fake.ceph_fsid.lock().unwrap() = Some("0851efa7-c274-4d7d-a734-b3a881914253".into());
        let r = s.pool("r", rbd("rbd", None, None, None), vec![]).await;
        s.pools.settle().await;
        assert_eq!(
            s.states()["r"],
            PoolState {
                ceph_fsid: Some("0851efa7-c274-4d7d-a734-b3a881914253".into()),
                ..ready(&r)
            }
        );
        s.cluster.shutdown().await.unwrap();
    }

    fn lvm_shared(vg: &str, iscsi: Option<(&str, &str)>) -> PoolBackend {
        PoolBackend::LvmShared {
            vg: vg.into(),
            iscsi: iscsi.map(|(portal, target)| IscsiTarget {
                portal: portal.into(),
                target: target.into(),
            }),
        }
    }

    fn vg(name: &str, lock_type: &str, size_bytes: u64, free_bytes: u64) -> VgInfo {
        VgInfo {
            name: name.into(),
            lock_type: lock_type.into(),
            size_bytes,
            free_bytes,
            uuid: String::new(),
        }
    }

    const IQN: &str = "iqn.2003-01.org.linux-iscsi.san:opl";

    /// 공유 LVM 풀은 iSCSI에 로그인하고(있으면) VG 잠금을 시작한 뒤 `vgs`로 확인한다. 잠금 종류가
    /// `sanlock`·`dlm`이면 준비됐고 용량은 VG의 크기와 남은 공간이다. 잠금이 없는 VG나 없는 VG는 이유와
    /// 함께 준비되지 않았다. 마운트하지 않는다.
    #[tokio::test]
    async fn records_lvm_shared_pool_states() {
        let mut s = setup().await;
        {
            let mut vgs = s.fake.vgs.lock().unwrap();
            vgs.insert("san".into(), vg("san", "sanlock", 100 * GIB, 40 * GIB));
            vgs.insert("fc".into(), vg("fc", "dlm", 100 * GIB, 40 * GIB));
            vgs.insert("local".into(), vg("local", "", 100 * GIB, 40 * GIB));
        }
        let san = s
            .pool("san", lvm_shared("san", Some(("10.0.0.9", IQN))), vec![])
            .await;
        let fc = s.pool("fc", lvm_shared("fc", None), vec![]).await;
        let local = s.pool("local", lvm_shared("local", None), vec![]).await;
        let gone = s.pool("gone", lvm_shared("gone", None), vec![]).await;

        s.pools.settle().await;
        let states = s.states();
        assert_eq!(states["san"], ready(&san));
        assert_eq!(states["fc"], ready(&fc));
        assert_eq!(
            states["local"],
            not_ready(
                local.id,
                "volume group local is not a shared (lvmlockd) VG".into()
            )
        );
        assert_eq!(
            states["gone"],
            not_ready(gone.id, "Volume group \"gone\" not found".into())
        );
        let mut calls = s.fake.calls();
        calls.sort();
        calls.dedup();
        assert_eq!(
            calls,
            [
                format!("iscsiadm login {IQN} -p 10.0.0.9"),
                "vgchange --lockstart fc".into(),
                "vgchange --lockstart gone".into(),
                "vgchange --lockstart local".into(),
                "vgchange --lockstart san".into(),
                "vgs fc".into(),
                "vgs local".into(),
                "vgs san".into(),
            ]
        );
        s.cluster.shutdown().await.unwrap();
    }

    /// 계획 91-4: VG UUID를 읽으면 공유 VG의 정체·잠금 종류·이 노드의 host_id(읽지 못하면 없음)를 적는다. UUID를 모르면
    /// (빈 값) 적지 않는다.
    #[tokio::test]
    async fn records_the_shared_vg_identity_and_host_id() {
        let mut s = setup().await;
        let uuid = "Xk3pQ2-aB1c-dE2f-gH3i-jK4l-mN5o-pQ6r7s";
        {
            let mut vgs = s.fake.vgs.lock().unwrap();
            let mut san = vg("san", "sanlock", 100 * GIB, 40 * GIB);
            san.uuid = uuid.into();
            vgs.insert("san".into(), san);
            let mut fc = vg("fc", "dlm", 100 * GIB, 40 * GIB);
            fc.uuid = "Dlm000".into();
            vgs.insert("fc".into(), fc);
            vgs.insert("old".into(), vg("old", "sanlock", 100 * GIB, 40 * GIB));
        }
        *s.fake.host_id.lock().unwrap() = Some(3);
        let san = s.pool("san", lvm_shared("san", None), vec![]).await;
        let fc = s.pool("fc", lvm_shared("fc", None), vec![]).await;
        let old = s.pool("old", lvm_shared("old", None), vec![]).await;
        s.pools.settle().await;
        let states = s.states();
        let with = |pool: &StoragePool, uuid: &str, lock: &str, host: Option<u16>| PoolState {
            shared_vg: Some(SharedVgState {
                uuid: uuid.into(),
                lock_type: lock.into(),
                host_id: host,
            }),
            ..ready(pool)
        };
        assert_eq!(states["san"], with(&san, uuid, "sanlock", Some(3)));
        assert_eq!(states["fc"], with(&fc, "Dlm000", "dlm", Some(3)));
        assert_eq!(states["old"], ready(&old));

        // host_id를 읽지 못하면 없이 적고 풀은 그대로 준비됐다.
        *s.fake.host_id.lock().unwrap() = None;
        s.pools.settle().await;
        assert_eq!(s.states()["san"], with(&san, uuid, "sanlock", None));
        s.cluster.shutdown().await.unwrap();
    }

    /// `lvmconfig local/host_id`의 출력: 1~2000만, 빈칸·여러 줄 견딤.
    #[test]
    fn parses_the_lvm_host_id() {
        assert_eq!(parse_lvm_host_id("host_id=1\n"), Some(1));
        assert_eq!(parse_lvm_host_id("  host_id = 2000\n"), Some(2000));
        assert_eq!(parse_lvm_host_id("local {\n\thost_id=7\n}\n"), Some(7));
        assert_eq!(parse_lvm_host_id("host_id=0\n"), None);
        assert_eq!(parse_lvm_host_id("host_id=2001\n"), None);
        assert_eq!(parse_lvm_host_id("host_idx=3\n"), None);
        assert_eq!(parse_lvm_host_id(""), None);
    }

    /// iSCSI 로그인이 실패하면 그 이유로 준비되지 않았고 잠금을 시작하지 않는다.
    #[tokio::test]
    async fn lvm_shared_pools_need_the_iscsi_login() {
        let mut s = setup().await;
        s.fake
            .vgs
            .lock()
            .unwrap()
            .insert("san".into(), vg("san", "sanlock", 100 * GIB, 40 * GIB));
        let error = "iscsiadm: No portals found";
        *s.fake.iscsi_error.lock().unwrap() = Some(error.into());
        let san = s
            .pool("san", lvm_shared("san", Some(("10.0.0.9", IQN))), vec![])
            .await;
        s.pools.tick().await.unwrap();
        assert_eq!(
            s.fake.calls(),
            [format!("iscsiadm login {IQN} -p 10.0.0.9")]
        );
        assert_eq!(s.states()["san"], not_ready(san.id, error.into()));
        s.cluster.shutdown().await.unwrap();
    }

    /// 오래 걸리는 잠금 시작은 죽이지 않고 두며 다른 풀의 기록을 막지 않는다. 그동안 새로 시작하지
    /// 않고, 끝나면 그 결과를 적는다.
    #[tokio::test]
    async fn slow_lock_start_does_not_hold_up_other_pools() {
        let mut s = setup().await;
        let local = PoolBackend::Dir {
            path: s.local.clone(),
        };
        let local = s.pool("local", local, vec![]).await;
        s.fake
            .vgs
            .lock()
            .unwrap()
            .insert("san".into(), vg("san", "sanlock", 100 * GIB, 40 * GIB));
        let san = s.pool("san", lvm_shared("san", None), vec![]).await;
        s.fake.hang_lockstart.store(true, Ordering::SeqCst);
        let starting = not_ready(san.id, LVM_SHARED_STARTING.into());
        let started = Instant::now();
        s.pools.tick().await.unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(s.states()["local"], ready(&local));
        assert_eq!(s.states()["san"], starting);
        s.pools.tick().await.unwrap();
        assert_eq!(s.fake.calls(), ["vgchange --lockstart san"]);
        assert_eq!(s.states()["san"], starting);

        s.fake.hang_lockstart.store(false, Ordering::SeqCst);
        s.pools.tick().await.unwrap();
        assert_eq!(s.fake.calls(), ["vgs san"]);
        assert_eq!(s.states()["san"], ready(&san));
        assert!(s.pools.lvm_shared_checks.is_empty());
        s.cluster.shutdown().await.unwrap();
    }

    /// 잠금 시작이 도는 동안 풀을 이 노드에서 쓸 수 없게 되어도 그 작업을 버리지 않는다. 다시 쓸 수
    /// 있게 되면 새로 시작하지 않고 그 결과를 쓴다.
    #[tokio::test]
    async fn lock_start_in_progress_is_kept_while_the_pool_is_unusable() {
        let mut s = setup().await;
        s.fake
            .vgs
            .lock()
            .unwrap()
            .insert("san".into(), vg("san", "sanlock", 100 * GIB, 40 * GIB));
        let san = s.pool("san", lvm_shared("san", None), vec![]).await;
        s.fake.hang_lockstart.store(true, Ordering::SeqCst);
        s.pools.tick().await.unwrap();
        assert_eq!(s.fake.calls(), ["vgchange --lockstart san"]);

        let set_nodes = |nodes: Vec<Uuid>| {
            let spec = StoragePoolSpec {
                nodes,
                ..san.spec.clone()
            };
            let cluster = s.cluster.clone();
            async move {
                cluster
                    .update_spec(san.id, None, Default::default(), &spec)
                    .await
                    .unwrap();
            }
        };
        set_nodes(vec![Uuid::now_v7()]).await;
        s.pools.tick().await.unwrap();
        assert!(s.pools.lvm_shared_checks.contains_key(&san.id));

        set_nodes(vec![]).await;
        s.fake.hang_lockstart.store(false, Ordering::SeqCst);
        s.pools.tick().await.unwrap();
        assert_eq!(s.fake.calls(), ["vgs san"]);
        assert_eq!(s.states()["san"], ready(&san));
        assert!(s.pools.lvm_shared_checks.is_empty());
        s.cluster.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn lvm_shared_is_not_checked_where_unsupported() {
        let mut s = setup().await;
        s.pools.lvm_supported = false;
        let san = s.pool("san", lvm_shared("san", None), vec![]).await;
        s.pools.tick().await.unwrap();
        assert_eq!(s.fake.calls(), Vec::<String>::new());
        assert_eq!(
            s.states()["san"],
            not_ready(san.id, "lvm-shared pools are not supported on macOS".into())
        );
        s.cluster.shutdown().await.unwrap();
    }

    /// `iscsiadm -m session`의 출력에서 타깃의 세션을 찾는다(포털은 보지 않는다).
    #[test]
    fn finds_iscsi_sessions_by_target() {
        let sessions = format!(
            "tcp: [1] 127.0.0.1:3260,1 {IQN} (non-flash)\n\
             tcp: [2] [fd00::9]:3260,1 iqn.2003-01.org.other:x (non-flash)\n"
        );
        assert!(iscsi_session_present(&sessions, IQN));
        assert!(iscsi_session_present(&sessions, "iqn.2003-01.org.other:x"));
        assert!(!iscsi_session_present(
            &sessions,
            "iqn.2003-01.org.linux-iscsi.san"
        ));
        assert!(!iscsi_session_present("", IQN));
    }

    /// QEMU에 rbd 블록 드라이버가 없으면 RBD 풀은 그 이유로 준비되지 않았고 `rbd`를 부르지 않는다.
    /// 드라이버를 설치하면 다음 새로 고침에서 준비된다.
    #[tokio::test]
    async fn rbd_pools_need_the_qemu_rbd_driver() {
        let mut s = setup().await;
        s.fake
            .rbd
            .lock()
            .unwrap()
            .insert("rbd".into(), space(40 * GIB, 60 * GIB));
        s.fake.no_qemu_rbd.store(true, Ordering::SeqCst);
        let r = s.pool("r", rbd("rbd", None, None, None), vec![]).await;
        s.pools.tick().await.unwrap();
        assert_eq!(s.fake.calls(), ["qemu rbd"]);
        assert_eq!(s.states()["r"], not_ready(r.id, QEMU_NO_RBD.into()));

        s.fake.no_qemu_rbd.store(false, Ordering::SeqCst);
        s.pools.tick().await.unwrap();
        assert_eq!(s.fake.calls(), ["qemu rbd", "rbd ls rbd --id admin"]);
        assert_eq!(s.states()["r"], ready(&r));
        s.cluster.shutdown().await.unwrap();
    }

    /// QEMU rbd 드라이브 확인: 모르는 드라이버면 없음, rbd 드라이버의 인자 오류면 있음, 그 밖은
    /// 확인하지 못한 것이다.
    #[test]
    fn classifies_the_qemu_rbd_probe() {
        let drive = "qemu-system-x86_64: -drive driver=rbd,if=none:";
        assert_eq!(
            qemu_rbd_result(&format!("{drive} Unknown driver 'rbd'\n")),
            Err(QEMU_NO_RBD.to_string())
        );
        for missing in [
            "Parameter 'pool' is missing",
            "Parameter 'image' is missing",
        ] {
            assert_eq!(qemu_rbd_result(&format!("{drive} {missing}\n")), Ok(()));
        }
        for other in [
            String::new(),
            "qemu-system-x86_64: cannot allocate memory\n".into(),
            format!("{drive} Could not open 'x': Permission denied\n"),
            format!("{drive} Could not open image: pool not found\n"),
        ] {
            let err = qemu_rbd_result(&other).unwrap_err();
            assert!(
                err.starts_with("cannot check the qemu rbd block driver"),
                "{err}"
            );
        }
    }

    /// 멈춘 `rbd`는 시간 제한 뒤 준비되지 않았다고 적고, 다른 풀의 기록을 막지 않는다.
    #[tokio::test]
    async fn hung_rbd_times_out() {
        let mut s = setup().await;
        let local = PoolBackend::Dir {
            path: s.local.clone(),
        };
        let local = s.pool("local", local, vec![]).await;
        let r = s.pool("r", rbd("rbd", None, None, None), vec![]).await;
        s.fake.hang_rbd.store(true, Ordering::SeqCst);
        let started = Instant::now();
        s.pools.tick().await.unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(s.states()["local"], ready(&local));
        assert_eq!(s.states()["r"], not_ready(r.id, RBD_TIMED_OUT.into()));
        s.cluster.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn rbd_is_not_checked_where_unsupported() {
        let mut s = setup().await;
        s.pools.rbd_supported = false;
        let r = s.pool("r", rbd("rbd", None, None, None), vec![]).await;
        s.pools.tick().await.unwrap();
        assert_eq!(s.fake.calls(), Vec::<String>::new());
        assert_eq!(
            s.states()["r"],
            not_ready(r.id, "rbd pools are not supported on macOS".into())
        );
        s.cluster.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn refreshes_as_soon_as_a_pool_is_created() {
        let s = setup().await;
        let dir = |path: &Path| PoolBackend::Dir {
            path: path.to_path_buf(),
        };
        s.pool("first", dir(&s.local), vec![]).await;
        let (stop, rx) = oneshot::channel();
        // 주기는 길게 둔다. 첫 새로 고침 뒤에 만든 풀도 주기를 기다리지 않고 적는다.
        let task = tokio::spawn(run_pools(s.pools, Duration::from_secs(3600), rx));
        let wait_ready = |name: &'static str| {
            let cluster = s.cluster.clone();
            let node = s.node;
            async move {
                let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
                loop {
                    let states = cluster.get::<NodeSpec>(node).unwrap().unwrap().status.pools;
                    if states.get(name).is_some_and(|p| p.ready) {
                        return;
                    }
                    assert!(tokio::time::Instant::now() < deadline, "{name}: {states:?}");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        };
        wait_ready("first").await;
        let local = Resource::new(
            "local",
            StoragePoolSpec {
                backend: dir(&s.local),
                nodes: vec![],
                shared: false,
                backups: false,
                folder: None,
                backup_lock_days: None,
            },
        );
        s.cluster.create(&local).await.unwrap();
        wait_ready("local").await;
        stop.send(()).unwrap();
        task.await.unwrap();
        s.cluster.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn mount_failure_is_reported_and_retried() {
        let mut s = setup().await;
        let nas = s.pool("nas", nfs(), vec![]).await;
        *s.fake.mount_error.lock().unwrap() = Some("mount.nfs: access denied by server".into());
        let denied = not_ready(nas.id, "mount.nfs: access denied by server".into());
        s.pools.settle().await;
        assert_eq!(s.states()["nas"], denied);
        assert_eq!(s.fake.calls().len(), 1);
        assert_eq!(s.pools.backoff[&nas.id].delay, Duration::from_secs(15));
        // 백오프 동안에는 다시 마운트하지 않고 마지막 오류를 둔다.
        *s.fake.mount_error.lock().unwrap() = None;
        s.pools.settle().await;
        assert_eq!(s.fake.calls(), Vec::<String>::new());
        assert_eq!(s.states()["nas"], denied);
        // 시간이 지나 다시 실패하면 두 배로 기다린다.
        *s.fake.mount_error.lock().unwrap() = Some("mount.nfs: access denied by server".into());
        s.pools.backoff.get_mut(&nas.id).unwrap().until = Instant::now();
        s.pools.settle().await;
        assert_eq!(s.fake.calls().len(), 1);
        assert_eq!(s.pools.backoff[&nas.id].delay, Duration::from_secs(30));
        // 다음 시도가 성공하면 준비되고 백오프를 잊는다.
        *s.fake.mount_error.lock().unwrap() = None;
        s.pools.backoff.get_mut(&nas.id).unwrap().until = Instant::now();
        s.pools.settle().await;
        assert_eq!(s.fake.calls().len(), 1);
        assert_eq!(s.states()["nas"], ready(&nas));
        assert!(s.pools.backoff.is_empty());
        s.cluster.shutdown().await.unwrap();
    }

    #[test]
    fn mount_backoff_doubles_up_to_five_minutes() {
        let mut delays = vec![next_backoff(None)];
        for _ in 0..6 {
            delays.push(next_backoff(delays.last().copied()));
        }
        assert_eq!(
            delays,
            [15, 30, 60, 120, 240, 300, 300].map(Duration::from_secs)
        );
    }

    #[tokio::test]
    async fn a_hung_mount_does_not_hold_up_other_pools() {
        let mut s = setup().await;
        let local = PoolBackend::Dir {
            path: s.local.clone(),
        };
        let local = s.pool("local", local, vec![]).await;
        let slow = PoolBackend::Nfs {
            server: "nas".into(),
            export: "/srv/slow".into(),
            options: None,
        };
        let slow = s.pool("slow", slow, vec![]).await;
        s.fake.hang_slow_mount.store(true, Ordering::SeqCst);
        let in_progress = not_ready(slow.id, "mount in progress".into());

        // 멈춘 마운트(시간 제한 30초)를 기다리지 않고 다른 풀의 상태를 적는다.
        let started = Instant::now();
        s.pools.tick().await.unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(s.states()["local"], ready(&local));
        assert_eq!(s.states()["slow"], in_progress);
        // 진행 중인 마운트가 있으면 새로 시작하지 않는다.
        s.pools.tick().await.unwrap();
        assert_eq!(s.fake.calls().len(), 1);
        assert_eq!(s.states()["slow"], in_progress);

        // 그동안 만든 다른 NFS 풀은 따로 마운트돼 준비된다.
        let nas = s.pool("nas", nfs(), vec![]).await;
        s.pools.tick().await.unwrap();
        tokio::time::timeout(Duration::from_secs(10), s.pools.done.notified())
            .await
            .unwrap();
        s.pools.tick().await.unwrap();
        assert_eq!(s.states()["nas"], ready(&nas));
        assert_eq!(s.states()["slow"], in_progress);
        assert_eq!(s.fake.calls().len(), 1);

        s.fake.hang_slow_mount.store(false, Ordering::SeqCst);
        s.pools.settle().await;
        assert_eq!(s.states()["slow"], ready(&slow));
        s.cluster.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn pool_being_unmounted_is_not_ready_while_still_mounted() {
        let mut s = setup().await;
        let nas = s.pool("nas", nfs(), vec![]).await;
        s.pools.settle().await;
        assert_eq!(s.states()["nas"], ready(&nas));
        // 이 노드에서 쓰지 않게 돼 언마운트를 시작했고, 끝나기 전에 다시 쓰게 됐다. 아직 mountinfo에
        // 보여도 곧 풀린다.
        s.pools.unmounting.insert(s.root.join(nas.id.to_string()));
        s.pools.tick().await.unwrap();
        let state = &s.states()["nas"];
        assert!(!state.ready);
        assert_eq!(state.error.as_deref(), Some(MOUNT_IN_PROGRESS));
        s.cluster.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn nfs_is_not_mounted_where_unsupported() {
        let mut s = setup().await;
        s.pools.nfs_supported = false;
        let nas = s.pool("nas", nfs(), vec![]).await;
        s.pools.tick().await.unwrap();
        assert_eq!(s.fake.calls(), Vec::<String>::new());
        assert_eq!(
            s.states()["nas"],
            not_ready(nas.id, "nfs pools are not supported on macOS".into())
        );
        s.cluster.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn stuck_check_reports_not_responding_and_is_skipped_until_it_ends() {
        let mut s = setup().await;
        let nas = s.pool("nas", nfs(), vec![]).await;
        s.fake.hang.store(true, Ordering::SeqCst);
        s.pools.settle().await;
        assert_eq!(
            s.states()["nas"],
            not_ready(nas.id, "nfs server not responding".into())
        );
        // 앞 확인이 멈춰 있는 동안 새 확인을 시작하지 않는다.
        s.pools.tick().await.unwrap();
        assert_eq!(*s.fake.checks.lock().unwrap(), 1);
        assert_eq!(
            s.states()["nas"],
            not_ready(nas.id, "nfs server not responding".into())
        );
        // 기록된 상태가 같은 이름의 다른 풀(지우고 다시 만든 풀)의 것이면 그대로 두지 않는다.
        let mut me = s.cluster.get::<NodeSpec>(s.node).unwrap().unwrap();
        let stale = PoolState {
            pool_id: Uuid::now_v7(),
            ..ready(&nas)
        };
        me.status.pools.insert("nas".into(), stale);
        s.cluster
            .update_status::<NodeSpec>(s.node, &me.status)
            .await
            .unwrap();
        s.pools.tick().await.unwrap();
        assert_eq!(
            s.states()["nas"],
            not_ready(nas.id, "nfs server not responding".into())
        );
        s.fake.hang.store(false, Ordering::SeqCst);
        // 멈췄던 확인이 실제로 끝날 때까지 기다린다(느린 머신에서는 50ms로 모자랐다).
        tokio::time::timeout(Duration::from_secs(10), async {
            while !s.pools.stuck[&nas.id].is_finished() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        s.pools.tick().await.unwrap();
        assert_eq!(*s.fake.checks.lock().unwrap(), 2);
        assert_eq!(s.states()["nas"], ready(&nas));
        s.cluster.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn unmounts_nfs_pools_no_longer_usable_unless_a_running_vm_uses_them() {
        let mut s = setup().await;
        let nas = s.pool("nas", nfs(), vec![]).await;
        let mount_dir = s.root.join(nas.id.to_string());
        s.pools.settle().await;
        s.fake.calls();
        // 이 노드에서 도는 VM이 이 풀의 볼륨을 쓴다.
        let volume = Resource::new(
            "disk1",
            VolumeSpec {
                pool: "nas".into(),
                size_bytes: 1 << 20,
                format: orbivisor_types::runtime::ImageFormat::Qcow2,
                content: Default::default(),
                base: None,
            },
        );
        s.cluster.create(&volume).await.unwrap();
        let spec: VmSpec = serde_json::from_value(serde_json::json!({
            "cpu": { "sockets": 1, "cores": 1 },
            "memory_mib": 512,
            "machine": "q35",
            "disks": [{ "volume": "disk1", "bus": "virtio-blk" }],
        }))
        .unwrap();
        let vm = Resource::new("vm1", spec);
        s.cluster.create(&vm).await.unwrap();
        let running = VmStatus {
            phase: VmPhase::Running,
            node: Some(s.node),
            ..Default::default()
        };
        s.cluster
            .update_status::<VmSpec>(vm.id, &running)
            .await
            .unwrap();
        // 풀에서 이 노드를 뺀다.
        let spec = StoragePoolSpec {
            nodes: vec![Uuid::now_v7()],
            ..nas.spec.clone()
        };
        s.cluster
            .update_spec(nas.id, None, Default::default(), &spec)
            .await
            .unwrap();

        s.pools.tick().await.unwrap();
        assert_eq!(s.fake.calls(), Vec::<String>::new());
        assert!(s.states().is_empty());
        assert!(mount_dir.is_dir());

        // VM이 멈추면 언마운트하고 마운트 지점을 지운다.
        s.cluster
            .update_status::<VmSpec>(vm.id, &VmStatus::default())
            .await
            .unwrap();
        s.pools.settle().await;
        assert_eq!(s.fake.calls(), [format!("umount {}", mount_dir.display())]);
        assert!(!mount_dir.exists());
        s.cluster.shutdown().await.unwrap();
    }
}
