//! PDU 폴러(계획 123 §6): 모든 노드에서 띄우고 리더에서만 일한다. 2초 틱마다 때가 된 PDU를 한 회차(모든 콘센트를 한 질의로)
//! 읽고, 매핑한 노드마다 콘센트 W를 더해 카운터로 맞춘 W를 그 노드에 보낸다(노드 사이 RPC `PduPower`, 리더 자신이면 직접).
//! status는 바뀔 때만 쓴다. 실패하면 30초 → 60 → … 5분까지 물러난다. 리더가 바뀌면 메모리는 비고 새 리더가 다시 센다.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::types::NodeId;
use orbivisor_types::node::{Node, NodeSpec, PDU_POWER};
use orbivisor_types::node_hardware::NodeHardwareSpec;
use orbivisor_types::pdu::{
    EnergyTrack, OutletRef, Pdu, PduPowerReading, PduSpec, PduStatus, counter_delta,
};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use uuid::Uuid;

use super::{PduClient, PduReading};
use crate::state::AppState;

/// 물러남의 처음과 끝
const BACKOFF_MIN: Duration = Duration::from_secs(30);
const BACKOFF_MAX: Duration = Duration::from_secs(300);
/// 노드에 보내는 RPC의 시간 제한
const DELIVER_TIMEOUT: Duration = Duration::from_secs(2);
/// 콘센트 값이 이만큼(× 간격) 넘게 오래되면 노드 합에 쓰지 않는다
const FRESH_FACTOR: f64 = 2.5;

/// 폴러 반복 작업
pub struct PduPoller {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl PduPoller {
    pub fn spawn(state: Arc<AppState>, tick: Duration) -> Self {
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run(state, tick, rx)),
        }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

async fn run(state: Arc<AppState>, tick: Duration, mut shutdown: oneshot::Receiver<()>) {
    let mut interval = tokio::time::interval(tick);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut memory = PollMemory::default();
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
        }
        let cluster = &state.cluster;
        if cluster.members().leader != Some(cluster.id()) {
            if !memory.is_empty() {
                memory = PollMemory::default();
                *state.pdu.board.lock().unwrap_or_else(|e| e.into_inner()) =
                    super::Board::default();
            }
            continue;
        }
        if crate::cluster::require_feature(cluster, PDU_POWER).is_err() {
            continue;
        }
        tokio::select! {
            _ = &mut shutdown => return,
            _ = Box::pin(poll_once(&state, &mut memory, false)) => {}
        }
    }
}

/// 콘센트 하나의 마지막 값
#[derive(Debug, Clone)]
struct OutletSeen {
    watts: Option<f64>,
    raw_wh: Option<f64>,
    /// 맞춤 뒤로 늘어난 Wh(감김·초기화 처리)
    total_wh: f64,
    /// 카운터가 초기화되어 노드의 다음 차이를 쓰지 않는다
    rebased: bool,
    has_energy: bool,
    at: Instant,
}

#[derive(Debug, Default)]
struct NodeTrack {
    track: EnergyTrack,
    last_sum_wh: Option<f64>,
}

/// 리더 메모리
#[derive(Default)]
pub struct PollMemory {
    clients: HashMap<Uuid, (u64, PduClient)>,
    next: HashMap<Uuid, Instant>,
    backoff: HashMap<Uuid, Duration>,
    outlets: HashMap<(Uuid, String), OutletSeen>,
    nodes: HashMap<Uuid, NodeTrack>,
}

impl PollMemory {
    fn is_empty(&self) -> bool {
        self.clients.is_empty() && self.outlets.is_empty() && self.next.is_empty()
    }
}

fn now_s() -> u64 {
    crate::auth::unix_now()
}

/// 흔들기 0~2초(PDU id로 정함 — 여러 PDU가 같은 때에 몰리지 않게)
fn jitter(id: Uuid) -> Duration {
    Duration::from_millis(u64::from(id.as_bytes()[15]) * 2000 / 255)
}

/// 틱 하나: 때가 된 PDU를 읽고(`force`면 모두) 노드에 보낸다. 시험이 바로 부른다.
pub async fn poll_once(state: &AppState, memory: &mut PollMemory, force: bool) {
    let (Ok((_, pdus)), Ok((_, hardware)), Ok((_, nodes))) = (
        state.cluster.list::<PduSpec>(),
        state.cluster.list::<NodeHardwareSpec>(),
        state.cluster.list::<NodeSpec>(),
    ) else {
        return;
    };
    // 노드 → 콘센트
    let mapping: BTreeMap<Uuid, Vec<OutletRef>> = hardware
        .iter()
        .filter_map(|h| {
            let outlets = h.spec.power.as_ref()?.outlets.clone();
            (!outlets.is_empty()).then_some((h.id, outlets))
        })
        .collect();
    let now = Instant::now();
    // 지운 PDU의 메모리를 버린다.
    memory
        .clients
        .retain(|id, _| pdus.iter().any(|p| p.id == *id));
    memory
        .outlets
        .retain(|(id, _), _| pdus.iter().any(|p| p.id == *id));
    let due: Vec<&Pdu> = pdus
        .iter()
        .filter(|p| force || memory.next.get(&p.id).is_none_or(|t| *t <= now))
        .collect();
    if due.is_empty() {
        return;
    }
    // 때가 된 PDU를 함께 읽는다(PDU마다 자물쇠 — 시험·제어와 겹치지 않게).
    let mut jobs = Vec::new();
    for pdu in &due {
        let wanted: Vec<String> = mapping
            .values()
            .flatten()
            .filter(|o| o.pdu == pdu.name)
            .map(|o| o.outlet.clone())
            .collect();
        let client = match memory.clients.remove(&pdu.id) {
            Some((rev, c)) if rev == pdu.revision => Ok(c),
            _ => state.pdu.client(&pdu.spec, false),
        };
        let lock = state.pdu.lock(pdu.id);
        jobs.push(async move {
            let _guard = lock.lock().await;
            match client {
                Ok(mut c) => {
                    let r = c.read(&wanted).await;
                    (Some(c), r)
                }
                Err(e) => (None, Err(e)),
            }
        });
    }
    let results = futures_util::future::join_all(jobs).await;
    let mut polled = Vec::new();
    for (pdu, (client, result)) in due.iter().zip(results) {
        if let Some(c) = client {
            memory.clients.insert(pdu.id, (pdu.revision, c));
        }
        let status = match &result {
            Ok(r) => PduStatus {
                reachable: Some(true),
                vendor: Some(r.vendor),
                model: r.model.clone(),
                outlets: u32::try_from(r.outlets.len()).unwrap_or(u32::MAX),
                error: None,
            },
            Err(e) => PduStatus {
                reachable: Some(false),
                error: Some(orbivisor_types::hardware::clip(e.clone(), 200)),
                ..pdu.status.clone()
            },
        };
        if status != pdu.status {
            match state
                .cluster
                .update_status_checked::<PduSpec>(pdu.id, pdu.revision, &status)
                .await
            {
                Ok(_) => {
                    if let Err(e) = &result {
                        tracing::warn!(pdu = %pdu.name, error = %e, "cannot read the PDU");
                    }
                }
                Err(e) => tracing::debug!(pdu = %pdu.name, error = %e, "PDU status not written"),
            }
        }
        {
            let mut board = state.pdu.board.lock().unwrap_or_else(|e| e.into_inner());
            board.up.insert(pdu.id, (pdu.name.clone(), result.is_ok()));
            if let Ok(r) = &result {
                board
                    .readings
                    .insert(pdu.id, (pdu.name.clone(), r.clone(), now_s()));
            }
            board
                .readings
                .retain(|id, _| pdus.iter().any(|p| p.id == *id));
            board.up.retain(|id, _| pdus.iter().any(|p| p.id == *id));
        }
        match result {
            Ok(reading) => {
                memory.backoff.remove(&pdu.id);
                memory.next.insert(
                    pdu.id,
                    now + Duration::from_secs(u64::from(pdu.spec.poll_secs)) + jitter(pdu.id),
                );
                remember(memory, pdu, &reading, now);
                polled.push(pdu.name.clone());
            }
            Err(_) => {
                let b = memory
                    .backoff
                    .get(&pdu.id)
                    .map_or(BACKOFF_MIN, |b| (*b * 2).min(BACKOFF_MAX));
                memory.backoff.insert(pdu.id, b);
                memory.next.insert(pdu.id, now + b);
            }
        }
    }
    // 이번에 읽은 PDU에 매핑한 노드마다 합을 보낸다.
    for (node_id, outlets) in &mapping {
        if !outlets.iter().any(|o| polled.contains(&o.pdu)) {
            continue;
        }
        let Some(node) = nodes.iter().find(|n| n.id == *node_id) else {
            continue;
        };
        if let Some((reading, delta_wh)) = node_sum(memory, &pdus, node, outlets, now) {
            // 카운터로 센 kWh(Prometheus — 이 리더가 센 것부터)
            {
                let mut board = state.pdu.board.lock().unwrap_or_else(|e| e.into_inner());
                *board.energy_kwh.entry(node.name.clone()).or_insert(0.0) +=
                    delta_wh.unwrap_or(0.0).max(0.0) / 1000.0;
            }
            deliver(state, node, reading).await;
        }
    }
    memory.nodes.retain(|id, _| mapping.contains_key(id));
}

/// 콘센트 값을 기억하고 카운터 차이를 쌓는다(감김·초기화).
fn remember(memory: &mut PollMemory, pdu: &Pdu, reading: &PduReading, now: Instant) {
    for o in &reading.outlets {
        let key = (pdu.id, o.id.clone());
        let prev = memory.outlets.get(&key).cloned();
        let mut seen = OutletSeen {
            watts: o.watts,
            raw_wh: o.energy_wh,
            total_wh: prev.as_ref().map_or(0.0, |p| p.total_wh),
            rebased: prev.as_ref().is_none_or(|p| p.rebased),
            has_energy: o.energy_wh.is_some(),
            at: now,
        };
        match (prev.as_ref().and_then(|p| p.raw_wh), o.energy_wh) {
            (Some(p), Some(n)) => {
                let secs = prev.as_ref().map_or(1.0, |p| {
                    now.saturating_duration_since(p.at).as_secs_f64().max(1.0)
                });
                // 콘센트 하나가 20 kW로 그동안 쓸 수 있는 것보다 크면 초기화로 본다.
                let max = (20_000.0 * secs / 3600.0).max(2.0 * reading.energy_resolution_wh);
                match counter_delta(p, n, reading.energy_wrap_wh, max) {
                    Some(d) => seen.total_wh += d,
                    None => seen.rebased = true,
                }
            }
            _ => seen.rebased = true,
        }
        memory.outlets.insert(key, seen);
    }
}

/// 노드 하나의 합(모든 콘센트가 새 값이어야 한다 — 반쪽 합은 틀린 값)
fn node_sum(
    memory: &mut PollMemory,
    pdus: &[Pdu],
    node: &Node,
    outlets: &[OutletRef],
    now: Instant,
) -> Option<(PduPowerReading, Option<f64>)> {
    let mut watts = 0.0;
    let mut energy = Some(0.0);
    let mut rebased = false;
    let mut oldest = Duration::ZERO;
    let mut resolution: f64 = 1.0;
    for o in outlets {
        let pdu = pdus.iter().find(|p| p.name == o.pdu)?;
        let seen = memory.outlets.get(&(pdu.id, o.outlet.clone()))?;
        let age = now.saturating_duration_since(seen.at);
        if age.as_secs_f64() > FRESH_FACTOR * f64::from(pdu.spec.poll_secs) {
            return None;
        }
        oldest = oldest.max(age);
        watts += seen.watts?;
        rebased |= seen.rebased;
        energy = energy.and_then(|e| seen.has_energy.then_some(e + seen.total_wh));
        if matches!(
            pdu.status.vendor,
            Some(orbivisor_types::pdu::PduVendor::Apc)
        ) {
            resolution = resolution.max(100.0);
        }
    }
    for o in outlets {
        if let Some(pdu) = pdus.iter().find(|p| p.name == o.pdu)
            && let Some(seen) = memory.outlets.get_mut(&(pdu.id, o.outlet.clone()))
        {
            seen.rebased = false;
        }
    }
    let track = memory.nodes.entry(node.id).or_default();
    let delta = match (energy, track.last_sum_wh) {
        (Some(now_wh), Some(last)) if !rebased => Some(now_wh - last),
        _ => None,
    };
    track.last_sum_wh = energy;
    let now_ms = crate::auth::unix_now().saturating_mul(1000);
    let sent = track.track.next(watts, delta, resolution, now_ms);
    Some((
        PduPowerReading {
            watts: sent,
            age_ms: u64::try_from(oldest.as_millis()).unwrap_or(u64::MAX),
            outlets: u32::try_from(outlets.len()).unwrap_or(u32::MAX),
        },
        delta,
    ))
}

/// 노드에 보낸다(리더 자신이면 직접). 실패는 디버그 로그만 — 노드는 90초 뒤 다음 원천으로 내려간다.
async fn deliver(state: &AppState, node: &Node, reading: PduPowerReading) {
    if node.id == state.node {
        if let Some(h) = &state.hardware
            && let Err(e) = h.pdu_power(reading).await
        {
            tracing::debug!(node = %node.name, error = %e, "PDU power not taken");
        }
        return;
    }
    if !node.status.online || node.spec.witness {
        return;
    }
    let Some(peers) = &state.peers else { return };
    let Some(addr) = state
        .cluster
        .members()
        .addr(NodeId(node.id))
        .map(str::to_string)
    else {
        return;
    };
    match tokio::time::timeout(
        DELIVER_TIMEOUT,
        peers.pdu_power(NodeId(node.id), &addr, reading, DELIVER_TIMEOUT),
    )
    .await
    {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => {
            tracing::debug!(node = %node.name, error = %e.message(), "PDU power not delivered")
        }
        Err(_) => tracing::debug!(node = %node.name, "PDU power delivery timed out"),
    }
}
