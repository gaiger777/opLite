//! 계획 184 라우터 BGP의 API: 기능 게이트(409 `cluster_upgrading`), 검사 400, 비밀번호 가림과 이어 쓰기, 권한(루트 `cluster.admin`),
//! 알리는 접두사, 감사.

mod common;

use common::Env;
use orbivisor_types::node::ROUTER_BGP;
use orbivisor_types::resource::Resource;
use orbivisor_types::router::RouterSpec;
use orbivisor_types::sdn::{SDN_NAME, SdnCentral, SdnPhase, SdnSpec, SdnStatus};
use reqwest::StatusCode;
use serde_json::{Value, json};

/// 세워진 SDN과 외부 네트워크 `ext`(172.24.4.0/24), 안쪽 `t1`
async fn sdn(env: &Env, admin: &common::Client) {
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
    for (name, spec) in [
        (
            "ext",
            json!({ "sdn": { "provider": { "physnet": "phys0" } },
                    "subnets": [{ "cidr": "172.24.4.0/24", "gateway": "172.24.4.1" }] }),
        ),
        (
            "t1",
            json!({ "sdn": {}, "subnets": [{ "cidr": "10.10.0.0/24" }] }),
        ),
    ] {
        let (status, body) = admin
            .post("/networks", json!({ "name": name, "spec": spec }))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
}

fn code(status: StatusCode, body: &Value, want_status: StatusCode, want: &str) {
    assert_eq!(status, want_status, "{body}");
    assert_eq!(body["code"], want, "{body}");
}

fn bgp(address: &str, asn: u32, password: Option<&str>) -> Value {
    let mut n = json!({ "address": address, "asn": asn });
    if let Some(p) = password {
        n["password"] = json!(p);
    }
    json!({ "asn": 65010, "neighbors": [n], "advertise": { "subnets": ["10.10.0.0/24"] } })
}

fn router(bgp: Option<Value>) -> Value {
    let mut spec = json!({ "external": { "network": "ext", "snat": false }, "interfaces": [{ "network": "t1" }] });
    if let Some(b) = bgp {
        spec["bgp"] = b;
    }
    json!({ "name": "r1", "spec": spec })
}

fn stored(env: &Env) -> Option<String> {
    let r = env
        .cluster
        .get_by_name::<RouterSpec>("r1")
        .unwrap()
        .unwrap();
    let n = r.spec.bgp?.neighbors.into_iter().next()?;
    n.password.map(|p| p.expose().to_string())
}

/// 옛 노드가 남았으면 켜지 못하고, 끄기는 된다.
#[tokio::test]
async fn bgp_needs_every_node() {
    let env = Env::start().await;
    let admin = env.admin().await;
    sdn(&env, &admin).await;
    env.without_feature(ROUTER_BGP).await;
    let on = bgp("172.24.4.1", 65000, None);
    let (status, body) = admin.post("/routers", router(Some(on.clone()))).await;
    code(status, &body, StatusCode::CONFLICT, "cluster_upgrading");
    let (status, body) = admin.post("/routers", router(None)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(body["spec"].get("bgp").is_none(), "{body}");
    let (status, body) = admin.patch("/routers/r1", json!({ "bgp": on }), None).await;
    code(status, &body, StatusCode::CONFLICT, "cluster_upgrading");
    let (status, body) = admin
        .patch("/routers/r1", json!({ "bgp": null }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// 비밀번호는 응답·감사에 나오지 않고, 가린 값을 되보내면 같은 상대의 것만 이어 쓴다.
#[tokio::test]
async fn the_password_stays_hidden_and_with_its_neighbor() {
    let env = Env::start().await;
    let admin = env.admin().await;
    sdn(&env, &admin).await;
    let (status, body) = admin
        .post(
            "/routers",
            router(Some(bgp("172.24.4.1", 65000, Some("********")))),
        )
        .await;
    code(status, &body, StatusCode::BAD_REQUEST, "invalid_router");
    let (status, made) = admin
        .post(
            "/routers",
            router(Some(bgp("172.24.4.1", 65000, Some("s3cret-1")))),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let (_, got) = admin.get("/routers/r1?live=false").await;
    let (_, list) = admin.get("/routers").await;
    let mut back = got["spec"]["bgp"].clone();
    assert_eq!(back["neighbors"][0]["password"], "********", "{got}");
    assert_eq!(got["advertised"], json!(["10.10.0.0/24"]), "{got}");

    back["neighbors"][0]["description"] = json!("tor-1");
    let (status, patched) = admin
        .patch("/routers/r1", json!({ "bgp": back }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{patched}");
    assert_eq!(stored(&env).as_deref(), Some("s3cret-1"));
    // 상대가 바뀌면 저장한 비밀번호를 넘기지 않는다.
    back["neighbors"][0]["address"] = json!("172.24.4.2");
    let (status, body) = admin
        .patch("/routers/r1", json!({ "bgp": back }), None)
        .await;
    code(status, &body, StatusCode::BAD_REQUEST, "invalid_router");
    assert_eq!(stored(&env).as_deref(), Some("s3cret-1"));

    env.audit_written().await;
    let (_, audit) = admin
        .get(&format!("/audit?since=0&until={}", u64::MAX / 2))
        .await;
    let audit = audit.to_string();
    assert!(audit.contains("neighbors 172.24.4.1 AS65000"), "{audit}");
    for text in [&made, &got, &list, &patched] {
        assert!(!text.to_string().contains("s3cret"), "{text}");
    }
    assert!(!audit.contains("s3cret"), "{audit}");
}

/// 이웃은 외부 서브넷 안의 다른 장비여야 한다. 관리자가 적은 접두사만 알리므로, 네트워크의 서브넷을 바꿔도 새 주소는 알리지 않는다.
#[tokio::test]
async fn neighbors_and_advertised_subnets_are_checked() {
    let env = Env::start().await;
    let admin = env.admin().await;
    sdn(&env, &admin).await;
    let (status, body) = admin
        .post("/routers", router(Some(bgp("172.24.4.1", 65000, None))))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let own = body["spec"]["external"]["ips"][0].as_str().unwrap();
    for (address, why) in [
        ("192.168.9.9", "not in a subnet of the external network"),
        (own, "the router's own address"),
    ] {
        let (status, body) = admin
            .patch(
                "/routers/r1",
                json!({ "bgp": bgp(address, 65000, None) }),
                None,
            )
            .await;
        code(status, &body, StatusCode::BAD_REQUEST, "invalid_router");
        assert!(body["message"].as_str().unwrap().contains(why), "{body}");
    }
    let mut other = bgp("172.24.4.1", 65000, None);
    other["advertise"]["subnets"] = json!(["10.0.5.0/24"]);
    let (status, body) = admin
        .patch("/routers/r1", json!({ "bgp": other }), None)
        .await;
    code(status, &body, StatusCode::BAD_REQUEST, "invalid_router");
    let (_, r) = admin.get("/routers/r1?live=false").await;
    assert_eq!(r["advertised"], json!(["10.10.0.0/24"]), "{r}");
    let (status, body) = admin
        .patch(
            "/networks/t1",
            json!({ "subnets": [{ "cidr": "10.0.5.0/24" }] }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, r) = admin.get("/routers/r1?live=false").await;
    assert!(r["advertised"].is_null(), "{r}");
}

/// 폴더 관리자는 자기 라우터의 BGP를 켜지도 바꾸지도 끄지도 못한다. 다른 칸은 바꾼다.
#[tokio::test]
async fn only_the_cluster_admin_changes_bgp() {
    let env = Env::start().await;
    let admin = env.admin().await;
    sdn(&env, &admin).await;
    let (status, folder) = admin
        .post("/folders", json!({ "name": "tenant", "kind": "network" }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{folder}");
    let (status, role) = admin
        .post(
            "/access-roles",
            json!({ "name": "netops", "privileges": ["network.config", "network.assign", "system.read"] }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{role}");
    let (status, user) = admin
        .post(
            "/users",
            json!({ "name": "alice", "password": "password-1", "role": "none" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{user}");
    let (status, body) = admin
        .post(
            "/grants",
            json!({ "principal": { "type": "user", "id": user["id"] },
                    "role": { "type": "custom", "id": role["id"] },
                    "target": { "type": "folder", "id": folder["id"] } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let alice = env.login("alice", "password-1").await;
    let on = bgp("172.24.4.1", 65000, None);
    let mut mine = router(Some(json!({ "asn": 65010,
        "neighbors": [{ "address": "172.24.4.1", "asn": 65000 }] })));
    mine["spec"]["folder"] = folder["id"].clone();
    mine["spec"]["interfaces"] = json!([]);
    // 같은 서브넷의 다른 물리망
    let ext2 = json!({ "name": "ext2", "spec": { "folder": folder["id"],
        "sdn": { "provider": { "physnet": "phys0", "vlan": 7 } },
        "subnets": [{ "cidr": "172.24.4.0/24", "gateway": "172.24.4.1" }] } });
    let (status, body) = admin.post("/networks", ext2).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = alice.post("/routers", mine.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = admin.post("/routers", mine).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let secret = json!({ "asn": 65010,
        "neighbors": [{ "address": "172.24.4.1", "asn": 65000, "password": "s3cret-1" }] });
    let (status, body) = admin
        .patch("/routers/r1", json!({ "bgp": secret }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // 맞는 비밀번호를 주어도 틀린 것과 답이 같다.
    for req in [
        json!({ "bgp": on }),
        json!({ "bgp": null }),
        json!({ "bgp": secret }),
        json!({ "external": { "network": "ext2" } }),
    ] {
        let (status, body) = alice.patch("/routers/r1", req, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    }
    let (_, r) = alice.get("/routers/r1?live=false").await;
    let shown = json!({ "bgp": r["spec"]["bgp"] });
    let (status, body) = alice.patch("/routers/r1", shown, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(stored(&env).as_deref(), Some("s3cret-1"));
    let (status, body) = alice
        .patch("/routers/r1", json!({ "description": "edge" }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// 라우터 보기는 온라인인 게이트웨이 노드가 알린 세션을 보이고, 뺀 이웃과 BGP를 끈 뒤의 남은 보고는 보이지 않는다.
#[tokio::test]
async fn the_view_shows_the_gateway_nodes_sessions() {
    use orbivisor_types::node::NodeSpec;
    use orbivisor_types::router::bgp::{BgpSession, NodeBgp};
    let env = Env::start().await;
    let admin = env.admin().await;
    sdn(&env, &admin).await;
    let on = bgp("172.24.4.1", 65000, None);
    let (status, body) = admin.post("/routers", router(Some(on))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, r) = admin.get("/routers/r1?live=false").await;
    assert!(r["bgp_state"].is_null(), "{r}");
    let session = |ip: &str| BgpSession {
        neighbor: ip.parse().unwrap(),
        established: true,
        since: 1_790_000_000,
        received: 1,
        sent: 2,
    };
    let mut node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    node.status.bgp = vec![NodeBgp {
        router: r["id"].as_str().unwrap().parse().unwrap(),
        sessions: vec![session("172.24.4.1"), session("172.24.4.9")],
        error: None,
    }];
    env.cluster
        .update_status::<NodeSpec>(env.node, &node.status)
        .await
        .unwrap();
    let (_, r) = admin.get("/routers/r1?live=false").await;
    assert_eq!(
        r["bgp_state"],
        json!({ "node": node.name, "sessions": [{ "neighbor": "172.24.4.1", "established": true,
                "since": 1_790_000_000, "received": 1, "sent": 2 }] })
    );
    let (status, r) = admin
        .patch("/routers/r1", json!({ "bgp": null }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{r}");
    let (_, r) = admin.get("/routers/r1?live=false").await;
    assert!(r["bgp_state"].is_null(), "{r}");
}
