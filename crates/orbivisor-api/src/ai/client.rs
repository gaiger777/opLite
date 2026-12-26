//! 모델 클라이언트(계획 84 §4.1·§4.2): Anthropic Messages API를 날 HTTP로 부른다(Rust용 공식 SDK가 없다).
//!
//! - 요청 몸은 [`request_body`] 한 함수가 만든다. Claude Opus 5.5의 제약을 여기 고정한다 — 생각은 `adaptive`만(끄기·
//!   `budget_tokens`는 400), 깊이는 `output_config.effort`로 늘 밝히고, `temperature`·`top_p`·`top_k` 없음, `tool_choice`는
//!   `auto`·`none`만(강제는 400), assistant 미리 채우기 없음. 도구는 이름 순·`strict: true`(스키마는
//!   `additionalProperties: false`)라 요청 사이에 바이트가 같다(캐시).
//! - 응답은 흐름(SSE)으로 읽는다: [`SseParser`](조각 경계가 어디든 같은 결과) → 블록 조립. 생각 블록은 받은 글·서명 그대로
//!   두고(다음 요청에 바꾸지 않고 되돌려 보낸다), `tool_use` 입력은 이어 붙인 JSON을 **엄격하게** 푼다.
//! - **`stop_reason`을 먼저 본다**: [`ModelResponse::tool_calls`]는 `tool_use`로 멈췄을 때만 도구를 내놓는다(`max_tokens`·
//!   `refusal`로 잘린 입력은 그럴듯한 객체로 풀릴 수 있다).
//! - 대체 모델(`fallbacks: "default"`): `fallback` 블록과 `usage.iterations`의 `fallback_message`로 알아채고, 되돌려 보낼
//!   때는 [`echo_content`]의 규칙을 따른다.
//! - 재시도는 아직 아무 블록도 받지 않았을 때만(429는 `retry-after`를 따름, 5xx·529·연결 오류는 지수 물러남, 2번까지).
//!   흐름 도중 오류는 받은 것을 버리고([`ModelDelta::Reset`]) 한 번만 다시 한다. 오류 문구에 API 키는 들어가지 않는다.
//! - 응답 크기 상한: 시도 하나의 흐름 바이트([`response_cap`] — `max_tokens`에서), `tool_use` 입력 JSON
//!   ([`MAX_TOOL_INPUT`]), 블록 수([`MAX_BLOCKS`]). 넘으면 [`ModelErrorKind::TooLarge`]로 **다시 하지 않고** 끝낸다 —
//!   `sink`로 나간 조각과 조립한 블록도 같은 상한 안이다.
//! - 공급자가 준 글 가운데 감사·알림에 가는 것(모델 이름·멈춤 까닭·거절 분류·오류 문구)은 여기서 짧고 찍을 수 있는
//!   꼴로 다듬는다([`ident`]·[`plain`]).

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::StreamExt;
use orbivisor_types::ai::{AiAssistantSpec, AiEffort, AiProvider, AiUsage};
use reqwest::header::{CONTENT_TYPE, HeaderValue, RETRY_AFTER};
use serde_json::{Map, Value, json};

/// `anthropic-version` 머리
pub const ANTHROPIC_VERSION: &str = "2026-10-21";
/// `fallbacks: "default"`에 필요한 `anthropic-beta` 값
pub const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
/// SSE 한 줄의 상한(넘으면 흐름을 버린다)
const MAX_SSE_LINE: usize = 4 << 20;
/// 오류 응답 몸에서 읽는 양
pub(crate) const MAX_ERROR_BODY: usize = 64 << 10;
/// 오류 문구의 최대 글자 수
const MAX_ERROR_CHARS: usize = 500;
/// 시도 하나의 흐름 바이트 상한: 출력 토큰 하나에 이만큼(SSE 포장까지 넉넉히)
const RESPONSE_BYTES_PER_TOKEN: usize = 512;
/// 시도 하나의 흐름 바이트 상한의 바닥(`max_tokens`가 작아도)
const MIN_RESPONSE_BYTES: usize = 256 << 10;
/// `tool_use` 블록 하나의 입력 JSON 상한
pub const MAX_TOOL_INPUT: usize = 256 << 10;
/// 응답 하나의 블록 수 상한
pub const MAX_BLOCKS: usize = 128;
/// 공급자가 준 이름(모델·멈춤 까닭·거절 분류)의 최대 글자 수
const MAX_IDENT_CHARS: usize = 96;

/// 시도 하나가 받을 수 있는 흐름 바이트(`max_tokens`에서 — 넘으면 [`ModelErrorKind::TooLarge`])
pub fn response_cap(max_tokens: u32) -> usize {
    (max_tokens as usize)
        .saturating_mul(RESPONSE_BYTES_PER_TOKEN)
        .max(MIN_RESPONSE_BYTES)
}

/// 공급자가 준 이름(모델·멈춤 까닭·거절 분류)을 감사·알림에 적을 꼴로: ASCII 영숫자와 `-_.:/@`만, 96자.
pub(crate) fn ident(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || "-_.:/@".contains(*c))
        .take(MAX_IDENT_CHARS)
        .collect()
}

/// 공급자가 준 문구를 한 줄로: 제어 문자·줄바꿈·글 방향 뒤집기·폭 없는 문자는 빈칸으로, [`MAX_ERROR_CHARS`]자.
pub(crate) fn plain(raw: &str) -> String {
    raw.chars()
        .map(|c| match c {
            c if c.is_control() => ' ',
            '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{061c}'
            | '\u{feff}'
            | '\u{e0000}'..='\u{e007f}' => ' ',
            c => c,
        })
        .take(MAX_ERROR_CHARS)
        .collect()
}

/// `ca_pem`을 본다: PEM 블록이 하나 이상이고 모두 풀리는 X.509 인증서여야 한다.
pub fn check_ca_pem(pem: &str) -> Result<(), String> {
    let mut count = 0;
    for block in x509_parser::pem::Pem::iter_from_buffer(pem.as_bytes()) {
        let block = block.map_err(|_| "not valid PEM".to_string())?;
        if block.label != "CERTIFICATE" {
            return Err(format!(
                "holds a {} block; only CERTIFICATE blocks are allowed",
                ident(&block.label.replace(' ', "_"))
            ));
        }
        block
            .parse_x509()
            .map_err(|_| format!("certificate {} cannot be parsed", count + 1))?;
        count += 1;
    }
    if count == 0 {
        return Err("holds no PEM certificate".into());
    }
    Ok(())
}

// ---- 요청 ----

/// 도구 정의 하나. `input_schema`의 모든 객체는 `additionalProperties: false`여야 한다(`strict: true`).
#[derive(Debug, Clone, PartialEq)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// Opus 5.5는 강제 도구 선택(`any`·`tool`)을 400으로 거절하므로 둘뿐이다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToolChoice {
    #[default]
    Auto,
    /// 한도에 이르러 마무리할 때
    None,
}

/// 모델 호출 하나
#[derive(Debug, Clone, PartialEq)]
pub struct ModelRequest {
    pub model: String,
    pub effort: AiEffort,
    pub max_tokens: u32,
    /// `fallbacks: "default"` + beta 머리
    pub server_fallback: bool,
    /// 고정 시스템 프롬프트(변하는 값을 넣지 않는다 — 캐시). 비면 보내지 않는다.
    pub system: String,
    pub tools: Vec<ToolDef>,
    pub tool_choice: ToolChoice,
    /// Messages API의 `messages` 그대로(assistant `content`는 받은 블록을 바꾸지 않고)
    pub messages: Vec<Value>,
}

impl ModelRequest {
    /// 설정의 모델·effort·max_tokens·대체 모델로 빈 요청을 만든다.
    pub fn new(spec: &AiAssistantSpec) -> Self {
        Self {
            model: spec.model.clone(),
            effort: spec.effort,
            max_tokens: spec.max_tokens,
            server_fallback: spec.server_fallback,
            system: String::new(),
            tools: Vec::new(),
            tool_choice: ToolChoice::Auto,
            messages: Vec::new(),
        }
    }
}

/// 스키마의 모든 객체가 `additionalProperties: false`인지 본다(`strict: true`의 조건).
pub fn strict_schema(schema: &Value) -> Result<(), String> {
    fn is_object_type(schema: &Map<String, Value>) -> bool {
        match schema.get("type") {
            Some(Value::String(t)) => t == "object",
            Some(Value::Array(types)) => types.iter().any(|t| t == "object"),
            _ => false,
        }
    }
    fn walk(value: &Value, path: &str) -> Result<(), String> {
        match value {
            Value::Object(map) => {
                if is_object_type(map) && map.get("additionalProperties") != Some(&json!(false)) {
                    return Err(format!("{path}: additionalProperties must be false"));
                }
                map.iter()
                    .try_for_each(|(key, child)| walk(child, &format!("{path}.{key}")))
            }
            Value::Array(items) => items
                .iter()
                .enumerate()
                .try_for_each(|(i, child)| walk(child, &format!("{path}[{i}]"))),
            _ => Ok(()),
        }
    }
    if schema.get("type") != Some(&json!("object")) {
        return Err("input_schema: type must be \"object\"".into());
    }
    walk(schema, "input_schema")
}

/// 첫 메시지는 user, 마지막도 user여야 한다(assistant 미리 채우기는 400). 예외는 없다 — 서버 도구를 쓰지 않으므로
/// `pause_turn`을 이어 부르는 꼴(assistant로 끝나는 요청)도 받지 않는다.
fn check_messages(messages: &[Value]) -> Result<(), String> {
    let (Some(first), Some(last)) = (messages.first(), messages.last()) else {
        return Err("messages must not be empty".into());
    };
    if first["role"] != "user" {
        return Err("the first message must be a user message".into());
    }
    if last["role"] != "user" {
        return Err("the last message must be a user message (no assistant prefill)".into());
    }
    Ok(())
}

/// 요청 몸(§4.1). 모델 호출은 모두 이 함수가 만든 몸으로만 나간다.
pub fn request_body(request: &ModelRequest) -> Result<Value, String> {
    check_messages(&request.messages)?;
    let mut tools: Vec<&ToolDef> = request.tools.iter().collect();
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    for pair in tools.windows(2) {
        if pair[0].name == pair[1].name {
            return Err(format!("tool {:?} is defined twice", pair[0].name));
        }
    }
    let mut body = json!({
        "model": request.model,
        "max_tokens": request.max_tokens,
        "stream": true,
        "thinking": { "type": "adaptive", "display": "summarized" },
        "output_config": { "effort": request.effort },
        "cache_control": { "type": "ephemeral" },
        "messages": request.messages,
    });
    if request.server_fallback {
        body["fallbacks"] = json!("default");
    }
    if !request.system.is_empty() {
        body["system"] = json!([{ "type": "text", "text": request.system,
                                  "cache_control": { "type": "ephemeral" } }]);
    }
    if !tools.is_empty() {
        let mut list = Vec::with_capacity(tools.len());
        for tool in tools {
            strict_schema(&tool.input_schema).map_err(|e| format!("tool {:?}: {e}", tool.name))?;
            list.push(json!({ "name": tool.name, "description": tool.description,
                              "input_schema": tool.input_schema, "strict": true }));
        }
        body["tools"] = Value::Array(list);
        body["tool_choice"] = match request.tool_choice {
            ToolChoice::Auto => json!({ "type": "auto" }),
            ToolChoice::None => json!({ "type": "none" }),
        };
    }
    Ok(body)
}

// ---- 응답 ----

/// 멈춤 까닭(§4.2). 내용을 읽기 전에 이것부터 본다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    /// 차례 끝 — 글이 답이다.
    EndTurn,
    /// 도구를 돌리고 `tool_result`를 붙여 다시 부른다.
    ToolUse,
    /// 응답이 잘렸다 — `tool_use`가 있어도 돌리지 않는다.
    MaxTokens,
    /// 모델(또는 분류기)이 거절했다 — 도구를 돌리지 않고, 받은 글은 버린다.
    Refusal,
    /// 서버 도구의 멈춤. 서버 도구를 쓰지 않으므로 오지 않아야 하고, 이어 부르는 길도 없다 — 덜 끝난 답으로 다룬다.
    PauseTurn,
    /// 모르는 멈춤 까닭([`ident`]로 다듬은 것) — 덜 끝난 답으로 다룬다.
    Other(String),
}

impl StopReason {
    fn parse(s: &str) -> Self {
        match s {
            "end_turn" => Self::EndTurn,
            "tool_use" => Self::ToolUse,
            "max_tokens" => Self::MaxTokens,
            "refusal" => Self::Refusal,
            "pause_turn" => Self::PauseTurn,
            other => Self::Other(ident(other)),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::EndTurn => "end_turn",
            Self::ToolUse => "tool_use",
            Self::MaxTokens => "max_tokens",
            Self::Refusal => "refusal",
            Self::PauseTurn => "pause_turn",
            Self::Other(s) => s,
        }
    }
}

/// 모델이 부른 도구 하나. `input`이 `Err`면 입력 JSON이 깨진 것이다 — 돌리지 말고 `is_error` 결과로 답한다.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub input: Result<Value, String>,
}

/// 대체 모델로 넘어간 자리(`fallback` 블록)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fallback {
    pub from: String,
    pub to: String,
}

/// 흐름을 다 읽어 조립한 응답
#[derive(Debug, Clone, PartialEq)]
pub struct ModelResponse {
    pub id: String,
    /// 이 메시지를 만든 모델(대체 모델이 답했으면 그 모델)
    pub model: String,
    pub stop_reason: StopReason,
    /// 거절의 분류 같은 덧붙임(`category` …). 없을 수 있다 — 갈림은 `stop_reason`으로만 한다.
    pub stop_details: Option<Value>,
    /// 받은 블록 그대로(생각 블록의 글·서명 포함). 되돌려 보낼 때는 [`ModelResponse::assistant_message`]를 쓴다.
    pub content: Vec<Value>,
    /// 이 호출이 쓴 토큰(대체 모델로 다시 돈 시도까지)
    pub usage: AiUsage,
    /// 넘어간 자리들(차례대로)
    pub fallbacks: Vec<Fallback>,
    /// 대체 모델이 이 응답을 냈다(붙어 있는(sticky) 차례에는 `fallback` 블록이 없어도 참).
    pub served_by_fallback: bool,
    /// 입력 JSON이 깨진 `tool_use`(블록 자리 → 까닭)
    pub(crate) bad_inputs: BTreeMap<usize, String>,
}

impl ModelResponse {
    /// 글 블록을 이은 것. `refusal`이면 버릴 조각이다.
    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str())
            .collect()
    }

    /// 돌릴 도구들. `stop_reason`이 `tool_use`일 때만 있고, 대체 모델로 넘어가기 전(마지막 `fallback` 블록 앞)의
    /// `tool_use`는 되돌려 보내지 않으므로 넣지 않는다.
    pub fn tool_calls(&self) -> Vec<ToolCall> {
        if self.stop_reason != StopReason::ToolUse {
            return Vec::new();
        }
        let from = last_fallback(&self.content).map_or(0, |i| i + 1);
        self.content
            .iter()
            .enumerate()
            .skip(from)
            .filter(|(_, b)| b["type"] == "tool_use")
            .map(|(i, b)| ToolCall {
                id: b["id"].as_str().unwrap_or_default().into(),
                name: b["name"].as_str().unwrap_or_default().into(),
                input: match self.bad_inputs.get(&i) {
                    Some(why) => Err(why.clone()),
                    None => Ok(b["input"].clone()),
                },
            })
            .collect()
    }

    /// 거절의 분류(`cyber`·`bio`·`reasoning_extraction` …). 없을 수 있다.
    pub fn refusal_category(&self) -> Option<&str> {
        self.stop_details.as_ref()?.get("category")?.as_str()
    }

    /// 다음 요청의 `messages`에 붙일 assistant 메시지([`echo_content`]의 규칙으로).
    pub fn assistant_message(&self) -> Value {
        json!({ "role": "assistant", "content": echo_content(&self.content) })
    }
}

fn last_fallback(content: &[Value]) -> Option<usize> {
    content.iter().rposition(|b| b["type"] == "fallback")
}

/// 받은 `content`를 다음 요청에 되돌려 보낼 꼴로. 대체 모델로 넘어간 적이 없으면 **그대로**다(생각 블록의 서명 포함).
/// 출력 도중 넘어갔으면 마지막 `fallback` 블록 **앞의** 글 블록과 `fallback` 블록만 남기고(생각·`redacted_thinking`·
/// `tool_use`·그 밖의 모델 속 블록은 뺌), `fallback` 블록과 그 뒤는 제자리에 그대로 둔다.
pub fn echo_content(content: &[Value]) -> Vec<Value> {
    let Some(boundary) = last_fallback(content) else {
        return content.to_vec();
    };
    content
        .iter()
        .enumerate()
        .filter(|(i, b)| *i >= boundary || b["type"] == "text" || b["type"] == "fallback")
        .map(|(_, b)| b.clone())
        .collect()
}

/// 흐름 도중에 화면으로 넘길 조각
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelDelta {
    /// 답 글 조각
    Text(String),
    /// 생각 요약 조각(진행 줄)
    Thinking(String),
    /// 대체 모델로 넘어갔다.
    Fallback(Fallback),
    /// 이 시도에서 지금까지 알려진 토큰(`message_start`에서 입력·캐시, `message_delta`에서 출력). 공급자는 끊긴
    /// 시도도 청구하므로 받는 쪽은 오는 대로 사용량에 더한다. `Reset` 뒤에는 새 시도라 0부터 다시 온다.
    Usage(AiUsage),
    /// 흐름 도중 오류로 다시 부른다 — 이 호출에서 지금까지 받은 조각을 버린다.
    Reset,
    /// 답 글을 받기 전에 실패해 다시 부른다(버릴 조각은 없다). 앞 시도가 `Usage`를 알렸으면 그것은 그 시도의 것이고,
    /// 새 시도의 `Usage`는 0부터 다시 온다 — 받는 쪽이 두 시도를 따로 셈한다(리뷰 2).
    Retry,
}

// ---- 오류 ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelErrorKind {
    /// 401·403·402: 키·권한·결제
    Auth,
    /// 그 밖의 4xx: 요청 모양·모델 이름·크기
    Request,
    /// 429(분당 한도)
    RateLimited,
    /// 429 월 지출 한도 — 다시 해도 소용없다.
    SpendLimit,
    /// 5xx·529
    Server,
    /// 연결·TLS·흐름 끊김
    Connect,
    Timeout,
    /// 응답을 풀지 못함
    Protocol,
    /// 응답이 상한을 넘었다(흐름 바이트·도구 입력·블록 수) — 다시 하지 않는다.
    TooLarge,
}

/// 모델 호출의 실패. `message`는 공급자 문구라 관리자에게만 보인다(API 키는 들어가지 않는다).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ModelError {
    pub kind: ModelErrorKind,
    /// HTTP 상태(응답을 받았으면)
    pub status: Option<u16>,
    pub message: String,
    /// 429의 `retry-after`
    pub retry_after: Option<Duration>,
}

impl ModelError {
    pub(crate) fn new(kind: ModelErrorKind, message: impl Into<String>) -> Self {
        let message: String = message.into();
        Self {
            kind,
            status: None,
            message: plain(&message),
            retry_after: None,
        }
    }

    /// 사용자에게 보이는 오류 분류(§4.2)
    pub fn code(&self) -> &'static str {
        match self.kind {
            ModelErrorKind::Auth => "ai_provider_auth",
            ModelErrorKind::Request => "ai_provider_request",
            ModelErrorKind::TooLarge => "ai_response_too_large",
            _ => "ai_provider_unavailable",
        }
    }

    /// 분류마다 서버가 쓴 고정 문구(공급자의 글이 들어가지 않는다 — 관리자가 아닌 사용자와 연결 시험의 답에 쓴다).
    pub fn summary(&self) -> &'static str {
        match self.kind {
            ModelErrorKind::Auth => "the provider rejected the API key or its permissions",
            ModelErrorKind::Request => {
                "the provider rejected the request; check the address and the model name"
            }
            ModelErrorKind::RateLimited => "the provider is rate limiting this API key",
            ModelErrorKind::SpendLimit => "the spend limit of this API key has been reached",
            ModelErrorKind::Server => "the provider reported a server error",
            ModelErrorKind::Connect => {
                "could not connect to the provider; check the address, TLS and ca_pem"
            }
            ModelErrorKind::Timeout => "the provider did not answer in time",
            ModelErrorKind::Protocol => "the provider's answer could not be read",
            ModelErrorKind::TooLarge => "the provider's answer was larger than allowed",
        }
    }
}

pub(crate) fn too_large(message: impl Into<String>) -> ModelError {
    ModelError::new(ModelErrorKind::TooLarge, message)
}

/// Messages API의 오류 `type`(HTTP 몸 또는 흐름 중 `error` 이벤트) → 분류
fn kind_of_type(error_type: &str) -> Option<ModelErrorKind> {
    Some(match error_type {
        "authentication_error" | "permission_error" | "billing_error" => ModelErrorKind::Auth,
        "invalid_request_error" | "not_found_error" | "request_too_large" => {
            ModelErrorKind::Request
        }
        "rate_limit_error" => ModelErrorKind::RateLimited,
        "overloaded_error" | "api_error" | "timeout_error" => ModelErrorKind::Server,
        _ => return None,
    })
}

/// `{"type":"error","error":{"type","message","details"},"request_id"}`에서 읽은 문구(`type: message (request id)`)
fn error_text(body: &Value) -> Option<String> {
    let error = body.get("error")?;
    let mut text = match (error["type"].as_str(), error["message"].as_str()) {
        (Some(t), Some(m)) => format!("{t}: {m}"),
        (Some(t), None) => t.to_string(),
        (None, Some(m)) => m.to_string(),
        (None, None) => return None,
    };
    if let Some(id) = body["request_id"].as_str() {
        text.push_str(&format!(" (request {id})"));
    }
    Some(text)
}

/// 200이 아닌 HTTP 응답 → 오류
fn classify(status: u16, retry_after: Option<Duration>, body: &str) -> ModelError {
    let body: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let spend_limit = body["error"]["details"]["error_code"] == "enforced_spend_limit_reached";
    let kind = match status {
        401..=403 => ModelErrorKind::Auth,
        429 if spend_limit => ModelErrorKind::SpendLimit,
        429 => ModelErrorKind::RateLimited,
        500..=599 => ModelErrorKind::Server,
        _ => ModelErrorKind::Request,
    };
    let message = match error_text(&body) {
        Some(text) => format!("HTTP {status}: {text}"),
        None if (300..400).contains(&status) => {
            format!("HTTP {status}: the address redirects; redirects are not followed")
        }
        None => format!("HTTP {status}"),
    };
    ModelError {
        status: Some(status),
        retry_after,
        ..ModelError::new(kind, message)
    }
}

/// `retry-after` 머리(초). HTTP 날짜 꼴은 읽지 않는다(지수 물러남으로 간다).
pub(crate) fn parse_retry_after(value: &str) -> Option<Duration> {
    let seconds: f64 = value.trim().parse().ok()?;
    (seconds.is_finite() && seconds >= 0.0).then(|| Duration::from_secs_f64(seconds.min(86_400.0)))
}

// ---- SSE ----

/// SSE 이벤트 하나
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: String,
    pub data: String,
}

/// SSE 줄 파서. 조각을 어디서 잘라 넣어도(글자 중간·줄바꿈 중간) 같은 이벤트열을 낸다. 줄 끝은 `\n`과 `\r\n`을 읽는다.
#[derive(Debug, Default)]
pub struct SseParser {
    buf: Vec<u8>,
    event: String,
    data: Option<String>,
}

impl SseParser {
    pub fn feed(&mut self, chunk: &[u8]) -> Result<Vec<SseEvent>, String> {
        self.buf.extend_from_slice(chunk);
        let mut events = Vec::new();
        let mut start = 0;
        while let Some(len) = self.buf[start..].iter().position(|b| *b == b'\n') {
            let mut line = &self.buf[start..start + len];
            start += len + 1;
            if line.last() == Some(&b'\r') {
                line = &line[..line.len() - 1];
            }
            let line = std::str::from_utf8(line).map_err(|_| "the stream is not UTF-8")?;
            if line.is_empty() {
                match self.data.take() {
                    Some(data) => events.push(SseEvent {
                        event: std::mem::take(&mut self.event),
                        data,
                    }),
                    None => self.event.clear(),
                }
                continue;
            }
            let (field, value) = line.split_once(':').unwrap_or((line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "event" => self.event = value.into(),
                "data" => match &mut self.data {
                    Some(data) => {
                        data.push('\n');
                        data.push_str(value);
                    }
                    None => self.data = Some(value.into()),
                },
                // 주석(`:`으로 시작)과 모르는 칸은 넘긴다.
                _ => {}
            }
        }
        self.buf.drain(..start);
        if self.buf.len() > MAX_SSE_LINE {
            return Err("a line of the stream is too long".into());
        }
        Ok(events)
    }
}

// ---- 블록 조립 ----

struct Block {
    /// `content_block_start`의 블록에 조각을 이어 붙인 것
    value: Map<String, Value>,
    /// `tool_use`의 `input_json_delta`를 이은 것
    partial_json: String,
    closed: bool,
    bad_input: Option<String>,
}

impl Block {
    fn append(&mut self, key: &str, piece: &str) {
        match self.value.get_mut(key) {
            Some(Value::String(s)) => s.push_str(piece),
            _ => {
                self.value.insert(key.into(), piece.into());
            }
        }
    }

    /// 블록이 끝났다. `tool_use`면 이어 붙인 JSON을 엄격하게 푼다(객체가 아니거나 잘렸으면 깨진 입력).
    fn close(&mut self) {
        if std::mem::replace(&mut self.closed, true)
            || self.value.get("type") != Some(&json!("tool_use"))
        {
            return;
        }
        let input = if self.partial_json.is_empty() {
            match self.value.get("input") {
                Some(Value::Object(input)) => Ok(Value::Object(input.clone())),
                _ => Ok(json!({})),
            }
        } else {
            match serde_json::from_str::<Value>(&self.partial_json) {
                Ok(input @ Value::Object(_)) => Ok(input),
                Ok(_) => Err("the tool input is not a JSON object".to_string()),
                Err(e) => Err(format!("the tool input is not valid JSON: {e}")),
            }
        };
        let input = input.unwrap_or_else(|why| {
            self.bad_input = Some(why);
            json!({})
        });
        self.value.insert("input".into(), input);
    }
}

/// 흐름 이벤트를 받아 응답 하나로 조립한다.
#[derive(Default)]
struct Assembler {
    id: String,
    model: String,
    /// `message_start`와 `message_delta`의 `usage`를 합친 것(뒤가 앞을 덮는다)
    usage: Map<String, Value>,
    blocks: BTreeMap<u64, Block>,
    stop_reason: Option<String>,
    stop_details: Option<Value>,
    /// 블록을 하나라도 받았다(이 뒤로는 처음부터 다시 하는 재시도를 하지 않는다).
    got_content: bool,
    stopped: bool,
}

pub(crate) fn protocol(message: impl Into<String>) -> ModelError {
    ModelError::new(ModelErrorKind::Protocol, message)
}

fn tool_input_too_large() -> ModelError {
    too_large(format!(
        "a tool input is larger than {} KiB",
        MAX_TOOL_INPUT >> 10
    ))
}

impl Assembler {
    fn merge_usage(&mut self, usage: &Value) {
        for (key, value) in usage.as_object().into_iter().flatten() {
            if !value.is_null() {
                self.usage.insert(key.clone(), value.clone());
            }
        }
    }

    fn block(&mut self, event: &Value) -> Result<&mut Block, ModelError> {
        event["index"]
            .as_u64()
            .and_then(|i| self.blocks.get_mut(&i))
            .ok_or_else(|| protocol("the stream names a content block that was not started"))
    }

    fn on_event(
        &mut self,
        data: &str,
        sink: &mut (dyn FnMut(ModelDelta) + Send),
    ) -> Result<(), ModelError> {
        let event: Value =
            serde_json::from_str(data).map_err(|_| protocol("a stream event is not JSON"))?;
        match event["type"].as_str().unwrap_or_default() {
            "message_start" => {
                let message = &event["message"];
                self.id = ident(message["id"].as_str().unwrap_or_default());
                self.model = ident(message["model"].as_str().unwrap_or_default());
                self.merge_usage(&message["usage"]);
                sink(ModelDelta::Usage(usage_of(&Value::Object(
                    self.usage.clone(),
                ))));
            }
            "content_block_start" => {
                let (Some(index), Some(value)) =
                    (event["index"].as_u64(), event["content_block"].as_object())
                else {
                    return Err(protocol("a content block start has no index or block"));
                };
                self.got_content = true;
                if !self.blocks.contains_key(&index) && self.blocks.len() >= MAX_BLOCKS {
                    return Err(too_large(format!(
                        "the answer has more than {MAX_BLOCKS} content blocks"
                    )));
                }
                if value.get("type") == Some(&json!("tool_use")) && data.len() > MAX_TOOL_INPUT {
                    return Err(tool_input_too_large());
                }
                if value.get("type") == Some(&json!("fallback")) {
                    sink(ModelDelta::Fallback(fallback_of(&event["content_block"])));
                }
                self.blocks.insert(
                    index,
                    Block {
                        value: value.clone(),
                        partial_json: String::new(),
                        closed: false,
                        bad_input: None,
                    },
                );
            }
            "content_block_delta" => {
                let delta = &event["delta"];
                let block = self.block(&event)?;
                match delta["type"].as_str().unwrap_or_default() {
                    "text_delta" => {
                        let text = delta["text"].as_str().unwrap_or_default();
                        block.append("text", text);
                        sink(ModelDelta::Text(text.into()));
                    }
                    "thinking_delta" => {
                        let text = delta["thinking"].as_str().unwrap_or_default();
                        block.append("thinking", text);
                        sink(ModelDelta::Thinking(text.into()));
                    }
                    "signature_delta" => {
                        block.append("signature", delta["signature"].as_str().unwrap_or_default());
                    }
                    "input_json_delta" => {
                        let piece = delta["partial_json"].as_str().unwrap_or_default();
                        if block.partial_json.len() + piece.len() > MAX_TOOL_INPUT {
                            return Err(tool_input_too_large());
                        }
                        block.partial_json.push_str(piece);
                    }
                    _ => {}
                }
            }
            "content_block_stop" => self.block(&event)?.close(),
            "message_delta" => {
                let delta = &event["delta"];
                if let Some(reason) = delta["stop_reason"].as_str() {
                    self.stop_reason = Some(reason.into());
                }
                if let Some(details) = delta.get("stop_details").filter(|d| !d.is_null()) {
                    let mut details = details.clone();
                    if let Some(category) = details.get("category").and_then(Value::as_str) {
                        details["category"] = json!(ident(category));
                    }
                    self.stop_details = Some(details);
                }
                self.merge_usage(&event["usage"]);
                sink(ModelDelta::Usage(usage_of(&Value::Object(
                    self.usage.clone(),
                ))));
            }
            "message_stop" => self.stopped = true,
            "error" => {
                let kind = event["error"]["type"]
                    .as_str()
                    .and_then(kind_of_type)
                    .unwrap_or(ModelErrorKind::Server);
                let text = error_text(&event).unwrap_or_else(|| "error".into());
                return Err(ModelError::new(kind, format!("stream error: {text}")));
            }
            // `ping`과 모르는 이벤트는 넘긴다.
            _ => {}
        }
        Ok(())
    }

    fn finish(mut self) -> Result<ModelResponse, ModelError> {
        let Some(stop_reason) = self.stop_reason.take() else {
            return Err(protocol("the stream ended before the message was complete"));
        };
        let stop_reason = StopReason::parse(&stop_reason);
        let mut content = Vec::with_capacity(self.blocks.len());
        let mut bad_inputs = BTreeMap::new();
        for mut block in self.blocks.into_values() {
            block.close();
            if let Some(why) = block.bad_input {
                bad_inputs.insert(content.len(), why);
            }
            content.push(Value::Object(block.value));
        }
        let iterations = self.usage.get("iterations").and_then(Value::as_array);
        let served_by_fallback = stop_reason != StopReason::Refusal
            && iterations
                .into_iter()
                .flatten()
                .any(|i| i["type"] == "fallback_message");
        // 맨 위 `usage`는 응답을 낸 시도만 센다. 대체 모델로 다시 돌았으면 시도마다의 합이 쓴 양이다.
        let mut usage = usage_of(&Value::Object(self.usage.clone()));
        let attempts = iterations.into_iter().flatten().map(usage_of).fold(
            AiUsage::default(),
            |mut sum, u| {
                sum.input_tokens += u.input_tokens;
                sum.cache_creation_input_tokens += u.cache_creation_input_tokens;
                sum.cache_read_input_tokens += u.cache_read_input_tokens;
                sum.output_tokens += u.output_tokens;
                sum
            },
        );
        if attempts.counted() > usage.counted() {
            usage = attempts;
        }
        Ok(ModelResponse {
            id: self.id,
            model: self.model,
            stop_reason,
            stop_details: self.stop_details,
            fallbacks: content
                .iter()
                .filter(|b| b["type"] == "fallback")
                .map(fallback_of)
                .collect(),
            served_by_fallback,
            content,
            usage,
            bad_inputs,
        })
    }
}

fn fallback_of(block: &Value) -> Fallback {
    Fallback {
        from: ident(block["from"]["model"].as_str().unwrap_or_default()),
        to: ident(block["to"]["model"].as_str().unwrap_or_default()),
    }
}

pub(crate) fn usage_of(usage: &Value) -> AiUsage {
    let n = |key: &str| usage[key].as_u64().unwrap_or(0);
    AiUsage {
        input_tokens: n("input_tokens"),
        cache_creation_input_tokens: n("cache_creation_input_tokens"),
        cache_read_input_tokens: n("cache_read_input_tokens"),
        output_tokens: n("output_tokens"),
    }
}

// ---- 클라이언트 ----

/// 모델 연결. 시험용 가짜와 다른 공급자(OpenAI 호환 — 계획 125, `openai.rs`)가 같은 자리에 들어간다.
#[async_trait]
pub trait ModelClient: Send + Sync {
    /// 모델을 한 번 부른다(재시도 포함). 흐름 조각은 `sink`로 넘기고 조립한 응답을 돌려준다.
    async fn call(
        &self,
        request: &ModelRequest,
        sink: &mut (dyn FnMut(ModelDelta) + Send),
    ) -> Result<ModelResponse, ModelError>;

    /// 이 요청에 실제로 보내는 몸(대화 파일의 "보낸 요청"과 사용량 어림에 쓴다). 기본은 Messages API 꼴.
    fn wire_body(&self, request: &ModelRequest) -> Result<Value, String> {
        request_body(request)
    }
}

/// 저장된 설정의 공급자로 클라이언트를 만든다(계획 125). Anthropic은 키가 없으면 `ai_provider_auth`.
pub fn from_spec(
    spec: &AiAssistantSpec,
    config: ClientConfig,
) -> Result<std::sync::Arc<dyn ModelClient>, ModelError> {
    Ok(match spec.provider {
        AiProvider::Anthropic => std::sync::Arc::new(AnthropicClient::from_spec(spec, config)?),
        AiProvider::OpenaiCompatible => {
            std::sync::Arc::new(super::openai::OpenAiClient::from_spec(spec, config)?)
        }
    })
}

/// 공급자 연결의 HTTP 클라이언트: `ca_pem`이 있으면 그 CA만 믿는다(webhook 대상과 같다). 리다이렉트는 따르지 않는다(키가
/// 다른 곳으로 가지 않게). http 주소(`plain`)는 프록시를 거치지 않는다(루프백·사설 주소로 바로 — 키·질문이 평문으로 프록시에
/// 가지 않게).
pub(crate) fn http_client(
    ca_pem: Option<&str>,
    plain: bool,
) -> Result<reqwest::Client, ModelError> {
    let mut builder = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
    if plain {
        builder = builder.no_proxy();
    }
    if let Some(pem) = ca_pem {
        check_ca_pem(pem)
            .map_err(|e| ModelError::new(ModelErrorKind::Connect, format!("ca_pem {e}")))?;
        let certs = reqwest::Certificate::from_pem_bundle(pem.as_bytes())
            .ok()
            .filter(|certs| !certs.is_empty())
            .ok_or_else(|| {
                ModelError::new(
                    ModelErrorKind::Connect,
                    "ca_pem holds no usable certificate",
                )
            })?;
        builder = builder.tls_certs_only(certs);
    }
    builder.build().map_err(|e| connect(&e))
}

/// 200이 아닌 응답의 몸을 [`MAX_ERROR_BODY`]까지(시한 `wait`) 읽는다.
pub(crate) async fn error_body(response: reqwest::Response, wait: Duration) -> String {
    let mut stream = response.bytes_stream();
    let mut text = Vec::new();
    let read = async {
        while let Some(Ok(chunk)) = stream.next().await {
            text.extend_from_slice(&chunk);
            if text.len() >= MAX_ERROR_BODY {
                break;
            }
        }
    };
    let _ = tokio::time::timeout(wait, read).await;
    String::from_utf8_lossy(&text).into_owned()
}

/// 시도 하나(보내고 흐름을 끝까지 읽어 조립). `got_content`는 블록을 하나라도 받았으면 참이 된다.
#[async_trait]
pub(crate) trait Attempt: Send + Sync {
    async fn attempt(
        &self,
        sink: &mut (dyn FnMut(ModelDelta) + Send),
        got_content: &mut bool,
    ) -> Result<ModelResponse, ModelError>;
}

/// 재시도(§4.2): 아직 아무 블록도 받지 않았을 때만(429는 `retry-after`, 5xx·연결 오류는 지수 물러남, `config.retries`번까지),
/// 흐름 도중 오류는 받은 것을 버리고([`ModelDelta::Reset`]) 한 번만. 시도마다 `config.total` 시한.
pub(crate) async fn with_retries(
    config: &ClientConfig,
    attempt: &dyn Attempt,
    sink: &mut (dyn FnMut(ModelDelta) + Send),
) -> Result<ModelResponse, ModelError> {
    use ModelErrorKind::{Connect, Protocol, RateLimited, Server};
    let mut early = 0;
    let mut midstream = 0;
    loop {
        let mut got_content = false;
        let result = tokio::time::timeout(config.total, attempt.attempt(sink, &mut got_content))
            .await
            .unwrap_or_else(|_| {
                Err(ModelError::new(
                    ModelErrorKind::Timeout,
                    format!("no complete answer within {} s", config.total.as_secs_f32()),
                ))
            });
        let error = match result {
            Ok(response) => return Ok(response),
            Err(error) => error,
        };
        if got_content {
            // 흐름 도중: 받은 것을 버리고 이 호출만 한 번 다시.
            if midstream >= 1 || !matches!(error.kind, RateLimited | Server | Connect | Protocol) {
                return Err(error);
            }
            midstream += 1;
            sink(ModelDelta::Reset);
            continue;
        }
        if early >= config.retries || !matches!(error.kind, RateLimited | Server | Connect) {
            return Err(error);
        }
        let wait = error
            .retry_after
            .unwrap_or(config.backoff * 2u32.pow(early));
        if wait > config.max_retry_wait {
            return Err(error);
        }
        early += 1;
        sink(ModelDelta::Retry);
        tokio::time::sleep(wait).await;
    }
}

/// 시한과 재시도(§4.2)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientConfig {
    /// 응답 머리와 흐름의 첫 조각까지
    pub first_byte: Duration,
    /// 시도 하나 전체
    pub total: Duration,
    /// 아무 블록도 받기 전의 재시도 수
    pub retries: u32,
    /// 지수 물러남의 첫 기다림(`retry-after`가 없을 때)
    pub backoff: Duration,
    /// `retry-after`가 이보다 길면 기다리지 않고 오류를 돌려준다.
    pub max_retry_wait: Duration,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            first_byte: Duration::from_secs(60),
            total: Duration::from_secs(120),
            retries: 2,
            backoff: Duration::from_secs(1),
            max_retry_wait: Duration::from_secs(30),
        }
    }
}

impl ClientConfig {
    /// 공급자의 기본 시한. OpenAI 호환(로컬 모델)은 모델을 올리고 긴 프롬프트를 읽는 데 오래 걸려 두 배를 준다.
    pub fn for_provider(provider: AiProvider) -> Self {
        let config = Self::default();
        match provider {
            AiProvider::Anthropic => config,
            AiProvider::OpenaiCompatible => Self {
                first_byte: config.first_byte * 2,
                total: config.total * 2,
                ..config
            },
        }
    }
}

/// Anthropic Messages API(또는 호환 게이트웨이)
pub struct AnthropicClient {
    http: reqwest::Client,
    url: String,
    api_key: HeaderValue,
    config: ClientConfig,
}

impl AnthropicClient {
    /// `ca_pem`이 있으면 그 CA만 믿는다(webhook 대상과 같다). 리다이렉트는 따르지 않는다(키가 다른 곳으로 가지 않게).
    pub fn new(
        base_url: &str,
        ca_pem: Option<&str>,
        api_key: &str,
        config: ClientConfig,
    ) -> Result<Self, ModelError> {
        // http 주소(계획 125 `allow_http`)에는 루프백일 때만 키를 보낸다 — 설정 검사가 먼저 막고 여기서 한 번 더.
        let plain_off_loopback = reqwest::Url::parse(base_url.trim()).is_ok_and(|u| {
            u.scheme() != "https" && orbivisor_types::ai::http_host_kind(&u) != Some(true)
        });
        if plain_off_loopback {
            return Err(ModelError::new(
                ModelErrorKind::Request,
                "the API key is only sent over http to a loopback address",
            ));
        }
        let mut api_key = HeaderValue::from_str(api_key)
            .map_err(|_| ModelError::new(ModelErrorKind::Auth, "the API key is not valid"))?;
        api_key.set_sensitive(true);
        let plain = reqwest::Url::parse(base_url.trim()).is_ok_and(|u| u.scheme() == "http");
        let http = http_client(ca_pem, plain)?;
        Ok(Self {
            http,
            url: format!("{}/v1/messages", base_url.trim().trim_end_matches('/')),
            api_key,
            config,
        })
    }

    /// 저장된 설정으로. 키가 없으면 `ai_provider_auth`.
    pub fn from_spec(spec: &AiAssistantSpec, config: ClientConfig) -> Result<Self, ModelError> {
        let key = spec
            .api_key
            .as_deref()
            .ok_or_else(|| ModelError::new(ModelErrorKind::Auth, "no API key is stored"))?;
        Self::new(spec.base_url(), spec.ca_pem.as_deref(), key, config)
    }

    /// 시도 하나: 보내고, 흐름을 끝까지 읽어 조립한다.
    async fn attempt(
        &self,
        body: &Bytes,
        server_fallback: bool,
        cap: usize,
        sink: &mut (dyn FnMut(ModelDelta) + Send),
        got_content: &mut bool,
    ) -> Result<ModelResponse, ModelError> {
        let first_byte = self.config.first_byte;
        let late = || {
            ModelError::new(
                ModelErrorKind::Timeout,
                format!("no response within {} s", first_byte.as_secs_f32()),
            )
        };
        let mut request = self
            .http
            .post(&self.url)
            .header(CONTENT_TYPE, "application/json")
            .header("x-api-key", self.api_key.clone())
            .header("anthropic-version", ANTHROPIC_VERSION)
            .body(body.clone());
        if server_fallback {
            request = request.header("anthropic-beta", FALLBACK_BETA);
        }
        let response = tokio::time::timeout(first_byte, request.send())
            .await
            .map_err(|_| late())?
            .map_err(|e| connect(&e))?;
        let status = response.status().as_u16();
        let retry_after = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_retry_after);
        if status != 200 {
            let text = error_body(response, first_byte).await;
            return Err(classify(status, retry_after, &text));
        }
        let mut stream = response.bytes_stream();
        let mut parser = SseParser::default();
        let mut assembler = Assembler::default();
        let mut first = true;
        let mut received = 0usize;
        while !assembler.stopped {
            let next = if std::mem::take(&mut first) {
                tokio::time::timeout(first_byte, stream.next())
                    .await
                    .map_err(|_| late())?
            } else {
                stream.next().await
            };
            let Some(chunk) = next else { break };
            let chunk = chunk.map_err(|e| connect(&e))?;
            received += chunk.len();
            if received > cap {
                return Err(too_large(format!(
                    "the answer is larger than {} KiB (the limit for max_tokens)",
                    cap >> 10
                )));
            }
            for event in parser.feed(&chunk).map_err(protocol)? {
                let result = assembler.on_event(&event.data, sink);
                *got_content = assembler.got_content;
                result?;
            }
        }
        assembler.finish()
    }
}

pub(crate) fn connect(e: &reqwest::Error) -> ModelError {
    // reqwest 오류의 URL은 뺀다(게이트웨이 경로). 머리 값(API 키)은 오류에 들어가지 않는다.
    let text = crate::telemetry::chain(e);
    let text = match e.url() {
        Some(url) => text.replace(url.as_str(), "<url>"),
        None => text,
    };
    ModelError::new(ModelErrorKind::Connect, text)
}

/// Anthropic 호출 하나의 시도들(같은 몸)
struct AnthropicCall<'a> {
    client: &'a AnthropicClient,
    body: Bytes,
    server_fallback: bool,
    cap: usize,
}

#[async_trait]
impl Attempt for AnthropicCall<'_> {
    async fn attempt(
        &self,
        sink: &mut (dyn FnMut(ModelDelta) + Send),
        got_content: &mut bool,
    ) -> Result<ModelResponse, ModelError> {
        self.client
            .attempt(
                &self.body,
                self.server_fallback,
                self.cap,
                sink,
                got_content,
            )
            .await
    }
}

#[async_trait]
impl ModelClient for AnthropicClient {
    async fn call(
        &self,
        request: &ModelRequest,
        sink: &mut (dyn FnMut(ModelDelta) + Send),
    ) -> Result<ModelResponse, ModelError> {
        let body = request_body(request)
            .map_err(|e| ModelError::new(ModelErrorKind::Request, format!("request: {e}")))?;
        let call = AnthropicCall {
            client: self,
            body: Bytes::from(body.to_string()),
            server_fallback: request.server_fallback,
            cap: response_cap(request.max_tokens),
        };
        with_retries(&self.config, &call, sink).await
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn tool(name: &str) -> ToolDef {
        ToolDef {
            name: name.into(),
            description: format!("{name} tool"),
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
            tools: vec![tool("metrics"), tool("alerts"), tool("find_objects")],
            messages: vec![json!({ "role": "user", "content": "why is vm-3 slow?" })],
            ..ModelRequest::new(&AiAssistantSpec::default())
        }
    }

    /// 로컬 모델은 모델 올리기와 긴 프롬프트 읽기에 시간이 더 든다. 질문 하나의 한도(5분) 안이다.
    #[test]
    fn local_models_get_twice_the_time() {
        let anthropic = ClientConfig::for_provider(AiProvider::Anthropic);
        assert_eq!(anthropic, ClientConfig::default());
        let local = ClientConfig::for_provider(AiProvider::OpenaiCompatible);
        assert_eq!(local.first_byte, Duration::from_secs(120));
        assert_eq!(local.total, Duration::from_secs(240));
        assert_eq!(local.retries, anthropic.retries);
    }

    /// 요청 몸 고정 표: Opus 5.5가 받는 칸만 있고 금지 칸은 없다.
    #[test]
    fn the_request_body_has_exactly_the_allowed_fields() {
        let body = request_body(&request()).unwrap();
        assert_eq!(
            body,
            json!({
                "model": "claude-opus-5-5",
                "max_tokens": 16000,
                "stream": true,
                "thinking": { "type": "adaptive", "display": "summarized" },
                "output_config": { "effort": "medium" },
                "fallbacks": "default",
                "cache_control": { "type": "ephemeral" },
                "system": [{ "type": "text", "text": "You are the Orbivisor assistant.",
                             "cache_control": { "type": "ephemeral" } }],
                "tools": [
                    { "name": "alerts", "description": "alerts tool", "strict": true,
                      "input_schema": tool("alerts").input_schema },
                    { "name": "find_objects", "description": "find_objects tool", "strict": true,
                      "input_schema": tool("find_objects").input_schema },
                    { "name": "metrics", "description": "metrics tool", "strict": true,
                      "input_schema": tool("metrics").input_schema },
                ],
                "tool_choice": { "type": "auto" },
                "messages": [{ "role": "user", "content": "why is vm-3 slow?" }],
            })
        );
        let text = body.to_string();
        for forbidden in [
            "temperature",
            "top_p",
            "top_k",
            "budget_tokens",
            "disabled",
            "enabled",
        ] {
            assert!(!text.contains(forbidden), "{forbidden} in {text}");
        }
    }

    /// effort는 늘 밝히고, 대체 모델을 끄면 `fallbacks`가 없고, 마무리는 `tool_choice: none`이다. 도구가 없으면
    /// `tools`·`tool_choice`를, 시스템 프롬프트가 비면 `system`을 보내지 않는다.
    #[test]
    fn the_request_body_follows_the_settings() {
        for effort in [
            AiEffort::Low,
            AiEffort::Medium,
            AiEffort::High,
            AiEffort::Xhigh,
        ] {
            let body = request_body(&ModelRequest {
                effort,
                ..request()
            })
            .unwrap();
            assert_eq!(body["output_config"], json!({ "effort": effort }));
            assert_eq!(
                body["thinking"],
                json!({ "type": "adaptive", "display": "summarized" })
            );
        }
        let body = request_body(&ModelRequest {
            server_fallback: false,
            tool_choice: ToolChoice::None,
            max_tokens: 2048,
            model: "claude-opus-5".into(),
            ..request()
        })
        .unwrap();
        assert!(body.get("fallbacks").is_none());
        assert_eq!(body["tool_choice"], json!({ "type": "none" }));
        assert_eq!(body["max_tokens"], 2048);
        assert_eq!(body["model"], "claude-opus-5");

        let body = request_body(&ModelRequest {
            tools: Vec::new(),
            system: String::new(),
            ..request()
        })
        .unwrap();
        for absent in ["tools", "tool_choice", "system"] {
            assert!(body.get(absent).is_none(), "{absent}");
        }
    }

    /// 도구는 준 차례와 상관없이 이름 순이라 두 요청의 `tools`·`system` 바이트가 같다(대화가 자라도).
    #[test]
    fn tools_and_system_are_byte_identical_between_requests() {
        let first = request_body(&request()).unwrap();
        let mut later = request();
        later.tools.reverse();
        later.messages.extend([
            json!({ "role": "assistant", "content": [{ "type": "text", "text": "hm" }] }),
            json!({ "role": "user", "content": "and vm-4?" }),
        ]);
        let later = request_body(&later).unwrap();
        for key in [
            "tools",
            "system",
            "tool_choice",
            "thinking",
            "output_config",
        ] {
            assert_eq!(
                serde_json::to_vec(&first[key]).unwrap(),
                serde_json::to_vec(&later[key]).unwrap(),
                "{key}"
            );
        }
        let names: Vec<&str> = first["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["alerts", "find_objects", "metrics"]);
    }

    #[test]
    fn prefill_and_loose_schemas_are_refused() {
        let with = |messages: Vec<Value>| {
            request_body(&ModelRequest {
                messages,
                ..request()
            })
        };
        assert!(with(vec![]).is_err());
        assert!(with(vec![json!({ "role": "assistant", "content": "hi" })]).is_err());
        let prefill = with(vec![
            json!({ "role": "user", "content": "q" }),
            json!({ "role": "assistant", "content": [{ "type": "text", "text": "{" }] }),
        ]);
        assert!(prefill.unwrap_err().contains("prefill"));
        // `pause_turn`을 잇는 꼴(서버 도구로 끝난 assistant)도 받지 않는다 — 서버 도구를 쓰지 않는다.
        assert!(
            with(vec![
                json!({ "role": "user", "content": "q" }),
                json!({ "role": "assistant", "content": [
                    { "type": "server_tool_use", "id": "srvtoolu_1", "name": "web_search", "input": {} }] }),
            ])
            .unwrap_err()
            .contains("prefill")
        );

        let mut loose = tool("loose");
        loose.input_schema = json!({ "type": "object", "properties": {} });
        let e = request_body(&ModelRequest {
            tools: vec![loose],
            ..request()
        })
        .unwrap_err();
        assert!(
            e.contains("loose") && e.contains("additionalProperties"),
            "{e}"
        );
        let nested = json!({
            "type": "object", "additionalProperties": false,
            "properties": { "filter": { "type": ["object", "null"], "properties": {} } },
        });
        assert!(strict_schema(&nested).unwrap_err().contains("filter"));
        assert!(strict_schema(&json!({ "type": "string" })).is_err());
        assert!(strict_schema(&tool("ok").input_schema).is_ok());
        let twice = request_body(&ModelRequest {
            tools: vec![tool("a"), tool("a")],
            ..request()
        });
        assert!(twice.unwrap_err().contains("twice"));
    }

    /// 생각 블록(서명)·글(한글)·도구 둘이 있는 흐름
    const STREAM: &str = concat!(
        "event: message_start\n",
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_01\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-opus-5-5\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":120,\"cache_creation_input_tokens\":30,\"cache_read_input_tokens\":900,\"output_tokens\":1}}}\n",
        "\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"\"}}\n",
        "\n",
        "event: ping\n",
        "data: {\"type\": \"ping\"}\n",
        "\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"지표를 \"}}\n",
        "\n",
        "event: content_block_delta\r\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"먼저 본다 🙂\"}}\r\n",
        "\r\n",
        ": a comment\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"EqQBCkYIB+/abc==\"}}\n",
        "\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":0}\n",
        "\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n",
        "\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"확인해 \"}}\n",
        "\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"볼게요.\\n\"}}\n",
        "\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":1}\n",
        "\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_01\",\"name\":\"metrics\",\"input\":{}}}\n",
        "\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"name\\\": \\\"vm\"}}\n",
        "\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"-3\\\", \\\"range\\\": \\\"24h\\\"}\"}}\n",
        "\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":2}\n",
        "\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":3,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_02\",\"name\":\"alerts\",\"input\":{}}}\n",
        "\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":3}\n",
        "\n",
        "event: message_delta\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":77}}\n",
        "\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n",
        "\n",
    );

    /// 조각 경계 `cuts`로 잘라 넣어 조립한 응답과 흐름 조각
    fn assemble(
        bytes: &[u8],
        cuts: &[usize],
    ) -> (Result<ModelResponse, ModelError>, Vec<ModelDelta>) {
        let mut deltas = Vec::new();
        let mut sink = |d| deltas.push(d);
        let mut parser = SseParser::default();
        let mut assembler = Assembler::default();
        let mut cuts: Vec<usize> = cuts.iter().map(|c| c % (bytes.len() + 1)).collect();
        cuts.extend([0, bytes.len()]);
        cuts.sort_unstable();
        let mut run = || {
            for pair in cuts.windows(2) {
                for event in parser.feed(&bytes[pair[0]..pair[1]]).map_err(protocol)? {
                    assembler.on_event(&event.data, &mut sink)?;
                }
            }
            Ok(())
        };
        let result = run().and_then(|()| assembler.finish());
        (result, deltas)
    }

    #[test]
    fn a_stream_is_assembled_into_blocks() {
        let (response, mut deltas) = assemble(STREAM.as_bytes(), &[]);
        let response = response.unwrap();
        assert_eq!(response.id, "msg_01");
        assert_eq!(response.model, "claude-opus-5-5");
        assert_eq!(response.stop_reason, StopReason::ToolUse);
        assert_eq!(
            response.content,
            vec![
                json!({ "type": "thinking", "thinking": "지표를 먼저 본다 🙂", "signature": "EqQBCkYIB+/abc==" }),
                json!({ "type": "text", "text": "확인해 볼게요.\n" }),
                json!({ "type": "tool_use", "id": "toolu_01", "name": "metrics",
                        "input": { "name": "vm-3", "range": "24h" } }),
                json!({ "type": "tool_use", "id": "toolu_02", "name": "alerts", "input": {} }),
            ]
        );
        assert_eq!(response.text(), "확인해 볼게요.\n");
        assert_eq!(
            response.tool_calls(),
            vec![
                ToolCall {
                    id: "toolu_01".into(),
                    name: "metrics".into(),
                    input: Ok(json!({ "name": "vm-3", "range": "24h" }))
                },
                ToolCall {
                    id: "toolu_02".into(),
                    name: "alerts".into(),
                    input: Ok(json!({}))
                },
            ]
        );
        assert_eq!(
            response.usage,
            AiUsage {
                input_tokens: 120,
                cache_creation_input_tokens: 30,
                cache_read_input_tokens: 900,
                output_tokens: 77
            }
        );
        assert_eq!(response.usage.counted(), 227);
        assert!(response.fallbacks.is_empty() && !response.served_by_fallback);
        // 사용량은 알려지는 대로 온다: `message_start`(입력·캐시)와 `message_delta`(출력).
        let usage: Vec<u64> = deltas
            .iter()
            .filter_map(|d| match d {
                ModelDelta::Usage(u) => Some(u.counted()),
                _ => None,
            })
            .collect();
        assert_eq!(usage, [151, 227]);
        deltas.retain(|d| !matches!(d, ModelDelta::Usage(_)));
        assert_eq!(
            deltas,
            vec![
                ModelDelta::Thinking("지표를 ".into()),
                ModelDelta::Thinking("먼저 본다 🙂".into()),
                ModelDelta::Text("확인해 ".into()),
                ModelDelta::Text("볼게요.\n".into()),
            ]
        );
        // 되돌려 보낼 메시지는 받은 블록 그대로다.
        assert_eq!(
            response.assistant_message(),
            json!({ "role": "assistant", "content": response.content })
        );
    }

    proptest! {
        /// 성질: 같은 흐름은 어디서 잘라 넣든(한글·이모지 중간, `\r\n` 중간 포함) 같은 응답과 같은 조각이다.
        #[test]
        fn any_split_of_a_stream_gives_the_same_result(cuts in proptest::collection::vec(any::<usize>(), 0..40)) {
            let whole = assemble(STREAM.as_bytes(), &[]);
            prop_assert_eq!(assemble(STREAM.as_bytes(), &cuts), whole);
        }

        /// 성질: SSE 파서는 한 바이트씩 넣어도, 아무렇게나 잘라 넣어도 같은 이벤트열을 낸다.
        #[test]
        fn the_sse_parser_ignores_chunk_boundaries(
            events in proptest::collection::vec(("[a-z_]{0,12}", "[^\r\n]{0,40}", any::<bool>()), 0..12),
            cuts in proptest::collection::vec(any::<usize>(), 0..30),
        ) {
            let mut bytes = Vec::new();
            for (event, data, crlf) in &events {
                let nl = if *crlf { "\r\n" } else { "\n" };
                bytes.extend(format!("event: {event}{nl}data: {data}{nl}{nl}").into_bytes());
            }
            let expected: Vec<SseEvent> = events
                .iter()
                .map(|(event, data, _)| SseEvent { event: event.clone(), data: data.clone() })
                .collect();
            let mut cuts: Vec<usize> = cuts.iter().map(|c| c % (bytes.len() + 1)).collect();
            cuts.extend([0, bytes.len()]);
            cuts.sort_unstable();
            let mut parser = SseParser::default();
            let mut got = Vec::new();
            for pair in cuts.windows(2) {
                got.extend(parser.feed(&bytes[pair[0]..pair[1]]).unwrap());
            }
            prop_assert_eq!(&got, &expected);
            let mut parser = SseParser::default();
            let mut got = Vec::new();
            for byte in &bytes {
                got.extend(parser.feed(std::slice::from_ref(byte)).unwrap());
            }
            prop_assert_eq!(&got, &expected);
        }
    }

    #[test]
    fn the_sse_parser_reads_fields() {
        let mut parser = SseParser::default();
        let events = parser
            .feed(b": hello\nevent: a\ndata: 1\ndata:2\nid: 7\nretry: 5\n\nevent: dropped\n\ndata\n\ndata: tail")
            .unwrap();
        assert_eq!(
            events,
            vec![
                SseEvent {
                    event: "a".into(),
                    data: "1\n2".into()
                },
                SseEvent {
                    event: String::new(),
                    data: String::new()
                },
            ]
        );
        // 끝나지 않은 줄은 이벤트가 아니다.
        assert!(parser.feed(b"").unwrap().is_empty());
        assert!(SseParser::default().feed(b"data: \xff\n\n").is_err());
        let mut parser = SseParser::default();
        assert!(parser.feed(&vec![b'x'; MAX_SSE_LINE]).is_ok());
        assert!(parser.feed(b"x").is_err());
    }

    fn stream_of(events: &[Value]) -> Vec<u8> {
        events
            .iter()
            .flat_map(|e| {
                format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap()).into_bytes()
            })
            .collect()
    }

    fn start(index: u64, block: Value) -> Value {
        json!({ "type": "content_block_start", "index": index, "content_block": block })
    }

    fn tool_json(index: u64, partial: &str) -> Value {
        json!({ "type": "content_block_delta", "index": index,
                "delta": { "type": "input_json_delta", "partial_json": partial } })
    }

    fn stop(reason: &str) -> Value {
        json!({ "type": "message_delta", "delta": { "stop_reason": reason }, "usage": { "output_tokens": 5 } })
    }

    /// `tool_use` 입력은 엄격하게 푼다: 잘렸거나 객체가 아니면 깨진 입력이고, 그 도구는 돌리지 않는다.
    #[test]
    fn tool_input_is_parsed_strictly() {
        let tool_use =
            |id: &str| json!({ "type": "tool_use", "id": id, "name": "metrics", "input": {} });
        let bytes = stream_of(&[
            start(0, tool_use("t1")),
            tool_json(0, "{\"name\": \"vm-3\", \"ran"),
            json!({ "type": "content_block_stop", "index": 0 }),
            start(1, tool_use("t2")),
            tool_json(1, "[1, 2]"),
            json!({ "type": "content_block_stop", "index": 1 }),
            start(2, tool_use("t3")),
            tool_json(2, "{\"name\": \"vm-3\"} trailing"),
            start(3, tool_use("t4")),
            tool_json(3, "{\"name\": \"vm-4\"}"),
            stop("tool_use"),
            json!({ "type": "message_stop" }),
        ]);
        let response = assemble(&bytes, &[]).0.unwrap();
        let calls = response.tool_calls();
        assert_eq!(calls.len(), 4);
        assert!(
            calls[0]
                .input
                .as_ref()
                .unwrap_err()
                .contains("not valid JSON")
        );
        assert!(
            calls[1]
                .input
                .as_ref()
                .unwrap_err()
                .contains("not a JSON object")
        );
        // 끝나지 않은 블록(content_block_stop 없음)도 같은 검사를 거친다.
        assert!(calls[2].input.is_err());
        assert_eq!(calls[3].input, Ok(json!({ "name": "vm-4" })));
        // 되돌려 보낼 블록의 `input`은 객체여야 한다.
        assert_eq!(response.content[0]["input"], json!({}));
    }

    /// 멈춤 까닭이 `tool_use`가 아니면 `tool_use` 블록이 있어도(그럴듯하게 풀려도) 돌릴 도구가 없다.
    #[test]
    fn tools_run_only_when_the_stop_reason_is_tool_use() {
        for (reason, runs) in [
            ("tool_use", true),
            ("max_tokens", false),
            ("refusal", false),
            ("end_turn", false),
            ("pause_turn", false),
            ("model_context_window_exceeded", false),
        ] {
            let bytes = stream_of(&[
                start(
                    0,
                    json!({ "type": "tool_use", "id": "t1", "name": "metrics", "input": {} }),
                ),
                tool_json(0, "{\"name\": \"vm-3\"}"),
                json!({ "type": "content_block_stop", "index": 0 }),
                stop(reason),
                json!({ "type": "message_stop" }),
            ]);
            let response = assemble(&bytes, &[]).0.unwrap();
            assert_eq!(response.stop_reason.as_str(), reason);
            assert_eq!(!response.tool_calls().is_empty(), runs, "{reason}");
        }
    }

    /// 대체 모델 되돌려 보내기 규칙: 마지막 `fallback` 블록 앞의 생각·`redacted_thinking`·`tool_use`는 빼고, 글과
    /// `fallback` 블록은 제자리에, 뒤는 그대로.
    #[test]
    fn fallback_turns_are_echoed_by_the_rule() {
        let thinking =
            |s: &str| json!({ "type": "thinking", "thinking": s, "signature": format!("sig-{s}") });
        let fallback = |from: &str, to: &str| json!({ "type": "fallback", "from": { "model": from }, "to": { "model": to } });
        let content = vec![
            thinking("a"),
            json!({ "type": "text", "text": "partial" }),
            json!({ "type": "tool_use", "id": "t0", "name": "metrics", "input": {} }),
            json!({ "type": "redacted_thinking", "data": "xx" }),
            fallback("claude-opus-5-5", "claude-opus-5"),
            thinking("b"),
            fallback("claude-opus-5", "claude-opus-4-8"),
            thinking("c"),
            json!({ "type": "text", "text": " answer" }),
            json!({ "type": "tool_use", "id": "t1", "name": "alerts", "input": {} }),
        ];
        assert_eq!(
            echo_content(&content),
            vec![
                json!({ "type": "text", "text": "partial" }),
                fallback("claude-opus-5-5", "claude-opus-5"),
                fallback("claude-opus-5", "claude-opus-4-8"),
                thinking("c"),
                json!({ "type": "text", "text": " answer" }),
                json!({ "type": "tool_use", "id": "t1", "name": "alerts", "input": {} }),
            ]
        );
        // 넘어간 적이 없으면 그대로다.
        let plain = vec![thinking("a"), json!({ "type": "text", "text": "x" })];
        assert_eq!(echo_content(&plain), plain);

        // 조립: 넘어간 자리, 응답을 낸 모델, 넘어가기 전의 tool_use는 돌리지 않음, 토큰은 시도의 합
        let mut events = vec![json!({ "type": "message_start", "message": {
            "id": "msg_f", "model": "claude-opus-4-8", "usage": { "input_tokens": 50, "output_tokens": 0 } } })];
        events.extend(
            content
                .iter()
                .enumerate()
                .map(|(i, b)| start(i as u64, b.clone())),
        );
        events.push(
            json!({ "type": "message_delta", "delta": { "stop_reason": "tool_use" },
            "usage": { "output_tokens": 20, "iterations": [
                { "type": "message", "input_tokens": 40, "output_tokens": 10 },
                { "type": "fallback_message", "input_tokens": 50, "output_tokens": 20 }] } }),
        );
        events.push(json!({ "type": "message_stop" }));
        let (response, deltas) = assemble(&stream_of(&events), &[]);
        let response = response.unwrap();
        assert_eq!(response.model, "claude-opus-4-8");
        assert!(response.served_by_fallback);
        assert_eq!(
            response.fallbacks,
            vec![
                Fallback {
                    from: "claude-opus-5-5".into(),
                    to: "claude-opus-5".into()
                },
                Fallback {
                    from: "claude-opus-5".into(),
                    to: "claude-opus-4-8".into()
                },
            ]
        );
        let fallbacks = deltas
            .iter()
            .filter(|d| matches!(d, ModelDelta::Fallback(_)))
            .count();
        assert_eq!(fallbacks, 2);
        assert_eq!(
            response
                .tool_calls()
                .iter()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>(),
            ["t1"]
        );
        assert_eq!(response.usage.counted(), 120);
        assert_eq!(
            response.assistant_message()["content"],
            json!(echo_content(&content))
        );
    }

    /// 흐름 중 `error` 이벤트와 끝나지 않은 흐름
    #[test]
    fn stream_errors_are_classified() {
        let error = |t: &str| {
            let bytes =
                stream_of(&[json!({ "type": "error", "error": { "type": t, "message": "nope" } })]);
            assemble(&bytes, &[]).0.unwrap_err()
        };
        assert_eq!(error("overloaded_error").kind, ModelErrorKind::Server);
        assert_eq!(error("api_error").kind, ModelErrorKind::Server);
        assert_eq!(error("rate_limit_error").kind, ModelErrorKind::RateLimited);
        assert_eq!(error("invalid_request_error").kind, ModelErrorKind::Request);
        assert_eq!(error("authentication_error").kind, ModelErrorKind::Auth);
        assert_eq!(error("something_new").kind, ModelErrorKind::Server);
        assert!(
            error("overloaded_error")
                .message
                .contains("overloaded_error: nope")
        );

        let cut = stream_of(&[start(0, json!({ "type": "text", "text": "" }))]);
        assert_eq!(
            assemble(&cut, &[]).0.unwrap_err().kind,
            ModelErrorKind::Protocol
        );
        let orphan = stream_of(&[json!({ "type": "content_block_stop", "index": 3 })]);
        assert_eq!(
            assemble(&orphan, &[]).0.unwrap_err().kind,
            ModelErrorKind::Protocol
        );
        assert_eq!(
            assemble(b"data: not json\n\n", &[]).0.unwrap_err().kind,
            ModelErrorKind::Protocol
        );
    }

    /// HTTP 상태 → 분류와 사용자에게 보이는 코드
    #[test]
    fn http_errors_are_classified() {
        let body = |t: &str| {
            json!({ "type": "error", "error": { "type": t, "message": "m" },
                                     "request_id": "req_1" })
            .to_string()
        };
        for (status, kind, code) in [
            (400, ModelErrorKind::Request, "ai_provider_request"),
            (401, ModelErrorKind::Auth, "ai_provider_auth"),
            (402, ModelErrorKind::Auth, "ai_provider_auth"),
            (403, ModelErrorKind::Auth, "ai_provider_auth"),
            (404, ModelErrorKind::Request, "ai_provider_request"),
            (413, ModelErrorKind::Request, "ai_provider_request"),
            (429, ModelErrorKind::RateLimited, "ai_provider_unavailable"),
            (500, ModelErrorKind::Server, "ai_provider_unavailable"),
            (529, ModelErrorKind::Server, "ai_provider_unavailable"),
        ] {
            let e = classify(status, None, &body("some_error"));
            assert_eq!((e.kind, e.code(), e.status), (kind, code, Some(status)));
            assert_eq!(
                e.message,
                format!("HTTP {status}: some_error: m (request req_1)")
            );
        }
        let spend = json!({ "type": "error", "error": { "type": "rate_limit_error", "message": "cap",
            "details": { "error_code": "enforced_spend_limit_reached" } } });
        let e = classify(429, None, &spend.to_string());
        assert_eq!(
            (e.kind, e.code()),
            (ModelErrorKind::SpendLimit, "ai_provider_unavailable")
        );
        assert_eq!(
            classify(502, None, "<html>bad gateway</html>").message,
            "HTTP 502"
        );
        let long = classify(400, None, &body(&"x".repeat(2000)));
        assert_eq!(long.message.chars().count(), MAX_ERROR_CHARS);

        assert_eq!(parse_retry_after("3"), Some(Duration::from_secs(3)));
        assert_eq!(parse_retry_after(" 0.5 "), Some(Duration::from_millis(500)));
        assert_eq!(parse_retry_after("-1"), None);
        assert_eq!(parse_retry_after("Wed, 21 Oct 2026 07:28:00 GMT"), None);
    }
}
