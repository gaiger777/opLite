//! 계획 94-3 배치·노드 그룹: GPU VM은 GPU 노드로만 놓이고 자리가 없으면 409 `insufficient_gpu`(무엇이 왜 모자란지),
//! 리더 관리자(`GpuStatusTicker`)가 노드 그룹 멤버와 풀 상태(노드·자리)를 셈해 쓰고, 배치 규칙·HA 그룹·VM 배치의
//! `node_group`이 그 멤버를 본다. 풀·그룹은 저장소에 직접 넣는다(CRUD는 94-7). 볼륨은 만들지 않는다(CI `check` 잡에
//! qemu-img가 없다).

mod common;

use common::{Client, Env, vm_request};
use orbivisor_api::GpuStatusTicker;
use orbivisor_types::gpu::{
    GpuAssignment, GpuAuto, GpuDevice, GpuIsolation, GpuMode, GpuPool, GpuPoolSpec, GpuSelector,
    NodeGpus, NodeGroup, NodeGroupSpec, PoolCapacity, PoolNodeStatus,
};
use orbivisor_types::node::{FEATURES, Fencing, Node, NodeHa, NodeSpec, NodeStatus};
use orbivisor_types::placement::{HaGroup, HaGroupSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::vm::{Arch, VmSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

/// 실행기도 reconciler도 없는 노드(모든 기능, HA 가능)를 저장소에만 만든다. `gpus`개의 A100(`20b5`, 격리, vfio-pci)
async fn add_node(env: &Env, name: &str, gpus: u8, labels: &[(&str, &str)]) -> Uuid {
    let mut node: Node = Resource::new(
        name,
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "127.0.0.2:0".into(),
            maintenance: false,
            witness: false,
            roles: None,
            gpu: None,
        },
    );
    for (k, v) in labels {
        node.labels.insert(k.to_string(), v.to_string());
    }
    node.status = NodeStatus {
        online: true,
        cpus: 4,
        memory_mib: 4096,
        hypervisor: "mock".into(),
        arch: Some(Arch::Aarch64),
        features: FEATURES.iter().map(|f| f.to_string()).collect(),
        version: Some(orbivisor_types::version::BUILD.into()),
        ha: Some(NodeHa {
            fencing: Fencing::Process,
            recover_after_secs: 7,
            fence_after_secs: None,
        }),
        gpus: (gpus > 0).then(|| NodeGpus {
            devices: (0..gpus)
                .map(|i| GpuDevice {
                    address: format!("0000:4{i}:00.0"),
                    vendor_id: "10de".into(),
                    device_id: "20b5".into(),
                    iommu_group: Some(u32::from(i)),
                    isolation: GpuIsolation::Isolated,
                    driver: Some("vfio-pci".into()),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }),
        ..Default::default()
    };
    env.cluster.create(&node).await.unwrap();
    node.id
}

async fn add_pool(env: &Env) -> Uuid {
    let pool: GpuPool = Resource::new(
        "a100",
        GpuPoolSpec {
            mode: GpuMode::Passthrough,
            select: Some(GpuSelector {
                vendor_id: "10de".into(),
                device_ids: vec!["20b5".into()],
                ..Default::default()
            }),
            devices: vec![],
            vgpu_types: vec![],
            mig_layout: vec![],
            allowed_folders: vec![],
            description: None,
            enabled: true,
        },
    );
    env.cluster.create(&pool).await.unwrap();
    pool.id
}

async fn add_group(env: &Env, name: &str, spec: NodeGroupSpec) -> Uuid {
    let group: NodeGroup = Resource::new(name, spec);
    env.cluster.create(&group).await.unwrap();
    group.id
}

/// 관리자 한 번 돌리기(이 노드가 리더)
async fn tick(env: &Env) {
    GpuStatusTicker::new(env.state.clone()).tick_once().await;
}

fn group_members(env: &Env, id: Uuid) -> Vec<String> {
    env.cluster
        .get::<NodeGroupSpec>(id)
        .unwrap()
        .unwrap()
        .status
        .members
}

fn gpu_vm(name: &str) -> Value {
    let mut req = vm_request(name);
    req["spec"]["power"] = json!("running");
    req["spec"]["gpus"] = json!([{ "pool": "a100" }]);
    req
}

fn running(name: &str) -> Value {
    let mut req = vm_request(name);
    req["spec"]["power"] = json!("running");
    req
}

async fn placed(env: &Env, admin: &Client, req: Value) -> Uuid {
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id: Uuid = serde_json::from_value(body["id"].clone()).unwrap();
    env.cluster
        .get::<VmSpec>(id)
        .unwrap()
        .unwrap()
        .spec
        .node
        .unwrap()
}

/// 두 노드(이 노드 node1은 GPU 없음, gpu1은 A100 하나) 중 GPU VM은 gpu1로만 간다. 장치가 하나라 둘째 GPU VM은 409
/// `insufficient_gpu`이고 글에 노드마다 까닭이 있다. GPU 없는 VM은 그대로 놓인다.
#[tokio::test]
async fn gpu_vms_go_only_to_gpu_nodes_and_a_shortage_says_why() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let gpu1 = add_node(&env, "gpu1", 1, &[]).await;
    add_pool(&env).await;
    assert_eq!(placed(&env, &admin, gpu_vm("train")).await, gpu1);

    let (status, body) = admin.post("/vms", gpu_vm("train2")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "insufficient_gpu", "{body}");
    assert_eq!(
        body["message"],
        "no node has 1 free GPU in gpu pool a100 (gpu1: 1 in use; node1: no device of gpu pool a100 on this node)"
    );
    assert!(
        env.cluster
            .get_by_name::<VmSpec>("train2")
            .unwrap()
            .is_none()
    );
    // GPU를 청하지 않는 VM은 GPU와 상관없다.
    let (status, body) = admin.post("/vms", running("web")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // 노드를 준 GPU VM도 그 노드의 GPU 자리를 본다.
    let mut pinned = gpu_vm("pinned");
    pinned["spec"]["node"] = json!(env.node);
    let (status, body) = admin.post("/vms", pinned).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "insufficient_gpu", "{body}");
}

/// 관리자가 노드 그룹 멤버(손 ∪ 레이블 ∪ GPU 자동)와 풀 상태(노드·장치·준비·자리 — 쓴 것은 VM 할당)를 셈해 쓰고, 바뀔
/// 때만 쓴다.
#[tokio::test]
async fn the_leader_computes_group_members_and_pool_capacity() {
    let env = Env::start().await;
    let gpu1 = add_node(&env, "gpu1", 2, &[]).await;
    add_node(&env, "gpu2", 1, &[("rack", "r1")]).await;
    add_node(&env, "cpu1", 0, &[("rack", "r1")]).await;
    let pool = add_pool(&env).await;
    let auto = add_group(
        &env,
        "gpu",
        NodeGroupSpec {
            auto_gpu: Some(GpuAuto { pool: None }),
            ..Default::default()
        },
    )
    .await;
    let rack = add_group(
        &env,
        "rack",
        NodeGroupSpec {
            nodes: vec!["node1".into()],
            selector: Some("rack=r1".into()),
            ..Default::default()
        },
    )
    .await;
    // gpu1의 장치 하나를 쓰는 VM
    let mut vm: orbivisor_types::vm::Vm = Resource::new(
        "user",
        serde_json::from_value(
            json!({ "cpu": { "cores": 1 }, "memory_mib": 256, "machine": "virt" }),
        )
        .unwrap(),
    );
    vm.status.gpus = vec![GpuAssignment {
        pool: "a100".into(),
        profile: None,
        node: gpu1,
        address: "0000:40:00.0".into(),
        vgpu: None,
        mig: None,
    }];
    env.cluster.create(&vm).await.unwrap();

    tick(&env).await;
    assert_eq!(group_members(&env, auto), ["gpu1", "gpu2"]);
    assert_eq!(group_members(&env, rack), ["cpu1", "gpu2", "node1"]);
    let status = env
        .cluster
        .get::<GpuPoolSpec>(pool)
        .unwrap()
        .unwrap()
        .status;
    assert_eq!(
        status.nodes,
        vec![
            PoolNodeStatus {
                node: "gpu1".into(),
                devices: vec!["0000:40:00.0".into(), "0000:41:00.0".into()],
                ready: true,
                error: None,
            },
            PoolNodeStatus {
                node: "gpu2".into(),
                devices: vec!["0000:40:00.0".into()],
                ready: true,
                error: None,
            },
        ]
    );
    assert_eq!(
        status.capacity,
        vec![PoolCapacity {
            profile: None,
            total: 3,
            used: 1,
        }]
    );
    // 바뀐 것이 없으면 쓰지 않는다.
    let revision = env.cluster.revision();
    assert!(!GpuStatusTicker::new(env.state.clone()).tick_once().await);
    assert_eq!(env.cluster.revision(), revision);
}

/// 배치 규칙 `node_group`(VM과 노드), HA 그룹 `node_group`(멤버 우선순위 0, restricted), VM `placement.node_group`(hard)이
/// 멤버를 본다. VM의 `placement`는 `pinned`가 아니어도 노드 그룹이 있으면 남고, 없는 그룹은 400이다.
#[tokio::test]
async fn rules_ha_groups_and_vm_placement_use_node_groups() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let small = add_node(&env, "small", 0, &[("tier", "small")]).await;
    let group = add_group(
        &env,
        "smalls",
        NodeGroupSpec {
            selector: Some("tier=small".into()),
            ..Default::default()
        },
    )
    .await;
    tick(&env).await;
    assert_eq!(group_members(&env, group), ["small"]);

    // 배치 규칙
    let (status, body) = admin
        .post(
            "/placement-rules",
            json!({ "name": "to-small", "spec": { "kind": "node-affinity", "vms": ["ruled"], "node_group": "smalls" } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(placed(&env, &admin, running("ruled")).await, small);

    // HA 그룹
    let ha: HaGroup = Resource::new(
        "ha-small",
        HaGroupSpec {
            nodes: vec![],
            node_group: Some("smalls".into()),
            restricted: true,
            nofailback: false,
        },
    );
    env.cluster.create(&ha).await.unwrap();
    let mut req = running("ha-vm");
    req["spec"]["ha"] = json!({ "state": "started", "group": "ha-small" });
    assert_eq!(placed(&env, &admin, req).await, small);

    // VM 배치의 노드 그룹(hard): pinned가 아니어도 저장된다.
    let mut req = running("grouped");
    req["spec"]["placement"] = json!({ "node_group": "smalls" });
    assert_eq!(placed(&env, &admin, req).await, small);
    let (_, body) = admin.get("/vms/grouped").await;
    assert_eq!(
        body["spec"]["placement"],
        json!({ "pinned": false, "node_group": "smalls" })
    );
    // 노드 그룹도 고정도 없으면 옛 모양 그대로(쓰지 않음)
    let mut req = vm_request("plain");
    req["spec"]["placement"] = json!({ "pinned": false, "mode": "soft" });
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(body["spec"].get("placement").is_none(), "{body}");
    // 없는 그룹
    let mut req = vm_request("lost");
    req["spec"]["placement"] = json!({ "node_group": "nope" });
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["message"], "node group \"nope\" not found");
}

/// 계획 126: Intel Flex 170(xe, VF 몫 형식)을 가진 노드와 vgpu 풀 — 리더가 프로필마다 자리를 세고(준비 = 몫 형식을 냄),
/// `--gpu flex:FLEX170-4` VM은 그 노드로 놓이며, 넷이 차면 다섯째는 409, 다른 형식(`FLEX170-8`)은 GPU가 그 형식에 쓰이는
/// 동안 막힌다. 준비 점검은 xe 줄을 보이고, 그 VF를 `select.vf` passthrough 풀이 가지지 못한다.
#[tokio::test]
async fn intel_share_vgpu_is_placed_like_nvidia_vgpu() {
    use orbivisor_types::gpu::{GpuVendor, SriovVfs, share_driver, share_types};
    let env = Env::start().await;
    let admin = env.admin().await;
    let flex_node = add_node(&env, "flex1", 0, &[]).await;
    let mut node = env.cluster.get::<NodeSpec>(flex_node).unwrap().unwrap();
    let mut pf = GpuDevice {
        address: "0000:4d:00.0".into(),
        vendor: GpuVendor::Intel,
        vendor_id: "8086".into(),
        device_id: "56c0".into(),
        model: "Intel Data Center GPU Flex 170".into(),
        iommu_group: Some(50),
        isolation: GpuIsolation::Isolated,
        driver: Some("xe".into()),
        vfs: Some(SriovVfs {
            total: 31,
            enabled: 0,
        }),
        ..Default::default()
    };
    pf.vgpu_types = share_types(&pf, share_driver(&pf, false).unwrap());
    let vf = GpuDevice {
        address: "0000:4d:00.1".into(),
        vf_of: Some(pf.address.clone()),
        vgpu_types: vec![],
        vfs: None,
        driver: None,
        ..pf.clone()
    };
    node.status.gpus = Some(NodeGpus {
        iommu: orbivisor_types::gpu::IommuState {
            enabled: true,
            interrupt_remapping: true,
        },
        vfio: true,
        devices: vec![pf, vf],
        ..Default::default()
    });
    env.cluster
        .update_status::<NodeSpec>(flex_node, &node.status)
        .await
        .unwrap();
    let select = |vf: bool| {
        Some(GpuSelector {
            vendor_id: "8086".into(),
            vf,
            ..Default::default()
        })
    };
    let pool: GpuPool = Resource::new(
        "flex",
        GpuPoolSpec {
            mode: GpuMode::Vgpu,
            select: select(false),
            devices: vec![],
            vgpu_types: vec!["FLEX170-4".into(), "FLEX170-8".into()],
            mig_layout: vec![],
            allowed_folders: vec![],
            description: None,
            enabled: true,
        },
    );
    env.cluster.create(&pool).await.unwrap();
    let vfs: GpuPool = Resource::new(
        "flex-vfs",
        GpuPoolSpec {
            mode: GpuMode::Passthrough,
            select: select(true),
            devices: vec![],
            vgpu_types: vec![],
            mig_layout: vec![],
            allowed_folders: vec![],
            description: None,
            enabled: true,
        },
    );
    env.cluster.create(&vfs).await.unwrap();

    tick(&env).await;
    let status = env
        .cluster
        .get::<GpuPoolSpec>(pool.id)
        .unwrap()
        .unwrap()
        .status;
    assert_eq!(
        status.nodes,
        vec![PoolNodeStatus {
            node: "flex1".into(),
            devices: vec!["0000:4d:00.0".into()],
            ready: true,
            error: None,
        }]
    );
    assert_eq!(
        status.capacity,
        vec![
            PoolCapacity {
                profile: Some("FLEX170-4".into()),
                total: 4,
                used: 0,
            },
            PoolCapacity {
                profile: Some("FLEX170-8".into()),
                total: 8,
                used: 0,
            },
        ]
    );
    // VF는 vgpu 풀 PF의 것이라 passthrough VF 풀에 들지 않는다.
    let vf_status = env
        .cluster
        .get::<GpuPoolSpec>(vfs.id)
        .unwrap()
        .unwrap()
        .status;
    assert!(vf_status.nodes.is_empty(), "{vf_status:?}");

    let share_vm = |name: &str, profile: &str| {
        let mut req = vm_request(name);
        req["spec"]["power"] = json!("running");
        req["spec"]["gpus"] = json!([{ "pool": "flex", "profile": profile }]);
        req
    };
    let mut ids = Vec::new();
    for i in 0..4 {
        let req = share_vm(&format!("v{i}"), "FLEX170-4");
        let (status, body) = admin.post("/vms", req).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let id: Uuid = serde_json::from_value(body["id"].clone()).unwrap();
        let mut vm = env.cluster.get::<VmSpec>(id).unwrap().unwrap();
        assert_eq!(vm.spec.node, Some(flex_node));
        // 노드가 켠 것처럼 할당을 적는다.
        vm.status.gpus = vec![GpuAssignment {
            pool: "flex".into(),
            profile: Some("FLEX170-4".into()),
            node: flex_node,
            address: "0000:4d:00.0".into(),
            vgpu: Some(orbivisor_types::gpu::VgpuSlot {
                type_id: "sriov-4".into(),
                vf: Some(format!("0000:4d:00.{}", i + 1)),
                ..Default::default()
            }),
            mig: None,
        }];
        env.cluster
            .update_status::<VmSpec>(id, &vm.status)
            .await
            .unwrap();
        ids.push(id);
    }
    let (status, body) = admin.post("/vms", share_vm("v5", "FLEX170-4")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "insufficient_gpu", "{body}");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("FLEX170-4 full on 0000:4d:00.0 (4/4)"),
        "{body}"
    );
    let (status, body) = admin.post("/vms", share_vm("v8", "FLEX170-8")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("GPU types in use: FLEX170-4×4"),
        "{body}"
    );
    // 허용하지 않은 형식은 400
    let (status, body) = admin.post("/vms", share_vm("v1x", "FLEX170-1")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, check) = admin.get("/nodes/flex1/gpu-check").await;
    assert_eq!(status, StatusCode::OK, "{check}");
    let line = check["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["item"] == "0000:4d:00.0")
        .unwrap()
        .clone();
    assert_eq!(line["state"], "ok", "{check}");
    assert_eq!(
        line["detail"],
        "vgpu gpu pool flex, Intel SR-IOV (xe), 0 of 31 VFs enabled, profiles FLEX170-1, FLEX170-2, FLEX170-4, FLEX170-8, FLEX170-16"
    );
}
