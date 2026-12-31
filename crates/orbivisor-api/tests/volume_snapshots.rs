//! 계획 88-3: 볼륨 스냅샷(`/volume-snapshots`)과 출처 있는 볼륨 만들기(`POST /volumes {source}`). Mock 하이퍼바이저와
//! 가짜 저장소(FakeStorage)로 돈다.

mod common;

use std::sync::Arc;

use common::{Client, Env, FakeStorage, vm_request};
use orbivisor_types::node::{NodeSpec, VOLUME_SNAPSHOTS};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::{
    PoolBackend, StoragePoolSpec, Volume, VolumePhase, VolumeSnapshotSpec, VolumeSpec,
    volume_snapshot_tag,
};
use orbivisor_types::vm::VmSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

const MIB: u64 = 1 << 20;

/// dir 풀 `local`·`other`(이 노드), Task 실행기가 가짜 저장소를 쓰는 환경과 Ready 볼륨 `pv-a`·`pv-b`(qcow2, `local`, 1 MiB)·
/// `raw-a`(raw, `local`)·`far`(qcow2, `other`)
async fn setup() -> (Env, Arc<FakeStorage>) {
    let mut env = Env::start().await;
    let storage = Arc::new(FakeStorage::default());
    for pool in ["local", "other"] {
        let p = Resource::new(
            pool,
            StoragePoolSpec {
                backend: PoolBackend::Dir {
                    path: env.dir.path().join(pool),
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
    for (name, pool, format) in [
        ("pv-a", "local", ImageFormat::Qcow2),
        ("pv-b", "local", ImageFormat::Qcow2),
        ("raw-a", "local", ImageFormat::Raw),
        ("far", "other", ImageFormat::Qcow2),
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
        storage.place(volume.id, MIB);
    }
    env.stop_runner().await;
    env.start_runner_with(storage.clone()).await;
    (env, storage)
}

fn volume_id(env: &Env, name: &str) -> Uuid {
    env.cluster
        .get_by_name::<VolumeSpec>(name)
        .unwrap()
        .unwrap()
        .id
}

fn succeeded(task: &Value) {
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
}

/// 스냅샷을 찍고 Task가 끝나기를 기다린다(성공해야 한다). 스냅샷 id를 돌려준다.
async fn snapshot(client: &Client, name: &str, volume: &str) -> Uuid {
    let (status, task) = client
        .post(
            "/volume-snapshots",
            json!({ "name": name, "volume": volume }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    succeeded(&client.wait_task(&task).await);
    task["spec"]["target"].as_str().unwrap().parse().unwrap()
}

fn code(body: &Value) -> &str {
    body["code"].as_str().unwrap_or_default()
}

/// 만들기·목록·하나 읽기·지우기: 태그 `vs-<id>`가 볼륨에 찍히고 지우면 빠진다. 크기·시각이 적힌다.
#[tokio::test]
async fn a_volume_snapshot_is_taken_listed_and_deleted() {
    let (env, storage) = setup().await;
    let admin = env.admin().await;
    let pv = volume_id(&env, "pv-a");
    let id = snapshot(&admin, "snap-1", "pv-a").await;
    assert_eq!(storage.tags(pv), vec![volume_snapshot_tag(id)]);
    let (status, got) = admin.get("/volume-snapshots/snap-1").await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["spec"]["volume"], pv.to_string());
    assert_eq!(got["status"]["state"], "ready");
    assert_eq!(got["status"]["size_bytes"], MIB);
    assert!(got["status"]["created_at"].as_u64().unwrap() > 0);
    let (status, list) = admin.get("/volume-snapshots").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    // 같은 이름은 409, VM 스냅샷 목록에는 나오지 않는다.
    let (status, body) = admin
        .post(
            "/volume-snapshots",
            json!({ "name": "snap-1", "volume": "pv-b" }),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "name_taken"),
        "{body}"
    );
    let (status, vm_snaps) = admin.get("/snapshots").await;
    assert_eq!(status, StatusCode::OK, "{vm_snaps}");
    assert!(vm_snaps["items"].as_array().unwrap().is_empty());

    let (status, task) = admin.delete("/volume-snapshots/snap-1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    succeeded(&admin.wait_task(&task).await);
    assert!(storage.tags(pv).is_empty());
    assert!(
        env.cluster
            .get_by_name::<VolumeSnapshotSpec>("snap-1")
            .unwrap()
            .is_none()
    );
}

/// 스냅샷에서·볼륨에서 새 볼륨: 같은 풀의 전체 복사(태그 — 스냅샷이면 그 태그, 꺼진 볼륨이면 없음), 크기를 더 주면
/// 늘린다. 작으면 400, 다른 풀이면 400. 스냅샷이 남은 볼륨은 지울 수 없다(409 `volume_has_snapshots`).
#[tokio::test]
async fn volumes_are_made_from_a_snapshot_or_a_volume() {
    let (env, storage) = setup().await;
    let admin = env.admin().await;
    let pv = volume_id(&env, "pv-a");
    let snap = snapshot(&admin, "snap-1", "pv-a").await;
    let create = |name: &str, size: u64, source: Value, pool: &str| {
        json!({
            "name": name,
            "spec": { "pool": pool, "size_bytes": size, "format": "qcow2" },
            "source": source,
        })
    };

    let (status, task) = admin
        .post(
            "/volumes",
            create("pvc-2", 2 * MIB, json!({ "snapshot": "snap-1" }), "local"),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(task["spec"]["op"]["kind"], "volume-copy");
    succeeded(&admin.wait_task(&task).await);
    let copy = env
        .cluster
        .get_by_name::<VolumeSpec>("pvc-2")
        .unwrap()
        .unwrap();
    assert_eq!(copy.status.phase, VolumePhase::Ready);
    assert_eq!(copy.spec.size_bytes, 2 * MIB, "grown to the asked size");
    assert_eq!(
        storage.copy_sources(),
        vec![(copy.id, pv, Some(volume_snapshot_tag(snap)), false)]
    );
    assert_eq!(copy.spec.base, None, "a full copy, not a linked clone");

    let (status, task) = admin
        .post(
            "/volumes",
            create("pvc-3", MIB, json!({ "volume": "pv-a" }), "local"),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    succeeded(&admin.wait_task(&task).await);
    let third = volume_id(&env, "pvc-3");
    assert_eq!(storage.copy_sources()[1], (third, pv, None, false));

    for (body, want) in [
        (
            create("small", MIB / 2, json!({ "snapshot": "snap-1" }), "local"),
            "size_bytes must be at least",
        ),
        (
            create("elsewhere", MIB, json!({ "volume": "pv-a" }), "other"),
            "same pool",
        ),
    ] {
        let (status, err) = admin.post("/volumes", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
        assert!(err["message"].as_str().unwrap().contains(want), "{err}");
    }
    let (status, err) = admin
        .post(
            "/volumes",
            create("ghost", MIB, json!({ "snapshot": "nope" }), "local"),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{err}");

    let (status, err) = admin.delete("/volumes/pv-a").await;
    assert_eq!(
        (status, code(&err)),
        (StatusCode::CONFLICT, "volume_has_snapshots"),
        "{err}"
    );
    assert!(err["message"].as_str().unwrap().contains("snap-1"), "{err}");
    // 새 볼륨은 출처와 묶이지 않는다: 스냅샷을 지우면 출처를 지울 수 있다.
    let (_, task) = admin.delete("/volume-snapshots/snap-1").await;
    succeeded(&admin.wait_task(&task).await);
    let (status, task) = admin.delete("/volumes/pv-a").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    succeeded(&admin.wait_task(&task).await);
    assert!(
        env.cluster
            .get_by_name::<VolumeSpec>("pvc-2")
            .unwrap()
            .is_some()
    );
}

/// 풀이 담지 못하는 볼륨(dir 풀의 raw)은 400 `snapshot_unsupported`, ISO·만드는 중인 볼륨도 거절한다.
#[tokio::test]
async fn unsupported_volumes_are_refused() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    let (status, body) = admin
        .post(
            "/volume-snapshots",
            json!({ "name": "snap-raw", "volume": "raw-a" }),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::BAD_REQUEST, "snapshot_unsupported"),
        "{body}"
    );
    let (status, body) = admin
        .post(
            "/volume-snapshots",
            json!({ "name": "snap-x", "volume": "nope" }),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = admin
        .post(
            "/volume-snapshots",
            json!({ "name": "Bad_Name", "volume": "pv-a" }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

/// 켜진 VM이 쓰는 qcow2 디스크는 그 QEMU로 디스크 하나만 찍고 지운다(저장소 태그 없음). 그 볼륨을 출처로 하면 잠깐 찍은
/// 태그(`vs-<새 볼륨 id>`)에서 잠금을 무시하고 읽고 지운다.
#[tokio::test]
async fn a_running_vm_disk_is_snapshotted_through_qemu() {
    let (env, storage) = setup().await;
    let admin = env.admin().await;
    let mut req = vm_request("k8s-w1");
    req["spec"]["disks"] = json!([
        { "volume": "pv-b", "bus": "virtio-blk" },
        { "volume": "pv-a", "bus": "virtio-blk" },
    ]);
    let (status, vm) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    succeeded(&admin.act("k8s-w1", "start").await);
    let vm: Uuid = vm["id"].as_str().unwrap().parse().unwrap();
    let pv = volume_id(&env, "pv-a");

    let id = snapshot(&admin, "snap-run", "pv-a").await;
    assert_eq!(env.hv.disk_snapshots(vm, 1), vec![volume_snapshot_tag(id)]);
    assert!(env.hv.disk_snapshots(vm, 0).is_empty());
    assert!(storage.tags(pv).is_empty());

    let (status, task) = admin
        .post(
            "/volumes",
            json!({ "name": "pvc-clone", "spec": { "pool": "local", "size_bytes": MIB, "format": "qcow2" }, "source": { "volume": "pv-a" } }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    succeeded(&admin.wait_task(&task).await);
    let clone = volume_id(&env, "pvc-clone");
    assert_eq!(
        storage.copy_sources(),
        vec![(clone, pv, Some(volume_snapshot_tag(clone)), true)]
    );
    assert_eq!(
        env.hv.disk_snapshots(vm, 1),
        vec![volume_snapshot_tag(id)],
        "the temporary tag is gone"
    );

    let (_, task) = admin.delete("/volume-snapshots/snap-run").await;
    succeeded(&admin.wait_task(&task).await);
    assert!(env.hv.disk_snapshots(vm, 1).is_empty());
    let current = env.cluster.get::<VmSpec>(vm).unwrap().unwrap();
    assert_eq!(current.spec.disks.len(), 2);
}

/// 권한: 스냅샷은 볼륨 풀의 `storage.allocate`와 볼륨을 볼 권한이 있어야 한다(`system.read`만이면 403). viewer는 목록을
/// 보지만 찍지 못한다.
#[tokio::test]
async fn snapshots_need_storage_allocate_on_the_pool() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    snapshot(&admin, "snap-1", "pv-a").await;
    let token = |privileges: Value| json!({ "name": format!("t-{}", Uuid::now_v7().simple()), "scope": { "privileges": privileges, "targets": [{ "type": "root" }] } });
    let client = |secret: &Value| Client {
        base: admin.base.clone(),
        http: reqwest::Client::new(),
        token: Some(secret.as_str().unwrap().to_string()),
    };
    let (status, body) = admin
        .post("/tokens", token(json!(["storage.allocate", "system.read"])))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let csi = client(&body["secret"]);
    snapshot(&csi, "snap-2", "pv-a").await;
    let (status, body) = admin.post("/tokens", token(json!(["system.read"]))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let reader = client(&body["secret"]);
    let (status, list) = reader.get("/volume-snapshots").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["items"].as_array().unwrap().len(), 2);
    let (status, body) = reader
        .post(
            "/volume-snapshots",
            json!({ "name": "snap-3", "volume": "pv-a" }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = reader.delete("/volume-snapshots/snap-1").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = reader
        .post(
            "/volumes",
            json!({ "name": "pvc-9", "spec": { "pool": "local", "size_bytes": MIB, "format": "qcow2" }, "source": { "snapshot": "snap-1" } }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let viewer = env.user("viewer-1", "viewer").await;
    let (status, list) = viewer.get("/volume-snapshots").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["items"].as_array().unwrap().len(), 2);
    let operator = env.user("op-1", "operator").await;
    snapshot(&operator, "snap-op", "pv-b").await;
}

/// 섞인 판(기능 `volume-snapshots`를 모르는 노드)에서는 스냅샷·출처 있는 볼륨이 409 `cluster_upgrading`이다(빈 볼륨은 된다).
#[tokio::test]
async fn mixed_versions_refuse_volume_snapshots() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    snapshot(&admin, "snap-1", "pv-a").await;
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.features.retain(|f| f != VOLUME_SNAPSHOTS);
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    let (status, body) = admin
        .post(
            "/volume-snapshots",
            json!({ "name": "snap-2", "volume": "pv-a" }),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "cluster_upgrading"),
        "{body}"
    );
    let (status, body) = admin
        .post(
            "/volumes",
            json!({ "name": "pvc-2", "spec": { "pool": "local", "size_bytes": MIB, "format": "qcow2" }, "source": { "snapshot": "snap-1" } }),
        )
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::CONFLICT, "cluster_upgrading"),
        "{body}"
    );
    assert!(
        env.cluster
            .get_by_name::<VolumeSpec>("pvc-2")
            .unwrap()
            .is_none()
    );
    let (status, task) = admin
        .post(
            "/volumes",
            json!({ "name": "plain", "spec": { "pool": "local", "size_bytes": MIB, "format": "qcow2" } }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
}

/// 찍기가 실패하면 스냅샷은 `failed`와 까닭으로 남고(이름은 지우면 다시 쓴다), 지우기가 남은 태그도 치운다.
#[tokio::test]
async fn a_failed_snapshot_is_kept_as_failed() {
    let (env, storage) = setup().await;
    let admin = env.admin().await;
    let pv = volume_id(&env, "pv-a");
    storage.fail_snapshot_create(pv);
    let (status, task) = admin
        .post(
            "/volume-snapshots",
            json!({ "name": "snap-bad", "volume": "pv-a" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    let (_, got) = admin.get("/volume-snapshots/snap-bad").await;
    assert_eq!(got["status"]["state"], "failed", "{got}");
    assert!(
        got["status"]["error"]
            .as_str()
            .unwrap()
            .contains("injected"),
        "{got}"
    );
    let (status, err) = admin
        .post(
            "/volumes",
            json!({ "name": "pvc-2", "spec": { "pool": "local", "size_bytes": MIB, "format": "qcow2" }, "source": { "snapshot": "snap-bad" } }),
        )
        .await;
    assert_eq!(
        (status, code(&err)),
        (StatusCode::CONFLICT, "snapshot_not_ready"),
        "{err}"
    );
    let (status, task) = admin.delete("/volume-snapshots/snap-bad").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    succeeded(&admin.wait_task(&task).await);
    assert!(storage.tags(pv).is_empty());
}
