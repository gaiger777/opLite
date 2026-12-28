//! 지금 평가(계획 82 §5.1 `POST /alert-rules/-preview`): 저장하지 않은 규칙을 지금 값으로 평가해 대상마다 참·거짓·모름과
//! 맞은 조건, 트리 모양의 잎 결과를 돌려준다. 지속 시간은 따지지 않는다("지금 참인가"만).
//!
//! - 노드 자리 규칙: 받은 API가 온라인 노드마다 `ReadAlerts`의 범위 `preview`(= `AlertPreview{spec}`)로 묻는다(3초). 노드는
//!   최신 표본·자기 레코드로 평가한다([`here`]). 답하지 않은 노드는 `unreachable`, 모르는 옛 노드는 `unsupported`다.
//! - 리더 자리 규칙: 받은 API가 Raft 사본으로 그 자리에서 평가한다. SDN 관찰은 리더 메모리에만 있어 받은 노드가 리더가
//!   아니면 SDN 잎은 모름이다(`notes`).
//! - 대상은 200개까지(`truncated`), 사용자마다 5초에 하나(429 `preview_rate_limited`).

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use orbivisor_cluster::types::NodeId;
use orbivisor_types::alert::tree::Truth;
use orbivisor_types::alert::{
    AlertCondition, AlertPreviewRequest, AlertPreviewResponse, AlertRuleSpec, AlertsQuery,
    Evaluator, MAX_PREVIEW_SUBJECTS, NodePreview, PreviewNote, PreviewSubject, SubjectKind,
};
use orbivisor_types::clock::{Clock, SystemClock};
use orbivisor_types::metrics::{MetricsQuery, MetricsScope};
use orbivisor_types::network::NetworkSpec;
use orbivisor_types::node::{Node, NodeSpec, RULE_BUILDER};
use orbivisor_types::resource::ResourceSpec;
use orbivisor_types::storage::StoragePoolSpec;
use orbivisor_types::vm::{VmPhase, VmSpec};
use uuid::Uuid;

use super::engine::{cert_days, on_proxies, read_sdn_world};
use super::trees::{self, LeaderWorld, NodeWorld, Timers};
use crate::auth::{Action, Principal};
use crate::error::{ApiError, Json};
use crate::state::AppState;

/// 노드 하나에 묻는 시한
const PREVIEW_TIMEOUT: Duration = Duration::from_secs(3);
/// 사용자마다 요청 간격
const PREVIEW_EVERY: Duration = Duration::from_secs(5);

/// 지속 시간을 따지지 않았다는 덧말
fn duration_note(spec: &AlertRuleSpec, stripped: bool) -> Option<PreviewNote> {
    (spec.for_secs > 0 || stripped).then(|| {
        PreviewNote::new(
            "durations_not_checked",
            "durations (for ...) are not checked: this shows whether the conditions hold right now",
        )
    })
}

/// 같은 spec으로 저장된 규칙의 id(있으면 그 활성 경보로 "참인 채 N분"을 덧붙인다)
fn saved_rule(state: &AppState, spec: &AlertRuleSpec) -> Option<Uuid> {
    let (_, rules) = state.cluster.list::<AlertRuleSpec>().ok()?;
    rules.into_iter().find(|r| r.spec == *spec).map(|r| r.id)
}

fn subject_of(
    subject: orbivisor_types::alert::AlertSubject,
    v: orbivisor_types::alert::tree::Verdict,
    active_ms: Option<i64>,
) -> PreviewSubject {
    PreviewSubject {
        subject,
        truth: v.truth,
        matched: v.matched,
        tree: v.result,
        active_ms,
    }
}

/// 이 노드가 보는 대상(노드 자리 규칙)을 지금 값으로 평가한다. `ReadAlerts`의 `preview`와 받은 API 자신이 부른다.
pub(crate) fn here(state: &AppState, spec: &AlertRuleSpec) -> NodePreview {
    let now = SystemClock.now_ms();
    let (condition, stripped) = trees::without_durations(&spec.condition);
    let spec_now = AlertRuleSpec {
        condition,
        for_secs: 0,
        ..spec.clone()
    };
    let mut notes: Vec<PreviewNote> = duration_note(spec, stripped).into_iter().collect();
    let Some(world) = node_world(state, &spec_now.condition, now) else {
        notes.push(PreviewNote::new(
            "node_state_unreadable",
            "this node could not read its state",
        ));
        return NodePreview {
            notes,
            ..NodePreview::default()
        };
    };
    let rule = saved_rule(state, spec);
    let active = rule.map(|_| {
        state
            .alerts
            .as_ref()
            .map(|b| b.active())
            .unwrap_or_default()
    });
    let mut subjects: Vec<PreviewSubject> = world
        .verdicts(Uuid::nil(), &spec_now, &mut Timers::new(), now)
        .into_iter()
        .map(|(s, v)| {
            let held = rule.and_then(|id| {
                let key = s.key(id);
                active
                    .iter()
                    .flatten()
                    .find(|a| a.key() == key)
                    .map(|a| now - a.since)
            });
            subject_of(s, v, held)
        })
        .collect();
    // 다른 노드로 보내는 답의 상한 — 참을 먼저 남긴다(리뷰 2). 권한으로 거르고 마지막으로 자르는 것은 받은 API다.
    sort_subjects(&mut subjects);
    let truncated = subjects.len() > MAX_PREVIEW_SUBJECTS;
    subjects.truncate(MAX_PREVIEW_SUBJECTS);
    NodePreview {
        subjects,
        truncated,
        notes,
    }
}

/// 지금 평가의 노드 입력: 최근 점은 커서 없이 마지막 것을 읽는다(경보 엔진의 커서를 움직이지 않는다).
fn node_world(state: &AppState, c: &AlertCondition, now: i64) -> Option<NodeWorld> {
    let cluster = &state.cluster;
    let me = cluster
        .get::<NodeSpec>(state.node)
        .ok()?
        .filter(|n| !n.spec.witness)?;
    let has = |f: fn(&AlertCondition) -> bool| trees::has_leaf(c, f);
    let mut w = NodeWorld {
        nodes: cluster.list::<NodeSpec>().ok()?.1,
        ..NodeWorld::default()
    };
    let metrics = state.metrics.as_ref();
    if has(|c| matches!(c, AlertCondition::NodeMetric { .. })) {
        w.sample = metrics.and_then(|m| {
            m.read(&MetricsQuery {
                scope: MetricsScope::Nodes,
                since: None,
            })
            .node?
            .samples
            .pop()
        });
    }
    if c.subject_kind() == SubjectKind::Vm {
        w.vms = cluster
            .list::<VmSpec>()
            .ok()?
            .1
            .into_iter()
            .filter(|v| v.status.node.or(v.spec.node) == Some(me.id))
            .collect();
        if has(|c| matches!(c, AlertCondition::VmMetric { .. })) {
            for vm in w.vms.iter().filter(|v| v.status.phase == VmPhase::Running) {
                let last = metrics.and_then(|m| {
                    m.read(&MetricsQuery {
                        scope: MetricsScope::Vm { id: vm.id },
                        since: None,
                    })
                    .vms
                    .into_iter()
                    .flat_map(|v| v.samples)
                    .max_by_key(|s| s.t)
                });
                if let Some(s) = last {
                    w.vm_samples.insert(vm.id, s);
                }
            }
        }
    }
    if c.subject_kind() == SubjectKind::Pool {
        w.pools = cluster.list::<StoragePoolSpec>().ok()?.1;
    }
    if has(|c| matches!(c, AlertCondition::CertificateExpiring { .. })) {
        w.cert_days = cert_days(state);
    }
    if has(|c| {
        matches!(
            c,
            AlertCondition::TaskFailed { .. } | AlertCondition::HaRecovery
        )
    }) {
        w.tasks = NodeWorld::recent_tasks(cluster, me.id, now)?;
    }
    if has(|c| matches!(c, AlertCondition::NodeLinkDown { .. })) {
        w.networks = cluster.list::<NetworkSpec>().ok()?.1;
    }
    w.me = Some(me);
    Some(w)
}

/// 리더 자리 규칙을 받은 노드의 Raft 사본으로 평가한다.
async fn leader_preview(state: &AppState, spec: &AlertRuleSpec) -> Result<NodePreview, ApiError> {
    let now = SystemClock.now_ms();
    let cluster = &state.cluster;
    let (condition, stripped) = trees::without_durations(&spec.condition);
    let spec_now = AlertRuleSpec {
        condition,
        for_secs: 0,
        ..spec.clone()
    };
    let mut notes: Vec<PreviewNote> = duration_note(spec, stripped).into_iter().collect();
    let nodes = cluster.list::<NodeSpec>()?.1;
    let has_sdn = trees::has_leaf(&spec.condition, AlertCondition::is_sdn);
    let mut sdn = if has_sdn {
        read_sdn_world(cluster)
    } else {
        None
    };
    if let Some(world) = &mut sdn
        && trees::has_leaf(&spec.condition, on_proxies)
    {
        let seen = crate::load_balancers::metrics::proxies(state, &world.load_balancers).await;
        world.lb_proxies = seen.ok();
    }
    // SDN 관찰은 리더 OvnSync의 메모리에만 있다.
    let observed = (cluster.members().leader == Some(NodeId(state.node)))
        .then(|| {
            let term = cluster.leader_term()?;
            state
                .ovn
                .as_ref()?
                .observations
                .get()
                .filter(|o| o.term == term)
        })
        .flatten();
    if has_sdn && observed.is_none() {
        notes.push(PreviewNote::new(
            "sdn_on_leader",
            "SDN observations live on the leader: conditions that need them show as unknown here",
        ));
    }
    // 오프라인 노드의 전원 읽기는 리더 경보 엔진의 메모리에만 있다(계획 82).
    if trees::has_leaf(&spec.condition, |c| {
        matches!(c, AlertCondition::NodePowerOff)
    }) {
        notes.push(PreviewNote::new(
            "power_on_leader",
            "power readings of offline nodes live in the leader's alert engine: node_power_off shows as unknown here for offline nodes",
        ));
    }
    let world = LeaderWorld {
        cluster,
        nodes: &nodes,
        power: None,
        sdn: sdn
            .as_ref()
            .map(|w| w.inputs(&nodes, observed.as_ref(), None, now)),
        powered_on: Default::default(),
    };
    let verdicts = trees::leader_verdicts(&world, Uuid::nil(), &spec_now, &mut Timers::new(), now)
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "state_unavailable",
                "cannot read the cluster state; try again",
            )
        })?;
    // 저장된 같은 규칙의 활성 경보(리더 경보는 Raft)
    let rule = cluster
        .list::<AlertRuleSpec>()?
        .1
        .into_iter()
        .find(|r| r.spec == *spec);
    let subjects: Vec<PreviewSubject> = verdicts
        .into_iter()
        .map(|(s, v)| {
            let held = rule.as_ref().and_then(|r| {
                let key = s.key(r.id);
                r.status
                    .active
                    .iter()
                    .find(|a| a.key() == key)
                    .map(|a| now - a.since)
            });
            subject_of(s, v, held)
        })
        .collect();
    // 자르지 않는다 — 권한으로 거르고 참 먼저 늘어놓은 뒤 자른다(리뷰 2, [`preview_alert_rule`])
    Ok(NodePreview {
        subjects,
        truncated: false,
        notes,
    })
}

/// 노드 자리 규칙: 온라인 노드마다 묻는다. 이 노드는 바로 평가한다.
async fn ask_node(state: &AppState, node: &Node, spec: &AlertRuleSpec) -> Asked {
    if node.id == state.node {
        return Asked::Got(here(state, spec));
    }
    if !node.status.features.iter().any(|f| f == RULE_BUILDER) {
        return Asked::Unsupported;
    }
    if !node.status.online {
        return Asked::Unreachable;
    }
    let (Some(peers), Some(addr)) = (
        &state.peers,
        state
            .cluster
            .members()
            .addr(NodeId(node.id))
            .map(str::to_string),
    ) else {
        return Asked::Unreachable;
    };
    let query = AlertsQuery {
        history: None,
        preview: Some(spec.clone()),
    };
    let read = tokio::time::timeout(
        PREVIEW_TIMEOUT,
        peers.read_alerts(NodeId(node.id), &addr, query, PREVIEW_TIMEOUT),
    )
    .await;
    match read {
        Ok(Ok(Some(reply))) => match reply.preview {
            Some(p) => Asked::Got(p),
            None => Asked::Unsupported,
        },
        Ok(Ok(None)) => Asked::Unsupported,
        Ok(Err(e)) => {
            tracing::debug!(node = %node.name, error = %e.message(), "cannot preview an alert rule on a node");
            Asked::Unreachable
        }
        Err(_) => Asked::Unreachable,
    }
}

enum Asked {
    Got(NodePreview),
    Unreachable,
    Unsupported,
}

/// 참 먼저, 모름, 거짓 순, 같으면 대상 이름·노드 순
fn sort_subjects(subjects: &mut [PreviewSubject]) {
    subjects.sort_by(|a, b| {
        order(a.truth)
            .cmp(&order(b.truth))
            .then(a.subject.name.cmp(&b.subject.name))
            .then(a.subject.node.cmp(&b.subject.node))
    });
}

/// 참 먼저, 모름, 거짓 순(같으면 대상 이름 순)
fn order(t: Truth) -> u8 {
    match t {
        Truth::True => 0,
        Truth::Unknown => 1,
        Truth::False => 2,
    }
}

/// 규칙(저장하지 않음)을 지금 값으로 평가한다. 대상마다 참·거짓·모름(`truth`), 맞은 조건(`matched`), 트리 모양의 잎 결과
/// (`tree` — 잎마다 값·문턱)를 돌려준다. 지속 시간(`for`)은 따지지 않고 `notes`에 적으며, 같은 spec으로 저장된 규칙의
/// 경보가 이어지고 있으면 `active_ms`를 단다. 노드 자리 규칙은 온라인 노드마다 3초 안에 묻는다(답하지 않으면
/// `unreachable`, 옛 노드는 `unsupported`). 대상은 200개까지(`truncated`). 모두 읽을 수 있고(`alerts.read` 루트) 사용자마다
/// 5초에 하나다(429 `preview_rate_limited`).
#[utoipa::path(post, path = "/alert-rules/-preview", tag = "alerts",
    request_body = AlertPreviewRequest,
    responses((status = 200, body = AlertPreviewResponse), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn preview_alert_rule(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<AlertPreviewRequest>,
) -> Result<Json<AlertPreviewResponse>, ApiError> {
    state.authorize(&principal, Action::Read, AlertRuleSpec::KIND)?;
    let spec = req.spec;
    spec.validate()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    if let Some(book) = &state.alerts
        && let Err(wait) = book.preview_gate(principal.user, PREVIEW_EVERY)
    {
        let secs = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
        let mut e = ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "preview_rate_limited",
            format!(
                "one preview every {} seconds; try again in {secs} seconds",
                PREVIEW_EVERY.as_secs()
            ),
        );
        e.retry_after = Some(secs.max(1));
        return Err(e);
    }
    let evaluator = spec.condition.evaluator();
    let mut subjects = Vec::new();
    let mut notes = Vec::new();
    let mut truncated = false;
    let mut unreachable = Vec::new();
    let mut unsupported = Vec::new();
    match evaluator {
        Evaluator::Leader => {
            let p = leader_preview(&state, &spec).await?;
            subjects = p.subjects;
            notes = p.notes;
            truncated = p.truncated;
        }
        Evaluator::Node => {
            let mut nodes = state.cluster.list::<NodeSpec>()?.1;
            nodes.retain(|n| !n.spec.witness);
            nodes.sort_by(|a, b| a.name.cmp(&b.name));
            let asks = nodes
                .iter()
                .map(|n| {
                    let state = &state;
                    let spec = &spec;
                    async move { (n.name.clone(), ask_node(state, n, spec).await) }
                })
                .collect();
            for (name, asked) in crate::fan_out::gather(asks).await {
                match asked {
                    Asked::Got(p) => {
                        subjects.extend(p.subjects);
                        truncated |= p.truncated;
                        for n in p.notes {
                            if !notes.contains(&n) {
                                notes.push(n);
                            }
                        }
                    }
                    Asked::Unreachable => unreachable.push(name),
                    Asked::Unsupported => unsupported.push(name),
                }
            }
        }
    }
    // 대상을 볼 수 있는 것만(경보 목록과 같은 `alert.read`)
    let owners = crate::authz::Owners::load(&state.cluster)?;
    let mut subjects = state.authz.filter_by(&principal, subjects, |p| {
        super::subject_owner(&state, &owners, p.subject.kind, Some(p.subject.id), None)
    })?;
    sort_subjects(&mut subjects);
    if subjects.len() > MAX_PREVIEW_SUBJECTS {
        subjects.truncate(MAX_PREVIEW_SUBJECTS);
        truncated = true;
    }
    Ok(Json(AlertPreviewResponse {
        evaluator: evaluator.as_str().into(),
        subjects,
        truncated,
        notes,
        unreachable,
        unsupported,
    }))
}
