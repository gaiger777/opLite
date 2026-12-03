//! 오버커밋률(계획 86): 설정(86-1 — 검증·메모리 위험 확인·감사·이력·섞인 판·노드 지우기)과 한도를 지키는 곳(86-2 — 만들기·
//! 켜기·고정 노드 켜기·마이그레이션·핫플러그·비우기·`/vm-checks`). 볼륨을 만들지 않거나 `FakeStorage`를 쓴다(CI `check` 잡에
//! qemu-img가 없다).

mod common;

use common::{Client, Env};
use orbivisor_types::node::{FEATURES, Node, NodeSpec, NodeStatus, OVERCOMMIT};
use orbivisor_types::resource::Resource;
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use orbivisor_types::vm::Arch;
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
            sdn: None,
            host_resources: None,
            address: "127.0.0.2:0".into(),
            maintenance: false,
            witness: false,
            roles: None,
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

    // 감사: 바꾼 값과 확인한 사람
    let (_, audit) = admin.get("/audit?limit=100").await;
    let text = audit.to_string();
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
