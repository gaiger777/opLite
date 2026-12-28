//! 클러스터 업그레이드 API와 이동 입장 제어 설정(계획 118): 사전 점검(과반수 여유·업데이트·도는 업그레이드), 계획 미리 보기,
//! 만들기·일시정지·이어 가기·중단·다시 시도의 상태 바꾸기, 섞인 판의 409, 설정 `migration` 검증과 `GET /migrations`.
//! 노드 하나(투표 하나)의 클러스터라 실행기는 돌지 않는다 — 조율은 `orbivisord/tests/rolling.rs`가 본다.

mod common;

use common::Env;
use orbivisor_types::node::{CLUSTER_UPGRADE, NodeSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};

fn codes(plan: &Value, level: &str) -> Vec<String> {
    plan["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["level"] == level)
        .map(|c| c["code"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn precheck_and_plan() {
    let mut env = Env::start().await;
    env.stop_runner().await;
    let admin = env.admin().await;
    // 기본(apt): 투표 하나라 과반수 여유가 없고, 업데이트를 확인하지 않는 노드다.
    let (status, plan) = admin.get("/cluster-upgrades/check").await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["can_start"], false, "{plan}");
    let blocking = codes(&plan, "blocking");
    assert!(blocking.contains(&"quorum_margin".to_string()), "{plan}");
    assert!(blocking.contains(&"updates".to_string()), "{plan}");
    // 화면이 제 말로 옮길 값: 투표 노드 수
    let margin = plan["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["code"] == "quorum_margin")
        .unwrap();
    assert_eq!(margin["params"]["voters"], "1", "{plan}");
    // 꾸러미 단계를 건너뛰고 과반수 여유 없음을 받으면 시작할 수 있다.
    let (status, plan) = admin
        .post(
            "/cluster-upgrades/preview",
            json!({"packages": "skip", "allow_no_quorum_margin": true}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["can_start"], true, "{plan}");
    assert!(
        codes(&plan, "warning").contains(&"quorum_margin".to_string()),
        "{plan}"
    );
    let nodes = plan["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 1, "{plan}");
    assert_eq!(nodes[0]["name"], "node1");
    assert_eq!(nodes[0]["role"], "leader");
    assert!(nodes[0]["eta_secs"].as_u64().unwrap() > 0, "{plan}");
    assert_eq!(plan["limits"]["send"], 2, "{plan}");
    // 링크 속도를 모르는 노드는 어림했다고 알린다.
    assert_eq!(plan["assumed_links"], json!(["node1"]), "{plan}");
    // 모르는 칸은 400
    let (status, body) = admin
        .post("/cluster-upgrades/preview", json!({"packages": "yum"}))
        .await;
    assert!(status.is_client_error(), "{body}");
}

#[tokio::test]
async fn create_and_control() {
    let mut env = Env::start().await;
    env.stop_runner().await;
    let admin = env.admin().await;
    // 막는 점검이 있으면 409와 그 점검들
    let (status, body) = admin.post("/cluster-upgrades", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "upgrade_precheck_failed", "{body}");
    assert!(
        !body["details"]["checks"].as_array().unwrap().is_empty(),
        "{body}"
    );
    let opts = json!({"packages": "skip", "restart": "daemon", "allow_no_quorum_margin": true});
    let (status, up) = admin.post("/cluster-upgrades", opts.clone()).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{up}");
    assert_eq!(up["status"]["state"], "running", "{up}");
    assert_eq!(up["status"]["nodes"][0]["state"], "pending", "{up}");
    assert_eq!(up["spec"]["packages"], "skip");
    let name = up["name"].as_str().unwrap().to_string();
    assert!(name.starts_with("upgrade-"), "{name}");
    // 끝나지 않은 업그레이드는 하나뿐
    let (status, body) = admin.post("/cluster-upgrades", opts).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    // 그동안 노드 하나를 따로 올리지 못한다(Q-1754).
    let mut node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    node.status.updates = Some(Default::default());
    env.cluster
        .update_status::<NodeSpec>(env.node, &node.status)
        .await
        .unwrap();
    let (status, body) = admin.post("/nodes/node1/upgrade", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "upgrade_in_progress", "{body}");
    let (_, list) = admin.get("/cluster-upgrades").await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1, "{list}");
    // 멈춰 있지 않으면 다시 시도·건너뛰기는 409
    let (status, body) = admin
        .post(
            &format!("/cluster-upgrades/{name}/actions/retry"),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "upgrade_not_blocked", "{body}");
    // 일시정지 요청 → 이어 가기가 지운다
    let (status, body) = admin
        .post(
            &format!("/cluster-upgrades/{name}/actions/pause"),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"]["pause_requested"], true, "{body}");
    let (status, body) = admin
        .post(
            &format!("/cluster-upgrades/{name}/actions/resume"),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["status"].get("pause_requested").is_none(), "{body}");
    // 끝나지 않은 업그레이드는 지우지 못한다.
    let (status, body) = admin.delete(&format!("/cluster-upgrades/{name}")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    // 중단 요청
    let (status, body) = admin
        .post(
            &format!("/cluster-upgrades/{name}/actions/abort"),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"]["abort_requested"], true, "{body}");
    // 읽기 전용 사용자는 읽기만
    let viewer = env.user("viewer1", "viewer").await;
    let (status, _) = viewer.get(&format!("/cluster-upgrades/{name}")).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = viewer
        .post(
            &format!("/cluster-upgrades/{name}/actions/pause"),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn mixed_versions_refuse_upgrades_and_migration_settings() {
    let mut env = Env::start().await;
    env.stop_runner().await;
    env.without_feature(CLUSTER_UPGRADE).await;
    let admin = env.admin().await;
    let (status, body) = admin
        .post(
            "/cluster-upgrades",
            json!({"packages": "skip", "allow_no_quorum_margin": true}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading", "{body}");
    let (status, body) = admin
        .patch("/settings", json!({"migration": {"send": 3}}), None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading", "{body}");
}

#[tokio::test]
async fn migration_settings_and_view() {
    let mut env = Env::start().await;
    env.stop_runner().await;
    let admin = env.admin().await;
    let (status, view) = admin.get("/migrations").await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["limits"]["send"], 2, "{view}");
    assert_eq!(view["limits"]["pct"], 80, "{view}");
    assert_eq!(view["links"][0]["assumed"], true, "{view}");
    assert_eq!(view["links"][0]["link_mbps"], 1000, "{view}");
    assert_eq!(view["migrations"], json!([]), "{view}");
    for bad in [
        json!({"network": "10.0.0.0"}),
        json!({"send": 0}),
        json!({"bandwidth_pct": 5}),
        json!({"unknown": 1}),
    ] {
        let (status, body) = admin
            .patch("/settings", json!({"migration": bad}), None)
            .await;
        assert!(status.is_client_error(), "{bad}: {body}");
    }
    let (status, body) = admin
        .patch(
            "/settings",
            json!({"migration": {"network": "10.0.1.0/24", "link_mbps": 10000, "send": 3, "receive": 1, "bandwidth_pct": 50}}),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["migration"]["send"], 3, "{body}");
    let (_, view) = admin.get("/migrations").await;
    assert_eq!(view["limits"]["send"], 3, "{view}");
    assert_eq!(view["limits"]["receive"], 1, "{view}");
    assert_eq!(view["limits"]["pct"], 50, "{view}");
    assert_eq!(view["links"][0]["link_mbps"], 10000, "{view}");
    assert_eq!(view["links"][0]["assumed"], false, "{view}");
    // 10 Gb/s × 50% ÷ 3칸
    assert_eq!(
        view["links"][0]["slot_bps"],
        10_000u64 * 1_000_000 / 8 * 50 / 100 / 3,
        "{view}"
    );
    // 모두 기본이면 지운다.
    let (status, body) = admin
        .patch("/settings", json!({"migration": {}}), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["spec"].get("migration").is_none(), "{body}");
}
