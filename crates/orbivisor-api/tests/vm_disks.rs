//! 계획 88(쿠버네티스 연동) 서버 몫의 디스크: serial·WWN·virtio-scsi 버스의 기능 게이트·검사(88-1)와 실행 중 scsi LUN 붙이기.
//! Mock 하이퍼바이저와 가짜 저장소(FakeStorage)로 돈다.

mod common;

use std::sync::Arc;

use common::{Client, Env, FakeStorage, vm_request};
use orbivisor_types::node::{DISK_IDS, HOTPLUG, NodeHotplug, NodeSpec};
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
        },
    );
    env.cluster.create(&pool).await.unwrap();
    env.pool_ready("local").await;
    for name in ["boot", "boot-b", "pv-a", "pv-b", "pv-c"] {
        let mut volume: Volume = Resource::new(
            name,
            VolumeSpec {
                pool: "local".into(),
                size_bytes: 1 << 20,
                format: ImageFormat::Qcow2,
                content: Default::default(),
                base: None,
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
