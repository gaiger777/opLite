//! 흐름 제안 적용·집행·선언형 내보내기(계획 89-7, 설계 §9.2·§9.3).
//!
//! - `POST /flow-suggestions/{key}/apply` → Task `flow-suggestion-apply`(202): 사람이 승인한 제안을 **기록만**(기본)으로 건다.
//!   차례: 지문 확인 → 새 그룹을 규칙 없이 모두 만들고(서로 가리키는 원격 그룹) 규칙 넣기 → 고른 고치기를 기존 그룹에
//!   (`If-Match`) → 그룹 없던 NIC에 새 그룹(VM마다 `If-Match`) → 적용한 VM에 막힘만 지켜보기 관측(`monitor_days`, 기본 14일).
//!   중간에 실패하면 한 것을 거꾸로 되돌리고(NIC 원래 목록 → 고친 규칙 원래대로 → 만든 그룹 지우기) 제안은 `ready`로, 되돌리지
//!   못한 것은 Task 오류에 적는다. 쓰기는 보통 처리기를 요청한 주체로 부른다(검사·이력 출처 `task`가 REST와 한 길).
//! - `POST /flow-suggestions/{key}/enforce`: 적용한 그룹을 집행으로(사람이 단추로 — 저절로 올리지 않는다, §18 물음 5).
//! - `GET /flow-suggestions/{key}/manifest`: 선언형 SecurityGroup 문서 + "NIC에 걸 그룹" 표(VM 문서는 만들지 않는다).
//!
//! 권한(§9.2): 적용·집행은 제안을 볼 수 있고(범위 VM마다 `network.flows`) 그룹 쓰기(`network.config`)와 NIC를 바꾸는 VM마다
//! `vm.config`. 적용 Task는 요청을 받은 API 노드에서 돈다 — 요청한 주체는 그 노드 메모리에만 있어 노드가 다시 시작하면 Task가
//! 실패한다(`apply_lost` — 아무것도 바꾸기 전).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use futures_util::future::BoxFuture;
use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_types::authz::Privilege;
use orbivisor_types::flow::FlowNic;
use orbivisor_types::flow_simulate::{FixedGroup, Selected, Selection, suggestion_change};
use orbivisor_types::flow_suggest::fingerprint;
use orbivisor_types::flow_suggestion::{
    AppliedGroup, AppliedSuggestion, FlowSuggestion, FlowSuggestionSpec, FlowSuggestionStatus,
    SuggestionState,
};
use orbivisor_types::flow_watch::{FlowWatchScope, FlowWatchSpec, LogPolicy, MAX_SCOPE_VMS};
use orbivisor_types::manifest::{Manifest, ManifestKind};
use orbivisor_types::node::{FLOW_SUGGESTIONS, SG_AUDIT, SG_REMOTE_GROUP};
use orbivisor_types::resource::Resource;
use orbivisor_types::security_group::{SecurityGroupMode, SecurityGroupSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus};
use orbivisor_types::vm::VmSpec;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Principal, unix_now};
use crate::cluster::require_feature;
use crate::declarative::kinds::check_route;
use crate::error::{ApiError, Json, Query};
use crate::flow_suggestions::{find, present, require_ready, scope_of, select_error};
use crate::flow_watches::Snapshot;
use crate::resources::{CreateRequest, UpdateRequest, if_match, lookup};
use crate::security_groups::{SecurityGroupPatch, create_security_group, patch_security_group};
use crate::state::AppState;

/// 지켜보기 기본 일수(§9.2)와 상한(관측 기간 상한 30일)
pub const DEFAULT_MONITOR_DAYS: u16 = 14;
pub const MAX_MONITOR_DAYS: u16 = 30;
/// 적용 Task가 결과 없이 끝났을 때 제안에 남기는 까닭
pub(crate) const INTERRUPTED: &str = "the apply task ended without finishing (the node restarted?); check the security groups and NICs named in this suggestion before applying again";

/// 시험 자리(`AppState::flow_apply_hook`): VM id를 받아 기다릴 일
pub type FlowApplyHook = Arc<dyn Fn(Uuid) -> BoxFuture<'static, ()> + Send + Sync>;

/// 이 노드가 받은 적용 하나(적용 Task가 가져간다)
pub(crate) struct ApplyJob {
    principal: Principal,
    request: FlowSuggestionApplyRequest,
    task: Uuid,
}

/// 제안 id → 적용(노드 메모리)
#[derive(Default)]
pub(crate) struct ApplyJobs(Mutex<HashMap<Uuid, ApplyJob>>);

impl ApplyJobs {
    fn put(&self, suggestion: Uuid, job: ApplyJob) {
        self.0.lock().unwrap().insert(suggestion, job);
    }

    /// 그 Task의 적용을 가져간다(다른 Task의 것이면 두지 않는다)
    fn take(&self, suggestion: Uuid, task: Uuid) -> Option<ApplyJob> {
        let mut jobs = self.0.lock().unwrap();
        match jobs.get(&suggestion) {
            Some(j) if j.task == task => jobs.remove(&suggestion),
            _ => None,
        }
    }

    fn drop_for(&self, suggestion: Uuid, task: Uuid) {
        let _ = self.take(suggestion, task);
    }
}

fn audit_mode() -> SecurityGroupMode {
    SecurityGroupMode::Audit
}

fn default_monitor_days() -> u16 {
    DEFAULT_MONITOR_DAYS
}

/// 적용 요청
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FlowSuggestionApplyRequest {
    /// 새 그룹의 모드: `audit`(기본 — 막을 것을 기록하고 통과, 뒤에 `enforce`로 올림) 또는 `enforce`(곧바로 막음)
    #[serde(default = "audit_mode")]
    #[schema(default = "audit")]
    pub mode: SecurityGroupMode,
    /// 적용한 VM의 막힘을 지켜볼 일수(막힘만 기록하는 관측, 0이면 지켜보지 않음, 30까지)
    #[serde(default = "default_monitor_days")]
    #[schema(default = 14, minimum = 0, maximum = 30)]
    pub monitor_days: u16,
    /// 적용할 묶음 이름(`groups[].name`) — 없으면 모두
    #[serde(default)]
    #[schema(nullable = false)]
    pub groups: Option<Vec<String>>,
    /// 얹을 고치기 열쇠(`fixes[].key`) — 없으면 모두
    #[serde(default)]
    #[schema(nullable = false)]
    pub fixes: Option<Vec<String>>,
}

impl Default for FlowSuggestionApplyRequest {
    fn default() -> Self {
        Self {
            mode: SecurityGroupMode::Audit,
            monitor_days: DEFAULT_MONITOR_DAYS,
            groups: None,
            fixes: None,
        }
    }
}

/// 고른 것의 NIC를 VM마다(VM 이름 차례 — 되풀이해도 같은 차례)
fn nics_by_vm(sel: &Selected, snap: &Snapshot) -> Vec<(Uuid, Vec<(u16, String)>)> {
    let mut by: BTreeMap<Uuid, Vec<(u16, String)>> = BTreeMap::new();
    for (vm, nic, g) in &sel.nics {
        by.entry(*vm).or_default().push((*nic, g.clone()));
    }
    let world = snap.world();
    let name = |id: &Uuid| {
        world
            .vms
            .iter()
            .find(|v| v.id == *id)
            .map(|v| v.name.clone())
            .unwrap_or_default()
    };
    let mut out: Vec<_> = by.into_iter().collect();
    out.sort_by_key(|(id, _)| (name(id), *id));
    out
}

/// 적용·집행의 권한(§9.2): 새 그룹이 있으면 그룹 만들기(`network.config`), 고칠 그룹마다 바꾸기, NIC를 바꾸는 VM마다
/// `vm.config`(경로표의 `PUT /vms/{key}`와 같은 확인)
fn require_apply(
    state: &AppState,
    principal: &Principal,
    new_groups: bool,
    groups: impl IntoIterator<Item = Uuid>,
    vms: impl IntoIterator<Item = Uuid>,
) -> Result<(), ApiError> {
    // 새 그룹은 루트에 생긴다: 루트 `network.config`(계획 102-3 — 그룹 만들기 경로는 이제 처리기가 본다)
    if new_groups {
        state
            .authz
            .require_root(principal, Privilege::NetworkConfig)?;
    }
    for id in groups {
        check_route(
            state,
            principal,
            ("PATCH", "/security-groups/{key}"),
            Some(id),
        )?;
    }
    for id in vms {
        check_route(state, principal, ("PUT", "/vms/{key}"), Some(id))?;
    }
    Ok(())
}

/// 제안을 적용한다(202, Task `flow-suggestion-apply`, 대상은 제안). 제안이 `ready`여야 하고(`stale`은 409
/// `suggestion_stale` — 다시 셈), 그룹 쓰기(`network.config`)와 NIC를 바꾸는 VM마다 `vm.config`가 있어야 한다(403).
/// 기록만은 `sg-audit`, 원격 그룹 규칙은 `sg-remote-group`, 모두 `flow-suggestions`를 모든 노드가 알아야 한다(409
/// `cluster_upgrading`). Task가 도는 동안 제안은 `applying`이고, 끝나면 `applied`(기록만)·`enforced`, 실패하면 되돌리고 `ready`.
#[utoipa::path(post, path = "/flow-suggestions/{key}/apply", tag = "flows",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = FlowSuggestionApplyRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn apply_flow_suggestion(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
    body: Option<Json<FlowSuggestionApplyRequest>>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, FLOW_SUGGESTIONS)?;
    let req = body.map(|Json(r)| r).unwrap_or_default();
    if req.monitor_days > MAX_MONITOR_DAYS {
        return Err(ApiError::bad_request(format!(
            "monitor_days is at most {MAX_MONITOR_DAYS}"
        )));
    }
    let expected = if_match(&headers)?;
    let (stored, index, snap) = find(&state, &principal, &key)?;
    if let Some(expected) = expected
        && expected != stored.revision
    {
        return Err(ClusterError::Rejected(Rejection::RevisionMismatch {
            expected,
            actual: stored.revision,
        })
        .into());
    }
    let shown = present(stored.clone(), &index, &snap);
    require_ready(&shown, false)?;
    let world = snap.world();
    let selected = suggestion_change(
        &stored.status.result,
        &world,
        &Selection {
            groups: req.groups.as_deref(),
            fixes: req.fixes.as_deref(),
            mode: req.mode,
        },
    )
    .map_err(select_error)?;
    if req.mode == SecurityGroupMode::Audit && !selected.groups.is_empty() {
        require_feature(&state.cluster, SG_AUDIT)?;
    }
    if selected
        .groups
        .iter()
        .flat_map(|(_, s)| &s.rules)
        .chain(selected.fixes.iter().flat_map(|f| &f.rules))
        .any(|r| r.remote_group.is_some())
    {
        require_feature(&state.cluster, SG_REMOTE_GROUP)?;
    }
    let vms: BTreeSet<Uuid> = selected.nics.iter().map(|(vm, _, _)| *vm).collect();
    require_apply(
        &state,
        &principal,
        !selected.groups.is_empty(),
        selected.fixes.iter().map(|f| f.id),
        vms.iter().copied(),
    )?;
    // ready → applying(읽은 revision에서만 — 두 적용이 겹치지 않게)
    let task_id = Uuid::now_v7();
    let applying = FlowSuggestionStatus {
        state: SuggestionState::Applying,
        since: unix_now(),
        task: Some(task_id),
        error: None,
        ..stored.status.clone()
    };
    let revision = state
        .cluster
        .update_status_checked::<FlowSuggestionSpec>(stored.id, stored.revision, &applying)
        .await?;
    let detail = format!(
        "flow suggestion {:?}: apply as {:?} — {} groups, {} fixed groups, {} NICs, watch {} days",
        stored.name,
        req.mode,
        selected.groups.len(),
        selected.fixes.len(),
        selected.nics.len(),
        req.monitor_days
    );
    state.flow_applies.put(
        stored.id,
        ApplyJob {
            principal,
            request: req,
            task: task_id,
        },
    );
    let task = match crate::tasks::create_task_with_id(
        &state.cluster,
        task_id,
        TaskOp::FlowSuggestionApply,
        stored.id,
        state.node,
    )
    .await
    {
        Ok(task) => task,
        Err(e) => {
            state.flow_applies.drop_for(stored.id, task_id);
            let _ = state
                .cluster
                .update_status_checked::<FlowSuggestionSpec>(stored.id, revision, &stored.status)
                .await;
            return Err(e);
        }
    };
    audit.detail(detail);
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 적용한 그룹(기록만)을 집행으로 올린다(§9.3 — 사람이 부른다). 제안이 `applied`여야 하고(이미 `enforced`면 그대로 200),
/// 그 그룹을 바꾸기(`network.config`)와 적용한 VM마다 `vm.config`가 있어야 한다. 그 사이 지운 그룹은 건너뛴다. 답은 바뀐 제안.
#[utoipa::path(post, path = "/flow-suggestions/{key}/enforce", tag = "flows",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<FlowSuggestionSpec, FlowSuggestionStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn enforce_flow_suggestion(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Json<FlowSuggestion>, ApiError> {
    require_feature(&state.cluster, FLOW_SUGGESTIONS)?;
    let (stored, index, snap) = find(&state, &principal, &key)?;
    let applied = match (stored.status.state, &stored.status.applied) {
        (SuggestionState::Enforced, _) => return Ok(Json(present(stored, &index, &snap))),
        (SuggestionState::Applied, Some(a)) => a.clone(),
        _ => {
            return Err(ApiError::conflict(
                "suggestion_not_applied",
                "only a suggestion applied in audit mode can be enforced",
            ));
        }
    };
    let world = snap.world();
    let live: Vec<&AppliedGroup> = applied
        .groups
        .iter()
        .filter(|g| world.groups.iter().any(|x| x.id == g.id))
        .collect();
    let vms: BTreeSet<Uuid> = applied
        .nics
        .iter()
        .map(|n| n.vm)
        .filter(|id| world.vms.iter().any(|v| v.id == *id))
        .collect();
    require_apply(
        &state,
        &principal,
        false,
        live.iter().map(|g| g.id),
        vms.iter().copied(),
    )?;
    for g in &live {
        Box::pin(patch_security_group(
            State(state.clone()),
            principal.clone(),
            Path(g.id.to_string()),
            HeaderMap::new(),
            Json(SecurityGroupPatch {
                description: None,
                rules: None,
                mode: Some(SecurityGroupMode::Enforce),
            }),
        ))
        .await?;
    }
    let now = unix_now();
    let updated = set_status(&state.cluster, stored.id, |st| {
        if st.state != SuggestionState::Applied {
            return None;
        }
        let mut st = st.clone();
        st.state = SuggestionState::Enforced;
        st.since = now;
        if let Some(a) = &mut st.applied {
            a.enforced_at = Some(now);
        }
        Some(st)
    })
    .await
    .map_err(ApiError::from)?;
    audit.detail(format!(
        "flow suggestion {:?}: enforced {} groups",
        stored.name,
        live.len()
    ));
    let s = updated.unwrap_or(stored);
    let snap = Snapshot::load(&state.cluster)?;
    Ok(Json(present(s, &index, &snap)))
}

/// 제안 status를 다시 읽어 고쳐 쓴다(읽은 revision에서만, 몇 번까지). `f`가 없음을 주면 쓰지 않는다.
async fn set_status(
    cluster: &orbivisor_cluster::Cluster,
    id: Uuid,
    f: impl Fn(&FlowSuggestionStatus) -> Option<FlowSuggestionStatus>,
) -> Result<Option<FlowSuggestion>, ClusterError> {
    for _ in 0..10 {
        let Some(mut s) = cluster.get::<FlowSuggestionSpec>(id)? else {
            return Ok(None);
        };
        let Some(status) = f(&s.status) else {
            return Ok(None);
        };
        match cluster
            .update_status_checked::<FlowSuggestionSpec>(id, s.revision, &status)
            .await
        {
            Ok(revision) => {
                s.revision = revision;
                s.status = status;
                return Ok(Some(s));
            }
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

// ---------------------------------------------------------------------------------------------------------------- 내보내기

#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct ManifestParams {
    /// 새 그룹 문서의 모드(기본 `audit` — 적용과 같다). 적용한 제안은 지금 그룹 그대로라 쓰지 않는다.
    #[param(inline)]
    pub mode: Option<SecurityGroupMode>,
}

/// NIC 하나에 걸 그룹(선언형 VM 문서는 스펙 통째라 만들지 않고 표로 준다)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ManifestNic {
    pub vm: Uuid,
    pub vm_name: String,
    pub nic: u16,
    pub security_groups: Vec<String>,
}

/// 선언형 내보내기(§9.2): SecurityGroup 문서(새 그룹, 그다음 고친 기존 그룹)와 NIC 표
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct FlowSuggestionManifest {
    pub documents: Vec<Manifest>,
    pub nics: Vec<ManifestNic>,
}

/// 제안을 선언형 문서로 낸다(GitOps·Terraform에서 손으로 옮김). 준비된 제안은 고른 것 없이 모든 묶음·고치기를(`mode`의 모드로),
/// 적용한 제안은 적용한 그룹과 고친 그룹의 지금 스펙과 NIC를 낸다. 셈한 뒤 고칠 그룹이 바뀌었으면 409 `suggestion_stale`.
#[utoipa::path(get, path = "/flow-suggestions/{key}/manifest", tag = "flows",
    params(("key" = String, Path, description = "id or name"), ManifestParams),
    responses((status = 200, body = FlowSuggestionManifest), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn flow_suggestion_manifest(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    Query(params): Query<ManifestParams>,
) -> Result<Json<FlowSuggestionManifest>, ApiError> {
    let (stored, index, snap) = find(&state, &principal, &key)?;
    let world = snap.world();
    let vm_name = |id: Uuid| {
        world
            .vms
            .iter()
            .find(|v| v.id == id)
            .map(|v| v.name.clone())
            .unwrap_or_default()
    };
    let doc = |name: &str, spec: &SecurityGroupSpec| -> Result<Manifest, ApiError> {
        Ok(Manifest::new(
            ManifestKind::SecurityGroup,
            name,
            serde_json::to_value(spec).map_err(ApiError::internal)?,
        ))
    };
    let mut out = FlowSuggestionManifest {
        documents: vec![],
        nics: vec![],
    };
    if let Some(applied) = stored.status.applied.as_ref().filter(|_| {
        matches!(
            stored.status.state,
            SuggestionState::Applied | SuggestionState::Enforced
        )
    }) {
        for g in applied.groups.iter().chain(&applied.fixed) {
            if let Some(live) = world.groups.iter().find(|x| x.id == g.id) {
                out.documents.push(doc(&live.name, &live.spec)?);
            }
        }
        for n in &applied.nics {
            if let Some(nic) = world
                .vms
                .iter()
                .find(|v| v.id == n.vm)
                .and_then(|v| v.spec.nics.get(usize::from(n.nic)))
            {
                out.nics.push(ManifestNic {
                    vm: n.vm,
                    vm_name: vm_name(n.vm),
                    nic: n.nic,
                    security_groups: nic.security_groups.clone(),
                });
            }
        }
        return Ok(Json(out));
    }
    let shown = present(stored.clone(), &index, &snap);
    require_ready(&shown, true)?;
    let selected = suggestion_change(
        &stored.status.result,
        &world,
        &Selection {
            mode: params.mode.unwrap_or(SecurityGroupMode::Audit),
            ..Selection::default()
        },
    )
    .map_err(select_error)?;
    for (name, spec) in &selected.groups {
        out.documents.push(doc(name, spec)?);
    }
    for f in &selected.fixes {
        if let Some(g) = world.groups.iter().find(|g| g.id == f.id) {
            let spec = SecurityGroupSpec {
                rules: f.rules.clone(),
                ..g.spec.clone()
            };
            out.documents.push(doc(&g.name, &spec)?);
        }
    }
    for (vm, nic, g) in &selected.nics {
        out.nics.push(ManifestNic {
            vm: *vm,
            vm_name: vm_name(*vm),
            nic: *nic,
            security_groups: vec![g.clone()],
        });
    }
    Ok(Json(out))
}

// ---------------------------------------------------------------------------------------------------------------- Task

/// 되돌릴 것(한 차례대로 쌓고 거꾸로 푼다)
#[derive(Default)]
struct Undo {
    /// 만든 그룹(id, 이름)
    created: Vec<(Uuid, String)>,
    /// 고친 그룹
    fixed: Vec<FixedGroup>,
    /// 새 그룹을 건 NIC(VM, [(NIC, 그룹)])
    nics: Vec<(Uuid, Vec<(u16, String)>)>,
}

impl Undo {
    /// 거꾸로 되돌린다(Raft에 바로 — 우리가 쓴 그대로일 때만). 되돌리지 못한 것의 글을 돌려준다.
    async fn run(&self, state: &AppState) -> Vec<String> {
        let cluster = &state.cluster;
        let mut left = Vec::new();
        for (vm, nics) in self.nics.iter().rev() {
            let mut done = false;
            for _ in 0..5 {
                let Ok(Some(v)) = cluster.get::<VmSpec>(*vm) else {
                    break;
                };
                let mut spec = v.spec.clone();
                for (i, g) in nics {
                    if let Some(n) = spec.nics.get_mut(usize::from(*i))
                        && n.security_groups == [g.clone()]
                    {
                        n.security_groups.clear();
                    }
                }
                if spec == v.spec {
                    done = true;
                    break;
                }
                match cluster
                    .update_spec(v.id, Some(v.revision), v.labels.clone(), &spec)
                    .await
                {
                    Ok(_) => {
                        done = true;
                        break;
                    }
                    Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
                    Err(_) => break,
                }
            }
            if !done {
                left.push(format!("security groups of the NICs of VM {vm}"));
            }
        }
        for f in self.fixed.iter().rev() {
            let restored = match cluster.get::<SecurityGroupSpec>(f.id) {
                Ok(Some(g)) if g.spec.rules == f.rules => {
                    let spec = SecurityGroupSpec {
                        rules: f.before.clone(),
                        ..g.spec.clone()
                    };
                    cluster
                        .update_spec(g.id, Some(g.revision), g.labels.clone(), &spec)
                        .await
                        .is_ok()
                }
                // 그 사이 다른 사람이 바꿨으면 그대로 둔다(덮지 않음)
                _ => false,
            };
            if !restored {
                left.push(format!("the rules of security group {:?}", f.name));
            }
        }
        let vms = cluster.list::<VmSpec>().map(|l| l.1).unwrap_or_default();
        for (id, name) in self.created.iter().rev() {
            let used = vms
                .iter()
                .any(|v| v.spec.nics.iter().any(|n| n.security_groups.contains(name)));
            if used
                || cluster
                    .delete::<SecurityGroupSpec>(*id, None)
                    .await
                    .is_err_and(|e| {
                        !matches!(e, ClusterError::Rejected(Rejection::NotFound { .. }))
                    })
            {
                left.push(format!("security group {name:?} (delete it by hand)"));
            }
        }
        left
    }
}

/// 처리기 오류를 단계 글로
fn step_error(what: impl std::fmt::Display, e: ApiError) -> String {
    format!("{what}: {} ({})", e.message, e.code)
}

/// 앞으로 가는 단계(§9.2 2~5). 실패하면 그 단계 글(되돌림은 부른 쪽이).
async fn forward(
    state: &Arc<AppState>,
    job: &ApplyJob,
    suggestion: &FlowSuggestion,
    sel: &Selected,
    snap: &Snapshot,
    undo: &mut Undo,
) -> Result<AppliedSuggestion, String> {
    let p = &job.principal;
    let mut applied = AppliedSuggestion {
        at: 0,
        task: job.task,
        mode: job.request.mode,
        groups: vec![],
        fixed: vec![],
        fixes: vec![],
        nics: vec![],
        watch: None,
        monitor_until: None,
        enforced_at: None,
        warnings: vec![],
    };
    // 2. 새 그룹: 서로 가리킬 수 있으므로 규칙 없이 모두 만든 뒤 규칙을 넣는다.
    let mut made = Vec::new();
    for (name, spec) in &sel.groups {
        let empty = SecurityGroupSpec {
            rules: vec![],
            ..spec.clone()
        };
        let (_, Json(g)) = Box::pin(create_security_group(
            State(state.clone()),
            p.clone(),
            Json(CreateRequest {
                name: name.clone(),
                labels: BTreeMap::new(),
                spec: empty,
            }),
        ))
        .await
        .map_err(|e| step_error(format_args!("create security group {name:?}"), e))?;
        undo.created.push((g.id, name.clone()));
        applied.groups.push(AppliedGroup {
            id: g.id,
            name: name.clone(),
        });
        made.push((g.id, g.revision, name, spec));
    }
    for (id, revision, name, spec) in made.iter().filter(|m| !m.3.rules.is_empty()) {
        Box::pin(patch_security_group(
            State(state.clone()),
            p.clone(),
            Path(id.to_string()),
            crate::declarative::kinds::if_match(*revision),
            Json(SecurityGroupPatch {
                description: None,
                rules: Some(spec.rules.clone()),
                mode: None,
            }),
        ))
        .await
        .map_err(|e| step_error(format_args!("rules of security group {name:?}"), e))?;
    }
    // 3. 고른 고치기(셈할 때 지문으로 본 그 revision에)
    let world = snap.world();
    for f in &sel.fixes {
        let revision = world
            .groups
            .iter()
            .find(|g| g.id == f.id)
            .map(|g| g.revision)
            .ok_or_else(|| format!("security group {:?} is gone", f.name))?;
        Box::pin(patch_security_group(
            State(state.clone()),
            p.clone(),
            Path(f.id.to_string()),
            crate::declarative::kinds::if_match(revision),
            Json(SecurityGroupPatch {
                description: None,
                rules: Some(f.rules.clone()),
                mode: None,
            }),
        ))
        .await
        .map_err(|e| step_error(format_args!("fix security group {:?}", f.name), e))?;
        undo.fixed.push(f.clone());
        applied.fixed.push(AppliedGroup {
            id: f.id,
            name: f.name.clone(),
        });
        applied.fixes.extend(f.keys.iter().cloned());
    }
    // 4. 그룹 없던 NIC에 새 그룹(VM마다 지금 revision에 If-Match — 그 사이 바뀌면 412로 멈추고 되돌린다)
    for (vm_id, nics) in nics_by_vm(sel, snap) {
        let vm = lookup::<VmSpec>(&state.cluster, &vm_id.to_string())
            .map_err(|e| step_error(format_args!("VM {vm_id}"), e))?;
        let mut spec = vm.spec.clone();
        for (i, g) in &nics {
            let nic = spec
                .nics
                .get_mut(usize::from(*i))
                .ok_or_else(|| format!("VM {:?} has no NIC {i} any more", vm.name))?;
            if !nic.security_groups.is_empty() {
                return Err(format!(
                    "NIC {i} of VM {:?} got security groups after the suggestion was computed",
                    vm.name
                ));
            }
            nic.security_groups = vec![g.clone()];
        }
        if let Some(hook) = &state.flow_apply_hook {
            hook(vm.id).await;
        }
        Box::pin(crate::vms::update_vm(
            State(state.clone()),
            p.clone(),
            AuditNote::detached(),
            Path(vm.id.to_string()),
            crate::declarative::kinds::if_match(vm.revision),
            Json(UpdateRequest {
                labels: vm.labels.clone(),
                spec,
            }),
        ))
        .await
        .map_err(|e| step_error(format_args!("security groups of VM {:?}", vm.name), e))?;
        applied.nics.extend(nics.iter().map(|(nic, _)| FlowNic {
            vm: vm.id,
            nic: *nic,
        }));
        undo.nics.push((vm.id, nics));
    }
    // 5. 지켜보기: 적용한 VM의 막힘만 기록하는 관측(만들지 못해도 적용은 그대로 — 경고)
    let vms: BTreeSet<Uuid> = applied.nics.iter().map(|n| n.vm).collect();
    if job.request.monitor_days > 0 && !vms.is_empty() {
        let until = unix_now() + u64::from(job.request.monitor_days) * 86_400;
        match watch(state, suggestion, vms, until).await {
            Ok(id) => {
                applied.watch = Some(id);
                applied.monitor_until = Some(until);
            }
            Err(e) => applied
                .warnings
                .push(format!("no flow watch for the applied VMs: {e}")),
        }
    }
    applied.at = unix_now();
    Ok(applied)
}

/// 적용한 VM의 지켜보기 관측(막힘만, `until`까지). 관측 상한·범위 상한을 넘으면 오류 글.
async fn watch(
    state: &AppState,
    suggestion: &FlowSuggestion,
    vms: BTreeSet<Uuid>,
    until: u64,
) -> Result<Uuid, String> {
    if vms.len() > MAX_SCOPE_VMS {
        return Err(format!("more than {MAX_SCOPE_VMS} VMs"));
    }
    let spec = FlowWatchSpec {
        scope: FlowWatchScope {
            vms: vms.into_iter().collect(),
            ..FlowWatchScope::default()
        },
        until,
        log: LogPolicy {
            allowed: false,
            denied: true,
        },
        note: Some(format!("suggestion {}", suggestion.name)),
    };
    spec.validate().map_err(|e| e.to_string())?;
    let mut w: orbivisor_types::flow_watch::FlowWatch = Resource::new(String::new(), spec);
    w.name = crate::flow_watches::default_name(w.id);
    // 관측 상한은 모든 관측을 보므로 만들기를 줄 세운다(관측 만들기와 같은 잠금).
    let _lock = state.vm_lock.lock().await;
    let snap = Snapshot::load(&state.cluster).map_err(|e| e.to_string())?;
    let world = snap.world();
    let (_, watches) = state
        .cluster
        .list::<FlowWatchSpec>()
        .map_err(|e| e.to_string())?;
    let now = unix_now();
    crate::flow_watches::check_limits(&watches, None, &w.spec, &world, now)
        .map_err(|e| e.message)?;
    w.status = orbivisor_types::flow_watch::watch_status(&w.spec, &world, &Default::default(), now);
    state.cluster.create(&w).await.map_err(|e| e.to_string())?;
    Ok(w.id)
}

/// 제안을 준비로 되돌리며 까닭을 남긴다(적용이 실패함 — 되돌렸거나 덜 되돌림)
async fn back_to_ready(cluster: &orbivisor_cluster::Cluster, id: Uuid, task: Uuid, error: &str) {
    let _ = set_status(cluster, id, |st| {
        (st.state == SuggestionState::Applying && st.task == Some(task)).then(|| {
            FlowSuggestionStatus {
                state: SuggestionState::Ready,
                since: unix_now(),
                error: Some(error.to_string()),
                ..st.clone()
            }
        })
    })
    .await;
}

/// 적용 Task(`flow-suggestion-apply`)의 몸(모듈 설명). 성공이면 경고(지켜보기를 만들지 못함 등), 실패면 되돌린 뒤 오류 글.
pub(crate) async fn run(state: &Arc<AppState>, task: &Task) -> Result<Option<String>, String> {
    let id = task.spec.target;
    let cluster = &state.cluster;
    let Some(job) = state.flow_applies.take(id, task.id) else {
        let e = "apply_lost: this node no longer holds the apply request (it restarted?); nothing was changed — apply again";
        back_to_ready(cluster, id, task.id, e).await;
        return Err(e.into());
    };
    let fail = |e: String| async move {
        back_to_ready(cluster, id, task.id, &e).await;
        Err::<Option<String>, String>(e)
    };
    let s = match cluster.get::<FlowSuggestionSpec>(id) {
        Ok(Some(s)) => s,
        Ok(None) => return Err("the suggestion was deleted before it was applied".into()),
        Err(e) => return fail(e.to_string()).await,
    };
    if s.status.state != SuggestionState::Applying || s.status.task != Some(task.id) {
        return Err(format!(
            "the suggestion is {:?} and not being applied by this task",
            s.status.state
        ));
    }
    let snap = match Snapshot::load(cluster) {
        Ok(snap) => snap,
        Err(e) => return fail(e.to_string()).await,
    };
    let world = snap.world();
    // 1. 셈한 입력(범위 VM·NIC·그룹)이 그대로인지 — 다르면 아무것도 바꾸지 않는다.
    if s.status.fingerprint.as_deref()
        != Some(&fingerprint(
            &world,
            &scope_of(&s.spec, &world),
            &s.status.result,
        ))
    {
        return fail(
            "suggestion_stale: the VMs, NICs or groups changed since the suggestion was computed; nothing was changed — recompute it"
                .into(),
        )
        .await;
    }
    let selected = match suggestion_change(
        &s.status.result,
        &world,
        &Selection {
            groups: job.request.groups.as_deref(),
            fixes: job.request.fixes.as_deref(),
            mode: job.request.mode,
        },
    ) {
        Ok(sel) => sel,
        Err(e) => return fail(format!("{}: {e}", e.code())).await,
    };
    let mut undo = Undo::default();
    let result = crate::audit::as_principal(
        job.principal.clone(),
        Box::pin(forward(state, &job, &s, &selected, &snap, &mut undo)),
    )
    .await;
    match result {
        Ok(applied) => {
            let warnings = applied.warnings.clone();
            let state_after = match applied.mode {
                SecurityGroupMode::Audit if !applied.groups.is_empty() => SuggestionState::Applied,
                // 기록만 그룹이 없으면(고치기만, 또는 집행으로 적용) 올릴 것이 없다
                _ => SuggestionState::Enforced,
            };
            let written = set_status(cluster, id, |st| {
                (st.state == SuggestionState::Applying && st.task == Some(task.id)).then(|| {
                    FlowSuggestionStatus {
                        state: state_after,
                        since: unix_now(),
                        error: None,
                        applied: Some(applied.clone()),
                        ..st.clone()
                    }
                })
            })
            .await;
            if !matches!(written, Ok(Some(_))) {
                return Err(format!(
                    "applied, but the suggestion status could not be written: {}",
                    written
                        .err()
                        .map_or("it changed meanwhile".into(), |e| e.to_string())
                ));
            }
            Ok((!warnings.is_empty()).then(|| warnings.join("; ")))
        }
        Err(e) => {
            let left = undo.run(state).await;
            let e = if left.is_empty() {
                format!("{e}; everything this apply changed was undone")
            } else {
                format!("{e}; could not undo: {}", left.join(", "))
            };
            fail(e).await
        }
    }
}

/// 적용 Task가 실패로 끝남(시간 넘김·opld 다시 시작 — 몸이 적지 못한 때): 아직 적용 중이면 준비로 돌리고 까닭을 남긴다.
pub(crate) async fn failed(cluster: &orbivisor_cluster::Cluster, task: &Task) {
    back_to_ready(cluster, task.spec.target, task.id, INTERRUPTED).await;
}
