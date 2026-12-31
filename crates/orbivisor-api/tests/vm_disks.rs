//! 계획 88(쿠버네티스 연동) 서버 몫의 디스크: serial·WWN·virtio-scsi 버스의 기능 게이트·검사(88-1)와 실행 중 scsi LUN 붙이기,
//! 볼륨 붙이기·떼기 끝점·가운데 떼기·권한 `vm.disk`(88-2).
//! Mock 하이퍼바이저와 가짜 저장소(FakeStorage)로 돈다.

mod common;

use std::sync::Arc;

use common::{Client, Env, FakeStorage, vm_request};
use orbivisor_types::node::{DISK_ATTACH, DISK_IDS, HOTPLUG, NodeHotplug, NodeSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::{ImageFormat, NO_PORT};
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec, Volume, VolumePhase, VolumeSpec};
use orbivisor_types::vm::{DiskBus, DiskSpec, RunningHardware, Vm, VmSpec, Wwn};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

const ALL: NodeHotplug = NodeHotplug {
    cpu: true,
    memory: true,
    memory_prealloc: true,
};

/// 핫플러그 능력이 다 있는 이 노드, Task 실행기가 가짜 저장소를 쓰는 환경과 dir 풀 `local`의 Ready 볼륨 `boot`·`boot-b`·
/// `pv-a`·`pv-b`·`pv-c`(qcow2)
async fn setup() -> (Env, Arc<FakeStorage>) {
    let mut env = Env::start().await;
    let mut n = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    n.status.hotplug = Some(ALL);
    assert!(n.status.features.iter().any(|f| f == HOTPLUG));
    env.cluster
        .update_status::<NodeSpec>(env.node, &n.status)
        .await
        .unwrap();
    let pool = Resource::new(
        "local",
        StoragePoolSpec {
            backend: PoolBackend::Dir {
                path: env.dir.path().join("pool"),
            },
            nodes: vec![],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    env.cluster.create(&pool).await.unwrap();
    env.pool_ready("local").await;
    for name in ["boot", "boot-b", "pv-a", "pv-b", "pv-c"] {
        let mut volume: Volume = Resource::new(
            name,
            VolumeSpec {
                shared: false,
                encryption: None,
                pool: "local".into(),
                size_bytes: 1 << 20,
                format: ImageFormat::Qcow2,
                content: Default::default(),
                base: None,
                replica_of: None,
            },
        );
        volume.status.phase = VolumePhase::Ready;
        volume.status.node = Some(env.node);
        env.cluster.create(&volume).await.unwrap();
    }
    let storage = Arc::new(FakeStorage::default());
    env.stop_runner().await;
    env.start_runner_with(storage.clone()).await;
    (env, storage)
}

/// 이 노드가 기능 `feature`를 모르는 것으로 적는다(옛 노드처럼).
async fn drop_feature(env: &Env, feature: &str) {
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.features.retain(|f| f != feature);
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
}

fn vm(env: &Env, id: Uuid) -> Vm {
    env.cluster.get::<VmSpec>(id).unwrap().unwrap()
}

fn hardware(env: &Env, id: Uuid) -> RunningHardware {
    vm(env, id).status.hardware.expect("running hardware")
}

fn succeeded(task: &Value) {
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
}

/// 켜서 기록이 생긴 VM `name`: 디스크 `boot`(virtio-blk, 이름이 `node-b`면 `boot-b`), `tweak`으로 스펙을 더 바꾼다.
async fn running_vm(env: &Env, admin: &Client, name: &str, tweak: impl FnOnce(&mut Value)) -> Uuid {
    let mut req = vm_request(name);
    let boot = if name == "node-b" { "boot-b" } else { "boot" };
    req["spec"]["disks"] = json!([{ "volume": boot, "bus": "virtio-blk" }]);
    tweak(&mut req["spec"]);
    let (status, vm) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    succeeded(&admin.act(name, "start").await);
    let id = vm["id"].as_str().unwrap().parse().unwrap();
    hardware(env, id);
    id
}

fn scsi(volume: &str, serial: &str, wwn: u64) -> DiskSpec {
    DiskSpec {
        shared: false,
        read_only: false,
        volume: volume.into(),
        bus: DiskBus::Scsi,
        boot_order: None,
        serial: Some(serial.into()),
        wwn: Some(Wwn(wwn)),
    }
}

/// 저장소의 스펙을 `f`로 고쳐 `PUT /vms/{id}`로 보낸다: (상태, 응답 헤더 `orbivisor-task`, 본문)
async fn put(
    env: &Env,
    admin: &Client,
    id: Uuid,
    f: impl Fn(&mut VmSpec),
) -> (StatusCode, Option<String>, Value) {
    let current = vm(env, id);
    let mut spec = current.spec.clone();
    f(&mut spec);
    admin
        .put_task(
            &format!("/vms/{id}"),
            json!({ "labels": current.labels, "spec": spec }),
        )
        .await
}

/// 88-1: serial·WWN·scsi 버스는 검사(겹침 400 `disk_id_conflict`, 꼴 400)를 받고, 모든 노드가 `disk-ids`를 알아야 한다(409
/// `cluster_upgrading`). 칸을 쓰지 않는 VM은 기능과 상관없다.
#[tokio::test]
async fn disk_ids_are_validated_and_need_the_feature() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    let mut req = vm_request("k8s-node");
    req["spec"]["scsi_controller"] = json!(true);
    req["spec"]["disks"] = json!([
        { "volume": "boot", "bus": "virtio-blk", "serial": "root" },
        { "volume": "pv-a", "bus": "scsi", "serial": "ov01", "wwn": "0x5000000000000001" },
    ]);
    let (status, body) = admin.post("/vms", req.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["spec"]["disks"][1]["wwn"], "0x5000000000000001");
    assert_eq!(body["spec"]["disks"][1]["bus"], "scsi");
    assert_eq!(body["spec"]["scsi_controller"], true);

    // 한 VM 안에서 겹치는 serial·WWN
    let mut dup = vm_request("dup");
    dup["spec"]["disks"] = json!([
        { "volume": "pv-b", "bus": "scsi", "serial": "same" },
        { "volume": "pv-c", "bus": "virtio-blk", "serial": "same" },
    ]);
    let (status, body) = admin.post("/vms", dup.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "disk_id_conflict");
    dup["spec"]["disks"] = json!([
        { "volume": "pv-b", "bus": "scsi", "wwn": "0x5000000000000009" },
        { "volume": "pv-c", "bus": "scsi", "wwn": "0x5000000000000009" },
    ]);
    let (status, body) = admin.post("/vms", dup.clone()).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("disk_id_conflict")),
        "{body}"
    );
    // 꼴이 틀린 serial·NAA-5가 아닌 WWN·SATA WWN·숫자 WWN
    for disk in [
        json!({ "volume": "pv-b", "bus": "scsi", "serial": "a,b" }),
        json!({ "volume": "pv-b", "bus": "scsi", "wwn": "0x6000000000000001" }),
        json!({ "volume": "pv-b", "bus": "sata", "wwn": "0x5000000000000001" }),
        json!({ "volume": "pv-b", "bus": "scsi", "wwn": 5 }),
    ] {
        dup["spec"]["disks"] = json!([disk]);
        let (status, body) = admin.post("/vms", dup.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{disk} {body}");
        assert_ne!(body["code"], "disk_id_conflict", "{body}");
    }

    // 섞인 판: 새 칸은 409, 칸을 쓰지 않는 VM은 그대로 된다.
    drop_feature(&env, DISK_IDS).await;
    req["name"] = json!("k8s-node-2");
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading");
    let mut plain = vm_request("plain");
    plain["spec"]["disks"] = json!([{ "volume": "pv-b", "bus": "virtio-blk" }]);
    let (status, body) = admin.post("/vms", plain).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // 저장한 스펙에도 새 칸이 없다(옛 노드가 푼다).
    let id: Uuid = body["id"].as_str().unwrap().parse().unwrap();
    let stored = serde_json::to_value(&vm(&env, id).spec).unwrap();
    assert_eq!(
        stored["disks"][0],
        json!({ "volume": "pv-b", "bus": "virtio-blk", "boot_order": null })
    );
    assert!(stored.get("scsi_controller").is_none());
}

/// 88-1: 컨트롤러를 두고 켠 VM은 PUT으로 scsi LUN을 루트 포트 없이 붙인다(배치의 포트 자리는 `NO_PORT`). 컨트롤러 없이 켠
/// VM은 409 `hotplug_unavailable`이고, `scsi_controller`를 켜면 다음 재시작 때 적용할 보류다.
#[tokio::test]
async fn scsi_luns_are_hot_added_on_the_controller() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    let id = running_vm(&env, &admin, "node-a", |s| {
        s["scsi_controller"] = json!(true)
    })
    .await;
    let layout = hardware(&env, id).layout.unwrap();
    assert!(layout.scsi_controller);

    let (status, task, body) = put(&env, &admin, id, |s| {
        s.disks.push(scsi("pv-a", "ov-a", 0x5000_0000_0000_000a));
        s.disks.push(scsi("pv-b", "ov-b", 0x5000_0000_0000_000b));
    })
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    succeeded(&admin.wait_task(&json!({ "id": task.unwrap() })).await);
    let hw = hardware(&env, id);
    assert_eq!(hw.disks.len(), 3);
    assert_eq!(hw.disks[2].serial.as_deref(), Some("ov-b"));
    assert_eq!(hw.layout.as_ref().unwrap().disk_ports, [NO_PORT, NO_PORT]);
    let devices = env.hv.devices(id);
    assert!(
        devices.contains(&"disk1-dev".to_string()) && devices.contains(&"disk2-dev".to_string())
    );

    // 컨트롤러 없이 켠 VM
    let plain = running_vm(&env, &admin, "node-b", |_| {}).await;
    let (status, task, body) = put(&env, &admin, plain, |s| {
        s.disks.push(scsi("pv-c", "ov-c", 0x5000_0000_0000_000c));
    })
    .await;
    assert_eq!((status, task), (StatusCode::CONFLICT, None), "{body}");
    assert_eq!(body["code"], "hotplug_unavailable");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("without a SCSI controller"),
        "{body}"
    );
    let (status, task, body) = put(&env, &admin, plain, |s| s.scsi_controller = true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    succeeded(&admin.wait_task(&json!({ "id": task.unwrap() })).await);
    let pending = hardware(&env, plain).pending;
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert_eq!(
        (
            pending[0].field.as_str(),
            pending[0].running.as_str(),
            pending[0].wanted.as_str()
        ),
        ("scsi_controller", "off", "on")
    );
}

/// 끝점 `path`에 `method`로 보낸다: (상태, 머리 `orbivisor-task`, 본문)
async fn call(
    admin: &Client,
    method: reqwest::Method,
    path: &str,
    body: Value,
) -> (StatusCode, Option<String>, Value) {
    let (status, headers, body) = admin.send_headers(method, path, body).await;
    let task = headers
        .get("orbivisor-task")
        .map(|v| v.to_str().unwrap().to_string());
    (status, task, body)
}

async fn attach(admin: &Client, vm: &str, body: Value) -> (StatusCode, Option<String>, Value) {
    call(
        admin,
        reqwest::Method::POST,
        &format!("/vms/{vm}/disks"),
        body,
    )
    .await
}

async fn detach(admin: &Client, vm: &str, volume: &str) -> (StatusCode, Option<String>, Value) {
    call(
        admin,
        reqwest::Method::DELETE,
        &format!("/vms/{vm}/disks/{volume}"),
        Value::Null,
    )
    .await
}

fn volume_id(env: &Env, name: &str) -> Uuid {
    env.cluster
        .get_by_name::<VolumeSpec>(name)
        .unwrap()
        .unwrap()
        .id
}

/// 88-2: 꺼진 VM은 스펙만 바꾸고 Task가 없다. 서버가 serial·WWN을 볼륨 id에서 채우고, 버스는 컨트롤러가 있으면 scsi다.
/// 붙이기·떼기 모두 멱등이다(같은 것 200, 없는 것 204). 볼륨은 id로도 이름으로도 가리킨다.
#[tokio::test]
async fn disks_attach_and_detach_idempotently_on_a_stopped_vm() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    let mut req = vm_request("k8s-w1");
    req["spec"]["disks"] = json!([{ "volume": "boot", "bus": "virtio-blk" }]);
    req["spec"]["scsi_controller"] = json!(true);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let pv = volume_id(&env, "pv-a");
    let hex = pv.simple().to_string();

    let (status, task, body) = attach(&admin, "k8s-w1", json!({ "volume": pv.to_string() })).await;
    assert_eq!((status, task), (StatusCode::OK, None), "{body}");
    assert_eq!(
        body,
        json!({ "disk": {
            "volume": "pv-a", "bus": "scsi", "boot_order": null,
            "serial": format!("ov{}", &hex[32 - 18..]),
            "wwn": format!("0x5{}", &hex[32 - 15..]),
        } })
    );
    let stored = env
        .cluster
        .get_by_name::<VmSpec>("k8s-w1")
        .unwrap()
        .unwrap();
    assert_eq!(stored.spec.disks.len(), 2);
    let revision = stored.revision;
    // 같은 것 다시: 200, 바뀜 없음
    let (status, _, again) =
        attach(&admin, "k8s-w1", json!({ "volume": "pv-a", "bus": "scsi" })).await;
    assert_eq!((status, &again), (StatusCode::OK, &body), "{again}");
    let now = env
        .cluster
        .get_by_name::<VmSpec>("k8s-w1")
        .unwrap()
        .unwrap();
    assert_eq!(now.revision, revision);
    // virtio-blk·읽기 전용·준 serial
    let (status, _, body) = attach(
        &admin,
        "k8s-w1",
        json!({ "volume": "pv-b", "bus": "virtio-blk", "serial": "pvb", "read_only": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["disk"],
        json!({ "volume": "pv-b", "bus": "virtio-blk", "boot_order": null, "serial": "pvb", "read_only": true })
    );

    // 떼기: 있으면 200(뗀 디스크), 없으면 204 — 이름으로도 id로도
    let (status, task, body) = detach(&admin, "k8s-w1", &pv.to_string()).await;
    assert_eq!((status, task), (StatusCode::OK, None), "{body}");
    assert_eq!(body["disk"]["volume"], "pv-a");
    let (status, _, body) = detach(&admin, "k8s-w1", "pv-a").await;
    assert_eq!((status, body), (StatusCode::NO_CONTENT, json!("")));
    let (status, _, _) = detach(&admin, "k8s-w1", "no-such-volume").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let disks: Vec<String> = env
        .cluster
        .get_by_name::<VmSpec>("k8s-w1")
        .unwrap()
        .unwrap()
        .spec
        .disks
        .iter()
        .map(|d| d.volume.clone())
        .collect();
    assert_eq!(disks, ["boot", "pv-b"]);
}

/// 88-2: 도는 VM에 scsi LUN 셋을 붙이고 가운데(둘째)를 뗀다 — 뒤 디스크의 QEMU 번호·LUN은 그대로이고(배치의 `disk_slots`), 다음에
/// 붙이는 디스크는 마지막 번호 다음이다. 켤 때 단 virtio-blk는 409 `vm_running`.
#[tokio::test]
async fn luns_are_detached_from_the_middle_of_a_running_vm() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    let id = running_vm(&env, &admin, "node-a", |s| {
        s["scsi_controller"] = json!(true)
    })
    .await;
    for pv in ["pv-a", "pv-b", "pv-c"] {
        let (status, task, body) = attach(&admin, "node-a", json!({ "volume": pv })).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["task"].as_str(), task.as_deref(), "{body}");
        succeeded(&admin.wait_task(&json!({ "id": task.unwrap() })).await);
    }
    // 다 붙은 뒤 다시 붙이기: 도는 Task가 없어 Task 없이 200
    let (status, task, _) = attach(&admin, "node-a", json!({ "volume": "pv-b" })).await;
    assert_eq!((status, task), (StatusCode::OK, None));
    let hw = hardware(&env, id);
    assert_eq!(hw.disks.len(), 4);
    assert!(hw.layout.as_ref().unwrap().disk_slots.is_empty());

    let (status, task, body) = detach(&admin, "node-a", "pv-b").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    succeeded(&admin.wait_task(&json!({ "id": task.unwrap() })).await);
    let hw = hardware(&env, id);
    let volumes: Vec<&str> = hw.disks.iter().map(|d| d.volume.as_str()).collect();
    assert_eq!(volumes, ["boot", "pv-a", "pv-c"]);
    let layout = hw.layout.as_ref().unwrap();
    assert_eq!(layout.disk_slots, [0, 1, 3]);
    assert_eq!(layout.disk_ports, [NO_PORT, NO_PORT]);
    let devices = env.hv.devices(id);
    assert!(devices.contains(&"disk3-dev".to_string()), "{devices:?}");
    assert!(!devices.contains(&"disk2-dev".to_string()), "{devices:?}");
    assert!(hw.pending.is_empty(), "{:?}", hw.pending);

    // 다시 붙이면 번호 4
    let (status, task, body) = attach(&admin, "node-a", json!({ "volume": "pv-b" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    succeeded(&admin.wait_task(&json!({ "id": task.unwrap() })).await);
    assert_eq!(hardware(&env, id).layout.unwrap().disk_slots, [0, 1, 3, 4]);
    assert!(env.hv.devices(id).contains(&"disk4-dev".to_string()));

    // 켤 때 단 virtio-blk
    let (status, task, body) = detach(&admin, "node-a", "boot").await;
    assert_eq!((status, task), (StatusCode::CONFLICT, None), "{body}");
    assert_eq!(body["code"], "vm_running");

    // 섞인 판: PUT의 가운데 떼기도 409 `cluster_upgrading`(배치에 번호 표를 남긴다), 끝에서 떼기는 그대로 된다.
    drop_feature(&env, DISK_ATTACH).await;
    let (status, task, body) =
        put(&env, &admin, id, |s| s.disks.retain(|d| d.volume != "pv-a")).await;
    assert_eq!((status, task), (StatusCode::CONFLICT, None), "{body}");
    assert_eq!(body["code"], "cluster_upgrading");
    let (status, task, body) = put(&env, &admin, id, |s| {
        s.disks.pop();
    })
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    succeeded(&admin.wait_task(&json!({ "id": task.unwrap() })).await);
    assert_eq!(hardware(&env, id).layout.unwrap().disk_slots, [0, 1, 3]);
}

/// 88-2: 게스트가 시간 안에 내려 주지 않은 떼기는 스펙에서 빠진 채 QEMU에 남는다. 다시 부르면 떼기를 다시 하는 Task를 주고, 게스트가
/// 내려 주면 끝난다(그 뒤 204).
#[tokio::test]
async fn a_held_detach_is_retried_by_calling_again() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    let id = running_vm(&env, &admin, "node-a", |_| {}).await;
    let (status, task, body) = attach(
        &admin,
        "node-a",
        json!({ "volume": "pv-a", "bus": "virtio-blk" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    succeeded(&admin.wait_task(&json!({ "id": task.unwrap() })).await);
    env.hv.hold_unplug(id, true);
    let (status, task, body) = detach(&admin, "node-a", "pv-a").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let done = admin.wait_task(&json!({ "id": task.unwrap() })).await;
    assert_eq!(done["status"]["state"], "failed", "{done}");
    let hw = hardware(&env, id);
    assert_eq!(hw.unplugging, ["disk1-dev"]);
    assert!(vm(&env, id).spec.disks.iter().all(|d| d.volume != "pv-a"));
    // 다른 VM은 아직 붙일 수 없다(QEMU가 쥔다).
    let _other = running_vm(&env, &admin, "node-b", |_| {}).await;
    let (status, _, body) = attach(&admin, "node-b", json!({ "volume": "pv-a" })).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("volume_in_use")),
        "{body}"
    );
    assert_eq!(body["details"]["vm"], "node-a");
    // 게스트가 내려 준다 → 다시 부르면 떼기 Task가 끝내고 그 뒤는 204
    env.hv.hold_unplug(id, false);
    let (status, task, body) = detach(&admin, "node-a", "pv-a").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    succeeded(&admin.wait_task(&json!({ "id": task.unwrap() })).await);
    assert!(hardware(&env, id).unplugging.is_empty());
    let (status, _, _) = detach(&admin, "node-a", "pv-a").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

/// 88-2: 409 넷 — 다른 VM에 붙은 볼륨(`volume_in_use`, `details.vm`), 다르게 붙은 같은 볼륨(`volume_in_use`), 컨트롤러 없이 켠
/// VM에 scsi(`hotplug_unavailable`), 섞인 판(`cluster_upgrading` — 끝점과 `vm.disk` 역할)
#[tokio::test]
async fn attach_conflicts() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    let mut req = vm_request("holder");
    req["spec"]["disks"] = json!([{ "volume": "pv-c", "bus": "virtio-blk" }]);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let _plain = running_vm(&env, &admin, "node-a", |_| {}).await;

    let (status, _, body) = attach(&admin, "node-a", json!({ "volume": "pv-c" })).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("volume_in_use")),
        "{body}"
    );
    assert_eq!(body["details"]["vm"], "holder");
    let (status, _, body) =
        attach(&admin, "node-a", json!({ "volume": "pv-a", "bus": "scsi" })).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("hotplug_unavailable")),
        "{body}"
    );
    let (status, _, body) = attach(
        &admin,
        "holder",
        json!({ "volume": "pv-c", "serial": "other" }),
    )
    .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("volume_in_use")),
        "{body}"
    );
    let (status, _, body) = attach(&admin, "node-a", json!({ "volume": "no-such" })).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    drop_feature(&env, DISK_ATTACH).await;
    for (status, body) in [
        attach(&admin, "holder", json!({ "volume": "pv-a" })).await,
        detach(&admin, "holder", "pv-c").await,
    ]
    .map(|(s, _, b)| (s, b))
    {
        assert_eq!(
            (status, &body["code"]),
            (StatusCode::CONFLICT, &json!("cluster_upgrading")),
            "{body}"
        );
    }
    let (status, body) = admin
        .post(
            "/access-roles",
            json!({ "name": "csi", "privileges": ["vm.disk"] }),
        )
        .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("cluster_upgrading")),
        "{body}"
    );
}

/// 88-2: `vm.disk`(와 풀의 `storage.allocate`)만 가진 범위 토큰은 붙이고 뗄 수 있고, `PUT /vms`는 403이다. 볼 수 없는 VM은 404.
#[tokio::test]
async fn a_token_with_only_vm_disk_attaches_but_cannot_change_the_spec() {
    let (env, _) = setup().await;
    let admin = env.admin().await;
    let mut req = vm_request("k8s-w1");
    req["spec"]["disks"] = json!([{ "volume": "boot", "bus": "virtio-blk" }]);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let token = |privileges: Value| json!({ "name": "csi", "scope": { "privileges": privileges, "targets": [{ "type": "root" }] } });
    let client = |secret: &Value| Client {
        base: admin.base.clone(),
        http: reqwest::Client::new(),
        token: Some(secret.as_str().unwrap().to_string()),
    };
    let (status, body) = admin
        .post("/tokens", token(json!(["vm.disk", "storage.allocate"])))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let csi = client(&body["secret"]);
    let (status, _, body) = attach(&csi, "k8s-w1", json!({ "volume": "pv-a" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, body) = detach(&csi, "k8s-w1", "pv-a").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let current = vm(
        &env,
        env.cluster
            .get_by_name::<VmSpec>("k8s-w1")
            .unwrap()
            .unwrap()
            .id,
    );
    let (status, body) = csi
        .put(
            "/vms/k8s-w1",
            json!({ "labels": current.labels, "spec": current.spec }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    // 풀의 `storage.allocate`가 없으면 붙이기 403(떼기는 VM 권한만)
    let (status, body) = admin.post("/tokens", json!({ "name": "csi-2", "scope": { "privileges": ["vm.disk"], "targets": [{ "type": "root" }] } })).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let narrow = client(&body["secret"]);
    let (status, _, body) = attach(&narrow, "k8s-w1", json!({ "volume": "pv-a" })).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    // 권한 없는 범위(`vm.power`만)는 403
    let (status, body) = admin.post("/tokens", json!({ "name": "csi-3", "scope": { "privileges": ["vm.power"], "targets": [{ "type": "root" }] } })).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let power = client(&body["secret"]);
    let (status, _, body) = detach(&power, "k8s-w1", "boot").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

/// 88-2: 계량(계획 87)이 켜져 있으면 꺼진 VM에 붙이기 한 번이 VM 사건 하나(`changed`, 디스크 둘)를 낸다.
#[tokio::test]
async fn an_attach_is_one_metering_event() {
    use orbivisor_types::metering::{EventKind, Shape, SubjectKind};
    let (env, _) = setup().await;
    let admin = env.admin().await;
    let (status, body) = admin
        .patch(
            "/settings",
            json!({ "metering": { "enabled": true } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut req = vm_request("k8s-w1");
    req["spec"]["disks"] = json!([{ "volume": "boot", "bus": "virtio-blk" }]);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id: Uuid = body["id"].as_str().unwrap().parse().unwrap();
    let before = env
        .cluster
        .metering_events(SubjectKind::Vm, id)
        .unwrap()
        .len();
    let (status, _, body) = attach(&admin, "k8s-w1", json!({ "volume": "pv-a" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let events = env.cluster.metering_events(SubjectKind::Vm, id).unwrap();
    assert_eq!(events.len(), before + 1, "{events:?}");
    let last = events.last().unwrap();
    assert_eq!(last.kind, EventKind::Changed);
    let Shape::Vm(shape) = &last.shape else {
        panic!("not a VM shape: {last:?}");
    };
    assert_eq!(shape.disks.len(), 2, "{shape:?}");
}
