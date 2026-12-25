//! Orbivisor MCP 서버(계획 125-2): `POST /api/v1/mcp`. 꺼짐이 기본, API 토큰만(쿠키 401), 다른 출처 403, 몸 상한 413,
//! 토큰마다 분당 120(429), JSON-RPC(initialize·ping·tools/list·tools/call·알림 202·오류 코드), 도구는 토큰 주인의 권한,
//! 쓰기는 제안만 — 제안은 토큰 없는 새 대화에 두어 그 토큰은 승인하지 못하고 웹 세션이 승인한다. 요청마다 감사 줄.

mod common;

use std::sync::Arc;

use common::{ADMIN_PASSWORD, Client, Env, FakeStorage, vm_request};
use orbivisor_types::node::AI_MCP_SERVER;
use reqwest::StatusCode;
use serde_json::{Value, json};

/// 도우미는 꺼 둔 채 MCP 서버만 켠다.
async fn start() -> (Env, Client) {
    let mut env = Env::start().await;
    env.stop_runner().await;
    env.start_runner_with(Arc::new(FakeStorage::default()))
        .await;
    let admin = env.admin().await;
    let (status, vm) = admin.post("/vms", vm_request("web")).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    admin.act("web", "start").await;
    (env, admin)
}

async fn settings(admin: &Client, body: Value) {
    let (status, view) = admin.put("/ai/settings", body, None).await;
    assert_eq!(status, StatusCode::OK, "{view}");
}

/// MCP 요청 하나(토큰 클라이언트면 Bearer)
async fn rpc(client: &Client, message: Value) -> (StatusCode, Value) {
    client.post("/mcp", message).await
}

async fn call(client: &Client, id: u64, method: &str, params: Value) -> Value {
    let (status, body) = rpc(
        client,
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["jsonrpc"], "2.0", "{body}");
    assert_eq!(body["id"], id, "{body}");
    body
}

fn tool_names(list: &Value) -> Vec<String> {
    list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect()
}

async fn cookie(env: &Env, user: &str, password: &str) -> Client {
    let login = reqwest::Client::new()
        .post(format!("{}/api/v1/auth/login", env.base))
        .json(&json!({ "username": user, "password": password }))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = login.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("cookie", cookie.parse().unwrap());
    Client {
        base: env.base.clone(),
        http: reqwest::Client::builder()
            .default_headers(headers)
            .build()
            .unwrap(),
        token: None,
    }
}

/// 꺼짐이 기본이고, 켜면 토큰으로만 읽기 도구를 그 주인의 권한으로 부른다. 프로토콜 오류는 JSON-RPC 오류로.
#[tokio::test]
async fn the_mcp_server_is_off_by_default_and_reads_with_the_token() {
    let (env, admin) = start().await;
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });
    let (status, body) = rpc(&admin, ping.clone()).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["code"], "mcp_disabled");

    settings(&admin, json!({ "mcp_server": true })).await;
    let (_, view) = admin.get("/ai/settings").await;
    assert_eq!(view["mcp_server"], true, "{view}");
    assert_eq!(view["enabled"], false, "{view}");

    // 쿠키(세션)는 받지 않는다 — 브라우저가 대신 부르는 길이 없다.
    let session = cookie(&env, "admin", ADMIN_PASSWORD).await;
    let (status, body) = rpc(&session, ping.clone()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["code"], "mcp_token_required");
    // 다른 출처의 브라우저 요청은 403
    let (status, body) = admin
        .send(
            admin
                .http
                .post(format!("{}/api/v1/mcp", admin.base))
                .bearer_auth(admin.token.as_ref().unwrap())
                .header("origin", "https://evil.example")
                .json(&ping),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "mcp_origin");
    // 인증 없이는 401
    let (status, _) = admin
        .send(
            reqwest::Client::new()
                .post(format!("{}/api/v1/mcp", admin.base))
                .json(&ping),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // initialize: 아는 판은 그대로, 모르는 판은 기본 판
    let init = call(
        &admin,
        1,
        "initialize",
        json!({ "protocolVersion": "2025-03-26", "capabilities": {},
                "clientInfo": { "name": "test", "version": "1" } }),
    )
    .await;
    assert_eq!(init["result"]["protocolVersion"], "2025-03-26", "{init}");
    assert_eq!(init["result"]["serverInfo"]["name"], "orbivisor");
    assert!(init["result"]["capabilities"]["tools"].is_object());
    let init = call(
        &admin,
        2,
        "initialize",
        json!({ "protocolVersion": "1999-01-01" }),
    )
    .await;
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18", "{init}");
    // 알림은 202, 몸 없음
    let (status, _) = rpc(
        &admin,
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(
        call(&admin, 3, "ping", json!({})).await["result"],
        json!({})
    );

    // 도구 목록: 읽기 도구만(도우미가 꺼져 있으니 제안 도구도 없다), 감사 기록 묶음은 기본에서 빠져 있다.
    let list = call(&admin, 4, "tools/list", json!({})).await;
    let names = tool_names(&list);
    assert!(names.contains(&"cluster_overview".to_string()), "{names:?}");
    assert!(names.contains(&"get_object".to_string()), "{names:?}");
    assert!(!names.contains(&"propose_change".to_string()), "{names:?}");
    assert!(!names.contains(&"audit_search".to_string()), "{names:?}");
    let first = &list["result"]["tools"][0];
    assert_eq!(first["inputSchema"]["type"], "object", "{first}");
    assert_eq!(first["annotations"]["readOnlyHint"], true, "{first}");

    // 도구 부르기: 그 토큰의 권한으로 읽은 자료가 글 하나로
    let got = call(
        &admin,
        5,
        "tools/call",
        json!({ "name": "get_object", "arguments": { "kind": "vm", "name": "web" } }),
    )
    .await;
    assert_eq!(got["result"]["isError"], false, "{got}");
    let text = got["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("web"), "{text}");
    // 목록 도구도 글 하나 — 바깥 클라이언트는 근거 표를 그리지 않으므로 `table_shown`이 없다(계획 146)
    let got = call(
        &admin,
        11,
        "tools/call",
        json!({ "name": "find_objects", "arguments": { "kinds": ["vm"] } }),
    )
    .await;
    assert_eq!(got["result"]["isError"], false, "{got}");
    let text = got["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("web") && !text.contains("table_shown"),
        "{text}"
    );
    // 없는 VM은 도구 오류(isError), 모르는 도구·잘못된 인자는 JSON-RPC 오류
    let got = call(
        &admin,
        6,
        "tools/call",
        json!({ "name": "get_object", "arguments": { "kind": "vm", "name": "nope" } }),
    )
    .await;
    assert_eq!(got["result"]["isError"], true, "{got}");
    let got = call(&admin, 7, "tools/call", json!({ "name": "rm_rf" })).await;
    assert_eq!(got["error"]["code"], -32602, "{got}");
    let got = call(
        &admin,
        8,
        "tools/call",
        json!({ "name": "propose_change", "arguments": {} }),
    )
    .await;
    assert_eq!(got["error"]["code"], -32602, "{got}");
    let got = call(
        &admin,
        9,
        "tools/call",
        json!({ "name": "get_object", "arguments": "web" }),
    )
    .await;
    assert_eq!(got["error"]["code"], -32602, "{got}");
    assert_eq!(
        call(&admin, 10, "resources/list", json!({})).await["error"]["code"],
        -32601
    );

    // 프로토콜 오류
    let (status, body) = admin
        .send(
            admin
                .http
                .post(format!("{}/api/v1/mcp", admin.base))
                .bearer_auth(admin.token.as_ref().unwrap())
                .header("content-type", "application/json")
                .body("{not json"),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["error"]["code"], -32700, "{body}");
    let (_, body) = rpc(&admin, json!([ping])).await;
    assert_eq!(body["error"]["code"], -32600, "{body}");
    // 몸 상한
    let big = json!({ "jsonrpc": "2.0", "id": 11, "method": "ping",
                      "params": { "pad": "x".repeat(300 << 10) } });
    let (status, body) = rpc(&admin, big).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{body}");

    // 감사: 요청마다 한 줄, 무엇을 불렀나가 detail에
    env.audit_written().await;
    let (_, audit) = admin.get("/audit?limit=100").await;
    let audit = audit.to_string();
    assert!(
        audit.contains("mcp tools/call tool=get_object status=ok"),
        "{audit}"
    );
    assert!(audit.contains("mcp initialize"), "{audit}");

    // 끄면 다시 404
    settings(&admin, json!({ "mcp_server": false })).await;
    let (status, body) = rpc(&admin, ping).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// 쓰기는 제안만: 도우미가 켜져 있으면 `propose_change`가 보이고, 제안은 토큰 없는 새 대화에 놓인다. MCP 토큰은 그 제안을
/// 보지도 승인하지도 못하고, 웹 세션이 승인해야 적용된다. 권한 밖의 일은 제안도 되지 않는다.
#[tokio::test]
async fn writes_only_become_proposals_that_a_person_approves() {
    let (env, admin) = start().await;
    // 도우미를 켠다(모델은 부르지 않는다 — 닿지 않는 로컬 주소).
    settings(
        &admin,
        json!({ "enabled": true, "mcp_server": true, "provider": "openai_compatible",
                "base_url": "http://127.0.0.1:9/v1", "allow_http": true, "model": "qwen3:30b",
                "tools": ["inventory", "metrics", "audit", "proposals"] }),
    )
    .await;
    let list = call(&admin, 1, "tools/list", json!({})).await;
    let names = tool_names(&list);
    assert!(names.contains(&"propose_change".to_string()), "{names:?}");
    assert!(names.contains(&"audit_search".to_string()), "{names:?}");
    let propose = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "propose_change")
        .unwrap()
        .clone();
    assert_eq!(propose["annotations"]["readOnlyHint"], false);

    let tasks_before = admin.get("/tasks").await.1["items"]
        .as_array()
        .unwrap()
        .len();
    let got = call(
        &admin,
        2,
        "tools/call",
        json!({ "name": "propose_change",
                "arguments": { "kind": "vm_action", "vm": "web", "action": "reboot" } }),
    )
    .await;
    assert_eq!(got["result"]["isError"], false, "{got}");
    let first: Value =
        serde_json::from_str(got["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let id = first["proposal"]
        .as_str()
        .unwrap_or_else(|| panic!("a proposal id: {first}"))
        .to_string();
    let note = got["result"]["content"][1]["text"].as_str().unwrap();
    assert!(note.contains("approve"), "{note}");
    // 아무것도 하지 않았다.
    let tasks_after = admin.get("/tasks").await.1["items"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(tasks_before, tasks_after);

    // MCP 토큰은 그 제안을 보지도 승인하지도 못한다.
    let (status, _) = admin.get(&format!("/ai/proposals/{id}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = admin
        .post(
            &format!("/ai/proposals/{id}/approve"),
            json!({ "preview_hash": "x" }),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // 같은 사용자의 웹 세션에는 "MCP: …" 대화와 제안 카드가 있고, 승인하면 적용된다.
    let session = cookie(&env, "admin", ADMIN_PASSWORD).await;
    let (status, list) = session.get("/ai/conversations").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let conversation = list["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["title"].as_str().unwrap_or_default().starts_with("MCP: "))
        .unwrap_or_else(|| panic!("an MCP conversation: {list}"))
        .clone();
    assert_eq!(conversation["created_by"], "session", "{conversation}");
    let (status, card) = session.get(&format!("/ai/proposals/{id}")).await;
    assert_eq!(status, StatusCode::OK, "{card}");
    assert_eq!(card["state"], "pending");
    let (status, done) = session
        .post(
            &format!("/ai/proposals/{id}/approve"),
            json!({ "preview_hash": card["preview_hash"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{done}");

    // `assistant.use`가 없는 사용자(viewer)는 403.
    let vera = env.user("vera", "viewer").await;
    let (status, _) = rpc(
        &vera,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // 읽기만 하는 범위 토큰: 감사 기록 도구는 목록에 없고(admin 전용), 바꾸기는 제안도 되지 않는다.
    let (status, token) = admin
        .post(
            "/tokens",
            json!({ "name": "mcp-read", "scope": {
                "privileges": ["assistant.use", "system.read", "cluster.read"],
                "targets": [{ "type": "root" }],
            } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{token}");
    let reader = Client {
        base: admin.base.clone(),
        http: reqwest::Client::new(),
        token: Some(token["secret"].as_str().unwrap().to_string()),
    };
    let list = call(&reader, 3, "tools/list", json!({})).await;
    let names = tool_names(&list);
    assert!(!names.contains(&"audit_search".to_string()), "{names:?}");
    let got = call(
        &reader,
        4,
        "tools/call",
        json!({ "name": "propose_change",
                "arguments": { "kind": "vm_action", "vm": "web", "action": "reboot" } }),
    )
    .await;
    assert_eq!(got["result"]["isError"], true, "{got}");
}

/// 토큰마다 분당 120번. 넘으면 429, 다른 토큰은 그대로.
#[tokio::test]
async fn each_token_is_rate_limited() {
    let (env, admin) = start().await;
    settings(&admin, json!({ "mcp_server": true })).await;
    for i in 0..120 {
        let (status, body) = rpc(
            &admin,
            json!({ "jsonrpc": "2.0", "id": i, "method": "ping" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{i}: {body}");
    }
    let (status, body) = rpc(
        &admin,
        json!({ "jsonrpc": "2.0", "id": 0, "method": "ping" }),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["code"], "mcp_rate_limited");
    let other = env.admin().await;
    assert_eq!(
        call(&other, 1, "ping", json!({})).await["result"],
        json!({})
    );
}

/// 섞인 판: 옛 노드가 있으면 켜지 못한다(409).
#[tokio::test]
async fn a_mixed_cluster_cannot_turn_it_on() {
    let env = Env::start().await;
    let admin = env.admin().await;
    env.without_feature(AI_MCP_SERVER).await;
    let (status, body) = admin
        .put("/ai/settings", json!({ "mcp_server": true }), None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading");
}

/// 계획 151-4: 감사 기록 도구는 `audit.read`가 있을 때만 보인다(도우미를 쓰는 operator에게 루트 `auditor`를 더 주면 보인다).
#[tokio::test]
async fn the_audit_tool_follows_audit_read() {
    let (env, admin) = start().await;
    settings(
        &admin,
        json!({ "mcp_server": true, "tools": ["inventory", "audit"] }),
    )
    .await;
    let op = env.user("olga", "operator").await;
    let list = call(&op, 1, "tools/list", json!({})).await;
    let names = tool_names(&list);
    assert!(!names.contains(&"audit_search".to_string()), "{names:?}");
    let id = env
        .cluster
        .get_by_name::<orbivisor_types::auth::UserSpec>("olga")
        .unwrap()
        .unwrap()
        .id;
    let (status, body) = admin
        .post(
            "/grants",
            json!({ "principal": { "type": "user", "id": id },
                    "role": { "type": "builtin", "role": "auditor" }, "target": { "type": "root" } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let list = call(&op, 2, "tools/list", json!({})).await;
    let names = tool_names(&list);
    assert!(names.contains(&"audit_search".to_string()), "{names:?}");
    let got = call(
        &op,
        3,
        "tools/call",
        json!({ "name": "audit_search", "arguments": {} }),
    )
    .await;
    assert_eq!(got["result"]["isError"], false, "{got}");
}
