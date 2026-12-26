//! 저장된 비밀 잠그기(계획 172)를 도는 데몬으로: 새 클러스터는 처음부터 잠그고, 위트니스는 키를 받지 못하고, 늦게 합류한 노드는 받고,
//! 교체는 꺼진 노드를 기다리고 도중에 리더가 죽어도 이어 가며, 키 파일을 잃은 노드는 다시 받는다.

mod common;

use std::path::Path;

use common::{Daemon, eventually};
use serde_json::{Value, json};

const MARK: &str = "MARK-hook-3f1c";

/// 디렉터리의 어느 파일에든 `needle`이 있는지
fn holds(dir: &Path, needle: &str) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|e| {
            let path = e.path();
            if path.is_dir() {
                return holds(&path, needle);
            }
            std::fs::read(&path)
                .is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle.as_bytes()))
        })
    })
}

async fn status(d: &Daemon) -> Value {
    match d.ctl(&["-o", "json", "cluster", "secrets", "status"]).await {
        Ok(s) => serde_json::from_str(&s).unwrap(),
        Err(_) => Value::Null,
    }
}

fn key_file(d: &Daemon, id: &str) -> bool {
    d.data_dir().join(format!("keys/{id}.key")).exists()
}

/// 이 노드가 비밀을 풀어 쓰는지: 시험 알림이 표지가 든 URL로 나간다.
async fn delivers(d: &Daemon, hits: &std::sync::Mutex<Vec<String>>) -> bool {
    hits.lock().unwrap().clear();
    let sent = d.ctl(&["notify", "target", "test", "hook"]).await;
    sent.is_ok() && hits.lock().unwrap().iter().any(|p| p.contains(MARK))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stored_secrets_are_sealed_with_a_key_that_only_nodes_hold() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let hits = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let hook = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/{MARK}", hook.local_addr().unwrap());
    let seen = hits.clone();
    tokio::spawn(async move {
        while let Ok((mut c, _)) = hook.accept().await {
            let mut buf = vec![0; 4096];
            let n = c.read(&mut buf).await.unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]).to_string();
            seen.lock().unwrap().push(head);
            let ok = b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
            let _ = c.write_all(ok).await;
        }
    });

    let mut a = Daemon::new("node1", "");
    let mut b = Daemon::new("node2", "");
    let mut wit = Daemon::witness("node3");
    for d in [&mut a, &mut b, &mut wit] {
        d.start().await;
    }
    a.init("prod").await;
    a.login().await;
    let join = async |d: &mut Daemon| {
        let url = a.ctl(&["cluster", "join-token"]).await.unwrap();
        d.join(url.trim()).await.unwrap();
    };
    join(&mut wit).await;
    // 새 클러스터는 시키지 않아도 잠근다. 위트니스는 기다리지 않는다.
    eventually("a new cluster is sealed", async || {
        let s = status(&a).await;
        s["sealed"] == true && s["plain_records"] == 0
    })
    .await;
    let first = status(&a).await["current"].as_str().unwrap().to_string();
    a.ctl(&[
        "notify", "target", "create", "hook", "webhook", "--url", &url,
    ])
    .await
    .unwrap();
    assert!(delivers(&a, &hits).await, "{}", a.log());

    // 늦게 합류한 노드도 키를 받아 비밀을 쓴다.
    join(&mut b).await;
    let (password, fp) = (a.admin_password.clone(), a.ca_fingerprint.clone());
    b.login_with(&password.unwrap(), &fp.unwrap()).await;
    eventually("node2 uses the secret", async || delivers(&b, &hits).await).await;
    assert!(key_file(&a, &first) && key_file(&b, &first));

    // 교체: 꺼진 노드가 있으면 옛 키를 계속 쓴다.
    b.kill();
    let out = a
        .ctl(&["cluster", "secrets", "rotate", "--yes"])
        .await
        .unwrap();
    assert!(out.contains("getting a new key"), "{out}");
    eventually("the rotation waits for node2", async || {
        status(&a).await["nodes_without_key"] == json!(["node2"])
    })
    .await;
    assert_eq!(status(&a).await["current"], first.as_str());
    // 돌아온 뒤, 도중에 리더가 죽어도 이어 간다.
    b.start().await;
    a.kill();
    a.start().await;
    eventually("the new key is in use", async || {
        let s = status(&a).await;
        s["retired"] == json!([first]) && s["next"].is_null() && s["old_key_records"] == 0
    })
    .await;
    let second = status(&a).await["current"].as_str().unwrap().to_string();
    assert_ne!(first, second);
    assert!(key_file(&a, &second) && key_file(&b, &second));

    // 키 파일을 잃은 노드(디스크 교체, TPM 초기화)는 다시 받는다.
    b.kill();
    std::fs::remove_dir_all(b.data_dir().join("keys")).unwrap();
    b.start().await;
    eventually("node2 has the key again", async || {
        key_file(&b, &second) && delivers(&b, &hits).await
    })
    .await;

    // 위트니스는 잠근 값만 갖고, 어느 노드의 저장소에도 평문이 없다.
    assert!(!wit.data_dir().join("keys").exists());
    assert!(holds(&wit.data_dir(), "oplsec1:"));
    for d in [&a, &b, &wit] {
        assert!(!holds(&d.data_dir(), MARK), "{}", d.name);
        assert!(!d.log().contains(MARK), "{}", d.name);
    }
}
