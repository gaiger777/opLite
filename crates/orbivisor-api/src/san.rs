//! SAN 연결(계획 181): 노드가 공유 볼륨 그룹을 쓰도록 잠금을 준비하는 Task(`san-prepare`), 모든 노드가 배열에 붙어 보는
//! 훑어보기, 빈 LUN에 공유 볼륨 그룹 만들기(`san-volume-group-create`), 볼륨 그룹 늘리기(계획 189: 키운 LUN과 새 LUN).
//!
//! 잠금 준비는 섞어 저절로 하지 않는다: 잠금 데몬(wdmd)과 orbivisord는 같은 감시 장치를 쓰므로 orbivisord를 멈춘 사이에 켜야
//! 하고, HA VM이 도는 노드에서 그렇게 하면 노드가 재부팅될 수 있다.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use orbivisor_cluster::Cluster;
use orbivisor_cluster::types::NodeId;
use orbivisor_types::node::{FC_SAN, FcPath, Node, NodeSpec, NodeStatus, SAN_CONNECT};
use orbivisor_types::resource::Resource;
use orbivisor_types::san::{
    SanAcceptedNode, SanAcceptedPaths, SanAccess, SanFcPath, SanNodeScan, SanScan, SanScanNode,
    clean_text, merge_luns,
};
use orbivisor_types::storage::{
    IscsiTarget, NvmeTarget, PoolBackend, StoragePool, StoragePoolSpec, pool_state_on,
    pool_usable_on,
};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus};
use orbivisor_types::upgrade::ClusterUpgradeSpec;
use orbivisor_types::vm::VmSpec;
use serde::Deserialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::backups::check_online;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::require_host_admin;
use crate::state::AppState;
use crate::tasks::create_task;

/// lvmlockd(sanlock)가 받는 host_id
const HOST_IDS: std::ops::RangeInclusive<u16> = 1..=2000;

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SanPrepareRequest {
    /// 노드 id나 이름
    pub node: String,
    /// 이 노드의 sanlock host_id(1~2000). 생략하면 쓰지 않는 가장 작은 번호다. 다른 클러스터와 볼륨 그룹을 나눠 쓸 때만 준다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub host_id: Option<u16>,
}

/// 노드가 알린 host_id(잠금 상태나 공유 LVM 풀에서)
fn reported(status: &NodeStatus) -> impl Iterator<Item = u16> + '_ {
    let pools = status.pools.values().filter_map(|p| p.shared_vg.as_ref());
    status
        .san
        .as_ref()
        .and_then(|s| s.host_id)
        .into_iter()
        .chain(pools.filter_map(|vg| vg.host_id))
}

/// 노드 `node` 말고 다른 노드가 쓰거나 쓰려는 host_id: 노드가 알린 것과 준비 Task가 정한 것. 끝난 Task도 센다(실패했어도
/// 설정은 남았을 수 있고, 성공한 노드가 아직 알리지 않았을 수 있다).
pub(crate) fn taken_host_ids(
    cluster: &Cluster,
    node: Uuid,
) -> Result<BTreeSet<u16>, orbivisor_cluster::ClusterError> {
    let (_, nodes) = cluster.list::<NodeSpec>()?;
    let (_, tasks) = cluster.list::<TaskSpec>()?;
    let others: BTreeSet<Uuid> = nodes.iter().map(|n| n.id).filter(|n| *n != node).collect();
    Ok(nodes
        .iter()
        .filter(|n| n.id != node)
        .flat_map(|n| reported(&n.status))
        .chain(tasks.iter().filter_map(|t| match t.spec.op {
            TaskOp::SanPrepare { host_id } if others.contains(&t.spec.node) => Some(host_id),
            _ => None,
        }))
        .collect())
}

/// 노드 `node`에 있거나 놓이기로 한, orbivisord가 멈추면 안 되는 VM(HA와 이중화)의 이름
pub(crate) fn guarded_vms(
    cluster: &Cluster,
    node: Uuid,
) -> Result<Vec<String>, orbivisor_cluster::ClusterError> {
    let (_, vms) = cluster.list::<VmSpec>()?;
    Ok(vms
        .into_iter()
        .filter(|v| {
            let here = v.status.node.or(v.spec.node) == Some(node);
            // 이중화를 끈 VM에는 짝이 없는 기록만 남는다.
            let paired = v.spec.ft.is_some() || v.status.ft_busy();
            let ft = v.status.ft.as_ref().filter(|_| paired);
            (here && v.spec.ha_active())
                || ft.is_some_and(|ft| ft.primary == node || ft.secondary == Some(node))
        })
        .map(|v| v.name)
        .collect())
}

/// 노드 `node`의 orbivisord를 잠깐 멈추면 안 되는 클러스터 쪽 까닭(오류 코드, 글). `own`은 묻는 Task 자신이다. 다른 노드도 함께
/// 멈추면 과반수를 잃어 남은 노드의 HA 리스가 끊긴다(노드가 재부팅될 수 있다).
pub(crate) fn restart_blocker(
    cluster: &Cluster,
    node: Uuid,
    own: Option<Uuid>,
) -> Result<Option<(&'static str, String)>, orbivisor_cluster::ClusterError> {
    let (_, upgrades) = cluster.list::<ClusterUpgradeSpec>()?;
    if let Some(u) = upgrades.iter().find(|u| u.status.state.is_active()) {
        let text = format!("cluster upgrade {:?} has not finished", u.name);
        return Ok(Some(("upgrade_running", text)));
    }
    let (_, tasks) = cluster.list::<TaskSpec>()?;
    let restarts = |t: &&Task| {
        Some(t.id) != own
            && !t.status.state.is_finished()
            && matches!(
                t.spec.op,
                TaskOp::SanPrepare { .. }
                    | TaskOp::NodeRestart { .. }
                    | TaskOp::NodeUpgrade
                    | TaskOp::NodePackageInstall { .. }
            )
    };
    if tasks.iter().any(|t| restarts(&t)) {
        let text = "another node is restarting or being prepared; do one node at a time";
        return Ok(Some(("san_busy", text.into())));
    }
    let voters = cluster.members().voters;
    let (_, nodes) = cluster.list::<NodeSpec>()?;
    let left = nodes
        .iter()
        .filter(|n| n.id != node && n.status.online && voters.contains_key(&NodeId(n.id)))
        .count();
    if !voters.contains_key(&NodeId(node)) || left > voters.len() / 2 {
        return Ok(None);
    }
    for other in nodes.iter().filter(|n| n.id != node) {
        let vms = guarded_vms(cluster, other.id)?;
        if !vms.is_empty() {
            return Ok(Some((
                "quorum_margin",
                format!(
                    "the cluster has no quorum while this node restarts, and node {:?} runs HA or FT VMs ({}) that need it; bring the other voting nodes back, add a witness, or stop those VMs first",
                    other.name,
                    vms.join(", ")
                ),
            )));
        }
    }
    Ok(None)
}

/// 노드에 정할 host_id: 이미 알린 번호 > 청한 번호 > 가장 작은 빈 번호
fn pick_host_id(node: &Node, wanted: Option<u16>, taken: &BTreeSet<u16>) -> Result<u16, ApiError> {
    if let Some(id) = wanted
        && !HOST_IDS.contains(&id)
    {
        return Err(ApiError::bad_request("host_id must be 1-2000"));
    }
    let current = reported(&node.status).next();
    if let (Some(current), Some(wanted)) = (current, wanted)
        && current != wanted
    {
        return Err(ApiError::conflict(
            "host_id_set",
            format!(
                "node {:?} already uses host_id {current}; it is not changed",
                node.name
            ),
        ));
    }
    let id = match current.or(wanted) {
        Some(id) => id,
        None => HOST_IDS
            .into_iter()
            .find(|id| !taken.contains(id))
            .ok_or_else(|| ApiError::conflict("host_id_taken", "every host_id is in use"))?,
    };
    if taken.contains(&id) {
        return Err(ApiError::conflict(
            "host_id_taken",
            format!("host_id {id} belongs to another node"),
        ));
    }
    Ok(id)
}

/// 노드가 공유 볼륨 그룹을 쓰도록 잠금 데몬(lvmlockd·sanlock)을 준비하는 Task(`san-prepare`, 202). VM은 계속 돌고
/// orbivisord만 잠깐 다시 시작한다. 관리자가 이미 켠 lvmlockd는 바꾸지 않는다. 루트 `cluster.admin`, 기능 `san-connect`.
/// 위트니스면 400, 오프라인이면 409 `node_offline`, HA·이중화 VM이 그 노드에 있으면 409 `ha_vms_running`(먼저 비운다), 그
/// 노드에 끝나지 않은 Task가 있거나 다른 노드가 다시 시작하는 중이면 409 `san_busy`, 도는 클러스터 업그레이드가 있으면 409
/// `upgrade_running`, 이 노드가 멈춘 동안 과반수를 잃는데 다른 노드에 HA·이중화 VM이 있으면 409 `quorum_margin`, host_id가 다른 노드의 것이면 409 `host_id_taken`, 이미 다른 번호를 쓰면 409
/// `host_id_set`.
#[utoipa::path(post, path = "/san/prepare", tag = "storage-pools",
    request_body = SanPrepareRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn prepare(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<SanPrepareRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, SAN_CONNECT)?;
    require_host_admin(
        &state,
        &principal,
        "preparing a node for shared volume groups",
    )?;
    let node = crate::resources::lookup::<NodeSpec>(&state.cluster, &req.node)?;
    if node.spec.witness {
        return Err(ApiError::bad_request(format!(
            "node {:?} is a witness and has no storage",
            node.name
        )));
    }
    check_online(&state, node.id)?;
    // 이 프로세스에 함께 온 요청이 같은 번호를 고르지 않게 한다. 다른 노드로 온 요청과의 경합은 실행기가 막는다.
    static REQUESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = REQUESTS.lock().await;
    if let Some((code, text)) = restart_blocker(&state.cluster, node.id, None)? {
        return Err(ApiError::conflict(code, text));
    }
    let vms = guarded_vms(&state.cluster, node.id)?;
    if !vms.is_empty() {
        return Err(ApiError::conflict(
            "ha_vms_running",
            format!(
                "node {:?} runs HA or FT VMs ({}); drain it first",
                node.name,
                vms.join(", ")
            ),
        ));
    }
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    if tasks
        .iter()
        .any(|t| t.spec.node == node.id && !t.status.state.is_finished())
    {
        return Err(ApiError::conflict(
            "san_busy",
            format!(
                "node {:?} has unfinished tasks and orbivisord restarts there; try again when they end",
                node.name
            ),
        ));
    }
    let taken = taken_host_ids(&state.cluster, node.id)?;
    let host_id = pick_host_id(&node, req.host_id, &taken)?;
    audit.detail(format!("san prepare {} host_id={host_id}", node.name));
    let op = TaskOp::SanPrepare { host_id };
    let task = create_task(&state.cluster, op, node.id, node.id).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 노드 하나의 훑어보기를 기다리는 시간: 노드의 단계별 한도(붙기 60초, 다시 읽기 iSCSI 20초·FC 30초·NVMe/FC 33초·udev 15초, LUN 목록
/// 120초, FC 포트 10초)의 합보다 길어야 붙지 못한 까닭과 본 LUN을 받는다(Q-1973).
pub(crate) const SCAN_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SanScanRequest {
    /// 붙을 iSCSI 타깃. `nvme`와 함께 쓰지 못한다. 둘 다 없으면 이미 보이는 LUN만 본다(FC 등).
    #[serde(default)]
    #[schema(nullable = false)]
    pub iscsi: Option<IscsiTarget>,
    /// 붙을 NVMe/TCP 서브시스템
    #[serde(default)]
    #[schema(nullable = false)]
    pub nvme: Option<NvmeTarget>,
    /// 훑어볼 노드(id나 이름). 비우면 위트니스가 아닌 모든 노드
    #[serde(default)]
    pub nodes: Vec<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SanVolumeGroupRequest {
    /// 만들 노드(id나 이름). 잠금 준비가 되었고 LUN이 보여야 한다.
    pub node: String,
    /// 훑어보기가 알린 LUN의 이름
    pub wwid: String,
    /// 볼륨 그룹 이름. 이 이름으로 공유 LVM 풀을 만든다.
    pub vg: String,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SanAddLunRequest {
    /// 훑어보기가 알린 LUN의 이름. 비어 있고 풀을 쓰는 온라인 노드 모두에 보여야 한다.
    pub wwid: String,
}

/// 풀을 만들 때와 같은 검사
fn check_like_a_pool(backend: PoolBackend) -> Result<(), ApiError> {
    let spec: StoragePoolSpec = serde_json::from_value(serde_json::json!({ "backend": backend }))
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    spec.validate()
        .map_err(|e| ApiError::bad_request(e.to_string()))
}

/// 노드 `node`의 훑어보기. 오류는 화면에 그대로 보이는 글이다.
async fn scan_node(
    state: &AppState,
    node: &Node,
    access: &SanAccess,
) -> Result<SanNodeScan, String> {
    if !node.status.online {
        return Err("the node is offline".into());
    }
    if node.id == state.node {
        let source = state
            .san
            .clone()
            .ok_or("this node does not scan SAN storage")?;
        let access = access.clone();
        return tokio::time::timeout(SCAN_TIMEOUT, async move { source.scan(access).await })
            .await
            .map_err(|_| "timed out".to_string())?;
    }
    let members = state.cluster.members();
    let addr = members
        .addr(NodeId(node.id))
        .ok_or("not a cluster member")?;
    let peers = state.peers.as_ref().ok_or("no node-to-node connection")?;
    match peers
        .san_scan(NodeId(node.id), addr, access, SCAN_TIMEOUT)
        .await
    {
        Ok(Some(scan)) => Ok(scan),
        Ok(None) => Err("this node does not scan SAN storage".into()),
        Err(status) => Err(status.message().to_string()),
    }
}

/// 고른 노드(id나 이름, 비면 모두) 가운데 위트니스가 아닌 것(이름 순)
fn storage_nodes(cluster: &Cluster, keys: &[String]) -> Result<Vec<Node>, ApiError> {
    let mut nodes = if keys.is_empty() {
        let (_, nodes) = cluster.list::<NodeSpec>()?;
        nodes
    } else {
        keys.iter()
            .map(|key| crate::resources::lookup::<NodeSpec>(cluster, key))
            .collect::<Result<_, _>>()?
    };
    nodes.retain(|n| !n.spec.witness);
    nodes.sort_by(|a, b| a.name.cmp(&b.name));
    nodes.dedup_by_key(|n| n.id);
    Ok(nodes)
}

/// 노드들이 배열에 붙어 어떤 LUN을 보는지 훑어본다. LUN마다 크기·담긴 것·보이는 노드를, 노드마다 붙지 못한 까닭과 배열의 허용
/// 목록에 넣을 이름을 알린다. 붙은 연결은 그대로 둔다(풀을 만들면 이어 쓴다). LUN에는 아무것도 쓰지 않는다. 접속 비밀은 클러스터에
/// 저장하지 않는다(CHAP은 노드의 iscsiadm 기록에 남는다). 풀이 이미 쓰는 타깃이면 409 `target_in_use`(접속 없이 훑어본다). 루트 `cluster.admin`, 기능 `san-connect`. 한 노드가 실패해도 200이고 그 노드의 `error`에 보인다.
#[utoipa::path(post, path = "/san/scan", tag = "storage-pools",
    request_body = SanScanRequest,
    responses((status = 200, body = SanScan), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn scan(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<SanScanRequest>,
) -> Result<Json<SanScan>, ApiError> {
    require_feature(&state.cluster, SAN_CONNECT)?;
    require_host_admin(&state, &principal, "scanning SAN storage")?;
    // 풀을 만들 때와 같은 검사를 지난 값만 노드로 보낸다.
    check_like_a_pool(PoolBackend::LvmShared {
        vg: "scan".into(),
        iscsi: req.iscsi.clone(),
        nvme: req.nvme.clone(),
    })?;
    // 노드의 iSCSI 기록은 타깃마다 하나라 다른 자격으로 훑으면 풀의 자격을 덮고, 이미 붙은 NVMe는 새 키를 써 보지 않는다.
    let (_, pools) = state.cluster.list::<StoragePoolSpec>()?;
    let same = |p: &&StoragePool| {
        matches!(&p.spec.backend, PoolBackend::LvmShared { iscsi, nvme, .. }
            if req.iscsi.as_ref().is_some_and(|t| iscsi.as_ref().is_some_and(|x| x.target == t.target))
                || req.nvme.as_ref().is_some_and(|t| nvme.as_ref().is_some_and(|x| x.nqn == t.nqn)))
    };
    if let Some(pool) = pools.iter().find(same) {
        return Err(ApiError::conflict(
            "target_in_use",
            format!(
                "storage pool {:?} already connects nodes to this target; scan without a connection to see its LUNs",
                pool.name
            ),
        ));
    }
    let nodes = storage_nodes(&state.cluster, &req.nodes)?;
    // 노드를 임의의 주소에 붙이는 일이므로 주소를 남긴다(비밀은 아니다).
    audit.detail(match (&req.iscsi, &req.nvme) {
        (Some(t), _) => {
            let portals: Vec<&str> = std::iter::once(&t.portal)
                .chain(&t.portals)
                .map(String::as_str)
                .collect();
            format!("san scan iscsi {} {}", t.target, portals.join(","))
        }
        (_, Some(t)) => format!("san scan nvme {} {}", t.nqn, t.portals.join(",")),
        _ => "san scan".into(),
    });
    let access = SanAccess {
        iscsi: req.iscsi,
        nvme: req.nvme,
    };
    let scans =
        futures_util::future::join_all(nodes.iter().map(|node| scan_node(&state, node, &access)))
            .await;
    let mut out = SanScan {
        luns: Vec::new(),
        nodes: Vec::new(),
    };
    let mut luns = Vec::new();
    for (node, scan) in nodes.iter().zip(scans) {
        let (initiator, error, fc) = match scan {
            Ok(scan) => {
                luns.push((node.id, scan.luns));
                (scan.initiator, scan.error, scan.fc)
            }
            Err(e) => (None, Some(e), Vec::new()),
        };
        out.nodes.push(SanScanNode {
            id: node.id,
            name: node.name.clone(),
            initiator,
            error,
            locking: node.status.san.as_ref().is_some_and(|s| s.locking),
            fc,
        });
    }
    out.luns = merge_luns(&luns);
    mark_shared_initiators(&mut out.nodes);
    Ok(Json(out))
}

/// 이니시에이터 이름이 다른 노드와 같은 노드에 까닭을 적는다(디스크를 복제해 설치한 노드에서 흔하다). 배열은 둘을 한 호스트로
/// 보고, iSCSI 타깃은 같은 이름의 앞 세션을 끊는다.
fn mark_shared_initiators(nodes: &mut [SanScanNode]) {
    let names: Vec<_> = nodes
        .iter()
        .map(|n| (n.name.clone(), n.initiator.clone()))
        .collect();
    for node in nodes.iter_mut() {
        let twin = names
            .iter()
            .find(|(name, i)| *name != node.name && i.is_some() && *i == node.initiator);
        if let Some((twin, _)) = twin {
            let text = format!(
                "this node has the same initiator name as {twin} (copied when the node was cloned?); give each node its own name in /etc/nvme/hostnqn and /etc/nvme/hostid, or /etc/iscsi/initiatorname.iscsi"
            );
            node.error = Some(match node.error.take() {
                Some(e) => format!("{e}; {text}"),
                None => text,
            });
        }
    }
}

/// 같은 LUN이나 이름으로 볼륨 그룹을 만드는, `own`이 아닌 끝나지 않은 Task가 있는지
pub(crate) fn creating_vg(
    cluster: &Cluster,
    own: Option<Uuid>,
    lun: &str,
    name: &str,
) -> Result<bool, orbivisor_cluster::ClusterError> {
    let (_, tasks) = cluster.list::<TaskSpec>()?;
    Ok(tasks.iter().any(|t| {
        Some(t.id) != own
            && !t.status.state.is_finished()
            && match &t.spec.op {
                TaskOp::SanVolumeGroupCreate { wwid, vg } => wwid == lun || vg == name,
                TaskOp::SanVolumeGroupExtend { wwid } => wwid == lun,
                _ => false,
            }
    }))
}

/// 볼륨 그룹을 바꾸는 요청을 하나씩 받는다: 두 노드에서 같은 LUN을 함께 쓰지 않게 한다. 다른 노드로 온 요청과의 경합은 실행기가
/// 다시 보고 막는다.
static VG_REQUESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 공유 LVM 풀이면 볼륨 그룹의 이름
pub(crate) fn shared_vg(pool: &StoragePool) -> Option<&str> {
    match &pool.spec.backend {
        PoolBackend::LvmShared { vg, .. } => Some(vg),
        _ => None,
    }
}

/// 풀 `key`의 볼륨 그룹을 늘리는 Task `op`를, 풀이 준비된 노드(되도록 이 노드)에 만든다.
async fn start_vg_change(
    state: &AppState,
    key: &str,
    op: TaskOp,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    let pool = crate::resources::lookup::<StoragePoolSpec>(&state.cluster, key)?;
    let Some(vg) = shared_vg(&pool) else {
        return Err(ApiError::bad_request(format!(
            "storage pool {:?} is not on a shared volume group",
            pool.name
        )));
    };
    let _guard = VG_REQUESTS.lock().await;
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    let same_pool = tasks.iter().any(|t| {
        t.spec.target == pool.id && !t.status.state.is_finished() && t.spec.op.needs_fc_san()
    });
    let same_lun = match &op {
        TaskOp::SanVolumeGroupExtend { wwid } => creating_vg(&state.cluster, None, wwid, vg)?,
        _ => false,
    };
    if same_pool || same_lun {
        return Err(ApiError::conflict(
            "san_busy",
            "this volume group or LUN is already being changed",
        ));
    }
    let (_, mut nodes) = state.cluster.list::<NodeSpec>()?;
    nodes.retain(|n| {
        n.status.online
            && pool_usable_on(&pool, n)
            && pool_state_on(&pool, n).is_some_and(|s| s.shared_vg.is_some())
    });
    nodes.sort_by_key(|n| (n.id != state.node, n.id));
    let Some(node) = nodes.first() else {
        return Err(ApiError::conflict(
            "pool_not_ready",
            format!(
                "storage pool {:?} is not ready on any online node",
                pool.name
            ),
        ));
    };
    let task = create_task(&state.cluster, op, pool.id, node.id).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 배열에서 키운 LUN만큼 공유 LVM 풀을 늘리는 Task(`san-volume-group-grow`, 202). 온라인 노드가 LUN의 크기를 다시 읽고, 그 LUN을
/// 보는 노드가 모두 새 크기를 본 뒤에만 늘린다. VM은 계속 돈다. 줄이지는 않는다. 루트 `cluster.admin`, 기능 `fc-san`. 공유 LVM 풀이
/// 아니면 400, 준비된 노드가 없으면 409 `pool_not_ready`, 이미 바꾸는 중이면 409 `san_busy`.
#[utoipa::path(post, path = "/san/volume-groups/{pool}/grow", tag = "storage-pools",
    params(("pool" = String, Path, description = "storage pool id or name")),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn grow_volume_group(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(pool): Path<String>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, FC_SAN)?;
    require_host_admin(&state, &principal, "growing a shared volume group")?;
    audit.detail(format!("san grow {pool}"));
    start_vg_change(&state, &pool, TaskOp::SanVolumeGroupGrow).await
}

/// 빈 LUN을 공유 LVM 풀에 더하는 Task(`san-volume-group-extend`, 202). 풀이 준비된 온라인 노드 모두에 같은 크기로 보이고 비어
/// 있어야 하며, 풀에 접속 정보가 있으면 그 타깃의 LUN이어야 한다. 비어 있지 않은 LUN은 언제나 거절하고 지우지 않는다. 더한 LUN은 빼지 못한다. 루트 `cluster.admin`, 기능 `fc-san`.
/// 공유 LVM 풀이 아니거나 이름이 틀리면 400, 준비된 노드가 없으면 409 `pool_not_ready`, 이미 바꾸는 중이면 409 `san_busy`.
#[utoipa::path(post, path = "/san/volume-groups/{pool}/luns", tag = "storage-pools",
    params(("pool" = String, Path, description = "storage pool id or name")),
    request_body = SanAddLunRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn add_lun(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(pool): Path<String>,
    Json(req): Json<SanAddLunRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, FC_SAN)?;
    require_host_admin(&state, &principal, "adding a LUN to a shared volume group")?;
    check_wwid(&req.wwid)?;
    audit.detail(format!("san add lun {} to {pool}", req.wwid));
    let op = TaskOp::SanVolumeGroupExtend { wwid: req.wwid };
    start_vg_change(&state, &pool, op).await
}

/// 노드가 풀의 경로를 다시 확인하고 적기를 기다리는 시간
const ACCEPT_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SanAcceptPathsRequest {
    /// 받아들일 노드(id나 이름). 비우면 끊긴 경로가 있는 모든 노드
    #[serde(default)]
    pub nodes: Vec<String>,
    /// 받아들일 경로(풀 상태의 `fc`에 보이는 이름). 비우면 요청한 때에 끊겨 있는 모든 경로
    #[serde(default)]
    pub paths: Vec<SanFcPath>,
}

/// 노드 `node`가 풀 `pool`로 가는 끊긴 경로 `paths`를 받아들이게 한다. 오류는 화면에 그대로 보이는 글이다.
async fn accept_on(
    state: &AppState,
    node: &Node,
    pool: Uuid,
    paths: Vec<SanFcPath>,
) -> Result<Vec<SanFcPath>, String> {
    if !node.status.online {
        return Err("the node is offline".into());
    }
    if node.id == state.node {
        let source = state.san.clone();
        let source = source.ok_or("this node does not use SAN storage")?;
        return tokio::time::timeout(ACCEPT_TIMEOUT, source.accept_paths(pool, paths))
            .await
            .map_err(|_| "timed out".to_string())?;
    }
    let members = state.cluster.members();
    let addr = members
        .addr(NodeId(node.id))
        .ok_or("not a cluster member")?;
    let peers = state.peers.as_ref().ok_or("no node-to-node connection")?;
    peers
        .san_accept_paths(NodeId(node.id), addr, pool, paths, ACCEPT_TIMEOUT)
        .await
        .map_err(|status| status.message().to_string())
}

/// 감사에 남길, 정상으로 보기로 한 경로. 감사 줄은 512바이트에서 잘리므로 모두 몇 개인지 먼저 적고, 노드마다의 수와 경로는 들어가는
/// 만큼만 적는다: 넘치면 뒤에 붙는 중계 사용자가 사라진다. 노드는 받아들인 경로를 모두 로그에 남긴다.
fn accept_detail(pool: &str, nodes: &[(&str, &[SanFcPath])]) -> String {
    const MAX: usize = 280;
    let all: usize = nodes.iter().map(|(_, paths)| paths.len()).sum();
    let mut detail = format!("san accept paths {pool} ({all} on {} nodes):", nodes.len());
    let counts = nodes.iter();
    let counts = counts.map(|(node, paths)| format!(" {node}={}", paths.len()));
    let each = |(node, paths): &(&str, &[SanFcPath])| -> Vec<String> {
        let path = |p: &SanFcPath| format!(" {node}/{}>{}", p.port, p.target);
        paths.iter().map(path).collect()
    };
    for part in counts.chain(nodes.iter().flat_map(each)) {
        if detail.len() + part.len() > MAX {
            detail.push_str(" …");
            break;
        }
        detail.push_str(&part);
    }
    detail
}

/// FC 풀의 끊긴 경로를 정상으로 받아들인다: 경로 수를 일부러 줄였을 때 `pool_path_down` 경보가 풀린다. 받아들인 경로가 다시
/// 살아났다가 끊기거나 다른 경로가 끊기면 다시 울린다. 끊긴 경로가 있던 노드마다 받아들인 수나 못 한 까닭을 알린다(한 노드가 실패해도
/// 200). 루트 `cluster.admin`, 기능 `fc-san`. FC로 붙는 공유 LVM 풀이 아니면 400.
#[utoipa::path(post, path = "/san/volume-groups/{pool}/accept-paths", tag = "storage-pools",
    params(("pool" = String, Path, description = "storage pool id or name")),
    request_body = SanAcceptPathsRequest,
    responses((status = 200, body = SanAcceptedPaths), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn accept_paths(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(pool): Path<String>,
    Json(req): Json<SanAcceptPathsRequest>,
) -> Result<Json<SanAcceptedPaths>, ApiError> {
    require_feature(&state.cluster, FC_SAN)?;
    require_host_admin(&state, &principal, "accepting lost FC paths")?;
    let pool = crate::resources::lookup::<StoragePoolSpec>(&state.cluster, &pool)?;
    let fc = matches!(
        pool.spec.backend,
        PoolBackend::LvmShared {
            iscsi: None,
            nvme: None,
            ..
        }
    );
    if !fc {
        return Err(ApiError::bad_request(format!(
            "storage pool {:?} is not a shared volume group on FC",
            pool.name
        )));
    }
    let wanted =
        |p: &&FcPath| p.is_missing() && (req.paths.is_empty() || req.paths.iter().any(|w| w.is(p)));
    let lost = |n: Node| {
        let paths = pool_state_on(&pool, &n).into_iter().flat_map(|s| &s.fc);
        let paths = paths.filter(wanted).map(|p| SanFcPath {
            port: p.port.clone(),
            target: p.target.clone(),
        });
        let paths: Vec<_> = paths.collect();
        (!paths.is_empty()).then_some((n, paths))
    };
    let nodes = storage_nodes(&state.cluster, &req.nodes)?;
    let nodes: Vec<(Node, Vec<SanFcPath>)> = nodes.into_iter().filter_map(lost).collect();
    let asked = nodes.iter().map(|(n, paths)| (&*n.name, &**paths));
    audit.detail(accept_detail(&pool.name, &asked.collect::<Vec<_>>()));
    let done = nodes.iter();
    let done = done.map(|(n, paths)| accept_on(&state, n, pool.id, paths.clone()));
    let done = futures_util::future::join_all(done).await;
    let nodes = nodes.iter().zip(done).map(|((n, asked), done)| {
        let (paths, error) = match done {
            // 풀의 다른 LUN이 쓰거나 그사이 되살아난 경로
            Ok(paths) if paths.len() < asked.len() => {
                let (left, all) = (asked.len() - paths.len(), asked.len());
                let error = format!("{left} of {all} lost paths are still in use by the pool");
                (paths, Some(error))
            }
            Ok(paths) => (paths, None),
            Err(e) => (Vec::new(), Some(e)),
        };
        SanAcceptedNode {
            id: n.id,
            name: n.name.clone(),
            paths,
            error,
        }
    });
    Ok(Json(SanAcceptedPaths {
        nodes: nodes.collect(),
    }))
}

fn check_wwid(wwid: &str) -> Result<(), ApiError> {
    if wwid.is_empty() || clean_text(wwid) != wwid {
        return Err(ApiError::bad_request(
            "give the wwid that the scan reported",
        ));
    }
    Ok(())
}

/// 빈 LUN에 공유 볼륨 그룹을 만드는 Task(`san-volume-group-create`, 202). 다른 노드는 풀을 만들면 저절로 그 LUN을 LVM에
/// 등록한다. 비어 있지 않은 LUN은 언제나 거절하고 지우지 않는다. 루트 `cluster.admin`, 기능 `san-connect`. 이름이 틀리면 400,
/// 노드가 오프라인이면 409 `node_offline`, 잠금 준비가 안 되었으면 409 `san_not_prepared`, 그 이름을 이미 풀이 쓰면 409
/// `vg_in_use`, 같은 LUN이나 이름으로 만드는 중이면 409 `san_busy`.
#[utoipa::path(post, path = "/san/volume-groups", tag = "storage-pools",
    request_body = SanVolumeGroupRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_volume_group(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<SanVolumeGroupRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, SAN_CONNECT)?;
    require_host_admin(&state, &principal, "creating a shared volume group")?;
    check_like_a_pool(PoolBackend::LvmShared {
        vg: req.vg.clone(),
        iscsi: None,
        nvme: None,
    })?;
    check_wwid(&req.wwid)?;
    let node = crate::resources::lookup::<NodeSpec>(&state.cluster, &req.node)?;
    check_online(&state, node.id)?;
    if !node.status.san.as_ref().is_some_and(|s| s.locking) {
        return Err(ApiError::conflict(
            "san_not_prepared",
            format!(
                "node {:?} is not prepared for shared volume groups; prepare it first",
                node.name
            ),
        ));
    }
    let (_, pools) = state.cluster.list::<StoragePoolSpec>()?;
    if let Some(pool) = pools.iter().find(|p| {
        matches!(&p.spec.backend,
            PoolBackend::LvmShared { vg, .. } | PoolBackend::LvmThin { vg, .. } if *vg == req.vg)
    }) {
        return Err(ApiError::conflict(
            "vg_in_use",
            format!(
                "storage pool {:?} already uses a volume group named {:?}",
                pool.name, req.vg
            ),
        ));
    }
    let _guard = VG_REQUESTS.lock().await;
    if creating_vg(&state.cluster, None, &req.wwid, &req.vg)? {
        return Err(ApiError::conflict(
            "san_busy",
            "a volume group is already being made with this LUN or name",
        ));
    }
    audit.detail(format!(
        "san volume group {} on {} from {}",
        req.vg, req.wwid, node.name
    ));
    let op = TaskOp::SanVolumeGroupCreate {
        wwid: req.wwid,
        vg: req.vg,
    };
    let task = create_task(&state.cluster, op, node.id, node.id).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbivisor_types::ft::{FtStatus, VmFt};
    use orbivisor_types::vm::Vm;

    /// 이중화를 끈 VM에 남은 기록은 그 노드를 붙들지 않는다. VM은 그 뒤 다른 노드로 옮겨 갔을 수 있다.
    #[tokio::test]
    async fn a_record_left_after_fault_tolerance_guards_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let cluster = crate::tasks::tests::one_node_cluster(dir.path()).await;
        let node = cluster.id().0;
        let spec = serde_json::json!({
            "cpu": { "sockets": 1, "cores": 1 }, "memory_mib": 64, "firmware": "uefi", "machine": "virt",
        });
        for (name, ft) in [("off", None), ("on", Some(VmFt::default()))] {
            let mut vm: Vm = Resource::new(name, serde_json::from_value(spec.clone()).unwrap());
            vm.spec.ft = ft;
            vm.status.ft = Some(FtStatus::new(node));
            cluster.create(&vm).await.unwrap();
        }
        assert_eq!(guarded_vms(&cluster, node).unwrap(), ["on"]);
    }

    /// 감사 줄(512바이트)에 중계 사용자(`on-behalf-of=` 뒤 200바이트까지)도 들어간다.
    #[test]
    fn the_audit_line_of_accepted_paths_stays_short() {
        let path = |i: usize| SanFcPath {
            port: "50:01:43:80:00:00:00:0a".into(),
            target: format!("50:06:01:60:00:00:00:{i:02x}"),
        };
        let some = [path(1), path(2)];
        let line = accept_detail("fc", &[("a", &some[..1]), ("b", &some[1..])]);
        let both = "a/50:01:43:80:00:00:00:0a>50:06:01:60:00:00:00:01 b/50:01:43:80:00:00:00:0a>50:06:01:60:00:00:00:02";
        let head = "san accept paths fc (2 on 2 nodes): a=1 b=1";
        assert_eq!(line, format!("{head} {both}"));
        let many: Vec<_> = (0..40).map(path).collect();
        let line = accept_detail("fc", &[("a", &many), ("b", &some)]);
        assert!(line.starts_with("san accept paths fc (42 on 2 nodes): a=40 b=2 a/50:01"));
        assert!(line.ends_with(" …") && line.len() < 290, "{line}");
        // 이름이 긴 노드가 많으면 노드마다의 수도 잘린다.
        let names: Vec<_> = (0..16)
            .map(|i| format!("{}{i:02}", "n".repeat(26)))
            .collect();
        let nodes: Vec<_> = names.iter().map(|n| (&**n, &some[..])).collect();
        let line = accept_detail("fc", &nodes);
        assert!(line.starts_with("san accept paths fc (32 on 16 nodes): nnn"));
        assert!(line.ends_with("=2 …") && line.len() < 290, "{line}");
    }

    #[test]
    fn nodes_that_share_an_initiator_name_are_marked() {
        let node = |name: &str, initiator: Option<&str>, error: Option<&str>| SanScanNode {
            id: Uuid::now_v7(),
            name: name.into(),
            initiator: initiator.map(Into::into),
            error: error.map(Into::into),
            locking: true,
            fc: Vec::new(),
        };
        let mut nodes = [
            node("a", Some("nqn.x"), None),
            node("b", Some("nqn.x"), Some("refused")),
            node("c", Some("nqn.y"), None),
            node("d", None, None),
            node("e", None, None),
        ];
        mark_shared_initiators(&mut nodes);
        let error = |i: usize| nodes[i].error.clone().unwrap_or_default();
        assert!(
            error(0).contains("same initiator name as b"),
            "{}",
            error(0)
        );
        assert!(error(1).starts_with("refused; this node has the same"));
        assert_eq!((error(2), error(3), error(4)), Default::default());
    }
}
