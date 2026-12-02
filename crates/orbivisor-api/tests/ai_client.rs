//! 모델 클라이언트(계획 84-2)와 `POST /ai/settings/test`를 가짜 Anthropic 서버(`common/anthropic.rs`)로 본다 — 진짜 API는
//! 부르지 않는다. 머리·요청 몸, 멈춤 까닭 표 다섯, 생각 블록 되돌려 보내기, 대체 모델, 재시도(블록 받기 전만·`retry-after`·
//! 한도 2·월 한도 429 재시도 없음), 흐름 도중 오류, 시한, `ca_pem`.

mod common;

use std::time::{Duration, Instant};

use common::Env;
use common::anthropic::{Block, FakeAnthropic, Message, Reply};
use orbivisor_api::ai::client::{
    ANTHROPIC_VERSION, AnthropicClient, ClientConfig, FALLBACK_BETA, Fallback, ModelClient,
    ModelDelta, ModelError, ModelErrorKind, ModelRequest, ModelResponse, StopReason, ToolChoice,
    ToolDef, request_body,
};
use orbivisor_types::ai::AiAssistantSpec;
use orbivisor_types::node::{AI_ASSISTANT, FEATURES, Node, NodeSpec, NodeStatus};
use orbivisor_types::resource::Resource;
use reqwest::StatusCode;
use serde_json::{Value, json};

const KEY: &str = "sk-ant-api03-T0P-s3cret";

fn config() -> ClientConfig {
    ClientConfig {
        first_byte: Duration::from_secs(5),
        total: Duration::from_secs(10),
        retries: 2,
        backoff: Duration::from_millis(10),
        max_retry_wait: Duration::from_secs(3),
    }
}

fn client(fake: &FakeAnthropic) -> AnthropicClient {
    client_with(fake, config())
}

fn client_with(fake: &FakeAnthropic, config: ClientConfig) -> AnthropicClient {
    AnthropicClient::new(&fake.base_url, Some(&fake.ca_pem), KEY, config).unwrap()
}

fn tool(name: &str) -> ToolDef {
    ToolDef {
        name: name.into(),
        description: format!("{name} of an object"),
        input_schema: json!({
            "type": "object",
            "properties": { "name": { "type": "string" } },
            "required": ["name"],
            "additionalProperties": false,
        }),
    }
}

fn request() -> ModelRequest {
    ModelRequest {
        system: "You are the Orbivisor assistant.".into(),
        tools: vec![tool("metrics"), tool("alerts")],
        messages: vec![json!({ "role": "user", "content": "왜 vm-3이 느려?" })],
        ..ModelRequest::new(&AiAssistantSpec::default())
    }
}

async fn call(
    client: &AnthropicClient,
    request: &ModelRequest,
) -> (Result<ModelResponse, ModelError>, Vec<ModelDelta>) {
    let mut deltas = Vec::new();
    let result = client.call(request, &mut |d| deltas.push(d)).await;
    (result, deltas)
}

async fn ask(client: &AnthropicClient) -> Result<ModelResponse, ModelError> {
    call(client, &request()).await.0
}

/// 머리: 키·`anthropic-version`, beta는 `server_fallback`일 때만. 몸은 `request_body` 그대로이고 금지 칸이 없으며, 두
/// 요청의 `tools`·`system` 바이트가 같다.
#[tokio::test]
async fn headers_and_body_are_exactly_what_the_api_takes() {
    let fake = FakeAnthropic::start().await;
    fake.push(Message::text("첫 답"));
    fake.push(Message::text("둘째 답"));
    let client = client(&fake);
    let first = request();
    let (response, deltas) = call(&client, &first).await;
    let response = response.unwrap();
    assert_eq!(response.stop_reason, StopReason::EndTurn);
    assert_eq!(response.text(), "첫 답");
    assert_eq!(deltas, vec![ModelDelta::Text("첫 답".into())]);

    let mut second = request();
    second.tools.reverse();
    second.server_fallback = false;
    second.tool_choice = ToolChoice::None;
    second.messages.push(response.assistant_message());
    second
        .messages
        .push(json!({ "role": "user", "content": "vm-4는?" }));
    ask_with(&client, &second).await.unwrap();

    let requests = fake.requests();
    assert_eq!(requests.len(), 2);
    for r in &requests {
        assert_eq!(r.header("x-api-key"), Some(KEY));
        assert_eq!(r.header("anthropic-version"), Some(ANTHROPIC_VERSION));
        assert_eq!(r.header("anthropic-version"), Some("2026-10-21"));
        assert_eq!(r.header("content-type"), Some("application/json"));
        assert!(r.header("authorization").is_none());
        let raw = String::from_utf8(r.raw.clone()).unwrap();
        for forbidden in [
            "temperature",
            "top_p",
            "top_k",
            "budget_tokens",
            "disabled",
            "\"any\"",
        ] {
            assert!(!raw.contains(forbidden), "{forbidden} in {raw}");
        }
        assert_eq!(
            r.body["thinking"],
            json!({ "type": "adaptive", "display": "summarized" })
        );
        assert_eq!(r.body["output_config"], json!({ "effort": "medium" }));
        assert_eq!(r.body["stream"], true);
        assert_eq!(r.body["cache_control"], json!({ "type": "ephemeral" }));
        assert_eq!(
            r.body["messages"].as_array().unwrap().last().unwrap()["role"],
            "user"
        );
    }
    assert_eq!(requests[0].header("anthropic-beta"), Some(FALLBACK_BETA));
    assert_eq!(
        requests[0].header("anthropic-beta"),
        Some("server-side-fallback-2026-07-01")
    );
    assert_eq!(requests[0].body["fallbacks"], "default");
    assert_eq!(requests[0].body["tool_choice"], json!({ "type": "auto" }));
    assert_eq!(requests[0].body, request_body(&first).unwrap());
    assert!(requests[1].header("anthropic-beta").is_none());
    assert!(requests[1].body.get("fallbacks").is_none());
    assert_eq!(requests[1].body["tool_choice"], json!({ "type": "none" }));

    // tools·system은 두 요청에서 바이트가 같다(도구를 준 차례가 달라도).
    for key in ["tools", "system"] {
        let bytes = serde_json::to_string(&requests[0].body[key]).unwrap();
        assert_eq!(
            bytes,
            serde_json::to_string(&requests[1].body[key]).unwrap()
        );
        for r in &requests {
            assert!(String::from_utf8_lossy(&r.raw).contains(&bytes), "{key}");
        }
    }
    let tools = requests[0].body["tools"].as_array().unwrap();
    assert_eq!(tools[0]["name"], "alerts");
    assert_eq!(tools[1]["name"], "metrics");
    assert!(
        tools
            .iter()
            .all(|t| t["strict"] == true && t["input_schema"]["additionalProperties"] == false)
    );
}

async fn ask_with(
    client: &AnthropicClient,
    request: &ModelRequest,
) -> Result<ModelResponse, ModelError> {
    call(client, request).await.0
}

/// `tool_use`: 이번 응답의 도구를 모두 내놓고, 받은 블록(생각 블록의 글·서명)이 다음 요청에 바이트 그대로 되돌아간다.
#[tokio::test]
async fn tool_use_returns_the_calls_and_thinking_goes_back_unchanged() {
    let fake = FakeAnthropic::start().await;
    let signature = "EqQBCkYIBxgCKkD+/9aZ==\\u00e9\"q";
    let thinking = "지표부터 본다 — \"cpu\" 🙂\n다음은 경보";
    fake.push(
        Message::default()
            .thinking(thinking, signature)
            .with(Block::Redacted("b3BhcXVl".into()))
            .tool_use("toolu_01", "metrics", json!({ "name": "vm-3" }))
            .tool_use("toolu_02", "alerts", json!({ "name": "svc02" })),
    );
    fake.push(Message::text("vm-3은 CPU가 높습니다 [e1]."));
    let client = client(&fake);
    let (response, deltas) = call(&client, &request()).await;
    let response = response.unwrap();
    assert_eq!(response.stop_reason, StopReason::ToolUse);
    assert_eq!(response.model, "claude-opus-5-5");
    let calls = response.tool_calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        (calls[0].id.as_str(), calls[0].name.as_str()),
        ("toolu_01", "metrics")
    );
    assert_eq!(calls[0].input, Ok(json!({ "name": "vm-3" })));
    assert_eq!(calls[1].input, Ok(json!({ "name": "svc02" })));
    assert_eq!(
        response.content[0],
        json!({ "type": "thinking", "thinking": thinking, "signature": signature })
    );
    assert_eq!(
        response.content[1],
        json!({ "type": "redacted_thinking", "data": "b3BhcXVl" })
    );
    let shown: String = deltas
        .iter()
        .map(|d| match d {
            ModelDelta::Thinking(t) => t.as_str(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(shown, thinking);
    assert_eq!(response.usage.input_tokens, 100);
    assert_eq!(response.usage.output_tokens, 20);

    let mut next = request();
    next.messages.push(response.assistant_message());
    next.messages.push(json!({ "role": "user", "content": [
        { "type": "tool_result", "tool_use_id": "toolu_01", "content": "{\"evidence\":\"e1\"}" },
        { "type": "tool_result", "tool_use_id": "toolu_02", "content": "권한 없음", "is_error": true },
    ] }));
    let answer = ask_with(&client, &next).await.unwrap();
    assert_eq!(answer.stop_reason, StopReason::EndTurn);
    assert!(answer.tool_calls().is_empty());

    let sent = &fake.requests()[1];
    assert_eq!(sent.body["messages"][1]["content"], json!(response.content));
    let raw = String::from_utf8(sent.raw.clone()).unwrap();
    assert!(
        raw.contains(&serde_json::to_string(signature).unwrap()),
        "{raw}"
    );
    assert!(
        raw.contains(&serde_json::to_string(thinking).unwrap()),
        "{raw}"
    );
}

/// `max_tokens`: 잘린 `tool_use`는(그럴듯한 객체로 풀려도) 돌리지 않는다.
#[tokio::test]
async fn max_tokens_never_runs_a_cut_tool_use() {
    let fake = FakeAnthropic::start().await;
    fake.push(
        Message::text("살펴보면")
            .tool_use_raw("toolu_01", "metrics", "{\"name\": \"vm-3\", \"ran")
            .stop("max_tokens"),
    );
    fake.push(
        Message::default()
            .tool_use("toolu_02", "metrics", json!({ "name": "vm" }))
            .stop("max_tokens"),
    );
    let client = client(&fake);
    for _ in 0..2 {
        let response = ask(&client).await.unwrap();
        assert_eq!(response.stop_reason, StopReason::MaxTokens);
        assert!(response.tool_calls().is_empty());
        assert!(response.content.iter().any(|b| b["type"] == "tool_use"));
    }
}

/// `refusal`: 도구를 돌리지 않고 분류를 알린다. `stop_details`는 없을 수 있고 내용이 비어 있을 수 있다.
#[tokio::test]
async fn refusal_runs_no_tools_and_tells_the_category() {
    let fake = FakeAnthropic::start().await;
    fake.push(
        Message::text("부분")
            .tool_use("toolu_01", "metrics", json!({ "name": "vm-3" }))
            .refusal(Some("cyber")),
    );
    fake.push(Message::default().refusal(None));
    let client = client(&fake);
    let response = ask(&client).await.unwrap();
    assert_eq!(response.stop_reason, StopReason::Refusal);
    assert_eq!(response.refusal_category(), Some("cyber"));
    assert!(response.tool_calls().is_empty());
    assert!(!response.served_by_fallback);

    let response = ask(&client).await.unwrap();
    assert_eq!(response.stop_reason, StopReason::Refusal);
    assert_eq!(response.refusal_category(), None);
    assert_eq!(response.stop_details, None);
    assert!(response.content.is_empty());
    assert_eq!(response.text(), "");
}

/// `pause_turn`: 받은 내용을 그대로 돌려준다(루프가 한 번 이어 부른다). 모르는 멈춤 까닭도 오류가 아니다.
#[tokio::test]
async fn pause_turn_and_unknown_stop_reasons_keep_the_content() {
    let fake = FakeAnthropic::start().await;
    fake.push(Message::text("잠깐").stop("pause_turn"));
    fake.push(Message::text("길다").stop("model_context_window_exceeded"));
    let client = client(&fake);
    let response = ask(&client).await.unwrap();
    assert_eq!(response.stop_reason, StopReason::PauseTurn);
    assert_eq!(
        response.content,
        vec![json!({ "type": "text", "text": "잠깐" })]
    );
    assert!(response.tool_calls().is_empty());
    let response = ask(&client).await.unwrap();
    assert_eq!(
        response.stop_reason,
        StopReason::Other("model_context_window_exceeded".into())
    );
    assert_eq!(
        response.stop_reason.as_str(),
        "model_context_window_exceeded"
    );
}

/// 깨진 JSON 도구 입력: 그 도구만 오류로 내놓는다(돌리지 않고 `is_error`로 답할 수 있게).
#[tokio::test]
async fn broken_tool_input_is_reported_per_call() {
    let fake = FakeAnthropic::start().await;
    fake.push(
        Message::default()
            .tool_use("toolu_01", "metrics", json!({ "name": "vm-3" }))
            .tool_use_raw("toolu_02", "alerts", "{\"name\": vm-3}"),
    );
    let response = ask(&client(&fake)).await.unwrap();
    let calls = response.tool_calls();
    assert_eq!(calls[0].input, Ok(json!({ "name": "vm-3" })));
    assert!(
        calls[1]
            .input
            .as_ref()
            .unwrap_err()
            .contains("not valid JSON")
    );
    assert_eq!(
        response.assistant_message()["content"][1]["input"],
        json!({})
    );
}

/// 대체 모델: 출력 도중 넘어가면 `fallback` 블록과 `usage.iterations`로 알아채고, 되돌려 보낼 때 마지막 `fallback` 블록
/// 앞의 생각·`tool_use`를 빼고 `fallback` 블록은 제자리에 둔다. 붙어 있는(sticky) 차례는 블록 없이도 알아챈다.
#[tokio::test]
async fn a_fallback_model_is_noticed_and_echoed_by_the_rule() {
    let fake = FakeAnthropic::start().await;
    let iterations = json!([
        { "type": "message", "input_tokens": 100, "output_tokens": 30 },
        { "type": "fallback_message", "input_tokens": 110, "output_tokens": 20 },
    ]);
    fake.push(
        Message::default()
            .model("claude-opus-5")
            .thinking("처음 생각", "sig-declined")
            .with(Block::Text("vm-3은 ".into()))
            .tool_use("toolu_00", "metrics", json!({ "name": "vm-0" }))
            .fallback("claude-opus-5-5", "claude-opus-5")
            .thinking("이어서", "sig-fallback")
            .with(Block::Text("확인이 필요합니다.".into()))
            .tool_use("toolu_01", "metrics", json!({ "name": "vm-3" }))
            .iterations(iterations.clone()),
    );
    fake.push(
        Message::text("끝")
            .model("claude-opus-5")
            .iterations(json!([
                { "type": "fallback_message", "input_tokens": 300, "output_tokens": 20 }
            ])),
    );
    fake.push(
        Message::default()
            .fallback("claude-opus-5-5", "claude-opus-5")
            .refusal(Some("bio"))
            .iterations(iterations),
    );
    let client = client(&fake);
    let (response, deltas) = call(&client, &request()).await;
    let response = response.unwrap();
    assert_eq!(response.model, "claude-opus-5");
    assert!(response.served_by_fallback);
    let switch = Fallback {
        from: "claude-opus-5-5".into(),
        to: "claude-opus-5".into(),
    };
    assert_eq!(response.fallbacks, vec![switch.clone()]);
    assert!(deltas.contains(&ModelDelta::Fallback(switch)));
    assert_eq!(response.text(), "vm-3은 확인이 필요합니다.");
    // 넘어가기 전의 tool_use는 돌리지 않는다(되돌려 보내지 않으므로 결과를 붙일 자리가 없다).
    let calls = response.tool_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].id, "toolu_01");
    // 토큰은 시도마다의 합
    assert_eq!(response.usage.counted(), 260);

    let mut next = request();
    next.messages.push(response.assistant_message());
    next.messages.push(json!({ "role": "user", "content": [
        { "type": "tool_result", "tool_use_id": "toolu_01", "content": "{}" }] }));
    let sticky = ask_with(&client, &next).await.unwrap();
    assert!(sticky.served_by_fallback && sticky.fallbacks.is_empty());
    assert_eq!(
        fake.requests()[1].body["messages"][1]["content"],
        json!([
            { "type": "text", "text": "vm-3은 " },
            { "type": "fallback", "from": { "model": "claude-opus-5-5" }, "to": { "model": "claude-opus-5" } },
            { "type": "thinking", "thinking": "이어서", "signature": "sig-fallback" },
            { "type": "text", "text": "확인이 필요합니다." },
            { "type": "tool_use", "id": "toolu_01", "name": "metrics", "input": { "name": "vm-3" } },
        ])
    );

    // 대체 모델도 거절하면 그 응답은 대체 모델이 낸 것이 아니다.
    let refused = ask(&client).await.unwrap();
    assert_eq!(refused.stop_reason, StopReason::Refusal);
    assert_eq!(refused.refusal_category(), Some("bio"));
    assert!(!refused.served_by_fallback);
    assert_eq!(refused.fallbacks.len(), 1);
}

/// 429는 `retry-after`를 따르고, 529·500은 물러났다 다시 한다 — 아직 아무 블록도 받지 않았을 때, 2번까지.
#[tokio::test]
async fn retries_happen_before_any_content_and_honour_retry_after() {
    let fake = FakeAnthropic::start().await;
    let client = client(&fake);

    fake.push(Reply::rate_limited("1"));
    fake.push(Message::text("ok"));
    let started = Instant::now();
    let (response, deltas) = call(&client, &request()).await;
    assert_eq!(response.unwrap().text(), "ok");
    assert!(
        started.elapsed() >= Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(deltas, vec![ModelDelta::Text("ok".into())]);
    assert_eq!(fake.requests().len(), 2);

    // `retry-after`가 없는 429·529·500은 지수 물러남
    fake.push(Reply::error(529));
    fake.push(Reply::error(500));
    fake.push(Message::text("ok"));
    assert_eq!(ask(&client).await.unwrap().text(), "ok");
    assert_eq!(fake.requests().len(), 5);
    fake.push(Reply::error(429));
    fake.push(Message::text("ok"));
    assert_eq!(ask(&client).await.unwrap().text(), "ok");
    assert_eq!(fake.requests().len(), 7);

    // 한도 2: 세 번째 실패는 돌려준다(네 번째 답은 쓰지 않는다).
    for _ in 0..3 {
        fake.push(Reply::error(529));
    }
    fake.push(Message::text("never"));
    let e = ask(&client).await.unwrap_err();
    assert_eq!(
        (e.kind, e.status, e.code()),
        (ModelErrorKind::Server, Some(529), "ai_provider_unavailable")
    );
    assert_eq!(
        e.message,
        "HTTP 529: overloaded_error: Overloaded (request req_fake)"
    );
    assert_eq!(fake.requests().len(), 10);
    assert_eq!(fake.left(), 1);

    // 흐름이 열린 뒤 블록 전에 온 `error` 이벤트도 "블록 받기 전"이다.
    let fake = FakeAnthropic::start().await;
    let client = client_with(&fake, config());
    fake.push(Message::text("x").then_error(0, "overloaded_error"));
    fake.push(Message::text("x").then_error(0, "overloaded_error"));
    fake.push(Message::text("ok"));
    let (response, deltas) = call(&client, &request()).await;
    assert_eq!(response.unwrap().text(), "ok");
    assert!(!deltas.contains(&ModelDelta::Reset));
    assert_eq!(fake.requests().len(), 3);
    // 다시 보낸 몸은 처음과 바이트가 같다.
    let requests = fake.requests();
    assert!(requests.iter().all(|r| r.raw == requests[0].raw));
}

/// 400·401·403·404와 월 지출 한도 429는 다시 하지 않고 분류해 돌려준다. `retry-after`가 너무 길어도 기다리지 않는다.
#[tokio::test]
async fn errors_that_a_retry_cannot_fix_are_not_retried() {
    let fake = FakeAnthropic::start().await;
    let client = client(&fake);
    for (reply, kind, code, status) in [
        (
            Reply::error(400),
            ModelErrorKind::Request,
            "ai_provider_request",
            400,
        ),
        (
            Reply::error(401),
            ModelErrorKind::Auth,
            "ai_provider_auth",
            401,
        ),
        (
            Reply::error(403),
            ModelErrorKind::Auth,
            "ai_provider_auth",
            403,
        ),
        (
            Reply::error(404),
            ModelErrorKind::Request,
            "ai_provider_request",
            404,
        ),
        (
            Reply::spend_limit(),
            ModelErrorKind::SpendLimit,
            "ai_provider_unavailable",
            429,
        ),
        (
            Reply::rate_limited("3600"),
            ModelErrorKind::RateLimited,
            "ai_provider_unavailable",
            429,
        ),
    ] {
        let before = fake.requests().len();
        fake.push(reply);
        fake.push(Message::text("never"));
        let started = Instant::now();
        let e = ask(&client).await.unwrap_err();
        assert_eq!(
            (e.kind, e.code(), e.status),
            (kind, code, Some(status)),
            "{e:?}"
        );
        assert_eq!(fake.requests().len(), before + 1, "{e:?}");
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(!format!("{e:?} {e}").contains("s3cret"));
        // 쓰지 않은 답을 치운다.
        assert_eq!(ask(&client).await.unwrap().text(), "never");
    }
    let e = {
        fake.push(Reply::rate_limited("3600"));
        ask(&client).await.unwrap_err()
    };
    assert_eq!(e.retry_after, Some(Duration::from_secs(3600)));
    assert!(e.message.contains("rate_limit_error"), "{e}");
}

/// 흐름 도중(블록을 받은 뒤)의 오류: 받은 것을 버리고(`Reset`) 그 호출만 한 번 다시. 두 번째도 실패하면 돌려준다.
#[tokio::test]
async fn a_midstream_error_is_retried_once_after_discarding() {
    let fake = FakeAnthropic::start().await;
    let client = client(&fake);
    fake.push(Message::text("버릴 조각입니다").then_error(1, "overloaded_error"));
    fake.push(Message::text("새 답"));
    let (response, deltas) = call(&client, &request()).await;
    assert_eq!(response.unwrap().text(), "새 답");
    let reset = deltas.iter().position(|d| *d == ModelDelta::Reset).unwrap();
    assert!(reset > 0, "{deltas:?}");
    assert_eq!(deltas[reset + 1..], [ModelDelta::Text("새 답".into())]);
    assert_eq!(fake.requests().len(), 2);

    // 연결이 끊겨도 같다.
    fake.push(Message::text("버릴 조각입니다").then_cut(1));
    fake.push(Message::text("새 답"));
    let (response, deltas) = call(&client, &request()).await;
    assert_eq!(response.unwrap().text(), "새 답");
    assert!(deltas.contains(&ModelDelta::Reset));
    assert_eq!(fake.requests().len(), 4);

    // 한 번만: 두 번째 흐름 도중 오류는 돌려준다.
    fake.push(Message::text("하나").then_error(1, "overloaded_error"));
    fake.push(Message::text("둘").then_error(1, "api_error"));
    fake.push(Message::text("never"));
    let (response, deltas) = call(&client, &request()).await;
    let e = response.unwrap_err();
    assert_eq!(
        (e.kind, e.code()),
        (ModelErrorKind::Server, "ai_provider_unavailable")
    );
    assert!(e.message.contains("api_error"), "{e}");
    assert_eq!(
        deltas.iter().filter(|d| **d == ModelDelta::Reset).count(),
        1
    );
    assert_eq!(fake.requests().len(), 6);
    assert_eq!(fake.left(), 1);
}

/// 시한: 첫 바이트가 늦거나 흐름이 멈추면 `Timeout`이고 다시 하지 않는다.
#[tokio::test]
async fn slow_answers_time_out() {
    let fake = FakeAnthropic::start().await;
    let quick = ClientConfig {
        first_byte: Duration::from_millis(300),
        total: Duration::from_millis(900),
        ..config()
    };
    let client = client_with(&fake, quick);

    fake.push(Message::text("late").delay(Duration::from_secs(5)));
    let started = Instant::now();
    let e = ask(&client).await.unwrap_err();
    assert_eq!(
        (e.kind, e.code(), e.status),
        (ModelErrorKind::Timeout, "ai_provider_unavailable", None)
    );
    assert!(
        started.elapsed() < Duration::from_millis(800),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(fake.requests().len(), 1);

    // 블록 전에 멈춤, 블록 뒤에 멈춤 — 둘 다 전체 시한에서 끝난다.
    for after in [0, 1] {
        let before = fake.requests().len();
        fake.push(Message::text("멈춘 답").then_stall(after));
        let started = Instant::now();
        let e = ask(&client).await.unwrap_err();
        assert_eq!(e.kind, ModelErrorKind::Timeout, "{e:?}");
        let took = started.elapsed();
        assert!(
            took >= Duration::from_millis(850) && took < Duration::from_secs(3),
            "{took:?}"
        );
        assert_eq!(fake.requests().len(), before + 1);
    }
    assert_eq!(fake.left(), 0);
}

/// `ca_pem`: 게이트웨이의 사설 CA를 줘야 붙는다. 연결 오류는 물러났다 다시 하고, 오류 문구에 키와 주소 경로가 없다.
#[tokio::test]
async fn the_gateway_ca_must_be_trusted() {
    let fake = FakeAnthropic::start().await;
    let other = FakeAnthropic::start().await;
    fake.push(Message::text("ok"));
    // 경로가 있는 게이트웨이 주소(끝의 `/`는 뗀다)도 된다 — 가짜는 `/v1/messages`만 받으므로 주소 그대로.
    let with_slash = format!("{}/", fake.base_url);
    let client = AnthropicClient::new(&with_slash, Some(&fake.ca_pem), KEY, config()).unwrap();
    assert_eq!(ask(&client).await.unwrap().text(), "ok");

    for ca in [None, Some(other.ca_pem.as_str())] {
        let client = AnthropicClient::new(&fake.base_url, ca, KEY, config()).unwrap();
        let e = ask(&client).await.unwrap_err();
        assert_eq!(
            (e.kind, e.code(), e.status),
            (ModelErrorKind::Connect, "ai_provider_unavailable", None)
        );
        assert!(
            !format!("{e:?}").contains("s3cret") && !e.message.contains("/v1/messages"),
            "{e:?}"
        );
    }
    assert_eq!(fake.requests().len(), 1);
    assert!(AnthropicClient::new(&fake.base_url, Some("not a pem"), KEY, config()).is_err());
    assert!(AnthropicClient::new(&fake.base_url, None, "bad\nkey", config()).is_err());

    // 아무도 듣지 않는 주소
    let gone = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("https://{}", listener.local_addr().unwrap())
    };
    let client = AnthropicClient::new(&gone, Some(&fake.ca_pem), KEY, config()).unwrap();
    assert_eq!(
        ask(&client).await.unwrap_err().kind,
        ModelErrorKind::Connect
    );

    // 요청 몸을 만들 수 없으면(미리 채우기) 아무것도 보내지 않는다.
    let client = AnthropicClient::new(&fake.base_url, Some(&fake.ca_pem), KEY, config()).unwrap();
    let mut prefill = request();
    prefill
        .messages
        .push(json!({ "role": "assistant", "content": [{ "type": "text", "text": "{" }] }));
    let e = ask_with(&client, &prefill).await.unwrap_err();
    assert_eq!(
        (e.kind, e.code()),
        (ModelErrorKind::Request, "ai_provider_request")
    );
    assert_eq!(fake.requests().len(), 1);
}

// ---- POST /ai/settings/test ----

fn assert_error(got: &(StatusCode, Value), status: StatusCode, code: &str) {
    assert_eq!(got.0, status, "{}", got.1);
    assert_eq!(got.1["code"], code, "{}", got.1);
}

fn settings(fake: &FakeAnthropic, more: Value) -> Value {
    let mut body = json!({ "enabled": true, "api_key": KEY, "base_url": fake.base_url,
                           "ca_pem": fake.ca_pem, "effort": "low" });
    for (key, value) in more.as_object().unwrap() {
        body[key] = value.clone();
    }
    body
}

/// 저장된 설정으로 `max_tokens: 16`짜리 요청 하나를 보내고 답한 모델·지연·오류 분류만 돌려준다. admin만.
#[tokio::test]
async fn the_settings_test_sends_one_small_request() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;
    let (status, view) = admin
        .put("/ai/settings", settings(&fake, json!({})), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");

    fake.push(
        Message::text("pong")
            .stop("max_tokens")
            .model("claude-opus-5-5-20261101"),
    );
    let (status, got) = admin.post("/ai/settings/test", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["ok"], true, "{got}");
    assert_eq!(got["model"], "claude-opus-5-5-20261101");
    assert!(
        got["latency_ms"].is_u64() && got.get("error").is_none(),
        "{got}"
    );
    assert!(
        !got.to_string().contains("s3cret") && !got.to_string().contains("pong"),
        "{got}"
    );
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].header("x-api-key"), Some(KEY));
    assert_eq!(
        requests[0].body,
        json!({
            "model": "claude-opus-5-5", "max_tokens": 16, "stream": true,
            "thinking": { "type": "adaptive", "display": "summarized" },
            "output_config": { "effort": "low" },
            "fallbacks": "default",
            "cache_control": { "type": "ephemeral" },
            "messages": [{ "role": "user", "content": "ping" }],
        })
    );

    // 공급자 오류는 200에 분류로 — 다시 하지 않는다.
    for (reply, code, status) in [
        (Reply::error(401), "ai_provider_auth", 401),
        (Reply::error(404), "ai_provider_request", 404),
        (Reply::error(529), "ai_provider_unavailable", 529),
    ] {
        let before = fake.requests().len();
        fake.push(reply);
        let (http, got) = admin.post("/ai/settings/test", json!({})).await;
        assert_eq!(http, StatusCode::OK, "{got}");
        assert_eq!(got["ok"], false, "{got}");
        assert_eq!(got["error"]["code"], code, "{got}");
        assert_eq!(got["error"]["status"], status, "{got}");
        assert!(
            got["error"]["message"]
                .as_str()
                .unwrap()
                .starts_with("HTTP "),
            "{got}"
        );
        assert!(
            got.get("model").is_none() && !got.to_string().contains("s3cret"),
            "{got}"
        );
        assert_eq!(fake.requests().len(), before + 1);
    }

    // 사설 CA를 빼면 붙지 못한다.
    let (status, view) = admin
        .put(
            "/ai/settings",
            json!({ "enabled": true, "base_url": fake.base_url }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let (status, got) = admin.post("/ai/settings/test", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["ok"], false);
    assert_eq!(got["error"]["code"], "ai_provider_unavailable");
    assert!(got["error"].get("status").is_none(), "{got}");
    assert_eq!(fake.requests().len(), 4);

    // admin만
    for role in ["operator", "viewer"] {
        let user = env.user(role, role).await;
        let (status, _) = user.post("/ai/settings/test", json!({})).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{role}");
    }
    let (status, _) = env.anonymous().post("/ai/settings/test", json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(fake.requests().len(), 4);
}

/// 연결 시험은 꺼져 있어도 된다(관리자가 켜기 전에 키를 시험한다 — 감사에 남는다). egress 노드가 따로 있으면 이 노드는
/// 연결하지 않고 그 노드로 넘긴다(닿지 않으면 503). 기능을 모르는 노드가 섞이면 409.
#[tokio::test]
async fn the_settings_test_works_while_disabled_and_never_connects_from_a_non_egress_node() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;

    // 둔 적 없음: 키가 없다.
    let got = admin.post("/ai/settings/test", json!({})).await;
    assert_eq!(got.0, StatusCode::BAD_REQUEST, "{}", got.1);
    // 꺼 둔 채로 시험한다.
    let (status, view) = admin
        .put(
            "/ai/settings",
            settings(&fake, json!({ "enabled": false })),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    fake.push(Message::text("pong"));
    let (status, got) = admin.post("/ai/settings/test", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["ok"], true, "{got}");
    assert_eq!(fake.requests().len(), 1);
    // 시험해도 켜지지는 않는다.
    assert_error(
        &admin.get("/ai/disclosure").await,
        StatusCode::NOT_FOUND,
        "ai_disabled",
    );
    // 감사에 남는다.
    let start = Instant::now();
    loop {
        let entries = env
            .state
            .audit
            .read(orbivisor_types::audit::AuditQuery {
                since: 0,
                until: u64::MAX,
                user: None,
                action: Some("POST /ai/settings/test".into()),
                limit: 100,
                folders: None,
                folder_paths: Vec::new(),
            })
            .await
            .unwrap();
        if let Some(entry) = entries
            .iter()
            .find(|e| e.detail.as_deref() == Some("ai.settings.test ok"))
        {
            assert_eq!(entry.user.as_deref(), Some("admin"));
            break;
        }
        assert!(start.elapsed() < common::WAIT, "{entries:#?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // egress 노드가 따로 있으면 이 노드는 연결하지 않는다. 그 노드에 닿지 못하면(이 시험에는 노드 사이 연결이 없다) 503.
    let mut other: Node = Resource::new(
        "node2",
        NodeSpec {
            sdn: None,
            host_resources: None,
            address: "10.0.0.7:8006".into(),
            maintenance: false,
            witness: false,
            roles: None,
        },
    );
    other.status = NodeStatus {
        features: FEATURES.iter().map(|f| f.to_string()).collect(),
        ..Default::default()
    };
    env.cluster.create(&other).await.unwrap();
    let (status, view) = admin
        .put(
            "/ai/settings",
            settings(&fake, json!({ "egress_nodes": ["node2"] })),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let got = admin.post("/ai/settings/test", json!({})).await;
    assert_error(&got, StatusCode::SERVICE_UNAVAILABLE, "node_unreachable");
    assert!(
        got.1["message"].as_str().unwrap().contains("node2"),
        "{}",
        got.1
    );
    assert_eq!(fake.requests().len(), 1);

    // 이 노드가 egress 노드면 보낸다.
    let (status, view) = admin
        .put(
            "/ai/settings",
            settings(&fake, json!({ "egress_nodes": ["node2", "node1"] })),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    fake.push(Message::text("pong"));
    let (_, got) = admin.post("/ai/settings/test", json!({})).await;
    assert_eq!(got["ok"], true, "{got}");
    assert_eq!(fake.requests().len(), 2);

    // 기능을 모르는 노드가 섞이면 409
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.features.retain(|f| f != AI_ASSISTANT);
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    assert_error(
        &admin.post("/ai/settings/test", json!({})).await,
        StatusCode::CONFLICT,
        "cluster_upgrading",
    );
    assert_eq!(fake.requests().len(), 2);
}

/// 키를 둔 적이 없으면 400이고 연결하지 않는다.
#[tokio::test]
async fn the_settings_test_needs_a_stored_key() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let fake = FakeAnthropic::start().await;
    let (status, view) = admin
        .put(
            "/ai/settings",
            json!({ "enabled": true, "base_url": fake.base_url, "ca_pem": fake.ca_pem }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let got = admin.post("/ai/settings/test", json!({})).await;
    assert_eq!(got.0, StatusCode::BAD_REQUEST, "{}", got.1);
    assert!(fake.requests().is_empty());
}
