//! 클러스터 사이 옮기기 통로 시험(계획 90-6)의 도우미: 받는 소켓의 바이트 메아리 서버, 정해진 무작위 바이트, 왕복 해시.

use std::path::Path;

use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;

/// 메아리 서버의 사건
#[derive(Debug, PartialEq, Eq)]
pub enum Echo {
    /// 연결을 받았다
    Accepted,
    /// 상대가 쓰기를 닫았다(EOF) — 받은 바이트 수
    Eof(u64),
}

/// `path`(디렉터리를 만든다)에서 듣고 연결마다 받은 것을 돌려보낸다. EOF면 쓰기를 닫는다. 받은 바이트의 첫 바이트가 `!`면
/// 곧바로 연결을 버린다(대상이 끊는 시험).
pub fn echo_server(path: &Path) -> (tokio::task::JoinHandle<()>, mpsc::UnboundedReceiver<Echo>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path).unwrap();
    let (tx, rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(async move {
        while let Ok((conn, _)) = listener.accept().await {
            let _ = tx.send(Echo::Accepted);
            let tx = tx.clone();
            tokio::spawn(echo(conn, tx));
        }
    });
    (task, rx)
}

async fn echo(conn: UnixStream, tx: mpsc::UnboundedSender<Echo>) {
    let (mut r, mut w) = conn.into_split();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = match r.read(&mut buf).await {
            Ok(n) => n,
            Err(_) => return,
        };
        if n == 0 {
            let _ = tx.send(Echo::Eof(total));
            let _ = w.shutdown().await;
            return;
        }
        if total == 0 && buf[0] == b'!' {
            return;
        }
        total += n as u64;
        if w.write_all(&buf[..n]).await.is_err() {
            return;
        }
    }
}

/// 정해진 무작위 바이트(xorshift)
pub fn pattern(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend_from_slice(&x.to_le_bytes());
    }
    out.truncate(len);
    out
}

pub fn sha256(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// `stream`에 `data`를 쓰고 쓰기를 닫으며, 함께 EOF까지 읽은 것의 (바이트 수, 해시)를 돌려준다.
pub async fn round_trip(stream: UnixStream, data: &[u8]) -> (usize, String) {
    let (mut r, mut w) = stream.into_split();
    let write = async {
        for chunk in data.chunks(256 * 1024) {
            w.write_all(chunk).await.unwrap();
        }
        w.shutdown().await.unwrap();
    };
    let read = async {
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 256 * 1024];
        let mut total = 0;
        loop {
            let n = r.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            total += n;
        }
        (total, hex::encode(hasher.finalize()))
    };
    let ((), got) = tokio::join!(write, read);
    got
}
