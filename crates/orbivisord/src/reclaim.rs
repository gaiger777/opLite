//! 메모리 회수기(계획 188, 기능 `memory-reclaim`): 노드가 스스로 2초마다 쓸 수 있는 메모리를 보고, 모자라기 전에 VM의 오래 안 쓴
//! 메모리를 cgroup `memory.reclaim`으로 되찾는다(zswap이 켜져 있으면 압축해 메모리에 둔다). VM마다 보장 메모리는 뺏지 않고,
//! 압축으로 모자라면 게스트가 남는다고 알린 만큼 벌룬으로 가져온다(에이전트가 답하지 않는 VM은 짐작하지 않는다). 보장은
//! 커널도 지키게 scope와 그 부모 slice의 `memory.min`에 적는다. 리더에 기대지 않는다: 클러스터가 끊겨도 노드는 자신을 지킨다.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use orbivisor_cluster::Cluster;
use orbivisor_driver::Hypervisor;
use orbivisor_driver::qemu::{NO_SWAP, set_unit_property};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::overcommit;
use orbivisor_types::reclaim::{guarantee_mib, no_reclaim, on_hugepages};
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use orbivisor_types::storage::VolumeSpec;
use orbivisor_types::task::{TaskOp, TaskSpec};
use orbivisor_types::vm::{RunningHardware, VmSpec};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::guest::GuestInfoStore;

const EVERY: Duration = Duration::from_secs(2);
/// 넉넉할 때 보장 메모리를 다시 맞추는 간격(회차)
const PROTECT_ROUNDS: u32 = 15;
const MIB: u64 = 1 << 20;
/// 보장 메모리에 더해 뺏지 않는 QEMU 자신의 몫
const QEMU_BYTES: u64 = 256 * MIB;
/// 벌룬이 켤 때의 메모리에서 남겨 두는 것(MiB)
const BALLOON_FLOOR_MIB: u32 = 256;
/// 벌룬을 바꾼 뒤 게스트가 따라오기를 기다리는 시간(초): 이 안에 모은 게스트 정보는 보지 않는다.
const BALLOON_SETTLE: u64 = 5;
/// 데몬의 `MemoryMin`(유닛 파일). 부모 slice의 `memory.min`이 이것까지 덮어야 효력이 있다.
const DAEMON_BYTES: u64 = 256 * MIB;
/// VM 하나에서 한 회차에 되찾는 양: 처음, 가장 적게, 가장 많이
const FIRST_STEP: u64 = 64 * MIB;
const MIN_STEP: u64 = 4 * MIB;
const MAX_STEP: u64 = 1024 * MIB;
/// `memory.reclaim`에 한 번에 쓰는 양: 회차의 시간 한도([`EVERY`])를 이 사이마다 본다.
const CHUNK: u64 = 64 * MIB;
/// 한 회차에 이만큼 넘게 되읽으면 그 VM에는 아픈 것이다.
const NOISY: u64 = 8 * MIB;

/// 노드 메모리의 상태(설계 §3의 문턱: 쓸 수 있는 메모리 ÷ 전체)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Level {
    #[default]
    Normal,
    Reclaim,
    Short,
}

/// 회수를 그치는 여유(%)
const ENOUGH_PCT: u64 = 20;

fn level(now: Level, available: u64, total: u64) -> Level {
    let below = |pct| available * 100 < total * pct;
    match now {
        _ if below(7) => Level::Short,
        Level::Short if below(10) => Level::Short,
        Level::Normal if !below(15) => Level::Normal,
        _ if below(ENOUGH_PCT) => Level::Reclaim,
        _ => Level::Normal,
    }
}

/// 회수할 수 있는 VM 하나의 지금(바이트)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Held {
    vm: Uuid,
    /// 보장을 넘어 쓰는 메모리
    excess: u64,
    /// 한 회차에 되찾을 수 있는 양
    step: u64,
}

/// 모자란 `need`를 보장을 넘어 쓰는 만큼에 비례해 나눈다. VM마다 한 회차의 양을 넘지 않고, 그래서 남은 몫은 나머지 VM이 나눈다.
fn share(need: u64, vms: &[Held]) -> Vec<(Uuid, u64)> {
    let (mut need, mut open) = (need, vms.to_vec());
    let mut capped = BTreeMap::new();
    loop {
        let total: u64 = open.iter().map(|v| v.excess).sum();
        let part = |v: &Held| {
            let all = u128::from(need.min(total)) * u128::from(v.excess);
            (all / u128::from(total.max(1))) as u64
        };
        let (over, rest): (Vec<Held>, Vec<Held>) =
            open.iter().copied().partition(|v| part(v) > v.step);
        if over.is_empty() {
            let parts: BTreeMap<_, _> = open.iter().map(|v| (v.vm, part(v))).collect();
            return vms
                .iter()
                .map(|v| (v.vm, *capped.get(&v.vm).unwrap_or_else(|| &parts[&v.vm])))
                .filter(|(_, bytes)| *bytes >= MIB)
                .collect();
        }
        for v in over {
            need = need.saturating_sub(v.step);
            capped.insert(v.vm, v.step);
        }
        open = rest;
    }
}

/// VM 하나에서 되찾는 속도: 되읽기가 많거나 되찾을 것이 없으면 반으로, 조용하면 1/4씩 늘린다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pace {
    step: u64,
    /// 앞 회차에 읽은 `workingset_refault_anon`의 바이트
    refaults: Option<u64>,
    noisy: bool,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            step: FIRST_STEP,
            refaults: None,
            noisy: false,
        }
    }
}

impl Pace {
    fn seen(&mut self, refaults: u64) {
        let new = refaults.saturating_sub(self.refaults.unwrap_or(refaults));
        self.refaults = Some(refaults);
        self.noisy = new > NOISY;
        self.step = if self.noisy {
            (self.step / 2).max(MIN_STEP)
        } else {
            (self.step + self.step / 4).min(MAX_STEP)
        };
    }

    /// 이번 회차에 되찾을 수 있는 양: 메모리가 부족하면 조용한 VM은 한 번에 많이
    fn step(&self, level: Level) -> u64 {
        if level == Level::Short && !self.noisy {
            MAX_STEP
        } else {
            self.step
        }
    }
}

/// 이 노드에서 도는 VM 하나(무중단 이중화의 보조도)
#[derive(Debug, Clone, PartialEq, Eq)]
struct Running {
    vm: Uuid,
    /// 보장 메모리 + QEMU 몫(바이트)
    floor: u64,
    /// 지금 되찾아도 된다(회수하지 않는 종류나 비밀을 든 VM이 아니고 옮기는 중이 아님).
    reclaim: bool,
    /// 메모리가 노드 스왑에 닿으면 안 된다([`keeps_secrets`]).
    secret: bool,
    /// 벌룬으로 가져와도 되는 가장 많은 양(바이트). 벌룬을 달지 않았거나 지금 바꾸면 안 되면 없다.
    balloon: Option<u64>,
}

/// 게스트 에이전트가 알린 게스트의 메모리(바이트)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Guest {
    /// 모은 시각(유닉스 초)
    at: u64,
    total: u64,
    available: u64,
}

impl Guest {
    /// 게스트에 남겨 두는 쓸 수 있는 메모리: 전체의 1/8, 적어도 256 MiB
    fn keep(&self) -> u64 {
        (self.total / 8).max(256 * MIB)
    }
}

/// 벌룬이 있는 VM 하나의 지금(바이트)
#[derive(Debug, Clone, Copy)]
struct Balloon {
    vm: Uuid,
    limit: u64,
    /// 이미 가져온 양
    taken: u64,
    /// 보장을 넘어 쓰는 메모리
    excess: u64,
    /// 앞서 바꾼 뒤에 게스트가 새로 알린 것
    guest: Option<Guest>,
}

/// 벌룬마다 가져올 양을 정한다(바뀌는 것만). 모자란 `need`는 게스트가 남긴 것의 반까지만 나눠 가져오고, 게스트가 모자라면 돌려주며,
/// 노드에 여유 `spare`가 있으면 그 안에서 천천히 돌려준다. 한도가 줄어 넘친 것도 여유 안에서 돌려준다(회수를 끈 노드에서 게스트들이
/// 한꺼번에 메모리를 채우지 않게). 게스트가 답하지 않으면 가져오지는 않고 돌려주기만 한다.
fn balloons(need: u64, spare: u64, all: &[Balloon]) -> Vec<(Uuid, u64)> {
    let mut out = BTreeMap::new();
    let (mut takes, mut gives) = (Vec::new(), Vec::new());
    for b in all {
        let held = |excess, step| Held {
            vm: b.vm,
            excess,
            step,
        };
        match b.guest {
            Some(g) if g.available < g.keep() / 2 && b.taken > 0 => {
                out.insert(b.vm, b.taken.saturating_sub(g.keep()));
            }
            _ if b.taken > b.limit => gives.push(held(b.taken - b.limit, u64::MAX)),
            Some(g) if need > 0 => {
                let free = g.available.saturating_sub(g.keep()) / 2;
                takes.push(held(free.min(b.limit - b.taken).min(b.excess), u64::MAX));
            }
            _ if need == 0 => gives.push(held(b.taken, (b.taken / 4).max(256 * MIB))),
            _ => {}
        }
    }
    let taken: BTreeMap<_, _> = all.iter().map(|b| (b.vm, b.taken)).collect();
    out.extend(
        share(need, &takes)
            .iter()
            .map(|(vm, n)| (*vm, taken[vm] + n)),
    );
    out.extend(
        share(spare, &gives)
            .iter()
            .map(|(vm, n)| (*vm, taken[vm] - n)),
    );
    out.into_iter().collect()
}

/// `/proc`·`/sys`를 읽고 쓰는 쪽. `root`는 실제 노드에서 `/`다.
#[derive(Debug, Clone)]
struct Host {
    root: PathBuf,
}

impl Host {
    /// `/proc/meminfo`의 칸(바이트)
    fn meminfo(&self, name: &str) -> Option<u64> {
        let text = std::fs::read_to_string(self.root.join("proc/meminfo")).ok()?;
        field(&text, &format!("{name}:")).map(|kib| kib * 1024)
    }

    /// 유닛의 `memory.swap.max`(`max`나 바이트)
    fn swap_max(&self, unit: &Path) -> Option<String> {
        let text = std::fs::read_to_string(unit.join("memory.swap.max")).ok()?;
        Some(text.trim().to_string())
    }

    fn slice(&self) -> PathBuf {
        self.root.join("sys/fs/cgroup/system.slice")
    }

    /// VM의 유닛 이름과 cgroup 폴더(컨테이너는 서비스, 그 밖은 스코프)
    fn unit(&self, vm: Uuid) -> Option<(String, PathBuf)> {
        ["scope", "service"].iter().find_map(|kind| {
            let unit = format!("opl-vm-{vm}.{kind}");
            let dir = self.slice().join(&unit);
            dir.is_dir().then_some((unit, dir))
        })
    }

    /// 스왑이 있고 사람이 커널 명령줄로 정하지 않았으면 zswap을 켠다: 되찾은 메모리를 디스크보다 먼저 메모리에 압축해 둔다.
    fn enable_zswap(&self) {
        let dir = self.root.join("sys/module/zswap/parameters");
        let enabled = std::fs::read_to_string(dir.join("enabled")).unwrap_or_default();
        let cmdline = std::fs::read_to_string(self.root.join("proc/cmdline")).unwrap_or_default();
        if enabled.trim() != "N" || cmdline.contains("zswap.") {
            return;
        }
        // 커널에 zstd가 없으면 커널의 기본 방식으로 둔다.
        let _ = std::fs::write(dir.join("compressor"), "zstd");
        match std::fs::write(dir.join("enabled"), "Y") {
            Ok(()) => tracing::info!("turned on zswap for memory reclaim"),
            Err(e) => tracing::warn!(error = %e, "cannot turn on zswap"),
        }
    }
}

/// `이름 값 …` 줄의 값
fn field(text: &str, name: &str) -> Option<u64> {
    text.lines().find_map(|l| {
        let mut words = l.split_whitespace();
        (words.next() == Some(name)).then(|| words.next()?.parse().ok())?
    })
}

fn read_number(path: &Path) -> Option<u64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// `MemAvailable`은 쓸 수 있다고 세지만 `memory.min`이 지켜 커널이 꺼내지 못하는 파일 캐시(바이트): VM과 데몬의 cgroup마다 파일 캐시가
/// 보장을 넘어 쓰는 양보다 많은 만큼이다. 빼지 않으면 여유가 있는 줄 알다가 OOM이 난다.
pub(crate) fn locked_cache(slice: &Path) -> u64 {
    let Ok(units) = std::fs::read_dir(slice) else {
        return 0;
    };
    units
        .flatten()
        .filter(|u| {
            let name = u.file_name();
            let name = name.to_string_lossy();
            name.starts_with("opl-vm-") || name == "orbivisord.service"
        })
        .filter_map(|u| {
            let dir = u.path();
            let min = read_number(&dir.join("memory.min")).filter(|min| *min > 0)?;
            let current = read_number(&dir.join("memory.current"))?;
            let stat = std::fs::read_to_string(dir.join("memory.stat")).ok()?;
            let file = field(&stat, "active_file")? + field(&stat, "inactive_file")?;
            Some(file.saturating_sub(current.saturating_sub(min)))
        })
        .sum()
}

/// VM들에서 모자란 만큼 되찾는다(막히는 쓰기라 따로 띄운 스레드에서). VM마다 되찾은 양을 돌려준다. 느린 스왑이 데몬의 종료와 다음 회차를
/// 붙잡지 않게 [`CHUNK`]씩 번갈아 쓰고 [`EVERY`]가 지나면 그친다.
fn reclaim(
    host: &Host,
    level: Level,
    need: u64,
    vms: &[Running],
    paces: &mut BTreeMap<Uuid, Pace>,
) -> Vec<(Uuid, u64)> {
    let mut held = Vec::new();
    let mut dirs = BTreeMap::new();
    for v in vms.iter().filter(|v| v.reclaim) {
        let Some((_, dir)) = host.unit(v.vm) else {
            continue;
        };
        // 스왑을 막은 VM(암호화 디스크·vTPM, 188-1)은 이 길로 되찾지 않는다. 읽지 못하면 막은 것으로 본다.
        if host.swap_max(&dir).is_none_or(|max| max == "0") {
            continue;
        }
        let stat = std::fs::read_to_string(dir.join("memory.stat")).unwrap_or_default();
        let pace = paces.entry(v.vm).or_default();
        pace.seen(
            field(&stat, "workingset_refault_anon").unwrap_or(0)
                * rustix::param::page_size() as u64,
        );
        held.push(Held {
            vm: v.vm,
            excess: read_number(&dir.join("memory.current"))
                .unwrap_or(0)
                .saturating_sub(v.floor),
            step: pace.step(level),
        });
        dirs.insert(v.vm, dir);
    }
    paces.retain(|vm, _| dirs.contains_key(vm));
    let until = Instant::now() + EVERY;
    let mut got = BTreeMap::new();
    let mut left = share(need, &held);
    while !left.is_empty() && Instant::now() < until {
        left.retain_mut(|(vm, bytes)| {
            if Instant::now() >= until {
                return false;
            }
            let now = CHUNK.min(*bytes);
            let file = std::fs::OpenOptions::new()
                .write(true)
                .open(dirs[vm].join("memory.reclaim"));
            // 원한 만큼 되찾지 못하면 EAGAIN이다: 되찾을 차가운 메모리가 적은 것이라 천천히 한다.
            if let Err(e) = file.and_then(|mut f| f.write_all(now.to_string().as_bytes())) {
                tracing::debug!(%vm, bytes = now, error = %e, "reclaimed less memory than asked");
                if let Some(p) = paces.get_mut(vm) {
                    p.step = (p.step / 2).max(MIN_STEP);
                }
                return false;
            }
            *got.entry(*vm).or_default() += now;
            *bytes -= now;
            *bytes > 0
        });
    }
    got.into_iter().collect()
}

/// 스왑을 막아야 하는데 막지 않은 유닛: 이 기능이 없던 데몬이 켠 비밀을 든 VM과 그 vTPM
fn swap_open(host: &Host, vms: &[Running]) -> Vec<String> {
    let mut out = Vec::new();
    for v in vms.iter().filter(|v| v.secret) {
        let tpm = format!("opl-tpm-{}.scope", v.vm);
        let tpm = (tpm.clone(), host.slice().join(tpm));
        for (unit, dir) in host.unit(v.vm).into_iter().chain([tpm]) {
            if host.swap_max(&dir).is_some_and(|max| max != "0") {
                out.push(unit);
            }
        }
    }
    out
}

/// 유닛마다 걸 `memory.min`: VM의 바닥과, 부모 slice의 합(없으면 아래 값들과 데몬의 `MemoryMin`이 효력이 없다). 합은 VM에 줄 수 있는 메모리 `room`을
/// 넘지 않는다.
fn protections(host: &Host, vms: &[Running], room: u64) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    let mut sum = 0;
    let mut want = |unit: String, dir: &Path, bytes: u64| {
        if read_number(&dir.join("memory.min")).is_some_and(|now| now != bytes) {
            out.push((unit, bytes));
        }
    };
    for v in vms {
        if let Some((unit, dir)) = host.unit(v.vm) {
            want(unit, &dir, v.floor);
            sum += v.floor;
        }
    }
    want(
        "system.slice".into(),
        &host.slice(),
        sum.min(room) + DAEMON_BYTES,
    );
    out
}

/// VM의 메모리를 읽어 옮기거나 크기를 바꾸는 작업: 그동안은 되찾지 않는다(내린 메모리를 되읽으며 서로 싸운다).
fn holds_memory(op: &TaskOp) -> bool {
    matches!(
        op,
        TaskOp::SnapshotCreate { .. }
            | TaskOp::SnapshotRevert { .. }
            | TaskOp::VmMigrate { .. }
            | TaskOp::VmFleetMigrate { .. }
            | TaskOp::VmHotplug
    )
}

/// 메모리가 노드 스왑(평문 디스크)에 닿으면 안 되는 도는 VM(드라이버의 `keeps_secrets`와 같다): vTPM이나 암호화 볼륨(`encrypted`)이 있다.
fn keeps_secrets(spec: &VmSpec, hw: &RunningHardware, encrypted: &BTreeSet<String>) -> bool {
    let mut disks = hw.disks.iter().chain(&spec.disks);
    hw.tpm || spec.encryption.is_some() || disks.any(|d| encrypted.contains(&d.volume))
}

/// 이 노드에서 볼 것
struct Node {
    /// 회수가 켜졌다(설정 `memory_reclaim`).
    enabled: bool,
    vms: Vec<Running>,
    /// VM에 줄 수 있는 메모리(바이트)
    room: u64,
}

fn load(cluster: &Cluster) -> Option<Node> {
    let settings = cluster.get_by_name::<SettingsSpec>(SETTINGS_NAME).ok()?;
    let enabled = settings
        .and_then(|s| s.spec.memory_reclaim)
        .is_some_and(|r| r.enabled);
    let me = cluster.id().0;
    let (_, tasks) = cluster.list::<TaskSpec>().ok()?;
    let held: BTreeSet<Uuid> = tasks
        .iter()
        .filter(|t| !t.status.state.is_finished() && holds_memory(&t.spec.op))
        .map(|t| t.spec.target)
        .collect();
    let node = cluster.get::<NodeSpec>(me).ok()??;
    let (_, vms) = cluster.list::<VmSpec>().ok()?;
    let (_, volumes) = cluster.list::<VolumeSpec>().ok()?;
    let encrypted: BTreeSet<String> = volumes
        .into_iter()
        .filter(|v| v.spec.encryption.is_some())
        .map(|v| v.name)
        .collect();
    let vms = vms
        .iter()
        // 무중단 이중화의 보조도 이 노드의 메모리를 쓴다: 보장과 스왑 막기만 걸고 되찾지 않는다.
        .filter(|v| {
            (v.status.node == Some(me) || v.status.ft_pairs_on(me)) && v.status.hardware.is_some()
        })
        .map(|v| {
            let hw = v.status.hardware.as_ref();
            let still = v.status.node == Some(me)
                && v.status.migration.is_none()
                && !v.status.fleet_held()
                && !held.contains(&v.id);
            let reclaim = no_reclaim(&v.spec, hw).is_none();
            let secret = hw.is_some_and(|hw| keeps_secrets(&v.spec, hw, &encrypted));
            // hugepages는 보통 메모리가 아니라 바닥에 들지 않는다.
            let guaranteed = if on_hugepages(&v.spec, hw) {
                0
            } else {
                u64::from(guarantee_mib(&v.spec, hw)) * MIB
            };
            Running {
                vm: v.id,
                // 회수가 꺼져 있으면 보장도 없다: 걸어 둔 `memory.min`을 거둔다.
                floor: if enabled { guaranteed + QEMU_BYTES } else { 0 },
                reclaim: reclaim && still && !secret,
                secret,
                balloon: hw.filter(|hw| hw.balloon && still).map(|hw| {
                    // 꽂은 메모리는 벌룬의 셈에 없으므로 켤 때의 메모리보다 많이 가져올 수 없다.
                    let base = hw.memory_mib.saturating_sub(BALLOON_FLOOR_MIB);
                    let above = hw
                        .memory_now()
                        .saturating_sub(guarantee_mib(&v.spec, Some(hw)));
                    if enabled && reclaim {
                        u64::from(above.min(base)) * MIB
                    } else {
                        0
                    }
                }),
            }
        });
    Some(Node {
        enabled,
        vms: vms.collect(),
        room: overcommit::vm_memory_mib(&node) * MIB,
    })
}

/// 벌룬이 VM마다 가져온 메모리(바이트): 회수기가 적고 표본기가 읽는다. 가져온 것이 없는 VM은 없다.
#[derive(Debug, Default)]
pub struct Balloons(Mutex<BTreeMap<Uuid, u64>>);

impl Balloons {
    pub fn of(&self, vm: Uuid) -> Option<u64> {
        self.0.lock().unwrap().get(&vm).copied()
    }
}

/// 노드의 회수 작업
pub struct Reclaimer {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl Reclaimer {
    pub fn spawn(
        cluster: Arc<Cluster>,
        hv: Arc<dyn Hypervisor>,
        guests: Arc<GuestInfoStore>,
        shown: Arc<Balloons>,
    ) -> Self {
        let (shutdown, mut rx) = oneshot::channel();
        let host = Host { root: "/".into() };
        let task = tokio::spawn(async move {
            let mut interval = tokio::time::interval(EVERY);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut state = State {
                shown,
                ..Default::default()
            };
            loop {
                tokio::select! {
                    _ = &mut rx => return,
                    _ = interval.tick() => {}
                }
                state = state.round(&cluster, &host, &*hv, &guests).await;
            }
        });
        Self { shutdown, task }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

#[derive(Debug, Default)]
struct State {
    level: Level,
    rounds: u32,
    paces: BTreeMap<Uuid, Pace>,
    /// VM마다 벌룬을 정하는 데 쓴 게스트 정보의 시각(유닉스 초). 이보다 새 것만 본다.
    seen: BTreeMap<Uuid, u64>,
    shown: Arc<Balloons>,
}

impl State {
    async fn round(
        mut self,
        cluster: &Cluster,
        host: &Host,
        hv: &dyn Hypervisor,
        guests: &GuestInfoStore,
    ) -> Self {
        let (Some(total), Some(available)) =
            (host.meminfo("MemTotal"), host.meminfo("MemAvailable"))
        else {
            return self;
        };
        let available = available.saturating_sub(locked_cache(&host.slice()));
        let before = self.level;
        self.level = level(before, available, total);
        let protect = self.rounds == 0;
        self.rounds = (self.rounds + 1) % PROTECT_ROUNDS;
        if self.level == Level::Normal && !protect {
            self.paces.clear();
            return self;
        }
        let Some(node) = load(cluster) else {
            return self;
        };
        let vms = node.vms;
        if self.level != before {
            tracing::info!(level = ?self.level, available_mib = available / MIB, "node memory level changed");
        }
        if protect {
            for unit in swap_open(host, &vms) {
                match set_unit_property(&unit, NO_SWAP).await {
                    Ok(()) => tracing::info!(unit, "kept its memory out of the node swap"),
                    Err(e) => {
                        tracing::warn!(unit, error = %e, "cannot keep its memory out of the node swap");
                    }
                }
            }
            for (unit, bytes) in protections(host, &vms, node.room) {
                if let Err(e) = set_unit_property(&unit, &format!("MemoryMin={bytes}")).await {
                    tracing::warn!(unit, error = %e, "cannot protect the guaranteed memory");
                }
            }
        }
        let enough = total * ENOUGH_PCT / 100;
        let need = if self.level == Level::Normal {
            0
        } else {
            enough.saturating_sub(available)
        };
        // 스왑이 없으면 게스트의 메모리를 둘 곳이 없다: 벌룬만 쓴다.
        let mut got = 0;
        if node.enabled && host.meminfo("SwapTotal").unwrap_or(0) > 0 {
            let (host, vms) = (host.clone(), vms.clone());
            let (level, mut paces) = (self.level, std::mem::take(&mut self.paces));
            let work = tokio::task::spawn_blocking(move || {
                host.enable_zswap();
                let parts = if level == Level::Normal {
                    Vec::new()
                } else {
                    reclaim(&host, level, need, &vms, &mut paces)
                };
                (parts.iter().map(|(_, b)| b).sum(), paces)
            });
            match work.await {
                Ok(done) => (got, self.paces) = done,
                Err(e) => tracing::warn!(error = %e, "memory reclaim panicked"),
            }
        }
        let spare = available.saturating_sub(enough);
        self.balloon(
            host,
            hv,
            guests,
            &vms,
            need.saturating_sub(got),
            spare,
            protect,
        )
        .await;
        self
    }

    /// 벌룬을 맞춘다. 게스트가 새로 알린 VM만 보고, `all`이면 한도가 준 VM도 본다.
    #[allow(clippy::too_many_arguments)]
    async fn balloon(
        &mut self,
        host: &Host,
        hv: &dyn Hypervisor,
        guests: &GuestInfoStore,
        vms: &[Running],
        need: u64,
        spare: u64,
        all: bool,
    ) {
        self.seen.retain(|id, _| vms.iter().any(|v| v.vm == *id));
        let asks = vms.iter().filter_map(|v| {
            let limit = v.balloon?;
            let seen = self.seen.get(&v.vm).copied().unwrap_or(0);
            let guest = guests.cached(v.vm).and_then(|info| {
                let m = info.metrics.filter(|m| m.mem_total > 0)?;
                (info.collected_at > seen).then_some(Guest {
                    at: info.collected_at,
                    total: m.mem_total,
                    available: m.mem_available,
                })
            });
            (guest.is_some() || all).then_some(async move {
                // 멈춘 QEMU 하나가 다른 VM을 막지 않게 짧게 기다린다.
                let taken = match tokio::time::timeout(EVERY, hv.balloon(v.vm, None)).await {
                    Ok(Ok(taken)) => taken,
                    _ => return None,
                };
                let current = host
                    .unit(v.vm)
                    .and_then(|(_, dir)| read_number(&dir.join("memory.current")));
                Some(Balloon {
                    vm: v.vm,
                    limit,
                    taken,
                    excess: current.unwrap_or(0).saturating_sub(v.floor),
                    guest,
                })
            })
        });
        let now: Vec<Balloon> = futures_util::future::join_all(asks)
            .await
            .into_iter()
            .flatten()
            .collect();
        {
            let mut shown = self.shown.0.lock().unwrap();
            shown.retain(|id, _| vms.iter().any(|v| v.vm == *id));
            for b in &now {
                if b.taken > 0 {
                    shown.insert(b.vm, b.taken);
                } else {
                    shown.remove(&b.vm);
                }
                if let Some(g) = b.guest {
                    self.seen.insert(b.vm, g.at);
                }
            }
        }
        let changes = balloons(need, spare, &now);
        let sets = changes.iter().map(|(vm, take)| async move {
            match tokio::time::timeout(EVERY, hv.balloon(*vm, Some(*take))).await {
                Ok(Ok(_)) => tracing::debug!(%vm, take_mib = take / MIB, "changed the balloon"),
                Ok(Err(e)) => tracing::warn!(%vm, error = %e, "cannot change the balloon"),
                Err(_) => tracing::warn!(%vm, "changing the balloon timed out"),
            }
        });
        futures_util::future::join_all(sets).await;
        for (vm, _) in changes {
            self.seen.insert(vm, unix_secs() + BALLOON_SETTLE);
        }
    }
}

fn unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Uuid = Uuid::from_u128(1);
    const B: Uuid = Uuid::from_u128(2);

    /// 문턱: 15 % 아래에서 회수, 20 %에서 그침, 7 % 아래에서 부족, 10 %에서 회수로
    #[test]
    fn levels_have_separate_ways_in_and_out() {
        use Level::*;
        for (now, available, want) in [
            (Normal, 15, Normal),
            (Normal, 14, Reclaim),
            (Reclaim, 19, Reclaim),
            (Reclaim, 20, Normal),
            (Normal, 6, Short),
            (Reclaim, 7, Reclaim),
            (Short, 9, Short),
            (Short, 10, Reclaim),
            (Short, 20, Normal),
        ] {
            assert_eq!(level(now, available, 100), want, "{now:?} {available}");
        }
    }

    /// 보장을 넘어 쓰는 만큼에 비례하고, 한 회차의 양과 넘친 양을 넘지 않으며, 넘치지 않은 VM은 건드리지 않는다.
    #[test]
    fn the_need_is_shared_by_what_is_above_the_guarantee() {
        let held = |vm, excess: u64, step: u64| Held {
            vm,
            excess: excess * MIB,
            step: step * MIB,
        };
        let of = |need: u64, vms: &[Held]| -> Vec<(Uuid, u64)> {
            let parts = share(need * MIB, vms).into_iter();
            parts.map(|(vm, b)| (vm, b / MIB)).collect()
        };
        assert_eq!(
            of(100, &[held(A, 300, 999), held(B, 100, 999)]),
            [(A, 75), (B, 25)]
        );
        assert_eq!(of(100, &[held(A, 300, 64), held(B, 0, 64)]), [(A, 64)]);
        assert_eq!(
            of(900, &[held(A, 30, 999), held(B, 10, 999)]),
            [(A, 30), (B, 10)]
        );
        // 한 회차의 양에 걸린 VM의 남은 몫은 나머지가 진다.
        assert_eq!(
            of(200, &[held(A, 300, 50), held(B, 300, 999)]),
            [(A, 50), (B, 150)]
        );
        assert_eq!(of(900, &[]), []);
    }

    /// 벌룬: 게스트가 남긴 것의 반까지만 가져오고, 게스트가 모자라거나 한도가 줄면 돌려주며, 게스트가 새로 알리지 않으면 그대로 둔다.
    #[test]
    fn balloons_follow_what_the_guest_can_spare() {
        // 게스트 4 GiB: 남겨 둘 것은 512 MiB
        let b = |vm, limit: u64, taken: u64, available: Option<u64>| Balloon {
            vm,
            limit: limit * MIB,
            taken: taken * MIB,
            excess: 1500 * MIB,
            guest: available.map(|a| Guest {
                at: 1,
                total: 4096 * MIB,
                available: a * MIB,
            }),
        };
        let of = |need: u64, spare: u64, all: &[Balloon]| -> Vec<(Uuid, u64)> {
            let out = balloons(need * MIB, spare * MIB, all).into_iter();
            out.map(|(vm, n)| (vm, n / MIB)).collect()
        };
        for (name, limit, taken, available, need, spare, want) in [
            ("반까지", 2048, 0, Some(2512), 9999, 0, Some(1000)),
            ("모자란 만큼", 2048, 100, Some(2512), 300, 0, Some(400)),
            ("한도까지", 2048, 1900, Some(2512), 9999, 0, Some(2048)),
            ("보장을 넘은 만큼", 4000, 0, Some(4096), 9999, 0, Some(1500)),
            ("게스트에 남길 것뿐", 2048, 0, Some(512), 9999, 0, None),
            ("게스트가 모자람", 2048, 1000, Some(200), 9999, 0, Some(488)),
            ("모르면 그대로", 2048, 1000, None, 9999, 0, None),
            ("몰라도 돌려줌", 2048, 1000, None, 0, 9999, Some(744)),
            ("한도가 줆", 500, 1000, None, 0, 9999, Some(500)),
            ("회수를 끔", 0, 1000, None, 0, 9999, Some(0)),
            ("꺼도 여유까지", 0, 1000, None, 0, 100, Some(900)),
            ("천천히 돌려줌", 2048, 2000, Some(1000), 0, 9999, Some(1500)),
            (
                "노드의 여유까지",
                2048,
                2000,
                Some(1000),
                0,
                100,
                Some(1900),
            ),
            ("노드에 여유 없음", 2048, 2000, Some(1000), 0, 0, None),
        ] {
            let got = of(need, spare, &[b(A, limit, taken, available)]);
            assert_eq!(got.first().map(|x| x.1), want, "{name}");
        }
        let two = [b(A, 2048, 0, Some(2512)), b(B, 2048, 0, Some(1512))];
        assert_eq!(of(300, 0, &two), [(A, 200), (B, 100)]);
    }

    #[test]
    fn a_vm_that_reads_its_memory_back_is_reclaimed_more_slowly() {
        let mut p = Pace::default();
        p.seen(1 << 40);
        assert_eq!((p.noisy, p.step), (false, 80 * MIB));
        p.seen((1 << 40) + NOISY + 1);
        assert_eq!((p.noisy, p.step), (true, 40 * MIB));
        assert_eq!(p.step(Level::Short), 40 * MIB);
        p.seen((1 << 40) + NOISY + 1);
        assert_eq!((p.noisy, p.step), (false, 50 * MIB));
        assert_eq!(p.step(Level::Reclaim), 50 * MIB);
        assert_eq!(p.step(Level::Short), MAX_STEP);
    }

    /// 가짜 cgroup 뿌리: 보장을 넘어 쓰는 VM에만 쓰고, 스왑을 막은 VM과 회수하지 않는 VM은 건너뛴다.
    #[test]
    fn writes_go_to_the_scopes_above_their_floor() {
        let tmp = tempfile::tempdir().unwrap();
        let host = Host {
            root: tmp.path().into(),
        };
        let scope = |n: u128, current_mib: u64, swap: &str| {
            let vm = Uuid::from_u128(n);
            let dir = host.slice().join(format!("opl-vm-{vm}.scope"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("memory.current"), (current_mib * MIB).to_string()).unwrap();
            std::fs::write(dir.join("memory.swap.max"), swap).unwrap();
            std::fs::write(
                dir.join("memory.stat"),
                "anon 1\nworkingset_refault_anon 5\n",
            )
            .unwrap();
            std::fs::write(dir.join("memory.min"), "0").unwrap();
            std::fs::write(dir.join("memory.reclaim"), "").unwrap();
            Running {
                vm,
                floor: 500 * MIB,
                reclaim: true,
                secret: false,
                balloon: None,
            }
        };
        let mut vms = vec![
            scope(1, 1000, "max\n"),
            scope(2, 400, "max\n"),
            scope(3, 1000, "0\n"),
            scope(4, 1000, "max\n"),
        ];
        vms[3].reclaim = false;
        let mut paces = BTreeMap::new();
        let parts = reclaim(&host, Level::Short, 50 * MIB, &vms, &mut paces);
        assert_eq!(parts, [(A, 50 * MIB)]);
        let written = |n: u128| {
            let dir = host.unit(Uuid::from_u128(n)).unwrap().1;
            std::fs::read_to_string(dir.join("memory.reclaim")).unwrap()
        };
        assert_eq!(written(1), (50 * MIB).to_string());
        assert_eq!((written(2), written(3), written(4)), Default::default());
        // 나눠 써도 원한 만큼이다.
        let parts = reclaim(&host, Level::Short, 200 * MIB, &vms, &mut paces);
        assert_eq!(parts, [(A, 200 * MIB)]);
        // 스왑 한도를 읽을 수 없으면 건드리지 않는다.
        let swap = host.unit(A).unwrap().1.join("memory.swap.max");
        std::fs::remove_file(&swap).unwrap();
        assert_eq!(reclaim(&host, Level::Short, MIB, &vms, &mut paces), []);
        std::fs::write(&swap, "max\n").unwrap();

        // 옛 데몬이 켠 비밀을 든 VM과 그 vTPM: 막지 않은 것만
        let tpm = host.slice().join(format!("opl-tpm-{A}.scope"));
        std::fs::create_dir_all(&tpm).unwrap();
        std::fs::write(tpm.join("memory.swap.max"), "max\n").unwrap();
        (vms[0].secret, vms[2].secret) = (true, true);
        assert_eq!(
            swap_open(&host, &vms),
            [format!("opl-vm-{A}.scope"), format!("opl-tpm-{A}.scope")]
        );

        // 보호: 다른 값인 유닛만, slice는 합(VM에 줄 수 있는 만큼까지) + 데몬 몫
        std::fs::write(host.slice().join("memory.min"), "0").unwrap();
        std::fs::write(
            host.unit(A).unwrap().1.join("memory.min"),
            (500 * MIB).to_string(),
        )
        .unwrap();
        let want = protections(&host, &vms, 1200 * MIB);
        assert_eq!(want.len(), 4);
        assert!(!want.iter().any(|(unit, _)| unit.contains(&A.to_string())));
        assert_eq!(want[3], ("system.slice".into(), (1200 + 256) * MIB));
    }

    /// 보장 안에 든 파일 캐시는 쓸 수 있는 메모리가 아니다. 보장이 없는 유닛과 다른 서비스는 세지 않는다.
    #[test]
    fn cache_inside_a_guarantee_is_not_available() {
        let tmp = tempfile::tempdir().unwrap();
        let unit = |name: &str, current: u64, min: u64, file: u64| {
            let dir = tmp.path().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("memory.current"), (current * MIB).to_string()).unwrap();
            std::fs::write(dir.join("memory.min"), (min * MIB).to_string()).unwrap();
            let stat = format!("active_file {}\ninactive_file {}\n", MIB, (file - 1) * MIB);
            std::fs::write(dir.join("memory.stat"), stat).unwrap();
        };
        unit("opl-vm-a.scope", 700, 768, 200); // 모두 보장 안: 200
        unit("opl-vm-b.scope", 900, 768, 200); // 132는 꺼낼 수 있음: 68
        unit("opl-vm-c.scope", 2000, 768, 200); // 모두 꺼낼 수 있음
        unit("opl-vm-d.scope", 700, 0, 200); // 보장 없음
        unit("orbivisord.service", 300, 256, 100); // 56
        unit("sshd.service", 10, 100, 5);
        assert_eq!(locked_cache(tmp.path()) / MIB, 200 + 68 + 56);
        assert_eq!(locked_cache(&tmp.path().join("none")), 0);
    }

    /// 비밀을 든 VM: vTPM이나 암호화 볼륨(도는 디스크든 스펙의 디스크든)이 있다.
    #[test]
    fn vms_with_a_tpm_or_an_encrypted_volume_keep_secrets() {
        let spec: VmSpec = serde_json::from_value(serde_json::json!({
            "machine": "q35", "cpu": { "sockets": 1, "cores": 1 }, "memory_mib": 1024,
            "disks": [{ "volume": "a", "bus": "virtio-blk" }], "nics": [], "power": "running"
        }))
        .unwrap();
        let mut hw = RunningHardware::legacy(&spec);
        let of = |hw: &RunningHardware, name: &str| {
            keeps_secrets(&spec, hw, &BTreeSet::from([name.to_string()]))
        };
        assert!(of(&hw, "a"));
        assert!(!of(&hw, "b"));
        hw.tpm = true;
        assert!(of(&hw, "b"));
    }

    /// zswap: 꺼져 있을 때만 켜고, 커널 명령줄로 정한 값은 바꾸지 않는다.
    #[test]
    fn zswap_is_turned_on_unless_the_operator_decided() {
        let tmp = tempfile::tempdir().unwrap();
        let host = Host {
            root: tmp.path().into(),
        };
        let dir = tmp.path().join("sys/module/zswap/parameters");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(tmp.path().join("proc")).unwrap();
        let enabled = || std::fs::read_to_string(dir.join("enabled")).unwrap();
        std::fs::write(dir.join("enabled"), "N\n").unwrap();
        std::fs::write(tmp.path().join("proc/cmdline"), "ro zswap.enabled=0\n").unwrap();
        host.enable_zswap();
        assert_eq!(enabled(), "N\n");
        std::fs::write(tmp.path().join("proc/cmdline"), "ro\n").unwrap();
        host.enable_zswap();
        assert_eq!(enabled(), "Y");
    }
}
