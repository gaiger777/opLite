//! 시험용 가짜 OpenAI 호환 서버(계획 125-1 — Ollama 흉내). 평문 HTTP `127.0.0.1`(설정의 `allow_http` 루프백 길)로
//! `POST /v1/chat/completions`와 `GET /api/ps`를 받는다. 시험이 대본([`Reply`])을 차례로 넣어 두면 요청마다 하나씩 꺼내
//! 답한다: 흐름(SSE `data:` 조각 … `[DONE]`) 또는 HTTP 오류. 받은 요청(머리·몸)은 모두 남긴다. 대본이 비면 500.
#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

/// 대본의 답 하나
#[derive(Debug, Clone)]
pub enum Reply {
    /// 흐름 조각들(각각 `data:` 한 줄), 끝에 `[DONE]`
    Stream(Vec<Value>),
    /// HTTP 오류(상태, 몸)
    Status(u16, Value),
}

impl Reply {
    /// 글 답(조각 둘 + 끝 + 사용량)
    pub fn text(text: &str) -> Reply {
        let (a, b) = text.split_at(
            text.char_indices()
                .nth(text.chars().count() / 2)
                .map_or(0, |(i, _)| i),
        );
        Reply::Stream(vec![
            chunk(json!({ "role": "assistant", "content": a }), None),
            chunk(json!({ "content": b }), None),
            chunk(json!({}), Some("stop")),
            json!({ "id": "chatcmpl-1", "model": MODEL, "choices": [],
                    "usage": { "prompt_tokens": 1200, "completion_tokens": 20 } }),
        ])
    }

    /// 도구 호출(Ollama처럼 한 조각에 통째로, 끝 까닭 `tool_calls`)
    pub fn tools(calls: &[(&str, &str, Value)]) -> Reply {
        let calls: Vec<Value> = calls
            .iter()
            .enumerate()
            .map(|(i, (id, name, args))| {
                json!({ "index": i, "id": id, "type": "function",
                        "function": { "name": name, "arguments": args.to_string() } })
            })
            .collect();
        Reply::Stream(vec![
            chunk(
                json!({ "role": "assistant", "content": "", "tool_calls": calls }),
                None,
            ),
            chunk(json!({}), Some("tool_calls")),
            json!({ "id": "chatcmpl-1", "model": MODEL, "choices": [],
                    "usage": { "prompt_tokens": 1000, "completion_tokens": 30 } }),
        ])
    }
}

pub const MODEL: &str = "qwen3:30b-a3b-instruct-2507-q4_K_M";

fn chunk(delta: Value, finish: Option<&str>) -> Value {
    json!({ "id": "chatcmpl-1", "object": "chat.completion.chunk", "model": MODEL,
            "choices": [{ "index": 0, "delta": delta, "finish_reason": finish }] })
}

#[derive(Debug, Clone)]
pub struct Recorded {
    pub headers: HeaderMap,
    pub body: Value,
}

impl Recorded {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }
}

#[derive(Default)]
struct Inner {
    script: VecDeque<Reply>,
    requests: Vec<Recorded>,
    /// `/api/ps`가 알릴 문맥 길이(없으면 404)
    context: Option<u64>,
}

type Site = Arc<Mutex<Inner>>;

pub struct FakeOpenAi {
    /// `http://127.0.0.1:<port>/v1` — 설정의 `base_url`
    pub base_url: String,
    site: Site,
    server: JoinHandle<()>,
}

async fn completions(State(site): State<Site>, headers: HeaderMap, body: String) -> Response {
    let reply = {
        let mut inner = site.lock().unwrap();
        inner.requests.push(Recorded {
            headers,
            body: serde_json::from_str(&body).unwrap_or(Value::Null),
        });
        inner.script.pop_front()
    };
    match reply {
        None => (StatusCode::INTERNAL_SERVER_ERROR, "no scripted reply").into_response(),
        Some(Reply::Status(status, body)) => (
            StatusCode::from_u16(status).unwrap(),
            [(header::CONTENT_TYPE, "application/json")],
            body.to_string(),
        )
            .into_response(),
        Some(Reply::Stream(chunks)) => {
            let mut text = String::new();
            for c in chunks {
                text.push_str(&format!("data: {c}\n\n"));
            }
            text.push_str("data: [DONE]\n\n");
            ([(header::CONTENT_TYPE, "text/event-stream")], text).into_response()
        }
    }
}

async fn ps(State(site): State<Site>) -> Response {
    match site.lock().unwrap().context {
        Some(n) => axum::Json(json!({ "models": [
            { "name": "other:7b", "model": "other:7b", "context_length": 2048 },
            { "name": MODEL, "model": MODEL, "context_length": n },
        ]}))
        .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

impl FakeOpenAi {
    pub async fn start() -> FakeOpenAi {
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}/v1", tcp.local_addr().unwrap());
        let site: Site = Arc::default();
        let app = axum::Router::new()
            .route("/v1/chat/completions", axum::routing::post(completions))
            .route("/api/ps", axum::routing::get(ps))
            .with_state(site.clone());
        let server = tokio::spawn(async move {
            let _ = axum::serve(tcp, app).await;
        });
        FakeOpenAi {
            base_url,
            site,
            server,
        }
    }

    pub fn push(&self, reply: Reply) {
        self.site.lock().unwrap().script.push_back(reply);
    }

    pub fn set_context(&self, tokens: Option<u64>) {
        self.site.lock().unwrap().context = tokens;
    }

    pub fn requests(&self) -> Vec<Recorded> {
        self.site.lock().unwrap().requests.clone()
    }
}

impl Drop for FakeOpenAi {
    fn drop(&mut self) {
        self.server.abort();
    }
}
