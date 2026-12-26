//! 계획 94-5 모든 이동 길: GPU VM은 라이브로 옮기지 않는다. 노드 셋 — 이 노드 node1(A100 하나, 가짜 sysfs의 vfio-pci —
//! reconciler가 GPU를 잡아 켠다), 저장소에만 있는 gpu2(A100 하나)와 cpu1(GPU 없음). gpu2·cpu1은 시험의 가짜 reconciler가
//! 켜고 끈다(고장 낸 노드는 켜기를 포기한다). 꺼서 옮기기(`POST /vms/{key}/move` + `vm-move-cold`), 라이브 마이그레이션 409,
//! 비우기의 GPU 정책(block·restart·stop), HA의 GPU 자리 기다림과 복구, 시뮬레이션의 GPU 자리, 복원의 GPU 풀 맵, 복제의
//! 장치 고정 빼기, 클러스터 사이 라이브 옮기기 409. 볼륨은 만들지 않거나 FakeStorage로 복원한다(CI `check` 잡에 qemu-img가
//! 없다).

mod common;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Client, Env, FakeStorage, WAIT, vm_request};
use orbivisor_api::{HaManager, HaManagerConfig};
use orbivisor_cluster::Cluster;
use orbivisor_types::backup::{
    Backup, BackupManifest, BackupPhase, BackupSpec, BackupStatus, MANIFEST_FILE, MANIFEST_VERSION,
    backup_dir,
};
use orbivisor_types::gpu::{
    GpuDevice, GpuIsolation, GpuMode, GpuMovePolicy, GpuPool, GpuPoolSpec, GpuRequest, GpuSelector,
    NodeGpus,
};
use orbivisor_types::node::{FEATURES, Fencing, Node, NodeHa, NodeSpec, NodeStatus};
use orbivisor_types::remote::RemoteSpec;
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec};
use orbivisor_types::vm::{Arch, PowerState, Vm, VmHa, VmPhase, VmSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tempfile::TempDir;
use uuid::Uuid;

const ADDR: &str = "0000:40:00.0";

fn a100(i: u8) -> GpuDevice {
    GpuDevice {
        address: format!("0000:4{i}:00.0"),
        vendor_id: "10de".into(),
        device_id: "20b5".into(),
        iommu_group: Some(u32::from(i)),
        isolation: GpuIsolation::Isolated,
        driver: Some("vfio-pci".into()),
        ..Default::default()
    }
}

/// vfio-pci에 묶인 A100 하나의 가짜 sysfs
fn sysfs() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("sys/bus/pci/drivers/vfio-pci")).unwrap();
    let dev = dir.path().join("sys/bus/pci/devices").join(ADDR);
    std::fs::create_dir_all(&dev).unwrap();
    std::os::unix::fs::symlink("../../drivers/vfio-pci", dev.join("driver")).unwrap();
    dir
}

/// 실행기도 reconciler도 없는 노드(모든 기능, HA 가능 — `recover_after`초)
async fn add_node(env: &Env, name: &str, gpus: u8, recover_after: u64) -> Uuid {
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
        ha: Some(NodeHa {
            fencing: Fencing::Process,
            recover_after_secs: recover_after,
            fence_after_secs: None,
        }),
        gpus: (gpus > 0).then(|| NodeGpus {
            devices: (0..gpus).map(a100).collect(),
            ..Default::default()
        }),
        ..Default::default()
    };
    env.cluster.create(&node).await.unwrap();
    node.id
}

async fn add_pool(env: &Env, name: &str) {
    let pool: GpuPool = Resource::new(
        name,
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
}

/// 시험의 노드들
struct Rig {
    env: Env,
    _sys: TempDir,
    gpu2: Uuid,
    /// 켜기를 포기하는 가짜 노드
    broken: Arc<Mutex<HashSet<Uuid>>>,
    fake: tokio::task::JoinHandle<()>,
}

impl Rig {
    /// node1은 A100 하나(가짜 sysfs), HA 가능. gpu2(A100 하나)·cpu1은 가짜 reconciler가 켠다. GPU 풀 `a100`.
    async fn start() -> Self {
        Self::start_with(&[]).await
    }

    /// `failed`: 리스를 갱신하지 않아 곧 죽은 것으로 보는 GPU 노드(가짜 reconciler 없음, HA 시험)
    async fn start_with(failed: &[&str]) -> Self {
        let sys = sysfs();
        let root = sys.path().to_path_buf();
        let env = Env::start_with(
            move |c| {
                c.gpu_alloc = Arc::new(orbivisor_reconciler::GpuAllocator::new(c.node, root));
            },
            |cluster: Arc<Cluster>| async move {
                let me = cluster.get_by_name::<NodeSpec>("node1").unwrap().unwrap();
                let mut status = me.status.clone();
                status.gpus = Some(NodeGpus {
                    devices: vec![a100(0)],
                    ..Default::default()
                });
                status.ha = Some(NodeHa {
                    fencing: Fencing::Process,
                    recover_after_secs: 60,
                    fence_after_secs: None,
                });
                cluster
                    .update_status::<NodeSpec>(me.id, &status)
                    .await
                    .unwrap();
            },
        )
        .await;
        let gpu2 = add_node(&env, "gpu2", 1, 60).await;
        let cpu1 = add_node(&env, "cpu1", 0, 60).await;
        for name in failed {
            add_node(&env, name, 1, 1).await;
        }
        add_pool(&env, "a100").await;
        let broken: Arc<Mutex<HashSet<Uuid>>> = Arc::default();
        let fake = fake_reconciler(env.cluster.clone(), vec![gpu2, cpu1], broken.clone());
        Self {
            env,
            _sys: sys,
            gpu2,
            broken,
            fake,
        }
    }

    fn vm(&self, name: &str) -> Vm {
        self.env
            .cluster
            .get_by_name::<VmSpec>(name)
            .unwrap()
            .unwrap()
    }

    /// 노드 `node`에 둔 GPU VM(`a100` 하나)을 만들고 켜지기를 기다린다.
    /// `extra`는 스펙에 더할 칸(예: `gpu_policy`, `ha`)이다.
    async fn gpu_vm(&self, admin: &Client, name: &str, node: Uuid, extra: Value) -> Vm {
        let mut req = vm_request(name);
        req["spec"]["power"] = json!("running");
        req["spec"]["node"] = json!(node);
        req["spec"]["gpus"] = json!([{ "pool": "a100" }]);
        for (k, v) in extra.as_object().unwrap() {
            req["spec"][k] = v.clone();
        }
        let (status, body) = admin.post("/vms", req).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        self.until_running(name, node).await
    }

    /// 원하는 전원 상태를 저장소에 바로 쓴다(저장소에만 있는 노드의 VM은 전원 Task를 돌릴 실행기가 없다).
    async fn set_power(&self, name: &str, power: PowerState) {
        let vm = self.vm(name);
        let mut spec = vm.spec.clone();
        spec.power = power;
        self.env
            .cluster
            .update_spec(vm.id, None, vm.labels, &spec)
            .await
            .unwrap();
    }

    async fn until_running(&self, name: &str, node: Uuid) -> Vm {
        until(&format!("{name} runs on {node}"), || {
            let vm = self.vm(name);
            vm.status.phase == VmPhase::Running && vm.spec.node == Some(node)
        })
        .await;
        self.vm(name)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.fake.abort();
    }
}

/// 저장소에만 있는 노드들의 가짜 reconciler: 켜라면 켜고(고장 난 노드는 실패로 끝내고 원하는 상태를 끈다), 끄라면 끈다.
fn fake_reconciler(
    cluster: Arc<Cluster>,
    nodes: Vec<Uuid>,
    broken: Arc<Mutex<HashSet<Uuid>>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let (_, vms) = cluster.list::<VmSpec>().unwrap();
            for vm in vms {
                let Some(node) = vm.spec.node.filter(|n| nodes.contains(n)) else {
                    continue;
                };
                let mut status = vm.status.clone();
                match vm.spec.power {
                    PowerState::Running if status.phase != VmPhase::Running => {
                        status.node = Some(node);
                        if broken.lock().unwrap().contains(&node) {
                            status.phase = VmPhase::Failed;
                            status.last_error = Some("cannot start the VM (test)".into());
                            let _ = cluster.update_status::<VmSpec>(vm.id, &status).await;
                            let mut spec = vm.spec.clone();
                            spec.power = PowerState::Stopped;
                            let _ = cluster.update_spec(vm.id, None, vm.labels, &spec).await;
                        } else {
                            status.phase = VmPhase::Running;
                            status.last_error = None;
                            let _ = cluster.update_status::<VmSpec>(vm.id, &status).await;
                        }
                    }
                    PowerState::Stopped
                        if !matches!(status.phase, VmPhase::Stopped | VmPhase::Failed) =>
                    {
                        status.phase = VmPhase::Stopped;
                        let _ = cluster.update_status::<VmSpec>(vm.id, &status).await;
                    }
                    _ => {}
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
}

async fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + WAIT * 2;
    while !ok() {
        assert!(std::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn cold_move(admin: &Client, vm: &str, node: &str) -> (StatusCode, Value) {
    admin
        .post(
            &format!("/vms/{vm}/move"),
            json!({ "node": node, "cold": true }),
        )
        .await
}

/// 꺼서 옮기기: 요청 검사(`cold` 아님 400, 같은 노드 400, GPU 없는 노드 409 `insufficient_gpu`, 자리 없음 409), 옮기기
/// (끄고 → 노드만 바꿔 → 대상에서 켬, GPU를 놓고 다시 잡음), 대상에서 켜지 못하면 원래 노드에서 다시 켜고 실패. 라이브
/// 마이그레이션은 409 `gpu_live_migration_unsupported`.
#[tokio::test]
async fn a_cold_move_restarts_the_vm_on_the_target_or_back_on_its_node() {
    let rig = Rig::start().await;
    let env = &rig.env;
    let admin = env.admin().await;
    let train = rig.gpu_vm(&admin, "train", env.node, json!({})).await;
    assert_eq!(train.status.gpus[0].node, env.node);

    let (status, body) = admin
        .post("/vms/train/move", json!({ "node": "gpu2" }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = cold_move(&admin, "train", "node1").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = cold_move(&admin, "train", "cpu1").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "insufficient_gpu", "{body}");
    let (status, body) = admin
        .post("/vms/train/migrate", json!({ "node": "gpu2" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "gpu_live_migration_unsupported", "{body}");
    assert!(
        body["message"].as_str().unwrap().contains("vm move --cold"),
        "{body}"
    );

    // node1 → gpu2
    let (status, task) = cold_move(&admin, "train", "gpu2").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(
        task["spec"]["op"],
        json!({ "kind": "vm-move-cold", "node": rig.gpu2 })
    );
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let moved = rig.vm("train");
    assert_eq!(
        (moved.spec.node, moved.spec.power, moved.status.phase),
        (Some(rig.gpu2), PowerState::Running, VmPhase::Running)
    );
    // node1의 장치는 놓였다: 다른 GPU VM이 node1에서 켜진다. gpu2는 차서 409.
    rig.gpu_vm(&admin, "infer", env.node, json!({})).await;
    let (status, body) = cold_move(&admin, "infer", "gpu2").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "insufficient_gpu", "{body}");

    // 대상에서 켜지 못하면 원래 노드에서 다시 켠다(gpu2를 비우고 고장 낸다).
    rig.set_power("train", PowerState::Stopped).await;
    until("train stopped", || {
        rig.vm("train").status.phase == VmPhase::Stopped
    })
    .await;
    rig.broken.lock().unwrap().insert(rig.gpu2);
    let (status, task) = cold_move(&admin, "infer", "gpu2").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    assert_eq!(
        task["status"]["error"],
        "VM \"infer\" failed to start on node \"gpu2\": cannot start the VM (test); starting it again on node \"node1\"",
        "{task}"
    );
    rig.until_running("infer", env.node).await;
    // 꺼진 VM은 노드만 바꾼다(켜지 않는다). 대상 조건은 그대로 본다.
    let (status, body) = cold_move(&admin, "train", "node1").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "insufficient_gpu", "{body}");
    rig.set_power("infer", PowerState::Stopped).await;
    until("infer stopped", || {
        rig.vm("infer").status.phase == VmPhase::Stopped
    })
    .await;
    let (status, task) = cold_move(&admin, "train", "node1").await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let train = rig.vm("train");
    assert_eq!(
        (train.spec.node, train.spec.power),
        (Some(env.node), PowerState::Stopped)
    );
}

/// 노드의 유지보수를 끈다.
async fn end_maintenance(admin: &Client, node: &str) {
    let (_, got) = admin.get(&format!("/nodes/{node}")).await;
    let mut spec = got["spec"].clone();
    spec["maintenance"] = json!(false);
    let (status, body) = admin
        .put(
            &format!("/nodes/{node}"),
            json!({ "spec": spec }),
            got["revision"].as_u64(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn drain(admin: &Client, node: &str) -> Value {
    let (status, task) = admin
        .post(&format!("/nodes/{node}/drain"), Value::Null)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await
}

/// 비우기는 GPU VM을 라이브로 옮기지 않고 VM의 `gpu_policy`대로 한다: `block`(기본)은 남기고 "N GPU VM(s) block the
/// drain"으로 실패, `restart`는 GPU 자리가 있는 노드로 꺼서 옮기고, `stop`은 끈다.
#[tokio::test]
async fn a_drain_follows_the_gpu_policy_of_each_vm() {
    let rig = Rig::start().await;
    let env = &rig.env;
    let admin = env.admin().await;
    rig.gpu_vm(&admin, "train", env.node, json!({})).await;
    let task = drain(&admin, "node1").await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    assert_eq!(
        task["status"]["error"],
        "1 GPU VM(s) block the drain: train (gpu_policy block: stop it, move it with `vm move --cold` or set gpu_policy restart or stop)"
    );
    let train = rig.vm("train");
    assert_eq!(
        (train.spec.node, train.status.phase),
        (Some(env.node), VmPhase::Running)
    );

    // restart: 꺼서 GPU 자리가 있는 gpu2로(cpu1은 GPU가 없다)
    let mut spec = train.spec.clone();
    spec.gpu_policy = Some(GpuMovePolicy::Restart);
    env.cluster
        .update_spec(train.id, None, train.labels.clone(), &spec)
        .await
        .unwrap();
    let task = drain(&admin, "node1").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    rig.until_running("train", rig.gpu2).await;

    // stop: 끄고 노드에 남긴다.
    end_maintenance(&admin, "node1").await;
    rig.gpu_vm(&admin, "infer", env.node, json!({ "gpu_policy": "stop" }))
        .await;
    let task = drain(&admin, "node1").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let infer = rig.vm("infer");
    assert_eq!(
        (infer.spec.node, infer.spec.power, infer.status.phase),
        (Some(env.node), PowerState::Stopped, VmPhase::Stopped)
    );
}

/// 클러스터 기본 정책(설정 `gpu_policy`)은 VM에 정책이 없을 때 쓰인다(VM의 정책이 먼저인 것은 `scheduler` 단위 시험).
/// `block`을 주면 설정에서 빠진다.
#[tokio::test]
async fn a_drain_uses_the_cluster_gpu_policy_when_the_vm_has_none() {
    let rig = Rig::start().await;
    let env = &rig.env;
    let admin = env.admin().await;
    let (status, body) = admin
        .patch("/settings", json!({ "gpu_policy": "restart" }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["gpu_policy"], "restart");
    rig.gpu_vm(&admin, "train", env.node, json!({})).await;
    let task = drain(&admin, "node1").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    rig.until_running("train", rig.gpu2).await;
    let (status, body) = admin
        .patch("/settings", json!({ "gpu_policy": "block" }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["spec"].get("gpu_policy").is_none(), "{body}");
}

/// HA: GPU VM의 노드가 죽고 다른 GPU 노드가 모두 찼으면 `ha.waiting: insufficient_gpu`와 무엇이 왜 모자란지를 남기고
/// 기다린다(GPU 없는 cpu1에는 켜지 않는다). 자리가 나면 그 GPU 노드에서 켜고 기다림을 지운다. 시뮬레이션도 GPU 자리를
/// 센다(N+1).
#[tokio::test]
async fn ha_waits_for_gpu_room_and_recovers_on_another_gpu_node() {
    let rig = Rig::start_with(&["gpu9"]).await;
    let env = &rig.env;
    let admin = env.admin().await;
    let gpu9 = env
        .cluster
        .get_by_name::<NodeSpec>("gpu9")
        .unwrap()
        .unwrap()
        .id;
    rig.gpu_vm(&admin, "blocker", env.node, json!({})).await;
    rig.gpu_vm(&admin, "other", rig.gpu2, json!({})).await;
    // 죽을 노드 gpu9에서 도는 HA GPU VM(저장소에 바로)
    let mut spec: VmSpec = serde_json::from_value(vm_request("train")["spec"].clone()).unwrap();
    spec.power = PowerState::Running;
    spec.node = Some(gpu9);
    spec.gpus = vec![GpuRequest::new("a100")];
    spec.ha = Some(VmHa::default());
    let mut train: Vm = Resource::new("train", spec);
    train.status.phase = VmPhase::Running;
    train.status.node = Some(gpu9);
    env.cluster.create(&train).await.unwrap();

    // 시뮬레이션: gpu9가 죽으면 train은 놓일 곳이 없다(GPU 노드가 모두 참).
    let fail = json!({ "steps": [{ "fail": { "nodes": ["gpu9"] } }], "use_load": false, "readiness": false });
    let (status, sim) = admin.post("/simulate", fail.clone()).await;
    assert_eq!(status, StatusCode::OK, "{sim}");
    let stranded = &sim["steps"][0]["fail"]["stranded"][0];
    assert_eq!(stranded["vm_name"], "train", "{sim}");
    assert!(
        stranded["reason"].as_str().unwrap().contains("free GPU"),
        "{sim}"
    );

    let manager = HaManager::spawn(
        env.state.clone(),
        HaManagerConfig {
            tick: Duration::from_millis(100),
            ..Default::default()
        },
    );
    until("train waits for GPU room", || {
        rig.vm("train").status.ha.and_then(|h| h.waiting).as_deref() == Some("insufficient_gpu")
    })
    .await;
    let waiting = rig.vm("train");
    assert_eq!(waiting.spec.node, Some(gpu9));
    let error = waiting.status.last_error.unwrap();
    assert!(
        error.starts_with(
            "HA cannot find a node for this VM: no node has 1 free GPU in gpu pool a100 ("
        ),
        "{error}"
    );

    // gpu2에 자리가 나면 시뮬레이션도 HA도 그리로 옮긴다. 시뮬레이션은 train이 아직 gpu9에 있을 때 봐야 하므로 그동안
    // HA를 멈춘다(돌고 있으면 먼저 옮겨 버려 시뮬레이션에 옮길 것이 없다).
    manager.shutdown().await;
    rig.set_power("other", PowerState::Stopped).await;
    until("other stopped", || {
        rig.vm("other").status.phase == VmPhase::Stopped
    })
    .await;
    let (_, sim) = admin.post("/simulate", fail).await;
    assert_eq!(
        sim["steps"][0]["fail"]["moves"][0]["to_name"], "gpu2",
        "{sim}"
    );
    let manager = HaManager::spawn(
        env.state.clone(),
        HaManagerConfig {
            tick: Duration::from_millis(100),
            ..Default::default()
        },
    );
    let train = rig.until_running("train", rig.gpu2).await;
    assert!(
        train.status.ha.as_ref().is_none_or(|h| h.waiting.is_none()),
        "{:?}",
        train.status.ha
    );
    manager.shutdown().await;
}

/// 복제는 GPU 청구를 복사하되 수동 고정 장치(`device`)는 뺀다.
#[tokio::test]
async fn a_clone_keeps_the_gpu_claim_without_the_device() {
    let env = Env::start().await;
    let admin = env.admin().await;
    add_pool(&env, "a100").await;
    let mut req = vm_request("src");
    req["spec"]["gpus"] = json!([{ "pool": "a100", "device": ADDR }]);
    // 수동 고정 장치는 VM의 노드가 있어야 한다(94-7 `validate_vm`).
    req["spec"]["node"] = json!(env.node);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, task) = admin
        .post("/vms/src/clone", json!({ "name": "copy" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let copy = env.cluster.get_by_name::<VmSpec>("copy").unwrap().unwrap();
    assert_eq!(copy.spec.gpus, vec![GpuRequest::new("a100")]);
}

/// 배포 요청 `gpus`: 원본 청구를 바꾸고(`[]`는 뺀다), 없는 풀은 400, 풀이 허락하지 않은 폴더면 403이다.
#[tokio::test]
async fn a_deploy_sets_or_drops_the_gpu_claim() {
    let env = Env::start().await;
    let admin = env.admin().await;
    add_pool(&env, "a100").await;
    let mut req = vm_request("src");
    req["spec"]["gpus"] = json!([{ "pool": "a100" }]);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let deploy = |name: &str, gpus: Value| json!({ "name": name, "gpus": gpus });
    let (status, task) = admin
        .post(
            "/vms/src/clone",
            deploy("two", json!([{ "pool": "a100", "count": 2 }])),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(admin.wait_task(&task).await["status"]["state"], "succeeded");
    let two = env.cluster.get_by_name::<VmSpec>("two").unwrap().unwrap();
    assert_eq!(
        two.spec.gpus,
        vec![GpuRequest {
            count: 2,
            ..GpuRequest::new("a100")
        }]
    );

    let (status, task) = admin
        .post("/vms/src/clone", deploy("none", json!([])))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(admin.wait_task(&task).await["status"]["state"], "succeeded");
    let none = env.cluster.get_by_name::<VmSpec>("none").unwrap().unwrap();
    assert!(none.spec.gpus.is_empty());

    let (status, body) = admin
        .post("/vms/src/clone", deploy("bad", json!([{ "pool": "nope" }])))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["message"], "gpu pool \"nope\" not found");

    let (status, folder) = admin
        .post("/folders", json!({ "name": "team", "kind": "vm" }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{folder}");
    let mut pool = env
        .cluster
        .get_by_name::<GpuPoolSpec>("a100")
        .unwrap()
        .unwrap();
    pool.spec.allowed_folders = vec![folder["id"].as_str().unwrap().parse().unwrap()];
    env.cluster
        .update_spec(pool.id, None, pool.labels.clone(), &pool.spec)
        .await
        .unwrap();
    let (status, body) = admin
        .post(
            "/vms/src/clone",
            deploy("elsewhere", json!([{ "pool": "a100", "count": 2 }])),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

/// 클러스터 사이 라이브 옮기기도 GPU VM은 409 `gpu_live_migration_unsupported`(원격에 닿기 전에)
#[tokio::test]
async fn fleet_migrate_refuses_gpu_vms() {
    let env = Env::start().await;
    let admin = env.admin().await;
    add_pool(&env, "a100").await;
    let mut req = vm_request("web");
    req["spec"]["gpus"] = json!([{ "pool": "a100" }]);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let remote = Resource::new(
        "b",
        RemoteSpec {
            url: "https://127.0.0.1:9".into(),
            ca_fingerprint: format!("sha256:{}", "0".repeat(64)),
            token: "opl_x".into(),
            ca_pem: String::new(),
            cluster_identity: None,
            next_ca_fingerprint: None,
        },
    );
    env.cluster.create(&remote).await.unwrap();
    let (status, body) = admin
        .post("/vms/web/fleet-migrate", json!({ "remote": "b" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "gpu_live_migration_unsupported", "{body}");
}

/// 풀 `bk`에 GPU VM(A100 하나, 장치 고정)의 디스크 없는 `ready` 백업 `b1`을 리소스와 매니페스트로 만든다.
async fn gpu_backup(env: &Env) {
    for (name, backups) in [("bk", true), ("local", false)] {
        let path = env.dir.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        let pool = Resource::new(
            name,
            StoragePoolSpec {
                backend: PoolBackend::Dir { path },
                nodes: vec![],
                shared: false,
                backups,
                folder: None,
                backup_lock_days: None,
                wipe_on_delete: Default::default(),
            },
        );
        env.cluster.create(&pool).await.unwrap();
        env.pool_ready(name).await;
    }
    let mut vm_spec: VmSpec = serde_json::from_value(vm_request("web")["spec"].clone()).unwrap();
    vm_spec.gpus = vec![GpuRequest {
        device: Some(ADDR.into()),
        ..GpuRequest::new("a100")
    }];
    let source = Uuid::now_v7();
    let spec: BackupSpec = serde_json::from_value(
        json!({ "vm": source, "vm_name": "web", "pool": "bk", "vm_spec": vm_spec }),
    )
    .unwrap();
    let mut b: Backup = Resource::new("b1", spec);
    b.status = BackupStatus {
        phase: BackupPhase::Ready,
        created_at: Some(1),
        node: Some(env.node),
        ..Default::default()
    };
    env.cluster.create(&b).await.unwrap();
    env.cluster
        .update_status::<BackupSpec>(b.id, &b.status)
        .await
        .unwrap();
    let dir = backup_dir(&env.dir.path().join("bk"), b.id);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = BackupManifest {
        version: MANIFEST_VERSION,
        backup: b.id,
        parent: None,
        vm: source,
        vm_name: "web".into(),
        vm_spec,
        disks: vec![],
        uefi_vars: false,
        created_at: 1,
        tpm_state: false,
    };
    std::fs::write(
        dir.join(MANIFEST_FILE),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
}

/// 복원: 백업의 GPU 풀이 이 클러스터에 없으면 400 `gpu_pool_missing`. `gpu_pools`로 이름을 바꾸거나 `no_gpu`로 뺀다
/// (장치 고정은 빠진다). 백업에 없는 풀의 맵은 400.
#[tokio::test]
async fn restore_maps_or_drops_gpu_pools() {
    let mut env = Env::start().await;
    env.stop_runner().await;
    env.start_runner_with(Arc::new(FakeStorage::default()))
        .await;
    let admin = env.admin().await;
    add_pool(&env, "h100").await;
    gpu_backup(&env).await;
    let restore = |body: Value| {
        let admin = &admin;
        async move { admin.post("/backups/b1/restore", body).await }
    };
    let (status, body) = restore(json!({ "name": "r0", "pool": "local" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "gpu_pool_missing", "{body}");
    assert_eq!(
        body["message"],
        "gpu pool \"a100\" not found; map it with gpu_pools or drop the GPUs with no_gpu"
    );
    let (status, body) =
        restore(json!({ "name": "r0", "pool": "local", "gpu_pools": { "v100": "h100" } })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, task) =
        restore(json!({ "name": "r1", "pool": "local", "gpu_pools": { "a100": "h100" } })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let get = |name: &str| {
        env.cluster
            .get_by_name::<VmSpec>(name)
            .unwrap()
            .unwrap()
            .spec
    };
    assert_eq!(get("r1").gpus, vec![GpuRequest::new("h100")]);

    let (status, task) = restore(json!({ "name": "r2", "pool": "local", "no_gpu": true })).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    assert!(get("r2").gpus.is_empty());
}
