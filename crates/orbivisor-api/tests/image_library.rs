//! 계획 116: 이미지 라이브러리 — 이미지 표시(레이블 `orbivisor.io/role=image`)를 올리기·만들기에서 붙이고 `PUT /volumes/{key}/role`로
//! 바꾸기, 설정 `images`(이미지 저장소 풀·폐쇄망, 기능 `image-library`), 카탈로그 닿음. 가짜 저장소(FakeStorage)로 돈다.

mod common;

use std::sync::Arc;

use common::{Client, Env, FakeStorage, vm_request};
use orbivisor_types::node::IMAGE_LIBRARY;
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{PoolBackend, ROLE_LABEL, StoragePoolSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};

const MIB: u64 = 1 << 20;

/// dir 풀 `local`(이 노드)과 가짜 저장소 Task 실행기
async fn setup() -> (Env, Client) {
    let mut env = Env::start().await;
    let dir = env.dir.path().join("local");
    std::fs::create_dir_all(&dir).unwrap();
    let p = Resource::new(
        "local",
        StoragePoolSpec {
            backend: PoolBackend::Dir { path: dir },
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
    (env, admin)
}

/// 빈 볼륨 `name`을 만들고 준비될 때까지 기다린다.
async fn blank(admin: &Client, name: &str, labels: Value) {
    let (status, task) = admin
        .post(
            "/volumes",
            json!({ "name": name, "labels": labels,
                    "spec": { "pool": "local", "size_bytes": MIB, "format": "qcow2" } }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
}

async fn role(admin: &Client, name: &str) -> Value {
    let (_, volume) = admin.get(&format!("/volumes/{name}")).await;
    volume["labels"][ROLE_LABEL].clone()
}

#[tokio::test]
async fn a_chunked_upload_can_become_an_image() {
    let (_env, admin) = setup().await;
    let (status, up) = admin
        .post(
            "/uploads",
            json!({ "name": "rocky", "pool": "local", "format": "raw", "source_format": "raw",
                    "size": 6, "image": true }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{up}");
    assert_eq!(up["image"], true, "{up}");
    let id = up["id"].as_str().unwrap();
    let r = admin
        .http
        .put(format!("{}/api/v1/uploads/{id}?offset=0", admin.base))
        .bearer_auth(admin.token.as_ref().unwrap())
        .header("content-type", "application/octet-stream")
        .body(b"rawraw".to_vec());
    assert_eq!(admin.send(r).await.0, StatusCode::OK);
    let (status, task) = admin
        .post(&format!("/uploads/{id}/complete"), Value::Null)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    assert_eq!(role(&admin, "rocky").await, "image");

    // 표시 없이 올린 것은 데이터 디스크다(옛 요청 그대로).
    let (status, up) = admin
        .post(
            "/uploads",
            json!({ "name": "data", "pool": "local", "format": "raw", "source_format": "raw", "size": 1 }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{up}");
    assert!(up.get("image").is_none_or(|v| v == false), "{up}");
}

#[tokio::test]
async fn the_role_of_a_ready_disk_can_change() {
    let (_env, admin) = setup().await;
    blank(&admin, "base", json!({})).await;
    assert_eq!(role(&admin, "base").await, Value::Null);

    let (status, body) = admin
        .put("/volumes/base/role", json!({ "image": true }), None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(role(&admin, "base").await, "image");
    // 같은 값은 그대로 받는다.
    let (status, _) = admin
        .put("/volumes/base/role", json!({ "image": true }), None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = admin
        .put("/volumes/base/role", json!({ "image": false }), None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(role(&admin, "base").await, Value::Null);

    // 만들 때 레이블로 붙여도 된다.
    blank(&admin, "img", json!({ ROLE_LABEL: "image" })).await;
    assert_eq!(role(&admin, "img").await, "image");
}

#[tokio::test]
async fn a_vm_disk_cannot_become_an_image() {
    let (_env, admin) = setup().await;
    blank(&admin, "root", json!({})).await;
    let mut body = vm_request("web");
    body["spec"]["disks"] = json!([{ "volume": "root", "bus": "virtio-blk" }]);
    let (status, vm) = admin.post("/vms", body).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let (status, err) = admin
        .put("/volumes/root/role", json!({ "image": true }), None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "volume_in_use", "{err}");
    // 없는 볼륨은 404
    let (status, _) = admin
        .put("/volumes/nope/role", json!({ "image": true }), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn image_settings_keep_the_pool_and_offline() {
    let (_env, admin) = setup().await;
    let (status, body) = admin
        .patch(
            "/settings",
            json!({ "images": { "pool": "local", "offline": true } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, settings) = admin.get("/settings").await;
    assert_eq!(
        settings["spec"]["images"],
        json!({ "pool": "local", "offline": true }),
        "{settings}"
    );
    // 준 칸만 바꾼다.
    let (status, _) = admin
        .patch("/settings", json!({ "images": { "offline": false } }), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, settings) = admin.get("/settings").await;
    assert_eq!(settings["spec"]["images"], json!({ "pool": "local" }));
    // 없는 풀은 400
    let (status, err) = admin
        .patch("/settings", json!({ "images": { "pool": "ghost" } }), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    // ""는 지운다 — 모두 기본이면 칸을 쓰지 않는다.
    let (status, _) = admin
        .patch("/settings", json!({ "images": { "pool": "" } }), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, settings) = admin.get("/settings").await;
    assert!(settings["spec"].get("images").is_none(), "{settings}");
}

#[tokio::test]
async fn image_settings_wait_for_every_node_to_know_image_library() {
    let (env, admin) = setup().await;
    env.without_feature(IMAGE_LIBRARY).await;
    let (status, err) = admin
        .patch("/settings", json!({ "images": { "offline": true } }), None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "cluster_upgrading", "{err}");
}

#[tokio::test]
async fn an_offline_cluster_does_not_reach_the_catalog() {
    let (_env, admin) = setup().await;
    let (status, _) = admin
        .patch("/settings", json!({ "images": { "offline": true } }), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = admin.get("/image-catalog/reachability").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "reachable": false, "offline": true }));
}
