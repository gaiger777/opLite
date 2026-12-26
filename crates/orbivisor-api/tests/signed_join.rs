//! CA 키를 잠근 클러스터의 합류(계획 171 §4): 관리자가 미리 서명한 묶음을 맡기고, 새 노드는 확인 값만 보내 받아 간다.

mod common;

use common::{Client, Env};
use orbivisor_api::cluster::{JoinRequest, JoinUrl};
use orbivisor_cluster::types::NodeId;
use orbivisor_peer::pki::ClusterCa;
use orbivisor_peer::pki::bundle::{NodeBundle, TOKEN_PREFIX, TokenSecret};
use orbivisor_peer::pki::lock::{RecoveryCode, lock, unlock};
use orbivisor_types::cluster::{ClusterSpec, JoinTokenSpec};
use orbivisor_types::node::{NodeSpec, NodeStatus};
use orbivisor_types::version::BUILD;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const API: &str = "10.0.0.7:8006";
const LINK: &str = "10.0.0.7:8007";

/// 클러스터 CA 키를 잠그고 평문을 지운다.
async fn lock_ca(env: &Env) -> RecoveryCode {
    let info = env.cluster.list::<ClusterSpec>().unwrap().1.remove(0);
    let ca = ClusterCa {
        cert_pem: info.spec.ca_cert_pem.clone(),
        key_pem: info.spec.ca_key_pem.clone(),
    };
    let code = RecoveryCode::generate();
    let spec = ClusterSpec {
        ca_key_pem: String::new(),
        ca_key_locked: Some(lock(&ca, &code, info.id).unwrap()),
        ..info.spec
    };
    env.cluster
        .update_spec(info.id, None, info.labels, &spec)
        .await
        .unwrap();
    code
}

struct Token {
    id: Uuid,
    secret: TokenSecret,
    body: Value,
}

impl Token {
    /// 새 노드가 서버에 보내는 토큰: 비밀이 아니라 확인 값
    fn sent(&self) -> String {
        format!(
            "{TOKEN_PREFIX}{}_{}",
            self.id.simple(),
            self.secret.check_value()
        )
    }
}

/// CLI처럼 만든다: 잠근 키를 읽어 풀고, 묶음을 만들어 감싼다.
async fn make_token(admin: &Client, code: &RecoveryCode, name: &str) -> Token {
    let (status, view) = admin.get("/cluster/ca/lock").await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let ca = unlock(
        &serde_json::from_value(view["locked"].clone()).unwrap(),
        code,
        view["cluster"].as_str().unwrap().parse().unwrap(),
        view["ca_pem"].as_str().unwrap(),
    )
    .unwrap();
    let (status, id) = admin
        .get(&format!("/cluster/join-tokens/node-id?name={name}"))
        .await;
    assert_eq!(status, StatusCode::OK, "{id}");
    let node = id["node"].as_str().unwrap().parse().unwrap();
    let tag = view["tag"].as_str().unwrap();
    let bundle = NodeBundle::issue(&ca, node, name, &["10.0.0.7".into()], &[], tag).unwrap();
    let (id, secret) = (Uuid::now_v7(), TokenSecret::generate());
    let body = json!({
        "token": id,
        "check_hash": hex::encode(Sha256::digest(secret.check_value())),
        "join": {
            "bundle": secret.wrap(&bundle, id),
            "node": node,
            "name": name,
            "address": API,
            "cluster_addresses": [LINK],
        },
    });
    Token { id, secret, body }
}

async fn upload(admin: &Client, code: &RecoveryCode, name: &str) -> Token {
    let token = make_token(admin, code, name).await;
    let (status, body) = admin
        .post("/cluster/join-tokens/signed", token.body.clone())
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    token
}

fn request(token: &str, name: &str) -> JoinRequest {
    JoinRequest {
        token: token.into(),
        node: Uuid::now_v7(),
        name: name.into(),
        address: API.into(),
        cluster_address: LINK.into(),
        cluster_addresses: vec![],
        csr_pem: String::new(),
        witness: false,
        version: Some(BUILD.into()),
    }
}

#[tokio::test]
async fn a_node_joins_with_a_presigned_bundle_once() {
    let env = Env::start().await;
    let (admin, anon) = (env.admin().await, env.anonymous());
    let code = lock_ca(&env).await;
    let token = upload(&admin, &code, "node2").await;
    let node: Uuid = token.body["join"]["node"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    let req = request(&token.sent(), "node2");
    let (status, body) = anon.post("/cluster/join", json!(req)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["cert_pem"], "");
    let wrapped = serde_json::from_value(body["bundle"].clone()).unwrap();
    let got = token
        .secret
        .unwrap(&wrapped, token.id, &env.ca_fingerprint())
        .unwrap();
    // 요청의 id가 아니라 토큰이 정한 id로 합류한다.
    assert_eq!(got.node, node);
    assert!(env.cluster.members().learners.contains_key(&NodeId(node)));
    assert_eq!(
        env.cluster.get::<NodeSpec>(node).unwrap().unwrap().name,
        "node2"
    );
    // 합류를 마친 노드의 것은 저장소에 남지 않고, 다시 쓸 수도 없다.
    assert!(env.cluster.list::<JoinTokenSpec>().unwrap().1.is_empty());
    let (status, _) = anon
        .post("/cluster/join", json!(request(&token.sent(), "node2")))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 멈춘 합류를 다시 하면 같은 id다. 살아 있는 이름으로는 토큰을 만들지 못한다.
    let path = "/cluster/join-tokens/node-id?name=node2";
    let (status, body) = admin.get(path).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("name_taken"))
    );
    env.cluster
        .update_status::<NodeSpec>(node, &NodeStatus::default())
        .await
        .unwrap();
    assert_eq!(admin.get(path).await.1["node"], json!(node));
    let again = upload(&admin, &code, "node2").await;
    let (status, body) = anon
        .post("/cluster/join", json!(request(&again.sent(), "node2")))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(env.cluster.members().learners.len(), 1);
}

/// 토큰에 적힌 노드가 아니면 거절하고, 토큰은 남아 고친 뒤 다시 쓸 수 있다.
#[tokio::test]
async fn a_token_is_only_for_the_node_it_was_made_for() {
    let env = Env::start().await;
    let (admin, anon) = (env.admin().await, env.anonymous());
    let code = lock_ca(&env).await;
    let token = upload(&admin, &code, "node2").await;
    let good = request(&token.sent(), "node2");
    for (req, code) in [
        (
            JoinRequest {
                name: "node3".into(),
                ..good.clone()
            },
            "join_token_mismatch",
        ),
        (
            JoinRequest {
                witness: true,
                ..good.clone()
            },
            "join_token_mismatch",
        ),
        (
            JoinRequest {
                address: "10.0.0.8:8006".into(),
                ..good.clone()
            },
            "join_address_mismatch",
        ),
        (
            JoinRequest {
                address: "10.0.0.7:9006".into(),
                ..good.clone()
            },
            "join_address_mismatch",
        ),
        (
            JoinRequest {
                cluster_address: "10.0.0.8:8007".into(),
                ..good.clone()
            },
            "join_address_mismatch",
        ),
    ] {
        let (status, body) = anon.post("/cluster/join", json!(req)).await;
        assert_eq!(
            (status, &body["code"]),
            (StatusCode::CONFLICT, &json!(code)),
            "{body}"
        );
    }
    // 비밀을 그대로 보내거나 확인 값이 틀리면 401이다. 옛 머리로 바꿔 보내도 통하지 않는다.
    for bad in [
        token.secret.token(token.id).to_string(),
        format!("{TOKEN_PREFIX}{}_{}", token.id.simple(), "0".repeat(64)),
        token.sent().replace(TOKEN_PREFIX, "oplj_"),
    ] {
        let (status, _) = anon
            .post("/cluster/join", json!(request(&bad, "node2")))
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (status, body) = anon.post("/cluster/join", json!(good)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn expired_signed_tokens_are_refused() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let code = lock_ca(&env).await;
    let token = upload(&admin, &code, "node2").await;
    let mut stored = env.cluster.get::<JoinTokenSpec>(token.id).unwrap().unwrap();
    stored.spec.expires_at = 1;
    env.cluster
        .update_spec(token.id, None, stored.labels.clone(), &stored.spec)
        .await
        .unwrap();
    let (status, _) = env
        .anonymous()
        .post("/cluster/join", json!(request(&token.sent(), "node2")))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn locked_and_unlocked_clusters_take_their_own_tokens() {
    let env = Env::start().await;
    let admin = env.admin().await;
    // 잠그지 않은 클러스터: 옛 토큰은 그대로고 서명한 토큰은 받지 않는다.
    let (_, view) = admin.get("/cluster/ca/lock").await;
    assert!(view.get("locked").is_none(), "{view}");
    let (status, created) = admin.post("/cluster/join-tokens", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let old: JoinUrl = created["url"].as_str().unwrap().parse().unwrap();
    let fake = json!({
        "token": Uuid::now_v7(), "check_hash": "0".repeat(64),
        "join": { "bundle": { "nonce": "", "sealed": "" }, "node": Uuid::now_v7(), "name": "node2",
                  "address": API, "cluster_addresses": [LINK] },
    });
    let (status, body) = admin.post("/cluster/join-tokens/signed", fake).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("ca_not_locked"))
    );

    let code = lock_ca(&env).await;
    let (status, body) = admin.post("/cluster/join-tokens", json!({})).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("ca_locked"))
    );
    // 잠그기 전에 만든 토큰은 까닭을 알리고 거절한다.
    let mut req = request(&old.token, "node2");
    req.csr_pem = orbivisor_peer::pki::node_key_and_csr().unwrap().1;
    let (status, body) = env.anonymous().post("/cluster/join", json!(req)).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("ca_locked"))
    );

    // admin만 만든다. 비밀과 확인 값은 저장소에 없다.
    let operator = env.user("op", "operator").await;
    let token = make_token(&admin, &code, "node2").await;
    for path in ["/cluster/ca/lock", "/cluster/join-tokens/node-id?name=x"] {
        assert_eq!(operator.get(path).await.0, StatusCode::FORBIDDEN);
    }
    let path = "/cluster/join-tokens/signed";
    assert_eq!(
        operator.post(path, token.body.clone()).await.0,
        StatusCode::FORBIDDEN
    );
    let mut bad = token.body.clone();
    bad["join"]["address"] = json!("no port");
    assert_eq!(admin.post(path, bad).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(
        admin.post(path, token.body.clone()).await.0,
        StatusCode::CREATED
    );
    let stored =
        serde_json::to_string(&env.cluster.get::<JoinTokenSpec>(token.id).unwrap()).unwrap();
    assert!(!stored.contains(&token.secret.check_value()));
    assert!(!stored.contains("PRIVATE KEY"));
}

/// 옛 판의 파서는 모르는 칸에서 멈춘다: 새 URL에는 `v=2`가 있어 비밀을 보내기 전에 거절한다.
#[test]
fn a_signed_url_has_a_field_old_nodes_refuse() {
    let url = JoinUrl {
        address: API.into(),
        token: TokenSecret::generate().token(Uuid::now_v7()).to_string(),
        ca_fingerprint: format!("sha256:{}", "0".repeat(64)),
    };
    assert!(url.to_string().ends_with("&v=2"));
    assert!(url.signed());
    assert_eq!(url.to_string().parse::<JoinUrl>().unwrap().token, url.token);
}
