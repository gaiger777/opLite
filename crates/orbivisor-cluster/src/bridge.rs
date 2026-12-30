//! 위트니스가 리더 자리를 잠깐 잇는 것(계획 197). 모든 노드가 띄운다.
//!
//! 위트니스는 스스로 선거에 나서지 않는다. 그런데 리더가 자기와 위트니스만으로 확정한 기록을 다른 일반 노드가 받기 전에 죽으면,
//! 남은 일반 노드는 기록이 짧아 위트니스의 표를 받지 못하고 그 기록은 위트니스에만 있어 리더가 끝내 생기지 않는다. 그때만:
//!
//! - 위트니스: 기록이 짧은 투표 멤버의 투표 요청을 거절했고 리더의 리스가 끝났으면 리더가 되어 빠진 기록을 넘긴다
//!   (openraft의 복제 그대로). 그동안 쓰기는 받지 않는다(`leader::execute`).
//! - 일반 노드: 리더가 위트니스이고 그 임기의 기록을 적용했으면(앞의 기록이 모두 있다) 선거에 나선다. 여럿이면 차례로 나선다.
//! - 나서는 노드가 없으면(이 기능을 모르는 옛 버전) 위트니스가 하트비트를 끊고 요청도 받지 않아 스스로 나서게 한다.

use std::sync::atomic::Ordering;
use std::time::Duration;

use openraft::error::Fatal;
use openraft::{Raft, ServerState};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::resource::ResourceSpec;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::cluster::{Cluster, NodeHandle};
use crate::store::get_object;
use crate::types::{NodeId, TypeConfig};

/// 살펴보는 간격
const TICK: Duration = Duration::from_millis(200);
/// 선거 한 번의 결과를 기다리는 시간과 거듭하는 횟수. 상대의 임기가 앞서거나 지금 리더의 리스가 남았으면 첫 번은 진다.
const ELECTION_WAIT: Duration = Duration::from_millis(300);
const WITNESS_ELECTIONS: usize = 5;
/// 일반 노드는 다른 노드들에 남은 위트니스의 리스(2초)가 끝날 때까지 거듭한다.
const MEMBER_ELECTIONS: usize = 10;
/// 이어받을 노드가 여럿이면 노드 id 순서로 이만큼씩 늦게 나선다. 함께 나서면 id가 큰 후보가 갓 뽑힌 리더를 밀어낸다.
const TURN: Duration = Duration::from_millis(500);
/// 따라잡은 노드가 있는데도 위트니스가 이만큼 리더로 남으면 조용해진다.
const YIELD_AFTER: Duration = Duration::from_millis(1500);
/// 조용히 기다리는 시간. 넘으면 다시 하트비트를 보내, 돌아온 노드에 기록을 넘긴다.
const YIELD_FOR: Duration = Duration::from_secs(12);

pub struct LeaderBridge {
    task: JoinHandle<()>,
}

impl LeaderBridge {
    pub fn spawn(cluster: &Cluster) -> Self {
        let node = cluster.node_handle();
        Self {
            task: tokio::spawn(async move {
                if node.witness {
                    run_witness(node).await
                } else {
                    run_member(node).await
                }
            }),
        }
    }

    pub async fn shutdown(mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
    }
}

impl Drop for LeaderBridge {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn run_witness(node: NodeHandle) {
    // 이어받을 노드가 따라잡은 때와 조용해진 때
    let mut ready: Option<Instant> = None;
    let mut quiet: Option<Instant> = None;
    loop {
        tokio::select! {
            () = node.behind.notified() => {
                if let Some(raft) = node.raft()
                    && leader_is_gone(&raft).await
                {
                    tracing::warn!(
                        "a node that asks for votes lacks records only this witness has; leading until it has them"
                    );
                    stand(&raft, WITNESS_ELECTIONS).await;
                }
            }
            () = tokio::time::sleep(TICK) => {}
        }
        let Some(raft) = node.raft() else { continue };
        let m = raft.metrics().borrow().clone();
        let leading = m.state == ServerState::Leader;
        // learner와 다른 위트니스는 이어받지 못한다.
        let can_lead = |id: NodeId| {
            let members = m.membership_config.membership();
            members.voter_ids().any(|v| v == id) && is_witness(&node, id) != Some(true)
        };
        let caught_up = leading
            && m.replication.iter().flatten().any(|(id, log)| {
                *id != node.id() && log.map(|l| l.index) >= m.last_log_index && can_lead(*id)
            });
        ready = caught_up.then(|| ready.unwrap_or_else(Instant::now));
        let was_quiet = quiet.is_some();
        quiet = match quiet {
            Some(at) => (leading && at.elapsed() < YIELD_FOR).then_some(at),
            None => ready
                .is_some_and(|at| at.elapsed() >= YIELD_AFTER)
                .then(Instant::now),
        };
        if quiet.is_some() != was_quiet {
            node.quiet.store(quiet.is_some(), Ordering::Relaxed);
            raft.runtime_config().heartbeat(quiet.is_none());
            ready = None;
        }
    }
}

/// 리더의 리스가 끝날 때까지 새 소식이 없었는지. 리스가 남았으면 끝날 때까지 기다려 다시 본다. 이 노드가 리더면 아니다. 방금 다른
/// 후보에게 표를 주었어도 그만큼 기다린다.
async fn leader_is_gone(raft: &Raft<TypeConfig>) -> bool {
    if raft.metrics().borrow().state == ServerState::Leader {
        return false;
    }
    let lease = Duration::from_millis(raft.config().election_timeout_max);
    match last_heard(raft).await {
        Ok(Some(at)) => {
            tokio::time::sleep_until(at + lease).await;
            matches!(last_heard(raft).await, Ok(now) if now == Some(at))
        }
        Ok(None) => true,
        Err(_) => false,
    }
}

/// 리더의 소식이나 다른 후보의 투표 요청을 마지막으로 받아들인 때
#[allow(clippy::result_large_err)] // openraft의 오류 그대로
async fn last_heard(raft: &Raft<TypeConfig>) -> Result<Option<Instant>, Fatal<NodeId>> {
    raft.with_raft_state(|s| s.vote_last_modified()).await
}

async fn run_member(node: NodeHandle) {
    // 마지막으로 본 일반 노드 리더. 위트니스가 리더면 죽은 노드다.
    let mut lost: Option<NodeId> = None;
    // 이어받을 수 있게 된 때와 그때부터 마지막으로 본 위트니스의 소식
    let mut ready: Option<(Instant, Option<Instant>)> = None;
    loop {
        tokio::time::sleep(TICK).await;
        let Some(raft) = node.raft() else { continue };
        let m = raft.metrics().borrow().clone();
        let Some(leader) = m.current_leader.filter(|l| *l != node.id()) else {
            ready = None;
            continue;
        };
        let has_all = m
            .last_applied
            .is_some_and(|l| l.leader_id.term == m.current_term);
        // 선거를 꺼 둔 노드(계획 142)와 learner는 나서지 않는다.
        let may_lead = m.state == ServerState::Follower && !node.elect_held.load(Ordering::Relaxed);
        match is_witness(&node, leader) {
            Some(true) if has_all && may_lead => {}
            witness => {
                if witness != Some(true) {
                    lost = Some(leader);
                }
                ready = None;
                continue;
            }
        }
        let Ok(heard) = last_heard(&raft).await else {
            continue;
        };
        let (since, before) = *ready.get_or_insert((Instant::now(), heard));
        ready = Some((since, heard));
        let ahead = m
            .membership_config
            .membership()
            .voter_ids()
            .filter(|v| *v < node.id() && Some(*v) != lost && is_witness(&node, *v) != Some(true))
            .count();
        // 다시 시작한 노드에는 예전 위트니스가 리더로 남아 있을 수 있고, 앞 차례의 노드가 이어받는 중일 수도 있다. 소식이 새로
        // 와야 지금의 리더다.
        if heard != before && since.elapsed() >= TURN * ahead as u32 {
            tracing::info!(%leader, "a witness leads; taking over");
            stand(&raft, MEMBER_ELECTIONS).await;
            ready = None;
        }
    }
}

/// 노드 `id`가 위트니스인지. 아직 등록하지 않았으면 `None`
fn is_witness(node: &NodeHandle, id: NodeId) -> Option<bool> {
    let raw = get_object(node.db(), NodeSpec::KIND, id.0).ok()??;
    let spec: NodeSpec = serde_json::from_value(raw.spec).ok()?;
    Some(spec.witness)
}

/// 이 노드나 다른 노드가 새 임기의 리더가 될 때까지 선거에 나선다.
async fn stand(raft: &Raft<TypeConfig>, elections: usize) {
    let term = raft.metrics().borrow().current_term;
    for _ in 0..elections {
        if raft.trigger().elect().await.is_err() {
            return;
        }
        let settled = raft
            .wait(Some(ELECTION_WAIT))
            .metrics(
                |m| m.current_term > term && m.current_leader.is_some(),
                "a leader of a new term",
            )
            .await;
        if settled.is_ok() {
            return;
        }
    }
}
