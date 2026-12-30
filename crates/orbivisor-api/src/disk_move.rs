//! 디스크 옮기기 끝점(계획 121 설계 §5.2): `POST /volumes/{key}/move`·`/move/-preview`, Task 취소 `POST /tasks/{id}/cancel`.
//! 미리보기와 옮기기는 같은 판단([`plan_move`])을 부른다 — 웹은 그 결과를 그대로 보인다(계획 116).

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use orbivisor_types::authz::Privilege;
use orbivisor_types::node::{DISK_MOVE, ENCRYPTED_DISK_MOVE, Node, NodeSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::{
    PoolBackend, StoragePool, StoragePoolSpec, Volume, VolumeContent, VolumePhase,
    VolumeSnapshotSpec, VolumeSpec, is_shared, pool_formats, pool_state_on, pool_usable_on,
};
use orbivisor_types::task::{
    CANCEL_LABEL, CANCEL_REQUESTED, Task, TaskOp, TaskSpec, TaskState, TaskStatus,
};
use orbivisor_types::vm::{PowerState, Vm, VmPhase, VmSpec};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::lookup;
use crate::state::AppState;
use crate::tasks::create_task;
use crate::vms::vm_uses_volume;

/// `POST /volumes/{key}/move`(`/-preview`)의 본문
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveRequest {
    /// 대상 풀 이름
    pub pool: String,
}

/// 옮기는 방식
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum MoveMode {
    /// 켜진 VM이 쓰는 디스크: 그 노드에서 멈추지 않고(mirror → 갈아타기)
    Live,
    /// 꺼진 VM의 디스크·붙지 않은 볼륨: 복사해서
    Offline,
}

/// 막는 까닭 하나(옮기기 끝점은 첫 것을 그 코드로 돌려준다)
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct MoveProblem {
    pub code: String,
    pub message: String,
}

/// 옮기기 계획(`POST /volumes/{key}/move/-preview`의 답)
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct MovePlan {
    pub volume: String,
    pub mode: MoveMode,
    /// 실행할 노드(정하지 못하면 없음)
    #[schema(nullable = false)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<Uuid>,
    #[schema(nullable = false)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_name: Option<String>,
    /// 볼륨을 쓰는 VM(공유 볼륨이면 첫 VM)
    #[schema(nullable = false)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vm: Option<String>,
    pub from_pool: String,
    pub to_pool: String,
    pub from_format: ImageFormat,
    pub to_format: ImageFormat,
    pub size_bytes: u64,
    /// 대상 풀에 필요한 공간 어림(할당된 크기. 평탄화되는 연결 복제와 빈 곳까지 쓰는 복사 — 켜진 VM의 raw, 암호화 raw — 는 가상 크기)
    pub need_bytes: u64,
    /// 대상 노드가 알린 대상 풀의 남은 공간(모르면 없음)
    #[schema(nullable = false)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub available_bytes: Option<u64>,
    /// 연결 복제를 옮기면 평탄화된다
    pub flattens: bool,
    pub problems: Vec<MoveProblem>,
}

/// 볼륨을 쓰는 VM들(스펙의 디스크·떼는 중인 디스크)
fn users<'a>(vms: &'a [Vm], volume: &Volume) -> Vec<&'a Vm> {
    vms.iter()
        .filter(|vm| vm_uses_volume(vm, &volume.name))
        .collect()
}

/// VM이 켜져 있다고 볼지(켜는 중·도는 중·옮기는 중 — 꺼짐에 닿지 않았다)
fn vm_live(vm: &Vm) -> bool {
    vm.spec.power == PowerState::Running
        || !matches!(vm.status.phase, VmPhase::Stopped | VmPhase::Failed)
}

/// 옮긴 사본의 형식: 대상 풀이 지금 형식을 담으면 그대로, 아니면 그 풀의 기본(마이그레이션 `disk_moves`와 같다)
pub fn move_format(
    format: ImageFormat,
    target: &StoragePool,
    lvm_shared_qcow2: bool,
) -> ImageFormat {
    let formats = pool_formats(&target.spec.backend, lvm_shared_qcow2);
    if formats.contains(&format) {
        format
    } else {
        formats[0]
    }
}

/// `format`의 사본이 빈 곳까지 차지하는지: 켜진 VM의 디스크는 QEMU 미러가 raw 대상의 빈 곳에도 0을 쓰고(씬 풀에서도 차지한다),
/// 암호화 볼륨의 빈 곳은 암호문이 된다. qcow2는 빈 곳을 표시만 한다.
pub(crate) fn copies_holes(format: ImageFormat, live: bool, encrypted: bool) -> bool {
    format == ImageFormat::Raw && (live || encrypted)
}

/// 실행할 노드: 켜진 VM이면 그 노드, 아니면 로컬 원본은 볼륨의 노드, 공유 원본은 (VM의 노드, 요청 노드, 나머지 온라인 노드)
/// 가운데 두 풀을 모두 쓸 수 있는 첫 노드(설계 §5.3)
fn pick_node<'a>(
    nodes: &'a [Node],
    me: Uuid,
    volume: &Volume,
    vm: Option<&Vm>,
    live: bool,
    from: &StoragePool,
    to: &StoragePool,
) -> Result<&'a Node, ApiError> {
    let by_id = |id: Uuid| nodes.iter().find(|n| n.id == id);
    let both = |n: &Node| n.status.online && pool_usable_on(from, n) && pool_usable_on(to, n);
    let unusable = |n: &Node| {
        ApiError::conflict(
            "pool_unavailable",
            format!(
                "storage pool {:?} cannot be used on node {:?}, where volume {:?} is",
                to.name, n.name, volume.name
            ),
        )
    };
    if live || !is_shared(from) {
        let at = if live {
            vm.and_then(|vm| vm.status.node)
        } else {
            volume.status.node
        };
        let Some(node) = at.and_then(by_id) else {
            return Err(ApiError::conflict(
                "node_unavailable",
                format!("the node holding volume {:?} is unknown", volume.name),
            ));
        };
        if !node.status.online {
            return Err(ApiError::conflict(
                "node_unavailable",
                format!(
                    "node {:?}, which holds volume {:?}, is offline",
                    node.name, volume.name
                ),
            ));
        }
        return if both(node) {
            Ok(node)
        } else {
            Err(unusable(node))
        };
    }
    let mut order: Vec<Uuid> = Vec::new();
    order.extend(vm.and_then(|vm| vm.spec.node));
    order.push(me);
    let mut rest: Vec<Uuid> = nodes.iter().map(|n| n.id).collect();
    rest.sort();
    order.extend(rest);
    order
        .into_iter()
        .filter_map(by_id)
        .find(|n| both(n))
        .ok_or_else(|| {
            ApiError::conflict(
                "pool_unavailable",
                format!(
                    "no online node can use both storage pools {:?} and {:?}",
                    from.name, to.name
                ),
            )
        })
}

/// 두 LVM 풀이 같은 VG에 있으면 막는 까닭. 볼륨 LV는 풀과 상관없이 `opl-{id}`라 그 안에서는 사본을 만들 수 없고, 새 풀의 "남은
/// 사본"을 지우면 원본이 지워진다.
pub(crate) fn same_volume_group(from: &StoragePool, to: &StoragePool) -> Option<String> {
    let vg = |pool: &StoragePool| match &pool.spec.backend {
        PoolBackend::LvmThin { vg, .. } | PoolBackend::LvmShared { vg, .. } => Some(vg.clone()),
        _ => None,
    };
    (vg(from).is_some() && vg(from) == vg(to)).then(|| {
        format!(
            "storage pools {:?} and {:?} are in the same volume group; a disk cannot be moved between them",
            from.name, to.name
        )
    })
}

/// 볼륨 `volume`을 풀 `pool`로 옮기는 계획과 막는 까닭(설계 §5.2). 없는 풀은 404 오류다(계획을 만들 수 없다).
pub(crate) fn plan_move(
    state: &AppState,
    volume: &Volume,
    pool: &str,
) -> Result<(MovePlan, Vec<ApiError>), ApiError> {
    let cluster = &state.cluster;
    let to = cluster
        .get_by_name::<StoragePoolSpec>(pool)?
        .ok_or_else(|| ApiError::not_found(format!("storage pool {pool:?} not found")))?;
    let from = cluster.get_by_name::<StoragePoolSpec>(&volume.spec.pool)?;
    let (_, vms) = cluster.list::<VmSpec>()?;
    let (_, nodes) = cluster.list::<NodeSpec>()?;
    let (_, volumes) = cluster.list::<VolumeSpec>()?;
    let qcow2_ok = nodes.iter().all(|n| {
        n.status
            .features
            .iter()
            .any(|f| f == orbivisor_types::node::LVM_SHARED_QCOW2)
    });
    let using = users(&vms, volume);
    let vm = using.first().copied();
    let live = using.iter().any(|vm| vm_live(vm));
    let mut problems = Vec::new();
    // 공유 볼륨과 컨테이너 루트는 raw만 된다.
    let to_format = if volume.spec.shared || volume.spec.content.is_root() {
        ImageFormat::Raw
    } else {
        move_format(volume.spec.format, &to, qcow2_ok)
    };
    let flattens = volume.spec.base.is_some();
    let encrypted = volume.spec.encryption.is_some();
    // 압축하는 ZFS는 0을 담지 않으므로 암호화하지 않은 것은 할당된 크기로 본다.
    let holes = copies_holes(to_format, live, encrypted)
        && (encrypted || !matches!(to.spec.backend, PoolBackend::Zfs { .. }));
    let need_bytes = if flattens || holes {
        volume.spec.size_bytes
    } else {
        volume
            .status
            .allocated_bytes
            .unwrap_or(volume.spec.size_bytes)
    };
    let mut plan = MovePlan {
        volume: volume.name.clone(),
        mode: if live && !volume.spec.shared {
            MoveMode::Live
        } else {
            MoveMode::Offline
        },
        node: None,
        node_name: None,
        vm: vm.map(|v| v.name.clone()),
        from_pool: volume.spec.pool.clone(),
        to_pool: to.name.clone(),
        from_format: volume.spec.format,
        to_format,
        size_bytes: volume.spec.size_bytes,
        need_bytes,
        available_bytes: None,
        flattens,
        problems: Vec::new(),
    };
    if let Err(e) = require_feature(cluster, DISK_MOVE) {
        problems.push(e);
    }
    if to.name == volume.spec.pool {
        problems.push(ApiError::bad_request(format!(
            "volume {:?} is already in storage pool {:?}",
            volume.name, to.name
        )));
    } else if let Some(why) = from.as_ref().and_then(|from| same_volume_group(from, &to)) {
        problems.push(ApiError::conflict("same_volume_group", why));
    }
    if volume.spec.content == VolumeContent::Iso {
        problems.push(ApiError::bad_request("ISO volumes cannot be moved"));
    }
    if volume.spec.content.is_root() {
        problems.extend(crate::containers::check_root_pool(&to).err());
    }
    // 켜진 컨테이너의 루트는 노드 커널이 마운트하고 있다(계획 175).
    if volume.spec.content == VolumeContent::Rootfs
        && let Some(vm) = using.iter().find(|vm| vm_live(vm))
    {
        problems.extend(
            crate::containers::refuse(vm, "moving its volume while it runs; stop it first").err(),
        );
    }
    if volume.status.phase != VolumePhase::Ready {
        problems.push(ApiError::conflict(
            "volume_not_ready",
            format!("volume {:?} is still being created", volume.name),
        ));
    }
    // 암호화 볼륨(계획 145)은 새 사본도 같은 DEK로 암호화한다 — 옛 실행기는 켜진 디스크의 사본을 평문으로 만든다.
    if volume.spec.encryption.is_some()
        && let Err(e) = require_feature(cluster, ENCRYPTED_DISK_MOVE)
    {
        problems.push(e);
    }
    if let Some(child) = volumes.iter().find(|v| v.spec.base == Some(volume.id)) {
        problems.push(ApiError::conflict(
            "volume_is_base",
            format!(
                "volume {:?} is the base of linked clone {:?}; flatten its clones first",
                volume.name, child.name
            ),
        ));
    }
    let (_, snapshots) = cluster.list::<VolumeSnapshotSpec>()?;
    if snapshots.iter().any(|s| s.spec.volume == volume.id) {
        problems.push(ApiError::conflict(
            "volume_has_snapshots",
            format!(
                "volume {:?} has volume snapshots, which are not moved; delete them first",
                volume.name
            ),
        ));
    }
    for vm in &using {
        if crate::snapshots::count_snapshots(state, vm.id)? > 0 {
            problems.push(ApiError::conflict(
                "vm_has_snapshots",
                format!(
                    "VM {:?} has snapshots, which are not moved with the disk; delete them first",
                    vm.name
                ),
            ));
        }
        if let Err(e) = crate::snapshots::check_not_busy(state, vm) {
            problems.push(e);
        }
    }
    if volume.spec.shared {
        if live {
            problems.push(ApiError::conflict(
                "shared_disk",
                format!(
                    "shared volume {:?} is used by a running VM; stop every VM that uses it first",
                    volume.name
                ),
            ));
        }
        if !is_shared(&to) {
            problems.push(ApiError::bad_request(format!(
                "volume {:?} is shared; storage pool {:?} is node-local",
                volume.name, to.name
            )));
        }
    }
    if let Some(from) = &from {
        match pick_node(
            &nodes,
            state.node,
            volume,
            vm,
            plan.mode == MoveMode::Live,
            from,
            &to,
        ) {
            Ok(node) => {
                plan.node = Some(node.id);
                plan.node_name = Some(node.name.clone());
                // 크기를 알리지 않은 풀(합이 0)은 남은 공간을 모른다고 본다.
                plan.available_bytes = pool_state_on(&to, node)
                    .filter(|s| s.total_bytes > 0)
                    .map(|s| s.available_bytes);
                if let Some(available) = plan.available_bytes
                    && available < need_bytes
                {
                    problems.push(ApiError::conflict(
                        "no_capacity",
                        format!(
                            "not enough space in storage pool {:?} on node {:?}: need {need_bytes}, available {available}",
                            to.name, node.name
                        ),
                    ));
                }
            }
            Err(e) => problems.push(e),
        }
    } else {
        problems.push(ApiError::conflict(
            "pool_unavailable",
            format!(
                "storage pool {:?} of volume {:?} no longer exists",
                volume.spec.pool, volume.name
            ),
        ));
    }
    plan.problems = problems
        .iter()
        .map(|e| MoveProblem {
            code: e.code.to_string(),
            message: e.message.clone(),
        })
        .collect();
    Ok((plan, problems))
}

/// 대상 풀의 `storage.allocate`(옮긴 사본이 그 풀의 몫을 쓴다)
fn require_target(state: &AppState, principal: &Principal, pool: &str) -> Result<(), ApiError> {
    state.authz.require(
        principal,
        Privilege::StorageAllocate,
        &crate::authz::pool_target(&state.cluster, pool)?,
    )
}

/// 볼륨을 다른 풀로 옮길 계획을 미리 본다(200, 계획 121). 아무것도 바꾸지 않는다. 막는 까닭은 `problems`에 적는다.
#[utoipa::path(post, path = "/volumes/{key}/move/-preview", tag = "storage",
    params(("key" = String, Path, description = "id or name")),
    request_body = MoveRequest,
    responses((status = 200, body = MovePlan), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn preview_move(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    Json(req): Json<MoveRequest>,
) -> Result<Json<MovePlan>, ApiError> {
    let volume = lookup::<VolumeSpec>(&state.cluster, &key)?;
    require_target(&state, &principal, &req.pool)?;
    state.authz.require_shared_users(&principal, &volume.name)?;
    let (plan, _) = plan_move(&state, &volume, &req.pool)?;
    Ok(Json(plan))
}

/// 디스크 이동 Task를 만든다. 막는 까닭이 있으면 첫 것으로 거절한다. `vm_lock`을 쥔 채 부르고, 권한은 부르는 쪽이 본다(스토리지
/// 균형의 `auto`도 부른다 — 계획 192).
pub(crate) async fn begin_move(
    state: &AppState,
    volume: &Volume,
    pool: &str,
) -> Result<(Task, MoveMode), ApiError> {
    let (plan, mut problems) = plan_move(state, volume, pool)?;
    if !problems.is_empty() {
        return Err(problems.remove(0));
    }
    crate::volumes::check_not_deleting(state, volume)?;
    let node = plan.node.expect("a plan without problems has a node");
    // 같은 볼륨의 끝나지 않은 옮기기
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    if let Some(t) = tasks.iter().find(|t| {
        t.spec.target == volume.id
            && !t.status.state.is_finished()
            && matches!(t.spec.op, TaskOp::VolumeMove { .. })
    }) {
        return Err(ApiError::conflict(
            "volume_busy",
            format!(
                "volume {:?} is already being moved (task {})",
                volume.name, t.id
            ),
        ));
    }
    let task = create_task(
        &state.cluster,
        TaskOp::VolumeMove {
            pool: pool.to_string(),
        },
        volume.id,
        node,
    )
    .await?;
    Ok((task, plan.mode))
}

/// 볼륨을 다른 풀로 옮길 Task(`volume-move`)를 돌려준다(202, 계획 121). 켜진 VM이 쓰면 그 노드에서 멈추지 않고, 아니면
/// 복사해서 옮긴다. 볼륨 id·이름은 그대로다. 막는 까닭은 미리보기의 `problems`와 같다(첫 것의 코드).
#[utoipa::path(post, path = "/volumes/{key}/move", tag = "storage",
    params(("key" = String, Path, description = "id or name")),
    request_body = MoveRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn move_volume(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<MoveRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    // 같은 VM을 켜는 요청과 엇갈리지 않게 확인과 Task 만들기를 VM 쓰기와 함께 잠근다.
    let _lock = state.vm_lock.lock().await;
    let volume = lookup::<VolumeSpec>(&state.cluster, &key)?;
    require_target(&state, &principal, &req.pool)?;
    state.authz.require_shared_users(&principal, &volume.name)?;
    let (task, mode) = begin_move(&state, &volume, &req.pool).await?;
    audit.detail(format!(
        "volume {} moves from pool {} to {} ({})",
        volume.name,
        volume.spec.pool,
        req.pool,
        match mode {
            MoveMode::Live => "live",
            MoveMode::Offline => "offline",
        }
    ));
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// Task를 취소할 수 있는지(설계 §5.4): 디스크 옮기기는 끝나지 않았으면, 마이그레이션은 시작 전·줄 서기·디스크 복사 중일 때
pub(crate) fn cancellable(task: &Task) -> bool {
    if task.status.state.is_finished() {
        return false;
    }
    match &task.spec.op {
        TaskOp::VolumeMove { .. } | TaskOp::VmFtProtect => true,
        TaskOp::VmMigrate { .. } => {
            task.status.state == TaskState::Pending
                || task
                    .status
                    .progress
                    .as_ref()
                    .is_none_or(|p| matches!(p.stage.as_str(), "queued" | "copying-disks"))
        }
        _ => false,
    }
}

/// 도는 Task를 취소한다(202, 계획 121): 디스크 옮기기(`volume-move`)와 마이그레이션(`vm-migrate`)의 시작 전·`queued`·
/// `copying-disks` 단계, 무중단 이중화의 시작(`vm-ft-protect`). 실행기가 디스크 복사를 끊고 원본을 그대로 둔 채 Task를 `failed`(`task_cancelled`)로 끝낸다. 그 밖은
/// 409 `not_cancellable`. 권한은 그 Task를 만드는 권한이다(마이그레이션은 VM의 `vm.migrate`, 옮기기는 볼륨 풀의
/// `storage.allocate`).
#[utoipa::path(post, path = "/tasks/{key}/cancel", tag = "tasks",
    params(("key" = String, Path, description = "task id")),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn cancel_task(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    let task = lookup::<TaskSpec>(&state.cluster, &key)?;
    match &task.spec.op {
        TaskOp::VmMigrate { .. } => {
            let vm = lookup::<VmSpec>(&state.cluster, &task.spec.target.to_string())?;
            state.authz.require(&principal, Privilege::VmMigrate, &vm)?;
        }
        TaskOp::VmFtProtect => {
            let vm = lookup::<VmSpec>(&state.cluster, &task.spec.target.to_string())?;
            state.authz.require(&principal, Privilege::VmConfig, &vm)?;
        }
        TaskOp::VolumeMove { .. } => {
            // 옮기기를 만들 때와 같은 권한: 볼륨(주인 — 붙은 VM 또는 풀)의 `storage.allocate`, 공유 볼륨이면 쓰는 VM들의
            // 디스크 권한. 볼륨이 없으면 취소할 것도 없다.
            let Some(volume) = state.cluster.get::<VolumeSpec>(task.spec.target)? else {
                return Err(ApiError::conflict(
                    "not_cancellable",
                    "the task's volume no longer exists",
                ));
            };
            state
                .authz
                .require_volumes(&principal, [volume.name.as_str()])?;
        }
        _ => {
            return Err(ApiError::conflict(
                "not_cancellable",
                "only disk moves and migrations that are still copying disks can be cancelled",
            ));
        }
    }
    if !cancellable(&task) {
        return Err(ApiError::conflict(
            "not_cancellable",
            "only disk moves and migrations that are still copying disks can be cancelled",
        ));
    }
    let knows = state
        .cluster
        .get::<NodeSpec>(task.spec.node)?
        .is_some_and(|n| n.status.features.iter().any(|f| f == DISK_MOVE));
    if !knows {
        return Err(ApiError::conflict(
            "cluster_upgrading",
            "the node running this task cannot cancel it; upgrade it first",
        ));
    }
    // 실행기가 진행률을 함께 쓰므로 판이 어긋나면 다시 읽어 붙인다.
    let mut task = task;
    let mut tries = 0;
    loop {
        let mut labels = task.labels.clone();
        labels.insert(CANCEL_LABEL.to_string(), CANCEL_REQUESTED.to_string());
        if labels == task.labels {
            break;
        }
        match state
            .cluster
            .update_spec(task.id, Some(task.revision), labels.clone(), &task.spec)
            .await
        {
            Ok(revision) => {
                task.revision = revision;
                task.labels = labels;
                break;
            }
            Err(orbivisor_cluster::ClusterError::Rejected(
                orbivisor_cluster::types::Rejection::RevisionMismatch { .. },
            )) if tries < 10 => {
                tries += 1;
                task = lookup::<TaskSpec>(&state.cluster, &key)?;
                if !cancellable(&task) {
                    return Err(ApiError::conflict(
                        "not_cancellable",
                        "the task has moved past the stage that can be cancelled",
                    ));
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    audit.detail(format!("task {} cancel requested", task.id));
    Ok((StatusCode::ACCEPTED, Json(task)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbivisor_types::storage::{PoolBackend, StoragePoolSpec};

    fn pool(backend: PoolBackend) -> StoragePool {
        Resource::new(
            "p",
            StoragePoolSpec {
                backend,
                ..serde_json::from_value(
                    serde_json::json!({ "backend": { "kind": "dir", "path": "/x" } }),
                )
                .unwrap()
            },
        )
    }

    #[test]
    fn move_keeps_the_format_when_the_target_holds_it() {
        let dir: PoolBackend =
            serde_json::from_value(serde_json::json!({ "kind": "dir", "path": "/x" })).unwrap();
        let dir = pool(dir);
        assert_eq!(
            move_format(ImageFormat::Qcow2, &dir, false),
            ImageFormat::Qcow2
        );
        assert_eq!(move_format(ImageFormat::Raw, &dir, false), ImageFormat::Raw);
        let zfs: PoolBackend =
            serde_json::from_value(serde_json::json!({ "kind": "zfs", "dataset": "tank/vm" }))
                .unwrap();
        assert_eq!(
            move_format(ImageFormat::Qcow2, &pool(zfs), false),
            ImageFormat::Raw
        );
    }
}
