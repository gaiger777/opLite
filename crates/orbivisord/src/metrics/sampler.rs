//! 측정기. 5초마다 이 노드와 이 노드에서 도는 VM을 재어 [`MetricsStore`]에 넣는다.
//!
//! 비율은 직전 측정과의 차이를 걸린 시간(단조 시계)으로 나눈다. 첫 측정(시작, VM 시작·붙기, pid
//! 바뀜, 카운터가 줄어듦)은 기준만 잡고 점을 만들지 않는다. 노드 점에는 인터페이스별 값(계획 75)도 단다.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::future::join_all;
use orbivisor_cluster::Cluster;
use orbivisor_driver::{DiskCounters, Hypervisor, RuntimeStatus};
use orbivisor_types::energy::carbon;
use orbivisor_types::metrics::{
    IfaceSample, MAX_IFACE_SAMPLES, NodeSample, VmReclaimSample, VmSample,
};
use orbivisor_types::network::{USER_NETWORK, tap_name};
use orbivisor_types::node::{InterfaceKind, NodeInterface, NodeSpec};
use orbivisor_types::power::{PowerSource, ShareInputs, VmShareInput, vm_shares};
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use orbivisor_types::vm::VmSpec;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{Instant, MissedTickBehavior};
use uuid::Uuid;

use super::gpu::{GpuRead, GpuReader};
use super::host::{
    CpuTimes, DiskIoTime, HostProbe, IfaceCounters, ProcStat, TapCounters, VmMemory,
};
use super::store::MetricsStore;
use crate::metering::collector::DiskCount;
use crate::metering::{Collector, Reading, VmReader};

/// 측정 간격(고정)
pub const INTERVAL: Duration = Duration::from_secs(5);
/// VM 하나의 `query-blockstats`를 기다리는 시간. 넘으면 그 VM의 디스크 필드만 `null`이다.
pub const DISK_STATS_TIMEOUT: Duration = Duration::from_secs(1);
/// 한 번의 측정에서 VM들을 재는 시간. 넘은 VM은 이번 점이 없다.
pub const VM_TIMEOUT: Duration = Duration::from_secs(4);
/// 같은 VM의 실패 경고를 다시 남기는 간격
pub const WARN_EVERY: Duration = Duration::from_secs(600);
/// `/proc/stat`의 틱 단위(USER_HZ — Linux 사용자 공간 ABI에서 100 고정)
const PROC_STAT_HZ: u64 = 100;

pub struct MetricsSampler {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl MetricsSampler {
    /// `data_dir`은 노드 점의 파일 시스템 값을 읽는 데이터 디렉터리다. `hardware`가 있으면 노드 점에 CPU·보드 최고 온도
    /// (`temp_max_c`, 하드웨어 수집기의 캐시 값)를 단다. `gpu`가 있으면 노드·VM 점에 GPU 지표를 단다(계획 94-6).
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        hv: Arc<dyn Hypervisor>,
        probe: Arc<dyn HostProbe>,
        cluster: Arc<Cluster>,
        data_dir: PathBuf,
        store: Arc<MetricsStore>,
        hardware: Option<Arc<crate::hardware::Shared>>,
        meter: Option<Arc<Collector>>,
        gpu: Option<Arc<GpuReader>>,
        balloons: Option<Arc<crate::reclaim::Balloons>>,
    ) -> Self {
        let mut sampler = Sampler::new(hv, probe, cluster, data_dir, store);
        sampler.hardware = hardware;
        sampler.meter = meter;
        sampler.gpu = gpu;
        sampler.balloons = balloons;
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run_sampler(sampler, rx)),
        }
    }

    /// 멈춘다. 저장소의 점은 그대로 둔다.
    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

async fn run_sampler(mut sampler: Sampler, mut shutdown: oneshot::Receiver<()>) {
    let mut interval = tokio::time::interval(INTERVAL);
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
        }
        tokio::select! {
            _ = &mut shutdown => return,
            () = sampler.tick() => {}
        }
    }
}

/// 노드의 직전 누적 카운터
struct NodeCounters {
    at: Instant,
    cpu: Option<CpuTimes>,
    disk: Option<(u64, u64)>,
    nic: Option<(u64, u64)>,
    /// 표본 대상 인터페이스([`iface_targets`])마다 카운터(읽지 못했으면 없음)
    ifaces: Vec<(String, Option<IfaceCounters>)>,
    /// 표본 대상 가운데 물리(이더넷) 포트 이름(경보 지표 `net_errors`, 계획 82)
    ethernet: Vec<String>,
    /// 실제 디스크의 I/O 수·시간(계획 111-3 — 디스크 지연)
    disk_io: Option<DiskIoTime>,
}

/// VM의 직전 누적 카운터. pid가 바뀌면 다시 기준을 잡는다.
#[derive(Debug, Clone, Copy)]
struct VmCounters {
    pid: u32,
    /// 프로세스·tap을 읽은 시각(이번 측정의 VM 측정 시작, `disk_stats`를 기다리기 전)
    at: Instant,
    cpu_ns: Option<u64>,
    disk: Option<DiskCounters>,
    /// `disk_stats`가 답한 시각. QMP 응답은 늦을 수 있어(최대 1초) 디스크 비율은 이 시각의 차이로 나눈다.
    disk_at: Instant,
    /// 모든 tap의 호스트 쪽 (받은, 보낸) 합
    tap: Option<(u64, u64)>,
    /// QEMU 스레드들이 CPU를 기다린 누적 ns(계획 111-3 — `cpu_wait`)
    run_delay_ns: Option<u64>,
    /// 되찾은 메모리(계획 188)
    memory: Option<VmMemory>,
}

/// VM 하나를 잰 것
struct VmReading {
    counters: VmCounters,
    rss_mib: Option<u64>,
    /// `query-blockstats`가 실패했으면 그 오류
    disk_error: Option<String>,
    /// 계량기에 넘길 것(계획 87-3): 프로세스, 디스크 장치별, tap별 카운터
    raw: RawRead,
}

/// VM 하나의 누적 카운터 읽기(표본기와 계량기의 마지막 읽기가 함께 쓴다)
struct RawRead {
    process: Option<ProcStat>,
    /// tap 이름별(읽지 못하면 없음)
    taps: Vec<(String, Option<TapCounters>)>,
    /// 디스크 장치별. 실패하면 그 오류
    disks: Result<Vec<(String, DiskCounters)>, String>,
    /// `disk_stats`가 답한 시각
    disk_at: Instant,
}

/// tap NIC 번호와 tap이 없는 NIC(사용자 모드 `user`)가 있는지
fn nic_taps(spec: &VmSpec) -> (Vec<usize>, bool) {
    let taps = (spec.nics.iter().enumerate())
        .filter(|(_, nic)| nic.network != USER_NETWORK)
        .map(|(i, _)| i)
        .collect();
    let untapped = spec.nics.iter().any(|nic| nic.network == USER_NETWORK);
    (taps, untapped)
}

/// 프로세스·tap은 곧바로 읽고, 디스크는 `disk_stats`의 응답을 기다린다(최대 [`DISK_STATS_TIMEOUT`]).
async fn read_vm(
    probe: &dyn HostProbe,
    hv: &dyn Hypervisor,
    id: Uuid,
    pid: u32,
    taps: &[usize],
) -> RawRead {
    let process = probe.process(pid);
    let taps = taps
        .iter()
        .map(|&i| {
            let name = tap_name(id, i);
            let counters = probe.tap_counters(&name);
            (name, counters)
        })
        .collect();
    let disks = match tokio::time::timeout(DISK_STATS_TIMEOUT, hv.disk_stats_by_device(id)).await {
        Ok(Ok(disks)) => Ok(disks),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("query-blockstats timed out".to_string()),
    };
    RawRead {
        process,
        taps,
        disks,
        disk_at: Instant::now(),
    }
}

/// 계량기에 넘길 읽기
fn metering_reading(
    id: Uuid,
    pid: u32,
    at_ms: u64,
    raw: &RawRead,
    untapped: bool,
    gpus: Vec<(String, Option<String>)>,
) -> Reading {
    Reading {
        vm: id,
        at_ms,
        pid,
        start_ticks: raw.process.and_then(|p| p.start_ticks),
        started_ms: raw.process.and_then(|p| p.started_ms),
        cpu_ns: raw.process.map(|p| p.cpu_ns),
        disks: raw.disks.as_ref().ok().map(|disks| {
            disks
                .iter()
                .map(|(name, d)| {
                    (
                        name.clone(),
                        DiskCount {
                            rd_bytes: d.rd_bytes,
                            wr_bytes: d.wr_bytes,
                            rd_ops: d.rd_operations,
                            wr_ops: d.wr_operations,
                        },
                    )
                })
                .collect()
        }),
        taps: raw.taps.clone(),
        untapped,
        power_mw: None,
        power_estimated: false,
        gpus,
    }
}

/// 계량기에 넘길 VM의 GPU 할당(풀, 프로필) — 할당 하나 = GPU 단위 하나(계획 94)
fn metered_gpus(vm: &orbivisor_types::vm::Vm) -> Vec<(String, Option<String>)> {
    vm.status
        .gpus
        .iter()
        .map(|a| (a.pool.clone(), a.profile.clone()))
        .collect()
}

/// 계량기의 마지막 읽기가 쓰는 읽는 곳(표본기와 같은 읽기)
pub struct LiveReader {
    pub hv: Arc<dyn Hypervisor>,
    pub probe: Arc<dyn HostProbe>,
    pub cluster: Arc<Cluster>,
}

#[async_trait::async_trait]
impl VmReader for LiveReader {
    async fn read(&self, vm: Uuid, pid: u32) -> Option<Reading> {
        let spec = self.cluster.get::<VmSpec>(vm).ok().flatten()?;
        let (taps, untapped) = nic_taps(&spec.spec);
        let at_ms = now_ms() as u64;
        let raw = read_vm(&*self.probe, &*self.hv, vm, pid, &taps).await;
        Some(metering_reading(
            vm,
            pid,
            at_ms,
            &raw,
            untapped,
            metered_gpus(&spec),
        ))
    }
}

/// 카운터가 직전보다 줄었다(다시 기준을 잡는다).
struct Decreased;

/// 누적 값의 초당 증가. 어느 한쪽이라도 없으면 `None`이다.
fn rate(prev: Option<u64>, now: Option<u64>, secs: f64) -> Result<Option<f64>, Decreased> {
    match (prev, now) {
        (Some(prev), Some(now)) => {
            let delta = now.checked_sub(prev).ok_or(Decreased)?;
            Ok(Some(delta as f64 / secs))
        }
        _ => Ok(None),
    }
}

/// 인터페이스별 표본의 대상(계획 75): 노드 상태의 인터페이스(검사기가 `ip`·sysfs로 쓴 것 — lo·tap·Orbivisor 장치는 이미
/// 빠짐) 가운데 이더넷·본딩·VLAN·브리지, [`MAX_IFACE_SAMPLES`]개까지. veth·dummy·그 밖은 뺀다.
fn iface_targets(list: &[NodeInterface]) -> Vec<String> {
    list.iter()
        .filter(|i| {
            matches!(
                i.kind,
                InterfaceKind::Ethernet
                    | InterfaceKind::Bond
                    | InterfaceKind::Vlan
                    | InterfaceKind::Bridge
            )
        })
        .take(MAX_IFACE_SAMPLES)
        .map(|i| i.name.clone())
        .collect()
}

/// 직전·지금 카운터로 인터페이스별 표본: 바이트는 초당(노드 합계 `net_*_bps`처럼 바이트/초), 오류·버림은 늘어난 수.
/// 처음 본(직전 카운터가 없는)·사라진(지금 읽지 못한) 인터페이스는 값이 없고, 줄어든 카운터(되감김)는 그 값만 없다.
/// 두 번 다 읽지 못한 인터페이스(카운터를 읽지 못하는 OS)는 뺀다.
fn iface_samples(
    prev: &[(String, Option<IfaceCounters>)],
    now: &[(String, Option<IfaceCounters>)],
    secs: f64,
) -> Vec<IfaceSample> {
    now.iter()
        .filter_map(|(name, now)| {
            let prev = prev.iter().find(|(n, _)| n == name).and_then(|(_, c)| *c);
            if prev.is_none() && now.is_none() {
                return None;
            }
            let pair = prev.zip(*now).filter(|_| secs > 0.0);
            let delta =
                |f: fn(&IfaceCounters) -> u64| pair.and_then(|(p, n)| f(&n).checked_sub(f(&p)));
            Some(IfaceSample {
                name: name.clone(),
                rx_bps: delta(|c| c.rx_bytes).map(|d| d as f64 / secs),
                tx_bps: delta(|c| c.tx_bytes).map(|d| d as f64 / secs),
                rx_errors: delta(|c| c.rx_errors),
                tx_errors: delta(|c| c.tx_errors),
                rx_dropped: delta(|c| c.rx_dropped),
                tx_dropped: delta(|c| c.tx_dropped),
            })
        })
        .collect()
}

fn node_sample(
    prev: &NodeCounters,
    now: &NodeCounters,
    t: i64,
    memory: Option<(u64, u64)>,
    fs: Option<(u64, u64)>,
    temp_max_c: Option<f64>,
) -> Result<NodeSample, Decreased> {
    let secs = now.at.duration_since(prev.at).as_secs_f64();
    let cpu = match (prev.cpu, now.cpu) {
        (Some(prev), Some(now)) => {
            let busy = now.busy.checked_sub(prev.busy).ok_or(Decreased)?;
            let total = now.total.checked_sub(prev.total).ok_or(Decreased)?;
            (total > 0).then(|| busy as f64 * 100.0 / total as f64)
        }
        _ => None,
    };
    // steal·iowait 몫(계획 111-3): 바쁨과 같은 분모. 줄어든 카운터는 위에서 이미 걸렀다.
    let share = |f: fn(&CpuTimes) -> u64| match (prev.cpu, now.cpu) {
        (Some(p), Some(n)) if n.total > p.total => f(&n)
            .checked_sub(f(&p))
            .map(|d| d as f64 * 100.0 / (n.total - p.total) as f64),
        _ => None,
    };
    let disk_latency_ms = match (prev.disk_io, now.disk_io) {
        (Some(p), Some(n)) => latency(n.ios.checked_sub(p.ios), n.ms.checked_sub(p.ms), 1.0),
        _ => None,
    };
    let first = |c: Option<(u64, u64)>| c.map(|c| c.0);
    let second = |c: Option<(u64, u64)>| c.map(|c| c.1);
    let interfaces = iface_samples(&prev.ifaces, &now.ifaces, secs);
    let net_errors = physical_errors(&interfaces, &now.ethernet, secs);
    Ok(NodeSample {
        t,
        cpu,
        mem_used_mib: memory.map(|m| m.0),
        mem_total_mib: memory.map(|m| m.1),
        disk_read_bps: rate(first(prev.disk), first(now.disk), secs)?,
        disk_write_bps: rate(second(prev.disk), second(now.disk), secs)?,
        net_rx_bps: rate(first(prev.nic), first(now.nic), secs)?,
        net_tx_bps: rate(second(prev.nic), second(now.nic), secs)?,
        fs_used_mib: fs.map(|f| f.0),
        fs_total_mib: fs.map(|f| f.1),
        interfaces,
        temp_max_c,
        net_errors,
        power_w: None,
        power_source: None,
        power_age_s: None,
        power_estimated: false,
        co2_rate: None,
        power_gpu_w: None,
        gpus: Vec::new(),
        cpu_steal: share(|c| c.steal),
        cpu_iowait: share(|c| c.iowait),
        disk_latency_ms,
    })
}

/// I/O 하나당 ms: 그 사이 I/O가 없거나 카운터가 줄었으면 없음. `scale`은 시간 단위를 ms로 바꾸는 곱이다.
fn latency(ios: Option<u64>, time: Option<u64>, scale: f64) -> Option<f64> {
    let ios = ios.filter(|&n| n > 0)?;
    Some(time? as f64 * scale / ios as f64)
}

/// 물리 포트의 받기·보내기 오류 합/초(본딩·VLAN·브리지는 구성 포트의 오류를 다시 세므로 뺀다). 값이 있는 이더넷 표본이
/// 없으면 None
fn physical_errors(samples: &[IfaceSample], ethernet: &[String], secs: f64) -> Option<f64> {
    if secs <= 0.0 {
        return None;
    }
    let counted: Vec<u64> = samples
        .iter()
        .filter(|s| ethernet.contains(&s.name))
        .filter_map(|s| Some(s.rx_errors? + s.tx_errors?))
        .collect();
    (!counted.is_empty()).then(|| counted.iter().sum::<u64>() as f64 / secs)
}

fn vm_sample(
    prev: &VmCounters,
    now: &VmCounters,
    t: i64,
    vcpus: Option<u32>,
    rss_mib: Option<u64>,
) -> Result<VmSample, Decreased> {
    let secs = now.at.duration_since(prev.at).as_secs_f64();
    let disk_secs = now.disk_at.duration_since(prev.disk_at).as_secs_f64();
    // 바쁜 vCPU 수 × 100. QEMU 프로세스 전체라 100을 조금 넘을 수 있고 자르지 않는다.
    let cpu = rate(prev.cpu_ns, now.cpu_ns, secs)?
        .zip(vcpus.filter(|&n| n > 0))
        .map(|(ns, n)| ns / 1e9 * 100.0 / f64::from(n));
    let disk = |f: fn(&DiskCounters) -> u64| {
        rate(
            prev.disk.as_ref().map(f),
            now.disk.as_ref().map(f),
            disk_secs,
        )
    };
    let tap =
        |f: fn(&(u64, u64)) -> u64| rate(prev.tap.as_ref().map(f), now.tap.as_ref().map(f), secs);
    // vCPU가 CPU를 기다린 몫(계획 111-3): 기다린 ns/초 ÷ vCPU 수 × 100
    let cpu_wait = prev
        .run_delay_ns
        .zip(now.run_delay_ns)
        .and_then(|(p, n)| n.checked_sub(p))
        .zip(vcpus.filter(|&n| n > 0))
        .filter(|_| secs > 0.0)
        .map(|(ns, n)| ns as f64 / 1e9 / secs * 100.0 / f64::from(n));
    let memory = now.memory.map(|n| VmReclaimSample {
        compressed_mib: n.compressed >> 20,
        swapped_mib: n.swapped >> 20,
        balloon_mib: 0,
        refault_bps: prev
            .memory
            .and_then(|p| n.refaults.checked_sub(p.refaults))
            .filter(|_| secs > 0.0)
            .map(|bytes| bytes as f64 / secs),
    });
    let disk_latency_ms = prev.disk.zip(now.disk).and_then(|(p, n)| {
        let ios = |d: &DiskCounters| d.rd_operations + d.wr_operations;
        latency(
            ios(&n).checked_sub(ios(&p)),
            n.total_time_ns.checked_sub(p.total_time_ns),
            1e-6,
        )
    });
    Ok(VmSample {
        t,
        cpu,
        mem_rss_mib: rss_mib,
        disk_read_bps: disk(|d| d.rd_bytes)?,
        disk_write_bps: disk(|d| d.wr_bytes)?,
        disk_read_iops: disk(|d| d.rd_operations)?,
        disk_write_iops: disk(|d| d.wr_operations)?,
        // tap은 호스트 쪽 방향이다. 게스트가 받은 것은 호스트가 tap으로 보낸 것이다.
        net_rx_bps: tap(|t| t.1)?,
        net_tx_bps: tap(|t| t.0)?,
        power_w: None,
        gpus: Vec::new(),
        cpu_wait,
        memory,
        disk_latency_ms,
    })
}

/// 지금 벽시계(유닉스 밀리초)
/// `watts`의 탄소율(g CO2e/h) = W × 그 순간의 탄소 강도 ÷ 1000. 설정 `energy.carbon`이 없거나 읽지 못하면 없다.
fn co2_rate(cluster: &Cluster, watts: f64, t: i64) -> Option<f64> {
    let settings = cluster
        .get_by_name::<SettingsSpec>(SETTINGS_NAME)
        .ok()
        .flatten()?;
    let carbon = settings.spec.energy.as_ref()?.carbon.as_ref();
    let g = carbon::intensity_at(carbon, u64::try_from(t).ok()?)?;
    Some(watts * f64::from(g) / 1000.0)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 마지막 경고에서 [`WARN_EVERY`]가 지났으면 지금을 적고 true
fn warn_due(last: &mut Option<Instant>, now: Instant) -> bool {
    if last.is_some_and(|last| now.duration_since(last) < WARN_EVERY) {
        return false;
    }
    *last = Some(now);
    true
}

struct Sampler {
    hv: Arc<dyn Hypervisor>,
    probe: Arc<dyn HostProbe>,
    cluster: Arc<Cluster>,
    data_dir: PathBuf,
    store: Arc<MetricsStore>,
    node: Option<NodeCounters>,
    vms: HashMap<Uuid, VmCounters>,
    /// VM마다 마지막 디스크 실패 경고 시각
    disk_warned: HashMap<Uuid, Option<Instant>>,
    list_warned: Option<Instant>,
    /// 하드웨어 수집기의 캐시(CPU·보드 최고 온도, 계획 82). 없으면(macOS·수집기 없음) `temp_max_c`가 없다.
    hardware: Option<Arc<crate::hardware::Shared>>,
    /// 노드 계량기(계획 87-3). 있으면 VM 읽기를 넘긴다(차트 비율은 그대로).
    meter: Option<Arc<Collector>>,
    /// 마지막 노드 표본의 VM 몫 재료(계획 93-1 — 노드 W를 알 때만)
    share_base: Option<ShareBase>,
    /// GPU 지표 읽기(계획 94-6). 없으면 표본에 GPU가 없다.
    gpu: Option<Arc<GpuReader>>,
    /// 회수기가 본 벌룬(계획 188)
    balloons: Option<Arc<crate::reclaim::Balloons>>,
}

/// GPU 지표를 표본에 싣는다(계획 94-6). 노드 W의 원천이 추정(RAPL·모델)이면 GPU W를 더하고(`power_gpu_w`, 탄소율도 다시
/// 셈) — BMC·전력계는 이미 GPU를 잰다. VM 몫(계획 93-1)은 GPU를 넣기 전 W로 나눈다(설계 §18).
fn attach_gpus(
    read: GpuRead,
    node: Option<&mut NodeSample>,
    vms: &mut [(Uuid, VmSample)],
    co2: impl Fn(f64) -> Option<f64>,
) {
    let GpuRead {
        node: gpus,
        vms: mut by_vm,
    } = read;
    for (id, sample) in vms.iter_mut() {
        if let Some(list) = by_vm.remove(id) {
            sample.gpus = list;
        }
    }
    let Some(sample) = node else {
        return;
    };
    let gpu_w: Vec<f64> = gpus.iter().filter_map(|g| g.power_w).collect();
    if !gpu_w.is_empty()
        && matches!(
            sample.power_source,
            Some(PowerSource::Rapl | PowerSource::Model)
        )
        && let Some(w) = sample.power_w
    {
        let gpu_w: f64 = gpu_w.iter().sum();
        sample.power_gpu_w = Some(gpu_w);
        sample.power_w = Some(w + gpu_w);
        sample.co2_rate = co2(w + gpu_w);
    }
    sample.gpus = gpus;
}

/// 노드 표본에서 VM 몫으로 넘기는 것
#[derive(Debug, Clone, Copy)]
struct ShareBase {
    node_w: f64,
    idle_w: Option<f64>,
    host_cpu_ns: u64,
    node_mem_mib: u64,
    /// 노드 W의 원천이 추정(RAPL·모델)
    estimated: bool,
}

/// 노드 W를 VM에 나눠 표본에 싣는다(계획 93-1, 설계 §6.1). `vms`는 (표본, 이 사이 CPU 시간 ns, 할당 메모리 MiB)이다.
fn apply_shares(base: Option<ShareBase>, vms: &mut [(VmSample, Option<u64>, u64)]) {
    let Some(base) = base else {
        return;
    };
    let (shares, _host) = vm_shares(&ShareInputs {
        node_w: base.node_w,
        idle_w: base.idle_w,
        host_cpu_ns: base.host_cpu_ns,
        node_mem_mib: base.node_mem_mib,
        vms: vms
            .iter()
            .map(|(_, cpu_ns, mem_mib)| VmShareInput {
                cpu_ns: *cpu_ns,
                mem_mib: *mem_mib,
            })
            .collect(),
    });
    for ((sample, cpu_ns, _), w) in vms.iter_mut().zip(shares) {
        if cpu_ns.is_some() {
            sample.power_w = Some(w);
        }
    }
}

/// 계량기 읽기에 VM 전력 몫을 단다(계획 93-3 — 차트 표본과 같은 값, mW)
fn meter_power(readings: &mut [Reading], shares: &HashMap<Uuid, f64>, estimated: bool) {
    for r in readings {
        if let Some(w) = shares.get(&r.vm) {
            r.power_mw = Some((w.max(0.0) * 1000.0).round() as u64);
            r.power_estimated = estimated;
        }
    }
}

impl Sampler {
    fn new(
        hv: Arc<dyn Hypervisor>,
        probe: Arc<dyn HostProbe>,
        cluster: Arc<Cluster>,
        data_dir: PathBuf,
        store: Arc<MetricsStore>,
    ) -> Self {
        Self {
            hv,
            probe,
            cluster,
            data_dir,
            store,
            node: None,
            vms: HashMap::new(),
            disk_warned: HashMap::new(),
            list_warned: None,
            hardware: None,
            meter: None,
            share_base: None,
            gpu: None,
            balloons: None,
        }
    }

    /// 한 번 잰다.
    async fn tick(&mut self) {
        let started = Instant::now();
        let t = now_ms();
        // GPU는 막히는 쪽에서 노드·VM 측정과 함께 읽는다(NVML 호출마다 2초 제한, Xid 1초).
        let gpu = (self.gpu.clone()).map(|g| tokio::task::spawn_blocking(move || g.read(t)));
        let mut node = self.sample_node(started, t);
        let mut vms = self.sample_vms(started).await;
        if let Some(task) = gpu
            && let Ok(read) = task.await
        {
            let cluster = self.cluster.clone();
            attach_gpus(read, node.as_mut(), &mut vms, |w| co2_rate(&cluster, w, t));
        }
        self.store.push_tick(t, node, vms);
        self.store.prune(t);
        // 리스 갱신이 리더에 실어 보낼 부하 요약(설계 §8.3). 위트니스도 보낸다(리더가 대상에서 뺀다). 노드 CPU도 사용
        // 메모리도 없으면(시작 직후·`/proc` 읽기 실패) 보내지 않는다(리더는 요약이 없는 노드로 본다).
        let summary = self.store.summary(t);
        if summary.cpu5.is_some() || summary.mem.is_some() {
            self.cluster.set_lease_load(summary);
        }
    }

    /// 노드 표본(첫 측정·카운터가 줄면 없다)
    fn sample_node(&mut self, at: Instant, t: i64) -> Option<NodeSample> {
        // 대상 인터페이스는 이 노드의 상태에서 온다(읽지 못하면 이번에는 없다).
        let (targets, ethernet) = match self.cluster.get::<NodeSpec>(self.cluster.id().0) {
            Ok(Some(me)) => (
                iface_targets(&me.status.interfaces),
                me.status
                    .interfaces
                    .iter()
                    .filter(|i| i.kind == InterfaceKind::Ethernet)
                    .map(|i| i.name.clone())
                    .collect(),
            ),
            _ => (Vec::new(), Vec::new()),
        };
        let now = NodeCounters {
            at,
            cpu: self.probe.cpu_times(),
            disk: self.probe.disk_bytes(),
            nic: self.probe.nic_bytes(),
            ifaces: targets
                .into_iter()
                .map(|name| {
                    let counters = self.probe.iface_counters(&name);
                    (name, counters)
                })
                .collect(),
            ethernet,
            disk_io: self.probe.disk_io_time(),
        };
        self.share_base = None;
        let memory = self.probe.memory();
        let mut out = None;
        if let Some(prev) = &self.node
            && let Ok(mut sample) = node_sample(
                prev,
                &now,
                t,
                memory,
                self.probe.fs(&self.data_dir),
                self.hardware.as_ref().and_then(|h| h.temp_max_c()),
            )
        {
            // 노드 전력(계획 93-1): 하드웨어 수집기가 고른 원천의 값, 모델은 이 표본의 CPU로
            if let Some(hw) = &self.hardware
                && let Some(p) = hw.power_sample(sample.cpu)
            {
                sample.power_w = Some(p.watts);
                sample.power_source = Some(p.source);
                sample.power_age_s = Some(p.age_s);
                sample.power_estimated = p.estimated;
                // 잰 때의 탄소 강도로 탄소율(g/h, 계획 93-2 — 설정이 없으면 없음)
                sample.co2_rate = co2_rate(&self.cluster, p.watts, t);
                let busy = prev
                    .cpu
                    .zip(now.cpu)
                    .and_then(|(a, b)| b.busy.checked_sub(a.busy));
                if let (Some(busy), Some((_, total_mib))) = (busy, memory) {
                    self.share_base = Some(ShareBase {
                        node_w: p.watts,
                        idle_w: hw.power_idle(),
                        host_cpu_ns: busy.saturating_mul(1_000_000_000 / PROC_STAT_HZ),
                        node_mem_mib: total_mib,
                        estimated: p.estimated,
                    });
                }
            }
            out = Some(sample);
        }
        self.node = Some(now);
        out
    }

    /// VM 표본들(전력 몫을 단 것)
    async fn sample_vms(&mut self, started: Instant) -> Vec<(Uuid, VmSample)> {
        let running = match self.hv.list().await {
            Ok(vms) => vms,
            Err(e) => {
                if warn_due(&mut self.list_warned, started) {
                    tracing::warn!(error = %e, "cannot list VMs for metrics");
                }
                return Vec::new();
            }
        };
        let running: Vec<_> = running
            .into_iter()
            .filter(|vm| matches!(vm.status, RuntimeStatus::Running | RuntimeStatus::Paused))
            .collect();
        // vCPU 수와 tap NIC 번호는 클러스터의 VM 스펙에서 온다(없으면 CPU·네트워크가 `null`). 사용자
        // 모드 NIC(`user`)는 tap이 없어 뺀다(계량기에는 잴 수 없는 NIC로 알린다).
        // 계량기에 넘길 GPU 할당(계획 94)은 다섯째 칸이다.
        #[allow(clippy::type_complexity)]
        let specs: HashMap<
            Uuid,
            (u32, Vec<usize>, bool, u64, Vec<(String, Option<String>)>),
        > = self
            .cluster
            .list::<VmSpec>()
            .map(|(_, vms)| {
                vms.into_iter()
                    .map(|vm| {
                        let cpu = &vm.spec.cpu;
                        let vcpus = u32::from(cpu.sockets) * u32::from(cpu.cores);
                        let (taps, untapped) = nic_taps(&vm.spec);
                        let mem = u64::from(orbivisor_types::hotplug::allocated_memory_mib(&vm));
                        let gpus = metered_gpus(&vm);
                        (vm.id, (vcpus, taps, untapped, mem, gpus))
                    })
                    .collect()
            })
            .unwrap_or_default();
        // 시각(단조·벽시계)과 마감은 `list()`가 끝난 뒤에 잡는다(QEMU의 `list()`는 VM마다 QMP를 차례로
        // 불러 응답 없는 VM 하나로 늦어질 수 있다).
        let at = Instant::now();
        let t = now_ms();
        let deadline = at + VM_TIMEOUT;
        let this = &*self;
        let readings = join_all(running.iter().map(|vm| {
            let taps = specs.get(&vm.id).map_or(&[][..], |s| &s.1[..]);
            async move {
                let reading =
                    tokio::time::timeout_at(deadline, this.measure_vm(vm.id, vm.pid, taps, at))
                        .await;
                (vm.id, reading.ok())
            }
        }))
        .await;

        // 사라진 VM의 카운터는 지운다(다시 나타나면 기준부터).
        let live: HashSet<Uuid> = running.iter().map(|vm| vm.id).collect();
        self.vms.retain(|id, _| live.contains(id));
        self.disk_warned.retain(|id, _| live.contains(id));
        let metering = self.meter.as_ref().filter(|m| m.enabled());
        let mut metered = Vec::new();
        let pids: HashMap<Uuid, u32> = running.iter().map(|vm| (vm.id, vm.pid)).collect();
        let mut samples = Vec::new();
        for (id, reading) in readings {
            // 측정 시간을 넘었다. 직전 카운터를 두고 다음에 잰다.
            let Some(reading) = reading else { continue };
            if let Some(error) = &reading.disk_error
                && warn_due(self.disk_warned.entry(id).or_default(), started)
            {
                tracing::warn!(vm = %id, error, "cannot read VM disk counters for metrics");
            }
            if metering.is_some() {
                let untapped = specs.get(&id).is_some_and(|s| s.2);
                metered.push(metering_reading(
                    id,
                    pids[&id],
                    t as u64,
                    &reading.raw,
                    untapped,
                    specs.get(&id).map(|s| s.4.clone()).unwrap_or_default(),
                ));
            }
            let now = reading.counters;
            if let Some(prev) = self.vms.get(&id)
                && prev.pid == now.pid
                && let Ok(mut sample) =
                    vm_sample(prev, &now, t, specs.get(&id).map(|s| s.0), reading.rss_mib)
            {
                let cpu_ns = prev
                    .cpu_ns
                    .zip(now.cpu_ns)
                    .and_then(|(a, b)| b.checked_sub(a));
                if let Some(taken) = self.balloons.as_ref().and_then(|b| b.of(id)) {
                    sample.memory.get_or_insert_default().balloon_mib = taken >> 20;
                }
                // 되찾은 적이 없는 VM의 표본은 전과 같다. 되읽은 적이 있으면 0도 적는다: 적지 않으면 되읽기 경보가 풀리지 않는다.
                let refaulted = now.memory.is_some_and(|m| m.refaults > 0);
                sample.memory = sample
                    .memory
                    .filter(|m| refaulted || m.compressed_mib + m.swapped_mib + m.balloon_mib > 0);
                let mem = specs.get(&id).map_or(0, |s| s.3);
                samples.push((id, (sample, cpu_ns, mem)));
            }
            self.vms.insert(id, now);
        }
        // VM 전력 몫(계획 93-1): 노드 W를 알면 바쁜 몫은 CPU 시간 비, 유휴 몫은 할당 메모리 비
        let (ids, mut vms): (Vec<Uuid>, Vec<_>) = samples.into_iter().unzip();
        apply_shares(self.share_base, &mut vms);
        let shares: HashMap<Uuid, f64> = (ids.iter().zip(&vms))
            .filter_map(|(id, (sample, _, _))| Some((*id, sample.power_w?)))
            .collect();
        if let Some(meter) = metering {
            let estimated = self.share_base.is_some_and(|b| b.estimated);
            meter_power(&mut metered, &shares, estimated);
            meter.observe_tick(metered, &live);
        }
        (ids.into_iter().zip(vms))
            .map(|(id, (sample, _, _))| (id, sample))
            .collect()
    }

    /// `at`은 이번 측정의 VM 측정 시작 시각이다. 프로세스·tap은 기다리지 않고 곧바로 읽으므로 그 시각으로
    /// 적고, 디스크는 `disk_stats`의 응답을 기다린 뒤 응답 시각으로 따로 적는다.
    async fn measure_vm(&self, id: Uuid, pid: u32, taps: &[usize], at: Instant) -> VmReading {
        let raw = read_vm(&*self.probe, &*self.hv, id, pid, taps).await;
        // tap NIC가 없거나(사용자 모드 NIC뿐, NIC 없음) tap 하나라도 읽지 못하면 네트워크는 `null`이다.
        let tap = (!raw.taps.is_empty())
            .then(|| {
                raw.taps.iter().try_fold((0u64, 0u64), |(rx, tx), (_, c)| {
                    let c = (*c)?;
                    Some((rx + c.rx_bytes, tx + c.tx_bytes))
                })
            })
            .flatten();
        // 차트는 모든 디스크의 합(장치별은 계량기만 쓴다)
        let (disk, disk_error) = match &raw.disks {
            Ok(disks) => (
                Some(
                    disks
                        .iter()
                        .fold(DiskCounters::default(), |sum, (_, d)| DiskCounters {
                            rd_bytes: sum.rd_bytes + d.rd_bytes,
                            wr_bytes: sum.wr_bytes + d.wr_bytes,
                            rd_operations: sum.rd_operations + d.rd_operations,
                            wr_operations: sum.wr_operations + d.wr_operations,
                            total_time_ns: sum.total_time_ns + d.total_time_ns,
                        }),
                ),
                None,
            ),
            Err(e) => (None, Some(e.clone())),
        };
        VmReading {
            counters: VmCounters {
                pid,
                at,
                cpu_ns: raw.process.map(|p| p.cpu_ns),
                disk,
                disk_at: raw.disk_at,
                tap,
                run_delay_ns: self.probe.run_delay_ns(pid),
                memory: self.probe.vm_memory(id),
            },
            rss_mib: raw.process.map(|p| p.rss_mib),
            disk_error,
            raw,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Mutex;

    use orbivisor_driver::{MockHypervisor, StopMode};
    use orbivisor_types::resource::Resource;
    use orbivisor_types::runtime::VmRuntimeSpec;
    use orbivisor_types::vm::{
        CpuModel, CpuSpec, Firmware, MachineType, NicModel, NicSpec, PowerState,
    };

    use super::*;
    use crate::bootstrap::tests::single_node;
    use orbivisor_types::metrics::{MetricsQuery, MetricsScope};
    use orbivisor_types::placement::{LoadSummary, VmLoad};

    /// 시험이 정한 값을 돌려주는 [`HostProbe`]
    #[derive(Default)]
    struct FakeProbe(Mutex<FakeValues>);

    #[derive(Default, Clone)]
    struct FakeValues {
        cpu: Option<CpuTimes>,
        memory: Option<(u64, u64)>,
        disk: Option<(u64, u64)>,
        nic: Option<(u64, u64)>,
        processes: HashMap<u32, ProcStat>,
        taps: HashMap<String, (u64, u64)>,
        fs: Option<(u64, u64)>,
        ifaces: HashMap<String, IfaceCounters>,
        /// `process()`가 불린 시각들
        process_calls: Vec<Instant>,
        disk_io: Option<DiskIoTime>,
        run_delay: HashMap<u32, u64>,
        vm_memory: Option<VmMemory>,
    }

    impl FakeProbe {
        fn set(&self, f: impl FnOnce(&mut FakeValues)) {
            f(&mut self.0.lock().unwrap());
        }
    }

    impl HostProbe for FakeProbe {
        fn cpu_times(&self) -> Option<CpuTimes> {
            self.0.lock().unwrap().cpu
        }
        fn memory(&self) -> Option<(u64, u64)> {
            self.0.lock().unwrap().memory
        }
        fn disk_bytes(&self) -> Option<(u64, u64)> {
            self.0.lock().unwrap().disk
        }
        fn nic_bytes(&self) -> Option<(u64, u64)> {
            self.0.lock().unwrap().nic
        }
        fn process(&self, pid: u32) -> Option<ProcStat> {
            let mut v = self.0.lock().unwrap();
            v.process_calls.push(Instant::now());
            v.processes.get(&pid).copied()
        }
        fn vm_memory(&self, _vm: Uuid) -> Option<VmMemory> {
            self.0.lock().unwrap().vm_memory
        }
        fn tap_counters(&self, name: &str) -> Option<TapCounters> {
            let (rx_bytes, tx_bytes) = self.0.lock().unwrap().taps.get(name).copied()?;
            Some(TapCounters {
                rx_bytes,
                tx_bytes,
                ..TapCounters::default()
            })
        }
        fn fs(&self, _path: &Path) -> Option<(u64, u64)> {
            self.0.lock().unwrap().fs
        }
        fn iface_counters(&self, name: &str) -> Option<IfaceCounters> {
            self.0.lock().unwrap().ifaces.get(name).copied()
        }
        fn disk_io_time(&self) -> Option<DiskIoTime> {
            self.0.lock().unwrap().disk_io
        }
        fn run_delay_ns(&self, pid: u32) -> Option<u64> {
            self.0.lock().unwrap().run_delay.get(&pid).copied()
        }
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        cluster: Arc<Cluster>,
        hv: Arc<MockHypervisor>,
        probe: Arc<FakeProbe>,
        store: Arc<MetricsStore>,
        sampler: Sampler,
    }

    async fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, _) = single_node(dir.path()).await;
        let cluster = Arc::new(cluster);
        let hv = Arc::new(MockHypervisor::default());
        let probe = Arc::new(FakeProbe::default());
        let store = Arc::new(MetricsStore::default());
        let sampler = Sampler::new(
            hv.clone(),
            probe.clone(),
            cluster.clone(),
            dir.path().to_path_buf(),
            store.clone(),
        );
        Fixture {
            _dir: dir,
            cluster,
            hv,
            probe,
            store,
            sampler,
        }
    }

    fn node_samples(store: &MetricsStore) -> Vec<NodeSample> {
        store
            .read(&MetricsQuery {
                scope: MetricsScope::Nodes,
                since: None,
            })
            .node
            .unwrap()
    }

    fn vm_samples(store: &MetricsStore, id: Uuid) -> Vec<VmSample> {
        store
            .read(&MetricsQuery {
                scope: MetricsScope::Vm { id },
                since: None,
            })
            .vm
            .unwrap_or_default()
    }

    /// 클러스터에 vCPU 2개, NIC 2개(`lan`)인 VM을 만들고 하이퍼바이저에서 켠다.
    async fn running_vm(f: &Fixture) -> Uuid {
        running_vm_on(f, &["lan", "lan"]).await
    }

    /// [`running_vm`]과 같고 NIC마다 네트워크를 정한다.
    async fn running_vm_on(f: &Fixture, networks: &[&str]) -> Uuid {
        running_vm_named(f, "web", networks).await
    }

    async fn running_vm_named(f: &Fixture, name: &str, networks: &[&str]) -> Uuid {
        let cpu = CpuSpec {
            emulator: None,
            policy: Default::default(),
            thread_policy: None,
            flags: Vec::new(),
            sockets: 1,
            cores: 2,
            model: CpuModel::Host,
            max_vcpus: None,
        };
        let nics = networks
            .iter()
            .map(|network| NicSpec {
                ips: Vec::new(),
                allowed_addresses: Vec::new(),
                qos: None,
                network: network.to_string(),
                model: NicModel::Virtio,
                queues: None,
                mac: None,
                security_groups: vec![],
                ip_transition: None,
            })
            .collect();
        let vm = Resource::new(
            name,
            VmSpec {
                encryption: None,
                guest_os: None,
                scsi_controller: false,
                hugepages: None,
                numa: None,
                cpu: cpu.clone(),
                memory_mib: 256,
                firmware: Default::default(),
                machine: MachineType::Virt,
                disks: vec![],
                nics,
                power: PowerState::Running,
                restart: Default::default(),
                node: None,
                snapshot_schedule: None,
                ha: None,
                placement: None,
                max_memory_mib: None,
                replication: Vec::new(),
                cdroms: vec![],
                cloud_init: None,
                template: false,
                tpm: false,
                secure_boot: false,
                guest_agent: None,
                folder: None,
                gpu_guest_metrics: false,
                usb: vec![],
                shares: vec![],
                memory_guarantee_mib: None,
                gpu_policy: None,
                gpus: vec![],
                hardened: false,
                confidential: None,
                container: None,
                ft: None,
                appliance: None,
            },
        );
        f.cluster.create(&vm).await.unwrap();
        start(f, vm.id).await;
        vm.id
    }

    async fn start(f: &Fixture, id: Uuid) {
        f.hv.start(
            &VmRuntimeSpec {
                tpm_key: None,
                gpus: Vec::new(),
                shares: vec![],
                guest_os: None,
                scsi_controller: false,
                id,
                name: "web".into(),
                cpu: CpuSpec {
                    emulator: None,
                    policy: Default::default(),
                    thread_policy: None,
                    flags: Vec::new(),
                    sockets: 1,
                    cores: 2,
                    model: CpuModel::Host,
                    max_vcpus: None,
                },
                memory_mib: 256,
                firmware: Firmware::Uefi,
                machine: MachineType::Virt,
                disks: vec![],
                nics: vec![],
                guest_agent: false,
                agent_port: false,
                tools_cd: false,
                tools_iso: None,
                hotplug: None,
                cdroms: vec![],
                cloud_init: None,
                tpm: None,
                secure_boot: false,
                freeze_fs: false,
                firmware_epoch: 0,
                keep_tpm: false,
                cpu_resolved: None,
                numa: None,
                host_placement: None,
                pinning: None,
                free_page_reporting: false,
                balloon: false,
                hardened: false,
                confidential: None,
                container: None,
                ft: None,
                appliance: None,
            },
            None,
        )
        .await
        .unwrap();
    }

    fn pid_of(hv: &MockHypervisor, id: Uuid) -> u32 {
        futures_util::FutureExt::now_or_never(hv.list())
            .unwrap()
            .unwrap()
            .into_iter()
            .find(|vm| vm.id == id)
            .unwrap()
            .pid
    }

    /// VM 카운터를 정한다: 프로세스 CPU 시간·RSS, 디스크 카운터, 두 tap의 호스트 쪽 (받은, 보낸).
    fn set_vm(f: &Fixture, id: Uuid, cpu_ns: u64, disk: DiskCounters, tap: (u64, u64)) {
        let pid = pid_of(&f.hv, id);
        f.probe.set(|v| {
            v.processes.insert(
                pid,
                ProcStat {
                    cpu_ns,
                    rss_mib: 300,
                    ..ProcStat::default()
                },
            );
            v.taps.insert(tap_name(id, 0), tap);
            v.taps.insert(tap_name(id, 1), tap);
        });
        f.hv.set_disk_stats(id, disk);
    }

    fn disk(bytes: u64, ops: u64) -> DiskCounters {
        DiskCounters {
            rd_bytes: bytes,
            wr_bytes: bytes * 2,
            rd_operations: ops,
            wr_operations: ops * 2,
            total_time_ns: ops * 3 * 2_000_000,
        }
    }

    #[tokio::test]
    async fn node_rates_start_on_the_second_tick() {
        let mut f = fixture().await;
        tokio::time::pause();
        f.probe.set(|v| {
            v.cpu = Some(CpuTimes {
                busy: 100,
                total: 1_000,
                iowait: 10,
                steal: 0,
            });
            v.memory = Some((1_000, 4_000));
            v.disk = Some((0, 0));
            v.nic = Some((1_000, 2_000));
            v.fs = Some((10, 100));
            v.disk_io = Some(DiskIoTime { ios: 100, ms: 50 });
        });
        f.sampler.tick().await;
        // 첫 측정은 기준만 잡는다.
        assert!(node_samples(&f.store).is_empty());

        tokio::time::advance(INTERVAL).await;
        f.probe.set(|v| {
            v.cpu = Some(CpuTimes {
                busy: 600,
                total: 2_000,
                iowait: 60,
                steal: 30,
            });
            v.disk = Some((5_000, 10_000));
            v.nic = Some((6_000, 2_000));
            v.disk_io = Some(DiskIoTime { ios: 140, ms: 250 });
        });
        f.sampler.tick().await;
        let samples = node_samples(&f.store);
        assert_eq!(samples.len(), 1);
        let s = &samples[0];
        assert_eq!(s.cpu, Some(50.0));
        // 계획 111-3: steal 30/1000, iowait 50/1000, I/O 40개에 200ms
        assert_eq!((s.cpu_steal, s.cpu_iowait), (Some(3.0), Some(5.0)));
        assert_eq!(s.disk_latency_ms, Some(5.0));
        assert_eq!(
            (s.mem_used_mib, s.mem_total_mib),
            (Some(1_000), Some(4_000))
        );
        assert_eq!(
            (s.disk_read_bps, s.disk_write_bps),
            (Some(1_000.0), Some(2_000.0))
        );
        assert_eq!((s.net_rx_bps, s.net_tx_bps), (Some(1_000.0), Some(0.0)));
        assert_eq!((s.fs_used_mib, s.fs_total_mib), (Some(10), Some(100)));
        assert!((s.t - now_ms()).abs() < 60_000);

        // NIC 카운터가 줄면(32비트 카운터가 넘침) 이번 점 없이 기준을 다시 잡는다.
        tokio::time::advance(INTERVAL).await;
        f.probe.set(|v| v.nic = Some((10, 2_000)));
        f.sampler.tick().await;
        assert_eq!(node_samples(&f.store).len(), 1);
        tokio::time::advance(INTERVAL).await;
        f.probe.set(|v| v.nic = Some((5_010, 2_000)));
        f.sampler.tick().await;
        let samples = node_samples(&f.store);
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[1].net_rx_bps, Some(1_000.0));
        // 못 읽은 값은 `null`이다.
        assert_eq!(samples[1].disk_read_bps, Some(0.0));
        f.probe.set(|v| v.disk = None);
        tokio::time::advance(INTERVAL).await;
        f.sampler.tick().await;
        assert_eq!(node_samples(&f.store)[2].disk_read_bps, None);
    }

    fn counters(bytes: u64, errors: u64) -> IfaceCounters {
        IfaceCounters {
            rx_bytes: bytes,
            tx_bytes: bytes * 2,
            rx_errors: errors,
            tx_errors: errors * 2,
            rx_dropped: errors * 3,
            tx_dropped: errors * 4,
        }
    }

    /// 계획 93-2: 탄소율은 W × 그 순간의 강도 ÷ 1000(g/h), 설정이 없으면 없다.
    #[tokio::test]
    async fn co2_rate_uses_the_intensity_at_the_sample_time() {
        use orbivisor_types::backup_job::Weekday;
        use orbivisor_types::energy::{CarbonSchedule, CarbonSettings, EnergySettings};
        use orbivisor_types::resource::Resource;
        let f = fixture().await;
        // 2026-12-07(월) 10:00Z
        let t = 1_796_637_600_000;
        assert_eq!(co2_rate(&f.cluster, 500.0, t), None);
        f.cluster
            .create(&Resource::new(SETTINGS_NAME, SettingsSpec::default()))
            .await
            .unwrap();
        let mut settings = f
            .cluster
            .get_by_name::<SettingsSpec>(SETTINGS_NAME)
            .unwrap()
            .unwrap();
        // 탄소 설정 없는 에너지(DPM만)도 없음
        assert_eq!(co2_rate(&f.cluster, 500.0, t), None);
        settings.spec.energy = Some(EnergySettings {
            carbon: Some(CarbonSettings {
                intensity_g_per_kwh: 400,
                schedule: vec![CarbonSchedule {
                    days: vec![Weekday::Mon],
                    from: "09:00".into(),
                    until: "11:00".into(),
                    intensity_g_per_kwh: 600,
                }],
                ..CarbonSettings::default()
            }),
            dpm: None,
        });
        f.cluster
            .update_spec(
                settings.id,
                Some(settings.revision),
                settings.labels.clone(),
                &settings.spec,
            )
            .await
            .unwrap();
        assert_eq!(co2_rate(&f.cluster, 500.0, t), Some(300.0));
        assert_eq!(co2_rate(&f.cluster, 500.0, t + 3_600_000), Some(200.0));
    }

    fn iface(name: &str, kind: InterfaceKind) -> NodeInterface {
        NodeInterface {
            name: name.into(),
            kind,
            state: "up".into(),
            carrier: Some(true),
            speed_mbps: None,
            mac: None,
            master: None,
            addresses: vec![],
            bond: None,
            mtu: None,
            parent: None,
            vlan_id: None,
            lldp: None,
            admin_up: None,
        }
    }

    /// 계획 75: 대상은 이더넷·본딩·VLAN·브리지(veth·dummy·그 밖 제외), 64개까지(순서 그대로).
    /// 계획 93-1: 노드 W를 VM에 나눈다 — 바쁜 몫은 CPU 시간 비, 유휴 몫은 할당 메모리 비, VM 합 ≤ 노드 W. 노드 W를 모르면
    /// 싣지 않는다.
    #[test]
    fn vm_samples_carry_their_power_share() {
        let blank = || VmSample {
            t: 0,
            cpu: None,
            mem_rss_mib: None,
            disk_read_bps: None,
            disk_write_bps: None,
            disk_read_iops: None,
            disk_write_iops: None,
            net_rx_bps: None,
            net_tx_bps: None,
            power_w: None,
            gpus: Vec::new(),
            cpu_wait: None,
            memory: None,
            disk_latency_ms: None,
        };
        let mut vms = vec![
            (blank(), Some(2_000_000_000), 8_192),
            (blank(), Some(0), 8_192),
            (blank(), None, 8_192),
        ];
        apply_shares(None, &mut vms);
        assert!(vms.iter().all(|v| v.0.power_w.is_none()));
        // 노드 200 W, 유휴 100 W, 호스트 CPU 4 s(틱 400), 메모리 32 GiB
        let base = ShareBase {
            node_w: 200.0,
            idle_w: Some(100.0),
            host_cpu_ns: 400 * (1_000_000_000 / PROC_STAT_HZ),
            node_mem_mib: 32_768,
            estimated: false,
        };
        apply_shares(Some(base), &mut vms);
        assert_eq!(vms[0].0.power_w, Some(50.0 + 25.0));
        assert_eq!(vms[1].0.power_w, Some(25.0));
        // 기준이 없는 VM(막 켜짐)은 몫이 없다
        assert_eq!(vms[2].0.power_w, None);
        let sum: f64 = vms.iter().filter_map(|v| v.0.power_w).sum();
        assert!(sum <= 200.0);
    }

    /// 계획 93-3: 계량기 읽기에 같은 몫(mW)과 추정 여부를 단다. 몫이 없는 VM은 없음.
    #[test]
    fn meter_readings_carry_the_power_share() {
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let mut readings = vec![
            Reading {
                vm: a,
                ..Reading::default()
            },
            Reading {
                vm: b,
                ..Reading::default()
            },
        ];
        meter_power(&mut readings, &HashMap::from([(a, 75.0004)]), true);
        assert_eq!(
            (readings[0].power_mw, readings[0].power_estimated),
            (Some(75_000), true)
        );
        assert_eq!(
            (readings[1].power_mw, readings[1].power_estimated),
            (None, false)
        );
    }

    #[test]
    fn iface_targets_are_physical_bond_vlan_and_bridge() {
        let list = [
            iface("eno1", InterfaceKind::Ethernet),
            iface("veth1", InterfaceKind::Veth),
            iface("bond0", InterfaceKind::Bond),
            iface("dummy0", InterfaceKind::Dummy),
            iface("bond0.100", InterfaceKind::Vlan),
            iface("vmbr0", InterfaceKind::Bridge),
            iface("vxlan9", InterfaceKind::Other),
        ];
        assert_eq!(
            iface_targets(&list),
            ["eno1", "bond0", "bond0.100", "vmbr0"]
        );
        let many: Vec<_> = (0..MAX_IFACE_SAMPLES + 6)
            .map(|i| iface(&format!("eth{i}"), InterfaceKind::Ethernet))
            .collect();
        let targets = iface_targets(&many);
        assert_eq!(targets.len(), MAX_IFACE_SAMPLES);
        assert_eq!(
            targets.last().unwrap(),
            &format!("eth{}", MAX_IFACE_SAMPLES - 1)
        );
    }

    /// 계획 82: 경보 지표 `net_errors`는 이더넷 포트의 받기·보내기 오류 합/초다(본딩·VLAN·브리지는 다시 세므로 뺀다).
    /// 값이 있는 이더넷 표본이 없으면 없다.
    #[test]
    fn net_errors_count_ethernet_ports_only() {
        let s = |name: &str, rx: Option<u64>, tx: Option<u64>| IfaceSample {
            name: name.into(),
            rx_bps: None,
            tx_bps: None,
            rx_errors: rx,
            tx_errors: tx,
            rx_dropped: None,
            tx_dropped: None,
        };
        let samples = [
            s("eno1", Some(3), Some(2)),
            s("eno2", Some(5), Some(0)),
            s("bond0", Some(8), Some(2)),
            s("eno3", None, None),
        ];
        let eth: Vec<String> = ["eno1", "eno2", "eno3"].map(String::from).to_vec();
        assert_eq!(physical_errors(&samples, &eth, 5.0), Some(2.0));
        assert_eq!(physical_errors(&samples[2..], &eth, 5.0), None);
        assert_eq!(physical_errors(&samples, &eth, 0.0), None);
    }

    /// 계획 75: 바이트는 초당, 오류·버림은 늘어난 수. 처음 본·사라진 인터페이스는 값이 없고, 되감긴 카운터는 그 값만 없다.
    /// 두 번 다 읽지 못한 인터페이스는 뺀다.
    #[test]
    fn iface_samples_are_deltas() {
        let prev = vec![
            ("eno1".to_string(), Some(counters(1_000, 1))),
            ("eno2".to_string(), Some(counters(1_000, 1))),
            ("bond0".to_string(), Some(counters(5_000, 0))),
            ("gone".to_string(), Some(counters(0, 0))),
            ("never".to_string(), None),
        ];
        let mut wrapped = counters(9_000, 0);
        wrapped.rx_bytes = 10;
        let now = vec![
            ("eno1".to_string(), Some(counters(6_000, 4))),
            ("eno2".to_string(), Some(counters(1_000, 1))),
            ("bond0".to_string(), Some(wrapped)),
            ("gone".to_string(), None),
            ("never".to_string(), None),
            ("new0".to_string(), Some(counters(1, 1))),
        ];
        let got = iface_samples(&prev, &now, 5.0);
        let names: Vec<&str> = got.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["eno1", "eno2", "bond0", "gone", "new0"]);
        assert_eq!(
            got[0],
            IfaceSample {
                name: "eno1".into(),
                rx_bps: Some(1_000.0),
                tx_bps: Some(2_000.0),
                rx_errors: Some(3),
                tx_errors: Some(6),
                rx_dropped: Some(9),
                tx_dropped: Some(12),
            }
        );
        assert_eq!(
            (got[1].rx_bps, got[1].rx_errors, got[1].tx_dropped),
            (Some(0.0), Some(0), Some(0))
        );
        // 받기 바이트만 되감겼다.
        assert_eq!((got[2].rx_bps, got[2].tx_bps), (None, Some(1_600.0)));
        assert_eq!(got[2].rx_errors, Some(0));
        let empty = |s: &IfaceSample| {
            [s.rx_bps, s.tx_bps].iter().all(Option::is_none)
                && [s.rx_errors, s.tx_errors, s.rx_dropped, s.tx_dropped]
                    .iter()
                    .all(Option::is_none)
        };
        assert!(empty(&got[3]) && empty(&got[4]));
        // 걸린 시간이 없으면 값이 없다.
        assert!(iface_samples(&prev, &now, 0.0).iter().all(empty));
    }

    /// 계획 75: 노드 점에 이 노드 상태의 인터페이스별 값이 달리고, 저장소에는 마지막 점에만 남는다.
    #[tokio::test]
    async fn node_samples_carry_interface_rates() {
        let mut f = fixture().await;
        let mut me: orbivisor_types::node::Node = Resource::new(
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
        me.id = f.cluster.id().0;
        me.status.interfaces = vec![
            iface("eno1", InterfaceKind::Ethernet),
            iface("veth1", InterfaceKind::Veth),
        ];
        f.cluster.create(&me).await.unwrap();
        tokio::time::pause();
        f.probe.set(|v| {
            v.cpu = Some(CpuTimes::default());
            v.ifaces.insert("eno1".into(), counters(0, 0));
            v.ifaces.insert("veth1".into(), counters(0, 0));
        });
        f.sampler.tick().await;
        tokio::time::advance(INTERVAL).await;
        f.probe.set(|v| {
            v.ifaces.insert("eno1".into(), counters(50_000, 2));
            v.ifaces.insert("veth1".into(), counters(50_000, 2));
        });
        f.sampler.tick().await;
        let samples = node_samples(&f.store);
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].interfaces.len(), 1);
        let eno1 = &samples[0].interfaces[0];
        assert_eq!(eno1.name, "eno1");
        assert_eq!((eno1.rx_bps, eno1.tx_bps), (Some(10_000.0), Some(20_000.0)));
        assert_eq!((eno1.rx_errors, eno1.tx_dropped), (Some(2), Some(8)));

        tokio::time::advance(INTERVAL).await;
        f.sampler.tick().await;
        let samples = node_samples(&f.store);
        assert_eq!(samples.len(), 2);
        assert!(samples[0].interfaces.is_empty());
        assert_eq!(samples[1].interfaces[0].rx_bps, Some(0.0));
    }

    #[tokio::test]
    async fn vm_rates_start_on_the_second_tick() {
        let mut f = fixture().await;
        let id = running_vm(&f).await;
        tokio::time::pause();
        set_vm(&f, id, 0, disk(0, 0), (0, 0));
        let pid = pid_of(&f.hv, id);
        f.probe.set(|v| {
            v.run_delay.insert(pid, 1_000);
            v.vm_memory = Some(VmMemory::default());
        });
        f.sampler.tick().await;
        assert!(vm_samples(&f.store, id).is_empty());

        tokio::time::advance(INTERVAL).await;
        // vCPU 2개 중 하나가 5초 내내 바빴다. 스레드들이 2.5초 CPU를 기다렸다(계획 111-3).
        set_vm(&f, id, 5_000_000_000, disk(50_000, 50), (1_000, 3_000));
        f.probe.set(|v| {
            v.run_delay.insert(pid, 2_500_001_000);
            v.vm_memory = Some(VmMemory {
                compressed: 3 << 20,
                swapped: 1 << 20,
                refaults: 5_000,
            });
        });
        f.sampler.tick().await;
        let samples = vm_samples(&f.store, id);
        assert_eq!(samples.len(), 1);
        let s = &samples[0];
        assert_eq!(s.cpu, Some(50.0));
        assert_eq!(s.mem_rss_mib, Some(300));
        assert_eq!(
            (s.disk_read_bps, s.disk_write_bps),
            (Some(10_000.0), Some(20_000.0))
        );
        assert_eq!(
            (s.disk_read_iops, s.disk_write_iops),
            (Some(10.0), Some(20.0))
        );
        // 게스트 기준: 받기는 tap의 보내기(두 tap 합)다.
        assert_eq!((s.net_rx_bps, s.net_tx_bps), (Some(1_200.0), Some(400.0)));
        // 계획 111-3: I/O 150개에 300ms → 2ms, 기다림 2.5초/5초 ÷ vCPU 2 → 25 %
        assert_eq!(s.disk_latency_ms, Some(2.0));
        assert_eq!(s.cpu_wait, Some(25.0));
        // 계획 188
        assert_eq!(
            s.memory,
            Some(VmReclaimSample {
                compressed_mib: 3,
                swapped_mib: 1,
                balloon_mib: 0,
                refault_bps: Some(1_000.0),
            })
        );
    }

    /// Q-1999: 되읽던 VM이 모두 되읽고 나면 0을 적는다(적지 않으면 되읽기 경보가 "모름"이 되어 풀리지 않는다). 되찾은 적이 없는 VM의
    /// 표본에는 적지 않는다.
    #[tokio::test]
    async fn refaults_end_with_a_zero() {
        use orbivisor_types::alert::VmAlertMetric;
        let mut f = fixture().await;
        let id = running_vm(&f).await;
        tokio::time::pause();
        let mut seen = Vec::new();
        for (swapped, refaults) in [(0, 0), (0, 0), (1 << 20, 5_000), (0, 5_000)] {
            set_vm(&f, id, 0, disk(0, 0), (0, 0));
            f.probe.set(|v| {
                v.vm_memory = Some(VmMemory {
                    swapped,
                    refaults,
                    ..Default::default()
                });
            });
            f.sampler.tick().await;
            let last = vm_samples(&f.store, id).pop();
            seen.push(last.and_then(|s| VmAlertMetric::MemRefault.read(&s)));
            tokio::time::advance(INTERVAL).await;
        }
        assert_eq!(seen, [None, None, Some(1_000.0), Some(0.0)]);
    }

    /// 틱마다 저장소의 부하 요약을 리스 갱신에 실을 값으로 둔다.
    #[tokio::test]
    async fn each_tick_hands_the_load_summary_to_the_lease() {
        let mut f = fixture().await;
        let id = running_vm(&f).await;
        tokio::time::pause();
        f.probe.set(|v| {
            v.cpu = Some(CpuTimes {
                busy: 100,
                total: 1_000,
                ..Default::default()
            });
            v.memory = Some((1_000, 4_000));
        });
        set_vm(&f, id, 0, disk(0, 0), (0, 0));
        f.sampler.tick().await;
        // 첫 측정은 점이 없어 빈 요약이므로 싣지 않는다.
        assert_eq!(f.cluster.lease_load(), None);

        tokio::time::advance(INTERVAL).await;
        f.probe.set(|v| {
            v.cpu = Some(CpuTimes {
                busy: 350,
                total: 2_000,
                ..Default::default()
            })
        });
        set_vm(&f, id, 5_000_000_000, disk(0, 0), (0, 0));
        f.sampler.tick().await;
        assert_eq!(
            f.cluster.lease_load(),
            Some(LoadSummary {
                cpu1: Some(250),
                cpu5: Some(250),
                mem: Some(1_000),
                vms: vec![VmLoad {
                    id,
                    cpu: Some(500),
                    mem: Some(300),
                }],
            })
        );
    }

    /// 사용자 모드 NIC(`user`)는 tap이 없으므로 빼고 tap NIC만 합한다.
    #[tokio::test]
    async fn user_mode_nics_are_left_out_of_the_network_rates() {
        let mut f = fixture().await;
        let id = running_vm_on(&f, &["lan", "user"]).await;
        let only_tap0 = |f: &Fixture| {
            f.probe.set(|v| {
                v.taps.remove(&tap_name(id, 1));
            })
        };
        tokio::time::pause();
        set_vm(&f, id, 0, disk(0, 0), (0, 0));
        only_tap0(&f);
        f.sampler.tick().await;
        tokio::time::advance(INTERVAL).await;
        set_vm(&f, id, 0, disk(0, 0), (1_000, 3_000));
        only_tap0(&f);
        f.sampler.tick().await;
        let s = vm_samples(&f.store, id).pop().unwrap();
        assert_eq!((s.net_rx_bps, s.net_tx_bps), (Some(600.0), Some(200.0)));
    }

    #[tokio::test]
    async fn vm_baseline_is_taken_again_when_the_pid_changes_or_a_counter_drops() {
        let mut f = fixture().await;
        let id = running_vm(&f).await;
        tokio::time::pause();
        set_vm(&f, id, 0, disk(0, 0), (0, 0));
        f.sampler.tick().await;
        tokio::time::advance(INTERVAL).await;
        set_vm(&f, id, 1_000_000_000, disk(1_000, 1), (0, 0));
        f.sampler.tick().await;
        assert_eq!(vm_samples(&f.store, id).len(), 1);

        // 다시 켜면 pid가 바뀐다. 카운터가 줄지 않았어도 이번 점은 없다(다른 프로세스의 값이다).
        f.hv.stop(id, StopMode::Force).await.unwrap();
        start(&f, id).await;
        tokio::time::advance(INTERVAL).await;
        set_vm(&f, id, 10_000_000_000, disk(2_000, 2), (0, 0));
        f.sampler.tick().await;
        assert_eq!(vm_samples(&f.store, id).len(), 1);
        tokio::time::advance(INTERVAL).await;
        set_vm(&f, id, 15_000_000_000, disk(2_500, 7), (0, 0));
        f.sampler.tick().await;
        let samples = vm_samples(&f.store, id);
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[1].cpu, Some(50.0));
        assert_eq!(samples[1].disk_read_bps, Some(100.0));

        // 카운터가 줄면 이번 점 없이 기준을 다시 잡는다.
        tokio::time::advance(INTERVAL).await;
        set_vm(&f, id, 16_000_000_000, disk(100, 1), (0, 0));
        f.sampler.tick().await;
        assert_eq!(vm_samples(&f.store, id).len(), 2);
        tokio::time::advance(INTERVAL).await;
        set_vm(&f, id, 17_000_000_000, disk(600, 2), (0, 0));
        f.sampler.tick().await;
        let samples = vm_samples(&f.store, id);
        assert_eq!(samples.len(), 3);
        assert_eq!(samples[2].disk_read_bps, Some(100.0));
    }

    #[tokio::test]
    async fn a_disk_stats_failure_nulls_only_the_disk_fields() {
        let mut f = fixture().await;
        let id = running_vm(&f).await;
        tokio::time::pause();
        set_vm(&f, id, 0, disk(0, 0), (0, 0));
        f.sampler.tick().await;
        f.hv.fail_disk_stats(id, true);
        tokio::time::advance(INTERVAL).await;
        set_vm(&f, id, 5_000_000_000, disk(1_000, 1), (500, 500));
        f.sampler.tick().await;
        let samples = vm_samples(&f.store, id);
        assert_eq!(samples.len(), 1);
        let s = &samples[0];
        assert_eq!(s.cpu, Some(50.0));
        assert_eq!(s.mem_rss_mib, Some(300));
        assert_eq!(s.net_rx_bps, Some(200.0));
        assert_eq!(
            (
                s.disk_read_bps,
                s.disk_write_bps,
                s.disk_read_iops,
                s.disk_write_iops
            ),
            (None, None, None, None)
        );
        // 경고는 10분에 한 번이다.
        let warned = f.sampler.disk_warned[&id];
        assert!(warned.is_some());
        tokio::time::advance(INTERVAL).await;
        f.sampler.tick().await;
        assert_eq!(f.sampler.disk_warned[&id], warned);
        tokio::time::advance(WARN_EVERY).await;
        f.sampler.tick().await;
        assert!(f.sampler.disk_warned[&id] > warned);

        // 다시 읽히면 그다음 점부터 디스크 값이 있다.
        f.hv.fail_disk_stats(id, false);
        tokio::time::advance(INTERVAL).await;
        f.sampler.tick().await;
        tokio::time::advance(INTERVAL).await;
        set_vm(&f, id, 5_000_000_000, disk(6_000, 1), (500, 500));
        f.sampler.tick().await;
        let last = vm_samples(&f.store, id).pop().unwrap();
        assert_eq!(last.disk_read_bps, Some(1_000.0));
    }

    /// `list()`가 오래 걸려도(응답 없는 VM) 마감은 그 뒤부터라 다른 VM의 점이 생긴다.
    #[tokio::test]
    async fn a_slow_list_does_not_use_up_the_vm_deadline() {
        let mut f = fixture().await;
        let id = running_vm(&f).await;
        tokio::time::pause();
        set_vm(&f, id, 0, disk(0, 0), (0, 0));
        f.sampler.tick().await;
        tokio::time::advance(INTERVAL).await;
        set_vm(&f, id, 5_000_000_000, disk(1_000, 1), (0, 0));
        f.hv.delay_lists(VM_TIMEOUT + Duration::from_secs(1));
        f.hv.delay_disk_stats(Duration::from_millis(10));
        f.sampler.tick().await;
        assert_eq!(vm_samples(&f.store, id).len(), 1);
    }

    /// VM 점의 벽시계 `t`는 `list()`가 끝난 뒤의 시각이다(노드 점은 측정 시작 시각).
    #[tokio::test]
    async fn vm_sample_time_is_taken_after_the_list() {
        let mut f = fixture().await;
        let id = running_vm(&f).await;
        f.probe.set(|v| v.memory = Some((1, 2)));
        set_vm(&f, id, 0, disk(0, 0), (0, 0));
        // 실제 시간으로 기다린다(벽시계는 `tokio::time::pause`로 멈추지 않는다).
        f.hv.delay_lists(Duration::from_millis(200));
        f.sampler.tick().await;
        f.sampler.tick().await;
        let node_t = node_samples(&f.store).pop().unwrap().t;
        let vm_t = vm_samples(&f.store, id).pop().unwrap().t;
        assert!(vm_t - node_t >= 200, "node {node_t}, vm {vm_t}");
    }

    /// 프로세스·tap은 `disk_stats`를 기다리기 전에 읽는다. QMP가 늦게 답해도 CPU 비율은 측정 간격으로,
    /// 디스크 비율은 응답 시각의 간격으로 나눈다.
    #[tokio::test]
    async fn a_slow_disk_stats_answer_does_not_skew_the_rates() {
        let mut f = fixture().await;
        let id = running_vm(&f).await;
        tokio::time::pause();
        set_vm(&f, id, 0, disk(0, 0), (0, 0));
        f.sampler.tick().await;
        tokio::time::advance(INTERVAL).await;
        set_vm(&f, id, 5_000_000_000, disk(5_900, 5), (0, 0));
        f.hv.delay_disk_stats(Duration::from_millis(900));
        let started = Instant::now();
        f.sampler.tick().await;
        assert_eq!(
            f.probe.0.lock().unwrap().process_calls.last(),
            Some(&started)
        );
        let s = vm_samples(&f.store, id).pop().unwrap();
        assert_eq!(s.cpu, Some(50.0));
        // 디스크 응답은 0초 뒤와 0.9초 뒤라 5.9초 사이의 증가다.
        assert_near(s.disk_read_bps, 1_000.0);
    }

    /// QMP 응답 지연이 측정마다 다르면 디스크 비율은 응답 시각의 차이로 나눈다(CPU는 측정 시작의 차이).
    #[tokio::test]
    async fn disk_rates_use_the_disk_answer_times() {
        let mut f = fixture().await;
        let id = running_vm(&f).await;
        tokio::time::pause();
        set_vm(&f, id, 0, disk(0, 0), (0, 0));
        f.hv.delay_disk_stats(Duration::from_millis(900));
        f.sampler.tick().await;
        // 다음 측정은 처음 측정을 시작하고 5초 뒤다.
        tokio::time::advance(INTERVAL - Duration::from_millis(900)).await;
        set_vm(&f, id, 5_000_000_000, disk(4_200, 0), (0, 0));
        f.hv.delay_disk_stats(Duration::from_millis(100));
        f.sampler.tick().await;
        let s = vm_samples(&f.store, id).pop().unwrap();
        assert_near(s.cpu, 50.0);
        // 디스크 응답은 0.9초 뒤와 5.1초 뒤다.
        assert_near(s.disk_read_bps, 1_000.0);
    }

    /// `want`와 0.1% 안이다(tokio 타이머가 기다림을 밀리초로 올려 시각이 1ms쯤 밀린다).
    fn assert_near(got: Option<f64>, want: f64) {
        let got = got.unwrap();
        assert!((got - want).abs() < want * 1e-3, "{got} != {want}");
    }

    #[tokio::test]
    async fn counters_of_vanished_vms_are_dropped() {
        let mut f = fixture().await;
        let id = running_vm(&f).await;
        tokio::time::pause();
        set_vm(&f, id, 0, disk(0, 0), (0, 0));
        f.sampler.tick().await;
        assert!(f.sampler.vms.contains_key(&id));
        f.hv.stop(id, StopMode::Force).await.unwrap();
        tokio::time::advance(INTERVAL).await;
        f.sampler.tick().await;
        assert!(f.sampler.vms.is_empty());
        assert!(f.sampler.disk_warned.is_empty());
    }

    /// VM이 클러스터에 없으면(스펙을 모름) vCPU·NIC 수를 몰라 CPU와 네트워크가 `null`이다.
    #[tokio::test]
    async fn a_vm_without_a_spec_has_no_cpu_or_network() {
        let mut f = fixture().await;
        let id = Uuid::now_v7();
        start(&f, id).await;
        tokio::time::pause();
        set_vm(&f, id, 0, disk(0, 0), (0, 0));
        f.sampler.tick().await;
        tokio::time::advance(INTERVAL).await;
        set_vm(&f, id, 1_000_000_000, disk(5_000, 0), (10, 10));
        f.sampler.tick().await;
        let s = vm_samples(&f.store, id).pop().unwrap();
        assert_eq!((s.cpu, s.net_rx_bps, s.net_tx_bps), (None, None, None));
        assert_eq!(s.mem_rss_mib, Some(300));
        assert_eq!(s.disk_read_bps, Some(1_000.0));
    }

    #[tokio::test]
    async fn spawned_sampler_samples_every_five_seconds_until_shut_down() {
        let f = fixture().await;
        tokio::time::pause();
        f.probe.set(|v| v.memory = Some((1, 2)));
        let sampler = MetricsSampler::spawn(
            f.hv.clone(),
            f.probe.clone(),
            f.cluster.clone(),
            PathBuf::from("/"),
            f.store.clone(),
            None,
            None,
            None,
            None,
        );
        // 첫 측정은 곧바로(기준만), 그다음은 5초 뒤다.
        tokio::time::sleep(INTERVAL / 2).await;
        assert!(node_samples(&f.store).is_empty());
        tokio::time::sleep(INTERVAL).await;
        assert_eq!(node_samples(&f.store).len(), 1);
        tokio::time::sleep(INTERVAL).await;
        assert_eq!(node_samples(&f.store).len(), 2);
        sampler.shutdown().await;
        tokio::time::sleep(INTERVAL * 2).await;
        assert_eq!(node_samples(&f.store).len(), 2);
    }

    /// 계획 87-3: 계량기가 있으면 표본기의 같은 읽기를 넘긴다 — 게스트 기준 방향, 사용자 모드 NIC는 `no_tap`. 차트 점은 그대로.
    #[tokio::test]
    async fn the_sampler_feeds_the_meter_with_the_same_reads() {
        use orbivisor_types::metering::Quality;
        let mut f = fixture().await;
        let dir = tempfile::tempdir().unwrap();
        let meter = Arc::new(Collector::open(
            f.cluster.id().0,
            dir.path(),
            crate::metering::now_ms(),
        ));
        meter.set_enabled(true, crate::metering::now_ms());
        f.sampler.meter = Some(meter.clone());
        let id = running_vm_on(&f, &["lan", USER_NETWORK]).await;
        // 읽기 시각은 ms라 같은 ms의 두 읽기는 늦은 표본으로 버린다(실제 tick은 5초 간격).
        let pause = || tokio::time::sleep(Duration::from_millis(5));
        set_vm(&f, id, 1_000_000_000, disk(4096, 1), (100, 900));
        f.sampler.tick().await;
        pause().await;
        set_vm(&f, id, 3_000_000_000, disk(8192, 3), (150, 1_000));
        f.sampler.tick().await;
        // 차트 점은 계량기와 상관없이 하나
        assert_eq!(vm_samples(&f.store, id).len(), 1);
        let slots = meter.open_usage(&[id]);
        assert_eq!(slots.len(), 1, "{slots:?}");
        let s = &slots[0];
        // QEMU가 계량기를 켠 뒤에 켜졌으므로(가짜 탐침은 켠 시각을 모른다 → 기준만) 두 번째 읽기의 차이만
        assert_eq!(s.cpu_ns, 2_000_000_000);
        assert_eq!(s.disk_read_bytes, 4096);
        // tap 하나(NIC 0)만 tap이 있다: 호스트 tx(보낸) 100 = 게스트 rx
        assert_eq!((s.net_rx_bytes, s.net_tx_bytes), (100, 50));
        assert!(s.quality.has(Quality::NO_TAP));
        // 마지막 읽기(끄기 직전)도 같은 읽기로
        let reader = crate::metering::Meter::new(
            meter.clone(),
            Arc::new(LiveReader {
                hv: f.hv.clone(),
                probe: f.probe.clone(),
                cluster: f.cluster.clone(),
            }),
        );
        pause().await;
        set_vm(&f, id, 4_000_000_000, disk(8192, 3), (150, 1_000));
        orbivisor_driver::FinalRead::final_read(&reader, id).await;
        assert_eq!(meter.open_usage(&[id])[0].cpu_ns, 3_000_000_000);
    }

    /// 표본기 tick 시간(계획 87-3 완료 기준 "+5 % 이하"): VM 100개(tap 둘·디스크)를 가짜 `/proc`·`/sys`(실제 파일 읽기)로 재며
    /// 계량기 없음·있음을 번갈아 잰다. 릴리스로 돌린다:
    /// `cargo test --release -p orbivisord --bin orbivisord tick_time_with_the_meter -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn tick_time_with_the_meter() {
        use super::super::host::LinuxProbe;
        const VMS: usize = 100;
        const ROUNDS: usize = 200;
        let f = fixture().await;
        let root = tempfile::tempdir().unwrap();
        let write = |path: String, text: String| {
            let path = root.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "proc/stat".into(),
            "cpu  1 2 3 4 5 6 7 8\nbtime 1700000000\n".into(),
        );
        // 호스트의 다른 장치도 있는 `/proc/net/dev`(실제 노드처럼 tap 말고도 수십 개)
        let mut net_dev = String::from("Inter-| head\n face | head\n");
        for i in 0..50 {
            net_dev += &format!("  eth{i}: 1 2 0 0 0 0 0 0 3 4 0 0 0 0 0 0\n");
        }
        let mut ids = Vec::new();
        for i in 0..VMS {
            let id = running_vm_named(&f, &format!("vm-{i}"), &["lan", "lan"]).await;
            let pid = pid_of(&f.hv, id);
            write(
                format!("proc/{pid}/stat"),
                format!("{pid} (qemu) S 1 1 1 0 -1 0 0 0 0 0 {i} 5 0 0 20 0 1 0 999 1 1\n"),
            );
            write(format!("proc/{pid}/status"), "VmRSS:\t 1024 kB\n".into());
            for n in 0..2 {
                let tap = tap_name(id, n);
                // 87-3 앞의 읽기(바이트 두 파일)를 견주려고 둔다.
                for (c, v) in [("rx_bytes", 1000), ("tx_bytes", 2000)] {
                    write(
                        format!("sys/class/net/{tap}/statistics/{c}"),
                        format!("{v}\n"),
                    );
                }
                write(
                    format!("sys/class/net/{tap}/ifindex"),
                    format!("{}\n", 10 + n),
                );
                net_dev += &format!("  {tap}: 1000 10 0 0 0 0 0 0 2000 20 0 0 0 0 0 0\n");
            }
            f.hv.set_disk_stats(id, disk(4096, 1));
            ids.push(id);
        }
        write("proc/net/dev".into(), net_dev);
        let probe: Arc<dyn HostProbe> = Arc::new(LinuxProbe::with_root(root.path()));
        let dir = tempfile::tempdir().unwrap();
        let meter = Arc::new(Collector::open(f.cluster.id().0, dir.path(), 0));
        meter.set_enabled(true, 0);
        let mut without = Sampler::new(
            f.hv.clone(),
            probe.clone(),
            f.cluster.clone(),
            root.path().to_path_buf(),
            Arc::new(MetricsStore::default()),
        );
        let mut with = Sampler::new(
            f.hv.clone(),
            probe.clone(),
            f.cluster.clone(),
            root.path().to_path_buf(),
            Arc::new(MetricsStore::default()),
        );
        with.meter = Some(meter.clone());
        let (mut a, mut b) = (Vec::new(), Vec::new());
        for _ in 0..ROUNDS {
            let t = std::time::Instant::now();
            without.tick().await;
            a.push(t.elapsed());
            let t = std::time::Instant::now();
            with.tick().await;
            b.push(t.elapsed());
        }
        a.sort();
        b.sort();
        let (a, b) = (a[ROUNDS / 2], b[ROUNDS / 2]);
        let overhead = b.as_secs_f64() / a.as_secs_f64() - 1.0;
        // tap 읽기 한 tick 몫(tap 200개): 87-3 앞(tap마다 바이트 두 파일) vs 지금(`/proc/net/dev` 한 번 + tap마다 ifindex)
        let linux = LinuxProbe::with_root(root.path());
        let taps: Vec<String> = ids
            .iter()
            .flat_map(|id| [tap_name(*id, 0), tap_name(*id, 1)])
            .collect();
        let n = 200;
        let t = std::time::Instant::now();
        for _ in 0..n {
            for tap in &taps {
                for c in ["rx_bytes", "tx_bytes"] {
                    let path = root
                        .path()
                        .join(format!("sys/class/net/{tap}/statistics/{c}"));
                    std::hint::black_box(std::fs::read_to_string(path).unwrap());
                }
            }
        }
        let before = t.elapsed() / n;
        let t = std::time::Instant::now();
        for _ in 0..n {
            linux.forget_net_dev();
            for tap in &taps {
                std::hint::black_box(linux.tap_counters(tap).unwrap());
            }
        }
        let now = t.elapsed() / n;
        let reads = (now.as_secs_f64() - before.as_secs_f64()) / a.as_secs_f64();
        println!(
            "tick with {VMS} VMs: without meter {a:?}, with meter {b:?} (+{:.2} %); tap reads per tick: before {before:?}, now {now:?} ({:+.2} % of a tick)",
            overhead * 100.0,
            reads * 100.0
        );
        assert!(!meter.open_usage(&[]).is_empty() || ROUNDS < 2);
        if !cfg!(debug_assertions) {
            assert!(
                overhead <= 0.05,
                "the meter adds {:.2} % to a tick",
                overhead * 100.0
            );
        }
    }
}
