//! 부하 분산 프록시 VM(계획 178-2) 안의 에이전트에 묻는다([`orbivisor_restore::proxy`]). 물을 때마다 새로 붙고 끊는다: 앞서 답이
//! 끊겼어도 에이전트는 끊긴 것을 보고 처음부터 읽는다. 그래서 실패한 뒤에는 1초 넘게 쉬었다가 묻는다.
//!
//! 답은 손님의 네트워크에서 온 바이트를 읽는 VM이 보낸 것이다. 크기와 수를 묶고, 글은 보이는 글자만 남긴다.

use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use orbivisor_restore::proto::{AgentError, Frame, FrameDecoder, FrameKind};
use orbivisor_restore::proxy::{ProxyReply, ProxyRequest, ProxyRow, ProxyStatus};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

/// 통계 줄 수의 상한(리스너와 규칙마다 frontend·backend와 멤버를 넉넉히 센 값)
const MAX_ROWS: usize = 4096;
/// 답 하나의 크기의 상한
const MAX_REPLY: usize = 4 << 20;
const MAX_TEXT: usize = 512;

#[derive(Debug, thiserror::Error)]
pub enum ProxyError {
    /// 붙지 못했거나 답이 없거나 답이 규약과 다르다.
    #[error("the proxy does not answer: {0}")]
    NoAnswer(String),
    /// 에이전트가 거절했다. 쓰던 설정은 그대로다.
    #[error("{0}")]
    Refused(String),
}

fn no_answer(e: impl std::fmt::Display) -> ProxyError {
    ProxyError::NoAnswer(e.to_string())
}

fn clean(text: &str) -> String {
    let visible = text.chars().map(|c| if c.is_control() { ' ' } else { c });
    visible.take(MAX_TEXT).collect()
}

/// 물음 하나와 그 답
pub async fn ask(
    socket: &Path,
    request: &ProxyRequest,
    timeout: Duration,
) -> Result<(ProxyStatus, Vec<ProxyRow>), ProxyError> {
    tokio::time::timeout(timeout, exchange(socket, request))
        .await
        .map_err(|_| no_answer("timed out"))?
}

async fn exchange(
    socket: &Path,
    request: &ProxyRequest,
) -> Result<(ProxyStatus, Vec<ProxyRow>), ProxyError> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    // 데몬을 다시 시작해도 앞 데몬의 물음과 번호가 겹치지 않게 한다.
    let stream = NEXT
        .fetch_add(1, Ordering::Relaxed)
        .wrapping_add(std::process::id() << 12)
        | 1 << 31;
    let mut port = UnixStream::connect(socket).await.map_err(no_answer)?;
    let frame = Frame::json(stream, FrameKind::Req, request);
    port.write_all(&frame.encode()).await.map_err(no_answer)?;

    let mut decoder = FrameDecoder::new();
    let mut buffer = vec![0; 64 << 10];
    let mut status = None;
    let mut rows = Vec::new();
    let mut size = 0;
    loop {
        while let Some(frame) = decoder.next_frame().map_err(no_answer)? {
            if frame.stream != stream {
                continue;
            }
            match frame.kind {
                FrameKind::Resp => match frame.parse::<ProxyReply>().map_err(no_answer)? {
                    ProxyReply::Status(s) => status = Some(s),
                    ProxyReply::Servers { rows: more } => rows.extend(more),
                },
                FrameKind::End => {
                    let mut status = status.ok_or_else(|| no_answer("no status"))?;
                    status.image_version = clean(&status.image_version);
                    status.last_error = status.last_error.as_deref().map(clean);
                    return Ok((status, rows));
                }
                FrameKind::Err => {
                    let e: AgentError = frame.parse().map_err(no_answer)?;
                    return Err(ProxyError::Refused(clean(&e.message)));
                }
                _ => return Err(no_answer("unexpected frame")),
            }
            if rows.len() > MAX_ROWS {
                return Err(no_answer("too many rows"));
            }
        }
        match port.read(&mut buffer).await.map_err(no_answer)? {
            0 => return Err(no_answer("closed")),
            n => {
                size += n;
                if size > MAX_REPLY {
                    return Err(no_answer("the answer is too long"));
                }
                decoder.push(&buffer[..n]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_restore::proto::ErrorCode;
    use tokio::net::UnixListener;

    use super::*;

    /// 요청의 흐름 번호를 받아 답을 만드는 가짜 에이전트에 한 번 묻는다.
    async fn answered(
        reply: impl Fn(u32) -> Vec<u8> + Send + 'static,
    ) -> Result<(ProxyStatus, Vec<ProxyRow>), ProxyError> {
        let dir = tempfile::Builder::new()
            .prefix("lbp")
            .tempdir_in("/tmp")
            .unwrap();
        let path = dir.path().join("s");
        let listener = UnixListener::bind(&path).unwrap();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut decoder = FrameDecoder::new();
            let mut buffer = [0; 4096];
            let frame = loop {
                if let Some(f) = decoder.next_frame().unwrap() {
                    break f;
                }
                let n = s.read(&mut buffer).await.unwrap();
                decoder.push(&buffer[..n]);
            };
            assert_eq!(frame.parse::<ProxyRequest>().unwrap(), ProxyRequest::Status);
            s.write_all(&reply(frame.stream)).await.unwrap();
            // 끊지 않고 둔다.
            let _ = s.read(&mut buffer).await;
        });
        ask(&path, &ProxyRequest::Status, Duration::from_millis(500)).await
    }

    fn resp(stream: u32, reply: &ProxyReply) -> Vec<u8> {
        Frame::json(stream, FrameKind::Resp, reply).encode()
    }

    fn servers(n: usize) -> ProxyReply {
        ProxyReply::Servers {
            rows: vec![ProxyRow::default(); n],
        }
    }

    #[tokio::test]
    async fn an_answer_is_collected_until_its_end() {
        let (status, rows) = answered(|id| {
            let status = ProxyStatus {
                running: true,
                last_error: Some("a\n\u{1b}[31mb".into()),
                ..Default::default()
            };
            // 앞 데몬이 받지 않고 떠난 답은 버린다.
            let mut out = resp(id - 1, &servers(7));
            out.extend(Frame::end(id - 1).encode());
            out.extend(resp(id, &ProxyReply::Status(status)));
            out.extend(resp(id, &servers(2)));
            out.extend(resp(id, &servers(1)));
            out.extend(Frame::end(id).encode());
            out
        })
        .await
        .unwrap();
        assert!(status.running);
        assert_eq!(status.last_error.as_deref(), Some("a  [31mb"));
        assert_eq!(rows.len(), 3);
    }

    #[tokio::test]
    async fn a_refusal_carries_its_reason() {
        let e = answered(|id| {
            let e = AgentError::new(ErrorCode::Io, "HAProxy refused the configuration");
            Frame::json(id, FrameKind::Err, &e).encode()
        });
        let e = e.await.unwrap_err();
        assert!(
            matches!(&e, ProxyError::Refused(m) if m.contains("refused")),
            "{e}"
        );
    }

    #[tokio::test]
    async fn a_broken_or_endless_answer_is_no_answer() {
        let cases: [fn(u32) -> Vec<u8>; 5] = [
            |_| Vec::new(),
            |_| vec![0xff; 64],
            |id| Frame::end(id).encode(),
            |id| Frame::new(id, FrameKind::Resp, b"{}".to_vec()).encode(),
            |id| (0..9).flat_map(|_| resp(id, &servers(500))).collect(),
        ];
        for (i, reply) in cases.into_iter().enumerate() {
            let e = answered(reply).await.unwrap_err();
            assert!(matches!(e, ProxyError::NoAnswer(_)), "{i}: {e}");
        }
    }
}
