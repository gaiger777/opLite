//! 저장된 비밀 잠그기의 켜기와 교체(계획 172): 모든 노드가 키를 가진 뒤에만 잠그고, 늦게 온 옛 키의 쓰기도 다시 잠그고, 물러난 키는
//! 쓰는 기록이 없을 때만 지운다.

mod common;

use common::Env;
use orbivisor_api::key_ring::sync_once;
use orbivisor_api::stored_secrets::tick;
use orbivisor_types::cluster::ClusterSpec;
use orbivisor_types::disk_key::Kek;
use orbivisor_types::node::{NodeCrypto, NodeSpec, NodeStatus, SEALED_SECRETS};
use orbivisor_types::remote::RemoteSpec;
use orbivisor_types::resource::{Kind, Resource};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

const MARK: &str = "MARK-remote-token";
const HOUR: u64 = 3600;

async fn add_node(env: &Env, name: &str, witness: bool) -> Uuid {
    let mut node: Resource<NodeSpec, NodeStatus> = Resource::new(
        name,
        serde_json::from_value(json!({ "address": format!("{name}:8006"), "witness": witness }))
            .unwrap(),
    );
    node.status.features = orbivisor_types::node::FEATURES
        .iter()
        .map(|f| f.to_string())
        .collect();
    env.cluster.create(&node).await.unwrap();
    node.id
}

/// 노드 `id`가 `keks`를 가졌다고 알린다.
async fn ready(env: &Env, id: Uuid, keks: &[&str]) {
    let mut status = env.cluster.get::<NodeSpec>(id).unwrap().unwrap().status;
    status.crypto = Some(NodeCrypto {
        ready_keks: keks.iter().map(|k| k.to_string()).collect(),
        provider_errors: Vec::new(),
        tpm_keks: Vec::new(),
    });
    env.cluster
        .update_status::<NodeSpec>(id, &status)
        .await
        .unwrap();
}

fn raw_token(env: &Env, id: Uuid) -> String {
    let raw = env.cluster.get_raw(Kind::Remote, id).unwrap().unwrap();
    raw.spec["token"].as_str().unwrap().to_string()
}

fn key(view: &Value, name: &str) -> String {
    view[name].as_str().unwrap_or_default().to_string()
}

#[tokio::test]
async fn sealing_waits_for_every_node_and_rotation_drops_the_old_key() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let other = add_node(&env, "node2", false).await;
    add_node(&env, "wit", true).await;
    let remote = Resource::new(
        "dr",
        serde_json::from_value::<RemoteSpec>(json!({
            "url": "https://r", "ca_fingerprint": "sha256:00", "token": MARK, "ca_pem": "PEM"
        }))
        .unwrap(),
    );
    env.cluster.create(&remote).await.unwrap();
    // 같은 폴더의 디스크 키
    let disk = env.state.keys.store(&Kek::generate()).unwrap();
    let view = async || admin.get("/cluster/secrets").await.1;
    let v = view().await;
    assert_eq!(v["sealed"], false, "{v}");
    assert!(v["plain_records"].as_u64().unwrap() >= 1, "{v}");
    let (s, b) = admin.post("/cluster/secrets/rotate", json!({})).await;
    assert_eq!(
        (s, &b["code"]),
        (StatusCode::CONFLICT, &json!("secrets_not_sealed"))
    );

    // 이 기능을 모르는 노드가 있으면 켜지 않는다.
    let mut status = env.cluster.get::<NodeSpec>(other).unwrap().unwrap().status;
    let all = status.features.clone();
    status.features.retain(|f| f != SEALED_SECRETS);
    env.cluster
        .update_status::<NodeSpec>(other, &status)
        .await
        .unwrap();
    let (s, b) = admin.post("/cluster/secrets/seal", json!({})).await;
    assert_eq!(
        (s, &b["code"]),
        (StatusCode::CONFLICT, &json!("cluster_upgrading"))
    );
    status.features = all;
    env.cluster
        .update_status::<NodeSpec>(other, &status)
        .await
        .unwrap();

    // CA 키가 평문이면 위트니스가 다른 노드인 척해 키를 받을 수 있다.
    let (s, b) = admin.post("/cluster/secrets/seal", json!({})).await;
    assert_eq!(
        (s, &b["code"]),
        (StatusCode::CONFLICT, &json!("ca_key_not_locked"))
    );
    common::lock_ca(&env.cluster).await;

    let (s, v) = admin.post("/cluster/secrets/seal", json!({})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let first = key(&v, "next");
    let (s, b) = admin.post("/cluster/secrets/seal", json!({})).await;
    assert_eq!(
        (s, &b["code"]),
        (StatusCode::CONFLICT, &json!("secrets_sealed"))
    );

    // node2가 키를 갖기 전에는 한 기록도 잠그지 않는다. 위트니스는 기다리지 않는다.
    sync_once(&env.state).await;
    tick(&env.state, 1).await.unwrap();
    let v = view().await;
    assert_eq!(v["nodes_without_key"], json!(["node2"]), "{v}");
    assert_eq!(v["sealed"], false, "{v}");
    assert_eq!(raw_token(&env, remote.id), MARK);
    ready(&env, other, &[&first]).await;
    tick(&env.state, 1).await.unwrap();
    let v = view().await;
    assert_eq!(
        (key(&v, "current"), &v["next"]),
        (first.clone(), &Value::Null)
    );
    assert_eq!(v["plain_records"], 0, "{v}");
    let sealed_by_first = raw_token(&env, remote.id);
    assert!(sealed_by_first.contains(&first), "{sealed_by_first}");
    let token = || {
        let r = env.cluster.get::<RemoteSpec>(remote.id).unwrap().unwrap();
        r.spec.token
    };
    assert_eq!(token(), MARK);

    // 교체
    let (s, v) = admin.post("/cluster/secrets/rotate", json!({})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let second = key(&v, "next");
    let (_, b) = admin.post("/cluster/secrets/rotate", json!({})).await;
    assert_eq!(b["code"], "secrets_busy", "{b}");
    sync_once(&env.state).await;
    ready(&env, other, &[&first, &second]).await;
    tick(&env.state, 100).await.unwrap();
    let v = view().await;
    assert_eq!(key(&v, "current"), second);
    assert_eq!(v["retired"], json!([first]), "{v}");
    assert_eq!(v["old_key_records"], 0, "{v}");
    assert_eq!(token(), MARK);

    // 뒤처진 노드가 옛 키로 잠근 쓰기가 늦게 온다: 그 노드의 눈에는 옛 키가 아직 지금 키다.
    let info = env.cluster.list::<ClusterSpec>().unwrap().1.remove(0);
    let set_current = async |id: &str| {
        let info = env.cluster.list::<ClusterSpec>().unwrap().1.remove(0);
        let mut spec = info.spec;
        spec.secrets.as_mut().unwrap().current = Some(id.into());
        env.cluster
            .update_spec(info.id, None, info.labels, &spec)
            .await
            .unwrap();
    };
    set_current(&first).await;
    env.cluster.reseal().await.unwrap();
    set_current(&second).await;
    assert!(raw_token(&env, remote.id).contains(&first));
    // 한 시간이 지났어도 옛 키로 잠긴 기록이 있으면 지우지 않고, 그 기록부터 다시 잠근다.
    tick(&env.state, 100 + HOUR).await.unwrap();
    let v = view().await;
    assert_eq!(v["retired"], json!([first]), "{v}");
    assert!(raw_token(&env, remote.id).contains(&second));
    sync_once(&env.state).await;
    assert!(env.state.keys.get(&first).is_some());
    tick(&env.state, 100 + HOUR - 1).await.unwrap();
    assert_eq!(view().await["retired"], json!([first]));
    tick(&env.state, 100 + HOUR).await.unwrap();
    assert_eq!(view().await["retired"], json!([]));
    sync_once(&env.state).await;
    let file = |id: &str| env.dir.path().join(format!("keys/{id}.key")).exists();
    assert!(env.state.keys.get(&first).is_none() && !file(&first));
    assert!(file(&second) && file(&disk));
    assert_eq!(token(), MARK);
    assert_eq!(
        env.cluster
            .get::<ClusterSpec>(info.id)
            .unwrap()
            .unwrap()
            .spec
            .shared_key,
        info.spec.shared_key
    );

    // 바꿔야 할 비밀의 이름만 준다. 값은 잠근 꼴로도 없다.
    let (s, list) = admin.get("/cluster/secrets/exposure").await;
    assert_eq!(s, StatusCode::OK);
    let mine = json!({ "kind": "remote", "name": "dr", "field": "/spec/token" });
    assert!(list.as_array().unwrap().contains(&mine), "{list}");
    let text = list.to_string();
    assert!(!text.contains(MARK) && !text.contains("oplsec1"), "{text}");
    assert_eq!(
        view().await["nodes_without_tpm"],
        json!([
            env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap().name,
            "node2"
        ])
    );
    let (_, baseline) = admin.get("/security-baseline").await;
    let mut items = baseline["items"].as_array().unwrap().iter();
    let item = items.find(|i| i["check"] == "stored-secrets");
    assert_eq!(item.unwrap()["result"], "pass");

    // 응답과 감사에 키나 비밀이 없다: id만 있다.
    let (_, audit) = admin.get("/audit").await;
    let text = audit.to_string();
    assert!(text.contains(&second) && !text.contains(MARK), "{text}");
}

/// 새 키를 만든 노드를 다른 노드가 받기 전에 잃었다: 다시 켜거나 바꾸면 새 키로 갈음한다.
#[tokio::test]
async fn a_new_key_that_no_node_has_is_replaced() {
    let env = Env::start().await;
    common::lock_ca(&env.cluster).await;
    let admin = env.admin().await;
    let lost = || env.state.keys.remove(&next_of(&env)).unwrap();
    for (action, sealed) in [("seal", false), ("rotate", true)] {
        let path = format!("/cluster/secrets/{action}");
        let (s, v) = admin.post(&path, json!({})).await;
        assert_eq!((s, &v["next_lost"]), (StatusCode::OK, &json!(false)), "{v}");
        let first = next_of(&env);
        let (s, _) = admin.post(&path, json!({})).await;
        assert_eq!(s, StatusCode::CONFLICT);
        lost();
        let (_, v) = admin.get("/cluster/secrets").await;
        assert_eq!(
            (&v["next_lost"], &v["sealed"]),
            (&json!(true), &json!(sealed))
        );
        let (s, v) = admin.post(&path, json!({})).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        let second = next_of(&env);
        assert_ne!(first, second);
        // 잃은 줄 안 노드가 돌아오면 그 키 파일을 지운다.
        let keys = env
            .cluster
            .list::<ClusterSpec>()
            .unwrap()
            .1
            .remove(0)
            .spec
            .secrets;
        assert!(keys.unwrap().dropped.contains(&first));
        sync_once(&env.state).await;
        tick(&env.state, 1).await.unwrap();
        let (_, v) = admin.get("/cluster/secrets").await;
        assert_eq!(key(&v, "current"), second, "{v}");
    }
}

fn next_of(env: &Env) -> String {
    let info = env.cluster.list::<ClusterSpec>().unwrap().1.remove(0);
    info.spec.secrets.unwrap().next.unwrap()
}
