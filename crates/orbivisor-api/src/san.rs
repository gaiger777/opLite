//! SAN 연결(계획 181): 노드가 공유 볼륨 그룹을 쓰도록 잠금을 준비하는 Task(`san-prepare`), 모든 노드가 배열에 붙어 보는
//! 훑어보기, 빈 LUN에 공유 볼륨 그룹 만들기(`san-volume-group-create`).
//!
//! 잠금 준비는 섞어 저절로 하지 않는다: 잠금 데몬(wdmd)과 orbivisord는 같은 감시 장치를 쓰므로 orbivisord를 멈춘 사이에 켜야
//! 하고, HA VM이 도는 노드에서 그렇게 하면 노드가 재부팅될 수 있다.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use orbivisor_cluster::Cluster;
use orbivisor_cluster::types::NodeId;
use orbivisor_types::node::{Node, NodeSpec, NodeStatus, SAN_CONNECT};
use orbivisor_types::resource::Resource;
use orbivisor_types::san::{SanAccess, SanNodeScan, SanScan, SanScanNode, clean_text, merge_luns};
use orbivisor_types::storage::{IscsiTarget, NvmeTarget, PoolBackend, StoragePoolSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus};
use orbivisor_types::vm::VmSpec;
use serde::Deserialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::backups::check_online;
use crate::cluster::require_feature;
use crate::error::ApiError;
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

/// 노드 `node`에 있는 HA VM의 이름
pub(crate) fn ha_vms(
    cluster: &Cluster,
    node: Uuid,
) -> Result<Vec<String>, orbivisor_cluster::ClusterError> {
    let (_, vms) = cluster.list::<VmSpec>()?;
    Ok(vms
        .into_iter()
        .filter(|v| v.status.node == Some(node) && v.spec.ha_active())
        .map(|v| v.name)
        .collect())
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
/// 위트니스면 400, 오프라인이면 409 `node_offline`, HA VM이 그 노드에 있으면 409 `ha_vms_running`(먼저 비운다), 그 노드에
/// 끝나지 않은 Task가 있으면 409 `node_busy`, host_id가 다른 노드의 것이면 409 `host_id_taken`, 이미 다른 번호를 쓰면 409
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
    let vms = ha_vms(&state.cluster, node.id)?;
    if !vms.is_empty() {
        return Err(ApiError::conflict(
            "ha_vms_running",
            format!(
                "node {:?} runs HA VMs ({}); drain it first",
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
            "node_busy",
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

/// 노드 하나의 훑어보기를 기다리는 시간. 닿지 않는 iSCSI 포털은 iscsiadm이 2분까지 붙든다.
const SCAN_TIMEOUT: Duration = Duration::from_secs(150);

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

/// 노드들이 배열에 붙어 어떤 LUN을 보는지 훑어본다. LUN마다 크기·담긴 것·보이는 노드를, 노드마다 붙지 못한 까닭과 배열의 허용
/// 목록에 넣을 이름을 알린다. 붙은 연결은 그대로 둔다(풀을 만들면 이어 쓴다). LUN에는 아무것도 쓰지 않는다. 접속 비밀은 저장하지
/// 않는다. 루트 `cluster.admin`, 기능 `san-connect`. 한 노드가 실패해도 200이고 그 노드의 `error`에 보인다.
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
    let mut nodes = if req.nodes.is_empty() {
        let (_, nodes) = state.cluster.list::<NodeSpec>()?;
        nodes
    } else {
        req.nodes
            .iter()
            .map(|key| crate::resources::lookup::<NodeSpec>(&state.cluster, key))
            .collect::<Result<_, _>>()?
    };
    nodes.retain(|n| !n.spec.witness);
    nodes.sort_by(|a, b| a.name.cmp(&b.name));
    nodes.dedup_by_key(|n| n.id);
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
        let (initiator, error) = match scan {
            Ok(scan) => {
                luns.push((node.id, scan.luns));
                (scan.initiator, scan.error)
            }
            Err(e) => (None, Some(e)),
        };
        out.nodes.push(SanScanNode {
            id: node.id,
            name: node.name.clone(),
            initiator,
            error,
            locking: node.status.san.as_ref().is_some_and(|s| s.locking),
        });
    }
    out.luns = merge_luns(&luns);
    Ok(Json(out))
}

/// 빈 LUN에 공유 볼륨 그룹을 만드는 Task(`san-volume-group-create`, 202). 다른 노드는 풀을 만들면 저절로 그 LUN을 LVM에
/// 등록한다. 비어 있지 않은 LUN은 언제나 거절하고 지우지 않는다. 루트 `cluster.admin`, 기능 `san-connect`. 이름이 틀리면 400,
/// 노드가 오프라인이면 409 `node_offline`, 잠금 준비가 안 되었으면 409 `san_not_prepared`, 그 이름을 이미 풀이 쓰면 409
/// `vg_in_use`, 같은 LUN이나 이름으로 만드는 중이면 409 `node_busy`.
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
    if req.wwid.is_empty() || clean_text(&req.wwid) != req.wwid {
        return Err(ApiError::bad_request(
            "give the wwid that the scan reported",
        ));
    }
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
    // 두 노드에서 같은 LUN에 함께 만들지 않게 한다. 다른 노드로 온 요청과의 경합은 LUN을 다시 읽는 실행기와 vgcreate가 막는다.
    static REQUESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = REQUESTS.lock().await;
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    if tasks.iter().any(|t| {
        !t.status.state.is_finished()
            && matches!(&t.spec.op, TaskOp::SanVolumeGroupCreate { wwid, vg }
                if *wwid == req.wwid || *vg == req.vg)
    }) {
        return Err(ApiError::conflict(
            "node_busy",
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
