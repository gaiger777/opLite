//! 오버커밋률(계획 86): 설정(86-1 — 검증·메모리 위험 확인·감사·이력·섞인 판·노드 지우기)과 한도를 지키는 곳(86-2 — 만들기·
//! 켜기·고정 노드 켜기·마이그레이션·핫플러그·비우기·`/vm-checks`). 볼륨을 만들지 않거나 `FakeStorage`를 쓴다(CI `check` 잡에
//! qemu-img가 없다).

mod common;

use std::sync::Arc;

use common::{Client, Env, FakeStorage, vm_request};
use orbivisor_types::node::{FEATURES, Node, NodeSpec, NodeStatus, OVERCOMMIT};
use orbivisor_types::numa::HostResources;
use orbivisor_types::resource::Resource;
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use orbivisor_types::vm::{Arch, VmSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

fn assert_error(got: &(StatusCode, Value), status: StatusCode, code: &str) {
    assert_eq!(got.0, status, "{}", got.1);
    assert_eq!(got.1["code"], code, "{}", got.1);
}

/// 실행기도 reconciler도 없는 노드를 저장소에만 만든다(모든 기능을 알린다).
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
        arch: Some(Arch::Aarch64),
        features: FEATURES.iter().map(|f| f.to_string()).collect(),
        version: Some(orbivisor_types::version::BUILD.into()),
        firmware_caps: Some(orbivisor_types::node::FirmwareCaps {
            tpm: true,
            secure_boot: true,
        }),
        ..Default::default()
    };
    edit(&mut node);
    env.cluster.create(&node).await.unwrap();
    node.id
}

/// 이 노드에서 볼륨 Task를 받는 실행기를 `FakeStorage`로 바꾼다.
async fn fake_storage(env: &mut Env) {
    env.stop_runner().await;
    env.start_runner_with(Arc::new(FakeStorage::default()))
        .await;
}

fn stored(env: &Env) -> SettingsSpec {
    env.cluster
        .get_by_name::<SettingsSpec>(SETTINGS_NAME)
        .unwrap()
        .map(|s| s.spec)
        .unwrap_or_default()
}

async fn set(admin: &Client, body: Value) -> (StatusCode, Value) {
    admin.patch("/settings", body, None).await
}

// -------------------------------------------------------------------------------------------------------------
// 86-1: 설정
// -------------------------------------------------------------------------------------------------------------

/// 범위 밖은 400 `invalid_overcommit`, 준 칸만 바꾸고(처음이면 추천값에 얹음), `null`이면 옛 동작으로 지운다.
#[tokio::test]
async fn overcommit_settings_are_validated_merged_and_cleared() {
    let env = Env::start().await;
    let admin = env.admin().await;
    for bad in [
        json!({ "overcommit": { "cpu_pct": 99 } }),
        json!({ "overcommit": { "cpu_pct": 1601 } }),
        json!({ "overcommit": { "memory_pct": 49 } }),
        json!({ "overcommit": { "memory_pct": 151, "cpu_pct": 400 } }),
    ] {
        let got = set(&admin, bad.clone()).await;
        assert_error(&got, StatusCode::BAD_REQUEST, "invalid_overcommit");
        assert!(stored(&env).overcommit.is_none(), "{bad}");
    }
    let got = set(&admin, json!({ "overcommit": { "cpu_pct": 1700 } })).await;
    assert!(
        got.1["message"]
            .as_str()
            .unwrap()
            .contains("between 1.0 and 16.0"),
        "{}",
        got.1
    );

    // 처음에는 추천값(×4.0·×1.0)에 얹는다.
    let (status, got) = set(&admin, json!({ "overcommit": { "cpu_pct": 800 } })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(
        got["spec"]["overcommit"],
        json!({ "cpu_pct": 800, "memory_pct": 100 })
    );
    let (status, got) = set(&admin, json!({ "overcommit": {} })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["spec"]["overcommit"]["cpu_pct"], 800);
    // 0.9배(호스트 여유)는 확인 없이 받는다.
    let (status, got) = set(&admin, json!({ "overcommit": { "memory_pct": 90 } })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(stored(&env).overcommit.unwrap().memory_pct, 90);
    // 읽기
    let (_, got) = admin.get("/settings").await;
    assert_eq!(
        got["spec"]["overcommit"],
        json!({ "cpu_pct": 800, "memory_pct": 90 })
    );

    // 옛 동작으로 되돌리기
    let (status, got) = set(&admin, json!({ "overcommit": null })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert!(got["spec"].get("overcommit").is_none(), "{got}");
    assert!(stored(&env).overcommit.is_none());

    // 운영자는 바꾸지 못한다.
    let operator = env.user("op", "operator").await;
    let got = set(&operator, json!({ "overcommit": { "cpu_pct": 400 } })).await;
    assert_error(&got, StatusCode::FORBIDDEN, "forbidden");
}

/// 메모리 ×1.0 초과는 확인이 있어야 하고(409 `memory_risk_unacknowledged`), 확인하면 누가·언제·몇 %가 남는다. 확인한 %
/// 안에서는 다시 묻지 않고, 더 올리면 다시 확인해야 하며, 모두 ×1.0 이하가 되면 확인이 지워진다. 감사·설정 이력에 남는다.
#[tokio::test]
async fn memory_overcommit_needs_an_acknowledgement_that_is_recorded() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let got = set(&admin, json!({ "overcommit": { "memory_pct": 130 } })).await;
    assert_error(&got, StatusCode::CONFLICT, "memory_risk_unacknowledged");
    assert!(
        got.1["message"].as_str().unwrap().contains("×1.3"),
        "{}",
        got.1
    );
    assert!(stored(&env).overcommit.is_none());

    let (status, got) = set(
        &admin,
        json!({ "overcommit": { "memory_pct": 130 }, "acknowledge_memory_risk": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let ack = &got["spec"]["overcommit"]["memory_ack"];
    assert_eq!(ack["by"], "admin", "{got}");
    assert_eq!(ack["max_pct"], 130);
    assert!(ack["at"].as_u64().unwrap() > 1_700_000_000);

    // 확인한 % 안에서는 다시 묻지 않는다(확인은 그대로).
    let (status, got) = set(&admin, json!({ "overcommit": { "memory_pct": 120 } })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["spec"]["overcommit"]["memory_ack"]["max_pct"], 130);
    // 노드 덮어쓰기로 더 올리면 다시 확인해야 한다.
    let got = set(
        &admin,
        json!({ "overcommit": { "nodes": { env.node.to_string(): { "memory_pct": 150 } } } }),
    )
    .await;
    assert_error(&got, StatusCode::CONFLICT, "memory_risk_unacknowledged");
    let (status, got) = set(
        &admin,
        json!({ "overcommit": { "nodes": { env.node.to_string(): { "memory_pct": 150 } } },
                "acknowledge_memory_risk": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["spec"]["overcommit"]["memory_ack"]["max_pct"], 150);
    // 모두 ×1.0 이하면 확인을 지운다.
    let (status, got) = set(
        &admin,
        json!({ "overcommit": { "memory_pct": 100, "nodes": { env.node.to_string(): null } } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(
        got["spec"]["overcommit"],
        json!({ "cpu_pct": 400, "memory_pct": 100 })
    );

    // 감사: 바꾼 값과 확인한 사람(감사 줄은 응답 뒤에 쓰일 수 있다 — 마지막 줄이 보일 때까지 기다린다)
    let mut text = String::new();
    for _ in 0..100 {
        let (_, audit) = admin.get("/audit?limit=100").await;
        text = audit.to_string();
        if text.contains("settings overcommit cpu ×4.0 memory ×1.0 nodes=0") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        text.contains("memory overcommit ×1.5 acknowledged by admin"),
        "{text}"
    );
    assert!(
        text.contains("settings overcommit cpu ×4.0 memory ×1.0 nodes=0"),
        "{text}"
    );
    // 설정 이력에 확인이 담긴 판이 남는다.
    let (status, history) = admin.get("/history/settings/cluster").await;
    assert_eq!(status, StatusCode::OK, "{history}");
    assert!(history.to_string().contains("memory_ack"), "{history}");

    // 확인만 따로 보내면 400(바꿀 것이 없음)
    let got = set(&admin, json!({ "acknowledge_memory_risk": true })).await;
    assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
}

/// 리뷰 I5: 선언형 적용과 이력 되돌리기는 메모리를 지금 확인한 %보다 올릴 때 명시 확인(문서 주석
/// `orbivisor.io/acknowledge-memory-risk: "true"`, 되돌리기 요청 `acknowledge_memory_risk: true`)이 있어야 한다 — 없으면 그
/// 단계가 막히고(매니페스트의 `memory_ack`은 확인이 아니다), 있으면 적용하는 주체의 확인으로 적고 요청·단계 감사 줄에 남긴다.
/// 리뷰 M9: 확인이 덮는 바꿈은 확인을 다시 보내도 누가·언제를 덮어쓰지 않는다.
#[tokio::test]
async fn declarative_apply_and_history_restore_need_an_explicit_memory_acknowledgement() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let settings_doc = |memory: u32, ack: bool, extra: Value| {
        let mut d = json!({
            "apiVersion": "orbivisor.io/v1", "kind": "Settings", "metadata": { "name": "cluster" },
            "spec": { "overcommit": { "cpu_pct": 400, "memory_pct": memory } }
        });
        if ack {
            d["metadata"]["annotations"] =
                json!({ "orbivisor.io/acknowledge-memory-risk": "true" });
        }
        if let Value::Object(o) = extra {
            d["spec"]["overcommit"].as_object_mut().unwrap().extend(o);
        }
        json!({ "documents": [d] })
    };
    // 매니페스트가 memory_ack을 적어도 확인이 아니다: 막힘
    let (status, plan) = admin
        .post(
            "/apply",
            settings_doc(
                120,
                false,
                json!({ "memory_ack": { "by": "mallory", "at": 1, "max_pct": 150 } }),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{plan}");
    assert_eq!(plan["code"], "plan_blocked", "{plan}");
    assert!(
        plan.to_string().contains("memory_risk_unacknowledged"),
        "{plan}"
    );
    assert!(stored(&env).overcommit.is_none());

    // 주석으로 확인하면 적용하는 주체(admin)의 확인으로 적고 감사 줄에 남긴다.
    let (status, started) = admin
        .post("/apply", settings_doc(120, true, json!({})))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let task = admin.wait_task(&started["task"]).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let ack = stored(&env).overcommit.unwrap().memory_ack.unwrap();
    assert_eq!((ack.by.as_str(), ack.max_pct), ("admin", 120));
    // 확인이 덮는 바꿈(CPU만)은 확인을 다시 보내도 그대로다(M9).
    let (status, got) = set(
        &admin,
        json!({ "overcommit": { "cpu_pct": 800 }, "acknowledge_memory_risk": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(
        stored(&env).overcommit.unwrap().memory_ack,
        Some(ack.clone())
    );
    let (status, history) = admin.get("/history/settings/cluster").await;
    assert_eq!(status, StatusCode::OK, "{history}");
    let at_120 = history["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["revision"].as_u64().unwrap())
        .max()
        .unwrap();
    // ×1.0으로 내리면 확인이 지워진다.
    let (status, got) = set(&admin, json!({ "overcommit": { "memory_pct": 100 } })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert!(stored(&env).overcommit.unwrap().memory_ack.is_none());

    // 이력에서 ×1.2로 되돌리기: 확인 없으면 막힘(그때의 memory_ack이 있어도), 있으면 적용·감사
    let body = json!({ "revision": at_120 });
    let (status, plan) = admin.post("/history/settings/cluster/restore", body).await;
    assert_eq!(status, StatusCode::CONFLICT, "{plan}");
    assert!(
        plan.to_string().contains("memory_risk_unacknowledged"),
        "{plan}"
    );
    let (status, started) = admin
        .post(
            "/history/settings/cluster/restore",
            json!({ "revision": at_120, "acknowledge_memory_risk": true }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let task = admin.wait_task(&started["task"]).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let o = stored(&env).overcommit.unwrap();
    assert_eq!(o.memory_pct, 120);
    assert_eq!(o.memory_ack.unwrap().max_pct, 120);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let (_, audit) = admin.get("/audit?limit=200").await;
        let text = audit.to_string();
        let restore = text.contains("history restore settings cluster") && text.contains(&format!(
            "history restore settings cluster -> r{at_120}; memory overcommit ×1.2 acknowledged by admin"
        ));
        let apply = text.contains("apply (1 create, 0 update, 0 delete, plan")
            && text.contains("); memory overcommit ×1.2 acknowledged by admin");
        let step = text.contains("apply create Settings cluster (plan")
            && text.contains("apply update Settings cluster (plan");
        if restore && apply && step {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{text}");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// 노드 덮어쓰기: 준 노드·칸만 바꾸고 `null`로 지운다. 없는 노드·위트니스는 400, 한도가 꺼진 채 덮어쓰기만 주면 400,
/// 노드를 지우면 그 덮어쓰기도 지운다.
#[tokio::test]
async fn node_overrides_merge_and_follow_node_removal() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let node2 = add_node(&env, "node2", |_| {}).await;
    let witness = add_node(&env, "w", |n| n.spec.witness = true).await;
    let me = env.node.to_string();

    // 한도가 꺼져 있으면 덮어쓰기만으로 켜지 않는다.
    let got = set(
        &admin,
        json!({ "overcommit": { "nodes": { me.clone(): { "cpu_pct": 800 } } } }),
    )
    .await;
    assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
    assert!(
        got.1["message"].as_str().unwrap().contains("off"),
        "{}",
        got.1
    );

    let (status, got) = set(
        &admin,
        json!({ "overcommit": { "cpu_pct": 400, "nodes": {
            me.clone(): { "cpu_pct": 800 }, node2.to_string(): { "memory_pct": 90 } } } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(
        got["spec"]["overcommit"]["nodes"][&me],
        json!({ "cpu_pct": 800 })
    );
    // 한 노드의 한 칸만: 다른 노드·칸은 그대로
    let (_, got) = set(
        &admin,
        json!({ "overcommit": { "nodes": { me.clone(): { "memory_pct": 80 } } } }),
    )
    .await;
    assert_eq!(
        got["spec"]["overcommit"]["nodes"][&me],
        json!({ "cpu_pct": 800, "memory_pct": 80 })
    );
    assert_eq!(
        got["spec"]["overcommit"]["nodes"][node2.to_string()],
        json!({ "memory_pct": 90 })
    );
    // 칸을 null로 지우고, 모두 비면 항목이 없어진다.
    let (_, got) = set(
        &admin,
        json!({ "overcommit": { "nodes": { me.clone(): { "cpu_pct": null, "memory_pct": null } } } }),
    )
    .await;
    assert!(
        got["spec"]["overcommit"]["nodes"].get(&me).is_none(),
        "{got}"
    );

    for (id, why) in [(witness, "witness"), (Uuid::new_v4(), "not found")] {
        let got = set(
            &admin,
            json!({ "overcommit": { "nodes": { id.to_string(): { "cpu_pct": 200 } } } }),
        )
        .await;
        assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
        assert!(
            got.1["message"].as_str().unwrap().contains(why),
            "{}",
            got.1
        );
    }
    let got = set(
        &admin,
        json!({ "overcommit": { "nodes": { me.clone(): { "cpu_pct": 50 } } } }),
    )
    .await;
    assert_error(&got, StatusCode::BAD_REQUEST, "invalid_overcommit");

    // 노드를 지우면 덮어쓰기도 지운다(오프라인 노드만 지운다).
    let mut node = env.cluster.get::<NodeSpec>(node2).unwrap().unwrap();
    node.status.online = false;
    env.cluster
        .update_status::<NodeSpec>(node2, &node.status)
        .await
        .unwrap();
    let (status, body) = admin.delete(&format!("/nodes/{node2}")).await;
    assert!(status.is_success(), "{body}");
    assert!(stored(&env).overcommit.unwrap().nodes.is_empty());
}

/// 기능 `overcommit`을 모르는 노드가 있으면 쓰기는 검증보다 먼저 409 `cluster_upgrading`, 지우기(`null`)도 같다.
#[tokio::test]
async fn overcommit_waits_for_every_node_to_know_it() {
    let env = Env::start().await;
    let admin = env.admin().await;
    add_node(&env, "old", |n| {
        n.status.features.retain(|f| f != OVERCOMMIT)
    })
    .await;
    for body in [
        json!({ "overcommit": { "cpu_pct": 400 } }),
        json!({ "overcommit": { "cpu_pct": 5 } }),
        json!({ "overcommit": null }),
    ] {
        let got = set(&admin, body).await;
        assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    }
    assert!(stored(&env).overcommit.is_none());
    // 다른 칸은 그대로 받는다.
    let (status, got) = set(&admin, json!({ "voters": 3 })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
}

// -------------------------------------------------------------------------------------------------------------
// 86-2: 한도를 지키는 곳
// -------------------------------------------------------------------------------------------------------------

/// `cores` vCPU·`memory_mib`의 VM 만들기 요청(켜짐/꺼짐, 노드)
fn vm(name: &str, cores: u32, memory_mib: u32, running: bool, node: Option<Uuid>) -> Value {
    let mut req = vm_request(name);
    req["spec"]["cpu"]["cores"] = json!(cores);
    req["spec"]["memory_mib"] = json!(memory_mib);
    if running {
        req["spec"]["power"] = json!("running");
    }
    if let Some(node) = node {
        req["spec"]["node"] = json!(node);
    }
    req
}

/// 호스트 예약 메모리 없음(계획 147 — 이 파일은 비율 셈만 본다; 예약은 tests/numa.rs와 단위 시험)
fn no_reserve() -> Option<HostResources> {
    Some(HostResources {
        reserved_memory_mib: Some(0),
        ..Default::default()
    })
}

/// 두 노드(이 노드와 `node2`, 4 스레드·8 GiB씩, 호스트 예약 없음)에 CPU ×1.0·메모리 ×1.0 한도: 할당 가능 4 vCPU·8192 MiB씩
async fn two_nodes_at_one(env: &mut Env) -> (Client, Uuid) {
    fake_storage(env).await;
    let admin = env.admin().await;
    let me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    let mut spec = me.spec.clone();
    spec.host_resources = no_reserve();
    env.cluster
        .update_spec(env.node, Some(me.revision), me.labels.clone(), &spec)
        .await
        .unwrap();
    let node2 = add_node(env, "node2", |n| n.spec.host_resources = no_reserve()).await;
    let (status, got) = set(
        &admin,
        json!({ "overcommit": { "cpu_pct": 100, "memory_pct": 100 } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    (admin, node2)
}

fn node_of(env: &Env, vm: &str) -> Option<Uuid> {
    env.cluster
        .get_by_name::<VmSpec>(vm)
        .unwrap()
        .unwrap()
        .spec
        .node
}

/// 만들기(켜진 채)와 켜기: 한도가 남은 노드로 가고, 어디에도 없으면 409 `no_node`에 노드마다 한도 글.
#[tokio::test]
async fn creates_and_starts_go_where_the_limit_leaves_room() {
    let mut env = Env::start().await;
    let (admin, node2) = two_nodes_at_one(&mut env).await;
    let (status, body) = admin.post("/vms", vm("a", 4, 512, true, None)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let first = node_of(&env, "a").unwrap();
    let (status, body) = admin.post("/vms", vm("b", 4, 512, true, None)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let second = node_of(&env, "b").unwrap();
    assert_ne!(first, second);
    assert!([env.node, node2].contains(&second));

    // 셋째는 어디에도 들지 않는다.
    let got = admin.post("/vms", vm("c", 1, 512, true, None)).await;
    assert_error(&got, StatusCode::CONFLICT, "no_node");
    let msg = got.1["message"].as_str().unwrap();
    assert!(
        msg.contains(
            r#"node "node2" has 0 of 4 allocatable vCPUs left (4 used; 4 shared threads × 1.0); the VM needs 1 vCPUs"#
        ),
        "{msg}"
    );
    assert!(got.1["details"]["nodes"]["node2"].is_string(), "{}", got.1);

    // 꺼진 채 만들기는 받고, 켜기가 막힌다.
    let (status, body) = admin.post("/vms", vm("d", 1, 512, false, None)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let got = admin.post("/vms/d/actions/start", json!({})).await;
    assert_error(&got, StatusCode::CONFLICT, "no_node");

    // 메모리도: CPU를 넉넉히 두고 메모리만 꽉 차게
    let (status, got) = set(&admin, json!({ "overcommit": { "cpu_pct": 1600 } })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let got = admin.post("/vms", vm("big", 1, 8000, true, None)).await;
    assert_error(&got, StatusCode::CONFLICT, "no_node");
    assert!(
        got.1["message"]
            .as_str()
            .unwrap()
            .contains("allocatable memory left"),
        "{}",
        got.1
    );
    let (status, body) = admin.post("/vms", vm("fits", 1, 7680, true, None)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // 한도를 끄면 옛 동작(넘쳐도 놓음)
    let (status, got) = set(&admin, json!({ "overcommit": null })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let (status, body) = admin.post("/vms", vm("e", 4, 8000, true, None)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// 노드를 고정한 꺼진 VM: 고정 노드에 자리가 없으면 다른 노드로 켜고, 아무 데도 없으면 409 `overcommit_cpu`.
#[tokio::test]
async fn pinned_starts_move_or_refuse_with_the_overcommit_code() {
    let mut env = Env::start().await;
    let (admin, node2) = two_nodes_at_one(&mut env).await;
    let (status, body) = admin
        .post("/vms", vm("full", 4, 512, true, Some(env.node)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = admin
        .post("/vms", vm("pinned", 2, 512, false, Some(env.node)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, task) = admin.post("/vms/pinned/actions/start", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    assert_eq!(node_of(&env, "pinned"), Some(node2));
    // 이제 둘 다 찼다(node2: 2 + 2).
    let (status, body) = admin
        .post("/vms", vm("other", 2, 512, true, Some(node2)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = admin
        .post("/vms", vm("late", 1, 512, false, Some(env.node)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let got = admin.post("/vms/late/actions/start", json!({})).await;
    assert_error(&got, StatusCode::CONFLICT, "overcommit_cpu");
    assert!(
        got.1["message"]
            .as_str()
            .unwrap()
            .contains("allocatable vCPUs left"),
        "{}",
        got.1
    );
}

/// 라이브 마이그레이션: 대상의 한도를 넘으면 409 `overcommit_cpu`·`overcommit_memory`(사람 말 까닭).
#[tokio::test]
async fn migrations_into_a_full_node_are_refused() {
    let mut env = Env::start().await;
    let (admin, node2) = two_nodes_at_one(&mut env).await;
    let (status, body) = admin
        .post("/vms", vm("web", 2, 1024, false, Some(env.node)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let (status, body) = admin
        .post("/vms", vm("there", 3, 1024, true, Some(node2)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let got = admin
        .post("/vms/web/migrate", json!({ "node": "node2" }))
        .await;
    assert_error(&got, StatusCode::CONFLICT, "overcommit_cpu");
    assert!(
        got.1["message"]
            .as_str()
            .unwrap()
            .contains(r#"node "node2" has 1 of 4 allocatable vCPUs left (3 used; 4 shared threads × 1.0); the VM needs 2 vCPUs"#),
        "{}",
        got.1
    );
    // 메모리: CPU를 넉넉히, node2의 메모리를 거의 채운다.
    let (status, got) = set(&admin, json!({ "overcommit": { "cpu_pct": 1600 } })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let (status, body) = admin
        .post("/vms", vm("hog", 1, 7168, true, Some(node2)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let got = admin
        .post("/vms/web/migrate", json!({ "node": "node2" }))
        .await;
    assert_error(&got, StatusCode::CONFLICT, "overcommit_memory");
    assert!(
        got.1["message"]
            .as_str()
            .unwrap()
            .contains("allocatable memory left"),
        "{}",
        got.1
    );
}

/// `/vm-checks`: 꺼진 채 만들 VM이 지금 어느 노드에도 한도 안에 들지 않으면 경고 `overcommit`(가장 여유 있는 노드)
#[tokio::test]
async fn vm_checks_warn_when_no_node_has_room_within_the_limits() {
    let mut env = Env::start().await;
    let (admin, _node2) = two_nodes_at_one(&mut env).await;
    let (status, check) = admin
        .post(
            "/vm-checks",
            json!({ "name": "new", "spec": vm("new", 8, 512, false, None)["spec"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{check}");
    assert_eq!(check["ok"], true, "{check}");
    let warn = check["problems"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["code"] == "overcommit")
        .unwrap_or_else(|| panic!("{check}"));
    assert_eq!(warn["level"], "warn");
    assert_eq!(warn["at"], "placement");
    assert!(
        warn["message"]
            .as_str()
            .unwrap()
            .contains("most room: node"),
        "{warn}"
    );
    // 화면이 제 말로 옮길 값
    assert_eq!(warn["params"]["need_vcpus"], "8", "{warn}");
    assert_eq!(warn["params"]["need_mib"], "512", "{warn}");
    for key in ["node", "left_vcpus", "vcpus", "left_mib", "total_mib"] {
        assert!(warn["params"][key].is_string(), "{key}: {warn}");
    }
    // 들면 경고가 없다.
    let (_, check) = admin
        .post(
            "/vm-checks",
            json!({ "name": "new", "spec": vm("new", 2, 512, false, None)["spec"] }),
        )
        .await;
    assert!(!check.to_string().contains("\"overcommit\""), "{check}");
    assert!(check["start_node"].is_string(), "{check}");
}

/// 실행 중 vCPU·메모리 늘리기(핫플러그): 도는 노드의 한도를 넘으면 409 `overcommit_cpu`·`overcommit_memory`, 들면 받는다.
#[tokio::test]
async fn hotplug_growth_stays_within_the_limits() {
    let mut env = Env::start().await;
    let (admin, _node2) = two_nodes_at_one(&mut env).await;
    let mut node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    node.status.hotplug = Some(orbivisor_types::node::NodeHotplug {
        cpu: true,
        memory: true,
        memory_prealloc: true,
    });
    env.cluster
        .update_status::<NodeSpec>(env.node, &node.status)
        .await
        .unwrap();
    let mut req = vm("web", 2, 1024, false, Some(env.node));
    req["spec"]["cpu"]["max_vcpus"] = json!(8);
    req["spec"]["max_memory_mib"] = json!(8192);
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let (status, body) = admin
        .post("/vms", vm("other", 1, 5120, true, Some(env.node)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let put = |cores: u32, memory: u32| {
        let admin = &admin;
        async move {
            let (_, current) = admin.get("/vms/web").await;
            let mut spec = current["spec"].clone();
            spec["cpu"]["cores"] = json!(cores);
            spec["memory_mib"] = json!(memory);
            admin
                .put(
                    "/vms/web",
                    json!({ "spec": spec }),
                    current["revision"].as_u64(),
                )
                .await
        }
    };
    // 4 스레드 × 1.0 = 4 vCPU: other 1 + web 4 = 5
    let got = put(4, 1024).await;
    assert_error(&got, StatusCode::CONFLICT, "overcommit_cpu");
    // 8192 × 1.0: other 5120 + web 4096 = 9216
    let got = put(2, 4096).await;
    assert_error(&got, StatusCode::CONFLICT, "overcommit_memory");
    assert!(
        got.1["message"]
            .as_str()
            .unwrap()
            .contains("the VM needs 4096 MiB"),
        "{}",
        got.1
    );
    // 들면 받는다.
    let (status, body) = put(3, 3072).await;
    assert!(status.is_success(), "{body}");
}

/// 리뷰 I2: 도는 VM의 스펙을 늘려 다음 껐다 켜기에 적용되는 바뀜(핫플러그 없는 노드)도 그 노드의 한도 안이어야 한다(409
/// `overcommit_*`). 켜진 채 노드를 주는 만들기도 같다. 한도를 끈 동안 받아 둔 큰 크기는 껐다 켜기가 거절한다(끄기 전에).
#[tokio::test]
async fn growing_a_running_vm_for_the_next_restart_stays_within_the_limits() {
    let mut env = Env::start().await;
    let (admin, _node2) = two_nodes_at_one(&mut env).await;
    let (status, body) = admin
        .post("/vms", vm("web", 2, 1024, false, Some(env.node)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let (status, body) = admin
        .post("/vms", vm("other", 1, 512, true, Some(env.node)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // 켜진 채 꽉 찬 노드를 주는 만들기
    let got = admin
        .post("/vms", vm("pinned", 2, 512, true, Some(env.node)))
        .await;
    assert_error(&got, StatusCode::CONFLICT, "overcommit_cpu");

    // 앞 고치기의 핫플러그 Task(다음 켜기에 적용할 것을 기록)가 끝날 때까지 다시 보낸다.
    // 그 Task가 읽기와 쓰기 사이에 상태를 써 판이 바뀌면(revision_mismatch) 다시 읽어 보낸다.
    let put = |cores: u32, memory: u32| {
        let admin = &admin;
        async move {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                let (_, current) = admin.get("/vms/web").await;
                let mut spec = current["spec"].clone();
                spec["cpu"]["cores"] = json!(cores);
                spec["memory_mib"] = json!(memory);
                let got = admin
                    .put(
                        "/vms/web",
                        json!({ "spec": spec }),
                        current["revision"].as_u64(),
                    )
                    .await;
                let again = got.1["code"] == "vm_busy" || got.1["code"] == "revision_mismatch";
                if !again || std::time::Instant::now() > deadline {
                    return got;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        }
    };
    // 이 노드는 핫플러그를 알리지 않는다: 바뀜은 다음 껐다 켜기에 적용된다. 4 vCPU: other 1 + web 4 = 5
    let got = put(4, 1024).await;
    assert_error(&got, StatusCode::CONFLICT, "overcommit_cpu");
    assert!(
        got.1["message"]
            .as_str()
            .unwrap()
            .contains("the VM needs 4 vCPUs"),
        "{}",
        got.1
    );
    let got = put(2, 8000).await;
    assert_error(&got, StatusCode::CONFLICT, "overcommit_memory");
    let (status, body) = put(3, 1024).await;
    assert!(status.is_success(), "{body}");
    // 줄이기·늘리지 않는 고치기는 늘 받는다.
    let (status, body) = put(2, 1024).await;
    assert!(status.is_success(), "{body}");

    // 한도를 끈 동안 받아 둔 4 vCPU는 한도를 다시 켠 뒤 껐다 켜기가 거절한다.
    let (status, got) = set(&admin, json!({ "overcommit": null })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let (status, body) = put(4, 1024).await;
    assert!(status.is_success(), "{body}");
    let (status, got) = set(
        &admin,
        json!({ "overcommit": { "cpu_pct": 100, "memory_pct": 100 } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let got = admin.post("/vms/web/actions/reboot", json!({})).await;
    assert_error(&got, StatusCode::CONFLICT, "overcommit_cpu");
    // 자리가 나면 껐다 켠다.
    let (status, body) = admin.post("/vms/other/actions/stop", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let (status, body) = admin.post("/vms/web/actions/reboot", json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
}

/// 비우기: 받을 노드가 한도에만 막히면 그 VM은 남고 까닭(가장 여유 있는 노드)이 Task에 남는다.
#[tokio::test]
async fn drains_leave_vms_that_no_node_has_room_for() {
    let mut env = Env::start().await;
    let (admin, node2) = two_nodes_at_one(&mut env).await;
    let (status, body) = admin
        .post("/vms", vm("web", 2, 512, false, Some(env.node)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let task = admin.act("web", "start").await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let (status, body) = admin
        .post("/vms", vm("there", 3, 512, true, Some(node2)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, task) = admin.post("/nodes/node1/drain", Value::Null).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "failed", "{task}");
    assert_eq!(
        task["status"]["error"],
        r#"1 VM(s) were not moved: web (no node has room for VM "web" within the overcommit limits (it needs 2 vCPUs and 512 MiB); most room: node "node2" with 1 of 4 vCPUs and 7680 of 8192 MiB left)"#
    );
    assert_eq!(node_of(&env, "web"), Some(env.node));
}

// -------------------------------------------------------------------------------------------------------------
// 86-3: 용량 보기·미리 보기·새 클러스터 기본값
// -------------------------------------------------------------------------------------------------------------

/// `GET /capacity`의 `limits`: 노드마다 할당 가능(물리 × 비율)·출처(클러스터·노드 덮어쓰기)·켜기로 된 VM의 몫·만든 모든 VM의
/// 몫·넘침(비율을 낮춰도 도는 VM은 그대로), 온라인 노드의 합. 한도가 없으면 칸이 없고 권유 표지가 서며, 기능을 모르는
/// 노드가 섞이면 권유도 없다.
#[tokio::test]
async fn capacity_shows_limits_overrides_and_overflow() {
    let mut env = Env::start().await;
    let (admin, node2) = two_nodes_at_one(&mut env).await;
    let viewer = env.user("vera", "viewer").await;
    let (status, body) = admin
        .post("/vms", vm("a", 4, 6000, true, Some(env.node)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = admin
        .post("/vms", vm("d", 2, 512, false, Some(node2)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (status, cap) = viewer.get("/capacity").await;
    assert_eq!(status, StatusCode::OK, "{cap}");
    assert!(cap.get("overcommit_suggested").is_none(), "{cap}");
    let row = |cap: &Value, name: &str| {
        cap["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["node"] == name)
            .unwrap()["limits"]
            .clone()
    };
    let one = row(&cap, "node1");
    assert_eq!(
        one,
        json!({
            "cpu_pct": 100, "memory_pct": 100, "source": "cluster", "shared_threads": 4,
            "normal_memory_mib": 8192, "host_reserve_mib": 0, "vcpus_allocatable": 4,
            "memory_allocatable_mib": 8192,
            "vcpus_committed": 4, "memory_committed_mib": 6000, "vcpus_defined": 4,
            "memory_defined_mib": 6000, "over_cpu": false, "over_memory": false
        })
    );
    let two = row(&cap, "node2");
    assert_eq!(
        (two["vcpus_committed"].clone(), two["vcpus_defined"].clone()),
        (json!(0), json!(2))
    );
    assert_eq!(cap["totals"]["limits"]["vcpus_allocatable"], 8, "{cap}");
    assert_eq!(cap["totals"]["limits"]["over_nodes"], 0, "{cap}");

    // 메모리를 ×0.5로 낮추고 node2만 CPU ×2.0: 도는 VM은 그대로, node1은 넘침
    let (status, got) = set(
        &admin,
        json!({ "overcommit": { "memory_pct": 50, "nodes": { node2.to_string(): { "cpu_pct": 200 } } } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let (_, cap) = viewer.get("/capacity").await;
    let one = row(&cap, "node1");
    assert_eq!(one["memory_allocatable_mib"], 4096);
    assert_eq!(
        (one["over_memory"].clone(), one["over_cpu"].clone()),
        (json!(true), json!(false))
    );
    let two = row(&cap, "node2");
    assert_eq!(
        (two["source"].clone(), two["vcpus_allocatable"].clone()),
        (json!("node"), json!(8))
    );
    assert_eq!(cap["totals"]["limits"]["over_nodes"], 1, "{cap}");
    assert_eq!(cap["totals"]["limits"]["vcpus_allocatable"], 12, "{cap}");
    assert_eq!(node_of(&env, "a"), Some(env.node));

    // 옛 동작: 칸이 없고 권유가 선다.
    let (status, got) = set(&admin, json!({ "overcommit": null })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let (_, cap) = viewer.get("/capacity").await;
    assert!(cap["nodes"][0].get("limits").is_none(), "{cap}");
    assert!(cap["totals"].get("limits").is_none(), "{cap}");
    assert_eq!(cap["overcommit_suggested"], true, "{cap}");
    // 기능을 모르는 노드(꺼진 것도)가 있으면 권유하지 않는다(설정을 쓸 수 없다).
    add_node(&env, "old", |n| {
        n.status.online = false;
        n.status.features.retain(|f| f != OVERCOMMIT)
    })
    .await;
    let (_, cap) = viewer.get("/capacity").await;
    assert!(cap.get("overcommit_suggested").is_none(), "{cap}");
}

/// `POST /overcommit/preview`: 읽기 전용(리비전 그대로, viewer도 됨), 노드마다 지금 → 제안, 바로 넘치는 노드, 더는 켜지
/// 못하는 꺼진 VM. 범위는 400 `invalid_overcommit`, 기능을 모르는 노드가 있으면 409 `cluster_upgrading`.
#[tokio::test]
async fn preview_changes_nothing_and_names_what_would_change() {
    let mut env = Env::start().await;
    let (admin, node2) = two_nodes_at_one(&mut env).await;
    let viewer = env.user("vera", "viewer").await;
    let (status, body) = admin
        .post("/vms", vm("a", 2, 6000, true, Some(env.node)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = admin
        .post("/vms", vm("db", 1, 5000, false, Some(node2)))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let before = env.cluster.revision();
    let settings_before = stored(&env);

    let (status, p) = viewer
        .post("/overcommit/preview", json!({ "memory_pct": 50 }))
        .await;
    assert_eq!(status, StatusCode::OK, "{p}");
    assert_eq!(env.cluster.revision(), before);
    assert_eq!(stored(&env), settings_before);
    assert_eq!(p["settings"], json!({ "cpu_pct": 100, "memory_pct": 50 }));
    let one = &p["nodes"][0];
    assert_eq!(one["node"], "node1");
    assert_eq!(one["before"]["memory_allocatable_mib"], 8192);
    assert_eq!(one["after"]["memory_allocatable_mib"], 4096);
    assert_eq!(p["over"], json!(["node1"]));
    assert_eq!(p["totals_before"]["memory_allocatable_mib"], 16384);
    assert_eq!(p["totals_after"]["memory_allocatable_mib"], 8192);
    let blocked = p["blocked_vms"].as_array().unwrap();
    assert_eq!(blocked.len(), 1, "{p}");
    assert_eq!(blocked[0]["name"], "db");
    assert!(
        blocked[0]["reason"]
            .as_str()
            .unwrap()
            .contains("within the overcommit limits"),
        "{p}"
    );
    // 노드 하나의 덮어쓰기만 미리 본다(웹 노드 대화상자).
    let (status, p) = viewer
        .post(
            "/overcommit/preview",
            json!({ "nodes": { node2.to_string(): { "cpu_pct": 800 } } }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{p}");
    assert_eq!(p["nodes"][1]["after"]["vcpus_allocatable"], 32);
    assert_eq!(p["nodes"][1]["after"]["source"], "node");
    assert_eq!(p["over"], json!([]));

    let got = viewer
        .post("/overcommit/preview", json!({ "cpu_pct": 50 }))
        .await;
    assert_error(&got, StatusCode::BAD_REQUEST, "invalid_overcommit");
    let got = viewer
        .post("/overcommit/preview", json!({ "cpu": 4 }))
        .await;
    assert_eq!(got.0, StatusCode::BAD_REQUEST, "{}", got.1);
    add_node(&env, "old", |n| {
        n.status.features.retain(|f| f != OVERCOMMIT)
    })
    .await;
    let got = viewer.post("/overcommit/preview", json!({})).await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    assert_eq!(env.cluster.revision(), before + 1);
}

/// 리뷰 시험 빈칸: 설정을 바꾸는 것은 루트 `cluster.admin`뿐 — viewer와 범위를 좁힌 토큰(관리자가 만든 것이라도)의 PATCH는
/// 403이고 아무것도 바뀌지 않는다.
#[tokio::test]
async fn only_cluster_admins_change_the_overcommit_settings() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let viewer = env.user("vera", "viewer").await;
    let body = json!({ "overcommit": { "cpu_pct": 800, "memory_pct": 100 } });
    let (status, got) = viewer.patch("/settings", body.clone(), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{got}");
    let (status, token) = admin
        .post(
            "/tokens",
            json!({ "name": "ci", "scope": {
                "privileges": ["cluster.read", "system.read"],
                "targets": [{ "type": "root" }],
            } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{token}");
    let ci = Client {
        base: admin.base.clone(),
        http: reqwest::Client::new(),
        token: Some(token["secret"].as_str().unwrap().to_string()),
    };
    let (status, got) = ci.patch("/settings", body.clone(), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{got}");
    let (status, got) = ci
        .patch(
            "/settings",
            json!({ "overcommit": { "memory_pct": 130 }, "acknowledge_memory_risk": true }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{got}");
    assert!(stored(&env).overcommit.is_none());
    // 읽기(미리 보기)는 된다.
    let (status, got) = ci.post("/overcommit/preview", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{got}");
}

/// 리뷰 시험 빈칸: 미리 보기의 "더는 켜지 못하는 꺼진 VM"은 폴더 하나만 보는 사람에게 그 폴더의 VM만 이름으로, 나머지는 수
/// (`hidden_vms`)로 보인다. 리뷰 M3: 지금 설정에 지운 노드의 덮어쓰기가 남아 있어도 400이 아니다.
#[tokio::test]
async fn preview_names_only_the_vms_a_folder_scoped_user_can_see() {
    let mut env = Env::start().await;
    let (admin, node2) = two_nodes_at_one(&mut env).await;
    let (status, got) = set(&admin, json!({ "overcommit": { "cpu_pct": 200 } })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    for (name, on) in [("busy1", env.node), ("busy2", node2)] {
        let (status, body) = admin.post("/vms", vm(name, 4, 512, true, Some(on))).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (_, mine) = admin
        .post("/folders", json!({ "name": "mine", "kind": "vm" }))
        .await;
    let (_, theirs) = admin
        .post("/folders", json!({ "name": "theirs", "kind": "vm" }))
        .await;
    for (name, folder) in [("a", &mine), ("b", &theirs)] {
        let mut req = vm(name, 2, 512, false, None);
        req["spec"]["folder"] = folder["id"].clone();
        let (status, body) = admin.post("/vms", req).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    // alice: 루트 읽기(cluster.read, 아래로 내리지 않음) + 폴더 mine의 operator
    let (status, user) = admin
        .post(
            "/users",
            json!({ "name": "alice", "password": "password-1", "role": "none" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{user}");
    let (status, role) = admin
        .post(
            "/access-roles",
            json!({ "name": "reader", "privileges": ["cluster.read"] }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{role}");
    for grant in [
        json!({ "principal": { "type": "user", "id": user["id"] },
                "role": { "type": "custom", "id": role["id"] },
                "target": { "type": "root" }, "propagate": false }),
        json!({ "principal": { "type": "user", "id": user["id"] },
                "role": { "type": "builtin", "role": "operator" },
                "target": { "type": "folder", "id": mine["id"] } }),
    ] {
        let (status, body) = admin.post("/grants", grant).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let alice = env.login("alice", "password-1").await;
    // 지운 노드의 덮어쓰기가 남은 설정(노드 지우기를 거치지 않고 남은 것)
    let mut settings = env
        .cluster
        .get_by_name::<SettingsSpec>(SETTINGS_NAME)
        .unwrap()
        .unwrap();
    settings.spec.overcommit.as_mut().unwrap().nodes.insert(
        Uuid::now_v7(),
        serde_json::from_value(json!({ "cpu_pct": 800 })).unwrap(),
    );
    env.cluster
        .update_spec(
            settings.id,
            Some(settings.revision),
            settings.labels.clone(),
            &settings.spec,
        )
        .await
        .unwrap();

    let body = json!({ "cpu_pct": 100 });
    let (status, all) = admin.post("/overcommit/preview", body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{all}");
    let names = |p: &Value| -> Vec<String> {
        p["blocked_vms"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["name"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(names(&all), ["a", "b"], "{all}");
    assert!(all.get("hidden_vms").is_none(), "{all}");
    let (status, got) = alice.post("/overcommit/preview", body).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(names(&got), ["a"], "{got}");
    assert_eq!(got["hidden_vms"], 1, "{got}");
    assert!(!got.to_string().contains("\"b\""), "{got}");
}

/// 새 클러스터 기본값(설계 §4.4, 리뷰 I4): 클러스터를 만드는 노드가 처음 설정에 추천값(×4.0·×1.0)과 표지를 한 번에
/// 쓴다. 그 뒤 사람이 끄면(`null`) 아무것도(정리 작업의 tick도) 되살리지 않는다 — 표지가 있고 설정이 없으면 "끈 것".
#[tokio::test]
async fn new_clusters_start_with_the_recommended_limits() {
    let env = Env::start().await;
    let admin = env.admin().await;
    assert!(
        orbivisor_api::install_new_cluster_overcommit(&env.cluster)
            .await
            .unwrap()
    );
    let settings = env
        .cluster
        .get_by_name::<SettingsSpec>(SETTINGS_NAME)
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::to_value(&settings.spec.overcommit).unwrap(),
        json!({ "cpu_pct": 400, "memory_pct": 100 })
    );
    assert!(settings.status.created_with_overcommit_defaults);
    // 새 클러스터는 감사 기록을 1년 남긴다(계획 151-3).
    assert_eq!(settings.spec.audit().retention_days, Some(365));
    // 한 번뿐: 이미 설정이 있으면 쓰지 않는다.
    assert!(
        !orbivisor_api::install_new_cluster_overcommit(&env.cluster)
            .await
            .unwrap()
    );
    let (_, cap) = admin.get("/capacity").await;
    assert!(cap["nodes"][0]["limits"].is_object(), "{cap}");

    // 사람이 끈 것은 정리 작업이 돌아도 그대로다.
    let (status, got) = set(&admin, json!({ "overcommit": null })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let janitor = janitor(&env);
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    janitor.shutdown().await;
    let settings = env
        .cluster
        .get_by_name::<SettingsSpec>(SETTINGS_NAME)
        .unwrap()
        .unwrap();
    assert!(settings.spec.overcommit.is_none());
    assert!(settings.status.created_with_overcommit_defaults);
}

fn janitor(env: &Env) -> orbivisor_api::ClusterJanitor {
    orbivisor_api::ClusterJanitor::spawn(
        env.state.clone(),
        orbivisor_api::ClusterJanitorConfig {
            tick: std::time::Duration::from_millis(50),
            ..orbivisor_api::ClusterJanitorConfig::default()
        },
    )
}

/// 업그레이드한 클러스터(이 판이 만들지 않음)는 VM이 하나도 없어도(DR 대기·템플릿만·비운 실험실) 기본값을 받지 않는다 —
/// 한도 없는 옛 동작 그대로이고 화면이 권한다.
#[tokio::test]
async fn upgraded_clusters_never_get_limits_even_without_vms() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let mut tpl = vm_request("golden");
    tpl["spec"]["template"] = json!(true);
    let (status, body) = admin.post("/vms", tpl).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let janitor = janitor(&env);
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    janitor.shutdown().await;
    let settings = stored(&env);
    assert!(settings.overcommit.is_none());
    let status = env
        .cluster
        .get_by_name::<SettingsSpec>(SETTINGS_NAME)
        .unwrap()
        .map(|s| s.status)
        .unwrap_or_default();
    assert!(!status.created_with_overcommit_defaults);
    let (_, cap) = admin.get("/capacity").await;
    assert_eq!(cap["overcommit_suggested"], true, "{cap}");
}
