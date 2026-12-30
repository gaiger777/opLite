//! 공유 폴더 API(계획 194 2부): `/shares`. 스토리지 폴더의 객체이고 쓰기는 `storage.allocate`, VM에 붙이기는 `share.use`다. 파일
//! 시스템 안의 경로는 응답·watch·감사에 내지 않는다. 지우기는 먼저 상태에 `deleting`을 적는다. 상태 머신이 붙인 VM이 없을 때만 받고,
//! 그 뒤로는 새로 붙이지 못하므로 다른 노드의 요청과 겹쳐도 하나만 된다.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::authz::Privilege;
use orbivisor_types::node::SHARED_FOLDERS;
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::share::{
    MAX_SNAPSHOTS, ShareSnapshots, ShareSpec, ShareStatus, SharedFolder, VmShare, in_use,
};
use orbivisor_types::storage::StoragePool;
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus};
use orbivisor_types::vm::{Vm, VmSpec};
use serde::Deserialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::authz::AuthzObject;
use crate::backup_jobs::present;
use crate::ceph_fs::managed_fs;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::{CreateRequest, List, check_name, if_match, lookup};
use crate::state::AppState;
use crate::tasks::create_task;
use crate::volumes::{find_pool, once_pool_checked, pool_node};

fn invalid(e: impl std::fmt::Display) -> ApiError {
    ApiError::bad_request(e.to_string()).with_code("invalid_share")
}

/// 경로를 뺀 보기
fn view(mut share: SharedFolder) -> SharedFolder {
    share.status.path = None;
    share
}

/// 상태를 바꾼다. `change`가 거짓이면 쓰지 않는다. 지워졌으면 할 일이 없다.
pub(crate) async fn update_status(
    cluster: &Cluster,
    id: Uuid,
    mut change: impl FnMut(&mut ShareStatus) -> bool,
) -> Result<(), ClusterError> {
    loop {
        let Some(share) = cluster.get::<ShareSpec>(id)? else {
            return Ok(());
        };
        let mut status = share.status;
        if !change(&mut status) {
            return Ok(());
        }
        match cluster
            .update_status_checked::<ShareSpec>(id, share.revision, &status)
            .await
        {
            Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => return Ok(()),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e),
        }
    }
}

/// 공유 폴더의 Task를 돌릴 노드: Orbivisor가 만든 파일 시스템이면 관리자 키가 있는 mon 노드, 아니면 풀을 쓸 수 있는 노드
pub(crate) fn task_node(state: &AppState, pool: &StoragePool) -> Result<Uuid, ApiError> {
    match managed_fs(&state.cluster, pool)? {
        Some((ceph, _)) => crate::ceph::pool_node(state, &ceph),
        None => pool_node(state, pool),
    }
}

/// 이 공유 폴더를 다루는 끝나지 않은 Task가 있으면 409 `share_busy`
fn check_idle(state: &AppState, share: &SharedFolder) -> Result<(), ApiError> {
    let (_, tasks) = state.cluster.list::<TaskSpec>()?;
    let busy = tasks.iter().any(|t| {
        t.spec.target == share.id && t.spec.op.is_share() && !t.status.state.is_finished()
    });
    if busy {
        return Err(ApiError::conflict(
            "share_busy",
            format!("shared folder {:?} is being changed", share.name),
        ));
    }
    Ok(())
}

fn check_ready(share: &SharedFolder) -> Result<(), ApiError> {
    if share.status.deleting {
        return Err(ApiError::conflict(
            "share_gone",
            format!("shared folder {:?} is being deleted", share.name),
        ));
    }
    if !share.status.ready {
        return Err(ApiError::conflict(
            "share_not_ready",
            format!("shared folder {:?} is not ready yet", share.name),
        ));
    }
    Ok(())
}

/// 디스크 할당량이 있는 폴더 안에서는 크기 제한이 있어야 한다(없으면 할당량을 지킬 길이 없다).
pub(crate) fn check_limit(cluster: &Cluster, spec: &ShareSpec) -> Result<(), ApiError> {
    if spec.quota_bytes.is_none() && crate::quota::limits_disk(cluster, spec.folder)? {
        return Err(ApiError::conflict(
            "share_limit_required",
            "the folder has a disk quota; give the shared folder a size limit (quota_bytes)",
        ));
    }
    Ok(())
}

/// 폴더 `id`를 `spec`으로 바꾸면 디스크 할당량 안에 들게 되는 공유 폴더에 크기 제한이 모두 있는지([`check_limit`])
pub(crate) fn check_folder(
    cluster: &Cluster,
    id: Uuid,
    spec: &orbivisor_types::folder::FolderSpec,
) -> Result<(), ApiError> {
    let own = spec.quota.as_ref().is_some_and(|q| q.disk_bytes.is_some());
    if !own && !crate::quota::limits_disk(cluster, spec.parent)? {
        return Ok(());
    }
    for share in cluster.list::<ShareSpec>()?.1 {
        if share.spec.quota_bytes.is_none()
            && crate::quota::is_inside(cluster, share.spec.folder, id)?
        {
            return Err(ApiError::conflict(
                "share_limit_required",
                "a folder with a disk quota can only contain shared folders with a size limit \
                 (quota_bytes)",
            ));
        }
    }
    Ok(())
}

/// 손으로 만든 스냅샷과 일정이 남길 스냅샷이 Ceph의 상한 안에 드는지. 일정은 새것을 만든 뒤 옛것을 지우므로 하나를 더 센다.
fn check_room(by_hand: usize, plan: Option<ShareSnapshots>) -> Result<(), ApiError> {
    if by_hand + plan.map_or(0, |p| usize::from(p.keep) + 1) > MAX_SNAPSHOTS {
        return Err(ApiError::conflict(
            "too_many_share_snapshots",
            format!(
                "a shared folder can have at most {MAX_SNAPSHOTS} snapshots, including the ones \
                 its schedule keeps"
            ),
        ));
    }
    Ok(())
}

fn by_hand(share: &SharedFolder) -> usize {
    let list = &share.status.snapshots;
    list.iter().filter(|s| !s.scheduled).count()
}

/// 볼 수 있는 공유 폴더들
#[utoipa::path(get, path = "/shares", tag = "storage",
    responses((status = 200, body = List<Resource<ShareSpec, ShareStatus>>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_shares(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<List<SharedFolder>>, ApiError> {
    let (revision, items) = state.cluster.list::<ShareSpec>()?;
    let mut items = state.authz.filter(&principal, items)?;
    items.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Json(List {
        revision,
        items: items.into_iter().map(view).collect(),
    }))
}

#[utoipa::path(get, path = "/shares/{key}", tag = "storage",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<ShareSpec, ShareStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_share(
    State(state): State<Arc<AppState>>,
    Path(key): Path<String>,
) -> Result<Json<SharedFolder>, ApiError> {
    // 경로표가 이 공유 폴더를 읽을 수 있는지 봤다.
    Ok(Json(view(lookup(&state.cluster, &key)?)))
}

/// 풀에 맞는 스펙인지. 만들기와 선언형의 미리 확인이 함께 쓴다.
pub(crate) fn check_spec(state: &AppState, spec: &ShareSpec) -> Result<(), ApiError> {
    let pool = find_pool(state, &spec.pool)?;
    let managed = managed_fs(&state.cluster, &pool)?.is_some();
    spec.validate(&pool, managed).map_err(invalid)?;
    check_limit(&state.cluster, spec)
}

/// 공유 폴더를 만드는 Task(202): 폴더와 풀의 `storage.allocate`. 풀은 CephFS나 NFS다. 크기 제한과 스냅샷 일정은 Orbivisor가 만든
/// CephFS에서만 된다. 디스크 할당량이 있는 폴더에서 제한이 없으면 409 `share_limit_required`.
#[utoipa::path(post, path = "/shares", tag = "storage",
    request_body = CreateRequest<ShareSpec>,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_share(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CreateRequest<ShareSpec>>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, SHARED_FOLDERS)?;
    check_name(&req.name)?;
    let allocate = Privilege::StorageAllocate;
    state
        .authz
        .require_new(&principal, allocate, Kind::SharedFolder, req.spec.folder)?;
    let pool = find_pool(&state, &req.spec.pool)?;
    state.authz.require(&principal, allocate, &pool)?;
    check_spec(&state, &req.spec)?;
    let node = once_pool_checked(&state, &pool.name, || task_node(&state, &pool)).await?;
    let mut share: SharedFolder = Resource::new(req.name, req.spec);
    share.labels = req.labels;
    state.cluster.create(&share).await?;
    match create_task(&state.cluster, TaskOp::ShareCreate, share.id, node).await {
        Ok(task) => {
            audit.detail(format!("shared-folder create {}", share.name));
            Ok((StatusCode::ACCEPTED, Json(task)))
        }
        Err(e) => {
            let _ = state.cluster.delete::<ShareSpec>(share.id, None).await;
            Err(e)
        }
    }
}

/// 바꿀 값. 적지 않은 값은 그대로 둔다.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SharePatch {
    /// 크기 제한(바이트). `null`이면 푼다. 쓰는 크기보다 작게 하면 새 쓰기만 막힌다.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<u64>, nullable, default)]
    pub quota_bytes: Option<Option<u64>>,
    /// 스냅샷 일정. `null`이면 끈다. 이미 만든 스냅샷은 남는다.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<ShareSnapshots>, nullable, default)]
    pub snapshots: Option<Option<ShareSnapshots>>,
}

/// 크기 제한이나 스냅샷 일정을 바꾸는 Task(202). 만들지 못한 공유 폴더면 다시 만든다.
#[utoipa::path(patch, path = "/shares/{key}", tag = "storage",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = SharePatch,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn patch_share(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(req): Json<SharePatch>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    let mut share = lookup::<ShareSpec>(&state.cluster, &key)?;
    check_idle(&state, &share)?;
    let op = if share.status.ready {
        check_ready(&share)?;
        TaskOp::ShareUpdate
    } else {
        TaskOp::ShareCreate
    };
    if let Some(quota) = req.quota_bytes {
        share.spec.quota_bytes = quota;
    }
    if let Some(plan) = req.snapshots {
        share.spec.snapshots = plan;
    }
    let pool = find_pool(&state, &share.spec.pool)?;
    let managed = managed_fs(&state.cluster, &pool)?.is_some();
    share.spec.validate(&pool, managed).map_err(invalid)?;
    if req.quota_bytes.is_some() {
        check_limit(&state.cluster, &share.spec)?;
    }
    check_room(by_hand(&share), share.spec.snapshots)?;
    let node = task_node(&state, &pool)?;
    let expected = if_match(&headers)?.unwrap_or(share.revision);
    state
        .cluster
        .update_spec(share.id, Some(expected), share.labels.clone(), &share.spec)
        .await?;
    let task = create_task(&state.cluster, op, share.id, node).await?;
    audit.detail(format!("shared-folder update {}", share.name));
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 공유 폴더와 그 안의 파일·스냅샷을 지우는 Task(202). 붙인 VM이 있으면 409 `share_in_use`.
#[utoipa::path(delete, path = "/shares/{key}", tag = "storage",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_share(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    let share = lookup::<ShareSpec>(&state.cluster, &key)?;
    check_idle(&state, &share)?;
    refuse_used(&state, &principal, &share.name)?;
    let node = match state
        .cluster
        .get_by_name::<orbivisor_types::storage::StoragePoolSpec>(&share.spec.pool)?
    {
        Some(pool) => task_node(&state, &pool)?,
        None => state.node,
    };
    let expected = if_match(&headers)?.unwrap_or(share.revision);
    if !share.status.deleting {
        let mut status = share.status.clone();
        status.deleting = true;
        status.error = None;
        state
            .cluster
            .update_status_checked::<ShareSpec>(share.id, expected, &status)
            .await?;
    }
    match create_task(&state.cluster, TaskOp::ShareDelete, share.id, node).await {
        Ok(task) => {
            audit.detail(format!("shared-folder delete {}", share.name));
            Ok((StatusCode::ACCEPTED, Json(task)))
        }
        Err(e) => {
            // 아직 아무것도 지우지 않았다. 다시 붙일 수 있게 표시를 푼다.
            if !share.status.deleting {
                let _ = update_status(&state.cluster, share.id, |s| {
                    std::mem::take(&mut s.deleting)
                })
                .await;
            }
            Err(e)
        }
    }
}

/// 붙인 VM이 있으면 409 `share_in_use`. 볼 수 없는 VM의 이름은 말하지 않는다.
fn refuse_used(state: &AppState, principal: &Principal, share: &str) -> Result<(), ApiError> {
    let (_, vms) = state.cluster.list::<VmSpec>()?;
    let mut users = vms
        .iter()
        .filter(|vm| in_use(vm).any(|s| s.share == share))
        .peekable();
    if users.peek().is_none() {
        return Ok(());
    }
    let who = users
        .find(|vm| !state.authz.hides(principal, *vm))
        .map_or("a VM".into(), |vm| format!("VM {:?}", vm.name));
    Err(ApiError::conflict(
        "share_in_use",
        format!("shared folder {share:?} is attached to {who}; detach it first"),
    ))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ShareSnapshotRequest {
    /// 스냅샷 이름. 게스트에서 `.snap` 아래의 폴더 이름이 된다.
    pub name: String,
}

/// 스냅샷을 만드는 Task(202). Orbivisor가 만든 CephFS의 공유 폴더만 된다.
#[utoipa::path(post, path = "/shares/{key}/snapshots", tag = "storage",
    params(("key" = String, Path, description = "id or name")),
    request_body = ShareSnapshotRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_share_snapshot(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<ShareSnapshotRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    check_name(&req.name)?;
    let share = lookup::<ShareSpec>(&state.cluster, &key)?;
    if share.status.snapshots.iter().any(|s| s.name == req.name) {
        return Err(ApiError::conflict(
            "share_snapshot_exists",
            format!(
                "shared folder {:?} already has a snapshot {:?}",
                share.name, req.name
            ),
        ));
    }
    check_room(by_hand(&share) + 1, share.spec.snapshots)?;
    audit.detail(format!(
        "shared-folder snapshot {} {}",
        share.name, req.name
    ));
    let op = TaskOp::ShareSnapshotCreate {
        name: req.name,
        scheduled: false,
    };
    let task = start_snapshot(&state, &share, op).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 스냅샷을 지우는 Task(202)
#[utoipa::path(delete, path = "/shares/{key}/snapshots/{name}", tag = "storage",
    params(("key" = String, Path, description = "id or name"), ("name" = String, Path)),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_share_snapshot(
    State(state): State<Arc<AppState>>,
    audit: AuditNote,
    Path((key, name)): Path<(String, String)>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    let share = lookup::<ShareSpec>(&state.cluster, &key)?;
    if !share.status.snapshots.iter().any(|s| s.name == name) {
        return Err(ApiError::not_found(format!(
            "shared folder {:?} has no snapshot {name:?}",
            share.name
        )));
    }
    audit.detail(format!(
        "shared-folder snapshot-delete {} {name}",
        share.name
    ));
    let task = start_snapshot(&state, &share, TaskOp::ShareSnapshotDelete { name }).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 스냅샷 Task를 만든다. API와 일정이 함께 쓴다.
pub(crate) async fn start_snapshot(
    state: &AppState,
    share: &SharedFolder,
    op: TaskOp,
) -> Result<Task, ApiError> {
    check_ready(share)?;
    check_idle(state, share)?;
    let pool = find_pool(state, &share.spec.pool)?;
    let Some((ceph, _)) = managed_fs(&state.cluster, &pool)? else {
        return Err(invalid(orbivisor_types::share::ShareError::Unmanaged(
            pool.name,
        )));
    };
    let node = crate::ceph::pool_node(state, &ceph)?;
    create_task(&state.cluster, op, share.id, node).await
}

/// 스펙의 공유 폴더 가운데 이 클러스터에 없거나 지우는 중인 것이 있는지
pub(crate) fn missing(cluster: &Cluster, spec: &VmSpec) -> Result<bool, ClusterError> {
    for s in &spec.shares {
        let found = cluster.get_by_name::<ShareSpec>(&s.share)?;
        if found.is_none_or(|f| f.status.deleting) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 다른 클러스터로는 옮기지 않는다: 폴더는 이 클러스터의 풀에 있다.
pub(crate) fn refuse(vm: &Vm, what: &str) -> Result<(), ApiError> {
    if in_use(vm).next().is_none() {
        return Ok(());
    }
    Err(ApiError::conflict(
        "share_attached",
        format!(
            "VM {:?} uses shared folders of this cluster; detach them before {what}",
            vm.name
        ),
    ))
}

/// VM에 새로 붙이거나 바꾼 공유 폴더: 볼 수 있고 `share.use`가 있고 준비돼 있어야 한다. 볼 수 없는 것은 없는 것과 같게 답한다.
pub(crate) fn check_vm(
    state: &AppState,
    principal: &Principal,
    spec: &VmSpec,
    current: Option<&VmSpec>,
) -> Result<(), ApiError> {
    if spec.shares.is_empty() {
        return Ok(());
    }
    require_feature(&state.cluster, SHARED_FOLDERS)?;
    let fence = crate::fence::of(state, principal)?;
    let had = current.map_or(&[][..], |c| &c.shares);
    let changed: Vec<&VmShare> = spec.shares.iter().filter(|s| !had.contains(s)).collect();
    for want in changed {
        let share = state
            .cluster
            .get_by_name::<ShareSpec>(&want.share)?
            .filter(|s| !state.authz.hides(principal, s))
            .ok_or_else(|| {
                ApiError::bad_request(format!("shared folder {:?} not found", want.share))
            })?;
        if !state
            .authz
            .allows(principal, Privilege::ShareUse, share.authz_target())
        {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "forbidden",
                format!(
                    "permission denied: attaching shared folder {:?} needs share.use on it",
                    share.name
                ),
            ));
        }
        // 울타리 토큰(계획 88)은 울타리 안의 공유 폴더만 붙인다.
        let what = format!("shared folder {:?}", share.name);
        crate::fence::require_inside(fence.as_ref(), &what, &share.labels)?;
        check_ready(&share)?;
    }
    Ok(())
}

/// 감사 기록에 적을 VM의 공유 폴더. 바뀌지 않았으면 없다.
pub(crate) fn note(spec: &VmSpec, before: Option<&VmSpec>) -> Option<String> {
    if before.map_or(&[][..], |b| &b.shares) == &spec.shares[..] {
        return None;
    }
    let one = |s: &VmShare| format!("{}{}", s.share, if s.read_only { ":ro" } else { "" });
    let list: Vec<String> = spec.shares.iter().map(one).collect();
    Some(match list.is_empty() {
        true => "vm.shares none".into(),
        false => format!("vm.shares {}", list.join(",")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_schedule_needs_room_for_one_more_than_it_keeps() {
        let keep = |keep| {
            Some(ShareSnapshots {
                every_hours: 1,
                keep,
            })
        };
        assert!(check_room(100, None).is_ok());
        assert!(check_room(101, None).is_err());
        assert!(check_room(0, keep(99)).is_ok());
        assert!(check_room(1, keep(99)).is_err());
        assert!(check_room(89, keep(10)).is_ok());
        assert!(check_room(90, keep(10)).is_err());
    }
}
