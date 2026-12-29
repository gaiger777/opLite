//! 메모리 회수기(계획 188, 기능 `memory-reclaim`): 노드가 스스로 2초마다 쓸 수 있는 메모리를 보고, 모자라기 전에 VM의 오래 안 쓴
//! 메모리를 cgroup `memory.reclaim`으로 되찾는다(zswap이 켜져 있으면 압축해 메모리에 둔다). VM마다 보장 메모리는 뺏지 않고,
//! 커널도 지키게 scope와 그 부모 slice의 `memory.min`에 적는다. 리더에 기대지 않는다: 클러스터가 끊겨도 노드는 자신을 지킨다.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::Cluster;
use orbivisor_driver::qemu::set_unit_property;
use orbivisor_types::node::NodeSpec;
use orbivisor_types::overcommit;
use orbivisor_types::reclaim::{guarantee_mib, no_reclaim};
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use orbivisor_types::vm::VmSpec;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

const EVERY: Duration = Duration::from_secs(2);
/// 넉넉할 때 보장 메모리를 다시 맞추는 간격(회차)
const PROTECT_ROUNDS: u32 = 15;
const MIB: u64 = 1 << 20;
/// 보장 메모리에 더해 뺏지 않는 QEMU 자신의 몫
const QEMU_BYTES: u64 = 256 * MIB;
/// 데몬의 `MemoryMin`(유닛 파일). 부모 slice의 `memory.min`이 이것까지 덮어야 효력이 있다.
const DAEMON_BYTES: u64 = 256 * MIB;
/// VM 하나에서 한 회차에 되찾는 양: 처음, 가장 적게, 가장 많이
const FIRST_STEP: u64 = 64 * MIB;
const MIN_STEP: u64 = 4 * MIB;
const MAX_STEP: u64 = 1024 * MIB;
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

/// 모자란 `need`를 보장을 넘어 쓰는 만큼에 비례해 나눈다. VM마다 한 회차의 양을 넘지 않는다.
fn share(need: u64, vms: &[Held]) -> Vec<(Uuid, u64)> {
    let total: u64 = vms.iter().map(|v| v.excess).sum();
    let mut out = Vec::new();
    for v in vms {
        let part = u128::from(need.min(total)) * u128::from(v.excess) / u128::from(total.max(1));
        let part = (part as u64).min(v.step);
        if part >= MIB {
            out.push((v.vm, part));
        }
    }
    out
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

/// 이 노드에서 도는 VM 하나
#[derive(Debug, Clone, PartialEq, Eq)]
struct Running {
    vm: Uuid,
    /// 보장 메모리 + QEMU 몫(바이트)
    floor: u64,
    /// 지금 되찾아도 된다(회수하지 않는 종류가 아니고 옮기는 중이 아님).
    reclaim: bool,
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

/// VM들에서 모자란 만큼 되찾는다(막히는 쓰기라 따로 띄운 스레드에서). 되찾으려 한 VM과 양을 돌려준다.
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
        // 스왑을 막은 VM(암호화 디스크·vTPM, 188-1)은 이 길로 되찾지 않는다.
        if read_number(&dir.join("memory.swap.max")) == Some(0) {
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
    let parts = share(need, &held);
    for (vm, bytes) in &parts {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(dirs[vm].join("memory.reclaim"));
        // 원한 만큼 되찾지 못하면 EAGAIN이다: 되찾을 차가운 메모리가 적은 것이라 천천히 한다.
        if let Err(e) = file.and_then(|mut f| f.write_all(bytes.to_string().as_bytes())) {
            tracing::debug!(%vm, bytes, error = %e, "reclaimed less memory than asked");
            if let Some(p) = paces.get_mut(vm) {
                p.step = (p.step / 2).max(MIN_STEP);
            }
        }
    }
    parts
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
    let node = cluster.get::<NodeSpec>(me).ok()??;
    let (_, vms) = cluster.list::<VmSpec>().ok()?;
    let vms = vms
        .iter()
        .filter(|v| v.status.node == Some(me) && v.status.hardware.is_some())
        .map(|v| {
            let hw = v.status.hardware.as_ref();
            Running {
                vm: v.id,
                // 회수가 꺼져 있으면 보장도 없다: 걸어 둔 `memory.min`을 거둔다.
                floor: if enabled {
                    u64::from(guarantee_mib(&v.spec, hw)) * MIB + QEMU_BYTES
                } else {
                    0
                },
                reclaim: no_reclaim(&v.spec, hw).is_none() && v.status.migration.is_none(),
            }
        });
    Some(Node {
        enabled,
        vms: vms.collect(),
        room: overcommit::vm_memory_mib(&node) * MIB,
    })
}

/// 노드의 회수 작업
pub struct Reclaimer {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl Reclaimer {
    pub fn spawn(cluster: Arc<Cluster>) -> Self {
        let (shutdown, mut rx) = oneshot::channel();
        let host = Host { root: "/".into() };
        let task = tokio::spawn(async move {
            let mut interval = tokio::time::interval(EVERY);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut state = State::default();
            loop {
                tokio::select! {
                    _ = &mut rx => return,
                    _ = interval.tick() => {}
                }
                state = state.round(&cluster, &host).await;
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
}

impl State {
    async fn round(mut self, cluster: &Cluster, host: &Host) -> Self {
        let (Some(total), Some(available)) =
            (host.meminfo("MemTotal"), host.meminfo("MemAvailable"))
        else {
            return self;
        };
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
            for (unit, bytes) in protections(host, &vms, node.room) {
                if let Err(e) = set_unit_property(&unit, &format!("MemoryMin={bytes}")).await {
                    tracing::warn!(unit, error = %e, "cannot protect the guaranteed memory");
                }
            }
        }
        // 스왑이 없으면 게스트의 메모리를 둘 곳이 없다.
        if !node.enabled || host.meminfo("SwapTotal").unwrap_or(0) == 0 {
            return self;
        }
        let host = host.clone();
        let need = (total * ENOUGH_PCT / 100).saturating_sub(available);
        let (level, mut paces) = (self.level, std::mem::take(&mut self.paces));
        let work = tokio::task::spawn_blocking(move || {
            host.enable_zswap();
            if level != Level::Normal {
                let parts = reclaim(&host, level, need, &vms, &mut paces);
                tracing::debug!(?level, need, ?parts, "reclaimed VM memory");
            }
            paces
        });
        match work.await {
            Ok(paces) => self.paces = paces,
            Err(e) => tracing::warn!(error = %e, "memory reclaim panicked"),
        }
        self
    }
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
        assert_eq!(of(900, &[]), []);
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
        let parts = reclaim(&host, Level::Short, 100 * MIB, &vms, &mut paces);
        assert_eq!(parts, [(A, 100 * MIB)]);
        let written = |n: u128| {
            let dir = host.unit(Uuid::from_u128(n)).unwrap().1;
            std::fs::read_to_string(dir.join("memory.reclaim")).unwrap()
        };
        assert_eq!(written(1), (100 * MIB).to_string());
        assert_eq!((written(2), written(3), written(4)), Default::default());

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
