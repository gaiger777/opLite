//! 정족수를 잃은 클러스터 되살리기(계획 111-4): 셋 중 둘을 영영 잃은 클러스터에서 남은 노드를 멈추고 `force_single_voter`로
//! 고치면 혼자 리더가 되어 쓰기를 받고, 앞의 자료는 그대로다. 돌아온 옛 노드는 learner로 따라잡는다.

mod common;

use std::time::Duration;

use common::{TestCluster, node, volume};
use orbivisor_cluster::DB_FILE;
use orbivisor_cluster::recover::{force_single_voter, inspect};
use orbivisor_types::storage::VolumeSpec;

#[tokio::test]
async fn a_lone_survivor_takes_over_after_losing_the_majority() {
    let mut tc = TestCluster::start(3).await;
    let leader = tc.leader().await;
    let a = volume("disk-a");
    let rev = tc.get(leader).create(&a).await.unwrap();
    let survivor = node(3);
    tc.wait_applied(survivor, rev).await;
    for n in [1, 2] {
        tc.stop(node(n)).await;
    }
    // 과반이 없어 쓰지 못한다.
    let stuck = tokio::time::timeout(
        Duration::from_secs(3),
        tc.get(survivor).create(&volume("x")),
    )
    .await;
    assert!(!matches!(stuck, Ok(Ok(_))), "{stuck:?}");

    tc.stop(survivor).await;
    let path = tc.dir(survivor).join(DB_FILE);
    let before = inspect(&path).unwrap();
    assert_eq!(before.membership.voter_ids().count(), 3);
    force_single_voter(&path, survivor).unwrap();

    tc.open(survivor).await;
    assert_eq!(tc.leader_among(&[survivor]).await, survivor);
    let b = volume("disk-b");
    let rev_b = tc.get(survivor).create(&b).await.unwrap();
    assert!(tc.get(survivor).get::<VolumeSpec>(a.id).unwrap().is_some());

    // 옛 노드가 돌아오면 learner로 따라잡는다.
    tc.open(node(1)).await;
    tc.wait_applied(node(1), rev_b).await;
    assert!(tc.get(node(1)).get::<VolumeSpec>(b.id).unwrap().is_some());
}
