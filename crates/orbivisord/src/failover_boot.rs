//! 노드 2대 넘겨받기(계획 142)의 켜질 때 지킴. 클러스터 저장소를 열기 전에 돈다.
//!
//! 1. 대기 노드가 남긴 올라감 표시가 있으면 이 노드만 투표 멤버로 고친다.
//! 2. 저장소를 옆으로 옮기고 돌아오는 중(표시)이면 묻지 않고 선거를 끈 채 연다. 새 주 노드가 보낼 스냅숏은 넘겨받기 전에
//!    만든 것일 수 있어 옛 멤버십(이 노드가 단독 투표)을 담는다 — 선거를 켜 두면 그 틈에 혼자 이겨 새 주 노드를 무너뜨린다
//!    (실험실에서 찾음). 지킴이가 learner로 따르는 것을 본 뒤 켠다.
//! 3. 노드가 둘인 멤버십에서 이 노드가 단독 투표 노드면 상대에게 자리를 묻는다. 상대가 따르면 그대로 열고, 상대가 주 노드면
//!    저장소를 옆으로 옮겨 빈 저장소로(선거를 끈 채, 2처럼) 연다(커밋된 갈라진 꼬리는 Raft가 잘라 내지 못한다). 답이 없거나
//!    아직 모르면 투표를 낮추고 선거를 끈 채 연다 — 그 뒤는 `orbivisor_api::failover::Failover`가 이어 간다.

use std::path::Path;
use std::time::Duration;

use orbivisor_api::failover::AskError;
use orbivisor_cluster::twonode::{self, HeldStep};
use orbivisor_cluster::types::NodeId;
use orbivisor_peer::Peers;

/// 켜질 때 상대에게 묻는 시간
const ASK_TIMEOUT: Duration = Duration::from_secs(3);

/// 저장소를 어떻게 열지
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boot {
    /// 평소처럼 연다.
    Open,
    /// 선거를 끈 채 연다(상대를 확인하기 전).
    Held,
}

/// `dir`은 클러스터 저장소 디렉터리. 표시·멤버십을 읽지 못하면 로그로 남기고 평소처럼 연다. 붙잡아야 하는데 투표를 낮추지
/// 못하면(선거를 꺼도 리더로 돌아오므로) 시작을 실패로 돌린다 — systemd가 다시 시도한다.
pub async fn guard(dir: &Path, me: NodeId, peers: &Peers) -> anyhow::Result<Boot> {
    match twonode::apply_promote(dir, me) {
        // 상대를 끄고 확인했거나 운영자가 보증했다 — 다시 묻지 않고 바로 연다(물으면 꺼진 상대 때문에 붙잡힌다).
        Ok(Some(mark)) => {
            tracing::warn!(
                peer = %mark.peer,
                how = %mark.how,
                "two-node takeover: this node is now the only voter"
            );
            return Ok(Boot::Open);
        }
        Ok(None) => {}
        Err(e) => tracing::error!(error = %e, "two-node takeover: cannot apply the takeover mark"),
    }
    // 저장소를 옆으로 옮기고 돌아오는 중: 받을 스냅숏이 옛 멤버십(이 노드가 단독 투표)을 담을 수 있으니 선거를 끈 채 연다.
    // 지킴이가 learner로 리더를 따르는 것을 본 뒤 켠다.
    if twonode::rejoining(dir) {
        // 표시를 쓴 뒤 옮기기 전에 끊겼으면(옛 저장소가 그대로) 마저 옮긴다 — 옛 저장소는 커밋된 자기 투표로 리더가 된다.
        match twonode::finish_set_aside(dir, me, unix_now()) {
            Ok(Some(to)) => tracing::warn!(
                old = %to.display(),
                "two-node: the store still names this node the only voter; moved it aside again"
            ),
            Ok(None) => {}
            Err(e) => {
                // 옮기지 못하면 적어도 리더로 돌아오지 않게 투표를 낮춘다.
                tracing::error!(error = %e, "two-node: cannot move the old store aside; starting held");
                return hold(dir, me);
            }
        }
        tracing::info!(
            "two-node: rejoining the other node; elections stay off until this node follows it"
        );
        return Ok(Boot::Held);
    }
    let pair = match twonode::pair_in(dir, me) {
        Ok(Some(pair)) if pair.sole_voter => pair,
        Ok(_) => return Ok(Boot::Open),
        Err(e) => {
            tracing::warn!(error = %e, "two-node takeover: cannot read the membership");
            return Ok(Boot::Open);
        }
    };
    let term = twonode::vote_term(dir).unwrap_or(0);
    let step = match peers
        .failover_view(pair.peer, &pair.peer_addr, ASK_TIMEOUT)
        .await
    {
        Ok(view) => twonode::held_step(me, term, &view),
        Err(e) => match AskError::from_status(e.code(), e.message()) {
            // 옛 버전 상대(롤링 업그레이드 중)는 넘겨받기를 하지 않으므로 이 노드가 그대로 주 노드다.
            AskError::Old => {
                tracing::info!(peer = %pair.peer, "two-node: the other node runs an older version; starting as usual");
                HeldStep::Release
            }
            // 거절(빠진 노드 등): 붙잡힌 채 열고, 지킴이도 상대를 끄지 않는다.
            AskError::Refused(why) => {
                tracing::warn!(peer = %pair.peer, error = %why, "two-node: the other node refuses this node; starting held");
                HeldStep::Wait
            }
            AskError::Down(why) => {
                tracing::warn!(peer = %pair.peer, error = %why, "two-node: the other node does not answer; starting held");
                HeldStep::Wait
            }
        },
    };
    match step {
        HeldStep::Release => Ok(Boot::Open),
        HeldStep::Yield => match twonode::set_aside(dir, pair.peer, unix_now()) {
            Ok(to) => {
                tracing::warn!(
                    peer = %pair.peer,
                    old = %to.display(),
                    "two-node: the other node took over; joining it with an empty store (the old store is kept)"
                );
                Ok(Boot::Held)
            }
            Err(e) => {
                tracing::error!(error = %e, "two-node: cannot move the store aside; starting held");
                hold(dir, me)
            }
        },
        HeldStep::Wait => hold(dir, me),
    }
}

fn hold(dir: &Path, me: NodeId) -> anyhow::Result<Boot> {
    twonode::hold_leadership(dir, me).map_err(|e| {
        anyhow::anyhow!("two-node: cannot hold leadership before asking the other node: {e}")
    })?;
    Ok(Boot::Held)
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
