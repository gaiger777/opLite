//! 경보 엔진(설계 §8): 모든 노드(위트니스 제외)에서 돈다. `tick`(5초)마다 상태 규칙을 보고, `Cluster::watch`로 끝난
//! Task를 받는다.
//!
//! - **노드 경보**(지표·`VmFailed`·로컬 풀 `PoolUsage`·`TaskFailed`·`HaRecovery`)는 그 일이 일어난 노드가 평가하고 상태를
//!   노드 장부(`alerts/state.json`)에 둔다. 공유 풀은 그 풀이 `ready`인 온라인 노드 가운데 id가 가장 작은 노드가 본다.
//!   Raft에 쓰지 않는다.
//! - **리더 경보**(`NodeOffline`·`BackupJobFailed`, 계획 67의 SDN 조건 여덟, 계획 75의 링크 조건 둘)는 리더가 평가하고
//!   상태를 `AlertRule.status`(Raft)에 둔다. 계획 76의 DR 조건 둘(`dr_rpo_exceeded` — 복구 계획의 `status.protection`,
//!   `dr_run_failed` — 끝난 DR 실행)도 리더 경보다. 상태를 먼저 쓰고 쓰기가 된 뒤에만 보내므로 리더가 바뀌어도 다시 보내지
//!   않는다. SDN 조건은 [`orbivisor_types::alert::sdn::evaluate`]가 Raft와 리더 OvnSync의 관찰(같은 프로세스의 메모리)로 본다.
//!
//! 단계는 [`orbivisor_types::alert::advance`]다: pending → firing(알림) → `repeat_secs`마다 다시 → 거짓인 채 60초 → 해제(알림).
//! 노드 장부도 파일에 먼저 쓰고 보내므로 opld를 다시 시작해도 같은 알림을 다시 보내지 않는다.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::types::NodeId;
use orbivisor_cluster::watch::{Watch, WatchError, WatchEvent};
use orbivisor_cluster::{Cluster, Typed};
use orbivisor_types::alert::hw;
use orbivisor_types::alert::sdn::{SdnFinding, SdnInputs, SdnObservations};
use orbivisor_types::alert::silence::{AlertSilence, AlertSilenceSpec, silenced_by};
use orbivisor_types::alert::tree::Match;
use orbivisor_types::alert::{
    ActiveAlert, AlertCondition, AlertRule, AlertRuleSpec, AlertRuleStatus, AlertState,
    AlertSubject, Evaluator, HaAlertLevel, Notice, NotificationState, Observation,
    RESOLVE_AFTER_MS, RunwayResource, SubjectKind, advance,
};
use orbivisor_types::backup::{BackupSpec, VerifyState};
use orbivisor_types::backup_job::{BackupJob, BackupJobSpec};
use orbivisor_types::backup_store::BackupStoreSpec;
use orbivisor_types::clock::{Clock, SystemClock};
use orbivisor_types::cluster::ClusterSpec;
use orbivisor_types::dr::{
    self as dr, DrPhase, DrRun, DrRunKind, DrRunSpec, DrRunState, RecoveryPlanSpec,
};
use orbivisor_types::forecast::ForecastResponse;
use orbivisor_types::load_balancer::LoadBalancerSpec;
use orbivisor_types::metrics::{LbProxyTraffic, MetricsQuery, MetricsScope, NodeSample, VmSample};
use orbivisor_types::network::NetworkSpec;
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::physical::{self, FaultSeverity, Impact, PortKind};
use orbivisor_types::resource::Kind;
use orbivisor_types::router::RouterSpec;
use orbivisor_types::sdn::{SDN_NAME, SdnSpec};
use orbivisor_types::simulate::{HaReadiness, NodeFailureSummary};
use orbivisor_types::storage::{StoragePoolSpec, is_shared};
use orbivisor_types::task::{Task, TaskOp, TaskState};
use orbivisor_types::vm::{Vm, VmPhase, VmSpec};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

use super::book::{AlertBook, EVENT_KEEP_MS, MAX_ACTIVE, NodeAlertState};
use super::power::{PowerReads, PowerSeen};
use super::send::{Notification, Sender, SenderConfig};
use super::trees::{self, LeaderWorld, NodeWorld, Timers};
use crate::state::AppState;

/// 리비전만 바뀌었을 때 상태 파일을 다시 쓰는 간격(다시 시작하면 그 뒤부터 이어 본다)
const REVISION_PERSIST_MS: i64 = 60_000;
/// `capacity_runway`(계획 81)가 예측을 다시 받는 간격(예측은 6시간 칸의 하루 값이라 더 자주 셀 이유가 없다)
const RUNWAY_EVERY: Duration = Duration::from_secs(3600);
/// 부하 분산 프록시들에 묻는 간격과, 마지막 답을 쓰는 한도(지나면 모름)
const PROXIES_EVERY: Duration = Duration::from_secs(15);
const PROXIES_STALE: Duration = Duration::from_secs(60);
/// 예측을 받지 못했을 때 다시 해 보는 간격
const RUNWAY_RETRY: Duration = Duration::from_secs(300);

/// 경보 엔진 설정
#[derive(Clone)]
pub struct AlertEngineConfig {
    /// 상태 규칙을 보는 간격(지표 측정 간격과 같은 5초)
    pub tick: Duration,
    /// 조건이 거짓인 채 이만큼 지나야 해제한다.
    pub resolve_after_ms: i64,
    pub clock: Arc<dyn Clock>,
    pub sender: SenderConfig,
    /// 리더가 기본 안전 규칙을 한 번 깐다(계획 79 — 시험은 끌 수 있다).
    pub install_defaults: bool,
}

impl Default for AlertEngineConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(5),
            resolve_after_ms: RESOLVE_AFTER_MS,
            clock: Arc::new(SystemClock),
            sender: SenderConfig::default(),
            install_defaults: true,
        }
    }
}

impl AlertEngineConfig {
    /// 시험 빌드의 `[test] alert_tick_ms`: 간격을 바꾸고 해제 대기도 같은 비율(12 tick)로 줄인다.
    pub fn with_tick(mut self, tick: Duration) -> Self {
        self.tick = tick;
        self.resolve_after_ms = tick.as_millis() as i64 * (RESOLVE_AFTER_MS / 5_000);
        self
    }
}

/// 경보 엔진. `AppState.alerts`(경보 장부)가 없으면 아무것도 하지 않는다.
pub struct AlertEngine {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl AlertEngine {
    pub fn spawn(state: Arc<AppState>, config: AlertEngineConfig) -> Self {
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

async fn run(state: Arc<AppState>, config: AlertEngineConfig, mut stop: oneshot::Receiver<()>) {
    let Some(book) = state.alerts.clone() else {
        let _ = stop.await;
        return;
    };
    // 다른 노드의 지금 평가(`ReadAlerts`의 `preview`)를 이 노드의 상태로 답한다.
    book.attach(Arc::downgrade(&state));
    let sender = Sender::spawn(
        state.cluster.clone(),
        book.clone(),
        config.clock.clone(),
        config.sender.clone(),
    );
    let mut engine = Engine {
        revision: book.snapshot().revision,
        state,
        book,
        sender,
        clock: config.clock.clone(),
        resolve_after_ms: config.resolve_after_ms,
        last_t: HashMap::new(),
        leader_ready: false,
        persisted_at: i64::MIN,
        last_observed: None,
        events_sent: HashMap::new(),
        defaults_done: !config.install_defaults,
        covered_folded: !config.install_defaults,
        node_timers: Timers::new(),
        leader_timers: Timers::new(),
        tick_node: None,
        tick_vms: HashMap::new(),
        power: PowerReads::default(),
        hw_events_seen: HashMap::new(),
        ha_observed_seen: HashMap::new(),
        runway: Runway::default(),
        proxies: ProxyReads::default(),
        silenced: HashMap::new(),
    };
    let mut watch = engine.subscribe(true);
    let mut interval = tokio::time::interval(config.tick);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = &mut stop => break,
            _ = interval.tick() => engine.tick().await,
            ev = next(&mut watch) => match ev {
                Ok(ev) => engine.on_event(ev).await,
                Err(e) => {
                    tracing::warn!(error = %e, "the alert engine lost the change stream; following from now on");
                    watch = engine.subscribe(false);
                    if watch.is_none() {
                        // 저장소가 닫혔다(멈추는 중).
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            },
        }
    }
    engine.sender.shutdown().await;
}

async fn next(watch: &mut Option<Watch>) -> Result<WatchEvent, WatchError> {
    match watch {
        Some(w) => w.next().await,
        None => std::future::pending().await,
    }
}

struct Engine {
    state: Arc<AppState>,
    book: AlertBook,
    sender: Sender,
    clock: Arc<dyn Clock>,
    resolve_after_ms: i64,
    /// 처리한 watch 리비전
    revision: u64,
    /// 시리즈(노드·VM id)마다 마지막으로 본 점의 시각
    last_t: HashMap<Uuid, i64>,
    /// 리더가 된 뒤 장벽을 지났다.
    leader_ready: bool,
    /// 상태 파일을 마지막으로 쓴 때
    persisted_at: i64,
    /// 리더로서 마지막으로 평가에 쓴 SDN 관찰(`sdn_gateway_failover`가 다음 관찰과 견준다). 게이트웨이 주인은 같은 임기에서
    /// 마지막으로 안 것을 남긴다(리뷰 2 m5 — 주인이 없던 관찰을 지나 옮겨도 놓치지 않게, [`merge_hosting`]).
    last_observed: Option<SdnObservations>,
    /// 이벤트 규칙이 대상·문구마다 마지막으로 보낸 때((규칙, 대상, 문구) → ms — 리뷰 2 m5, [`damp_events`])
    events_sent: HashMap<(Uuid, Uuid, Option<String>), i64>,
    /// 기본 안전 규칙(용량 규칙까지)을 깔았거나 이미 깔린 것을 봤다(그 뒤로는 설정을 읽지 않는다).
    defaults_done: bool,
    /// 기본 안전 규칙과 겹친 앞 판의 권하는 규칙을 걷었다([`Self::fold_covered_rules`] — 리더 엔진마다 한 번).
    covered_folded: bool,
    /// 조건 트리(계획 82)의 잎 타이머 — 노드 자리·리더 자리(메모리에만, 경보 키마다)
    node_timers: Timers,
    leader_timers: Timers,
    /// 이 tick에 읽은 표본(단일 조건 규칙과 트리가 같은 점을 보게 — 읽으면 커서가 나아간다)
    tick_node: Option<Option<NodeSample>>,
    tick_vms: HashMap<Uuid, Option<VmSample>>,
    /// 리더: 오프라인 노드의 전원 읽기(계획 82 — `node_offline` detail·`node_power_off`)
    power: PowerReads,
    /// 리더: `hw_event` 규칙이 노드마다 마지막으로 본 이벤트 때((규칙, 노드) → 유닉스 초)
    hw_events_seen: HashMap<(Uuid, Uuid), u64>,
    /// 리더: `ha_check_observed` 규칙이 마지막으로 본 관찰 기록 Task의 끝난 때(규칙 → 유닉스 ms)
    ha_observed_seen: HashMap<Uuid, u64>,
    /// `capacity_runway`(계획 81)의 예측(리더일 때)
    runway: Runway,
    /// 부하 분산 프록시들이 본 것(계획 178-4, 리더일 때)
    proxies: ProxyReads,
    /// 무음(계획 111-2)이 첫 알림을 삼킨 울리는 경보(경보 키 → 규칙 id). 무음이 끝났는데 아직 울리면 곧바로 알리고, 그 해제는
    /// 보내지 않는다(알린 적이 없다). 메모리에만 — 다시 켜거나 리더가 바뀌면 다음 반복 알림까지 기다린다.
    silenced: HashMap<String, Uuid>,
}

/// 리더가 `capacity_runway`에 쓰는 예측: 마지막으로 받은 것, 받는 중인 작업, 다음에 받을 때
#[derive(Default)]
struct Runway {
    last: Option<Arc<ForecastResponse>>,
    fetching: Option<JoinHandle<Result<Arc<ForecastResponse>, crate::error::ApiError>>>,
    next_at: Option<std::time::Instant>,
}

/// 리더가 부하 분산 프록시들에 물은 것: 마지막 답과 그때, 묻는 중인 작업
#[derive(Default)]
struct ProxyReads {
    last: Option<(std::time::Instant, Vec<LbProxyTraffic>)>,
    asking: Option<(std::time::Instant, JoinHandle<Option<Vec<LbProxyTraffic>>>)>,
}

/// 새 관찰 `now`에 같은 임기의 앞 관찰 `prev`가 알던 게이트웨이 주인 가운데 `now`에 없는 것을 더한다(리뷰 2 m5: A → 주인
/// 없음 → B도 A → B로 본다).
fn merge_hosting(prev: Option<&SdnObservations>, mut now: SdnObservations) -> SdnObservations {
    if let Some(prev) = prev.filter(|p| p.term == now.term) {
        for (router, host) in &prev.hosting {
            now.hosting.entry(*router).or_insert_with(|| host.clone());
        }
    }
    now
}

/// 대상 키가 겹치는 발견은 처음 것만 남긴다(리뷰 2 — 둘째가 틱마다 새 경보가 되어 Raft 쓰기·알림이 되풀이되지 않게)
fn unique_subjects(rule: Uuid, findings: Vec<SdnFinding>) -> Vec<SdnFinding> {
    let mut keys = HashSet::new();
    findings
        .into_iter()
        .filter(|f| keys.insert(f.subject.key(rule)))
        .collect()
}

/// 이벤트 규칙(`sdn_gateway_failover`)의 참인 발견 가운데 같은 대상의 같은 일(문구 — "A에서 B로")을 `repeat_secs` 안에
/// 이미 보낸 것은 뺀다(리뷰 2 m5 — BFD가 두 chassis 사이를 오가도 관찰마다 알리지 않게: A→B·B→A 한 번씩). 보낼 것은
/// `sent`에 지금을 적는다.
fn damp_events(
    sent: &mut HashMap<(Uuid, Uuid, Option<String>), i64>,
    rule: &AlertRule,
    findings: Vec<SdnFinding>,
    now: i64,
) -> Vec<SdnFinding> {
    let window = i64::from(rule.spec.repeat_secs) * 1000;
    findings
        .into_iter()
        .filter(|f| f.holds == Some(true))
        .filter(|f| {
            let key = (rule.id, f.subject.id, f.detail.clone());
            if sent.get(&key).is_some_and(|at| now - at < window) {
                return false;
            }
            sent.insert(key, now);
            true
        })
        .collect()
}

/// 경보 하나와 보낼 알림
struct Pending {
    rule: AlertRule,
    alert: ActiveAlert,
    state: NotificationState,
    detail: Option<String>,
}

/// 링크 조건의 영향 문구에 쓰는 Raft 입력(장애가 있는 tick에 한 번 읽음)
struct LinkWorld {
    networks: Vec<orbivisor_types::network::Network>,
    vms: Vec<Vm>,
}

/// SDN 조건의 Raft 입력(한 tick에 한 번 읽음)
pub(super) struct SdnWorld {
    sdn: Option<orbivisor_types::sdn::Sdn>,
    networks: Vec<orbivisor_types::network::Network>,
    routers: Vec<orbivisor_types::router::Router>,
    pub(super) load_balancers: Vec<orbivisor_types::load_balancer::LoadBalancer>,
    lb_certificates: Vec<orbivisor_types::alert::sdn::LbCertExpiry>,
    /// 프록시들이 본 것([`read_sdn_world`]는 비워 두고 부른 쪽이 묻는다)
    pub(super) lb_proxies: Option<Vec<LbProxyTraffic>>,
    vms: Vec<Vm>,
}

impl SdnWorld {
    pub(super) fn inputs<'a>(
        &'a self,
        nodes: &'a [Node],
        observed: Option<&'a SdnObservations>,
        previous: Option<&'a SdnObservations>,
        now: i64,
    ) -> SdnInputs<'a> {
        SdnInputs {
            sdn: self.sdn.as_ref(),
            nodes,
            networks: &self.networks,
            routers: &self.routers,
            load_balancers: &self.load_balancers,
            lb_certificates: &self.lb_certificates,
            lb_proxies: self.lb_proxies.as_deref(),
            vms: &self.vms,
            observed,
            previous,
            now_ms: now,
        }
    }
}

impl Engine {
    fn cluster(&self) -> &Cluster {
        &self.state.cluster
    }

    /// 변경 구독. `resume`이면 장부의 리비전부터 이어 보고, 그 기록이 없어졌거나 처음이면 지금부터 본다.
    fn subscribe(&mut self, resume: bool) -> Option<Watch> {
        let current = self
            .cluster()
            .list::<AlertRuleSpec>()
            .map(|(r, _)| r)
            .ok()?;
        if resume && self.revision > 0 {
            match self.cluster().watch(self.revision) {
                Ok(w) => return Some(w),
                Err(e) => tracing::warn!(
                    error = %e,
                    "alert events since the last run are no longer kept; following from now on"
                ),
            }
        }
        self.revision = current;
        self.cluster().watch(current).ok()
    }

    async fn on_event(&mut self, ev: WatchEvent) {
        self.revision = self.revision.max(ev.revision());
        if let WatchEvent::Put {
            kind: Kind::Task,
            resource,
        } = ev
            && let Ok(task) =
                serde_json::to_value(resource).and_then(serde_json::from_value::<Task>)
        {
            self.on_task(task).await;
        }
    }

    /// 켠 규칙. 읽지 못하면 `None`이다(빈 목록으로 보면 활성 경보를 모두 알림 없이 뺀다).
    fn rules(&self) -> Option<Vec<AlertRule>> {
        let rules = self.cluster().list::<AlertRuleSpec>().ok()?.1;
        Some(rules.into_iter().filter(|r| r.spec.enabled).collect())
    }

    fn me(&self) -> Option<Node> {
        self.cluster()
            .get::<NodeSpec>(self.state.node)
            .ok()
            .flatten()
            .filter(|n| !n.spec.witness)
    }

    /// 이 노드에서 끝난 Task의 이벤트 규칙(`TaskFailed`·`HaRecovery`). 같은 Task로는 한 번만 보낸다.
    async fn on_task(&mut self, task: Task) {
        if task.spec.node != self.state.node || !task.status.state.is_finished() {
            return;
        }
        let rules: Vec<AlertRule> = self
            .rules()
            .unwrap_or_default()
            .into_iter()
            .filter(|r| {
                matches!(
                    r.spec.condition,
                    AlertCondition::TaskFailed { .. } | AlertCondition::HaRecovery
                )
            })
            .collect();
        if rules.is_empty() {
            return;
        }
        let Some(me) = self.me() else { return };
        let op = trees::op_name(&task.spec.op);
        let vm = self
            .cluster()
            .get::<VmSpec>(task.spec.target)
            .ok()
            .flatten();
        let target_name = vm
            .as_ref()
            .map_or_else(|| task.spec.target.to_string(), |v| v.name.clone());
        let now = self.clock.now_ms();
        let mut state = self.book.snapshot();
        let mut out = Vec::new();
        for rule in rules {
            let detail = match &rule.spec.condition {
                AlertCondition::TaskFailed { .. }
                    if task.status.state == TaskState::Failed && rule.spec.applies_to_op(&op) =>
                {
                    Some(format!(
                        "Task {op} {target_name} failed: {}",
                        task.status.error.as_deref().unwrap_or("no error message")
                    ))
                }
                AlertCondition::HaRecovery
                    if matches!(task.spec.op, TaskOp::VmHaRecover { .. })
                        && rule.spec.applies_to_vm(&target_name) =>
                {
                    let how = if task.status.state == TaskState::Failed {
                        format!(
                            "failed: {}",
                            task.status.error.as_deref().unwrap_or("no error message")
                        )
                    } else {
                        format!("VM {target_name} is back on node {}", me.name)
                    };
                    Some(format!("HA recovery of {target_name} {how}"))
                }
                _ => None,
            };
            let Some(detail) = detail else { continue };
            if !rule.spec.applies_to_node(&me.name) {
                continue;
            }
            let subject = AlertSubject {
                kind: SubjectKind::Task,
                id: task.id,
                name: format!("{op} {target_name}"),
                node: Some(me.name.clone()),
                port: None,
                component: None,
            };
            let key = subject.key(rule.id);
            if state.events.contains_key(&key) {
                continue;
            }
            state.events.insert(key, now);
            out.push(Pending {
                alert: event_alert(&rule, subject, now),
                rule,
                state: NotificationState::Event,
                detail: Some(detail),
            });
        }
        if out.is_empty() {
            return;
        }
        state.revision = self.revision;
        // 기억한 뒤 보낸다(다시 시작해도 같은 Task로 다시 보내지 않게).
        self.save(state, true).await;
        self.send(out, now);
    }

    async fn tick(&mut self) {
        let now = self.clock.now_ms();
        // 규칙·노드를 읽지 못하면 이번 tick은 건너뛴다(활성 경보를 알림 없이 빼지 않게).
        let (Some(rules), Ok((_, nodes))) = (self.rules(), self.cluster().list::<NodeSpec>())
        else {
            tracing::debug!("cannot read alert rules or nodes; skipping this alert tick");
            return;
        };
        self.node_rules(now, &rules, &nodes).await;
        self.leader_rules(now, &nodes).await;
        self.release_silenced(now);
    }

    /// 무음이 첫 알림을 삼킨 경보 가운데 무음이 끝났는데 아직 울리는 것을 지금 알린다(계획 111-2). 그새 해제됐거나 규칙이
    /// 꺼지거나 사라졌으면 잊는다.
    fn release_silenced(&mut self, now: i64) {
        if self.silenced.is_empty() {
            return;
        }
        let Ok((_, rules)) = self.cluster().list::<AlertRuleSpec>() else {
            return;
        };
        let silences = self.silences();
        let mine = self.book.snapshot().active;
        let mut out = Vec::new();
        self.silenced.retain(|key, rule_id| {
            let Some(rule) = rules.iter().find(|r| r.id == *rule_id && r.spec.enabled) else {
                return false;
            };
            let Some(alert) = mine
                .iter()
                .chain(&rule.status.active)
                .find(|a| a.key() == *key && a.state == AlertState::Firing)
            else {
                return false;
            };
            if silenced_by(&silences, &rule.name, &alert.subject, now).is_some() {
                return true;
            }
            out.push(Pending {
                rule: rule.clone(),
                alert: alert.clone(),
                state: NotificationState::Firing,
                detail: None,
            });
            false
        });
        self.send(out, now);
    }

    /// 무음 목록(읽지 못하면 비었다 — 알림을 보낸다)
    fn silences(&self) -> Vec<AlertSilence> {
        self.cluster()
            .list::<AlertSilenceSpec>()
            .map(|(_, s)| s)
            .unwrap_or_default()
    }

    /// 이 노드가 평가하는 상태 규칙
    async fn node_rules(&mut self, now: i64, rules: &[AlertRule], nodes: &[Node]) {
        let old = self.book.snapshot();
        let mut observed: Vec<(&AlertRule, AlertSubject, Option<Observation>)> = Vec::new();
        let mut matched: HashMap<String, Vec<Match>> = HashMap::new();
        let mut partial = false;
        self.tick_node = None;
        self.tick_vms.clear();
        if let Some(me) = nodes
            .iter()
            .find(|n| n.id == self.state.node && !n.spec.witness)
        {
            partial = !self.observe(rules, me, nodes, &mut observed);
            partial |= !self.observe_trees(rules, me, nodes, now, &mut observed, &mut matched);
        }
        let Stepped {
            active,
            out,
            overflow,
        } = step_node_alerts(
            observed,
            &matched,
            &old.active,
            partial,
            now,
            self.resolve_after_ms,
        );
        let mut events = old.events.clone();
        events.retain(|_, at| now - *at < EVENT_KEEP_MS);
        let new = NodeAlertState {
            revision: self.revision,
            active,
            events,
            overflow,
        };
        if overflow && !old.overflow {
            tracing::warn!(
                limit = MAX_ACTIVE,
                "too many active alerts on this node; new ones are not followed"
            );
        }
        let persist = !old.durable_eq(&new)
            || (new.revision != old.revision
                && now.saturating_sub(self.persisted_at) >= REVISION_PERSIST_MS);
        self.save(new, persist).await;
        self.send(out, now);
    }

    /// 이 노드가 평가하는 상태 규칙의 (규칙, 대상, 본 것). 목록(VM·풀)을 읽지 못해 다 보지 못했으면 false다.
    /// 잠깐 볼 수 없는 대상(준비되지 않은 로컬 풀, 마이그레이션 중인 VM의 지표)은 값을 모름(`None`)으로 넣어 단계를
    /// 그대로 둔다(빠졌다가 다시 보이면 해제 없이 다시 알리지 않게).
    fn observe<'r>(
        &mut self,
        rules: &'r [AlertRule],
        me: &Node,
        nodes: &[Node],
        out: &mut Vec<(&'r AlertRule, AlertSubject, Option<Observation>)>,
    ) -> bool {
        let mut complete = true;
        let here = |r: &AlertRule| {
            r.spec.condition.evaluator() == Evaluator::Node
                && !r.spec.condition.is_event()
                && !r.spec.condition.is_tree()
                && r.spec.applies_to_node(&me.name)
        };
        let rules: Vec<&AlertRule> = rules.iter().filter(|r| here(r)).collect();
        if rules.is_empty() {
            return true;
        }
        let kinds = |f: fn(&AlertCondition) -> bool| rules.iter().any(|r| f(&r.spec.condition));
        // 노드 지표(유지 보수 중에는 보지 않고, 활성 경보는 알림 없이 뺀다)
        if kinds(|c| matches!(c, AlertCondition::NodeMetric { .. })) && !me.spec.maintenance {
            let sample = self.node_sample();
            let subject = AlertSubject {
                kind: SubjectKind::Node,
                id: me.id,
                name: me.name.clone(),
                node: Some(me.name.clone()),
                port: None,
                component: None,
            };
            for r in rules
                .iter()
                .filter(|r| matches!(r.spec.condition, AlertCondition::NodeMetric { .. }))
            {
                let seen = sample
                    .as_ref()
                    .and_then(|s| r.spec.condition.observe_node(s));
                out.push((r, subject.clone(), seen));
            }
        }
        // 이 노드의 VM
        let vm_rules: Vec<&&AlertRule> = rules
            .iter()
            .filter(|r| {
                matches!(
                    r.spec.condition,
                    AlertCondition::VmMetric { .. }
                        | AlertCondition::VmFailed
                        | AlertCondition::FlowDenied { .. }
                )
            })
            .collect();
        let now = self.clock.now_ms();
        if !vm_rules.is_empty() {
            let all = self.cluster().list::<VmSpec>().map(|(_, v)| v);
            complete &= all.is_ok();
            let vms: Vec<Vm> = all
                .unwrap_or_default()
                .into_iter()
                .filter(|v| v.status.node.or(v.spec.node) == Some(me.id))
                .collect();
            let want_samples = vm_rules
                .iter()
                .any(|r| matches!(r.spec.condition, AlertCondition::VmMetric { .. }));
            for vm in &vms {
                let subject = AlertSubject {
                    kind: SubjectKind::Vm,
                    id: vm.id,
                    name: vm.name.clone(),
                    node: Some(me.name.clone()),
                    port: None,
                    component: None,
                };
                // 도는 VM만 지표를 본다(멈춘 VM의 지표 경보는 알림 없이 뺀다).
                let running = vm.status.phase == VmPhase::Running;
                let sample = (want_samples && running)
                    .then(|| self.vm_sample(vm.id))
                    .flatten();
                for r in vm_rules.iter().filter(|r| r.spec.applies_to_vm(&vm.name)) {
                    match r.spec.condition {
                        AlertCondition::VmMetric { .. } if running => {
                            let seen = sample.as_ref().and_then(|s| r.spec.condition.observe_vm(s));
                            out.push((r, subject.clone(), seen));
                        }
                        // 마이그레이션 중에는 값을 모른다(끝나 다른 노드로 가면 그때 뺀다).
                        AlertCondition::VmMetric { .. }
                            if vm.status.phase == VmPhase::Migrating =>
                        {
                            out.push((r, subject.clone(), None));
                        }
                        AlertCondition::VmFailed => {
                            let failed = vm.status.phase == VmPhase::Failed;
                            out.push((r, subject.clone(), Some(Observation::new(failed, None))));
                        }
                        // 흐름 수집기의 분 칸(계획 89 §9.4): 수집기가 없으면 값을 모른다.
                        AlertCondition::FlowDenied {
                            verdict,
                            min,
                            within_secs,
                        } => {
                            let seen = self.state.flows.as_ref().and_then(|f| {
                                f.recent(
                                    vm.id,
                                    verdict.verdict(),
                                    now - i64::from(within_secs) * 1000,
                                )
                            });
                            let seen =
                                seen.map(|n| Observation::new(n >= u64::from(min), Some(n as f64)));
                            out.push((r, subject.clone(), seen));
                        }
                        _ => {}
                    }
                }
            }
            // 이 노드를 떠난 VM의 시리즈는 잊는다.
            if complete {
                self.last_t
                    .retain(|id, _| *id == me.id || vms.iter().any(|v| v.id == *id));
            }
        }
        // 풀 사용률: 로컬 풀은 이 노드, 공유 풀은 준비된 온라인 노드 가운데 id가 가장 작은 노드
        let pool_rules: Vec<&&AlertRule> = rules
            .iter()
            .filter(|r| matches!(r.spec.condition, AlertCondition::PoolUsage { .. }))
            .collect();
        if !pool_rules.is_empty() {
            let pools = self.cluster().list::<StoragePoolSpec>().map(|(_, p)| p);
            complete &= pools.is_ok();
            let pools = pools.unwrap_or_default();
            for (name, ps) in &me.status.pools {
                let Some(pool) = pools.iter().find(|p| p.name == *name && p.id == ps.pool_id)
                else {
                    continue;
                };
                let subject = AlertSubject {
                    kind: SubjectKind::Pool,
                    id: pool.id,
                    name: pool.name.clone(),
                    node: Some(me.name.clone()),
                    port: None,
                    component: None,
                };
                // 잠깐 준비되지 않은 로컬 풀은 값을 모른다. 공유 풀은 준비된 다른 노드가 이어 본다.
                if !ps.ready {
                    if !is_shared(pool) {
                        for r in &pool_rules {
                            out.push((r, subject.clone(), None));
                        }
                    }
                    continue;
                }
                if is_shared(pool) {
                    let evaluator = nodes
                        .iter()
                        .filter(|n| !n.spec.witness && n.status.online)
                        .filter(|n| {
                            n.status
                                .pools
                                .get(name)
                                .is_some_and(|s| s.ready && s.pool_id == pool.id)
                        })
                        .map(|n| n.id)
                        .min();
                    if evaluator != Some(me.id) {
                        continue;
                    }
                }
                for r in &pool_rules {
                    let seen = r
                        .spec
                        .condition
                        .observe_pool(ps.total_bytes, ps.available_bytes);
                    out.push((r, subject.clone(), seen));
                }
            }
        }
        // GPU(계획 94-6): 이 노드가 알린 GPU마다(대상은 노드, `component`는 GPU 주소). 이번 표본에 없는 GPU(통째 넘김·읽기
        // 실패)는 값을 모른다.
        let gpu_rules: Vec<&&AlertRule> =
            rules.iter().filter(|r| r.spec.condition.is_gpu()).collect();
        if !gpu_rules.is_empty() && !me.spec.maintenance {
            let sample = self.node_sample();
            let devices = (me.status.gpus.as_ref()).map_or(&[][..], |g| &g.devices[..]);
            for d in devices.iter().filter(|d| d.vf_of.is_none()) {
                let subject = AlertSubject {
                    kind: SubjectKind::Node,
                    id: me.id,
                    name: me.name.clone(),
                    node: Some(me.name.clone()),
                    port: None,
                    component: Some(d.address.clone()),
                };
                let g =
                    (sample.as_ref()).and_then(|s| s.gpus.iter().find(|g| g.address == d.address));
                for r in &gpu_rules {
                    let seen = g.and_then(|g| r.spec.condition.observe_gpu(g, now));
                    out.push((r, subject.clone(), seen));
                }
            }
        }
        // 인증서 만료(계획 73 §11.6): 이 노드 공개 리스너가 낼 수 있는 인증서와 내부 노드 인증서 가운데 가장 먼저 끝나는 것.
        // 값은 남은 날이다. 읽을 인증서가 없으면(시험·위트니스) 값을 모른다.
        let left = cert_days(&self.state);
        for r in &rules {
            if let AlertCondition::CertificateExpiring { days } = r.spec.condition {
                let subject = AlertSubject {
                    kind: SubjectKind::Node,
                    id: me.id,
                    name: me.name.clone(),
                    node: Some(me.name.clone()),
                    port: None,
                    component: None,
                };
                let seen = left.map(|left| {
                    Observation::new(left < f64::from(days), Some(left.max(0.0).floor()))
                });
                out.push((r, subject, seen));
            }
        }
        complete
    }

    /// 이 노드가 평가하는 조건 트리(계획 82)의 (규칙, 대상, 본 것)과 맞은 조건(경보 키 → 참일 때의 `matched`). 입력 목록을
    /// 읽지 못해 다 보지 못했으면 false다(그 tick에는 트리 경보를 그대로 둔다).
    fn observe_trees<'r>(
        &mut self,
        rules: &'r [AlertRule],
        me: &Node,
        nodes: &[Node],
        now: i64,
        out: &mut Vec<(&'r AlertRule, AlertSubject, Option<Observation>)>,
        matched: &mut HashMap<String, Vec<Match>>,
    ) -> bool {
        let trees: Vec<&AlertRule> = rules
            .iter()
            .filter(|r| {
                r.spec.condition.is_tree() && r.spec.condition.evaluator() == Evaluator::Node
            })
            .collect();
        if trees.is_empty() {
            self.node_timers.clear();
            return true;
        }
        let Some(world) = self.node_world(&trees, me, nodes, now) else {
            return false;
        };
        let mut seen = HashSet::new();
        for r in trees {
            for (subject, v) in world.verdicts(r.id, &r.spec, &mut self.node_timers, now) {
                let key = subject.key(r.id);
                if !v.matched.is_empty() {
                    matched.insert(key.clone(), v.matched.clone());
                }
                seen.insert(key);
                out.push((r, subject, v.observation()));
            }
        }
        // 사라진 대상·규칙의 타이머는 잊는다.
        self.node_timers.retain(|k, _| seen.contains(k));
        true
    }

    /// 노드 자리 트리의 입력: 트리들의 잎이 쓰는 것만 읽는다. 목록을 읽지 못하면 None
    fn node_world(
        &mut self,
        trees: &[&AlertRule],
        me: &Node,
        nodes: &[Node],
        now: i64,
    ) -> Option<NodeWorld> {
        let any = |f: fn(&AlertCondition) -> bool| {
            trees.iter().any(|r| trees::has_leaf(&r.spec.condition, f))
        };
        let kind = |k: SubjectKind| trees.iter().any(|r| r.spec.condition.subject_kind() == k);
        let mut w = NodeWorld {
            me: Some(me.clone()),
            nodes: nodes.to_vec(),
            ..NodeWorld::default()
        };
        if any(|c| matches!(c, AlertCondition::NodeMetric { .. })) {
            w.sample = self.node_sample();
        }
        if kind(SubjectKind::Vm) {
            w.vms = self
                .cluster()
                .list::<VmSpec>()
                .ok()?
                .1
                .into_iter()
                .filter(|v| v.status.node.or(v.spec.node) == Some(me.id))
                .collect();
            if any(|c| matches!(c, AlertCondition::VmMetric { .. })) {
                let running: Vec<Uuid> = w
                    .vms
                    .iter()
                    .filter(|v| v.status.phase == VmPhase::Running)
                    .map(|v| v.id)
                    .collect();
                for id in running {
                    if let Some(s) = self.vm_sample(id) {
                        w.vm_samples.insert(id, s);
                    }
                }
            }
        }
        if kind(SubjectKind::Pool) {
            w.pools = self.cluster().list::<StoragePoolSpec>().ok()?.1;
        }
        if any(|c| matches!(c, AlertCondition::CertificateExpiring { .. })) {
            w.cert_days = cert_days(&self.state);
        }
        if any(|c| {
            matches!(
                c,
                AlertCondition::TaskFailed { .. } | AlertCondition::HaRecovery
            )
        }) {
            w.tasks = NodeWorld::recent_tasks(self.cluster(), me.id, now)?;
        }
        if any(|c| matches!(c, AlertCondition::NodeLinkDown { .. })) {
            w.networks = self.cluster().list::<NetworkSpec>().ok()?.1;
        }
        Some(w)
    }

    /// 이 tick의 노드 표본(처음 부를 때 읽는다)
    fn node_sample(&mut self) -> Option<NodeSample> {
        if let Some(s) = &self.tick_node {
            return s.clone();
        }
        let s = self.latest_node();
        self.tick_node = Some(s.clone());
        s
    }

    /// 이 tick의 VM 표본(VM마다 처음 부를 때 읽는다)
    fn vm_sample(&mut self, vm: Uuid) -> Option<VmSample> {
        if let Some(s) = self.tick_vms.get(&vm) {
            return s.clone();
        }
        let s = self.latest_vm(vm);
        self.tick_vms.insert(vm, s.clone());
        s
    }

    /// 이 노드의 지난 tick 뒤 새 점 가운데 마지막 것
    fn latest_node(&mut self) -> Option<NodeSample> {
        let metrics = self.state.metrics.as_ref()?;
        let me = self.state.node;
        let reply = metrics.read(&MetricsQuery {
            scope: MetricsScope::Nodes,
            since: self.last_t.get(&me).copied(),
        });
        let s = reply.node?.samples.pop()?;
        self.last_t.insert(me, s.t);
        Some(s)
    }

    /// VM의 지난 tick 뒤 새 점 가운데 마지막 것
    fn latest_vm(&mut self, vm: Uuid) -> Option<VmSample> {
        let metrics = self.state.metrics.as_ref()?;
        let reply = metrics.read(&MetricsQuery {
            scope: MetricsScope::Vm { id: vm },
            since: self.last_t.get(&vm).copied(),
        });
        let s = reply
            .vms
            .into_iter()
            .flat_map(|v| v.samples)
            .max_by_key(|s| s.t)?;
        self.last_t.insert(vm, s.t);
        Some(s)
    }

    /// 리더가 평가하는 규칙(`NodeOffline`·`BackupJobFailed`). 상태를 Raft에 쓴 뒤에만 보낸다.
    async fn leader_rules(&mut self, now: i64, nodes: &[Node]) {
        if self.cluster().members().leader != Some(NodeId(self.state.node)) {
            self.leader_ready = false;
            self.last_observed = None;
            self.events_sent.clear();
            self.leader_timers.clear();
            self.power.clear();
            self.hw_events_seen.clear();
            self.ha_observed_seen.clear();
            self.runway = Runway::default();
            self.proxies = ProxyReads::default();
            return;
        }
        // 새 리더는 앞 리더가 쓴 상태를 아직 적용하지 않았을 수 있으므로 장벽 뒤에 다음 tick부터 본다.
        if !self.leader_ready {
            self.leader_ready = self.cluster().read_barrier().await.is_ok();
            return;
        }
        if !self.defaults_done {
            self.install_defaults(nodes).await;
        }
        if !self.covered_folded {
            self.fold_covered_rules().await;
        }
        // 끈 규칙의 리더 경보도 지운다(목록에 끈 규칙이 없으므로 따로 읽는다).
        let all = self
            .cluster()
            .list::<AlertRuleSpec>()
            .map(|(_, r)| r)
            .unwrap_or_default();
        // SDN 조건(계획 67 §11)의 입력은 그런 규칙이 있을 때만 한 번 읽는다.
        let mut sdn = all
            .iter()
            .any(|r| trees::has_leaf(&r.spec.condition, AlertCondition::is_sdn))
            .then(|| self.sdn_world())
            .flatten();
        if let Some(world) = &mut sdn
            && (all.iter())
                .any(|r| r.spec.enabled && trees::has_leaf(&r.spec.condition, on_proxies))
        {
            world.lb_proxies = self.lb_proxies(&world.load_balancers).await;
        }
        // 오프라인 노드의 전원(계획 82): 노드 꺼짐·전원 꺼짐 규칙이 있을 때만 BMC를 읽는다.
        if all.iter().any(|r| {
            r.spec.enabled
                && trees::has_leaf(&r.spec.condition, |c| {
                    matches!(
                        c,
                        AlertCondition::NodeOffline | AlertCondition::NodePowerOff
                    )
                })
        }) {
            self.power
                .refresh(&self.state.cluster, &self.state.fence, nodes, now);
        } else {
            self.power.clear();
        }
        let mut timed = HashSet::new();
        let observed = self.observed();
        // 용량 예측(계획 81)은 켠 `capacity_runway` 규칙이 있을 때만 받는다(뒤에서 1시간마다).
        let runway = if all.iter().any(|r| {
            r.spec.enabled && matches!(r.spec.condition, AlertCondition::CapacityRunway { .. })
        }) {
            self.runway_forecast().await
        } else {
            None
        };
        // 링크 조건(계획 75)의 영향 문구에 쓰는 네트워크·VM: 장애가 있을 때만 이 tick에 한 번 읽는다.
        let mut link_world: Option<LinkWorld> = None;
        for rule in all
            .into_iter()
            .filter(|r| r.spec.condition.evaluator() == Evaluator::Leader)
        {
            let (status, out) = match rule.spec.condition {
                AlertCondition::NodeOffline => self.node_offline(now, &rule, nodes),
                // 합류(계획 79): 합류를 받은 API가 남긴 라벨로 본다.
                AlertCondition::NodeJoined => {
                    let f = joined_findings(&rule.spec, nodes, now);
                    self.subject_rule(now, &rule, f, "The node was removed from the cluster.")
                }
                // 깨우지 못한 대기 노드(계획 93-6): `NodePower` 단계와 전원 관리자의 BMC 읽기(같은 프로세스의 게시판)
                AlertCondition::NodeWakeFailed => {
                    let powered_on = self.state.placement.read().powered_on;
                    match wake_failed_findings(self.cluster(), &rule.spec, nodes, &powered_on, now)
                    {
                        Some(f) => self.subject_rule(
                            now,
                            &rule,
                            f,
                            "The node or its power settings were removed.",
                        ),
                        None => continue,
                    }
                }
                // 키 공급자의 KEK가 없는 노드(계획 103-4): 노드 상태 `crypto.provider_errors`
                AlertCondition::KeyProviderUnreachable => {
                    let f = key_provider_findings(&rule.spec, nodes);
                    self.subject_rule(now, &rule, f, "The node was removed from the cluster.")
                }
                // 저장된 비밀을 푸는 키가 없는 노드(계획 172)
                AlertCondition::NodeSecretsLocked => {
                    match secrets_locked_findings(self.cluster(), &rule.spec, nodes) {
                        Some(f) => self.subject_rule(
                            now,
                            &rule,
                            f,
                            "The node was removed from the cluster.",
                        ),
                        None => continue,
                    }
                }
                // 노드 간 암호화가 막힌 노드(계획 182): 설정의 단계와 노드 상태 `wire`
                AlertCondition::WireEncryptionFailed => {
                    match wire_findings(self.cluster(), &rule.spec, nodes) {
                        Some(f) => self.subject_rule(
                            now,
                            &rule,
                            f,
                            "The node was removed from the cluster.",
                        ),
                        None => continue,
                    }
                }
                // 복사하지 못하는 포트 미러링이 있는 노드(계획 183): 노드 상태 `mirrors`
                AlertCondition::PortMirrorFailed => {
                    match mirror_findings(self.cluster(), &rule.spec, nodes) {
                        Some(f) => self.subject_rule(
                            now,
                            &rule,
                            f,
                            "The node was removed from the cluster.",
                        ),
                        None => continue,
                    }
                }
                // 설치하지 않은 보안 공지(계획 199): 노드 상태 `os_patches`
                AlertCondition::OsSecurityUpdates => self.subject_rule(
                    now,
                    &rule,
                    os_patch_findings(&rule.spec, nodes),
                    "The node was removed from the cluster.",
                ),
                // BGP 세션이 끊긴 라우터의 게이트웨이 노드(계획 184): 노드 상태 `bgp`
                AlertCondition::EvpnDown => {
                    match evpn_findings(self.cluster(), &rule.spec, nodes) {
                        Some(f) => self.subject_rule(
                            now,
                            &rule,
                            f,
                            "The node was removed from the cluster.",
                        ),
                        None => continue,
                    }
                }
                AlertCondition::RouterBgpDown => {
                    match bgp_findings(self.cluster(), &rule.spec, nodes) {
                        Some(f) => self.subject_rule(
                            now,
                            &rule,
                            f,
                            "The node was removed from the cluster.",
                        ),
                        None => continue,
                    }
                }
                // 불안정 노드(계획 117 §b): 리더가 쓴 노드 상태 `unstable`
                AlertCondition::NodeUnstable => {
                    let f = unstable_findings(&rule.spec, nodes);
                    self.subject_rule(now, &rule, f, "The node was removed from the cluster.")
                }
                // 감사 로그 해시 사슬이 깨진 노드(계획 127-1): 노드 상태 `audit.broken`
                AlertCondition::AuditChainBroken => {
                    let f = audit_chain_findings(&rule.spec, nodes);
                    self.subject_rule(now, &rule, f, "The node was removed from the cluster.")
                }
                // 감사 로그를 쓰지 못하는 노드(계획 151-2): 노드 상태 `audit.failing`
                AlertCondition::AuditWriteFailed => {
                    let f = audit_write_findings(&rule.spec, nodes);
                    self.subject_rule(now, &rule, f, "The node was removed from the cluster.")
                }
                // 디스크가 감사 기록을 정한 기간만큼 담지 못하는 노드(계획 151-3): 노드 상태 `audit.retention`
                AlertCondition::AuditRetentionShort => {
                    let f = audit_retention_findings(&rule.spec, nodes);
                    self.subject_rule(now, &rule, f, "The node was removed from the cluster.")
                }
                // 무중단 이중화(계획 177): VM 상태 `ft`와 `vm-ft-protect` Task. 읽지 못하면 그대로 둔다.
                AlertCondition::FtUnprotected
                | AlertCondition::FtFailover
                | AlertCondition::FtSeedFailed => {
                    let c = &rule.spec.condition;
                    match ft_findings(self.cluster(), &rule.spec, c, now) {
                        Some(f) => self.subject_rule(
                            now,
                            &rule,
                            f,
                            "The VM was deleted or is no longer fault tolerant.",
                        ),
                        None => continue,
                    }
                }
                // USB 장치가 이어지지 않은 켜진 VM(계획 187): VM 상태 `usb`
                AlertCondition::UsbDisconnected => match usb_findings(self.cluster(), &rule.spec) {
                    Some(f) => self.subject_rule(
                        now,
                        &rule,
                        f,
                        "The VM was deleted or no longer uses a USB device.",
                    ),
                    None => continue,
                },
                // 링크가 있던 FC 포트가 끊긴 노드(계획 189): 노드 상태 `san.fc`
                AlertCondition::NodeFcPortDown => self.subject_rule(
                    now,
                    &rule,
                    fc_port_findings(&rule.spec, nodes),
                    "The node left the cluster or no longer has an FC port.",
                ),
                // 높음 이상 권고에 걸린 노드(계획 143-5b): 가져온 권고 파일과 노드 상태 `components`. 읽지 못하면 그대로 둔다.
                AlertCondition::SecurityAdvisory => {
                    match advisory_findings(self.cluster(), &rule.spec, nodes) {
                        Some(f) => self.subject_rule(
                            now,
                            &rule,
                            f,
                            "The node was removed from the cluster.",
                        ),
                        None => continue,
                    }
                }
                // 내장 DHCP가 tap에 붙지 못한 노드(계획 107): 노드 상태 `dhcp.errors`
                AlertCondition::DhcpFailing => {
                    let f = dhcp_findings(&rule.spec, nodes);
                    self.subject_rule(now, &rule, f, "The node was removed from the cluster.")
                }
                // 잠금 모드를 따르지 않는 노드(계획 104): 설정과 노드 상태 `lockdown`. 설정을 읽지 못하면 그대로 둔다.
                AlertCondition::NodeLockdownOverridden => {
                    match lockdown_findings(self.cluster(), &rule.spec, nodes) {
                        Some(f) => self.subject_rule(
                            now,
                            &rule,
                            f,
                            "The node was removed from the cluster.",
                        ),
                        None => continue,
                    }
                }
                // 호스트 신뢰(계획 105 §3.5): 설정과 `NodeTrust` 판정. 읽지 못하면 그대로 둔다.
                AlertCondition::NodeUntrusted | AlertCondition::NodeTrustUnapproved => {
                    match trust_findings(self.cluster(), &rule.spec, nodes) {
                        Some(f) => self.subject_rule(
                            now,
                            &rule,
                            f,
                            "The node was removed from the cluster.",
                        ),
                        None => continue,
                    }
                }
                // 모르는 실행 파일(계획 170): 설정과 노드 상태 `exec_watch`. 설정을 읽지 못하면 그대로 둔다.
                AlertCondition::NodeUnknownExecutable => {
                    match exec_findings(self.cluster(), &rule.spec, nodes) {
                        Some(f) => self.subject_rule(
                            now,
                            &rule,
                            f,
                            "The node was removed from the cluster.",
                        ),
                        None => continue,
                    }
                }
                // 실행 기록이 TPM과 맞지 않는 노드(계획 170-2)
                AlertCondition::NodeExecLogTampered => {
                    match exec_log_findings(self.cluster(), &rule.spec, nodes) {
                        Some(f) => self.subject_rule(
                            now,
                            &rule,
                            f,
                            "The node was removed from the cluster.",
                        ),
                        None => continue,
                    }
                }
                // 서명을 기다리는 인증서(계획 171): 요청을 읽지 못하면 그대로 둔다.
                AlertCondition::CaRequestWaiting => {
                    match ca_request_findings(self.cluster(), &rule.spec, nodes) {
                        Some(f) => self.subject_rule(
                            now,
                            &rule,
                            f,
                            "The node was removed from the cluster.",
                        ),
                        None => continue,
                    }
                }
                // 사라진 GPU·꽉 찬 GPU 풀(계획 94-6): 목록을 읽지 못하면 그대로 둔다.
                AlertCondition::GpuMissing => {
                    match gpu_missing_findings(self.cluster(), &rule.spec, nodes) {
                        Some(f) => {
                            self.subject_rule(now, &rule, f, "The node or GPU pool was removed.")
                        }
                        None => continue,
                    }
                }
                AlertCondition::GpuPoolExhausted => {
                    match gpu_pool_exhausted_findings(self.cluster()) {
                        Some(f) => self.subject_rule(now, &rule, f, "The GPU pool was deleted."),
                        None => continue,
                    }
                }
                AlertCondition::BackupJobFailed => self.backup_failed(now, &rule),
                // 백업 저장소(계획 68 §10.5·§6): 목록을 읽지 못하면 그대로 둔다.
                AlertCondition::BackupVerifyFailed => match verify_findings(self.cluster()) {
                    Some(f) => self.subject_rule(now, &rule, f, "The backup was deleted."),
                    None => continue,
                },
                // 의심 백업(계획 78 §5.2): 목록을 읽지 못하면 그대로 둔다.
                AlertCondition::BackupSuspicious => match suspicion_findings(self.cluster()) {
                    Some(f) => self.subject_rule(now, &rule, f, "The backup was deleted."),
                    None => continue,
                },
                // 복구 시험 실패(계획 108 §6): 끝난 시험마다, `failed`면 참. 시험을 지우면 풀린다.
                AlertCondition::RecoveryCheckFailed => {
                    match recovery_check_findings(self.cluster()) {
                        Some(f) => {
                            self.subject_rule(now, &rule, f, "The recovery check was deleted.")
                        }
                        None => continue,
                    }
                }
                AlertCondition::RecoveryProofFailed | AlertCondition::RecoveryProofOverdue => {
                    match proof_findings(
                        self.cluster(),
                        &rule.spec.condition,
                        crate::auth::unix_now(),
                    ) {
                        Some(f) => self.subject_rule(
                            now,
                            &rule,
                            f,
                            "The recovery proof was deleted or turned off.",
                        ),
                        None => continue,
                    }
                }
                AlertCondition::RansomwareSuspected => match ransomware_findings(self.cluster()) {
                    Some(mut f) => {
                        f.retain(|(vm, _, _)| rule.spec.applies_to_vm(&vm.name));
                        self.subject_rule(now, &rule, f, "The incident was closed.")
                    }
                    None => continue,
                },
                AlertCondition::VmTrustViolated => match vm_trust_findings(self.cluster()) {
                    Some(f) => self.subject_rule(
                        now,
                        &rule,
                        f,
                        "The VM no longer runs on an untrusted node.",
                    ),
                    None => continue,
                },
                AlertCondition::RemediationWaiting => match waiting_findings(self.cluster()) {
                    Some(f) => self.subject_rule(
                        now,
                        &rule,
                        f,
                        "The proposal is no longer waiting for approval.",
                    ),
                    None => continue,
                },
                AlertCondition::BackupStoreUnavailable => {
                    match store_findings(self.cluster(), nodes) {
                        Some(f) => {
                            self.subject_rule(now, &rule, f, "The backup store was deleted.")
                        }
                        None => continue,
                    }
                }
                // ACME 주문이 이어 실패함(계획 73 §11.2): 목록을 읽지 못하면 그대로 둔다.
                AlertCondition::CertificateRenewFailed { failures } => {
                    match renew_findings(self.cluster(), failures) {
                        Some(f) => self.subject_rule(now, &rule, f, "The certificate was deleted."),
                        None => continue,
                    }
                }
                // 적용 묶음 드리프트(계획 73 §12.5 — 리더 DriftChecker가 status에 쓴 것): 목록을 읽지 못하면 그대로 둔다.
                // 토큰 만료(계획 88 §13): 목록을 읽지 못하면 그대로 둔다.
                AlertCondition::TokenExpiring { days } => {
                    match token_findings(self.cluster(), days, crate::auth::unix_now()) {
                        Some(f) => self.subject_rule(now, &rule, f, "The token was deleted."),
                        None => continue,
                    }
                }
                // 원격 토큰(계획 122 §5): 원격 상태의 `token`. 목록을 읽지 못하면 그대로 둔다.
                AlertCondition::RemoteTokenExpiring { days } => {
                    match remote_token_findings(self.cluster(), days, crate::auth::unix_now()) {
                        Some(f) => self.subject_rule(now, &rule, f, "The remote was deleted."),
                        None => continue,
                    }
                }
                // 영역의 SAML 인증서·SCIM 토큰(계획 193): 목록을 읽지 못하면 그대로 둔다.
                AlertCondition::RealmCredentialExpiring { days } => {
                    match realm_findings(self.cluster(), days, crate::auth::unix_now()) {
                        Some(f) => self.subject_rule(now, &rule, f, "The realm was deleted."),
                        None => continue,
                    }
                }
                // 토큰 재사용(계획 122 §3.4): 재사용 표시가 있는 토큰마다.
                AlertCondition::TokenReuseDetected => match reuse_findings(self.cluster()) {
                    Some(f) => self.subject_rule(now, &rule, f, "The token was deleted."),
                    None => continue,
                },
                AlertCondition::ApplySetDrift => match drift_findings(self.cluster()) {
                    Some(f) => self.subject_rule(now, &rule, f, "The apply set was deleted."),
                    None => continue,
                },
                // 복구 계획의 RPO(계획 76 §3.4 — 리더가 1분마다 센 `status.protection`): 목록을 읽지 못하면 그대로 둔다.
                AlertCondition::DrRpoExceeded { .. } => {
                    match rpo_findings(self.cluster(), &rule.spec.condition) {
                        Some(f) => {
                            self.subject_rule(now, &rule, f, "The recovery plan was deleted.")
                        }
                        None => continue,
                    }
                }
                AlertCondition::DrRunFailed { .. } => self.dr_run_failed(now, &rule),
                // HA 대비(계획 81 §3.7): HA 관리자의 마지막 미리 고르기. 복구 중이거나 낡았으면 그대로 둔다.
                AlertCondition::HaCapacityInsufficient { level } => match self.ha_readiness() {
                    Some(r) => self.subject_rule(
                        now,
                        &rule,
                        ha_capacity_findings(&rule, level, &r),
                        "The node is no longer an HA node.",
                    ),
                    None => continue,
                },
                // 용량 예측(계획 81 §3.7): 아직 받지 못했으면 그대로 두고, 이번 예측에 빠진 노드·풀의 경보와 노드가 빠진
                // 예측의 클러스터 경보도 그대로 둔다.
                AlertCondition::CapacityRunway {
                    days,
                    ref resources,
                } => match &runway {
                    Some(f) => {
                        let cluster = self
                            .cluster()
                            .list::<ClusterSpec>()
                            .ok()
                            .and_then(|(_, c)| c.into_iter().next())
                            .map(|c| (c.id, c.shown_name().to_string()));
                        let found = runway_left(&rule, days, resources, f, cluster);
                        let left: HashMap<String, f64> = found
                            .iter()
                            .filter_map(|(s, _, _, d)| Some((s.key(rule.id), (*d)? as f64)))
                            .collect();
                        let findings = found.into_iter().map(|(s, h, d, _)| (s, h, d)).collect();
                        let (mut status, out) = self.subject_rule_keeping(
                            now,
                            &rule,
                            findings,
                            "The node or pool was removed.",
                            |s| runway_unknown(f, s),
                        );
                        // 남은 날(계획 120 — 홈 "약 N일 남음")
                        for a in &mut status.active {
                            if let Some(d) = left.get(&a.key()) {
                                a.value = Some(*d);
                            }
                        }
                        (status, out)
                    }
                    None => continue,
                },
                // 클러스터 안 sanlock host_id 겹침(계획 91-4 §9.6): 노드 상태의 공유 VG. 목록을 읽지 못하면 그대로 둔다.
                AlertCondition::PoolLockHostConflict => {
                    match lock_host_findings(self.cluster(), nodes) {
                        Some(f) => {
                            self.subject_rule(now, &rule, f, "The storage pool was deleted.")
                        }
                        None => continue,
                    }
                }
                AlertCondition::PoolPathDown => match path_down_findings(self.cluster(), nodes) {
                    Some(f) => self.subject_rule(now, &rule, f, "The storage pool was deleted."),
                    None => continue,
                },
                // CephFS의 MDS가 모자람(계획 194): Ceph 상태 `fs_trouble`
                AlertCondition::CephFsDown | AlertCondition::CephFsNoStandby => {
                    match ceph_fs_findings(self.cluster(), &rule.spec.condition, nodes) {
                        Some(f) => {
                            self.subject_rule(now, &rule, f, "The storage pool was deleted.")
                        }
                        None => continue,
                    }
                }
                // S3 게이트웨이가 답하지 않음(계획 195): Ceph 상태 `rgw`·`rgw_down`과 노드의 온라인
                AlertCondition::S3Down | AlertCondition::S3GatewayDown => {
                    match s3_findings(self.cluster(), &rule.spec, &rule.spec.condition, nodes) {
                        Some(f) => self.subject_rule(
                            now,
                            &rule,
                            f,
                            "S3 was disabled or the gateway was removed.",
                        ),
                        None => continue,
                    }
                }
                // S3 버킷(계획 195 2부): 버킷의 상태와 접근 키의 기한
                AlertCondition::BucketNearlyFull => match bucket_full_findings(self.cluster()) {
                    Some(f) => self.subject_rule(now, &rule, f, "The bucket was deleted."),
                    None => continue,
                },
                AlertCondition::BucketKeyExpiring => {
                    match bucket_key_findings(self.cluster(), now) {
                        Some(f) => self.subject_rule(now, &rule, f, "The bucket was deleted."),
                        None => continue,
                    }
                }
                // 공유 폴더(계획 194 2부): 폴더의 상태와 VM 상태 `failed_shares`
                AlertCondition::ShareNearlyFull => match share_full_findings(self.cluster()) {
                    Some(f) => self.subject_rule(now, &rule, f, "The shared folder was deleted."),
                    None => continue,
                },
                AlertCondition::ShareFailed => {
                    match share_failed_findings(self.cluster(), &rule.spec) {
                        Some(f) => self.subject_rule(
                            now,
                            &rule,
                            f,
                            "The VM was deleted or no longer uses a shared folder.",
                        ),
                        None => continue,
                    }
                }
                // 오버커밋 한도 넘침(계획 86): 노드·VM·설정으로 스케줄러와 같은 셈. 목록을 읽지 못하면 그대로 둔다.
                AlertCondition::OvercommitExceeded { resource } => {
                    match crate::overcommit_api::limits_inventory(self.cluster()) {
                        Ok(inv) => {
                            let f = crate::overcommit_api::exceeded_findings(
                                &rule.spec, resource, &inv,
                            );
                            self.subject_rule(
                                now,
                                &rule,
                                f,
                                "The node was removed from the cluster.",
                            )
                        }
                        Err(_) => continue,
                    }
                }
                // 재해 뒤 돌아온 운영 쪽(리뷰 1): 계획의 `source_fence_pending`과 원격 상태(리더 RemotePoller)
                AlertCondition::DrSourceReturned { .. } => {
                    match source_returned(self.cluster(), &rule.spec.condition) {
                        Some(f) => {
                            self.subject_rule(now, &rule, f, "The recovery plan was deleted.")
                        }
                        None => continue,
                    }
                }
                // 연속 복제가 잇달아 실패함(계획 196)
                AlertCondition::DrReplicaFailed { .. } => {
                    match replica_findings(self.cluster(), &rule.spec.condition) {
                        Some(f) => {
                            self.subject_rule(now, &rule, f, "The recovery plan was deleted.")
                        }
                        None => continue,
                    }
                }
                // 하드웨어 이벤트(계획 82 §7.4): 노드마다 새 이벤트를 한 번
                AlertCondition::HwEvent { level } => {
                    let f = self.hw_event_findings(&rule, level, nodes, now);
                    self.sdn_rule(now, &rule, f)
                }
                // 하드웨어 조건(계획 82 §7.4): 노드 레코드의 요약으로 부품마다. 오프라인·유지 보수 노드의 경보는 그대로 두되
                // 되풀이하지 않는다(낡은 요약).
                ref c if c.is_hw() => {
                    let (f, quiet) = hw_rule_findings(&rule, nodes);
                    let (status, mut out) = self.sdn_rule(now, &rule, f);
                    out.retain(|p| {
                        p.state != NotificationState::Firing
                            || !quiet.contains(&p.alert.subject.key(rule.id))
                    });
                    (status, out)
                }
                // HA 검사 관찰(계획 82 §8.4): 새 `ha-check-observe` 기록 Task마다 한 번. 목록을 읽지 못하면 그대로 둔다.
                AlertCondition::HaCheckObserved => {
                    match self.observed_findings(&rule, nodes, now) {
                        Some(f) => self.sdn_rule(now, &rule, f),
                        None => continue,
                    }
                }
                // 전원 꺼짐(계획 82): 리더가 오프라인 노드의 BMC로 읽은 전원
                AlertCondition::NodePowerOff => {
                    let f = self.power_findings(&rule, nodes);
                    self.sdn_rule(now, &rule, f)
                }
                // 링크 조건(계획 75 §3.4): 노드 상태의 포트·본딩. 영향을 읽지 못하면 그대로 둔다.
                ref c if c.is_link() => match self.link_findings(&rule, nodes, &mut link_world) {
                    Some((f, quiet)) => {
                        let (status, mut out) = self.sdn_rule(now, &rule, f);
                        // 오프라인·유지보수 노드의 경보는 그대로 두되 되풀이하지 않는다(낡은 상태 — 노드 꺼짐은 `node_offline`).
                        out.retain(|p| {
                            p.state != NotificationState::Firing
                                || !quiet.contains(&p.alert.subject.key(rule.id))
                        });
                        (status, out)
                    }
                    None => continue,
                },
                // 조건 트리(계획 82): 잎마다 위 판정을 대상별로 모아 평가한다. 목록을 읽지 못하면 그대로 둔다.
                ref c if c.is_tree() => {
                    match self.leader_tree(now, &rule, nodes, sdn.as_ref(), observed.as_ref()) {
                        Some((status, out, keys)) => {
                            timed.extend(keys);
                            (status, out)
                        }
                        None => {
                            timed.extend(
                                self.leader_timers
                                    .keys()
                                    .filter(|k| k.starts_with(&rule.id.to_string()))
                                    .cloned()
                                    .collect::<Vec<_>>(),
                            );
                            continue;
                        }
                    }
                }
                ref c if c.is_sdn() => {
                    // 입력을 읽지 못했으면 그대로 둔다(빈 입력으로 보면 경보를 알림 없이 뺀다).
                    let Some(world) = &sdn else { continue };
                    let findings = orbivisor_types::alert::sdn::evaluate(
                        &rule.spec,
                        &world.inputs(nodes, observed.as_ref(), self.last_observed.as_ref(), now),
                    );
                    self.sdn_rule(now, &rule, findings)
                }
                _ => continue,
            };
            if status == rule.status {
                self.send(out, now);
                continue;
            }
            match self
                .cluster()
                .update_status_checked::<AlertRuleSpec>(rule.id, rule.revision, &status)
                .await
            {
                Ok(_) => self.send(out, now),
                // 그사이 규칙이 바뀌었으면 다음 tick에 다시 본다.
                Err(e) => {
                    tracing::debug!(rule = %rule.name, error = %e, "cannot store leader alerts")
                }
            }
        }
        // 사라진 대상·규칙의 잎 타이머는 잊는다.
        self.leader_timers.retain(|k, _| timed.contains(k));
        if let Some(o) = observed {
            self.last_observed = Some(merge_hosting(self.last_observed.as_ref(), o));
        }
    }

    /// 리더 자리 조건 트리 하나(계획 82 §3.3): 대상마다 평가해 [`advance`]로 진행한다. 세 번째 값은 이 tick에 잰 타이머의
    /// 경보 키다. 잎의 목록을 읽지 못하면 None이다.
    fn leader_tree(
        &mut self,
        now: i64,
        rule: &AlertRule,
        nodes: &[Node],
        sdn: Option<&SdnWorld>,
        observed: Option<&SdnObservations>,
    ) -> Option<(AlertRuleStatus, Vec<Pending>, Vec<String>)> {
        let verdicts = if rule.spec.enabled {
            let power = self.power.snapshot();
            let world = LeaderWorld {
                cluster: &self.state.cluster,
                nodes,
                power: Some(&power),
                sdn: sdn.map(|w| w.inputs(nodes, observed, self.last_observed.as_ref(), now)),
                powered_on: self.state.placement.read().powered_on,
            };
            trees::leader_verdicts(&world, rule.id, &rule.spec, &mut self.leader_timers, now)?
        } else {
            Vec::new()
        };
        let keys = verdicts.iter().map(|(s, _)| s.key(rule.id)).collect();
        let (status, out) = tree_rule(now, rule, verdicts, self.resolve_after_ms);
        Some((status, out, keys))
    }

    /// 기본 안전 규칙(계획 79 §2)을 한 번 깐다: 모든 노드가 `alert-safety`를 알면 설정 표지(`status.alerts`)에 아직 깐
    /// 것으로 적히지 않은 기본 규칙만 만들고(같은 이름이 있으면 건너뜀) 표지를 쓴다. 표지에 적힌 이름은 다시 깔지 않으므로 지운
    /// 규칙은 다시 생기지 않는다. 계획 82부터 표지는 깐 이름 목록(`defaults`)이라 뒤 판이 더한 기본 규칙만 한 번 더 깔린다 —
    /// 목록은 모든 노드가 `rule-builder`를 알 때만 쓴다(옛 노드는 그 칸을 풀지 못함). 목록이 비었으면 계획 79·81 표지
    /// (`defaults_installed`·`capacity_defaults_installed`)로 깐 이름을 읽는다([`installed_defaults`]). 쓰기가 실패하면 다음
    /// tick에 다시 한다(이미 만든 것은 이름으로 건너뛴다).
    ///
    /// 용량 규칙 둘(계획 81)은 모든 노드가 `capacity-forecast`를, 하드웨어 규칙 넷(계획 82 §7.5)은 `hardware-health`를, host_id
    /// 겹침(계획 91-4)은 `lvm-shared-identity`를 알 때만 깐다(그 전에는 옛 노드가 조건을 풀지 못한다 — 다음에 모두 알면 그때 한 번). 섞인 판(계획 81 노드가 있음)에서는 계획
    /// 81 리더처럼 두 표지만 쓴다. SDN 자동 관리 규칙(계획 92 `default-sdn-auto-failed`)은 `sdn-builtin`을 알 때 이름 목록으로 한
    /// 번 깐다(이미 기본 규칙이 깔린 클러스터에도 — 따로 표지를 두지 않는다).
    async fn install_defaults(&mut self, nodes: &[Node]) {
        use orbivisor_types::alert::{
            DEFAULT_RULE_LABEL, PLAN79_DEFAULT_RULES, default_safety_rules,
        };
        use orbivisor_types::node::{
            ALERT_SAFETY, API_TOKEN_POLICY, AUDIT_CHAIN, AUDIT_HARDENING, CA_LOCK,
            CAPACITY_FORECAST, DISK_ENCRYPTION, DPM, EVPN_ZONE, EXEC_WATCH, FC_SAN, GPU, HA_FLAP,
            HARDWARE_HEALTH, HOST_TRUST, KERNEL_IPAM, LOCKDOWN, LVM_SHARED_IDENTITY, OVERCOMMIT,
            PORT_MIRROR, ROUTER_BGP, RULE_BUILDER, SAN_CONNECT, SDN_BUILTIN, SEALED_SECRETS,
            SECURITY_ADVISORIES, USB_REDIRECT, VM_FT, WIRE_ENCRYPTION, all_have,
        };
        if !all_have(nodes, ALERT_SAFETY) {
            return;
        }
        let Ok(settings) = crate::settings::current(self.cluster()) else {
            return;
        };
        let listed = all_have(nodes, RULE_BUILDER);
        let capacity = all_have(nodes, CAPACITY_FORECAST);
        let hardware = all_have(nodes, HARDWARE_HEALTH);
        let overcommit = all_have(nodes, OVERCOMMIT);
        let sdn_builtin = all_have(nodes, SDN_BUILTIN);
        let lvm_identity = all_have(nodes, LVM_SHARED_IDENTITY);
        let san_connect = all_have(nodes, SAN_CONNECT);
        let dpm = all_have(nodes, DPM);
        let gpu = all_have(nodes, GPU);
        let disk_encryption = all_have(nodes, DISK_ENCRYPTION);
        let lockdown = all_have(nodes, LOCKDOWN);
        let host_trust = all_have(nodes, HOST_TRUST);
        let exec_watch = all_have(nodes, EXEC_WATCH);
        let ca_lock = all_have(nodes, CA_LOCK);
        let sealed_secrets = all_have(nodes, SEALED_SECRETS);
        let wire_encryption = all_have(nodes, WIRE_ENCRYPTION);
        let port_mirror = all_have(nodes, PORT_MIRROR);
        let router_bgp = all_have(nodes, ROUTER_BGP);
        let evpn = all_have(nodes, EVPN_ZONE);
        let kernel_ipam = all_have(nodes, KERNEL_IPAM);
        let ha_flap = all_have(nodes, HA_FLAP);
        let token_policy = all_have(nodes, API_TOKEN_POLICY);
        let saml_scim = all_have(nodes, orbivisor_types::node::SAML_SCIM);
        let audit_chain = all_have(nodes, AUDIT_CHAIN);
        let advisories = all_have(nodes, SECURITY_ADVISORIES);
        let audit_hardening = all_have(nodes, AUDIT_HARDENING);
        let vm_ft = all_have(nodes, VM_FT);
        let usb = all_have(nodes, USB_REDIRECT);
        let fc = all_have(nodes, FC_SAN);
        let ceph_fs = all_have(nodes, orbivisor_types::node::CEPH_FS);
        let ceph_s3 = all_have(nodes, orbivisor_types::node::CEPH_S3);
        let shares = all_have(nodes, orbivisor_types::node::SHARED_FOLDERS);
        let buckets = all_have(nodes, orbivisor_types::node::S3_BUCKETS);
        let replication = all_have(nodes, orbivisor_types::node::DR_REPLICATION);
        let proofs = all_have(nodes, orbivisor_types::node::RECOVERY_PROOF);
        let ransomware = all_have(nodes, orbivisor_types::node::RANSOMWARE_GUARD);
        let remediation = all_have(nodes, orbivisor_types::node::AI_REMEDIATION);
        let trust = all_have(nodes, orbivisor_types::node::TRUST_PLACEMENT);
        let reclaim = all_have(nodes, orbivisor_types::node::MEMORY_RECLAIM);
        let eligible = |spec: &AlertRuleSpec| {
            (hardware || !spec.condition.is_hardware())
                && (capacity || !spec.condition.is_capacity())
                && (overcommit || !spec.condition.is_overcommit())
                && (sdn_builtin || !spec.condition.is_sdn_auto())
                && (lvm_identity || !spec.condition.is_lvm_shared_identity())
                && (san_connect || !spec.condition.is_san_connect())
                && (dpm || !spec.condition.is_dpm())
                && (gpu || !spec.condition.is_gpu())
                && (disk_encryption || !spec.condition.is_disk_encryption())
                && (lockdown || !spec.condition.is_lockdown())
                && (host_trust || !spec.condition.is_host_trust())
                && (exec_watch || !spec.condition.is_exec_watch())
                && (ca_lock || !spec.condition.is_ca_lock())
                && (sealed_secrets || !spec.condition.is_sealed_secrets())
                && (wire_encryption || !spec.condition.is_wire_encryption())
                && (port_mirror || !spec.condition.is_port_mirror())
                && (router_bgp || !spec.condition.is_router_bgp())
                && (evpn || !spec.condition.is_evpn())
                && (kernel_ipam || !spec.condition.is_kernel_dhcp())
                && (ha_flap || !spec.condition.is_ha_flap())
                && (token_policy || !spec.condition.is_token_policy())
                && (saml_scim || !spec.condition.is_realm_credential())
                && (audit_chain || !spec.condition.is_audit_chain())
                && (advisories || !spec.condition.is_security_advisory())
                && (audit_hardening || !spec.condition.is_audit_hardening())
                && (usb || !spec.condition.is_usb())
                && (fc || !spec.condition.is_fc())
                && (ceph_fs || !spec.condition.is_ceph_fs())
                && (ceph_s3 || !spec.condition.is_ceph_s3())
                && (shares || !spec.condition.is_share())
                && (buckets || !spec.condition.is_bucket())
                && (replication || !spec.condition.is_dr_replication())
                && (proofs || !spec.condition.is_recovery_proof())
                && (ransomware || !spec.condition.is_ransomware())
                && (remediation || !spec.condition.is_remediation())
                && (trust || !spec.condition.is_trust_placement())
                && (reclaim || !spec.condition.is_memory_reclaim())
                && (vm_ft || !spec.condition.is_ft())
        };
        let mark = settings.status.alerts.clone().unwrap_or_default();
        // 쓸 표지: 계획 79·81 표지는 깐 만큼(용량은 모두 알 때만 — 옛 노드는 그 칸을 풀지 못함), 이름 목록은 모두 알 때만.
        let next_mark = |a: &mut orbivisor_types::settings::AlertsStatus| {
            if listed {
                let mut names = installed_defaults(a);
                for (name, spec) in default_safety_rules() {
                    if eligible(&spec) && !names.iter().any(|n| n == name) {
                        names.push(name.to_string());
                    }
                }
                a.defaults = names;
            }
            a.defaults_installed = true;
            a.capacity_defaults_installed |= capacity;
        };
        let installed = installed_defaults(&mark);
        let wanted: Vec<_> = default_safety_rules()
            .into_iter()
            .filter(|(name, _)| !installed.iter().any(|n| n == name))
            .filter(|(name, spec)| {
                listed || PLAN79_DEFAULT_RULES.contains(name) || spec.condition.is_capacity()
            })
            .filter(|(_, spec)| eligible(spec))
            .collect();
        // 모든 기본 규칙을 깔 수 있어야 끝이다. 기능을 뒤늦게 알린 노드의 규칙은 그때 깐다.
        let done = listed
            && default_safety_rules()
                .iter()
                .all(|(_, spec)| eligible(spec));
        // 깔 것이 없고 표지도 그대로면 끝(아직 깔 수 없는 규칙이 남았으면 다음에 다시 본다).
        let mut same = mark.clone();
        next_mark(&mut same);
        if wanted.is_empty() && same == mark {
            self.defaults_done = done;
            return;
        }
        let mut created = Vec::new();
        for (name, spec) in wanted {
            match self.cluster().get_by_name::<AlertRuleSpec>(name) {
                Ok(Some(_)) => continue,
                Ok(None) => {}
                Err(_) => return,
            }
            let mut rule = orbivisor_types::resource::Resource::new(name, spec);
            rule.labels
                .insert(DEFAULT_RULE_LABEL.to_string(), "true".to_string());
            match self.cluster().create(&rule).await {
                Ok(_) => created.push(name),
                Err(orbivisor_cluster::ClusterError::Rejected(
                    orbivisor_cluster::types::Rejection::NameTaken { .. },
                )) => {}
                Err(e) => {
                    tracing::debug!(rule = name, error = %e, "cannot add a default alert rule");
                    return;
                }
            }
        }
        let marked = crate::settings::write_status(self.cluster(), |s| {
            let a = s.alerts.get_or_insert_default();
            next_mark(a);
        })
        .await;
        match marked {
            Ok(_) => {
                self.defaults_done = done;
                tracing::info!(
                    created = created.len(),
                    "installed the default alert rules (shown on screen until a notification target is attached)"
                );
            }
            Err(e) => {
                tracing::debug!(error = ?e, "cannot mark the default alert rules as installed")
            }
        }
    }

    /// 기본 안전 규칙과 겹친 권하는 규칙 걷기: 앞 판의 "SDN 경보 켜기"·SDN 자동 관리가 만든 `sdn-quorum-lost`는
    /// `default-sdn-quorum-lost`(계획 79)와 같은 사건에 한 번 더 울린다([`orbivisor_types::alert::sdn::COVERED_BY_DEFAULT`]).
    /// 권하는 그대로(대상만 다름)이고 같은 조건의 기본 규칙이 켜져 있으면 대상을 기본 규칙에 더하고(16개를 넘으면 둔다) 지운다.
    /// 손으로 고친 것은 둔다. 지우면 감사 기록에 시스템 동작으로 남긴다. 저장 자료형은 그대로라 표지 없이 리더 엔진마다 한 번 본다(지운 뒤는 다시 생기지 않는다). 겹친
    /// 규칙만 있고 기본 규칙이 없으면(아직 깔지 않음·지움) 기다린다.
    async fn fold_covered_rules(&mut self) {
        use orbivisor_types::alert::MAX_RULE_TARGETS;
        use orbivisor_types::alert::sdn::{COVERED_BY_DEFAULT, default_rules};
        // 겹친 규칙이 있는데 기본 규칙이 아직 없으면(깔기 전) 다음 tick에 다시 본다.
        let mut waiting = false;
        for (name, default) in COVERED_BY_DEFAULT {
            let Ok(dup) = self.cluster().get_by_name::<AlertRuleSpec>(name) else {
                return;
            };
            let Some(dup) = dup else { continue };
            let Ok(keep) = self.cluster().get_by_name::<AlertRuleSpec>(default) else {
                return;
            };
            let Some(keep) = keep else {
                waiting = true;
                continue;
            };
            let recommended = default_rules(&dup.spec.targets)
                .into_iter()
                .find(|(n, _)| n == name)
                .map(|(_, spec)| spec);
            if recommended.as_ref() != Some(&dup.spec)
                || !keep.spec.enabled
                || keep.spec.condition != dup.spec.condition
            {
                continue;
            }
            let mut spec = keep.spec.clone();
            for t in &dup.spec.targets {
                if !spec.targets.contains(t) {
                    spec.targets.push(t.clone());
                }
            }
            if spec.targets.len() > MAX_RULE_TARGETS {
                continue;
            }
            if spec != keep.spec {
                let moved = self
                    .cluster()
                    .update_spec(keep.id, Some(keep.revision), keep.labels.clone(), &spec)
                    .await;
                if let Err(e) = moved {
                    tracing::debug!(rule = default, error = %e, "cannot move alert targets to the default rule");
                    return;
                }
            }
            if let Err(e) = self
                .cluster()
                .delete::<AlertRuleSpec>(dup.id, Some(dup.revision))
                .await
            {
                tracing::debug!(rule = name, error = %e, "cannot remove a duplicate alert rule");
                return;
            }
            tracing::info!(
                rule = name,
                kept = default,
                "removed an alert rule that the default rule already covers"
            );
            // 사용자가 보던 규칙이 사라지므로 감사 기록에 남긴다(시스템 동작).
            self.state.audit.record(crate::audit::system_entry(
                "alert-rule.fold",
                orbivisor_types::audit::AuditTarget {
                    kind: "alert-rules".into(),
                    key: name.to_string(),
                },
                format!(
                    "removed duplicate alert rule {name}; {default} covers it (targets moved: {})",
                    dup.spec.targets.join(",")
                ),
            ));
        }
        self.covered_folded = !waiting;
    }

    /// HA 관리자의 마지막 N+1 판정(같은 프로세스의 게시판). 아직 없거나 복구 중이거나 낡았으면 `None`이다(경보를 그대로 둔다).
    fn ha_readiness(&self) -> Option<HaReadiness> {
        let report = self
            .state
            .placement
            .read()
            .ha?
            .report(crate::auth::unix_now());
        if report.stale {
            return None;
        }
        report.readiness
    }

    /// `capacity_runway`의 예측: 받은 것이 없거나 1시간이 지났으면 뒤에서 받기 시작하고(기본 창, 비율은 설정
    /// `overcommit` — 없으면 기본, 계획 86 — `GET /forecast`와 같은 캐시), 마지막으로 받은 것을 돌려준다. 받지 못하면 5분 뒤
    /// 다시 해 본다.
    async fn runway_forecast(&mut self) -> Option<Arc<ForecastResponse>> {
        use orbivisor_types::forecast::DEFAULT_WINDOW;
        let now = std::time::Instant::now();
        if self
            .runway
            .fetching
            .as_ref()
            .is_some_and(|h| h.is_finished())
            && let Some(h) = self.runway.fetching.take()
        {
            match h.await {
                Ok(Ok(f)) => {
                    self.runway.last = Some(f);
                    self.runway.next_at = Some(now + RUNWAY_EVERY);
                }
                Ok(Err(e)) => {
                    tracing::debug!(error = ?e, "cannot compute the capacity forecast for alerts");
                    self.runway.next_at = Some(now + RUNWAY_RETRY);
                }
                Err(e) => {
                    tracing::debug!(error = %e, "the capacity forecast for alerts stopped");
                    self.runway.next_at = Some(now + RUNWAY_RETRY);
                }
            }
        }
        if self.runway.fetching.is_none() && self.runway.next_at.is_none_or(|t| now >= t) {
            let state = self.state.clone();
            self.runway.fetching = Some(tokio::spawn(async move {
                crate::forecast::effective(&state, DEFAULT_WINDOW, None).await
            }));
        }
        self.runway.last.clone()
    }

    /// 부하 분산 프록시들이 본 것: 뒤에서 15초마다 묻고 마지막 답을 돌려준다(느린 노드가 다른 경보를 막지 않게).
    async fn lb_proxies(
        &mut self,
        lbs: &[orbivisor_types::load_balancer::LoadBalancer],
    ) -> Option<Vec<LbProxyTraffic>> {
        let now = std::time::Instant::now();
        let reads = &mut self.proxies;
        if let Some((at, h)) = reads.asking.take_if(|(_, h)| h.is_finished())
            && let Ok(Some(seen)) = h.await
        {
            reads.last = Some((at, seen));
        }
        let due = |at: std::time::Instant| now - at >= PROXIES_EVERY;
        if reads.asking.is_none() && reads.last.as_ref().is_none_or(|(at, _)| due(*at)) {
            let (state, lbs) = (self.state.clone(), lbs.to_vec());
            let ask = async move {
                crate::load_balancers::metrics::proxies(&state, &lbs)
                    .await
                    .ok()
            };
            reads.asking = Some((now, tokio::spawn(ask)));
        }
        let fresh = |(at, _): &&(std::time::Instant, _)| now - *at < PROXIES_STALE;
        reads
            .last
            .as_ref()
            .filter(fresh)
            .map(|(_, seen)| seen.clone())
    }

    /// 지금 임기의 SDN 관찰(리더 OvnSync가 이 프로세스에 둔 것). 다른 임기의 것은 쓰지 않는다(§11 — 새 리더의 첫
    /// 관찰까지 관찰 조건을 평가하지 않음).
    fn observed(&self) -> Option<SdnObservations> {
        let term = self.cluster().leader_term()?;
        self.state
            .ovn
            .as_ref()?
            .observations
            .get()
            .filter(|o| o.term == term)
    }

    /// SDN 조건의 Raft 입력. 하나라도 읽지 못하면 None이다.
    fn sdn_world(&self) -> Option<SdnWorld> {
        read_sdn_world(self.cluster())
    }

    /// 링크 규칙 하나(계획 75 §3.4)의 대상: 노드의 끊긴 포트(`node_link_down`)·저하된 본딩(`bond_degraded`)마다 하나 —
    /// 경보 키에 포트가 들어가 포트마다 따로다. 문구는 [`physical::describe`]·[`physical::describe_bond`](그 노드만
    /// [`physical::build`]한 영향). 오프라인·유지보수 노드의 상태는 낡았거나 일부러 바꾸는 중이므로 그 노드의 경보는 새로
    /// 내지도 풀지도 되풀이하지도 않는다(돌려주는 두 번째 값이 되풀이하지 않을 경보 키 — 노드 꺼짐은 `node_offline`이
    /// 알린다). 노드가 기억하는 포트(계획 75 리뷰 2)는 주소를 잃거나 사라져도 장애로 나오므로 pending이 firing으로
    /// 이어진다. 기억에도 목록에도 없는 포트(지운 본딩·VLAN, 운영자가 잊은 포트)의 경보는 풀린다. 이미 울린
    /// `bond_degraded`는 본딩이 끊긴 동안 그대로 둔다(끊김은 `node_link_down`이 따로 알림 — "해소"를 보내지 않게).
    /// 다시 올라온 포트는 거짓으로 보아 해제 규칙(60초)을 따른다. 네트워크·VM을 읽지 못하면 None이다.
    fn link_findings(
        &self,
        rule: &AlertRule,
        nodes: &[Node],
        world: &mut Option<LinkWorld>,
    ) -> Option<(Vec<SdnFinding>, HashSet<String>)> {
        let mut out = Vec::new();
        let mut quiet = HashSet::new();
        for node in nodes.iter().filter(|n| rule.spec.applies_to_node(&n.name)) {
            let mine: Vec<_> = rule
                .status
                .active
                .iter()
                .filter(|a| a.subject.id == node.id && a.subject.port.is_some())
                .collect();
            if !node.status.online || node.spec.maintenance {
                for a in mine {
                    quiet.insert(a.subject.key(rule.id));
                    out.push(SdnFinding {
                        subject: a.subject.clone(),
                        holds: None,
                        detail: None,
                    });
                }
                continue;
            }
            if world.is_none() {
                *world = Some(LinkWorld {
                    networks: self.cluster().list::<NetworkSpec>().ok()?.1,
                    vms: self.cluster().list::<VmSpec>().ok()?.1,
                });
            }
            let w = world.as_ref().expect("just read");
            // 속도 낮아짐(계획 82 `speed_drop`): 끊긴 포트가 아니면서 기억한 속도보다 낮게 붙은 포트
            let drops: Vec<physical::SpeedDrop> = match &rule.spec.condition {
                AlertCondition::NodeLinkDown {
                    ports,
                    role,
                    speed_drop: true,
                } => physical::speed_drops(node, *role, ports.as_deref()),
                _ => Vec::new(),
            };
            let faults: Vec<_> = match &rule.spec.condition {
                AlertCondition::NodeLinkDown { ports, role, .. } => {
                    physical::link_faults(node, *role, ports.as_deref(), &w.networks)
                }
                _ => physical::bond_faults(node)
                    .into_iter()
                    .filter(|f| {
                        f.severity == FaultSeverity::Degraded
                            || mine
                                .iter()
                                .any(|a| a.subject.port.as_ref() == Some(&f.port))
                    })
                    .collect(),
            };
            let ports = physical::ports(node);
            out.extend(
                mine.iter()
                    .filter(|a| {
                        !faults
                            .iter()
                            .any(|f| a.subject.port.as_ref() == Some(&f.port))
                            && !drops
                                .iter()
                                .any(|d| a.subject.port.as_ref() == Some(&d.port))
                    })
                    .map(|a| {
                        let port = a.subject.port.as_deref().unwrap_or_default();
                        let gone = !ports.iter().any(|p| p.name == port);
                        SdnFinding {
                            subject: a.subject.clone(),
                            holds: Some(false),
                            detail: gone.then(|| format!("{port} is no longer on {}", node.name)),
                        }
                    }),
            );
            out.extend(
                drops
                    .iter()
                    .filter(|d| !faults.iter().any(|f| f.port == d.port))
                    .map(|d| SdnFinding {
                        subject: AlertSubject {
                            kind: SubjectKind::Node,
                            id: node.id,
                            name: node.name.clone(),
                            node: Some(node.name.clone()),
                            port: Some(d.port.clone()),
                            component: None,
                        },
                        holds: Some(true),
                        detail: Some(format!("{} on {}", d.describe(), node.name)),
                    }),
            );
            if faults.is_empty() {
                continue;
            }
            let topology = physical::build(std::slice::from_ref(node), &w.networks, &w.vms);
            let (impacts, listed) = topology
                .nodes
                .first()
                .map(|n| (n.impact.as_slice(), n.ports.as_slice()))
                .unwrap_or_default();
            for f in faults {
                // 본딩 경보는 본딩의 영향, 없으면(구성 포트가 끊김) 그 본딩에 든 포트의 영향
                let impact = impacts.iter().find(|i| i.port == f.port).or_else(|| {
                    impacts
                        .iter()
                        .find(|i| i.bond.as_deref() == Some(f.port.as_str()))
                });
                let bond = listed
                    .iter()
                    .find(|p| p.name == f.port && p.kind == PortKind::Bond);
                let detail = match (bond, impact) {
                    (Some(b), _) => physical::describe_bond(&node.name, b, impact),
                    (None, Some(i)) => physical::describe(&node.name, i),
                    (None, None) => physical::describe(
                        &node.name,
                        &Impact {
                            port: f.port.clone(),
                            severity: f.severity,
                            bond: f.bond.clone(),
                            missing: false,
                            bridges: Vec::new(),
                            underlay: false,
                            uses: Vec::new(),
                            networks: Vec::new(),
                            vms: 0,
                            vm_ids: Vec::new(),
                        },
                    ),
                };
                out.push(SdnFinding {
                    subject: AlertSubject {
                        kind: SubjectKind::Node,
                        id: node.id,
                        name: node.name.clone(),
                        node: Some(node.name.clone()),
                        port: Some(f.port.clone()),
                        component: None,
                    },
                    holds: Some(true),
                    detail: Some(detail),
                });
            }
        }
        Some((out, quiet))
    }

    /// `hw_event` 규칙 하나(계획 82): 노드의 마지막 하드웨어 이벤트(`level` 이상)가 이 리더가 본 것보다 새로우면 참(한 번).
    /// 리더가 처음 보는 이벤트는 1분 안의 것만 알린다(리더가 바뀔 때 지난 이벤트를 다시 보내지 않게).
    fn hw_event_findings(
        &mut self,
        rule: &AlertRule,
        level: orbivisor_types::alert::HwLevel,
        nodes: &[Node],
        now: i64,
    ) -> Vec<SdnFinding> {
        let mut out = Vec::new();
        for node in nodes.iter().filter(|n| rule.spec.applies_to_node(&n.name)) {
            let Some(Some((at, text))) = hw::last_event(level, node) else {
                continue;
            };
            let secs = (at / 1000) as u64;
            let key = (rule.id, node.id);
            let new = match self.hw_events_seen.insert(key, secs) {
                Some(seen) => secs > seen,
                None => now - at <= HW_EVENT_FRESH_MS,
            };
            if new {
                out.push(SdnFinding {
                    subject: AlertSubject {
                        kind: SubjectKind::Node,
                        id: node.id,
                        name: node.name.clone(),
                        node: Some(node.name.clone()),
                        port: None,
                        component: None,
                    },
                    holds: Some(true),
                    detail: Some(text),
                });
            }
        }
        out
    }

    /// `ha_check_observed` 규칙 하나(계획 82 §8.4): 이 리더가 본 것보다 뒤에 끝난 관찰 기록 Task(`ha-check-observe`)마다 그 노드를
    /// 대상으로 참(한 번). 리더가 처음 보는 기록은 1분 안의 것만 알린다(리더가 바뀔 때 지난 기록을 다시 보내지 않게).
    fn observed_findings(
        &mut self,
        rule: &AlertRule,
        nodes: &[Node],
        now: i64,
    ) -> Option<Vec<SdnFinding>> {
        let (_, tasks) = self
            .cluster()
            .list::<orbivisor_types::task::TaskSpec>()
            .ok()?;
        let seen = self.ha_observed_seen.get(&rule.id).copied();
        let mut latest = seen.unwrap_or(0);
        let mut out = Vec::new();
        for t in &tasks {
            let TaskOp::HaCheckObserve {
                check,
                would,
                detail,
                ..
            } = &t.spec.op
            else {
                continue;
            };
            let Some(at) = t.status.finished_at else {
                continue;
            };
            latest = latest.max(at);
            let new = match seen {
                Some(seen) => at > seen,
                None => now - at as i64 <= HW_EVENT_FRESH_MS,
            };
            let Some(node) = nodes.iter().find(|n| n.id == t.spec.node) else {
                continue;
            };
            if !new || !rule.spec.applies_to_node(&node.name) {
                continue;
            }
            out.push(SdnFinding {
                subject: AlertSubject {
                    kind: SubjectKind::Node,
                    id: node.id,
                    name: node.name.clone(),
                    node: Some(node.name.clone()),
                    port: None,
                    component: None,
                },
                holds: Some(true),
                detail: Some(format!(
                    "HA check {check} (observe mode) would {would}: {detail}"
                )),
            });
        }
        self.ha_observed_seen.insert(rule.id, latest);
        Some(out)
    }

    /// `node_power_off` 규칙 하나(계획 82): 온라인 노드는 거짓, 오프라인 노드는 리더가 읽은 전원(꺼짐 참, 켜짐 거짓, 모름).
    /// 유지 보수·위트니스 노드는 보지 않는다.
    fn power_findings(&self, rule: &AlertRule, nodes: &[Node]) -> Vec<SdnFinding> {
        nodes
            .iter()
            .filter(|n| rule.spec.applies_to_node(&n.name))
            .filter(|n| !n.spec.maintenance && !n.spec.witness)
            .map(|n| {
                let (holds, detail) = if n.status.online {
                    (Some(false), None)
                } else {
                    match self.power.get(n.id) {
                        Some(seen) => (seen.holds(), Some(seen.text())),
                        None => (None, None),
                    }
                };
                SdnFinding {
                    subject: AlertSubject {
                        kind: SubjectKind::Node,
                        id: n.id,
                        name: n.name.clone(),
                        node: Some(n.name.clone()),
                        port: None,
                        component: None,
                    },
                    holds,
                    detail,
                }
            })
            .collect()
    }

    /// SDN 규칙 하나(계획 67 §11)를 본 결과로 진행한다. 대상 키가 겹치는 발견은 처음 것만 본다([`unique_subjects`]). 상태 조건은 [`advance`](값을 모르면 단계를 그대로), 이벤트
    /// (`sdn_gateway_failover`)는 참인 대상마다 한 번 보낸다. 대상이 사라진(라우터·노드를 지움, 중앙이 아니게 됨) `firing`
    /// 경보는 해제로 알린다. 끈 규칙은 알림 없이 비운다. 링크 규칙(계획 75)도 이 길이다.
    fn sdn_rule(
        &mut self,
        now: i64,
        rule: &AlertRule,
        findings: Vec<SdnFinding>,
    ) -> (AlertRuleStatus, Vec<Pending>) {
        let mut status = rule.status.clone();
        let mut out = Vec::new();
        if rule.spec.condition.is_event() {
            status.active.clear();
            if rule.spec.enabled {
                for f in damp_events(&mut self.events_sent, rule, findings, now) {
                    out.push(Pending {
                        alert: event_alert(rule, f.subject, now),
                        rule: rule.clone(),
                        state: NotificationState::Event,
                        detail: f.detail,
                    });
                }
            }
            return (status, out);
        }
        let mut current: HashMap<String, ActiveAlert> =
            status.active.iter().map(|a| (a.key(), a.clone())).collect();
        let mut active = Vec::new();
        if rule.spec.enabled {
            for f in unique_subjects(rule.id, findings) {
                let before = current.remove(&f.subject.key(rule.id));
                let seen = f.holds.map(|h| Observation::new(h, None));
                let (after, notice) = advance(
                    rule.id,
                    &rule.spec,
                    &f.subject,
                    before.clone(),
                    seen,
                    now,
                    self.resolve_after_ms,
                );
                if let Some(mut a) = after.clone() {
                    a.subject = f.subject.clone();
                    active.push(a);
                }
                if let Some(notice) = notice
                    && let Some(alert) = after.or(before)
                {
                    out.push(Pending {
                        rule: rule.clone(),
                        alert,
                        state: notice_state(notice),
                        detail: (notice != Notice::Resolve).then_some(f.detail).flatten(),
                    });
                }
            }
            for (_, a) in current {
                if rule.spec.send_resolved && a.state == AlertState::Firing {
                    out.push(Pending {
                        rule: rule.clone(),
                        alert: a,
                        state: NotificationState::Resolved,
                        detail: Some("The subject no longer applies to this condition.".into()),
                    });
                }
            }
        }
        active.sort_by_key(|a| a.key());
        status.active = active;
        (status, out)
    }

    fn node_offline(
        &self,
        now: i64,
        rule: &AlertRule,
        nodes: &[Node],
    ) -> (orbivisor_types::alert::AlertRuleStatus, Vec<Pending>) {
        let mut status = rule.status.clone();
        let mut current: HashMap<String, ActiveAlert> =
            status.active.iter().map(|a| (a.key(), a.clone())).collect();
        let mut active = Vec::new();
        let mut out = Vec::new();
        if rule.spec.enabled {
            for node in nodes
                .iter()
                .filter(|n| !n.spec.maintenance && rule.spec.applies_to_node(&n.name))
            {
                let subject = AlertSubject {
                    kind: SubjectKind::Node,
                    id: node.id,
                    name: node.name.clone(),
                    node: Some(node.name.clone()),
                    port: None,
                    component: None,
                };
                let before = current.remove(&subject.key(rule.id));
                let seen = Observation::new(!node.status.online, None);
                let (after, notice) = advance(
                    rule.id,
                    &rule.spec,
                    &subject,
                    before.clone(),
                    Some(seen),
                    now,
                    self.resolve_after_ms,
                );
                if let Some(a) = &after {
                    active.push(a.clone());
                }
                if let Some(notice) = notice
                    && let Some(alert) = after.or(before)
                {
                    // 리더가 BMC로 읽은 전원(계획 82 §7.4 — 펜싱 설정이 있는 노드만 읽는다)
                    let detail = (notice != Notice::Resolve && !node.status.online)
                        .then(|| self.power.get(node.id).unwrap_or(PowerSeen::Reading).text());
                    out.push(Pending {
                        rule: rule.clone(),
                        alert,
                        state: notice_state(notice),
                        detail,
                    });
                }
            }
        }
        // 지운 노드의 `firing` 경보는 해제로 알린다(설계 §11). 유지 보수·거르기·끈 규칙은 알림 없이 뺀다.
        for (_, a) in current {
            let removed = !nodes.iter().any(|n| n.id == a.subject.id);
            if removed
                && rule.spec.enabled
                && rule.spec.send_resolved
                && a.state == AlertState::Firing
            {
                out.push(Pending {
                    rule: rule.clone(),
                    alert: a,
                    state: NotificationState::Resolved,
                    detail: Some("The node was removed from the cluster.".into()),
                });
            }
        }
        active.sort_by_key(|a| a.key());
        status.active = active;
        (status, out)
    }

    /// 대상마다 참·거짓을 본 상태 조건(`for_secs`·해제 규칙은 [`advance`]). 목록에서 사라진 대상의 `firing` 경보는
    /// `gone`과 함께 해제로 알린다. 끈 규칙은 알림 없이 비운다.
    fn subject_rule(
        &self,
        now: i64,
        rule: &AlertRule,
        findings: Vec<(AlertSubject, bool, Option<String>)>,
        gone: &str,
    ) -> (orbivisor_types::alert::AlertRuleStatus, Vec<Pending>) {
        let mut status = rule.status.clone();
        let mut current: HashMap<String, ActiveAlert> =
            status.active.iter().map(|a| (a.key(), a.clone())).collect();
        let mut active = Vec::new();
        let mut out = Vec::new();
        if rule.spec.enabled {
            for (subject, holds, detail) in findings {
                let before = current.remove(&subject.key(rule.id));
                let (after, notice) = advance(
                    rule.id,
                    &rule.spec,
                    &subject,
                    before.clone(),
                    Some(Observation::new(holds, None)),
                    now,
                    self.resolve_after_ms,
                );
                if let Some(a) = &after {
                    active.push(a.clone());
                }
                if let Some(notice) = notice
                    && let Some(alert) = after.or(before)
                {
                    out.push(Pending {
                        rule: rule.clone(),
                        alert,
                        state: notice_state(notice),
                        detail: (notice != Notice::Resolve).then_some(detail).flatten(),
                    });
                }
            }
            for (_, a) in current {
                if rule.spec.send_resolved && a.state == AlertState::Firing {
                    out.push(Pending {
                        rule: rule.clone(),
                        alert: a,
                        state: NotificationState::Resolved,
                        detail: Some(gone.into()),
                    });
                }
            }
        }
        active.sort_by_key(|a| a.key());
        status.active = active;
        (status, out)
    }

    /// [`Self::subject_rule`]과 같되, 이번에 보지 못한 대상(`missing` — 닿지 않은 노드 등)의 경보는 그대로 둔다(풀림을
    /// 알리지 않음).
    fn subject_rule_keeping(
        &self,
        now: i64,
        rule: &AlertRule,
        findings: Vec<(AlertSubject, bool, Option<String>)>,
        gone: &str,
        missing: impl Fn(&AlertSubject) -> bool,
    ) -> (orbivisor_types::alert::AlertRuleStatus, Vec<Pending>) {
        let (mut status, mut out) = self.subject_rule(now, rule, findings, gone);
        if !rule.spec.enabled {
            return (status, out);
        }
        let kept: Vec<ActiveAlert> = rule
            .status
            .active
            .iter()
            .filter(|a| missing(&a.subject) && !status.active.iter().any(|b| b.key() == a.key()))
            .cloned()
            .collect();
        out.retain(|p| {
            p.state != NotificationState::Resolved || !kept.iter().any(|a| a.key() == p.alert.key())
        });
        status.active.extend(kept);
        status.active.sort_by_key(|a| a.key());
        (status, out)
    }

    fn backup_failed(
        &self,
        now: i64,
        rule: &AlertRule,
    ) -> (orbivisor_types::alert::AlertRuleStatus, Vec<Pending>) {
        let mut out = Vec::new();
        // 읽지 못하면 그대로 둔다(빈 목록으로 보면 알린 기록을 잊어 다시 알린다).
        let Ok((_, jobs)) = self.cluster().list::<BackupJobSpec>() else {
            return (rule.status.clone(), out);
        };
        let mut status = rule.status.clone();
        status.active.clear();
        // 끈 동안에도 알린 것으로 적어 둔다(다시 켰을 때 끈 동안의 실패를 보내지 않게).
        let failed = new_failures(&mut status.notified, &jobs, created_ms(rule.id));
        if !rule.spec.enabled {
            return (status, out);
        }
        for job in failed {
            let Some(run) = &job.status.last_run else {
                continue;
            };
            let mut detail = format!(
                "Backup job {} finished with {} of {} backups failed",
                job.name,
                run.failed,
                run.ok + run.failed
            );
            for e in job.status.errors.iter().take(5) {
                detail.push_str(&format!("\n- {}: {}", e.vm, e.error));
            }
            let subject = AlertSubject {
                kind: SubjectKind::BackupJob,
                id: job.id,
                name: job.name.clone(),
                node: None,
                port: None,
                component: None,
            };
            out.push(Pending {
                alert: event_alert(rule, subject, now),
                rule: rule.clone(),
                state: NotificationState::Event,
                detail: Some(detail),
            });
        }
        (status, out)
    }

    /// DR 실행이 `failed`·`partial`로 끝나면 한 번 알린다(이벤트, `backup_failed`처럼 `status.notified`에 실행 id를
    /// 적는다 — 규칙을 만들기 전에 끝난 실행과 지운 실행은 알리지 않고 잊는다). 도는 실행이 [`dr::STALL_SECS`] 넘게
    /// 나아가지 않으면 "stalled"로도 한 번 알린다(같은 멈춤에 한 번 — `notified`에 음수 시각으로 적고, 다시 나아갔다 멈추면
    /// 또 알린다).
    fn dr_run_failed(
        &self,
        now: i64,
        rule: &AlertRule,
    ) -> (orbivisor_types::alert::AlertRuleStatus, Vec<Pending>) {
        let mut out = Vec::new();
        // 읽지 못하면 그대로 둔다(빈 목록으로 보면 알린 기록을 잊어 다시 알린다).
        let Ok((_, runs)) = self.cluster().list::<DrRunSpec>() else {
            return (rule.status.clone(), out);
        };
        let mut status = rule.status.clone();
        status.active.clear();
        let failed = new_run_failures(&mut status.notified, &runs, created_ms(rule.id));
        let stalled = new_stalls(&mut status.notified, &runs, now / 1000);
        if !rule.spec.enabled {
            return (status, out);
        }
        for run in stalled
            .into_iter()
            .filter(|r| rule.spec.condition.applies_to_plan(&r.spec.plan_name))
        {
            let mut detail = format!(
                "DR run {} of plan {} stalled: no progress for {} min",
                run.name,
                run.spec.plan_name,
                u64::try_from(now / 1000)
                    .unwrap_or(0)
                    .saturating_sub(run.status.progress_at.max(run.status.started_at))
                    / 60
            );
            for s in run
                .status
                .steps
                .iter()
                .filter(|s| s.last_error.is_some())
                .take(5)
            {
                detail.push_str(&format!(
                    "\n- {}: {}",
                    s.vm,
                    s.last_error.as_deref().unwrap_or_default()
                ));
            }
            detail.push_str(&format!(
                "\nPlan: {}\nRun: /dr-runs/{}",
                plan_path(&run.spec.plan_name),
                run.id
            ));
            let subject = AlertSubject {
                kind: SubjectKind::RecoveryPlan,
                id: run.spec.plan,
                name: run.spec.plan_name.clone(),
                node: None,
                port: None,
                component: None,
            };
            out.push(Pending {
                alert: event_alert(rule, subject, now),
                rule: rule.clone(),
                state: NotificationState::Event,
                detail: Some(detail),
            });
        }
        for run in failed
            .into_iter()
            .filter(|r| rule.spec.condition.applies_to_plan(&r.spec.plan_name))
        {
            let bad: Vec<&orbivisor_types::dr::DrStep> = run
                .status
                .steps
                .iter()
                .filter(|s| matches!(s.phase, DrPhase::Failed | DrPhase::TimedOut))
                .collect();
            let what = match run.spec.kind {
                DrRunKind::Test => "test failover",
                DrRunKind::FailoverPlanned => "planned failover",
                DrRunKind::FailoverDisaster => "disaster failover",
                DrRunKind::Cleanup => "test cleanup",
            };
            let verb = match run.status.state {
                DrRunState::Partial => "finished partially",
                DrRunState::Cancelled => "was cancelled",
                _ => "failed",
            };
            let mut detail = format!(
                "DR {what} {} of plan {} {verb}: {} of {} VMs failed",
                run.name,
                run.spec.plan_name,
                bad.len(),
                run.status.steps.len()
            );
            if let Some(e) = &run.status.error {
                detail.push_str(&format!("\n{e}"));
            }
            for s in bad.iter().take(5) {
                let why = match s.phase {
                    DrPhase::TimedOut => "timed out".to_string(),
                    _ => s.error.clone().unwrap_or_else(|| "failed".into()),
                };
                detail.push_str(&format!("\n- {}: {why}", s.vm));
            }
            if bad.len() > 5 {
                detail.push_str(&format!("\n- +{} more", bad.len() - 5));
            }
            detail.push_str(&dr_run_warnings(run));
            detail.push_str(&format!(
                "\nPlan: {}\nRun: /dr-runs/{}",
                plan_path(&run.spec.plan_name),
                run.id
            ));
            let subject = AlertSubject {
                kind: SubjectKind::RecoveryPlan,
                id: run.spec.plan,
                name: run.spec.plan_name.clone(),
                node: None,
                port: None,
                component: None,
            };
            out.push(Pending {
                alert: event_alert(rule, subject, now),
                rule: rule.clone(),
                state: NotificationState::Event,
                detail: Some(detail),
            });
        }
        (status, out)
    }

    /// 장부에 둔다(`persist`면 파일에 먼저 쓴다). 파일에 쓰지 못하면 경고하고 메모리에는 둔다.
    async fn save(&mut self, new: NodeAlertState, persist: bool) {
        let book = self.book.clone();
        let stored = tokio::task::spawn_blocking(move || {
            book.store(new.clone(), persist).or_else(|e| {
                book.store(new, false)?;
                Err(e)
            })
        })
        .await;
        match stored {
            Ok(Ok(())) if persist => self.persisted_at = self.clock.now_ms(),
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::warn!(error = %e, "cannot write the alert state file"),
            Err(e) => tracing::warn!(error = %e, "cannot write the alert state file"),
        }
    }

    /// 알림을 규칙의 대상마다 대기열에 넣는다. 켜진 무음(계획 111-2)에 맞는 알림은 보내지 않는다 — 울림의 첫 알림을
    /// 삼켰으면 기억해 두고([`Self::release_silenced`]), 알린 적 없는 경보의 해제는 보내지 않는다.
    fn send(&mut self, out: Vec<Pending>, now: i64) {
        if out.is_empty() {
            return;
        }
        let silences = self.silences();
        let cluster = cluster_name(self.cluster());
        for p in out {
            let key = p.alert.key();
            if p.state == NotificationState::Resolved && self.silenced.remove(&key).is_some() {
                continue;
            }
            if let Some(s) = silenced_by(&silences, &p.rule.name, &p.alert.subject, now) {
                if p.state == NotificationState::Firing {
                    self.silenced.insert(key, p.rule.id);
                }
                tracing::debug!(rule = %p.rule.name, subject = %p.alert.subject.label(),
                    silence = %s.name, "an alert notification is silenced");
                continue;
            }
            let n = Arc::new(Notification {
                cluster: cluster.clone(),
                state: p.state,
                severity: p.rule.spec.severity,
                rule: Some(p.rule.name.clone()),
                condition: Some(p.rule.spec.condition.kind().into()),
                // 조건 트리(계획 82)만 식 한 줄과 맞은 조건을 싣는다(단일 조건 규칙의 알림은 그대로).
                expression: p.rule.spec.condition.is_tree().then(|| {
                    orbivisor_types::alert::expr::print_rule(
                        &p.rule.spec.condition,
                        p.rule.spec.for_secs,
                    )
                }),
                matched: if p.state == NotificationState::Firing {
                    p.alert.matched.clone()
                } else {
                    Vec::new()
                },
                subject: Some(p.alert.subject.clone()),
                value: p.alert.value,
                threshold: p.rule.spec.condition.threshold(),
                since: Some(p.alert.since),
                at: now,
                detail: p.detail,
            });
            for target in &p.rule.spec.targets {
                self.sender.enqueue(target, n.clone());
            }
        }
    }
}

/// 검증이 실패한 백업(`status.verify.state == failed`)마다 참. 저장소 백업만 본다.
/// `hw_event`가 처음 보는(리더가 바뀐 뒤) 이벤트를 알릴 만큼 새로운지(ms)
const HW_EVENT_FRESH_MS: i64 = 60_000;

/// 하나짜리 하드웨어 규칙(계획 82 §3.4)의 대상: 노드마다 맞는 부품 하나에 경보 하나(`AlertSubject.component` — 노드 전체의
/// 것은 부품 없이). 지금 맞지 않는 활성 경보는 거짓(해제 규칙 60초)이다. 요약을 믿을 수 없는 노드(오프라인·유지 보수·요약
/// 없음)의 활성 경보는 모름으로 그대로 두고, 그 가운데 오프라인·유지 보수 노드의 것은 되풀이하지 않는다(두 번째 값).
pub(super) fn hw_rule_findings(
    rule: &AlertRule,
    nodes: &[Node],
) -> (Vec<SdnFinding>, HashSet<String>) {
    let mut out = Vec::new();
    let mut quiet = HashSet::new();
    let c = &rule.spec.condition;
    for node in nodes.iter().filter(|n| rule.spec.applies_to_node(&n.name)) {
        let mine: Vec<&ActiveAlert> = rule
            .status
            .active
            .iter()
            .filter(|a| a.subject.id == node.id)
            .collect();
        let Some(found) = hw::findings(c, node) else {
            for a in mine {
                if !node.status.online || node.spec.maintenance {
                    quiet.insert(a.subject.key(rule.id));
                }
                out.push(SdnFinding {
                    subject: a.subject.clone(),
                    holds: None,
                    detail: None,
                });
            }
            continue;
        };
        let subjects: Vec<(AlertSubject, String)> = found
            .into_iter()
            .map(|f| {
                (
                    AlertSubject {
                        kind: SubjectKind::Node,
                        id: node.id,
                        name: node.name.clone(),
                        node: Some(node.name.clone()),
                        port: None,
                        component: f.component,
                    },
                    f.detail,
                )
            })
            .collect();
        for a in mine {
            if !subjects.iter().any(|(s, _)| *s == a.subject) {
                out.push(SdnFinding {
                    subject: a.subject.clone(),
                    holds: Some(false),
                    detail: None,
                });
            }
        }
        out.extend(subjects.into_iter().map(|(subject, detail)| SdnFinding {
            subject,
            holds: Some(true),
            detail: Some(detail),
        }));
    }
    (out, quiet)
}

pub(super) fn verify_findings(c: &Cluster) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    let (_, backups) = c.list::<BackupSpec>().ok()?;
    Some(
        backups
            .iter()
            .filter(|b| b.status.verify.is_some())
            .map(|b| {
                let v = b.status.verify.as_ref().expect("filtered");
                let failed = v.state == VerifyState::Failed;
                let detail = failed.then(|| {
                    let mut d = format!(
                        "Backup {} failed verification ({} bad chunks)",
                        b.name, v.bad_chunks
                    );
                    if let Some(e) = &v.error {
                        d.push_str(&format!(": {e}"));
                    }
                    d
                });
                let subject = AlertSubject {
                    kind: SubjectKind::Backup,
                    id: b.id,
                    name: b.name.clone(),
                    node: None,
                    port: None,
                    component: None,
                };
                (subject, failed, detail)
            })
            .collect(),
    )
}

/// 끝난 복구 시험마다: `failed`로 끝났으면 참(후보마다 까닭을 자세히). 시험을 지우면 대상이 없어져 풀린다.
pub(super) fn recovery_check_findings(
    c: &Cluster,
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::recovery_check::{CheckState, RecoveryCheckSpec};
    let (_, checks) = c.list::<RecoveryCheckSpec>().ok()?;
    Some(
        checks
            .iter()
            .filter(|k| k.status.state.is_finished())
            .map(|k| {
                let failed = k.status.state == CheckState::Failed;
                let detail = failed.then(|| {
                    let mut d = format!(
                        "Recovery check {} failed: no candidate backup passed",
                        k.name
                    );
                    for a in &k.status.attempts {
                        d.push_str(&format!("\n- {}: {}", a.backup_name, a.detail));
                    }
                    d
                });
                let subject = AlertSubject {
                    kind: SubjectKind::RecoveryCheck,
                    id: k.id,
                    name: k.name.clone(),
                    node: None,
                    port: None,
                    component: None,
                };
                (subject, failed, detail)
            })
            .collect(),
    )
}

/// 켜 둔 복구 증명 일정마다(계획 202): 마지막 시험이 실패한 VM이나 기한이 지난 VM이 있으면 참(이름과 까닭을 자세히).
pub(super) fn proof_findings(
    c: &Cluster,
    condition: &AlertCondition,
    now: u64,
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::recovery_proof::{ProofResult, RecoveryProof, RecoveryProofSpec, overdue};
    /// 글에 적는 VM 수
    const NAMED: usize = 20;
    let vms = c.list::<VmSpec>().ok()?.1;
    let proofs = c.list::<RecoveryProofSpec>().ok()?.1;
    let failed = |p: &RecoveryProof| -> Vec<String> {
        (vms.iter().filter(|vm| p.covers(vm)))
            .filter_map(|vm| {
                let last = p.status.last.get(&vm.id)?;
                (last.result == ProofResult::Failed)
                    .then(|| format!("{}: {}", vm.name, last.detail))
            })
            .collect()
    };
    let finding = |p: &RecoveryProof| {
        let (what, lines) = match condition {
            AlertCondition::RecoveryProofFailed => ("could not be recovered in a test", failed(p)),
            _ => {
                let late = overdue(p, &vms, now);
                (
                    "have no recent proof of recovery",
                    (late.iter())
                        .map(|vm| match p.status.last.get(&vm.id) {
                            Some(last) => format!("{}: {}", vm.name, last.detail),
                            None => format!("{}: not tested yet", vm.name),
                        })
                        .collect(),
                )
            }
        };
        let detail = (!lines.is_empty()).then(|| {
            let mut d = format!("Recovery proof {}: {} VMs {what}", p.name, lines.len());
            for line in lines.iter().take(NAMED) {
                d.push_str(&format!("\n- {line}"));
            }
            d
        });
        let subject = AlertSubject {
            kind: SubjectKind::RecoveryProof,
            id: p.id,
            name: p.name.clone(),
            node: None,
            port: None,
            component: None,
        };
        (subject, detail.is_some(), detail)
    };
    Some(
        proofs
            .iter()
            .filter(|p| p.spec.enabled)
            .map(finding)
            .collect(),
    )
}

/// 랜섬웨어 사건이 있는 VM마다(계획 203): 열린 것이 있으면 참(까닭과, 사람이 할 일이 있으면 그것을 자세히).
pub(super) fn ransomware_findings(
    c: &Cluster,
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::ransomware::{ContainState, RansomwareIncident, RansomwareIncidentSpec};
    let incidents = c.list::<RansomwareIncidentSpec>().ok()?.1;
    let detail = |i: &RansomwareIncident| {
        let contained = match &i.status.containment {
            Some(c) if c.state == ContainState::Held => {
                "\nToo many VMs were contained in the last hour; confirm whether to contain this one."
            }
            Some(c) if c.error.is_some() => "\nThe VM could not be contained.",
            Some(c) if c.state == ContainState::On => "\nThe VM is contained.",
            _ => "",
        };
        format!("VM {}: {}{contained}", i.spec.vm_name, i.status.reason)
    };
    let mut vms: BTreeMap<Uuid, (AlertSubject, bool, Option<String>)> = BTreeMap::new();
    for i in &incidents {
        let subject = AlertSubject {
            kind: SubjectKind::Vm,
            id: i.spec.vm,
            name: i.spec.vm_name.clone(),
            node: None,
            port: None,
            component: None,
        };
        let found = vms.entry(i.spec.vm).or_insert((subject, false, None));
        if i.status.is_open() {
            (found.1, found.2) = (true, Some(detail(i)));
        }
    }
    Some(vms.into_values().collect())
}

/// 신뢰된 노드를 요구하는데 신뢰되지 않은 노드에서 도는 VM마다(계획 205) 참이다. 호스트 신뢰를 (강제로) 껐으면 요구하는 VM 모두다.
pub(super) fn vm_trust_findings(c: &Cluster) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::host_trust::{HostTrustMode, NodeTrustSpec, TrustFolders};
    let mode = crate::settings::current(c).ok()?.spec.host_trust().mode;
    let folders = c.list::<orbivisor_types::folder::FolderSpec>().ok()?.1;
    let folders = TrustFolders::new(&folders);
    let trusts = c.list::<NodeTrustSpec>().ok()?.1;
    let vms = c.list::<orbivisor_types::vm::VmSpec>().ok()?.1;
    let finding = |vm: &orbivisor_types::vm::Vm| {
        let need = folders.requirement(&vm.spec)?;
        let waiting = (vm.spec.node).is_some_and(|n| crate::host_trust::waits_on(vm, n));
        let at = if waiting {
            vm.spec.node
        } else {
            vm.status.node
        };
        let trust = trusts.iter().find(|t| Some(t.id) == at);
        let (broken, why) = match mode {
            HostTrustMode::Off => (
                at.is_some_and(|n| crate::host_trust::runs_on(vm, n)),
                "host trust is off".to_string(),
            ),
            _ => (
                trust.is_some_and(|t| t.status.violating.contains(&vm.id)),
                trust.and_then(|t| t.status.doubt(None)).unwrap_or_default(),
            ),
        };
        let subject = AlertSubject {
            kind: SubjectKind::Vm,
            id: vm.id,
            name: vm.name.clone(),
            node: None,
            port: None,
            component: None,
        };
        let (does, next) = if waiting {
            (
                "does not start",
                "it starts when the node is trusted again, or stop it and start it again to have a trusted node chosen",
            )
        } else if crate::scheduler::cold_only(vm).is_some() {
            (
                "runs",
                "it cannot move while it runs, so stop it and start it again to have a trusted node chosen",
            )
        } else {
            ("runs", "it moves when a trusted node has room")
        };
        let detail = format!(
            "VM {} {does} on node {}, which is not trusted: {why}. {need}; {next}.",
            vm.name,
            trust.map_or("", |t| t.name.as_str()),
        );
        Some((subject, broken, broken.then_some(detail)))
    };
    Some(vms.iter().filter_map(finding).collect())
}

/// 승인을 기다리는 조치 제안마다(계획 204) 참이다.
pub(super) fn waiting_findings(c: &Cluster) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::remediation::{RemediationSpec, RemediationState};
    let (_, all) = c.list::<RemediationSpec>().ok()?;
    let waiting = |r: &orbivisor_types::remediation::Remediation| {
        let proposal = (r.status.proposal.as_ref())
            .filter(|_| r.status.state == RemediationState::Proposed)?;
        let subject = AlertSubject {
            kind: SubjectKind::Remediation,
            id: r.id,
            name: r.name.clone(),
            node: None,
            port: None,
            component: None,
        };
        let detail = format!(
            "{} on {} for the alert {}; approve or reject it within 24 hours.",
            proposal.action.as_str(),
            proposal.target,
            r.spec.alert.rule_name
        );
        Some((subject, true, Some(detail)))
    };
    Some(all.iter().filter_map(waiting).collect())
}

/// 의심 판정이 있는 백업마다: 오탐으로 표시하지 않았으면 참(까닭을 자세히). 표시하면 풀린다.
pub(super) fn suspicion_findings(c: &Cluster) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    let (_, backups) = c.list::<BackupSpec>().ok()?;
    Some(
        backups
            .iter()
            .filter_map(|b| {
                let s = b.status.suspicion.as_ref()?;
                let holds = s.dismissed_at.is_none();
                let detail = holds.then(|| {
                    format!(
                        "Backup {} of VM {} looks like ransomware: {}",
                        b.name, b.spec.vm_name, s.reason
                    )
                });
                let subject = AlertSubject {
                    kind: SubjectKind::Backup,
                    id: b.id,
                    name: b.name.clone(),
                    node: None,
                    port: None,
                    component: None,
                };
                Some((subject, holds, detail))
            })
            .collect(),
    )
}

/// 인증서마다: 이어진 주문 실패가 `failures`번 이상이면 참(마지막 오류를 자세히)
/// 묶음마다: 드리프트 검사가 선언과 다른 객체를 하나라도 찾았으면 참(값은 그 수)
/// 만료가 있는 API 토큰마다 `days`일 안에 만료되는지(`now`는 유닉스 초). 만료가 없는 토큰은 대상이 아니다.
pub(super) fn token_findings(
    c: &Cluster,
    days: u16,
    now: u64,
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    let (_, tokens) = c.list::<orbivisor_types::auth::ApiTokenSpec>().ok()?;
    let window = u64::from(days) * 86_400;
    Some(
        tokens
            .iter()
            .filter_map(|t| {
                let at = t.spec.expires_at?;
                let soon = at <= now.saturating_add(window);
                let subject = AlertSubject {
                    kind: SubjectKind::ApiToken,
                    id: t.id,
                    name: t.name.clone(),
                    node: None,
                    port: None,
                    component: None,
                };
                let detail = soon.then(|| {
                    let left = at.saturating_sub(now) / 86_400;
                    format!("API token {} expires in {left} day(s); rotate it", t.name)
                });
                Some((subject, soon, detail))
            })
            .collect(),
    )
}

/// 원격마다(계획 122 §5): 저장한 토큰이 `days`일 안에 끝나는데 교체가 안 되거나(교체 불가·실패 중), 자동 교체 계열 끝이
/// 30일 안이면 참. 아직 토큰 상태를 읽지 않은 원격은 거짓이다.
pub(super) fn remote_token_findings(
    c: &Cluster,
    days: u16,
    now: u64,
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::alert::ROTATION_END_WARN_SECS;
    let (_, remotes) = c.list::<orbivisor_types::remote::RemoteSpec>().ok()?;
    let window = u64::from(days) * 86_400;
    Some(
        remotes
            .iter()
            .map(|r| {
                let subject = AlertSubject {
                    kind: SubjectKind::Remote,
                    id: r.id,
                    name: r.name.clone(),
                    node: None,
                    port: None,
                    component: None,
                };
                let detail = r.status.token.as_ref().and_then(|t| {
                    let left = |at: u64| at.saturating_sub(now) / 86_400;
                    let stuck = !t.rotatable || t.error.is_some();
                    match (t.expires_at, t.rotation_ends_at) {
                        (Some(at), _) if stuck && at <= now.saturating_add(window) => Some(format!(
                            "the API token of remote {} expires in {} day(s) and is not rotating{}; get a new token (Edit)",
                            r.name,
                            left(at),
                            t.error.as_deref().map(|e| format!(": {e}")).unwrap_or_default()
                        )),
                        (_, Some(end)) if end <= now.saturating_add(ROTATION_END_WARN_SECS) => {
                            Some(format!(
                                "the token rotation of remote {} ends in {} day(s); sign in again to get a new token (Edit)",
                                r.name,
                                left(end)
                            ))
                        }
                        _ => None,
                    }
                });
                (subject, detail.is_some(), detail)
            })
            .collect(),
    )
}

/// SAML 인증서나 SCIM 토큰이 있는 영역마다(계획 193): 둘 가운데 하나라도 마지막 것이 `days`일 안에 만료되면 참. SAML은 등록한 키로 한
/// 서명이면 만료된 인증서여도 받지만, IdP는 만료 앞에 새 인증서로 바꾸므로 그때 로그인이 끊긴다.
pub(super) fn realm_findings(
    c: &Cluster,
    days: u16,
    now: u64,
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::realm::{RealmBackend, RealmSpec};
    let (_, realms) = c.list::<RealmSpec>().ok()?;
    let until = now.saturating_add(u64::from(days) * 86_400);
    let note = |last: Option<u64>, what: &str, fix: &str| {
        let at = last.filter(|at| *at <= until)?;
        Some(if at <= now {
            format!("the {what} has expired; {fix}")
        } else {
            let left = (at - now) / 86_400;
            format!("the {what} expires in {left} day(s); {fix}")
        })
    };
    Some(
        realms
            .into_iter()
            .filter_map(|r| {
                let certificate = match &r.spec.backend {
                    RealmBackend::Saml(saml) => saml
                        .certificates
                        .iter()
                        .filter_map(|pem| crate::saml::certificate_expiry(pem))
                        .filter_map(|at| u64::try_from(at).ok())
                        .max(),
                    RealmBackend::Ldap(_) | RealmBackend::Oidc(_) => None,
                };
                let token = r
                    .spec
                    .scim
                    .as_ref()
                    .and_then(|s| s.tokens.iter().map(|t| t.expires_at).max());
                certificate.or(token)?;
                let notes: Vec<String> = [
                    note(
                        certificate,
                        "SAML signing certificate",
                        "add the next certificate of the identity provider to the realm",
                    ),
                    note(
                        token,
                        "SCIM token",
                        "create a new one and enter it at the identity provider",
                    ),
                ]
                .into_iter()
                .flatten()
                .collect();
                let detail =
                    (!notes.is_empty()).then(|| format!("realm {}: {}", r.name, notes.join("; ")));
                let subject = AlertSubject {
                    kind: SubjectKind::Realm,
                    id: r.id,
                    name: r.name,
                    node: None,
                    port: None,
                    component: None,
                };
                Some((subject, detail.is_some(), detail))
            })
            .collect(),
    )
}

/// 재사용 표시(계획 122 §3.4)가 있는 토큰마다 참
pub(super) fn reuse_findings(c: &Cluster) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    let (_, tokens) = c.list::<orbivisor_types::auth::ApiTokenSpec>().ok()?;
    Some(
        tokens
            .iter()
            .filter_map(|t| {
                let r = t.spec.rotation.as_ref()?;
                let subject = AlertSubject {
                    kind: SubjectKind::ApiToken,
                    id: t.id,
                    name: t.name.clone(),
                    node: None,
                    port: None,
                    component: None,
                };
                let detail = r.reused_at.map(|_| {
                    format!(
                        "rotated API token {} was used after its grace period; its rotation family {} was revoked — the token may have leaked",
                        t.name, r.family
                    )
                });
                Some((subject, detail.is_some(), detail))
            })
            .collect(),
    )
}

/// 공유 LVM 풀마다: 같은 sanlock VG에 같은 host_id를 알린 노드가 둘 이상이면 참(계획 91-4 §9.6 — 겹친 host_id와 노드).
/// 공유 LVM이 아닌 풀은 대상이 아니다.
pub(super) fn lock_host_findings(
    c: &Cluster,
    nodes: &[Node],
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::storage::{PoolBackend, StoragePoolSpec, pool_lock_host_clashes};
    let (_, pools) = c.list::<StoragePoolSpec>().ok()?;
    Some(
        pools
            .iter()
            .filter(|p| matches!(p.spec.backend, PoolBackend::LvmShared { .. }))
            .map(|p| {
                let clashes = pool_lock_host_clashes(p, nodes);
                let subject = AlertSubject {
                    kind: SubjectKind::Pool,
                    id: p.id,
                    name: p.name.clone(),
                    node: None,
                    port: None,
                    component: None,
                };
                let detail = (!clashes.is_empty()).then(|| {
                    let lines: Vec<String> = clashes
                        .iter()
                        .map(|(id, names)| format!("- host_id {id}: {}", names.join(", ")))
                        .collect();
                    format!(
                        "Nodes of storage pool {} use the same lvmlockd host_id; give every host that sees the \
                         volume group its own host_id (lvmlocal.conf local/host_id):\n{}",
                        p.name,
                        lines.join("\n")
                    )
                });
                (subject, !clashes.is_empty(), detail)
            })
            .collect(),
    )
}

/// Orbivisor가 만든 CephFS의 풀마다 `condition`(`ceph_fs_down`·`ceph_fs_no_standby`)이 맞는지(계획 194). 목록을 읽지 못하면 None
pub(super) fn ceph_fs_findings(
    c: &Cluster,
    condition: &AlertCondition,
    nodes: &[Node],
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::ceph::{CEPH_NAME, CephFsTrouble, CephSpec};
    use orbivisor_types::storage::{PoolBackend, StoragePoolSpec};
    let Some(ceph) = c.get_by_name::<CephSpec>(CEPH_NAME).ok()? else {
        return Some(Vec::new());
    };
    let status = &ceph.status;
    let down = matches!(condition, AlertCondition::CephFsDown);
    let wanted = if down {
        CephFsTrouble::NoActive
    } else {
        CephFsTrouble::NoStandby
    };
    let (_, pools) = c.list::<StoragePoolSpec>().ok()?;
    let findings = pools.iter().filter_map(|p| {
        let PoolBackend::Cephfs {
            fs, user: Some(u), ..
        } = &p.spec.backend
        else {
            return None;
        };
        if Some(fs) != status.fs.as_ref() || !orbivisor_types::ceph::is_fs_client_id(u) {
            return None;
        }
        let bad = status.fs_trouble == Some(wanted);
        let mds: Vec<&str> = nodes
            .iter()
            .filter(|n| status.mds.contains(&n.id))
            .map(|n| n.name.as_str())
            .collect();
        let detail = bad.then(|| {
            if down {
                format!(
                    "The file system {fs} has no active metadata server, so storage pool {} does \
                     not respond. Check the ceph-mds service on {}.",
                    p.name,
                    mds.join(", ")
                )
            } else {
                format!(
                    "The file system {fs} has no standby metadata server. If the active one stops, \
                     storage pool {} stops too. Check the ceph-mds service on {}, or add a \
                     metadata server on another node.",
                    p.name,
                    mds.join(", ")
                )
            }
        });
        let subject = AlertSubject {
            kind: SubjectKind::Pool,
            id: p.id,
            name: p.name.clone(),
            node: None,
            port: None,
            component: None,
        };
        Some((subject, bad, detail))
    });
    Some(findings.collect())
}

/// S3를 켠 클러스터에서 `condition`이 맞는지(계획 195): `s3_down`은 클러스터 하나(답하는 게이트웨이가 없음), `s3_gateway_down`은 유지보수
/// 중이 아닌 게이트웨이 노드마다. 꺼진 노드의 게이트웨이도 답하지 않는 것이다. 읽지 못하면 None
pub(super) fn s3_findings(
    c: &Cluster,
    spec: &AlertRuleSpec,
    condition: &AlertCondition,
    nodes: &[Node],
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::ceph::{CEPH_NAME, CephSpec};
    let ceph = c.get_by_name::<CephSpec>(CEPH_NAME).ok()?;
    let Some((s3, status)) = ceph.and_then(|c| Some((c.spec.s3?, c.status))) else {
        return Some(Vec::new());
    };
    let why = |n: &Node| {
        if !n.status.online {
            Some(format!("Node {} is offline.", n.name))
        } else if status.rgw_down.contains(&n.id) {
            Some(format!(
                "The S3 gateway on node {} does not answer on port {}. Check `systemctl status \
                 ceph-radosgw@{}` on that node.",
                n.name,
                s3.port,
                orbivisor_types::s3::rgw_name(&n.name)
            ))
        } else {
            None
        }
    };
    let gateways = || nodes.iter().filter(|n| status.rgw.contains(&n.id));
    if matches!(condition, AlertCondition::S3GatewayDown) {
        let watched = gateways().filter(|n| !n.spec.maintenance && spec.applies_to_node(&n.name));
        let found = watched.map(|n| {
            let detail = why(n);
            (super::trees::node_subject(n), detail.is_some(), detail)
        });
        return Some(found.collect());
    }
    // S3 주소가 있으면 유지보수 중인 노드의 게이트웨이는 답해도 닿을 수 없다.
    let away = |n: &Node| {
        (n.spec.maintenance && !s3.addresses.is_empty())
            .then(|| format!("Node {} is in maintenance and holds no S3 address.", n.name))
    };
    let mut lines: Vec<String> = gateways()
        .filter_map(|n| why(n).or_else(|| away(n)))
        .collect();
    let answers = lines.len() < gateways().count();
    // S3를 켜는 Task가 첫 게이트웨이를 만드는 동안은 멈춘 것이 아니다.
    let starting = || {
        let tasks = c.list::<orbivisor_types::task::TaskSpec>().ok()?.1;
        Some(tasks.iter().any(|t| {
            matches!(
                t.spec.op,
                TaskOp::CephS3Enable { .. } | TaskOp::CephS3Disable
            ) && !t.status.state.is_finished()
        }))
    };
    let down = !answers && !starting()?;
    if status.rgw.is_empty() {
        lines.push(
            "S3 is enabled but no node runs a gateway. Add one with `orbivisorctl ceph rgw add NODE`."
                .into(),
        );
    }
    let detail = down.then(|| {
        format!(
            "No S3 gateway answers, so no bucket can be used.\n{}",
            lines.join("\n")
        )
    });
    let cluster = c.list::<ClusterSpec>().ok()?.1.into_iter().next()?;
    let subject = AlertSubject {
        kind: SubjectKind::Cluster,
        id: cluster.id,
        name: cluster.name,
        node: None,
        port: None,
        component: None,
    };
    Some(vec![(subject, down, detail)])
}

/// 공유 LVM 풀마다 경로가 일부 끊긴 노드(계획 181)
pub(super) fn path_down_findings(
    c: &Cluster,
    nodes: &[Node],
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::storage::{
        PoolBackend, StoragePoolSpec, pool_missing_paths, pool_state_on,
    };
    let (_, pools) = c.list::<StoragePoolSpec>().ok()?;
    Some(
        pools
            .iter()
            .filter(|p| matches!(p.spec.backend, PoolBackend::LvmShared { .. }))
            .map(|p| {
                let missing = pool_missing_paths(p, nodes);
                let mut lines: Vec<String> = missing
                    .iter()
                    .map(|(name, up, all)| format!("- {name}: {up} of {all} paths"))
                    .collect();
                // 준비되었으나 온전하지 않은 노드(보이지 않는 LUN, 묶이지 않은 경로 — 계획 189)
                lines.extend(nodes.iter().filter(|n| n.status.online).filter_map(|n| {
                    let state = pool_state_on(p, n).filter(|s| s.ready)?;
                    Some(format!("- {}: {}", n.name, state.error.as_ref()?))
                }));
                let subject = AlertSubject {
                    kind: SubjectKind::Pool,
                    id: p.id,
                    name: p.name.clone(),
                    node: None,
                    port: None,
                    component: None,
                };
                let detail = (!lines.is_empty()).then(|| {
                    let what = if missing.is_empty() {
                        format!("Some nodes cannot use all of storage pool {}", p.name)
                    } else {
                        format!(
                            "Some nodes lost part of their paths to storage pool {}; it still works on the \
                             remaining paths",
                            p.name
                        )
                    };
                    format!("{what}:\n{}", lines.join("\n"))
                });
                (subject, detail.is_some(), detail)
            })
            .collect(),
    )
}

pub(super) fn drift_findings(c: &Cluster) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    let (_, sets) = c.list::<orbivisor_types::apply_set::ApplySetSpec>().ok()?;
    Some(
        sets.iter()
            .map(|s| {
                let n = s.status.drift.as_ref().map_or(0, |d| d.items.len());
                let subject = AlertSubject {
                    kind: SubjectKind::ApplySet,
                    id: s.id,
                    name: s.name.clone(),
                    node: None,
                    port: None,
                    component: None,
                };
                let detail = (n > 0).then(|| {
                    format!(
                        "Apply set {} drifted: {n} object(s) differ from the declaration",
                        s.name
                    )
                });
                (subject, n > 0, detail)
            })
            .collect(),
    )
}

pub(super) fn renew_findings(
    c: &Cluster,
    failures: u32,
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    let (_, certs) = c.list::<orbivisor_types::acme::CertificateSpec>().ok()?;
    Some(
        certs
            .iter()
            .map(|c| {
                let failing = c.status.failures >= failures;
                let subject = AlertSubject {
                    kind: SubjectKind::Certificate,
                    id: c.id,
                    name: c.name.clone(),
                    node: None,
                    port: None,
                    component: None,
                };
                // 노드마다 인증서는 노드마다 센다(요약 `failures`는 가장 많이 실패한 노드) — 그 노드들을 적는다.
                let detail = failing.then(|| {
                    let nodes: Vec<String> = c
                        .status
                        .node_failures
                        .values()
                        .filter(|f| f.failures >= failures)
                        .map(|f| {
                            format!(
                                "- {} in a row: {}",
                                f.failures,
                                f.error.as_deref().unwrap_or("unknown error")
                            )
                        })
                        .collect();
                    if nodes.is_empty() {
                        format!(
                            "Certificate {} failed {} ACME orders in a row: {}",
                            c.name,
                            c.status.failures,
                            c.status.error.as_deref().unwrap_or("unknown error")
                        )
                    } else {
                        format!(
                            "Certificate {} failed ACME orders on {} node(s):\n{}",
                            c.name,
                            nodes.len(),
                            nodes.join("\n")
                        )
                    }
                });
                (subject, failing, detail)
            })
            .collect(),
    )
}

/// 저장소마다: 이 저장소를 쓰는 온라인 노드 가운데 닿지 않는다고 보고한 노드가 있으면 참(노드 보고
/// `NodeStatus.backup_stores`, 60초마다).
pub(super) fn store_findings(
    c: &Cluster,
    nodes: &[Node],
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    let (_, stores) = c.list::<BackupStoreSpec>().ok()?;
    Some(
        stores
            .iter()
            .map(|s| {
                let failing: Vec<String> = nodes
                    .iter()
                    .filter(|n| n.status.online)
                    .filter_map(|n| {
                        let r = n.status.backup_stores.iter().find(|r| r.store == s.id)?;
                        (!r.ok).then(|| {
                            format!(
                                "- {}: {}",
                                n.name,
                                r.error.as_deref().unwrap_or("unreachable")
                            )
                        })
                    })
                    .collect();
                let subject = AlertSubject {
                    kind: SubjectKind::BackupStore,
                    id: s.id,
                    name: s.name.clone(),
                    node: None,
                    port: None,
                    component: None,
                };
                let detail = (!failing.is_empty()).then(|| {
                    format!(
                        "Backup store {} is unreachable from:\n{}",
                        s.name,
                        failing.join("\n")
                    )
                });
                (subject, !failing.is_empty(), detail)
            })
            .collect(),
    )
}

/// 계획마다(규칙의 `plans`에 드는 것): 보호 상태에 RPO를 지키지 못하는 VM(복구 지점 없음·검증 실패·RPO 넘음)이 있으면
/// 참. RPO 목표가 0(끔)이어도 복구 지점이 없거나 검증에 실패한 VM은 울린다(목표를 끈 것과 보호가 없는 것은 다르다).
/// 문구는 [`dr::rpo_summary`]에 계획 화면의 웹 경로를 붙인다.
pub(super) fn rpo_findings(
    c: &Cluster,
    condition: &AlertCondition,
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    let (_, plans) = c.list::<RecoveryPlanSpec>().ok()?;
    Some(
        plans
            .iter()
            .filter(|p| condition.applies_to_plan(&p.name))
            .map(|p| {
                let detail = dr::rpo_summary(&p.name, p.spec.rpo_target_secs, &p.status.protection)
                    .map(|s| format!("{s}\nPlan: {}", plan_path(&p.name)));
                let subject = AlertSubject {
                    kind: SubjectKind::RecoveryPlan,
                    id: p.id,
                    name: p.name.clone(),
                    node: None,
                    port: None,
                    component: None,
                };
                (subject, detail.is_some(), detail)
            })
            .collect(),
    )
}

/// 계획마다: 재해 장애 조치로 되살린 VM이 운영 쪽에서 아직 멈추지 않았는데(`source_fence_pending`) 운영 클러스터(원격)가
/// 다시 닿으면 참 — 같은 VM이 두 벌 돌 수 있다.
pub(super) fn source_returned(
    c: &Cluster,
    condition: &AlertCondition,
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    let (_, plans) = c.list::<RecoveryPlanSpec>().ok()?;
    let (_, remotes) = c.list::<orbivisor_types::remote::RemoteSpec>().ok()?;
    Some(
        plans
            .iter()
            .filter(|p| condition.applies_to_plan(&p.name))
            .map(|p| {
                let back = !p.status.source_fence_pending.is_empty()
                    && remotes
                        .iter()
                        .any(|r| r.name == p.spec.source && r.status.reachable);
                let detail = back.then(|| {
                    format!(
                        "plan {}: the production cluster {} is reachable again and still runs VMs recovered here: {} — stop them there before both copies serve (POST /dr-plans/{}/actions/fence-source)\nPlan: {}",
                        p.name,
                        p.spec.source,
                        p.status
                            .source_fence_pending
                            .iter()
                            .map(|f| f.vm.as_str())
                            .collect::<Vec<_>>()
                            .join(", "),
                        p.name,
                        plan_path(&p.name)
                    )
                });
                let subject = AlertSubject {
                    kind: SubjectKind::RecoveryPlan,
                    id: p.id,
                    name: p.name.clone(),
                    node: None,
                    port: None,
                    component: None,
                };
                (subject, back, detail)
            })
            .collect(),
    )
}

/// 계획마다: 도는 연속 복제 가운데 잇달아 [`FAILED_ROUNDS`](dr::replica::FAILED_ROUNDS)번 실패했거나 사람이 손대야 하는 것이 있으면 참
pub(super) fn replica_findings(
    c: &Cluster,
    condition: &AlertCondition,
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    let (_, plans) = c.list::<RecoveryPlanSpec>().ok()?;
    let (_, replicas) = c.list::<dr::replica::VmReplicaSpec>().ok()?;
    let plans = plans.iter().filter(|p| condition.applies_to_plan(&p.name));
    let find = |p: &dr::RecoveryPlan| {
        let mine: Vec<_> = replicas.iter().filter(|r| r.spec.plan == p.id).collect();
        let failing: Vec<String> = mine
            .iter()
            .filter(|r| r.is_failing())
            .map(|r| {
                let why = r.status.error.as_deref().unwrap_or("needs attention");
                format!("{}: {why}", r.spec.vm)
            })
            .collect();
        let detail = (!failing.is_empty()).then(|| {
            format!(
                "plan {}: replication of {} of {} VMs is failing ({})\nPlan: {}",
                p.name,
                failing.len(),
                mine.len(),
                failing.join("; "),
                plan_path(&p.name)
            )
        });
        let subject = AlertSubject {
            kind: SubjectKind::RecoveryPlan,
            id: p.id,
            name: p.name.clone(),
            node: None,
            port: None,
            component: None,
        };
        (subject, detail.is_some(), detail)
    };
    Some(plans.map(find).collect())
}

/// 부하 분산 프록시들이 본 것을 쓰는 조건
pub(super) fn on_proxies(c: &AlertCondition) -> bool {
    matches!(
        c,
        AlertCondition::SdnLbMemberDown
            | AlertCondition::SdnLbNoMembers
            | AlertCondition::SdnLbServerErrors { .. }
    )
}

/// SDN 조건의 Raft 입력. 하나라도 읽지 못하면 None이다.
pub(super) fn read_sdn_world(c: &Cluster) -> Option<SdnWorld> {
    let load_balancers = c.list::<LoadBalancerSpec>().ok()?.1;
    Some(SdnWorld {
        lb_certificates: crate::load_balancers::tls::expiries(c, &load_balancers).ok()?,
        load_balancers,
        lb_proxies: None,
        sdn: c.get_by_name::<SdnSpec>(SDN_NAME).ok()?,
        networks: c.list::<NetworkSpec>().ok()?.1,
        routers: c.list::<RouterSpec>().ok()?.1,
        vms: c.list::<VmSpec>().ok()?.1,
    })
}

/// 표지에 깐 것으로 적힌 기본 규칙 이름: 목록이 있으면 그것, 없는데 `defaults_installed`면 계획 79의 규칙(13개). 계획 81의
/// `capacity_defaults_installed`면 용량 규칙 둘도 더한다(계획 81 리더가 깐 것 — 지운 용량 규칙을 다시 만들지 않게).
fn installed_defaults(mark: &orbivisor_types::settings::AlertsStatus) -> Vec<String> {
    use orbivisor_types::alert::{PLAN79_DEFAULT_RULES, PLAN81_DEFAULT_RULES};
    let mut names = mark.defaults.clone();
    let mut add = |list: &[&str]| {
        for n in list {
            if !names.iter().any(|x| x == n) {
                names.push(n.to_string());
            }
        }
    };
    if mark.defaults.is_empty() && mark.defaults_installed {
        add(PLAN79_DEFAULT_RULES);
    }
    if mark.capacity_defaults_installed {
        add(PLAN81_DEFAULT_RULES);
    }
    names
}

/// 이 노드의 공개 리스너가 낼 수 있는 인증서, 내부 노드 인증서, 이 노드의 S3 게이트웨이가 쓰는 인증서(계획 195) 가운데 가장 먼저 끝나는 것까지
/// 남은 날(계획 73 §11.6).
/// 읽을 인증서가 없으면(시험·위트니스) None이다.
pub(super) fn cert_days(state: &AppState) -> Option<f64> {
    let s3 = crate::s3_agent::certificate_expiry(&state.cluster, state.node);
    let own = crate::acme::soonest_expiry(&state.acme);
    (own.into_iter().chain(s3).min())
        .map(|not_after| (not_after - crate::backups::now() as i64) as f64 / 86_400.0)
}

/// 전원 관리 설정이 있는 노드마다(계획 93-6): 단계 `wake_failed`, 또는 `standby`인데 BMC가 켜졌다고 답한 지
/// [`POWERED_ON_ALERT_SECS`](crate::power_manager::POWERED_ON_ALERT_SECS)가 지났으면 참. 목록을 읽지 못하면 None.
pub(super) fn wake_failed_findings(
    c: &Cluster,
    spec: &AlertRuleSpec,
    nodes: &[Node],
    powered_on: &BTreeMap<Uuid, u64>,
    now: i64,
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::dpm::{NodePowerSpec, PowerPhase};
    let (_, powers) = c.list::<NodePowerSpec>().ok()?;
    let now_s = u64::try_from(now / 1000).unwrap_or(0);
    Some(
        powers
            .iter()
            .filter_map(|p| {
                let n = nodes.iter().find(|n| n.id == p.id)?;
                spec.applies_to_node(&n.name).then_some(())?;
                let failed = p.status.phase == PowerPhase::WakeFailed;
                let stuck = p.status.phase == PowerPhase::Standby
                    && powered_on.get(&p.id).is_some_and(|at| {
                        now_s.saturating_sub(*at) >= crate::power_manager::POWERED_ON_ALERT_SECS
                    });
                let detail = if failed {
                    Some(format!(
                        "Node {} did not wake: {}",
                        n.name,
                        p.status
                            .last_error
                            .as_deref()
                            .unwrap_or("no wake method brought it back")
                    ))
                } else {
                    stuck.then(|| format!("Node {} powered on but did not join", n.name))
                };
                let subject = AlertSubject {
                    kind: SubjectKind::Node,
                    id: n.id,
                    name: n.name.clone(),
                    node: Some(n.name.clone()),
                    port: None,
                    component: None,
                };
                Some((subject, failed || stuck, detail))
            })
            .collect(),
    )
}

/// 키 공급자의 KEK를 갖지 못한 노드(계획 103-4): 온라인 노드마다 상태 `crypto.provider_errors`가 비지 않으면 참(값 글은
/// 공급자와 까닭). 꺼진 노드는 상태가 낡아 거짓이다(`node_offline`이 따로 울린다).
pub(super) fn key_provider_findings(
    spec: &AlertRuleSpec,
    nodes: &[Node],
) -> Vec<(AlertSubject, bool, Option<String>)> {
    nodes
        .iter()
        .filter(|n| !n.spec.witness && spec.applies_to_node(&n.name))
        .map(|n| {
            let errors = (n.status.crypto.as_ref())
                .filter(|_| n.status.online)
                .map_or(&[][..], |c| &c.provider_errors[..]);
            let detail = (!errors.is_empty()).then(|| {
                let lines: Vec<String> = errors
                    .iter()
                    .map(|e| format!("- {}: {}", e.provider, e.error))
                    .collect();
                format!(
                    "Node {} does not have the key of these key providers; it cannot start their encrypted VMs:\n{}",
                    n.name,
                    lines.join("\n")
                )
            });
            let subject = AlertSubject {
                kind: SubjectKind::Node,
                id: n.id,
                name: n.name.clone(),
                node: Some(n.name.clone()),
                port: None,
                component: None,
            };
            (subject, !errors.is_empty(), detail)
        })
        .collect()
}

/// 복사하지 못하는 포트 미러링이 있는 온라인 노드(계획 183). 지워졌거나 끝난 미러링의 남은 보고는 세지 않는다. 미러링을 읽지
/// 못하면 None이다.
pub(super) fn mirror_findings(
    cluster: &Cluster,
    spec: &AlertRuleSpec,
    nodes: &[Node],
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    let (_, mirrors) = cluster
        .list::<orbivisor_types::port_mirror::PortMirrorSpec>()
        .ok()?;
    let now = crate::auth::unix_now();
    Some(
        nodes
            .iter()
            .filter(|n| !n.spec.witness && spec.applies_to_node(&n.name))
            .map(|n| {
                let failed: Vec<String> = n
                    .status
                    .mirrors
                    .iter()
                    .filter(|_| n.status.online)
                    .filter_map(|r| {
                        let m = mirrors.iter().find(|m| m.id == r.id)?;
                        let error = r.error.as_ref().filter(|_| !m.spec.expired(now))?;
                        Some(format!("{:?}: {error}", m.name))
                    })
                    .collect();
                let detail =
                    (!failed.is_empty()).then(|| format!("Port mirror {}.", failed.join("; ")));
                let subject = AlertSubject {
                    kind: SubjectKind::Node,
                    id: n.id,
                    name: n.name.clone(),
                    node: Some(n.name.clone()),
                    port: None,
                    component: None,
                };
                (subject, !failed.is_empty(), detail)
            })
            .collect(),
    )
}

/// BGP 세션이 끊긴 라우터의 게이트웨이인 온라인 노드(계획 184). BGP를 껐거나 이웃에서 뺀 것의 남은 보고는 세지 않는다. 라우터를
/// 읽지 못하면 None이다.
pub(super) fn bgp_findings(
    cluster: &Cluster,
    spec: &AlertRuleSpec,
    nodes: &[Node],
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    let (_, routers) = cluster.list::<orbivisor_types::router::RouterSpec>().ok()?;
    let (_, networks) = cluster
        .list::<orbivisor_types::network::NetworkSpec>()
        .ok()?;
    let mut down: BTreeMap<Uuid, Vec<String>> = BTreeMap::new();
    for r in &routers {
        let Some(bgp) = &r.spec.bgp else { continue };
        let mut told = false;
        for n in nodes.iter().filter(|n| n.status.online) {
            let Some(row) = n.status.bgp.iter().find(|b| b.router == r.id) else {
                continue;
            };
            told = true;
            let list = down.entry(n.id).or_default();
            if let Some(e) = &row.error {
                list.push(format!("{:?}: {e}", r.name));
                continue;
            }
            // 보고에 없는 이웃도 끊긴 것이다.
            for p in &bgp.neighbors {
                let ip = p.address.to_canonical();
                let mut all = row.sessions.iter();
                if !all.any(|s| s.established && s.neighbor == ip) {
                    list.push(format!("{:?}: no BGP session with {ip}", r.name));
                }
            }
        }
        // 맡았다고 알린 노드가 없으면 1순위 게이트웨이 노드의 일이다.
        let physnet = (r.spec.external.as_ref())
            .and_then(|e| networks.iter().find(|n| n.name == e.network))
            .and_then(|n| n.spec.physnet());
        if let Some(physnet) = physnet.filter(|_| !told) {
            let candidates = crate::ovn_sync::nb::gateway_candidates(nodes, physnet);
            let ranking = orbivisor_types::sdn::gateway_ranking(r.id, &candidates);
            if let Some((node, _)) = ranking.first() {
                let what = format!("{:?}: no node runs BGP for it", r.name);
                down.entry(*node).or_default().push(what);
            }
        }
    }
    Some(
        nodes
            .iter()
            .filter(|n| !n.spec.witness && spec.applies_to_node(&n.name))
            .map(|n| {
                let failed = down.remove(&n.id).unwrap_or_default();
                let detail = (!failed.is_empty()).then(|| format!("Router {}.", failed.join("; ")));
                let subject = AlertSubject {
                    kind: SubjectKind::Node,
                    id: n.id,
                    name: n.name.clone(),
                    node: Some(n.name.clone()),
                    port: None,
                    component: None,
                };
                (subject, !failed.is_empty(), detail)
            })
            .collect(),
    )
}

/// 설치하지 않은 보안 공지가 있거나, 설치하고 재부팅하지 않아 옛 커널이 도는 노드(계획 199). 확인하지 못한 노드는 울리지 않는다(화면이 까닭을 보인다).
pub(super) fn os_patch_findings(
    spec: &AlertRuleSpec,
    nodes: &[Node],
) -> Vec<(AlertSubject, bool, Option<String>)> {
    let row = |n: &Node| {
        let report = n.status.os_patches.as_ref();
        // 심각도를 모르는 것(apt)도 배포판의 보안 저장소에서 온 것이다.
        let found = (report.map(|r| r.counts)).filter(|c| c.urgent() + c.unrated > 0);
        let waits = report.filter(|r| r.reboot_required).map(|_| {
            format!(
                "Node {} has to be restarted to finish its updates (Administration > Security check & patches).",
                n.name
            )
        });
        let detail = found.map(|c| {
            let what = match c.unrated {
                0 => format!("{} critical and {} important", c.critical, c.high),
                n => n.to_string(),
            };
            format!(
                "Node {} has {what} security updates to install (Administration > Security check & patches, or \
                 orbivisorctl patch nodes).",
                n.name
            )
        });
        let subject = AlertSubject {
            kind: SubjectKind::Node,
            id: n.id,
            name: n.name.clone(),
            node: Some(n.name.clone()),
            port: None,
            component: None,
        };
        let detail = detail.or(waits);
        (subject, detail.is_some(), detail)
    };
    let ours = nodes.iter().filter(|n| !n.spec.witness);
    ours.filter(|n| spec.applies_to_node(&n.name))
        .map(row)
        .collect()
}

/// EVPN 이웃과 하나도 연결되지 않은 온라인 노드(계획 185). evpn 영역이 없으면 모두 거짓이고, 읽지 못하면 None이다.
pub(super) fn evpn_findings(
    cluster: &Cluster,
    spec: &AlertRuleSpec,
    nodes: &[Node],
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::network_zone::NetworkZoneSpec;
    let (_, zones) = cluster.list::<NetworkZoneSpec>().ok()?;
    let on = zones.iter().any(|z| z.spec.evpn.is_some());
    let why = |n: &Node| -> Option<String> {
        if !on || !n.status.online {
            return None;
        }
        let Some(e) = &n.status.evpn else {
            return Some("The node does not run EVPN.".into());
        };
        match &e.error {
            Some(e) => Some(format!("EVPN: {e}.")),
            None => (!e.sessions.iter().any(|s| s.established))
                .then(|| "The node has no BGP session with any EVPN neighbor.".into()),
        }
    };
    let row = |n: &Node| {
        let detail = why(n);
        let subject = AlertSubject {
            kind: SubjectKind::Node,
            id: n.id,
            name: n.name.clone(),
            node: Some(n.name.clone()),
            port: None,
            component: None,
        };
        (subject, detail.is_some(), detail)
    };
    let ours = nodes.iter().filter(|n| !n.spec.witness);
    Some(
        ours.filter(|n| spec.applies_to_node(&n.name))
            .map(row)
            .collect(),
    )
}

/// 노드 간 암호화가 막힌 노드(계획 182): 온라인 노드가 지금 단계를 마치지 못했거나 온라인인 상대와 연결되지 않으면 참. 꺼진
/// 클러스터와 꺼진 노드(`node_offline`이 알린다)는 거짓이고, 설정을 읽지 못하면 None이다.
pub(super) fn wire_findings(
    cluster: &Cluster,
    spec: &AlertRuleSpec,
    nodes: &[Node],
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    let set = crate::wire_encryption::current(cluster).ok()?;
    let blocked = if set == Default::default() {
        Vec::new()
    } else {
        orbivisor_types::wire::wire_blocked(set, nodes)
    };
    Some(
        nodes
            .iter()
            .filter(|n| !n.spec.witness && spec.applies_to_node(&n.name))
            .map(|n| {
                let mine = blocked.iter().find(|b| b.node == n.id && n.status.online);
                let detail = mine.map(|b| {
                    format!(
                        "Node-to-node encryption: {}.",
                        crate::wire_encryption::describe(b, nodes)
                    )
                });
                let subject = AlertSubject {
                    kind: SubjectKind::Node,
                    id: n.id,
                    name: n.name.clone(),
                    node: Some(n.name.clone()),
                    port: None,
                    component: None,
                };
                (subject, mine.is_some(), detail)
            })
            .collect(),
    )
}

/// 저장된 비밀을 푸는 지금 키가 없는 노드(계획 172): 온라인 노드마다 상태 `crypto.ready_keks`에 클러스터의 지금 키가 없으면 참.
/// 켜지 않은 클러스터와 꺼진 노드(상태가 낡음)는 거짓이고, 클러스터 정보를 읽지 못하면 None이다.
pub(super) fn secrets_locked_findings(
    cluster: &Cluster,
    spec: &AlertRuleSpec,
    nodes: &[Node],
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    let current = cluster
        .list::<orbivisor_types::cluster::ClusterSpec>()
        .ok()?
        .1
        .into_iter()
        .next()
        .and_then(|c| c.spec.secrets?.current);
    Some(
        nodes
            .iter()
            .filter(|n| !n.spec.witness && spec.applies_to_node(&n.name))
            .map(|n| {
                let ready = n.status.crypto.as_ref().map_or(&[][..], |c| &c.ready_keks[..]);
                let locked =
                    n.status.online && current.as_ref().is_some_and(|id| !ready.contains(id));
                let detail = locked.then(|| {
                    format!(
                        "Node {} does not have the key that opens the stored secrets. Logins, backups and fencing \
                         that use a stored password fail on it. It gets the key from another online node.",
                        n.name
                    )
                });
                let subject = AlertSubject {
                    kind: SubjectKind::Node,
                    id: n.id,
                    name: n.name.clone(),
                    node: Some(n.name.clone()),
                    port: None,
                    component: None,
                };
                (subject, locked, detail)
            })
            .collect(),
    )
}

/// 내장 DHCP가 tap에 소켓을 열지 못한 노드(계획 107 §5.3): 온라인 노드마다 상태 `dhcp.errors`가 비지 않으면 참(값 글은
/// tap과 까닭). 꺼진 노드는 상태가 낡아 거짓이다.
/// 불안정 노드(계획 117 §b): 위트니스 아닌 노드마다 리더가 쓴 `status.unstable`이 있는지. 값 글은 끊김 수와 할 일.
pub(super) fn unstable_findings(
    spec: &AlertRuleSpec,
    nodes: &[Node],
) -> Vec<(AlertSubject, bool, Option<String>)> {
    nodes
        .iter()
        .filter(|n| !n.spec.witness && spec.applies_to_node(&n.name))
        .map(|n| {
            let detail = n.status.unstable.map(|u| {
                format!(
                    "The HA lease of node {} was lost {} times within the flap window; its cluster link keeps \
                     dropping. Check the cable, switch port and bonding of the cluster network",
                    n.name, u.losses
                )
            });
            let subject = AlertSubject {
                kind: SubjectKind::Node,
                id: n.id,
                name: n.name.clone(),
                node: Some(n.name.clone()),
                port: None,
                component: None,
            };
            (subject, n.status.unstable.is_some(), detail)
        })
        .collect()
}

/// 감사 로그 해시 사슬이 깨졌다고 적은 노드(계획 127-1 — 노드가 켤 때와 1시간마다 확인해 `audit.broken`에 적는다). 꺼진
/// 노드도 마지막 확인 결과대로 본다(깨진 로그는 노드가 꺼져도 그대로다).
pub(super) fn audit_chain_findings(
    spec: &AlertRuleSpec,
    nodes: &[Node],
) -> Vec<(AlertSubject, bool, Option<String>)> {
    nodes
        .iter()
        .filter(|n| !n.spec.witness && spec.applies_to_node(&n.name))
        .map(|n| {
            let broken = n.status.audit.as_ref().and_then(|a| a.broken.as_deref());
            let detail = broken.map(|why| {
                format!(
                    "The audit log hash chain of node {} is broken: {why}. Audit entries may have been changed or deleted; compare with the copies sent to syslog or SIEM.",
                    n.name
                )
            });
            let subject = AlertSubject {
                kind: SubjectKind::Node,
                id: n.id,
                name: n.name.clone(),
                node: Some(n.name.clone()),
                port: None,
                component: None,
            };
            (subject, broken.is_some(), detail)
        })
        .collect()
}

/// 감사 로그를 쓰지 못한다고 적은 노드(계획 151-2 — `audit.failing`)
pub(super) fn audit_write_findings(
    spec: &AlertRuleSpec,
    nodes: &[Node],
) -> Vec<(AlertSubject, bool, Option<String>)> {
    nodes
        .iter()
        .filter(|n| !n.spec.witness && spec.applies_to_node(&n.name))
        .map(|n| {
            let failing = n.status.audit.as_ref().and_then(|a| a.failing);
            let detail = failing.map(|f| {
                format!(
                    "Node {} cannot write its audit log ({}). Entries wait in memory and are lost if the node stops; free disk space or check the disk.",
                    n.name,
                    f.reason.as_str()
                )
            });
            let subject = AlertSubject {
                kind: SubjectKind::Node,
                id: n.id,
                name: n.name.clone(),
                node: Some(n.name.clone()),
                port: None,
                component: None,
            };
            (subject, failing.is_some(), detail)
        })
        .collect()
}

/// 감사 기록을 정한 기간만큼 담지 못하는 노드(계획 151-3 — `audit.retention.short`)
pub(super) fn audit_retention_findings(
    spec: &AlertRuleSpec,
    nodes: &[Node],
) -> Vec<(AlertSubject, bool, Option<String>)> {
    nodes
        .iter()
        .filter(|n| !n.spec.witness && spec.applies_to_node(&n.name))
        .map(|n| {
            let short = n
                .status
                .audit
                .as_ref()
                .and_then(|a| a.retention)
                .filter(|r| r.short);
            let detail = short.map(|r| {
                let left = r.days_left.map_or_else(String::new, |d| {
                    format!(" At the current rate it is full in about {d} days.")
                });
                format!(
                    "Node {} does not have enough disk space to keep its audit log for the configured time.{left} Add space or copy the log elsewhere.",
                    n.name
                )
            });
            let subject = AlertSubject {
                kind: SubjectKind::Node,
                id: n.id,
                name: n.name.clone(),
                node: Some(n.name.clone()),
                port: None,
                component: None,
            };
            (subject, short.is_some(), detail)
        })
        .collect()
}

/// FC 포트가 있는 노드마다, 링크가 있던 포트가 끊겼는지(계획 189). 유지 보수 중인 노드는 울리지 않는다.
pub(super) fn fc_port_findings(
    spec: &AlertRuleSpec,
    nodes: &[Node],
) -> Vec<(AlertSubject, bool, Option<String>)> {
    nodes
        .iter()
        .filter(|n| spec.applies_to_node(&n.name))
        .filter_map(|n| Some((n, n.status.san.as_ref().filter(|s| !s.fc.is_empty())?)))
        .map(|(n, san)| {
            let lost: Vec<&str> = san
                .fc
                .iter()
                .filter(|p| !n.spec.maintenance && p.is_lost())
                .map(|p| p.wwpn.as_str())
                .collect();
            let detail = (!lost.is_empty()).then(|| {
                format!(
                    "FC port {} has no link. Check the cable, the SFP module and the switch port.",
                    lost.join(", ")
                )
            });
            let subject = AlertSubject {
                kind: SubjectKind::Node,
                id: n.id,
                name: n.name.clone(),
                node: Some(n.name.clone()),
                port: None,
                component: None,
            };
            (subject, !lost.is_empty(), detail)
        })
        .collect()
}

/// USB 장치를 쓰는 VM마다, 켜져 있는데 이어지지 않은 장치가 있는지(계획 187). 읽지 못하면 None
pub(super) fn usb_findings(
    cluster: &Cluster,
    spec: &AlertRuleSpec,
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::usb::UsbState;
    let (_, vms) = cluster.list::<VmSpec>().ok()?;
    let (_, nodes) = cluster.list::<NodeSpec>().ok()?;
    let ours = |vm: &&Vm| !vm.spec.usb.is_empty() && spec.applies_to_vm(&vm.name);
    let found = vms.iter().filter(ours).map(|vm| {
        let running = vm.status.phase == VmPhase::Running;
        let slots = vm.spec.usb.iter().enumerate().filter(|_| running);
        let lost: Vec<String> = slots
            .filter_map(|(i, u)| {
                let status = vm.status.usb.get(i);
                if status.is_some_and(|s| s.state == UsbState::Connected) {
                    return None;
                }
                let why = status.and_then(|s| s.reason.as_deref());
                let why = why.unwrap_or("it is not connected yet");
                Some(format!("{}:{}: {why}", u.vendor_id, u.product_id))
            })
            .collect();
        let detail = (!lost.is_empty()).then(|| format!("USB device {}.", lost.join("; ")));
        let subject = AlertSubject {
            kind: SubjectKind::Vm,
            id: vm.id,
            name: vm.name.clone(),
            node: nodes
                .iter()
                .find(|n| Some(n.id) == vm.status.node)
                .map(|n| n.name.clone()),
            port: None,
            component: None,
        };
        (subject, !lost.is_empty(), detail)
    });
    Some(found.collect())
}

fn bucket_subject(bucket: &orbivisor_types::bucket::S3Bucket) -> AlertSubject {
    AlertSubject {
        kind: SubjectKind::S3Bucket,
        id: bucket.id,
        name: bucket.name.clone(),
        node: None,
        port: None,
        component: None,
    }
}

/// 제한이 있는 버킷마다 거의 찼는지(계획 195 2부): 크기와 객체 수 가운데 더 찬 쪽으로 본다. 읽지 못하면 None
pub(super) fn bucket_full_findings(
    cluster: &Cluster,
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::alert::BUCKET_FULL_PERCENT;
    let (_, buckets) = cluster.list::<orbivisor_types::bucket::BucketSpec>().ok()?;
    let share = |used: Option<u64>, limit: Option<u64>| {
        Some(used? as f64 * 100.0 / limit.filter(|l| *l > 0)? as f64)
    };
    let found = buckets.iter().filter_map(|b| {
        let bytes = share(b.status.used_bytes, b.spec.quota_bytes).map(|p| (p, "size"));
        let objects = share(b.status.objects, b.spec.quota_objects).map(|p| (p, "object"));
        let (percent, what) = bytes
            .into_iter()
            .chain(objects)
            .max_by(|a, b| a.0.total_cmp(&b.0))?;
        let full = percent > BUCKET_FULL_PERCENT;
        let detail = full.then(|| {
            format!(
                "Bucket {} uses {percent:.0} % of its {what} limit; uploads fail once it is full.",
                b.name
            )
        });
        Some((bucket_subject(b), full, detail))
    });
    Some(found.collect())
}

/// 접근 키가 있는 버킷마다 곧 기한이 끝나는 키가 있는지(계획 195 2부). 이미 끝난 키, 끈 키, 교체로 물러나는 키는 보지 않는다. 읽지
/// 못하면 None
pub(super) fn bucket_key_findings(
    cluster: &Cluster,
    now: i64,
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::alert::BUCKET_KEY_WINDOW_MS;
    let (_, buckets) = cluster.list::<orbivisor_types::bucket::BucketSpec>().ok()?;
    let now = u64::try_from(now).unwrap_or_default();
    let found = buckets
        .iter()
        .filter(|b| !b.spec.keys.is_empty())
        .map(|b| {
            let soon: Vec<&str> = b
                .spec
                .keys
                .iter()
                .filter(|k| k.live(now) && !k.replaced)
                .filter(|k| k.expires_at.is_some_and(|t| t <= now + BUCKET_KEY_WINDOW_MS))
                .map(|k| k.name.as_str())
                .collect();
            let detail = (!soon.is_empty()).then(|| {
                format!(
                    "Access key {} of bucket {} expires within 7 days; rotate it or extend it before then.",
                    soon.join(", "),
                    b.name
                )
            });
            (bucket_subject(b), detail.is_some(), detail)
        });
    Some(found.collect())
}

/// 크기 제한이 있는 공유 폴더마다 거의 찼는지(계획 194 2부). 읽지 못하면 None
pub(super) fn share_full_findings(
    cluster: &Cluster,
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::alert::SHARE_FULL_PERCENT;
    let (_, shares) = cluster.list::<orbivisor_types::share::ShareSpec>().ok()?;
    let found = shares.iter().filter_map(|s| {
        let quota = s.spec.quota_bytes?;
        let percent = s.status.used_bytes? as f64 * 100.0 / quota as f64;
        let full = percent > SHARE_FULL_PERCENT;
        let detail = full.then(|| {
            format!(
                "Shared folder {} uses {percent:.0} % of its size limit; guests cannot write once it is full.",
                s.name
            )
        });
        let subject = AlertSubject {
            kind: SubjectKind::SharedFolder,
            id: s.id,
            name: s.name.clone(),
            node: None,
            port: None,
            component: None,
        };
        Some((subject, full, detail))
    });
    Some(found.collect())
}

/// 공유 폴더를 쓰는 VM마다 끝난 서비스가 있는지(계획 194 2부). 읽지 못하면 None
pub(super) fn share_failed_findings(
    cluster: &Cluster,
    spec: &AlertRuleSpec,
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    let (_, vms) = cluster.list::<VmSpec>().ok()?;
    let (_, nodes) = cluster.list::<NodeSpec>().ok()?;
    let uses = |vm: &&Vm| orbivisor_types::share::in_use(vm).next().is_some();
    let ours = vms.iter().filter(uses);
    let found = ours.filter(|vm| spec.applies_to_vm(&vm.name)).map(|vm| {
        let failed = &vm.status.failed_shares;
        let bad = vm.status.phase == VmPhase::Running && !failed.is_empty();
        let detail = bad.then(|| {
            format!(
                "The service behind shared folder {} of VM {} ended, so the guest cannot use it. Shut the VM down and start it again.",
                failed.join(", "),
                vm.name
            )
        });
        let node = nodes.iter().find(|n| Some(n.id) == vm.status.node);
        let subject = AlertSubject {
            kind: SubjectKind::Vm,
            id: vm.id,
            name: vm.name.clone(),
            node: node.map(|n| n.name.clone()),
            port: None,
            component: None,
        };
        (subject, bad, detail)
    });
    Some(found.collect())
}

/// 무중단 이중화를 켠 VM마다 조건 `c`가 참인지(계획 177). 읽지 못하면 None
pub(super) fn ft_findings(
    cluster: &Cluster,
    spec: &AlertRuleSpec,
    c: &AlertCondition,
    now: i64,
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::alert::{FT_FAILED_STARTS, FT_FAILOVER_WINDOW_MS};
    use orbivisor_types::ft::{FtReason, FtState};
    let (_, vms) = cluster.list::<VmSpec>().ok()?;
    let (_, nodes) = cluster.list::<NodeSpec>().ok()?;
    let (_, tasks) = cluster.list::<orbivisor_types::task::TaskSpec>().ok()?;
    let node = |id| {
        let found = nodes.iter().find(|n| Some(n.id) == id);
        found.map(|n| n.name.clone())
    };
    let ours = |vm: &&Vm| vm.spec.ft.is_some() && spec.applies_to_vm(&vm.name);
    let found = vms.iter().filter(ours).map(|vm| {
        let ft = vm.status.ft.as_ref();
        let state = ft.map(|ft| &ft.state);
        // 켜져 있는데 보호되지 않는 까닭. 사용자가 푼 것은 까닭이 아니다.
        let why = match state {
            None => Some(FtReason::Waiting.to_string()),
            Some(FtState::Protected | FtState::Paused { task: None }) => None,
            Some(FtState::Paused { task: Some(_) }) => Some("a backup is running".into()),
            Some(FtState::Seeding) => Some("the standby is being made".into()),
            Some(FtState::Unprotected { reason } | FtState::Solo { reason, .. }) => {
                Some(reason.to_string())
            }
        };
        let why = why.filter(|_| vm.status.phase == VmPhase::Running);
        let detail = if *c == AlertCondition::FtUnprotected {
            why.map(|why| format!("VM {} runs without its standby: {why}", vm.name))
        } else if *c == AlertCondition::FtSeedFailed {
            let (failed, _) = crate::ft::failed_starts(&tasks, vm.id, crate::ft::started_at(vm));
            why.filter(|_| failed >= FT_FAILED_STARTS).map(|why| {
                format!(
                    "VM {} could not be protected {failed} times in a row: {why}",
                    vm.name
                )
            })
        } else {
            let last = ft.and_then(|ft| ft.last_failover.as_ref());
            let last = last.filter(|f| {
                !f.planned && (0..FT_FAILOVER_WINDOW_MS).contains(&(now - f.at as i64))
            });
            last.map(|f| {
                let name = |id| node(Some(id)).unwrap_or_else(|| "a removed node".into());
                format!(
                    "VM {} went on without a restart on node {} after node {}",
                    vm.name,
                    name(f.to),
                    name(f.from)
                )
            })
        };
        let subject = AlertSubject {
            kind: SubjectKind::Vm,
            id: vm.id,
            name: vm.name.clone(),
            node: node(vm.spec.node),
            port: None,
            component: None,
        };
        (subject, detail.is_some(), detail)
    });
    Some(found.collect())
}

/// 권고 대조(계획 143-5b): 위트니스가 아닌 노드마다 높음 이상 권고에 걸리면 참(노드마다 한 건, 값 글에 걸린 권고). 권고 파일이
/// 없으면 모두 거짓. 읽지 못하면 None
pub(super) fn advisory_findings(
    cluster: &Cluster,
    spec: &AlertRuleSpec,
    nodes: &[Node],
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::advisory::{ADVISORIES_NAME, AdvisoriesSpec, findings, high_by_node};
    let advisories = cluster
        .get_by_name::<AdvisoriesSpec>(ADVISORIES_NAME)
        .ok()?
        .map(|a| a.spec.advisories())
        .unwrap_or_default();
    let all = findings(&advisories, nodes);
    let high = high_by_node(&all);
    Some(
        nodes
            .iter()
            .filter(|n| !n.spec.witness && spec.applies_to_node(&n.name))
            .map(|n| {
                let hits = high.get(n.name.as_str());
                let detail = hits.map(|hits| {
                    let lines: Vec<String> = hits
                        .iter()
                        .map(|f| {
                            format!(
                                "- {} ({}): {} {}{}",
                                f.id,
                                f.severity.as_str(),
                                f.component,
                                f.current,
                                f.fixed
                                    .as_deref()
                                    .map(|v| format!(", fixed in {v}"))
                                    .unwrap_or_default()
                            )
                        })
                        .collect();
                    format!(
                        "Node {} runs components with known high or critical vulnerabilities; upgrade them (docs/guide/patching.md):\n{}",
                        n.name,
                        lines.join("\n")
                    )
                });
                let subject = AlertSubject {
                    kind: SubjectKind::Node,
                    id: n.id,
                    name: n.name.clone(),
                    node: Some(n.name.clone()),
                    port: None,
                    component: None,
                };
                (subject, hits.is_some(), detail)
            })
            .collect(),
    )
}

pub(super) fn dhcp_findings(
    spec: &AlertRuleSpec,
    nodes: &[Node],
) -> Vec<(AlertSubject, bool, Option<String>)> {
    nodes
        .iter()
        .filter(|n| !n.spec.witness && spec.applies_to_node(&n.name))
        .map(|n| {
            let errors = (n.status.dhcp.as_ref())
                .filter(|_| n.status.online)
                .map_or(&[][..], |d| &d.errors[..]);
            let detail = (!errors.is_empty()).then(|| {
                let lines: Vec<String> = errors.iter().map(|e| format!("- {e}")).collect();
                format!(
                    "The built-in DHCP server of node {} cannot serve these VM NICs; their guests get no address by DHCP:\n{}",
                    n.name,
                    lines.join("\n")
                )
            });
            let subject = AlertSubject {
                kind: SubjectKind::Node,
                id: n.id,
                name: n.name.clone(),
                node: Some(n.name.clone()),
                port: None,
                component: None,
            };
            (subject, !errors.is_empty(), detail)
        })
        .collect()
}

/// 잠금 모드를 따르지 않는 노드(계획 104 §2.4): 설정 모드가 `off`가 아니면 온라인 노드마다 상태 `lockdown`이 비상 해제
/// (`overridden`)나 오류(`error`)면 참(값 글은 까닭). 꺼진 노드는 상태가 낡아 거짓이다. 설정을 읽지 못하면 `None`이다.
pub(super) fn lockdown_findings(
    cluster: &Cluster,
    spec: &AlertRuleSpec,
    nodes: &[Node],
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    let on = crate::settings::current(cluster)
        .ok()?
        .spec
        .lockdown
        .is_some_and(|l| l.mode != orbivisor_types::lockdown::LockdownMode::Off);
    Some(
        nodes
            .iter()
            .filter(|n| spec.applies_to_node(&n.name))
            .map(|n| {
                let detail = n
                    .status
                    .lockdown
                    .as_ref()
                    .filter(|_| on && n.status.online)
                    .and_then(|l| match (&l.error, l.overridden) {
                        (_, true) => Some(format!(
                            "Node {} does not follow the lockdown mode: it was released locally (orbivisord lockdown release); \
                             run orbivisord lockdown resume on the node",
                            n.name
                        )),
                        (Some(e), false) => Some(format!(
                            "Node {} cannot apply the lockdown mode: {e}",
                            n.name
                        )),
                        (None, false) => None,
                    });
                let subject = AlertSubject {
                    kind: SubjectKind::Node,
                    id: n.id,
                    name: n.name.clone(),
                    node: Some(n.name.clone()),
                    port: None,
                    component: None,
                };
                (subject, detail.is_some(), detail)
            })
            .collect(),
    )
}

/// 실행 파일 감시(계획 170): 감시가 켜졌을 때 위트니스 아닌 노드마다 모르는 파일이 있거나 노드가 감시하지 못하는지. 노드가 아직
/// 알리지 않았거나(`off`) 감시할 수 없는 노드(`unsupported`)는 울리지 않는다. 설정을 읽지 못하면 `None`이다.
pub(super) fn exec_findings(
    cluster: &Cluster,
    spec: &AlertRuleSpec,
    nodes: &[Node],
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::host_trust::ExecWatchState;
    exec_subjects(cluster, spec, nodes, |n, log| {
        // 노드가 알리지 않은 것도 리더가 기록에서 찾았으면 울린다.
        let w = crate::host_trust::exec_watch(n, log)?;
        if let Some(f) = w.unknown.first() {
            let more = match w.unknown_total.saturating_sub(1) {
                0 => String::new(),
                n => format!(" and {n} more"),
            };
            return Some(format!(
                "Node {} ran files that are not from a trusted package: {}{more}; review them and approve the ones \
                 you know (orbivisorctl node trust files {})",
                n.name, f.path, n.name
            ));
        }
        // 켜져 있는데 5분 넘게 `off`라고 하는 노드도 감시하지 않는 것이다.
        let blind = ExecWatchState::Active != w.state && ExecWatchState::Unsupported != w.state;
        blind.then(|| {
            format!(
                "Node {} is not watching executables: {}",
                n.name,
                w.reason.as_deref().unwrap_or("it says the watch is off")
            )
        })
    })
}

/// 실행 기록(계획 170-2): 리더의 확인에서 기록이 TPM과 맞지 않거나 노드가 보내지 않는 노드.
pub(super) fn exec_log_findings(
    cluster: &Cluster,
    spec: &AlertRuleSpec,
    nodes: &[Node],
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::host_trust::ExecLogState;
    exec_subjects(cluster, spec, nodes, |n, log| {
        let log = log?;
        let what = match log.state {
            ExecLogState::Mismatch => "does not match its TPM",
            ExecLogState::Unanswered => "cannot be checked",
            ExecLogState::Verified | ExecLogState::Unmeasured => return None,
        };
        Some(format!(
            "The execution log of node {} {what}: {}; someone with root access may be hiding what ran there",
            n.name,
            log.reason.as_deref().unwrap_or("unknown reason")
        ))
    })
}

/// 서명을 기다리는 인증서(계획 171): 위트니스까지 대상 노드마다 아직 서명되지 않은 요청이 있는지. 값 글은 까닭과 할 일.
pub(super) fn ca_request_findings(
    cluster: &Cluster,
    spec: &AlertRuleSpec,
    nodes: &[Node],
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    let requests = cluster.list::<orbivisor_types::ca::CaRequestSpec>().ok()?.1;
    Some(
        nodes
            .iter()
            .filter(|n| spec.applies_to_node(&n.name))
            .map(|n| {
                let detail = requests
                    .iter()
                    .find(|r| r.spec.request.node == n.id && r.status.cert_pem.is_none())
                    .map(|r| {
                        format!(
                            "Node {} is waiting for its {} certificate to be signed ({}): \
                             review and sign it (orbivisorctl cluster ca sign)",
                            n.name,
                            r.spec.request.purpose.as_str(),
                            r.spec.request.reason
                        )
                    });
                let subject = AlertSubject {
                    kind: SubjectKind::Node,
                    id: n.id,
                    name: n.name.clone(),
                    node: Some(n.name.clone()),
                    port: None,
                    component: None,
                };
                (subject, detail.is_some(), detail)
            })
            .collect(),
    )
}

/// 감시가 켜져 있을 때 위트니스 아닌 대상 노드마다 `detail`이 낸 값 글. 읽지 못하면 `None`이다.
fn exec_subjects(
    cluster: &Cluster,
    spec: &AlertRuleSpec,
    nodes: &[Node],
    detail: impl Fn(&Node, Option<&orbivisor_types::host_trust::ExecLogCheck>) -> Option<String>,
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::host_trust::NodeTrustSpec;
    let policy = crate::settings::current(cluster).ok()?.spec.host_trust();
    let on = !policy.exec_watch_keys.is_empty();
    let trusts = cluster.list::<NodeTrustSpec>().ok()?.1;
    Some(
        nodes
            .iter()
            .filter(|n| !n.spec.witness && spec.applies_to_node(&n.name))
            .map(|n| {
                let log = trusts
                    .iter()
                    .find(|t| t.id == n.id)
                    .and_then(|t| t.status.exec_log.as_ref());
                let detail = on.then(|| detail(n, log)).flatten();
                let subject = AlertSubject {
                    kind: SubjectKind::Node,
                    id: n.id,
                    name: n.name.clone(),
                    node: Some(n.name.clone()),
                    port: None,
                    component: None,
                };
                (subject, detail.is_some(), detail)
            })
            .collect(),
    )
}

/// 호스트 신뢰(계획 105 §3.5): 설정 모드가 `off`가 아닐 때 위트니스 아닌 노드마다 판정이 `untrusted`(`node_untrusted`)나
/// `unapproved`(`node_trust_unapproved`)인지. 값 글은 까닭과 할 일. 읽지 못하면 `None`이다.
pub(super) fn trust_findings(
    cluster: &Cluster,
    spec: &AlertRuleSpec,
    nodes: &[Node],
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::host_trust::{HostTrustMode, NodeTrustSpec, TrustVerdict};
    let on = crate::settings::current(cluster)
        .ok()?
        .spec
        .host_trust()
        .mode
        != HostTrustMode::Off;
    let want = match spec.condition {
        AlertCondition::NodeUntrusted => TrustVerdict::Untrusted,
        _ => TrustVerdict::Unapproved,
    };
    let trusts = if on {
        cluster.list::<NodeTrustSpec>().ok()?.1
    } else {
        Vec::new()
    };
    Some(
        nodes
            .iter()
            .filter(|n| !n.spec.witness && spec.applies_to_node(&n.name))
            .map(|n| {
                let detail = trusts
                    .iter()
                    .find(|t| t.id == n.id && t.status.verdict == want)
                    .map(|t| match want {
                        TrustVerdict::Untrusted => format!(
                            "Node {} is not trusted: {}; if this is an expected firmware or kernel change, \
                             review the PCR values and approve the node again (orbivisorctl node trust approve {})",
                            n.name,
                            t.status.reason.as_deref().unwrap_or("the TPM quote does not match"),
                            n.name
                        ),
                        _ => format!(
                            "Node {} is not approved for host trust yet: review its PCR values and approve it \
                             (orbivisorctl node trust approve {})",
                            n.name, n.name
                        ),
                    });
                let subject = AlertSubject {
                    kind: SubjectKind::Node,
                    id: n.id,
                    name: n.name.clone(),
                    node: Some(n.name.clone()),
                    port: None,
                    component: None,
                };
                (subject, detail.is_some(), detail)
            })
            .collect(),
    )
}

/// 사라진 GPU(계획 94-6): 온라인·유지 보수 아닌 노드마다, 풀이 이름으로 넣은 장치(`spec.devices`)와 VM에 준 장치
/// (`status.gpus`) 가운데 노드가 알린 GPU 목록에 없는 것. 대상은 노드, `component`는 주소다. 목록을 읽지 못하면 `None`이다.
pub(super) fn gpu_missing_findings(
    c: &Cluster,
    spec: &AlertRuleSpec,
    nodes: &[Node],
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::gpu::GpuPoolSpec;
    let (_, pools) = c.list::<GpuPoolSpec>().ok()?;
    let (_, vms) = c.list::<VmSpec>().ok()?;
    let mut out = Vec::new();
    for n in nodes.iter().filter(|n| {
        n.status.online && !n.spec.maintenance && !n.spec.witness && spec.applies_to_node(&n.name)
    }) {
        // 주소 → 찾는 까닭(풀 이름 또는 VM 이름)
        let mut wanted: BTreeMap<&str, String> = BTreeMap::new();
        for p in &pools {
            for d in p.spec.devices.iter().filter(|d| d.node == n.name) {
                wanted
                    .entry(&d.address)
                    .or_insert_with(|| format!("GPU pool {}", p.name));
            }
        }
        for vm in &vms {
            for a in vm.status.gpus.iter().filter(|a| a.node == n.id) {
                wanted
                    .entry(&a.address)
                    .or_insert_with(|| format!("VM {}", vm.name));
            }
        }
        let present = |address: &str| {
            (n.status.gpus.as_ref()).is_some_and(|g| g.devices.iter().any(|d| d.address == address))
        };
        for (address, why) in wanted {
            let gone = !present(address);
            let subject = AlertSubject {
                kind: SubjectKind::Node,
                id: n.id,
                name: n.name.clone(),
                node: Some(n.name.clone()),
                port: None,
                component: Some(address.to_string()),
            };
            let detail =
                gone.then(|| format!("GPU {address} on node {} is gone ({why} uses it)", n.name));
            out.push((subject, gone, detail));
        }
    }
    Some(out)
}

/// 꽉 찬 GPU 풀(계획 94-6): 풀의 프로필 자리(`status.capacity`)가 다 찼고 그 풀·프로필을 달라는 VM이 켜지지 못하고
/// 기다린다(켜라고 했으나 도는 중이 아님). 대상은 풀, `component`는 프로필이다. 목록을 읽지 못하면 `None`이다.
pub(super) fn gpu_pool_exhausted_findings(
    c: &Cluster,
) -> Option<Vec<(AlertSubject, bool, Option<String>)>> {
    use orbivisor_types::gpu::GpuPoolSpec;
    use orbivisor_types::vm::PowerState;
    let (_, pools) = c.list::<GpuPoolSpec>().ok()?;
    let (_, vms) = c.list::<VmSpec>().ok()?;
    let mut out = Vec::new();
    for p in &pools {
        for cap in &p.status.capacity {
            let full = cap.total > 0 && cap.used >= cap.total;
            let waiting: Vec<&str> = vms
                .iter()
                .filter(|vm| {
                    vm.spec.power == PowerState::Running
                        && vm.status.phase != VmPhase::Running
                        && vm
                            .spec
                            .gpus
                            .iter()
                            .any(|g| g.pool == p.name && g.profile == cap.profile)
                })
                .map(|vm| vm.name.as_str())
                .collect();
            let holds = full && !waiting.is_empty();
            let profile = cap.profile.clone();
            let detail = holds.then(|| {
                format!(
                    "GPU pool {}{} is full ({} of {}); waiting: {}",
                    p.name,
                    profile
                        .as_deref()
                        .map(|x| format!(" profile {x}"))
                        .unwrap_or_default(),
                    cap.used,
                    cap.total,
                    waiting.join(", ")
                )
            });
            let subject = AlertSubject {
                kind: SubjectKind::GpuPool,
                id: p.id,
                name: p.name.clone(),
                node: None,
                port: None,
                component: profile,
            };
            out.push((subject, holds, detail));
        }
    }
    Some(out)
}

/// 노드마다: 합류를 받은 API가 남긴 [`JOINED_AT_LABEL`](유닉스 ms)이 [`NODE_JOINED_WINDOW_MS`] 안이면 참(계획 79). 라벨이
/// 없는 노드(첫 노드·이 판 전에 합류한 노드)는 거짓이다. 유지 보수 노드도 본다(합류는 상태와 무관하다).
pub(super) fn joined_findings(
    spec: &AlertRuleSpec,
    nodes: &[Node],
    now: i64,
) -> Vec<(AlertSubject, bool, Option<String>)> {
    use orbivisor_types::alert::{JOINED_AT_LABEL, NODE_JOINED_WINDOW_MS};
    nodes
        .iter()
        .filter(|n| spec.applies_to_node(&n.name))
        .map(|n| {
            let at = n
                .labels
                .get(JOINED_AT_LABEL)
                .and_then(|v| v.parse::<i64>().ok());
            let holds = at.is_some_and(|at| (0..NODE_JOINED_WINDOW_MS).contains(&(now - at)));
            let detail = holds.then(|| {
                format!(
                    "Node {} joined the cluster{} (API address {})",
                    n.name,
                    if n.spec.witness { " as a witness" } else { "" },
                    n.spec.address
                )
            });
            let subject = AlertSubject {
                kind: SubjectKind::Node,
                id: n.id,
                name: n.name.clone(),
                node: Some(n.name.clone()),
                port: None,
                component: None,
            };
            (subject, holds, detail)
        })
        .collect()
}

/// `ha_capacity_insufficient`(계획 81): HA 가능 노드마다 "이 노드가 죽으면"의 판정이 문턱(`level`)에 드는지와 문구
fn ha_capacity_findings(
    rule: &AlertRule,
    level: HaAlertLevel,
    readiness: &HaReadiness,
) -> Vec<(AlertSubject, bool, Option<String>)> {
    readiness
        .nodes
        .iter()
        .filter(|n| rule.spec.applies_to_node(&n.name))
        .map(|n| {
            let holds = level.holds(n.level);
            let subject = AlertSubject {
                kind: SubjectKind::Node,
                id: n.node,
                name: n.name.clone(),
                node: Some(n.name.clone()),
                port: None,
                component: None,
            };
            (subject, holds, holds.then(|| ha_shortfall_text(n)))
        })
        .collect()
}

/// "If svc02 fails, 2 HA VMs cannot start (db1: …; web4: …)", 못 켜는 것이 없으면 넘침·규칙 위반
fn ha_shortfall_text(n: &NodeFailureSummary) -> String {
    const SHOWN: usize = 5;
    let stranded: Vec<_> = n.stranded.iter().filter(|s| !s.stays_stopped).collect();
    if !stranded.is_empty() {
        let mut list: Vec<String> = stranded
            .iter()
            .take(SHOWN)
            .map(|s| format!("{}: {}", s.vm_name, s.reason))
            .collect();
        if stranded.len() > SHOWN {
            list.push(format!("{} more", stranded.len() - SHOWN));
        }
        return format!(
            "If {} fails, {} HA VM{} cannot start ({})",
            n.name,
            stranded.len(),
            if stranded.len() == 1 { "" } else { "s" },
            list.join("; ")
        );
    }
    let mut parts = Vec::new();
    if !n.overcommitted_nodes.is_empty() {
        parts.push(format!(
            "memory is overcommitted on {}",
            n.overcommitted_nodes.join(", ")
        ));
    }
    if !n.oom_risk_nodes.is_empty() {
        parts.push(format!(
            "{} may run out of memory",
            n.oom_risk_nodes.join(", ")
        ));
    }
    if !n.broken_rules.is_empty() {
        parts.push(format!(
            "placement rules are broken: {}",
            n.broken_rules.join(", ")
        ));
    }
    if parts.is_empty() {
        parts.push("the other nodes are short of capacity".into());
    }
    format!("If {} fails, {}", n.name, parts.join("; "))
}

/// `capacity_runway`에서 이번 예측이 판단하지 못한 대상(경보를 그대로 둔다): 빠진 노드·풀, 그리고 노드가 빠진 예측의
/// 클러스터 — 그 추세는 `low_confidence`로 낮춰져 울리지 않으므로, 노드가 잠깐 빠질 때마다 울리던 경보를 풀었다 다시
/// 울리지 않게 한다(리뷰 1).
fn runway_unknown(f: &ForecastResponse, s: &AlertSubject) -> bool {
    match s.kind {
        SubjectKind::Node => {
            f.partial.unreachable.contains(&s.name) || f.partial.unsupported.contains(&s.name)
        }
        SubjectKind::Pool => f.partial.unknown_pools.contains(&s.name),
        SubjectKind::Cluster => !f.partial.is_empty(),
        _ => false,
    }
}

/// `capacity_runway`(계획 81): 클러스터(`nodes`가 비었을 때)·노드·풀마다 고른 자원 가운데 `days`일 안에 가득 차거나(80 %
/// 구간의 이른 끝, `ok`만) 이미 가득 찬 것이 있는지와 문구. 날 셈은 예측을 만든 때(`generated_at`) 기준이다.
#[cfg(test)]
fn runway_findings(
    rule: &AlertRule,
    days: u16,
    resources: &[RunwayResource],
    f: &ForecastResponse,
    cluster: Option<(Uuid, String)>,
) -> Vec<(AlertSubject, bool, Option<String>)> {
    runway_left(rule, days, resources, f, cluster)
        .into_iter()
        .map(|(s, holds, detail, _)| (s, holds, detail))
        .collect()
}

/// `runway_findings`와 같고, 울리는 대상마다 가장 이르게 가득 차는 자원의 남은 날(이미 가득이면 0 — 경보의 `value`, 홈이
/// "약 N일 남음"으로 보인다 — 계획 120)도 준다.
fn runway_left(
    rule: &AlertRule,
    days: u16,
    resources: &[RunwayResource],
    f: &ForecastResponse,
    cluster: Option<(Uuid, String)>,
) -> Vec<(AlertSubject, bool, Option<String>, Option<i64>)> {
    use orbivisor_types::forecast::{DAY_MS, Trend, TrendStatus, WARN_RATIO};
    let wanted: std::collections::BTreeSet<RunwayResource> = if resources.is_empty() {
        RunwayResource::DEFAULTS.into_iter().collect()
    } else {
        resources.iter().copied().collect()
    };
    let today = f.generated_at.div_euclid(DAY_MS) * DAY_MS;
    let date = |ms: i64| {
        time::OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000))
            .map(|t| t.date().to_string())
            .unwrap_or_default()
    };
    // 흔들리는 추세(R² < 0.3 — 시험·백업으로 오르내린 사용)는 지금 사용이 주의 선(80 %) 아래면 믿지 않는다: 18 %인
    // 풀이 "20일 뒤 가득"으로 울렸다(사용자 2026-12-20). 지금 값을 모르면 예전처럼 본다.
    let shaky = |t: &Trend| t.unsteady && t.current.is_some_and(|c| c < t.capacity * WARN_RATIO);
    // 한 자원의 문구와 남은 날(울리지 않으면 None)
    let check = |label: String, t: &Trend| -> Option<(String, i64)> {
        match (t.status, t.full_at, t.full_range) {
            (TrendStatus::AlreadyFull, ..) => Some((format!("{label} is already full"), 0)),
            (TrendStatus::Ok, Some(full), Some(range))
                if range.early - today < i64::from(days) * DAY_MS && !shaky(t) =>
            {
                let late = range.late.map_or_else(|| "over a year".to_string(), date);
                let left = (full - today).div_euclid(DAY_MS).max(0);
                Some((
                    format!(
                        "{label} may be full in {left} days ({}; 80 % range {} ~ {late})",
                        date(full),
                        date(range.early)
                    ),
                    left,
                ))
            }
            _ => None,
        }
    };
    let finding = |kind, id, name: &str, node: Option<String>, hits: Vec<(String, i64)>| {
        let subject = AlertSubject {
            kind,
            id,
            name: name.to_string(),
            node,
            port: None,
            component: None,
        };
        let holds = !hits.is_empty();
        let left = hits.iter().map(|h| h.1).min();
        let text: Vec<String> = hits.into_iter().map(|h| h.0).collect();
        (subject, holds, holds.then(|| text.join("; ")), left)
    };
    let hits_of = |prefix: &str, c: [(&Trend, RunwayResource); 4]| -> Vec<(String, i64)> {
        c.into_iter()
            .filter(|(_, r)| wanted.contains(r))
            .filter_map(|(t, r)| check(format!("{prefix} {}", r.as_str()), t))
            .collect()
    };
    let mut out = Vec::new();
    if rule.spec.nodes.is_empty() {
        let (id, name) = cluster.unwrap_or_else(|| (Uuid::nil(), "orbivisor".into()));
        let c = &f.cluster;
        let hits = hits_of(
            "cluster",
            [
                (&c.cpu, RunwayResource::Cpu),
                (&c.memory, RunwayResource::Memory),
                (&c.vcpus_alloc, RunwayResource::VcpusAlloc),
                (&c.memory_alloc, RunwayResource::MemoryAlloc),
            ],
        );
        out.push(finding(SubjectKind::Cluster, id, &name, None, hits));
        // 노드 로컬 풀은 노드마다 한 줄이 온다 — 풀마다 경보 하나로 모으고(문구에 노드), 대상 노드는 가장 먼저 차는 줄의 노드
        let mut seen = std::collections::HashSet::new();
        for first in &f.pools {
            if !seen.insert(first.id) {
                continue;
            }
            let mut hits: Vec<(String, i64, &str)> = Vec::new();
            for p in f.pools.iter().filter(|p| p.id == first.id) {
                let at = if p.shared {
                    String::new()
                } else {
                    format!(" on {}", p.node)
                };
                hits.extend(
                    [
                        (&p.used, RunwayResource::PoolUsed, "used"),
                        (
                            &p.provisioned,
                            RunwayResource::PoolProvisioned,
                            "provisioned",
                        ),
                    ]
                    .into_iter()
                    .filter(|(_, r, _)| wanted.contains(r))
                    .filter_map(|(t, _, what)| check(format!("pool {}{at} {what}", p.pool), t))
                    .map(|(text, left)| (text, left, p.node.as_str())),
                );
            }
            let node = hits
                .iter()
                .min_by_key(|h| h.1)
                .map_or(first.node.as_str(), |h| h.2)
                .to_string();
            out.push(finding(
                SubjectKind::Pool,
                first.id,
                &first.pool,
                Some(node),
                hits.into_iter().map(|(t, l, _)| (t, l)).collect(),
            ));
        }
    }
    for n in f
        .nodes
        .iter()
        .filter(|n| rule.spec.applies_to_node(&n.node))
    {
        let hits = hits_of(
            &format!("node {}", n.node),
            [
                (&n.cpu, RunwayResource::Cpu),
                (&n.memory, RunwayResource::Memory),
                (&n.vcpus_alloc, RunwayResource::VcpusAlloc),
                (&n.memory_alloc, RunwayResource::MemoryAlloc),
            ],
        );
        out.push(finding(
            SubjectKind::Node,
            n.id,
            &n.node,
            Some(n.node.clone()),
            hits,
        ));
    }
    out
}

/// 이벤트 알림의 경보 꼴(상태를 두지 않음)
fn event_alert(rule: &AlertRule, subject: AlertSubject, now: i64) -> ActiveAlert {
    ActiveAlert {
        rule: rule.id,
        subject,
        state: AlertState::Firing,
        since: now,
        value: None,
        last_sent: Some(now),
        clear_since: None,
        matched: Vec::new(),
    }
}

fn notice_state(n: Notice) -> NotificationState {
    match n {
        Notice::Fire | Notice::Repeat => NotificationState::Firing,
        Notice::Resolve => NotificationState::Resolved,
    }
}

/// UUIDv7 id의 만든 시각(ms). 시각이 없는 id는 0이다.
/// 리더 자리 조건 트리의 대상별 평가로 규칙의 활성 경보를 진행한다(`subject_rule`과 같되 모름은 단계를 그대로 두고, 참일
/// 때 맞은 조건을 남긴다). 평가에 없는 대상의 `firing` 경보는 해제로 알린다. 끈 규칙은 알림 없이 비운다.
fn tree_rule(
    now: i64,
    rule: &AlertRule,
    verdicts: Vec<(AlertSubject, orbivisor_types::alert::tree::Verdict)>,
    resolve_after_ms: i64,
) -> (AlertRuleStatus, Vec<Pending>) {
    let mut status = rule.status.clone();
    let mut current: HashMap<String, ActiveAlert> =
        status.active.iter().map(|a| (a.key(), a.clone())).collect();
    let mut active = Vec::new();
    let mut out = Vec::new();
    if rule.spec.enabled {
        for (subject, v) in verdicts {
            let before = current.remove(&subject.key(rule.id));
            let seen = v.observation();
            let (mut after, notice) = advance(
                rule.id,
                &rule.spec,
                &subject,
                before.clone(),
                seen,
                now,
                resolve_after_ms,
            );
            if let Some(a) = &mut after {
                a.subject = subject.clone();
                if seen.is_some_and(|s| s.holds) {
                    a.matched = v.matched;
                }
                // 울리는 동안 값·맞은 조건만 바뀌면 저장된 것을 그대로 둔다 — 틱마다 Raft에 다시 쓰지 않게(리뷰 1 A1). 새 값은
                // 알림을 보낼 때(상태가 바뀌거나 다시 보낼 때) 싣는다.
                if notice.is_none()
                    && let Some(b) = &before
                    && b.state == a.state
                {
                    a.matched = b.matched.clone();
                    a.value = b.value;
                }
                active.push(a.clone());
            }
            if let Some(notice) = notice
                && let Some(alert) = after.or(before)
            {
                out.push(Pending {
                    rule: rule.clone(),
                    alert,
                    state: notice_state(notice),
                    detail: None,
                });
            }
        }
        for (_, a) in current {
            if rule.spec.send_resolved && a.state == AlertState::Firing {
                out.push(Pending {
                    rule: rule.clone(),
                    alert: a,
                    state: NotificationState::Resolved,
                    detail: Some("The subject no longer applies to this condition.".into()),
                });
            }
        }
    }
    active.sort_by_key(|a| a.key());
    status.active = active;
    (status, out)
}

/// 노드 경보 한 걸음의 결과
struct Stepped {
    active: Vec<ActiveAlert>,
    out: Vec<Pending>,
    overflow: bool,
}

/// 본 것(`observed`)으로 노드 경보(`old_active`)를 한 걸음 진행한다. 새 경보는 활성 경보가 아직 보지 않은 지금 경보까지
/// 합쳐 [`MAX_ACTIVE`]개 미만일 때만 받는다(넘으면 `overflow`). 보지 못한 지금 경보는 `partial`(목록을 읽지 못해 다
/// 보지 못함)이면 그대로 두고, 아니면(대상이 사라짐, 규칙을 끄거나 지움, 유지 보수) 알림 없이 뺀다.
fn step_node_alerts(
    observed: Vec<(&AlertRule, AlertSubject, Option<Observation>)>,
    matched: &HashMap<String, Vec<Match>>,
    old_active: &[ActiveAlert],
    partial: bool,
    now: i64,
    resolve_after_ms: i64,
) -> Stepped {
    let mut current: HashMap<String, ActiveAlert> =
        old_active.iter().map(|a| (a.key(), a.clone())).collect();
    let mut active = Vec::new();
    let mut out = Vec::new();
    let mut overflow = false;
    for (rule, subject, seen) in observed {
        let key = subject.key(rule.id);
        let before = current.remove(&key);
        if before.is_none()
            && active.len() + current.len() >= MAX_ACTIVE
            && seen.is_some_and(|s: Observation| s.holds)
        {
            overflow = true;
            continue;
        }
        let (mut after, notice) = advance(
            rule.id,
            &rule.spec,
            &subject,
            before.clone(),
            seen,
            now,
            resolve_after_ms,
        );
        // 조건 트리(계획 82): 참일 때 맞은 조건을 남긴다(거짓·모름이면 마지막 것을 그대로).
        if let Some(a) = &mut after
            && seen.is_some_and(|s| s.holds)
            && let Some(m) = matched.get(&key)
        {
            a.matched = m.clone();
        }
        if let Some(mut a) = after.clone() {
            // 이름이 바뀌었으면 새 이름으로 알린다.
            a.subject = subject.clone();
            active.push(a);
        }
        if let Some(notice) = notice
            && let Some(alert) = after.or(before)
        {
            out.push(Pending {
                rule: rule.clone(),
                alert,
                state: notice_state(notice),
                detail: None,
            });
        }
    }
    if partial {
        active.extend(current.into_values());
    }
    active.sort_by_key(|a| a.key());
    Stepped {
        active,
        out,
        overflow,
    }
}

/// 백업 작업의 아직 알리지 않은 실패한 마지막 실행(규칙을 만든 뒤 끝난 것)을 `notified`에 적고 그 작업들을 돌려준다.
/// 지운 작업은 잊는다.
fn new_failures<'j>(
    notified: &mut BTreeMap<Uuid, i64>,
    jobs: &'j [BackupJob],
    created: i64,
) -> Vec<&'j BackupJob> {
    notified.retain(|id, _| jobs.iter().any(|j| j.id == *id));
    let mut out = Vec::new();
    for job in jobs {
        let Some(run) = &job.status.last_run else {
            continue;
        };
        let at = i64::try_from(run.finished_at)
            .unwrap_or(i64::MAX / 1000)
            .saturating_mul(1000);
        if run.failed == 0 || at < created || notified.get(&job.id).is_some_and(|t| *t >= at) {
            continue;
        }
        notified.insert(job.id, at);
        out.push(job);
    }
    out
}

/// 복구 계획 화면의 웹 경로(알림 본문의 계획 링크)
fn plan_path(plan: &str) -> String {
    format!("/dr-plans/{plan}")
}

/// 끝난 DR 실행의 경고 줄(리뷰 2): 운영 쪽에서 꺼진 채 남은 VM(계획된 이전이 다시 켜지 못함), 더 오래된 복구 지점으로
/// 되살린 VM(잃은 시간), 디스크를 다 옮기지 못한 라이브 복원
fn dr_run_warnings(run: &DrRun) -> String {
    let steps = &run.status.steps;
    let mut out = String::new();
    let left: Vec<String> = steps
        .iter()
        .filter_map(|s| {
            let e = s.prepare.as_ref()?.restart_error.as_ref()?;
            Some(format!("{} ({e})", s.vm))
        })
        .collect();
    if !left.is_empty() {
        out.push_str(&format!(
            "\nsource VM left stopped: {} — start them on the source cluster",
            left.join(", ")
        ));
    }
    let older: Vec<String> = steps
        .iter()
        .filter_map(|s| Some(format!("{} ({} min older)", s.vm, s.lost_secs? / 60)))
        .collect();
    if !older.is_empty() {
        out.push_str(&format!(
            "\nrestored from an older recovery point: {}",
            older.join(", ")
        ));
    }
    let copies: Vec<&str> = steps
        .iter()
        .filter(|s| s.copy_error.is_some())
        .map(|s| s.vm.as_str())
        .collect();
    if !copies.is_empty() {
        out.push_str(&format!(
            "\nlive restore did not finish copying the disks: {}",
            copies.join(", ")
        ));
    }
    out
}

/// 알릴 끝난 실행: `failed`·`partial`, 그리고 운영 VM을 꺼진 채 남긴 취소한 계획된 이전(리뷰 2)
fn run_needs_alert(r: &DrRun) -> bool {
    match r.status.state {
        DrRunState::Failed | DrRunState::Partial => true,
        DrRunState::Cancelled => r.status.steps.iter().any(|s| {
            s.prepare
                .as_ref()
                .is_some_and(|p| p.restart_error.is_some())
        }),
        _ => false,
    }
}

/// 아직 알리지 않은 끝난 DR 실행([`run_needs_alert`] — 규칙을 만든 뒤 끝난 것)을 `notified`에 적고 돌려준다(끝난 차례).
/// 지운 실행은 잊는다.
fn new_run_failures<'r>(
    notified: &mut BTreeMap<Uuid, i64>,
    runs: &'r [DrRun],
    created: i64,
) -> Vec<&'r DrRun> {
    notified.retain(|id, _| runs.iter().any(|r| r.id == *id));
    let mut out: Vec<&DrRun> = runs
        .iter()
        .filter(|r| run_needs_alert(r))
        // 음수는 멈춤을 알린 표시다(끝난 실패는 따로 알린다).
        .filter(|r| notified.get(&r.id).is_none_or(|at| *at < 0))
        .filter_map(|r| {
            let at = i64::try_from(r.status.finished_at?)
                .unwrap_or(i64::MAX / 1000)
                .saturating_mul(1000);
            (at >= created).then_some(r)
        })
        .collect();
    out.sort_by_key(|r| (r.status.finished_at, r.id));
    for r in &out {
        let at = r.status.finished_at.unwrap_or(0) as i64 * 1000;
        notified.insert(r.id, at);
    }
    out
}

/// 도는 실행 가운데 [`dr::STALL_SECS`] 넘게 나아가지 않은 것(아직 이 멈춤을 알리지 않은 것)을 `notified`에 `-progress_at`으로
/// 적고 돌려준다. 다시 나아가면 `progress_at`이 바뀌어 다음 멈춤을 또 알린다.
fn new_stalls<'r>(
    notified: &mut BTreeMap<Uuid, i64>,
    runs: &'r [DrRun],
    now: i64,
) -> Vec<&'r DrRun> {
    let now = u64::try_from(now).unwrap_or(0);
    let mut out = Vec::new();
    for r in runs.iter().filter(|r| !r.status.state.is_finished()) {
        let since = r.status.progress_at.max(r.status.started_at);
        if now < since + dr::STALL_SECS {
            continue;
        }
        let mark = -i64::try_from(since).unwrap_or(i64::MAX);
        if notified.get(&r.id) == Some(&mark) {
            continue;
        }
        notified.insert(r.id, mark);
        out.push(r);
    }
    out
}

fn created_ms(id: Uuid) -> i64 {
    id.get_timestamp().map_or(0, |ts| {
        let (secs, nanos) = ts.to_unix();
        secs as i64 * 1000 + i64::from(nanos / 1_000_000)
    })
}

/// 클러스터 이름(없으면 `orbivisor`)
pub(crate) fn cluster_name(cluster: &Cluster) -> String {
    cluster
        .list::<ClusterSpec>()
        .ok()
        .and_then(|(_, c)| c.into_iter().next())
        .map_or_else(|| "orbivisor".into(), |c| c.shown_name().to_string())
}

/// 이 노드가 가진 `firing` 경보 수(심각도 순: info, warning, critical). 노드 경보와, 리더면 리더 경보다. 장부가 없으면
/// None이다(Prometheus `orbivisor_alerts_firing`).
pub(crate) fn firing_counts(state: &AppState) -> Option<[u64; 3]> {
    let book = state.alerts.as_ref()?;
    let rules: BTreeMap<Uuid, Typed<AlertRuleSpec>> = state
        .cluster
        .list::<AlertRuleSpec>()
        .ok()?
        .1
        .into_iter()
        .map(|r| (r.id, r))
        .collect();
    let mut counts = [0u64; 3];
    let mut add = |a: &ActiveAlert| {
        if a.state == AlertState::Firing
            && let Some(r) = rules.get(&a.rule)
        {
            counts[r.spec.severity as usize] += 1;
        }
    };
    book.firing().iter().for_each(&mut add);
    if state.cluster.members().leader == Some(NodeId(state.node)) {
        for r in rules.values() {
            r.status.active.iter().for_each(&mut add);
        }
    }
    Some(counts)
}

#[cfg(test)]
mod tests {
    use orbivisor_types::resource::Resource;
    use serde_json::{Value, json};

    use super::*;

    const NOW: i64 = 1_700_000_000_000;

    /// 리뷰 2 m5: 같은 임기의 관찰은 앞서 안 게이트웨이 주인을 이어 받는다(주인이 없던 관찰을 지나도 A → B를 본다).
    /// 다른 임기의 것은 받지 않는다.
    #[test]
    fn hosting_is_remembered_across_observations_without_it() {
        let r = Uuid::from_u128(7);
        let obs = |term: u64, host: Option<&str>| SdnObservations {
            term,
            at: 1,
            hosting: host.map(|h| (r, h.to_string())).into_iter().collect(),
            monitors: vec![],
        };
        let a = merge_hosting(None, obs(3, Some("a")));
        let none = merge_hosting(Some(&a), obs(3, None));
        assert_eq!(none.hosting.get(&r).map(String::as_str), Some("a"));
        let b = merge_hosting(Some(&none), obs(3, Some("b")));
        assert_eq!(b.hosting.get(&r).map(String::as_str), Some("b"));
        let other = merge_hosting(Some(&a), obs(4, None));
        assert!(other.hosting.is_empty());
    }

    /// 리뷰 2(계획 82): 대상 키가 같은 발견은 처음 것만 남는다.
    #[test]
    fn duplicate_subjects_are_dropped() {
        let r = rule();
        let found = |n: u128, d: &str| SdnFinding {
            subject: vm(n),
            holds: Some(true),
            detail: Some(d.to_string()),
        };
        let kept = unique_subjects(r.id, vec![found(1, "a"), found(2, "b"), found(1, "c")]);
        let details: Vec<_> = kept.iter().map(|f| f.detail.as_deref()).collect();
        assert_eq!(details, [Some("a"), Some("b")]);
    }

    /// 리뷰 2 m5: 같은 대상의 같은 일은 `repeat_secs` 안에 한 번만 보낸다. 다른 대상·다른 일(되돌아감)·창이 지난 뒤에는
    /// 보낸다.
    #[test]
    fn events_are_damped_per_subject() {
        let mut r = rule();
        r.spec.repeat_secs = 60;
        let found = |n: u128, d: &str| SdnFinding {
            subject: vm(n),
            holds: Some(true),
            detail: Some(d.to_string()),
        };
        let mut sent = HashMap::new();
        assert_eq!(
            damp_events(&mut sent, &r, vec![found(1, "a→b")], NOW).len(),
            1
        );
        assert_eq!(
            damp_events(&mut sent, &r, vec![found(1, "b→a")], NOW + 5_000).len(),
            1
        );
        assert!(damp_events(&mut sent, &r, vec![found(1, "a→b")], NOW + 10_000).is_empty());
        assert!(damp_events(&mut sent, &r, vec![found(1, "b→a")], NOW + 15_000).is_empty());
        assert_eq!(
            damp_events(&mut sent, &r, vec![found(2, "a→b")], NOW + 10_000).len(),
            1
        );
        assert_eq!(
            damp_events(&mut sent, &r, vec![found(1, "a→b")], NOW + 61_000).len(),
            1
        );
    }

    /// 리뷰 1 A1: 리더 자리 트리 경보가 울리는 동안 맞은 조건의 값만 바뀌면 상태가 그대로다(Raft에 다시 쓰지 않음). 다시
    /// 보낼 때(`repeat_secs`)는 새 값을 싣는다.
    #[test]
    fn a_firing_tree_alert_is_not_rewritten_for_new_values() {
        let mut r = rule();
        r.spec.repeat_secs = 600;
        let verdict = |v: f64| {
            (
                vm(1),
                orbivisor_types::alert::tree::Verdict {
                    truth: orbivisor_types::alert::Truth::True,
                    value: None,
                    matched: vec![orbivisor_types::alert::tree::Match {
                        path: "condition.of[0]".into(),
                        text: format!("cpu {v} > 90"),
                        value: Some(v),
                    }],
                    result: serde_json::from_value(json!({"truth": "true"})).unwrap(),
                },
            )
        };
        let (first, out) = tree_rule(NOW, &r, vec![verdict(95.0)], 60_000);
        assert_eq!(out.len(), 1);
        assert_eq!(first.active[0].state, AlertState::Firing);
        r.status = first.clone();
        let (second, out) = tree_rule(NOW + 5_000, &r, vec![verdict(97.5)], 60_000);
        assert!(out.is_empty());
        assert_eq!(second, first, "no Raft write while only the values move");
        r.status = second;
        let (third, out) = tree_rule(NOW + 601_000, &r, vec![verdict(99.0)], 60_000);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].alert.matched[0].text, "cpu 99 > 90");
        assert_eq!(third.active[0].matched[0].text, "cpu 99 > 90");
    }

    fn rule() -> AlertRule {
        let spec: AlertRuleSpec = serde_json::from_value(json!({
            "condition": {"kind": "vm_failed"}, "severity": "warning", "targets": ["ops"]
        }))
        .unwrap();
        Resource::new("vm-failed", spec)
    }

    fn vm(n: u128) -> AlertSubject {
        AlertSubject {
            kind: SubjectKind::Vm,
            id: Uuid::from_u128(n),
            name: format!("vm{n}"),
            node: Some("node1".into()),
            port: None,
            component: None,
        }
    }

    fn firing(rule: &AlertRule, n: u128) -> ActiveAlert {
        ActiveAlert {
            rule: rule.id,
            subject: vm(n),
            state: AlertState::Firing,
            since: NOW - 60_000,
            value: None,
            last_sent: Some(NOW - 60_000),
            clear_since: None,
            matched: Vec::new(),
        }
    }

    /// 아직 보지 않은 지금 경보까지 세어 새 경보를 받으므로 활성 경보는 상한을 넘지 않는다(리뷰 1 #6).
    #[test]
    fn the_active_alert_cap_counts_alerts_not_yet_seen() {
        let r = rule();
        let old: Vec<ActiveAlert> = (0..MAX_ACTIVE as u128).map(|n| firing(&r, n)).collect();
        let holds = Some(Observation::new(true, None));
        // 새 대상이 앞에, 지금 경보가 모두 뒤에 온다.
        let observed = std::iter::once((&r, vm(10_000), holds))
            .chain((0..MAX_ACTIVE as u128).map(|n| (&r, vm(n), holds)))
            .collect();
        let s = step_node_alerts(
            observed,
            &HashMap::new(),
            &old,
            false,
            NOW,
            RESOLVE_AFTER_MS,
        );
        assert!(s.overflow);
        assert_eq!(s.active.len(), MAX_ACTIVE);
        assert!(s.out.is_empty());
    }

    /// 목록을 읽지 못해 보지 못한 경보는 알림 없이 빼지 않고 그대로 둔다. 다 보았는데 없으면 뺀다(리뷰 1 #7).
    #[test]
    fn unseen_alerts_stay_when_the_lists_could_not_be_read() {
        let r = rule();
        let old = vec![firing(&r, 1), firing(&r, 2)];
        let observed = vec![(&r, vm(1), Some(Observation::new(true, None)))];
        let kept = step_node_alerts(
            observed.clone(),
            &HashMap::new(),
            &old,
            true,
            NOW,
            RESOLVE_AFTER_MS,
        );
        assert_eq!(kept.active, old);
        assert!(kept.out.is_empty());
        let dropped = step_node_alerts(
            observed,
            &HashMap::new(),
            &old,
            false,
            NOW,
            RESOLVE_AFTER_MS,
        );
        assert_eq!(dropped.active, [firing(&r, 1)]);
        // 값을 모르면(`None`) 단계를 그대로 둔다.
        let unknown = vec![(&r, vm(1), None), (&r, vm(2), None)];
        let s = step_node_alerts(unknown, &HashMap::new(), &old, false, NOW, RESOLVE_AFTER_MS);
        assert_eq!(s.active, old);
    }

    fn job(n: u128, finished_at: u64, failed: u32) -> BackupJob {
        let spec = serde_json::from_value(json!({
            "vms": {"labels": {"tier": "prod"}}, "pool": "backups", "schedule": {"at": "03:00"},
        }))
        .unwrap();
        let mut job: BackupJob = Resource::new(format!("job{n}"), spec);
        job.id = Uuid::from_u128(n);
        job.status.last_run = Some(orbivisor_types::backup_job::JobRunResult {
            started_at: finished_at - 10,
            finished_at,
            ok: 1,
            failed,
            kept_locked: 0,
        });
        job
    }

    /// 규칙을 끈 동안의 실패도 알린 것으로 적어 두므로 다시 켰을 때 보내지 않는다. 새 실패만 보낸다(리뷰 1 #13).
    #[test]
    fn failures_while_a_rule_was_off_are_not_sent_later() {
        let created = 1_000_000;
        let mut notified = BTreeMap::new();
        // 규칙이 꺼진 동안 실패했다(꺼진 동안에도 부른다).
        let jobs = vec![job(1, 2_000, 1), job(2, 2_000, 0)];
        let failed = new_failures(&mut notified, &jobs, created);
        assert_eq!(failed.len(), 1);
        assert_eq!(notified, BTreeMap::from([(Uuid::from_u128(1), 2_000_000)]));
        // 다시 켰다: 같은 실행은 알리지 않고 새 실패만 알린다.
        assert!(new_failures(&mut notified, &jobs, created).is_empty());
        let jobs = vec![job(1, 3_000, 2)];
        assert_eq!(new_failures(&mut notified, &jobs, created).len(), 1);
        // 규칙을 만들기 전에 끝난 실행과 지운 작업은 보지 않는다.
        assert!(new_failures(&mut notified, &[job(3, 500, 1)], created).is_empty());
        assert!(!notified.contains_key(&Uuid::from_u128(1)));
    }

    /// 리뷰 2(계획 76): 운영 쪽에서 꺼진 채 남은 VM·오래된 사본·라이브 복사 실패를 알림 본문에 적고, 운영 VM을 꺼진 채 남긴
    /// 취소한 계획된 이전도 알린다.
    #[test]
    fn dr_run_warnings_name_what_was_left_behind() {
        let spec: orbivisor_types::dr::RecoveryPlanSpec = serde_json::from_value(json!({
            "source": "prod", "pool": "dr",
            "groups": [ { "name": "all", "vms": [ { "vm": "db1" }, { "vm": "web1" } ] } ]
        }))
        .unwrap();
        let mut run: DrRun = Resource::new(
            "r",
            DrRunSpec {
                plan: Uuid::nil(),
                plan_name: "p".into(),
                kind: DrRunKind::FailoverPlanned,
                plan_spec: spec,
                max_parallel: 4,
                cleanup: None,
                allow_missing: false,
                skip_vms: Vec::new(),
                point_in_time: None,
            },
        );
        run.status = serde_json::from_value(json!({
            "state": "cancelled", "started_at": 1, "finished_at": 2,
            "steps": [
                { "group": "all", "vm": "db1", "phase": "skipped", "at": 1,
                  "prepare": { "stage": "backup", "stopped": true, "restarted": true, "restart_error": "HTTP 403" } },
                { "group": "all", "vm": "web1", "phase": "ready", "at": 1, "lost_secs": 7200,
                  "copy_error": "mirror broke" }
            ]
        }))
        .unwrap();
        assert!(run_needs_alert(&run));
        let w = dr_run_warnings(&run);
        assert!(w.contains("source VM left stopped: db1 (HTTP 403)"), "{w}");
        assert!(w.contains("web1 (120 min older)"), "{w}");
        assert!(w.contains("did not finish copying the disks: web1"), "{w}");
        run.status.steps[0].prepare.as_mut().unwrap().restart_error = None;
        assert!(!run_needs_alert(&run));
    }

    // ---- 계획 81 용량 조건 ----

    fn capacity_rule(condition: Value) -> AlertRule {
        let spec: AlertRuleSpec = serde_json::from_value(json!({
            "condition": condition, "severity": "warning", "targets": []
        }))
        .unwrap();
        Resource::new("cap", spec)
    }

    fn failure(name: &str, level: orbivisor_types::simulate::ReadinessLevel) -> NodeFailureSummary {
        NodeFailureSummary {
            node: Uuid::from_u128(name.len() as u128),
            name: name.into(),
            ha_vms: 0,
            moves: 0,
            stranded: vec![],
            broken_rules: vec![],
            overcommitted_nodes: vec![],
            oom_risk_nodes: vec![],
            spare_mib: 0,
            level,
            hidden_vms: 0,
        }
    }

    fn stranded(
        vm: &str,
        reason: &str,
        stays_stopped: bool,
    ) -> orbivisor_types::simulate::SimStranded {
        orbivisor_types::simulate::SimStranded {
            vm: Uuid::nil(),
            vm_name: vm.into(),
            from: Uuid::nil(),
            from_name: "b".into(),
            reason: reason.into(),
            stays_stopped,
        }
    }

    /// `ha_capacity_insufficient`: 문턱 `insufficient`는 못 켬만, `degraded`는 넘침도 울리고, 문구가 못 켜는 VM과 이유(꺼진 채
    /// 두는 VM 빼고)나 넘치는 노드를 말한다. 노드 거르기를 따른다.
    #[test]
    fn ha_capacity_findings_follow_the_level_and_name_what_fails() {
        use orbivisor_types::simulate::ReadinessLevel;
        let mut b = failure("bb", ReadinessLevel::Insufficient);
        b.stranded = vec![
            stranded("db1", "no node can run this VM", false),
            stranded("idle", "no node", true),
            stranded("web4", "placement rules leave no node: web-spread", false),
        ];
        let mut c = failure("ccc", ReadinessLevel::Degraded);
        c.overcommitted_nodes = vec!["a".into()];
        c.broken_rules = vec!["spread".into()];
        let readiness = HaReadiness {
            level: ReadinessLevel::Insufficient,
            spare_mib: 0,
            worst: Some("bb".into()),
            reserve: None,
            nodes: vec![failure("a", ReadinessLevel::Ok), b, c],
        };
        let seen = |rule: &AlertRule, level| {
            ha_capacity_findings(rule, level, &readiness)
                .into_iter()
                .map(|(s, holds, detail)| (s.name, holds, detail))
                .collect::<Vec<_>>()
        };
        let rule = capacity_rule(json!({"kind": "ha_capacity_insufficient"}));
        let got = seen(&rule, HaAlertLevel::Insufficient);
        assert_eq!(
            got,
            [
                ("a".into(), false, None),
                (
                    "bb".into(),
                    true,
                    Some(
                        "If bb fails, 2 HA VMs cannot start (db1: no node can run this VM; \
                         web4: placement rules leave no node: web-spread)"
                            .into()
                    )
                ),
                ("ccc".into(), false, None),
            ]
        );
        let got = seen(&rule, HaAlertLevel::Degraded);
        assert_eq!(
            got[2],
            (
                "ccc".into(),
                true,
                Some(
                    "If ccc fails, memory is overcommitted on a; placement rules are broken: spread"
                        .into()
                )
            )
        );
        assert!(got[1].1 && !got[0].1);
        let mut only = rule.clone();
        only.spec.nodes = vec!["ccc".into()];
        assert_eq!(seen(&only, HaAlertLevel::Insufficient).len(), 1);
    }

    fn trend(
        status: orbivisor_types::forecast::TrendStatus,
        full_in: Option<(i64, i64)>,
    ) -> orbivisor_types::forecast::Trend {
        use orbivisor_types::forecast::{DAY_MS, FullRange, Trend, TrendUnit};
        let today = NOW.div_euclid(DAY_MS) * DAY_MS;
        Trend {
            status,
            unit: TrendUnit::Mib,
            current: Some(1.0),
            capacity: 2.0,
            slope_per_day: None,
            intercept: None,
            r2: None,
            unsteady: false,
            days_used: 28,
            days_missing: 0,
            days_needed: 0,
            horizon_days: 84,
            warn_at: None,
            full_at: full_in.map(|(full, _)| today + full * DAY_MS),
            full_range: full_in.map(|(full, early)| FullRange {
                early: today + early * DAY_MS,
                late: Some(today + (2 * full - early) * DAY_MS),
            }),
            daily: vec![],
        }
    }

    fn forecast() -> ForecastResponse {
        use orbivisor_types::forecast::{
            ClusterForecast, ForecastPartial, NodeForecast, PoolForecast, TrendStatus as S,
        };
        let flat = || trend(S::NoGrowth, None);
        ForecastResponse {
            generated_at: NOW,
            window_days: 28,
            vcpu_ratio: 4.0,
            ratio_source: None,
            memory_ratio: None,
            revision: 1,
            cluster: ClusterForecast {
                cpu: trend(S::LowConfidence, Some((5, 3))),
                memory: trend(S::Ok, Some((40, 25))),
                vcpus_alloc: trend(S::AlreadyFull, None),
                memory_alloc: flat(),
            },
            nodes: vec![NodeForecast {
                id: Uuid::from_u128(7),
                node: "n1".into(),
                cpu: trend(S::InsufficientData, None),
                memory: trend(S::Ok, Some((60, 45))),
                vcpus_alloc: flat(),
                memory_alloc: flat(),
                data_fs: trend(S::AlreadyFull, None),
            }],
            pools: vec![PoolForecast {
                id: Uuid::from_u128(9),
                pool: "ceph".into(),
                shared: true,
                node: "n1".into(),
                used: trend(S::Ok, Some((21, 14))),
                provisioned: trend(S::AlreadyFull, None),
            }],
            partial: ForecastPartial::default(),
        }
    }

    /// `capacity_runway`: 기본은 실제 셋(cpu·memory·pool_used), 80 % 구간의 이른 끝이 `days`일 안인 `ok`이거나 이미 가득
    /// 찬 것만 울린다 — `low_confidence`·`insufficient_data`는 아무리 가까워도 울리지 않는다. 노드를 고르면 그 노드만 본다.
    #[test]
    fn runway_findings_fire_only_on_confident_or_full_trends_within_the_days() {
        let f = forecast();
        let cluster = Some((Uuid::from_u128(1), "lab".into()));
        let seen = |rule: &AlertRule, days, resources: &[RunwayResource]| {
            runway_findings(rule, days, resources, &f, cluster.clone())
                .into_iter()
                .map(|(s, holds, detail)| (s.kind, s.name, holds, detail))
                .collect::<Vec<_>>()
        };
        let rule = capacity_rule(json!({"kind": "capacity_runway"}));
        let got = seen(&rule, 30, &[]);
        assert_eq!(
            got,
            [
                // 클러스터 CPU는 낮은 신뢰(3일 뒤라도 울리지 않음), 메모리는 25일 뒤가 이른 끝 → 울림
                (
                    SubjectKind::Cluster,
                    "lab".into(),
                    true,
                    Some(
                        "cluster memory may be full in 40 days (2023-12-24; 80 % range 2023-12-09 ~ 2024-01-08)"
                            .into()
                    )
                ),
                (
                    SubjectKind::Pool,
                    "ceph".into(),
                    true,
                    Some(
                        "pool ceph used may be full in 21 days (2023-12-05; 80 % range 2023-11-28 ~ 2023-12-12)"
                            .into()
                    )
                ),
                // 노드 메모리의 이른 끝은 45일 뒤
                (SubjectKind::Node, "n1".into(), false, None),
            ]
        );
        // 경보 값(계획 120 — 홈의 "약 N일 남음"): 울리는 대상마다 가장 이른 가득 참까지 남은 날
        let left: Vec<Option<i64>> = runway_left(&rule, 30, &[], &f, cluster.clone())
            .into_iter()
            .map(|(_, _, _, d)| d)
            .collect();
        assert_eq!(left, [Some(40), Some(21), None]);
        // 고른 자원: 할당 vCPU(이미 가득)·풀 프로비전(이미 가득), 날은 10일 — 메모리·풀 사용은 이제 멀다.
        let got = seen(
            &rule,
            10,
            &[RunwayResource::VcpusAlloc, RunwayResource::PoolProvisioned],
        );
        assert_eq!(
            got[0].3.as_deref(),
            Some("cluster vcpus_alloc is already full")
        );
        assert_eq!(
            got[1].3.as_deref(),
            Some("pool ceph provisioned is already full")
        );
        assert!(!got[2].2);
        // 노드를 고르면 클러스터·풀은 보지 않는다.
        let mut only = rule.clone();
        only.spec.nodes = vec!["n1".into()];
        let got = seen(&only, 50, &[]);
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].0, got[0].2), (SubjectKind::Node, true), "{got:?}");
    }

    /// 흔들리는 추세(`unsteady` — 시험 자료로 오르내린 풀)는 지금 사용이 주의 선(80 %) 아래면 울리지 않는다: 실험실
    /// 풀이 18 %인데 "20일 뒤 가득"으로 사흘째 울렸다(사용자 2026-12-20). 주의 선을 넘었으면 울린다.
    #[test]
    fn an_unsteady_trend_fires_only_above_the_warn_line() {
        let cluster = Some((Uuid::from_u128(1), "lab".into()));
        let rule = capacity_rule(json!({"kind": "capacity_runway"}));
        let pool_fires = |current: f64| {
            let mut f = forecast();
            let used = &mut f.pools[0].used;
            used.unsteady = true;
            used.current = Some(current);
            runway_findings(&rule, 30, &[], &f, cluster.clone())
                .into_iter()
                .find(|(s, ..)| s.kind == SubjectKind::Pool)
                .unwrap()
                .1
        };
        // 용량 2.0의 50 %
        assert!(!pool_fires(1.0));
        // 85 %
        assert!(pool_fires(1.7));
    }

    /// 노드 로컬 풀은 노드마다 한 줄이 온다(실험실 2026-12-21): 풀마다 경보 하나, 문구에 노드, 대상 노드·남은 날은 가장
    /// 먼저 차는 줄의 것. 어느 노드도 울리지 않으면 풀리고 첫 줄의 노드다.
    #[test]
    fn a_local_pool_on_several_nodes_gives_one_alert_naming_the_node() {
        use orbivisor_types::forecast::{PoolForecast, TrendStatus as S};
        let cluster = Some((Uuid::from_u128(1), "lab".into()));
        let rule = capacity_rule(json!({"kind": "capacity_runway"}));
        let row = |node: &str, used| PoolForecast {
            id: Uuid::from_u128(5),
            pool: "local".into(),
            shared: false,
            node: node.into(),
            used,
            provisioned: trend(S::NoGrowth, None),
        };
        let mut f = forecast();
        f.pools = vec![
            row("n1", trend(S::BeyondHorizon, None)),
            row("n2", trend(S::Ok, Some((16, 10)))),
        ];
        let got: Vec<_> = runway_left(&rule, 30, &[], &f, cluster.clone())
            .into_iter()
            .filter(|(s, ..)| s.kind == SubjectKind::Pool)
            .collect();
        assert_eq!(got.len(), 1, "{got:?}");
        let (s, holds, detail, left) = &got[0];
        assert_eq!((s.name.as_str(), s.node.as_deref()), ("local", Some("n2")));
        assert!(*holds);
        assert_eq!(
            detail.as_deref(),
            Some(
                "pool local on n2 used may be full in 16 days (2023-11-30; 80 % range 2023-11-24 ~ 2023-12-06)"
            )
        );
        assert_eq!(*left, Some(16));
        // 아무 노드도 차지 않으면 풀리고 대상 노드는 첫 줄
        f.pools[1].used = trend(S::NoGrowth, None);
        let got: Vec<_> = runway_left(&rule, 30, &[], &f, cluster)
            .into_iter()
            .filter(|(s, ..)| s.kind == SubjectKind::Pool)
            .collect();
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].0.node.as_deref(), got[0].1), (Some("n1"), false));
    }

    /// 리뷰 1: 노드가 빠진 예측은 클러스터 경보를 그대로 둔다(풀었다 다시 울리지 않게). 빠진 노드·풀도 그대로.
    #[test]
    fn a_partial_forecast_keeps_the_cluster_alert() {
        let subject = |kind, name: &str| AlertSubject {
            kind,
            id: Uuid::nil(),
            name: name.into(),
            node: None,
            port: None,
            component: None,
        };
        let mut f = forecast();
        let cluster = subject(SubjectKind::Cluster, "lab");
        assert!(!runway_unknown(&f, &cluster));
        f.partial.unreachable = vec!["n2".into()];
        assert!(runway_unknown(&f, &cluster));
        assert!(runway_unknown(&f, &subject(SubjectKind::Node, "n2")));
        assert!(!runway_unknown(&f, &subject(SubjectKind::Node, "n1")));
        f.partial = Default::default();
        f.partial.unknown_pools = vec!["ceph".into()];
        assert!(runway_unknown(&f, &subject(SubjectKind::Pool, "ceph")));
        // 풀만 모르는 예측의 클러스터 추세는 그대로 믿는다.
        assert!(!runway_unknown(&f, &cluster));
    }
}
