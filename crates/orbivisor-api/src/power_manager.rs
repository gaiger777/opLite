//! 전원 관리자(계획 93 §8.3·§9·§10, 93-6): 리더에서만 DPM을 돈다 — 대기·깨우기 차례를 밀고(`node_power::power_sequence`),
//! 입력을 모아 순수 판단 [`plan`]을 부르고, 그 결과대로 행동한다(깨우기 여럿·끄기 시작 하나·비우는 중 되돌리기). 모드
//! `recommend`면 끄기·깨우기를 게시판(리더 메모리 — `GET /dpm`, 노드 사이 `ReadPlacement` 답의 `dpm`)에 올리고 사람이
//! `POST /dpm/recommendations/{id}/apply`로 적용한다. HA 대비·노드 장애 깨우기는 `auto_wake_for_ha`면 `recommend`에서도 스스로 한다.
//!
//! 진행은 모두 `NodePower.status`(Raft)에 있어 리더가 바뀌면 새 리더가 잇는다. 메모리에는 부하 캐시(5분)·BMC 읽기·추천 id·최근
//! 행동·자리 모자람 신호만 있다(리더가 바뀌면 비고 다음 틱에 다시 셈). `NodePower.status`는 바뀔 때만 쓴다.
//!
//! 부하(§9.1): 노드마다 지난 창의 분마다 `U = max(cpu, mem)` — CPU는 노드 기록(Min1 AVG, 노드 사이 기록 읽기)이고 메모리는 지금
//! 할당 ÷ 노드 메모리다(할당은 분마다 바뀌지 않으므로 지금 값을 창 전체에 쓴다). 내다보기는 어제·지난주 같은 시각부터
//! `lookahead_hours`의 CPU 최댓값. 둘 다 5분마다 다시 읽는다.
//!
//! 2초마다 클러스터 revision이 바뀌었으면, 아니어도 30초마다 한 번 본다(계획 92 `SdnAutoKeeper`와 같은 틀).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use orbivisor_peer::HistoryError;
use orbivisor_types::dpm::{
    Asker, DpmActionKind, DpmInputs, DpmMode, DpmPlan, DpmRecommendation, DpmSettings, Lookahead,
    NodePowerSpec, OffPlan, PowerBy, PowerPhase, Skip, judge_off, plan,
};
use orbivisor_types::fence::Power;
use orbivisor_types::metrics::{HistoryQuery, HistoryReply, HistoryScope};
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::simulate::ReadinessLevel;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::audit::system_entry;
use crate::error::ApiError;
use crate::node_power::{Collected, collect};
use crate::state::AppState;

/// 노드 부하 기록 읽기(시험이 가짜를 넣는다 — [`AppState::dpm_history`]). 막히는 호출이어도 된다(짧아야 한다).
pub type DpmHistory =
    Arc<dyn Fn(&Node, HistoryQuery) -> Result<HistoryReply, HistoryError> + Send + Sync>;

/// 부하·내다보기를 다시 읽는 간격(초)
pub const LOAD_EVERY_SECS: u64 = 300;
/// 대기 노드의 BMC 전원을 다시 읽는 간격(초)
pub const BMC_EVERY_SECS: u64 = 300;
/// `powering_off` 노드의 BMC 전원을 다시 읽는 간격(초)
pub const BMC_OFF_EVERY_SECS: u64 = 30;
/// 대기 노드가 BMC로 켜졌다고 답한 채 등록하지 않으면 경보까지(초)
pub const POWERED_ON_ALERT_SECS: u64 = 900;
/// 자리 모자람 신호를 기억하는 시간(초)
pub const SHORTFALL_SECS: u64 = 300;
/// BMC 읽기 하나의 제한
const BMC_TIMEOUT: Duration = Duration::from_secs(15);
/// 자리 모자람 알림의 제한
const SHORTFALL_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone)]
pub struct PowerManagerConfig {
    /// 바뀜을 몰아 받는 간격(이 간격마다 revision이 바뀌었으면 다시 본다)
    pub tick: Duration,
    /// 바뀜이 없어도 다시 보는 간격
    pub full: Duration,
}

impl Default for PowerManagerConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(2),
            full: Duration::from_secs(30),
        }
    }
}

/// 전원 관리 반복 작업. 모든 노드에서 띄우고 리더인 노드에서만 일한다.
pub struct PowerManager {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl PowerManager {
    pub fn spawn(state: Arc<AppState>, config: PowerManagerConfig) -> Self {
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
    config: PowerManagerConfig,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut interval = tokio::time::interval(config.tick);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut ticker = PowerTicker::new(state.clone());
    // (마지막으로 본 revision, 그때)
    let mut last: Option<(u64, tokio::time::Instant)> = None;
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
        }
        let cluster = &state.cluster;
        if cluster.members().leader != Some(cluster.id()) {
            if last.take().is_some() {
                ticker.forget();
            }
            continue;
        }
        let revision = cluster.revision();
        if last.is_some_and(|(r, at)| r == revision && at.elapsed() < config.full) {
            continue;
        }
        if last.is_none() && cluster.read_barrier().await.is_err() {
            // 새 리더는 앞 커밋을 다 적용한 뒤에 본다.
            continue;
        }
        tokio::select! {
            _ = &mut shutdown => return,
            _ = Box::pin(ticker.tick_once(crate::auth::unix_now())) => {
                last = Some((state.cluster.revision(), tokio::time::Instant::now()));
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// 메모리

/// 리더 메모리(부하 캐시·추천 적용 잠금 — `AppState`에 둔다: 미리 보기·추천 적용이 같은 캐시를 쓴다)
#[derive(Default)]
pub struct DpmMemory {
    loads: Mutex<Option<LoadCache>>,
    /// 추천 적용을 하나씩(다시 확인과 시작 사이에 다른 적용이 끼지 않게)
    pub(crate) apply: tokio::sync::Mutex<()>,
}

impl std::fmt::Debug for DpmMemory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DpmMemory").finish_non_exhaustive()
    }
}

/// 노드마다 읽은 부하
#[derive(Debug, Clone, Default)]
struct LoadCache {
    /// 읽은 때(유닉스 초)
    at: u64,
    /// 읽은 창(분)
    minutes: u16,
    /// 내다본 시간
    hours: u8,
    /// 노드 → 분마다 CPU %(오래된 것부터, 마지막이 `at`의 분)
    cpu: BTreeMap<Uuid, Vec<Option<f32>>>,
    /// 노드 → (어제, 지난주) 같은 시각부터 `hours`의 CPU 최댓값
    ahead: BTreeMap<Uuid, (Option<f32>, Option<f32>)>,
}

// ---------------------------------------------------------------------------------------------------------------------
// 입력 모으기

/// 판단 입력 하나(값 — 시뮬레이션 닫힘은 [`Prepared::inputs`]가 만든다)
pub(crate) struct Prepared {
    pub collected: Collected,
    pub readiness: Option<ReadinessLevel>,
    pub reserve_ok: bool,
    pub lookahead: Lookahead,
    pub shortfall: bool,
    pub joint: bool,
    pub timezone: String,
    pub now: u64,
    /// 켜진 노드들의 마지막 분 `U`(용량 가중)
    pub cluster_u: Option<f32>,
}

impl Prepared {
    /// 판단 입력으로 `f`를 부른다(시뮬레이션은 [`crate::simulate_api`]).
    pub(crate) fn with_inputs<T>(&self, f: impl FnOnce(&DpmInputs) -> T) -> T {
        let c = &self.collected;
        let simulate_off = |id: Uuid| crate::simulate_api::simulate_off(c.inv.clone(), &c.spec, id);
        let simulate_on =
            |ids: &[Uuid]| crate::simulate_api::simulate_on(c.inv.clone(), &c.spec, ids);
        let inputs = DpmInputs {
            settings: &c.settings,
            now: self.now,
            timezone: &self.timezone,
            nodes: &c.nodes,
            all_have_dpm: c.all_have_dpm,
            upgrading: c.upgrading,
            joint: self.joint,
            readiness: self.readiness,
            reserve_ok: self.reserve_ok,
            lookahead: self.lookahead,
            shortfall: self.shortfall,
            minute_secs: c.minute_secs,
            simulate_off: &simulate_off,
            simulate_on: &simulate_on,
        };
        f(&inputs)
    }

    pub(crate) fn plan(&self) -> DpmPlan {
        self.with_inputs(plan)
    }

    pub(crate) fn judge(&self, node: Uuid, asker: Asker) -> Result<OffPlan, Skip> {
        self.with_inputs(|i| judge_off(i, node, asker))
    }

    /// 비우는 중인 노드를 다시 본다(설계 §10 "evacuating 틱마다"): 그 노드를 켜진 끄기 전 모양으로 두고 수동·한도 넘김 판정
    /// (규칙 12·시험 안 됨은 보지 않는다 — 시작 때 보았다). 지금 N+1은 비우는 중이라 낮을 수 있어 보지 않고 시뮬레이션만 본다.
    pub(crate) fn recheck(&self, node: Uuid) -> Result<(), Skip> {
        let mut nodes = self.collected.nodes.clone();
        for n in nodes.iter_mut().filter(|n| n.id == node) {
            n.status.phase = PowerPhase::Active;
            n.busy = false;
            n.observed.maintenance = false;
            n.observed.online = true;
        }
        let c = &self.collected;
        let simulate_off = |id: Uuid| crate::simulate_api::simulate_off(c.inv.clone(), &c.spec, id);
        let simulate_on =
            |ids: &[Uuid]| crate::simulate_api::simulate_on(c.inv.clone(), &c.spec, ids);
        let inputs = DpmInputs {
            settings: &c.settings,
            now: self.now,
            timezone: &self.timezone,
            nodes: &nodes,
            all_have_dpm: c.all_have_dpm,
            upgrading: c.upgrading,
            joint: self.joint,
            readiness: None,
            reserve_ok: true,
            lookahead: self.lookahead,
            shortfall: self.shortfall,
            minute_secs: c.minute_secs,
            simulate_off: &simulate_off,
            simulate_on: &simulate_on,
        };
        match judge_off(
            &inputs,
            node,
            Asker::Manual {
                ignore_limits: true,
            },
        ) {
            Ok(_) => Ok(()),
            // 다른 노드가 바뀌는 중(깨우기)은 되돌릴 까닭이 아니다.
            Err(s) if s.code == orbivisor_types::dpm::DpmRefusal::Busy => Ok(()),
            Err(s) => Err(s),
        }
    }
}

/// 분으로 정한 간격 `secs`(자리 모자람 기억·부하 다시 읽기)를 설정의 "분" 단위([`Collected::minute_secs`])로 고친다.
fn in_minutes(c: &Collected, secs: u64) -> u64 {
    secs * c.minute_secs / 60
}

/// 허용 창의 시간대(설계 §9.4 — 탄소 일정과 같음): `energy.carbon.timezone`, 없으면 UTC.
fn timezone(spec: &orbivisor_types::settings::SettingsSpec) -> String {
    spec.energy
        .as_ref()
        .and_then(|e| e.carbon.as_ref())
        .map(|c| c.timezone.clone())
        .filter(|tz| !tz.is_empty())
        .unwrap_or_else(|| "UTC".into())
}

/// 지금의 판단 입력을 모은다. `settings`가 있으면 그 DPM 설정으로 본다(미리 보기). 부하는 캐시(5분)를 쓴다.
pub(crate) async fn prepare(
    state: &AppState,
    now: u64,
    settings: Option<DpmSettings>,
) -> Result<Prepared, ApiError> {
    let mut collected = collect(state)?;
    if let Some(s) = settings {
        collected.settings = s;
    }
    let loads = loads(state, &collected, now).await;
    let mut cluster_now: Vec<(f32, u64)> = Vec::new();
    let mut ahead: [Vec<(f32, u64)>; 2] = [Vec::new(), Vec::new()];
    let (_, powers) = state.cluster.list::<NodePowerSpec>()?;
    for n in collected.nodes.iter_mut() {
        let Some(node) = collected.inv.nodes.iter().find(|x| x.id == n.id) else {
            continue;
        };
        n.idle_w = crate::node_power::idle_w(node);
        if let Some(p) = powers.iter().find(|p| p.id == n.id) {
            n.observed = crate::node_power::observe(state, node, p)?;
        }
        let mem = mem_pct(node, &collected.inv);
        if let Some(cpu) = loads.cpu.get(&n.id) {
            n.u_minutes = cpu
                .iter()
                .map(|c| c.map(|c| c.max(mem.unwrap_or(0.0))))
                .collect();
            if let Some(Some(u)) = n.u_minutes.last() {
                cluster_now.push((*u, n.capacity_mib));
            }
        }
        if let Some((y, w)) = loads.ahead.get(&n.id) {
            for (i, v) in [y, w].into_iter().enumerate() {
                if let Some(v) = v {
                    ahead[i].push((v.max(mem.unwrap_or(0.0)), n.capacity_mib));
                }
            }
        }
    }
    let cluster = &state.cluster;
    let (readiness, reserve_ok) = match leader_readiness(state, now) {
        Some(r) => (Some(r.level), r.reserve.is_none_or(|c| c.ok)),
        None => {
            let sim = crate::simulate_api::simulate_on(collected.inv.clone(), &collected.spec, &[]);
            (Some(sim.readiness), sim.reserve_ok)
        }
    };
    let shortfall = state
        .placement
        .read()
        .shortfall_at
        .is_some_and(|at| at > now || now - at < in_minutes(&collected, SHORTFALL_SECS));
    let joint = cluster.raft().is_some_and(|raft| {
        raft.metrics()
            .borrow()
            .membership_config
            .membership()
            .get_joint_config()
            .len()
            > 1
    });
    let timezone = timezone(&collected.spec);
    Ok(Prepared {
        collected,
        readiness,
        reserve_ok,
        lookahead: Lookahead {
            yesterday: weighted(&ahead[0]),
            last_week: weighted(&ahead[1]),
        },
        shortfall,
        joint,
        timezone,
        now,
        cluster_u: weighted(&cluster_now),
    })
}

/// HA 관리자의 마지막 판정(같은 프로세스의 게시판, 낡지 않은 것)
fn leader_readiness(state: &AppState, now: u64) -> Option<orbivisor_types::simulate::HaReadiness> {
    let report = state.placement.read().ha?.report(now);
    if report.stale {
        return None;
    }
    report.readiness
}

/// 노드 메모리 사용률(할당 ÷ 노드 메모리, %)
fn mem_pct(node: &Node, inv: &crate::scheduler::Inventory) -> Option<f32> {
    let total = node.status.memory_mib;
    (total > 0).then(|| {
        let used =
            crate::placement::allocated_mib(node, inv, &crate::placement::Assign::default(), &[]);
        (used as f64 * 100.0 / total as f64) as f32
    })
}

/// 용량 가중 평균
fn weighted(values: &[(f32, u64)]) -> Option<f32> {
    let weight: f64 = values.iter().map(|(_, w)| (*w).max(1) as f64).sum();
    (weight > 0.0).then(|| {
        (values
            .iter()
            .map(|(u, w)| f64::from(*u) * (*w).max(1) as f64)
            .sum::<f64>()
            / weight) as f32
    })
}

/// 부하 캐시: 낡았거나(5분) 창이 바뀌었으면 켜진 노드마다 다시 읽는다.
async fn loads(state: &AppState, c: &Collected, now: u64) -> LoadCache {
    let minutes = c.settings.off_window_mins.max(c.settings.on_window_mins);
    let hours = c.settings.lookahead_hours;
    if let Some(cache) = state.dpm.loads.lock().unwrap().clone()
        && cache.minutes == minutes
        && cache.hours == hours
        && now >= cache.at
        && now - cache.at < in_minutes(c, LOAD_EVERY_SECS)
    {
        return cache;
    }
    let mut cache = LoadCache {
        at: now,
        minutes,
        hours,
        ..LoadCache::default()
    };
    let nodes: Vec<Node> = c
        .inv
        .nodes
        .iter()
        .filter(|n| n.status.online && !n.spec.witness)
        .cloned()
        .collect();
    let day = 86_400u64;
    for node in &nodes {
        let recent = window(now.saturating_sub(u64::from(minutes) * 60), now);
        if let Ok(reply) = read(state, node, recent).await {
            cache.cpu.insert(
                node.id,
                per_minute(&reply, now.saturating_sub(u64::from(minutes) * 60), minutes),
            );
        }
        let max_of = async |back: u64| {
            let from = now.saturating_sub(back);
            let q = window(from, from + u64::from(hours) * 3600);
            read(state, node, q).await.ok().and_then(|r| column_max(&r))
        };
        let yesterday = max_of(day).await;
        let last_week = max_of(7 * day).await;
        cache.ahead.insert(node.id, (yesterday, last_week));
    }
    *state.dpm.loads.lock().unwrap() = Some(cache.clone());
    cache
}

/// 범위 `[from, until)`(유닉스 초)의 노드 기록 조회(점은 분마다)
fn window(from: u64, until: u64) -> HistoryQuery {
    let points = (until.saturating_sub(from) / 60).clamp(1, 1000) as u16;
    HistoryQuery {
        scope: HistoryScope::Node,
        from: (from * 1000) as i64,
        until: (until.max(from + 1) * 1000) as i64,
        points,
    }
}

async fn read(
    state: &AppState,
    node: &Node,
    q: HistoryQuery,
) -> Result<HistoryReply, HistoryError> {
    match &state.dpm_history {
        Some(f) => f(node, q),
        None => crate::metrics_history::read_history(state, node, q).await,
    }
}

/// 기록의 CPU 열을 `from`부터 분마다(`minutes`개)로 고친다: 그 분에 걸친 점(AVG)의 최댓값, 없으면 모름.
fn per_minute(reply: &HistoryReply, from: u64, minutes: u16) -> Vec<Option<f32>> {
    let mut out = vec![None::<f32>; usize::from(minutes)];
    let Some(col) = reply.columns.get("cpu") else {
        return out;
    };
    let from_ms = (from * 1000) as i64;
    let step = reply.step_ms.max(1);
    for (i, v) in col.avg.iter().enumerate() {
        let Some(v) = v else { continue };
        let a = reply.start + i as i64 * step - from_ms;
        let b = a + step;
        if b <= 0 {
            continue;
        }
        let first = (a.max(0) / 60_000) as usize;
        let last = ((b - 1).max(0) / 60_000) as usize;
        for slot in out.iter_mut().take(last + 1).skip(first) {
            *slot = Some(slot.map_or(*v, |s| s.max(*v)));
        }
    }
    out
}

/// CPU 열의 최댓값(MAX 열이 있으면 그것, 없으면 AVG)
fn column_max(reply: &HistoryReply) -> Option<f32> {
    let col = reply.columns.get("cpu")?;
    let values = if col.max.is_empty() {
        &col.avg
    } else {
        &col.max
    };
    values.iter().flatten().copied().reduce(f32::max)
}

// ---------------------------------------------------------------------------------------------------------------------
// 자리 모자람 신호

/// 배치가 자리 없음으로 거절했다(설계 §9.3 — `no_node`·`no_capacity`·`ha_capacity`): 리더면 게시판에 적고, 아니면 리더에 노드 사이
/// RPC `RecordPlacementShortfall`로 알린다(뒤에서, 기다리지 않음). DPM이 꺼져 있으면 아무것도 하지 않는다.
pub(crate) fn record_shortfall(state: &AppState, reason: &str) {
    let mode = crate::settings::current(&state.cluster)
        .ok()
        .and_then(|s| s.spec.energy.and_then(|e| e.dpm))
        .map(|d| d.mode)
        .unwrap_or_default();
    if mode == DpmMode::Off {
        return;
    }
    let members = state.cluster.members();
    let Some(leader) = members.leader else {
        return;
    };
    if leader == state.cluster.id() {
        state
            .placement
            .update(|b| b.shortfall_at = Some(crate::auth::unix_now()));
        return;
    }
    let (Some(peers), Some(addr)) = (
        state.peers.clone(),
        members.addr(leader).map(str::to_string),
    ) else {
        return;
    };
    let reason = reason.to_string();
    tokio::spawn(async move {
        if let Err(e) = peers
            .record_shortfall(leader, &addr, reason, SHORTFALL_TIMEOUT)
            .await
        {
            tracing::debug!(error = %e.message(), "cannot report a placement shortfall to the leader");
        }
    });
}

// ---------------------------------------------------------------------------------------------------------------------
// 틱

/// 한 틱의 일(시험이 시계를 주고 직접 부른다)
pub struct PowerTicker {
    state: Arc<AppState>,
    /// 노드 → (읽은 때, BMC 전원)
    bmc: BTreeMap<Uuid, (u64, Power)>,
    /// (일, 노드) → (추천 id, 처음 추천한 때)
    recs: BTreeMap<(u8, Uuid), (Uuid, u64)>,
}

impl PowerTicker {
    pub fn new(state: Arc<AppState>) -> Self {
        Self {
            state,
            bmc: BTreeMap::new(),
            recs: BTreeMap::new(),
        }
    }

    /// 리더 자리를 잃었다: 메모리를 비운다(새 리더가 다시 셈).
    fn forget(&mut self) {
        self.bmc.clear();
        self.recs.clear();
        self.state.placement.update(|b| {
            b.dpm = None;
            b.shortfall_at = None;
            b.powered_on.clear();
        });
        *self.state.dpm.loads.lock().unwrap() = None;
    }

    /// 리더면 한 번 본다: 차례를 밀고, 판단하고, 행동하고, 게시판을 쓴다. 리더가 아니면 아무것도 하지 않는다. 무엇이든
    /// 바꿨으면(단계·Task·추천) 참
    pub async fn tick_once(&mut self, now: u64) -> bool {
        let cluster = &self.state.cluster;
        if cluster.members().leader != Some(cluster.id()) {
            if self.state.placement.read().dpm.is_some() || !self.bmc.is_empty() {
                self.forget();
            }
            return false;
        }
        // 복구 보류(계획 143-3) 중에는 노드를 끄거나 비우지 않는다.
        if crate::restore_hold::active(cluster) {
            return false;
        }
        let mut did = self.sequence(now).await;
        let prepared = match prepare(&self.state, now, None).await {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(error = %e.message, "power management cannot read the cluster");
                return did;
            }
        };
        let evacuating: Vec<(Uuid, Option<PowerBy>)> = prepared
            .collected
            .nodes
            .iter()
            .filter(|n| n.status.phase == PowerPhase::Evacuating)
            .map(|n| (n.id, n.status.by))
            .collect();
        let (decided, checks, prepared) = tokio::task::spawn_blocking(move || {
            let decided = prepared.plan();
            let checks: Vec<(Uuid, Result<(), Skip>)> = evacuating
                .iter()
                .map(|(id, _)| (*id, prepared.recheck(*id)))
                .collect();
            (decided, checks, prepared)
        })
        .await
        .expect("power plan");
        let mode = prepared.collected.settings.mode;
        let name = |id: Uuid| {
            prepared
                .collected
                .nodes
                .iter()
                .find(|n| n.id == id)
                .map_or_else(|| id.to_string(), |n| n.name.clone())
        };
        // 비우는 중 되돌리기: 안전 규칙이 깨짐, 또는 (DPM이 시작한 것은) 모드 off·깨울 일
        let mut reverted = false;
        for (id, check) in checks {
            let by = prepared
                .collected
                .nodes
                .iter()
                .find(|n| n.id == id)
                .and_then(|n| n.status.by);
            let why = match check {
                Err(s) => Some(format!("{}: {}", s.code.as_str(), s.detail)),
                Ok(()) if by == Some(PowerBy::Dpm) && mode == DpmMode::Off => {
                    Some("DPM was turned off".into())
                }
                Ok(()) if by == Some(PowerBy::Dpm) && !decided.wake.is_empty() => {
                    Some("a node has to be woken".into())
                }
                Ok(()) => None,
            };
            if let Some(why) = why {
                reverted |= self.revert(id, &name(id), &why, now).await;
            }
        }
        did |= reverted;
        // 깨우기(스스로 하는 것)
        for w in decided.wake.iter().filter(|w| w.auto) {
            let Ok(Some(node)) = self.state.cluster.get::<NodeSpec>(w.node) else {
                continue;
            };
            match crate::node_power::begin_wake(&self.state, &node, PowerBy::Dpm, now).await {
                Ok(_) => {
                    did = true;
                    let why = serde_json::to_value(w.reason)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_string))
                        .unwrap_or_default();
                    self.act(now, node.id, &node.name, DpmActionKind::Wake, why);
                }
                Err(e) => {
                    tracing::info!(node = %node.name, error = %e.message, "DPM cannot wake a node")
                }
            }
        }
        // 끄기(auto)
        let mut started = false;
        if mode == DpmMode::Auto
            && !reverted
            && let Some(off) = &decided.off
            && let Ok(Some(node)) = self.state.cluster.get::<NodeSpec>(off.node)
        {
            match crate::node_power::begin_standby(&self.state, &node, PowerBy::Dpm, None, now)
                .await
            {
                Ok(_) => {
                    did = true;
                    started = true;
                    self.act(
                        now,
                        node.id,
                        &node.name,
                        DpmActionKind::Standby,
                        off.reasons.join("; "),
                    );
                }
                Err(e) => {
                    tracing::info!(node = %node.name, error = %e.message, "DPM cannot start a standby")
                }
            }
        }
        // 추천(recommend) — 같은 노드·같은 일이면 id 그대로
        let mut recommendations = Vec::new();
        if mode == DpmMode::Recommend {
            if let Some(off) = &decided.off {
                recommendations.push(self.recommend(
                    now,
                    off.node,
                    name(off.node),
                    DpmActionKind::Standby,
                    Some(off.clone()),
                    None,
                ));
            }
            for w in decided.wake.iter().filter(|w| !w.auto) {
                recommendations.push(self.recommend(
                    now,
                    w.node,
                    name(w.node),
                    DpmActionKind::Wake,
                    None,
                    Some(w.reason),
                ));
            }
        }
        let keep: Vec<(u8, Uuid)> = recommendations
            .iter()
            .map(|r: &DpmRecommendation| (r.action as u8, r.node))
            .collect();
        self.recs.retain(|k, _| keep.contains(k));
        let cluster_u = prepared.cluster_u.filter(|u| u.is_finite());
        self.state.placement.update(|b| {
            let d = b.dpm.get_or_insert_default();
            did |= d.recommendations != recommendations;
            d.computed_at = Some(now);
            d.hold = if started { None } else { decided.hold };
            d.cluster_u = cluster_u;
            d.skipped = decided.skipped;
            d.recommendations = recommendations;
        });
        did
    }

    fn recommend(
        &mut self,
        now: u64,
        node: Uuid,
        name: String,
        action: DpmActionKind,
        off: Option<OffPlan>,
        reason: Option<orbivisor_types::dpm::WakeReason>,
    ) -> DpmRecommendation {
        let (id, since) = *self
            .recs
            .entry((action as u8, node))
            .or_insert_with(|| (Uuid::new_v4(), now));
        DpmRecommendation {
            id,
            node,
            name,
            action,
            off,
            reason,
            since,
        }
    }

    fn act(&self, now: u64, node: Uuid, name: &str, action: DpmActionKind, detail: String) {
        self.state.placement.update(|b| {
            b.dpm
                .get_or_insert_default()
                .push_action(orbivisor_types::dpm::DpmAction {
                    at: now,
                    node,
                    name: name.into(),
                    action,
                    detail,
                })
        });
    }

    /// 차례를 민다: 끝 단계가 아닌 노드마다 [`crate::node_power::power_sequence_with`](끄는 중에는 BMC 전원도 읽어 넘긴다).
    /// 대기 노드는 5분마다 BMC 전원을 읽어 켜졌는데 등록하지 않는 노드를 게시판에 적는다(경보 `node_wake_failed`).
    async fn sequence(&mut self, now: u64) -> bool {
        let Ok((_, powers)) = self.state.cluster.list::<NodePowerSpec>() else {
            return false;
        };
        let Ok((_, nodes)) = self.state.cluster.list::<NodeSpec>() else {
            return false;
        };
        let mut did = false;
        let mut powered_on: Vec<Uuid> = Vec::new();
        for p in &powers {
            let Some(node) = nodes.iter().find(|n| n.id == p.id) else {
                continue;
            };
            let phase = p.status.phase;
            let bmc = match phase {
                PowerPhase::PoweringOff if !node.status.online => {
                    self.read_bmc(node, now, BMC_OFF_EVERY_SECS).await
                }
                PowerPhase::Standby if !node.status.online => {
                    self.read_bmc(node, now, BMC_EVERY_SECS).await
                }
                _ => None,
            };
            if phase == PowerPhase::Standby && !node.status.online && bmc == Some(Power::On) {
                powered_on.push(node.id);
            }
            let moving = phase != PowerPhase::Active || p.status.test_wake_after_secs.is_some();
            if !moving {
                continue;
            }
            let bmc = (phase == PowerPhase::PoweringOff).then_some(bmc).flatten();
            match crate::node_power::power_sequence_with(&self.state, node.id, now, bmc).await {
                Ok(Some(_)) => did = true,
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!(node = %node.name, error = %e.message, "cannot advance the node power sequence")
                }
            }
        }
        self.bmc.retain(|id, _| {
            powers
                .iter()
                .any(|p| p.id == *id && !matches!(p.status.phase, PowerPhase::Active))
        });
        self.state.placement.update(|b| {
            b.powered_on.retain(|id, _| powered_on.contains(id));
            for id in &powered_on {
                b.powered_on.entry(*id).or_insert(now);
            }
        });
        did
    }

    /// BMC 전원을 읽는다(`every`초 안에 읽은 값이 있으면 그것). BMC가 없으면 None.
    async fn read_bmc(&mut self, node: &Node, now: u64, every: u64) -> Option<Power> {
        if let Some((at, p)) = self.bmc.get(&node.id)
            && now >= *at
            && now - at < every
        {
            return Some(*p);
        }
        let method = crate::node_power::bmc_method(&self.state, node.id).ok()??;
        let power = match tokio::time::timeout(BMC_TIMEOUT, self.state.fence.status(node, &method))
            .await
        {
            Ok(Ok(p)) => p,
            Ok(Err(e)) => {
                tracing::debug!(node = %node.name, error = %e, "cannot read the BMC power state");
                Power::Unknown
            }
            Err(_) => Power::Unknown,
        };
        self.bmc.insert(node.id, (now, power));
        Some(power)
    }

    /// 비우는 중인 노드를 `active`로 되돌린다(전원 관리가 켠 유지보수를 풀면 비우기 Task가 스스로 멈춘다).
    async fn revert(&mut self, id: Uuid, name: &str, why: &str, now: u64) -> bool {
        let state = &self.state;
        let by_power = std::sync::atomic::AtomicBool::new(false);
        let reverted = crate::node_power::update_status(state, id, |s| {
            if s.phase != PowerPhase::Evacuating {
                return false;
            }
            by_power.store(s.maintenance_by_power, std::sync::atomic::Ordering::Relaxed);
            s.phase = PowerPhase::Active;
            s.since = now;
            s.task = None;
            s.test_wake_after_secs = None;
            s.maintenance_by_power = false;
            s.last_error = Some(format!("standby cancelled: {why}"));
            true
        })
        .await;
        match reverted {
            Ok(Some(_)) => {}
            Ok(None) => return false,
            Err(e) => {
                tracing::warn!(node = name, error = %e.message, "cannot cancel a standby");
                return false;
            }
        }
        if by_power.load(std::sync::atomic::Ordering::Relaxed)
            && let Err(e) = crate::drain::set_maintenance_to(state, id, false).await
        {
            tracing::warn!(node = name, error = %e.message, "cannot end the maintenance of a cancelled standby");
        }
        state.audit.record(system_entry(
            "power.standby",
            orbivisor_types::audit::AuditTarget {
                kind: "nodes".into(),
                key: name.into(),
            },
            format!("dpm: standby cancelled ({why})"),
        ));
        self.act(now, id, name, DpmActionKind::Revert, why.into());
        true
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use orbivisor_types::metrics::{Cf, Tier};

    use super::*;

    fn reply(start: i64, step_ms: i64, avg: Vec<Option<f32>>) -> HistoryReply {
        HistoryReply {
            tier: Tier::Min1,
            step_ms,
            start,
            columns: BTreeMap::from([(
                "cpu".to_string(),
                Cf {
                    avg,
                    max: Vec::new(),
                    min: Vec::new(),
                },
            )]),
            stats: BTreeMap::new(),
            pct: BTreeMap::new(),
            covered_from: None,
            top: Vec::new(),
            host_mem_mib: None,
            lb_members: vec![],
            lb_proxies: vec![],
        }
    }

    /// 분 칸은 그대로, 5초 칸은 분마다 최댓값, 묶인 칸(2분)은 걸친 분 모두, 모르는 칸은 None
    #[test]
    fn history_is_resampled_per_minute() {
        let from = 1_000_000u64;
        let ms = (from * 1000) as i64;
        let r = reply(ms, 60_000, vec![Some(1.0), None, Some(3.0)]);
        assert_eq!(per_minute(&r, from, 3), [Some(1.0), None, Some(3.0)]);
        let mut fine = vec![Some(1.0); 12];
        fine[5] = Some(9.0);
        fine.extend(vec![Some(2.0); 12]);
        let r = reply(ms, 5_000, fine);
        assert_eq!(per_minute(&r, from, 2), [Some(9.0), Some(2.0)]);
        let r = reply(ms, 120_000, vec![Some(4.0), Some(5.0)]);
        assert_eq!(
            per_minute(&r, from, 4),
            [Some(4.0), Some(4.0), Some(5.0), Some(5.0)]
        );
        // 창 앞의 점은 첫 분에 걸치지 않는다.
        let r = reply(ms - 60_000, 60_000, vec![Some(7.0), Some(1.0)]);
        assert_eq!(per_minute(&r, from, 2), [Some(1.0), None]);
        assert_eq!(
            column_max(&reply(ms, 60_000, vec![Some(4.0), None, Some(6.0)])),
            Some(6.0)
        );
        assert_eq!(column_max(&reply(ms, 60_000, vec![None])), None);
    }

    #[test]
    fn weighted_use_follows_capacity() {
        assert_eq!(weighted(&[]), None);
        assert_eq!(weighted(&[(10.0, 1000), (40.0, 3000)]), Some(32.5));
    }
}
