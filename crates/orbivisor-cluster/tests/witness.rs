//! 선거에 나서지 않는 투표 멤버(위트니스, `enable_elect = false`).

mod common;

use std::time::{Duration, Instant};

use common::{TestCluster, node, volume};
use openraft::ServerState;
use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::LeaderRequest;
use orbivisor_types::node::NodeSpec;
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{Volume, VolumeSpec};

/// 위트니스만 남으면 과반수여도 리더가 생기지 않는다. 일반 노드가 돌아오면 다시 리더가 된다.
#[tokio::test]
async fn witnesses_never_become_leader() {
    let mut tc = TestCluster::start_with_witnesses(3, &[2, 3]).await;
    assert_eq!(tc.leader().await, node(1));

    tc.stop(node(1)).await;
    // 선거 제한 시간(최대 2초)의 두 배 넘게 지켜본다.
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        for id in [node(2), node(3)] {
            let state = tc.get(id).raft().unwrap().metrics().borrow().state;
            assert_eq!(state, ServerState::Follower, "{id} stood for election");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    tc.open(node(1)).await;
    assert_eq!(tc.leader().await, node(1));
}

/// 일반 노드 둘과 위트니스에서 리더를 멈추면 남은 일반 노드가 리더가 되고 쓰기가 된다.
#[tokio::test]
async fn the_other_node_takes_over_when_the_leader_stops() {
    let mut tc = TestCluster::start_with_witnesses(3, &[3]).await;
    let old = tc.leader().await;
    assert_ne!(old, node(3));

    tc.stop(old).await;
    let rest = [node(1), node(2), node(3)]
        .into_iter()
        .filter(|id| *id != old);
    let new = tc.leader_among(&rest.collect::<Vec<_>>()).await;
    assert_ne!(new, node(3), "the witness became leader");

    let v = volume("after");
    let rev = tc.get(new).create(&v).await.unwrap();
    tc.wait_applied(node(3), rev).await;
    assert!(tc.get(node(3)).get::<VolumeSpec>(v.id).unwrap().is_some());
}

/// 위트니스의 쓰기(자기 Node 등록 등)는 다른 노드처럼 리더로 간다.
#[tokio::test]
async fn a_witness_writes_through_the_leader() {
    let tc = TestCluster::start_with_witnesses(3, &[3]).await;
    let leader = tc.leader().await;
    let v = volume("from-the-witness");
    let rev = tc.get(node(3)).create(&v).await.unwrap();
    tc.wait_applied(leader, rev).await;
}

/// 위트니스 `witness`의 Node 리소스를 만든다(일반 노드는 이것으로 위트니스를 안다).
async fn register_witness(tc: &TestCluster, leader: u64, witness: u64) {
    let spec: NodeSpec = serde_json::from_value(serde_json::json!({
        "address": "10.0.0.9:8006", "witness": true,
    }))
    .unwrap();
    let mut n = Resource::<NodeSpec, _>::new("witness", spec);
    n.id = node(witness).0;
    let rev = tc.get(node(leader)).create(&n).await.unwrap();
    for id in tc.nodes.keys() {
        tc.wait_applied(*id, rev).await;
    }
}

/// `behind`가 받지 못한 쓰기를 남은 과반수로 확정하고 `dead`를 멈춘다. `dead`의 첫 노드가 리더다.
async fn lose_the_leader_ahead_of(tc: &mut TestCluster, behind: &[u64], dead: &[u64]) -> Volume {
    for &id in behind {
        tc.get(node(id))
            .raft()
            .unwrap()
            .runtime_config()
            .elect(false);
        tc.router.block_raft(node(id));
    }
    let v = volume("only-on-the-witness");
    let rev = tc.get(node(dead[0])).create(&v).await.unwrap();
    for id in tc
        .nodes
        .keys()
        .filter(|id| !behind.iter().any(|b| node(*b) == **id))
    {
        tc.wait_applied(*id, rev).await;
    }
    for &id in dead {
        tc.stop(node(id)).await;
    }
    for &id in behind {
        tc.router.heal(node(id));
        tc.get(node(id))
            .raft()
            .unwrap()
            .runtime_config()
            .elect(true);
    }
    v
}

/// 남은 노드 가운데 일반 노드 `normal`이 리더가 되기까지 걸린 시간
async fn normal_leader_within(
    tc: &TestCluster,
    normal: &[u64],
    limit: Duration,
) -> (u64, Duration) {
    let started = Instant::now();
    loop {
        for &id in normal {
            if tc.get(node(id)).leader_term().is_some() {
                return (id, started.elapsed());
            }
        }
        assert!(
            started.elapsed() < limit,
            "no normal node leads after {limit:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 리더가 자기와 위트니스만으로 확정한 쓰기를 남기고 죽어도, 위트니스가 그 기록을 넘겨 남은 일반 노드가 리더가 된다. HA의 짧은
/// 설정에서 노드가 스스로 멈추는 10초보다 넉넉히 빨라야 한다.
#[tokio::test(flavor = "multi_thread")]
async fn a_witness_hands_over_records_only_it_has() {
    let mut tc = TestCluster::start_with_witnesses(3, &[3]).await;
    assert_eq!(tc.leader().await, node(1));
    register_witness(&tc, 1, 3).await;
    let v = lose_the_leader_ahead_of(&mut tc, &[2], &[1]).await;

    let (_, took) = normal_leader_within(&tc, &[2], Duration::from_secs(8)).await;
    println!("node 2 leads after {took:?}");
    assert_eq!(tc.leader_among(&[node(2), node(3)]).await, node(2));
    assert!(tc.get(node(2)).get::<VolumeSpec>(v.id).unwrap().is_some());
    let rev = tc.get(node(2)).create(&volume("after")).await.unwrap();
    tc.wait_applied(node(3), rev).await;
}

/// `body`가 끝날 때까지 실제 데몬처럼 노드 2와 위트니스 3이 리스를 되풀이해 갱신한다.
async fn while_renewing(tc: &TestCluster, body: impl Future<Output = ()>) {
    let renew = |id| async move {
        loop {
            let _ = tc.get(node(id)).renew_lease(Duration::from_secs(1)).await;
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    };
    tokio::select! {
        () = body => {}
        () = renew(2) => {}
        () = renew(3) => {}
    }
}

/// 이어받을 줄 모르는 옛 버전 노드에도 자리를 넘긴다. 리스 갱신이 이어져도 그렇다(갱신을 확인하는 것도 하트비트다). 위트니스는
/// 리더인 동안 쓰기를 받지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn a_witness_makes_an_older_node_take_over() {
    let mut tc = TestCluster::start_with_witnesses(3, &[3]).await;
    assert_eq!(tc.leader().await, node(1));
    register_witness(&tc, 1, 3).await;
    tc.bridges.remove(&node(2)).unwrap().shutdown().await;
    let v = lose_the_leader_ahead_of(&mut tc, &[2], &[1]).await;
    while_renewing(&tc, async {
        assert_eq!(tc.leader_among(&[node(2), node(3)]).await, node(3));
        // 이미 투표 멤버라 보통의 리더라면 받는다.
        let add = LeaderRequest::AddVoter { id: node(2) };
        let refused = tc.get(node(3)).execute_as_leader(add).await;
        assert!(
            matches!(refused, Err(ClusterError::NotLeader { .. })),
            "{refused:?}"
        );
        let (_, took) = normal_leader_within(&tc, &[2], Duration::from_secs(20)).await;
        println!("the older node 2 leads after {took:?} more");
        // 다시 하트비트를 보내도록 돌려놓아야 다음에도 넘길 수 있다.
        tc.get(node(2)).create(&volume("after")).await.unwrap();
    })
    .await;
    assert!(tc.get(node(2)).get::<VolumeSpec>(v.id).unwrap().is_some());
}

/// 리더인 채로 다시 시작한 위트니스도 자리를 넘긴다.
#[tokio::test(flavor = "multi_thread")]
async fn a_witness_restarted_while_leading_hands_over() {
    let mut tc = TestCluster::start_with_witnesses(3, &[3]).await;
    assert_eq!(tc.leader().await, node(1));
    register_witness(&tc, 1, 3).await;
    tc.bridges.remove(&node(2)).unwrap().shutdown().await;
    let v = lose_the_leader_ahead_of(&mut tc, &[2], &[1]).await;
    assert_eq!(tc.leader_among(&[node(2), node(3)]).await, node(3));
    tc.stop(node(3)).await;
    tc.open(node(3)).await;

    normal_leader_within(&tc, &[2], Duration::from_secs(25)).await;
    assert!(tc.get(node(2)).get::<VolumeSpec>(v.id).unwrap().is_some());
}

/// 투표 멤버 다섯(위트니스 하나)에서 그 기록을 가진 일반 노드까지 함께 죽어도 남은 셋이 이어 간다.
#[tokio::test(flavor = "multi_thread")]
async fn a_witness_hands_over_to_one_of_several_nodes() {
    let mut tc = TestCluster::start_with_witnesses(5, &[5]).await;
    let old = tc.leader().await;
    assert_eq!(old, node(1));
    register_witness(&tc, 1, 5).await;
    let v = lose_the_leader_ahead_of(&mut tc, &[2, 4], &[1, 3]).await;

    let (_, took) = normal_leader_within(&tc, &[2, 4], Duration::from_secs(10)).await;
    println!("a normal node leads after {took:?}");
    let new = tc.leader_among(&[node(2), node(4), node(5)]).await;
    assert_ne!(new, node(5));
    assert!(tc.get(new).get::<VolumeSpec>(v.id).unwrap().is_some());
}

/// 위트니스에 살아 있는 리더가 보이면 뒤처진 노드가 표를 거듭 달라고 해도 나서지 않는다.
#[tokio::test(flavor = "multi_thread")]
async fn a_witness_stays_down_while_the_leader_is_alive() {
    let tc = TestCluster::start_with_witnesses(3, &[3]).await;
    assert_eq!(tc.leader().await, node(1));
    register_witness(&tc, 1, 3).await;
    let term = tc.get(node(1)).leader_term();
    // 노드 1과 2 사이만 끊긴다.
    tc.router.cut_link(node(1), "node-2");
    tc.router.cut_link(node(2), "node-1");
    let rev = tc.get(node(1)).create(&volume("v")).await.unwrap();
    tc.wait_applied(node(3), rev).await;

    let until = Instant::now() + Duration::from_secs(12);
    while Instant::now() < until {
        let m = tc.get(node(3)).raft().unwrap().metrics().borrow().clone();
        assert_eq!(m.state, ServerState::Follower);
        assert_eq!(tc.get(node(1)).leader_term(), term);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let asked = tc
        .get(node(2))
        .raft()
        .unwrap()
        .metrics()
        .borrow()
        .current_term;
    assert!(Some(asked) > term, "node 2 never asked for votes");
}
