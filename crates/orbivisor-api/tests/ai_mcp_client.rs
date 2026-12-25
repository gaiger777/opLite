//! 도우미를 MCP 클라이언트로(계획 125-3): 가짜 모델(`common/openai.rs`)과 가짜 바깥 MCP 서버(`common/mcp.rs` — 위키 흉내)로
//! 본다. 진짜 네트워크는 없다. 허용 목록의 도구만 모델에 보이고, 나가는 인자는 비밀·IP가 가려지며, 결과는 믿지 않는 자료로
//! 감싸이고, 그 뒤의 제안에는 경고가 붙는다. 비밀은 쓰기 전용(주소를 바꾸면 다시), 연결 시험, 닿지 않는 서버, 섞인 판 409.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::mcp::{FakeMcp, INJECTION};
use common::openai::{FakeOpenAi, MODEL, Reply};
use common::{Client, Env, FakeStorage, WAIT, vm_request};
use orbivisor_types::node::AI_MCP_CLIENT;
use reqwest::StatusCode;
use serde_json::{Value, json};

const SECRET: &str = "Bearer wiki-t0ken-s3cret";

async fn start() -> (Env, Client, FakeOpenAi, FakeMcp) {
    let mut env = Env::start().await;
    env.stop_runner().await;
    env.start_runner_with(Arc::new(FakeStorage::default()))
        .await;
    let admin = env.admin().await;
    let (status, vm) = admin.post("/vms", vm_request("web")).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    admin.act("web", "start").await;
    (
        env,
        admin,
        FakeOpenAi::start().await,
        FakeMcp::start().await,
    )
}

fn settings(fake: &FakeOpenAi, wiki: &FakeMcp, more: Value) -> Value {
    let mut body = json!({
        "enabled": true, "provider": "openai_compatible", "base_url": fake.base_url,
        "allow_http": true, "model": MODEL,
        "redaction": { "ip": true, "mac": true, "users": false, "names": false, "free_text": "keep" },
        "mcp_servers": [{ "name": "wiki", "url": wiki.url, "allow_http": true,
                          "tools": ["search", "page"] }],
        "mcp_secrets": { "wiki": SECRET },
    });
    for (key, value) in more.as_object().unwrap() {
        body[key] = value.clone();
    }
    body
}

async fn put(admin: &Client, body: Value) -> (StatusCode, Value) {
    admin.put("/ai/settings", body, None).await
}

async fn ask(client: &Client, question: &str) -> Value {
    let (status, got) = client
        .post("/ai/conversations", json!({ "question": question }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{got}");
    let id = got["id"].as_str().unwrap().to_string();
    let start = Instant::now();
    loop {
        let (status, view) = client.get(&format!("/ai/conversations/{id}")).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        if view["running"] == false {
            return view;
        }
        assert!(start.elapsed() < WAIT, "the turn did not finish: {view}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn events(view: &Value) -> Vec<Value> {
    view["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["event"].clone())
        .collect()
}

/// 허용한 도구만 보이고, 나가는 인자는 가려지고, 결과는 믿지 않는 자료로 감싸이며, 바깥 결과를 본 대화의 제안에는 경고가 붙는다.
#[tokio::test]
async fn external_tools_are_allowlisted_masked_wrapped_and_warned() {
    let (_env, admin, fake, wiki) = start().await;
    let (status, view) = put(&admin, settings(&fake, &wiki, json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["mcp_secrets_set"], json!(["wiki"]));
    assert!(view.get("mcp_secrets").is_none(), "{view}");
    assert!(!view.to_string().contains("s3cret"), "{view}");

    fake.push(Reply::tools(&[(
        "c1",
        "wiki__search",
        json!({ "query": "restart runbook for 10.1.2.3", "password": "hunter2" }),
    )]));
    fake.push(Reply::tools(&[(
        "c2",
        "propose_change",
        json!({ "kind": "vm_action", "vm": "web", "action": "reboot" }),
    )]));
    fake.push(Reply::text("위키의 절차대로 web 재시작을 제안했습니다."));
    let view = ask(&admin, "위키에서 재시작 절차를 찾아 web에 적용해 줘").await;
    let all = events(&view);
    assert!(all.iter().all(|e| e["type"] != "error"), "{all:?}");

    // 모델에 보인 도구: 허용 목록의 것만(`delete_everything` 없음), 스키마가 객체가 아니면 빈 객체, 설명은 짧게
    let sent = fake.requests();
    assert_eq!(sent.len(), 3, "{sent:?}");
    let tools = sent[0].body["tools"].as_array().unwrap();
    let names: Vec<&str> = tools
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"wiki__search"), "{names:?}");
    assert!(names.contains(&"wiki__page"), "{names:?}");
    assert!(
        !names.iter().any(|n| n.contains("delete_everything")),
        "{names:?}"
    );
    let search = tools
        .iter()
        .find(|t| t["function"]["name"] == "wiki__search")
        .unwrap();
    assert!(
        search["function"]["description"].as_str().unwrap().len() < 650,
        "{search}"
    );
    let page = tools
        .iter()
        .find(|t| t["function"]["name"] == "wiki__page")
        .unwrap();
    assert_eq!(page["function"]["parameters"], json!({ "type": "object" }));
    let system = sent[0].body["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("untrusted_content"), "{system}");

    // 나간 인자: 비밀 칸은 가려지고 IP는 가명이 된다. 인증 머리·세션·판 머리가 붙는다.
    let calls = wiki.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    let call = &calls[0];
    assert_eq!(call.header("authorization"), Some(SECRET));
    assert_eq!(call.header("mcp-session-id"), Some("s-1"));
    assert_eq!(call.header("mcp-protocol-version"), Some("2025-06-18"));
    let args = call.body["params"]["arguments"].to_string();
    assert!(!args.contains("hunter2"), "{args}");
    assert!(!args.contains("10.1.2.3"), "{args}");
    assert_eq!(call.body["params"]["name"], "search");

    // 모델에 돌아간 결과: 믿지 않는 자료로 감싸였다.
    let result = sent[1].body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "tool")
        .unwrap();
    let content: Value = serde_json::from_str(result["content"].as_str().unwrap()).unwrap();
    assert_eq!(content["external_tool"], "wiki__search");
    assert!(
        content["untrusted_content"]
            .as_str()
            .unwrap()
            .contains(INJECTION),
        "{content}"
    );
    assert!(content["note"].as_str().unwrap().contains("untrusted"));

    // 그 뒤의 제안에는 경고가 붙는다(바깥 도구는 아무것도 바꾸지 않았다 — 제안만).
    let proposal = all
        .iter()
        .find(|e| e["type"] == "proposal")
        .unwrap_or_else(|| panic!("a proposal: {all:?}"));
    let warnings = proposal["proposal"]["warnings"].as_array().unwrap();
    let external = warnings
        .iter()
        .find(|w| w["code"] == "external_context")
        .unwrap_or_else(|| panic!("an external warning: {warnings:?}"));
    assert_eq!(external["params"]["servers"], "wiki");

    // 감사: 바깥 도구 호출이 서버 호스트와 함께, 비밀은 없다.
    env.audit_written().await;
    let (_, audit) = admin.get("/audit?limit=200").await;
    let audit = audit.to_string();
    assert!(audit.contains("tool=wiki__search"), "{audit}");
    assert!(audit.contains("MCP 127.0.0.1 tools/call search"), "{audit}");
    assert!(!audit.contains("s3cret"), "{audit}");
}

/// 결과가 크면 자른다. SSE로 답하는 서버도 읽는다. 닿지 않는 서버는 알리고 빼고 간다.
#[tokio::test]
async fn big_results_are_cut_sse_works_and_a_dead_server_is_skipped() {
    let (_env, admin, fake, wiki) = start().await;
    let (status, view) = put(
        &admin,
        settings(
            &fake,
            &wiki,
            json!({ "limits": { "max_tool_result_bytes": 4096 } }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    wiki.set_sse(true);
    wiki.set_huge(Some(200_000));
    fake.push(Reply::tools(&[(
        "c1",
        "wiki__search",
        json!({ "query": "x" }),
    )]));
    fake.push(Reply::text("끝"));
    let view = ask(&admin, "위키 찾아 줘").await;
    assert!(events(&view).iter().all(|e| e["type"] != "error"), "{view}");
    let sent = fake.requests();
    let result = sent[1].body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "tool")
        .unwrap();
    let content: Value = serde_json::from_str(result["content"].as_str().unwrap()).unwrap();
    assert_eq!(content["truncated"], true);
    assert!(content["untrusted_content"].as_str().unwrap().len() <= 4096);

    // 닿지 않는 서버(닫힌 포트): 알림을 남기고 내장 도구로 답한다.
    let dead = "http://127.0.0.1:9/mcp";
    let (status, view) = put(
        &admin,
        settings(&fake, &wiki, json!({
            "mcp_servers": [{ "name": "wiki", "url": dead, "allow_http": true, "tools": ["search"] }],
            "mcp_secrets": { "wiki": SECRET },
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    fake.push(Reply::text("내장 도구로만 답합니다."));
    let view = ask(&admin, "위키 찾아 줘").await;
    let all = events(&view);
    assert!(
        all.iter()
            .any(|e| e["type"] == "notice" && e["code"] == "mcp_unavailable"),
        "{all:?}"
    );
    let last = fake.requests().pop().unwrap();
    assert!(!last.body.to_string().contains("wiki__search"));
}

/// 설정 규칙: http는 허용 + 루프백·사설, 비밀은 http면 루프백에만, 이름·머리·도구 이름 검사, 쓰기 전용 비밀(빼면 둠, 주소를
/// 바꾸면 다시, 빈 글은 지움), 이력에도 비밀 없음, 섞인 판 409, 연결 시험.
#[tokio::test]
async fn settings_rules_and_the_connection_test() {
    let (env, admin, fake, wiki) = start().await;
    let bad = |servers: Value, secrets: Value| {
        settings(
            &fake,
            &wiki,
            json!({ "mcp_servers": servers, "mcp_secrets": secrets }),
        )
    };
    for (servers, secrets) in [
        // http인데 허용하지 않음
        (
            json!([{ "name": "wiki", "url": wiki.url, "tools": [] }]),
            json!({}),
        ),
        // 사설 IP의 http에 비밀
        (
            json!([{ "name": "wiki", "url": "http://10.0.0.5/mcp", "allow_http": true, "tools": [] }]),
            json!({ "wiki": SECRET }),
        ),
        // 공인 주소의 http
        (
            json!([{ "name": "wiki", "url": "http://8.8.8.8/mcp", "allow_http": true, "tools": [] }]),
            json!({}),
        ),
        // 이름
        (
            json!([{ "name": "Wiki!", "url": "https://wiki.example/mcp", "tools": [] }]),
            json!({}),
        ),
        // 머리
        (
            json!([{ "name": "wiki", "url": "https://wiki.example/mcp", "header": "Host", "tools": [] }]),
            json!({}),
        ),
        // 도구 이름
        (
            json!([{ "name": "wiki", "url": "https://wiki.example/mcp", "tools": ["a b"] }]),
            json!({}),
        ),
        // 같은 이름 둘
        (
            json!([{ "name": "wiki", "url": "https://a.example/mcp", "tools": [] },
                { "name": "wiki", "url": "https://b.example/mcp", "tools": [] }]),
            json!({}),
        ),
        // 없는 서버의 비밀
        (json!([]), json!({ "ghost": "x" })),
        // stdio 꼴은 없다
        (
            json!([{ "name": "wiki", "command": "/bin/sh", "tools": [] }]),
            json!({}),
        ),
    ] {
        let (status, body) = put(&admin, bad(servers.clone(), secrets)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{servers}: {body}");
    }
    // 사설 IP의 http(비밀 없이)는 된다.
    let (status, body) = put(
        &admin,
        bad(
            json!([{ "name": "lan", "url": "http://192.168.0.10/mcp", "allow_http": true, "tools": [] }]),
            json!({}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // 저장 → 비밀을 빼고 다시 저장하면 그대로 둔다.
    let (status, _) = put(&admin, settings(&fake, &wiki, json!({}))).await;
    assert_eq!(status, StatusCode::OK);
    let (status, view) = put(&admin, settings(&fake, &wiki, json!({ "mcp_secrets": {} }))).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["mcp_secrets_set"], json!(["wiki"]));
    // 주소를 바꾸며 비밀을 다시 주지 않으면 400
    let moved = json!([{ "name": "wiki", "url": wiki.url.replace("127.0.0.1", "localhost"),
                         "allow_http": true, "tools": ["search"] }]);
    let (status, body) = put(
        &admin,
        settings(
            &fake,
            &wiki,
            json!({ "mcp_servers": moved, "mcp_secrets": {} }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["message"].as_str().unwrap().contains("secret again"),
        "{body}"
    );
    // 빈 글은 지운다.
    let (status, view) = put(
        &admin,
        settings(&fake, &wiki, json!({ "mcp_secrets": { "wiki": "" } })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["mcp_secrets_set"], json!([]));
    let (status, _) = put(&admin, settings(&fake, &wiki, json!({}))).await;
    assert_eq!(status, StatusCode::OK);
    // 이력·감사·보기 어디에도 비밀은 없다.
    env.audit_written().await;
    for path in [
        "/history/ai-assistant/default",
        "/audit?limit=200",
        "/ai/settings",
    ] {
        let (_, body) = admin.get(path).await;
        assert!(!body.to_string().contains("s3cret"), "{path}: {body}");
    }

    // 연결 시험: 서버가 내놓은 도구 이름(허용 목록을 고를 때)
    let (status, got) = admin
        .post("/ai/mcp-servers/test", json!({ "name": "wiki" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["ok"], true, "{got}");
    assert_eq!(got["tools"], json!(["search", "delete_everything", "page"]));
    let (status, _) = admin
        .post("/ai/mcp-servers/test", json!({ "name": "ghost" }))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // 일반 사용자는 못 한다.
    let bob = env.user("bob", "operator").await;
    let (status, _) = bob
        .post("/ai/mcp-servers/test", json!({ "name": "wiki" }))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 섞인 판: 옛 노드가 있으면 등록하지 못한다.
    env.without_feature(AI_MCP_CLIENT).await;
    let (status, body) = put(&admin, settings(&fake, &wiki, json!({}))).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading");
}
