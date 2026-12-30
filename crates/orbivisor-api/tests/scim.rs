//! SCIM 프로비저닝(계획 193): 토큰, Entra·Okta가 보내는 순서대로의 사용자와 그룹, 끄면 끊기는 세션·API 토큰·권한, 그룹에서 나오는
//! 역할, 로그인과의 만남(이어받기, 프로비저닝되지 않은 사람), 역할 매핑과 그룹 이름 바꾸기, 정리 작업이 아무는 것.

mod common;

use common::saml::{SamlIdp, who, whoami};
use common::{Client, Env};
use orbivisor_api::{ClusterJanitor, ClusterJanitorConfig};
use orbivisor_types::auth::{Role, ScimGroupSpec, User, UserSpec};
use orbivisor_types::realm::RealmSpec;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

/// IdP의 SCIM 손님
struct Scim {
    base: String,
    token: String,
    http: reqwest::Client,
}

impl Scim {
    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut req = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(&self.token);
        if let Some(body) = body {
            req = req
                .header("content-type", "application/scim+json")
                .body(body.to_string());
        }
        let resp = req.send().await.unwrap();
        let status = resp.status();
        let text = resp.text().await.unwrap();
        let body = serde_json::from_str(&text).unwrap_or(Value::Null);
        (status, body)
    }

    async fn get(&self, path: &str) -> Value {
        let (status, body) = self.call(Method::GET, path, None).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        body
    }

    async fn post(&self, path: &str, body: Value) -> Value {
        let (status, body) = self.call(Method::POST, path, Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{path}: {body}");
        body
    }

    async fn patch(&self, path: &str, ops: Value) {
        let body = json!({ "schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"], "Operations": ops });
        let (status, body) = self.call(Method::PATCH, path, Some(body)).await;
        assert!(status.is_success(), "{path}: {status} {body}");
    }

    async fn user(&self, name: &str) -> String {
        let user = self
            .post("/Users", json!({ "userName": name, "active": true }))
            .await;
        user["id"].as_str().unwrap().to_string()
    }

    async fn group(&self, name: &str, members: &[&str]) -> String {
        let members: Vec<_> = members.iter().map(|m| json!({ "value": m })).collect();
        let group = self
            .post(
                "/Groups",
                json!({ "displayName": name, "members": members }),
            )
            .await;
        group["id"].as_str().unwrap().to_string()
    }
}

async fn token(admin: &Client, realm: &str) -> Value {
    let (status, body) = admin
        .post(&format!("/realms/{realm}/scim-tokens"), json!({}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body
}

/// SCIM을 켠 SAML 영역 `corp`
async fn setup() -> (Env, SamlIdp, Scim) {
    let env = Env::start().await;
    let idp = SamlIdp::new();
    idp.add_realm(&env, "corp").await;
    let created = token(&env.admin().await, "corp").await;
    let scim = scim(&env, "corp", created["secret"].as_str().unwrap());
    (env, idp, scim)
}

fn scim(env: &Env, realm: &str, token: &str) -> Scim {
    Scim {
        base: format!("{}/api/v1/scim/v2/{realm}", env.base),
        token: token.into(),
        http: reqwest::Client::new(),
    }
}

fn stored(env: &Env, name: &str) -> User {
    env.cluster.get_by_name::<UserSpec>(name).unwrap().unwrap()
}

#[tokio::test]
async fn tokens_open_only_the_scim_paths_of_their_realm() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let idp = SamlIdp::new();
    idp.add_realm(&env, "corp").await;
    idp.add_realm(&env, "other").await;
    let ldap = json!({ "name": "ad", "backend": { "kind": "ldap", "url": "ldaps://dc", "base_dn": "dc=x" } });
    assert_eq!(admin.post("/realms", ldap).await.0, StatusCode::CREATED);
    let new = |realm: &str| format!("/realms/{realm}/scim-tokens");
    assert_eq!(
        admin.post(&new("ad"), json!({})).await.0,
        StatusCode::BAD_REQUEST
    );
    let (status, e) = admin
        .post(&new("corp"), json!({ "expires_at": 4_000_000_000u64 }))
        .await;
    assert_eq!(
        (status, &e["code"]),
        (StatusCode::BAD_REQUEST, &json!("token_expiry_too_long"))
    );
    env.without_feature("saml-scim").await;
    assert_eq!(
        admin.post(&new("corp"), json!({})).await.1["code"],
        "cluster_upgrading"
    );
    env.with_feature("saml-scim").await;

    let first = token(&admin, "corp").await;
    let secret = first["secret"].as_str().unwrap().to_string();
    let corp = scim(&env, "corp", &secret);
    corp.get("/ServiceProviderConfig").await;
    assert_eq!(corp.get("/ResourceTypes").await["totalResults"], 2);
    assert_eq!(corp.get("/Schemas").await["Resources"][0]["name"], "User");
    assert_eq!(
        corp.call(Method::POST, "/Bulk", Some(json!({}))).await.0,
        StatusCode::NOT_IMPLEMENTED
    );

    // 다른 영역, 없는 영역, 변조, 없는 토큰, 사용자의 API 토큰은 모두 같은 401이다.
    let (_, api) = admin.post("/tokens", json!({ "name": "t" })).await;
    let api = api["secret"].as_str().unwrap().to_string();
    let mut wrong = secret.clone();
    wrong.pop();
    wrong.push(if secret.ends_with('0') { '1' } else { '0' });
    let mut seen = Vec::new();
    for (realm, token) in [
        ("other", &secret),
        ("none", &secret),
        ("corp", &wrong),
        ("corp", &String::new()),
        ("corp", &api),
    ] {
        let (status, body) = scim(&env, realm, token)
            .call(Method::GET, "/Users", None)
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{realm}");
        assert_eq!(
            body["schemas"][0],
            "urn:ietf:params:scim:api:messages:2.0:Error"
        );
        assert_eq!(body["status"], "401");
        seen.push(body);
    }
    assert!(seen.windows(2).all(|w| w[0] == w[1]), "{seen:?}");
    // 관리자의 세션도 SCIM 경로를 열지 못하고, SCIM 토큰은 다른 API를 열지 못한다.
    assert_eq!(
        admin.get("/scim/v2/corp/Users").await.0,
        StatusCode::UNAUTHORIZED
    );
    let mut other_api = env.anonymous();
    other_api.token = Some(secret.clone());
    for path in ["/auth/whoami", "/users", "/realms/corp/scim"] {
        assert_eq!(
            other_api.get(path).await.0,
            StatusCode::UNAUTHORIZED,
            "{path}"
        );
    }

    // 상태: 비밀은 어디에도 없다.
    let (_, view) = admin.get("/realms/corp/scim").await;
    assert_eq!(
        (&view["enabled"], &view["path"]),
        (&json!(true), &json!("/api/v1/scim/v2/corp"))
    );
    assert_eq!(view["tokens"][0]["id"], first["token"]["id"]);
    let realm = env
        .cluster
        .get_by_name::<RealmSpec>("corp")
        .unwrap()
        .unwrap();
    let hidden = secret.rsplit('_').next().unwrap();
    assert!(!serde_json::to_string(&realm).unwrap().contains(hidden));
    let hash = &realm.spec.scim.as_ref().unwrap().tokens[0].secret_hash;
    for path in ["/realms/corp/scim", "/realms/corp", "/realms"] {
        let text = admin.get(path).await.1.to_string();
        assert!(
            !text.contains(hidden) && !text.contains(hash),
            "{path}: {text}"
        );
    }

    // 둘까지 겹쳐 두고 바꾼다. 영역을 고쳐도 토큰은 남는다.
    let second = token(&admin, "corp").await;
    assert_eq!(
        admin.post(&new("corp"), json!({})).await.1["code"],
        "too_many_scim_tokens"
    );
    assert_eq!(
        admin.put("/realms/corp", idp.realm("corp"), None).await.0,
        StatusCode::OK
    );
    let delete = |t: &Value| {
        format!(
            "/realms/corp/scim-tokens/{}",
            t["token"]["id"].as_str().unwrap()
        )
    };
    assert_eq!(
        admin.delete(&delete(&first)).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        corp.call(Method::GET, "/Users", None).await.0,
        StatusCode::UNAUTHORIZED
    );
    scim(&env, "corp", second["secret"].as_str().unwrap())
        .get("/Users")
        .await;
    assert_eq!(admin.delete(&delete(&first)).await.0, StatusCode::NOT_FOUND);
    // 마지막을 지우면 꺼진다.
    assert_eq!(
        admin.delete(&delete(&second)).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(admin.get("/realms/corp/scim").await.1["enabled"], false);
    assert_eq!(admin.get("/realms/corp").await.1["scim_enabled"], false);
}

#[tokio::test]
async fn expired_tokens_and_missing_local_admins() {
    let (env, _idp, scim) = setup().await;
    let admin = env.admin().await;
    let mut realm = env
        .cluster
        .get_by_name::<RealmSpec>("corp")
        .unwrap()
        .unwrap();
    realm.spec.scim.as_mut().unwrap().tokens[0].expires_at = 1;
    env.cluster
        .update_spec(realm.id, None, Default::default(), &realm.spec)
        .await
        .unwrap();
    assert_eq!(
        scim.call(Method::GET, "/Users", None).await.0,
        StatusCode::UNAUTHORIZED
    );

    // 로컬 관리자가 없으면(관리자가 모두 IdP의 사용자면) 켜지 않는다: IdP가 모두를 끌 수 있다.
    let mut me = stored(&env, "admin");
    me.spec.realm = Some("corp".into());
    env.cluster
        .update_spec(me.id, None, Default::default(), &me.spec)
        .await
        .unwrap();
    let (status, e) = admin.post("/realms/corp/scim-tokens", json!({})).await;
    assert_eq!(
        (status, &e["code"]),
        (StatusCode::CONFLICT, &json!("local_admin_required")),
        "{e}"
    );
}

/// Entra ID의 순서: 찾기 → 넣기 → 그룹 → 멤버 → 끄기 → 켜기 → 지우기
#[tokio::test]
async fn turning_a_user_off_reaches_sessions_tokens_and_permissions() {
    let (env, idp, scim) = setup().await;
    let found = scim
        .get("/Users?filter=userName%20eq%20%22Alice%40corp.example%22")
        .await;
    assert_eq!(
        (&found["totalResults"], &found["Resources"]),
        (&json!(0), &json!([]))
    );
    let user = scim
        .post(
            "/Users",
            json!({
                "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User", "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User"],
                "externalId": "0a21f0f2", "userName": "Alice@corp.example", "active": true,
                "displayName": "Alice Kim", "name": { "formatted": "x", "familyName": "Kim", "givenName": "Alice" },
                "emails": [{ "primary": true, "type": "work", "value": "alice@corp.example" }],
                "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User": { "department": "ops" }
            }),
        )
        .await;
    let id = user["id"].as_str().unwrap().to_string();
    let path = format!("/Users/{id}");
    assert_eq!(user["userName"], "alice@corp.example");
    assert_eq!(
        user["name"],
        json!({ "givenName": "Alice", "familyName": "Kim" })
    );
    assert_eq!(user["meta"]["location"], format!("{}{path}", scim.base));
    assert_eq!(scim.get(&path).await, user);
    let (status, e) = scim
        .call(
            Method::POST,
            "/Users",
            Some(json!({ "userName": "ALICE@corp.example" })),
        )
        .await;
    assert_eq!(
        (status, &e["scimType"]),
        (StatusCode::CONFLICT, &json!("uniqueness"))
    );

    // 그룹에 들기 전에는 역할이 없다. 멤버가 되면 그 요청에서 역할이 생긴다.
    let name = "alice@corp.example@corp";
    assert_eq!(stored(&env, name).spec.role, Role::None);
    let admins = scim.group("opl-admins", &[]).await;
    scim.patch(
        &format!("/Groups/{admins}"),
        json!([{ "op": "Add", "path": "members", "value": [{ "$ref": null, "value": id }] }]),
    )
    .await;
    assert_eq!(stored(&env, name).spec.role, Role::Admin);
    assert_eq!(
        scim.get(&path).await["groups"],
        json!([{ "value": admins, "display": "opl-admins" }])
    );

    // 로그인 때 온 그룹은 보지 않는다.
    let me = who("Alice@corp.example", &["opl-viewers"]);
    let session = idp.signed_in(&env, "corp", &me).await;
    assert_eq!(whoami(&env, &session).await.1["role"], "admin");
    let http = reqwest::Client::new();
    let created: Value = http
        .post(format!("{}/api/v1/tokens", env.base))
        .header("cookie", &session)
        .json(&json!({ "name": "alice" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mut api = env.anonymous();
    api.token = Some(created["secret"].as_str().unwrap().into());
    assert_eq!(api.get("/users").await.0, StatusCode::OK);

    // 끄기: 답을 받은 때에 이미 세션도 API 토큰도 쓸 수 없고 권한 색인에도 없다.
    scim.patch(
        &path,
        json!([{ "op": "Replace", "path": "active", "value": "False" }]),
    )
    .await;
    assert_eq!(whoami(&env, &session).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(api.get("/users").await.0, StatusCode::UNAUTHORIZED);
    let users = env.admin().await.get("/users").await.1;
    let shown = users["items"].as_array().unwrap().iter();
    let off: Vec<_> = shown.filter(|u| u["disabled"] == true).collect();
    assert_eq!((off.len(), &off[0]["id"]), (1, &json!(id)));
    let known = env
        .state
        .authz
        .with_snapshot(|s| s.users.contains_key(&id.parse().unwrap()))
        .unwrap();
    assert!(!known, "a disabled user must not have permissions");
    let hop = idp.sign_in(&env, "corp", &me).await;
    assert_eq!(hop.location, "/login?error=not_provisioned");
    // `active`가 없는 PUT은 켜지 않는다.
    let (status, body) = scim
        .call(
            Method::PUT,
            &path,
            Some(json!({ "userName": "alice@corp.example", "displayName": "A" })),
        )
        .await;
    assert_eq!(
        (status, &body["active"], &body["displayName"]),
        (StatusCode::OK, &json!(false), &json!("A"))
    );
    assert_eq!(body["emails"], Value::Null);

    // 다시 켜면 API 토큰은 그대로, 옛 세션은 끝난 채다.
    scim.patch(
        &path,
        json!([{ "op": "Replace", "path": "active", "value": "True" }]),
    )
    .await;
    assert_eq!(api.get("/users").await.0, StatusCode::OK);
    assert_eq!(whoami(&env, &session).await.0, StatusCode::UNAUTHORIZED);

    // 그룹에서 빼면 그 요청에서 역할을 잃는다.
    let session = idp.signed_in(&env, "corp", &me).await;
    scim.patch(
        &format!("/Groups/{admins}"),
        json!([{ "op": "Remove", "path": format!("members[value eq \"{id}\"]") }]),
    )
    .await;
    assert_eq!(stored(&env, name).spec.role, Role::None);
    assert_eq!(whoami(&env, &session).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(api.get("/users").await.0, StatusCode::FORBIDDEN);

    // 지우면 토큰까지 없다.
    assert_eq!(
        scim.call(Method::DELETE, &path, None).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(api.get("/users").await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(
        scim.call(Method::GET, &path, None).await.0,
        StatusCode::NOT_FOUND
    );
    let tokens = env.admin().await.get("/tokens").await.1["items"].to_string();
    assert!(
        tokens.contains("admin-") && !tokens.contains(&id),
        "{tokens}"
    );

    // 감사: 누가(영역의 SCIM) 무엇을 했는지
    env.audit_written().await;
    let text = env
        .admin()
        .await
        .get("/audit?limit=1000")
        .await
        .1
        .to_string();
    for part in [
        "scim:corp",
        "created alice@corp.example@corp",
        "\\\"opl-admins\\\" +1 members",
        "alice@corp.example@corp turned off",
        "alice@corp.example@corp turned on",
        "error=not_provisioned: alice@corp.example@corp is turned off",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
}

/// 켜기 전에 로그인하던 사용자: 쓰던 세션은 두고, 새로 들어오려면 IdP가 넣어야 한다. 넣으면 같은 사용자로 이어진다.
#[tokio::test]
async fn existing_users_are_adopted() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let idp = SamlIdp::new();
    idp.add_realm(&env, "corp").await;
    let me = who("alice", &["opl-viewers"]);
    let session = idp.signed_in(&env, "corp", &me).await;
    let before = stored(&env, "alice@corp");
    let created = token(&admin, "corp").await;
    let scim = scim(&env, "corp", created["secret"].as_str().unwrap());

    assert_eq!(whoami(&env, &session).await.0, StatusCode::OK);
    assert_eq!(
        idp.sign_in(&env, "corp", &me).await.location,
        "/login?error=not_provisioned"
    );
    assert_eq!(
        idp.sign_in(&env, "corp", &who("bob", &["opl-admins"]))
            .await
            .location,
        "/login?error=not_provisioned"
    );
    assert!(
        env.cluster
            .get_by_name::<UserSpec>("bob@corp")
            .unwrap()
            .is_none()
    );
    let (_, view) = admin.get("/realms/corp/scim").await;
    assert_eq!(
        (&view["users"], &view["unprovisioned"]),
        (&json!(0), &json!(["alice@corp"]))
    );
    // SCIM은 넣지 않은 사용자를 보지 못한다(찾아 없으면 IdP가 넣는다).
    assert_eq!(scim.get("/Users").await["totalResults"], 0);
    assert_eq!(
        scim.call(Method::GET, &format!("/Users/{}", before.id), None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );

    let id = scim.user("alice").await;
    assert_eq!(id, before.id.to_string());
    scim.group("opl-viewers", &[&id]).await;
    let after = stored(&env, "alice@corp");
    assert_eq!(
        (after.spec.role, after.spec.subject.clone()),
        (Role::Viewer, before.spec.subject)
    );
    idp.signed_in(&env, "corp", &me).await;
    // 묶인 사용자와 다른 사람은 이름이 같아도 들어오지 못한다.
    assert_eq!(
        idp.sign_in(&env, "corp", &who("ALICE", &[])).await.location,
        "/login?error=sso_failed"
    );

    // SCIM을 꺼도 IdP가 끈 사용자는 살아나지 않는다. 켜진 사용자는 다시 로그인 때의 그룹을 따른다.
    let bob = scim.user("bob").await;
    scim.patch(
        &format!("/Users/{bob}"),
        json!([{ "op": "replace", "value": { "active": false } }]),
    )
    .await;
    let token = created["token"]["id"].as_str().unwrap();
    assert_eq!(
        admin
            .delete(&format!("/realms/corp/scim-tokens/{token}"))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        idp.sign_in(&env, "corp", &who("bob", &["opl-admins"]))
            .await
            .location,
        "/login?error=not_provisioned"
    );
    idp.signed_in(&env, "corp", &who("alice", &["opl-admins"]))
        .await;
    assert_eq!(stored(&env, "alice@corp").spec.role, Role::Admin);
}

#[tokio::test]
async fn groups_give_roles_and_keep_unique_names() {
    let (env, idp, scim) = setup().await;
    let admin = env.admin().await;
    let (a, b) = (scim.user("alice").await, scim.user("bob").await);
    let role = |name: &str| stored(&env, name).spec.role;
    let admins = scim.group("opl-admins", &[&a, &b]).await;
    let group = format!("/Groups/{admins}");
    assert_eq!(
        (role("alice@corp"), role("bob@corp")),
        (Role::Admin, Role::Admin)
    );

    // 매핑된 이름을 다른 그룹이 가져가지 못한다(만들기도 이름 바꾸기도).
    let conflict = |r: (StatusCode, Value)| {
        assert_eq!(
            (r.0, &r.1["scimType"]),
            (StatusCode::CONFLICT, &json!("uniqueness")),
            "{}",
            r.1
        )
    };
    conflict(
        scim.call(
            Method::POST,
            "/Groups",
            Some(json!({ "displayName": " OPL-Admins" })),
        )
        .await,
    );
    let dev = scim.group("dev", &[&b]).await;
    let rename = |to: &str| {
        Some(json!({ "Operations": [{ "op": "replace", "value": { "displayName": to } }] }))
    };
    conflict(
        scim.call(
            Method::PATCH,
            &format!("/Groups/{dev}"),
            rename("opl-admins"),
        )
        .await,
    );

    // 이름을 바꾸면 매핑에서 벗어나고, 역할 매핑을 고치면 로그인을 기다리지 않고 따라온다.
    assert_eq!(
        scim.call(Method::PATCH, &group, rename("platform")).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(role("alice@corp"), Role::None);
    let mut body = idp.realm("corp");
    body["roles"]["groups"] =
        json!([{ "group": "Platform", "role": "operator" }, { "group": "dev", "role": "viewer" }]);
    assert_eq!(
        admin.put("/realms/corp", body, None).await.0,
        StatusCode::OK
    );
    assert_eq!(
        (role("alice@corp"), role("bob@corp")),
        (Role::Operator, Role::Operator)
    );
    let (_, view) = admin.get("/realms/corp/scim").await;
    let shown = view["groups"].as_array().unwrap();
    assert_eq!(shown.len(), 2);
    let platform = shown
        .iter()
        .find(|g| g["display_name"] == "platform")
        .unwrap();
    assert_eq!(
        (&platform["members"], &platform["role"]),
        (&json!(2), &json!("operator"))
    );

    // 멤버 통째로 바꾸기, 없는 사용자는 거절하고 아무것도 바꾸지 않는다.
    let bad = json!({ "displayName": "platform", "members": [{ "value": uuid::Uuid::now_v7() }] });
    assert_eq!(
        scim.call(Method::PUT, &group, Some(bad)).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(role("alice@corp"), Role::Operator);
    let one = json!({ "displayName": "platform", "members": [{ "value": a }] });
    let (status, shown) = scim.call(Method::PUT, &group, Some(one)).await;
    assert_eq!(
        (status, shown["members"].as_array().unwrap().len()),
        (StatusCode::OK, 1)
    );
    assert_eq!(
        (role("alice@corp"), role("bob@corp")),
        (Role::Operator, Role::Viewer)
    );

    // 찾기와 쪽 나누기
    assert_eq!(
        scim.get("/Groups?excludedAttributes=members&filter=displayName%20eq%20%22DEV%22")
            .await["Resources"][0]["members"],
        Value::Null
    );
    let members = scim
        .get(&format!("/Groups?filter=members%20eq%20%22{a}%22"))
        .await;
    assert_eq!(
        (
            &members["totalResults"],
            &members["Resources"][0]["displayName"]
        ),
        (&json!(1), &json!("platform"))
    );
    let page = scim.get("/Users?startIndex=2&count=1").await;
    assert_eq!(
        (
            &page["totalResults"],
            &page["itemsPerPage"],
            &page["Resources"][0]["userName"]
        ),
        (&json!(2), &json!(1), &json!("bob"))
    );
    assert_eq!(scim.get("/Users?count=0").await["Resources"], json!([]));
    assert_eq!(
        scim.call(Method::GET, "/Users?filter=title%20eq%20%22x%22", None)
            .await
            .1["scimType"],
        "invalidFilter"
    );

    // 지우면 멤버의 역할도 사라진다.
    assert_eq!(
        scim.call(Method::DELETE, &group, None).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(role("alice@corp"), Role::None);
    assert!(
        stored(&env, "alice@corp")
            .spec
            .scim
            .unwrap()
            .groups
            .is_empty()
    );
}

/// 다른 영역과 로컬 사용자는 이 토큰에 없는 것과 같다.
#[tokio::test]
async fn other_users_are_out_of_reach() {
    let (env, idp, scim) = setup().await;
    idp.add_realm(&env, "other").await;
    idp.signed_in(&env, "other", &who("carol", &["opl-admins"]))
        .await;
    let group = scim.group("ops", &[]).await;
    for name in ["admin", "carol@other"] {
        let id = stored(&env, name).id;
        for method in [Method::GET, Method::DELETE] {
            assert_eq!(
                scim.call(method, &format!("/Users/{id}"), None).await.0,
                StatusCode::NOT_FOUND,
                "{name}"
            );
        }
        let off = json!({ "Operations": [{ "op": "replace", "path": "active", "value": false }] });
        assert_eq!(
            scim.call(Method::PATCH, &format!("/Users/{id}"), Some(off))
                .await
                .0,
            StatusCode::NOT_FOUND
        );
        let add = json!({ "Operations": [{ "op": "add", "path": "members", "value": [{ "value": id }] }] });
        assert_eq!(
            scim.call(Method::PATCH, &format!("/Groups/{group}"), Some(add))
                .await
                .0,
            StatusCode::BAD_REQUEST
        );
        assert!(stored(&env, name).spec.active());
    }
    for name in ["admin@other", "a b", "", "x@y@z"] {
        let (status, e) = scim
            .call(Method::POST, "/Users", Some(json!({ "userName": name })))
            .await;
        // `admin@other`는 이 영역의 이름 `admin@other@corp`가 될 뿐이다.
        if name == "admin@other" {
            assert_eq!(status, StatusCode::CREATED);
            assert!(
                env.cluster
                    .get_by_name::<UserSpec>("admin@other@corp")
                    .unwrap()
                    .is_some()
            );
        } else {
            assert_eq!(
                (status, &e["scimType"]),
                (StatusCode::BAD_REQUEST, &json!("invalidValue")),
                "{name}: {e}"
            );
        }
    }
    // 영역을 지우면 정리 작업이 그룹을 지운다.
    assert_eq!(
        env.admin().await.delete("/realms/corp").await.0,
        StatusCode::NO_CONTENT
    );
    let _janitor = ClusterJanitor::spawn(env.state.clone(), ClusterJanitorConfig::default());
    let start = std::time::Instant::now();
    while !env.cluster.list::<ScimGroupSpec>().unwrap().1.is_empty() {
        assert!(
            start.elapsed() < common::WAIT,
            "groups of a deleted realm are left"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// SCIM을 켠 뒤에도 IdP가 끌 수 없는 관리자가 하나는 남는다. SCIM이 정한 역할은 여기서 바꾸지 못한다.
#[tokio::test]
async fn the_last_local_admin_and_scim_roles_are_kept() {
    let (env, idp, scim) = setup().await;
    let admin = env.admin().await;
    let alice = scim.user("alice").await;
    scim.group("opl-admins", &[&alice]).await;
    let session = idp.signed_in(&env, "corp", &who("alice", &[])).await;
    let created: Value = reqwest::Client::new()
        .post(format!("{}/api/v1/tokens", env.base))
        .header("cookie", &session)
        .json(&json!({ "name": "alice" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mut from_idp = env.anonymous();
    from_idp.token = Some(created["secret"].as_str().unwrap().into());

    let viewer = json!({ "role": "viewer" });
    let refused = |(status, e): (StatusCode, Value), code: &str| {
        assert_eq!(
            (status, &e["code"]),
            (StatusCode::CONFLICT, &json!(code)),
            "{e}"
        );
    };
    refused(
        from_idp.put("/users/admin", viewer.clone(), None).await,
        "local_admin_required",
    );
    refused(
        from_idp.delete("/users/admin").await,
        "local_admin_required",
    );
    // 정리 작업이 되돌릴 역할이다.
    refused(
        admin.put("/users/alice@corp", viewer.clone(), None).await,
        "role_from_scim",
    );
    let same = json!({ "role": "admin" });
    assert_eq!(
        admin.put("/users/alice@corp", same, None).await.0,
        StatusCode::OK
    );

    // 다른 로컬 관리자가 있으면 된다.
    let second = json!({ "name": "root2", "password": "password-1", "role": "admin" });
    assert_eq!(admin.post("/users", second).await.0, StatusCode::CREATED);
    assert_eq!(
        from_idp.delete("/users/root2").await.0,
        StatusCode::NO_CONTENT
    );

    // IdP가 끈 관리자는 남은 관리자로 세지 않는다. SCIM을 꺼도 그렇다.
    scim.patch(
        &format!("/Users/{alice}"),
        json!([{ "op": "replace", "path": "active", "value": false }]),
    )
    .await;
    let (_, view) = admin.get("/realms/corp/scim").await;
    let id = view["tokens"][0]["id"].as_str().unwrap();
    let path = format!("/realms/corp/scim-tokens/{id}");
    assert_eq!(admin.delete(&path).await.0, StatusCode::NO_CONTENT);
    refused(
        admin.put("/users/admin", viewer.clone(), None).await,
        "last_admin",
    );
    // SCIM이 꺼졌으면 역할은 여기서 정한다.
    assert_eq!(
        admin.put("/users/alice@corp", viewer, None).await.0,
        StatusCode::OK
    );
}

/// 퇴사한 사람의 이름을 새 사람이 다시 쓰면(IdP의 id가 다르다) 앞사람의 계정을 켜 주지 않는다.
#[tokio::test]
async fn a_reused_name_does_not_get_the_old_account() {
    let (env, _idp, scim) = setup().await;
    let user = scim
        .post(
            "/Users",
            json!({ "userName": "alice", "externalId": "a1", "active": true }),
        )
        .await;
    let path = format!("/Users/{}", user["id"].as_str().unwrap());
    // 켜져 있는 동안 IdP가 id를 바꾸는 것은 같은 사람이다(속성 매핑을 바꿨다).
    scim.patch(
        &path,
        json!([{ "op": "replace", "path": "externalId", "value": "a2" }]),
    )
    .await;
    let turn = |on: bool| json!([{ "op": "replace", "path": "active", "value": on }]);
    scim.patch(&path, turn(false)).await;
    let ops = json!([
        { "op": "replace", "path": "externalId", "value": "b1" },
        { "op": "replace", "path": "active", "value": true },
    ]);
    let body =
        json!({ "schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"], "Operations": ops });
    let put = json!({ "userName": "alice", "externalId": "b1", "active": true });
    let nameless = json!({ "userName": "alice", "active": true });
    // id 없이 꺼진 채로 두면 앞의 id가 남아 다음 요청도 막힌다.
    let off = json!({ "userName": "alice", "active": false });
    let (status, shown) = scim.call(Method::PUT, &path, Some(off)).await;
    assert_eq!(
        (status, &shown["externalId"]),
        (StatusCode::OK, &json!("a2"))
    );
    for (method, body) in [
        (Method::PATCH, body),
        (Method::PUT, put),
        (Method::PUT, nameless),
    ] {
        let (status, e) = scim.call(method, &path, Some(body)).await;
        assert_eq!(
            (status, &e["scimType"]),
            (StatusCode::CONFLICT, &json!("uniqueness")),
            "{e}"
        );
    }
    assert!(!stored(&env, "alice@corp").spec.active());
    // 같은 사람이면 켜진다.
    scim.patch(&path, turn(true)).await;
    assert!(stored(&env, "alice@corp").spec.active());
}
