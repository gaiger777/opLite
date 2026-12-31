//! 계획 121: 디스크 옮기기(`POST /volumes/{key}/move`·`/-preview`, Task 취소)와 공유 디스크(`shared` 볼륨, 여러 VM이 붙이기).
//! Mock 하이퍼바이저와 가짜 저장소(FakeStorage)로 돈다.

mod common;

use std::sync::Arc;

use common::{Client, Env, FakeStorage, vm_request};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec, Volume, VolumePhase, VolumeSpec};
use orbivisor_types::task::{TaskOp, TaskSpec};
use orbivisor_types::vm::VmSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

const MIB: u64 = 1 << 20;

/// dir 풀 `local`·`other`(이 노드)·`nas`(공유 표시 dir), Task 실행기가 가짜 저장소를 쓰는 환경과 Ready 볼륨 `boot`·`data`
/// (qcow2, `local`)·`quorum`(raw, `nas`)
async fn setup() -> (Env, Arc<FakeStorage>) {
    let mut env = Env::start().await;
    for (pool, shared) in [("local", false), ("other", false), ("nas", true)] {
        let p = Resource::new(
            pool,
            StoragePoolSpec {
                backend: PoolBackend::Dir {
                    path: env.dir.path().join(pool),
                },
                nodes: vec![],
                shared,
                backups: false,
                folder: None,
                backup_lock_days: None,
                wipe_on_delete: Default::default(),
            },
        );
        env.cluster.create(&p).await.unwrap();
        env.pool_ready(pool).await;
    }
    let storage = Arc::new(FakeStorage::default());
    for (name, pool, format) in [
        ("boot", "local", ImageFormat::Qcow2),
        ("data", "local", ImageFormat::Qcow2),
        ("quorum", "nas", ImageFormat::Raw),
    ] {
        let mut volume: Volume = Resource::new(
            name,
            VolumeSpec {
                shared: false,
                encryption: None,
                pool: pool.into(),
                size_bytes: MIB,
                format,
                content: Default::default(),
                base: None,
                replica_of: None,
            },
        );
        volume.status.phase = VolumePhase::Ready;
        volume.status.node = Some(env.node);
        env.cluster.create(&volume).await.unwrap();
        storage.set_size(volume.id, MIB);
    }
    env.stop_runner().await;
    env.start_runner_with(storage.clone()).await;
    (env, storage)
}

fn volume(env: &Env, name: &str) -> Volume {
    env.cluster
        .get_by_name::<VolumeSpec>(name)
        .unwrap()
        .unwrap()
}

fn succeeded(task: &Value) {
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
}

fn code(body: &Value) -> &str {
    body["code"].as_str().unwrap_or_default()
}

/// 디스크 `disks`(볼륨 이름)를 가진 VM `name`을 만든다(켜지 않는다).
async fn vm(admin: &Client, name: &str, disks: &[&str]) -> Uuid {
    let mut req = vm_request(name);
    req["spec"]["disks"] = json!(
        disks
            .iter()
            .map(|d| json!({ "volume": d, "bus": "virtio-blk" }))
            .collect::<Vec<_>>()
    );
    let (status, vm) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    vm["id"].as_str().unwrap().parse().unwrap()
}

/// 미리보기는 옮기기와 같은 판단이다: 꺼진 VM의 디스크는 오프라인, 같은 풀·없는 풀은 막는다.
#[tokio::test]
async fn preview_shows_the_plan_and_its_problems() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    vm(&admin, "web", &["boot"]).await;
    let (status, plan) = admin
        .post("/volumes/boot/move/-preview", json!({ "pool": "other" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["mode"], "offline");
    assert_eq!(plan["vm"], "web");
    assert_eq!(plan["from_pool"], "local");
    assert_eq!(plan["to_pool"], "other");
    assert_eq!(plan["to_format"], "qcow2");
    assert_eq!(plan["node"], env.node.to_string());
    assert_eq!(plan["problems"], json!([]));
    // 같은 풀은 문제 줄, 옮기기는 그 코드로 거절한다.
    let (status, plan) = admin
        .post("/volumes/boot/move/-preview", json!({ "pool": "local" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["problems"].as_array().unwrap().len(), 1, "{plan}");
    let (status, body) = admin
        .post("/volumes/boot/move", json!({ "pool": "local" }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = admin
        .post("/volumes/boot/move/-preview", json!({ "pool": "nope" }))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// 꺼진 VM의 디스크는 복사해 옮긴다: 볼륨 id·이름은 그대로, 풀이 바뀌고 원본 파일은 지운다.
#[tokio::test]
async fn a_stopped_disk_is_copied_to_the_new_pool() {
    let (env, storage) = setup().await;
    let admin = env.admin().await;
    let id = vm(&admin, "web", &["boot"]).await;
    let before = volume(&env, "boot");
    let (status, task) = admin
        .post("/volumes/boot/move", json!({ "pool": "other" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(task["spec"]["op"]["kind"], "volume-move", "{task}");
    assert_eq!(task["spec"]["op"]["pool"], "other", "{task}");
    succeeded(&admin.wait_task(&task).await);
    let after = volume(&env, "boot");
    assert_eq!(after.id, before.id);
    assert_eq!(after.spec.pool, "other");
    assert_eq!(after.spec.format, ImageFormat::Qcow2);
    assert!(storage.calls().contains(&("copy", before.id)));
    assert!(storage.deleted().contains(&before.id));
    let spec = env.cluster.get::<VmSpec>(id).unwrap().unwrap().spec;
    assert_eq!(spec.disks[0].volume, "boot");
    // 붙지 않은 볼륨도 옮긴다.
    let (status, task) = admin
        .post("/volumes/data/move", json!({ "pool": "other" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    succeeded(&admin.wait_task(&task).await);
    assert_eq!(volume(&env, "data").spec.pool, "other");
}

/// 같은 VG의 두 풀은 볼륨 LV의 이름(`opl-{id}`)이 같다 — 사본을 만들 수 없고, 남은 사본을 지우는 정리가 원본을 지운다. 미리보기와
/// 옮기기가 막고, 옛 노드가 받은 Task도 실행기가 저장소를 건드리지 않고 거절한다. 다른 VG로는 옮긴다.
#[tokio::test]
async fn a_disk_does_not_move_inside_one_volume_group() {
    let (env, storage) = setup().await;
    let admin = env.admin().await;
    for (pool, vg, thinpool) in [
        ("thin-a", "vg0", "t1"),
        ("thin-b", "vg0", "t2"),
        ("thin-c", "vg1", "t1"),
    ] {
        let p = Resource::new(
            pool,
            StoragePoolSpec {
                backend: PoolBackend::LvmThin {
                    vg: vg.into(),
                    thinpool: thinpool.into(),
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
        env.pool_ready(pool).await;
    }
    let mut data = volume(&env, "data");
    data.spec.pool = "thin-a".into();
    data.spec.format = ImageFormat::Raw;
    env.cluster
        .update_spec(data.id, None, data.labels.clone(), &data.spec)
        .await
        .unwrap();
    let to = json!({ "pool": "thin-b" });
    let (status, plan) = admin.post("/volumes/data/move/-preview", to.clone()).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["problems"].as_array().unwrap().len(), 1, "{plan}");
    let (status, body) = admin.post("/volumes/data/move", to).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "same_volume_group");

    let task = Resource::new(
        Uuid::now_v7().to_string(),
        TaskSpec {
            op: TaskOp::VolumeMove {
                pool: "thin-b".into(),
            },
            target: data.id,
            node: env.node,
        },
    );
    env.cluster.create(&task).await.unwrap();
    let done = admin.wait_task(&serde_json::to_value(&task).unwrap()).await;
    assert_eq!(done["status"]["state"], "failed", "{done}");
    assert!(!storage.calls().contains(&("copy", data.id)));
    assert!(!storage.deleted().contains(&data.id));
    assert_eq!(volume(&env, "data").spec.pool, "thin-a");

    let (status, task) = admin
        .post("/volumes/data/move", json!({ "pool": "thin-c" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    succeeded(&admin.wait_task(&task).await);
    assert_eq!(volume(&env, "data").spec.pool, "thin-c");
}

/// 계획 150: 블록 풀은 사본을 extent·LUKS 머리만큼 크게 만든다 — 옮긴 뒤 볼륨 기록은 게스트가 다음 켜기에 보는 실제 크기를
/// 따른다(꺼진 복사·켜진 옮기기 모두). 같은 크기로 다시 옮기면 더 커지지 않는다.
#[tokio::test]
async fn a_moved_volume_records_the_size_of_its_new_copy() {
    let (env, storage) = setup().await;
    let admin = env.admin().await;
    vm(&admin, "web", &["boot", "data"]).await;
    storage.round_copies(4 * MIB);
    let (status, task) = admin
        .post("/volumes/boot/move", json!({ "pool": "other" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    succeeded(&admin.wait_task(&task).await);
    let boot = volume(&env, "boot");
    assert_eq!(boot.spec.pool, "other");
    assert_eq!(boot.spec.size_bytes, 4 * MIB);
    assert_eq!(
        boot.status.disk_bytes, None,
        "the quota permit is used once"
    );
    let (status, task) = admin
        .post("/volumes/boot/move", json!({ "pool": "local" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    succeeded(&admin.wait_task(&task).await);
    assert_eq!(volume(&env, "boot").spec.size_bytes, 4 * MIB);
    // 켜진 옮기기: 새 사본은 `create_volume`이 만든다.
    storage.round_creates(4 * MIB);
    succeeded(&admin.act("web", "start").await);
    let (status, task) = admin
        .post("/volumes/data/move", json!({ "pool": "other" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    succeeded(&admin.wait_task(&task).await);
    let data = volume(&env, "data");
    assert_eq!(data.spec.pool, "other");
    assert_eq!(data.spec.size_bytes, 4 * MIB);
}

/// 켜진 VM의 디스크는 멈추지 않고 옮긴다(드라이버 `move_disk`). 취소하면 원본에 그대로 둔다(`task_cancelled`).
#[tokio::test]
async fn a_running_disk_moves_live_and_can_be_cancelled() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    vm(&admin, "web", &["boot", "data"]).await;
    succeeded(&admin.act("web", "start").await);
    let (status, plan) = admin
        .post("/volumes/data/move/-preview", json!({ "pool": "other" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["mode"], "live", "{plan}");
    let (status, task) = admin
        .post("/volumes/data/move", json!({ "pool": "other" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    succeeded(&admin.wait_task(&task).await);
    assert_eq!(volume(&env, "data").spec.pool, "other");
    let moves = env.hv.disk_moves();
    assert_eq!(moves.len(), 1);
    assert_eq!(moves[0].1, 1);

    // 취소: 복사가 멈춘 사이 취소를 붙이면 Task가 실패하고 볼륨은 원래 풀이다.
    env.hv.hold_next_mirror();
    let (status, task) = admin
        .post("/volumes/boot/move", json!({ "pool": "other" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    env.hv.mirror_held().await;
    let id = task["id"].as_str().unwrap();
    let (status, body) = admin
        .post(&format!("/tasks/{id}/cancel"), Value::Null)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "failed", "{done}");
    assert_eq!(
        done["status"]["failure"]["code"], "task_cancelled",
        "{done}"
    );
    assert_eq!(volume(&env, "boot").spec.pool, "local");
    // 끝난 Task는 취소할 수 없다.
    let (status, body) = admin
        .post(&format!("/tasks/{id}/cancel"), Value::Null)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "not_cancellable");
}

/// 필요한 공간: 켜진 VM의 raw 디스크는 복사가 빈 곳까지 쓰므로 가상 크기다. 꺼진 채면 할당된 크기다(계획 192 검토 H1).
#[tokio::test]
async fn a_live_raw_copy_needs_the_whole_size() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    let mut v = volume(&env, "data");
    v.spec.format = ImageFormat::Raw;
    v.status.allocated_bytes = Some(4096);
    env.cluster
        .update_spec::<VolumeSpec>(v.id, None, v.labels.clone(), &v.spec)
        .await
        .unwrap();
    env.cluster
        .update_status::<VolumeSpec>(v.id, &v.status)
        .await
        .unwrap();
    vm(&admin, "web", &["boot", "data"]).await;
    let need = || async {
        let (status, plan) = admin
            .post("/volumes/data/move/-preview", json!({ "pool": "other" }))
            .await;
        assert_eq!(status, StatusCode::OK, "{plan}");
        plan["need_bytes"].as_u64().unwrap()
    };
    assert_eq!(need().await, 4096);
    succeeded(&admin.act("web", "start").await);
    assert_eq!(need().await, MIB);
}

/// 공유 볼륨: 공유 풀의 raw만, 두 VM이 함께 붙이고 그 VM은 스냅샷을 찍지 않는다. 공유 아닌 볼륨은 여전히 VM 하나다.
#[tokio::test]
async fn shared_volumes_attach_to_several_vms() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    // 노드 로컬 풀의 볼륨은 공유로 바꿀 수 없다.
    let (status, body) = admin
        .put("/volumes/boot/shared", json!({ "shared": true }), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = admin
        .put("/volumes/quorum/shared", json!({ "shared": true }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["shared"], true);
    let a = vm(&admin, "node-a", &["quorum"]).await;
    let b = vm(&admin, "node-b", &["quorum"]).await;
    for id in [a, b] {
        let spec = env.cluster.get::<VmSpec>(id).unwrap().unwrap().spec;
        assert!(spec.disks[0].shared, "{spec:?}");
    }
    // 공유 디스크가 있는 VM은 스냅샷을 찍지 않는다.
    let (status, body) = admin
        .post("/vms/node-a/snapshots", json!({ "name": "s1" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "shared_disk", "{body}");
    // 두 VM이 쓰는 동안은 공유를 끌 수 없다.
    let (status, body) = admin
        .put("/volumes/quorum/shared", json!({ "shared": false }), None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "volume_in_use");
    // 공유 아닌 볼륨은 두 번째 VM에 붙지 않는다.
    vm(&admin, "solo", &["data"]).await;
    let mut req = vm_request("second");
    req["spec"]["disks"] = json!([{ "volume": "data", "bus": "virtio-blk" }]);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "volume_in_use");
    // 두 VM이 함께 켜진다(공유로 켠다).
    succeeded(&admin.act("node-a", "start").await);
    succeeded(&admin.act("node-b", "start").await);
}

/// 보안 검토: 공유 볼륨의 주인은 풀이다. 풀의 `storage.allocate`와 자기 VM의 `vm.disk`만 가진 토큰은 다른 VM이 쓰는 공유
/// 볼륨을 붙이거나 옮기거나 공유를 끄거나 늘리지 못한다(그 VM들의 디스크 권한이 있어야 한다).
#[tokio::test]
async fn a_shared_volume_needs_rights_on_the_vms_using_it() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    let (status, body) = admin
        .put("/volumes/quorum/shared", json!({ "shared": true }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let victim = vm(&admin, "victim", &["quorum"]).await;
    let mine = vm(&admin, "mine", &[]).await;
    let (_, nas) = admin.get("/storage-pools/nas").await;
    let (status, body) = admin
        .post(
            "/tokens",
            json!({ "name": "tenant", "scope": {
                "privileges": ["vm.disk", "vm.config", "storage.allocate", "system.read"],
                "targets": [
                    { "type": "object", "kind": "vm", "id": mine },
                    { "type": "object", "kind": "storage-pool", "id": nas["id"] },
                ],
            } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let tenant = Client {
        base: admin.base.clone(),
        http: reqwest::Client::new(),
        token: Some(body["secret"].as_str().unwrap().to_string()),
    };
    let denied = |status: StatusCode, body: &Value| {
        assert!(
            status == StatusCode::FORBIDDEN || status == StatusCode::NOT_FOUND,
            "{status} {body}"
        );
    };
    let (status, body) = tenant
        .post("/vms/mine/disks", json!({ "volume": "quorum" }))
        .await;
    denied(status, &body);
    let (status, body) = tenant
        .post("/volumes/quorum/move", json!({ "pool": "nas" }))
        .await;
    denied(status, &body);
    let (status, body) = tenant
        .put("/volumes/quorum/shared", json!({ "shared": false }), None)
        .await;
    denied(status, &body);
    let (status, body) = tenant
        .post("/volumes/quorum/resize", json!({ "size_bytes": 4 * MIB }))
        .await;
    denied(status, &body);
    let spec = env.cluster.get::<VmSpec>(mine).unwrap().unwrap().spec;
    assert!(spec.disks.is_empty(), "{spec:?}");
    // 쓰는 VM에도 권한이 있으면 붙인다.
    let (status, body) = admin
        .post(
            "/tokens",
            json!({ "name": "both", "scope": {
                "privileges": ["vm.disk", "vm.config", "storage.allocate", "system.read"],
                "targets": [
                    { "type": "object", "kind": "vm", "id": mine },
                    { "type": "object", "kind": "vm", "id": victim },
                    { "type": "object", "kind": "storage-pool", "id": nas["id"] },
                ],
            } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let both = Client {
        base: admin.base.clone(),
        http: reqwest::Client::new(),
        token: Some(body["secret"].as_str().unwrap().to_string()),
    };
    let (status, body) = both
        .post("/vms/mine/disks", json!({ "volume": "quorum" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// 계획 145: 암호화 볼륨도 옮긴다. 켜진 디스크는 같은 DEK의 문구로 LUKS 머리를 쓴 사본을 만들고 그 문구로 QEMU가 연다. 꺼진
/// 디스크는 복사(드라이버가 볼륨 id의 문구로 암호화해 쓴다). 볼륨 기록의 감싼 DEK는 그대로다.
#[tokio::test]
async fn an_encrypted_volume_moves_with_its_key() {
    let (env, storage) = setup().await;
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
    succeeded(&admin.wait_task(&task).await);
    let before = volume(&env, "secret");
    let key = storage.key(before.id).expect("created with a key");
    storage.forget_file(before.id);
    orbivisor_api::key_ring::sync_once(&env.state).await;
    vm(&admin, "web", &["secret"]).await;
    succeeded(&admin.act("web", "start").await);

    // 켜진 채: 새 사본은 같은 문구로 만들고 QEMU에 그 문구를 넘긴다.
    let (status, plan) = admin
        .post("/volumes/secret/move/-preview", json!({ "pool": "other" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["mode"], "live", "{plan}");
    assert_eq!(plan["problems"], json!([]), "{plan}");
    let (status, task) = admin
        .post("/volumes/secret/move", json!({ "pool": "other" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    succeeded(&admin.wait_task(&task).await);
    assert_eq!(storage.key(before.id).as_deref(), Some(key.as_str()));
    let moves = env.hv.disk_moves();
    let secret = moves[0]
        .2
        .secrets
        .image
        .as_ref()
        .expect("opened with the key");
    assert_eq!(secret.expose(), key);
    let after = volume(&env, "secret");
    assert_eq!(after.id, before.id);
    assert_eq!(after.spec.pool, "other");
    assert_eq!(after.spec.encryption, before.spec.encryption);

    // 꺼진 채: 복사해 되돌린다. 기록은 여전히 같은 감싼 DEK다.
    succeeded(&admin.act("web", "stop").await);
    storage.forget_file(before.id);
    let (status, task) = admin
        .post("/volumes/secret/move", json!({ "pool": "local" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    succeeded(&admin.wait_task(&task).await);
    assert!(storage.calls().contains(&("copy", before.id)));
    let back = volume(&env, "secret");
    assert_eq!(back.spec.pool, "local");
    assert_eq!(back.spec.encryption, before.spec.encryption);
}

/// 계획 145: 암호화 볼륨 옮기기를 모르는 노드가 있으면(옛 실행기는 켜진 디스크의 사본을 평문으로 만든다) 미리보기의 문제 줄,
/// 옮기기는 409 `cluster_upgrading`. 평문 볼륨은 그대로 옮긴다.
#[tokio::test]
async fn encrypted_moves_wait_for_every_node_to_know_them() {
    let (env, _) = setup().await;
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
    succeeded(&admin.wait_task(&task).await);
    env.without_feature(orbivisor_types::node::ENCRYPTED_DISK_MOVE)
        .await;
    let (status, plan) = admin
        .post("/volumes/secret/move/-preview", json!({ "pool": "other" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["problems"][0]["code"], "cluster_upgrading", "{plan}");
    let (status, body) = admin
        .post("/volumes/secret/move", json!({ "pool": "other" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(code(&body), "cluster_upgrading");
    let (status, plan) = admin
        .post("/volumes/data/move/-preview", json!({ "pool": "other" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["problems"], json!([]), "{plan}");
}

/// 공유 바꾸기의 답에도 감싼 DEK가 없다(Q-161) — 바뀐 것이 없을 때도.
#[tokio::test]
async fn changing_sharing_does_not_show_the_wrapped_key() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    let mut v = volume(&env, "quorum");
    v.spec.encryption = Some(
        serde_json::from_value(json!({
            "provider": "main", "kek_id": "k1", "wrapped": "c2VjcmV0", "nonce": "bm9uY2U=",
        }))
        .unwrap(),
    );
    v.spec.shared = true;
    env.cluster
        .update_spec(v.id, None, v.labels.clone(), &v.spec)
        .await
        .unwrap();
    for shared in [true, false] {
        let (status, body) = admin
            .put("/volumes/quorum/shared", json!({ "shared": shared }), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["spec"]["encryption"]["kek_id"], "k1", "{body}");
        let text = body.to_string();
        assert!(
            !text.contains("c2VjcmV0") && !text.contains("bm9uY2U="),
            "{body}"
        );
    }
    assert_eq!(volume(&env, "quorum").spec.encryption, v.spec.encryption);
}
