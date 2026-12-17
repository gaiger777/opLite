//! 노드 전력 읽기(계획 93-1, 설계 §4·§6.2). 원천마다 마지막 값을 [`PowerCache`]에 두고, 지표 측정기가 5초 표본마다
//! [`PowerCache::sample`]로 차례(`pick_source`)대로 고른 W를 싣는다. 값을 넣는 곳은 셋이다:
//! - BMC(Redfish·IPMI over LAN): 하드웨어 수집기의 BMC 회차(60초, [`super::bmc`])
//! - 빠른 원천: [`PowerReader`]가 5초마다 — hwmon `power_meter`(ACPI 전력계 `power1_average`, 없으면 `power1_input`, µW)와
//!   RAPL(`/sys/class/powercap/intel-rapl:N`의 `energy_uj` 차이, 감김은 `max_energy_range_uj`, 하위 영역은 패키지와 겹쳐 빼고
//!   `dram`만 더함, `psys`는 뺌 — AMD도 같은 드라이버), 호스트 안 IPMI(BMC 설정이 없을 때만 30초 — `dcmi power reading`,
//!   하지 않으면 수집기 SDR의 W 센서)
//! - 모델: 측정기가 표본의 CPU 사용률로(설정의 유휴·최대 W)
//!
//! WoL 포트(`ethtool IF`의 `Supports Wake-on`·`Wake-on`, 물리 이더넷만 — 본딩 포트는 `perm_hwaddr`)는 10분마다 읽는다.
//! 유휴 W는 설정이 없으면 배운다(계획 93-2부터): 지표 기록이 하루 한 번 전력 기록 파일의 Min30 칸(1주)을 넘기면
//! [`PowerCache::learn_idle`]이 MIN 값의 5번째 백분위로 둔다(지금 원천이 측정 원천일 때만). 파일 원천은 계획 82처럼 블로킹 스레드에서 시한 안에 읽고, 멈춘 읽기 위에 쌓지 않는다.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use orbivisor_types::hardware::{MAX_REASON, clip};
use orbivisor_types::node::{InterfaceKind, NodeSpec};
use orbivisor_types::pdu::{MismatchWatch, PduPowerReading, judge_pdu};
use orbivisor_types::power::{
    NodePowerInfo, PowerCandidate, PowerLive, PowerMeterConfig, PowerSource, PowerSourceLive,
    STALE_FACTOR, WolPort, learn_idle, model_watts, pick_source,
};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::command::{self, CommandError};
use super::{Shared, Tool, ipmi};

/// 빠른 원천(hwmon 전력계·RAPL)을 읽는 간격
pub const FAST_EVERY: Duration = Duration::from_secs(5);
/// 호스트 안 IPMI 전력을 읽는 간격
const INBAND_EVERY: Duration = Duration::from_secs(30);
/// WoL 포트를 읽는 간격
const WOL_EVERY: Duration = Duration::from_secs(600);
/// 파일 원천 한 번을 기다리는 시간
const FILE_TIMEOUT: Duration = Duration::from_secs(4);
/// `ipmitool`·`ethtool` 한 번의 시한
const COMMAND_TIMEOUT: Duration = Duration::from_secs(20);
/// `ethtool`로 읽는 포트 수의 상한
const MAX_WOL_PORTS: usize = 16;

// ---------------------------------------------------------------------------------------------------------------
// sysfs
// ---------------------------------------------------------------------------------------------------------------

fn text(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// hwmon 칩 이름 `power_meter`(ACPI `acpi_power_meter`)의 W: `power1_average`, 없으면 `power1_input`(µW). 칩이 없거나
/// 값이 0 이하면 None.
pub fn read_power_meter(sys: &Path) -> Option<f64> {
    let dir = std::fs::read_dir(sys.join("class/hwmon")).ok()?;
    let mut chips: Vec<PathBuf> = dir.flatten().map(|e| e.path()).collect();
    chips.sort();
    chips
        .into_iter()
        .filter(|c| text(&c.join("name")).as_deref() == Some("power_meter"))
        .find_map(|c| {
            let uw: i64 = text(&c.join("power1_average"))
                .or_else(|| text(&c.join("power1_input")))?
                .parse()
                .ok()?;
            (uw > 0).then(|| uw as f64 / 1e6)
        })
}

/// RAPL 영역 하나의 카운터
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RaplZone {
    /// 디렉터리 이름(`intel-rapl:0`, `intel-rapl:0:1`)
    pub id: String,
    pub energy_uj: u64,
    pub max_uj: u64,
}

/// RAPL 읽기
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rapl {
    /// powercap에 RAPL이 없다(VM·aarch64).
    Absent,
    /// 영역은 있는데 `energy_uj`를 읽지 못한다(root가 아님 — 커널 5.10부터 root만).
    Denied,
    Zones(Vec<RaplZone>),
}

/// `{sys}/class/powercap/intel-rapl:*`: 패키지(`intel-rapl:N` — `psys`는 패키지와 겹쳐 뺀다)와 이름이 `dram`인 하위 영역
/// (`intel-rapl:N:M`). 다른 하위 영역(`core`·`uncore`)은 패키지 안이라 뺀다.
pub fn read_rapl(sys: &Path) -> Rapl {
    let Ok(dir) = std::fs::read_dir(sys.join("class/powercap")) else {
        return Rapl::Absent;
    };
    let mut ids: Vec<String> = dir
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("intel-rapl:"))
        .collect();
    ids.sort();
    let mut zones = Vec::new();
    let mut seen = false;
    for id in ids {
        let depth = id.matches(':').count();
        let zone = sys.join("class/powercap").join(&id);
        let name = text(&zone.join("name")).unwrap_or_default();
        let wanted = match depth {
            1 => name != "psys",
            2 => name == "dram",
            _ => false,
        };
        if !wanted {
            continue;
        }
        seen = true;
        let energy = text(&zone.join("energy_uj")).and_then(|t| t.parse().ok());
        let max = text(&zone.join("max_energy_range_uj"))
            .and_then(|t| t.parse().ok())
            .unwrap_or(0);
        if let Some(energy_uj) = energy {
            zones.push(RaplZone {
                id,
                energy_uj,
                max_uj: max,
            });
        }
    }
    match (seen, zones.is_empty()) {
        (false, _) => Rapl::Absent,
        (true, true) => Rapl::Denied,
        (true, false) => Rapl::Zones(zones),
    }
}

/// 두 읽기 사이의 W(영역마다 차이를 더해 시간으로 나눔). 카운터가 줄었으면 `max_energy_range_uj`에서 감긴 것으로 본다(범위를
/// 모르면 그 영역은 버리고 None). 같은 영역이 두 읽기에 다 있어야 한다(영역이 바뀌면 None — 다음 읽기부터).
pub fn rapl_watts(prev: &[RaplZone], now: &[RaplZone], secs: f64) -> Option<f64> {
    if secs <= 0.0 || now.is_empty() || prev.len() != now.len() {
        return None;
    }
    let mut uj: u64 = 0;
    for z in now {
        let p = prev.iter().find(|p| p.id == z.id)?;
        let delta = if z.energy_uj >= p.energy_uj {
            z.energy_uj - p.energy_uj
        } else if z.max_uj > p.energy_uj {
            z.max_uj - p.energy_uj + z.energy_uj
        } else {
            return None;
        };
        uj = uj.saturating_add(delta);
    }
    Some(uj as f64 / 1e6 / secs)
}

// ---------------------------------------------------------------------------------------------------------------
// ethtool
// ---------------------------------------------------------------------------------------------------------------

/// `ethtool IF`의 (매직 패킷 깨우기 지원, 지금 켜짐): `Supports Wake-on: pumbg`·`Wake-on: d`의 `g`. 줄이 없으면 None
/// (WoL을 모르는 장치 — virtio).
pub fn parse_ethtool_wol(out: &str) -> Option<(bool, bool)> {
    let field = |key: &str| {
        out.lines().find_map(|l| {
            let (k, v) = l.trim().split_once(':')?;
            (k.trim() == key).then(|| v.trim().to_string())
        })
    };
    let supports = field("Supports Wake-on")?;
    let now = field("Wake-on").unwrap_or_default();
    Some((supports.contains('g'), now.contains('g')))
}

/// 포트의 고유 MAC: 본딩 포트면 `bonding_slave/perm_hwaddr`(본딩이 포트 MAC을 바꾼다), 아니면 `fallback`(노드 상태의 MAC)
pub fn port_mac(sys: &Path, iface: &str, fallback: Option<&str>) -> Option<String> {
    text(
        &sys.join("class/net")
            .join(iface)
            .join("bonding_slave/perm_hwaddr"),
    )
    .or_else(|| fallback.map(str::to_string))
    .map(|m| m.to_ascii_lowercase())
}

// ---------------------------------------------------------------------------------------------------------------
// 캐시
// ---------------------------------------------------------------------------------------------------------------

/// 원천 하나의 마지막 값
#[derive(Debug, Clone, Default)]
struct Measured {
    watts: Option<(f64, Instant)>,
    error: Option<String>,
}

/// 표본에 싣는 지금 전력
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PowerNow {
    pub watts: f64,
    pub source: PowerSource,
    pub age_s: u64,
    pub estimated: bool,
}

/// 원천마다 마지막 값·설정·유휴 배우기·WoL 포트
#[derive(Debug, Default)]
pub struct PowerCache {
    /// 이 노드의 전력 설정(`NodeHardwareSpec.power`, 수집기가 고친다)
    pub config: PowerMeterConfig,
    /// 호스트 안 IPMI로 전력을 읽어도 된다(설정 `inband_ipmi`이고 BMC 설정이 없음)
    pub inband: bool,
    values: BTreeMap<PowerSource, Measured>,
    /// 수집기 SDR의 W 센서(호스트 안 IPMI — DCMI를 하지 않는 BMC의 대신)
    pub(super) inband_sdr: Option<(f64, Instant)>,
    /// 배운 유휴 W(값·원천·때)
    learned: Option<(u32, PowerSource, Instant)>,
    /// 마지막 표본이 고른 원천
    last: Option<PowerSource>,
    pub wol: Vec<WolPort>,
    /// 늘 이 W(모델 원천 — 시험 빌드 `[test] power_w`)
    pub fixed_w: Option<f64>,
    /// PDU 매핑 확인(계획 123 §7 — 5분 이어진 어긋남만)
    pdu_watch: MismatchWatch,
}

impl PowerCache {
    /// 원천 값을 둔다(지금 읽음). None이면 값을 지우고 `error`를 남긴다.
    pub fn set(&mut self, source: PowerSource, watts: Option<f64>, error: Option<String>) {
        self.set_at(source, watts.map(|w| (w, Instant::now())), error);
    }

    /// 읽은 때를 함께 둔다(BMC 값은 회차의 때).
    pub fn set_at(
        &mut self,
        source: PowerSource,
        watts: Option<(f64, Instant)>,
        error: Option<String>,
    ) {
        let m = self.values.entry(source).or_default();
        m.watts = watts.filter(|(w, _)| w.is_finite() && *w > 0.0);
        m.error = error.map(|e| clip(e, MAX_REASON));
    }

    /// 리더가 보낸 PDU 전력(계획 123 §6)을 두고 다른 측정 원천과 견준다(§7). 콘센트 매핑이 없으면 받지 않는다.
    pub fn pdu(&mut self, reading: PduPowerReading) -> Result<(), String> {
        if self.config.outlets.is_empty() {
            return Err("this node has no PDU outlets".into());
        }
        let now = Instant::now();
        let at = now
            .checked_sub(Duration::from_millis(reading.age_ms))
            .unwrap_or(now);
        self.set_at(PowerSource::Pdu, Some((reading.watts, at)), None);
        // 견줄 값: 오래되지 않은 다른 측정 원천(RAPL은 덧셈 없이)
        let others: Vec<(PowerSource, f64)> = self
            .values
            .iter()
            .filter(|(s, _)| **s != PowerSource::Pdu && !matches!(s, PowerSource::Model))
            .filter_map(|(s, m)| {
                let (w, at) = m.watts?;
                let age = now.saturating_duration_since(at).as_secs();
                (age <= STALE_FACTOR * s.interval_s()).then_some((*s, w))
            })
            .collect();
        self.pdu_watch
            .observe(super::unix_now(), judge_pdu(Some(reading.watts), &others));
        Ok(())
    }

    /// 이 노드가 이 원천을 시도하지 않는다(장치·설정 없음).
    pub fn clear(&mut self, source: PowerSource) {
        self.values.remove(&source);
    }

    fn candidates(&self, now: Instant) -> Vec<PowerCandidate> {
        let overhead = f64::from(self.config.rapl_overhead_w.unwrap_or(0));
        self.values
            .iter()
            .filter_map(|(source, m)| {
                let (w, at) = m.watts?;
                let w = if *source == PowerSource::Rapl {
                    w + overhead
                } else {
                    w
                };
                Some(PowerCandidate {
                    source: *source,
                    watts: w,
                    age_s: now.saturating_duration_since(at).as_secs(),
                })
            })
            .collect()
    }

    /// 표본 하나: 모델 값을 CPU 사용률로 고치고 원천을 골라 돌려준다. 측정 원천 값은 유휴 배우기에 넣는다.
    pub fn sample(&mut self, cpu: Option<f64>) -> Option<PowerNow> {
        if self.config.outlets.is_empty() && self.values.contains_key(&PowerSource::Pdu) {
            self.clear(PowerSource::Pdu);
            self.pdu_watch.reset();
        }
        match (self.config.model(), cpu) {
            _ if self.fixed_w.is_some() => self.set(PowerSource::Model, self.fixed_w, None),
            (Some((idle, max)), Some(cpu)) => {
                self.set(PowerSource::Model, Some(model_watts(idle, max, cpu)), None)
            }
            (Some(_), None) => {
                self.set(PowerSource::Model, None, Some("no CPU reading yet".into()))
            }
            (None, _) => self.clear(PowerSource::Model),
        }
        let now = Instant::now();
        let picked = pick_source(&self.candidates(now), self.config.source);
        if picked.map(|p| p.source) != self.last {
            let from = self.last.map(PowerSource::as_str);
            let to = picked.map(|p| p.source.as_str());
            tracing::info!(from, to, "power source changed");
            self.last = picked.map(|p| p.source);
        }
        let picked = picked?;
        Some(PowerNow {
            watts: picked.watts,
            source: picked.source,
            age_s: picked.age_s,
            estimated: picked.source.estimated(),
        })
    }

    /// 전력 기록 `Min30` 칸(1주)의 MIN·AVG 값으로 유휴 W를 배운다(계획 93-2, 설계 §6.2). 지금 원천이 없거나 추정(RAPL·모델)이면
    /// 배우지 않는다(칸에 원천이 없으므로 지금 원천의 값으로 본다). 배웠으면 참.
    pub fn learn_idle(&mut self, mins: &[f64], avgs: &[f64]) -> bool {
        let Some(source) = self.last else {
            return false;
        };
        match learn_idle(mins, avgs, source) {
            Some(idle) => {
                self.learned = Some((idle, source, Instant::now()));
                true
            }
            None => false,
        }
    }

    /// 유휴 W와 배운 값인지: 설정 `idle_w` → 배운 값(지금 원천의 것) → 없음
    pub fn idle(&self) -> (Option<u32>, bool) {
        if let Some(w) = self.config.idle_w {
            return (Some(w), false);
        }
        match self.learned {
            Some((w, source, _)) if Some(source) == self.last => (Some(w), true),
            _ => (None, false),
        }
    }

    /// 노드 상태에 쓸 요약
    pub fn info(&self) -> NodePowerInfo {
        let now = Instant::now();
        let candidates = self.candidates(now);
        // 값이 있고 오래되지 않은 원천(설정이 허락하는 것만, 차례 순 — `values`가 차례로 정렬되어 있다)
        let sources: Vec<PowerSource> = candidates
            .iter()
            .filter(|c| pick_source(&[**c], self.config.source).is_some())
            .map(|c| c.source)
            .collect();
        let (idle_w, idle_learned) = self.idle();
        NodePowerInfo {
            source: pick_source(&candidates, self.config.source).map(|c| c.source),
            sources,
            idle_w,
            idle_learned,
            wol: self.wol.clone(),
            pdu_check: self.pdu_watch.current().cloned(),
        }
    }

    /// `ReadHardware` 답의 지금 값
    pub fn live(&self) -> PowerLive {
        let now = Instant::now();
        let candidates = self.candidates(now);
        let picked = pick_source(&candidates, self.config.source);
        let (idle_w, idle_learned) = self.idle();
        PowerLive {
            watts: picked.map(|p| p.watts),
            source: picked.map(|p| p.source),
            age_s: picked.map(|p| p.age_s),
            estimated: picked.is_some_and(|p| p.source.estimated()),
            sources: self
                .values
                .iter()
                .map(|(source, m)| {
                    let c = candidates.iter().find(|c| c.source == *source);
                    PowerSourceLive {
                        source: *source,
                        watts: c.map(|c| c.watts),
                        age_s: c.map(|c| c.age_s),
                        error: m.error.clone(),
                    }
                })
                .collect(),
            idle_w,
            idle_learned,
            wol: self.wol.clone(),
        }
    }
}

/// 노드 상태의 전력 요약을 다시 쓸 만큼 바뀌었다: 원천·원천 목록·WoL·배움 여부가 다르거나 유휴가 5 % 넘게 바뀜. 쓴 적이
/// 없으면 원천이나 유휴가 생겼을 때만 — 전력을 읽지 못하는 노드(WoL 포트만 있음)는 Raft에 쓰지 않는다(옛 바이트 그대로,
/// WoL은 지금 값 `GET /nodes/{key}/power`로 본다).
pub fn changed(stored: Option<&NodePowerInfo>, now: &NodePowerInfo) -> bool {
    let Some(old) = stored else {
        return now.source.is_some() || now.idle_w.is_some();
    };
    let idle_moved = match (old.idle_w, now.idle_w) {
        (Some(a), Some(b)) => (f64::from(a) - f64::from(b)).abs() > f64::from(a) * 0.05,
        (a, b) => a != b,
    };
    idle_moved
        || old.source != now.source
        || old.sources != now.sources
        || old.idle_learned != now.idle_learned
        || old.wol != now.wol
        || old.pdu_check != now.pdu_check
}

// ---------------------------------------------------------------------------------------------------------------
// 빠른 원천 읽기 작업
// ---------------------------------------------------------------------------------------------------------------

/// 빠른 원천(hwmon 전력계·RAPL — 5초)·호스트 안 IPMI(30초)·WoL 포트(10분)를 읽는다.
pub(super) struct PowerReader {
    pub(super) root: PathBuf,
    pub(super) path: Vec<PathBuf>,
    pub(super) shared: Arc<Shared>,
    pub(super) cluster: Arc<orbivisor_cluster::Cluster>,
    rapl_prev: Option<(Vec<RaplZone>, Instant)>,
    busy: Arc<AtomicBool>,
    ipmitool: Tool,
    ethtool: Tool,
    inband_task: Option<JoinHandle<Result<Option<f64>, String>>>,
    next_inband: Option<Instant>,
    next_wol: Option<Instant>,
}

impl Drop for PowerReader {
    fn drop(&mut self) {
        if let Some(t) = self.inband_task.take() {
            t.abort();
        }
    }
}

impl PowerReader {
    pub(super) fn new(
        root: PathBuf,
        path: Vec<PathBuf>,
        shared: Arc<Shared>,
        cluster: Arc<orbivisor_cluster::Cluster>,
    ) -> Self {
        Self {
            root,
            path,
            shared,
            cluster,
            rapl_prev: None,
            busy: Arc::default(),
            ipmitool: Tool::Unsearched,
            ethtool: Tool::Unsearched,
            inband_task: None,
            next_inband: None,
            next_wol: None,
        }
    }

    /// 한 회차
    pub(super) async fn round(&mut self) {
        self.read_files().await;
        self.step_inband().await;
        self.step_wol().await;
    }

    async fn read_files(&mut self) {
        if self.busy.swap(true, Ordering::AcqRel) {
            return;
        }
        let busy = self.busy.clone();
        let sys = self.root.join("sys");
        let task = tokio::task::spawn_blocking(move || {
            let read = (read_power_meter(&sys), read_rapl(&sys));
            busy.store(false, Ordering::Release);
            read
        });
        let Ok(Ok((meter, rapl))) = tokio::time::timeout(FILE_TIMEOUT, task).await else {
            let mut cache = self.shared.power.lock().unwrap();
            for s in [PowerSource::HwmonMeter, PowerSource::Rapl] {
                cache.set(s, None, Some("reading the power counters timed out".into()));
            }
            return;
        };
        let now = Instant::now();
        let mut cache = self.shared.power.lock().unwrap();
        match meter {
            Some(w) => cache.set(PowerSource::HwmonMeter, Some(w), None),
            None => cache.clear(PowerSource::HwmonMeter),
        }
        match rapl {
            Rapl::Absent => {
                self.rapl_prev = None;
                cache.clear(PowerSource::Rapl);
            }
            Rapl::Denied => {
                self.rapl_prev = None;
                cache.set(
                    PowerSource::Rapl,
                    None,
                    Some("cannot read the RAPL energy counters (needs root)".into()),
                );
            }
            Rapl::Zones(zones) => {
                if let Some((prev, at)) = &self.rapl_prev {
                    let secs = now.duration_since(*at).as_secs_f64();
                    if let Some(w) = rapl_watts(prev, &zones, secs) {
                        cache.set(PowerSource::Rapl, Some(w), None);
                    }
                }
                self.rapl_prev = Some((zones, now));
            }
        }
    }

    fn has_ipmi_device(&self) -> bool {
        ["dev/ipmi0", "dev/ipmi/0", "dev/ipmidev/0"]
            .iter()
            .any(|p| self.root.join(p).exists())
    }

    async fn step_inband(&mut self) {
        if self
            .inband_task
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
            && let Some(task) = self.inband_task.take()
        {
            let got = task
                .await
                .unwrap_or_else(|e| Err(format!("ipmitool task: {e}")));
            let mut cache = self.shared.power.lock().unwrap();
            match got {
                Ok(Some(w)) => cache.set(PowerSource::IpmiInband, Some(w), None),
                // DCMI가 없다 — 수집기 SDR의 W 센서(읽은 때 그대로)
                Ok(None) => {
                    let sdr = cache.inband_sdr;
                    let error = sdr
                        .is_none()
                        .then(|| "the BMC reports no system power".to_string());
                    cache.set_at(PowerSource::IpmiInband, sdr, error);
                }
                Err(e) => cache.set(PowerSource::IpmiInband, None, Some(e)),
            }
        }
        let allowed = self.shared.power.lock().unwrap().inband;
        if !allowed || !self.has_ipmi_device() {
            self.shared
                .power
                .lock()
                .unwrap()
                .clear(PowerSource::IpmiInband);
            return;
        }
        let now = Instant::now();
        if self.inband_task.is_some() || self.next_inband.is_some_and(|at| now < at) {
            return;
        }
        self.next_inband = Some(now + INBAND_EVERY);
        let Some(bin) = self.ipmitool.get("ipmitool", &self.path) else {
            self.shared.power.lock().unwrap().set(
                PowerSource::IpmiInband,
                None,
                Some("ipmitool not found: install ipmitool".into()),
            );
            return;
        };
        self.inband_task = Some(tokio::spawn(async move {
            match command::run(&bin, &ipmi::dcmi_args(), &[], COMMAND_TIMEOUT).await {
                Ok(out) if out.code == Some(0) => Ok(ipmi::parse_dcmi(&out.stdout)),
                Ok(_) => Ok(None),
                Err(CommandError::NotFound) => Err("ipmitool not found: install ipmitool".into()),
                Err(CommandError::Failed(e)) => Err(e),
            }
        }));
    }

    async fn step_wol(&mut self) {
        let now = Instant::now();
        if self.next_wol.is_some_and(|at| now < at) {
            return;
        }
        self.next_wol = Some(now + WOL_EVERY);
        let ports: Vec<(String, Option<String>)> =
            match self.cluster.get::<NodeSpec>(self.cluster.id().0) {
                Ok(Some(me)) => me
                    .status
                    .interfaces
                    .iter()
                    .filter(|i| i.kind == InterfaceKind::Ethernet)
                    .take(MAX_WOL_PORTS)
                    .map(|i| (i.name.clone(), i.mac.clone()))
                    .collect(),
                _ => return,
            };
        let Some(bin) = self.ethtool.get("ethtool", &self.path) else {
            self.shared.power.lock().unwrap().wol.clear();
            return;
        };
        let sys = self.root.join("sys");
        let mut wol = Vec::new();
        for (iface, mac) in ports {
            let Ok(out) =
                command::run(&bin, std::slice::from_ref(&iface), &[], COMMAND_TIMEOUT).await
            else {
                continue;
            };
            let (Some((supported, enabled)), Some(mac)) = (
                parse_ethtool_wol(&out.stdout),
                port_mac(&sys, &iface, mac.as_deref()),
            ) else {
                continue;
            };
            wol.push(WolPort {
                iface,
                mac,
                supported,
                enabled,
            });
        }
        self.shared.power.lock().unwrap().wol = wol;
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn write(root: &Path, rel: &str, value: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, value).unwrap();
    }

    /// 가짜 sysfs: `power_meter` 칩의 `power1_average`(µW), 없으면 `power1_input`, 다른 칩은 보지 않음
    #[test]
    fn the_acpi_power_meter_is_read_in_microwatts() {
        let dir = tempfile::tempdir().unwrap();
        let sys = dir.path();
        assert_eq!(read_power_meter(sys), None);
        write(sys, "class/hwmon/hwmon0/name", "coretemp\n");
        write(sys, "class/hwmon/hwmon0/power1_input", "5000000\n");
        assert_eq!(read_power_meter(sys), None);
        write(sys, "class/hwmon/hwmon3/name", "power_meter\n");
        write(sys, "class/hwmon/hwmon3/power1_input", "250500000\n");
        assert_eq!(read_power_meter(sys), Some(250.5));
        write(sys, "class/hwmon/hwmon3/power1_average", "312000000\n");
        assert_eq!(read_power_meter(sys), Some(312.0));
        write(sys, "class/hwmon/hwmon3/power1_average", "0\n");
        assert_eq!(read_power_meter(sys), None);
    }

    fn zone(sys: &Path, id: &str, name: &str, energy: &str) {
        write(sys, &format!("class/powercap/{id}/name"), name);
        write(sys, &format!("class/powercap/{id}/energy_uj"), energy);
        write(
            sys,
            &format!("class/powercap/{id}/max_energy_range_uj"),
            "262143328850",
        );
    }

    /// 가짜 powercap: 패키지 둘 + `dram`(더함), `core`·`uncore`(패키지 안 — 뺌), `psys`(뺌), 감김, 권한 없음
    #[test]
    fn rapl_takes_packages_and_dram_and_survives_the_wrap() {
        let dir = tempfile::tempdir().unwrap();
        let sys = dir.path();
        assert_eq!(read_rapl(sys), Rapl::Absent);
        write(sys, "class/powercap/intel-rapl/enabled", "1");
        assert_eq!(read_rapl(sys), Rapl::Absent);
        zone(sys, "intel-rapl:0", "package-0", "1000000");
        zone(sys, "intel-rapl:0:0", "core", "500000");
        zone(sys, "intel-rapl:0:1", "dram", "200000");
        zone(sys, "intel-rapl:1", "package-1", "3000000");
        zone(sys, "intel-rapl:2", "psys", "9000000");
        let Rapl::Zones(prev) = read_rapl(sys) else {
            panic!("zones")
        };
        let ids: Vec<&str> = prev.iter().map(|z| z.id.as_str()).collect();
        assert_eq!(ids, ["intel-rapl:0", "intel-rapl:0:1", "intel-rapl:1"]);
        // 5초에 패키지 0 +300 J, dram +50 J, 패키지 1 +150 J → 100 W
        zone(sys, "intel-rapl:0", "package-0", "301000000");
        zone(sys, "intel-rapl:0:1", "dram", "50200000");
        zone(sys, "intel-rapl:1", "package-1", "153000000");
        let Rapl::Zones(now) = read_rapl(sys) else {
            panic!("zones")
        };
        assert_eq!(rapl_watts(&prev, &now, 5.0), Some(100.0));
        // 감김: 패키지 0이 범위 끝을 넘어 처음부터
        let wrapped = vec![RaplZone {
            id: "intel-rapl:0".into(),
            energy_uj: 1_000_000,
            max_uj: 10_000_000,
        }];
        let before = vec![RaplZone {
            id: "intel-rapl:0".into(),
            energy_uj: 9_000_000,
            max_uj: 10_000_000,
        }];
        assert_eq!(rapl_watts(&before, &wrapped, 1.0), Some(2.0));
        // 범위를 모르면 버림, 영역이 바뀌면 다음부터, 시간 0
        let unknown = vec![RaplZone {
            max_uj: 0,
            ..wrapped[0].clone()
        }];
        assert_eq!(rapl_watts(&before, &unknown, 1.0), None);
        assert_eq!(rapl_watts(&prev, &wrapped, 1.0), None);
        assert_eq!(rapl_watts(&prev, &now, 0.0), None);
        // 권한 없음(root가 아님): 영역은 있는데 읽지 못함
        for id in ["intel-rapl:0", "intel-rapl:0:1", "intel-rapl:1"] {
            let f = sys.join(format!("class/powercap/{id}/energy_uj"));
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        if std::fs::read(sys.join("class/powercap/intel-rapl:0/energy_uj")).is_err() {
            assert_eq!(read_rapl(sys), Rapl::Denied);
        }
    }

    /// `ethtool` 출력: 지원·켜짐, 지원·꺼짐(`d`), WoL 줄 없음(virtio), 본딩 포트는 `perm_hwaddr`
    #[test]
    fn ethtool_wake_on_lan() {
        let on = "Settings for eno1:
\tSupported ports: [ TP ]
\tSpeed: 1000Mb/s
\tSupports Wake-on: pumbg
\tWake-on: g
\tCurrent message level: 0x00000007 (7)
\tLink detected: yes
";
        assert_eq!(parse_ethtool_wol(on), Some((true, true)));
        let off = on.replace("\tWake-on: g", "\tWake-on: d");
        assert_eq!(parse_ethtool_wol(&off), Some((true, false)));
        let no_magic = on
            .replace("pumbg", "pumb")
            .replace("\tWake-on: g", "\tWake-on: d");
        assert_eq!(parse_ethtool_wol(&no_magic), Some((false, false)));
        let virtio = "Settings for eth0:\n\tSpeed: Unknown!\n\tLink detected: yes\n";
        assert_eq!(parse_ethtool_wol(virtio), None);

        let dir = tempfile::tempdir().unwrap();
        let sys = dir.path();
        assert_eq!(
            port_mac(sys, "eno1", Some("3C:EC:EF:00:00:01")).as_deref(),
            Some("3c:ec:ef:00:00:01")
        );
        // 본딩이 포트 MAC을 바꿨다 — 고유 MAC은 perm_hwaddr
        write(
            sys,
            "class/net/eno2/bonding_slave/perm_hwaddr",
            "3c:ec:ef:00:00:02\n",
        );
        assert_eq!(
            port_mac(sys, "eno2", Some("3c:ec:ef:00:00:01")).as_deref(),
            Some("3c:ec:ef:00:00:02")
        );
        assert_eq!(port_mac(sys, "eno3", None), None);
    }

    /// 캐시: BMC가 있으면 BMC, 값이 오래되면 RAPL(+덧셈)로, 설정이 고른 원천만, 모델은 CPU로
    #[tokio::test(start_paused = true)]
    async fn the_cache_falls_back_when_the_bmc_goes_quiet() {
        let mut c = PowerCache {
            config: PowerMeterConfig {
                rapl_overhead_w: Some(40),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(c.sample(Some(10.0)), None);
        c.set(PowerSource::BmcRedfish, Some(300.0), None);
        c.set(PowerSource::Rapl, Some(100.0), None);
        let now = c.sample(Some(10.0)).unwrap();
        assert_eq!((now.source, now.watts), (PowerSource::BmcRedfish, 300.0));
        assert!(!now.estimated);
        // BMC가 3분 넘게 답하지 않음 → RAPL + 40
        tokio::time::advance(Duration::from_secs(181)).await;
        c.set(PowerSource::Rapl, Some(100.0), None);
        let now = c.sample(Some(10.0)).unwrap();
        assert_eq!((now.source, now.watts), (PowerSource::Rapl, 140.0));
        assert!(now.estimated);
        let info = c.info();
        assert_eq!(info.source, Some(PowerSource::Rapl));
        assert_eq!(info.sources, [PowerSource::Rapl]);
        // 모델: 유휴·최대가 있으면 CPU로, 원천을 모델로 고정
        c.config = PowerMeterConfig {
            source: orbivisor_types::power::PowerSourceSetting::Model,
            idle_w: Some(100),
            max_w: Some(300),
            rapl_overhead_w: None,
            outlets: vec![],
        };
        let now = c.sample(Some(50.0)).unwrap();
        assert_eq!((now.source, now.watts), (PowerSource::Model, 200.0));
        assert_eq!(c.idle(), (Some(100), false));
        let live = c.live();
        assert_eq!(live.source, Some(PowerSource::Model));
        assert!(
            live.sources
                .iter()
                .any(|s| s.source == PowerSource::BmcRedfish && s.watts == Some(300.0))
        );
    }

    /// 계획 123: 리더가 보낸 PDU 값은 콘센트가 매핑된 노드만 받고, auto 차례의 맨 앞이며, 매핑을 지우면 사라진다
    #[tokio::test(start_paused = true)]
    async fn pdu_readings_come_first_and_need_mapped_outlets() {
        let reading = PduPowerReading {
            watts: 215.0,
            age_ms: 1000,
            outlets: 2,
        };
        let mut c = PowerCache::default();
        assert!(c.pdu(reading).is_err());
        c.config.outlets = vec![orbivisor_types::pdu::OutletRef {
            pdu: "rack1-a".into(),
            outlet: "1".into(),
        }];
        c.set(PowerSource::BmcRedfish, Some(230.0), None);
        c.pdu(reading).unwrap();
        let now = c.sample(None).unwrap();
        assert_eq!((now.source, now.watts), (PowerSource::Pdu, 215.0));
        assert!(!now.estimated);
        // 맞는 값이면 어긋남이 없다
        assert_eq!(c.info().pdu_check, None);
        // 매핑을 지우면 PDU 값을 버리고 BMC로
        c.config.outlets.clear();
        let now = c.sample(None).unwrap();
        assert_eq!(now.source, PowerSource::BmcRedfish);
        assert!(!c.info().sources.contains(&PowerSource::Pdu));
    }

    /// 유휴는 전력 기록의 Min30 칸으로 배우고(측정 원천일 때만), 설정이 있으면 설정 값
    #[tokio::test(start_paused = true)]
    async fn idle_is_learned_from_the_power_history() {
        let mut c = PowerCache::default();
        let mins: Vec<f64> = (0..200).map(|i| 200.0 + f64::from(i)).collect();
        let avgs = vec![400.0; 200];
        // 원천을 아직 고르지 않았으면 배우지 않는다
        assert!(!c.learn_idle(&mins, &avgs));
        c.set(PowerSource::HwmonMeter, Some(300.0), None);
        c.sample(Some(5.0));
        assert!(c.learn_idle(&mins, &avgs));
        // 5번째 백분위 209.95 → 210
        assert_eq!(c.idle(), (Some(210), true));
        let info = c.info();
        assert_eq!((info.idle_w, info.idle_learned), (Some(210), true));
        c.config.idle_w = Some(150);
        assert_eq!(c.idle(), (Some(150), false));
        // 추정 원천(RAPL)이면 새로 배우지 않는다
        let mut r = PowerCache::default();
        r.set(PowerSource::Rapl, Some(120.0), None);
        r.sample(None);
        assert!(!r.learn_idle(&mins, &avgs));
        assert_eq!(r.idle(), (None, false));
        // 칸이 하루치보다 적으면 배우지 않는다
        assert!(!c.learn_idle(&mins[..10], &avgs));
    }

    #[test]
    fn status_rewrites_only_on_real_changes() {
        let a = NodePowerInfo {
            source: Some(PowerSource::Rapl),
            sources: vec![PowerSource::Rapl],
            idle_w: Some(100),
            idle_learned: true,
            wol: vec![],
            pdu_check: None,
        };
        assert!(changed(None, &a));
        // 원천도 유휴도 없으면(WoL만) 처음 쓰지 않는다
        let wol_only = NodePowerInfo {
            wol: vec![WolPort {
                iface: "eno1".into(),
                mac: "3c:ec:ef:00:00:01".into(),
                supported: true,
                enabled: true,
            }],
            ..Default::default()
        };
        assert!(!changed(None, &wol_only));
        assert!(!changed(None, &NodePowerInfo::default()));
        assert!(!changed(Some(&a), &a.clone()));
        let small = NodePowerInfo {
            idle_w: Some(104),
            ..a.clone()
        };
        assert!(!changed(Some(&a), &small));
        let big = NodePowerInfo {
            idle_w: Some(106),
            ..a.clone()
        };
        assert!(changed(Some(&a), &big));
        let other = NodePowerInfo {
            source: Some(PowerSource::Model),
            ..a.clone()
        };
        assert!(changed(Some(&a), &other));
    }
}
