//! 노드 2대 넘겨받기(계획 142)의 저장소 쪽. 노드가 정확히 둘(투표 하나 + learner 하나)인 멤버십에서
//!
//! - 대기 노드(learner)는 주 노드의 전원을 끈 것을 확인하면(또는 운영자가 손으로 올리면) 올라감 표시([`PROMOTE_FILE`])를 쓰고
//!   다시 시작한다. 다시 열 때 Raft를 띄우기 전에 [`apply_promote`]가 [`force_single_voter`]로 이 노드만 투표 멤버로 고친다.
//! - 옛 주 노드가 돌아와 상대가 리더면 [`set_aside`]로 저장소를 옆으로 옮겨 빈 저장소로 연다. 커밋된 갈라진 꼬리는 Raft가
//!   잘라 내지 못하기 때문이다(openraft가 커밋된 로그를 자르려 하면 멈춘다).
//!
//! 어느 노드가 리더가 될지 고르는 판단(상대 묻기·펜싱)은 데몬이 한다.

use std::io::Write;
use std::path::{Path, PathBuf};

use openraft::Vote;
use redb::Database;
use serde::{Deserialize, Serialize};

use crate::DB_FILE;
use crate::recover::{QuorumState, force_single_voter, inspect};
use crate::store::{KEY_VOTE, META, StoreError, get_json, put_json};
use crate::types::{FailoverView, NodeId};

/// 올라감 표시(데이터 디렉터리 아래). 있으면 다음에 열 때 이 노드만 투표 멤버로 고친다.
pub const PROMOTE_FILE: &str = "promote.json";
/// 고친 뒤 표시를 옮기는 곳. 데몬이 리더가 된 뒤 감사 기록을 남기고 지운다([`take_promoted`]).
pub const PROMOTED_FILE: &str = "promoted.json";
/// 표시 파일 크기 상한(이보다 크면 읽지 않는다)
const MAX_MARK_BYTES: u64 = 4096;

/// 왜·어떻게 올라가는지
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromoteMark {
    /// 끈(또는 꺼졌다고 운영자가 보증한) 상대 노드
    pub peer: NodeId,
    /// `power:<방법>`(전원을 끄고 확인함) 또는 `manual`(운영자가 손으로)
    pub how: String,
    /// 손으로 올린 사용자 이름
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// 유닉스 초
    pub at: u64,
}

/// 노드가 둘인 멤버십에서 이 노드의 자리
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pair {
    /// 상대 노드
    pub peer: NodeId,
    /// 상대의 첫 클러스터 주소
    pub peer_addr: String,
    /// 이 노드만 투표 멤버(상대는 learner)
    pub sole_voter: bool,
    /// 이 노드만 learner(상대가 투표 멤버)
    pub standby: bool,
}

/// 멤버십이 이 노드와 다른 노드 하나뿐이고 joint가 아니면 그 자리. 위트니스는 늘 투표 멤버라 둘 다 투표 멤버면
/// (`sole_voter`·`standby` 모두 false) 넘겨받기 모드가 아니다.
pub fn pair_of(state: &QuorumState, me: NodeId) -> Option<Pair> {
    if state.joint() {
        return None;
    }
    let ids: Vec<NodeId> = state.membership.nodes().map(|(id, _)| *id).collect();
    if ids.len() != 2 || !ids.contains(&me) {
        return None;
    }
    let peer = *ids.iter().find(|id| **id != me)?;
    let voters: Vec<NodeId> = state.membership.voter_ids().collect();
    Some(Pair {
        peer,
        peer_addr: state.membership.get_node(&peer)?.addr().to_string(),
        sole_voter: voters == [me],
        standby: voters == [peer],
    })
}

/// 데이터 디렉터리의 저장소를 읽어(데몬이 열기 전에) 노드가 둘인 멤버십의 자리. 저장소가 없거나 비었으면 `None`.
pub fn pair_in(dir: &Path, me: NodeId) -> Result<Option<Pair>, StoreError> {
    let db = dir.join(DB_FILE);
    if !db.exists() {
        return Ok(None);
    }
    Ok(pair_of(&inspect(&db)?, me))
}

/// 저장소의 투표 임기(지킴 중인 두 노드가 견줄 때)
pub fn vote_term(dir: &Path) -> Result<u64, StoreError> {
    let db = dir.join(DB_FILE);
    if !db.exists() {
        return Ok(0);
    }
    Ok(inspect(&db)?.vote.map(|v| v.leader_id.term).unwrap_or(0))
}

/// 저장된 투표가 이 노드에 커밋된 것(리더였음)이면 같은 임기·같은 대상의 커밋되지 않은 투표로 낮춘다. openraft는 커밋된
/// 자기 투표로 열면 선거 설정과 상관없이 바로 리더로 돌아오므로, 넘겨받기 모드의 단독 투표 노드가 상대를 확인하기 전까지
/// 선거를 끈 채(팔로워로) 열려면 Raft를 띄우기 전에 부른다. 상대는 learner라 표를 청하지 않으므로 같은 임기에 다른 후보에게
/// 표를 줄 일이 없다. 낮췄으면 `true`.
pub fn hold_leadership(dir: &Path, me: NodeId) -> Result<bool, StoreError> {
    let db = Database::open(dir.join(DB_FILE))?;
    let txn = db.begin_write()?;
    let held = {
        let mut meta = txn.open_table(META)?;
        let vote: Option<Vote<NodeId>> = get_json(&meta, KEY_VOTE)?;
        match vote {
            Some(v) if v.is_committed() && v.leader_id.voted_for() == Some(me) => {
                put_json(&mut meta, KEY_VOTE, &Vote::new(v.leader_id.term, me))?;
                true
            }
            _ => false,
        }
    };
    txn.commit()?;
    Ok(held)
}

/// 붙잡힌 단독 투표 노드(옛 주 노드)가 상대의 자리를 보고 할 일
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeldStep {
    /// 선거를 켠다(상대가 learner로 이 노드를 투표 멤버로 안다, 또는 둘 다 붙잡혔는데 이 노드가 이김).
    Release,
    /// 상대가 주 노드다: 저장소를 옆으로 옮기고 빈 저장소로 다시 연다.
    Yield,
    /// 아직 모른다(상대가 다른 멤버십을 안다 — 따라잡는 중 등). 다시 묻는다.
    Wait,
}

/// `me`(임기 `my_term`)가 붙잡혀 있을 때 상대가 알린 자리(`view`)로 할 일을 고른다. 둘 다 붙잡힌 단독 투표 노드면 임기가
/// 높은 쪽, 같으면 node id가 작은 쪽이 이긴다(양쪽이 같은 규칙으로 서로 반대 답을 낸다).
pub fn held_step(me: NodeId, my_term: u64, view: &FailoverView) -> HeldStep {
    let peer = view.node;
    // 돌아오는 중인 상대는 선거를 끈 채라 리더가 될 수 없다. 넘겨받기 전 스냅숏을 받아 잠깐 단독 투표 노드처럼 보여도
    // 물러나면 넘겨받은 뒤의 데이터가 든 유일한 저장소를 옆으로 치우게 된다(보안 검토).
    if view.rejoining {
        return HeldStep::Release;
    }
    if view.voters == [peer] {
        if view.held {
            return if (my_term, std::cmp::Reverse(me)) > (view.term, std::cmp::Reverse(peer)) {
                HeldStep::Release
            } else {
                HeldStep::Yield
            };
        }
        // 붙잡히지 않은 단독 투표 노드는 스스로 리더가 된다(이미 됐거나 곧).
        return HeldStep::Yield;
    }
    if view.voters == [me] && view.learners.contains(&peer) {
        return HeldStep::Release;
    }
    // 멤버십이 없는 상대(저장소를 옆으로 옮기고 빈 저장소로 돌아오는 중)는 리더가 될 수 없고, 따를 리더를 기다린다 — 이
    // 노드가 기다리면 둘 다 영영 기다린다(실험실에서 찾음).
    if view.voters.is_empty() && view.learners.is_empty() {
        return HeldStep::Release;
    }
    HeldStep::Wait
}

/// 돌아오는 노드(`mine`)가 리더(`leader`가 알린 자리)를 따라잡았는지: 리더가 붙잡히지 않은 채 스스로 리더이고, 이 노드가
/// 그 멤버십의 learner이며, 이 노드의 멤버십이 리더의 멤버십 로그 위치까지 왔다. 내용만 같아서는 안 된다 — 로그를 처음부터
/// 다시 받으면 같은 내용의 옛 멤버십 뒤에 이 노드가 단독 투표인 멤버십이 아직 올 수 있다.
pub fn rejoin_done(mine: &FailoverView, leader: &FailoverView) -> bool {
    let me = mine.node;
    mine.leader == Some(leader.node)
        && leader.node != me
        && leader.leader == Some(leader.node)
        && !leader.held
        && mine.learners.contains(&me)
        && !mine.voters.contains(&me)
        && mine.voters == leader.voters
        && mine.learners == leader.learners
        && matches!((mine.membership, leader.membership), (Some(a), Some(b)) if a >= b)
}

/// 올라감 표시를 쓴다(임시 파일에 쓰고 옮김, 0600).
pub fn write_promote(dir: &Path, mark: &PromoteMark) -> std::io::Result<()> {
    write_mark(dir, PROMOTE_FILE, mark)
}

/// 고친 표시를 바로 쓴다(붙잡힌 주 노드가 상대를 끄고 선거를 켤 때 — 감사 기록용, 저장소는 고치지 않음).
pub fn write_promoted(dir: &Path, mark: &PromoteMark) -> std::io::Result<()> {
    write_mark(dir, PROMOTED_FILE, mark)
}

fn write_mark(dir: &Path, name: &str, mark: &PromoteMark) -> std::io::Result<()> {
    let tmp = dir.join(format!("{name}.tmp"));
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&tmp)?;
        file.write_all(&serde_json::to_vec(mark)?)?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, dir.join(name))
}

fn read_mark(path: &Path) -> Result<Option<PromoteMark>, String> {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    if meta.len() > MAX_MARK_BYTES {
        return Err(format!("larger than {MAX_MARK_BYTES} bytes"));
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| e.to_string())
}

/// 올라감 표시가 있으면 저장소 사본(`cluster.redb.before-promote-<at>`)을 남기고 이 노드만 투표 멤버로 고친 뒤 표시를
/// [`PROMOTED_FILE`]로 옮긴다. 저장소가 열려 있지 않을 때(Raft를 띄우기 전) 부른다. 표시를 읽지 못하거나 상대가 멤버십의
/// 상대가 아니면 고치지 않고 표시를 `promote.json.bad`로 옮긴 뒤 오류를 돌려준다.
pub fn apply_promote(dir: &Path, me: NodeId) -> Result<Option<PromoteMark>, StoreError> {
    let path = dir.join(PROMOTE_FILE);
    let reject = |why: String| {
        let _ = std::fs::rename(&path, dir.join(format!("{PROMOTE_FILE}.bad")));
        Err(StoreError::Recover(format!(
            "ignored {PROMOTE_FILE}: {why}"
        )))
    };
    let mark = match read_mark(&path) {
        Ok(Some(mark)) => mark,
        Ok(None) => return Ok(None),
        Err(e) => return reject(e),
    };
    let db = dir.join(DB_FILE);
    match pair_in(dir, me)? {
        Some(pair) if pair.peer == mark.peer && !pair.sole_voter => {}
        _ => {
            return reject(format!(
                "node {} is not the other node of a two-node membership",
                mark.peer
            ));
        }
    }
    let backup = db.with_extension(format!("redb.before-promote-{}", mark.at));
    let io = |e: std::io::Error| StoreError::Recover(e.to_string());
    std::fs::copy(&db, &backup).map_err(io)?;
    force_single_voter(&db, me)?;
    std::fs::rename(&path, dir.join(PROMOTED_FILE)).map_err(io)?;
    Ok(Some(mark))
}

/// 고친 올라감 표시를 읽고 지운다(리더가 된 뒤 감사 기록을 남길 때).
pub fn take_promoted(dir: &Path) -> Option<PromoteMark> {
    let path = dir.join(PROMOTED_FILE);
    let mark = read_mark(&path).ok().flatten();
    let _ = std::fs::remove_file(&path);
    mark
}

/// 돌아오는 중 표시: 저장소를 옆으로 옮긴 노드가 learner로 리더를 따르는 것을 볼 때까지 남는다.
pub const REJOIN_FILE: &str = "rejoin";

/// 저장소를 `cluster.redb.before-rejoin-<유닉스 초>`로 옮기고(다음에 열면 빈 저장소) 돌아오는 중 표시를 둔다. 옮긴 곳을
/// 돌려준다. 빈 저장소는 새 주 노드가 보낸 스냅숏으로 채워지는데, 그 스냅숏은 넘겨받기 전에 만든 것이라 옛 멤버십(이 노드가
/// 단독 투표)을 담을 수 있다 — 그래서 표시가 있는 동안은 선거를 끈 채 연다([`rejoining`]). 빈 저장소(멤버십 없음)는 상대
/// `peer`의 노드 간 호출만 받는다([`crate::join_peers`]).
pub fn set_aside(dir: &Path, peer: NodeId, now: u64) -> std::io::Result<PathBuf> {
    let db = dir.join(DB_FILE);
    let to = db.with_extension(format!("redb.before-rejoin-{now}"));
    crate::join_peers::write(dir, &[peer])?;
    // 표시를 먼저 디스크에 쓴다: 옮긴 뒤 표시가 없으면 빈 저장소가 선거를 켠 채 열린다. 옮기지 못하면 표시를 거둔다.
    write_rejoin(dir, now)?;
    if let Err(e) = std::fs::rename(&db, &to) {
        let _ = rejoined(dir);
        return Err(e);
    }
    sync_dir(dir)?;
    Ok(to)
}

fn write_rejoin(dir: &Path, now: u64) -> std::io::Result<()> {
    let tmp = dir.join(format!("{REJOIN_FILE}.tmp"));
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&tmp)?;
        file.write_all(now.to_string().as_bytes())?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, dir.join(REJOIN_FILE))?;
    sync_dir(dir)
}

fn sync_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

/// 돌아오는 중 표시가 있는데 저장소가 이 노드를 단독 투표 노드로 알면(표시를 쓴 뒤 옮기기 전에 끊겼거나, 넘겨받기 전
/// 스냅숏을 받던 중 다시 켜짐) 저장소를 다시 옆으로 옮긴다 — 그 저장소로 열면 커밋된 자기 투표로 리더가 되거나(갈라짐)
/// 새 주 노드가 커밋된 꼬리를 자르려다 멈춘다. 옮겼으면 옮긴 곳.
pub fn finish_set_aside(dir: &Path, me: NodeId, now: u64) -> Result<Option<PathBuf>, StoreError> {
    match pair_in(dir, me)? {
        Some(pair) if pair.sole_voter => {}
        _ => return Ok(None),
    }
    let io = |e: std::io::Error| StoreError::Recover(e.to_string());
    let db = dir.join(DB_FILE);
    let to = db.with_extension(format!("redb.before-rejoin-{now}"));
    std::fs::rename(&db, &to).map_err(io)?;
    sync_dir(dir).map_err(io)?;
    Ok(Some(to))
}

/// 돌아오는 중이다(선거를 끈 채 열고, learner로 리더를 따르는 것을 본 뒤에만 켠다).
pub fn rejoining(dir: &Path) -> bool {
    dir.join(REJOIN_FILE).exists()
}

/// 돌아오기를 마쳤다(표시를 지운다). 지우지 못하면 오류 — 선거를 켜지 않는다(다음에 켜질 때 표시대로 다시 선거를 끈다).
pub fn rejoined(dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(dir.join(REJOIN_FILE)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => sync_dir(dir),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use openraft::Membership;

    use super::*;
    use crate::types::OrbNode;

    fn id(n: u64) -> NodeId {
        NodeId::from(n)
    }

    fn state(voters: &[u64], nodes: &[u64]) -> QuorumState {
        let nodes: BTreeMap<NodeId, OrbNode> = nodes
            .iter()
            .map(|&n| (id(n), OrbNode::single(format!("node-{n}"))))
            .collect();
        QuorumState {
            last_log: None,
            vote: None,
            membership: Membership::new(
                vec![voters.iter().map(|&n| id(n)).collect::<BTreeSet<_>>()],
                nodes,
            ),
        }
    }

    #[test]
    fn only_a_two_node_membership_is_a_pair() {
        let s = state(&[1], &[1, 2]);
        assert_eq!(
            pair_of(&s, id(1)),
            Some(Pair {
                peer: id(2),
                peer_addr: "node-2".into(),
                sole_voter: true,
                standby: false
            })
        );
        assert_eq!(
            pair_of(&s, id(2)),
            Some(Pair {
                peer: id(1),
                peer_addr: "node-1".into(),
                sole_voter: false,
                standby: true
            })
        );
        // 위트니스와 둘이면 둘 다 투표 멤버
        let both = pair_of(&state(&[1, 2], &[1, 2]), id(1)).unwrap();
        assert!(!both.sole_voter && !both.standby);
        assert_eq!(pair_of(&state(&[1], &[1, 2, 3]), id(1)), None);
        assert_eq!(pair_of(&state(&[1], &[1]), id(1)), None);
        assert_eq!(pair_of(&s, id(9)), None);
    }

    #[test]
    fn a_bad_or_foreign_mark_is_set_aside_without_changes() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(apply_promote(dir.path(), id(2)).unwrap(), None);
        std::fs::write(dir.path().join(PROMOTE_FILE), b"{not json").unwrap();
        assert!(apply_promote(dir.path(), id(2)).is_err());
        assert!(!dir.path().join(PROMOTE_FILE).exists());
        assert!(dir.path().join("promote.json.bad").exists());
        // 저장소가 없으면 짝이 아니다.
        let mark = PromoteMark {
            peer: id(1),
            how: "manual".into(),
            by: Some("admin".into()),
            at: 7,
        };
        write_promote(dir.path(), &mark).unwrap();
        assert!(apply_promote(dir.path(), id(2)).is_err());
        assert!(!dir.path().join(DB_FILE).exists());
    }

    fn view(node: u64, voters: &[u64], learners: &[u64], term: u64, held: bool) -> FailoverView {
        FailoverView {
            node: id(node),
            leader: None,
            voters: voters.iter().map(|&n| id(n)).collect(),
            learners: learners.iter().map(|&n| id(n)).collect(),
            term,
            held,
            membership: None,
            rejoining: false,
        }
    }

    #[test]
    fn a_rejoining_node_is_done_only_at_the_leaders_membership() {
        let at = |mut v: FailoverView, leader: Option<u64>, m: Option<u64>| {
            v.leader = leader.map(id);
            v.membership = m;
            v
        };
        let leader = at(view(1, &[1], &[2], 7, false), Some(1), Some(40));
        let done = |mine: FailoverView| rejoin_done(&mine, &leader);
        assert!(done(at(view(2, &[1], &[2], 7, false), Some(1), Some(40))));
        // 빈 저장소(멤버십 없음)
        assert!(!done(at(view(2, &[], &[], 7, false), Some(1), None)));
        // 옛 스냅숏: 이 노드가 단독 투표
        assert!(!done(at(view(2, &[2], &[1], 7, false), Some(1), Some(30))));
        // 내용은 같지만 더 앞의 옛 멤버십(뒤에 단독 투표 멤버십이 아직 올 수 있다)
        assert!(!done(at(view(2, &[1], &[2], 7, false), Some(1), Some(3))));
        // 붙잡힌 리더, 옛 버전 리더
        assert!(!rejoin_done(
            &at(view(2, &[1], &[2], 7, false), Some(1), Some(40)),
            &at(view(1, &[1], &[2], 7, true), Some(1), Some(40))
        ));
        assert!(!rejoin_done(
            &at(view(2, &[1], &[2], 7, false), Some(1), Some(40)),
            &at(view(1, &[1], &[2], 7, false), Some(1), None)
        ));
    }

    #[test]
    fn a_held_primary_releases_only_when_the_peer_follows_or_loses() {
        // 상대가 learner로 이 노드를 투표 멤버로 안다.
        assert_eq!(
            held_step(id(1), 5, &view(2, &[1], &[2], 5, false)),
            HeldStep::Release
        );
        // 상대가 올라갔다(단독 투표).
        assert_eq!(
            held_step(id(1), 5, &view(2, &[2], &[1], 6, false)),
            HeldStep::Yield
        );
        // 둘 다 붙잡힘: 임기가 높은 쪽, 같으면 id가 작은 쪽이 이긴다 — 양쪽 답이 반대다.
        assert_eq!(
            held_step(id(1), 5, &view(2, &[2], &[1], 6, true)),
            HeldStep::Yield
        );
        assert_eq!(
            held_step(id(2), 6, &view(1, &[1], &[2], 5, true)),
            HeldStep::Release
        );
        assert_eq!(
            held_step(id(1), 5, &view(2, &[2], &[1], 5, true)),
            HeldStep::Release
        );
        assert_eq!(
            held_step(id(2), 5, &view(1, &[1], &[2], 5, true)),
            HeldStep::Yield
        );
        // 빈 저장소로 돌아오는 상대(멤버십 없음): 이 노드를 따르러 온다
        assert_eq!(
            held_step(id(1), 5, &view(2, &[], &[], 0, true)),
            HeldStep::Release
        );
        // 다른 멤버십을 아는 상대(따라잡는 중)
        assert_eq!(
            held_step(id(1), 5, &view(2, &[1, 2], &[], 5, false)),
            HeldStep::Wait
        );
        // 돌아오는 중인 상대가 넘겨받기 전 스냅숏으로 잠깐 단독 투표처럼 보여도(같은 임기, 더 작은 id) 물러나지 않는다.
        let stale = FailoverView {
            rejoining: true,
            ..view(1, &[1], &[2], 5, true)
        };
        assert_eq!(held_step(id(2), 5, &stale), HeldStep::Release);
    }

    #[test]
    fn an_oversized_mark_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(PROMOTE_FILE), vec![b' '; 5000]).unwrap();
        let e = apply_promote(dir.path(), id(2)).unwrap_err().to_string();
        assert!(e.contains("larger than"), "{e}");
    }
}
