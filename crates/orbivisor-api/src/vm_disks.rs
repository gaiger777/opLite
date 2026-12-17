//! 볼륨 붙이기·떼기 끝점(계획 88 §7.2): `POST /vms/{key}/disks`·`DELETE /vms/{key}/disks/{volume}`. 쿠버네티스 CSI
//! attacher가 부르는 멱등 끝점이다 — 스펙에 디스크 한 줄을 더하거나 빼는 것을 `PUT /vms/{key}`와 같은 길(검사·실행 중이면
//! `vm-hotplug` Task)로 쓰고, 권한은 VM의 `vm.disk`(또는 `vm.config`)와 볼륨 풀의 `storage.allocate`다.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use orbivisor_types::authz::Privilege;
use orbivisor_types::node::DISK_ATTACH;
use orbivisor_types::storage::VolumeSpec;
use orbivisor_types::task::{TaskOp, TaskSpec};
use orbivisor_types::vm::{DiskBus, DiskSpec, PowerState, Vm, VmSpec, Wwn};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::lookup;
use crate::revision::TASK;
use crate::state::AppState;
use crate::vms::{hide_node_reasons, start_hotplug, vm_uses_volume, write_spec};

/// `POST /vms/{key}/disks` 본문
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AttachDiskRequest {
    /// 붙일 볼륨의 id 또는 이름
    pub volume: String,
    /// 디스크 버스. 없으면 VM에 virtio-scsi 컨트롤러가 있으면(`scsi_controller`이거나 scsi 디스크가 있음) `scsi`, 아니면
    /// `virtio-blk`다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub bus: Option<DiskBus>,
    /// 게스트가 보는 serial. 없으면 `ov` + 볼륨 id 16진 뒤 18자다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub serial: Option<String>,
    /// 게스트가 보는 WWN(`"0x5…"`, scsi만). 없으면 scsi 디스크에 `0x5` + 볼륨 id 16진 뒤 15자다.
    #[serde(default)]
    #[schema(value_type = Option<String>, nullable = false, example = "0x5000000000000001")]
    pub wwn: Option<Wwn>,
    /// 읽기 전용으로 붙인다.
    #[serde(default)]
    pub read_only: bool,
}

/// 붙이기·떼기의 답: 다룬 디스크와 실행 중인 VM에 적용하는 `vm-hotplug` Task(있을 때만)
#[derive(Debug, Serialize, ToSchema)]
pub struct DiskChange {
    pub disk: DiskSpec,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub task: Option<Uuid>,
}

/// 볼륨 id의 16진 32자
fn hex(id: Uuid) -> String {
    id.simple().to_string()
}

/// 서버가 채우는 serial(설계 §6): `ov` + 볼륨 id 16진 뒤 18자(virtio-blk serial 상한 20바이트). 볼륨 id는 v7이라 앞쪽은
/// ms 시각이고 같은 ms 안에서는 뒤쪽 카운터·난수만 다르다 — 뒤를 써야 같은 ms에 만든 볼륨끼리 겹치지 않는다.
pub(crate) fn default_serial(volume: Uuid) -> String {
    format!("ov{}", &hex(volume)[32 - 18..])
}

/// 서버가 채우는 WWN(설계 §6): NAA-5 — `0x5` + 볼륨 id 16진 뒤 15자([`default_serial`]처럼 뒤쪽)
pub(crate) fn default_wwn(volume: Uuid) -> Wwn {
    Wwn(u64::from_str_radix(&format!("5{}", &hex(volume)[32 - 15..]), 16).expect("hex"))
}

/// 이 끝점의 VM 권한: `vm.disk` 또는 `vm.config`(경로표는 보기만 본다 — 볼 수 없으면 404). 없으면 403.
fn require_vm_disk(state: &AppState, principal: &Principal, vm: &Vm) -> Result<(), ApiError> {
    let set = state.authz.effective(principal, vm)?;
    if set.contains(Privilege::VmDisk) || set.contains(Privilege::VmConfig) {
        Ok(())
    } else {
        Err(ApiError::forbidden())
    }
}

/// VM의 끝나지 않은 `vm-hotplug` Task
fn hotplug_task(state: &AppState, vm: &Vm) -> Result<Option<Uuid>, ApiError> {
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    Ok(tasks
        .iter()
        .find(|t| {
            t.spec.target == vm.id
                && t.spec.op == TaskOp::VmHotplug
                && !t.status.state.is_finished()
        })
        .map(|t| t.id))
}

fn task_header(task: Option<Uuid>) -> HeaderMap {
    let mut headers = HeaderMap::new();
    if let Some(task) = task {
        headers.insert(
            TASK,
            HeaderValue::from_str(&task.to_string()).expect("uuid"),
        );
    }
    headers
}

fn task_of(headers: &HeaderMap) -> Option<Uuid> {
    headers
        .get(TASK)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
}

/// 같은 볼륨이 다른 VM에 붙어 있으면 409 `volume_in_use`(`details.vm` — 그 VM 이름)
fn check_not_elsewhere(state: &AppState, vm: &Vm, volume: &str) -> Result<(), ApiError> {
    let (_, vms) = state.cluster.list::<VmSpec>()?;
    if let Some(other) = vms
        .iter()
        .find(|v| v.id != vm.id && vm_uses_volume(v, volume))
    {
        let mut e = ApiError::conflict(
            "volume_in_use",
            format!(
                "volume {volume:?} is attached to VM {:?}; detach it there first",
                other.name
            ),
        );
        e.details = Some(serde_json::json!({ "vm": other.name }));
        return Err(e);
    }
    Ok(())
}

/// VM에 볼륨을 디스크로 붙인다(스펙 디스크 목록 끝에 한 줄). 실행 중이면 `vm-hotplug` Task로 바로 붙이고(scsi LUN은
/// 루트 포트 없이, virtio-blk는 빈 루트 포트) 그 id를 답의 `task`와 머리 `orbivisor-task`로 준다. 꺼진 VM은 스펙만 쓴다.
/// `serial`·`wwn`을 주지 않으면 서버가 볼륨 id에서 채운다(`ov` + 16진 뒤 18자, scsi WWN `0x5` + 뒤 15자).
///
/// 멱등: 같은 VM에 이미 붙었으면(준 `bus`·`serial`·`wwn`·`read_only`가 붙은 것과 같으면) 200으로 그 디스크와 끝나지 않은
/// 핫플러그 Task를 돌려준다. 다르게 붙었으면 409 `volume_in_use`, 다른 VM에 붙었으면 409 `volume_in_use`(`details.vm`).
/// 그 밖의 검사는 `PUT /vms/{key}`와 같다(컨트롤러 없이 켠 VM의 scsi 409 `hotplug_unavailable`, 앞 핫플러그가 도는 중
/// 409 `vm_busy`, 템플릿 409 `vm_is_template` …). 권한은 VM의 `vm.disk` 또는 `vm.config`와 볼륨 풀의 `storage.allocate`,
/// 모든 노드가 `disk-attach`를 알아야 한다(409 `cluster_upgrading`).
#[utoipa::path(post, path = "/vms/{key}/disks", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    request_body = AttachDiskRequest,
    responses(
        (status = 200, body = DiskChange, headers(
            ("orbivisor-task" = String, description = "id of the vm-hotplug task that adds the disk to the running VM (only when there is one)"),
        )),
        (status = "4XX", body = crate::error::ErrorBody),
    ))]
pub async fn attach_disk(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<AttachDiskRequest>,
) -> Result<(HeaderMap, Json<DiskChange>), ApiError> {
    require_feature(&state.cluster, DISK_ATTACH)?;
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    require_vm_disk(&state, &principal, &vm)?;
    let volume = lookup::<VolumeSpec>(&state.cluster, &req.volume)?;
    // 울타리 토큰(계획 88 §7.5 c)은 울타리 안의 볼륨만 붙인다(VM은 경로표가 봤다).
    crate::fence::require_inside(
        crate::fence::of(&state, &principal)?.as_ref(),
        &format!("volume {:?}", volume.name),
        &volume.labels,
    )?;
    // 공유 볼륨(계획 121)은 다른 VM에 붙어 있어도 된다.
    if !volume.spec.shared {
        check_not_elsewhere(&state, &vm, &volume.name)?;
    }
    if let Some(disk) = vm.spec.disks.iter().find(|d| d.volume == volume.name) {
        let same = req.bus.is_none_or(|b| b == disk.bus)
            && req
                .serial
                .as_ref()
                .is_none_or(|s| Some(s) == disk.serial.as_ref())
            && req.wwn.is_none_or(|w| Some(w) == disk.wwn)
            && req.read_only == disk.read_only;
        if !same {
            return Err(ApiError::conflict(
                "volume_in_use",
                format!(
                    "volume {:?} is already attached to VM {:?} with a different bus, serial, WWN or read_only",
                    volume.name, vm.name
                ),
            ));
        }
        let task = hotplug_task(&state, &vm)?;
        return Ok((
            task_header(task),
            Json(DiskChange {
                disk: disk.clone(),
                task,
            }),
        ));
    }
    state
        .authz
        .require_volumes(&principal, [volume.name.as_str()])?;
    let bus = req.bus.unwrap_or(if vm.spec.wants_scsi_controller() {
        DiskBus::Scsi
    } else {
        DiskBus::VirtioBlk
    });
    let wwn = match (req.wwn, bus) {
        (None, DiskBus::Scsi) => Some(default_wwn(volume.id)),
        (wwn, _) => wwn,
    };
    let disk = DiskSpec {
        shared: volume.spec.shared,
        volume: volume.name.clone(),
        bus,
        boot_order: None,
        serial: Some(req.serial.unwrap_or_else(|| default_serial(volume.id))),
        wwn,
        read_only: req.read_only,
    };
    let picks = vm.spec.power == PowerState::Running && vm.spec.node.is_none();
    let (headers, vm) = write_spec(&state, &key, None, picks, |current| {
        let mut spec = current.spec.clone();
        if !spec.disks.iter().any(|d| d.volume == disk.volume) {
            spec.disks.push(disk.clone());
        }
        Ok((spec, current.labels.clone()))
    })
    .await
    .map_err(|e| hide_node_reasons(&state, &principal, e))?;
    audit.detail(format!(
        "vm disk attach {} {} ({})",
        vm.name,
        disk.volume,
        serde_json::to_value(disk.bus)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default()
    ));
    let task = task_of(&headers);
    Ok((headers, Json(DiskChange { disk, task })))
}

/// VM에서 볼륨의 디스크를 뗀다(볼륨은 남는다). 실행 중이면 `vm-hotplug` Task로 바로 떼고 그 id를 답의 `task`와 머리
/// `orbivisor-task`로 준다: 실행 중 붙인 디스크와 scsi 디스크(켤 때 단 것도)는 **가운데서도** 뗀다(뒤 디스크의 QEMU 번호·
/// LUN은 그대로). 켤 때 단 virtio-blk·SATA 디스크는 409 `vm_running`이다. 게스트가 시간 안에 내려 주지 않은 디스크는 스펙에서
/// 빠진 채 QEMU에 남는다(`status.hardware.unplugging`) — 다시 부르면 떼기를 다시 해 보는 Task를 돌려준다.
///
/// 멱등: 스펙에 없고 도는 QEMU에도 없으면 204다. 권한은 VM의 `vm.disk` 또는 `vm.config`, 모든 노드가 `disk-attach`를
/// 알아야 한다(409 `cluster_upgrading`).
#[utoipa::path(delete, path = "/vms/{key}/disks/{volume}", tag = "vms",
    params(
        ("key" = String, Path, description = "id or name"),
        ("volume" = String, Path, description = "volume id or name"),
    ),
    responses(
        (status = 200, body = DiskChange, headers(
            ("orbivisor-task" = String, description = "id of the vm-hotplug task that removes the disk from the running VM (only when there is one)"),
        )),
        (status = 204, description = "the volume is not attached to the VM"),
        (status = "4XX", body = crate::error::ErrorBody),
    ))]
pub async fn detach_disk(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path((key, volume)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    require_feature(&state.cluster, DISK_ATTACH)?;
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    require_vm_disk(&state, &principal, &vm)?;
    // 지운 볼륨도 이름으로 뗀다.
    let name = match lookup::<VolumeSpec>(&state.cluster, &volume) {
        Ok(v) => v.name,
        Err(e) if e.status == StatusCode::NOT_FOUND => volume,
        Err(e) => return Err(e),
    };
    if let Some(disk) = vm.spec.disks.iter().find(|d| d.volume == name).cloned() {
        let picks = vm.spec.power == PowerState::Running && vm.spec.node.is_none();
        let (headers, vm) = write_spec(&state, &key, None, picks, |current| {
            let mut spec = current.spec.clone();
            spec.disks.retain(|d| d.volume != name);
            Ok((spec, current.labels.clone()))
        })
        .await
        .map_err(|e| hide_node_reasons(&state, &principal, e))?;
        audit.detail(format!("vm disk detach {} {name}", vm.name));
        let task = task_of(&headers);
        return Ok((headers, Json(DiskChange { disk, task })).into_response());
    }
    // 스펙에서는 빠졌으나 도는 QEMU가 아직 쥔 디스크: 떼는 Task(도는 것이 없으면 새로)
    let held = vm
        .status
        .hardware
        .as_ref()
        .and_then(|hw| hw.disks.iter().find(|d| d.volume == name))
        .cloned();
    let Some(disk) = held else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let task = match hotplug_task(&state, &vm)? {
        Some(task) => task,
        None => start_hotplug(&state, &vm).await?.id,
    };
    audit.detail(format!("vm disk detach {} {name} (retry)", vm.name));
    Ok((
        task_header(Some(task)),
        Json(DiskChange {
            disk,
            task: Some(task),
        }),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 설계 §6: serial은 `ov` + 볼륨 id 16진 뒤 18자(20자), WWN은 NAA-5 `0x5` + 뒤 15자
    #[test]
    fn default_ids_come_from_the_volume_id() {
        let id: Uuid = "0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b".parse().unwrap();
        assert_eq!(default_serial(id), "ov5f8a9b0c1d2e3f4a5b");
        assert_eq!(default_serial(id).len(), 20);
        assert!(orbivisor_types::vm::valid_disk_serial(&default_serial(id)));
        assert_eq!(default_wwn(id), Wwn(0x5a9b_0c1d_2e3f_4a5b));
        assert!(default_wwn(id).is_naa5());
    }

    /// 볼륨 id는 v7(앞 48비트가 ms 시각, 같은 ms 안에서는 뒤쪽 카운터만 하나씩 는다)이라 같은 ms에 만든 볼륨들도
    /// serial·WWN이 겹치지 않아야 한다.
    #[test]
    fn volumes_made_in_the_same_millisecond_get_different_ids() {
        let ids: Vec<Uuid> = (0..64).map(|_| Uuid::now_v7()).collect();
        let serials: std::collections::HashSet<_> =
            ids.iter().map(|&id| default_serial(id)).collect();
        let wwns: std::collections::HashSet<_> = ids.iter().map(|&id| default_wwn(id).0).collect();
        assert_eq!((serials.len(), wwns.len()), (ids.len(), ids.len()));
    }
}
