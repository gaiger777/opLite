//! 계획 190: 공유 LVM qcow2 디스크의 스냅샷 공간 회수 — 꺼진 VM의 스냅샷을 지우면 남은 예약까지 LV를 줄이는 Task가 저절로 만들어지고,
//! `POST /volumes/{key}/reclaim`으로 직접 청할 수도 있다. 가짜 저장소(FakeStorage)로 돈다.

mod common;

use std::sync::Arc;

use common::{Client, Env, FakeStorage, vm_request};
use orbivisor_types::node::{NodeSpec, VOLUME_RECLAIM};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::{
    PoolBackend, SnapshotReserve, StoragePoolSpec, Volume, VolumePhase, VolumeSpec, WipeMode,
    qcow2_fully_allocated, snapshot_reserve,
};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState};
use orbivisor_types::vm::{DiskSpec, VmSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

const SIZE: u64 = 1 << 30;

/// 스냅샷 `n`개를 담는 1 GiB 디스크의 예약
fn reserve(n: u32) -> u64 {
    snapshot_reserve(SnapshotReserve {
        fully_allocated: qcow2_fully_allocated(SIZE),
        snapshots_after: n,
        vmstate_bytes: 0,
    })
}

/// 공유 LVM 풀 `san`의 Ready 볼륨 `s0`(qcow2)·`raw`(raw)와 dir 풀 `local`의 `file`(qcow2), `s0`을 쓰는 꺼진 VM `web`
async fn setup(wipe: WipeMode) -> (Env, Client, Arc<FakeStorage>, Uuid) {
    let mut env = Env::start().await;
    let admin = env.admin().await;
    let storage = Arc::new(FakeStorage::default());
    let local = PoolBackend::Dir {
        path: env.dir.path().join("local"),
    };
    let san = PoolBackend::LvmShared {
        vg: "san".into(),
        iscsi: None,
        nvme: None,
    };
    for (name, backend) in [("local", local), ("san", san)] {
        let pool = Resource::new(
            name,
            StoragePoolSpec {
                shared: matches!(backend, PoolBackend::LvmShared { .. }),
                backend,
                nodes: vec![],
                backups: false,
                folder: None,
                backup_lock_days: None,
                wipe_on_delete: wipe,
            },
        );
        env.cluster.create(&pool).await.unwrap();
        env.pool_ready(name).await;
    }
    let mut id = Uuid::nil();
    for (name, pool, format) in [
        ("raw", "san", ImageFormat::Raw),
        ("file", "local", ImageFormat::Qcow2),
        ("s0", "san", ImageFormat::Qcow2),
    ] {
        let mut volume: Volume = Resource::new(
            name,
            VolumeSpec {
                shared: false,
                encryption: None,
                pool: pool.into(),
                size_bytes: SIZE,
                format,
                content: Default::default(),
                base: None,
                replica_of: None,
            },
        );
        volume.status.phase = VolumePhase::Ready;
        volume.status.node = Some(env.node);
        env.cluster.create(&volume).await.unwrap();
        storage.place(volume.id, SIZE);
        id = volume.id;
    }
    env.stop_runner().await;
    env.start_runner_with(storage.clone()).await;
    let mut body = vm_request("web");
    body["spec"]["disks"] = json!([{ "volume": "s0", "bus": "virtio-blk" }]);
    body["spec"]["power"] = json!("stopped");
    let (status, vm) = admin.post("/vms", body).await;
    assert!(status.is_success(), "{vm}");
    (env, admin, storage, id)
}

fn volume(env: &Env, id: Uuid) -> Volume {
    env.cluster.get::<VolumeSpec>(id).unwrap().unwrap()
}

/// VM `web`의 디스크를 스펙에 직접 쓰고 앞의 디스크들을 돌려준다.
async fn set_disks(env: &Env, disks: Vec<DiskSpec>) -> Vec<DiskSpec> {
    let vm = env.cluster.get_by_name::<VmSpec>("web").unwrap().unwrap();
    let spec = VmSpec {
        disks,
        ..vm.spec.clone()
    };
    env.cluster
        .update_spec(vm.id, None, vm.labels.clone(), &spec)
        .await
        .unwrap();
    vm.spec.disks
}

/// 볼륨 `id`의 회수 Task들
fn reclaims(env: &Env, id: Uuid) -> Vec<Task> {
    let (_, tasks) = env.cluster.list::<TaskSpec>().unwrap();
    tasks
        .into_iter()
        .filter(|t| t.spec.target == id && matches!(t.spec.op, TaskOp::VolumeReclaim { .. }))
        .collect()
}

/// 회수 Task `n`개가 모두 끝날 때까지 기다린다.
async fn finished(env: &Env, id: Uuid, n: usize) -> Vec<Task> {
    for _ in 0..200 {
        let tasks = reclaims(env, id);
        if tasks.len() == n && tasks.iter().all(|t| t.status.state.is_finished()) {
            return tasks;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("{:?}", reclaims(env, id));
}

async fn done(admin: &Client, (status, task): (StatusCode, Value)) -> Value {
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await
}

async fn ok(admin: &Client, got: (StatusCode, Value)) {
    let task = done(admin, got).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
}

/// 디스크만 담은 스냅샷을 찍고 그 경로를 돌려준다.
async fn snapshot(admin: &Client, name: &str) -> String {
    let body = json!({ "name": name, "memory": false });
    ok(admin, admin.post("/vms/web/snapshots", body).await).await;
    format!("/vms/web/snapshots/{name}")
}

fn refused(got: &(StatusCode, Value), status: StatusCode, code: &str) {
    assert_eq!(got.0, status, "{}", got.1);
    assert_eq!(got.1["code"], code, "{}", got.1);
}

const RECLAIM: &str = "/volumes/s0/reclaim";

/// 꺼진 VM의 스냅샷을 지우면 남은 스냅샷의 몫까지만 줄이는 Task가 저절로 돌고 볼륨 상태의 크기도 따라간다.
#[tokio::test]
async fn deleting_a_snapshot_of_a_stopped_vm_gives_its_share_back() {
    let (env, admin, storage, s0) = setup(WipeMode::None).await;
    let (a, b) = (snapshot(&admin, "a").await, snapshot(&admin, "b").await);
    assert_eq!(volume(&env, s0).status.allocated_bytes, Some(reserve(2)));

    ok(&admin, admin.delete(&a).await).await;
    let tasks = finished(&env, s0, 1).await;
    assert_eq!(tasks[0].spec.op, TaskOp::VolumeReclaim { auto: true });
    assert_eq!(tasks[0].status.error, None);
    assert_eq!(storage.reserved(s0), Some(reserve(1)));
    assert_eq!(volume(&env, s0).status.allocated_bytes, Some(reserve(1)));

    ok(&admin, admin.delete(&b).await).await;
    finished(&env, s0, 2).await;
    assert_eq!(
        storage.reclaims(),
        [
            (s0, reserve(1), WipeMode::None),
            (s0, reserve(0), WipeMode::None)
        ]
    );
    assert_eq!(volume(&env, s0).status.allocated_bytes, Some(reserve(0)));
    // 디스크 크기는 그대로다.
    assert_eq!(volume(&env, s0).spec.size_bytes, SIZE);
    refused(
        &admin.post(RECLAIM, Value::Null).await,
        StatusCode::CONFLICT,
        "nothing_to_reclaim",
    );
}

/// 볼륨 스냅샷을 지운 뒤도 같다(VM이 쓰지 않는 볼륨도).
#[tokio::test]
async fn deleting_a_volume_snapshot_gives_its_share_back() {
    let (env, admin, storage, s0) = setup(WipeMode::None).await;
    let body = json!({ "name": "v1", "volume": "s0" });
    ok(&admin, admin.post("/volume-snapshots", body).await).await;
    assert_eq!(storage.reserved(s0), Some(reserve(1)));
    ok(&admin, admin.delete("/volume-snapshots/v1").await).await;
    finished(&env, s0, 1).await;
    assert_eq!(storage.reserved(s0), Some(reserve(0)));
}

/// 켜진 VM의 스냅샷을 지우면 저절로 하지 않고 직접 청해도 409 `vm_running`이다. 끈 뒤 청하면 줄인다. 진행 중에 켜진 것은 저절로 만든
/// Task면 할 일 없이 끝난다.
#[tokio::test]
async fn a_running_vm_keeps_its_share_until_it_is_stopped() {
    let (env, admin, storage, s0) = setup(WipeMode::None).await;
    let a = snapshot(&admin, "a").await;
    // 공유 LVM 풀의 디스크는 Linux에서만 켜지므로, 디스크 없이 켠 뒤 스펙에 붙인다.
    let disks = set_disks(&env, vec![]).await;
    let started = admin.act("web", "start").await;
    assert_eq!(started["status"]["state"], "succeeded", "{started}");
    set_disks(&env, disks).await;
    ok(&admin, admin.delete(&a).await).await;
    assert!(reclaims(&env, s0).is_empty());
    refused(
        &admin.post(RECLAIM, Value::Null).await,
        StatusCode::CONFLICT,
        "vm_running",
    );
    // API가 확인한 뒤 켜졌다: 저절로 만든 것은 조용히 끝나고, 직접 청한 것은 까닭과 함께 실패한다.
    for (auto, error) in [(true, false), (false, true)] {
        let mut task: Task = Resource::new(
            "",
            TaskSpec {
                op: TaskOp::VolumeReclaim { auto },
                target: s0,
                node: env.node,
            },
        );
        task.name = task.id.to_string();
        env.cluster.create(&task).await.unwrap();
        let task = json!({ "id": task.id });
        let got = admin.wait_task(&task).await;
        let text = got["status"]["error"].as_str().unwrap_or_default();
        assert_eq!(text.contains("is running"), error, "{got}");
    }
    assert!(storage.reclaims().is_empty());

    let stopped = admin.act("web", "stop").await;
    assert_eq!(stopped["status"]["state"], "succeeded", "{stopped}");
    let got = admin.post(RECLAIM, Value::Null).await;
    assert_eq!(got.1["spec"]["op"]["auto"], false, "{}", got.1);
    ok(&admin, got).await;
    assert_eq!(storage.reserved(s0), Some(reserve(0)));
    assert_eq!(volume(&env, s0).status.allocated_bytes, Some(reserve(0)));
}

/// 회수가 실패해도 스냅샷 삭제는 성공이고, 뒤에 다시 청할 수 있다. 풀이 지우기를 켰으면 저장소에 그 방법을 넘기고 돌려준 부분을
/// 감사에 남긴다.
#[tokio::test]
async fn a_failed_reclaim_leaves_the_delete_done_and_can_be_retried() {
    let (env, admin, storage, s0) = setup(WipeMode::Discard).await;
    let a = snapshot(&admin, "a").await;
    storage.fail_reclaims(true);
    ok(&admin, admin.delete(&a).await).await;
    let tasks = finished(&env, s0, 1).await;
    let error = tasks[0].status.error.clone().unwrap();
    assert!(error.contains("cannot reclaim the space"), "{error}");
    assert_eq!(volume(&env, s0).status.allocated_bytes, Some(reserve(1)));

    storage.fail_reclaims(false);
    ok(&admin, admin.post(RECLAIM, Value::Null).await).await;
    assert_eq!(
        storage.reclaims(),
        [
            (s0, reserve(0), WipeMode::Discard),
            (s0, reserve(0), WipeMode::Discard)
        ]
    );
    for _ in 0..100 {
        let (_, log) = admin.get("/audit?limit=100").await;
        let log = log.to_string();
        if log.contains("part=reclaimed bytes=") {
            // 돌려주지 않은 앞 시도는 지우기 실패로 남기지 않는다.
            assert!(!log.contains("volume.wipe-failed"), "{log}");
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("no audit of the wiped part");
}

/// 풀이 지운 자리를 0으로 덮으면 저절로 하지 않는다(그동안 VM을 켤 수 없다). 직접 청하면 한다. 볼륨 지우기는 도는 회수가 끝나기를
/// 기다린다.
#[tokio::test]
async fn zeroing_pools_reclaim_only_when_asked_and_deletes_wait() {
    let (env, admin, storage, s0) = setup(WipeMode::Zero).await;
    let a = snapshot(&admin, "a").await;
    ok(&admin, admin.delete(&a).await).await;
    assert!(reclaims(&env, s0).is_empty());
    ok(&admin, admin.post(RECLAIM, Value::Null).await).await;
    assert_eq!(storage.reclaims(), [(s0, reserve(0), WipeMode::Zero)]);

    // 다른 노드에서 도는 회수
    set_disks(&env, vec![]).await;
    let mut other: Task = Resource::new(
        "",
        TaskSpec {
            op: TaskOp::VolumeReclaim { auto: false },
            target: s0,
            node: Uuid::now_v7(),
        },
    );
    other.name = other.id.to_string();
    other.status.state = TaskState::Running;
    env.cluster.create(&other).await.unwrap();
    let (status, delete) = admin.delete("/volumes/s0").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{delete}");
    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
    assert!(env.cluster.get::<VolumeSpec>(s0).unwrap().is_some());
    other.status.state = TaskState::Succeeded;
    env.cluster
        .update_status::<TaskSpec>(other.id, &other.status)
        .await
        .unwrap();
    let got = admin.wait_task(&delete).await;
    assert_eq!(got["status"]["state"], "succeeded", "{got}");
    assert!(env.cluster.get::<VolumeSpec>(s0).unwrap().is_none());
}

/// 공유 LVM qcow2가 아니면 400, 자료가 끝까지 있어 돌려줄 것이 없으면 직접 청한 Task는 까닭과 함께 실패한다. 옛 노드가 있으면
/// 409이고 저절로 만들지도 않는다.
#[tokio::test]
async fn reclaim_refuses_other_volumes_and_mixed_versions() {
    let (env, admin, storage, s0) = setup(WipeMode::None).await;
    for name in ["raw", "file"] {
        let got = admin
            .post(&format!("/volumes/{name}/reclaim"), Value::Null)
            .await;
        refused(&got, StatusCode::BAD_REQUEST, "invalid_request");
    }
    // 기록은 크지만 저장소가 돌려줄 것이 없다고 한다.
    let mut status = volume(&env, s0).status;
    status.allocated_bytes = Some(reserve(3));
    env.cluster
        .update_status::<VolumeSpec>(s0, &status)
        .await
        .unwrap();
    let got = done(&admin, admin.post(RECLAIM, Value::Null).await).await;
    assert_eq!(got["status"]["state"], "failed", "{got}");
    let error = got["status"]["error"].as_str().unwrap();
    assert!(error.contains("nothing to reclaim"), "{error}");

    let a = snapshot(&admin, "a").await;
    let mut node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    node.status.features.retain(|f| f != VOLUME_RECLAIM);
    env.cluster
        .update_status::<NodeSpec>(env.node, &node.status)
        .await
        .unwrap();
    let before = reclaims(&env, s0).len();
    ok(&admin, admin.delete(&a).await).await;
    assert_eq!(reclaims(&env, s0).len(), before);
    assert_eq!(storage.reserved(s0), Some(reserve(1)));
    refused(
        &admin.post(RECLAIM, Value::Null).await,
        StatusCode::CONFLICT,
        "cluster_upgrading",
    );
}
