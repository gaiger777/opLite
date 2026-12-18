//! 계획 104-3: 강화 VM — 요구 칸 400 `hardened_requires`(빠진 칸 목록), 기능 `hardened-vm` 게이트 409, 강화 VM에서 요구 칸
//! 끄기·풀기 거절, 강화 노드에만 놓기(`not_hardened`), 미리 확인. Mock 하이퍼바이저와 가짜 저장소(FakeStorage)로 돈다.

mod common;

use std::sync::Arc;

use common::{Client, Env, FakeStorage, vm_request};
use orbivisor_types::node::{HARDENED_VM, NodeSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};

const MIB: u64 = 1 << 20;

/// dir 풀 `local`(이 노드), 가짜 저장소 Task 실행기, builtin 키 공급자 `main`과 암호화 볼륨 `secret`
async fn setup() -> (Env, Client) {
    let mut env = Env::start().await;
    let p = Resource::new(
        "local",
        StoragePoolSpec {
            backend: PoolBackend::Dir {
                path: env.dir.path().join("local"),
            },
            nodes: vec![],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    env.cluster.create(&p).await.unwrap();
    env.pool_ready("local").await;
    env.stop_runner().await;
    env.start_runner_with(Arc::new(FakeStorage::default()))
        .await;
    let admin = env.admin().await;
    let (status, body) = admin
        .post(
            "/key-providers",
            json!({ "name": "main", "kind": { "builtin": {} } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, task) = admin
        .post(
            "/volumes",
            json!({ "name": "secret", "spec": { "pool": "local", "size_bytes": MIB,
                    "format": "qcow2", "encryption": {} } }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    (env, admin)
}

/// 요구 칸을 모두 갖춘 강화 VM 만들기 본문(꺼진 채)
fn hardened_vm(name: &str) -> Value {
    let mut body = vm_request(name);
    let spec = &mut body["spec"];
    spec["disks"] = json!([{ "volume": "secret", "bus": "virtio-blk" }]);
    spec["firmware"] = json!("uefi");
    spec["secure_boot"] = json!(true);
    spec["tpm"] = json!(true);
    spec["encryption"] = json!({});
    spec["hardened"] = json!(true);
    body
}

#[tokio::test]
async fn hardened_vm_lists_every_missing_requirement() {
    let (_env, admin) = setup().await;
    let mut body = vm_request("v1");
    body["spec"]["firmware"] = json!("bios");
    body["spec"]["hardened"] = json!(true);
    let (status, err) = admin.post("/vms", body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    assert_eq!(err["code"], "hardened_requires", "{err}");
    assert_eq!(
        err["details"]["missing"],
        json!(["firmware", "secure_boot", "tpm", "encryption"]),
        "{err}"
    );
    // 하나만 빠져도 그것만 적는다.
    let mut body = hardened_vm("v1");
    body["spec"]["tpm"] = json!(false);
    let (status, err) = admin.post("/vms", body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    assert_eq!(err["details"]["missing"], json!(["tpm"]), "{err}");
    // 미리 확인도 같은 문제를 알린다.
    let mut body = vm_request("v1");
    body["spec"]["hardened"] = json!(true);
    let (status, answer) = admin.post("/vm-checks", body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let codes: Vec<&str> = answer["problems"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["code"].as_str())
        .collect();
    assert_eq!(codes, ["hardened_requires"], "{answer}");
}

#[tokio::test]
async fn hardened_vm_waits_for_every_node_to_know_hardened_vm() {
    let (env, admin) = setup().await;
    env.without_feature(HARDENED_VM).await;
    let (status, err) = admin.post("/vms", hardened_vm("v1")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "cluster_upgrading", "{err}");
    // 강화가 아닌 VM은 그대로 받는다.
    let (status, body) = admin.post("/vms", vm_request("v2")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[tokio::test]
async fn hardened_vm_keeps_its_requirements_until_hardened_is_off() {
    let (_env, admin) = setup().await;
    let (status, vm) = admin.post("/vms", hardened_vm("v1")).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    assert_eq!(vm["spec"]["hardened"], true, "{vm}");

    // 강화 VM에서 TPM을 끄면 400 — 먼저 `hardened`를 끈다.
    let (_, vm) = admin.get("/vms/v1").await;
    let mut spec = vm["spec"].clone();
    spec["tpm"] = json!(false);
    let (status, err) = admin
        .put("/vms/v1", json!({ "spec": spec.clone() }), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    assert_eq!(err["code"], "hardened_requires", "{err}");
    assert_eq!(err["details"]["missing"], json!(["tpm"]), "{err}");
    // 암호화 풀기도 거절한다.
    let (status, err) = admin.post("/vms/v1/decrypt", json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    assert_eq!(err["code"], "hardened_requires", "{err}");

    // `hardened`를 함께 끄면 받는다(거짓이면 쓰지 않는다).
    spec["hardened"] = json!(false);
    let (status, vm) = admin.put("/vms/v1", json!({ "spec": spec }), None).await;
    assert_eq!(status, StatusCode::OK, "{vm}");
    assert!(vm["spec"].get("hardened").is_none(), "{vm}");
    assert!(vm["spec"].get("tpm").is_none(), "{vm}");
}

#[tokio::test]
async fn hardened_vm_runs_only_on_hardened_nodes() {
    let (env, admin) = setup().await;
    // 시험 노드는 QEMU 격리를 알리지 않는다 — 강화 노드가 아니다.
    let mut body = hardened_vm("v1");
    body["spec"]["power"] = json!("running");
    let (status, err) = admin.post("/vms", body).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "no_node", "{err}");
    let node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap().name;
    let why = err["details"]["nodes"][&node].as_str().unwrap_or_default();
    assert!(why.contains("not_hardened"), "{err}");
    // 노드를 정해 켜도 강화 노드여야 한다.
    let mut body = hardened_vm("v2");
    body["spec"]["power"] = json!("running");
    body["spec"]["node"] = json!(env.node);
    let (status, err) = admin.post("/vms", body).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "no_node", "{err}");
    assert!(
        err["message"].as_str().unwrap().contains("not_hardened"),
        "{err}"
    );
}

/// 계획 104-4: 미리 확인은 암호화 요청(`{}`·`{provider}`)을 받는다 — 웹 "강화 VM" 스위치가 만들기 전에 확인한다. 공급자가
/// 없으면 만들기처럼 알린다.
#[tokio::test]
async fn vm_check_accepts_an_encryption_request() {
    let (_env, admin) = setup().await;
    let (status, answer) = admin.post("/vm-checks", hardened_vm("v1")).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(answer["problems"], json!([]), "{answer}");
    let mut body = hardened_vm("v1");
    body["spec"]["encryption"] = json!({ "provider": "nope" });
    let (status, answer) = admin.post("/vm-checks", body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["ok"], false, "{answer}");
    assert!(
        answer["problems"][0]["message"]
            .as_str()
            .unwrap()
            .contains("nope"),
        "{answer}"
    );
}
