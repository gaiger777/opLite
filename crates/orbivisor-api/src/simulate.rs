//! HA 시뮬레이션 핵심(계획 81 설계 §3.4): 노드 집합이 죽었을 때 HA 복구가 할 일. 리더의 미리 고르기([`crate::ha`]의
//! `plan`)와 시뮬레이션이 이 함수를 부르고, 실제 복구(`recover_node`)는 같은 조각([`recovery_round`]·[`may_receive`]·
//! [`recovery_pick`]·[`count_move`]·[`pick_error`])을 VM마다 쓰기와 함께 부른다 — 따로 흉내 내지 않으므로 조건이 늘어도
//! 어긋나지 않는다.
//!
//! 메모리 넘침은 막지 않고 보인다(설계 §2): 실제 HA 복구는 보통 메모리가 넘쳐도 켜므로 놓는 곳은 실제와 같고, 놓은 뒤
//! 노드 상태(`nodes_after`)에 할당 넘침(`overcommitted`)과 추정 사용 넘침(`oom_risk`)을 따로 적는다. "못 켬"(`stranded`)은
//! 노드 조건·hard 규칙·TPM 사본·복제본으로 정말 놓을 곳이 없는 것뿐이다.
//!
//! 오버커밋 한도가 있으면(계획 86 §5.3) 복구는 비상 천장(`Admission::Failover` — CPU ×16.0, 메모리 max(설정, ×1.0))까지
//! 놓고, 그 천장에도 들지 않는 VM은 "못 켬"이다. `overcommitted`는 그때 설정 비율(할당 가능)을 넘은 노드다.

use std::collections::BTreeMap;

use orbivisor_types::hotplug;
use orbivisor_types::node::Node;
use orbivisor_types::numa;
use orbivisor_types::overcommit::NodeLimits;
use orbivisor_types::simulate::{
    HaReadiness, NodeFailureSummary, ReadinessLevel, ReserveCheck, SimFailure, SimMove,
    SimNodeAfter, SimStranded, SimVmRef,
};
use orbivisor_types::vm::PowerState;
use uuid::Uuid;

use crate::ha::{
    Pick, count_move, may_receive, pick_error, promotion, recovery_pick, recovery_round,
    stays_stopped,
};
use crate::placement::{self, Assign};
use crate::scheduler::{Inventory, small_memory_mib, vm_small_mib};
use crate::score::{Loads, Scorer};

/// 추정 사용이 쓸 수 있는 메모리의 이 몫(%)을 넘으면 `oom_risk`
const OOM_RISK_PCT: u64 = 95;

/// HA VM 하나를 옮기는 것
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Move {
    pub vm: Uuid,
    /// 죽은 노드
    pub from: Uuid,
    pub to: Uuid,
    /// 어기고 놓는 `ha_may_violate` 규칙
    pub broken_rules: Vec<String>,
    /// 복제본으로 켜면 그 시점
    pub replica_at: Option<u64>,
    pub stays_stopped: bool,
}

/// 놓을 곳이 없는 HA VM 하나
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stranded {
    pub vm: Uuid,
    pub from: Uuid,
    /// 실제 복구가 `last_error`에 남길 문구([`pick_error`])
    pub reason: String,
    pub stays_stopped: bool,
}

/// 노드 집합이 죽었을 때 HA 복구가 할 일([`failure_outcome`])
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FailureOutcome {
    /// 죽은 노드(`inv.nodes` 차례)
    pub failed: Vec<Uuid>,
    /// 옮기는 HA VM(복구 차례 — 죽은 노드 차례, 그 안에서 복구 순서)
    pub moves: Vec<Move>,
    /// 놓을 곳이 없는 HA VM(복구 차례)
    pub stranded: Vec<Stranded>,
    /// 죽은 노드에서 켜져 있던 HA가 아닌 VM(VM, 노드)
    pub not_ha: Vec<(Uuid, Uuid)>,
    /// 받을 수 있는 노드의 복구 뒤 상태(`inv.nodes` 차례)
    pub nodes_after: Vec<SimNodeAfter>,
}

/// 노드 집합 `failed`가 죽었을 때 HA 복구가 할 일. `eligible`은 받을 수 있는 노드의 부르는 쪽 조건이다(미리 고르기는
/// 리스, 시뮬레이션은 Raft 상태). 죽은 노드와 그 VM의 마이그레이션을 받던 노드는 늘 뺀다([`may_receive`]).
///
/// 죽은 노드는 `inv.nodes` 차례(복구 틱이 도는 차례)로 돌고, 노드마다 새 회차([`recovery_round`])를 연다: 앞 노드에서
/// 옮긴 VM은 새 자리로 세고(실제로는 뒤 노드의 복구가 새 `Inventory`를 읽어 본다), 앞 노드에서 놓지 못한 VM은 아직 그
/// 죽은 노드에 있는 것으로 센다(실제와 같이).
pub(crate) fn failure_outcome(
    inv: &Inventory,
    failed: &[Uuid],
    eligible: impl Fn(&Node) -> bool,
    scorer: &Scorer,
) -> FailureOutcome {
    let mut out = FailureOutcome::default();
    // 앞 노드들의 회차에서 옮긴 자리(노드별 합을 미리 센 표와 함께 — 후보마다 VM 전체를 훑지 않게)
    let mut moved = Assign::indexed(inv);
    // 복구 뒤의 자리: 죽은 노드의 VM은 모두 빼고 옮긴 VM은 새 자리
    let mut after = Assign::default();
    for node in inv.nodes.iter().filter(|n| failed.contains(&n.id)) {
        out.failed.push(node.id);
        let mut assign = moved.clone();
        for vm in recovery_round(inv, node.id, &mut assign) {
            let ok = |n: &Node| may_receive(n, vm, failed) && eligible(n);
            let pick = recovery_pick(vm, inv, &assign, ok, scorer, node);
            let (target, broken_rules) = match pick {
                Pick::Node(t) => (t, Vec::new()),
                Pick::Violating(t, rules) => (t, rules),
                other => {
                    out.stranded.push(Stranded {
                        vm: vm.id,
                        from: node.id,
                        reason: pick_error(&other).unwrap_or_default(),
                        stays_stopped: stays_stopped(vm),
                    });
                    continue;
                }
            };
            count_move(&mut assign, vm, target);
            count_move(&mut moved, vm, target);
            out.moves.push(Move {
                vm: vm.id,
                from: node.id,
                to: target,
                broken_rules,
                replica_at: promotion(vm, inv, target).and_then(|r| r.synced_at),
                stays_stopped: stays_stopped(vm),
            });
        }
        for vm in inv.vms.iter().filter(|v| v.spec.node == Some(node.id)) {
            after.unplace(vm.id);
            if vm.spec.power == PowerState::Running && !vm.spec.ha_active() {
                out.not_ha.push((vm.id, node.id));
            }
        }
    }
    for m in &out.moves {
        let vm = inv.vms.iter().find(|v| v.id == m.vm).expect("moved VM");
        count_move(&mut after, vm, m.to);
    }
    let targets: Vec<&Node> = inv
        .nodes
        .iter()
        .filter(|n| !failed.contains(&n.id) && eligible(n))
        .collect();
    out.nodes_after = nodes_after(inv, &after, &targets, &out.moves, scorer.loads);
    out
}

/// 받을 수 있는 노드 `targets`의 복구 뒤 상태(`assign`의 자리로). VM을 한 번만 훑는다.
fn nodes_after(
    inv: &Inventory,
    assign: &Assign,
    targets: &[&Node],
    moves: &[Move],
    loads: &Loads,
) -> Vec<SimNodeAfter> {
    #[derive(Default)]
    struct Acc {
        vcpus: u32,
        mem: u64,
        pcpus: u64,
        huge: u64,
    }
    let index: BTreeMap<Uuid, &Node> = targets.iter().map(|n| (n.id, *n)).collect();
    let mut acc: BTreeMap<Uuid, Acc> = BTreeMap::new();
    for v in &inv.vms {
        // FT 보조(계획 177)의 자리
        if let Some(node) = placement::ft_secondary(v)
            && index.contains_key(&node)
            && placement::seat_on(v, node, assign, false) == Some(placement::Seat::Second)
        {
            let a = acc.entry(node).or_default();
            a.vcpus += v.spec.cpu.vcpus();
            a.mem += placement::Load::of(v, placement::Seat::Second).small_mib;
        }
        // 자리 잡은 노드(마이그레이션 대상은 빼고 — [`placement::allocated_mib`]와 같은 셈)
        let Some(node) = placement::occupied(v, assign).first().copied() else {
            continue;
        };
        let Some(n) = index.get(&node) else {
            continue;
        };
        let a = acc.entry(node).or_default();
        a.vcpus += v.spec.cpu.vcpus();
        a.mem += u64::from(vm_small_mib(v));
        let d = numa::demand(&v.spec, n.status.topology.as_ref());
        a.pcpus += d.pcpus;
        a.huge += d.pages.values().sum::<u64>() + d.any_mib;
    }
    targets
        .iter()
        .map(|n| {
            let a = acc.remove(&n.id).unwrap_or_default();
            let usable = small_memory_mib(n);
            let came: Vec<Uuid> = moves
                .iter()
                .filter(|m| m.to == n.id && !m.stays_stopped)
                .map(|m| m.vm)
                .collect();
            let rss: u64 = came
                .iter()
                .filter_map(|id| inv.vms.iter().find(|v| v.id == *id))
                .map(|v| {
                    loads
                        .vm(v.id)
                        .and_then(|l| l.mem)
                        .unwrap_or_else(|| u64::from(hotplug::allocated_memory_mib(v)))
                })
                .sum();
            // 노드가 잰 사용 메모리에는 hugepages 풀 예약이 들어 있다 → 빼고 보통 메모리(`usable`)와 견준다(리뷰 1).
            let normal = orbivisor_types::overcommit::normal_memory_mib(n);
            let hugepages = n.status.memory_mib.saturating_sub(normal);
            let est = loads
                .nodes
                .get(&n.id)
                .and_then(|l| l.mem_used_mib)
                .map(|used| used.saturating_sub(hugepages) + rss);
            // 계획 86: 한도가 있으면 넘침은 설정 비율(비상 천장이 아님)을 넘는 것이다 — 스케줄러와 같은 셈([`Inventory::room`]).
            let room = inv.limits.as_ref().map(|_| inv.room(n, &[], assign));
            let limits = room.and_then(|room| {
                let a = room.allocatable?;
                let used = |total: i64, left: i64| (total - left).max(0) as u64;
                Some(NodeLimits::new(
                    &a,
                    (
                        used(i64::from(a.vcpus), room.vcpus),
                        used(a.memory_mib as i64, room.memory_mib),
                    ),
                    None,
                ))
            });
            SimNodeAfter {
                node: n.id,
                name: n.name.clone(),
                received: u32::try_from(came.len()).unwrap_or(u32::MAX),
                vcpus_alloc: a.vcpus,
                mem_alloc_mib: a.mem,
                mem_usable_mib: usable,
                mem_used_est_mib: est,
                dedicated_used: a.pcpus,
                hugepages_used_mib: a.huge,
                overcommitted: match &limits {
                    Some(l) => l.over(),
                    None => a.mem > usable,
                },
                // 잰 사용에는 호스트 자신의 몫이 들어 있다 → 호스트 예약(계획 147)을 빼지 않은 보통 메모리와 견준다.
                oom_risk: est.is_some_and(|e| e * 100 > normal * OOM_RISK_PCT),
                limits,
            }
        })
        .collect()
}

impl FailureOutcome {
    /// 받을 수 있는 노드들의 `max(0, 쓸 수 있는 − 할당)` 합
    pub fn spare_mib(&self) -> u64 {
        self.nodes_after
            .iter()
            .map(|n| n.mem_usable_mib.saturating_sub(n.mem_alloc_mib))
            .sum()
    }

    /// 판정: 켜는 HA VM 가운데 놓을 곳이 없는 것이 있으면 `insufficient`, 옮겨 받은 노드가 넘치거나 규칙을 어기면
    /// `degraded`
    pub fn level(&self) -> ReadinessLevel {
        if self.stranded.iter().any(|s| !s.stays_stopped) {
            ReadinessLevel::Insufficient
        } else if self.moves.iter().any(|m| !m.broken_rules.is_empty())
            || self
                .nodes_after
                .iter()
                .any(|n| n.received > 0 && (n.overcommitted || n.oom_risk))
        {
            ReadinessLevel::Degraded
        } else {
            ReadinessLevel::Ok
        }
    }

    /// 사람에게 보이는 모양(이름을 붙이고 목록을 이름 순으로 — 옮김·못 놓음은 복구 차례 그대로)
    pub fn view(&self, inv: &Inventory) -> SimFailure {
        let names = Names::new(inv);
        let mut failed: Vec<String> = self.failed.iter().map(|id| names.node(*id)).collect();
        failed.sort();
        let mut not_ha: Vec<SimVmRef> = self
            .not_ha
            .iter()
            .map(|(vm, from)| SimVmRef {
                vm: *vm,
                vm_name: names.vm(*vm),
                from: *from,
                from_name: names.node(*from),
            })
            .collect();
        not_ha.sort_by(|a, b| a.vm_name.cmp(&b.vm_name).then(a.vm.cmp(&b.vm)));
        let mut nodes_after = self.nodes_after.clone();
        nodes_after.sort_by(|a, b| a.name.cmp(&b.name).then(a.node.cmp(&b.node)));
        SimFailure {
            failed,
            moves: self
                .moves
                .iter()
                .map(|m| SimMove {
                    vm: m.vm,
                    vm_name: names.vm(m.vm),
                    from: m.from,
                    from_name: names.node(m.from),
                    to: m.to,
                    to_name: names.node(m.to),
                    broken_rules: m.broken_rules.clone(),
                    replica_at: m.replica_at,
                    stays_stopped: m.stays_stopped,
                })
                .collect(),
            stranded: self.stranded.iter().map(|s| s.view(&names)).collect(),
            not_ha,
            nodes_after,
            hidden_vms: 0,
        }
    }

    /// N+1의 한 경우(노드 `node` 하나가 죽음)의 요약
    pub fn summary(&self, inv: &Inventory, node: &Node) -> NodeFailureSummary {
        let names = Names::new(inv);
        let mut broken: Vec<String> = self
            .moves
            .iter()
            .flat_map(|m| m.broken_rules.iter().cloned())
            .collect();
        broken.sort();
        broken.dedup();
        let flagged = |f: fn(&SimNodeAfter) -> bool| {
            let mut v: Vec<String> = self
                .nodes_after
                .iter()
                .filter(|n| n.received > 0 && f(n))
                .map(|n| n.name.clone())
                .collect();
            v.sort();
            v
        };
        NodeFailureSummary {
            node: node.id,
            name: node.name.clone(),
            ha_vms: u32::try_from(self.moves.len() + self.stranded.len()).unwrap_or(u32::MAX),
            moves: u32::try_from(self.moves.len()).unwrap_or(u32::MAX),
            stranded: self.stranded.iter().map(|s| s.view(&names)).collect(),
            broken_rules: broken,
            overcommitted_nodes: flagged(|n| n.overcommitted),
            oom_risk_nodes: flagged(|n| n.oom_risk),
            spare_mib: self.spare_mib(),
            level: self.level(),
            hidden_vms: 0,
        }
    }
}

impl Stranded {
    fn view(&self, names: &Names) -> SimStranded {
        SimStranded {
            vm: self.vm,
            vm_name: names.vm(self.vm),
            from: self.from,
            from_name: names.node(self.from),
            reason: self.reason.clone(),
            stays_stopped: self.stays_stopped,
        }
    }
}

/// id → 이름(모르면 id 그대로)
struct Names(BTreeMap<Uuid, String>);

impl Names {
    fn new(inv: &Inventory) -> Self {
        let nodes = inv.nodes.iter().map(|n| (n.id, n.name.clone()));
        let vms = inv.vms.iter().map(|v| (v.id, v.name.clone()));
        Self(nodes.chain(vms).collect())
    }

    fn node(&self, id: Uuid) -> String {
        self.0.get(&id).cloned().unwrap_or_else(|| id.to_string())
    }

    fn vm(&self, id: Uuid) -> String {
        self.node(id)
    }
}

/// N+1 판정: HA 가능 노드마다 그 노드 하나가 죽을 때의 결과(`cases` — 노드와 [`failure_outcome`])로. `reserve`는 설정
/// `ha_reserve`의 지금 상태다.
pub(crate) fn readiness(
    inv: &Inventory,
    cases: &[(&Node, FailureOutcome)],
    reserve: Option<ReserveCheck>,
) -> HaReadiness {
    let mut nodes: Vec<NodeFailureSummary> = cases
        .iter()
        .map(|(node, outcome)| outcome.summary(inv, node))
        .collect();
    nodes.sort_by(|a, b| a.name.cmp(&b.name).then(a.node.cmp(&b.node)));
    let level = nodes
        .iter()
        .map(|n| n.level)
        .max()
        .unwrap_or(ReadinessLevel::Ok);
    let worst = nodes.iter().min_by_key(|n| n.spare_mib);
    HaReadiness {
        level,
        spare_mib: worst.map_or(0, |n| n.spare_mib),
        worst: worst.map(|n| n.name.clone()),
        reserve,
        nodes,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use orbivisor_types::node::{Fencing, NodeHa, NodeSpec, NodeStatus};
    use orbivisor_types::placement::{HaGroupSpec, PlacementRuleSpec};
    use orbivisor_types::resource::Resource;
    use orbivisor_types::vm::{Arch, Vm, VmSpec};
    use serde_json::json;

    use super::*;

    /// HA 가능 노드(메모리 `memory_mib`)
    pub(crate) fn node(name: &str, memory_mib: u64) -> Node {
        let mut n: Node = Resource::new(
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
        n.status = NodeStatus {
            online: true,
            cpus: 8,
            memory_mib,
            arch: Some(Arch::Aarch64),
            ha: Some(NodeHa {
                fencing: Fencing::Process,
                recover_after_secs: 60,
                fence_after_secs: None,
            }),
            ..Default::default()
        };
        n
    }

    /// 노드 `on`에서 켜진 VM(HA면 `ha`의 정책)
    pub(crate) fn vm(name: &str, on: &Node, memory_mib: u32, ha: Option<serde_json::Value>) -> Vm {
        let mut spec: VmSpec = serde_json::from_value(json!({
            "cpu": { "cores": 2 },
            "memory_mib": memory_mib,
            "machine": "virt",
            "power": "running",
            "node": on.id,
        }))
        .unwrap();
        spec.ha = ha.map(|h| {
            let mut v = json!({ "state": "started", "max_restart": 1, "max_relocate": 1 });
            v.as_object_mut()
                .unwrap()
                .extend(h.as_object().unwrap().clone());
            serde_json::from_value(v).unwrap()
        });
        Resource::new(name, spec)
    }

    fn rule(name: &str, spec: serde_json::Value) -> orbivisor_types::placement::PlacementRule {
        Resource::new(
            name,
            serde_json::from_value::<PlacementRuleSpec>(spec).unwrap(),
        )
    }

    fn group(name: &str, spec: serde_json::Value) -> orbivisor_types::placement::HaGroup {
        Resource::new(name, serde_json::from_value::<HaGroupSpec>(spec).unwrap())
    }

    fn all(_: &Node) -> bool {
        true
    }

    fn names(inv: &Inventory, out: &FailureOutcome) -> Vec<(String, String)> {
        let view = out.view(inv);
        view.moves
            .into_iter()
            .map(|m| (m.vm_name, m.to_name))
            .collect()
    }

    /// 놓을 곳이 없는 HA VM은 실제 복구가 `last_error`에 남길 문구와 함께 `stranded`로 남고(버리지 않는다), HA가 아닌 켜진
    /// VM은 `not_ha`다. restricted 그룹 밖에는 놓지 않고, 막는 규칙이 `ha_may_violate`면 어기고 놓으며 그 규칙을 적는다.
    #[test]
    fn stranded_vms_are_kept_with_the_recovery_error() {
        let (a, b, c) = (node("a", 16384), node("b", 16384), node("c", 16384));
        let inv = Inventory {
            nodes: vec![a.clone(), b.clone(), c.clone()],
            vms: vec![
                vm("db", &a, 1024, Some(json!({ "group": "only-a" }))),
                vm("web1", &a, 1024, Some(json!({}))),
                vm("web2", &a, 1024, Some(json!({}))),
                vm("plain", &a, 1024, None),
                vm("web3", &b, 1024, Some(json!({}))),
            ],
            groups: vec![group(
                "only-a",
                json!({ "nodes": [{ "node": "a", "priority": 1 }], "restricted": true }),
            )],
            rules: vec![rule(
                "spread",
                json!({ "kind": "anti-affinity", "vms": ["web1", "web2", "web3"], "ha_may_violate": true }),
            )],
            ..Default::default()
        };
        let out = failure_outcome(&inv, &[a.id], all, &Scorer::default());
        assert_eq!(out.stranded.len(), 1);
        assert_eq!(
            out.stranded[0].reason,
            "HA cannot place this VM: placement rule ha-group:only-a"
        );
        assert_eq!(out.not_ha.len(), 1);
        // web1은 web3가 없는 c로, web2는 어디에 놓아도 규칙을 어기므로(ha_may_violate) 어기고 놓는다.
        let view = out.view(&inv);
        assert_eq!(view.moves[0].vm_name, "web1");
        assert_eq!(view.moves[0].to_name, "c");
        assert!(view.moves[0].broken_rules.is_empty());
        assert_eq!(view.moves[1].vm_name, "web2");
        assert_eq!(view.moves[1].broken_rules, vec!["spread".to_string()]);
        assert_eq!(out.level(), ReadinessLevel::Insufficient);
    }

    /// 메모리가 넘쳐도 놓고(실제 HA처럼) 받은 노드에 `overcommitted`를 적는다. 판정은 `degraded`다.
    #[test]
    fn memory_overflow_is_placed_and_flagged() {
        let (a, b) = (node("a", 4096), node("b", 4096));
        let inv = Inventory {
            nodes: vec![a.clone(), b.clone()],
            vms: vec![
                vm("x", &a, 3072, Some(json!({}))),
                vm("y", &b, 3072, Some(json!({}))),
            ],
            ..Default::default()
        };
        let out = failure_outcome(&inv, &[a.id], all, &Scorer::default());
        assert_eq!(names(&inv, &out), vec![("x".into(), "b".into())]);
        let after = &out.nodes_after[0];
        assert_eq!((after.name.as_str(), after.received), ("b", 1));
        assert_eq!((after.mem_alloc_mib, after.mem_usable_mib), (6144, 4096));
        assert!(after.overcommitted);
        // 부하를 모르면 추정 사용도 위험도 없다.
        assert_eq!(after.mem_used_est_mib, None);
        assert!(!after.oom_risk);
        assert_eq!(out.level(), ReadinessLevel::Degraded);
        assert_eq!(out.spare_mib(), 0);
    }

    /// 계획 86 §5.3: 한도가 있으면 HA 복구는 비상 천장까지 — CPU는 설정(×1.0)을 넘어 ×16.0까지 놓고, 메모리는 보통 메모리
    /// (×1.0)를 넘기지 않는다. 들지 않는 VM은 "못 켬"이고 까닭은 메모리 천장이다. 받은 노드는 설정 비율을 넘어
    /// `overcommitted`(`limits.over_cpu`), 판정은 `insufficient`. 한도가 없으면 지금처럼 넘쳐도 놓는다.
    #[test]
    fn failover_restarts_go_past_the_cpu_ratio_but_not_past_normal_memory() {
        let (a, b, c) = (node("a", 4096), node("b", 4096), node("c", 4096));
        let mut vms = vec![
            vm("h1", &a, 3072, Some(json!({}))),
            vm("h2", &a, 3072, Some(json!({}))),
            vm("big", &c, 2048, None),
        ];
        // b는 CPU가 ×1.0으로 꽉 찼다(2 vCPU × 4 = 8 스레드), 메모리는 1024만 씀.
        for i in 0..4 {
            vms.push(vm(&format!("busy{i}"), &b, 256, None));
        }
        let mut inv = Inventory {
            nodes: vec![a.clone(), b.clone(), c.clone()],
            vms,
            limits: Some(orbivisor_types::overcommit::OvercommitSettings {
                cpu_pct: 100,
                memory_pct: 100,
                ..Default::default()
            }),
            ..Default::default()
        };
        let out = failure_outcome(&inv, &[a.id], all, &Scorer::default());
        let view = out.view(&inv);
        assert_eq!(view.moves.len(), 1, "{view:?}");
        assert_eq!(view.moves[0].to_name, "b");
        assert_eq!(out.stranded.len(), 1);
        assert_eq!(
            out.stranded[0].reason,
            "HA cannot find a node for this VM: no node has memory room even for a failover restart; most room: node \"c\" has 2048 of 4096 MiB allocatable memory left for a failover restart (2048 MiB used; 4096 MiB normal memory × 1.0); the VM needs 3072 MiB"
        );
        let b_after = view.nodes_after.iter().find(|n| n.name == "b").unwrap();
        let l = b_after.limits.unwrap();
        assert_eq!((l.vcpus_allocatable, l.vcpus_committed), (8, 10));
        assert!(l.over_cpu && !l.over_memory && b_after.overcommitted);
        let c_after = view.nodes_after.iter().find(|n| n.name == "c").unwrap();
        assert!(!c_after.overcommitted && c_after.limits.is_some());
        assert_eq!(out.level(), ReadinessLevel::Insufficient);

        // 위험을 확인한 메모리 ×1.5면 그만큼까지 놓는다(c: 6144 − 2048 = 4096 남음).
        inv.limits.as_mut().unwrap().memory_pct = 150;
        let out = failure_outcome(&inv, &[a.id], all, &Scorer::default());
        assert!(out.stranded.is_empty(), "{:?}", out.stranded);
        assert_eq!(out.moves.len(), 2);
        // 설정 비율(×1.5) 안이므로 메모리 넘침은 아니다.
        assert!(
            out.nodes_after
                .iter()
                .all(|n| n.limits.is_some_and(|l| !l.over_memory))
        );

        // 한도가 없으면 지금 동작: 넘쳐도 놓고 넘침을 적는다(한도 칸 없음).
        inv.limits = None;
        let out = failure_outcome(&inv, &[a.id], all, &Scorer::default());
        assert!(out.stranded.is_empty());
        assert_eq!(out.moves.len(), 2);
        assert!(out.nodes_after.iter().all(|n| n.limits.is_none()));
    }

    /// 계획 86 리뷰 I1: 꺼진 채 두는 HA VM(`state: stopped`)은 옮겨도 켜지 않아 자리를 잡지 않으므로 어떤 한도에도 막히지
    /// 않는다 — 비상 천장으로도 꽉 찬 노드로 옮기고 "못 옮김"으로도, 판정을 낮추는 것으로도 보이지 않는다.
    #[test]
    fn a_stopped_ha_vm_is_never_stranded_by_the_limits() {
        let (a, b) = (node("a", 4096), node("b", 4096));
        let mut parked = vm("parked", &a, 4096, Some(json!({ "state": "stopped" })));
        parked.spec.power = orbivisor_types::vm::PowerState::Stopped;
        let inv = Inventory {
            nodes: vec![a.clone(), b.clone()],
            vms: vec![vm("full", &b, 4096, None), parked],
            limits: Some(orbivisor_types::overcommit::OvercommitSettings {
                cpu_pct: 100,
                memory_pct: 100,
                ..Default::default()
            }),
            ..Default::default()
        };
        let out = failure_outcome(&inv, &[a.id], all, &Scorer::default());
        assert!(out.stranded.is_empty(), "{:?}", out.stranded);
        assert_eq!(names(&inv, &out), vec![("parked".into(), "b".into())]);
        assert!(out.moves[0].stays_stopped);
        assert_eq!(out.level(), ReadinessLevel::Ok);
    }

    /// 리뷰 1: 추정 사용은 노드가 잰 사용 메모리에서 hugepages 풀 예약을 뺀 뒤 옮겨 온 VM의 RSS를 더해 보통 메모리와
    /// 견준다(풀 예약을 두 번 세어 `oom_risk`를 잘못 내지 않게).
    #[test]
    fn estimated_use_leaves_out_the_hugepages_pool() {
        let a = node("a", 8192);
        let mut b = node("b", 8192);
        b.status.topology = Some(
            serde_json::from_value(json!({
                "sockets": 1, "threads_per_core": 1, "cpus": "0-7", "probed_at": 1,
                "nodes": [{ "id": 0, "cpus": "0-7", "memory_mib": 8192,
                            "hugepages": [{ "size_kib": 2048, "total": 1024 }] }],
            }))
            .unwrap(),
        );
        let inv = Inventory {
            nodes: vec![a.clone(), b.clone()],
            vms: vec![vm("x", &a, 1024, Some(json!({})))],
            ..Default::default()
        };
        // b는 풀 2048 MiB를 예약하고 사용 5000(풀 포함)으로 잰다.
        let loads = Loads::new(BTreeMap::from([(
            b.id,
            crate::score::NodeLoad {
                mem_used_mib: Some(5000),
                ..Default::default()
            },
        )]));
        let scorer = Scorer {
            loads: &loads,
            policy: Default::default(),
        };
        let out = failure_outcome(&inv, &[a.id], all, &scorer);
        let after = &out.nodes_after[0];
        assert_eq!(after.name, "b");
        assert_eq!(after.mem_usable_mib, 6144);
        // 5000 − 2048 + x의 할당 1024(RSS를 모름) = 3976 < 6144 × 95 %
        assert_eq!(after.mem_used_est_mib, Some(3976));
        assert!(!after.oom_risk);
    }

    /// 여러 노드가 죽으면 노드 차례로: 뒤 노드의 VM은 앞 노드에서 옮긴 VM의 자리를 센다(anti-affinity).
    #[test]
    fn a_later_failed_node_counts_the_moves_of_an_earlier_one() {
        let (a, b, c, d) = (
            node("a", 16384),
            node("b", 16384),
            node("c", 16384),
            node("d", 16384),
        );
        let inv = Inventory {
            nodes: vec![a.clone(), b.clone(), c.clone(), d.clone()],
            vms: vec![
                vm("p", &a, 1024, Some(json!({}))),
                vm("q", &b, 1024, Some(json!({}))),
            ],
            rules: vec![rule(
                "apart",
                json!({ "kind": "anti-affinity", "vms": ["p", "q"] }),
            )],
            ..Default::default()
        };
        let out = failure_outcome(&inv, &[b.id, a.id], all, &Scorer::default());
        let moves = names(&inv, &out);
        // a가 먼저(inv.nodes 차례): p는 c로(메모리가 같으면 id), q는 p가 간 c를 피해 d로.
        assert_eq!(
            moves,
            vec![("p".into(), "c".into()), ("q".into(), "d".into())]
        );
        assert_eq!(
            out.view(&inv).failed,
            vec!["a".to_string(), "b".to_string()]
        );
    }

    /// 판정: 모든 단일 장애가 맞으면 `ok`, 여유는 가장 나쁜 장애 뒤 남는 메모리, `worst`는 그 노드.
    #[test]
    fn readiness_takes_the_worst_single_failure() {
        let (a, b, c) = (node("a", 8192), node("b", 8192), node("c", 4096));
        let inv = Inventory {
            nodes: vec![a.clone(), b.clone(), c.clone()],
            vms: vec![
                vm("x", &a, 2048, Some(json!({}))),
                vm("y", &b, 1024, Some(json!({}))),
            ],
            ..Default::default()
        };
        let scorer = Scorer::default();
        let cases: Vec<(&Node, FailureOutcome)> = inv
            .nodes
            .iter()
            .map(|n| (n, failure_outcome(&inv, &[n.id], all, &scorer)))
            .collect();
        let r = readiness(&inv, &cases, None);
        assert_eq!(r.level, ReadinessLevel::Ok);
        // a가 죽으면 x(2048)는 b로: b 8192−3072 + c 4096 = 9216. b가 죽으면 y는 a로: a 8192−3072 + c 4096 = 9216.
        // c가 죽으면 옮길 것 없음: 6144 + 7168 = 13312.
        assert_eq!(
            r.nodes.iter().map(|n| n.spare_mib).collect::<Vec<_>>(),
            vec![9216, 9216, 13312]
        );
        assert_eq!((r.spare_mib, r.worst.as_deref()), (9216, Some("a")));
        assert_eq!(r.nodes[0].ha_vms, 1);
    }

    /// 표를 든 덮어쓰기([`Assign::indexed`])의 셈은 표 없이 VM 전체를 훑는 셈과 같다: 할당 합·점수(남은 메모리)·부하가
    /// 덮어쓰기(옮김·빼기)와 `skip`을 따라 모두 같다. 마이그레이션 중인 VM과 꺼진 VM도 섞는다.
    #[test]
    fn indexed_sums_match_the_full_scan() {
        let mut inv = large();
        inv.vms.truncate(400);
        inv.vms[3].spec.power = PowerState::Stopped;
        let (n0, n1, n2) = (inv.nodes[0].id, inv.nodes[1].id, inv.nodes[2].id);
        inv.vms[5].status.migration = Some(orbivisor_types::vm::MigrationStatus {
            node: n2,
            task: Uuid::nil(),
            disks: vec![],
        });
        let loads = Loads::new(
            inv.nodes
                .iter()
                .map(|n| {
                    let load = crate::score::NodeLoad {
                        cpu5: Some(0.3),
                        mem_used_mib: Some(10_000),
                        vms: inv
                            .vms
                            .iter()
                            .filter(|v| v.spec.node == Some(n.id))
                            .map(|v| {
                                (
                                    v.id,
                                    orbivisor_types::placement::VmLoad {
                                        id: v.id,
                                        cpu: Some(400),
                                        mem: Some(1000),
                                    },
                                )
                            })
                            .collect(),
                        ..Default::default()
                    };
                    (n.id, load)
                })
                .collect(),
        );
        let scorer = Scorer {
            loads: &loads,
            policy: Default::default(),
        };
        let mut plain = Assign::default();
        let mut indexed = Assign::indexed(&inv);
        for a in [&mut plain, &mut indexed] {
            for v in inv.vms.iter().filter(|v| v.spec.node == Some(n0)) {
                a.unplace(v.id);
            }
            a.place(inv.vms[0].id, n1);
            a.place(inv.vms[3].id, n1);
            a.place(inv.vms[64].id, n2);
            a.place(Uuid::nil(), n1);
        }
        let probe = &inv.vms[1];
        for n in &inv.nodes[..8] {
            for skip in [
                vec![],
                vec![probe.id],
                vec![inv.vms[0].id, inv.vms[1].id, Uuid::nil()],
            ] {
                assert_eq!(
                    placement::allocated_mib(n, &inv, &plain, &skip),
                    placement::allocated_mib(n, &inv, &indexed, &skip)
                );
            }
            assert_eq!(
                placement::score_with(probe, n, &inv, &plain, &scorer),
                placement::score_with(probe, n, &inv, &indexed, &scorer)
            );
        }
    }

    /// 큰 클러스터(64노드 × VM 3000 — HA 1500, 규칙 50, 그룹 10). 노드는 이름 순, 규칙은 VM 이름으로.
    pub(crate) fn large() -> Inventory {
        let nodes: Vec<Node> = (0..64)
            .map(|i| node(&format!("n{i:02}"), 262_144))
            .collect();
        let mut vms = Vec::new();
        for i in 0..3000 {
            let on = &nodes[i % 64];
            let ha = ((i / 64) % 2 == 0).then(|| {
                if i % 10 == 0 {
                    json!({ "group": format!("g{}", (i / 10) % 10) })
                } else {
                    json!({})
                }
            });
            vms.push(vm(&format!("vm{i:04}"), on, 4096, ha));
        }
        let rules = (0..50)
            .map(|r| {
                let members: Vec<String> =
                    (0..6).map(|k| format!("vm{:04}", r * 60 + k * 2)).collect();
                let kind = if r % 2 == 0 {
                    "soft-anti-affinity"
                } else {
                    "anti-affinity"
                };
                rule(
                    &format!("r{r:02}"),
                    json!({ "kind": kind, "vms": members, "ha_may_violate": true }),
                )
            })
            .collect();
        let groups = (0..10)
            .map(|g| {
                let members: Vec<serde_json::Value> = (0..8)
                    .map(|k| json!({ "node": format!("n{:02}", (g * 6 + k) % 64), "priority": k }))
                    .collect();
                group(&format!("g{g}"), json!({ "nodes": members }))
            })
            .collect();
        Inventory {
            nodes,
            vms,
            rules,
            groups,
            ..Default::default()
        }
    }

    /// 성능(설계 §6): 단일 장애 < 300 ms, 미리 고르기 64가지 < 5 s. release에서 `--ignored simulate_large`.
    #[test]
    #[ignore]
    fn simulate_large_failures() {
        let inv = large();
        let scorer = Scorer::default();
        let t = std::time::Instant::now();
        let one = failure_outcome(&inv, &[inv.nodes[0].id], all, &scorer);
        let single = t.elapsed();
        assert_eq!(one.moves.len() + one.stranded.len(), 24);
        let t = std::time::Instant::now();
        let cases: Vec<(&Node, FailureOutcome)> = inv
            .nodes
            .iter()
            .map(|n| (n, failure_outcome(&inv, &[n.id], all, &scorer)))
            .collect();
        let r = readiness(&inv, &cases, None);
        let every = t.elapsed();
        eprintln!(
            "simulate_large: single failure {single:?}, 64 failures + readiness {every:?} ({:?})",
            r.level
        );
        assert!(single < std::time::Duration::from_millis(300), "{single:?}");
        assert!(every < std::time::Duration::from_secs(5), "{every:?}");
    }
}
