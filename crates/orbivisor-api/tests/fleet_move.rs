//! 꺼진 채 클러스터 사이 옮기기(계획 90-8 — 설계 §9): 원본 `POST /vms/{key}/fleet-move`(미리 보기·`shutdown`·Task
//! `vm-fleet-move`)가 대상에 예약하고 통로 채널 `nbd:<i>`로 디스크를 대상 노드의 쓰기 NBD 내보내기에 쓰고, 확정한 뒤 원본을
//! 정리한다. 두 클러스터 모두 `FakeStorage`(같은 프로세스 NBD — `qemu-img`·`qemu-nbd` 없이)와 MockHypervisor다. 대상의 QEMU
//! 판이 달라 라이브는 막혀도 꺼서는 옮겨지고, 같은 저장소 모드는 복사·지우기가 없으며, 디스크 중간 실패는 되돌린다(원본에
//! 남고 대상의 반쯤 받은 볼륨은 치운다). `start`면 대상에서 켜고, 켜지 못해도 옮기기는 성공(경고).

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Client, Env, FakeStorage, TlsServer, WAIT, mark_pool_ready, vm_request};
use orbivisor_api::FleetTunnels;
use orbivisor_types::cpu::NodeCpu;
use orbivisor_types::node::NodeSpec;
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec, VolumePhase, VolumeSpec};
use orbivisor_types::vm::{PowerState, VmPhase, VmSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tempfile::TempDir;
use uuid::Uuid;

const MIB: usize = 1 << 20;

fn code(got: &(StatusCode, Value), status: StatusCode, code: &str) {
    assert_eq!(got.0, status, "{}", got.1);
    assert_eq!(got.1["code"], code, "{}", got.1);
}

async fn until(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// 노드가 알린 CPU(QEMU 판을 일부러 다르게 — 라이브는 막히고 꺼서는 된다)
async fn set_cpu(env: &Env, qemu: &str) {
    let mut n = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    n.status.cpu = Some(NodeCpu {
        catalog: String::new(),
        qemu: qemu.into(),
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

/// 풀 `name`(dir 또는 같은 NFS 내보내기)을 저장소에 직접 만들고 이 노드에서 준비됐다고 적는다.
async fn pool(env: &Env, name: &str, nfs: bool) {
    let backend = if nfs {
        PoolBackend::Nfs {
            server: "nas.example".into(),
            export: "/vms".into(),
            options: None,
        }
    } else {
        let path = env.dir.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        PoolBackend::Dir { path }
    };
    let pool = Resource::new(
        name,
        StoragePoolSpec {
            backend,
            nodes: vec![],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    env.cluster.create(&pool).await.unwrap();
    mark_pool_ready(&env.cluster, env.node, name).await;
}

/// 0인 1 MiB 조각과 무늬 조각이 섞인 디스크 내용
fn content(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| {
            if (i / MIB) % 2 == 1 {
                0
            } else {
                (i % 251) as u8 + 1
            }
        })
        .collect()
}

struct Pair {
    src: Env,
    dst: Env,
    admin: Client,
    src_storage: Arc<FakeStorage>,
    dst_storage: Arc<FakeStorage>,
    disk: Uuid,
    data: Vec<u8>,
    _tls: TlsServer,
    _run: TempDir,
}

/// 원본 클러스터(VM `web` — 디스크 `web-root` 하나, 풀 `local`, 원격 `b` 등록)와 대상 클러스터(풀 `local`, 다른 QEMU 판).
/// `nfs`면 두 클러스터의 풀이 같은 NFS 내보내기이고 대상이 원본을 원격으로 등록한다(같은 저장소 모드). `tweak`은 대상 HTTPS
/// 앞에 끼운다(켜기 실패 흉내).
async fn pair(nfs: bool, tweak: impl FnOnce(axum::Router) -> axum::Router) -> Pair {
    // 대상: 받는 소켓은 짧은 디렉터리(macOS 소켓 경로 한도)
    let run = tempfile::Builder::new()
        .prefix("ofm")
        .tempdir_in("/tmp")
        .unwrap();
    let dir = run.path().to_path_buf();
    let mut dst = Env::start_with_state(move |s| {
        s.fleet_tunnels = Arc::new(FleetTunnels::new(s.cluster.clone(), s.node, dir));
    })
    .await;
    let dst_storage = Arc::new(FakeStorage::default());
    dst_storage.enable_sources();
    dst.stop_runner().await;
    dst.start_runner_with(dst_storage.clone()).await;
    set_cpu(&dst, "9.2.0").await;
    pool(&dst, "local", nfs).await;
    let tls = dst.serve_tls_with(tweak).await;

    let mut src = Env::start().await;
    set_cpu(&src, "8.2.0").await;
    pool(&src, "local", nfs).await;
    let src_storage = Arc::new(FakeStorage::default());
    src_storage.enable_sources();
    let data = content(4 * MIB);
    let mut v = Resource::new(
        "web-root",
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: "local".into(),
            size_bytes: data.len() as u64,
            format: ImageFormat::Qcow2,
            content: Default::default(),
            base: None,
            replica_of: None,
        },
    );
    src.cluster.create(&v).await.unwrap();
    v.status.phase = VolumePhase::Ready;
    v.status.node = (!nfs).then_some(src.node);
    src.cluster
        .update_status::<VolumeSpec>(v.id, &v.status)
        .await
        .unwrap();
    src_storage.seed(v.id, data.clone());
    src.stop_runner().await;
    src.start_runner_with(src_storage.clone()).await;

    let admin = src.admin().await;
    let token = dst.admin().await.token.unwrap();
    let (status, body) = admin
        .post(
            "/remotes",
            json!({
                "name": "b", "url": tls.url, "ca_fingerprint": dst.ca_fingerprint(),
                "token": token
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    if nfs {
        // 대상이 원본을 원격으로 알아야 같은 저장소를 믿는다(설계 §13).
        let src_tls = src.serve_tls().await;
        let src_token = src.admin().await.token.unwrap();
        let (status, body) = dst
            .admin()
            .await
            .post(
                "/remotes",
                json!({
                    "name": "a", "url": src_tls.url, "ca_fingerprint": src.ca_fingerprint(),
                    "token": src_token
                }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        std::mem::forget(src_tls);
    }
    let mut req = vm_request("web");
    req["spec"]["disks"] = json!([{ "volume": "web-root", "bus": "virtio-blk" }]);
    req["spec"]["nics"] =
        json!([{ "network": "user", "model": "virtio", "mac": "52:54:00:12:34:56" }]);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    Pair {
        src,
        dst,
        admin,
        src_storage,
        dst_storage,
        disk: v.id,
        data,
        _tls: tls,
        _run: run,
    }
}

fn src_vm(p: &Pair) -> Option<orbivisor_types::vm::Vm> {
    p.src.cluster.get_by_name::<VmSpec>("web").unwrap()
}

async fn start_move(p: &Pair, query: &str, body: Value) -> Value {
    let (status, task) = p
        .admin
        .post(&format!("/vms/web/fleet-move{query}"), body)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(task["spec"]["op"]["kind"], "vm-fleet-move", "{task}");
    task
}

/// 옮기기를 시작해 실패할 때까지 기다리고 그 까닭을 돌려준다.
async fn failed_move(p: &Pair, body: Value) -> String {
    let task = start_move(p, "", body).await;
    let path = format!("/tasks/{}", task["id"].as_str().unwrap());
    let deadline = Instant::now() + WAIT;
    loop {
        let (_, t) = p.admin.get(&path).await;
        if t["status"]["state"] == "failed" {
            return t["status"]["error"].as_str().unwrap().to_string();
        }
        assert!(t["status"]["state"] != "succeeded", "{t}");
        assert!(Instant::now() < deadline, "the move did not fail: {t}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// 다른 QEMU 판인 대상: 켜진 VM의 라이브 미리 보기는 대상이 막고(`migration_incompatible`), 꺼서 옮기기는 켜진 VM을 409
/// `vm_running`으로 막다가 `shutdown=true`면 끄고 옮긴다. 대상에는 같은 id·MAC의 꺼진 VM과 같은 내용의 볼륨이 생기고(0 조각은
/// 쓰지 않음), 원본에는 VM·볼륨 기록과 원본 이미지가 남지 않는다. `start`면 대상에서 켠다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stopped_move_copies_the_disk_and_commits_on_another_qemu() {
    let p = pair(false, |app| app).await;
    let id = src_vm(&p).unwrap().id;
    let (status, body) = p.admin.post("/vms/web/actions/start", Value::Null).await;
    assert!(status.is_success(), "{body}");
    if body["id"].is_string() {
        p.admin.wait_task(&body).await;
    }
    until("the source VM to run", || {
        src_vm(&p).is_some_and(|v| v.status.phase == VmPhase::Running)
    })
    .await;
    let got = p
        .admin
        .post(
            "/vms/web/fleet-migrate?dry_run=true",
            json!({ "remote": "b" }),
        )
        .await;
    code(&got, StatusCode::CONFLICT, "remote_rejected");
    assert_eq!(
        got.1["details"]["code"], "migration_incompatible",
        "{}",
        got.1
    );
    code(
        &p.admin
            .post("/vms/web/fleet-move", json!({ "remote": "b" }))
            .await,
        StatusCode::CONFLICT,
        "vm_running",
    );
    // 미리 보기: 디스크 복사, 대상에 아무것도 쓰지 않음
    let (status, preview) = p
        .admin
        .post(
            "/vms/web/fleet-move?dry_run=true&shutdown=true",
            json!({ "remote": "b" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["disks"][0]["mode"], "copy", "{preview}");
    assert_eq!(preview["target_node"], p.dst.node.to_string());
    assert!(p.dst.cluster.get::<VmSpec>(id).unwrap().is_none());
    assert_eq!(src_vm(&p).unwrap().spec.power, PowerState::Running);
    // `force_cpu`는 라이브만
    let got = p
        .admin
        .post(
            "/vms/web/fleet-move?shutdown=true",
            json!({ "remote": "b", "force_cpu": true }),
        )
        .await;
    assert_eq!(got.0, StatusCode::BAD_REQUEST, "{}", got.1);

    let task = start_move(
        &p,
        "?shutdown=true",
        json!({ "remote": "b", "start": true }),
    )
    .await;
    // 옮기는 동안 VM은 붙잡힌다(다른 동작 409)
    let done = p.admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");

    // 원본: 기록·이미지 없음
    assert!(src_vm(&p).is_none());
    assert!(p.src.cluster.get::<VolumeSpec>(p.disk).unwrap().is_none());
    assert_eq!(p.src_storage.deleted(), [p.disk]);
    assert_eq!(p.src_storage.nbd_writes(), [p.disk]);
    // 대상: 같은 id·MAC, 확정됨, 같은 내용
    let vm = p.dst.cluster.get::<VmSpec>(id).unwrap().unwrap();
    assert!(vm.status.incoming.is_none());
    assert_eq!(
        vm.spec.nics[0].mac.unwrap().to_string(),
        "52:54:00:12:34:56"
    );
    let vol = p.dst.cluster.get::<VolumeSpec>(p.disk).unwrap().unwrap();
    assert!(!vol.status.incoming);
    assert_eq!(p.dst_storage.contents(p.disk).unwrap(), p.data);
    // `start`: 대상이 켠다
    let dst = p.dst.cluster.clone();
    until("the moved VM to start on the target", || {
        dst.get::<VmSpec>(id)
            .unwrap()
            .is_some_and(|v| v.spec.power == PowerState::Running)
    })
    .await;
    // 감사(원본 쪽)
    let deadline = Instant::now() + WAIT;
    loop {
        let (status, audit) = p.admin.get("/audit").await;
        assert_eq!(status, StatusCode::OK, "{audit}");
        if audit.to_string().contains("vm.fleet_move.out") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no vm.fleet_move.out audit: {audit}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// 같은 저장소 모드(두 클러스터가 같은 NFS 내보내기·서로 원격): 복사하지 않고(`nbd` 쓰기 없음) 원본은 기록만 지운다 — 어떤
/// 길에서도 이미지를 지우지 않는다. 대상이 켜기를 거절하면 옮기기는 성공하고 경고를 남긴다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_storage_moves_without_copying_and_a_failed_start_warns() {
    let p = pair(true, |app| {
        app.layer(axum::middleware::from_fn(
            |req: axum::extract::Request, next: axum::middleware::Next| async move {
                if req.uri().path().ends_with("/actions/start") {
                    return axum::response::IntoResponse::into_response((
                        StatusCode::CONFLICT,
                        axum::Json(json!({ "code": "quota_exceeded", "message": "no room" })),
                    ));
                }
                next.run(req).await
            },
        ))
    })
    .await;
    let id = src_vm(&p).unwrap().id;
    let (status, preview) = p
        .admin
        .post("/vms/web/fleet-move?dry_run=true", json!({ "remote": "b" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["disks"][0]["mode"], "shared", "{preview}");

    let task = start_move(&p, "", json!({ "remote": "b", "start": true })).await;
    let done = p.admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    let warning = done["status"]["error"].as_str().unwrap_or_default();
    assert!(warning.contains("did not start"), "{done}");
    assert!(src_vm(&p).is_none());
    assert!(p.src.cluster.get::<VolumeSpec>(p.disk).unwrap().is_none());
    assert!(p.src_storage.deleted().is_empty());
    assert!(p.src_storage.nbd_writes().is_empty());
    assert!(p.dst_storage.deleted().is_empty());
    let vm = p.dst.cluster.get::<VmSpec>(id).unwrap().unwrap();
    assert!(vm.status.incoming.is_none());
    assert_eq!(vm.spec.power, PowerState::Stopped);
}

/// 디스크를 반쯤 쓰다 끊기면 Task가 실패하고 되돌린다: 원본 VM은 꺼진 채 남고(표시 지움, 다시 옮길 수 있음), 대상은 예약을
/// 지우고 반쯤 받은 볼륨 이미지를 치운다. 다시 옮기면 된다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_copy_rolls_back_and_can_be_retried() {
    let p = pair(false, |app| app).await;
    let id = src_vm(&p).unwrap().id;
    p.src_storage.fail_nbd_writes(1);
    let task = start_move(&p, "", json!({ "remote": "b" })).await;
    let task_id = task["id"].as_str().unwrap().to_string();
    let deadline = Instant::now() + WAIT;
    let failed = loop {
        let (_, t) = p.admin.get(&format!("/tasks/{task_id}")).await;
        if t["status"]["state"] == "failed" {
            break t;
        }
        assert!(Instant::now() < deadline, "the move did not fail: {t}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert!(
        failed["status"]["error"]
            .as_str()
            .unwrap()
            .contains("cannot copy disk"),
        "{failed}"
    );
    let vm = src_vm(&p).unwrap();
    assert!(vm.status.fleet_move.is_none(), "{:?}", vm.status.fleet_move);
    assert_eq!(vm.spec.power, PowerState::Stopped);
    assert!(p.src_storage.deleted().is_empty());
    assert!(p.dst.cluster.get::<VmSpec>(id).unwrap().is_none());
    let storage = p.dst_storage.clone();
    let disk = p.disk;
    until("the target to remove the half-received volume", || {
        !storage.has_file(disk)
    })
    .await;

    let task = start_move(&p, "", json!({ "remote": "b" })).await;
    let done = p.admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert_eq!(p.dst_storage.contents(p.disk).unwrap(), p.data);
    assert!(src_vm(&p).is_none());
}

/// 두 클러스터가 같은 저장소를 쓰는 줄 모르고 복사로 정했으면(원격 미등록 등) 같은 id의 원본 이미지가 대상 풀에 이미 보인다.
/// 이 옮기기가 만들지 않은 이미지는 지우지 않고 거절한다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_image_the_move_did_not_make_is_never_deleted() {
    let p = pair(false, |app| app).await;
    p.dst_storage.seed(p.disk, p.data.clone());
    let error = failed_move(&p, json!({ "remote": "b" })).await;
    assert!(error.contains("already holds an image"), "{error}");
    let id = src_vm(&p).unwrap().id;
    assert!(p.dst.cluster.get::<VmSpec>(id).unwrap().is_none());
    // 되돌린 뒤의 정리도 건드리지 않는다.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(p.dst_storage.deleted().is_empty());
    assert_eq!(p.dst_storage.contents(p.disk).unwrap(), p.data);
}

/// 앞 시도가 `local`에 만든 것을 기억하는 동안 다른 풀로 다시 옮겨도, 그 풀에 있던 이미지는 지우지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retry_into_another_pool_leaves_its_image_alone() {
    let p = pair(false, |app| app).await;
    pool(&p.dst, "other", false).await;
    p.src_storage.fail_nbd_writes(1);
    // 정리가 먼저 끝나 앞 시도를 잊어버리지 않게 한다.
    p.dst_storage.fail_deletes_unmounted(2);
    failed_move(&p, json!({ "remote": "b" })).await;
    p.dst_storage.place_in("other", p.disk);
    let again = json!({ "remote": "b", "pools": { "local": "other" } });
    let error = failed_move(&p, again).await;
    assert!(error.contains("already holds an image"), "{error}");
    let storage = p.dst_storage.clone();
    until("the target to remove the image of the first try", || {
        storage.deleted_from().contains(&(p.disk, "local".into()))
    })
    .await;
    assert!(!(p.dst_storage.deleted_from()).contains(&(p.disk, "other".into())));
}

/// 만들기가 시간을 넘겼다고 답한 뒤에 이미지가 생겼어도 이 옮기기의 것이다: 되돌릴 때 치우고 다시 옮길 수 있다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_image_that_appears_after_a_timeout_does_not_block_the_next_move() {
    let p = pair(false, |app| app).await;
    p.dst_storage.late_creates(1);
    p.dst_storage.fail_deletes_unmounted(1);
    failed_move(&p, json!({ "remote": "b" })).await;
    let storage = p.dst_storage.clone();
    until("the target to remove the late image", || {
        !storage.has_file(p.disk)
    })
    .await;
    let task = start_move(&p, "", json!({ "remote": "b" })).await;
    let done = p.admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert_eq!(p.dst_storage.contents(p.disk).unwrap(), p.data);
}

/// 쓰는 것이 있어 지우지 못한 이미지도 잊지 않고 다시 치운다(남으면 다음 옮기기가 모두 막힌다).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_image_in_use_is_removed_later() {
    let p = pair(false, |app| app).await;
    p.src_storage.fail_nbd_writes(1);
    p.dst_storage.hold_deletes(1);
    failed_move(&p, json!({ "remote": "b" })).await;
    let storage = p.dst_storage.clone();
    until("the target to remove the image once it is free", || {
        !storage.has_file(p.disk)
    })
    .await;
}

/// 확정은 VM 기록을 먼저, 볼륨 기록을 그다음에 쓴다. 그 사이에 대상의 정리가 돌아도 받은 디스크를 지우지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_disk_survives_a_cleanup_in_the_middle_of_the_commit() {
    let cluster = Arc::new(std::sync::OnceLock::<Arc<orbivisor_cluster::Cluster>>::new());
    let target = cluster.clone();
    let p = pair(false, move |app| {
        app.layer(axum::middleware::from_fn(
            move |req: axum::extract::Request, next: axum::middleware::Next| {
                let target = target.clone();
                async move {
                    if req.uri().path().ends_with("/commit") {
                        let c = target.get().unwrap();
                        let mut vm = c.get_by_name::<VmSpec>("web").unwrap().unwrap();
                        vm.status.incoming = None;
                        vm.status.phase = VmPhase::Stopped;
                        c.update_status::<VmSpec>(vm.id, &vm.status).await.unwrap();
                        // 정리(2초마다)가 두 번 돈다.
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    }
                    next.run(req).await
                }
            },
        ))
    })
    .await;
    assert!(cluster.set(p.dst.cluster.clone()).is_ok());
    let task = start_move(&p, "", json!({ "remote": "b" })).await;
    let done = p.admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert!(p.dst_storage.deleted().is_empty());
    assert_eq!(p.dst_storage.contents(p.disk).unwrap(), p.data);
    let volume = p.dst.cluster.get::<VolumeSpec>(p.disk).unwrap().unwrap();
    assert!(!volume.status.incoming);
}

/// 만드는 데 통로를 여는 제한 시간(3초)보다 오래 걸리는 볼륨도 받는다: 원본이 기다리고, 다 만든 이미지를 다시 만들지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_disk_that_takes_long_to_create_is_received() {
    let p = pair(false, |app| app).await;
    p.dst_storage.slow_creates(Duration::from_secs(7));
    let task = start_move(&p, "", json!({ "remote": "b" })).await;
    let done = p.admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert!(p.dst_storage.deleted().is_empty());
    assert_eq!(p.dst_storage.contents(p.disk).unwrap(), p.data);
}

/// 확정된 뒤에야 끝난 옛 파일 채널은 그 VM의 펌웨어 파일을 덮지 않는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_channel_that_outlives_the_reservation_writes_nothing() {
    use orbivisor_peer::{FleetTunnelRequest, FleetTunnelSource};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let p = pair(false, |app| app).await;
    let vars = vec![7u8; 128 * 1024];
    p.dst.hv.set_vars_template_bytes(Some(vars.len() as u64));
    let (vm, task) = (Uuid::now_v7(), Uuid::now_v7());
    let mut spec = vm_request("old")["spec"].clone();
    spec["firmware"] = json!("uefi");
    let admin = p.dst.admin().await;
    let (status, reserved) = admin
        .post(
            "/fleet/incoming",
            json!({
                "protocol": 1,
                "from": {
                    "cluster": "src", "cluster_id": Uuid::now_v7(), "ca_fingerprint": "sha256:00",
                    "vm": vm, "task": task, "user": "admin"
                },
                "vm": { "id": vm, "name": "old", "spec": spec, "labels": {} },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{reserved}");
    let request = FleetTunnelRequest {
        vm,
        channel: "file:uefi-vars".into(),
        ticket: reserved["ticket"].as_str().unwrap().into(),
    };
    let mut end = p.dst.state.fleet_tunnels.open(&request).await.unwrap();
    end.stream.write_all(&vars).await.unwrap();
    let (status, body) = admin
        .post(
            &format!("/fleet/incoming/{vm}/commit"),
            json!({ "task": task }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    end.stream.shutdown().await.unwrap();
    let mut answer = String::new();
    end.stream.read_to_string(&mut answer).await.unwrap();
    assert!(answer.contains("error"), "{answer}");
    let file = orbivisor_driver::uefi_vars_path(&p.dst.dir.path().join("state"), vm);
    assert!(!file.exists());
}

/// `new_ips`는 꺼진 채 옮기기만(라이브 예약은 400), 템플릿은 409.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_ips_is_for_stopped_moves_only() {
    let p = pair(false, |app| app).await;
    let dst_admin = p.dst.admin().await;
    let (vm, task) = (Uuid::now_v7(), Uuid::now_v7());
    let mut spec = vm_request("live")["spec"].clone();
    spec["power"] = json!("running");
    let body = json!({
        "protocol": 1,
        "from": {
            "cluster": "src", "cluster_id": Uuid::now_v7(), "ca_fingerprint": "sha256:00",
            "vm": vm, "task": task, "user": "admin"
        },
        "vm": { "id": vm, "name": "live", "spec": spec, "labels": {} },
        "cpu_resolved": { "model": "host" },
        "source_cpu": { "qemu": "9.2.0", "accel": "tcg", "catalog": "" },
        "new_ips": true,
    });
    let got = dst_admin.post("/fleet/incoming?dry_run=true", body).await;
    assert_eq!(got.0, StatusCode::BAD_REQUEST, "{}", got.1);
    // 꺼진 채 미리 보기는 new_ips를 받는다.
    let (status, preview) = p
        .admin
        .post(
            "/vms/web/fleet-move?dry_run=true",
            json!({ "remote": "b", "new_ips": true }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
}

/// UEFI 변수 파일은 통로 채널 `file:uefi-vars`로 간다: 대상 노드의 변수 템플릿과 크기가 같으면 대상 VM 상태 디렉터리에 같은
/// 바이트로 두고(원본 파일은 지움), 크기가 다르면 버리고 경고한다(대상이 처음 켤 때 템플릿에서 새로).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn uefi_variables_follow_or_are_dropped_with_a_warning() {
    let p = pair(false, |app| app).await;
    let vars: Vec<u8> = (0..128 * 1024).map(|i| (i % 253) as u8).collect();
    p.dst.hv.set_vars_template_bytes(Some(vars.len() as u64));
    let src_state = p.src.dir.path().join("state");
    let dst_state = p.dst.dir.path().join("state");
    for (name, fits) in [("u1", true), ("u2", false)] {
        let mut req = vm_request(name);
        req["spec"]["firmware"] = json!("uefi");
        let (status, body) = p.admin.post("/vms", req).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let id: Uuid = serde_json::from_value(body["id"].clone()).unwrap();
        let file = orbivisor_driver::uefi_vars_path(&src_state, id);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, &vars).unwrap();
        if !fits {
            p.dst.hv.set_vars_template_bytes(Some(64 * 1024));
        }
        let (status, task) = p
            .admin
            .post(&format!("/vms/{name}/fleet-move"), json!({ "remote": "b" }))
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{task}");
        let done = p.admin.wait_task(&task).await;
        assert_eq!(done["status"]["state"], "succeeded", "{done}");
        assert!(!file.exists(), "the source keeps its UEFI variables");
        let moved = orbivisor_driver::uefi_vars_path(&dst_state, id);
        let warning = done["status"]["error"].as_str().unwrap_or_default();
        if fits {
            assert_eq!(std::fs::read(&moved).unwrap(), vars);
            assert!(warning.is_empty(), "{done}");
        } else {
            assert!(!moved.exists());
            assert!(warning.contains("do not fit"), "{done}");
        }
        assert!(p.dst.cluster.get::<VmSpec>(id).unwrap().is_some());
    }
}

/// 확정 응답이 모호하면(대상은 확정했지만 commit 답이 502이고 상태 묻기도 닿지 않음) 라이브와 같은 공통 확정(`fleet_commit`)이
/// `commit_timeout` 동안 묻다가 `in_doubt`로 둔다: Task 실패 `fleet_commit_unknown`, 원본 VM·이미지는 남고 `/fleet/moves`에
/// `in-doubt` 줄. 대상에 다시 닿으면 `resolve`가 확정을 보고 원본 기록을 지우고, 노드 정리가 기록 파일(`source`)대로 복사한
/// 원본 이미지를 지운다. 끝난 Task도 `/fleet/moves`에 남는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_ambiguous_commit_is_in_doubt_until_resolved() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let ambiguous = Arc::new(AtomicBool::new(true));
    let flag = ambiguous.clone();
    let mut p = pair(false, move |app| {
        app.layer(axum::middleware::from_fn(
            move |req: axum::extract::Request, next: axum::middleware::Next| {
                let on = flag.load(Ordering::SeqCst);
                async move {
                    use axum::response::IntoResponse;
                    let path = req.uri().path().to_string();
                    let rest = path.strip_prefix("/api/v1/fleet/incoming/").unwrap_or("");
                    if on
                        && req.method() == axum::http::Method::GET
                        && !rest.is_empty()
                        && !rest.contains('/')
                    {
                        return axum::http::StatusCode::BAD_GATEWAY.into_response();
                    }
                    let commit = on && rest.ends_with("/commit");
                    let response = next.run(req).await;
                    if commit {
                        // 대상은 확정했지만 답이 사라졌다.
                        return axum::http::StatusCode::BAD_GATEWAY.into_response();
                    }
                    response
                }
            },
        ))
    })
    .await;
    p.src.stop_runner().await;
    p.src
        .start_runner_config(p.src_storage.clone(), |c| {
            c.fleet_commit_timeout = Duration::from_secs(1);
            c.tag_sweep = Duration::from_millis(200);
        })
        .await;
    let id = src_vm(&p).unwrap().id;
    let task = start_move(&p, "", json!({ "remote": "b" })).await;
    let task_id = task["id"].as_str().unwrap().to_string();
    let failed = p.admin.wait_task(&task).await;
    assert_eq!(failed["status"]["state"], "failed", "{failed}");
    assert!(
        failed["status"]["error"]
            .as_str()
            .unwrap()
            .starts_with("fleet_commit_unknown:"),
        "{failed}"
    );
    let vm = src_vm(&p).unwrap();
    let mark = vm.status.fleet_move.clone().unwrap();
    assert_eq!(
        mark.state,
        orbivisor_types::fleet_move::FleetMoveState::InDoubt
    );
    assert_eq!(vm.spec.power, PowerState::Stopped);
    assert!(p.src_storage.deleted().is_empty());
    // 대상은 확정했다(꺼진 채).
    let moved = p.dst.cluster.get::<VmSpec>(id).unwrap().unwrap();
    assert!(moved.status.incoming.is_none());
    // `/fleet/moves`: 진행 중 줄(`in-doubt`) 하나 — 같은 Task의 끝난 줄은 겹쳐 보이지 않는다.
    let (status, moves) = p.admin.get("/fleet/moves").await;
    assert_eq!(status, StatusCode::OK, "{moves}");
    let rows: Vec<&Value> = moves
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["task"] == task_id.as_str())
        .collect();
    assert_eq!(rows.len(), 1, "{moves}");
    assert_eq!(rows[0]["state"], "in-doubt", "{moves}");
    assert_eq!(rows[0]["direction"], "out", "{moves}");
    assert_eq!(rows[0]["vm"], id.to_string(), "{moves}");

    // 대상에 닿지 않는 동안 resolve는 409 `fleet_commit_unknown`
    let got = p
        .admin
        .post("/vms/web/fleet-migrate/resolve", json!({}))
        .await;
    code(&got, StatusCode::CONFLICT, "fleet_commit_unknown");
    ambiguous.store(false, Ordering::SeqCst);
    let got = p
        .admin
        .post("/vms/web/fleet-migrate/resolve", json!({}))
        .await;
    assert_eq!(got.0, StatusCode::OK, "{}", got.1);
    assert_eq!(got.1["outcome"], "committed", "{}", got.1);
    assert!(src_vm(&p).is_none());
    assert!(p.src.cluster.get::<VolumeSpec>(p.disk).unwrap().is_none());
    let storage = p.src_storage.clone();
    let disk = p.disk;
    until("the node sweep to remove the copied source image", || {
        storage.deleted() == [disk]
    })
    .await;
    assert_eq!(p.dst_storage.contents(p.disk).unwrap(), p.data);
    // 끝난 꺼진 채 옮기기 Task(`vm-fleet-move`)도 `/fleet/moves`에 남는다.
    let (_, moves) = p.admin.get("/fleet/moves").await;
    let row = moves
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["task"] == task_id.as_str())
        .unwrap_or_else(|| panic!("{moves}"));
    assert_eq!(row["state"], "failed", "{row}");
    assert_eq!(row["name"], "web", "{row}");
}

/// 원본 opld가 다시 뜨면 중단된 꺼진 채 옮기기 Task의 정리가 라이브와 같은 규칙으로 잇는다: 확정을 보내기 전(`copying`)이면
/// 되돌리고(VM은 꺼진 채 원본에), 보냈을 수 있으면(`committing`) 대상에 물어 확정이면 원본 정리를 마친다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restarted_source_finishes_or_rolls_back_a_stopped_move() {
    use orbivisor_types::fleet_move::{FleetMove, FleetMoveState};
    use orbivisor_types::task::{TaskOp, TaskSpec, TaskState, TaskStatus};
    let mut p = pair(false, |app| app).await;
    let vm = src_vm(&p).unwrap().id;
    let remote = p
        .src
        .cluster
        .get_by_name::<orbivisor_types::remote::RemoteSpec>("b")
        .unwrap()
        .unwrap()
        .id;
    let node = p.src.node;
    let interrupt = |env: &Env, state: FleetMoveState| {
        let cluster = env.cluster.clone();
        async move {
            let task = Uuid::now_v7();
            let mut v = cluster.get::<VmSpec>(vm).unwrap().unwrap();
            v.status.fleet_move = Some(FleetMove {
                remote: "b".into(),
                cluster: "b".into(),
                task,
                state,
                target_node: None,
                started_at: 1,
            });
            cluster
                .update_status::<VmSpec>(vm, &v.status)
                .await
                .unwrap();
            let mut t: orbivisor_types::task::Task = Resource::new(
                "",
                TaskSpec {
                    op: TaskOp::VmFleetMove {
                        remote,
                        request: serde_json::from_value(json!({ "remote": "b" })).unwrap(),
                    },
                    target: vm,
                    node,
                },
            );
            t.id = task;
            t.name = task.to_string();
            t.status = serde_json::from_value::<TaskStatus>(json!({ "state": "running" })).unwrap();
            cluster.create(&t).await.unwrap();
            cluster
                .update_status::<TaskSpec>(task, &t.status)
                .await
                .unwrap();
            task
        }
    };

    // 확정 전 → 되돌림(꺼진 채 원본에, 이미지 그대로)
    p.src.stop_runner().await;
    interrupt(&p.src, FleetMoveState::Copying).await;
    p.src.start_runner_with(p.src_storage.clone()).await;
    let src = p.src.cluster.clone();
    until("the interrupted move to roll back", || {
        src.get::<VmSpec>(vm)
            .unwrap()
            .is_some_and(|v| v.status.fleet_move.is_none())
    })
    .await;
    assert_eq!(src_vm(&p).unwrap().spec.power, PowerState::Stopped);
    assert!(p.src_storage.deleted().is_empty());

    // 확정을 보냈을 수 있음 + 대상이 확정함 → 원본 정리
    p.src.stop_runner().await;
    let spec: VmSpec = serde_json::from_value(vm_request("web")["spec"].clone()).unwrap();
    let mut rec: orbivisor_types::vm::Vm = Resource::new("web", spec);
    rec.id = vm;
    p.dst.cluster.create(&rec).await.unwrap();
    let task = interrupt(&p.src, FleetMoveState::Committing).await;
    p.src.start_runner_with(p.src_storage.clone()).await;
    let disk = p.disk;
    until("the source cleanup to finish", || {
        src.get::<VmSpec>(vm).unwrap().is_none() && src.get::<VolumeSpec>(disk).unwrap().is_none()
    })
    .await;
    until("the interrupted task to fail", || {
        src.get::<TaskSpec>(task)
            .unwrap()
            .is_some_and(|t| t.status.state == TaskState::Failed)
    })
    .await;
}

/// 두 클러스터의 풀 `local`을 같은 sanlock 공유 VG로 바꾸고 노드가 그 VG(UUID)·host_id를 알린 것처럼 적는다(계획 91-4).
async fn as_shared_lvm(env: &Env, host_id: u16) {
    use orbivisor_types::node::{PoolState, SharedVgState};
    let mut pool = env
        .cluster
        .get_by_name::<StoragePoolSpec>("local")
        .unwrap()
        .unwrap();
    pool.spec.backend = PoolBackend::LvmShared {
        vg: "san".into(),
        iscsi: None,
        nvme: None,
    };
    pool.spec.shared = true;
    env.cluster
        .update_spec(pool.id, None, pool.labels.clone(), &pool.spec)
        .await
        .unwrap();
    let state = PoolState {
        ready: true,
        shared_vg: Some(SharedVgState {
            uuid: "Xk3pQ2-aB1c-dE2f-gH3i-jK4l-mN5o-pQ6r7s".into(),
            lock_type: "sanlock".into(),
            host_id: Some(host_id),
        }),
        ..Default::default()
    };
    common::set_pool_state(&env.cluster, env.node, "local", state).await;
}

/// 계획 91-4: 같은 sanlock VG를 보는 두 클러스터 사이 꺼진 채 옮기기는 복사하지 않고 기록만 넘긴다 — 디스크가 꺼져 있어
/// 넘길 활성화가 없고(공유·배타 바꾸기 없음) 어느 쪽도 LV를 지우지 않는다. 대상이 `lvm-shared-identity`를 모르면 409
/// `remote_upgrading`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stopped_vm_moves_on_the_same_shared_vg_without_handing_over_activation() {
    use orbivisor_types::node::{LVM_SHARED_IDENTITY, NodeSpec};
    let p = pair(true, |app| app).await;
    as_shared_lvm(&p.src, 1).await;
    as_shared_lvm(&p.dst, 2).await;
    let id = src_vm(&p).unwrap().id;

    // 대상이 아직 새 판이 아니면 막는다(옛 대상은 새 칸을 풀지 못하고 같은 VG면 복사가 부딪친다).
    let mut n = p.dst.cluster.get::<NodeSpec>(p.dst.node).unwrap().unwrap();
    n.status.features.retain(|f| f != LVM_SHARED_IDENTITY);
    p.dst
        .cluster
        .update_status::<NodeSpec>(p.dst.node, &n.status)
        .await
        .unwrap();
    code(
        &p.admin
            .post("/vms/web/fleet-move?dry_run=true", json!({ "remote": "b" }))
            .await,
        StatusCode::CONFLICT,
        "remote_upgrading",
    );
    n.status.features.push(LVM_SHARED_IDENTITY.into());
    p.dst
        .cluster
        .update_status::<NodeSpec>(p.dst.node, &n.status)
        .await
        .unwrap();

    let (status, preview) = p
        .admin
        .post("/vms/web/fleet-move?dry_run=true", json!({ "remote": "b" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["disks"][0]["mode"], "shared", "{preview}");
    assert_eq!(preview["disks"][0]["bytes"], 0, "{preview}");

    let task = start_move(&p, "", json!({ "remote": "b" })).await;
    let done = p.admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert!(src_vm(&p).is_none());
    assert!(p.src.cluster.get::<VolumeSpec>(p.disk).unwrap().is_none());
    let moved = p.dst.cluster.get::<VolumeSpec>(p.disk).unwrap().unwrap();
    assert_eq!(moved.spec.format, ImageFormat::Qcow2);
    assert!(p.dst.cluster.get::<VmSpec>(id).unwrap().is_some());
    assert!(p.src_storage.nbd_writes().is_empty());
    tokio::time::sleep(Duration::from_millis(300)).await;
    for storage in [&p.src_storage, &p.dst_storage] {
        assert!(storage.deleted().is_empty());
        assert!(
            storage
                .calls()
                .iter()
                .all(|(c, _)| *c != "share" && *c != "exclusive"),
            "{:?}",
            storage.calls()
        );
    }
}

/// 계획 94-5: GPU 청구가 있는 VM의 꺼서 옮기기는 대상이 `gpu`를 모르면 409 `remote_upgrading`(옛 대상은 `gpus` 칸을 풀지
/// 못한다).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_gpu_vm_waits_for_a_receiver_that_knows_gpus() {
    use orbivisor_types::gpu::GpuRequest;
    use orbivisor_types::node::GPU;
    let p = pair(false, |app| app).await;
    let mut vm = src_vm(&p).unwrap();
    vm.spec.gpus = vec![GpuRequest::new("a100")];
    p.src
        .cluster
        .update_spec(vm.id, None, vm.labels.clone(), &vm.spec)
        .await
        .unwrap();
    let mut n = p.dst.cluster.get::<NodeSpec>(p.dst.node).unwrap().unwrap();
    n.status.features.retain(|f| f != GPU);
    p.dst
        .cluster
        .update_status::<NodeSpec>(p.dst.node, &n.status)
        .await
        .unwrap();

    let (status, body) = p
        .admin
        .post("/vms/web/fleet-move?dry_run=true", json!({ "remote": "b" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "remote_upgrading", "{body}");
    assert_eq!(body["details"]["feature"], GPU, "{body}");
}
