//! 무중단 이중화(FT, 계획 177)를 켜고 끄고 푸는 경로와, FT VM에 하지 못하는 작업을 막는 검사. 판정은 [`crate::ft`]가 한다.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::authz::Privilege;
use orbivisor_types::authz_eval::AuthzTarget;
use orbivisor_types::ft::{
    FtEvent, FtFailover, FtReason, FtRefusal, FtRule, FtState, FtStatus, VmFt, ft_allows, step,
};
use orbivisor_types::node::{NodeSpec, VM_FT};
use orbivisor_types::resource::{Resource, ResourceSpec};
use orbivisor_types::snapshot::SnapshotSpec;
use orbivisor_types::storage::{StoragePoolSpec, Volume, VolumeSnapshotSpec, VolumeSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus, now_ms};
use orbivisor_types::vm::{Vm, VmSpec, VmStatus};
use serde_json::json;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::authz::AuthzObject;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::lookup;
use crate::revision::WARNING;
use crate::scheduler::Inventory;
use crate::state::AppState;
use crate::tasks::create_task;
use crate::tasks::ft_protect::{FT_VM_LABEL, held};
use crate::vms::{hide_node_reasons, is_stopped, public_vm, vm_uses_volume, write_spec};

const CATCH_UP: Duration = Duration::from_secs(5);
const RESTART: &str = "restart the VM to start its fault tolerance; it runs unprotected until then";

/// 이중화가 켜졌거나, 껐어도 짝이나 합칠 것이 남았다.
fn holds(vm: &Vm) -> bool {
    let left = |ft: &FtStatus| ft.secondary.is_some() || held(ft).next().is_some();
    vm.spec.ft.is_some() || vm.status.ft_busy() || vm.status.ft.as_ref().is_some_and(left)
}

fn active(vm: &Vm, what: &str) -> ApiError {
    ApiError::conflict(
        "ft_active",
        format!(
            "VM {:?} is fault tolerant, so {what}; turn off fault tolerance first",
            vm.name
        ),
    )
}

/// 볼륨 `id`를 보조나 합칠 것으로 쥔 VM
pub(crate) fn keeper(vms: &[Vm], id: Uuid) -> Option<&Vm> {
    let keeps = |vm: &&Vm| vm.status.ft.iter().flat_map(held).any(|v| v == id);
    vms.iter().find(keeps)
}

pub(crate) fn kept(volume: &str, vm: &str) -> ApiError {
    ApiError::conflict(
        "volume_in_use",
        format!("volume {volume:?} belongs to the fault tolerance of VM {vm:?}"),
    )
}

/// 보조의 볼륨은(만드는 중이거나 버릴 것도) VM에 붙이지 못한다.
pub(crate) fn check_attach(vms: &[Vm], volume: &Volume) -> Result<(), ApiError> {
    if let Some(vm) = keeper(vms, volume.id) {
        return Err(kept(&volume.name, &vm.name));
    }
    let Some(label) = volume.labels.get(FT_VM_LABEL) else {
        return Ok(());
    };
    let owner = vms.iter().find(|vm| vm.id.to_string() == *label);
    match owner {
        // 진 주의 디스크였다가 다시 스펙에 든 것은 그 VM의 것이다.
        Some(vm) if vm_uses_volume(vm, &volume.name) => Ok(()),
        _ => Err(kept(&volume.name, owner.map_or(label, |vm| &vm.name))),
    }
}

/// 디스크의 성질을 바꾸는 일은 이중화를 끈 뒤에만
pub(crate) fn check_free(vm: &Vm) -> Result<(), ApiError> {
    match holds(vm) {
        true => Err(active(vm, "its disks cannot change")),
        false => Ok(()),
    }
}

/// 켜는 데 걸리는 것이 있으면 이름과 함께 409 `ft_conflict`
pub(crate) fn check_conflicts(
    cluster: &Cluster,
    vm: Uuid,
    spec: &VmSpec,
    inv: &Inventory,
) -> Result<(), ApiError> {
    let Some(ft) = &spec.ft else {
        return Ok(());
    };
    let node = |id: Uuid| inv.nodes.iter().any(|n| n.id == id);
    if let Some(id) = ft.secondary_node.filter(|id| !node(*id)) {
        return Err(ApiError::bad_request(format!("node {id} not found")));
    }
    if ft.secondary_node.is_some() && ft.secondary_node == spec.node {
        return Err(ApiError::bad_request(
            "the standby must run on another node than the VM",
        ));
    }
    let pool = |id: Uuid| inv.pools.iter().any(|p| p.id == id);
    if let Some(id) = ft.pool.filter(|id| !pool(*id)) {
        return Err(ApiError::bad_request(format!(
            "storage pool {id} not found"
        )));
    }
    let used = |v: &&Volume| spec.disks.iter().any(|d| d.volume == v.name);
    let disks: Vec<&Volume> = inv.volumes.iter().filter(used).collect();
    let mut conflicts = spec.ft_conflicts();
    // 스펙에서 떼었어도 도는 QEMU는 꺼질 때까지 쓴다.
    let running = inv.vms.iter().find(|v| v.id == vm);
    let running = running.and_then(|v| v.status.hardware.as_ref());
    if running.is_some_and(|hw| !hw.shares.is_empty()) && !conflicts.contains(&"shares") {
        conflicts.push("shares");
    }
    if disks.iter().any(|v| v.spec.encryption.is_some()) && !conflicts.contains(&"encryption") {
        conflicts.push("encryption");
    }
    // 스냅샷은 옛 주의 디스크에만 있어 넘어간 뒤 되돌릴 수 없다.
    let (_, vm_snapshots) = cluster.list::<SnapshotSpec>()?;
    let (_, snapshots) = cluster.list::<VolumeSnapshotSpec>()?;
    let of_disk = |s: Uuid| disks.iter().any(|v| v.id == s);
    if vm_snapshots.iter().any(|s| s.spec.vm == vm)
        || snapshots.iter().any(|s| of_disk(s.spec.volume))
    {
        conflicts.push("snapshots");
    }
    if conflicts.is_empty() {
        return Ok(());
    }
    let mut e = ApiError::conflict(
        "ft_conflict",
        format!(
            "fault tolerance does not work together with: {}",
            conflicts.join(", ")
        ),
    );
    e.details = Some(json!({ "conflicts": conflicts }));
    Err(e)
}

/// FT VM의 스펙은 전원·HA·폴더만 바꾼다(이중화 설정은 그 경로로).
pub(crate) fn check_edit(vm: &Vm, next: &VmSpec) -> Result<(), ApiError> {
    if !holds(vm) {
        return Ok(());
    }
    let mut same = next.clone();
    same.power = vm.spec.power;
    same.ha = vm.spec.ha.clone();
    same.folder = vm.spec.folder;
    same.ft = vm.spec.ft.clone();
    if vm.spec.node.is_none() {
        same.node = None;
    }
    match same == vm.spec {
        true => Ok(()),
        false => Err(active(vm, "only its name, labels, power and HA can change")),
    }
}

/// `op`가 건드리는 VM인지. `volume`은 Task의 대상이거나 원본인 볼륨이다.
fn touches(vm: &Vm, op: &TaskOp, target: Uuid, volume: Option<&Volume>) -> bool {
    let moved = matches!(op, TaskOp::NetworkMigrate { vms, .. } if vms.contains(&vm.id));
    let keeps = |v: &Volume| {
        vm_uses_volume(vm, &v.name) || vm.status.ft.iter().flat_map(held).any(|id| id == v.id)
    };
    vm.id == target || moved || volume.is_some_and(keeps)
}

/// `op`가 읽거나 바꾸는 볼륨(Task의 대상이거나 원본)
pub(crate) fn volume_of(
    cluster: &Cluster,
    op: &TaskOp,
    target: Uuid,
) -> Result<Option<Volume>, ClusterError> {
    let id = match op {
        TaskOp::VolumeCopy { source, .. } => *source,
        TaskOp::VolumeSnapshot | TaskOp::VolumeSnapshotDelete => {
            match cluster.get::<VolumeSnapshotSpec>(target)? {
                Some(s) => s.spec.volume,
                None => return Ok(None),
            }
        }
        _ => target,
    };
    cluster.get::<VolumeSpec>(id)
}

/// FT VM과 그 디스크에 하지 못하는 Task를 만들지 않는다([`ft_allows`]). 경로마다 빠뜨리지 않게 Task를 만드는 곳에서 본다.
pub(crate) fn check_op(cluster: &Cluster, op: &TaskOp, target: Uuid) -> Result<(), ApiError> {
    match ft_allows(op) {
        FtRule::Allowed | FtRule::PausesFirst => return Ok(()),
        FtRule::Refused => {}
    }
    let volume = volume_of(cluster, op, target)?;
    let vms = cluster.list::<VmSpec>()?.1;
    for vm in &vms {
        if holds(vm) && touches(vm, op, target, volume.as_ref()) {
            return Err(active(vm, "this action is not possible"));
        }
    }
    // 기록에서 막 빠져 곧 지울 사본도 남의 디스크다.
    match volume {
        Some(volume) if *op != TaskOp::VolumeDelete => check_attach(&vms, &volume),
        _ => Ok(()),
    }
}

/// 이중화를 켜거나 자리를 바꾸면 보조의 디스크를 둘 풀마다 `storage.allocate`, 노드를 고르면 VM의 `vm.migrate`를 본다.
fn check_use_of(
    state: &AppState,
    principal: &Principal,
    vm: AuthzTarget,
    spec: &VmSpec,
    current: Option<&VmSpec>,
) -> Result<(), ApiError> {
    let Some(ft) = &spec.ft else {
        return Ok(());
    };
    let had = current.and_then(|c| c.ft.as_ref());
    if had == Some(ft) {
        return Ok(());
    }
    if ft.secondary_node.is_some()
        && had.is_none_or(|h| h.secondary_node != ft.secondary_node)
        && !state.authz.allows(principal, Privilege::VmMigrate, vm)
    {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "permission denied: choosing the node of the standby needs vm.migrate on the VM",
        ));
    }
    match ft.pool {
        Some(id) => {
            if let Some(pool) = state.cluster.get::<StoragePoolSpec>(id)? {
                state.authz.require_pool(principal, &pool.name)?;
            }
        }
        None => {
            for disk in &spec.disks {
                if let Some(v) = state.cluster.get_by_name::<VolumeSpec>(&disk.volume)? {
                    state.authz.require_pool(principal, &v.spec.pool)?;
                }
            }
        }
    }
    Ok(())
}

/// [`check_use_of`]를 아직 없는 VM에(만들기)
pub(crate) fn check_use(
    state: &AppState,
    principal: &Principal,
    spec: &VmSpec,
    current: Option<&VmSpec>,
) -> Result<(), ApiError> {
    let vm = AuthzTarget::Object {
        kind: VmSpec::KIND,
        id: Uuid::nil(),
        folder: spec.folder,
    };
    check_use_of(state, principal, vm, spec, current)
}

/// 끝나지 않은 Task가 이중화와 함께 하지 못하는 것이거나, 이중화를 끄는 중이거나, [`rehome`] 뒤에 마이그레이션이 끝났으면 409 `vm_busy`
fn check_idle(cluster: &Cluster, vm: &Vm) -> Result<(), ApiError> {
    if strayed(vm) {
        return Err(ApiError::conflict(
            "vm_busy",
            format!("VM {:?} has just moved to another node; try again", vm.name),
        ));
    }
    let (_, tasks) = cluster.list::<TaskSpec>()?;
    for t in tasks.iter().filter(|t| !t.status.state.is_finished()) {
        let (op, target) = (&t.spec.op, t.spec.target);
        if ft_allows(op) == FtRule::Allowed && *op != TaskOp::VmFtDisable {
            continue;
        }
        if touches(vm, op, target, volume_of(cluster, op, target)?.as_ref()) {
            return Err(ApiError::conflict(
                "vm_busy",
                format!(
                    "VM {:?} is busy (task {}); try again when the task has finished",
                    vm.name, t.id
                ),
            ));
        }
    }
    Ok(())
}

/// 무중단 이중화를 켜거나 보조의 자리를 바꾼다(계획 177). 다른 노드에 디스크를 하나 더 만들고 같은 VM을 함께 돌려, 노드 하나를 잃어도 재부팅 없이
/// 이어진다. 함께 쓸 수 없는 것이 있으면 409 `ft_conflict`(`details.conflicts`에 이름), 걸리는 Task가 돌면 409 `vm_busy`다. 켜져 있는 VM은 다시
/// 시작해야 이중화가 시작된다(응답 헤더 `orbivisor-warning`). 권한은 `vm.config`와 보조의 디스크를 둘 풀의 `storage.allocate`, `secondary_node`를
/// 정하면 `vm.migrate`다. 모든 노드가 `vm-ft`를 알아야 한다(409 `cluster_upgrading`).
#[utoipa::path(put, path = "/vms/{key}/ft", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    request_body = VmFt,
    responses(
        (status = 200, body = Resource<VmSpec, VmStatus>, headers(
            ("orbivisor-warning" = String, description = "the VM must be restarted (only when it runs)"),
        )),
        (status = "4XX", body = crate::error::ErrorBody),
    ))]
pub async fn enable_ft(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(wish): Json<VmFt>,
) -> Result<(HeaderMap, Json<Vm>), ApiError> {
    require_feature(&state.cluster, VM_FT)?;
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    if strayed(&vm) {
        rehome(&state.cluster, vm.id).await?;
    }
    let restart = std::sync::atomic::AtomicBool::new(false);
    let (mut headers, vm) = write_spec(&state, &key, None, false, |current| {
        check_idle(&state.cluster, current)?;
        let mut spec = current.spec.clone();
        spec.ft = Some(wish.clone());
        let target = current.authz_target();
        check_use_of(&state, &principal, target, &spec, Some(&current.spec))?;
        let fresh = current.spec.ft.is_none() && !is_stopped(current);
        restart.store(fresh, std::sync::atomic::Ordering::Relaxed);
        Ok((spec, current.labels.clone()))
    })
    .await
    .map_err(|e| hide_node_reasons(&state, &principal, e))?;
    if restart.into_inner() {
        headers.insert(WARNING, HeaderValue::from_static(RESTART));
    }
    audit.detail(format!("vm ft {} on", vm.name));
    Ok((headers, Json(vm)))
}

/// 이중화를 끈 동안 다른 노드로 옮겨, 남은 기록이 옛 노드를 가리키는지
fn strayed(vm: &Vm) -> bool {
    let primary = vm.status.ft.as_ref().map(|ft| ft.primary);
    !holds(vm) && primary.is_some() && vm.spec.node.is_some() && primary != vm.spec.node
}

/// 기록을 지금 노드로 고친다. 그대로 이중화를 켜면 그 노드의 관리자가 도는 VM을 진 쪽으로 보고 끝낸다.
async fn rehome(cluster: &Cluster, vm: Uuid) -> Result<(), ApiError> {
    let moved = rewrite(cluster, vm, |vm, ft| match vm.spec.node {
        Some(node) if strayed(vm) => {
            step(ft, node, ft.epoch, &FtEvent::Rehome).map_err(|e| cannot(vm, e))
        }
        _ => Ok(ft.clone()),
    });
    moved.await.map(drop)
}

/// 무중단 이중화를 끈다. 이중화한 적이 있으면 짝을 풀고 보조의 디스크를 지우는 Task(`vm-ft-disable`, 202)를, 없으면 VM(200)을 돌려준다. VM은 켜진
/// 채다. 보조였던 노드가 꺼져 있으면 그 디스크는 노드가 돌아온 뒤 지워진다. 켜져 있지 않으면 409 `ft_off`다.
#[utoipa::path(delete, path = "/vms/{key}/ft", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    responses(
        (status = 200, body = Resource<VmSpec, VmStatus>),
        (status = 202, body = Resource<TaskSpec, TaskStatus>),
        (status = "4XX", body = crate::error::ErrorBody),
    ))]
pub async fn disable_ft(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Response, ApiError> {
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    if !holds(&vm) {
        return Err(off(&vm));
    }
    audit.detail(format!("vm ft {} off", vm.name));
    let Some(ft) = &vm.status.ft else {
        let vm = crate::vms::modify_spec(&state, vm.id, |spec| {
            spec.ft = None;
            Ok(())
        })
        .await?;
        return Ok(Json(public_vm(vm)).into_response());
    };
    let primary = let_go(&state.cluster, vm.id, ft).await?;
    let task = create_task(&state.cluster, TaskOp::VmFtDisable, vm.id, primary).await?;
    Ok((StatusCode::ACCEPTED, Json(task)).into_response())
}

/// 도는 시작이 있으면 곧 손을 떼게 먼저 푼다. 나머지를 할 주 노드를 돌려준다.
async fn let_go(cluster: &Cluster, vm: Uuid, ft: &FtStatus) -> Result<Uuid, ApiError> {
    if ft.state == (FtState::Paused { task: None }) {
        return Ok(ft.primary);
    }
    let vm = change(cluster, vm, FtEvent::Pause { task: None }).await?;
    Ok(vm.status.ft.map_or(ft.primary, |ft| ft.primary))
}

/// 이중화를 잠시 푼다. VM은 지금 도는 노드에서 혼자 돌고, `ft/resume`까지 다시 이중화하지 않는다. 이미 풀었으면 409 `ft_state`다.
#[utoipa::path(post, path = "/vms/{key}/ft/pause", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    responses(
        (status = 200, body = Resource<VmSpec, VmStatus>),
        (status = "4XX", body = crate::error::ErrorBody),
    ))]
pub async fn pause_ft(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Json<Vm>, ApiError> {
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    audit.detail(format!("vm ft {} pause", vm.name));
    let vm = change(&state.cluster, vm.id, FtEvent::Pause { task: None }).await?;
    Ok(Json(public_vm(vm)))
}

/// 사용자가 푼 이중화를 다시 시작하게 한다. 푼 적이 없으면 409 `ft_state`다.
#[utoipa::path(post, path = "/vms/{key}/ft/resume", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    responses(
        (status = 200, body = Resource<VmSpec, VmStatus>),
        (status = "4XX", body = crate::error::ErrorBody),
    ))]
pub async fn resume_ft(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Json<Vm>, ApiError> {
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    audit.detail(format!("vm ft {} resume", vm.name));
    let vm = change(&state.cluster, vm.id, FtEvent::Resume { task: None }).await?;
    Ok(Json(public_vm(vm)))
}

/// 노드를 잃은 것처럼 VM을 보조로 넘겨 본다(202, Task `vm-ft-test-failover`). 손님은 재부팅되지 않고 1초쯤 끊긴다. 보호되고 있지 않으면 409
/// `ft_state`다.
#[utoipa::path(post, path = "/vms/{key}/ft/test-failover", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    responses(
        (status = 202, body = Resource<TaskSpec, TaskStatus>),
        (status = "4XX", body = crate::error::ErrorBody),
    ))]
pub async fn test_ft_failover(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    if vm.spec.ft.is_none() {
        return Err(off(&vm));
    }
    let ft = vm.status.ft.as_ref();
    let Some(ft) = ft.filter(|ft| ft.state == FtState::Protected) else {
        return Err(ApiError::conflict(
            "ft_state",
            format!("VM {:?} is not protected right now", vm.name),
        ));
    };
    audit.detail(format!("vm ft {} test failover", vm.name));
    let op = TaskOp::VmFtTestFailover;
    let task = create_task(&state.cluster, op, vm.id, ft.primary).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

fn off(vm: &Vm) -> ApiError {
    ApiError::conflict("ft_off", format!("VM {:?} is not fault tolerant", vm.name))
}

/// 이중화한 VM을 보조의 디스크로 이어 가게 할 때의 확인
#[derive(Debug, serde::Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FtTakeOver {
    /// VM 이름을 그대로(잘못 누르기 막기)
    pub confirm: String,
}

/// 두 쪽이 다 꺼졌고 마지막으로 실행하던 노드가 돌아오지 않을 때, 보조 노드의 디스크로 VM을 이어 간다. 보호되던 때(`protected`)의 사본이라 전원이
/// 나간 것과 같은 상태에서 켜진다. 되돌릴 수 없다: 옛 노드가 돌아와도 그 노드의 디스크는 버린다. 보호되고 있지 않았거나, 실행하던 노드가 켜져 있거나,
/// 보조 노드가 꺼져 있으면 409 `ft_state`다. `confirm`은 VM 이름이어야 한다(400).
#[utoipa::path(post, path = "/vms/{key}/ft/take-over", tag = "vms",
    params(("key" = String, Path, description = "id or name")),
    request_body = FtTakeOver,
    responses(
        (status = 200, body = Resource<VmSpec, VmStatus>),
        (status = "4XX", body = crate::error::ErrorBody),
    ))]
pub async fn take_over_ft(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<FtTakeOver>,
) -> Result<Json<Vm>, ApiError> {
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    if req.confirm != vm.name {
        return Err(ApiError::bad_request(
            "confirm must be the name of the VM exactly",
        ));
    }
    audit.detail(format!("vm ft {} take-over", vm.name));
    let cluster = &state.cluster;
    let vm = rewrite(cluster, vm.id, |vm, ft| {
        if !holds(vm) {
            return Err(off(vm));
        }
        let refuse = |why: &str| {
            Err(ApiError::conflict(
                "ft_state",
                format!("VM {:?} cannot go on with its standby: {why}", vm.name),
            ))
        };
        let Some(second) = ft.secondary.filter(|_| ft.state == FtState::Protected) else {
            return refuse("it was not protected, so the copy is out of date");
        };
        if online(cluster, ft.primary)? {
            return refuse("the node it ran on last is online and starts it by itself");
        }
        if !online(cluster, second)? {
            return refuse("the node of the standby is offline too");
        }
        let mut disks = Vec::new();
        for disk in &vm.spec.disks {
            let volume = cluster.get_by_name::<VolumeSpec>(&disk.volume)?;
            disks.extend(volume.map(|v| v.id));
        }
        let claim = FtEvent::Claim {
            node: second,
            disks,
            reason: FtReason::Restarted,
        };
        let mut next = step(ft, second, ft.epoch, &claim).map_err(|e| cannot(vm, e))?;
        next.last_failover = Some(FtFailover {
            at: now_ms(),
            from: ft.primary,
            to: second,
            // 언제 꺼졌는지 모른다.
            took_ms: 0,
            planned: false,
        });
        Ok(next)
    })
    .await?;
    Ok(Json(public_vm(vm)))
}

fn online(cluster: &Cluster, node: Uuid) -> Result<bool, ApiError> {
    let node = cluster.get::<NodeSpec>(node)?;
    Ok(node.is_some_and(|n| n.status.online))
}

fn cannot(vm: &Vm, e: FtRefusal) -> ApiError {
    ApiError::conflict(
        "ft_state",
        format!("fault tolerance of VM {:?}: {e}", vm.name),
    )
}

/// 사용자가 시킨 `ev`를 주 노드를 대신해 적는다.
async fn change(cluster: &Cluster, vm: Uuid, ev: FtEvent) -> Result<Vm, ApiError> {
    rewrite(cluster, vm, |vm, ft| {
        if !holds(vm) {
            return Err(off(vm));
        }
        // 여기서 풀면 보조가 이어 갈 수 없게 되고, 남은 것은 돌아오지 않을 노드의 디스크뿐이다.
        if ft.state == FtState::Protected && !online(cluster, ft.primary)? {
            return Err(ApiError::conflict(
                "ft_primary_lost",
                format!(
                    "the node VM {:?} ran on last is offline; the other node takes over by itself, or go on with the standby (take-over) if both copies stopped",
                    vm.name
                ),
            ));
        }
        step(ft, ft.primary, ft.epoch, &ev).map_err(|e| cannot(vm, e))
    })
    .await
}

/// 이중화 기록을 `next`가 정한 것으로 바꾼다. 읽은 리비전으로만 쓰므로 그 사이 넘어갔으면 새 기록을 보고 다시 판정한다.
async fn rewrite(
    cluster: &Cluster,
    vm: Uuid,
    next: impl Fn(&Vm, &FtStatus) -> Result<FtStatus, ApiError>,
) -> Result<Vm, ApiError> {
    loop {
        let read = || -> Result<Vm, ApiError> {
            let vm = cluster.get::<VmSpec>(vm)?;
            vm.ok_or_else(|| ApiError::not_found("the VM is gone"))
        };
        let current = read()?;
        let mut status = current.status.clone();
        let ft = match (status.ft.take(), current.spec.node) {
            (Some(ft), _) => ft,
            (None, Some(node)) => FtStatus::new(node),
            (None, None) if !holds(&current) => return Err(off(&current)),
            (None, None) => {
                return Err(ApiError::conflict(
                    "ft_state",
                    format!("VM {:?} has not been started yet", current.name),
                ));
            }
        };
        status.ft = Some(next(&current, &ft)?);
        let write = cluster.update_status_checked::<VmSpec>(vm, current.revision, &status);
        match write.await {
            Ok(_) => return read(),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { actual, .. })) => {
                cluster.wait_revision(actual, CATCH_UP).await?;
            }
            Err(e) => return Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::tests::one_node_cluster;

    /// 켜기를 적기 직전에 마이그레이션이 끝났으면, 옛 노드를 가리키는 기록으로 켜지 않는다.
    #[tokio::test]
    async fn a_move_that_just_ended_refuses_turning_on() {
        let dir = tempfile::tempdir().unwrap();
        let cluster = one_node_cluster(dir.path()).await;
        let (old, new) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let spec = serde_json::json!({
            "cpu": { "sockets": 1, "cores": 1 }, "memory_mib": 64, "firmware": "uefi", "machine": "virt",
            "node": new,
        });
        let mut vm: Vm = Resource::new("web", serde_json::from_value(spec).unwrap());
        for (primary, ok) in [(new, true), (old, false)] {
            vm.status.ft = Some(FtStatus::new(primary));
            assert_eq!(check_idle(&cluster, &vm).is_ok(), ok, "{primary}");
        }
    }

    /// 끄는 사이 다른 노드가 이어 갔으면, 읽어 둔 옛 기록이 아니라 지금의 주 노드에 시킨다.
    #[tokio::test]
    async fn turning_off_goes_to_the_node_that_took_over() {
        let dir = tempfile::tempdir().unwrap();
        let cluster = one_node_cluster(dir.path()).await;
        let (old, new) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let spec = serde_json::json!({
            "cpu": { "sockets": 1, "cores": 1 }, "memory_mib": 64, "firmware": "uefi", "machine": "virt",
            "ft": {},
        });
        let mut vm: Vm = Resource::new("web", serde_json::from_value(spec).unwrap());
        cluster.create(&vm).await.unwrap();
        vm.status.ft = Some(FtStatus {
            epoch: 5,
            state: FtState::Solo {
                node: new,
                reason: FtReason::PeerLost,
            },
            ..FtStatus::new(new)
        });
        let write = cluster.update_status::<VmSpec>(vm.id, &vm.status);
        write.await.unwrap();
        let mut stale = FtStatus::new(old);
        (stale.epoch, stale.state) = (4, FtState::Protected);
        assert_eq!(let_go(&cluster, vm.id, &stale).await.unwrap(), new);
        // 이미 풀려 있으면 더 쓰지 않는다.
        let now = cluster.get::<VmSpec>(vm.id).unwrap().unwrap();
        let ft = now.status.ft.unwrap();
        assert_eq!(ft.state, FtState::Paused { task: None });
        assert_eq!(let_go(&cluster, vm.id, &ft).await.unwrap(), new);
        let again = cluster.get::<VmSpec>(vm.id).unwrap().unwrap();
        assert_eq!(again.revision, now.revision);
    }

    /// 막을 Task는 VM으로 왔든, 디스크·보조의 볼륨·그 스냅샷으로 왔든, 여러 VM의 하나로 왔든 막는다. 백업은 Task가 스스로 풀고 한다.
    #[tokio::test]
    async fn every_task_has_an_ft_rule() {
        let dir = tempfile::tempdir().unwrap();
        let cluster = one_node_cluster(dir.path()).await;
        let volume = |name: &str| -> Volume {
            let v = json!({ "pool": "p", "size_bytes": 1, "format": "raw" });
            Resource::new(name, serde_json::from_value(v).unwrap())
        };
        let (a, a_ft, other) = (volume("a"), volume("a-ft"), volume("other"));
        for v in [&a, &a_ft, &other] {
            cluster.create(v).await.unwrap();
        }
        let of = |v: &Volume| -> Resource<VolumeSnapshotSpec, _> {
            let s = json!({ "volume": v.id });
            Resource::new(format!("s-{}", v.name), serde_json::from_value(s).unwrap())
        };
        let (mine, theirs) = (of(&a), of(&other));
        for s in [&mine, &theirs] {
            cluster.create(s).await.unwrap();
        }
        let spec = json!({
            "cpu": { "cores": 1 }, "memory_mib": 64, "machine": "virt", "ft": {},
            "disks": [{ "volume": "a", "bus": "virtio-blk" }],
        });
        let mut vm: Vm = Resource::new("web", serde_json::from_value(spec).unwrap());
        let node = Uuid::from_u128(1);
        vm.status.ft = Some(FtStatus {
            state: FtState::Protected,
            secondary: Some(Uuid::from_u128(2)),
            replicas: vec![a_ft.id],
            ..FtStatus::new(node)
        });
        let (plain, id) = (Uuid::from_u128(3), vm.id);
        cluster.create(&vm).await.unwrap();
        let write = cluster.update_status::<VmSpec>(id, &vm.status);
        write.await.unwrap();

        let copy = |source| TaskOp::VolumeCopy {
            source,
            snapshot: None,
        };
        let network = |vm| TaskOp::NetworkMigrate {
            step: serde_json::from_value(json!("start")).unwrap(),
            vms: vec![vm],
            router: None,
        };
        let size = TaskOp::VolumeResize { size_bytes: 9 };
        let refused = [
            (TaskOp::VmMoveCold { node }, id, plain),
            (TaskOp::VmHotplug, id, plain),
            (TaskOp::VmDecrypt, id, plain),
            (size.clone(), a.id, other.id),
            (size, a_ft.id, other.id),
            (TaskOp::VolumeDelete, a_ft.id, other.id),
            (TaskOp::VolumeSnapshot, mine.id, theirs.id),
        ];
        for (op, hit, miss) in &refused {
            let e = check_op(&cluster, op, *hit).unwrap_err();
            assert_eq!(e.code, "ft_active", "{op:?}");
            check_op(&cluster, op, *miss).unwrap();
        }
        assert!(check_op(&cluster, &copy(a.id), plain).is_err());
        assert!(check_op(&cluster, &copy(other.id), plain).is_ok());
        assert!(check_op(&cluster, &network(id), plain).is_err());
        assert!(check_op(&cluster, &network(plain), plain).is_ok());
        for op in [TaskOp::VmStart, TaskOp::VmStop, TaskOp::VmFtDisable] {
            check_op(&cluster, &op, id).unwrap();
        }
        let backup = TaskOp::VmBackup { backup: plain };
        check_op(&cluster, &backup, id).unwrap();
        let ft = vm.status.ft.as_mut().unwrap();
        ft.state = FtState::Paused { task: Some(plain) };
        let write = cluster.update_status::<VmSpec>(id, &vm.status);
        write.await.unwrap();
        assert!(check_op(&cluster, &TaskOp::VmHotplug, id).is_err());
    }
}
