//! 라이선스 API(계획 119): 키 더하기·미리보기·지우기, 기준 하나, 묶기, 섞인 판, 노드 합류 검사와 막기,
//! 사용 보고서 서명, 키 문자열을 내보내지 않음, 옛 `/subscription` 경로.

mod common;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use common::Env;
use orbivisor_api::cluster::{JoinRequest, JoinUrl};
use orbivisor_peer::pki::node_key_and_csr;
use orbivisor_types::node::{FEATURES, NodeSpec, NodeStatus};
use orbivisor_types::resource::Resource;
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use orbivisor_types::subscription::{
    Level, LicensePayloadV2, Metric, Term, decode_private_key, sign_v2,
};
use orbivisor_types::version::BUILD;
use reqwest::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

const DEV_PRIVATE: &str = include_str!("../../orbivisor-types/tests/fixtures/dev-license.key");
const DAY: u64 = 86_400;

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn payload(id: &str, metric: Metric, quantity: u32) -> LicensePayloadV2 {
    LicensePayloadV2 {
        id: id.into(),
        customer: "Acme".into(),
        level: Level::Premium,
        metric,
        quantity,
        term: Term::Subscription,
        issued_at: now() - DAY,
        starts_at: None,
        expires_at: Some(now() + 365 * DAY),
        support_until: None,
        cluster_id: None,
        replaces: vec![],
    }
}

fn signed(p: &LicensePayloadV2) -> String {
    sign_v2(&decode_private_key(DEV_PRIVATE).unwrap(), p).unwrap()
}

fn assert_error(got: &(StatusCode, Value), status: StatusCode, code: &str) {
    assert_eq!(got.0, status, "{}", got.1);
    assert_eq!(got.1["code"], code, "{}", got.1);
}

/// 이 빌드의 노드를 더한다(`features`가 없으면 옛 노드).
async fn add_node(env: &Env, name: &str, witness: bool, features: bool) {
    let mut node: Resource<NodeSpec, NodeStatus> = Resource::new(
        name,
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "10.0.0.9:8006".into(),
            maintenance: false,
            witness,
            roles: None,
            gpu: None,
        },
    );
    node.status.version = Some(BUILD.into());
    node.status.cpus = 8;
    if features {
        node.status.features = FEATURES.iter().map(|f| f.to_string()).collect();
    }
    env.cluster.create(&node).await.unwrap();
}

fn stored(env: &Env) -> Option<orbivisor_types::settings::Settings> {
    env.cluster
        .get_by_name::<SettingsSpec>(SETTINGS_NAME)
        .unwrap()
}

/// 키 목록을 API를 거치지 않고 저장한다(끝난 키처럼 API가 받지 않는 상태를 만들 때).
async fn store_keys(env: &Env, keys: Vec<String>) {
    match stored(env) {
        Some(mut s) => {
            s.spec.licenses = keys;
            env.cluster
                .update_spec(s.id, None, s.labels.clone(), &s.spec)
                .await
                .unwrap();
        }
        None => {
            let s = Resource::new(
                SETTINGS_NAME,
                SettingsSpec {
                    licenses: keys,
                    ..SettingsSpec::default()
                },
            );
            env.cluster.create(&s).await.unwrap();
        }
    }
}

#[tokio::test]
async fn keys_are_added_previewed_and_removed() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let viewer = env.user("viewer", "viewer").await;

    let (status, got) = viewer.get("/license").await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["state"], "none");
    assert_eq!(got["keys"], json!([]));
    let cluster_id = got["cluster_id"].as_str().unwrap().to_string();
    assert_eq!(
        format!("sha256:{cluster_id}"),
        env.ca_fingerprint(),
        "the cluster ID is the CA fingerprint"
    );
    // 노드 하나(논리 CPU 4) → 코어 16(소켓당 최소)
    assert_eq!(got["used_cores"], 16);
    assert_eq!(got["nodes"][0]["counted_cores"], 16);

    let first = signed(&LicensePayloadV2 {
        cluster_id: Some(cluster_id.clone()),
        expires_at: Some(now() + 60 * DAY),
        ..payload("acme-a", Metric::Core, 16)
    });
    // 미리보기는 저장하지 않는다.
    let (status, preview) = admin
        .post("/license/keys/preview", json!({ "key": first }))
        .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(preview["ok"], true);
    assert_eq!(preview["before"]["entitled"], 0);
    assert_eq!(preview["after"]["entitled"], 16);
    assert_eq!(preview["after"]["state"], "active");
    assert_eq!(preview["key"]["bound"], true);
    assert_eq!(viewer.get("/license").await.1["keys"], json!([]));

    let (status, got) = admin.post("/license/keys", json!({ "key": first })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["state"], "active");
    assert_eq!(got["metric"], "core");
    assert_eq!(
        (got["used"].clone(), got["entitled"].clone()),
        (json!(16), json!(16))
    );

    // 더하기 키는 합으로 센다. 끝 날짜가 다르면 앞으로의 부족을 알린다.
    add_node(&env, "node2", false, true).await;
    let second = signed(&LicensePayloadV2 {
        expires_at: Some(now() + 300 * DAY),
        ..payload("acme-b", Metric::Core, 16)
    });
    let (status, got) = admin.post("/license/keys", json!({ "key": second })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(
        (got["used"].clone(), got["entitled"].clone()),
        (json!(32), json!(32))
    );
    assert_eq!(got["shortfalls"][0]["entitled"], 16, "{got}");
    assert_eq!(got["keys"].as_array().unwrap().len(), 2);

    // 다른 기준·같은 id·다른 클러스터
    let node_key = signed(&payload("node-x", Metric::Node, 3));
    let got = admin
        .post("/license/keys", json!({ "key": node_key }))
        .await;
    assert_error(&got, StatusCode::CONFLICT, "license_metric_mismatch");
    assert_eq!(
        got.1["message"],
        "this cluster counts cores; the key counts nodes"
    );
    let (_, preview) = admin
        .post("/license/keys/preview", json!({ "key": node_key }))
        .await;
    assert_eq!(preview["ok"], false);
    assert_eq!(preview["code"], "license_metric_mismatch");
    assert_error(
        &admin.post("/license/keys", json!({ "key": second })).await,
        StatusCode::CONFLICT,
        "license_exists",
    );
    let elsewhere = signed(&LicensePayloadV2 {
        cluster_id: Some("f".repeat(64)),
        ..payload("other", Metric::Core, 16)
    });
    assert_error(
        &admin
            .post("/license/keys", json!({ "key": elsewhere }))
            .await,
        StatusCode::BAD_REQUEST,
        "invalid_subscription_key",
    );

    // 대체: 새 키가 시작하면 옛 키를 세지 않는다.
    let renewal = signed(&LicensePayloadV2 {
        replaces: vec!["acme-a".into(), "acme-b".into()],
        ..payload("acme-c", Metric::Core, 48)
    });
    let (_, preview) = admin
        .post("/license/keys/preview", json!({ "key": renewal }))
        .await;
    assert_eq!(preview["retires"], json!(["acme-a", "acme-b"]));
    let (status, got) = admin.post("/license/keys", json!({ "key": renewal })).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["entitled"], 48);
    assert_eq!(got["keys"][0]["state"], "replaced");
    assert_eq!(got["keys"][0]["replaced_by"], "acme-c");

    // 키 문자열은 응답·설정에 나가지 않는다.
    for path in ["/license", "/settings", "/subscription"] {
        let (_, body) = viewer.get(path).await;
        assert!(!body.to_string().contains(&renewal), "{path}");
    }

    // id나 지문으로 지운다.
    let (status, got) = admin.delete("/license/keys/acme-a").await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["keys"].as_array().unwrap().len(), 2);
    let fp = got["keys"][0]["fingerprint"].as_str().unwrap().to_string();
    let (status, got) = admin.delete(&format!("/license/keys/{fp}")).await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["keys"][0]["id"], "acme-c");
    assert_error(
        &admin.delete("/license/keys/acme-a").await,
        StatusCode::NOT_FOUND,
        "not_found",
    );

    // 옛 경로는 합계를 옛 모양으로 보인다(코어 기준이면 노드 한도 없음).
    let (_, legacy) = viewer.get("/subscription").await;
    assert_eq!(legacy["state"], "active");
    assert_eq!(legacy["id"], "acme-c");
    assert_eq!(legacy["used_nodes"], 2);
    assert!(legacy.get("nodes").is_none(), "{legacy}");
    // 옛 PUT은 목록을 한 키로 바꾸고, 옛 DELETE는 모두 지운다.
    let (status, legacy) = admin
        .put("/subscription", json!({ "key": node_key }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{legacy}");
    assert_eq!(legacy["nodes"], 3);
    assert_eq!(stored(&env).unwrap().spec.licenses, vec![node_key.clone()]);
    assert_eq!(admin.delete("/subscription").await.0, StatusCode::OK);
    assert!(stored(&env).unwrap().spec.license_keys().is_empty());
}

#[tokio::test]
async fn only_admins_change_keys() {
    let env = Env::start().await;
    let k = signed(&payload("k", Metric::Node, 3));
    for role in ["operator", "viewer"] {
        let client = env.user(role, role).await;
        assert_eq!(client.get("/license").await.0, StatusCode::OK);
        assert_eq!(client.get("/license/join-check").await.0, StatusCode::OK);
        for got in [
            client.post("/license/keys", json!({ "key": k })).await,
            client
                .post("/license/keys/preview", json!({ "key": k }))
                .await,
            client.delete("/license/keys/k").await,
            client.get("/license/report").await,
        ] {
            assert_error(&got, StatusCode::FORBIDDEN, "forbidden");
        }
    }
    assert_error(
        &env.anonymous().get("/license").await,
        StatusCode::UNAUTHORIZED,
        "unauthorized",
    );
}

/// 옛 노드(기능 `license-keys` 없음)가 있으면 키 목록을 쓰지 않는다. 읽기와 미리보기는 된다.
#[tokio::test]
async fn keys_wait_for_every_node_to_know_the_list() {
    let env = Env::start().await;
    let admin = env.admin().await;
    add_node(&env, "old", true, false).await;
    let k = signed(&payload("k", Metric::Node, 3));
    let got = admin.post("/license/keys", json!({ "key": k })).await;
    assert_error(&got, StatusCode::CONFLICT, "cluster_upgrading");
    assert_error(
        &admin.delete("/license/keys/k").await,
        StatusCode::CONFLICT,
        "cluster_upgrading",
    );
    assert_eq!(admin.get("/license").await.0, StatusCode::OK);
    assert_eq!(
        admin
            .post("/license/keys/preview", json!({ "key": k }))
            .await
            .0,
        StatusCode::OK
    );
    assert!(stored(&env).is_none_or(|s| s.spec.license_keys().is_empty()));
}

#[tokio::test]
async fn join_check_shows_the_shortfall() {
    let env = Env::start().await;
    let admin = env.admin().await;
    // 키가 없으면 무엇이든 된다.
    let (_, got) = admin.get("/license/join-check").await;
    assert_eq!(got["allowed"], true);
    assert_eq!(got["over"], false);

    let k = signed(&payload("k", Metric::Core, 32));
    assert_eq!(
        admin.post("/license/keys", json!({ "key": k })).await.0,
        StatusCode::OK
    );
    // 2소켓 노드(코어 모름 → 32)를 더하면 16 + 32 = 48 / 32
    let (status, got) = admin.get("/license/join-check?sockets=2").await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(got["metric"], "core");
    assert_eq!(
        (got["used"].clone(), got["after"].clone()),
        (json!(16), json!(48))
    );
    assert_eq!(got["shortfall"], 16);
    assert_eq!(
        got["allowed"], true,
        "allowed with a warning during the grace period"
    );
    assert!(got["grace_until"].as_u64().unwrap() >= now() + 29 * DAY);
    let (_, got) = admin.get("/license/join-check?cores=12").await;
    assert_eq!(
        (got["after"].clone(), got["over"].clone()),
        (json!(32), json!(false))
    );
    let (_, got) = admin
        .get("/license/join-check?witness=true&sockets=4")
        .await;
    assert_eq!(got["after"], 16);
}

fn join_request(token: &str, name: &str, witness: bool) -> JoinRequest {
    let (_key, csr_pem) = node_key_and_csr().unwrap();
    // 노드마다 다른 주소(이름 길이로 가른다 — node2·witness·node3)
    let host = format!("10.0.1.{}", name.len() + usize::from(name.ends_with('3')));
    JoinRequest {
        token: token.to_string(),
        node: Uuid::now_v7(),
        name: name.to_string(),
        address: format!("{host}:8006"),
        cluster_address: format!("{host}:8007"),
        cluster_addresses: vec![],
        csr_pem,
        witness,
        version: Some(BUILD.into()),
    }
}

async fn new_token(env: &Env) -> String {
    let (status, created) = env
        .admin()
        .await
        .post("/cluster/join-tokens", json!({}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    created["url"]
        .as_str()
        .unwrap()
        .parse::<JoinUrl>()
        .unwrap()
        .token
}

/// 유예가 지난 초과(여기서는 40일 전에 끝난 키)면 새 노드는 막고 위트니스는 받는다.
#[tokio::test]
async fn joins_are_blocked_after_the_grace_period() {
    let env = Env::start().await;
    let anon = env.anonymous();
    let ended = signed(&LicensePayloadV2 {
        issued_at: now() - 400 * DAY,
        expires_at: Some(now() - 40 * DAY),
        ..payload("ended", Metric::Node, 5)
    });
    store_keys(&env, vec![ended.clone()]).await;
    // 시험 클러스터의 노드는 방금 만들어졌다 — 키가 끝나기 전부터 있던 노드를 하나 둔다(노드 id의 시각이 합류 시각).
    let mut old: Resource<NodeSpec, NodeStatus> = Resource::new(
        "node0",
        NodeSpec {
            folder: None,
            sdn: None,
            host_resources: None,
            address: "10.0.0.8:8006".into(),
            maintenance: false,
            witness: false,
            roles: None,
            gpu: None,
        },
    );
    old.id = Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::NoContext,
        now() - 200 * DAY,
        0,
    ));
    old.status.version = Some(BUILD.into());
    old.status.features = FEATURES.iter().map(|f| f.to_string()).collect();
    env.cluster.create(&old).await.unwrap();
    let (_, got) = env.admin().await.get("/license").await;
    assert_eq!(got["state"], "expired");
    assert_eq!(got["join_blocked"], true);
    assert_eq!(got["updates_blocked"], true);
    let (_, check) = env.admin().await.get("/license/join-check").await;
    assert_eq!(check["allowed"], false);

    let req = join_request(&new_token(&env).await, "node2", false);
    let got = anon.post("/cluster/join", json!(req)).await;
    assert_error(&got, StatusCode::CONFLICT, "license_exceeded");
    assert!(
        got.1["message"]
            .as_str()
            .unwrap()
            .contains("add a license key before adding nodes"),
        "{}",
        got.1
    );
    // 위트니스는 세지 않으므로 받는다.
    let req = join_request(&new_token(&env).await, "witness", true);
    let (status, body) = anon.post("/cluster/join", json!(req)).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // 유예 안(10일 전에 끝남)이면 받는다.
    let recent = signed(&LicensePayloadV2 {
        issued_at: now() - 400 * DAY,
        expires_at: Some(now() - 10 * DAY),
        ..payload("recent", Metric::Node, 5)
    });
    store_keys(&env, vec![recent]).await;
    let req = join_request(&new_token(&env).await, "node3", false);
    let (status, body) = anon.post("/cluster/join", json!(req)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// 사용 보고서는 클러스터 CA 키로 서명되고 키 문자열을 담지 않는다.
#[tokio::test]
async fn the_usage_report_is_signed_by_the_cluster_ca() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let k = signed(&payload("acme", Metric::Node, 3));
    assert_eq!(
        admin.post("/license/keys", json!({ "key": k })).await.0,
        StatusCode::OK
    );
    let (status, report) = admin.get("/license/report").await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["certificate"], env.ca_pem());
    let payload = STANDARD
        .decode(report["payload"].as_str().unwrap())
        .unwrap();
    let signature = STANDARD
        .decode(report["signature"].as_str().unwrap())
        .unwrap();
    // CA 인증서의 공개 키로 확인한다.
    let der = orbivisor_peer::pki::first_cert(&env.ca_pem()).unwrap();
    let (_, cert) = x509_parser::parse_x509_certificate(&der).unwrap();
    let public = cert.public_key().subject_public_key.data.to_vec();
    ring::signature::UnparsedPublicKey::new(&ring::signature::ECDSA_P256_SHA256_ASN1, &public)
        .verify(&payload, &signature)
        .expect("the report signature matches the cluster CA");
    let body: Value = serde_json::from_slice(&payload).unwrap();
    assert_eq!(body["schema"], 1);
    assert_eq!(body["cluster"], "test");
    assert_eq!(body["used_nodes"], 1);
    assert_eq!(body["entitled"], 3);
    assert_eq!(body["keys"], json!([{ "id": "acme", "state": "active" }]));
    assert!(!String::from_utf8_lossy(&payload).contains(&k));
}
