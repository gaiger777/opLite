//! 공유 LVM 풀의 NVMe/TCP 접속(계획 181): 키는 쓰기만, 섞인 판 409, 루트 관리자만, 바꾸기와 선언형.

mod common;

use common::Env;
use orbivisor_types::node::{NodeSpec, SAN_CONNECT};
use orbivisor_types::storage::StoragePoolSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};

const NQN: &str = "nqn.2014-08.org.example:array";
// 0x07·0x09 32바이트와 CRC-32
const KEY: &str = "DHHC-1:01:BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwfLJNij:";
const MUTUAL: &str = "DHHC-1:01:CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQlGwA0N:";

fn nvme_pool() -> Value {
    json!({ "name": "san", "spec": { "backend": { "kind": "lvm-shared", "vg": "san", "nvme": {
        "portals": ["10.0.0.5", "10.0.1.5:4421"], "nqn": NQN,
        "auth": { "key": KEY, "mutual": { "key": MUTUAL } } } } } })
}

fn stored(env: &Env) -> Value {
    let pool = env.cluster.get_by_name::<StoragePoolSpec>("san");
    serde_json::to_value(pool.unwrap().unwrap().spec.backend).unwrap()["nvme"].clone()
}

fn assert_hidden(text: &str) {
    // 오류 글의 형식 안내(`DHHC-1:<hash>:…`)는 키가 아니다: 키 본문을 찾는다.
    for key in [KEY, MUTUAL] {
        let secret = key.split(':').nth(2).unwrap();
        assert!(!text.contains(secret), "{text}");
    }
}

async fn set_feature(env: &Env, on: bool) {
    let mut n = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    n.status.features.retain(|f| f != SAN_CONNECT);
    if on {
        n.status.features.push(SAN_CONNECT.into());
    }
    env.cluster
        .update_status::<NodeSpec>(env.node, &n.status)
        .await
        .unwrap();
}

#[tokio::test]
async fn nvme_keys_are_write_only_and_can_be_replaced() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, created) = admin.post("/storage-pools", nvme_pool()).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    // 상호 인증을 켰다는 것은 보인다.
    assert_eq!(
        created["spec"]["backend"]["nvme"],
        json!({ "portals": ["10.0.0.5", "10.0.1.5:4421"], "nqn": NQN, "auth": { "mutual": {} } })
    );
    for path in [
        "/storage-pools".to_string(),
        "/storage-pools/san".into(),
        "/manifests?kinds=StoragePool".into(),
        "/history/storage-pool/san".into(),
    ] {
        let (_, body) = admin.get(&path).await;
        assert_hidden(&body.to_string());
    }
    assert_eq!(stored(&env)["auth"]["key"], KEY);
    assert_eq!(stored(&env)["auth"]["mutual"]["key"], MUTUAL);

    let patch = json!({ "nvme_auth": { "key": MUTUAL }, "nvme_portals": ["10.0.0.5"] });
    let (status, body) = admin.patch("/storage-pools/san", patch, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_hidden(&body.to_string());
    assert_eq!(
        stored(&env),
        json!({ "portals": ["10.0.0.5"], "nqn": NQN, "auth": { "key": MUTUAL } })
    );
    let (status, body) = admin
        .patch("/storage-pools/san", json!({ "nvme_auth": null }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(stored(&env).get("auth").is_none());
    for bad in [
        json!({ "nvme_portals": [] }),
        json!({ "nvme_portals": ["10.0.0.5,hostnqn=x"] }),
        json!({ "nvme_auth": { "key": "DHHC-1:01:AAAA:" } }),
        json!({ "iscsi_portals": ["10.0.0.6"] }),
    ] {
        let (status, body) = admin.patch("/storage-pools/san", bad.clone(), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
        assert_hidden(&body.to_string());
    }
}

/// 섞인 판: 옛 노드는 `nvme`가 든 풀을 풀지 못한다.
#[tokio::test]
async fn nvme_pools_wait_for_every_node() {
    let env = Env::start().await;
    let admin = env.admin().await;
    set_feature(&env, false).await;
    let (status, err) = admin.post("/storage-pools", nvme_pool()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "cluster_upgrading", "{err}");
    set_feature(&env, true).await;
    let (status, body) = admin.post("/storage-pools", nvme_pool()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    set_feature(&env, false).await;
    let patch = json!({ "nvme_portals": ["10.0.0.5"] });
    let (status, err) = admin.patch("/storage-pools/san", patch, None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
}

/// 선언형: 그대로면 바뀜 없음, 포털이 바뀌면 저장한 키를 새 대상으로 보내지 않는다, NQN은 바꿀 수 없다.
#[tokio::test]
async fn declarative_keeps_nvme_keys_by_reference() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, body) = admin.post("/storage-pools", nvme_pool()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, exported) = admin.get("/manifests?kinds=StoragePool").await;
    let docs = exported["documents"].clone();
    for (path, value, expect) in [
        ("", Value::Null, "\"unchanged\":1"),
        ("portals", json!(["10.9.9.9"]), "secret_target_changed"),
        ("nqn", json!("nqn.other"), "immutable"),
    ] {
        let mut docs = docs.clone();
        if !path.is_empty() {
            docs[0]["spec"]["backend"]["nvme"][path] = value;
        }
        let (status, plan) = admin
            .post("/apply?dry_run=true", json!({ "documents": docs }))
            .await;
        assert_eq!(status, StatusCode::OK, "{plan}");
        assert!(plan.to_string().contains(expect), "{path}: {plan}");
        assert_hidden(&plan.to_string());
    }
    let mut docs = docs;
    // 뺀 칸은 그대로 두는 것이 규칙이라 상호 키를 없애려면 `null`을 적는다.
    docs[0]["spec"]["backend"]["nvme"]["auth"] = json!({ "key": MUTUAL, "mutual": null });
    let (status, started) = admin.post("/apply", json!({ "documents": docs })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let task = admin.wait_task(&started["task"]).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    assert_eq!(stored(&env)["auth"], json!({ "key": MUTUAL }));
}
