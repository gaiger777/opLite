//! 노드별 풀 상태. 이 노드가 쓸 수 있는 풀마다 준비 여부와 용량을 `NodeStatus.pools`에 적는다.
//! NFS·CephFS 풀은 `{data_dir}/pools/{풀 id}`에 마운트하고, 이 노드가 쓸 수 없게 된 그 풀은 언마운트한다.
//! LVM-thin 풀은 `lvs`로 thin pool을, ZFS 풀은 `zfs get`으로 데이터셋을, RBD 풀은 `rbd ls`와
//! `ceph df`로 Ceph 풀을(그 전에 QEMU의 rbd 블록 드라이버를) 확인한다. 공유 LVM 풀은 iSCSI나 NVMe/TCP에
//! 붙고(있으면) VG 잠금을 시작한 뒤 `vgs`로 공유 VG를 확인한다.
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
use orbivisor_driver::mounts::{
    cephfs_mount_args, cephfs_mount_error, cephfs_secret_file, is_mount_point, is_pool_mounted,
    pool_mount_points,
};
use orbivisor_driver::nvme::NvmeFs;
use orbivisor_driver::san::SanHost;
use orbivisor_driver::virtiofs;
use orbivisor_driver::{Capacity, LvInfo, RbdSpace, VgInfo, ZfsDataset};
use orbivisor_types::node::{
    FC_SAN, FcPath, FcPort, FcPortState, IscsiState, Node, NodeSpec, NodeStatus, NvmeState,
    PoolImportFile, PoolState, SanNodeState, SanPathState, SharedVgState,
};
use orbivisor_types::resource::Kind;
use orbivisor_types::san::{SanAccess, SanFcPath, SanLunSize, SanNodeScan, SanVgStep};
use orbivisor_types::share::ShareSpec;
use orbivisor_types::storage::{
    IscsiChap, IscsiTarget, NvmeTarget, POOL_MOUNT_IN_PROGRESS, PoolBackend, StoragePool,
    StoragePoolSpec, USAGE_MIN_CHANGE, VolumeSpec, is_shared,
};
use orbivisor_types::task::{Task, TaskSpec};
use orbivisor_types::vm::{Vm, VmPhase, VmSpec};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use uuid::Uuid;

use crate::metrics::history::PoolLevels;

/// `mount`·`umount`를 기다리는 시간
pub const MOUNT_TIMEOUT: Duration = Duration::from_secs(30);
/// 쓰기 확인과 용량 읽기(LVM-thin은 `lvs`, ZFS는 `zfs get`, RBD는 `rbd ls`와 `ceph df`)를 기다리는 시간. NFS 서버가 멈추면 이 작업이 멈춘다.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
const NFS_UNSUPPORTED: &str = "nfs pools are not supported on macOS";
const CEPHFS_UNSUPPORTED: &str = "cephfs pools are not supported on macOS";
const LVM_UNSUPPORTED: &str = "lvm-thin pools are not supported on macOS";
const ZFS_UNSUPPORTED: &str = "zfs pools are not supported on macOS";
const RBD_UNSUPPORTED: &str = "rbd pools are not supported on macOS";
const LVM_SHARED_UNSUPPORTED: &str = "lvm-shared pools are not supported on macOS";
/// iSCSI 로그인이나 VG 잠금 시작이 확인 시간 안에 끝나지 않았다(처음 잠금 시작은 오래 걸린다).
const LVM_SHARED_STARTING: &str = "iscsi login or vg lock start in progress";
/// 커널의 NVMe 다중 경로가 꺼진 노드(포털 둘이면 같은 LUN이 두 장치로 보인다)
const NVME_NO_MULTIPATH: &str = "the pool has several nvme portals but this node's kernel nvme multipath is off (boot with nvme_core.multipath=Y)";
/// lvmlockd가 sanlock 임대 저장소를 잃은 잠금 공간에 대해 알리는 말(`vgchange --lockstart`는 그래도 성공한다 — 실험실 91-6)
const SANLOCK_LEASES_LOST: &str = "storage errors for sanlock leases";

/// `vgchange --lockstart`의 결과
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockStart {
    /// 시작했거나 이미 돌고 있다
    Started,
    /// lvmlockd에는 잠금 공간이 있지만 sanlock 임대 저장소를 잃었다(iSCSI 세션이 임대 만료보다 오래 끊김). 버리고 다시
    /// 시작해야 한다.
    LeasesLost,
}
const QEMU_NO_RBD: &str = "qemu has no rbd block driver";
const LVS_TIMED_OUT: &str = "lvs timed out";
const ZFS_TIMED_OUT: &str = "zfs timed out";
const RBD_TIMED_OUT: &str = "rbd timed out";
const VGS_TIMED_OUT: &str = "vgs timed out";
const PVS_TIMED_OUT: &str = "pvs timed out";
/// `iscsiadm`의 종료 코드: 세션이 이미 있다(ISCSI_ERR_SESS_EXISTS).
const ISCSI_SESSION_EXISTS: i32 = 15;
/// `iscsiadm -m session`의 종료 코드: 세션이 하나도 없다(ISCSI_ERR_NO_OBJS_FOUND). `-m node -T -p`(기록 보기)에서는 기록이 없다.
const ISCSI_NO_SESSIONS: i32 = 21;
/// `iscsiadm --login`의 종료 코드: 타깃이 CHAP 인증을 거절했다(ISCSI_ERR_LOGIN_AUTH_FAILED).
const ISCSI_AUTH_FAILED: i32 = 24;
/// 이 노드의 iSCSI 이니시에이터 이름 파일
const INITIATOR_NAME_FILE: &str = "/etc/iscsi/initiatorname.iscsi";
const NFS_NOT_RESPONDING: &str = "nfs server not responding";
const CEPHFS_NOT_RESPONDING: &str = "the ceph file system is not responding";
const DIR_NOT_RESPONDING: &str = "pool directory not responding";
/// 마운트에 실패한 뒤 다시 시도하기까지 처음 기다리는 시간. 실패할 때마다 두 배로 늘린다.
const MOUNT_BACKOFF_INITIAL: Duration = Duration::from_secs(15);
const MOUNT_BACKOFF_MAX: Duration = Duration::from_secs(300);
/// 용량이 앞서 적은 값과 이만큼 바뀌어야 노드 상태를 다시 쓴다.
const GIB: u64 = 1 << 30;
/// 공유 볼륨 그룹의 잠금 준비(`lvmconfig` 두 번)를 다시 읽는 간격
const SAN_EVERY: Duration = Duration::from_secs(60);
/// dir 풀 디렉터리 아래 자료 크기를 다시 재는 간격(디렉터리를 다 도는 일이라 풀 확인보다 드물게)
pub const DATA_EVERY: Duration = Duration::from_secs(300);

/// 파일 풀 확인의 결과: 공간과 가져오기 폴더의 파일(계획 97)
type DirCheck = (DirSpace, Vec<PoolImportFile>);

/// 풀 디렉터리 확인의 결과: 그 파일시스템의 용량과 장치
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirSpace {
    pub capacity: Capacity,
    /// 그 디렉터리가 놓인 장치(`dev:{st_dev}`). 모르면 없다.
    pub device: Option<String>,
}

/// 노드가 iSCSI 타깃에 로그인할 재료(계획 91 §4.2). CHAP·추가 포털이 없으면 옛 길(발견 → 로그인) 그대로다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IscsiLogin {
    pub portal: String,
    pub portals: Vec<String>,
    pub target: String,
    pub chap: Option<IscsiChap>,
    /// 노드 기록에 쓴 자격의 SHA-256(`{data_dir}/iscsi/{풀 id}.applied`, 0600) — 바뀌었을 때만 다시 쓴다.
    pub applied: PathBuf,
}

impl IscsiLogin {
    fn new(t: IscsiTarget, applied: PathBuf) -> Self {
        Self {
            portal: t.portal,
            portals: t.portals,
            target: t.target,
            chap: t.chap,
            applied,
        }
    }

    /// 로그인할 포털 모두(`portal` 먼저)
    fn all_portals(&self) -> Vec<&str> {
        std::iter::once(self.portal.as_str())
            .chain(self.portals.iter().map(String::as_str))
            .collect()
    }

    /// 계획 91 길(정적 기록·인증 쓰기·포털마다 로그인)을 쓰는지
    fn extended(&self) -> bool {
        self.chap.is_some() || !self.portals.is_empty()
    }

    /// 노드 기록에 쓸 것(타깃·포털·자격)의 SHA-256(16진). 비밀은 지문으로만 남는다(파일은 0600).
    fn digest(&self) -> String {
        use sha2::{Digest, Sha256};
        let chap = self.chap.as_ref().map(|c| {
            (
                c.user.as_str(),
                c.secret.expose(),
                c.mutual
                    .as_ref()
                    .map(|m| (m.user.as_str(), m.secret.expose())),
            )
        });
        let text = serde_json::to_string(&(&self.target, self.all_portals(), chap))
            .expect("strings serialize");
        Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

/// 끝난 명령의 결과(종료 코드·stdout·stderr)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CmdOut {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl CmdOut {
    fn ok(&self) -> bool {
        self.code == Some(0)
    }

    /// 실패 글: stderr 첫 줄(비면 종료 코드). 명령 인자(비밀)는 넣지 않는다.
    fn failure(&self, program: &str) -> String {
        self.stderr
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map_or_else(
                || match self.code {
                    Some(code) => format!("{program} failed: exit status: {code}"),
                    None => format!("{program} failed: killed by a signal"),
                },
                str::to_string,
            )
    }
}

/// 명령 실행(계획 91 iSCSI 길 — 시험은 가짜로 인자를 모은다)
#[async_trait]
pub trait Runner: Send + Sync {
    /// `program args`를 끝까지 실행한다. 실행하지 못하면 그 까닭.
    async fn run(&self, program: &str, args: &[String]) -> Result<CmdOut, String>;
}

/// 실제 명령
struct SystemRunner;

#[async_trait]
impl Runner for SystemRunner {
    async fn run(&self, program: &str, args: &[String]) -> Result<CmdOut, String> {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = run_to_end(program, &args).await?;
        Ok(CmdOut {
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| (*a).to_string()).collect()
}

/// 포털의 노드 기록 보기(`-m node -T T -p P` — 없으면 종료 코드 21)
fn iscsi_record_args(target: &str, portal: &str) -> Vec<String> {
    strings(&["-m", "node", "-T", target, "-p", portal])
}

/// 포털의 정적 노드 기록 만들기(발견 없이 — 계획 91 §4.2 2번)
fn iscsi_new_record_args(target: &str, portal: &str) -> Vec<String> {
    strings(&["-m", "node", "-T", target, "-p", portal, "-o", "new"])
}

/// 노드 기록의 인증 칸 쓰기(`-o update -n 칸 -v 값`) 차례. CHAP이 없으면 `authmethod None`과 칸 비우기, 상호 CHAP이 없으면
/// 상호 칸 비우기. open-iscsi는 비밀을 인자로만 받는다(§4.3 — 자격이 바뀔 때만 부른다).
fn iscsi_auth_args(target: &str, portal: &str, chap: Option<&IscsiChap>) -> Vec<Vec<String>> {
    let (method, user, secret) = match chap {
        Some(c) => ("CHAP", c.user.as_str(), c.secret.expose()),
        None => ("None", "", ""),
    };
    let (user_in, secret_in) = chap
        .and_then(|c| c.mutual.as_ref())
        .map_or(("", ""), |m| (m.user.as_str(), m.secret.expose()));
    [
        ("node.session.auth.authmethod", method),
        ("node.session.auth.username", user),
        ("node.session.auth.password", secret),
        ("node.session.auth.username_in", user_in),
        ("node.session.auth.password_in", secret_in),
    ]
    .iter()
    .map(|(name, value)| {
        strings(&[
            "-m", "node", "-T", target, "-p", portal, "-o", "update", "-n", name, "-v", value,
        ])
    })
    .collect()
}

/// 포털 하나에 로그인
fn iscsi_portal_login_args(target: &str, portal: &str) -> Vec<String> {
    strings(&["-m", "node", "-T", target, "-p", portal, "--login"])
}

/// 포털 로그인의 결과: 0·15(세션 있음)는 성공, 24는 CHAP 거절 글, 그 밖은 stderr 첫 줄
fn iscsi_login_result(portal: &str, out: &CmdOut) -> Result<(), String> {
    match out.code {
        Some(0) | Some(ISCSI_SESSION_EXISTS) => Ok(()),
        Some(ISCSI_AUTH_FAILED) => Err(format!(
            "iscsi login to {portal} failed: CHAP authentication rejected (check the chap user and secret on the target)"
        )),
        _ => Err(format!(
            "iscsi login to {portal} failed: {}",
            out.failure("iscsiadm")
        )),
    }
}

/// 옛 길(CHAP·추가 포털 없음 — 계획 91 전과 같은 명령): 타깃의 세션이 있으면 그대로 둔다. 없으면 sendtargets로 찾은 뒤
/// 로그인하고(종료 코드 15 "세션 있음"은 성공) `udevadm settle`.
pub async fn iscsi_login_discovery(
    run: &dyn Runner,
    portal: &str,
    target: &str,
) -> Result<(), String> {
    let out = run.run("iscsiadm", &strings(&["-m", "session"])).await?;
    if out.code != Some(ISCSI_NO_SESSIONS) {
        if !out.ok() {
            return Err(out.failure("iscsiadm"));
        }
        if iscsi_session_count(&out.stdout, target) > 0 {
            return Ok(());
        }
    }
    let discovery = strings(&["-m", "discovery", "-t", "sendtargets", "-p", portal]);
    let out = run.run("iscsiadm", &discovery).await?;
    if !out.ok() {
        return Err(out.failure("iscsiadm"));
    }
    let out = run
        .run("iscsiadm", &iscsi_portal_login_args(target, portal))
        .await?;
    if !out.ok() && out.code != Some(ISCSI_SESSION_EXISTS) {
        return Err(out.failure("iscsiadm"));
    }
    let out = run.run("udevadm", &strings(&["settle"])).await?;
    if !out.ok() {
        return Err(out.failure("udevadm"));
    }
    Ok(())
}

/// 계획 91 길: 포털마다 정적 기록(없으면 만듦) → 자격이 바뀌었거나 기록을 새로 만들었으면 인증 칸 쓰기(세션은 끊지 않는다) →
/// 타깃의 세션이 포털 수보다 적으면 포털마다 로그인 → `udevadm settle`. 한 포털이라도 세션이 있으면 성공이다(다른 경로가 빠진
/// 것은 상태의 세션 수와 HA 경로 검사가 보인다). 오류 글에는 명령 인자(비밀)를 넣지 않는다.
pub async fn iscsi_login_static(run: &dyn Runner, login: &IscsiLogin) -> Result<(), String> {
    // 저장된 비밀을 풀지 못했다(계획 172): 빈 비밀로 노드 기록을 덮지 않는다.
    if login.chap.as_ref().is_some_and(|c| {
        c.secret.is_empty() || c.mutual.as_ref().is_some_and(|m| m.secret.is_empty())
    }) {
        return Err("this node does not have the key that opens the stored chap secret yet".into());
    }
    let target = login.target.as_str();
    let portals = login.all_portals();
    let mut created = false;
    for portal in &portals {
        let out = run
            .run("iscsiadm", &iscsi_record_args(target, portal))
            .await?;
        match out.code {
            Some(0) => {}
            Some(ISCSI_NO_SESSIONS) => {
                let out = run
                    .run("iscsiadm", &iscsi_new_record_args(target, portal))
                    .await?;
                if !out.ok() {
                    return Err(format!(
                        "cannot add the iscsi node record for {portal}: {}",
                        out.failure("iscsiadm")
                    ));
                }
                created = true;
            }
            _ => {
                return Err(format!(
                    "cannot read the iscsi node record for {portal}: {}",
                    out.failure("iscsiadm")
                ));
            }
        }
    }
    let digest = login.digest();
    let applied = std::fs::read_to_string(&login.applied).ok();
    if created || applied.as_deref().map(str::trim) != Some(digest.as_str()) {
        for portal in &portals {
            for args in iscsi_auth_args(target, portal, login.chap.as_ref()) {
                let out = run.run("iscsiadm", &args).await?;
                if !out.ok() {
                    return Err(format!(
                        "cannot set the iscsi login settings for {portal}: {}",
                        out.failure("iscsiadm")
                    ));
                }
            }
        }
        write_applied(&login.applied, &digest)
            .map_err(|e| format!("cannot write {}: {e}", login.applied.display()))?;
    }
    let out = run.run("iscsiadm", &strings(&["-m", "session"])).await?;
    let sessions = match out.code {
        Some(ISCSI_NO_SESSIONS) => 0,
        Some(0) => iscsi_session_count(&out.stdout, target),
        _ => return Err(out.failure("iscsiadm")),
    };
    if sessions >= portals.len() {
        return Ok(());
    }
    let mut first_error = None;
    let mut logged_in = sessions > 0;
    for portal in &portals {
        let out = run
            .run("iscsiadm", &iscsi_portal_login_args(target, portal))
            .await?;
        match iscsi_login_result(portal, &out) {
            Ok(()) => logged_in = true,
            Err(e) => {
                tracing::debug!(%portal, error = %e, "iscsi login failed");
                first_error.get_or_insert(e);
            }
        }
    }
    if !logged_in && let Some(e) = first_error {
        return Err(e);
    }
    let out = run.run("udevadm", &strings(&["settle"])).await?;
    if !out.ok() {
        return Err(out.failure("udevadm"));
    }
    Ok(())
}

/// 적용한 자격의 지문을 0600 파일로 쓴다(디렉터리가 없으면 만든다).
fn write_applied(path: &Path, digest: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(digest.as_bytes())
}

/// `/etc/iscsi/initiatorname.iscsi`의 `InitiatorName=`(주석·빈 값은 건넌다)
fn parse_initiator_name(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .find_map(|l| l.strip_prefix("InitiatorName="))
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_string)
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
    /// iSCSI 타깃에 로그인한다. CHAP·추가 포털이 없으면 타깃의 세션이 없을 때 포털에서 찾아 로그인하고(옛 길), 있으면
    /// [`iscsi_login_static`]. 실패하면 그 까닭(비밀은 넣지 않는다).
    async fn iscsi_login(&self, login: &IscsiLogin) -> Result<(), String>;
    /// 이 노드의 이니시에이터 이름과 타깃 `target`의 로그인된 세션 수
    async fn iscsi_state(&self, target: &str) -> IscsiState;
    /// NVMe/TCP 서브시스템의 빠진 포털에 붙는다(계획 181). 하나라도 살아 있으면 성공이고, 실패하면 그 까닭(키는 넣지 않는다).
    async fn nvme_connect(&self, target: &NvmeTarget) -> Result<(), String>;
    /// 이 노드의 호스트 NQN과 포털마다의 연결
    async fn nvme_state(&self, target: &NvmeTarget) -> NvmeState;
    /// 커널의 NVMe 다중 경로가 켜져 있는지
    fn nvme_multipath(&self) -> bool;
    /// 여러 포털의 iSCSI를 위해 다중 경로(multipathd)를 켠다. 켤 수 없으면 까닭을 돌려준다(계획 181).
    async fn ensure_multipath(&self) -> Result<(), String>;
    /// 이름이 `vg`인 공유 볼륨 그룹의 LUN을 이 노드의 LVM에 등록한다(계획 181). `uuid`는 다른 노드가 알린 것. 등록했는지를
    /// 돌려준다.
    async fn import_vg(&self, vg: &str, uuid: Option<&str>) -> Result<bool, String>;
    /// SAN을 다시 훑고, UUID가 `uuid`인 볼륨 그룹의 LUN 크기를 다시 읽는다(계획 189).
    async fn reread_luns(&self, uuid: &str) -> Result<(), String>;
    /// 공유 볼륨 그룹의 잠금 준비(계획 181). LVM이 없으면 오류다.
    async fn san_state(&self) -> Result<SanNodeState, String>;
    /// 이 노드의 FC HBA 포트
    async fn fc_ports(&self) -> Result<Vec<FcPort>, String>;
    /// VG `vg`로 가는 FC 경로. `before`는 앞에 본 것이다(사라진 경로를 알아본다). FC가 아니면 비었다.
    async fn fc_paths(&self, vg: &str, before: Vec<FcPath>) -> Vec<FcPath>;
    /// VG `vg`가 경로가 둘 이상인데 묶이지 않은 FC LUN에 있으면 묶는다. 묶지 못하면 까닭을 돌려준다.
    async fn bundle_fc(&self, vg: &str) -> Result<(), String>;
    /// VG `vg`의 PV가 모두 다중 경로(dm-multipath, 경로 둘 이상) 장치인지. 읽지 못하면 그 까닭.
    async fn vg_multipath(&self, vg: &str) -> Result<bool, String>;
    /// VG `vg`의 잠금을 시작한다(`vgchange --lockstart`). 실패하면 stderr.
    async fn lvm_lockstart(&self, vg: &str) -> Result<LockStart, String>;
    /// 이 노드에서 켜진 VG `vg`의 LV 수(`lvs --select lv_active=active`). 실패하면 stderr.
    async fn lvm_active_lvs(&self, vg: &str) -> Result<usize, String>;
    /// lvmlockd가 잃은 VG `vg`의 잠금 공간을 버린다(`lvmlockctl --drop`). 실패하면 stderr.
    async fn lvm_drop_lockspace(&self, vg: &str) -> Result<(), String>;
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

    /// 옛 길: 세션이 있으면 그대로 둔다. 없으면 sendtargets로 찾은 뒤 로그인하고, 장치 노드가 생길 때까지
    /// 기다린다. 그 사이 다른 쪽이 로그인했으면(세션이 이미 있음) 성공이다. 시간 제한으로 죽이지
    /// 않는다(iscsiadm이 스스로 시간 제한을 둔다). CHAP·추가 포털이 있으면 [`iscsi_login_static`].
    async fn iscsi_login(&self, login: &IscsiLogin) -> Result<(), String> {
        if login.extended() {
            return iscsi_login_static(&SystemRunner, login).await;
        }
        iscsi_login_discovery(&SystemRunner, &login.portal, &login.target).await
    }

    async fn iscsi_state(&self, target: &str) -> IscsiState {
        let net = orbivisor_driver::NetFs::default();
        IscsiState {
            initiator: std::fs::read_to_string(INITIATOR_NAME_FILE)
                .ok()
                .and_then(|t| parse_initiator_name(&t)),
            sessions: u32::try_from(orbivisor_driver::iscsi_sessions(&net, target))
                .unwrap_or(u32::MAX),
        }
    }

    async fn nvme_connect(&self, target: &NvmeTarget) -> Result<(), String> {
        // 모듈이 이미 있으면 아무 일도 하지 않는다.
        run("modprobe", &["nvme-tcp".into()]).await?;
        let portals = orbivisor_driver::nvme::resolve(target).await;
        let target = target.clone();
        tokio::task::spawn_blocking(move || NvmeFs::default().connect(&target, &portals))
            .await
            .map_err(|e| format!("nvme connect failed: {e}"))??;
        run("udevadm", &["settle".into()]).await
    }

    async fn nvme_state(&self, target: &NvmeTarget) -> NvmeState {
        let portals = orbivisor_driver::nvme::resolve(target).await;
        NvmeFs::default().state(&target.nqn, &portals)
    }

    fn nvme_multipath(&self) -> bool {
        NvmeFs::default().multipath()
    }

    async fn ensure_multipath(&self) -> Result<(), String> {
        SanHost::default().ensure_multipath().await.map(|_| ())
    }

    async fn import_vg(&self, vg: &str, uuid: Option<&str>) -> Result<bool, String> {
        SanHost::default().import_vg(vg, uuid).await
    }

    async fn reread_luns(&self, uuid: &str) -> Result<(), String> {
        let step = SanVgStep::Resize { uuid: uuid.into() };
        SanHost::default().vg_step(&step).await.map(drop)
    }

    async fn san_state(&self) -> Result<SanNodeState, String> {
        SanHost::default().state().await
    }

    async fn fc_ports(&self) -> Result<Vec<FcPort>, String> {
        SanHost::default().fc_ports().await
    }

    async fn fc_paths(&self, vg: &str, before: Vec<FcPath>) -> Vec<FcPath> {
        if !Path::new("/sys/class/fc_host").exists() {
            return Vec::new();
        }
        // 장치를 모르면 경로가 바뀌었는지도 모른다.
        let Ok(devices) = orbivisor_driver::pvs(Path::new("pvs"), vg).await else {
            return before;
        };
        SanHost::default().fc_paths(devices, before).await
    }

    async fn bundle_fc(&self, vg: &str) -> Result<(), String> {
        if !Path::new("/sys/class/fc_host").exists() {
            return Ok(());
        }
        // 이 노드의 LVM에 아직 없는 볼륨 그룹은 등록할 때 묶는다.
        let Ok(devices) = orbivisor_driver::pvs(Path::new("pvs"), vg).await else {
            return Ok(());
        };
        // multipathd가 뜨면 몇 초면 묶는다. 이미 쓰고 있는 볼륨 그룹이면 묶이지 않으므로, 준비된 풀이 늦은 것이 되지 않게 짧게 기다린다.
        let wait = Duration::from_secs(10);
        SanHost::default().bundle_fc(&devices, wait).await
    }

    async fn vg_multipath(&self, vg: &str) -> Result<bool, String> {
        let devices = orbivisor_driver::pvs(Path::new("pvs"), vg).await?;
        let net = orbivisor_driver::NetFs::default();
        Ok(!devices.is_empty()
            && devices
                .iter()
                .all(|d| orbivisor_driver::pv_paths(&net, d).total >= 2))
    }

    /// 처음에는 sanlock 임대 때문에 오래 걸릴 수 있다. 이미 시작했으면 곧바로 끝난다. 시간 제한으로
    /// 죽이지 않는다.
    async fn lvm_lockstart(&self, vg: &str) -> Result<LockStart, String> {
        let out = run_to_end("vgchange", &["--lockstart", vg]).await?;
        if !out.status.success() {
            return Err(failure("vgchange", &out));
        }
        let said = [&out.stdout, &out.stderr]
            .iter()
            .any(|b| String::from_utf8_lossy(b).contains(SANLOCK_LEASES_LOST));
        Ok(if said {
            LockStart::LeasesLost
        } else {
            LockStart::Started
        })
    }

    async fn lvm_active_lvs(&self, vg: &str) -> Result<usize, String> {
        let out = run_to_end(
            "lvs",
            &[
                "--noheadings",
                "-o",
                "lv_name",
                "--select",
                "lv_active=active",
                vg,
            ],
        )
        .await?;
        if !out.status.success() {
            return Err(failure("lvs", &out));
        }
        Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .count())
    }

    async fn lvm_drop_lockspace(&self, vg: &str) -> Result<(), String> {
        let out = run_to_end("lvmlockctl", &["--drop", vg]).await?;
        if !out.status.success() {
            return Err(failure("lvmlockctl", &out));
        }
        Ok(())
    }

    async fn lvm_vg(&self, vg: &str) -> Result<VgInfo, String> {
        let out = tokio::process::Command::new("vgs")
            .args(["--reportformat", "json", "--units", "b", "--nosuffix", "-o"])
            .arg("vg_name,vg_lock_type,vg_size,vg_free,vg_uuid,vg_missing_pv_count")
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
        let mut info = orbivisor_driver::parse_vgs(&out.stdout)
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|v| v.name == vg)
            .ok_or_else(|| format!("volume group {vg} not found"))?;
        // LVM 설정에 따라 경고가 JSON의 `log`에도, 표준 오류에도 온다.
        info.old_size = [&out.stdout, &out.stderr]
            .iter()
            .any(|t| orbivisor_driver::vg_has_old_size(vg, &String::from_utf8_lossy(t)));
        Ok(info)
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

/// `iscsiadm -m session`의 출력(`tcp: [1] 10.0.0.9:3260,1 iqn.… (non-flash)`)에서 타깃 `target`의
/// 세션 수. 포털은 보지 않는다(호스트 이름 포털도 세션에는 주소로 보인다).
fn iscsi_session_count(sessions: &str, target: &str) -> usize {
    sessions
        .lines()
        .filter(|l| l.split_whitespace().nth(3) == Some(target))
        .count()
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
        // 오류의 글로 까닭을 가린다.
        .env("LC_ALL", "C")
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

const NFS_OPTIONS: &str = "nosuid,nodev,noexec,retry=0";
/// 풀이 버전을 정하지 않았을 때. 4.2에서는 커널이 `fallocate`(ALLOCATE·DEALLOCATE)를 파일을 연 root가 아니라 그때의 사용자로 보내므로,
/// 권한을 내린 QEMU(`orbivisor-qemu`)의 0 쓰기와 TRIM이 EACCES로 실패해 게스트가 디스크 오류를 본다. 4.1에는 그 명령이 없어 QEMU가 0을 쓴다.
const NFS_VERSION: &str = ",vers=4.1";

/// 마운트 옵션이 NFS 버전을 정했는지
fn sets_nfs_version(options: &str) -> bool {
    options.split(',').any(|o| {
        let key = o.split('=').next().unwrap_or(o);
        matches!(
            key,
            "vers" | "nfsvers" | "v2" | "v3" | "v4" | "v4.0" | "v4.1" | "v4.2"
        )
    })
}

/// NFS 풀을 마운트한다. 풀이 버전을 정하지 않았고(`any_version`) 서버가 [`NFS_VERSION`]을 모르면(NFSv3만 하는 서버) 버전을
/// 서버와 정하게 다시 한다.
async fn mount_nfs(ops: &dyn MountOps, args: &[OsString], any_version: bool) -> Result<(), String> {
    let result = ops.mount(args).await;
    let plain = format!("{NFS_OPTIONS}{NFS_VERSION}");
    match &result {
        Err(e) if any_version && e.contains("rotocol not supported") => {
            let opts = args[3].to_string_lossy();
            let Some(rest) = opts.strip_prefix(&plain) else {
                return result;
            };
            let mut args = args.to_vec();
            args[3] = format!("{NFS_OPTIONS}{rest}").into();
            ops.mount(&args).await
        }
        _ => result,
    }
}

/// `mount -t nfs -o nosuid,nodev,noexec,retry=0[,vers=4.1][,options] server:export dir`의 인자. 풀에는 이미지
/// 파일만 두므로 setuid·장치 파일·실행을 늘 막는다. `retry=0`은 시간 제한으로 `mount`를 끝낸 뒤
/// mount.nfs가 앞에서 계속 다시 시도하지 않게 한다(다시 시도는 마운터가 한다). 사용자 옵션은 그
/// 뒤에 붙어 `retry`도 바꿀 수 있다. IPv6 서버는 `[...]`로 감싼다.
pub fn mount_args(server: &str, export: &str, options: Option<&str>, dir: &Path) -> Vec<OsString> {
    let source = if server.contains(':') {
        format!("[{server}]:{export}")
    } else {
        format!("{server}:{export}")
    };
    let mut opts = String::from(NFS_OPTIONS);
    if !options.is_some_and(sets_nfs_version) {
        opts.push_str(NFS_VERSION);
    }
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

/// 훑어보기가 배열에 붙기를 기다리는 시간. 그래도 LUN 목록은 읽어 알린다.
const SCAN_CONNECT_TIMEOUT: Duration = Duration::from_secs(60);

/// 받아들인 경로가 적히기를 기다리는 시간. 묻는 API가 기다리는 60초보다 짧다.
const ACCEPT_WAIT: Duration = Duration::from_secs(50);

/// 이 노드에서 배열에 붙어 LUN을 읽는다(계획 181 훑어보기). 풀 준비와 같은 길로 붙으므로 뒤에 만든 풀이 그 연결을 이어 쓴다.
pub struct SanScanner {
    qemu_binary: PathBuf,
    /// `{data_dir}/iscsi`
    iscsi_dir: PathBuf,
    /// 붙는 일은 하나씩. 닿지 않는 배열에는 몇 분 걸리고 도중에 멈추지 않는다.
    connecting: Arc<tokio::sync::Mutex<()>>,
    accepts: mpsc::Sender<AcceptPaths>,
}

/// 끊긴 FC 경로를 받아들이라는 요청: 풀 id, 관리자가 본 경로, 받아들인 수의 답. 경로는 [`PoolMounter`]만 적으므로 그것이 처리한다.
pub type AcceptPaths = (Uuid, Vec<SanFcPath>, oneshot::Sender<Vec<SanFcPath>>);

impl SanScanner {
    pub fn new(data_dir: &Path, qemu_binary: PathBuf, accepts: mpsc::Sender<AcceptPaths>) -> Self {
        Self {
            accepts,
            qemu_binary,
            iscsi_dir: data_dir.join("iscsi"),
            connecting: Default::default(),
        }
    }

    /// 배열에 붙고 이 노드의 이름과 붙지 못한 까닭을 돌려준다.
    async fn connect(&self, access: SanAccess) -> (Option<String>, Option<String>) {
        let link = match (access.iscsi, access.nvme) {
            (Some(t), _) => {
                let name = orbivisor_types::audit_chain::sha256_hex(t.target.as_bytes());
                let applied = self.iscsi_dir.join(format!("scan-{name}.applied"));
                SanLink::Iscsi(IscsiLogin::new(t, applied))
            }
            (None, Some(t)) => SanLink::Nvme(t),
            (None, None) => return (None, None),
        };
        let ops = SystemMount {
            qemu_binary: self.qemu_binary.clone(),
        };
        let error = match self.connecting.clone().try_lock_owned() {
            Err(_) => Some("still connecting from an earlier scan; try again soon".into()),
            Ok(guard) => {
                let link = link.clone();
                let ops = SystemMount {
                    qemu_binary: self.qemu_binary.clone(),
                };
                let task = tokio::spawn(async move {
                    let _guard = guard;
                    let mut multipathd = None;
                    if let SanLink::Iscsi(login) = &link {
                        // 앞 훑어보기 뒤에 풀이 자격을 바꿨을 수 있다: 늘 다시 쓰고, 지문을 남기지 않는다.
                        let _ = std::fs::remove_file(&login.applied);
                        if link.portals() > 1 {
                            multipathd = ops.ensure_multipath().await.err();
                        }
                    }
                    let connected = link.connect(&ops).await;
                    if let SanLink::Iscsi(login) = &link {
                        let _ = std::fs::remove_file(&login.applied);
                    }
                    connected.err().or(multipathd)
                });
                match tokio::time::timeout(SCAN_CONNECT_TIMEOUT, task).await {
                    Ok(Ok(e)) => e,
                    Ok(Err(e)) => Some(e.to_string()),
                    Err(_) => Some("some portals do not answer; still connecting".into()),
                }
            }
        };
        let initiator = match link.state(&ops).await {
            SanState::Iscsi(s) => s.initiator,
            SanState::Nvme(s) => s.host_nqn,
        };
        (initiator, error)
    }
}

#[async_trait]
impl orbivisor_peer::SanSource for SanScanner {
    async fn scan(&self, access: SanAccess) -> Result<SanNodeScan, String> {
        let direct = access.iscsi.is_none() && access.nvme.is_none();
        let (mut initiator, error) = self.connect(access).await;
        let san = SanHost::default();
        let rescan = san.rescan().await;
        let fc = san.fc_ports().await.unwrap_or_default();
        // NVMe/FC 배열은 호스트를 WWPN이 아니라 호스트 NQN으로 등록한다.
        if direct && fc.iter().flat_map(|p| &p.targets).any(|t| t.nvme) {
            initiator = NvmeFs::default().host_nqn();
        }
        Ok(SanNodeScan {
            initiator,
            error: error.or(rescan),
            luns: san.luns().await?,
            fc,
        })
    }

    async fn vg_step(&self, step: SanVgStep) -> Result<Vec<SanLunSize>, String> {
        SanHost::default().vg_step(&step).await
    }

    async fn accept_paths(
        &self,
        pool: Uuid,
        paths: Vec<SanFcPath>,
    ) -> Result<Vec<SanFcPath>, String> {
        let (answer, done) = oneshot::channel();
        let sent = self.accepts.send((pool, paths, answer)).await;
        sent.map_err(|_| "this node is shutting down")?;
        // 물은 쪽이 기다리기를 그만둔 뒤에 받아들이지 않는다.
        let done = tokio::time::timeout(ACCEPT_WAIT, done).await;
        let done = done.map_err(|_| "timed out")?;
        done.map_err(|_| "this node cannot check the pool; see its state".into())
    }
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
        accepts: mpsc::Receiver<AcceptPaths>,
    ) -> Self {
        let mut pools = Pools::new(cluster, mount_root, Arc::new(SystemMount { qemu_binary }));
        pools.levels = Some(levels);
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run_pools(pools, refresh, accepts, rx)),
        }
    }

    /// 멈춘다. 마운트는 그대로 둔다.
    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

async fn run_pools(
    mut pools: Pools,
    refresh: Duration,
    mut accepts: mpsc::Receiver<AcceptPaths>,
    mut shutdown: oneshot::Receiver<()>,
) {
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
            Some(ask) = accepts.recv() => pools.accepts.push(ask),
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

/// 물은 쪽이 떠난 뒤에 받아들인 경로 `paths`를 다시 끊긴 것으로 적는다(커널에도 없으면 확인이 이미 잊었다).
fn lose_again(fc: &mut Vec<FcPath>, paths: Vec<SanFcPath>) {
    for path in paths {
        match fc.iter_mut().find(|p| path.is(p)) {
            Some(p) => p.accepted = false,
            None => fc.push(FcPath {
                port: path.port,
                target: path.target,
                state: SanPathState::Down,
                accepted: false,
            }),
        }
    }
}

/// 한 번의 새로 고침에 필요한 것
struct Pools {
    cluster: Arc<Cluster>,
    node: Uuid,
    /// NFS·CephFS 풀을 마운트하는 디렉터리(`{data_dir}/pools`)
    mount_root: PathBuf,
    /// 공유 LVM 풀마다 노드 기록에 쓴 iSCSI 자격의 지문(`{data_dir}/iscsi/{풀 id}.applied` — 계획 91)
    iscsi_dir: PathBuf,
    ops: Arc<dyn MountOps>,
    /// 이 OS가 NFS·CephFS 마운트를 지원하는지(Linux)
    mount_supported: bool,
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
    stuck: HashMap<Uuid, JoinHandle<std::io::Result<DirCheck>>>,
    /// dir 풀의 자료 크기 재기(풀 id별)
    data: HashMap<Uuid, DataUsage>,
    /// 자료 크기를 다시 재는 간격([`DATA_EVERY`])
    data_every: Duration,
    /// 시간 안에 끝나지 않은 공유 LVM 풀 확인(풀 id별). 끝날 때까지 새로 시작하지 않는다.
    lvm_shared_checks: HashMap<Uuid, JoinHandle<PoolState>>,
    /// 경로가 빠진 공유 LVM 풀의 뒤에서 도는 SAN 연결(풀 id). 끝나기 전에는 새로 시작하지 않는다.
    san_repairs: Arc<Mutex<HashSet<Uuid>>>,
    /// 볼륨 그룹의 바뀐 LUN을 따라잡는 중이거나 방금 해 본 풀([`catch_up_luns`])
    vg_imports: Arc<Mutex<HashSet<Uuid>>>,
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
    /// 끊긴 FC 경로를 받아들이라는, 아직 확인에 넘기지 않은 요청
    accepts: Vec<AcceptPaths>,
    /// 도는 확인에 넘겨 답을 기다리는 요청
    accepting: Vec<AcceptPaths>,
    /// 마지막으로 읽은 잠금 준비와 읽은 때([`SAN_EVERY`]마다 다시 읽는다)
    san: Option<(Instant, Option<SanNodeState>)>,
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
    /// SAN에 붙고(있으면) VG 잠금을 시작한 뒤 공유 VG를 `vgs`로 확인한다.
    LvmShared(String, Option<SanLink>),
}

/// 공유 LVM 풀의 LUN에 붙는 길
#[derive(Clone)]
enum SanLink {
    Iscsi(IscsiLogin),
    Nvme(NvmeTarget),
}

/// 한 번 읽은 SAN 연결 상태(풀 상태에 그대로 적는다)
#[derive(Clone)]
enum SanState {
    Iscsi(IscsiState),
    Nvme(NvmeState),
}

impl SanLink {
    fn portals(&self) -> usize {
        match self {
            Self::Iscsi(login) => login.all_portals().len(),
            Self::Nvme(target) => target.portals.len(),
        }
    }

    async fn connect(&self, ops: &dyn MountOps) -> Result<(), String> {
        match self {
            Self::Iscsi(login) => ops.iscsi_login(login).await,
            Self::Nvme(target) => ops.nvme_connect(target).await,
        }
    }

    async fn state(&self, ops: &dyn MountOps) -> SanState {
        match self {
            Self::Iscsi(login) => SanState::Iscsi(ops.iscsi_state(&login.target).await),
            Self::Nvme(target) => SanState::Nvme(ops.nvme_state(target).await),
        }
    }
}

impl SanState {
    /// 쓸 수 있는 경로 수
    fn live(&self) -> usize {
        match self {
            Self::Iscsi(s) => s.sessions as usize,
            Self::Nvme(s) => s
                .paths
                .iter()
                .filter(|p| p.state == SanPathState::Live)
                .count(),
        }
    }
}

/// 풀 하나를 따로 고치는 동안 `set`에 든 id. 끝나거나 패닉해도 뺀다(빼지 않으면 그 풀은 다시 고치지 않는다).
struct Release(Arc<Mutex<HashSet<Uuid>>>, Uuid);

impl Release {
    /// 이미 고치는 중이면 없다.
    fn take(set: &Arc<Mutex<HashSet<Uuid>>>, id: Uuid) -> Option<Self> {
        set.lock()
            .unwrap()
            .insert(id)
            .then(|| Self(set.clone(), id))
    }
}

impl Drop for Release {
    fn drop(&mut self) {
        if let Ok(mut set) = self.0.lock() {
            set.remove(&self.1);
        }
    }
}

/// 고장으로 빠진 PV는 등록으로 돌아오지 않는다: 이만큼 지나야 다시 해 본다(모든 LUN을 읽는 일이다).
const IMPORT_AGAIN: Duration = Duration::from_secs(300);

/// 꺼져 있던 사이(노드는 켜져 있고 데몬이나 망만 끊겼을 수도 있다) 다른 노드가 볼륨 그룹에 더한 LUN(계획 189)을 이 노드의 LVM에 등록하고,
/// 늘린 LUN의 크기를 다시 읽는다. 풀은 그대로 쓸 수 있으므로 기다리지 않는다.
fn catch_up_luns(
    ops: &Arc<dyn MountOps>,
    imports: &Arc<Mutex<HashSet<Uuid>>>,
    id: Uuid,
    info: &VgInfo,
) {
    if info.missing_pvs == 0 && !info.old_size {
        return;
    }
    let Some(release) = Release::take(imports, id) else {
        return;
    };
    let (ops, info) = (ops.clone(), info.clone());
    tokio::spawn(async move {
        let _release = release;
        let mut errors = Vec::from_iter(ops.reread_luns(&info.uuid).await.err());
        if info.missing_pvs > 0 {
            errors.extend(ops.import_vg(&info.name, Some(&info.uuid)).await.err());
        }
        for error in errors {
            tracing::warn!(pool = %id, %error, "reading the changed LUNs of the volume group failed");
        }
        tokio::time::sleep(IMPORT_AGAIN).await;
    });
}

/// 풀 `id`의 빠진 SAN 경로를 뒤에서 다시 붙인다(풀마다 하나만 — 도는 것이 있으면 아무것도 하지 않는다).
fn repair_san(
    ops: &Arc<dyn MountOps>,
    repairs: &Arc<Mutex<HashSet<Uuid>>>,
    id: Uuid,
    link: &SanLink,
) {
    let Some(release) = Release::take(repairs, id) else {
        return;
    };
    let (ops, link) = (ops.clone(), link.clone());
    tokio::spawn(async move {
        let _release = release;
        if let Err(error) = link.connect(ops.as_ref()).await {
            tracing::warn!(pool = %id, %error, "connecting a missing san path failed");
        }
    });
}

/// LVM이 볼륨 그룹 `vg`를 보지 못했다는 오류인지
fn vg_missing(vg: &str, error: &str) -> bool {
    error.contains(&format!("Volume group \"{vg}\" not found"))
}

/// SAN에 붙었는데 VG가 없다는 오류에 LVM 장치 파일(RHEL·Rocky 기본 `use_devicesfile = 1`은 목록에 없는 새 LUN의 PV를
/// 보지 않는다 — 실험실 91-6)을 고치는 길을 붙인다
fn devices_file_hint(vg: &str, state: &SanState, error: String) -> String {
    let sessions = state.live();
    if !vg_missing(vg, &error) {
        error
    } else if matches!(state, SanState::Iscsi(_)) && sessions > 1 {
        // 다중 경로 없이 세션이 둘이면 LVM은 같은 PV를 두 장치로 보고 그 VG를 쓰지 않는다(vgimportdevices도 못 찾는다).
        format!(
            "{error}; with {sessions} iscsi sessions LVM sees the LUN once per session and ignores it — configure multipathd, then add the multipath device with `vgimportdevices {vg}`"
        )
    } else {
        format!(
            "{error}; if this node uses an LVM devices file (/etc/lvm/devices/system.devices), add the LUN with `vgimportdevices {vg}`"
        )
    }
}

/// sanlock 임대 저장소를 잃은 VG `vg`의 잠금 공간: 이 노드에 켜진 LV가 없으면 버려 다음 확인이 다시 시작하게 하고, 있으면
/// 그대로 둔다(켜진 LV를 쓰는 VM을 먼저 꺼야 한다 — lvmlockd(8)). 어느 쪽이든 풀은 이번에 준비되지 않았고, 그 까닭을 돌려준다.
async fn recover_lost_leases(ops: &dyn MountOps, vg: &str) -> String {
    let lost = format!(
        "the sanlock lock space of volume group {vg} lost its lease storage (iscsi session or storage outage)"
    );
    match ops.lvm_active_lvs(vg).await {
        Ok(0) => match ops.lvm_drop_lockspace(vg).await {
            Ok(()) => format!("{lost}; dropped it, starting it again"),
            Err(e) => format!("{lost}; cannot drop it: {e}"),
        },
        Ok(n) => format!(
            "{lost} while {n} logical volume(s) are active on this node; stop the VMs using them, then run `lvmlockctl --drop {vg}`"
        ),
        Err(e) => format!("{lost}; cannot list active logical volumes: {e}"),
    }
}

/// 마운트에 실패한 뒤 다음 시도까지 기다리는 시간: 15초부터 실패할 때마다 두 배, 최대 5분
fn next_backoff(prev: Option<Duration>) -> Duration {
    prev.map_or(MOUNT_BACKOFF_INITIAL, |d| (d * 2).min(MOUNT_BACKOFF_MAX))
}

impl Pools {
    fn new(cluster: Arc<Cluster>, mount_root: PathBuf, ops: Arc<dyn MountOps>) -> Self {
        let NodeId(node) = cluster.id();
        // `mount_root`는 `{data_dir}/pools`다.
        let iscsi_dir = mount_root.parent().unwrap_or(&mount_root).join("iscsi");
        Self {
            cluster,
            node,
            mount_root,
            iscsi_dir,
            ops,
            mount_supported: cfg!(target_os = "linux"),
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
            san_repairs: Arc::default(),
            vg_imports: Arc::default(),
            mounting: HashSet::new(),
            unmounting: HashSet::new(),
            finished: Arc::default(),
            done: Arc::default(),
            backoff: HashMap::new(),
            umount_errors: HashMap::new(),
            levels: None,
            accepts: Vec::new(),
            accepting: Vec::new(),
            san: None,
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
        let mountinfo = if self.mount_supported {
            self.ops.mountinfo()?
        } else {
            String::new()
        };
        let mounted = pool_mount_points(&mountinfo);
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
            match self.step(pool, &mountinfo, mount_results.remove(&pool.id)) {
                Step::State(state) => {
                    states.insert(pool.name.clone(), state);
                }
                Step::Check(dir, not_responding) => {
                    // 가져오기 폴더(계획 97)의 지난 목록 — 같은 파일은 머리를 다시 읽지 않는다
                    let known = me
                        .status
                        .pools
                        .get(&pool.name)
                        .filter(|s| s.pool_id == pool.id)
                        .map(|s| s.import_files.clone())
                        .unwrap_or_default();
                    checks.push((*pool, dir, not_responding, known));
                }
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
                Step::LvmShared(vg, link) => {
                    let in_use = self.vg_in_use(pool)?;
                    let known = match &in_use {
                        Some(uuid) => Some(uuid.clone()),
                        None => self.shared_vg_uuid(pool)?,
                    };
                    let late = self.lvm_shared_checks.contains_key(&pool.id);
                    let before = me.status.pools.get(&pool.name);
                    let before = before.filter(|s| s.pool_id == pool.id);
                    let mut fc = before.map(|s| s.fc.clone()).unwrap_or_default();
                    if !late {
                        self.accept_lost(pool.id, &mut fc);
                    }
                    let task = self.lvm_shared_check(pool.id, vg, link, known, in_use, fc);
                    lvm_shared_checks.push((*pool, task, late));
                }
            }
        }
        for (pool, state) in self.check_all(checks).await {
            let state = match state {
                Some(mut state) => {
                    // 계획 194: 같은 저장소 판정의 정체(RBD 풀과 같다)
                    if state.ready && matches!(pool.spec.backend, PoolBackend::Cephfs { .. }) {
                        let dir = self.mount_root.join(pool.id.to_string());
                        state.ceph_fsid = orbivisor_driver::mounts::cephfs_fsid(&mountinfo, &dir);
                    }
                    state
                }
                // 앞 확인이 아직 멈춰 있다. 같은 풀(id)의 지난 상태를 그대로 둔다.
                None => me
                    .status
                    .pools
                    .get(&pool.name)
                    .filter(|s| s.pool_id == pool.id)
                    .cloned()
                    .unwrap_or_else(|| {
                        let why = match pool.spec.backend {
                            PoolBackend::Cephfs { .. } => CEPHFS_NOT_RESPONDING,
                            _ => NFS_NOT_RESPONDING,
                        };
                        not_ready(pool.id, why.into())
                    }),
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
        // 준비돼 있던 풀은 처음 늦은 것까지 봐준다(다른 볼륨 그룹을 만드는 동안 LVM 명령이 전역 잠금을 기다린다).
        let mut accepted = Vec::new();
        let mut reaped = Vec::new();
        for (pool, mut task, late) in lvm_shared_checks {
            let state = match tokio::time::timeout_at(deadline, &mut task).await {
                Ok(state) => {
                    if late {
                        reaped.push(pool.id);
                    }
                    let mut state = state.unwrap_or_else(|e| not_ready(pool.id, e.to_string()));
                    let mine = |(id, ..): &mut AcceptPaths| *id == pool.id;
                    for (_, mut paths, answer) in self.accepting.extract_if(.., mine) {
                        if answer.is_closed() {
                            lose_again(&mut state.fc, paths);
                            continue;
                        }
                        // 받아들인 것은 그렇게 적혔거나, 커널에도 없어 잊었다.
                        paths.retain(|a| !state.fc.iter().any(|p| a.is(p) && !p.accepted));
                        for SanFcPath { port, target } in &paths {
                            tracing::info!(pool = %pool.name, port, target, "accepted a lost FC path");
                        }
                        accepted.push((answer, paths));
                    }
                    state
                }
                Err(_) => {
                    self.lvm_shared_checks.insert(pool.id, task);
                    let before = me.status.pools.get(&pool.name);
                    match before.filter(|s| s.pool_id == pool.id) {
                        Some(s) if !late && s.ready => s.clone(),
                        // 앞에 본 FC 경로를 잊으면 끊긴 경로를 모르게 된다.
                        before => PoolState {
                            fc: before.map(|s| s.fc.clone()).unwrap_or_default(),
                            ..not_ready(pool.id, LVM_SHARED_STARTING.into())
                        },
                    }
                }
            };
            states.insert(pool.name.clone(), state);
        }
        self.measure_data(&usable, &mut states).await;
        if self.mount_supported {
            let old_user = |p: &StoragePool| {
                let PoolBackend::Cephfs { user, .. } = &p.spec.backend else {
                    return false;
                };
                let dir = self.mount_root.join(p.id.to_string());
                let mounted = orbivisor_driver::mounts::cephfs_user(&mountinfo, &dir);
                let user = user
                    .as_deref()
                    .unwrap_or(orbivisor_driver::RBD_DEFAULT_USER);
                mounted.is_some_and(|m| m != user)
            };
            // 계획 194 키 교체: 사용자가 바뀐 CephFS는 유지보수 중에 떼고(쓰는 VM이 없을 때) 다음 tick이 새 사용자로 마운트한다.
            // 이 노드의 Task가 도는 동안은 떼지 않는다: 백업은 조각 사이에 열린 파일이 없어 떼어지고, 다음 조각이 로컬 디스크에 쓰인다.
            let mut keep = usable.clone();
            if me.spec.maintenance && keep.iter().any(|p| old_user(p)) {
                let (_, tasks) = self.cluster.list::<TaskSpec>()?;
                let mine = |t: &Task| t.spec.node == self.node && !t.status.state.is_finished();
                if !tasks.iter().any(mine) {
                    keep.retain(|p| !old_user(p));
                }
            }
            self.unmount_unused(&pools, &keep, &mounted)?;
        }
        for (name, state) in &states {
            if me.status.pools.get(name).map(|s| (s.ready, &s.error))
                != Some((state.ready, &state.error))
            {
                match &state.error {
                    None => tracing::info!(pool = %name, "storage pool is ready"),
                    Some(error) if state.ready => {
                        tracing::warn!(pool = %name, %error, "storage pool is ready with a problem")
                    }
                    Some(error) => {
                        tracing::warn!(pool = %name, %error, "storage pool is not ready")
                    }
                }
            }
        }
        if let Some(levels) = &self.levels {
            levels.set(ready_levels(&states));
        }
        let san = self.san_state().await;
        self.write(states, san).await?;
        for (answer, paths) in accepted {
            let _ = answer.send(paths);
        }
        // 늦는 확인은 다음에 거둔다. 그 확인이 도는 동안 온 요청은 거둔 뒤 곧바로 새 확인에 넘긴다. 나머지는 이 노드가 확인하지 않는
        // 풀이다.
        for asked in [&mut self.accepts, &mut self.accepting] {
            asked.retain(|(pool, ..)| {
                self.lvm_shared_checks.contains_key(pool) || reaped.contains(pool)
            });
        }
        if self.accepts.iter().any(|(pool, ..)| reaped.contains(pool)) {
            self.done.notify_one();
        }
        Ok(())
    }

    /// 앞에 본 FC 경로 `fc` 가운데 관리자가 받아들이라 한 끊긴 것에 표시한다. 정말 받아들일지는 표시를 받은 확인이 지금의 경로를 보고
    /// 정한다. 물은 쪽이 떠난 요청은 버린다.
    fn accept_lost(&mut self, pool: Uuid, fc: &mut [FcPath]) {
        let mine = |(id, ..): &mut AcceptPaths| *id == pool;
        for (_, mut asked, answer) in self.accepts.extract_if(.., mine) {
            if answer.is_closed() {
                continue;
            }
            // 관리자가 본 뒤에 끊긴 경로는 받아들이지 않는다.
            asked.retain(|a| {
                let mut lost = fc.iter_mut().filter(|p| p.state != SanPathState::Live);
                lost.find(|p| a.is(p)).map(|p| p.accepted = true).is_some()
            });
            self.accepting.push((pool, asked, answer));
        }
    }

    /// 다른 노드가 알린 풀 `pool`의 볼륨 그룹 UUID(이름이 같은 남의 볼륨 그룹을 등록하지 않게)
    fn shared_vg_uuid(&self, pool: &StoragePool) -> anyhow::Result<Option<String>> {
        let (_, nodes) = self.cluster.list::<NodeSpec>()?;
        Ok(nodes
            .iter()
            .filter(|n| n.id != self.node)
            .filter_map(|n| n.status.pools.get(&pool.name))
            .filter(|s| s.pool_id == pool.id)
            .find_map(|s| s.shared_vg.as_ref().map(|vg| vg.uuid.clone())))
    }

    /// 이 노드가 따라야 할 볼륨 그룹 UUID: 풀을 쓰고 있는 다른 노드의 것. 이미 쓰고 있는 노드는 이름만 같은 다른 볼륨 그룹을 쓰는
    /// 노드 때문에 멈추지 않는다(둘이 함께 준비되었으면 id가 작은 노드가 이긴다).
    fn vg_in_use(&self, pool: &StoragePool) -> anyhow::Result<Option<String>> {
        let (_, nodes) = self.cluster.list::<NodeSpec>()?;
        let ready = |n: &Node| {
            let state = n.status.pools.get(&pool.name)?;
            // 이 노드의 온라인 표시는 잠깐 꺼질 수 있다.
            let online = n.id == self.node || n.status.online;
            let usable = online && state.pool_id == pool.id && state.ready;
            usable.then(|| state.shared_vg.as_ref().map(|vg| vg.uuid.clone()))?
        };
        let mine = nodes
            .iter()
            .any(|n| n.id == self.node && ready(n).is_some());
        Ok(nodes
            .iter()
            .filter(|n| n.id != self.node && (!mine || n.id < self.node))
            .find_map(ready))
    }

    /// 이 노드의 잠금 준비. LVM이 없거나 읽지 못하면 없고, 앞에 본 FC 포트는 읽지 못해도 남긴다(잊으면 끊긴 포트를 모르게 된다).
    async fn san_state(&mut self) -> Option<SanNodeState> {
        if !self.lvm_supported {
            return None;
        }
        if let Some((at, state)) = &self.san
            && at.elapsed() < SAN_EVERY
        {
            return state.clone();
        }
        let me = self.cluster.get::<NodeSpec>(self.node).ok().flatten();
        let before = me.and_then(|n| n.status.san).map(|s| s.fc);
        let before = before.unwrap_or_default();
        let read = tokio::time::timeout(self.check_timeout, self.ops.san_state()).await;
        let mut state = read.ok().and_then(Result::ok);
        if !before.is_empty() {
            state.get_or_insert_default();
        }
        if let Some(state) = &mut state {
            // 옛 노드는 이 칸을 버린다: 모든 노드가 알 때까지 바꾸지 않는다(노드가 막 합류하면 잠깐 그렇다).
            let read = if crate::hardware::ready(&self.cluster, self.node, FC_SAN) {
                self.ops.fc_ports().await.map_err(|error| {
                    tracing::warn!(%error, "cannot read the fc ports");
                })
            } else {
                Err(())
            };
            state.fc = match read {
                Ok(mut ports) => {
                    for port in &mut ports {
                        port.seen_online = port.state == FcPortState::Online
                            || before.iter().any(|b| b.wwpn == port.wwpn && b.seen_online);
                    }
                    ports
                }
                Err(()) => before,
            };
        }
        self.san = Some((Instant::now(), state.clone()));
        state
    }

    /// 풀 하나를 이번에 어떻게 할지 정한다. 마운트되지 않은 NFS·CephFS 풀은 마운트를 시작한다.
    /// `mount_result`는 이번에 거둔 이 풀의 마운트 결과다.
    fn step(
        &mut self,
        pool: &StoragePool,
        mountinfo: &str,
        mount_result: Option<Result<(), String>>,
    ) -> Step {
        let dir = self.mount_root.join(pool.id.to_string());
        let (kind, args, unsupported, not_responding) = match &pool.spec.backend {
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
            PoolBackend::LvmShared { vg, iscsi, nvme } => {
                if !self.lvm_supported {
                    return Step::State(not_ready(pool.id, LVM_SHARED_UNSUPPORTED.into()));
                }
                let link = match (iscsi, nvme) {
                    (Some(t), _) => Some(SanLink::Iscsi(IscsiLogin::new(
                        t.clone(),
                        self.iscsi_dir.join(format!("{}.applied", pool.id)),
                    ))),
                    (None, Some(t)) => Some(SanLink::Nvme(t.clone())),
                    (None, None) => None,
                };
                return Step::LvmShared(vg.clone(), link);
            }
            PoolBackend::Nfs {
                server,
                export,
                options,
            } => (
                "nfs",
                mount_args(server, export, options.as_deref(), &dir),
                NFS_UNSUPPORTED,
                NFS_NOT_RESPONDING,
            ),
            PoolBackend::Cephfs {
                fs,
                path,
                user,
                conf,
            } => {
                let user = user
                    .as_deref()
                    .unwrap_or(orbivisor_driver::RBD_DEFAULT_USER);
                let secret = cephfs_secret_file(conf.as_deref(), user);
                let secret = secret.exists().then_some(secret.as_path());
                let args =
                    cephfs_mount_args(fs, path.as_deref(), user, conf.as_deref(), secret, &dir);
                ("cephfs", args, CEPHFS_UNSUPPORTED, CEPHFS_NOT_RESPONDING)
            }
        };
        if !self.mount_supported {
            return Step::State(not_ready(pool.id, unsupported.into()));
        }
        // 언마운트 중이면 mountinfo에 아직 보여도 곧 풀린다. 끝난 뒤에 다시 마운트한다.
        if self.unmounting.contains(&dir) {
            return Step::State(not_ready(pool.id, POOL_MOUNT_IN_PROGRESS.into()));
        }
        if is_pool_mounted(&pool.spec.backend, mountinfo, &dir) {
            self.backoff.remove(&pool.id);
            return Step::Check(dir, not_responding);
        }
        // 이 풀의 마운트가 아니므로 쓰지 않고, 그 위에 겹쳐 마운트하지도 않는다.
        if is_mount_point(mountinfo, &dir) {
            return Step::State(not_ready(
                pool.id,
                format!(
                    "another kind of file system is mounted at {}; unmount it on this node",
                    dir.display()
                ),
            ));
        }
        if let Some(result) = mount_result {
            // 마운트가 실패했다(성공했다면 mountinfo에 보였다). 다음 시도를 미룬다.
            let error = result
                .err()
                .unwrap_or_else(|| format!("{} is not mounted after mount", dir.display()));
            let delay = next_backoff(self.backoff.get(&pool.id).map(|b| b.delay));
            tracing::debug!(pool = %pool.name, %error, ?delay, "cannot mount the {kind} pool; retrying later");
            let backoff = Backoff {
                until: Instant::now() + delay,
                delay,
                error: error.clone(),
            };
            self.backoff.insert(pool.id, backoff);
            return Step::State(not_ready(pool.id, error));
        }
        if self.mounting.contains(&pool.id) {
            return Step::State(not_ready(pool.id, POOL_MOUNT_IN_PROGRESS.into()));
        }
        if let Some(backoff) = self.backoff.get(&pool.id)
            && Instant::now() < backoff.until
        {
            return Step::State(not_ready(pool.id, backoff.error.clone()));
        }
        // 마운트되지 않은 지점만 건드린다(멈춘 마운트 지점은 stat도 멈춘다).
        if let Err(e) = std::fs::create_dir_all(&dir) {
            return Step::State(not_ready(
                pool.id,
                format!("cannot create {}: {e}", dir.display()),
            ));
        }
        self.mounting.insert(pool.id);
        let (ops, finished, done) = (self.ops.clone(), self.finished.clone(), self.done.clone());
        let (id, name, timeout) = (pool.id, pool.name.clone(), self.mount_timeout);
        let any_version = !matches!(&pool.spec.backend,
            PoolBackend::Nfs { options: Some(o), .. } if sets_nfs_version(o));
        tokio::spawn(async move {
            let mount = async {
                match kind {
                    "nfs" => mount_nfs(ops.as_ref(), &args, any_version).await,
                    _ => ops.mount(&args).await,
                }
            };
            let result = tokio::time::timeout(timeout, mount)
                .await
                .unwrap_or_else(|_| Err(format!("mount timed out after {}s", timeout.as_secs())))
                .map_err(|e| match kind {
                    "cephfs" => cephfs_mount_error(e),
                    _ => e,
                });
            if result.is_ok() {
                tracing::info!(pool = %name, dir = %dir.display(), "mounted {kind} pool");
            }
            finished.lock().unwrap().push(Finished::Mount(id, result));
            done.notify_one();
        });
        Step::State(not_ready(pool.id, POOL_MOUNT_IN_PROGRESS.into()))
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
                    iscsi: None,
                    nvme: None,
                    shared_vg: None,
                    fc: Vec::new(),
                    import_files: Vec::new(),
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
                    iscsi: None,
                    nvme: None,
                    shared_vg: None,
                    fc: Vec::new(),
                    import_files: Vec::new(),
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
    /// 잠금 종류가 `sanlock`·`dlm`인 공유 VG면 준비됐고, 용량은 VG의 크기와 남은 공간이다. iSCSI면 이니시에이터 이름과
    /// 세션 수를 상태에 적고(로그인이 실패해도 — 타깃 ACL을 맞출 때 쓴다), 세션이 둘 이상인데 VG가 다중 경로 장치 위에
    /// 있지 않으면 준비되지 않았다(같은 LUN을 두 장치로 보면 LVM이 섞어 쓸 수 있다 — 계획 91 §4.2 5번). NVMe도 같고 다중 경로는
    /// 커널의 것이다(계획 181). VG UUID를 읽었으면 그
    /// 정체·잠금 종류와 이 노드의 host_id(읽지 못하면 없음)를 `shared_vg`에 적는다(계획 91-4 — 같은 저장소 판정). 접속이 없는 풀은 지금의
    /// FC 경로를 적는다. `fc`는 앞에 본 것이다.
    fn lvm_shared_check(
        &mut self,
        id: Uuid,
        vg: String,
        link: Option<SanLink>,
        uuid: Option<String>,
        in_use: Option<String>,
        fc: Vec<FcPath>,
    ) -> JoinHandle<PoolState> {
        if let Some(task) = self.lvm_shared_checks.remove(&id) {
            return task;
        }
        let (ops, timeout) = (self.ops.clone(), self.check_timeout);
        let repairs = self.san_repairs.clone();
        let imports = self.vg_imports.clone();
        // 옛 노드는 FC 경로 칸을 버린다: 모든 노드가 알 때까지 바꾸지 않는다.
        let read_fc = link.is_none() && crate::hardware::ready(&self.cluster, self.node, FC_SAN);
        tokio::spawn(async move {
            // 포털이 둘 이상인 iSCSI는 같은 LUN이 세션마다 보인다: 로그인하기 전에 multipathd를 켠다. 켜지 못해도 경로 하나로는 쓸 수
            // 있으므로 까닭만 들고 간다.
            let multipathd = match &link {
                Some(link @ SanLink::Iscsi(_)) if link.portals() > 1 => {
                    ops.ensure_multipath().await.err()
                }
                Some(_) => None,
                // 이미 보이는 LUN(FC)
                None => ops.bundle_fc(&vg).await.err(),
            };
            let prepare = async {
                if let Some(link) = &link {
                    let live = link.state(ops.as_ref()).await.live();
                    if live > 0 && live < link.portals() {
                        // 경로가 하나라도 있으면 빠진 포털의 로그인(닿지 않으면 iscsiadm이 2분까지 붙든다)을 기다리지 않는다.
                        // 기다리면 확인이 틱 마감을 넘겨 쓸 수 있는 풀이 준비 안 됨과 준비됨을 오갔다.
                        repair_san(&ops, &repairs, id, link);
                    } else {
                        link.connect(ops.as_ref()).await?;
                    }
                }
                let start = match ops.lvm_lockstart(&vg).await {
                    // 다른 노드가 만든 볼륨 그룹의 LUN은 이 노드의 LVM 장치 파일에 없다: 같은 것임을 확인하고 등록한다.
                    Err(e) if vg_missing(&vg, &e) => {
                        match ops.import_vg(&vg, uuid.as_deref()).await {
                            Ok(true) => ops.lvm_lockstart(&vg).await?,
                            Ok(false) => return Err(e),
                            Err(why) => return Err(format!("{e} ({why})")),
                        }
                    }
                    start => start?,
                };
                match start {
                    LockStart::Started => Ok(()),
                    LockStart::LeasesLost => Err(recover_lost_leases(ops.as_ref(), &vg).await),
                }
            };
            let prepared = prepare.await;
            let state = match &link {
                Some(link) => Some(link.state(ops.as_ref()).await),
                None => None,
            };
            let fc = if read_fc {
                ops.fc_paths(&vg, fc).await
            } else {
                fc
            };
            let with_san = |s: PoolState| {
                let (iscsi, nvme) = match state.clone() {
                    Some(SanState::Iscsi(i)) => (Some(i), None),
                    Some(SanState::Nvme(n)) => (None, Some(n)),
                    None => (None, None),
                };
                PoolState {
                    iscsi,
                    nvme,
                    fc: fc.clone(),
                    ..s
                }
            };
            if let Err(e) = prepared {
                let e = match &state {
                    Some(s) => devices_file_hint(&vg, s, e),
                    None => e,
                };
                let e = match &multipathd {
                    Some(why) => format!("{e} ({why})"),
                    None => e,
                };
                // 잠금 준비가 안 된 노드에서는 무엇보다 그것이 먼저다.
                let e = match ops.san_state().await {
                    Ok(s) if !s.locking => format!(
                        "{e}; this node is not prepared for shared volume groups — run `orbivisorctl san prepare`"
                    ),
                    _ => e,
                };
                return with_san(not_ready(id, e));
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
            let (info, shared_vg) = match tokio::time::timeout(timeout, check).await {
                Ok(Ok((info, shared_vg)))
                    if matches!(info.lock_type.as_str(), "sanlock" | "dlm") =>
                {
                    (info, shared_vg)
                }
                Ok(Ok(_)) => {
                    return with_san(not_ready(
                        id,
                        format!("volume group {vg} is not a shared (lvmlockd) VG"),
                    ));
                }
                Ok(Err(e)) => return with_san(not_ready(id, e)),
                Err(_) => return with_san(not_ready(id, VGS_TIMED_OUT.into())),
            };
            // 이름만 같은 남의 볼륨 그룹이면 노드마다 다른 디스크를 쓰게 된다.
            if let (Some(seen), Some(theirs)) = (&shared_vg, &in_use)
                && seen.uuid != *theirs
            {
                let error = format!(
                    "the volume group {vg} on this node (UUID {}) is not the one other nodes use (UUID {theirs})",
                    seen.uuid
                );
                return with_san(not_ready(id, error));
            }
            if let Some(SanLink::Nvme(target)) = &link
                && target.portals.len() > 1
                && !ops.nvme_multipath()
            {
                return with_san(not_ready(id, NVME_NO_MULTIPATH.into()));
            }
            if let (Some(SanLink::Iscsi(login)), Some(SanState::Iscsi(s))) = (&link, &state)
                && s.sessions > 1
            {
                let error = match tokio::time::timeout(timeout, ops.vg_multipath(&vg)).await {
                    Ok(Ok(true)) => None,
                    Ok(Ok(false)) => Some(format!(
                        "multiple iscsi sessions to {} but volume group {vg} is not on a multipath device; {}",
                        login.target,
                        multipathd.as_deref().unwrap_or("configure multipathd")
                    )),
                    Ok(Err(e)) => Some(e),
                    Err(_) => Some(PVS_TIMED_OUT.into()),
                };
                if let Some(e) = error {
                    return with_san(not_ready(id, e));
                }
            }
            catch_up_luns(&ops, &imports, id, &info);
            // 온전하지 않아도 도는 VM이 있으므로 막지 않고 알린다(경보 `pool_path_down`도 이것을 본다).
            let mut notes = Vec::new();
            if info.missing_pvs > 0 {
                notes.push(format!(
                    "{} LUN(s) of volume group {vg} are not visible on this node; volumes on them do not start here",
                    info.missing_pvs
                ));
            }
            if info.old_size {
                notes.push(format!(
                    "this node still sees the old size of an enlarged LUN of volume group {vg}; volumes in the new space do not start here"
                ));
            }
            // 묶이지 않은 FC LUN도 경로 하나로는 쓸 수 있다.
            if let Some(why) = multipathd.filter(|_| link.is_none()) {
                notes.push(format!(
                    "if the FC path in use fails, volume group {vg} stops with it: {why}"
                ));
            }
            with_san(PoolState {
                pool_id: id,
                ready: true,
                error: (!notes.is_empty()).then(|| notes.join("; ")),
                total_bytes: info.size_bytes,
                available_bytes: info.free_bytes,
                shared_vg,
                ..Default::default()
            })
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
                            tracing::info!(dir = %dir.display(), "unmounted a pool");
                            self.umount_errors.remove(&dir);
                        }
                        Err(e) => {
                            if self.umount_errors.get(&dir) != Some(&e) {
                                tracing::warn!(dir = %dir.display(), error = %e, "cannot unmount a pool");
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
        checks: Vec<(&'a StoragePool, PathBuf, &'static str, Vec<PoolImportFile>)>,
    ) -> Vec<(&'a StoragePool, Option<PoolState>)> {
        let deadline = Instant::now() + self.check_timeout;
        let mut out = Vec::new();
        let mut running = Vec::new();
        for (pool, dir, not_responding, known) in checks {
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
            let task = tokio::task::spawn_blocking(move || {
                let space = ops.check(&checked, &probe)?;
                // 확인이 된 풀만 가져오기 폴더를 읽는다(같은 시간 제한 안 — 멈춘 NFS는 위에서 걸린다)
                let files = orbivisor_driver::import_dir::scan(&checked, &known);
                Ok::<_, std::io::Error>((space, files))
            });
            running.push((pool, dir, not_responding, task));
        }
        for (pool, dir, not_responding, mut task) in running {
            let state = match tokio::time::timeout_at(deadline, &mut task).await {
                Ok(Ok(Ok((space, import_files)))) => PoolState {
                    pool_id: pool.id,
                    ready: true,
                    error: None,
                    total_bytes: space.capacity.total_bytes,
                    available_bytes: space.capacity.available_bytes,
                    device: space.device,
                    data_bytes: None,
                    ceph_fsid: None,
                    iscsi: None,
                    nvme: None,
                    shared_vg: None,
                    fc: Vec::new(),
                    import_files,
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

    /// 이 노드가 쓸 수 없게 된 NFS·CephFS 풀(지워졌거나 `nodes`에서 빠짐)의 언마운트를 시작한다. 끝나면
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
            .filter(|p| {
                matches!(
                    p.spec.backend,
                    PoolBackend::Nfs { .. } | PoolBackend::Cephfs { .. }
                )
            })
            .map(|p| self.mount_root.join(p.id.to_string()))
            .collect();
        let pool_dir = |path: &Path| {
            path.parent() == Some(self.mount_root.as_path())
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| Uuid::try_parse(n).is_ok())
        };
        // 공유 폴더(계획 194 2부)는 풀을 쓸 수 있어도 쓰는 VM이 없으면 뗀다. 마운트는 드라이버가 VM을 켤 때 한다.
        let shares = self.mount_root.join(virtiofs::SHARES_DIR);
        let share_dir = |path: &Path| path.parent() == Some(shares.as_path());
        let unused: Vec<PathBuf> = mounted
            .iter()
            .filter(|p| pool_dir(p) || share_dir(p))
            .filter(|p| !keep.contains(*p) && !self.unmounting.contains(*p))
            .cloned()
            .collect();
        if !unused.is_empty() {
            let busy = self.busy_pool_dirs(pools)?;
            for dir in unused {
                if busy.contains(&dir) {
                    tracing::debug!(dir = %dir.display(), "a running VM uses this pool; not unmounting yet");
                    continue;
                }
                self.unmounting.insert(dir.clone());
                let (ops, finished, done) =
                    (self.ops.clone(), self.finished.clone(), self.done.clone());
                let timeout = self.mount_timeout;
                let share = share_dir(&dir);
                tokio::spawn(async move {
                    let _held = match share {
                        true => Some(virtiofs::hold_mounts().await),
                        false => None,
                    };
                    let result = tokio::time::timeout(timeout, ops.umount(&dir))
                        .await
                        .unwrap_or_else(|_| Err("umount timed out".into()));
                    if result.is_ok() {
                        // 마운트 위에서 만든 가져오기 폴더(계획 97)가 언마운트와 겨뤄 마운트 지점에 남았으면 비었을 때 지운다
                        let _ = std::fs::remove_dir(orbivisor_driver::import_dir::dir_of(&dir));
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
                let _ = std::fs::remove_dir(orbivisor_driver::import_dir::dir_of(&path));
                let _ = std::fs::remove_dir(&path);
            }
        }
        Ok(())
    }

    /// 이 노드에서 돌거나 이 노드가 받는 중인 VM의 디스크와 공유 폴더가 있는 마운트 지점
    fn busy_pool_dirs(&self, pools: &[StoragePool]) -> anyhow::Result<BTreeSet<PathBuf>> {
        let (_, vms) = self.cluster.list::<VmSpec>()?;
        let (_, volumes) = self.cluster.list::<VolumeSpec>()?;
        let (_, shares) = self.cluster.list::<ShareSpec>()?;
        let mut dirs = BTreeSet::new();
        let incoming =
            |vm: &Vm| (vm.status.migration.as_ref()).is_some_and(|m| m.node == self.node);
        let running = vms.iter().filter(|vm| {
            vm.status.node == Some(self.node)
                && matches!(
                    vm.status.phase,
                    VmPhase::Starting | VmPhase::Running | VmPhase::Stopping
                )
                || incoming(vm)
        });
        for used in running.clone().flat_map(orbivisor_types::share::in_use) {
            let Some(share) = shares.iter().find(|s| s.name == used.share) else {
                continue;
            };
            let id = share.id.to_string();
            dirs.insert(self.mount_root.join(virtiofs::SHARES_DIR).join(id));
            if let Some(pool) = pools.iter().find(|p| p.name == share.spec.pool) {
                dirs.insert(self.mount_root.join(pool.id.to_string()));
            }
        }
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

    /// 바뀌었으면(용량은 1 GiB 넘게, [`keep_capacity`]) `NodeStatus.pools`·`san`에 쓴다. 다른 쪽이 그 사이
    /// status를 썼으면 다시 읽고 쓴다.
    async fn write(
        &self,
        pools: BTreeMap<String, PoolState>,
        san: Option<SanNodeState>,
    ) -> anyhow::Result<()> {
        loop {
            let Some(node) = self.cluster.get::<NodeSpec>(self.node)? else {
                return Ok(());
            };
            let pools = keep_capacity(&node.status.pools, pools.clone());
            if node.status.pools == pools && node.status.san == san {
                return Ok(());
            }
            let status = NodeStatus {
                pools,
                san: san.clone(),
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
    use orbivisor_types::vm::{MigrationStatus, RunningHardware, VmStatus};

    use super::*;
    use crate::bootstrap::tests::single_node;

    #[test]
    fn builds_mount_arguments() {
        let dir = Path::new("/var/lib/orbivisor/pools/p1");
        // 사용자 옵션이 있든 없든 nosuid,nodev,noexec,retry=0을 먼저 붙인다(사용자 옵션이 이긴다). 버전이 없으면 4.1이다.
        assert_eq!(
            mount_args("nas.lan", "/srv/vm", None, dir),
            [
                "-t",
                "nfs",
                "-o",
                "nosuid,nodev,noexec,retry=0,vers=4.1",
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
        for (options, want) in [
            ("hard,timeo=100", "vers=4.1,hard,timeo=100"),
            ("nfsvers=3", "nfsvers=3"),
            ("hard,v4.2", "hard,v4.2"),
            ("vers=4,minorversion=2", "vers=4,minorversion=2"),
        ] {
            let args = mount_args("nas", "/srv/vm", Some(options), dir);
            let want = format!("nosuid,nodev,noexec,retry=0,{want}");
            assert_eq!(args[3], want.as_str());
        }
    }

    /// 버전을 정하지 않은 풀은 4.1로 마운트하고, 4.1을 모르는 서버(NFSv3만)면 서버가 정하게 한다.
    #[tokio::test]
    async fn an_nfs_pool_avoids_version_4_2_unless_it_is_chosen() {
        let fake = FakeMount::default();
        let args = mount_args("nas", "/srv/vm", None, Path::new("/p"));
        mount_nfs(&fake, &args, true).await.unwrap();
        let opts = "mount -t nfs -o nosuid,nodev,noexec,retry=0";
        assert_eq!(fake.calls(), [format!("{opts},vers=4.1 nas:/srv/vm /p")]);

        let refused = "mount.nfs: Protocol not supported for nas:/srv/vm on /p";
        *fake.mount_error.lock().unwrap() = Some(refused.into());
        assert_eq!(mount_nfs(&fake, &args, true).await.unwrap_err(), refused);
        assert_eq!(
            fake.calls(),
            [
                format!("{opts},vers=4.1 nas:/srv/vm /p"),
                format!("{opts} nas:/srv/vm /p")
            ]
        );
        // 다른 오류나 풀이 정한 버전은 다시 시도하지 않는다.
        *fake.mount_error.lock().unwrap() = Some("mount.nfs: access denied".into());
        mount_nfs(&fake, &args, true).await.unwrap_err();
        assert_eq!(fake.calls().len(), 1);
        *fake.mount_error.lock().unwrap() = Some(refused.into());
        for version in ["vers=4.2", "vers=4.1", "vers=4.1,hard"] {
            let chosen = mount_args("nas", "/srv/vm", Some(version), Path::new("/p"));
            mount_nfs(&fake, &chosen, false).await.unwrap_err();
            assert_eq!(fake.calls().len(), 1, "{version}");
        }
    }

    const CEPH_FSID: &str = "7520fa29-b99f-4352-9ff2-954c06eb4e20";

    /// 마운트를 메모리에만 기록하는 가짜
    #[derive(Default)]
    struct FakeMount {
        mounted: Mutex<BTreeSet<PathBuf>>,
        /// `mounted` 가운데 CephFS와 그 사용자
        ceph_mounts: Mutex<BTreeMap<PathBuf, String>>,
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
        /// 받은 iSCSI 로그인 재료
        logins: Mutex<Vec<IscsiLogin>>,
        /// 타깃의 세션 수
        iscsi_sessions: AtomicU64,
        /// 참이면 VG가 다중 경로 장치 위에 있다.
        multipath: AtomicBool,
        /// 볼륨 그룹으로 가는 FC 경로
        fc_paths: Mutex<Vec<FcPath>>,
        /// 잡고 있는 동안 FC 경로와 잠금 준비를 읽지 못한다.
        fc_hold: Arc<tokio::sync::Mutex<()>>,
        /// 받은 앞의 FC 경로
        fc_before: Mutex<Vec<FcPath>>,
        /// 받아들인 표시를 지운다(다른 LUN이 쓰는 경로).
        fc_refuses: AtomicBool,
        /// multipathd를 켤 수 없는 까닭
        multipathd_error: Mutex<Option<String>>,
        /// 공유 볼륨 그룹의 잠금 준비
        san: Mutex<SanNodeState>,
        /// LUN은 보이지만 LVM 장치 파일에 없는 VG
        importable: Mutex<BTreeMap<String, VgInfo>>,
        /// 참이면 잠금 시작이 풀릴 때까지 멈춘다.
        hang_lockstart: AtomicBool,
        /// 참이면 iSCSI 로그인이 풀릴 때까지 멈춘다(닿지 않는 포털 — iscsiadm이 2분까지 붙든다).
        hang_iscsi_login: AtomicBool,
        /// 참이면 잠금 공간이 sanlock 임대 저장소를 잃었다(버리면 풀린다).
        leases_lost: AtomicBool,
        /// 이 노드에서 켜진 LV 수
        active_lvs: AtomicU64,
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
            let ceph = self.ceph_mounts.lock().unwrap();
            let line = |p: &PathBuf| {
                let what = match ceph.get(p) {
                    Some(user) => format!("ceph {user}@{CEPH_FSID}.files=/ rw,secret=<hidden>"),
                    None => "nfs4 nas:/srv rw".into(),
                };
                format!("40 22 0:45 / {} rw - {what}\n", p.display())
            };
            Ok(self.mounted.lock().unwrap().iter().map(line).collect())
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
            let dir = PathBuf::from(args.last().unwrap().as_ref());
            if args[1] == "ceph" {
                let user = args[4].split('@').next().unwrap().to_string();
                self.ceph_mounts.lock().unwrap().insert(dir.clone(), user);
            }
            self.mounted.lock().unwrap().insert(dir);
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

        async fn iscsi_login(&self, login: &IscsiLogin) -> Result<(), String> {
            self.calls.lock().unwrap().push(format!(
                "iscsiadm login {} -p {}",
                login.target, login.portal
            ));
            self.logins.lock().unwrap().push(login.clone());
            while self.hang_iscsi_login.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            match self.iscsi_error.lock().unwrap().clone() {
                Some(e) => Err(e),
                None => Ok(()),
            }
        }

        async fn iscsi_state(&self, _target: &str) -> IscsiState {
            IscsiState {
                initiator: Some(INITIATOR.into()),
                sessions: self.iscsi_sessions.load(Ordering::SeqCst) as u32,
            }
        }

        async fn nvme_connect(&self, target: &NvmeTarget) -> Result<(), String> {
            self.calls.lock().unwrap().push(format!(
                "nvme connect {} {}",
                target.nqn,
                target.portals.join("+")
            ));
            match self.iscsi_error.lock().unwrap().clone() {
                Some(e) => Err(e),
                None => Ok(()),
            }
        }

        /// 앞에서부터 `iscsi_sessions`개 포털이 살아 있다.
        async fn nvme_state(&self, target: &NvmeTarget) -> NvmeState {
            nvme_paths(target, self.iscsi_sessions.load(Ordering::SeqCst) as usize)
        }

        fn nvme_multipath(&self) -> bool {
            self.multipath.load(Ordering::SeqCst)
        }

        async fn ensure_multipath(&self) -> Result<(), String> {
            self.calls.lock().unwrap().push("multipathd".into());
            match self.multipathd_error.lock().unwrap().clone() {
                Some(e) => Err(e),
                None => Ok(()),
            }
        }

        /// `importable`에 있는 VG를 등록하면 보인다.
        async fn import_vg(&self, vg: &str, uuid: Option<&str>) -> Result<bool, String> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("import {vg} {}", uuid.unwrap_or("-")));
            let Some(info) = self.importable.lock().unwrap().remove(vg) else {
                return Ok(false);
            };
            self.vgs.lock().unwrap().insert(vg.into(), info);
            Ok(true)
        }

        async fn reread_luns(&self, uuid: &str) -> Result<(), String> {
            self.calls.lock().unwrap().push(format!("reread {uuid}"));
            for info in self.vgs.lock().unwrap().values_mut() {
                info.old_size &= info.uuid != uuid;
            }
            Ok(())
        }

        async fn san_state(&self) -> Result<SanNodeState, String> {
            let _held = self.fc_hold.lock().await;
            Ok(SanNodeState {
                fc: Vec::new(),
                ..self.san.lock().unwrap().clone()
            })
        }

        async fn fc_paths(&self, _vg: &str, before: Vec<FcPath>) -> Vec<FcPath> {
            let _held = self.fc_hold.lock().await;
            let mut now = self.fc_paths.lock().unwrap().clone();
            for p in now.iter_mut().filter(|p| p.state != SanPathState::Live) {
                let mut before = before.iter();
                p.accepted |= !self.fc_refuses.load(Ordering::SeqCst)
                    && before.any(|b| b.accepted && b.target == p.target);
            }
            *self.fc_before.lock().unwrap() = before;
            now
        }

        async fn bundle_fc(&self, _vg: &str) -> Result<(), String> {
            let error = self.multipathd_error.lock().unwrap().clone();
            error.map_or(Ok(()), Err)
        }

        async fn fc_ports(&self) -> Result<Vec<FcPort>, String> {
            Ok(self.san.lock().unwrap().fc.clone())
        }

        async fn vg_multipath(&self, vg: &str) -> Result<bool, String> {
            self.calls.lock().unwrap().push(format!("pvs {vg}"));
            Ok(self.multipath.load(Ordering::SeqCst))
        }

        async fn lvm_lockstart(&self, vg: &str) -> Result<LockStart, String> {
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
            Ok(if self.leases_lost.load(Ordering::SeqCst) {
                LockStart::LeasesLost
            } else {
                LockStart::Started
            })
        }

        async fn lvm_active_lvs(&self, vg: &str) -> Result<usize, String> {
            self.calls.lock().unwrap().push(format!("lvs active {vg}"));
            Ok(self.active_lvs.load(Ordering::SeqCst) as usize)
        }

        async fn lvm_drop_lockspace(&self, vg: &str) -> Result<(), String> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("lvmlockctl --drop {vg}"));
            self.leases_lost.store(false, Ordering::SeqCst);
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
                folder: None,
                sdn: None,
                host_resources: None,
                address: "h:8006".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        me.id = node;
        cluster.create(&me).await.unwrap();
        let root = dir.path().canonicalize().unwrap().join("pools");
        let local = dir.path().join("local");
        std::fs::create_dir(&local).unwrap();
        let fake = Arc::new(FakeMount::default());
        fake.san.lock().unwrap().locking = true;
        let mut pools = Pools::new(cluster.clone(), root.clone(), fake.clone());
        pools.mount_supported = true;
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
                    wipe_on_delete: Default::default(),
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

    fn cephfs(conf: &str) -> PoolBackend {
        PoolBackend::Cephfs {
            fs: "files".into(),
            path: None,
            user: Some("orbivisor-fs".into()),
            conf: Some(conf.into()),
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

    /// 계획 97: 파일 풀 확인이 가져오기 폴더를 만들고 그 파일을 상태에 싣는다(넣고 빼면 다음 확인에 바뀐다).
    #[tokio::test]
    async fn dir_pools_list_their_import_folder() {
        let mut s = setup().await;
        s.pool(
            "local",
            PoolBackend::Dir {
                path: s.local.clone(),
            },
            vec![],
        )
        .await;
        s.pools.tick().await.unwrap();
        assert!(s.states()["local"].import_files.is_empty());
        let dir = s.local.join("import");
        assert!(dir.is_dir());
        std::fs::write(dir.join("cloud.qcow2"), b"QFI\xfb....").unwrap();
        s.pools.tick().await.unwrap();
        let files = s.states()["local"].import_files.clone();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "cloud.qcow2");
        assert_eq!(
            files[0].format,
            orbivisor_types::node::ImportFileFormat::Qcow2
        );
        std::fs::remove_file(dir.join("cloud.qcow2")).unwrap();
        s.pools.tick().await.unwrap();
        assert!(s.states()["local"].import_files.is_empty());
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
                portals: vec![],
                target: target.into(),
                chap: None,
            }),
            nvme: None,
        }
    }

    const INITIATOR: &str = "iqn.1994-05.com.redhat:n1";

    /// iSCSI 풀의 상태에 붙는 이 노드 쪽(가짜: 이니시에이터 이름 고정)
    fn with_iscsi(state: PoolState, sessions: u32) -> PoolState {
        PoolState {
            iscsi: Some(IscsiState {
                initiator: Some(INITIATOR.into()),
                sessions,
            }),
            ..state
        }
    }

    fn vg(name: &str, lock_type: &str, size_bytes: u64, free_bytes: u64) -> VgInfo {
        VgInfo {
            name: name.into(),
            lock_type: lock_type.into(),
            size_bytes,
            free_bytes,
            uuid: String::new(),
            missing_pvs: 0,
            old_size: false,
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
        assert_eq!(states["san"], with_iscsi(ready(&san), 0));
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
                // 보이지 않는 VG는 이 노드의 LVM에 등록하면 되는지 본다(계획 181).
                "import gone -".into(),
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
        // 로그인이 실패해도 이니시에이터 이름은 보인다(타깃 ACL을 맞출 때 쓴다).
        assert_eq!(
            s.states()["san"],
            with_iscsi(not_ready(san.id, error.into()), 0)
        );
        s.cluster.shutdown().await.unwrap();
    }

    /// 로그인한 뒤에도 VG가 보이지 않으면 LVM 장치 파일에 더하라고 알린다(iSCSI 없는 풀은 그대로).
    #[tokio::test]
    async fn a_missing_vg_after_the_iscsi_login_points_at_the_devices_file() {
        let mut s = setup().await;
        let san = s
            .pool("san", lvm_shared("san", Some(("10.0.0.9", IQN))), vec![])
            .await;
        let fc = s.pool("fc", lvm_shared("fc", None), vec![]).await;
        s.pools.tick().await.unwrap();
        let states = s.states();
        assert_eq!(
            states["san"],
            with_iscsi(
                not_ready(
                    san.id,
                    "Volume group \"san\" not found; if this node uses an LVM devices file \
                     (/etc/lvm/devices/system.devices), add the LUN with `vgimportdevices san`"
                        .into()
                ),
                0
            )
        );
        assert_eq!(
            states["fc"],
            not_ready(fc.id, "Volume group \"fc\" not found".into())
        );
        s.cluster.shutdown().await.unwrap();
    }

    /// 세션이 둘 이상인데 VG가 보이지 않으면(다중 경로 없이 LVM이 같은 PV를 두 번 봄) 장치 파일보다 multipathd를 먼저 알린다.
    #[tokio::test]
    async fn a_missing_vg_with_many_sessions_points_at_multipathd() {
        let mut s = setup().await;
        let san = s
            .pool("san", lvm_shared("san", Some(("10.0.0.9", IQN))), vec![])
            .await;
        s.fake.iscsi_sessions.store(2, Ordering::SeqCst);
        s.pools.tick().await.unwrap();
        assert_eq!(
            s.states()["san"],
            with_iscsi(
                not_ready(
                    san.id,
                    "Volume group \"san\" not found; with 2 iscsi sessions LVM sees the LUN once per session and \
                     ignores it — configure multipathd, then add the multipath device with `vgimportdevices san`"
                        .into()
                ),
                2
            )
        );
        s.cluster.shutdown().await.unwrap();
    }

    /// 경로가 하나라도 있으면 빠진 포털의 로그인(닿지 않으면 iscsiadm이 2분까지 붙든다)을 기다리지 않는다 — 풀은 준비된 채
    /// 세션 수로 빠진 경로를 보이고, 그 로그인은 풀마다 하나만 뒤에서 돈다(다음 확인이 또 시작하지 않는다).
    #[tokio::test]
    async fn a_missing_portal_does_not_hold_a_degraded_pool_back() {
        let mut s = setup().await;
        s.fake
            .vgs
            .lock()
            .unwrap()
            .insert("san".into(), vg("san", "sanlock", 100 * GIB, 40 * GIB));
        s.fake.multipath.store(true, Ordering::SeqCst);
        let mut backend = lvm_shared("san", Some(("10.0.0.9", IQN)));
        let PoolBackend::LvmShared { iscsi: Some(t), .. } = &mut backend else {
            unreachable!()
        };
        t.portals = vec!["10.0.1.9".into()];
        s.pool("san", backend, vec![]).await;
        s.fake.iscsi_sessions.store(1, Ordering::SeqCst);
        s.fake.hang_iscsi_login.store(true, Ordering::SeqCst);
        for _ in 0..2 {
            let started = Instant::now();
            s.pools.tick().await.unwrap();
            assert!(started.elapsed() < Duration::from_secs(5));
            let state = &s.states()["san"];
            assert!(state.ready, "{state:?}");
            assert_eq!(state.iscsi.as_ref().map(|i| i.sessions), Some(1));
        }
        assert_eq!(s.fake.logins.lock().unwrap().len(), 1);
        s.fake.hang_iscsi_login.store(false, Ordering::SeqCst);
        s.cluster.shutdown().await.unwrap();
    }

    /// 계획 181: 포털이 둘 이상이면 로그인하기 전에 multipathd를 켠다. 켜지 못한 까닭은 풀 상태에 보인다.
    #[tokio::test]
    async fn iscsi_pools_with_many_portals_turn_multipathd_on() {
        let mut s = setup().await;
        s.fake
            .vgs
            .lock()
            .unwrap()
            .insert("san".into(), vg("san", "sanlock", 100 * GIB, 40 * GIB));
        let mut backend = lvm_shared("san", Some(("10.0.0.9", IQN)));
        let PoolBackend::LvmShared { iscsi: Some(t), .. } = &mut backend else {
            unreachable!()
        };
        t.portals = vec!["10.0.1.9".into()];
        s.pool("san", backend, vec![]).await;
        s.fake.iscsi_sessions.store(2, Ordering::SeqCst);
        *s.fake.multipathd_error.lock().unwrap() = Some("multipathd is not installed".into());
        s.pools.tick().await.unwrap();
        assert_eq!(
            s.fake.calls()[..2],
            [
                "multipathd".to_string(),
                format!("iscsiadm login {IQN} -p 10.0.0.9")
            ]
        );
        let error = s.states()["san"].error.clone().unwrap();
        assert!(error.ends_with("multipathd is not installed"), "{error}");
        *s.fake.multipathd_error.lock().unwrap() = None;
        s.fake.multipath.store(true, Ordering::SeqCst);
        s.pools.tick().await.unwrap();
        assert!(s.states()["san"].ready);
        s.cluster.shutdown().await.unwrap();
    }

    /// 계획 181: 다른 노드가 만든 볼륨 그룹은 그 노드가 알린 UUID를 확인하고 이 노드에 저절로 등록한다.
    #[tokio::test]
    async fn a_vg_made_on_another_node_is_imported() {
        let mut s = setup().await;
        let san = s.pool("san", lvm_shared("san", None), vec![]).await;
        s.pools.tick().await.unwrap();
        assert!(!s.states()["san"].ready);
        let me = s.cluster.get::<NodeSpec>(s.node).unwrap().unwrap();
        let other = Resource::new("n2", me.spec);
        s.cluster.create(&other).await.unwrap();
        let state = PoolState {
            shared_vg: Some(SharedVgState {
                uuid: "u1".into(),
                lock_type: "sanlock".into(),
                host_id: Some(2),
            }),
            ..not_ready(san.id, "x".into())
        };
        let status = NodeStatus {
            online: true,
            pools: [("san".to_string(), state)].into(),
            ..Default::default()
        };
        s.cluster
            .update_status::<NodeSpec>(other.id, &status)
            .await
            .unwrap();
        s.fake
            .importable
            .lock()
            .unwrap()
            .insert("san".into(), vg("san", "sanlock", 100 * GIB, 40 * GIB));
        s.fake.calls();
        s.pools.tick().await.unwrap();
        assert!(s.states()["san"].ready, "{:?}", s.states()["san"]);
        assert_eq!(
            s.fake.calls(),
            [
                "vgchange --lockstart san",
                "import san u1",
                "vgchange --lockstart san",
                "vgs san"
            ]
        );
        s.cluster.shutdown().await.unwrap();
    }

    /// 계획 181: 다른 노드가 쓰는 볼륨 그룹과 이름만 같은 것을 본 노드는 준비되지 않는다. 먼저 준비된 노드는 그대로다.
    #[tokio::test]
    async fn a_different_vg_of_the_same_name_is_not_ready() {
        let mut s = setup().await;
        let san = s.pool("san", lvm_shared("san", None), vec![]).await;
        let mine = VgInfo {
            uuid: "mine".into(),
            ..vg("san", "sanlock", 100 * GIB, 40 * GIB)
        };
        s.fake.vgs.lock().unwrap().insert("san".into(), mine);
        let me = s.cluster.get::<NodeSpec>(s.node).unwrap().unwrap();
        // 이 노드보다 뒤에 만들어 id가 크다.
        let other = Resource::new("n2", me.spec);
        assert!(other.id > s.node);
        s.cluster.create(&other).await.unwrap();
        let theirs = |ready: bool| NodeStatus {
            online: true,
            pools: [(
                "san".to_string(),
                PoolState {
                    ready,
                    shared_vg: Some(SharedVgState {
                        uuid: "theirs".into(),
                        lock_type: "sanlock".into(),
                        host_id: Some(2),
                    }),
                    ..not_ready(san.id, "x".into())
                },
            )]
            .into(),
            ..Default::default()
        };
        s.cluster
            .update_status::<NodeSpec>(other.id, &theirs(true))
            .await
            .unwrap();
        s.pools.tick().await.unwrap();
        let state = s.states()["san"].clone();
        let error = state.error.unwrap();
        assert!(!state.ready && error.contains("is not the one"), "{error}");
        // 그 노드가 준비되지 않았으면 이 노드가 쓰고, 나중에 그 노드가 준비되어도 멈추지 않는다.
        for ready in [false, true] {
            s.cluster
                .update_status::<NodeSpec>(other.id, &theirs(ready))
                .await
                .unwrap();
            s.pools.tick().await.unwrap();
            assert!(s.states()["san"].ready, "{:?}", s.states()["san"]);
        }
        s.cluster.shutdown().await.unwrap();
    }

    /// 계획 181: 잠금 준비는 노드 상태에 적히고, 준비되지 않은 노드의 공유 LVM 풀은 할 일을 알린다.
    #[tokio::test]
    async fn an_unprepared_node_says_so() {
        let mut s = setup().await;
        *s.fake.san.lock().unwrap() = SanNodeState::default();
        s.pool("san", lvm_shared("san", None), vec![]).await;
        s.pools.tick().await.unwrap();
        let error = s.states()["san"].error.clone().unwrap();
        assert!(error.contains("orbivisorctl san prepare"), "{error}");
        let san = |s: &Setup| {
            s.cluster
                .get::<NodeSpec>(s.node)
                .unwrap()
                .unwrap()
                .status
                .san
        };
        assert_eq!(san(&s), Some(SanNodeState::default()));
        // 자주 바뀌지 않으므로 풀 확인마다 다시 읽지 않는다.
        let ready = SanNodeState {
            locking: true,
            host_id: Some(3),
            ..Default::default()
        };
        *s.fake.san.lock().unwrap() = ready.clone();
        s.pools.tick().await.unwrap();
        assert_eq!(san(&s), Some(SanNodeState::default()));
        s.pools.san = None;
        s.pools.tick().await.unwrap();
        assert_eq!(san(&s), Some(ready));
        s.cluster.shutdown().await.unwrap();
    }

    /// 계획 189: 옛 노드는 FC 포트 칸을 버리므로 모든 노드가 알 때만 쓴다.
    #[tokio::test]
    async fn fc_ports_are_written_once_every_node_knows_them() {
        let mut s = setup().await;
        let port = FcPort {
            wwpn: "50:01:43:80:00:00:00:0a".into(),
            wwnn: "20:00:00:25:b5:00:00:01".into(),
            state: FcPortState::Online,
            speed: Some("32 Gbit".into()),
            targets: Vec::new(),
            truncated: false,
            seen_online: false,
        };
        let seen = FcPort {
            seen_online: true,
            ..port.clone()
        };
        s.fake.san.lock().unwrap().fc = vec![port.clone()];
        let status = |s: &Setup| {
            let node = s.cluster.get::<NodeSpec>(s.node).unwrap().unwrap();
            node.status
        };
        let me = s.cluster.get::<NodeSpec>(s.node).unwrap().unwrap();
        let old = Resource::new("old", me.spec.clone());
        s.cluster.create(&old).await.unwrap();
        // 다시 모르는 노드가 생겨도 적은 것을 지우지 않는다.
        for (features, want) in [
            (vec![], vec![]),
            (vec![FC_SAN.to_string()], vec![seen.clone()]),
            (vec![], vec![seen]),
        ] {
            let known = NodeStatus {
                features,
                ..Default::default()
            };
            s.cluster
                .update_status::<NodeSpec>(old.id, &known)
                .await
                .unwrap();
            s.pools.san = None;
            s.pools.tick().await.unwrap();
            assert_eq!(status(&s).san.unwrap().fc, want);
        }
        // 다시 아는 노드만 남았다.
        let known = NodeStatus {
            features: vec![FC_SAN.to_string()],
            ..Default::default()
        };
        s.cluster
            .update_status::<NodeSpec>(old.id, &known)
            .await
            .unwrap();
        // 다시 시작한 뒤에 끊겨도 켜진 적 있음을 잊지 않는다. 처음부터 끊긴 포트는 아니다.
        let cut = FcPort {
            state: FcPortState::Linkdown,
            ..port.clone()
        };
        let idle = FcPort {
            wwpn: "50:01:43:80:00:00:00:0b".into(),
            ..cut.clone()
        };
        s.fake.san.lock().unwrap().fc = vec![cut, idle];
        s.pools.san = None;
        s.pools.tick().await.unwrap();
        let lost: Vec<bool> = status(&s)
            .san
            .unwrap()
            .fc
            .iter()
            .map(FcPort::is_lost)
            .collect();
        assert_eq!(lost, [true, false]);
        // 제때 답하지 않으면 앞에 본 포트만 둔다. 잠금은 준비되었다고 하지 않는다.
        let before = status(&s).san.unwrap();
        assert!(before.locking);
        let hold = s.fake.fc_hold.clone().lock_owned().await;
        s.pools.san = None;
        s.pools.tick().await.unwrap();
        let after = SanNodeState {
            fc: before.fc,
            ..Default::default()
        };
        assert_eq!(status(&s).san, Some(after));
        drop(hold);
        s.cluster.shutdown().await.unwrap();
    }

    /// 계획 189: 꺼져 있던 사이 볼륨 그룹에 더해진 LUN은 뒤에서 등록하고, 등록되지 않아도 풀은 쓴다. 되풀이하지 않는다.
    #[tokio::test]
    async fn a_lun_added_elsewhere_is_registered() {
        let mut s = setup().await;
        s.pool("san", lvm_shared("san", None), vec![]).await;
        let grown = VgInfo {
            uuid: "u1".into(),
            missing_pvs: 1,
            ..vg("san", "sanlock", 100 * GIB, 40 * GIB)
        };
        s.fake.vgs.lock().unwrap().insert("san".into(), grown);
        for _ in 0..3 {
            s.pools.tick().await.unwrap();
            let state = s.states()["san"].clone();
            let error = state.error.unwrap();
            assert!(state.ready && error.contains("1 LUN(s)"), "{error}");
        }
        let calls = s.fake.calls.lock().unwrap().clone();
        let at = |call: &str| {
            let at: Vec<_> = (0..calls.len()).filter(|i| calls[*i] == call).collect();
            assert_eq!(at.len(), 1, "{call}: {calls:?}");
            at[0]
        };
        // 데몬만 멈춰 있던 노드의 커널은 새 LUN을 아직 모른다.
        assert!(at("reread u1") < at("import san u1"));
        s.cluster.shutdown().await.unwrap();
    }

    /// 계획 189: 끊겨 있던 사이 늘린 LUN을 옛 크기로 보면 알리고 다시 읽는다.
    #[tokio::test]
    async fn a_lun_enlarged_elsewhere_is_read_again() {
        let mut s = setup().await;
        s.pool("san", lvm_shared("san", None), vec![]).await;
        let old = VgInfo {
            uuid: "u1".into(),
            old_size: true,
            ..vg("san", "sanlock", 100 * GIB, 40 * GIB)
        };
        s.fake.vgs.lock().unwrap().insert("san".into(), old);
        s.pools.tick().await.unwrap();
        let state = s.states()["san"].clone();
        let error = state.error.unwrap();
        assert!(state.ready && error.contains("old size"), "{error}");
        let calls = || s.fake.calls.lock().unwrap().clone();
        while !calls().contains(&"reread u1".into()) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!calls().iter().any(|c| c.starts_with("import")));
        s.pools.tick().await.unwrap();
        assert_eq!(s.states()["san"].error, None);
        s.cluster.shutdown().await.unwrap();
    }

    /// 계획 189: 접속 정보가 없는 공유 LVM 풀은 FC 경로를 적고(다음 확인에 앞의 것을 넘긴다), LUN의 경로를 묶지 못하면 까닭을 알린다.
    #[tokio::test]
    async fn fc_pools_show_their_paths_and_why_they_are_not_combined() {
        let mut s = setup().await;
        s.pool("fc", lvm_shared("fc", None), vec![]).await;
        s.pool("san", lvm_shared("san", Some(("10.0.0.9", IQN))), vec![])
            .await;
        let path = FcPath {
            port: "50:01:43:80:00:00:00:0a".into(),
            target: "50:06:00:00:00:00:00:01".into(),
            state: SanPathState::Live,
            accepted: false,
        };
        *s.fake.fc_paths.lock().unwrap() = vec![path.clone()];
        *s.fake.multipathd_error.lock().unwrap() = Some("multipathd is not installed".into());
        s.pools.tick().await.unwrap();
        let states = s.states();
        assert_eq!(states["fc"].fc, vec![path.clone()]);
        assert_eq!(states["san"].fc, []);
        let error = states["fc"].error.clone().unwrap();
        assert!(error.contains("multipathd is not installed"), "{error}");
        s.fake
            .vgs
            .lock()
            .unwrap()
            .insert("fc".into(), vg("fc", "sanlock", 100 * GIB, 40 * GIB));
        // 경로 하나로 쓸 수 있으면 막지 않는다.
        s.pools.tick().await.unwrap();
        let state = s.states()["fc"].clone();
        let error = state.error.unwrap();
        assert!(state.ready && error.contains("not installed"), "{error}");
        *s.fake.multipathd_error.lock().unwrap() = None;
        s.pools.tick().await.unwrap();
        let state = s.states()["fc"].clone();
        assert!(state.ready && state.error.is_none());
        assert_eq!(*s.fake.fc_before.lock().unwrap(), vec![path.clone()]);
        // 기능을 모르는 노드가 합류하는 동안에도 앞에 본 경로를 잊지 않는다.
        let me = s.cluster.get::<NodeSpec>(s.node).unwrap().unwrap();
        let old = Resource::new("old", me.spec.clone());
        s.cluster.create(&old).await.unwrap();
        s.fake.fc_paths.lock().unwrap().clear();
        s.pools.tick().await.unwrap();
        assert_eq!(s.states()["fc"].fc, vec![path]);
        s.cluster.shutdown().await.unwrap();
    }

    /// 끊긴 경로를 받아들이면 적은 뒤에 답한다. 요청에 없는 끊긴 경로와 산 경로는 그대로 둔다. 늦는 확인은 끝날 때 받아들이고, 확인하지 않는 풀은 답하지 않는다.
    #[tokio::test]
    async fn lost_fc_paths_are_accepted_when_asked() {
        let mut s = setup().await;
        let pool = s.pool("fc", lvm_shared("fc", None), vec![]).await.id;
        s.fake
            .vgs
            .lock()
            .unwrap()
            .insert("fc".into(), vg("fc", "sanlock", 100 * GIB, 40 * GIB));
        let path = |target: &str, state| FcPath {
            port: "50:01:43:80:00:00:00:0a".into(),
            target: target.into(),
            state,
            accepted: false,
        };
        let paths = [
            path("50:06:00:00:00:00:00:01", SanPathState::Live),
            path("50:06:00:00:00:00:00:02", SanPathState::Down),
            path("50:06:00:00:00:00:00:03", SanPathState::Down),
        ];
        *s.fake.fc_paths.lock().unwrap() = paths.to_vec();
        s.pools.tick().await.unwrap();
        assert_eq!(s.states()["fc"].fc, paths);
        let seen = paths[..2].iter().map(|p| SanFcPath {
            port: p.port.clone(),
            target: p.target.clone(),
        });
        let seen: Vec<_> = seen.collect();
        let ask = |s: &mut Setup, pool| {
            let (answer, done) = oneshot::channel();
            s.pools.accepts.push((pool, seen.clone(), answer));
            done
        };
        let done = ask(&mut s, pool);
        let other = ask(&mut s, Uuid::now_v7());
        let hold = s.fake.fc_hold.clone().lock_owned().await;
        s.pools.tick().await.unwrap();
        assert!(other.await.is_err());
        assert_eq!(
            (s.pools.accepting.len(), &s.states()["fc"].fc[1]),
            (1, &paths[1])
        );
        drop(hold);
        s.pools.tick().await.unwrap();
        assert_eq!(done.await, Ok(vec![seen[1].clone()]));
        let flags: Vec<_> = s.states()["fc"].fc.iter().map(|p| p.accepted).collect();
        assert_eq!(flags, [false, true, false]);
        // 표시를 지우고 다시 끊긴 것으로 둔다.
        s.fake.fc_refuses.store(true, Ordering::SeqCst);
        s.pools.tick().await.unwrap();
        assert_eq!(s.states()["fc"].fc, paths);
        s.fake.fc_refuses.store(false, Ordering::SeqCst);
        // 물은 쪽이 떠난 요청은 하지 않는다.
        drop(ask(&mut s, pool));
        s.pools.tick().await.unwrap();
        assert_eq!(s.states()["fc"].fc, paths);
        // 확인에 넘긴 뒤에 떠나도 그렇다. 커널에도 없어 확인이 잊은 경로도 되살린다.
        for gone in [false, true] {
            let left = ask(&mut s, pool);
            let hold = s.fake.fc_hold.clone().lock_owned().await;
            s.pools.tick().await.unwrap();
            assert_eq!(s.pools.accepting.len(), 1);
            drop(left);
            if gone {
                s.fake.fc_paths.lock().unwrap().remove(1);
            }
            drop(hold);
            s.pools.tick().await.unwrap();
            let mut now = s.states()["fc"].fc.clone();
            now.sort_by(|a, b| a.target.cmp(&b.target));
            assert_eq!(now, paths, "gone {gone}");
        }
        *s.fake.fc_paths.lock().unwrap() = paths.to_vec();
        // 늦는 확인이 도는 동안 온 요청은 그것을 거둔 뒤 새 확인이 처리한다.
        let hold = s.fake.fc_hold.clone().lock_owned().await;
        s.pools.tick().await.unwrap();
        let done = ask(&mut s, pool);
        drop(hold);
        s.pools.tick().await.unwrap();
        assert_eq!(s.pools.accepts.len(), 1);
        let again = tokio::time::timeout(Duration::from_secs(5), s.pools.done.notified());
        again.await.expect("the next check starts at once");
        s.pools.tick().await.unwrap();
        assert_eq!(done.await, Ok(vec![seen[1].clone()]));
        // 확인이 받아들이지 않은 경로는 받아들였다고 답하지 않는다.
        s.fake.fc_refuses.store(true, Ordering::SeqCst);
        s.pools.tick().await.unwrap();
        let done = ask(&mut s, pool);
        s.pools.tick().await.unwrap();
        assert_eq!(done.await, Ok(vec![]));
        assert!(s.pools.accepts.is_empty() && s.pools.accepting.is_empty());
        s.cluster.shutdown().await.unwrap();
    }

    /// 계획 91: CHAP·추가 포털이 든 풀은 그 재료와 `{data_dir}/iscsi/{풀 id}.applied`를 넘긴다. 세션이 둘 이상인데 VG가 다중
    /// 경로 장치 위에 있지 않으면 준비되지 않았다.
    #[tokio::test]
    async fn lvm_shared_pools_pass_chap_and_need_multipath_for_many_sessions() {
        let mut s = setup().await;
        s.fake
            .vgs
            .lock()
            .unwrap()
            .insert("san".into(), vg("san", "sanlock", 100 * GIB, 40 * GIB));
        let mut backend = lvm_shared("san", Some(("10.0.0.9", IQN)));
        let PoolBackend::LvmShared { iscsi: Some(t), .. } = &mut backend else {
            unreachable!()
        };
        t.portals = vec!["10.0.1.9".into()];
        t.chap = Some(chap(None));
        let san = s.pool("san", backend, vec![]).await;
        s.fake.iscsi_sessions.store(2, Ordering::SeqCst);
        s.pools.tick().await.unwrap();
        let logins = std::mem::take(&mut *s.fake.logins.lock().unwrap());
        assert_eq!(logins.len(), 1);
        assert_eq!(logins[0].portals, ["10.0.1.9"]);
        assert_eq!(logins[0].chap, Some(chap(None)));
        assert_eq!(
            logins[0].applied,
            s.root
                .parent()
                .unwrap()
                .join(format!("iscsi/{}.applied", san.id))
        );
        let error = format!(
            "multiple iscsi sessions to {IQN} but volume group san is not on a multipath device; configure multipathd"
        );
        assert_eq!(s.states()["san"], with_iscsi(not_ready(san.id, error), 2));
        assert!(s.fake.calls().contains(&"pvs san".to_string()));
        s.fake.multipath.store(true, Ordering::SeqCst);
        s.pools.tick().await.unwrap();
        assert_eq!(s.states()["san"], with_iscsi(ready(&san), 2));
        s.cluster.shutdown().await.unwrap();
    }

    const NQN: &str = "nqn.2014-08.org.example:array";

    /// 앞에서부터 `live`개 포털이 살아 있는 상태
    fn nvme_paths(target: &NvmeTarget, live: usize) -> NvmeState {
        let state = |i| {
            if i < live {
                SanPathState::Live
            } else {
                SanPathState::Down
            }
        };
        NvmeState {
            host_nqn: Some("nqn.host".into()),
            paths: target
                .portals
                .iter()
                .enumerate()
                .map(|(i, p)| orbivisor_types::node::SanPath {
                    portal: p.clone(),
                    state: state(i),
                })
                .collect(),
        }
    }

    /// 계획 181: NVMe 풀은 붙은 뒤 잠금을 시작하고 경로마다의 상태를 적는다. 한 경로가 빠져도 준비됨이고 뒤에서 다시 붙인다.
    /// 포털이 둘인데 커널의 다중 경로가 꺼졌으면 준비되지 않았다.
    #[tokio::test]
    async fn lvm_shared_pools_connect_over_nvme() {
        let mut s = setup().await;
        s.fake
            .vgs
            .lock()
            .unwrap()
            .insert("san".into(), vg("san", "sanlock", 100 * GIB, 40 * GIB));
        let target = NvmeTarget {
            portals: vec!["10.0.0.9".into(), "10.0.1.9".into()],
            nqn: NQN.into(),
            auth: None,
        };
        let backend = PoolBackend::LvmShared {
            vg: "san".into(),
            iscsi: None,
            nvme: Some(target.clone()),
        };
        let san = s.pool("san", backend, vec![]).await;
        let with_nvme = |state: PoolState, live| PoolState {
            nvme: Some(nvme_paths(&target, live)),
            ..state
        };
        let connect = format!("nvme connect {NQN} 10.0.0.9+10.0.1.9");

        *s.fake.iscsi_error.lock().unwrap() = Some("nvme connect to 10.0.0.9 failed".into());
        s.pools.tick().await.unwrap();
        assert_eq!(
            s.states()["san"],
            with_nvme(
                not_ready(san.id, "nvme connect to 10.0.0.9 failed".into()),
                0
            )
        );
        assert_eq!(s.fake.calls(), [connect.as_str()]);

        *s.fake.iscsi_error.lock().unwrap() = None;
        s.fake.iscsi_sessions.store(1, Ordering::SeqCst);
        s.pools.tick().await.unwrap();
        assert_eq!(
            s.states()["san"],
            with_nvme(not_ready(san.id, NVME_NO_MULTIPATH.into()), 1)
        );

        s.fake.multipath.store(true, Ordering::SeqCst);
        s.fake.calls();
        s.pools.tick().await.unwrap();
        assert_eq!(s.states()["san"], with_nvme(ready(&san), 1));
        for _ in 0..100 {
            if s.fake.calls().contains(&connect) {
                s.cluster.shutdown().await.unwrap();
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the missing path was not connected again");
    }

    /// 실험실 91-6: iSCSI 세션이 sanlock 임대 만료보다 오래 끊긴 노드는 `vgchange --lockstart`가 성공해도 잠금 공간을 잃었다.
    /// 풀은 준비되지 않았고, 켜진 LV가 있으면 VM을 끄라고 알리며 그대로 두고, 없으면 잠금 공간을 버려 다음 확인이 다시
    /// 시작한다.
    #[tokio::test]
    async fn a_lock_space_that_lost_its_leases_is_dropped_when_no_lv_is_active() {
        let mut s = setup().await;
        s.fake
            .vgs
            .lock()
            .unwrap()
            .insert("san".into(), vg("san", "sanlock", 100 * GIB, 40 * GIB));
        let san = s.pool("san", lvm_shared("san", None), vec![]).await;
        s.fake.leases_lost.store(true, Ordering::SeqCst);
        s.fake.active_lvs.store(2, Ordering::SeqCst);
        let lost = "the sanlock lock space of volume group san lost its lease storage (iscsi session or storage outage)";
        s.pools.tick().await.unwrap();
        assert_eq!(
            s.states()["san"],
            not_ready(
                san.id,
                format!(
                    "{lost} while 2 logical volume(s) are active on this node; stop the VMs using them, then run `lvmlockctl --drop san`"
                )
            )
        );
        assert!(
            !s.fake
                .calls()
                .contains(&"lvmlockctl --drop san".to_string())
        );

        s.fake.active_lvs.store(0, Ordering::SeqCst);
        s.pools.tick().await.unwrap();
        assert_eq!(
            s.states()["san"],
            not_ready(san.id, format!("{lost}; dropped it, starting it again"))
        );
        assert!(
            s.fake
                .calls()
                .contains(&"lvmlockctl --drop san".to_string())
        );

        s.pools.tick().await.unwrap();
        assert_eq!(s.states()["san"], ready(&san));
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

    /// 다른 볼륨 그룹을 만드는 동안 LVM 명령이 전역 잠금을 기다린다: 준비된 풀은 한 번 늦었다고 내리지 않고, 다음에도 늦으면 내린다.
    #[tokio::test]
    async fn one_late_check_does_not_take_a_ready_shared_pool_down() {
        let mut s = setup().await;
        s.fake
            .vgs
            .lock()
            .unwrap()
            .insert("san".into(), vg("san", "sanlock", 100 * GIB, 40 * GIB));
        let san = s.pool("san", lvm_shared("san", None), vec![]).await;
        s.pools.tick().await.unwrap();
        assert_eq!(s.states()["san"], ready(&san));

        s.fake.hang_lockstart.store(true, Ordering::SeqCst);
        s.pools.tick().await.unwrap();
        assert_eq!(s.states()["san"], ready(&san));
        s.pools.tick().await.unwrap();
        assert_eq!(
            s.states()["san"],
            not_ready(san.id, LVM_SHARED_STARTING.into())
        );

        s.fake.hang_lockstart.store(false, Ordering::SeqCst);
        s.pools.tick().await.unwrap();
        assert_eq!(s.states()["san"], ready(&san));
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

    /// `iscsiadm -m session`의 출력에서 타깃의 세션을 센다(포털은 보지 않는다).
    #[test]
    fn counts_iscsi_sessions_by_target() {
        let sessions = format!(
            "tcp: [1] 127.0.0.1:3260,1 {IQN} (non-flash)\n\
             tcp: [2] [fd00::9]:3260,1 iqn.2003-01.org.other:x (non-flash)\n\
             tcp: [3] 127.0.0.2:3260,1 {IQN} (non-flash)\n"
        );
        assert_eq!(iscsi_session_count(&sessions, IQN), 2);
        assert_eq!(iscsi_session_count(&sessions, "iqn.2003-01.org.other:x"), 1);
        assert_eq!(
            iscsi_session_count(&sessions, "iqn.2003-01.org.linux-iscsi.san"),
            0
        );
        assert_eq!(iscsi_session_count("", IQN), 0);
    }

    #[test]
    fn reads_the_initiator_name() {
        let text =
            "## DO NOT EDIT\n#InitiatorName=iqn.old\nInitiatorName=iqn.1994-05.com.redhat:abc\n";
        assert_eq!(
            parse_initiator_name(text).as_deref(),
            Some("iqn.1994-05.com.redhat:abc")
        );
        assert_eq!(parse_initiator_name("InitiatorName=\n"), None);
        assert_eq!(parse_initiator_name(""), None);
    }

    const SECRET: &str = "node-secret-12";
    const MUTUAL_SECRET: &str = "target-secret-12";

    fn chap(mutual: Option<&str>) -> IscsiChap {
        IscsiChap {
            user: "node".into(),
            secret: orbivisor_types::secret::Secret::new(SECRET),
            mutual: mutual.map(|user| orbivisor_types::storage::ChapPair {
                user: user.into(),
                secret: orbivisor_types::secret::Secret::new(MUTUAL_SECRET),
            }),
        }
    }

    /// 가짜 명령: 부른 인자를 모으고, 명령마다 정한 결과를 돌려준다(없으면 성공).
    #[derive(Default)]
    struct FakeRunner {
        calls: Mutex<Vec<String>>,
        /// 인자 글의 앞부분 → 결과(먼저 맞는 것)
        results: Mutex<Vec<(String, CmdOut)>>,
    }

    impl FakeRunner {
        fn on(&self, prefix: &str, code: i32, stdout: &str, stderr: &str) {
            self.results.lock().unwrap().push((
                prefix.into(),
                CmdOut {
                    code: Some(code),
                    stdout: stdout.into(),
                    stderr: stderr.into(),
                },
            ));
        }

        fn calls(&self) -> Vec<String> {
            std::mem::take(&mut self.calls.lock().unwrap())
        }
    }

    #[async_trait]
    impl Runner for FakeRunner {
        async fn run(&self, program: &str, args: &[String]) -> Result<CmdOut, String> {
            let line = format!("{program} {}", args.join(" "));
            self.calls.lock().unwrap().push(line.clone());
            Ok(self
                .results
                .lock()
                .unwrap()
                .iter()
                .find(|(prefix, _)| line.starts_with(prefix.as_str()))
                .map_or_else(
                    || CmdOut {
                        code: Some(0),
                        ..Default::default()
                    },
                    |(_, out)| out.clone(),
                ))
        }
    }

    fn login(dir: &Path, portals: &[&str], chap: Option<IscsiChap>) -> IscsiLogin {
        IscsiLogin {
            portal: "10.0.0.9:3260".into(),
            portals: portals.iter().map(|p| (*p).into()).collect(),
            target: IQN.into(),
            chap,
            applied: dir.join("iscsi/pool.applied"),
        }
    }

    /// 저장된 비밀을 풀지 못한 노드(계획 172)는 빈 비밀을 노드 기록에 쓰지 않는다.
    #[tokio::test]
    async fn a_blank_chap_secret_is_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let mut blank = chap(Some("san"));
        blank.mutual.as_mut().unwrap().secret = Default::default();
        for chap in [
            IscsiChap {
                secret: Default::default(),
                ..chap(None)
            },
            blank,
        ] {
            let run = FakeRunner::default();
            let e = iscsi_login_static(&run, &login(dir.path(), &[], Some(chap))).await;
            assert!(e.unwrap_err().contains("does not have the key"));
            assert!(run.calls().is_empty());
        }
    }

    fn auth(portal: &str, values: [&str; 5]) -> Vec<String> {
        [
            "authmethod",
            "username",
            "password",
            "username_in",
            "password_in",
        ]
        .iter()
        .zip(values)
        .map(|(name, value)| {
            format!(
                "iscsiadm -m node -T {IQN} -p {portal} -o update -n node.session.auth.{name} -v {value}"
            )
        })
        .collect()
    }

    /// 옛 길(CHAP·추가 포털 없음): 계획 91 전과 같은 명령 — 세션이 있으면 그대로, 없으면 발견 → 로그인 → settle.
    #[tokio::test]
    async fn the_discovery_login_keeps_its_commands() {
        let run = FakeRunner::default();
        run.on(
            "iscsiadm -m session",
            21,
            "",
            "iscsiadm: No active sessions.",
        );
        iscsi_login_discovery(&run, "10.0.0.9", IQN).await.unwrap();
        assert_eq!(
            run.calls(),
            [
                "iscsiadm -m session".to_string(),
                "iscsiadm -m discovery -t sendtargets -p 10.0.0.9".into(),
                format!("iscsiadm -m node -T {IQN} -p 10.0.0.9 --login"),
                "udevadm settle".into(),
            ]
        );
        let run = FakeRunner::default();
        let present = format!("tcp: [1] 10.0.0.9:3260,1 {IQN} (non-flash)\n");
        run.on("iscsiadm -m session", 0, &present, "");
        iscsi_login_discovery(&run, "10.0.0.9", IQN).await.unwrap();
        assert_eq!(run.calls(), ["iscsiadm -m session"]);
        let run = FakeRunner::default();
        run.on("iscsiadm -m session", 21, "", "");
        run.on(
            "iscsiadm -m discovery",
            4,
            "",
            "iscsiadm: cannot make connection to 10.0.0.9: Connection refused\n",
        );
        assert_eq!(
            iscsi_login_discovery(&run, "10.0.0.9", IQN).await,
            Err("iscsiadm: cannot make connection to 10.0.0.9: Connection refused".into())
        );
    }

    /// 새 길: 포털마다 정적 기록(없으면 `-o new`) → 인증 쓰기 → 세션이 모자라면 포털마다 로그인 → settle. 지문은 0600 파일에.
    /// 같은 자격이면 다시 쓰지 않고, 세션이 다 있으면 로그인하지 않는다.
    #[tokio::test]
    async fn the_static_login_writes_records_and_auth_only_when_changed() {
        let dir = tempfile::tempdir().unwrap();
        let l = login(dir.path(), &["10.0.1.9:3260"], Some(chap(None)));
        let run = FakeRunner::default();
        run.on(
            &format!("iscsiadm -m node -T {IQN} -p 10.0.1.9:3260 -o new"),
            0,
            "",
            "",
        );
        run.on(
            &format!("iscsiadm -m node -T {IQN} -p 10.0.1.9:3260 --login"),
            0,
            "",
            "",
        );
        run.on(
            &format!("iscsiadm -m node -T {IQN} -p 10.0.1.9:3260 -o update"),
            0,
            "",
            "",
        );
        run.on(
            &format!("iscsiadm -m node -T {IQN} -p 10.0.1.9:3260"),
            21,
            "",
            "iscsiadm: No records found",
        );
        run.on("iscsiadm -m session", 21, "", "");
        iscsi_login_static(&run, &l).await.unwrap();
        let mut want = vec![
            format!("iscsiadm -m node -T {IQN} -p 10.0.0.9:3260"),
            format!("iscsiadm -m node -T {IQN} -p 10.0.1.9:3260"),
            format!("iscsiadm -m node -T {IQN} -p 10.0.1.9:3260 -o new"),
        ];
        want.extend(auth("10.0.0.9:3260", ["CHAP", "node", SECRET, "", ""]));
        want.extend(auth("10.0.1.9:3260", ["CHAP", "node", SECRET, "", ""]));
        want.extend([
            "iscsiadm -m session".to_string(),
            format!("iscsiadm -m node -T {IQN} -p 10.0.0.9:3260 --login"),
            format!("iscsiadm -m node -T {IQN} -p 10.0.1.9:3260 --login"),
            "udevadm settle".into(),
        ]);
        assert_eq!(run.calls(), want);
        let digest = std::fs::read_to_string(&l.applied).unwrap();
        assert_eq!(digest, l.digest());
        assert!(!digest.contains(SECRET));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&l.applied).unwrap().permissions().mode() & 0o777,
            0o600
        );

        // 같은 자격·기록 있음·세션 둘: 보기만 한다.
        let run = FakeRunner::default();
        let both = format!(
            "tcp: [1] 10.0.0.9:3260,1 {IQN} (non-flash)\ntcp: [2] 10.0.1.9:3260,1 {IQN} (non-flash)\n"
        );
        run.on("iscsiadm -m session", 0, &both, "");
        iscsi_login_static(&run, &l).await.unwrap();
        assert_eq!(
            run.calls(),
            [
                format!("iscsiadm -m node -T {IQN} -p 10.0.0.9:3260"),
                format!("iscsiadm -m node -T {IQN} -p 10.0.1.9:3260"),
                "iscsiadm -m session".into(),
            ]
        );

        // 자격이 바뀌면(상호 CHAP을 더함) 세션이 있어도 인증을 다시 쓴다 — 세션은 끊지 않는다(로그아웃 없음).
        let mutual = login(dir.path(), &["10.0.1.9:3260"], Some(chap(Some("san"))));
        let run = FakeRunner::default();
        run.on("iscsiadm -m session", 0, &both, "");
        iscsi_login_static(&run, &mutual).await.unwrap();
        let mut want = vec![
            format!("iscsiadm -m node -T {IQN} -p 10.0.0.9:3260"),
            format!("iscsiadm -m node -T {IQN} -p 10.0.1.9:3260"),
        ];
        want.extend(auth(
            "10.0.0.9:3260",
            ["CHAP", "node", SECRET, "san", MUTUAL_SECRET],
        ));
        want.extend(auth(
            "10.0.1.9:3260",
            ["CHAP", "node", SECRET, "san", MUTUAL_SECRET],
        ));
        want.push("iscsiadm -m session".into());
        assert_eq!(run.calls(), want);
        assert!(!run.calls().iter().any(|c| c.contains("logout")));

        // CHAP을 끄면(추가 포털만) `authmethod None`과 칸 비우기
        let off = login(dir.path(), &["10.0.1.9:3260"], None);
        let run = FakeRunner::default();
        run.on("iscsiadm -m session", 0, &both, "");
        iscsi_login_static(&run, &off).await.unwrap();
        let calls = run.calls();
        for portal in ["10.0.0.9:3260", "10.0.1.9:3260"] {
            for line in auth(portal, ["None", "", "", "", ""]) {
                assert!(calls.contains(&line), "{line} in {calls:?}");
            }
        }
        // 기록을 누가 지웠으면 다시 만들고 인증도 다시 쓴다(지문이 같아도).
        let run = FakeRunner::default();
        run.on(
            &format!("iscsiadm -m node -T {IQN} -p 10.0.0.9:3260 -o new"),
            0,
            "",
            "",
        );
        run.on(
            &format!("iscsiadm -m node -T {IQN} -p 10.0.0.9:3260 -o update"),
            0,
            "",
            "",
        );
        run.on(
            &format!("iscsiadm -m node -T {IQN} -p 10.0.0.9:3260"),
            21,
            "",
            "",
        );
        run.on("iscsiadm -m session", 0, &both, "");
        iscsi_login_static(&run, &off).await.unwrap();
        assert!(
            run.calls()
                .iter()
                .any(|c| c.ends_with("authmethod -v None"))
        );
    }

    /// 종료 코드 24는 CHAP 거절 글이고, 15(세션 있음)는 성공이다. 어느 실패 글·tracing 기록에도 비밀이 없다.
    #[tokio::test]
    async fn login_failures_name_chap_and_never_the_secret() {
        use std::io::Write;
        #[derive(Clone, Default)]
        struct Buf(Arc<Mutex<Vec<u8>>>);
        impl Write for Buf {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let buf = Buf::default();
        let writer = buf.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);

        let dir = tempfile::tempdir().unwrap();
        let l = login(dir.path(), &[], Some(chap(Some("san"))));
        let mut errors = Vec::new();
        // 인증 거절(24)
        let run = FakeRunner::default();
        run.on("iscsiadm -m session", 21, "", "");
        run.on(
            &format!("iscsiadm -m node -T {IQN} -p 10.0.0.9:3260 --login"),
            24,
            "",
            "iscsiadm: Login failed to authenticate with target\n",
        );
        let e = iscsi_login_static(&run, &l).await.unwrap_err();
        assert_eq!(
            e,
            "iscsi login to 10.0.0.9:3260 failed: CHAP authentication rejected (check the chap user and secret on the target)"
        );
        errors.push(e);
        // 세션이 이미 있음(15)은 성공
        let run = FakeRunner::default();
        run.on("iscsiadm -m session", 21, "", "");
        run.on(
            &format!("iscsiadm -m node -T {IQN} -p 10.0.0.9:3260 --login"),
            15,
            "",
            "",
        );
        iscsi_login_static(&run, &l).await.unwrap();
        // 인증 쓰기 실패(지문을 지워 다시 쓰게 한다)
        std::fs::remove_file(&l.applied).unwrap();
        let run = FakeRunner::default();
        run.on(
            &format!("iscsiadm -m node -T {IQN} -p 10.0.0.9:3260 -o update"),
            7,
            "",
            "",
        );
        let e = iscsi_login_static(&run, &l).await.unwrap_err();
        assert_eq!(
            e,
            "cannot set the iscsi login settings for 10.0.0.9:3260: iscsiadm failed: exit status: 7"
        );
        assert!(!l.applied.exists(), "a failed write is tried again");
        errors.push(e);
        // 그 밖의 로그인 실패
        let run = FakeRunner::default();
        run.on("iscsiadm -m session", 21, "", "");
        run.on(
            &format!("iscsiadm -m node -T {IQN} -p 10.0.0.9:3260 --login"),
            8,
            "",
            "iscsiadm: initiator reported error (8 - connection timed out)",
        );
        errors.push(iscsi_login_static(&run, &l).await.unwrap_err());
        // 기록 만들기 실패
        let run = FakeRunner::default();
        run.on(
            &format!("iscsiadm -m node -T {IQN} -p 10.0.0.9:3260 -o new"),
            6,
            "",
            "",
        );
        run.on(
            &format!("iscsiadm -m node -T {IQN} -p 10.0.0.9:3260"),
            21,
            "",
            "",
        );
        errors.push(iscsi_login_static(&run, &l).await.unwrap_err());

        let logs = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        assert!(logs.contains("iscsi login failed"), "{logs}");
        for text in errors.iter().chain([&logs]) {
            assert!(
                !text.contains(SECRET) && !text.contains(MUTUAL_SECRET),
                "{text}"
            );
        }
        // `Debug`(로그에 재료를 적어도)에도 없다.
        let debug = format!("{l:?}");
        assert!(
            !debug.contains(SECRET) && !debug.contains(MUTUAL_SECRET),
            "{debug}"
        );
    }

    /// 포털 하나라도 세션이 생기면 성공이다(다른 경로가 빠진 것은 세션 수로 보인다).
    #[tokio::test]
    async fn one_logged_in_portal_is_enough() {
        let dir = tempfile::tempdir().unwrap();
        let l = login(dir.path(), &["10.0.1.9:3260"], None);
        let run = FakeRunner::default();
        run.on("iscsiadm -m session", 21, "", "");
        run.on(
            &format!("iscsiadm -m node -T {IQN} -p 10.0.1.9:3260 --login"),
            8,
            "",
            "iscsiadm: connection timed out",
        );
        iscsi_login_static(&run, &l).await.unwrap();
        assert_eq!(run.calls().last().unwrap(), "udevadm settle");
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
        let (_accepts, asked) = mpsc::channel(1);
        let task = tokio::spawn(run_pools(s.pools, Duration::from_secs(3600), asked, rx));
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
                wipe_on_delete: Default::default(),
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
        assert_eq!(state.error.as_deref(), Some(POOL_MOUNT_IN_PROGRESS));
        s.cluster.shutdown().await.unwrap();
    }

    /// 풀의 자리에 다른 종류의 파일 시스템이 마운트돼 있으면 쓰지 않고, 그 위에 겹쳐 마운트하지도 않는다.
    #[tokio::test]
    async fn a_mount_of_another_kind_is_not_the_pool() {
        let mut s = setup().await;
        let nas = s.pool("nas", nfs(), vec![]).await;
        let dir = s.root.join(nas.id.to_string());
        s.fake.mounted.lock().unwrap().insert(dir.clone());
        (s.fake.ceph_mounts.lock().unwrap()).insert(dir.clone(), "admin".into());
        s.pools.settle().await;
        assert!(s.fake.calls().is_empty());
        let error = s.states()["nas"].error.clone().unwrap();
        assert!(error.contains("another kind of file system"), "{error}");
        assert!(error.contains(&dir.display().to_string()), "{error}");
        s.cluster.shutdown().await.unwrap();
    }

    /// 계획 194: CephFS 풀은 NFS와 같은 길로 마운트하고, 비밀 파일이 있으면 그것을 쓰고, 그 Ceph의 fsid를 적는다.
    #[tokio::test]
    async fn cephfs_pools_are_mounted_checked_and_unmounted() {
        let mut s = setup().await;
        let dir = tempfile::tempdir().unwrap();
        let conf = dir.path().join("ceph.conf").display().to_string();
        let secret = dir.path().join("ceph.client.orbivisor-fs.secret");
        *s.fake.mount_error.lock().unwrap() = Some("mount error 524 = Unknown error 524".into());
        let files = s.pool("files", cephfs(&conf), vec![]).await;
        s.pools.settle().await;
        let options = format!("nosuid,nodev,noexec,recover_session=clean,conf={conf}");
        let target = s.root.join(files.id.to_string());
        let target = target.display();
        assert_eq!(
            s.fake.calls(),
            [format!(
                "mount -t ceph -o {options} orbivisor-fs@.files=/ {target}"
            )]
        );
        let error = s.states()["files"].error.clone().unwrap();
        assert!(
            error.contains("does not know the Ceph key type aes256k"),
            "{error}"
        );

        // 다음 시도: 이제 비밀 파일이 있다.
        *s.fake.mount_error.lock().unwrap() = None;
        std::fs::write(&secret, "KEY").unwrap();
        s.pools.backoff.clear();
        s.pools.settle().await;
        assert_eq!(
            s.fake.calls(),
            [format!(
                "mount -t ceph -o {options},secretfile={} orbivisor-fs@.files=/ {target}",
                secret.display()
            )]
        );
        let up = PoolState {
            ceph_fsid: Some(CEPH_FSID.into()),
            ..ready(&files)
        };
        assert_eq!(s.states()["files"], up);

        // MDS가 멈춰 확인이 매달리면 준비되지 않았다.
        s.fake.hang.store(true, Ordering::SeqCst);
        s.pools.tick().await.unwrap();
        assert_eq!(
            s.states()["files"],
            not_ready(files.id, "the ceph file system is not responding".into())
        );
        s.fake.hang.store(false, Ordering::SeqCst);

        s.cluster
            .delete::<StoragePoolSpec>(files.id, None)
            .await
            .unwrap();
        s.pools.settle().await;
        assert_eq!(s.fake.calls(), [format!("umount {target}")]);
        s.cluster.shutdown().await.unwrap();
    }

    /// 계획 194 키 교체: 풀의 사용자가 바뀌어도 쓰던 마운트는 그대로 두고, 노드가 유지보수 중이면 새 사용자로 다시 마운트한다.
    #[tokio::test]
    async fn cephfs_is_mounted_again_with_the_new_key_in_maintenance() {
        let mut s = setup().await;
        let files = s.pool("files", cephfs("/c/ceph.conf"), vec![]).await;
        s.pools.settle().await;
        s.fake.calls();
        let pool = s.cluster.get::<StoragePoolSpec>(files.id).unwrap().unwrap();
        let mut spec = pool.spec.clone();
        let PoolBackend::Cephfs { user, .. } = &mut spec.backend else {
            panic!("not cephfs");
        };
        *user = Some("orbivisor-fs-1".into());
        s.cluster
            .update_spec(pool.id, Some(pool.revision), pool.labels.clone(), &spec)
            .await
            .unwrap();
        s.pools.settle().await;
        assert_eq!(s.fake.calls(), Vec::<String>::new());

        let node = s.cluster.get::<NodeSpec>(s.node).unwrap().unwrap();
        let mut spec = node.spec.clone();
        spec.maintenance = true;
        s.cluster
            .update_spec(node.id, Some(node.revision), node.labels.clone(), &spec)
            .await
            .unwrap();
        // 이 노드의 Task가 도는 동안은 떼지 않는다(백업의 다음 조각이 로컬 디스크에 쓰이지 않게).
        let op = orbivisor_types::task::TaskOp::BackupStoreInit;
        let mut task: Task = Resource::new(
            "backup",
            TaskSpec {
                op,
                target: files.id,
                node: s.node,
            },
        );
        s.cluster.create(&task).await.unwrap();
        s.pools.settle().await;
        assert_eq!(s.fake.calls(), Vec::<String>::new());
        task.status.state = orbivisor_types::task::TaskState::Succeeded;
        s.cluster
            .update_status::<TaskSpec>(task.id, &task.status)
            .await
            .unwrap();
        // 떼기, 그다음 마운트
        s.pools.settle().await;
        s.pools.settle().await;
        let calls = s.fake.calls();
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(calls[0].starts_with("umount "), "{calls:?}");
        assert!(calls[1].contains(" orbivisor-fs-1@.files=/ "), "{calls:?}");
        assert!(s.states()["files"].ready);
        s.pools.settle().await;
        assert_eq!(s.fake.calls(), Vec::<String>::new());
        s.cluster.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn nfs_is_not_mounted_where_unsupported() {
        let mut s = setup().await;
        s.pools.mount_supported = false;
        let nas = s.pool("nas", nfs(), vec![]).await;
        let files = s.pool("files", cephfs("/etc/ceph/ceph.conf"), vec![]).await;
        s.pools.tick().await.unwrap();
        assert_eq!(s.fake.calls(), Vec::<String>::new());
        assert_eq!(
            s.states()["nas"],
            not_ready(nas.id, "nfs pools are not supported on macOS".into())
        );
        assert_eq!(
            s.states()["files"],
            not_ready(files.id, "cephfs pools are not supported on macOS".into())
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

    /// 관리형 CephFS의 공유 폴더(계획 194 2부): 두 VM이 쓰는 마운트는 마지막 VM이 끝나야 떼고, 이 노드가 받는 중인 VM도 쓰는
    /// 것으로 센다. 스펙에서 떼어도 도는 QEMU가 쓰는 동안은 그대로다.
    #[tokio::test]
    async fn a_shared_folder_stays_mounted_until_its_last_vm_ends() {
        let mut s = setup().await;
        let share = Resource::new(
            "docs",
            ShareSpec {
                pool: "files".into(),
                quota_bytes: None,
                snapshots: None,
                folder: None,
            },
        );
        s.cluster.create(&share).await.unwrap();
        let dir = s.root.join("shares").join(share.id.to_string());
        let mount = |s: &Setup| {
            s.fake.mounted.lock().unwrap().insert(dir.clone());
            (s.fake.ceph_mounts.lock().unwrap()).insert(dir.clone(), "orbivisor-files-1".into());
        };
        mount(&s);
        let attached = serde_json::json!([{ "share": "docs", "tag": "docs" }]);
        let spec = |shares: &serde_json::Value| -> VmSpec {
            serde_json::from_value(serde_json::json!({
                "cpu": { "sockets": 1, "cores": 1 },
                "memory_mib": 512,
                "machine": "q35",
                "shares": shares,
            }))
            .unwrap()
        };
        let mut vms = Vec::new();
        for name in ["vm1", "vm2"] {
            let vm = Resource::new(name, spec(&attached));
            s.cluster.create(&vm).await.unwrap();
            vms.push(vm.id);
        }
        let (a, b) = (vms[0], vms[1]);
        let running = |shares: bool| VmStatus {
            phase: VmPhase::Running,
            node: Some(s.node),
            hardware: shares.then(|| RunningHardware::legacy(&spec(&attached))),
            ..Default::default()
        };
        let (on, off) = (running(true), VmStatus::default());
        for id in [a, b] {
            s.cluster.update_status::<VmSpec>(id, &on).await.unwrap();
        }
        // 하나가 꺼져도, 남은 하나의 스펙에서 떼어도 그대로다.
        s.cluster.update_status::<VmSpec>(a, &off).await.unwrap();
        let none = spec(&serde_json::json!([]));
        for id in [a, b] {
            s.cluster
                .update_spec(id, None, Default::default(), &none)
                .await
                .unwrap();
        }
        s.pools.settle().await;
        assert_eq!(s.fake.calls(), Vec::<String>::new());
        s.cluster.update_status::<VmSpec>(b, &off).await.unwrap();
        s.pools.settle().await;
        assert_eq!(s.fake.calls(), [format!("umount {}", dir.display())]);

        // 다른 노드에서 도는 VM을 이 노드가 받는 중이다.
        mount(&s);
        s.cluster
            .update_spec(a, None, Default::default(), &spec(&attached))
            .await
            .unwrap();
        let mut moving = running(true);
        moving.node = Some(Uuid::now_v7());
        moving.migration = Some(MigrationStatus {
            node: s.node,
            task: Uuid::now_v7(),
            disks: Vec::new(),
        });
        s.cluster.update_status::<VmSpec>(a, &moving).await.unwrap();
        s.pools.settle().await;
        assert_eq!(s.fake.calls(), Vec::<String>::new());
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
                shared: false,
                encryption: None,
                pool: "nas".into(),
                size_bytes: 1 << 20,
                format: orbivisor_types::runtime::ImageFormat::Qcow2,
                content: Default::default(),
                base: None,
                replica_of: None,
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
