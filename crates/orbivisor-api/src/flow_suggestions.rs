//! 흐름 → 보안 그룹 제안(계획 89 §8, 기능 `flow-suggestions`): `/flow-suggestions` 만들기(Task `flow-suggest`)·목록·읽기·
//! 고치기(`PATCH` — 다시 셈)·버리기와 리더 정리([`upkeep`] — stale 판정, 닫힌 제안 30일 뒤 지움, 결과 없이 끝난 셈 실패로).
//!
//! **흐름 출처**: 셈은 [`SuggestSource`]에서 범위 VM의 기간 흐름([`SuggestRows`] — 열쇠마다 모은 줄과 본 날 수)을 받는다.
//! [`RecordedFlows`]가 노드의 `flows.redb`·피어 RPC `ReadFlows`(계획 89-5 [`crate::flows::gather_flows`])로 읽고 opld가
//! `AppState::flow_source`에 넣는다. 없는 노드에서는 셈 Task가 실패한다(`flow_source_missing`).
//!
//! 권한(§12): 제안은 범위의 VM마다 `network.flows`를 따른다(관측과 같다 — [`crate::flow_watches::visible`]). 근거의 상대 VM을
//! 볼 수 없는 사람에게는 상대 이름·id를 지우고 주소만(`vm_hidden`).
//!
//! 돌려 보기(계획 89-7, §9.1): `POST /flow-suggestions/{key}/simulate`(고른 묶음·고치기를 기록된 흐름에)와 손 고침용
//! `POST /security-groups/-simulate`가 [`simulate_change`]를 함께 쓴다. 적용·집행·선언형 내보내기는 [`crate::flow_apply`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::authz::Privilege;
use orbivisor_types::flow::{FlowFilter, FlowGroupBy, FlowQuery, FlowRecord, PeerKind, PeerRef};
use orbivisor_types::flow_simulate::{
    PolicyChange, Selection, SimulateInput, Simulation, affected_nics, apply_change, simulate,
    suggestion_change,
};
use orbivisor_types::flow_suggest::{
    GroupBy, SuggestInput, SuggestOutput, SuggestQuery, SuggestRow, SuggestRows, SuggestionEdits,
    SuggestionWarning, Window, fingerprint, observed_spans, suggest, warn,
};
use orbivisor_types::flow_suggestion::{
    CLOSED_KEEP_SECS, DEFAULT_WINDOW_SECS, FlowSuggestion, FlowSuggestionSpec,
    FlowSuggestionStatus, MAX_ACTIVE_SUGGESTIONS, MAX_STORED_SUGGESTIONS, MAX_WINDOW_SECS,
    SuggestionState,
};
use orbivisor_types::flow_watch::{FlowWatchScope, FlowWatchSpec, NicRef, World, watch_nics};
use orbivisor_types::node::FLOW_SUGGESTIONS;
use orbivisor_types::resource::Resource;
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState, TaskStatus};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Principal, unix_now};
use crate::authz::{AuthzObject, EffectiveIndex};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::flow_watches::{Snapshot, require_fenced_scope, require_scope, visible};
use crate::resources::{List, check_name, if_match, lookup};
use crate::state::AppState;

/// 흐름 출처(입력 약속 — `orbivisor_types::flow_suggest` 모듈 설명): 이 VM들의 `[from, to)` 흐름을 열쇠마다 모아 본 날 수와
/// 함께 돌려준다. 답하지 못한 노드는 `incomplete_nodes`, 잘린 기록은 `truncated`·`truncated_before`(제안에 경고). 하나도
/// 읽지 못하면 오류.
#[async_trait]
pub trait SuggestSource: Send + Sync {
    async fn read(&self, state: &AppState, query: SuggestQuery) -> Result<SuggestRows, String>;
}

/// 기록된 흐름(계획 89-5): 모든 노드의 `flows.redb`와 분 칸을 `group_by: flow`로 묻고(줄 수 제한 없음 — 노드 답 상한
/// 16 MiB만), 줄마다 노드가 센 날 비트를 합쳐 본 날 수로 돌린다.
pub struct RecordedFlows;

#[async_trait]
impl SuggestSource for RecordedFlows {
    async fn read(&self, state: &AppState, query: SuggestQuery) -> Result<SuggestRows, String> {
        let to_ms = i64::try_from(query.to).map_err(|e| e.to_string())? * 1000;
        let g = crate::flows::gather_flows(
            state,
            FlowQuery {
                vms: query.vms,
                from_ms: i64::try_from(query.from).map_err(|e| e.to_string())? * 1000,
                // `[from, to)` — 끝 초는 넣지 않는다
                to_ms: to_ms - 1,
                live: false,
                group_by: FlowGroupBy::Flow,
                filter: FlowFilter::default(),
                days: true,
            },
        )
        .await;
        if g.answered == 0 {
            return Err(format!(
                "flows_unavailable: no node answered the flow query ({} did not)",
                g.incomplete_nodes.join(", ")
            ));
        }
        Ok(SuggestRows {
            rows: g
                .rows
                .iter()
                .filter_map(|r| {
                    Some(SuggestRow {
                        record: r.record()?,
                        days: r.seen_days(),
                    })
                })
                .collect(),
            incomplete_nodes: g.incomplete_nodes,
            truncated: g.truncated,
            truncated_before: g
                .truncated_before_ms
                .and_then(|ms| u64::try_from(ms / 1000).ok()),
        })
    }
}

/// 리더가 제안을 정리하는 간격
pub(crate) const UPKEEP_EVERY: Duration = Duration::from_secs(60);
/// 셈 Task가 결과 없이 끝났다고 보기 전의 여유
const ORPHAN_GRACE_SECS: u64 = 60;
/// 셈 Task가 같은 제안을 다시 읽어 셈하는 횟수(그 사이 `PATCH`로 바뀌면)
const COMPUTE_ATTEMPTS: usize = 5;

fn bad(e: impl std::fmt::Display) -> ApiError {
    ApiError::bad_request(e.to_string())
}

fn missing(key: &str) -> ApiError {
    ApiError::not_found(format!("flow-suggestion {key:?} not found"))
}

pub(crate) fn busy() -> ApiError {
    ApiError::conflict(
        "suggestion_busy",
        "the suggestion is being computed or applied; try again when it is ready",
    )
}

/// 제안 이름이 주어지지 않으면 `suggestion-<id 끝 8자>`
fn default_name(id: Uuid) -> String {
    let hex = id.simple().to_string();
    format!("suggestion-{}", &hex[hex.len() - 8..])
}

/// 범위가 지금 덮는 NIC와 그 VM
pub(crate) fn scope_of(spec: &FlowSuggestionSpec, world: &World<'_>) -> BTreeSet<NicRef> {
    watch_nics(&spec.as_watch(), world)
}

/// 기본 기간: 지금까지 7일, 범위 NIC의 관측이 그보다 늦게 시작했으면 처음 관측 시작부터. 범위에 관측된 NIC가 없으면
/// 409 `flows_not_observed`.
fn window_for(
    requested: Option<Window>,
    scope: &BTreeSet<NicRef>,
    watches: &[orbivisor_types::flow_watch::FlowWatch],
    world: &World<'_>,
    now: u64,
) -> Result<Window, ApiError> {
    let probe = requested.unwrap_or(Window {
        from: now.saturating_sub(DEFAULT_WINDOW_SECS),
        to: now,
    });
    let spans = observed_spans(watches, world, probe);
    let first = spans
        .iter()
        // 방금 켠 관측(기간이 비는 것)은 아직 본 것이 없다.
        .filter(|(nic, s)| scope.contains(nic) && s.from < s.to.min(now))
        .map(|(_, s)| s.from)
        .min()
        .ok_or_else(|| {
            ApiError::conflict(
                "flows_not_observed",
                "no NIC in the scope was observed (with allowed connections) in this window; create a flow watch first",
            )
        })?;
    Ok(requested.unwrap_or(Window {
        from: first,
        to: now,
    }))
}

/// 상한: 활성 16개, 닫힌 것까지 64개(만들기). 아니면 409 `flow_suggestion_limit`.
fn check_limits(suggestions: &[FlowSuggestion]) -> Result<(), ApiError> {
    if suggestions.len() >= MAX_STORED_SUGGESTIONS {
        return Err(ApiError::conflict(
            "flow_suggestion_limit",
            format!(
                "there are already {} flow suggestions (closed ones are kept for 30 days); delete dismissed ones first",
                suggestions.len()
            ),
        ));
    }
    let active = suggestions
        .iter()
        .filter(|s| s.status.state.is_active())
        .count();
    if active >= MAX_ACTIVE_SUGGESTIONS {
        return Err(ApiError::conflict(
            "flow_suggestion_limit",
            format!(
                "there are already {MAX_ACTIVE_SUGGESTIONS} open flow suggestions; dismiss one first"
            ),
        ));
    }
    Ok(())
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateFlowSuggestionRequest {
    /// 제안 이름(없으면 `suggestion-<8자>`)
    #[serde(default)]
    #[schema(nullable = false)]
    pub name: Option<String>,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    pub scope: FlowWatchScope,
    /// 기간(유닉스 초). 없으면 지금까지 7일(범위의 관측이 늦게 시작했으면 그때부터).
    #[serde(default)]
    #[schema(nullable = false)]
    pub window: Option<Window>,
    /// `auto`(기본)·`label:<키>`·`folder`·`behavior`·`none`
    #[serde(default)]
    #[schema(value_type = String, nullable = false, default = "auto")]
    pub group_by: GroupBy,
    /// 나가기 규칙도(+ 끝 `out drop`)
    #[serde(default)]
    pub egress: bool,
    /// 막힌(막힐 뻔한) 흐름도 규칙으로(확신도 낮음)
    #[serde(default)]
    pub include_denied: bool,
}

/// 흐름 제안을 만들고 셈 Task(`flow-suggest`, 대상은 제안)를 돌려준다(202). 범위의 VM마다 `network.flows`가 있어야 하고,
/// 범위에 기간 동안 관측된 NIC가 없으면 409 `flows_not_observed`, 열린 제안이 16개(닫힌 것까지 64개)면 409
/// `flow_suggestion_limit`. 모든 노드가 `flow-suggestions`를 알아야 한다(409 `cluster_upgrading`).
#[utoipa::path(post, path = "/flow-suggestions", tag = "flows",
    request_body = CreateFlowSuggestionRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_flow_suggestion(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<CreateFlowSuggestionRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, FLOW_SUGGESTIONS)?;
    let now = unix_now();
    let mut spec = FlowSuggestionSpec {
        scope: req.scope,
        window: req.window.unwrap_or(Window {
            from: now.saturating_sub(DEFAULT_WINDOW_SECS),
            to: now,
        }),
        group_by: req.group_by,
        egress: req.egress,
        include_denied: req.include_denied,
        edits: SuggestionEdits::default(),
    };
    spec.validate().map_err(bad)?;
    if spec.window.to > now + 60 {
        return Err(ApiError::bad_request("window.to is in the future"));
    }
    let mut suggestion: FlowSuggestion = Resource::new(String::new(), spec.clone());
    suggestion.name = match req.name {
        Some(name) => {
            check_name(&name)?;
            name
        }
        None => default_name(suggestion.id),
    };
    let fence = crate::fence::of(&state, &principal)?;
    let mut labels = req.labels;
    crate::fence::label_new(fence.as_ref(), &mut labels)?;
    suggestion.labels = labels;
    // 상한은 모든 제안을 보므로 만들기를 줄 세운다.
    let _lock = state.vm_lock.lock().await;
    let snap = Snapshot::load(&state.cluster)?;
    let world = snap.world();
    require_scope(&state, &principal, &spec.as_watch(), &world)?;
    require_fenced_scope(fence.as_ref(), &spec.as_watch(), &world)?;
    let (_, watches) = state.cluster.list::<FlowWatchSpec>()?;
    spec.window = window_for(req.window, &scope_of(&spec, &world), &watches, &world, now)?;
    suggestion.spec = spec;
    let (_, existing) = state.cluster.list::<FlowSuggestionSpec>()?;
    check_limits(&existing)?;
    suggestion.status = FlowSuggestionStatus {
        state: SuggestionState::Computing,
        since: now,
        ..Default::default()
    };
    let revision = state.cluster.create(&suggestion).await?;
    let task = match crate::tasks::create_task(
        &state.cluster,
        TaskOp::FlowSuggest,
        suggestion.id,
        state.node,
    )
    .await
    {
        Ok(task) => task,
        Err(e) => {
            let _ = state
                .cluster
                .delete::<FlowSuggestionSpec>(suggestion.id, None)
                .await;
            return Err(e);
        }
    };
    // 어느 Task가 셈하는지 적는다(결과 없이 끝난 셈을 정리가 찾는다). 실패해도 Task는 돈다.
    suggestion.status.task = Some(task.id);
    let _ = state
        .cluster
        .update_status_checked::<FlowSuggestionSpec>(suggestion.id, revision, &suggestion.status)
        .await;
    audit.detail(format!(
        "flow suggestion {:?}: window {}..{}, group by {}",
        suggestion.name,
        suggestion.spec.window.from,
        suggestion.spec.window.to,
        suggestion.spec.group_by
    ));
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 읽는 사람에게 보일 꼴: 셈한 뒤 입력이 바뀌었으면 `stale`(정리가 쓰기 전에도), 볼 수 없는 상대 VM은 주소만.
pub(crate) fn present(
    mut s: FlowSuggestion,
    index: &EffectiveIndex,
    snap: &Snapshot,
) -> FlowSuggestion {
    let world = snap.world();
    if matches!(
        s.status.state,
        SuggestionState::Ready | SuggestionState::Stale
    ) {
        let same = s.status.fingerprint.as_deref()
            == Some(&fingerprint(
                &world,
                &scope_of(&s.spec, &world),
                &s.status.result,
            ));
        s.status.state = if same {
            SuggestionState::Ready
        } else {
            SuggestionState::Stale
        };
    }
    if !index.is_all() {
        for r in &mut s.status.result.rules {
            for e in &mut r.evidence {
                hide_peer(&mut e.peer_ref, index, &world);
            }
        }
        for f in &mut s.status.result.fixes {
            for e in &mut f.evidence {
                hide_peer(&mut e.peer_ref, index, &world);
            }
        }
    }
    s
}

/// 상대가 보는 사람이 볼 수 없는(`system.read` 없는) VM이면 `vm_hidden`(id·NIC 지움, 주소는 남김)
pub(crate) fn hide_peer(peer: &mut Option<PeerRef>, index: &EffectiveIndex, world: &World<'_>) {
    if let Some(p) = peer
        && p.kind == PeerKind::Vm
        && !p.id.is_some_and(|id| {
            world.vms.iter().any(|vm| {
                vm.id == id
                    && index
                        .get(&vm.authz_target())
                        .contains(Privilege::SystemRead)
            })
        })
    {
        *p = PeerRef {
            kind: PeerKind::VmHidden,
            id: None,
            nic: None,
        };
    }
}

/// 구독(`/watch`)의 사건 하나: 목록처럼 범위의 VM마다 `network.flows`가 있는 제안만(거짓이면 보내지 않음), 보낼 것은
/// 목록·조회처럼 상태(ready ↔ stale)를 셈하고 볼 수 없는 상대 VM을 가린다.
pub(crate) fn present_json(
    cluster: &Cluster,
    index: &EffectiveIndex,
    resource: &mut orbivisor_cluster::types::RawResource,
) -> bool {
    let Ok(s) = serde_json::to_value(&*resource).and_then(serde_json::from_value::<FlowSuggestion>)
    else {
        return false;
    };
    let Ok(snap) = Snapshot::load(cluster) else {
        return false;
    };
    if !index.is_all() && !visible(index, &s.spec.as_watch(), &snap.world()) {
        return false;
    }
    let s = present(s, index, &snap);
    match serde_json::to_value(&s.status) {
        Ok(status) => {
            resource.status = status;
            true
        }
        Err(_) => false,
    }
}

/// 볼 수 있는 흐름 제안(범위의 VM마다 `network.flows`가 있는 것)
#[utoipa::path(get, path = "/flow-suggestions", tag = "flows",
    responses((status = 200, body = List<Resource<FlowSuggestionSpec, FlowSuggestionStatus>>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_flow_suggestions(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<List<FlowSuggestion>>, ApiError> {
    let (revision, suggestions) = state.cluster.list::<FlowSuggestionSpec>()?;
    let index = state.authz.index((&principal).into())?;
    if !index.is_all() && !index.anywhere(Privilege::NetworkFlows) {
        return Ok(Json(List {
            revision,
            items: vec![],
        }));
    }
    let snap = Snapshot::load(&state.cluster)?;
    let items = suggestions
        .into_iter()
        .filter(|s| index.is_all() || visible(&index, &s.spec.as_watch(), &snap.world()))
        .map(|s| present(s, &index, &snap))
        .collect();
    Ok(Json(List { revision, items }))
}

/// 제안 하나를 찾아 볼 수 있는지 본다(못 보면 없는 것과 같은 404).
pub(crate) fn find(
    state: &AppState,
    principal: &Principal,
    key: &str,
) -> Result<(FlowSuggestion, Arc<EffectiveIndex>, Snapshot), ApiError> {
    let s = lookup::<FlowSuggestionSpec>(&state.cluster, key)?;
    let index = state.authz.index(principal.into())?;
    let snap = Snapshot::load(&state.cluster)?;
    if !index.is_all() && !visible(&index, &s.spec.as_watch(), &snap.world()) {
        return Err(missing(key));
    }
    Ok((s, index, snap))
}

#[utoipa::path(get, path = "/flow-suggestions/{key}", tag = "flows",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<FlowSuggestionSpec, FlowSuggestionStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_flow_suggestion(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<FlowSuggestion>, ApiError> {
    let (s, index, snap) = find(&state, &principal, &key)?;
    Ok(Json(present(s, &index, &snap)))
}

/// 제안 고치기
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FlowSuggestionPatch {
    /// 고친 것 전체(묶음 이름 바꾸기·VM 옮기기·뺄 규칙 열쇠) — 주면 바꾸고 다시 셈한다
    #[serde(default)]
    #[schema(nullable = false)]
    pub edits: Option<SuggestionEdits>,
    /// 고친 것 없이 같은 요청으로 다시 셈(`stale`·`failed`에서)
    #[serde(default)]
    pub recompute: bool,
}

/// 고친 것을 바꾸거나 그대로 다시 셈한다(202, 새 셈 Task). 셈 중이면 409 `suggestion_busy`, 적용했거나 버린 제안은 409
/// `suggestion_closed`. 같은 입력은 같은 답이다(묶음 이름·규칙 열쇠가 같으면 고친 것을 이어받음).
#[utoipa::path(patch, path = "/flow-suggestions/{key}", tag = "flows",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    request_body = FlowSuggestionPatch,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn patch_flow_suggestion(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(req): Json<FlowSuggestionPatch>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    require_feature(&state.cluster, FLOW_SUGGESTIONS)?;
    let expected = if_match(&headers)?;
    let fence = crate::fence::of(&state, &principal)?;
    let (s, _, _) = find(&state, &principal, &key)?;
    crate::fence::require_inside(
        fence.as_ref(),
        &format!("flow suggestion {:?}", s.name),
        &s.labels,
    )?;
    if let Some(expected) = expected
        && expected != s.revision
    {
        return Err(ClusterError::Rejected(Rejection::RevisionMismatch {
            expected,
            actual: s.revision,
        })
        .into());
    }
    match s.status.state {
        SuggestionState::Computing | SuggestionState::Applying => {
            return Err(busy());
        }
        SuggestionState::Applied | SuggestionState::Enforced | SuggestionState::Dismissed => {
            return Err(ApiError::conflict(
                "suggestion_closed",
                "the suggestion was applied or dismissed; create a new one",
            ));
        }
        SuggestionState::Ready | SuggestionState::Stale | SuggestionState::Failed => {}
    }
    let mut spec = s.spec.clone();
    if let Some(edits) = req.edits {
        spec.edits = edits;
    } else if !req.recompute {
        return Err(ApiError::bad_request("give edits or recompute: true"));
    }
    let revision = state
        .cluster
        .update_spec(s.id, Some(s.revision), s.labels.clone(), &spec)
        .await?;
    let task =
        crate::tasks::create_task(&state.cluster, TaskOp::FlowSuggest, s.id, state.node).await?;
    let status = FlowSuggestionStatus {
        state: SuggestionState::Computing,
        since: unix_now(),
        task: Some(task.id),
        error: None,
        ..s.status.clone()
    };
    let _ = state
        .cluster
        .update_status_checked::<FlowSuggestionSpec>(s.id, revision, &status)
        .await;
    audit.detail(format!(
        "flow suggestion {:?}: {} moves, {} renames, {} dropped",
        s.name,
        spec.edits.moves.len(),
        spec.edits.renames.len(),
        spec.edits.drop.len()
    ));
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 제안을 버린다: 처음에는 `dismissed`(30일 뒤 리더가 지움 — 누가 무엇을 버렸는지 남김), 이미 버렸거나 실패한 제안은 지운다.
#[utoipa::path(delete, path = "/flow-suggestions/{key}", tag = "flows",
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 204, description = "Dismissed or deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_flow_suggestion(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    require_feature(&state.cluster, FLOW_SUGGESTIONS)?;
    let expected = if_match(&headers)?;
    let (s, _, _) = find(&state, &principal, &key)?;
    let fence = crate::fence::of(&state, &principal)?;
    crate::fence::require_inside(
        fence.as_ref(),
        &format!("flow suggestion {:?}", s.name),
        &s.labels,
    )?;
    if s.status.state == SuggestionState::Applying {
        return Err(busy());
    }
    if matches!(
        s.status.state,
        SuggestionState::Dismissed | SuggestionState::Failed
    ) {
        state
            .cluster
            .delete::<FlowSuggestionSpec>(s.id, expected)
            .await?;
        audit.detail(format!("flow suggestion {:?} deleted", s.name));
    } else {
        let status = FlowSuggestionStatus {
            state: SuggestionState::Dismissed,
            since: unix_now(),
            ..s.status.clone()
        };
        state
            .cluster
            .update_status_checked::<FlowSuggestionSpec>(
                s.id,
                expected.unwrap_or(s.revision),
                &status,
            )
            .await?;
        audit.detail(format!("flow suggestion {:?} dismissed", s.name));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// 셈 Task(`flow-suggest`)의 몸: 제안을 읽어 범위·관측·흐름을 모으고 엔진을 돌려 status에 쓴다. 그 사이 제안이 바뀌었으면
/// 다시 읽어 셈한다. 셈하지 못하면(엔진 오류·흐름 출처 없음) 제안을 `failed`로 쓰고 오류를 돌려준다.
pub(crate) async fn compute(state: &AppState, id: Uuid) -> Result<Option<String>, String> {
    let cluster = &state.cluster;
    for _ in 0..COMPUTE_ATTEMPTS {
        let Some(s) = cluster
            .get::<FlowSuggestionSpec>(id)
            .map_err(|e| e.to_string())?
        else {
            return Ok(Some(
                "the suggestion was deleted before it was computed".into(),
            ));
        };
        if !s.status.state.is_active() && s.status.state != SuggestionState::Failed {
            return Ok(Some(format!(
                "the suggestion is {:?}; nothing to compute",
                s.status.state
            )));
        }
        let snap = Snapshot::load(cluster).map_err(|e| e.to_string())?;
        let world = snap.world();
        let result = evaluate(state, &s.spec, &world).await;
        let mut status = FlowSuggestionStatus {
            since: unix_now(),
            task: s.status.task,
            ..Default::default()
        };
        match &result {
            Ok(out) => {
                status.state = SuggestionState::Ready;
                status.fingerprint = Some(fingerprint(&world, &scope_of(&s.spec, &world), out));
                status.result = out.clone();
            }
            Err(e) => {
                status.state = SuggestionState::Failed;
                status.error = Some(e.clone());
            }
        }
        match cluster
            .update_status_checked::<FlowSuggestionSpec>(id, s.revision, &status)
            .await
        {
            Ok(_) => return result.map(|_| None),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(ClusterError::Rejected(Rejection::NotFound { .. })) => {
                return Ok(Some(
                    "the suggestion was deleted while it was computed".into(),
                ));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("the suggestion kept changing while it was computed; edit it again".into())
}

/// 범위·관측·흐름을 모아 엔진을 돌린다.
async fn evaluate(
    state: &AppState,
    spec: &FlowSuggestionSpec,
    world: &World<'_>,
) -> Result<SuggestOutput, String> {
    let source = state.flow_source.as_ref().ok_or(
        "flow_source_missing: this node cannot read recorded flows (no flow source is set up on it)",
    )?;
    let scope = scope_of(spec, world);
    let (_, watches) = state
        .cluster
        .list::<FlowWatchSpec>()
        .map_err(|e| e.to_string())?;
    let observed = observed_spans(&watches, world, spec.window);
    let vms: BTreeSet<Uuid> = scope.iter().map(|n| n.vm).collect();
    let rows = source
        .read(
            state,
            SuggestQuery {
                vms: vms.into_iter().collect(),
                from: spec.window.from,
                to: spec.window.to,
            },
        )
        .await?;
    let mut out = suggest(&SuggestInput {
        world: *world,
        scope: &scope,
        observed: &observed,
        flows: &rows.rows,
        window: spec.window,
        group_by: &spec.group_by,
        egress: spec.egress,
        include_denied: spec.include_denied,
        edits: &spec.edits,
    })
    .map_err(|e| e.to_string())?;
    if !rows.incomplete_nodes.is_empty() {
        out.warnings.push(SuggestionWarning {
            code: warn::INCOMPLETE_NODES.into(),
            message: format!(
                "{} node(s) did not answer: their flows are missing from this suggestion ({})",
                rows.incomplete_nodes.len(),
                rows.incomplete_nodes.join(", ")
            ),
            group: None,
        });
    }
    if rows.truncated {
        out.warnings.push(SuggestionWarning {
            code: warn::FLOWS_TRUNCATED.into(),
            message: "a node's flow answer hit its size limit: the least used flows are missing from this suggestion; narrow the scope".into(),
            group: None,
        });
    }
    if let Some(before) = rows.truncated_before {
        out.warnings.push(SuggestionWarning {
            code: warn::FLOWS_TRUNCATED.into(),
            message: format!(
                "a node's flow store reached its size limit: flows before {before} (unix seconds) are missing from this suggestion"
            ),
            group: None,
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------------------------------- 돌려 보기

/// 돌려 보기 답(계획 89 §9.1): 기간과 결과, 답하지 못한 노드·잘린 기록
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct FlowSimulation {
    pub window: Window,
    #[serde(flatten)]
    pub result: Simulation,
    /// 기간의 일부만 관측된 NIC 수
    #[serde(default)]
    #[schema(default)]
    pub partly_observed_nics: u32,
    /// 답하지 못한 노드(그 노드에 기록된 흐름은 빠짐)
    pub incomplete_nodes: Vec<String>,
    /// 노드 답·보관 상한으로 기록 일부가 빠짐
    pub truncated: bool,
}

/// 기간 검사(돌려 보기): `from < to`, 90일 안, 미래 아님
pub(crate) fn check_window(w: Window, now: u64) -> Result<(), ApiError> {
    if w.from >= w.to {
        return Err(ApiError::bad_request(
            "window.from must be before window.to",
        ));
    }
    if w.secs() > MAX_WINDOW_SECS {
        return Err(ApiError::bad_request("the window is longer than 90 days"));
    }
    if w.to > now + 60 {
        return Err(ApiError::bad_request("window.to is in the future"));
    }
    Ok(())
}

/// 바뀜을 기록된 흐름에 돌려 본다(두 돌려 보기 끝점): 바뀜이 닿는 NIC 가운데 보는 사람이 `network.flows`를 가진 VM의, 기간에
/// 관측된 NIC의 흐름만 읽는다(나머지 NIC는 모름). 막힐 흐름의 상대 VM은 볼 수 없으면 주소만.
pub(crate) async fn simulate_change(
    state: &AppState,
    principal: &Principal,
    snap: &Snapshot,
    change: &PolicyChange,
    window: Window,
) -> Result<FlowSimulation, ApiError> {
    let before = snap.world();
    let changed = apply_change(&before, change).map_err(bad)?;
    let after = changed.world(&before);
    let mut affected = affected_nics(&before, &after);
    let index = state.authz.index(principal.into())?;
    let readable = |vm: Uuid| {
        index.is_all()
            || before.vms.iter().any(|v| {
                v.id == vm
                    && index
                        .get(&v.authz_target())
                        .contains(Privilege::NetworkFlows)
            })
    };
    // 볼 수 없는 VM의 NIC는 셈에도 목록(`unobserved`)에도 넣지 않는다(리뷰 1 — VM id가 새지 않게).
    affected.retain(|nic| readable(nic.vm));
    let (_, watches) = state.cluster.list::<FlowWatchSpec>()?;
    let mut observed = observed_spans(&watches, &before, window);
    observed.retain(|nic, _| affected.contains(nic));
    let vms: BTreeSet<Uuid> = observed.keys().map(|n| n.vm).collect();
    let rows = if vms.is_empty() {
        SuggestRows::default()
    } else {
        let source = state.flow_source.as_ref().ok_or_else(|| {
            ApiError::conflict(
                "flow_source_missing",
                "this node cannot read recorded flows (no flow source is set up on it)",
            )
        })?;
        source
            .read(
                state,
                SuggestQuery {
                    vms: vms.into_iter().collect(),
                    from: window.from,
                    to: window.to,
                },
            )
            .await
            .map_err(|e| ApiError::conflict("flows_unavailable", e))?
    };
    let partly = observed
        .values()
        .filter(|s| !crate::rehearsals::covers(s, window))
        .count();
    let records: Vec<FlowRecord> = rows.rows.into_iter().map(|r| r.record).collect();
    let mut result = simulate(&SimulateInput {
        before,
        after,
        affected: &affected,
        observed: &observed,
        rows: &records,
    });
    if !index.is_all() {
        for g in &mut result.groups {
            for f in &mut g.would_block {
                hide_peer(&mut f.record.peer_ref, &index, &before);
            }
        }
    }
    Ok(FlowSimulation {
        window,
        result,
        partly_observed_nics: partly as u32,
        incomplete_nodes: rows.incomplete_nodes,
        truncated: rows.truncated || rows.truncated_before.is_some(),
    })
}

/// 제안 돌려 보기·적용·내보내기가 고르는 것
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SuggestionSimulateRequest {
    /// 기간(유닉스 초). 없으면 제안의 기간 — 다른 기간도 된다("지난주로 만든 제안을 이번 주 흐름에").
    #[serde(default)]
    #[schema(nullable = false)]
    pub window: Option<Window>,
    /// 묶음 이름(`groups[].name`) — 없으면 모두
    #[serde(default)]
    #[schema(nullable = false)]
    pub groups: Option<Vec<String>>,
    /// 고치기 열쇠(`fixes[].key`) — 없으면 모두
    #[serde(default)]
    #[schema(nullable = false)]
    pub fixes: Option<Vec<String>>,
}

/// 고르기 오류를 API 오류로
pub(crate) fn select_error(e: orbivisor_types::flow_simulate::SelectError) -> ApiError {
    match e.code() {
        "bad_request" => ApiError::bad_request(e.to_string()),
        "suggestion_stale" => ApiError::conflict("suggestion_stale", e.to_string()),
        code => ApiError::bad_request(e.to_string()).with_code(code),
    }
}

/// 제안이 준비되어 쓸 수 있나: 셈·적용 중 409 `suggestion_busy`, 적용·버림 409 `suggestion_closed`, 실패 409
/// `suggestion_not_ready`, `stale`은 `allow_stale`이 아니면 409 `suggestion_stale`.
pub(crate) fn require_ready(s: &FlowSuggestion, allow_stale: bool) -> Result<(), ApiError> {
    match s.status.state {
        SuggestionState::Ready => Ok(()),
        SuggestionState::Stale if allow_stale => Ok(()),
        SuggestionState::Stale => Err(ApiError::conflict(
            "suggestion_stale",
            "the VMs, NICs or groups changed since the suggestion was computed; recompute it (PATCH recompute: true)",
        )),
        SuggestionState::Computing | SuggestionState::Applying => Err(busy()),
        SuggestionState::Failed => Err(ApiError::conflict(
            "suggestion_not_ready",
            "the suggestion failed to compute; recompute it",
        )),
        SuggestionState::Applied | SuggestionState::Enforced | SuggestionState::Dismissed => {
            Err(ApiError::conflict(
                "suggestion_closed",
                "the suggestion was applied or dismissed; create a new one",
            ))
        }
    }
}

/// 제안(고른 묶음·고치기 — 새 그룹은 집행으로 셈한다: "집행하면 막힐 것")을 기록된 흐름에 돌려 본다(§9.1). 볼 수 있는
/// 제안(범위 VM마다 `network.flows`)이고 준비(`ready`·`stale`)여야 한다. 셈한 뒤 고칠 그룹의 규칙이 바뀌었으면 409
/// `suggestion_stale`, 고른 묶음이 고르지 않은 새 그룹을 원격 그룹으로 가리키면 400 `remote_group_unselected`.
#[utoipa::path(post, path = "/flow-suggestions/{key}/simulate", tag = "flows",
    params(("key" = String, Path, description = "id or name")),
    request_body = SuggestionSimulateRequest,
    responses((status = 200, body = FlowSimulation), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn simulate_flow_suggestion(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    body: Option<Json<SuggestionSimulateRequest>>,
) -> Result<Json<FlowSimulation>, ApiError> {
    require_feature(&state.cluster, FLOW_SUGGESTIONS)?;
    let req = body.map(|Json(r)| r).unwrap_or_default();
    let (s, index, snap) = find(&state, &principal, &key)?;
    let s = present(s, &index, &snap);
    require_ready(&s, true)?;
    let window = req.window.unwrap_or(s.spec.window);
    check_window(window, unix_now())?;
    let world = snap.world();
    let selected = suggestion_change(
        &s.status.result,
        &world,
        &Selection {
            groups: req.groups.as_deref(),
            fixes: req.fixes.as_deref(),
            ..Selection::default()
        },
    )
    .map_err(select_error)?;
    let change = selected.change(&world);
    Ok(Json(
        simulate_change(&state, &principal, &snap, &change, window).await?,
    ))
}

/// 셈 Task가 실패로 끝남(시간 넘김·opld 다시 시작): 아직 셈 중인 제안을 `failed`로.
pub(crate) async fn failed(cluster: &Cluster, id: Uuid, error: &str) {
    let Ok(Some(s)) = cluster.get::<FlowSuggestionSpec>(id) else {
        return;
    };
    if s.status.state != SuggestionState::Computing {
        return;
    }
    let status = FlowSuggestionStatus {
        state: SuggestionState::Failed,
        error: Some(error.to_string()),
        since: unix_now(),
        ..s.status.clone()
    };
    let _ = cluster
        .update_status_checked::<FlowSuggestionSpec>(id, s.revision, &status)
        .await;
}

/// 리더 정리가 할 일
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Upkeep {
    /// 상태를 바꾼다(읽은 revision에서만)
    State {
        id: Uuid,
        revision: u64,
        state: SuggestionState,
        error: Option<String>,
    },
    /// 닫힌 지 30일이 지났다
    Delete { id: Uuid, revision: u64 },
}

/// 제안마다 할 일(순수): 닫힌 지 30일 → 지움, 준비 ↔ stale(지문), 셈 Task가 끝났는데(또는 없는데) 아직 셈 중 → 실패.
/// `task`는 셈 Task의 상태(없으면 None).
pub(crate) fn plan_upkeep(
    suggestions: &[FlowSuggestion],
    world: &World<'_>,
    task: &dyn Fn(Uuid) -> Option<TaskState>,
    now: u64,
) -> Vec<Upkeep> {
    suggestions
        .iter()
        .filter_map(|s| {
            let state = s.status.state;
            let to = |state, error: Option<&str>| {
                Some(Upkeep::State {
                    id: s.id,
                    revision: s.revision,
                    state,
                    error: error.map(str::to_string),
                })
            };
            match state {
                _ if !state.is_active() => (now >= s.status.since.saturating_add(CLOSED_KEEP_SECS))
                    .then_some(Upkeep::Delete {
                        id: s.id,
                        revision: s.revision,
                    }),
                SuggestionState::Computing => {
                    let ended = s.status.task.and_then(task).is_none_or(|t| {
                        matches!(t, TaskState::Succeeded | TaskState::Failed)
                    });
                    (ended && now >= s.status.since.saturating_add(ORPHAN_GRACE_SECS)).then(|| {
                        to(
                            SuggestionState::Failed,
                            Some("the computing task ended without a result; recompute the suggestion"),
                        )
                    })?
                }
                // 적용 Task가 결과 없이 끝남(노드가 다시 시작함): 무엇이 남았는지 모르므로 준비로 돌리고 까닭을 남긴다(지문이
                // 바뀌었으면 읽을 때 stale).
                SuggestionState::Applying => {
                    let ended = s.status.task.and_then(task).is_none_or(|t| {
                        matches!(t, TaskState::Succeeded | TaskState::Failed)
                    });
                    (ended && now >= s.status.since.saturating_add(ORPHAN_GRACE_SECS)).then(|| {
                        to(SuggestionState::Ready, Some(crate::flow_apply::INTERRUPTED))
                    })?
                }
                _ => {
                    let same = s.status.fingerprint.as_deref()
                        == Some(&fingerprint(world, &scope_of(&s.spec, world), &s.status.result));
                    match (state, same) {
                        (SuggestionState::Ready, false) => to(SuggestionState::Stale, None),
                        (SuggestionState::Stale, true) => to(SuggestionState::Ready, None),
                        _ => None,
                    }
                }
            }
        })
        .collect()
}

/// 리더 정리(janitor tick, [`UPKEEP_EVERY`]마다). 제안이 없으면 아무것도 읽지 않는다.
pub(crate) async fn upkeep(cluster: &Cluster, last: &mut Option<Instant>) {
    if last.is_some_and(|at| at.elapsed() < UPKEEP_EVERY) {
        return;
    }
    *last = Some(Instant::now());
    let Ok((_, suggestions)) = cluster.list::<FlowSuggestionSpec>() else {
        return;
    };
    if suggestions.is_empty() {
        return;
    }
    let Ok(snap) = Snapshot::load(cluster) else {
        return;
    };
    let task = |id: Uuid| -> Option<TaskState> {
        cluster
            .get::<TaskSpec>(id)
            .ok()
            .flatten()
            .map(|t| t.status.state)
    };
    for action in plan_upkeep(&suggestions, &snap.world(), &task, unix_now()) {
        let result = match &action {
            Upkeep::State {
                id,
                revision,
                state,
                error,
            } => {
                let Some(s) = suggestions.iter().find(|s| s.id == *id) else {
                    continue;
                };
                let status = FlowSuggestionStatus {
                    state: *state,
                    error: error.clone().or_else(|| s.status.error.clone()),
                    since: unix_now(),
                    ..s.status.clone()
                };
                cluster
                    .update_status_checked::<FlowSuggestionSpec>(*id, *revision, &status)
                    .await
                    .map(|_| ())
            }
            Upkeep::Delete { id, revision } => cluster
                .delete::<FlowSuggestionSpec>(*id, Some(*revision))
                .await
                .map(|_| ()),
        };
        if let Err(e) = result {
            tracing::info!(?action, error = %e, "janitor: flow suggestion upkeep not applied");
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn suggestion(state: SuggestionState, since: u64) -> FlowSuggestion {
        let spec: FlowSuggestionSpec = serde_json::from_value(json!({
            "scope": { "labels": { "a": "b" } }, "window": { "from": 1, "to": 2 }
        }))
        .unwrap();
        let mut s: FlowSuggestion = Resource::new("s", spec);
        s.revision = 3;
        s.status.state = state;
        s.status.since = since;
        s
    }

    /// 정리 표: 닫힌 지 30일 지움, 준비 ↔ stale, 끝난 셈 Task → 실패
    #[test]
    fn upkeep_plan() {
        let world = World {
            vms: &[],
            folders: &[],
            networks: &[],
            groups: &[],
        };
        let now = 10_000_000;
        let none = |_: Uuid| None;
        let empty = BTreeSet::new();
        let fp = fingerprint(&world, &empty, &SuggestOutput::default());
        let mut ready = suggestion(SuggestionState::Ready, now);
        ready.status.fingerprint = Some(fp.clone());
        assert!(plan_upkeep(std::slice::from_ref(&ready), &world, &none, now).is_empty());
        ready.status.fingerprint = Some("old".into());
        assert_eq!(
            plan_upkeep(std::slice::from_ref(&ready), &world, &none, now),
            vec![Upkeep::State {
                id: ready.id,
                revision: 3,
                state: SuggestionState::Stale,
                error: None
            }]
        );
        let mut stale = suggestion(SuggestionState::Stale, now);
        stale.status.fingerprint = Some(fp);
        assert!(matches!(
            plan_upkeep(std::slice::from_ref(&stale), &world, &none, now)[..],
            [Upkeep::State {
                state: SuggestionState::Ready,
                ..
            }]
        ));
        let closed = suggestion(SuggestionState::Dismissed, now - CLOSED_KEEP_SECS);
        assert_eq!(
            plan_upkeep(std::slice::from_ref(&closed), &world, &none, now),
            vec![Upkeep::Delete {
                id: closed.id,
                revision: 3
            }]
        );
        let young = suggestion(SuggestionState::Failed, now - CLOSED_KEEP_SECS + 1);
        assert!(plan_upkeep(std::slice::from_ref(&young), &world, &none, now).is_empty());
        // 셈 중: Task가 돌면 둠, 끝났거나 없으면(여유 뒤) 실패
        let mut computing = suggestion(SuggestionState::Computing, now - ORPHAN_GRACE_SECS);
        computing.status.task = Some(Uuid::now_v7());
        let running = |_: Uuid| Some(TaskState::Running);
        assert!(plan_upkeep(std::slice::from_ref(&computing), &world, &running, now).is_empty());
        let done = |_: Uuid| Some(TaskState::Succeeded);
        assert!(matches!(
            plan_upkeep(std::slice::from_ref(&computing), &world, &done, now)[..],
            [Upkeep::State {
                state: SuggestionState::Failed,
                ..
            }]
        ));
        assert!(
            plan_upkeep(std::slice::from_ref(&computing), &world, &none, now - 1).is_empty(),
            "grace"
        );
        assert!(default_name(computing.id).starts_with("suggestion-"));
    }
}
