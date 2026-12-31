//! 스냅샷 API: 검사, 리소스와 Task 만들기, VM·볼륨 삭제 규칙, 볼륨 크기 늘리기.
//! Task 실행기를 멈춰 두고 API가 남긴 리소스와 Task의 모양만 확인한다(실행은 `snapshot_tasks`).

mod common;

use common::{Client, Env, set_pool_state, vm_request};
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::snapshot::{SnapshotPhase, SnapshotSpec, SnapshotStatus};
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec, VolumePhase, VolumeSpec};
use orbivisor_types::task::{TaskSpec, TaskState, TaskStatus};
use orbivisor_types::vm::{GuestWatch, PowerState, VmHa, VmPhase, VmSpec, VmStatus};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

const MIB: u64 = 1 << 20;

/// Task 실행기 없이 띄운다. 만든 Task는 pending으로 남는다.
async fn env() -> Env {
    let mut env = Env::start().await;
    env.stop_runner().await;
    env
}

/// 남은 Task를 끝난 것으로 기록한다. 끝나지 않은 스냅샷 만들기 Task는 VM 수정을 막는다.
async fn finish_tasks(env: &Env) {
    let (_, tasks) = env.cluster.list::<TaskSpec>().unwrap();
    let done = TaskStatus {
        state: TaskState::Succeeded,
        error: None,
        progress: None,
        ..Default::default()
    };
    for task in tasks {
        env.cluster
            .update_status::<TaskSpec>(task.id, &done)
            .await
            .unwrap();
    }
}

/// 풀 `local`(노드 `nodes`)을 저장소에 직접 만든다.
async fn pool(env: &Env, nodes: Vec<Uuid>) {
    let pool = Resource::new(
        "local",
        StoragePoolSpec {
            backend: orbivisor_types::storage::PoolBackend::Dir {
                path: env.dir.path().join("pool"),
            },
            nodes,
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    env.cluster.create(&pool).await.unwrap();
    env.pool_ready("local").await;
}

/// 바로 Ready인 볼륨을 저장소에 직접 만든다(파일은 만들지 않는다).
async fn volume(env: &Env, name: &str, format: ImageFormat) -> Uuid {
    let mut volume = Resource::new(
        name,
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: "local".into(),
            size_bytes: MIB,
            format,
            content: Default::default(),
            base: None,
            replica_of: None,
        },
    );
    env.cluster.create(&volume).await.unwrap();
    volume.status.phase = VolumePhase::Ready;
    env.cluster
        .update_status::<VolumeSpec>(volume.id, &volume.status)
        .await
        .unwrap();
    volume.id
}

/// 볼륨을 붙인 꺼진 VM을 만든다.
async fn vm_with_disks(admin: &Client, name: &str, volumes: &[&str]) -> Uuid {
    let mut req = vm_request(name);
    req["spec"]["disks"] = volumes
        .iter()
        .map(|v| json!({ "volume": v, "bus": "virtio-blk" }))
        .collect();
    let (status, vm) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    vm["id"].as_str().unwrap().parse().unwrap()
}

/// VM의 실제 상태와 그에 맞는 원하는 전원 상태(시작 중·실행 중이면 켜짐)를 직접 쓴다.
/// `spec.node`가 없는 VM은 reconciler가 다루지 않아 그대로 남는다.
async fn set_vm_status(env: &Env, id: Uuid, phase: VmPhase, node: Option<Uuid>) {
    let power = match phase {
        VmPhase::Starting | VmPhase::Running => PowerState::Running,
        _ => PowerState::Stopped,
    };
    set_vm_power(env, id, power).await;
    let vm = env.cluster.get::<VmSpec>(id).unwrap().unwrap();
    let status = VmStatus {
        phase,
        node,
        ..vm.status
    };
    env.cluster
        .update_status::<VmSpec>(id, &status)
        .await
        .unwrap();
}

/// 원하는 전원 상태만 직접 쓴다(reconciler가 아직 따라가지 않은 상태).
async fn set_vm_power(env: &Env, id: Uuid, power: PowerState) {
    let vm = env.cluster.get::<VmSpec>(id).unwrap().unwrap();
    let spec = VmSpec {
        power,
        ..vm.spec.clone()
    };
    env.cluster
        .update_spec(id, Some(vm.revision), vm.labels.clone(), &spec)
        .await
        .unwrap();
}

async fn snapshot_of(env: &Env, vm: Uuid, name: &str) -> Resource<SnapshotSpec, SnapshotStatus> {
    let (_, items) = env.cluster.list::<SnapshotSpec>().unwrap();
    items
        .into_iter()
        .find(|s| s.spec.vm == vm && s.spec.name == name)
        .unwrap_or_else(|| panic!("snapshot {name} not found"))
}

async fn mark_ready(env: &Env, id: Uuid) {
    mark_ready_at(env, id, 1).await;
}

/// 스냅샷을 `created_at`에 만든 것으로 Ready로 바꾼다.
async fn mark_ready_at(env: &Env, id: Uuid, created_at: u64) {
    let status = SnapshotStatus {
        phase: SnapshotPhase::Ready,
        created_at: Some(created_at),
        vmstate_bytes: None,
        tpm_node: None,
        consistency: None,
    };
    env.cluster
        .update_status::<SnapshotSpec>(id, &status)
        .await
        .unwrap();
}

#[tokio::test]
async fn create_records_pending_snapshot_and_task() {
    let env = env().await;
    let admin = env.admin().await;
    pool(&env, vec![]).await;
    volume(&env, "root", ImageFormat::Qcow2).await;
    let vm = vm_with_disks(&admin, "web", &["root"]).await;

    let (status, task) = admin
        .post(
            "/vms/web/snapshots",
            json!({ "name": "before", "description": "first" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let snap = snapshot_of(&env, vm, "before").await;
    assert_eq!(task["spec"]["op"]["kind"], "snapshot-create");
    assert_eq!(task["spec"]["op"]["snapshot"], snap.id.to_string());
    assert_eq!(task["spec"]["target"], vm.to_string());
    // 배치되지 않은 VM이면 요청을 받은 노드에서 돈다.
    assert_eq!(task["spec"]["node"], env.node.to_string());
    assert_eq!(snap.name, snap.id.to_string());
    assert_eq!(snap.status.phase, SnapshotPhase::Pending);
    assert_eq!(snap.spec.parent, None);
    assert_eq!(snap.spec.description, "first");
    // 꺼진 VM은 디스크만 담는다.
    assert!(!snap.spec.memory);
    assert!(!snap.spec.scheduled);
    let current = env.cluster.get::<VmSpec>(vm).unwrap().unwrap();
    assert_eq!(snap.spec.vm_spec, current.spec);

    // 이름이나 id로 조회하고, VM별 목록과 전체 목록에 나온다.
    let (status, got) = admin.get("/vms/web/snapshots/before").await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["id"], snap.id.to_string());
    let (status, got) = admin.get(&format!("/vms/{vm}/snapshots/{}", snap.id)).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["spec"]["name"], "before");
    let (status, list) = admin.get("/vms/web/snapshots").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert!(list["revision"].as_u64().unwrap() > 0);
    let (status, all) = admin.get("/snapshots").await;
    assert_eq!(status, StatusCode::OK, "{all}");
    assert_eq!(all["items"][0]["spec"]["name"], "before");
    let (status, body) = admin.get("/vms/web/snapshots/missing").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // 같은 VM 안에서 이름이 겹치면 409, 다른 VM이면 된다.
    let (status, body) = admin
        .post("/vms/web/snapshots", json!({ "name": "before" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "name_taken");
    admin.post("/vms", vm_request("db")).await;
    let (status, body) = admin
        .post("/vms/db/snapshots", json!({ "name": "before" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let (_, list) = admin.get("/vms/web/snapshots").await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);

    // 다음 스냅샷의 부모는 VM의 현재 위치다.
    let mut st = current.status.clone();
    st.snapshot = Some(snap.id);
    env.cluster.update_status::<VmSpec>(vm, &st).await.unwrap();
    admin
        .post("/vms/web/snapshots", json!({ "name": "after" }))
        .await;
    assert_eq!(
        snapshot_of(&env, vm, "after").await.spec.parent,
        Some(snap.id)
    );
}

#[tokio::test]
async fn create_validates_request() {
    let env = env().await;
    let admin = env.admin().await;
    pool(&env, vec![]).await;
    volume(&env, "root", ImageFormat::Qcow2).await;
    vm_with_disks(&admin, "web", &["root"]).await;
    let bad = |body: Value| {
        let admin = admin.clone();
        async move {
            let (status, body) = admin.post("/vms/web/snapshots", body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(body["code"], "invalid_request");
        }
    };
    bad(json!({ "name": "Bad_Name" })).await;
    bad(json!({ "name": Uuid::now_v7() })).await;
    bad(json!({ "name": "a", "description": "x".repeat(1025) })).await;
    bad(json!({ "name": "a", "memroy": true })).await;
    // 꺼진 VM에는 메모리가 없다.
    bad(json!({ "name": "a", "memory": true })).await;
    let (status, _) = admin
        .post(
            "/vms/web/snapshots",
            json!({ "name": "a", "description": "가".repeat(1024) }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let (status, _) = admin
        .post("/vms/missing/snapshots", json!({ "name": "a" }))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn running_vm_snapshots_memory_by_default_on_its_node() {
    let env = env().await;
    let admin = env.admin().await;
    pool(&env, vec![]).await;
    volume(&env, "root", ImageFormat::Qcow2).await;
    let vm = vm_with_disks(&admin, "web", &["root"]).await;
    let elsewhere = Uuid::now_v7();
    set_vm_status(&env, vm, VmPhase::Running, Some(elsewhere)).await;

    let (status, task) = admin
        .post("/vms/web/snapshots", json!({ "name": "mem" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(task["spec"]["node"], elsewhere.to_string());
    assert!(snapshot_of(&env, vm, "mem").await.spec.memory);
    let (status, _) = admin
        .post(
            "/vms/web/snapshots",
            json!({ "name": "disk", "memory": false }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert!(!snapshot_of(&env, vm, "disk").await.spec.memory);

    // 시작·정지 중인 VM은 기다려야 한다.
    for phase in [VmPhase::Starting, VmPhase::Stopping] {
        set_vm_status(&env, vm, phase, Some(elsewhere)).await;
        let (status, body) = admin
            .post("/vms/web/snapshots", json!({ "name": "busy" }))
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "vm_busy");
    }
}

#[tokio::test]
async fn disks_must_be_qcow2_and_memory_needs_a_disk() {
    let env = env().await;
    let admin = env.admin().await;
    pool(&env, vec![]).await;
    volume(&env, "root", ImageFormat::Qcow2).await;
    volume(&env, "data", ImageFormat::Raw).await;
    vm_with_disks(&admin, "web", &["root", "data"]).await;
    let (status, body) = admin
        .post("/vms/web/snapshots", json!({ "name": "a" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "snapshot_unsupported");

    // 디스크 없는 실행 중 VM: 메모리는 담을 곳이 없다. 기본은 설정만 담는다.
    let (_, created) = admin.post("/vms", vm_request("bare")).await;
    let bare: Uuid = created["id"].as_str().unwrap().parse().unwrap();
    set_vm_status(&env, bare, VmPhase::Running, Some(env.node)).await;
    let (status, body) = admin
        .post(
            "/vms/bare/snapshots",
            json!({ "name": "a", "memory": true }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = admin
        .post("/vms/bare/snapshots", json!({ "name": "a" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert!(!snapshot_of(&env, bare, "a").await.spec.memory);
}

/// 블록 풀 `pool`(`backend`, 없으면 만든다)과 그 풀의 바로 Ready인 볼륨 `name`(형식 `format`)을
/// 저장소에 직접 만든다.
async fn block_volume(
    env: &Env,
    pool: &str,
    backend: PoolBackend,
    name: &str,
    format: ImageFormat,
) {
    if env
        .cluster
        .get_by_name::<StoragePoolSpec>(pool)
        .unwrap()
        .is_none()
    {
        let spec = StoragePoolSpec {
            backend,
            nodes: vec![],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        };
        env.cluster
            .create(&Resource::new(pool, spec))
            .await
            .unwrap();
        env.pool_ready(pool).await;
    }
    let mut volume = Resource::new(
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
    env.cluster.create(&volume).await.unwrap();
    volume.status.phase = VolumePhase::Ready;
    env.cluster
        .update_status::<VolumeSpec>(volume.id, &volume.status)
        .await
        .unwrap();
}

/// LVM-thin 풀 `thin`과 그 풀의 바로 Ready인 볼륨 `name`(형식 `format`)을 저장소에 직접 만든다.
async fn lvm_volume(env: &Env, name: &str, format: ImageFormat) {
    let backend = PoolBackend::LvmThin {
        vg: "vg0".into(),
        thinpool: "tp".into(),
    };
    block_volume(env, "thin", backend, name, format).await;
}

/// ZFS 풀 `zfs`와 그 풀의 바로 Ready인 raw 볼륨 `name`을 저장소에 직접 만든다.
async fn zfs_volume(env: &Env, name: &str) {
    let backend = PoolBackend::Zfs {
        dataset: "tank/opl".into(),
    };
    block_volume(env, "zfs", backend, name, ImageFormat::Raw).await;
}

/// RBD 풀 `ceph`와 그 풀의 바로 Ready인 raw 볼륨 `name`을 저장소에 직접 만든다.
async fn rbd_volume(env: &Env, name: &str) -> Uuid {
    let backend = PoolBackend::Rbd {
        pool: "rbd".into(),
        namespace: None,
        user: None,
        conf: None,
    };
    block_volume(env, "ceph", backend, name, ImageFormat::Raw).await;
    env.cluster
        .get_by_name::<VolumeSpec>(name)
        .unwrap()
        .unwrap()
        .id
}

#[tokio::test]
async fn lvm_disks_take_disk_snapshots_of_one_method() {
    let env = env().await;
    let admin = env.admin().await;
    pool(&env, vec![]).await;
    volume(&env, "root", ImageFormat::Qcow2).await;
    lvm_volume(&env, "lv0", ImageFormat::Raw).await;
    lvm_volume(&env, "lv1", ImageFormat::Raw).await;
    lvm_volume(&env, "lv2", ImageFormat::Raw).await;

    // 실행 중이어도 기본은 디스크만이다. 메모리는 담을 곳이 없다.
    let web = vm_with_disks(&admin, "web", &["lv0", "lv1"]).await;
    set_vm_status(&env, web, VmPhase::Running, Some(env.node)).await;
    let (status, body) = admin
        .post("/vms/web/snapshots", json!({ "name": "m", "memory": true }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "snapshot_unsupported");
    let (status, body) = admin
        .post("/vms/web/snapshots", json!({ "name": "a" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert!(!snapshot_of(&env, web, "a").await.spec.memory);

    // qcow2 내부 스냅샷과 LV 스냅샷은 섞지 않는다.
    vm_with_disks(&admin, "mixed", &["root", "lv2"]).await;
    let (status, body) = admin
        .post("/vms/mixed/snapshots", json!({ "name": "a" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "snapshot_unsupported");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("different snapshot methods"),
        "{body}"
    );

    // LVM-thin 풀의 qcow2 볼륨(API로는 만들 수 없다)은 스냅샷을 담지 못한다.
    lvm_volume(&env, "odd", ImageFormat::Qcow2).await;
    vm_with_disks(&admin, "odd", &["odd"]).await;
    let (status, body) = admin
        .post("/vms/odd/snapshots", json!({ "name": "a" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "snapshot_unsupported");
}

/// 공유 LVM의 raw 디스크(두꺼운 LV)는 스냅샷을 담지 못한다(계획 91 §7.2). 그런 디스크가 하나라도 있는 VM의 스냅샷은
/// 409이고, qcow2로 복사하라고 알린다.
#[tokio::test]
async fn lvm_shared_raw_disks_cannot_be_snapshotted() {
    let env = env().await;
    let admin = env.admin().await;
    pool(&env, vec![]).await;
    volume(&env, "root", ImageFormat::Qcow2).await;
    let backend = PoolBackend::LvmShared {
        vg: "san".into(),
        iscsi: None,
        nvme: None,
    };
    block_volume(&env, "san", backend.clone(), "s0", ImageFormat::Raw).await;
    block_volume(&env, "san", backend, "s1", ImageFormat::Raw).await;

    let web = vm_with_disks(&admin, "web", &["s0"]).await;
    set_vm_status(&env, web, VmPhase::Running, Some(env.node)).await;
    vm_with_disks(&admin, "mixed", &["root", "s1"]).await;
    for (vm, request) in [
        ("web", json!({ "name": "a" })),
        ("web", json!({ "name": "m", "memory": true })),
        ("mixed", json!({ "name": "a" })),
    ] {
        let (status, body) = admin.post(&format!("/vms/{vm}/snapshots"), request).await;
        assert_eq!(status, StatusCode::CONFLICT, "{vm}: {body}");
        assert_eq!(body["code"], "snapshot_unsupported");
        let message = body["message"].as_str().unwrap();
        assert!(
            message.contains("raw disks in storage pool \"san\" have no snapshots"),
            "{body}"
        );
        assert!(message.contains("--format qcow2"), "{body}");
    }
}

/// 계획 91-3 §7.3: 공유 LVM qcow2 디스크는 내부 스냅샷(메모리 포함)을 담는다. 미리 보기(`dry_run`)는 더 잡을 공간
/// (`reserve_bytes`)을 보이고 아무것도 만들지 않는다. VG의 남은 공간이 모자라면 미리 보기도 만들기도 507
/// `insufficient_storage`다(예약 스냅샷도 같은 길이라 실패로 적힌다).
#[tokio::test]
async fn lvm_shared_qcow2_disks_reserve_snapshot_space_up_front() {
    use orbivisor_types::node::PoolState;
    use orbivisor_types::storage::{SnapshotReserve, qcow2_fully_allocated, snapshot_reserve};
    let env = env().await;
    let admin = env.admin().await;
    let backend = PoolBackend::LvmShared {
        vg: "san".into(),
        iscsi: None,
        nvme: None,
    };
    block_volume(&env, "san", backend, "s0", ImageFormat::Qcow2).await;
    let web = vm_with_disks(&admin, "web", &["s0"]).await;
    set_vm_status(&env, web, VmPhase::Running, Some(env.node)).await;
    let memory = u64::from(
        env.cluster
            .get::<VmSpec>(web)
            .unwrap()
            .unwrap()
            .spec
            .memory_mib,
    ) << 20;
    let fully_allocated = qcow2_fully_allocated(MIB);
    let lv = snapshot_reserve(SnapshotReserve {
        fully_allocated,
        snapshots_after: 1,
        vmstate_bytes: memory,
    });
    // 볼륨 상태에 LV 크기가 없으면 만들 때의 크기(스냅샷 없음)로 본다.
    let grow = lv
        - snapshot_reserve(SnapshotReserve {
            fully_allocated,
            ..Default::default()
        });

    let tasks = env.cluster.list::<TaskSpec>().unwrap().1.len();
    let (status, preview) = admin
        .post("/vms/web/snapshots?dry_run=true", json!({ "name": "a" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(
        preview,
        json!({ "vm": "web", "memory": true, "reserve_bytes": grow, "disks": [
            { "volume": "s0", "pool": "san", "lv_bytes": lv, "grow_bytes": grow },
        ] })
    );
    assert!(env.cluster.list::<SnapshotSpec>().unwrap().1.is_empty());
    assert_eq!(env.cluster.list::<TaskSpec>().unwrap().1.len(), tasks);

    // VG에 남은 공간이 모자라다.
    let short = PoolState {
        ready: true,
        total_bytes: 100 << 30,
        available_bytes: grow - 1,
        ..Default::default()
    };
    set_pool_state(&env.cluster, env.node, "san", short).await;
    for path in ["/vms/web/snapshots?dry_run=true", "/vms/web/snapshots"] {
        let (status, body) = admin.post(path, json!({ "name": "a" })).await;
        assert_eq!(status, StatusCode::INSUFFICIENT_STORAGE, "{path}: {body}");
        assert_eq!(body["code"], "insufficient_storage");
        assert!(
            body["message"]
                .as_str()
                .unwrap()
                .contains("more in volume group san"),
            "{body}"
        );
    }
    assert!(env.cluster.list::<SnapshotSpec>().unwrap().1.is_empty());

    // 메모리 없이는 한 벌만 더 든다 — 남은 공간에 든다.
    let disk_only = snapshot_reserve(SnapshotReserve {
        fully_allocated,
        snapshots_after: 1,
        vmstate_bytes: 0,
    }) - snapshot_reserve(SnapshotReserve {
        fully_allocated,
        ..Default::default()
    });
    assert!(disk_only < grow - 1);
    let (status, body) = admin
        .post(
            "/vms/web/snapshots",
            json!({ "name": "d", "memory": false }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
}

#[tokio::test]
async fn zfs_disks_take_block_snapshots_of_their_own_method() {
    let env = env().await;
    let admin = env.admin().await;
    zfs_volume(&env, "z0").await;
    zfs_volume(&env, "z1").await;
    lvm_volume(&env, "lv0", ImageFormat::Raw).await;

    // 메모리는 담을 곳이 없다. 실행 중이어도 기본은 디스크만이다.
    let web = vm_with_disks(&admin, "web", &["z0"]).await;
    set_vm_status(&env, web, VmPhase::Running, Some(env.node)).await;
    let (status, body) = admin
        .post("/vms/web/snapshots", json!({ "name": "m", "memory": true }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "snapshot_unsupported");
    assert!(
        body["message"].as_str().unwrap().contains("zfs disks"),
        "{body}"
    );
    let (status, body) = admin
        .post("/vms/web/snapshots", json!({ "name": "a" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert!(!snapshot_of(&env, web, "a").await.spec.memory);

    // 블록 스냅샷이어도 LVM과 ZFS는 섞지 않는다.
    vm_with_disks(&admin, "mixed", &["z1", "lv0"]).await;
    let (status, body) = admin
        .post("/vms/mixed/snapshots", json!({ "name": "a" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "snapshot_unsupported");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("different snapshot methods"),
        "{body}"
    );
}

#[tokio::test]
async fn zfs_disks_revert_only_to_the_latest_snapshot() {
    let env = env().await;
    let admin = env.admin().await;
    zfs_volume(&env, "z0").await;
    lvm_volume(&env, "lv0", ImageFormat::Raw).await;
    let web = vm_with_disks(&admin, "web", &["z0"]).await;
    let thin = vm_with_disks(&admin, "thin", &["lv0"]).await;
    // 만든 시각 순서가 id 순서와 반대여도 만든 시각을 따른다.
    for (vm, key) in [(web, "web"), (thin, "thin")] {
        for name in ["s2", "s1"] {
            let path = format!("/vms/{key}/snapshots");
            let (status, body) = admin.post(&path, json!({ "name": name })).await;
            assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        }
        finish_tasks(&env).await;
        mark_ready_at(&env, snapshot_of(&env, vm, "s1").await.id, 10).await;
        mark_ready_at(&env, snapshot_of(&env, vm, "s2").await.id, 20).await;
    }
    let revert = |vm: &'static str, name: &'static str| {
        let admin = &admin;
        async move {
            let path = format!("/vms/{vm}/snapshots/{name}/revert");
            admin.post(&path, Value::Null).await
        }
    };

    let (status, body) = revert("web", "s1").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "snapshot_unsupported");
    assert!(
        body["message"].as_str().unwrap().contains("latest"),
        "{body}"
    );
    let (status, body) = revert("web", "s2").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    // LVM 디스크는 어느 스냅샷으로도 되돌린다.
    let (status, body) = revert("thin", "s1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    finish_tasks(&env).await;

    // 만드는 중인 스냅샷도 나중의 것이다.
    let s2 = snapshot_of(&env, web, "s2").await;
    env.cluster
        .delete::<SnapshotSpec>(s2.id, None)
        .await
        .unwrap();
    let (status, body) = admin
        .post("/vms/web/snapshots", json!({ "name": "s3" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    finish_tasks(&env).await;
    let (status, body) = revert("web", "s1").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let s3 = snapshot_of(&env, web, "s3").await;
    env.cluster
        .delete::<SnapshotSpec>(s3.id, None)
        .await
        .unwrap();
    let (status, body) = revert("web", "s1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
}

/// 더 나중의 스냅샷이 막는 것은 같은 ZFS 볼륨을 담은 것뿐이다. 다른 볼륨만 담았으면 그 볼륨의
/// 최근 스냅샷이 아니어도 되돌린다.
#[tokio::test]
async fn zfs_revert_only_blocked_by_newer_snapshots_of_the_same_volume() {
    let env = env().await;
    let admin = env.admin().await;
    zfs_volume(&env, "z0").await;
    zfs_volume(&env, "z1").await;
    let web = vm_with_disks(&admin, "web", &["z0"]).await;
    let set_disks = |volumes: &'static [&'static str]| {
        let env = &env;
        async move {
            let vm = env.cluster.get::<VmSpec>(web).unwrap().unwrap();
            let mut spec = vm.spec.clone();
            spec.disks = volumes
                .iter()
                .map(|v| serde_json::from_value(json!({ "volume": v, "bus": "virtio-blk" })))
                .collect::<Result<_, _>>()
                .unwrap();
            env.cluster
                .update_spec(web, Some(vm.revision), vm.labels.clone(), &spec)
                .await
                .unwrap();
        }
    };
    let take = |name: &'static str, at: u64| {
        let (env, admin) = (&env, &admin);
        async move {
            let (status, body) = admin
                .post("/vms/web/snapshots", json!({ "name": name }))
                .await;
            assert_eq!(status, StatusCode::ACCEPTED, "{body}");
            finish_tasks(env).await;
            mark_ready_at(env, snapshot_of(env, web, name).await.id, at).await;
        }
    };
    take("s1", 10).await;
    set_disks(&["z1"]).await;
    take("s2", 20).await;

    // s2는 z1만 담았으므로 z0의 최근 스냅샷은 s1이다.
    let (status, body) = admin
        .post("/vms/web/snapshots/s1/revert", Value::Null)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    finish_tasks(&env).await;

    // z0도 담은 더 나중의 스냅샷이 있으면 막는다.
    set_disks(&["z0", "z1"]).await;
    take("s3", 30).await;
    for name in ["s1", "s2"] {
        let path = format!("/vms/web/snapshots/{name}/revert");
        let (status, body) = admin.post(&path, Value::Null).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "snapshot_unsupported");
    }
}

/// RBD 디스크는 자기 종류의 블록 스냅샷을 쓰고(메모리 없이, 다른 블록 종류와 섞지 않는다) 어느
/// 스냅샷으로나 되돌린다. 공유 풀이라 배치된 적 없는 VM의 Task는 볼륨을 만든 노드가 아니라 풀을
/// 쓸 수 있는 노드에서 한다.
#[tokio::test]
async fn rbd_disks_revert_to_any_snapshot_and_run_where_the_pool_is_usable() {
    let env = env().await;
    let admin = env.admin().await;
    let r0 = rbd_volume(&env, "r0").await;
    rbd_volume(&env, "r1").await;
    zfs_volume(&env, "z0").await;
    let mut volume = env.cluster.get::<VolumeSpec>(r0).unwrap().unwrap();
    volume.status.node = Some(Uuid::now_v7());
    env.cluster
        .update_status::<VolumeSpec>(r0, &volume.status)
        .await
        .unwrap();

    let web = vm_with_disks(&admin, "web", &["r0"]).await;
    for name in ["s1", "s2"] {
        let (status, task) = admin
            .post("/vms/web/snapshots", json!({ "name": name }))
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{task}");
        assert_eq!(task["spec"]["node"], env.node.to_string());
        finish_tasks(&env).await;
    }
    mark_ready_at(&env, snapshot_of(&env, web, "s1").await.id, 10).await;
    mark_ready_at(&env, snapshot_of(&env, web, "s2").await.id, 20).await;
    let (status, task) = admin
        .post("/vms/web/snapshots/s1/revert", Value::Null)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(task["spec"]["node"], env.node.to_string());
    finish_tasks(&env).await;

    // 실행 중이어도 메모리는 담지 못한다.
    set_vm_status(&env, web, VmPhase::Running, Some(env.node)).await;
    let (status, body) = admin
        .post("/vms/web/snapshots", json!({ "name": "m", "memory": true }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["message"].as_str().unwrap().contains("rbd disks"),
        "{body}"
    );

    // 블록 스냅샷이어도 RBD와 ZFS는 섞지 않는다.
    vm_with_disks(&admin, "mixed", &["r1", "z0"]).await;
    let (status, body) = admin
        .post("/vms/mixed/snapshots", json!({ "name": "a" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("different snapshot methods"),
        "{body}"
    );
}

#[tokio::test]
async fn revert_and_delete_need_a_ready_snapshot() {
    let env = env().await;
    let admin = env.admin().await;
    pool(&env, vec![]).await;
    volume(&env, "root", ImageFormat::Qcow2).await;
    let vm = vm_with_disks(&admin, "web", &["root"]).await;
    admin
        .post("/vms/web/snapshots", json!({ "name": "s1" }))
        .await;
    let snap = snapshot_of(&env, vm, "s1").await;

    let (status, body) = admin
        .post("/vms/web/snapshots/s1/revert", Value::Null)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "snapshot_not_ready");
    let (status, body) = admin.delete("/vms/web/snapshots/s1").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "snapshot_not_ready");

    mark_ready(&env, snap.id).await;
    let (status, task) = admin
        .post("/vms/web/snapshots/s1/revert", Value::Null)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(
        task["spec"]["op"],
        json!({ "kind": "snapshot-revert", "snapshot": snap.id })
    );
    assert_eq!(task["spec"]["target"], vm.to_string());
    let (status, task) = admin.delete("/vms/web/snapshots/s1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(
        task["spec"]["op"],
        json!({ "kind": "snapshot-delete", "snapshot": snap.id, "scheduled": false })
    );
    // Task가 실행되기 전이므로 리소스는 남아 있다.
    assert_eq!(admin.get("/vms/web/snapshots/s1").await.0, StatusCode::OK);
    assert_eq!(
        admin.delete("/vms/web/snapshots/nope").await.0,
        StatusCode::NOT_FOUND
    );

    // 시작·정지 중에는 되돌리거나 지우지 않는다.
    set_vm_status(&env, vm, VmPhase::Stopping, Some(env.node)).await;
    let (status, body) = admin
        .post("/vms/web/snapshots/s1/revert", Value::Null)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "vm_busy");
    let (status, body) = admin.delete("/vms/web/snapshots/s1").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "vm_busy");
}

/// 되돌리기는 스냅샷 때의 HA 정책을 쓰지 않으므로(지금 것을 지킴) 그것으로 검사하지 않는다: 스냅샷이 그새
/// 지워진 HA 그룹을 가리켜도 되돌린다.
#[tokio::test]
async fn revert_checks_the_current_ha_policy_not_the_snapshot_one() {
    let env = env().await;
    let admin = env.admin().await;
    pool(&env, vec![]).await;
    volume(&env, "root", ImageFormat::Qcow2).await;
    let vm = vm_with_disks(&admin, "web", &["root"]).await;
    admin
        .post("/vms/web/snapshots", json!({ "name": "s1" }))
        .await;
    let snap = snapshot_of(&env, vm, "s1").await;
    let mut spec = snap.spec.clone();
    spec.vm_spec.ha = Some(VmHa {
        group: Some("gone".into()),
        ..Default::default()
    });
    env.cluster
        .update_spec(snap.id, Some(snap.revision), snap.labels.clone(), &spec)
        .await
        .unwrap();
    mark_ready(&env, snap.id).await;
    finish_tasks(&env).await;
    let (status, body) = admin
        .post("/vms/web/snapshots/s1/revert", Value::Null)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
}

/// 메모리 스냅샷은 게스트 감시(QGA 채널 장치)의 있음/없음이 스냅샷 때와 같아야 되돌린다(409 `snapshot_mismatch`).
#[tokio::test]
async fn a_memory_snapshot_reverts_only_with_the_same_guest_watch() {
    let env = env().await;
    let admin = env.admin().await;
    pool(&env, vec![]).await;
    volume(&env, "root", ImageFormat::Qcow2).await;
    let vm = vm_with_disks(&admin, "web", &["root"]).await;
    admin
        .post("/vms/web/snapshots", json!({ "name": "s1" }))
        .await;
    let snap = snapshot_of(&env, vm, "s1").await;
    mark_ready(&env, snap.id).await;
    finish_tasks(&env).await;
    let watched = Some(VmHa {
        guest_watch: Some(GuestWatch::default()),
        ..Default::default()
    });
    let set_snapshot = |memory: bool, ha: Option<VmHa>| {
        let env = &env;
        async move {
            let snap = snapshot_of(env, vm, "s1").await;
            let mut spec = snap.spec.clone();
            spec.memory = memory;
            spec.vm_spec.ha = ha;
            env.cluster
                .update_spec(snap.id, Some(snap.revision), snap.labels.clone(), &spec)
                .await
                .unwrap();
        }
    };
    let revert = || admin.post("/vms/web/snapshots/s1/revert", Value::Null);
    let expect_mismatch = |(status, body): (StatusCode, Value), then: &str| {
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "snapshot_mismatch", "{body}");
        let wanted = format!("set guest_watch to match the snapshot ({then}) before reverting");
        assert!(
            body["message"].as_str().unwrap().contains(&wanted),
            "{body}"
        );
    };

    // 스냅샷 때는 감시가 있었고 지금은 없다.
    set_snapshot(true, watched.clone()).await;
    expect_mismatch(revert().await, "on");
    // 지금은 감시가 있고 스냅샷 때는 없었다.
    let current = env.cluster.get::<VmSpec>(vm).unwrap().unwrap();
    let mut spec = current.spec.clone();
    spec.ha = watched.clone();
    env.cluster
        .update_spec(vm, Some(current.revision), current.labels.clone(), &spec)
        .await
        .unwrap();
    set_snapshot(true, None).await;
    expect_mismatch(revert().await, "off");
    // 같으면 되돌린다.
    set_snapshot(true, watched).await;
    let (status, body) = revert().await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
}

/// 메모리가 없는 스냅샷은 게스트 감시가 달라도 되돌린다(다시 켤 때 지금 정책으로 장치를 단다).
#[tokio::test]
async fn a_disk_only_snapshot_reverts_with_another_guest_watch() {
    let env = env().await;
    let admin = env.admin().await;
    pool(&env, vec![]).await;
    volume(&env, "root", ImageFormat::Qcow2).await;
    let vm = vm_with_disks(&admin, "web", &["root"]).await;
    admin
        .post("/vms/web/snapshots", json!({ "name": "s1" }))
        .await;
    let snap = snapshot_of(&env, vm, "s1").await;
    let mut spec = snap.spec.clone();
    assert!(!spec.memory);
    spec.vm_spec.ha = Some(VmHa {
        guest_watch: Some(GuestWatch::default()),
        ..Default::default()
    });
    env.cluster
        .update_spec(snap.id, Some(snap.revision), snap.labels.clone(), &spec)
        .await
        .unwrap();
    mark_ready(&env, snap.id).await;
    finish_tasks(&env).await;
    let (status, body) = admin
        .post("/vms/web/snapshots/s1/revert", Value::Null)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
}

/// 만들기·되돌리기·삭제 요청이 모두 `vm_busy`로 거절되는지.
async fn assert_snapshot_ops_busy(admin: &Client, why: &str) {
    let (status, body) = admin
        .post(
            "/vms/web/snapshots",
            json!({ "name": "busy", "memory": false }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{why}: {body}");
    assert_eq!(body["code"], "vm_busy", "{why}: {body}");
    let (status, body) = admin
        .post("/vms/web/snapshots/s1/revert", Value::Null)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{why}: {body}");
    assert_eq!(body["code"], "vm_busy", "{why}: {body}");
    let (status, body) = admin.delete("/vms/web/snapshots/s1").await;
    assert_eq!(status, StatusCode::CONFLICT, "{why}: {body}");
    assert_eq!(body["code"], "vm_busy", "{why}: {body}");
}

#[tokio::test]
async fn snapshot_ops_wait_for_power_changes() {
    let env = env().await;
    let admin = env.admin().await;
    pool(&env, vec![]).await;
    volume(&env, "root", ImageFormat::Qcow2).await;
    let vm = vm_with_disks(&admin, "web", &["root"]).await;
    admin
        .post("/vms/web/snapshots", json!({ "name": "s1" }))
        .await;
    mark_ready(&env, snapshot_of(&env, vm, "s1").await.id).await;
    finish_tasks(&env).await;

    // 켜라고 했지만 아직 켜지지 않았다.
    set_vm_power(&env, vm, PowerState::Running).await;
    assert_snapshot_ops_busy(&admin, "start pending").await;
    // 끄라고 했지만 아직 돌고 있다.
    set_vm_status(&env, vm, VmPhase::Running, Some(env.node)).await;
    set_vm_power(&env, vm, PowerState::Stopped).await;
    assert_snapshot_ops_busy(&admin, "stop pending").await;

    // 실행 중으로 자리 잡은 VM이라도 재시작 Task가 끝나지 않았으면 기다린다.
    set_vm_status(&env, vm, VmPhase::Running, Some(env.node)).await;
    let (status, task) = admin.post("/vms/web/actions/reboot", Value::Null).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_snapshot_ops_busy(&admin, "reboot task").await;

    finish_tasks(&env).await;
    let (status, body) = admin
        .post(
            "/vms/web/snapshots",
            json!({ "name": "s2", "memory": false }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    finish_tasks(&env).await;
    let (status, body) = admin.delete("/vms/web/snapshots/s1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
}

#[tokio::test]
async fn revert_needs_the_snapshot_volumes() {
    let env = env().await;
    let admin = env.admin().await;
    pool(&env, vec![]).await;
    volume(&env, "root", ImageFormat::Qcow2).await;
    let vm = vm_with_disks(&admin, "web", &["root"]).await;
    admin
        .post("/vms/web/snapshots", json!({ "name": "s1" }))
        .await;
    mark_ready(&env, snapshot_of(&env, vm, "s1").await.id).await;
    finish_tasks(&env).await;

    // 볼륨을 떼어 다른 VM에 붙이면 되돌릴 수 없다.
    let (_, current) = admin.get("/vms/web").await;
    let mut spec = current["spec"].clone();
    spec["disks"] = json!([]);
    let (status, body) = admin.put("/vms/web", json!({ "spec": spec }), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    vm_with_disks(&admin, "other", &["root"]).await;
    let (status, body) = admin
        .post("/vms/web/snapshots/s1/revert", Value::Null)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "volume_in_use");

    // 아직 만들고 있는 볼륨은 쓸 수 없다.
    assert_eq!(admin.delete("/vms/other").await.0, StatusCode::NO_CONTENT);
    let root = env
        .cluster
        .get_by_name::<VolumeSpec>("root")
        .unwrap()
        .unwrap();
    let mut st = root.status.clone();
    st.phase = VolumePhase::Pending;
    env.cluster
        .update_status::<VolumeSpec>(root.id, &st)
        .await
        .unwrap();
    let (status, body) = admin
        .post("/vms/web/snapshots/s1/revert", Value::Null)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "volume_not_ready");

    // 볼륨이 없어졌으면 되돌릴 수 없다.
    env.cluster
        .delete::<VolumeSpec>(root.id, None)
        .await
        .unwrap();
    let (status, body) = admin
        .post("/vms/web/snapshots/s1/revert", Value::Null)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test]
async fn snapshots_block_vm_and_volume_deletion() {
    let env = env().await;
    let admin = env.admin().await;
    pool(&env, vec![]).await;
    volume(&env, "root", ImageFormat::Qcow2).await;
    let vm = vm_with_disks(&admin, "web", &["root"]).await;
    admin
        .post("/vms/web/snapshots", json!({ "name": "s1" }))
        .await;

    let (status, body) = admin.delete("/vms/web").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "vm_has_snapshots");

    // VM에서 떼어 낸 볼륨도 스냅샷이 가리키면 지울 수 없다.
    finish_tasks(&env).await;
    let (_, current) = admin.get("/vms/web").await;
    let mut spec = current["spec"].clone();
    spec["disks"] = json!([]);
    admin.put("/vms/web", json!({ "spec": spec }), None).await;
    let (status, body) = admin.delete("/volumes/root").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "volume_in_snapshot");

    let snap = snapshot_of(&env, vm, "s1").await;
    env.cluster
        .delete::<SnapshotSpec>(snap.id, None)
        .await
        .unwrap();
    assert_eq!(admin.delete("/vms/web").await.0, StatusCode::NO_CONTENT);
    assert_eq!(admin.delete("/volumes/root").await.0, StatusCode::ACCEPTED);
}

#[tokio::test]
async fn viewers_read_snapshots_and_operators_manage_them() {
    let env = env().await;
    let admin = env.admin().await;
    let viewer = env.user("viewer", "viewer").await;
    let operator = env.user("operator", "operator").await;
    admin.post("/vms", vm_request("web")).await;

    let (status, body) = viewer
        .post("/vms/web/snapshots", json!({ "name": "s1" }))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = operator
        .post("/vms/web/snapshots", json!({ "name": "s1" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(viewer.get("/vms/web/snapshots").await.0, StatusCode::OK);
    assert_eq!(viewer.get("/vms/web/snapshots/s1").await.0, StatusCode::OK);
    assert_eq!(viewer.get("/snapshots").await.0, StatusCode::OK);
    let vm = env.cluster.get_by_name::<VmSpec>("web").unwrap().unwrap();
    mark_ready(&env, snapshot_of(&env, vm.id, "s1").await.id).await;
    for (status, _) in [
        viewer
            .post("/vms/web/snapshots/s1/revert", Value::Null)
            .await,
        viewer.delete("/vms/web/snapshots/s1").await,
    ] {
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    assert_eq!(
        operator
            .post("/vms/web/snapshots/s1/revert", Value::Null)
            .await
            .0,
        StatusCode::ACCEPTED
    );
    assert_eq!(
        operator.delete("/vms/web/snapshots/s1").await.0,
        StatusCode::ACCEPTED
    );
}

#[tokio::test]
async fn resize_only_grows_and_runs_where_the_volume_is_used() {
    let env = env().await;
    let admin = env.admin().await;
    let viewer = env.user("viewer", "viewer").await;
    let operator = env.user("operator", "operator").await;
    // 풀은 다른 노드에만 있고 볼륨 파일은 그 노드에 있다(파일 작업은 그 노드에서 한다).
    let node: Node = Resource::new(
        "n2",
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "127.0.0.1:1".into(),
            maintenance: false,
            witness: false,
            roles: None,
            gpu: None,
        },
    );
    env.cluster.create(&node).await.unwrap();
    let pool_node = node.id;
    pool(&env, vec![pool_node]).await;
    let id = volume(&env, "data", ImageFormat::Raw).await;
    let mut data = env.cluster.get::<VolumeSpec>(id).unwrap().unwrap();
    data.status.node = Some(pool_node);
    env.cluster
        .update_status::<VolumeSpec>(id, &data.status)
        .await
        .unwrap();

    // 줄이기·같은 크기와 512 배수가 아닌 크기는 받지 않는다.
    for size in [0, MIB, 2 * MIB + 1] {
        let (status, body) = admin
            .post("/volumes/data/resize", json!({ "size_bytes": size }))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["code"], "invalid_request");
    }
    let (status, _) = viewer
        .post("/volumes/data/resize", json!({ "size_bytes": 2 * MIB }))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, task) = operator
        .post("/volumes/data/resize", json!({ "size_bytes": 2 * MIB }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(
        task["spec"]["op"],
        json!({ "kind": "volume-resize", "size_bytes": 2 * MIB })
    );
    assert_eq!(task["spec"]["target"], id.to_string());
    assert_eq!(task["spec"]["node"], pool_node.to_string());

    // 배치된 적 없는 꺼진 VM이 쓰면 볼륨의 노드, 배치된 노드가 있으면 그 노드에서 한다
    // (그 VM의 스냅샷 Task와 같은 실행기의 줄에 선다).
    let vm = vm_with_disks(&admin, "web", &["data"]).await;
    let resize = || async {
        let (status, task) = admin
            .post("/volumes/data/resize", json!({ "size_bytes": 2 * MIB }))
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{task}");
        task["spec"]["node"].as_str().unwrap().to_string()
    };
    assert_eq!(resize().await, pool_node.to_string());
    let placed = Uuid::now_v7();
    set_vm_status(&env, vm, VmPhase::Stopped, Some(placed)).await;
    assert_eq!(resize().await, placed.to_string());

    // 실행 중인 VM이 쓰면 그 VM의 노드에서 한다.
    set_vm_status(&env, vm, VmPhase::Running, Some(env.node)).await;
    let (status, task) = admin
        .post("/volumes/data/resize", json!({ "size_bytes": 2 * MIB }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(task["spec"]["node"], env.node.to_string());

    // 켜는 중이거나(원하는 상태가 켜짐인데 아직 멈춤·시작 중) 끄는 중인 VM의 디스크는 409다.
    // 꺼진 VM으로 보고 저장소로 늘리면 그동안 시작한 QEMU가 늘리는 중인 볼륨을 열 수 있다.
    for phase in [VmPhase::Stopped, VmPhase::Starting, VmPhase::Stopping] {
        set_vm_status(&env, vm, phase, Some(env.node)).await;
        if phase == VmPhase::Stopped {
            set_vm_power(&env, vm, PowerState::Running).await;
        }
        let (status, body) = admin
            .post("/volumes/data/resize", json!({ "size_bytes": 2 * MIB }))
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{phase:?}: {body}");
        assert_eq!(body["code"], "vm_busy");
    }

    // 끈 뒤 다른 노드로 옮겼으면 디스크를 다음에 쓸 그 노드에서 한다.
    set_vm_status(&env, vm, VmPhase::Stopped, Some(env.node)).await;
    let moved = Uuid::now_v7();
    let current = env.cluster.get::<VmSpec>(vm).unwrap().unwrap();
    let spec = VmSpec {
        node: Some(moved),
        ..current.spec.clone()
    };
    env.cluster
        .update_spec(vm, Some(current.revision), current.labels.clone(), &spec)
        .await
        .unwrap();
    assert_eq!(resize().await, moved.to_string());

    let (status, _) = admin
        .post("/volumes/missing/resize", json!({ "size_bytes": 2 * MIB }))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn tasks_run_where_the_vm_disks_will_be_used() {
    let env = env().await;
    let admin = env.admin().await;
    pool(&env, vec![]).await;
    let (a, b) = (Uuid::now_v7(), Uuid::now_v7());

    // 꺼진 VM을 A에서 B로 옮겼다. 디스크는 다음에 B에서 쓰이므로 B에서 한다.
    volume(&env, "root", ImageFormat::Qcow2).await;
    let moved = vm_with_disks(&admin, "moved", &["root"]).await;
    set_vm_status(&env, moved, VmPhase::Stopped, Some(a)).await;
    let vm = env.cluster.get::<VmSpec>(moved).unwrap().unwrap();
    let spec = VmSpec {
        node: Some(b),
        ..vm.spec.clone()
    };
    env.cluster
        .update_spec(moved, Some(vm.revision), vm.labels.clone(), &spec)
        .await
        .unwrap();
    let (status, task) = admin
        .post("/vms/moved/snapshots", json!({ "name": "s" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(task["spec"]["node"], b.to_string());

    // 배치된 적 없는 VM은 첫 디스크 볼륨이 있는 노드에서 한다.
    let data = volume(&env, "data", ImageFormat::Qcow2).await;
    let mut on_a = env.cluster.get::<VolumeSpec>(data).unwrap().unwrap();
    on_a.status.node = Some(a);
    env.cluster
        .update_status::<VolumeSpec>(data, &on_a.status)
        .await
        .unwrap();
    vm_with_disks(&admin, "new", &["data"]).await;
    let (status, task) = admin
        .post("/vms/new/snapshots", json!({ "name": "s" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(task["spec"]["node"], a.to_string());

    // 공유 풀이면 볼륨을 만든 노드가 아니라 풀을 쓸 수 있는 노드(이 노드)에서 한다.
    let pool = env
        .cluster
        .get_by_name::<StoragePoolSpec>("local")
        .unwrap()
        .unwrap();
    let spec = StoragePoolSpec {
        shared: true,
        ..pool.spec.clone()
    };
    env.cluster
        .update_spec(pool.id, Some(pool.revision), pool.labels.clone(), &spec)
        .await
        .unwrap();
    let (status, task) = admin
        .post("/vms/new/snapshots", json!({ "name": "s2" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(task["spec"]["node"], env.node.to_string());
}

/// GPU VM(계획 94-4)은 메모리 스냅샷을 찍지 않고(디스크만은 됨) 메모리 스냅샷으로 되돌리지 않는다: 409
/// `gpu_state_not_savable`.
#[tokio::test]
async fn gpu_vms_keep_no_memory_state() {
    let env = env().await;
    let admin = env.admin().await;
    pool(&env, vec![]).await;
    volume(&env, "root", ImageFormat::Qcow2).await;
    let vm = vm_with_disks(&admin, "web", &["root"]).await;
    admin
        .post("/vms/web/snapshots", json!({ "name": "s1" }))
        .await;
    let snap = snapshot_of(&env, vm, "s1").await;
    mark_ready(&env, snap.id).await;
    finish_tasks(&env).await;
    let current = env.cluster.get::<VmSpec>(vm).unwrap().unwrap();
    let mut spec = current.spec.clone();
    spec.gpus = vec![orbivisor_types::gpu::GpuRequest::new("l40s")];
    env.cluster
        .update_spec(vm, Some(current.revision), current.labels.clone(), &spec)
        .await
        .unwrap();
    set_vm_status(&env, vm, VmPhase::Running, Some(env.node)).await;

    let (status, body) = admin
        .post("/vms/web/snapshots", json!({ "name": "m", "memory": true }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "gpu_state_not_savable", "{body}");
    // 메모리를 말하지 않으면 실행 중이어도 디스크만 담는다.
    let (status, body) = admin
        .post("/vms/web/snapshots", json!({ "name": "d" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert!(!snapshot_of(&env, vm, "d").await.spec.memory);
    finish_tasks(&env).await;
    set_vm_status(&env, vm, VmPhase::Stopped, Some(env.node)).await;

    // 메모리 스냅샷(GPU를 붙이기 전에 찍음)으로 되돌리기도 막는다. 디스크만 스냅샷은 된다.
    let snap = snapshot_of(&env, vm, "s1").await;
    let mut s = snap.spec.clone();
    s.memory = true;
    env.cluster
        .update_spec(snap.id, Some(snap.revision), snap.labels.clone(), &s)
        .await
        .unwrap();
    let (status, body) = admin
        .post("/vms/web/snapshots/s1/revert", Value::Null)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "gpu_state_not_savable", "{body}");
    let snap = snapshot_of(&env, vm, "s1").await;
    let mut s = snap.spec.clone();
    s.memory = false;
    env.cluster
        .update_spec(snap.id, Some(snap.revision), snap.labels.clone(), &s)
        .await
        .unwrap();
    let (status, body) = admin
        .post("/vms/web/snapshots/s1/revert", Value::Null)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
}

/// 기밀 VM(계획 106 §6)도 메모리 스냅샷을 찍지 않고(디스크만은 됨) 메모리 스냅샷으로 되돌리지 않는다: 409
/// `confidential_state_not_savable`.
#[tokio::test]
async fn confidential_vms_keep_no_memory_state() {
    let env = env().await;
    let admin = env.admin().await;
    pool(&env, vec![]).await;
    volume(&env, "root", ImageFormat::Qcow2).await;
    let vm = vm_with_disks(&admin, "web", &["root"]).await;
    admin
        .post("/vms/web/snapshots", json!({ "name": "s1" }))
        .await;
    let snap = snapshot_of(&env, vm, "s1").await;
    mark_ready(&env, snap.id).await;
    finish_tasks(&env).await;
    let current = env.cluster.get::<VmSpec>(vm).unwrap().unwrap();
    let mut spec = current.spec.clone();
    spec.confidential = Some(orbivisor_types::cvm::CvmTech::SevSnp);
    env.cluster
        .update_spec(vm, Some(current.revision), current.labels.clone(), &spec)
        .await
        .unwrap();
    set_vm_status(&env, vm, VmPhase::Running, Some(env.node)).await;

    let (status, body) = admin
        .post("/vms/web/snapshots", json!({ "name": "m", "memory": true }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "confidential_state_not_savable", "{body}");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("take a snapshot without memory"),
        "{body}"
    );
    // 메모리를 말하지 않으면 실행 중이어도 디스크만 담는다.
    let (status, body) = admin
        .post("/vms/web/snapshots", json!({ "name": "d" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert!(!snapshot_of(&env, vm, "d").await.spec.memory);
    finish_tasks(&env).await;
    set_vm_status(&env, vm, VmPhase::Stopped, Some(env.node)).await;

    // 메모리 스냅샷(기밀로 바꾸기 전에 찍음)으로 되돌리기도 막는다.
    let snap = snapshot_of(&env, vm, "s1").await;
    let mut s = snap.spec.clone();
    s.memory = true;
    env.cluster
        .update_spec(snap.id, Some(snap.revision), snap.labels.clone(), &s)
        .await
        .unwrap();
    let (status, body) = admin
        .post("/vms/web/snapshots/s1/revert", Value::Null)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "confidential_state_not_savable", "{body}");
}
