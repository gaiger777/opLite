//! 노드 계량기(계획 87-3, 설계 §5.2~§5.5): 표본기의 5초 읽기(새 읽기 없음 — `measure_vm`이 tap별 패킷·`ifindex`와 디스크
//! 장치별 값을 더 읽는다)를 받아 VM마다 UTC 정시 칸에 **차이의 합**을 쌓는다.
//!
//! - **같은 카운터인가**: CPU = QEMU 인스턴스(pid, 프로세스 시작 틱), 디스크 = (인스턴스, 장치 이름), tap = (이름, `ifindex`).
//!   열쇠가 바뀌거나 값이 줄면 지금 값 전부를 차이로 넣고(카운터는 0부터 센다) 칸에 `counter_reset`을 단다. 새 인스턴스는
//!   마지막으로 본 뒤에 켜졌을 때만 전부를 넣고, 아니면(계량을 막 켬·체크포인트 없이 다시 켬) 기준만 잡는다.
//! - **방향**: 게스트 기준 — 게스트가 받은 것 = 호스트가 tap으로 보낸 것.
//! - **시간 칸**: 측정 구간 `[앞 읽기, 이번 읽기]`를 UTC 정시로 나눠 값을 시간 비율로 나눈다(합은 그대로). 구간이 1분보다 길고
//!   정시를 넘으면(재시작 뒤 되찾음) 그 칸들에 `estimated`. `measured_ms`는 성공한 측정이 덮은 시간이다.
//! - **닫기**: 시간 H는 H+1시간+2분에 닫아 대기열 `{dir}/outbox/`(원자 쓰기)에 두고 `Command::Meter`로 낸다(커밋 뒤 지움).
//!   닫은 칸에 몫이 더 오면 그 칸 전체를 `rev + 1`·`late`로 다시 낸다.
//! - **체크포인트**: 1분마다 기준·열린 칸·닫은 칸을 `{dir}/open.json`에 원자 쓰기 — 다시 켰을 때 같은 인스턴스면 그 사이 차이를
//!   잃지 않는다.
//! - **전력(계획 93-3, 설계 §12.1)**: 표본기의 VM 전력 몫(`power_mw` — 그 표본 간격의 평균)× 간격을 같은 시간 칸 나눔으로
//!   `energy_mwh`에 쌓고, 표본 시각의 탄소 강도로 `co2_mg`. 같은 인스턴스의 앞 읽기가 있을 때만(첫 구간·새 인스턴스는 몫 없음).
//!   1 mWh·1 mg보다 작은 나머지는 기준에 두어 다음 표본으로 넘긴다. 기능 `usage-energy`가 모든 노드에 있을 때만([`Collector::set_energy`]).
//! - **GPU 시간(계획 94 §11)**: 읽기의 GPU 할당(`gpus` — 할당 하나 = 단위 하나)마다 구간을 같은 시간 칸 나눔으로 `gpu`에
//!   (풀, 프로필) 초로 쌓는다. 초는 조각의 절대 시각을 초로 내려 뺀 값이라 이어진 조각의 합이 구간 길이 그대로다(나머지가 없다).
//!   기능 `gpu`가 모든 노드에 있을 때만 낸다([`Collector::set_gpu`] — 아니면 낼 때 뺀다).

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use orbivisor_types::metering::{MAX_METER_SLOTS, MS_PER_HOUR, Quality, UsageSlot, add_gpu};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::metrics::host::TapCounters;

/// 시간 H는 H+1시간+이만큼 뒤에 닫는다(설계 §5.5 — 정시를 넘는 마지막 읽기를 기다림)
pub const SEAL_AFTER_MS: u64 = 120_000;
/// 체크포인트 간격
pub const CHECKPOINT_EVERY_MS: u64 = 60_000;
/// 정시를 넘는 측정 구간이 이보다 길면 나눈 몫이 어림이다(`estimated`)
pub const ESTIMATE_OVER_MS: u64 = 60_000;
/// 닫은 칸을 늦은 몫(`rev + 1`)에 대비해 쥐는 시간 수. 이보다 오래된 닫은 시간에 온 몫은 버린다(`measured_ms`가 짧아진다).
pub const SEALED_KEEP_HOURS: u64 = 6;
/// 프로세스를 켠 벽시계 시각의 오차(부팅 시각이 초 단위) — 이만큼 앞서 켜진 것도 마지막으로 본 뒤에 켜진 것으로 본다
pub const STARTED_SLACK_MS: u64 = 1_000;
/// 체크포인트 파일
pub const CHECKPOINT_FILE: &str = "open.json";
/// 대기열 디렉터리
pub const OUTBOX_DIR: &str = "outbox";
const STATE_VERSION: u32 = 1;

/// 디스크 장치 하나의 누적 카운터(게스트가 본 것)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskCount {
    pub rd_bytes: u64,
    pub wr_bytes: u64,
    pub rd_ops: u64,
    pub wr_ops: u64,
}

/// VM 하나를 한 번 읽은 것(표본기 또는 마지막 읽기)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reading {
    pub vm: Uuid,
    /// 읽은 시각(유닉스 ms)
    pub at_ms: u64,
    pub pid: u32,
    /// 프로세스 시작(부팅 뒤 틱) — pid와 함께 QEMU 인스턴스를 가린다
    pub start_ticks: Option<u64>,
    /// 프로세스를 켠 시각(유닉스 ms) — 칸의 `instance`
    pub started_ms: Option<u64>,
    /// QEMU 프로세스 CPU 시간(ns). 읽지 못했으면 없음(그 구간은 `measured_ms`에 들지 않는다).
    pub cpu_ns: Option<u64>,
    /// 디스크 장치별 카운터. `query-blockstats`가 실패했으면 없음(`no_blockstats`).
    pub disks: Option<Vec<(String, DiskCount)>>,
    /// tap 이름별 호스트 쪽 카운터(읽지 못한 tap은 없음 — `no_tap`)
    pub taps: Vec<(String, Option<TapCounters>)>,
    /// tap이 없는 NIC(사용자 모드)가 있다 — 그 NIC의 트래픽은 잴 수 없다(`no_tap`)
    pub untapped: bool,
    /// 앞 표본부터 이 읽기까지 VM 전력 몫의 평균(mW, 계획 93-3 — 노드 W를 모르면 없음)
    pub power_mw: Option<u64>,
    /// 그 노드 전력의 원천이 추정(RAPL·모델)이다
    pub power_estimated: bool,
    /// 이 VM의 GPU 할당(풀, 프로필) — 할당 하나 = GPU 단위 하나(계획 94 — VM `status.gpus`)
    pub gpus: Vec<(String, Option<String>)>,
}

/// 시각(유닉스 ms)의 탄소 강도(g/kWh) — 모르면 없음
pub type Intensity = Arc<dyn Fn(u64) -> Option<f32> + Send + Sync>;

/// 1 mWh = 3,600,000 mW·ms
const MW_MS_PER_MWH: u128 = 3_600_000;
/// 1 mg = (mW·ms) × (mg/kWh) ÷ 3.6 × 10¹²
const CO2_UNIT: u128 = 3_600_000_000_000;

/// VM 하나의 카운터 기준
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Base {
    pid: u32,
    #[serde(default)]
    start_ticks: Option<u64>,
    /// 칸 열쇠의 인스턴스(켠 시각 ms — 모르면 처음 본 시각)
    instance: u64,
    at_ms: u64,
    #[serde(default)]
    cpu_ns: Option<u64>,
    #[serde(default)]
    disks: BTreeMap<String, DiskCount>,
    #[serde(default)]
    taps: BTreeMap<String, TapCounters>,
    /// 아직 칸에 넣지 않은 에너지(mW·ms, 1 mWh 아래)
    #[serde(default, skip_serializing_if = "is_zero")]
    energy_rem: u64,
    /// 아직 칸에 넣지 않은 탄소((mW·ms)·(mg/kWh), 1 mg 아래)
    #[serde(default, skip_serializing_if = "is_zero")]
    co2_rem: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Base {
    /// 같은 QEMU 프로세스인가. 이번에 `/proc`을 읽지 못했으면(시작 틱 없음) pid만 본다 — 한 번 읽기 실패로 새 인스턴스를
    /// 열어 그 구간의 디스크·tap 차이를 버리지 않게.
    fn same_instance(&self, r: &Reading) -> bool {
        self.pid == r.pid && (r.start_ticks.is_none() || self.start_ticks == r.start_ticks)
    }
}

/// 닫아 대기열에 둔 묶음(파일 하나 = `Command::Meter` 하나)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeterBatch {
    pub hour: u64,
    pub slots: Vec<UsageSlot>,
}

/// 체크포인트 파일의 모양
#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    version: u32,
    node: Uuid,
    saved_ms: u64,
    #[serde(default)]
    bases: BTreeMap<Uuid, Base>,
    #[serde(default)]
    open: Vec<UsageSlot>,
    #[serde(default)]
    sealed: Vec<UsageSlot>,
    #[serde(default)]
    sealed_through: Option<u64>,
}

/// 앞 판 확인(계획 179): 체크포인트를 이 판의 자료형으로 풀었다가 다시 적는다.
pub fn recheck(body: &serde_json::Value) -> serde_json::Result<serde_json::Value> {
    orbivisor_types::state_check::rewrite::<Saved>(body)
}

type SlotKey = (Uuid, u64, u64);

fn key(s: &UsageSlot) -> SlotKey {
    (s.vm, s.hour, s.instance)
}

#[derive(Debug, Default)]
struct State {
    /// 이 시각 뒤에 켜진 인스턴스는 처음부터 센다(계량기를 켠 시각 또는 체크포인트 시각)
    watch_from_ms: u64,
    bases: BTreeMap<Uuid, Base>,
    open: BTreeMap<SlotKey, UsageSlot>,
    /// 최근에 닫은 칸(늦은 몫을 `rev + 1`로 다시 낼 때 바탕)
    sealed: BTreeMap<SlotKey, UsageSlot>,
    /// 마지막으로 닫은 시간
    sealed_through: Option<u64>,
    /// 대기열(파일 이름, 묶음) — 파일 이름 차례
    outbox: BTreeMap<String, MeterBatch>,
    last_checkpoint_ms: u64,
    outbox_seq: u64,
}

/// 한 구간의 차이(게스트 기준)
#[derive(Debug, Clone, Copy, Default)]
struct Usage {
    cpu_ns: u64,
    disk_read_bytes: u64,
    disk_write_bytes: u64,
    disk_read_ops: u64,
    disk_write_ops: u64,
    net_rx_bytes: u64,
    net_tx_bytes: u64,
    net_rx_packets: u64,
    net_tx_packets: u64,
}

impl Usage {
    const FIELDS: usize = 9;

    fn to_array(self) -> [u64; Self::FIELDS] {
        [
            self.cpu_ns,
            self.disk_read_bytes,
            self.disk_write_bytes,
            self.disk_read_ops,
            self.disk_write_ops,
            self.net_rx_bytes,
            self.net_tx_bytes,
            self.net_rx_packets,
            self.net_tx_packets,
        ]
    }

    fn add_to(a: [u64; Self::FIELDS], s: &mut UsageSlot) {
        s.cpu_ns += a[0];
        s.disk_read_bytes += a[1];
        s.disk_write_bytes += a[2];
        s.disk_read_ops += a[3];
        s.disk_write_ops += a[4];
        s.net_rx_bytes += a[5];
        s.net_tx_bytes += a[6];
        s.net_rx_packets += a[7];
        s.net_tx_packets += a[8];
    }
}

/// 계량이 켜졌는지(설정) — 모름은 아직 설정을 읽지 않은 것(읽기 전에는 재지도 지우지도 않는다)
const ENABLED_UNKNOWN: u8 = 0;
const ENABLED_OFF: u8 = 1;
const ENABLED_ON: u8 = 2;

/// 노드 계량기
pub struct Collector {
    node: Uuid,
    dir: PathBuf,
    enabled: AtomicU8,
    /// 전력을 쌓는가(기능 `usage-energy`가 모든 노드에 있음)와 그때의 탄소 강도
    energy: Mutex<Option<Intensity>>,
    /// GPU 시간을 내는가(기능 `gpu`가 모든 노드에 있음 — 계획 94)
    gpu: AtomicBool,
    state: Mutex<State>,
}

impl Collector {
    /// `dir`(보통 `{data_dir}/metering`)의 체크포인트와 대기열을 읽어 연다. 체크포인트가 이 노드의 것이 아니거나 읽을 수
    /// 없으면 버리고 `now_ms`부터 센다.
    pub fn open(node: Uuid, dir: impl Into<PathBuf>, now_ms: u64) -> Self {
        let dir = dir.into();
        let mut state = State {
            watch_from_ms: now_ms,
            last_checkpoint_ms: now_ms,
            ..State::default()
        };
        match read_checkpoint(&dir.join(CHECKPOINT_FILE)) {
            Ok(Some(saved)) if saved.version == STATE_VERSION && saved.node == node => {
                state.watch_from_ms = saved.saved_ms;
                state.bases = saved.bases;
                state.open = saved.open.into_iter().map(|s| (key(&s), s)).collect();
                state.sealed = saved.sealed.into_iter().map(|s| (key(&s), s)).collect();
                state.sealed_through = saved.sealed_through;
                tracing::info!(
                    vms = state.bases.len(),
                    open = state.open.len(),
                    "metering: resumed from the checkpoint"
                );
            }
            Ok(Some(_)) => {
                tracing::warn!(
                    "metering: the checkpoint belongs to another node or format; starting over"
                )
            }
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(error = %e, "metering: cannot read the checkpoint; starting over")
            }
        }
        match read_outbox(&dir.join(OUTBOX_DIR)) {
            Ok(outbox) => state.outbox = outbox,
            Err(e) => tracing::warn!(error = %e, "metering: cannot read the outbox"),
        }
        Self {
            node,
            dir,
            enabled: AtomicU8::new(ENABLED_UNKNOWN),
            energy: Mutex::new(None),
            gpu: AtomicBool::new(false),
            state: Mutex::new(state),
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed) == ENABLED_ON
    }

    /// 설정의 켜짐을 알린다. 꺼지면 기준과 열린 칸을 버린다(끈 동안은 빈 구간 — 설계 §8.2). 대기열은 그대로 낸다. 다시
    /// 켜면 그 시각부터 센다.
    pub fn set_enabled(&self, on: bool, now_ms: u64) {
        let new = if on { ENABLED_ON } else { ENABLED_OFF };
        let old = self.enabled.swap(new, Ordering::Relaxed);
        if old == new {
            return;
        }
        let mut st = self.state.lock().unwrap();
        if !on {
            st.bases.clear();
            st.open.clear();
        } else if old == ENABLED_OFF {
            st.watch_from_ms = now_ms;
        }
    }

    /// 전력 쌓기(계획 93-3): `Some`이면 읽기의 전력 몫을 칸에 쌓고 그 강도로 탄소를 낸다. `None`이면(기능이 모두에게 없음)
    /// 쌓지 않고, 낼 때 칸의 전력 칸을 뺀다.
    pub fn set_energy(&self, intensity: Option<Intensity>) {
        *self.energy.lock().unwrap() = intensity;
    }

    /// GPU 시간 내기(계획 94): `false`면(기능 `gpu`가 모두에게 없음) 낼 때 칸의 GPU 줄을 뺀다(옛 노드의 장부가 갈라지지 않게).
    pub fn set_gpu(&self, on: bool) {
        self.gpu.store(on, Ordering::Relaxed);
    }

    /// 표본기 한 번의 읽기들. `live`는 지금 도는 VM(읽기가 늦은 VM도 포함) — 없는 VM의 기준은 지운다.
    pub fn observe_tick(&self, readings: Vec<Reading>, live: &HashSet<Uuid>) {
        if !self.enabled() {
            return;
        }
        let energy = self.energy.lock().unwrap().clone();
        let mut st = self.state.lock().unwrap();
        for r in readings {
            observe(&mut st, self.node, r, energy.as_ref());
        }
        st.bases.retain(|vm, _| live.contains(vm));
    }

    /// 읽기 하나(마지막 읽기)
    pub fn observe(&self, reading: Reading) {
        if !self.enabled() {
            return;
        }
        let energy = self.energy.lock().unwrap().clone();
        observe(
            &mut self.state.lock().unwrap(),
            self.node,
            reading,
            energy.as_ref(),
        );
    }

    /// 이 VM의 지금 기준의 pid(마지막 읽기가 그 QEMU를 읽는다)
    pub fn pid_of(&self, vm: Uuid) -> Option<u32> {
        self.state.lock().unwrap().bases.get(&vm).map(|b| b.pid)
    }

    /// 닫을 때가 된 시간 칸을 닫아 대기열 파일로 쓴다(시간마다 [`MAX_METER_SLOTS`]개씩 묶음). 닫은 칸 수를 돌려준다.
    pub fn seal(&self, now_ms: u64) -> std::io::Result<usize> {
        let mut st = self.state.lock().unwrap();
        let due: Vec<SlotKey> = st
            .open
            .keys()
            .filter(|(_, hour, _)| (hour + 1) * MS_PER_HOUR + SEAL_AFTER_MS <= now_ms)
            .copied()
            .collect();
        if due.is_empty() {
            return Ok(0);
        }
        let mut by_hour: BTreeMap<u64, Vec<UsageSlot>> = BTreeMap::new();
        for k in &due {
            let slot = st.open.get(k).expect("listed above").clone();
            by_hour.entry(k.1).or_default().push(slot);
        }
        let outbox = self.dir.join(OUTBOX_DIR);
        std::fs::create_dir_all(&outbox)?;
        // 파일을 먼저 쓰고 열린 칸에서 뺀다(사이에 죽으면 체크포인트의 열린 칸을 다시 닫는다 — 같은 열쇠·rev라 한 번).
        let mut written = Vec::new();
        for (hour, slots) in by_hour {
            for chunk in slots.chunks(MAX_METER_SLOTS) {
                st.outbox_seq += 1;
                let name = format!("{hour:012}-{now_ms:013}-{:06}.json", st.outbox_seq);
                let batch = MeterBatch {
                    hour,
                    slots: chunk.to_vec(),
                };
                write_atomic(&outbox.join(&name), &serde_json::to_vec(&batch)?)?;
                written.push((name, batch));
            }
        }
        let n = due.len();
        for k in due {
            if let Some(slot) = st.open.remove(&k) {
                st.sealed_through = Some(st.sealed_through.map_or(k.1, |t| t.max(k.1)));
                st.sealed.insert(k, slot);
            }
        }
        if let Some(t) = st.sealed_through {
            st.sealed
                .retain(|(_, hour, _), _| hour + SEALED_KEEP_HOURS > t);
        }
        st.outbox.extend(written);
        Ok(n)
    }

    /// 체크포인트를 쓴다(원자 쓰기).
    pub fn checkpoint(&self, now_ms: u64) -> std::io::Result<()> {
        let bytes = {
            let mut st = self.state.lock().unwrap();
            st.last_checkpoint_ms = now_ms;
            serde_json::to_vec(&Saved {
                version: STATE_VERSION,
                node: self.node,
                saved_ms: now_ms,
                bases: st.bases.clone(),
                open: st.open.values().cloned().collect(),
                sealed: st.sealed.values().cloned().collect(),
                sealed_through: st.sealed_through,
            })?
        };
        std::fs::create_dir_all(&self.dir)?;
        write_atomic(&self.dir.join(CHECKPOINT_FILE), &bytes)
    }

    /// 마지막 체크포인트에서 [`CHECKPOINT_EVERY_MS`]가 지났는지
    pub fn checkpoint_due(&self, now_ms: u64) -> bool {
        now_ms >= self.state.lock().unwrap().last_checkpoint_ms + CHECKPOINT_EVERY_MS
    }

    /// 대기열의 묶음을 차례로 낸다. 낸 것(커밋됨)은 파일을 지운다. 내지 못하면(리더 없음·기능 없는 노드) 거기서 멈추고 다음에
    /// 다시 낸다. 낸 묶음 수를 돌려준다.
    pub async fn flush(&self, sink: &dyn MeterSink, now_ms: u64) -> usize {
        let pending: Vec<(String, MeterBatch)> = {
            let st = self.state.lock().unwrap();
            st.outbox
                .iter()
                .map(|(n, b)| (n.clone(), b.clone()))
                .collect()
        };
        let mut sent = 0;
        let energy = self.energy.lock().unwrap().is_some();
        let gpu = self.gpu.load(Ordering::Relaxed);
        for (name, mut batch) in pending {
            if !energy {
                batch.slots.iter_mut().for_each(strip_energy);
            }
            if !gpu {
                batch.slots.iter_mut().for_each(|s| s.gpu.clear());
            }
            match sink.send(batch.hour, now_ms, batch.slots).await {
                Ok(true) => {
                    let path = self.dir.join(OUTBOX_DIR).join(&name);
                    if let Err(e) = std::fs::remove_file(&path)
                        && e.kind() != std::io::ErrorKind::NotFound
                    {
                        tracing::warn!(path = %path.display(), error = %e, "metering: cannot remove a sent outbox file");
                    }
                    self.state.lock().unwrap().outbox.remove(&name);
                    sent += 1;
                }
                Ok(false) => {
                    tracing::debug!(
                        "metering: not every node knows metering yet; keeping the outbox"
                    );
                    break;
                }
                Err(e) => {
                    tracing::warn!(error = %e, hour = batch.hour, "metering: cannot send usage; will retry");
                    break;
                }
            }
        }
        sent
    }

    /// 대기열에 남은 묶음 수
    #[cfg(test)]
    pub fn outbox_len(&self) -> usize {
        self.state.lock().unwrap().outbox.len()
    }

    /// 아직 장부에 없는 칸(열린 칸과 대기열) — `vms`가 비면 모두. 같은 칸 열쇠는 높은 `rev` 하나.
    pub fn open_usage(&self, vms: &[Uuid]) -> Vec<UsageSlot> {
        let st = self.state.lock().unwrap();
        let wanted = |vm: &Uuid| vms.is_empty() || vms.contains(vm);
        let mut out: BTreeMap<SlotKey, UsageSlot> = BTreeMap::new();
        let all = st
            .outbox
            .values()
            .flat_map(|b| b.slots.iter())
            .chain(st.open.values());
        for s in all.filter(|s| wanted(&s.vm)) {
            match out.get(&key(s)) {
                Some(o) if o.rev > s.rev => {}
                _ => {
                    out.insert(key(s), s.clone());
                }
            }
        }
        out.into_values().collect()
    }
}

/// 닫은 칸을 Raft에 내는 곳(`Cluster::meter` — 시험은 가짜)
#[async_trait::async_trait]
pub trait MeterSink: Send + Sync {
    /// 커밋되면 `Ok(true)`, 아직 낼 수 없으면(기능 없는 노드) `Ok(false)`
    async fn send(&self, hour: u64, sent_at_ms: u64, slots: Vec<UsageSlot>)
    -> Result<bool, String>;
}

#[async_trait::async_trait]
impl MeterSink for orbivisor_cluster::Cluster {
    async fn send(
        &self,
        hour: u64,
        sent_at_ms: u64,
        slots: Vec<UsageSlot>,
    ) -> Result<bool, String> {
        self.meter(hour, sent_at_ms, slots)
            .await
            .map(|r| r.is_some())
            .map_err(|e| e.to_string())
    }
}

/// 전력 칸을 뺀다(기능 `usage-energy`가 모두에게 없을 때 — 옛 노드가 장부에서 버려 장부가 갈라지지 않게)
fn strip_energy(s: &mut UsageSlot) {
    s.energy_mwh = 0;
    s.co2_mg = 0;
    s.quality = Quality(s.quality.0 & !Quality::POWER_ESTIMATED);
}

/// 한 구간의 전력(계획 93-3)
#[derive(Debug, Clone, Copy)]
struct Power {
    mw: u64,
    /// 탄소 강도(mg/kWh) — 모르면 없음
    co2_mg_per_kwh: Option<u64>,
    estimated: bool,
}

/// `prev` → `now` 카운터 차이. 기준이 없거나(새 장치) 값이 줄었으면 지금 값 전부(카운터는 0부터 센다)와 `true`.
fn diff_or_all(prev: Option<&[u64]>, now: &[u64]) -> (Vec<u64>, bool) {
    match prev {
        Some(p) if p.iter().zip(now).all(|(a, b)| b >= a) => {
            (p.iter().zip(now).map(|(a, b)| b - a).collect(), false)
        }
        _ => (now.to_vec(), true),
    }
}

fn disk_array(d: &DiskCount) -> [u64; 4] {
    [d.rd_bytes, d.wr_bytes, d.rd_ops, d.wr_ops]
}

fn tap_array(t: &TapCounters) -> [u64; 4] {
    [t.rx_bytes, t.tx_bytes, t.rx_packets, t.tx_packets]
}

/// 읽기 하나를 기준과 견주어 칸에 더한다.
fn observe(st: &mut State, node: Uuid, r: Reading, energy: Option<&Intensity>) {
    let prev = st.bases.get(&r.vm);
    let same = prev.is_some_and(|b| b.same_instance(&r));
    if same && prev.is_some_and(|b| r.at_ms <= b.at_ms) {
        // 마지막 읽기 뒤에 끝난 늦은 표본 — 이미 센 구간이다.
        return;
    }
    let mut quality = Quality::default();
    let (base, from, instance) = if same {
        let b = prev.expect("same instance has a base").clone();
        let from = b.at_ms;
        let instance = b.instance;
        (Some(b), from, instance)
    } else {
        // 새 인스턴스: 마지막으로 본 뒤에 켜졌으면 처음부터(그 앞 인스턴스가 있었으면 초기화), 아니면 기준만 잡는다.
        let seen_since = prev.map_or(st.watch_from_ms, |b| b.at_ms);
        let fresh = r.started_ms.filter(|s| s + STARTED_SLACK_MS >= seen_since);
        let instance = r.started_ms.unwrap_or(r.at_ms);
        match fresh {
            Some(started) => {
                if prev.is_some() {
                    quality = quality.with(Quality::COUNTER_RESET);
                }
                (None, started.min(r.at_ms), instance)
            }
            None => {
                let base = Base {
                    pid: r.pid,
                    start_ticks: r.start_ticks,
                    instance,
                    at_ms: r.at_ms,
                    cpu_ns: r.cpu_ns,
                    disks: r.disks.clone().unwrap_or_default().into_iter().collect(),
                    taps: r
                        .taps
                        .iter()
                        .filter_map(|(n, c)| c.map(|c| (n.clone(), c)))
                        .collect(),
                    energy_rem: 0,
                    co2_rem: 0,
                };
                st.bases.insert(r.vm, base);
                return;
            }
        }
    };
    let fresh = base.is_none();
    let mut usage = Usage::default();
    let mut reset = false;

    // CPU: 같은 프로세스면 줄지 않는다. 새 인스턴스는 처음부터 센 값 전부.
    let cpu_base = base.as_ref().and_then(|b| b.cpu_ns);
    match (cpu_base, r.cpu_ns) {
        (Some(p), Some(n)) => {
            let (d, rs) = diff_or_all(Some(&[p]), &[n]);
            usage.cpu_ns = d[0];
            reset |= rs;
        }
        (None, Some(n)) if fresh => usage.cpu_ns = n,
        _ => {}
    }
    let new_cpu = r.cpu_ns.or(cpu_base);

    // 디스크: 장치별(떼면 그 장치는 사라지고, 붙이면 새 장치가 0부터)
    let mut new_disks = base.as_ref().map(|b| b.disks.clone()).unwrap_or_default();
    match &r.disks {
        Some(disks) => {
            let mut next = BTreeMap::new();
            for (name, now) in disks {
                let prev = new_disks.get(name).map(disk_array);
                let (d, rs) = diff_or_all(prev.as_ref().map(|a| &a[..]), &disk_array(now));
                reset |= rs && !fresh;
                usage.disk_read_bytes += d[0];
                usage.disk_write_bytes += d[1];
                usage.disk_read_ops += d[2];
                usage.disk_write_ops += d[3];
                next.insert(name.clone(), *now);
            }
            new_disks = next;
        }
        None => quality = quality.with(Quality::NO_BLOCKSTATS),
    }

    // tap: (이름, ifindex)가 같은 카운터. 게스트 기준으로 뒤집는다.
    let mut new_taps = base.as_ref().map(|b| b.taps.clone()).unwrap_or_default();
    let mut next_taps = BTreeMap::new();
    for (name, now) in &r.taps {
        match now {
            Some(now) => {
                let prev = new_taps
                    .get(name)
                    .filter(|p| p.ifindex == now.ifindex)
                    .map(tap_array);
                let (d, rs) = diff_or_all(prev.as_ref().map(|a| &a[..]), &tap_array(now));
                reset |= rs && !fresh;
                // 호스트 rx = 게스트 tx
                usage.net_tx_bytes += d[0];
                usage.net_rx_bytes += d[1];
                usage.net_tx_packets += d[2];
                usage.net_rx_packets += d[3];
                next_taps.insert(name.clone(), *now);
            }
            None => {
                quality = quality.with(Quality::NO_TAP);
                if let Some(p) = new_taps.remove(name) {
                    next_taps.insert(name.clone(), p);
                }
            }
        }
    }
    new_taps = next_taps;
    if r.untapped {
        quality = quality.with(Quality::NO_TAP);
    }
    if reset {
        quality = quality.with(Quality::COUNTER_RESET);
    }

    let measured = r.cpu_ns.is_some();
    // 전력: 같은 인스턴스의 앞 읽기에서 이어진 구간만(첫 구간의 몫은 표본기도 내지 않는다)
    let power = energy.filter(|_| !fresh).and_then(|intensity| {
        Some(Power {
            mw: r.power_mw?,
            co2_mg_per_kwh: intensity(r.at_ms)
                .filter(|g| g.is_finite() && *g > 0.0)
                .map(|g| (f64::from(g) * 1000.0).round() as u64),
            estimated: r.power_estimated,
        })
    });
    st.bases.insert(
        r.vm,
        Base {
            pid: r.pid,
            start_ticks: r
                .start_ticks
                .or_else(|| base.as_ref().and_then(|b| b.start_ticks)),
            instance,
            at_ms: r.at_ms,
            cpu_ns: new_cpu,
            disks: new_disks,
            taps: new_taps,
            energy_rem: base.as_ref().map_or(0, |b| b.energy_rem),
            co2_rem: base.as_ref().map_or(0, |b| b.co2_rem),
        },
    );
    spread(
        st, node, r.vm, instance, from, r.at_ms, usage, measured, quality, power, &r.gpus,
    );
}

/// 구간 `[from, to]`의 차이를 UTC 정시 칸에 시간 비율로 나눠 더한다(합은 그대로 — 나머지는 마지막 칸에).
#[allow(clippy::too_many_arguments)]
fn spread(
    st: &mut State,
    node: Uuid,
    vm: Uuid,
    instance: u64,
    from: u64,
    to: u64,
    usage: Usage,
    measured: bool,
    quality: Quality,
    power: Option<Power>,
    gpus: &[(String, Option<String>)],
) {
    let from = from.min(to);
    let len = to - from;
    let mut pieces = Vec::new();
    let mut at = from;
    loop {
        let hour = at / MS_PER_HOUR;
        let end = ((hour + 1) * MS_PER_HOUR).min(to);
        pieces.push((hour, end - at, end / 1000 - at / 1000));
        if end >= to {
            break;
        }
        at = end;
    }
    let estimated = pieces.len() > 1 && len > ESTIMATE_OVER_MS;
    let total = usage.to_array();
    let mut given = [0u64; Usage::FIELDS];
    let last = pieces.len() - 1;
    for (i, (hour, ms, secs)) in pieces.into_iter().enumerate() {
        let mut part = [0u64; Usage::FIELDS];
        for f in 0..Usage::FIELDS {
            part[f] = if i == last {
                total[f] - given[f]
            } else if len == 0 {
                0
            } else {
                (u128::from(total[f]) * u128::from(ms) / u128::from(len)) as u64
            };
            given[f] += part[f];
        }
        let energy = power.map(|p| add_energy(st, vm, p, ms));
        let Some(slot) = slot_mut(st, node, vm, hour, instance) else {
            tracing::warn!(%vm, hour, "metering: usage for an hour sealed long ago is dropped");
            continue;
        };
        Usage::add_to(part, slot);
        if measured {
            slot.measured_ms += ms;
        }
        let mut q = slot.quality.with(quality.0);
        if estimated {
            q = q.with(Quality::ESTIMATED);
        }
        if let Some((mwh, mg, power_estimated)) = energy {
            slot.energy_mwh += mwh;
            slot.co2_mg += mg;
            if power_estimated {
                q = q.with(Quality::POWER_ESTIMATED);
            }
        }
        for (pool, profile) in gpus {
            add_gpu(&mut slot.gpu, pool, profile.as_deref(), secs);
        }
        slot.quality = q;
    }
}

/// 전력 `p`의 `ms` 동안 에너지(mWh)·탄소(mg)를 VM 기준의 나머지와 더해 정수로 내고 나머지를 둔다.
fn add_energy(st: &mut State, vm: Uuid, p: Power, ms: u64) -> (u64, u64, bool) {
    let Some(base) = st.bases.get_mut(&vm) else {
        return (0, 0, p.estimated);
    };
    let mw_ms = u128::from(p.mw) * u128::from(ms);
    let e = mw_ms + u128::from(base.energy_rem);
    base.energy_rem = (e % MW_MS_PER_MWH) as u64;
    let mg = match p.co2_mg_per_kwh {
        Some(rate) => {
            let c = mw_ms * u128::from(rate) + u128::from(base.co2_rem);
            base.co2_rem = (c % CO2_UNIT) as u64;
            (c / CO2_UNIT) as u64
        }
        None => 0,
    };
    ((e / MW_MS_PER_MWH) as u64, mg, p.estimated)
}

/// 칸 하나(열린 칸, 닫은 칸이면 `rev + 1`·`late`로 다시 엶). 오래전에 닫아 쥐고 있지 않은 시간이면 없음.
fn slot_mut(
    st: &mut State,
    node: Uuid,
    vm: Uuid,
    hour: u64,
    instance: u64,
) -> Option<&mut UsageSlot> {
    let k = (vm, hour, instance);
    if !st.open.contains_key(&k) {
        let slot = match st.sealed.get(&k) {
            Some(sent) => UsageSlot {
                rev: sent.rev + 1,
                quality: sent.quality.with(Quality::LATE),
                ..sent.clone()
            },
            None if st
                .sealed_through
                .is_some_and(|t| hour + SEALED_KEEP_HOURS <= t) =>
            {
                return None;
            }
            None => UsageSlot {
                vm,
                hour,
                node,
                instance,
                ..UsageSlot::default()
            },
        };
        st.open.insert(k, slot);
    }
    st.open.get_mut(&k)
}

fn read_checkpoint(path: &Path) -> std::io::Result<Option<Saved>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn read_outbox(dir: &Path) -> std::io::Result<BTreeMap<String, MeterBatch>> {
    let mut out = BTreeMap::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e),
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".json") {
            continue;
        }
        match std::fs::read(entry.path())
            .map_err(|e| e.to_string())
            .and_then(|b| serde_json::from_slice::<MeterBatch>(&b).map_err(|e| e.to_string()))
        {
            Ok(batch) => {
                out.insert(name, batch);
            }
            Err(e) => {
                tracing::warn!(file = %entry.path().display(), error = %e, "metering: skipping an unreadable outbox file")
            }
        }
    }
    Ok(out)
}

/// 지금 벽시계(유닉스 ms)
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// 임시 파일에 쓰고 fsync한 뒤 이름을 바꾼다(죽어도 앞 파일 아니면 새 파일).
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    if let Some(parent) = path.parent()
        && let Ok(d) = std::fs::File::open(parent)
    {
        let _ = d.sync_all();
    }
    Ok(())
}

#[cfg(test)]
#[path = "collector_tests.rs"]
mod tests;
