//! CephFS(계획 194)의 API: MDS 더하기·빼기(`/ceph/mds`)와 파일 시스템 만들기(`POST /ceph/fs`). 모두 Ceph 쓰기 권한(클러스터 관리자)이고
//! Task를 돌려준다. mon·mgr Task와 한 번에 하나다(409 `ceph_busy`). 마운트 키는 Raft에만 있고 응답·감사·로그에 나가지 않는다.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_driver::ceph::fs::fs_pools;
use orbivisor_types::ceph::{
    CEPH_NAME, CephCluster, CephFsRequest, CephKeys, CephNodeRequest, CephRemoveQuery, CephSpec,
    CephWideVm, client_id, fs_client_id,
};
use orbivisor_types::node::{CEPH_CRUSH_TOPOLOGY, CEPH_FS, Node, NodeSpec};
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::storage::{PoolBackend, StoragePool, StoragePoolSpec, VolumeSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus};
use orbivisor_types::vm::{PowerState, VmPhase, VmSpec};
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Action, Principal};
use crate::backups::check_online;
use crate::ceph::{
    busy, check_busy, check_ceph_pool_free, create_exclusive, daemon_node, managed_conf, pool_node,
    replica_size, require_ceph, require_ready, status_unreachable, status_view, unfinished,
};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json, Query};
use crate::resources::{check_name, check_pool_spec, lookup};
use crate::scheduler::Inventory;
use crate::state::AppState;
use crate::vms::vm_uses_volume;

/// 파일 시스템의 기본 이름
const DEFAULT_NAME: &str = "files";
/// 노드를 고르지 않았을 때 MDS를 더하는 노드 수(active 하나와 standby 하나)
const DEFAULT_MDS: usize = 2;

/// 노드 `node`에 MDS(파일 시스템의 메타데이터 서버)를 더하는 `ceph-mds-add` Task(202). 하나가 active, 나머지는 standby다. 그 노드에
/// 이미 있으면 409 `ceph_exists`, 노드가 없거나 위트니스면 400.
#[utoipa::path(post, path = "/ceph/mds", tag = "ceph",
    request_body = CephNodeRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn add_mds(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CephNodeRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    require_feature(&state.cluster, CEPH_FS)?;
    require_ceph(&state.cluster)?;
    let node = daemon_node(&state, &req.node)?;
    let check = |ceph: &CephCluster| -> Result<(), ApiError> {
        require_ready(ceph)?;
        if ceph.status.mds.contains(&node.id) {
            return Err(ApiError::conflict(
                "ceph_exists",
                format!("node {:?} already runs a metadata server", node.name),
            ));
        }
        check_busy(&state.cluster, ceph, None)
    };
    audit.detail(format!("ceph mds add {}", node.name));
    let task = create_exclusive(&state, TaskOp::CephMdsAdd, node.id, check, |_| {}).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 노드 `key`의 MDS를 빼는 `ceph-mds-remove` Task(202). 파일 시스템이 있으면 마지막 MDS는 빼지 못하고(409 `ceph_mds_needed`),
/// standby가 남지 않게 되면 `force`가 있어야 한다(409 `ceph_limit`). 노드에 MDS가 없으면 404.
#[utoipa::path(delete, path = "/ceph/mds/{node}", tag = "ceph",
    params(("node" = String, Path, description = "node id or name"), CephRemoveQuery),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn remove_mds(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Query(q): Query<CephRemoveQuery>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    require_feature(&state.cluster, CEPH_FS)?;
    require_ceph(&state.cluster)?;
    let node = lookup::<NodeSpec>(&state.cluster, &key)?;
    check_online(&state, node.id)?;
    let check = |ceph: &CephCluster| -> Result<(), ApiError> {
        require_ready(ceph)?;
        let mds = &ceph.status.mds;
        if !mds.contains(&node.id) {
            return Err(ApiError::not_found(format!(
                "node {:?} runs no metadata server",
                node.name
            )));
        }
        if let Some(fs) = made(ceph) {
            if mds.len() == 1 {
                return Err(ApiError::conflict(
                    "ceph_mds_needed",
                    format!(
                        "this is the last metadata server and the file system {fs:?} needs one; add \
                         another one first"
                    ),
                ));
            }
            if mds.len() == 2 && !q.force {
                return Err(ApiError::conflict(
                    "ceph_limit",
                    format!(
                        "removing it leaves no standby metadata server, so the file system {fs:?} \
                         stops when the other node stops; add another one first, or pass force"
                    ),
                ));
            }
        }
        check_busy(&state.cluster, ceph, None)
    };
    audit.detail(format!(
        "ceph mds remove {}{}",
        node.name,
        if q.force { " (force)" } else { "" }
    ));
    let task = create_exclusive(&state, TaskOp::CephMdsRemove, node.id, check, |_| {}).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 파일 시스템이 다 만들어졌는지(마운트 키는 만든 뒤에만 적는다)
pub(crate) fn made(ceph: &CephCluster) -> Option<&str> {
    ceph.spec.keys.fs.as_ref().and(ceph.status.fs.as_deref())
}

/// CephFS 파일 시스템을 만들어 Orbivisor CephFS 풀 `name`(기본 `files`)으로 등록하는 `ceph-fs-create` Task(202, mon 노드에서 돈다).
/// 먼저 `mds`의 노드에 MDS를 더하고(없으면 MDS가 둘이 되게 여유 메모리가 많은 노드), RBD 클라이언트 키의 권한을 풀마다로
/// 좁힌다 — 좁히지 못하면 파일 시스템을 만들지 않는다. 클러스터에 하나만 만든다(409 `ceph_fs_exists`). 이레이저 코딩 정책은 400
/// `ceph_fs_policy`, 복제 수 규칙은 풀 만들기와 같다. 실패한 뒤 다시 부르면 이어서 한다.
#[utoipa::path(post, path = "/ceph/fs", tag = "ceph",
    request_body = CephFsRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn create_fs(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CephFsRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    require_feature(&state.cluster, CEPH_FS)?;
    let policy = req.policy.unwrap_or_default();
    if policy.failure_domain.is_topology() {
        require_feature(&state.cluster, CEPH_CRUSH_TOPOLOGY)?;
    }
    policy.validate().map_err(ApiError::bad_request)?;
    if policy.ec.is_some() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "ceph_fs_policy",
            "a file system keeps replicated copies; erasure coding is not supported",
        ));
    }
    let ceph = require_ceph(&state.cluster)?;
    require_ready(&ceph)?;
    let name = req.name.unwrap_or_else(|| DEFAULT_NAME.to_string());
    check_name(&name)?;
    let (meta, data) = fs_pools(&name);
    for pool in [&meta, &data] {
        check_ceph_pool_free(&state.cluster, pool)?;
    }
    let mut spec = pool_spec(&name, ceph.spec.keys.client_gen, managed_conf(&state));
    check_pool_spec(&state.cluster, &mut spec, true)?;
    let check = |ceph: &CephCluster| -> Result<(), ApiError> {
        require_ready(ceph)?;
        let registered = state.cluster.get_by_name::<StoragePoolSpec>(&name)?;
        if let Some(fs) = made(ceph)
            && (fs != name || registered.is_some())
        {
            return Err(ApiError::conflict(
                "ceph_fs_exists",
                format!("the Ceph cluster already has the file system {fs:?}"),
            ));
        }
        if registered.is_some() {
            return Err(ApiError::conflict(
                "pool_exists",
                format!("storage pool {name:?} already exists; choose another name"),
            ));
        }
        check_busy(&state.cluster, ceph, None)?;
        check_keys_free(&state.cluster, ceph)
    };
    check(&ceph)?;
    let mds = mds_nodes(&state, &ceph, req.mds.as_deref())?;
    let view = status_view(&state, &ceph, false).await?;
    if view.stale {
        return Err(status_unreachable(&view.error.unwrap_or_default()));
    }
    let size = replica_size(&view.report, &policy, req.size)?;
    let node = pool_node(&state, &ceph)?;
    let mut detail = format!("ceph fs create {name} size {size}");
    if !mds.is_empty() {
        let names: Vec<&str> = mds.iter().map(|(_, n)| n.as_str()).collect();
        detail.push_str(&format!(" mds {}", names.join(",")));
    }
    if let Some(c) = &policy.device_class {
        detail.push_str(&format!(" class {c}"));
    }
    if !policy.failure_domain.is_host() {
        detail.push_str(&format!(" domain {}", policy.failure_domain.crush_type()));
    }
    audit.detail(detail);
    let op = TaskOp::CephFsCreate {
        name: name.clone(),
        size,
        policy,
        mds: mds.into_iter().map(|(id, _)| id).collect(),
    };
    let task = create_exclusive(&state, op, node, check, |_| {}).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// RBD 클라이언트 키의 권한을 바꾸는 다른 Task(풀 만들기, 키 교체)가 없어야 한다(409 `ceph_busy`).
pub(crate) fn check_keys_free(cluster: &Cluster, ceph: &CephCluster) -> Result<(), ApiError> {
    if let Some(t) = unfinished(cluster, ceph.id)?.iter().find(|t| {
        matches!(
            t.spec.op,
            TaskOp::CephPoolCreate { .. }
                | TaskOp::CephKeyRotate { .. }
                | TaskOp::CephKeyRevoke { .. }
        )
    }) {
        return Err(busy(cluster, t.id, t.spec.node)?);
    }
    if ceph.spec.keys.client_next.is_some() {
        return Err(ApiError::conflict(
            "ceph_busy",
            "a Ceph client key rotation has not finished; run the rotation again first",
        ));
    }
    Ok(())
}

/// 파일 시스템 `name`의 스토리지 풀(마운트 키의 세대 `generation`, 관리 conf `conf`)
pub(crate) fn pool_spec(name: &str, generation: u32, conf: String) -> StoragePoolSpec {
    StoragePoolSpec {
        backend: PoolBackend::Cephfs {
            fs: name.to_string(),
            path: None,
            user: Some(fs_client_id(generation)),
            conf: Some(conf),
        },
        nodes: Vec::new(),
        shared: true,
        backups: false,
        folder: None,
        backup_lock_days: None,
        wipe_on_delete: Default::default(),
    }
}

/// Orbivisor가 만든 마운트 사용자의 이름(`orbivisor-fs`, `orbivisor-fs-N`)인지
pub(crate) fn our_mount_user(user: &str) -> bool {
    user == fs_client_id(0)
        || user
            .strip_prefix(&format!("{}-", fs_client_id(0)))
            .is_some_and(|n| n.parse::<u32>().is_ok())
}

/// 풀 `pool`이 Orbivisor가 만든 파일 시스템이면 그 클러스터와 파일 시스템 이름(계획 194 2부). 공유 폴더의 크기 제한과 스냅샷에는 그
/// 클러스터의 관리자 키가 든다.
pub(crate) fn managed_fs(
    cluster: &Cluster,
    pool: &StoragePool,
) -> Result<Option<(CephCluster, String)>, ClusterError> {
    let PoolBackend::Cephfs {
        fs,
        path: None,
        user: Some(user),
        ..
    } = &pool.spec.backend
    else {
        return Ok(None);
    };
    if !our_mount_user(user) {
        return Ok(None);
    }
    Ok(cluster
        .get_by_name::<CephSpec>(CEPH_NAME)?
        .filter(|c| c.status.fs.as_ref() == Some(fs))
        .map(|c| (c, fs.clone())))
}

/// RBD 클라이언트들의 Ceph 이름(지금 세대와 아직 지우지 않은 옛 세대)
pub(crate) fn rbd_entities(keys: &CephKeys) -> Vec<String> {
    std::iter::once(keys.client_gen)
        .chain(keys.client_old.iter().map(|o| o.generation))
        .map(|g| format!("client.{}", client_id(g)))
        .collect()
}

/// 관리 RBD 풀에 붙은 QEMU들([`rbd_qemus`])
pub(crate) struct RbdQemus {
    /// 켜져 있는 것
    pub(crate) on: Vec<CephWideVm>,
    /// 켜는 중인 VM: 이미 붙은 QEMU의 켠 때를 아직 적지 않았을 수 있다.
    pub(crate) starting: HashSet<Uuid>,
    /// 옮기는 중인 VM과 디스크(VM이나 Task의 id → 보일 이름): 받는 QEMU가 이미 붙었을 수 있다.
    pub(crate) moving: BTreeMap<Uuid, String>,
}

/// 관리 RBD 풀(`pools` — 스토리지 풀 이름)에 붙은 QEMU들. 떼는 중인 디스크와 옮겨 갈 풀도 본다.
pub(crate) fn rbd_qemus(cluster: &Cluster, pools: &[String]) -> Result<RbdQemus, ClusterError> {
    let (_, volumes) = cluster.list::<VolumeSpec>()?;
    let (_, vms) = cluster.list::<VmSpec>()?;
    let (_, tasks) = cluster.list::<TaskSpec>()?;
    let on_rbd: Vec<&str> = volumes
        .iter()
        .filter(|v| pools.contains(&v.spec.pool))
        .map(|v| v.name.as_str())
        .collect();
    let mut out = RbdQemus {
        on: Vec::new(),
        starting: HashSet::new(),
        moving: BTreeMap::new(),
    };
    for vm in &vms {
        let to_rbd = vm.status.migration.as_ref();
        let to_rbd = to_rbd.is_some_and(|m| m.disks.iter().any(|d| pools.contains(&d.pool)));
        if !to_rbd && !on_rbd.iter().any(|v| vm_uses_volume(vm, v)) {
            continue;
        }
        out.on.extend(CephWideVm::of(vm));
        match vm.status.phase {
            VmPhase::Migrating | VmPhase::Incoming => {
                out.moving.insert(vm.id, format!("VM {:?}", vm.name));
            }
            VmPhase::Running | VmPhase::Stopping => {}
            // 멈춘 VM은 켜고 나서야 `Running`을 적는다.
            phase if phase == VmPhase::Starting || vm.spec.power == PowerState::Running => {
                out.starting.insert(vm.id);
            }
            _ => {}
        }
    }
    for t in tasks.iter().filter(|t| !t.status.state.is_finished()) {
        if let TaskOp::VolumeMove { pool } = &t.spec.op
            && pools.contains(pool)
        {
            let volume = volumes.iter().find(|v| v.id == t.spec.target);
            let name = volume.map_or("", |v| v.name.as_str());
            out.moving.insert(t.id, format!("volume {name:?}"));
        }
    }
    Ok(out)
}

/// `wide` 가운데 아직 같은 QEMU로 켜져 있는 것
pub(crate) fn still_wide(
    cluster: &Cluster,
    mut wide: Vec<CephWideVm>,
) -> Result<Vec<CephWideVm>, ClusterError> {
    if !wide.is_empty() {
        let (_, vms) = cluster.list::<VmSpec>()?;
        let now: Vec<CephWideVm> = vms.iter().flat_map(CephWideVm::of).collect();
        wide.retain(|w| now.contains(w));
    }
    Ok(wide)
}

/// `have`에 없고 유지보수가 아닌 온라인 노드 가운데 `ok`이고 여유 메모리가 많은 것 `count`개
pub(crate) fn roomiest(
    state: &AppState,
    have: &[Uuid],
    count: usize,
    ok: impl Fn(&Node) -> bool,
) -> Result<Vec<Node>, ApiError> {
    let inv = Inventory::load(&state.cluster)?;
    let mut nodes: Vec<_> = inv
        .nodes
        .iter()
        .filter(|n| n.status.online && !n.spec.witness && !n.spec.maintenance)
        .filter(|n| !have.contains(&n.id) && ok(n))
        .map(|n| (inv.free_memory_mib(n, Uuid::nil()), n))
        .collect();
    nodes.sort_by(|(a, x), (b, y)| b.cmp(a).then_with(|| x.name.cmp(&y.name)));
    Ok(nodes
        .into_iter()
        .take(count)
        .map(|(_, n)| n.clone())
        .collect())
}

/// MDS를 더할 노드(id, 이름): 고른 노드 가운데 아직 MDS가 없는 것. 고르지 않았으면 파일 시스템을 다 만들기 전에만 MDS가
/// [`DEFAULT_MDS`]개가 되게 유지보수가 아닌 온라인 노드 가운데 여유 메모리가 많은 것을 고른다. MDS가 하나도 없게 되면 400이다.
fn mds_nodes(
    state: &AppState,
    ceph: &CephCluster,
    asked: Option<&[String]>,
) -> Result<Vec<(Uuid, String)>, ApiError> {
    let have = &ceph.status.mds;
    let mut out: Vec<(Uuid, String)> = Vec::new();
    match asked {
        Some(keys) => {
            for key in keys {
                let node = daemon_node(state, key)?;
                if !have.contains(&node.id) && !out.iter().any(|(id, _)| *id == node.id) {
                    out.push((node.id, node.name));
                }
            }
        }
        None if ceph.spec.keys.fs.is_none() => {
            let count = DEFAULT_MDS.saturating_sub(have.len());
            let picked = roomiest(state, have, count, |_| true)?;
            out.extend(picked.into_iter().map(|n| (n.id, n.name)));
        }
        None => {}
    }
    if have.is_empty() && out.is_empty() {
        return Err(ApiError::bad_request(
            "a file system needs at least one metadata server node",
        ));
    }
    Ok(out)
}
