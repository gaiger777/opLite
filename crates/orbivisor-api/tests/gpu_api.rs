//! 계획 94-7 GPU API: 풀·노드 그룹 CRUD(읽기 `cluster.read`, 쓰기 `cluster.admin`), 장치 겹침 409 `gpu_device_taken`, 쓰는
//! 풀 409 `gpu_pool_in_use`, 가리키는 그룹 409 `node_group_in_use`, 미리 보기 `?dry_run=true`의 `bind`, 클러스터 GPU 표·노드
//! 점검, 노드 `gpu` 설정, VM `gpus`의 `gpu.use`·`allowed_folders`(403)·모양(400), 폴더 할당량 `gpus`(409), `cluster.read`가
//! 없는 사용자의 `insufficient_gpu` 글. 볼륨은 만들지 않는다(CI `check` 잡에 qemu-img가 없다).

mod common;

use common::{Client, Env, vm_request};
use orbivisor_types::gpu::{GpuDevice, GpuIsolation, NodeGpus};
use orbivisor_types::node::{FEATURES, Node, NodeSpec, NodeStatus};
use orbivisor_types::resource::Resource;
use orbivisor_types::vm::Arch;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

/// 실행기 없는 노드(모든 기능)를 저장소에만 만든다. A100(`20b5`, 격리) `gpus`개 — 드라이버는 `driver`.
async fn add_node(env: &Env, name: &str, gpus: u8, driver: &str) -> Uuid {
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
    node.status = NodeStatus {
        online: true,
        cpus: 4,
        memory_mib: 4096,
        hypervisor: "mock".into(),
        arch: Some(Arch::Aarch64),
        features: FEATURES.iter().map(|f| f.to_string()).collect(),
        version: Some(orbivisor_types::version::BUILD.into()),
        gpus: Some(NodeGpus {
            devices: (0..gpus)
                .map(|i| GpuDevice {
                    address: format!("0000:4{i}:00.0"),
                    vendor_id: "10de".into(),
                    device_id: "20b5".into(),
                    iommu_group: Some(u32::from(i)),
                    isolation: GpuIsolation::Isolated,
                    driver: Some(driver.into()),
                    functions: vec![format!("0000:4{i}:00.1")],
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

fn pool_request(name: &str, spec: Value) -> Value {
    json!({ "name": name, "spec": spec })
}

fn a100() -> Value {
    json!({ "mode": "passthrough", "select": { "vendor_id": "10de", "device_ids": ["20b5"] } })
}

fn gpu_vm(name: &str, pool: &str) -> Value {
    let mut req = vm_request(name);
    req["spec"]["power"] = json!("running");
    req["spec"]["gpus"] = json!([{ "pool": pool }]);
    req
}

/// 풀 `a100`을 청하고(그리고 `node`의 첫 장치를 쓰는) VM을 저장소에만 만든다(실행기가 없다).
async fn add_gpu_vm(env: &Env, name: &str, node: Option<Uuid>) {
    let mut vm: orbivisor_types::vm::Vm = Resource::new(
        name,
        serde_json::from_value(json!({
            "cpu": { "cores": 1 }, "memory_mib": 256, "machine": "virt", "gpus": [{ "pool": "a100" }]
        }))
        .unwrap(),
    );
    if let Some(node) = node {
        vm.status.gpus = vec![orbivisor_types::gpu::GpuAssignment {
            pool: "a100".into(),
            profile: None,
            node,
            address: "0000:40:00.0".into(),
            vgpu: None,
            mig: None,
        }];
    }
    env.cluster.create(&vm).await.unwrap();
}

async fn created(c: &Client, path: &str, body: Value) -> Value {
    let (status, out) = c.post(path, body).await;
    assert_eq!(status, StatusCode::CREATED, "{path}: {out}");
    out
}

/// 풀·그룹 CRUD와 권한, 겹침·쓰는 풀·가리키는 그룹, 미리 보기
#[tokio::test]
async fn pools_and_groups_crud_conflicts_and_dry_run() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let viewer = env.user("v", "viewer").await;
    add_node(&env, "gpu1", 2, "nvidia").await;

    // 미리 보기: 쓰지 않고 가질 장치와 vfio-pci에 묶을 함수(같은 슬롯 함수 포함)
    let (status, body) = admin
        .post("/gpu-pools?dry_run=true", pool_request("a100", a100()))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["bind"],
        json!([
            { "node": "gpu1", "address": "0000:40:00.0", "functions": ["0000:40:00.0", "0000:40:00.1"] },
            { "node": "gpu1", "address": "0000:41:00.0", "functions": ["0000:41:00.0", "0000:41:00.1"] },
        ])
    );
    assert_eq!(
        body["devices"],
        json!([{ "node": "gpu1", "address": "0000:40:00.0" }, { "node": "gpu1", "address": "0000:41:00.0" }])
    );
    assert_eq!(admin.get("/gpu-pools/a100").await.0, StatusCode::NOT_FOUND);

    // 쓰기는 cluster.admin, 읽기는 cluster.read
    let (status, _) = viewer
        .post("/gpu-pools", pool_request("a100", a100()))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let pool = created(&admin, "/gpu-pools", pool_request("a100", a100())).await;
    assert_eq!(pool["spec"]["mode"], "passthrough");
    let (status, list) = viewer.get("/gpu-pools").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["items"][0]["name"], "a100");

    // 장치를 적은 풀이 이미 다른 풀의 장치를 가리키면 409
    let (status, body) = admin
        .post(
            "/gpu-pools",
            pool_request(
                "pinned",
                json!({ "mode": "passthrough", "devices": [{ "node": "gpu1", "address": "0000:41:00.0" }] }),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "gpu_device_taken");
    assert_eq!(
        body["details"],
        json!({ "pool": "a100", "node": "gpu1", "address": "0000:41:00.0" })
    );
    // 없는 노드는 400
    let (status, _) = admin
        .post(
            "/gpu-pools",
            pool_request(
                "lost",
                json!({ "mode": "passthrough", "devices": [{ "node": "nope", "address": "0000:41:00.0" }] }),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 노드 그룹 — 풀 셀렉터가 가리키면 지울 수 없다.
    let (status, _) = viewer
        .post(
            "/node-groups",
            json!({ "name": "g", "spec": { "nodes": ["gpu1"] } }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    created(
        &admin,
        "/node-groups",
        json!({ "name": "g", "spec": { "nodes": ["gpu1"] } }),
    )
    .await;
    let (status, body) = admin
        .post(
            "/node-groups",
            json!({ "name": "bad", "spec": { "nodes": ["nope"] } }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let mut spec = a100();
    spec["select"]["node_group"] = json!("g");
    let (status, body) = admin
        .put("/gpu-pools/a100", json!({ "spec": spec }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["select"]["node_group"], "g");
    let (status, body) = admin.delete("/node-groups/g").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "node_group_in_use");
    assert_eq!(body["details"]["users"], json!(["gpu_pool/a100"]));
    let (status, group) = viewer.get("/node-groups/g").await;
    assert_eq!(status, StatusCode::OK, "{group}");

    // 풀을 쓰는(청한) VM이 있으면 지울 수 없다.
    add_gpu_vm(&env, "train", None).await;
    let (status, body) = admin.delete("/gpu-pools/a100").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "gpu_pool_in_use");
    assert_eq!(body["details"]["vms"], json!(["train"]));
    // 청한 프로필이 새 설정에서 되지 않으면 바꿀 수 없다(passthrough → vgpu에 프로필 없음).
    let (status, body) = admin
        .put(
            "/gpu-pools/a100",
            json!({ "spec": { "mode": "vgpu", "select": { "vendor_id": "10de" }, "vgpu_types": ["nvidia-1"] } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "gpu_pool_in_use");

    // VM을 지우면 풀도 그룹도 지울 수 있다.
    let vm = env
        .cluster
        .get_by_name::<orbivisor_types::vm::VmSpec>("train")
        .unwrap()
        .unwrap();
    env.cluster
        .delete::<orbivisor_types::vm::VmSpec>(vm.id, None)
        .await
        .unwrap();
    let (status, body) = admin.delete("/gpu-pools/a100").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = admin.delete("/node-groups/g").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// 클러스터 GPU 표(노드·주소 차례, 가진 풀·VM 할당), 노드 점검, 노드 `gpu` 설정(모양 400, 빈 설정은 지움)
#[tokio::test]
async fn gpu_table_node_check_and_node_config() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let viewer = env.user("v", "viewer").await;
    let gpu1 = add_node(&env, "gpu1", 2, "vfio-pci").await;
    created(&admin, "/gpu-pools", pool_request("a100", a100())).await;
    add_gpu_vm(&env, "train", Some(gpu1)).await;

    let (status, list) = viewer.get("/gpus").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{list}");
    assert_eq!(
        (
            &items[0]["node_name"],
            &items[0]["device"]["address"],
            &items[0]["pool"]
        ),
        (&json!("gpu1"), &json!("0000:40:00.0"), &json!("a100"))
    );
    assert_eq!(items[0]["uses"][0]["vm_name"], "train", "{list}");
    assert!(items[1].get("uses").is_none(), "{list}");
    assert!(items[0].get("sample").is_none(), "{list}");

    let (status, check) = viewer.get("/nodes/gpu1/gpu-check").await;
    assert_eq!(status, StatusCode::OK, "{check}");
    assert!(!check["items"].as_array().unwrap().is_empty(), "{check}");
    let (status, check) = viewer.get("/nodes/node1/gpu-check").await;
    assert_eq!(status, StatusCode::OK, "{check}");
    assert_eq!(check["items"][0]["item"], "gpus", "{check}");
    assert_eq!(check["items"][0]["state"], "warn", "{check}");

    // 노드 GPU 설정: 쓰기는 cluster.admin, 잘못된 주소는 400, 빈 설정은 지운다.
    let (_, node) = admin.get("/nodes/gpu1").await;
    let mut spec = node["spec"].clone();
    spec["gpu"] = json!({ "exclude": ["0000:41:00.0"] });
    let (status, _) = viewer
        .put("/nodes/gpu1", json!({ "spec": spec.clone() }), None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = admin
        .put("/nodes/gpu1", json!({ "spec": spec.clone() }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["gpu"]["exclude"], json!(["0000:41:00.0"]));
    let (_, list) = admin.get("/gpus").await;
    assert!(list["items"][1].get("pool").is_none(), "{list}");
    spec["gpu"] = json!({ "exclude": ["not-an-address"] });
    let (status, body) = admin
        .put("/nodes/gpu1", json!({ "spec": spec.clone() }), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    spec["gpu"] = json!({});
    let (status, body) = admin
        .put("/nodes/gpu1", json!({ "spec": spec }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["spec"].get("gpu").is_none(), "{body}");
}

/// VM `gpus`: 모양(400), 풀의 허락한 폴더(403), 폴더의 `gpu.use`(403), 폴더 할당량 `gpus`(409 `quota_exceeded`),
/// `cluster.read`가 없는 사용자에게 `insufficient_gpu`의 노드마다 까닭을 뗀다(94-3에서 빠진 시험).
#[tokio::test]
async fn vm_gpus_need_gpu_use_allowed_folders_and_quota() {
    let env = Env::start().await;
    let admin = env.admin().await;
    add_node(&env, "gpu1", 2, "vfio-pci").await;
    created(&admin, "/gpu-pools", pool_request("a100", a100())).await;
    let team = created(&admin, "/folders", json!({ "name": "team", "kind": "vm" })).await;
    let team = team["id"].as_str().unwrap().to_string();
    let other = created(&admin, "/folders", json!({ "name": "other", "kind": "vm" })).await;
    let other = other["id"].as_str().unwrap().to_string();

    // 모양: 없는 풀
    let (status, body) = admin.post("/vms", gpu_vm("x", "nope")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // 허락한 폴더: team만
    let mut spec = a100();
    spec["allowed_folders"] = json!([team]);
    let (status, body) = admin
        .put("/gpu-pools/a100", json!({ "spec": spec }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut req = gpu_vm("elsewhere", "a100");
    req["spec"]["folder"] = json!(other);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body["message"],
        "gpu pool \"a100\" is not allowed for VMs in this folder"
    );

    // gpu.use 없이 만들 수 있는 역할(root 권한 없음)
    let (status, role) = admin
        .post(
            "/access-roles",
            json!({ "name": "maker", "privileges": ["vm.create", "vm.config", "vm.power", "vm.delete"] }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{role}");
    let (status, user) = admin
        .post(
            "/users",
            json!({ "name": "u", "password": "password-1", "role": "none" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{user}");
    let grant = |role: Value| {
        json!({
            "principal": { "type": "user", "id": user["id"] },
            "role": role,
            "target": { "type": "folder", "id": team },
        })
    };
    created(
        &admin,
        "/grants",
        grant(json!({ "type": "custom", "id": role["id"] })),
    )
    .await;
    let u = env.login("u", "password-1").await;
    let mut req = gpu_vm("mine", "a100");
    req["spec"]["folder"] = json!(team);
    req["spec"]["nics"] = json!([]);
    let (status, body) = u.post("/vms", req.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body["message"],
        "permission denied: giving a VM GPUs needs gpu.use on its folder"
    );
    // 운영자(gpu.use 있음)를 폴더에 주면 된다.
    created(
        &admin,
        "/grants",
        grant(json!({ "type": "builtin", "role": "operator" })),
    )
    .await;
    let (status, body) = u.post("/vms", req.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // 할당량: team은 a100 하나까지 — 둘째를 켜면 409
    let (status, body) = admin
        .patch(
            &format!("/folders/{team}"),
            json!({ "quota": { "gpus": { "a100": 1 } } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    req["name"] = json!("mine2");
    let (status, body) = u.post("/vms", req.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "quota_exceeded");
    assert_eq!(body["details"]["dimension"], "gpus:a100");
    assert_eq!(body["details"]["limit"], 1);
    // 꺼 둔 VM은 세지 않는다.
    req["spec"]["power"] = json!("stopped");
    let (status, body) = u.post("/vms", req.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = admin
        .patch(
            &format!("/folders/{team}"),
            json!({ "quota": { "gpus": {} } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = admin
        .patch(
            &format!("/folders/{team}"),
            json!({ "quota": { "gpus": { "Not A Pool!": 1 } } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // GPU 둘 다 쓴 뒤: cluster.read 없는 사용자는 노드마다 까닭 없이, 관리자는 까닭과 함께
    req["name"] = json!("mine3");
    req["spec"]["power"] = json!("running");
    let (status, body) = u.post("/vms", req.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    req["name"] = json!("mine4");
    let (status, body) = u.post("/vms", req.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "insufficient_gpu");
    assert_eq!(body["message"], "no node has 1 free GPU in gpu pool a100");
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .starts_with("no node has 1 free GPU in gpu pool a100 ("),
        "{body}"
    );
}

/// 되돌리기가 GPU를 되살릴 때 풀의 허락한 폴더는 스냅샷 때가 아니라 지금 폴더로 본다(Q-1974).
#[tokio::test]
async fn revert_checks_gpus_against_the_current_folder() {
    let env = Env::start().await;
    let admin = env.admin().await;
    add_node(&env, "gpu1", 1, "vfio-pci").await;
    let team = created(&admin, "/folders", json!({ "name": "team", "kind": "vm" })).await;
    let other = created(&admin, "/folders", json!({ "name": "other", "kind": "vm" })).await;
    let mut pool = a100();
    pool["allowed_folders"] = json!([team["id"]]);
    created(&admin, "/gpu-pools", pool_request("a100", pool)).await;
    let mut req = gpu_vm("web", "a100");
    req["spec"]["folder"] = team["id"].clone();
    req["spec"]["power"] = json!("stopped");
    let mut spec = created(&admin, "/vms", req).await["spec"].clone();
    let (status, task) = admin
        .post("/vms/web/snapshots", json!({ "name": "with-gpu" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    spec["gpus"] = json!([]);
    let (status, body) = admin.put("/vms/web", json!({ "spec": spec }), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = admin
        .post(
            &format!("/folders/{}/members", other["id"].as_str().unwrap()),
            json!({ "items": [{ "kind": "vm", "key": "web" }] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = admin
        .post("/vms/web/snapshots/with-gpu/revert", Value::Null)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body["message"],
        "gpu pool \"a100\" is not allowed for VMs in this folder"
    );
}
