//! 로그인, 세션(Raft에 두어 모든 노드가 본다), API 토큰, 역할 권한.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use common::{ADMIN_PASSWORD, Env, WAIT};
use orbivisor_api::AppState;
use orbivisor_types::auth::{Session, SessionSpec, SessionStatus, UserSpec};
use orbivisor_types::node::{FEATURES, NodeSpec, NodeStatus};
use orbivisor_types::resource::Resource;
use reqwest::StatusCode;
use serde_json::json;
use sha2::{Digest, Sha256};

#[tokio::test]
async fn requests_without_credentials_are_rejected() {
    let env = Env::start().await;
    let anon = env.anonymous();
    let (status, body) = anon.get("/nodes").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["code"], "unauthorized");

    let mut forged = anon.clone();
    forged.token = Some(format!("opl_{}_deadbeef", uuid::Uuid::now_v7().simple()));
    assert_eq!(forged.get("/nodes").await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn login_checks_password_and_session_cookie_works() {
    let env = Env::start().await;
    let http = reqwest::Client::new();
    let url = |p: &str| format!("{}/api/v1{p}", env.base);
    for (user, password) in [("admin", "wrong-password"), ("nobody", ADMIN_PASSWORD)] {
        let resp = http
            .post(url("/auth/login"))
            .json(&json!({ "username": user, "password": password }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let body: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(body["code"], "invalid_credentials");
    }

    let resp = http
        .post(url("/auth/login"))
        .json(&json!({ "username": "admin", "password": ADMIN_PASSWORD }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    // 새 이름과 옛 이름(옛 판 노드가 읽는다)을 같은 값·속성으로 둘 다 쓴다.
    let set: Vec<String> = set_cookies(&resp);
    assert_eq!(set.len(), 2, "{set:?}");
    assert!(set[0].starts_with("orbivisor_session="), "{set:?}");
    assert!(set[0].contains("HttpOnly"), "{set:?}");
    assert_eq!(
        set[1],
        set[0].replacen("orbivisor_session=", "opl_session=", 1)
    );
    let cookie = set[0].split(';').next().unwrap().to_string();
    let who: serde_json::Value = http
        .get(url("/auth/whoami"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(who["name"], "admin");
    assert_eq!(who["role"], "admin");
    // 다른 출처의 페이지가 쿠키로 보낸 요청은 거부한다.
    let resp = http
        .get(url("/auth/whoami"))
        .header("cookie", &cookie)
        .header("origin", "http://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    let resp = http
        .post(url("/auth/logout"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    // 브라우저의 쿠키도 지운다(두 이름 다).
    let cleared = set_cookies(&resp);
    assert_eq!(cleared.len(), 2, "{cleared:?}");
    assert!(cleared[0].starts_with("orbivisor_session=;"), "{cleared:?}");
    assert!(cleared[1].starts_with("opl_session=;"), "{cleared:?}");
    assert!(
        cleared.iter().all(|c| c.contains("Max-Age=0")),
        "{cleared:?}"
    );
    let resp = http
        .get(url("/auth/whoami"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

/// 응답의 `Set-Cookie` 줄들(차례대로)
fn set_cookies(resp: &reqwest::Response) -> Vec<String> {
    resp.headers()
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .collect()
}

/// 계획 74: 한 릴리스 동안 옛 이름 쿠키(`opl_session`)도 받는다 — VIP 뒤에서 한 브라우저가 옛 판 노드와 새 판
/// 노드를 번갈아 만난다.
#[tokio::test]
async fn legacy_session_cookie_name_is_accepted() {
    let env = Env::start().await;
    let base = format!("{}/api/v1", env.base);
    let new = cookie_login(&env.base, "admin", ADMIN_PASSWORD).await;
    let value = cookie_value(&new).to_string();
    // 옛 판 노드가 만든 세션(옛 이름만)
    let legacy = format!("opl_session={value}");
    assert_eq!(
        whoami_with_cookie(&env.base, &legacy).await.0,
        StatusCode::OK
    );
    assert_eq!(whoami_with_cookie(&env.base, &new).await.0, StatusCode::OK);
    // 둘 다 있고 옛 이름이 끝난 세션이면 새 이름을 읽는다.
    let both = format!("opl_session={:064x}; {new}", 1);
    assert_eq!(whoami_with_cookie(&env.base, &both).await.0, StatusCode::OK);
    // 새 이름 쿠키의 세션이 끝났으면(옛 판 노드에서 로그아웃하고 다시 로그인) 옛 이름 쿠키로 된다.
    let both = format!("orbivisor_session={:064x}; {legacy}", 1);
    assert_eq!(whoami_with_cookie(&env.base, &both).await.0, StatusCode::OK);
    let both = format!("orbivisor_session={:064x}; opl_session={:064x}", 1, 2);
    assert_eq!(
        whoami_with_cookie(&env.base, &both).await.0,
        StatusCode::UNAUTHORIZED
    );

    // 두 이름이 다른 살아 있는 세션이면(새 판 노드에서 로그인한 뒤 옛 판 노드에서 다른 사용자로 로그인) 더 나중의
    // 로그인인 옛 이름을 읽는다(리뷰 1 M2 — 노드마다 다른 사용자가 되지 않게).
    env.user("viewer", "viewer").await;
    let other = cookie_login(&env.base, "viewer", "password-1").await;
    let mixed = format!("{new}; opl_session={}", cookie_value(&other));
    let (status, me) = whoami_with_cookie(&env.base, &mixed).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["name"], "viewer", "{me}");

    // 옛 이름만 든 로그아웃도 세션을 끝내고 두 이름을 다 지운다.
    let resp = reqwest::Client::new()
        .post(format!("{base}/auth/logout"))
        .header("cookie", &legacy)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let cleared = set_cookies(&resp);
    assert_eq!(cleared.len(), 2, "{cleared:?}");
    assert!(cleared[0].starts_with("orbivisor_session=;"), "{cleared:?}");
    assert!(cleared[1].starts_with("opl_session=;"), "{cleared:?}");
    assert!(
        cleared.iter().all(|c| c.contains("Max-Age=0")),
        "{cleared:?}"
    );
    assert_eq!(
        whoami_with_cookie(&env.base, &new).await.0,
        StatusCode::UNAUTHORIZED
    );

    // 두 이름이 다른 세션이면(옛 판 노드에서 따로 로그인) 로그아웃이 둘 다 끝낸다.
    let first = cookie_login(&env.base, "admin", ADMIN_PASSWORD).await;
    let second = cookie_login(&env.base, "admin", ADMIN_PASSWORD).await;
    let old = format!("opl_session={}", cookie_value(&second));
    assert_eq!(
        logout_at(&env.base, &format!("{first}; {old}")).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        whoami_with_cookie(&env.base, &first).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        whoami_with_cookie(&env.base, &second).await.0,
        StatusCode::UNAUTHORIZED
    );
}

/// 계획 74 리뷰 2: 두 이름의 값이 달라 옛 이름 쪽 세션을 고르면 응답이 새 이름 쿠키를 그 값으로 다시 쓴다(로그인과
/// 같은 속성) — 뒤에 옛 판 노드에서만 로그아웃해도 새 이름 쿠키에 앞 사용자의 세션이 남지 않게. 값이 같거나 새 이름
/// 쪽을 고르면 쓰지 않는다. 고른 옛 이름 세션을 쓸 수 없으면(비밀번호가 바뀐 세대) 새 이름 쪽을 본다.
#[tokio::test]
async fn a_different_old_name_session_rewrites_the_new_name_cookie() {
    let env = Env::start().await;
    env.user("viewer", "viewer").await;
    let base = format!("{}/api/v1", env.base);
    let admin = cookie_login(&env.base, "admin", ADMIN_PASSWORD).await;
    let viewer = cookie_login(&env.base, "viewer", "password-1").await;
    let whoami = async |cookie: &str| {
        let resp = reqwest::Client::new()
            .get(format!("{base}/auth/whoami"))
            .header("cookie", cookie)
            .send()
            .await
            .unwrap();
        let set = set_cookies(&resp);
        let body: serde_json::Value = resp.json().await.unwrap();
        (body["name"].clone(), set)
    };
    let mixed = format!("{admin}; opl_session={}", cookie_value(&viewer));
    let (name, set) = whoami(&mixed).await;
    assert_eq!(name, "viewer");
    assert_eq!(
        set,
        [format!(
            "orbivisor_session={}; Path=/; HttpOnly; SameSite=Strict; Max-Age=43200",
            cookie_value(&viewer)
        )]
    );
    // 같은 값(새 판 노드의 로그인), 새 이름만, 옛 이름이 끝난 세션: 쓰지 않는다.
    let same = format!("{admin}; opl_session={}", cookie_value(&admin));
    assert_eq!(whoami(&same).await, (json!("admin"), vec![]));
    assert_eq!(whoami(&admin).await, (json!("admin"), vec![]));
    let ended = format!("{admin}; opl_session={:064x}", 1);
    assert_eq!(whoami(&ended).await, (json!("admin"), vec![]));

    // 옛 이름 쪽 세션이 지난 세대(그 뒤 비밀번호가 바뀜)면 새 이름 쪽(admin)으로 들어간다.
    let viewer_user = env
        .cluster
        .get_by_name::<UserSpec>("viewer")
        .unwrap()
        .unwrap();
    let stale = "e".repeat(64);
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    env.cluster
        .create(&Session::new(
            hex::encode(Sha256::digest(stale.as_bytes())),
            SessionSpec {
                user: viewer_user.id,
                epoch: viewer_user.spec.session_epoch + 1,
                expires_at: now + 3600,
                pending: None,
            },
        ))
        .await
        .unwrap();
    let (name, set) = whoami(&format!("{admin}; opl_session={stale}")).await;
    assert_eq!(name, "admin");
    assert!(set.is_empty(), "{set:?}");
}

#[tokio::test]
async fn roles_limit_what_users_can_do() {
    let env = Env::start().await;
    let viewer = env.user("viewer", "viewer").await;
    let operator = env.user("operator", "operator").await;

    let pool = json!({
        "name": "local",
        "spec": { "backend": { "kind": "dir", "path": "/tmp/pool" } }
    });
    assert_eq!(viewer.get("/storage-pools").await.0, StatusCode::OK);
    let (status, body) = viewer.post("/storage-pools", pool.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "forbidden");
    assert_eq!(viewer.get("/users").await.0, StatusCode::FORBIDDEN);

    // 운영자는 VM과 볼륨만 다룬다(VM 테스트에서 확인). 풀과 사용자는 관리자 몫이다.
    assert_eq!(operator.get("/nodes").await.0, StatusCode::OK);
    assert_eq!(
        operator.post("/storage-pools", pool).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(operator.get("/users").await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn users_manage_their_own_tokens_and_deleted_users_lose_access() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let alice = env.user("alice", "viewer").await;

    // 사용자 목록과 토큰 목록에 해시가 드러나지 않는다.
    let (_, users) = admin.get("/users").await;
    assert!(!users.to_string().contains("argon2"), "{users}");
    let (_, mine) = alice.get("/tokens").await;
    let items = mine["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert!(items[0].get("secret_hash").is_none());

    // 관리자 토큰은 alice에게 보이지 않고 지울 수도 없다.
    let (_, all) = admin.get("/tokens").await;
    let admin_token = all["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"].as_str().unwrap().starts_with("admin-"))
        .unwrap()
        .clone();
    let (status, _) = alice
        .delete(&format!("/tokens/{}", admin_token["id"].as_str().unwrap()))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // 자기 비밀번호는 현재 비밀번호를 대야 바꿀 수 있고, 역할은 못 바꾼다.
    let (status, body) = alice
        .put("/users/alice", json!({ "password": "new-password" }), None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "invalid_credentials");
    let (status, _) = alice
        .put(
            "/users/alice",
            json!({ "password": "new-password", "current_password": "password-1" }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = alice
        .put("/users/alice", json!({ "role": "admin" }), None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, body) = admin.delete("/users/admin").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    // 마지막 관리자는 역할을 내려놓을 수 없다.
    let (status, body) = admin
        .put("/users/admin", json!({ "role": "viewer" }), None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "last_admin");
    assert_eq!(admin.delete("/users/alice").await.0, StatusCode::NO_CONTENT);
    assert_eq!(alice.get("/nodes").await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn weak_passwords_and_bad_names_are_rejected() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, body) = admin
        .post(
            "/users",
            json!({ "name": "bob", "password": "short", "role": "viewer" }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    for name in ["Bob!", "0190a5c4-7c1e-7cc3-8a8e-2d1f0b8f4c11"] {
        let (status, _) = admin
            .post(
                "/users",
                json!({ "name": name, "password": "long-enough", "role": "viewer" }),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}");
    }
}

#[tokio::test]
async fn token_with_wrong_secret_is_rejected() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let token = admin.token.clone().unwrap();
    let (id, _) = token.rsplit_once('_').unwrap();
    let mut forged = admin.clone();
    forged.token = Some(format!("{id}_{}", "0123456789abcdef".repeat(4)));
    let (status, body) = forged.get("/nodes").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["code"], "unauthorized");
    assert_eq!(admin.get("/nodes").await.0, StatusCode::OK);
}

#[tokio::test]
async fn changing_own_password_ends_existing_sessions() {
    let env = Env::start().await;
    env.user("alice", "viewer").await;
    let http = reqwest::Client::new();
    let url = |p: &str| format!("{}/api/v1{p}", env.base);
    let resp = http
        .post(url("/auth/login"))
        .json(&json!({ "username": "alice", "password": "password-1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let cookie = resp.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    let resp = http
        .put(url("/users/alice"))
        .header("cookie", &cookie)
        .json(&json!({ "password": "new-password", "current_password": "password-1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let resp = http
        .get(url("/auth/whoami"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    env.login("alice", "new-password").await;
}

#[tokio::test]
async fn admin_resets_password_without_current_password() {
    let env = Env::start().await;
    let admin = env.admin().await;
    env.user("alice", "viewer").await;
    let (status, body) = admin
        .put(
            "/users/alice",
            // 다음 로그인에 바꾸게 하지 않는다(그것은 tests/login_policy.rs가 본다).
            json!({ "password": "reset-password", "must_change_password": false }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    env.login("alice", "reset-password").await;
}

#[tokio::test]
async fn viewers_cannot_probe_other_users() {
    let env = Env::start().await;
    let viewer = env.user("viewer", "viewer").await;
    for key in ["/users/nobody", "/users/admin"] {
        let (status, body) = viewer
            .put(key, json!({ "password": "new-password" }), None)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{key}");
        assert_eq!(body["code"], "forbidden", "{key}");
    }
}

/// 로그인을 한 번 시도하고 (상태, Retry-After, 본문)을 돌려준다.
async fn try_login(
    env: &Env,
    user: &str,
    password: &str,
) -> (StatusCode, Option<String>, serde_json::Value) {
    let resp = reqwest::Client::new()
        .post(format!("{}/api/v1/auth/login", env.base))
        .json(&json!({ "username": user, "password": password }))
        .send()
        .await
        .unwrap();
    let status = resp.status();
    let retry_after = resp
        .headers()
        .get("retry-after")
        .map(|v| v.to_str().unwrap().to_string());
    (status, retry_after, resp.json().await.unwrap())
}

#[tokio::test]
async fn repeated_login_failures_are_throttled() {
    let env = Env::start().await;
    for i in 0..5 {
        let (status, retry_after, _) = try_login(&env, "admin", "wrong-password").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{i}");
        assert_eq!(retry_after, None);
    }
    let (status, retry_after, body) = try_login(&env, "admin", "wrong-password").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["code"], "too_many_attempts");
    let secs: u64 = retry_after.unwrap().parse().unwrap();
    assert!((1..=30).contains(&secs), "{secs}");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains(&format!("try again in {secs} seconds")),
        "{body}"
    );
    // 막힌 동안에는 맞는 비밀번호도 받지 않는다.
    let (status, _, _) = try_login(&env, "admin", ADMIN_PASSWORD).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);

    // 없는 사용자도 실패로 센다.
    for _ in 0..5 {
        assert_eq!(
            try_login(&env, "nobody", "wrong-password").await.0,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        try_login(&env, "nobody", "wrong-password").await.0,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn successful_login_resets_failures() {
    let env = Env::start().await;
    for _ in 0..4 {
        try_login(&env, "admin", "wrong-password").await;
    }
    assert_eq!(
        try_login(&env, "admin", ADMIN_PASSWORD).await.0,
        StatusCode::OK
    );
    for _ in 0..4 {
        try_login(&env, "admin", "wrong-password").await;
    }
    assert_eq!(
        try_login(&env, "admin", ADMIN_PASSWORD).await.0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn concurrent_logins_do_not_pass_the_limit() {
    let env = Env::start().await;
    // 비밀번호 확인을 기다리는 동안 들어온 시도도 앞의 시도를 실패로 보고 막힌다.
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..20 {
        let url = format!("{}/api/v1/auth/login", env.base);
        set.spawn(async move {
            reqwest::Client::new()
                .post(url)
                .json(&json!({ "username": "admin", "password": "wrong-password" }))
                .send()
                .await
                .unwrap()
                .status()
        });
    }
    let statuses = set.join_all().await;
    let throttled = statuses
        .iter()
        .filter(|s| **s == StatusCode::TOO_MANY_REQUESTS)
        .count();
    assert_eq!(throttled, 15, "{statuses:?}");
}

#[tokio::test]
async fn impossible_user_names_count_only_against_the_ip() {
    let env = Env::start().await;
    let long = "a".repeat(10_000);
    for name in ["Admin", "no such user", long.as_str()] {
        let (status, _, body) = try_login(&env, name, "wrong-password").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{name}");
        assert_eq!(body["code"], "invalid_credentials");
    }
    for _ in 3..20 {
        try_login(&env, &long, "wrong-password").await;
    }
    // IP 키는 20번 실패로 막혀 맞는 비밀번호도 받지 않는다.
    assert_eq!(
        try_login(&env, "admin", ADMIN_PASSWORD).await.0,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn current_password_check_is_throttled_with_login() {
    let env = Env::start().await;
    let alice = env.user("alice", "viewer").await;
    let change = json!({ "password": "new-password", "current_password": "wrong-password" });
    for i in 0..5 {
        let (status, body) = alice.put("/users/alice", change.clone(), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{i}");
        assert_eq!(body["code"], "invalid_credentials");
    }
    let (status, body) = alice
        .put(
            "/users/alice",
            json!({ "password": "new-password", "current_password": "password-1" }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["code"], "too_many_attempts");
    // 로그인과 같은 기록을 쓴다.
    assert_eq!(
        try_login(&env, "alice", "password-1").await.0,
        StatusCode::TOO_MANY_REQUESTS
    );
}

/// 같은 클러스터를 쓰는 두 번째 API 서버(다른 노드 역할, 세션 저장소가 따로다)를 띄우고 주소를 돌려준다.
async fn serve_another_node(env: &Env) -> String {
    let state = Arc::new(AppState::new(
        env.cluster.clone(),
        env.node,
        env.hv.clone(),
        env.dir.path().join("uploads-b"),
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = orbivisor_api::router(state);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

/// `base`에 로그인해 세션 쿠키(`orbivisor_session=...`)를 돌려준다.
async fn cookie_login(base: &str, user: &str, password: &str) -> String {
    let resp = reqwest::Client::new()
        .post(format!("{base}/api/v1/auth/login"))
        .json(&json!({ "username": user, "password": password }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    resp.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

async fn whoami_with_cookie(base: &str, cookie: &str) -> (StatusCode, serde_json::Value) {
    let resp = reqwest::Client::new()
        .get(format!("{base}/api/v1/auth/whoami"))
        .header("cookie", cookie)
        .send()
        .await
        .unwrap();
    (resp.status(), resp.json().await.unwrap())
}

#[tokio::test]
async fn password_change_ends_sessions_on_other_nodes() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let alice = env.user("alice", "viewer").await;
    let b = serve_another_node(&env).await;

    // 본인이 노드 A에서 비밀번호를 바꾸면 노드 B의 옛 세션도 끊긴다.
    let cookie = cookie_login(&b, "alice", "password-1").await;
    assert_eq!(whoami_with_cookie(&b, &cookie).await.0, StatusCode::OK);
    let (status, body) = alice
        .put(
            "/users/alice",
            json!({ "password": "new-password", "current_password": "password-1" }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = whoami_with_cookie(&b, &cookie).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["code"], "unauthorized");
    // API 토큰은 그대로다.
    assert_eq!(alice.get("/auth/whoami").await.0, StatusCode::OK);

    // 관리자가 바꿔도 같다.
    let cookie = cookie_login(&b, "alice", "new-password").await;
    let (status, body) = admin
        .put(
            "/users/alice",
            json!({ "password": "reset-password" }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        whoami_with_cookie(&b, &cookie).await.0,
        StatusCode::UNAUTHORIZED
    );

    // 비밀번호가 아닌 것(역할)을 바꾸면 세션은 남는다.
    let cookie = cookie_login(&b, "alice", "reset-password").await;
    let (status, body) = admin
        .put("/users/alice", json!({ "role": "operator" }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = whoami_with_cookie(&b, &cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["role"], "operator");
}

fn sessions(env: &Env) -> Vec<Session> {
    env.cluster.list::<SessionSpec>().unwrap().1
}

/// 쿠키 `orbivisor_session=<값>`의 값
fn cookie_value(cookie: &str) -> &str {
    cookie.strip_prefix("orbivisor_session=").unwrap()
}

async fn logout_at(base: &str, cookie: &str) -> StatusCode {
    reqwest::Client::new()
        .post(format!("{base}/api/v1/auth/logout"))
        .header("cookie", cookie)
        .send()
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn sessions_live_in_the_cluster_and_work_on_every_node() {
    let env = Env::start().await;
    let b = serve_another_node(&env).await;

    // 노드 A에서 만든 세션으로 노드 B(메모리가 따로)에 요청한다.
    let cookie = cookie_login(&env.base, "admin", ADMIN_PASSWORD).await;
    let (status, body) = whoami_with_cookie(&b, &cookie).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["name"], "admin");
    // Raft에는 쿠키 값의 해시만 있다.
    let stored = sessions(&env);
    assert_eq!(stored.len(), 1);
    let value = cookie_value(&cookie);
    assert_eq!(
        stored[0].name,
        hex::encode(Sha256::digest(value.as_bytes()))
    );
    assert!(!serde_json::to_string(&stored[0]).unwrap().contains(value));
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let ttl = stored[0].spec.expires_at - now;
    assert!((12 * 3600 - 60..=12 * 3600).contains(&ttl), "{ttl}");

    // B에서 로그아웃하면 A에서도 끝난다.
    assert_eq!(logout_at(&b, &cookie).await, StatusCode::NO_CONTENT);
    assert!(sessions(&env).is_empty());
    assert_eq!(
        whoami_with_cookie(&env.base, &cookie).await.0,
        StatusCode::UNAUTHORIZED
    );
    // 이미 끝난 세션의 로그아웃도 된다.
    assert_eq!(logout_at(&env.base, &cookie).await, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn expired_sessions_are_rejected_everywhere() {
    let env = Env::start().await;
    let b = serve_another_node(&env).await;
    let cookie = cookie_login(&env.base, "admin", ADMIN_PASSWORD).await;
    let session = sessions(&env).remove(0);
    let spec = SessionSpec {
        expires_at: session.spec.expires_at - 13 * 3600,
        ..session.spec
    };
    env.cluster
        .update_spec(session.id, None, session.labels, &spec)
        .await
        .unwrap();
    for base in [&env.base, &b] {
        assert_eq!(
            whoami_with_cookie(base, &cookie).await.0,
            StatusCode::UNAUTHORIZED
        );
    }
}

#[tokio::test]
async fn last_use_is_recorded_in_the_cluster() {
    let env = Env::start().await;
    let cookie = cookie_login(&env.base, "admin", ADMIN_PASSWORD).await;
    let session = sessions(&env).remove(0);
    // 만들 때 적고, 1분 안에 다시 쓰면 적지 않는다.
    assert!(session.status.last_used > 0);
    assert_eq!(
        whoami_with_cookie(&env.base, &cookie).await.0,
        StatusCode::OK
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(sessions(&env)[0].revision, session.revision);

    // 1분보다 전에 쓴 세션이면 다음 요청이 적는다(기다리지 않고 뒤에서). 유휴 한도(기본 30분)보다는 가깝게.
    let two_minutes_ago = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        - 120;
    env.cluster
        .update_status::<SessionSpec>(
            session.id,
            &SessionStatus {
                last_used: two_minutes_ago,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        whoami_with_cookie(&env.base, &cookie).await.0,
        StatusCode::OK
    );
    let deadline = Instant::now() + WAIT;
    while sessions(&env)[0].status.last_used < session.status.last_used {
        assert!(Instant::now() < deadline, "last use not recorded");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn password_change_and_user_deletion_delete_their_sessions() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let alice = env.user("alice", "viewer").await;
    env.user("bob", "viewer").await;
    let before = sessions(&env).len();
    cookie_login(&env.base, "alice", "password-1").await;
    cookie_login(&env.base, "bob", "password-1").await;
    assert_eq!(sessions(&env).len(), before + 2);

    let (status, body) = alice
        .put(
            "/users/alice",
            json!({ "password": "new-password", "current_password": "password-1" }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let users = |env: &Env| {
        sessions(env)
            .into_iter()
            .map(|s| s.spec.user)
            .collect::<Vec<_>>()
    };
    let alice_id = env
        .cluster
        .get_by_name::<UserSpec>("alice")
        .unwrap()
        .unwrap()
        .id;
    let bob_id = env
        .cluster
        .get_by_name::<UserSpec>("bob")
        .unwrap()
        .unwrap()
        .id;
    assert!(!users(&env).contains(&alice_id));
    assert!(users(&env).contains(&bob_id));

    let (status, body) = admin.delete("/users/bob").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(!users(&env).contains(&bob_id));
}

/// 한 사용자의 Raft 세션은 32개까지이고, 넘으면 가장 오래된 것부터 지운다.
#[tokio::test]
async fn a_user_keeps_at_most_32_sessions() {
    let env = Env::start().await;
    let admin = env
        .cluster
        .get_by_name::<UserSpec>("admin")
        .unwrap()
        .unwrap();
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    // 오래된 세션 32개(앞의 것일수록 일찍 끝난다)
    for i in 0..32u64 {
        let session = Session::new(
            format!("{i:064x}"),
            SessionSpec {
                user: admin.id,
                epoch: admin.spec.session_epoch,
                expires_at: now + 3600 + i,
                pending: None,
            },
        );
        env.cluster.create(&session).await.unwrap();
    }
    let cookie = cookie_login(&env.base, "admin", ADMIN_PASSWORD).await;
    let mine: Vec<Session> = sessions(&env)
        .into_iter()
        .filter(|s| s.spec.user == admin.id)
        .collect();
    assert_eq!(mine.len(), 32);
    // 가장 오래된 것이 지워지고 새 세션이 남았다.
    assert!(!mine.iter().any(|s| s.name == format!("{:064x}", 0)));
    assert!(mine.iter().any(|s| s.name == format!("{:064x}", 1)));
    assert_eq!(
        whoami_with_cookie(&env.base, &cookie).await.0,
        StatusCode::OK
    );
}

/// 다른 노드의 메모리 세션(옛 노드가 남았을 때 만든 것)도 이 노드의 로그아웃으로 끝난다: 이 노드는 Raft에
/// 로그아웃 표시를 남기고, 그 노드는 메모리 세션을 쓸 때 그 표시를 보고 거절한다.
#[tokio::test]
async fn logging_out_on_another_node_ends_a_node_local_session() {
    let env = Env::start().await;
    let mut old = Resource::new(
        "old",
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "127.0.0.1:1".into(),
            maintenance: false,
            witness: false,
            roles: None,
            gpu: None,
        },
    );
    old.status = NodeStatus {
        features: FEATURES
            .iter()
            .filter(|f| **f != "shared-sessions")
            .map(|f| f.to_string())
            .collect(),
        ..Default::default()
    };
    env.cluster.create(&old).await.unwrap();
    let b = serve_another_node(&env).await;
    // 노드 A의 메모리 세션
    let cookie = cookie_login(&env.base, "admin", ADMIN_PASSWORD).await;
    assert!(sessions(&env).is_empty());
    // 옛 노드가 업그레이드된 뒤 노드 B에서 로그아웃한다.
    let status = NodeStatus {
        features: FEATURES.iter().map(|f| f.to_string()).collect(),
        ..Default::default()
    };
    env.cluster
        .update_status::<NodeSpec>(old.id, &status)
        .await
        .unwrap();
    assert_eq!(logout_at(&b, &cookie).await, StatusCode::NO_CONTENT);
    let marks = sessions(&env);
    assert_eq!(marks.len(), 1);
    assert_eq!(
        marks[0].name,
        hex::encode(Sha256::digest(cookie_value(&cookie).as_bytes()))
    );
    assert_eq!(
        whoami_with_cookie(&env.base, &cookie).await.0,
        StatusCode::UNAUTHORIZED
    );
    // 표시는 다시 로그아웃해도 그대로다(정리 작업이 때가 되면 지운다).
    assert_eq!(logout_at(&b, &cookie).await, StatusCode::NO_CONTENT);
    assert_eq!(sessions(&env).len(), 1);
}

/// 로그아웃 표시는 로그인 실패처럼 IP마다 세어, 한 IP가 아무 쿠키로 표시를 쌓지 못한다. 막혀도 로그아웃은
/// 204다(알려 주지 않는다).
#[tokio::test]
async fn logout_marks_from_one_address_are_limited() {
    let env = Env::start().await;
    for i in 0..30u32 {
        let cookie = format!("orbivisor_session={i:064x}");
        assert_eq!(logout_at(&env.base, &cookie).await, StatusCode::NO_CONTENT);
    }
    assert_eq!(
        sessions(&env).len(),
        orbivisor_api::limit::IP_FAILURES as usize
    );
}

#[tokio::test]
async fn sessions_stay_on_the_node_while_a_node_is_not_upgraded() {
    let env = Env::start().await;
    // 세션 공유를 모르는 옛 노드가 남았다.
    let mut old = Resource::new(
        "old",
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "127.0.0.1:1".into(),
            maintenance: false,
            witness: false,
            roles: None,
            gpu: None,
        },
    );
    old.status = NodeStatus {
        features: FEATURES
            .iter()
            .filter(|f| **f != "shared-sessions")
            .map(|f| f.to_string())
            .collect(),
        ..Default::default()
    };
    env.cluster.create(&old).await.unwrap();
    let b = serve_another_node(&env).await;

    let cookie = cookie_login(&env.base, "admin", ADMIN_PASSWORD).await;
    assert!(sessions(&env).is_empty());
    assert_eq!(
        whoami_with_cookie(&env.base, &cookie).await.0,
        StatusCode::OK
    );
    assert_eq!(
        whoami_with_cookie(&b, &cookie).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(logout_at(&env.base, &cookie).await, StatusCode::NO_CONTENT);
    assert_eq!(
        whoami_with_cookie(&env.base, &cookie).await.0,
        StatusCode::UNAUTHORIZED
    );
}
