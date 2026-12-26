//! OpenAI 호환 공급자(계획 125-1)를 가짜 서버(`common/openai.rs` — 평문 HTTP 루프백, Ollama 흉내)로 본다. 진짜 모델은
//! 부르지 않는다. 질문 → 도구 호출 → 답(대화 루프·근거가 그대로), 보낸 몸(chat completions 꼴), 연결 시험의 문맥 길이,
//! 설정 규칙(http는 허용 + 루프백·사설 IP, 키는 http 루프백에만, 주소 필수, 공급자를 바꾸면 키를 버림), 키 머리, 재시도,
//! 섞인 판 409.

mod common;

use std::time::{Duration, Instant};

use common::openai::{FakeOpenAi, MODEL, Reply};
use common::{Client, Env, WAIT};
use orbivisor_api::ai::client::{
    ClientConfig, ModelClient, ModelErrorKind, ModelRequest, StopReason,
};
use orbivisor_api::ai::openai::OpenAiClient;
use orbivisor_types::ai::AiAssistantSpec;
use orbivisor_types::node::AI_OPENAI_COMPATIBLE;
use reqwest::StatusCode;
use serde_json::{Value, json};

fn local(fake: &FakeOpenAi, more: Value) -> Value {
    let mut body = json!({
        "enabled": true, "provider": "openai_compatible", "base_url": fake.base_url,
        "allow_http": true, "model": MODEL,
        "redaction": { "ip": false, "mac": false, "users": false, "names": false, "free_text": "keep" },
    });
    for (key, value) in more.as_object().unwrap() {
        body[key] = value.clone();
    }
    body
}

async fn finished(client: &Client, id: &str) -> Value {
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

/// 로컬 모델이 도구를 불러 답한다: 대화 루프·근거·감사는 공급자를 모른다. 보낸 몸은 chat completions 꼴이고 키 머리는 없다.
#[tokio::test]
async fn a_local_model_answers_through_tools() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeOpenAi::start().await;
    let (status, view) = admin
        .put("/ai/settings", local(&fake, json!({})), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["provider"], "openai_compatible");
    assert_eq!(view["allow_http"], true);
    assert_eq!(view["has_api_key"], false);

    // 연결 시험: 작은 요청 하나 + Ollama의 문맥 길이
    fake.set_context(Some(40960));
    fake.push(Reply::text("pong"));
    let (status, got) = admin.post("/ai/settings/test", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["ok"], true, "{got}");
    assert_eq!(got["model"], MODEL);
    assert_eq!(got["context_tokens"], 40960);
    let test = &fake.requests()[0];
    assert_eq!(test.body["max_tokens"], 16);
    assert!(test.header("authorization").is_none());
    // Ollama가 아니면 문맥 길이는 없다
    fake.set_context(None);
    fake.push(Reply::text("pong"));
    let (_, got) = admin.post("/ai/settings/test", json!({})).await;
    assert_eq!(got["ok"], true, "{got}");
    assert!(got.get("context_tokens").is_none(), "{got}");

    fake.push(Reply::tools(&[("call_1", "cluster_overview", json!({}))]));
    fake.push(Reply::text("노드 1대, VM은 없습니다."));
    let (status, got) = admin
        .post(
            "/ai/conversations",
            json!({ "question": "클러스터 상태는?" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{got}");
    let id = got["id"].as_str().unwrap();
    let view = finished(&admin, id).await;
    let events = events(&view);
    let text: String = events
        .iter()
        .filter(|e| e["type"] == "text")
        .map(|e| e["text"].as_str().unwrap())
        .collect();
    assert_eq!(text, "노드 1대, VM은 없습니다.", "{events:?}");
    let call = events.iter().find(|e| e["type"] == "tool_call").unwrap();
    assert_eq!(call["tool"], "cluster_overview");
    let result = events.iter().find(|e| e["type"] == "tool_result").unwrap();
    assert_eq!(result["status"], "ok", "{result}");
    assert!(events.iter().any(|e| e["type"] == "evidence"));
    assert_eq!(events.last().unwrap()["stop_reason"], "end_turn");

    let requests = fake.requests();
    assert_eq!(requests.len(), 4);
    let first = &requests[2].body;
    assert_eq!(first["model"], MODEL);
    assert_eq!(first["stream"], true);
    assert_eq!(first["messages"][0]["role"], "system");
    assert_eq!(first["messages"][1]["role"], "user");
    assert!(first.get("thinking").is_none() && first.get("output_config").is_none());
    // 계획 125-4: 답 언어와 "도구부터" 줄을 맥락에 넣는다.
    let asked = first["messages"][1]["content"].as_str().unwrap();
    assert!(asked.contains("answer language: Korean\n"), "{asked}");
    assert!(asked.contains("call the tools to look up"), "{asked}");
    let tools: Vec<&str> = first["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap())
        .collect();
    assert!(tools.contains(&"cluster_overview") && !tools.contains(&"audit_search"));
    let second = requests[3].body["messages"].as_array().unwrap();
    assert_eq!(second[2]["tool_calls"][0]["id"], "call_1");
    assert_eq!(second[3]["role"], "tool");
    assert_eq!(second[3]["tool_call_id"], "call_1");
    assert!(
        second[3]["content"].as_str().unwrap().contains("e1"),
        "{}",
        second[3]
    );

    // "보낸 요청" 보기는 실제로 보낸 몸(chat completions)을 적는다
    let (status, sent) = admin.get(&format!("/ai/conversations/{id}/sent")).await;
    assert_eq!(status, StatusCode::OK, "{sent}");
    assert!(sent.to_string().contains("stream_options"), "{sent}");
}

/// `stream_reset` 규칙대로 이은 답 글(마지막 `usage` 뒤의 글을 버린다)
fn answer(events: &[Value]) -> String {
    let (mut text, mut pending) = (String::new(), String::new());
    for e in events {
        match e["type"].as_str().unwrap() {
            "text" => pending.push_str(e["text"].as_str().unwrap()),
            "usage" => text.push_str(&std::mem::take(&mut pending)),
            "notice" if e["code"] == "stream_reset" => pending.clear(),
            _ => {}
        }
    }
    text + &pending
}

fn last_user(request: &Value) -> String {
    let messages = request["messages"].as_array().unwrap();
    messages
        .iter()
        .rev()
        .find(|m| m["role"] == "user")
        .map(|m| m["content"].to_string())
        .unwrap()
}

/// 계획 125-4: 로컬 모델이 도구 없이 근거 없는 답을 내면 그 글을 버리고 한 번만 "도구로 확인하라"고 다시 묻는다. 알림은
/// 그 호출에만 붙고 API 기록에는 남지 않으며, 버린 답도 남지 않는다. 다시 물어도 도구가 없으면 그 답을 낸다(한 번뿐).
#[tokio::test]
async fn a_local_model_that_skips_the_tools_is_asked_once_more() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeOpenAi::start().await;
    let (status, view) = admin
        .put("/ai/settings", local(&fake, json!({})), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");

    fake.push(Reply::text("VM은 12대입니다."));
    fake.push(Reply::tools(&[("call_1", "cluster_overview", json!({}))]));
    fake.push(Reply::text("VM은 없습니다."));
    let (status, got) = admin
        .post("/ai/conversations", json!({ "question": "VM 몇 대야?" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{got}");
    let id = got["id"].as_str().unwrap().to_string();
    let view = finished(&admin, &id).await;
    let got = events(&view);
    assert_eq!(answer(&got), "VM은 없습니다.", "{got:?}");
    assert!(
        got.iter()
            .any(|e| e["type"] == "notice" && e["code"] == "stream_reset")
    );
    let requests = fake.requests();
    assert_eq!(requests.len(), 3);
    assert!(!last_user(&requests[0].body).contains("called no tool"));
    assert!(last_user(&requests[1].body).contains("called no tool"));
    // 다시 묻는 호출도 같은(가린) 기록을 보낸다 — 마지막 user 글 끝의 알림만 더해진다.
    let (first, again) = (
        requests[0].body["messages"].as_array().unwrap(),
        requests[1].body["messages"].as_array().unwrap(),
    );
    assert_eq!(first.len(), again.len());
    assert_eq!(first[..first.len() - 1], again[..again.len() - 1]);
    let (asked, nudged) = (
        first.last().unwrap()["content"].as_str().unwrap(),
        again.last().unwrap()["content"].as_str().unwrap(),
    );
    assert!(
        nudged.starts_with(&format!("{asked}\n\n(Your previous reply called no tool")),
        "{nudged}"
    );
    let third = requests[2].body.to_string();
    assert!(
        !third.contains("called no tool") && !third.contains("12대"),
        "{third}"
    );

    // 인사·감사: 도구 없이 답해도 된다고 두 글(맥락의 줄, 다시 묻는 알림)이 모두 말한다. 다시 물어도 도구 없이 답하면 그
    // 답을 낸다(한 번뿐 — 호출 둘).
    fake.push(Reply::text("천만에요."));
    fake.push(Reply::text("또 물어보세요."));
    let (status, got) = admin
        .post(
            &format!("/ai/conversations/{id}/messages"),
            json!({ "text": "고마워" }),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{got}");
    let view = finished(&admin, &id).await;
    let turn: Vec<Value> = events(&view)
        .into_iter()
        .skip_while(|e| e["type"] != "turn_start" || e["turn"] != 2)
        .collect();
    assert_eq!(answer(&turn), "또 물어보세요.", "{turn:?}");
    assert!(!turn.iter().any(|e| e["type"] == "tool_call"), "{turn:?}");
    // 인사·감사에는 "근거 없음" 알림이 붙지 않는다.
    assert!(
        !turn
            .iter()
            .any(|e| e["type"] == "notice" && e["code"] == "no_evidence")
    );
    let requests = fake.requests();
    assert_eq!(requests.len(), 5);
    let thanked = last_user(&requests[4].body);
    assert!(
        thanked.contains("reply to it briefly without tools"),
        "{thanked}"
    );
    assert!(
        thanked.contains("reply to it again briefly without tools"),
        "{thanked}"
    );
}

/// 한도에 이른 마무리 호출도 도구 정의를 그대로 보낸다: 빼면 프롬프트 앞부분이 달라져 로컬 서버가 대화 전체를 다시 읽는다
/// (실험실 2026-12-26: 2만 토큰 61초 → 60초 시한 초과). `tool_choice: none`을 무시하고 도구를 부르는 서버에는 도구를 빼고
/// 한 번 더 묻는다.
#[tokio::test]
async fn the_final_call_keeps_the_tools_and_falls_back_without_them() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeOpenAi::start().await;
    let (status, view) = admin
        .put(
            "/ai/settings",
            local(&fake, json!({ "limits": { "max_calls": 1 } })),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let ask = async || {
        let (status, got) = admin
            .post("/ai/conversations", json!({ "question": "VM 몇 대야?" }))
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{got}");
        events(&finished(&admin, got["id"].as_str().unwrap()).await)
    };

    fake.push(Reply::tools(&[("call_1", "cluster_overview", json!({}))]));
    fake.push(Reply::text("VM은 없습니다 [e1]."));
    assert_eq!(answer(&ask().await), "VM은 없습니다 [e1].");
    let requests = fake.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].body.get("tool_choice").is_none());
    assert_eq!(requests[1].body["tool_choice"], "none");
    assert_eq!(requests[0].body["tools"], requests[1].body["tools"]);

    // `none`을 무시하는 서버: 도구를 돌리지 않고, 도구 없이 한 번 더
    fake.push(Reply::tools(&[("call_1", "cluster_overview", json!({}))]));
    fake.push(Reply::tools(&[("call_2", "cluster_overview", json!({}))]));
    fake.push(Reply::text("없습니다 [e1]."));
    let got = ask().await;
    assert_eq!(answer(&got), "없습니다 [e1].", "{got:?}");
    assert_eq!(got.iter().filter(|e| e["type"] == "tool_call").count(), 1);
    let requests = fake.requests();
    assert_eq!(requests.len(), 5);
    assert!(requests[4].body.get("tools").is_none());
    assert!(!requests[4].body.to_string().contains("call_2"));
}

/// 계획 125-4: 로컬 모델이 도구를 부르며 쓴 글("I'll check …" — 때로 지어낸 값)은 답이 아니다: 화면·기록에서 버린다.
#[tokio::test]
async fn notes_before_tool_calls_are_not_the_answer() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeOpenAi::start().await;
    let (status, view) = admin
        .put("/ai/settings", local(&fake, json!({})), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let Reply::Stream(mut chunks) = Reply::tools(&[("call_1", "cluster_overview", json!({}))])
    else {
        unreachable!()
    };
    chunks[0]["choices"][0]["delta"]["content"] = json!("I'll check. NODE_5 has 128 GB.");
    fake.push(Reply::Stream(chunks));
    fake.push(Reply::text("VM은 없습니다 [e1]."));
    let (status, got) = admin
        .post("/ai/conversations", json!({ "question": "VM 몇 대야?" }))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{got}");
    let view = finished(&admin, got["id"].as_str().unwrap()).await;
    let events = events(&view);
    assert_eq!(answer(&events), "VM은 없습니다 [e1].", "{events:?}");
    let requests = fake.requests();
    assert_eq!(requests.len(), 2);
    let second = requests[1].body.to_string();
    assert!(!second.contains("NODE_5"), "{second}");
}

fn assert_error(got: &(StatusCode, Value), status: StatusCode, code: &str) {
    assert_eq!(got.0, status, "{}", got.1);
    assert_eq!(got.1["code"], code, "{}", got.1);
}

/// 설정 규칙: http는 `allow_http` + 루프백·사설 IP만, 키는 http 루프백에만, OpenAI 호환은 주소 필수, 공급자·주소를 바꾸면
/// 키를 다시(Anthropic 400) 또는 버림(OpenAI 호환), 옛 노드가 있으면 409.
#[tokio::test]
async fn settings_rules_for_local_models() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeOpenAi::start().await;
    let put = |body: Value| {
        let admin = &admin;
        async move { admin.put("/ai/settings", body, None).await }
    };
    for (more, why) in [
        (json!({ "allow_http": false }), "http needs allow_http"),
        (
            json!({ "base_url": "http://169.254.169.254/v1" }),
            "link-local",
        ),
        (
            json!({ "base_url": "http://ollama.lan:11434/v1" }),
            "a host name",
        ),
        (
            json!({ "base_url": "http://8.8.8.8/v1" }),
            "a public address",
        ),
        (json!({ "base_url": null }), "no address"),
        (
            json!({ "base_url": "http://10.0.0.5:11434/v1", "api_key": "k" }),
            "a key over http off loopback",
        ),
    ] {
        let got = put(local(&fake, more)).await;
        assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
        let _ = why;
    }
    // 사설 IP의 http는 키 없이 된다
    let got = put(local(
        &fake,
        json!({ "base_url": "http://192.168.0.10:11434/v1" }),
    ))
    .await;
    assert_eq!(got.0, StatusCode::OK, "{}", got.1);

    // Anthropic(키 저장) → OpenAI 호환으로 키 없이 바꾸면 저장된 키를 버린다
    let anthropic =
        json!({ "enabled": false, "api_key": "sk-ant-x", "base_url": "https://gw.example/v" });
    let got = put(anthropic.clone()).await;
    assert_eq!(got.1["has_api_key"], true, "{}", got.1);
    let got = put(local(&fake, json!({}))).await;
    assert_eq!(got.0, StatusCode::OK, "{}", got.1);
    assert_eq!(got.1["has_api_key"], false, "{}", got.1);
    // 루프백 http에는 키를 둘 수 있고, 그 키는 Bearer로 간다
    let got = put(local(&fake, json!({ "api_key": "local-key" }))).await;
    assert_eq!(got.1["has_api_key"], true, "{}", got.1);
    fake.push(Reply::text("pong"));
    let (_, test) = admin.post("/ai/settings/test", json!({})).await;
    assert_eq!(test["ok"], true, "{test}");
    let last = fake.requests().pop().unwrap();
    assert_eq!(last.header("authorization"), Some("Bearer local-key"));
    // 저장된 키가 있을 때 Anthropic으로 키 없이 바꾸면 400(저장된 키가 새 주소로 가지 않는다)
    let back = json!({ "enabled": false, "base_url": "https://gw.example/v" });
    assert_error(&put(back).await, StatusCode::BAD_REQUEST, "invalid_request");

    // 옛 노드가 있으면 새 공급자·http를 저장하지 못한다
    env.without_feature(AI_OPENAI_COMPATIBLE).await;
    let got = put(local(&fake, json!({}))).await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    let got = put(json!({ "enabled": false, "allow_http": true, "base_url": "https://gw.example/v", "api_key": "k" })).await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    let got = put(anthropic).await;
    assert_eq!(got.0, StatusCode::OK, "{}", got.1);
}

fn config() -> ClientConfig {
    ClientConfig {
        first_byte: Duration::from_secs(5),
        total: Duration::from_secs(10),
        retries: 2,
        backoff: Duration::from_millis(10),
        max_retry_wait: Duration::from_secs(3),
    }
}

fn request() -> ModelRequest {
    ModelRequest {
        messages: vec![json!({ "role": "user", "content": "hi" })],
        ..ModelRequest::new(&AiAssistantSpec::default())
    }
}

/// 답을 받기 전의 5xx는 다시 하고, 4xx(모델 없음)는 다시 하지 않는다.
#[tokio::test]
async fn retries_and_errors() {
    let fake = FakeOpenAi::start().await;
    let client = OpenAiClient::new(&fake.base_url, None, None, config()).unwrap();
    fake.push(Reply::Status(503, json!({ "error": "busy" })));
    fake.push(Reply::text("ok"));
    let mut retried = 0;
    let response = client
        .call(&request(), &mut |d| {
            if matches!(d, orbivisor_api::ai::client::ModelDelta::Retry) {
                retried += 1;
            }
        })
        .await
        .unwrap();
    assert_eq!(response.stop_reason, StopReason::EndTurn);
    assert_eq!(response.text(), "ok");
    assert_eq!(response.usage.input_tokens, 1200);
    assert_eq!(retried, 1);

    fake.push(Reply::Status(
        404,
        json!({ "error": { "message": "model \"nope\" not found, try pulling it first", "type": "api_error" } }),
    ));
    let e = client.call(&request(), &mut |_| {}).await.unwrap_err();
    assert_eq!(e.kind, ModelErrorKind::Request);
    assert_eq!(e.code(), "ai_provider_request");
    assert!(e.message.contains("not found"), "{}", e.message);
    assert_eq!(fake.requests().len(), 3);
}
