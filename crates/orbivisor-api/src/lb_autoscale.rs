//! 부하 분산 자동 확장·축소(계획 156): 리더가 10초마다 자동 확장을 켠 부하 분산기의 멤버 VM 사용률을 보고, 원본 VM을 복제해
//! 붙이거나(복제 Task — 계획 157) 만든 복제를 떼고 지운다.
//!
//! 할 일은 부하 분산기 상태(`status.autoscale`)에 먼저 적고(리비전 확인) 다음 고리에서 한다. 모든 단계는 다시 해도 되므로
//! 리더가 바뀌어도 이어 간다. "몇 분 이어졌나"([`Tracker`])만 리더의 메모리에 있다.
//!
//! 지우는 것은 상태에 id가 적힌 복제뿐이고, 사람이 손댄 복제([`not_ours`])는 지우지 않고 떼어 둔다(`held`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::lb_autoscale::{
    AUTOSCALE_LABEL, AutoscaleClone, AutoscaleEvent, AutoscaleEventKind as Event, ClonePhase,
    Decision, LbAutoscale, LbAutoscaleState, MacPair, Tracker, Usage,
};
use orbivisor_types::load_balancer::{
    LbListener, LoadBalancer, LoadBalancerSpec, LoadBalancerStatus, MAX_MEMBERS,
};
use orbivisor_types::node::LB_AUTOSCALE;
use orbivisor_types::storage::{Volume, VolumeSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState};
use orbivisor_types::upgrade::ClusterUpgradeSpec;
use orbivisor_types::vm::{PowerState, Vm, VmPhase, VmSpec};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::audit::system_entry;
use crate::dr::scheduler::engine;
use crate::error::ApiError;
use crate::snapshots::CloneRequest;
use crate::state::AppState;
use crate::vms::{ActionQuery, StopMode, is_stopped};

/// 보는 간격
pub const AUTOSCALE_INTERVAL: Duration = Duration::from_secs(10);
/// 사용률을 평균 내는 최근 점의 수(5초마다 하나 — 60초)
const SAMPLES: u32 = 12;
/// 켜진 뒤 붙이기 전에 기다리는 시간(초)
const WARMUP: u64 = 60;
/// 이 안에 켜지지 않으면 치운다(초).
const START_LIMIT: u64 = 300;
/// 뗀 뒤 하던 연결이 끝나기를 기다리는 시간(초)
const DRAIN: u64 = 60;
/// 게스트가 스스로 꺼지기를 기다리는 시간(초). 지나면 강제로 끈다.
const STOP_LIMIT: u64 = 180;
/// 지우지 못하는 볼륨을 포기하는 시간(초)
const DELETE_LIMIT: u64 = 600;
/// 늘리거나 줄인 뒤 쉬는 시간(초)
const COOLDOWN: u64 = 300;
/// 실패한 뒤 다시 해 보기까지(초) — 이어서 실패하면 두 배씩, [`BACKOFF_MAX`]까지
const BACKOFF: u64 = 60;
const BACKOFF_MAX: u64 = 1800;
/// 다시 해 볼 때가 지나고도 늘릴 일이 없으면 지난 실패를 잊기까지(초)
const FORGET: u64 = 600;
/// 실패한 강제 끄기를 다시 하기까지(초)
const STOP_RETRY: u64 = 60;
/// VM 이름의 상한
const MAX_NAME: usize = 63;

/// 자동 확장 반복 작업. 모든 노드에서 띄우고 리더인 노드에서만 일한다.
pub struct AutoscaleKeeper {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl AutoscaleKeeper {
    pub fn spawn(state: Arc<AppState>, every: Duration) -> Self {
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run(state, every, rx)),
        }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

async fn run(state: Arc<AppState>, every: Duration, mut shutdown: oneshot::Receiver<()>) {
    let mut interval = tokio::time::interval(every);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut ticker = AutoscaleTicker::new(state.clone());
    let mut proxies = crate::lb_proxy::ProxyTicker::new(state);
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        tokio::select! {
            _ = &mut shutdown => return,
            _ = Box::pin(async {
                // 프록시가 모자란 것이 먼저다.
                proxies.tick_once(now).await;
                ticker.tick_once(now).await;
            }) => {}
        }
    }
}

/// 원본 `source`의 복제 이름: `<원본>-as-<무작위 4자리>`(63자 안)
pub(crate) fn clone_name(source: &str) -> String {
    derived_name(source, "as")
}

/// `<source>-<tag>-<무작위 4자리>`(63자 안)
pub(crate) fn derived_name(source: &str, tag: &str) -> String {
    let id = Uuid::new_v4().simple().to_string();
    let suffix = format!("-{tag}-{}", &id[..4]);
    let mut end = (MAX_NAME - suffix.len()).min(source.len());
    while !source.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{suffix}", source[..end].trim_end_matches('-'))
}

/// 이어진 실패가 `failures`번일 때 다시 해 보기까지(초)
pub(crate) fn backoff(failures: u32) -> u64 {
    (BACKOFF << failures.saturating_sub(1).min(5)).min(BACKOFF_MAX)
}

/// 옛 노드가 있거나 클러스터 업그레이드 중이거나 백업에서 되살린 것을 확인하기 전이면 움직이지 않는다.
pub(crate) async fn may_act(cluster: &Cluster, feature: &str) -> bool {
    let upgrading = cluster.list::<ClusterUpgradeSpec>().map_or(true, |(_, u)| {
        u.iter().any(|u| !u.status.state.is_finished())
    });
    crate::cluster::missing_feature(cluster, feature).is_ok_and(|m| m.is_empty())
        && !upgrading
        && !crate::restore_hold::active(cluster)
        && cluster.read_barrier().await.is_ok()
}

/// 게스트에 끄라고 하고, 시킨 지(`age`) 오래면 강제로 끈다. 여러 번 불러도 된다.
pub(crate) async fn stop_vm(
    state: &Arc<AppState>,
    vm: &Vm,
    age: u64,
    now: u64,
) -> Result<(), String> {
    let mode = if age >= STOP_LIMIT {
        // 노드가 꺼져 있으면 Task가 끝나지 않는다: 하던 것이 있거나 방금 실패했으면 더 만들지 않는다.
        let tasks = state.cluster.list::<TaskSpec>();
        let (_, tasks) = tasks.map_err(|e| e.to_string())?;
        let recent = |t: &Task| {
            let at = t.status.finished_at.unwrap_or(0) / 1000;
            !t.status.state.is_finished() || now.saturating_sub(at) < STOP_RETRY
        };
        if tasks
            .iter()
            .any(|t| t.spec.target == vm.id && t.spec.op == TaskOp::VmForceStop && recent(t))
        {
            return Ok(());
        }
        StopMode::Force
    } else if vm.spec.power == PowerState::Stopped {
        return Ok(());
    } else {
        StopMode::default()
    };
    let query = ActionQuery {
        mode,
        dry_run: false,
    };
    let stop = crate::vms::act_on_vm(state, engine(), vm.id.to_string(), "stop".into(), query);
    match Box::pin(stop).await {
        Ok(_) => Ok(()),
        Err(e) => Err(format!("cannot stop {}: {}", vm.name, e.message)),
    }
}

/// 복제 요청: 만든 뒤 켜고, 만든 Task의 id를 레이블에 적는다.
pub(crate) fn clone_request(name: String, task: Uuid) -> CloneRequest {
    CloneRequest {
        name,
        start: true,
        labels: BTreeMap::from([(AUTOSCALE_LABEL.into(), task.to_string())]),
        ..Default::default()
    }
}

/// 게스트 안에서 본 메모리 사용률(%). Orbivisor 게스트 에이전트가 답하지 않으면 없다.
pub(crate) async fn guest_memory(state: &AppState, vm: &Vm) -> Option<f64> {
    let m = crate::guest::cached_info(state, vm).await?.metrics?;
    (m.mem_total > 0)
        .then(|| m.mem_total.saturating_sub(m.mem_available) as f64 / m.mem_total as f64 * 100.0)
}

/// 자동으로 지우면 안 되는 까닭: 우리가 만든 그대로의 복제가 아니다.
fn not_ours(
    state: &AppState,
    cfg: &LbAutoscale,
    clone: &AutoscaleClone,
    vm: &Vm,
    world: &World,
) -> Result<Option<String>, ApiError> {
    if vm.id == cfg.source || vm.spec.template {
        return Ok(Some("the VM is the source or a template".into()));
    }
    if vm.labels.get(AUTOSCALE_LABEL) != Some(&clone.task.to_string()) {
        return Ok(Some(format!("the label {AUTOSCALE_LABEL} was changed")));
    }
    // 저장된 스펙이 가리키면(합친 멤버는 빼고) 사람이 쓰는 VM이다: 다른 부하 분산기의 멤버·원본, 이 부하 분산기에 직접 넣은 멤버
    if let Some(lb) = world.lbs.iter().find(|l| {
        let mut members = l.spec.listeners.iter().flat_map(LbListener::all_members);
        members.any(|m| m.vm == Some(vm.id))
            || l.spec.autoscale.as_ref().is_some_and(|a| a.source == vm.id)
    }) {
        return Ok(Some(format!("load balancer {:?} uses the VM", lb.name)));
    }
    if crate::snapshots::count_snapshots(state, vm.id)? > 0 {
        return Ok(Some("the VM has snapshots".into()));
    }
    let made = |name: &str| {
        world
            .volumes
            .iter()
            .any(|v| v.name == name && clone.volumes.contains(&v.id))
    };
    if let Some(d) = vm.spec.disks.iter().find(|d| !made(&d.volume)) {
        return Ok(Some(format!(
            "disk {:?} was attached after the VM was cloned",
            d.volume
        )));
    }
    Ok(None)
}

/// 복제 Task가 만든 볼륨인지: 이름이 복제 VM 이름으로 시작하고 Task가 끝나기 전에 생겼다. 끝난 뒤 사용자가 붙인 디스크를
/// 가려낸다(가려낸 디스크가 붙어 있으면 [`not_ours`]가 지우지 않는다).
fn made_by(task: &Task, vm: &str, volume: &Volume) -> bool {
    let created = volume.id.get_timestamp().map_or(u64::MAX, |t| {
        let (secs, nanos) = t.to_unix();
        secs * 1000 + u64::from(nanos / 1_000_000)
    });
    // 볼륨 이름은 63자로 자르고 번호를 붙인다(`tasks::volume_name`).
    let mut end = vm.len().min(MAX_NAME - 4);
    while !vm.is_char_boundary(end) {
        end -= 1;
    }
    let prefix = vm[..end].trim_end_matches('-');
    volume.name.starts_with(prefix) && task.status.finished_at.is_none_or(|end| created <= end)
}

/// 한 번 떠 쓰는 클러스터
struct World {
    /// 모든 부하 분산기
    lbs: Vec<LoadBalancer>,
    vms: Vec<Vm>,
    volumes: Vec<Volume>,
    usage: HashMap<Uuid, Usage>,
}

impl World {
    fn vm(&self, id: Uuid) -> Option<&Vm> {
        self.vms.iter().find(|v| v.id == id)
    }
}

/// 멤버 VM의 id들(원본·복제·다른 멤버 모두)
fn members(lb: &LoadBalancer) -> BTreeSet<Uuid> {
    let spec = lb.effective_spec();
    let members = spec.listeners.iter().flat_map(LbListener::all_members);
    members.filter_map(|m| m.nic().map(|(vm, _)| vm)).collect()
}

/// 기록 한 점([`LB_SCALE_FIELDS`] 순서): 켜진 멤버 VM 수, 그 평균 CPU·메모리 %, 늘림·줄임·실패 수
///
/// [`LB_SCALE_FIELDS`]: orbivisor_types::metrics::LB_SCALE_FIELDS
fn scale_values(
    members: &BTreeSet<Uuid>,
    world: &World,
    log: &[AutoscaleEvent],
) -> [Option<f32>; 6] {
    let running = members
        .iter()
        .filter(|id| (world.vm(**id)).is_some_and(|v| v.status.phase == VmPhase::Running));
    let mean = |f: fn(&Usage) -> Option<f64>| {
        let used = members.iter().filter_map(|id| world.usage.get(id));
        let v: Vec<f64> = used.filter(|u| u.running).filter_map(f).collect();
        (!v.is_empty()).then(|| (v.iter().sum::<f64>() / v.len() as f64) as f32)
    };
    let count = |k: Event| Some(log.iter().filter(|e| e.kind == k).count() as f32);
    [
        Some(running.count() as f32),
        mean(|u| u.cpu),
        mean(|u| u.memory),
        count(Event::ScaleOut),
        count(Event::ScaleIn),
        count(Event::Failed),
    ]
}

/// 한 고리의 일(시험이 직접 부른다)
pub struct AutoscaleTicker {
    state: Arc<AppState>,
    trackers: HashMap<Uuid, Tracker>,
    /// 켜진 것을 처음 본 때(복제 VM id → 유닉스 초)
    running_since: HashMap<Uuid, u64>,
}

impl AutoscaleTicker {
    pub fn new(state: Arc<AppState>) -> Self {
        Self {
            state,
            trackers: HashMap::new(),
            running_since: HashMap::new(),
        }
    }

    /// 리더이고 모든 노드가 `lb-autoscale`을 알리면 부하 분산기마다 한 걸음 나아간다. `now`는 유닉스 초.
    pub async fn tick_once(&mut self, now: u64) {
        let state = self.state.clone();
        let cluster = &state.cluster;
        if cluster.members().leader != Some(cluster.id()) {
            self.trackers.clear();
            self.running_since.clear();
            return;
        }
        if !may_act(cluster, LB_AUTOSCALE).await {
            // 보지 못한 동안은 이어진 시간으로 세지 않는다.
            self.trackers.clear();
            return;
        }
        let Ok((_, all)) = cluster.list::<LoadBalancerSpec>() else {
            self.trackers.clear();
            return;
        };
        let mut lbs = all.clone();
        lbs.retain(|l| l.spec.autoscale.is_some() || l.status.autoscale.is_some());
        self.trackers
            .retain(|id, _| lbs.iter().any(|l| l.id == *id));
        if lbs.is_empty() {
            return;
        }
        let world = match self.world(&lbs, all).await {
            Ok(w) => w,
            Err(e) => {
                tracing::warn!(error = %e.message, "autoscale: cannot read the cluster");
                self.trackers.clear();
                return;
            }
        };
        self.running_since.retain(|id, _| {
            world
                .vm(*id)
                .is_some_and(|v| v.status.phase == VmPhase::Running)
        });
        for lb in &lbs {
            self.step(lb, &world, now).await;
        }
    }

    async fn world(&self, lbs: &[LoadBalancer], all: Vec<LoadBalancer>) -> Result<World, ApiError> {
        let vms = self.state.cluster.list::<VmSpec>()?.1;
        let volumes = self.state.cluster.list::<VolumeSpec>()?.1;
        let active = || {
            lbs.iter()
                .filter(|l| l.spec.autoscale.as_ref().is_some_and(|a| a.enabled))
        };
        let wanted: BTreeSet<Uuid> = active().flat_map(members).collect();
        let memory: BTreeSet<Uuid> = active()
            .filter(|l| {
                let cfg = l.spec.autoscale.as_ref();
                cfg.is_some_and(|a| a.scale_out.memory_percent.is_some())
            })
            .flat_map(members)
            .collect();
        let picked: Vec<&Vm> = vms.iter().filter(|v| wanted.contains(&v.id)).collect();
        let groups = crate::metrics::running_by_node(picked.iter().copied());
        let (samples, ..) =
            crate::metrics::read_vm_usage(&self.state, &groups, None, SAMPLES).await?;
        let asks = picked.iter().filter(|v| memory.contains(&v.id));
        let asks = asks.map(|v| async { (v.id, guest_memory(&self.state, v).await) });
        let guest: HashMap<Uuid, Option<f64>> = crate::fan_out::gather(asks.collect())
            .await
            .into_iter()
            .collect();
        let usage = picked
            .iter()
            .map(|v| {
                let cpu: Vec<f64> = samples
                    .get(&v.id)
                    .map(|(_, s)| s.iter().filter_map(|p| p.cpu).collect())
                    .unwrap_or_default();
                let usage = Usage {
                    running: v.status.phase == VmPhase::Running,
                    cpu: (!cpu.is_empty()).then(|| cpu.iter().sum::<f64>() / cpu.len() as f64),
                    memory: guest.get(&v.id).copied().flatten(),
                };
                (v.id, usage)
            })
            .collect();
        Ok(World {
            lbs: all,
            vms,
            volumes,
            usage,
        })
    }

    /// 부하 분산기 하나: 하던 단계를 밀고, 없으면 늘릴지 줄일지 정한다. 바뀐 상태는 읽은 리비전에만 쓴다.
    async fn step(&mut self, lb: &LoadBalancer, world: &World, now: u64) {
        let Some(cfg) = &lb.spec.autoscale else {
            // 설정을 없앴다: 복제는 이미 보통 멤버다.
            self.trackers.remove(&lb.id);
            self.store(lb, None).await;
            return;
        };
        let old = lb.status.autoscale.clone().unwrap_or_default();
        let mut run = Run {
            state: &self.state,
            lb,
            cfg,
            world,
            now,
            next: old.clone(),
            log: Vec::new(),
            running_since: &mut self.running_since,
        };
        // 풀린 문제는 다시 적히지 않는다(실패는 다시 해 볼 때까지 둔다).
        if run.next.failures == 0 {
            run.next.last_error = None;
        }
        run.advance().await;
        if cfg.enabled {
            let tracker = self.trackers.entry(lb.id).or_default();
            let usage: Vec<Usage> = members(lb)
                .iter()
                .filter_map(|id| world.usage.get(id).copied())
                .collect();
            let clones = run.in_service().count();
            let decision = tracker.observe(cfg, &usage, clones, now);
            // 이번에 단계가 바뀌었으면 먼저 적고 다음 고리에서 정한다.
            if run.next.clones == old.clones && !old.busy() {
                run.decide(decision);
            }
        } else {
            self.trackers.remove(&lb.id);
            run.next.capped_since = None;
        }
        let Run { next, log, .. } = run;
        let stored = next != old && self.store(lb, Some(next)).await;
        self.record(lb, world, if stored { &log } else { &[] }, now)
            .await;
        if !stored {
            return;
        }
        for e in log {
            self.state.audit.record(system_entry(
                "lb.autoscale",
                AuditTarget {
                    kind: "load-balancers".into(),
                    key: lb.name.clone(),
                },
                format!(
                    "lb autoscale {} {:?} {}: {}",
                    lb.name, e.kind, e.vm, e.detail
                ),
            ));
        }
    }

    /// 이번 고리의 멤버 수와 평균 사용률, 있은 일을 이 노드(리더)의 지표 기록에 적는다(계획 178). 고리가 10초라 5초 칸 둘에 쓴다.
    async fn record(&self, lb: &LoadBalancer, world: &World, log: &[AutoscaleEvent], now: u64) {
        let Some(source) = self.state.metrics.clone() else {
            return;
        };
        let t = now as i64 * 1000;
        let (id, values) = (lb.id, scale_values(&members(lb), world, log));
        let mut before = values;
        before[3..].fill(Some(0.0));
        let points = [(t - 5000, before), (t, values)];
        let _ = tokio::task::spawn_blocking(move || source.record_lb_scale(id, &points)).await;
    }

    async fn store(&self, lb: &LoadBalancer, autoscale: Option<LbAutoscaleState>) -> bool {
        let status = LoadBalancerStatus {
            autoscale,
            ..lb.status.clone()
        };
        let write = self
            .state
            .cluster
            .update_status_checked::<LoadBalancerSpec>(lb.id, lb.revision, &status)
            .await;
        if let Err(e) = &write {
            tracing::debug!(lb = %lb.name, error = %e, "autoscale: state not stored; trying again");
        }
        write.is_ok()
    }
}

/// 부하 분산기 하나의 한 걸음
struct Run<'a> {
    state: &'a Arc<AppState>,
    lb: &'a LoadBalancer,
    cfg: &'a LbAutoscale,
    world: &'a World,
    now: u64,
    next: LbAutoscaleState,
    /// 이번에 적은 일(감사로)
    log: Vec<AutoscaleEvent>,
    running_since: &'a mut HashMap<Uuid, u64>,
}

impl Run<'_> {
    fn in_service(&self) -> impl Iterator<Item = &AutoscaleClone> {
        self.next
            .clones
            .iter()
            .filter(|c| c.phase == ClonePhase::InService)
    }

    fn event(&mut self, kind: Event, vm: &str, detail: impl Into<String>) {
        self.next.push_event(self.now, kind, vm, detail.into());
        self.log.extend(self.next.events.last().cloned());
    }

    /// 실패를 적고 물러난다.
    fn fail(&mut self, vm: &str, why: String) {
        self.next.failures = self.next.failures.saturating_add(1);
        self.next.retry_at = self.now + backoff(self.next.failures);
        self.next.last_error = Some(why.clone());
        self.event(Event::Failed, vm, why);
    }

    /// 다시 해 볼 문제: 까닭만 보인다.
    fn note(&mut self, why: String) {
        self.next.last_error = Some(why);
    }

    /// 하던 단계를 민다. 사용자가 지운 복제는 목록에서 뺀다.
    async fn advance(&mut self) {
        for mut c in std::mem::take(&mut self.next.clones) {
            if self.push(&mut c).await {
                self.next.clones.push(c);
            }
        }
    }

    /// 복제 하나를 민다. 목록에서 빼야 하면 거짓
    async fn push(&mut self, c: &mut AutoscaleClone) -> bool {
        if c.phase == ClonePhase::Preparing {
            return self.prepare(c).await;
        }
        let vm = c.vm.and_then(|id| self.world.vm(id));
        if c.phase == ClonePhase::Deleting {
            return self.delete(c, vm).await;
        }
        let Some(vm) = vm else {
            self.event(Event::Removed, &c.name, "the VM was deleted by a user");
            return false;
        };
        let age = self.now.saturating_sub(c.since);
        match c.phase {
            ClonePhase::Starting => {
                if vm.status.phase == VmPhase::Running {
                    let since = *self.running_since.entry(vm.id).or_insert(self.now);
                    if self.now.saturating_sub(since) >= WARMUP {
                        self.to(c, ClonePhase::InService);
                        self.next.failures = 0;
                        self.next.last_error = None;
                        self.next.cooldown_until = self.now + COOLDOWN;
                        self.event(Event::Attached, &c.name, "added to the load balancer");
                    }
                } else if age >= START_LIMIT {
                    // 놓을 노드가 없던 까닭은 복제 Task에 있다.
                    let task = self.state.cluster.get::<TaskSpec>(c.task).ok().flatten();
                    let why = vm.status.last_error.clone();
                    let why = why
                        .or(task.and_then(|t| t.status.error))
                        .unwrap_or_default();
                    self.fail(
                        &c.name,
                        format!("the clone did not start in {START_LIMIT} seconds {why}")
                            .trim_end()
                            .into(),
                    );
                    self.to(c, ClonePhase::Stopping);
                }
            }
            ClonePhase::Draining if age >= DRAIN => self.to(c, ClonePhase::Stopping),
            ClonePhase::Stopping => match not_ours(self.state, self.cfg, c, vm, self.world) {
                Err(e) => self.note(e.message),
                Ok(Some(why)) => self.hold(c, why),
                Ok(None) if is_stopped(vm) => {
                    self.drop_detached(c, vm);
                    self.to(c, ClonePhase::Deleting);
                }
                Ok(None) => {
                    if let Err(why) = stop_vm(self.state, vm, age, self.now).await {
                        self.note(why);
                    }
                }
            },
            _ => {}
        }
        true
    }

    fn to(&self, c: &mut AutoscaleClone, phase: ClonePhase) {
        c.phase = phase;
        c.since = self.now;
    }

    /// 지울 디스크는 지금 붙어 있는 것뿐이다(사용자가 떼어 간 것은 두고 간다). 뺀 것이 있으면 참
    fn drop_detached(&self, c: &mut AutoscaleClone, vm: &Vm) -> bool {
        let before = c.volumes.len();
        c.volumes.retain(|id| {
            let volume = self.world.volumes.iter().find(|v| v.id == *id);
            volume.is_some_and(|v| vm.spec.disks.iter().any(|d| d.volume == v.name))
        });
        c.volumes.len() != before
    }

    fn hold(&mut self, c: &mut AutoscaleClone, why: String) {
        self.to(c, ClonePhase::Held);
        c.reason = Some(why.clone());
        self.event(Event::Held, &c.name, why);
    }

    /// 복제 Task를 (한 번만) 만들고 끝나기를 기다린다.
    async fn prepare(&mut self, c: &mut AutoscaleClone) -> bool {
        let task = match self.state.cluster.get::<TaskSpec>(c.task) {
            Ok(t) => t,
            Err(e) => {
                self.note(e.to_string());
                return true;
            }
        };
        let Some(task) = task else {
            return match self.start_clone(c).await {
                Ok(()) => true,
                // 쓰기가 시간 안에 끝나지 않았으면 나중에 커밋될 수 있다: 같은 Task id로 다음 고리에서 다시 본다.
                Err(e) if !e.status.is_client_error() => {
                    self.note(format!("cannot clone the source VM yet: {}", e.message));
                    true
                }
                Err(e) if e.code == "already_exists" => true,
                Err(e) => {
                    self.fail(
                        &c.name,
                        format!("cannot clone the source VM: {}", e.message),
                    );
                    false
                }
            };
        };
        match task.status.state {
            TaskState::Failed => {
                let why = task.status.error.unwrap_or_default();
                self.fail(&c.name, format!("cloning the source VM failed: {why}"));
                false
            }
            TaskState::Succeeded => {
                let (vm, source, volumes) = match self.made(c, task.spec.target) {
                    Ok((Some(vm), source, volumes)) => (vm, source, volumes),
                    Ok((None, ..)) => {
                        self.fail(&c.name, "the cloned VM is gone".into());
                        return false;
                    }
                    Err(e) => {
                        self.note(e.to_string());
                        return true;
                    }
                };
                c.vm = Some(vm.id);
                c.volumes = volumes
                    .iter()
                    .filter(|v| vm.spec.disks.iter().any(|d| d.volume == v.name))
                    .filter(|v| made_by(&task, &c.name, v))
                    .map(|v| v.id)
                    .collect();
                let Some(source) = source else {
                    self.hold(c, "the source VM is gone".into());
                    return true;
                };
                let pairs = source.spec.nics.iter().zip(&vm.spec.nics);
                c.macs = pairs
                    .filter_map(|(s, n)| {
                        Some(MacPair {
                            source: s.mac?,
                            clone: n.mac?,
                        })
                    })
                    .collect();
                self.to(c, ClonePhase::Starting);
                true
            }
            _ => true,
        }
    }

    /// 끝난 복제 Task가 만든 VM(이름과 Task 레이블이 맞는 것)과 원본, 볼륨들. `World`를 뜬 뒤에 끝났을 수 있어 다시 읽는다.
    #[allow(clippy::type_complexity)]
    fn made(
        &self,
        c: &AutoscaleClone,
        source: Uuid,
    ) -> Result<(Option<Vm>, Option<Vm>, Vec<Volume>), ClusterError> {
        let cluster = &self.state.cluster;
        let vm = cluster
            .get_by_name::<VmSpec>(&c.name)?
            .filter(|v| v.labels.get(AUTOSCALE_LABEL) == Some(&c.task.to_string()));
        let source = cluster.get::<VmSpec>(source)?;
        Ok((vm, source, cluster.list::<VolumeSpec>()?.1))
    }

    async fn start_clone(&self, c: &AutoscaleClone) -> Result<(), ApiError> {
        let Some(source) = self.world.vm(self.cfg.source) else {
            return Err(ApiError::bad_request("the source VM is gone"));
        };
        // 설정한 뒤에 원본이 바뀌었을 수 있다.
        crate::load_balancers::check_source(source)?;
        crate::snapshots::check_not_busy(self.state, source)?;
        let request = clone_request(c.name.clone(), c.task);
        let (op, node, _) = crate::snapshots::plan_clone(self.state, None, source, request)?;
        crate::tasks::create_task_with_id(&self.state.cluster, c.task, op, source.id, node).await?;
        Ok(())
    }

    /// VM을 지우고, 적어 둔 볼륨을 지운다. 다 지웠으면 거짓(목록에서 뺀다).
    async fn delete(&mut self, c: &mut AutoscaleClone, vm: Option<&Vm>) -> bool {
        let state = State(self.state.clone());
        if let Some(vm) = vm {
            match not_ours(self.state, self.cfg, c, vm, self.world) {
                Err(e) => self.note(e.message),
                Ok(Some(why)) => self.hold(c, why),
                // 그새 켰으면 다시 끈다. 디스크를 떼었으면 먼저 적고 다음 고리에서 지운다.
                Ok(None) if !is_stopped(vm) => self.to(c, ClonePhase::Stopping),
                Ok(None) if self.drop_detached(c, vm) => {}
                Ok(None) => {
                    // 본 그대로일 때만 지운다(그새 켜거나 디스크를 붙였으면 다음 고리에서 다시 본다).
                    let mut headers = HeaderMap::new();
                    headers.insert("if-match", vm.revision.into());
                    let id = Path(vm.id.to_string());
                    let deleted = crate::vms::delete_vm(state, engine(), id, headers);
                    match Box::pin(deleted).await {
                        // 디스크를 지울 시간은 이제부터 센다.
                        Ok(_) => self.to(c, ClonePhase::Deleting),
                        Err(e) => self.note(format!("cannot delete {}: {}", vm.name, e.message)),
                    }
                }
            }
            return true;
        }
        let left = c.volumes.iter();
        let left: Vec<&Volume> = left
            .filter_map(|id| self.world.volumes.iter().find(|v| v.id == *id))
            .collect();
        if left.is_empty() {
            self.next.cooldown_until = self.now + COOLDOWN;
            self.event(Event::Removed, &c.name, "the VM and its disks were deleted");
            return false;
        }
        let tasks = match self.state.cluster.list::<TaskSpec>() {
            Ok((_, tasks)) => tasks,
            Err(e) => {
                self.note(e.to_string());
                return true;
            }
        };
        // 지우기를 해 봤는데 안 됐을 때만 포기한다(오래 쉬었다 이어 할 수 있다).
        let tried = tasks.iter().any(|t| {
            t.spec.op == TaskOp::VolumeDelete
                && t.status.state == TaskState::Failed
                && left.iter().any(|v| v.id == t.spec.target)
        });
        let deleting = match crate::volumes::deleting_volumes(&self.state.cluster) {
            Ok(d) => d,
            Err(e) => {
                self.note(e.message);
                return true;
            }
        };
        let mut refused = false;
        for v in left.iter().filter(|v| !deleting.contains_key(&v.id)) {
            let id = Path(v.id.to_string());
            let deleted = crate::volumes::delete_volume(state.clone(), engine(), id);
            if let Err(e) = Box::pin(deleted).await {
                refused = true;
                self.note(format!("cannot delete disk {}: {}", v.name, e.message));
            }
        }
        if (tried || refused) && self.now.saturating_sub(c.since) >= DELETE_LIMIT {
            let names: Vec<&str> = left.iter().map(|v| v.name.as_str()).collect();
            self.fail(
                &c.name,
                format!("the VM was deleted but not its disks: {}", names.join(", ")),
            );
            return false;
        }
        true
    }

    /// 하던 일이 없을 때: 최대 수를 넘었으면 줄이고, 아니면 판단대로 하나 늘리거나 줄인다. 여기서는 상태만 바꾼다.
    fn decide(&mut self, decision: Decision) {
        let max = usize::from(self.cfg.max_clones);
        let capped =
            max > 0 && matches!(decision, Decision::Out(_)) && self.next.clones.len() >= max;
        if !capped {
            self.next.capped_since = None;
        } else if self.next.capped_since.is_none()
            && crate::cluster::require_feature(
                &self.state.cluster,
                orbivisor_types::node::LB_METRICS,
            )
            .is_ok()
        {
            self.next.capped_since = Some(self.now);
        }
        if self.next.clones.len() > max {
            self.shrink(format!("max_clones is {max}"));
            return;
        }
        if self.now < self.next.cooldown_until.max(self.next.retry_at) {
            return;
        }
        if decision == Decision::Hold
            && self.next.failures > 0
            && self.now >= self.next.retry_at + FORGET
        {
            self.next.failures = 0;
            self.next.last_error = None;
        }
        match decision {
            Decision::Out(_) if self.next.clones.len() < max && self.full() => {
                self.note(format!("a listener already has {MAX_MEMBERS} members"));
            }
            Decision::Out(why) if self.next.clones.len() < max => {
                let source = self.world.vm(self.cfg.source);
                let name = clone_name(source.map_or("vm", |v| &v.name));
                self.event(Event::ScaleOut, &name, why);
                self.next.clones.push(AutoscaleClone {
                    name,
                    task: Uuid::now_v7(),
                    vm: None,
                    macs: Vec::new(),
                    volumes: Vec::new(),
                    phase: ClonePhase::Preparing,
                    since: self.now,
                    reason: None,
                });
            }
            Decision::In(why) => self.shrink(why),
            _ => {}
        }
    }

    /// 원본이 든 리스너나 HTTP 규칙에 복제가 들어갈 자리가 없다.
    fn full(&self) -> bool {
        let spec = self.lb.effective_spec();
        let mut lists = spec.listeners.iter().flat_map(LbListener::member_lists);
        lists.any(|members| {
            members.len() >= MAX_MEMBERS && members.iter().any(|m| m.vm == Some(self.cfg.source))
        })
    }

    /// 가장 최근에 붙인 복제를 뗀다.
    fn shrink(&mut self, why: String) {
        let now = self.now;
        let mut clones = self.next.clones.iter_mut().rev();
        let Some(c) = clones.find(|c| c.phase == ClonePhase::InService) else {
            return;
        };
        c.phase = ClonePhase::Draining;
        c.since = now;
        let name = c.name.clone();
        self.event(Event::ScaleIn, &name, why);
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_types::resource::Resource;

    use super::*;

    /// 복제 Task가 끝난 뒤에 생긴 디스크와 이름이 다른 디스크는 우리 것이 아니다.
    #[test]
    fn only_volumes_of_the_clone_task_are_ours() {
        let volume = |name: &str| -> Volume {
            let spec =
                serde_json::json!({ "pool": "local", "size_bytes": 1024, "format": "qcow2" });
            Resource::new(name, serde_json::from_value(spec).unwrap())
        };
        let mine = volume("web-as-1a2b-root");
        let mut task: Task = Resource::new(
            "t",
            TaskSpec {
                op: TaskOp::VmStart,
                target: Uuid::nil(),
                node: Uuid::nil(),
            },
        );
        task.status.finished_at = Some(orbivisor_types::task::now_ms());
        assert!(made_by(&task, "web-as-1a2b", &mine));
        assert!(!made_by(&task, "web-as-1a2b", &volume("data")));
        // 이름이 길면 볼륨 이름은 잘리고 번호가 붙는다.
        let vm = format!("{}-as-1a2b", "w".repeat(55));
        let taken = |n: &str| !n.ends_with("-2");
        let second = volume(&crate::tasks::volume_name(&vm, "data", taken));
        task.status.finished_at = Some(orbivisor_types::task::now_ms());
        assert!(made_by(&task, &vm, &second), "{}", second.name);
        std::thread::sleep(Duration::from_millis(5));
        assert!(!made_by(&task, "web-as-1a2b", &volume("web-as-1a2b-data")));
    }

    #[test]
    fn clone_names_fit_and_differ() {
        let name = clone_name("web1");
        assert!(name.starts_with("web1-as-") && name.len() == 12, "{name}");
        assert_ne!(clone_name("web1"), clone_name("web1"));
        let long = clone_name(&"가".repeat(21));
        assert!(long.len() <= MAX_NAME, "{long}");
    }
}
