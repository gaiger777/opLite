//! 시험용 가짜 Anthropic Messages API(계획 84 §10). 시험 CA가 서명한 `127.0.0.1` 인증서의 HTTPS로 `POST /v1/messages`를
//! 받는다(설정의 `base_url`은 https만 받으므로 — `ca_pem`으로 이 CA를 믿게 한다). 시험이 대본([`Reply`])을 차례로 넣어
//! 두면 요청마다 하나씩 꺼내 답한다: 흐름(SSE) 메시지 — 글·생각 블록(서명)·`tool_use` 여러 개·`fallback` 블록·`refusal`
//! (`stop_details`)·`max_tokens`로 잘린 `tool_use`·깨진 JSON 도구 입력·흐름 중 `error`·끊김·멈춤 — 또는 HTTP 오류
//! (429 `retry-after`·529·500·401 …). SSE는 **무작위 바이트 경계**(씨앗 고정)로 쪼개 보낸다. 받은 요청(머리·몸)은 모두
//! 남겨 시험이 본다. 대본이 비었는데 요청이 오면 500이다.
#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use orbivisor_peer::pki::{ClusterCa, NodeTls, node_key_and_csr};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

/// 응답의 블록 하나
#[derive(Debug, Clone)]
pub enum Block {
    Text(String),
    Thinking {
        thinking: String,
        signature: String,
    },
    Redacted(String),
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    /// 입력 JSON을 글 그대로 보낸다(잘린 입력·깨진 JSON).
    ToolUseRaw {
        id: String,
        name: String,
        json: String,
    },
    Fallback {
        from: String,
        to: String,
    },
}

/// 블록 `after`개를 보낸 뒤 흐름에 생기는 일
#[derive(Debug, Clone)]
enum Trouble {
    /// SSE `error` 이벤트(`overloaded_error` …)를 보내고 끝낸다.
    Error(String),
    /// 연결을 끊는다.
    Cut,
    /// 더 보내지 않고 연결을 붙잡아 둔다.
    Stall,
}

/// 흐름으로 보낼 메시지 하나
#[derive(Debug, Clone)]
pub struct Message {
    pub model: String,
    pub blocks: Vec<Block>,
    pub stop_reason: String,
    pub stop_details: Option<Value>,
    /// `message_start`의 `usage`
    pub usage: Value,
    pub output_tokens: u64,
    /// `message_delta`의 `usage.iterations`
    pub iterations: Option<Value>,
    /// 응답 머리를 보내기 전에 기다리는 시간
    pub delay: Duration,
    trouble: Option<(usize, Trouble)>,
}

impl Default for Message {
    fn default() -> Self {
        Self {
            model: "claude-opus-5-5".into(),
            blocks: Vec::new(),
            stop_reason: "end_turn".into(),
            stop_details: None,
            usage: json!({ "input_tokens": 100, "cache_creation_input_tokens": 0,
                           "cache_read_input_tokens": 0, "output_tokens": 1 }),
            output_tokens: 20,
            iterations: None,
            delay: Duration::ZERO,
            trouble: None,
        }
    }
}

impl Message {
    /// 글 하나로 끝나는 답(`end_turn`)
    pub fn text(text: &str) -> Self {
        Self::default().with(Block::Text(text.into()))
    }

    pub fn with(mut self, block: Block) -> Self {
        self.blocks.push(block);
        self
    }

    pub fn thinking(self, thinking: &str, signature: &str) -> Self {
        self.with(Block::Thinking {
            thinking: thinking.into(),
            signature: signature.into(),
        })
    }

    /// `tool_use` 블록을 더하고 멈춤 까닭을 `tool_use`로
    pub fn tool_use(mut self, id: &str, name: &str, input: Value) -> Self {
        self.stop_reason = "tool_use".into();
        self.with(Block::ToolUse {
            id: id.into(),
            name: name.into(),
            input,
        })
    }

    /// 입력 JSON을 글 그대로 보내는 `tool_use`(잘림·깨짐). 멈춤 까닭은 바꾸지 않는다.
    pub fn tool_use_raw(self, id: &str, name: &str, json: &str) -> Self {
        self.with(Block::ToolUseRaw {
            id: id.into(),
            name: name.into(),
            json: json.into(),
        })
    }

    pub fn fallback(self, from: &str, to: &str) -> Self {
        self.with(Block::Fallback {
            from: from.into(),
            to: to.into(),
        })
    }

    pub fn stop(mut self, reason: &str) -> Self {
        self.stop_reason = reason.into();
        self
    }

    /// `refusal`로 멈춘다(`category`가 없으면 `stop_details`는 null).
    pub fn refusal(mut self, category: Option<&str>) -> Self {
        self.stop_reason = "refusal".into();
        self.stop_details = category.map(|c| {
            json!({ "type": "refusal", "category": c, "explanation": "declined by a safety classifier" })
        });
        self
    }

    pub fn model(mut self, model: &str) -> Self {
        self.model = model.into();
        self
    }

    pub fn iterations(mut self, iterations: Value) -> Self {
        self.iterations = Some(iterations);
        self
    }

    pub fn delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    /// 블록 `after`개 뒤에 SSE `error` 이벤트를 보내고 끝낸다.
    pub fn then_error(mut self, after: usize, error_type: &str) -> Self {
        self.trouble = Some((after, Trouble::Error(error_type.into())));
        self
    }

    /// 블록 `after`개 뒤에 연결을 끊는다.
    pub fn then_cut(mut self, after: usize) -> Self {
        self.trouble = Some((after, Trouble::Cut));
        self
    }

    /// 블록 `after`개 뒤에 더 보내지 않고 붙잡아 둔다.
    pub fn then_stall(mut self, after: usize) -> Self {
        self.trouble = Some((after, Trouble::Stall));
        self
    }

    /// SSE 이벤트열과 그 뒤에 생길 일
    fn events(&self) -> (Vec<Value>, Option<Trouble>) {
        let mut events = vec![json!({ "type": "message_start", "message": {
            "id": "msg_fake", "type": "message", "role": "assistant", "model": self.model,
            "content": [], "stop_reason": null, "stop_sequence": null, "usage": self.usage } })];
        for (i, block) in self.blocks.iter().enumerate() {
            if let Some((after, trouble)) = &self.trouble
                && *after == i
            {
                return (events, Some(trouble.clone()));
            }
            let start = |block: Value| json!({ "type": "content_block_start", "index": i, "content_block": block });
            let delta =
                |delta: Value| json!({ "type": "content_block_delta", "index": i, "delta": delta });
            match block {
                Block::Text(text) => {
                    events.push(start(json!({ "type": "text", "text": "" })));
                    events.extend(
                        pieces(text, 7).map(|p| delta(json!({ "type": "text_delta", "text": p }))),
                    );
                }
                Block::Thinking {
                    thinking,
                    signature,
                } => {
                    events.push(start(
                        json!({ "type": "thinking", "thinking": "", "signature": "" }),
                    ));
                    events.extend(
                        pieces(thinking, 9)
                            .map(|p| delta(json!({ "type": "thinking_delta", "thinking": p }))),
                    );
                    events.push(delta(
                        json!({ "type": "signature_delta", "signature": signature }),
                    ));
                }
                Block::Redacted(data) => {
                    events.push(start(json!({ "type": "redacted_thinking", "data": data })));
                }
                Block::ToolUse { id, name, input } => {
                    events.push(start(
                        json!({ "type": "tool_use", "id": id, "name": name, "input": {} }),
                    ));
                    events.extend(
                        pieces(&input.to_string(), 11).map(|p| {
                            delta(json!({ "type": "input_json_delta", "partial_json": p }))
                        }),
                    );
                }
                Block::ToolUseRaw {
                    id,
                    name,
                    json: raw,
                } => {
                    events.push(start(
                        json!({ "type": "tool_use", "id": id, "name": name, "input": {} }),
                    ));
                    events.extend(
                        pieces(raw, 11).map(|p| {
                            delta(json!({ "type": "input_json_delta", "partial_json": p }))
                        }),
                    );
                }
                Block::Fallback { from, to } => {
                    events.push(start(
                        json!({ "type": "fallback", "from": { "model": from },
                                              "to": { "model": to } }),
                    ));
                }
            }
            events.push(json!({ "type": "content_block_stop", "index": i }));
            if i == 0 {
                events.push(json!({ "type": "ping" }));
            }
        }
        if let Some((_, trouble)) = &self.trouble {
            return (events, Some(trouble.clone()));
        }
        let mut usage = json!({ "output_tokens": self.output_tokens });
        if let Some(iterations) = &self.iterations {
            usage["iterations"] = iterations.clone();
        }
        events.push(json!({ "type": "message_delta",
            "delta": { "stop_reason": self.stop_reason, "stop_sequence": null,
                       "stop_details": self.stop_details },
            "usage": usage }));
        events.push(json!({ "type": "message_stop" }));
        (events, None)
    }
}

/// 글을 `size` 글자씩
fn pieces(text: &str, size: usize) -> impl Iterator<Item = String> {
    let chars: Vec<char> = text.chars().collect();
    chars
        .chunks(size)
        .map(|c| c.iter().collect::<String>())
        .collect::<Vec<_>>()
        .into_iter()
}

fn sse(event: &Value) -> String {
    format!(
        "event: {}\ndata: {event}\n\n",
        event["type"].as_str().unwrap()
    )
}

/// 요청 하나에 대한 답
#[derive(Debug, Clone)]
pub enum Reply {
    Message(Box<Message>),
    Http {
        status: u16,
        retry_after: Option<String>,
        body: Value,
    },
    /// 리다이렉트(`Location` 머리 — 몸 없음)
    Redirect {
        status: u16,
        location: String,
    },
}

impl From<Message> for Reply {
    fn from(message: Message) -> Self {
        Reply::Message(Box::new(message))
    }
}

impl Reply {
    /// Messages API 꼴의 HTTP 오류(상태에 맞는 오류 `type`)
    pub fn error(status: u16) -> Reply {
        let (error_type, message) = match status {
            400 => ("invalid_request_error", "max_tokens: must be at least 1"),
            401 => ("authentication_error", "invalid x-api-key"),
            403 => ("permission_error", "not allowed for this credential"),
            404 => ("not_found_error", "model: claude-nope"),
            429 => ("rate_limit_error", "rate limited"),
            529 => ("overloaded_error", "Overloaded"),
            _ => ("api_error", "Internal server error"),
        };
        Reply::Http {
            status,
            retry_after: None,
            body: json!({ "type": "error", "error": { "type": error_type, "message": message },
                          "request_id": "req_fake" }),
        }
    }

    /// 429와 `retry-after`(초)
    pub fn rate_limited(retry_after: &str) -> Reply {
        match Reply::error(429) {
            Reply::Http { status, body, .. } => Reply::Http {
                status,
                retry_after: Some(retry_after.into()),
                body,
            },
            other => other,
        }
    }

    /// `location`으로 가라는 리다이렉트(307 …)
    pub fn redirect(status: u16, location: &str) -> Reply {
        Reply::Redirect {
            status,
            location: location.into(),
        }
    }

    /// 월 지출 한도 429(`retry-after` 없음, `enforced_spend_limit_reached`)
    pub fn spend_limit() -> Reply {
        Reply::Http {
            status: 429,
            retry_after: None,
            body: json!({ "type": "error", "error": { "type": "rate_limit_error",
                "message": "You have reached your specified API usage limits.",
                "details": { "error_code": "enforced_spend_limit_reached" } },
                "request_id": "req_fake" }),
        }
    }
}

/// 받은 요청 하나
#[derive(Debug, Clone)]
pub struct Recorded {
    pub headers: HeaderMap,
    /// 받은 몸 바이트 그대로
    pub raw: Vec<u8>,
    pub body: Value,
}

impl Recorded {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }
}

struct Inner {
    script: VecDeque<Reply>,
    requests: Vec<Recorded>,
    /// SSE 쪼개기의 난수 상태(xorshift, 씨앗 고정)
    rng: u64,
}

impl Inner {
    fn next(&mut self) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        self.rng
    }

    /// 1–48바이트 조각으로(글자·줄바꿈 중간에서도 자른다)
    fn split(&mut self, bytes: &[u8]) -> Vec<Bytes> {
        let mut chunks = Vec::new();
        let mut rest = bytes;
        while !rest.is_empty() {
            let n = (1 + self.next() % 48).min(rest.len() as u64) as usize;
            chunks.push(Bytes::copy_from_slice(&rest[..n]));
            rest = &rest[n..];
        }
        chunks
    }
}

type Site = Arc<Mutex<Inner>>;

async fn messages(State(site): State<Site>, headers: HeaderMap, raw: Bytes) -> Response {
    let reply = {
        let mut inner = site.lock().unwrap();
        inner.requests.push(Recorded {
            headers,
            body: serde_json::from_slice(&raw).unwrap_or(Value::Null),
            raw: raw.to_vec(),
        });
        inner.script.pop_front()
    };
    let message = match reply {
        None => {
            let body = json!({ "type": "error", "error": { "type": "api_error",
                               "message": "fake Anthropic: the script is empty" } });
            return (StatusCode::INTERNAL_SERVER_ERROR, axum::Json(body)).into_response();
        }
        Some(Reply::Http {
            status,
            retry_after,
            body,
        }) => {
            let mut response =
                (StatusCode::from_u16(status).unwrap(), axum::Json(body)).into_response();
            if let Some(retry_after) = retry_after {
                response
                    .headers_mut()
                    .insert(header::RETRY_AFTER, retry_after.parse().unwrap());
            }
            return response;
        }
        Some(Reply::Redirect { status, location }) => {
            return (
                StatusCode::from_u16(status).unwrap(),
                [(header::LOCATION, location)],
            )
                .into_response();
        }
        Some(Reply::Message(message)) => message,
    };
    tokio::time::sleep(message.delay).await;
    let (mut events, trouble) = message.events();
    if let Some(Trouble::Error(error_type)) = &trouble {
        events.push(
            json!({ "type": "error", "error": { "type": error_type, "message": "Overloaded" } }),
        );
    }
    let bytes: String = events.iter().map(sse).collect();
    let chunks = site.lock().unwrap().split(bytes.as_bytes());
    let sent = futures_util::stream::iter(chunks).then(|chunk| async {
        tokio::task::yield_now().await;
        Ok::<_, std::io::Error>(chunk)
    });
    let body = match trouble {
        Some(Trouble::Cut) => Body::from_stream(sent.chain(futures_util::stream::once(async {
            Err(std::io::Error::other("cut"))
        }))),
        Some(Trouble::Stall) => Body::from_stream(sent.chain(futures_util::stream::pending())),
        _ => Body::from_stream(sent),
    };
    ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
}

pub struct FakeAnthropic {
    /// `https://127.0.0.1:<port>` — 설정의 `base_url`
    pub base_url: String,
    /// 서버 인증서에 서명한 CA(PEM) — 설정의 `ca_pem`
    pub ca_pem: String,
    site: Site,
    server: JoinHandle<()>,
}

impl FakeAnthropic {
    pub async fn start() -> FakeAnthropic {
        let ca = ClusterCa::generate("fake-anthropic").unwrap();
        let (key_pem, csr) = node_key_and_csr().unwrap();
        let sans = ["localhost".to_string(), "127.0.0.1".to_string()];
        let tls = NodeTls {
            ca_pem: ca.cert_pem.clone(),
            cert_pem: ca.sign_node(&csr, uuid::Uuid::new_v4(), &sans).unwrap(),
            key_pem,
        };
        let config = orbivisor_peer::tls::api_server_config(&tls).unwrap();
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("https://{}", tcp.local_addr().unwrap());
        let listener = orbivisor_peer::tls::TlsListener::new(tcp, config).unwrap();
        let site: Site = Arc::new(Mutex::new(Inner {
            script: VecDeque::new(),
            requests: Vec::new(),
            rng: 0x84_5eed_2026_1202,
        }));
        let app = axum::Router::new()
            .route("/v1/messages", axum::routing::post(messages))
            .with_state(site.clone());
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        FakeAnthropic {
            base_url,
            ca_pem: ca.cert_pem,
            site,
            server,
        }
    }

    /// 대본 끝에 답 하나를 더한다.
    pub fn push(&self, reply: impl Into<Reply>) {
        self.site.lock().unwrap().script.push_back(reply.into());
    }

    /// 아직 쓰지 않은 답의 수
    pub fn left(&self) -> usize {
        self.site.lock().unwrap().script.len()
    }

    /// 지금까지 받은 요청
    pub fn requests(&self) -> Vec<Recorded> {
        self.site.lock().unwrap().requests.clone()
    }
}

impl Drop for FakeAnthropic {
    fn drop(&mut self) {
        self.server.abort();
    }
}
