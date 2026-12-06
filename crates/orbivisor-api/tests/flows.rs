//! 계획 89-5: 흐름 읽기(`/flows`·`/flows/live`)와 보안 그룹 규칙 맞은 수(`/security-groups/{key}/hits`) — 묶기·거르기·범위,
//! 권한(`network.flows` 없는 사용자 403, 폴더 grant는 그 VM의 줄만, 볼 수 없는 상대 VM은 `vm_hidden`), 답하지 않은 노드
//! `incomplete_nodes`, 섞인 판 409 `cluster_upgrading`, 경보 `flow_denied`.

mod common;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use common::flows::FakeFlows;
use common::{Client, Env, vm_request};
use orbivisor_types::flow::{FlowDir, FlowKey, FlowRecord, PeerKind, PeerRef, RuleRef, Verdict};
use orbivisor_types::node::{BridgeInfo, FLOW_OBSERVE, NodeSpec};
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

async fn start() -> (Env, Arc<FakeFlows>) {
    let flows = Arc::new(FakeFlows::default());
    let f = flows.clone();
    let env = Env::start_with_state(move |s| s.flows = Some(f)).await;
    (env, flows)
}

/// 네트워크 `lan`, VM 폴더 `a`·`b`, VM `a1`(폴더 a)·`b1`(폴더 b) — 둘 다 NIC 0은 사용자 NAT, NIC 1은 lan.
/// (폴더 a, a1 id, b1 id)
async fn setup(env: &Env, admin: &Client) -> (String, Uuid, Uuid) {
    let (status, body) = admin
        .post(
            "/networks",
            json!({ "name": "lan", "spec": { "bridge": "vmbr0" } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.bridges = vec![BridgeInfo {
        name: "vmbr0".into(),
        vlan_filtering: false,
    }];
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    let mut folders = vec![];
    for name in ["a", "b"] {
        let (status, f) = admin
            .post(
                "/folders",
                json!({ "name": name, "kind": "vm", "parent": null }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{f}");
        folders.push(f["id"].as_str().unwrap().to_string());
    }
    let mut ids = vec![];
    for (name, folder) in [("a1", &folders[0]), ("b1", &folders[1])] {
        let mut req = vm_request(name);
        req["spec"]["nics"]
            .as_array_mut()
            .unwrap()
            .push(json!({ "network": "lan", "model": "virtio" }));
        req["spec"]["folder"] = json!(folder);
        let (status, body) = admin.post("/vms", req).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        ids.push(body["id"].as_str().unwrap().parse().unwrap());
    }
    (folders[0].clone(), ids[0], ids[1])
}

#[allow(clippy::too_many_arguments)]
fn rec(
    vm: Uuid,
    nic: u16,
    peer: &str,
    port: u16,
    verdict: Verdict,
    rule: RuleRef,
    count: u64,
    at: i64,
) -> FlowRecord {
    FlowRecord {
        key: FlowKey {
            vm,
            nic,
            dir: FlowDir::In,
            peer: Some(peer.parse().unwrap()),
            proto: 6,
            port,
            verdict,
            rule,
        },
        count,
        first_ms: at,
        last_ms: at + 1,
        peer_ref: None,
        sampled: false,
        folded: false,
    }
}

fn counts(body: &Value) -> Vec<u64> {
    body["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["count"].as_u64().unwrap())
        .collect()
}

/// 묶기·거르기·범위·limit, 기간 검사 400, "지금", 답하지 않는 노드는 `incomplete_nodes`.
#[tokio::test]
async fn flows_are_grouped_filtered_and_scoped() {
    let (env, flows) = start().await;
    let admin = env.admin().await;
    let (a, a1, b1) = setup(&env, &admin).await;
    let at = now_ms() - 3_600_000;
    flows.push(rec(
        a1,
        1,
        "10.0.0.5",
        22,
        Verdict::Deny,
        RuleRef::DefaultIn,
        3,
        at,
    ));
    flows.push(rec(
        a1,
        1,
        "10.0.0.6",
        22,
        Verdict::Allow,
        RuleRef::DefaultIn,
        2,
        at,
    ));
    flows.push(rec(
        a1,
        0,
        "10.0.0.5",
        80,
        Verdict::Allow,
        RuleRef::Observe,
        1,
        at,
    ));
    flows.push(rec(
        b1,
        1,
        "10.0.0.7",
        443,
        Verdict::WouldDeny,
        RuleRef::DefaultIn,
        4,
        at,
    ));
    // 25시간 전은 기본 기간(24시간) 밖
    flows.push(rec(
        b1,
        1,
        "10.0.0.7",
        443,
        Verdict::WouldDeny,
        RuleRef::DefaultIn,
        9,
        at - 24 * 3_600_000,
    ));

    let (status, body) = admin.get("/flows").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(counts(&body), [4, 3, 2, 1], "{body}");
    assert_eq!(body["vms"], 2);
    assert_eq!(body["group_by"], "flow");
    assert_eq!(body["incomplete_nodes"], json!([]));
    assert_eq!(body["from_ms"].as_i64().unwrap() % 3_600_000, 0);
    assert_eq!(body["rows"][0]["vm"], json!(b1));

    // 상대마다: a1·10.0.0.5는 두 NIC·두 포트를 합침
    let (_, body) = admin.get("/flows?group_by=peer&dir=in").await;
    assert_eq!(counts(&body), [4, 4, 2], "{body}");
    assert!(body["rows"][0]["port"].is_null(), "{body}");
    assert!(body["rows"][0]["peer"].is_string(), "{body}");
    let (_, body) = admin.get("/flows?verdict=deny,would_deny&limit=1").await;
    assert_eq!(
        (counts(&body), &body["truncated"]),
        (vec![4], &json!(true)),
        "{body}"
    );
    let (_, body) = admin.get("/flows?vm=a1&proto=tcp&port=22").await;
    assert_eq!(counts(&body), [3, 2], "{body}");
    let (_, body) = admin.get(&format!("/flows?folder={a}")).await;
    assert_eq!(
        (counts(&body), &body["vms"]),
        (vec![3, 2, 1], &json!(1)),
        "{body}"
    );
    // 네트워크 범위는 그 NIC만(a1의 NIC 0 사용자 NAT는 빠짐)
    let (_, body) = admin.get("/flows?network=lan").await;
    assert_eq!(counts(&body), [4, 3, 2], "{body}");
    let (_, body) = admin
        .get(&format!("/flows?from={}", at - 25 * 3_600_000))
        .await;
    assert_eq!(counts(&body)[0], 13, "{body}");

    for bad in [
        "/flows?vm=a1&folder=x".to_string(),
        "/flows?vm=a1&network=lan".into(),
        "/flows?proto=sctpx".into(),
        "/flows?verdict=maybe".into(),
        "/flows?limit=0".into(),
        "/flows?minutes=5".into(),
        "/flows?nope=1".into(),
        format!("/flows?from={}", now_ms() - 91 * 86_400_000),
        format!("/flows?from={}&to={}", at, at - 1),
        "/flows/live?from=1".into(),
        "/flows/live?minutes=61".into(),
    ] {
        assert_eq!(admin.get(&bad).await.0, StatusCode::BAD_REQUEST, "{bad}");
    }
    assert_eq!(admin.get("/flows?vm=nope").await.0, StatusCode::NOT_FOUND);

    let (status, body) = admin.get("/flows/live?minutes=5").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["live"], true);
    assert_eq!(
        body["to_ms"].as_i64().unwrap() - body["from_ms"].as_i64().unwrap() + 1,
        5 * 60_000
    );

    // 읽지 못하는 노드는 빠지고 이름이 남는다(캐시 밖의 새 질의).
    flows.fail.store(true, Ordering::SeqCst);
    let (status, body) = admin.get("/flows?group_by=vm_pair").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (
            counts(&body),
            body["incomplete_nodes"].as_array().unwrap().len()
        ),
        (vec![], 1),
        "{body}"
    );
    // 같은 질의는 10초 동안 캐시에서
    flows.fail.store(false, Ordering::SeqCst);
    let reads = *flows.reads.lock().unwrap();
    let (_, again) = admin.get("/flows").await;
    assert_eq!(counts(&again), [4, 3, 2, 1]);
    assert_eq!(*flows.reads.lock().unwrap(), reads);
}

/// 규칙 맞은 수: 규칙 차례 그대로(1부터, 0인 규칙도), 그룹 NIC의 기본 막기, 센 NIC·그룹 NIC 수.
#[tokio::test]
async fn security_group_hits_count_each_rule() {
    let (env, flows) = start().await;
    let admin = env.admin().await;
    let (_, a1, b1) = setup(&env, &admin).await;
    let (status, g) = admin
        .post(
            "/security-groups",
            json!({ "name": "web", "spec": { "mode": "audit", "rules": [
                { "direction": "in", "action": "accept", "protocol": "tcp", "ports": "22" },
                { "direction": "in", "action": "accept", "protocol": "tcp", "ports": "80" } ] } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{g}");
    let gid: Uuid = g["id"].as_str().unwrap().parse().unwrap();
    let mut vm = admin.get("/vms/a1").await.1;
    vm["spec"]["nics"][1]["security_groups"] = json!(["web"]);
    let (status, body) = admin
        .put(
            "/vms/a1",
            json!({ "spec": vm["spec"] }),
            vm["revision"].as_u64(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let at = now_ms() - 3_600_000;
    flows.push(rec(
        a1,
        1,
        "10.0.0.5",
        22,
        Verdict::Allow,
        RuleRef::group(gid, 0),
        3,
        at,
    ));
    flows.push(rec(
        a1,
        1,
        "10.0.0.5",
        23,
        Verdict::WouldDeny,
        RuleRef::DefaultIn,
        2,
        at,
    ));
    // 그룹을 걸지 않은 NIC의 기본 막기는 세지 않는다.
    flows.push(rec(
        b1,
        1,
        "10.0.0.5",
        23,
        Verdict::Deny,
        RuleRef::DefaultIn,
        7,
        at,
    ));
    let (status, h) = admin.get("/security-groups/web/hits").await;
    assert_eq!(status, StatusCode::OK, "{h}");
    assert_eq!(h["group"], "web");
    assert_eq!(h["mode"], "audit");
    assert_eq!(h["rules"][0]["rule"], 1);
    assert_eq!(h["rules"][0]["allowed"], 3);
    assert_eq!(h["rules"][0]["last_ms"], at + 1);
    assert_eq!(
        h["rules"][1],
        json!({ "rule": 2, "allowed": 0, "denied": 0, "would_deny": 0 })
    );
    assert_eq!(h["default_in"]["would_deny"], 2);
    assert_eq!(h["default_in"]["denied"], 0);
    // audit 그룹 NIC는 관측된다.
    assert_eq!(
        (&h["counted_nics"], &h["total_nics"]),
        (&json!(1), &json!(1)),
        "{h}"
    );
    assert_eq!(
        admin.get("/security-groups/nope/hits").await.0,
        StatusCode::NOT_FOUND
    );
    // cluster.read(viewer)도 읽는다.
    let viewer = env.user("viewer", "viewer").await;
    assert_eq!(
        viewer.get("/security-groups/web/hits").await.0,
        StatusCode::OK
    );
}

/// 권한: viewer(`network.flows` 없음) 403. 폴더 a에만 operator인 사용자는 a1의 줄만 보고, 상대가 볼 수 없는 b1이면
/// `vm_hidden`(id·NIC 없음, 주소는 남김). b1을 직접 물으면 404.
#[tokio::test]
async fn flows_follow_network_flows_per_vm() {
    let (env, flows) = start().await;
    let admin = env.admin().await;
    let (a, a1, b1) = setup(&env, &admin).await;
    let at = now_ms() - 3_600_000;
    let mut r = rec(
        a1,
        1,
        "10.0.0.8",
        22,
        Verdict::Allow,
        RuleRef::DefaultIn,
        2,
        at,
    );
    r.peer_ref = Some(PeerRef {
        kind: PeerKind::Vm,
        id: Some(b1),
        nic: Some(1),
    });
    flows.push(r);
    flows.push(rec(
        b1,
        1,
        "10.0.0.9",
        443,
        Verdict::Allow,
        RuleRef::DefaultIn,
        5,
        at,
    ));

    let viewer = env.user("viewer", "viewer").await;
    assert_eq!(viewer.get("/flows").await.0, StatusCode::FORBIDDEN);
    assert_eq!(viewer.get("/flows/live").await.0, StatusCode::FORBIDDEN);
    let (_, body) = admin.get("/flows").await;
    assert_eq!(
        body["rows"][1]["peer_ref"],
        json!({ "kind": "vm", "id": b1, "nic": 1 }),
        "{body}"
    );

    let (status, user) = admin
        .post(
            "/users",
            json!({ "name": "alice", "password": "password-1", "role": "none" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{user}");
    let (status, grant) = admin
        .post(
            "/grants",
            json!({
                "principal": { "type": "user", "id": user["id"] },
                "role": { "type": "builtin", "role": "operator" },
                "target": { "type": "folder", "id": a },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{grant}");
    let alice = env.login("alice", "password-1").await;
    let (status, body) = alice.get("/flows?group_by=flow").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (counts(&body), &body["vms"]),
        (vec![2], &json!(1)),
        "{body}"
    );
    assert_eq!(
        body["rows"][0]["peer_ref"],
        json!({ "kind": "vm_hidden" }),
        "{body}"
    );
    assert_eq!(body["rows"][0]["peer"], "10.0.0.8/32");
    assert_eq!(alice.get("/flows?vm=b1").await.0, StatusCode::NOT_FOUND);
}

/// 섞인 판(어느 노드가 `flow-observe`를 모름): 흐름 읽기·맞은 수·`flow_denied` 규칙 만들기는 409 `cluster_upgrading`.
#[tokio::test]
async fn flows_wait_for_every_node() {
    let (env, _) = start().await;
    let admin = env.admin().await;
    let (status, body) = admin
        .post(
            "/security-groups",
            json!({ "name": "web", "spec": { "rules": [] } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.features.retain(|f| f != FLOW_OBSERVE);
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    for path in ["/flows", "/flows/live", "/security-groups/web/hits"] {
        let (s, b) = admin.get(path).await;
        assert_eq!(
            (s, b["code"].as_str()),
            (StatusCode::CONFLICT, Some("cluster_upgrading")),
            "{path} {b}"
        );
    }
    let (s, b) = admin
        .post(
            "/alert-rules",
            json!({ "name": "denied", "spec": { "condition": { "kind": "flow_denied" }, "severity": "warning", "targets": [] } }),
        )
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::CONFLICT, Some("cluster_upgrading")),
        "{b}"
    );
}

/// 경보 `flow_denied`: VM 노드가 수집기의 분 칸 셈으로 평가한다 — `min` 이상이면 참, 수집기가 없으면 값을 모름.
#[tokio::test]
async fn flow_denied_alerts_follow_the_collector() {
    let dir = tempfile::TempDir::new().unwrap();
    let book = orbivisor_api::AlertBook::open(dir.path().join("alerts"), "node1").unwrap();
    let flows = Arc::new(FakeFlows::default());
    let (b, f) = (book.clone(), flows.clone());
    let env = Env::start_with_state(move |s| {
        s.alerts = Some(b);
        s.flows = Some(f);
    })
    .await;
    let admin = env.admin().await;
    let (_, a1, _) = setup(&env, &admin).await;
    let (status, body) = admin
        .post(
            "/alert-rules",
            json!({ "name": "denied", "spec": { "condition": { "kind": "flow_denied", "min": 3 },
                    "vms": ["a1"], "severity": "warning", "targets": [] } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // a1을 이 노드에 둔다(VM 조건은 VM이 있는 노드가 평가).
    let mut vm = env
        .cluster
        .get::<orbivisor_types::vm::VmSpec>(a1)
        .unwrap()
        .unwrap();
    vm.status.node = Some(env.node);
    env.cluster
        .update_status::<orbivisor_types::vm::VmSpec>(a1, &vm.status)
        .await
        .unwrap();

    let clock = Arc::new(orbivisor_types::clock::ManualClock::new(now_ms()));
    let engine_state = {
        let mut s = orbivisor_api::AppState::new(
            env.cluster.clone(),
            env.node,
            env.hv.clone(),
            env.dir.path().join("uploads2"),
        );
        s.alerts = Some(book.clone());
        s.flows = Some(flows.clone());
        Arc::new(s)
    };
    let engine = orbivisor_api::AlertEngine::spawn(
        engine_state,
        orbivisor_api::AlertEngineConfig {
            tick: std::time::Duration::from_millis(20),
            resolve_after_ms: orbivisor_types::alert::RESOLVE_AFTER_MS,
            clock,
            sender: orbivisor_api::SenderConfig::default(),
            install_defaults: false,
        },
    );
    let wait = |want: Option<f64>| {
        let admin = &admin;
        async move {
            let deadline = tokio::time::Instant::now() + common::WAIT;
            loop {
                let (_, a) = admin.get("/alerts").await;
                let got = a["alerts"]
                    .as_array()
                    .unwrap()
                    .first()
                    .map(|x| x["value"].as_f64());
                if got == want.map(Some) || (want.is_none() && got.is_none()) {
                    return a;
                }
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "alerts never matched: {a}"
                );
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        }
    };
    // 수집기가 돌지 않음(값을 모름) → 경보 없음
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    wait(None).await;
    *flows.recent.lock().unwrap() = Some(HashMap::from([((a1, Verdict::Deny), 2)]));
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    wait(None).await;
    *flows.recent.lock().unwrap() = Some(HashMap::from([((a1, Verdict::Deny), 4)]));
    let a = wait(Some(4.0)).await;
    assert_eq!(a["alerts"][0]["rule_name"], "denied", "{a}");
    assert_eq!(a["alerts"][0]["subject"]["name"], "a1", "{a}");
    engine.shutdown().await;
}
