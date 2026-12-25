//! 계획 161: 사용자별 화면 설정 — 본인 것만, 적은 이름만 바뀜, 토큰은 403, 상한, 섞인 판 409, 감사에 남지 않음, 사용자와 함께 지워짐.

mod common;

use common::Env;
use orbivisor_types::node::USER_PREFS;
use orbivisor_types::user_prefs::UserPrefsSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};

const PATH: &str = "/auth/preferences";

/// 쿠키 세션으로 부르는 브라우저
struct Web {
    base: String,
    http: reqwest::Client,
    cookie: String,
    user: String,
}

impl Web {
    async fn login(env: &Env, user: &str, password: &str) -> Self {
        let http = reqwest::Client::new();
        let resp = http
            .post(format!("{}/api/v1/auth/login", env.base))
            .json(&json!({"username": user, "password": password}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let cookie = resp.headers()["set-cookie"].to_str().unwrap();
        let mut web = Self {
            base: env.base.clone(),
            http,
            cookie: cookie.split(';').next().unwrap().to_string(),
            user: String::new(),
        };
        web.user = web.get().await.1["user"].as_str().unwrap().to_string();
        web
    }

    async fn send(&self, r: reqwest::RequestBuilder) -> (StatusCode, Value) {
        let resp = r.header("cookie", &self.cookie).send().await.unwrap();
        let status = resp.status();
        let text = resp.text().await.unwrap();
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    async fn get(&self) -> (StatusCode, Value) {
        self.send(self.http.get(format!("{}/api/v1{PATH}", self.base)))
            .await
    }

    async fn patch(&self, values: Value) -> (StatusCode, Value) {
        self.patch_of(&self.user, values).await
    }

    async fn values(&self) -> Value {
        self.get().await.1["values"].clone()
    }

    async fn patch_of(&self, user: &str, values: Value) -> (StatusCode, Value) {
        self.send(
            self.http
                .patch(format!("{}/api/v1{PATH}", self.base))
                .json(&json!({ "user": user, "values": values })),
        )
        .await
    }
}

#[tokio::test]
async fn each_user_keeps_their_own_preferences() {
    let env = Env::start().await;
    let admin = env.admin().await;
    env.user("vera", "viewer").await;
    let boss = Web::login(&env, "admin", common::ADMIN_PASSWORD).await;
    let vera = Web::login(&env, "vera", "password-1").await;

    assert_eq!(vera.values().await, json!({}));
    // 읽기만 하는 역할도 자기 화면은 바꾼다.
    let (status, body) = vera
        .patch(json!({"theme": "dark", "home.layout": "{}"}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // 다른 브라우저가 다른 이름을 바꿔도 앞의 것은 남는다.
    let second = Web::login(&env, "vera", "password-1").await;
    second
        .patch(json!({"language": "ko", "home.layout": null}))
        .await;
    assert_eq!(
        vera.values().await,
        json!({"language": "ko", "theme": "dark"})
    );
    assert_eq!(boss.values().await, json!({}));

    // 같은 브라우저의 다른 탭이 그새 다른 사용자로 로그인했다: 앞 사용자의 것을 그 사용자에게 쓰지 않는다.
    let (status, body) = boss.patch_of(&vera.user, json!({"theme": "dark"})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "user_changed");
    assert_eq!(boss.values().await, json!({}));

    // 사용자를 지우면 설정도 지운다.
    assert_eq!(env.cluster.list::<UserPrefsSpec>().unwrap().1.len(), 1);
    assert_eq!(admin.delete("/users/vera").await.0, StatusCode::NO_CONTENT);
    assert!(env.cluster.list::<UserPrefsSpec>().unwrap().1.is_empty());
}

#[tokio::test]
async fn an_unchanged_patch_is_not_written() {
    let env = Env::start().await;
    let web = Web::login(&env, "admin", common::ADMIN_PASSWORD).await;
    web.patch(json!({"theme": "dark"})).await;
    let revision = env.cluster.list::<UserPrefsSpec>().unwrap().1[0].revision;
    assert_eq!(web.patch(json!({"theme": "dark"})).await.0, StatusCode::OK);
    assert_eq!(
        env.cluster.list::<UserPrefsSpec>().unwrap().1[0].revision,
        revision
    );
}

#[tokio::test]
async fn tokens_and_strangers_are_refused() {
    let env = Env::start().await;
    let web = Web::login(&env, "admin", common::ADMIN_PASSWORD).await;
    let (status, created) = web
        .send(
            web.http
                .post(format!("{}/api/v1/tokens", web.base))
                .json(&json!({"name": "ci"})),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let url = format!("{}/api/v1{PATH}", web.base);
    let secret = created["secret"].as_str().unwrap();
    for r in [
        web.http.get(&url),
        web.http
            .patch(&url)
            .json(&json!({"user": web.user, "values": {}})),
    ] {
        let resp = r.bearer_auth(secret).send().await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }
    let resp = web.http.get(&url).send().await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn limits_and_mixed_versions() {
    let env = Env::start().await;
    let web = Web::login(&env, "admin", common::ADMIN_PASSWORD).await;
    let (status, body) = web.patch(json!({"a": "x".repeat(16 * 1024 + 1)})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "preferences_too_large");
    let (status, body) = web.patch(json!({"": "x"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "bad_request");

    env.without_feature(USER_PREFS).await;
    let (status, body) = web.patch(json!({"theme": "dark"})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "cluster_upgrading");
    assert_eq!(web.get().await.0, StatusCode::OK);
}

#[tokio::test]
async fn preferences_are_not_audited() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let web = Web::login(&env, "admin", common::ADMIN_PASSWORD).await;
    assert_eq!(web.patch(json!({"theme": "dark"})).await.0, StatusCode::OK);
    // 쓰기 스레드가 앞의 요청까지 다 적게 한다.
    env.state.audit.shutdown().await;
    let (status, audit) = admin.get("/audit").await;
    assert_eq!(status, StatusCode::OK);
    assert!(audit.to_string().contains("/auth/login"));
    assert!(!audit.to_string().contains(PATH));
}

#[tokio::test]
async fn writes_are_limited_per_user() {
    let env = Env::start().await;
    let web = Web::login(&env, "admin", common::ADMIN_PASSWORD).await;
    for _ in 0..60 {
        assert_eq!(web.patch(json!({"theme": "dark"})).await.0, StatusCode::OK);
    }
    let (status, body) = web.patch(json!({"theme": "light"})).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["code"], "rate_limited");
}
