mod common;

use std::collections::BTreeMap;

use common::{TestCluster, WAIT, node, volume};
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::watch::{Watch, WatchError, WatchEvent};
use orbivisor_cluster::{ClusterError, Members};
use orbivisor_types::cluster::{ClusterInfo, ClusterSpec, ClusterStatus};
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::storage::{VolumeSpec, VolumeStatus};

#[tokio::test]
async fn create_get_update_delete_round_trip() {
    let tc = TestCluster::start(1).await;
    let c = tc.get(node(1));

    let mut v = volume("disk-a");
    let rev = c.create(&v).await.unwrap();
    v.revision = rev;
    assert_eq!(c.get::<VolumeSpec>(v.id).unwrap(), Some(v.clone()));
    assert_eq!(
        c.get_by_name::<VolumeSpec>("disk-a").unwrap(),
        Some(v.clone())
    );

    let mut spec = v.spec.clone();
    spec.size_bytes *= 2;
    let labels = BTreeMap::from([("tier".to_string(), "gold".to_string())]);
    let rev2 = c
        .update_spec(v.id, Some(rev), labels.clone(), &spec)
        .await
        .unwrap();
    assert!(rev2 > rev);

    let status = VolumeStatus {
        allocated_bytes: Some(4096),
        ..Default::default()
    };
    let rev3 = c.update_status::<VolumeSpec>(v.id, &status).await.unwrap();
    let got = c.get::<VolumeSpec>(v.id).unwrap().unwrap();
    assert_eq!(got.revision, rev3);
    assert_eq!(got.spec, spec);
    assert_eq!(got.labels, labels);
    assert_eq!(got.status, status);

    let (list_rev, items) = c.list::<VolumeSpec>().unwrap();
    assert_eq!(list_rev, rev3);
    assert_eq!(items, vec![got]);

    c.delete::<VolumeSpec>(v.id, Some(rev3)).await.unwrap();
    assert_eq!(c.get::<VolumeSpec>(v.id).unwrap(), None);
    assert_eq!(c.get_by_name::<VolumeSpec>("disk-a").unwrap(), None);
    // 삭제한 이름은 다시 쓸 수 있다.
    c.create(&volume("disk-a")).await.unwrap();
}

#[tokio::test]
async fn conflicting_writes_are_rejected() {
    let tc = TestCluster::start(1).await;
    let c = tc.get(node(1));
    let v = volume("disk-a");
    let rev = c.create(&v).await.unwrap();

    let err = c.create(&v).await.unwrap_err();
    assert!(matches!(
        err,
        ClusterError::Rejected(Rejection::AlreadyExists { kind: Kind::Volume, id }) if id == v.id
    ));

    let err = c.create(&volume("disk-a")).await.unwrap_err();
    assert!(matches!(
        err,
        ClusterError::Rejected(Rejection::NameTaken { .. })
    ));

    let err = c
        .update_spec(v.id, Some(rev + 100), BTreeMap::new(), &v.spec)
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        ClusterError::Rejected(Rejection::RevisionMismatch { expected, actual })
            if expected == rev + 100 && actual == rev
    ));

    let err = c
        .delete::<VolumeSpec>(v.id, Some(rev + 100))
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        ClusterError::Rejected(Rejection::RevisionMismatch { .. })
    ));

    let missing = volume("ghost").id;
    let err = c
        .update_status::<VolumeSpec>(missing, &VolumeStatus::default())
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        ClusterError::Rejected(Rejection::NotFound { .. })
    ));

    let err = c
        .update_status_checked::<VolumeSpec>(v.id, rev + 100, &VolumeStatus::default())
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        ClusterError::Rejected(Rejection::RevisionMismatch { expected, actual })
            if expected == rev + 100 && actual == rev
    ));

    // 거부된 명령은 아무것도 바꾸지 않는다.
    assert_eq!(c.get::<VolumeSpec>(v.id).unwrap().unwrap().revision, rev);

    let status = VolumeStatus {
        allocated_bytes: Some(1),
        ..Default::default()
    };
    let rev2 = c
        .update_status_checked::<VolumeSpec>(v.id, rev, &status)
        .await
        .unwrap();
    let got = c.get::<VolumeSpec>(v.id).unwrap().unwrap();
    assert_eq!((got.revision, got.status), (rev2, status));
}

#[tokio::test]
async fn data_survives_restart() {
    let mut tc = TestCluster::start(1).await;
    let v = volume("disk-a");
    let rev = tc.get(node(1)).create(&v).await.unwrap();

    tc.stop(node(1)).await;
    tc.open(node(1)).await;
    tc.leader().await;

    let c = tc.get(node(1));
    let got = c.get::<VolumeSpec>(v.id).unwrap().unwrap();
    assert_eq!(got.revision, rev);
    let rev2 = c.create(&volume("disk-b")).await.unwrap();
    assert!(rev2 > rev, "revisions keep increasing after restart");
}

/// 다음 이벤트를 기다린다. 이벤트가 오지 않으면 멈추지 않고 실패한다.
async fn next(w: &mut Watch) -> WatchEvent {
    tokio::time::timeout(WAIT, w.next())
        .await
        .expect("no watch event")
        .unwrap()
}

#[tokio::test]
async fn watch_follows_list_without_gaps_or_duplicates() {
    let tc = TestCluster::start(1).await;
    let c = tc.get(node(1));
    let a = volume("disk-a");
    c.create(&a).await.unwrap();

    let (rev, items) = c.list::<VolumeSpec>().unwrap();
    assert_eq!(items.len(), 1);
    let mut w = c.watch(rev).unwrap();

    let b = volume("disk-b");
    let rev_b = c.create(&b).await.unwrap();
    let rev_del = c.delete::<VolumeSpec>(a.id, None).await.unwrap();

    match next(&mut w).await {
        WatchEvent::Put { kind, resource } => {
            assert_eq!(kind, Kind::Volume);
            assert_eq!(resource.id, b.id);
            assert_eq!(resource.revision, rev_b);
        }
        other => panic!("unexpected {other:?}"),
    }
    match next(&mut w).await {
        WatchEvent::Deleted {
            revision, resource, ..
        } => {
            assert_eq!(revision, rev_del);
            assert_eq!(resource.id, a.id);
        }
        other => panic!("unexpected {other:?}"),
    }

    // 지난 revision부터 다시 구독하면 보관한 변경을 다시 받는다.
    let mut again = c.watch(rev).unwrap();
    assert_eq!(next(&mut again).await.revision(), rev_b);
}

#[tokio::test]
async fn watch_history_does_not_survive_restart() {
    let mut tc = TestCluster::start(1).await;
    let rev = tc.get(node(1)).create(&volume("disk-a")).await.unwrap();
    tc.stop(node(1)).await;
    tc.open(node(1)).await;
    tc.leader().await;

    let c = tc.get(node(1));
    assert!(matches!(c.watch(rev - 1), Err(WatchError::Expired { .. })));
    let (list_rev, _) = c.list::<VolumeSpec>().unwrap();
    assert!(c.watch(list_rev).is_ok());
}

fn vm(name: &str, volumes: &[&str], macs: &[&str]) -> orbivisor_types::vm::Vm {
    let spec = serde_json::json!({
        "cpu": {"sockets": 1, "cores": 1},
        "memory_mib": 256,
        "machine": "virt",
        "disks": volumes.iter().map(|v| serde_json::json!({"volume": v, "bus": "virtio-blk"})).collect::<Vec<_>>(),
        "nics": macs.iter().map(|m| serde_json::json!({"network": "user", "model": "virtio", "mac": m})).collect::<Vec<_>>(),
    });
    orbivisor_types::resource::Resource::new(name, serde_json::from_value(spec).unwrap())
}

#[tokio::test]
async fn a_volume_or_mac_belongs_to_one_vm() {
    use orbivisor_types::vm::VmSpec;
    let tc = TestCluster::start(1).await;
    let c = tc.get(node(1));
    let mac = "52:54:00:00:00:01";
    let a = vm("a", &["root-a"], &[mac]);
    c.create(&a).await.unwrap();

    let in_use = |e: ClusterError, field: &str| match e {
        ClusterError::Rejected(Rejection::InUse {
            kind: Kind::Vm,
            field: f,
            holder,
            ..
        }) => f == field && holder == a.id,
        _ => false,
    };
    let err = c.create(&vm("b", &["root-a"], &[])).await.unwrap_err();
    assert!(in_use(err, "volume"));
    let err = c.create(&vm("b", &["root-b"], &[mac])).await.unwrap_err();
    assert!(in_use(err, "mac"));

    // 다른 VM을 바꿔 겹치게 해도 거부한다. 자기 spec을 다시 쓰는 것은 된다.
    let b = vm("b", &["root-b"], &[]);
    let rev = c.create(&b).await.unwrap();
    let err = c
        .update_spec(
            b.id,
            Some(rev),
            BTreeMap::new(),
            &vm("b", &["root-a"], &[]).spec,
        )
        .await
        .unwrap_err();
    assert!(in_use(err, "volume"));
    c.update_spec::<VmSpec>(a.id, None, BTreeMap::new(), &a.spec)
        .await
        .unwrap();

    // 한 VM 안에서 같은 볼륨을 두 번 붙일 수도 없다.
    let c2 = vm("c", &["root-c", "root-c"], &[]);
    let err = c.create(&c2).await.unwrap_err();
    assert!(matches!(
        err,
        ClusterError::Rejected(Rejection::InUse { holder, .. }) if holder == c2.id
    ));
}

/// SDN NIC 하나(계획 65)의 VM
fn sdn_vm(name: &str, network: &str, ip: &str, template: bool) -> orbivisor_types::vm::Vm {
    let spec = serde_json::json!({
        "cpu": {"sockets": 1, "cores": 1},
        "memory_mib": 256,
        "machine": "virt",
        "disks": [],
        "nics": [{"network": network, "model": "virtio", "ips": [ip]}],
        "template": template,
    });
    orbivisor_types::resource::Resource::new(name, serde_json::from_value(spec).unwrap())
}

#[tokio::test]
async fn an_sdn_address_belongs_to_one_nic_per_network() {
    let tc = TestCluster::start(1).await;
    let c = tc.get(node(1));
    let a = sdn_vm("a", "tenant-a", "10.0.0.5", false);
    c.create(&a).await.unwrap();
    // 같은 네트워크의 같은 주소는 하나만이다(두 쓰기가 같은 주소를 노리면 뒤의 것이 거부된다).
    let err = c
        .create(&sdn_vm("b", "tenant-a", "10.0.0.5", false))
        .await
        .unwrap_err();
    assert!(
        matches!(&err, ClusterError::Rejected(Rejection::InUse { field, holder, .. })
            if field == "ip" && *holder == a.id),
        "{err}"
    );
    // 다른 네트워크(다른 폴더의 같은 CIDR)의 같은 주소는 된다.
    c.create(&sdn_vm("c", "tenant-b", "10.0.0.5", false))
        .await
        .unwrap();
    // 템플릿은 주소를 세지 않는다(API가 템플릿의 주소를 지운다).
    c.create(&sdn_vm("t", "tenant-a", "10.0.0.5", true))
        .await
        .unwrap();
    // 주소가 없는 VM은 겹치지 않는다.
    c.create(&vm("d", &[], &[])).await.unwrap();
}

fn snapshot(vm_id: uuid::Uuid, name: &str) -> orbivisor_types::snapshot::Snapshot {
    let spec = serde_json::json!({
        "vm": vm_id,
        "name": name,
        "memory": false,
        "vm_spec": vm("src", &["root-a"], &[]).spec,
    });
    let mut s: orbivisor_types::snapshot::Snapshot =
        orbivisor_types::resource::Resource::new("", serde_json::from_value(spec).unwrap());
    s.name = s.id.to_string();
    s
}

#[tokio::test]
async fn a_snapshot_name_is_unique_within_its_vm() {
    let tc = TestCluster::start(1).await;
    let c = tc.get(node(1));
    let (vm_a, vm_b) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
    let first = snapshot(vm_a, "before");
    c.create(&first).await.unwrap();

    let err = c.create(&snapshot(vm_a, "before")).await.unwrap_err();
    assert!(matches!(
        err,
        ClusterError::Rejected(Rejection::InUse { kind: Kind::Snapshot, holder, .. }) if holder == first.id
    ));
    // 다른 VM은 같은 이름을 쓸 수 있고, 같은 VM도 다른 이름은 된다.
    c.create(&snapshot(vm_b, "before")).await.unwrap();
    c.create(&snapshot(vm_a, "after")).await.unwrap();
}

/// `in_memory` 저장소는 데이터 디렉터리를 만들지 않고 쓰기·읽기가 된다(규모 시험).
#[tokio::test]
async fn in_memory_store_does_not_touch_the_data_dir() {
    let root = tempfile::TempDir::new().unwrap();
    let dir = root.path().join("node-1");
    let mut config = orbivisor_cluster::ClusterConfig::new(node(1), &dir);
    config.raft = common::raft_config();
    config.in_memory = true;
    let c = orbivisor_cluster::Cluster::open(
        config,
        orbivisor_cluster::memnet::MemRouter::default().network(node(1)),
    )
    .await
    .unwrap();
    c.initialize(BTreeMap::from([(node(1), common::addr(1))]))
        .await
        .unwrap();
    c.raft()
        .unwrap()
        .wait(Some(WAIT))
        .state(openraft::ServerState::Leader, "leader")
        .await
        .unwrap();
    let v = volume("disk-a");
    c.create(&v).await.unwrap();
    assert!(c.get::<VolumeSpec>(v.id).unwrap().is_some());
    assert!(!dir.exists());
    c.shutdown().await.unwrap();
}

async fn wait_members(c: &orbivisor_cluster::Cluster, what: &str, cond: impl Fn(&Members) -> bool) {
    let deadline = std::time::Instant::now() + WAIT;
    while !cond(&c.members()) {
        assert!(std::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// 클러스터 정보의 관찰 노드(`ClusterStatus.observers`)는 멤버 목록에 들어가 주소를 찾을 수 있다. Raft 구성원과
/// 겹치면(내리는 중) 구성원으로 센다. 관찰 노드의 링크(`observer_links`)는 링크 책과 `Members.links`에 들어간다.
/// 다시 연 노드는 저장소에서 바로 읽는다.
#[tokio::test]
async fn members_include_the_observers_in_the_cluster_info() {
    let mut tc = TestCluster::start(1).await;
    let me = node(1);
    let observer = node(9);
    let c = tc.get(me);
    let mut info: ClusterInfo = Resource::new(
        "test",
        ClusterSpec {
            ca_cert_pem: String::new(),
            ca_key_pem: String::new(),
            ..Default::default()
        },
    );
    c.create(&info).await.unwrap();
    assert!(!c.members().contains(observer));

    info.status.observers = BTreeMap::from([(observer.0, "node-9".into()), (me.0, "stale".into())]);
    let links = vec!["node-9".to_string(), "node-9b".to_string()];
    info.status.observer_links = BTreeMap::from([(observer.0, links.clone())]);
    c.update_status::<ClusterSpec>(info.id, &info.status)
        .await
        .unwrap();
    wait_members(c, "the observer is listed", |m| m.contains(observer)).await;
    let members = c.members();
    assert_eq!(members.addr(observer), Some("node-9"));
    assert_eq!(members.observers.len(), 1);
    assert_eq!(members.links[&observer], links);
    assert_eq!(c.link_book().links("node-9"), links);
    assert_eq!(
        members.addr(me),
        members.voters.get(&me).map(String::as_str)
    );

    tc.stop(me).await;
    tc.open(me).await;
    let c = tc.get(me);
    assert_eq!(c.members().addr(observer), Some("node-9"));
    assert_eq!(c.link_book().links("node-9"), links);

    c.update_status::<ClusterSpec>(info.id, &ClusterStatus::default())
        .await
        .unwrap();
    wait_members(c, "the observer is gone", |m| !m.contains(observer)).await;
    assert_eq!(c.members().addr(observer), None);
    assert_eq!(c.link_book().links("node-9"), ["node-9"]);
}

fn folder(name: &str, parent: Option<uuid::Uuid>) -> orbivisor_types::folder::Folder {
    use orbivisor_types::folder::{FolderKind, FolderSpec};
    let mut f: orbivisor_types::folder::Folder = Resource::new(
        "",
        FolderSpec {
            name: name.into(),
            kind: FolderKind::Vm,
            parent,
            quota: None,
            trusted_hosts: false,
        },
    );
    f.name = f.id.to_string();
    f
}

/// 두 폴더를 서로의 아래로 동시에 옮기면 하나만 이긴다. 같은 이름의 형제를 동시에 만들어도 하나만 된다(계획 62).
#[tokio::test]
async fn concurrent_folder_moves_and_names_resolve_in_commit_order() {
    use orbivisor_types::folder::FolderSpec;
    let tc = TestCluster::start(1).await;
    let c = tc.get(node(1));
    let (a, b) = (folder("a", None), folder("b", None));
    c.create(&a).await.unwrap();
    c.create(&b).await.unwrap();
    let a_under_b = FolderSpec {
        parent: Some(b.id),
        ..a.spec.clone()
    };
    let b_under_a = FolderSpec {
        parent: Some(a.id),
        ..b.spec.clone()
    };
    let (r1, r2) = tokio::join!(
        c.update_spec(a.id, None, BTreeMap::new(), &a_under_b),
        c.update_spec(b.id, None, BTreeMap::new(), &b_under_a),
    );
    let cycles = [&r1, &r2]
        .iter()
        .filter(|r| {
            matches!(
                r,
                Err(ClusterError::Rejected(Rejection::FolderCycle { .. }))
            )
        })
        .count();
    assert_eq!(cycles, 1, "{r1:?} {r2:?}");
    assert_eq!([&r1, &r2].iter().filter(|r| r.is_ok()).count(), 1);

    let (x, y) = (folder("Prod", None), folder("prod", None));
    let (r1, r2) = tokio::join!(c.create(&x), c.create(&y));
    assert_eq!([&r1, &r2].iter().filter(|r| r.is_ok()).count(), 1);
    assert!([r1, r2].into_iter().any(|r| matches!(
        r,
        Err(ClusterError::Rejected(Rejection::InUse {
            kind: Kind::Folder,
            ..
        }))
    )));
}

/// 상태 백업(계획 143-2): `export_state`의 본문을 빈 저장소에 설치해 열면 같은 객체가 있다.
#[tokio::test]
async fn export_state_matches_installed() {
    use openraft::storage::RaftStateMachine;

    let tc = TestCluster::start(1).await;
    let c = tc.get(node(1));
    let mut v = volume("disk-exported");
    v.revision = c.create(&v).await.unwrap();
    let (meta, data) = c.export_state().unwrap();
    assert!(meta.last_log_id.is_some_and(|l| l.index >= v.revision));

    let dir = tempfile::TempDir::new().unwrap();
    {
        let store =
            orbivisor_cluster::store::Store::open(&dir.path().join(orbivisor_cluster::DB_FILE))
                .unwrap();
        store
            .state_machine()
            .install_snapshot(&meta, Box::new(std::io::Cursor::new(data)))
            .await
            .unwrap();
    }
    let restored = orbivisor_cluster::Cluster::open(
        orbivisor_cluster::ClusterConfig::new(node(1), dir.path()),
        orbivisor_cluster::memnet::MemRouter::default().network(node(1)),
    )
    .await
    .unwrap();
    assert_eq!(
        restored.get_by_name::<VolumeSpec>("disk-exported").unwrap(),
        Some(v)
    );
    restored.shutdown().await.unwrap();
}

/// 앞 판 확인(계획 179)이 남은 로그를 빠짐없이 차례대로 본다.
#[tokio::test]
async fn raw_log_returns_every_remaining_entry() {
    let tc = TestCluster::start(1).await;
    let c = tc.get(node(1));
    for name in ["a", "b", "c"] {
        c.create(&volume(name)).await.unwrap();
    }
    let log = c.raw_log().unwrap();
    let last = c.list::<VolumeSpec>().unwrap().0;
    let indexes: Vec<u64> = log.iter().map(|(i, _)| *i).collect();
    assert_eq!(indexes, (indexes[0]..=last).collect::<Vec<_>>());
    assert!(log[log.len() - 1].1.to_string().contains("\"c\""));
    for (index, entry) in &log {
        assert_eq!(entry["log_id"]["index"], *index);
        assert_eq!(
            orbivisor_cluster::recheck::log_entry(entry).unwrap(),
            *entry
        );
    }
    // 치우면 지난 쓰기는 스냅샷에만 남고, 그 뒤로도 쓰고 읽는다.
    c.compact_log(std::time::Duration::from_secs(10))
        .await
        .unwrap();
    assert_eq!(c.raw_log().unwrap(), []);
    c.create(&volume("d")).await.unwrap();
    assert_eq!(c.raw_log().unwrap().len(), 1);
    assert_eq!(c.list::<VolumeSpec>().unwrap().1.len(), 4);
}
