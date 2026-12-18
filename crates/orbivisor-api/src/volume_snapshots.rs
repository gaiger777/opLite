//! 볼륨 스냅샷(계획 88 §7.3): 볼륨 하나의 스냅샷을 찍고 지운다. 찍기·지우기는 볼륨의 Task 줄(쓰는 VM이 있으면 그 VM의
//! 줄)에서 Task `volume-snapshot`·`volume-snapshot-delete`가 한다. 스냅샷에서 새 볼륨을 만드는 것은 `POST /volumes`의
//! `source`다(`volumes.rs`). 목록·하나 읽기는 `resources.rs`의 `list_and_get!`.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use orbivisor_types::authz::Privilege;
use orbivisor_types::node::VOLUME_SNAPSHOTS;
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{
    StoragePool, Volume, VolumePhase, VolumeSnapshot, VolumeSnapshotSpec, VolumeSnapshotState,
    VolumeSpec, pool_kind_supports_snapshots,
};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus};
use orbivisor_types::vm::{Vm, VmPhase, VmSpec};
use serde::Deserialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::authz::{Found, Owned, Owners};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::{check_name, lookup};
use crate::snapshots::{check_not_busy, vm_placement};
use crate::state::AppState;
use crate::tasks::create_task;
use crate::vms::vm_uses_volume;
use crate::volumes::{find_pool, volume_node};

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateVolumeSnapshotRequest {
    /// 스냅샷 이름(종류 안에서 하나 — CSI는 `snapshot-<uid>`)
    pub name: String,
    /// 찍을 볼륨(id 또는 이름)
    pub volume: String,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
}

/// 볼륨 `volume`을 다룰 권한: 볼륨의 주인(붙은 VM 또는 풀)을 볼 수 있고(없으면 404) 그 풀에 `storage.allocate`가 있다.
/// 스냅샷·복사는 볼륨의 내용을 새 객체로 옮기므로 풀의 몫만이 아니라 볼륨을 볼 수 있어야 한다.
pub(crate) fn require_volume_data(
    state: &AppState,
    principal: &Principal,
    volume: &Volume,
) -> Result<(), ApiError> {
    let missing = format!("volume {:?} not found", volume.name);
    state.authz.require(
        principal,
        Privilege::SystemRead,
        &Found {
            owned: Owned::object(Owners::around_volume(
                &state.cluster,
                &crate::authz::VolumeSpecRef::of(&volume.name, &volume.spec),
            )?),
            missing: missing.clone(),
        },
    )?;
    state.authz.require(
        principal,
        Privilege::StorageAllocate,
        &Found {
            owned: Owned::object(Owners::around_volume_snapshot(&state.cluster, volume.id)?),
            missing,
        },
    )
}

/// 풀이 이 볼륨의 스냅샷을 담지 못하면 400 `snapshot_unsupported`(공유 LVM, 파일 풀의 raw — CSI는 그 StorageClass의
/// 스냅샷을 거절로 본다).
pub(crate) fn check_snapshot_support(pool: &StoragePool, volume: &Volume) -> Result<(), ApiError> {
    if pool_kind_supports_snapshots(&pool.spec.backend, volume.spec.format) {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::BAD_REQUEST,
        "snapshot_unsupported",
        format!(
            "storage pool {:?} cannot snapshot {} volume {:?}",
            pool.name,
            serde_json::to_value(volume.spec.format)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default(),
            volume.name
        ),
    ))
}

/// 볼륨을 디스크로 쓰는 VM(떼는 중인 것 포함)
pub(crate) fn volume_user<'a>(vms: &'a [Vm], volume: &str) -> Option<&'a Vm> {
    vms.iter().find(|vm| vm_uses_volume(vm, volume))
}

/// 볼륨 Task(스냅샷·복사)를 실행할 노드: 쓰는 VM이 켜져 있으면 그 VM의 노드(qcow2는 QMP로 찍는다), 아니면 볼륨의 노드
pub(crate) fn volume_task_node(
    state: &AppState,
    volume: &Volume,
    user: Option<&Vm>,
) -> Result<Uuid, ApiError> {
    match user
        .filter(|vm| vm.status.phase == VmPhase::Running)
        .and_then(|vm| vm_placement(&state.cluster, Some(state.node), vm))
    {
        Some(node) => Ok(node),
        None => volume_node(state, volume),
    }
}

/// 볼륨 하나의 스냅샷을 찍을 Task(`volume-snapshot`)를 돌려준다(202, 대상은 새 스냅샷). 볼륨이 아직 만들어지는 중이면
/// 409 `volume_not_ready`, ISO면 400, 풀이 담지 못하면 400 `snapshot_unsupported`, 쓰는 VM이 켜지거나 꺼지는 중이면
/// 409 `vm_busy`. 게스트를 얼리지 않는다(충돌 일관). 모든 노드가 `volume-snapshots`를 알아야 한다(409 `cluster_upgrading`).
#[utoipa::path(post, path = "/volume-snapshots", tag = "storage",
    request_body = CreateVolumeSnapshotRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_volume_snapshot(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CreateVolumeSnapshotRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, VOLUME_SNAPSHOTS)?;
    check_name(&req.name)?;
    let volume = lookup::<VolumeSpec>(&state.cluster, &req.volume)?;
    require_volume_data(&state, &principal, &volume)?;
    // 울타리 토큰(계획 88)은 울타리 안의 볼륨만 찍고, 스냅샷에 울타리 레이블을 붙인다.
    let fence = crate::fence::of(&state, &principal)?;
    crate::fence::require_inside(
        fence.as_ref(),
        &format!("volume {:?}", volume.name),
        &volume.labels,
    )?;
    let mut labels = req.labels;
    crate::fence::label_new(fence.as_ref(), &mut labels)?;
    if !volume.spec.content.is_disk() {
        return Err(ApiError::bad_request("ISO volumes cannot be snapshotted"));
    }
    if volume.status.phase != VolumePhase::Ready {
        return Err(ApiError::conflict(
            "volume_not_ready",
            format!("volume {:?} is still being created", volume.name),
        ));
    }
    crate::volumes::check_not_deleting(&state, &volume)?;
    let pool = find_pool(&state, &volume.spec.pool)?;
    check_snapshot_support(&pool, &volume)?;
    // 공유 LVM qcow2(계획 91-3): 그것을 아는 노드만 찍고, 스냅샷 자리를 잡을 공간이 VG에 없으면 507.
    if crate::snapshot_reserve::needs_reserve(&pool, &volume) {
        require_feature(&state.cluster, orbivisor_types::node::LVM_SHARED_QCOW2)?;
        let adding = crate::snapshot_reserve::Adding {
            snapshots: 1,
            vmstate_bytes: 0,
        };
        let disks = [(volume.clone(), pool.clone())];
        let reserves = crate::snapshot_reserve::reserves(&state.cluster, &disks, adding)?;
        crate::snapshot_reserve::check_room(&state.cluster, &reserves)?;
    }
    if state
        .cluster
        .get_by_name::<VolumeSnapshotSpec>(&req.name)?
        .is_some()
    {
        return Err(ApiError::conflict(
            "name_taken",
            format!("volume snapshot {:?} already exists", req.name),
        ));
    }
    // 같은 VM을 켜거나 끄는 요청과 엇갈리지 않게 확인과 Task 만들기를 VM 쓰기와 함께 잠근다.
    let _lock = state.vm_lock.lock().await;
    let (_, vms) = state.cluster.list::<VmSpec>()?;
    let user = volume_user(&vms, &volume.name);
    if let Some(vm) = user {
        check_not_busy(&state, vm)?;
    }
    let node = volume_task_node(&state, &volume, user)?;
    let mut snapshot: VolumeSnapshot =
        Resource::new(req.name, VolumeSnapshotSpec { volume: volume.id });
    snapshot.labels = labels;
    state.cluster.create(&snapshot).await?;
    let task = match create_task(&state.cluster, TaskOp::VolumeSnapshot, snapshot.id, node).await {
        Ok(task) => task,
        Err(e) => {
            let _ = state
                .cluster
                .delete::<VolumeSnapshotSpec>(snapshot.id, None)
                .await;
            return Err(e);
        }
    };
    audit.detail(format!(
        "volume snapshot {} of {}",
        snapshot.name, volume.name
    ));
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 볼륨 스냅샷을 지울 Task(`volume-snapshot-delete`)를 돌려준다(202). 아직 찍는 중이면 409 `snapshot_not_ready`,
/// 쓰는 VM이 켜지거나 꺼지는 중이면 409 `vm_busy`. 찍지 못한(`failed`) 스냅샷도 지운다(남았을지 모르는 태그도).
#[utoipa::path(delete, path = "/volume-snapshots/{key}", tag = "storage",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_volume_snapshot(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, VOLUME_SNAPSHOTS)?;
    let snapshot = lookup::<VolumeSnapshotSpec>(&state.cluster, &key)?;
    if snapshot.status.state == VolumeSnapshotState::Creating {
        return Err(ApiError::conflict(
            "snapshot_not_ready",
            format!("volume snapshot {:?} is still being taken", snapshot.name),
        ));
    }
    let _lock = state.vm_lock.lock().await;
    let node = match state.cluster.get::<VolumeSpec>(snapshot.spec.volume)? {
        Some(volume) => {
            let (_, vms) = state.cluster.list::<VmSpec>()?;
            let user = volume_user(&vms, &volume.name);
            if let Some(vm) = user {
                check_not_busy(&state, vm)?;
            }
            volume_task_node(&state, &volume, user)?
        }
        // 볼륨이 없으면(지울 수 없게 막았지만 옛 기록) 리소스만 지운다.
        None => state.node,
    };
    let task = create_task(
        &state.cluster,
        TaskOp::VolumeSnapshotDelete,
        snapshot.id,
        node,
    )
    .await?;
    audit.detail(format!("volume snapshot delete {}", snapshot.name));
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 볼륨의 스냅샷 이름(이름 순). 볼륨 지우기가 409 `volume_has_snapshots`로 알린다.
pub(crate) fn snapshots_of(state: &AppState, volume: Uuid) -> Result<Vec<String>, ApiError> {
    let (_, snapshots) = state.cluster.list::<VolumeSnapshotSpec>()?;
    let mut names: Vec<String> = snapshots
        .into_iter()
        .filter(|s| s.spec.volume == volume)
        .map(|s| s.name)
        .collect();
    names.sort_unstable();
    Ok(names)
}
