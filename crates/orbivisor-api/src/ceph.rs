//! Ceph 자동 구성(계획 56)의 API `/ceph`: 부트스트랩, mon·mgr·OSD 더하기, 풀 만들기와 등록, 클라이언트 꾸러미
//! 설치(모두 admin, Task를 돌려준다), Ceph 상태 읽기와 노드의 디스크 목록. 키는 Raft에만 있고 응답에는 넣지
//! 않는다(`CephView`). Ceph 상태는 Raft가 아닌 mon 노드에서 그때그때 읽고 잠깐 둔다([`CephStatusCache`]). 다른
//! 노드의 디스크·Ceph 상태는 노드 사이 RPC(`NodeDisks`·`CephStatus`)로 읽고, 답하는 쪽은 [`CephPeerSource`]다.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use orbivisor_cluster::types::{NodeId, Rejection};
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_driver::ceph::{CephHost, CephPaths};
use orbivisor_types::ceph::{
    CEPH_NAME, CephAdminOp, CephAdminReply, CephCluster, CephEc, CephFailureDomain,
    CephInitRequest, CephKeys, CephNodeRequest, CephOsdRemoveRequest, CephOsdReplaceRequest,
    CephOsdRequest, CephPending, CephPhase, CephPoolPolicy, CephPoolRequest, CephRemoveQuery,
    CephReport, CephRestartRequest, CephSpec, CephStatus, CephStatusView, CephView, DiskState,
    MAX_MONS, NodeDisk, client_id, default_public_network, encode_key, encode_key256, is_key256,
    mon_addr, node_has_ip,
};
use orbivisor_types::layout;
use orbivisor_types::node::{
    CEPH_LIFECYCLE, CEPH_MAINTENANCE, CEPH_POOL_POLICY, CEPH_SETUP, Node, NodeSpec,
};
use orbivisor_types::resource::{Kind, Resource, ResourceSpec};
use orbivisor_types::security_group::Cidr;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec, pool_listed_on};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus};
use serde::Deserialize;
use utoipa::IntoParams;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Action, Principal};
use crate::backups::check_online;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json, Query};
use crate::resources::{check_name, check_pool_spec, lookup};
use crate::state::AppState;
use crate::tasks::create_task;

/// 다른 노드의 디스크 목록·Ceph 상태를 기다리는 시간(상태는 명령 여덟을 함께, 각 15초까지 돌린다)
const PEER_TIMEOUT: Duration = Duration::from_secs(20);
const S3_TIMEOUT: Duration = Duration::from_secs(60);

/// 자리(`CephStatus.pending`)를 잡은 Task가 아직 저장소에 없을 때 도는 것으로 보는 시간(API는 자리를 잡은 뒤 Task를
/// 만든다). 그 사이에 API가 멈췄으면 이 시간 뒤 다른 요청이 자리를 넘겨받는다.
pub(crate) const PENDING_GRACE: Duration = Duration::from_secs(60);

/// Ceph 상태를 마지막으로 읽어 본 결과. 웹이 10초마다 묻고 여러 화면이 함께 부르므로 잠깐 둔다(읽지 못한 것도 —
/// 닿지 않는 mon 노드를 요청마다 기다리지 않게). 읽는 동안 잠가 함께 온 요청이 한 번만 읽게 한다.
#[derive(Default)]
pub(crate) struct CephStatusCache(tokio::sync::Mutex<StatusCacheState>);

#[derive(Default)]
pub(crate) struct StatusCacheState {
    /// 마지막으로 읽어 본 때
    tried_at: Option<Instant>,
    /// 마지막으로 읽은 보고서
    report: Option<CephReport>,
    /// 마지막으로 읽어 본 것이 실패였으면 그 까닭
    error: Option<ReadError>,
}

/// `Ceph` 리소스(없으면 None)
fn find_ceph(cluster: &Cluster) -> Result<Option<CephCluster>, ApiError> {
    Ok(cluster.get_by_name::<CephSpec>(CEPH_NAME)?)
}

/// `Ceph` 리소스. 없으면 404다.
pub(crate) fn require_ceph(cluster: &Cluster) -> Result<CephCluster, ApiError> {
    find_ceph(cluster)?.ok_or_else(|| ApiError::not_found("no Ceph cluster is set up"))
}

/// 부트스트랩이 끝났어야 한다(409 `ceph_not_ready`).
pub(crate) fn require_ready(ceph: &CephCluster) -> Result<(), ApiError> {
    if ceph.status.phase != CephPhase::Ready {
        return Err(not_ready("the Ceph cluster is not ready yet"));
    }
    Ok(())
}

pub(crate) fn not_ready(message: impl Into<String>) -> ApiError {
    ApiError::conflict("ceph_not_ready", message)
}

pub(crate) fn unreachable(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "ceph_unreachable", message)
}

/// Ceph 상태를 어느 mon 노드에서도 읽지 못했다(503 `ceph_unreachable`). 막 더한 mon이 다른 mon에 닿지 못하면 mon
/// 둘의 정족수를 잃으므로 그 힌트를 붙인다.
pub(crate) fn status_unreachable(error: &str) -> ApiError {
    unreachable(format!(
        "cannot read the Ceph status from any monitor node: {error} (if a monitor was just added, \
         check that ports 3300 and 6789 are open between the monitor nodes — a monitor that \
         cannot join can cost the quorum)"
    ))
}

/// 요청 본문의 노드(이름이나 id). 없으면 400이다.
fn request_node(cluster: &Cluster, key: &str) -> Result<Node, ApiError> {
    lookup::<NodeSpec>(cluster, key).map_err(|e| {
        if e.status == StatusCode::NOT_FOUND {
            ApiError::bad_request(format!("node {key:?} not found"))
        } else {
            e
        }
    })
}

/// Ceph 데몬을 돌릴 노드: 있고(400), 위트니스가 아니고(400), 온라인이다(409 `node_offline`).
pub(crate) fn daemon_node(state: &AppState, key: &str) -> Result<Node, ApiError> {
    let node = request_node(&state.cluster, key)?;
    if node.spec.witness {
        return Err(ApiError::bad_request(format!(
            "node {:?} is a witness and cannot run Ceph daemons",
            node.name
        )));
    }
    check_online(state, node.id)?;
    Ok(node)
}

/// 노드의 public 망 안 주소가 있어야 한다(400).
fn check_mon_addr(node: &Node, net: &Cidr) -> Result<(), ApiError> {
    if mon_addr(node, net).is_none() {
        return Err(ApiError::bad_request(format!(
            "node {:?} has no address in the Ceph public network {net}",
            node.name
        )));
    }
    Ok(())
}

fn parse_cidr(field: &str, s: &str) -> Result<Cidr, ApiError> {
    s.parse()
        .map_err(|e| ApiError::bad_request(format!("invalid {field} {s:?}: {e}")))
}

/// Ceph 리소스 `ceph`의 끝나지 않은 Task
pub(crate) fn unfinished(cluster: &Cluster, ceph: Uuid) -> Result<Vec<Task>, ApiError> {
    Ok(cluster
        .list::<TaskSpec>()?
        .1
        .into_iter()
        .filter(|t| t.spec.op.is_ceph() && t.spec.target == ceph && !t.status.state.is_finished())
        .collect())
}

/// 다른 Ceph Task `task`(노드 `node`)가 끝나지 않았다(409 `ceph_busy`). 그 노드가 꺼져 있거나 없으면 그 Task는
/// 노드가 돌아오거나 빠질 때까지 끝나지 않으므로 그것을 알린다.
pub(crate) fn busy(cluster: &Cluster, task: Uuid, node: Uuid) -> Result<ApiError, ApiError> {
    let mut message = format!("another Ceph task is running (task {task})");
    match cluster.get::<NodeSpec>(node)? {
        Some(n) if n.status.online => {}
        found => {
            let name = found.map_or_else(|| node.to_string(), |n| n.name);
            message.push_str(&format!(
                "; node {name:?} is offline; bring it back or remove it with `cluster remove-node`"
            ));
        }
    }
    Ok(ApiError::conflict("ceph_busy", message))
}

/// mon·mgr Task(부트스트랩 포함)는 클러스터 전체에서 한 번에 하나다(409 `ceph_busy`): 잡힌 자리(`pending`)의 Task가
/// 끝나지 않았거나(아직 만들어지지 않았으면 [`PENDING_GRACE`] 동안), 끝나지 않은 그런 Task가 있으면 거절한다.
/// `abandoned`(꺼지거나 지워진 옛 부트스트랩 노드)의 Task는 버려진 것으로 본다.
pub(crate) fn check_busy(
    cluster: &Cluster,
    ceph: &CephCluster,
    abandoned: Option<Uuid>,
) -> Result<(), ApiError> {
    if let Some(p) = &ceph.status.pending
        && Some(p.node) != abandoned
        && pending_running(cluster, p)?
    {
        return Err(busy(cluster, p.task, p.node)?);
    }
    let tasks = unfinished(cluster, ceph.id)?;
    let running = tasks.iter().find(|t| {
        matches!(
            t.spec.op,
            TaskOp::CephInit
                | TaskOp::CephMonAdd
                | TaskOp::CephMgrAdd
                | TaskOp::CephMonRemove
                | TaskOp::CephMgrRemove
                | TaskOp::CephMdsAdd
                | TaskOp::CephMdsRemove
                | TaskOp::CephFsCreate { .. }
                | TaskOp::CephRgwAdd
                | TaskOp::CephRgwRemove
                | TaskOp::CephS3Enable { .. }
                | TaskOp::CephS3Set { .. }
                | TaskOp::CephS3Disable
                | TaskOp::CephRollingRestart { .. }
        ) && Some(t.spec.node) != abandoned
    });
    match running {
        Some(t) => Err(busy(cluster, t.id, t.spec.node)?),
        None => Ok(()),
    }
}

/// 자리를 잡은 Task가 아직 끝나지 않았는지(아직 만들어지지 않았으면 [`PENDING_GRACE`] 동안은 도는 것으로 본다)
fn pending_running(cluster: &Cluster, p: &CephPending) -> Result<bool, ApiError> {
    Ok(match cluster.get::<TaskSpec>(p.task)? {
        Some(t) => !t.status.state.is_finished(),
        None => made_within(p.task, PENDING_GRACE),
    })
}

/// UUIDv7 `id`가 지금부터 `within` 안에 만들어졌는지
pub(crate) fn made_within(id: Uuid, within: Duration) -> bool {
    let Some(ts) = id.get_timestamp() else {
        return false;
    };
    let (secs, nanos) = ts.to_unix();
    let made = UNIX_EPOCH + Duration::new(secs, nanos);
    SystemTime::now()
        .duration_since(made)
        .map_or(true, |age| age < within)
}

/// 한 번에 하나인 Ceph Task(`op`, 노드 `node`)를 만든다: 새로 읽은 리소스로 `check`(바쁜지 포함)를 하고, 상태를
/// `change`로 바꾸며 자리(`pending`)를 리비전 확인 쓰기로 잡은 뒤(그사이 다른 노드의 API가 썼으면 다시 읽어
/// 확인한다) Task를 만든다. Task를 만들지 못하면 자리를 놓는다.
pub(crate) async fn create_exclusive(
    state: &AppState,
    op: TaskOp,
    node: Uuid,
    check: impl Fn(&CephCluster) -> Result<(), ApiError>,
    change: impl Fn(&mut CephStatus),
) -> Result<Task, ApiError> {
    let mut task: Task = Resource::new(
        "",
        TaskSpec {
            op: op.clone(),
            target: Uuid::nil(),
            node,
        },
    );
    task.name = task.id.to_string();
    loop {
        let ceph = require_ceph(&state.cluster)?;
        check(&ceph)?;
        let mut status = ceph.status.clone();
        change(&mut status);
        status.pending = Some(CephPending {
            op: op.clone(),
            node,
            task: task.id,
        });
        match state
            .cluster
            .update_status_checked::<CephSpec>(ceph.id, ceph.revision, &status)
            .await
        {
            Ok(_) => {
                task.spec.target = ceph.id;
                break;
            }
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.into()),
        }
    }
    crate::tasks::label_task(&state.cluster, &mut task);
    match state.cluster.create(&task).await {
        Ok(revision) => {
            task.revision = revision;
            Ok(task)
        }
        Err(e) => {
            release_pending(&state.cluster, task.id).await;
            Err(e.into())
        }
    }
}

/// Task `task`가 잡은 자리(`pending`)를 놓는다(다른 Task의 자리면 그대로). 실패는 로그만 남긴다 — 끝난 Task의 자리는
/// 어차피 넘겨받는다.
pub(crate) async fn release_pending(cluster: &Cluster, task: Uuid) {
    loop {
        let ceph = match cluster.get_by_name::<CephSpec>(CEPH_NAME) {
            Ok(Some(ceph)) if ceph.status.pending.as_ref().is_some_and(|p| p.task == task) => ceph,
            Ok(_) => return,
            Err(e) => {
                tracing::warn!(error = %e, "cannot read the Ceph cluster");
                return;
            }
        };
        let mut status = ceph.status;
        status.pending = None;
        match cluster
            .update_status_checked::<CephSpec>(ceph.id, ceph.revision, &status)
            .await
        {
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => {
                tracing::warn!(error = %e, "cannot release the Ceph task slot");
                return;
            }
            Ok(_) => return,
        }
    }
}

/// 새 Ceph 비밀 키(`ceph-authtool --gen-print-key` 모양)
pub(crate) fn new_key() -> String {
    let mut secret = [0u8; 16];
    getrandom::fill(&mut secret).expect("system random source");
    let (secs, nanos) = key_time();
    encode_key(&secret, secs, nanos)
}

/// 새 `aes256k` 키(계획 194)
pub(crate) fn new_key256() -> String {
    let mut secret = [0u8; 32];
    getrandom::fill(&mut secret).expect("system random source");
    let (secs, nanos) = key_time();
    encode_key256(&secret, secs, nanos)
}

/// `current`와 같은 종류의 새 키(클러스터가 받는 종류)
pub(crate) fn new_key_like(current: &str) -> String {
    if is_key256(current) {
        new_key256()
    } else {
        new_key()
    }
}

/// 키에 적는 만든 때(초, 나노초)
fn key_time() -> (u32, u32) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    (now.as_secs() as u32, now.subsec_nanos())
}

/// 노드가 관리 Ceph에 붙는 클라이언트 conf(`[ceph] client_dir`) — RBD 풀 spec에 적는 값([`stored_conf`])
pub(crate) fn managed_conf(state: &AppState) -> String {
    let path = match &state.ceph {
        Some(host) => host.client_conf(),
        None => CephPaths::default().client_dir.join("ceph.conf"),
    };
    stored_conf(&state.cluster, &path)
}

/// RBD 풀 spec에 적는 관리 conf(`conf`는 이 노드의 `{client_dir}/ceph.conf`). 모든 노드가 이 경로를 연다 — 모든 노드가
/// 새 배치(기능 `orbivisor-layout`)를 알릴 때까지는 옛 이름(`/etc/opl/…`)으로 적는다. 옛 판 노드에는 새 이름이 없고,
/// 새 판 노드에는 옛 이름 링크가 늘 있다(계획 74 설계 §3.4).
pub(crate) fn stored_conf(cluster: &Cluster, conf: &std::path::Path) -> String {
    let nodes = cluster
        .list::<NodeSpec>()
        .map(|(_, nodes)| nodes)
        .unwrap_or_default();
    layout::stored(&conf.to_string_lossy(), &nodes).into_owned()
}

/// 노드 `node`가 쓰는 Orbivisor LVM 풀(LVM-thin·공유 LVM)의 (VG, 풀 이름). 그 PV는 OSD로 쓰지 않는다.
pub(crate) fn pool_vgs(cluster: &Cluster, node: Uuid) -> Result<Vec<(String, String)>, String> {
    let (_, pools) = cluster
        .list::<StoragePoolSpec>()
        .map_err(|e| e.to_string())?;
    Ok(pools
        .into_iter()
        .filter(|p| pool_listed_on(p, node))
        .filter_map(|p| match &p.spec.backend {
            PoolBackend::LvmThin { vg, .. } | PoolBackend::LvmShared { vg, .. } => {
                Some((vg.clone(), p.name.clone()))
            }
            _ => None,
        })
        .collect())
}

/// 이 노드(`node`)의 디스크 목록
async fn local_disks(
    cluster: &Cluster,
    node: Uuid,
    host: &CephHost,
) -> Result<Vec<NodeDisk>, String> {
    let vgs = pool_vgs(cluster, node)?;
    let fsid = cluster
        .get_by_name::<CephSpec>(CEPH_NAME)
        .map_err(|e| e.to_string())?
        .map(|c| c.spec.fsid);
    host.disks(&vgs, fsid).await.map_err(|e| e.to_string())
}

/// 관리 conf를 쓰는 RBD 풀의 (스토리지 풀 이름, Ceph 풀 이름)
pub(crate) fn managed_rbd_pools(
    cluster: &Cluster,
    host: &CephHost,
) -> Result<Vec<(String, String)>, String> {
    let conf = host.client_conf().to_string_lossy().into_owned();
    let (_, pools) = cluster
        .list::<StoragePoolSpec>()
        .map_err(|e| e.to_string())?;
    Ok(pools
        .into_iter()
        .filter_map(|p| match p.spec.backend {
            PoolBackend::Rbd {
                pool,
                conf: Some(c),
                ..
            } if layout::same_path(&c, &conf) => Some((p.name, pool)),
            _ => None,
        })
        .collect())
}

/// 이 노드(`node`, mon 노드)에서 읽은 Ceph 상태. 관리 conf를 쓰는 RBD 풀을 Ceph 풀에 잇는다.
async fn local_report(
    cluster: &Cluster,
    node: Uuid,
    host: &CephHost,
) -> Result<CephReport, String> {
    let pools = managed_rbd_pools(cluster, host)?;
    // 다 만든 파일 시스템만 묻는다. 그것만 읽지 못하면 나머지 상태는 돌려준다.
    let ceph = cluster
        .get_by_name::<CephSpec>(CEPH_NAME)
        .map_err(|e| e.to_string())?;
    let fs = async {
        let fs = ceph.and_then(|c| c.spec.keys.fs.and(c.status.fs))?;
        host.fs_status(&fs).await.unwrap_or_else(|e| {
            tracing::warn!(error = %e, "cannot read the Ceph file system status");
            None
        })
    };
    let (report, fs) = tokio::join!(host.report(&pools), fs);
    let mut report = report.map_err(|e| e.to_string())?;
    report.fs = fs;
    report.read_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    report.via = node;
    Ok(report)
}

/// 다른 노드가 노드 사이 RPC로 묻는 이 노드의 디스크 목록과 Ceph 상태. opld가 노드 간 서버에 넣는다(위트니스
/// 제외).
pub struct CephPeerSource {
    cluster: Arc<Cluster>,
    node: Uuid,
    host: Arc<CephHost>,
}

impl CephPeerSource {
    /// `host`는 이 노드의 Task 실행기·API와 같은 것이다.
    pub fn new(cluster: Arc<Cluster>, node: Uuid, host: Arc<CephHost>) -> Self {
        Self {
            cluster,
            node,
            host,
        }
    }
}

#[async_trait]
impl orbivisor_peer::CephSource for CephPeerSource {
    async fn disks(&self) -> Result<Vec<NodeDisk>, String> {
        local_disks(&self.cluster, self.node, &self.host).await
    }

    async fn status(&self) -> Result<CephReport, String> {
        local_report(&self.cluster, self.node, &self.host).await
    }

    /// mon 노드만 한다(admin 키링이 mon·mgr 노드에만 있다 — 계획 130).
    async fn admin(&self, op: CephAdminOp) -> Result<CephAdminReply, String> {
        let ceph = self
            .cluster
            .get_by_name::<CephSpec>(CEPH_NAME)
            .map_err(|e| e.to_string())?
            .ok_or("no Ceph cluster is set up")?;
        if !ceph.status.mons.iter().any(|m| m.node == self.node) {
            return Err("this node runs no Ceph monitor".into());
        }
        self.host.admin(&op).await.map_err(|e| e.to_string())
    }
}

/// 노드 `node`의 디스크 목록: 이 노드면 직접, 아니면 노드 사이 RPC로. 위트니스·Ceph 단계가 없는 노드면 409
/// `node_unavailable`, 오프라인이면 409 `node_offline`, 이 RPC를 모르는 옛 노드면 409 `cluster_upgrading`, 읽지
/// 못하면 503 `node_unreachable`.
async fn read_disks(state: &AppState, node: &Node) -> Result<Vec<NodeDisk>, ApiError> {
    let failed = |why: &str| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "node_unreachable",
            format!("cannot read the disks of node {:?}: {why}", node.name),
        )
    };
    if node.spec.witness {
        return Err(ApiError::conflict(
            "node_unavailable",
            format!("node {:?} is a witness and has no Ceph disks", node.name),
        ));
    }
    if node.id == state.node {
        let host = state.ceph.as_ref().ok_or_else(|| {
            ApiError::conflict(
                "node_unavailable",
                format!("node {:?} cannot run Ceph", node.name),
            )
        })?;
        return local_disks(&state.cluster, node.id, host)
            .await
            .map_err(|e| failed(&e));
    }
    check_online(state, node.id)?;
    let members = state.cluster.members();
    let addr = members
        .addr(NodeId(node.id))
        .ok_or_else(|| failed("not a cluster member"))?;
    let peers = state
        .peers
        .as_ref()
        .ok_or_else(|| failed("no node-to-node connection"))?;
    let read = peers.node_disks(NodeId(node.id), addr, PEER_TIMEOUT);
    match tokio::time::timeout(PEER_TIMEOUT, read).await {
        Ok(Ok(Some(disks))) => Ok(disks),
        Ok(Ok(None)) => Err(ApiError::conflict(
            "cluster_upgrading",
            format!(
                "node {:?} does not support ceph setup yet; upgrade it first",
                node.name
            ),
        )),
        Ok(Err(status)) => Err(failed(status.message())),
        Err(_) => Err(failed("timed out")),
    }
}

/// Ceph 상태를 읽지 못한 까닭
#[derive(Clone)]
enum ReadError {
    /// 물은 mon 노드가 모두 이 RPC를 모른다(옛 노드).
    Upgrading(String),
    Failed(String),
}

/// mon 노드에서 Ceph 상태를 읽는다: 이 노드가 mon이면 직접, 아니면 온라인 mon 노드에 id 순으로 노드 사이 RPC로
/// 물어 첫 답.
async fn read_report(state: &AppState, ceph: &CephCluster) -> Result<CephReport, ReadError> {
    let mons = &ceph.status.mons;
    if mons.is_empty() {
        return Err(ReadError::Failed(
            "the Ceph cluster has no monitor yet".into(),
        ));
    }
    if let Some(host) = &state.ceph
        && mons.iter().any(|m| m.node == state.node)
    {
        return local_report(&state.cluster, state.node, host)
            .await
            .map_err(ReadError::Failed);
    }
    let mut nodes: Vec<Node> = Vec::new();
    for mon in mons {
        if let Some(node) = state
            .cluster
            .get::<NodeSpec>(mon.node)
            .map_err(|e| ReadError::Failed(e.to_string()))?
            && node.status.online
        {
            nodes.push(node);
        }
    }
    nodes.sort_by_key(|n| n.id);
    let mut last = "no monitor node is online".to_string();
    let mut upgrading = 0;
    let members = state.cluster.members();
    // 모든 mon 노드에 함께 묻고 먼저 온 답을 쓴다(닿지 않는 노드를 차례로 기다리지 않게).
    let mut reads: FuturesUnordered<_> = nodes
        .iter()
        .map(|node| {
            let addr = members.addr(NodeId(node.id)).map(str::to_string);
            async move {
                let (Some(addr), Some(peers)) = (addr, state.peers.as_ref()) else {
                    return (node, None);
                };
                let read = peers.ceph_status(NodeId(node.id), &addr, PEER_TIMEOUT);
                (node, Some(tokio::time::timeout(PEER_TIMEOUT, read).await))
            }
        })
        .collect();
    while let Some((node, result)) = reads.next().await {
        match result {
            None => last = format!("node {:?} is not reachable", node.name),
            Some(Ok(Ok(Some(report)))) => return Ok(report),
            Some(Ok(Ok(None))) => {
                upgrading += 1;
                last = format!(
                    "node {:?} does not support ceph setup yet; upgrade it first",
                    node.name
                );
            }
            Some(Ok(Err(status))) => last = format!("node {:?}: {}", node.name, status.message()),
            Some(Err(_)) => last = format!("node {:?}: timed out", node.name),
        }
    }
    if upgrading > 0 && upgrading == nodes.len() {
        return Err(ReadError::Upgrading(last));
    }
    Err(ReadError::Failed(last))
}

/// Ceph 상태(캐시를 거침): `refresh`가 아니고 마지막으로 읽어 본 지 `ceph_status_ttl`이 지나지 않았으면 그 결과를,
/// 아니면 새로 읽는다. 마지막 결과가 실패면 마지막 보고서를 `stale`로, 그것도 없으면 503 `ceph_unreachable`(옛
/// 노드뿐이면 409 `cluster_upgrading`)이다.
pub(crate) async fn status_view(
    state: &AppState,
    ceph: &CephCluster,
    refresh: bool,
) -> Result<CephStatusView, ApiError> {
    let mut cache = state.ceph_status.0.lock().await;
    let recent = cache
        .tried_at
        .is_some_and(|at| at.elapsed() < state.ceph_status_ttl);
    if refresh || !recent {
        let result = read_report(state, ceph).await;
        cache.tried_at = Some(Instant::now());
        match result {
            Ok(report) => {
                cache.report = Some(report);
                cache.error = None;
            }
            Err(e) => cache.error = Some(e),
        }
    }
    let error = match (&cache.error, &cache.report) {
        (None, Some(report)) => {
            let mut report = report.clone();
            fill_osd_nodes(&state.cluster, &mut report);
            return Ok(CephStatusView {
                report,
                stale: false,
                error: None,
            });
        }
        (Some(ReadError::Upgrading(e)), None) => {
            return Err(ApiError::conflict("cluster_upgrading", e.clone()));
        }
        (Some(ReadError::Upgrading(e) | ReadError::Failed(e)), _) => e.clone(),
        (None, None) => "the Ceph status was not read yet".to_string(),
    };
    match &cache.report {
        Some(report) => {
            let mut report = report.clone();
            fill_osd_nodes(&state.cluster, &mut report);
            Ok(CephStatusView {
                report,
                stale: true,
                error: Some(error),
            })
        }
        None => Err(status_unreachable(&error)),
    }
}

/// Orbivisor가 관리하는 Ceph 클러스터(키는 넣지 않는다). 끝나지 않은 Ceph Task의 id를 함께 보인다. 없으면 404다.
#[utoipa::path(get, path = "/ceph", tag = "ceph",
    responses((status = 200, body = CephView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_ceph(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<CephView>, ApiError> {
    state.authorize(&principal, Action::Read, Kind::Ceph)?;
    let mut ceph = require_ceph(&state.cluster)?;
    ceph.status.wide = crate::ceph_fs::still_wide(&state.cluster, ceph.status.wide)?;
    let tasks = unfinished(&state.cluster, ceph.id)?
        .into_iter()
        .map(|t| t.id)
        .collect();
    Ok(Json(CephView::new(&ceph, managed_conf(&state), tasks)))
}

/// Ceph를 세운다: 키·fsid를 만들고 `Ceph` 리소스(`bootstrapping`)와 노드 `node`의 `ceph-init` Task(202)를 만든다.
/// 그 노드가 Ceph 꾸러미를 설치하고 첫 mon·mgr을 세운다. `public_network`가 없으면 노드 주소가 든 인터페이스의
/// 망이다. 부트스트랩이 실패했으면 같은 노드로 다시 부르면 새 Task만 만들어 이어서 한다. 노드가 없거나 위트니스·망
/// 문법·망 안 주소가 없으면 400, 오프라인이면 409 `node_offline`, 옛 노드가 남았으면 409 `cluster_upgrading`,
/// 이미 있으면(다른 노드에서 세우는 중 포함) 409 `ceph_exists`, 부트스트랩 Task가 끝나지 않았으면 409 `ceph_busy`.
#[utoipa::path(post, path = "/ceph", tag = "ceph",
    request_body = CephInitRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn init_ceph(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CephInitRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    let node = daemon_node(&state, &req.node)?;
    require_feature(&state.cluster, CEPH_SETUP)?;
    if let Some(ceph) = find_ceph(&state.cluster)? {
        return retry_init(&state, &audit, &req, &node, &ceph).await;
    }
    let public_network = match &req.public_network {
        Some(s) => parse_cidr("public_network", s)?,
        None => default_public_network(&node).ok_or_else(|| {
            ApiError::bad_request(format!(
                "give public_network: cannot tell the network of node {:?} from its address {:?}",
                node.name, node.spec.address
            ))
        })?,
    };
    let cluster_network = req
        .cluster_network
        .as_deref()
        .map(|s| parse_cidr("cluster_network", s))
        .transpose()?;
    check_mon_addr(&node, &public_network)?;
    let mut ceph: CephCluster = Resource::new(
        CEPH_NAME,
        CephSpec {
            fsid: Uuid::new_v4(),
            public_network,
            cluster_network,
            keys: CephKeys {
                mon: new_key(),
                admin: new_key(),
                bootstrap_osd: new_key(),
                client: new_key(),
                ..Default::default()
            },
            s3: None,
        },
    );
    // 부트스트랩 Task의 자리도 함께 잡는다(리소스 만들기는 한 요청만 성공한다).
    let mut task: Task = Resource::new(
        "",
        TaskSpec {
            op: TaskOp::CephInit,
            target: ceph.id,
            node: node.id,
        },
    );
    task.name = task.id.to_string();
    ceph.status = CephStatus {
        init_node: Some(node.id),
        pending: Some(CephPending {
            op: TaskOp::CephInit,
            node: node.id,
            task: task.id,
        }),
        ..CephStatus::default()
    };
    match state.cluster.create(&ceph).await {
        Ok(_) => {}
        Err(orbivisor_cluster::ClusterError::Rejected(Rejection::NameTaken { .. })) => {
            return Err(ApiError::conflict(
                "ceph_exists",
                "a Ceph cluster is already set up",
            ));
        }
        Err(e) => return Err(e.into()),
    }
    audit.detail(format!(
        "ceph init on {} (public {public_network})",
        node.name
    ));
    crate::tasks::label_task(&state.cluster, &mut task);
    match state.cluster.create(&task).await {
        Ok(revision) => task.revision = revision,
        Err(e) => {
            release_pending(&state.cluster, task.id).await;
            return Err(e.into());
        }
    }
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 이미 있는 `Ceph` 리소스에 `POST /ceph`: 같은 노드에서 세우는 중(실패 뒤)이면 새 `ceph-init` Task만 만든다. 부트스트랩
/// 노드가 지워졌거나 꺼져 있고 아직 mon이 하나도 서지 않았으면 이 노드로 옮겨 다시 한다(같은 fsid·키).
async fn retry_init(
    state: &AppState,
    audit: &AuditNote,
    req: &CephInitRequest,
    node: &Node,
    ceph: &CephCluster,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    // 망은 만든 뒤 바뀌지 않는다.
    let given = [
        (
            "public_network",
            &req.public_network,
            Some(ceph.spec.public_network),
        ),
        (
            "cluster_network",
            &req.cluster_network,
            ceph.spec.cluster_network,
        ),
    ];
    for (field, given, have) in given {
        if let Some(s) = given
            && Some(parse_cidr(field, s)?) != have
        {
            return Err(ApiError::conflict(
                "ceph_exists",
                format!(
                    "the Ceph cluster being set up uses {field} {}; retry without {field}",
                    have.map_or_else(|| "none".to_string(), |c| c.to_string())
                ),
            ));
        }
    }
    let check = |ceph: &CephCluster| -> Result<(), ApiError> {
        // 준비된 클러스터는 mon을 모두 잃었어도 다시 세우지 않는다(남은 OSD의 데이터가 그 mon에 묶여 있다).
        if ceph.status.phase == CephPhase::Ready && ceph.status.mons.is_empty() {
            return Err(ApiError::conflict(
                "ceph_exists",
                format!(
                    "the Ceph cluster (fsid {}) is set up but Orbivisor knows none of its monitors; \
                     Orbivisor does not set it up again — recover a monitor by hand, or remove the \
                     Ceph record from the cluster state (Raft) by hand before a new ceph init",
                    ceph.spec.fsid
                ),
            ));
        }
        if ceph.status.phase == CephPhase::Ready {
            return Err(ApiError::conflict(
                "ceph_exists",
                format!("a Ceph cluster is already set up (fsid {})", ceph.spec.fsid),
            ));
        }
        let abandoned = moved_init(state, ceph, node)?;
        check_busy(&state.cluster, ceph, abandoned)
    };
    check(ceph)?;
    let moved = match moved_init(state, ceph, node)? {
        Some(old) => format!(
            ", moved from {}",
            crate::backups::node_name(state, old).unwrap_or_else(|_| old.to_string())
        ),
        None => String::new(),
    };
    audit.detail(format!(
        "ceph init on {} (public {}, retry{moved})",
        node.name, ceph.spec.public_network
    ));
    let old = moved_init(state, ceph, node)?;
    let task = create_exclusive(state, TaskOp::CephInit, node.id, check, |s| {
        s.init_node = Some(node.id)
    })
    .await?;
    if let Some(old) = old {
        abandon_tasks(&state.cluster, ceph.id, old, &node.name).await?;
    }
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 부트스트랩을 노드 `old`에서 `to`로 옮겼으면 `old`의 끝나지 않은 Ceph Task를 실패로 끝낸다(리비전 확인 쓰기 — 옛
/// 노드가 돌아와도 실행기가 `pending`이 아닌 Task를 시작하지 않는다). 이미 돌고 있던 Task는 부트스트랩 Task가
/// 스스로 멈춘다.
async fn abandon_tasks(cluster: &Cluster, ceph: Uuid, old: Uuid, to: &str) -> Result<(), ApiError> {
    let error = format!("the Ceph bootstrap was moved to node {to:?}");
    loop {
        let tasks: Vec<Task> = unfinished(cluster, ceph)?
            .into_iter()
            .filter(|t| t.spec.node == old)
            .collect();
        let Some(t) = tasks.first() else {
            return Ok(());
        };
        let failed = TaskStatus::finished(
            orbivisor_types::task::TaskState::Failed,
            Some(error.clone()),
            Some(&t.status),
        );
        match cluster
            .update_status_checked::<TaskSpec>(t.id, t.revision, &failed)
            .await
        {
            Ok(_) | Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {}
            Err(ClusterError::Rejected(Rejection::NotFound { .. })) => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// 부트스트랩을 다른 노드 `node`에서 다시 하려 하면: 옛 부트스트랩 노드가 지워졌거나 꺼져 있고 아직 mon이 없으면 그
/// 노드(의 버려진 Task)를 돌려주고 옮기게 한다. 아니면 409 `ceph_exists`(그 노드에서 다시 하라).
fn moved_init(state: &AppState, ceph: &CephCluster, node: &Node) -> Result<Option<Uuid>, ApiError> {
    let Some(init) = ceph.status.init_node.filter(|init| *init != node.id) else {
        return Ok(None);
    };
    let other = state.cluster.get::<NodeSpec>(init)?;
    if ceph.status.mons.is_empty() && other.as_ref().is_none_or(|n| !n.status.online) {
        return Ok(Some(init));
    }
    let name = other.map_or_else(|| init.to_string(), |n| n.name);
    Err(ApiError::conflict(
        "ceph_exists",
        format!("Ceph is being set up on node {name:?}; retry there"),
    ))
}

/// 노드 `node`에 mon을 더하는 `ceph-mon-add` Task(202). mon은 5개까지(409 `ceph_limit`)이고 홀수(3·5)가 정족수를
/// 가장 잘 지킨다. 부트스트랩 전이면 409 `ceph_not_ready`, 다른 mon·mgr Task가 끝나지 않았으면 409 `ceph_busy`,
/// 그 노드에 이미 mon이 있으면 409 `ceph_exists`, 노드가 없거나 위트니스·망 안 주소가 없으면 400.
#[utoipa::path(post, path = "/ceph/mons", tag = "ceph",
    request_body = CephNodeRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn add_mon(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CephNodeRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    let ceph = require_ceph(&state.cluster)?;
    let node = daemon_node(&state, &req.node)?;
    require_feature(&state.cluster, CEPH_SETUP)?;
    let check = |ceph: &CephCluster| -> Result<(), ApiError> {
        require_ready(ceph)?;
        if ceph.status.mons.iter().any(|m| m.node == node.id) {
            return Err(ApiError::conflict(
                "ceph_exists",
                format!("node {:?} already runs a monitor", node.name),
            ));
        }
        // 더하는 중인 mon도 센다.
        let adding = match &ceph.status.pending {
            Some(p)
                if p.op == TaskOp::CephMonAdd
                    && !ceph.status.mons.iter().any(|m| m.node == p.node)
                    && pending_running(&state.cluster, p)? =>
            {
                1
            }
            _ => 0,
        };
        if ceph.status.mons.len() + adding >= MAX_MONS {
            return Err(ApiError::conflict(
                "ceph_limit",
                format!("a Ceph cluster here can have at most {MAX_MONS} monitors"),
            ));
        }
        check_busy(&state.cluster, ceph, None)?;
        check_mon_addr(&node, &ceph.spec.public_network)
    };
    check(&ceph)?;
    check_monmap(&state, &ceph, &node).await?;
    audit.detail(format!("ceph mon add {}", node.name));
    let task = create_exclusive(&state, TaskOp::CephMonAdd, node.id, check, |_| {}).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// mon을 더하기 전에 Ceph의 monmap이 Raft와 맞는지 본다. Orbivisor가 모르는 mon(앞서 실패한 더하기가 남긴 것 등 —
/// 더하려는 이 노드의 것은 다시 하기라 괜찮다)이나 정족수 밖의 mon이 있으면 새 mon이 정족수를 잃게 할 수 있으므로
/// 409 `ceph_busy`로 거절하고 손으로 치우는 명령을 알린다. 상태를 지금 읽지 못하면 503 `ceph_unreachable`.
async fn check_monmap(state: &AppState, ceph: &CephCluster, node: &Node) -> Result<(), ApiError> {
    let view = status_view(state, ceph, true).await?;
    if view.stale {
        return Err(status_unreachable(&view.error.unwrap_or_default()));
    }
    for mon in view.report.mons.iter().filter(|m| m.name != node.name) {
        let why = if !ceph.status.mons.iter().any(|m| m.name == mon.name) {
            "is in the Ceph monitor map but not in Orbivisor"
        } else if !mon.in_quorum {
            "is out of quorum"
        } else {
            continue;
        };
        return Err(ApiError::conflict(
            "ceph_busy",
            format!(
                "monitor {} {why}; bring it back or remove it by hand with: ceph mon remove {}",
                mon.name, mon.name
            ),
        ));
    }
    Ok(())
}

/// 노드 `node`에 (대기) mgr을 더하는 `ceph-mgr-add` Task(202). 오류는 mon 더하기와 같다(상한은 없다 — 노드마다
/// 하나).
#[utoipa::path(post, path = "/ceph/mgrs", tag = "ceph",
    request_body = CephNodeRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn add_mgr(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CephNodeRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    let ceph = require_ceph(&state.cluster)?;
    let node = daemon_node(&state, &req.node)?;
    require_feature(&state.cluster, CEPH_SETUP)?;
    let check = |ceph: &CephCluster| -> Result<(), ApiError> {
        require_ready(ceph)?;
        check_busy(&state.cluster, ceph, None)?;
        if ceph.status.mgrs.contains(&node.id) {
            return Err(ApiError::conflict(
                "ceph_exists",
                format!("node {:?} already runs a manager", node.name),
            ));
        }
        Ok(())
    };
    check(&ceph)?;
    audit.detail(format!("ceph mgr add {}", node.name));
    let task = create_exclusive(&state, TaskOp::CephMgrAdd, node.id, check, |_| {}).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 노드 `node`의 디스크 `device`(`/dev/sdb`나 by-id 경로)에 OSD를 만드는 `ceph-osd-add` Task(202). 먼저 그 노드의
/// 디스크 목록으로 확인한다: 그런 디스크가 없으면 400, 쓰는 중이면 409 `disk_in_use`, 비지 않았는데 `wipe`가
/// 아니면 409 `disk_not_empty`. Task에는 by-id 경로가 있으면 그것을 적는다(재부팅으로 이름이 바뀌어도 같은 디스크).
/// 부트스트랩 전이면 409 `ceph_not_ready`.
#[utoipa::path(post, path = "/ceph/osds", tag = "ceph",
    request_body = CephOsdRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn add_osd(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CephOsdRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    let ceph = require_ceph(&state.cluster)?;
    let node = daemon_node(&state, &req.node)?;
    require_feature(&state.cluster, CEPH_SETUP)?;
    require_ready(&ceph)?;
    let disk = check_new_disk(&state, &node, &req.device, req.wipe).await?;
    audit.detail(format!(
        "ceph osd add {} {}{}",
        node.name,
        disk.path,
        if req.wipe { " (wipe)" } else { "" }
    ));
    let device = disk.by_id.unwrap_or(disk.path);
    let op = TaskOp::CephOsdAdd {
        device,
        wipe: req.wipe,
    };
    let task = create_task(&state.cluster, op, ceph.id, node.id).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// Ceph 풀 이름 `pool`(이레이저 코딩의 데이터 풀)이 맞는 이름이고 다른 Orbivisor 풀이 쓰지 않는지(계획 130-4)
pub(crate) fn check_ceph_pool_free(cluster: &Cluster, pool: &str) -> Result<(), ApiError> {
    if !orbivisor_types::storage::valid_ceph_name(pool) {
        return Err(ApiError::bad_request(format!(
            "the data pool name {pool:?} is not a valid Ceph pool name; choose a shorter Ceph pool name"
        )));
    }
    let (_, pools) = cluster.list::<StoragePoolSpec>()?;
    if let Some(other) = pools
        .iter()
        .find(|p| matches!(&p.spec.backend, PoolBackend::Rbd { pool: used, .. } if used == pool))
    {
        return Err(ApiError::conflict(
            "pool_exists",
            format!(
                "storage pool {:?} already uses the Ceph pool {pool}; choose another Ceph pool name",
                other.name
            ),
        ));
    }
    Ok(())
}

/// 정책 `p`로 만들 풀의 복제 수: 준 값(`size`)이 자리 수에 맞는지 보고, 없으면 min(3, 자리 수)다. 자리가 하나면 `size` 1을 적어야
/// 한다(400). OSD가 없으면 409 `ceph_not_ready`.
pub(crate) fn replica_size(
    report: &CephReport,
    p: &CephPoolPolicy,
    size: Option<u8>,
) -> Result<u8, ApiError> {
    if let Some(size) = size
        && !(1..=3).contains(&size)
    {
        return Err(ApiError::bad_request("size must be 1, 2 or 3"));
    }
    // 사본(조각)을 나눠 둘 수 있는 곳: 장치 종류가 맞는 up OSD의 호스트 수(장애 영역 osd면 OSD 수)
    let units =
        crate::ceph_pools::places(&report.osds, p.device_class.as_deref(), p.failure_domain);
    let unit = crate::ceph_pools::unit_name(p.failure_domain);
    if units == 0 {
        return Err(not_ready(match &p.device_class {
            Some(c) => format!("no OSD of device class {c} is up; add one first"),
            None => "add OSDs first".into(),
        }));
    }
    if let Some(CephEc { k, m }) = p.ec
        && u32::from(k + m) > units
    {
        return Err(ApiError::bad_request(format!(
            "erasure coding {k}+{m} needs OSDs on at least {} {unit} (now {units})",
            k + m
        )));
    }
    Ok(match (size, units) {
        // 이레이저 코딩의 메타 풀은 늘 min(3, 자리 수)
        (None, u) if p.ec.is_some() => u.min(3) as u8,
        (None, 1) => {
            let one = match p.failure_domain {
                CephFailureDomain::Host => "only one host has OSDs".to_string(),
                CephFailureDomain::Osd => "only one OSD is up".to_string(),
                other => format!("only one {} has OSDs", other.crush_type()),
            };
            return Err(ApiError::bad_request(format!(
                "{one}; pass size 1 to keep a single copy (no redundancy)"
            )));
        }
        (None, u) => u.min(3) as u8,
        (Some(s), u) if u32::from(s) > u => {
            return Err(ApiError::bad_request(format!(
                "size {s} needs OSDs on at least {s} {unit} (now {u})"
            )));
        }
        (Some(s), _) => s,
    })
}

/// Ceph 풀을 만들어 Orbivisor RBD 풀 `name`(사용자 `orbivisor`, 관리 conf)으로 등록하는 `ceph-pool-create` Task(202,
/// 온라인 mon 노드 가운데 id가 가장 작은 노드에서 돈다). `pool`이 없으면 Ceph 풀 이름은 `name`, `size`가 없으면
/// min(3, OSD가 up인 호스트 수)다(호스트가 하나면 size 1을 적어야 한다). size는 1~3이고 호스트 수보다 클 수
/// 없다(400). 이름이 잘못됐으면 400, 이미 있는 풀 이름이면 409 `pool_exists`, 부트스트랩 전이거나 OSD가 없으면
/// 409 `ceph_not_ready`, Ceph 상태를 읽지 못하면 503 `ceph_unreachable`.
#[utoipa::path(post, path = "/ceph/pools", tag = "ceph",
    request_body = CephPoolRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn create_ceph_pool(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CephPoolRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    // Ceph 쓰기(`cluster.admin`)는 루트의 풀 설정(`storage.config`)을 품는다. 풀은 루트에 만든다.
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    // 옛 노드는 정책을 버리므로 판 확인이 먼저다(Ceph가 없어도 409 `cluster_upgrading`).
    if req.policy.as_ref().is_some_and(|p| !p.is_default()) {
        require_feature(&state.cluster, CEPH_POOL_POLICY)?;
    }
    // 랙·줄·방 장애 영역(계획 131-2)
    if req
        .policy
        .as_ref()
        .is_some_and(|p| p.failure_domain.is_topology())
    {
        require_feature(&state.cluster, orbivisor_types::node::CEPH_CRUSH_TOPOLOGY)?;
    }
    let ceph = require_ceph(&state.cluster)?;
    require_feature(&state.cluster, CEPH_SETUP)?;
    require_ready(&ceph)?;
    check_name(&req.name)?;
    let pool = req.pool.clone().unwrap_or_else(|| req.name.clone());
    let mut spec = StoragePoolSpec {
        backend: PoolBackend::Rbd {
            pool: pool.clone(),
            namespace: None,
            user: Some(client_id(ceph.spec.keys.client_gen)),
            conf: Some(managed_conf(&state)),
        },
        nodes: Vec::new(),
        shared: true,
        backups: false,
        folder: None,
        backup_lock_days: None,
        wipe_on_delete: Default::default(),
    };
    check_pool_spec(&state.cluster, &mut spec, true)?;
    // 파일 시스템을 만들거나 S3를 켜고 끄는 동안은 RBD 키의 권한을 바꾸고 있다(계획 194·195 — 새 풀이 빠지지 않게).
    if let Some(t) = unfinished(&state.cluster, ceph.id)?
        .iter()
        .find(|t| t.spec.op.changes_rbd_caps())
    {
        return Err(busy(&state.cluster, t.id, t.spec.node)?);
    }
    // 이미 등록된 Ceph 풀(어느 conf로든)은 다시 만들지 않는다 — 이어서 하기가 쓰는 풀의 복제 수를 바꾸지 않게.
    let (_, pools) = state.cluster.list::<StoragePoolSpec>()?;
    if let Some(other) = pools
        .iter()
        .find(|p| matches!(&p.spec.backend, PoolBackend::Rbd { pool: used, .. } if *used == pool))
    {
        return Err(ApiError::conflict(
            "pool_exists",
            format!(
                "storage pool {:?} already uses the Ceph pool {pool}; choose another Ceph pool name",
                other.name
            ),
        ));
    }
    if state
        .cluster
        .get_by_name::<StoragePoolSpec>(&req.name)?
        .is_some()
    {
        return Err(ApiError::conflict(
            "pool_exists",
            Rejection::NameTaken {
                kind: StoragePoolSpec::KIND,
                name: req.name.clone(),
            }
            .to_string(),
        ));
    }
    if let Some(size) = req.size
        && !(1..=3).contains(&size)
    {
        return Err(ApiError::bad_request("size must be 1, 2 or 3"));
    }
    // 저장 정책(계획 130-4). 기본 정책은 정책 없음과 같다(옛 노드도 푼다).
    let policy = req.policy.clone().filter(|p| !p.is_default());
    if let Some(p) = &policy {
        p.validate().map_err(ApiError::bad_request)?;
        if p.ec.is_some() && req.size.is_some() {
            return Err(ApiError::bad_request(
                "size is for replicated pools; an erasure-coded pool keeps k+m pieces",
            ));
        }
    }
    let data = policy
        .as_ref()
        .and_then(|p| p.ec)
        .map(|_| orbivisor_driver::ceph::policy::data_pool(&pool));
    if let Some(data) = &data {
        check_ceph_pool_free(&state.cluster, data)?;
    }
    let view = status_view(&state, &ceph, false).await?;
    if view.stale {
        return Err(status_unreachable(&view.error.unwrap_or_default()));
    }
    let defaults = CephPoolPolicy::default();
    let p = policy.as_ref().unwrap_or(&defaults);
    let size = replica_size(&view.report, p, req.size)?;
    let node = pool_node(&state, &ceph)?;
    let mut detail = format!("ceph pool create {} size {size}", req.name);
    if let Some(p) = &policy {
        if let Some(CephEc { k, m }) = p.ec {
            detail.push_str(&format!(" ec {k}+{m}"));
        }
        if let Some(c) = &p.device_class {
            detail.push_str(&format!(" class {c}"));
        }
        if !p.failure_domain.is_host() {
            detail.push_str(&format!(" domain {}", p.failure_domain.crush_type()));
        }
    }
    audit.detail(detail);
    let op = TaskOp::CephPoolCreate {
        name: req.name,
        pool,
        size,
        policy,
    };
    let task = create_task(&state.cluster, op, ceph.id, node).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// OSD마다 그 OSD가 있는 Orbivisor 노드 이름을 채운다(계획 130): CRUSH 호스트 이름이 노드 이름이면 그 노드, 아니면 OSD의
/// public 주소를 가진 노드.
pub(crate) fn fill_osd_nodes(cluster: &Cluster, report: &mut CephReport) {
    let Ok((_, nodes)) = cluster.list::<NodeSpec>() else {
        return;
    };
    for osd in &mut report.osds {
        osd.node = osd_node_of(&nodes, &osd.host, osd.addr).map(|n| n.name.clone());
    }
}

/// CRUSH 호스트 `host`(주소 `addr`)의 Orbivisor 노드
pub(crate) fn osd_node_of<'a>(
    nodes: &'a [Node],
    host: &str,
    addr: Option<std::net::IpAddr>,
) -> Option<&'a Node> {
    let by_name = nodes.iter().find(|n| !host.is_empty() && n.name == host);
    // 주소는 그 IP를 가진 노드가 하나뿐일 때만 믿는다(같은 사설 브리지 주소를 여러 노드가 가질 수 있다).
    let by_ip = addr.and_then(|ip| {
        let mut owners = nodes.iter().filter(|n| node_has_ip(n, ip));
        let first = owners.next()?;
        owners.next().is_none().then_some(first)
    });
    match (by_name, by_ip) {
        // 이름과 주소가 다른 노드를 가리키면 어느 쪽도 믿지 않는다(엉뚱한 노드의 디스크를 건드리지 않게).
        (Some(a), Some(b)) if a.id != b.id => None,
        (a, b) => a.or(b),
    }
}

/// Ceph 관리 일 `op`를 mon 노드에서 한다(계획 130): 이 노드(`me`)가 mon이고 Ceph 단계가 있으면 직접, 아니면 온라인 mon
/// 노드에 id 순으로 노드 사이 RPC `CephAdmin`으로 부탁해 첫 답을 쓴다(닿지 않는 노드는 건너뛴다).
pub(crate) async fn run_admin(
    cluster: &Cluster,
    me: Uuid,
    host: Option<&CephHost>,
    peers: Option<&orbivisor_peer::Peers>,
    ceph: &CephCluster,
    op: &CephAdminOp,
) -> Result<CephAdminReply, String> {
    let mons = &ceph.status.mons;
    if let Some(host) = host
        && mons.iter().any(|m| m.node == me)
    {
        return host.admin(op).await.map_err(|e| e.to_string());
    }
    let mut nodes: Vec<Node> = Vec::new();
    for mon in mons {
        if let Some(node) = cluster
            .get::<NodeSpec>(mon.node)
            .map_err(|e| e.to_string())?
            && node.status.online
        {
            nodes.push(node);
        }
    }
    nodes.sort_by_key(|n| n.id);
    let peers = peers.ok_or("no node-to-node connection")?;
    let members = cluster.members();
    let mut last = "no monitor node is online".to_string();
    for node in nodes {
        let Some(addr) = members.addr(NodeId(node.id)) else {
            last = format!("node {:?} is not reachable", node.name);
            continue;
        };
        // 객체 게이트웨이의 관리 명령은 zone을 읽고 시작해 더 걸린다.
        let limit = if op.is_s3() { S3_TIMEOUT } else { PEER_TIMEOUT };
        match peers.ceph_admin(NodeId(node.id), addr, op, limit).await {
            Ok(Some(reply)) => return Ok(reply),
            Ok(None) => {
                last = format!(
                    "node {:?} does not support Ceph lifecycle operations yet; upgrade it first",
                    node.name
                )
            }
            // 명령이 실패했으면(답이 있음) 다른 mon에 다시 묻지 않는다. 그 노드가 아직 mon이 아니라고 보면(Raft를 늦게
            // 본 노드) 다음 mon에 묻는다.
            Err(status)
                if status.code() == tonic::Code::FailedPrecondition
                    && !status.message().contains("runs no Ceph monitor") =>
            {
                return Err(status.message().to_string());
            }
            Err(status) => last = format!("node {:?}: {}", node.name, status.message()),
        }
    }
    Err(last)
}

/// 이 API에 함께 온 OSD 빼기·바꾸기가 둘 다 확인을 지나 같은 OSD의 Task 둘을 만들지 않게 한다(다른 노드의 API로 함께 온
/// 요청은 Ceph의 `safe-to-destroy`가 데이터를 지킨다).
static OSD_REQUESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 이 클러스터의 OSD `id`(지금 읽은 상태에서)와 그 노드. 없으면 404, 노드를 모르면 409 `ceph_unknown_host`, 꺼졌으면 409
/// `node_offline`. 이 OSD의 Ceph Task가 끝나지 않았으면 409 `ceph_busy`.
async fn osd_and_node(
    state: &AppState,
    ceph: &CephCluster,
    id: u32,
) -> Result<(CephReport, Node), ApiError> {
    let view = status_view(state, ceph, true).await?;
    if view.stale {
        return Err(status_unreachable(&view.error.unwrap_or_default()));
    }
    let report = view.report;
    let osd = report
        .osds
        .iter()
        .find(|o| o.id == id)
        .ok_or_else(|| ApiError::not_found(format!("osd.{id} not found")))?;
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    let node = osd_node_of(&nodes, &osd.host, osd.addr)
        .cloned()
        .ok_or_else(|| {
            ApiError::conflict(
                "ceph_unknown_host",
                format!(
                    "osd.{id} is on host {:?}, which is not an Orbivisor node; remove it by hand",
                    osd.host
                ),
            )
        })?;
    check_online(state, node.id)?;
    if let Some(t) = unfinished(&state.cluster, ceph.id)?.into_iter().find(|t| {
        matches!(&t.spec.op, TaskOp::CephOsdRemove { id: x, .. } | TaskOp::CephOsdReplace { id: x, .. } if *x == id)
    }) {
        return Err(busy(&state.cluster, t.id, t.spec.node)?);
    }
    Ok((report, node))
}

/// OSD `id`를 빼면(destroy·purge) 사본을 다시 둘 곳이 없는 풀이 있으면 409 `ceph_not_safe`: 그 OSD가 호스트의 마지막
/// up OSD이고 남는 호스트 수가 어느 풀의 복제 수보다 적다(복제가 영영 모자라 데이터가 옮겨지지 않는다).
fn check_osd_removable(report: &CephReport, id: u32) -> Result<(), ApiError> {
    let Some(osd) = report.osds.iter().find(|o| o.id == id) else {
        return Ok(());
    };
    let last_on_host = !report
        .osds
        .iter()
        .any(|o| o.id != id && o.host == osd.host && o.up && o.in_);
    if !last_on_host {
        return Ok(());
    }
    let hosts: std::collections::BTreeSet<&str> = report
        .osds
        .iter()
        .filter(|o| o.id != id && o.up && o.in_)
        .map(|o| o.host.as_str())
        .collect();
    if let Some(pool) = report
        .pools
        .iter()
        .filter(|p| p.size.is_some_and(|s| s as usize > hosts.len()))
        .max_by_key(|p| p.size)
    {
        return Err(ApiError::conflict(
            "ceph_not_safe",
            format!(
                "osd.{id} is the last OSD on host {:?}; without it {} host(s) hold OSDs but pool {} \
                 keeps {} copies on different hosts — add OSDs on another host first",
                osd.host,
                hosts.len(),
                pool.name,
                pool.size.unwrap_or_default()
            ),
        ));
    }
    Ok(())
}

/// OSD `id`를 빼는 `ceph-osd-remove` Task(202, 그 OSD의 노드에서 돈다, 계획 130-2): out → 데이터가 옮겨질 때까지 기다림
/// (`safe-to-destroy`) → 유닛 멈춤 → purge → `zap`이면 디스크 지우기. 없는 OSD는 404, 빼면 사본을 둘 곳이 없으면 409
/// `ceph_not_safe`, 노드가 꺼졌으면 409 `node_offline`, 섞인 판이면 409 `cluster_upgrading`.
#[utoipa::path(post, path = "/ceph/osds/{id}/remove", tag = "ceph",
    params(("id" = u32, Path, description = "OSD id")),
    request_body = CephOsdRemoveRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn remove_osd(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(id): Path<u32>,
    Json(req): Json<CephOsdRemoveRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    require_feature(&state.cluster, CEPH_LIFECYCLE)?;
    let ceph = require_ceph(&state.cluster)?;
    require_ready(&ceph)?;
    let _guard = OSD_REQUESTS.lock().await;
    let (report, node) = osd_and_node(&state, &ceph, id).await?;
    check_osd_removable(&report, id)?;
    audit.detail(format!(
        "ceph osd remove {id} on {}{}",
        node.name,
        if req.zap { " (zap)" } else { "" }
    ));
    let op = TaskOp::CephOsdRemove { id, zap: req.zap };
    let task = create_task(&state.cluster, op, ceph.id, node.id).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// OSD `id`의 디스크를 바꾸는 `ceph-osd-replace` Task(202, 계획 130-2): 빼기(destroy — id·CRUSH 자리 유지)와 옛 디스크 지우기
/// 뒤 같은 노드의 새 디스크 `device`에 같은 id로 다시 만든다. 새 디스크는 OSD 더하기와 같은 규칙(없으면 400, 쓰는 중 409
/// `disk_in_use`, 비었는데 `wipe`가 아니면 409 `disk_not_empty`). 오류는 빼기와 같다.
#[utoipa::path(post, path = "/ceph/osds/{id}/replace", tag = "ceph",
    params(("id" = u32, Path, description = "OSD id")),
    request_body = CephOsdReplaceRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn replace_osd(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(id): Path<u32>,
    Json(req): Json<CephOsdReplaceRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    require_feature(&state.cluster, CEPH_LIFECYCLE)?;
    let ceph = require_ceph(&state.cluster)?;
    require_ready(&ceph)?;
    let _guard = OSD_REQUESTS.lock().await;
    let (_, node) = osd_and_node(&state, &ceph, id).await?;
    let disk = check_new_disk(&state, &node, &req.device, req.wipe).await?;
    audit.detail(format!(
        "ceph osd replace {id} on {} with {}{}",
        node.name,
        disk.path,
        if req.wipe { " (wipe)" } else { "" }
    ));
    let op = TaskOp::CephOsdReplace {
        id,
        device: disk.by_id.unwrap_or(disk.path),
        wipe: req.wipe,
    };
    let task = create_task(&state.cluster, op, ceph.id, node.id).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 새 OSD 디스크 확인(더하기·바꾸기): 노드의 디스크 목록에 있고(400) 쓰는 중이 아니고(409 `disk_in_use`) 비었거나 `wipe`다
/// (409 `disk_not_empty`).
async fn check_new_disk(
    state: &AppState,
    node: &Node,
    device: &str,
    wipe: bool,
) -> Result<NodeDisk, ApiError> {
    let disks = read_disks(state, node).await?;
    let disk = disks
        .into_iter()
        .find(|d| d.path == device || d.by_id.as_deref() == Some(device))
        .ok_or_else(|| {
            ApiError::bad_request(format!("node {:?} has no disk {:?}", node.name, device))
        })?;
    match &disk.state {
        DiskState::Available => {}
        DiskState::InUse { reason } => {
            return Err(ApiError::conflict(
                "disk_in_use",
                format!("{} cannot hold an OSD: {reason}", disk.path),
            ));
        }
        DiskState::Wipeable { reasons } if !wipe => {
            return Err(ApiError::conflict(
                "disk_not_empty",
                format!(
                    "{} is not empty ({}); pass wipe to erase it",
                    disk.path,
                    reasons.join(", ")
                ),
            ));
        }
        DiskState::Wipeable { .. } => {}
    }
    Ok(disk)
}

/// 노드 `key`의 mon을 빼는 `ceph-mon-remove` Task(202, 그 노드에서 돈다, 계획 130-2). 마지막 mon은 409 `ceph_limit`, 셋
/// 이상에서 셋 아래로 줄이면 `force` 없이는 409 `ceph_limit`, 남는 mon이 모두 정족수에 들지 않으면(빼면 정족수를 잃음) 409
/// `ceph_not_safe`. mon·mgr Task는 한 번에 하나(409 `ceph_busy`). 노드에 mon이 없으면 404.
#[utoipa::path(delete, path = "/ceph/mons/{node}", tag = "ceph",
    params(("node" = String, Path, description = "node id or name"), CephRemoveQuery),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn remove_mon(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Query(q): Query<CephRemoveQuery>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    require_feature(&state.cluster, CEPH_LIFECYCLE)?;
    let ceph = require_ceph(&state.cluster)?;
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    check_online(&state, node.id)?;
    let check = |ceph: &CephCluster| -> Result<(), ApiError> {
        require_ready(ceph)?;
        let mons = &ceph.status.mons;
        if !mons.iter().any(|m| m.node == node.id) {
            return Err(ApiError::not_found(format!(
                "node {:?} runs no monitor",
                node.name
            )));
        }
        if mons.len() == 1 {
            return Err(ApiError::conflict(
                "ceph_limit",
                "this is the last monitor; Orbivisor does not remove it",
            ));
        }
        if mons.len() >= 3 && mons.len() - 1 < 3 && !q.force {
            return Err(ApiError::conflict(
                "ceph_limit",
                format!(
                    "removing it leaves {} monitors, which cannot survive losing one; pass force to \
                     remove it anyway",
                    mons.len() - 1
                ),
            ));
        }
        check_busy(&state.cluster, ceph, None)
    };
    check(&ceph)?;
    // 남는 mon이 모두 정족수에 들어야 한다(빠진 mon과 함께 정족수가 깨지지 않게).
    let view = status_view(&state, &ceph, true).await?;
    if view.stale {
        return Err(status_unreachable(&view.error.unwrap_or_default()));
    }
    if let Some(out) = view
        .report
        .mons
        .iter()
        .find(|m| m.name != node.name && !m.in_quorum)
    {
        return Err(ApiError::conflict(
            "ceph_not_safe",
            format!(
                "monitor {} is out of quorum; removing {} could lose the quorum — bring {} back first",
                out.name, node.name, out.name
            ),
        ));
    }
    audit.detail(format!(
        "ceph mon remove {}{}",
        node.name,
        if q.force { " (force)" } else { "" }
    ));
    let task = create_exclusive(&state, TaskOp::CephMonRemove, node.id, check, |_| {}).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 노드 `key`의 mgr을 빼는 `ceph-mgr-remove` Task(202, 계획 130-2). 마지막 mgr은 `force` 없이는 409 `ceph_limit`(mgr이
/// 없으면 상태·지표가 멈춘다). 노드에 mgr이 없으면 404. mon·mgr Task는 한 번에 하나(409 `ceph_busy`).
#[utoipa::path(delete, path = "/ceph/mgrs/{node}", tag = "ceph",
    params(("node" = String, Path, description = "node id or name"), CephRemoveQuery),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn remove_mgr(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Query(q): Query<CephRemoveQuery>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    require_feature(&state.cluster, CEPH_LIFECYCLE)?;
    let ceph = require_ceph(&state.cluster)?;
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    check_online(&state, node.id)?;
    let check = |ceph: &CephCluster| -> Result<(), ApiError> {
        require_ready(ceph)?;
        if !ceph.status.mgrs.contains(&node.id) {
            return Err(ApiError::not_found(format!(
                "node {:?} runs no manager",
                node.name
            )));
        }
        if ceph.status.mgrs.len() == 1 && !q.force {
            return Err(ApiError::conflict(
                "ceph_limit",
                "this is the last manager; without one the Ceph status and metrics stop — add \
                 another manager first, or pass force",
            ));
        }
        check_busy(&state.cluster, ceph, None)
    };
    check(&ceph)?;
    audit.detail(format!(
        "ceph mgr remove {}{}",
        node.name,
        if q.force { " (force)" } else { "" }
    ));
    let task = create_exclusive(&state, TaskOp::CephMgrRemove, node.id, check, |_| {}).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 유지보수 들어가기의 Ceph 확인과 표시 쓰기를 이 API에서 한 번에 하나로 한다(두 노드가 함께 확인을 지나지 않게, 계획 130-3
/// 보안 검토). [`check_ok_to_stop`]이 돌려주는 잠금을 유지보수 표시를 쓸 때까지 쥔다.
static STOP_CHECKS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// [`check_ok_to_stop`]의 잠금
pub(crate) type StopGuard = tokio::sync::MutexGuard<'static, ()>;

/// 노드 `node`가 Ceph 데몬 노드면 지금 멈춰도 되는지 Ceph에 묻는다(계획 130-3 — 유지보수 들어가기·비우기 전). 그 노드와 이미
/// 유지보수 중인 노드의 OSD를 함께 멈추면 PG가 멈추거나(`ceph osd ok-to-stop`) 그 mon을 멈추면 정족수를 잃으면(`ceph mon
/// ok-to-stop`) 409 `ceph_not_ok_to_stop`(Ceph의 까닭 그대로). S3 주소를 맡을 다른 게이트웨이(계획 195)가 없어도 같다. 묻지 못해도 같은 409다(`force`로 넘긴다). Ceph가 없거나 준비되지
/// 않았거나 그 노드에 데몬이 없거나 아직 `ceph-maintenance`를 모르는 노드가 있으면 묻지 않는다. 돌려주는 잠금은 유지보수 표시를
/// 쓸 때까지 쥔다.
pub(crate) async fn check_ok_to_stop(state: &AppState, node: &Node) -> Result<StopGuard, ApiError> {
    let guard = STOP_CHECKS.lock().await;
    let Some(ceph) = find_ceph(&state.cluster)? else {
        return Ok(guard);
    };
    if ceph.status.phase != CephPhase::Ready
        || !crate::cluster::missing_feature(&state.cluster, CEPH_MAINTENANCE)?.is_empty()
    {
        return Ok(guard);
    }
    let mon = ceph.status.mons.iter().find(|m| m.node == node.id).cloned();
    let fs = crate::ceph_fs::made(&ceph);
    let fs = fs.filter(|_| ceph.status.mds.contains(&node.id));
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    // 유지보수 중인(곧 멈출) 노드의 데몬은 이어받지 못한다. Ceph는 그 MDS도 이어받을 것으로 센다.
    let stays = |n: &Node| n.id != node.id && n.status.online && !n.spec.maintenance;
    let refuse = |why: String| {
        ApiError::conflict(
            "ceph_not_ok_to_stop",
            format!(
                "Ceph says node {:?} should not stop now: {why}; wait until Ceph has recovered \
                 (ceph status), or pass force to go ahead anyway",
                node.name
            ),
        )
    };
    let rgw = &ceph.status.rgw;
    let serves = |n: &Node| rgw.contains(&n.id) && !ceph.status.rgw_down.contains(&n.id);
    if rgw.contains(&node.id) {
        let left: Vec<&Node> = nodes.iter().filter(|n| stays(n) && serves(n)).collect();
        if left.is_empty() {
            return Err(refuse(
                "no other S3 gateway would take over, so S3 would stop".into(),
            ));
        }
        // 게이트웨이마다 닿는 서브넷이 다를 수 있다: 이 노드가 쥘 수 있는 주소마다 남는 게이트웨이가 있어야 한다.
        if let Some(address) = crate::ceph_s3::left_behind(&ceph, node, &left) {
            return Err(refuse(format!(
                "no other S3 gateway has an address in the subnet of {address}, so that S3 address would stop answering"
            )));
        }
    }
    if mon.is_none() && fs.is_none() && !ceph.status.osd_nodes.contains(&node.id) {
        return Ok(guard);
    }
    // 노드 사이 오류의 자세한 글은 로그에만 남긴다(위임받은 사람에게 내부 주소를 보이지 않게).
    let unreadable = |e: &str| {
        tracing::warn!(node = %node.name, error = %e, "cannot ask Ceph whether the node may stop");
        refuse("cannot ask the Ceph monitors".into())
    };
    // OSD id만 찾으면 되므로 캐시한 상태로 충분하다(멈춰도 되는지는 아래에서 Ceph에 바로 묻는다).
    let view = status_view(state, &ceph, false)
        .await
        .map_err(|e| unreadable(&e.message))?;
    if view.stale {
        return Err(unreadable(&view.error.unwrap_or_default()));
    }
    // 이미 유지보수 중인 노드의 OSD도 함께 묻는다(둘이 따로따로 괜찮아도 함께는 안 될 수 있다).
    if let Some(fs) = fs
        && !(nodes.iter()).any(|n| stays(n) && ceph.status.mds.contains(&n.id))
    {
        return Err(refuse(format!(
            "no other metadata server would take over the file system {fs}"
        )));
    }
    let stopping: Vec<&str> = nodes
        .iter()
        .filter(|n| n.id == node.id || n.spec.maintenance)
        .map(|n| n.name.as_str())
        .collect();
    let ids: Vec<u32> = view
        .report
        .osds
        .iter()
        .filter(|o| o.node.as_deref().is_some_and(|n| stopping.contains(&n)))
        .map(|o| o.id)
        .collect();
    let mut ops = Vec::new();
    if !ids.is_empty() {
        ops.push(CephAdminOp::OsdOkToStop { ids });
    }
    if let Some(mon) = mon {
        ops.push(CephAdminOp::MonOkToStop { name: mon.name });
    }
    if fs.is_some() {
        ops.push(CephAdminOp::MdsOkToStop {
            name: orbivisor_types::ceph::mds_name(&node.name),
        });
    }
    for op in ops {
        let reply = run_admin(
            &state.cluster,
            state.node,
            state.ceph.as_deref(),
            state.peers.as_deref(),
            &ceph,
            &op,
        )
        .await
        .map_err(|e| unreadable(&e))?;
        if !reply.ok {
            return Err(refuse(reply.detail));
        }
    }
    Ok(guard)
}

/// Ceph 데몬 차례 재시작 `ceph-rolling-restart` Task(202, 계획 130-3)를 mon 노드(이 노드가 mon이면 이 노드, 아니면 id가 가장
/// 작은 온라인 mon 노드)에 만든다. `upgrade`면 노드마다 Ceph 꾸러미를 먼저 올린다. HEALTH_ERR이면(옛 키 종류 `AUTH_INSECURE_*`만이면 빼고) 409 `ceph_not_healthy`, mon·mgr
/// Task와 한 번에 하나(409 `ceph_busy`), 섞인 판이면 409 `cluster_upgrading`.
#[utoipa::path(post, path = "/ceph/restart", tag = "ceph",
    request_body = CephRestartRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn restart_ceph(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CephRestartRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    require_feature(&state.cluster, CEPH_MAINTENANCE)?;
    let ceph = require_ceph(&state.cluster)?;
    require_ready(&ceph)?;
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    let online = |id: Uuid| nodes.iter().any(|n| n.id == id && n.status.online);
    let runner = if ceph.status.mons.iter().any(|m| m.node == state.node) && online(state.node) {
        state.node
    } else {
        ceph.status
            .mons
            .iter()
            .map(|m| m.node)
            .filter(|id| online(*id))
            .min()
            .ok_or_else(|| ApiError::conflict("node_offline", "no Ceph monitor node is online"))?
    };
    // 데몬 노드가 모두 온라인이어야 한다(꺼진 노드에서 멈춘다).
    let daemons = ceph
        .status
        .mons
        .iter()
        .map(|m| m.node)
        .chain(ceph.status.mgrs.iter().copied())
        .chain(ceph.status.osd_nodes.iter().copied())
        .chain(ceph.status.mds.iter().copied())
        .chain(ceph.status.rgw.iter().copied());
    for id in daemons {
        check_online(&state, id)?;
    }
    let view = status_view(&state, &ceph, true).await?;
    if view.stale {
        return Err(status_unreachable(&view.error.unwrap_or_default()));
    }
    if view.report.health.stops_restart() {
        return Err(ApiError::conflict(
            "ceph_not_healthy",
            "Ceph is in HEALTH_ERR; fix it before restarting the daemons (ceph health detail)",
        ));
    }
    audit.detail(format!(
        "ceph restart{}",
        if req.upgrade { " (upgrade)" } else { "" }
    ));
    let check = |ceph: &CephCluster| -> Result<(), ApiError> {
        require_ready(ceph)?;
        check_busy(&state.cluster, ceph, None)
    };
    let op = TaskOp::CephRollingRestart {
        upgrade: req.upgrade,
    };
    let task = create_exclusive(&state, op, runner, check, |_| {}).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 클러스터에서 뺀 노드 `node`를 Orbivisor의 Ceph 기록(`mons`·`mgrs`·`osd_nodes`·`mds`·`rgw`)에서 뺀다. Ceph 쪽(monmap·OSD)은
/// 바꾸지 않으므로 손으로 치울 명령을 경고로 돌려준다(Ceph 데몬 노드가 아니었으면 없음).
pub(crate) async fn forget_node(state: &AppState, node: &Node) -> Result<Vec<String>, ApiError> {
    loop {
        let Some(ceph) = find_ceph(&state.cluster)? else {
            return Ok(Vec::new());
        };
        let mut status = ceph.status.clone();
        status.mons.retain(|m| m.node != node.id);
        status.mgrs.retain(|n| *n != node.id);
        status.osd_nodes.retain(|n| *n != node.id);
        status.mds.retain(|n| *n != node.id);
        status.rgw.retain(|n| *n != node.id);
        status.rgw_down.retain(|n| *n != node.id);
        if status == ceph.status {
            return Ok(Vec::new());
        }
        match state
            .cluster
            .update_status_checked::<CephSpec>(ceph.id, ceph.revision, &status)
            .await
        {
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.into()),
            Ok(_) => {}
        }
        let mut warnings = Vec::new();
        if let Some(mon) = ceph.status.mons.iter().find(|m| m.node == node.id) {
            warnings.push(format!(
                "node {:?} ran a Ceph monitor; remove it from the Ceph monitor map by hand with: \
                 ceph mon remove {}",
                node.name, mon.name
            ));
        }
        if ceph.status.osd_nodes.contains(&node.id) {
            warnings.push(format!(
                "node {:?} had Ceph OSDs; they stay in Ceph as down until you remove them by hand \
                 (ceph osd purge ID --yes-i-really-mean-it)",
                node.name
            ));
        }
        if ceph.status.mgrs.contains(&node.id) {
            warnings.push(format!(
                "node {:?} ran a Ceph manager; remove its key by hand with: ceph auth del mgr.{}",
                node.name, node.name
            ));
        }
        if ceph.status.mds.contains(&node.id) {
            warnings.push(format!(
                "node {:?} ran a Ceph metadata server; remove its key by hand with: ceph auth del \
                 mds.{}",
                node.name,
                orbivisor_types::ceph::mds_name(&node.name)
            ));
        }
        if ceph.status.rgw.contains(&node.id) {
            warnings.push(format!(
                "node {:?} ran an S3 gateway; remove its key by hand with: ceph auth del client.{}",
                node.name,
                orbivisor_types::s3::rgw_name(&node.name)
            ));
        }
        tracing::info!(node = %node.name, "removed a deleted node from the Ceph cluster record");
        return Ok(warnings);
    }
}

/// 풀 Task를 돌릴 노드: 온라인 mon 노드 가운데 id가 가장 작은 것(없으면 409 `node_offline`)
pub(crate) fn pool_node(state: &AppState, ceph: &CephCluster) -> Result<Uuid, ApiError> {
    let mut online = Vec::new();
    for mon in &ceph.status.mons {
        if state
            .cluster
            .get::<NodeSpec>(mon.node)?
            .is_some_and(|n| n.status.online)
        {
            online.push(mon.node);
        }
    }
    online
        .into_iter()
        .min()
        .ok_or_else(|| ApiError::conflict("node_offline", "no monitor node is online"))
}

/// 노드 `node`에 Ceph 클라이언트 꾸러미(`ceph-common`·`qemu-block-extra`)를 설치하는 `ceph-client-install`
/// Task(202). 클라이언트 설정은 노드마다 이미 쓰여 있다. 노드가 없거나 위트니스면 400, 오프라인이면 409
/// `node_offline`.
#[utoipa::path(post, path = "/ceph/clients", tag = "ceph",
    request_body = CephNodeRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn install_client(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CephNodeRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    let ceph = require_ceph(&state.cluster)?;
    let node = request_node(&state.cluster, &req.node)?;
    if node.spec.witness {
        return Err(ApiError::bad_request(format!(
            "node {:?} is a witness and runs no VMs",
            node.name
        )));
    }
    check_online(&state, node.id)?;
    require_feature(&state.cluster, CEPH_SETUP)?;
    audit.detail(format!("ceph client install {}", node.name));
    let task = create_task(&state.cluster, TaskOp::CephClientInstall, ceph.id, node.id).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct CephStatusQuery {
    /// 잠깐 둔 상태를 쓰지 않고 새로 읽는다.
    #[serde(default)]
    pub refresh: bool,
}

/// Ceph 상태(health·mon·mgr·OSD·PG·사용량·풀). Raft가 아닌 mon 노드에서 읽는다(이 노드가 mon이면 직접, 아니면 온라인
/// mon 노드에 노드 사이 RPC로). 잠깐(`[ceph] status_cache_secs`, 기본 5초) 둔 것을 돌려주고 `refresh`면 새로 읽는다.
/// 지금 읽지 못하면 마지막 보고서를 `stale`과 `error`로 돌려주고, 그것도 없으면 503 `ceph_unreachable`이다. mon
/// 노드가 이 RPC를 모르면 409 `cluster_upgrading`, 없으면 404.
#[utoipa::path(get, path = "/ceph/status", tag = "ceph",
    params(CephStatusQuery),
    responses((status = 200, body = CephStatusView), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn get_ceph_status(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(q): Query<CephStatusQuery>,
) -> Result<Json<CephStatusView>, ApiError> {
    state.authorize(&principal, Action::Read, Kind::Ceph)?;
    let ceph = require_ceph(&state.cluster)?;
    Ok(Json(status_view(&state, &ceph, q.refresh).await?))
}

/// 노드의 디스크(`lsblk`의 최상위 디스크)마다 OSD로 쓸 수 있는지: `available`, `wipeable`(지워야 함, 이유들),
/// `in-use`(쓸 수 없음, 이유). 위트니스면 409 `node_unavailable`, 오프라인이면 409 `node_offline`, 이것을 모르는 옛
/// 노드면 409 `cluster_upgrading`, 읽지 못하면 503 `node_unreachable`.
#[utoipa::path(get, path = "/nodes/{key}/disks", tag = "ceph",
    params(("key" = String, Path, description = "node id or name")),
    responses((status = 200, body = Vec<NodeDisk>), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn list_node_disks(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<Vec<NodeDisk>>, ApiError> {
    state.authorize(&principal, Action::Read, NodeSpec::KIND)?;
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    Ok(Json(read_disks(&state, &node).await?))
}

#[cfg(test)]
mod tests {
    use orbivisor_types::node::{NodeSpec, NodeStatus};
    use orbivisor_types::resource::Resource;

    use super::*;

    fn node(name: &str, address: &str) -> Node {
        Resource::<NodeSpec, NodeStatus>::new(
            name,
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: address.into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        )
    }

    /// OSD의 노드: CRUSH 호스트 이름이나 주소. 둘이 다른 노드를 가리키거나 여러 노드가 가진 주소는 믿지 않는다.
    #[test]
    fn osd_hosts_map_to_nodes() {
        let nodes = vec![
            node("svc01", "192.168.0.181:8101"),
            node("svc02", "192.168.0.182:8101"),
            node("b", "192.168.0.183:8101"),
        ];
        let ip = |s: &str| Some(s.parse().unwrap());
        let name = |n: Option<&Node>| n.map(|n| n.name.clone());
        assert_eq!(
            name(osd_node_of(&nodes, "svc01", None)),
            Some("svc01".into())
        );
        assert_eq!(
            name(osd_node_of(&nodes, "ms-kim-vm-2", ip("192.168.0.182"))),
            Some("svc02".into())
        );
        assert_eq!(name(osd_node_of(&nodes, "b", ip("192.168.0.181"))), None);
        assert_eq!(name(osd_node_of(&nodes, "x", ip("10.9.9.9"))), None);
        let mut shared = nodes.clone();
        shared.push(node("svc04", "192.168.0.182:8102"));
        assert_eq!(name(osd_node_of(&shared, "x", ip("192.168.0.182"))), None);
    }
}
