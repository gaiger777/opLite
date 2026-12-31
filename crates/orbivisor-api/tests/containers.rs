//! 계획 175: 시스템 컨테이너 API — 기능 `containers` 게이트 409, 함께 쓸 수 없는 칸 400 `container_conflicts`, 권한
//! `vm.container`, 루트 볼륨 400 `rootfs_volume`, 만든 뒤 바꾸지 못함 400 `container_immutable`, 하지 못하는 작업 409
//! `container_unsupported`. 볼륨은 기록만 만든다.

mod common;

use axum::Router;
use axum::routing::get;
use common::{Client, Env, FakeStorage, vm_request};
use orbivisor_driver::{DriverError, Hypervisor};
use orbivisor_store::format::StoreInfo;
use orbivisor_types::backup_store::{BackupStore, BackupStoreSpec, StorePhase};
use orbivisor_types::container::{ContainerIsolation, NodeContainers, NodeIsolation};
use orbivisor_types::node::{CONTAINER_VM, CONTAINERS, NodeSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::{ImageFormat, VmRuntimeSpec};
use orbivisor_types::snapshot::SnapshotSpec;
use orbivisor_types::storage::{Volume, VolumeContent, VolumePhase, VolumeSpec};
use orbivisor_types::vm::{PowerState, Vm, VmPhase, VmSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};

/// 컨테이너를 켤 수 있는 노드 하나, 풀 `local`, 루트 볼륨 `ct-root`와 디스크 볼륨 `disk`
async fn rig() -> (Env, Client) {
    rig_with(|_| {}).await
}

async fn rig_with(state: impl FnOnce(&mut orbivisor_api::AppState)) -> (Env, Client) {
    let env = Env::start_full(
        |_| {},
        |cluster| async move {
            let me = cluster.get_by_name::<NodeSpec>("node1").unwrap().unwrap();
            let mut status = me.status.clone();
            for feature in [CONTAINERS, CONTAINER_VM] {
                if !status.features.iter().any(|f| f == feature) {
                    status.features.push(feature.into());
                }
            }
            status.containers = Some(NodeContainers {
                ready: true,
                reason: None,
                lxcfs: false,
                no_selinux: false,
                isolation: Some(NodeIsolation {
                    ready: true,
                    ..Default::default()
                }),
            });
            cluster
                .update_status::<NodeSpec>(me.id, &status)
                .await
                .unwrap();
        },
        state,
    )
    .await;
    let admin = env.admin().await;
    let pool = json!({
        "name": "local",
        "spec": { "backend": { "kind": "dir", "path": env.dir.path().join("pool") } },
    });
    let (status, body) = admin.post("/storage-pools", pool).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    volume(&env, "ct-root", VolumeContent::Rootfs).await;
    volume(&env, "disk", VolumeContent::Disk).await;
    (env, admin)
}

async fn volume(env: &Env, name: &str, content: VolumeContent) {
    volume_in(env, "local", name, content).await;
}

async fn volume_in(env: &Env, pool: &str, name: &str, content: VolumeContent) {
    let mut volume: Volume = Resource::new(
        name,
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: pool.into(),
            size_bytes: 1 << 30,
            format: ImageFormat::Raw,
            content,
            base: None,
            replica_of: None,
        },
    );
    volume.status.phase = VolumePhase::Ready;
    volume.status.node = Some(env.node);
    env.cluster.create(&volume).await.unwrap();
}

fn request(name: &str) -> Value {
    let mut body = vm_request(name);
    body["spec"]["container"] = json!({});
    body["spec"]["disks"] = json!([{ "volume": "ct-root", "bus": "virtio-blk" }]);
    body
}

#[track_caller]
fn refused((status, body): (StatusCode, Value), want: StatusCode, code: &str) -> Value {
    assert_eq!(
        (status, body["code"].as_str()),
        (want, Some(code)),
        "{body}"
    );
    body
}

const BAD: StatusCode = StatusCode::BAD_REQUEST;
const CONFLICT: StatusCode = StatusCode::CONFLICT;

#[tokio::test]
async fn containers_wait_for_every_node() {
    let (env, admin) = rig().await;
    env.without_feature(CONTAINERS).await;
    // 기능은 검증보다 먼저 본다.
    let mut body = request("ct");
    body["spec"]["cdroms"] = json!([{}]);
    refused(
        admin.post("/vms", body).await,
        CONFLICT,
        "cluster_upgrading",
    );
    let role = json!({ "name": "r", "privileges": ["vm.container"] });
    refused(
        admin.post("/access-roles", role).await,
        CONFLICT,
        "cluster_upgrading",
    );
    let (status, body) = admin.post("/vms", vm_request("vm")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[tokio::test]
async fn every_conflict_is_listed_at_once() {
    let (_env, admin) = rig().await;
    let mut body = request("ct");
    body["spec"]["cdroms"] = json!([{}]);
    body["spec"]["max_memory_mib"] = json!(512);
    body["spec"]["guest_agent"] = json!({});
    let want = json!(["cdroms", "max_memory_mib", "guest_agent"]);
    let err = refused(
        admin.post("/vms", body.clone()).await,
        BAD,
        "container_conflicts",
    );
    assert_eq!(err["details"]["conflicts"], want, "{err}");
    let (status, answer) = admin.post("/vm-checks", body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer["problems"][0]["code"], "container_conflicts",
        "{answer}"
    );
}

#[tokio::test]
async fn creating_a_container_needs_its_own_privilege() {
    let (env, admin) = rig().await;
    let op = env.user("op", "operator").await;
    let (status, body) = op.post("/vms", request("ct")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(body["message"].as_str().unwrap().contains("vm.container"));
    let (status, body) = admin.post("/vms", request("ct")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // 복제도 새 컨테이너를 만든다.
    let clone = json!({ "name": "ct2" });
    let (status, body) = op.post("/vms/ct/clone", clone).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    // 이름표를 고치는 것은 만들기가 아니다. 중첩은 격리를 푸는 일이라 권한이 든다.
    let (_, ct) = op.get("/vms/ct").await;
    let mut put = json!({ "spec": ct["spec"], "labels": { "a": "b" } });
    let (status, body) = op.put("/vms/ct", put.clone(), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    put["spec"]["container"] = json!({ "nesting": true });
    let (status, body) = op.put("/vms/ct", put.clone(), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = admin.put("/vms/ct", put, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn a_vm_never_becomes_a_container_or_back() {
    let (_env, admin) = rig().await;
    for body in [request("ct"), vm_request("vm")] {
        let (status, body) = admin.post("/vms", body).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (_, ct) = admin.get("/vms/ct").await;
    let mut spec = ct["spec"].clone();
    spec.as_object_mut().unwrap().remove("container");
    refused(
        admin.put("/vms/ct", json!({ "spec": spec }), None).await,
        BAD,
        "container_immutable",
    );
    let (_, vm) = admin.get("/vms/vm").await;
    let mut spec = vm["spec"].clone();
    spec["container"] = json!({});
    refused(
        admin.put("/vms/vm", json!({ "spec": spec }), None).await,
        BAD,
        "container_immutable",
    );
}

/// 노드 커널은 Orbivisor가 만든 파일 시스템만 마운트한다: 루트 볼륨은 사용자가 만들지 못하고, VM과 컨테이너가 볼륨을 바꿔 쓰지
/// 못한다.
#[tokio::test]
async fn root_volumes_are_only_for_containers() {
    let (_env, admin) = rig().await;
    let rootfs = |r| refused(r, BAD, "rootfs_volume");
    let mut on_vm = request("vm");
    on_vm["spec"].as_object_mut().unwrap().remove("container");
    rootfs(admin.post("/vms", on_vm).await);
    let mut on_ct = request("ct");
    on_ct["spec"]["disks"][0]["volume"] = json!("disk");
    rootfs(admin.post("/vms", on_ct).await);
    let mut empty = request("ct");
    empty["spec"]["disks"] = json!([]);
    rootfs(admin.post("/vms", empty).await);

    let (status, body) = admin.post("/vms", vm_request("vm")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let disk = json!({ "volume": "ct-root", "bus": "virtio-blk" });
    rootfs(admin.post("/vms/vm/disks", disk).await);

    for format in ["raw", "qcow2"] {
        let spec = json!({
            "pool": "local", "size_bytes": 1 << 20, "format": format, "content": "rootfs",
        });
        rootfs(
            admin
                .post("/volumes", json!({ "name": "x", "spec": spec }))
                .await,
        );
        let q = format!("name=x&pool=local&format={format}&source_format=raw&content=rootfs");
        rootfs(
            admin
                .upload(&format!("/volumes/import?{q}"), vec![0; 512])
                .await,
        );
        rootfs(
            admin
                .post(&format!("/volumes/import/check?{q}&size=512"), json!({}))
                .await,
        );
        let upload = json!({
            "name": "x", "pool": "local", "format": format, "source_format": "raw",
            "content": "rootfs", "size": 512,
        });
        rootfs(admin.post("/uploads", upload).await);
        let download = json!({
            "name": "x", "pool": "local", "format": format, "content": "rootfs",
            "url": "http://127.0.0.1/x.img",
        });
        rootfs(admin.post("/volumes/download", download).await);
    }
}

/// 강한 격리의 루트 `guest-root`를 쓰는 컨테이너
fn strong(name: &str) -> Value {
    let mut body = request(name);
    body["spec"]["container"] = json!({ "isolation": "vm" });
    body["spec"]["disks"][0]["volume"] = json!("guest-root");
    body
}

/// 격리는 올릴 수만 있다. 올리면 노드 커널이 그 루트를 다시 마운트하지 못하게 볼륨의 종류도 바뀐다.
#[tokio::test]
async fn isolation_only_goes_up_and_marks_the_root() {
    let (env, admin) = rig().await;
    let op = env.user("op", "operator").await;
    let (status, body) = admin.post("/vms", request("ct")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut up = json!({ "spec": body["spec"] });
    up["spec"]["container"] = json!({ "isolation": "vm" });
    env.without_feature(CONTAINER_VM).await;
    refused(
        op.put("/vms/ct", up.clone(), None).await,
        CONFLICT,
        "cluster_upgrading",
    );
    assert_eq!(volume_of(&env, "ct").spec.content, VolumeContent::Rootfs);
    env.with_feature(CONTAINER_VM).await;
    // 노드 커널에서 떼어 내는 일이라 `vm.container`가 들지 않는다.
    let (status, body) = op.put("/vms/ct", up, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        volume_of(&env, "ct").spec.content,
        VolumeContent::GuestRootfs
    );
    let mut down = json!({ "spec": body["spec"] });
    down["spec"]["container"] = json!({});
    refused(
        admin.put("/vms/ct", down, None).await,
        BAD,
        "container_isolation",
    );
}

/// 이름이 겹쳐 만들지 못한 컨테이너가 남의 루트를 되돌릴 수 없게 바꾸지 않는다.
#[tokio::test]
async fn a_taken_name_leaves_the_root_alone() {
    let (env, admin) = rig().await;
    volume(&env, "spare", VolumeContent::Rootfs).await;
    let (status, body) = admin.post("/vms", request("ct")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut again = strong("ct");
    again["spec"]["disks"][0]["volume"] = json!("spare");
    let (status, body) = admin.post("/vms", again).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let spare = env.cluster.get_by_name::<VolumeSpec>("spare").unwrap();
    assert_eq!(spare.unwrap().spec.content, VolumeContent::Rootfs);
}

/// 손님이 켠 적 있는 루트는 노드 커널을 쓰는 컨테이너나 VM에 붙지 않고, 사용자가 만들지도 못한다.
#[tokio::test]
async fn a_guest_root_never_backs_a_shared_container() {
    let (env, admin) = rig().await;
    volume(&env, "guest-root", VolumeContent::GuestRootfs).await;
    let mut shared = strong("ct");
    shared["spec"]["container"] = json!({});
    refused(
        admin.post("/vms", shared.clone()).await,
        BAD,
        "rootfs_volume",
    );
    shared["spec"].as_object_mut().unwrap().remove("container");
    refused(admin.post("/vms", shared).await, BAD, "rootfs_volume");
    let spec = json!({
        "pool": "local", "size_bytes": 1 << 20, "format": "raw", "content": "guest-rootfs",
    });
    refused(
        admin
            .post("/volumes", json!({ "name": "x", "spec": spec }))
            .await,
        BAD,
        "rootfs_volume",
    );
}

/// `vm.container`는 노드 커널을 함께 쓰는 위험 때문에 있다. 자기 커널을 쓰면 VM을 만드는 권한이면 된다.
#[tokio::test]
async fn strong_isolation_needs_no_container_privilege() {
    let (env, admin) = rig().await;
    volume(&env, "guest-root", VolumeContent::GuestRootfs).await;
    let op = env.user("op", "operator").await;
    let (status, body) = op.post("/vms", request("ct")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let mut nested = strong("ct");
    nested["spec"]["container"]["nesting"] = json!(true);
    let e = refused(admin.post("/vms", nested).await, BAD, "container_conflicts");
    assert_eq!(e["details"]["conflicts"], json!(["nesting"]));
    env.without_feature(CONTAINER_VM).await;
    refused(
        op.post("/vms", strong("ct")).await,
        CONFLICT,
        "cluster_upgrading",
    );
    env.with_feature(CONTAINER_VM).await;
    let (status, body) = op.post("/vms", strong("ct")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// 켜진 채의 메모리는 담지 못한다: 고르지 않으면 디스크만, 달라고 하면 거절한다.
#[tokio::test]
async fn snapshots_never_hold_memory() {
    let (_env, admin) = rig().await;
    let (status, body) = admin.post("/vms", request("ct")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    refused(
        admin
            .post("/vms/ct/snapshots", json!({ "name": "s", "memory": true }))
            .await,
        CONFLICT,
        "container_unsupported",
    );
}

/// 되지 않는 동작은 다른 검사보다 먼저 까닭을 알린다. 기록도 남지 않는다.
#[tokio::test]
async fn unsupported_actions_say_so() {
    let (env, admin) = rig().await;
    let (status, body) = admin.post("/vms", request("ct")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let node = env.node;
    for (path, body) in [
        ("/vms/ct/export", json!({ "pool": "local", "name": "e" })),
        ("/vms/ct/encrypt", json!({ "provider": "main" })),
        ("/vms/ct/migrate", json!({ "node": node })),
        ("/vms/ct/firmware/reset", json!({ "uefi_vars": true })),
        ("/vms/ct/template", json!({})),
    ] {
        let (status, body) = admin.post(path, body).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (CONFLICT, Some("container_unsupported")),
            "{path}: {body}"
        );
    }
    // 자기 커널을 쓰면 켜진 채 옮길 수 있다. 이것은 꺼져 있을 뿐이다.
    volume(&env, "guest-root", VolumeContent::GuestRootfs).await;
    let (status, body) = admin.post("/vms", strong("st")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let me = env.cluster.get::<NodeSpec>(node).unwrap().unwrap();
    env.cluster
        .create(&Resource::new("node2", me.spec))
        .await
        .unwrap();
    refused(
        admin
            .post("/vms/st/migrate", json!({ "node": "node2" }))
            .await,
        CONFLICT,
        "vm_not_running",
    );
}

/// 루트 파일 묶음을 내놓는 서버와 그것을 가리키는 카탈로그 항목 `mini`(체크섬이 틀린 것은 `bad`). 볼륨 파일은 만들지 않는다.
async fn images(env: &mut Env, admin: &Client) {
    let sum = |data: &[u8]| {
        use sha2::Digest;
        hex::encode(sha2::Sha256::digest(data))
    };
    let app = Router::new().route("/root.tar.xz", get(|| async { "archive" }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/root.tar.xz", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    for (id, sum) in [("mini", sum(b"archive")), ("bad", sum(b"other"))] {
        let image = json!({
            "id": id, "kind": "rootfs", "title": id, "os": "ubuntu", "version": "1",
            "arch": "aarch64", "url": url, "checksum": { "kind": "sha256", "value": sum },
            "source_format": "raw", "firmware": "uefi", "min_size_bytes": 1 << 20,
        });
        let (status, body) = admin.post("/image-catalog", image).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    env.stop_runner().await;
    env.start_runner_with(std::sync::Arc::new(FakeStorage::default()))
        .await;
}

fn create(name: &str, image: &str) -> Value {
    let mut spec = vm_request(name)["spec"].clone();
    spec["container"] = json!({});
    spec["power"] = "running".into();
    json!({
        "name": name, "spec": spec, "image": image, "pool": "local", "size_bytes": 1 << 30,
        "cloud_init": { "password": "hunter2", "ssh_keys": ["ssh-ed25519 AAAA me"] },
    })
}

#[tokio::test]
async fn one_request_makes_a_running_container() {
    let (mut env, admin) = rig().await;
    images(&mut env, &admin).await;
    let (status, task) = admin.post("/containers", create("web", "mini")).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let shown = &task["spec"]["op"]["draft"]["cloud_init"]["password"];
    assert_eq!(shown, "********", "{task}");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");

    let (status, vm) = admin.get("/vms/web").await;
    assert_eq!(status, StatusCode::OK, "{vm}");
    assert_eq!(vm["id"], task["spec"]["target"]);
    assert_eq!(vm["spec"]["power"], "running");
    assert_eq!(vm["spec"]["node"], json!(env.node));
    assert_eq!(vm["spec"]["disks"][0]["volume"], "web-root");
    let (_, volume) = admin.get("/volumes/web-root").await;
    assert_eq!(volume["spec"]["content"], "rootfs", "{volume}");
    assert_eq!(volume["spec"]["format"], "raw");
    assert_eq!(volume["spec"]["size_bytes"], 1 << 30);
    assert_eq!(volume["status"]["phase"], "ready");

    let builds = env.hv.rootfs_builds();
    let [(id, req)] = &builds[..] else {
        panic!("{builds:?}");
    };
    assert_eq!(volume["id"], json!(id));
    assert!(req.volume.ends_with(format!("{id}.raw")), "{req:?}");
    assert_eq!(req.hostname, "web");
    assert_eq!(req.ssh_keys, ["ssh-ed25519 AAAA me"]);
    assert!(req.password_hash.as_ref().unwrap().starts_with("$6$"));
    assert_eq!(req.networks.len(), 1);
    assert!(!req.archive.as_ref().unwrap().exists());
}

/// 강한 격리도 우리가 받은 이미지를 푸는 길은 같다. 켜기 전부터 손님의 루트로 적는다.
#[tokio::test]
async fn a_strong_container_gets_a_marked_root() {
    let (mut env, admin) = rig().await;
    images(&mut env, &admin).await;
    let mut body = create("web", "mini");
    body["spec"]["container"] = json!({ "isolation": "vm" });
    let (status, task) = admin.post("/containers", body).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    let root = volume_of(&env, "web");
    assert_eq!(root.spec.content, VolumeContent::GuestRootfs);
    let builds = env.hv.rootfs_builds();
    assert!(builds.len() == 1 && builds[0].1.own_kernel, "{builds:?}");
}

/// 켜진 컨테이너의 vCPU와 메모리는 상한을 미리 정하지 않아도 바로 바뀐다.
#[tokio::test]
async fn a_running_container_is_resized_at_once() {
    let (mut env, admin) = rig().await;
    images(&mut env, &admin).await;
    let mut body = create("web", "mini");
    body["spec"]["power"] = "stopped".into();
    let (status, task) = admin.post("/containers", body).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    let done = admin.act("web", "start").await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");

    let web = vm(&env, "web");
    let mut spec = serde_json::to_value(&web.spec).unwrap();
    spec["cpu"]["cores"] = json!(3);
    spec["memory_mib"] = json!(web.spec.memory_mib + 100);
    let (status, task, body) = admin.put_task("/vms/web", json!({ "spec": spec })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let done = admin.wait_task(&json!({ "id": task.expect("task") })).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert_eq!(env.hv.vcpus(web.id), Some(3));
    assert_eq!(env.hv.plugged_mib(web.id), Some(100));
}

/// 이미지를 확인하지 못하거나 풀지 못하면 볼륨도 컨테이너도 남지 않고, 같은 이름으로 다시 만들 수 있다.
#[tokio::test]
async fn a_failed_build_leaves_nothing() {
    let (mut env, admin) = rig().await;
    images(&mut env, &admin).await;
    let failed = async |image: &str| {
        let (status, task) = admin.post("/containers", create("web", image)).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{task}");
        let done = admin.wait_task(&task).await;
        assert_eq!(done["status"]["state"], "failed", "{done}");
        for path in ["/vms/web", "/volumes/web-root"] {
            assert_eq!(admin.get(path).await.0, StatusCode::NOT_FOUND, "{path}");
        }
        let uploads = std::fs::read_dir(env.dir.path().join("uploads")).unwrap();
        assert_eq!(uploads.count(), 0);
        done["status"]["error"].as_str().unwrap().to_string()
    };
    let error = failed("bad").await;
    assert!(error.contains("checksum mismatch"), "{error}");
    assert!(env.hv.rootfs_builds().is_empty());
    env.hv.fail_next_rootfs(DriverError::ToolFailed {
        tool: "building the container root",
        stderr: "the image has no systemd".into(),
    });
    let error = failed("mini").await;
    assert!(error.contains("no systemd"), "{error}");
    let (_, task) = admin.post("/containers", create("web", "mini")).await;
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
}

/// 켤 수 있는 노드가 없으면 노드마다의 까닭을 알린다.
#[tokio::test]
async fn a_container_goes_only_to_a_ready_node() {
    let (mut env, admin) = rig().await;
    images(&mut env, &admin).await;
    let me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    let mut status = me.status.clone();
    status.containers.as_mut().unwrap().ready = false;
    status.containers.as_mut().unwrap().reason = Some("crun is missing".into());
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    for power in ["running", "stopped"] {
        let mut body = create("web", "mini");
        body["spec"]["power"] = power.into();
        for node in [None, Some(env.node)] {
            body["spec"]["node"] = json!(node);
            let e = refused(
                admin.post("/containers", body.clone()).await,
                CONFLICT,
                "container_unavailable",
            );
            let why = e["details"]["nodes"]["node1"].as_str().unwrap();
            assert!(why.contains("crun is missing"), "{e}");
        }
    }
    // 있는 컨테이너를 켤 때도 같다.
    let (code, body) = admin.post("/vms", request("ct")).await;
    assert_eq!(code, StatusCode::CREATED, "{body}");
    refused(
        admin.post("/vms/ct/actions/start", Value::Null).await,
        CONFLICT,
        "container_unavailable",
    );
}

#[tokio::test]
async fn creation_requests_are_checked_before_anything_is_made() {
    let (mut env, admin) = rig().await;
    images(&mut env, &admin).await;
    let tweak = |f: fn(&mut Value)| {
        let mut body = create("web", "mini");
        f(&mut body);
        body
    };
    type Case = (fn(&mut Value), StatusCode, &'static str);
    let cases: [Case; 9] = [
        (
            |b| b["image"] = "none".into(),
            StatusCode::NOT_FOUND,
            "not_found",
        ),
        (|b| b["image"] = "ubuntu-24.04".into(), BAD, "rootfs_image"),
        (|b| b["size_bytes"] = 512.into(), BAD, "invalid_request"),
        (|b| b["pool"] = "none".into(), BAD, "invalid_request"),
        (
            |b| b["spec"]["container"] = Value::Null,
            BAD,
            "invalid_request",
        ),
        (
            |b| b["spec"]["disks"] = json!([{ "volume": "disk", "bus": "virtio-blk" }]),
            BAD,
            "invalid_request",
        ),
        (
            |b| b["spec"]["tpm"] = true.into(),
            BAD,
            "container_conflicts",
        ),
        (
            |b| b["cloud_init"]["user_data"] = "#!".into(),
            BAD,
            "invalid_request",
        ),
        (
            |b| b["cloud_init"]["hostname"] = "a b".into(),
            BAD,
            "invalid_request",
        ),
    ];
    for (f, status, code) in cases {
        refused(admin.post("/containers", tweak(f)).await, status, code);
    }
    // 루트 묶음은 VM 디스크로 받지 않는다.
    refused(
        admin
            .post("/image-catalog/mini/download", json!({ "pool": "local" }))
            .await,
        BAD,
        "rootfs_image",
    );
    let op = env.user("op", "operator").await;
    let (status, body) = op.post("/containers", create("web", "mini")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        admin.get("/volumes/web-root").await.0,
        StatusCode::NOT_FOUND
    );

    env.without_feature(CONTAINERS).await;
    refused(
        admin.post("/containers", create("web", "mini")).await,
        CONFLICT,
        "cluster_upgrading",
    );
}

/// 만들고 있는 컨테이너의 이름과 볼륨은 쓰인 것이다.
#[tokio::test]
async fn names_are_taken_while_a_container_is_being_made() {
    let (mut env, admin) = rig().await;
    images(&mut env, &admin).await;
    env.stop_runner().await;
    let (status, task) = admin.post("/containers", create("web", "mini")).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    refused(
        admin.post("/containers", create("web", "mini")).await,
        CONFLICT,
        "name_taken",
    );
    let (status, other) = admin.post("/containers", create("db", "mini")).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{other}");
    let mac = |t: &Value| t["spec"]["op"]["draft"]["spec"]["nics"][0]["mac"].clone();
    assert!(mac(&task).is_string() && mac(&task) != mac(&other));
}

fn vm(env: &Env, name: &str) -> Vm {
    env.cluster.get_by_name::<VmSpec>(name).unwrap().unwrap()
}

fn volume_of(env: &Env, name: &str) -> Volume {
    let spec = vm(env, name).spec;
    let root = &spec.disks[0].volume;
    env.cluster.get_by_name(root).unwrap().unwrap()
}

fn runtime(vm: &Vm) -> VmRuntimeSpec {
    VmRuntimeSpec {
        id: vm.id,
        name: vm.name.clone(),
        cpu: vm.spec.cpu.clone(),
        memory_mib: vm.spec.memory_mib,
        firmware: vm.spec.firmware,
        machine: vm.spec.machine,
        container: vm.spec.container,
        ft: None,
        appliance: None,
        tpm_key: None,
        gpus: Vec::new(),
        shares: vec![],
        guest_os: None,
        scsi_controller: false,
        disks: vec![],
        nics: vec![],
        guest_agent: false,
        agent_port: false,
        tools_cd: false,
        tools_iso: None,
        hotplug: None,
        cdroms: vec![],
        cloud_init: None,
        tpm: None,
        secure_boot: false,
        freeze_fs: false,
        firmware_epoch: 0,
        keep_tpm: false,
        cpu_resolved: None,
        numa: None,
        host_placement: None,
        pinning: None,
        free_page_reporting: false,
        balloon: false,
        hardened: false,
        confidential: None,
    }
}

/// 백업 풀 `bk`와 그 안의 준비된 저장소 `st`
async fn backup_targets(env: &Env, admin: &Client) {
    let path = env.dir.path().join("bk");
    let pool = json!({
        "name": "bk", "spec": { "backend": { "kind": "dir", "path": path }, "backups": true },
    });
    let (status, body) = admin.post("/storage-pools", pool).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    env.pool_ready("bk").await;
    let spec: BackupStoreSpec = serde_json::from_value(json!({"backend": {"pool": "bk"}})).unwrap();
    let mut store: BackupStore = Resource::new("st", spec);
    store.status.phase = StorePhase::Ready;
    store.status.store_id = Some(store.id);
    store.status.node = Some(env.node);
    let dir = path.join("store").join(store.id.to_string());
    std::fs::create_dir_all(&dir).unwrap();
    let info = StoreInfo::new(store.id, None, 1);
    std::fs::write(dir.join("store.json"), serde_json::to_vec(&info).unwrap()).unwrap();
    env.cluster.create(&store).await.unwrap();
}

/// LVM-thin 풀 `thin`의 루트를 쓰는 켜진 컨테이너 `web`
async fn running_on_thin(env: &mut Env, admin: &Client) -> std::sync::Arc<FakeStorage> {
    let thin = json!({
        "name": "thin",
        "spec": { "backend": { "kind": "lvm-thin", "vg": "vg0", "thinpool": "tp" } },
    });
    let (status, body) = admin.post("/storage-pools", thin).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    running_on(env, admin, "thin").await
}

/// 풀 `pool`의 루트를 쓰는 켜진 컨테이너 `web`. 맥에서는 켜지 못하는 풀이 있어 가짜 하이퍼바이저에 바로 띄운다.
async fn running_on(env: &mut Env, admin: &Client, pool: &str) -> std::sync::Arc<FakeStorage> {
    env.pool_ready(pool).await;
    volume_in(env, pool, "web-root", VolumeContent::Rootfs).await;
    let storage = std::sync::Arc::new(FakeStorage::default());
    env.stop_runner().await;
    env.start_runner_with(storage.clone()).await;
    let mut body = request("web");
    body["spec"]["disks"][0]["volume"] = json!("web-root");
    let (status, body) = admin.post("/vms", body).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let web = vm(env, "web");
    let runtime = runtime(&web);
    env.hv.start(&runtime, None).await.unwrap();
    let mut spec = web.spec.clone();
    spec.node = Some(env.node);
    spec.power = PowerState::Running;
    env.cluster
        .update_spec(web.id, None, web.labels.clone(), &spec)
        .await
        .unwrap();
    let deadline = std::time::Instant::now() + common::WAIT;
    while vm(env, "web").status.phase != VmPhase::Running {
        assert!(std::time::Instant::now() < deadline, "it did not run");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    storage
}

/// 켜진 컨테이너는 에이전트 없이 얼리고 찍는다. 찍기가 실패해도 녹인다.
#[tokio::test]
async fn snapshots_freeze_the_file_system_and_always_thaw_it() {
    let (mut env, admin) = rig().await;
    let storage = running_on_thin(&mut env, &admin).await;
    let id = vm(&env, "web").id;
    let snapshot = async |name: &str| {
        let body = json!({ "name": name });
        let (status, task) = admin.post("/vms/web/snapshots", body).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{task}");
        admin.wait_task(&task).await
    };
    let done = snapshot("a").await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    let calls = ["freeze", "pause", "resume", "thaw"];
    assert_eq!(env.hv.pause_calls(id), calls);
    let (_, snapshots) = env.cluster.list::<SnapshotSpec>().unwrap();
    let consistency = serde_json::to_value(snapshots[0].status.consistency).unwrap();
    assert_eq!(consistency, "file-system");
    storage.fail_snapshot_create(volume_of(&env, "web").id);
    let done = snapshot("b").await;
    assert_eq!(done["status"]["state"], "failed", "{done}");
    assert_eq!(env.hv.pause_calls(id)[4..], calls);
}

/// 되돌리기는 격리를 풀지 않는다: 스냅샷 뒤에 끈 `nesting`이 `vm.container` 없이 되살아나지 않는다.
#[tokio::test]
async fn a_revert_keeps_the_isolation_of_now() {
    let (mut env, admin) = rig().await;
    running_on_thin(&mut env, &admin).await;
    let (status, task) = admin
        .post("/vms/web/snapshots", json!({ "name": "a" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    // 스냅샷 때는 켜져 있었던 것으로
    let (_, snapshots) = env.cluster.list::<SnapshotSpec>().unwrap();
    let mut spec = snapshots[0].spec.clone();
    spec.vm_spec.container.as_mut().unwrap().nesting = true;
    env.cluster
        .update_spec(snapshots[0].id, None, snapshots[0].labels.clone(), &spec)
        .await
        .unwrap();
    let (status, task) = admin.post("/vms/web/snapshots/a/revert", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let done = admin.wait_task(&task).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    let nesting = vm(&env, "web").spec.container.unwrap().nesting;
    assert!(!nesting);
}

/// 격리를 올리기 전의 스냅샷에서 복제해도 복제본은 지금의 격리를 따른다: 그 볼륨은 이제 노드가 마운트하지 않는 것이다.
#[tokio::test]
async fn a_clone_of_an_older_snapshot_keeps_the_isolation_of_now() {
    let (mut env, admin) = rig().await;
    running_on_thin(&mut env, &admin).await;
    let (status, task) = admin
        .post("/vms/web/snapshots", json!({ "name": "a" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(admin.wait_task(&task).await["status"]["state"], "succeeded");
    let mut web = vm(&env, "web");
    web.spec.container.as_mut().unwrap().isolation = ContainerIsolation::Vm;
    env.cluster
        .update_spec(web.id, None, web.labels.clone(), &web.spec)
        .await
        .unwrap();
    // 노드 커널을 함께 쓰는 복제본이면 `vm.container`가 들어 거절된다.
    let op = env.user("op", "operator").await;
    let body = json!({ "name": "copy", "snapshot": "a" });
    let (status, task) = op.post("/vms/web/clone", body).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
}

/// 루트를 늘린다. 켜진 컨테이너는 QEMU가 없으므로 파일 풀에서도 저장소가 먼저 늘리고, 노드가 파일 시스템을 늘린다.
#[tokio::test]
async fn a_root_grows_running_or_stopped() {
    for pool in ["local", "thin", "stopped"] {
        let (mut env, admin) = rig().await;
        let (storage, name) = match pool {
            "local" => (running_on(&mut env, &admin, pool).await, "web-root"),
            "thin" => (running_on_thin(&mut env, &admin).await, "web-root"),
            _ => {
                let storage = std::sync::Arc::new(FakeStorage::default());
                env.stop_runner().await;
                env.start_runner_with(storage.clone()).await;
                let (status, body) = admin.post("/vms", request("ct")).await;
                assert_eq!(status, StatusCode::CREATED, "{body}");
                (storage, "ct-root")
            }
        };
        let (_, volumes) = env.cluster.list::<VolumeSpec>().unwrap();
        let root = volumes.iter().find(|v| v.name == name).unwrap().id;
        storage.set_size(root, 1 << 30);
        let path = format!("/volumes/{name}/resize");
        let (status, task) = admin.post(&path, json!({ "size_bytes": 2u64 << 30 })).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{pool}: {task}");
        let done = admin.wait_task(&task).await;
        assert_eq!(done["status"]["state"], "succeeded", "{pool}: {done}");
        assert!(storage.calls().contains(&("resize", root)), "{pool}");
        let volume = env.cluster.get::<VolumeSpec>(root).unwrap().unwrap();
        assert_eq!(volume.spec.size_bytes, 2 << 30, "{pool}");
        if name == "web-root" {
            let id = vm(&env, "web").id;
            assert_eq!(env.hv.disk_size(id, 0), Some(2 << 30), "{pool}");
        }
    }
}

/// 스냅샷이 없는 풀에서 켜진 컨테이너를 찍거나 백업하면 될 수 있는 길을 알린다.
#[tokio::test]
async fn pools_without_snapshots_say_which_pools_have_them() {
    let (_env, admin) = rig().await;
    let (status, body) = admin.post("/vms", request("ct")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let err = refused(
        admin
            .post("/vms/ct/snapshots", json!({ "name": "s" }))
            .await,
        CONFLICT,
        "snapshot_unsupported",
    );
    let text = err["message"].as_str().unwrap();
    assert!(text.contains("LVM-thin or ZFS"), "{text}");
}

/// 복제본은 원본의 이름, 주소, id로 켜지지 않는다. 고치지 못하면 아무것도 남지 않는다.
#[tokio::test]
async fn a_clone_is_a_container_with_its_own_identity() {
    let (mut env, admin) = rig().await;
    let storage = std::sync::Arc::new(FakeStorage::default());
    env.stop_runner().await;
    env.start_runner_with(storage.clone()).await;
    let (status, body) = admin.post("/vms", request("ct")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    storage.set_size(volume_of(&env, "ct").id, 1 << 30);
    let clone = async |body: Value| {
        let (status, task) = admin.post("/vms/ct/clone", body).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{task}");
        admin.wait_task(&task).await
    };
    let done = clone(json!({ "name": "ct2" })).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    let (copy, root) = (vm(&env, "ct2"), volume_of(&env, "ct2"));
    assert!(copy.spec.container.is_some() && copy.spec.cloud_init.is_none());
    assert_eq!(root.spec.content, VolumeContent::Rootfs);
    assert_eq!(root.spec.format, ImageFormat::Raw);
    let builds = env.hv.rootfs_builds();
    let [(id, req)] = &builds[..] else {
        panic!("{builds:?}");
    };
    assert_eq!((*id, req.hostname.as_str()), (root.id, "ct2"));
    assert!(req.archive.is_none());
    assert!(req.networks[0].as_ref().unwrap().contains("DHCP=ipv4"));

    env.hv.fail_next_rootfs(DriverError::ToolFailed {
        tool: "building the container root",
        stderr: "broken".into(),
    });
    let done = clone(json!({ "name": "ct3" })).await;
    assert_eq!(done["status"]["state"], "failed", "{done}");
    assert_eq!(admin.get("/vms/ct3").await.0, StatusCode::NOT_FOUND);
    let (_, volumes) = env.cluster.list::<VolumeSpec>().unwrap();
    assert!(!volumes.iter().any(|v| v.name.starts_with("ct3")));

    let body = json!({ "name": "ct4", "cloud_init": { "hostname": "x" } });
    refused(
        admin.post("/vms/ct/clone", body).await,
        BAD,
        "container_conflicts",
    );
}

/// 손님이 켠 적 있는 루트는 복제할 때도 되살릴 때도 도우미 VM이 고친다. 노드는 마운트하지 않는다(계획 176).
#[tokio::test]
async fn a_guest_root_is_personalised_by_the_helper() {
    let dir = tempfile::Builder::new()
        .prefix("ct")
        .tempdir_in("/tmp")
        .unwrap();
    let hour = std::time::Duration::from_secs(3600);
    let node = common::file_restore::node_state(dir.path(), 1, hour, hour);
    let sessions = common::file_restore::sessions(dir.path(), Some(node.clone()));
    let (mut env, admin) = rig_with(move |s| s.file_restore = sessions).await;
    backup_targets(&env, &admin).await;
    volume(&env, "guest-root", VolumeContent::GuestRootfs).await;
    let root = dir.path().join("root");
    for d in ["etc/systemd/network", "etc/ssh", "root", "var/lib/dbus"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    std::fs::create_dir_all(root.join("usr/lib/systemd")).unwrap();
    std::fs::write(root.join("usr/lib/systemd/systemd"), "").unwrap();
    env.hv.set_restore_root(&root);
    let (status, body) = admin.post("/vms", strong("ct")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let source = volume_of(&env, "ct").id;
    let run = async |path: String, body: Value| {
        let (status, task) = admin.post(&path, body).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{task}");
        admin.wait_task(&task).await
    };

    let pool = env.dir.path().join("pool");
    std::fs::create_dir_all(&pool).unwrap();
    std::fs::write(pool.join(format!("{source}.raw")), vec![0u8; 1 << 20]).unwrap();
    let body = json!({ "name": "b", "store": "st" });
    let done = run("/vms/ct/backups".into(), body).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");

    let storage = std::sync::Arc::new(FakeStorage::default());
    storage.enable_sources();
    storage.set_size(source, 1 << 30);
    env.stop_runner().await;
    env.start_runner_with(storage.clone()).await;
    let hostname = || std::fs::read_to_string(root.join("etc/hostname")).unwrap();
    // 자리가 날 때까지 기다린다.
    let slot = node.try_open().unwrap();
    let free = async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        drop(slot);
    };
    let clone = run("/vms/ct/clone".into(), json!({ "name": "ct2" }));
    let (done, ()) = tokio::join!(clone, free);
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert_eq!(hostname().trim(), "ct2");
    let copy = volume_of(&env, "ct2");
    assert_eq!(copy.spec.content, VolumeContent::GuestRootfs);
    assert_eq!(
        vm(&env, "ct2").spec.container.unwrap().isolation,
        ContainerIsolation::Vm
    );
    let launches = env.hv.restore_launches();
    assert!(launches.len() == 1 && launches[0].writable, "{launches:?}");

    env.hv.fail_next_restore_helper(DriverError::ToolFailed {
        tool: "the helper VM",
        stderr: "broken".into(),
    });
    let done = run("/vms/ct/clone".into(), json!({ "name": "ct3" })).await;
    assert_eq!(done["status"]["state"], "failed", "{done}");
    assert_eq!(admin.get("/vms/ct3").await.0, StatusCode::NOT_FOUND);
    let (_, volumes) = env.cluster.list::<VolumeSpec>().unwrap();
    assert!(!volumes.iter().any(|v| v.name.starts_with("ct3")));

    let body = json!({ "name": "back", "pool": "local" });
    let done = run("/backups/b/restore".into(), body).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert_eq!(hostname().trim(), "back");
    assert_eq!(
        volume_of(&env, "back").spec.content,
        VolumeContent::GuestRootfs
    );
    assert!(env.hv.rootfs_builds().is_empty());
}

/// 루트를 고칠 도우미를 띄울 수 없는 노드는 디스크를 복사하기 전에 알린다.
#[tokio::test]
async fn a_node_without_helpers_says_so_before_copying() {
    let dir = tempfile::tempdir().unwrap();
    let hour = std::time::Duration::from_secs(3600);
    let node = common::file_restore::node_state(dir.path(), 0, hour, hour);
    let sessions = common::file_restore::sessions(dir.path(), Some(node));
    let (mut env, admin) = rig_with(move |s| s.file_restore = sessions).await;
    backup_targets(&env, &admin).await;
    volume(&env, "guest-root", VolumeContent::GuestRootfs).await;
    let (status, body) = admin.post("/vms", strong("ct")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let source = volume_of(&env, "ct").id;
    let pool = env.dir.path().join("pool");
    std::fs::create_dir_all(&pool).unwrap();
    std::fs::write(pool.join(format!("{source}.raw")), vec![0u8; 1 << 20]).unwrap();
    let run = async |path: &str, body: Value| {
        let (status, task) = admin.post(path, body).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{task}");
        admin.wait_task(&task).await
    };
    let done = run("/vms/ct/backups", json!({ "name": "b", "store": "st" })).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");

    let storage = std::sync::Arc::new(FakeStorage::default());
    storage.enable_sources();
    storage.set_size(source, 1 << 30);
    env.stop_runner().await;
    env.start_runner_with(storage.clone()).await;
    for (path, body) in [
        ("/vms/ct/clone", json!({ "name": "ct2" })),
        (
            "/backups/b/restore",
            json!({ "name": "back", "pool": "local" }),
        ),
    ] {
        let done = run(path, body).await;
        assert_eq!(done["status"]["state"], "failed", "{done}");
        assert!(done.to_string().contains("max_sessions is 0"), "{done}");
        assert_eq!(storage.calls(), [], "{path}");
    }
}

/// 컨테이너의 백업은 컨테이너로만 돌아온다: 루트 볼륨이고, 이름과 id가 새것이다.
#[tokio::test]
async fn a_backup_comes_back_as_a_container() {
    let (env, admin) = rig().await;
    env.pool_ready("local").await;
    backup_targets(&env, &admin).await;
    let (status, body) = admin.post("/vms", request("ct")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let pool = env.dir.path().join("pool");
    std::fs::create_dir_all(&pool).unwrap();
    let mut data = vec![0u8; 8 << 20];
    data[5 << 20..][..4096].fill(0x5a);
    std::fs::write(
        pool.join(format!("{}.raw", volume_of(&env, "ct").id)),
        &data,
    )
    .unwrap();
    for (name, to) in [
        ("b1", json!({ "pool": "bk" })),
        ("b2", json!({ "store": "st" })),
    ] {
        let mut body = to.clone();
        body["name"] = name.into();
        let (status, task) = admin.post("/vms/ct/backups", body).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{task}");
        let done = admin.wait_task(&task).await;
        assert_eq!(done["status"]["state"], "succeeded", "{done}");
        let new = format!("from-{name}");
        let body = json!({ "name": new, "pool": "local" });
        let (status, task) = admin.post(&format!("/backups/{name}/restore"), body).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{task}");
        let done = admin.wait_task(&task).await;
        assert_eq!(done["status"]["state"], "succeeded", "{done}");
        // 루트 안의 주소는 그대로 두고 알린다.
        let warning = done["status"]["error"].as_str().unwrap();
        assert!(
            warning.contains("keeps the address settings of eth0"),
            "{warning}"
        );
        let root = volume_of(&env, &new);
        assert!(vm(&env, &new).spec.container.is_some());
        assert_eq!(root.spec.content, VolumeContent::Rootfs);
        let file = pool.join(format!("{}.raw", root.id));
        assert!(
            std::fs::read(file).unwrap() == data,
            "{name}: the content differs"
        );
        let (id, req) = env.hv.rootfs_builds().pop().unwrap();
        assert_eq!((id, req.hostname.as_str()), (root.id, new.as_str()));
        assert_eq!((req.archive, req.networks), (None, vec![None]));
    }
}

/// 켜진 컨테이너의 저장소 백업은 임시 스냅샷을 읽는다. 읽지 못해도 스냅샷을 지우고 녹인 채 둔다.
#[tokio::test]
async fn a_running_container_is_backed_up_from_a_snapshot() {
    let (mut env, admin) = rig().await;
    backup_targets(&env, &admin).await;
    let storage = running_on_thin(&mut env, &admin).await;
    let body = json!({ "name": "b", "store": "st", "incremental": true });
    let (status, task) = admin.post("/vms/web/backups", body).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    // 가짜 저장소의 볼륨은 읽을 수 없다.
    let done = admin.wait_task(&task).await;
    let error = done["status"]["error"].as_str().unwrap();
    assert!(error.contains("cannot read volume"), "{error}");
    let web = vm(&env, "web");
    let root = volume_of(&env, "web").id;
    assert_eq!(storage.calls(), [("create", root), ("delete", root)]);
    assert_eq!(
        env.hv.pause_calls(web.id),
        ["freeze", "pause", "resume", "thaw"]
    );
}

/// 임시 스냅샷 뒤에 이어 돌리지 못하면 멈춘 채 오래 읽지 않고 실패한다(Q-1873).
#[tokio::test]
async fn a_store_backup_does_not_read_a_container_that_cannot_resume() {
    let (mut env, admin) = rig().await;
    backup_targets(&env, &admin).await;
    let storage = running_on_thin(&mut env, &admin).await;
    let web = vm(&env, "web").id;
    storage.pause();
    let body = json!({ "name": "b", "store": "st" });
    let (status, task) = admin.post("/vms/web/backups", body).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    storage.reached().await;
    env.hv.set_unresponsive(web, true);
    storage.resume();
    let done = admin.wait_task(&task).await;
    env.hv.set_unresponsive(web, false);
    let error = done["status"]["error"].as_str().unwrap();
    assert!(error.contains("cannot resume the container"), "{error}");
}

/// 다른 클러스터가 보낸 디스크에는 무엇이든 들어 있을 수 있다. 노드 커널이 마운트할 루트로 받지 않는다.
#[tokio::test]
async fn containers_are_not_received_from_other_clusters() {
    let (env, admin) = rig().await;
    backup_targets(&env, &admin).await;
    let id = uuid::Uuid::now_v7();
    let manifest = json!({
        "version": 1, "backup": id, "vm": uuid::Uuid::now_v7(), "vm_name": "ct",
        "vm_spec": request("ct")["spec"],
        "disks": [{ "name": "disk0", "file": "disk0.qcow2", "virtual_bytes": 1 << 20, "stored_bytes": 3 }],
        "uefi_vars": false, "created_at": 1_793_077_629u64,
    });
    let origin = json!({
        "cluster": "main", "ca_fingerprint": format!("sha256:{}", "ab".repeat(32)), "backup": id,
    });
    let mut body = json!({ "pool": "bk", "manifest": manifest, "origin": origin });
    refused(
        admin.post("/backups/receive", body.clone()).await,
        CONFLICT,
        "container_unsupported",
    );
    // 자기 커널을 쓰면 노드가 마운트하지 않는다.
    body["manifest"]["vm_spec"]["container"] = json!({ "isolation": "vm" });
    env.without_feature(CONTAINER_VM).await;
    refused(
        admin.post("/backups/receive", body.clone()).await,
        CONFLICT,
        "cluster_upgrading",
    );
    env.with_feature(CONTAINER_VM).await;
    let (status, body) = admin.post("/backups/receive", body).await;
    assert!(status.is_success(), "{body}");
}
