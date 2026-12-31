//! 한 프로세스 안의 3노드 클러스터: 리더 장애, 네트워크 분할, 스냅샷으로 따라잡기, 리더로 전달.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use common::{TestCluster, addr, node, raft_config, volume};
use openraft::SnapshotPolicy;
use orbivisor_cluster::memnet::MemForwarder;
use orbivisor_cluster::types::{LeaderRequest, NodeId, Rejection};
use orbivisor_cluster::watch::WatchEvent;
use orbivisor_cluster::{ClusterError, Forwarder};
use orbivisor_types::storage::VolumeSpec;

#[tokio::test]
async fn writes_continue_after_leader_failure() {
    let mut tc = TestCluster::start(3).await;
    let old = tc.leader().await;
    let a = volume("disk-a");
    tc.get(old).create(&a).await.unwrap();

    tc.stop(old).await;
    let new = tc.leader().await;

    let b = volume("disk-b");
    let rev_b = tc.get(new).create(&b).await.unwrap();
    for id in tc.nodes.keys().copied().collect::<Vec<_>>() {
        tc.wait_applied(id, rev_b).await;
        let c = tc.get(id);
        assert!(c.get::<VolumeSpec>(a.id).unwrap().is_some(), "{id} lost a");
        assert!(
            c.get::<VolumeSpec>(b.id).unwrap().is_some(),
            "{id} missing b"
        );
    }

    // 예전 리더가 돌아오면 놓친 쓰기를 따라잡는다.
    tc.open(old).await;
    tc.wait_applied(old, rev_b).await;
    assert!(tc.get(old).get::<VolumeSpec>(b.id).unwrap().is_some());
}

#[tokio::test]
async fn follower_rejects_writes_with_leader_hint() {
    let tc = TestCluster::start(3).await;
    let leader = tc.leader().await;
    let follower = *tc.nodes.keys().find(|id| **id != leader).unwrap();

    let err = tc
        .get(follower)
        .create(&volume("disk-a"))
        .await
        .unwrap_err();
    match err {
        ClusterError::NotLeader {
            leader_id,
            leader_addr,
        } => {
            assert_eq!(leader_id, Some(leader));
            assert!(leader_addr.is_some());
        }
        other => panic!("expected NotLeader, got {other:?}"),
    }
    assert!(matches!(
        tc.get(follower).read_barrier().await,
        Err(ClusterError::NotLeader { .. })
    ));
}

#[tokio::test]
async fn isolated_leader_cannot_commit_and_its_write_is_discarded() {
    let tc = TestCluster::start_with(3, raft_config(), Duration::from_secs(1)).await;
    let old = tc.leader().await;

    let last_log_index = |id| tc.get(id).raft().unwrap().metrics().borrow().last_log_index;
    let before = last_log_index(old);

    tc.router.isolate(old);
    let lost = volume("lost");
    let err = tc.get(old).create(&lost).await.unwrap_err();
    assert!(matches!(err, ClusterError::Timeout), "got {err:?}");
    // 예전 리더의 로그에는 기록되었다. 아래에서 이 엔트리가 버려지는지 본다.
    assert!(
        last_log_index(old) > before,
        "isolated leader did not append"
    );

    let majority: Vec<_> = tc.nodes.keys().copied().filter(|id| *id != old).collect();
    let new = tc.leader_among(&majority).await;
    let kept = volume("kept");
    let rev = tc.get(new).create(&kept).await.unwrap();

    tc.router.heal(old);
    tc.wait_applied(old, rev).await;
    for id in tc.nodes.keys().copied().collect::<Vec<_>>() {
        tc.wait_applied(id, rev).await;
        let c = tc.get(id);
        assert!(c.get::<VolumeSpec>(kept.id).unwrap().is_some());
        assert!(
            c.get::<VolumeSpec>(lost.id).unwrap().is_none(),
            "{id} applied an uncommitted write"
        );
    }
}

#[tokio::test]
async fn new_node_catches_up_from_snapshot() {
    let raft = openraft::Config {
        snapshot_policy: SnapshotPolicy::LogsSinceLast(5),
        max_in_snapshot_log_to_keep: 0,
        purge_batch_size: 1,
        ..raft_config()
    };
    let mut tc = TestCluster::start_with(3, raft, Duration::from_secs(5)).await;
    let leader = tc.leader().await;
    let mut ids = Vec::new();
    let mut last = 0;
    for i in 0..20 {
        let v = volume(&format!("disk-{i}"));
        last = tc.get(leader).create(&v).await.unwrap();
        ids.push(v.id);
    }
    // 리더가 스냅샷을 만들고 로그를 지울 때까지 기다린다.
    let purged = tc
        .get(leader)
        .raft()
        .unwrap()
        .wait(Some(common::WAIT))
        .metrics(
            |m| m.purged.is_some_and(|p| p.index > 1),
            "leader purged logs",
        )
        .await
        .unwrap()
        .purged
        .unwrap();

    let n4 = node(4);
    tc.open(n4).await;
    let mut w = tc.get(n4).watch(0).unwrap();
    tc.get(leader).add_learner(n4, addr(4)).await.unwrap();
    tc.wait_applied(n4, last).await;

    let first = tokio::time::timeout(common::WAIT, w.next()).await.unwrap();
    assert!(matches!(first.unwrap(), WatchEvent::Reset { .. }));
    let (_, items) = tc.get(n4).list::<VolumeSpec>().unwrap();
    assert_eq!(items.len(), 20);
    for id in &ids {
        assert!(tc.get(n4).get::<VolumeSpec>(*id).unwrap().is_some());
    }
    // 지워진 로그는 스냅샷으로만 받을 수 있다.
    let snapshot = tc.get(n4).raft().unwrap().metrics().borrow().snapshot;
    assert!(
        snapshot.is_some_and(|s| s.index >= purged.index),
        "learner snapshot {snapshot:?} does not cover purged {purged:?}"
    );

    // learner를 투표 멤버로 올려도 쓰기가 이어진다.
    let voters = BTreeSet::from([node(1), node(2), node(3), n4]);
    tc.get(leader).change_membership(voters).await.unwrap();
    let rev = tc.get(leader).create(&volume("after")).await.unwrap();
    tc.wait_applied(n4, rev).await;
}

#[tokio::test]
async fn follower_forwards_writes_and_sees_them_at_once() {
    let tc = TestCluster::start_forwarding(3).await;
    let leader = tc.leader().await;
    let follower = *tc.nodes.keys().find(|id| **id != leader).unwrap();

    let v = volume("disk-a");
    let rev = tc.get(follower).create(&v).await.unwrap();
    // 전달한 쓰기는 이 노드에도 적용된 뒤에 돌아온다.
    let got = tc.get(follower).get::<VolumeSpec>(v.id).unwrap().unwrap();
    assert_eq!(got.revision, rev);
    // 리더의 거부도 그대로 돌아온다.
    let err = tc.get(follower).create(&v).await.unwrap_err();
    assert!(matches!(
        err,
        ClusterError::Rejected(Rejection::AlreadyExists { .. })
    ));
}

#[tokio::test]
async fn forwarded_writes_wait_for_a_new_leader() {
    let mut tc = TestCluster::start_forwarding(3).await;
    let leader = tc.leader().await;
    let follower = *tc.nodes.keys().find(|id| **id != leader).unwrap();
    tc.stop(leader).await;
    // 남은 두 노드가 새 리더를 뽑는 동안 쓰기는 기다렸다가 성공한다.
    let v = volume("disk-b");
    tc.get(follower).create(&v).await.unwrap();
    assert!(tc.get(follower).get::<VolumeSpec>(v.id).unwrap().is_some());
}

#[tokio::test]
async fn membership_changes_go_through_any_member() {
    let mut tc = TestCluster::start_forwarding(3).await;
    let leader = tc.leader().await;
    let follower = *tc.nodes.keys().find(|id| **id != leader).unwrap();
    let rev = tc.get(leader).create(&volume("before")).await.unwrap();

    let n4 = node(4);
    tc.open(n4).await;
    tc.get(follower)
        .request(LeaderRequest::AddLearner {
            id: n4,
            addr: addr(4).addr().to_string(),
            addrs: vec![],
        })
        .await
        .unwrap();
    assert!(tc.get(follower).members().learners.contains_key(&n4));
    tc.get(follower)
        .request(LeaderRequest::AddVoter { id: n4 })
        .await
        .unwrap();
    tc.wait_applied(n4, rev).await;
    let members = tc.get(follower).members();
    assert_eq!(members.voters.len(), 4);
    assert!(members.voters.contains_key(&n4));
    // 바쁘면 그 사이 리더가 바뀔 수 있다.
    assert!(members.leader.is_some());
    // 이미 투표 멤버면 그대로 성공한다.
    tc.get(n4)
        .request(LeaderRequest::AddVoter { id: n4 })
        .await
        .unwrap();

    // 자기 자신을 빼면 이 노드에 적용되기를 기다리지 않고 곧바로 돌아온다.
    let started = std::time::Instant::now();
    tc.get(n4)
        .request(LeaderRequest::Remove { id: n4 })
        .await
        .unwrap();
    let took = started.elapsed();
    assert!(took < Duration::from_secs(3), "self-removal took {took:?}");
    let members = tc.get(leader).members();
    assert!(!members.contains(n4));
    assert_eq!(members.voters.len(), 3);
    // 멤버십에 없는 노드는 따라잡기를 기다리지 않고 바로 거부한다.
    let started = std::time::Instant::now();
    let err = tc
        .get(follower)
        .request(LeaderRequest::AddVoter { id: n4 })
        .await
        .unwrap_err();
    assert!(
        matches!(err, ClusterError::Rejected(Rejection::NotFound { .. })),
        "{err:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(3));
}

/// 첫 전달은 영영 돌아오지 않는다(연결을 끊지 않고 죽은 리더 호스트).
struct HangOnce {
    hung: AtomicBool,
    inner: Arc<MemForwarder>,
}

#[async_trait]
impl Forwarder for HangOnce {
    async fn forward(
        &self,
        leader: NodeId,
        addr: &str,
        req: LeaderRequest,
    ) -> Result<u64, ClusterError> {
        if !self.hung.swap(true, Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        self.inner.forward(leader, addr, req).await
    }
}

#[tokio::test]
async fn hung_forward_is_retried_before_the_write_timeout() {
    let mut tc = TestCluster::start_forwarding(3).await;
    let leader = tc.leader().await;
    let follower = *tc.nodes.keys().find(|id| **id != leader).unwrap();
    let cluster = tc.nodes.remove(&follower).unwrap();
    let cluster = cluster.with_forwarder(Arc::new(HangOnce {
        hung: AtomicBool::new(false),
        inner: tc.router.forwarder(follower),
    }));
    tc.nodes.insert(follower, cluster);

    let started = std::time::Instant::now();
    let v = volume("disk-a");
    tc.get(follower).create(&v).await.unwrap();
    let took = started.elapsed();
    assert!(took < tc.write_timeout, "forward took {took:?}");
    assert!(tc.get(follower).get::<VolumeSpec>(v.id).unwrap().is_some());
}

/// 첫 전달은 리더가 처리하지만 응답이 오지 않는다. `hang`이면 시도 제한 시간까지 붙잡고,
/// 아니면 보낸 뒤 연결이 끊긴 것처럼 `Unreachable`을 돌려준다. 리더가 처리하지 못한 전달
/// (`NotLeader` 등)은 그대로 돌려주고 다음 전달에서 다시 잃는다(`lost`는 실제로 잃었을 때만).
struct LoseFirstReply {
    lost: AtomicBool,
    hang: bool,
    inner: Arc<MemForwarder>,
}

#[async_trait]
impl Forwarder for LoseFirstReply {
    async fn forward(
        &self,
        leader: NodeId,
        addr: &str,
        req: LeaderRequest,
    ) -> Result<u64, ClusterError> {
        let result = self.inner.forward(leader, addr, req).await;
        if result.is_err() || self.lost.swap(true, Ordering::SeqCst) {
            return result;
        }
        if self.hang {
            std::future::pending::<()>().await;
        }
        Err(ClusterError::Unreachable("connection reset".into()))
    }
}

/// 리더가 아닌 노드 하나의 전달자를 첫 응답을 잃는 것으로 바꾸고 그 노드와 전달자를 돌려준다.
async fn follower_losing_first_reply(
    tc: &mut TestCluster,
    hang: bool,
) -> (NodeId, Arc<LoseFirstReply>) {
    let leader = tc.leader().await;
    let follower = *tc.nodes.keys().find(|id| **id != leader).unwrap();
    let forwarder = Arc::new(LoseFirstReply {
        lost: AtomicBool::new(false),
        hang,
        inner: tc.router.forwarder(follower),
    });
    let cluster = tc.nodes.remove(&follower).unwrap();
    let cluster = cluster.with_forwarder(forwarder.clone());
    tc.nodes.insert(follower, cluster);
    (follower, forwarder)
}

#[tokio::test]
async fn retried_create_after_a_lost_reply_succeeds() {
    let mut tc = TestCluster::start_forwarding(3).await;
    let (follower, forwarder) = follower_losing_first_reply(&mut tc, false).await;

    let v = volume("disk-a");
    let rev = tc.get(follower).create(&v).await.unwrap();
    assert!(forwarder.lost.load(Ordering::SeqCst));
    // 다시 보낸 요청의 `AlreadyExists`는 첫 요청이 적용된 결과이므로 그 revision으로 성공한다.
    let got = tc.get(follower).get::<VolumeSpec>(v.id).unwrap().unwrap();
    assert_eq!(got.revision, rev);
}

#[tokio::test]
async fn retried_create_after_a_timed_out_attempt_succeeds() {
    let mut tc = TestCluster::start_forwarding(3).await;
    let (follower, forwarder) = follower_losing_first_reply(&mut tc, true).await;

    let v = volume("disk-a");
    let rev = tc.get(follower).create(&v).await.unwrap();
    assert!(forwarder.lost.load(Ordering::SeqCst));
    let got = tc.get(follower).get::<VolumeSpec>(v.id).unwrap().unwrap();
    assert_eq!(got.revision, rev);
}

#[tokio::test]
async fn retried_delete_after_a_lost_reply_succeeds() {
    let mut tc = TestCluster::start_forwarding(3).await;
    let v = volume("disk-a");
    let leader = tc.leader().await;
    let rev = tc.get(leader).create(&v).await.unwrap();
    let (follower, forwarder) = follower_losing_first_reply(&mut tc, false).await;
    tc.wait_applied(follower, rev).await;

    // 다시 보낸 요청의 `NotFound`는 첫 요청이 지운 결과다. 이 노드에서도 곧바로 없다.
    tc.get(follower)
        .delete::<VolumeSpec>(v.id, None)
        .await
        .unwrap();
    assert!(forwarder.lost.load(Ordering::SeqCst));
    assert!(tc.get(follower).get::<VolumeSpec>(v.id).unwrap().is_none());
}

#[tokio::test]
async fn retried_conditional_delete_after_a_lost_reply_is_still_rejected() {
    let mut tc = TestCluster::start_forwarding(3).await;
    let v = volume("disk-a");
    let leader = tc.leader().await;
    let rev = tc.get(leader).create(&v).await.unwrap();
    let (follower, forwarder) = follower_losing_first_reply(&mut tc, false).await;
    tc.wait_applied(follower, rev).await;

    // 조건부 삭제(합류 토큰처럼 지운 쪽만 성공해야 하는 것)는 다른 쪽이 지운 것과 구별할 수 없어
    // 그대로 돌려준다.
    let err = tc
        .get(follower)
        .delete::<VolumeSpec>(v.id, Some(rev))
        .await
        .unwrap_err();
    assert!(forwarder.lost.load(Ordering::SeqCst));
    assert!(
        matches!(err, ClusterError::Rejected(Rejection::NotFound { .. })),
        "{err:?}"
    );
}

#[tokio::test]
async fn retried_conditional_update_after_a_lost_reply_is_still_rejected() {
    let mut tc = TestCluster::start_forwarding(3).await;
    let v = volume("disk-a");
    let leader = tc.leader().await;
    let rev = tc.get(leader).create(&v).await.unwrap();
    let (follower, forwarder) = follower_losing_first_reply(&mut tc, false).await;
    tc.wait_applied(follower, rev).await;

    // 조건부 수정은 거부가 자기 요청 때문인지 알 수 없어 그대로 돌려준다.
    let err = tc
        .get(follower)
        .update_spec(v.id, Some(rev), v.labels.clone(), &v.spec)
        .await
        .unwrap_err();
    assert!(forwarder.lost.load(Ordering::SeqCst));
    assert!(
        matches!(
            err,
            ClusterError::Rejected(Rejection::RevisionMismatch { .. })
        ),
        "{err:?}"
    );
}

#[tokio::test]
async fn concurrent_membership_changes_wait_for_each_other() {
    let mut tc = TestCluster::start(3).await;
    let leader = tc.leader().await;
    let (n4, n5) = (node(4), node(5));
    for (n, i) in [(n4, 4), (n5, 5)] {
        tc.open(n).await;
        tc.get(leader).add_learner(n, addr(i)).await.unwrap();
    }
    // 한쪽 승격의 두 단계가 커밋되는 동안 다른 쪽은 `InProgress`를 받고 다시 시도한다.
    let c = tc.get(leader);
    let (a, b) = tokio::join!(
        c.request(LeaderRequest::AddVoter { id: n4 }),
        c.request(LeaderRequest::AddVoter { id: n5 }),
    );
    a.unwrap();
    b.unwrap();
    let members = c.members();
    assert!(members.voters.contains_key(&n4) && members.voters.contains_key(&n5));
}

/// 승격(`AddVoter`)은 learner가 따라잡기를 기다린 뒤 바로 앞에서 관찰 노드 목록을 다시 본다: 기다리는 사이 목록에
/// 적힌 노드(관찰 노드로 내려가며 로그를 지운다)는 올리지 않는다.
#[tokio::test]
async fn a_learner_listed_as_an_observer_while_catching_up_is_not_promoted() {
    use orbivisor_types::cluster::{ClusterSpec, ClusterStatus};
    use orbivisor_types::resource::Resource;

    let mut tc = TestCluster::start(3).await;
    let leader = tc.leader().await;
    let n4 = node(4);
    tc.open(n4).await;
    tc.get(leader).add_learner(n4, addr(4)).await.unwrap();
    let info = Resource::new(
        "c",
        ClusterSpec {
            ca_cert_pem: "CERT".into(),
            ca_key_pem: "KEY".into(),
            ..Default::default()
        },
    );
    tc.get(leader).create(&info).await.unwrap();

    // learner가 따라잡지 못하는 동안 승격을 요청하고, 그 사이 목록에 적는다.
    tc.router.block_raft(n4);
    tc.get(leader).create(&volume("unseen")).await.unwrap();
    let c = tc.get(leader);
    let list_then_heal = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let status = ClusterStatus {
            observers: [(n4.0, "node-4".to_string())].into(),
            ..ClusterStatus::default()
        };
        c.update_status::<ClusterSpec>(info.id, &status)
            .await
            .unwrap();
        tc.router.heal(n4);
    };
    let (promoted, ()) = tokio::join!(
        c.execute_as_leader(LeaderRequest::AddVoter { id: n4 }),
        list_then_heal
    );
    assert!(
        matches!(
            promoted,
            Err(ClusterError::Rejected(Rejection::NotFound { .. }))
        ),
        "{promoted:?}"
    );
    assert!(!c.members().voters.contains_key(&n4));
}

/// 리더가 확인한 읽기(계획 59 리뷰 2): 팔로워도 리더의 확인을 받아 그때까지 커밋된 것을 본다. 리더에 닿지 못하면
/// 확인하지 못한다(정리 같은 지우기는 하지 않는다).
#[tokio::test]
async fn read_index_confirms_with_the_leader() {
    let tc = TestCluster::start_forwarding(3).await;
    let leader = tc.leader().await;
    let follower = *tc.nodes.keys().find(|id| **id != leader).unwrap();
    let rev = tc.get(leader).create(&volume("seen")).await.unwrap();
    let index = tc
        .get(follower)
        .read_index(Duration::from_secs(5))
        .await
        .unwrap();
    assert!(index >= rev, "{index} < {rev}");
    assert!(tc.get(follower).revision() >= rev);
    assert!(
        tc.get(leader)
            .read_index(Duration::from_secs(5))
            .await
            .unwrap()
            >= rev
    );

    tc.router.isolate(follower);
    assert!(
        tc.get(follower)
            .read_index(Duration::from_secs(1))
            .await
            .is_err()
    );
}

/// 부하가 크면(전체 묶음과 함께) 쓰기가 `write_timeout` 안에 끝나지 않는다(`Timeout` — 나중에 커밋될 수도 있다). 같은
/// 리소스(같은 id)를 다시 보내 결과를 정한다: 앞의 것이 커밋됐으면 `AlreadyExists`라(할당량보다 먼저 본다) 성공이고
/// 그 인덱스는 모른다(`None`). 할당량 판단은 그대로 Raft가 한다.
async fn create_settled<S: orbivisor_types::resource::ResourceSpec>(
    c: &orbivisor_cluster::Cluster,
    r: &orbivisor_cluster::Typed<S>,
) -> Result<Option<u64>, ClusterError> {
    let mut timed_out = false;
    for _ in 0..10 {
        match c.create(r).await {
            Ok(index) => return Ok(Some(index)),
            Err(ClusterError::Timeout) => timed_out = true,
            Err(ClusterError::Rejected(Rejection::AlreadyExists { .. })) if timed_out => {
                return Ok(None);
            }
            Err(e) => return Err(e),
        }
    }
    Err(ClusterError::Timeout)
}

/// 앞의 쓰기가 모두 모든 노드에 닿을 때까지(리더의 쓰기 하나 — 로그는 차례대로 적용된다)
async fn settle(tc: &TestCluster, leader: NodeId) {
    let last = tc
        .get(leader)
        .create(&volume(&format!("barrier-{}", uuid::Uuid::now_v7())))
        .await
        .unwrap();
    for id in tc.nodes.keys().copied().collect::<Vec<_>>() {
        tc.wait_applied(id, last).await;
    }
}

/// 폴더 할당량은 Raft 안에서 확인한다(계획 62 설계 §9·§14): 두 팔로워(다른 API 노드)가 같은 폴더에 동시에 VM을
/// 만들어도 합이 상한을 넘지 않고, 진 쪽은 `QuotaExceeded`다. 넘은 폴더에서도 노드·전원 바꾸기는 막히지 않는다.
#[tokio::test]
async fn concurrent_creates_on_two_nodes_keep_the_folder_quota() {
    use orbivisor_types::folder::{Folder, FolderKind, FolderQuota, FolderSpec};
    use orbivisor_types::quota::QuotaDimension;
    use orbivisor_types::resource::Resource;
    use orbivisor_types::vm::{Vm, VmSpec};

    const LIMIT: u64 = 20;
    const TRIES: usize = 50;
    let tc = TestCluster::start_forwarding(3).await;
    let leader = tc.leader().await;
    let followers: Vec<NodeId> = tc
        .nodes
        .keys()
        .copied()
        .filter(|id| *id != leader)
        .collect();
    let mut team: Folder = Resource::new(
        "",
        FolderSpec {
            name: "team".into(),
            kind: FolderKind::Vm,
            parent: None,
            trusted_hosts: false,
            quota: Some(FolderQuota {
                vms: Some(LIMIT),
                ..FolderQuota::default()
            }),
        },
    );
    team.name = team.id.to_string();
    tc.get(leader).create(&team).await.unwrap();
    let vm = |name: String| -> Vm {
        let spec = serde_json::json!({
            "cpu": {"sockets": 1, "cores": 1}, "memory_mib": 256, "machine": "virt",
            "folder": team.id,
        });
        Resource::new(name, serde_json::from_value(spec).unwrap())
    };
    let tries = followers
        .iter()
        .flat_map(|f| (0..TRIES).map(move |i| (*f, format!("vm-{f}-{i}"))));
    let results = futures_util::future::join_all(tries.map(|(f, name)| {
        let c = tc.get(f);
        let vm = vm(name);
        async move { create_settled(c, &vm).await }
    }))
    .await;
    let ok = results.iter().filter(|r| r.is_ok()).count() as u64;
    let refused = results
        .iter()
        .filter(|r| {
            matches!(
                r,
                Err(ClusterError::Rejected(Rejection::QuotaExceeded {
                    dimension: QuotaDimension::Vms,
                    limit: LIMIT,
                    ..
                }))
            )
        })
        .count();
    assert_eq!(ok, LIMIT, "{results:?}");
    assert_eq!(refused, 2 * TRIES - LIMIT as usize);
    settle(&tc, leader).await;
    for id in tc.nodes.keys().copied().collect::<Vec<_>>() {
        let (_, vms) = tc.get(id).list::<VmSpec>().unwrap();
        assert_eq!(vms.len() as u64, LIMIT, "node {id}");
    }
    // 상한을 줄여 넘은 폴더에서도 노드 바꾸기·끄기(HA·마이그레이션)는 받는다.
    let lower = FolderSpec {
        quota: Some(FolderQuota {
            vms: Some(1),
            ..FolderQuota::default()
        }),
        ..team.spec.clone()
    };
    tc.get(followers[0])
        .update_spec(team.id, None, BTreeMap::new(), &lower)
        .await
        .unwrap();
    let (_, vms) = tc.get(followers[1]).list::<VmSpec>().unwrap();
    let mut spec = vms[0].spec.clone();
    spec.node = Some(uuid::Uuid::from_u128(5));
    spec.power = orbivisor_types::vm::PowerState::Stopped;
    tc.get(followers[1])
        .update_spec(vms[0].id, None, BTreeMap::new(), &spec)
        .await
        .unwrap();
}

/// 공간 할당량(계획 83): 두 팔로워가 같은 공간에 VM(공간 아래 VM 폴더)과 라우터(공간에 바로)를 동시에 만들어도 VM 수·
/// 라우터 수가 각자 상한을 넘지 않는다(조상 걷기는 폴더 종류를 보지 않는다).
#[tokio::test]
async fn concurrent_creates_on_two_nodes_keep_the_workspace_quota() {
    use orbivisor_types::folder::{Folder, FolderKind, FolderQuota, FolderSpec};
    use orbivisor_types::resource::Resource;
    use orbivisor_types::router::{Router, RouterSpec};
    use orbivisor_types::vm::{Vm, VmSpec};

    const VMS: u64 = 6;
    const ROUTERS: u64 = 3;
    const TRIES: usize = 12;
    let tc = TestCluster::start_forwarding(3).await;
    let leader = tc.leader().await;
    let followers: Vec<NodeId> = tc
        .nodes
        .keys()
        .copied()
        .filter(|id| *id != leader)
        .collect();
    let mut team: Folder = Resource::new(
        "",
        FolderSpec {
            name: "team-a".into(),
            kind: FolderKind::Workspace,
            parent: None,
            trusted_hosts: false,
            quota: Some(FolderQuota {
                vms: Some(VMS),
                routers: Some(ROUTERS),
                ..FolderQuota::default()
            }),
        },
    );
    team.name = team.id.to_string();
    tc.get(leader).create(&team).await.unwrap();
    let mut legacy: Folder = Resource::new(
        "",
        FolderSpec {
            name: "legacy".into(),
            kind: FolderKind::Vm,
            parent: Some(team.id),
            quota: None,
            trusted_hosts: false,
        },
    );
    legacy.name = legacy.id.to_string();
    tc.get(leader).create(&legacy).await.unwrap();
    let vm = |name: String| -> Vm {
        let spec = serde_json::json!({
            "cpu": {"sockets": 1, "cores": 1}, "memory_mib": 256, "machine": "virt",
            "folder": legacy.id,
        });
        Resource::new(name, serde_json::from_value(spec).unwrap())
    };
    let router = |name: String| -> Router {
        Resource::new(
            name,
            RouterSpec {
                folder: Some(team.id),
                ..serde_json::from_value(serde_json::json!({})).unwrap()
            },
        )
    };
    let tries: Vec<(NodeId, usize)> = followers
        .iter()
        .flat_map(|f| (0..TRIES).map(move |i| (*f, i)))
        .collect();
    let (vm_results, router_results) = futures_util::future::join(
        futures_util::future::join_all(tries.iter().map(|(f, i)| {
            let c = tc.get(*f);
            let vm = vm(format!("vm-{f}-{i}"));
            async move { create_settled(c, &vm).await }
        })),
        futures_util::future::join_all(tries.iter().map(|(f, i)| {
            let c = tc.get(*f);
            let r = router(format!("r-{f}-{i}"));
            async move { create_settled(c, &r).await }
        })),
    )
    .await;
    let ok =
        |rs: &[Result<Option<u64>, ClusterError>]| rs.iter().filter(|r| r.is_ok()).count() as u64;
    assert_eq!(ok(&vm_results), VMS, "{vm_results:?}");
    assert_eq!(ok(&router_results), ROUTERS, "{router_results:?}");
    assert!(
        vm_results.iter().chain(&router_results).all(|r| matches!(
            r,
            Ok(_) | Err(ClusterError::Rejected(Rejection::QuotaExceeded { .. }))
        )),
        "{vm_results:?} {router_results:?}"
    );
    settle(&tc, leader).await;
    for id in tc.nodes.keys().copied().collect::<Vec<_>>() {
        assert_eq!(tc.get(id).list::<VmSpec>().unwrap().1.len() as u64, VMS);
        assert_eq!(
            tc.get(id).list::<RouterSpec>().unwrap().1.len() as u64,
            ROUTERS
        );
    }
}

/// 전용 CPU·hugepages는 Raft 안에서 센다(계획 64 설계 §9·§14): 두 팔로워(다른 API 노드)가 같은 노드에 전용 VM을 동시에
/// 만들고 켜도 그 노드의 전용 CPU 수를 넘지 않고, 진 쪽은 `HostResourcesExceeded`다.
#[tokio::test]
async fn concurrent_creates_and_starts_on_two_nodes_keep_the_dedicated_cpus() {
    use orbivisor_types::node::{Node, NodeSpec, NodeStatus};
    use orbivisor_types::numa::{HostResource, HostResources, NodeTopology};
    use orbivisor_types::resource::Resource;
    use orbivisor_types::vm::{PowerState, Vm, VmSpec};

    type Write<'a> =
        std::pin::Pin<Box<dyn std::future::Future<Output = Result<u64, ClusterError>> + Send + 'a>>;
    const LIMIT: usize = 4;
    const TRIES: usize = 12;
    let tc = TestCluster::start_forwarding(3).await;
    let leader = tc.leader().await;
    let followers: Vec<NodeId> = tc
        .nodes
        .keys()
        .copied()
        .filter(|id| *id != leader)
        .collect();
    let topology: NodeTopology = serde_json::from_value(serde_json::json!({
        "sockets": 1, "threads_per_core": 1, "cpus": "0-7", "pinning": true, "cpuset": true,
        "probed_at": 1, "nodes": [{"id": 0, "cpus": "0-7", "memory_mib": 16384}],
    }))
    .unwrap();
    let mut host: Node = Resource::new(
        "host",
        NodeSpec {
            folder: None,
            sdn: None,
            address: "127.0.0.1:1".into(),
            maintenance: false,
            witness: false,
            roles: None,
            host_resources: Some(HostResources {
                reserved_memory_mib: None,
                reserved_cpus: Default::default(),
                dedicated_cpus: "0-3".parse().unwrap(),
                hugepages: Vec::new(),
            }),
            gpu: None,
        },
    );
    host.status = NodeStatus {
        topology: Some(topology),
        ..NodeStatus::default()
    };
    tc.get(leader).create(&host).await.unwrap();
    let vm = |name: String, power: &str| -> Vm {
        let spec = serde_json::json!({
            "cpu": {"sockets": 1, "cores": 1, "policy": "dedicated"}, "memory_mib": 256,
            "machine": "virt", "node": host.id, "power": power,
        });
        Resource::new(name, serde_json::from_value(spec).unwrap())
    };
    // 둘째 팔로워가 켤 꺼진 VM
    let mut stopped = Vec::new();
    for i in 0..TRIES {
        let v = vm(format!("off-{i}"), "stopped");
        tc.get(leader).create(&v).await.unwrap();
        stopped.push(v);
    }
    let creates = (0..TRIES).map(|i| {
        let c = tc.get(followers[0]);
        let v = vm(format!("on-{i}"), "running");
        Box::pin(async move { c.create(&v).await }) as Write<'_>
    });
    let starts = stopped.iter().map(|v| {
        let c = tc.get(followers[1]);
        let mut spec = v.spec.clone();
        spec.power = PowerState::Running;
        let id = v.id;
        Box::pin(async move { c.update_spec(id, None, BTreeMap::new(), &spec).await }) as Write<'_>
    });
    let results = futures_util::future::join_all(creates.chain(starts)).await;
    let ok = results.iter().filter(|r| r.is_ok()).count();
    let refused = results
        .iter()
        .filter(|r| {
            matches!(
                r,
                Err(ClusterError::Rejected(Rejection::HostResourcesExceeded {
                    resource: HostResource::DedicatedCpus,
                    limit: 4,
                    used: 5,
                    ..
                }))
            )
        })
        .count();
    assert_eq!(ok, LIMIT, "{results:?}");
    assert_eq!(refused, 2 * TRIES - LIMIT);
    let last = results
        .iter()
        .filter_map(|r| r.as_ref().ok())
        .max()
        .copied();
    for id in tc.nodes.keys().copied().collect::<Vec<_>>() {
        tc.wait_applied(id, last.unwrap()).await;
        let (_, vms) = tc.get(id).list::<VmSpec>().unwrap();
        let running = vms
            .iter()
            .filter(|v| v.spec.power == PowerState::Running)
            .count();
        assert_eq!(running, LIMIT, "node {id}");
    }
}
