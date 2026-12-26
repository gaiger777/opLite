//! 상태 백업에서 되살리기(계획 143-3): 셋 노드 클러스터의 상태를 떠서(`export_state`) 새 디렉터리에 `restore_fresh`로
//! 설치하면 그 노드 하나가 투표 멤버인 클러스터로 열려 리더가 되고, 객체가 같고, 클러스터 객체에 복구 보류가 있다.

mod common;

use common::{TestCluster, node, volume};
use orbivisor_cluster::memnet::MemRouter;
use orbivisor_cluster::restore::{check_schema, objects, restore_fresh};
use orbivisor_cluster::store::{SCHEMA_VERSION, StoreError};
use orbivisor_cluster::types::OrbNode;
use orbivisor_cluster::{Cluster, ClusterConfig, DB_FILE};
use orbivisor_types::ca::{CaRotation, CaStep, LockedCaKey};
use orbivisor_types::cluster::{ClusterInfo, ClusterSpec, RestoreHold};
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::storage::VolumeSpec;

fn hold() -> RestoreHold {
    RestoreHold {
        file: "20261222T023000Z.osb".into(),
        created_at: 10,
        restored_at: 20,
        as_node: None,
        audited: false,
        started: Vec::new(),
        running_on: Default::default(),
    }
}

async fn three_node_export() -> (
    TestCluster,
    Vec<u8>,
    openraft::SnapshotMeta<orbivisor_cluster::types::NodeId, OrbNode>,
    VolumeSpec,
) {
    let tc = TestCluster::start(3).await;
    let leader = tc.leader().await;
    let c = tc.get(leader);
    let info: ClusterInfo = Resource::new(
        "restored",
        ClusterSpec {
            ca_cert_pem: "CERT".into(),
            ca_key_pem: "KEY".into(),
            ca_rotation: Some(CaRotation {
                step: CaStep::Reissue,
                new_ca_pem: "NEW".into(),
                signature: None,
                new_key: LockedCaKey {
                    nonce: String::new(),
                    sealed: String::new(),
                },
                started_at: 1,
                node_keys: Vec::new(),
            }),
            ..Default::default()
        },
    );
    c.create(&info).await.unwrap();
    let v = volume("disk-kept");
    c.create(&v).await.unwrap();
    let token: orbivisor_types::cluster::JoinToken = Resource::new(
        "token",
        orbivisor_types::cluster::JoinTokenSpec {
            secret_hash: "TOKEN-HASH".into(),
            expires_at: 1,
            signed: None,
        },
    );
    c.create(&token).await.unwrap();
    let (meta, data) = c.export_state().unwrap();
    (tc, data, meta, v.spec)
}

#[tokio::test]
async fn restored_store_opens_as_single_member_leader() {
    let (_tc, data, meta, spec) = three_node_export().await;
    assert_eq!(meta.last_membership.membership().voter_ids().count(), 3);
    // 합류 토큰은 백업에 넣지 않는다(계획 171 — 감싼 노드 키가 들어 있다).
    assert!(!String::from_utf8_lossy(&data).contains("TOKEN-HASH"));
    let me = node(7);
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join(DB_FILE);
    restore_fresh(&path, &meta, &data, me, OrbNode::single("node-7"), hold()).unwrap();
    assert!(!dir.path().join(format!("{DB_FILE}.tmp")).exists());
    // 처음부터 주인만 읽는다(redb가 열기 전에 0600으로 만듦).
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    let c = Cluster::open(
        ClusterConfig::new(me, dir.path()),
        MemRouter::default().network(me),
    )
    .await
    .unwrap();
    c.raft()
        .unwrap()
        .wait(Some(common::WAIT))
        .metrics(
            |m| m.state == openraft::ServerState::Leader,
            "restored node leads",
        )
        .await
        .unwrap();
    let members = c.members();
    assert_eq!(members.leader, Some(me));
    let m = c.raft().unwrap().metrics().borrow().clone();
    let membership = m.membership_config.membership().clone();
    assert_eq!(membership.voter_ids().collect::<Vec<_>>(), vec![me]);
    assert_eq!(membership.nodes().count(), 1);
    let kept = c.get_by_name::<VolumeSpec>("disk-kept").unwrap().unwrap();
    assert_eq!(kept.spec, spec);
    let info = c.get_by_name::<ClusterSpec>("restored").unwrap().unwrap();
    assert_eq!(info.spec.restore_hold, Some(hold()));
    assert_eq!(info.spec.ca_key_pem, "KEY");
    // 되살린 노드는 옛 CA의 새 인증서로 뜬다. 도중이던 교체를 남기면 꺼진 노드를 기다리며 합류를 막는다.
    assert_eq!(info.spec.ca_rotation, None);
    // 쓰기도 된다.
    c.create(&volume("after-restore")).await.unwrap();
    c.shutdown().await.unwrap();
}

#[tokio::test]
async fn refuses_existing_path() {
    let (_tc, data, meta, _) = three_node_export().await;
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join(DB_FILE);
    std::fs::write(&path, b"old").unwrap();
    let err =
        restore_fresh(&path, &meta, &data, node(7), OrbNode::single("n"), hold()).unwrap_err();
    assert!(err.to_string().contains("already exists"), "{err}");
    assert_eq!(std::fs::read(&path).unwrap(), b"old");
}

#[tokio::test]
async fn schema_mismatch_is_clear_error() {
    check_schema(SCHEMA_VERSION, "1.0.0").unwrap();
    let err = check_schema(SCHEMA_VERSION + 1, "9.9.9").unwrap_err();
    assert!(
        err.to_string().contains("install orbivisord 9.9.9"),
        "{err}"
    );

    // 본문의 스키마 판이 다르면 설치하지 않는다.
    let (_tc, data, meta, _) = three_node_export().await;
    assert!(
        objects(&data)
            .unwrap()
            .iter()
            .any(|(k, _)| *k == Kind::Volume)
    );
    let mut value: serde_json::Value = serde_json::from_slice(&data).unwrap();
    value["schema_version"] = (SCHEMA_VERSION + 1).into();
    let bumped = serde_json::to_vec(&value).unwrap();
    assert!(matches!(
        objects(&bumped),
        Err(StoreError::UnsupportedSchema { .. })
    ));
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join(DB_FILE);
    assert!(matches!(
        restore_fresh(&path, &meta, &bumped, node(7), OrbNode::single("n"), hold()),
        Err(StoreError::UnsupportedSchema { .. })
    ));
    assert!(!path.exists());
}
