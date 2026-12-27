//! 정족수를 잃은 클러스터 되살리기(계획 111-4). 투표 멤버 과반을 영영 잃었거나, 리더가 새 투표 멤버를 올리는 중(joint — 옛
//! 구성과 새 구성 모두의 과반이 필요)에 리더를 영영 잃으면 Raft는 새 리더를 뽑지 못한다. 손으로 하는 비상 길(etcd
//! `--force-new-cluster`, Proxmox `pvecm expected 1`)이다: **멈춘** 노드의 `cluster.redb`에 "이 노드 하나만 투표 멤버"인
//! 멤버십 항목을 마지막 로그 다음에 붙이고 투표를 그 임기로 적는다. 다시 켜면 이 노드 혼자 과반이라 리더가 되고, 그 항목과
//! 앞의 커밋되지 않았던 항목을 커밋한다. 다른 노드는 learner로 남는다(링크 그대로) — 돌아오면 키퍼가 다시 투표 멤버로 올린다.
//!
//! 로그가 가장 긴 노드에서 해야 한다: 다른 노드가 더 긴 **커밋된** 로그를 가졌다면 그 노드는 돌아와 충돌하므로 데이터
//! 디렉터리를 옮기고 다시 합류해야 한다. 그래서 먼저 [`inspect`]로 노드마다 마지막 로그를 견준다.

use std::collections::BTreeSet;
use std::path::Path;

use openraft::{CommittedLeaderId, Entry, EntryPayload, LogId, Membership, StoredMembership, Vote};
use redb::{Database, ReadableDatabase, ReadableTable};
use serde::Serialize;

use crate::store::{
    KEY_LAST_MEMBERSHIP, KEY_LAST_PURGED, KEY_VOTE, LOG, META, StoreError, get_json, put_json,
};
use crate::types::{NodeId, OrbNode, TypeConfig};

/// 저장소에서 읽은 Raft 상태(바꾸지 않고 보기만)
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QuorumState {
    /// 마지막 로그(없으면 비었다)
    pub last_log: Option<LogId<NodeId>>,
    pub vote: Option<Vote<NodeId>>,
    /// 마지막 멤버십(로그의 마지막 멤버십 항목, 없으면 적용한 상태의 것)
    pub membership: Membership<NodeId, OrbNode>,
}

impl QuorumState {
    /// joint(두 구성)인지
    pub fn joint(&self) -> bool {
        self.membership.get_joint_config().len() > 1
    }

    /// 사람이 읽는 몇 줄
    pub fn describe(&self) -> String {
        let configs: Vec<String> = self
            .membership
            .get_joint_config()
            .iter()
            .map(|c| {
                let ids: Vec<String> = c.iter().map(|id| id.to_string()).collect();
                format!("{{{}}}", ids.join(", "))
            })
            .collect();
        let learners: Vec<String> = self
            .membership
            .learner_ids()
            .map(|id| id.to_string())
            .collect();
        format!(
            "last log: {}\nvote: {}\nvoters: {}{}\nlearners: {}",
            self.last_log
                .map(|l| format!("term {} index {}", l.leader_id.term, l.index))
                .unwrap_or_else(|| "none".into()),
            self.vote
                .map(|v| format!(
                    "term {} for {}",
                    v.leader_id.term,
                    v.leader_id
                        .voted_for()
                        .map(|n| n.to_string())
                        .unwrap_or_default()
                ))
                .unwrap_or_else(|| "none".into()),
            configs.join(" and "),
            if self.joint() {
                " (joint: a membership change was cut off)"
            } else {
                ""
            },
            if learners.is_empty() {
                "none".to_string()
            } else {
                learners.join(", ")
            },
        )
    }
}

/// `cluster.redb`(데몬이 멈춰 있어야 한다 — 돌고 있으면 redb가 파일을 잠가 열지 못한다)의 Raft 상태를 읽는다.
pub fn inspect(path: &Path) -> Result<QuorumState, StoreError> {
    let db = Database::open(path)?;
    read_state(&db)
}

/// 상태 스냅샷 본문과 풀지 않은 남은 로그(번호, 줄)
pub type RawState = (Vec<u8>, Vec<(u64, serde_json::Value)>);

/// 멈춘 노드의 상태 스냅샷 본문([`crate::Cluster::export_state`]와 같은 꼴)과 풀지 않은 남은 로그(계획 179 — 앞 판이 읽을 수
/// 있는지 본다)
pub fn stopped_state(path: &Path) -> Result<RawState, StoreError> {
    let db = Database::open(path)?;
    let (_, state) = crate::state_machine::export_state(&db)?;
    Ok((state, crate::log_store::raw_entries(&db)?))
}

fn read_state(db: &Database) -> Result<QuorumState, StoreError> {
    let txn = db.begin_read()?;
    let meta = txn.open_table(META)?;
    let vote: Option<Vote<NodeId>> = get_json(&meta, KEY_VOTE)?;
    let purged: Option<LogId<NodeId>> = get_json(&meta, KEY_LAST_PURGED)?;
    let applied: StoredMembership<NodeId, OrbNode> =
        get_json(&meta, KEY_LAST_MEMBERSHIP)?.unwrap_or_default();
    let log = txn.open_table(LOG)?;
    let mut last_log = purged;
    let mut membership = applied.membership().clone();
    let mut membership_index = applied.log_id().map(|l| l.index);
    for item in log.iter()? {
        let (_, v) = item?;
        let entry: Entry<TypeConfig> = serde_json::from_slice(v.value())?;
        last_log = Some(entry.log_id);
        if let EntryPayload::Membership(m) = entry.payload
            && membership_index.is_none_or(|i| entry.log_id.index > i)
        {
            membership_index = Some(entry.log_id.index);
            membership = m;
        }
    }
    Ok(QuorumState {
        last_log,
        vote,
        membership,
    })
}

/// 이 노드(`me`)만 투표 멤버인 멤버십 항목을 마지막 로그 다음에 붙이고 투표를 그 임기로 적는다. 다른 노드는 learner로
/// 남긴다. `me`가 멤버십의 노드가 아니면 거절한다. 붙인 항목의 로그 id를 돌려준다.
pub fn force_single_voter(path: &Path, me: NodeId) -> Result<LogId<NodeId>, StoreError> {
    let db = Database::open(path)?;
    let state = read_state(&db)?;
    let nodes = state
        .membership
        .nodes()
        .map(|(id, n)| (*id, n.clone()))
        .collect::<std::collections::BTreeMap<_, _>>();
    if !nodes.contains_key(&me) {
        return Err(StoreError::Recover(format!(
            "node {me} is not in the stored membership; run this on a node that was a member"
        )));
    }
    let term = state
        .vote
        .map(|v| v.leader_id.term)
        .unwrap_or(0)
        .max(state.last_log.map(|l| l.leader_id.term).unwrap_or(0))
        + 1;
    let index = state.last_log.map(|l| l.index + 1).unwrap_or(0);
    let log_id = LogId::new(CommittedLeaderId::new(term, me), index);
    let membership = Membership::new(vec![BTreeSet::from([me])], nodes);
    let entry: Entry<TypeConfig> = Entry {
        log_id,
        payload: EntryPayload::Membership(membership),
    };
    let txn = db.begin_write()?;
    {
        let mut log = txn.open_table(LOG)?;
        log.insert(index, serde_json::to_vec(&entry)?.as_slice())?;
        let mut meta = txn.open_table(META)?;
        put_json(&mut meta, KEY_VOTE, &Vote::new(term, me))?;
    }
    txn.commit()?;
    Ok(log_id)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::store::Store;

    fn id(n: u64) -> NodeId {
        NodeId::from(n)
    }

    /// 리더(1)가 셋째 노드를 올리는 joint({1,2} 그리고 {1,2,3})를 붙인 채 영영 사라진 저장소: 고치면 2만 투표 멤버이고 1·3은
    /// learner로 남는다. 임기는 투표·로그보다 크다.
    #[test]
    fn a_cut_off_joint_change_becomes_a_single_voter() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cluster.redb");
        let nodes: BTreeMap<NodeId, OrbNode> = (1..=3)
            .map(|n| (id(n), OrbNode::single(format!("node-{n}"))))
            .collect();
        {
            let store = Store::open(&path).unwrap();
            let db = store.db();
            let txn = db.begin_write().unwrap();
            {
                let mut log = txn.open_table(LOG).unwrap();
                let uniform = Membership::new(vec![BTreeSet::from([id(1), id(2)])], nodes.clone());
                let joint = Membership::new(
                    vec![
                        BTreeSet::from([id(1), id(2)]),
                        BTreeSet::from([id(1), id(2), id(3)]),
                    ],
                    nodes.clone(),
                );
                for (index, m) in [(4, uniform), (9, joint)] {
                    let entry: Entry<TypeConfig> = Entry {
                        log_id: LogId::new(CommittedLeaderId::new(3, id(1)), index),
                        payload: EntryPayload::Membership(m),
                    };
                    log.insert(index, serde_json::to_vec(&entry).unwrap().as_slice())
                        .unwrap();
                }
                let blank: Entry<TypeConfig> = Entry {
                    log_id: LogId::new(CommittedLeaderId::new(3, id(1)), 10),
                    payload: EntryPayload::Blank,
                };
                log.insert(10, serde_json::to_vec(&blank).unwrap().as_slice())
                    .unwrap();
                let mut meta = txn.open_table(META).unwrap();
                put_json(&mut meta, KEY_VOTE, &Vote::new_committed(3, id(1))).unwrap();
            }
            txn.commit().unwrap();
        }
        let before = inspect(&path).unwrap();
        assert!(before.joint());
        assert_eq!(before.last_log.unwrap().index, 10);
        assert!(before.describe().contains("joint"), "{}", before.describe());

        // 멤버가 아닌 노드에서는 거절
        assert!(force_single_voter(&path, id(7)).is_err());
        let entry = force_single_voter(&path, id(2)).unwrap();
        assert_eq!(entry.index, 11);
        assert_eq!(entry.leader_id.term, 4);
        let after = inspect(&path).unwrap();
        assert!(!after.joint());
        assert_eq!(
            after.membership.voter_ids().collect::<Vec<_>>(),
            vec![id(2)]
        );
        assert_eq!(
            after.membership.learner_ids().collect::<BTreeSet<_>>(),
            BTreeSet::from([id(1), id(3)])
        );
        assert_eq!(after.vote, Some(Vote::new(4, id(2))));
    }
}
