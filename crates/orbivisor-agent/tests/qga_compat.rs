//! 호환 시험: 에이전트 루프를 유닉스 소켓에 붙이고 호스트 드라이버의 QGA 클라이언트(`orbivisor_qemu::qga`)로 몬다. 호스트가
//! qemu-ga에 쓰는 함수가 그대로 이 에이전트와 돌아야 한다(설계 §5.2). 유닉스 소켓을 쓰므로 유닉스에서만.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};

use base64::Engine;
use orbivisor_agent::{Agent, Config, Policy};
use orbivisor_qemu::qga::{self, SYNC_TIMEOUT, Session};
use serde_json::json;

/// 이 시험을 빌드할 때의 빌드 버전(`ORBIVISOR_VERSION`, 없거나 비었으면 크레이트 버전)
const BUILD: &str = match option_env!("ORBIVISOR_VERSION") {
    Some(v) if !v.is_empty() => v,
    _ => env!("CARGO_PKG_VERSION"),
};

/// 에이전트를 소켓 하나에 띄운다(연결이 끊기면 다음 연결을 받는다 — 포트를 다시 여는 것과 같음). 에이전트 상태는 연결 사이에 남는다.
fn start(dir: &Path, policy: &str) -> PathBuf {
    let path = dir.join("agent.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let policy = Policy::parse(policy).unwrap();
    let mut agent = Agent::new(Config::new(policy, "f".repeat(64), dir.join("etc")));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            let _ = agent.serve(stream);
        }
    });
    path
}

fn policy_for(dir: &Path) -> String {
    format!(
        "deny = [\"guest-set-user-password\"]\nallow_exec = [\"/bin/sh\"]\nallow_file_paths = [\"{}\"]\n",
        dir.join("restore").display()
    )
}

#[tokio::test]
async fn the_host_client_sees_the_commands_and_the_policy() {
    let dir = tempfile::tempdir().unwrap();
    let path = start(dir.path(), &policy_for(dir.path()));
    let mut s = Session::connect(&path, SYNC_TIMEOUT).await.unwrap();
    let cmds = qga::supported_commands(&mut s).await.unwrap();
    let enabled = |n: &str| cmds.iter().find(|(c, _)| c == n).map(|(_, e)| *e);
    for c in [
        "guest-sync-delimited",
        "guest-get-fsinfo",
        "guest-fsfreeze-freeze",
        "guest-file-open",
        "guest-file-write",
        "guest-exec",
        "guest-exec-status",
        "orbivisor-hello",
    ] {
        assert_eq!(enabled(c), Some(true), "{c}");
    }
    assert_eq!(enabled("guest-set-user-password"), Some(false));
    let e = qga::set_user_password(&mut s, "root", "pw")
        .await
        .unwrap_err();
    assert!(e.is_command() && e.to_string().contains("denied"), "{e}");
    // 연결을 다시 맺어도 sync가 맞는다.
    drop(s);
    let mut s = Session::connect(&path, SYNC_TIMEOUT).await.unwrap();
    s.execute("guest-ping", None, qga::AGENT_TIMEOUT)
        .await
        .unwrap();
}

#[tokio::test]
async fn guest_info_is_filled() {
    let dir = tempfile::tempdir().unwrap();
    let path = start(dir.path(), "");
    let mut s = Session::connect(&path, SYNC_TIMEOUT).await.unwrap();
    let info = qga::guest_info(&mut s, 7).await;
    assert_eq!(info.agent_version.as_deref(), Some(BUILD));
    assert!(info.hostname.is_some_and(|h| !h.is_empty()));
    let os = info.os.expect("osinfo");
    assert!(os.kernel.is_some_and(|k| !k.is_empty()));
    // 루프백은 어디에나 있다.
    assert!(
        info.interfaces
            .iter()
            .any(|n| n.addresses.iter().any(|a| a.ip.is_loopback())),
        "{:?}",
        info.interfaces
    );
    if cfg!(target_os = "linux") {
        assert!(os.id.is_some());
        assert!(!info.filesystems.is_empty());
        assert!(info.filesystems.iter().all(|f| f.total_bytes.is_some()));
    } else {
        assert!(info.filesystems.is_empty(), "unsupported here");
    }
}

#[tokio::test]
async fn file_restore_writes_inside_the_allowed_paths() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("restore")).unwrap();
    let path = start(dir.path(), &policy_for(dir.path()));
    let mut s = Session::connect(&path, SYNC_TIMEOUT).await.unwrap();
    let target = dir.path().join("restore/a.txt");
    let h = qga::file_open(&mut s, target.to_str().unwrap(), "wb")
        .await
        .unwrap();
    let b64 = base64::engine::general_purpose::STANDARD;
    assert_eq!(
        qga::file_write(&mut s, h, &b64.encode("hello "))
            .await
            .unwrap(),
        6
    );
    // 호스트 파일 복원의 한 덩이(1 MiB, base64로 1.34 MiB 줄)도 받는다.
    let big = vec![b'x'; 1 << 20];
    assert_eq!(
        qga::file_write(&mut s, h, &b64.encode(&big)).await.unwrap(),
        1 << 20
    );
    qga::file_flush(&mut s, h).await.unwrap();
    qga::file_close(&mut s, h).await.unwrap();
    let data = std::fs::read(&target).unwrap();
    assert_eq!(&data[..6], b"hello ");
    assert_eq!(data.len(), 6 + (1 << 20));

    let outside = dir.path().join("elsewhere.txt");
    let e = qga::file_open(&mut s, outside.to_str().unwrap(), "wb")
        .await
        .unwrap_err();
    assert!(e.is_command() && e.to_string().contains("policy"), "{e}");
    assert!(!outside.exists());
    let e = qga::file_close(&mut s, h).await.unwrap_err();
    assert!(e.is_command());
}

#[tokio::test]
async fn exec_runs_allowed_programs_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = start(dir.path(), &policy_for(dir.path()));
    let mut s = Session::connect(&path, SYNC_TIMEOUT).await.unwrap();
    let args = [
        "-c".to_string(),
        "echo out; echo err >&2; exit 3".to_string(),
    ];
    let pid = qga::exec(&mut s, "/bin/sh", &args).await.unwrap();
    let status = loop {
        let st = qga::exec_status(&mut s, pid).await.unwrap();
        if st.exited {
            break st;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    assert_eq!(status.code, Some(3));
    assert_eq!(status.stdout, b"out\n");
    assert_eq!(status.stderr, b"err\n");
    // 끝난 뒤 한 번 답하면 잊는다.
    assert!(
        qga::exec_status(&mut s, pid)
            .await
            .unwrap_err()
            .is_command()
    );

    let e = qga::exec(&mut s, "/bin/ls", &[]).await.unwrap_err();
    assert!(e.is_command() && e.to_string().contains("policy"), "{e}");
}

#[tokio::test]
async fn freeze_thaw_and_shutdown_answers() {
    let dir = tempfile::tempdir().unwrap();
    let path = start(dir.path(), "");
    let mut s = Session::connect(&path, SYNC_TIMEOUT).await.unwrap();
    let status = s
        .execute("guest-fsfreeze-status", None, qga::AGENT_TIMEOUT)
        .await
        .unwrap();
    assert_eq!(status, "thawed");
    // 녹이기는 얼리지 않았어도 성공한다.
    qga::thaw(&mut s).await.unwrap();
    if !cfg!(target_os = "linux") {
        let e = qga::freeze(&mut s).await.unwrap_err();
        assert!(e.to_string().contains("unsupported"), "{e}");
    }
}

#[tokio::test]
async fn orbivisor_hello_metrics_and_health() {
    let dir = tempfile::tempdir().unwrap();
    let health = dir.path().join("etc/health.d");
    std::fs::create_dir_all(&health).unwrap();
    for (name, body) in [("db", "echo up"), ("web", "echo down >&2; exit 2")] {
        let p = health.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = start(dir.path(), "");
    let mut s = Session::connect(&path, SYNC_TIMEOUT).await.unwrap();

    let hello = s
        .execute("orbivisor-hello", None, qga::AGENT_TIMEOUT)
        .await
        .unwrap();
    assert_eq!(hello["version"], BUILD);
    assert_eq!(hello["policy_sha256"], "f".repeat(64));
    assert!(hello["os"]["id"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(
        hello["commands"]
            .as_array()
            .unwrap()
            .contains(&json!("orbivisor-metrics"))
    );

    let metrics = s
        .execute("orbivisor-metrics", None, qga::AGENT_TIMEOUT)
        .await;
    if cfg!(target_os = "linux") {
        let m = metrics.unwrap();
        assert!(m["cpus"].as_u64().unwrap() >= 1);
        assert!(m["mem"]["total"].as_u64().unwrap() > 0);
        assert!(m["mem"]["available"].as_u64().is_some());
        assert!(m["cpu_percent"].as_f64().is_some());
        let top = m["top"].as_array().unwrap();
        assert!(!top.is_empty() && top.len() <= 10);
        assert!(top[0]["name"].is_string() && top[0]["rss"].is_u64());
    } else {
        assert!(metrics.unwrap_err().to_string().contains("unsupported"));
    }

    let health = s
        .execute("orbivisor-health", None, qga::AGENT_TIMEOUT)
        .await
        .unwrap();
    assert_eq!(
        health,
        json!({ "results": [
            { "name": "db", "ok": true, "output": "up\n", "timed_out": false },
            { "name": "web", "ok": false, "output": "down\n", "timed_out": false },
        ] })
    );
}

/// 계획 203: 호스트의 클라이언트가 미끼 명령의 답을 읽고, 정책이 막으면 까닭을 받는다. 끈 채로만 부른다 — 켜면 이 기계의 사용자
/// 폴더에 파일을 둔다.
#[tokio::test]
async fn decoys_are_asked_with_the_host_client() {
    let dir = tempfile::tempdir().unwrap();
    let sock = start(dir.path(), "");
    let mut s = Session::connect(&sock, SYNC_TIMEOUT).await.unwrap();
    let got = qga::decoys(&mut s, false, 3).await.unwrap();
    assert_eq!(got, Some(qga::Decoys::default()));
    let dir = tempfile::tempdir().unwrap();
    let sock = start(dir.path(), r#"deny = ["orbivisor-canary"]"#);
    let mut s = Session::connect(&sock, SYNC_TIMEOUT).await.unwrap();
    let e = qga::decoys(&mut s, false, 3).await.unwrap_err();
    assert!(e.to_string().contains("disabled"), "{e}");
}
