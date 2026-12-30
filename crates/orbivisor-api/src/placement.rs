//! 배치 규칙과 HA 그룹의 계산(설계 §8). 처음 놓기, HA 복구, 비우기(그리고 계획 53의 균형 조정기)가 같은
//! 조건·점수를 쓴다.
//!
//! "자리 잡은 VM"은 `spec.power == Running`이고 `spec.node`가 있는 VM이다. 마이그레이션 중이면 원본과 대상
//! (`status.migration.node`) 둘 다 차지한다. [`Assign`]이 이것을 덮어쓴다(복구 중 옮긴 VM, 함께 옮기는 묶음).

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use orbivisor_types::gpu::{ReserveEffect, Strictness, reserve_effect};
use orbivisor_types::hotplug;
use orbivisor_types::node::Node;
use orbivisor_types::overcommit::vm_shared_vcpus;
use orbivisor_types::placement::{DEFAULT_WEIGHT, HaGroup, PlacementRule, RuleKind};
use orbivisor_types::reclaim;
use orbivisor_types::vm::{PowerState, Vm};
use uuid::Uuid;

use crate::scheduler::{Inventory, small_memory_mib, vm_fits, vm_small_mib};
use crate::score::{self, Scorer, node_use};

/// 자리 덮어쓰기: VM id → 그 VM이 차지한 노드(None이면 자리 잡지 않은 것으로 본다).
///
/// [`Assign::indexed`]로 만들면 그 `Inventory`의 노드별 메모리 합과 VM 찾기 표를 함께 들고 다녀, 후보마다 VM 전체를 훑던
/// 셈([`allocated_mib`]·[`score_with`]의 남은 메모리·[`crate::score::node_use`])을 덮어쓴 VM 수만큼으로 줄인다(계획 81 —
/// 큰 클러스터의 미리 고르기). 결과는 표 없이 셀 때와 같다(정수 합). 표는 그 `Inventory`가 바뀌지 않는 동안에만 쓴다.
#[derive(Debug, Clone, Default)]
pub struct Assign(BTreeMap<Uuid, Option<Uuid>>, Option<Arc<Sums>>);

impl PartialEq for Assign {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for Assign {}

/// [`Assign::indexed`]의 표: 덮어쓰지 않은 자리(`spec.node`, 켜짐)로 센 노드별 합과 VM id → `inv.vms`의 순번(첫 것)
#[derive(Debug, Default)]
struct Sums {
    /// [`hotplug::allocated_memory_mib`]의 합
    allocated: BTreeMap<Uuid, u64>,
    /// [`vm_small_mib`]의 합
    small: BTreeMap<Uuid, u64>,
    /// 오버커밋 한도의 셈(계획 86): 차지한 노드마다([`occupied`] — 마이그레이션 중이면 원본·대상 둘 다) 공유 vCPU와
    /// [`vm_small_mib`]의 합
    occupied_vcpus: BTreeMap<Uuid, u64>,
    occupied_small: BTreeMap<Uuid, u64>,
    /// 보장 메모리([`Load::guaranteed_mib`], 계획 188)의 합
    occupied_guaranteed: BTreeMap<Uuid, u64>,
    index: BTreeMap<Uuid, usize>,
}

impl Assign {
    /// 이 `Inventory`의 노드별 합을 미리 센 빈 덮어쓰기. `inv`가 바뀌지 않는 동안에만 쓴다.
    pub fn indexed(inv: &Inventory) -> Self {
        let mut sums = Sums::default();
        for (i, v) in inv.vms.iter().enumerate() {
            sums.index.entry(v.id).or_insert(i);
            let none = Assign::default();
            let second = ft_secondary(v).filter(|n| Some(*n) != v.spec.node);
            for node in v.spec.node.iter().chain(&second) {
                let l = load_on(v, *node, &none, false);
                *sums.allocated.entry(*node).or_default() += l.allocated_mib;
                *sums.small.entry(*node).or_default() += l.small_mib;
            }
            let mut seats = occupied(v, &none);
            seats.extend(second.filter(|n| !seats.contains(n)));
            for node in seats {
                let l = load_on(v, node, &none, true);
                *sums.occupied_vcpus.entry(node).or_default() += l.vcpus;
                *sums.occupied_small.entry(node).or_default() += l.small_mib;
                *sums.occupied_guaranteed.entry(node).or_default() += l.guaranteed_mib;
            }
        }
        Self(BTreeMap::new(), Some(Arc::new(sums)))
    }

    /// 이 VM이 이 노드 하나에 자리 잡은 것으로 본다.
    pub fn place(&mut self, vm: Uuid, node: Uuid) {
        self.0.insert(vm, Some(node));
    }

    /// 이 VM을 자리 잡지 않은 것으로 본다.
    pub fn unplace(&mut self, vm: Uuid) {
        self.0.insert(vm, None);
    }

    /// 표가 있으면 덮어쓴 VM과 그 자리(`inv`에 없는 VM은 뺀다, id 차례)
    pub(crate) fn indexed_vms<'a>(
        &'a self,
        inv: &'a Inventory,
    ) -> Option<impl Iterator<Item = (&'a Vm, Option<Uuid>)> + 'a> {
        let sums = self.1.as_ref()?;
        Some(
            self.0
                .iter()
                .filter_map(move |(id, placed)| Some((&inv.vms[*sums.index.get(id)?], *placed))),
        )
    }

    /// 표가 있으면 노드 `node`에 자리 잡은 VM(`skip` 빼고, 덮어쓰기를 따름)의 합: `f`는 VM 하나의 몫, `base`는 표의 합.
    /// `both`면 마이그레이션 중인 VM을 대상에도 센다([`occupied`] — 오버커밋 한도의 셈).
    fn sum_on(
        &self,
        inv: &Inventory,
        node: &Node,
        skip: &[Uuid],
        both: bool,
        f: impl Fn(&Load) -> u64,
        base: impl Fn(&Sums) -> u64,
    ) -> Option<u64> {
        let sums = self.1.as_ref()?;
        let mut total = base(sums);
        let none = Assign::default();
        for id in self.0.keys() {
            let Some(&i) = sums.index.get(id) else {
                continue;
            };
            let v = &inv.vms[i];
            total -= f(&load_on(v, node.id, &none, both));
            total += f(&load_on(v, node.id, self, both));
        }
        let mut skipped: Vec<&Uuid> = skip.iter().collect();
        skipped.sort();
        skipped.dedup();
        for id in skipped {
            if let Some(&i) = sums.index.get(id) {
                total -= f(&load_on(&inv.vms[i], node.id, self, both));
            }
        }
        Some(total)
    }

    /// 덮어쓴 VM과 그 자리
    pub fn iter(&self) -> impl Iterator<Item = (Uuid, Option<Uuid>)> + '_ {
        self.0.iter().map(|(vm, node)| (*vm, *node))
    }
}

/// VM의 FT 보조가 자리를 잡은(잡을) 노드(계획 177): 기록의 짝, 없으면 정해 둔 노드
pub(crate) fn ft_secondary(vm: &Vm) -> Option<Uuid> {
    let wish = vm.spec.ft.as_ref()?;
    let pair = vm.status.ft.as_ref().and_then(|ft| ft.secondary);
    pair.or(wish.secondary_node)
}

/// VM이 노드에서 차지하는 자리
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Seat {
    Main,
    /// FT 보조
    Second,
}

/// `vm`이 노드 `node`에서 켜지기로 됐거나([`Assign`]을 따름, `both`면 마이그레이션 대상도) 그곳에 보조를 두는지
pub(crate) fn seat_on(vm: &Vm, node: Uuid, assign: &Assign, both: bool) -> Option<Seat> {
    let running = vm.spec.power == PowerState::Running;
    let (at, to) = match assign.0.get(&vm.id) {
        Some(placed) => (*placed, None),
        None => (
            vm.spec.node.filter(|_| running),
            vm.status.migration.as_ref().filter(|_| both && running),
        ),
    };
    if at == Some(node) || (at.is_some() && to.is_some_and(|m| m.node == node)) {
        return Some(Seat::Main);
    }
    (running && ft_secondary(vm) == Some(node)).then_some(Seat::Second)
}

/// VM 하나가 노드에서 쓰는 몫
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Load {
    /// 공유 vCPU
    pub vcpus: u64,
    /// 보통 메모리([`vm_small_mib`])
    pub small_mib: u64,
    /// 할당 메모리([`hotplug::allocated_memory_mib`])
    pub allocated_mib: u64,
    /// 보통 메모리 가운데 회수하지 않는 몫([`reclaim::guarantee_mib`], 계획 188)
    pub guaranteed_mib: u64,
}

impl Load {
    /// 보조는 체크포인트의 사본을 하나 더 둔다. 손님의 메모리가 hugepages여도 사본은 보통 메모리다.
    pub fn of(vm: &Vm, seat: Seat) -> Self {
        let allocated = u64::from(hotplug::allocated_memory_mib(vm));
        let copy = match seat {
            Seat::Main => 0,
            Seat::Second => allocated,
        };
        let small = u64::from(vm_small_mib(vm));
        Self {
            vcpus: u64::from(vm_shared_vcpus(vm)),
            small_mib: small + copy,
            allocated_mib: allocated + copy,
            guaranteed_mib: small.min(u64::from(reclaim::guarantee_mib(
                &vm.spec,
                vm.status.hardware.as_ref(),
            ))) + copy,
        }
    }
}

/// `vm`이 노드 `node`에서 쓰는 몫([`seat_on`]). 자리가 없으면 0이다.
pub(crate) fn load_on(vm: &Vm, node: Uuid, assign: &Assign, both: bool) -> Load {
    seat_on(vm, node, assign, both).map_or_else(Load::default, |seat| Load::of(vm, seat))
}

/// 이 VM이 도는(돌) 노드. FT 보조의 노드는 들지 않는다([`seat_on`])
pub(crate) fn occupied(vm: &Vm, assign: &Assign) -> Vec<Uuid> {
    if let Some(node) = assign.0.get(&vm.id) {
        return node.iter().copied().collect();
    }
    let Some(node) = vm
        .spec
        .node
        .filter(|_| vm.spec.power == PowerState::Running)
    else {
        return Vec::new();
    };
    let mut nodes = vec![node];
    if let Some(m) = &vm.status.migration
        && m.node != node
    {
        nodes.push(m.node);
    }
    nodes
}

/// 놓을 수 있는 노드 하나와 그 점수
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub node: Uuid,
    /// HA 그룹에서 이 노드의 우선순위(그룹 VM만). 그룹 밖 노드와 그룹 없는 VM은 None(가장 낮음)이다.
    pub priority: Option<u32>,
    /// soft 규칙 벌점의 합
    pub penalty: u32,
    /// 부하 점수([`score::score`], 클수록 나음)
    pub score: i64,
    /// VM의 USB 장치가 꽂힌 노드(계획 187 — 장치의 통신이 노드 사이로 가지 않는다)
    pub usb: bool,
    /// 실행하기로 된 다른 VM에 배정되지 않은 메모리(비우기의 메모리 확인)
    pub free_mib: i64,
}

/// 나은 후보가 앞(`Less`): 우선순위 높은 것 → 벌점 적은 것 → 점수 큰 것 → USB 장치가 꽂힌 것 → 메모리 많은 것 → id 작은 것.
/// soft 벌점(1~100 단위)은 사용률 점수(0~2)보다 늘 커서 앞 순위로 둔다.
pub fn compare(a: &Candidate, b: &Candidate) -> Ordering {
    b.priority
        .cmp(&a.priority)
        .then(a.penalty.cmp(&b.penalty))
        .then(b.score.cmp(&a.score))
        .then(b.usb.cmp(&a.usb))
        .then(b.free_mib.cmp(&a.free_mib))
        .then(a.node.cmp(&b.node))
}

/// 가장 나은 후보
pub fn best(candidates: &[Candidate]) -> Option<Candidate> {
    candidates.iter().copied().min_by(compare)
}

/// [`candidates_with`]와 같되 부하를 모른다(할당 메모리만 본다).
pub fn candidates(vm: &Vm, inv: &Inventory, assign: &Assign) -> Vec<Candidate> {
    candidates_with(vm, inv, assign, &Scorer::default())
}

/// 노드 조건([`vm_fits`] — 전용 CPU·hugepages는 `assign`을 따름)에 맞고 hard 규칙을 어기지 않는 노드들(나은 것부터)
pub fn candidates_with(
    vm: &Vm,
    inv: &Inventory,
    assign: &Assign,
    scorer: &Scorer,
) -> Vec<Candidate> {
    let mut found: Vec<Candidate> = inv
        .nodes
        .iter()
        .filter(|n| vm_fits(vm, inv, n, assign).is_ok())
        .filter(|n| hard_violations(vm, n, inv, assign).is_empty())
        .map(|n| score_with(vm, n, inv, assign, scorer))
        .collect();
    level_scores(&mut found, scorer);
    found.sort_by(compare);
    found
}

/// 이 노드들 가운데 신선한 부하 요약이 있는 노드가 하나도 없다: `balance` 점수를 쓰지 않는다([`level_scores`]).
/// `pack`은 할당 메모리만으로도 모으므로 그대로 쓴다(부하를 보기 전의 순서가 없다).
pub fn unscored(scorer: &Scorer, nodes: impl IntoIterator<Item = Uuid>) -> bool {
    scorer.policy == orbivisor_types::settings::PlacementPolicy::Balance
        && !nodes
            .into_iter()
            .any(|n| scorer.loads.nodes.contains_key(&n))
}

/// 후보 가운데 신선한 부하 요약이 있는 노드가 하나도 없으면([`unscored`]) 점수를 모두 0으로 둔다. 그러면 순서가 남은
/// 메모리(`free_mib`)로 정해져 부하를 보기 전과 같다(요약이 없는 노드끼리 사용률 비율로 견주지 않는다). 요약이 있는
/// 노드가 하나라도 있으면 요약이 없는 노드는 그 노드들의 평균 CPU로 본다.
pub fn level_scores(found: &mut [Candidate], scorer: &Scorer) {
    if unscored(scorer, found.iter().map(|c| c.node)) {
        found.iter_mut().for_each(|c| c.score = 0);
    }
}

/// [`score_with`]와 같되 부하를 모른다.
pub fn score(vm: &Vm, node: &Node, inv: &Inventory, assign: &Assign) -> Candidate {
    score_with(vm, node, inv, assign, &Scorer::default())
}

/// VM을 이 노드에 둘 때의 점수(노드 조건과 hard 규칙은 보지 않는다). 비우기가 묶음의 대상을 고를 때도 쓴다.
pub fn score_with(
    vm: &Vm,
    node: &Node,
    inv: &Inventory,
    assign: &Assign,
    scorer: &Scorer,
) -> Candidate {
    let after = node_use(node, inv, assign, scorer.loads, Some(vm), None);
    Candidate {
        node: node.id,
        priority: group(vm, inv).and_then(|g| g.spec.priority(&node.name, &inv.node_groups)),
        penalty: soft(vm, node, inv, assign).0,
        score: score::score(after, scorer.policy),
        usb: vm.spec.usb.iter().any(|u| u.node == node.id),
        free_mib: free_mib(vm, node, inv, assign),
    }
}

/// VM을 이 노드에 두면 어기는 hard 규칙의 이름(이름 순). restricted HA 그룹 밖이면 `ha-group:<이름>`.
pub fn hard_violations(vm: &Vm, node: &Node, inv: &Inventory, assign: &Assign) -> Vec<String> {
    let mut names = BTreeSet::new();
    for rule in rules_of(vm, inv).filter(|r| r.spec.kind.is_hard()) {
        let broken = match rule.spec.kind {
            RuleKind::Affinity => others(vm, rule, inv, assign).any(|n| n != node.id),
            RuleKind::AntiAffinity => others(vm, rule, inv, assign).any(|n| n == node.id),
            RuleKind::NodeAffinity => {
                !rule
                    .spec
                    .has_node(&node.name, &node.labels, &inv.node_groups)
            }
            RuleKind::NodeAntiAffinity => {
                rule.spec
                    .has_node(&node.name, &node.labels, &inv.node_groups)
            }
            _ => false,
        };
        if broken {
            names.insert(rule.name.clone());
        }
    }
    if let Some(g) = group(vm, inv)
        && g.spec.restricted
        && g.spec.priority(&node.name, &inv.node_groups).is_none()
    {
        names.insert(format!("ha-group:{}", g.name));
    }
    names.into_iter().collect()
}

/// VM을 이 노드에 두면 벌점이 생기는 soft 규칙의 이름(이름 순)
pub fn soft_violations(vm: &Vm, node: &Node, inv: &Inventory, assign: &Assign) -> Vec<String> {
    soft(vm, node, inv, assign).1
}

/// VM을 이 노드에 둘 때의 soft 벌점 합([`Candidate::penalty`])
pub fn soft_penalty(vm: &Vm, node: &Node, inv: &Inventory, assign: &Assign) -> u32 {
    soft(vm, node, inv, assign).0
}

/// VM을 이 노드에 둘 때 soft 벌점이 생긴 노드 그룹 아끼기(`reserve:<그룹>`, 계획 94-5 — 균형 조정의 규칙 바로잡기가 본다)
pub fn reserve_penalties(vm: &Vm, node: &Node, inv: &Inventory, assign: &Assign) -> Vec<String> {
    if inv.node_groups.is_empty() {
        return Vec::new();
    }
    soft(vm, node, inv, assign)
        .1
        .into_iter()
        .filter(|r| r.starts_with("reserve:"))
        .collect()
}

/// HA 그룹에서 이 노드의 우선순위([`Candidate::priority`])
pub fn priority(vm: &Vm, node: &Node, inv: &Inventory) -> Option<u32> {
    group(vm, inv).and_then(|g| g.spec.priority(&node.name, &inv.node_groups))
}

/// soft 벌점의 합과 벌점이 생긴 규칙 이름
fn soft(vm: &Vm, node: &Node, inv: &Inventory, assign: &Assign) -> (u32, Vec<String>) {
    let mut total = 0;
    let mut names = BTreeSet::new();
    for rule in rules_of(vm, inv).filter(|r| !r.spec.kind.is_hard()) {
        let count = |on: bool| {
            others(vm, rule, inv, assign)
                .filter(|n| (*n == node.id) == on)
                .count()
        };
        let units = match rule.spec.kind {
            RuleKind::SoftAffinity => count(false),
            RuleKind::SoftAntiAffinity => count(true),
            RuleKind::SoftNodeAffinity => usize::from(!rule.spec.has_node(
                &node.name,
                &node.labels,
                &inv.node_groups,
            )),
            RuleKind::SoftNodeAntiAffinity => usize::from(rule.spec.has_node(
                &node.name,
                &node.labels,
                &inv.node_groups,
            )),
            _ => 0,
        };
        if units > 0 {
            total += rule.spec.weight() * units as u32;
            names.insert(rule.name.clone());
        }
    }
    // 계획 94: VM의 soft `placement.node_group` 밖 노드(`node-group:<이름>`, 벌점 50)와 soft 아끼기 그룹의 노드
    // (`reserve:<이름>`, 그룹의 `weight`). hard는 노드 조건([`crate::scheduler`]의 GPU 단계)이 거른다.
    if let Some(p) = &vm.spec.placement
        && let Some(g) = &p.node_group
        && p.mode == Strictness::Soft
        && !inv.in_node_group(g, node)
    {
        total += u32::from(DEFAULT_WEIGHT);
        names.insert(format!("node-group:{g}"));
    }
    let gpu_vm = !vm.spec.gpus.is_empty();
    for g in inv
        .node_groups
        .iter()
        .filter(|g| g.spec.reserve.is_some() && inv.in_node_group(&g.name, node))
    {
        let in_folder = inv.within_folder(vm.spec.folder, g.spec.folder);
        if let ReserveEffect::Penalty(w) = reserve_effect(&g.spec, gpu_vm, &vm.labels, in_folder) {
            total += w;
            names.insert(format!("reserve:{}", g.name));
        }
    }
    (total, names.into_iter().collect())
}

/// 켜진 hard `affinity` 규칙으로 이 VM과 묶인 다른 VM(바로 이웃만, 자리와 상관없이)
pub fn affinity_partners<'a>(vm: &Vm, inv: &'a Inventory) -> Vec<&'a Vm> {
    let rules: Vec<&PlacementRule> = rules_of(vm, inv)
        .filter(|r| r.spec.kind == RuleKind::Affinity)
        .collect();
    inv.vms
        .iter()
        .filter(|v| v.id != vm.id)
        .filter(|v| rules.iter().any(|r| r.spec.has_vm(&v.name, &v.labels)))
        .collect()
}

/// 이 VM이 든 켜진 규칙
fn rules_of<'a>(vm: &'a Vm, inv: &'a Inventory) -> impl Iterator<Item = &'a PlacementRule> {
    inv.rules
        .iter()
        .filter(move |r| r.spec.enabled && r.spec.has_vm(&vm.name, &vm.labels))
}

/// 규칙의 다른 구성원이 차지한 노드(구성원이 마이그레이션 중이면 둘)
fn others<'a>(
    vm: &'a Vm,
    rule: &'a PlacementRule,
    inv: &'a Inventory,
    assign: &'a Assign,
) -> impl Iterator<Item = Uuid> + 'a {
    inv.vms
        .iter()
        .filter(move |v| v.id != vm.id && rule.spec.has_vm(&v.name, &v.labels))
        .flat_map(move |v| occupied(v, assign))
}

/// HA 활성 VM의 HA 그룹
fn group<'a>(vm: &Vm, inv: &'a Inventory) -> Option<&'a HaGroup> {
    if !vm.spec.ha_active() {
        return None;
    }
    let name = vm.spec.ha.as_ref()?.group.as_ref()?;
    inv.groups.iter().find(|g| &g.name == name)
}

/// [`Inventory::free_memory_mib`]과 같되 [`Assign`]의 자리를 따른다(보통 메모리 — hugepages 풀과 hugepages VM은 빼고,
/// 오버커밋 한도가 있으면 할당 가능 메모리 기준 — [`Inventory::room`]).
fn free_mib(vm: &Vm, node: &Node, inv: &Inventory, assign: &Assign) -> i64 {
    inv.room(node, &[vm.id], assign).memory_mib
}

/// 한도 없는 남은 보통 메모리: 보통 메모리 − 실행하기로 된 VM(`skip` 빼고, [`Assign`]을 따름)의 [`vm_small_mib`]
pub(crate) fn small_free(node: &Node, inv: &Inventory, assign: &Assign, skip: &[Uuid]) -> i64 {
    let indexed = assign.sum_on(
        inv,
        node,
        skip,
        false,
        |l| l.small_mib,
        |s| s.small.get(&node.id).copied().unwrap_or_default(),
    );
    if let Some(used) = indexed {
        return small_memory_mib(node) as i64 - used as i64;
    }
    let used: u64 = inv
        .vms
        .iter()
        .filter(|v| !skip.contains(&v.id))
        .map(|v| load_on(v, node.id, assign, false).small_mib)
        .sum();
    small_memory_mib(node) as i64 - used as i64
}

/// 오버커밋 한도의 쓴 몫(계획 86): 노드를 차지한 VM(`skip` 빼고, [`occupied`] — [`Assign`]을 따르고 마이그레이션 중이면
/// 원본·대상 둘 다)의 공유 vCPU 합과 [`vm_small_mib`] 합
pub(crate) fn committed(
    node: &Node,
    inv: &Inventory,
    assign: &Assign,
    skip: &[Uuid],
) -> (u64, u64) {
    let vcpus = assign.sum_on(
        inv,
        node,
        skip,
        true,
        |l| l.vcpus,
        |s| s.occupied_vcpus.get(&node.id).copied().unwrap_or_default(),
    );
    let small = assign.sum_on(
        inv,
        node,
        skip,
        true,
        |l| l.small_mib,
        |s| s.occupied_small.get(&node.id).copied().unwrap_or_default(),
    );
    if let (Some(vcpus), Some(small)) = (vcpus, small) {
        return (vcpus, small);
    }
    inv.vms
        .iter()
        .filter(|v| !skip.contains(&v.id))
        .map(|v| load_on(v, node.id, assign, true))
        .fold((0, 0), |(c, m), l| (c + l.vcpus, m + l.small_mib))
}

/// 노드를 차지한 VM([`committed`]와 같은 자리)의 보장 메모리 합(계획 188)
pub(crate) fn guaranteed(node: &Node, inv: &Inventory, assign: &Assign, skip: &[Uuid]) -> u64 {
    let indexed = assign.sum_on(
        inv,
        node,
        skip,
        true,
        |l| l.guaranteed_mib,
        |s| {
            let sums = &s.occupied_guaranteed;
            sums.get(&node.id).copied().unwrap_or_default()
        },
    );
    indexed.unwrap_or_else(|| {
        let others = inv.vms.iter().filter(|v| !skip.contains(&v.id));
        others
            .map(|v| load_on(v, node.id, assign, true).guaranteed_mib)
            .sum()
    })
}

/// 이 노드에서 실행하기로 된 VM(`skip` 빼고, [`Assign`]의 자리를 따름)에 배정된 메모리의 합
pub fn allocated_mib(node: &Node, inv: &Inventory, assign: &Assign, skip: &[Uuid]) -> u64 {
    let indexed = assign.sum_on(
        inv,
        node,
        skip,
        false,
        |l| l.allocated_mib,
        |s| s.allocated.get(&node.id).copied().unwrap_or_default(),
    );
    if let Some(total) = indexed {
        return total;
    }
    inv.vms
        .iter()
        .filter(|v| !skip.contains(&v.id))
        .map(|v| load_on(v, node.id, assign, false).allocated_mib)
        .sum()
}

/// 이 노드에서 실행하기로 된 VM(`skip` 빼고, [`Assign`]의 자리를 따름) 가운데 `reported`(노드 부하 요약의 VM)에 없는 것의
/// 할당 메모리 합 — 요약 뒤에 놓였거나 아직 켜지는 중이라 요약의 사용 메모리에 들지 않은 것(계획 112, [`crate::score::node_use`])
pub(crate) fn unreported_mib(
    node: &Node,
    inv: &Inventory,
    assign: &Assign,
    skip: &[Uuid],
    reported: &BTreeMap<Uuid, orbivisor_types::placement::VmLoad>,
) -> u64 {
    let total = allocated_mib(node, inv, assign, skip);
    let mine = |v: &Vm| {
        if skip.contains(&v.id) {
            0
        } else {
            load_on(v, node.id, assign, false).allocated_mib
        }
    };
    let listed: u64 = match assign.1.as_ref() {
        Some(sums) => reported
            .keys()
            .filter_map(|id| sums.index.get(id))
            .map(|&i| mine(&inv.vms[i]))
            .sum(),
        None => inv
            .vms
            .iter()
            .filter(|v| reported.contains_key(&v.id))
            .map(mine)
            .sum(),
    };
    total.saturating_sub(listed)
}

/// 켜진 hard 규칙끼리의 모순(태그는 지금의 VM·노드 레이블로 푼다). 모순이 있으면 관련된 규칙 이름(이름
/// 순)이다:
/// (a) 같은 두 VM이 `affinity` 묶음(추이적)과 `anti-affinity`에 함께 있음,
/// (b) 한 `affinity` 묶음(규칙이 없는 VM은 혼자)의 허용 노드(구성원들의 `node-affinity` 교집합 −
/// `node-anti-affinity`, 위트니스 제외)가 비어 있음.
pub fn conflicts(rules: &[PlacementRule], inv: &Inventory) -> Result<(), Vec<String>> {
    let hard: Vec<&PlacementRule> = rules
        .iter()
        .filter(|r| r.spec.enabled && r.spec.kind.is_hard())
        .collect();
    let vms_of = |r: &PlacementRule| -> BTreeSet<String> {
        match &r.spec.vm_tag {
            Some(_) => inv
                .vms
                .iter()
                .filter(|v| r.spec.has_vm(&v.name, &v.labels))
                .map(|v| v.name.clone())
                .collect(),
            None => r.spec.vms.iter().cloned().collect(),
        }
    };
    let members: Vec<(&PlacementRule, BTreeSet<String>)> =
        hard.iter().map(|r| (*r, vms_of(r))).collect();

    // affinity 묶음: 이름 → 대표(union-find)
    let mut parent: BTreeMap<String, String> = BTreeMap::new();
    fn find(parent: &mut BTreeMap<String, String>, x: &str) -> String {
        let mut root = x.to_string();
        while let Some(p) = parent.get(&root).filter(|p| **p != root) {
            root = p.clone();
        }
        parent.insert(x.to_string(), root.clone());
        root
    }
    for (_, vms) in members
        .iter()
        .filter(|(r, _)| r.spec.kind == RuleKind::Affinity)
    {
        let mut it = vms.iter();
        if let Some(first) = it.next() {
            let root = find(&mut parent, first);
            for vm in it {
                let other = find(&mut parent, vm);
                parent.insert(other, root.clone());
            }
        }
    }
    // 묶음마다 그 묶음을 만든 affinity 규칙
    let mut joined: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (rule, vms) in members
        .iter()
        .filter(|(r, _)| r.spec.kind == RuleKind::Affinity)
    {
        if let Some(vm) = vms.iter().next() {
            let root = find(&mut parent, vm);
            joined.entry(root).or_default().insert(rule.name.clone());
        }
    }

    let mut bad = BTreeSet::new();
    // (a)
    for (rule, vms) in members
        .iter()
        .filter(|(r, _)| r.spec.kind == RuleKind::AntiAffinity)
    {
        let mut seen: BTreeMap<String, &str> = BTreeMap::new();
        for vm in vms {
            let root = find(&mut parent, vm);
            if seen.insert(root.clone(), vm).is_some() {
                bad.insert(rule.name.clone());
                bad.extend(joined.get(&root).into_iter().flatten().cloned());
            }
        }
    }
    // (b)
    let universe: BTreeSet<&str> = inv
        .nodes
        .iter()
        .filter(|n| !n.spec.witness)
        .map(|n| n.name.as_str())
        .collect();
    let nodes_of = |r: &PlacementRule| -> BTreeSet<&str> {
        inv.nodes
            .iter()
            .filter(|n| r.spec.has_node(&n.name, &n.labels, &inv.node_groups))
            .map(|n| n.name.as_str())
            .collect()
    };
    let mut allowed: BTreeMap<String, (BTreeSet<&str>, BTreeSet<String>)> = BTreeMap::new();
    for (rule, vms) in members.iter().filter(|(r, _)| !r.spec.kind.is_vm_rule()) {
        let roots: BTreeSet<String> = vms.iter().map(|vm| find(&mut parent, vm)).collect();
        for root in roots {
            let (nodes, why) = allowed
                .entry(root)
                .or_insert_with(|| (universe.clone(), BTreeSet::new()));
            let set = nodes_of(rule);
            if rule.spec.kind == RuleKind::NodeAffinity {
                nodes.retain(|n| set.contains(n));
            } else {
                nodes.retain(|n| !set.contains(n));
            }
            why.insert(rule.name.clone());
        }
    }
    for (root, (nodes, why)) in allowed {
        if nodes.is_empty() {
            bad.extend(why);
            bad.extend(joined.get(&root).into_iter().flatten().cloned());
        }
    }
    if bad.is_empty() {
        Ok(())
    } else {
        Err(bad.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_types::node::{Fencing, NodeHa, NodeSpec, NodeStatus};
    use orbivisor_types::placement::{HaGroupNode, HaGroupSpec, PlacementRuleSpec};
    use orbivisor_types::resource::Resource;
    use orbivisor_types::vm::{
        Arch, CpuSpec, HaState, MachineType, MigrationStatus, VmHa, VmSpec, VmStatus,
    };

    use super::*;

    fn node(name: &str, memory_mib: u64, labels: &[(&str, &str)]) -> Node {
        let mut n = Resource::new(
            name,
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: Some(orbivisor_types::numa::HostResources {
                    reserved_memory_mib: Some(0),
                    ..Default::default()
                }),
                address: "a".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        n.labels = labels
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        n.status = NodeStatus {
            online: true,
            memory_mib,
            arch: Some(Arch::Aarch64),
            // HA VM(그룹 시험)도 받는다.
            ha: Some(NodeHa {
                fencing: Fencing::Process,
                recover_after_secs: 7,
                fence_after_secs: None,
            }),
            ..Default::default()
        };
        n
    }

    fn vm(name: &str, node: Option<&Node>, power: PowerState) -> Vm {
        Resource::new(
            name,
            VmSpec {
                encryption: None,
                guest_os: None,
                scsi_controller: false,
                hugepages: None,
                numa: None,
                cpu: CpuSpec {
                    emulator: None,
                    policy: Default::default(),
                    thread_policy: None,
                    flags: Vec::new(),
                    sockets: 1,
                    cores: 1,
                    model: Default::default(),
                    max_vcpus: None,
                },
                memory_mib: 1024,
                firmware: Default::default(),
                machine: MachineType::Virt,
                disks: vec![],
                nics: vec![],
                power,
                restart: Default::default(),
                node: node.map(|n| n.id),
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
        )
    }

    fn running(name: &str, node: &Node) -> Vm {
        vm(name, Some(node), PowerState::Running)
    }

    fn rule(name: &str, kind: RuleKind, vms: &[&str], nodes: &[&str]) -> PlacementRule {
        Resource::new(
            name,
            PlacementRuleSpec {
                kind,
                vms: vms.iter().map(|v| v.to_string()).collect(),
                vm_tag: None,
                nodes: nodes.iter().map(|n| n.to_string()).collect(),
                node_tag: None,
                weight: None,
                enabled: true,
                ha_may_violate: false,
                node_group: None,
            },
        )
    }

    fn group(name: &str, nodes: &[(&str, u32)], restricted: bool) -> HaGroup {
        Resource::new(
            name,
            HaGroupSpec {
                nodes: nodes
                    .iter()
                    .map(|(n, p)| HaGroupNode {
                        node: n.to_string(),
                        priority: *p,
                    })
                    .collect(),
                restricted,
                nofailback: false,
                node_group: None,
            },
        )
    }

    fn in_group(mut vm: Vm, group: &str) -> Vm {
        vm.spec.ha = Some(VmHa {
            group: Some(group.into()),
            ..Default::default()
        });
        vm
    }

    fn none() -> Assign {
        Assign::default()
    }

    #[test]
    fn hard_rules_of_each_kind() {
        let (n1, n2, n3) = (
            node("n1", 8192, &[]),
            node("n2", 8192, &[]),
            node("n3", 8192, &[]),
        );
        let me = vm("me", None, PowerState::Running);
        let mut inv = Inventory {
            nodes: vec![n1.clone(), n2.clone(), n3.clone()],
            vms: vec![running("web", &n1)],
            ..Default::default()
        };
        let hard = |inv: &Inventory, n: &Node| hard_violations(&me, n, inv, &none());

        inv.rules = vec![rule("together", RuleKind::Affinity, &["me", "web"], &[])];
        assert!(hard(&inv, &n1).is_empty());
        assert_eq!(hard(&inv, &n2), ["together"]);

        inv.rules = vec![rule("apart", RuleKind::AntiAffinity, &["me", "web"], &[])];
        assert_eq!(hard(&inv, &n1), ["apart"]);
        assert!(hard(&inv, &n2).is_empty());

        inv.rules = vec![rule("only", RuleKind::NodeAffinity, &["me"], &["n2", "n3"])];
        assert_eq!(hard(&inv, &n1), ["only"]);
        assert!(hard(&inv, &n3).is_empty());

        inv.rules = vec![rule("never", RuleKind::NodeAntiAffinity, &["me"], &["n2"])];
        assert!(hard(&inv, &n1).is_empty());
        assert_eq!(hard(&inv, &n2), ["never"]);
        assert_eq!(
            candidates(&me, &inv, &none())
                .iter()
                .map(|c| c.node)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([n1.id, n3.id])
        );

        // 규칙에 들지 않은 VM은 상관없다. soft 규칙은 hard 위반이 아니다.
        let other = vm("other", None, PowerState::Running);
        assert!(hard_violations(&other, &n2, &inv, &none()).is_empty());
        inv.rules = vec![rule(
            "pref",
            RuleKind::SoftNodeAntiAffinity,
            &["me"],
            &["n2"],
        )];
        assert!(hard(&inv, &n2).is_empty());
    }

    #[test]
    fn soft_penalties_use_weight_and_member_counts() {
        let (n1, n2) = (node("n1", 8192, &[]), node("n2", 8192, &[]));
        let me = vm("me", None, PowerState::Running);
        let mut inv = Inventory {
            nodes: vec![n1.clone(), n2.clone()],
            vms: vec![running("a", &n1), running("b", &n1), running("c", &n2)],
            ..Default::default()
        };
        let pen = |inv: &Inventory, n: &Node| soft(&me, n, inv, &none()).0;

        let mut near = rule("near", RuleKind::SoftAffinity, &["me", "a", "b", "c"], &[]);
        near.spec.weight = Some(10);
        inv.rules = vec![near];
        // N 밖의 구성원 수 × weight
        assert_eq!(pen(&inv, &n1), 10);
        assert_eq!(pen(&inv, &n2), 20);
        assert_eq!(soft_violations(&me, &n1, &inv, &none()), ["near"]);

        // N의 구성원 수 × weight(없으면 50)
        inv.rules = vec![rule(
            "spread",
            RuleKind::SoftAntiAffinity,
            &["me", "a", "b", "c"],
            &[],
        )];
        assert_eq!(pen(&inv, &n1), 100);
        assert_eq!(pen(&inv, &n2), 50);

        let mut pref = rule("pref", RuleKind::SoftNodeAffinity, &["me"], &["n2"]);
        pref.spec.weight = Some(7);
        let mut avoid = rule("avoid", RuleKind::SoftNodeAntiAffinity, &["me"], &["n2"]);
        avoid.spec.weight = Some(3);
        inv.rules = vec![pref, avoid];
        assert_eq!(pen(&inv, &n1), 7);
        assert_eq!(pen(&inv, &n2), 3);
        assert_eq!(soft_violations(&me, &n2, &inv, &none()), ["avoid"]);
        // soft 규칙은 후보를 빼지 않고 벌점으로 순서를 정한다.
        let found = candidates(&me, &inv, &none());
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].node, n2.id);
        assert_eq!(found[0].penalty, 3);
    }

    #[test]
    fn tags_pick_vms_by_label_and_nodes_by_zone() {
        let a = node("n1", 8192, &[("zone", "rack-a")]);
        let b = node("n2", 8192, &[("zone", "rack-b")]);
        let mut me = vm("me", None, PowerState::Running);
        me.labels.insert("app".into(), "db".into());
        let mut peer = running("peer", &a);
        peer.labels.insert("app".into(), "db".into());
        let mut zone = rule("in-a", RuleKind::NodeAffinity, &[], &[]);
        zone.spec.vm_tag = Some("app=db".into());
        zone.spec.node_tag = Some("zone=rack-b".into());
        let mut apart = rule("apart", RuleKind::AntiAffinity, &[], &[]);
        apart.spec.vm_tag = Some("app=db".into());
        let inv = Inventory {
            nodes: vec![a.clone(), b.clone()],
            vms: vec![peer, running("plain", &b)],
            rules: vec![zone, apart],
            ..Default::default()
        };
        assert_eq!(hard_violations(&me, &a, &inv, &none()), ["apart", "in-a"]);
        assert!(hard_violations(&me, &b, &inv, &none()).is_empty());
        // 레이블이 없는 VM은 태그 규칙에 들지 않는다.
        let plain = vm("plain2", None, PowerState::Running);
        assert!(hard_violations(&plain, &a, &inv, &none()).is_empty());
    }

    /// FT 보조(계획 177)는 메모리를 두 배로 쓴다. 세는 곳마다, 표로 세든 훑어 세든 같다. 규칙은 VM이 도는 노드만 본다.
    #[test]
    fn the_secondary_takes_its_place() {
        use orbivisor_types::ft::{FtStatus, VmFt};
        use orbivisor_types::settings::HaReserve;
        let mut nodes = [
            node("n1", 8192, &[]),
            node("n2", 8192, &[]),
            node("n3", 8192, &[]),
        ];
        for n in &mut nodes {
            n.status.ha = Some(orbivisor_types::node::NodeHa::from_times(
                orbivisor_types::node::Fencing::Process,
                10,
                10,
                None,
            ));
        }
        let [n1, n2, n3] = &nodes;
        let mut ft = running("ft", n1);
        ft.spec.ft = Some(VmFt {
            secondary_node: Some(n2.id),
            ..Default::default()
        });
        let mut inv = Inventory {
            nodes: nodes.to_vec(),
            vms: vec![ft.clone(), running("web", n2)],
            ..Default::default()
        };
        let check = |inv: &Inventory, want: [u64; 3]| {
            for assign in [none(), Assign::indexed(inv)] {
                for (n, want) in inv.nodes.iter().zip(want) {
                    let name = &n.name;
                    assert_eq!(allocated_mib(n, inv, &assign, &[]), want, "{name}");
                    assert_eq!(committed(n, inv, &assign, &[]).1, want, "{name}");
                    assert_eq!(small_free(n, inv, &assign, &[]), 8192 - want as i64);
                }
            }
            let total: u64 = want.iter().sum();
            let room = crate::scheduler::reserve_check(inv, HaReserve::Nodes(0));
            assert_eq!(room.used_mib, total);
        };
        check(&inv, [1024, 2048 + 1024, 0]);
        // 새 VM은 이 VM을 빼고 센다.
        for assign in [none(), Assign::indexed(&inv)] {
            assert_eq!(allocated_mib(n2, &inv, &assign, &[ft.id]), 1024);
        }
        // 다른 곳에 놓아 보아도 보조는 그 자리다. 보조의 노드에 놓으면 한 벌이다.
        for mut assign in [none(), Assign::indexed(&inv)] {
            assign.place(ft.id, n3.id);
            let on = |n: &Node, a: &Assign| allocated_mib(n, &inv, a, &[]);
            let all = |a: &Assign| [on(n1, a), on(n2, a), on(n3, a)];
            assert_eq!(all(&assign), [0, 2048 + 1024, 1024]);
            assign.place(ft.id, n2.id);
            assert_eq!(all(&assign), [0, 1024 + 1024, 0]);
        }
        assert_eq!(occupied(&inv.vms[0], &none()), [n1.id]);
        // 기록의 짝이 정해 둔 노드보다 먼저다.
        inv.vms[0].status.ft = Some(FtStatus {
            secondary: Some(n3.id),
            ..FtStatus::new(n1.id)
        });
        check(&inv, [1024, 1024, 2048]);
        // hugepages 손님도 보조의 사본은 보통 메모리다.
        inv.vms[0].spec.hugepages = Some(orbivisor_types::numa::PageSize::Size2M);
        let second = load_on(&inv.vms[0], n3.id, &none(), false);
        assert_eq!((second.small_mib, second.allocated_mib), (1024, 2048));
        // 꺼진 VM은 자리가 없다.
        inv.vms[0].spec.power = PowerState::Stopped;
        check(&inv, [0, 1024, 0]);
    }

    #[test]
    fn stopped_vms_do_not_count_and_migrating_vms_hold_both_nodes() {
        let (n1, n2, n3) = (
            node("n1", 8192, &[]),
            node("n2", 8192, &[]),
            node("n3", 8192, &[]),
        );
        let me = vm("me", None, PowerState::Running);
        let mut inv = Inventory {
            nodes: vec![n1.clone(), n2.clone(), n3.clone()],
            vms: vec![vm("web", Some(&n1), PowerState::Stopped)],
            rules: vec![rule("apart", RuleKind::AntiAffinity, &["me", "web"], &[])],
            ..Default::default()
        };
        // 꺼진 VM은 마지막 노드에 붙어 있어도 자리를 차지하지 않는다.
        assert!(hard_violations(&me, &n1, &inv, &none()).is_empty());

        let mut web = running("web", &n1);
        web.status = VmStatus {
            migration: Some(MigrationStatus {
                node: n2.id,
                task: Uuid::now_v7(),
                disks: vec![],
            }),
            ..Default::default()
        };
        inv.vms = vec![web];
        assert_eq!(hard_violations(&me, &n1, &inv, &none()), ["apart"]);
        assert_eq!(hard_violations(&me, &n2, &inv, &none()), ["apart"]);
        assert!(hard_violations(&me, &n3, &inv, &none()).is_empty());
    }

    #[test]
    fn assign_overrides_where_vms_are() {
        let (n1, n2) = (node("n1", 8192, &[]), node("n2", 8192, &[]));
        let me = vm("me", None, PowerState::Running);
        let web = running("web", &n1);
        let off = vm("off", None, PowerState::Stopped);
        let inv = Inventory {
            nodes: vec![n1.clone(), n2.clone()],
            vms: vec![web.clone(), off.clone()],
            rules: vec![rule(
                "apart",
                RuleKind::AntiAffinity,
                &["me", "web", "off"],
                &[],
            )],
            ..Default::default()
        };
        assert_eq!(hard_violations(&me, &n1, &inv, &none()), ["apart"]);
        assert!(hard_violations(&me, &n2, &inv, &none()).is_empty());

        // 복구가 web을 n2로 옮겼다고 본다: 이제 n1이 비고 n2를 차지한다. 메모리도 따라간다.
        let mut moved = Assign::default();
        moved.place(web.id, n2.id);
        assert!(hard_violations(&me, &n1, &inv, &moved).is_empty());
        assert_eq!(hard_violations(&me, &n2, &inv, &moved), ["apart"]);
        assert_eq!(free_mib(&me, &n1, &inv, &moved), 8192);
        assert_eq!(free_mib(&me, &n2, &inv, &moved), 8192 - 1024);
        // 꺼진 VM도 자리를 주면 차지하고, 자리를 빼면 아무 데도 없다.
        moved.place(off.id, n1.id);
        assert_eq!(hard_violations(&me, &n1, &inv, &moved), ["apart"]);
        moved.unplace(web.id);
        moved.unplace(off.id);
        assert!(hard_violations(&me, &n1, &inv, &moved).is_empty());
        assert!(hard_violations(&me, &n2, &inv, &moved).is_empty());
        assert_eq!(free_mib(&me, &n1, &inv, &moved), 8192);
    }

    #[test]
    fn disabled_rules_are_ignored() {
        let (n1, n2) = (node("n1", 8192, &[]), node("n2", 8192, &[]));
        let me = vm("me", None, PowerState::Running);
        let mut never = rule("never", RuleKind::NodeAntiAffinity, &["me"], &["n1"]);
        let mut avoid = rule("avoid", RuleKind::SoftNodeAntiAffinity, &["me"], &["n1"]);
        never.spec.enabled = false;
        avoid.spec.enabled = false;
        let inv = Inventory {
            nodes: vec![n1.clone(), n2],
            rules: vec![never, avoid],
            ..Default::default()
        };
        assert!(hard_violations(&me, &n1, &inv, &none()).is_empty());
        assert!(soft_violations(&me, &n1, &inv, &none()).is_empty());
    }

    #[test]
    fn order_is_priority_then_penalty_then_memory_then_id() {
        let c = |priority, penalty, free_mib, node: u128| Candidate {
            node: Uuid::from_u128(node),
            priority,
            penalty,
            score: 0,
            usb: false,
            free_mib,
        };
        let mut list = vec![
            c(None, 0, 9000, 1),
            c(Some(0), 50, 100, 2),
            c(Some(2), 50, 100, 3),
            c(Some(2), 10, 100, 4),
            c(Some(2), 10, 900, 5),
            c(Some(2), 10, 900, 6),
        ];
        assert_eq!(best(&list), Some(c(Some(2), 10, 900, 5)));
        list.sort_by(compare);
        let order: Vec<u128> = list.iter().map(|c| c.node.as_u128()).collect();
        assert_eq!(order, [5, 6, 4, 3, 2, 1]);
        assert_eq!(best(&[]), None);

        // 우선순위가 같으면 벌점, 벌점도 같으면 메모리가 많은 노드
        let (n1, n2, n3) = (
            node("n1", 4096, &[]),
            node("n2", 8192, &[]),
            node("n3", 2048, &[]),
        );
        let me = vm("me", None, PowerState::Running);
        let mut avoid = rule("avoid", RuleKind::SoftNodeAntiAffinity, &["me"], &["n2"]);
        avoid.spec.weight = Some(1);
        let mut inv = Inventory {
            nodes: vec![n1.clone(), n2.clone(), n3.clone()],
            ..Default::default()
        };
        assert_eq!(best(&candidates(&me, &inv, &none())).unwrap().node, n2.id);
        // 부하가 같으면 메모리가 적어도 USB 장치가 꽂힌 노드(계획 187)
        let mut with_usb = me.clone();
        with_usb.spec.usb = vec![orbivisor_types::usb::VmUsb {
            node: n3.id,
            vendor_id: "0529".into(),
            product_id: "0001".into(),
            serial: None,
            port: Some("1-1".into()),
        }];
        assert_eq!(
            best(&candidates(&with_usb, &inv, &none())).unwrap().node,
            n3.id
        );
        inv.rules = vec![avoid];
        assert_eq!(best(&candidates(&me, &inv, &none())).unwrap().node, n1.id);
        // 그룹 우선순위가 벌점보다 앞선다.
        inv.groups = vec![group("g", &[("n2", 5), ("n3", 1)], false)];
        let me = in_group(me, "g");
        let found = candidates(&me, &inv, &none());
        let order: Vec<_> = found.iter().map(|c| (c.node, c.priority)).collect();
        assert_eq!(order, [(n2.id, Some(5)), (n3.id, Some(1)), (n1.id, None)]);
    }

    #[test]
    fn penalty_comes_before_the_load_score_and_the_score_before_memory() {
        let c = |penalty, score, free_mib, node: u128| Candidate {
            node: Uuid::from_u128(node),
            priority: None,
            penalty,
            score,
            usb: false,
            free_mib,
        };
        let mut list = [
            c(0, 100, 9000, 1),
            c(0, 900, 100, 2),
            c(5, 2_000_000, 9000, 3),
            c(0, 900, 200, 4),
        ];
        list.sort_by(compare);
        let order: Vec<u128> = list.iter().map(|c| c.node.as_u128()).collect();
        assert_eq!(order, [4, 2, 1, 3]);

        // 메모리가 같고 벌점도 같으면 CPU가 한가한 노드(20% < 70%), 벌점이 다르면 벌점이 먼저다.
        let (n1, n2) = (node("n1", 8192, &[]), node("n2", 8192, &[]));
        let me = vm("me", None, PowerState::Running);
        let mut inv = Inventory {
            nodes: vec![n1.clone(), n2.clone()],
            ..Default::default()
        };
        let mut nodes = BTreeMap::new();
        for (n, cpu) in [(&n1, 0.7), (&n2, 0.2)] {
            let load = score::NodeLoad {
                cpu5: Some(cpu),
                ..Default::default()
            };
            nodes.insert(n.id, load);
        }
        let loads = score::Loads::new(nodes);
        let busy = Scorer {
            loads: &loads,
            ..Scorer::default()
        };
        let found = candidates_with(&me, &inv, &none(), &busy);
        assert_eq!(found[0].node, n2.id);
        assert!(found[0].score > found[1].score);
        // 부하를 모르면 지금처럼 메모리가 같아 id 순이다.
        assert_eq!(
            best(&candidates(&me, &inv, &none())).unwrap().node,
            n1.id.min(n2.id)
        );
        let mut avoid = rule("avoid", RuleKind::SoftNodeAntiAffinity, &["me"], &["n2"]);
        avoid.spec.weight = Some(1);
        inv.rules = vec![avoid];
        assert_eq!(
            best(&candidates_with(&me, &inv, &none(), &busy))
                .unwrap()
                .node,
            n1.id
        );
    }

    #[test]
    fn an_empty_summary_counts_as_no_summary() {
        // big의 요약이 비었다(시작 직후·`/proc` 읽기 실패 — 노드 CPU도 사용 메모리도 없음). 요약이 있는 후보가 없으므로
        // 남은 메모리 순서다(big 8192 MiB). 사용률 비율로 견주면 small(0 / 4096)이 앞이다.
        let (big, small) = (node("big", 16384, &[]), node("small", 4096, &[]));
        let mut busy = vm("busy", None, PowerState::Running);
        busy.spec.node = Some(big.id);
        busy.spec.memory_mib = 8192;
        let me = vm("me", None, PowerState::Running);
        let inv = Inventory {
            nodes: vec![big.clone(), small.clone()],
            vms: vec![busy],
            ..Default::default()
        };
        let mut nodes = BTreeMap::new();
        nodes.insert(big.id, score::NodeLoad::default());
        let loads = score::Loads::new(nodes);
        let scorer = Scorer {
            loads: &loads,
            ..Scorer::default()
        };
        let found = candidates_with(&me, &inv, &none(), &scorer);
        assert_eq!(found[0].node, big.id);
        assert!(found.iter().all(|c| c.score == 0), "{found:?}");
    }

    #[test]
    fn without_any_summary_among_the_candidates_the_most_free_memory_wins() {
        // big은 남은 메모리가 많고(8192 MiB) small은 할당 비율이 낮다(0 / 4096). 부하를 모르면 옛 순서(남은 메모리)다.
        let (big, small) = (node("big", 16384, &[]), node("small", 4096, &[]));
        let mut busy = vm("busy", None, PowerState::Running);
        busy.spec.node = Some(big.id);
        busy.spec.memory_mib = 8192;
        let me = vm("me", None, PowerState::Running);
        let inv = Inventory {
            nodes: vec![big.clone(), small.clone()],
            vms: vec![busy],
            ..Default::default()
        };
        let found = candidates(&me, &inv, &none());
        assert_eq!(found[0].node, big.id);
        assert!(found.iter().all(|c| c.score == 0), "{found:?}");
        // 후보가 아닌 노드(위트니스)의 요약만 있어도 같다.
        let mut witness = node("w", 4096, &[]);
        witness.spec.witness = true;
        let mut inv = inv.clone();
        inv.nodes.push(witness.clone());
        let mut nodes = BTreeMap::new();
        nodes.insert(witness.id, score::NodeLoad::default());
        let loads = score::Loads::new(nodes);
        let scorer = Scorer {
            loads: &loads,
            ..Scorer::default()
        };
        assert_eq!(
            best(&candidates_with(&me, &inv, &none(), &scorer))
                .unwrap()
                .node,
            big.id
        );
        // 후보에 요약이 하나라도 있으면 점수를 쓴다(요약이 없는 small은 big의 CPU로 보고 메모리 비율이 낮다).
        let mut nodes = BTreeMap::new();
        let summary = score::NodeLoad {
            cpu5: Some(0.0),
            ..Default::default()
        };
        nodes.insert(big.id, summary);
        let loads = score::Loads::new(nodes);
        let scorer = Scorer {
            loads: &loads,
            ..Scorer::default()
        };
        assert_eq!(
            best(&candidates_with(&me, &inv, &none(), &scorer))
                .unwrap()
                .node,
            small.id
        );
    }

    #[test]
    fn pack_without_summaries_still_packs_by_allocated_memory() {
        // x는 비었고(남은 메모리 16384 MiB) y는 절반 찼다. 요약이 없어도 `pack`은 남은 메모리 순서로 돌아가지 않는다.
        let (x, y) = (node("x", 16384, &[]), node("y", 8192, &[]));
        let mut half = vm("half", None, PowerState::Running);
        half.spec.node = Some(y.id);
        half.spec.memory_mib = 4096;
        let me = vm("me", None, PowerState::Running);
        let inv = Inventory {
            nodes: vec![x.clone(), y.clone()],
            vms: vec![half],
            ..Default::default()
        };
        assert_eq!(best(&candidates(&me, &inv, &none())).unwrap().node, x.id);
        let pack = Scorer {
            policy: orbivisor_types::settings::PlacementPolicy::Pack,
            ..Scorer::default()
        };
        assert_eq!(
            best(&candidates_with(&me, &inv, &none(), &pack))
                .unwrap()
                .node,
            y.id
        );
    }

    #[test]
    fn restricted_groups_keep_vms_on_their_nodes() {
        let (n1, n2, n3) = (
            node("n1", 8192, &[]),
            node("n2", 8192, &[]),
            node("n3", 8192, &[]),
        );
        let mut offline = n2.clone();
        offline.status.online = false;
        let open = group("open", &[("n2", 1)], false);
        let closed = group("closed", &[("n2", 1)], true);
        let mut inv = Inventory {
            nodes: vec![n1.clone(), offline, n3.clone()],
            groups: vec![open, closed],
            ..Default::default()
        };
        // 그룹 노드가 꺼져 있으면, restricted가 아닌 그룹은 다른 노드로 가고 restricted 그룹은 갈 곳이 없다.
        let free = in_group(vm("free", None, PowerState::Running), "open");
        assert_eq!(candidates(&free, &inv, &none()).len(), 2);
        let kept = in_group(vm("kept", None, PowerState::Running), "closed");
        assert!(candidates(&kept, &inv, &none()).is_empty());
        assert_eq!(
            hard_violations(&kept, &n1, &inv, &none()),
            ["ha-group:closed"]
        );
        inv.nodes[1] = n2.clone();
        assert_eq!(
            candidates(&kept, &inv, &none())
                .iter()
                .map(|c| c.node)
                .collect::<Vec<_>>(),
            [n2.id]
        );
        // HA를 잠시 끈(ignored) VM에는 그룹을 쓰지 않는다.
        let mut ignored = kept.clone();
        ignored.spec.ha.as_mut().unwrap().state = HaState::Ignored;
        assert!(hard_violations(&ignored, &n1, &inv, &none()).is_empty());
    }

    #[test]
    fn conflicts_find_affinity_against_anti_affinity_transitively() {
        let inv = Inventory {
            nodes: vec![node("n1", 1, &[]), node("n2", 1, &[])],
            ..Default::default()
        };
        let ab = rule("ab", RuleKind::Affinity, &["a", "b"], &[]);
        let bc = rule("bc", RuleKind::Affinity, &["b", "c"], &[]);
        let ac = rule("ac-apart", RuleKind::AntiAffinity, &["a", "c"], &[]);
        let ad = rule("ad-apart", RuleKind::AntiAffinity, &["a", "d"], &[]);
        assert_eq!(
            conflicts(&[ab.clone(), ac.clone(), ad.clone()], &inv),
            Ok(())
        );
        assert_eq!(
            conflicts(&[ab.clone(), bc.clone(), ac.clone(), ad.clone()], &inv),
            Err(vec!["ab".into(), "ac-apart".into(), "bc".into()])
        );
        // 꺼진 규칙과 soft 규칙은 모순으로 보지 않는다.
        let mut off = bc.clone();
        off.spec.enabled = false;
        assert_eq!(conflicts(&[ab.clone(), off, ac.clone()], &inv), Ok(()));
        let soft = rule("soft", RuleKind::SoftAntiAffinity, &["a", "b"], &[]);
        assert_eq!(conflicts(&[ab.clone(), soft], &inv), Ok(()));
        // 태그는 지금의 VM 레이블로 푼다.
        let mut tagged = rule("tagged", RuleKind::AntiAffinity, &[], &[]);
        tagged.spec.vm_tag = Some("tier=db".into());
        let mut a = vm("a", None, PowerState::Stopped);
        let mut b = vm("b", None, PowerState::Stopped);
        a.labels.insert("tier".into(), "db".into());
        b.labels.insert("tier".into(), "db".into());
        let inv = Inventory {
            vms: vec![a, b],
            ..inv
        };
        assert_eq!(
            conflicts(&[ab, tagged], &inv),
            Err(vec!["ab".into(), "tagged".into()])
        );
    }

    #[test]
    fn conflicts_find_affinity_groups_with_no_allowed_node() {
        let mut witness = node("w", 1, &[]);
        witness.spec.witness = true;
        let inv = Inventory {
            nodes: vec![
                node("n1", 1, &[("zone", "a")]),
                node("n2", 1, &[("zone", "b")]),
                witness,
            ],
            ..Default::default()
        };
        let ab = rule("ab", RuleKind::Affinity, &["a", "b"], &[]);
        let a_n1 = rule("a-n1", RuleKind::NodeAffinity, &["a"], &["n1"]);
        let b_n2 = rule("b-n2", RuleKind::NodeAffinity, &["b"], &["n2"]);
        assert_eq!(conflicts(&[a_n1.clone(), b_n2.clone()], &inv), Ok(()));
        assert_eq!(
            conflicts(&[ab.clone(), a_n1.clone(), b_n2.clone()], &inv),
            Err(vec!["a-n1".into(), "ab".into(), "b-n2".into()])
        );
        // 혼자인 VM도: 허용 노드에서 금지 노드를 빼면 빈다(위트니스는 세지 않는다).
        let mut not_a = rule("not-zone-a", RuleKind::NodeAntiAffinity, &["c"], &[]);
        not_a.spec.node_tag = Some("zone=a".into());
        let c_n1 = rule("c-n1", RuleKind::NodeAffinity, &["c"], &["n1"]);
        assert_eq!(
            conflicts(&[not_a.clone(), c_n1], &inv),
            Err(vec!["c-n1".into(), "not-zone-a".into()])
        );
        let not_b = rule("not-n2", RuleKind::NodeAntiAffinity, &["c"], &["n2"]);
        assert_eq!(
            conflicts(&[not_a, not_b], &inv),
            Err(vec!["not-n2".into(), "not-zone-a".into()])
        );
        assert_eq!(conflicts(&[ab, a_n1], &inv), Ok(()));
    }
}
