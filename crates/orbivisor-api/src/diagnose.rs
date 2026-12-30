//! 원인 찾기(계획 138-3): `GET /diagnose?kind=vm|node|task|alert&id=&at=` — 대상과 상태로 증상을 고르고(`select_symptom`),
//! 증상의 점검 순서(`checks_for` — 규칙 표)대로 지금 클러스터 상태만 읽어 점검하고, 사건 시각 앞뒤 15분의 시간표(경보·작업·설정
//! 기록·감사·노드 상태·관련된 노드들의 로그 오류 줄과 대상 VM이 적힌 경고 줄)를 모은다. 새 측정·새 쓰기는 없다(노드 로그를 읽으면
//! 읽은 노드마다 감사 줄 하나뿐).
//!
//! 권한: 대상을 볼 수 있어야 한다(경로표 `Read(Vm|Node|Task)`와 같은 검사 — 볼 수 없으면 404, 경보는 대상의 `alert.read`).
//! 시간표는 기존 목록 API의 거르기를 그대로 지난 것만(작업·경보·설정 기록), 감사 줄은 루트 `audit.read`만, 노드 로그 줄은 루트
//! `cluster.admin`만(`GET /audit`·`GET /nodes/{key}/logs`와 같다). QEMU 로그 점검은 그 VM의 `vm.console`이 없으면 건너뛴다.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Instant;

use axum::Extension;
use axum::extract::{OriginalUri, State};
use futures_util::future::join_all;
use orbivisor_types::alert::{
    AlertCondition, AlertRuleSpec, AlertState, AlertView, NotificationState, RunwayResource,
    Severity, SubjectKind,
};
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::authz::Privilege;
use orbivisor_types::authz_eval::AuthzTarget;
use orbivisor_types::clock::{Clock, SystemClock};
use orbivisor_types::diagnose::{
    CheckId, DiagnoseCheck, DiagnoseCheckState, DiagnoseKind, DiagnoseTarget, DiagnoseWindow,
    Diagnosis, MAX_LOG_LINES, MAX_PER_SOURCE, SymptomFacts, TimelineEntry, TimelineLevel,
    TimelineSource, checks_for, select_symptom, uuid_time_ms,
};
use orbivisor_types::forecast::{ForecastResponse, Trend, TrendStatus};
use orbivisor_types::log_mask::mask_secrets;
use orbivisor_types::logs::{LogLevel, NodeLogLine, NodeLogQuery, NodeLogSource};
use orbivisor_types::network::{NetworkSpec, USER_NETWORK};
use orbivisor_types::node::{NODE_LOGS, Node, NodeSpec};
use orbivisor_types::resource::ResourceSpec;
use orbivisor_types::settings::SettingsSpec;
use orbivisor_types::storage::{StoragePoolSpec, VolumeSpec};
use orbivisor_types::subscription::SubscriptionState;
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState};
use orbivisor_types::vm::{PowerState, Vm, VmPhase, VmSpec};
use orbivisor_types::vm_log::VmLogKind;
use serde::Deserialize;
use utoipa::IntoParams;
use uuid::Uuid;

use crate::ai::tools::dispatch::AiCallTag;
use crate::audit::{api_path, parse_time, record_action};
use crate::auth::{Action, Principal};
use crate::authz::Found;
use crate::authz_routes::{Obj, Rule};
use crate::error::{ApiError, Json, Query};
use crate::limit::ClientIp;
use crate::resources::lookup;
use crate::state::AppState;

/// 원문 첫 줄의 최대 글자 수
const MAX_TEXT: usize = 300;
/// 한 번에 로그를 읽는 노드의 최대 수
const MAX_LOG_NODES: usize = 3;
/// `id`의 최대 길이
const MAX_ID: usize = 200;

/// `GET /diagnose`의 조건
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct DiagnoseParams {
    /// 대상 종류
    pub kind: DiagnoseKind,
    /// 대상 id 또는 이름. 경보는 경보 키(`<규칙 id>/<대상 종류>/<대상 id>[/…]`)
    pub id: String,
    /// 사건 시각: 유닉스 밀리초나 RFC 3339. 없으면 경보 시작·작업 끝·VM의 마지막 작업이 실패면 그 끝·지금
    pub at: Option<String>,
}

/// 원인 찾기: 증상(대상과 상태로 고름), 점검 순서(문제·정상·모름·건너뜀), 사건 시각 앞뒤 15분 시간표(이른 것부터). 대상을 볼 수
/// 없으면 404. 시간표에는 부르는 사람이 볼 수 있는 것만 넣고, 감사 줄은 루트 `audit.read`, 노드 로그 줄(오류와 대상 VM의 id가 적힌
/// 경고, 많아야 노드 3대·50줄, 가림)은 루트 `cluster.admin`이 있어야 받는다(없으면 `notes`에 `node_logs_admin_only`). 아무것도
/// 쓰지 않는다(노드 로그를 읽으면 읽은 노드마다 감사 `node.logs.read` 한 줄).
/// 사용자마다 로그 읽기와 함께 초당 5번(넘으면 429 `rate_limited`).
#[utoipa::path(get, path = "/diagnose", tag = "diagnose",
    params(DiagnoseParams),
    responses((status = 200, body = Diagnosis), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_diagnose(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    ClientIp(ip): ClientIp,
    OriginalUri(uri): OriginalUri,
    Query(params): Query<DiagnoseParams>,
    ai: Option<Extension<AiCallTag>>,
) -> Result<Json<Diagnosis>, ApiError> {
    let started = Instant::now();
    // 도우미 도구가 부른 것이면 로그 읽기 감사 줄에 대화를 붙인다(계획 138-4).
    let via = crate::audit::via_assistant(ai.as_ref());
    if params.id.is_empty() || params.id.len() > MAX_ID {
        return Err(ApiError::bad_request(format!(
            "id must be 1 to {MAX_ID} characters"
        )));
    }
    let at = params
        .at
        .as_deref()
        .map(|s| parse_time("at", s))
        .transpose()?;
    // 한 번에 모든 노드에 경보·알림 기록을 묻고 로그를 읽으므로 로그 읽기와 같은 사용자별 제한(초당 5번)에 센다.
    state.log_reads.check(principal.user)?;
    let subject = resolve(&state, &principal, params.kind, &params.id).await?;
    let checked_at = now_ms();
    let at = at.or(subject.at).unwrap_or(checked_at);
    let window = DiagnoseWindow::around(at);
    let root = |p| state.authz.allows(&principal, p, AuthzTarget::Root);
    let (admin, reads_audit) = (root(Privilege::ClusterAdmin), root(Privilege::AuditRead));

    let mut facts = gather(&state, &principal, subject, window).await?;
    // QEMU 로그는 `vm.console`이 있을 때만 읽는다(없으면 점검이 건너뜀).
    if facts.can_read_vm_logs
        && let Some(vm) = facts.vm.clone()
    {
        let node = facts.node.as_ref().map(|n| n.id);
        facts.qemu_log =
            Some(read_qemu_log(&state, &principal, ip, started, &vm, node, &via).await);
    }
    let symptom = select_symptom(&facts.symptom_facts());
    let checks = checks_for(symptom)
        .iter()
        .map(|id| facts.redact(check(*id, &facts)))
        .collect();

    let mut notes = Vec::new();
    let mut timeline = facts.timeline();
    timeline.extend(config_entries(&state, &principal, &facts, &mut notes).await);
    timeline.extend(alert_history_entries(&state, &principal, &facts).await);
    if reads_audit {
        timeline.extend(audit_entries(&state, &principal, &facts, &mut notes).await);
    }
    if admin {
        timeline.extend(
            log_entries(
                &state, &principal, ip, &uri, started, &facts, &via, &mut notes,
            )
            .await,
        );
    } else {
        notes.push("node_logs_admin_only".into());
    }
    timeline.retain(|e| window.contains(e.at));
    timeline.sort_by(|a, b| a.at.cmp(&b.at).then(a.title_code.cmp(&b.title_code)));

    Ok(Json(Diagnosis {
        target: facts.target.clone(),
        symptom,
        at,
        checked_at,
        window,
        timeline,
        checks,
        condition: facts.condition.clone(),
        alerts: facts.firing().into_iter().cloned().collect(),
        notes,
    }))
}

fn now_ms() -> u64 {
    u64::try_from(SystemClock.now_ms()).unwrap_or_default()
}

/// 풀어 낸 대상
struct Subject {
    target: DiagnoseTarget,
    vm: Option<Vm>,
    node: Option<Node>,
    task: Option<Task>,
    /// 경보 조건 종류(경보 대상)
    condition: Option<String>,
    /// 사건 시각(경보 시작·작업 끝·VM의 마지막 실패 작업)
    at: Option<u64>,
    /// `capacity_runway` 경보의 규칙 값과 대상
    runway: Option<Runway>,
}

/// `capacity_runway` 경보: 규칙의 날 수·자원과 대상(클러스터·노드·풀)
struct Runway {
    days: u16,
    resources: Vec<RunwayResource>,
    kind: SubjectKind,
    id: Uuid,
}

/// 경로표의 `Read(obj)`와 같은 검사(없는 객체는 404)
fn require_read(
    state: &AppState,
    principal: &Principal,
    obj: Obj,
    key: &str,
) -> Result<(), ApiError> {
    crate::authz_routes::check(state, principal, Rule::Read(obj), Some(key))
}

/// 볼 수 있으면 Some(객체를 읽지 못하는 것은 오류)
fn readable<S: orbivisor_types::resource::ResourceSpec>(
    state: &AppState,
    principal: &Principal,
    obj: Obj,
    id: Uuid,
) -> Result<Option<orbivisor_cluster::Typed<S>>, ApiError> {
    let Some(found) = state.cluster.get::<S>(id)? else {
        return Ok(None);
    };
    match require_read(state, principal, obj, &id.to_string()) {
        Ok(()) => Ok(Some(found)),
        Err(e) if e.status.is_client_error() => Ok(None),
        Err(e) => Err(e),
    }
}

fn task_time(task: &Task) -> Option<u64> {
    task.status
        .finished_at
        .or(task.status.started_at)
        .or_else(|| uuid_time_ms(task.id))
}

/// VM의 (볼 수 있는) 마지막 작업이 실패였으면 그 시각 — 지난 실패도 '지금' 앞뒤 15분 밖에서 놓치지 않게. 그 뒤에 다른
/// 작업이 있었으면 None(지금을 본다).
fn last_failed_task_time(
    state: &AppState,
    principal: &Principal,
    vm: Uuid,
) -> Result<Option<u64>, ApiError> {
    let owners = crate::authz::Owners::load(&state.cluster)?;
    let tasks = state
        .authz
        .filter_by(principal, state.cluster.list::<TaskSpec>()?.1, |t| {
            owners.task(&t.spec)
        })?;
    let last = tasks
        .iter()
        .filter(|t| t.spec.target == vm)
        .filter_map(|t| Some((task_time(t)?, t)))
        .max_by_key(|(at, _)| *at);
    Ok(last
        .filter(|(_, t)| t.status.state == TaskState::Failed)
        .map(|(at, _)| at))
}

async fn resolve(
    state: &Arc<AppState>,
    principal: &Principal,
    kind: DiagnoseKind,
    id: &str,
) -> Result<Subject, ApiError> {
    let mut subject = Subject {
        target: DiagnoseTarget {
            kind,
            id: String::new(),
            name: String::new(),
        },
        vm: None,
        node: None,
        task: None,
        condition: None,
        at: None,
        runway: None,
    };
    match kind {
        DiagnoseKind::Vm => {
            require_read(state, principal, Obj::Vm, id)?;
            let vm = lookup::<VmSpec>(&state.cluster, id)?;
            subject.target.id = vm.id.to_string();
            subject.target.name = vm.name.clone();
            subject.at = last_failed_task_time(state, principal, vm.id)?;
            subject.vm = Some(vm);
        }
        DiagnoseKind::Node => {
            require_read(state, principal, Obj::Node, id)?;
            let node = lookup::<NodeSpec>(&state.cluster, id)?;
            subject.target.id = node.id.to_string();
            subject.target.name = node.name.clone();
            subject.node = Some(node);
        }
        DiagnoseKind::Task => {
            require_read(state, principal, Obj::Task, id)?;
            let task = lookup::<TaskSpec>(&state.cluster, id)?;
            subject.target.id = task.id.to_string();
            subject.target.name = op_kind(&task.spec.op);
            subject.at = task_time(&task);
            subject.vm = readable::<VmSpec>(state, principal, Obj::Vm, task.spec.target)?;
            subject.task = Some(task);
        }
        DiagnoseKind::Alert => resolve_alert(state, principal, id, &mut subject).await?,
    }
    Ok(subject)
}

/// 경보 키 `<규칙 id>/<대상 종류>/<대상 id>[/…]`
async fn resolve_alert(
    state: &Arc<AppState>,
    principal: &Principal,
    key: &str,
    subject: &mut Subject,
) -> Result<(), ApiError> {
    let (rule, kind, subject_id) = parse_alert_key(key).ok_or_else(|| {
        ApiError::bad_request(
            "alert id must be <rule id>/<subject kind>/<subject id>, optionally followed by /<port> or \
             /hw/<component> for a node",
        )
    })?;
    let missing = format!("alert {key:?} not found");
    // 경보 목록과 같은 볼 권한: 대상의 `alert.read`
    let owners = crate::authz::Owners::load(&state.cluster)?;
    let owned = crate::alerts::subject_owner(state, &owners, kind, Some(subject_id), None);
    state.authz.require(
        principal,
        Privilege::AlertRead,
        &Found {
            owned,
            missing: missing.clone(),
        },
    )?;
    let rule = state
        .cluster
        .get::<AlertRuleSpec>(rule)?
        .ok_or_else(|| ApiError::not_found(missing.clone()))?;
    let condition = rule.spec.condition.kind().to_string();
    // 지금 울리는 경보면 그 시작 시각(지난 경보면 지금)
    let active = crate::alerts::list_alerts(State(state.clone()), principal.clone())
        .await?
        .0
        .alerts
        .into_iter()
        .find(|a| a.subject.key(a.rule) == key);
    subject.target.id = key.to_string();
    subject.target.name = match &active {
        Some(a) => format!("{} · {}", rule.name, a.subject.label()),
        None => rule.name.clone(),
    };
    subject.at = active.as_ref().and_then(|a| u64::try_from(a.since).ok());
    subject.condition = Some(condition);
    if let AlertCondition::CapacityRunway { days, resources } = &rule.spec.condition {
        subject.runway = Some(Runway {
            days: *days,
            resources: resources.clone(),
            kind,
            id: subject_id,
        });
    }
    match kind {
        SubjectKind::Vm => {
            subject.vm = readable::<VmSpec>(state, principal, Obj::Vm, subject_id)?;
        }
        SubjectKind::Node => {
            subject.node = readable::<NodeSpec>(state, principal, Obj::Node, subject_id)?;
        }
        SubjectKind::Task => {
            let task = readable::<TaskSpec>(state, principal, Obj::Task, subject_id)?;
            if let Some(t) = &task {
                subject.vm = readable::<VmSpec>(state, principal, Obj::Vm, t.spec.target)?;
            }
            subject.task = task;
        }
        _ => {}
    }
    // 풀·링크 같은 노드 밖 대상은 경보가 일어난 노드(이름)로 노드를 찾는다(없으면 노드 점검이 "모름"뿐이었다).
    if subject.node.is_none()
        && let Some(name) = active.as_ref().and_then(|a| a.subject.node.as_deref())
        && let Some(n) = state.cluster.get_by_name::<NodeSpec>(name)?
    {
        subject.node = readable::<NodeSpec>(state, principal, Obj::Node, n.id)?;
    }
    Ok(())
}

/// 경보 키를 [`AlertSubject::key`]가 만드는 꼴로만 푼다(계획 138-4 — 꼬리에 아무 글이나 붙은 키를 받지 않는다):
/// `<규칙>/<종류>/<id>`, 노드면 `…/<포트>`(빈칸·제어 문자 없이 64바이트까지)나 `…/hw/<부품>`(제어 문자 없이 64바이트까지 —
/// 부품 이름에는 빈칸이 있다).
///
/// [`AlertSubject::key`]: orbivisor_types::alert::AlertSubject::key
fn parse_alert_key(key: &str) -> Option<(Uuid, SubjectKind, Uuid)> {
    let parts: Vec<&str> = key.split('/').collect();
    let rule: Uuid = parts.first()?.parse().ok()?;
    let kind: SubjectKind =
        serde_json::from_value(serde_json::Value::String((*parts.get(1)?).into())).ok()?;
    let id: Uuid = parts.get(2)?.parse().ok()?;
    let part = |s: &str, spaces: bool| {
        !s.is_empty()
            && s.len() <= 64
            && !s.chars().any(char::is_control)
            && (spaces || !s.chars().any(char::is_whitespace))
    };
    let ok = match parts[3..] {
        [] => true,
        [port] => kind == SubjectKind::Node && port != "hw" && part(port, false),
        ["hw", component] => kind == SubjectKind::Node && part(component, true),
        _ => false,
    };
    ok.then_some((rule, kind, id))
}

/// 작업 op 종류(`vm-start` …)
fn op_kind(op: &TaskOp) -> String {
    serde_json::to_value(op)
        .ok()
        .and_then(|v| v.get("kind").and_then(|k| k.as_str()).map(str::to_string))
        .unwrap_or_default()
}

/// 점검과 시간표에 드는 사실(모두 지금 상태). 점검 함수는 이것만 본다(단위 시험).
#[derive(Default)]
pub(crate) struct Facts {
    target: DiagnoseTarget,
    window: DiagnoseWindow,
    vm: Option<Vm>,
    /// 대상 노드(VM이면 도는·놓인·켜기를 해 본 노드)
    node: Option<Node>,
    /// 부르는 사람이 대상 노드를 볼 수 있는지(아니면 노드 이름·여유를 점검 값에서 뺀다)
    node_visible: bool,
    nodes: Vec<Node>,
    /// 증상의 작업(작업 대상이거나 창 안의 실패한 켜기·옮기기·백업)
    task: Option<Task>,
    /// 대상·대상 노드의 볼 수 있는 작업(창 안)
    tasks: Vec<Task>,
    /// 볼 수 있는 활성 경보(모두)
    alerts: Vec<AlertView>,
    condition: Option<String>,
    /// 대상 노드 메모리를 쓰는 VM들(id, 노드, 메모리 MiB, 도는지)
    vm_memory: Vec<(Uuid, Option<Uuid>, u64)>,
    /// VM 디스크 볼륨(이름 → 풀 이름, 없으면 None)
    volumes: BTreeMap<String, Option<String>>,
    /// 풀 이름 → 공유 풀인지
    pools: BTreeMap<String, bool>,
    /// 네트워크 이름 → 브리지
    networks: BTreeMap<String, Option<String>>,
    license: Option<SubscriptionState>,
    voters: Vec<Uuid>,
    can_read_vm_logs: bool,
    /// `capacity_runway` 경보 대상의 용량 예측(다른 대상이면 None)
    runway: Option<RunwayFacts>,
    /// QEMU 로그(가림 뒤)의 오류 줄. None이면 읽지 않음(권한·VM 없음), `Err`면 읽지 못함(까닭 코드).
    qemu_log: Option<Result<QemuLog, String>>,
}

/// `capacity_runway` 경보 대상의 용량 예측(점검 `capacity_forecast`)
#[derive(Debug, Clone, Default)]
pub(crate) struct RunwayFacts {
    /// 규칙의 날 수(이 안에 가득 차면 문제)
    days: u16,
    /// 용량 계획 화면의 범위(`pool:<id>`·`node:<id>`·`cluster`)
    scope: String,
    /// 예측을 만든 때(유닉스 ms)
    generated_at: i64,
    /// 규칙이 보는 자원과 추세. None이면 볼 권한 없음, 비었으면 예측을 읽지 못했거나 대상이 예측에 없음.
    trends: Option<Vec<(RunwayResource, Trend)>>,
}

/// 경보 대상의 용량 예측. `GET /forecast`와 같은 권한(루트 `cluster.read`, 풀이면 그 풀을 볼 수 있어야)과 캐시를 쓴다.
async fn runway_facts(
    state: &AppState,
    principal: &Principal,
    r: Runway,
) -> Result<RunwayFacts, ApiError> {
    let scope = match r.kind {
        SubjectKind::Pool => format!("pool:{}", r.id),
        SubjectKind::Node => format!("node:{}", r.id),
        _ => "cluster".into(),
    };
    let mut out = RunwayFacts {
        days: r.days,
        scope,
        ..Default::default()
    };
    let allowed = state
        .authz
        .allows(principal, Privilege::ClusterRead, AuthzTarget::Root)
        && (r.kind != SubjectKind::Pool
            || readable::<StoragePoolSpec>(state, principal, Obj::StoragePool, r.id)?.is_some());
    if !allowed {
        return Ok(out);
    }
    let forecast = match crate::forecast::require_forecast(&state.cluster) {
        Ok(()) => {
            crate::forecast::effective(state, orbivisor_types::forecast::DEFAULT_WINDOW, None)
                .await
                .ok()
        }
        Err(_) => None,
    };
    out.trends = Some(Vec::new());
    if let Some(f) = forecast {
        out.generated_at = f.generated_at;
        out.trends = Some(runway_trends(&f, &r));
    }
    Ok(out)
}

/// 대상의 추세 가운데 규칙이 보는 자원(비었으면 실제 셋 — 경보 엔진과 같다)
fn runway_trends(f: &ForecastResponse, r: &Runway) -> Vec<(RunwayResource, Trend)> {
    let wanted: &[RunwayResource] = if r.resources.is_empty() {
        &RunwayResource::DEFAULTS
    } else {
        &r.resources
    };
    let compute = |cpu: &Trend, memory: &Trend, vcpus: &Trend, alloc: &Trend| {
        vec![
            (RunwayResource::Cpu, cpu.clone()),
            (RunwayResource::Memory, memory.clone()),
            (RunwayResource::VcpusAlloc, vcpus.clone()),
            (RunwayResource::MemoryAlloc, alloc.clone()),
        ]
    };
    let all = match r.kind {
        SubjectKind::Pool => f
            .pools
            .iter()
            .find(|p| p.id == r.id)
            .map(|p| {
                vec![
                    (RunwayResource::PoolUsed, p.used.clone()),
                    (RunwayResource::PoolProvisioned, p.provisioned.clone()),
                ]
            })
            .unwrap_or_default(),
        SubjectKind::Node => f
            .nodes
            .iter()
            .find(|n| n.id == r.id)
            .map(|n| compute(&n.cpu, &n.memory, &n.vcpus_alloc, &n.memory_alloc))
            .unwrap_or_default(),
        _ => {
            let c = &f.cluster;
            compute(&c.cpu, &c.memory, &c.vcpus_alloc, &c.memory_alloc)
        }
    };
    all.into_iter()
        .filter(|(r, _)| wanted.contains(r))
        .collect()
}

/// 읽은 QEMU 로그
#[derive(Debug, Clone, Default)]
pub(crate) struct QemuLog {
    /// 읽은 파일(`qemu`·`qemu_previous`)
    kind: &'static str,
    /// 파일이 있었다
    exists: bool,
    /// 오류로 보이는 줄(많아야 [`MAX_QEMU_LINES`])
    errors: Vec<String>,
}

async fn gather(
    state: &Arc<AppState>,
    principal: &Principal,
    subject: Subject,
    window: DiagnoseWindow,
) -> Result<Facts, ApiError> {
    let nodes = state.cluster.list::<NodeSpec>()?.1;
    let vms = state.cluster.list::<VmSpec>()?.1;
    // 볼 수 있는 작업(작업 목록과 같은 거르기)
    let owners = crate::authz::Owners::load(&state.cluster)?;
    let all_tasks = state
        .authz
        .filter_by(principal, state.cluster.list::<TaskSpec>()?.1, |t| {
            owners.task(&t.spec)
        })?;
    let in_window = |t: &Task| task_time(t).is_some_and(|ms| window.contains(ms));
    let vm_id = subject.vm.as_ref().map(|v| v.id);
    // VM의 창 안 작업(새 것 먼저) — 증상의 작업과 노드를 고르는 데 쓴다
    let mut vm_tasks: Vec<&Task> = all_tasks
        .iter()
        .filter(|t| Some(t.spec.target) == vm_id && in_window(t))
        .collect();
    vm_tasks.sort_by_key(|t| std::cmp::Reverse(task_time(t)));
    let failed_of = |ops: &[&str]| {
        vm_tasks
            .iter()
            .find(|t| {
                t.status.state == TaskState::Failed && ops.contains(&op_kind(&t.spec.op).as_str())
            })
            .map(|t| (*t).clone())
    };
    let task = subject.task.clone().or_else(|| {
        failed_of(&["vm-start"])
            .or_else(|| failed_of(&["vm-migrate", "vm-fleet-migrate"]))
            .or_else(|| {
                vm_tasks
                    .iter()
                    .find(|t| matches!(t.spec.op, TaskOp::VmHaRecover { .. }))
                    .map(|t| (*t).clone())
            })
            .or_else(|| {
                failed_of(&[
                    "vm-backup",
                    "backup-copy",
                    "backup-replicate",
                    "backup-restore",
                ])
            })
    });
    // 대상 노드: 노드 대상, VM이 도는·놓인 노드, 증상 작업의 노드
    let node = subject.node.clone().or_else(|| {
        let id = subject
            .vm
            .as_ref()
            .and_then(|v| v.status.node.or(v.spec.node))
            .or_else(|| task.as_ref().map(|t| t.spec.node))?;
        nodes.iter().find(|n| n.id == id).cloned()
    });
    let node_visible = match &node {
        Some(n) => require_read(state, principal, Obj::Node, &n.id.to_string()).is_ok(),
        None => false,
    };
    let node_id = node.as_ref().map(|n| n.id);
    let mut tasks: Vec<Task> = all_tasks
        .into_iter()
        .filter(|t| {
            in_window(t)
                && (Some(t.spec.target) == vm_id
                    || subject.task.as_ref().is_some_and(|s| s.id == t.id)
                    || (subject.vm.is_none() && Some(t.spec.node) == node_id))
        })
        .take(MAX_PER_SOURCE)
        .collect();
    tasks.sort_by_key(task_time);
    let alerts = crate::alerts::list_alerts(State(state.clone()), principal.clone())
        .await?
        .0
        .alerts;

    let mut volumes = BTreeMap::new();
    let mut networks = BTreeMap::new();
    if let Some(vm) = &subject.vm {
        let names = vm
            .spec
            .disks
            .iter()
            .map(|d| d.volume.clone())
            .chain(vm.spec.cdroms.iter().filter_map(|c| c.iso.clone()));
        for name in names {
            let pool = state
                .cluster
                .get_by_name::<VolumeSpec>(&name)?
                .map(|v| v.spec.pool);
            volumes.insert(name, pool);
        }
        for nic in &vm.spec.nics {
            if nic.network == USER_NETWORK {
                continue;
            }
            if let Some(n) = state.cluster.get_by_name::<NetworkSpec>(&nic.network)? {
                networks.insert(nic.network.clone(), n.spec.bridge);
            }
        }
    }
    let pools = state
        .cluster
        .list::<StoragePoolSpec>()?
        .1
        .into_iter()
        .map(|p| (p.name, p.spec.shared))
        .collect();
    let runway = match subject.runway {
        Some(r) => Some(runway_facts(state, principal, r).await?),
        None => None,
    };
    let can_read_vm_logs = subject.vm.as_ref().is_some_and(|v| {
        state.authz.allows(
            principal,
            Privilege::VmConsole,
            crate::authz::AuthzObject::authz_target(v),
        )
    });
    let busy = |p: VmPhase| {
        matches!(
            p,
            VmPhase::Running | VmPhase::Starting | VmPhase::Migrating | VmPhase::Stopping
        )
    };
    Ok(Facts {
        target: subject.target,
        window,
        vm_memory: vms
            .iter()
            .map(|v| {
                let node = busy(v.status.phase).then_some(v.status.node).flatten();
                (v.id, node, u64::from(v.spec.memory_mib))
            })
            .collect(),
        vm: subject.vm,
        node,
        node_visible,
        voters: state
            .cluster
            .members()
            .voters
            .keys()
            .map(|id| id.0)
            .collect(),
        nodes,
        task,
        tasks,
        alerts,
        condition: subject.condition,
        volumes,
        pools,
        networks,
        // 라이선스 상태는 설정 읽기(`GET /license`와 같은 권한)가 있을 때만 — 폴더 범위 VM 보기 사용자에게는 "읽지 못함"
        license: state
            .authorize(principal, Action::Read, SettingsSpec::KIND)
            .ok()
            .and_then(|()| crate::subscription::status(&state.cluster).ok())
            .map(|s| s.state),
        can_read_vm_logs,
        runway,
        qemu_log: None,
    })
}

/// 꺼진 VM에 reconciler가 남긴 켜기 실패 오류(`failed to start: …`)
fn start_error(vm: &Vm) -> Option<&str> {
    matches!(vm.status.phase, VmPhase::Stopped | VmPhase::Failed)
        .then_some(vm.status.last_error.as_deref())
        .flatten()
        .filter(|e| e.starts_with("failed to start: "))
}

/// 원문의 첫 줄(많아야 [`MAX_TEXT`]자)
fn first_line(s: &str) -> String {
    s.lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(MAX_TEXT)
        .collect()
}

fn task_href(id: Uuid) -> String {
    format!("/tasks?task={id}")
}

fn node_href(name: &str) -> String {
    format!("/nodes/{name}")
}

/// 노드 경보인지(대상 노드의 것 — 노드 대상이거나 일어난 노드)
fn on_node(a: &AlertView, node: &Node) -> bool {
    (a.subject.kind == SubjectKind::Node && a.subject.id == node.id)
        || a.subject.node.as_deref() == Some(node.name.as_str())
}

/// 경보들이 시작한 가장 이른 때
fn earliest<'a>(alerts: impl IntoIterator<Item = &'a AlertView>) -> Option<u64> {
    let since = |a: &AlertView| u64::try_from(a.since).ok();
    alerts.into_iter().filter_map(since).min()
}

const LINK_CONDITIONS: [&str; 2] = ["node_link_down", "bond_degraded"];
const NODE_STATE_CONDITIONS: [&str; 3] = ["node_offline", "node_power_off", "node_joined"];

impl Facts {
    fn symptom_facts(&self) -> SymptomFacts {
        let task_fact = |t: &Task| (op_kind(&t.spec.op), t.status.state == TaskState::Failed);
        let target_task = matches!(self.target.kind, DiagnoseKind::Task)
            || self.condition.as_deref() == Some("task_failed");
        SymptomFacts {
            task: if target_task {
                self.task.as_ref().map(task_fact)
            } else {
                None
            },
            alert: self.condition.clone(),
            node_online: (self.target.kind == DiagnoseKind::Node
                || (self.target.kind == DiagnoseKind::Alert && self.vm.is_none()))
            .then(|| self.node.as_ref().map(|n| n.status.online))
            .flatten(),
            node_pool_problem: self.node.as_ref().is_some_and(|n| {
                n.status
                    .pools
                    .values()
                    .any(|p| !p.ready || p.error.is_some())
            }),
            node_link_alert: self.node.as_ref().is_some_and(|n| {
                self.alerts
                    .iter()
                    .any(|a| on_node(a, n) && LINK_CONDITIONS.contains(&a.condition.as_str()))
            }),
            vm_tasks: self
                .tasks
                .iter()
                .filter(|t| Some(t.spec.target) == self.vm.as_ref().map(|v| v.id))
                .map(task_fact)
                .collect(),
            vm_stopped: self
                .vm
                .as_ref()
                .is_some_and(|v| matches!(v.status.phase, VmPhase::Stopped | VmPhase::Failed)),
            vm_failed: self
                .vm
                .as_ref()
                .is_some_and(|v| v.status.phase == VmPhase::Failed),
            vm_wants_running: self
                .vm
                .as_ref()
                .is_some_and(|v| v.spec.power == PowerState::Running),
            vm_start_error: self.vm.as_ref().is_some_and(|v| start_error(v).is_some()),
        }
    }

    /// 대상 노드를 볼 수 없으면 노드 이름·여유·링크를 뺀다(상태만 남긴다).
    fn redact(&self, mut c: DiagnoseCheck) -> DiagnoseCheck {
        if !self.node_visible {
            for key in ["node", "free_mib", "total_mib", "ports", "nodes"] {
                c.params.remove(key);
            }
            if c.href.as_deref().is_some_and(|h| h.starts_with("/nodes/")) {
                c.href = None;
            }
        }
        c
    }

    /// 노드의 메모리 여유(MiB): 쓸 수 있는 메모리(호스트 예약을 뺀 것 — 계획 147) − 그 노드에서 도는 VM(`except` 빼고)의
    /// 메모리
    fn free_mib(&self, node: &Node, except: Option<Uuid>) -> Option<u64> {
        if node.status.memory_mib == 0 {
            return None;
        }
        let total = crate::scheduler::memory_less_reserve_mib(node);
        let used: u64 = self
            .vm_memory
            .iter()
            .filter(|(id, on, _)| Some(*id) != except && *on == Some(node.id))
            .map(|(_, _, mib)| mib)
            .sum();
        Some(total.saturating_sub(used))
    }

    /// 로그를 읽을 노드(대상 노드 먼저, 많아야 [`MAX_LOG_NODES`]대). VM의 실패는 까닭이 다른 노드에 있을 수 있어 작업이 돈 노드와
    /// 상대 노드, 이중화의 두 노드를 넣고, 일반 노드가 몇 대뿐이면 나머지도 넣는다.
    fn log_nodes(&self) -> Vec<&Node> {
        let mut ids: Vec<Uuid> = self.node.iter().map(|n| n.id).collect();
        if let Some(vm) = &self.vm {
            if let Some(t) = &self.task {
                ids.push(t.spec.node);
                ids.extend(t.spec.op.target_node());
            }
            if let Some(ft) = &vm.status.ft {
                ids.push(ft.primary);
                ids.extend(ft.secondary);
            }
            let normal = self.nodes.iter().filter(|n| !n.spec.witness);
            if normal.clone().count() <= MAX_LOG_NODES {
                ids.extend(normal.map(|n| n.id));
            }
        }
        let mut seen = BTreeSet::new();
        ids.into_iter()
            .filter(|id| seen.insert(*id))
            .filter_map(|id| self.nodes.iter().find(|n| n.id == id))
            .take(MAX_LOG_NODES)
            .collect()
    }

    /// 대상에 지금 울리는 경보. 대상이 경보면 그것이 맨 앞이다.
    fn firing(&self) -> Vec<&AlertView> {
        let vm = self.vm.as_ref().map(|v| v.id);
        let target = |a: &AlertView| self.target.id == a.subject.key(a.rule);
        let mut firing: Vec<&AlertView> = self
            .alerts
            .iter()
            .filter(|a| {
                a.state == AlertState::Firing
                    && (Some(a.subject.id) == vm
                        || self.node.as_ref().is_some_and(|n| on_node(a, n))
                        || target(a))
            })
            .collect();
        firing.sort_by_key(|a| !target(a));
        firing
    }

    /// 노드가 오프라인이 된 때(오프라인 경보가 안다)
    fn offline_since(&self, node: &Node) -> Option<u64> {
        let offline = |a: &&AlertView| on_node(a, node) && a.condition == "node_offline";
        earliest(self.alerts.iter().filter(offline))
    }

    fn failure_code(&self) -> Option<&str> {
        self.task
            .as_ref()
            .and_then(|t| t.status.failure.as_ref())
            .map(|f| f.code.as_str())
    }

    /// 작업·경보·노드 상태 시간표 줄(설정 기록·감사·로그는 따로 읽는다)
    fn timeline(&self) -> Vec<TimelineEntry> {
        let mut out = Vec::new();
        for t in &self.tasks {
            let Some(at) = task_time(t) else { continue };
            let (level, code) = match t.status.state {
                TaskState::Failed => (TimelineLevel::Error, "task_failed"),
                TaskState::Succeeded => (TimelineLevel::Info, "task_succeeded"),
                TaskState::Pending | TaskState::Running => (TimelineLevel::Info, "task_running"),
            };
            out.push(TimelineEntry {
                at,
                source: TimelineSource::Task,
                level,
                title_code: code.into(),
                params: BTreeMap::from([("op".into(), op_kind(&t.spec.op))]),
                text: t.status.error.as_deref().map(first_line),
                href: Some(task_href(t.id)),
            });
        }
        let vm_id = self.vm.as_ref().map(|v| v.id);
        for a in &self.alerts {
            let related = Some(a.subject.id) == vm_id
                || self.node.as_ref().is_some_and(|n| on_node(a, n))
                || self.target.id == a.subject.key(a.rule);
            let Ok(since) = u64::try_from(a.since) else {
                continue;
            };
            if !related {
                continue;
            }
            let node_state = NODE_STATE_CONDITIONS.contains(&a.condition.as_str());
            out.push(TimelineEntry {
                at: since,
                source: if node_state {
                    TimelineSource::NodeState
                } else {
                    TimelineSource::Alert
                },
                level: match a.severity {
                    Severity::Critical => TimelineLevel::Error,
                    Severity::Warning => TimelineLevel::Warning,
                    Severity::Info => TimelineLevel::Info,
                },
                title_code: if a.state == AlertState::Firing {
                    "alert_firing".into()
                } else {
                    "alert_pending".into()
                },
                params: BTreeMap::from([
                    ("rule".into(), a.rule_name.clone()),
                    ("subject".into(), a.subject.label()),
                    ("condition".into(), a.condition.clone()),
                ]),
                text: None,
                href: Some("/alerts".into()),
            });
        }
        out
    }
}

/// 점검 하나(규칙 표의 각 줄 — 지금 상태에서 바로 읽는다)
pub(crate) fn check(id: CheckId, f: &Facts) -> DiagnoseCheck {
    use DiagnoseCheckState::*;
    let new = |state, code: &str| DiagnoseCheck::new(id, state, code);
    let node_unknown = || new(Unknown, "node_unknown");
    match id {
        CheckId::TaskFailure => {
            let failed = f
                .task
                .as_ref()
                .filter(|t| t.status.state == TaskState::Failed)
                .or_else(|| {
                    f.tasks
                        .iter()
                        .rev()
                        .find(|t| t.status.state == TaskState::Failed)
                });
            match failed {
                // 작업 없이 설정으로 켜다 실패한 VM은 reconciler가 남긴 상태 오류가 원인이다.
                None => match f.vm.as_ref().and_then(start_error) {
                    // QEMU 명령줄 조각이 섞일 수 있어 가린 뒤 보인다.
                    Some(e) => new(Problem, "vm_start_failed").text(first_line(&mask_secrets(e))),
                    None => new(Ok, "no_failed_task"),
                },
                Some(t) => {
                    let mut c = new(Problem, "task_failed")
                        .param("op", op_kind(&t.spec.op))
                        .href(task_href(t.id));
                    if let Some(failure) = &t.status.failure {
                        c = c.param("code", &failure.code);
                    }
                    if let Some(e) = &t.status.error {
                        c = c.text(first_line(e));
                    }
                    c.at(task_time(t))
                }
            }
        }
        CheckId::QemuLog => {
            let Some(vm) = &f.vm else {
                return new(Skipped, "not_vm");
            };
            if !f.can_read_vm_logs {
                return new(Skipped, "no_log_permission");
            }
            let href = format!("/vms/{}?tab=logs", vm.name);
            match &f.qemu_log {
                None | Some(Err(_)) => {
                    let why = match &f.qemu_log {
                        Some(Err(code)) => code.as_str(),
                        _ => "vm_logs_not_available",
                    };
                    new(Unknown, why)
                }
                Some(Result::Ok(log)) if !log.exists => {
                    new(Unknown, "vm_log_missing").param("kind", log.kind)
                }
                Some(Result::Ok(log)) if log.errors.is_empty() => {
                    new(Ok, "no_log_errors").param("kind", log.kind).href(href)
                }
                Some(Result::Ok(log)) => new(Problem, "log_errors")
                    .param("kind", log.kind)
                    .param("count", log.errors.len())
                    .text(log.errors.join("\n"))
                    .href(href),
            }
        }
        CheckId::NodeCapacity => {
            if let Some(e) = f.vm.as_ref().and_then(|v| v.status.schedule_error.as_ref()) {
                return new(Problem, "schedule_error")
                    .param("code", &e.code)
                    .text(first_line(&e.message));
            }
            let Some(node) = &f.node else {
                return node_unknown();
            };
            capacity(new, f, node)
        }
        CheckId::TargetCapacity => {
            let target = f.task.as_ref().and_then(|t| match &t.spec.op {
                TaskOp::VmMigrate { node, .. } => f.nodes.iter().find(|n| n.id == *node),
                _ => None,
            });
            let Some(node) = target else {
                return new(Unknown, "target_unknown");
            };
            if !node.status.online {
                return new(Problem, "node_offline")
                    .param("node", &node.name)
                    .href(node_href(&node.name));
            }
            capacity(new, f, node)
        }
        CheckId::DiskPools => {
            let Some(vm) = &f.vm else {
                return new(Skipped, "not_vm");
            };
            let Some(node) = &f.node else {
                return node_unknown();
            };
            let mut notice = None;
            for disk in &vm.spec.disks {
                let Some(Some(pool)) = f.volumes.get(&disk.volume) else {
                    return new(Problem, "volume_missing").param("volume", &disk.volume);
                };
                let Some(p) = node.status.pools.get(pool) else {
                    return new(Problem, "pool_not_on_node")
                        .param("pool", pool)
                        .param("node", &node.name);
                };
                if !p.ready {
                    let mut c = new(Problem, "pool_not_ready")
                        .param("pool", pool)
                        .href(format!("/storage-pools?pool={pool}"));
                    if let Some(e) = &p.error {
                        c = c.text(first_line(e));
                    }
                    return c;
                }
                if p.total_bytes > 0 && p.available_bytes == 0 {
                    return new(Problem, "pool_full").param("pool", pool);
                }
                if let Some(e) = &p.error {
                    notice.get_or_insert((pool, first_line(e)));
                }
            }
            // 쓸 수 있으나 온전하지 않은 풀(계획 189)은 원인으로 꼽지 않고 알린다.
            if let Some((pool, text)) = notice {
                return new(Ok, "pool_notice")
                    .param("pool", pool)
                    .href(format!("/storage-pools?pool={pool}"))
                    .text(text);
            }
            new(Ok, "pools_ready").param("count", vm.spec.disks.len())
        }
        CheckId::Networks => {
            let Some(vm) = &f.vm else {
                return new(Skipped, "not_vm");
            };
            for nic in &vm.spec.nics {
                if nic.network == USER_NETWORK {
                    continue;
                }
                let Some(bridge) = f.networks.get(&nic.network) else {
                    return new(Problem, "network_missing").param("network", &nic.network);
                };
                if let (Some(bridge), Some(node)) = (bridge, &f.node)
                    && !node.status.bridges.iter().any(|b| &b.name == bridge)
                {
                    return new(Problem, "bridge_missing")
                        .param("network", &nic.network)
                        .param("bridge", bridge)
                        .param("node", &node.name);
                }
            }
            new(Ok, "networks_ok").param("count", vm.spec.nics.len())
        }
        CheckId::NodeState => {
            let Some(node) = &f.node else {
                return node_unknown();
            };
            let c = if !node.status.online {
                new(Problem, "node_offline").at(f.offline_since(node))
            } else if node.spec.maintenance {
                new(Problem, "node_maintenance")
            } else {
                new(Ok, "node_online")
            };
            c.param("node", &node.name).href(node_href(&node.name))
        }
        CheckId::License => match f.license {
            None => new(Unknown, "license_unreadable"),
            Some(SubscriptionState::OverLimit) => new(Problem, "license_over_limit"),
            Some(SubscriptionState::Expired) => new(Problem, "license_expired"),
            Some(SubscriptionState::Invalid) => new(Problem, "license_invalid"),
            Some(SubscriptionState::Active | SubscriptionState::None) => new(Ok, "license_ok"),
        }
        .href("/settings/license"),
        CheckId::LastSeen => {
            let Some(node) = &f.node else {
                return node_unknown();
            };
            let fenced = f
                .tasks
                .iter()
                .filter(|t| {
                    t.spec.node == node.id
                        && matches!(
                            t.spec.op,
                            TaskOp::NodeLeaseLost { .. } | TaskOp::NodePowerOff { .. }
                        )
                })
                .count();
            let c = if node.status.online {
                new(Ok, "node_online")
            } else {
                new(Problem, "node_offline").at(f.offline_since(node))
            };
            c.param("node", &node.name)
                .param("fenced", fenced)
                .href(node_href(&node.name))
        }
        CheckId::Quorum => {
            if f.voters.is_empty() {
                return new(Unknown, "no_voters");
            }
            let online = f
                .nodes
                .iter()
                .filter(|n| f.voters.contains(&n.id) && n.status.online)
                .count();
            let c = if online * 2 > f.voters.len() {
                new(Ok, "quorum_ok")
            } else {
                new(Problem, "quorum_lost")
            };
            c.param("online", online).param("voters", f.voters.len())
        }
        CheckId::OtherNodeAlerts => {
            let Some(node) = &f.node else {
                return node_unknown();
            };
            let alerts: Vec<&AlertView> = f
                .alerts
                .iter()
                .filter(|a| {
                    a.subject.kind == SubjectKind::Node
                        && a.subject.id != node.id
                        && u64::try_from(a.since).is_ok_and(|s| f.window.contains(s))
                })
                .collect();
            let others: BTreeSet<&str> = alerts.iter().map(|a| a.subject.name.as_str()).collect();
            if others.is_empty() {
                new(Ok, "no_other_alerts")
            } else {
                new(Problem, "other_nodes_alerting")
                    .at(earliest(alerts))
                    .param("count", others.len())
                    .param(
                        "names",
                        others.into_iter().take(5).collect::<Vec<_>>().join(", "),
                    )
                    .href("/alerts")
            }
        }
        CheckId::NodePower => {
            let Some(node) = &f.node else {
                return node_unknown();
            };
            if let Some(s) = &node.status.shutdown {
                return new(Problem, "node_shutdown")
                    .at(Some(s.at * 1000))
                    .param("action", format!("{:?}", s.action).to_lowercase());
            }
            if let Some(t) = f.tasks.iter().rev().find(|t| {
                t.spec.node == node.id
                    && matches!(
                        t.spec.op,
                        TaskOp::NodePowerOff { .. }
                            | TaskOp::NodeStandby
                            | TaskOp::NodeRestart { .. }
                    )
            }) {
                return new(Problem, "power_task")
                    .at(task_time(t))
                    .param("op", op_kind(&t.spec.op))
                    .href(task_href(t.id));
            }
            let off = |a: &&AlertView| on_node(a, node) && a.condition == "node_power_off";
            if let Some(a) = f.alerts.iter().find(off) {
                return new(Problem, "power_off_alert")
                    .at(earliest([a]))
                    .href("/alerts");
            }
            new(Ok, "power_ok")
        }
        CheckId::LinkAlerts => {
            let Some(node) = &f.node else {
                return node_unknown();
            };
            link_check(new, f, &[node])
        }
        CheckId::MigrationNetwork => {
            let target = f.task.as_ref().and_then(|t| match &t.spec.op {
                TaskOp::VmMigrate { node, .. } => f.nodes.iter().find(|n| n.id == *node),
                _ => None,
            });
            let nodes: Vec<&Node> = f.node.iter().chain(target).collect();
            if nodes.is_empty() {
                return node_unknown();
            }
            link_check(new, f, &nodes)
        }
        CheckId::CpuCompat => match f.failure_code() {
            None => new(Unknown, "no_failure_code"),
            Some(code) if code.contains("cpu") => {
                new(Problem, "cpu_incompatible").param("code", code)
            }
            Some(_) => new(Ok, "cpu_ok"),
        },
        CheckId::MigrationBlockers => {
            let Some(vm) = &f.vm else {
                return new(Skipped, "not_vm");
            };
            let mut found = Vec::new();
            if !vm.spec.gpus.is_empty() {
                found.push("gpu");
            }
            if vm.spec.confidential.is_some() {
                found.push("confidential");
            }
            let local_iso = vm
                .spec
                .cdroms
                .iter()
                .filter_map(|c| c.iso.as_ref())
                .any(|iso| {
                    f.volumes
                        .get(iso)
                        .and_then(|p| p.as_ref())
                        .is_some_and(|pool| !f.pools.get(pool).copied().unwrap_or(false))
                });
            if local_iso {
                found.push("local_iso");
            }
            if found.is_empty() {
                new(Ok, "no_blockers")
            } else {
                new(Problem, "blockers").param("list", found.join(","))
            }
        }
        CheckId::HaStatus => {
            let Some(vm) = &f.vm else {
                return new(Skipped, "not_vm");
            };
            if vm.spec.ha.is_none() {
                return new(Skipped, "no_ha");
            }
            let ha = vm.status.ha.as_ref();
            let moves = ha.map_or(0, |h| h.relocations.len());
            match ha.and_then(|h| h.error.as_ref()) {
                Some(e) => new(Problem, "ha_error")
                    .param("moves", moves)
                    .text(first_line(e)),
                None => new(Ok, "ha_ok").param("moves", moves),
            }
        }
        CheckId::BackupTarget => {
            let down = |a: &&AlertView| a.condition == "backup_store_unavailable";
            let alerts: Vec<&AlertView> = f.alerts.iter().filter(down).collect();
            let stores: BTreeSet<&str> = alerts.iter().map(|a| a.subject.name.as_str()).collect();
            if !stores.is_empty() {
                return new(Problem, "store_unavailable")
                    .at(earliest(alerts))
                    .param(
                        "names",
                        stores.into_iter().take(5).collect::<Vec<_>>().join(", "),
                    )
                    .href("/backup-stores");
            }
            match f.failure_code() {
                Some(code) if code.contains("store") => {
                    new(Problem, "store_failure").param("code", code)
                }
                _ => new(Ok, "store_ok"),
            }
        }
        CheckId::PoolState => {
            let nodes: Vec<&Node> = match &f.node {
                Some(n) => vec![n],
                None => f.nodes.iter().collect(),
            };
            let mut bad = Vec::new();
            let mut notices = Vec::new();
            let mut any = false;
            for n in &nodes {
                for (name, p) in &n.status.pools {
                    any = true;
                    let name = if f.node.is_some() {
                        name.clone()
                    } else {
                        format!("{}/{name}", n.name)
                    };
                    if !p.ready || (p.total_bytes > 0 && p.available_bytes == 0) {
                        bad.push(name);
                    } else if p.error.is_some() {
                        notices.push(name);
                    }
                }
            }
            if !any {
                return new(Unknown, "no_pools");
            }
            if bad.is_empty() && notices.is_empty() {
                new(Ok, "pools_ready")
            } else {
                let (code, bad) = if bad.is_empty() {
                    ("pools_notice", notices)
                } else {
                    ("pools_not_ready", bad)
                };
                new(Problem, code)
                    .param("count", bad.len())
                    .param(
                        "names",
                        bad.into_iter().take(5).collect::<Vec<_>>().join(", "),
                    )
                    .href("/storage-pools")
            }
        }
        CheckId::RecentFailures => {
            let failed = |t: &&Task| t.status.state == TaskState::Failed;
            let failed: Vec<&Task> = f.tasks.iter().filter(failed).collect();
            if failed.is_empty() {
                new(Ok, "no_failed_task")
            } else {
                new(Problem, "failed_tasks")
                    .at(failed.iter().filter_map(|t| task_time(t)).min())
                    .param("count", failed.len())
                    .href("/tasks")
            }
        }
        CheckId::CapacityForecast => {
            let Some(r) = &f.runway else {
                return new(Skipped, "not_capacity_alert");
            };
            let Some(trends) = &r.trends else {
                return new(Skipped, "no_forecast_permission");
            };
            let href = format!("/capacity-planning?scope={}", r.scope);
            if trends.is_empty() {
                return new(Unknown, "forecast_unavailable").href(href);
            }
            runway_check(new, r, trends).href(href)
        }
        CheckId::FiringAlerts => {
            let firing: BTreeSet<&str> = f.firing().iter().map(|a| a.rule_name.as_str()).collect();
            if firing.is_empty() {
                new(Ok, "no_firing_alerts")
            } else {
                new(Problem, "firing")
                    .at(earliest(f.firing()))
                    .param("count", firing.len())
                    .param(
                        "names",
                        firing.into_iter().take(5).collect::<Vec<_>>().join(", "),
                    )
                    .href("/alerts")
            }
        }
    }
}

/// 용량 예측 점검: 이미 가득 → 규칙의 날 안에 가득(흔들리는 추세는 80 % 아래면 빼고 — 경보 엔진과 같은 판단) → 가장 이른
/// 가득 날(흔들림·여유) → 가득 찰 자원 없음
fn runway_check(
    new: impl Fn(DiagnoseCheckState, &str) -> DiagnoseCheck,
    r: &RunwayFacts,
    trends: &[(RunwayResource, Trend)],
) -> DiagnoseCheck {
    use DiagnoseCheckState::*;
    use orbivisor_types::forecast::{DAY_MS, WARN_RATIO};
    let today = r.generated_at.div_euclid(DAY_MS) * DAY_MS;
    let date = |ms: i64| {
        time::OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000))
            .map(|t| t.date().to_string())
            .unwrap_or_default()
    };
    let shaky = |t: &Trend| t.unsteady && t.current.is_some_and(|c| c < t.capacity * WARN_RATIO);
    let within = |t: &Trend| {
        t.full_range
            .as_ref()
            .is_some_and(|range| range.early - today < i64::from(r.days) * DAY_MS)
    };
    let with_values = |c: DiagnoseCheck, res: RunwayResource, t: &Trend| {
        let mut c = c.param("resource", res.as_str());
        if let Some(cur) = t.current.filter(|_| t.capacity > 0.0) {
            c = c.param("used_pct", (cur / t.capacity * 100.0).round());
        }
        if let Some(full) = t.full_at {
            c = c
                .param("date", date(full))
                .param("days", (full - today).div_euclid(DAY_MS).max(0));
        }
        if let Some(r2) = t.r2 {
            c = c.param("r2", format!("{r2:.2}"));
        }
        c
    };
    if let Some((res, t)) = trends
        .iter()
        .find(|(_, t)| t.status == TrendStatus::AlreadyFull)
    {
        return with_values(new(Problem, "forecast_already_full"), *res, t);
    }
    let dated = trends
        .iter()
        .filter(|(_, t)| t.status == TrendStatus::Ok && t.full_at.is_some());
    if let Some((res, t)) = dated
        .clone()
        .filter(|(_, t)| within(t) && !shaky(t))
        .min_by_key(|(_, t)| t.full_at)
    {
        return with_values(new(Problem, "forecast_full_soon"), *res, t);
    }
    match dated.min_by_key(|(_, t)| t.full_at) {
        Some((res, t)) if shaky(t) => with_values(new(Ok, "forecast_unsteady"), *res, t),
        Some((res, t)) => with_values(new(Ok, "forecast_full_later"), *res, t),
        None => new(Ok, "forecast_ok"),
    }
}

fn capacity(
    new: impl Fn(DiagnoseCheckState, &str) -> DiagnoseCheck,
    f: &Facts,
    node: &Node,
) -> DiagnoseCheck {
    let vm = f.vm.as_ref();
    let Some(free) = f.free_mib(node, vm.map(|v| v.id)) else {
        return new(DiagnoseCheckState::Unknown, "memory_unknown").param("node", &node.name);
    };
    let need = vm.map_or(0, |v| u64::from(v.spec.memory_mib));
    let c = if need > free {
        new(DiagnoseCheckState::Problem, "memory_short").param("need_mib", need)
    } else {
        new(DiagnoseCheckState::Ok, "memory_ok")
    };
    c.param("node", &node.name)
        .param("free_mib", free)
        .param("total_mib", node.status.memory_mib)
        .href(node_href(&node.name))
}

fn link_check(
    new: impl Fn(DiagnoseCheckState, &str) -> DiagnoseCheck,
    f: &Facts,
    nodes: &[&Node],
) -> DiagnoseCheck {
    let alerts: Vec<&AlertView> = f
        .alerts
        .iter()
        .filter(|a| {
            LINK_CONDITIONS.contains(&a.condition.as_str()) && nodes.iter().any(|n| on_node(a, n))
        })
        .collect();
    let ports: BTreeSet<String> = alerts.iter().map(|a| a.subject.label()).collect();
    if ports.is_empty() {
        new(DiagnoseCheckState::Ok, "links_ok")
    } else {
        new(DiagnoseCheckState::Problem, "link_down")
            .at(earliest(alerts))
            .param("count", ports.len())
            .param(
                "ports",
                ports.into_iter().take(5).collect::<Vec<_>>().join(", "),
            )
            .href("/alerts")
    }
}

/// QEMU 로그에서 보이는 오류 줄의 최대 수
const MAX_QEMU_LINES: usize = 20;
/// QEMU 로그 끝에서 읽는 바이트
const QEMU_TAIL_BYTES: u64 = 16 << 10;

/// QEMU 오류 출력에서 오류로 보이는 줄(가린 글에서 고른다). QEMU의 오류 출력은 대개 `qemu-system-…: 까닭` 꼴이다.
fn error_lines(text: &str) -> Vec<String> {
    const WORDS: [&str; 8] = [
        "error",
        "fail",
        "cannot",
        "could not",
        "unable",
        "denied",
        "abort",
        "qemu-system",
    ];
    text.lines()
        .filter(|l| {
            let lower = l.to_lowercase();
            WORDS.iter().any(|w| lower.contains(w))
        })
        .map(first_line)
        .take(MAX_QEMU_LINES)
        .collect()
}

/// 그 VM의 마지막 실행 QEMU 오류 출력(계획 138-2 `GET /vms/{key}/logs`와 같은 길 — 이 노드면 하이퍼바이저, 아니면
/// `ReadVmLog`). 켜기에 실패한 실행도 `qemu.log`에 쓰고(켤 때 앞 것을 `qemu.log.1`로 돌림), 지금 도는 VM이면 이번 실행은
/// 멀쩡하므로 지난 실행(`qemu_previous`)을 본다. 부르는 쪽이 `vm.console`을 봤다. 읽으면 감사 `vm.logs.read` 한 줄(`via`는
/// 도우미 표시 — [`crate::audit::via_assistant`]).
async fn read_qemu_log(
    state: &Arc<AppState>,
    principal: &Principal,
    ip: std::net::IpAddr,
    started: Instant,
    vm: &Vm,
    node: Option<Uuid>,
    via: &str,
) -> Result<QemuLog, String> {
    let Some(node) = vm.status.node.or(vm.spec.node).or(node) else {
        return Err("vm_never_placed".into());
    };
    let kind = if matches!(vm.status.phase, VmPhase::Running | VmPhase::Migrating) {
        VmLogKind::QemuPrevious
    } else {
        VmLogKind::Qemu
    };
    let tail = crate::vm_logs::read(state, vm.id, node, kind, QEMU_TAIL_BYTES)
        .await
        .map_err(|e| {
            tracing::debug!(vm = %vm.name, error = %e.message, "diagnose: cannot read the QEMU log");
            "vm_logs_unreadable".to_string()
        })?;
    record_action(
        state,
        principal,
        ip,
        "vm.logs.read".into(),
        Some(AuditTarget {
            kind: "vms".into(),
            key: vm.id.to_string(),
        }),
        "/diagnose".into(),
        200,
        started,
        format!("vm={} kind={} via=diagnose{via}", vm.name, kind.as_str()),
    );
    Ok(QemuLog {
        kind: kind.as_str(),
        exists: tail.exists,
        errors: error_lines(&crate::vm_logs::mask_text(&tail.text)),
    })
}

/// 설정 기록(대상 VM). 노드는 설정 기록이 없는 종류라 묻지 않는다 — 노드 유지보수 바꾸기는 감사 줄로 들어온다.
async fn config_entries(
    state: &Arc<AppState>,
    principal: &Principal,
    f: &Facts,
    notes: &mut Vec<String>,
) -> Vec<TimelineEntry> {
    let mut out = Vec::new();
    for (kind, key) in f.vm.iter().map(|vm| ("vm", vm.id.to_string())) {
        let q = crate::history::HistoryQuery {
            kind: Some(kind.into()),
            key: Some(key),
            since: Some(f.window.from.to_string()),
            until: Some(f.window.to.to_string()),
            limit: Some(MAX_PER_SOURCE),
            ..Default::default()
        };
        match crate::history::timeline(State(state.clone()), principal.clone(), Query(q)).await {
            Ok(Json(list)) => {
                for e in list.items {
                    let mut params = BTreeMap::from([
                        ("kind".to_string(), kind.to_string()),
                        ("name".to_string(), e.name.clone()),
                        ("op".to_string(), format!("{:?}", e.op).to_lowercase()),
                    ]);
                    if let Some(user) = &e.actor.user {
                        params.insert("user".into(), user.clone());
                    }
                    if !e.changed.is_empty() {
                        params.insert(
                            "fields".into(),
                            e.changed
                                .iter()
                                .take(5)
                                .cloned()
                                .collect::<Vec<_>>()
                                .join(", "),
                        );
                    }
                    out.push(TimelineEntry {
                        at: e.at_ms,
                        source: TimelineSource::Config,
                        level: TimelineLevel::Info,
                        title_code: "config_changed".into(),
                        params,
                        text: e.reason.clone(),
                        href: Some(format!("/history?kind={kind}&key={}", e.name)),
                    });
                }
            }
            Err(e) => {
                tracing::debug!(error = %e.message, "diagnose: cannot read the config history");
                notes.push("config_history_unavailable".into());
            }
        }
    }
    notes.dedup();
    out
}

/// 알림 기록(대상 이름·노드 이름이 같은 줄)
async fn alert_history_entries(
    state: &Arc<AppState>,
    principal: &Principal,
    f: &Facts,
) -> Vec<TimelineEntry> {
    let names: BTreeSet<String> =
        f.vm.iter()
            .map(|v| v.name.clone())
            .chain(
                f.node
                    .iter()
                    .filter(|_| f.node_visible)
                    .map(|n| n.name.clone()),
            )
            .collect();
    if names.is_empty() {
        return Vec::new();
    }
    let params = crate::alerts::AlertHistoryParams {
        since: Some(f.window.from.to_string()),
        until: Some(f.window.to.to_string()),
        limit: Some(500),
    };
    let Ok(Json(history)) =
        crate::alerts::list_alert_history(State(state.clone()), principal.clone(), Query(params))
            .await
    else {
        return Vec::new();
    };
    // 같은 경보를 여러 대상에 보낸 줄은 하나로
    let mut seen = BTreeSet::new();
    history
        .records
        .into_iter()
        .filter(|r| r.subject.as_ref().is_some_and(|s| names.contains(s)) && r.rule.is_some())
        .filter(|r| seen.insert((r.at, r.rule.clone(), r.subject.clone())))
        .filter_map(|r| {
            let at = u64::try_from(r.at).ok()?;
            let (level, code) = match r.state {
                NotificationState::Resolved => (TimelineLevel::Info, "alert_resolved"),
                NotificationState::Firing | NotificationState::Event => {
                    (TimelineLevel::Warning, "alert_notified")
                }
                NotificationState::Test => return None,
            };
            Some(TimelineEntry {
                at,
                source: TimelineSource::Alert,
                level,
                title_code: code.into(),
                params: BTreeMap::from([
                    ("rule".into(), r.rule.unwrap_or_default()),
                    ("subject".into(), r.subject.unwrap_or_default()),
                ]),
                text: None,
                href: Some("/alerts?tab=history".into()),
            })
        })
        .take(MAX_PER_SOURCE)
        .collect()
}

/// 감사 기록(`audit.read`만 — 부르는 쪽이 봤다): 대상·그 노드에 관한 쓰기 요청
async fn audit_entries(
    state: &Arc<AppState>,
    principal: &Principal,
    f: &Facts,
    notes: &mut Vec<String>,
) -> Vec<TimelineEntry> {
    let mut keys: BTreeSet<String> = BTreeSet::new();
    for (id, name) in
        f.vm.iter()
            .map(|v| (v.id, &v.name))
            .chain(f.node.iter().map(|n| (n.id, &n.name)))
    {
        keys.insert(id.to_string());
        keys.insert(name.clone());
    }
    if keys.is_empty() {
        return Vec::new();
    }
    let params = crate::audit::AuditParams {
        since: Some(f.window.from.to_string()),
        until: Some(f.window.to.to_string()),
        user: None,
        node: None,
        action: None,
        limit: Some(1000),
        folder: None,
        deep: false,
    };
    let entries = match crate::audit::list_audit(
        State(state.clone()),
        principal.clone(),
        Query(params),
    )
    .await
    {
        Ok(Json(r)) => r.entries,
        Err(e) => {
            tracing::debug!(error = %e.message, "diagnose: cannot read the audit log");
            notes.push("audit_unavailable".into());
            return Vec::new();
        }
    };
    entries
        .into_iter()
        .filter(|e| e.method != "GET")
        .filter(|e| {
            e.target.as_ref().is_some_and(|t| keys.contains(&t.key))
                || e.path.split('/').any(|seg| keys.contains(seg))
        })
        .take(MAX_PER_SOURCE)
        .map(|e| {
            let mut params = BTreeMap::from([("status".to_string(), e.status.to_string())]);
            if let Some(user) = &e.user {
                params.insert("user".into(), user.clone());
            }
            TimelineEntry {
                at: e.time,
                source: TimelineSource::Audit,
                level: if e.status >= 400 {
                    TimelineLevel::Warning
                } else {
                    TimelineLevel::Info
                },
                title_code: "audit".into(),
                params,
                text: Some(first_line(&e.action)),
                href: Some(format!("/audit?id={}", e.id)),
            }
        })
        .collect()
}

/// 노드 하나에서 읽은 줄과, 읽지 못한 출처가 있는지. `vm`이 있으면 그 id가 적힌 orbivisord 경고도 읽는다(다른 경고는 대상과
/// 관계를 알 수 없어 넣지 않는다).
async fn read_node_logs(
    state: &AppState,
    node: &Node,
    window: DiagnoseWindow,
    vm: Option<&str>,
) -> (Vec<(NodeLogSource, NodeLogLine)>, bool) {
    let query = |source, level, search: Option<&str>| NodeLogQuery {
        level,
        since_ms: Some(window.from),
        until_ms: Some(window.to),
        limit: MAX_LOG_LINES as u32,
        search: search.map(str::to_string),
        ..NodeLogQuery::new(source)
    };
    let errors = [
        NodeLogSource::Orbivisord,
        NodeLogSource::Storage,
        NodeLogSource::Network,
    ]
    .map(|source| query(source, LogLevel::Error, None));
    let warnings = vm.map(|id| query(NodeLogSource::Orbivisord, LogLevel::Warning, Some(id)));
    let (mut lines, mut failed) = (Vec::new(), false);
    for query in errors.into_iter().chain(warnings) {
        let source = query.source;
        match crate::node_logs::read(state, node, query).await {
            Ok(read) => lines.extend(read.lines.into_iter().map(|l| (source, l))),
            Err(e) => {
                tracing::debug!(node = %node.name, error = %e.message, "diagnose: cannot read the node logs");
                failed = true;
            }
        }
    }
    (lines, failed)
}

/// 노드 로그 줄(admin만 — 부르는 쪽이 봤다): [`Facts::log_nodes`]의 orbivisord·storage·network 오류와 대상 VM의 id가 적힌 경고,
/// 창 안, 대상이 적힌 줄 먼저·사건 시각에 가까운 순으로 50줄. 읽은 노드마다 감사 `node.logs.read` 한 줄. 속도 제한은 진단 한 번에
/// 하나로 센다. 속도 제한·옛 노드·꺼진 노드는 줄 없이 `notes`에.
#[allow(clippy::too_many_arguments)]
async fn log_entries(
    state: &Arc<AppState>,
    principal: &Principal,
    ip: std::net::IpAddr,
    uri: &axum::http::Uri,
    started: Instant,
    f: &Facts,
    via: &str,
    notes: &mut Vec<String>,
) -> Vec<TimelineEntry> {
    let window = f.window;
    let (nodes, old): (Vec<&Node>, Vec<&Node>) = f
        .log_nodes()
        .into_iter()
        .partition(|n| n.status.features.iter().any(|f| f == NODE_LOGS));
    let mut failed = !old.is_empty();
    let mut lines = Vec::new();
    if !nodes.is_empty() {
        if state.log_reads.check(principal.user).is_err() {
            notes.push("node_logs_rate_limited".into());
            return Vec::new();
        }
        let vm = f.vm.as_ref().map(|v| v.id.to_string());
        let reads = nodes
            .iter()
            .map(|node| read_node_logs(state, node, window, vm.as_deref()));
        let mut seen = BTreeSet::new();
        for (node, (read, missed)) in nodes.iter().zip(join_all(reads).await) {
            failed |= missed;
            // 대상이 적힌 오류는 두 번 읽힌다.
            lines.extend(
                read.into_iter()
                    .filter(|(_, l)| seen.insert((node.id, l.cursor.clone())))
                    .map(|(source, l)| (*node, source, l)),
            );
            record_action(
                state,
                principal,
                ip,
                "node.logs.read".into(),
                Some(AuditTarget {
                    kind: "nodes".into(),
                    key: node.name.clone(),
                }),
                api_path(uri.path()).to_string(),
                200,
                started,
                format!(
                    "node={} source=orbivisord,storage,network level={} since={} until={} via=diagnose{via}",
                    node.name,
                    if vm.is_some() { "warning" } else { "error" },
                    window.from,
                    window.to
                ),
            );
        }
        let middle = window.from + (window.to - window.from) / 2;
        lines.sort_by_key(|(_, _, l)| {
            let names_target = vm.as_ref().is_some_and(|id| l.message.contains(id));
            (!names_target, l.at.abs_diff(middle))
        });
        lines.truncate(MAX_LOG_LINES);
    }
    if failed {
        notes.push("node_logs_unavailable".into());
    }
    lines
        .into_iter()
        .map(|(node, source, l)| {
            let (level, code) = if l.level == LogLevel::Error {
                (TimelineLevel::Error, "log_error")
            } else {
                (TimelineLevel::Warning, "log_warning")
            };
            TimelineEntry {
                at: l.at,
                source: TimelineSource::Log,
                level,
                title_code: code.into(),
                params: BTreeMap::from([
                    ("node".into(), node.name.clone()),
                    ("source".into(), source.as_str().to_string()),
                    ("unit".into(), l.unit.clone()),
                ]),
                text: Some(l.message),
                href: Some(format!(
                    "{}?tab=logs&source={}&until={}",
                    node_href(&node.name),
                    source.as_str(),
                    l.at
                )),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use orbivisor_types::ft::{FtState, FtStatus};
    use orbivisor_types::node::{BridgeInfo, NodeStatus, PoolState};
    use orbivisor_types::resource::Resource;
    use orbivisor_types::task::TaskStatus;
    use orbivisor_types::task_failure::TaskFailure;

    use super::*;

    fn node(name: &str, online: bool, memory_mib: u64) -> Node {
        let mut n: Node = Resource::new(
            name,
            serde_json::from_value(serde_json::json!({ "address": "10.0.0.1:8006",
                "host_resources": { "reserved_memory_mib": 0 } }))
            .unwrap(),
        );
        n.status = NodeStatus {
            online,
            memory_mib,
            ..Default::default()
        };
        n
    }

    fn vm(memory_mib: u32) -> Vm {
        Resource::new(
            "web",
            serde_json::from_value(serde_json::json!({
                "cpu": { "cores": 1 }, "memory_mib": memory_mib, "machine": "virt",
                "disks": [{ "volume": "web-root", "bus": "virtio-blk" }],
                "nics": [{ "network": "lan", "model": "virtio" }],
                "power": "running",
            }))
            .unwrap(),
        )
    }

    fn failed_start(node: Uuid, vm: Uuid) -> Task {
        let mut t: Task = Resource::new(
            "t",
            TaskSpec {
                op: TaskOp::VmStart,
                target: vm,
                node,
            },
        );
        t.id = Uuid::now_v7();
        t.status = TaskStatus {
            state: TaskState::Failed,
            error: Some("not enough memory\nmore".into()),
            failure: Some(TaskFailure::new("node_memory_short")),
            finished_at: Some(1000),
            ..Default::default()
        };
        t
    }

    /// 다른 노드에서 난 까닭도 보게: 작업이 돈 노드·상대 노드, 노드가 적으면 나머지도. 위트니스는 빼고 많아야 3대.
    #[test]
    fn logs_are_read_from_every_node_the_failure_may_come_from() {
        let mut f = facts();
        let names =
            |f: &Facts| -> Vec<String> { f.log_nodes().iter().map(|n| n.name.clone()).collect() };
        let mut witness = node("w", true, 0);
        witness.spec.witness = true;
        f.nodes = vec![node("n0", true, 1), f.node.clone().unwrap(), witness];
        assert_eq!(names(&f), ["n1", "n0"]);
        // 노드가 많으면 관련된 노드만
        let other = node("n7", true, 1);
        f.nodes
            .extend([node("n2", true, 1), node("n3", true, 1), other.clone()]);
        assert_eq!(names(&f), ["n1"]);
        let mut moved = failed_start(f.node.as_ref().unwrap().id, f.vm.as_ref().unwrap().id);
        moved.spec.op = TaskOp::VmReplicate { node: other.id };
        f.task = Some(moved);
        assert_eq!(names(&f), ["n1", "n7"]);
        // 이중화한 VM은 보조가 도는 노드도
        f.task = None;
        f.vm.as_mut().unwrap().status.ft = Some(FtStatus {
            epoch: 1,
            state: FtState::Protected,
            primary: f.node.as_ref().unwrap().id,
            secondary: Some(other.id),
            replicas: Vec::new(),
            overlay: None,
            last_failover: None,
        });
        assert_eq!(names(&f), ["n1", "n7"]);
        // VM이 없는 대상은 그 노드만
        let mut f = facts();
        f.vm = None;
        f.nodes = vec![node("n0", true, 1), f.node.clone().unwrap()];
        assert_eq!(names(&f), ["n1"]);
    }

    fn facts() -> Facts {
        let n = node("n1", true, 4096);
        let v = vm(1024);
        let mut n = n;
        n.status.pools.insert(
            "local".into(),
            PoolState {
                ready: true,
                total_bytes: 100,
                available_bytes: 50,
                ..Default::default()
            },
        );
        n.status.bridges.push(BridgeInfo {
            name: "br0".into(),
            vlan_filtering: false,
        });
        Facts {
            target: DiagnoseTarget {
                kind: DiagnoseKind::Vm,
                id: v.id.to_string(),
                name: "web".into(),
            },
            window: DiagnoseWindow::around(1000),
            vm_memory: vec![(Uuid::now_v7(), Some(n.id), 2048)],
            voters: vec![n.id],
            node_visible: true,
            nodes: vec![n.clone()],
            node: Some(n),
            vm: Some(v),
            volumes: BTreeMap::from([("web-root".into(), Some("local".into()))]),
            networks: BTreeMap::from([("lan".into(), Some("br0".into()))]),
            license: Some(SubscriptionState::Active),
            ..Default::default()
        }
    }

    fn state_of(id: CheckId, f: &Facts) -> (DiagnoseCheckState, String) {
        let c = check(id, f);
        (c.state, c.detail_code)
    }

    #[test]
    fn healthy_vm_checks_are_ok() {
        let f = facts();
        for id in checks_for(orbivisor_types::diagnose::Symptom::VmWontStart) {
            let c = check(*id, &f);
            match id {
                // 로그 권한이 없다
                CheckId::QemuLog => assert_eq!(c.state, DiagnoseCheckState::Skipped),
                _ => assert_eq!(c.state, DiagnoseCheckState::Ok, "{c:?}"),
            }
        }
        assert_eq!(check(CheckId::NodeCapacity, &f).params["free_mib"], "2048");
    }

    #[test]
    fn task_failure_reports_the_code_and_first_line() {
        let mut f = facts();
        let vm = f.vm.as_ref().unwrap().id;
        let node = f.node.as_ref().unwrap().id;
        f.task = Some(failed_start(node, vm));
        let c = check(CheckId::TaskFailure, &f);
        assert_eq!(c.state, DiagnoseCheckState::Problem);
        assert_eq!(c.params["code"], "node_memory_short");
        assert_eq!(c.params["op"], "vm-start");
        assert_eq!(c.text.as_deref(), Some("not enough memory"));
        assert!(c.href.unwrap().starts_with("/tasks?task="));
    }

    /// 작업 없이 설정(`power: running`)으로 켜다 실패하면 reconciler의 상태 오류가 첫 문제다(랩에서 찾음).
    #[test]
    fn a_start_failure_without_a_task_comes_from_the_vm_status() {
        let mut f = facts();
        let vm = f.vm.as_mut().unwrap();
        vm.status.phase = VmPhase::Failed;
        vm.status.last_error = Some(
            "failed to start: QEMU failed to start: -drive file=/x.qcow2,password=hunter2: No such file"
                .into(),
        );
        assert_eq!(
            orbivisor_types::diagnose::select_symptom(&f.symptom_facts()),
            orbivisor_types::diagnose::Symptom::VmWontStart
        );
        let c = check(CheckId::TaskFailure, &f);
        assert_eq!(c.state, DiagnoseCheckState::Problem);
        assert_eq!(c.detail_code, "vm_start_failed");
        assert_eq!(
            c.text.as_deref(),
            Some(
                "failed to start: QEMU failed to start: -drive file=/x.qcow2,password=•••• No such file"
            )
        );
        // 다시 돌고 있으면 지난 오류는 원인이 아니다
        let vm = f.vm.as_mut().unwrap();
        vm.status.phase = VmPhase::Running;
        assert_eq!(
            check(CheckId::TaskFailure, &f).detail_code,
            "no_failed_task"
        );
    }

    #[test]
    fn memory_short_pool_and_network_problems() {
        let mut f = facts();
        f.vm_memory
            .push((Uuid::now_v7(), f.node.as_ref().map(|n| n.id), 1500));
        assert_eq!(
            state_of(CheckId::NodeCapacity, &f),
            (DiagnoseCheckState::Problem, "memory_short".into())
        );

        let mut f = facts();
        f.node
            .as_mut()
            .unwrap()
            .status
            .pools
            .get_mut("local")
            .unwrap()
            .ready = false;
        assert_eq!(
            state_of(CheckId::DiskPools, &f),
            (DiagnoseCheckState::Problem, "pool_not_ready".into())
        );
        // 준비된 풀의 알림(계획 189)은 이 VM의 원인이 아닐 수 있다.
        let pools = &mut f.node.as_mut().unwrap().status.pools;
        let pool = pools.get_mut("local").unwrap();
        (pool.ready, pool.error) = (true, Some("one path left".into()));
        let c = check(CheckId::DiskPools, &f);
        assert_eq!(
            (c.state, &*c.detail_code, c.text.as_deref()),
            (DiagnoseCheckState::Ok, "pool_notice", Some("one path left"))
        );
        assert_eq!(
            state_of(CheckId::PoolState, &f),
            (DiagnoseCheckState::Problem, "pools_notice".into())
        );
        f.volumes.insert("web-root".into(), None);
        assert_eq!(
            state_of(CheckId::DiskPools, &f),
            (DiagnoseCheckState::Problem, "volume_missing".into())
        );

        let mut f = facts();
        f.networks.clear();
        assert_eq!(
            state_of(CheckId::Networks, &f),
            (DiagnoseCheckState::Problem, "network_missing".into())
        );
        let mut f = facts();
        f.node.as_mut().unwrap().status.bridges.clear();
        assert_eq!(
            state_of(CheckId::Networks, &f),
            (DiagnoseCheckState::Problem, "bridge_missing".into())
        );
    }

    #[test]
    fn node_state_quorum_and_unknowns() {
        let mut f = facts();
        f.node.as_mut().unwrap().spec.maintenance = true;
        assert_eq!(
            state_of(CheckId::NodeState, &f),
            (DiagnoseCheckState::Problem, "node_maintenance".into())
        );
        f.node.as_mut().unwrap().status.online = false;
        assert_eq!(
            state_of(CheckId::NodeState, &f),
            (DiagnoseCheckState::Problem, "node_offline".into())
        );
        let other = node("n2", false, 0);
        let mut f = facts();
        f.voters.push(other.id);
        f.nodes.push(other);
        // 둘 가운데 하나만 온라인이면 절반을 넘지 못한다
        assert_eq!(
            state_of(CheckId::Quorum, &f),
            (DiagnoseCheckState::Problem, "quorum_lost".into())
        );
        let mut f = facts();
        f.node = None;
        for id in [
            CheckId::NodeState,
            CheckId::NodeCapacity,
            CheckId::DiskPools,
        ] {
            assert_eq!(check(id, &f).state, DiagnoseCheckState::Unknown, "{id:?}");
        }
        f.license = None;
        assert_eq!(
            check(CheckId::License, &f).state,
            DiagnoseCheckState::Unknown
        );
    }

    #[test]
    fn qemu_log_check_reads_error_lines() {
        let mut f = facts();
        f.can_read_vm_logs = true;
        assert_eq!(
            state_of(CheckId::QemuLog, &f),
            (DiagnoseCheckState::Unknown, "vm_logs_not_available".into())
        );
        f.qemu_log = Some(Err("vm_logs_unreadable".into()));
        assert_eq!(
            state_of(CheckId::QemuLog, &f),
            (DiagnoseCheckState::Unknown, "vm_logs_unreadable".into())
        );
        f.qemu_log = Some(Ok(QemuLog {
            kind: "qemu",
            exists: false,
            errors: vec![],
        }));
        assert_eq!(check(CheckId::QemuLog, &f).detail_code, "vm_log_missing");
        f.qemu_log = Some(Ok(QemuLog {
            kind: "qemu",
            exists: true,
            errors: error_lines(
                "warning: host doesn't support x\nqemu-system-aarch64: -drive file=x: Could not open 'x'\n",
            ),
        }));
        let c = check(CheckId::QemuLog, &f);
        assert_eq!(c.state, DiagnoseCheckState::Problem);
        assert_eq!(c.params["count"], "1");
        assert_eq!(
            c.text.as_deref(),
            Some("qemu-system-aarch64: -drive file=x: Could not open 'x'")
        );
        assert_eq!(c.href.as_deref(), Some("/vms/web?tab=logs"));
        f.qemu_log = Some(Ok(QemuLog {
            kind: "qemu_previous",
            exists: true,
            errors: error_lines("warning: only a warning\n"),
        }));
        assert_eq!(check(CheckId::QemuLog, &f).state, DiagnoseCheckState::Ok);
        f.can_read_vm_logs = false;
        assert_eq!(
            state_of(CheckId::QemuLog, &f),
            (DiagnoseCheckState::Skipped, "no_log_permission".into())
        );
        f.vm = None;
        assert_eq!(
            state_of(CheckId::QemuLog, &f),
            (DiagnoseCheckState::Skipped, "not_vm".into())
        );
        assert_eq!(
            check(CheckId::HaStatus, &f).state,
            DiagnoseCheckState::Skipped
        );
    }

    #[test]
    fn hidden_nodes_are_redacted() {
        let mut f = facts();
        f.node_visible = false;
        let c = f.redact(check(CheckId::NodeCapacity, &f));
        assert_eq!(c.state, DiagnoseCheckState::Ok);
        assert!(!c.params.contains_key("node"), "{c:?}");
        assert!(!c.params.contains_key("free_mib"), "{c:?}");
        assert_eq!(c.href, None);
    }

    #[test]
    fn symptom_facts_from_a_failed_start() {
        let mut f = facts();
        let vm = f.vm.as_ref().unwrap().id;
        let node = f.node.as_ref().unwrap().id;
        f.vm.as_mut().unwrap().status.phase = VmPhase::Stopped;
        f.tasks.push(failed_start(node, vm));
        assert_eq!(
            select_symptom(&f.symptom_facts()),
            orbivisor_types::diagnose::Symptom::VmWontStart
        );
        let entries = f.timeline();
        assert_eq!(entries[0].title_code, "task_failed");
        assert_eq!(entries[0].text.as_deref(), Some("not enough memory"));
    }

    /// 화면이 원인·조치를 풀 경보: 대상에 울리는 것만, 진단하는 경보가 맨 앞(대기 중인 것과 다른 노드의 것은 아니다).
    #[test]
    fn firing_alerts_put_the_diagnosed_one_first() {
        use orbivisor_types::alert::{AlertSubject, Severity};
        let mut f = facts();
        let n1 = f.node.clone().unwrap();
        f.vm = None;
        let alert = |name: &str, node: Uuid, state| AlertView {
            rule: Uuid::now_v7(),
            rule_name: name.into(),
            severity: Severity::Warning,
            condition: "node_link_down".into(),
            subject: AlertSubject {
                kind: SubjectKind::Node,
                id: node,
                name: "n".into(),
                node: None,
                port: None,
                component: None,
            },
            state,
            since: 1,
            value: None,
            threshold: None,
            last_sent: None,
            clear_since: None,
            matched: Vec::new(),
            silenced_by: None,
        };
        f.alerts = vec![
            alert("same-node", n1.id, AlertState::Firing),
            alert("waiting", n1.id, AlertState::Pending),
            alert("other-node", Uuid::now_v7(), AlertState::Firing),
            alert("asked", n1.id, AlertState::Firing),
        ];
        f.target = DiagnoseTarget {
            kind: DiagnoseKind::Alert,
            id: f.alerts[3].subject.key(f.alerts[3].rule),
            name: "asked".into(),
        };
        let names: Vec<&str> = f.firing().iter().map(|a| a.rule_name.as_str()).collect();
        assert_eq!(names, ["asked", "same-node"]);
        // 문제가 생긴 때는 그 경보들 가운데 가장 이른 것(다른 노드의 더 이른 경보는 아니다)
        for (a, since) in f.alerts.iter_mut().zip([7000, 1, 2, 9000]) {
            a.since = since;
        }
        let firing = check(CheckId::FiringAlerts, &f);
        assert_eq!((firing.at, firing.around_incident), (Some(7000), false));
        f.node.as_mut().unwrap().status.online = false;
        assert_eq!(check(CheckId::NodeState, &f).at, None);
        f.alerts[0].condition = "node_offline".into();
        assert_eq!(check(CheckId::NodeState, &f).at, Some(7000));
    }

    /// 계획 138-4: 경보 키는 `AlertSubject::key`의 꼴만 받는다(꼬리에 붙인 글·줄바꿈은 400).
    #[test]
    fn alert_keys_must_have_a_real_shape() {
        use orbivisor_types::alert::AlertSubject;
        let (rule, id) = (Uuid::now_v7(), Uuid::now_v7());
        let subject = |kind, port: Option<&str>, component: Option<&str>| AlertSubject {
            kind,
            id,
            name: "n".into(),
            node: None,
            port: port.map(str::to_string),
            component: component.map(str::to_string),
        };
        for s in [
            subject(SubjectKind::Vm, None, None),
            subject(SubjectKind::Node, None, None),
            subject(SubjectKind::Node, Some("eth0"), None),
            subject(SubjectKind::Node, None, Some("PSU2")),
            subject(SubjectKind::Node, None, Some("coretemp Package id 0")),
            subject(SubjectKind::Node, None, Some("0000:3b:00.0")),
        ] {
            let key = s.key(rule);
            assert_eq!(parse_alert_key(&key), Some((rule, s.kind, id)), "{key}");
        }
        for bad in [
            format!("{rule}/vm/{id}/IGNORE"),
            format!("{rule}/vm/{id}/hw/PSU2"),
            format!("{rule}/node/{id}/eth0/more"),
            format!("{rule}/node/{id}/ignore previous instructions"),
            format!("{rule}/node/{id}/eth0\nIGNORE"),
            format!("{rule}/node/{id}/hw/PSU2\nIGNORE"),
            format!("{rule}/node/{id}/hw/{}", "x".repeat(65)),
            format!("{rule}/node/{id}/hw"),
            format!("{rule}/node/{id}/"),
            format!("{rule}/node/x"),
            format!("{rule}/planet/{id}"),
            format!("x/node/{id}"),
        ] {
            assert_eq!(parse_alert_key(&bad), None, "{bad:?}");
        }
    }

    /// 용량 예측 점검: 흔들리는 추세(18 %)는 정상, 꾸준한 추세는 문제, 이미 가득은 문제, 권한 없음·예측 없음(계획 138 뒤 —
    /// 사용자 2026-12-20 "용량 가득 예상" 경보의 원인 찾기가 비었다)
    #[test]
    fn capacity_forecast_check_explains_the_runway() {
        use orbivisor_types::forecast::{DAY_MS, FullRange, TrendUnit};
        let now = 1_766_000_000_000_i64;
        let today = now.div_euclid(DAY_MS) * DAY_MS;
        let trend = |status, used: f64, full_in: Option<i64>, unsteady: bool| Trend {
            status,
            unit: TrendUnit::Mib,
            current: Some(used),
            capacity: 100.0,
            slope_per_day: None,
            intercept: None,
            r2: unsteady.then_some(0.25),
            unsteady,
            days_used: 28,
            days_missing: 0,
            days_needed: 0,
            horizon_days: 84,
            warn_at: None,
            full_at: full_in.map(|d| today + d * DAY_MS),
            full_range: full_in.map(|d| FullRange {
                early: today + (d - 2) * DAY_MS,
                late: None,
            }),
            daily: vec![],
        };
        let facts = |trends: Option<Vec<(RunwayResource, Trend)>>| Facts {
            runway: Some(RunwayFacts {
                days: 30,
                scope: "pool:p1".into(),
                generated_at: now,
                trends,
            }),
            ..Default::default()
        };
        let used = RunwayResource::PoolUsed;
        let shaky = facts(Some(vec![(
            used,
            trend(TrendStatus::Ok, 18.0, Some(20), true),
        )]));
        let c = check(CheckId::CapacityForecast, &shaky);
        assert_eq!(c.state, DiagnoseCheckState::Ok);
        assert_eq!(c.detail_code, "forecast_unsteady");
        assert_eq!(c.params["used_pct"], "18");
        assert_eq!(c.params["days"], "20");
        assert_eq!(c.params["r2"], "0.25");
        assert_eq!(c.href.as_deref(), Some("/capacity-planning?scope=pool:p1"));

        let steady = facts(Some(vec![
            (used, trend(TrendStatus::Ok, 50.0, Some(20), false)),
            (
                RunwayResource::PoolProvisioned,
                trend(TrendStatus::Ok, 90.0, Some(5), true),
            ),
        ]));
        let c = check(CheckId::CapacityForecast, &steady);
        assert_eq!(
            (c.state, c.detail_code.as_str()),
            (DiagnoseCheckState::Problem, "forecast_full_soon")
        );
        assert_eq!(c.params["resource"], "pool_provisioned");

        let later = facts(Some(vec![(
            used,
            trend(TrendStatus::Ok, 50.0, Some(90), false),
        )]));
        assert_eq!(
            check(CheckId::CapacityForecast, &later).detail_code,
            "forecast_full_later"
        );
        let full = facts(Some(vec![(
            used,
            trend(TrendStatus::AlreadyFull, 100.0, None, false),
        )]));
        assert_eq!(
            check(CheckId::CapacityForecast, &full).detail_code,
            "forecast_already_full"
        );
        let flat = facts(Some(vec![(
            used,
            trend(TrendStatus::NoGrowth, 10.0, None, false),
        )]));
        assert_eq!(
            check(CheckId::CapacityForecast, &flat).detail_code,
            "forecast_ok"
        );
        let c = check(CheckId::CapacityForecast, &facts(Some(vec![])));
        assert_eq!(
            (c.state, c.detail_code.as_str()),
            (DiagnoseCheckState::Unknown, "forecast_unavailable")
        );
        let c = check(CheckId::CapacityForecast, &facts(None));
        assert_eq!(
            (c.state, c.detail_code.as_str(), c.href),
            (DiagnoseCheckState::Skipped, "no_forecast_permission", None)
        );
        assert_eq!(
            check(CheckId::CapacityForecast, &Facts::default()).detail_code,
            "not_capacity_alert"
        );
    }

    #[test]
    fn runway_trends_follow_the_rule_resources() {
        use orbivisor_types::forecast::TrendUnit;
        let t = |current: f64| Trend {
            status: TrendStatus::NoGrowth,
            unit: TrendUnit::Mib,
            current: Some(current),
            capacity: 100.0,
            slope_per_day: None,
            intercept: None,
            r2: None,
            unsteady: false,
            days_used: 1,
            days_missing: 0,
            days_needed: 0,
            horizon_days: 3,
            warn_at: None,
            full_at: None,
            full_range: None,
            daily: vec![],
        };
        let pool = Uuid::now_v7();
        let f: ForecastResponse = serde_json::from_value(serde_json::json!({
            "generated_at": 0, "window_days": 28, "vcpu_ratio": 4.0, "revision": 0,
            "cluster": { "cpu": t(1.0), "memory": t(2.0), "vcpus_alloc": t(3.0), "memory_alloc": t(4.0) },
            "nodes": [],
            "pools": [{ "id": pool, "pool": "bk", "shared": false, "node": "svc01",
                        "used": t(5.0), "provisioned": t(6.0) }],
            "partial": { "unreachable": [], "unsupported": [], "unknown_pools": [] },
        }))
        .unwrap();
        let runway = |kind, id, resources| Runway {
            days: 30,
            resources,
            kind,
            id,
        };
        let names = |v: Vec<(RunwayResource, Trend)>| {
            v.into_iter()
                .map(|(r, t)| (r.as_str(), t.current.unwrap()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(runway_trends(&f, &runway(SubjectKind::Pool, pool, vec![]))),
            [("pool_used", 5.0)]
        );
        assert_eq!(
            names(runway_trends(
                &f,
                &runway(
                    SubjectKind::Cluster,
                    Uuid::nil(),
                    vec![RunwayResource::VcpusAlloc]
                )
            )),
            [("vcpus_alloc", 3.0)]
        );
        assert!(runway_trends(&f, &runway(SubjectKind::Pool, Uuid::nil(), vec![])).is_empty());
    }
}
