//! 스마트 PDU(계획 123): 등록 API(비밀 가리기·관리자만·레거시 동의·비밀 유지 규칙·지문 흐름·속도 제한), 가짜 SNMPv3 에이전트와
//! 가짜 Redfish PDU를 읽는 리더 폴러(노드에 W 보내기·status), 노드 콘센트 매핑 검사, 깨우기 방법 `pdu`의 잠금 확인과 켜고
//! 끄기. 저장소(qemu-img)는 쓰지 않는다.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use common::Env;
use common::fake_pdu::{RedfishPdu, SnmpAgent, fill_apc};
use orbivisor_api::pdu::snmp::{Value as SnmpValue, oid};
use orbivisor_api::pdu::{OutletAction, PduMemory, poller};
use orbivisor_types::hardware::HardwareLive;
use orbivisor_types::node::NodeSpec;
use orbivisor_types::pdu::PduPowerReading;
use reqwest::StatusCode;
use serde_json::{Value, json};

/// 받은 PDU 전력을 적는 노드 하드웨어
#[derive(Default)]
struct Sink(Mutex<Vec<PduPowerReading>>);

#[async_trait]
impl orbivisor_peer::HardwareSource for Sink {
    async fn live(&self) -> Result<HardwareLive, String> {
        Ok(HardwareLive::default())
    }
    async fn test_bmc(&self) -> Result<orbivisor_types::hardware::BmcTest, String> {
        Err("no BMC".into())
    }
    async fn pdu_power(&self, reading: PduPowerReading) -> Result<(), String> {
        self.0.lock().unwrap().push(reading);
        Ok(())
    }
}

async fn env_with_sink() -> (Env, Arc<Sink>) {
    let sink = Arc::new(Sink::default());
    let s = sink.clone();
    let env = Env::start_with_state(move |state| {
        state.hardware = Some(s);
        let mut memory = PduMemory::default();
        memory.cycle_wait = Duration::from_millis(20);
        memory.snmp_timeout = Duration::from_millis(300);
        state.pdu = Arc::new(memory);
    })
    .await;
    (env, sink)
}

fn snmp_pdu(name: &str, port: u16) -> Value {
    json!({ "name": name, "spec": {
        "address": format!("127.0.0.1:{port}"), "protocol": "snmp",
        "read": { "user": "orbi", "password": "authpass1", "priv_password": "privpass1" }
    }})
}

fn text(v: &Value) -> String {
    v.to_string()
}

#[tokio::test]
async fn the_registry_hides_secrets_and_is_admin_only() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let operator = env.user("op", "operator").await;
    let (status, body) = admin.post("/pdus", snmp_pdu("rack1-a", 16100)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["spec"]["read"]["has_password"], true);
    assert_eq!(body["spec"]["read"]["has_priv_password"], true);
    assert_eq!(body["spec"]["auth"], "sha256");
    let (status, list) = admin.get("/pdus").await;
    assert_eq!(status, StatusCode::OK);
    for v in [&body, &list] {
        assert!(
            !text(v).contains("authpass1") && !text(v).contains("privpass1"),
            "{v}"
        );
    }
    // 운영자는 읽지도 못한다(자격 증명을 든 종류).
    let (status, _) = operator.get("/pdus").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = operator.post("/pdus", snmp_pdu("rack1-b", 16100)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // v2c·SHA-1은 동의가 있어야 하고, 있으면 보안 점검이 경고한다.
    let v2c = json!({ "name": "old", "spec": {
        "address": "127.0.0.1", "protocol": "snmp", "snmp_version": "v2c",
        "read": { "password": "public-ish" }
    }});
    let (status, body) = admin.post("/pdus", v2c.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["message"].as_str().unwrap().contains("allow_legacy"),
        "{body}"
    );
    let (_, baseline) = admin.get("/security-baseline").await;
    let check = |b: &Value| {
        b["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["check"] == "pdu-legacy")
            .map(|i| i["result"].as_str().unwrap().to_string())
    };
    assert_eq!(check(&baseline).as_deref(), Some("pass"), "{baseline}");
    let mut legacy = v2c;
    legacy["spec"]["allow_legacy"] = json!(true);
    let (status, body) = admin.post("/pdus", legacy).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, baseline) = admin.get("/security-baseline").await;
    assert_eq!(check(&baseline).as_deref(), Some("warn"), "{baseline}");

    // 바꾸기: 같은 곳이면 비밀번호를 다시 주지 않아도 되고, 주소를 바꾸면 다시 줘야 한다.
    let keep = json!({ "spec": {
        "address": "127.0.0.1:16100", "protocol": "snmp", "poll_secs": 30,
        "read": { "user": "orbi" }
    }});
    let (status, body) = admin.put("/pdus/rack1-a", keep, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["poll_secs"], 30);
    assert_eq!(body["spec"]["read"]["has_password"], true);
    let moved = json!({ "spec": {
        "address": "192.0.2.99", "protocol": "snmp", "read": { "user": "orbi" }
    }});
    let (status, body) = admin.put("/pdus/rack1-a", moved, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "password_required");

    // 주소는 호스트[:포트]만(URL·사용자 정보 없음)
    for bad in ["http://10.0.0.1/x", "user@10.0.0.1", "10.0.0.1/admin"] {
        let mut b = snmp_pdu("bad", 161);
        b["spec"]["address"] = json!(bad);
        let (status, body) = admin.post("/pdus", b).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
    }

    // 감사에는 만들기가 남고 비밀은 없다.
    let (status, audit) = admin.get("/audit?action=pdu").await;
    assert_eq!(status, StatusCode::OK, "{audit}");
    let audit = text(&audit);
    assert!(audit.contains("pdu create rack1-a"), "{audit}");
    assert!(
        !audit.contains("authpass1") && !audit.contains("public-ish"),
        "{audit}"
    );
}

#[tokio::test]
async fn the_leader_reads_snmp_outlets_and_feeds_the_node() {
    let (env, sink) = env_with_sink().await;
    let agent = SnmpAgent::start("orbi", "authpass1", "privpass1").await;
    fill_apc(
        &agent,
        &[(1, 120, 1000, true), (2, 95, 2000, true), (3, 300, 0, true)],
    );
    let admin = env.admin().await;
    let (status, body) = admin.post("/pdus", snmp_pdu("rack1-a", agent.port)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // 연결 시험: 모든 콘센트·찾은 제조사
    let (status, body) = admin.post("/pdus/rack1-a/test", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["vendor"], "apc");
    assert_eq!(body["tested_from"], "node1");
    assert_eq!(body["outlets"].as_array().unwrap().len(), 3);
    assert_eq!(body["outlets"][0]["watts"], 120.0);
    assert_eq!(body["outlets"][1]["energy_wh"], 200_000.0);
    assert_eq!(body["inlet_w"], 420.0);
    // 5초 안에 다시 시험하면 429
    let (status, body) = admin.post("/pdus/rack1-a/test", json!({})).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["code"], "rate_limited");

    // 매핑: 없는 PDU는 400, 콘센트 1+2(이중 전원)
    let (status, body) = admin
        .put(
            "/nodes/node1/hardware-settings",
            json!({ "power": { "outlets": [{ "pdu": "nope", "outlet": "1" }] } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = admin
        .put(
            "/nodes/node1/hardware-settings",
            json!({ "power": { "source": "pdu", "outlets": [
                { "pdu": "rack1-a", "outlet": "1" }, { "pdu": "rack1-a", "outlet": "2" }
            ] } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // 매핑된 PDU는 지울 수 없다.
    let (status, body) = admin.delete("/pdus/rack1-a").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "pdu_in_use");
    let (_, body) = admin.get("/pdus/rack1-a").await;
    assert_eq!(body["spec"]["mapped"]["node1"], json!(["1", "2"]));

    let mut memory = poller::PollMemory::default();
    poller::poll_once(&env.state, &mut memory, true).await;
    let got = sink.0.lock().unwrap().clone();
    assert_eq!(got.len(), 1, "{got:?}");
    assert!((got[0].watts - 215.0).abs() < 1e-6, "{got:?}");
    assert_eq!(got[0].outlets, 2);
    let (_, body) = admin.get("/pdus/rack1-a").await;
    assert_eq!(body["status"]["reachable"], true, "{body}");
    assert_eq!(body["status"]["vendor"], "apc");
    assert_eq!(body["status"]["outlets"], 3);

    // 잘못된 비밀번호: 이유만(비밀 없음) status에 남는다.
    let wrong = json!({ "spec": {
        "address": format!("127.0.0.1:{}", agent.port), "protocol": "snmp",
        "read": { "user": "orbi", "password": "wrongpass", "priv_password": "privpass1" }
    }});
    let (status, body) = admin.put("/pdus/rack1-a", wrong, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut memory = poller::PollMemory::default();
    poller::poll_once(&env.state, &mut memory, true).await;
    let (_, body) = admin.get("/pdus/rack1-a").await;
    assert_eq!(body["status"]["reachable"], false, "{body}");
    let error = body["status"]["error"].as_str().unwrap();
    assert!(error.contains("wrong digest"), "{error}");
    assert!(!error.contains("wrongpass"), "{error}");
}

#[tokio::test]
async fn redfish_needs_a_pinned_fingerprint() {
    let (env, sink) = env_with_sink().await;
    let (fake, address, _task) = RedfishPdu::start(&env).await;
    fake.outlets
        .lock()
        .unwrap()
        .insert("A3".into(), (188.5, 12.25, true));
    fake.outlets
        .lock()
        .unwrap()
        .insert("A4".into(), (10.0, 1.0, true));
    let admin = env.admin().await;
    let mut req = json!({ "name": "rack2", "spec": {
        "address": address, "protocol": "redfish",
        "read": { "user": "pdu-ro", "password": "secret-ro" }
    }});
    let (status, body) = admin.post("/pdus", req.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "untrusted_certificate");
    let fingerprint = body["details"]["fingerprint"].as_str().unwrap().to_string();
    // 다른 지문으로는 읽지 않는다(자격 증명을 보내기 전에 끊는다).
    req["spec"]["fingerprint"] = json!("AB:".repeat(31) + "AB");
    let (status, body) = admin.post("/pdus", req.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = admin.post("/pdus/rack2/test", json!({})).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert!(
        body["message"].as_str().unwrap().contains("fingerprint"),
        "{body}"
    );
    let (status, _) = admin.delete("/pdus/rack2").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    req["spec"]["fingerprint"] = json!(fingerprint);
    let (status, body) = admin.post("/pdus", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = admin.post("/pdus/rack2/test", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["vendor"], "redfish");
    assert_eq!(body["model"], "FakeRack 3000");
    assert_eq!(body["outlets"][0]["id"], "A3");
    assert_eq!(body["outlets"][0]["energy_wh"], 12_250.0);

    let (status, body) = admin
        .put(
            "/nodes/node1/hardware-settings",
            json!({ "power": { "outlets": [{ "pdu": "rack2", "outlet": "A3" }] } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut memory = poller::PollMemory::default();
    poller::poll_once(&env.state, &mut memory, true).await;
    let got = sink.0.lock().unwrap().clone();
    assert_eq!(got.len(), 1, "{got:?}");
    assert!((got[0].watts - 188.5).abs() < 1e-6, "{got:?}");
}

#[tokio::test]
async fn pdu_wake_checks_the_interlock_and_cycles_the_outlets() {
    let (env, _sink) = env_with_sink().await;
    let agent = SnmpAgent::start("orbi", "authpass1", "privpass1").await;
    fill_apc(&agent, &[(1, 300, 1000, true), (2, 2, 2000, true)]);
    let admin = env.admin().await;
    let (status, body) = admin.post("/pdus", snmp_pdu("rack1-a", agent.port)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = admin
        .put(
            "/nodes/node1/hardware-settings",
            json!({ "power": { "outlets": [
                { "pdu": "rack1-a", "outlet": "1" }, { "pdu": "rack1-a", "outlet": "2" }
            ] } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // 쓰기 자격 증명이 없으면 깨우기 방법 `pdu`를 받지 않는다.
    let wake = json!({ "wake": [{ "kind": "pdu" }] });
    let (status, body) = admin
        .put("/nodes/node1/power-settings", wake.clone(), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["message"].as_str().unwrap().contains("control"),
        "{body}"
    );
    let with_control = json!({ "spec": {
        "address": format!("127.0.0.1:{}", agent.port), "protocol": "snmp",
        "read": { "user": "orbi" },
        "control": { "user": "orbi", "password": "authpass1", "priv_password": "privpass1" }
    }});
    let (status, body) = admin.put("/pdus/rack1-a", with_control, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["control"]["has_password"], true);
    // 운영자는 PDU 깨우기를 설정하지 못한다.
    let operator = env.user("op", "operator").await;
    let (status, _) = operator
        .put("/nodes/node1/power-settings", wake.clone(), None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = admin.put("/nodes/node1/power-settings", wake, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    // 온라인 노드의 콘센트는 끊지 않는다.
    let e = orbivisor_api::pdu::switch_node(&env.state, &node, OutletAction::Wake, "manual")
        .await
        .unwrap_err();
    assert!(e.contains("is online"), "{e}");
    let mut status = node.status.clone();
    status.online = false;
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    // 잠금 확인: 콘센트가 302 W를 쓰면(켜진 서버) 끄지 않는다.
    let e = orbivisor_api::pdu::switch_node(&env.state, &node, OutletAction::Wake, "manual")
        .await
        .unwrap_err();
    assert!(e.contains("302 W"), "{e}");
    assert!(agent.sets.lock().unwrap().is_empty());
    // 서버가 꺼졌다(대기 W) — 끄고 켠다.
    agent.set("1.3.6.1.4.1.318.1.1.26.9.4.3.1.7.1", SnmpValue::Int(3));
    orbivisor_api::pdu::switch_node(&env.state, &node, OutletAction::Wake, "manual")
        .await
        .unwrap();
    let sets = agent.sets.lock().unwrap().clone();
    let control = "1.3.6.1.4.1.318.1.1.26.9.2.4.1.5";
    assert_eq!(
        sets,
        vec![
            (oid(&format!("{control}.101")), SnmpValue::Int(2)),
            (oid(&format!("{control}.102")), SnmpValue::Int(2)),
            (oid(&format!("{control}.101")), SnmpValue::Int(1)),
            (oid(&format!("{control}.102")), SnmpValue::Int(1)),
        ]
    );
    let (_, audit) = admin.get("/audit?action=pdu.outlet").await;
    let audit = text(&audit);
    assert!(
        audit.contains("manual: rack1-a/1 off (node node1)"),
        "{audit}"
    );
    assert!(
        audit.contains("manual: rack1-a/2 on (node node1)"),
        "{audit}"
    );
}
