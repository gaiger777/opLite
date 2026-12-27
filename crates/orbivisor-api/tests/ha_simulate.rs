//! 장애 미리보기 API(계획 117 §d): `POST /ha/simulate`. 권한(루트 `cluster.read`)·기능 게이트(`ha-flap`, 409
//! `cluster_upgrading`)·몸 검사, 지금 클러스터 상태에서 전원 끊김의 시간 줄(복구 = `recover_after`), 바꿔 보기(전원 끄기
//! 펜싱 → `fence_after`에 끄고 옮김), 볼 수 없는 VM은 수로만. 저장소에 노드를 직접 기록한다(QEMU 없음).

mod common;

use common::{Env, vm_request};
use orbivisor_types::node::{FEATURES, Fencing, HA_FLAP, NodeHa, NodeSpec, NodeStatus};
use orbivisor_types::resource::Resource;
use orbivisor_types::vm::{Arch, PowerState, Vm, VmHa, VmPhase, VmSpec, VmStatus};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

/// watchdog 펜싱 노드(fast: 10초에 자기 펜싱, 22초에 복구)
async fn node(env: &Env, name: &str) -> Uuid {
    let mut node = Resource::new(
        name,
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "127.0.0.1:1".into(),
            maintenance: false,
            witness: false,
            roles: None,
            gpu: None,
        },
    );
    node.status = NodeStatus {
        online: true,
        cpus: 4,
        memory_mib: 16384,
        hypervisor: "mock".into(),
        arch: Some(Arch::Aarch64),
        ha: Some(NodeHa::from_times(Fencing::Watchdog, 10, 10, None)),
        features: FEATURES.iter().copied().map(String::from).collect(),
        ..Default::default()
    };
    env.cluster.create(&node).await.unwrap();
    node.id
}

async fn vm(env: &Env, name: &str, node: Uuid, ha: bool) {
    let mut spec: VmSpec = serde_json::from_value(vm_request(name)["spec"].clone()).unwrap();
    spec.memory_mib = 1024;
    spec.nics.clear();
    spec.node = Some(node);
    spec.ha = ha.then(VmHa::default);
    spec.power = PowerState::Running;
    let mut vm: Vm = Resource::new(name, spec);
    vm.status = VmStatus {
        phase: VmPhase::Running,
        node: Some(node),
        pid: Some(4242),
        ..Default::default()
    };
    env.cluster.create(&vm).await.unwrap();
}

fn power_loss(node: &str) -> Value {
    json!({ "scenario": { "kind": "power_loss", "node": node }, "horizon_secs": 120 })
}

fn kinds_at(got: &Value, kind: &str) -> Vec<u64> {
    got["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == kind)
        .map(|e| e["at_secs"].as_u64().unwrap())
        .collect()
}

fn outcome<'a>(got: &'a Value, vm: &str) -> &'a Value {
    got["vms"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == vm)
        .unwrap_or_else(|| panic!("{vm} in {got}"))
}

/// 이중화한 VM(계획 177)은 HA가 복구하지 않으므로 모의에도 나오지 않는다.
#[tokio::test]
async fn a_protected_vm_is_not_part_of_the_simulation() {
    use orbivisor_types::ft::{FtState, FtStatus};
    let env = Env::start().await;
    let admin = env.admin().await;
    let lost = node(&env, "svc02").await;
    vm(&env, "ft", lost, true).await;
    vm(&env, "plain", lost, true).await;
    let ft = env.cluster.get_by_name::<VmSpec>("ft").unwrap().unwrap();
    let mut status = ft.status;
    status.ft = Some(FtStatus {
        state: FtState::Protected,
        ..FtStatus::new(lost)
    });
    env.cluster
        .update_status::<VmSpec>(ft.id, &status)
        .await
        .unwrap();
    let (code, got) = admin.post("/ha/simulate", power_loss("svc02")).await;
    assert_eq!(code, StatusCode::OK, "{got}");
    outcome(&got, "plain");
    let text = got.to_string();
    assert!(!text.contains("\"ft\""), "{text}");
}

/// 권한·기능 게이트·몸 검사
#[tokio::test]
async fn ha_simulate_needs_cluster_read_the_feature_and_a_valid_body() {
    let env = Env::start().await;
    let admin = env.admin().await;
    node(&env, "svc02").await;
    let body = power_loss("svc02");
    let mut me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    me.status.features.retain(|f| f != HA_FLAP);
    env.cluster
        .update_status::<NodeSpec>(env.node, &me.status)
        .await
        .unwrap();
    let (status, got) = admin.post("/ha/simulate", body.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{got}");
    assert_eq!(got["code"], "cluster_upgrading");
    me.status.features = FEATURES.iter().copied().map(String::from).collect();
    env.cluster
        .update_status::<NodeSpec>(env.node, &me.status)
        .await
        .unwrap();

    let nobody = env.user("nobody", "none").await;
    assert_eq!(
        nobody.post("/ha/simulate", body.clone()).await.0,
        StatusCode::FORBIDDEN
    );
    let viewer = env.user("viewer", "viewer").await;
    let (status, got) = viewer.post("/ha/simulate", body).await;
    assert_eq!(status, StatusCode::OK, "{got}");

    for bad in [
        power_loss("nope"),
        json!({ "scenario": { "kind": "power_loss", "node": "svc02" }, "horizon_secs": 5 }),
        json!({ "scenario": { "kind": "power_loss", "node": "svc02" }, "horizon_secs": 99999 }),
        json!({ "scenario": { "kind": "flap", "node": "svc02", "cut_secs": 5, "gap_secs": 5, "times": 0 } }),
        json!({ "scenario": { "kind": "flap", "node": "svc02", "cut_secs": 0, "gap_secs": 5, "times": 2 } }),
        json!({ "scenario": { "kind": "meteor", "node": "svc02" } }),
        json!({ "scenario": { "kind": "partition", "nodes": [] } }),
    ] {
        let (status, got) = admin.post("/ha/simulate", bad.clone()).await;
        assert!(
            status == StatusCode::BAD_REQUEST || status == StatusCode::UNPROCESSABLE_ENTITY,
            "{bad}: {status} {got}"
        );
    }
}

/// 전원 끊김: 리더는 `recover_after`(22초)에 HA VM을 옮기고 HA 아닌 VM은 꺼진 채다. 전원 끄기 펜싱이 있다고 하면
/// `fence_after`(10초)에 끄고 확인 뒤 옮긴다. 같은 요청 두 번 → 같은 답.
#[tokio::test]
async fn a_power_loss_preview_follows_the_node_times() {
    let env = Env::start().await;
    let admin = env.admin().await;
    node(&env, "svc02").await;
    let c = node(&env, "svc03").await;
    vm(&env, "db", c, true).await;
    vm(&env, "plain", c, false).await;
    let (status, got) = admin.post("/ha/simulate", power_loss("svc03")).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(kinds_at(&got, "recover"), vec![22], "{got}");
    assert_eq!(outcome(&got, "db")["outcome"], "moved");
    assert_eq!(outcome(&got, "plain")["outcome"], "stopped");
    assert_eq!(got["quorum_kept"], true);
    assert_eq!(admin.post("/ha/simulate", power_loss("svc03")).await.1, got);

    // 전원 끄기는 자기 리스가 새로운 리더만 한다(리더도 HA 노드여야 — `power_off_due`).
    let mut me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    me.status.ha = Some(NodeHa::from_times(Fencing::Watchdog, 10, 10, None));
    env.cluster
        .update_status::<NodeSpec>(env.node, &me.status)
        .await
        .unwrap();
    let mut body = power_loss("svc03");
    body["overrides"] = json!({ "power_fencing": true });
    let (status, got) = admin.post("/ha/simulate", body).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(kinds_at(&got, "power_off_start"), vec![10], "{got}");
    assert!(kinds_at(&got, "recover")[0] < 22, "{got}");
}

/// 루트 `cluster.read`만 가진 사람은 VM 이름을 보지 못하고 수(`hidden_vms`)만 본다.
#[tokio::test]
async fn ha_simulate_hides_vms_the_caller_cannot_see() {
    let env = Env::start().await;
    let admin = env.admin().await;
    node(&env, "svc02").await;
    let c = node(&env, "svc03").await;
    vm(&env, "db", c, true).await;
    let client = env.user("reader", "none").await;
    let (status, role) = admin
        .post(
            "/access-roles",
            json!({ "name": "reader", "privileges": ["cluster.read"] }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{role}");
    let user = (env.cluster)
        .get_by_name::<orbivisor_types::auth::UserSpec>("reader")
        .unwrap()
        .unwrap()
        .id;
    let (status, body) = admin
        .post(
            "/grants",
            json!({
                "principal": { "type": "user", "id": user },
                "role": { "type": "custom", "id": role["id"] },
                "target": { "type": "root" },
                "propagate": false,
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, got) = client.post("/ha/simulate", power_loss("svc03")).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["hidden_vms"], 1, "{got}");
    assert!(got["vms"].as_array().unwrap().is_empty(), "{got}");
    assert!(!got.to_string().contains("\"db\""), "{got}");
}
