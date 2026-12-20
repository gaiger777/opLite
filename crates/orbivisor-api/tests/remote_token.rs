//! 계획 122: 원격 연결의 아이디·암호로 토큰 받기(`POST /remotes/token` — 고정 CA, 2단계 인증 OTP, 패스키 전용, 틀린 암호,
//! 지문 다름, 암호가 감사·응답에 없음)와 리더의 토큰 관리(원격의 기한을 상태에 적고, 때가 되면 교체해 spec에 쓴다).

mod common;

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use common::{Env, TlsServer, WAIT};
use orbivisor_api::{RemotePoller, RemotePollerConfig};
use orbivisor_types::audit::{AuditEntry, AuditQuery};
use orbivisor_types::auth::UserSpec;
use orbivisor_types::remote::{RemoteSpec, token_id};
use orbivisor_types::resource::Resource;
use orbivisor_types::two_factor::{Passkey, Totp, TwoFactorSpec, decode_secret, totp, totp_step};
use reqwest::StatusCode;
use serde_json::{Value, json};

const PASSWORD: &str = "password-1";
const SECRET: &str = "JBSWY3DPEHPK3PXP";

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

struct Remote {
    env: Env,
    server: TlsServer,
}

/// 원격 클러스터: 운영자 `ops`(로컬 사용자, 비밀번호 `password-1`)
async fn remote() -> Remote {
    let env = Env::start().await;
    let server = env.serve_tls().await;
    let (status, body) = env
        .admin()
        .await
        .post(
            "/users",
            json!({ "name": "ops", "password": PASSWORD, "role": "admin" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    Remote { env, server }
}

fn request(r: &Remote, password: &str) -> Value {
    json!({
        "url": r.server.url,
        "ca_fingerprint": r.env.ca_fingerprint(),
        "username": "ops",
        "password": password,
    })
}

/// 원격 사용자 `user`에게 2단계 인증 요소를 바로 넣는다.
async fn second_factor(r: &Remote, user: &str, totp_on: bool, passkey: bool) {
    let u = r
        .env
        .cluster
        .get_by_name::<UserSpec>(user)
        .unwrap()
        .unwrap();
    let spec = TwoFactorSpec {
        user: u.id,
        totp: totp_on.then(|| Totp {
            secret: SECRET.into(),
            confirmed: true,
            created_at: now(),
        }),
        recovery: vec![],
        webauthn: if passkey {
            vec![Passkey {
                id: "cred".into(),
                name: "key".into(),
                rp_id: "elsewhere.example".into(),
                cose_key: vec![1, 2, 3],
                sign_count: 0,
                created_at: now(),
            }]
        } else {
            vec![]
        },
    };
    r.env
        .cluster
        .create(&Resource::new(u.id.to_string(), spec))
        .await
        .unwrap();
}

async fn audit(env: &Env) -> Vec<AuditEntry> {
    env.state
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
        .unwrap()
}

/// 감사 쓰기는 기다리지 않는다(쓰기 스레드) — `found`가 맞을 때까지 다시 읽는다.
async fn audit_until(env: &Env, found: impl Fn(&[AuditEntry]) -> bool) -> Vec<AuditEntry> {
    let start = Instant::now();
    loop {
        let entries = audit(env).await;
        if found(&entries) {
            return entries;
        }
        assert!(start.elapsed() < WAIT, "audit entries: {entries:#?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// 아이디·암호로 받은 토큰은 원격에서 `remote-<이 클러스터>` 이름의 교체 가능 토큰(이 클러스터에 묶임)이고, 그대로 원격
/// 등록에 쓴다. 감사에는 사용자 이름만 있고 암호는 없다. 같은 이름이 있으면 `-2`. 원격의 세션은 닫는다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_password_sign_in_gets_a_rotatable_token() {
    let local = Env::start().await;
    let admin = local.admin().await;
    let r = remote().await;
    let mut req = request(&r, PASSWORD);
    req["expires_at"] = json!(now() + 30 * 86_400);
    let (status, got) = admin.post("/remotes/token", req.clone()).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    let token = got["token"].as_str().unwrap().to_string();
    assert!(token_id(&token).is_some());
    assert_eq!(got["name"], "remote-test");
    assert_eq!(got["rotatable"], true);
    let at = got["expires_at"].as_u64().unwrap();
    assert!(at > now() + 29 * 86_400, "{got}");
    let stored = r
        .env
        .cluster
        .get_by_name::<orbivisor_types::auth::ApiTokenSpec>("remote-test")
        .unwrap()
        .unwrap();
    let rotation = stored.spec.rotation.unwrap();
    let local_id = local
        .ca_fingerprint()
        .trim_start_matches("sha256:")
        .to_string();
    assert_eq!(rotation.bound_cluster.as_deref(), Some(local_id.as_str()));
    // 원격 세션은 로그아웃으로 닫혔다(만든 토큰만 남음).
    assert!(
        r.env
            .cluster
            .list::<orbivisor_types::auth::SessionSpec>()
            .unwrap()
            .1
            .iter()
            .all(|s| s.spec.user != stored.spec.user),
        "the remote session was not closed"
    );

    let (status, created) = admin
        .post(
            "/remotes",
            json!({ "name": "dr", "url": r.server.url, "ca_fingerprint": r.env.ca_fingerprint(), "token": token }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["status"]["reachable"], true, "{created}");

    // 같은 이름이 있으면 `-2`
    let (status, again) = admin.post("/remotes/token", request(&r, PASSWORD)).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["name"], "remote-test-2");

    // 이 클러스터 감사: 사용자 이름은 있고 암호·토큰은 없다.
    let entries = audit_until(&local, |e| format!("{e:?}").contains("as user ops")).await;
    let text = format!("{entries:?}");
    assert!(!text.contains(PASSWORD), "{text}");
    assert!(!text.contains(token.rsplit('_').next().unwrap()), "{text}");
    // 원격 감사에도 암호가 없다.
    assert!(!format!("{:?}", audit(&r.env).await).contains(PASSWORD));
}

/// 틀린 암호 400 `remote_login_failed`(다시 하지 않음), 지문이 다르면 암호를 보내기 전에 400, 원격이 뷰어면 admin이 아닌
/// 사용자는 이 끝점을 못 쓴다(403), 이름 `token`의 원격은 만들 수 없다.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refusals_are_clear() {
    let local = Env::start().await;
    let admin = local.admin().await;
    let r = remote().await;
    let (status, body) = admin
        .post("/remotes/token", request(&r, "wrong-password"))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "remote_login_failed");
    assert!(!body.to_string().contains("wrong-password"), "{body}");

    let mut other = request(&r, PASSWORD);
    other["ca_fingerprint"] = json!(local.ca_fingerprint());
    let (status, body) = admin.post("/remotes/token", other).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "remote_fingerprint_mismatch");
    // 지문이 다르면 로그인하지 않았다(원격 시도 기록 없음 — 원격 감사에 로그인 줄이 없다).
    let is_login = |e: &AuditEntry| {
        e.path.ends_with("/auth/login")
            && e.detail
                .as_deref()
                .is_some_and(|d| d.contains("username=ops"))
    };
    let logins = audit_until(&r.env, |es| es.iter().any(is_login))
        .await
        .into_iter()
        .filter(is_login)
        .count();
    assert_eq!(
        logins, 1,
        "only the wrong-password attempt reached the remote"
    );

    let viewer = local.user("v", "viewer").await;
    let (status, _) = viewer.post("/remotes/token", request(&r, PASSWORD)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, body) = admin
        .post(
            "/remotes",
            json!({ "name": "token", "url": r.server.url, "ca_fingerprint": r.env.ca_fingerprint(), "token": "opl_0192f0c15d2e70008000000000000000_x" }),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

/// 2단계 인증: 코드가 없으면 400 `remote_otp_required`, 맞는 코드면 토큰, 패스키만 있는 계정은 400 `remote_passkey_only`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn second_factors_need_an_otp_or_point_to_the_web() {
    let local = Env::start().await;
    let admin = local.admin().await;
    let r = remote().await;
    second_factor(&r, "ops", true, false).await;
    let (status, body) = admin.post("/remotes/token", request(&r, PASSWORD)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "remote_otp_required");
    let code = format!(
        "{:06}",
        totp(&decode_secret(SECRET).unwrap(), totp_step(now()), 6)
    );
    let mut req = request(&r, PASSWORD);
    req["otp"] = json!(code);
    let (status, body) = admin.post("/remotes/token", req).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!format!("{:?}", audit(&local).await).contains(&code));

    let (status, body) = r
        .env
        .admin()
        .await
        .post(
            "/users",
            json!({ "name": "pk", "password": PASSWORD, "role": "admin" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    second_factor(&r, "pk", false, true).await;
    let mut req = request(&r, PASSWORD);
    req["username"] = json!("pk");
    let (status, body) = admin.post("/remotes/token", req).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "remote_passkey_only");
}

/// 리더의 토큰 관리: 원격의 기한을 상태 `token`에 적고(30초 수집이 지우지 않음), 교체할 때(수명 20초 토큰 — 절반)가 되면
/// 깨어 바꿔 spec에 쓴다. 옛 토큰은 원격에서 교체됨 표시가 붙는다. 교체할 수 없는 토큰은 `error`에 까닭.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_leader_records_expiry_and_rotates() {
    let local = Env::start().await;
    let admin = local.admin().await;
    let r = remote().await;
    let (_, got) = admin.post("/remotes/token", request(&r, PASSWORD)).await;
    let first = got["token"].as_str().unwrap().to_string();
    // 원격에서 기한을 20초 뒤로 당긴다(수명 20초 — 10초 뒤에 교체할 때).
    let mut stored = r
        .env
        .cluster
        .get_by_name::<orbivisor_types::auth::ApiTokenSpec>("remote-test")
        .unwrap()
        .unwrap();
    stored.spec.expires_at = Some(now() + 20);
    r.env
        .cluster
        .update_spec(stored.id, None, stored.labels.clone(), &stored.spec)
        .await
        .unwrap();
    // 교체할 수 없는 보통 토큰의 원격도 둔다.
    let plain = r.env.admin().await.token.unwrap();
    for (name, token) in [("dr", &first), ("plain", &plain)] {
        let (status, body) = admin
            .post(
                "/remotes",
                json!({ "name": name, "url": r.server.url, "ca_fingerprint": r.env.ca_fingerprint(), "token": token }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let poller = RemotePoller::spawn(
        local.state.clone(),
        RemotePollerConfig {
            tick: Duration::from_millis(50),
            interval: Duration::from_millis(100),
            summary_interval: Duration::from_millis(100),
            backoff_max: Duration::from_millis(200),
            ..RemotePollerConfig::default()
        },
    );
    let get = |name: &str| {
        local
            .cluster
            .get_by_name::<RemoteSpec>(name)
            .unwrap()
            .unwrap()
    };
    let start = Instant::now();
    loop {
        let dr = get("dr");
        if dr.spec.token != first
            && dr
                .status
                .token
                .as_ref()
                .is_some_and(|t| t.rotated_at.is_some() && t.expires_at.is_some())
        {
            break;
        }
        assert!(start.elapsed() < WAIT * 3, "not rotated: {:?}", dr.status);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let dr = get("dr");
    let t = dr.status.token.clone().unwrap();
    assert!(t.rotatable && t.error.is_none(), "{t:?}");
    assert!(t.rotation_ends_at.is_some());
    assert!(dr.status.reachable);
    // 원격: 옛 토큰은 새 토큰을 가리킨다.
    let old = r
        .env
        .cluster
        .get_by_name::<orbivisor_types::auth::ApiTokenSpec>("remote-test")
        .unwrap()
        .unwrap();
    assert_eq!(
        old.spec.rotation.unwrap().rotated_to,
        token_id(&dr.spec.token)
    );
    // 새 토큰도 원격에 통한다.
    let new = common::Client {
        base: r.env.base.clone(),
        http: reqwest::Client::new(),
        token: Some(dr.spec.token.clone()),
    };
    assert_eq!(new.get("/auth/whoami").await.0, StatusCode::OK);
    // 보통 토큰: 기한은 적되(90일 — 아직 교체할 때가 아님) 오류 없음
    loop {
        let p = get("plain");
        if let Some(t) = &p.status.token {
            assert!(!t.rotatable && t.expires_at.is_some(), "{t:?}");
            break;
        }
        assert!(start.elapsed() < WAIT * 2, "plain token state missing");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // 감사(이 클러스터)
    let entries = audit_until(&local, |es| {
        es.iter().any(|e| e.action == "remote.token_rotated")
    })
    .await;
    assert!(!format!("{entries:?}").contains(dr.spec.token.rsplit('_').next().unwrap()));
    poller.shutdown().await;
}
