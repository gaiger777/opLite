//! 반복 작업(계획 204 §3): 리더는 30초마다 울리는 경보로 조치 제안을 열고, 승인을 기다리는 것과 실행한 것을 앞으로 넘긴다. 맡은 노드는
//! 도우미의 차례 하나로 조사해 결과를 적는다.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_types::ai::{
    AiEvent, AiEvidence, AiProposalRequest, AiProvider, AiSeqEvent, AiToolGroup,
};
use orbivisor_types::alert::{AlertRuleSpec, AlertView, AlertsResponse, Evaluator, SubjectKind};
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::authz::Privilege;
use orbivisor_types::authz_eval::AuthzTarget;
use orbivisor_types::guest_tools::clip;
use orbivisor_types::node::{AI_REMEDIATION, NodeSpec};
use orbivisor_types::remediation::{
    AlertNow, ProposedAction, Remediation, RemediationAction, RemediationAlert,
    RemediationLanguage, RemediationPolicy, RemediationPolicySpec, RemediationSpec,
    RemediationState, RemediationStatus, expired, to_open, verify,
};
use orbivisor_types::resource::Resource;
use orbivisor_types::task::{TaskSpec, TaskState};
use orbivisor_types::vm::VmSpec;
use serde_json::Value;
use tokio::sync::oneshot;
use tokio::task::{JoinHandle, JoinSet};
use uuid::Uuid;

use super::mark;
use crate::ai::proposal::DraftSlot;
use crate::ai::service::enabled_spec;
use crate::ai::tools::dispatch::Caller;
use crate::ai::turn::CHOOSE;
use crate::audit::system_entry;
use crate::authz::Owners;
use crate::backups::now;
use crate::cluster::missing_feature;
use crate::error::ApiError;
use crate::state::AppState;

/// 조사와 실행이 이만큼(초) 끝나지 않으면 맡은 노드가 멈춘 것으로 본다.
const STUCK_SECS: u64 = 900;

#[derive(Debug, Clone)]
pub struct RemediationRunnerConfig {
    /// 맡은 조사가 있는지 보는 간격
    pub tick: Duration,
    /// 리더가 경보를 보는 것은 이만큼의 틱마다다.
    pub lead_every: u32,
}

impl Default for RemediationRunnerConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(5),
            lead_every: 6,
        }
    }
}

/// 모든 노드에서 띄운다.
pub struct RemediationRunner {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl RemediationRunner {
    pub fn spawn(state: Arc<AppState>, config: RemediationRunnerConfig) -> Self {
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run(state, config, rx)),
        }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

async fn run(
    state: Arc<AppState>,
    config: RemediationRunnerConfig,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut interval = tokio::time::interval(config.tick);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // 이 노드가 하고 있는 조사. 데몬이 내려가면 함께 멈추고, 다시 뜨면 처음부터 조사한다(바뀐 것이 없다).
    let mut mine: BTreeSet<Uuid> = BTreeSet::new();
    let mut work: JoinSet<Uuid> = JoinSet::new();
    let mut n = 0;
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
        }
        while let Some(done) = work.try_join_next() {
            match done {
                Ok(id) => drop(mine.remove(&id)),
                Err(e) => tracing::error!(error = %e, "an investigation failed unexpectedly"),
            }
        }
        if let Ok((_, all)) = state.cluster.list::<RemediationSpec>() {
            let me = state.cluster.id().0;
            for r in all
                .into_iter()
                .filter(|r| r.status.state == RemediationState::Investigating && r.spec.node == me)
            {
                if mine.insert(r.id) {
                    let state = state.clone();
                    work.spawn(async move {
                        let id = r.id;
                        investigate(&state, r).await;
                        id
                    });
                }
            }
        }
        n += 1;
        if n % config.lead_every != 0 {
            continue;
        }
        // 선거 중에는 기록이 오래 걸릴 수 있으므로 종료 요청과 겨룬다.
        tokio::select! {
            _ = &mut shutdown => return,
            done = Box::pin(lead(&state)) => {
                if let Err(e) = done {
                    tracing::warn!(error = %e.message, "cannot handle the remediations");
                }
            }
        }
    }
}

// ---- 리더 ----

async fn leads(state: &AppState) -> bool {
    let cluster = &state.cluster;
    cluster.members().leader == Some(cluster.id()) && cluster.read_barrier().await.is_ok()
}

async fn lead(state: &Arc<AppState>) -> Result<(), ApiError> {
    let cluster = &state.cluster;
    if !leads(state).await
        || crate::restore_hold::active(cluster)
        || !missing_feature(cluster, AI_REMEDIATION)?.is_empty()
    {
        return Ok(());
    }
    let now = now();
    let (_, all) = cluster.list::<RemediationSpec>()?;
    for id in expired(&all, now) {
        match cluster.delete::<RemediationSpec>(id, None).await {
            Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => {}
            Err(e) => return Err(e.into()),
        }
    }
    let (_, mut policies) = cluster.list::<RemediationPolicySpec>()?;
    policies.retain(|p| p.spec.enabled);
    let open: Vec<_> = (all.iter()).filter(|r| r.status.state.is_open()).collect();
    if policies.is_empty() && open.is_empty() {
        return Ok(());
    }
    let alerts = crate::alerts::all_alerts(state).await?;
    for r in open {
        if let Some(status) = follow(state, r, &alerts, now)? {
            write(state, r, &status).await?;
        }
    }
    // 도우미가 꺼져 있으면 새로 조사하지 않는다. 이미 올라온 것은 위에서 앞으로 넘긴다.
    if policies.is_empty() || enabled_spec(state).is_err() {
        return Ok(());
    }
    let Some(node) = investigator(state)? else {
        return Ok(());
    };
    let seen = visible(state, &policies, &alerts.alerts)?;
    // 경보를 모으는 몇 초 사이에 리더가 바뀌었으면 새 리더가 연다.
    if !leads(state).await {
        return Ok(());
    }
    let (_, all) = cluster.list::<RemediationSpec>()?;
    let sees = |p: &RemediationPolicy, a: &AlertView| {
        (seen.get(&p.id)).is_some_and(|keys| keys.contains(&a.subject.key(a.rule)))
    };
    let found = to_open(&policies, &alerts.alerts, &all, sees, node, now);
    for (n, spec) in found.into_iter().enumerate() {
        let r: Remediation = Resource::new(format!("fix-{now}-{n}"), spec);
        cluster.create(&r).await?;
        let detail = format!(
            "policy={} alert={} subject={} related={}",
            r.spec.policy_name,
            r.spec.alert.rule_name,
            r.spec.alert.subject.label(),
            r.spec.related_total
        );
        audit(state, "remediation.open", &r, detail);
    }
    Ok(())
}

fn audit(state: &AppState, action: &str, r: &Remediation, detail: String) {
    let target = AuditTarget {
        kind: "remediations".into(),
        key: r.name.clone(),
    };
    state.audit.record(system_entry(action, target, detail));
}

/// 리더가 상태를 바꿔 쓴다. 그사이 사람이 승인하거나 거절했으면 다음 틱에 다시 본다.
async fn write(
    state: &AppState,
    r: &Remediation,
    status: &RemediationStatus,
) -> Result<(), ApiError> {
    let wrote = state
        .cluster
        .update_status_checked::<RemediationSpec>(r.id, r.revision, status)
        .await;
    match wrote {
        Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => Ok(()),
        Err(e) => Err(e.into()),
        Ok(_) => {
            if status.state != r.status.state {
                let detail = format!("state={:?} {}", status.state, status.detail);
                audit(state, "remediation.state", r, detail);
            }
            Ok(())
        }
    }
}

/// 열린 것 하나를 앞으로 넘긴다.
fn follow(
    state: &AppState,
    r: &Remediation,
    alerts: &AlertsResponse,
    now: u64,
) -> Result<Option<RemediationStatus>, ApiError> {
    let end = |to, why: &str| {
        let mut status = r.status.clone();
        status.enter(to, now, why);
        Ok(Some(status))
    };
    let mut acted = r.status.applied_at.unwrap_or(r.spec.opened);
    match r.status.state {
        RemediationState::Investigating if r.spec.opened + STUCK_SECS < now => {
            return end(
                RemediationState::Failed,
                "the node that investigates did not finish",
            );
        }
        RemediationState::Applying if r.status.applied_at.unwrap_or(0) + STUCK_SECS < now => {
            return end(
                RemediationState::Unresolved,
                "applying started but no result was recorded; check the task list",
            );
        }
        RemediationState::Verifying => {
            let task = r.status.task.map(|id| state.cluster.get::<TaskSpec>(id));
            if let Some(task) = task.transpose()?.flatten() {
                let status = task.status;
                match status.state {
                    TaskState::Failed => {
                        let why = status.error.unwrap_or_default();
                        return end(
                            RemediationState::Unresolved,
                            &format!("the task failed: {why}"),
                        );
                    }
                    // 노드 비우기는 오래 걸린다. 끝난 때부터 확인한다.
                    TaskState::Pending | TaskState::Running => return Ok(None),
                    TaskState::Succeeded => {
                        acted = acted.max(status.finished_at.unwrap_or(0) / 1000);
                    }
                }
            }
        }
        _ => {}
    }
    let alert = alert_now(state, &r.spec.alert, alerts)?;
    Ok(verify(r, alert, acted, now))
}

/// 그 경보가 지금 울리는가. 답하지 않은 노드가 평가하는 경보면 모른다.
fn alert_now(
    state: &AppState,
    a: &RemediationAlert,
    alerts: &AlertsResponse,
) -> Result<AlertNow, ApiError> {
    let key = a.key();
    let found = (alerts.alerts.iter()).find(|v| v.subject.key(v.rule) == key);
    if let Some(v) = found {
        // `Pending`도 조건은 참이다: VM이 옮겨 가면 새 노드가 `for_secs`를 처음부터 센다.
        return Ok(match v.clear_since {
            None => AlertNow::Firing,
            Some(_) => AlertNow::Clear,
        });
    }
    // 규칙을 지우거나 껐으면 풀렸는지 알 수 없다.
    let rule = state.cluster.get::<AlertRuleSpec>(a.rule)?;
    let Some(rule) = rule.filter(|r| r.spec.enabled) else {
        return Ok(AlertNow::Unknown);
    };
    let by_node = rule.spec.condition.evaluator() == Evaluator::Node;
    // VM은 지금 있는 노드가 평가한다.
    let mut home = a.subject.node.as_ref().unwrap_or(&a.subject.name).clone();
    if a.subject.kind == SubjectKind::Vm
        && let Some(vm) = state.cluster.get::<VmSpec>(a.subject.id)?
        && let Some(id) = vm.spec.node
        && let Some(node) = state.cluster.get::<NodeSpec>(id)?
    {
        home = node.name;
    }
    Ok(match by_node && alerts.unreachable.contains(&home) {
        true => AlertNow::Unknown,
        false => AlertNow::Clear,
    })
}

/// 조사를 맡을 노드: 공급자에 연결할 수 있는 켜진 노드. 이 노드가 되면 이 노드다.
fn investigator(state: &AppState) -> Result<Option<Uuid>, ApiError> {
    let egress = enabled_spec(state)?.egress_nodes;
    let (_, mut nodes) = state.cluster.list::<NodeSpec>()?;
    nodes.retain(|n| {
        !n.spec.witness && n.status.online && (egress.is_empty() || egress.contains(&n.name))
    });
    let me = state.cluster.id().0;
    nodes.sort_by(|a, b| (a.id != me, &a.name).cmp(&(b.id != me, &b.name)));
    Ok(nodes.first().map(|n| n.id))
}

/// 정책마다 조사 계정이 볼 수 있는 경보의 키. 계정이 없거나 꺼졌으면 없다.
fn visible(
    state: &AppState,
    policies: &[RemediationPolicy],
    alerts: &[AlertView],
) -> Result<BTreeMap<Uuid, BTreeSet<String>>, ApiError> {
    let owners = Owners::load(&state.cluster)?;
    let mut out = BTreeMap::new();
    for p in policies {
        let Some(who) = state.principal_for(p.spec.account)? else {
            continue;
        };
        let seen = state.authz.filter_by(&who, alerts, |a| {
            let (kind, id) = (a.subject.kind, Some(a.subject.id));
            crate::alerts::subject_owner(state, &owners, kind, id, None)
        })?;
        let keys = seen.into_iter().map(|a| a.subject.key(a.rule)).collect();
        out.insert(p.id, keys);
    }
    Ok(out)
}

// ---- 조사 ----

async fn investigate(state: &Arc<AppState>, r: Remediation) {
    let outcome = ask(state, &r).await;
    // 자리가 없거나(사용자마다 둘) 데몬이 내려가는 중이다. 그대로 두면 다음 틱에 다시 조사한다.
    if let Err(e) = &outcome
        && ["ai_busy", STOPPED].contains(&e.code)
    {
        return;
    }
    let wrote = mark(&state.cluster, &r.id.to_string(), |r| {
        if r.status.state != RemediationState::Investigating {
            return Err(ApiError::conflict(
                "remediation_closed",
                "the investigation is no longer needed",
            ));
        }
        let mut status = r.status.clone();
        match &outcome {
            Ok(found) => {
                status.needs = found.needs.clone();
                status.investigated(
                    &found.summary,
                    found.evidence.clone(),
                    found.proposal.clone(),
                    &found.allowed,
                    now(),
                );
            }
            Err(e) => status.enter(RemediationState::Failed, now(), &e.message),
        }
        Ok(status)
    })
    .await;
    match wrote {
        Ok(r) => {
            let detail = format!("state={:?} {}", r.status.state, r.status.detail);
            audit(state, "remediation.investigated", &r, detail);
        }
        Err(e) => {
            tracing::warn!(remediation = %r.name, error = %e.message, "cannot record an investigation");
        }
    }
}

struct Found {
    summary: String,
    evidence: Vec<AiEvidence>,
    needs: Vec<Privilege>,
    proposal: Option<ProposedAction>,
    allowed: BTreeSet<RemediationAction>,
}

async fn ask(state: &Arc<AppState>, r: &Remediation) -> Result<Found, ApiError> {
    // 켜진 정책이 지금 허용하는 조치
    let allowed = || {
        (state.cluster.get::<RemediationPolicySpec>(r.spec.policy)?)
            .filter(|p| p.spec.enabled && p.spec.account == r.spec.account)
            .map(|p| p.spec.actions)
            .ok_or_else(|| ApiError::conflict("policy_off", "the policy was turned off or deleted"))
    };
    let actions = allowed()?;
    let ai = enabled_spec(state)?;
    let diagnoses = ai.tools.contains(&AiToolGroup::Logs);
    let local = ai.provider == AiProvider::OpenaiCompatible;
    let question = question(&r.spec, &actions, diagnoses, local);
    let slot = DraftSlot::new(r.name.clone(), choices(&r.spec.alert, &actions));
    let caller = Caller::policy(r.spec.account, r.spec.policy);
    let events = state
        .ai
        .investigate(state, caller, question, slot.clone())
        .await?;
    let (summary, evidence) = answer(&events)?;
    let proposal = slot.take().and_then(|d| {
        Some(ProposedAction {
            action: RemediationAction::of(d.kind, d.action.as_deref())?,
            target: match d.target.is_empty() {
                true => documents(&d.request),
                false => d.target,
            },
            kind: d.kind,
            request: d.request,
            at: now(),
        })
    });
    Ok(Found {
        summary,
        evidence,
        needs: needs(state, r.spec.account, &events)?,
        proposal,
        // 조사하는 동안 정책을 끄거나 줄였으면 그것을 따른다.
        allowed: allowed()?,
    })
}

/// 설정을 적용하는 제안의 대상: 첫 문서의 종류와 이름, 나머지의 수
fn documents(request: &AiProposalRequest) -> String {
    let docs = (request.body.as_ref()).and_then(|b| b["documents"].as_array());
    let docs = docs.map_or(&[][..], Vec::as_slice);
    let Some(first) = docs.first() else {
        return String::new();
    };
    let text = |v: &Value| clip(v.as_str().unwrap_or_default(), 128);
    let name = format!(
        "{} {}",
        text(&first["kind"]),
        text(&first["metadata"]["name"])
    );
    match docs.len() {
        1 => name,
        n => format!("{name} +{}", n - 1),
    }
}

/// 조사 계정이 로그나 감사 기록을 읽었으면 그것을 보게 한 권한. 요약은 그 권한이 있는 사람에게만 보인다.
fn needs(
    state: &AppState,
    account: Uuid,
    events: &[AiSeqEvent],
) -> Result<Vec<Privilege>, ApiError> {
    let read = events.iter().any(|e| {
        matches!(&e.event, AiEvent::ToolCall { tool, .. }
            if ["diagnose", "read_logs", "audit_search"].contains(&tool.as_str()))
    });
    let mut out = vec![
        Privilege::ClusterAdmin,
        Privilege::AuditRead,
        Privilege::VmConsole,
    ];
    let who = state.principal_for(account)?;
    out.retain(|p| {
        read && (who.as_ref()).is_none_or(|w| state.authz.allows(w, *p, AuthzTarget::Root))
    });
    Ok(out)
}

/// 조사가 도중에 멈췄다(데몬이 내려감).
const STOPPED: &str = "investigation_stopped";

/// 화면 기록에서 마지막 답과 그 글이 가리키는 근거를 꺼낸다. 도구를 부르기 전에 쓴 글과 버린 글은 답이 아니다.
fn answer(events: &[AiSeqEvent]) -> Result<(String, Vec<AiEvidence>), ApiError> {
    let mut text = String::new();
    let mut evidence = Vec::new();
    let (mut failed, mut stop) = (None, "");
    // 답을 마친 뒤 조치를 따로 물었으면 그 앞의 글이 답이다.
    let mut whole = None;
    for e in events {
        match &e.event {
            AiEvent::Text { text: more } => text.push_str(more),
            AiEvent::ToolCall { .. } => text.clear(),
            AiEvent::Notice { code, .. } if code == "stream_reset" => text.clear(),
            AiEvent::Notice { code, .. } if code == CHOOSE => {
                whole = Some(std::mem::take(&mut text))
            }
            AiEvent::Evidence { evidence: e } => evidence.push(e.clone()),
            AiEvent::Error { message, .. } => failed = Some(message.clone()),
            AiEvent::TurnEnd { stop_reason } => stop = stop_reason,
            _ => {}
        }
    }
    if let Some(whole) = whole.filter(|_| stop != "cancelled") {
        (text, failed, stop) = (whole, None, "end_turn");
    }
    let why = match (failed, stop) {
        (_, "cancelled") => return Err(ApiError::conflict(STOPPED, "the investigation stopped")),
        (Some(why), _) => why,
        (None, "refusal") => "the model declined to investigate this".into(),
        (None, "end_turn") if text.trim().is_empty() => "the model gave no answer".into(),
        (None, "end_turn") => {
            evidence.retain(|e| text.contains(&format!("[{}]", e.id)));
            return Ok((text, evidence));
        }
        (None, _) => "the model stopped before finishing its answer".into(),
    };
    Err(ApiError::conflict("investigation_failed", why))
}

/// 허용한 조치마다 로컬 모델에 보일 `propose_change`의 입력과 쓰임
fn choices(
    alert: &RemediationAlert,
    allowed: &BTreeSet<RemediationAction>,
) -> BTreeMap<RemediationAction, String> {
    let s = &alert.subject;
    let name = |kind, other| {
        if s.kind == kind {
            s.name.as_str()
        } else {
            other
        }
    };
    let vm = name(SubjectKind::Vm, "<VM name>");
    let node = name(SubjectKind::Node, "<node name>");
    let line = |a: RemediationAction| {
        let when = match a {
            RemediationAction::VmStart => "turn on a VM that is off",
            RemediationAction::VmReboot => "only for a VM that is running",
            RemediationAction::VmMigrate => "move the VM to another node",
            RemediationAction::VmShutdown => "shut down a running VM",
            RemediationAction::VmStop => "cut the power of a running VM",
            RemediationAction::HistoryRestore => "undo the settings change that caused the alert",
            RemediationAction::Apply => "change settings",
            RemediationAction::NodeDrain => "move every VM off the node",
        };
        let input = match a {
            RemediationAction::HistoryRestore => {
                r#""history_restore","object_kind":"<kind>","name":"<name>","revision":<number>"#
                    .into()
            }
            RemediationAction::Apply => r#""apply","manifest":"<JSON text>""#.into(),
            RemediationAction::NodeDrain => format!(r#""node_drain","node":"{node}""#),
            _ => {
                let action = a.vm_action().unwrap_or_default();
                format!(r#""vm_action","vm":"{vm}","action":"{action}""#)
            }
        };
        format!(r#"{{"kind":{input}}} ({when})"#)
    };
    allowed.iter().map(|a| (*a, line(*a))).collect()
}

/// 조사할 질문. 이름은 다른 질문처럼 가려지고, 자유롭게 쓴 글(경보의 상세 글)은 넣지 않는다 — 도구로 읽는다.
fn question(
    spec: &RemediationSpec,
    allowed: &BTreeSet<RemediationAction>,
    diagnoses: bool,
    local: bool,
) -> String {
    let a = &spec.alert;
    let line = |a: &RemediationAlert| {
        // 부품 이름은 하드웨어가 알려 준 글이라 글자를 추린다.
        let label: String = (a.subject.label().chars())
            .filter(|c| c.is_ascii_alphanumeric() || "-_./:".contains(*c))
            .take(128)
            .collect();
        format!(
            "{} ({}, {}) on {} {label}",
            a.rule_name,
            a.condition,
            a.severity,
            a.subject.kind.as_str()
        )
    };
    // `propose_change`의 인자 그대로 적는다.
    let action = |a: &RemediationAction| match a.vm_action() {
        Some(action) => format!("kind=vm_action action={action}"),
        None => format!("kind={}", a.as_str().replace('-', "_")),
    };
    let actions: Vec<_> = allowed.iter().map(action).collect();
    let actions = actions.join("; ");
    let related = match spec.related.is_empty() {
        true => String::new(),
        false => format!(
            "Alerts firing at the same time ({}):\n{}\n",
            spec.related_total,
            (spec.related.iter())
                .map(|a| format!("- {}\n", line(a)))
                .collect::<String>()
        ),
    };
    let ask = match spec.language {
        RemediationLanguage::Ko => {
            "한국어로 답하세요. 원인, 근거, 조치하지 않으면 생기는 일을 짧게 쓰세요."
        }
        RemediationLanguage::En => {
            "Answer in English. Briefly give the cause, the evidence, and what happens if nobody acts."
        }
    };
    // 로컬 모델에는 조치를 답한 뒤에 따로 묻는다(`Turn::choose`).
    let act = match (spec.language, local) {
        (RemediationLanguage::Ko, false) => {
            "고칠 조치가 분명하면 propose_change로 하나만 제안하고, 분명하지 않으면 제안하지 말고 사람이 확인할 것을 쓰세요."
        }
        (RemediationLanguage::Ko, true) => {
            "조치는 답한 다음에 따로 묻습니다. 지금은 조치를 고르거나 도구 이름을 쓰지 마세요."
        }
        (RemediationLanguage::En, false) => {
            "If one action clearly fixes it, propose exactly that with propose_change. If not, propose nothing and say \
             what a person should check."
        }
        (RemediationLanguage::En, true) => {
            "You are asked for the action after your answer. Do not choose one or name tools now."
        }
    };
    // `diagnose`는 로그 묶음의 도구다.
    let start = match diagnoses {
        true => format!(
            "Call diagnose on the alert first (kind=alert, id={}).",
            a.key()
        ),
        false => "Look at the alert and its target with the tools first.".into(),
    };
    format!(
        "This investigation was started by an alert, not by a person. Nobody can answer questions during it.\n\
         Alert: {}\nAlert key: {}\n{related}\
         Actions this policy allows: {actions}\n\
         {start} {ask} {act}",
        line(a),
        a.key(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seq(events: Vec<AiEvent>) -> Vec<AiSeqEvent> {
        (events.into_iter().zip(1..))
            .map(|(event, seq)| AiSeqEvent { seq, event })
            .collect()
    }

    fn text(s: &str) -> AiEvent {
        AiEvent::Text { text: s.into() }
    }

    fn end(stop: &str) -> AiEvent {
        AiEvent::TurnEnd {
            stop_reason: stop.into(),
        }
    }

    #[test]
    fn an_applied_manifest_is_named_by_its_first_document() {
        let named = |docs: serde_json::Value| {
            documents(&AiProposalRequest {
                method: "POST".into(),
                path: "/apply".into(),
                query: None,
                body: Some(serde_json::json!({ "documents": docs })),
            })
        };
        let doc = |kind: &str, name: &str| serde_json::json!({ "kind": kind, "metadata": { "name": name } });
        assert_eq!(named(serde_json::json!([doc("Vm", "web")])), "Vm web");
        let two = serde_json::json!([doc("Vm", "web"), doc("Network", "lan")]);
        assert_eq!(named(two), "Vm web +1");
    }

    fn evidence(id: &str) -> AiEvent {
        let evidence = serde_json::json!({ "id": id, "tool": "diagnose", "label": "x", "api": "GET /diagnose", "href": "/x" });
        AiEvent::Evidence {
            evidence: serde_json::from_value(evidence).unwrap(),
        }
    }

    #[test]
    fn the_answer_is_the_text_after_the_last_tool() {
        let call = AiEvent::ToolCall {
            id: "1".into(),
            tool: "diagnose".into(),
            summary: String::new(),
        };
        let (answer, cited) = answer(&seq(vec![
            text("I'll check"),
            call,
            evidence("e1"),
            evidence("e2"),
            text("The VM "),
            text("crashed [e2]."),
            end("end_turn"),
        ]))
        .unwrap();
        assert_eq!(answer, "The VM crashed [e2].");
        assert_eq!(cited.len(), 1);
        assert_eq!(cited[0].id, "e2");
    }

    /// 조치를 따로 물은 뒤에 끊겨도 분석은 남는다. 데몬이 내려간 것이면 다시 조사한다.
    #[test]
    fn the_answer_is_the_text_before_the_action_was_asked() {
        let ask = AiEvent::Notice {
            code: CHOOSE.into(),
            message: String::new(),
        };
        let asked = |stop| {
            let events = vec![text("The VM crashed."), ask.clone(), text("{}"), end(stop)];
            answer(&seq(events))
        };
        for stop in ["end_turn", "error"] {
            assert_eq!(asked(stop).unwrap().0, "The VM crashed.");
        }
        assert_eq!(asked("cancelled").unwrap_err().code, STOPPED);
    }

    #[test]
    fn an_investigation_without_a_whole_answer_failed() {
        let why = |events| answer(&seq(events)).unwrap_err().message;
        for stop in ["max_tokens", "incomplete", "error"] {
            let cut = why(vec![text("The VM"), end(stop)]);
            assert!(cut.contains("before finishing"), "{stop}: {cut}");
        }
        // 데몬이 내려가면 실패로 적지 않고 다시 조사한다.
        let stopped = answer(&seq(vec![text("The VM"), end("cancelled")]));
        assert_eq!(stopped.unwrap_err().code, STOPPED);
        assert!(why(vec![end("end_turn")]).contains("no answer"));
        assert!(why(vec![text("x"), end("refusal")]).contains("declined"));
        let error = AiEvent::Error {
            code: "ai_provider_unavailable".into(),
            message: "cannot connect".into(),
        };
        assert_eq!(why(vec![text("x"), error, end("error")]), "cannot connect");
    }
}
