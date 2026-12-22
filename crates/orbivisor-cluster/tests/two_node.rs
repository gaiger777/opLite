//! 노드 2대 넘겨받기(계획 142): 주 노드(단독 투표)가 죽으면 대기 노드(learner)가 `force_single_voter`로 단독 투표가 되고,
//! 돌아온 옛 주 노드는 저장소를 옆으로 옮기고 빈 저장소로 열려 새 주 노드가 채우는 learner가 된다.

mod common;

use common::{TestCluster, addr, node, volume};
use std::time::Duration;

use orbivisor_cluster::twonode::{
    PromoteMark, apply_promote, finish_set_aside, hold_leadership, pair_in, rejoin_done, rejoined,
    rejoining, set_aside, take_promoted, write_promote,
};
use orbivisor_types::storage::VolumeSpec;

#[tokio::test]
async fn the_standby_takes_over_and_the_old_primary_comes_back_as_a_learner() {
    let (primary, standby) = (node(1), node(2));
    let mut tc = TestCluster::start(1).await;
    tc.open(standby).await;
    tc.get(primary).add_learner(standby, addr(2)).await.unwrap();
    let a = volume("disk-a");
    let rev_a = tc.get(primary).create(&a).await.unwrap();
    tc.wait_applied(standby, rev_a).await;

    // 대기 노드가 끊긴 사이 주 노드가 혼자 커밋한 기록(대기 노드는 받지 못함) — 넘겨받으면 잃는 꼬리다.
    tc.router.unregister(standby);
    let lost = volume("disk-lost");
    tc.get(primary).create(&lost).await.unwrap();
    tc.stop(primary).await;

    // 대기 노드가 주 노드를 끈 것을 확인한 뒤 올라간다.
    tc.stop(standby).await;
    let pair = pair_in(&tc.dir(standby), standby).unwrap().unwrap();
    assert!(pair.standby && pair.peer == primary);
    let mark = PromoteMark {
        peer: primary,
        how: "power:ipmi".into(),
        by: None,
        at: 1,
    };
    write_promote(&tc.dir(standby), &mark).unwrap();
    assert_eq!(
        apply_promote(&tc.dir(standby), standby).unwrap(),
        Some(mark.clone())
    );
    assert!(
        pair_in(&tc.dir(standby), standby)
            .unwrap()
            .unwrap()
            .sole_voter
    );
    tc.open(standby).await;
    assert_eq!(tc.leader_among(&[standby]).await, standby);
    let b = volume("disk-b");
    let rev_b = tc.get(standby).create(&b).await.unwrap();

    // 옛 주 노드의 커밋된 꼬리는 Raft가 잘라 내지 못한다(openraft가 커밋된 로그를 자르려 하면 멈춤). 저장소를 옆으로 옮겨
    // 빈 저장소로 열면 새 주 노드가 멤버십의 learner로 보고 채운다.
    assert!(
        pair_in(&tc.dir(primary), primary)
            .unwrap()
            .unwrap()
            .sole_voter
    );
    let aside = set_aside(&tc.dir(primary), standby, 2).unwrap();
    assert!(aside.ends_with("cluster.redb.before-rejoin-2"));
    tc.open(primary).await;
    tc.wait_applied(primary, rev_b).await;
    let old = tc.get(primary);
    assert!(old.get::<VolumeSpec>(b.id).unwrap().is_some());
    assert!(
        old.get::<VolumeSpec>(lost.id).unwrap().is_none(),
        "the cut-off tail is dropped"
    );
    let members = old.members();
    assert_eq!(members.leader, Some(standby));
    assert!(members.voters.contains_key(&standby) && members.voters.len() == 1);
    assert!(members.learners.contains_key(&primary));
}

#[tokio::test]
async fn a_held_sole_voter_does_not_elect_until_released() {
    let mut tc = TestCluster::start(1).await;
    let me = node(1);
    let rev = tc.get(me).create(&volume("disk-a")).await.unwrap();
    tc.wait_applied(me, rev).await;
    tc.stop(me).await;
    assert!(hold_leadership(&tc.dir(me), me).unwrap());
    assert!(!hold_leadership(&tc.dir(me), me).unwrap());
    tc.witnesses.insert(me);
    tc.open(me).await;
    assert!(tc.get(me).failover_view().held);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(
        tc.get(me).raft().unwrap().metrics().borrow().current_leader,
        None
    );
    tc.get(me).set_elect(true);
    assert_eq!(tc.leader_among(&[me]).await, me);
    let view = tc.get(me).failover_view();
    assert!(!view.held);
    assert_eq!((view.leader, view.voters), (Some(me), vec![me]));
    assert_eq!(take_promoted(&tc.dir(me)), None);
}

/// 실험실에서 찾음(2026-12-22): 새 주 노드가 넘겨받기 전에 만든 스냅숏에는 옛 멤버십(옛 주 노드가 단독 투표)이 들어 있다.
/// 빈 저장소로 돌아온 옛 주 노드가 그 스냅숏을 받으면 잠깐 자기가 단독 투표 노드라 믿는다 — 선거를 켠 채면 혼자 이겨 새 주
/// 노드를 무너뜨린다. 돌아오는 노드는 선거를 끈 채 열고, learner로 리더를 따르는 것을 본 뒤에만 켠다.
#[tokio::test]
async fn a_rejoining_old_primary_never_elects_from_a_stale_snapshot() {
    let raft = openraft::Config {
        snapshot_policy: openraft::SnapshotPolicy::Never,
        max_in_snapshot_log_to_keep: 0,
        purge_batch_size: 1,
        ..common::raft_config()
    };
    let (primary, standby) = (node(1), node(2));
    let mut tc = TestCluster::start_with(1, raft, Duration::from_secs(5)).await;
    tc.open(standby).await;
    tc.get(primary).add_learner(standby, addr(2)).await.unwrap();
    // 대기 노드가 옛 멤버십으로 스냅숏을 만들고 그 앞 로그를 지운다.
    let mut rev = 0;
    for i in 0..5 {
        rev = tc
            .get(primary)
            .create(&volume(&format!("disk-{i}")))
            .await
            .unwrap();
    }
    tc.wait_applied(standby, rev).await;
    let raft = tc.get(standby).raft().unwrap();
    raft.trigger().snapshot().await.unwrap();
    raft.wait(Some(Duration::from_secs(10)))
        .metrics(|m| m.purged.is_some(), "snapshot and purge")
        .await
        .unwrap();
    tc.stop(primary).await;
    tc.stop(standby).await;
    let mark = PromoteMark {
        peer: primary,
        how: "power:ipmi".into(),
        by: None,
        at: 1,
    };
    write_promote(&tc.dir(standby), &mark).unwrap();
    apply_promote(&tc.dir(standby), standby).unwrap();
    tc.open(standby).await;
    assert_eq!(tc.leader_among(&[standby]).await, standby);
    let b = volume("disk-b");
    let rev_b = tc.get(standby).create(&b).await.unwrap();

    // 옛 주 노드: 저장소를 옆으로 옮기고(돌아오는 중 표시) 선거를 끈 채 연다.
    set_aside(&tc.dir(primary), standby, 2).unwrap();
    assert!(rejoining(&tc.dir(primary)));
    tc.witnesses.insert(primary);
    tc.open(primary).await;
    // 옛 멤버십 스냅숏을 받은 바로 그때 끊는다(실험실에서는 큰 스냅숏 전송이 길어 다음 로그가 오기 전에 선거 시간이 지났다).
    let raft = tc.get(primary).raft().unwrap();
    raft.wait(Some(Duration::from_secs(10)))
        .metrics(
            |m| {
                m.membership_config
                    .membership()
                    .voter_ids()
                    .any(|v| v == primary)
            },
            "the stale snapshot",
        )
        .await
        .unwrap();
    tc.router.block_raft(primary);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_ne!(
        raft.metrics().borrow().state,
        openraft::ServerState::Leader,
        "a rejoining node does not elect itself from a stale snapshot"
    );
    assert!(!rejoin_done(
        &tc.get(primary).failover_view(),
        &tc.get(standby).failover_view()
    ));
    tc.router.heal(primary);
    tc.wait_applied(primary, rev_b).await;
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let m = tc.get(standby).raft().unwrap().metrics().borrow().clone();
        assert_eq!(
            m.current_leader,
            Some(standby),
            "the standby stays the leader"
        );
    }
    let members = tc.get(primary).members();
    assert_eq!(members.leader, Some(standby));
    assert!(members.voters.len() == 1 && members.voters.contains_key(&standby));
    assert!(members.learners.contains_key(&primary));
    assert!(rejoin_done(
        &tc.get(primary).failover_view(),
        &tc.get(standby).failover_view()
    ));
    rejoined(&tc.dir(primary)).unwrap();
    assert!(!rejoining(&tc.dir(primary)));
}

#[tokio::test]
async fn an_interrupted_set_aside_moves_only_a_sole_voter_store() {
    let (primary, standby) = (node(1), node(2));
    let mut tc = TestCluster::start(1).await;
    tc.open(standby).await;
    tc.get(primary).add_learner(standby, addr(2)).await.unwrap();
    let rev = tc.get(primary).create(&volume("disk-a")).await.unwrap();
    tc.wait_applied(standby, rev).await;
    tc.stop(primary).await;
    tc.stop(standby).await;

    // learner 저장소(따라잡은 돌아오는 노드)는 그대로 둔다.
    assert_eq!(
        finish_set_aside(&tc.dir(standby), standby, 9).unwrap(),
        None
    );
    assert!(tc.dir(standby).join("cluster.redb").exists());
    // 단독 투표 저장소(표시를 쓴 뒤 옮기기 전에 끊김)는 마저 옮긴다.
    let to = finish_set_aside(&tc.dir(primary), primary, 9)
        .unwrap()
        .unwrap();
    assert!(to.ends_with("cluster.redb.before-rejoin-9"));
    assert!(!tc.dir(primary).join("cluster.redb").exists());
    assert_eq!(
        finish_set_aside(&tc.dir(primary), primary, 10).unwrap(),
        None
    );
}

#[tokio::test]
async fn after_a_takeover_snapshot_an_empty_old_primary_never_sees_itself_a_voter() {
    let (primary, standby) = (node(1), node(2));
    let mut tc = TestCluster::start(1).await;
    tc.open(standby).await;
    tc.get(primary).add_learner(standby, addr(2)).await.unwrap();
    let rev = tc.get(primary).create(&volume("disk-a")).await.unwrap();
    tc.wait_applied(standby, rev).await;
    // 넘겨받기 전 스냅숏(옛 멤버십: 주 노드가 단독 투표)
    let raft = tc.get(standby).raft().unwrap();
    raft.trigger().snapshot().await.unwrap();
    raft.wait(Some(Duration::from_secs(10)))
        .metrics(|m| m.snapshot.is_some(), "stale snapshot")
        .await
        .unwrap();
    drop(raft);
    tc.stop(primary).await;
    tc.stop(standby).await;
    write_promote(
        &tc.dir(standby),
        &PromoteMark {
            peer: primary,
            how: "power:ipmi".into(),
            by: None,
            at: 1,
        },
    )
    .unwrap();
    apply_promote(&tc.dir(standby), standby).unwrap();
    tc.open(standby).await;
    tc.get(standby)
        .snapshot_after_takeover(Duration::from_secs(10))
        .await
        .unwrap();
    let raft = tc.get(standby).raft().unwrap();
    let applied = raft.metrics().borrow().last_applied;
    raft.wait(Some(Duration::from_secs(10)))
        .metrics(
            |m| m.snapshot.is_some() && m.snapshot >= applied,
            "fresh snapshot",
        )
        .await
        .unwrap();
    raft.trigger()
        .purge_log(applied.unwrap().index)
        .await
        .unwrap();
    let rev_b = tc.get(standby).create(&volume("disk-b")).await.unwrap();

    // 표시 없이(운영자가 저장소를 지움 등) 빈 저장소로, 선거를 켠 채 연다. 받는 스냅숏은 새 멤버십이다.
    std::fs::remove_file(tc.dir(primary).join("cluster.redb")).unwrap();
    tc.open(primary).await;
    let mut metrics = tc.get(primary).raft().unwrap().metrics();
    let watch = tokio::spawn(async move {
        loop {
            if metrics
                .borrow_and_update()
                .membership_config
                .membership()
                .voter_ids()
                .any(|v| v == primary)
            {
                return true;
            }
            if metrics.changed().await.is_err() {
                return false;
            }
        }
    });
    tc.wait_applied(primary, rev_b).await;
    tc.stop(primary).await;
    assert!(
        !watch.await.unwrap(),
        "the old primary never saw a membership naming it a voter"
    );
}
