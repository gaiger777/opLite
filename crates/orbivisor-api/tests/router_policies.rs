//! 계획 139-3 라우터 정책 API: 기능 게이트(409 `cluster_upgrading`, SDN 확인보다 먼저), 만들기·바꾸기·빼기와 저장 모양, 검사
//! 400, 권한(정책을 바꾸면 모든 인터페이스 네트워크의 `network.config`), 네트워크 주인의 떼기가 그 네트워크 정책을 함께 뺌, 감사.

mod common;

use common::Env;
use orbivisor_types::node::ROUTER_POLICIES;
use orbivisor_types::resource::Resource;
use orbivisor_types::sdn::{SDN_NAME, SdnCentral, SdnPhase, SdnSpec, SdnStatus};
use reqwest::StatusCode;
use serde_json::{Value, json};

/// 세워진 SDN을 저장소에 바로 둔다.
async fn ready_sdn(env: &Env) {
    let mut sdn = Resource::new(SDN_NAME, SdnSpec::default());
    sdn.status = SdnStatus {
        phase: SdnPhase::Ready,
        centrals: vec![SdnCentral {
            node: env.node,
            address: "127.0.0.1".parse().unwrap(),
        }],
        init_node: Some(env.node),
        ..SdnStatus::default()
    };
    env.cluster.create(&sdn).await.unwrap();
}

fn code(status: StatusCode, body: &Value, want_status: StatusCode, want: &str) {
    assert_eq!(status, want_status, "{body}");
    assert_eq!(body["code"], want, "{body}");
}

async fn network(admin: &common::Client, name: &str, cidr: &str, folder: Option<&Value>) {
    let mut spec = json!({ "sdn": {}, "subnets": [{ "cidr": cidr }] });
    if let Some(f) = folder {
        spec["folder"] = f.clone();
    }
    let (status, body) = admin
        .post("/networks", json!({ "name": name, "spec": spec }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

fn chain() -> Value {
    json!([
        { "priority": 100, "from_network": "t1", "destination": "0.0.0.0/0",
          "action": { "type": "reroute", "nexthop": "10.30.0.5" }, "description": "방화벽" },
        { "priority": 50, "protocol": "tcp", "ports": "23", "action": { "type": "drop" } }
    ])
}

/// 옛 노드가 남았으면 정책이 든 요청은 SDN 확인·검증보다 먼저 409 `cluster_upgrading`이다. 정책 없는 요청은 그대로다.
#[tokio::test]
async fn policies_need_every_node() {
    let env = Env::start().await;
    let admin = env.admin().await;
    env.without_feature(ROUTER_POLICIES).await;
    let with_policy = json!({ "name": "r1", "spec": { "policies": [
        { "priority": 1, "protocol": "tcp", "action": { "type": "drop" } }] } });
    // SDN이 없어도 판 확인이 먼저다.
    let (status, body) = admin.post("/routers", with_policy.clone()).await;
    code(status, &body, StatusCode::CONFLICT, "cluster_upgrading");
    ready_sdn(&env).await;
    let (status, body) = admin.post("/routers", with_policy).await;
    code(status, &body, StatusCode::CONFLICT, "cluster_upgrading");
    let (status, body) = admin
        .post("/routers", json!({ "name": "r1", "spec": {} }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(body["spec"].get("policies").is_none(), "{body}");
    let (status, body) = admin
        .patch(
            "/routers/r1",
            json!({ "policies": [{ "priority": 1, "protocol": "tcp", "action": { "type": "drop" } }] }),
            None,
        )
        .await;
    code(status, &body, StatusCode::CONFLICT, "cluster_upgrading");
    // 빈 목록(빼기)은 옛 노드도 읽는 모양이라 받는다.
    let (status, body) = admin
        .patch("/routers/r1", json!({ "policies": [] }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// 만들기·바꾸기·빼기와 검사(400 `invalid_router`), 감사
#[tokio::test]
async fn policies_are_written_and_checked() {
    let env = Env::start().await;
    let admin = env.admin().await;
    ready_sdn(&env).await;
    network(&admin, "t1", "10.10.0.0/24", None).await;
    network(&admin, "svc1", "10.30.0.0/24", None).await;
    let (status, body) = admin
        .post(
            "/routers",
            json!({ "name": "r1", "spec": {
                "interfaces": [{ "network": "t1" }, { "network": "svc1" }], "policies": chain() } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["spec"]["policies"], chain(), "{body}");

    let bad = |policy: Value| json!({ "policies": [policy] });
    for (req, why) in [
        (
            bad(json!({ "priority": 1, "destination": "0.0.0.0/0",
                "action": { "type": "reroute", "nexthop": "192.168.9.9" } })),
            "not in a subnet attached",
        ),
        (
            bad(json!({ "priority": 1, "from_network": "t9", "action": { "type": "drop" } })),
            "not an interface",
        ),
        (
            bad(json!({ "priority": 1, "action": { "type": "drop" } })),
            "at least one condition",
        ),
        (
            json!({ "policies": [
                { "priority": 7, "protocol": "tcp", "action": { "type": "drop" } },
                { "priority": 7, "protocol": "udp", "action": { "type": "drop" } }] }),
            "given twice",
        ),
    ] {
        let (status, body) = admin.patch("/routers/r1", req.clone(), None).await;
        code(status, &body, StatusCode::BAD_REQUEST, "invalid_router");
        assert!(
            body["message"].as_str().unwrap().contains(why),
            "{req}: {body}"
        );
    }
    // OVN 조건식은 받지 않는다(모르는 칸).
    let (status, body) = admin
        .patch(
            "/routers/r1",
            bad(json!({ "priority": 1, "match": "1 == 1", "action": { "type": "drop" } })),
            None,
        )
        .await;
    assert!(status.is_client_error(), "{body}");

    // 인터페이스를 빼면 그 네트워크를 가리키는 정책이 있어 400(먼저 정책을 뺀다).
    let (status, body) = admin
        .patch(
            "/routers/r1",
            json!({ "interfaces": [{ "network": "svc1" }] }),
            None,
        )
        .await;
    code(status, &body, StatusCode::BAD_REQUEST, "invalid_router");

    let (status, body) = admin
        .patch("/routers/r1", json!({ "policies": [chain()[1]] }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, got) = admin.get("/routers/r1?live=false").await;
    assert_eq!(got["spec"]["policies"], json!([chain()[1]]), "{got}");
    let (status, body) = admin
        .patch("/routers/r1", json!({ "policies": [] }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["spec"].get("policies").is_none(), "{body}");

    env.audit_written().await;
    let (_, audit) = admin
        .get(&format!("/audit?since=0&until={}", u64::MAX / 2))
        .await;
    let details: Vec<String> = audit["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["detail"].as_str().map(str::to_string))
        .collect();
    assert!(
        details.iter().any(|d| d.contains("--policies 2")),
        "{details:?}"
    );
    assert!(
        details.iter().any(|d| d == "router policies r1 (0)"),
        "{details:?}"
    );
}

/// 정책은 그 라우터의 모든 인터페이스 네트워크의 길을 바꾸므로 그 네트워크들 모두의 `network.config`가 있어야 한다. 네트워크
/// 주인이 자기 네트워크를 떼면 그 네트워크에서 들어온 것을 고르던 정책도 빠진다.
#[tokio::test]
async fn policies_need_every_interface_network() {
    let env = Env::start().await;
    let admin = env.admin().await;
    ready_sdn(&env).await;
    let mut folders = Vec::new();
    for name in ["tenant-a", "tenant-b"] {
        let (status, f) = admin
            .post("/folders", json!({ "name": name, "kind": "network" }))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{f}");
        folders.push(f["id"].clone());
    }
    network(&admin, "a-net", "10.10.0.0/24", Some(&folders[0])).await;
    network(&admin, "b-net", "10.30.0.0/24", Some(&folders[1])).await;
    let (status, role) = admin
        .post(
            "/access-roles",
            json!({ "name": "netops", "privileges": ["network.config", "network.assign", "system.read"] }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{role}");
    let mut clients = Vec::new();
    for (name, folder) in [("alice", &folders[0]), ("bob", &folders[1])] {
        let (status, user) = admin
            .post(
                "/users",
                json!({ "name": name, "password": "password-1", "role": "none" }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{user}");
        let (status, body) = admin
            .post(
                "/grants",
                json!({
                    "principal": { "type": "user", "id": user["id"] },
                    "role": { "type": "custom", "id": role["id"] },
                    "target": { "type": "folder", "id": folder },
                }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        clients.push(env.login(name, "password-1").await);
    }
    let (alice, bob) = (&clients[0], &clients[1]);
    let (status, body) = alice
        .post(
            "/routers",
            json!({ "name": "r-a", "spec": { "folder": folders[0], "interfaces": [{ "network": "a-net" }] } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // 관리자가 b-net을 alice의 라우터에 잇고 b-net에서 온 것을 돌리는 정책을 둔다.
    let (status, body) = admin
        .patch(
            "/routers/r-a",
            json!({ "interfaces": [{ "network": "a-net" }, { "network": "b-net" }],
                    "policies": [{ "priority": 10, "from_network": "b-net", "destination": "0.0.0.0/0",
                                   "action": { "type": "reroute", "nexthop": "10.10.0.5" } }] }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // alice는 b-net의 network.config가 없다(읽지도 못한다 — 404, 남의 네트워크 이름을 알리지 않는 규약): 정책을 바꾸지
    // 못한다(설명은 바꾼다).
    let (status, body) = alice
        .patch("/routers/r-a", json!({ "policies": [] }), None)
        .await;
    code(status, &body, StatusCode::NOT_FOUND, "not_found");
    let (status, body) = alice
        .patch("/routers/r-a", json!({ "description": "edge" }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // bob(b-net 주인)이 자기 네트워크를 떼면 b-net 정책이 함께 빠진다.
    let (status, body) = bob.delete("/networks/b-net/router").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (_, got) = admin.get("/routers/r-a?live=false").await;
    assert_eq!(
        got["spec"]["interfaces"],
        json!([{ "network": "a-net" }]),
        "{got}"
    );
    assert!(got["spec"].get("policies").is_none(), "{got}");
}
