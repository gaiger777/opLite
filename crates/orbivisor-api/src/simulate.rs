//! HA 시뮬레이션 핵심(계획 81 설계 §3.4): 노드 집합이 죽었을 때 HA 복구가 할 일. 리더의 미리 고르기([`crate::ha`]의
//! `plan`)와 시뮬레이션이 이 함수를 부르고, 실제 복구(`recover_node`)는 같은 조각([`recovery_round`]·[`may_receive`]·
//! [`recovery_pick`]·[`count_move`])을 VM마다 쓰기와 함께 부른다 — 따로 흉내 내지 않으므로 조건이 늘어도 어긋나지 않는다.

use orbivisor_types::node::Node;
use uuid::Uuid;

use crate::ha::{Pick, count_move, may_receive, recovery_pick, recovery_round};
use crate::placement::Assign;
use crate::scheduler::Inventory;
use crate::score::Scorer;

/// HA VM 하나를 옮기는 것
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Move {
    pub vm: Uuid,
    /// 죽은 노드
    pub from: Uuid,
    pub to: Uuid,
}

/// 노드 집합이 죽었을 때 HA 복구가 할 일([`failure_outcome`])
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FailureOutcome {
    /// 옮기는 HA VM(복구 차례 — 죽은 노드 차례, 그 안에서 복구 순서)
    pub moves: Vec<Move>,
}

/// 노드 집합 `failed`가 죽었을 때 HA 복구가 할 일. `eligible`은 받을 수 있는 노드의 부르는 쪽 조건이다(복구는 리스·HA
/// 검사·끄는 중, 미리 고르기는 리스, 시뮬레이션은 Raft 상태). 죽은 노드와 그 VM의 마이그레이션을 받던 노드는 늘 뺀다.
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
    // 앞 노드들의 회차에서 옮긴 자리
    let mut moved = Assign::default();
    for node in inv.nodes.iter().filter(|n| failed.contains(&n.id)) {
        let mut assign = moved.clone();
        for vm in recovery_round(inv, node.id, &mut assign) {
            let ok = |n: &Node| may_receive(n, vm, failed) && eligible(n);
            let target = match recovery_pick(vm, inv, &assign, ok, scorer, node) {
                Pick::Node(t) | Pick::Violating(t, _) => t,
                Pick::NoNode(_) | Pick::Blocked(_) => continue,
            };
            count_move(&mut assign, vm, target);
            count_move(&mut moved, vm, target);
            out.moves.push(Move {
                vm: vm.id,
                from: node.id,
                to: target,
            });
        }
    }
    out
}
