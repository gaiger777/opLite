//! 노드 전원 관리 API(계획 93-5): 설정(`/nodes/{key}/power-settings`)·권한·옛 노드, 수동 대기의 판정(`dpm_refused`·미리
//! 보기), 대기 → 깨우기 차례 전체(비우기·`node-standby`·BMC 켜기·WoL `node-wake`), 깨우기 시험, 깨우기 실패, 이 노드의
//! `node-standby`·`node-wake` 실행기, 선언 적용. 다른 노드는 저장소에만 있고(실행기 없음) 그 Task·온라인은 시험이 쓴다.
//! 차례는 [`power_sequence`]를 직접 불러 민다(전원 관리자 — 93-6 — 는 띄우지 않는다).

mod common;

use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use common::fake_bmc::Bmc;
use common::{Env, FakeStorage};
use orbivisor_api::node_power::power_sequence;
use orbivisor_driver::{MemoryHostPower, MemoryWakeSender};
use orbivisor_types::dpm::{NodePower, NodePowerSpec, NodePowerStatus, PowerPhase, WakeKind};
use orbivisor_types::fence::{FenceMethod, NodeFence, NodeFenceSpec, RedfishFence};
use orbivisor_types::node::{FEATURES, Node, NodeSpec, NodeStatus};
use orbivisor_types::resource::Resource;
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState, TaskStatus};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

/// 전원 관리자 없는 API
async fn env() -> Env {
    Env::start().await
}

/// 저장소에만 있는 켜진 노드(실행기 없음). `edit`로 바꾼다.
async fn add_node(env: &Env, name: &str, edit: impl FnOnce(&mut Node)) -> Uuid {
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
        memory_mib: 8192,
        hypervisor: "mock".into(),
        features: FEATURES.iter().map(|f| f.to_string()).collect(),
        ..Default::default()
    };
    edit(&mut node);
    env.cluster.create(&node).await.unwrap();
    node.id
}

fn eth(mac: &str, cidr: &str) -> Value {
    json!({ "name": "eno1", "kind": "ethernet", "state": "up", "mac": mac, "addresses": [cidr] })
}

async fn set_online(env: &Env, id: Uuid, online: bool) {
    let node = env.cluster.get::<NodeSpec>(id).unwrap().unwrap();
    let status = NodeStatus {
        online,
        ..node.status
    };
    env.cluster
        .update_status::<NodeSpec>(id, &status)
        .await
        .unwrap();
}

async fn finish_task(env: &Env, id: Uuid, state: TaskState, error: Option<&str>) {
    env.cluster
        .update_status::<TaskSpec>(id, &TaskStatus::record(state, error.map(Into::into)))
        .await
        .unwrap();
}

fn power(env: &Env, id: Uuid) -> NodePowerStatus {
    env.cluster
        .get::<NodePowerSpec>(id)
        .unwrap()
        .unwrap()
        .status
}

fn task(env: &Env, id: Uuid) -> Task {
    env.cluster.get::<TaskSpec>(id).unwrap().unwrap()
}

async fn step(env: &Env, node: Uuid, at: u64) -> NodePowerStatus {
    power_sequence(&env.state, node, at).await.unwrap();
    power(env, node)
}

async fn new_task(env: &Env, op: TaskOp, target: Uuid, node: Uuid) -> Uuid {
    let mut t: Task = Resource::new("", TaskSpec { op, target, node });
    t.name = t.id.to_string();
    env.cluster.create(&t).await.unwrap();
    t.id
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// node2(끌 노드)·node3(남는 비투표 노드)
async fn two_more(env: &Env) -> (Uuid, Uuid) {
    let n2 = add_node(env, "node2", |_| {}).await;
    let n3 = add_node(env, "node3", |_| {}).await;
    (n2, n3)
}

/// node2의 펜싱을 가짜 BMC의 Redfish로 둔다.
async fn fence_with_bmc(env: &Env, node: Uuid, url: &str) {
    let mut fence: NodeFence = Resource::new(
        "node2",
        NodeFenceSpec {
            methods: vec![FenceMethod::Redfish(RedfishFence {
                url: format!("{url}/"),
                user: "admin".into(),
                password: Some("pw".into()),
                system_id: None,
                ca_pem: None,
                insecure: false,
            })],
        },
    );
    fence.id = node;
    env.cluster.create(&fence).await.unwrap();
}

#[tokio::test]
async fn power_settings_are_kept_per_node_for_admins() {
    let env = env().await;
    two_more(&env).await;
    add_node(&env, "witness", |n| n.spec.witness = true).await;
    let admin = env.admin().await;
    let wol = json!({ "wake": [{ "kind": "wol", "mac": "52:54:00:00:00:02" }], "standby_w": 6.5 });
    // 둔 적 없음
    let (status, _) = admin.get("/nodes/node2/power-settings").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, view) = admin
        .put("/nodes/node2/power-settings", wol.clone(), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["node"], "node2");
    assert_eq!(view["spec"]["wake"][0]["kind"], "wol");
    assert_eq!(view["status"]["phase"], "active");
    // 위트니스·BMC 없는 bmc·빈 방법
    let (status, body) = admin
        .put("/nodes/witness/power-settings", wol.clone(), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = admin
        .put(
            "/nodes/node2/power-settings",
            json!({ "wake": [{ "kind": "bmc" }] }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["message"].as_str().unwrap().contains("no BMC"),
        "{body}"
    );
    let (status, _) = admin
        .put("/nodes/node2/power-settings", json!({ "wake": [] }), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // 보기는 viewer도, 바꾸기·대기·깨우기는 admin만
    let viewer = env.user("viewer", "viewer").await;
    let (status, _) = viewer.get("/nodes/node2/power-settings").await;
    assert_eq!(status, StatusCode::OK);
    let operator = env.user("operator", "operator").await;
    for (status, what) in [
        (
            operator
                .put("/nodes/node2/power-settings", wol.clone(), None)
                .await
                .0,
            "put",
        ),
        (
            operator.delete("/nodes/node2/power-settings").await.0,
            "delete",
        ),
        (
            operator.post("/nodes/node2/standby", json!({})).await.0,
            "standby",
        ),
        (
            operator.post("/nodes/node2/wake", json!({})).await.0,
            "wake",
        ),
        (
            operator.post("/nodes/node2/power-test", json!({})).await.0,
            "power-test",
        ),
    ] {
        assert_eq!(status, StatusCode::FORBIDDEN, "{what}");
    }
    // 지우기
    let (status, _) = admin.delete("/nodes/node2/power-settings").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = admin.get("/nodes/node2/power-settings").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// `dpm`을 모르는 노드가 있으면 쓰지 않는다(409 `cluster_upgrading`).
#[tokio::test]
async fn old_nodes_block_power_settings() {
    let env = env().await;
    add_node(&env, "node2", |_| {}).await;
    add_node(&env, "old", |n| n.status.features.clear()).await;
    let admin = env.admin().await;
    let (status, body) = admin
        .put(
            "/nodes/node2/power-settings",
            json!({ "wake": [{ "kind": "wol", "mac": "52:54:00:00:00:02" }] }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading");
    let (status, body) = admin.post("/nodes/node2/standby", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading");
}

/// 수동 대기도 DPM과 같은 판정(설계 §10)을 거친다: 리더·깨우기 방법 없음·로컬 디스크는 거절, `dry_run`은 미리 보기만.
#[tokio::test]
async fn manual_standby_is_judged_like_dpm() {
    let env = env().await;
    let (n2, _) = two_more(&env).await;
    let admin = env.admin().await;
    let refused = |body: &Value| body["details"]["code"].as_str().unwrap_or("").to_string();
    let (status, body) = admin.post("/nodes/node1/standby", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "dpm_refused");
    assert_eq!(refused(&body), "leader");
    let (status, body) = admin.post("/nodes/node2/standby", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(refused(&body), "no_wake");
    let (status, _) = admin
        .put(
            "/nodes/node2/power-settings",
            json!({ "wake": [{ "kind": "wol", "mac": "52:54:00:00:00:02" }] }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    // 켜 둘 최소 노드(기본 3)는 `ignore_limits`로 넘는다.
    let (status, body) = admin.post("/nodes/node2/standby", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(refused(&body), "min_hosts");
    // 미리 보기: 아무것도 바꾸지 않는다.
    let (status, preview) = admin
        .post(
            "/nodes/node2/standby?dry_run=true&ignore_limits=true",
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["node"], "node2");
    assert_eq!(preview["plan"]["moves"], 0, "{preview}");
    assert_eq!(power(&env, n2).phase, PowerPhase::Active);
    let node = env.cluster.get::<NodeSpec>(n2).unwrap().unwrap();
    assert!(!node.spec.maintenance);
    // 남는 비투표 노드가 없으면(node3이 꺼짐) 거절
    let n3 = env
        .cluster
        .get_by_name::<NodeSpec>("node3")
        .unwrap()
        .unwrap()
        .id;
    set_online(&env, n3, false).await;
    let (status, body) = admin
        .post("/nodes/node2/standby?ignore_limits=true", json!({}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(refused(&body), "cluster_degraded", "{body}");
    // 깨우기 시험의 기다림 범위
    set_online(&env, n3, true).await;
    let (status, _) = admin
        .post("/nodes/node2/power-test?wake_after_secs=0", json!({}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // 대기가 아니면 깨우지 않는다.
    let (status, body) = admin.post("/nodes/node2/wake", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "node_not_standby");
}

/// Ceph 데몬을 돌리는 노드는 재우지 않는다. MDS(계획 194)나 S3 게이트웨이(계획 195)만 있어도 그렇다.
#[tokio::test]
async fn power_management_keeps_gateway_and_mds_nodes_on() {
    use orbivisor_types::ceph::{CEPH_NAME, CephCluster, CephSpec, CephStatus};
    let env = env().await;
    let (n2, _) = two_more(&env).await;
    let admin = env.admin().await;
    let wake = json!({ "wake": [{ "kind": "wol", "mac": "52:54:00:00:00:02" }] });
    let (status, body) = admin.put("/nodes/node2/power-settings", wake, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let spec: CephSpec = serde_json::from_value(json!({
        "fsid": Uuid::nil(), "public_network": "10.0.0.0/24",
        "keys": { "mon": "a", "admin": "a", "bootstrap_osd": "a", "client": "a" },
    }))
    .unwrap();
    let ceph: CephCluster = Resource::new(CEPH_NAME, spec);
    env.cluster.create(&ceph).await.unwrap();
    let ask = "/nodes/node2/standby?dry_run=true&ignore_limits=true";
    let (status, body) = admin.post(ask, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mds = CephStatus {
        mds: vec![n2],
        ..Default::default()
    };
    let rgw = CephStatus {
        rgw: vec![n2],
        ..Default::default()
    };
    for ran in [mds, rgw] {
        let write = env.cluster.update_status::<CephSpec>(ceph.id, &ran);
        write.await.unwrap();
        let (status, body) = admin.post(ask, json!({})).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["details"]["code"], "ceph", "{body}");
    }
}

/// FT 보조(계획 177)를 둔 노드는 재우지 않는다.
#[tokio::test]
async fn a_node_with_a_secondary_does_not_sleep() {
    use orbivisor_types::ft::{FtState, FtStatus};
    use orbivisor_types::vm::{PowerState, Vm};
    let env = env().await;
    let (n2, n3) = two_more(&env).await;
    let admin = env.admin().await;
    let wake = json!({ "wake": [{ "kind": "wol", "mac": "52:54:00:00:00:02" }] });
    let (status, _) = admin.put("/nodes/node2/power-settings", wake, None).await;
    assert_eq!(status, StatusCode::OK);
    let mut spec = common::vm_request("ft")["spec"].clone();
    spec["ft"] = json!({});
    let mut vm: Vm = Resource::new("ft", serde_json::from_value(spec).unwrap());
    vm.spec.node = Some(n3);
    vm.spec.power = PowerState::Running;
    vm.status.ft = Some(FtStatus {
        state: FtState::Protected,
        secondary: Some(n2),
        ..FtStatus::new(n3)
    });
    env.cluster.create(&vm).await.unwrap();
    let ask = "/nodes/node2/standby?dry_run=true&ignore_limits=true";
    let (status, body) = admin.post(ask, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["details"]["code"], "replica_target", "{body}");
}

/// 대기 → 깨우기 전체(BMC): 비우기 Task → `node-standby` Task → 꺼짐 → 대기 → BMC `Reset On` → 켜짐 → active(유지보수
/// 풀림·깨우기 검증 기록).
#[tokio::test]
async fn a_node_goes_to_standby_and_wakes_by_bmc() {
    let env = env().await;
    let (n2, _) = two_more(&env).await;
    let (bmc, url) = Bmc::start(1).await;
    fence_with_bmc(&env, n2, &url).await;
    let admin = env.admin().await;
    // 하드웨어 감시는 (전원 권한 없는) 읽기 전용 계정의 다른 BMC 주소: 깨우기는 펜싱 계정을 쓴다.
    let (monitor, monitor_url) = Bmc::start(1).await;
    let (status, body) = admin
        .put(
            "/nodes/node2/hardware-settings",
            json!({ "bmc": { "kind": "redfish", "url": monitor_url, "user": "monitor", "insecure": true } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = admin
        .put(
            "/nodes/node2/power-settings",
            json!({ "wake": [{ "kind": "bmc" }] }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, drain) = admin
        .post("/nodes/node2/standby?ignore_limits=true", json!({}))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{drain}");
    assert_eq!(drain["spec"]["op"]["kind"], "node-drain");
    let s = power(&env, n2);
    assert_eq!(s.phase, PowerPhase::Evacuating);
    assert!(s.maintenance_by_power);
    let drain_id: Uuid = drain["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(s.task, Some(drain_id));
    assert!(
        env.cluster
            .get::<NodeSpec>(n2)
            .unwrap()
            .unwrap()
            .spec
            .maintenance
    );
    // 다른 노드는 차례가 끝날 때까지 바꾸지 않는다(한 번에 하나).
    let (status, body) = admin
        .post("/nodes/node3/standby?ignore_limits=true", json!({}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    // 비우기가 끝남 → 대기 Task
    assert_eq!(step(&env, n2, now()).await.phase, PowerPhase::Evacuating);
    finish_task(&env, drain_id, TaskState::Succeeded, None).await;
    let s = step(&env, n2, now()).await;
    assert_eq!(s.phase, PowerPhase::PoweringOff);
    let standby = task(&env, s.task.unwrap());
    assert_eq!(standby.spec.op, TaskOp::NodeStandby);
    assert_eq!(standby.spec.node, n2);
    // 노드가 스스로 꺼짐
    finish_task(&env, standby.id, TaskState::Succeeded, None).await;
    set_online(&env, n2, false).await;
    let s = step(&env, n2, now()).await;
    assert_eq!(s.phase, PowerPhase::Standby);
    assert_eq!(s.cycles.len(), 1);
    // 깨우기: BMC로 켬(끝난 기록 Task)
    bmc.off.store(true, Ordering::SeqCst);
    let (status, wake) = admin.post("/nodes/node2/wake", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{wake}");
    assert_eq!(wake["spec"]["op"]["kind"], "node-wake");
    assert_eq!(wake["spec"]["op"]["method"], "bmc");
    assert_eq!(wake["status"]["state"], "succeeded", "{wake}");
    assert_eq!(bmc.reset_types(), ["On"]);
    assert!(monitor.reset_types().is_empty());
    assert!(!bmc.off.load(Ordering::SeqCst));
    assert_eq!(power(&env, n2).phase, PowerPhase::Waking);
    // 아직 꺼짐 — 기다림
    assert_eq!(step(&env, n2, now() + 10).await.phase, PowerPhase::Waking);
    set_online(&env, n2, true).await;
    let s = step(&env, n2, now() + 30).await;
    assert_eq!(s.phase, PowerPhase::Active);
    let verified = s.wake_verified.unwrap();
    assert_eq!(verified.method, WakeKind::Bmc);
    assert!(!s.maintenance_by_power);
    assert!(
        !env.cluster
            .get::<NodeSpec>(n2)
            .unwrap()
            .unwrap()
            .spec
            .maintenance
    );
    // 깨우기 방법이 바뀌면 검증 기록을 지운다.
    let (status, _) = admin
        .put(
            "/nodes/node2/power-settings",
            json!({ "wake": [{ "kind": "wol", "mac": "52:54:00:00:00:02" }, { "kind": "bmc" }] }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(power(&env, n2).wake_verified.is_none());
}

/// WoL 깨우기: 같은 서브넷의 켜진 노드에 `node-wake` Task. 길이 없으면 실패 기록이고 곧 다음 방법, 마지막이면 `wake_failed`.
#[tokio::test]
async fn wol_wakes_from_a_node_on_the_same_subnet() {
    let env = env().await;
    let mac = "52:54:00:00:00:02";
    let n2 = add_node(&env, "node2", |n| {
        n.status.interfaces = vec![serde_json::from_value(eth(mac, "10.0.0.12/24")).unwrap()];
    })
    .await;
    let n3 = add_node(&env, "node3", |n| {
        n.status.interfaces =
            vec![serde_json::from_value(eth("52:54:00:00:00:03", "10.0.0.13/24")).unwrap()];
    })
    .await;
    let mut power_res: NodePower = Resource::new(
        "node2",
        serde_json::from_value(json!({ "wake": [{ "kind": "wol", "mac": mac }, { "kind": "command", "on": "false", "status": "echo off" }] }))
            .unwrap(),
    );
    power_res.id = n2;
    power_res.status.phase = PowerPhase::Standby;
    env.cluster.create(&power_res).await.unwrap();
    set_online(&env, n2, false).await;
    let admin = env.admin().await;
    let (status, wake) = admin.post("/nodes/node2/wake", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{wake}");
    assert_eq!(wake["spec"]["node"], n3.to_string(), "{wake}");
    assert_eq!(
        wake["spec"]["op"]["wol"],
        json!({ "mac": mac, "iface": "eno1", "address": "10.0.0.255" })
    );
    // 다음 방법(명령 `false`)은 곧 실패 → wake_failed
    let id: Uuid = wake["id"].as_str().unwrap().parse().unwrap();
    finish_task(&env, id, TaskState::Failed, Some("no route")).await;
    let s = step(&env, n2, now()).await;
    assert_eq!(s.phase, PowerPhase::Waking);
    assert_eq!(s.wake_try.unwrap().index, 1);
    let attempt = task(&env, s.task.unwrap());
    assert_eq!(attempt.status.state, TaskState::Failed);
    let s = step(&env, n2, now()).await;
    assert_eq!(s.phase, PowerPhase::WakeFailed, "{s:?}");
    assert!(s.last_error.unwrap().contains("every wake method failed"));
    // node3이 꺼지면 WoL을 보낼 노드가 없다.
    set_online(&env, n3, false).await;
    let (status, wake) = admin.post("/nodes/node2/wake", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{wake}");
    assert_eq!(wake["status"]["state"], "failed");
    assert!(
        wake["status"]["error"]
            .as_str()
            .unwrap()
            .contains("no awake node shares a subnet"),
        "{wake}"
    );
}

/// 깨어나지 않으면 15분 뒤 `wake_failed`.
#[tokio::test]
async fn a_node_that_never_comes_back_fails_to_wake() {
    let env = env().await;
    let (n2, _) = two_more(&env).await;
    let (_bmc, url) = Bmc::start(1).await;
    fence_with_bmc(&env, n2, &url).await;
    let mut p: NodePower = Resource::new(
        "node2",
        serde_json::from_value(json!({ "wake": [{ "kind": "bmc" }] })).unwrap(),
    );
    p.id = n2;
    p.status.phase = PowerPhase::Standby;
    env.cluster.create(&p).await.unwrap();
    set_online(&env, n2, false).await;
    let admin = env.admin().await;
    let (status, wake) = admin.post("/nodes/node2/wake", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{wake}");
    let s = step(&env, n2, now() + 60).await;
    assert_eq!(s.phase, PowerPhase::Waking);
    let s = step(&env, n2, now() + 901).await;
    assert_eq!(s.phase, PowerPhase::WakeFailed);
    assert!(s.wake_failed_at.is_some());
}

/// 깨우기 시험: 대기에 들어간 뒤 기다림이 지나면 스스로 깨우고 깨어나면 `wake_verified`.
#[tokio::test]
async fn a_power_test_wakes_the_node_and_records_it() {
    let env = env().await;
    let (n2, _) = two_more(&env).await;
    let (bmc, url) = Bmc::start(1).await;
    fence_with_bmc(&env, n2, &url).await;
    let admin = env.admin().await;
    admin
        .put(
            "/nodes/node2/power-settings",
            json!({ "wake": [{ "kind": "bmc" }] }),
            None,
        )
        .await;
    let (status, drain) = admin
        .post(
            "/nodes/node2/power-test?wake_after_secs=30&ignore_limits=true",
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{drain}");
    assert_eq!(power(&env, n2).test_wake_after_secs, Some(30));
    finish_task(
        &env,
        drain["id"].as_str().unwrap().parse().unwrap(),
        TaskState::Succeeded,
        None,
    )
    .await;
    let s = step(&env, n2, now()).await;
    finish_task(&env, s.task.unwrap(), TaskState::Succeeded, None).await;
    set_online(&env, n2, false).await;
    let t = now();
    let s = step(&env, n2, t).await;
    assert_eq!(s.phase, PowerPhase::Standby);
    // 기다림 전
    assert_eq!(step(&env, n2, t + 10).await.phase, PowerPhase::Standby);
    assert!(bmc.reset_types().is_empty());
    let s = step(&env, n2, t + 31).await;
    assert_eq!(s.phase, PowerPhase::Waking);
    assert_eq!(bmc.reset_types(), ["On"]);
    set_online(&env, n2, true).await;
    let s = step(&env, n2, t + 60).await;
    assert_eq!(s.phase, PowerPhase::Active);
    assert_eq!(s.wake_verified.unwrap().method, WakeKind::Bmc);
    assert_eq!(s.test_wake_after_secs, None);
}

/// 이 노드의 `node-standby`: 확인을 지나지 않으면 끄지 않고, WoL을 켜지 못해도 끄지 않으며, 다 되면 WoL을 켜고 끈다.
#[tokio::test]
async fn the_standby_task_checks_enables_wol_and_powers_off() {
    let mut env = env().await;
    let host = Arc::new(MemoryHostPower::default());
    let h = host.clone();
    env.stop_runner().await;
    env.start_runner_config(Arc::new(FakeStorage::default()), move |c| {
        c.host_power = Some(h);
    })
    .await;
    let me = env.node;
    let mut p: NodePower = Resource::new(
        "node1",
        serde_json::from_value(
            json!({ "wake": [{ "kind": "wol", "mac": "52:54:00:00:00:01", "iface": "eno1" }] }),
        )
        .unwrap(),
    );
    p.id = me;
    env.cluster.create(&p).await.unwrap();
    let admin = env.admin().await;
    let run = async |env: &Env| {
        let t = new_task(env, TaskOp::NodeStandby, me, me).await;
        admin.wait_task(&json!({ "id": t })).await
    };
    // 단계가 powering_off가 아님
    let done = run(&env).await;
    assert_eq!(done["status"]["state"], "failed");
    assert!(
        done["status"]["error"]
            .as_str()
            .unwrap()
            .contains("not powering_off"),
        "{done}"
    );
    // 유지보수가 아님
    let mut status = power(&env, me);
    status.phase = PowerPhase::PoweringOff;
    env.cluster
        .update_status::<NodePowerSpec>(me, &status)
        .await
        .unwrap();
    let done = run(&env).await;
    assert!(
        done["status"]["error"]
            .as_str()
            .unwrap()
            .contains("maintenance"),
        "{done}"
    );
    let node = env.cluster.get::<NodeSpec>(me).unwrap().unwrap();
    env.cluster
        .update_spec(
            me,
            None,
            node.labels.clone(),
            &NodeSpec {
                maintenance: true,
                ..node.spec
            },
        )
        .await
        .unwrap();
    // WoL을 켜지 못함
    *host.fail_wol.lock().unwrap() = Some("Operation not supported".into());
    let done = run(&env).await;
    assert_eq!(done["status"]["state"], "failed");
    assert!(
        done["status"]["error"]
            .as_str()
            .unwrap()
            .contains("Operation not supported"),
        "{done}"
    );
    assert!(host.calls().is_empty());
    // 다 됨
    *host.fail_wol.lock().unwrap() = None;
    let done = run(&env).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert_eq!(host.calls(), ["wol eno1", "poweroff"]);
}

/// 리더는 대기 Task를 만든 뒤에 단계를 `powering_off`로 쓴다(`step`). 끌 노드가 그 사이에 Task를 보면 아직 `evacuating`이므로
/// 거절하지 않고 리더의 다음 쓰기를 잠깐 기다린다(CI dpm-it에서 dpm5가 "evacuating, not powering_off"로 대기에 실패하던 것).
#[tokio::test]
async fn the_standby_task_waits_for_powering_off_after_evacuating() {
    let mut env = env().await;
    let host = Arc::new(MemoryHostPower::default());
    let h = host.clone();
    env.stop_runner().await;
    env.start_runner_config(Arc::new(FakeStorage::default()), move |c| {
        c.host_power = Some(h);
    })
    .await;
    let me = env.node;
    let mut p: NodePower = Resource::new(
        "node1",
        serde_json::from_value(json!({ "wake": [{ "kind": "bmc" }] })).unwrap(),
    );
    p.id = me;
    env.cluster.create(&p).await.unwrap();
    let node = env.cluster.get::<NodeSpec>(me).unwrap().unwrap();
    env.cluster
        .update_spec(
            me,
            None,
            node.labels.clone(),
            &NodeSpec {
                maintenance: true,
                ..node.spec
            },
        )
        .await
        .unwrap();
    let mut status = power(&env, me);
    status.phase = PowerPhase::Evacuating;
    env.cluster
        .update_status::<NodePowerSpec>(me, &status)
        .await
        .unwrap();
    let admin = env.admin().await;
    let t = new_task(&env, TaskOp::NodeStandby, me, me).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    status.phase = PowerPhase::PoweringOff;
    env.cluster
        .update_status::<NodePowerSpec>(me, &status)
        .await
        .unwrap();
    let done = admin.wait_task(&json!({ "id": t })).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert_eq!(host.calls(), ["poweroff"]);
}

/// 이 노드의 `node-wake`: 받은 길로 매직 패킷을 보낸다.
#[tokio::test]
async fn the_wake_task_sends_the_magic_packet() {
    let mut env = env().await;
    let sender = Arc::new(MemoryWakeSender::default());
    let s = sender.clone();
    env.stop_runner().await;
    env.start_runner_config(Arc::new(FakeStorage::default()), move |c| {
        c.wake = Some(s);
    })
    .await;
    let n2 = add_node(&env, "node2", |_| {}).await;
    let op: TaskOp = serde_json::from_value(json!({
        "kind": "node-wake", "method": "wol",
        "wol": { "mac": "52:54:00:00:00:02", "iface": "eno1", "address": "10.0.0.255" }
    }))
    .unwrap();
    let t = new_task(&env, op, n2, env.node).await;
    let admin = env.admin().await;
    let done = admin.wait_task(&json!({ "id": t })).await;
    assert_eq!(done["status"]["state"], "succeeded", "{done}");
    assert_eq!(
        sender.sent(),
        [(
            "52:54:00:00:00:02".to_string(),
            "10.0.0.255".parse::<IpAddr>().unwrap(),
            "eno1".to_string()
        )]
    );
}

/// 선언: `NodePower` 문서(이름 = 노드)를 적용하고 내보낸다.
#[tokio::test]
async fn power_settings_apply_declaratively() {
    let env = env().await;
    let n2 = add_node(&env, "node2", |_| {}).await;
    let admin = env.admin().await;
    let doc = json!({ "documents": [{ "apiVersion": "orbivisor.io/v1", "kind": "NodePower", "metadata": { "name": "node2" },
        "spec": { "wake": [{ "kind": "wol", "mac": "52:54:00:00:00:02" }], "dpm": "exclude" } }] });
    let (status, started) = admin.post("/apply", doc).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let task = admin.wait_task(&started["task"]).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let p = env.cluster.get::<NodePowerSpec>(n2).unwrap().unwrap();
    assert_eq!(p.name, "node2");
    assert_eq!(
        serde_json::to_value(&p.spec).unwrap()["dpm"],
        json!("exclude")
    );
    // 없는 노드
    let bad = json!({ "documents": [{ "apiVersion": "orbivisor.io/v1", "kind": "NodePower", "metadata": { "name": "nope" },
        "spec": { "wake": [{ "kind": "bmc" }] } }] });
    let (status, plan) = admin.post("/apply?dry_run=true", bad).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["summary"]["blocked"], 1, "{plan}");
}
