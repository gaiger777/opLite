//! 지표 기록(계획 60 §5·§6·§7): 메모리 저장소의 5초 점을 분마다 RRD 파일([`Rrd`])로 옮기고, 다시 시작하면 지난
//! 1시간을 저장소에 되살리고, 범위 조회(`ReadMetricsHistory`)에 답하고, VM 기록을 VM의 새 주인 노드에 밀어 넘기고
//! (`PushMetricsHistory`), 지운 VM·풀의 파일을 지운다.
//!
//! 파일은 `{data_dir}/metrics`(`node.rrd`, `vm/{id}.rrd`, `pool/{id}.rrd`)에 있고 핸들은 연 채 둔다. 계획 81의 할당·
//! 프로비전은 같은 모양으로 `alloc/` 아래, 계획 93-2의 노드 전력은 `power/node.rrd`, 계획 94-6의 GPU는 `gpu/<주소>.rrd`·
//! `vm-gpu/<id>.rrd`에 따로 둔다(앞 판이 기존 파일을 그대로 읽게). 파일 IO는 막히는
//! 호출이므로 비동기 쪽([`HistoryWriter`], 노드 간 서버)은 `spawn_blocking`에서 부른다.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use orbivisor_cluster::Cluster;
use orbivisor_cluster::types::NodeId;
use orbivisor_cluster::watch::{Watch, WatchEvent};
use orbivisor_peer::{HistoryError, MAX_HISTORY_BYTES, Peers};
use orbivisor_types::capacity::placed_on;
use orbivisor_types::clock::Clock;
use orbivisor_types::hotplug::allocated_memory_mib;
use orbivisor_types::load_balancer::LoadBalancerSpec;
use orbivisor_types::metrics::{
    Cf, HistoryQuery, HistoryReply, HistoryScope, LbMemberRate, MetricField, NodeSample, Tier,
    TopVm, VmSample, alloc_values, pool_values, prov_values, vm_gpu_values,
};
use orbivisor_types::metrics_math::{
    Agg, bucket_window, choose_tier, downsample, group_size, merge_top, percentiles, stats, to_cf,
};
use orbivisor_types::node::{CAPACITY_FORECAST, GPU, METRICS_HISTORY, NodeSpec};
use orbivisor_types::numa::CpuPolicy;
use orbivisor_types::resource::Kind;
use orbivisor_types::storage::{StoragePool, StoragePoolSpec, Volume, VolumeSpec, is_shared};
use orbivisor_types::task::TaskSpec;
use orbivisor_types::vm::{Vm, VmSpec};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

use super::rrd::{self, Append, EXT, Opened, Rrd, SeriesKind};
use super::store::{Marks, MetricsStore};

/// `{data_dir}` 아래 기록 디렉터리
pub const DIR: &str = "metrics";
/// 기록 주기(설정 `[metrics] flush_secs`)의 기본값·범위(초)
pub const DEFAULT_FLUSH_SECS: u64 = 60;
pub const MIN_FLUSH_SECS: u64 = 60;
pub const MAX_FLUSH_SECS: u64 = 600;
/// VM 기록을 주인 노드에 밀어 넘기고 지운 VM·풀의 파일을 정리하는 주기(설계 §6)
pub const SCAN_INTERVAL: Duration = Duration::from_secs(600);
/// 이 노드의 VM이 바뀐 것(떠남, 지움)을 본 뒤 정리를 앞당겨 하기까지 기다리는 시간. 라이브 마이그레이션이 끝난 뒤
/// 원본 QEMU가 멈추고 마지막 점이 기록될 때까지 둔다.
pub const SCAN_AFTER_CHANGE: Duration = Duration::from_secs(30);
/// 시작한 뒤 첫 정리까지(클러스터 상태가 따라잡을 때까지). 첫 정리는 지울 후보만 모은다.
pub const FIRST_SCAN: Duration = Duration::from_secs(60);
/// 한 번에 열어 두는 파일 수. 넘으면 가장 오래 쓰지 않은 VM·풀 파일을 닫는다.
pub const MAX_OPEN: usize = 4096;
/// VM의 마지막 점이 이만큼(ms) 안이면 아직 이 노드에서 재는 중이라 밀어 넘기지도 지우지도 않는다.
pub const BUSY_MS: i64 = 30_000;
/// 밀어 넘기기 한 번을 기다리는 시간
const PUSH_TIMEOUT: Duration = Duration::from_secs(30);
/// 정리 한 차례의 밀어 넘기기를 모두 기다리는 시간(넘으면 남은 것은 다음 차례에 한다)
pub const PUSH_DEADLINE: Duration = Duration::from_secs(120);
/// 동시에 밀어 넘기는 수
const PUSH_CONCURRENCY: usize = 8;
/// 받는 쪽이 `Invalid`(받을 수 없는 파일)나 `Disabled`(기록을 끔)로 거절한 VM 기록을 다시 보내기까지 처음 기다리는
/// 시간. 거절할 때마다 두 배로 늘려 하루까지 기다린다(옛 RRD 형식의 노드나 기록을 끈 노드에 336 KiB를 10분마다 보내지
/// 않게). 기록을 끈 노드가 나중에 켜면 늦어도 하루 안에 넘어간다.
const REFUSED_BACKOFF: Duration = SCAN_INTERVAL;
const MAX_REFUSED_BACKOFF: Duration = Duration::from_secs(86_400);
/// 옆으로 옮긴 파일(`.corrupt`·`.vN`)과 남은 임시 파일(`.tmp`)을 지우는 나이
pub const ASIDE_KEEP: Duration = Duration::from_secs(30 * 86_400);
/// 정리의 리더 확인 읽기를 기다리는 시간
const SWEEP_READ_TIMEOUT: Duration = Duration::from_secs(10);
/// 기록은 주기 경계보다 이만큼 뒤에 한다(경계 바로 앞에 잰 점이 저장소에 들어오게).
const FLUSH_DELAY_MS: i64 = 1_000;
/// 같은 종류의 파일 오류(열기·쓰기·닫기·sync·commit)를 다시 경고하기까지(그 사이는 debug, 디스크가 차면 VM 파일마다
/// 분마다 경고해 같은 디스크의 로그를 채우지 않게)
const FAILURE_WARN_EVERY_MS: i64 = 600_000;

/// 기록 시리즈 하나
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    Node,
    Vm(Uuid),
    Pool(Uuid),
    /// 계획 81: 노드·VM 할당과 풀 프로비전(`alloc/` 아래 따로 둔 파일)
    NodeAlloc,
    VmAlloc(Uuid),
    PoolProv(Uuid),
    /// 계획 93-2: 노드 전력·탄소율(`power/node.rrd`)
    NodePower,
    /// 계획 94-6: 이 노드의 GPU 하나(`gpu/<주소>.rrd`)와 VM의 GPU 합(`vm-gpu/<id>.rrd`)
    Gpu(GpuAddr),
    VmGpu(Uuid),
    /// 계획 178: 부하 분산기의 통신(`lb/<id>.rrd`)·자동 확장(`lb-scale/<id>.rrd`)
    Lb(Uuid),
    LbScale(Uuid),
    LbProxy(Uuid),
}

/// GPU PCI 주소(`0000:41:00.0`)를 [`Key`]가 복사되게 숫자 하나로(도메인 16비트, 버스 8, 장치 5, 함수 3)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GpuAddr(u32);

impl GpuAddr {
    /// 소문자 `dddd:bb:ss.f`만 받는다(다시 글로 바꾸면 같은 글).
    pub fn parse(s: &str) -> Option<Self> {
        let (domain, rest) = s.split_once(':')?;
        let (bus, rest) = rest.split_once(':')?;
        let (slot, func) = rest.split_once('.')?;
        let hex = |v: &str, n: usize| {
            (v.len() == n)
                .then(|| u32::from_str_radix(v, 16).ok())
                .flatten()
        };
        let (d, b, sl, f) = (hex(domain, 4)?, hex(bus, 2)?, hex(slot, 2)?, hex(func, 1)?);
        let a = GpuAddr(d << 16 | b << 8 | sl << 3 | f);
        (sl < 32 && f < 8 && a.to_string() == s).then_some(a)
    }
}

impl std::fmt::Display for GpuAddr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let v = self.0;
        write!(
            f,
            "{:04x}:{:02x}:{:02x}.{:x}",
            v >> 16,
            (v >> 8) & 0xff,
            (v >> 3) & 0x1f,
            v & 7
        )
    }
}

impl Key {
    fn kind(self) -> SeriesKind {
        match self {
            Self::Node => SeriesKind::Node,
            Self::Vm(_) => SeriesKind::Vm,
            Self::Pool(_) => SeriesKind::Pool,
            Self::NodeAlloc => SeriesKind::NodeAlloc,
            Self::VmAlloc(_) => SeriesKind::VmAlloc,
            Self::PoolProv(_) => SeriesKind::PoolProv,
            Self::NodePower => SeriesKind::NodePower,
            Self::Gpu(_) => SeriesKind::Gpu,
            Self::VmGpu(_) => SeriesKind::VmGpu,
            Self::Lb(_) => SeriesKind::Lb,
            Self::LbScale(_) => SeriesKind::LbScale,
            Self::LbProxy(_) => SeriesKind::LbProxy,
        }
    }

    fn path(self, dir: &Path) -> PathBuf {
        match self {
            Self::Node => rrd::node_path(dir),
            Self::Vm(id) => rrd::vm_path(dir, id),
            Self::Pool(id) => rrd::pool_path(dir, id),
            Self::NodeAlloc => rrd::node_alloc_path(dir),
            Self::VmAlloc(id) => rrd::vm_alloc_path(dir, id),
            Self::PoolProv(id) => rrd::pool_prov_path(dir, id),
            Self::NodePower => rrd::node_power_path(dir),
            Self::Gpu(a) => rrd::gpu_path(dir, &a.to_string()),
            Self::VmGpu(id) => rrd::vm_gpu_path(dir, id),
            Self::Lb(id) => rrd::lb_path(dir, id),
            Self::LbScale(id) => rrd::lb_scale_path(dir, id),
            Self::LbProxy(id) => rrd::lb_proxy_path(dir, id),
        }
    }

    /// 이 시리즈 곁의 할당·프로비전·프록시 시리즈(노드·VM·풀·부하 분산기 기록에 함께 읽는다)
    fn alloc(self) -> Option<Key> {
        match self {
            Self::Node => Some(Self::NodeAlloc),
            Self::Vm(id) => Some(Self::VmAlloc(id)),
            Self::Pool(id) => Some(Self::PoolProv(id)),
            Self::Lb(id) => Some(Self::LbProxy(id)),
            _ => None,
        }
    }

    /// VM 기록이면 그 VM(밀어 넘기기)
    fn vm(self) -> Option<Uuid> {
        match self {
            Self::Vm(id) | Self::VmAlloc(id) | Self::VmGpu(id) => Some(id),
            _ => None,
        }
    }
}

type Handle = Arc<Mutex<Rrd>>;

struct Entry {
    rrd: Handle,
    /// 마지막으로 쓴 차례(작을수록 오래 쓰지 않음)
    used: u64,
}

#[derive(Default)]
struct Open {
    files: HashMap<Key, Entry>,
    tick: u64,
}

/// 풀마다 이 노드가 마지막으로 잰 용량(`total_bytes`, `available_bytes`). `PoolMounter`가 새로 고칠 때마다 이 노드에서
/// `ready`인 풀만으로 바꿔 넣고(Raft에 쓰는 1 GiB 거르기 전 값), 기록 쓰기가 읽는다.
#[derive(Debug, Default)]
pub struct PoolLevels(Mutex<HashMap<Uuid, (u64, u64)>>);

impl PoolLevels {
    pub fn set(&self, levels: HashMap<Uuid, (u64, u64)>) {
        *self.0.lock().unwrap() = levels;
    }

    pub fn get(&self) -> HashMap<Uuid, (u64, u64)> {
        self.0.lock().unwrap().clone()
    }
}

/// 한 번 기록하는 동안의 파일 오류: 종류마다 (수, 첫 오류)
#[derive(Debug, Default)]
struct Failures(BTreeMap<&'static str, (usize, String)>);

impl Failures {
    fn note(&mut self, what: &'static str, key: Key, e: &dyn std::fmt::Display) {
        let entry = self
            .0
            .entry(what)
            .or_insert_with(|| (0, format!("{key:?}: {e}")));
        entry.0 += 1;
    }

    fn count(&self) -> usize {
        self.0.values().map(|(n, _)| n).sum()
    }
}

/// 이 노드의 기록 파일들. 기록을 끄면(`dir`이 없음) 파일 없이 메모리 저장소의 1시간만으로 조회에 답한다.
pub struct History {
    dir: Option<PathBuf>,
    store: Arc<MetricsStore>,
    clock: Arc<dyn Clock>,
    /// `Digest`의 상위 VM에서 주인이 이 노드인 VM만 두려고 본다(없으면 거르지 않음).
    owner: Option<(Uuid, Arc<Cluster>)>,
    open: Mutex<Open>,
    /// 파일 열기(만들기)를 한 번에 하나만 한다. `open`은 그동안 잡지 않는다(만들기가 느려도 열린 파일 읽기를 막지
    /// 않게).
    opening: Mutex<()>,
    max_open: usize,
    /// 기록 쓰기가 저장소에서 마지막으로 가져간 자리
    marks: Mutex<Marks>,
    /// 마지막 기록 시각(풀 값을 그 뒤 5초 칸마다 쓴다)
    last_flush: Mutex<Option<i64>>,
    /// 시계가 조금 뒤로 가 쓰지 못한다고 경고한 시리즈(한 번만 경고한다)
    behind: Mutex<HashSet<Key>>,
    /// 파일 오류 종류마다 마지막으로 경고한 때
    warned: Mutex<HashMap<&'static str, i64>>,
    /// 유휴 W 배우기(계획 93-2): 전력 기록 `Min30` 칸(1주)의 MIN·AVG를 넘기면 배웠는지 돌려준다. 없으면 배우지 않는다.
    idle_sink: Mutex<Option<IdleSink>>,
    /// 다음 유휴 배우기 시각(ms)
    next_learn: Mutex<i64>,
    /// 부하 분산기마다 멤버의 지난 1분(계획 178 — [`super::lb`]가 바꿔 넣는다)
    lb_members: Mutex<HashMap<Uuid, Vec<LbMemberRate>>>,
    /// 이 노드의 부하 분산 프록시들이 본 것(계획 178-4)
    pub proxies: super::lb_proxy::ProxyTraffic,
}

/// 유휴 W를 배우는 쪽(하드웨어 수집기의 전력 캐시): (MIN 열, AVG 열) → 배웠는지
pub type IdleSink = Arc<dyn Fn(&[f64], &[f64]) -> bool + Send + Sync>;
/// 유휴를 배운 뒤 다시 배우기까지(하루 한 번 — 설계 §6.2), 배우지 못했으면 다시 해 보기까지
const RELEARN_IDLE_MS: i64 = 86_400_000;
const RETRY_IDLE_MS: i64 = 3_600_000;

/// 기록 때 Raft에서 센 할당·프로비전(계획 81 설계 §3.1). 주인을 모르거나(시험) Raft를 읽지 못하면 비어 그 칸은
/// NaN이다.
#[derive(Debug, Default, PartialEq)]
struct Allocs {
    /// 이 노드에 자리 잡은 VM의 vCPU·할당 메모리(MiB) 합(`capacity::build`와 같이 QEMU가 떠 있는 단계만)
    node: Option<(u32, u64)>,
    /// VM마다 vCPU·할당 메모리(MiB). 이 노드에서 잰 점이 있는 VM(= 여기서 도는 VM)의 칸에만 쓴다.
    vms: HashMap<Uuid, (u32, u64)>,
    /// 풀마다 볼륨 `size_bytes` 합(공유 풀은 모든 볼륨, 로컬 풀은 이 노드의 볼륨)
    pools: HashMap<Uuid, u64>,
}

/// VM이 hugepages 풀에서 메모리를 쓰는지(도는 VM은 기록, 아니면 스펙 — api `scheduler::vm_small_mib`와 같은 판단)
fn on_hugepages(vm: &Vm) -> bool {
    match &vm.status.hardware {
        Some(hw) => hw.numa.as_ref().is_some_and(|n| n.page.is_some()),
        None => vm.spec.hugepages.is_some(),
    }
}

/// 노드 `me`의 [`Allocs`]. 노드 합은 예측 기준과 같은 몫만 센다(리뷰 1): vCPU는 공유 정책 VM(`capacity::build`의
/// `vcpus_shared`), 메모리는 hugepages 풀을 쓰지 않는 VM(보통 메모리). VM마다는 그 VM의 값 그대로다.
fn count_allocs(me: Uuid, vms: &[Vm], volumes: &[Volume], pools: &[StoragePool]) -> Allocs {
    let one = |vm: &Vm| (vm.spec.cpu.vcpus(), u64::from(allocated_memory_mib(vm)));
    let node = vms
        .iter()
        .filter(|vm| placed_on(vm) == Some(me))
        .map(|vm| {
            let (c, m) = one(vm);
            (
                if vm.spec.cpu.policy == CpuPolicy::Shared {
                    c
                } else {
                    0
                },
                if on_hugepages(vm) { 0 } else { m },
            )
        })
        .fold((0, 0), |(c, m), (vc, vm)| (c + vc, m + vm));
    let pools = pools
        .iter()
        .map(|p| {
            let shared = is_shared(p);
            let bytes = volumes
                .iter()
                .filter(|v| v.spec.pool == p.name && (shared || v.status.node == Some(me)))
                .map(|v| v.spec.size_bytes)
                .sum();
            (p.id, bytes)
        })
        .collect();
    Allocs {
        node: Some(node),
        vms: vms.iter().map(|vm| (vm.id, one(vm))).collect(),
        pools,
    }
}

/// 이 노드가 주인인 VM의 지금 스펙(용량 예측 수요가 볼 것)
#[derive(Debug, Clone, Copy)]
struct OwnedVm {
    vcpus: u32,
    /// 공유 CPU 정책(전용이면 바쁜 코어·할당 vCPU에서 뺀다)
    shared: bool,
    /// hugepages 풀을 쓴다(할당 메모리에서 뺀다)
    hugepages: bool,
}

/// 기록 파일의 `Raw5s` 칸을 점으로: (칸 시작 시각, 칸 값들). 모든 칸을 모르는 칸은 뺀다.
fn raw_points(read: &rrd::TierRead) -> Vec<(i64, Vec<Option<f32>>)> {
    let step = Tier::Raw5s.step_ms();
    let count = read.columns.first().map_or(0, Vec::len);
    (0..count)
        .filter_map(|k| {
            let values: Vec<Option<f32>> = read
                .columns
                .iter()
                .map(|col| (!col[k].is_unknown()).then_some(col[k].avg))
                .collect();
            values
                .iter()
                .any(Option::is_some)
                .then(|| (read.start_ms() + k as i64 * step, values))
        })
        .collect()
}

/// 쉬는 파일은 마지막 원본 칸이 든 6시간 경계까지만 닫는다(멈춘 VM 파일을 분마다 NaN으로 다시 쓰지 않게). 원본이 없으면
/// 닫을 것이 없다.
fn close_until(rrd: &Rrd, now: i64) -> Option<i64> {
    let raw = rrd.last(Tier::Raw5s)?;
    let h = Tier::Hour6.step_ms();
    let end = (raw + 1) * Tier::Raw5s.step_ms();
    Some(now.min((end + h - 1).div_euclid(h) * h))
}

fn io_error(e: io::Error) -> HistoryError {
    match e.kind() {
        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof | io::ErrorKind::InvalidInput => {
            HistoryError::Invalid(e.to_string())
        }
        _ => HistoryError::Io(e.to_string()),
    }
}

/// 층 칸들을 답으로: 열마다 `points` 안으로 줄이고, `full`이면 범위 요약·백분위도 셈한다(`Digest`는 AVG 열만).
fn build_reply(
    tier: Tier,
    first: i64,
    fields: &[MetricField],
    columns: &[Vec<Agg>],
    points: u16,
    full: bool,
) -> HistoryReply {
    let step = tier.step_ms();
    let start = first * step;
    let count = columns.first().map_or(0, Vec::len);
    let group = group_size(count, points);
    let mut reply = HistoryReply {
        tier,
        step_ms: step * group as i64,
        start,
        columns: Default::default(),
        stats: Default::default(),
        pct: Default::default(),
        covered_from: None,
        top: vec![],
        host_mem_mib: None,
        lb_members: vec![],
        lb_proxies: vec![],
    };
    for (field, col) in fields.iter().zip(columns) {
        let cf = to_cf(col);
        let name = field.as_str().to_string();
        if full {
            reply.stats.insert(name.clone(), stats(&cf));
            // 5초 층은 원본이라 정확하고, 거친 층은 AVG로 셈한 근사다.
            reply
                .pct
                .insert(name.clone(), percentiles(&cf.avg, tier != Tier::Raw5s));
        }
        let mut cf = downsample(&cf, group);
        if !full {
            cf.max.clear();
            cf.min.clear();
        }
        reply.columns.insert(name, cf);
    }
    // 앞 칸들을 모르면 아는 가장 이른 칸(재시작·마이그레이션 직후)
    let known = (0..count).find(|&k| columns.iter().any(|c| !c[k].is_unknown()));
    if let Some(k) = known.filter(|&k| k > 0) {
        reply.covered_from = Some(start + k as i64 * step);
    }
    reply
}

impl History {
    /// 기록을 연다. `dir`이 있으면 디렉터리를 만들고(0700) 노드·VM 파일의 지난 1시간(`Raw5s`)을 `store`에 되살린다
    /// (저장소에 점이 들어오기 전, 측정기를 띄우기 전에 부른다). 디렉터리를 만들지 못하면 경고하고 기록을 끈다. 막히는
    /// 호출이다.
    pub fn open(dir: Option<PathBuf>, store: Arc<MetricsStore>, clock: Arc<dyn Clock>) -> Self {
        let dir = dir.filter(|d| {
            match std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(d)
            {
                Ok(()) => true,
                Err(e) => {
                    tracing::warn!(dir = %d.display(), error = %e, "cannot create the metrics history directory; history is off");
                    false
                }
            }
        });
        let history = Self {
            dir,
            store,
            clock,
            owner: None,
            open: Mutex::default(),
            opening: Mutex::default(),
            max_open: MAX_OPEN,
            marks: Mutex::default(),
            last_flush: Mutex::default(),
            behind: Mutex::default(),
            warned: Mutex::default(),
            idle_sink: Mutex::default(),
            next_learn: Mutex::default(),
            lb_members: Mutex::default(),
            proxies: Default::default(),
        };
        history.restore();
        history
    }

    /// `Digest`의 상위 VM을 이 노드(`node`)가 주인인 VM으로 거른다.
    pub fn with_owner(mut self, node: Uuid, cluster: Arc<Cluster>) -> Self {
        self.owner = Some((node, cluster));
        self
    }

    /// 유휴 W를 전력 기록으로 배우게 한다(계획 93-2 — 기록할 때 하루 한 번, 배우지 못하면 한 시간마다 다시).
    pub fn learn_idle_into(&self, sink: IdleSink) {
        *self.idle_sink.lock().unwrap() = Some(sink);
    }

    /// 파일을 쓰는지(`[metrics] history`)
    pub fn enabled(&self) -> bool {
        self.dir.is_some()
    }

    fn restore(&self) {
        if self.dir.is_none() {
            return;
        }
        let now = self.clock.now_ms();
        let from = now - Tier::Raw5s.span_ms();
        let mut restored = 0usize;
        let mut keys = vec![Key::Node];
        keys.extend(self.files(SeriesKind::Vm).into_iter().map(Key::Vm));
        for key in keys {
            let read = match self.handle(key, false) {
                Ok(Some(h)) => h.lock().unwrap().read(Tier::Raw5s, from, now),
                Ok(None) => continue,
                Err(e) => Err(e),
            };
            let points = match read {
                Ok(read) => raw_points(&read),
                Err(e) => {
                    tracing::warn!(series = ?key, error = %e, "cannot restore metrics history");
                    continue;
                }
            };
            restored += points.len();
            // 노드 점에는 같은 칸의 전력·탄소율을 함께 되살린다(계획 93-2).
            let power: HashMap<i64, Vec<Option<f32>>> = if key == Key::Node {
                match self.handle(Key::NodePower, false) {
                    Ok(Some(h)) => (h.lock().unwrap().read(Tier::Raw5s, from, now).ok())
                        .map(|read| raw_points(&read).into_iter().collect())
                        .unwrap_or_default(),
                    _ => HashMap::new(),
                }
            } else {
                HashMap::new()
            };
            for (t, values) in points {
                match key {
                    Key::Node => {
                        let mut sample = NodeSample::from_values(t, &values);
                        if let Some(p) = power.get(&t) {
                            let v = |i: usize| p.get(i).copied().flatten().map(f64::from);
                            sample.power_w = v(0);
                            sample.co2_rate = v(1);
                        }
                        self.store.push_node(sample)
                    }
                    Key::Vm(id) => self.store.push_vm(id, VmSample::from_values(t, &values)),
                    _ => {}
                }
            }
        }
        // 되살린 점은 이미 파일에 있다.
        let _ = self.store.take_pending(&mut self.marks.lock().unwrap());
        if restored > 0 {
            tracing::info!(
                points = restored,
                "restored the last hour of metrics from history"
            );
        }
    }

    /// 열린 핸들(쓴 차례를 새로 함)
    fn opened(&self, key: Key) -> Option<Handle> {
        let mut open = self.open.lock().unwrap();
        open.tick += 1;
        let tick = open.tick;
        let entry = open.files.get_mut(&key)?;
        entry.used = tick;
        Some(entry.rrd.clone())
    }

    /// 열린 핸들을 주거나 파일을 연다. `create`가 아니면 없는 파일은 `None`이다. 파일을 여는(만드는) 동안은 열린
    /// 목록을 잡지 않는다(리뷰 2 #6).
    fn handle(&self, key: Key, create: bool) -> io::Result<Option<Handle>> {
        let Some(dir) = &self.dir else {
            return Ok(None);
        };
        if let Some(h) = self.opened(key) {
            return Ok(Some(h));
        }
        let _opening = self.opening.lock().unwrap();
        // 기다리는 사이 다른 쪽이 열었을 수 있다.
        if let Some(h) = self.opened(key) {
            return Ok(Some(h));
        }
        let path = key.path(dir);
        if !create && !path.exists() {
            return Ok(None);
        }
        let (rrd, opened) = Rrd::open(&path, key.kind())?;
        // 연 파일은 그 종류의 지금 칸 순서다(값은 `values()` 순서로 쓴다).
        debug_assert_eq!(rrd.kind(), key.kind());
        debug_assert_eq!(rrd.fields(), key.kind().fields());
        match &opened {
            Opened::Existing | Opened::Created => {}
            Opened::Migrated { from } => {
                tracing::info!(file = %path.display(), ?from, "moved a metrics history file to the current layout");
            }
            Opened::Corrupt { moved_to } => {
                tracing::warn!(file = %path.display(), moved_to = %moved_to.display(), "a metrics history file was corrupt; starting it over");
            }
            Opened::Newer { version, moved_to } => {
                tracing::warn!(file = %path.display(), version, moved_to = %moved_to.display(), "a metrics history file is from a newer version; starting it over");
            }
        }
        let mut open = self.open.lock().unwrap();
        open.tick += 1;
        let tick = open.tick;
        if open.files.len() >= self.max_open
            && let Some(oldest) = (open.files.iter())
                .filter(|(k, _)| {
                    !matches!(k, Key::Node | Key::NodeAlloc | Key::NodePower | Key::Gpu(_))
                })
                .min_by_key(|(_, e)| e.used)
                .map(|(k, _)| *k)
        {
            open.files.remove(&oldest);
        }
        let rrd = Arc::new(Mutex::new(rrd));
        open.files.insert(
            key,
            Entry {
                rrd: rrd.clone(),
                used: tick,
            },
        );
        Ok(Some(rrd))
    }

    /// 기록 디렉터리의 그 종류 파일들(`{id}.rrd`만, 옆으로 옮긴 파일과 임시 파일은 빼고)
    fn files(&self, kind: SeriesKind) -> Vec<Uuid> {
        let Some(dir) = &self.dir else {
            return vec![];
        };
        let sub = match kind {
            SeriesKind::Vm => "vm".to_string(),
            SeriesKind::Pool => "pool".to_string(),
            SeriesKind::VmAlloc => format!("{}/vm", rrd::ALLOC_DIR),
            SeriesKind::PoolProv => format!("{}/pool", rrd::ALLOC_DIR),
            SeriesKind::VmGpu => rrd::VM_GPU_DIR.to_string(),
            SeriesKind::Lb => rrd::LB_DIR.to_string(),
            SeriesKind::LbScale => rrd::LB_SCALE_DIR.to_string(),
            SeriesKind::LbProxy => rrd::LB_PROXY_DIR.to_string(),
            SeriesKind::Node | SeriesKind::NodeAlloc | SeriesKind::NodePower | SeriesKind::Gpu => {
                return vec![];
            }
        };
        let Ok(entries) = std::fs::read_dir(dir.join(sub)) else {
            return vec![];
        };
        let mut ids: Vec<Uuid> = entries
            .filter_map(Result::ok)
            .filter_map(|e| {
                let path = e.path();
                (path.extension()? == EXT).then_some(())?;
                path.file_stem()?.to_str()?.parse().ok()
            })
            .collect();
        ids.sort();
        ids
    }

    /// 기록 디렉터리의 GPU 파일들(`gpu/<주소>.rrd`, 계획 94-6)
    fn gpu_files(&self) -> Vec<GpuAddr> {
        let Some(dir) = &self.dir else {
            return vec![];
        };
        let Ok(entries) = std::fs::read_dir(dir.join(rrd::GPU_DIR)) else {
            return vec![];
        };
        let mut list: Vec<GpuAddr> = entries
            .filter_map(Result::ok)
            .filter_map(|e| {
                let path = e.path();
                (path.extension()? == EXT).then_some(())?;
                GpuAddr::parse(path.file_stem()?.to_str()?)
            })
            .collect();
        list.sort();
        list
    }

    /// 한 번 기록한다: 저장소에서 앞서 가져간 뒤의 점을 노드·VM 파일에, `pools`(풀 id → 전체·남은 바이트)를 지난 기록
    /// 뒤 5초 칸마다 풀 파일에 쓰고, 끝난 거친 층 칸을 닫은 뒤 모든 파일을 `fdatasync` → 머리 commit 한다(설계 §5
    /// 순서). 파일 하나가 실패해도 나머지는 쓴다. 파일 오류는 종류마다 한 줄로 모아 10분에 한 번까지 경고하고, 그
    /// 수를 돌려준다. 막히는 호출이다.
    pub fn flush(&self, pools: &HashMap<Uuid, (u64, u64)>) -> usize {
        if self.dir.is_none() {
            return 0;
        }
        let mut failures = Failures::default();
        let now = self.clock.now_ms();
        let allocs = self.allocs();
        let pending = self.store.take_pending(&mut self.marks.lock().unwrap());
        let node: Vec<_> = (pending.node.iter())
            .map(|s| (s.t, s.values().to_vec()))
            .collect();
        self.append(Key::Node, &node, &mut failures);
        // 할당은 따로 둔 파일에 같은 시각으로 쓴다(모르면 쓰지 않는다 — 파일을 NaN으로 만들지 않게).
        let with_alloc = |points: &[(i64, Vec<Option<f32>>)], alloc: Option<(u32, u64)>| {
            alloc.map_or_else(Vec::new, |a| {
                (points.iter())
                    .map(|(t, _)| (*t, alloc_values(Some(a)).to_vec()))
                    .collect::<Vec<_>>()
            })
        };
        self.append(
            Key::NodeAlloc,
            &with_alloc(&node, allocs.node),
            &mut failures,
        );
        // 전력은 따로 둔 파일에, 전력을 아는 점만 쓴다(원천이 없는 노드는 파일을 만들지 않는다 — 계획 93-2).
        let power: Vec<_> = (pending.node.iter())
            .filter_map(|s| Some((s.t, s.power_values()?.to_vec())))
            .collect();
        self.append(Key::NodePower, &power, &mut failures);
        // GPU는 장치마다 따로 둔 파일에, 그 GPU를 잰 점만 쓴다(GPU가 없는 노드는 파일을 만들지 않는다 — 계획 94-6).
        let mut gpus: BTreeMap<GpuAddr, Vec<_>> = BTreeMap::new();
        for s in &pending.node {
            for g in &s.gpus {
                if let Some(a) = GpuAddr::parse(&g.address) {
                    gpus.entry(a).or_default().push((s.t, g.values().to_vec()));
                }
            }
        }
        for (a, points) in &gpus {
            self.append(Key::Gpu(*a), points, &mut failures);
        }
        for (id, samples) in &pending.vms {
            let points: Vec<_> = samples.iter().map(|s| (s.t, s.values().to_vec())).collect();
            self.append(Key::Vm(*id), &points, &mut failures);
            let gpu: Vec<_> = (samples.iter())
                .filter_map(|s| Some((s.t, vm_gpu_values(&s.gpus)?.to_vec())))
                .collect();
            self.append(Key::VmGpu(*id), &gpu, &mut failures);
            let alloc = allocs.vms.get(id).copied();
            self.append(
                Key::VmAlloc(*id),
                &with_alloc(&points, alloc),
                &mut failures,
            );
        }
        // 풀은 5초마다 재지 않으므로 지난 기록 뒤의 칸마다 지금 값을 쓴다(처음은 지금 칸 하나).
        let step = Tier::Raw5s.step_ms();
        let now_b = now.div_euclid(step);
        let since_b = {
            let mut last = self.last_flush.lock().unwrap();
            let prev = last.replace(now);
            prev.map_or(now_b, |p| p.div_euclid(step) + 1)
                .clamp(now_b - i64::from(Tier::Raw5s.rows()) + 1, now_b)
        };
        let level = |key: Key, values: Vec<Option<f32>>| {
            // 이미 쓴 칸(같은 5초 안에 두 번 기록함, 시계가 뒤로 감)은 건너뛴다.
            let last = match self.handle(key, false) {
                Ok(Some(h)) => h.lock().unwrap().last(Tier::Raw5s),
                _ => None,
            };
            let from_b = last.map_or(since_b, |l| since_b.max(l + 1));
            (from_b..=now_b)
                .map(|b| (b * step, values.clone()))
                .collect::<Vec<_>>()
        };
        for (id, (total, available)) in pools {
            let points = level(Key::Pool(*id), pool_values(*total, *available).to_vec());
            self.append(Key::Pool(*id), &points, &mut failures);
            if let Some(prov) = allocs.pools.get(id) {
                let points = level(Key::PoolProv(*id), prov_values(*prov).to_vec());
                self.append(Key::PoolProv(*id), &points, &mut failures);
            }
        }
        let handles: Vec<(Key, Handle)> = {
            let open = self.open.lock().unwrap();
            (open.files.iter())
                .map(|(k, e)| (*k, e.rrd.clone()))
                .collect()
        };
        let mut dirty = Vec::new();
        for (key, handle) in handles {
            let mut rrd = handle.lock().unwrap();
            if let Some(until) = close_until(&rrd, now)
                && let Err(e) = rrd.close(until)
            {
                failures.note("close", key, &e);
            }
            if rrd.is_dirty() {
                drop(rrd);
                dirty.push((key, handle));
            }
        }
        let mut synced = Vec::new();
        for (key, handle) in dirty {
            let r = handle.lock().unwrap().sync_data();
            match r {
                Ok(()) => synced.push((key, handle)),
                Err(e) => failures.note("sync", key, &e),
            }
        }
        for (key, handle) in synced {
            if let Err(e) = handle.lock().unwrap().commit() {
                failures.note("commit", key, &e);
            }
        }
        self.report(&failures, now);
        self.learn_idle(now);
        failures.count()
    }

    /// 때가 되었으면 전력 기록 `Min30` 칸(지난 1주)의 MIN·AVG로 유휴 W를 배우게 한다(계획 93-2, 설계 §6.2).
    fn learn_idle(&self, now: i64) {
        let Some(sink) = self.idle_sink.lock().unwrap().clone() else {
            return;
        };
        if now < *self.next_learn.lock().unwrap() {
            return;
        }
        let week = Tier::Min30.span_ms();
        let learned = match self.columns(Key::NodePower, Tier::Min30, now - week, now) {
            Ok((_, columns)) => {
                let w = &columns[0];
                let mins: Vec<f64> = w.iter().map(|a| f64::from(a.min)).collect();
                let avgs: Vec<f64> = w.iter().map(|a| f64::from(a.avg)).collect();
                sink(&mins, &avgs)
            }
            Err(e) => {
                tracing::debug!(error = %e, "cannot read the power history to learn the idle power");
                false
            }
        };
        *self.next_learn.lock().unwrap() = now
            + if learned {
                RELEARN_IDLE_MS
            } else {
                RETRY_IDLE_MS
            };
    }

    /// 이 기록의 할당·프로비전을 Raft에서 센다(계획 81). 주인을 모르거나 읽지 못하면 비어 있다.
    fn allocs(&self) -> Allocs {
        let Some((me, cluster)) = &self.owner else {
            return Allocs::default();
        };
        match (
            cluster.list::<VmSpec>(),
            cluster.list::<VolumeSpec>(),
            cluster.list::<StoragePoolSpec>(),
        ) {
            (Ok((_, vms)), Ok((_, volumes)), Ok((_, pools))) => {
                count_allocs(*me, &vms, &volumes, &pools)
            }
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
                tracing::debug!(error = %e, "cannot read allocations for metrics history");
                Allocs::default()
            }
        }
    }

    /// 파일 오류를 종류마다 한 줄로 경고한다. 같은 종류는 [`FAILURE_WARN_EVERY_MS`]에 한 번까지이고 그 사이는 debug다.
    /// 경고한 종류 수를 돌려준다.
    fn report(&self, failures: &Failures, now: i64) -> usize {
        let mut warned = self.warned.lock().unwrap();
        let mut n = 0;
        for (what, (count, first)) in &failures.0 {
            let due = warned
                .get(what)
                .is_none_or(|at| now - at >= FAILURE_WARN_EVERY_MS || now < *at);
            if due {
                warned.insert(what, now);
                n += 1;
                tracing::warn!(op = what, files = count, first = %first, "metrics history file operations failed (repeats are logged at debug for 10 minutes)");
            } else {
                tracing::debug!(op = what, files = count, first = %first, "metrics history file operations failed");
            }
        }
        n
    }

    /// 점들을 시각 순으로 그 시리즈 파일에 쓴다(데이터만). 시계가 조금 뒤로 가 쓰지 못하면 한 번만 경고한다. 밀어
    /// 넘긴 뒤 지운 핸들을 잡았으면 새 파일에 쓴다(지운 파일에 쓰면 잃는다).
    fn append(&self, key: Key, points: &[(i64, Vec<Option<f32>>)], failures: &mut Failures) {
        if points.is_empty() {
            return;
        }
        for _ in 0..2 {
            let handle = match self.handle(key, true) {
                Ok(Some(h)) => h,
                Ok(None) => return,
                Err(e) => {
                    failures.note("open", key, &e);
                    return;
                }
            };
            let mut rrd = handle.lock().unwrap();
            if rrd.is_removed() {
                continue;
            }
            self.write_points(key, &mut rrd, points, failures);
            return;
        }
        failures.note("open", key, &"the file was removed while writing");
    }

    fn write_points(
        &self,
        key: Key,
        rrd: &mut Rrd,
        points: &[(i64, Vec<Option<f32>>)],
        failures: &mut Failures,
    ) {
        for (t, values) in points {
            match rrd.append(*t, values) {
                Ok(Append::Written) => {
                    self.behind.lock().unwrap().remove(&key);
                }
                Ok(Append::Behind) => {
                    if self.behind.lock().unwrap().insert(key) {
                        tracing::warn!(file = %rrd.path().display(), t, "the clock went back; not writing metrics history until it catches up");
                    }
                }
                Ok(Append::Rewound) => {
                    self.behind.lock().unwrap().remove(&key);
                    tracing::warn!(file = %rrd.path().display(), t, "the clock went back more than an hour; dropped later metrics history");
                }
                Err(e) => {
                    failures.note("write", key, &e);
                    return;
                }
            }
        }
    }

    /// 범위 조회(설계 §7). 층을 고르고(`choose_tier`) 파일을 읽은 뒤, 5초 층이면 아직 파일에 쓰지 않은 저장소 점으로
    /// 빈 칸을 메운다. 막히는 호출이다.
    pub fn read(&self, q: &HistoryQuery) -> Result<HistoryReply, HistoryError> {
        q.validate()
            .map_err(|e| HistoryError::Invalid(e.to_string()))?;
        let now = self.clock.now_ms();
        match &q.scope {
            HistoryScope::Node => self.series(Key::Node, q, now, true),
            HistoryScope::Vm { id } => self.series(Key::Vm(*id), q, now, true),
            HistoryScope::Pool { id } => self.series(Key::Pool(*id), q, now, true),
            HistoryScope::Digest { top } => {
                let mut reply = self.series(Key::Node, q, now, false)?;
                reply.top = self.top_vms(q, now, usize::from(*top))?;
                Ok(reply)
            }
            HistoryScope::Demand => self.demand(q, now),
            HistoryScope::Power => self.power(q, now),
            HistoryScope::Gpu { address } => {
                let a = GpuAddr::parse(address).ok_or_else(|| {
                    HistoryError::Invalid(format!(
                        "{address} is not a PCI address like 0000:41:00.0"
                    ))
                })?;
                self.series(Key::Gpu(a), q, now, true)
            }
            HistoryScope::VmGpu { id } => self.series(Key::VmGpu(*id), q, now, true),
            HistoryScope::Lb { id } => {
                let mut reply = self.series(Key::Lb(*id), q, now, true)?;
                if let Some(m) = self.lb_members.lock().unwrap().get(id) {
                    reply.lb_members = m.clone();
                }
                reply.lb_members.extend(self.proxies.members(*id));
                Ok(reply)
            }
            HistoryScope::LbScale { id } => self.series(Key::LbScale(*id), q, now, true),
            HistoryScope::LbList => self.lb_list(q, now),
            HistoryScope::LbProxies => {
                let tier = choose_tier(q.from, q.until, now);
                let (first, _) = bucket_window(tier, q.from, q.until);
                let mut reply = build_reply(tier, first, &[], &[], q.points, false);
                reply.lb_proxies = self.proxies.all();
                Ok(reply)
            }
        }
    }

    /// 부하 분산기마다 초당 새 연결 한 열(계획 178 — 열 이름은 id). 파일 하나를 읽지 못하면 그것만 뺀다. 막히는 호출이다.
    fn lb_list(&self, q: &HistoryQuery, now: i64) -> Result<HistoryReply, HistoryError> {
        let tier = choose_tier(q.from, q.until, now);
        let (first, count) = bucket_window(tier, q.from, q.until);
        let group = group_size(count, q.points);
        let mut reply = build_reply(tier, first, &[], &[], q.points, false);
        reply.step_ms = tier.step_ms() * group as i64;
        for id in self.files(SeriesKind::Lb) {
            match self.columns(Key::Lb(id), tier, q.from, q.until) {
                Ok((_, columns)) => {
                    let mut cf = downsample(&to_cf(&columns[0]), group);
                    cf.max.clear();
                    cf.min.clear();
                    reply.columns.insert(id.to_string(), cf);
                }
                Err(e) => {
                    tracing::debug!(lb = %id, error = %e, "cannot read a load balancer's metrics history");
                }
            }
        }
        Ok(reply)
    }

    /// 부하 분산기 `id`의 통신 한 점([`LB_FIELDS`] 순서). 다음 [`Self::flush`]가 디스크에 닿게 한다. 막히는 호출이다.
    ///
    /// [`LB_FIELDS`]: orbivisor_types::metrics::LB_FIELDS
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn record_lb(&self, id: Uuid, t: i64, values: [Option<f32>; 4]) {
        self.record(Key::Lb(id), &[(t, values.to_vec())]);
    }

    /// 부하 분산기 `id`의 프록시들이 본 한 점([`LB_PROXY_FIELDS`] 순서). 막히는 호출이다.
    ///
    /// [`LB_PROXY_FIELDS`]: orbivisor_types::metrics::LB_PROXY_FIELDS
    pub fn record_lb_proxy(&self, id: Uuid, t: i64, values: [Option<f32>; 8]) {
        self.record(Key::LbProxy(id), &[(t, values.to_vec())]);
    }

    /// 자동 확장의 점들([`LB_SCALE_FIELDS`] 순서, 시각 순). 막히는 호출이다.
    ///
    /// [`LB_SCALE_FIELDS`]: orbivisor_types::metrics::LB_SCALE_FIELDS
    pub fn record_lb_scale(&self, id: Uuid, points: &[(i64, [Option<f32>; 6])]) {
        let points: Vec<_> = points.iter().map(|(t, v)| (*t, v.to_vec())).collect();
        self.record(Key::LbScale(id), &points);
    }

    fn record(&self, key: Key, points: &[(i64, Vec<Option<f32>>)]) {
        let mut failures = Failures::default();
        self.append(key, points, &mut failures);
        self.report(&failures, self.clock.now_ms());
    }

    /// 멤버마다의 지난 1분을 바꿔 넣는다(없어진 부하 분산기는 빠진다).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn set_lb_members(&self, members: HashMap<Uuid, Vec<LbMemberRate>>) {
        *self.lb_members.lock().unwrap() = members;
    }

    /// 노드 전력 기록(계획 93-2): `power_w`·`co2_rate` 열을 칸 그대로(점을 묶지 않음 — 읽는 쪽이 kWh를 셈한다). 지난
    /// 1시간은 아직 파일에 쓰지 않은 저장소 점으로 메운다. 막히는 호출이다.
    fn power(&self, q: &HistoryQuery, now: i64) -> Result<HistoryReply, HistoryError> {
        let tier = choose_tier(q.from, q.until, now);
        let (first, columns) = self.columns(Key::NodePower, tier, q.from, q.until)?;
        let step = tier.step_ms();
        let mut reply = HistoryReply {
            tier,
            step_ms: step,
            start: first * step,
            columns: BTreeMap::new(),
            stats: BTreeMap::new(),
            pct: BTreeMap::new(),
            covered_from: None,
            top: vec![],
            host_mem_mib: None,
            lb_members: vec![],
            lb_proxies: vec![],
        };
        for (field, column) in SeriesKind::NodePower.fields().iter().zip(&columns) {
            reply
                .columns
                .insert(field.as_str().to_string(), to_cf(column));
        }
        Ok(reply)
    }

    /// 용량 예측(계획 81 §3.3)의 VM 수요: 이 노드가 주인인 VM(주인을 모르면 파일이 있는 VM 모두) 기록의 `Hour6` 칸을
    /// 칸끼리 더한다 — 바쁜 코어(CPU % × 할당 vCPU ÷ 100, 할당 칸을 모르는 옛 칸은 지금 vCPU), RSS, 할당 vCPU·메모리.
    /// 바쁜 코어·할당 vCPU는 공유 정책 VM만, 할당 메모리는 hugepages를 쓰지 않는 VM만 센다(기준과 같은 몫 — 리뷰 1, 지금
    /// 스펙으로 가른다). 꺼진 VM(모르는 칸)은 0이다. 노드 기록이 없던 칸은 모름이고, 할당 열은 노드의 할당 칸이 없던 칸
    /// (업그레이드 전)도 모름이다. VM 파일 하나를 읽지 못하면 그 VM만 빼고 경고한다. 기록을 껐으면 `Disabled`다. 점을
    /// 묶지 않는다(`points`는 보지 않음). 막히는 호출이다.
    fn demand(&self, q: &HistoryQuery, now: i64) -> Result<HistoryReply, HistoryError> {
        use orbivisor_types::forecast::{
            DEMAND_ALLOC_COVERED, DEMAND_BUSY_CORES, DEMAND_COVERED, DEMAND_MEM_ALLOC,
            DEMAND_MEM_RSS, DEMAND_VCPUS_ALLOC,
        };
        if self.dir.is_none() {
            return Err(HistoryError::Disabled);
        }
        let tier = Tier::Hour6;
        let (first, node) = self.columns(Key::Node, tier, q.from, q.until)?;
        let (_, node_allocs) = self.columns(Key::NodeAlloc, tier, q.from, q.until)?;
        let at =
            |kind: SeriesKind, f: MetricField| kind.fields().iter().position(|x| *x == f).unwrap();
        let node_cpu = &node[at(SeriesKind::Node, MetricField::Cpu)];
        let node_alloc = &node_allocs[at(SeriesKind::NodeAlloc, MetricField::VcpusAlloc)];
        let count = node_cpu.len();
        let owned = self.owned_vms();
        let mut ids: Vec<Uuid> = self.files(SeriesKind::Vm);
        if let Some(owned) = &owned {
            ids.retain(|id| owned.contains_key(id));
        }
        let (cpu, rss, va, ma) = (
            at(SeriesKind::Vm, MetricField::Cpu),
            at(SeriesKind::Vm, MetricField::MemRss),
            at(SeriesKind::VmAlloc, MetricField::VcpusAlloc),
            at(SeriesKind::VmAlloc, MetricField::MemAlloc),
        );
        // 열마다 (AVG 합, MAX 합)
        let mut sums = vec![[(0f64, 0f64); 4]; count];
        let add = |acc: &mut (f64, f64), avg: f32, max: f32| {
            if !avg.is_nan() {
                acc.0 += f64::from(avg);
            }
            if !max.is_nan() {
                acc.1 += f64::from(max);
            }
        };
        for id in &ids {
            let read = |key| self.columns(key, tier, q.from, q.until);
            let (cols, allocs) = match (read(Key::Vm(*id)), read(Key::VmAlloc(*id))) {
                (Ok((_, c)), Ok((_, a))) => (c, a),
                (Err(e), _) | (_, Err(e)) => {
                    tracing::warn!(vm = %id, error = %e, "cannot read a VM's metrics history for the capacity forecast; leaving it out");
                    continue;
                }
            };
            let o = owned.as_ref().and_then(|o| o.get(id));
            let now_vcpus = o.map(|o| o.vcpus as f32);
            let (shared, small) = o.map_or((true, true), |o| (o.shared, !o.hugepages));
            for (k, sum) in sums.iter_mut().enumerate() {
                let vcpus = |a: f32| {
                    if a.is_nan() {
                        now_vcpus.unwrap_or(f32::NAN)
                    } else {
                        a
                    }
                };
                let c = cols[cpu][k];
                let v = vcpus(allocs[va][k].avg);
                if shared {
                    add(
                        &mut sum[0],
                        c.avg * v / 100.0,
                        c.max * vcpus(allocs[va][k].max) / 100.0,
                    );
                    add(&mut sum[2], allocs[va][k].avg, allocs[va][k].max);
                }
                add(&mut sum[1], cols[rss][k].avg, cols[rss][k].max);
                if small {
                    add(&mut sum[3], allocs[ma][k].avg, allocs[ma][k].max);
                }
            }
        }
        let column = |j: usize, known: &dyn Fn(usize) -> bool| Cf {
            avg: (0..count)
                .map(|k| known(k).then_some(sums[k][j].0 as f32))
                .collect(),
            max: (0..count)
                .map(|k| known(k).then_some(sums[k][j].1 as f32))
                .collect(),
            min: vec![],
        };
        let covered = |k: usize| !node_cpu[k].is_unknown();
        let alloc_covered = |k: usize| covered(k) && !node_alloc[k].is_unknown();
        let flag = |known: &dyn Fn(usize) -> bool| Cf {
            avg: (0..count).map(|k| known(k).then_some(1.0)).collect(),
            ..Cf::default()
        };
        let columns = BTreeMap::from([
            (DEMAND_BUSY_CORES.to_string(), column(0, &covered)),
            (DEMAND_MEM_RSS.to_string(), column(1, &covered)),
            (DEMAND_VCPUS_ALLOC.to_string(), column(2, &alloc_covered)),
            (DEMAND_MEM_ALLOC.to_string(), column(3, &alloc_covered)),
            (DEMAND_COVERED.to_string(), flag(&covered)),
            (DEMAND_ALLOC_COVERED.to_string(), flag(&alloc_covered)),
        ]);
        // 호스트 몫: 지난 1분의 마지막 노드 점 − 같은 때 VM RSS 합
        let since = now - 60_000;
        let host_mem_mib = self
            .store
            .node_window(since, now)
            .last()
            .and_then(|s| s.mem_used_mib)
            .map(|used| {
                let vms: u64 = ids
                    .iter()
                    .chain(self.store.vm_ids().iter().filter(|id| {
                        !ids.contains(id) && owned.as_ref().is_none_or(|o| o.contains_key(id))
                    }))
                    .filter_map(|id| self.store.vm_window(*id, since, now).last()?.mem_rss_mib)
                    .sum();
                used.saturating_sub(vms) as f32
            });
        Ok(HistoryReply {
            tier,
            step_ms: tier.step_ms(),
            start: first * tier.step_ms(),
            columns,
            stats: BTreeMap::new(),
            pct: BTreeMap::new(),
            covered_from: None,
            top: vec![],
            host_mem_mib,
            lb_members: vec![],
            lb_proxies: vec![],
        })
    }

    /// 이 노드가 주인인 VM(`status.node`, 없으면 `spec.node`)과 지금 스펙. 주인을 모르면(시험) `None`이다.
    fn owned_vms(&self) -> Option<HashMap<Uuid, OwnedVm>> {
        let (node, cluster) = self.owner.as_ref()?;
        Some(
            cluster
                .list::<VmSpec>()
                .map(|(_, vms)| {
                    vms.into_iter()
                        .filter(|vm| vm.status.node.or(vm.spec.node) == Some(*node))
                        .map(|vm| {
                            let o = OwnedVm {
                                vcpus: vm.spec.cpu.vcpus(),
                                shared: vm.spec.cpu.policy == CpuPolicy::Shared,
                                hugepages: on_hugepages(&vm),
                            };
                            (vm.id, o)
                        })
                        .collect()
                })
                .unwrap_or_default(),
        )
    }

    /// 시리즈 하나의 층 칸들(칸 목록은 그 종류의 지금 순서)
    fn columns(
        &self,
        key: Key,
        tier: Tier,
        from: i64,
        until: i64,
    ) -> Result<(i64, Vec<Vec<Agg>>), HistoryError> {
        let fields = key.kind().fields();
        let (first, count) = bucket_window(tier, from, until);
        let mut columns = vec![vec![Agg::UNKNOWN; count]; fields.len()];
        if let Some(handle) = self.handle(key, false).map_err(io_error)? {
            let read = handle
                .lock()
                .unwrap()
                .read(tier, from, until)
                .map_err(io_error)?;
            for (f, field) in fields.iter().enumerate() {
                if let Some(col) = read.column(*field) {
                    columns[f].copy_from_slice(col);
                }
            }
        }
        if tier == Tier::Raw5s {
            let step = tier.step_ms();
            let mut fill = |t: i64, values: &[Option<f32>]| {
                let Ok(k) = usize::try_from(t.div_euclid(step) - first) else {
                    return;
                };
                for (col, v) in columns.iter_mut().zip(values) {
                    if let (Some(cell), Some(v)) = (col.get_mut(k), v)
                        && cell.is_unknown()
                    {
                        *cell = Agg::single(*v);
                    }
                }
            };
            match key {
                Key::Node => {
                    for s in self.store.node_window(from, until) {
                        fill(s.t, &s.values());
                    }
                }
                Key::Vm(id) => {
                    for s in self.store.vm_window(id, from, until) {
                        fill(s.t, &s.values());
                    }
                }
                Key::NodePower => {
                    for s in self.store.node_window(from, until) {
                        if let Some(v) = s.power_values() {
                            fill(s.t, &v);
                        }
                    }
                }
                Key::Gpu(a) => {
                    let address = a.to_string();
                    for s in self.store.node_window(from, until) {
                        if let Some(g) = s.gpus.iter().find(|g| g.address == address) {
                            fill(s.t, &g.values());
                        }
                    }
                }
                Key::VmGpu(id) => {
                    for s in self.store.vm_window(id, from, until) {
                        if let Some(v) = vm_gpu_values(&s.gpus) {
                            fill(s.t, &v);
                        }
                    }
                }
                _ => {}
            }
        }
        Ok((first, columns))
    }

    fn series(
        &self,
        key: Key,
        q: &HistoryQuery,
        now: i64,
        full: bool,
    ) -> Result<HistoryReply, HistoryError> {
        let tier = choose_tier(q.from, q.until, now);
        let (first, mut columns) = self.columns(key, tier, q.from, q.until)?;
        let mut fields = key.kind().fields().to_vec();
        // 노드·VM·풀 기록은 곁의 할당·프로비전 파일 열을 붙여 낸다(같은 칸 창이라 길이가 같다).
        if full && let Some(alloc) = key.alloc() {
            let (_, more) = self.columns(alloc, tier, q.from, q.until)?;
            fields.extend_from_slice(alloc.kind().fields());
            columns.extend(more);
        }
        Ok(build_reply(tier, first, &fields, &columns, q.points, full))
    }

    /// 범위 평균 CPU 상위 VM `top`개(이 노드가 주인인 VM, 파일이나 저장소에 있는 것)
    fn top_vms(&self, q: &HistoryQuery, now: i64, top: usize) -> Result<Vec<TopVm>, HistoryError> {
        let mut ids: HashSet<Uuid> = self.files(SeriesKind::Vm).into_iter().collect();
        ids.extend(self.store.vm_ids());
        if let Some(owned) = self.owned_vms() {
            ids.retain(|id| owned.contains_key(id));
        }
        let tier = choose_tier(q.from, q.until, now);
        let fields = SeriesKind::Vm.fields();
        let at = |f: MetricField| fields.iter().position(|x| *x == f);
        let (cpu, rss) = (at(MetricField::Cpu), at(MetricField::MemRss));
        let mut list = Vec::new();
        for id in ids {
            let (_, columns) = self.columns(Key::Vm(id), tier, q.from, q.until)?;
            let avg = |i: Option<usize>| i.and_then(|i| stats(&to_cf(&columns[i])).avg);
            list.push(TopVm {
                vm: id,
                cpu: avg(cpu),
                mem_rss: avg(rss),
            });
        }
        Ok(merge_top([list], top))
    }

    /// 다른 노드가 밀어 넘긴 VM 기록 파일을 이 노드의 그 VM 파일(없으면 만듦)과 칸 단위로 합친다. 막히는 호출이다.
    pub fn receive(&self, vm: Uuid, bytes: &[u8]) -> Result<(), HistoryError> {
        if self.dir.is_none() {
            return Err(HistoryError::Disabled);
        }
        if bytes.len() > MAX_HISTORY_BYTES {
            return Err(HistoryError::Invalid(format!(
                "a metrics history file is at most {MAX_HISTORY_BYTES} bytes"
            )));
        }
        // 받은 파일의 종류로 VM 기록인지 할당 기록인지 가른다(계획 81). 할당 파일은 기능 `capacity-forecast`를 아는
        // 노드에만 보낸다. 그 밖의 종류(깨진 머리 포함)는 파일을 열기(만들기) 전에 거절한다(리뷰 2).
        let key = match rrd::kind_of(bytes) {
            Some(SeriesKind::VmAlloc) => Key::VmAlloc(vm),
            Some(SeriesKind::Vm) => Key::Vm(vm),
            Some(SeriesKind::VmGpu) => Key::VmGpu(vm),
            _ => {
                return Err(HistoryError::Invalid(
                    "not a VM metrics history file".into(),
                ));
            }
        };
        // 밀어 넘긴 뒤 지운 핸들을 잡았으면 새 파일로 한 번 더 한다(지운 파일에 합치면 잃는다).
        for _ in 0..2 {
            let handle = self
                .handle(key, true)
                .map_err(io_error)?
                .ok_or(HistoryError::Disabled)?;
            let mut rrd = handle.lock().unwrap();
            if rrd.is_removed() {
                continue;
            }
            rrd.merge(bytes).map_err(io_error)?;
            tracing::info!(vm = %vm, series = ?key, "merged metrics history pushed by another node");
            return Ok(());
        }
        Err(HistoryError::Io(
            "the metrics history file was removed while merging".into(),
        ))
    }

    /// VM(할당) 파일을 디스크에 닿게 한 뒤 통째로 읽는다(밀어 넘기기): (바이트, 머리 차례). 파일이 없으면 `None`이다.
    /// 막히는 호출이다.
    fn file_bytes(&self, key: Key) -> io::Result<Option<(Vec<u8>, u64)>> {
        let Some(handle) = self.handle(key, false)? else {
            return Ok(None);
        };
        let mut rrd = handle.lock().unwrap();
        rrd.flush()?;
        Ok(Some((rrd.to_bytes()?, rrd.seq())))
    }

    /// VM에 아직 기록 파일에 쓰지 않은 저장소 점이 있는지(있으면 밀어 넘겨도 다음 기록이 파일을 다시 만든다)
    fn vm_pending(&self, vm: Uuid) -> bool {
        self.store.vm_pending(vm, &self.marks.lock().unwrap())
    }

    /// 밀어 넘긴 VM 파일을 읽은 뒤 바뀌지 않았으면(쓰지 않은 것이 없고 머리 차례 `seq`가 같으면) 닫고 지운다.
    /// 그사이 다른 노드가 합쳐 넣었거나 새 점을 썼으면 두고 false다. 막히는 호출이다.
    fn remove_pushed(&self, key: Key, seq: u64) -> io::Result<bool> {
        let Some(handle) = self.handle(key, false)? else {
            return Ok(true);
        };
        // 핸들을 잡은 채 지워 그사이 합치기가 끼어들지 못하게 한다(잠금 순서: 핸들 → 열린 목록).
        let mut rrd = handle.lock().unwrap();
        if rrd.is_dirty() || rrd.seq() != seq {
            return Ok(false);
        }
        {
            let mut open = self.open.lock().unwrap();
            if open
                .files
                .get(&key)
                .is_some_and(|e| Arc::ptr_eq(&e.rrd, &handle))
            {
                open.files.remove(&key);
            }
        }
        rrd.unlink()?;
        Ok(true)
    }

    /// 기록 디렉터리에서 `keep`보다 오래된, 옆으로 옮긴 파일과 남은 임시 파일을 지운다([`rrd::is_aside`]: 이 형식의
    /// 파일 이름 옆의 것만). 지운 수를 돌려준다. 막히는 호출이다.
    fn sweep_aside(&self, keep: Duration) -> usize {
        let Some(dir) = &self.dir else {
            return 0;
        };
        // (디렉터리, 파일 이름 줄기 확인): 노드 자리는 `node.rrd`, GPU 자리는 `<주소>.rrd`, 나머지는 `{uuid}.rrd` 옆의 것만
        // 본다.
        let alloc = dir.join(rrd::ALLOC_DIR);
        let node: fn(&str) -> bool = |s| s == "node";
        let uuid: fn(&str) -> bool = |s| s.parse::<Uuid>().is_ok();
        let gpu: fn(&str) -> bool = |s| GpuAddr::parse(s).is_some();
        let places = [
            (dir.clone(), node),
            (dir.join("vm"), uuid),
            (dir.join("pool"), uuid),
            (alloc.clone(), node),
            (alloc.join("vm"), uuid),
            (alloc.join("pool"), uuid),
            (dir.join(rrd::POWER_DIR), node),
            (dir.join(rrd::GPU_DIR), gpu),
            (dir.join(rrd::VM_GPU_DIR), uuid),
            (dir.join(rrd::LB_DIR), uuid),
            (dir.join(rrd::LB_SCALE_DIR), uuid),
            (dir.join(rrd::LB_PROXY_DIR), uuid),
        ];
        let now = std::time::SystemTime::now();
        let mut removed = 0;
        for (place, stem_ok) in places {
            let Ok(entries) = std::fs::read_dir(&place) else {
                continue;
            };
            for e in entries.filter_map(Result::ok) {
                let Some(name) = e.file_name().to_str().map(str::to_string) else {
                    continue;
                };
                let old = e
                    .metadata()
                    .ok()
                    .filter(|m| m.is_file())
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| now.duration_since(t).ok())
                    .is_some_and(|age| age > keep);
                if !old || !rrd::is_aside(&name, stem_ok) {
                    continue;
                }
                match std::fs::remove_file(e.path()) {
                    Ok(()) => {
                        removed += 1;
                        tracing::info!(file = %e.path().display(), "removed an old set-aside metrics history file");
                    }
                    Err(err) => {
                        tracing::warn!(file = %e.path().display(), error = %err, "cannot remove an old set-aside metrics history file")
                    }
                }
            }
        }
        removed
    }

    /// 시리즈 파일을 닫고 지운다. 막히는 호출이다.
    fn remove(&self, key: Key) -> io::Result<()> {
        let Some(dir) = &self.dir else {
            return Ok(());
        };
        // 지우는 동안 다른 쪽이 같은 파일을 열어 지운 파일의 핸들을 목록에 두지 않게 한다.
        let _opening = self.opening.lock().unwrap();
        self.open.lock().unwrap().files.remove(&key);
        match std::fs::remove_file(key.path(dir)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

/// VM 기록 파일을 다른 노드에 밀어 넘기는 쪽(시험은 가짜를 넣는다)
#[async_trait]
pub trait HistoryPusher: Send + Sync {
    /// 노드 `node`에 VM `vm`의 기록 파일을 보낸다. 받은 쪽이 합쳐 디스크에 썼으면 `Ok`다.
    async fn push(&self, node: Uuid, vm: Uuid, bytes: Vec<u8>) -> Result<(), HistoryError>;
}

/// 노드 간 RPC(`PushMetricsHistory`)로 밀어 넘긴다.
pub struct PeerPusher {
    pub cluster: Arc<Cluster>,
    pub peers: Arc<Peers>,
}

#[async_trait]
impl HistoryPusher for PeerPusher {
    async fn push(&self, node: Uuid, vm: Uuid, bytes: Vec<u8>) -> Result<(), HistoryError> {
        let addr = (self
            .cluster
            .members()
            .addr(NodeId(node))
            .map(str::to_string))
        .ok_or_else(|| HistoryError::Unreachable(format!("node {node} is not a cluster member")))?;
        self.peers
            .push_metrics_history(NodeId(node), &addr, vm, bytes.into(), PUSH_TIMEOUT)
            .await
    }
}

/// 기록 쓰기 설정
#[derive(Debug, Clone, Copy)]
pub struct WriterConfig {
    /// 기록 주기(벽시계 경계에 맞춘다)
    pub flush: Duration,
    /// 밀어 넘기기·정리 주기
    pub scan: Duration,
    /// 시작한 뒤 첫 정리까지
    pub first_scan: Duration,
    /// VM이 바뀐 것을 본 뒤 정리를 앞당기기까지
    pub after_change: Duration,
}

impl Default for WriterConfig {
    fn default() -> Self {
        Self {
            flush: Duration::from_secs(DEFAULT_FLUSH_SECS),
            scan: SCAN_INTERVAL,
            first_scan: FIRST_SCAN,
            after_change: SCAN_AFTER_CHANGE,
        }
    }
}

/// 분마다 기록하고, 주기마다 VM 기록을 주인 노드에 밀어 넘기고 지운 VM·풀의 파일을 정리하는 작업(위트니스에는 없다)
pub struct HistoryWriter {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl HistoryWriter {
    pub fn spawn(
        history: Arc<History>,
        cluster: Arc<Cluster>,
        pools: Arc<PoolLevels>,
        pusher: Arc<dyn HistoryPusher>,
        config: WriterConfig,
    ) -> Self {
        let scanner = Scanner::new(history.clone(), cluster, pusher);
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run_writer(history, scanner, pools, config, rx)),
        }
    }

    /// 마지막으로 한 번 기록하고 멈춘다.
    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

/// 다음 기록까지 기다릴 시간: 벽시계 `now`의 다음 주기 경계 + 1초. 시계가 뛰어도 주기 하나보다 길지 않다.
fn until_next_flush(now: i64, period: Duration) -> Duration {
    let period = i64::try_from(period.as_millis()).unwrap_or(i64::MAX).max(1);
    let next = (now - FLUSH_DELAY_MS).div_euclid(period) * period + period + FLUSH_DELAY_MS;
    Duration::from_millis(u64::try_from(next - now).unwrap_or(0).min(period as u64))
}

async fn flush(history: &Arc<History>, pools: &PoolLevels) {
    let (history, pools) = (history.clone(), pools.get());
    if let Err(e) = tokio::task::spawn_blocking(move || history.flush(&pools)).await {
        tracing::error!(error = %e, "the metrics history flush panicked");
    }
}

async fn run_writer(
    history: Arc<History>,
    scanner: Scanner,
    pools: Arc<PoolLevels>,
    config: WriterConfig,
    mut shutdown: oneshot::Receiver<()>,
) {
    let (cluster, pusher) = (scanner.cluster.clone(), scanner.pusher.clone());
    let mut next_scan = tokio::time::Instant::now() + config.first_scan;
    let mut watch: Option<Watch> = None;
    // 정리는 따로 돈다(밀어 넘기기가 늦어도 기록 주기를 놓치지 않게). 도는 동안 정리기는 작업이 가진다.
    let mut idle = Some(scanner);
    let mut scanning: Option<JoinHandle<Scanner>> = None;
    // 정리가 도는 동안 VM이 바뀌어 앞당길 다음 정리
    let mut soon: Option<tokio::time::Instant> = None;
    loop {
        let wait = until_next_flush(history.clock.now_ms(), config.flush);
        if watch.is_none() {
            watch = cluster
                .list::<VmSpec>()
                .ok()
                .and_then(|(revision, _)| cluster.watch(revision).ok());
        }
        tokio::select! {
            _ = &mut shutdown => {
                if let Some(task) = scanning.take() {
                    task.abort();
                }
                flush(&history, &pools).await;
                return;
            }
            () = tokio::time::sleep(wait) => flush(&history, &pools).await,
            () = tokio::time::sleep_until(next_scan), if idle.is_some() => {
                let mut scanner = idle.take().unwrap();
                scanning = Some(tokio::spawn(async move {
                    scanner.scan().await;
                    scanner
                }));
            }
            done = async { scanning.as_mut().unwrap().await }, if scanning.is_some() => {
                scanning = None;
                idle = Some(match done {
                    Ok(scanner) => scanner,
                    Err(e) => {
                        tracing::error!(error = %e, "the metrics history scan panicked");
                        Scanner::new(history.clone(), cluster.clone(), pusher.clone())
                    }
                });
                let regular = tokio::time::Instant::now() + config.scan;
                next_scan = soon.take().map_or(regular, |t| t.min(regular));
            }
            changed = vm_changed(&mut watch, &history) => if changed {
                let at = tokio::time::Instant::now() + config.after_change;
                next_scan = next_scan.min(at);
                if scanning.is_some() {
                    soon = Some(soon.map_or(at, |t| t.min(at)));
                }
            },
        }
    }
}

/// 이 노드에 기록 파일이 있는 VM이 바뀌거나 지워질 때까지 기다린다(true). 구독이 끊기면 버리고 false로 돌아가 다시
/// 구독하게 한다.
async fn vm_changed(watch: &mut Option<Watch>, history: &History) -> bool {
    let Some(w) = watch else {
        return std::future::pending().await;
    };
    loop {
        match w.next().await {
            Ok(
                WatchEvent::Put {
                    kind: Kind::Vm,
                    resource,
                }
                | WatchEvent::Deleted {
                    kind: Kind::Vm,
                    resource,
                    ..
                },
            ) => {
                if let Some(dir) = &history.dir
                    && rrd::vm_path(dir, resource.id).exists()
                {
                    return true;
                }
            }
            Ok(WatchEvent::Reset { .. }) | Err(_) => {
                *watch = None;
                return false;
            }
            Ok(_) => {}
        }
    }
}

/// 밀어 넘길 (주인 노드, VM)을 주인마다 돌아가며 늘어놓는다(리뷰 2 #8: 답하지 않는 노드의 VM이 앞에 몰려 한 차례
/// 기한을 다 쓰고 다른 노드의 VM이 늘 남지 않게). 주인 순서는 처음 나온 순서, 한 주인 안은 받은 순서다.
fn by_owner<T>(pushes: Vec<(Uuid, T)>) -> Vec<(Uuid, T)> {
    let mut owners: Vec<(Uuid, std::collections::VecDeque<T>)> = Vec::new();
    for (owner, vm) in pushes {
        match owners.iter_mut().find(|(o, _)| *o == owner) {
            Some((_, vms)) => vms.push_back(vm),
            None => owners.push((owner, [vm].into())),
        }
    }
    let mut out = Vec::new();
    while !owners.is_empty() {
        owners.retain_mut(|(owner, vms)| {
            if let Some(vm) = vms.pop_front() {
                out.push((*owner, vm));
            }
            !vms.is_empty()
        });
    }
    out
}

/// 노드 기록 `node`가 GPU 목록을 알렸고 그 안에 주소 `a`가 없다(계획 94-6 — GPU 파일을 지울 후보)
fn gpu_gone(node: Option<&orbivisor_types::node::Node>, a: GpuAddr) -> bool {
    let address = a.to_string();
    node.and_then(|n| n.status.gpus.as_ref())
        .is_some_and(|g| !g.devices.iter().any(|d| d.address == address))
}

/// 앞 정리 차례에 지울 후보였던 파일(두 차례 연속 후보여야 지운다)
#[derive(Debug, Default)]
struct Seen {
    /// VM·풀 기록과 그 할당·프로비전 기록(계획 81)
    keys: HashSet<Key>,
}

struct Scanner {
    history: Arc<History>,
    cluster: Arc<Cluster>,
    pusher: Arc<dyn HistoryPusher>,
    seen: Seen,
    /// 받는 쪽이 `Invalid`나 `Disabled`로 거절한 VM 기록(할당 기록은 따로): (연속 거절 수, 다시 보낼 수 있는 때)
    refused: Mutex<HashMap<Key, (u32, tokio::time::Instant)>>,
    /// 한 차례의 밀어 넘기기를 모두 기다리는 시간
    push_deadline: Duration,
}

impl Scanner {
    fn new(history: Arc<History>, cluster: Arc<Cluster>, pusher: Arc<dyn HistoryPusher>) -> Self {
        Self {
            history,
            cluster,
            pusher,
            seen: Seen::default(),
            refused: Mutex::default(),
            push_deadline: PUSH_DEADLINE,
        }
    }

    /// VM 파일을 훑어 주인이 다른 노드인 VM의 기록을 밀어 넘기고(받은 쪽이 합치면 지움), Raft에 없는 VM·풀의 파일을
    /// 계획 59 상태 디렉터리 정리와 같은 규칙으로 지운다: 두 차례 연속 후보, 리더 확인 읽기(`read_index`) 성공, 그
    /// id를 대상으로 하는 끝나지 않은 Task 없음, 지우기 바로 전에 다시 읽어도 없음. 이 노드에서 아직 재는 VM은 두지
    /// 않는다. 목록을 읽지 못하면 아무것도 하지 않는다. 밀어 넘기기는 동시에 여럿을 하고 모두 합쳐
    /// `push_deadline`까지만 기다린다(남은 것은 다음 차례). 30일 넘은 옆으로 옮긴 파일·임시 파일도 지운다.
    async fn scan(&mut self) {
        let history = self.history.clone();
        let files = tokio::task::spawn_blocking(move || {
            history.sweep_aside(ASIDE_KEEP);
            let keys = |kind, key: fn(Uuid) -> Key| {
                history.files(kind).into_iter().map(key).collect::<Vec<_>>()
            };
            (
                [
                    keys(SeriesKind::Vm, Key::Vm),
                    keys(SeriesKind::VmAlloc, Key::VmAlloc),
                    keys(SeriesKind::VmGpu, Key::VmGpu),
                ]
                .concat(),
                [
                    keys(SeriesKind::Pool, Key::Pool),
                    keys(SeriesKind::PoolProv, Key::PoolProv),
                    keys(SeriesKind::Lb, Key::Lb),
                    keys(SeriesKind::LbScale, Key::LbScale),
                    keys(SeriesKind::LbProxy, Key::LbProxy),
                ]
                .concat(),
                history.gpu_files(),
            )
        })
        .await;
        let Ok((vm_files, other_files, gpu_files)) = files else {
            return;
        };
        if vm_files.is_empty() && other_files.is_empty() && gpu_files.is_empty() {
            self.seen = Seen::default();
            return;
        }
        let caught_up = match self.cluster.read_index(SWEEP_READ_TIMEOUT).await {
            Ok(_) => true,
            Err(e) => {
                tracing::info!(error = %e, "cannot confirm the cluster state with the leader; not removing metrics history");
                false
            }
        };
        let (Ok((_, vms)), Ok((_, tasks)), Ok((_, pools)), Ok((_, lbs)), Ok((_, nodes))) = (
            self.cluster.list::<VmSpec>(),
            self.cluster.list::<TaskSpec>(),
            self.cluster.list::<StoragePoolSpec>(),
            self.cluster.list::<LoadBalancerSpec>(),
            self.cluster.list::<NodeSpec>(),
        ) else {
            return;
        };
        let me = self.cluster.id().0;
        let now = self.history.clock.now_ms();
        let busy = |id: Uuid| {
            tasks
                .iter()
                .any(|t| t.spec.target == id && !t.status.state.is_finished())
        };
        let mut seen = Seen::default();
        let mut pushes = Vec::new();
        let clock = tokio::time::Instant::now();
        for key in vm_files {
            let Some(id) = key.vm() else { continue };
            // 아직 재는 중이거나 기록하지 않은 점이 있으면 다음 차례에 본다(리뷰 2 #3: 밀어 넘긴 뒤 다음 기록이 파일을
            // 다시 만들지 않게).
            if busy(id)
                || (self.history.store.last_vm_t(id)).is_some_and(|t| now - t < BUSY_MS)
                || self.history.vm_pending(id)
            {
                continue;
            }
            let Some(vm) = vms.iter().find(|vm| vm.id == id) else {
                seen.keys.insert(key);
                if caught_up && self.seen.keys.contains(&key) {
                    self.remove_gone(key).await;
                }
                continue;
            };
            let Some(owner) = vm.status.node.or(vm.spec.node).filter(|o| *o != me) else {
                continue;
            };
            // 받는 쪽이 온라인이고 기록을 알 때만 보낸다(옛 노드는 다음 차례에 다시 본다). 할당 기록은 용량 예측을
            // 아는 노드에만 보낸다(앞 판은 그 파일을 받을 수 없다 — 계획 81 리뷰 1).
            let feature = match key {
                Key::VmAlloc(_) => CAPACITY_FORECAST,
                Key::VmGpu(_) => GPU,
                _ => METRICS_HISTORY,
            };
            let ready = nodes.iter().any(|n| {
                n.id == owner && n.status.online && n.status.features.iter().any(|f| f == feature)
            });
            let refused =
                (self.refused.lock().unwrap().get(&key)).is_some_and(|(_, at)| *at > clock);
            if ready && !refused {
                pushes.push((owner, key));
            }
        }
        for key in other_files {
            let (id, kept) = match key {
                Key::Pool(id) | Key::PoolProv(id) => (id, pools.iter().any(|p| p.id == id)),
                Key::Lb(id) | Key::LbScale(id) | Key::LbProxy(id) => {
                    (id, lbs.iter().any(|l| l.id == id))
                }
                _ => continue,
            };
            if busy(id) || kept {
                continue;
            }
            seen.keys.insert(key);
            if caught_up && self.seen.keys.contains(&key) {
                self.remove_gone(key).await;
            }
        }
        // GPU 파일(계획 94-6): 이 노드가 알린 GPU 목록(`status.gpus`)에서 빠진 장치의 것. 목록을 아직 알리지 않았으면 둔다.
        let mine = nodes.iter().find(|n| n.id == me);
        for a in gpu_files {
            if !gpu_gone(mine, a) {
                continue;
            }
            let key = Key::Gpu(a);
            seen.keys.insert(key);
            if caught_up && self.seen.keys.contains(&key) {
                self.remove_gone(key).await;
            }
        }
        self.seen = seen;
        self.refused
            .lock()
            .unwrap()
            .retain(|key, _| key.vm().is_some_and(|id| vms.iter().any(|vm| vm.id == id)));
        let this = &*self;
        let all = futures_util::stream::iter(by_owner(pushes))
            .for_each_concurrent(PUSH_CONCURRENCY, |(owner, id)| this.push(owner, id));
        if tokio::time::timeout(self.push_deadline, all).await.is_err() {
            tracing::info!(
                "pushing metrics history took too long; the rest waits for the next scan"
            );
        }
    }

    /// VM 기록(또는 그 할당 기록)을 주인 노드 `owner`에 밀어 넘기고, 받은 쪽이 합쳤으면 이 노드의 파일을 지운다.
    async fn push(&self, owner: Uuid, key: Key) {
        let Some(vm) = key.vm() else { return };
        let history = self.history.clone();
        let (bytes, seq) = match tokio::task::spawn_blocking(move || history.file_bytes(key)).await
        {
            Ok(Ok(Some(read))) => read,
            Ok(Ok(None)) | Err(_) => return,
            Ok(Err(e)) => {
                tracing::warn!(vm = %vm, error = %e, "cannot read metrics history to push");
                return;
            }
        };
        let result = self.pusher.push(owner, vm, bytes).await;
        if !matches!(
            result,
            Err(HistoryError::Invalid(_) | HistoryError::Disabled)
        ) {
            self.refused.lock().unwrap().remove(&key);
        }
        match result {
            Ok(()) => {
                let history = self.history.clone();
                match tokio::task::spawn_blocking(move || history.remove_pushed(key, seq)).await {
                    Ok(Ok(true)) => {
                        tracing::info!(vm = %vm, node = %owner, "pushed metrics history to the VM's node")
                    }
                    // 읽은 뒤 바뀌었다(합쳐 넣었거나 새 점): 두고 다음 차례에 다시 보낸다.
                    Ok(Ok(false)) => {
                        tracing::info!(vm = %vm, node = %owner, "metrics history changed while pushing; keeping it for the next scan")
                    }
                    Ok(Err(e)) => {
                        tracing::warn!(vm = %vm, error = %e, "cannot remove pushed metrics history")
                    }
                    Err(_) => {}
                }
            }
            // 옛 노드: 파일을 두고 다음 차례에 다시 본다(기록을 알리는 노드에만 보내므로 드물다).
            Err(e @ HistoryError::Unsupported) => {
                tracing::debug!(vm = %vm, node = %owner, error = %e, "the VM's node does not take metrics history; keeping it");
            }
            // 받는 쪽이 이 파일을 받을 수 없거나(옛 형식 등) 기록을 껐다: 파일은 두고(나중에 켜면 넘어가게) 거절할
            // 때마다 두 배로 늦춰 다시 본다(리뷰 2 #1).
            Err(e @ (HistoryError::Invalid(_) | HistoryError::Disabled)) => {
                let mut refused = self.refused.lock().unwrap();
                let n = refused.get(&key).map_or(0, |(n, _)| *n).saturating_add(1);
                let wait = REFUSED_BACKOFF
                    .saturating_mul(1 << (n - 1).min(16))
                    .min(MAX_REFUSED_BACKOFF);
                refused.insert(key, (n, tokio::time::Instant::now() + wait));
                if e == HistoryError::Disabled {
                    tracing::info!(vm = %vm, node = %owner, retry_in_secs = wait.as_secs(), "the VM's node has metrics history turned off; keeping it");
                } else {
                    tracing::warn!(vm = %vm, node = %owner, error = %e, retry_in_secs = wait.as_secs(), "the VM's node refused its metrics history; keeping it");
                }
            }
            Err(e) => {
                tracing::warn!(vm = %vm, node = %owner, error = %e, "cannot push metrics history; will retry");
            }
        }
    }

    /// Raft에 없는 VM·풀의 파일을 지우기 바로 전에 다시 읽어 여전히 없으면 지운다.
    async fn remove_gone(&self, key: Key) {
        let still_gone = match key {
            Key::Pool(id) | Key::PoolProv(id) => {
                matches!(self.cluster.get::<StoragePoolSpec>(id), Ok(None))
            }
            Key::Lb(id) | Key::LbScale(id) | Key::LbProxy(id) => {
                matches!(self.cluster.get::<LoadBalancerSpec>(id), Ok(None))
            }
            Key::Gpu(a) => {
                let me = self.cluster.id().0;
                matches!(self.cluster.get::<NodeSpec>(me), Ok(n) if gpu_gone(n.as_ref(), a))
            }
            Key::Vm(id) | Key::VmAlloc(id) | Key::VmGpu(id) => {
                matches!(self.cluster.get::<VmSpec>(id), Ok(None))
            }
            Key::Node | Key::NodeAlloc | Key::NodePower => false,
        };
        if !still_gone {
            return;
        }
        let history = self.history.clone();
        match tokio::task::spawn_blocking(move || history.remove(key)).await {
            Ok(Ok(())) => {
                tracing::info!(series = ?key, "removed the metrics history of a deleted resource")
            }
            Ok(Err(e)) => {
                tracing::warn!(series = ?key, error = %e, "cannot remove metrics history of a deleted resource")
            }
            Err(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_types::clock::ManualClock;
    use orbivisor_types::metrics::{DIGEST_POINTS, NODE_FIELDS};
    use orbivisor_types::node::NodeStatus;
    use orbivisor_types::resource::Resource;
    use orbivisor_types::storage::PoolBackend;
    use orbivisor_types::task::TaskOp;

    use super::*;
    use crate::bootstrap::tests::single_node;

    /// 6시간 경계(모든 층의 칸 경계)
    const T0: i64 = 21_600_000 * 83_334;
    const GIB: u64 = 1 << 30;

    fn node_at(t: i64, cpu: f64) -> NodeSample {
        NodeSample {
            t,
            cpu: Some(cpu),
            mem_used_mib: Some(100),
            mem_total_mib: None,
            disk_read_bps: None,
            disk_write_bps: None,
            net_rx_bps: None,
            net_tx_bps: None,
            fs_used_mib: None,
            fs_total_mib: None,
            interfaces: Vec::new(),
            temp_max_c: None,
            net_errors: None,
            power_w: None,
            power_source: None,
            power_age_s: None,
            power_estimated: false,
            co2_rate: None,
            gpus: Vec::new(),
            power_gpu_w: None,
            cpu_steal: None,
            cpu_iowait: None,
            disk_latency_ms: None,
        }
    }

    fn vm_at(t: i64, cpu: f64) -> VmSample {
        VmSample {
            t,
            cpu: Some(cpu),
            mem_rss_mib: Some(256),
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
        }
    }

    struct Fx {
        dir: tempfile::TempDir,
        store: Arc<MetricsStore>,
        clock: Arc<ManualClock>,
        history: History,
    }

    impl Fx {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let store = Arc::new(MetricsStore::default());
            let clock = Arc::new(ManualClock::new(T0));
            let history = History::open(Some(dir.path().join(DIR)), store.clone(), clock.clone());
            Self {
                dir,
                store,
                clock,
                history,
            }
        }

        fn metrics_dir(&self) -> PathBuf {
            self.dir.path().join(DIR)
        }

        /// 같은 디렉터리를 빈 저장소로 다시 연다(재시작).
        fn reopen(&self) -> (Arc<MetricsStore>, History) {
            let store = Arc::new(MetricsStore::default());
            let history =
                History::open(Some(self.metrics_dir()), store.clone(), self.clock.clone());
            (store, history)
        }

        /// `T0`부터 5초마다 `n`점(노드 CPU = k, VM CPU = `vm_cpu`)을 넣는다.
        fn push(&self, n: i64, vm: Option<(Uuid, f64)>) {
            for k in 0..n {
                let t = T0 + k * 5_000;
                self.store.push_node(node_at(t, k as f64));
                if let Some((id, cpu)) = vm {
                    self.store.push_vm(id, vm_at(t, cpu));
                }
            }
        }
    }

    fn query(scope: HistoryScope, from: i64, until: i64, points: u16) -> HistoryQuery {
        HistoryQuery {
            scope,
            from,
            until,
            points,
        }
    }

    fn raw(history: &History, key: Key, from: i64, until: i64) -> Vec<Option<f32>> {
        let h = history.handle(key, false).unwrap().unwrap();
        let read = h.lock().unwrap().read(Tier::Raw5s, from, until).unwrap();
        read.column(MetricField::Cpu)
            .unwrap()
            .iter()
            .map(|a| (!a.is_unknown()).then_some(a.avg))
            .collect()
    }

    fn cpu(reply: &HistoryReply) -> &[Option<f32>] {
        &reply.columns["cpu"].avg
    }

    fn counted(n: i64) -> Vec<Option<f32>> {
        (0..n).map(|k| Some(k as f32)).collect()
    }

    /// 2분 동안의 점을 쓰고 다시 열면 저장소에 지난 1시간이 되살아난다. 1시간 조회는 5초 원본이고 백분위가 정확하다.
    #[test]
    fn flushed_points_survive_a_restart() {
        let f = Fx::new();
        let vm = Uuid::from_u128(1);
        f.push(24, Some((vm, 40.0)));
        f.clock.set(T0 + 121_000);
        f.history.flush(&HashMap::new());
        assert!(rrd::node_path(&f.metrics_dir()).exists());
        assert!(rrd::vm_path(&f.metrics_dir(), vm).exists());

        let (store, history) = f.reopen();
        let node = store.node_window(T0, T0 + 115_000);
        assert_eq!(node.len(), 24);
        assert_eq!(node[5], node_at(T0 + 25_000, 5.0));
        assert_eq!(store.vm_window(vm, T0, T0 + 115_000).len(), 24);

        let q = query(HistoryScope::Node, T0, T0 + 115_000, 300);
        let reply = history.read(&q).unwrap();
        assert_eq!(
            (reply.tier, reply.step_ms, reply.start),
            (Tier::Raw5s, 5_000, T0)
        );
        assert_eq!(cpu(&reply), counted(24));
        // 5초 층은 AVG=MAX=MIN
        assert_eq!(reply.columns["cpu"].max, counted(24));
        assert_eq!(reply.columns["mem_used"].avg, vec![Some(100.0); 24]);
        let pct = reply.pct["cpu"];
        assert_eq!(
            (pct.p50, pct.p95, pct.approx),
            (Some(11.0), Some(22.0), false)
        );
        assert_eq!(reply.stats["cpu"].max, Some(23.0));
        assert_eq!(reply.covered_from, None);
        // 되살린 점은 다시 쓰지 않는다(시계 뒤로 경고 없음).
        history.flush(&HashMap::new());
        assert!(history.behind.lock().unwrap().is_empty());
    }

    /// 계획 93-2: 전력을 아는 노드 점만 `power/node.rrd`에 쓰고(원천이 없으면 파일을 만들지 않음), `Power` 조회는 칸
    /// 그대로(묶지 않음) 전력·탄소율 열을 낸다. 다시 열면 노드 점에 전력이 되살아난다.
    #[test]
    fn power_is_written_apart_and_read_whole() {
        let f = Fx::new();
        f.push(4, None);
        f.clock.set(T0 + 21_000);
        f.history.flush(&HashMap::new());
        assert!(rrd::node_path(&f.metrics_dir()).exists());
        assert!(
            !rrd::node_power_path(&f.metrics_dir()).exists(),
            "no power reading, no power file"
        );
        let q = query(HistoryScope::Power, T0, T0 + 115_000, 10);
        let r = f.history.read(&q).unwrap();
        assert!(r.columns["power_w"].avg.iter().all(Option::is_none));

        for k in 4..24 {
            let mut s = node_at(T0 + k * 5_000, 1.0);
            s.power_w = Some(200.0 + k as f64);
            s.co2_rate = (k % 2 == 0).then_some(80.0);
            f.store.push_node(s);
        }
        // 아직 쓰지 않은 점도 5초 층 조회에 든다.
        let r = f.history.read(&q).unwrap();
        assert_eq!(r.columns["power_w"].avg[4], Some(204.0));
        f.clock.set(T0 + 121_000);
        f.history.flush(&HashMap::new());
        assert!(rrd::node_power_path(&f.metrics_dir()).exists());
        // 노드 기록 파일의 칸 목록은 그대로다(전력 열이 없다).
        let node = f
            .history
            .read(&query(HistoryScope::Node, T0, T0 + 115_000, 300))
            .unwrap();
        assert!(!node.columns.contains_key("power_w"));

        let (store, history) = f.reopen();
        let r = history.read(&q).unwrap();
        assert_eq!((r.tier, r.step_ms, r.start), (Tier::Raw5s, 5_000, T0));
        // 점 수(10)로 묶지 않는다: 24칸 그대로
        assert_eq!(r.columns["power_w"].avg.len(), 24);
        assert_eq!(r.columns["power_w"].avg[..4], [None; 4]);
        assert_eq!(r.columns["power_w"].avg[5], Some(205.0));
        assert_eq!(r.columns["co2_rate"].avg[4], Some(80.0));
        assert_eq!(r.columns["co2_rate"].avg[5], None);
        assert!(r.stats.is_empty() && r.pct.is_empty());
        let restored = store.node_window(T0, T0 + 115_000);
        assert_eq!(restored[0].power_w, None);
        assert_eq!(restored[6].power_w, Some(206.0));
        assert_eq!(restored[6].co2_rate, Some(80.0));
        assert_eq!(restored[7].co2_rate, None);
        // 하루 범위는 1분 층
        let day = history
            .read(&query(
                HistoryScope::Power,
                T0 - 86_000_000,
                T0 + 120_000,
                300,
            ))
            .unwrap();
        assert_eq!(day.tier, Tier::Min1);
        // 닫힌 마지막 분(T0+1분~2분, 12~23번째 점)의 평균
        assert_eq!(
            day.columns["power_w"].avg.iter().flatten().last(),
            Some(&217.5)
        );
    }

    /// 계획 93-2: 유휴 W는 기록할 때 전력 기록의 Min30 칸으로 배우고, 배우면 하루, 못 배우면 한 시간 뒤에 다시 본다.
    #[test]
    fn idle_learning_reads_the_power_history_daily() {
        let f = Fx::new();
        let calls = Arc::new(Mutex::new(Vec::<(usize, Option<f64>)>::new()));
        let answer = Arc::new(Mutex::new(false));
        {
            let (calls, answer) = (calls.clone(), answer.clone());
            f.history
                .learn_idle_into(Arc::new(move |mins: &[f64], avgs: &[f64]| {
                    let known = mins
                        .iter()
                        .copied()
                        .filter(|v| !v.is_nan())
                        .collect::<Vec<_>>();
                    assert_eq!(mins.len(), avgs.len());
                    calls
                        .lock()
                        .unwrap()
                        .push((known.len(), known.first().copied()));
                    *answer.lock().unwrap()
                }));
        }
        let push = |ks: std::ops::Range<i64>| {
            for k in ks {
                let mut s = node_at(T0 + k * 5_000, 1.0);
                s.power_w = Some(if k == 100 { 250.0 } else { 300.0 });
                f.store.push_node(s);
            }
        };
        push(0..24);
        f.clock.set(T0 + 121_000);
        f.history.flush(&HashMap::new());
        // Min30 칸은 아직 닫히지 않았다 — 값 있는 칸 없음, 한 시간 뒤에 다시
        assert_eq!(calls.lock().unwrap().as_slice(), &[(0, None)]);
        push(24..360);
        f.clock.set(T0 + 1_801_000);
        f.history.flush(&HashMap::new());
        assert_eq!(calls.lock().unwrap().len(), 1);
        *answer.lock().unwrap() = true;
        f.clock.set(T0 + 121_000 + 3_600_000);
        f.history.flush(&HashMap::new());
        // 첫 30분 칸이 닫혔다: MIN = 250 W
        assert_eq!(calls.lock().unwrap()[1], (1, Some(250.0)));
        // 배웠으면 하루 동안 다시 보지 않는다
        f.clock.set(T0 + 121_000 + 7_200_000);
        f.history.flush(&HashMap::new());
        assert_eq!(calls.lock().unwrap().len(), 2);
    }

    /// 1시간보다 긴 범위는 1분 층(AVG·MAX·MIN)이고 백분위는 근사다. 앞 칸을 모르면 `covered_from`이 알린다.
    #[test]
    fn longer_ranges_read_minute_buckets() {
        let f = Fx::new();
        f.push(24, None);
        f.clock.set(T0 + 121_000);
        f.history.flush(&HashMap::new());
        let q = query(HistoryScope::Node, T0 - 7_200_000, T0 + 121_000, 300);
        let reply = f.history.read(&q).unwrap();
        assert_eq!((reply.tier, reply.step_ms), (Tier::Min1, 60_000));
        assert_eq!(reply.start, T0 - 7_200_000);
        let col = &reply.columns["cpu"];
        assert_eq!(col.avg.len(), 123);
        assert_eq!(&col.avg[120..], [Some(5.5), Some(17.5), None]);
        assert_eq!(&col.max[120..], [Some(11.0), Some(23.0), None]);
        assert_eq!(&col.min[120..], [Some(0.0), Some(12.0), None]);
        assert!(col.avg[..120].iter().all(Option::is_none));
        assert_eq!(reply.covered_from, Some(T0));
        let stat = reply.stats["cpu"];
        assert_eq!(
            (stat.avg, stat.max, stat.min),
            (Some(11.5), Some(23.0), Some(0.0))
        );
        assert!(reply.pct["cpu"].approx);

        // 점 수 상한으로 묶는다.
        let reply = f.history.read(&HistoryQuery { points: 50, ..q }).unwrap();
        assert_eq!(reply.step_ms, 3 * 60_000);
        assert_eq!(cpu(&reply).len(), 41);
        assert_eq!(cpu(&reply)[40], Some(11.5));
    }

    /// 아직 파일에 쓰지 않은 점은 저장소에서 메운다. 기록을 끈 노드도 1시간은 메모리로 답하고 밀어 넘기기는 거절한다.
    #[test]
    fn unflushed_points_come_from_memory() {
        let f = Fx::new();
        f.push(6, None);
        f.clock.set(T0 + 30_000);
        let q = query(HistoryScope::Node, T0, T0 + 25_000, 300);
        assert_eq!(cpu(&f.history.read(&q).unwrap()), counted(6));

        let store = Arc::new(MetricsStore::default());
        let off = History::open(None, store.clone(), f.clock.clone());
        assert!(!off.enabled());
        store.push_node(node_at(T0, 3.0));
        off.flush(&HashMap::new());
        let reply = off.read(&q).unwrap();
        assert_eq!(cpu(&reply)[0], Some(3.0));
        assert_eq!(off.receive(Uuid::nil(), b"x"), Err(HistoryError::Disabled));
        let vm = off
            .read(&query(
                HistoryScope::Vm { id: Uuid::nil() },
                T0,
                T0 + 25_000,
                300,
            ))
            .unwrap();
        assert!(cpu(&vm).iter().all(Option::is_none));
        // 잘못된 조회
        let bad = off
            .read(&query(HistoryScope::Node, T0, T0, 300))
            .unwrap_err();
        assert!(matches!(bad, HistoryError::Invalid(_)), "{bad:?}");
    }

    /// 시계가 1시간 안으로 뒤로 가면 쓰지 않고(한 번 경고), 1시간 넘게 뒤로 가면 뒤 칸을 지우고 이어 쓴다.
    #[test]
    fn a_clock_going_back_is_skipped_or_rewound() {
        let f = Fx::new();
        f.push(24, None);
        f.clock.set(T0 + 121_000);
        f.history.flush(&HashMap::new());

        f.store.push_node(node_at(T0 + 60_000, 999.0));
        f.history.flush(&HashMap::new());
        assert!(f.history.behind.lock().unwrap().contains(&Key::Node));
        assert_eq!(raw(&f.history, Key::Node, T0, T0 + 115_000), counted(24));

        f.clock.set(T0 - 7_200_000 + 1_000);
        f.store.push_node(node_at(T0 - 7_200_000, 7.0));
        f.history.flush(&HashMap::new());
        assert!(f.history.behind.lock().unwrap().is_empty());
        assert_eq!(
            raw(&f.history, Key::Node, T0 - 7_200_000, T0 - 7_200_000),
            [Some(7.0)]
        );
        let h = f.history.handle(Key::Node, false).unwrap().unwrap();
        assert_eq!(
            h.lock().unwrap().last(Tier::Raw5s),
            Some((T0 - 7_200_000) / 5_000)
        );
    }

    /// 풀은 지난 기록 뒤의 5초 칸마다 지금 값(MiB)을 쓴다(처음은 지금 칸 하나).
    #[test]
    fn pools_are_written_for_every_bucket_since_the_last_flush() {
        let f = Fx::new();
        let pool = Uuid::from_u128(5);
        let levels = HashMap::from([(pool, (10 * GIB, 4 * GIB))]);
        f.clock.set(T0 + 61_000);
        f.history.flush(&levels);
        f.clock.set(T0 + 121_000);
        f.history.flush(&levels);
        let reply = f
            .history
            .read(&query(
                HistoryScope::Pool { id: pool },
                T0,
                T0 + 121_000,
                300,
            ))
            .unwrap();
        let used = &reply.columns["pool_used"].avg;
        assert_eq!(used.len(), 25);
        assert!(used[..12].iter().all(Option::is_none));
        assert!(used[12..].iter().all(|v| *v == Some(6_144.0)));
        assert_eq!(reply.columns["pool_total"].avg[24], Some(10_240.0));
        // 같은 5초 안에 다시 기록해도(멈출 때) 시계가 뒤로 갔다고 보지 않는다.
        f.history.flush(&levels);
        assert!(f.history.behind.lock().unwrap().is_empty());
        assert_eq!(reply.covered_from, Some(T0 + 60_000));
        // 닫힌 1분 칸
        let day = f
            .history
            .read(&query(
                HistoryScope::Pool { id: pool },
                T0 - 7_200_000,
                T0 + 121_000,
                300,
            ))
            .unwrap();
        assert_eq!(day.columns["pool_used"].avg[121], Some(6_144.0));
        // 이 노드에 없는 풀
        let none = f
            .history
            .read(&query(
                HistoryScope::Pool { id: Uuid::nil() },
                T0,
                T0 + 60_000,
                300,
            ))
            .unwrap();
        assert!(none.columns["pool_used"].avg.iter().all(Option::is_none));
    }

    /// 밀어 넘긴 파일은 받는 쪽 파일과 합쳐지고, 잘못된 파일은 거절한다.
    #[test]
    fn pushed_history_is_merged_and_bad_files_are_refused() {
        let a = Fx::new();
        let vm = Uuid::from_u128(2);
        a.push(24, Some((vm, 30.0)));
        a.clock.set(T0 + 121_000);
        a.history.flush(&HashMap::new());
        let (bytes, _) = a.history.file_bytes(Key::Vm(vm)).unwrap().unwrap();
        assert!(bytes.len() < MAX_HISTORY_BYTES);
        assert_eq!(a.history.file_bytes(Key::Vm(Uuid::nil())).unwrap(), None);

        let b = Fx::new();
        b.clock.set(T0 + 121_000);
        b.history.receive(vm, &bytes).unwrap();
        // 두 번 받아도 같다.
        b.history.receive(vm, &bytes).unwrap();
        let q = query(HistoryScope::Vm { id: vm }, T0, T0 + 115_000, 300);
        assert_eq!(cpu(&b.history.read(&q).unwrap()), vec![Some(30.0); 24]);

        let invalid = |r: Result<(), HistoryError>| matches!(r, Err(HistoryError::Invalid(_)));
        assert!(invalid(b.history.receive(vm, b"not a history file")));
        let node = std::fs::read(rrd::node_path(&a.metrics_dir())).unwrap();
        assert!(invalid(b.history.receive(vm, &node)));
        assert!(invalid(
            b.history.receive(vm, &vec![0; MAX_HISTORY_BYTES + 1])
        ));
        // 받은 쪽 파일은 그대로다.
        assert_eq!(cpu(&b.history.read(&q).unwrap()), vec![Some(30.0); 24]);
        // 리뷰 2: VM 기록·할당이 아닌 파일은 받는 쪽 파일을 만들기 전에 거절한다.
        let fresh = Uuid::from_u128(3);
        assert!(invalid(b.history.receive(fresh, b"not a history file")));
        assert!(invalid(b.history.receive(fresh, &node)));
        assert!(!rrd::vm_path(&b.metrics_dir(), fresh).exists());
        assert!(!rrd::vm_alloc_path(&b.metrics_dir(), fresh).exists());

        a.history.remove(Key::Vm(vm)).unwrap();
        assert!(!rrd::vm_path(&a.metrics_dir(), vm).exists());
        assert_eq!(a.history.file_bytes(Key::Vm(vm)).unwrap(), None);
    }

    /// 모으기는 노드 열의 AVG와 범위 평균 CPU 상위 VM이다.
    #[test]
    fn digests_have_node_averages_and_the_top_vms() {
        let f = Fx::new();
        let (low, high) = (Uuid::from_u128(3), Uuid::from_u128(4));
        f.push(24, Some((low, 10.0)));
        for k in 0..24 {
            f.store.push_vm(high, vm_at(T0 + k * 5_000, 50.0));
        }
        f.clock.set(T0 + 121_000);
        f.history.flush(&HashMap::new());
        let q = query(HistoryScope::Digest { top: 1 }, T0, T0 + 115_000, 12);
        let reply = f.history.read(&q).unwrap();
        let col = &reply.columns["cpu"];
        assert_eq!(col.avg.len(), 12);
        assert_eq!(col.avg[0], Some(0.5));
        assert!(col.max.is_empty() && col.min.is_empty());
        assert!(reply.stats.is_empty() && reply.pct.is_empty());
        assert_eq!(
            reply.top,
            [TopVm {
                vm: high,
                cpu: Some(50.0),
                mem_rss: Some(256.0),
            }]
        );
        let json = serde_json::to_value(&reply).unwrap();
        assert!(json["columns"]["cpu"].get("max").is_none(), "{json}");
        assert_eq!(DIGEST_POINTS, 120);
    }

    /// 열린 파일이 상한을 넘으면 가장 오래 쓰지 않은 VM·풀 파일을 닫는다(노드 파일은 두다).
    #[test]
    fn the_least_recently_used_files_are_closed() {
        let mut f = Fx::new();
        f.history.max_open = 2;
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        for key in [Key::Node, Key::Vm(a), Key::Vm(b), Key::Pool(a)] {
            f.history.handle(key, true).unwrap().unwrap();
        }
        let open = f.history.open.lock().unwrap();
        assert_eq!(open.files.len(), 2);
        assert!(open.files.contains_key(&Key::Node));
        assert!(open.files.contains_key(&Key::Pool(a)));
        drop(open);
        // 닫은 파일도 디스크에 있다.
        assert!(f.history.handle(Key::Vm(a), false).unwrap().is_some());
        assert_eq!(f.history.files(SeriesKind::Vm), [a, b]);
        // 옆으로 옮긴 파일·임시 파일은 시리즈가 아니다.
        let vm_dir = f.metrics_dir().join("vm");
        std::fs::write(vm_dir.join(format!("{a}.rrd.corrupt")), b"").unwrap();
        std::fs::write(vm_dir.join(format!("{b}.rrd.tmp")), b"").unwrap();
        std::fs::write(vm_dir.join("junk.rrd"), b"").unwrap();
        assert_eq!(f.history.files(SeriesKind::Vm), [a, b]);
    }

    #[test]
    fn flushes_follow_the_wall_clock_period() {
        let minute = Duration::from_secs(60);
        assert_eq!(until_next_flush(T0, minute), Duration::from_millis(1_000));
        assert_eq!(until_next_flush(T0 + 1_000, minute), minute);
        assert_eq!(
            until_next_flush(T0 + 30_000, minute),
            Duration::from_millis(31_000)
        );
        let ten = Duration::from_secs(600);
        assert_eq!(
            until_next_flush(T0 + 61_000, ten),
            Duration::from_millis(540_000)
        );
    }

    /// 쉬는 파일은 마지막 원본 칸이 든 6시간 경계까지만 닫는다.
    #[test]
    fn idle_files_close_up_to_their_six_hour_edge() {
        let f = Fx::new();
        let h = f.history.handle(Key::Node, true).unwrap().unwrap();
        let mut rrd = h.lock().unwrap();
        assert_eq!(close_until(&rrd, T0), None);
        rrd.append(T0 + 5_000, &[Some(1.0); NODE_FIELDS.len()])
            .unwrap();
        assert_eq!(close_until(&rrd, T0 + 60_000), Some(T0 + 60_000));
        assert_eq!(close_until(&rrd, T0 + 86_400_000), Some(T0 + 21_600_000));
    }

    #[derive(Default)]
    struct FakePusher {
        pushed: Mutex<Vec<(Uuid, Uuid)>>,
        /// 해 본 밀어 넘기기(거절·멈춤 포함)
        tried: Mutex<Vec<(Uuid, Uuid)>>,
        /// 이 노드는 옛 노드처럼 거절한다.
        old: Option<Uuid>,
        /// 이 노드는 받을 수 없는 파일이라 `Invalid`로 거절한다.
        invalid: Option<Uuid>,
        /// 이 노드는 답하지 않는다.
        hung: Option<Uuid>,
        /// 이 노드는 기록을 꺼 `Disabled`로 거절한다.
        disabled: Option<Uuid>,
    }

    #[async_trait]
    impl HistoryPusher for FakePusher {
        async fn push(&self, node: Uuid, vm: Uuid, bytes: Vec<u8>) -> Result<(), HistoryError> {
            assert!(!bytes.is_empty());
            self.tried.lock().unwrap().push((node, vm));
            if self.old == Some(node) {
                return Err(HistoryError::Unsupported);
            }
            if self.invalid == Some(node) {
                return Err(HistoryError::Invalid("unknown field id".into()));
            }
            if self.hung == Some(node) {
                return std::future::pending().await;
            }
            if self.disabled == Some(node) {
                return Err(HistoryError::Disabled);
            }
            self.pushed.lock().unwrap().push((node, vm));
            Ok(())
        }
    }

    async fn add_node(cluster: &Cluster, name: &str, features: &[&str]) -> Uuid {
        let node = Resource::new(
            name,
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: format!("{name}:8006"),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        cluster.create(&node).await.unwrap();
        let status = NodeStatus {
            online: true,
            features: features.iter().map(|f| f.to_string()).collect(),
            ..Default::default()
        };
        cluster
            .update_status::<NodeSpec>(node.id, &status)
            .await
            .unwrap();
        node.id
    }

    async fn add_vm(cluster: &Cluster, name: &str, node: Option<Uuid>) -> Uuid {
        let spec: VmSpec = serde_json::from_value(serde_json::json!({
            "cpu": { "cores": 1 },
            "memory_mib": 256,
            "machine": "q35",
            "disks": [],
            "nics": [],
            "power": "stopped",
            "node": node,
        }))
        .unwrap();
        let vm = Resource::new(name, spec);
        cluster.create(&vm).await.unwrap();
        vm.id
    }

    fn test_vm(name: &str, cores: u32, memory_mib: u32) -> Vm {
        let spec: VmSpec = serde_json::from_value(serde_json::json!({
            "cpu": { "cores": cores },
            "memory_mib": memory_mib,
            "machine": "q35",
            "disks": [],
            "nics": [],
            "power": "running",
        }))
        .unwrap();
        Resource::new(name, spec)
    }

    fn test_pool(name: &str, backend: serde_json::Value) -> StoragePool {
        let spec: StoragePoolSpec =
            serde_json::from_value(serde_json::json!({ "backend": backend })).unwrap();
        Resource::new(name, spec)
    }

    fn test_volume(pool: &str, size: u64, node: Option<Uuid>) -> Volume {
        let spec: VolumeSpec = serde_json::from_value(
            serde_json::json!({ "pool": pool, "size_bytes": size, "format": "qcow2" }),
        )
        .unwrap();
        let mut v: Volume = Resource::new("v", spec);
        v.status.node = node;
        v
    }

    /// 계획 81: 노드 할당은 이 노드에 자리 잡은(QEMU가 떠 있는) VM만, 풀 프로비전은 공유 풀이면 모든 볼륨, 로컬 풀이면
    /// 이 노드의 볼륨만 센다.
    #[test]
    fn allocations_follow_the_capacity_rules() {
        let (me, other) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let mut here = test_vm("here", 2, 1024);
        here.status.phase = orbivisor_types::vm::VmPhase::Running;
        here.status.node = Some(me);
        let mut migrating = test_vm("migrating", 1, 512);
        migrating.status.phase = orbivisor_types::vm::VmPhase::Migrating;
        migrating.status.node = Some(me);
        let mut elsewhere = test_vm("elsewhere", 4, 4096);
        elsewhere.status.phase = orbivisor_types::vm::VmPhase::Running;
        elsewhere.status.node = Some(other);
        // 멈춘 VM은 `status.node`가 남아도 세지 않는다.
        let mut stopped = test_vm("stopped", 8, 8192);
        stopped.status.node = Some(me);
        // 노드 합에서 전용 CPU VM의 vCPU와 hugepages VM의 메모리는 뺀다(예측 기준과 같은 몫 — 리뷰 1).
        let mut dedicated = test_vm("dedicated", 4, 256);
        dedicated.spec.cpu.policy = CpuPolicy::Dedicated;
        dedicated.status.phase = orbivisor_types::vm::VmPhase::Running;
        dedicated.status.node = Some(me);
        let mut huge = test_vm("huge", 2, 4096);
        huge.spec.hugepages = Some(orbivisor_types::numa::PageSize::Size2M);
        huge.status.phase = orbivisor_types::vm::VmPhase::Running;
        huge.status.node = Some(me);
        let vms = vec![
            here.clone(),
            migrating,
            elsewhere.clone(),
            stopped,
            dedicated.clone(),
            huge.clone(),
        ];
        let shared = test_pool(
            "nfs",
            serde_json::json!({ "kind": "nfs", "server": "s", "export": "/e" }),
        );
        let local = test_pool(
            "local",
            serde_json::json!({ "kind": "dir", "path": "/srv" }),
        );
        let volumes = vec![
            test_volume("nfs", 10 * GIB, Some(other)),
            test_volume("nfs", 5 * GIB, None),
            test_volume("local", 3 * GIB, Some(me)),
            test_volume("local", 7 * GIB, Some(other)),
        ];
        let a = count_allocs(me, &vms, &volumes, &[shared.clone(), local.clone()]);
        assert_eq!(a.node, Some((3 + 2, 1536 + 256)));
        assert_eq!(a.vms[&dedicated.id], (4, 256));
        assert_eq!(a.vms[&huge.id], (2, 4096));
        assert_eq!(a.vms[&here.id], (2, 1024));
        assert_eq!(a.vms[&elsewhere.id], (4, 4096));
        assert_eq!(a.pools[&shared.id], 15 * GIB);
        assert_eq!(a.pools[&local.id], 3 * GIB);
        let empty = count_allocs(me, &[], &[], &[]);
        assert_eq!(empty.node, Some((0, 0)));
    }

    /// 계획 81: 기록이 분마다 할당 칸(노드·VM)과 프로비전 칸(풀)을 Raft에서 세어 쓴다. 주인을 모르는 기록(시험 `Fx`)은
    /// 그 칸이 NaN이다.
    #[tokio::test]
    async fn allocations_are_recorded_with_every_flush() {
        let f = Fx::new();
        let (cluster, NodeId(me)) = single_node(&f.dir.path().join("cluster")).await;
        let cluster = Arc::new(cluster);
        let vm = test_vm("web", 2, 2048);
        cluster.create(&vm).await.unwrap();
        let status = orbivisor_types::vm::VmStatus {
            phase: orbivisor_types::vm::VmPhase::Running,
            node: Some(me),
            ..Default::default()
        };
        cluster
            .update_status::<VmSpec>(vm.id, &status)
            .await
            .unwrap();
        let pool = test_pool(
            "nfs",
            serde_json::json!({ "kind": "nfs", "server": "s", "export": "/e" }),
        );
        cluster.create(&pool).await.unwrap();
        cluster
            .create(&test_volume("nfs", 3 * GIB, None))
            .await
            .unwrap();

        let dir = f.dir.path().join("owned");
        let history = History::open(Some(dir), f.store.clone(), f.clock.clone())
            .with_owner(me, cluster.clone());
        f.push(24, Some((vm.id, 50.0)));
        f.clock.set(T0 + 121_000);
        history.flush(&HashMap::from([(pool.id, (10 * GIB, 4 * GIB))]));

        let read = |scope| history.read(&query(scope, T0, T0 + 115_000, 300)).unwrap();
        let node = read(HistoryScope::Node);
        assert_eq!(node.columns["vcpus_alloc"].avg, vec![Some(2.0); 24]);
        assert_eq!(node.columns["mem_alloc"].avg, vec![Some(2048.0); 24]);
        assert_eq!(node.columns["cpu"].avg, counted(24));
        let v = read(HistoryScope::Vm { id: vm.id });
        assert_eq!(v.columns["vcpus_alloc"].avg, vec![Some(2.0); 24]);
        assert_eq!(v.columns["mem_alloc"].avg, vec![Some(2048.0); 24]);
        let p = history
            .read(&query(
                HistoryScope::Pool { id: pool.id },
                T0 + 120_000,
                T0 + 121_000,
                300,
            ))
            .unwrap();
        assert_eq!(p.columns["pool_prov"].avg[0], Some(3072.0));
        assert_eq!(p.columns["pool_used"].avg[0], Some(6144.0));
        // 닫힌 1분 칸에도 있다(예측이 읽는 거친 층의 재료).
        let day = history
            .read(&query(
                HistoryScope::Node,
                T0 - 7_200_000,
                T0 + 121_000,
                300,
            ))
            .unwrap();
        assert_eq!(day.tier, Tier::Min1);
        assert_eq!(day.columns["vcpus_alloc"].avg[120], Some(2.0));

        // 할당·프로비전은 `alloc/` 아래 따로 둔 파일이고(기존 파일의 칸 목록은 계획 80 그대로), 밀어 넘긴 할당 파일은
        // 받는 쪽의 할당 파일과 합쳐진다(계획 81 리뷰 1).
        let owned = f.dir.path().join("owned");
        assert!(owned.join("alloc").join("node.rrd").exists());
        assert!(rrd::vm_alloc_path(&owned, vm.id).exists());
        assert!(rrd::pool_prov_path(&owned, pool.id).exists());
        let node_file = Rrd::open(&rrd::node_path(&owned), SeriesKind::Node).unwrap();
        assert_eq!(node_file.1, Opened::Existing);
        assert_eq!(node_file.0.fields(), NODE_FIELDS);
        let (bytes, _) = history.file_bytes(Key::VmAlloc(vm.id)).unwrap().unwrap();
        let other_dir = f.dir.path().join("other");
        let other = History::open(Some(other_dir.clone()), f.store.clone(), f.clock.clone());
        other.receive(vm.id, &bytes).unwrap();
        assert!(rrd::vm_alloc_path(&other_dir, vm.id).exists());
        assert!(!rrd::vm_path(&other_dir, vm.id).exists());
        let v = other
            .read(&query(
                HistoryScope::Vm { id: vm.id },
                T0,
                T0 + 115_000,
                300,
            ))
            .unwrap();
        assert_eq!(v.columns["vcpus_alloc"].avg, vec![Some(2.0); 24]);

        // 주인을 모르는 기록은 할당 칸을 모른다.
        f.history.flush(&HashMap::new());
        let plain = f
            .history
            .read(&query(HistoryScope::Node, T0, T0 + 115_000, 300))
            .unwrap();
        assert!(plain.columns["vcpus_alloc"].avg.iter().all(Option::is_none));
        assert_eq!(plain.columns["cpu"].avg, counted(24));
    }

    /// 계획 81: `Demand`는 이 노드가 주인인 VM의 `Hour6` 칸을 더한다 — 옮겨 간 VM(주인이 다른 노드, 파일이 아직 남음)은
    /// 세지 않고, 할당 칸을 모르는 옛 칸의 바쁜 코어는 지금 vCPU로 셈하며, 노드 할당 칸이 없던 칸은 할당 합을 모른다.
    #[tokio::test]
    async fn demand_sums_the_owned_vms_once() {
        let f = Fx::new();
        let (cluster, NodeId(me)) = single_node(&f.dir.path().join("cluster")).await;
        let cluster = Arc::new(cluster);
        let other = add_node(&cluster, "other", &[METRICS_HISTORY]).await;
        let a = add_vm(&cluster, "a", Some(me)).await; // 1 vCPU(cores 1)
        let b = add_vm(&cluster, "b", Some(me)).await;
        let moved = add_vm(&cluster, "moved", Some(other)).await;
        let history = History::open(
            Some(f.dir.path().join("owned")),
            f.store.clone(),
            f.clock.clone(),
        )
        .with_owner(me, cluster.clone());
        const H6: i64 = 21_600_000;
        // 두 6시간 칸: 첫 칸은 업그레이드 전(할당 칸 NaN), 둘째 칸은 할당을 안다. 10초마다 한 점.
        let write = |key: Key, values: &dyn Fn(i64) -> Vec<Option<f32>>| {
            let h = history.handle(key, true).unwrap().unwrap();
            let mut rrd = h.lock().unwrap();
            let mut t = T0;
            while t < T0 + 2 * H6 {
                rrd.append(t, &values(t)).unwrap();
                t += 10_000;
            }
            rrd.close(T0 + 2 * H6).unwrap();
            rrd.flush().unwrap();
        };
        let upgraded = |t: i64| t >= T0 + H6;
        // 할당은 따로 둔 파일(계획 81 리뷰 1)
        let alloc = |vcpus: f32, mem: f32| {
            move |t: i64| {
                if upgraded(t) {
                    vec![Some(vcpus), Some(mem)]
                } else {
                    vec![None, None]
                }
            }
        };
        write(Key::Node, &|_| vec![Some(10.0); 9]);
        write(Key::NodeAlloc, &alloc(3.0, 3072.0));
        let vm = |cpu: f32, rss: f32| {
            move |_| vec![Some(cpu), Some(rss), None, None, None, None, None, None]
        };
        write(Key::Vm(a), &vm(50.0, 1000.0));
        write(Key::VmAlloc(a), &alloc(2.0, 2048.0));
        write(Key::Vm(b), &vm(100.0, 500.0));
        write(Key::VmAlloc(b), &alloc(1.0, 1024.0));
        write(Key::Vm(moved), &vm(100.0, 9999.0));
        write(Key::VmAlloc(moved), &alloc(8.0, 9999.0));
        // 전용 CPU·hugepages VM: RSS만 센다(바쁜 코어·할당 vCPU·할당 메모리는 기준과 같은 몫만 — 리뷰 1).
        let mut pinned = test_vm("pinned", 2, 512);
        pinned.spec.cpu.policy = CpuPolicy::Dedicated;
        pinned.spec.hugepages = Some(orbivisor_types::numa::PageSize::Size2M);
        cluster.create(&pinned).await.unwrap();
        // 노드에 전용 CPU가 없어 스펙으로는 놓을 수 없다 — 주인은 상태로 준다.
        let placed = orbivisor_types::vm::VmStatus {
            node: Some(me),
            ..Default::default()
        };
        cluster
            .update_status::<VmSpec>(pinned.id, &placed)
            .await
            .unwrap();
        write(Key::Vm(pinned.id), &vm(100.0, 300.0));
        write(Key::VmAlloc(pinned.id), &alloc(2.0, 512.0));
        // 읽을 수 없는 VM 파일(여기서는 파일 자리의 디렉터리)은 그 VM만 빼고 답한다(리뷰 1).
        let bad = add_vm(&cluster, "bad", Some(me)).await;
        std::fs::create_dir_all(rrd::vm_path(&f.dir.path().join("owned"), bad)).unwrap();
        // 호스트 몫: 지금 노드 사용 4000 − 주인인 VM의 RSS 256
        let now = T0 + 2 * H6 + 30_000;
        f.clock.set(now);
        f.store.push_node(NodeSample {
            mem_used_mib: Some(4000),
            ..node_at(now - 5_000, 1.0)
        });
        f.store.push_vm(a, vm_at(now - 5_000, 1.0));
        f.store.push_vm(moved, vm_at(now - 5_000, 1.0));

        let q = HistoryQuery {
            scope: HistoryScope::Demand,
            from: T0,
            until: T0 + 3 * H6 - 1,
            points: 1000,
        };
        let r = history.read(&q).unwrap();
        assert_eq!((r.tier, r.start, r.step_ms), (Tier::Hour6, T0, H6));
        // 첫 칸: a는 지금 vCPU(1)로 0.5코어, b는 1코어. 둘째 칸: a는 기록된 할당 2로 1코어.
        assert_eq!(
            r.columns["busy_cores"].avg,
            vec![Some(1.5), Some(2.0), None]
        );
        assert_eq!(
            r.columns["mem_rss"].avg,
            vec![Some(1800.0), Some(1800.0), None]
        );
        assert_eq!(
            r.columns["mem_rss"].max,
            vec![Some(1800.0), Some(1800.0), None]
        );
        assert_eq!(r.columns["vcpus_alloc"].avg, vec![None, Some(3.0), None]);
        assert_eq!(r.columns["mem_alloc"].avg, vec![None, Some(3072.0), None]);
        assert_eq!(r.columns["covered"].avg, vec![Some(1.0), Some(1.0), None]);
        assert_eq!(r.columns["alloc_covered"].avg, vec![None, Some(1.0), None]);
        assert_eq!(r.host_mem_mib, Some(3744.0));
        // 기록을 끈 노드는 수요를 모른다(예측의 `partial`).
        let off = History::open(None, f.store.clone(), f.clock.clone());
        assert_eq!(off.read(&q), Err(HistoryError::Disabled));
    }

    /// 주인이 다른 노드인 VM 기록은 그 노드가 기록을 알 때 밀어 넘기고 지운다. Raft에 없는 VM·풀의 파일은 두 차례
    /// 연속 후보일 때 지우고, 끝나지 않은 Task의 대상이거나 아직 이 노드에서 재는 VM은 두다.
    #[tokio::test]
    async fn scans_push_moved_vms_and_remove_deleted_ones() {
        let f = Fx::new();
        let (cluster, NodeId(me)) = single_node(&f.dir.path().join("cluster")).await;
        let cluster = Arc::new(cluster);
        let new = add_node(&cluster, "new", &[METRICS_HISTORY]).await;
        let old = add_node(&cluster, "old", &[]).await;
        let refusing = add_node(&cluster, "refusing", &[METRICS_HISTORY]).await;
        let here = add_vm(&cluster, "here", Some(me)).await;
        let moved = add_vm(&cluster, "moved", Some(new)).await;
        let on_old = add_vm(&cluster, "on-old", Some(old)).await;
        let on_refusing = add_vm(&cluster, "on-refusing", Some(refusing)).await;
        let (gone, gone_task, gone_busy) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let task = Resource::new(
            "t",
            TaskSpec {
                op: TaskOp::VmStart,
                target: gone_task,
                node: me,
            },
        );
        cluster.create(&task).await.unwrap();
        let pool = Resource::new(
            "local",
            StoragePoolSpec {
                backend: PoolBackend::Dir {
                    path: "/var/lib/orbivisor/images".into(),
                },
                nodes: vec![],
                shared: false,
                backups: false,
                folder: None,
                backup_lock_days: None,
                wipe_on_delete: Default::default(),
            },
        );
        cluster.create(&pool).await.unwrap();
        let gone_pool = Uuid::now_v7();
        for key in [here, moved, on_old, on_refusing, gone, gone_task, gone_busy]
            .map(Key::Vm)
            .into_iter()
            .chain([Key::Pool(pool.id), Key::Pool(gone_pool)])
        {
            f.history.handle(key, true).unwrap().unwrap();
        }
        f.clock.set(T0 + 600_000);
        f.store.push_vm(gone_busy, vm_at(T0 + 590_000, 1.0));
        let pusher = Arc::new(FakePusher {
            old: Some(refusing),
            ..Default::default()
        });
        let history = Arc::new(f.history);
        let mut scanner = Scanner::new(history.clone(), cluster.clone(), pusher.clone());
        let vms = |h: &History| h.files(SeriesKind::Vm).into_iter().collect::<HashSet<_>>();

        scanner.scan().await;
        assert_eq!(*pusher.pushed.lock().unwrap(), [(new, moved)]);
        assert_eq!(
            vms(&history),
            HashSet::from([here, on_old, on_refusing, gone, gone_task, gone_busy])
        );
        assert_eq!(history.files(SeriesKind::Pool).len(), 2);

        scanner.scan().await;
        assert_eq!(pusher.pushed.lock().unwrap().len(), 1);
        assert_eq!(
            vms(&history),
            HashSet::from([here, on_old, on_refusing, gone_task, gone_busy])
        );
        assert_eq!(history.files(SeriesKind::Pool), [pool.id]);

        // 옛 노드가 기록을 알리면 다음 차례에 밀어 넘긴다.
        let status = NodeStatus {
            online: true,
            features: vec![METRICS_HISTORY.into()],
            ..Default::default()
        };
        cluster
            .update_status::<NodeSpec>(old, &status)
            .await
            .unwrap();
        scanner.scan().await;
        assert_eq!(pusher.pushed.lock().unwrap().last(), Some(&(old, on_old)));
        assert!(!vms(&history).contains(&on_old));
        cluster.shutdown().await.unwrap();
    }

    /// 계획 81 리뷰 1: 할당 기록(`alloc/vm`)은 용량 예측을 아는 주인에게만 밀어 넘기고(앞 판은 그 파일을 받을 수 없다),
    /// 지운 VM·풀의 할당·프로비전 기록은 기록 파일처럼 두 차례 연속 후보일 때 지운다.
    #[tokio::test]
    async fn allocation_files_follow_the_vm_only_to_forecast_nodes() {
        let f = Fx::new();
        let (cluster, NodeId(_)) = single_node(&f.dir.path().join("cluster")).await;
        let cluster = Arc::new(cluster);
        let new = add_node(&cluster, "new", &[METRICS_HISTORY, CAPACITY_FORECAST]).await;
        let older = add_node(&cluster, "older", &[METRICS_HISTORY]).await;
        let to_new = add_vm(&cluster, "to-new", Some(new)).await;
        let to_older = add_vm(&cluster, "to-older", Some(older)).await;
        let (gone, gone_pool) = (Uuid::now_v7(), Uuid::now_v7());
        for id in [to_new, to_older, gone] {
            f.history.handle(Key::Vm(id), true).unwrap().unwrap();
            f.history.handle(Key::VmAlloc(id), true).unwrap().unwrap();
        }
        f.history
            .handle(Key::PoolProv(gone_pool), true)
            .unwrap()
            .unwrap();
        f.clock.set(T0 + 600_000);
        let pusher = Arc::new(FakePusher::default());
        let history = Arc::new(f.history);
        let mut scanner = Scanner::new(history.clone(), cluster.clone(), pusher.clone());
        let files = |kind| history.files(kind).into_iter().collect::<HashSet<_>>();

        scanner.scan().await;
        let mut pushed = pusher.pushed.lock().unwrap().clone();
        pushed.sort();
        let mut want = vec![(new, to_new), (new, to_new), (older, to_older)];
        want.sort();
        assert_eq!(pushed, want);
        assert_eq!(files(SeriesKind::Vm), HashSet::from([gone]));
        assert_eq!(files(SeriesKind::VmAlloc), HashSet::from([to_older, gone]));
        assert_eq!(history.files(SeriesKind::PoolProv), [gone_pool]);
        scanner.scan().await;
        assert_eq!(files(SeriesKind::VmAlloc), HashSet::from([to_older]));
        assert!(history.files(SeriesKind::Vm).is_empty());
        assert!(history.files(SeriesKind::PoolProv).is_empty());
        cluster.shutdown().await.unwrap();
    }

    async fn wait_until(what: &str, cond: impl Fn() -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !cond() {
            assert!(tokio::time::Instant::now() < deadline, "{what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// 쓰는 작업은 벽시계 주기 경계(+1초)에 기록하고, 멈출 때 한 번 더 기록한다. 이 노드에 기록이 있는 VM이 바뀌면
    /// 정리를 앞당겨 새 주인에게 밀어 넘긴다.
    #[tokio::test]
    async fn the_writer_flushes_on_the_period_and_pushes_after_a_vm_moves() {
        let Fx {
            dir,
            store,
            clock,
            history,
        } = Fx::new();
        let (cluster, _) = single_node(&dir.path().join("cluster")).await;
        let cluster = Arc::new(cluster);
        let new = add_node(&cluster, "new", &[METRICS_HISTORY]).await;
        let vm = add_vm(&cluster, "web", None).await;
        let history = Arc::new(history);
        history.handle(Key::Vm(vm), true).unwrap().unwrap();
        // 다음 경계(+1초)까지 1.5초
        clock.set(T0 + 59_500);
        store.push_node(node_at(T0, 1.0));
        let pusher = Arc::new(FakePusher::default());
        let hour = Duration::from_secs(3600);
        let writer = HistoryWriter::spawn(
            history.clone(),
            cluster.clone(),
            Arc::new(PoolLevels::default()),
            pusher.clone(),
            WriterConfig {
                flush: Duration::from_secs(60),
                scan: hour,
                first_scan: hour,
                after_change: Duration::from_millis(100),
            },
        );
        let node_file = rrd::node_path(&dir.path().join(DIR));
        wait_until("no flush on the period", || node_file.exists()).await;

        // VM이 다른 노드로 옮겨 갔다.
        let mut moved = cluster.get::<VmSpec>(vm).unwrap().unwrap();
        moved.spec.node = Some(new);
        cluster
            .update_spec(vm, None, Default::default(), &moved.spec)
            .await
            .unwrap();
        wait_until("the VM history was not pushed", || {
            pusher.pushed.lock().unwrap().as_slice() == [(new, vm)]
        })
        .await;
        wait_until("the pushed file was not removed", || {
            !rrd::vm_path(&dir.path().join(DIR), vm).exists()
        })
        .await;

        store.push_node(node_at(T0 + 5_000, 2.0));
        writer.shutdown().await;
        assert_eq!(
            raw(&history, Key::Node, T0, T0 + 5_000),
            [Some(1.0), Some(2.0)]
        );
        cluster.shutdown().await.unwrap();
    }

    /// 답하지 않는 노드로 밀어 넘기는 동안에도 기록 주기는 돌고, 멈출 때는 정리를 끊고 마지막으로 기록한다
    /// (리뷰 1 #3).
    #[tokio::test]
    async fn flushes_continue_while_a_scan_is_stuck() {
        let Fx {
            dir,
            store,
            clock,
            history,
        } = Fx::new();
        let (cluster, _) = single_node(&dir.path().join("cluster")).await;
        let cluster = Arc::new(cluster);
        let hung = add_node(&cluster, "hung", &[METRICS_HISTORY]).await;
        let vm = add_vm(&cluster, "web", Some(hung)).await;
        let history = Arc::new(history);
        history.handle(Key::Vm(vm), true).unwrap().unwrap();
        clock.set(T0 + 59_500);
        store.push_node(node_at(T0, 1.0));
        let pusher = Arc::new(FakePusher {
            hung: Some(hung),
            ..Default::default()
        });
        let hour = Duration::from_secs(3600);
        let writer = HistoryWriter::spawn(
            history.clone(),
            cluster.clone(),
            Arc::new(PoolLevels::default()),
            pusher.clone(),
            WriterConfig {
                flush: Duration::from_secs(60),
                scan: hour,
                first_scan: Duration::from_millis(10),
                after_change: hour,
            },
        );
        wait_until("the scan never pushed", || {
            !pusher.tried.lock().unwrap().is_empty()
        })
        .await;
        let node_file = rrd::node_path(&dir.path().join(DIR));
        wait_until("no flush while the scan was stuck", || node_file.exists()).await;
        store.push_node(node_at(T0 + 5_000, 2.0));
        tokio::time::timeout(Duration::from_secs(5), writer.shutdown())
            .await
            .expect("shutting down waited for the stuck scan");
        assert_eq!(
            raw(&history, Key::Node, T0, T0 + 5_000),
            [Some(1.0), Some(2.0)]
        );
        assert!(rrd::vm_path(&dir.path().join(DIR), vm).exists());
        cluster.shutdown().await.unwrap();
    }

    /// 밀어 넘기기는 동시에 하고 한 차례 기한이 있어 답하지 않는 노드가 다른 VM의 밀어 넘기기를 막지 않는다. `Invalid`로
    /// 거절된 VM은 바로 다시 보내지 않는다(리뷰 1 #3·#11).
    #[tokio::test]
    async fn pushes_run_together_under_a_deadline_and_refusals_back_off() {
        let f = Fx::new();
        let (cluster, _) = single_node(&f.dir.path().join("cluster")).await;
        let cluster = Arc::new(cluster);
        let hung = add_node(&cluster, "hung", &[METRICS_HISTORY]).await;
        let new = add_node(&cluster, "new", &[METRICS_HISTORY]).await;
        let picky = add_node(&cluster, "picky", &[METRICS_HISTORY]).await;
        let stuck = add_vm(&cluster, "stuck", Some(hung)).await;
        let moved = add_vm(&cluster, "moved", Some(new)).await;
        let refused = add_vm(&cluster, "refused", Some(picky)).await;
        for vm in [stuck, moved, refused] {
            f.history.handle(Key::Vm(vm), true).unwrap().unwrap();
        }
        let pusher = Arc::new(FakePusher {
            hung: Some(hung),
            invalid: Some(picky),
            ..Default::default()
        });
        let history = Arc::new(f.history);
        let mut scanner = Scanner::new(history.clone(), cluster.clone(), pusher.clone());
        scanner.push_deadline = Duration::from_millis(500);
        let vms = |h: &History| h.files(SeriesKind::Vm).into_iter().collect::<HashSet<_>>();
        tokio::time::timeout(Duration::from_secs(5), scanner.scan())
            .await
            .expect("the scan did not stop at its deadline");
        assert_eq!(*pusher.pushed.lock().unwrap(), [(new, moved)]);
        assert_eq!(vms(&history), HashSet::from([stuck, refused]));
        let tried = |vm| {
            (pusher.tried.lock().unwrap().iter())
                .filter(|(_, v)| *v == vm)
                .count()
        };
        assert_eq!(tried(refused), 1);
        scanner.scan().await;
        assert_eq!(tried(refused), 1, "a refused push was retried at once");
        assert_eq!(tried(stuck), 2);
        cluster.shutdown().await.unwrap();
    }

    /// 밀어 넘긴 뒤 그사이 합쳐 넣거나 새로 쓴 파일은 지우지 않는다(리뷰 1 #5).
    #[test]
    fn a_pushed_file_that_changed_meanwhile_is_kept() {
        let f = Fx::new();
        let vm = Uuid::now_v7();
        f.push(12, Some((vm, 5.0)));
        f.history.flush(&HashMap::new());
        let (bytes, seq) = f.history.file_bytes(Key::Vm(vm)).unwrap().unwrap();
        // 그사이 다른 노드가 같은 VM 기록을 합쳐 넣었다.
        f.history.receive(vm, &bytes).unwrap();
        assert!(!f.history.remove_pushed(Key::Vm(vm), seq).unwrap());
        assert!(rrd::vm_path(&f.metrics_dir(), vm).exists());
        let (_, seq) = f.history.file_bytes(Key::Vm(vm)).unwrap().unwrap();
        assert!(f.history.remove_pushed(Key::Vm(vm), seq).unwrap());
        assert!(!rrd::vm_path(&f.metrics_dir(), vm).exists());
        // 지운 뒤 받은 것은 새 파일에 합친다.
        f.history.receive(vm, &bytes).unwrap();
        assert!(rrd::vm_path(&f.metrics_dir(), vm).exists());
    }

    /// 30일 넘은, 이 형식 파일 옆의 `.corrupt*`·`.v*`·`.tmp`만 지운다(리뷰 1 #11).
    #[test]
    fn old_set_aside_files_are_removed() {
        let f = Fx::new();
        let dir = f.metrics_dir();
        let id = Uuid::now_v7();
        std::fs::create_dir_all(dir.join("vm")).unwrap();
        std::fs::create_dir_all(dir.join("pool")).unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(31 * 86_400);
        let make = |path: PathBuf, modified: std::time::SystemTime| {
            let file = std::fs::File::create(&path).unwrap();
            file.set_modified(modified).unwrap();
            path
        };
        let gone = [
            make(dir.join("node.rrd.corrupt"), old),
            make(dir.join("vm").join(format!("{id}.rrd.v2")), old),
            make(dir.join("pool").join(format!("{id}.rrd.tmp")), old),
            make(dir.join("vm").join(format!("{id}.rrd.corrupt.1")), old),
        ];
        let kept = [
            make(dir.join("vm").join(format!("{id}.rrd")), old),
            make(
                dir.join("vm").join(format!("{id}.rrd.corrupt.2")),
                std::time::SystemTime::now(),
            ),
            make(dir.join("vm").join("notes.rrd.corrupt"), old),
            make(dir.join("vm").join(format!("{id}.rrd.bak")), old),
        ];
        assert_eq!(f.history.sweep_aside(ASIDE_KEEP), gone.len());
        assert!(gone.iter().all(|p| !p.exists()));
        assert!(kept.iter().all(|p| p.exists()));
    }

    /// 기록을 끈 노드로 옮긴 VM은 거절(`Disabled`)될 때마다 늦춰 다시 보내고 파일은 둔다(리뷰 2 #1).
    #[tokio::test]
    async fn a_node_with_history_off_backs_off_and_keeps_the_file() {
        let f = Fx::new();
        let (cluster, _) = single_node(&f.dir.path().join("cluster")).await;
        let cluster = Arc::new(cluster);
        let sd = add_node(&cluster, "sd", &[METRICS_HISTORY]).await;
        let vm = add_vm(&cluster, "web", Some(sd)).await;
        f.history.handle(Key::Vm(vm), true).unwrap().unwrap();
        let pusher = Arc::new(FakePusher {
            disabled: Some(sd),
            ..Default::default()
        });
        let history = Arc::new(f.history);
        let mut scanner = Scanner::new(history.clone(), cluster.clone(), pusher.clone());
        scanner.scan().await;
        scanner.scan().await;
        assert_eq!(
            pusher.tried.lock().unwrap().len(),
            1,
            "pushed again at once"
        );
        assert!(rrd::vm_path(&history.dir.clone().unwrap(), vm).exists());
        let (n, at) = scanner.refused.lock().unwrap()[&Key::Vm(vm)];
        assert_eq!(n, 1);
        assert!(at > tokio::time::Instant::now() + REFUSED_BACKOFF - Duration::from_secs(5));
        cluster.shutdown().await.unwrap();
    }

    /// 기록하지 않은 점이 남은 VM은 밀어 넘기지 않고, 기록한 뒤에 밀어 넘긴다(리뷰 2 #3).
    #[tokio::test]
    async fn vms_with_unflushed_points_are_pushed_after_the_flush() {
        let f = Fx::new();
        let (cluster, _) = single_node(&f.dir.path().join("cluster")).await;
        let cluster = Arc::new(cluster);
        let new = add_node(&cluster, "new", &[METRICS_HISTORY]).await;
        let vm = add_vm(&cluster, "web", Some(new)).await;
        f.store.push_vm(vm, vm_at(T0, 1.0));
        f.history.flush(&HashMap::new());
        // 떠나기 바로 전의 점(BUSY_MS보다 오래됐지만 아직 파일에 쓰지 않음)
        f.store.push_vm(vm, vm_at(T0 + 5_000, 2.0));
        f.clock.set(T0 + 5_000 + BUSY_MS + 1);
        let pusher = Arc::new(FakePusher::default());
        let history = Arc::new(f.history);
        let mut scanner = Scanner::new(history.clone(), cluster.clone(), pusher.clone());
        scanner.scan().await;
        assert!(pusher.tried.lock().unwrap().is_empty());
        history.flush(&HashMap::new());
        scanner.scan().await;
        assert_eq!(*pusher.pushed.lock().unwrap(), [(new, vm)]);
        assert!(!rrd::vm_path(&history.dir.clone().unwrap(), vm).exists());
        // 그 뒤의 기록은 파일을 다시 만들지 않는다.
        history.flush(&HashMap::new());
        assert!(!rrd::vm_path(&history.dir.clone().unwrap(), vm).exists());
        cluster.shutdown().await.unwrap();
    }

    /// 파일을 여는(만드는) 동안에도 열린 파일은 바로 준다(리뷰 2 #6).
    #[test]
    fn open_files_are_served_while_another_file_is_being_created() {
        let f = Fx::new();
        f.push(1, None);
        f.history.flush(&HashMap::new());
        let history = Arc::new(f.history);
        let creating = history.opening.lock().unwrap();
        let h = history.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(h.handle(Key::Node, false).unwrap().is_some()));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(true));
        drop(creating);
    }

    /// 파일 오류는 종류마다 모아 10분에 한 번까지만 경고한다(리뷰 2 #7).
    #[test]
    fn file_failures_are_summarized_and_rate_limited() {
        let f = Fx::new();
        // `vm`이 파일이라 VM 파일을 만들 수 없다(디스크가 찬 것처럼 모든 VM 파일이 실패).
        std::fs::write(f.metrics_dir().join("vm"), b"").unwrap();
        let vms: Vec<Uuid> = (0..3).map(|_| Uuid::now_v7()).collect();
        for vm in &vms {
            f.store.push_vm(*vm, vm_at(T0, 1.0));
        }
        assert_eq!(f.history.flush(&HashMap::new()), 3);
        assert!(f.history.warned.lock().unwrap().contains_key("open"));
        let mut failures = Failures::default();
        failures.note("open", Key::Vm(vms[0]), &"no space left on device");
        failures.note("sync", Key::Node, &"no space left on device");
        // "open"은 방금 경고했으므로 "sync"만
        assert_eq!(f.history.report(&failures, T0 + 60_000), 1);
        assert_eq!(f.history.report(&failures, T0 + 120_000), 0);
        assert_eq!(
            f.history
                .report(&failures, T0 + 60_000 + FAILURE_WARN_EVERY_MS),
            2
        );
    }

    /// 밀어 넘기기는 주인 노드마다 돌아가며 한다(리뷰 2 #8).
    #[test]
    fn pushes_are_interleaved_by_owner() {
        let (a, b, c) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
        let vm = Uuid::from_u128;
        let pushes = vec![
            (a, vm(10)),
            (a, vm(11)),
            (a, vm(12)),
            (b, vm(20)),
            (c, vm(30)),
            (b, vm(21)),
        ];
        assert_eq!(
            by_owner(pushes),
            [
                (a, vm(10)),
                (b, vm(20)),
                (c, vm(30)),
                (a, vm(11)),
                (b, vm(21)),
                (a, vm(12)),
            ]
        );
    }

    mod gpu_tests {
        //! 계획 94-6: GPU 기록 파일(`gpu/<주소>.rrd`, `vm-gpu/<id>.rrd`)
        use orbivisor_types::gpu::{GpuDevice, NodeGpus};
        use orbivisor_types::metrics::{GpuSample, VmGpuSample};

        use super::*;

        const A: &str = "0000:41:00.0";

        fn gpu(util: f64) -> GpuSample {
            GpuSample {
                address: A.into(),
                util: Some(util),
                fb_used_mib: Some(1024),
                temp_c: Some(60.0),
                ..Default::default()
            }
        }

        #[test]
        fn gpu_addresses_round_trip() {
            let a = GpuAddr::parse(A).unwrap();
            assert_eq!(a.to_string(), A);
            assert_eq!(
                GpuAddr::parse("ffff:ff:1f.7").unwrap().to_string(),
                "ffff:ff:1f.7"
            );
            for bad in [
                "0000:41:00",
                "0000:41:20.0",
                "0000:41:00.8",
                "0000:4G:00.0",
                "00000:41:00.0",
                "0000:41:00.0 ",
            ] {
                assert_eq!(GpuAddr::parse(bad), None, "{bad}");
            }
            assert_eq!(GpuAddr::parse("0000:3B:00.0"), None);
        }

        /// GPU가 있는 점만 GPU·VM GPU 파일에 쓰고 읽는다(아직 쓰지 않은 점은 저장소에서). GPU가 없으면 파일을 만들지 않는다.
        #[test]
        fn gpu_points_are_written_apart_and_read() {
            let f = Fx::new();
            let vm = Uuid::from_u128(7);
            for k in 0..24 {
                let t = T0 + k * 5_000;
                f.store.push_node(NodeSample {
                    gpus: vec![gpu(k as f64)],
                    ..node_at(t, 1.0)
                });
                f.store.push_vm(
                    vm,
                    VmSample {
                        gpus: vec![VmGpuSample {
                            address: A.into(),
                            util: Some(30.0),
                            fb_used_mib: Some(512),
                            ..Default::default()
                        }],
                        ..vm_at(t, 1.0)
                    },
                );
            }
            f.clock.set(T0 + 121_000);
            assert_eq!(f.history.flush(&HashMap::new()), 0);
            let dir = f.metrics_dir();
            assert!(rrd::gpu_path(&dir, A).exists());
            assert!(rrd::vm_gpu_path(&dir, vm).exists());
            let q = HistoryQuery {
                scope: HistoryScope::Gpu { address: A.into() },
                from: T0,
                until: T0 + 115_000,
                points: 300,
            };
            let r = f.history.read(&q).unwrap();
            assert_eq!(r.columns["util"].avg[3], Some(3.0));
            assert_eq!(r.columns["temp_c"].avg[0], Some(60.0));
            let q = HistoryQuery {
                scope: HistoryScope::VmGpu { id: vm },
                ..q
            };
            assert_eq!(
                f.history.read(&q).unwrap().columns["util"].avg,
                vec![Some(30.0); 24]
            );
            let bad = HistoryQuery {
                scope: HistoryScope::Gpu {
                    address: "41:00.0".into(),
                },
                ..q
            };
            assert!(matches!(
                f.history.read(&bad),
                Err(HistoryError::Invalid(_))
            ));
            // 저장소의 아직 쓰지 않은 점도 보인다.
            f.store.push_node(NodeSample {
                gpus: vec![gpu(99.0)],
                ..node_at(T0 + 120_000, 1.0)
            });
            let q = HistoryQuery {
                scope: HistoryScope::Gpu { address: A.into() },
                from: T0 + 120_000,
                until: T0 + 125_000,
                points: 10,
            };
            assert_eq!(
                f.history.read(&q).unwrap().columns["util"].avg[0],
                Some(99.0)
            );
            // 밀어 넘긴 VM GPU 파일을 받는다.
            let (bytes, _) = f.history.file_bytes(Key::VmGpu(vm)).unwrap().unwrap();
            let g = Fx::new();
            g.history.receive(vm, &bytes).unwrap();
            assert!(rrd::vm_gpu_path(&g.metrics_dir(), vm).exists());
            assert!(!rrd::vm_path(&g.metrics_dir(), vm).exists());
        }

        /// 완료 기준: GPU가 없는 노드는 GPU 전과 같은 파일만 만든다(같은 바이트).
        #[test]
        fn a_node_without_gpus_writes_the_same_files() {
            let f = Fx::new();
            let vm = Uuid::from_u128(7);
            f.push(24, Some((vm, 10.0)));
            f.clock.set(T0 + 121_000);
            f.history.flush(&HashMap::new());
            let dir = f.metrics_dir();
            assert!(!dir.join(rrd::GPU_DIR).exists());
            assert!(!dir.join(rrd::VM_GPU_DIR).exists());
            // 같은 점을 계획 94-6 전 모양(새 칸 없음)으로 쓴 파일과 바이트가 같다: 표본 JSON에 새 칸이 없고 파일 칸 목록도 그대로다.
            let json = serde_json::to_value(node_at(T0, 1.0)).unwrap();
            assert!(json.get("gpus").is_none() && json.get("power_gpu_w").is_none());
            assert!(
                serde_json::to_value(vm_at(T0, 1.0))
                    .unwrap()
                    .get("gpus")
                    .is_none()
            );
            let node = std::fs::read(rrd::node_path(&dir)).unwrap();
            let g = Fx::new();
            g.push(24, Some((vm, 10.0)));
            g.clock.set(T0 + 121_000);
            g.history.flush(&HashMap::new());
            assert_eq!(
                std::fs::read(rrd::node_path(&g.metrics_dir())).unwrap(),
                node
            );
        }

        /// GPU 파일은 이 노드가 알린 GPU 목록에서 빠진 장치의 것을 두 차례 연속 후보일 때 지운다(목록을 알리지 않았으면 둔다).
        /// VM GPU 파일은 VM 기록처럼 지운 VM의 것을 지우고, 기능 `gpu`를 아는 주인 노드에만 밀어 넘긴다.
        #[tokio::test]
        async fn gpu_files_follow_the_node_list_and_the_vm() {
            let f = Fx::new();
            let (cluster, NodeId(me)) = single_node(&f.dir.path().join("cluster")).await;
            let cluster = Arc::new(cluster);
            let plain = add_node(&cluster, "plain", &[METRICS_HISTORY]).await;
            let gpu_node = add_node(&cluster, "gpu", &[METRICS_HISTORY, GPU]).await;
            let to_plain = add_vm(&cluster, "to-plain", Some(plain)).await;
            let to_gpu = add_vm(&cluster, "to-gpu", Some(gpu_node)).await;
            let gone = Uuid::now_v7();
            let (kept, lost) = (
                GpuAddr::parse(A).unwrap(),
                GpuAddr::parse("0000:42:00.0").unwrap(),
            );
            for key in [
                Key::Gpu(kept),
                Key::Gpu(lost),
                Key::VmGpu(to_plain),
                Key::VmGpu(to_gpu),
                Key::VmGpu(gone),
            ] {
                f.history.handle(key, true).unwrap().unwrap();
            }
            f.clock.set(T0 + 600_000);
            let pusher = Arc::new(FakePusher::default());
            let history = Arc::new(f.history);
            let mut scanner = Scanner::new(history.clone(), cluster.clone(), pusher.clone());
            let dir = f.dir.path().join(DIR);
            // 목록을 알리지 않은 노드: GPU 파일을 둔다.
            scanner.scan().await;
            scanner.scan().await;
            assert_eq!(history.gpu_files(), [kept, lost]);
            assert_eq!(*pusher.pushed.lock().unwrap(), [(gpu_node, to_gpu)]);
            assert!(!rrd::vm_gpu_path(&dir, gone).exists());
            assert!(rrd::vm_gpu_path(&dir, to_plain).exists());
            // 목록에서 빠진 장치의 파일은 두 차례 뒤에 지운다.
            let mut me_node: orbivisor_types::node::Node = Resource::new(
                "self",
                NodeSpec {
                    folder: None,
                    sdn: None,
                    host_resources: None,
                    address: "self:8006".into(),
                    maintenance: false,
                    witness: false,
                    roles: None,
                    gpu: None,
                },
            );
            me_node.id = me;
            me_node.status.gpus = Some(NodeGpus {
                devices: vec![GpuDevice {
                    address: A.into(),
                    ..Default::default()
                }],
                ..Default::default()
            });
            cluster.create(&me_node).await.unwrap();
            scanner.scan().await;
            assert_eq!(history.gpu_files(), [kept, lost]);
            scanner.scan().await;
            assert_eq!(history.gpu_files(), [kept]);
            cluster.shutdown().await.unwrap();
        }
    }
}
