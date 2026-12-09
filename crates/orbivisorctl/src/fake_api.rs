//! 시험용 작은 HTTP API 서버(`metrics`·`alerts` 모듈의 시험). 요청 줄·`if-match`·JSON 본문을 남기고, 메서드와 경로에
//! 맞는 상태 코드와 JSON으로 답한다. `ask` 모듈의 시험은 [`fake_api_with`]로 SSE(`text/event-stream`)와 `retry-after`도 낸다.

use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::client::Client;

/// 받은 요청 하나
#[derive(Debug, Clone)]
pub(crate) struct Seen {
    /// 요청 줄(`GET /api/v1/... HTTP/1.1`)
    pub line: String,
    pub if_match: Option<String>,
    /// `last-event-id` 머리(SSE 다시 잇기)
    pub last_event_id: Option<String>,
    /// `orbivisor-client` 머리(바꾼 것의 출처)
    pub client: Option<String>,
    /// JSON 본문(없으면 null)
    pub body: Value,
}

impl Seen {
    pub fn method(&self) -> &str {
        self.line.split(' ').next().unwrap_or("")
    }

    pub fn path(&self) -> &str {
        self.line.split(' ').nth(1).unwrap_or("")
    }
}

/// 답 하나
pub(crate) enum Reply {
    Json(u16, Value),
    /// `retry-after` 머리(초)가 붙은 JSON
    RetryAfter(u16, Value, u64),
    /// `text/event-stream` 몸. 다 보내고 연결을 닫는다(`turn_end` 없이 끝나면 손님이 다시 잇는다).
    Sse(String),
    /// JSON이 아닌 몸(상태, `content-type`, 글 — 사용량 CSV)
    Text(u16, &'static str, String),
}

/// 이벤트들을 SSE 글로(`id:`는 `first_seq`부터, `event:`는 `type`)
pub(crate) fn sse(first_seq: u64, events: &[Value]) -> String {
    let mut out = String::from(": keep-alive\n\n");
    for (i, e) in events.iter().enumerate() {
        out.push_str(&format!(
            "id: {}\nevent: {}\ndata: {e}\n\n",
            first_seq + i as u64,
            e["type"].as_str().unwrap()
        ));
    }
    out
}

pub(crate) type SeenLog = Arc<Mutex<Vec<Seen>>>;

/// `reply(method, path)`가 정한 상태와 JSON으로 답하는 서버를 띄우고 그 서버로 가는 클라이언트를 돌려준다.
pub(crate) async fn fake_api(
    reply: impl Fn(&str, &str) -> (u16, Value) + Send + Sync + 'static,
) -> (Client, SeenLog) {
    fake_api_with(move |seen| {
        let (status, body) = reply(seen.method(), seen.path());
        Reply::Json(status, body)
    })
    .await
}

/// [`fake_api`]와 같고 받은 요청을 보고 [`Reply`]로 답한다.
pub(crate) async fn fake_api_with(
    reply: impl Fn(&Seen) -> Reply + Send + Sync + 'static,
) -> (Client, SeenLog) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen: SeenLog = Arc::default();
    let log = seen.clone();
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut chunk = vec![0; 4096];
            // 머리와 content-length만큼의 본문을 다 읽는다.
            let (head, body) = loop {
                let n = sock.read(&mut chunk).await.unwrap();
                assert!(n > 0, "connection closed mid-request");
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).to_string();
                let Some((head, body)) = text.split_once("\r\n\r\n") else {
                    continue;
                };
                let length = head
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if body.len() >= length {
                    break (head.to_string(), body.to_string());
                }
            };
            let line = head.lines().next().unwrap_or("").to_string();
            let header = |name: &str| {
                head.lines().find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case(name).then(|| v.trim().to_string())
                })
            };
            let seen = Seen {
                line,
                if_match: header("if-match"),
                last_event_id: header("last-event-id"),
                client: header("orbivisor-client"),
                body: serde_json::from_str(&body).unwrap_or(Value::Null),
            };
            log.lock().unwrap().push(seen.clone());
            let (status, extra, body) = match reply(&seen) {
                Reply::Json(status, body) => (status, String::new(), body),
                Reply::RetryAfter(status, body, secs) => {
                    (status, format!("retry-after: {secs}\r\n"), body)
                }
                Reply::Text(status, content_type, text) => {
                    let resp = format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                        text.len()
                    );
                    sock.write_all(resp.as_bytes()).await.unwrap();
                    continue;
                }
                Reply::Sse(text) => {
                    let resp = format!(
                        "HTTP/1.1 200 X\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{text}"
                    );
                    // 손님이 `turn_end`를 읽고 먼저 끊을 수 있다.
                    let _ = sock.write_all(resp.as_bytes()).await;
                    continue;
                }
            };
            let body = if body.is_null() {
                String::new()
            } else {
                body.to_string()
            };
            let resp = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        }
    });
    (Client::new(&base, None, None).unwrap(), seen)
}
