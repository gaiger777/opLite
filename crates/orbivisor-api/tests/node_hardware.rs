//! 노드 하드웨어(계획 82): `GET /nodes/{key}/hardware` — 노드 상태의 요약과 노드에 물은 지금 값

mod common;

use std::sync::Arc;

use async_trait::async_trait;
use common::Env;
use orbivisor_types::hardware::{
    Collected, ComponentKind, HardwareLive, Health, Reading, SourceKind, SourceLive, SourceState,
    SourceStatus, Unit, summarize,
};
use orbivisor_types::node::{Node, NodeSpec, NodeStatus};
use orbivisor_types::resource::Resource;
use reqwest::StatusCode;
use serde_json::json;

struct FakeHardware(HardwareLive);

#[async_trait]
impl orbivisor_peer::HardwareSource for FakeHardware {
    async fn live(&self) -> Result<HardwareLive, String> {
        Ok(self.0.clone())
    }
}

fn psu_failed() -> Vec<Reading> {
    vec![
        Reading::new(ComponentKind::Psu, "PSU2", SourceKind::Ipmi)
            .health(Health::Critical, Some("Power Supply AC lost".into())),
        Reading::new(ComponentKind::Temperature, "CPU1 Temp", SourceKind::Ipmi)
            .value(45.0, Unit::Celsius),
    ]
}

fn ipmi_ok() -> SourceState {
    SourceState {
        kind: SourceKind::Ipmi,
        state: SourceStatus::Ok,
        error: None,
    }
}

#[tokio::test]
async fn node_hardware_shows_the_summary_and_the_live_values() {
    let live = HardwareLive {
        at: 1,
        sources: vec![SourceLive {
            state: ipmi_ok(),
            read_at: Some(1),
        }],
        readings: psu_failed(),
        events: Vec::new(),
    };
    let source = Arc::new(FakeHardware(live));
    let env = Env::start_with_state(|s| s.hardware = Some(source)).await;
    let viewer = env.user("v", "viewer").await;

    // 아직 요약이 없다(읽기 전) — 지금 값만
    let (status, body) = viewer.get(&format!("/nodes/{}/hardware", env.node)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.get("hardware").is_none(), "{body}");
    assert_eq!(body["live"]["readings"][1]["value"], 45.0);
    assert_eq!(body["live"]["readings"][1]["unit"], "celsius");
    assert_eq!(
        body["live"]["sources"][0],
        json!({ "kind": "ipmi", "state": "ok", "read_at": 1 })
    );

    // 노드가 쓴 요약
    let readings = psu_failed();
    let summary = summarize(Collected {
        sources: vec![ipmi_ok()],
        readings: &readings,
        ..Default::default()
    });
    let mut me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    me.status.hardware = Some(summary);
    env.cluster
        .update_status::<NodeSpec>(env.node, &me.status)
        .await
        .unwrap();
    let (_, body) = viewer.get(&format!("/nodes/{}/hardware", env.node)).await;
    assert_eq!(body["hardware"]["overall"], "critical");
    assert_eq!(
        body["hardware"]["components"][0],
        json!({ "kind": "psu", "id": "PSU2", "health": "critical", "reason": "Power Supply AC lost", "source": "ipmi" })
    );
    // 요약에는 값이 없다.
    assert!(body["hardware"]["components"][1].get("value").is_none());
    assert!(body.get("live_missing").is_none());
}

#[tokio::test]
async fn live_values_are_missing_for_offline_witness_and_unsupported_nodes() {
    let env = Env::start().await;
    let admin = env.admin().await;
    for (name, witness, online) in [("w", true, true), ("off", false, false)] {
        let mut node: Node = Resource::new(
            name,
            NodeSpec {
                sdn: None,
                host_resources: None,
                address: "10.0.0.7:8006".into(),
                maintenance: false,
                witness,
                roles: None,
            },
        );
        node.status = NodeStatus {
            online,
            ..Default::default()
        };
        env.cluster.create(&node).await.unwrap();
    }
    let (status, body) = admin.get("/nodes/w/hardware").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "node": "w", "live_missing": "unsupported" }));
    let (_, body) = admin.get("/nodes/off/hardware").await;
    assert_eq!(body["live_missing"], "offline");
    // 이 노드에 수집기가 없다(macOS·시험).
    let (_, body) = admin.get(&format!("/nodes/{}/hardware", env.node)).await;
    assert_eq!(body["live_missing"], "unsupported");
    assert_eq!(
        admin.get("/nodes/nope/hardware").await.0,
        StatusCode::NOT_FOUND
    );
    // 인증 없이는 읽지 못한다.
    assert_eq!(
        env.anonymous().get("/nodes/w/hardware").await.0,
        StatusCode::UNAUTHORIZED
    );
}
