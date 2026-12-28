//! 노드 간 암호화(계획 182)의 API와 리더의 단계 옮기기. 노드의 보고는 저장소에 바로 쓴다(장치는 만들지 않는다).

mod common;

use common::Env;
use orbivisor_api::advance_wire_encryption;
use orbivisor_types::node::{Node, NodeSpec, WIRE_ENCRYPTION};
use orbivisor_types::resource::Resource;
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use orbivisor_types::wire::{NodeWire, WirePeer, WireStage, WireUnsupported};
use reqwest::StatusCode;
use serde_json::json;
use uuid::Uuid;

const PATH: &str = "/cluster/wire-encryption";

/// 이 노드의 상태를 본떠 노드를 하나 더하고, 둘에 터널 주소와 기능을 준다. 둘의 id를 돌려준다.
async fn two_nodes(env: &Env) -> [Uuid; 2] {
    let me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    let mut other: Node = Resource::new("n2", me.spec.clone());
    other.spec.address = "192.0.2.2:8006".into();
    other.status = me.status.clone();
    env.cluster.create(&other).await.unwrap();
    for (id, addr) in [(env.node, "192.0.2.1"), (other.id, "192.0.2.2")] {
        let mut n = env.cluster.get::<NodeSpec>(id).unwrap().unwrap();
        n.status.online = true;
        n.status.underlay = Some(addr.parse().unwrap());
        n.status.features.retain(|f| f != WIRE_ENCRYPTION);
        n.status.features.push(WIRE_ENCRYPTION.into());
        env.cluster
            .update_status::<NodeSpec>(id, &n.status)
            .await
            .unwrap();
    }
    [env.node, other.id]
}

/// 두 노드가 `stage`를 마치고 서로 연결됐다고 알린다.
async fn report(env: &Env, ids: [Uuid; 2], stage: WireStage) {
    for (id, peer) in [(ids[0], ids[1]), (ids[1], ids[0])] {
        write(
            env,
            id,
            NodeWire {
                stage,
                underlay_mtu: Some(1500),
                peers: vec![WirePeer {
                    node: peer,
                    lost_since: None,
                }],
                ..NodeWire::default()
            },
        )
        .await;
    }
}

async fn write(env: &Env, id: Uuid, wire: NodeWire) {
    let mut n = env.cluster.get::<NodeSpec>(id).unwrap().unwrap();
    n.status.wire = Some(wire);
    env.cluster
        .update_status::<NodeSpec>(id, &n.status)
        .await
        .unwrap();
}

#[tokio::test]
async fn it_is_turned_on_and_off_one_stage_at_a_time() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let ids = two_nodes(&env).await;
    let step = async || advance_wire_encryption(&env.cluster).await.unwrap();

    // 노드가 아직 알리지 않았으면 켜지 않는다.
    let (s, b) = admin.post(PATH, json!({ "enabled": true })).await;
    assert_eq!(
        (s, &b["code"]),
        (StatusCode::CONFLICT, &json!("wire_not_ready")),
        "{b}"
    );
    report(&env, ids, WireStage::Off).await;
    let (s, v) = admin.get(PATH).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!((&v["enabled"], &v["stage"]), (&json!(false), &json!("off")));
    assert_eq!(v["blocked"], json!([]));
    assert_eq!(v["nodes"].as_array().unwrap().len(), 2);
    assert_eq!(v["warnings"][0]["kind"], "small_mtu");
    assert_eq!(step().await, None);

    let dry = format!("{PATH}?dry_run=true");
    let (s, v) = admin.post(&dry, json!({ "enabled": true })).await;
    assert_eq!((s, &v["enabled"]), (StatusCode::OK, &json!(false)));
    let (s, v) = admin.post(PATH, json!({ "enabled": true })).await;
    assert_eq!((s, &v["enabled"]), (StatusCode::OK, &json!(true)), "{v}");
    assert_eq!(step().await, Some(WireStage::Keys));
    assert_eq!(step().await, None, "the nodes have not finished this stage");
    let (_, v) = admin.get(PATH).await;
    assert_eq!(v["blocked"][0]["reason"]["kind"], "behind", "{v}");
    for (done, next) in [
        (WireStage::Keys, Some(WireStage::Sending)),
        (WireStage::Sending, Some(WireStage::Enforced)),
        (WireStage::Enforced, None),
    ] {
        report(&env, ids, done).await;
        assert_eq!(step().await, next);
    }

    // 끄기는 확인을 받고, 다 꺼지면 설정에 남지 않는다.
    let (s, b) = admin.post(PATH, json!({ "enabled": false })).await;
    assert_eq!(
        (s, &b["code"]),
        (StatusCode::BAD_REQUEST, &json!("confirmation_required"))
    );
    let off = json!({ "enabled": false, "confirm": "disable" });
    assert_eq!(admin.post(PATH, off).await.0, StatusCode::OK);
    for (next, done) in [
        (WireStage::Sending, WireStage::Sending),
        (WireStage::Keys, WireStage::Keys),
        (WireStage::Off, WireStage::Off),
    ] {
        assert_eq!(step().await, Some(next));
        report(&env, ids, done).await;
    }
    assert_eq!(step().await, None);
    let settings = env.cluster.get_by_name::<SettingsSpec>(SETTINGS_NAME);
    assert_eq!(settings.unwrap().unwrap().spec.wire_encryption, None);
}

#[tokio::test]
async fn nodes_that_cannot_encrypt_refuse_it() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let ids = two_nodes(&env).await;
    report(&env, ids, WireStage::Off).await;
    let fips = NodeWire {
        unsupported: Some(WireUnsupported::Fips),
        ..NodeWire::default()
    };
    write(&env, ids[1], fips).await;
    let (s, b) = admin.post(PATH, json!({ "enabled": true })).await;
    assert_eq!(s, StatusCode::CONFLICT);
    let text = b["message"].as_str().unwrap();
    assert!(text.contains("n2 runs in FIPS mode"), "{text}");

    // 옛 버전 노드
    report(&env, ids, WireStage::Off).await;
    let mut n = env.cluster.get::<NodeSpec>(ids[1]).unwrap().unwrap();
    n.status.features.clear();
    env.cluster
        .update_status::<NodeSpec>(ids[1], &n.status)
        .await
        .unwrap();
    let (s, b) = admin.post(PATH, json!({ "enabled": true })).await;
    assert_eq!(
        (s, &b["code"]),
        (StatusCode::CONFLICT, &json!("cluster_upgrading")),
        "{b}"
    );
}
