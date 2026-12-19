//! 계획 122: API 토큰 정책(기본 90일·최대 기한·기한 없는 토큰 허용)과 자동 교체(`POST /auth/tokens/self/rotate` — 같은 범위,
//! 기한 자름, 유예, 재사용이면 계열 폐기, 클러스터 묶기, 교체 불가 토큰, 계열 최대 기간), `whoami`의 토큰 기한, 경보
//! `token_reuse_detected`의 대상.

mod common;

use std::time::{SystemTime, UNIX_EPOCH};

use common::{Client, Env};
use orbivisor_types::audit::{AuditEntry, AuditQuery};
use orbivisor_types::auth::{ApiTokenSpec, ROTATION_GRACE_SECS};
use orbivisor_types::node::API_TOKEN_POLICY;
use reqwest::StatusCode;
use serde_json::{Value, json};

const DAY: u64 = 86_400;
const CLUSTER_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CLUSTER_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn code(body: &Value) -> &str {
    body["code"].as_str().unwrap_or_default()
}

fn client(env: &Env, secret: &str) -> Client {
    Client {
        base: env.base.clone(),
        http: reqwest::Client::new(),
        token: Some(secret.into()),
    }
}

fn token(env: &Env, name: &str) -> orbivisor_types::auth::ApiToken {
    env.cluster
        .get_by_name::<ApiTokenSpec>(name)
        .unwrap()
        .unwrap()
}

/// 토큰 spec을 바로 고친다(시각을 옮기는 대신).
async fn edit(env: &Env, name: &str, f: impl FnOnce(&mut ApiTokenSpec)) {
    let mut t = token(env, name);
    f(&mut t.spec);
    env.cluster
        .update_spec(t.id, None, t.labels.clone(), &t.spec)
        .await
        .unwrap();
}

/// 기한을 주지 않으면 90일, 정책 최대보다 길면 400 `token_expiry_too_long`, 기한 없음은 정책이 허락할 때만(400
/// `token_expiry_required`), 둘 다 주면 400. 정책은 admin만, 범위 밖은 400, 기본값이면 지운다. `whoami`가 토큰 기한과 정책을
/// 보인다.
#[tokio::test]
async fn the_policy_shapes_new_tokens() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, body) = admin.post("/tokens", json!({ "name": "plain" })).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let at = body["token"]["expires_at"].as_u64().unwrap();
    assert!(
        at >= now() + 90 * DAY - 60 && at <= now() + 90 * DAY,
        "{at}"
    );
    assert!(body["token"].get("rotation").is_none(), "{body}");

    let (status, body) = admin
        .post(
            "/tokens",
            json!({ "name": "long", "expires_at": now() + 400 * DAY }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "token_expiry_too_long");
    assert!(
        body["message"].as_str().unwrap().contains("365 days"),
        "{body}"
    );
    // 날짜로 고른 1년(그날 끝)은 받는다.
    let (status, body) = admin
        .post(
            "/tokens",
            json!({ "name": "year", "expires_at": now() + 365 * DAY + 3600 }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (status, body) = admin
        .post("/tokens", json!({ "name": "never", "no_expiry": true }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(code(&body), "token_expiry_required");
    let (status, body) = admin
        .post(
            "/tokens",
            json!({ "name": "both", "no_expiry": true, "expires_at": now() + DAY }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // 정책: admin만, 범위 검사, 허락하면 기한 없는 토큰
    let viewer = env.user("v", "viewer").await;
    let (status, _) = viewer
        .patch(
            "/settings",
            json!({ "api_tokens": { "allow_no_expiry": true } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = admin
        .patch(
            "/settings",
            json!({ "api_tokens": { "max_days": 0 } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = admin
        .patch(
            "/settings",
            json!({ "api_tokens": { "max_days": 30, "allow_no_expiry": true, "rotation_max_days": 0 } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = admin
        .post("/tokens", json!({ "name": "never", "no_expiry": true }))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert!(body["token"].get("expires_at").is_none(), "{body}");
    // 정책 최대가 90일보다 짧으면 기본도 그것
    let (_, body) = admin.post("/tokens", json!({ "name": "short" })).await;
    let at = body["token"]["expires_at"].as_u64().unwrap();
    assert!(
        at <= now() + 30 * DAY && at >= now() + 30 * DAY - 60,
        "{at}"
    );
    // 교체 가능 토큰은 기한이 있어야 한다.
    let (status, _) = admin
        .post(
            "/tokens",
            json!({ "name": "rot", "no_expiry": true, "rotatable": true }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = admin
        .post(
            "/tokens",
            json!({ "name": "bound", "bound_cluster": CLUSTER_A }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // whoami: 토큰으로 부르면 기한, 누구나 정책
    let (_, me) = admin.get("/auth/whoami").await;
    assert!(me["token"]["expires_at"].as_u64().is_some(), "{me}");
    assert_eq!(me["token"]["rotatable"], false);
    assert_eq!(me["token_policy"]["max_days"], 30);
    assert_eq!(me["token_policy"]["allow_no_expiry"], true);

    // 기본값으로 돌리면 지운다.
    let (status, body) = admin
        .patch(
            "/settings",
            json!({ "api_tokens": { "max_days": 365, "allow_no_expiry": false, "rotation_max_days": 365 } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let settings = env
        .cluster
        .get_by_name::<orbivisor_types::settings::SettingsSpec>("cluster")
        .unwrap()
        .unwrap();
    assert_eq!(settings.spec.api_tokens, None);

    // 옛 노드가 남으면 정책·교체 가능 토큰은 409
    env.without_feature(API_TOKEN_POLICY).await;
    let (status, _) = admin
        .patch(
            "/settings",
            json!({ "api_tokens": { "max_days": 10 } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = admin
        .post("/tokens", json!({ "name": "rot2", "rotatable": true }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

/// 교체는 수명을 늘리지 않는다 — 2분짜리 토큰을 바꾸면 새 토큰도 2분이다(전에는 1시간으로 늘었다).
#[tokio::test]
async fn rotation_does_not_lengthen_a_short_token() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let scope = json!({ "privileges": ["vm.power"], "targets": [{ "type": "root" }] });
    let (status, body) = admin
        .post(
            "/tokens",
            json!({ "name": "short", "rotatable": true, "bound_cluster": CLUSTER_A,
                     "expires_at": now() + 120, "scope": scope }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let old = client(&env, body["secret"].as_str().unwrap());
    let (status, body) = old
        .post(
            "/auth/tokens/self/rotate",
            json!({ "cluster_id": CLUSTER_A }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let at = body["token"]["expires_at"].as_u64().unwrap();
    assert!(at <= now() + 125, "새 토큰이 원래 수명보다 길다: {at}");
}

/// 교체 가능 토큰을 만들고 교체한다: 새 토큰은 같은 범위·같은 계열·잘린 기한·새 이름이고, 옛 토큰은 유예 동안 쓰인다.
/// 보통 토큰·세션·다른 클러스터·계열 끝은 거절한다.
#[tokio::test]
async fn rotation_keeps_the_scope_and_refuses_what_it_must() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let scope = json!({ "privileges": ["vm.power"], "targets": [{ "type": "root" }] });
    let (status, body) = admin
        .post(
            "/tokens",
            json!({ "name": "remote-dr", "rotatable": true, "bound_cluster": CLUSTER_A,
                     "expires_at": now() + 30 * DAY, "scope": scope }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let rotation = &body["token"]["rotation"];
    assert_eq!(rotation["family"], body["token"]["id"], "{body}");
    assert_eq!(rotation["bound_cluster"], CLUSTER_A);
    let old = client(&env, body["secret"].as_str().unwrap());
    let (_, me) = old.get("/auth/whoami").await;
    assert_eq!(me["token"]["rotatable"], true, "{me}");
    let ends = me["token"]["rotation_ends_at"].as_u64().unwrap();
    assert!(ends >= now() + 364 * DAY, "{me}");

    // 다른 클러스터는 거절(폐기는 하지 않는다)
    let (status, body) = old
        .post(
            "/auth/tokens/self/rotate",
            json!({ "cluster_id": CLUSTER_B }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(code(&body), "token_cluster_mismatch");
    // 보통 토큰은 403
    let (status, body) = admin
        .post(
            "/auth/tokens/self/rotate",
            json!({ "cluster_id": CLUSTER_A }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(code(&body), "token_not_rotatable");

    let (status, body) = old
        .post(
            "/auth/tokens/self/rotate",
            json!({ "cluster_id": CLUSTER_A }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let new_token = &body["token"];
    assert!(
        new_token["name"]
            .as_str()
            .unwrap()
            .starts_with("remote-dr-r"),
        "{body}"
    );
    assert_eq!(new_token["scope"], scope, "범위는 그대로");
    assert_eq!(new_token["rotation"]["family"], rotation["family"]);
    let at = new_token["expires_at"].as_u64().unwrap();
    assert!(
        at >= now() + 30 * DAY - 120 && at <= now() + 30 * DAY + 1,
        "{at}"
    );
    let new = client(&env, body["secret"].as_str().unwrap());
    assert_eq!(new.get("/auth/whoami").await.0, StatusCode::OK);
    // 옛 토큰은 유예 동안 그대로 쓰이고, whoami가 교체됐음을 알린다(원격 연결이 다시 교체하지 않게).
    let (status, me) = old.get("/auth/whoami").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["token"]["rotated"], true, "{me}");
    let marked = token(&env, "remote-dr");
    let r = marked.spec.rotation.unwrap();
    assert_eq!(
        r.rotated_to.unwrap().to_string(),
        new_token["id"].as_str().unwrap()
    );

    // 계열 최대 기간이 지났으면 403(사람이 다시 인증)
    let new_name = new_token["name"].as_str().unwrap().to_string();
    edit(&env, &new_name, |s| {
        s.rotation.as_mut().unwrap().family_started_at = now() - 366 * DAY;
    })
    .await;
    let (status, body) = new
        .post(
            "/auth/tokens/self/rotate",
            json!({ "cluster_id": CLUSTER_A }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(code(&body), "token_rotation_ended");
    // 정책이 제한을 끄면(0) 다시 된다 — 기한은 정책 최대로 자른다.
    admin
        .patch(
            "/settings",
            json!({ "api_tokens": { "max_days": 7, "rotation_max_days": 0 } }),
            None,
        )
        .await;
    let (status, body) = new
        .post(
            "/auth/tokens/self/rotate",
            json!({ "cluster_id": CLUSTER_A }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let at = body["token"]["expires_at"].as_u64().unwrap();
    assert!(at <= now() + 7 * DAY, "{at}");
}

/// 교체된 토큰을 유예 뒤에 쓰거나 그것으로 다시 교체하면 계열 전체가 폐기되고(401 `token_revoked`), 재사용 표시가 남고 감사에
/// 적힌다. 보통 토큰은 영향이 없다.
#[tokio::test]
async fn reuse_after_the_grace_revokes_the_family() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let rotate = |c: &Client| {
        let c = c.clone();
        async move {
            c.post(
                "/auth/tokens/self/rotate",
                json!({ "cluster_id": CLUSTER_A }),
            )
            .await
        }
    };
    // 1) 유예 뒤 사용
    let (_, body) = admin
        .post("/tokens", json!({ "name": "fam", "rotatable": true }))
        .await;
    let first = client(&env, body["secret"].as_str().unwrap());
    let (status, body) = rotate(&first).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let second = client(&env, body["secret"].as_str().unwrap());
    edit(&env, "fam", |s| {
        s.rotation.as_mut().unwrap().rotated_at = Some(now() - ROTATION_GRACE_SECS - 5);
    })
    .await;
    let (status, body) = first.get("/vms").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(code(&body), "token_revoked");
    // 계열의 새 토큰도 폐기됐다.
    let (status, body) = second.get("/vms").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(code(&body), "token_revoked");
    let fam = token(&env, "fam").spec.rotation.unwrap();
    assert!(fam.reused_at.is_some() && fam.revoked_at.is_some());
    // 목록에 보인다(경보 대상)
    let (_, list) = admin.get("/tokens").await;
    let shown = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "fam")
        .unwrap();
    assert!(shown["rotation"]["reused_at"].as_u64().is_some(), "{shown}");
    // 보통 토큰은 그대로
    assert_eq!(admin.get("/vms").await.0, StatusCode::OK);

    // 2) 교체된 토큰으로 다시 교체(유예 안이라도)
    let (_, body) = admin
        .post("/tokens", json!({ "name": "fam2", "rotatable": true }))
        .await;
    let a = client(&env, body["secret"].as_str().unwrap());
    let (_, body) = rotate(&a).await;
    let b = client(&env, body["secret"].as_str().unwrap());
    let (status, body) = rotate(&a).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(code(&body), "token_revoked");
    assert_eq!(b.get("/vms").await.0, StatusCode::UNAUTHORIZED);

    // 감사: 재사용 줄에 비밀이 없다.
    let start = std::time::Instant::now();
    let entries = loop {
        let entries: Vec<AuditEntry> = env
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
        if entries
            .iter()
            .filter(|e| e.action == "api_token.reuse_detected")
            .count()
            >= 2
        {
            break entries;
        }
        assert!(
            start.elapsed() < common::WAIT,
            "audit entries: {entries:#?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    let text = format!("{entries:?}");
    assert!(!text.contains(b.token.as_ref().unwrap().rsplit('_').next().unwrap()));
    let rotated: Vec<&AuditEntry> = entries
        .iter()
        .filter(|e| e.path.ends_with("/auth/tokens/self/rotate"))
        .collect();
    assert!(!rotated.is_empty());
}
