//! 계획 143-5b: 취약점 권고 파일 — 서명 확인 뒤에만 가져오기(관리자·감사), 키 없음 409, 크기·서명 거절, 노드 구성 요소 판과
//! 대조. 시험 키는 ring Ed25519 고정 seed이고 API 상태의 `advisory_key`에 넣는다(저장소를 쓰지 않는다).

mod common;

use common::Env;
use orbivisor_types::advisory::{ADVISORIES_NAME, AdvisoriesSpec, MAX_BYTES};
use orbivisor_types::node::{NodeSpec, SECURITY_ADVISORIES};
use reqwest::StatusCode;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};

fn key() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[42u8; 32]).unwrap()
}

fn public() -> [u8; 32] {
    key().public_key().as_ref().try_into().unwrap()
}

fn signed(json: &str) -> Value {
    let msg = [b"orbivisor-advisories-v1\n".as_slice(), json.as_bytes()].concat();
    json!({ "json": json, "signature": hex::encode(key().sign(&msg).as_ref()) })
}

const FILE: &str = r#"{"generated_at":"2026-12-20T00:00:00Z","items":[
  {"id":"CVE-2026-0001","component":"qemu","affected":"<9.2.3","fixed":"9.2.3","severity":"high","summary":"virtio"},
  {"id":"CVE-2026-0002","component":"kernel","affected":">=6.0,<6.12.5","severity":"low","summary":"x"}
]}"#;

async fn with_key() -> Env {
    Env::start_with_state(|s| s.advisory_key = Some(public())).await
}

fn stored(env: &Env) -> Option<AdvisoriesSpec> {
    env.cluster
        .get_by_name::<AdvisoriesSpec>(ADVISORIES_NAME)
        .unwrap()
        .map(|a| a.spec)
}

/// 운영자는 가져오기·요약·대조 모두 403, 관리자는 가져오고 감사 기록에 개수·SHA-256이 남는다(파일 내용은 남지 않는다).
#[tokio::test]
async fn import_requires_admin_and_audits() {
    let env = with_key().await;
    let operator = env.user("op", "operator").await;
    let (status, _) = operator.post("/advisories", signed(FILE)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    for path in ["/advisories", "/advisories/findings"] {
        assert_eq!(operator.get(path).await.0, StatusCode::FORBIDDEN, "{path}");
    }
    assert!(stored(&env).is_none());

    let admin = env.admin().await;
    let (status, body) = admin.get("/advisories").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "key": true, "count": 0 }));
    let (status, body) = admin.post("/advisories", signed(FILE)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["count"], 2, "{body}");
    assert!(body["imported_at"].is_u64(), "{body}");
    assert_eq!(stored(&env).unwrap().json, FILE);

    env.state.audit.shutdown().await;
    let text = std::fs::read_to_string(env.dir.path().join("audit/audit.log")).unwrap();
    assert!(text.contains("advisories import count=2 sha256="), "{text}");
    assert!(!text.contains("CVE-2026-0001"), "{text}");
}

/// 서명이 틀리거나 크기를 넘으면 400이고 아무것도 쓰지 않는다.
#[tokio::test]
async fn bad_signature_and_too_large_write_nothing() {
    let env = with_key().await;
    let admin = env.admin().await;
    let mut body = signed(FILE);
    body["json"] = json!(FILE.replace("high", "low "));
    let (status, err) = admin.post("/advisories", body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    assert_eq!(err["code"], "bad_signature", "{err}");
    let big = format!("{{{}}}", " ".repeat(MAX_BYTES));
    let (status, err) = admin.post("/advisories", signed(&big)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    assert_eq!(err["code"], "advisories_too_large", "{err}");
    assert!(stored(&env).is_none());
}

/// 지금 둔 파일보다 일찍 만든 서명 파일은 409 `advisories_older`(새 권고를 덮어 숨기지 못하게). 같거나 새 파일은 된다.
#[tokio::test]
async fn older_file_is_refused() {
    let env = with_key().await;
    let admin = env.admin().await;
    assert_eq!(
        admin.post("/advisories", signed(FILE)).await.0,
        StatusCode::OK
    );
    let older = FILE.replace("2026-12-20T00:00:00Z", "2026-12-01T00:00:00Z");
    let older = older.replace(r#""severity":"high""#, r#""severity":"low""#);
    let (status, err) = admin.post("/advisories", signed(&older)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "advisories_older", "{err}");
    assert_eq!(stored(&env).unwrap().json, FILE);
    // 같은 파일을 다시, 새 파일은 된다.
    assert_eq!(
        admin.post("/advisories", signed(FILE)).await.0,
        StatusCode::OK
    );
    let newer = FILE.replace("2026-12-20T00:00:00Z", "2026-12-21T09:00:00+09:00");
    assert_eq!(
        admin.post("/advisories", signed(&newer)).await.0,
        StatusCode::OK
    );
    assert_eq!(stored(&env).unwrap().json, newer);
}

/// 이 노드에 확인 키가 없으면 409 `no_advisory_key`.
#[tokio::test]
async fn no_key_409() {
    let env = Env::start_with_state(|s| s.advisory_key = None).await;
    let admin = env.admin().await;
    let (status, err) = admin.post("/advisories", signed(FILE)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "no_advisory_key", "{err}");
    assert!(
        err["message"]
            .as_str()
            .unwrap()
            .contains("no advisory public key")
    );
    assert_eq!(admin.get("/advisories").await.1["key"], false);
}

/// 기능을 모르는 노드가 있으면 409 `cluster_upgrading`.
#[tokio::test]
async fn old_nodes_block_the_import() {
    let env = with_key().await;
    env.without_feature(SECURITY_ADVISORIES).await;
    let (status, err) = env.admin().await.post("/advisories", signed(FILE)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "cluster_upgrading", "{err}");
}

/// 노드가 알린 판과 맞춘 결과: 걸린 것만, 심각도 높은 것부터.
#[tokio::test]
async fn findings_per_node() {
    let env = with_key().await;
    let admin = env.admin().await;
    let (_, empty) = admin.get("/advisories/findings").await;
    assert_eq!(empty, json!({ "items": [] }));
    let mut node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    node.status.components = [("qemu", "9.2.0"), ("kernel", "6.12.0-55.el10")]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    env.cluster
        .update_status::<NodeSpec>(env.node, &node.status)
        .await
        .unwrap();
    assert_eq!(
        admin.post("/advisories", signed(FILE)).await.0,
        StatusCode::OK
    );
    let (status, f) = admin.get("/advisories/findings").await;
    assert_eq!(status, StatusCode::OK, "{f}");
    let items = f["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{f}");
    assert_eq!(items[0]["id"], "CVE-2026-0001");
    assert_eq!(items[0]["current"], "9.2.0");
    assert_eq!(items[0]["fixed"], "9.2.3");
    assert_eq!(items[1]["severity"], "low");
}
