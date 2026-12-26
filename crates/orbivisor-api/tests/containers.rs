//! 계획 175: 시스템 컨테이너 API — 기능 `containers` 게이트 409, 함께 쓸 수 없는 칸 400 `container_conflicts`, 권한
//! `vm.container`, 루트 볼륨 400 `rootfs_volume`, 만든 뒤 바꾸지 못함 400 `container_immutable`, 하지 못하는 작업 409
//! `container_unsupported`. 볼륨은 기록만 만든다.

mod common;

use axum::Router;
use axum::routing::get;
use common::{Client, Env, FakeStorage, vm_request};
use orbivisor_driver::DriverError;
use orbivisor_types::container::NodeContainers;
use orbivisor_types::node::{CONTAINERS, NodeSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::{Volume, VolumeContent, VolumePhase, VolumeSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};

/// 컨테이너를 켤 수 있는 노드 하나, 풀 `local`, 루트 볼륨 `ct-root`와 디스크 볼륨 `disk`
async fn rig() -> (Env, Client) {
    let env = Env::start_with(
        |_| {},
        |cluster| async move {
            let me = cluster.get_by_name::<NodeSpec>("node1").unwrap().unwrap();
            let mut status = me.status.clone();
            if !status.features.iter().any(|f| f == CONTAINERS) {
                status.features.push(CONTAINERS.into());
            }
            status.containers = Some(NodeContainers {
                ready: true,
                reason: None,
                lxcfs: false,
            });
            cluster
                .update_status::<NodeSpec>(me.id, &status)
                .await
                .unwrap();
        },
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
    let mut volume: Volume = Resource::new(
        name,
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: "local".into(),
            size_bytes: 1 << 30,
            format: ImageFormat::Raw,
            content,
            base: None,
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
    ] {
        let (status, body) = admin.post(path, body).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (CONFLICT, Some("container_unsupported")),
            "{path}: {body}"
        );
    }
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
    assert!(!req.archive.exists());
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
