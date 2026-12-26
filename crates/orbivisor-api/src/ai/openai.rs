//! OpenAI 호환 공급자(계획 125-1): `/v1/chat/completions`를 말하는 서버(Ollama·vLLM·LM Studio·TGI·사내 게이트웨이)를 날
//! HTTP로 부른다.
//!
//! - 대화 기록은 Messages API 꼴 그대로 두고 **보낼 때와 받을 때만** 바꾼다([`chat_body`]·[`Assembler`]) — 차례 루프·제안·근거·
//!   가리기·감사는 공급자를 모른다. 생각 블록은 보내지 않고, 받은 추론 글(`reasoning_content`)은 진행 줄로만 보인다(기록에 남기지
//!   않음).
//! - 도구 호출(`tool_calls`)은 이어 붙여 `tool_use` 블록으로 만들고 인자는 **엄격하게** JSON 객체로 푼다(깨지면 기존처럼
//!   `is_error`로 답함). 멈춤 까닭은 Messages API의 것으로 옮긴다([`stop_reason`]).
//! - 재시도·시한·응답 크기 상한·리다이렉트 안 따름·`ca_pem`은 Anthropic 클라이언트와 같은 코드([`with_retries`]·[`http_client`]).
//! - API 키는 선택이다(`Authorization: Bearer`). http 주소에는 루프백일 때만 키를 붙인다 — 설정 검사가 먼저 막고 여기서 한 번 더.

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::StreamExt;
use orbivisor_types::ai::{AiAssistantSpec, AiUsage, http_host_kind};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue, RETRY_AFTER};
use serde_json::{Value, json};

use super::client::{
    Attempt, ClientConfig, MAX_BLOCKS, MAX_TOOL_INPUT, ModelClient, ModelDelta, ModelError,
    ModelErrorKind, ModelRequest, ModelResponse, SseParser, StopReason, ToolChoice, connect,
    error_body, http_client, ident, parse_retry_after, protocol, response_cap, too_large,
    with_retries,
};

/// Ollama 문맥 길이 읽기의 시한
const CONTEXT_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
/// Ollama 문맥 길이 읽기에서 읽는 양
const CONTEXT_PROBE_BYTES: usize = 64 << 10;
/// 도구 호출 id의 최대 글자 수
const MAX_CALL_ID: usize = 64;

// ---- 요청 ----

/// `tool_result` 블록의 `content`(글 또는 글 블록 목록)를 글로
fn result_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Messages API 꼴 메시지 하나 → chat completions 메시지들
fn convert(message: &Value, out: &mut Vec<Value>) -> Result<(), String> {
    let role = message["role"].as_str().unwrap_or_default();
    let blocks = match &message["content"] {
        Value::String(text) => {
            out.push(json!({ "role": role, "content": text }));
            return Ok(());
        }
        Value::Array(blocks) => blocks,
        _ => return Err("a message has no content".into()),
    };
    match role {
        "user" => {
            // 도구 결과가 assistant의 tool_calls 바로 뒤에 와야 하므로 먼저, 글(한도 알림 등)은 그 뒤 user 메시지 하나로.
            let mut text = Vec::new();
            for block in blocks {
                match block["type"].as_str() {
                    Some("tool_result") => out.push(json!({
                        "role": "tool",
                        "tool_call_id": block["tool_use_id"],
                        "content": result_text(&block["content"]),
                    })),
                    Some("text") => text.push(block["text"].as_str().unwrap_or_default()),
                    _ => {}
                }
            }
            if !text.is_empty() {
                out.push(json!({ "role": "user", "content": text.join("\n\n") }));
            }
        }
        "assistant" => {
            let mut text = String::new();
            let mut calls = Vec::new();
            for block in blocks {
                match block["type"].as_str() {
                    Some("text") => text.push_str(block["text"].as_str().unwrap_or_default()),
                    Some("tool_use") => calls.push(json!({
                        "id": block["id"],
                        "type": "function",
                        "function": { "name": block["name"], "arguments": block["input"].to_string() },
                    })),
                    // 생각·대체 모델 블록은 이 공급자에 보내지 않는다.
                    _ => {}
                }
            }
            let mut message = json!({ "role": "assistant", "content": text });
            if !calls.is_empty() {
                message["tool_calls"] = Value::Array(calls);
            }
            out.push(message);
        }
        other => return Err(format!("unknown message role {other:?}")),
    }
    Ok(())
}

/// 요청 몸(chat completions). 도구는 이름 순. `tool_choice: none`이어도 도구 정의는 그대로 보낸다 — 빼면 프롬프트 앞부분이
/// 달라져 로컬 서버의 캐시가 깨지고 대화 전체를 다시 읽는다. `none`을 무시하는 서버는 차례 루프가 도구를 비워 다시 부른다.
pub fn chat_body(request: &ModelRequest) -> Result<Value, String> {
    let (Some(first), Some(last)) = (request.messages.first(), request.messages.last()) else {
        return Err("messages must not be empty".into());
    };
    if first["role"] != "user" || last["role"] != "user" {
        return Err("the first and the last message must be user messages".into());
    }
    let mut messages = Vec::with_capacity(request.messages.len() + 1);
    if !request.system.is_empty() {
        messages.push(json!({ "role": "system", "content": request.system }));
    }
    for message in &request.messages {
        convert(message, &mut messages)?;
    }
    let mut body = json!({
        "model": request.model,
        "max_tokens": request.max_tokens,
        "stream": true,
        "stream_options": { "include_usage": true },
        "messages": messages,
    });
    if !request.tools.is_empty() {
        let mut tools: Vec<_> = request.tools.iter().collect();
        tools.sort_by(|a, b| a.name.cmp(&b.name));
        if tools.windows(2).any(|pair| pair[0].name == pair[1].name) {
            return Err("a tool is defined twice".into());
        }
        body["tools"] = tools
            .into_iter()
            .map(|t| {
                json!({ "type": "function", "function": {
                    "name": t.name, "description": t.description, "parameters": t.input_schema } })
            })
            .collect();
        if request.tool_choice == ToolChoice::None {
            body["tool_choice"] = json!("none");
        }
    }
    Ok(body)
}

// ---- 응답 ----

#[derive(Default)]
struct CallPiece {
    id: String,
    name: String,
    arguments: String,
}

/// 흐름 조각(chunk)을 받아 응답 하나로 조립한다.
#[derive(Default)]
pub(crate) struct Assembler {
    id: String,
    model: String,
    text: String,
    calls: BTreeMap<u64, CallPiece>,
    finish: Option<String>,
    usage: AiUsage,
    /// 글이나 도구 호출을 하나라도 받았다(이 뒤로는 처음부터 다시 하는 재시도를 하지 않는다).
    pub(crate) got_content: bool,
    /// `data: [DONE]`을 받았다.
    pub(crate) done: bool,
}

fn usage_from(usage: &Value) -> AiUsage {
    AiUsage {
        input_tokens: usage["prompt_tokens"].as_u64().unwrap_or(0),
        output_tokens: usage["completion_tokens"].as_u64().unwrap_or(0),
        ..AiUsage::default()
    }
}

/// 오류 몸(`{"error":{"message","type"}}`·`{"error":"…"}`)의 문구
fn error_text(body: &Value) -> Option<String> {
    match &body["error"] {
        Value::String(m) => Some(m.clone()),
        Value::Object(e) => match (
            e.get("type").and_then(Value::as_str),
            e.get("message").and_then(Value::as_str),
        ) {
            (Some(t), Some(m)) => Some(format!("{t}: {m}")),
            (None, Some(m)) => Some(m.to_string()),
            (Some(t), None) => Some(t.to_string()),
            (None, None) => None,
        },
        _ => None,
    }
}

impl Assembler {
    fn tool_delta(&mut self, call: &Value) -> Result<(), ModelError> {
        let index = call["index"].as_u64().unwrap_or(self.calls.len() as u64);
        if !self.calls.contains_key(&index) && self.calls.len() >= MAX_BLOCKS {
            return Err(too_large(format!(
                "the answer has more than {MAX_BLOCKS} tool calls"
            )));
        }
        let piece = self.calls.entry(index).or_default();
        if let Some(id) = call["id"].as_str() {
            piece.id.push_str(id);
        }
        let function = &call["function"];
        if let Some(name) = function["name"].as_str() {
            piece.name.push_str(name);
        }
        // 인자는 글 조각이 보통이고, 몇몇 서버는 객체를 통째로 준다.
        match &function["arguments"] {
            Value::String(a) => piece.arguments.push_str(a),
            Value::Null => {}
            other => piece.arguments.push_str(&other.to_string()),
        }
        if piece.arguments.len() > MAX_TOOL_INPUT
            || piece.id.len() > 4096
            || piece.name.len() > 4096
        {
            return Err(too_large(format!(
                "a tool input is larger than {} KiB",
                MAX_TOOL_INPUT >> 10
            )));
        }
        self.got_content = true;
        Ok(())
    }

    /// `data:` 하나(흐름 조각 또는 `[DONE]`)
    pub(crate) fn on_data(
        &mut self,
        data: &str,
        sink: &mut (dyn FnMut(ModelDelta) + Send),
    ) -> Result<(), ModelError> {
        if data.trim() == "[DONE]" {
            self.done = true;
            return Ok(());
        }
        let chunk: Value =
            serde_json::from_str(data).map_err(|_| protocol("a stream chunk is not JSON"))?;
        if chunk.get("error").is_some_and(|e| !e.is_null()) {
            let text = error_text(&chunk).unwrap_or_else(|| "error".into());
            return Err(ModelError::new(
                ModelErrorKind::Server,
                format!("stream error: {text}"),
            ));
        }
        if self.id.is_empty() {
            self.id = ident(chunk["id"].as_str().unwrap_or_default());
        }
        if let Some(model) = chunk["model"].as_str() {
            self.model = ident(model);
        }
        if chunk.get("usage").is_some_and(Value::is_object) {
            self.usage = usage_from(&chunk["usage"]);
            sink(ModelDelta::Usage(self.usage.clone()));
        }
        let Some(choice) = chunk["choices"]
            .as_array()
            .and_then(|c| c.iter().find(|c| c["index"].as_u64().unwrap_or(0) == 0))
        else {
            return Ok(());
        };
        // 흐름 조각은 `delta`, 흐름이 아닌 답(서버가 `stream`을 무시함)은 `message`
        let delta = if choice["delta"].is_object() {
            &choice["delta"]
        } else {
            &choice["message"]
        };
        for key in ["reasoning_content", "reasoning"] {
            if let Some(thinking) = delta[key].as_str().filter(|t| !t.is_empty()) {
                sink(ModelDelta::Thinking(thinking.into()));
            }
        }
        if let Some(text) = delta["content"].as_str().filter(|t| !t.is_empty()) {
            self.got_content = true;
            self.text.push_str(text);
            sink(ModelDelta::Text(text.into()));
        }
        for call in delta["tool_calls"].as_array().into_iter().flatten() {
            self.tool_delta(call)?;
        }
        if let Some(finish) = choice["finish_reason"].as_str() {
            self.finish = Some(finish.into());
        }
        Ok(())
    }

    pub(crate) fn finish(self) -> Result<ModelResponse, ModelError> {
        let finish = self.finish.as_deref();
        if finish.is_none() && !self.done {
            return Err(protocol("the stream ended before the answer was complete"));
        }
        let mut content = Vec::new();
        if !self.text.is_empty() {
            content.push(json!({ "type": "text", "text": self.text }));
        }
        let mut bad_inputs = BTreeMap::new();
        let mut seen = std::collections::BTreeSet::new();
        for (n, piece) in self.calls.into_values().enumerate() {
            let mut id: String = piece
                .id
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .take(MAX_CALL_ID)
                .collect();
            if id.is_empty() || seen.contains(&id) {
                id = format!("call_{n}");
            }
            seen.insert(id.clone());
            let name: String = piece
                .name
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .take(64)
                .collect();
            let input = if piece.arguments.trim().is_empty() {
                Ok(json!({}))
            } else {
                match serde_json::from_str::<Value>(&piece.arguments) {
                    Ok(input @ Value::Object(_)) => Ok(input),
                    Ok(_) => Err("the tool input is not a JSON object".to_string()),
                    Err(e) => Err(format!("the tool input is not valid JSON: {e}")),
                }
            };
            let input = input.unwrap_or_else(|why| {
                bad_inputs.insert(content.len(), why);
                json!({})
            });
            content.push(json!({ "type": "tool_use", "id": id, "name": name, "input": input }));
        }
        let has_calls = content.iter().any(|b| b["type"] == "tool_use");
        Ok(ModelResponse {
            id: self.id,
            model: self.model,
            stop_reason: stop_reason(finish, has_calls),
            stop_details: None,
            content,
            usage: self.usage,
            fallbacks: Vec::new(),
            served_by_fallback: false,
            bad_inputs,
        })
    }
}

/// `finish_reason` → 멈춤 까닭. 도구 호출이 있으면 `stop`이어도 도구 차례다(Ollama는 `stop`으로 끝내기도 한다). 끝 까닭
/// 없이 `[DONE]`이면 끝난 답으로 본다.
pub fn stop_reason(finish: Option<&str>, has_calls: bool) -> StopReason {
    match finish {
        Some("length") => StopReason::MaxTokens,
        Some("content_filter") => StopReason::Refusal,
        Some("tool_calls" | "function_call" | "stop") | None if has_calls => StopReason::ToolUse,
        Some("stop") | None => StopReason::EndTurn,
        Some(other) => StopReason::Other(ident(other)),
    }
}

/// 200이 아닌 HTTP 응답 → 오류(상태 분류는 Anthropic과 같다)
pub(crate) fn classify(status: u16, retry_after: Option<Duration>, body: &str) -> ModelError {
    let body: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let kind = match status {
        401..=403 => ModelErrorKind::Auth,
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

// ---- 클라이언트 ----

/// http 주소에 키를 붙여도 되나: https거나 루프백 호스트여야 한다(설정 검사의 두 번째 줄).
fn key_may_go_to(url: &reqwest::Url) -> bool {
    url.scheme() == "https" || http_host_kind(url) == Some(true)
}

/// OpenAI 호환 `/v1/chat/completions`
pub struct OpenAiClient {
    http: reqwest::Client,
    url: reqwest::Url,
    auth: Option<HeaderValue>,
    config: ClientConfig,
}

impl OpenAiClient {
    /// `base_url`은 `/v1`까지 준 주소다(요청은 `{base_url}/chat/completions`).
    pub fn new(
        base_url: &str,
        ca_pem: Option<&str>,
        api_key: Option<&str>,
        config: ClientConfig,
    ) -> Result<Self, ModelError> {
        let address = format!("{}/chat/completions", base_url.trim().trim_end_matches('/'));
        let url = reqwest::Url::parse(&address)
            .map_err(|_| ModelError::new(ModelErrorKind::Request, "base_url is not a URL"))?;
        let auth = match api_key {
            None => None,
            Some(key) => {
                if !key_may_go_to(&url) {
                    return Err(ModelError::new(
                        ModelErrorKind::Request,
                        "the API key is only sent over http to a loopback address",
                    ));
                }
                let mut value = HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| {
                    ModelError::new(ModelErrorKind::Auth, "the API key is not valid")
                })?;
                value.set_sensitive(true);
                Some(value)
            }
        };
        Ok(Self {
            http: http_client(ca_pem, url.scheme() == "http")?,
            url,
            auth,
            config,
        })
    }

    pub fn from_spec(spec: &AiAssistantSpec, config: ClientConfig) -> Result<Self, ModelError> {
        let base = spec.base_url.as_deref().ok_or_else(|| {
            ModelError::new(ModelErrorKind::Request, "no provider address is stored")
        })?;
        Self::new(
            base,
            spec.ca_pem.as_deref(),
            spec.api_key.as_deref(),
            config,
        )
    }

    async fn attempt(
        &self,
        body: &Bytes,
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
            .post(self.url.clone())
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "text/event-stream, application/json")
            .body(body.clone());
        if let Some(auth) = &self.auth {
            request = request.header(AUTHORIZATION, auth.clone());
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
        // 흐름을 무시하고 JSON 하나로 답하는 서버도 같은 조립기로 읽는다.
        let whole = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("application/json"));
        let mut stream = response.bytes_stream();
        let mut parser = SseParser::default();
        let mut assembler = Assembler::default();
        let mut raw = Vec::new();
        let mut first = true;
        let mut received = 0usize;
        while !assembler.done {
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
            if whole {
                raw.extend_from_slice(&chunk);
                continue;
            }
            for event in parser.feed(&chunk).map_err(protocol)? {
                let result = assembler.on_data(&event.data, sink);
                *got_content = assembler.got_content;
                result?;
            }
        }
        if whole {
            let text =
                std::str::from_utf8(&raw).map_err(|_| protocol("the answer is not UTF-8"))?;
            assembler.on_data(text, sink)?;
            assembler.done = true;
        }
        assembler.finish()
    }
}

/// OpenAI 호환 호출 하나의 시도들(같은 몸)
struct OpenAiCall<'a> {
    client: &'a OpenAiClient,
    body: Bytes,
    cap: usize,
}

#[async_trait]
impl Attempt for OpenAiCall<'_> {
    async fn attempt(
        &self,
        sink: &mut (dyn FnMut(ModelDelta) + Send),
        got_content: &mut bool,
    ) -> Result<ModelResponse, ModelError> {
        self.client
            .attempt(&self.body, self.cap, sink, got_content)
            .await
    }
}

#[async_trait]
impl ModelClient for OpenAiClient {
    async fn call(
        &self,
        request: &ModelRequest,
        sink: &mut (dyn FnMut(ModelDelta) + Send),
    ) -> Result<ModelResponse, ModelError> {
        let body = chat_body(request)
            .map_err(|e| ModelError::new(ModelErrorKind::Request, format!("request: {e}")))?;
        let call = OpenAiCall {
            client: self,
            body: Bytes::from(body.to_string()),
            cap: response_cap(request.max_tokens),
        };
        with_retries(&self.config, &call, sink).await
    }

    fn wire_body(&self, request: &ModelRequest) -> Result<Value, String> {
        chat_body(request)
    }
}

/// Ollama면 그 모델이 올라간 문맥 길이(`GET /api/ps`의 `context_length`). 같은 호스트에, 키 없이, 3초·64 KiB. Ollama가
/// 아니거나 읽지 못하면 None(웹은 늘 안내를 보인다).
pub async fn ollama_context(spec: &AiAssistantSpec) -> Option<u64> {
    let base = reqwest::Url::parse(spec.base_url.as_deref()?.trim()).ok()?;
    let mut ps = base.clone();
    let prefix = base.path().trim_end_matches('/');
    let prefix = prefix.strip_suffix("/v1").unwrap_or(prefix);
    ps.set_path(&format!("{prefix}/api/ps"));
    let http = http_client(spec.ca_pem.as_deref(), ps.scheme() == "http").ok()?;
    let read = async {
        let response = http.get(ps).send().await.ok()?;
        if response.status() != 200 {
            return None;
        }
        let mut stream = response.bytes_stream();
        let mut raw = Vec::new();
        while let Some(chunk) = stream.next().await {
            raw.extend_from_slice(&chunk.ok()?);
            if raw.len() > CONTEXT_PROBE_BYTES {
                return None;
            }
        }
        let body: Value = serde_json::from_slice(&raw).ok()?;
        body["models"]
            .as_array()?
            .iter()
            .find(|m| m["name"] == spec.model.as_str() || m["model"] == spec.model.as_str())?
            .get("context_length")?
            .as_u64()
    };
    tokio::time::timeout(CONTEXT_PROBE_TIMEOUT, read)
        .await
        .ok()
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::client::ToolDef;

    fn tool(name: &str) -> ToolDef {
        ToolDef {
            name: name.into(),
            description: format!("{name} tool"),
            input_schema: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        }
    }

    fn request(messages: Vec<Value>) -> ModelRequest {
        ModelRequest {
            system: "sys".into(),
            tools: vec![tool("metrics"), tool("alerts")],
            messages,
            ..ModelRequest::new(&AiAssistantSpec {
                model: "qwen3:30b".into(),
                ..AiAssistantSpec::default()
            })
        }
    }

    /// 기록(Messages API 꼴)이 chat completions 꼴로: system, tool_calls, 도구 결과, 한도 알림 글. 생각 블록은 빠진다.
    #[test]
    fn history_is_converted_to_chat_messages() {
        let body = chat_body(&request(vec![
            json!({ "role": "user", "content": "why?" }),
            json!({ "role": "assistant", "content": [
                { "type": "thinking", "thinking": "hmm", "signature": "s" },
                { "type": "text", "text": "Looking." },
                { "type": "tool_use", "id": "c1", "name": "metrics", "input": { "vm": "web" } },
            ]}),
            json!({ "role": "user", "content": [
                { "type": "tool_result", "tool_use_id": "c1", "content": "{\"e\":1}" },
                { "type": "text", "text": "limit reached" },
            ]}),
        ]))
        .unwrap();
        assert_eq!(body["model"], "qwen3:30b");
        assert_eq!(body["stream"], true);
        assert_eq!(body["stream_options"]["include_usage"], true);
        assert!(body.get("thinking").is_none() && body.get("output_config").is_none());
        let m = body["messages"].as_array().unwrap();
        assert_eq!(m[0], json!({ "role": "system", "content": "sys" }));
        assert_eq!(m[1], json!({ "role": "user", "content": "why?" }));
        assert_eq!(m[2]["content"], "Looking.");
        assert_eq!(m[2]["tool_calls"][0]["id"], "c1");
        assert_eq!(m[2]["tool_calls"][0]["function"]["name"], "metrics");
        assert_eq!(
            m[2]["tool_calls"][0]["function"]["arguments"],
            "{\"vm\":\"web\"}"
        );
        assert_eq!(
            m[3],
            json!({ "role": "tool", "tool_call_id": "c1", "content": "{\"e\":1}" })
        );
        assert_eq!(m[4], json!({ "role": "user", "content": "limit reached" }));
        assert_eq!(m.len(), 5);
        // 도구는 이름 순
        let names: Vec<_> = body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["function"]["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["alerts", "metrics"]);
        // tool_choice none도 도구는 그대로 보낸다(앞부분이 같아야 서버의 프롬프트 캐시가 산다)
        let mut none = request(vec![json!({ "role": "user", "content": "x" })]);
        none.tool_choice = ToolChoice::None;
        let none = chat_body(&none).unwrap();
        assert_eq!(none["tools"], body["tools"]);
        assert_eq!(none["tool_choice"], "none");
        // assistant로 끝나는 요청은 받지 않는다
        assert!(
            chat_body(&request(vec![
                json!({ "role": "user", "content": "x" }),
                json!({ "role": "assistant", "content": "y" }),
            ]))
            .is_err()
        );
    }

    fn assemble(
        chunks: &[Value],
        done: bool,
    ) -> (Result<ModelResponse, ModelError>, Vec<ModelDelta>) {
        let mut deltas = Vec::new();
        let mut sink = |d| deltas.push(d);
        let mut assembler = Assembler::default();
        let mut run = || {
            for chunk in chunks {
                assembler.on_data(&chunk.to_string(), &mut sink)?;
            }
            if done {
                assembler.on_data("[DONE]", &mut sink)?;
            }
            Ok(())
        };
        let result = run().and_then(|()| assembler.finish());
        (result, deltas)
    }

    fn delta(d: Value) -> Value {
        json!({ "id": "chatcmpl-1", "model": "qwen3:30b", "choices": [{ "index": 0, "delta": d, "finish_reason": null }] })
    }

    fn finish(reason: &str) -> Value {
        json!({ "id": "chatcmpl-1", "model": "qwen3:30b", "choices": [{ "index": 0, "delta": {}, "finish_reason": reason }] })
    }

    #[test]
    fn a_text_stream_is_assembled() {
        let (r, deltas) = assemble(
            &[
                delta(json!({ "role": "assistant", "content": "VM " })),
                delta(json!({ "reasoning_content": "thinking" })),
                delta(json!({ "content": "3개" })),
                finish("stop"),
                json!({ "choices": [], "usage": { "prompt_tokens": 900, "completion_tokens": 12 } }),
            ],
            true,
        );
        let r = r.unwrap();
        assert_eq!(r.stop_reason, StopReason::EndTurn);
        assert_eq!(r.text(), "VM 3개");
        assert_eq!(r.model, "qwen3:30b");
        assert_eq!((r.usage.input_tokens, r.usage.output_tokens), (900, 12));
        assert!(r.tool_calls().is_empty());
        assert!(deltas.contains(&ModelDelta::Thinking("thinking".into())));
        assert!(deltas.contains(&ModelDelta::Text("3개".into())));
        // 생각 글은 기록에 남지 않는다
        assert_eq!(r.content.len(), 1);
    }

    #[test]
    fn tool_calls_are_assembled_from_pieces() {
        let (r, _) = assemble(
            &[
                delta(
                    json!({ "tool_calls": [{ "index": 0, "id": "call_a", "type": "function",
                    "function": { "name": "find_objects", "arguments": "{\"kind\":" } }] }),
                ),
                delta(
                    json!({ "tool_calls": [{ "index": 0, "function": { "arguments": "\"vm\"}" } }] }),
                ),
                delta(
                    json!({ "tool_calls": [{ "index": 1, "id": "call_b", "function": { "name": "alerts", "arguments": "{oops" } }] }),
                ),
                finish("tool_calls"),
            ],
            true,
        );
        let r = r.unwrap();
        assert_eq!(r.stop_reason, StopReason::ToolUse);
        let calls = r.tool_calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].id, "call_a");
        assert_eq!(calls[0].name, "find_objects");
        assert_eq!(calls[0].input, Ok(json!({ "kind": "vm" })));
        assert!(calls[1].input.is_err());
        // 되돌려 보낼 assistant 메시지는 Messages API 꼴이다
        let back = r.assistant_message();
        assert_eq!(back["content"][0]["type"], "tool_use");
    }

    /// Ollama: 도구 호출이 한 조각에 다 오고 끝 까닭이 `stop`이어도 도구 차례다. id가 없으면 만들어 준다.
    #[test]
    fn ollama_style_tool_calls() {
        let (r, _) = assemble(
            &[
                delta(
                    json!({ "tool_calls": [{ "function": { "name": "cluster_overview", "arguments": "{}" } }] }),
                ),
                delta(
                    json!({ "tool_calls": [{ "id": "bad id!", "function": { "name": "alerts", "arguments": {} } }] }),
                ),
                finish("stop"),
            ],
            true,
        );
        let r = r.unwrap();
        assert_eq!(r.stop_reason, StopReason::ToolUse);
        let calls = r.tool_calls();
        assert_eq!(calls[0].id, "call_0");
        assert_eq!(calls[1].id, "badid");
        assert_eq!(calls[1].input, Ok(json!({})));
    }

    #[test]
    fn stop_reasons_and_broken_streams() {
        assert_eq!(stop_reason(Some("length"), true), StopReason::MaxTokens);
        assert_eq!(
            stop_reason(Some("content_filter"), false),
            StopReason::Refusal
        );
        assert_eq!(stop_reason(None, false), StopReason::EndTurn);
        assert_eq!(
            stop_reason(Some("weird!"), false),
            StopReason::Other("weird".into())
        );
        // [DONE]도 끝 까닭도 없이 끊김 → 프로토콜 오류(재시도 대상)
        let (r, _) = assemble(&[delta(json!({ "content": "half" }))], false);
        assert_eq!(r.unwrap_err().kind, ModelErrorKind::Protocol);
        // 흐름 중 오류
        let (r, _) = assemble(
            &[json!({ "error": { "message": "boom", "type": "server_error" } })],
            true,
        );
        let e = r.unwrap_err();
        assert_eq!(e.kind, ModelErrorKind::Server);
        assert!(e.message.contains("boom"));
        // 흐름이 아닌 답(message)
        let whole = json!({ "id": "x", "model": "m", "choices": [{ "index": 0, "finish_reason": "stop",
            "message": { "role": "assistant", "content": "hi" } }], "usage": { "prompt_tokens": 3, "completion_tokens": 1 } });
        let (r, _) = assemble(&[whole], true);
        assert_eq!(r.unwrap().text(), "hi");
        // 너무 큰 인자
        let big = "x".repeat(MAX_TOOL_INPUT + 1);
        let (r, _) = assemble(
            &[delta(
                json!({ "tool_calls": [{ "index": 0, "function": { "name": "a", "arguments": big } }] }),
            )],
            true,
        );
        assert_eq!(r.unwrap_err().kind, ModelErrorKind::TooLarge);
    }

    #[test]
    fn http_errors_are_classified() {
        let e = classify(
            404,
            None,
            r#"{"error":{"message":"model \"q\" not found","type":"api_error"}}"#,
        );
        assert_eq!(
            (e.kind, e.code()),
            (ModelErrorKind::Request, "ai_provider_request")
        );
        assert!(e.message.contains("not found"));
        assert_eq!(
            classify(401, None, r#"{"error":"bad key"}"#).kind,
            ModelErrorKind::Auth
        );
        assert_eq!(classify(429, None, "").kind, ModelErrorKind::RateLimited);
        assert_eq!(classify(503, None, "<html>").message, "HTTP 503");
        assert!(classify(302, None, "").message.contains("redirect"));
    }

    /// 키는 http면 루프백에만 붙는다(설정 검사를 지나쳐 온 값에도).
    #[test]
    fn the_key_is_not_sent_over_http_off_loopback() {
        let config = ClientConfig::default();
        assert!(
            OpenAiClient::new("http://127.0.0.1:11434/v1", None, Some("k"), config.clone()).is_ok()
        );
        assert!(
            OpenAiClient::new("http://localhost:11434/v1", None, Some("k"), config.clone()).is_ok()
        );
        assert!(
            OpenAiClient::new("http://10.0.0.5:8000/v1", None, Some("k"), config.clone()).is_err()
        );
        assert!(OpenAiClient::new("http://10.0.0.5:8000/v1", None, None, config.clone()).is_ok());
        assert!(OpenAiClient::new("https://llm.corp/v1", None, Some("k"), config).is_ok());
    }
}
