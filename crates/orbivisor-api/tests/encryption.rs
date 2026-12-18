//! 계획 103-3: 암호화 VM·볼륨의 생애 — 만들기(기본 공급자·공급자 없음 400·기능 게이트), 암호화 VM의 디스크는 암호화만,
//! KEK 없는 노드 거르기, 보기에서 감싼 DEK 빼기. Mock 하이퍼바이저와 가짜 저장소(FakeStorage)로 돈다.

mod common;

use std::sync::Arc;

use common::{Client, Env, FakeStorage, vm_request};
use orbivisor_types::disk_key::{Dek, Purpose};
use orbivisor_types::node::DISK_ENCRYPTION;
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec, VolumeSpec};
use orbivisor_types::vm::VmSpec;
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

/// builtin 공급자 `name`을 만들고 그 KEK id를 돌려준다.
async fn provider(admin: &Client, name: &str) -> String {
    let (status, body) = admin
        .post(
            "/key-providers",
            json!({ "name": name, "kind": { "builtin": {} } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["provider"]["spec"]["kek_id"]
        .as_str()
        .unwrap()
        .to_string()
}

/// 볼륨을 만들고 Task가 끝날 때까지 기다린다.
async fn volume(admin: &Client, name: &str, encryption: Option<Value>) -> Value {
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
    let (_, v) = admin.get(&format!("/volumes/{name}")).await;
    v
}

fn disk_vm(name: &str, volume: &str, encryption: Option<Value>) -> Value {
    let mut body = vm_request(name);
    body["spec"]["disks"] = json!([{ "volume": volume, "bus": "virtio-blk" }]);
    if let Some(e) = encryption {
        body["spec"]["encryption"] = e;
    }
    body
}

#[tokio::test]
async fn encrypted_volume_gets_its_own_wrapped_key_from_the_default_provider() {
    let (env, storage) = setup().await;
    let admin = env.admin().await;
    // 공급자가 없으면 400 — 평문으로 만들지 않는다.
    let (status, body) = admin
        .post(
            "/volumes",
            json!({ "name": "d0", "spec": { "pool": "local", "size_bytes": MIB, "format": "qcow2",
                    "encryption": {} } }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "no_key_provider", "{body}");

    let kek_id = provider(&admin, "main").await;
    let v = volume(&admin, "d1", Some(json!({}))).await;
    // 보기는 공급자·KEK id만 보인다.
    assert_eq!(
        v["spec"]["encryption"],
        json!({ "provider": "main", "kek_id": kek_id }),
        "{v}"
    );
    // Raft 기록의 감싼 DEK를 이 노드의 KEK로 풀면 저장소가 받은 문구다.
    let stored = env
        .cluster
        .get_by_name::<VolumeSpec>("d1")
        .unwrap()
        .unwrap();
    let enc = stored.spec.encryption.clone().unwrap();
    let dek: Dek = env
        .state
        .keys
        .get(&kek_id)
        .unwrap()
        .unwrap(&enc, stored.id, Purpose::Disk)
        .unwrap();
    assert_eq!(
        storage.key(stored.id).as_deref(),
        Some(dek.passphrase().as_str())
    );
    // 이름으로 고른 공급자, 없는 공급자는 400, 서버가 정하는 칸은 받지 않는다.
    volume(&admin, "d2", Some(json!({ "provider": "main" }))).await;
    for (name, e) in [
        ("d3", json!({ "provider": "nope" })),
        ("d4", json!({ "provider": "main", "kek_id": "kek-x" })),
    ] {
        let (status, body) = admin
            .post(
                "/volumes",
                json!({ "name": name, "spec": { "pool": "local", "size_bytes": MIB,
                        "format": "qcow2", "encryption": e } }),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}: {body}");
    }
    // 평문 볼륨은 그대로 평문이다.
    let plain = volume(&admin, "p1", None).await;
    assert!(plain["spec"].get("encryption").is_none(), "{plain}");
    let id = env
        .cluster
        .get_by_name::<VolumeSpec>("p1")
        .unwrap()
        .unwrap()
        .id;
    assert_eq!(storage.key(id), None);
}

#[tokio::test]
async fn encrypted_creation_waits_for_every_node_to_know_disk_encryption() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    provider(&admin, "main").await;
    env.without_feature(DISK_ENCRYPTION).await;
    let (status, body) = admin
        .post(
            "/volumes",
            json!({ "name": "d1", "spec": { "pool": "local", "size_bytes": MIB, "format": "qcow2",
                    "encryption": {} } }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading", "{body}");
}

#[tokio::test]
async fn encrypted_vm_takes_only_encrypted_disks_and_keeps_its_key_on_update() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    let kek_id = provider(&admin, "main").await;
    volume(&admin, "plain", None).await;
    volume(&admin, "secret", Some(json!({}))).await;

    let (status, body) = admin
        .post("/vms", disk_vm("v1", "plain", Some(json!({}))))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "disk_not_encrypted", "{body}");

    let (status, vm) = admin
        .post("/vms", disk_vm("v1", "secret", Some(json!({}))))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    assert_eq!(
        vm["spec"]["encryption"],
        json!({ "provider": "main", "kek_id": kek_id }),
        "{vm}"
    );
    let stored = env.cluster.get_by_name::<VmSpec>("v1").unwrap().unwrap();
    let enc = stored.spec.encryption.clone().unwrap();
    // vTPM DEK는 VM id·용도 tpm으로 감쌌다.
    env.state
        .keys
        .get(&kek_id)
        .unwrap()
        .unwrap(&enc, stored.id, Purpose::Tpm)
        .unwrap();

    // 고치기 본문은 암호화를 빼거나 바꾸지 못한다(보기에서 받은 본문을 그대로 되보내도 같다).
    let (_, got) = admin.get("/vms/v1").await;
    let mut spec = got["spec"].clone();
    spec.as_object_mut().unwrap().remove("encryption");
    let (status, body) = admin.put("/vms/v1", json!({ "spec": spec }), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let after = env.cluster.get_by_name::<VmSpec>("v1").unwrap().unwrap();
    assert_eq!(after.spec.encryption, Some(enc.clone()));
    // 암호화 VM에 평문 디스크를 붙일 수 없다.
    let (status, body) = admin
        .post("/vms/v1/disks", json!({ "volume": "plain" }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "disk_not_encrypted", "{body}");

    // 평문 VM에는 암호화 볼륨도 붙는다(볼륨 단위 암호화).
    let (status, body) = admin.post("/vms", disk_vm("v2", "plain", None)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(body["spec"].get("encryption").is_none(), "{body}");
}

#[tokio::test]
async fn nodes_without_the_key_encryption_key_are_not_chosen() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    provider(&admin, "main").await;
    volume(&admin, "secret", Some(json!({}))).await;
    // 노드가 아직 KEK를 알리지 않았다(`status.crypto` 없음): 켜진 채 만들기는 노드를 고르지 못한다.
    let mut body = disk_vm("v1", "secret", Some(json!({})));
    body["spec"]["power"] = json!("running");
    let (status, err) = admin.post("/vms", body.clone()).await;
    assert_ne!(status, StatusCode::CREATED, "{err}");
    assert!(
        err.to_string().contains("key encryption key"),
        "the reason names the missing key: {err}"
    );
    // 노드 키 맞추기가 `crypto.ready_keks`를 쓰면 고른다.
    orbivisor_api::key_ring::sync_once(&env.state).await;
    let (status, vm) = admin.post("/vms", body).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    assert_eq!(vm["spec"]["node"], json!(env.node.to_string()), "{vm}");
}

/// VM `name`의 디스크 볼륨 이름들
fn disk_names(env: &Env, name: &str) -> Vec<String> {
    let vm = env.cluster.get_by_name::<VmSpec>(name).unwrap().unwrap();
    vm.spec.disks.iter().map(|d| d.volume.clone()).collect()
}

#[tokio::test]
async fn encrypt_and_decrypt_move_the_disks_of_a_stopped_vm() {
    let (env, storage) = setup().await;
    storage.enable_sources();
    let admin = env.admin().await;
    let kek_id = provider(&admin, "main").await;
    volume(&admin, "d", None).await;
    let (status, body) = admin.post("/vms", disk_vm("v", "d", None)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // 풀기는 암호화 VM에만
    let (status, body) = admin.post("/vms/v/decrypt", Value::Null).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "vm_not_encrypted", "{body}");

    let (status, task) = admin.post("/vms/v/encrypt", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    // 디스크는 새 암호화 볼륨으로 바뀌고 옛 볼륨은 지워졌다. VM에는 vTPM DEK가 있다.
    let disks = disk_names(&env, "v");
    assert_eq!(disks, ["d-enc"], "{disks:?}");
    let new = env
        .cluster
        .get_by_name::<VolumeSpec>("d-enc")
        .unwrap()
        .unwrap();
    assert_eq!(new.spec.encryption.as_ref().unwrap().kek_id, kek_id);
    assert!(storage.key(new.id).is_some());
    assert!(
        storage.nbd_writes().len() == 1,
        "{:?}",
        storage.nbd_writes()
    );
    assert!(
        env.cluster
            .get_by_name::<VolumeSpec>("d")
            .unwrap()
            .is_none()
    );
    let vm = env.cluster.get_by_name::<VmSpec>("v").unwrap().unwrap();
    assert!(vm.spec.encryption.is_some());
    let (status, body) = admin.post("/vms/v/encrypt", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "vm_encrypted", "{body}");

    // 스냅샷이 있으면 바꾸지 않는다.
    let (status, task) = admin
        .post("/vms/v/snapshots", json!({ "name": "s1" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await;
    let (status, body) = admin.post("/vms/v/decrypt", Value::Null).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "vm_has_snapshots", "{body}");
    let (status, task) = admin.delete("/vms/v/snapshots/s1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await;

    let (status, task) = admin.post("/vms/v/decrypt", Value::Null).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    let disks = disk_names(&env, "v");
    assert_eq!(disks, ["d-enc-plain"], "{disks:?}");
    let plain = env
        .cluster
        .get_by_name::<VolumeSpec>("d-enc-plain")
        .unwrap()
        .unwrap();
    assert!(plain.spec.encryption.is_none());
    let vm = env.cluster.get_by_name::<VmSpec>("v").unwrap().unwrap();
    assert!(vm.spec.encryption.is_none());
}

#[tokio::test]
async fn encrypt_needs_a_stopped_vm_and_a_key_provider() {
    let (env, storage) = setup().await;
    storage.enable_sources();
    let admin = env.admin().await;
    volume(&admin, "d", None).await;
    admin.post("/vms", disk_vm("v", "d", None)).await;
    let (status, body) = admin.post("/vms/v/encrypt", json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "no_key_provider", "{body}");
    provider(&admin, "main").await;
    let viewer = env.user("op", "viewer").await;
    let (status, body) = viewer.post("/vms/v/encrypt", json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    env.without_feature(DISK_ENCRYPTION).await;
    let (status, body) = admin.post("/vms/v/encrypt", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading", "{body}");
}

/// 103-5 실험실 고침: TPM 상태가 있는 VM은 암호화·풀기가 그 상태를 새 키로 바꿔 쓰고(드라이버 `convert_tpm_state`) 새 해시를
/// `tpm_sha256`에, 이 노드를 `tpm_node`에 쓰고 사본(옛 키)을 비운다. 풀기도 거절하지 않는다.
#[tokio::test]
async fn encrypt_and_decrypt_convert_the_vtpm_state() {
    use orbivisor_driver::{MockHypervisor, tpm_state_path};
    use orbivisor_peer::sha256_hex;

    let (env, storage) = setup().await;
    storage.enable_sources();
    let state = env.dir.path().join("state");
    env.hv.set_tpm_state_dir(state.clone());
    let admin = env.admin().await;
    provider(&admin, "main").await;
    volume(&admin, "d", None).await;
    let mut req = disk_vm("v", "d", None);
    req["spec"]["firmware"] = json!("uefi");
    req["spec"]["tpm"] = json!(true);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id: uuid::Uuid = body["id"].as_str().unwrap().parse().unwrap();
    let path = tpm_state_path(&state, id);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"plain tpm").unwrap();
    let mut vm = env.cluster.get::<VmSpec>(id).unwrap().unwrap();
    vm.status.tpm_sha256 = Some(sha256_hex(b"plain tpm"));
    vm.status.tpm_node = Some(env.node);
    vm.status.firmware_copies = vec![uuid::Uuid::now_v7()];
    env.cluster
        .update_status::<VmSpec>(id, &vm.status)
        .await
        .unwrap();

    let (status, task) = admin.post("/vms/v/encrypt", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert_eq!(env.hv.tpm_conversions(), [(id, false, true)]);
    let enc = MockHypervisor::converted_tpm(id, true);
    assert_eq!(std::fs::read(&path).unwrap(), enc);
    let vm = env.cluster.get::<VmSpec>(id).unwrap().unwrap();
    assert!(vm.spec.encryption.is_some());
    assert_eq!(vm.status.tpm_sha256, Some(sha256_hex(&enc)));
    assert_eq!(vm.status.tpm_node, Some(env.node));
    assert!(vm.status.firmware_copies.is_empty());

    let (status, task) = admin.post("/vms/v/decrypt", Value::Null).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert_eq!(
        env.hv.tpm_conversions(),
        [(id, false, true), (id, true, false)]
    );
    let plain = MockHypervisor::converted_tpm(id, false);
    let vm = env.cluster.get::<VmSpec>(id).unwrap().unwrap();
    assert!(vm.spec.encryption.is_none());
    assert_eq!(vm.status.tpm_sha256, Some(sha256_hex(&plain)));
}

/// TPM 상태가 없으면(한 번도 켜지 않음) 바꿀 것이 없다.
#[tokio::test]
async fn a_vm_without_vtpm_state_converts_nothing() {
    let (env, storage) = setup().await;
    storage.enable_sources();
    let admin = env.admin().await;
    provider(&admin, "main").await;
    volume(&admin, "d", None).await;
    let mut req = disk_vm("v", "d", None);
    req["spec"]["firmware"] = json!("uefi");
    req["spec"]["tpm"] = json!(true);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, task) = admin.post("/vms/v/encrypt", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert!(env.hv.tpm_conversions().is_empty());
    let vm = env.cluster.get_by_name::<VmSpec>("v").unwrap().unwrap();
    assert!(vm.status.tpm_sha256.is_none());
}
