//! 노드 로그(계획 138-1): `GET /nodes/{key}/logs`·`/logs/sources` — 권한(admin만), 가림, 잘못된 요청, 섞인 판, 감사, 속도 제한.
//! journalctl은 가짜 실행기다(CI check 일에는 journald가 없다).

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Env, WAIT};
use orbivisor_driver::ceph::runner::{CmdOutput, FakeRunner};
use orbivisor_driver::journal::Journal;
use orbivisor_types::audit::{AuditEntry, AuditQuery};
use orbivisor_types::node::{Node, NodeSpec, NodeStatus};
use orbivisor_types::resource::Resource;
use reqwest::StatusCode;
use serde_json::json;

/// 사용자마다 초당 5번 제한에 닿지 않게 읽기 사이를 띄운다.
const GAP: Duration = Duration::from_millis(210);

fn journal_line(cursor: &str, at_us: u64, priority: &str, message: &str) -> String {
    json!({
        "__CURSOR": cursor,
        "__REALTIME_TIMESTAMP": at_us.to_string(),
        "PRIORITY": priority,
        "_SYSTEMD_UNIT": "orbivisord.service",
        "_PID": "7",
        "MESSAGE": message,
    })
    .to_string()
}

async fn with_journal() -> (Env, Arc<FakeRunner>) {
    let fake = Arc::new(FakeRunner::new());
    fake.reply(
        "journalctl",
        CmdOutput::ok(
            [
                journal_line("c2", 2_000_000, "3", "VM web failed: token=abc123"),
                journal_line("c1", 1_000_000, "6", "started"),
            ]
            .join("\n"),
        ),
    );
    fake.reply(
        "systemctl",
        CmdOutput::ok("orbivisord.service loaded active running Orbivisor\n"),
    );
    let journal = Arc::new(Journal::new(fake.clone()));
    let env = Env::start_with_state(|s| s.node_logs = Some(journal)).await;
    (env, fake)
}

async fn audit_entries(env: &Env, found: impl Fn(&[AuditEntry]) -> bool) -> Vec<AuditEntry> {
    let start = Instant::now();
    loop {
        let entries = env
            .state
            .audit
            .read(AuditQuery {
                since: 0,
                until: u64::MAX,
                user: None,
                action: None,
                limit: 1000,
                folders: None,
                folder_paths: Vec::new(),
            })
            .await
            .unwrap();
        if found(&entries) {
            return entries;
        }
        assert!(start.elapsed() < WAIT, "audit entries: {entries:#?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn admins_read_masked_node_logs() {
    let (env, fake) = with_journal().await;
    let admin = env.admin().await;
    let (status, body) = admin
        .get("/nodes/node1/logs?source=orbivisord&level=warning&since=1000&limit=50")
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["lines"][0],
        json!({
            "at": 2000, "level": "error", "unit": "orbivisord.service", "pid": 7,
            "message": "VM web failed: token=••••", "cursor": "c2",
        })
    );
    assert_eq!(body["cursor"], "c1");
    assert_eq!(body["more"], false);
    // 출처의 고정 유닛·수준·시간·개수만 journalctl에 간다(셸 없이 인자 배열).
    let call = fake.calls().last().unwrap().clone();
    assert!(
        call.ends_with("-p 4 -u orbivisord.service -r -S @1 -n 50"),
        "{call}"
    );
    tokio::time::sleep(GAP).await;

    let (status, body) = admin.get("/nodes/node1/logs/sources").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["node"], "node1");
    assert_eq!(
        body["sources"][0],
        json!({ "id": "orbivisord", "available": true })
    );
    assert_eq!(
        body["sources"][2],
        json!({ "id": "network", "available": false })
    );
    tokio::time::sleep(GAP).await;

    // 읽기는 감사에 적힌다(대상·출처·범위만 — 글 내용 없음).
    let entries = audit_entries(&env, |es| es.iter().any(|e| e.action == "node.logs.read")).await;
    let read = entries
        .iter()
        .find(|e| e.action == "node.logs.read")
        .unwrap();
    assert_eq!(read.status, 200);
    assert_eq!(read.path, "/nodes/node1/logs");
    assert_eq!(
        read.detail.as_deref(),
        Some("node=node1 source=orbivisord level=warning since=1000 until=-")
    );
    assert_eq!(read.target.as_ref().unwrap().key, "node1");

    // 따라 보기(after_cursor)는 적지 않는다.
    let (status, _) = admin
        .get("/nodes/node1/logs?source=orbivisord&after_cursor=s%3Dab%3Bi%3D2")
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        fake.calls()
            .last()
            .unwrap()
            .ends_with("--after-cursor=s=ab;i=2 -n 200")
    );
    tokio::time::sleep(GAP).await;
    let (status, _) = admin.get("/nodes/node1/logs?source=kernel").await;
    assert_eq!(status, StatusCode::OK);
    let entries = audit_entries(&env, |es| {
        es.iter().any(|e| {
            e.detail
                .as_deref()
                .is_some_and(|d| d.contains("source=kernel"))
        })
    })
    .await;
    assert_eq!(
        entries
            .iter()
            .filter(|e| e.action == "node.logs.read")
            .count(),
        2,
        "{entries:#?}"
    );
}

#[tokio::test]
async fn viewers_and_operators_cannot_read_node_logs() {
    let (env, fake) = with_journal().await;
    for role in ["viewer", "operator"] {
        let user = env.user(&format!("{role}1"), role).await;
        for path in [
            "/nodes/node1/logs?source=kernel",
            "/nodes/node1/logs/sources",
        ] {
            let (status, body) = user.get(path).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{role} {path}: {body}");
        }
    }
    assert!(fake.calls().is_empty(), "{:?}", fake.calls());
    assert_eq!(
        env.anonymous()
            .get("/nodes/node1/logs?source=kernel")
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn bad_requests_are_refused_before_journalctl() {
    let (env, fake) = with_journal().await;
    let admin = env.admin().await;
    let long = "x".repeat(201);
    for path in [
        "/nodes/node1/logs?source=sshd".to_string(),
        "/nodes/node1/logs".to_string(),
        "/nodes/node1/logs?source=kernel&level=loud".into(),
        "/nodes/node1/logs?source=kernel&limit=0".into(),
        "/nodes/node1/logs?source=kernel&limit=1001".into(),
        "/nodes/node1/logs?source=kernel&since=yesterday".into(),
        "/nodes/node1/logs?source=kernel&since=2000&until=1000".into(),
        format!("/nodes/node1/logs?source=kernel&search={long}"),
        "/nodes/node1/logs?source=kernel&after_cursor=x%20-u%20sshd".into(),
        "/nodes/node1/logs?source=kernel&unit=sshd".into(),
    ] {
        let (status, body) = admin.get(&path).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {body}");
        tokio::time::sleep(GAP).await;
    }
    assert!(fake.calls().is_empty(), "{:?}", fake.calls());
    let (status, _) = admin.get("/nodes/nope/logs?source=kernel").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn old_offline_and_journal_less_nodes() {
    let env = Env::start().await;
    let admin = env.admin().await;
    // 이 노드에 journald 읽기가 없다(macOS 개발 노드).
    let (status, body) = admin.get("/nodes/node1/logs?source=kernel").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "logs_unavailable");
    tokio::time::sleep(GAP).await;
    for (name, online, features) in [
        ("old", true, vec![]),
        ("off", false, vec!["node-logs".to_string()]),
        ("lone", true, vec!["node-logs".to_string()]),
    ] {
        let mut node: Node = Resource::new(
            name,
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "10.0.0.7:8006".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        node.status = NodeStatus {
            online,
            features,
            ..Default::default()
        };
        env.cluster.create(&node).await.unwrap();
    }
    let (status, body) = admin.get("/nodes/old/logs?source=kernel").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "node_too_old");
    tokio::time::sleep(GAP).await;
    for path in ["/nodes/off/logs?source=kernel", "/nodes/lone/logs/sources"] {
        let (status, body) = admin.get(path).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{path}: {body}");
        assert_eq!(body["code"], "node_unreachable");
        tokio::time::sleep(GAP).await;
    }
}

#[tokio::test]
async fn log_reads_are_rate_limited_per_user() {
    let (env, _) = with_journal().await;
    let admin = env.admin().await;
    let mut codes = Vec::new();
    for _ in 0..6 {
        let (status, body) = admin.get("/nodes/node1/logs?source=kernel").await;
        codes.push((status, body["code"].clone()));
    }
    assert!(
        codes[..5].iter().all(|(s, _)| *s == StatusCode::OK),
        "{codes:?}"
    );
    assert_eq!(
        codes[5],
        (StatusCode::TOO_MANY_REQUESTS, json!("rate_limited"))
    );
}
