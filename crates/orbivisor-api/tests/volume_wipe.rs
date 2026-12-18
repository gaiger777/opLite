//! 계획 127-5: 볼륨을 지울 때 남은 데이터 지우기 — 풀 `wipe_on_delete`(기능 게이트), 지우기 Task가 저장소에서 지우기 전에
//! 지우고(진행·감사 `volume.wiped`), 지우지 못하면 볼륨이 남아 다시 지울 수 있다. 암호화 볼륨은 `none`이어도 머리를 덮는다.
//! 가짜 저장소(FakeStorage)로 돈다.

mod common;

use std::sync::Arc;

use common::{Client, Env, FakeStorage};
use orbivisor_types::node::VOLUME_WIPE;
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec, VolumeSpec, WipeMode};
use reqwest::StatusCode;
use serde_json::{Value, json};

const MIB: u64 = 1 << 20;

/// dir 풀 `local`(이 노드), 가짜 저장소 Task 실행기
async fn setup() -> (Env, Arc<FakeStorage>) {
    let mut env = Env::start().await;
    let storage = Arc::new(FakeStorage::default());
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
    env.start_runner_with(storage.clone()).await;
    (env, storage)
}

async fn set_wipe(admin: &Client, mode: &str) -> (StatusCode, Value) {
    admin
        .patch(
            "/storage-pools/local",
            json!({ "wipe_on_delete": mode }),
            None,
        )
        .await
}

/// 볼륨을 만들고 그 id
async fn volume(env: &Env, admin: &Client, name: &str, encryption: Option<Value>) -> uuid::Uuid {
    let mut body = json!({
        "name": name,
        "spec": { "pool": "local", "size_bytes": MIB, "format": "qcow2" }
    });
    if let Some(e) = encryption {
        body["spec"]["encryption"] = e;
    }
    let (status, task) = admin.post("/volumes", body).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    env.cluster
        .get_by_name::<VolumeSpec>(name)
        .unwrap()
        .unwrap()
        .id
}

/// 감사 기록에 `parts`가 모두 든 항목이 생길 때까지 기다린다.
async fn audited(admin: &Client, parts: &[&str]) {
    for _ in 0..50 {
        let (_, audit) = admin.get("/audit?since=0").await;
        let found = audit["entries"].as_array().is_some_and(|items| {
            items.iter().any(|e| {
                let e = e.to_string();
                parts.iter().all(|p| e.contains(p))
            })
        });
        if found {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let (_, audit) = admin.get("/audit?since=0").await;
    panic!("no audit entry with {parts:?}: {audit}");
}

/// 볼륨을 지우는 Task를 끝까지 기다린 결과
async fn delete(admin: &Client, name: &str) -> Value {
    let (status, task) = admin.delete(&format!("/volumes/{name}")).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await
}

#[tokio::test]
async fn deleting_a_volume_wipes_it_by_the_pool_policy() {
    let (env, storage) = setup().await;
    let admin = env.admin().await;
    // 기본은 `none` — 지우기만 한다(지금까지와 같다).
    let plain = volume(&env, &admin, "v0", None).await;
    let done = delete(&admin, "v0").await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert!(storage.wipes().is_empty());
    assert!(storage.deleted().contains(&plain));

    let (status, pool) = set_wipe(&admin, "zero").await;
    assert_eq!(status, StatusCode::OK, "{pool}");
    assert_eq!(pool["spec"]["wipe_on_delete"], "zero", "{pool}");
    let id = volume(&env, &admin, "v1", None).await;
    storage.set_size(id, MIB);
    let done = delete(&admin, "v1").await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert_eq!(storage.wipes(), [(id, WipeMode::Zero, false)]);
    assert!(storage.deleted().contains(&id));
    // 감사: 방법·바이트·풀
    audited(
        &admin,
        &["\"volume.wiped\"", "mode=zero", "pool=local", "\"v1\""],
    )
    .await;

    // `discard`로 바꾸면 그 방법으로 지운다.
    set_wipe(&admin, "discard").await;
    let id = volume(&env, &admin, "v2", None).await;
    delete(&admin, "v2").await;
    assert_eq!(storage.wipes()[1], (id, WipeMode::Discard, false));
}

/// 지우지 못하면 Task가 실패하고 볼륨은 그대로 남는다 — 다시 지우면 지운다.
#[tokio::test]
async fn a_failed_wipe_keeps_the_volume_for_a_retry() {
    let (env, storage) = setup().await;
    let admin = env.admin().await;
    set_wipe(&admin, "zero").await;
    let id = volume(&env, &admin, "v1", None).await;
    storage.fail_wipes(1);
    let done = delete(&admin, "v1").await;
    assert_eq!(done["status"]["state"], "failed", "{done}");
    assert!(
        done["status"]["error"]
            .as_str()
            .is_some_and(|e| e.contains("injected wipe failure")),
        "{done}"
    );
    assert!(!storage.deleted().contains(&id));
    let (status, _) = admin.get("/volumes/v1").await;
    assert_eq!(status, StatusCode::OK);
    // 지우지 못한 것도 감사에 남는다(방법·풀·까닭).
    audited(
        &admin,
        &[
            "\"volume.wipe-failed\"",
            "mode=zero",
            "pool=local",
            "injected wipe failure",
        ],
    )
    .await;

    let done = delete(&admin, "v1").await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert_eq!(storage.wipes().len(), 2);
    assert!(storage.deleted().contains(&id));
    let (status, _) = admin.get("/volumes/v1").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// 암호화 볼륨은 풀이 `none`이어도 LUKS 머리를 덮고(암호 지우기), 감싼 DEK는 볼륨 기록과 함께 Raft에서 사라진다.
#[tokio::test]
async fn encrypted_volumes_are_crypto_erased_whatever_the_policy() {
    let (env, storage) = setup().await;
    let admin = env.admin().await;
    let (status, body) = admin
        .post(
            "/key-providers",
            json!({ "name": "main", "kind": { "builtin": {} } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = volume(&env, &admin, "d1", Some(json!({}))).await;
    let done = delete(&admin, "d1").await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert_eq!(storage.wipes(), [(id, WipeMode::None, true)]);
    assert!(env.cluster.get::<VolumeSpec>(id).unwrap().is_none());
    audited(&admin, &["crypto_erase=true", "mode=none"]).await;
}

/// `none`이 아닌 값은 모든 노드가 `volume-wipe`를 알아야 받는다(옛 노드는 풀의 새 칸을 풀지 못한다). `none`은 언제나 된다.
#[tokio::test]
async fn wipe_policy_waits_for_every_node_to_know_it() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    env.without_feature(VOLUME_WIPE).await;
    let (status, body) = set_wipe(&admin, "zero").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading", "{body}");
    let (status, body) = admin
        .post(
            "/storage-pools",
            json!({ "name": "other", "spec": {
                "backend": { "kind": "dir", "path": env.dir.path().join("other") },
                "wipe_on_delete": "discard" } }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading", "{body}");
    let (status, body) = set_wipe(&admin, "none").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["spec"].get("wipe_on_delete").is_none(), "{body}");
    // 모르는 값은 400
    let (status, _) = set_wipe(&admin, "shred").await;
    assert!(status.is_client_error());
}

/// 지우기 Task가 끝나지 않은 동안(남은 데이터를 지우느라 오래 걸린다) 볼륨은 준비된 채지만 붙이기·스냅샷·복사는 409
/// `volume_in_use`다.
#[tokio::test]
async fn a_volume_being_deleted_cannot_be_attached_snapshotted_or_copied() {
    let (mut env, _) = setup().await;
    let admin = env.admin().await;
    set_wipe(&admin, "zero").await;
    volume(&env, &admin, "v1", None).await;
    // 실행기가 없으면 지우기 Task가 기다린다.
    env.stop_runner().await;
    let (status, task) = admin.delete("/volumes/v1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");

    let mut vm = common::vm_request("web");
    vm["spec"]["disks"] = json!([{ "volume": "v1", "bus": "virtio-blk" }]);
    let (status, body) = admin.post("/vms", vm).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "volume_in_use", "{body}");
    assert!(
        body["message"].as_str().unwrap().contains("being deleted"),
        "{body}"
    );
    let (status, body) = admin
        .post("/volume-snapshots", json!({ "name": "s1", "volume": "v1" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "volume_in_use", "{body}");
    let (status, body) = admin
        .post(
            "/volumes",
            json!({ "name": "copy", "spec": { "pool": "local", "size_bytes": MIB, "format": "qcow2" },
                    "source": { "volume": "v1" } }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "volume_in_use", "{body}");
}

/// 지우기를 낮추기(`zero` → `discard` → `none`)는 루트 `cluster.admin`만 한다. 풀의 `storage.config`만 가진 사용자는
/// 올리기만 한다. 바꾼 값(옛 → 새)은 감사 설명에 남는다.
#[tokio::test]
async fn only_cluster_admins_lower_the_wipe_policy() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    let (status, role) = admin
        .post(
            "/access-roles",
            json!({ "name": "storage", "privileges": ["storage.config"] }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{role}");
    let (status, user) = admin
        .post(
            "/users",
            json!({ "name": "st", "password": "password-1", "role": "viewer" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{user}");
    let (status, grant) = admin
        .post(
            "/grants",
            json!({
                "principal": { "type": "user", "id": user["id"] },
                "role": { "type": "custom", "id": role["id"] },
                "target": { "type": "root" },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{grant}");
    let st = env.login("st", "password-1").await;

    let (status, body) = set_wipe(&st, "discard").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = set_wipe(&st, "zero").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for lower in ["discard", "none"] {
        let (status, body) = set_wipe(&st, lower).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{lower}: {body}");
    }
    let (_, pool) = admin.get("/storage-pools/local").await;
    assert_eq!(pool["spec"]["wipe_on_delete"], "zero", "{pool}");
    let (status, body) = set_wipe(&admin, "none").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    audited(&admin, &["wipe_on_delete discard -> zero"]).await;
    audited(&admin, &["wipe_on_delete zero -> none"]).await;
}
