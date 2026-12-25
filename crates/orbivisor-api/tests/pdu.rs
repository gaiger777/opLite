//! 스마트 PDU(계획 123): 등록 API(비밀 가리기·관리자만·레거시 동의·비밀 유지 규칙·지문 흐름·속도 제한), 가짜 SNMPv3 에이전트와
//! 가짜 Redfish PDU를 읽는 리더 폴러(노드에 W 보내기·status), 노드 콘센트 매핑 검사, 깨우기 방법 `pdu`의 잠금 확인과 켜고
//! 끄기. 저장소(qemu-img)는 쓰지 않는다.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use common::Env;
use common::fake_pdu::{RedfishPdu, SnmpAgent, fill_apc};
use orbivisor_api::Fencer;
use orbivisor_api::pdu::fence::PduFencer;
use orbivisor_api::pdu::snmp::{Value as SnmpValue, oid};
use orbivisor_api::pdu::{OutletAction, PduMemory, poller};
use orbivisor_api::power_fence::{PowerOff, power_off_within};
use orbivisor_types::fence::{FenceKind, NodeFenceSpec};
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
    env.audit_written().await;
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
    env.audit_written().await;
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

/// PDU 강제 차단(계획 154)의 준비물: 이중 전원 노드 `node1` — PDU `rack-a`·`rack-b`의 콘센트 A1을 하나씩 매핑했다.
struct Dual {
    env: Env,
    pdus: Vec<(RedfishPdu, tokio::task::JoinHandle<()>)>,
    /// 쓰기 계정이 없는 PDU 스펙(이름마다)
    specs: Vec<Value>,
}

impl Dual {
    async fn start() -> Self {
        let (env, _sink) = env_with_sink().await;
        let admin = env.admin().await;
        let mut pdus = Vec::new();
        let mut specs = Vec::new();
        for name in ["rack-a", "rack-b"] {
            let (fake, address, task) = RedfishPdu::start(&env).await;
            fake.outlets
                .lock()
                .unwrap()
                .insert("A1".into(), (120.0, 1.0, true));
            let mut spec = json!({
                "address": address, "protocol": "redfish",
                "read": { "user": "pdu-ro", "password": "secret-ro" }
            });
            let (_, body) = admin
                .post("/pdus", json!({ "name": name, "spec": spec }))
                .await;
            spec["fingerprint"] = body["details"]["fingerprint"].clone();
            let (status, body) = admin
                .post("/pdus", json!({ "name": name, "spec": spec }))
                .await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
            pdus.push((fake, task));
            specs.push(spec);
        }
        Dual { env, pdus, specs }
    }

    fn outlets() -> Value {
        json!([{ "pdu": "rack-a", "outlet": "A1" }, { "pdu": "rack-b", "outlet": "A1" }])
    }

    async fn map(&self) {
        let admin = self.env.admin().await;
        let (status, body) = admin
            .put(
                "/nodes/node1/hardware-settings",
                json!({ "power": { "outlets": Self::outlets() } }),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    async fn give_control(&self) {
        let admin = self.env.admin().await;
        for (name, spec) in ["rack-a", "rack-b"].iter().zip(&self.specs) {
            let mut spec = spec.clone();
            spec["control"] = json!({ "user": "pdu-rw", "password": "secret-rw" });
            let (status, body) = admin
                .put(&format!("/pdus/{name}"), json!({ "spec": spec }), None)
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
    }

    async fn fence(&self, outlets: Value) -> (StatusCode, Value) {
        self.env
            .admin()
            .await
            .put(
                "/nodes/node1/fence",
                json!({ "methods": [{ "kind": "pdu", "outlets": outlets }] }),
                None,
            )
            .await
    }

    /// 다른 노드가 `node1`을 끄듯이 저장된 방법으로 끈다.
    async fn power_off(&self) -> PowerOff {
        self.power_off_in(Fencer::default().timeout).await
    }

    /// 호출 하나의 제한 시간이 `timeout`인 끄기
    async fn power_off_in(&self, timeout: Duration) -> PowerOff {
        let node = self
            .env
            .cluster
            .get::<NodeSpec>(self.env.node)
            .unwrap()
            .unwrap();
        let spec = self
            .env
            .cluster
            .get::<NodeFenceSpec>(self.env.node)
            .unwrap()
            .unwrap()
            .spec;
        let fencer = Fencer {
            pdu: Some(PduFencer {
                cluster: self.env.cluster.clone(),
                memory: self.env.state.pdu.clone(),
                audit: self.env.state.audit.clone(),
            }),
            timeout,
            ..Fencer::default()
        };
        power_off_within(&fencer, &node, &spec, Duration::from_secs(1)).await
    }

    fn switched(&self) -> Vec<usize> {
        self.pdus
            .iter()
            .map(|(p, _)| p.actions.lock().unwrap().len())
            .collect()
    }
}

/// 저장할 때: 매핑의 모든 콘센트·쓰기 계정·기능이 있어야 하고, 저장한 뒤에는 매핑과 쓰기 계정을 빼지 못한다.
#[tokio::test]
async fn pdu_fencing_needs_every_mapped_outlet_and_keeps_it() {
    let d = Dual::start().await;
    let admin = d.env.admin().await;
    let refused = |(status, body): (StatusCode, Value), text: &str| {
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["message"].as_str().unwrap().contains(text), "{body}");
    };
    refused(d.fence(Dual::outlets()).await, "map them first");
    d.map().await;
    refused(d.fence(Dual::outlets()).await, "no control credential");
    d.give_control().await;
    // 이중 전원의 한쪽만 적으면 받지 않는다.
    refused(
        d.fence(json!([{ "pdu": "rack-a", "outlet": "A1" }])).await,
        "every power supply",
    );
    let (status, body) = d.fence(Dual::outlets()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["methods"][0]["outlets"], Dual::outlets());

    let one = json!({ "power": { "outlets": [{ "pdu": "rack-a", "outlet": "A1" }] } });
    let (status, body) = admin.put("/nodes/node1/hardware-settings", one, None).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("outlets_in_fencing"))
    );
    let (status, _) = admin.delete("/nodes/node1/hardware-settings").await;
    assert_eq!(status, StatusCode::CONFLICT);
    // 콘센트가 그대로면 다른 설정은 바꿀 수 있다.
    let same = json!({ "smart": false, "power": { "outlets": Dual::outlets() } });
    let (status, body) = admin
        .put("/nodes/node1/hardware-settings", same, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = admin
        .put("/pdus/rack-b", json!({ "spec": d.specs[1] }), None)
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("pdu_in_fencing"))
    );
    // 다른 PDU를 가리키게 바꾸면 다른 서버의 콘센트를 끄게 된다.
    let mut kept = d.specs[1].clone();
    kept["control"] = json!({ "user": "pdu-rw", "password": "secret-rw" });
    for (field, value) in [
        ("address", d.specs[0]["address"].clone()),
        ("rack_pdu", json!("2")),
    ] {
        let mut moved = kept.clone();
        moved[field] = value;
        let (status, body) = admin
            .put("/pdus/rack-b", json!({ "spec": moved }), None)
            .await;
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::CONFLICT, Some("pdu_in_fencing")),
            "{field}: {body}"
        );
    }
    kept["poll_secs"] = json!(30);
    let (status, body) = admin
        .put("/pdus/rack-b", json!({ "spec": kept }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = admin.delete("/nodes/node1/fence").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = admin
        .put("/pdus/rack-b", json!({ "spec": d.specs[1] }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    d.give_control().await;
    d.env
        .without_feature(orbivisor_types::node::PDU_FENCE)
        .await;
    let (status, body) = d.fence(Dual::outlets()).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("cluster_upgrading"))
    );
}

#[tokio::test]
async fn pdu_fencing_switches_off_every_supply_and_confirms() {
    let d = Dual::start().await;
    d.map().await;
    d.give_control().await;
    assert_eq!(d.fence(Dual::outlets()).await.0, StatusCode::OK);
    assert_eq!(
        d.power_off().await,
        PowerOff::Off {
            method: FenceKind::Pdu
        }
    );
    assert_eq!(d.switched(), [1, 1]);
    for (p, _) in &d.pdus {
        assert!(!p.outlets.lock().unwrap()["A1"].2);
    }
    d.env.audit_written().await;
    let (_, audit) = d.env.admin().await.get("/audit?action=pdu.outlet").await;
    let audit = text(&audit);
    for pdu in ["rack-a", "rack-b"] {
        assert!(
            audit.contains(&format!("fence: {pdu}/A1 off (node node1)")),
            "{audit}"
        );
    }
}

/// 확실하지 않으면 아무 콘센트도 끄지 않고 실패한다: 닿지 않는 PDU, 어긋난 매핑 확인. 오류에는 PDU 이름이 없다.
#[tokio::test]
async fn pdu_fencing_cuts_nothing_when_it_cannot_be_sure() {
    let d = Dual::start().await;
    d.map().await;
    d.give_control().await;
    assert_eq!(d.fence(Dual::outlets()).await.0, StatusCode::OK);

    let node = d.env.cluster.get::<NodeSpec>(d.env.node).unwrap().unwrap();
    let mut doubtful = node.status.clone();
    doubtful.power = Some(orbivisor_types::power::NodePowerInfo {
        pdu_check: Some(orbivisor_types::pdu::PduMismatch {
            pdu_w: 3,
            other: None,
            other_w: None,
            since: 1,
        }),
        ..Default::default()
    });
    d.env
        .cluster
        .update_status::<NodeSpec>(d.env.node, &doubtful)
        .await
        .unwrap();
    let PowerOff::Failed(errors) = d.power_off().await else {
        panic!("powered off with a doubtful mapping")
    };
    assert!(errors[0].contains("check the outlet mapping"), "{errors:?}");
    assert_eq!(d.switched(), [0, 0]);
    d.env
        .cluster
        .update_status::<NodeSpec>(d.env.node, &node.status)
        .await
        .unwrap();

    // 켜짐 상태를 알리지 않는 콘센트는 꺼짐을 확인할 수 없으므로 다른 쪽도 끄지 않는다.
    *d.pdus[1].0.hide_state.lock().unwrap() = true;
    let PowerOff::Failed(errors) = d.power_off().await else {
        panic!("powered off without knowing the outlet state")
    };
    assert_eq!(errors, ["pdu: an outlet does not report its on/off state"]);
    assert_eq!(d.switched(), [0, 0]);
    *d.pdus[1].0.hide_state.lock().unwrap() = false;

    // 닿지 않는 PDU를 대신해 그 콘센트가 사라졌다: 다른 쪽도 끄지 않는다.
    d.pdus[1].0.outlets.lock().unwrap().clear();
    let PowerOff::Failed(errors) = d.power_off().await else {
        panic!("powered off without reading every PDU")
    };
    assert_eq!(errors, ["pdu: cannot read a PDU"]);
    assert_eq!(d.switched(), [0, 0]);
}

/// 끄기가 호출 제한 시간을 넘겨도 시작한 끄기는 끝까지 하고 감사에 남긴다(한쪽 전원만 끊긴 채 기록 없이 끝나지 않게).
#[tokio::test]
async fn pdu_fencing_finishes_and_audits_a_slow_switch() {
    let d = Dual::start().await;
    d.map().await;
    d.give_control().await;
    assert_eq!(d.fence(Dual::outlets()).await.0, StatusCode::OK);
    *d.pdus[1].0.delay.lock().unwrap() = Duration::from_secs(4);
    assert_eq!(
        d.power_off_in(Duration::from_secs(3)).await,
        PowerOff::Off {
            method: FenceKind::Pdu
        }
    );
    assert_eq!(d.switched(), [1, 1]);
    d.env.audit_written().await;
    let (_, audit) = d.env.admin().await.get("/audit?action=pdu.outlet").await;
    let audit = text(&audit);
    assert!(
        audit.contains("fence: rack-b/A1 off (node node1)"),
        "{audit}"
    );
}
