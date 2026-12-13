//! 키 공급자 API(계획 103-1): builtin 만들기·복구 키 한 번·기능 게이트·권한·기본 하나·KEK 회전(감싼 DEK 다시 감싸기)·복원·
//! 쓰는 볼륨이 있으면 지우기 거절·보기/watch/이력에서 비밀 빼기.

mod common;

use std::sync::Arc;

use common::{Env, FakeStorage};
use orbivisor_store::crypto::MasterKey;
use orbivisor_types::disk_key::{Dek, Kek, Purpose};
use orbivisor_types::node::DISK_ENCRYPTION;
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::VolumeSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};

async fn start() -> Env {
    let mut env = Env::start().await;
    env.stop_runner().await;
    env.start_runner_with(Arc::new(FakeStorage::default()))
        .await;
    env
}

fn builtin(name: &str) -> Value {
    json!({ "name": name, "kind": { "builtin": {} } })
}

#[tokio::test]
async fn create_returns_the_recovery_key_once_and_writes_the_kek_locally() {
    let env = start().await;
    let admin = env.admin().await;
    let (status, body) = admin.post("/key-providers", builtin("main")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let recovery = body["recovery_key"].as_str().unwrap().to_string();
    assert!(recovery.starts_with("OPK1-"), "{body}");
    let kek_id = body["provider"]["spec"]["kek_id"]
        .as_str()
        .unwrap()
        .to_string();
    // 첫 공급자는 기본이다.
    assert_eq!(body["provider"]["spec"]["default"], true, "{body}");
    // 복구 키는 KEK 그 자체다 — 이 노드 키 디렉터리에 그 KEK가 있다(Raft에는 없음).
    let kek = Kek::from_bytes(*MasterKey::from_recovery_key(&recovery).unwrap().as_bytes());
    assert_eq!(kek.id(), kek_id);
    assert_eq!(env.state.keys.get(&kek_id), Some(kek.clone()));
    assert!(env.dir.path().join(format!("keys/{kek_id}.key")).is_file());

    // 보기·목록·이력에는 복구 키도 KEK도 없다.
    let hex: String = kek.as_bytes().iter().map(|b| format!("{b:02x}")).collect();
    for path in [
        "/key-providers",
        "/key-providers/main",
        "/history/key-provider/main",
    ] {
        let (status, v) = admin.get(path).await;
        assert_eq!(status, StatusCode::OK, "{path}: {v}");
        let text = v.to_string();
        assert!(
            path.starts_with("/history") || text.contains(&kek_id),
            "{path}: {text}"
        );
        assert!(
            !text.contains(&recovery) && !text.contains(&hex),
            "{path}: {text}"
        );
    }
    let (_, list) = admin.get("/key-providers").await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1, "{list}");

    // 노드 키 맞추기가 상태 `crypto.ready_keks`를 쓴다.
    orbivisor_api::key_ring::sync_once(&env.state).await;
    let (_, node) = admin.get(&format!("/nodes/{}", env.node)).await;
    assert_eq!(
        node["status"]["crypto"]["ready_keks"],
        json!([kek_id]),
        "{node}"
    );
}

#[tokio::test]
async fn kmip_waits_for_103_4_and_names_are_checked() {
    let env = start().await;
    let admin = env.admin().await;
    let (status, body) = admin
        .post(
            "/key-providers",
            json!({ "name": "kms", "kind": { "kmip": { "addresses": ["kms:5696"], "ca_pem": "C",
                    "client_cert_pem": "P", "client_key": "K" } } }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["message"].as_str().unwrap().contains("103-4"),
        "{body}"
    );
    let (status, _) = admin.post("/key-providers", builtin("Bad_Name")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn mixed_versions_and_non_admins_are_refused() {
    let env = start().await;
    let viewer = env.user("v", "viewer").await;
    let (status, body) = viewer.post("/key-providers", builtin("main")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    // 읽기는 cluster.read면 된다.
    let (status, body) = viewer.get("/key-providers").await;
    assert_eq!(status, StatusCode::OK, "{body}");

    env.without_feature(DISK_ENCRYPTION).await;
    let admin = env.admin().await;
    let (status, body) = admin.post("/key-providers", builtin("main")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading", "{body}");
}

#[tokio::test]
async fn exactly_one_default() {
    let env = start().await;
    let admin = env.admin().await;
    admin.post("/key-providers", builtin("a")).await;
    let (status, b) = admin.post("/key-providers", builtin("b")).await;
    assert_eq!(status, StatusCode::CREATED, "{b}");
    assert_eq!(b["provider"]["spec"]["default"], Value::Null, "{b}");
    let default = |list: &Value| -> Vec<String> {
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["spec"]["default"] == true)
            .map(|p| p["name"].as_str().unwrap().to_string())
            .collect()
    };
    let (status, body) = admin
        .put("/key-providers/b", json!({ "default": true }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, list) = admin.get("/key-providers").await;
    assert_eq!(default(&list), vec!["b"], "{list}");
    // 기본을 거짓으로 할 수는 없다 — 다른 것을 기본으로.
    let (status, body) = admin
        .put("/key-providers/b", json!({ "default": false }), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    // 기본은 다른 공급자가 있는 동안 지우지 못한다.
    let (status, body) = admin.delete("/key-providers/b").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "key_provider_default", "{body}");
    let (status, body) = admin.delete("/key-providers/a").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = admin.delete("/key-providers/b").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// 암호화 볼륨 기록을 Raft에 바로 둔다(볼륨 만들기 길은 103-3).
async fn encrypted_volume(
    env: &Env,
    provider: &str,
    kek_id: &str,
    dek: &Dek,
) -> Resource<VolumeSpec, orbivisor_types::storage::VolumeStatus> {
    let kek = env.state.keys.get(kek_id).unwrap();
    let mut v: Resource<VolumeSpec, _> = Resource::new(
        "secret-disk",
        VolumeSpec {
            pool: "local".into(),
            size_bytes: 1 << 20,
            format: ImageFormat::Qcow2,
            content: Default::default(),
            base: None,
            encryption: None,
        },
    );
    v.spec.encryption = Some(kek.wrap(provider, dek, v.id, Purpose::Disk));
    v.revision = env.cluster.create(&v).await.unwrap();
    v
}

#[tokio::test]
async fn rotate_rewraps_volume_keys_and_delete_waits_for_users() {
    let env = start().await;
    let admin = env.admin().await;
    let (_, created) = admin.post("/key-providers", builtin("main")).await;
    let old_id = created["provider"]["spec"]["kek_id"]
        .as_str()
        .unwrap()
        .to_string();
    let dek = Dek::generate();
    let vol = encrypted_volume(&env, "main", &old_id, &dek).await;
    let wrapped = vol.spec.encryption.as_ref().unwrap().wrapped.clone();

    // 볼륨 보기·이력에는 감싼 DEK가 없다(공급자·KEK id만).
    let (_, view) = admin.get("/volumes/secret-disk").await;
    assert_eq!(
        view["spec"]["encryption"],
        json!({ "provider": "main", "kek_id": old_id }),
        "{view}"
    );
    let (_, list) = admin.get("/volumes").await;
    assert!(!list.to_string().contains(&wrapped), "{list}");

    // 쓰는 볼륨이 있으면 지우지 못한다.
    let (status, body) = admin.delete("/key-providers/main").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "key_provider_in_use", "{body}");
    assert_eq!(
        body["details"]["users"],
        json!(["volume/secret-disk"]),
        "{body}"
    );

    let (status, rotated) = admin.post("/key-providers/main/rotate", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{rotated}");
    assert_eq!(rotated["rewrapped"], 1, "{rotated}");
    let new_id = rotated["provider"]["spec"]["kek_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(new_id, old_id);
    let new_recovery = rotated["recovery_key"].as_str().unwrap();
    assert_ne!(new_recovery, created["recovery_key"].as_str().unwrap());
    // 볼륨의 DEK는 새 KEK로 감싸였고 같은 DEK로 풀린다. 옛 키 파일은 남는다.
    let stored = env
        .cluster
        .get::<VolumeSpec>(vol.id)
        .unwrap()
        .unwrap()
        .spec
        .encryption
        .unwrap();
    assert_eq!(stored.kek_id, new_id);
    let new_kek = env.state.keys.get(&new_id).unwrap();
    assert_eq!(new_kek.unwrap(&stored, vol.id, Purpose::Disk).unwrap(), dek);
    assert!(env.state.keys.get(&old_id).is_some());
    let (_, history) = admin.get(&format!("/history/volume/{}", vol.id)).await;
    assert!(!history.to_string().contains(&stored.wrapped), "{history}");

    // 복원: 지금 KEK의 복구 키만 받는다.
    let (status, body) = admin
        .post(
            "/key-providers/restore",
            json!({ "name": "main", "recovery_key": created["recovery_key"] }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "recovery_key_mismatch", "{body}");
    let (status, body) = admin
        .post(
            "/key-providers/restore",
            json!({ "name": "main", "recovery_key": "OPK1-AAAA" }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test]
async fn restore_rewrites_a_lost_key_file() {
    let env = start().await;
    let admin = env.admin().await;
    let (_, created) = admin.post("/key-providers", builtin("main")).await;
    let kek_id = created["provider"]["spec"]["kek_id"]
        .as_str()
        .unwrap()
        .to_string();
    // 노드를 다시 설치한 것처럼: 키 디렉터리를 비우고 새 고리로 다시 읽는다.
    let dir = env.dir.path().join("keys");
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(orbivisor_api::KeyRing::open(&dir).get(&kek_id).is_none());
    let (status, body) = admin
        .post(
            "/key-providers/restore",
            json!({ "name": "main", "recovery_key": created["recovery_key"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["kek_id"], kek_id.as_str(), "{body}");
    assert_eq!(
        orbivisor_api::KeyRing::open(&dir)
            .get(&kek_id)
            .map(|k| k.id()),
        Some(kek_id)
    );
}
