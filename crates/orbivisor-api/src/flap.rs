//! HA 플랩 감지(계획 117 §b). 판단은 리더가 한다(설계 §5 "누가 판단하나"): 리더의 HA 틱이 노드마다 리스 나이를 보고,
//! 그 노드 `fence_after`의 절반 넘게 끊겼다가 돌아오면 "리스 끊김" 하나로 센다. 셈은 노드 상태 `lease_losses`(창 안의
//! 시각)에 써서 리더가 바뀌어도 남고, 창 안의 수가 문턱(설정 `ha_flap`, 기본 10분에 3번) 이상이면 `unstable`을 둔다(경보
//! `node_unstable`). 끊김마다 기록 Task `node-lease-lost`를 남긴다(홈 "지난 24시간"). `premigrate`면 불안정 노드의 켜진 HA VM을
//! 라이브 마이그레이션으로 다른 노드에 미리 옮긴다(한 틱에 노드마다 하나).
//!
//! 셈([`Gaps::observe`]·[`next_status`])은 순수 함수다 — 장애 미리보기(`ha_sim`)도 같은 함수로 플랩을 센다.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_types::node::{HA_FLAP, Node, NodeSpec, NodeUnstable};
use orbivisor_types::resource::Resource;
use orbivisor_types::settings::HaFlap;
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState, TaskStatus};
use orbivisor_types::vm::VmPhase;
use tokio::time::Instant;
use uuid::Uuid;

use crate::ha::{Ctx, Pick, create, pick_live, runs_ha, update_status_checked};
use crate::placement::Assign;
use crate::scheduler::Inventory;
use crate::score::Scorer;
use crate::vms::{RuleCheck, start_migration};

/// 리스가 그 노드 `fence_after`의 이 몫(분모) 넘게 끊겨야 끊김으로 센다: 1초 갱신 몇 번 놓친 것은 세지 않고, 자기 펜싱까지
/// 절반 넘게 간 것만 센다.
pub(crate) const LOSS_FRACTION: u32 = 2;

/// 미리 옮기기를 시작한 VM을 다시 보지 않는 시간(마이그레이션 Task가 VM 상태에 닿을 때까지)
const PREMIGRATE_HOLD: Duration = Duration::from_secs(60);

/// 노드 하나의 끊김 문턱: `fence_after`의 절반(1초 이상)
pub(crate) fn loss_after(fence_after: Duration) -> Duration {
    (fence_after / LOSS_FRACTION).max(Duration::from_secs(1))
}

/// 리더 메모리: 지금 끊긴 노드와 그동안 본 가장 긴 리스 나이. 오래 리더가 아니었다가 새 임기를 맞으면 비운다(새 리더는 임기
/// 시작부터 센다 — 선출 동안의 끊김을 노드 탓으로 세지 않는다). 다만 이 리더가 곧바로 다시 뽑혔으면(앞 틱이
/// [`KEEP_ACROSS_TERMS`] 안) 열린 끊김을 이어 센다: 끊겼던 투표 멤버는 돌아올 때 더 높은 임기로 선거를 일으키므로(Raft
/// pre-vote 없음) 끊김마다 임기가 바뀐다(계획 117 실험실).
#[derive(Debug, Default)]
pub(crate) struct Gaps {
    term: u64,
    /// 마지막으로 센 때
    seen: Option<Instant>,
    open: BTreeMap<Uuid, Gap>,
    /// 미리 옮기기를 시작한 VM과 그 때
    premigrating: BTreeMap<Uuid, Instant>,
}

/// 열린 끊김: 가장 긴 나이, 끊기기 전 마지막 갱신, 앞 임기에서 이어 온 것인지
#[derive(Debug, Clone, Copy)]
struct Gap {
    peak: Duration,
    last: Instant,
    carried: bool,
}

/// 새 임기에도 열린 끊김을 이어 세는, 앞 틱과의 최대 간격(선거 몇 초 + 리더 틱)
const KEEP_ACROSS_TERMS: Duration = Duration::from_secs(10);

/// 한 노드의 리스: 나이(이 임기에 갱신이 없으면 임기 기준점부터), 끊김 문턱, 이 임기에 갱신이 왔는지
#[derive(Debug, Clone, Copy)]
pub(crate) struct Age {
    pub node: Uuid,
    pub age: Duration,
    pub after: Duration,
    pub renewed: bool,
}

impl Gaps {
    /// 한 틱의 리스 나이로 끊김을 센다. `leader_fresh`는 리더 자기 리스가 새로운지다(아니면 리더 쪽 멈춤이므로 새 끊김을
    /// 열지 않는다). 돌아온 노드의 (노드, 끊긴 초)를 돌려준다.
    pub(crate) fn observe(
        &mut self,
        term: u64,
        ages: &[Age],
        leader_fresh: bool,
        now: Instant,
    ) -> Vec<(Uuid, u64)> {
        if term != self.term {
            self.term = term;
            let quick = self
                .seen
                .is_some_and(|s| now.saturating_duration_since(s) <= KEEP_ACROSS_TERMS);
            if quick {
                for g in self.open.values_mut() {
                    g.carried = true;
                }
            } else {
                self.open.clear();
            }
        }
        self.seen = Some(now);
        let mut back = Vec::new();
        for a in ages {
            let node = a.node;
            match self.open.get_mut(&node) {
                // 앞 임기에서 이어 온 끊김: 새 임기의 리스 표는 비므로 이 임기에 갱신이 와야 돌아온 것이다. 끊긴 시간은
                // 끊기기 전 마지막 갱신부터 돌아온 갱신까지다.
                Some(g) if g.carried && a.renewed && a.age < a.after => {
                    let at = now.checked_sub(a.age).unwrap_or(now);
                    back.push((node, at.saturating_duration_since(g.last).as_secs()));
                    self.open.remove(&node);
                }
                Some(g) if g.carried => {}
                Some(g) if a.age < a.after => {
                    back.push((node, g.peak.as_secs().max(a.age.as_secs())));
                    self.open.remove(&node);
                }
                Some(g) => g.peak = g.peak.max(a.age),
                None if a.age >= a.after && leader_fresh => {
                    self.open.insert(
                        node,
                        Gap {
                            peak: a.age,
                            last: now.checked_sub(a.age).unwrap_or(now),
                            carried: false,
                        },
                    );
                }
                None => {}
            }
        }
        // 노드 목록에서 빠진 노드는 잊는다.
        self.open.retain(|n, _| ages.iter().any(|a| a.node == *n));
        back
    }
}

/// 노드 상태의 셈을 다음 값으로: 창 밖의 시각을 빼고 `add`(돌아온 끊김의 시각)를 더한 뒤, 창 안의 수가 문턱 이상이면 불안정
/// (처음 넘은 때를 지킨다), 아니면 표시를 지운다. 바뀌지 않으면 같은 값이다.
pub(crate) fn next_status(
    losses: &[u64],
    unstable: Option<NodeUnstable>,
    add: Option<u64>,
    now: u64,
    flap: HaFlap,
) -> (Vec<u64>, Option<NodeUnstable>) {
    let from = now.saturating_sub(flap.window_secs);
    let mut kept: Vec<u64> = losses.iter().copied().filter(|at| *at > from).collect();
    if let Some(at) = add {
        kept.push(at);
    }
    kept.sort_unstable();
    // 한도: 문턱의 두 배(끝 것들)까지만 둔다.
    let cap = usize::try_from(flap.count.saturating_mul(2)).unwrap_or(usize::MAX);
    if kept.len() > cap {
        kept.drain(..kept.len() - cap);
    }
    let n = u32::try_from(kept.len()).unwrap_or(u32::MAX);
    let unstable = (n >= flap.count).then(|| NodeUnstable {
        since: unstable.map_or(now, |u| u.since),
        losses: n,
    });
    (kept, unstable)
}

/// 리더 HA 틱의 플랩 단계. 모든 노드가 `ha-flap`을 알 때만 쓴다(옛 노드는 새 칸·Task를 풀지 못함).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn tick(
    ctx: Ctx<'_>,
    gaps: &mut Gaps,
    inv: &Inventory,
    term: u64,
    ages: &[Age],
    leader_fresh: bool,
    flap: HaFlap,
    scorer: &Scorer<'_>,
    ready: impl Fn(&Node) -> bool,
    now: Instant,
) {
    if !orbivisor_types::node::all_have(&inv.nodes, HA_FLAP) {
        return;
    }
    let back = gaps.observe(term, ages, leader_fresh, now);
    let unix = crate::auth::unix_now();
    let mut added: BTreeMap<Uuid, u64> = BTreeMap::new();
    for (node, secs) in &back {
        added.insert(*node, unix);
        record(ctx, *node, *secs).await;
        let name = inv
            .nodes
            .iter()
            .find(|n| n.id == *node)
            .map(|n| n.name.as_str());
        tracing::warn!(
            node = name.unwrap_or_default(),
            secs,
            "the HA lease of a node was lost and came back"
        );
    }
    for n in &inv.nodes {
        let add = added.get(&n.id).copied();
        if add.is_none() && n.status.lease_losses.is_empty() && n.status.unstable.is_none() {
            continue;
        }
        let next = next_status(&n.status.lease_losses, n.status.unstable, add, unix, flap);
        if next.0 == n.status.lease_losses && next.1 == n.status.unstable {
            continue;
        }
        if next.1.is_some() && n.status.unstable.is_none() {
            tracing::warn!(node = %n.name, losses = next.0.len(), "the node is unstable: its HA lease keeps dropping");
        }
        write(ctx, n.id, next).await;
    }
    gaps.premigrating
        .retain(|_, at| now.saturating_duration_since(*at) < PREMIGRATE_HOLD);
    if flap.premigrate {
        premigrate(ctx, gaps, inv, scorer, &ready, now).await;
    }
}

/// 노드 상태의 셈을 쓴다(revision 확인, 바뀌었으면 다시 읽어 그 값에서 다시 센다 — 몇 번만).
async fn write(ctx: Ctx<'_>, node: Uuid, next: (Vec<u64>, Option<NodeUnstable>)) {
    for _ in 0..3 {
        let Ok(Some(current)) = ctx.cluster.get::<NodeSpec>(node) else {
            return;
        };
        let mut status = current.status.clone();
        status.lease_losses = next.0.clone();
        status.unstable = next.1;
        match update_status_checked::<NodeSpec>(ctx, node, current.revision, &status).await {
            Ok(_) => return,
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => {
                tracing::debug!(node = %node, error = %e, "cannot write the lease-loss count; will retry");
                return;
            }
        }
    }
}

/// 기록 Task `node-lease-lost`
async fn record(ctx: Ctx<'_>, node: Uuid, secs: u64) {
    let mut record: Task = Resource::new(
        "",
        TaskSpec {
            op: TaskOp::NodeLeaseLost { secs },
            target: node,
            node,
        },
    );
    record.name = record.id.to_string();
    // 실행기는 끝난 Task를 실행하지 않는다.
    record.status = TaskStatus::record(TaskState::Succeeded, None);
    if let Err(e) = create(ctx, &record).await {
        tracing::warn!(node = %node, error = %e, "cannot record the lease loss");
    }
}

/// 불안정 노드의 켜진 HA VM을 하나씩 다른(불안정하지 않고 리스가 새로운) 노드로 라이브 마이그레이션한다. 노드마다 진행 중인
/// 마이그레이션이 없을 때 이름 순으로 하나.
async fn premigrate(
    ctx: Ctx<'_>,
    gaps: &mut Gaps,
    inv: &Inventory,
    scorer: &Scorer<'_>,
    ready: &impl Fn(&Node) -> bool,
    now: Instant,
) {
    let unstable: BTreeSet<Uuid> = inv
        .nodes
        .iter()
        .filter(|n| n.status.unstable.is_some())
        .map(|n| n.id)
        .collect();
    for node in &unstable {
        let mut vms: Vec<_> = inv
            .vms
            .iter()
            .filter(|vm| runs_ha(vm, *node) && vm.status.phase == VmPhase::Running)
            .collect();
        if vms
            .iter()
            .any(|vm| vm.status.migration.is_some() || gaps.premigrating.contains_key(&vm.id))
        {
            continue;
        }
        vms.sort_by(|a, b| a.name.cmp(&b.name));
        let Some(vm) = vms.first() else { continue };
        let eligible = |n: &Node| n.id != *node && !unstable.contains(&n.id) && ready(n);
        let target = match pick_live(vm, inv, &Assign::default(), eligible, scorer) {
            Pick::Node(t) | Pick::Violating(t, _) => t,
            _ => continue,
        };
        gaps.premigrating.insert(vm.id, now);
        match start_migration(
            ctx.state,
            vm.id,
            target,
            None,
            vm.spec.node,
            RuleCheck::Enforce,
        )
        .await
        {
            Ok((task, _)) => {
                tracing::warn!(vm = %vm.name, task = %task.id, "the node is unstable; migrating its HA VM away in advance");
            }
            Err(e) => {
                tracing::info!(vm = %vm.name, error = %e.message, "cannot migrate the HA VM away from the unstable node");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAST: Duration = Duration::from_secs(5);

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn age(node: Uuid, secs: u64, renewed: bool) -> Age {
        Age {
            node,
            age: Duration::from_secs(secs),
            after: FAST,
            renewed,
        }
    }

    /// 문턱(fence_after/2) 넘게 끊겼다가 돌아오면 끊김 하나(가장 긴 나이), 문턱 아래 깜빡임은 세지 않는다.
    #[test]
    fn a_gap_counts_once_when_the_lease_comes_back() {
        let mut g = Gaps::default();
        let a = id(1);
        let t0 = Instant::now();
        let mut o = |s: u64| g.observe(1, &[age(a, s, true)], true, t0 + Duration::from_secs(30));
        assert!(o(3).is_empty(), "below the threshold");
        assert!(o(0).is_empty(), "a short blip is not a loss");
        assert!(o(5).is_empty());
        assert!(o(8).is_empty(), "still lost");
        assert_eq!(o(0), vec![(a, 8)]);
        assert!(o(0).is_empty(), "counted once");
        assert_eq!(loss_after(Duration::from_secs(10)), FAST);
        assert_eq!(loss_after(Duration::from_secs(1)), Duration::from_secs(1));
    }

    /// 리더 자기 리스가 오래됐으면(리더 쪽 멈춤) 새 끊김을 열지 않고, 오래 리더가 아니었다가 새 임기를 맞으면 열린 끊김을 버린다.
    #[test]
    fn leader_stalls_and_new_terms_do_not_count() {
        let mut g = Gaps::default();
        let a = id(1);
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let lost = [age(a, 9, true)];
        let fresh = [age(a, 0, true)];
        g.observe(1, &lost, false, at(0));
        assert!(g.observe(1, &fresh, true, at(1)).is_empty());
        g.observe(1, &lost, true, at(2));
        assert!(
            g.observe(2, &fresh, true, at(60)).is_empty(),
            "a new term after a long pause starts over"
        );
    }

    /// 끊긴 노드가 돌아오며 더 높은 임기로 선거를 일으켜(Raft pre-vote 없음) 같은 리더가 곧 다시 뽑히면 열린 끊김을 이어 센다 —
    /// 새 임기의 리스 표는 비므로 그 임기에 갱신이 온 뒤에야(나이가 임기 시작부터 잰 것보다 짧아야) 돌아온 것이다. 끊긴 시간은
    /// 앞 임기의 나이 + 새 임기 시작부터 갱신까지다(계획 117 실험실).
    #[test]
    fn a_quick_reelection_keeps_the_open_gap() {
        let mut g = Gaps::default();
        let a = id(1);
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        assert!(g.observe(1, &[age(a, 0, true)], true, at(0)).is_empty());
        assert!(g.observe(1, &[age(a, 9, true)], true, at(9)).is_empty());
        // 새 임기(2초 선거): 표가 비어 나이는 임기 시작부터 — 아직 갱신이 없으니 돌아온 것이 아니다.
        assert!(g.observe(2, &[age(a, 0, false)], true, at(11)).is_empty());
        assert!(g.observe(2, &[age(a, 1, false)], true, at(12)).is_empty());
        // 13초에 갱신: 0초의 마지막 갱신부터 13초 끊김 하나
        assert_eq!(
            g.observe(2, &[age(a, 0, true)], true, at(13)),
            vec![(a, 13)]
        );
        assert!(
            g.observe(2, &[age(a, 0, true)], true, at(14)).is_empty(),
            "counted once"
        );
    }

    /// 창 밖의 시각은 빠지고, 문턱 이상이면 불안정(처음 넘은 때를 지킴), 아래로 줄면 지운다.
    #[test]
    fn the_window_count_sets_and_clears_unstable() {
        let flap = HaFlap::default();
        let (l, u) = next_status(&[], None, Some(100), 100, flap);
        assert_eq!((l.clone(), u), (vec![100], None));
        let (l, u) = next_status(&l, u, Some(200), 200, flap);
        assert_eq!(u, None);
        let (l, u) = next_status(&l, u, Some(300), 300, flap);
        assert_eq!(
            u,
            Some(NodeUnstable {
                since: 300,
                losses: 3
            })
        );
        let (l, u) = next_status(&l, u, Some(400), 400, flap);
        assert_eq!(
            u,
            Some(NodeUnstable {
                since: 300,
                losses: 4
            }),
            "since is kept"
        );
        // 700초: 100은 창(600초) 밖 → 3개 남아 여전히 불안정
        let (l, u) = next_status(&l, u, None, 700, flap);
        assert_eq!(
            (l.clone(), u.map(|u| u.losses)),
            (vec![200, 300, 400], Some(3))
        );
        // 801초: 200도 밖 → 2개, 풀림
        let (l, u) = next_status(&l, u, None, 801, flap);
        assert_eq!((l.clone(), u), (vec![300, 400], None));
        // 바뀌지 않으면 같은 값
        assert_eq!(next_status(&l, u, None, 802, flap), (l, None));
        // 문턱 2·창 60초
        let two = HaFlap {
            count: 2,
            window_secs: 60,
            premigrate: false,
        };
        let (l, u) = next_status(&[10], None, Some(30), 30, two);
        assert_eq!((l, u.map(|u| u.losses)), (vec![10, 30], Some(2)));
    }
}
