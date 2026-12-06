//! 흐름 관측 범위(계획 89 §5, 기능 `flow-observe`): `/flow-watches` 만들기·목록·읽기·늘리기(`PATCH` — `until`·`note`)·
//! 지우기와 리더 정리([`upkeep`] — 상태 60초, 끝난 관측 `expired`, 7일 뒤 지움).
//!
//! 권한(§12): 관측은 VM 객체의 `network.flows`를 따른다. 만들기는 지금 범위에 드는 VM마다(폴더 범위면 그 폴더 안에 새로 둘
//! VM에도 — 나중에 든 VM도 덮으므로) `network.flows`가 있어야 하고, 읽기·늘리기·지우기는 지금 범위의 VM마다 `network.flows`가
//! 있는 관측만 보인다(아니면 404). 울타리 토큰(계획 88)은 울타리를 벗어날 수 없는 범위(`vms`가 모두 울타리 안, 또는 울타리
//! 레이블을 담은 `labels`)만 만들고 울타리 레이블이 붙은 관측만 바꾼다.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::authz::Privilege;
use orbivisor_types::authz_eval::AuthzTarget;
use orbivisor_types::flow::NodeFlows;
use orbivisor_types::flow_watch::{
    DEFAULT_WATCH_SECS, EXPIRED_KEEP_SECS, FlowWatch, FlowWatchScope, FlowWatchSpec,
    FlowWatchStatus, LogPolicy, MAX_FLOW_WATCHES, MAX_OBSERVED_NICS, MAX_STORED_FLOW_WATCHES,
    NicRef, ScopeRef, World, check_until, fill_collector, watch_nics, watch_status, watch_vms,
};
use orbivisor_types::folder::{Folder, FolderKind, FolderSpec};
use orbivisor_types::network::{Network, NetworkSpec};
use orbivisor_types::node::{FLOW_OBSERVE, NodeSpec};
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::security_group::{SecurityGroup, SecurityGroupSpec};
use orbivisor_types::vm::{Vm, VmSpec};
use serde::Deserialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Principal, unix_now};
use crate::authz::{AuthzObject, EffectiveIndex};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::{List, check_name, if_match, lookup};
use crate::state::AppState;

/// 리더가 관측 상태를 다시 셈하는 간격
pub(crate) const STATUS_EVERY: Duration = Duration::from_secs(60);

/// 범위를 셈할 클러스터 상태(한 번 떠 둔 것)
pub(crate) struct Snapshot {
    vms: Vec<Vm>,
    folders: Vec<Folder>,
    networks: Vec<Network>,
    groups: Vec<SecurityGroup>,
}

impl Snapshot {
    pub(crate) fn load(cluster: &Cluster) -> Result<Self, ClusterError> {
        Ok(Self {
            vms: cluster.list::<VmSpec>()?.1,
            folders: cluster.list::<FolderSpec>()?.1,
            networks: cluster.list::<NetworkSpec>()?.1,
            groups: cluster.list::<SecurityGroupSpec>()?.1,
        })
    }

    pub(crate) fn world(&self) -> World<'_> {
        World {
            vms: &self.vms,
            folders: &self.folders,
            networks: &self.networks,
            groups: &self.groups,
        }
    }
}

fn bad(e: impl std::fmt::Display) -> ApiError {
    ApiError::bad_request(e.to_string())
}

fn missing(key: &str) -> ApiError {
    ApiError::not_found(format!("{} {key:?} not found", Kind::FlowWatch.as_str()))
}

/// 폴더 범위의 폴더 안에 새로 둘 VM(나중에 드는 VM도 덮으므로 그 자리의 권한을 본다)
fn folder_slot(folder: Uuid) -> AuthzTarget {
    AuthzTarget::Object {
        kind: Kind::Vm,
        id: Uuid::nil(),
        folder: Some(folder),
    }
}

/// 이 관측을 볼 수 있나: 어디에서든 `network.flows`가 있고, 지금 범위의 VM마다(폴더 범위면 그 폴더 안에도) 있다.
pub(crate) fn visible(index: &EffectiveIndex, spec: &FlowWatchSpec, world: &World<'_>) -> bool {
    if index.is_all() {
        return true;
    }
    if !index.anywhere(Privilege::NetworkFlows) {
        return false;
    }
    if let Ok(ScopeRef::Folder { id, .. }) = spec.scope.kind()
        && !index
            .get(&folder_slot(id))
            .contains(Privilege::NetworkFlows)
    {
        return false;
    }
    let ids = watch_vms(spec, world);
    world
        .vms
        .iter()
        .filter(|vm| ids.contains(&vm.id))
        .all(|vm| {
            index
                .get(&vm.authz_target())
                .contains(Privilege::NetworkFlows)
        })
}

/// watch 사건의 관측 spec(JSON)을 볼 수 있나([`visible`]과 같다). 풀지 못하거나 상태를 읽지 못하면 보내지 않는다.
pub(crate) fn visible_json(
    cluster: &Cluster,
    index: &EffectiveIndex,
    spec: &serde_json::Value,
) -> bool {
    if index.is_all() {
        return true;
    }
    let Ok(spec) = serde_json::from_value::<FlowWatchSpec>(spec.clone()) else {
        return false;
    };
    Snapshot::load(cluster).is_ok_and(|snap| visible(index, &spec, &snap.world()))
}

/// 만들기의 권한: 범위가 가리키는 것이 있어야 하고(400), 범위의 VM마다 `network.flows`(그 VM을 읽을 수도 없으면 404,
/// 읽을 수 있으면 403), 폴더 범위면 그 폴더 안에 새로 둘 VM에도.
pub(crate) fn require_scope(
    state: &AppState,
    principal: &Principal,
    spec: &FlowWatchSpec,
    world: &World<'_>,
) -> Result<(), ApiError> {
    state
        .authz
        .require_anywhere(principal, Privilege::NetworkFlows)?;
    match spec.scope.kind().map_err(bad)? {
        ScopeRef::Vms(ids) => {
            if let Some(gone) = ids
                .iter()
                .find(|id| !world.vms.iter().any(|v| v.id == **id))
            {
                return Err(ApiError::bad_request(format!("VM {gone} not found")));
            }
        }
        ScopeRef::Folder { id, .. } => {
            let Some(folder) = world.folders.iter().find(|f| f.id == id) else {
                return Err(ApiError::bad_request(format!("folder {id} not found")));
            };
            if !matches!(folder.spec.kind, FolderKind::Vm | FolderKind::Workspace) {
                return Err(ApiError::bad_request(format!(
                    "folder {:?} holds no VMs",
                    folder.name
                )));
            }
            state.authz.require_in_folder(
                principal,
                Privilege::NetworkFlows,
                Kind::Vm,
                Some(id),
            )?;
        }
        ScopeRef::Network(id) => {
            if !world.networks.iter().any(|n| n.id == id) {
                return Err(ApiError::bad_request(format!("network {id} not found")));
            }
        }
        ScopeRef::SecurityGroup(id) => {
            if !world.groups.iter().any(|g| g.id == id) {
                return Err(ApiError::bad_request(format!(
                    "security group {id} not found"
                )));
            }
        }
        ScopeRef::Labels(_) => {}
    }
    let ids = watch_vms(spec, world);
    for vm in world.vms.iter().filter(|vm| ids.contains(&vm.id)) {
        state
            .authz
            .require(principal, Privilege::NetworkFlows, vm)?;
    }
    Ok(())
}

/// 울타리 토큰(계획 88)의 범위: 울타리를 벗어날 수 없는 것만 — `vms`(모두 울타리 안) 또는 울타리 레이블을 모두 담은
/// `labels`. 폴더·네트워크·그룹 범위는 나중에 울타리 밖 VM을 덮을 수 있어 403 `fence_violation`.
pub(crate) fn require_fenced_scope(
    fence: Option<&crate::fence::Fence>,
    spec: &FlowWatchSpec,
    world: &World<'_>,
) -> Result<(), ApiError> {
    let Some(f) = fence else {
        return Ok(());
    };
    match spec.scope.kind().map_err(bad)? {
        ScopeRef::Vms(ids) => {
            for vm in world.vms.iter().filter(|vm| ids.contains(&vm.id)) {
                crate::fence::require_inside(fence, &format!("VM {:?}", vm.name), &vm.labels)?;
            }
            Ok(())
        }
        ScopeRef::Labels(labels) if f.iter().all(|(k, v)| labels.get(k) == Some(v)) => Ok(()),
        _ => Err(crate::fence::violation(
            "a fenced token can only watch VMs by id or by labels that include its fence".into(),
        )),
    }
}

/// 끝나지 않은 관측(`except` 빼고)에 `spec`을 더해도 상한(관측 64개·NIC 5,000) 안인지, 새로 만들면(`except`가 없으면) 남겨 둔
/// 끝난 관측까지 256개 안인지. 아니면 409 `flow_watch_limit`.
pub(crate) fn check_limits(
    watches: &[FlowWatch],
    except: Option<Uuid>,
    spec: &FlowWatchSpec,
    world: &World<'_>,
    now: u64,
) -> Result<(), ApiError> {
    if except.is_none() && watches.len() >= MAX_STORED_FLOW_WATCHES {
        return Err(ApiError::conflict(
            "flow_watch_limit",
            format!(
                "there are already {} flow watches (ended ones are kept for 7 days); delete ended ones first",
                watches.len()
            ),
        ));
    }
    let active: Vec<&FlowWatch> = watches
        .iter()
        .filter(|w| Some(w.id) != except && !w.spec.expired(now))
        .collect();
    if active.len() >= MAX_FLOW_WATCHES {
        return Err(ApiError::conflict(
            "flow_watch_limit",
            format!("there are already {MAX_FLOW_WATCHES} flow watches; delete one first"),
        ));
    }
    let mut nics: BTreeSet<NicRef> = watch_nics(spec, world);
    for w in active {
        nics.extend(watch_nics(&w.spec, world));
    }
    if nics.len() > MAX_OBSERVED_NICS {
        return Err(ApiError::conflict(
            "flow_watch_limit",
            format!(
                "flow watches would observe {} NICs (at most {MAX_OBSERVED_NICS}); narrow the scope",
                nics.len()
            ),
        ));
    }
    Ok(())
}

/// 관측 이름이 주어지지 않으면 `watch-<id 끝 8자>`
pub(crate) fn default_name(id: Uuid) -> String {
    let hex = id.simple().to_string();
    format!("watch-{}", &hex[hex.len() - 8..])
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateFlowWatchRequest {
    /// 관측 이름(없으면 `watch-<8자>`)
    #[serde(default)]
    #[schema(nullable = false)]
    pub name: Option<String>,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    pub scope: FlowWatchScope,
    /// 끝 시각(유닉스 초, 지금부터 30일 안). 없으면 7일 뒤.
    #[serde(default)]
    #[schema(nullable = false)]
    pub until: Option<u64>,
    #[serde(default)]
    pub log: LogPolicy,
    #[serde(default)]
    #[schema(nullable = false)]
    pub note: Option<String>,
}

/// 흐름 관측을 만든다. 범위는 칸 하나(`vms`·`folder`·`network`·`security_group`·`labels`)이고 늘 다시 셈한다(폴더에 새로
/// 든 VM도). 범위의 VM마다 `network.flows`가 있어야 하고, 끝나지 않은 관측이 64개거나 덮는 NIC가 5,000을 넘거나 7일 남겨 두는
/// 끝난 관측까지 256개면 409 `flow_watch_limit`. 모든 노드가 `flow-observe`를 알아야 한다(409 `cluster_upgrading`).
#[utoipa::path(post, path = "/flow-watches", tag = "flows",
    request_body = CreateFlowWatchRequest,
    responses((status = 201, body = Resource<FlowWatchSpec, FlowWatchStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_flow_watch(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CreateFlowWatchRequest>,
) -> Result<(StatusCode, Json<FlowWatch>), ApiError> {
    require_feature(&state.cluster, FLOW_OBSERVE)?;
    let now = unix_now();
    let spec = FlowWatchSpec {
        scope: req.scope,
        until: req.until.unwrap_or(now + DEFAULT_WATCH_SECS),
        log: req.log,
        note: req.note.filter(|n| !n.is_empty()),
    };
    spec.validate().map_err(bad)?;
    check_until(spec.until, now).map_err(bad)?;
    let mut watch = Resource::new(String::new(), spec);
    watch.name = match req.name {
        Some(name) => {
            check_name(&name)?;
            name
        }
        None => default_name(watch.id),
    };
    let fence = crate::fence::of(&state, &principal)?;
    let mut labels = req.labels;
    crate::fence::label_new(fence.as_ref(), &mut labels)?;
    watch.labels = labels;
    // 상한은 끝나지 않은 관측 모두를 보므로 만들기를 줄 세운다.
    let _lock = state.vm_lock.lock().await;
    let snap = Snapshot::load(&state.cluster)?;
    let world = snap.world();
    require_scope(&state, &principal, &watch.spec, &world)?;
    require_fenced_scope(fence.as_ref(), &watch.spec, &world)?;
    let (_, watches) = state.cluster.list::<FlowWatchSpec>()?;
    check_limits(&watches, None, &watch.spec, &world, now)?;
    watch.status = watch_status(&watch.spec, &world, &FlowWatchStatus::default(), now);
    watch.revision = state.cluster.create(&watch).await?;
    audit.detail(format!(
        "flow watch {:?}: {} NICs until {}",
        watch.name, watch.status.nics, watch.spec.until
    ));
    Ok((StatusCode::CREATED, Json(watch)))
}

/// 볼 수 있는 흐름 관측(범위의 VM마다 `network.flows`가 있는 것)
#[utoipa::path(get, path = "/flow-watches", tag = "flows",
    responses((status = 200, body = List<Resource<FlowWatchSpec, FlowWatchStatus>>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_flow_watches(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<List<FlowWatch>>, ApiError> {
    let (revision, watches) = state.cluster.list::<FlowWatchSpec>()?;
    let index = state.authz.index((&principal).into())?;
    let items = if index.is_all() {
        watches
    } else if !index.anywhere(Privilege::NetworkFlows) {
        vec![]
    } else {
        let snap = Snapshot::load(&state.cluster)?;
        let world = snap.world();
        watches
            .into_iter()
            .filter(|w| visible(&index, &w.spec, &world))
            .collect()
    };
    Ok(Json(List { revision, items }))
}

/// 관측 하나를 찾아 볼 수 있는지 본다(못 보면 없는 것과 같은 404).
fn find(state: &AppState, principal: &Principal, key: &str) -> Result<FlowWatch, ApiError> {
    let watch = lookup::<FlowWatchSpec>(&state.cluster, key)?;
    let index = state.authz.index(principal.into())?;
    if !index.is_all() {
        let snap = Snapshot::load(&state.cluster)?;
        if !visible(&index, &watch.spec, &snap.world()) {
            return Err(missing(key));
        }
    }
    Ok(watch)
}

#[utoipa::path(get, path = "/flow-watches/{key}", tag = "flows",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<FlowWatchSpec, FlowWatchStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_flow_watch(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<FlowWatch>, ApiError> {
    Ok(Json(find(&state, &principal, &key)?))
}

/// 흐름 관측에서 바꿀 값. 주어진 칸만 바꾼다.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FlowWatchPatch {
    /// 새 끝 시각(유닉스 초, 지금부터 30일 안). 끝난 관측도 다시 켠다(상한을 다시 본다).
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub until: Option<u64>,
    /// 빈 글이면 메모를 지운다.
    #[serde(default)]
    #[schema(nullable = false, default)]
    pub note: Option<String>,
}

/// 끝 시각을 늘리거나(줄이기도 된다) 메모를 바꾼다. `If-Match`가 없으면 읽은 revision에 쓰고 그 사이 바뀌었으면 다시
/// 읽어 바꾼다.
#[utoipa::path(patch, path = "/flow-watches/{key}", tag = "flows",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = FlowWatchPatch,
    responses((status = 200, body = Resource<FlowWatchSpec, FlowWatchStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn patch_flow_watch(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(req): Json<FlowWatchPatch>,
) -> Result<Json<FlowWatch>, ApiError> {
    require_feature(&state.cluster, FLOW_OBSERVE)?;
    let expected = if_match(&headers)?;
    let fence = crate::fence::of(&state, &principal)?;
    let _lock = state.vm_lock.lock().await;
    for _ in 0..10 {
        let watch = find(&state, &principal, &key)?;
        crate::fence::require_inside(
            fence.as_ref(),
            &format!("flow watch {:?}", watch.name),
            &watch.labels,
        )?;
        if let Some(expected) = expected
            && expected != watch.revision
        {
            return Err(ClusterError::Rejected(Rejection::RevisionMismatch {
                expected,
                actual: watch.revision,
            })
            .into());
        }
        let now = unix_now();
        let mut spec = watch.spec.clone();
        if let Some(until) = req.until {
            check_until(until, now).map_err(bad)?;
            spec.until = until;
        }
        if let Some(note) = &req.note {
            spec.note = Some(note.clone()).filter(|n| !n.is_empty());
        }
        spec.validate().map_err(bad)?;
        if spec == watch.spec {
            return Ok(Json(watch));
        }
        let snap = Snapshot::load(&state.cluster)?;
        let world = snap.world();
        if watch.spec.expired(now) && !spec.expired(now) {
            let (_, watches) = state.cluster.list::<FlowWatchSpec>()?;
            check_limits(&watches, Some(watch.id), &spec, &world, now)?;
        }
        match state
            .cluster
            .update_spec(watch.id, Some(watch.revision), watch.labels.clone(), &spec)
            .await
        {
            Ok(_) => {}
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. }))
                if expected.is_none() =>
            {
                continue;
            }
            Err(e) => return Err(e.into()),
        }
        // 끝남이 바뀌었으면 상태도 바로 고친다(정리 작업을 기다리지 않게). 실패하면 다음 정리가 고친다.
        let mut updated = lookup::<FlowWatchSpec>(&state.cluster, &watch.id.to_string())?;
        let status = watch_status(&updated.spec, &world, &updated.status, now);
        if status != updated.status
            && let Ok(revision) = state
                .cluster
                .update_status_checked::<FlowWatchSpec>(updated.id, updated.revision, &status)
                .await
        {
            updated.status = status;
            updated.revision = revision;
        }
        audit.detail(format!(
            "flow watch {:?} until {}",
            updated.name, updated.spec.until
        ));
        return Ok(Json(updated));
    }
    Err(ApiError::conflict(
        "busy",
        "the flow watch kept changing while being updated; try again",
    ))
}

/// 관측을 지운다(그 NIC는 다음 맞춤에서 기록을 멈춘다). 이미 남긴 흐름 기록은 보존 기간대로 남는다.
#[utoipa::path(delete, path = "/flow-watches/{key}", tag = "flows",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_flow_watch(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    require_feature(&state.cluster, FLOW_OBSERVE)?;
    let watch = find(&state, &principal, &key)?;
    let fence = crate::fence::of(&state, &principal)?;
    crate::fence::require_inside(
        fence.as_ref(),
        &format!("flow watch {:?}", watch.name),
        &watch.labels,
    )?;
    state
        .cluster
        .delete::<FlowWatchSpec>(watch.id, if_match(&headers)?)
        .await?;
    audit.detail(format!("flow watch {:?}", watch.name));
    Ok(StatusCode::NO_CONTENT)
}

/// 리더 정리가 할 일
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Upkeep {
    /// 상태가 바뀌었다(읽은 revision에서만 쓴다)
    Status {
        id: Uuid,
        revision: u64,
        status: FlowWatchStatus,
    },
    /// 끝난 지 7일이 지났다
    Delete { id: Uuid, revision: u64 },
}

/// 관측마다 할 일(순수): 끝난 지 [`EXPIRED_KEEP_SECS`]가 지났으면 지우고, 아니면 새 상태가 다를 때만 쓴다.
/// `collectors`는 노드마다 수집기 상태(노드 status `flows` — 계획 89-3)로, 관측 상태의 노드 줄에 옮긴다.
pub(crate) fn plan_upkeep(
    watches: &[FlowWatch],
    world: &World<'_>,
    collectors: &BTreeMap<Uuid, NodeFlows>,
    now: u64,
) -> Vec<Upkeep> {
    watches
        .iter()
        .filter_map(|w| {
            if now >= w.spec.until.saturating_add(EXPIRED_KEEP_SECS) {
                return Some(Upkeep::Delete {
                    id: w.id,
                    revision: w.revision,
                });
            }
            let mut status = watch_status(&w.spec, world, &w.status, now);
            fill_collector(&mut status, collectors);
            (status != w.status).then_some(Upkeep::Status {
                id: w.id,
                revision: w.revision,
                status,
            })
        })
        .collect()
}

/// 리더 정리(janitor tick, [`STATUS_EVERY`]마다): 관측 상태(NIC 수·노드·끝남)를 바뀔 때만 쓰고 끝난 지 7일 지난 관측을
/// 지운다. 그사이 바뀌었으면 다음 차례에 다시 본다. 관측이 없으면 아무것도 읽지 않는다.
pub(crate) async fn upkeep(cluster: &Cluster, last: &mut Option<Instant>) {
    if last.is_some_and(|at| at.elapsed() < STATUS_EVERY) {
        return;
    }
    *last = Some(Instant::now());
    let Ok((_, watches)) = cluster.list::<FlowWatchSpec>() else {
        return;
    };
    if watches.is_empty() {
        return;
    }
    let Ok(snap) = Snapshot::load(cluster) else {
        return;
    };
    // 노드 수집기 상태(계획 89-3). 읽지 못하면 앞 값을 잇는다.
    let collectors: BTreeMap<Uuid, NodeFlows> = cluster
        .list::<NodeSpec>()
        .map(|(_, nodes)| {
            nodes
                .into_iter()
                .filter_map(|n| Some((n.id, n.status.flows?)))
                .collect()
        })
        .unwrap_or_default();
    for action in plan_upkeep(&watches, &snap.world(), &collectors, unix_now()) {
        let result = match &action {
            Upkeep::Status {
                id,
                revision,
                status,
            } => cluster
                .update_status_checked::<FlowWatchSpec>(*id, *revision, status)
                .await
                .map(|_| ()),
            Upkeep::Delete { id, revision } => cluster
                .delete::<FlowWatchSpec>(*id, Some(*revision))
                .await
                .map(|_| ()),
        };
        match result {
            Ok(()) if matches!(action, Upkeep::Delete { .. }) => {
                tracing::info!(?action, "janitor: deleted an expired flow watch")
            }
            Ok(()) => {}
            Err(e) => tracing::info!(?action, error = %e, "janitor: flow watch upkeep not applied"),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn watch(until: u64, status: FlowWatchStatus) -> FlowWatch {
        let spec: FlowWatchSpec =
            serde_json::from_value(json!({ "scope": { "labels": { "a": "b" } }, "until": until }))
                .unwrap();
        let mut w = Resource::new("w", spec);
        w.status = status;
        w.revision = 3;
        w
    }

    /// 정리 표: 바뀐 상태만 쓰고, 끝나면 `expired`, 끝난 지 7일이면 지운다.
    #[test]
    fn upkeep_plan() {
        let world = World {
            vms: &[],
            folders: &[],
            networks: &[],
            groups: &[],
        };
        let now = 1_000_000;
        let none = BTreeMap::new();
        let fresh = watch(now + 1, FlowWatchStatus::default());
        assert!(plan_upkeep(std::slice::from_ref(&fresh), &world, &none, now).is_empty());
        let stale = watch(
            now + 1,
            FlowWatchStatus {
                nics: 4,
                ..Default::default()
            },
        );
        assert_eq!(
            plan_upkeep(std::slice::from_ref(&stale), &world, &none, now),
            vec![Upkeep::Status {
                id: stale.id,
                revision: 3,
                status: FlowWatchStatus::default()
            }]
        );
        let ended = watch(now, FlowWatchStatus::default());
        assert_eq!(
            plan_upkeep(std::slice::from_ref(&ended), &world, &none, now),
            vec![Upkeep::Status {
                id: ended.id,
                revision: 3,
                status: FlowWatchStatus {
                    expired: true,
                    ..Default::default()
                }
            }]
        );
        let old = watch(
            now - EXPIRED_KEEP_SECS,
            FlowWatchStatus {
                expired: true,
                ..Default::default()
            },
        );
        assert_eq!(
            plan_upkeep(std::slice::from_ref(&old), &world, &none, now),
            vec![Upkeep::Delete {
                id: old.id,
                revision: 3
            }]
        );
        assert!(default_name(old.id).starts_with("watch-") && default_name(old.id).len() == 14);
    }

    /// NIC 상한: 끝나지 않은 관측이 덮는 NIC 합(겹치면 하나)이 5,000을 넘으면 409, 끝난 관측과 바꾸는 관측 자신은 세지 않는다.
    #[test]
    fn nic_limit() {
        let vm = |n: usize| -> Vm {
            let nics: Vec<_> = (0..n)
                .map(|_| json!({ "network": "lan", "model": "virtio" }))
                .collect();
            let spec: VmSpec = serde_json::from_value(
                json!({ "cpu": { "cores": 1 }, "memory_mib": 512, "machine": "virt", "nics": nics }),
            )
            .unwrap();
            Resource::new(format!("vm-{n}"), spec)
        };
        let vms = vec![vm(3_000), vm(2_000), vm(1)];
        let world = World {
            vms: &vms,
            folders: &[],
            networks: &[],
            groups: &[],
        };
        let now = 1_000;
        let of = |ids: &[&Vm], until: u64| -> FlowWatch {
            let ids: Vec<Uuid> = ids.iter().map(|v| v.id).collect();
            let spec: FlowWatchSpec =
                serde_json::from_value(json!({ "scope": { "vms": ids }, "until": until })).unwrap();
            Resource::new("w", spec)
        };
        let big = of(&[&vms[0], &vms[1]], now + 1);
        let small = of(&[&vms[2]], now + 1);
        assert!(check_limits(&[], None, &big.spec, &world, now).is_ok());
        // 겹치는 NIC는 하나로 센다.
        assert!(check_limits(std::slice::from_ref(&big), None, &big.spec, &world, now).is_ok());
        let err =
            check_limits(std::slice::from_ref(&big), None, &small.spec, &world, now).unwrap_err();
        assert_eq!(
            (err.status, err.code),
            (StatusCode::CONFLICT, "flow_watch_limit")
        );
        let ended = of(&[&vms[0], &vms[1]], now);
        assert!(check_limits(std::slice::from_ref(&ended), None, &small.spec, &world, now).is_ok());
        assert!(
            check_limits(
                std::slice::from_ref(&big),
                Some(big.id),
                &small.spec,
                &world,
                now
            )
            .is_ok()
        );
        // 끝난 관측도 256개면 새로 만들지 못한다(늘리기는 따로 — 끝나지 않은 것만 센다).
        let ended: Vec<FlowWatch> = (0..MAX_STORED_FLOW_WATCHES)
            .map(|_| of(&[&vms[2]], now))
            .collect();
        let err = check_limits(&ended, None, &small.spec, &world, now).unwrap_err();
        assert_eq!(err.code, "flow_watch_limit");
        assert!(check_limits(&ended, Some(ended[0].id), &small.spec, &world, now).is_ok());
    }
}
