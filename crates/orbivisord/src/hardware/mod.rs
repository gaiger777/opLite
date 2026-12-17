//! 노드 하드웨어 수집기(계획 82 §7.1·§7.2). [`TICK`]마다 원천의 차례가 된 것을 읽는다: hwmon 10초, mdraid 30초, EDAC
//! 60초(파일 — 블로킹 스레드에서), in-band IPMI 센서 60초·이벤트 기록 5분, SMART 30분(바깥 명령 — 원천마다 작업 하나가
//! 따로 돌아 회차를 막지 않는다). 부품마다 건강 단계를 정해 요약([`summarize`])을 만들고, 저장된 것과 다를 때만 노드 상태
//! (`NodeStatus.hardware`)에 쓴다 — 메모리 오류 수만 바뀌면 많아야 1분에 한 번이다(Raft 쓰기 폭주 금지). 값(온도·RPM)은
//! 메모리 캐시에만 두고 API·다른 노드가 [`LiveSource`](노드 사이 RPC `ReadHardware`)로 읽는다. CPU·보드 최고 온도는 지표
//! 측정기가 5초 표본의 `temp_max_c`로 싣는다([`Shared::temp_max_c`]).
//!
//! 원천이 없으면(장치·모듈·명령 없음 — 실험실 VM, `smartctl`·`ipmitool`을 깔지 않은 호스트) 그 원천은 `unavailable`이고
//! 로그를 남기지 않는다. 오류는 같은 이유를 회차마다 적지 않는다(바뀔 때만).
//!
//! 계획 82 리뷰 1: 파일 원천도 앞 읽기가 멈춰 있으면 새 읽기를 쌓지 않는다(원천마다 진행 중 표시). 이전에 있다가 사라진
//! 디스크·팬은 `warning`·`absent`로 남긴다. 전원 공급 장치 이중화는 BMC·IPMI가 알리지 않아도 PSU 수로 정한다(2개 이상인데
//! `ok`가 하나 이하면 상실 — 경보 규칙과 같다). 이 노드의 HA 리스가 오래됐으면(클러스터와 끊김 — 이웃이 펜싱으로 BMC를 쓸 수 있다) BMC를 읽지
//! 않는다.

mod bmc;
mod command;
mod ipmi;
pub mod power;
mod redfish;
mod smart;
mod sysfs;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use orbivisor_cluster::Cluster;
use orbivisor_types::fence::NodeFenceSpec;
use orbivisor_types::hardware::BmcTest;
use orbivisor_types::hardware::{
    Collected, ComponentKind, HardwareEvent, HardwareLive, HardwareStatus, Health, MAX_EVENTS,
    MAX_REASON, MemoryErrors, Reading, Redundancy, SourceKind, SourceLive, SourceState,
    SourceStatus, Unit, Write, clip, effective, summarize, write_decision,
};
use orbivisor_types::node::{HARDWARE_HEALTH, NodeSpec, POWER_METRICS};
use orbivisor_types::node_hardware::{Bmc, BmcConfig, NodeHardwareSpec};
use orbivisor_types::power::PowerSource;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::bootstrap;
use command::CommandError;

/// 회차 간격(hwmon을 읽는 간격)
pub const TICK: Duration = Duration::from_secs(10);
const MD_EVERY: Duration = Duration::from_secs(30);
const EDAC_EVERY: Duration = Duration::from_secs(60);
const IPMI_EVERY: Duration = Duration::from_secs(60);
const SEL_EVERY: Duration = Duration::from_secs(300);
const SMART_EVERY: Duration = Duration::from_secs(1800);
/// 없는 명령을 다시 찾는 간격(설치하면 다시 시작하지 않아도 읽게)
const SEARCH_EVERY: Duration = Duration::from_secs(300);
/// 파일 원천 한 번을 기다리는 시간(멈춘 I2C 칩)
const FILE_TIMEOUT: Duration = Duration::from_secs(5);
/// `ipmitool` 한 번의 시한
const IPMI_TIMEOUT: Duration = Duration::from_secs(30);
/// `smartctl` 디스크 하나(와 장치 찾기)의 시한
const SMART_TIMEOUT: Duration = Duration::from_secs(30);
/// 메모리 오류 수만 바뀌었을 때 쓰는 최소 간격
const MEMORY_WRITE_EVERY: Duration = Duration::from_secs(60);
/// 정정 오류를 세는 창
const CE_WINDOW: Duration = Duration::from_secs(3600);
/// 기억한 SMART 기준 파일
const BASELINE_FILE: &str = "smart.json";
/// BMC 설정이 `from_fence`일 때 원천 칸에 적는 글(펜싱 계정 — 전원 권한 — 으로 읽는다)
const FROM_FENCE_NOTE: &str =
    "reading with the power fencing account (from_fence); a read-only BMC account is safer";
/// 리스가 오래되어 BMC를 읽지 않을 때 원천 칸에 적는 글
const LEASE_STALE_NOTE: &str = "paused: this node's HA lease is stale (cut off from the cluster)";

/// 참이면 이 노드의 HA 리스가 오래됐다(클러스터와 끊김). HA 펜싱을 쓰지 않는 노드는 없다.
pub type LeaseStale = Arc<dyn Fn() -> bool + Send + Sync>;

/// 수집기 설정
#[derive(Debug, Clone)]
pub struct HardwareConfig {
    /// `/sys`·`/dev`의 뿌리(배포는 `/`, 시험 빌드는 `[test] hardware_root`)
    pub root: PathBuf,
    /// 명령을 `PATH`보다 먼저 찾는 디렉터리(시험 빌드의 `[test] hardware_path` — 가짜 `smartctl`·`ipmitool`)
    pub path: Vec<PathBuf>,
    /// 기억할 것(SMART 기준)을 두는 디렉터리(`{data_dir}/hardware`)
    pub state_dir: PathBuf,
}

impl HardwareConfig {
    fn sys(&self) -> PathBuf {
        self.root.join("sys")
    }

    /// 호스트 안 IPMI 장치(`/dev/ipmi0`, 배포판에 따라 `/dev/ipmi/0`·`/dev/ipmidev/0`)가 있다.
    fn has_ipmi_device(&self) -> bool {
        ["dev/ipmi0", "dev/ipmi/0", "dev/ipmidev/0"]
            .iter()
            .any(|p| self.root.join(p).exists())
    }
}

/// 수집기와 지표 측정기·API·노드 사이 RPC가 함께 보는 캐시
#[derive(Debug, Default)]
pub struct Shared {
    live: Mutex<HardwareLive>,
    temp_max_c: Mutex<Option<f64>>,
    /// 한 BMC에 동시에 요청 하나(읽기 작업과 연결 시험이 함께 잡는다)
    bmc_lock: Arc<tokio::sync::Mutex<()>>,
    /// 원천마다 전력 값(계획 93-1)
    power: Mutex<power::PowerCache>,
}

impl Shared {
    /// CPU·보드 온도의 최댓값(마지막 hwmon 읽기, 읽지 못했으면 None)
    pub fn temp_max_c(&self) -> Option<f64> {
        *self.temp_max_c.lock().unwrap()
    }

    /// 표본 하나의 노드 전력(계획 93-1 — `cpu`는 그 표본의 CPU 사용률 %, 모델 원천에 쓴다). 원천이 없으면 None.
    pub fn power_sample(&self, cpu: Option<f64>) -> Option<power::PowerNow> {
        self.power.lock().unwrap().sample(cpu)
    }

    /// VM 몫의 유휴 W(설정 또는 배운 값, 모르면 None)
    pub fn power_idle(&self) -> Option<f64> {
        self.power.lock().unwrap().idle().0.map(f64::from)
    }

    /// 노드 전력을 늘 `watts`로 본다(모델 원천 — 시험 빌드 `[test] power_w`).
    pub fn fix_power(&self, watts: f64) {
        self.power.lock().unwrap().fixed_w = Some(watts);
    }

    /// 전력 기록 `Min30` 칸(1주)의 MIN·AVG로 유휴 W를 배운다(계획 93-2 — 지표 기록이 하루 한 번 부른다). 배웠으면 참.
    pub fn learn_power_idle(&self, mins: &[f64], avgs: &[f64]) -> bool {
        self.power.lock().unwrap().learn_idle(mins, avgs)
    }
}

/// API와 노드 사이 RPC `ReadHardware`가 읽는 지금 값(캐시 — 새로 읽지 않는다)과 BMC 연결 시험(`TestBmc` — 저장된 설정으로
/// 롤업 한 번)
pub struct LiveSource {
    pub shared: Arc<Shared>,
    pub cluster: Arc<Cluster>,
    /// 명령을 먼저 찾는 디렉터리(시험 빌드의 `hardware_path`)
    pub path: Vec<PathBuf>,
}

#[async_trait]
impl orbivisor_peer::HardwareSource for LiveSource {
    async fn live(&self) -> Result<HardwareLive, String> {
        let mut live = self.shared.live.lock().unwrap().clone();
        live.at = unix_now();
        live.power = Some(self.shared.power.lock().unwrap().live());
        Ok(live)
    }

    async fn test_bmc(&self) -> Result<BmcTest, String> {
        let me = self.cluster.id().0;
        let (bmc, _) = configured_bmc(&self.cluster, me);
        let bmc = bmc.map_err(|e| e.unwrap_or_else(|| "this node has no BMC settings".into()))?;
        Ok(bmc::test(&bmc, &self.path, &self.shared.bmc_lock).await)
    }

    async fn pdu_power(
        &self,
        reading: orbivisor_types::pdu::PduPowerReading,
    ) -> Result<(), String> {
        self.shared.power.lock().unwrap().pdu(reading)
    }
}

/// 이 노드의 설정과 읽을 BMC(`from_fence`를 푼 것). BMC가 없으면 `Err(None)`, 풀지 못하면 `Err(Some(이유))`.
fn configured_bmc(
    cluster: &Cluster,
    me: uuid::Uuid,
) -> (Result<Bmc, Option<String>>, NodeHardwareSpec) {
    let spec = cluster
        .get::<NodeHardwareSpec>(me)
        .ok()
        .flatten()
        .map(|h| h.spec)
        .unwrap_or_default();
    let bmc = match &spec.bmc {
        None => Err(None),
        Some(config) => {
            let fence = cluster
                .get::<NodeFenceSpec>(me)
                .ok()
                .flatten()
                .map(|f| f.spec);
            config.resolve(fence.as_ref()).ok_or_else(|| {
                Some(
                    "from_fence: this node's power fencing has no IPMI or Redfish method"
                        .to_string(),
                )
            })
        }
    };
    (bmc, spec)
}

/// 수집기 작업
pub struct HardwareWatch {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
    /// 빠른 전력 원천 읽기(계획 93-1 — 5초)
    power: (oneshot::Sender<()>, JoinHandle<()>),
}

impl HardwareWatch {
    pub fn spawn(
        cluster: Arc<Cluster>,
        config: HardwareConfig,
        shared: Arc<Shared>,
        lease_stale: Option<LeaseStale>,
    ) -> Self {
        let mut reader = power::PowerReader::new(
            config.root.clone(),
            config.path.clone(),
            shared.clone(),
            cluster.clone(),
        );
        let (power_stop, mut power_rx) = oneshot::channel();
        let power_task = tokio::spawn(async move {
            let mut interval = tokio::time::interval(power::FAST_EVERY);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = &mut power_rx => return,
                    _ = interval.tick() => {}
                }
                tokio::select! {
                    _ = &mut power_rx => return,
                    () = reader.round() => {}
                }
            }
        });
        let mut collector = Collector::new(cluster, config, shared);
        collector.lease_stale = lease_stale;
        let (shutdown, mut rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let mut interval = tokio::time::interval(TICK);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = &mut rx => return,
                    _ = interval.tick() => {}
                }
                tokio::select! {
                    _ = &mut rx => return,
                    () = collector.round() => {}
                }
            }
        });
        Self {
            shutdown,
            task,
            power: (power_stop, power_task),
        }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.power.0.send(());
        let _ = self.task.await;
        let _ = self.power.1.await;
    }
}

/// 바깥 명령: 처음 쓸 때 찾고, 없으면 [`SEARCH_EVERY`]마다 다시 찾는다.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Tool {
    Unsearched,
    Missing(Instant),
    At(PathBuf),
}

impl Tool {
    fn get(&mut self, name: &str, first: &[PathBuf]) -> Option<PathBuf> {
        let search = match self {
            Tool::Unsearched => true,
            Tool::Missing(at) => at.elapsed() >= SEARCH_EVERY,
            Tool::At(_) => false,
        };
        if search {
            *self = match command::find(name, first) {
                Some(bin) => Tool::At(bin),
                None => Tool::Missing(Instant::now()),
            };
        }
        match self {
            Tool::At(bin) => Some(bin.clone()),
            _ => None,
        }
    }
}

/// 원천 하나의 마지막 결과
#[derive(Debug, Clone)]
struct Slot {
    state: SourceState,
    readings: Vec<Reading>,
    read_at: Option<u64>,
}

impl Slot {
    fn new(kind: SourceKind, state: SourceStatus, error: Option<String>) -> Self {
        Self {
            state: SourceState {
                kind,
                state,
                error: error.map(|e| clip(e, MAX_REASON)),
            },
            readings: Vec::new(),
            read_at: None,
        }
    }

    fn ok(kind: SourceKind, readings: Vec<Reading>) -> Self {
        Self {
            readings,
            read_at: Some(unix_now()),
            ..Self::new(kind, SourceStatus::Ok, None)
        }
    }
}

/// 정정 오류 창의 점 하나
struct CeMark {
    at: Instant,
    total: u64,
    dimms: BTreeMap<String, u64>,
}

/// SMART 작업의 결과
type SmartOutcome = Result<Vec<(String, smart::Read)>, CommandError>;

/// IPMI 작업의 결과(센서, 이벤트 기록 — 차례가 아니었으면 None)
type IpmiOutcome = Result<(ipmi::Sensors, Option<Vec<ipmi::SelEntry>>), CommandError>;

struct Collector {
    cluster: Arc<Cluster>,
    config: HardwareConfig,
    shared: Arc<Shared>,
    slots: BTreeMap<SourceKind, Slot>,
    /// 원천마다 다음 차례(없으면 곧바로)
    due: BTreeMap<SourceKind, Instant>,
    next_sel: Option<Instant>,
    smartctl: Tool,
    ipmitool: Tool,
    smart_task: Option<JoinHandle<SmartOutcome>>,
    ipmi_task: Option<JoinHandle<IpmiOutcome>>,
    ce_window: VecDeque<CeMark>,
    memory: Option<MemoryErrors>,
    psu_redundancy: Option<Redundancy>,
    sel_last: Option<u64>,
    events: VecDeque<HardwareEvent>,
    baselines: smart::Baselines,
    last_write: Option<Instant>,
    /// 원천마다 마지막으로 로그에 남긴 (상태, 오류)
    logged: BTreeMap<SourceKind, (SourceStatus, Option<String>)>,
    /// 이 노드의 `NodeHardware` 설정(없으면 기본)
    settings: NodeHardwareSpec,
    /// 읽는 BMC(설정이 바뀌면 새로 — 세션·물러남이 처음부터)
    bmc: Option<bmc::BmcWatch>,
    /// 원천마다 본 디스크·팬 id(사라지면 `absent`로 남긴다)
    known: BTreeMap<SourceKind, BTreeMap<String, ComponentKind>>,
    /// 파일 원천마다 블로킹 읽기가 도는 중(멈춘 읽기 위에 새 읽기를 쌓지 않는다)
    file_busy: BTreeMap<SourceKind, Arc<AtomicBool>>,
    /// 이 노드의 HA 리스가 오래됐는지(없으면 늘 읽는다)
    lease_stale: Option<LeaseStale>,
}

/// 노드 에이전트가 멈추면 도는 ipmitool·smartctl 작업도 멈춘다(리뷰 2).
impl Drop for Collector {
    fn drop(&mut self) {
        if let Some(task) = self.ipmi_task.take() {
            task.abort();
        }
        if let Some(task) = self.smart_task.take() {
            task.abort();
        }
    }
}

/// 파일 원천 한 번의 결과
enum FileRead<T> {
    Done(T),
    /// [`FILE_TIMEOUT`] 안에 끝나지 않았다(읽기는 뒤에서 계속 돈다).
    TimedOut,
    /// 앞 읽기가 아직 끝나지 않아 새로 읽지 않았다.
    Busy,
}

impl<T> FileRead<T> {
    /// 읽지 못한 이유(`what` — `hwmon`·`md arrays`·`EDAC`)
    fn error(&self, what: &str) -> String {
        match self {
            FileRead::Busy => format!("an earlier read of {what} is still stuck"),
            _ => format!("reading {what} timed out"),
        }
    }
}

/// 이전에 있다가 이번 읽기에 없는 디스크·팬·PSU를 `warning`·`absent`로 남긴다(빠진 디스크·멈춰 사라진 팬·뽑은 PSU를 정상으로
/// 풀지 않는다 — 무시 목록에 넣거나 노드 에이전트를 다시 시작하면 사라진다). `known`은 이 원천에서 본 디스크·팬·PSU id다(본 적
/// 없는 빈 슬롯은 남기지 않는다 — 리뷰 2).
fn keep_absent(
    known: &mut BTreeMap<String, ComponentKind>,
    readings: &mut Vec<Reading>,
    source: SourceKind,
) {
    let present: BTreeSet<String> = readings.iter().map(|r| r.id.clone()).collect();
    for (id, kind) in known.iter() {
        if !present.contains(id) {
            readings.push(
                Reading::new(*kind, id.clone(), source)
                    .health(Health::Warning, Some("absent".into())),
            );
        }
    }
    for r in readings.iter() {
        if matches!(
            r.kind,
            ComponentKind::Disk | ComponentKind::Fan | ComponentKind::Psu
        ) {
            known.insert(r.id.clone(), r.kind);
        }
    }
}

/// 전원 공급 장치 이중화: BMC·IPMI가 알린 것(`reported`)과 PSU 수로 정한 것 — PSU가 2개 이상인데 `ok`(무시한 것은 `ok`)가
/// 하나 이하면 상실, 아니면 정상(경보 `hw_psu_redundancy_lost`의 규칙과 같다 — 셋 가운데 하나가 고장이면 아직 이중화다).
/// 어느 쪽이든 상실이면 상실이고, 알린 값이 `unknown`이거나 없으면 수로 정한 것이다.
fn psu_redundancy(
    reported: Option<Redundancy>,
    readings: &[Reading],
    ignore: &[String],
) -> Option<Redundancy> {
    let psus: Vec<Health> = readings
        .iter()
        .filter(|r| r.kind == ComponentKind::Psu)
        .map(|r| effective(r, ignore).0)
        .collect();
    let ok = psus.iter().filter(|h| **h == Health::Ok).count();
    let counted = (psus.len() >= 2).then_some(if ok <= 1 {
        Redundancy::Lost
    } else {
        Redundancy::Ok
    });
    if reported == Some(Redundancy::Lost) || counted == Some(Redundancy::Lost) {
        return Some(Redundancy::Lost);
    }
    reported
        .filter(|r| *r != Redundancy::Unknown)
        .or(counted)
        .or(reported)
}

impl Collector {
    fn new(cluster: Arc<Cluster>, config: HardwareConfig, shared: Arc<Shared>) -> Self {
        let baselines = std::fs::read(config.state_dir.join(BASELINE_FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self {
            cluster,
            config,
            shared,
            slots: BTreeMap::new(),
            due: BTreeMap::new(),
            next_sel: None,
            smartctl: Tool::Unsearched,
            ipmitool: Tool::Unsearched,
            smart_task: None,
            ipmi_task: None,
            ce_window: VecDeque::new(),
            memory: None,
            psu_redundancy: None,
            sel_last: None,
            events: VecDeque::new(),
            baselines,
            last_write: None,
            logged: BTreeMap::new(),
            settings: NodeHardwareSpec::default(),
            bmc: None,
            known: BTreeMap::new(),
            file_busy: BTreeMap::new(),
            lease_stale: None,
        }
    }

    /// `kind`의 차례면 다음 차례를 `every` 뒤로 잡고 참
    fn take_turn(&mut self, kind: SourceKind, every: Duration) -> bool {
        let now = Instant::now();
        if self.due.get(&kind).is_some_and(|at| now < *at) {
            return false;
        }
        self.due.insert(kind, now + every);
        true
    }

    /// 한 회차
    async fn round(&mut self) {
        self.load_settings();
        self.reap().await;
        if self.take_turn(SourceKind::Hwmon, TICK) {
            self.read_hwmon().await;
        }
        if self.take_turn(SourceKind::Mdraid, MD_EVERY) {
            self.read_md().await;
        }
        if self.take_turn(SourceKind::Edac, EDAC_EVERY) {
            self.read_edac().await;
        }
        // BMC가 있으면 호스트 안 IPMI는 읽지 않는다(같은 BMC — 같은 부품을 두 번 세지 않게).
        if self.bmc.is_none()
            && self.ipmi_task.is_none()
            && self.take_turn(SourceKind::Ipmi, IPMI_EVERY)
        {
            if self.settings.inband_ipmi {
                self.start_ipmi();
            } else {
                self.psu_redundancy = None;
                self.set(Slot::new(
                    SourceKind::Ipmi,
                    SourceStatus::Unavailable,
                    Some("turned off".into()),
                ));
            }
        }
        if self.smart_task.is_none() && self.take_turn(SourceKind::Smart, SMART_EVERY) {
            if self.settings.smart {
                self.start_smart();
            } else {
                self.set(Slot::new(
                    SourceKind::Smart,
                    SourceStatus::Unavailable,
                    Some("turned off".into()),
                ));
            }
        }
        self.step_bmc().await;
        self.publish();
        self.write().await;
    }

    fn set(&mut self, mut slot: Slot) {
        let kind = slot.state.kind;
        match slot.state.state {
            SourceStatus::Ok => {
                keep_absent(
                    self.known.entry(kind).or_default(),
                    &mut slot.readings,
                    kind,
                );
            }
            // 원천이 없어졌다(꺼 둠·장치 없음) — 사라진 것을 세지 않는다(멈춘 BMC처럼 지난 부품을 두면 그대로).
            SourceStatus::Unavailable if slot.readings.is_empty() => {
                self.known.remove(&kind);
            }
            SourceStatus::Unavailable => {}
            SourceStatus::Error => {}
        }
        let now = (slot.state.state, slot.state.error.clone());
        if self.logged.get(&kind) != Some(&now) {
            let source = kind.as_str();
            match (&now, self.logged.get(&kind)) {
                ((SourceStatus::Error, Some(e)), _) => {
                    tracing::warn!(source, error = %e, "cannot read the hardware");
                }
                ((SourceStatus::Ok, _), Some((SourceStatus::Error, _))) => {
                    tracing::info!(source, "reading the hardware again");
                }
                _ => tracing::debug!(source, state = ?now.0, "hardware source"),
            }
            self.logged.insert(kind, now);
        }
        self.slots.insert(kind, slot);
    }

    /// 파일 원천을 블로킹 스레드에서 [`FILE_TIMEOUT`] 안에 읽는다. 그 원천의 앞 읽기가 아직 돌면(멈춘 I2C 칩·NFS가 아닌
    /// sysfs라도 드라이버가 막힐 수 있다) 새로 띄우지 않는다 — 블로킹 스레드가 쌓이지 않게.
    async fn blocking<T: Send + 'static>(
        &mut self,
        kind: SourceKind,
        read: impl FnOnce(PathBuf) -> T + Send + 'static,
    ) -> FileRead<T> {
        let busy = self.file_busy.entry(kind).or_default().clone();
        if busy.swap(true, Ordering::AcqRel) {
            return FileRead::Busy;
        }
        let sys = self.config.sys();
        let task = tokio::task::spawn_blocking(move || {
            let v = read(sys);
            busy.store(false, Ordering::Release);
            v
        });
        match tokio::time::timeout(FILE_TIMEOUT, task).await {
            Ok(Ok(v)) => FileRead::Done(v),
            Ok(Err(_)) => {
                // 읽기가 멈추지 않고 끝났다(패닉) — 다음 회차에 다시 읽는다.
                self.file_busy.remove(&kind);
                FileRead::TimedOut
            }
            Err(_) => FileRead::TimedOut,
        }
    }

    async fn read_hwmon(&mut self) {
        let hw = match self
            .blocking(SourceKind::Hwmon, |sys| sysfs::read_hwmon(&sys))
            .await
        {
            FileRead::Done(hw) => hw,
            failed => {
                *self.shared.temp_max_c.lock().unwrap() = None;
                self.set(Slot::new(
                    SourceKind::Hwmon,
                    SourceStatus::Error,
                    Some(failed.error("hwmon")),
                ));
                return;
            }
        };
        *self.shared.temp_max_c.lock().unwrap() = hw.temp_max_c;
        self.set(if hw.found {
            Slot::ok(SourceKind::Hwmon, hw.readings)
        } else {
            Slot::new(SourceKind::Hwmon, SourceStatus::Unavailable, None)
        });
    }

    async fn read_md(&mut self) {
        let arrays = match self
            .blocking(SourceKind::Mdraid, |sys| sysfs::read_md(&sys))
            .await
        {
            FileRead::Done(arrays) => arrays,
            failed => {
                self.set(Slot::new(
                    SourceKind::Mdraid,
                    SourceStatus::Error,
                    Some(failed.error("md arrays")),
                ));
                return;
            }
        };
        if arrays.is_empty() {
            self.set(Slot::new(
                SourceKind::Mdraid,
                SourceStatus::Unavailable,
                None,
            ));
            return;
        }
        let readings = arrays
            .iter()
            .map(|md| {
                let (health, reason) = sysfs::md_health(md);
                Reading::new(ComponentKind::Raid, md.name.clone(), SourceKind::Mdraid)
                    .health(health, reason)
            })
            .collect();
        self.set(Slot::ok(SourceKind::Mdraid, readings));
    }

    async fn read_edac(&mut self) {
        let edac = match self
            .blocking(SourceKind::Edac, |sys| sysfs::read_edac(&sys))
            .await
        {
            FileRead::Done(edac) => edac,
            failed => {
                self.set(Slot::new(
                    SourceKind::Edac,
                    SourceStatus::Error,
                    Some(failed.error("EDAC")),
                ));
                return;
            }
        };
        let Some(edac) = edac else {
            self.memory = None;
            self.set(Slot::new(SourceKind::Edac, SourceStatus::Unavailable, None));
            return;
        };
        let now = Instant::now();
        self.ce_window.push_back(CeMark {
            at: now,
            total: edac.ce_total,
            dimms: edac.dimms.iter().map(|d| (d.id.clone(), d.ce)).collect(),
        });
        // 창의 첫 점은 한 시간 전에 가장 가까운(넘지 않는) 점이다.
        while self.ce_window.len() > 1 && now.duration_since(self.ce_window[1].at) >= CE_WINDOW {
            self.ce_window.pop_front();
        }
        let first = &self.ce_window[0];
        self.memory = Some(MemoryErrors {
            corrected_total: edac.ce_total,
            uncorrected_total: edac.ue_total,
            corrected_1h: edac.ce_total.saturating_sub(first.total),
        });
        let readings = edac
            .dimms
            .iter()
            .map(|d| {
                let was = first.dimms.get(&d.id).copied().unwrap_or(d.ce);
                let (health, reason) = sysfs::dimm_health(d.ue, d.ce.saturating_sub(was));
                Reading::new(ComponentKind::Memory, d.id.clone(), SourceKind::Edac)
                    .health(health, reason)
            })
            .collect();
        self.set(Slot::ok(SourceKind::Edac, readings));
    }

    fn start_ipmi(&mut self) {
        if !self.config.has_ipmi_device() {
            self.psu_redundancy = None;
            self.set(Slot::new(SourceKind::Ipmi, SourceStatus::Unavailable, None));
            return;
        }
        let Some(bin) = self.ipmitool.get("ipmitool", &self.config.path) else {
            self.psu_redundancy = None;
            self.set(Slot::new(
                SourceKind::Ipmi,
                SourceStatus::Unavailable,
                Some("ipmitool not found: install ipmitool".into()),
            ));
            return;
        };
        let now = Instant::now();
        let sel = self.next_sel.is_none_or(|at| now >= at);
        if sel {
            self.next_sel = Some(now + SEL_EVERY);
        }
        self.ipmi_task = Some(tokio::spawn(async move {
            let out = command::run(&bin, &ipmi::sdr_args(), &[], IPMI_TIMEOUT).await?;
            if out.code != Some(0) {
                return Err(CommandError::Failed(format!(
                    "ipmitool sdr failed (exit {})",
                    out.code.unwrap_or(-1)
                )));
            }
            let sensors = ipmi::parse_sdr(&out.stdout, SourceKind::Ipmi);
            // 이벤트 기록을 읽지 못해도 센서는 쓴다.
            let entries = if sel {
                match command::run(&bin, &ipmi::sel_args(), &[], IPMI_TIMEOUT).await {
                    Ok(out) if out.code == Some(0) => Some(ipmi::parse_sel(&out.stdout)),
                    _ => None,
                }
            } else {
                None
            };
            Ok((sensors, entries))
        }));
    }

    fn start_smart(&mut self) {
        let Some(bin) = self.smartctl.get("smartctl", &self.config.path) else {
            self.set(Slot::new(
                SourceKind::Smart,
                SourceStatus::Unavailable,
                Some("smartctl not found: install smartmontools".into()),
            ));
            return;
        };
        self.smart_task = Some(tokio::spawn(async move {
            let out = command::run(&bin, &smart::scan_args(), &[], SMART_TIMEOUT).await?;
            let devices = smart::parse_scan(&out.stdout).map_err(CommandError::Failed)?;
            let mut reads = Vec::new();
            // 한 번에 디스크 하나
            for device in devices {
                let read = match command::run(&bin, &device.args(), &[], SMART_TIMEOUT).await {
                    Ok(out) => smart::parse_disk(&out.stdout, out.code),
                    Err(CommandError::Failed(e)) => smart::Read::Unsupported(e),
                    Err(CommandError::NotFound) => return Err(CommandError::NotFound),
                };
                reads.push((device.id(), read));
            }
            Ok(reads)
        }));
    }

    /// 끝난 명령 작업의 결과를 받는다.
    async fn reap(&mut self) {
        if self.ipmi_task.as_ref().is_some_and(JoinHandle::is_finished)
            && let Some(task) = self.ipmi_task.take()
        {
            let outcome = task
                .await
                .unwrap_or_else(|e| Err(CommandError::Failed(format!("ipmitool task: {e}"))));
            self.take_ipmi(outcome);
        }
        if self
            .smart_task
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
            && let Some(task) = self.smart_task.take()
        {
            let outcome = task
                .await
                .unwrap_or_else(|e| Err(CommandError::Failed(format!("smartctl task: {e}"))));
            self.take_smart(outcome);
        }
    }

    fn take_ipmi(&mut self, outcome: IpmiOutcome) {
        // BMC가 맡은 뒤에 끝난 호스트 안 읽기는 버린다(리뷰 2 — 다시 읽지 않으므로 영원히 남는다).
        if self.bmc.is_some() {
            return;
        }
        match outcome {
            Ok((sensors, entries)) => {
                self.psu_redundancy = sensors.psu_redundancy;
                self.shared.power.lock().unwrap().inband_sdr =
                    ipmi::sdr_watts(&sensors.readings).map(|w| (w, Instant::now()));
                if let Some(entries) = entries {
                    let (last, fresh) = ipmi::new_entries(&entries, self.sel_last);
                    self.sel_last = last;
                    for e in fresh.into_iter().filter(|e| e.level >= Health::Warning) {
                        self.events.push_front(HardwareEvent {
                            at: unix_now(),
                            level: e.level,
                            source: SourceKind::Ipmi,
                            text: clip(e.text, MAX_REASON),
                        });
                    }
                    self.events.truncate(MAX_EVENTS);
                }
                self.set(Slot::ok(SourceKind::Ipmi, sensors.readings));
            }
            Err(CommandError::NotFound) => {
                self.ipmitool = Tool::Missing(Instant::now());
                self.psu_redundancy = None;
                self.set(Slot::new(
                    SourceKind::Ipmi,
                    SourceStatus::Unavailable,
                    Some("ipmitool not found: install ipmitool".into()),
                ));
            }
            Err(CommandError::Failed(e)) => {
                self.psu_redundancy = None;
                self.set(Slot::new(SourceKind::Ipmi, SourceStatus::Error, Some(e)));
            }
        }
    }

    fn take_smart(&mut self, outcome: SmartOutcome) {
        let reads = match outcome {
            Ok(reads) => reads,
            Err(CommandError::NotFound) => {
                self.smartctl = Tool::Missing(Instant::now());
                self.set(Slot::new(
                    SourceKind::Smart,
                    SourceStatus::Unavailable,
                    Some("smartctl not found: install smartmontools".into()),
                ));
                return;
            }
            Err(CommandError::Failed(e)) => {
                self.set(Slot::new(SourceKind::Smart, SourceStatus::Error, Some(e)));
                return;
            }
        };
        if reads.is_empty() {
            self.set(Slot::new(
                SourceKind::Smart,
                SourceStatus::Unavailable,
                None,
            ));
            return;
        }
        let previous: BTreeMap<String, Reading> = self
            .slots
            .get(&SourceKind::Smart)
            .map(|s| {
                s.readings
                    .iter()
                    .map(|r| (r.id.clone(), r.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let mut remembered = false;
        let readings = reads
            .into_iter()
            .map(|(id, read)| match read {
                smart::Read::Standby => previous.get(&id).cloned().unwrap_or_else(|| {
                    Reading::new(ComponentKind::Disk, id, SourceKind::Smart)
                        .health(Health::Unknown, Some("in standby, not read yet".into()))
                }),
                smart::Read::Unsupported(why) => {
                    Reading::new(ComponentKind::Disk, id, SourceKind::Smart)
                        .health(Health::Unknown, Some(why))
                }
                smart::Read::Detail(detail, key) => {
                    // 기준은 시리얼·WWN으로 잇는다(장치 이름이 바뀌어도). 옛 파일의 장치 이름 열쇠는 옮긴다.
                    let key = key.unwrap_or_else(|| id.clone());
                    if !self.baselines.contains_key(&key)
                        && key != id
                        && let Some(old) = self.baselines.remove(&id)
                    {
                        self.baselines.insert(key.clone(), old);
                        remembered = true;
                    }
                    let base = *self.baselines.entry(key).or_insert_with(|| {
                        remembered = true;
                        smart::Baseline::of(&detail)
                    });
                    let (health, reason) = smart::judge(&detail, &base);
                    let mut r = Reading::new(ComponentKind::Disk, id, SourceKind::Smart)
                        .health(health, reason);
                    if let Some(t) = detail.temperature_c {
                        r = r.value(t, Unit::Celsius);
                    }
                    r.smart = Some(detail);
                    r
                }
            })
            .collect();
        if remembered {
            self.save_baselines();
        }
        self.set(Slot::ok(SourceKind::Smart, readings));
    }

    fn save_baselines(&self) {
        let dir = &self.config.state_dir;
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(dir)?;
            let tmp = dir.join(format!("{BASELINE_FILE}.tmp"));
            std::fs::write(&tmp, serde_json::to_vec_pretty(&self.baselines)?)?;
            std::fs::rename(tmp, dir.join(BASELINE_FILE))
        };
        if let Err(e) = write() {
            tracing::warn!(error = %e, "cannot remember the SMART baselines");
        }
    }

    /// 지금 값 캐시를 고친다.
    fn publish(&self) {
        let ignore = self.ignore();
        let mut readings: Vec<Reading> = self
            .slots
            .values()
            .flat_map(|s| s.readings.iter())
            .map(|r| {
                let (health, reason) = effective(r, &ignore);
                Reading {
                    health,
                    reason,
                    ..r.clone()
                }
            })
            .collect();
        readings.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.id.cmp(&b.id)));
        *self.shared.live.lock().unwrap() = HardwareLive {
            at: unix_now(),
            sources: self
                .slots
                .values()
                .map(|s| SourceLive {
                    state: s.state.clone(),
                    read_at: s.read_at,
                })
                .collect(),
            readings,
            events: self.events.iter().cloned().collect(),
            power: None,
        };
    }

    /// 무시할 부품 id(`NodeHardware.ignore`)
    fn ignore(&self) -> Vec<String> {
        self.settings.ignore.clone()
    }

    /// 설정을 읽고 BMC가 바뀌었으면 읽기를 새로 한다.
    fn load_settings(&mut self) {
        let me = self.cluster.id().0;
        let (bmc, settings) = configured_bmc(&self.cluster, me);
        if settings.smart != self.settings.smart {
            self.due.remove(&SourceKind::Smart);
        }
        if settings.inband_ipmi != self.settings.inband_ipmi {
            self.due.remove(&SourceKind::Ipmi);
        }
        {
            // 전력(계획 93-1): 설정과 호스트 안 IPMI 허락(BMC가 있으면 BMC가 맡는다), BMC가 없으면 BMC 원천을 지운다.
            let mut cache = self.shared.power.lock().unwrap();
            cache.config = settings.power.clone().unwrap_or_default();
            cache.inband = settings.inband_ipmi && settings.bmc.is_none();
            if settings.bmc.is_none() {
                cache.clear(PowerSource::BmcRedfish);
                cache.clear(PowerSource::BmcIpmi);
            }
        }
        self.settings = settings;
        let wanted = match bmc {
            Ok(b) => Some(b),
            Err(problem) => {
                if self.bmc.take().is_some() {
                    self.after_bmc();
                }
                match problem {
                    Some(e) => {
                        self.set(Slot::new(SourceKind::Redfish, SourceStatus::Error, Some(e)))
                    }
                    None => {
                        self.slots.remove(&SourceKind::Redfish);
                        self.logged.remove(&SourceKind::Redfish);
                    }
                }
                None
            }
        };
        let Some(wanted) = wanted else {
            return;
        };
        if self.bmc.as_ref().is_some_and(|b| b.target == wanted) {
            return;
        }
        // 옛 BMC의 도는 읽기는 버릴 때 취소된다(`BmcWatch`의 `Drop`).
        let had = self.bmc.take().is_some();
        match bmc::BmcWatch::new(wanted, &self.config.path, self.shared.bmc_lock.clone()) {
            Ok(w) => {
                if self.reads_with_fence_account() {
                    tracing::warn!(
                        "hardware watch reads the BMC with the power fencing account (from_fence); a read-only BMC account is safer"
                    );
                }
                // 호스트 안 IPMI의 결과는 버린다(BMC가 맡는다). 도는 ipmitool도 멈춘다(리뷰 2 — 늦게 끝난 결과가 다시
                // 들어와 다시 읽히지 않는 채 남지 않게).
                if let Some(task) = self.ipmi_task.take() {
                    task.abort();
                }
                self.slots.remove(&SourceKind::Ipmi);
                self.slots.remove(&SourceKind::Redfish);
                self.known.remove(&SourceKind::Ipmi);
                self.known.remove(&SourceKind::Redfish);
                self.psu_redundancy = None;
                self.bmc = Some(w);
            }
            Err(e) => {
                if had {
                    self.after_bmc();
                }
                self.set(Slot::new(SourceKind::Redfish, SourceStatus::Error, Some(e)));
            }
        }
    }

    /// BMC 설정이 `from_fence`다(펜싱 계정으로 읽는다).
    fn reads_with_fence_account(&self) -> bool {
        matches!(self.settings.bmc, Some(BmcConfig::FromFence))
    }

    /// BMC를 그만 읽는다(호스트 안 IPMI가 다시 맡는다).
    fn after_bmc(&mut self) {
        self.slots.remove(&SourceKind::Redfish);
        self.slots.remove(&SourceKind::Ipmi);
        self.known.remove(&SourceKind::Redfish);
        self.known.remove(&SourceKind::Ipmi);
        self.due.remove(&SourceKind::Ipmi);
        self.psu_redundancy = None;
    }

    /// BMC 읽기를 한 걸음 진행하고 결과를 원천 칸에 옮긴다.
    async fn step_bmc(&mut self) {
        let stale = self.lease_stale.as_ref().is_some_and(|f| f());
        let from_fence = self.reads_with_fence_account();
        let Some(watch) = self.bmc.as_mut() else {
            return;
        };
        let kind = match watch.kind {
            orbivisor_types::hardware::BmcKind::Redfish => SourceKind::Redfish,
            orbivisor_types::hardware::BmcKind::Ipmi => SourceKind::Ipmi,
        };
        if stale {
            // 클러스터와 끊겼다 — 이웃이 이 노드를 펜싱하려 BMC를 쓸 수 있으니 묻지 않는다(지난 부품은 둔다).
            watch.pause();
            let readings = watch.readings.clone();
            let read_at = watch.read_at;
            let mut slot = Slot {
                readings,
                ..Slot::new(
                    kind,
                    SourceStatus::Unavailable,
                    Some(LEASE_STALE_NOTE.into()),
                )
            };
            slot.read_at = read_at;
            self.set(slot);
            return;
        }
        let events = watch.step().await;
        {
            // 노드 전체 전력(계획 93-1) — 회차의 때 그대로(오래되면 다음 원천으로)
            let source = match watch.kind {
                orbivisor_types::hardware::BmcKind::Redfish => PowerSource::BmcRedfish,
                orbivisor_types::hardware::BmcKind::Ipmi => PowerSource::BmcIpmi,
            };
            let mut cache = self.shared.power.lock().unwrap();
            cache.set_at(
                source,
                watch.power(),
                watch.power_error().map(str::to_string),
            );
        }
        let partial = watch.partial.clone();
        let state = watch.state();
        let readings = watch.readings.clone();
        let read_once = watch.read_once;
        let watch_read_at = watch.read_at;
        self.psu_redundancy = watch.psu_redundancy;
        for (level, text) in events {
            self.events.push_front(HardwareEvent {
                at: unix_now(),
                level,
                source: kind,
                text: clip(text, MAX_REASON),
            });
        }
        self.events.truncate(MAX_EVENTS);
        let slot = if !state.reachable {
            Slot {
                readings,
                ..Slot::new(kind, SourceStatus::Error, state.error.clone())
            }
        } else if read_once {
            // 롤업은 읽었다 — 상세·기록의 실패, `from_fence`면 펜싱 계정으로 읽는다는 것을 원천 칸에 적는다.
            let note = partial.or_else(|| from_fence.then(|| FROM_FENCE_NOTE.to_string()));
            let mut slot = Slot::ok(kind, readings);
            slot.state.error = note.map(|n| clip(n, MAX_REASON));
            slot
        } else {
            // 아직 한 번도 읽지 않았다(첫 읽기가 도는 중이거나 물러나는 중).
            Slot::new(kind, SourceStatus::Unavailable, state.error.clone())
        };
        let mut slot = slot;
        slot.read_at = watch_read_at;
        self.set(slot);
    }

    fn summary(&self) -> HardwareStatus {
        let readings: Vec<Reading> = self
            .slots
            .values()
            .flat_map(|s| s.readings.iter().cloned())
            .collect();
        let ignore = self.ignore();
        summarize(Collected {
            sources: self.slots.values().map(|s| s.state.clone()).collect(),
            readings: &readings,
            ignore: &ignore,
            psu_redundancy: psu_redundancy(self.psu_redundancy, &readings, &ignore),
            memory: self.memory,
            bmc: self.bmc.as_ref().map(bmc::BmcWatch::state),
            last_event: self.events.front().cloned(),
        })
    }

    /// 요약이 바뀌었으면 노드 상태에 쓴다(모든 노드가 `hardware-health`를 알 때만). 전력 요약은 `power-metrics`.
    async fn write(&mut self) {
        let me = self.cluster.id().0;
        let (stored, stored_power) = match self.cluster.get::<NodeSpec>(me) {
            Ok(Some(node)) => (node.status.hardware, node.status.power),
            _ => return,
        };
        self.write_power(stored_power.as_ref()).await;
        if !ready(&self.cluster, me, HARDWARE_HEALTH) {
            return;
        }
        let summary = self.summary();
        let memory_due = self
            .last_write
            .is_none_or(|at| at.elapsed() >= MEMORY_WRITE_EVERY);
        if write_decision(stored.as_ref(), &summary, memory_due) != Write::Now {
            return;
        }
        let written = bootstrap::update_node_status(&self.cluster, |status| {
            if status.hardware.as_ref() == Some(&summary) {
                return false;
            }
            status.hardware = Some(summary.clone());
            true
        })
        .await;
        match written {
            Ok(()) => self.last_write = Some(Instant::now()),
            Err(e) => tracing::warn!(
                error = format!("{e:#}"),
                "cannot record the hardware status"
            ),
        }
    }
}

/// 이 노드 말고 `feature`를 모르는 노드가 없다.
pub(crate) fn ready(cluster: &Cluster, me: uuid::Uuid, feature: &str) -> bool {
    match orbivisor_api::cluster::missing_feature(cluster, feature) {
        Ok(old) => {
            let my_name = cluster
                .get::<NodeSpec>(me)
                .ok()
                .flatten()
                .map(|n| n.name)
                .unwrap_or_default();
            old.iter().all(|n| *n == my_name)
        }
        Err(_) => false,
    }
}

impl Collector {
    /// 전력 요약(원천·유휴·WoL)이 바뀌었으면 노드 상태에 쓴다(계획 93-1 — 모든 노드가 `power-metrics`를 알 때만, 유휴는 5 %
    /// 넘게 바뀔 때만).
    async fn write_power(&mut self, stored: Option<&orbivisor_types::power::NodePowerInfo>) {
        let me = self.cluster.id().0;
        let info = self.shared.power.lock().unwrap().info();
        if !power::changed(stored, &info) || !ready(&self.cluster, me, POWER_METRICS) {
            return;
        }
        let written = bootstrap::update_node_status(&self.cluster, |status| {
            if status.power.as_ref() == Some(&info) {
                return false;
            }
            status.power = Some(info.clone());
            true
        })
        .await;
        if let Err(e) = written {
            tracing::warn!(error = format!("{e:#}"), "cannot record the power summary");
        }
    }
}

pub(super) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use orbivisor_cluster::types::NodeId;
    use orbivisor_types::hardware::Redundancy;
    use orbivisor_types::node::Node;
    use orbivisor_types::resource::Resource;

    use super::*;
    use crate::bootstrap::tests::single_node;

    fn write(root: &Path, rel: &str, value: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, value).unwrap();
    }

    fn script(path: &Path, body: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    struct Setup {
        _dir: tempfile::TempDir,
        root: PathBuf,
        cluster: Arc<Cluster>,
        node: uuid::Uuid,
        collector: Collector,
    }

    /// 한 노드 클러스터(이 노드는 `features`를 알림)와 빈 가짜 뿌리. 명령 디렉터리 `root/bin`을 먼저 찾는다.
    async fn setup(features: &[&str]) -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, NodeId(node)) = single_node(&dir.path().join("cluster")).await;
        let cluster = Arc::new(cluster);
        let mut me: Node = Resource::new(
            "n1",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "h:8006".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        me.id = node;
        me.status.features = features.iter().map(|f| f.to_string()).collect();
        cluster.create(&me).await.unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir_all(root.join("sys")).unwrap();
        let config = HardwareConfig {
            root: root.clone(),
            path: vec![root.join("bin")],
            state_dir: dir.path().join("state"),
        };
        let collector = Collector::new(cluster.clone(), config, Arc::new(Shared::default()));
        Setup {
            _dir: dir,
            root,
            cluster,
            node,
            collector,
        }
    }

    impl Setup {
        /// 모든 원천을 지금 다시 읽고 명령 작업이 끝날 때까지 기다린 뒤 한 회차 더(결과를 받아 쓴다).
        async fn settle(&mut self) {
            let c = &mut self.collector;
            c.due.clear();
            c.round().await;
            while c.ipmi_task.as_ref().is_some_and(|t| !t.is_finished())
                || c.smart_task.as_ref().is_some_and(|t| !t.is_finished())
                || c.bmc.as_ref().is_some_and(bmc::BmcWatch::busy)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            c.round().await;
        }

        fn stored(&self) -> (u64, Option<HardwareStatus>) {
            let me = self.cluster.get::<NodeSpec>(self.node).unwrap().unwrap();
            (me.revision, me.status.hardware)
        }

        /// 가짜 hwmon(코어 온도·팬 둘)·EDAC·md·IPMI 장치와 가짜 `ipmitool`·`smartctl`
        fn full_host(&self) {
            let r = &self.root;
            write(r, "sys/class/hwmon/hwmon0/name", "coretemp\n");
            write(r, "sys/class/hwmon/hwmon0/temp1_label", "Package id 0\n");
            write(r, "sys/class/hwmon/hwmon0/temp1_input", "45000\n");
            write(r, "sys/class/hwmon/hwmon0/temp1_crit", "100000\n");
            write(r, "sys/class/hwmon/hwmon1/name", "nct6775\n");
            write(r, "sys/class/hwmon/hwmon1/fan1_input", "1500\n");
            write(r, "sys/class/hwmon/hwmon1/fan2_input", "1400\n");
            write(r, "sys/devices/system/edac/mc/mc0/ce_count", "0\n");
            write(r, "sys/devices/system/edac/mc/mc0/ue_count", "0\n");
            write(
                r,
                "sys/devices/system/edac/mc/mc0/dimm0/dimm_label",
                "DIMM_A1\n",
            );
            write(
                r,
                "sys/devices/system/edac/mc/mc0/dimm0/dimm_ce_count",
                "0\n",
            );
            write(
                r,
                "sys/devices/system/edac/mc/mc0/dimm0/dimm_ue_count",
                "0\n",
            );
            write(r, "sys/block/md0/md/array_state", "clean\n");
            write(r, "sys/block/md0/md/degraded", "0\n");
            write(r, "sys/block/md0/md/raid_disks", "2\n");
            write(r, "dev/ipmi0", "");
            write(
                r,
                "data/sdr.txt",
                "PS1 Status | 63h | ok | 10.1 | Presence detected\n\
                 PS2 Status | 64h | ok | 10.2 | Presence detected\n\
                 PS Redundancy | 77h | ok | 7.1 | Fully Redundant\n",
            );
            write(
                r,
                "data/sel.txt",
                "   1 | 05/20/2025 | 10:00:01 | Power Supply PS2 | Failure detected | Asserted\n",
            );
            write(
                r,
                "data/scan.json",
                r#"{"devices":[{"name":"/dev/sda","type":"sat"}]}"#,
            );
            write(
                r,
                "data/sda.json",
                r#"{"smart_status":{"passed":true},"device":{"protocol":"ATA"},"temperature":{"current":30},
                "ata_smart_attributes":{"table":[{"id":5,"raw":{"value":0}}]}}"#,
            );
            let data = r.join("data");
            script(
                &r.join("bin/ipmitool"),
                &format!(
                    "#!/bin/sh\ncase \"$1\" in sdr) cat {d}/sdr.txt;; sel) cat {d}/sel.txt;; esac\n",
                    d = data.display()
                ),
            );
            script(
                &r.join("bin/smartctl"),
                &format!(
                    "#!/bin/sh\nfor a; do last=$a; done\nif [ \"$1\" = --scan-open ]; then cat {d}/scan.json; else cat {d}/$(basename $last).json; fi\n",
                    d = data.display()
                ),
            );
        }
    }

    /// 가짜 하드웨어를 모두 읽어 요약을 쓴다. 값만 바뀌면 다시 쓰지 않고, 단계가 바뀌면 곧바로, 메모리 오류 수만 바뀌면
    /// 1분이 지나야 쓴다.
    #[tokio::test]
    async fn writes_the_summary_only_when_it_changes() {
        let mut s = setup(&[HARDWARE_HEALTH]).await;
        s.full_host();
        s.settle().await;
        let (rev, hw) = s.stored();
        let hw = hw.expect("written");
        assert_eq!(hw.overall, Health::Ok, "{hw:?}");
        let kinds: Vec<(SourceKind, SourceStatus)> =
            hw.sources.iter().map(|s| (s.kind, s.state)).collect();
        assert_eq!(
            kinds,
            [
                (SourceKind::Hwmon, SourceStatus::Ok),
                (SourceKind::Edac, SourceStatus::Ok),
                (SourceKind::Smart, SourceStatus::Ok),
                (SourceKind::Mdraid, SourceStatus::Ok),
                (SourceKind::Ipmi, SourceStatus::Ok),
            ]
        );
        assert_eq!(hw.psu_redundancy, Some(Redundancy::Ok));
        assert_eq!(hw.components.len(), 8, "{:?}", hw.components);
        // 처음 읽은 이벤트 기록의 지난 항목은 알리지 않는다.
        assert_eq!(hw.last_event, None);
        assert_eq!(s.collector.shared.temp_max_c(), Some(45.0));
        let live = LiveSource {
            shared: s.collector.shared.clone(),
            cluster: s.cluster.clone(),
            path: Vec::new(),
        };
        let live = orbivisor_peer::HardwareSource::live(&live).await.unwrap();
        let disk = live.readings.iter().find(|r| r.id == "sda").unwrap();
        assert_eq!(disk.value, Some(30.0));
        assert!(disk.smart.is_some());

        // 온도 값만 바뀜 — 쓰지 않는다.
        write(&s.root, "sys/class/hwmon/hwmon0/temp1_input", "60000\n");
        s.settle().await;
        assert_eq!(s.stored().0, rev);
        assert_eq!(s.collector.shared.temp_max_c(), Some(60.0));

        // 정정 오류만 늘어남 — 1분 안이라 나중에, 1분이 지나면 쓴다. DIMM은 주의가 되므로 단계 변화로 곧바로 쓴다 —
        // 오류 수만 바뀌는 것을 보려고 DIMM 수는 그대로 둔다.
        write(&s.root, "sys/devices/system/edac/mc/mc0/ce_count", "5\n");
        s.settle().await;
        assert_eq!(s.stored().0, rev, "only the error count changed");
        s.collector.last_write = Some(Instant::now() - MEMORY_WRITE_EVERY);
        s.settle().await;
        let (rev2, hw) = s.stored();
        assert!(rev2 > rev);
        assert_eq!(hw.unwrap().memory.unwrap().corrected_1h, 5);

        // PSU2 고장·이중화 상실·팬 알람 — 곧바로 쓴다.
        write(
            &s.root,
            "data/sdr.txt",
            "PS1 Status | 63h | ok | 10.1 | Presence detected\n\
             PS2 Status | 64h | ok | 10.2 | Presence detected, Power Supply AC lost\n\
             PS Redundancy | 77h | ok | 7.1 | Redundancy Lost\n",
        );
        write(&s.root, "sys/class/hwmon/hwmon1/fan2_alarm", "1\n");
        write(
            &s.root,
            "data/sel.txt",
            "   1 | 05/20/2025 | 10:00:01 | Power Supply PS2 | Failure detected | Asserted\n   2 | 05/20/2025 | 10:05:01 | Power Supply PS2 | Power Supply AC lost | Asserted\n",
        );
        s.collector.next_sel = None;
        s.settle().await;
        let (rev3, hw) = s.stored();
        assert!(rev3 > rev2);
        let hw = hw.unwrap();
        assert_eq!(hw.overall, Health::Critical);
        assert_eq!(hw.psu_redundancy, Some(Redundancy::Lost));
        let bad: Vec<&str> = hw
            .components
            .iter()
            .filter(|c| c.health == Health::Critical)
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(bad, ["PS2 Status", "nct6775 fan2"]);
        let event = hw.last_event.unwrap();
        assert_eq!(event.level, Health::Critical);
        assert!(event.text.contains("AC lost"), "{}", event.text);

        // 같은 상태로 다시 읽음 — 쓰지 않는다.
        s.settle().await;
        assert_eq!(s.stored().0, rev3);
    }

    /// 원천이 하나도 없는 노드(실험실 VM·명령 없음): 모두 "없음"(오류 아님), 전체는 모름. SMART 기준은 처음 본 값이다.
    #[tokio::test]
    async fn a_bare_host_has_no_sources_and_no_errors() {
        let mut s = setup(&[HARDWARE_HEALTH]).await;
        s.collector.config.path = Vec::new();
        s.collector.smartctl = Tool::Missing(Instant::now());
        s.settle().await;
        let hw = s.stored().1.unwrap();
        assert_eq!(hw.overall, Health::Unknown);
        assert!(hw.components.is_empty());
        assert!(
            hw.sources
                .iter()
                .all(|s| s.state == SourceStatus::Unavailable),
            "{:?}",
            hw.sources
        );
        assert_eq!(s.collector.shared.temp_max_c(), None);
    }

    /// 옛 노드가 남은 클러스터에는 쓰지 않는다.
    #[tokio::test]
    async fn nothing_is_written_until_every_node_knows_hardware_health() {
        let mut s = setup(&[HARDWARE_HEALTH]).await;
        let mut old: Node = Resource::new(
            "old",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "o:8006".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        old.id = uuid::Uuid::now_v7();
        s.cluster.create(&old).await.unwrap();
        s.full_host();
        s.settle().await;
        assert_eq!(s.stored().1, None);
        // 지금 값은 그래도 읽는다.
        assert!(!s.collector.shared.live.lock().unwrap().readings.is_empty());
    }

    /// 재할당 섹터는 처음 본 값이 기준이고(파일에 기억), 늘어나면 주의다.
    #[tokio::test]
    async fn smart_sectors_warn_when_they_grow_past_the_remembered_value() {
        let mut s = setup(&[HARDWARE_HEALTH]).await;
        s.full_host();
        write(
            &s.root,
            "data/sda.json",
            r#"{"smart_status":{"passed":true},"ata_smart_attributes":{"table":[{"id":5,"raw":{"value":3}}]}}"#,
        );
        s.settle().await;
        let disk = |s: &Setup| {
            s.stored()
                .1
                .unwrap()
                .components
                .into_iter()
                .find(|c| c.id == "sda")
                .unwrap()
        };
        assert_eq!(disk(&s).health, Health::Ok);
        // 이번엔 시리얼이 보인다 — 장치 이름 열쇠의 기준을 시리얼 열쇠로 옮겨 잇는다(이름이 바뀌어도 같은 디스크).
        write(
            &s.root,
            "data/sda.json",
            r#"{"serial_number":"S1","smart_status":{"passed":true},"ata_smart_attributes":{"table":[{"id":5,"raw":{"value":7}}]}}"#,
        );
        // 다시 시작한 수집기도 기준을 안다.
        s.collector = Collector::new(
            s.cluster.clone(),
            s.collector.config.clone(),
            s.collector.shared.clone(),
        );
        s.settle().await;
        let d = disk(&s);
        assert_eq!(d.health, Health::Warning);
        assert_eq!(d.reason.as_deref(), Some("reallocated sectors grew"));
        let file =
            std::fs::read_to_string(s.collector.config.state_dir.join(BASELINE_FILE)).unwrap();
        assert!(
            file.contains("serial S1") && !file.contains("\"sda\""),
            "{file}"
        );
    }

    /// 사라진 디스크·팬은 `warning`·`absent`로 남고, 처음부터 없던 것은 부품이 아니다.
    #[test]
    fn vanished_disks_and_fans_stay_as_absent() {
        let mut known = BTreeMap::new();
        let mut first = vec![
            Reading::new(ComponentKind::Disk, "sda", SourceKind::Smart),
            Reading::new(ComponentKind::Temperature, "t", SourceKind::Smart),
        ];
        keep_absent(&mut known, &mut first, SourceKind::Smart);
        assert_eq!(first.len(), 2);
        let mut next = vec![];
        keep_absent(&mut known, &mut next, SourceKind::Smart);
        assert_eq!(next.len(), 1);
        assert_eq!(
            (
                next[0].id.as_str(),
                next[0].health,
                next[0].reason.as_deref()
            ),
            ("sda", Health::Warning, Some("absent"))
        );
        // 다시 보이면 그 읽기 그대로
        let mut back = vec![Reading::new(ComponentKind::Disk, "sda", SourceKind::Smart)];
        keep_absent(&mut known, &mut back, SourceKind::Smart);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].health, Health::Ok);
        // 리뷰 2: 본 PSU가 빠지면 `absent`, 본 적 없는 빈 슬롯은 없다(Redfish가 빈 슬롯을 내지 않는다)
        let mut known = BTreeMap::new();
        let mut psus = vec![Reading::new(
            ComponentKind::Psu,
            "PSU1",
            SourceKind::Redfish,
        )];
        keep_absent(&mut known, &mut psus, SourceKind::Redfish);
        assert_eq!(psus.len(), 1);
        let mut pulled = vec![];
        keep_absent(&mut known, &mut pulled, SourceKind::Redfish);
        assert_eq!(
            (pulled[0].id.as_str(), pulled[0].reason.as_deref()),
            ("PSU1", Some("absent"))
        );
    }

    /// PSU 수로 정한 이중화: 2개 이상인데 `ok`가 하나 이하면 상실(경보 규칙과 같다), 알린 상실이 이긴다, 무시한 PSU는 `ok`다.
    #[test]
    fn psu_redundancy_follows_the_psu_count() {
        let psu = |id: &str, h: Health| {
            Reading::new(ComponentKind::Psu, id, SourceKind::Redfish).health(h, None)
        };
        let two_ok = [psu("PSU1", Health::Ok), psu("PSU2", Health::Ok)];
        let one_bad = [psu("PSU1", Health::Ok), psu("PSU2", Health::Critical)];
        assert_eq!(psu_redundancy(None, &two_ok, &[]), Some(Redundancy::Ok));
        assert_eq!(psu_redundancy(None, &one_bad, &[]), Some(Redundancy::Lost));
        assert_eq!(
            psu_redundancy(Some(Redundancy::Ok), &one_bad, &[]),
            Some(Redundancy::Lost)
        );
        assert_eq!(
            psu_redundancy(Some(Redundancy::Lost), &two_ok, &[]),
            Some(Redundancy::Lost)
        );
        assert_eq!(
            psu_redundancy(Some(Redundancy::Unknown), &two_ok, &[]),
            Some(Redundancy::Ok)
        );
        // 셋 가운데 하나가 고장이면 아직 이중화다.
        let three = [
            psu("PSU1", Health::Ok),
            psu("PSU2", Health::Ok),
            psu("PSU3", Health::Critical),
        ];
        assert_eq!(psu_redundancy(None, &three, &[]), Some(Redundancy::Ok));
        // 하나뿐이면 수로 정하지 않고, 무시한 PSU는 `ok`로 센다.
        assert_eq!(psu_redundancy(None, &one_bad[..1], &[]), None);
        assert_eq!(
            psu_redundancy(None, &one_bad, &["PSU2".into()]),
            Some(Redundancy::Ok)
        );
    }

    /// 값만 바뀌면(온도 101 → 105 °C, 둘 다 위험) 요약이 같아 노드 상태를 다시 쓰지 않는다(계획 82 리뷰 1 B2).
    #[test]
    fn a_value_only_change_writes_nothing() {
        let summary_at = |c: f64| {
            let (h, why) = sysfs::temp_health(c, Some(80.0), Some(100.0));
            let r = Reading::new(ComponentKind::Temperature, "cpu", SourceKind::Hwmon)
                .health(h, why)
                .value(c, Unit::Celsius);
            summarize(Collected {
                sources: vec![SourceState {
                    kind: SourceKind::Hwmon,
                    state: SourceStatus::Ok,
                    error: None,
                }],
                readings: &[r],
                ..Default::default()
            })
        };
        let before = summary_at(101.0);
        assert_eq!(before.overall, Health::Critical);
        assert_eq!(
            write_decision(Some(&before), &summary_at(105.0), true),
            Write::No
        );
    }

    /// 앞 읽기가 아직 돌면 그 파일 원천을 새로 읽지 않는다(블로킹 스레드가 쌓이지 않게).
    #[tokio::test]
    async fn a_stuck_file_read_is_not_stacked() {
        let mut s = setup(&[HARDWARE_HEALTH]).await;
        s.full_host();
        s.collector
            .file_busy
            .insert(SourceKind::Hwmon, Arc::new(AtomicBool::new(true)));
        s.collector.read_hwmon().await;
        let slot = &s.collector.slots[&SourceKind::Hwmon];
        assert_eq!(slot.state.state, SourceStatus::Error);
        assert_eq!(
            slot.state.error.as_deref(),
            Some("an earlier read of hwmon is still stuck")
        );
        // 앞 읽기가 끝나면 다시 읽는다.
        s.collector.file_busy[&SourceKind::Hwmon].store(false, Ordering::Release);
        s.collector.read_hwmon().await;
        assert_eq!(
            s.collector.slots[&SourceKind::Hwmon].state.state,
            SourceStatus::Ok
        );
        assert!(!s.collector.file_busy[&SourceKind::Hwmon].load(Ordering::Acquire));
    }

    /// 실험실 시나리오(`scripts/fakehw/switch.sh`)마다 부품과 단계가 맞다(정상에서 그 시나리오로 바꾼 뒤).
    #[tokio::test]
    async fn lab_scenarios_turn_into_the_expected_parts() {
        let mut s = setup(&[HARDWARE_HEALTH]).await;
        let switch = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/fakehw/switch.sh");
        let root = s.root.clone();
        let to = |name: &str| {
            let out = std::process::Command::new("bash")
                .arg(&switch)
                .arg(name)
                .arg(&root)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        to("ok");
        s.settle().await;
        let hw = s.stored().1.unwrap();
        assert_eq!(hw.overall, Health::Ok, "{hw:#?}");
        assert!(
            hw.sources.iter().all(|s| s.state == SourceStatus::Ok),
            "{:?}",
            hw.sources
        );
        assert_eq!(hw.psu_redundancy, Some(Redundancy::Ok));
        assert_eq!(s.collector.shared.temp_max_c(), Some(47.0));
        // 꽂히지 않은 팬 헤더(fan4 = 0, 최솟값 없음)는 부품이 아니다.
        assert!(!hw.components.iter().any(|c| c.id == "nct6775 fan4"));

        for (scenario, part, health) in [
            ("fan-fail", "nct6775 fan2", Health::Critical),
            ("hot", "coretemp Package id 0", Health::Critical),
            ("ecc", "DIMM_B1", Health::Warning),
            ("md-degraded", "md0", Health::Warning),
            ("smart-fail", "sda", Health::Critical),
            ("nvme-wear", "nvme0", Health::Ok),
            ("psu-fail", "PS2 Status", Health::Critical),
        ] {
            to("ok");
            s.settle().await;
            to(scenario);
            s.collector.next_sel = None;
            s.settle().await;
            let hw = s.stored().1.unwrap();
            let c = hw
                .components
                .iter()
                .find(|c| c.id == part)
                .unwrap_or_else(|| panic!("{scenario}: {hw:#?}"));
            assert_eq!(c.health, health, "{scenario}: {c:?}");
            let worst: Vec<&str> = hw
                .components
                .iter()
                .filter(|c| c.health > Health::Ok)
                .map(|c| c.id.as_str())
                .collect();
            if health > Health::Ok {
                assert_eq!(worst, [part], "{scenario}");
            } else {
                assert!(worst.is_empty(), "{scenario}: {worst:?}");
            }
            match scenario {
                "nvme-wear" => assert_eq!(c.wear_percent, Some(93)),
                "psu-fail" => {
                    assert_eq!(hw.psu_redundancy, Some(Redundancy::Lost));
                    assert_eq!(hw.last_event.as_ref().unwrap().level, Health::Critical);
                }
                "smart-fail" => {
                    assert_eq!(c.reason.as_deref(), Some("SMART overall-health FAILED"))
                }
                _ => {}
            }
        }
        let calls = std::fs::read_to_string(s.root.join("calls.log")).unwrap();
        assert!(calls.contains("ipmitool sdr elist"), "{calls}");
        assert!(
            calls.contains("smartctl --json=c -a -n standby -d sat /dev/sda"),
            "{calls}"
        );
    }

    /// 가짜 Redfish BMC(경로 → JSON, Basic `monitor:s3cret-pw`, 요청 수)
    #[derive(Clone, Default)]
    struct FakeBmc {
        docs: Arc<Mutex<BTreeMap<String, serde_json::Value>>>,
        requests: Arc<Mutex<usize>>,
        /// 받은 요청의 경로(차례대로)
        paths: Arc<Mutex<Vec<String>>>,
    }

    impl FakeBmc {
        async fn start(docs: serde_json::Value) -> (FakeBmc, String) {
            let bmc = FakeBmc::default();
            bmc.set(docs);
            let app = axum::Router::new()
                .fallback(fake_bmc_handler)
                .with_state(bmc.clone());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move {
                let _ = axum::serve(listener, app).await;
            });
            (bmc, url)
        }

        fn set(&self, docs: serde_json::Value) {
            let mut d = self.docs.lock().unwrap();
            for (k, v) in docs.as_object().unwrap() {
                if v.is_null() {
                    d.remove(k);
                } else {
                    d.insert(k.clone(), v.clone());
                }
            }
        }

        fn requests(&self) -> usize {
            *self.requests.lock().unwrap()
        }
    }

    async fn fake_bmc_handler(
        axum::extract::State(bmc): axum::extract::State<FakeBmc>,
        headers: axum::http::HeaderMap,
        uri: axum::http::Uri,
    ) -> axum::response::Response {
        use axum::response::IntoResponse;
        *bmc.requests.lock().unwrap() += 1;
        bmc.paths.lock().unwrap().push(uri.path().to_string());
        if headers.get("authorization").and_then(|v| v.to_str().ok())
            != Some("Basic bW9uaXRvcjpzM2NyZXQtcHc=")
        {
            return axum::http::StatusCode::UNAUTHORIZED.into_response();
        }
        match bmc.docs.lock().unwrap().get(uri.path()) {
            Some(v) => axum::Json(v.clone()).into_response(),
            None => axum::http::StatusCode::NOT_FOUND.into_response(),
        }
    }

    /// 옛 스키마 BMC(PSU2 빠짐·이중화 상실)
    fn old_schema(psu2: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "/redfish/v1/Systems": { "Members": [{ "@odata.id": "/redfish/v1/Systems/1" }] },
            "/redfish/v1/Systems/1": {
                "PowerState": "On",
                "Status": { "State": "Enabled", "Health": "OK", "HealthRollup": "OK" },
                "MemorySummary": { "Status": { "HealthRollup": "OK" } },
                "Links": { "Chassis": [{ "@odata.id": "/redfish/v1/Chassis/1" }] },
                "LogServices": { "@odata.id": "/redfish/v1/Systems/1/LogServices" },
                "Storage": { "@odata.id": "/redfish/v1/Systems/1/Storage" }
            },
            "/redfish/v1/Systems/1/Storage": { "Members": [{ "@odata.id": "/redfish/v1/Systems/1/Storage/RAID" }] },
            "/redfish/v1/Systems/1/Storage/RAID": { "Name": "PERC", "Status": { "Health": "OK" } },
            "/redfish/v1/Systems/1/LogServices": { "Members": [{ "@odata.id": "/redfish/v1/Systems/1/LogServices/Sel" }] },
            "/redfish/v1/Systems/1/LogServices/Sel": { "Entries": { "@odata.id": "/redfish/v1/Systems/1/LogServices/Sel/Entries" } },
            "/redfish/v1/Systems/1/LogServices/Sel/Entries": { "Members": [{ "Id": "1", "Severity": "OK", "Message": "log cleared" }] },
            "/redfish/v1/Chassis/1/Power": {
                "PowerSupplies": [
                    { "Name": "PSU1", "Status": { "State": "Enabled", "Health": "OK" } },
                    psu2
                ],
                "Redundancy": [{ "Status": { "Health": "OK" } }]
            },
            "/redfish/v1/Chassis/1/Thermal": {
                "Fans": [{ "Name": "Fan1", "Reading": 5800, "ReadingUnits": "RPM", "Status": { "Health": "OK" } }],
                "Temperatures": [{ "Name": "CPU1 Temp", "ReadingCelsius": 45, "Status": { "Health": "OK" } }]
            }
        })
    }

    async fn put_settings(s: &Setup, spec: serde_json::Value) {
        let spec: NodeHardwareSpec = serde_json::from_value(spec).unwrap();
        match s.cluster.get::<NodeHardwareSpec>(s.node).unwrap() {
            Some(old) => {
                s.cluster
                    .update_spec(old.id, None, old.labels, &spec)
                    .await
                    .unwrap();
            }
            None => {
                let mut hw: orbivisor_types::node_hardware::NodeHardware =
                    Resource::new("n1", spec);
                hw.id = s.node;
                s.cluster.create(&hw).await.unwrap();
            }
        }
    }

    fn redfish(url: &str, password: &str) -> serde_json::Value {
        serde_json::json!({ "bmc": { "kind": "redfish", "url": url, "user": "monitor", "password": password } })
    }

    /// Redfish BMC를 읽어 PSU·이중화·팬·온도·RAID·메모리를 요약에 쓰고, 호스트 안 IPMI는 읽지 않는다. 비밀번호는 요약·지금
    /// 값 어디에도 없다. 롤업이 바뀌면 상세를 앞당겨 읽고, 새 이벤트 기록 항목을 싣는다.
    #[tokio::test]
    async fn the_redfish_bmc_is_read_without_leaking_the_password() {
        let mut s = setup(&[HARDWARE_HEALTH]).await;
        s.full_host();
        let (bmc, url) = FakeBmc::start(old_schema(serde_json::json!(
            { "Name": "PSU2", "Status": { "State": "Enabled", "Health": "OK" } }
        )))
        .await;
        put_settings(&s, redfish(&url, "s3cret-pw")).await;
        s.settle().await;
        let hw = s.stored().1.unwrap();
        assert_eq!(hw.overall, Health::Ok, "{hw:#?}");
        let bmc_state = hw.bmc.clone().unwrap();
        assert!(bmc_state.reachable);
        assert!(
            hw.sources
                .iter()
                .any(|x| x.kind == SourceKind::Redfish && x.state == SourceStatus::Ok)
        );
        assert!(
            !hw.sources.iter().any(|x| x.kind == SourceKind::Ipmi),
            "{:?}",
            hw.sources
        );
        assert_eq!(hw.psu_redundancy, Some(Redundancy::Ok));
        for id in ["PSU1", "PSU2", "Fan1", "CPU1 Temp", "PERC", "Memory"] {
            assert!(
                hw.components
                    .iter()
                    .any(|c| c.id == id && c.source == SourceKind::Redfish),
                "{id}: {hw:#?}"
            );
        }
        // 리뷰 2: BMC가 맡은 뒤 늦게 끝난 호스트 안 ipmitool 결과는 버린다(다시 읽지 않아 영원히 남지 않게).
        s.collector.take_ipmi(Ok((
            ipmi::Sensors {
                readings: vec![
                    Reading::new(ComponentKind::Psu, "PS9 Status", SourceKind::Ipmi)
                        .health(Health::Critical, Some("failure detected".into())),
                ],
                psu_redundancy: Some(Redundancy::Lost),
            },
            None,
        )));
        assert!(!s.collector.slots.contains_key(&SourceKind::Ipmi));
        assert_eq!(s.collector.psu_redundancy, Some(Redundancy::Ok));
        let live = serde_json::to_string(&*s.collector.shared.live.lock().unwrap()).unwrap();
        let status = serde_json::to_string(&hw).unwrap();
        for text in [&live, &status] {
            assert!(!text.contains("s3cret"), "{text}");
        }

        // PSU2 빠짐 + 이중화 상실 + 롤업 Critical + 새 이벤트 — 롤업이 바뀌어 상세를 곧바로 다시 읽는다.
        bmc.set(serde_json::json!({
            "/redfish/v1/Chassis/1/Power": {
                "PowerSupplies": [
                    { "Name": "PSU1", "Status": { "State": "Enabled", "Health": "OK" } },
                    { "Name": "PSU2", "Status": { "State": "Absent" } }
                ],
                "Redundancy": [{ "Status": { "Health": "Critical" } }]
            },
            "/redfish/v1/Systems/1/LogServices/Sel/Entries": { "Members": [
                { "Id": "1", "Severity": "OK", "Message": "log cleared" },
                { "Id": "2", "Severity": "Critical", "Message": "PSU2 lost AC input" }
            ]}
        }));
        let mut system = old_schema(serde_json::json!({}))["/redfish/v1/Systems/1"].clone();
        system["Status"]["HealthRollup"] = serde_json::json!("Critical");
        bmc.set(serde_json::json!({ "/redfish/v1/Systems/1": system }));
        // 롤업 차례만 오게(상세·기록은 아직)
        let watch = s.collector.bmc.as_mut().unwrap();
        watch.hurry_rollup_only();
        s.collector.due.clear();
        s.collector.round().await;
        while s.collector.bmc.as_ref().unwrap().busy() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        s.collector.round().await;
        let hw = s.stored().1.unwrap();
        // 본 PSU가 빠지면 `absent`(리뷰 2 — 빈 슬롯은 부품이 아니고, 있다가 빠진 것만 남긴다)
        let psu2 = hw.components.iter().find(|c| c.id == "PSU2").unwrap();
        assert_eq!(
            (psu2.health, psu2.reason.as_deref()),
            (Health::Warning, Some("absent"))
        );
        assert_eq!(hw.psu_redundancy, Some(Redundancy::Lost));
        // 기록은 아직 차례가 아니다 — 다음 기록 차례에 새 항목을 싣는다.
        s.collector.bmc.as_mut().unwrap().hurry();
        s.settle().await;
        let event = s.stored().1.unwrap().last_event.unwrap();
        assert_eq!(
            (event.level, event.source),
            (Health::Critical, SourceKind::Redfish)
        );
        assert_eq!(event.text, "PSU2 lost AC input");
        assert!(bmc.requests() > 0);
    }

    /// 잘못된 비밀번호(401): 물러나며 세 번 이어 실패하면 닿지 않음. 오류에 비밀번호·주소가 없다.
    #[tokio::test]
    async fn a_refusing_bmc_becomes_unreachable_after_three_failures() {
        let mut s = setup(&[HARDWARE_HEALTH]).await;
        let (bmc, url) = FakeBmc::start(old_schema(serde_json::json!({}))).await;
        put_settings(&s, redfish(&url, "wrong-s3cret")).await;
        for n in 1..=3 {
            s.settle().await;
            let state = s.collector.bmc.as_ref().unwrap().state();
            assert_eq!(state.reachable, n < 3, "{n}: {state:?}");
            if n < 3 {
                s.collector.bmc.as_mut().unwrap().hurry();
            }
        }
        let hw = s.stored().1.unwrap();
        let state = hw.bmc.clone().unwrap();
        assert!(!state.reachable);
        let error = state.error.unwrap();
        assert_eq!(error, "GET returned 401 Unauthorized");
        let text = serde_json::to_string(&hw).unwrap();
        assert!(
            !text.contains("s3cret") && !text.contains("127.0.0.1"),
            "{text}"
        );
        assert!(
            hw.sources
                .iter()
                .any(|x| x.kind == SourceKind::Redfish && x.state == SourceStatus::Error)
        );
        // 다음 읽기는 물러남 뒤다(곧바로 다시 묻지 않는다).
        let before = bmc.requests();
        s.collector.due.clear();
        s.collector.round().await;
        assert_eq!(bmc.requests(), before);
    }

    /// 새 스키마(`Power` 404): `PowerSubsystem`·`ThermalSubsystem`으로 읽고, 스키마를 기억해 옛 경로를 다시 묻지 않는다.
    #[tokio::test]
    async fn the_new_redfish_schema_is_read() {
        let mut s = setup(&[HARDWARE_HEALTH]).await;
        let mut docs = old_schema(serde_json::json!({}));
        docs["/redfish/v1/Chassis/1/Power"] = serde_json::Value::Null;
        docs["/redfish/v1/Chassis/1/Thermal"] = serde_json::Value::Null;
        let docs = docs
            .as_object()
            .unwrap()
            .iter()
            .filter(|(_, v)| !v.is_null())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect::<serde_json::Map<_, _>>();
        let (bmc, url) = FakeBmc::start(serde_json::Value::Object(docs)).await;
        bmc.set(serde_json::json!({
            "/redfish/v1/Chassis/1/PowerSubsystem": {
                "PowerSupplies": { "@odata.id": "/redfish/v1/Chassis/1/PowerSubsystem/PowerSupplies" },
                "PowerSupplyRedundancy": [{ "Status": { "Health": "OK" } }]
            },
            "/redfish/v1/Chassis/1/PowerSubsystem/PowerSupplies": { "Members": [
                { "@odata.id": "/redfish/v1/Chassis/1/PowerSubsystem/PowerSupplies/1" }
            ]},
            "/redfish/v1/Chassis/1/PowerSubsystem/PowerSupplies/1": { "Id": "1", "Status": { "Health": "Warning" } },
            "/redfish/v1/Chassis/1/ThermalSubsystem": {
                "Fans": { "@odata.id": "/redfish/v1/Chassis/1/ThermalSubsystem/Fans" },
                "ThermalMetrics": { "@odata.id": "/redfish/v1/Chassis/1/ThermalSubsystem/ThermalMetrics" }
            },
            "/redfish/v1/Chassis/1/ThermalSubsystem/Fans": { "Members": [] },
            "/redfish/v1/Chassis/1/ThermalSubsystem/ThermalMetrics": { "TemperatureReadingsCelsius": [
                { "DeviceName": "CPU1 Temp", "Reading": 50 }
            ]}
        }));
        put_settings(&s, redfish(&url, "s3cret-pw")).await;
        s.settle().await;
        let hw = s.stored().1.unwrap();
        let psu = hw.components.iter().find(|c| c.id == "PSU1").unwrap();
        assert_eq!(psu.health, Health::Warning);
        assert_eq!(hw.psu_redundancy, Some(Redundancy::Ok));
        let live = s.collector.shared.live.lock().unwrap().clone();
        assert_eq!(
            live.readings
                .iter()
                .find(|r| r.id == "CPU1 Temp")
                .unwrap()
                .value,
            Some(50.0)
        );
        let paths_before = bmc.requests();
        s.collector.bmc.as_mut().unwrap().hurry();
        s.settle().await;
        // 두 번째 상세: 시스템·PowerSubsystem·목록·PSU·ThermalSubsystem·팬 목록·ThermalMetrics·저장 장치 둘·기록 하나 = 10(Power 404 없이)
        assert_eq!(bmc.requests() - paths_before, 10);
    }

    /// 계획 93-1: 노드 전체 전력 — 옛 스키마는 `Power.PowerControl`, 새 `EnvironmentMetrics`가 있으면 그것을 회차마다 읽어
    /// 측정기 표본(원천 `bmc_redfish`)과 지금 값에 싣고, 모든 노드가 `power-metrics`를 알면 노드 상태에 요약을 쓴다.
    #[tokio::test]
    async fn the_bmc_reads_the_system_power() {
        let mut s = setup(&[HARDWARE_HEALTH, POWER_METRICS]).await;
        let mut docs = old_schema(serde_json::json!(
            { "Name": "PSU2", "Status": { "State": "Enabled", "Health": "OK" }, "PowerInputWatts": 170 }
        ));
        docs["/redfish/v1/Chassis/1/Power"]["PowerControl"] =
            serde_json::json!([{ "MemberId": "0", "PowerConsumedWatts": 344.0 }]);
        let (bmc, url) = FakeBmc::start(docs).await;
        put_settings(&s, redfish(&url, "s3cret-pw")).await;
        s.settle().await;
        let now = s.collector.shared.power_sample(Some(10.0)).unwrap();
        assert_eq!((now.source, now.watts), (PowerSource::BmcRedfish, 344.0));
        assert!(!now.estimated);
        let paths = bmc.paths.lock().unwrap().clone();
        assert!(paths.contains(&"/redfish/v1/Chassis/1/EnvironmentMetrics".to_string()));
        // 새 EnvironmentMetrics가 생기면(다른 BMC로 바꿈 — 세션이 새로) 그것
        bmc.set(serde_json::json!({
            "/redfish/v1/Chassis/1/EnvironmentMetrics": { "PowerWatts": { "Reading": 374.0 } }
        }));
        put_settings(&s, redfish(&format!("{url}/"), "s3cret-pw")).await;
        s.settle().await;
        let live = <LiveSource as orbivisor_peer::HardwareSource>::live(&LiveSource {
            shared: s.collector.shared.clone(),
            cluster: s.cluster.clone(),
            path: vec![],
        })
        .await
        .unwrap();
        let power = live.power.unwrap();
        assert_eq!(power.watts, Some(374.0));
        assert_eq!(power.source, Some(PowerSource::BmcRedfish));
        let me = s.cluster.get::<NodeSpec>(s.node).unwrap().unwrap();
        let info = me.status.power.unwrap();
        assert_eq!(info.source, Some(PowerSource::BmcRedfish));
        assert_eq!(info.sources, [PowerSource::BmcRedfish]);
    }

    /// 전력 원천이 없는 노드는 `power-metrics`를 알아도 노드 상태에 아무것도 쓰지 않는다(옛 바이트 그대로). `power-metrics`를
    /// 모르는 노드가 있으면 원천이 있어도 쓰지 않는다.
    #[tokio::test]
    async fn power_status_is_written_only_with_a_source_and_the_feature() {
        let mut s = setup(&[HARDWARE_HEALTH, POWER_METRICS]).await;
        s.settle().await;
        let me = s.cluster.get::<NodeSpec>(s.node).unwrap().unwrap();
        assert_eq!(me.status.power, None);
        // 기능을 모르는 옛 노드가 남아 있으면 원천이 있어도 쓰지 않는다
        let mut old: Node = Resource::new(
            "old",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "o:8006".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        old.id = uuid::Uuid::now_v7();
        s.cluster.create(&old).await.unwrap();
        put_settings(
            &s,
            serde_json::json!({ "power": { "source": "model", "idle_w": 80, "max_w": 300 } }),
        )
        .await;
        s.settle().await;
        let now = s.collector.shared.power_sample(Some(50.0)).unwrap();
        assert_eq!((now.source, now.watts), (PowerSource::Model, 190.0));
        assert!(now.estimated);
        s.settle().await;
        let me = s.cluster.get::<NodeSpec>(s.node).unwrap().unwrap();
        assert_eq!(me.status.power, None);
        // 옛 노드도 기능을 알게 되면 쓴다(모델 원천·설정 유휴)
        let mut old = s.cluster.get::<NodeSpec>(old.id).unwrap().unwrap();
        old.status.features.push(POWER_METRICS.into());
        s.cluster
            .update_status::<NodeSpec>(old.id, &old.status)
            .await
            .unwrap();
        s.settle().await;
        let me = s.cluster.get::<NodeSpec>(s.node).unwrap().unwrap();
        let info = me.status.power.unwrap();
        assert_eq!(info.source, Some(PowerSource::Model));
        assert_eq!((info.idle_w, info.idle_learned), (Some(80), false));
    }

    /// 계획 93-1: Redfish 예산 시간당 180(롤업·상세·기록 + 전력), 예산에 닿으면 전력이 먼저 멈추고 상세는 계속 읽힌다.
    #[tokio::test]
    async fn power_reads_stay_in_the_budget_and_do_not_starve_the_details() {
        let mut s = setup(&[HARDWARE_HEALTH]).await;
        let mut docs = old_schema(serde_json::json!(
            { "Name": "PSU2", "Status": { "State": "Enabled", "Health": "OK" } }
        ));
        docs["/redfish/v1/Chassis/1/EnvironmentMetrics"] =
            serde_json::json!({ "PowerWatts": { "Reading": 300.0 } });
        let (bmc, url) = FakeBmc::start(docs).await;
        put_settings(&s, redfish(&url, "s3cret-pw")).await;
        for _ in 0..300 {
            s.collector.bmc.as_mut().map(bmc::BmcWatch::hurry);
            s.settle().await;
        }
        let paths = bmc.paths.lock().unwrap().clone();
        assert!(paths.len() <= redfish::REQUESTS_PER_HOUR, "{}", paths.len());
        assert!(paths.len() >= 150, "{}", paths.len());
        let last = |p: &str| paths.iter().rposition(|x| x == p).unwrap();
        let power = paths
            .iter()
            .filter(|p| p.ends_with("/EnvironmentMetrics"))
            .count();
        assert!(power >= 5, "{power}");
        // 전력이 먼저 멈췄다: 마지막 상세(Thermal)가 마지막 전력 읽기 뒤에 있다
        assert!(
            last("/redfish/v1/Chassis/1/Thermal")
                > last("/redfish/v1/Chassis/1/EnvironmentMetrics"),
            "{paths:?}"
        );
    }

    /// 시간당 요청 상한: 아무리 자주 돌아도 BMC 하나에 한 시간 180번(계획 93-1 — 전력 몫을 더함)을 넘지 않는다.
    #[tokio::test]
    async fn bmc_requests_stay_under_the_hourly_cap() {
        let mut s = setup(&[HARDWARE_HEALTH]).await;
        let (bmc, url) = FakeBmc::start(old_schema(serde_json::json!(
            { "Name": "PSU2", "Status": { "State": "Enabled", "Health": "OK" } }
        )))
        .await;
        put_settings(&s, redfish(&url, "s3cret-pw")).await;
        for _ in 0..200 {
            s.collector.bmc.as_mut().map(bmc::BmcWatch::hurry);
            s.settle().await;
        }
        assert!(
            bmc.requests() <= redfish::REQUESTS_PER_HOUR,
            "{}",
            bmc.requests()
        );
        assert!(bmc.requests() >= 150, "{}", bmc.requests());
    }

    /// `from_fence`: 펜싱 설정의 IPMI 방법을 LAN으로 읽는다. 비밀번호는 인자가 아니라 `IPMI_PASSWORD`로 간다. 펜싱 방법이
    /// 없으면 원천 오류다.
    #[tokio::test]
    async fn from_fence_reads_ipmi_over_lan_with_the_password_in_the_environment() {
        let mut s = setup(&[HARDWARE_HEALTH]).await;
        s.full_host();
        put_settings(&s, serde_json::json!({ "bmc": { "kind": "from_fence" } })).await;
        s.settle().await;
        let hw = s.stored().1.unwrap();
        let src = hw
            .sources
            .iter()
            .find(|x| x.kind == SourceKind::Redfish)
            .unwrap();
        assert_eq!(src.state, SourceStatus::Error);
        assert!(
            src.error.as_deref().unwrap().contains("from_fence"),
            "{src:?}"
        );

        let log = s.root.join("ipmi-env.log");
        script(
            &s.root.join("bin/ipmitool"),
            &format!(
                "#!/bin/sh\necho \"args: $* env: $IPMI_PASSWORD\" >> {}\ncase \"$*\" in *sdr*) cat {}/data/sdr.txt;; *sel*) cat {}/data/sel.txt;; esac\n",
                log.display(),
                s.root.display(),
                s.root.display()
            ),
        );
        let fence = orbivisor_types::fence::NodeFenceSpec {
            methods: vec![orbivisor_types::fence::FenceMethod::Ipmi(
                orbivisor_types::fence::IpmiFence {
                    address: "10.0.9.11".into(),
                    port: 623,
                    user: "admin".into(),
                    password: Some("fence-s3cret".into()),
                    lanplus: true,
                },
            )],
        };
        let mut f: orbivisor_types::fence::NodeFence = Resource::new("n1", fence);
        f.id = s.node;
        s.cluster.create(&f).await.unwrap();
        s.settle().await;
        let hw = s.stored().1.unwrap();
        assert_eq!(
            hw.bmc.as_ref().unwrap().kind,
            orbivisor_types::hardware::BmcKind::Ipmi
        );
        assert!(
            hw.sources
                .iter()
                .any(|x| x.kind == SourceKind::Ipmi && x.state == SourceStatus::Ok),
            "{:?}",
            hw.sources
        );
        assert!(!hw.sources.iter().any(|x| x.kind == SourceKind::Redfish));
        let calls = std::fs::read_to_string(&log).unwrap();
        assert!(
            calls.contains(
                "args: -I lanplus -H 10.0.9.11 -p 623 -U admin -E sdr elist env: fence-s3cret"
            ),
            "{calls}"
        );
        assert!(!calls.contains("-P"), "{calls}");
        assert!(!serde_json::to_string(&hw).unwrap().contains("s3cret"));
        // 연결 시험(같은 자물쇠)
        let live = LiveSource {
            shared: s.collector.shared.clone(),
            cluster: s.cluster.clone(),
            path: vec![s.root.join("bin")],
        };
        let t = orbivisor_peer::HardwareSource::test_bmc(&live)
            .await
            .unwrap();
        assert!(t.reachable, "{t:?}");
        assert_eq!(t.health, Some(Health::Ok));
        // 펜싱 계정으로 읽는다는 것을 원천 칸에 적는다.
        let src = hw
            .sources
            .iter()
            .find(|x| x.kind == SourceKind::Ipmi)
            .unwrap();
        assert_eq!(src.error.as_deref(), Some(FROM_FENCE_NOTE));
    }

    /// 롤업을 읽으면 BMC는 닿는다 — 상세가 실패해도(500) 닿지 않음으로 세지 않고 그 원천 칸에만 적는다(계획 82 리뷰 1 B3).
    #[tokio::test]
    async fn a_failing_detail_does_not_make_the_bmc_unreachable() {
        let mut s = setup(&[HARDWARE_HEALTH]).await;
        let mut docs = old_schema(serde_json::json!({}));
        docs["/redfish/v1/Chassis/1/Thermal"] = serde_json::Value::Null;
        let (_bmc, url) = FakeBmc::start(docs).await;
        // `Thermal`이 없으면(404 — 옛 스키마의 둘째 요청) 상세가 실패한다.
        put_settings(&s, redfish(&url, "s3cret-pw")).await;
        for _ in 0..3 {
            s.settle().await;
            s.collector.bmc.as_mut().unwrap().hurry();
        }
        let hw = s.stored().1.unwrap();
        let state = hw.bmc.clone().unwrap();
        assert!(state.reachable, "{state:?}");
        assert_eq!(state.error, None);
        let src = hw
            .sources
            .iter()
            .find(|x| x.kind == SourceKind::Redfish)
            .unwrap();
        assert_eq!(src.state, SourceStatus::Ok);
        assert!(
            src.error
                .as_deref()
                .unwrap()
                .starts_with("details: GET returned 404"),
            "{src:?}"
        );
    }

    /// 이 노드의 리스가 오래되면 BMC를 읽지 않는다(이웃이 펜싱으로 쓸 수 있다). 리스가 돌아오면 다시 읽는다.
    #[tokio::test]
    async fn a_stale_lease_pauses_the_bmc() {
        let mut s = setup(&[HARDWARE_HEALTH]).await;
        let (bmc, url) = FakeBmc::start(old_schema(serde_json::json!({}))).await;
        let stale = Arc::new(AtomicBool::new(true));
        let flag = stale.clone();
        s.collector.lease_stale = Some(Arc::new(move || flag.load(Ordering::Acquire)));
        put_settings(&s, redfish(&url, "s3cret-pw")).await;
        s.settle().await;
        assert_eq!(bmc.requests(), 0);
        let slot = &s.collector.slots[&SourceKind::Redfish];
        assert_eq!(slot.state.state, SourceStatus::Unavailable);
        assert_eq!(slot.state.error.as_deref(), Some(LEASE_STALE_NOTE));
        stale.store(false, Ordering::Release);
        s.settle().await;
        assert!(bmc.requests() > 0);
        assert_eq!(
            s.collector.slots[&SourceKind::Redfish].state.state,
            SourceStatus::Ok
        );
    }
}
