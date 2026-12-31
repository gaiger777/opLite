//! 공유 디스크(계획 121 설계 §5.5): 여러 VM이 함께 붙이는 볼륨. `PUT /volumes/{key}/shared`로 켜고 끈다.

use std::sync::Arc;

use axum::extract::{Path, State};
use orbivisor_types::node::SHARED_DISKS;
use orbivisor_types::storage::{
    StoragePoolSpec, Volume, VolumeSnapshotSpec, VolumeSpec, shared_volume_problem,
};
use orbivisor_types::vm::{PowerState, Vm, VmPhase, VmSpec};
use serde::Deserialize;
use utoipa::ToSchema;

use crate::audit::AuditNote;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::lookup;
use crate::state::AppState;
use crate::vms::vm_uses_volume;

/// `PUT /volumes/{key}/shared`의 본문
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SharedRequest {
    pub shared: bool,
}

/// 공유 디스크가 있는 VM이면 409 `shared_disk`(`doing` — 막는 동작): 스냅샷·백업·복제·내보내기·암호화는 여러 VM이 함께 쓰는
/// 디스크의 일관된 시점을 잡을 수 없다. Task를 만드는 곳(`create_task`)도 같은 규칙을 본다 — 이것은 다른 검사보다 먼저 알린다.
pub(crate) fn refuse_shared(vm: &Vm, doing: &str) -> Result<(), ApiError> {
    match vm.spec.disks.iter().find(|d| d.shared) {
        Some(d) => Err(ApiError::conflict(
            "shared_disk",
            format!(
                "VM {:?} has shared disk {:?}; {doing} is not supported for VMs with shared disks",
                vm.name, d.volume
            ),
        )),
        None => Ok(()),
    }
}

fn running(vm: &Vm) -> bool {
    vm.spec.power == PowerState::Running || vm.status.phase != VmPhase::Stopped
}

/// 볼륨을 공유 디스크로 바꾸거나 되돌린다(200, 계획 121). 공유 볼륨은 여러 VM이 함께 붙이고(QEMU `share-rw`, 호스트 캐시
/// 없음, 범주 없는 SELinux 라벨) 그 VM들은 스냅샷·백업·복제·내보내기를 하지 않는다. 켜려면 공유 풀의 raw 디스크이고
/// 암호화·연결 복제·볼륨 스냅샷이 없어야 한다(400·409 `volume_has_snapshots`). 끄려면 붙은 VM이 하나 이하여야 한다(409
/// `volume_in_use`). 붙은 VM이 켜져 있으면 409 `vm_running`(QEMU가 연 방식은 켜는 동안 바꿀 수 없다). 볼륨 풀의
/// `storage.allocate`(경로표).
#[utoipa::path(put, path = "/volumes/{key}/shared", tag = "storage",
    params(("key" = String, Path, description = "id or name")),
    request_body = SharedRequest,
    responses((status = 200, body = Volume), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn set_volume_shared(
    State(state): State<Arc<AppState>>,
    principal: crate::auth::Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<SharedRequest>,
) -> Result<Json<Volume>, ApiError> {
    require_feature(&state.cluster, SHARED_DISKS)?;
    // VM 스펙(디스크의 공유 표시)을 함께 바꾸므로 VM 쓰기와 함께 잠근다.
    let _lock = state.vm_lock.lock().await;
    let mut volume = lookup::<VolumeSpec>(&state.cluster, &key)?;
    // 공유 볼륨의 주인은 풀이라 쓰는 VM들의 디스크 권한도 본다(계획 121 보안 검토).
    state.authz.require_shared_users(&principal, &volume.name)?;
    if volume.spec.shared == req.shared {
        return Ok(Json(redacted(volume)));
    }
    crate::dr::replica::check_volume(&state.cluster, &volume)?;
    let (_, vms) = state.cluster.list::<VmSpec>()?;
    let users: Vec<&Vm> = vms
        .iter()
        .filter(|vm| vm_uses_volume(vm, &volume.name))
        .collect();
    if let Some(vm) = users.iter().find(|vm| running(vm)) {
        return Err(ApiError::conflict(
            "vm_running",
            format!(
                "volume {:?} is used by running VM {:?}; stop it first",
                volume.name, vm.name
            ),
        ));
    }
    if req.shared {
        let pool = state
            .cluster
            .get_by_name::<StoragePoolSpec>(&volume.spec.pool)?
            .ok_or_else(|| {
                ApiError::conflict(
                    "pool_unavailable",
                    "the volume's storage pool no longer exists",
                )
            })?;
        if let Some(problem) = shared_volume_problem(&volume.spec, &pool) {
            return Err(ApiError::bad_request(problem));
        }
        let (_, snapshots) = state.cluster.list::<VolumeSnapshotSpec>()?;
        if snapshots.iter().any(|s| s.spec.volume == volume.id) {
            return Err(ApiError::conflict(
                "volume_has_snapshots",
                format!(
                    "volume {:?} has volume snapshots; delete them first",
                    volume.name
                ),
            ));
        }
        for vm in &users {
            crate::ft_api::check_free(vm)?;
            if vm.spec.template {
                return Err(ApiError::conflict(
                    "shared_disk",
                    format!("volume {:?} belongs to template {:?}", volume.name, vm.name),
                ));
            }
            if crate::snapshots::count_snapshots(&state, vm.id)? > 0 {
                return Err(ApiError::conflict(
                    "vm_has_snapshots",
                    format!("VM {:?} has snapshots; delete them first", vm.name),
                ));
            }
        }
    } else if users.len() > 1 {
        return Err(ApiError::conflict(
            "volume_in_use",
            format!(
                "volume {:?} is attached to {} VMs; detach it from all but one first",
                volume.name,
                users.len()
            ),
        ));
    }
    volume.spec.shared = req.shared;
    volume.revision = state
        .cluster
        .update_spec(
            volume.id,
            Some(volume.revision),
            volume.labels.clone(),
            &volume.spec,
        )
        .await?;
    // 붙은 VM 스펙의 디스크 표시를 볼륨에 맞춘다(배타 값·reconciler가 본다).
    for vm in users {
        let mut spec = vm.spec.clone();
        for d in spec.disks.iter_mut().filter(|d| d.volume == volume.name) {
            d.shared = req.shared;
        }
        state
            .cluster
            .update_spec(vm.id, Some(vm.revision), vm.labels.clone(), &spec)
            .await?;
    }
    audit.detail(format!(
        "volume {} shared {}",
        volume.name,
        if req.shared { "on" } else { "off" }
    ));
    Ok(Json(redacted(volume)))
}

/// 답에서 감싼 DEK(계획 103)를 뺀 볼륨
fn redacted(mut volume: Volume) -> Volume {
    if let Some(e) = volume.spec.encryption.as_mut() {
        e.redact();
    }
    volume
}
