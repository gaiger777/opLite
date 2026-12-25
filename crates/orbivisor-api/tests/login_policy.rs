//! 계획 127: 로그인 정책 — 비밀번호 길이·종류·재사용, 연속 실패 잠금과 관리자 풀기, 다음 로그인에 바꾸기·사용 기간(바꾸기 전에는
//! 나·로그아웃·자기 비밀번호만), 업그레이드 전 비밀번호의 시계 시작, 유휴 세션 끊기(`Orbivisor-Idle` 요청은 활동이 아님), 로그인
//! 경고문과 동의, 섞인 판(기능 `login-policy`가 없는 노드)의 설정 409.

mod common;

use std::time::{SystemTime, UNIX_EPOCH};

use common::Env;
use orbivisor_types::auth::{Lockout, SessionSpec, SessionStatus, UserSpec, UserStatus};
use orbivisor_types::node::LOGIN_POLICY;
use reqwest::StatusCode;
use serde_json::{Value, json};

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn code(body: &Value) -> &str {
    body["code"].as_str().unwrap_or_default()
}

/// 쿠키 세션으로 부르는 클라이언트(웹 UI처럼)
struct Web {
    base: String,
    http: reqwest::Client,
    cookie: String,
}

impl Web {
    async fn send(&self, r: reqwest::RequestBuilder) -> (StatusCode, Value) {
        let resp = r.header("cookie", &self.cookie).send().await.unwrap();
        let status = resp.status();
        let text = resp.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    async fn get(&self, path: &str) -> (StatusCode, Value) {
        self.send(self.http.get(format!("{}/api/v1{path}", self.base)))
            .await
    }

    async fn get_idle(&self, path: &str) -> (StatusCode, Value) {
        self.send(
            self.http
                .get(format!("{}/api/v1{path}", self.base))
                .header("orbivisor-idle", "1"),
        )
        .await
    }

    async fn put(&self, path: &str, body: Value) -> (StatusCode, Value) {
        self.send(
            self.http
                .put(format!("{}/api/v1{path}", self.base))
                .json(&body),
        )
        .await
    }
}

/// 로그인을 부르고 (상태, 본문, 쿠키 세션)
async fn login(env: &Env, body: Value) -> (StatusCode, Value, Option<Web>) {
    let http = reqwest::Client::new();
    let resp = http
        .post(format!("{}/api/v1/auth/login", env.base))
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = resp.status();
    let cookie = resp
        .headers()
        .get("set-cookie")
        .map(|c| c.to_str().unwrap().split(';').next().unwrap().to_string());
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    let web = cookie.map(|cookie| Web {
        base: env.base.clone(),
        http,
        cookie,
    });
    (status, body, web)
}

async fn web(env: &Env, user: &str, password: &str) -> Web {
    let (status, body, web) = login(env, json!({ "username": user, "password": password })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    web.unwrap()
}

fn user(env: &Env, name: &str) -> orbivisor_types::auth::User {
    env.cluster.get_by_name::<UserSpec>(name).unwrap().unwrap()
}

/// 새 비밀번호는 정책(기본 10자·2종류)을 지키고, 지금·앞선 비밀번호를 다시 쓰지 못한다. 이력은 사용자 보기에 나오지 않는다.
#[tokio::test]
async fn passwords_follow_the_policy_and_are_not_reused() {
    let env = Env::start().await;
    let admin = env.admin().await;
    for weak in ["short-1", "onlyletterslong", "1234567890123"] {
        let (status, body) = admin
            .post(
                "/users",
                json!({ "name": "bob", "password": weak, "role": "viewer" }),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{weak}: {body}");
        assert_eq!(code(&body), "weak_password");
    }
    let (status, body) = admin
        .post(
            "/users",
            json!({ "name": "bob", "password": "first-pass-1", "role": "viewer" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(body.get("password_changed_at").is_some(), "{body}");
    let bob = web(&env, "bob", "first-pass-1").await;
    let change =
        |current: &str, next: &str| json!({ "current_password": current, "password": next });
    let (status, body) = bob
        .put("/users/bob", change("first-pass-1", "first-pass-1"))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "password_reused");
    let (status, body) = bob
        .put("/users/bob", change("first-pass-1", "second-pass-2"))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(user(&env, "bob").spec.password.history.len(), 1);
    // 바꾸면 세션이 끝난다 — 다시 로그인해 앞의 비밀번호로 되돌리려 한다.
    let bob = web(&env, "bob", "second-pass-2").await;
    let (status, body) = bob
        .put("/users/bob", change("second-pass-2", "first-pass-1"))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "password_reused");
    // 정책 읽기는 로그인한 누구나
    let (status, policy) = bob.get("/auth/password-policy").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(policy["min_length"], 10);
    // 관리자가 정할 때는 재사용을 보지 않는다(남의 옛 비밀번호를 맞춰 보지 못하게).
    let (status, body) = admin
        .put("/users/bob", json!({ "password": "first-pass-1" }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, list) = admin.get("/users").await;
    assert!(!list.to_string().contains("argon2"), "{list}");
}

/// 문턱만큼 이어서 틀리면 잠기고(감사 `user.locked`), 잠긴 동안은 맞는 비밀번호도 틀린 비밀번호와 같은 401이다(없는
/// 사용자와 구별되지 않게). 관리자가 풀면
/// 다시 된다. 잠금 시간이 지나면 저절로 풀린다.
#[tokio::test]
async fn failed_logins_lock_the_account_until_unlocked() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, body) = admin
        .patch(
            "/settings",
            json!({ "passwords": { "lockout_threshold": 3, "lockout_minutes": 0 } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    env.user("carol", "viewer").await;
    for _ in 0..3 {
        let (status, _, _) = login(
            &env,
            json!({ "username": "carol", "password": "wrong-pass-9" }),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    // 실패 수는 뒤에서 쓴다(응답 시간으로 사용자가 있는지 드러나지 않게).
    let mut lockout = None;
    for _ in 0..100 {
        lockout = user(&env, "carol").status.lockout;
        if lockout.is_some_and(|l| l.failures == 3) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let lockout = lockout.unwrap();
    assert_eq!(lockout.failures, 3);
    assert!(lockout.locked_at.is_some());
    let (status, body, _) = login(
        &env,
        json!({ "username": "carol", "password": "password-1" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(code(&body), "invalid_credentials");
    let (_, list) = admin.get("/users").await;
    let carol = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["name"] == "carol")
        .unwrap();
    assert_eq!(carol["locked"], true, "{carol}");
    let (status, body) = admin.post("/users/carol/unlock", json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.get("locked").is_none(), "{body}");
    web(&env, "carol", "password-1").await;
    until(|| user(&env, "carol").status.lockout.is_none()).await;
    // 잠금 시간(기본 30분)이 지나면 저절로 풀린다.
    let (status, _) = admin
        .patch(
            "/settings",
            json!({ "passwords": { "lockout_threshold": 3, "lockout_minutes": 30 } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let carol = user(&env, "carol");
    env.cluster
        .update_status::<UserSpec>(
            carol.id,
            &UserStatus {
                lockout: Some(Lockout {
                    failures: 3,
                    locked_at: Some(now() - 31 * 60),
                }),
                ..carol.status.clone()
            },
        )
        .await
        .unwrap();
    web(&env, "carol", "password-1").await;
    // 잠금을 감사에 남긴다.
    env.audit_written().await;
    let (_, audit) = admin.get("/audit?action=user.locked").await;
    assert!(audit.to_string().contains("user.locked"), "{audit}");
}

/// 대화형 로그인마다 사용자 상태에 로그인 때를 적고 앞 값을 `previous_login_at`으로 옮긴다(홈 "마지막 접속 이후"). `whoami`가 자기
/// 것만 내주고 사용자 목록에는 없다. API 토큰 요청은 세지 않는다. 실패 수를 지우는 쓰기가 로그인 때를 지우지 않는다.
#[tokio::test]
async fn logins_are_recorded_for_the_user_alone() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, body) = admin
        .patch(
            "/settings",
            json!({ "passwords": { "lockout_threshold": 5 } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    env.user("erin", "viewer").await;
    let first = user(&env, "erin").status;
    let at = first.last_login_at.expect("the first login is recorded");
    assert!(at + 60 >= now(), "{first:?}");
    assert_eq!(first.previous_login_at, None);

    let erin = web(&env, "erin", "password-1").await;
    let (status, who) = erin.get("/auth/whoami").await;
    assert_eq!(status, StatusCode::OK, "{who}");
    assert_eq!(who["previous_login_at"], json!(at), "{who}");
    assert!(who["last_login_at"].as_u64().unwrap() >= at, "{who}");

    // 남의 로그인 때는 사용자 목록·보기에 나오지 않는다.
    let (_, list) = admin.get("/users").await;
    assert!(!list.to_string().contains("login_at"), "{list}");
    let (_, one) = admin.get("/users/erin").await;
    assert!(!one.to_string().contains("login_at"), "{one}");

    // API 토큰 요청은 로그인이 아니다.
    let (status, token) = erin
        .send(
            erin.http
                .post(format!("{}/api/v1/tokens", erin.base))
                .json(&json!({ "name": "t1" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{token}");
    let before = user(&env, "erin").status;
    let resp = reqwest::Client::new()
        .get(format!("{}/api/v1/auth/whoami", env.base))
        .bearer_auth(token["secret"].as_str().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let who: Value = resp.json().await.unwrap();
    assert_eq!(who["previous_login_at"], json!(at), "{who}");
    assert_eq!(user(&env, "erin").status, before);

    // 틀린 뒤 맞은 로그인: 실패 수를 지워도 로그인 때는 남는다.
    let (status, _, _) = login(
        &env,
        json!({ "username": "erin", "password": "wrong-pass-9" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    until(|| user(&env, "erin").status.lockout.is_some()).await;
    let last = user(&env, "erin").status.last_login_at;
    web(&env, "erin", "password-1").await;
    until(|| user(&env, "erin").status.lockout.is_none()).await;
    let status = user(&env, "erin").status;
    assert_eq!(status.previous_login_at, last, "{status:?}");
    assert!(status.last_login_at.is_some(), "{status:?}");
}

/// 관리자가 정한 비밀번호(기본)와 사용 기간이 지난 비밀번호는 바꾸기 전에는 나·로그아웃·자기 비밀번호만 쓴다. API 토큰은 걸지
/// 않는다. 업그레이드 전 비밀번호(바꾼 때 모름)는 첫 로그인부터 사용 기간을 센다.
#[tokio::test]
async fn a_required_change_blocks_everything_else() {
    let env = Env::start().await;
    let admin = env.admin().await;
    env.user("dave", "operator").await;
    // 관리자가 남의 비밀번호를 정하면 기본으로 다음 로그인에 바꿔야 한다.
    let (status, body) = admin
        .put("/users/dave", json!({ "password": "set-by-admin-1" }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["password_change_required"], true, "{body}");
    let dave = web(&env, "dave", "set-by-admin-1").await;
    let (status, me) = dave.get("/auth/whoami").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["password_change_required"], true, "{me}");
    let (status, body) = dave.get("/vms").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(code(&body), "password_change_required");
    let (status, body) = dave
        .put(
            "/users/dave",
            json!({ "current_password": "set-by-admin-1", "password": "dave-own-pass-2" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let dave = web(&env, "dave", "dave-own-pass-2").await;
    assert_eq!(dave.get("/vms").await.0, StatusCode::OK);
    assert!(!user(&env, "dave").spec.password.must_change);

    // `must_change_password: false`면 그대로 쓴다.
    let (status, body) = admin
        .put(
            "/users/dave",
            json!({ "password": "set-by-admin-3", "must_change_password": false }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.get("password_change_required").is_none(), "{body}");

    // 사용 기간(기본 90일)이 지났다
    let mut u = user(&env, "dave");
    u.spec.password.changed_at = now() - 91 * 86_400;
    env.cluster
        .update_spec(u.id, None, u.labels.clone(), &u.spec)
        .await
        .unwrap();
    let dave = web(&env, "dave", "set-by-admin-3").await;
    assert_eq!(dave.get("/vms").await.0, StatusCode::FORBIDDEN);
    // 토큰은 걸지 않는다(로그인이 쿠키로 만든 토큰은 다른 경로 — 정책 전의 토큰처럼 바로 만든다)
    let (status, me) = dave.get("/auth/whoami").await;
    assert_eq!(status, StatusCode::OK);
    assert!(me["password_expires_at"].as_u64().unwrap() < now());

    // 업그레이드 전 비밀번호: 바꾼 때를 모르면 로그인할 때 적는다(만료로 보지 않는다).
    let mut u = user(&env, "dave");
    u.spec.password.changed_at = 0;
    env.cluster
        .update_spec(u.id, None, u.labels.clone(), &u.spec)
        .await
        .unwrap();
    let dave = web(&env, "dave", "set-by-admin-3").await;
    assert_eq!(dave.get("/vms").await.0, StatusCode::OK);
    until(|| user(&env, "dave").spec.password.changed_at + 60 >= now()).await;
}

/// 뒤에서 쓰는 것(로그인의 잠금·사용 기간 기록)을 2초까지 기다린다.
async fn until(cond: impl Fn() -> bool) {
    for _ in 0..100 {
        if cond() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("not reached in time");
}

async fn set_last_used(env: &Env, session: &str, at: u64) {
    let s = env
        .cluster
        .get_by_name::<SessionSpec>(session)
        .unwrap()
        .unwrap();
    env.cluster
        .update_status::<SessionSpec>(s.id, &SessionStatus { last_used: at })
        .await
        .unwrap();
}

/// 유휴 한도보다 오래 활동이 없으면 세션이 끝나고(지운다), `Orbivisor-Idle: 1` 요청은 활동으로 치지 않는다.
#[tokio::test]
async fn idle_sessions_end() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, body) = admin
        .patch(
            "/settings",
            json!({ "sessions": { "idle_minutes": 5 } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    env.user("erin", "viewer").await;
    let erin = web(&env, "erin", "password-1").await;
    let (status, me) = erin.get("/auth/whoami").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["session_idle_minutes"], 5, "{me}");
    // 쿠키 값의 SHA-256이 Raft 세션의 이름이다.
    let name = {
        use sha2::Digest;
        let value = erin.cookie.split_once('=').unwrap().1;
        hex::encode(sha2::Sha256::digest(value.as_bytes()))
    };
    let session = || env.cluster.get_by_name::<SessionSpec>(&name).unwrap();
    // 자동 새로 고침은 마지막 활동을 옮기지 않는다.
    set_last_used(&env, &name, now() - 200).await;
    assert_eq!(erin.get_idle("/vms").await.0, StatusCode::OK);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(session().unwrap().status.last_used <= now() - 200);
    // 사용자의 요청은 옮긴다.
    assert_eq!(erin.get("/vms").await.0, StatusCode::OK);
    let mut moved = false;
    for _ in 0..50 {
        if session().unwrap().status.last_used + 5 >= now() {
            moved = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(moved);
    // 한도(5분 + 적기 간격 1분)를 넘으면 끝나고 지운다.
    set_last_used(&env, &name, now() - 7 * 60).await;
    assert_eq!(erin.get("/vms").await.0, StatusCode::UNAUTHORIZED);
    let mut gone = false;
    for _ in 0..50 {
        if session().is_none() {
            gone = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(gone);
}

/// 경고문은 로그인 전에 읽고, 동의를 요구하면 동의 없는 로그인은 400 `notice_not_acknowledged`다. 길이·제어 문자는 400,
/// `null`은 지운다.
#[tokio::test]
async fn the_login_notice_is_shown_and_acknowledged() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let anonymous = env.anonymous();
    let (status, body) = anonymous.get("/auth/login-notice").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "text": "", "require_ack": false }));
    for bad in [
        json!({ "text": "x".repeat(2001) }),
        json!({ "text": "a\u{1b}[2J" }),
        json!({ "text": "  " }),
    ] {
        let (status, body) = admin
            .patch("/settings", json!({ "login_notice": bad }), None)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    let text = "인가된 사용자만 쓸 수 있습니다.\n모든 활동은 기록됩니다.";
    let (status, body) = admin
        .patch(
            "/settings",
            json!({ "login_notice": { "text": text, "require_ack": true } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, body) = anonymous.get("/auth/login-notice").await;
    assert_eq!(body["text"], text);
    assert_eq!(body["require_ack"], true);
    let (status, body, _) = login(
        &env,
        json!({ "username": "admin", "password": common::ADMIN_PASSWORD }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "notice_not_acknowledged");
    let (status, body, _) = login(
        &env,
        json!({ "username": "admin", "password": common::ADMIN_PASSWORD, "acknowledge_notice": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = admin
        .patch("/settings", json!({ "login_notice": null }), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = anonymous.get("/auth/login-notice").await;
    assert_eq!(body["text"], "");
}

/// 섞인 판: 기능이 없는 노드가 있으면 정책 설정은 409이고, 사용자 칸·잠금을 쓰지 않는다(길이·종류 검사는 건다).
#[tokio::test]
async fn mixed_versions_do_not_write_the_new_fields() {
    let env = Env::start().await;
    let admin = env.admin().await;
    env.without_feature(LOGIN_POLICY).await;
    for patch in [
        json!({ "passwords": { "min_length": 12 } }),
        json!({ "sessions": { "idle_minutes": 10 } }),
        json!({ "login_notice": { "text": "hi" } }),
    ] {
        let (status, body) = admin.patch("/settings", patch, None).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
    }
    let (status, body) = admin
        .post(
            "/users",
            json!({ "name": "fred", "password": "fred-pass-1", "role": "viewer", "must_change_password": true }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(user(&env, "fred").spec.password.is_empty());
    for _ in 0..3 {
        login(
            &env,
            json!({ "username": "fred", "password": "wrong-pass-9" }),
        )
        .await;
    }
    until(|| user(&env, "fred").status.lockout.is_none()).await;
    let (status, body) = admin
        .post(
            "/users",
            json!({ "name": "gina", "password": "short", "role": "viewer" }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}
