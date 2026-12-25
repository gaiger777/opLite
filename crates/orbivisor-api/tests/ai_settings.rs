//! AI 운영 도우미 설정·공개(계획 84-1): `GET/PUT /ai/settings`(admin — API 키는 쓰기 전용), `GET /ai/disclosure`
//! (`assistant.use`), 기능 `ai-assistant`.

mod common;

use std::time::Duration;

use common::{Client, Env};
use futures_util::StreamExt;
use orbivisor_types::ai::{AI_ASSISTANT_NAME, AiAssistantSpec};
use orbivisor_types::node::{AI_ASSISTANT, NodeSpec};
use orbivisor_types::resource::Kind;
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

const KEY: &str = "sk-ant-api03-T0P-s3cret";

/// 이 노드가 `feature`를 모르는 것으로 적는다(옛 노드처럼).
async fn drop_feature(env: &Env, feature: &str) {
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.features.retain(|f| f != feature);
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
}

fn assert_error(got: &(StatusCode, Value), status: StatusCode, code: &str) {
    assert_eq!(got.0, status, "{}", got.1);
    assert_eq!(got.1["code"], code, "{}", got.1);
}

fn stored(env: &Env) -> Option<AiAssistantSpec> {
    env.cluster
        .get_by_name::<AiAssistantSpec>(AI_ASSISTANT_NAME)
        .unwrap()
        .map(|s| s.spec)
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect(client: &Client, path: &str) -> Socket {
    let url = format!("{}/api/v1{path}", client.base.replace("http://", "ws://"));
    let mut req = url.into_client_request().unwrap();
    let token = client.token.as_ref().unwrap();
    req.headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    tokio_tungstenite::connect_async(req).await.unwrap().0
}

async fn next_text(ws: &mut Socket) -> String {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("no message")
            .unwrap()
            .unwrap();
        if let Message::Text(text) = msg {
            return text.to_string();
        }
    }
}

/// 둔 적이 없으면 꺼진 기본값. 키는 응답·watch·설정 이력·감사 어디에도 없고 `has_api_key`만. 빼거나 빈 글이면 저장된 키를
/// 둔다.
#[tokio::test]
async fn the_api_key_is_write_only() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, view) = admin.get("/ai/settings").await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["enabled"], false);
    assert_eq!(view["has_api_key"], false);
    assert_eq!(view["model"], "claude-opus-5-5");
    assert_eq!(view["admin_transcripts"], false);
    assert_eq!(view["redaction"]["names"], false);
    assert_eq!(view["limits"]["daily_tokens_per_user"], 2_000_000);
    assert!(view.get("revision").is_none(), "{view}");
    assert!(!view["tools"].as_array().unwrap().contains(&json!("audit")));

    let since = admin.get("/vms").await.1["revision"].as_u64().unwrap();
    let mut ws = connect(&admin, &format!("/watch?kinds=ai-assistant&since={since}")).await;

    let (status, view) = admin
        .put(
            "/ai/settings",
            json!({ "enabled": true, "api_key": KEY, "effort": "high",
                    "tools": ["metrics", "inventory", "metrics"], "egress_nodes": ["node1"] }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert!(!view.to_string().contains("s3cret"), "{view}");
    assert!(view.get("api_key").is_none(), "{view}");
    assert_eq!(view["has_api_key"], true);
    assert_eq!(view["enabled"], true);
    assert_eq!(view["effort"], "high");
    assert_eq!(view["tools"], json!(["inventory", "metrics"]));
    let revision = view["revision"].as_u64().unwrap();
    assert_eq!(admin.get("/ai/settings").await.1, view);
    let spec = stored(&env).unwrap();
    assert_eq!(spec.api_key.as_deref(), Some(KEY));
    assert!(!format!("{spec:?}").contains("s3cret"));
    assert!(format!("{spec:?}").contains("***"));

    // watch 이벤트에 키가 없다
    let event = next_text(&mut ws).await;
    assert!(
        event.contains("ai-assistant") && event.contains("\"high\""),
        "{event}"
    );
    assert!(
        !event.contains("s3cret") && !event.contains("api_key"),
        "{event}"
    );

    // 빼면 둔다, 빈 글도 둔다
    for body in [
        json!({ "enabled": true, "effort": "low" }),
        json!({ "enabled": true, "effort": "medium", "api_key": "" }),
    ] {
        let (status, view) = admin.put("/ai/settings", body, None).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        assert_eq!(view["has_api_key"], true, "{view}");
        assert_eq!(stored(&env).unwrap().api_key.as_deref(), Some(KEY));
    }
    // 낡은 If-Match는 412
    let (status, _) = admin
        .put("/ai/settings", json!({ "enabled": false }), Some(revision))
        .await;
    assert_eq!(status, StatusCode::PRECONDITION_FAILED);
    // 새 키로 바꾼다
    let (_, view) = admin
        .put("/ai/settings", json!({ "api_key": "sk-ant-other" }), None)
        .await;
    assert_eq!(view["has_api_key"], true);
    assert_eq!(view["enabled"], false);
    assert_eq!(
        stored(&env).unwrap().api_key.as_deref(),
        Some("sk-ant-other")
    );
    let event = next_text(&mut ws).await;
    assert!(
        !event.contains("s3cret") && !event.contains("sk-ant"),
        "{event}"
    );

    // 설정 이력: `$secret` 표시만
    let id = env
        .cluster
        .get_by_name::<AiAssistantSpec>(AI_ASSISTANT_NAME)
        .unwrap()
        .unwrap()
        .id;
    let rows = env.cluster.history_of(Kind::AiAssistant, id).unwrap();
    assert!(rows.len() >= 3, "{rows:?}");
    assert!(!format!("{rows:?}").contains("s3cret"), "{rows:?}");
    let (status, history) = admin.get("/history/ai-assistant/default").await;
    assert_eq!(status, StatusCode::OK, "{history}");
    let text = history.to_string();
    assert!(
        !text.contains("s3cret") && !text.contains("sk-ant"),
        "{text}"
    );
    assert!(text.contains("$secret"), "{text}");
    // 감사 로그에도 없다
    env.audit_written().await;
    let (_, audit) = admin.get("/audit?limit=100").await;
    assert!(audit.to_string().contains("/ai/settings"), "{audit}");
    assert!(!audit.to_string().contains("s3cret"), "{audit}");
}

/// 설정 지우기(리뷰 2 I3): `DELETE /ai/settings`는 싱글턴을 지워 "둔 적 없음"으로 되돌린다 — 키가 클러스터에서 사라진다.
/// admin만, `If-Match`를 지키고, 감사에 남고, 지운 뒤 이력·watch·응답 어디에도 키가 없다. 다시 저장하면 새로 만든다.
#[tokio::test]
async fn deleting_the_settings_removes_the_key_from_the_cluster() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let olga = env.user("olga", "operator").await;
    // 둔 적이 없어도 된다(같은 끝 상태).
    let (status, _) = admin.delete("/ai/settings").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, view) = admin
        .put(
            "/ai/settings",
            json!({ "enabled": true, "api_key": KEY }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let revision = view["revision"].as_u64().unwrap();
    let id = env
        .cluster
        .get_by_name::<AiAssistantSpec>(AI_ASSISTANT_NAME)
        .unwrap()
        .unwrap()
        .id;
    let since = admin.get("/vms").await.1["revision"].as_u64().unwrap();
    let mut ws = connect(&admin, &format!("/watch?kinds=ai-assistant&since={since}")).await;

    // admin만, 낡은 If-Match는 412 — 아무것도 지워지지 않는다.
    let (status, _) = olga.delete("/ai/settings").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let stale = admin.delete_if("/ai/settings", revision + 100).await;
    assert_eq!(stale.0, StatusCode::PRECONDITION_FAILED, "{}", stale.1);
    assert_eq!(stored(&env).unwrap().api_key.as_deref(), Some(KEY));

    let done = admin.delete_if("/ai/settings", revision).await;
    assert_eq!(done.0, StatusCode::NO_CONTENT, "{}", done.1);
    // 둔 적 없는 상태와 같다: 리소스가 없고, 보기는 기본값(꺼짐·키 없음·revision 없음)이다.
    assert!(stored(&env).is_none());
    let (status, view) = admin.get("/ai/settings").await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["enabled"], false);
    assert_eq!(view["has_api_key"], false);
    assert!(view.get("revision").is_none(), "{view}");
    let (status, body) = olga.get("/ai/disclosure").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["code"], "ai_disabled");
    // watch의 지우기 이벤트·이력·감사에 키가 없다.
    let event = next_text(&mut ws).await;
    assert!(event.contains("ai-assistant"), "{event}");
    assert!(
        !event.contains("s3cret") && !event.contains("api_key"),
        "{event}"
    );
    let rows = env.cluster.history_of(Kind::AiAssistant, id).unwrap();
    assert!(rows.len() >= 2, "{rows:?}");
    assert!(!format!("{rows:?}").contains("s3cret"), "{rows:?}");
    let (_, history) = admin.get("/history?kind=ai-assistant").await;
    assert!(!history.to_string().contains("s3cret"), "{history}");
    env.audit_written().await;
    let (_, audit) = admin.get("/audit?limit=100").await;
    let audit = audit.to_string();
    assert!(audit.contains("ai.settings.delete"), "{audit}");
    assert!(!audit.contains("s3cret"), "{audit}");
    // 다시 저장하면 새로 만든다 — 옛 키는 따라오지 않는다.
    let (status, view) = admin
        .put("/ai/settings", json!({ "enabled": true }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["has_api_key"], false, "{view}");
    assert!(stored(&env).unwrap().api_key.is_none());
}

/// 키 빼돌리기 막기: 저장된 키가 있을 때 공급자 주소(`base_url`)나 `ca_pem`을 바꾸는 PUT은 같은 요청에 `api_key`가
/// 있어야 한다 — 없으면 400이고 아무것도 바뀌지 않는다. 주소·CA가 그대로면 키 없이 다른 칸을 바꿀 수 있다.
#[tokio::test]
async fn repointing_the_provider_needs_the_key_again() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let ca = orbivisor_peer::pki::ClusterCa::generate("gw-ca")
        .unwrap()
        .cert_pem;
    let other_ca = orbivisor_peer::pki::ClusterCa::generate("evil-ca")
        .unwrap()
        .cert_pem;
    let base =
        json!({ "enabled": true, "base_url": "https://gw.example:8443/anthropic", "ca_pem": ca });
    let with = |more: Value| {
        let mut body = base.clone();
        for (key, value) in more.as_object().unwrap() {
            body[key] = value.clone();
        }
        body
    };
    // 키를 둔 적이 없으면 주소만 먼저 둘 수 있다.
    let (status, view) = admin.put("/ai/settings", base.clone(), None).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let (status, view) = admin
        .put("/ai/settings", with(json!({ "api_key": KEY })), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let before = stored(&env).unwrap();

    // 주소(호스트·포트·스킴 뒤 경로)나 CA를 바꾸거나 빼는데 키가 없다 → 400
    for (what, body) in [
        (
            "host",
            with(json!({ "base_url": "https://evil.example:8443/anthropic" })),
        ),
        (
            "port",
            with(json!({ "base_url": "https://gw.example:9443/anthropic" })),
        ),
        (
            "path",
            with(json!({ "base_url": "https://gw.example:8443/other" })),
        ),
        ("default url", json!({ "enabled": true, "ca_pem": ca })),
        ("other ca", with(json!({ "ca_pem": other_ca }))),
        (
            "no ca",
            json!({ "enabled": true, "base_url": "https://gw.example:8443/anthropic" }),
        ),
        (
            "empty key",
            with(json!({ "base_url": "https://evil.example", "api_key": "" })),
        ),
    ] {
        let got = admin.put("/ai/settings", body, None).await;
        assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
        let message = got.1["message"].as_str().unwrap();
        assert!(
            message.contains("api_key") && message.contains("base_url"),
            "{what}: {message}"
        );
        assert!(!got.1.to_string().contains("s3cret"), "{}", got.1);
        assert_eq!(stored(&env).unwrap(), before, "{what}");
    }

    // 주소·CA가 그대로면(끝의 `/`·줄 끝만 다른 것 포함) 키 없이 된다.
    for body in [
        with(json!({ "effort": "high" })),
        with(json!({ "base_url": "https://gw.example:8443/anthropic/" })),
        with(json!({ "ca_pem": format!("{}\r\n", ca.replace('\n', "\r\n")) })),
    ] {
        let (status, view) = admin.put("/ai/settings", body, None).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        assert_eq!(stored(&env).unwrap().api_key.as_deref(), Some(KEY));
    }
    // 키를 함께 주면 옮긴다.
    let (status, view) = admin
        .put(
            "/ai/settings",
            json!({ "enabled": true, "base_url": "https://other.example", "api_key": "sk-ant-new" }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let now = stored(&env).unwrap();
    assert_eq!(now.api_key.as_deref(), Some("sk-ant-new"));
    assert_eq!(now.base_url.as_deref(), Some("https://other.example"));
    assert_eq!(now.ca_pem, None);
}

/// `ca_pem`은 풀리는 PEM 인증서만 받는다(표시 줄만 맞는 글·개인 키가 섞인 묶음·깨진 인증서는 400).
#[tokio::test]
async fn ca_pem_must_be_real_certificates() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let ca = orbivisor_peer::pki::ClusterCa::generate("gw-ca")
        .unwrap()
        .cert_pem;
    let broken = "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----";
    for bad in [
        "-----BEGIN CERTIFICATE-----".to_string(),
        broken.to_string(),
        format!("{ca}\n{broken}"),
        format!("{ca}\n-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----"),
    ] {
        let got = admin
            .put("/ai/settings", json!({ "ca_pem": bad }), None)
            .await;
        assert_error(&got, StatusCode::BAD_REQUEST, "invalid_request");
        assert!(
            got.1["message"].as_str().unwrap().starts_with("ca_pem "),
            "{}",
            got.1
        );
    }
    assert_eq!(stored(&env), None);
    let two = format!("{ca}\n{ca}");
    let (status, view) = admin
        .put("/ai/settings", json!({ "ca_pem": two }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
}

/// 형식이 틀리면 400(http 주소, 없는 egress 노드, 범위 밖 max_tokens, 모르는 칸).
#[tokio::test]
async fn bad_settings_are_rejected() {
    let env = Env::start().await;
    let admin = env.admin().await;
    for bad in [
        json!({ "base_url": "http://gw.example" }),
        json!({ "egress_nodes": ["nope"] }),
        json!({ "max_tokens": 100 }),
        json!({ "retention_days": 0 }),
        json!({ "limits": { "max_calls": 0 } }),
    ] {
        let (status, body) = admin.put("/ai/settings", bad.clone(), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
    }
    let (status, _) = admin
        .put("/ai/settings", json!({ "nope": true }), None)
        .await;
    assert!(status.is_client_error(), "{status}");
    assert_eq!(stored(&env), None);
}

/// 설정은 admin만(operator·viewer 403, watch도). 공개는 `assistant.use` — admin·operator 내장, viewer 403, grant로 받으면
/// 된다. 꺼져 있으면 404 `ai_disabled`.
#[tokio::test]
async fn who_can_read_settings_and_disclosure() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let operator = env.user("op", "operator").await;
    let viewer = env.user("v", "viewer").await;
    for c in [&operator, &viewer] {
        assert_eq!(c.get("/ai/settings").await.0, StatusCode::FORBIDDEN);
        assert_eq!(
            c.put("/ai/settings", json!({ "enabled": true }), None)
                .await
                .0,
            StatusCode::FORBIDDEN
        );
        let since = admin.get("/vms").await.1["revision"].as_u64().unwrap();
        let url = format!(
            "{}/api/v1/watch?kinds=ai-assistant&since={since}",
            c.base.replace("http://", "ws://")
        );
        let mut req = url.into_client_request().unwrap();
        req.headers_mut().insert(
            "authorization",
            format!("Bearer {}", c.token.as_ref().unwrap())
                .parse()
                .unwrap(),
        );
        assert!(tokio_tungstenite::connect_async(req).await.is_err());
    }
    assert_eq!(
        env.anonymous().get("/ai/disclosure").await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(viewer.get("/ai/disclosure").await.0, StatusCode::FORBIDDEN);
    // 꺼짐(기본)
    for c in [&admin, &operator] {
        assert_error(
            &c.get("/ai/disclosure").await,
            StatusCode::NOT_FOUND,
            "ai_disabled",
        );
    }
    let (status, _) = admin
        .put(
            "/ai/settings",
            json!({ "enabled": true, "api_key": KEY, "base_url": "https://gw.example:8443/anthropic",
                    "notice": "Data stays in the EU.", "admin_transcripts": true }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, d) = operator.get("/ai/disclosure").await;
    assert_eq!(status, StatusCode::OK, "{d}");
    assert!(!d.to_string().contains("s3cret"), "{d}");
    assert_eq!(d["enabled"], true);
    assert_eq!(d["host"], "gw.example:8443");
    assert_eq!(d["model"], "claude-opus-5-5");
    assert_eq!(d["notice"], "Data stays in the EU.");
    assert_eq!(d["admin_transcripts"], true);
    assert_eq!(d["redaction"]["ip"], true);
    assert!(
        d["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["sends"].is_string())
    );
    assert!(
        d["not_sent"]
            .as_array()
            .unwrap()
            .contains(&json!("secrets"))
    );
    assert_eq!(viewer.get("/ai/disclosure").await.0, StatusCode::FORBIDDEN);

    // viewer는 grant로 받는다.
    let (status, role) = admin
        .post(
            "/access-roles",
            json!({ "name": "asker", "privileges": ["assistant.use"] }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{role}");
    let (status, user) = admin
        .post(
            "/users",
            json!({ "name": "v2", "password": "password-1", "role": "viewer" }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{user}");
    let (status, grant) = admin
        .post(
            "/grants",
            json!({
                "principal": { "type": "user", "id": user["id"] },
                "role": { "type": "custom", "id": role["id"] },
                "target": { "type": "root" },
            }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{grant}");
    let asker = env.login("v2", "password-1").await;
    let (status, d) = asker.get("/ai/disclosure").await;
    assert_eq!(status, StatusCode::OK, "{d}");
    // 그래도 설정은 못 읽는다.
    assert_eq!(asker.get("/ai/settings").await.0, StatusCode::FORBIDDEN);
}

/// 내장 역할 목록에 `assistant.use`가 admin·operator에만 있다.
#[tokio::test]
async fn builtin_roles_carry_assistant_use() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, roles) = admin.get("/access-roles").await;
    assert_eq!(status, StatusCode::OK, "{roles}");
    let items = roles["items"]
        .as_array()
        .unwrap_or_else(|| roles.as_array().unwrap());
    for (name, has) in [("admin", true), ("operator", true), ("viewer", false)] {
        let role = items.iter().find(|r| r["name"] == name).unwrap();
        assert_eq!(
            role["privileges"]
                .as_array()
                .unwrap()
                .contains(&json!("assistant.use")),
            has,
            "{name}: {role}"
        );
    }
}

/// 노드 하나라도 `ai-assistant`를 모르면 끝점은 409 `cluster_upgrading`, `assistant.use`를 담은 역할도 받지 않는다.
#[tokio::test]
async fn endpoints_wait_for_every_node() {
    let env = Env::start().await;
    let admin = env.admin().await;
    drop_feature(&env, AI_ASSISTANT).await;
    assert_error(
        &admin.get("/ai/settings").await,
        StatusCode::CONFLICT,
        "cluster_upgrading",
    );
    assert_error(
        &admin
            .put(
                "/ai/settings",
                json!({ "enabled": true, "api_key": KEY }),
                None,
            )
            .await,
        StatusCode::CONFLICT,
        "cluster_upgrading",
    );
    assert_error(
        &admin.get("/ai/disclosure").await,
        StatusCode::CONFLICT,
        "cluster_upgrading",
    );
    assert_error(
        &admin
            .post(
                "/access-roles",
                json!({ "name": "asker", "privileges": ["assistant.use"] }),
            )
            .await,
        StatusCode::CONFLICT,
        "cluster_upgrading",
    );
    assert_eq!(stored(&env), None);
}

/// 계획 138-4: 로그 묶음(`logs`)은 기본으로 꺼져 있고, 옛 노드가 새 값을 풀지 못하므로 모든 노드가 `ai-log-tools`를 알릴 때만 켠다.
#[tokio::test]
async fn the_logs_group_is_off_by_default_and_waits_for_every_node() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, body) = admin.put("/ai/settings", json!({}), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let tools: Vec<&str> = body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        !tools.contains(&"logs") && !tools.contains(&"audit"),
        "{tools:?}"
    );
    env.without_feature(orbivisor_types::node::AI_LOG_TOOLS)
        .await;
    let (status, body) = admin
        .put(
            "/ai/settings",
            json!({ "tools": ["inventory", "logs"] }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "cluster_upgrading");
}
