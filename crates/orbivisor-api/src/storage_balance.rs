//! 스토리지 균형의 셈(계획 192 설계 §3): 묶은 풀 가운데 찼거나 곧 찰 자리에서 어느 디스크를 어디로 옮길지 고른다. 클러스터에서
//! 읽은 것([`Model::load`])으로만 셈하고 아무것도 바꾸지 않는다. 회차·시작은 [`crate::storage_balancer`]가 한다.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::forecast::{DAY_MS, DayValue, PoolForecast};
use orbivisor_types::node::{LVM_SHARED_QCOW2, Node, NodeSpec};
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::snapshot::SnapshotSpec;
use orbivisor_types::storage::{
    PoolBackend, StoragePool, StoragePoolSpec, Volume, VolumeContent, VolumePhase,
    VolumeSnapshotSpec, VolumeSpec, is_shared, pool_formats, pool_listed_on, pool_state_on,
    pool_usable_on,
};
use orbivisor_types::storage_balance::{
    StorageBalanceSettings, StorageBlock, StorageBlocked, StoragePressure,
};
use orbivisor_types::task::{Task, TaskOp, TaskSpec};
use orbivisor_types::vm::{PowerState, Vm, VmPhase, VmSpec};
use uuid::Uuid;

use crate::resources::wipe_strength;

/// 비운 뒤의 사용률은 문턱보다 이만큼(%p) 낮다. 받는 자리도 이것을 지키므로 받은 풀이 곧바로 넘쳐 되돌아가지 않는다.
const MARGIN_PCT: u8 = 5;
/// `days`일 뒤에도 사용이 이것(%)을 넘지 않게 비운다.
const FILL_PCT: u8 = 95;
/// 비울 크기의 1/50(2 %)보다 작은 디스크는 옮겨도 도움이 되지 않는다.
const WORTH: u64 = 50;
/// 한 회차에 내는 이동
pub(crate) const MAX_MOVES: usize = 10;
/// 옮겼거나 옮기다 실패한 디스크를 다시 옮기지 않는 시간
pub(crate) const DISK_COOLDOWN: Duration = Duration::from_secs(24 * 3600);
/// 하루 증가를 셈할 이웃한 날의 쌍(14일치)
const MIN_DAY_PAIRS: usize = 13;
const MIB: f64 = 1024.0 * 1024.0;

/// 풀의 자리 하나: 공유 풀은 하나, 로컬 풀은 노드마다
#[derive(Debug, Clone)]
pub(crate) struct Place {
    /// 묶음의 순번
    pub group: usize,
    pub pool: Uuid,
    pub pool_name: String,
    /// 로컬 풀의 노드
    pub node: Option<Uuid>,
    pub ready: bool,
    pub total: u64,
    pub used: u64,
    /// 하루 증가(바이트). 모르면 없다.
    pub growth: Option<u64>,
    backend: PoolBackend,
    backups: bool,
    folder: Option<Uuid>,
    wipe: u8,
    /// 풀을 쓸 수 있는 온라인 노드
    nodes: BTreeSet<Uuid>,
    /// 저장 공간의 정체. 하나라도 같으면 같은 공간이라 옮겨도 비지 않는다.
    space: BTreeSet<String>,
}

/// 묶음에 든 풀의 디스크 하나
#[derive(Debug, Clone)]
pub(crate) struct Disk {
    pub id: Uuid,
    pub name: String,
    pub place: usize,
    /// 옮기면 비는 크기
    pub bytes: u64,
    size: u64,
    format: ImageFormat,
    /// 연결 복제(옮기면 독립 볼륨이 되어 가상 크기까지 쓸 수 있다)
    linked: bool,
    pub vm: Option<Uuid>,
    /// 켜진 VM이 쓴다.
    pub live: bool,
    pub block: Option<StorageBlock>,
}

/// 고른 이동 하나: 디스크 하나, 또는 한 VM이 그 자리에 둔 디스크 모두
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Planned {
    pub disks: Vec<usize>,
    pub to: usize,
    /// 대상에서 차지할 크기
    pub bytes: u64,
    pub splits_vm: bool,
    pub from_before: u16,
    pub from_after: u16,
    pub to_before: u16,
    pub to_after: u16,
}

/// 고르는 차례: 갈라놓지 않는 것 → 혼자 채우는 것(그 가운데 가장 작은 것) → 가장 큰 것
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Rank<'a> {
    splits: bool,
    not_enough: bool,
    size: u64,
    name: &'a str,
}

/// 한 회차의 셈
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Plan {
    pub moves: Vec<Planned>,
    /// 자리마다: 이동을 모두 마친 뒤의 사용
    pub after: Vec<u64>,
    /// 자리마다: 그래도 더 비워야 하는 크기
    pub short: Vec<u64>,
    /// 자리마다: 옮길 수 있는 디스크가 있는데 받을 자리가 없다.
    pub no_room: Vec<bool>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Model {
    threshold: u8,
    days: u8,
    pub places: Vec<Place>,
    pub disks: Vec<Disk>,
    /// VM마다 디스크 볼륨이 든 풀(갈라놓는지 본다 — 묶음 밖의 풀도)
    vm_pools: VmPools,
    /// 디스크를 주거나 받고 있는 자리
    busy: BTreeSet<usize>,
    /// 디스크를 옮기고 있는 VM(붙지 않은 디스크는 볼륨). 한 VM의 디스크는 차례로 옮긴다.
    running: BTreeSet<Uuid>,
}

/// VM → 볼륨 → 풀 이름
type VmPools = BTreeMap<Uuid, BTreeMap<Uuid, String>>;

/// 사용률(0.1 % 단위)
pub(crate) fn permille(used: u64, total: u64) -> u16 {
    if total == 0 {
        return 0;
    }
    u16::try_from(u128::from(used) * 1000 / u128::from(total)).unwrap_or(u16::MAX)
}

fn percent_of(total: u64, pct: u8) -> u64 {
    (u128::from(total) * u128::from(pct) / 100) as u64
}

/// 하루 증가(바이트): 이웃한 날(둘 다 아는 날)의 차이의 중앙값. 쌍이 [`MIN_DAY_PAIRS`]보다 적으면 모름, 줄면 0이다. 예측의
/// 직선 기울기는 디스크를 옮기거나 지운 계단을 증가로 읽지만 중앙값은 계단 몇 번에 흔들리지 않는다.
pub(crate) fn daily_growth(daily: &[DayValue]) -> Option<u64> {
    let mut diffs: Vec<f64> = daily
        .windows(2)
        .filter(|w| w[1].t - w[0].t == DAY_MS)
        .filter_map(|w| Some(w[1].value? - w[0].value?))
        .collect();
    if diffs.len() < MIN_DAY_PAIRS {
        return None;
    }
    diffs.sort_by(f64::total_cmp);
    let mid = diffs.len() / 2;
    let median = if diffs.len() % 2 == 1 {
        diffs[mid]
    } else {
        (diffs[mid - 1] + diffs[mid]) / 2.0
    };
    Some((median.max(0.0) * MIB) as u64)
}

impl Place {
    /// 지금 속도로 가득 차기까지의 날 수
    pub(crate) fn full_in_days(&self, used: u64) -> Option<u32> {
        let growth = self.growth.filter(|g| *g > 0)?;
        u32::try_from(self.total.saturating_sub(used) / growth).ok()
    }
}

impl Model {
    /// 디스크를 옮겨야 하는 까닭
    pub(crate) fn pressure(&self, place: &Place, used: u64) -> Option<StoragePressure> {
        if !place.ready {
            return None;
        }
        if used >= percent_of(place.total, self.threshold) {
            return Some(StoragePressure::High);
        }
        (self.days > 0
            && place
                .full_in_days(used)
                .is_some_and(|d| d < u32::from(self.days)))
        .then_some(StoragePressure::Filling)
    }

    /// 이만큼까지만 쓰면 사용률도 `days`일 뒤도 넉넉하다.
    fn ceiling(&self, place: &Place) -> u64 {
        let now = percent_of(place.total, self.threshold - MARGIN_PCT);
        let grown = place
            .growth
            .unwrap_or(0)
            .saturating_mul(u64::from(self.days));
        now.min(percent_of(place.total, FILL_PCT).saturating_sub(grown))
    }

    /// 대상에서 차지할 크기: 공유 LVM은 LV를 가상 크기만큼 잡고, 연결 복제는 기반까지 복사한다.
    pub(crate) fn cost(&self, disk: &Disk, to: &Place) -> u64 {
        if disk.linked || matches!(to.backend, PoolBackend::LvmShared { .. }) {
            disk.size.max(disk.bytes)
        } else {
            disk.bytes
        }
    }

    /// `disk`를 `to`가 받아도 되는지(자리의 크기는 보지 않는다 — 설계 §3)
    fn compatible(&self, disk: &Disk, to: &Place, lvm_shared_qcow2: bool) -> bool {
        let from = &self.places[disk.place];
        let reachable = match (from.node, to.node) {
            (Some(a), Some(b)) => a == b,
            (Some(a), None) => to.nodes.contains(&a),
            // 공유 → 로컬이면 다른 노드로 옮기지도, HA로 살리지도 못한다.
            (None, Some(_)) => false,
            (None, None) => from.nodes.is_subset(&to.nodes),
        };
        reachable
            && from.group == to.group
            && from.pool != to.pool
            && to.ready
            && !to.backups
            && from.folder == to.folder
            && to.wipe >= from.wipe
            && from.space.is_disjoint(&to.space)
            && pool_formats(&to.backend, lvm_shared_qcow2).contains(&disk.format)
    }

    /// `disks`(한 VM의 것이거나 붙지 않은 하나)를 옮기면 VM의 디스크가 더 많은 풀로 나뉘는지
    fn splits(&self, vm_pools: &VmPools, disks: &[usize], to: &Place) -> bool {
        let Some(pools) = self.vm_of(disks).and_then(|vm| vm_pools.get(&vm)) else {
            return false;
        };
        let moved = |v: &Uuid| disks.iter().any(|i| self.disks[*i].id == *v);
        let before: BTreeSet<&String> = pools.values().collect();
        let after: BTreeSet<&String> = pools
            .iter()
            .map(|(v, p)| if moved(v) { &to.pool_name } else { p })
            .collect();
        after.len() > before.len()
    }

    fn vm_of(&self, disks: &[usize]) -> Option<Uuid> {
        disks.first().and_then(|i| self.disks[*i].vm)
    }

    fn record(&self, vm_pools: &mut VmPools, disks: &[usize], to: &Place) {
        if let Some(pools) = self.vm_of(disks).and_then(|vm| vm_pools.get_mut(&vm)) {
            for i in disks {
                pools.insert(self.disks[*i].id, to.pool_name.clone());
            }
        }
    }

    /// 자리 `place`에서 한꺼번에 옮길 수 있는 묶음: 디스크 하나씩과, 디스크가 여럿인 VM은 그 자리의 것 모두(갈라놓지 않는다)
    fn units(&self, place: usize) -> Vec<Vec<usize>> {
        let mut units = Vec::new();
        let mut of_vm: BTreeMap<Uuid, Vec<usize>> = BTreeMap::new();
        for (i, d) in self
            .disks
            .iter()
            .enumerate()
            .filter(|(_, d)| d.place == place)
        {
            if d.block.is_none() {
                units.push(vec![i]);
            }
            if let Some(vm) = d.vm {
                of_vm.entry(vm).or_default().push(i);
            }
        }
        units.extend(of_vm.into_values().filter(|disks| {
            disks.len() > 1 && disks.iter().all(|i| self.disks[*i].block.is_none())
        }));
        units
    }

    /// 넘치는 자리마다(가장 찬 것부터) 비울 크기를 채울 때까지 디스크를 고른다. 이동은 `max`개까지.
    pub(crate) fn plan(&self, max: usize, lvm_shared_qcow2: bool) -> Plan {
        let mut used: Vec<u64> = self.places.iter().map(|p| p.used).collect();
        let mut vm_pools = self.vm_pools.clone();
        let mut out = Plan {
            short: vec![0; used.len()],
            no_room: vec![false; used.len()],
            ..Plan::default()
        };
        let mut sources: Vec<usize> = (0..self.places.len())
            .filter(|i| self.pressure(&self.places[*i], used[*i]).is_some())
            .collect();
        sources.sort_by_key(|i| std::cmp::Reverse(permille(used[*i], self.places[*i].total)));
        for s in sources {
            let from = &self.places[s];
            let need = |used: u64| used.saturating_sub(self.ceiling(from));
            let start = need(used[s]);
            let mut units = self.units(s);
            units.retain(|u| self.freed(u).saturating_mul(WORTH) >= start);
            while need(used[s]) > 0 && out.moves.len() < max {
                let want = need(used[s]);
                let mut homeless = false;
                let mut best: Option<(Rank, usize, usize)> = None;
                for (u, unit) in units.iter().enumerate() {
                    let Some(t) = self.target(unit, &used, lvm_shared_qcow2) else {
                        homeless = true;
                        continue;
                    };
                    let freed = self.freed(unit);
                    let alone = freed >= want;
                    let rank = Rank {
                        splits: self.splits(&vm_pools, unit, &self.places[t]),
                        not_enough: !alone,
                        size: if alone { freed } else { u64::MAX - freed },
                        name: &self.disks[unit[0]].name,
                    };
                    if best.as_ref().is_none_or(|(r, ..)| rank < *r) {
                        best = Some((rank, u, t));
                    }
                }
                let Some((rank, u, t)) = best else {
                    out.no_room[s] = homeless;
                    break;
                };
                let splits_vm = rank.splits;
                let disks = units[u].clone();
                let to = &self.places[t];
                let bytes = self.taken(&disks, to);
                let before = (permille(used[s], from.total), permille(used[t], to.total));
                used[s] = used[s].saturating_sub(self.freed(&disks));
                used[t] += bytes;
                self.record(&mut vm_pools, &disks, to);
                units.retain(|u| !u.iter().any(|i| disks.contains(i)));
                out.moves.push(Planned {
                    disks,
                    to: t,
                    bytes,
                    splits_vm,
                    from_before: before.0,
                    from_after: permille(used[s], from.total),
                    to_before: before.1,
                    to_after: permille(used[t], to.total),
                });
            }
            out.short[s] = need(used[s]);
        }
        out.after = used;
        out
    }

    /// 옮기면 원본에서 비는 크기
    fn freed(&self, disks: &[usize]) -> u64 {
        disks.iter().map(|i| self.disks[*i].bytes).sum()
    }

    /// 옮기면 `to`에서 차지할 크기
    fn taken(&self, disks: &[usize], to: &Place) -> u64 {
        disks.iter().map(|i| self.cost(&self.disks[*i], to)).sum()
    }

    /// 받은 뒤에도 넉넉한 자리 가운데 사용률이 가장 낮아지는 곳
    fn target(&self, disks: &[usize], used: &[u64], lvm_shared_qcow2: bool) -> Option<usize> {
        let fits = |t: usize, p: &Place| {
            disks
                .iter()
                .all(|i| self.compatible(&self.disks[*i], p, lvm_shared_qcow2))
                && used[t].saturating_add(self.taken(disks, p)) <= self.ceiling(p)
        };
        self.places
            .iter()
            .enumerate()
            .filter(|(t, p)| fits(*t, p))
            .min_by_key(|(t, p)| {
                let after = permille(used[*t] + self.taken(disks, p), p.total);
                (after, p.pool_name.as_str())
            })
            .map(|(t, _)| t)
    }

    /// `auto`가 지금 시작할 이동(`plan.moves`의 순번): 옮기는 VM은 클러스터에 `limit`까지, 자리 하나에는 하나만. 앞의 추천을 아직
    /// 옮기지 않은 지금 상태에서도 갈라놓지 않고 대상이 넉넉한 것만이다.
    pub(crate) fn startable(&self, plan: &Plan, limit: usize) -> Vec<usize> {
        let mut busy = self.busy.clone();
        let mut out = Vec::new();
        for (n, m) in plan.moves.iter().enumerate() {
            if self.running.len() + out.len() >= limit {
                break;
            }
            let to = &self.places[m.to];
            let from = self.disks[m.disks[0]].place;
            if busy.contains(&from)
                || busy.contains(&m.to)
                || self.splits(&self.vm_pools, &m.disks, to)
                || to.used.saturating_add(m.bytes) > self.ceiling(to)
            {
                continue;
            }
            busy.extend([from, m.to]);
            out.push(n);
        }
        out
    }

    /// 자리 `place`에서 옮길 수 없는 디스크를 까닭마다 센다.
    pub(crate) fn blocked(&self, place: usize) -> Vec<StorageBlocked> {
        let mut sums: BTreeMap<StorageBlock, (u32, u64)> = BTreeMap::new();
        for d in self.disks.iter().filter(|d| d.place == place) {
            if let Some(reason) = d.block {
                let e = sums.entry(reason).or_default();
                e.0 += 1;
                e.1 = e.1.saturating_add(d.bytes);
            }
        }
        sums.into_iter()
            .map(|(reason, (count, bytes))| StorageBlocked {
                reason,
                count,
                bytes,
            })
            .collect()
    }

    /// 지금 클러스터에서 만든다. `forecast`는 풀의 예측(읽지 못했으면 빔), `refused`는 이 리더가 시작하지 못한 디스크다.
    pub(crate) fn load(
        cluster: &Cluster,
        settings: &StorageBalanceSettings,
        forecast: &[PoolForecast],
        refused: &BTreeSet<Uuid>,
        now_secs: u64,
    ) -> Result<Self, ClusterError> {
        let (_, pools) = cluster.list::<StoragePoolSpec>()?;
        let (_, mut nodes) = cluster.list::<NodeSpec>()?;
        let (_, volumes) = cluster.list::<VolumeSpec>()?;
        let (_, vms) = cluster.list::<VmSpec>()?;
        let (_, tasks) = cluster.list::<TaskSpec>()?;
        let vm_snapshots: BTreeSet<Uuid> = cluster
            .list::<SnapshotSpec>()?
            .1
            .iter()
            .map(|s| s.spec.vm)
            .collect();
        let volume_snapshots: BTreeSet<Uuid> = cluster
            .list::<VolumeSnapshotSpec>()?
            .1
            .iter()
            .map(|s| s.spec.volume)
            .collect();
        nodes.sort_by_key(|n| n.id);
        let mut model = Self {
            threshold: settings.threshold,
            days: settings.days,
            ..Self::default()
        };
        for (group, g) in settings.groups.iter().enumerate() {
            for name in &g.pools {
                if let Some(pool) = pools.iter().find(|p| &p.name == name) {
                    model.places.extend(places(group, pool, &nodes, forecast));
                }
            }
        }
        let bases: BTreeSet<Uuid> = volumes.iter().filter_map(|v| v.spec.base).collect();
        let mut using: BTreeMap<&str, Vec<&Vm>> = BTreeMap::new();
        for vm in &vms {
            for name in disk_names(vm) {
                using.entry(name).or_default().push(vm);
            }
        }
        for v in &volumes {
            let users = using.get(v.name.as_str()).cloned().unwrap_or_default();
            for vm in &users {
                model
                    .vm_pools
                    .entry(vm.id)
                    .or_default()
                    .insert(v.id, v.spec.pool.clone());
            }
            let Some(place) = model.place_of(&v.spec.pool, v.status.node) else {
                continue;
            };
            let live = users.iter().any(|vm| running(vm));
            let facts = Facts {
                base: bases.contains(&v.id),
                snapshots: volume_snapshots.contains(&v.id)
                    || users.iter().any(|vm| vm_snapshots.contains(&vm.id)),
                kept: crate::ft_api::keeper(&vms, v.id).is_some()
                    || v.labels.contains_key(crate::tasks::ft_protect::FT_VM_LABEL),
                live,
            };
            let block = block(v, &users, &tasks, &facts, now_secs)
                .or_else(|| refused.contains(&v.id).then_some(StorageBlock::Other));
            model.disks.push(Disk {
                id: v.id,
                name: v.name.clone(),
                place,
                bytes: v.status.allocated_bytes.unwrap_or(v.spec.size_bytes),
                size: v.spec.size_bytes,
                format: v.spec.format,
                linked: v.spec.base.is_some(),
                vm: users.first().map(|vm| vm.id),
                live,
                block,
            });
        }
        model.count_running(&tasks);
        Ok(model)
    }

    /// 풀 `pool`의 노드 `node` 자리(공유 풀이면 노드와 상관없다)
    pub(crate) fn place_of(&self, pool: &str, node: Option<Uuid>) -> Option<usize> {
        self.places
            .iter()
            .position(|p| p.pool_name == pool && (p.node.is_none() || p.node == node))
    }

    /// 진행 중인 디스크 이동을 이미 옮긴 것으로 센다.
    fn count_running(&mut self, tasks: &[Task]) {
        for t in tasks.iter().filter(|t| !t.status.state.is_finished()) {
            let TaskOp::VolumeMove { pool } = &t.spec.op else {
                continue;
            };
            let id = t.spec.target;
            let mut lane = id;
            for (vm, volumes) in &mut self.vm_pools {
                if let Some(at) = volumes.get_mut(&id) {
                    pool.clone_into(at);
                    lane = *vm;
                }
            }
            self.running.insert(lane);
            let Some(d) = self.disks.iter().find(|d| d.id == id).cloned() else {
                continue;
            };
            let Some(to) = self
                .place_of(pool, Some(t.spec.node))
                .filter(|to| *to != d.place)
            else {
                continue;
            };
            let cost = self.cost(&d, &self.places[to]);
            self.busy.extend([d.place, to]);
            self.places[d.place].used = self.places[d.place].used.saturating_sub(d.bytes);
            self.places[to].used = self.places[to].used.saturating_add(cost);
        }
    }
}

/// VM의 디스크 볼륨 이름(떼는 중인 것도)
fn disk_names(vm: &Vm) -> BTreeSet<&str> {
    let held = vm.status.hardware.iter().flat_map(|hw| &hw.disks);
    vm.spec
        .disks
        .iter()
        .map(|d| d.volume.as_str())
        .chain(held.map(|d| d.volume.as_str()))
        .collect()
}

/// VM이 켜져 있거나 꺼짐에 닿지 않았다(디스크 이동의 판단과 같다).
fn running(vm: &Vm) -> bool {
    vm.spec.power == PowerState::Running
        || !matches!(vm.status.phase, VmPhase::Stopped | VmPhase::Failed)
}

/// 볼륨 하나의 딸린 사실
struct Facts {
    /// 연결 복제의 기반이다.
    base: bool,
    snapshots: bool,
    /// 이중화의 보조가 쥔 볼륨이다.
    kept: bool,
    live: bool,
}

/// 디스크를 옮길 수 없는 까닭(첫 것)
fn block(
    v: &Volume,
    users: &[&Vm],
    tasks: &[Task],
    facts: &Facts,
    now_secs: u64,
) -> Option<StorageBlock> {
    if v.spec.content == VolumeContent::Iso {
        return Some(StorageBlock::Iso);
    }
    if v.status.phase != VolumePhase::Ready || v.status.incoming {
        return Some(StorageBlock::Busy);
    }
    if v.spec.shared {
        return Some(StorageBlock::Shared);
    }
    if facts.base {
        return Some(StorageBlock::Base);
    }
    if facts.snapshots {
        return Some(StorageBlock::Snapshots);
    }
    if facts.kept
        || users
            .iter()
            .any(|vm| vm.spec.ft.is_some() || vm.status.ft.is_some())
    {
        return Some(StorageBlock::FaultTolerance);
    }
    if users.iter().any(|vm| !vm.spec.replication.is_empty()) {
        return Some(StorageBlock::Replication);
    }
    if v.spec.content == VolumeContent::Rootfs && facts.live {
        return Some(StorageBlock::Container);
    }
    let concerns =
        |t: &Task| t.spec.target == v.id || users.iter().any(|vm| vm.id == t.spec.target);
    if tasks
        .iter()
        .any(|t| !t.status.state.is_finished() && concerns(t))
        || users.iter().any(|vm| {
            vm.status.migration.is_some()
                || vm.status.live_restore.is_some()
                || vm.status.fleet_held()
        })
    {
        return Some(StorageBlock::Busy);
    }
    // 끝난 Task는 7일 남으므로 리더가 바뀌어도 안다. 실패·취소한 것도 센다(곧바로 다시 하지 않게).
    let recent = tasks.iter().any(|t| {
        t.spec.target == v.id
            && matches!(t.spec.op, TaskOp::VolumeMove { .. })
            && created(t.id).saturating_add(DISK_COOLDOWN.as_secs()) > now_secs
    });
    recent.then_some(StorageBlock::Recent)
}

/// UUIDv7 id에 담긴 만든 시각(유닉스 초)
fn created(id: Uuid) -> u64 {
    id.get_timestamp().map_or(0, |ts| ts.to_unix().0)
}

/// 풀 하나의 자리들(이름은 풀, 로컬 풀은 노드마다)
fn places(
    group: usize,
    pool: &StoragePool,
    nodes: &[Node],
    forecast: &[PoolForecast],
) -> Vec<Place> {
    let usable: Vec<&Node> = nodes
        .iter()
        .filter(|n| n.status.online && pool_usable_on(pool, n))
        .collect();
    let place = |node: Option<&Node>, at: Option<&Node>| {
        let state = at
            .and_then(|n| pool_state_on(pool, n))
            .filter(|s| s.total_bytes > 0);
        let growth = forecast
            .iter()
            .find(|f| f.id == pool.id && node.is_none_or(|n| n.name == f.node))
            .and_then(|f| daily_growth(&f.used.daily));
        let mut space = BTreeSet::new();
        if let (Some(s), Some(n)) = (state, at) {
            match &pool.spec.backend {
                // 데이터셋이 달라도 같은 zpool이면 같은 공간이다.
                PoolBackend::Zfs { dataset } => {
                    let zpool = dataset.split('/').next().unwrap_or_default();
                    space.insert(format!("zfs:{}:{zpool}", n.id));
                }
                _ => space.extend(s.device.as_ref().map(|d| format!("{}:{d}", n.id))),
            }
            space.extend(s.ceph_fsid.as_ref().map(|f| format!("ceph:{f}")));
            space.extend(s.shared_vg.as_ref().map(|g| format!("vg:{}", g.uuid)));
        }
        Place {
            group,
            pool: pool.id,
            pool_name: pool.name.clone(),
            node: node.map(|n| n.id),
            ready: state.is_some(),
            total: state.map_or(0, |s| s.total_bytes),
            used: state.map_or(0, |s| s.total_bytes.saturating_sub(s.available_bytes)),
            growth,
            backend: pool.spec.backend.clone(),
            backups: pool.spec.backups,
            folder: pool.spec.folder,
            wipe: wipe_strength(pool.spec.wipe_on_delete),
            nodes: usable.iter().map(|n| n.id).collect(),
            space,
        }
    };
    if is_shared(pool) {
        let at = usable
            .iter()
            .find(|n| pool_state_on(pool, n).is_some_and(|s| s.total_bytes > 0));
        return vec![place(None, at.copied())];
    }
    nodes
        .iter()
        .filter(|n| !n.spec.witness && pool_listed_on(pool, n.id))
        .map(|n| place(Some(n), usable.iter().find(|u| u.id == n.id).copied()))
        .collect()
}

/// 모든 노드가 공유 LVM의 qcow2를 안다(형식 판단 — 디스크 이동과 같다).
pub(crate) fn knows_lvm_qcow2(nodes: &[Node]) -> bool {
    nodes
        .iter()
        .all(|n| n.status.features.iter().any(|f| f == LVM_SHARED_QCOW2))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    fn place(pool: &str, total: u64, used: u64) -> Place {
        Place {
            group: 0,
            pool: Uuid::now_v7(),
            pool_name: pool.into(),
            node: Some(Uuid::nil()),
            ready: true,
            total: total * GIB,
            used: used * GIB,
            growth: None,
            backend: PoolBackend::Dir { path: "/x".into() },
            backups: false,
            folder: None,
            wipe: 0,
            nodes: [Uuid::nil()].into(),
            space: [pool.to_string()].into(),
        }
    }

    fn disk(name: &str, place: usize, gib: u64) -> Disk {
        Disk {
            id: Uuid::now_v7(),
            name: name.into(),
            place,
            bytes: gib * GIB,
            size: gib * GIB,
            format: ImageFormat::Qcow2,
            linked: false,
            vm: None,
            live: false,
            block: None,
        }
    }

    fn model(places: Vec<Place>, disks: Vec<Disk>) -> Model {
        Model {
            threshold: 80,
            days: 14,
            places,
            disks,
            ..Model::default()
        }
    }

    /// 고른 디스크 이름(여럿이면 `+`)과 대상 풀
    fn picks(m: &Model, plan: &Plan) -> Vec<(String, String)> {
        plan.moves
            .iter()
            .map(|p| {
                let names: Vec<&str> = p.disks.iter().map(|d| m.disks[*d].name.as_str()).collect();
                (names.join("+"), m.places[p.to].pool_name.clone())
            })
            .collect()
    }

    /// 디스크 `disks`를 VM 하나에 붙인다.
    fn attach(m: &mut Model, disks: &[usize]) {
        let vm = Uuid::now_v7();
        for i in disks {
            m.disks[*i].vm = Some(vm);
            let pool = m.places[m.disks[*i].place].pool_name.clone();
            m.vm_pools
                .entry(vm)
                .or_default()
                .insert(m.disks[*i].id, pool);
        }
    }

    fn pick(m: &Model) -> Vec<(String, String)> {
        picks(m, &m.plan(MAX_MOVES, true))
    }

    fn to(disk: &str, pool: &str) -> (String, String) {
        (disk.into(), pool.into())
    }

    /// 문턱 아래면 아무것도 하지 않고, 넘으면 혼자 채우는 가장 작은 디스크를 가장 빈 풀로 옮긴다.
    #[test]
    fn the_smallest_disk_that_is_enough_moves_to_the_emptiest_pool() {
        let disks = vec![disk("big", 0, 40), disk("mid", 0, 12), disk("small", 0, 3)];
        let calm = model(
            vec![place("a", 100, 79), place("b", 100, 10)],
            disks.clone(),
        );
        assert_eq!(calm.plan(MAX_MOVES, true).moves, []);
        let m = model(
            vec![
                place("a", 100, 85),
                place("b", 100, 30),
                place("c", 100, 10),
            ],
            disks,
        );
        // 85 → 75 % 아래까지 10 GiB가 모자란다.
        let plan = m.plan(MAX_MOVES, true);
        assert_eq!(picks(&m, &plan), [to("mid", "c")]);
        let mv = &plan.moves[0];
        assert_eq!(
            (mv.from_before, mv.from_after, mv.to_before, mv.to_after),
            (850, 730, 100, 220)
        );
        assert_eq!(plan.after, [73 * GIB, 30 * GIB, 22 * GIB]);
        assert_eq!(plan.short, [0, 0, 0]);
    }

    /// 혼자 채우는 디스크가 없으면 가장 큰 것부터 여럿을 옮긴다.
    #[test]
    fn several_disks_move_when_none_is_enough() {
        let m = model(
            vec![place("a", 100, 90), place("b", 100, 10)],
            vec![disk("x", 0, 6), disk("y", 0, 8), disk("z", 0, 2)],
        );
        // 15 GiB: y(8) → 남은 7에 x(6) → 남은 1에 z(2)
        assert_eq!(pick(&m), [to("y", "b"), to("x", "b"), to("z", "b")]);
        assert_eq!(m.plan(1, true).moves.len(), 1);
        assert_eq!(m.plan(1, true).short[0], 7 * GIB);
    }

    /// 옮긴 뒤의 자리에서는 다시 셈해도 옮길 것이 없다(되돌아가지 않는다).
    #[test]
    fn a_planned_layout_is_stable() {
        let mut m = model(
            vec![place("a", 100, 95), place("b", 100, 60)],
            (0..20).map(|i| disk(&format!("d{i}"), 0, 4)).collect(),
        );
        m.places[0].growth = Some(GIB / 2);
        let plan = m.plan(MAX_MOVES, true);
        assert!(!plan.moves.is_empty());
        for p in &plan.moves {
            m.disks[p.disks[0]].place = p.to;
        }
        for (p, after) in m.places.iter_mut().zip(&plan.after) {
            p.used = *after;
        }
        // 받은 자리(b)는 문턱을 넘지 않고 도로 보내지 않는다.
        assert_eq!(m.pressure(&m.places[1], m.places[1].used), None);
        assert!(m.plan(MAX_MOVES, true).moves.iter().all(|p| p.to != 0));
    }

    /// 사용률은 낮아도 `days`일 안에 가득 차면 미리 옮긴다. 곧 찰 자리는 받지 않는다.
    #[test]
    fn a_pool_filling_within_the_days_is_relieved_early() {
        let mut m = model(
            vec![place("a", 100, 60), place("b", 100, 20)],
            vec![disk("x", 0, 30)],
        );
        m.places[0].growth = Some(4 * GIB);
        assert_eq!(m.places[0].full_in_days(m.places[0].used), Some(10));
        assert_eq!(
            m.pressure(&m.places[0], m.places[0].used),
            Some(StoragePressure::Filling)
        );
        // 14일 뒤 116 GiB → 95 GiB까지 21 GiB
        assert_eq!(pick(&m), [to("x", "b")]);
        m.places[1].growth = Some(5 * GIB);
        let plan = m.plan(MAX_MOVES, true);
        assert_eq!(plan.moves, []);
        assert!(plan.no_room[0]);
        // 0이면 사용률만 본다.
        m.days = 0;
        assert_eq!(m.pressure(&m.places[0], m.places[0].used), None);
    }

    /// 계단(디스크를 옮겨 받음·지움)은 하루 증가가 아니다. 자료가 14일보다 적으면 모른다.
    #[test]
    fn a_step_in_the_history_is_not_growth() {
        let days = |v: &[Option<f64>]| -> Vec<DayValue> {
            v.iter()
                .enumerate()
                .map(|(i, v)| DayValue {
                    t: i as i64 * DAY_MS,
                    value: *v,
                })
                .collect()
        };
        let steady: Vec<_> = (0..28).map(|i| Some(1000.0 + 10.0 * i as f64)).collect();
        assert_eq!(daily_growth(&days(&steady)), Some(10 << 20));
        let step = |at: usize, by: f64| -> Vec<_> {
            steady
                .iter()
                .enumerate()
                .map(|(i, v)| v.map(|v| if i >= at { v + by } else { v }))
                .collect()
        };
        assert_eq!(daily_growth(&days(&step(14, 5000.0))), Some(10 << 20));
        assert_eq!(daily_growth(&days(&step(20, -900.0))), Some(10 << 20));
        let falling: Vec<_> = (0..28).map(|i| Some(1000.0 - i as f64)).collect();
        assert_eq!(daily_growth(&days(&falling)), Some(0));
        assert_eq!(daily_growth(&days(&steady[..13])), None);
        assert_eq!(daily_growth(&days(&steady[..14])), Some(10 << 20));
        // 모르는 날의 양쪽은 쌍이 아니다.
        let mut gap = steady[..14].to_vec();
        gap[5] = None;
        assert_eq!(daily_growth(&days(&gap)), None);
    }

    /// 받을 수 없는 자리: 같은 공간, 다른 폴더·묶음·노드, 백업 풀, 약한 지우기 정책, 준비 안 됨, 형식이 바뀜, 자리 모자람
    #[test]
    fn places_that_cannot_take_the_disk_are_skipped() {
        let base = model(
            vec![place("a", 100, 90), place("b", 100, 10)],
            vec![disk("x", 0, 20)],
        );
        assert_eq!(pick(&base), [to("x", "b")]);
        let refused = |f: &dyn Fn(&mut Model)| {
            let mut m = base.clone();
            f(&mut m);
            let plan = m.plan(MAX_MOVES, true);
            assert_eq!(plan.moves, []);
            assert_eq!(plan.short[0], 15 * GIB);
            assert!(plan.no_room[0]);
        };
        refused(&|m| m.places[1].space = ["a".to_string()].into());
        refused(&|m| m.places[1].folder = Some(Uuid::now_v7()));
        refused(&|m| m.places[1].group = 1);
        refused(&|m| m.places[1].node = Some(Uuid::now_v7()));
        refused(&|m| m.places[1].backups = true);
        refused(&|m| m.places[0].wipe = 2);
        refused(&|m| m.places[1].ready = false);
        refused(&|m| m.places[1].total = 30 * GIB);
        refused(&|m| {
            m.places[1].backend = PoolBackend::Zfs {
                dataset: "tank/vm".into(),
            }
        });
    }

    /// 공유 풀의 디스크는 로컬 풀로 가지 않고, 원본 풀을 쓰는 노드가 모두 닿는 공유 풀로만 간다. 로컬 → 공유는 된다.
    #[test]
    fn a_shared_disk_never_moves_to_a_local_pool() {
        let (n1, n2) = (Uuid::now_v7(), Uuid::now_v7());
        let shared = |mut p: Place, nodes: &[Uuid]| {
            p.node = None;
            p.nodes = nodes.iter().copied().collect();
            p
        };
        let local = |mut p: Place, n: Uuid| {
            p.node = Some(n);
            p.nodes = [n].into();
            p
        };
        let mut m = model(
            vec![
                shared(place("a", 100, 90), &[n1, n2]),
                local(place("b", 100, 0), n1),
                shared(place("c", 100, 10), &[n1]),
            ],
            vec![disk("x", 0, 20)],
        );
        assert_eq!(pick(&m), []);
        m.places[2].nodes = [n1, n2].into();
        assert_eq!(pick(&m), [to("x", "c")]);
        let m = model(
            vec![
                local(place("a", 100, 90), n1),
                shared(place("c", 100, 10), &[n1, n2]),
            ],
            vec![disk("x", 0, 20)],
        );
        assert_eq!(pick(&m), [to("x", "c")]);
    }

    /// 공유 LVM은 LV를 가상 크기만큼 잡고, 연결 복제는 평탄화되어 커진다.
    #[test]
    fn the_target_needs_the_size_it_will_take() {
        let mut m = model(
            vec![place("a", 100, 90), place("b", 100, 10)],
            vec![disk("x", 0, 20)],
        );
        m.disks[0].size = 70 * GIB;
        assert_eq!(m.plan(MAX_MOVES, true).moves[0].bytes, 20 * GIB);
        m.disks[0].linked = true;
        assert_eq!(m.plan(MAX_MOVES, true).moves, []);
        m.disks[0].size = 40 * GIB;
        let plan = m.plan(MAX_MOVES, true);
        assert_eq!(plan.moves[0].bytes, 40 * GIB);
        assert_eq!(plan.after, [70 * GIB, 50 * GIB]);
    }

    /// 디스크가 여럿인 VM은 그 자리의 디스크를 함께 옮긴다. 하나만 옮기는 것은 다른 것이 없을 때만이고 표시한다.
    #[test]
    fn the_disks_of_a_vm_move_together() {
        let mut m = model(
            vec![place("a", 100, 90), place("b", 100, 10)],
            vec![disk("os", 0, 10), disk("data", 0, 17), disk("free", 0, 40)],
        );
        attach(&mut m, &[0, 1]);
        // 혼자 채우는 가장 작은 것: 27 GiB(os+data) < 40 GiB(free). data 하나(17)면 채우지만 VM을 갈라놓는다.
        let plan = m.plan(MAX_MOVES, true);
        assert_eq!(picks(&m, &plan), [to("os+data", "b")]);
        assert!(!plan.moves[0].splits_vm);
        assert_eq!(plan.moves[0].bytes, 27 * GIB);
        // os를 옮길 수 없으면 함께 옮기지 못한다.
        m.disks[0].block = Some(StorageBlock::Shared);
        assert_eq!(pick(&m), [to("free", "b")]);
        m.disks[2].block = Some(StorageBlock::Snapshots);
        let plan = m.plan(MAX_MOVES, true);
        assert_eq!(picks(&m, &plan), [to("data", "b")]);
        assert!(plan.moves[0].splits_vm);
        assert_eq!(m.startable(&plan, 2), Vec::<usize>::new());
        let blocked = |reason, gib| StorageBlocked {
            reason,
            count: 1,
            bytes: gib * GIB,
        };
        assert_eq!(
            m.blocked(0),
            [
                blocked(StorageBlock::Snapshots, 40),
                blocked(StorageBlock::Shared, 10)
            ]
        );
    }

    /// 흩어진 디스크를 모으는 이동은 갈라놓기가 아니다.
    #[test]
    fn gathering_the_disks_of_a_vm_is_not_a_split() {
        let mut m = model(
            vec![place("a", 100, 90), place("b", 100, 10)],
            vec![disk("os", 1, 10), disk("data", 0, 17)],
        );
        attach(&mut m, &[0, 1]);
        let plan = m.plan(MAX_MOVES, true);
        assert_eq!(picks(&m, &plan), [to("data", "b")]);
        assert!(!plan.moves[0].splits_vm);
        assert_eq!(m.startable(&plan, 2), [0]);
    }

    /// `auto`: 옮기는 VM은 클러스터에 둘까지, 자리 하나에는 하나만. 진행 중인 이동의 자리는 쉰다.
    #[test]
    fn auto_starts_one_move_per_place() {
        let mut m = model(
            vec![
                place("a", 100, 90),
                place("b", 100, 10),
                place("c", 100, 90),
                place("d", 100, 12),
                place("e", 100, 90),
                place("f", 100, 14),
            ],
            vec![
                disk("a1", 0, 8),
                disk("a2", 0, 8),
                disk("c1", 2, 16),
                disk("e1", 4, 16),
            ],
        );
        // 짝(a·b, c·d, e·f)끼리만 옮기게 묶음을 나눈다.
        for (i, p) in m.places.iter_mut().enumerate() {
            p.group = i / 2;
        }
        let plan = m.plan(MAX_MOVES, true);
        assert_eq!(
            picks(&m, &plan),
            [to("a1", "b"), to("a2", "b"), to("c1", "d"), to("e1", "f")]
        );
        assert_eq!(m.startable(&plan, 2), [0, 2]);
        assert_eq!(m.startable(&plan, 3), [0, 2, 3]);
        m.running.insert(Uuid::now_v7());
        m.busy.insert(0);
        assert_eq!(m.startable(&plan, 2), [2]);
        // 앞의 이동이 비워 줄 자리를 믿고 시작하지 않는다.
        m.places[3].used = 74 * GIB;
        assert_eq!(m.startable(&plan, 2), [3]);
    }

    /// 비울 크기의 2 %보다 작은 디스크는 옮기지 않고, 못 비운 크기를 남긴다.
    #[test]
    fn tiny_disks_are_not_worth_moving() {
        let mut m = model(
            vec![place("a", 1000, 900), place("b", 1000, 0)],
            vec![disk("x", 0, 2), disk("y", 0, 3)],
        );
        let plan = m.plan(MAX_MOVES, true);
        assert_eq!(picks(&m, &plan), [to("y", "b")]);
        assert_eq!(plan.short[0], 147 * GIB);
        assert!(
            !plan.no_room[0],
            "no candidate is left, room is not the reason"
        );
        m.disks.clear();
        assert_eq!(m.plan(MAX_MOVES, true).short[0], 150 * GIB);
    }

    #[test]
    fn permille_and_growth_do_not_overflow() {
        assert_eq!(permille(u64::MAX, u64::MAX), 1000);
        assert_eq!(permille(5, 0), 0);
        let mut m = model(vec![place("a", 100, 10), place("b", 100, 10)], vec![]);
        m.places[0].growth = Some(u64::MAX);
        assert_eq!(m.places[0].full_in_days(m.places[0].used), Some(0));
        assert_eq!(m.plan(MAX_MOVES, true).short[0], 10 * GIB);
    }
}
