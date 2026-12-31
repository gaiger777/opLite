//! 라이브 클러스터 사이 옮기기 Task(계획 90-7): 두 `Env`(원본 A·대상 B, MockHypervisor·FakeStorage). 복사 모드 성공(대상이
//! 유닉스 소켓으로 받고 원본이 통로 소켓으로 미러·마이그레이션, 확정 뒤 원본 기록·복사한 원본 지움, 대상 reconciler가 이어서
//! 실행), 같은 저장소 모드(어느 쪽도 `delete_volume` 없음), 디스크 실패 되돌림(원본 계속·대상 기록 없음), `resolve`(확정·
//! 되돌림·모름·강제), 원본 opld 다시 뜸(중단된 Task의 정리가 대상에 물어 잇거나 되돌림), `/fleet/moves`.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Env, FakeStorage, TlsServer, WAIT, mark_pool_ready, set_pool_state, vm_request};
use orbivisor_driver::DriverError;
use orbivisor_types::cpu::NodeCpu;
use orbivisor_types::fleet_move::{FleetMove, FleetMoveState};
use orbivisor_types::node::{NodeSpec, PoolState};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::{Volume, VolumePhase, VolumeSpec};
use orbivisor_types::task::{TaskOp, TaskSpec, TaskState, TaskStatus};
use orbivisor_types::vm::{Vm, VmPhase, VmSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

/// 같은 저장소 모드에서 두 클러스터의 RBD 풀이 놓인 Ceph 클러스터
const CEPH_FSID: &str = "6f1c1a52-0000-4000-8000-000000000090";

async fn set_cpu(env: &Env) {
    let mut n = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    n.status.cpu = Some(NodeCpu {
        catalog: String::new(),
        qemu: orbivisor_driver::mock::MOCK_QEMU_VERSION.into(),
        accel: "tcg".into(),
        vendor: None,
        model_id: None,
        probed_at: 1,
        error: None,
    });
    env.cluster
        .update_status::<NodeSpec>(env.node, &n.status)
        .await
        .unwrap();
}

async fn until(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

struct Pair {
    a: Env,
    a_storage: Arc<FakeStorage>,
    b: Env,
    b_storage: Arc<FakeStorage>,
    _b_server: TlsServer,
    _a_server: Option<TlsServer>,
}

/// 원격 `name`(→ `target`)을 `on`에 등록한다.
async fn register(on: &Env, name: &str, target: &Env, server: &TlsServer) {
    let token = target.admin().await.token.unwrap();
    let (status, body) = on
        .admin()
        .await
        .post(
            "/remotes",
            json!({
                "name": name, "url": server.url, "ca_fingerprint": target.ca_fingerprint(),
                "token": token
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// 두 클러스터 모두에 풀 `pool`(`backend`), 원본에 그 풀의 볼륨 `web-root`(이 노드, 준비됨)와 그것을 디스크로 쓰는 실행 중
/// VM `web`. `shared`면 대상이 원본을 원격으로 등록하고 두 노드가 풀의 Ceph fsid를 같게 알린다(같은 저장소 판정의 조건 —
/// 설계 §13·§8.4).
async fn pair(backend: Value, shared: bool) -> (Pair, Uuid, Uuid) {
    let a_storage = Arc::new(FakeStorage::default());
    // 원본 reconciler도 같은 가짜 저장소로 디스크를 켠다(실제 저장소를 건드리지 않는다).
    let rc_storage = a_storage.clone();
    let mut a = Env::start_with(
        move |rc| rc.storage = rc_storage as Arc<dyn orbivisor_driver::Storage>,
        |_| async {},
    )
    .await;
    a.start_runner_with(a_storage.clone()).await;
    set_cpu(&a).await;
    let b_storage = Arc::new(FakeStorage::default());
    let b = common::fleet_target(b_storage.clone()).await;
    set_cpu(&b).await;
    let b_server = b.serve_tls().await;
    register(&a, "b", &b, &b_server).await;
    let a_server = if shared {
        let s = a.serve_tls().await;
        register(&b, "a", &a, &s).await;
        Some(s)
    } else {
        None
    };
    for env in [&a, &b] {
        let (status, body) = env
            .admin()
            .await
            .post(
                "/storage-pools",
                json!({ "name": "store", "spec": { "backend": backend.clone() } }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        if shared {
            let state = PoolState {
                ready: true,
                ceph_fsid: Some(CEPH_FSID.into()),
                ..Default::default()
            };
            set_pool_state(&env.cluster, env.node, "store", state).await;
        } else {
            mark_pool_ready(&env.cluster, env.node, "store").await;
        }
    }
    let mut volume: Volume = Resource::new(
        "web-root",
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: "store".into(),
            size_bytes: 1 << 20,
            // RBD 볼륨은 raw다.
            format: if shared {
                ImageFormat::Raw
            } else {
                ImageFormat::Qcow2
            },
            content: Default::default(),
            base: None,
            replica_of: None,
        },
    );
    volume.status.node = Some(a.node);
    volume.status.phase = VolumePhase::Ready;
    a.cluster.create(&volume).await.unwrap();
    a.cluster
        .update_status::<VolumeSpec>(volume.id, &volume.status)
        .await
        .unwrap();
    a_storage.place(volume.id, 1 << 20);
    if shared {
        // 같은 이미지가 대상 노드에서도 보인다.
        b_storage.place(volume.id, 1 << 20);
    }
    let mut req = vm_request("web");
    req["spec"]["power"] = json!("running");
    req["spec"]["disks"] = json!([{ "volume": "web-root", "bus": "virtio-blk" }]);
    let (status, vm) = a.admin().await.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let id: Uuid = serde_json::from_value(vm["id"].clone()).unwrap();
    let cluster = a.cluster.clone();
    until("the source VM to run", || {
        cluster
            .get::<VmSpec>(id)
            .unwrap()
            .is_some_and(|v| v.status.phase == VmPhase::Running)
    })
    .await;
    (
        Pair {
            a,
            a_storage,
            b,
            b_storage,
            _b_server: b_server,
            _a_server: a_server,
        },
        id,
        volume.id,
    )
}

fn dir_backend(env_dir: &std::path::Path) -> Value {
    json!({ "kind": "dir", "path": env_dir.join("store") })
}

async fn start_move(p: &Pair) -> Value {
    let (status, task) =
        p.a.admin()
            .await
            .post("/vms/web/fleet-migrate", json!({ "remote": "b" }))
            .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    task
}

/// 복사 모드: 원본이 통로 소켓(`nbd`·`migration`)으로 미러·마이그레이션하고, 대상이 `fleet-in/<vm>`에서 받고, 확정 뒤 대상
/// VM이 이어서 실행되고 원본 클러스터에는 VM·볼륨 기록과 복사한 원본이 남지 않는다. `/fleet/moves`에 끝난 줄.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_running_vm_moves_live_with_its_disk_copied() {
    let dir = tempfile::TempDir::new().unwrap();
    let (p, vm, volume) = pair(dir_backend(dir.path()), false).await;
    let task = start_move(&p).await;
    // 옮기는 동안 원본은 잠긴다.
    let mark = p.a.cluster.get::<VmSpec>(vm).unwrap().map(|v| v.status);
    if let Some(s) = mark.filter(|s| s.fleet_move.is_some()) {
        assert_eq!(s.phase, VmPhase::Migrating);
    }
    let done = p.a.admin().await.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");

    // 원본: 통로 소켓으로 미러·마이그레이션(TLS 없음)
    let mirrors = p.a.hv.mirrors();
    let (_, targets) = mirrors.iter().find(|(id, _)| *id == vm).expect("mirrored");
    assert_eq!(targets.len(), 1);
    assert!(
        targets[0].host.ends_with("/nbd.sock"),
        "{}",
        targets[0].host
    );
    assert!(targets[0].tls_hostname.is_empty());
    let migrations = p.a.hv.migrations();
    let (_, target) = migrations.iter().find(|(id, _)| *id == vm).unwrap();
    assert!(target.host.ends_with("/migration.sock"), "{}", target.host);
    // 대상: fleet-in/<vm>에서 받았다.
    let listen = p.b.hv.incoming_listen(vm).expect("received");
    assert!(listen.ends_with(&format!("fleet-in/{vm}")), "{listen}");

    // 원본 클러스터에서 사라짐, 복사한 원본 지움
    assert!(p.a.cluster.get::<VmSpec>(vm).unwrap().is_none());
    assert!(p.a.cluster.get::<VolumeSpec>(volume).unwrap().is_none());
    let a_storage = p.a_storage.clone();
    until("the source copy to be deleted", || {
        a_storage.deleted().contains(&volume)
    })
    .await;
    // 대상: 확정·같은 id·이어서 실행
    let got = p.b.cluster.get::<VmSpec>(vm).unwrap().unwrap();
    assert!(got.status.incoming.is_none());
    assert_eq!(got.spec.node, Some(p.b.node));
    let v = p.b.cluster.get::<VolumeSpec>(volume).unwrap().unwrap();
    assert!(!v.status.incoming);
    let b = p.b.cluster.clone();
    until("the moved VM to run in the target cluster", || {
        b.get::<VmSpec>(vm)
            .unwrap()
            .is_some_and(|v| v.status.phase == VmPhase::Running)
    })
    .await;
    assert!(p.b_storage.deleted().is_empty());

    // 끝난 옮기기
    let (status, moves) = p.a.admin().await.get("/fleet/moves").await;
    assert_eq!(status, StatusCode::OK, "{moves}");
    assert_eq!(moves[0]["vm"], vm.to_string(), "{moves}");
    assert_eq!(moves[0]["direction"], "out");
    assert_eq!(moves[0]["state"], "succeeded");
    assert_eq!(moves[0]["name"], "web");
}

/// 같은 저장소 모드(같은 RBD 정체, 대상이 원본을 원격으로 앎): 디스크를 복사하지 않고(미러 없음) 어느 쪽도 그 이미지를 지우지
/// 않는다. 원본 클러스터의 볼륨 기록만 사라지고 대상은 같은 볼륨 id를 쓴다. NFS가 아니라 RBD인 것은 NFS 디스크의 위치가
/// 실제 마운트(`/proc/self/mountinfo`)를 요구해 시험에서 VM을 띄울 수 없어서다(RBD 위치는 이미지 이름뿐 — NFS 정체는
/// `pool_identity` 단위 시험).
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "opld uses RBD pools only on Linux (the reconciler refuses them elsewhere)"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_shared_storage_mode_never_deletes_the_image() {
    let backend = json!({ "kind": "rbd", "pool": "vms" });
    let (p, vm, volume) = pair(backend, true).await;
    let task = start_move(&p).await;
    let done = p.a.admin().await.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert!(
        p.a.hv.mirrors().iter().all(|(id, _)| *id != vm),
        "a shared disk is not copied"
    );
    assert!(p.a.cluster.get::<VolumeSpec>(volume).unwrap().is_none());
    assert!(p.b.cluster.get::<VolumeSpec>(volume).unwrap().is_some());
    // 원본 정리·청소가 돈 뒤에도 지우지 않는다.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!p.a_storage.deleted().contains(&volume));
    assert!(!p.b_storage.deleted().contains(&volume));
}

/// 디스크 복사가 실패하면 되돌린다: 원본은 계속 돌고(표시 지움·`Running`), 대상 예약은 사라진다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_disk_copy_rolls_back() {
    let dir = tempfile::TempDir::new().unwrap();
    let (p, vm, volume) = pair(dir_backend(dir.path()), false).await;
    p.a.hv
        .fail_next_mirror(DriverError::Migration("the tunnel closed".into()));
    let task = start_move(&p).await;
    let done = p.a.admin().await.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "failed", "{done}");
    assert!(
        done["status"]["error"]
            .as_str()
            .unwrap()
            .contains("the tunnel closed"),
        "{done}"
    );
    let a = p.a.cluster.clone();
    until("the source to be released", || {
        a.get::<VmSpec>(vm)
            .unwrap()
            .is_some_and(|v| v.status.fleet_move.is_none() && v.status.phase == VmPhase::Running)
    })
    .await;
    let b = p.b.cluster.clone();
    until("the reservation to be rolled back", || {
        b.get::<VmSpec>(vm).unwrap().is_none()
    })
    .await;
    assert!(p.a.cluster.get::<VolumeSpec>(volume).unwrap().is_some());
    assert!(!p.a_storage.deleted().contains(&volume));
}

/// 대상에 VM `vm`이 확정된 모습(같은 id, 예약 없음)을 만든다.
async fn committed_on(env: &Env, vm: Uuid) {
    let spec: VmSpec = serde_json::from_value(vm_request("web")["spec"].clone()).unwrap();
    let mut rec: Vm = Resource::new("web", spec);
    rec.id = vm;
    env.cluster.create(&rec).await.unwrap();
}

/// 원본 VM에 옮기기 표시(`state`)를 쓴다.
async fn mark(env: &Env, vm: Uuid, task: Uuid, state: FleetMoveState) {
    let mut v = env.cluster.get::<VmSpec>(vm).unwrap().unwrap();
    v.status.phase = VmPhase::Migrating;
    v.status.fleet_move = Some(FleetMove {
        remote: "b".into(),
        cluster: "b".into(),
        task,
        state,
        target_node: None,
        started_at: 1,
    });
    env.cluster
        .update_status::<VmSpec>(vm, &v.status)
        .await
        .unwrap();
}

/// `resolve`: 대상이 확정했으면 원본 기록을 지우고, 예약이 없으면 표시를 지워 원본을 다시 돌리고, 대상에 닿지 않으면 409
/// `fleet_commit_unknown`이고 admin은 `keep-source`로 강제한다. 옮기는 중이 아니면 409.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn in_doubt_moves_are_resolved_by_asking_the_target() {
    let dir = tempfile::TempDir::new().unwrap();
    let (p, vm, volume) = pair(dir_backend(dir.path()), false).await;
    let admin = p.a.admin().await;
    let resolve = |body: Value| {
        let admin = &admin;
        async move { admin.post("/vms/web/fleet-migrate/resolve", body).await }
    };
    let got = resolve(json!({})).await;
    assert_eq!(got.0, StatusCode::CONFLICT, "{}", got.1);
    assert_eq!(got.1["code"], "fleet_not_in_doubt");

    // 대상에 예약이 없음 → 되돌림
    mark(&p.a, vm, Uuid::now_v7(), FleetMoveState::InDoubt).await;
    let got = resolve(json!({})).await;
    assert_eq!(got.0, StatusCode::OK, "{}", got.1);
    assert_eq!(got.1["outcome"], "rolled-back");
    let v = p.a.cluster.get::<VmSpec>(vm).unwrap().unwrap();
    assert!(v.status.fleet_move.is_none());
    assert_eq!(v.status.phase, VmPhase::Running);

    // 대상에 닿지 않음 → 409, 강제는 admin만·확인 값
    mark(&p.a, vm, Uuid::now_v7(), FleetMoveState::InDoubt).await;
    let mut r =
        p.a.cluster
            .get_by_name::<orbivisor_types::remote::RemoteSpec>("b")
            .unwrap()
            .unwrap();
    r.spec.url = "https://127.0.0.1:1".into();
    p.a.cluster
        .update_spec(r.id, None, r.labels.clone(), &r.spec)
        .await
        .unwrap();
    let got = resolve(json!({})).await;
    assert_eq!(got.0, StatusCode::CONFLICT, "{}", got.1);
    assert_eq!(got.1["code"], "fleet_commit_unknown");
    let got = resolve(json!({ "force": "yes" })).await;
    assert_eq!(got.0, StatusCode::BAD_REQUEST, "{}", got.1);
    let got = resolve(json!({ "force": "keep-source" })).await;
    assert_eq!(got.0, StatusCode::OK, "{}", got.1);
    assert_eq!(got.1["outcome"], "kept-source");
    assert!(
        p.a.cluster
            .get::<VmSpec>(vm)
            .unwrap()
            .unwrap()
            .status
            .fleet_move
            .is_none()
    );

    // 대상이 확정함 → 원본 기록 지움
    r.spec.url = p._b_server.url.clone();
    p.a.cluster
        .update_spec(r.id, None, r.labels.clone(), &r.spec)
        .await
        .unwrap();
    committed_on(&p.b, vm).await;
    mark(&p.a, vm, Uuid::now_v7(), FleetMoveState::InDoubt).await;
    let got = resolve(json!({})).await;
    assert_eq!(got.0, StatusCode::OK, "{}", got.1);
    assert_eq!(got.1["outcome"], "committed");
    assert!(p.a.cluster.get::<VmSpec>(vm).unwrap().is_none());
    assert!(p.a.cluster.get::<VolumeSpec>(volume).unwrap().is_none());
}

/// 원본 opld가 다시 뜨면 중단된 옮기기 Task의 정리가 표시의 단계대로 잇는다: 확정을 보내기 전이면 되돌리고, 보냈을 수
/// 있으면 대상에 물어 확정이면 원본 정리를 마친다. 그동안 reconciler는 표시가 있는 VM을 이어서 실행하지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restarted_source_asks_the_target_before_resuming() {
    let dir = tempfile::TempDir::new().unwrap();
    let (mut p, vm, volume) = pair(dir_backend(dir.path()), false).await;
    let remote =
        p.a.cluster
            .get_by_name::<orbivisor_types::remote::RemoteSpec>("b")
            .unwrap()
            .unwrap()
            .id;
    // 중단된 Task 하나를 만든다(실행 중으로 기록된 채 실행기가 다시 뜸).
    let a_node = p.a.node;
    let interrupted = |task: Uuid| {
        let mut t: orbivisor_types::task::Task = Resource::new(
            "",
            TaskSpec {
                op: TaskOp::VmFleetMigrate {
                    remote,
                    request: serde_json::from_value(json!({ "remote": "b" })).unwrap(),
                },
                target: vm,
                node: a_node,
            },
        );
        t.id = task;
        t.name = task.to_string();
        t.status = serde_json::from_value::<TaskStatus>(json!({ "state": "running" })).unwrap();
        t
    };

    // 확정 전(`migrating`) → 되돌림
    p.a.stop_runner().await;
    let task = Uuid::now_v7();
    mark(&p.a, vm, task, FleetMoveState::Migrating).await;
    let t = interrupted(task);
    p.a.cluster.create(&t).await.unwrap();
    p.a.cluster
        .update_status::<TaskSpec>(task, &t.status)
        .await
        .unwrap();
    p.a.start_runner_with(p.a_storage.clone()).await;
    let a = p.a.cluster.clone();
    until("the interrupted move to roll back", || {
        a.get::<VmSpec>(vm)
            .unwrap()
            .is_some_and(|v| v.status.fleet_move.is_none() && v.status.phase == VmPhase::Running)
    })
    .await;

    // 확정을 보냈을 수 있음(`committing`) + 대상이 확정함 → 원본 정리
    p.a.stop_runner().await;
    committed_on(&p.b, vm).await;
    let task = Uuid::now_v7();
    mark(&p.a, vm, task, FleetMoveState::Committing).await;
    let t = interrupted(task);
    p.a.cluster.create(&t).await.unwrap();
    p.a.cluster
        .update_status::<TaskSpec>(task, &t.status)
        .await
        .unwrap();
    p.a.start_runner_with(p.a_storage.clone()).await;
    until("the source cleanup to finish", || {
        a.get::<VmSpec>(vm).unwrap().is_none() && a.get::<VolumeSpec>(volume).unwrap().is_none()
    })
    .await;
    // 정리가 끝난 뒤 Task를 실패로 적는다(멈춘 Task는 성공으로 끝내지 않는다).
    until("the interrupted task to fail", || {
        a.get::<TaskSpec>(task)
            .unwrap()
            .is_some_and(|t| t.status.state == TaskState::Failed)
    })
    .await;
}

/// 계획 91-4 §9.4: 같은 sanlock VG를 보는 두 클러스터 사이 라이브 옮기기는 복사하지 않고 활성화만 넘긴다 — 원본이 예약 전에
/// 공유로 바꾸고(S share), 대상이 받는 QEMU 전에 공유로 켜고(T share), 확정 뒤 대상 reconciler가 배타로(T exclusive), 원본
/// 정리가 끈다(S deactivate). 어느 쪽도 LV를 지우지 않는다. 공유 LVM 위치는 Linux에서만 풀린다(macOS reconciler는 거절).
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "opld uses shared LVM pools only on Linux (the reconciler refuses them elsewhere)"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_shared_vg_hands_over_activation_without_copying() {
    use orbivisor_types::node::SharedVgState;
    let backend = json!({ "kind": "lvm-shared", "vg": "san" });
    let (p, vm, volume) = pair(backend, true).await;
    for (env, host_id) in [(&p.a, 1), (&p.b, 2)] {
        let state = PoolState {
            ready: true,
            shared_vg: Some(SharedVgState {
                uuid: "Xk3pQ2-aB1c-dE2f-gH3i-jK4l-mN5o-pQ6r7s".into(),
                lock_type: "sanlock".into(),
                host_id: Some(host_id),
            }),
            ..Default::default()
        };
        set_pool_state(&env.cluster, env.node, "store", state).await;
    }
    let task = start_move(&p).await;
    let done = p.a.admin().await.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert!(p.a.hv.mirrors().iter().all(|(id, _)| *id != vm));
    let b = p.b.cluster.clone();
    until("the moved VM to run in the target cluster", || {
        b.get::<VmSpec>(vm)
            .unwrap()
            .is_some_and(|v| v.status.phase == VmPhase::Running)
    })
    .await;
    let b_storage = p.b_storage.clone();
    until("the target to take the lv exclusively", || {
        b_storage.calls().contains(&("exclusive", volume))
    })
    .await;
    let order = |calls: Vec<(&'static str, Uuid)>| -> Vec<&'static str> {
        let mut out: Vec<&'static str> = calls
            .into_iter()
            .filter(|(c, v)| *v == volume && matches!(*c, "share" | "exclusive" | "deactivate"))
            .map(|(c, _)| c)
            .collect();
        out.dedup();
        out
    };
    let a_calls = order(p.a_storage.calls());
    assert_eq!(a_calls.first(), Some(&"share"), "{a_calls:?}");
    assert_eq!(a_calls.last(), Some(&"deactivate"), "{a_calls:?}");
    let b_calls = order(p.b_storage.calls());
    let share = b_calls.iter().position(|c| *c == "share").expect("T share");
    let exclusive = b_calls.iter().position(|c| *c == "exclusive").unwrap();
    assert!(share < exclusive, "{b_calls:?}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!p.a_storage.deleted().contains(&volume));
    assert!(!p.b_storage.deleted().contains(&volume));
}
