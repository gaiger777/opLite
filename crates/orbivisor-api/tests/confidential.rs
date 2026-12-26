//! 계획 106-3: 기밀 VM(SEV-SNP·TDX) API — 기능 `confidential-vm` 게이트 409, 함께 쓸 수 없는 칸 400 `confidential_conflicts`
//! (`details.conflicts`), 그 기술이 `ready`인 노드가 없으면 409 `confidential_unavailable`, 실행 중 바꾸기 409 `vm_running`, 강화와
//! 함께, 배치 까닭(`not_confidential_capable`·`confidential_slots_full`), 라이브 이주·클러스터 사이 옮기기 409
//! `confidential_live_migration_unsupported`, 비우기의 `gpu_policy`(block·restart·stop), HA 되살리기가 `ready` 노드만.
//!
//! 노드 셋 — 이 노드 node1(x86_64로 알림, Mock 하이퍼바이저), 저장소에만 있는 plain(기밀 능력 없음)과 cvm2(SEV-SNP ready).
//! plain·cvm2는 시험의 가짜 reconciler가 켜고 끈다. 기능 `confidential-vm`은 시험이 노드에 직접 쓴다(106-2가 `FEATURES`에
//! 넣기 전후 모두 맞게). 볼륨은 만들지 않는다(CI `check` 잡에 qemu-img가 없다).

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Client, Env, WAIT, vm_request};
use orbivisor_api::{HaManager, HaManagerConfig};
use orbivisor_cluster::Cluster;
use orbivisor_types::cvm::{CvmState, CvmSupport, NodeConfidential};
use orbivisor_types::node::{
    CONFIDENTIAL_VM, FEATURES, Fencing, Node, NodeHa, NodeSpec, NodeStatus,
};
use orbivisor_types::remote::RemoteSpec;
use orbivisor_types::resource::Resource;
use orbivisor_types::vm::{Arch, PowerState, Vm, VmHa, VmPhase, VmSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

fn support(state: CvmState, slots: Option<u32>) -> CvmSupport {
    CvmSupport {
        state,
        reason: (state == CvmState::Disabled).then(|| "kvm_amd sev_snp is off".into()),
        slots,
        firmware: None,
        firmware_sha256: None,
        qgs: false,
    }
}

/// SEV-SNP는 `snp`, TDX는 unsupported
fn caps(snp: CvmState, slots: Option<u32>) -> NodeConfidential {
    NodeConfidential {
        sev_snp: support(snp, slots),
        tdx: support(CvmState::Unsupported, None),
    }
}

/// 모든 기능과 `confidential-vm`(106-2 전에는 `FEATURES`에 없다)
fn features() -> Vec<String> {
    let mut all: Vec<String> = FEATURES.iter().map(|f| f.to_string()).collect();
    if !all.iter().any(|f| f == CONFIDENTIAL_VM) {
        all.push(CONFIDENTIAL_VM.into());
    }
    all
}

fn ha(recover_after_secs: u64) -> Option<NodeHa> {
    Some(NodeHa {
        fencing: Fencing::Process,
        recover_after_secs,
        fence_after_secs: None,
    })
}

/// 실행기도 reconciler도 없는 x86_64 노드(모든 기능, HA 가능 — `recover_after`초)
async fn add_node(
    env: &Env,
    name: &str,
    confidential: Option<NodeConfidential>,
    recover_after: u64,
) -> Uuid {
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
        arch: Some(Arch::X86_64),
        features: features(),
        version: Some(orbivisor_types::version::BUILD.into()),
        ha: ha(recover_after),
        confidential,
        ..Default::default()
    };
    env.cluster.create(&node).await.unwrap();
    node.id
}

/// 시험의 노드들
struct Rig {
    env: Env,
    plain: Uuid,
    cvm2: Uuid,
    fake: tokio::task::JoinHandle<()>,
}

impl Rig {
    /// node1은 x86_64·HA 가능·기능 `confidential-vm`, `node1`이 주어지면 그 기밀 능력. plain(능력 없음)·cvm2(SEV-SNP
    /// ready, 자리 `slots`)는 가짜 reconciler가 켠다. `extra`는 리스를 갱신하지 않아 곧 죽은 것으로 보는 노드(SEV-SNP
    /// ready, 가짜 reconciler 없음 — HA 시험).
    async fn start(node1: Option<NodeConfidential>, slots: Option<u32>, extra: &[&str]) -> Self {
        let env = Env::start_with(
            |_| {},
            |cluster: Arc<Cluster>| async move {
                let me = cluster.get_by_name::<NodeSpec>("node1").unwrap().unwrap();
                let mut status = me.status.clone();
                status.arch = Some(Arch::X86_64);
                status.features = features();
                status.ha = ha(60);
                status.confidential = node1;
                cluster
                    .update_status::<NodeSpec>(me.id, &status)
                    .await
                    .unwrap();
            },
        )
        .await;
        let plain = add_node(&env, "plain", None, 60).await;
        let cvm2 = add_node(&env, "cvm2", Some(caps(CvmState::Ready, slots)), 60).await;
        for name in extra {
            add_node(&env, name, Some(caps(CvmState::Ready, None)), 1).await;
        }
        let fake = fake_reconciler(env.cluster.clone(), vec![plain, cvm2]);
        Self {
            env,
            plain,
            cvm2,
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

    /// 기밀 VM을 노드 `node`에 켜 만들고 켜지기를 기다린다. `extra`는 스펙에 더할 칸이다.
    async fn running(&self, admin: &Client, name: &str, node: Uuid, extra: Value) -> Vm {
        let mut req = cvm_request(name);
        req["spec"]["power"] = json!("running");
        req["spec"]["node"] = json!(node);
        for (k, v) in extra.as_object().unwrap() {
            req["spec"][k] = v.clone();
        }
        let (status, body) = admin.post("/vms", req).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        self.until_running(name, node).await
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

/// 저장소에만 있는 노드들의 가짜 reconciler: 켜라면 켜고 끄라면 끈다.
fn fake_reconciler(cluster: Arc<Cluster>, nodes: Vec<Uuid>) -> tokio::task::JoinHandle<()> {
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
                        status.phase = VmPhase::Running;
                        status.last_error = None;
                        let _ = cluster.update_status::<VmSpec>(vm.id, &status).await;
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

/// 함께 쓸 수 없는 칸이 없는 SEV-SNP VM 만들기 본문(꺼진 채, q35·UEFI)
fn cvm_request(name: &str) -> Value {
    let mut body = vm_request(name);
    body["spec"]["machine"] = json!("q35");
    body["spec"]["firmware"] = json!("uefi");
    body["spec"]["confidential"] = json!("sev-snp");
    body
}

fn codes(answer: &Value) -> Vec<String> {
    answer["problems"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["code"].as_str().map(String::from))
        .collect()
}

#[tokio::test]
async fn confidential_vm_waits_for_every_node_to_know_confidential_vm() {
    let rig = Rig::start(None, None, &[]).await;
    let admin = rig.env.admin().await;
    // 기능은 검증보다 먼저 본다(충돌이 있어도 409 `cluster_upgrading`).
    rig.env.without_feature(CONFIDENTIAL_VM).await;
    let mut body = cvm_request("v1");
    body["spec"]["tpm"] = json!(true);
    let (status, err) = admin.post("/vms", body).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "cluster_upgrading", "{err}");
    // 기밀이 아닌 VM은 그대로 받는다.
    let (status, body) = admin.post("/vms", vm_request("v2")).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[tokio::test]
async fn confidential_vm_lists_every_conflict() {
    let rig = Rig::start(None, None, &[]).await;
    let admin = rig.env.admin().await;
    let mut body = cvm_request("v1");
    body["spec"]["secure_boot"] = json!(true);
    body["spec"]["tpm"] = json!(true);
    body["spec"]["max_memory_mib"] = json!(512);
    body["spec"]["cpu"]["model"] = json!("max");
    let (status, err) = admin.post("/vms", body.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    assert_eq!(err["code"], "confidential_conflicts", "{err}");
    assert_eq!(
        err["details"]["conflicts"],
        json!(["secure_boot", "tpm", "max_memory_mib", "cpu"]),
        "{err}"
    );
    assert!(
        err["message"]
            .as_str()
            .unwrap()
            .contains("secure_boot, tpm, max_memory_mib, cpu"),
        "{err}"
    );
    // 미리 확인도 같은 문제를 알린다.
    let (status, answer) = admin.post("/vm-checks", body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(codes(&answer), ["confidential_conflicts"], "{answer}");
    // BIOS 펌웨어 하나만이면 그것만.
    let mut body = cvm_request("v1");
    body["spec"]["firmware"] = json!("bios");
    let (status, err) = admin.post("/vms", body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    assert_eq!(err["details"]["conflicts"], json!(["firmware"]), "{err}");
    // 같은 칸이 기밀이 아니면 문제가 아니다.
    let mut body = cvm_request("v1");
    body["spec"]["firmware"] = json!("bios");
    body["spec"].as_object_mut().unwrap().remove("confidential");
    let (status, body) = admin.post("/vms", body).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[tokio::test]
async fn confidential_vm_needs_a_node_ready_for_its_technology() {
    // cvm2만 SEV-SNP ready — node1은 disabled
    let rig = Rig::start(Some(caps(CvmState::Disabled, None)), None, &[]).await;
    let admin = rig.env.admin().await;
    let mut body = cvm_request("v1");
    body["spec"]["confidential"] = json!("tdx");
    let (status, err) = admin.post("/vms", body).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "confidential_unavailable", "{err}");
    assert!(
        err["message"]
            .as_str()
            .unwrap()
            .starts_with("no node can run TDX VMs"),
        "{err}"
    );
    let (status, vm) = admin.post("/vms", cvm_request("v1")).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    assert_eq!(vm["spec"]["confidential"], "sev-snp", "{vm}");
    // 꺼진 VM은 기술을 바꾸고 끌 수 있다(TDX는 받을 노드가 없어 409).
    let (_, vm) = admin.get("/vms/v1").await;
    let mut spec = vm["spec"].clone();
    spec["confidential"] = json!("tdx");
    let (status, err) = admin
        .put("/vms/v1", json!({ "spec": spec.clone() }), None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "confidential_unavailable", "{err}");
    spec.as_object_mut().unwrap().remove("confidential");
    let (status, vm) = admin.put("/vms/v1", json!({ "spec": spec }), None).await;
    assert_eq!(status, StatusCode::OK, "{vm}");
    assert!(vm["spec"].get("confidential").is_none(), "{vm}");
}

#[tokio::test]
async fn confidential_cannot_change_while_running() {
    let rig = Rig::start(None, None, &[]).await;
    let admin = rig.env.admin().await;
    rig.running(&admin, "v1", rig.cvm2, json!({})).await;
    let (_, vm) = admin.get("/vms/v1").await;
    let mut spec = vm["spec"].clone();
    spec.as_object_mut().unwrap().remove("confidential");
    let (status, err) = admin
        .put("/vms/v1", json!({ "spec": spec.clone() }), None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "vm_running", "{err}");
    // 끄면서 바꾸기도 같다(꺼진 뒤에 바꾼다).
    spec["power"] = json!("stopped");
    let (status, err) = admin
        .put("/vms/v1", json!({ "spec": spec.clone() }), None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    let mut stop = vm["spec"].clone();
    stop["power"] = json!("stopped");
    let (status, body) = admin.put("/vms/v1", json!({ "spec": stop }), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    until("v1 stopped", || {
        rig.vm("v1").status.phase == VmPhase::Stopped
    })
    .await;
    let (status, vm) = admin.put("/vms/v1", json!({ "spec": spec }), None).await;
    assert_eq!(status, StatusCode::OK, "{vm}");
    assert!(vm["spec"].get("confidential").is_none(), "{vm}");
}

/// 강화+기밀은 Secure Boot·TPM 없이 통과한다(launch measurement가 대신함 — 설계 §2). 강화 단독은 그대로 둘을 요구한다.
#[tokio::test]
async fn hardened_confidential_vm_needs_no_secure_boot_or_tpm() {
    let rig = Rig::start(None, None, &[]).await;
    let admin = rig.env.admin().await;
    let (status, body) = admin
        .post(
            "/key-providers",
            json!({ "name": "main", "kind": { "builtin": {} } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut body = cvm_request("v1");
    body["spec"]["hardened"] = json!(true);
    body["spec"]["encryption"] = json!({});
    let (status, answer) = admin.post("/vm-checks", body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["problems"], json!([]), "{answer}");
    body["spec"].as_object_mut().unwrap().remove("confidential");
    let (status, answer) = admin.post("/vm-checks", body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(codes(&answer), ["hardened_requires"], "{answer}");
    assert!(
        answer["problems"][0]["message"]
            .as_str()
            .unwrap()
            .contains("fix secure_boot, tpm"),
        "{answer}"
    );
}

/// 배치: 기밀 VM은 그 기술이 ready이고 자리가 남은 노드에만(까닭 `not_confidential_capable`·`confidential_slots_full`),
/// 노드를 정해 켜도 같다.
#[tokio::test]
async fn confidential_vm_runs_only_on_ready_nodes_with_free_slots() {
    let rig = Rig::start(None, Some(1), &[]).await;
    let admin = rig.env.admin().await;
    let mut body = cvm_request("a");
    body["spec"]["power"] = json!("running");
    let (status, vm) = admin.post("/vms", body).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    assert_eq!(vm["spec"]["node"], json!(rig.cvm2), "{vm}");
    rig.until_running("a", rig.cvm2).await;

    let mut body = cvm_request("b");
    body["spec"]["power"] = json!("running");
    let (status, err) = admin.post("/vms", body).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "no_node", "{err}");
    let why = |node: &str| {
        err["details"]["nodes"][node]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    assert!(why("cvm2").contains("confidential_slots_full"), "{err}");
    assert!(why("plain").contains("not_confidential_capable"), "{err}");
    assert!(why("node1").contains("not_confidential_capable"), "{err}");

    // 노드를 정해 켜도 그 노드가 ready여야 한다.
    let mut body = cvm_request("c");
    body["spec"]["power"] = json!("running");
    body["spec"]["node"] = json!(rig.plain);
    let (status, err) = admin.post("/vms", body).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "no_node", "{err}");
    assert!(
        err["message"].as_str().unwrap().contains(
            "cannot run SEV-SNP VMs: not reported by the node (not_confidential_capable)"
        ),
        "{err}"
    );
}

/// 라이브 이주·클러스터 사이 라이브 옮기기는 409 `confidential_live_migration_unsupported`(끄고 다른 노드에서 켠다)
#[tokio::test]
async fn confidential_vm_is_never_migrated_live() {
    let rig = Rig::start(Some(caps(CvmState::Ready, None)), None, &[]).await;
    let admin = rig.env.admin().await;
    rig.running(&admin, "v1", rig.cvm2, json!({})).await;
    let (status, body) = admin
        .post("/vms/v1/migrate", json!({ "node": "node1" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body["code"], "confidential_live_migration_unsupported",
        "{body}"
    );
    assert!(
        body["message"].as_str().unwrap().contains("vm move --cold"),
        "{body}"
    );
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
    rig.env.cluster.create(&remote).await.unwrap();
    let (status, body) = admin
        .post("/vms/v1/fleet-migrate", json!({ "remote": "b" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body["code"], "confidential_live_migration_unsupported",
        "{body}"
    );
    // 꺼서 옮기기는 ready 노드로만 된다.
    let (status, body) = admin
        .post("/vms/v1/move", json!({ "node": "plain", "cold": true }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("not_confidential_capable"),
        "{body}"
    );
    let (status, task) = admin
        .post("/vms/v1/move", json!({ "node": "node1", "cold": true }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    rig.until_running("v1", rig.env.node).await;
}

async fn drain(admin: &Client, node: &str) -> Value {
    let (status, task) = admin
        .post(&format!("/nodes/{node}/drain"), Value::Null)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await
}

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

/// 비우기는 기밀 VM을 라이브로 옮기지 않고 `gpu_policy`대로 한다: `block`(기본)은 남기고 "N confidential VM(s) block the
/// drain"으로 실패, `restart`는 그 기술이 ready인 노드로 꺼서 옮기고(plain은 건너뜀), `stop`은 끈다.
#[tokio::test]
async fn a_drain_follows_the_gpu_policy_for_confidential_vms() {
    let rig = Rig::start(Some(caps(CvmState::Ready, None)), None, &[]).await;
    let env = &rig.env;
    let admin = env.admin().await;
    rig.running(&admin, "c", env.node, json!({})).await;
    let task = drain(&admin, "node1").await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    assert_eq!(
        task["status"]["error"],
        "1 confidential VM(s) block the drain: c (gpu_policy block: stop it, move it with `vm move --cold` or set gpu_policy restart or stop)"
    );
    let c = rig.vm("c");
    assert_eq!(
        (c.spec.node, c.status.phase),
        (Some(env.node), VmPhase::Running)
    );

    // restart: 꺼서 ready 노드 cvm2로(plain은 기밀 능력이 없다)
    let mut spec = c.spec.clone();
    spec.gpu_policy = Some(orbivisor_types::gpu::GpuMovePolicy::Restart);
    env.cluster
        .update_spec(c.id, None, c.labels.clone(), &spec)
        .await
        .unwrap();
    let task = drain(&admin, "node1").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    rig.until_running("c", rig.cvm2).await;

    // stop: 끄고 노드에 남긴다.
    end_maintenance(&admin, "node1").await;
    rig.running(&admin, "d", env.node, json!({ "gpu_policy": "stop" }))
        .await;
    let task = drain(&admin, "node1").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let d = rig.vm("d");
    assert_eq!(
        (d.spec.node, d.spec.power, d.status.phase),
        (Some(env.node), PowerState::Stopped, VmPhase::Stopped)
    );
}

/// 계획 149: 비우기는 꺼서 옮기기도 보내기 칸 수(기본 2)만큼 함께 한다 — 두 `vm-move-cold` Task가 겹쳐 돈다. 함께 도는
/// 옮기기는 대상의 자리를 잡은 것으로 세므로, 자리가 하나씩인 cvm2·cvm3에 하나씩 간다.
#[tokio::test]
async fn a_drain_moves_cold_vms_together_and_counts_their_slots() {
    let rig = Rig::start(Some(caps(CvmState::Ready, None)), Some(1), &[]).await;
    let env = &rig.env;
    let admin = env.admin().await;
    let cvm3 = add_node(env, "cvm3", Some(caps(CvmState::Ready, Some(1))), 60).await;
    let fake3 = fake_reconciler(env.cluster.clone(), vec![cvm3]);
    let restart = json!({ "gpu_policy": "restart" });
    rig.running(&admin, "c1", env.node, restart.clone()).await;
    rig.running(&admin, "c2", env.node, restart).await;
    let task = drain(&admin, "node1").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let nodes: std::collections::BTreeSet<_> = ["c1", "c2"]
        .iter()
        .map(|n| rig.vm(n).spec.node.unwrap())
        .collect();
    assert_eq!(nodes, [rig.cvm2, cvm3].into_iter().collect());
    let (status, tasks) = admin.get("/tasks").await;
    assert_eq!(status, StatusCode::OK, "{tasks}");
    let mut spans: Vec<(u64, u64)> = tasks["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["spec"]["op"]["kind"] == "vm-move-cold")
        .map(|t| {
            let at = |k: &str| t["status"][k].as_u64().unwrap();
            (at("started_at"), at("finished_at"))
        })
        .collect();
    spans.sort();
    assert_eq!(spans.len(), 2, "{tasks}");
    assert!(
        spans[1].0 < spans[0].1,
        "cold moves ran one after the other: {spans:?}"
    );
    fake3.abort();
}

/// HA: 기밀 VM의 노드가 죽으면 그 기술이 ready인 노드(cvm2)에서 다시 켠다 — 능력 없는 node1·plain에는 켜지 않는다.
#[tokio::test]
async fn ha_restarts_a_confidential_vm_only_on_a_ready_node() {
    let rig = Rig::start(None, None, &["cvm9"]).await;
    let env = &rig.env;
    let cvm9 = env
        .cluster
        .get_by_name::<NodeSpec>("cvm9")
        .unwrap()
        .unwrap()
        .id;
    let mut spec: VmSpec = serde_json::from_value(cvm_request("v1")["spec"].clone()).unwrap();
    spec.power = PowerState::Running;
    spec.node = Some(cvm9);
    spec.ha = Some(VmHa::default());
    let mut vm: Vm = Resource::new("v1", spec);
    vm.status.phase = VmPhase::Running;
    vm.status.node = Some(cvm9);
    env.cluster.create(&vm).await.unwrap();
    let manager = HaManager::spawn(
        env.state.clone(),
        HaManagerConfig {
            tick: Duration::from_millis(100),
            ..Default::default()
        },
    );
    rig.until_running("v1", rig.cvm2).await;
    manager.shutdown().await;
}
