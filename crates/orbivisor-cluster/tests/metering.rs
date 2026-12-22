//! 계량 곁 장부(계획 87-2): 구성원마다 같은 장부, 스냅샷으로 따라잡은 구성원의 빈 구간 메우기, VM·볼륨 status 쓰기의
//! 리더 시각(기능이 모든 노드에 있을 때만), status 쓰기를 싸도 설정 이력은 그대로.

mod common;

use std::collections::BTreeSet;
use std::time::Duration;

use common::{TestCluster, addr, node, raft_config, volume};
use openraft::SnapshotPolicy;
use orbivisor_cluster::ChangeContext;
use orbivisor_cluster::types::NodeId;
use orbivisor_types::history::{Actor, ChangeMeta, ChangeSource};
use orbivisor_types::metering::{
    EventKind, MS_PER_HOUR, MeteringSettings, Quality, Shape, SubjectKind, UsageSlot, utc_day,
};
use orbivisor_types::node::{FEATURES, METERING, Node, NodeSpec, NodeStatus};
use orbivisor_types::resource::Resource;
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use orbivisor_types::vm::{Vm, VmSpec, VmStatus};
use serde_json::json;

async fn advertise(tc: &TestCluster, leader: NodeId, features: &[&str]) {
    for id in tc.nodes.keys() {
        let mut node: Node = Resource::new(
            format!("n{}", id.0.as_u128()),
            serde_json::from_value::<NodeSpec>(json!({ "address": "10.0.0.1:8007" })).unwrap(),
        );
        node.id = id.0;
        node.status = NodeStatus {
            features: features.iter().map(|f| f.to_string()).collect(),
            ..NodeStatus::default()
        };
        tc.get(leader).create(&node).await.unwrap();
    }
}

async fn turn_on(tc: &TestCluster, leader: NodeId) -> u64 {
    let settings = Resource::new(
        SETTINGS_NAME,
        SettingsSpec {
            metering: Some(MeteringSettings::default()),
            ..SettingsSpec::default()
        },
    );
    tc.get(leader).create(&settings).await.unwrap()
}

fn vm(name: &str, disk: &str) -> Vm {
    Resource::new(
        name,
        serde_json::from_value::<VmSpec>(json!({
            "cpu": { "cores": 1, "max_vcpus": 4 }, "memory_mib": 1024, "machine": "virt",
            "disks": [{ "volume": disk, "bus": "virtio-blk" }],
        }))
        .unwrap(),
    )
}

fn running(vcpus: u16, node: NodeId) -> VmStatus {
    serde_json::from_value(json!({
        "phase": "running", "node": node.0, "pid": 9, "last_error": null, "snapshot": null, "schedule_error": null,
        "hardware": {
            "cpu": { "cores": 1, "max_vcpus": 4 }, "memory_mib": 1024, "firmware": "uefi", "machine": "virt",
            "layout": { "vcpus": vcpus, "max_memory_mib": 1024, "plugged_mib": 0, "ports": 2, "boot_disks": 1, "boot_nics": 0 },
            "disks": [{ "volume": "root", "bus": "virtio-blk" }],
        }
    }))
    .unwrap()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

/// 기능이 모든 노드에 있으면 VM status 쓰기에 리더 시각이 붙고(출처가 있으면 그 출처), 설정 이력은 늘지 않는다. 구성원
/// 셋의 장부가 같다.
#[tokio::test]
async fn members_keep_the_same_ledger_with_leader_stamped_status_writes() {
    let tc = TestCluster::start_forwarding(3).await;
    let leader = tc.leader().await;
    advertise(&tc, leader, FEATURES).await;
    turn_on(&tc, leader).await;
    let follower = *tc.nodes.keys().find(|id| **id != leader).unwrap();
    let c = tc.get(follower);
    let disk = volume("root");
    c.create(&disk).await.unwrap();
    let v = vm("web-01", "root");
    c.create(&v).await.unwrap();
    let history_before = c.history_totals().unwrap().count;
    let before = now_ms();
    // 출처 없는 reconciler 쓰기 — 리더가 `System`으로 싼다.
    c.update_status::<VmSpec>(v.id, &running(1, follower))
        .await
        .unwrap();
    // 핫플러그 Task(출처 있음)
    let task = uuid::Uuid::from_u128(77);
    let rev = ChangeContext::new(ChangeMeta {
        actor: Actor {
            user: Some("kim".into()),
            task: Some(task),
            ..Actor::default()
        },
        source: ChangeSource::Task,
        ..ChangeMeta::default()
    })
    .scope(c.update_status::<VmSpec>(v.id, &running(2, follower)))
    .await
    .unwrap();
    for id in tc.nodes.keys() {
        tc.wait_applied(*id, rev).await;
    }
    let events = c.metering_events(SubjectKind::Vm, v.id).unwrap();
    let kinds: Vec<EventKind> = events.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        [EventKind::Created, EventKind::Changed, EventKind::Changed]
    );
    for e in &events[1..] {
        assert!(!e.approx_time && e.at_ms >= before, "{e:?}");
    }
    let by = events[2].changed_by.as_ref().unwrap();
    assert_eq!((by.task, by.source), (Some(task), ChangeSource::Task));
    assert_eq!(
        events[1].changed_by.as_ref().unwrap().source,
        ChangeSource::System
    );
    assert!(matches!(&events[2].shape, Shape::Vm(s) if s.vcpus == 2 && s.disks == [disk.id]));
    // status 쓰기는 이력 줄을 남기지 않는다.
    assert_eq!(c.history_totals().unwrap().count, history_before);
    let digests: BTreeSet<u64> = tc
        .nodes
        .values()
        .map(|n| n.metering_digest().unwrap())
        .collect();
    assert_eq!(digests.len(), 1, "{digests:?}");
}

/// 기능 `metering`을 모르는 노드가 있으면 status 쓰기를 싸지 않는다(옛 노드는 못 푼다) — 사건은 앞서 본 리더 시각.
#[tokio::test]
async fn status_writes_are_not_wrapped_until_every_node_has_the_feature() {
    let tc = TestCluster::start(1).await;
    let leader = tc.leader().await;
    let old: Vec<&str> = FEATURES
        .iter()
        .copied()
        .filter(|f| *f != METERING)
        .collect();
    advertise(&tc, leader, &old).await;
    turn_on(&tc, leader).await;
    let c = tc.get(leader);
    c.create(&volume("root")).await.unwrap();
    let v = vm("web-01", "root");
    c.create(&v).await.unwrap();
    c.update_status::<VmSpec>(v.id, &running(1, leader))
        .await
        .unwrap();
    let events = c.metering_events(SubjectKind::Vm, v.id).unwrap();
    assert_eq!(events.len(), 2);
    assert!(events[1].approx_time && events[1].changed_by.is_none());
    assert!(events[1].at_ms >= events[0].at_ms);
}

/// 계량을 켠 뒤 합류해 스냅샷으로 따라잡은 구성원은 빈 구간을 알고, 이웃의 장부로 메우면 장부가 같아진다.
#[tokio::test]
async fn a_member_that_caught_up_by_snapshot_fills_its_gap_from_a_peer() {
    let raft = openraft::Config {
        snapshot_policy: SnapshotPolicy::LogsSinceLast(5),
        max_in_snapshot_log_to_keep: 0,
        purge_batch_size: 1,
        ..raft_config()
    };
    let mut tc = TestCluster::start_with(3, raft, Duration::from_secs(5)).await;
    let leader = tc.leader().await;
    advertise(&tc, leader, FEATURES).await;
    turn_on(&tc, leader).await;
    let c = tc.get(leader);
    c.create(&volume("root")).await.unwrap();
    let v = vm("web-01", "root");
    c.create(&v).await.unwrap();
    for i in 0..12u16 {
        c.update_status::<VmSpec>(v.id, &running(1 + i % 3, leader))
            .await
            .unwrap();
    }
    tc.get(leader)
        .raft()
        .unwrap()
        .wait(Some(common::WAIT))
        .metrics(
            |m| m.purged.is_some_and(|p| p.index > 1),
            "leader purged logs",
        )
        .await
        .unwrap();

    let n4 = node(4);
    tc.open(n4).await;
    tc.get(leader).add_learner(n4, addr(4)).await.unwrap();
    // 스냅샷 뒤의 엔트리 하나를 적용해야 빈 구간을 안다.
    let rev = tc
        .get(leader)
        .update_status::<VmSpec>(v.id, &running(3, leader))
        .await
        .unwrap();
    tc.wait_applied(n4, rev).await;
    let gaps = tc.get(n4).metering_state().unwrap().gaps;
    assert_eq!(gaps.len(), 1, "{gaps:?}");
    assert_eq!(gaps[0].0, 1);
    assert!(
        tc.get(n4)
            .metering_events(SubjectKind::Vm, v.id)
            .unwrap()
            .len()
            < tc.get(leader)
                .metering_events(SubjectKind::Vm, v.id)
                .unwrap()
                .len()
    );
    let mut all: Vec<NodeId> = tc.nodes.keys().copied().collect();
    all.sort();
    for id in &all {
        tc.wait_applied(*id, rev).await;
    }
    // 빈 구간이 있는 구성원은 요약에 그 구간을 함께 알린다(견줄 때 다름의 까닭).
    let n4_digest = tc.get(n4).metering_digest_at().await.unwrap();
    assert!(!n4_digest.gaps.is_empty(), "{n4_digest:?}");
    assert!(n4_digest.index >= rev);
    // 노드 사이 RPC `ReadMeteringRange`가 하는 일: 빈 구간이 없는 이웃이 쪽으로 내보내고 빈 구간이 있는 구성원이 받는다.
    // 부하가 크면 처음부터 있던 따르미도 뒤처져 스냅샷으로 따라잡을 수 있으니, n4뿐 아니라 빈 구간이 있는 구성원을 모두 메운다.
    let source = *all
        .iter()
        .find(|id| tc.get(**id).metering_state().unwrap().gaps.is_empty())
        .expect("a member without gaps");
    for id in &all {
        for (from, to) in tc.get(*id).metering_state().unwrap().gaps {
            let mut cursor = None;
            loop {
                let page = tc
                    .get(source)
                    .metering_export(from, to, cursor, 1024)
                    .unwrap();
                cursor = page.next;
                tc.get(*id).metering_import(page).await.unwrap();
                if cursor.is_none() {
                    break;
                }
            }
            tc.get(*id).metering_close_gap(from, to).await.unwrap();
        }
        assert!(tc.get(*id).metering_state().unwrap().gaps.is_empty());
    }
    let digests: BTreeSet<u64> = all
        .iter()
        .map(|id| tc.get(*id).metering_digest().unwrap())
        .collect();
    assert_eq!(digests.len(), 1, "{digests:?}");
    // 적용 위치와 함께 잡은 요약도 같고(메운 뒤라 빈 구간 없음) 그냥 센 요약과 같다.
    let mut at = BTreeSet::new();
    for id in &all {
        let d = tc.get(*id).metering_digest_at().await.unwrap();
        assert!(d.gaps.is_empty() && d.index >= rev, "{d:?}");
        at.insert(d.digest);
    }
    assert_eq!(at, digests);
    assert_eq!(
        tc.get(n4).metering_events(SubjectKind::Vm, v.id).unwrap(),
        tc.get(leader)
            .metering_events(SubjectKind::Vm, v.id)
            .unwrap()
    );
    // 켜진 구간도 받았다.
    assert_eq!(
        tc.get(n4).metering_state().unwrap().active,
        tc.get(leader).metering_state().unwrap().active
    );
}

/// 계획 87-3: 노드가 낸 `Meter`는 리더 시각을 받아 구성원 셋의 곁 장부에 같게 들어가고, 노드 시계가 10분 늦으면 칸에
/// `clock_skew`가 붙는다. 따르미가 내도 리더로 간다.
#[tokio::test]
async fn meter_is_leader_stamped_and_lands_on_every_member() {
    let tc = TestCluster::start_forwarding(3).await;
    let leader = tc.leader().await;
    advertise(&tc, leader, FEATURES).await;
    turn_on(&tc, leader).await;
    let follower = *tc.nodes.keys().find(|id| **id != leader).unwrap();
    let c = tc.get(follower);
    let vm = uuid::Uuid::from_u128(4242);
    let hour = now_ms() / MS_PER_HOUR - 1;
    let slot = |n: u64| UsageSlot {
        vm,
        hour,
        node: follower.0,
        instance: 1,
        net_rx_packets: n,
        measured_ms: MS_PER_HOUR,
        ..UsageSlot::default()
    };
    let on_time = c
        .meter(hour, now_ms(), vec![slot(42)])
        .await
        .unwrap()
        .unwrap();
    let skewed = c
        .meter(
            hour,
            now_ms() - 10 * 60_000,
            vec![UsageSlot { rev: 1, ..slot(43) }],
        )
        .await
        .unwrap()
        .unwrap();
    assert!(skewed > on_time);
    for id in tc.nodes.keys() {
        tc.wait_applied(*id, skewed).await;
    }
    let day = utc_day(hour * MS_PER_HOUR);
    for n in tc.nodes.values() {
        let got = n.metering_usage(vm, day).unwrap();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].raft_index, skewed);
        assert_eq!(got[0].slot.net_rx_packets, 43);
        assert!(got[0].slot.quality.has(Quality::CLOCK_SKEW));
    }
    let digests: BTreeSet<u64> = tc
        .nodes
        .values()
        .map(|n| n.metering_digest().unwrap())
        .collect();
    assert_eq!(digests.len(), 1, "{digests:?}");
}

/// 기능 `metering`을 모르는 노드가 있으면 `Meter`를 내지 않는다(옛 노드는 못 푼다) — 부른 쪽이 대기열에 둔다.
#[tokio::test]
async fn meter_waits_until_every_node_has_the_feature() {
    let tc = TestCluster::start(1).await;
    let leader = tc.leader().await;
    let old: Vec<&str> = FEATURES
        .iter()
        .copied()
        .filter(|f| *f != METERING)
        .collect();
    advertise(&tc, leader, &old).await;
    let c = tc.get(leader);
    let slot = UsageSlot {
        vm: uuid::Uuid::from_u128(1),
        hour: 1,
        node: leader.0,
        ..UsageSlot::default()
    };
    assert_eq!(c.meter(1, now_ms(), vec![slot]).await.unwrap(), None);
}
