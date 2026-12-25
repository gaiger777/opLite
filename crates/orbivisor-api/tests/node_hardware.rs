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

    async fn test_bmc(&self) -> Result<orbivisor_types::hardware::BmcTest, String> {
        Err("this node has no BMC settings".into())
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
        power: None,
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
                folder: None,
                sdn: None,
                host_resources: None,
                address: "10.0.0.7:8006".into(),
                maintenance: false,
                witness,
                roles: None,
                gpu: None,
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

// ---------------------------------------------------------------------------------------------------------------
// 하드웨어 감시 설정(계획 82-5)
// ---------------------------------------------------------------------------------------------------------------

/// 저장소에만 있는 노드(실행기 없음). `features`가 거짓이면 옛 노드다.
async fn add_node(env: &Env, name: &str, witness: bool, features: bool) -> uuid::Uuid {
    let mut node: Node = Resource::new(
        name,
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "10.0.0.7:8006".into(),
            maintenance: false,
            witness,
            roles: None,
            gpu: None,
        },
    );
    node.status = NodeStatus {
        online: false,
        features: if features {
            orbivisor_types::node::FEATURES
                .iter()
                .map(|f| f.to_string())
                .collect()
        } else {
            vec![]
        },
        ..Default::default()
    };
    env.cluster.create(&node).await.unwrap();
    node.id
}

fn stored(env: &Env, node: uuid::Uuid) -> Option<orbivisor_types::node_hardware::NodeHardwareSpec> {
    env.cluster
        .get::<orbivisor_types::node_hardware::NodeHardwareSpec>(node)
        .unwrap()
        .map(|h| h.spec)
}

/// 설정을 두고 읽는다 — 비밀번호는 응답·감사·설정 이력 어디에도 없고 `has_password`만. 빠진 비밀번호는 같은 BMC면 두고,
/// 주소를 바꾸면 다시 줘야 하며, 빈 글이면 지운다.
#[tokio::test]
async fn settings_never_show_the_bmc_password() {
    let env = Env::start().await;
    let node = add_node(&env, "node2", false, true).await;
    let admin = env.admin().await;
    // 둔 적이 없으면 기본값(revision 없음)
    let (status, view) = admin.get("/nodes/node2/hardware-settings").await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(
        view,
        json!({ "node": "node2", "inband_ipmi": true, "smart": true, "ignore": [] })
    );

    let body = json!({
        "bmc": { "kind": "redfish", "url": "https://10.0.9.11", "user": "monitor", "password": "bmc-s3cret", "insecure": true },
        "smart": false,
        "ignore": ["PSU3", "PSU3"]
    });
    let (status, view) = admin
        .put("/nodes/node2/hardware-settings", body, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert!(!view.to_string().contains("s3cret"), "{view}");
    assert_eq!(
        view["bmc"],
        json!({ "kind": "redfish", "url": "https://10.0.9.11", "user": "monitor", "insecure": true, "has_password": true })
    );
    assert_eq!(view["ignore"], json!(["PSU3"]));
    assert_eq!(view["smart"], false);
    let revision = view["revision"].as_u64().unwrap();
    let (_, got) = admin.get(&format!("/nodes/{node}/hardware-settings")).await;
    assert_eq!(got, view);
    let spec = stored(&env, node).unwrap();
    assert!(format!("{spec:?}").contains("***"));
    assert!(serde_json::to_string(&spec).unwrap().contains("bmc-s3cret"));

    // 비밀번호를 빼면 둔다
    let (status, view) = admin
        .put(
            "/nodes/node2/hardware-settings",
            json!({ "bmc": { "kind": "redfish", "url": "https://10.0.9.11", "user": "monitor", "insecure": true } }),
            Some(revision),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["bmc"]["has_password"], true);
    // 다른 BMC로 저장된 비밀번호를 보내지 않는다
    let (status, err) = admin
        .put(
            "/nodes/node2/hardware-settings",
            json!({ "bmc": { "kind": "redfish", "url": "https://10.0.9.99", "user": "monitor", "insecure": true } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    assert!(
        err["message"]
            .as_str()
            .unwrap()
            .contains("password must be given again"),
        "{err}"
    );
    // 리뷰 2: 종류만 바꿔도(Redfish → 같은 주소의 IPMI) 저장된 비밀번호를 보내지 않는다
    let (status, err) = admin
        .put(
            "/nodes/node2/hardware-settings",
            json!({ "bmc": { "kind": "ipmi", "address": "10.0.9.11", "user": "monitor" } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    assert!(
        err["message"]
            .as_str()
            .unwrap()
            .contains("password must be given again when the kind"),
        "{err}"
    );
    // 형식이 틀리면 400(경로가 든 URL, 무시 목록 33개)
    for bad in [
        json!({ "bmc": { "kind": "redfish", "url": "https://bmc/redfish/v1", "user": "u" } }),
        json!({ "ignore": (0..33).map(|i| format!("p{i}")).collect::<Vec<_>>() }),
    ] {
        let (status, body) = admin
            .put("/nodes/node2/hardware-settings", bad.clone(), None)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
    }
    // 빈 비밀번호는 지운다
    let (_, view) = admin
        .put(
            "/nodes/node2/hardware-settings",
            json!({ "bmc": { "kind": "ipmi", "address": "10.0.9.11", "user": "monitor", "password": "" } }),
            None,
        )
        .await;
    assert_eq!(
        view["bmc"],
        json!({ "kind": "ipmi", "address": "10.0.9.11", "port": 623, "user": "monitor", "lanplus": true, "has_password": false })
    );

    // 감사 로그·설정 이력에 비밀번호가 없다
    env.audit_written().await;
    let (status, audit) = admin.get("/audit?limit=100").await;
    assert_eq!(status, StatusCode::OK);
    assert!(audit.to_string().contains("/hardware-settings"), "{audit}");
    assert!(!audit.to_string().contains("s3cret"), "{audit}");
    let rows = env
        .cluster
        .history_of(orbivisor_types::resource::Kind::NodeHardware, node)
        .unwrap();
    assert!(!rows.is_empty());
    assert!(!format!("{rows:?}").contains("bmc-s3cret"), "{rows:?}");
    let (status, history) = admin.get("/history/node-hardware/node2").await;
    assert_eq!(status, StatusCode::OK, "{history}");
    assert!(!history.to_string().contains("s3cret"), "{history}");

    // 지우기
    assert_eq!(
        admin.delete("/nodes/node2/hardware-settings").await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(stored(&env, node), None);
    assert_eq!(
        admin.delete("/nodes/node2/hardware-settings").await.0,
        StatusCode::NOT_FOUND
    );
}

/// `from_fence`: 펜싱 설정에 IPMI·Redfish 방법이 있어야 하고, 보기에 가져오는 방법의 종류가 나온다.
#[tokio::test]
async fn from_fence_needs_a_bmc_fencing_method() {
    let env = Env::start().await;
    add_node(&env, "node2", false, true).await;
    let admin = env.admin().await;
    let body = json!({ "bmc": { "kind": "from_fence" } });
    let (status, err) = admin
        .put("/nodes/node2/hardware-settings", body.clone(), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    assert!(
        err["message"].as_str().unwrap().contains("from_fence"),
        "{err}"
    );
    let (status, _) = admin
        .put(
            "/nodes/node2/fence",
            json!({ "methods": [
                { "kind": "command", "off": "pdu off", "status": "pdu status" },
                { "kind": "ipmi", "address": "10.0.9.11", "user": "admin", "password": "fence-s3cret" }
            ]}),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, view) = admin
        .put("/nodes/node2/hardware-settings", body, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(
        view["bmc"],
        json!({ "kind": "from_fence", "method": "ipmi" })
    );
    assert!(!view.to_string().contains("s3cret"));
}

#[tokio::test]
async fn only_admins_handle_hardware_settings() {
    let env = Env::start().await;
    add_node(&env, "node2", false, true).await;
    let body =
        json!({ "bmc": { "kind": "ipmi", "address": "10.0.9.11", "user": "u", "password": "pw" } });
    for role in ["operator", "viewer"] {
        let user = env.user(role, role).await;
        for (status, what) in [
            (user.get("/nodes/node2/hardware-settings").await.0, "get"),
            (
                user.put("/nodes/node2/hardware-settings", body.clone(), None)
                    .await
                    .0,
                "put",
            ),
            (
                user.delete("/nodes/node2/hardware-settings").await.0,
                "delete",
            ),
            (
                user.post("/nodes/node2/hardware-settings/test", json!({}))
                    .await
                    .0,
                "test",
            ),
        ] {
            assert_eq!(status, StatusCode::FORBIDDEN, "{role} {what}");
        }
        // 하드웨어 상태는 읽는다.
        assert_eq!(user.get("/nodes/node2/hardware").await.0, StatusCode::OK);
    }
}

#[tokio::test]
async fn witnesses_and_old_clusters_are_refused_settings() {
    let env = Env::start().await;
    add_node(&env, "witness", true, true).await;
    let admin = env.admin().await;
    let body = json!({ "smart": false });
    let (status, err) = admin
        .put("/nodes/witness/hardware-settings", body.clone(), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    add_node(&env, "old", false, false).await;
    let (status, err) = admin
        .put(
            &format!("/nodes/{}/hardware-settings", env.node),
            body,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "cluster_upgrading");
}

/// 연결 시험: 설정이 없으면 404, 이 노드면 수집기에 묻고(결과에 비밀 없음), 오프라인 노드는 409, 노드를 지우면 설정도 지운다.
#[tokio::test]
async fn the_bmc_test_runs_on_the_node_itself() {
    struct Tester;
    #[async_trait]
    impl orbivisor_peer::HardwareSource for Tester {
        async fn live(&self) -> Result<HardwareLive, String> {
            Ok(HardwareLive::default())
        }
        async fn test_bmc(&self) -> Result<orbivisor_types::hardware::BmcTest, String> {
            Ok(orbivisor_types::hardware::BmcTest {
                kind: orbivisor_types::hardware::BmcKind::Redfish,
                reachable: false,
                health: None,
                power: None,
                error: Some("GET returned 401 Unauthorized".into()),
            })
        }
    }
    let env = Env::start_with_state(|s| s.hardware = Some(Arc::new(Tester))).await;
    let other = add_node(&env, "node2", false, true).await;
    let admin = env.admin().await;
    let me = format!("/nodes/{}/hardware-settings", env.node);
    assert_eq!(
        admin.post(&format!("{me}/test"), json!({})).await.0,
        StatusCode::NOT_FOUND
    );
    let body = json!({ "bmc": { "kind": "redfish", "url": "https://10.0.9.11", "user": "monitor", "password": "s3cret" } });
    assert_eq!(admin.put(&me, body.clone(), None).await.0, StatusCode::OK);
    let (status, result) = admin.post(&format!("{me}/test"), json!({})).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["kind"], "redfish");
    assert_eq!(result["reachable"], false);
    assert_eq!(result["error"], "GET returned 401 Unauthorized");
    assert!(result["node"].is_string());
    // 오프라인 노드
    assert_eq!(
        admin
            .put("/nodes/node2/hardware-settings", body, None)
            .await
            .0,
        StatusCode::OK
    );
    let (status, err) = admin
        .post("/nodes/node2/hardware-settings/test", json!({}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "node_offline");
    // 노드를 지우면 설정도 지운다
    assert_eq!(admin.delete("/nodes/node2").await.0, StatusCode::NO_CONTENT);
    assert_eq!(stored(&env, other), None);
}

/// 선언 적용: 비밀번호 참조(`secretRef`)는 같은 BMC(종류·주소·사용자·CA·`insecure`)일 때만 저장한 비밀번호로 채운다.
/// 주소를 바꾸면 계획이 `secret_target_changed`로 막는다 — 저장한 비밀번호를 새 주소로 보내지 않는다(계획 82 리뷰 1 B1).
#[tokio::test]
async fn a_declared_secret_ref_keeps_the_password_only_for_the_same_bmc() {
    let env = Env::start().await;
    let node = add_node(&env, "node2", false, true).await;
    let admin = env.admin().await;
    let (status, view) = admin
        .put(
            "/nodes/node2/hardware-settings",
            json!({ "bmc": { "kind": "redfish", "url": "https://10.0.9.11", "user": "monitor", "password": "bmc-s3cret", "insecure": true } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let doc = |url: &str| {
        json!({ "documents": [{ "apiVersion": "orbivisor.io/v1", "kind": "NodeHardware", "metadata": { "name": "node2" },
            "spec": { "bmc": { "kind": "redfish", "url": url, "user": "monitor", "insecure": true,
                "password": { "secretRef": "NodeHardware/node2/bmc.password" } }, "smart": false } }] })
    };
    // 다른 주소: 막힘
    let (status, plan) = admin
        .post("/apply?dry_run=true", doc("https://10.0.9.99"))
        .await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["summary"]["blocked"], 1, "{plan}");
    assert_eq!(
        plan["steps"][0]["problems"][0]["code"], "secret_target_changed",
        "{plan}"
    );
    // 같은 주소: 저장한 비밀번호로 적용
    let (status, started) = admin.post("/apply", doc("https://10.0.9.11")).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let task = admin.wait_task(&started["task"]).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let spec = stored(&env, node).unwrap();
    assert!(!spec.smart);
    assert!(serde_json::to_string(&spec).unwrap().contains("bmc-s3cret"));

    // 리뷰 2: YAML `ca_pem: |`의 끝 줄바꿈·CRLF는 처리기가 다듬어 저장한 CA와 같은 대상이다(막지 않는다).
    let pem = "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----";
    let (status, view) = admin
        .put(
            "/nodes/node2/hardware-settings",
            json!({ "bmc": { "kind": "redfish", "url": "https://10.0.9.11", "user": "monitor", "password": "bmc-s3cret", "ca_pem": format!("{pem}\n") } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let with_ca = json!({ "documents": [{ "apiVersion": "orbivisor.io/v1", "kind": "NodeHardware", "metadata": { "name": "node2" },
        "spec": { "bmc": { "kind": "redfish", "url": "https://10.0.9.11", "user": "monitor",
            "ca_pem": format!("{}\n", pem.replace('\n', "\r\n")),
            "password": { "secretRef": "NodeHardware/node2/bmc.password" } } } }] });
    let (status, plan) = admin.post("/apply?dry_run=true", with_ca).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["summary"]["blocked"], 0, "{plan}");
}

// ---------------------------------------------------------------------------------------------------------------
// 노드 전력(계획 93-1)
// ---------------------------------------------------------------------------------------------------------------

/// `GET /nodes/{key}/power`: 노드 상태의 요약과 노드에 물은 지금 값(원천마다 값·유휴·WoL). 전력을 모르는 옛 노드의 답은
/// `unsupported`다. viewer도 읽는다.
#[tokio::test]
async fn node_power_shows_the_summary_and_the_live_values() {
    use orbivisor_types::power::{NodePowerInfo, PowerLive, PowerSource, PowerSourceLive, WolPort};
    let live = HardwareLive {
        at: 1,
        power: Some(PowerLive {
            watts: Some(238.0),
            source: Some(PowerSource::BmcRedfish),
            age_s: Some(41),
            estimated: false,
            sources: vec![
                PowerSourceLive {
                    source: PowerSource::BmcRedfish,
                    watts: Some(238.0),
                    age_s: Some(41),
                    error: None,
                },
                PowerSourceLive {
                    source: PowerSource::Rapl,
                    watts: Some(61.0),
                    age_s: Some(2),
                    error: None,
                },
            ],
            idle_w: Some(142),
            idle_learned: true,
            wol: vec![WolPort {
                iface: "eno1".into(),
                mac: "3c:ec:ef:00:00:01".into(),
                supported: true,
                enabled: false,
            }],
        }),
        ..Default::default()
    };
    let source = Arc::new(FakeHardware(live));
    let env = Env::start_with_state(|s| s.hardware = Some(source)).await;
    let viewer = env.user("v", "viewer").await;
    let mut me = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    me.status.power = Some(NodePowerInfo {
        source: Some(PowerSource::BmcRedfish),
        sources: vec![PowerSource::BmcRedfish, PowerSource::Rapl],
        idle_w: Some(142),
        idle_learned: true,
        wol: vec![],
        pdu_check: None,
    });
    env.cluster
        .update_status::<NodeSpec>(env.node, &me.status)
        .await
        .unwrap();
    let (status, body) = viewer.get(&format!("/nodes/{}/power", env.node)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["summary"]["source"], "bmc_redfish");
    assert_eq!(body["summary"]["sources"], json!(["bmc_redfish", "rapl"]));
    assert_eq!(body["live"]["watts"], 238.0);
    assert_eq!(body["live"]["age_s"], 41);
    assert!(body["live"].get("estimated").is_none(), "{body}");
    assert_eq!(
        body["live"]["sources"][1],
        json!({ "source": "rapl", "watts": 61.0, "age_s": 2 })
    );
    assert_eq!(body["live"]["wol"][0]["iface"], "eno1");
    assert!(body.get("live_missing").is_none());
    // 하드웨어 지금 값에도 실린다
    let (_, hw) = viewer.get(&format!("/nodes/{}/hardware", env.node)).await;
    assert_eq!(hw["live"]["power"]["source"], "bmc_redfish");
    assert_eq!(
        env.anonymous()
            .get(&format!("/nodes/{}/power", env.node))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn node_power_is_unsupported_on_old_and_missing_nodes() {
    // 지금 값에 전력이 없는 노드(옛 판)
    let source = Arc::new(FakeHardware(HardwareLive::default()));
    let env = Env::start_with_state(|s| s.hardware = Some(source)).await;
    let admin = env.admin().await;
    let (status, body) = admin.get(&format!("/nodes/{}/power", env.node)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["live_missing"], "unsupported");
    assert!(body.get("summary").is_none());
    add_node(&env, "off", false, true).await;
    let (_, body) = admin.get("/nodes/off/power").await;
    assert_eq!(body, json!({ "node": "off", "live_missing": "offline" }));
    assert_eq!(
        admin.get("/nodes/nope/power").await.0,
        StatusCode::NOT_FOUND
    );
}

/// 감시 설정의 `power`: 검사(400), 모든 노드가 `power-metrics`를 알아야 함(409), 저장·보기, 다른 칸만 바꾸면 그대로.
#[tokio::test]
async fn power_settings_are_checked_and_need_every_node() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let path = format!("/nodes/{}/hardware-settings", env.node);
    let (status, err) = admin
        .put(
            &path,
            json!({ "power": { "idle_w": 500, "max_w": 400 } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    assert!(err["message"].as_str().unwrap().contains("idle_w"), "{err}");
    let (status, err) = admin
        .put(&path, json!({ "power": { "source": "pdu" } }), None)
        .await;
    assert!(status.is_client_error(), "{err}");

    // `power-metrics`를 모르는 노드(하드웨어 감시는 앎)
    let mut old: Node = Resource::new(
        "old",
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "10.0.0.8:8006".into(),
            maintenance: false,
            witness: false,
            roles: None,
            gpu: None,
        },
    );
    old.status = NodeStatus {
        features: orbivisor_types::node::FEATURES
            .iter()
            .filter(|f| **f != orbivisor_types::node::POWER_METRICS)
            .map(|f| f.to_string())
            .collect(),
        ..Default::default()
    };
    env.cluster.create(&old).await.unwrap();
    let body = json!({ "power": { "source": "model", "idle_w": 90, "max_w": 400 } });
    let (status, err) = admin.put(&path, body.clone(), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "cluster_upgrading");
    assert!(stored(&env, env.node).is_none());
    // `power` 없이는 받는다(옛 바이트 그대로)
    let (status, view) = admin.put(&path, json!({ "smart": false }), None).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert!(view.get("power").is_none(), "{view}");
    assert_eq!(stored(&env, env.node).unwrap().power, None);

    // 옛 노드가 올라옴
    old.status
        .features
        .push(orbivisor_types::node::POWER_METRICS.into());
    env.cluster
        .update_status::<NodeSpec>(old.id, &old.status)
        .await
        .unwrap();
    let (status, view) = admin.put(&path, body, None).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(
        view["power"],
        json!({ "source": "model", "idle_w": 90, "max_w": 400 })
    );
    let (_, got) = admin.get(&path).await;
    assert_eq!(got["power"]["max_w"], 400);
    // viewer는 설정을 바꾸지 못한다
    let viewer = env.user("v", "viewer").await;
    assert_eq!(
        viewer
            .put(&path, json!({ "power": { "idle_w": 10 } }), None)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
}
