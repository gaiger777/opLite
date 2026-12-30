//! SAML 로그인 흐름(계획 193, 시험용 IdP): `start`의 요청과 상태 쿠키, `acs`의 확인(쿠키·서명·되풀이·영역), IdP에서 시작한 로그인,
//! 그룹 → 역할, IdP 세션의 끝, 영역 설정과 메타데이터, 감사, 섞인 버전. 응답 내용의 규칙은 `src/saml_tests.rs`가 본다.

mod common;

use common::Env;
use common::saml::{Hop, SamlIdp, audience, browser, post_acs, start, who, whoami};
use orbivisor_types::auth::UserSpec;
use reqwest::StatusCode;
use serde_json::json;

async fn setup() -> (Env, SamlIdp) {
    let env = Env::start().await;
    let idp = SamlIdp::new();
    idp.add_realm(&env, "corp").await;
    (env, idp)
}

fn assert_failed(hop: &Hop, code: &str) {
    assert_eq!(hop.status, StatusCode::SEE_OTHER, "{hop:?}");
    assert_eq!(hop.location, format!("/login?error={code}"));
    assert!(hop.pair("orbivisor_session").is_none(), "{hop:?}");
    assert_eq!(
        hop.pair("orbivisor_saml").as_deref(),
        Some("orbivisor_saml=")
    );
}

#[tokio::test]
async fn a_login_goes_through_the_identity_provider() {
    let (env, idp) = setup().await;
    let hop = Hop::of(browser().get(format!("{}/api/v1/auth/saml/corp/start", env.base))).await;
    assert!(
        hop.location
            .starts_with("https://idp.example/sso?SAMLRequest=")
    );
    // IdP가 다른 사이트에서 POST로 돌려보내므로 SameSite=None이어야 쿠키가 온다.
    assert!(
        hop.cookies[0]
            .ends_with("; Path=/api/v1/auth/saml; HttpOnly; SameSite=None; Secure; Max-Age=600"),
        "{hop:?}"
    );

    let (request, cookie) = start(&env.base, "corp").await;
    assert_eq!(
        request.acs,
        format!("{}/api/v1/auth/saml/corp/acs", env.base)
    );
    let user = who("Alice@Corp.Example", &["opl-viewers", "other"]);
    let response = idp.respond(Some(&request), &audience(&env, "corp"), &user);
    let hop = post_acs(&env.base, "corp", Some(&cookie), &response).await;
    // RelayState는 따르지 않는다.
    assert_eq!(
        (hop.status, hop.location.as_str()),
        (StatusCode::SEE_OTHER, "/"),
        "{hop:?}"
    );
    assert_eq!(
        hop.pair("orbivisor_saml").as_deref(),
        Some("orbivisor_saml=")
    );
    let session = hop.pair("orbivisor_session").unwrap();
    let (status, me) = whoami(&env, &session).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (&me["name"], &me["role"]),
        (&json!("alice@corp.example@corp"), &json!("viewer"))
    );
    let stored = env
        .cluster
        .get_by_name::<UserSpec>("alice@corp.example@corp")
        .unwrap()
        .unwrap();
    assert_eq!(
        stored.spec.subject.as_deref(),
        Some("https://idp.example/saml Alice@Corp.Example")
    );
    assert_eq!(stored.spec.external_groups, ["opl-viewers", "other"]);

    // 같은 응답은 한 번만
    assert_failed(
        &post_acs(&env.base, "corp", Some(&cookie), &response).await,
        "sso_failed",
    );

    // 그룹이 바뀌면 역할이 바뀌고 옛 세션이 끝난다. 맞는 그룹이 없으면 들어오지 못한다.
    let user = who("Alice@Corp.Example", &["opl-admins"]);
    let admin = idp.signed_in(&env, "corp", &user).await;
    assert_eq!(whoami(&env, &admin).await.1["role"], "admin");
    assert_eq!(whoami(&env, &session).await.0, StatusCode::UNAUTHORIZED);
    assert_failed(
        &idp.sign_in(&env, "corp", &who("bob", &["x"])).await,
        "no_role",
    );
    // 이름이 같은 다른 사람
    assert_failed(
        &idp.sign_in(&env, "corp", &who("ALICE@corp.example", &["opl-admins"]))
            .await,
        "sso_failed",
    );
    assert_failed(
        &idp.sign_in(&env, "corp", &who("a b", &["opl-admins"]))
            .await,
        "sso_failed",
    );

    // 감사: 성공은 사용자로, 실패는 코드로. 응답은 남기지 않는다.
    env.audit_written().await;
    let (_, entries) = env.admin().await.get("/audit?limit=1000").await;
    let text = entries.to_string();
    assert!(text.contains("POST /auth/saml/{realm}/acs"), "{text}");
    assert!(
        text.contains("realm=corp username=alice@corp.example"),
        "{text}"
    );
    assert!(text.contains("realm=corp error=no_role"), "{text}");
    assert!(!text.contains(&response[..40]) && !text.contains("SAMLResponse"));
}

#[tokio::test]
async fn responses_must_answer_this_browser() {
    let (env, idp) = setup().await;
    idp.add_realm(&env, "other").await;
    let user = who("alice", &["opl-admins"]);
    let ours = audience(&env, "corp");
    let (request, cookie) = start(&env.base, "corp").await;
    let response = idp.respond(Some(&request), &ours, &user);

    // 쿠키 없음(다른 브라우저), 다른 로그인의 쿠키, 다른 영역으로
    assert_failed(
        &post_acs(&env.base, "corp", None, &response).await,
        "sso_failed",
    );
    let (_, second) = start(&env.base, "corp").await;
    assert_failed(
        &post_acs(&env.base, "corp", Some(&second), &response).await,
        "sso_failed",
    );
    assert_failed(
        &post_acs(&env.base, "other", Some(&cookie), &response).await,
        "sso_failed",
    );
    // 다른 영역에 준 응답, 다른 IdP의 서명, 깨진 것
    let foreign = idp.respond(Some(&request), &audience(&env, "other"), &user);
    assert_failed(
        &post_acs(&env.base, "corp", Some(&cookie), &foreign).await,
        "sso_failed",
    );
    let forged = SamlIdp::new().respond(Some(&request), &ours, &user);
    assert_failed(
        &post_acs(&env.base, "corp", Some(&cookie), &forged).await,
        "sso_failed",
    );
    assert_failed(
        &post_acs(&env.base, "corp", Some(&cookie), "%%%").await,
        "sso_failed",
    );
    assert_eq!(
        env.cluster.get_by_name::<UserSpec>("alice@corp").unwrap(),
        None
    );

    // IdP에서 시작한 로그인: 응답은 버리고(쿠키가 있어도) 우리 쪽에서 다시 시작한다.
    let unsolicited = idp.respond(None, &ours, &user);
    let hop = post_acs(&env.base, "corp", Some(&cookie), &unsolicited).await;
    assert_eq!(
        (hop.status, hop.location.as_str()),
        (StatusCode::SEE_OTHER, "/api/v1/auth/saml/corp/start"),
        "{hop:?}"
    );
    assert!(hop.pair("orbivisor_session").is_none());
    // 다시 시작했는데도 어느 요청의 답인지 적지 않는 IdP면 끝없이 돌지 않고 실패한다.
    let restarted = hop.pair("orbivisor_saml_restarted").unwrap();
    let both = format!("{cookie}; {restarted}");
    let hop = post_acs(&env.base, "corp", Some(&both), &unsolicited).await;
    assert_failed(&hop, "sso_failed");
    assert_eq!(
        hop.pair("orbivisor_saml_restarted").as_deref(),
        Some("orbivisor_saml_restarted=")
    );

    // 앞의 실패들은 요청을 쓰지 않았다: 맞는 것은 통한다.
    let hop = post_acs(&env.base, "corp", Some(&cookie), &response).await;
    assert_eq!(hop.location, "/", "{hop:?}");
}

#[tokio::test]
async fn a_session_ends_with_the_one_at_the_identity_provider() {
    let (env, idp) = setup().await;
    let max_age = |hop: &Hop| -> u64 {
        let cookie = hop
            .cookies
            .iter()
            .find(|c| c.starts_with("orbivisor_session="))
            .unwrap();
        let age = cookie.split("; Max-Age=").nth(1).unwrap();
        age.split(';').next().unwrap().parse().unwrap()
    };
    let mut user = who("alice", &["opl-viewers"]);
    assert_eq!(max_age(&idp.sign_in(&env, "corp", &user).await), 12 * 3600);
    user.session_secs = Some(600);
    let short = max_age(&idp.sign_in(&env, "corp", &user).await);
    assert!((590..=600).contains(&short), "{short}");
    // 더 길어도 우리 한도까지다.
    user.session_secs = Some(48 * 3600);
    assert_eq!(max_age(&idp.sign_in(&env, "corp", &user).await), 12 * 3600);
}

#[tokio::test]
async fn realms_are_checked_and_show_what_to_register() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let idp = SamlIdp::new();

    env.without_feature("saml-scim").await;
    let (status, body) = admin.post("/realms", idp.realm("corp")).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("cluster_upgrading"))
    );
    env.with_feature("saml-scim").await;

    let created = idp.add_realm(&env, "corp").await;
    let backend = &created["backend"];
    assert_eq!(backend["kind"], "saml");
    assert_eq!(backend["idp_entity_id"], "https://idp.example/saml");
    assert_eq!(backend["sso_url"], "https://idp.example/sso");
    assert_eq!(backend["groups_attribute"], "groups");
    assert_eq!(backend["certificates"].as_array().unwrap().len(), 1);
    assert!(backend["certificates_expire_at"][0].as_i64().unwrap() > 0);
    assert_eq!(backend["effective_sp_entity_id"], audience(&env, "corp"));
    assert_eq!(created["scim_enabled"], false);
    assert!(
        !created.to_string().contains("EntityDescriptor"),
        "메타데이터는 저장하지 않는다"
    );

    // 우리 쪽 메타데이터는 로그인 없이, SAML이 아닌 영역은 없는 영역과 같게
    let (status, xml) = env.anonymous().get("/auth/saml/corp/metadata").await;
    assert_eq!(status, StatusCode::OK);
    let xml = xml.as_str().unwrap();
    assert!(
        xml.contains(&audience(&env, "corp"))
            && xml.contains(&format!("{}/api/v1/auth/saml/corp/acs", env.base)),
        "{xml}"
    );
    let ldap = json!({ "name": "ad", "backend": { "kind": "ldap", "url": "ldaps://dc", "base_dn": "dc=x" } });
    assert_eq!(admin.post("/realms", ldap).await.0, StatusCode::CREATED);
    for name in ["ad", "none"] {
        assert_eq!(
            env.anonymous()
                .get(&format!("/auth/saml/{name}/metadata"))
                .await
                .0,
            StatusCode::NOT_FOUND
        );
        let hop =
            Hop::of(browser().get(format!("{}/api/v1/auth/saml/{name}/start", env.base))).await;
        assert_eq!(hop.location, "/login?error=sso_failed");
    }
    let (_, realms) = env.anonymous().get("/auth/realms").await;
    assert!(
        realms
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["name"] == "corp" && r["kind"] == "saml")
    );

    // 비밀번호로는 들어올 수 없다.
    let login = json!({ "username": "alice", "password": "x", "realm": "corp" });
    assert!(
        env.anonymous()
            .post("/auth/login", login)
            .await
            .0
            .is_client_error()
    );

    // 시험은 인증서를 본다.
    let (status, test) = admin.post("/realms/corp/actions/test", json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (&test["steps"][0]["name"], &test["steps"][0]["ok"]),
        (&json!("certificates"), &json!(true)),
        "{test}"
    );

    // 바꾸기: 정한 칸이 메타데이터를 이긴다. 나쁜 값은 400
    let second = SamlIdp::new();
    let mut body = idp.realm("corp");
    body["backend"]["certificates"] = json!([idp.pem, second.pem]);
    body["backend"]["sp_entity_id"] = json!(" https://orbivisor.example ");
    let (status, updated) = admin.put("/realms/corp", body.clone(), None).await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(
        updated["backend"]["certificates"].as_array().unwrap().len(),
        2
    );
    assert_eq!(
        updated["backend"]["effective_sp_entity_id"],
        "https://orbivisor.example"
    );
    for (field, bad) in [
        ("certificates", json!(["nope"])),
        (
            "certificates",
            json!([idp.pem, idp.pem, idp.pem, idp.pem, idp.pem]),
        ),
        ("sso_url", json!("http://idp.example/sso")),
        ("groups_attribute", json!(" ")),
        ("metadata_xml", json!("<a/>")),
        ("unknown", json!(1)),
    ] {
        let mut body = body.clone();
        body["backend"][field] = bad;
        let (status, e) = admin.put("/realms/corp", body, None).await;
        assert!(status.is_client_error(), "{field}: {e}");
    }
    // 두 인증서 어느 쪽 서명이든 받는다(바꾸는 동안).
    let user = who("alice", &["opl-viewers"]);
    for idp in [&idp, &second] {
        let (request, cookie) = start(&env.base, "corp").await;
        let response = idp.respond(Some(&request), "https://orbivisor.example", &user);
        assert_eq!(
            post_acs(&env.base, "corp", Some(&cookie), &response)
                .await
                .location,
            "/"
        );
    }
}

/// 동의해야 하는 로그인 경고문(계획 127)은 SAML도, IdP에서 시작한 것도 지난다.
#[tokio::test]
async fn the_login_notice_must_be_acknowledged() {
    let (env, _idp) = setup().await;
    let (status, body) = env
        .admin()
        .await
        .patch(
            "/settings",
            json!({ "login_notice": { "text": "t", "require_ack": true } }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let at = |q: &str| browser().get(format!("{}/api/v1/auth/saml/corp/start{q}", env.base));
    assert_eq!(
        Hop::of(at("")).await.location,
        "/login?error=notice_not_acknowledged"
    );
    assert!(
        Hop::of(at("?ack=1"))
            .await
            .location
            .starts_with("https://idp.example/")
    );
}
