//! VM 백업 만들기·목록·읽기·지우기·복원(설계 §2)과 원격 클러스터로 복제(엔터프라이즈 설계 §6.2).
//! 만들기는 VM 쓰기, 지우기·복원·복제는 백업 쓰기 권한이다. 실제 작업은 Task 실행기가 한다: 백업은
//! VM의 노드, 지우기·복원·복제는 백업 풀을 쓸 수 있는 노드(공유가 아닌 풀의 백업은 파일을 쓴 노드).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use orbivisor_types::backup::{Backup, BackupPhase, BackupSpec, RestoreRemap, default_backup_name};
use orbivisor_types::backup_store::{BackupStore, BackupStoreSpec, StoreBackend, StorePhase};
use orbivisor_types::cloud_init::{CloudInitDns, CloudInitNet};
use orbivisor_types::dr::PointKind;
use orbivisor_types::network::{NetworkSpec, USER_NETWORK};
use orbivisor_types::node::{GUEST_AGENT, Node, NodeSpec, RESTORE_REMAP, VTPM};
use orbivisor_types::remote::RemoteSpec;
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{
    StoragePool, StoragePoolSpec, Volume, VolumePhase, VolumeSpec, is_shared,
    pool_kind_supports_snapshots, pool_usable_on,
};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus};
use orbivisor_types::vm::{Vm, VmSpec};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::Principal;
use crate::authz::{Owned, Owners};
use crate::backup_locks::{BackupStatusView, BackupView, Policies, check_not_locked};
use crate::cluster::{require_current, require_feature};
use crate::error::{ApiError, Json, Query};
use crate::resources::{List, check_name, lookup};
use crate::snapshots::{check_disks, check_not_busy};
use crate::state::AppState;
use crate::tasks::create_task;
use crate::vms::{check_nic_qos, check_security_groups, is_stopped};
use crate::volumes::{check_pool_on, pool_node};
use orbivisor_types::authz::Privilege;
use orbivisor_types::node::{BACKUP_STORE, FOLDERS};
use orbivisor_types::resource::Kind;

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateBackupRequest {
    /// 백업 풀(`backups`를 켠 풀). `store`와 둘 중 하나다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub pool: Option<String>,
    /// 백업 저장소(계획 68). `pool`과 둘 중 하나다.
    #[serde(default)]
    #[schema(nullable = false)]
    pub store: Option<String>,
    /// 백업 이름(클러스터에서 고유). 없으면 `{VM 이름}-{yyyymmdd-HHMMSS}`(UTC)다.
    pub name: Option<String>,
    /// 할 수 있으면 증분으로(같은 풀의 바로 앞 백업을 부모로 바뀐 블록만) 백업한다. 할 수 없으면
    /// 전체로 하고 그 이유를 `status.full_reason`에 적는다.
    #[serde(default)]
    pub incremental: bool,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RestoreRequest {
    /// 새 VM의 이름
    pub name: String,
    /// 새 디스크를 둘 풀
    pub pool: String,
    /// 복원을 실행할 노드(이름이나 id). 없으면 백업 풀과 대상 풀을 함께 쓸 수 있는 노드다.
    pub node: Option<String>,
    /// 새 VM을 둘 폴더 id(계획 62). 없으면 백업한 VM의 폴더(아직 있으면), 아니면 루트다.
    #[serde(default)]
    pub folder: Option<Uuid>,
    /// 라이브 복원(계획 68 §11): 디스크를 다 받기 전에 새 VM을 켜고 뒤에서 옮긴다. 새 폴더의 `vm.power`도 든다.
    #[serde(default)]
    pub live: bool,
    /// 백업의 네트워크 이름 → 이 클러스터의 네트워크 이름(계획 76 §3.3). 맵에 없는 이름은 같은 이름이어야 한다. 모든 노드가
    /// `restore-remap`을 알아야 한다(409 `cluster_upgrading`).
    #[serde(default)]
    pub networks: BTreeMap<String, String>,
    /// 백업의 보안 그룹 이름 → 이 클러스터의 보안 그룹 이름(계획 76 §3.3, `networks`와 같은 규칙)
    #[serde(default)]
    pub security_groups: BTreeMap<String, String>,
    /// NIC마다의 cloud-init 주소 설정(계획 76 §3.3). 주면 새 VM의 cloud-init `networks`를 이것으로 바꾸고 cloud-init이 없던
    /// 백업이면 새로 붙인다.
    #[serde(default)]
    pub cloud_init_networks: Option<Vec<CloudInitNet>>,
    /// cloud-init DNS(계획 76 §3.3 — 복구 계획 IP 규칙의 `dns`). 주면 새 VM의 cloud-init `dns`를 이것으로 바꾼다.
    #[serde(default)]
    pub cloud_init_dns: Option<CloudInitDns>,
    /// 백업의 GPU 풀 이름 → 이 클러스터의 GPU 풀 이름(계획 94-5). 맵에 없는 이름은 같은 이름이어야 한다(아니면 400
    /// `gpu_pool_missing`). 모든 노드가 `gpu`를 알아야 한다.
    #[serde(default)]
    pub gpu_pools: BTreeMap<String, String>,
    /// 새 VM에서 GPU 청구를 뺀다(계획 94-5)
    #[serde(default)]
    pub no_gpu: bool,
    /// 새 VM에서 공유 폴더를 뗀다(계획 194). 아니면 백업의 공유 폴더를 붙이고, 붙일 수 없는 것이 있으면 거절한다.
    #[serde(default)]
    pub no_shares: bool,
    /// 새 VM에 처음부터 달 라벨(DR 엔진만 — 요청 본문에는 없다, 계획 76 리뷰 2)
    #[serde(skip)]
    pub labels: BTreeMap<String, String>,
    /// 복제 시점(계획 196)이면 그 디스크를 복사해 시험만 하고 복제를 이어 간다(DR 엔진만).
    #[serde(skip)]
    pub test: bool,
}

impl RestoreRequest {
    /// 복원 맵(계획 76 §3.3 — 기능 `restore-remap`)을 쓰는지
    fn remaps(&self) -> bool {
        !self.labels.is_empty()
            || !self.networks.is_empty()
            || !self.security_groups.is_empty()
            || self.cloud_init_networks.is_some()
            || self.cloud_init_dns.is_some()
            || !self.gpu_pools.is_empty()
            || self.no_gpu
            || self.no_shares
    }
}

/// 옮기기·복사의 대상 저장소
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StoreTargetRequest {
    /// 백업 저장소 이름
    pub store: String,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReplicateRequest {
    /// 사본을 보낼 원격 클러스터(이름이나 id)
    pub remote: String,
    /// 원격 클러스터의 백업 풀 이름
    pub pool: String,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct BackupQuery {
    /// 이 VM(id나 이름)의 백업만. 이름이면 지금 그 이름의 VM 백업과 그 이름으로 남은(지운 VM의) 백업이다.
    pub vm: Option<String>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct DeleteBackupQuery {
    /// 파일을 지울 노드가 없어도 리소스만 지운다. 파일은 백업 풀에 남는다.
    #[serde(default)]
    pub force: bool,
}

/// 리소스만 지운 백업 지우기(`force`)의 응답
#[derive(Debug, Serialize, ToSchema)]
pub struct BackupForgotten {
    pub message: String,
}

/// 지금 시각(유닉스 초)
pub(crate) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 백업이 갈 곳: 백업 풀(계획 27) 또는 백업 저장소(계획 68)
#[allow(clippy::large_enum_variant)]
pub(crate) enum Dest {
    Pool(StoragePool),
    Store(BackupStore),
}

/// 저장소 `name`. 없으면 400.
pub(crate) fn find_store(state: &AppState, name: &str) -> Result<BackupStore, ApiError> {
    state
        .cluster
        .get_by_name::<BackupStoreSpec>(name)?
        .ok_or_else(|| ApiError::bad_request(format!("backup store {name:?} not found")))
}

/// 저장소가 준비됐는지(409 `store_not_ready`), 쓰기면 읽기 전용이 아닌지(409 `store_read_only`)
pub(crate) fn check_store(store: &BackupStore, write: bool) -> Result<(), ApiError> {
    if store.status.phase != StorePhase::Ready {
        return Err(ApiError::conflict(
            "store_not_ready",
            format!("backup store {:?} is not ready", store.name),
        ));
    }
    if write && store.spec.read_only {
        return Err(ApiError::conflict(
            "store_read_only",
            format!("backup store {:?} is attached read-only", store.name),
        ));
    }
    Ok(())
}

/// 노드 `node`가 저장소를 쓸 수 있는지. 아니면 409 `store_not_on_node`.
pub(crate) fn check_store_on(
    state: &AppState,
    store: &BackupStore,
    node: Uuid,
) -> Result<(), ApiError> {
    crate::stores::usable_on_node(&state.cluster, store, node)
        .map_err(|e| ApiError::conflict("store_not_on_node", e))
}

pub(crate) fn find_pool(state: &AppState, name: &str) -> Result<StoragePool, ApiError> {
    state
        .cluster
        .get_by_name::<StoragePoolSpec>(name)?
        .ok_or_else(|| ApiError::bad_request(format!("storage pool {name:?} not found")))
}

/// `fits`를 만족하는 온라인 노드 가운데 이름이 가장 앞선 노드
fn first_node(state: &AppState, fits: impl Fn(&Node) -> bool) -> Result<Option<Uuid>, ApiError> {
    let (_, mut nodes) = state.cluster.list::<NodeSpec>()?;
    nodes.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(nodes
        .iter()
        .find(|n| n.status.online && fits(n))
        .map(|n| n.id))
}

/// 백업 `id`를 다루는 끝나지 않은 Task가 하는 일(만들기, 복원, 지우기, 복제)
pub(crate) fn backup_tasks(state: &AppState, id: Uuid) -> Result<Vec<&'static str>, ApiError> {
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    Ok(tasks
        .iter()
        .filter(|t| !t.status.state.is_finished())
        .filter_map(|t| match t.spec.op {
            TaskOp::VmBackup { backup } if backup == id => Some("being created"),
            TaskOp::BackupRestore { backup, .. } | TaskOp::BackupLiveRestore { backup, .. }
                if backup == id =>
            {
                Some("being restored")
            }
            TaskOp::BackupDelete if t.spec.target == id => Some("being deleted"),
            TaskOp::BackupReplicate { .. } if t.spec.target == id => Some("being replicated"),
            TaskOp::BackupConvert { .. } if t.spec.target == id => {
                Some("being moved to a backup store")
            }
            TaskOp::BackupCopy { .. } if t.spec.target == id => {
                Some("being copied to another backup store")
            }
            TaskOp::BackupStoreVerify { ref backups } if backups.contains(&id) => {
                Some("being verified")
            }
            _ => None,
        })
        .collect())
}

/// 노드 `id`가 온라인인지 확인한다. 아니면 409 `node_offline`.
pub(crate) fn check_online(state: &AppState, id: Uuid) -> Result<(), ApiError> {
    match state.cluster.get::<NodeSpec>(id)? {
        Some(n) if n.status.online => Ok(()),
        n => Err(ApiError::conflict(
            "node_offline",
            format!(
                "node {:?} is offline",
                n.map_or_else(|| id.to_string(), |n| n.name)
            ),
        )),
    }
}

/// 노드 `id`의 이름(없으면 id)
pub(crate) fn node_name(state: &AppState, id: Uuid) -> Result<String, ApiError> {
    Ok(state
        .cluster
        .get::<NodeSpec>(id)?
        .map_or_else(|| id.to_string(), |n| n.name))
}

fn backup_busy(backup: &Backup, doing: &str) -> ApiError {
    ApiError::conflict(
        "backup_busy",
        format!(
            "backup {:?} is {doing}; try again when the task has finished",
            backup.name
        ),
    )
}

/// 백업을 지우는 Task가 끝나지 않았으면 409 `backup_busy`. 받는 중인 사본의 완료가 쓴다.
pub(crate) fn check_not_deleting(state: &AppState, backup: &Backup) -> Result<(), ApiError> {
    if backup_tasks(state, backup.id)?.contains(&"being deleted") {
        return Err(backup_busy(backup, "being deleted"));
    }
    Ok(())
}

/// 풀에 백업이 남아 있으면 409 `pool_in_use`. 풀 지우기와 백업 표시 끄기가 쓴다.
pub(crate) fn check_no_backups(state: &AppState, pool: &StoragePool) -> Result<(), ApiError> {
    let (_, backups) = state.cluster.list::<BackupSpec>()?;
    if backups.iter().any(|b| b.spec.pool == pool.name) {
        return Err(ApiError::conflict(
            "pool_in_use",
            format!("pool {:?} holds backups", pool.name),
        ));
    }
    // 풀 안 백업 저장소(계획 68 §7.6)
    let (_, stores) = state.cluster.list::<BackupStoreSpec>()?;
    if let Some(store) = stores
        .iter()
        .find(|s| matches!(&s.spec.backend, StoreBackend::Pool(p) if *p == pool.name))
    {
        return Err(ApiError::conflict(
            "pool_in_use",
            format!("pool {:?} holds backup store {:?}", pool.name, store.name),
        ));
    }
    Ok(())
}

/// VM 디스크의 볼륨과 풀. 없으면 400, 만드는 중이면 409 `volume_not_ready`.
pub(crate) fn vm_disks(state: &AppState, vm: &Vm) -> Result<Vec<(Volume, StoragePool)>, ApiError> {
    let mut disks = Vec::with_capacity(vm.spec.disks.len());
    for disk in &vm.spec.disks {
        let volume = state
            .cluster
            .get_by_name::<VolumeSpec>(&disk.volume)?
            .ok_or_else(|| ApiError::bad_request(format!("volume {:?} not found", disk.volume)))?;
        if volume.status.phase != VolumePhase::Ready {
            return Err(ApiError::conflict(
                "volume_not_ready",
                format!("volume {:?} is still being created", disk.volume),
            ));
        }
        let pool = find_pool(state, &volume.spec.pool)?;
        disks.push((volume, pool));
    }
    Ok(disks)
}

/// 백업 Task를 실행할 노드. 실행 중인 VM은 그 노드, 꺼진 VM은 `spec.node`이고, 노드가 없으면 백업
/// 풀과 모든 디스크를 쓸 수 있는 온라인 노드 가운데 이름이 가장 앞선 노드다(로컬 풀의 디스크는 파일이
/// 있는 노드에서만 읽힌다). 그런 노드가 없으면 409 `no_node`.
pub(crate) fn backup_node(
    state: &AppState,
    vm: &Vm,
    dest: &Dest,
    disks: &[(Volume, StoragePool)],
) -> Result<Uuid, ApiError> {
    let placed = if is_stopped(vm) {
        vm.spec.node
    } else {
        vm.spec.node.or(vm.status.node)
    };
    if let Some(node) = placed {
        return Ok(node);
    }
    let store_pool = match dest {
        Dest::Store(store) => {
            crate::stores::backend_pool(&state.cluster, store).map_err(ApiError::bad_request)?
        }
        Dest::Pool(_) => None,
    };
    let reads = |node: &Node| {
        let target = match dest {
            Dest::Pool(pool) => pool_usable_on(pool, node),
            Dest::Store(store) => crate::stores::usable_on(store, store_pool.as_ref(), node),
        };
        target
            && disks.iter().all(|(volume, p)| {
                pool_usable_on(p, node) && (is_shared(p) || volume.status.node == Some(node.id))
            })
    };
    let what = match dest {
        Dest::Pool(pool) => format!("storage pool {:?}", pool.name),
        Dest::Store(store) => format!("backup store {:?}", store.name),
    };
    first_node(state, reads)?.ok_or_else(|| {
        ApiError::conflict(
            "no_node",
            format!(
                "no online node can read the disks of VM {:?} and use {what}",
                vm.name
            ),
        )
    })
}

/// 모든 백업. `vm`(id나 이름)을 주면 그 VM의 백업만이다.
#[utoipa::path(get, path = "/backups", tag = "backups",
    params(BackupQuery),
    responses(
        (status = 200, body = List<Resource<BackupSpec, BackupStatusView>>),
        (status = "4XX", body = crate::error::ErrorBody),
    ))]
pub async fn list_backups(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(q): Query<BackupQuery>,
) -> Result<Json<List<BackupView>>, ApiError> {
    let (revision, items) = state.cluster.list::<BackupSpec>()?;
    // 백업은 VM을 따른다(지운 VM이면 만든 때의 폴더).
    let owners = Owners::load(&state.cluster)?;
    let mut items = state.authz.filter_by(&principal, items, |b| {
        Owned::object(owners.backup(b.spec.vm, b.spec.vm_spec.folder))
    })?;
    if let Some(key) = q.vm {
        let id = match Uuid::try_parse(&key) {
            Ok(id) => Some(id),
            Err(_) => state.cluster.get_by_name::<VmSpec>(&key)?.map(|vm| vm.id),
        };
        // 이름이면 지금 그 이름인 VM의 백업과, 그 이름으로 남은 백업(지운 VM)을 함께 준다.
        let by_name = Uuid::try_parse(&key).is_err();
        items.retain(|b| Some(b.spec.vm) == id || (by_name && b.spec.vm_name == key));
    }
    items
        .iter_mut()
        .for_each(|b| mask_backup(&state, &principal, b));
    let policies = Policies::load(&state.cluster)?;
    let items = items.into_iter().map(|b| policies.view(b)).collect();
    Ok(Json(List { revision, items }))
}

#[utoipa::path(get, path = "/backups/{key}", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    responses(
        (status = 200, body = Resource<BackupSpec, BackupStatusView>),
        (status = "4XX", body = crate::error::ErrorBody),
    ))]
pub async fn get_backup(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<BackupView>, ApiError> {
    let mut backup = lookup::<BackupSpec>(&state.cluster, &key)?;
    mask_backup(&state, &principal, &mut backup);
    Ok(Json(Policies::load(&state.cluster)?.view(backup)))
}

/// 응답에서 백업이 담은 VM 스펙의 cloud-init 비밀번호(해시)를 가린다(그 VM의 설정 권한이 없으면 user-data·vendor-data도).
pub(crate) fn mask_backup(state: &AppState, principal: &Principal, backup: &mut Backup) {
    // 백업의 주인: VM이 있으면 지금 VM, 지워졌으면 만든 때의 폴더
    let folder = match state.cluster.get::<VmSpec>(backup.spec.vm) {
        Ok(Some(vm)) => vm.spec.folder,
        _ => backup.spec.vm_spec.folder,
    };
    let target = orbivisor_types::authz_eval::AuthzTarget::Object {
        kind: Kind::Vm,
        id: backup.spec.vm,
        folder,
    };
    crate::vms::mask_spec(state, principal, target, &mut backup.spec.vm_spec);
    // 디스크의 감싼 DEK 사본(계획 103-3)
    for d in &mut backup.status.disks {
        if let Some(e) = d.encryption.as_mut() {
            e.redact();
        }
    }
}

/// `pending` 백업을 만들고 그것을 채울 Task를 돌려준다(202). 풀은 백업 풀이어야 한다(400). 시작·정지
/// 중이면 409 `vm_busy`, 실행 중인데 스냅샷을 담지 못하는 디스크가 있으면 409 `vm_running`(스냅샷
/// 방식이 섞였으면 스냅샷처럼 409 `snapshot_unsupported`), Task를 돌릴 노드에서 백업 풀을 쓸 수 없으면
/// 409 `pool_not_on_node`·`pool_unavailable`, 돌릴 노드가 없으면 409 `no_node`, 이름이 겹치면 409
/// `name_taken`. 그사이 풀이 지워졌거나 백업 표시가 꺼졌으면 만든 백업을 지우고 409 `pool_unavailable`.
/// `incremental`은 증분 백업을 모르는 노드가 있으면 409 `cluster_upgrading`.
#[utoipa::path(post, path = "/vms/{key}/backups", tag = "backups",
    params(("key" = String, Path, description = "VM id or name")),
    request_body = CreateBackupRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_backup(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: crate::audit::AuditNote,
    Path(key): Path<String>,
    Json(req): Json<CreateBackupRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    if req.store.is_some() {
        require_feature(&state.cluster, BACKUP_STORE)?;
    }
    if let Some(name) = &req.name {
        check_name(name)?;
    }
    if req.incremental {
        require_feature(&state.cluster, "incremental-backup")?;
    }
    let vm = lookup::<VmSpec>(&state.cluster, &key)?;
    let dest = match (&req.pool, &req.store) {
        (Some(pool), None) => Dest::Pool(find_pool(&state, pool)?),
        (None, Some(store)) => Dest::Store(find_store(&state, store)?),
        _ => {
            return Err(ApiError::bad_request("give exactly one of pool and store"));
        }
    };
    audit.detail(match &dest {
        Dest::Pool(p) => format!("backup create {} → pool {}", vm.name, p.name),
        Dest::Store(s) => format!(
            "backup create {} → store {}{}",
            vm.name,
            s.name,
            if req.incremental {
                " (incremental)"
            } else {
                ""
            }
        ),
    });
    let node = check_backup(&state, &vm, &dest)?;
    let name = req
        .name
        .unwrap_or_else(|| default_backup_name(&vm.name, now()));
    let task = start_backup(&state, &vm, &dest, node, name, None, req.incremental, None).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// VM을 백업 풀 `pool`에 백업할 수 있는지 보고 백업 Task를 돌릴 노드를 돌려준다. 오류는
/// [`create_backup`]과 같다. 백업 요청 API와 백업 작업 스케줄러가 쓴다(권한 검사는 부르는 쪽).
pub(crate) fn check_backup(state: &AppState, vm: &Vm, dest: &Dest) -> Result<Uuid, ApiError> {
    let pool = match dest {
        Dest::Pool(pool) => pool,
        // 저장소 백업(계획 68 §8.1)은 fleecing으로 읽으므로 스냅샷을 담지 못하는 디스크(공유 LVM)도 실행 중에 된다.
        Dest::Store(store) => {
            check_store(store, true)?;
            check_not_busy(state, vm)?;
            let disks = vm_disks(state, vm)?;
            // 켜진 컨테이너에는 fleecing이 없어 임시 스냅샷에서 읽는다(계획 175).
            if vm.spec.shares_kernel() && !is_stopped(vm) {
                check_disks(state, vm)?;
            }
            let node = backup_node(state, vm, dest, &disks)?;
            check_store_on(state, store, node)?;
            return Ok(node);
        }
    };
    if !pool.spec.backups {
        return Err(ApiError::bad_request(format!(
            "storage pool {:?} does not store backups; turn on its backups setting",
            pool.name
        )));
    }
    check_not_busy(state, vm)?;
    let disks = vm_disks(state, vm)?;
    // 실행 중인 VM은 임시 스냅샷에서 읽는다.
    if !is_stopped(vm)
        && !vm.spec.shares_kernel()
        && let Some((volume, _)) = disks
            .iter()
            .find(|(v, p)| !pool_kind_supports_snapshots(&p.spec.backend, v.spec.format))
    {
        return Err(ApiError::conflict(
            "vm_running",
            format!(
                "VM {:?} is running and its disk {:?} cannot be snapshotted; stop it to back it up \
                 to a pool, or use a backup store (backups to a store read running disks without \
                 snapshots)",
                vm.name, volume.name
            ),
        ));
    }
    if !is_stopped(vm) {
        check_disks(state, vm)?;
        // 공유 LVM qcow2 디스크는 임시 스냅샷의 자리를 미리 잡는다(계획 91 §7.3) — VG에 없으면 507.
        let adding = crate::snapshot_reserve::Adding {
            snapshots: 1,
            vmstate_bytes: 0,
        };
        let reserves = crate::snapshot_reserve::reserves(&state.cluster, &disks, adding)?;
        crate::snapshot_reserve::check_room(&state.cluster, &reserves)?;
    }
    let node = backup_node(state, vm, dest, &disks)?;
    check_pool_on(state, pool, node, || {
        format!(
            "storage pool {:?} is not available on the node holding VM {:?}",
            pool.name, vm.name
        )
    })?;
    Ok(node)
}

/// [`check_backup`]을 거친 VM의 `pending` 백업 `name`을 만들고 노드 `node`에서 그것을 채울 Task를
/// 돌려준다. 이름이 올바르지 않으면 400. 백업 작업이 만드는 백업은 `job`에 작업 id를 적는다.
/// `incremental`이면 Task가 할 수 있을 때 증분으로 백업한다. `max_chain`은 체인에 둘 증분 수의
/// 한도다(백업 작업의 `full_every`, 손으로 만든 백업은 없음).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn start_backup(
    state: &AppState,
    vm: &Vm,
    dest: &Dest,
    node: Uuid,
    name: String,
    job: Option<Uuid>,
    incremental: bool,
    max_chain: Option<u32>,
) -> Result<Task, ApiError> {
    check_name(&name)?;
    // 폴더 할당량 `backup_bytes`(계획 68 §13)를 이미 다 썼으면 새 백업을 받지 않는다.
    crate::quota::check_backup_room(&state.cluster, vm.spec.folder)?;
    let (pool_name, store) = match dest {
        Dest::Pool(pool) => (pool.name.clone(), None),
        Dest::Store(store) => (String::new(), Some(store.name.clone())),
    };
    let backup: Backup = Resource::new(
        name,
        BackupSpec {
            vm: vm.id,
            vm_name: vm.name.clone(),
            pool: pool_name,
            vm_spec: vm.spec.clone(),
            job,
            origin: None,
            incremental,
            max_chain,
            source: None,
            store,
        },
    );
    // 같은 이름이 있으면 저장소가 거부한다(409 name_taken).
    state.cluster.create(&backup).await?;
    // 풀 지우기·백업 표시 끄기는 백업이 없을 때만 된다. 그 확인과 엇갈렸으면 만든 백업을 거둔다.
    let gone = match dest {
        Dest::Pool(pool) => !find_pool(state, &pool.name).is_ok_and(|p| p.spec.backups),
        Dest::Store(store) => state.cluster.get::<BackupStoreSpec>(store.id)?.is_none(),
    };
    if gone {
        let pool = match dest {
            Dest::Pool(pool) => format!("storage pool {:?}", pool.name),
            Dest::Store(store) => format!("backup store {:?}", store.name),
        };
        if let Err(d) = state.cluster.delete::<BackupSpec>(backup.id, None).await {
            tracing::warn!(backup = %backup.id, error = %d, "cannot remove backup of a removed pool");
        }
        return Err(ApiError::conflict(
            "pool_unavailable",
            format!("{pool} was deleted or stopped storing backups"),
        ));
    }
    let op = TaskOp::VmBackup { backup: backup.id };
    match create_task(&state.cluster, op, vm.id, node).await {
        Ok(task) => Ok(task),
        Err(e) => {
            // 채울 Task가 없는 pending 백업은 이름만 차지한다.
            if let Err(d) = state.cluster.delete::<BackupSpec>(backup.id, None).await {
                tracing::warn!(backup = %backup.id, error = %d, "cannot remove backup without a task");
            }
            Err(e)
        }
    }
}

/// 백업 파일을 지울 노드: 파일을 쓴 노드(`status.node`, 공유가 아닌 풀)나 백업 풀을 쓸 수 있는 노드.
/// 그 노드가 오프라인이면 409 `node_offline`, 풀을 쓸 수 없으면 409 `pool_not_on_node`·`pool_unavailable`.
pub(crate) fn files_node(
    state: &AppState,
    backup: &Backup,
    pool: &StoragePool,
) -> Result<Uuid, ApiError> {
    let Some(node) = backup.status.node else {
        return pool_node(state, pool);
    };
    check_online(state, node)?;
    check_pool_on(state, pool, node, || {
        format!(
            "storage pool {:?} is not available on node {:?} holding backup {:?}",
            pool.name,
            node_name(state, node).unwrap_or_else(|_| node.to_string()),
            backup.name
        )
    })?;
    Ok(node)
}

/// 백업 파일과 리소스를 지울 Task를 돌려준다(202). 실패한 백업도 지운다. 백업을 만들거나 되살리거나
/// 지우는 Task가 끝나지 않았으면 409 `backup_busy`. Task는 파일이 있는 노드(공유가 아닌 풀은 파일을
/// 쓴 노드, 공유 풀은 백업 풀을 쓸 수 있는 노드)에서 돈다. 풀이 없어졌으면 이 노드의 Task가 리소스만
/// 지운다. 파일을 지울 노드가 없으면 409(`node_offline`, `pool_unavailable` 등)이고, `force`면 리소스만
/// 바로 지우고 200이다(파일은 백업 풀에 남는다). 증분 백업(`failed`가 아닌 것)의 부모는 `force`여도 409
/// `backup_in_use`다(자식부터 지운다). 파일 복원 세션이 열린 백업은 409 `backup_in_use`이고, `force`면 그 세션들을 닫고
/// 지운다(계획 69 §10.5). 잠긴 백업(계획 78 — 대상 정책·손·자동 잠금)은 `force`여도 409 `backup_locked`다(문구에 언제까지·왜,
/// `details`에 잠금). 원격 클러스터가 보내는 사본 지우기도 같다.
#[utoipa::path(delete, path = "/backups/{key}", tag = "backups",
    params(("key" = String, Path, description = "id or name"), DeleteBackupQuery),
    responses(
        (status = 202, body = Resource<TaskSpec, TaskStatus>),
        (status = 200, body = BackupForgotten, description = "force: only the resource was deleted"),
        (status = "4XX", body = crate::error::ErrorBody),
    ))]
pub async fn delete_backup(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    Query(q): Query<DeleteBackupQuery>,
) -> Result<Response, ApiError> {
    let backup = lookup::<BackupSpec>(&state.cluster, &key)?;
    // 잠긴 백업은 `force`로도(리소스만 잊기도) 지우지 못한다(계획 78 §3.2).
    check_not_locked(&state.cluster, &backup)?;
    if q.force {
        check_backup_idle(&state, &backup)?;
        // 거절할 지우기가 세션부터 닫지 않게(리뷰 1)
        check_not_parent(&state, &backup)?;
        close_file_restore(&state, &principal, &backup).await?;
        if let Err(e) = delete_node(&state, &backup)
            && e.status == StatusCode::CONFLICT
        {
            tracing::warn!(backup = %backup.name, pool = %backup.spec.pool, reason = %e.message, "deleting backup without its files");
            state.cluster.delete::<BackupSpec>(backup.id, None).await?;
            let message = format!(
                "backup {:?} deleted; its files are left in storage pool {:?} ({})",
                backup.name, backup.spec.pool, e.message
            );
            return Ok(Json(BackupForgotten { message }).into_response());
        }
    }
    let task = start_delete(&state, &backup, q.force).await?;
    Ok((StatusCode::ACCEPTED, Json(task)).into_response())
}

/// 백업에 파일 복원 세션이 열려 있으면 409 `backup_in_use`(계획 69 §10.5 — 백업 작업의 보존도 이것으로 이번 차례를 건너뛴다)
fn check_no_file_restore(state: &AppState, backup: &Backup) -> Result<(), ApiError> {
    if crate::file_restore::open_sessions(state, backup.id)?.is_empty() {
        return Ok(());
    }
    Err(ApiError::conflict(
        "backup_in_use",
        format!(
            "a file restore session is open on backup {:?}; close it or wait (or delete with force)",
            backup.name
        ),
    ))
}

/// `force` 지우기: 백업의 파일 복원 세션을 모두 닫는다(누가 열었든). 세션 노드에 닿지 않으면 그 오류(503)다.
async fn close_file_restore(
    state: &AppState,
    principal: &Principal,
    backup: &Backup,
) -> Result<(), ApiError> {
    for task in crate::file_restore::open_sessions(state, backup.id)? {
        tracing::info!(backup = %backup.name, session = %task.spec.target, "closing a file restore session to delete its backup");
        let reason = format!("backup {:?} was deleted by {}", backup.name, principal.name);
        crate::file_restore::close_session(state, &task, principal.user, &reason).await?;
    }
    Ok(())
}

/// 백업을 만들거나 되살리거나 지우거나 복제하는 Task가 끝나지 않았으면 409 `backup_busy`
fn check_backup_idle(state: &AppState, backup: &Backup) -> Result<(), ApiError> {
    match backup_tasks(state, backup.id)?.first() {
        Some(doing) => Err(backup_busy(backup, doing)),
        None => Ok(()),
    }
}

/// 백업 `backup`을 부모로 둔 증분 백업이 있으면 그 수를 담은 거절 문구. 만드는 중인 증분도 세고
/// `failed` 증분은 세지 않는다(부모 없이도 지울 수 있다).
pub(crate) fn parent_in_use(backups: &[Backup], backup: &Backup) -> Option<String> {
    let n = backups
        .iter()
        .filter(|b| b.status.parent == Some(backup.id) && b.status.phase != BackupPhase::Failed)
        .count();
    (n > 0).then(|| {
        format!(
            "backup {:?} is the parent of {n} incremental backup(s); delete them first",
            backup.name
        )
    })
}

/// 백업 `backup`을 라이브 복원하는 VM이 있으면(실패한 라이브 복원도 — 오버레이가 그 백업을 바탕으로 둔다) 그 거절 문구
/// (리뷰 1 I2). 그동안 지우면 GC가 청크를 거둬 그 VM은 다시 이어 갈 수 없다.
pub(crate) fn live_restore_in_use(vms: &[Vm], backup: &Backup) -> Option<String> {
    vms.iter()
        .find(|v| {
            v.status
                .live_restore
                .as_ref()
                .is_some_and(|l| l.backup == backup.id)
        })
        .map(|v| {
            format!(
                "backup {:?} is being live-restored into VM {:?}; finish or cancel that first",
                backup.name, v.name
            )
        })
}

/// 백업이 증분 백업의 부모이거나 라이브 복원 중인 VM의 바탕이면 409 `backup_in_use`
fn check_not_parent(state: &AppState, backup: &Backup) -> Result<(), ApiError> {
    let (_, backups) = state.cluster.list::<BackupSpec>()?;
    let (_, vms) = state.cluster.list::<VmSpec>()?;
    let used = parent_in_use(&backups, backup)
        .or_else(|| crate::tasks::backup_store::base_in_use(&backups, backup))
        .or_else(|| live_restore_in_use(&vms, backup));
    match used {
        Some(message) => Err(ApiError::conflict("backup_in_use", message)),
        None => Ok(()),
    }
}

/// 백업 지우기 Task를 돌릴 노드. 풀이 없어졌으면(파일도 함께 없어졌다) 이 노드다.
fn delete_node(state: &AppState, backup: &Backup) -> Result<Uuid, ApiError> {
    if let Some(name) = &backup.spec.store {
        // 저장소가 없어졌으면 이 노드의 Task가 리소스만 지운다.
        let Some(store) = state.cluster.get_by_name::<BackupStoreSpec>(name)? else {
            return Ok(state.node);
        };
        check_store(&store, true)?;
        return crate::stores::task_node(&state.cluster, &store, Some(state.node))
            .map_err(ApiError::bad_request)?
            .ok_or_else(|| {
                ApiError::conflict(
                    "store_unavailable",
                    format!("no online node can use backup store {name:?}"),
                )
            });
    }
    match state
        .cluster
        .get_by_name::<StoragePoolSpec>(&backup.spec.pool)?
    {
        None => Ok(state.node),
        Some(pool) => files_node(state, backup, &pool),
    }
}

/// 백업 파일과 리소스를 지울 Task를 만든다. 오류는 `force` 없는 [`delete_backup`]과 같다. 백업 지우기
/// API와 백업 작업의 보존이 쓴다(권한 검사는 부르는 쪽).
pub(crate) async fn start_backup_delete(
    state: &AppState,
    backup: &Backup,
) -> Result<Task, ApiError> {
    start_delete(state, backup, false).await
}

/// [`start_backup_delete`]. `sessions_closed`면 파일 복원 세션을 보지 않는다(`force`가 닫았다 — 닫히는 중이다).
async fn start_delete(
    state: &AppState,
    backup: &Backup,
    sessions_closed: bool,
) -> Result<Task, ApiError> {
    check_not_locked(&state.cluster, backup)?;
    if !sessions_closed {
        check_no_file_restore(state, backup)?;
    }
    check_backup_idle(state, backup)?;
    check_not_parent(state, backup)?;
    let node = delete_node(state, backup)?;
    create_task(&state.cluster, TaskOp::BackupDelete, backup.id, node).await
}

/// `ready` 백업을 새 VM `name`으로 되살릴 Task를 돌려준다(202). Task의 대상은 미리 정한 새 VM id다.
/// 백업의 VM 스펙이 쓰는 네트워크·보안 그룹이 지금 있어야 한다(400). 백업이 준비되지 않았으면 409
/// `backup_not_ready`, 지우는 중이면 409 `backup_busy`, 이름이 겹치면 409 `name_taken`. 노드는 `node`나
/// 백업 풀과 대상 풀을 함께 쓸 수 있는 온라인 노드 가운데 이름이 가장 앞선 노드다(없으면 409 `no_node`).
/// 공유가 아닌 풀의 백업은 파일을 쓴 노드(`status.node`)에서만 되살린다: `node`가 다르면 409
/// `backup_on_other_node`. 고른 노드가 오프라인이면 409 `node_offline`. 증분 백업은 고른 노드가 증분 백업을
/// 알아야 한다(버전 2 매니페스트, 409 `cluster_upgrading`). TPM 상태가 있거나 VM 스펙에 `tpm`·`secure_boot`가 있는
/// 백업은 모든 노드가 `vtpm`을, `guest_agent`가 있는 백업은 `guest-agent`를 알아야 한다(409 `cluster_upgrading`).
/// 전용 CPU·vNUMA·hugepages가 있는 백업은 모든 노드가 `numa`를 알아야 하고(409 `cluster_upgrading`), 전용 CPU·hugepages는
/// 새 폴더의 `vm.dedicated`가 든다(403, 계획 64).
#[utoipa::path(post, path = "/backups/{key}/restore", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    request_body = RestoreRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn restore_backup(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: crate::audit::AuditNote,
    Path(key): Path<String>,
    Json(req): Json<RestoreRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    let backup = lookup::<BackupSpec>(&state.cluster, &key)?;
    let task = start_restore(&state, Some(&principal), &backup, req).await?;
    if let TaskOp::BackupRestore { name, .. } | TaskOp::BackupLiveRestore { name, .. } =
        &task.spec.op
    {
        let live = matches!(task.spec.op, TaskOp::BackupLiveRestore { .. });
        audit.detail(format!(
            "backup restore {} → {name}{}",
            backup.name,
            if live { " (live)" } else { "" }
        ));
    }
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// [`restore_backup`]의 검사와 Task 만들기. `principal`이 없으면(DR 엔진 — 실행을 시작한 관리자를 대신함) 새 폴더·풀·
/// 네트워크 권한은 보지 않고 나머지 검사는 같다. `backup`이 복제 시점(계획 196)이면 복제를 맡은 노드와 그 풀에서 되살린다.
pub(crate) async fn start_restore(
    state: &Arc<AppState>,
    principal: Option<&Principal>,
    backup: &Backup,
    mut req: RestoreRequest,
) -> Result<Task, ApiError> {
    let state = state.clone();
    let mut backup = backup.clone();
    let replica = match PointKind::of(&backup) {
        PointKind::Backup => None,
        PointKind::Replica => {
            let (replica, point) = crate::dr::replica::point(&state, backup.id)?;
            backup = point;
            req.live = false;
            req.pool.clone_from(&replica.spec.pool);
            Some(replica)
        }
    };
    // 백업의 `backup.restore`는 경로표가 봤다. 새 VM의 폴더·풀·네트워크는 아래에서 본다.
    if req.live {
        require_feature(&state.cluster, BACKUP_STORE)?;
    }
    if req.folder.is_some() {
        require_feature(&state.cluster, FOLDERS)?;
    }
    if req.remaps() {
        require_feature(&state.cluster, RESTORE_REMAP)?;
    }
    if !req.gpu_pools.is_empty() || req.no_gpu {
        require_feature(&state.cluster, orbivisor_types::node::GPU)?;
    }
    check_name(&req.name)?;
    // 복원 맵(계획 76 §3.3): 원본 이름은 백업에 있어야 한다. 아래 검사(네트워크·보안 그룹이 있는지, 권한)는 맵을 쓴
    // 스펙으로 본다.
    let remap = RestoreRemap {
        networks: std::mem::take(&mut req.networks),
        security_groups: std::mem::take(&mut req.security_groups),
        cloud_init_networks: req.cloud_init_networks.take(),
        cloud_init_dns: req.cloud_init_dns.take(),
        labels: std::mem::take(&mut req.labels),
        gpu_pools: std::mem::take(&mut req.gpu_pools),
        no_gpu: req.no_gpu,
        no_shares: req.no_shares && !backup.spec.vm_spec.shares.is_empty(),
    };
    remap
        .check(&backup.spec.vm_spec)
        .map_err(ApiError::bad_request)?;
    let mut remapped = backup.spec.vm_spec.clone();
    remap.apply(&mut remapped);
    if let Some(ci) = remapped
        .cloud_init
        .as_ref()
        .filter(|_| remap.cloud_init_networks.is_some() || remap.cloud_init_dns.is_some())
    {
        ci.validate(remapped.nics.len())
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
    }
    // 새 VM의 폴더: 요청의 폴더, 없으면 백업한 VM의 폴더(아직 있으면), 아니면 루트(설계 §12)
    let folder = match req.folder {
        Some(folder) => Some(folder),
        None => backup.spec.vm_spec.folder.filter(|f| {
            state
                .cluster
                .get::<orbivisor_types::folder::FolderSpec>(*f)
                .is_ok_and(|found| found.is_some())
        }),
    };
    if let Some(principal) = principal {
        state
            .authz
            .require_new(principal, Privilege::VmCreate, Kind::Vm, folder)?;
        // 라이브 복원은 새 VM을 곧바로 켠다.
        if req.live {
            state
                .authz
                .require_new(principal, Privilege::VmPower, Kind::Vm, folder)?;
        }
        // 전용 CPU·hugepages VM은 `vm.dedicated`
        crate::numa::require_privilege(
            &state,
            principal,
            orbivisor_types::numa::uses_host_resources(&backup.spec.vm_spec),
            folder,
        )?;
        let new = VmSpec {
            folder,
            ..remapped.clone()
        };
        crate::containers::check_privilege(&state, principal, &new, None)?;
    }
    crate::containers::require_containers(&state.cluster, &remapped)?;
    // 프록시 VM은 백업하지 않는다. 밖에서 받은 백업이 그렇다고 적었어도 시스템의 VM을 만들지 않는다.
    if remapped.appliance.is_some() {
        return Err(ApiError::bad_request(
            "the backup says it is a load balancer proxy; proxies cannot be restored",
        ));
    }
    // 계획 64 칸은 모든 노드가 `numa`를 알아야 한다.
    crate::numa::require_numa_feature(&state.cluster, &backup.spec.vm_spec)?;
    if let Some(principal) = principal {
        state.authz.require_pool(principal, &req.pool)?;
        state
            .authz
            .require_networks(principal, remapped.nics.iter().map(|n| n.network.as_str()))?;
        // 되살릴 VM의 허용 주소(계획 139-2): 새 VM이라 백업에 있던 것도 그 네트워크의 `network.config`
        crate::vms::check_allowed_addresses(&state, principal, &remapped, None)?;
        crate::shares::check_vm(&state, principal, &remapped, None)?;
    }
    // 폴더 할당량: 되살릴 VM과 디스크(백업한 가상 크기)
    let bytes = match &replica {
        Some(r) => crate::dr::replica::disk_bytes(&state.cluster, r)?,
        None => backup
            .status
            .disks
            .iter()
            .fold(0u64, |sum, d| sum.saturating_add(d.virtual_bytes)),
    };
    crate::quota::precheck(
        &state.cluster,
        crate::quota::Change::Vm {
            replaces: None,
            folder,
            usage: orbivisor_types::folder::FolderUsage::of_vm(&backup.spec.vm_spec, bytes),
            count: 1,
        },
    )?;
    // 이름이 그새 쓰이면 Task가 VM을 만들 때 실패한다.
    if state.cluster.get_by_name::<VmSpec>(&req.name)?.is_some() {
        return Err(ApiError::conflict(
            "name_taken",
            format!("VM {:?} already exists", req.name),
        ));
    }
    if backup.status.phase != BackupPhase::Ready {
        return Err(ApiError::conflict(
            "backup_not_ready",
            format!("backup {:?} is not ready", backup.name),
        ));
    }
    if backup_tasks(&state, backup.id)?.contains(&"being deleted") {
        return Err(backup_busy(&backup, "being deleted"));
    }
    let spec = &remapped;
    // TPM 상태·TPM·Secure Boot·게스트 에이전트가 든 VM은 옛 노드가 풀지 못한다. 버리지 않고 거절한다(계획 59 §10).
    if backup.status.tpm_state || spec.tpm || spec.secure_boot {
        require_feature(&state.cluster, VTPM)?;
    }
    if spec.guest_agent.is_some() {
        require_feature(&state.cluster, GUEST_AGENT)?;
    }
    // 자동 설치·에이전트 종류(계획 96)는 옛 노드가 풀지 못한다.
    if spec.guest_agent.is_some_and(|g| g.uses_guest_tools()) {
        require_feature(&state.cluster, orbivisor_types::node::GUEST_TOOLS)?;
    }
    for nic in spec.nics.iter().filter(|n| n.network != USER_NETWORK) {
        if state
            .cluster
            .get_by_name::<NetworkSpec>(&nic.network)?
            .is_none()
        {
            return Err(ApiError::bad_request(format!(
                "network {:?} not found",
                nic.network
            )));
        }
    }
    check_nic_qos(&state, spec)?;
    check_security_groups(&state, spec)?;
    check_gpu_pools(&state, spec)?;
    let target = find_pool(&state, &req.pool)?;
    if remapped.container.is_some() {
        crate::containers::check_root_pool(&target)?;
    }
    // 라이브 복원은 새 VM을 고른 노드에서 곧바로 켠다: 신뢰된 노드를 요구하는 VM이면 그런 노드여야 한다(계획 205).
    let inv = crate::scheduler::Inventory::load(&state.cluster)?;
    let started = VmSpec {
        folder,
        ..remapped.clone()
    };
    let refused = |n: &Node| inv.not_trusted(&started, n).filter(|_| req.live);
    let node = if let Some(r) = &replica {
        check_online(&state, r.spec.node)?;
        r.spec.node
    } else if let Some(store) = &backup.spec.store {
        let trusted = |n: &Node| refused(n).is_none();
        let id = restore_store_node(
            &state,
            &backup,
            store,
            &target,
            req.node.as_deref(),
            trusted,
        )?;
        if let Some(n) = inv.nodes.iter().find(|n| n.id == id)
            && let Some(why) = refused(n)
        {
            let e = crate::vms::untrusted_node(n, why);
            return Err(match principal {
                Some(p) => crate::vms::hide_node_reasons(&state, p, e),
                None => e,
            });
        }
        id
    } else {
        let source = find_pool(&state, &backup.spec.pool)?;
        match (&req.node, backup.status.node) {
            (key, Some(stored)) => {
                if let Some(key) = key
                    && lookup::<NodeSpec>(&state.cluster, key)?.id != stored
                {
                    return Err(ApiError::conflict(
                        "backup_on_other_node",
                        format!(
                            "backup {:?} is stored on node {:?}",
                            backup.name,
                            node_name(&state, stored)?
                        ),
                    ));
                }
                check_online(&state, stored)?;
                let name = node_name(&state, stored)?;
                for pool in [&source, &target] {
                    check_pool_on(&state, pool, stored, || {
                        format!(
                            "storage pool {:?} is not available on node {:?}",
                            pool.name, name
                        )
                    })?;
                }
                stored
            }
            (Some(key), None) => {
                let node = lookup::<NodeSpec>(&state.cluster, key)?;
                check_online(&state, node.id)?;
                for pool in [&source, &target] {
                    check_pool_on(&state, pool, node.id, || {
                        format!(
                            "storage pool {:?} is not available on node {:?}",
                            pool.name, node.name
                        )
                    })?;
                }
                node.id
            }
            (None, None) => first_node(&state, |n| {
                pool_usable_on(&source, n) && pool_usable_on(&target, n)
            })?
            .ok_or_else(|| {
                ApiError::conflict(
                    "no_node",
                    format!(
                        "no online node can use both storage pools {:?} and {:?}",
                        source.name, target.name
                    ),
                )
            })?,
        }
    };
    if backup.status.parent.is_some() {
        let n = state
            .cluster
            .get::<NodeSpec>(node)?
            .ok_or_else(|| ApiError::not_found(format!("node {node} not found")))?;
        if !n.status.features.iter().any(|f| f == "incremental-backup") {
            return Err(ApiError::conflict(
                "cluster_upgrading",
                format!(
                    "node {:?} does not support incremental backups yet; upgrade it first",
                    n.name
                ),
            ));
        }
    }
    let remap = (!remap.is_empty()).then_some(remap);
    let op = if let Some(r) = replica {
        TaskOp::ReplicaRecover {
            replica: r.id,
            point: backup.id,
            name: req.name,
            folder,
            remap,
            test: req.test,
        }
    } else if req.live {
        TaskOp::BackupLiveRestore {
            backup: backup.id,
            name: req.name,
            pool: target.name,
            folder,
            remap,
        }
    } else {
        TaskOp::BackupRestore {
            backup: backup.id,
            name: req.name,
            pool: target.name,
            folder,
            remap,
        }
    };
    create_task(&state.cluster, op, Uuid::now_v7(), node).await
}

/// 되살릴 VM의 GPU 풀(계획 94-5 — 복원 맵을 쓴 뒤)이 이 클러스터에 있어야 한다. 없으면 400 `gpu_pool_missing`(`gpu_pools`로
/// 바꾸거나 `no_gpu`로 뺀다). 복원 일을 하는 노드에는 GPU 조건이 없다(디스크만 쓴다 — 켜기는 켜기 길이 본다).
fn check_gpu_pools(state: &AppState, spec: &VmSpec) -> Result<(), ApiError> {
    for g in &spec.gpus {
        if state
            .cluster
            .get_by_name::<orbivisor_types::gpu::GpuPoolSpec>(&g.pool)?
            .is_none()
        {
            return Err(ApiError::bad_request(format!(
                "gpu pool {:?} not found; map it with gpu_pools or drop the GPUs with no_gpu",
                g.pool
            ))
            .with_code("gpu_pool_missing"));
        }
    }
    Ok(())
}

/// 저장소 백업(계획 68 §8.6)을 되살릴 노드: `node`(저장소와 대상 풀을 쓸 수 있어야 함, 아니면 409 `store_not_on_node`·
/// `pool_not_on_node`·`pool_unavailable`) 또는 그런 온라인 노드 가운데 — `preferred`인 것을, 그 가운데 이 노드를 먼저 — 이름이 가장 앞선 노드(없으면 409
/// `no_node`). 저장소가 없으면 400, 준비되지 않았으면 409 `store_not_ready`.
fn restore_store_node(
    state: &AppState,
    backup: &Backup,
    store: &str,
    target: &StoragePool,
    node: Option<&str>,
    preferred: impl Fn(&Node) -> bool,
) -> Result<Uuid, ApiError> {
    let store = find_store(state, store)?;
    check_store(&store, false)?;
    if let Some(key) = node {
        let node = lookup::<NodeSpec>(&state.cluster, key)?;
        check_online(state, node.id)?;
        check_store_on(state, &store, node.id)?;
        check_pool_on(state, target, node.id, || {
            format!(
                "storage pool {:?} is not available on node {:?}",
                target.name, node.name
            )
        })?;
        return Ok(node.id);
    }
    let pool =
        crate::stores::backend_pool(&state.cluster, &store).map_err(ApiError::bad_request)?;
    let fits =
        |n: &Node| crate::stores::usable_on(&store, pool.as_ref(), n) && pool_usable_on(target, n);
    if let Some(me) = state.cluster.get::<NodeSpec>(state.node)?
        && me.status.online
        && fits(&me)
        && preferred(&me)
    {
        return Ok(me.id);
    }
    if let Some(id) = first_node(state, |n| fits(n) && preferred(n))? {
        return Ok(id);
    }
    first_node(state, fits)?.ok_or_else(|| {
        ApiError::conflict(
            "no_node",
            format!(
                "no online node can use both backup store {:?} and storage pool {:?} to restore backup {:?}",
                store.name, target.name, backup.name
            ),
        )
    })
}

/// `ready` 백업을 원격 클러스터 `remote`의 백업 풀 `pool`에 사본으로 보낼 Task를 돌려준다(202). Task는
/// 백업 파일이 있는 노드(공유가 아닌 풀은 파일을 쓴 노드)에서 돌고, 원격의 받기 API로 파일을 보내며 원본
/// `status.replicas`에 결과를 적는다. 원격 쪽 권한은 원격 토큰 주인의 역할이다(백업 쓰기, operator
/// 이상). 증분 백업은 체인의 앞 백업(원격에 사본이 없는 것)부터 차례로 보낸다(원격의 모든 노드가 증분
/// 받기를 알아야 한다). 원격이 없으면 404, 백업이 준비되지 않았으면 409 `backup_not_ready`, 지우는 중이거나
/// 같은 전체 백업에서 시작한 체인의 어느 백업이든(조상·자식·형제) 같은 원격으로 복제하는 Task가 끝나지
/// 않았으면 409 `backup_busy`, 파일을 읽을 노드가 없으면 409(`node_offline`, `pool_unavailable` 등), 옛
/// 노드가 있으면 409 `cluster_upgrading`.
#[utoipa::path(post, path = "/backups/{key}/actions/replicate", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    request_body = ReplicateRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn replicate_backup(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    Json(req): Json<ReplicateRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    // 원격 대상은 루트 `cluster.admin`(설계 §8, 리뷰 2 N3): 받는 클러스터는 폴더를 버리고 루트에 두므로 폴더의
    // `backup.create`로 보내면 그쪽의 모든 읽기 사용자에게 드러난다. 백업 자체의 권한은 경로표가 먼저 본다(404).
    state
        .authz
        .require_root(&principal, Privilege::ClusterAdmin)?;
    check_name(&req.pool)?;
    // 옛 노드는 복제 Task와 사본 기록을 모른다.
    require_current(&state.cluster)?;
    let backup = lookup::<BackupSpec>(&state.cluster, &key)?;
    let remote = lookup::<RemoteSpec>(&state.cluster, &req.remote)?;
    let task = start_backup_replicate(&state, &backup, &remote.name, req.pool).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 백업 `backup`의 체인 뿌리: `status.parent`를 따라간 전체 백업의 id. 목록에 없는 조상이나 이미 본
/// 백업(고리)에서 멈추면 그 앞의 백업이다.
fn chain_root(backups: &HashMap<Uuid, &Backup>, backup: &Backup) -> Uuid {
    let mut seen = HashSet::from([backup.id]);
    let mut root = backup;
    while let Some(parent) = root.status.parent
        && seen.insert(parent)
        && let Some(b) = backups.get(&parent)
    {
        root = b;
    }
    root.id
}

/// 백업 `backup`을 원격 `remote`의 백업 풀 `pool`로 보낼 Task를 만든다. 오류는 [`replicate_backup`]과
/// 같다. 복제 API와 백업 작업 스케줄러가 쓴다(권한 검사는 부르는 쪽).
pub(crate) async fn start_backup_replicate(
    state: &AppState,
    backup: &Backup,
    remote: &str,
    pool: String,
) -> Result<Task, ApiError> {
    require_current(&state.cluster)?;
    // 저장소 백업의 복제(없는 청크만 — 계획 68 §12.4): 원격의 같은 이름 저장소로
    if backup.spec.store.is_some() {
        require_feature(&state.cluster, BACKUP_STORE)?;
    }
    let remote = lookup::<RemoteSpec>(&state.cluster, remote)?;
    if backup.status.phase != BackupPhase::Ready {
        return Err(ApiError::conflict(
            "backup_not_ready",
            format!("backup {:?} is not ready", backup.name),
        ));
    }
    if backup_tasks(state, backup.id)?.contains(&"being deleted") {
        return Err(backup_busy(backup, "being deleted"));
    }
    // 증분 백업의 Task는 체인의 앞 백업도 보내므로 같은 전체 백업에서 시작한 체인(조상·자식·형제)의 어느
    // 백업이든 같은 원격으로 복제 중이면 안 된다.
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    let (_, backups) = state.cluster.list::<BackupSpec>()?;
    let backups: HashMap<Uuid, &Backup> = backups.iter().map(|b| (b.id, b)).collect();
    let root = chain_root(&backups, backup);
    if let Some(busy) = tasks
        .iter()
        .filter(|t| {
            !t.status.state.is_finished()
                && matches!(&t.spec.op, TaskOp::BackupReplicate { remote: r, .. } if *r == remote.name)
        })
        .filter_map(|t| backups.get(&t.spec.target))
        .find(|b| chain_root(&backups, b) == root)
    {
        return Err(backup_busy(
            busy,
            &format!("being replicated to remote {:?}", remote.name),
        ));
    }
    let node = replicate_node(state, backup)?;
    let op = TaskOp::BackupReplicate {
        remote: remote.name,
        pool,
    };
    create_task(&state.cluster, op, backup.id, node).await
}

/// 백업을 읽어 보낼 노드: 풀 백업은 파일이 있는 노드([`files_node`]), 저장소 백업은 저장소를 쓸 수 있는 노드(이 노드를
/// 먼저). 없으면 409.
pub(crate) fn replicate_node(state: &AppState, backup: &Backup) -> Result<Uuid, ApiError> {
    let Some(name) = &backup.spec.store else {
        let pool = find_pool(state, &backup.spec.pool)?;
        return files_node(state, backup, &pool);
    };
    let store = find_store(state, name)?;
    check_store(&store, false)?;
    store_task_node(state, &store)
}

/// 저장소를 쓰는 Task를 돌릴 온라인 노드(이 노드를 먼저). 없으면 409 `no_node`.
fn store_task_node(state: &AppState, store: &BackupStore) -> Result<Uuid, ApiError> {
    crate::stores::task_node(&state.cluster, store, Some(state.node))
        .map_err(ApiError::bad_request)?
        .ok_or_else(|| {
            ApiError::conflict(
                "no_node",
                format!("no online node can use backup store {:?}", store.name),
            )
        })
}

/// 저장소 백업을 지금 검증한다(202 — 저장소의 검증 Task, 계획 68 §10.5). 백업 풀의 백업은 400(저장소 백업만 검증한다),
/// 준비되지 않았으면 409 `backup_not_ready`, 저장소가 준비되지 않았으면 409 `store_not_ready`.
#[utoipa::path(post, path = "/backups/{key}/actions/verify", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn verify_backup(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    Path(key): Path<String>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, BACKUP_STORE)?;
    let backup = lookup::<BackupSpec>(&state.cluster, &key)?;
    let Some(name) = &backup.spec.store else {
        return Err(ApiError::bad_request(format!(
            "backup {:?} is in a backup pool; only backups in a backup store are verified (move it with convert)",
            backup.name
        )));
    };
    check_ready(&backup)?;
    let store = find_store(&state, name)?;
    check_store(&store, false)?;
    let task = crate::backup_stores::start_verify(&state, &store, vec![backup.id]).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

fn check_ready(backup: &Backup) -> Result<(), ApiError> {
    if backup.status.phase != BackupPhase::Ready {
        return Err(ApiError::conflict(
            "backup_not_ready",
            format!("backup {:?} is not ready", backup.name),
        ));
    }
    Ok(())
}

/// 저장소 `store`에 원본 `backup`을 옮기거나(`kind`) 복사한 백업이 이미 있으면 409 `backup_exists`
fn check_no_copy(
    state: &AppState,
    backup: &Backup,
    store: &str,
    kind: orbivisor_types::backup::BackupSourceKind,
) -> Result<(), ApiError> {
    let (_, backups) = state.cluster.list::<BackupSpec>()?;
    if let Some(b) = backups.iter().find(|b| {
        b.spec.store.as_deref() == Some(store)
            && b.status.phase != BackupPhase::Failed
            && b.spec
                .source
                .as_ref()
                .is_some_and(|s| s.backup == backup.id && s.kind == kind)
    }) {
        return Err(ApiError::conflict(
            "backup_exists",
            format!(
                "backup {:?} is already in backup store {store:?} as {:?}",
                backup.name, b.name
            ),
        ));
    }
    Ok(())
}

/// 옛 풀 백업을 저장소로 옮긴다(202 — `backup-convert` Task, 계획 68 §12.2). 원본은 남는다. 저장소 백업이면 400, 준비되지
/// 않았으면 409 `backup_not_ready`, 같은 저장소로 이미 옮겼으면 409 `backup_exists`, 저장소가 읽기 전용이면 409
/// `store_read_only`, 파일이 있는 노드가 저장소를 쓸 수 없으면 409 `store_not_on_node`.
#[utoipa::path(post, path = "/backups/{key}/actions/convert", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    request_body = StoreTargetRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn convert_backup(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    audit: crate::audit::AuditNote,
    Path(key): Path<String>,
    Json(req): Json<StoreTargetRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, BACKUP_STORE)?;
    let backup = lookup::<BackupSpec>(&state.cluster, &key)?;
    if backup.spec.store.is_some() {
        return Err(ApiError::bad_request(format!(
            "backup {:?} is already in a backup store; use copy",
            backup.name
        )));
    }
    check_ready(&backup)?;
    check_backup_idle(&state, &backup)?;
    let store = find_store(&state, &req.store)?;
    check_store(&store, true)?;
    check_no_copy(
        &state,
        &backup,
        &store.name,
        orbivisor_types::backup::BackupSourceKind::Convert,
    )?;
    crate::quota::check_backup_room(&state.cluster, backup.spec.vm_spec.folder)?;
    let pool = find_pool(&state, &backup.spec.pool)?;
    let node = files_node(&state, &backup, &pool)?;
    check_store_on(&state, &store, node)?;
    audit.detail(format!(
        "backup convert {} → store {}",
        backup.name, store.name
    ));
    let op = TaskOp::BackupConvert { store: store.name };
    let task = create_task(&state.cluster, op, backup.id, node).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 저장소 백업을 다른 저장소로 복사한다(202 — `backup-copy` Task, 계획 68 §12.5). 대상에 없는 청크만 쓴다(키가 다르면
/// 다시 암호화). 풀 백업이면 400(convert), 같은 저장소면 400, 이미 복사했으면 409 `backup_exists`, 대상이 읽기 전용이면
/// 409 `store_read_only`, 두 저장소를 함께 쓰는 온라인 노드가 없으면 409 `no_node`.
#[utoipa::path(post, path = "/backups/{key}/actions/copy", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    request_body = StoreTargetRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn copy_backup(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
    Path(key): Path<String>,
    Json(req): Json<StoreTargetRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, BACKUP_STORE)?;
    let backup = lookup::<BackupSpec>(&state.cluster, &key)?;
    let task = start_backup_copy(&state, &backup, &req.store).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 저장소 백업 `backup`을 저장소 `target`으로 복사할 Task를 만든다. 오류는 [`copy_backup`]과 같다. 복사 API와 백업 작업의
/// `copy_to`가 쓴다(권한 검사는 부르는 쪽).
pub(crate) async fn start_backup_copy(
    state: &AppState,
    backup: &Backup,
    target: &str,
) -> Result<Task, ApiError> {
    let Some(source) = &backup.spec.store else {
        return Err(ApiError::bad_request(format!(
            "backup {:?} is in a backup pool; move it to a backup store with convert",
            backup.name
        )));
    };
    if source == target {
        return Err(ApiError::bad_request(format!(
            "backup {:?} is already in backup store {target:?}",
            backup.name
        )));
    }
    check_ready(backup)?;
    if backup_tasks(state, backup.id)?.contains(&"being deleted") {
        return Err(backup_busy(backup, "being deleted"));
    }
    let from = find_store(state, source)?;
    check_store(&from, false)?;
    let to = find_store(state, target)?;
    check_store(&to, true)?;
    check_no_copy(
        state,
        backup,
        &to.name,
        orbivisor_types::backup::BackupSourceKind::Copy,
    )?;
    let fits = |n: &Node| {
        let a = crate::stores::backend_pool(&state.cluster, &from)
            .ok()
            .flatten();
        let b = crate::stores::backend_pool(&state.cluster, &to)
            .ok()
            .flatten();
        crate::stores::usable_on(&from, a.as_ref(), n)
            && crate::stores::usable_on(&to, b.as_ref(), n)
    };
    let node = match state.cluster.get::<NodeSpec>(state.node)? {
        Some(me) if me.status.online && fits(&me) => me.id,
        _ => first_node(state, fits)?.ok_or_else(|| {
            ApiError::conflict(
                "no_node",
                format!(
                    "no online node can use both backup stores {:?} and {:?}",
                    from.name, to.name
                ),
            )
        })?,
    };
    let op = TaskOp::BackupCopy { store: to.name };
    create_task(&state.cluster, op, backup.id, node).await
}
