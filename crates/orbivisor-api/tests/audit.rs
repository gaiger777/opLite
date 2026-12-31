//! 감사 로그 기록: 바꾸는 요청·로그인·로그아웃·콘솔 열기가 누가·어떻게·무엇을과 함께 적히고,
//! 읽는 요청과 비밀번호는 적히지 않는다. 읽기 API `GET /audit`: admin만, 시각·사용자·동작·노드
//! 거르기, limit과 truncated.

mod common;

use std::time::Instant;

use common::{ADMIN_PASSWORD, Env, WAIT};
use orbivisor_types::audit::{AuditAuth, AuditEntry, AuditOutcome, AuditQuery, AuditTarget};
use orbivisor_types::auth::Role;
use orbivisor_types::subscription::{Level, LicensePayload, decode_private_key, sign};
use reqwest::StatusCode;
use serde_json::json;

const DEV_PRIVATE: &str = include_str!("../../orbivisor-types/tests/fixtures/dev-license.key");

/// `found`가 참이 될 때까지 이 노드의 감사 로그를 다시 읽는다(쓰기 스레드가 곧 적는다).
async fn entries_until(env: &Env, found: impl Fn(&[AuditEntry]) -> bool) -> Vec<AuditEntry> {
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
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// `action`과 `status`가 같은 가장 새 항목
async fn entry(env: &Env, action: &str, status: u16) -> AuditEntry {
    let has = |e: &AuditEntry| e.action == action && e.status == status;
    entries_until(env, |es| es.iter().any(has))
        .await
        .into_iter()
        .find(has)
        .unwrap()
}

fn target(kind: &str, key: &str) -> Option<AuditTarget> {
    Some(AuditTarget {
        kind: kind.into(),
        key: key.into(),
    })
}

#[tokio::test]
async fn a_changing_request_is_recorded_with_who_and_what() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, body) = admin
        .post(
            "/users",
            json!({ "name": "carol", "password": "password-1", "role": "viewer" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let created = entry(&env, "POST /users", 201).await;
    assert_eq!(created.user.as_deref(), Some("admin"));
    assert!(created.user_id.is_some());
    assert_eq!(created.role, Some(Role::Admin));
    assert_eq!(created.auth, AuditAuth::Token);
    assert_eq!(created.method, "POST");
    assert_eq!(created.path, "/users");
    assert_eq!(created.target, None);
    assert_eq!(created.ip, "127.0.0.1");
    assert_eq!(created.node, "node1");

    // 쿼리 문자열은 경로에 넣지 않는다. 대상은 템플릿의 첫 조각과 첫 매개변수 값이다.
    let (status, body) = admin.delete("/users/carol?reason=secret").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let deleted = entry(&env, "DELETE /users/{key}", 204).await;
    assert_eq!(deleted.path, "/users/carol");
    assert_eq!(deleted.target, target("users", "carol"));
    assert_eq!(deleted.user.as_deref(), Some("admin"));
}

/// 미리 보기(`dry_run` 200)는 결과 `dry_run`, Task를 시작한 요청(202)은 그 Task id를 적는다(계획 77-7).
#[tokio::test]
async fn a_dry_run_and_a_started_task_are_told_apart() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let body = json!({ "documents": [{
        "apiVersion": "orbivisor.io/v1", "kind": "Folder",
        "metadata": { "name": "prod" }, "spec": { "kind": "vm" },
    }] });
    let (status, plan) = admin.post("/apply?dry_run=true", body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    let preview = entry(&env, "POST /apply", 200).await;
    assert_eq!(preview.outcome, Some(AuditOutcome::DryRun));
    assert_eq!(preview.task, None);

    let (status, started) = admin.post("/apply", body).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let applied = entry(&env, "POST /apply", 202).await;
    assert_eq!(applied.outcome, None);
    assert_eq!(
        applied.task.map(|id| id.to_string()),
        started["task"]["id"].as_str().map(String::from)
    );
}

#[tokio::test]
async fn denied_and_unauthenticated_requests_are_recorded() {
    let env = Env::start().await;
    let viewer = env.user("vic", "viewer").await;
    let (status, _) = viewer
        .post(
            "/users",
            json!({ "name": "x1", "password": "password-1", "role": "viewer" }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let denied = entry(&env, "POST /users", 403).await;
    assert_eq!(denied.user.as_deref(), Some("vic"));
    assert_eq!(denied.role, Some(Role::Viewer));
    assert_eq!(denied.auth, AuditAuth::Token);

    // 틀린 토큰: 사용자는 모르지만 토큰으로 시도한 것은 남는다.
    let mut forged = env.anonymous();
    forged.token = Some(format!("opl_{}_deadbeef", uuid::Uuid::now_v7().simple()));
    let (status, _) = forged.delete("/users/vic").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let bad = entry(&env, "DELETE /users/{key}", 401).await;
    assert_eq!(bad.user, None);
    assert_eq!(bad.user_id, None);
    assert_eq!(bad.auth, AuditAuth::Token);
    assert_eq!(bad.target, target("users", "vic"));

    // 자격 증명이 없는 요청
    let (status, _) = env
        .anonymous()
        .post("/tokens", json!({ "name": "t" }))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let anon = entry(&env, "POST /tokens", 401).await;
    assert_eq!((anon.user, anon.auth), (None, AuditAuth::None));
}

#[tokio::test]
async fn logins_are_recorded_without_the_password() {
    let env = Env::start().await;
    let http = reqwest::Client::new();
    let url = format!("{}/api/v1/auth/login", env.base);
    let wrong = "wrong-pass-7f3a";
    for (user, password, status) in [
        ("admin", wrong, 401),
        ("Not A Name", wrong, 401),
        ("admin", ADMIN_PASSWORD, 200),
    ] {
        let resp = http
            .post(&url)
            .json(&json!({ "username": user, "password": password }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), status, "{user}");
    }
    let entries = entries_until(&env, |es| {
        es.iter().filter(|e| e.action == "POST /auth/login").count() == 3
    })
    .await;
    let logins: Vec<&AuditEntry> = entries
        .iter()
        .filter(|e| e.action == "POST /auth/login")
        .collect();
    // 새 것부터
    let (ok, invalid, failed) = (logins[0], logins[1], logins[2]);
    assert_eq!(failed.status, 401);
    assert_eq!(failed.detail.as_deref(), Some("username=admin"));
    assert_eq!((&failed.user, failed.auth), (&None, AuditAuth::None));
    assert_eq!(invalid.status, 401);
    assert_eq!(invalid.detail.as_deref(), Some("username=<invalid>"));
    assert_eq!(ok.status, 200);
    assert_eq!(ok.detail.as_deref(), Some("username=admin"));
    assert_eq!(ok.user.as_deref(), Some("admin"));
    assert_eq!(ok.role, Some(Role::Admin));
    assert_eq!(ok.auth, AuditAuth::Session);

    env.state.audit.shutdown().await;
    let text = std::fs::read_to_string(env.dir.path().join("audit/audit.log")).unwrap();
    assert!(text.contains("username=admin"), "{text}");
    for secret in [wrong, ADMIN_PASSWORD] {
        assert!(!text.contains(secret), "{text}");
    }
}

#[tokio::test]
async fn session_requests_and_logout_name_the_user() {
    let env = Env::start().await;
    let http = reqwest::Client::new();
    let url = |p: &str| format!("{}/api/v1{p}", env.base);
    let resp = http
        .post(url("/auth/login"))
        .json(&json!({ "username": "admin", "password": ADMIN_PASSWORD }))
        .send()
        .await
        .unwrap();
    let cookie = resp.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let resp = http
        .post(url("/tokens"))
        .header("cookie", &cookie)
        .json(&json!({ "name": "t1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let token = entry(&env, "POST /tokens", 201).await;
    assert_eq!(token.user.as_deref(), Some("admin"));
    assert_eq!(token.auth, AuditAuth::Session);

    let resp = http
        .post(url("/auth/logout"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let out = entry(&env, "POST /auth/logout", 204).await;
    assert_eq!(out.user.as_deref(), Some("admin"));
    assert_eq!(out.auth, AuditAuth::Session);

    // 세션이 없으면 사용자는 모른다.
    let resp = http.post(url("/auth/logout")).send().await.unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let entries = entries_until(&env, |es| {
        es.iter()
            .filter(|e| e.action == "POST /auth/logout")
            .count()
            == 2
    })
    .await;
    let anon = entries
        .iter()
        .find(|e| e.action == "POST /auth/logout")
        .unwrap();
    assert_eq!((&anon.user, anon.auth), (&None, AuditAuth::None));
}

/// 계획 74 리뷰 2: 두 이름의 세션 쿠키가 다르면(옛 판 노드에서 다른 사용자로 로그인) 로그아웃의 감사 주체는 인증과
/// 같이 옛 이름 쪽 — 로그인해 쓰던 사용자다.
#[tokio::test]
async fn logout_with_two_different_session_cookies_names_the_later_login() {
    let env = Env::start().await;
    env.user("viewer", "viewer").await;
    let http = reqwest::Client::new();
    let url = |p: &str| format!("{}/api/v1{p}", env.base);
    let login = async |user: &str, password: &str| {
        let resp = http
            .post(url("/auth/login"))
            .json(&json!({ "username": user, "password": password }))
            .send()
            .await
            .unwrap();
        let cookie = resp.headers()["set-cookie"].to_str().unwrap().to_string();
        cookie
            .split(';')
            .next()
            .unwrap()
            .strip_prefix("orbivisor_session=")
            .unwrap()
            .to_string()
    };
    let admin = login("admin", ADMIN_PASSWORD).await;
    let viewer = login("viewer", "password-1").await;
    let resp = http
        .post(url("/auth/logout"))
        .header(
            "cookie",
            format!("orbivisor_session={admin}; opl_session={viewer}"),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let out = entry(&env, "POST /auth/logout", 204).await;
    assert_eq!(out.user.as_deref(), Some("viewer"));
}

#[tokio::test]
async fn reads_are_not_recorded_but_opening_a_console_is() {
    let env = Env::start().await;
    let admin = env.admin().await;
    assert_eq!(admin.get("/users").await.0, StatusCode::OK);
    assert_eq!(admin.get("/vms/web-1").await.0, StatusCode::NOT_FOUND);
    let (status, _) = admin.get("/vms/web-1/console").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let console = entry(&env, "GET /vms/{key}/console", 404).await;
    assert_eq!(console.target, target("vms", "web-1"));
    assert_eq!(console.user.as_deref(), Some("admin"));
    // 콘솔 앞의 GET은 적지 않았다(콘솔 항목은 그 뒤에 적혔다).
    let entries = entries_until(&env, |_| true).await;
    assert!(
        entries
            .iter()
            .all(|e| e.method != "GET" || e.action == "GET /vms/{key}/console"),
        "{entries:#?}"
    );
}

#[tokio::test]
async fn a_subscription_key_is_recorded_by_its_id() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let key = sign(
        &decode_private_key(DEV_PRIVATE).unwrap(),
        &LicensePayload {
            id: "sub-1".into(),
            customer: "Example Corp".into(),
            level: Level::Premium,
            nodes: 3,
            issued_at: now - 86_400,
            expires_at: now + 30 * 86_400,
        },
    )
    .unwrap();
    let (status, body) = admin
        .put("/subscription", json!({ "key": key }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let put = entry(&env, "PUT /subscription", 200).await;
    assert_eq!(put.detail.as_deref(), Some("id=sub-1"));
    // 나쁜 키는 detail이 없다.
    let (status, _) = admin
        .put("/subscription", json!({ "key": "nope" }), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(entry(&env, "PUT /subscription", 400).await.detail, None);

    // 여러 칸을 한 번에 바꾸면 칸마다 적는다.
    let change =
        json!({ "memory_reclaim": { "enabled": true }, "sessions": { "idle_minutes": 30 } });
    let (status, body) = admin.patch("/settings", change, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let patched = entry(&env, "PATCH /settings", 200).await;
    assert_eq!(
        patched.detail.as_deref(),
        Some("settings sessions idle_minutes=30; settings memory-reclaim on")
    );
}

/// 시각 `time`에 `user`가 `path`로 한 바꾸는 요청
fn seeded(time: u64, user: &str, path: &str) -> AuditEntry {
    AuditEntry {
        id: uuid::Uuid::now_v7(),
        time,
        node: String::new(),
        user: Some(user.into()),
        user_id: None,
        role: Some(Role::Operator),
        auth: AuditAuth::Token,
        ip: "10.0.0.9".into(),
        method: "POST".into(),
        path: path.into(),
        action: "POST /vms/{key}/actions/{action}".into(),
        target: target("vms", "web-1"),
        status: 202,
        duration_ms: 4,
        detail: None,
        outcome: None,
        task: None,
        folders: Vec::new(),
        seq: None,
        prev: None,
        hash: None,
    }
}

/// 옛 시각(1~4초)의 항목 넷을 적고 읽힐 때까지 기다린다. 로그인 같은 지금 항목과 섞이지 않는다.
async fn seed(env: &Env) {
    for (time, user, path) in [
        (1_000, "alice", "/vms/web-1/actions/start"),
        (2_000, "bob", "/vms/web-1/actions/stop"),
        (3_000, "alice", "/vms/web-1/actions/stop"),
        (4_000, "alice", "/vms/web-1/actions/reboot"),
    ] {
        env.state.audit.record(seeded(time, user, path));
    }
    entries_until(env, |es| es.iter().filter(|e| e.time <= 4_000).count() == 4).await;
}

/// 응답 항목의 시각
fn times(body: &serde_json::Value) -> Vec<u64> {
    body["entries"]
        .as_array()
        .unwrap_or_else(|| panic!("{body}"))
        .iter()
        .map(|e| e["time"].as_u64().unwrap())
        .collect()
}

#[tokio::test]
async fn only_admins_read_the_audit_log() {
    let env = Env::start().await;
    seed(&env).await;
    let admin = env.admin().await;
    let (status, body) = admin.get("/audit?since=0&until=5000").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(times(&body), [4_000, 3_000, 2_000, 1_000]);
    assert_eq!(body["entries"][0]["node"], "node1");
    assert_eq!(body["unreachable"], json!([]));
    assert_eq!(body["disabled"], json!([]));
    assert_eq!(body["truncated"], false);
    for role in ["operator", "viewer"] {
        let user = env.user(&format!("{role}1"), role).await;
        let (status, body) = user.get("/audit?since=0&until=5000").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{role}: {body}");
        assert_eq!(body["code"], "forbidden");
    }
    let (status, _) = env.anonymous().get("/audit").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_range_takes_milliseconds_or_rfc3339() {
    let env = Env::start().await;
    seed(&env).await;
    let admin = env.admin().await;
    let (status, body) = admin.get("/audit?since=2000&until=3000").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(times(&body), [3_000, 2_000]);
    let (status, body) = admin
        .get("/audit?since=1970-01-01T00:00:01.500Z&until=1970-01-01T01:00:03%2B01:00")
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(times(&body), [3_000, 2_000]);
    // 기본은 지난 24시간이라 옛 항목은 없고 방금 로그인한 것은 있다.
    entry(&env, "POST /auth/login", 200).await;
    let (status, body) = admin.get("/audit").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let recent = times(&body);
    assert!(
        !recent.is_empty() && recent.iter().all(|t| *t > 4_000),
        "{body}"
    );

    for bad in [
        "since=yesterday",
        "until=-5",
        "since=2026-13-01T00:00:00Z",
        "limit=0",
        "limit=5001",
        "limit=many",
        "verbose=true",
    ] {
        let (status, body) = admin.get(&format!("/audit?{bad}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
        assert_eq!(body["code"], "invalid_request", "{bad}");
    }
    let (status, _) = admin.get("/audit?limit=5000").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn filters_and_limit_narrow_the_entries() {
    let env = Env::start().await;
    seed(&env).await;
    let admin = env.admin().await;
    let get = |q: &'static str| {
        let admin = &admin;
        async move {
            let (status, body) = admin.get(&format!("/audit?since=0&until=5000&{q}")).await;
            assert_eq!(status, StatusCode::OK, "{q}: {body}");
            body
        }
    };
    assert_eq!(times(&get("user=alice").await), [4_000, 3_000, 1_000]);
    // 동작은 action이나 경로의 부분 문자열이다(VM 동작은 경로로 가른다).
    assert_eq!(times(&get("action=actions/stop").await), [3_000, 2_000]);
    assert_eq!(times(&get("action=%7Baction%7D&user=bob").await), [2_000]);
    assert_eq!(times(&get("node=node1&user=bob").await), [2_000]);
    let body = get("node=elsewhere").await;
    assert_eq!(times(&body), Vec::<u64>::new());
    assert_eq!(body["unreachable"], json!([]));

    let body = get("limit=2").await;
    assert_eq!(times(&body), [4_000, 3_000]);
    assert_eq!(body["truncated"], true);
    let body = get("limit=4").await;
    assert_eq!(times(&body).len(), 4);
    assert_eq!(body["truncated"], false);
}

#[tokio::test]
async fn this_node_with_the_audit_log_off_is_listed_as_disabled() {
    let env = Env::start().await;
    // 같은 노드의 API를 감사 로그 없이(opld의 `[audit] enabled = false`처럼) 하나 더 띄운다.
    let hv: std::sync::Arc<dyn orbivisor_driver::Hypervisor> = env.hv.clone();
    let state = orbivisor_api::AppState::new(
        env.cluster.clone(),
        env.node,
        hv,
        env.dir.path().join("off"),
    );
    assert!(!state.audit.is_enabled());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = orbivisor_api::router(std::sync::Arc::new(state));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    assert!(env.state.audit.is_enabled());

    let admin = common::login_at(&base, "admin", ADMIN_PASSWORD).await;
    let (status, body) = admin.get("/audit").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["disabled"], json!(["node1"]));
    assert_eq!(body["unreachable"], json!([]));
    assert_eq!(body["entries"], json!([]));
}

/// 계획 127-1: `GET /audit/verify`는 감사 읽기와 같은 권한이고, 노드마다 해시 사슬을 확인해 고친 줄을 찾는다.
#[tokio::test]
async fn verify_checks_the_hash_chain_of_each_node() {
    let env = Env::start().await;
    let admin = env.admin().await;
    seed(&env).await;
    let (status, body) = admin.get("/audit/verify").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let node = &body["nodes"][0];
    assert_eq!(body["nodes"].as_array().unwrap().len(), 1, "{body}");
    assert_eq!(node["node"], "node1");
    assert_eq!(node["state"], "ok", "{body}");
    assert_eq!(node["first_seq"], 1, "{body}");
    assert!(node["entries"].as_u64().unwrap() >= 5, "{body}");
    assert_eq!(node["problems"], json!([]));
    assert_eq!(node["problem_count"], 0);
    for role in ["operator", "viewer"] {
        let user = env.user(&format!("{role}1"), role).await;
        let (status, body) = user.get("/audit/verify").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{role}: {body}");
    }
    let (status, _) = env.anonymous().get("/audit/verify").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 파일의 줄 하나를 고치면 그 줄이 문제로 나온다(seed한 bob의 줄).
    let file = env.dir.path().join("audit/audit.log");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("\"user\":\"bob\""), "{text}");
    std::fs::write(
        &file,
        text.replacen("\"user\":\"bob\"", "\"user\":\"eve\"", 1),
    )
    .unwrap();
    let (status, body) = admin.get("/audit/verify").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let node = &body["nodes"][0];
    assert_eq!(node["state"], "broken", "{body}");
    assert_eq!(node["problems"][0]["kind"], "modified", "{body}");
    assert_eq!(node["problems"][0]["file"], "audit.log", "{body}");
}

/// 계획 127-1: 닻 루프가 사슬 머리를 노드 상태 `audit`에 쓰고, 자기 확인에서 깨진 것을 찾으면 `broken`과 감사 항목을 남긴다.
#[tokio::test]
async fn the_anchor_is_written_and_a_broken_chain_is_marked() {
    use orbivisor_api::audit_anchor::{AnchorState, sync_once};
    use orbivisor_types::node::NodeSpec;
    let env = Env::start().await;
    seed(&env).await;
    let mut anchor = AnchorState::default();
    let wait = std::time::Duration::from_secs(3600);
    let status = || {
        env.cluster
            .get::<NodeSpec>(env.node)
            .unwrap()
            .unwrap()
            .status
    };
    // 머리는 fsync한 뒤에 옮기므로 쓰일 때까지 다시 돈다.
    let start = Instant::now();
    let written = loop {
        sync_once(&env.state, &mut anchor, wait).await;
        if let Some(a) = status().audit
            && a.seq >= 5
        {
            break a;
        }
        assert!(start.elapsed() < WAIT, "{:?}", status().audit);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };
    assert!(
        written.checked_at > 0 && written.broken.is_none(),
        "{written:?}"
    );
    let head = env.state.audit.head().unwrap();
    assert_eq!(
        (written.seq, &written.hash, written.oldest_seq),
        (head.seq, &head.hash, Some(1))
    );

    // 로그 꼬리를 잘라 내면 다음 확인이 닻보다 짧다고 적는다.
    let file = env.dir.path().join("audit/audit.log");
    let text = std::fs::read_to_string(&file).unwrap();
    let kept: String = text.lines().take(2).map(|l| format!("{l}\n")).collect();
    std::fs::write(&file, kept).unwrap();
    let mut after = AnchorState::default();
    sync_once(&env.state, &mut after, wait).await;
    let marked = status().audit.unwrap();
    let why = marked.broken.clone().unwrap();
    assert!(why.contains("was anchored"), "{why}");
    // 닻은 뒤로 가지 않는다(기준 줄을 그대로 둔다).
    assert_eq!((marked.seq, &marked.hash), (written.seq, &written.hash));
    let broken = entry(&env, "audit.chain-broken", 0).await;
    assert_eq!(broken.detail.as_deref(), Some(why.as_str()));
    assert_eq!(broken.target, target("nodes", "node1"));
    // 다음 확인에서도(새 머리로 닻을 덮어써 저절로 풀리지 않고) 깨진 채다.
    sync_once(&env.state, &mut after, std::time::Duration::ZERO).await;
    let still = status().audit.unwrap();
    assert!(still.broken.is_some(), "{still:?}");
    assert_eq!((still.seq, &still.hash), (written.seq, &written.hash));
    // 노드를 다시 켜고 첫 확인이 끝나기 전에 꺼도 깨짐 표시와 기준은 그대로다.
    for _ in 0..20 {
        use orbivisor_api::audit_anchor::{AuditAnchorKeeper, AuditAnchorKeeperConfig};
        AuditAnchorKeeper::spawn(env.state.clone(), AuditAnchorKeeperConfig::default())
            .shutdown()
            .await;
        let kept = status().audit.unwrap();
        assert!(kept.broken.is_some() && kept.checked_at > 0, "{kept:?}");
        assert_eq!((kept.seq, &kept.hash), (written.seq, &written.hash));
    }

    // 옛 노드가 섞이면 닻을 쓰지 않는다.
    env.without_feature(orbivisor_types::node::AUDIT_CHAIN)
        .await;
    let before = status().audit;
    sync_once(
        &env.state,
        &mut AnchorState::default(),
        std::time::Duration::ZERO,
    )
    .await;
    assert_eq!(status().audit, before);
}

/// 감사 로그를 못 쓰게 만들 수 있는 환경: 파일 하나가 4 KiB라 곧 회전하고, 그때 디렉터리 자리에 파일이 있으면 새 파일을 열지
/// 못한다(root로 돌려도 같다).
async fn breakable() -> (Env, tempfile::TempDir) {
    use orbivisor_api::{AuditConfig, AuditLog};
    let home = tempfile::TempDir::new().unwrap();
    let dir = home.path().join("audit");
    let env = Env::start_with_state(|state| {
        state.audit = std::sync::Arc::new(
            AuditLog::open(AuditConfig {
                dir,
                node: "node1".into(),
                max_file_size: 4096,
                max_files: 1000,
            })
            .unwrap(),
        );
    })
    .await;
    (env, home)
}

fn break_log(home: &tempfile::TempDir) {
    let dir = home.path().join("audit");
    std::fs::rename(&dir, home.path().join("audit.kept")).unwrap();
    std::fs::write(&dir, "").unwrap();
}

fn repair_log(home: &tempfile::TempDir) {
    let dir = home.path().join("audit");
    std::fs::remove_file(&dir).unwrap();
    std::fs::rename(home.path().join("audit.kept"), &dir).unwrap();
}

/// 요청을 보내 쓰기가 실패할 때까지 기다린다.
async fn until_failing(env: &Env, client: &common::Client) {
    let start = Instant::now();
    while env.state.audit.failing().is_none() {
        assert!(start.elapsed() < WAIT, "the audit log keeps working");
        client.post("/no-such-pools/x", json!({})).await;
        client.post("/vms", json!({})).await;
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

async fn until_working(env: &Env) {
    let start = Instant::now();
    while env.state.audit.failing().is_some() {
        assert!(start.elapsed() < WAIT, "the audit log stays broken");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// 닻을 쓴다(`block`은 모든 노드에 닻이 있고 실패가 없어야 켤 수 있다).
async fn anchored(env: &Env) -> orbivisor_types::audit_chain::AuditAnchor {
    use orbivisor_api::audit_anchor::{AnchorState, sync_once};
    let mut anchor = AnchorState::default();
    let start = Instant::now();
    loop {
        sync_once(&env.state, &mut anchor, WAIT).await;
        let node = env.cluster.get::<orbivisor_types::node::NodeSpec>(env.node);
        if let Some(a) = node.unwrap().unwrap().status.audit {
            return a;
        }
        assert!(start.elapsed() < WAIT);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

async fn set_on_failure(client: &common::Client, value: &str) -> (StatusCode, serde_json::Value) {
    let body = json!({ "audit": { "on_failure": value } });
    client.patch("/settings", body, None).await
}

/// 계획 151-2: `block`이면 쓰지 못하는 노드가 감사에 남는 요청을 503으로 거절하고, 보통 읽기·로그인은 받는다. 되돌리는 설정
/// 하나는 통과한다. 고치면 저절로 풀리고 거절한 수가 남는다.
#[tokio::test]
async fn block_refuses_audited_requests_until_the_log_is_written_again() {
    let (env, home) = breakable().await;
    let admin = env.admin().await;
    let viewer = env.user("vera", "viewer").await;
    anchored(&env).await;
    let (status, body) = set_on_failure(&admin, "block").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    break_log(&home);
    until_failing(&env, &admin).await;

    // 감사에 남는 요청: 바꾸기와 따로 적는 읽기
    let (status, body) = admin.post("/vms", common::vm_request("a")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["code"], "audit_unavailable");
    for path in ["/principals?q=a", "/nodes/node1/logs", "/usage/export"] {
        let (status, body) = admin.get(path).await;
        assert_eq!(body["code"], "audit_unavailable", "{path} {status} {body}");
    }
    let (_, headers, _) = admin
        .send_headers(reqwest::Method::POST, "/vms", json!({}))
        .await;
    assert_eq!(headers["retry-after"], "5");

    // 보통 읽기와 로그인은 된다. 익명·권한 없는 요청에는 상태를 알리지 않는다.
    assert_eq!(admin.get("/vms").await.0, StatusCode::OK);
    let login = json!({ "username": "vera", "password": "password-1" });
    let (status, body) = env.anonymous().post("/auth/login", login).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = env.anonymous().post("/vms", json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = set_on_failure(&viewer, "continue").await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 다른 것을 함께 바꾸면 거절한다. 되돌리기만은 된다.
    for body in [
        json!({ "audit": { "on_failure": "continue" }, "web_origins": [] }),
        json!({ "audit": { "on_failure": "block" } }),
        json!({ "web_origins": [] }),
    ] {
        let (status, got) = admin.patch("/settings", body, None).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{got}");
    }
    // 옛 판으로 내린 노드가 섞여도 되돌릴 수 있다.
    env.without_feature(orbivisor_types::node::AUDIT_HARDENING)
        .await;
    let (status, body) = set_on_failure(&admin, "continue").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = admin.post("/vms", json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    repair_log(&home);
    until_working(&env).await;
    let back = entry(&env, "audit.recovered", 0).await;
    let detail = back.detail.unwrap();
    assert!(detail.starts_with("reason=write since="), "{detail}");
    assert!(!detail.ends_with("refused_requests=0"), "{detail}");
    // 되돌린 요청도 기다렸다가 적혔다. 거절한 요청은 줄로 남지 않는다.
    let entries = entries_until(&env, |es| {
        es.iter().any(|e| {
            let undo = e.detail.as_deref().unwrap_or_default();
            e.action == "PATCH /settings" && undo.contains("on_failure=continue")
        })
    })
    .await;
    assert!(entries.iter().all(|e| e.status != 503), "{entries:?}");
    let report = env.state.audit.verify(None, true).await.unwrap().unwrap();
    assert!(!report.broken(), "{report:?}");
}

/// 기본(`continue`)은 쓰지 못해도 요청을 받는다. 실패는 닻에 보이고, 그런 노드가 있으면 `block`을 켜지 못한다.
#[tokio::test]
async fn block_is_refused_while_a_node_is_failing() {
    let (env, home) = breakable().await;
    let admin = env.admin().await;
    // 아직 닻이 없는 노드도 준비되지 않은 것이다.
    let (status, body) = set_on_failure(&admin, "block").await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("audit_not_ready"))
    );
    anchored(&env).await;
    break_log(&home);
    until_failing(&env, &admin).await;
    let (status, body) = admin.post("/vms", json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let failing = anchored(&env).await.failing.unwrap();
    assert_eq!(
        failing.reason,
        orbivisor_types::audit_chain::AuditFailReason::Write
    );
    let (status, body) = set_on_failure(&admin, "block").await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("audit_not_ready"))
    );
    assert!(
        body["message"].as_str().unwrap().contains("node1"),
        "{body}"
    );
    repair_log(&home);
    until_working(&env).await;
    assert_eq!(anchored(&env).await.failing, None);
    // 옛 노드가 섞이면 설정을 받지 않는다.
    env.without_feature(orbivisor_types::node::AUDIT_HARDENING)
        .await;
    let (status, body) = set_on_failure(&admin, "block").await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("cluster_upgrading"))
    );
}

/// 계획 151-3: 보존 기간은 90~3650일이고, 정한 뒤에는 없앨 수 없다.
#[tokio::test]
async fn retention_days_are_bounded_and_cannot_be_removed() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let set = |days: serde_json::Value| {
        admin.patch(
            "/settings",
            json!({ "audit": { "retention_days": days } }),
            None,
        )
    };
    for bad in [json!(89), json!(3651), json!(0), serde_json::Value::Null] {
        let (status, body) = set(bad.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
    }
    let (status, body) = set(json!(90)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        set(serde_json::Value::Null).await.0,
        StatusCode::BAD_REQUEST
    );
    // 다른 칸만 바꾸면 그대로다.
    let (status, body) = set_on_failure(&admin, "continue").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["audit"]["retention_days"], 90, "{body}");
}
