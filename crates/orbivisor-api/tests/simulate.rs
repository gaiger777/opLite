//! HA 시뮬레이션 API(계획 81-5): `POST /simulate`·`GET /ha/readiness`. 권한(루트 `cluster.read`)·기능 게이트
//! (`capacity-forecast`)·몸 검사, **실제 HA 복구가 옮긴 자리 == 같은 상태에서 시뮬레이션한 자리**(HA 그룹 우선순위·
//! restricted·anti-affinity·`ha_may_violate`·`state: stopped`·HA가 아닌 VM), 단계 넷을 겹친 요청의 결정성(같은 몸 두 번 →
//! 같은 바이트), VM 더하기의 `ha_capacity` 거절, 노드 더하기 뒤 못 놓던 VM이 놓임, 비우기 미리 보기의 막힘 이유, 리더의
//! N+1 판정. 저장소에 노드를 직접 기록한다(QEMU 없음).

mod common;

use std::time::Duration;

use common::{Env, WAIT, vm_request};
use orbivisor_api::{HaManager, HaManagerConfig};
use orbivisor_cluster::types::{LeaderRequest, NodeId};
use orbivisor_types::node::{CAPACITY_FORECAST, FEATURES, Fencing, NodeHa, NodeSpec, NodeStatus};
use orbivisor_types::placement::{
    HaGroupNode, HaGroupSpec, HaGroupStatus, PlacementRuleSpec, PlacementRuleStatus, RuleKind,
};
use orbivisor_types::resource::Resource;
use orbivisor_types::vm::{Arch, HaState, PowerState, Vm, VmHa, VmPhase, VmSpec, VmStatus};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

/// 모든 기능(`capacity-forecast` 포함)
fn features() -> Vec<String> {
    FEATURES.iter().copied().map(String::from).collect()
}

/// 이 노드(시험 Env)도 `capacity-forecast`를 알린다.
async fn upgrade_me(env: &Env) {
    let mut me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    me.status.features = features();
    env.cluster
        .update_status::<NodeSpec>(env.node, &me.status)
        .await
        .unwrap();
}

/// HA 가능 노드(`recover_after` 초)를 저장소에 직접 만든다.
async fn node(env: &Env, name: &str, memory_mib: u64, recover_after: u64) -> Uuid {
    node_with(env, name, memory_mib, recover_after, |_| {}).await
}

async fn node_with(
    env: &Env,
    name: &str,
    memory_mib: u64,
    recover_after: u64,
    tweak: impl FnOnce(&mut Resource<NodeSpec, NodeStatus>),
) -> Uuid {
    let mut node = Resource::new(
        name,
        NodeSpec {
            sdn: None,
            host_resources: None,
            address: "127.0.0.1:1".into(),
            maintenance: false,
            witness: false,
            roles: None,
        },
    );
    node.status = NodeStatus {
        online: true,
        cpus: 4,
        memory_mib,
        hypervisor: "mock".into(),
        arch: Some(Arch::Aarch64),
        ha: Some(NodeHa {
            fencing: Fencing::Process,
            recover_after_secs: recover_after,
            fence_after_secs: None,
        }),
        features: features(),
        ..Default::default()
    };
    tweak(&mut node);
    env.cluster.create(&node).await.unwrap();
    node.id
}

/// 노드 `node`에서 켜진(또는 `power`) VM을 직접 만든다.
async fn vm(env: &Env, name: &str, node: Uuid, ha: Option<VmHa>, power: PowerState) -> Vm {
    let mut spec: VmSpec = serde_json::from_value(vm_request(name)["spec"].clone()).unwrap();
    spec.memory_mib = 2048;
    spec.nics.clear();
    spec.node = Some(node);
    spec.ha = ha;
    spec.power = power;
    let mut vm: Vm = Resource::new(name, spec);
    if power == PowerState::Running {
        vm.status = VmStatus {
            phase: VmPhase::Running,
            node: Some(node),
            pid: Some(4242),
            ..Default::default()
        };
    }
    vm.revision = env.cluster.create(&vm).await.unwrap();
    vm
}

fn ha() -> Option<VmHa> {
    Some(VmHa::default())
}

fn ha_in(group: &str) -> Option<VmHa> {
    Some(VmHa {
        group: Some(group.into()),
        ..Default::default()
    })
}

async fn group(env: &Env, name: &str, nodes: &[(&str, u32)], restricted: bool) {
    let g: Resource<HaGroupSpec, HaGroupStatus> = Resource::new(
        name,
        HaGroupSpec {
            nodes: nodes
                .iter()
                .map(|(node, priority)| HaGroupNode {
                    node: node.to_string(),
                    priority: *priority,
                })
                .collect(),
            restricted,
            nofailback: false,
        },
    );
    env.cluster.create(&g).await.unwrap();
}

async fn rule(env: &Env, name: &str, kind: RuleKind, vms: &[&str], may_violate: bool) {
    rule_spec(
        env,
        name,
        PlacementRuleSpec {
            kind,
            vms: vms.iter().map(|v| v.to_string()).collect(),
            vm_tag: None,
            nodes: vec![],
            node_tag: None,
            weight: None,
            enabled: true,
            ha_may_violate: may_violate,
        },
    )
    .await;
}

async fn rule_spec(env: &Env, name: &str, spec: PlacementRuleSpec) {
    let r: Resource<PlacementRuleSpec, PlacementRuleStatus> = Resource::new(name, spec);
    env.cluster.create(&r).await.unwrap();
}

fn get(env: &Env, id: Uuid) -> Vm {
    env.cluster.get::<VmSpec>(id).unwrap().unwrap()
}

/// 시뮬레이션 결과의 옮김(VM 이름 → 대상 노드 이름)과 못 놓은 VM 이름
fn moves_of(step: &Value) -> (Vec<(String, String)>, Vec<String>) {
    let moves = step["fail"]["moves"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["vm_name"].as_str().unwrap().to_string(),
                m["to_name"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    let stranded = step["fail"]["stranded"]
        .as_array()
        .map(|s| {
            s.iter()
                .map(|x| x["vm_name"].as_str().unwrap().to_string())
                .collect()
        })
        .unwrap_or_default();
    (moves, stranded)
}

/// 권한·기능 게이트·몸 검사
#[tokio::test]
async fn simulate_needs_cluster_read_the_feature_and_a_valid_body() {
    let env = Env::start().await;
    let admin = env.admin().await;
    node(&env, "svc01", 8192, 60).await;
    let body = json!({ "steps": [{ "fail": { "nodes": ["svc01"] } }] });
    // 이 노드가 아직 모른다(옛 판처럼 기능을 빼 둔다).
    let mut me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    me.status.features.retain(|f| f != CAPACITY_FORECAST);
    env.cluster
        .update_status::<NodeSpec>(env.node, &me.status)
        .await
        .unwrap();
    let (status, got) = admin.post("/simulate", body.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{got}");
    assert_eq!(got["code"], "cluster_upgrading");
    assert_eq!(admin.get("/ha/readiness").await.0, StatusCode::CONFLICT);
    upgrade_me(&env).await;

    let nobody = env.user("nobody", "none").await;
    assert_eq!(
        nobody.post("/simulate", body.clone()).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(nobody.get("/ha/readiness").await.0, StatusCode::FORBIDDEN);
    let viewer = env.user("viewer", "viewer").await;
    let (status, got) = viewer.post("/simulate", body).await;
    assert_eq!(status, StatusCode::OK, "{got}");

    let too_many: Vec<Value> = (0..17)
        .map(|_| json!({ "fail": { "nodes": ["svc01"] } }))
        .collect();
    for bad in [
        json!({ "steps": [] }),
        json!({ "steps": too_many }),
        json!({ "steps": [{ "fail": { "nodes": ["nope"] } }] }),
        json!({ "steps": [{ "fail": {} }] }),
        json!({ "steps": [{ "fail": { "node_tag": "zone" } }] }),
        json!({ "steps": [{ "fail": { "node_tag": "zone=x" } }] }),
        json!({ "steps": [{ "add_vms": { "count": 501, "memory_mib": 512 } }] }),
        json!({ "steps": [{ "add_vms": { "memory_mib": 512, "ha": { "group": "nope" } } }] }),
        json!({ "steps": [{ "add_vms": { "memory_mib": 512, "disks": [{ "pool": "nope", "size_bytes": 1 }] } }] }),
        json!({ "steps": [{ "add_nodes": { "like": "svc01", "count": 33 } }] }),
        json!({ "steps": [{ "add_nodes": { "like": "nope" } }] }),
        json!({ "steps": [{ "drain": { "node": "nope" } }] }),
    ] {
        let (status, got) = admin.post("/simulate", bad.clone()).await;
        assert!(
            status == StatusCode::BAD_REQUEST || status == StatusCode::UNPROCESSABLE_ENTITY,
            "{bad}: {status} {got}"
        );
    }
}

/// 같은 클러스터 상태에서 노드 하나를 죽였을 때 실제 HA 복구가 옮긴 자리가 시뮬레이션의 자리와 같다: HA 그룹 우선순위,
/// restricted 그룹(놓을 곳 없음), anti-affinity, `ha_may_violate`로 어기고 놓기, `state: stopped`(옮기되 끄기), HA가 아닌
/// VM(그대로), 메모리 넘침(그래도 놓음).
#[tokio::test]
async fn the_real_recovery_matches_the_simulation() {
    let env = Env::start().await;
    upgrade_me(&env).await;
    let admin = env.admin().await;
    // (노드를 만들기 전에 — 설정은 모든 노드가 지금 판이어야 바꾼다) 대상 노드마다의 동시 시작 상한이 차례를 바꾸지 않게(자리는 같고 시간만 바뀐다 — 설계 위험 절)
    let (status, got) = admin
        .patch("/settings", json!({ "ha_start_concurrency": 16 }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let failed = node(&env, "failed", 16384, 1).await;
    node(&env, "a", 6144, 60).await;
    node(&env, "b", 8192, 60).await;
    node(&env, "c", 1024, 60).await;
    group(&env, "prefer-c", &[("c", 10), ("a", 1)], false).await;
    group(&env, "only-failed", &[("failed", 1)], true).await;
    rule(
        &env,
        "spread",
        RuleKind::AntiAffinity,
        &["w1", "w2", "w3", "w4"],
        true,
    )
    .await;
    let mut vms = [
        vm(&env, "db", failed, ha_in("prefer-c"), PowerState::Running).await,
        vm(
            &env,
            "pinned",
            failed,
            ha_in("only-failed"),
            PowerState::Running,
        )
        .await,
        vm(&env, "w1", failed, ha(), PowerState::Running).await,
        vm(&env, "w2", failed, ha(), PowerState::Running).await,
        vm(&env, "w3", failed, ha(), PowerState::Running).await,
        vm(&env, "w4", failed, ha(), PowerState::Running).await,
        vm(
            &env,
            "cold",
            failed,
            Some(VmHa {
                state: HaState::Stopped,
                ..Default::default()
            }),
            PowerState::Stopped,
        )
        .await,
        vm(&env, "plain", failed, None, PowerState::Running).await,
    ];
    vms.sort_by(|a, b| a.name.cmp(&b.name));

    let (status, sim) = admin
        .post(
            "/simulate",
            json!({ "steps": [{ "fail": { "nodes": ["failed"] } }], "use_load": false, "readiness": false }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{sim}");
    let (moves, stranded) = moves_of(&sim["steps"][0]);
    assert_eq!(stranded, vec!["pinned".to_string()], "{sim}");
    assert!(moves.iter().any(|(vm, _)| vm == "cold"), "{sim}");
    assert!(!moves.iter().any(|(vm, _)| vm == "plain"), "{sim}");
    assert_eq!(sim["steps"][0]["fail"]["not_ha"][0]["vm_name"], "plain");
    // 넷 이상이 셋에 가므로 anti-affinity를 어기고 놓는 VM이 있다.
    assert!(
        sim["steps"][0]["fail"]["moves"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["broken_rules"] == json!(["spread"])),
        "{sim}"
    );

    let manager = HaManager::spawn(
        env.state.clone(),
        HaManagerConfig {
            tick: Duration::from_millis(100),
            ..Default::default()
        },
    );
    let name_of = |id: Uuid| {
        env.cluster
            .get::<NodeSpec>(id)
            .unwrap()
            .map(|n| n.name)
            .unwrap_or_default()
    };
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        let now: Vec<(String, String)> = vms
            .iter()
            .map(|v| get(&env, v.id))
            .filter(|v| v.spec.node != Some(failed))
            .map(|v| (v.name.clone(), name_of(v.spec.node.unwrap())))
            .collect();
        if now.len() == moves.len() {
            let mut want = moves.clone();
            want.sort();
            assert_eq!(
                now, want,
                "real recovery differs from the simulation: {sim}"
            );
            break;
        }
        assert!(std::time::Instant::now() < deadline, "recovery: {now:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // 못 놓은 VM은 그 자리에 남고 같은 이유를 적는다.
    let pinned = vms.iter().find(|v| v.name == "pinned").unwrap();
    assert_eq!(get(&env, pinned.id).spec.node, Some(failed));
    assert_eq!(
        get(&env, pinned.id).status.last_error.as_deref(),
        sim["steps"][0]["fail"]["stranded"][0]["reason"].as_str()
    );
    let cold = vms.iter().find(|v| v.name == "cold").unwrap();
    assert_eq!(get(&env, cold.id).spec.power, PowerState::Stopped);
    manager.shutdown().await;
}

/// 단계 넷을 겹친 요청: 같은 몸을 두 번 보내면 같은 바이트(`use_load: false`). 노드를 더하면 못 놓던 VM(그 레이블의 노드로만
/// 가는 VM)이 놓이고, 영역 장애(`node_tag`)는 그 레이블의 노드 모두, 비우기는 막힌 VM의 이유를 비우기 Task처럼 적는다.
#[tokio::test]
async fn stacked_steps_are_deterministic() {
    let env = Env::start().await;
    upgrade_me(&env).await;
    let admin = env.admin().await;
    let a = node_with(&env, "a", 16384, 60, |n| {
        n.labels.insert("zone".into(), "x".into());
    })
    .await;
    node_with(&env, "b", 16384, 60, |n| {
        n.labels.insert("zone".into(), "y".into());
    })
    .await;
    rule_spec(
        &env,
        "in-x",
        PlacementRuleSpec {
            kind: RuleKind::NodeAffinity,
            vms: vec!["xvm".into()],
            vm_tag: None,
            nodes: vec![],
            node_tag: Some("zone=x".into()),
            weight: None,
            enabled: true,
            ha_may_violate: false,
        },
    )
    .await;
    vm(&env, "xvm", a, ha(), PowerState::Running).await;
    vm(&env, "yvm", a, ha(), PowerState::Running).await;

    // 지금은 a가 죽으면 xvm을 놓을 곳이 없다.
    let (_, before) = admin
        .post(
            "/simulate",
            json!({ "steps": [{ "fail": { "node_tag": "zone=x" } }], "use_load": false }),
        )
        .await;
    assert_eq!(
        moves_of(&before["steps"][0]).1,
        vec!["xvm".to_string()],
        "{before}"
    );
    assert_eq!(before["readiness"]["level"], "insufficient", "{before}");

    let body = json!({
        "steps": [
            { "add_nodes": { "like": "a", "count": 1, "labels": { "zone": "x" } } },
            { "add_vms": { "count": 3, "vcpus": 2, "memory_mib": 1024, "ha": { "priority": 70 } } },
            { "drain": { "node": "b" } },
            { "fail": { "node_tag": "zone=x" } }
        ],
        "use_load": false
    });
    let raw = || async {
        let resp = admin
            .http
            .post(format!("{}/api/v1/simulate", admin.base))
            .bearer_auth(admin.token.clone().unwrap())
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        resp.bytes().await.unwrap()
    };
    let (first, second) = (raw().await, raw().await);
    assert_eq!(first, second);
    let out: Value = serde_json::from_slice(&first).unwrap();
    assert_eq!(out["steps"][0]["add_nodes"]["nodes"], json!(["sim-a-1"]));
    assert_eq!(
        out["steps"][1]["add_vms"]["placed"]
            .as_array()
            .unwrap()
            .len(),
        3,
        "{out}"
    );
    // b를 비우면 그 위의 가짜 VM은 a나 sim-a-1로 간다.
    assert!(out["steps"][2]["drain"]["blocked"].is_null(), "{out}");
    // 영역 x(a와 sim-a-1)가 죽으면 xvm은 갈 곳이 없고(영역 밖), 나머지는 b로 간다(유지보수라 못 받음 → 못 놓음).
    let (moves, stranded) = moves_of(&out["steps"][3]);
    assert!(stranded.contains(&"xvm".to_string()), "{out}");
    assert!(
        moves.is_empty() || moves.iter().all(|(_, to)| to != "b"),
        "{out}"
    );
    assert_eq!(
        out["steps"][3]["fail"]["failed"],
        json!(["a", "sim-a-1"]),
        "{out}"
    );

    // 노드만 더하면 a가 죽어도 xvm이 sim-a-1로 간다.
    let (_, after) = admin
        .post(
            "/simulate",
            json!({ "steps": [
                { "add_nodes": { "like": "a", "labels": { "zone": "x" } } },
                { "fail": { "nodes": ["a"] } }
            ], "use_load": false }),
        )
        .await;
    let (moves, stranded) = moves_of(&after["steps"][1]);
    assert!(stranded.is_empty(), "{after}");
    assert!(moves.contains(&("xvm".into(), "sim-a-1".into())), "{after}");
}

/// HA 용량 예약을 넘는 HA VM은 `ha_capacity`(VM 시작의 409와 같은 문구)로 거절한다. 비우기는 막힌 VM의 이유를 적는다.
#[tokio::test]
async fn add_vms_refuses_past_the_ha_reserve_and_drain_reports_blocked_vms() {
    let env = Env::start().await;
    upgrade_me(&env).await;
    let admin = env.admin().await;
    let (status, got) = admin
        .patch("/settings", json!({ "ha_reserve": { "nodes": 1 } }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let a = node(&env, "a", 8192, 60).await;
    node(&env, "b", 8192, 60).await;
    let (status, out) = admin
        .post(
            "/simulate",
            json!({ "steps": [{ "add_vms": { "count": 3, "memory_mib": 3072, "ha": {} } }], "use_load": false }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    let step = &out["steps"][0]["add_vms"];
    // 16 GiB 가운데 8 GiB 예약: 3 GiB 둘까지만
    assert_eq!(step["placed"].as_array().unwrap().len(), 2, "{out}");
    assert!(
        step["refused"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("would use capacity reserved for HA recovery"),
        "{out}"
    );
    assert_eq!(out["readiness"]["reserve"]["ok"], true, "{out}");

    // a에만 놓는 hard 규칙이면 비우기 Task와 같은 "placement rule" 이유
    vm(&env, "stuck", a, None, PowerState::Running).await;
    rule_spec(
        &env,
        "stay-a",
        PlacementRuleSpec {
            kind: RuleKind::NodeAffinity,
            vms: vec!["stuck".into()],
            vm_tag: None,
            nodes: vec!["a".into()],
            node_tag: None,
            weight: None,
            enabled: true,
            ha_may_violate: false,
        },
    )
    .await;
    let (_, out) = admin
        .post(
            "/simulate",
            json!({ "steps": [{ "drain": { "node": "a" } }], "use_load": false }),
        )
        .await;
    assert_eq!(
        out["steps"][0]["drain"]["blocked"],
        json!([{ "vm_name": "stuck", "reason": "placement rule stay-a" }]),
        "{out}"
    );
}

/// 리더의 N+1 판정: HA 관리자가 미리 고른 뒤 `GET /ha/readiness`가 노드마다의 결과와 판정을 보인다.
#[tokio::test]
async fn the_leader_shows_ha_readiness() {
    let env = Env::start().await;
    upgrade_me(&env).await;
    let admin = env.admin().await;
    let a = node(&env, "a", 8192, 60).await;
    let b = node(&env, "b", 8192, 60).await;
    group(&env, "only-a", &[("a", 1)], true).await;
    vm(&env, "x", a, ha(), PowerState::Running).await;
    vm(&env, "y", a, ha_in("only-a"), PowerState::Running).await;
    // a·b가 살아 있게 리스를 갱신한다(미리 고르기는 리스가 새로운 노드만 대상으로 본다).
    for n in [a, b] {
        env.cluster
            .execute_as_leader(LeaderRequest::RenewLease {
                node: NodeId(n),
                checks: vec![],
                load: None,
            })
            .await
            .unwrap();
    }
    let (status, before) = admin.get("/ha/readiness").await;
    assert_eq!(status, StatusCode::OK, "{before}");
    assert_eq!(before["stale"], true, "{before}");
    let manager = HaManager::spawn(
        env.state.clone(),
        HaManagerConfig {
            tick: Duration::from_millis(100),
            ..Default::default()
        },
    );
    let deadline = std::time::Instant::now() + WAIT;
    let report = loop {
        let (_, r) = admin.get("/ha/readiness").await;
        if r["readiness"].is_object() {
            break r;
        }
        assert!(std::time::Instant::now() < deadline, "{r}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    manager.shutdown().await;
    assert_eq!(report["stale"], false, "{report}");
    let r = &report["readiness"];
    assert_eq!(r["level"], "insufficient", "{report}");
    let case_a = r["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["name"] == "a")
        .unwrap();
    assert_eq!(
        (case_a["ha_vms"].as_u64(), case_a["moves"].as_u64()),
        (Some(2), Some(1))
    );
    assert_eq!(case_a["stranded"][0]["vm_name"], "y", "{report}");
}
