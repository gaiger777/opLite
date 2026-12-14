//! 계획 105-3: 호스트 신뢰 — 리더의 challenge·판정([`HostTrustTicker`]를 시험이 시각을 주어 부른다), 승인·취소 API, 설정
//! `host_trust` 검사, enforce 배치 거르기(`node_untrusted`), 보안 기준 점검의 `node-trust`. 노드의 TPM은 ring P-256 키로
//! 서명한 가짜 quote를 시험이 노드 상태(`NodeStatus.attestation`)에 쓴다. 디스크 없는 VM이라 저장소를 쓰지 않는다.

mod common;

use std::collections::BTreeMap;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use common::{Client, Env, WAIT, vm_request};
use orbivisor_api::{HostTrustTicker, TrustTiming};
use orbivisor_types::attest::{hex, pcr_digest, public_key_pem, quote_bytes};
use orbivisor_types::host_trust::{
    DEFAULT_PCRS, NodeAttestation, NodeTrustSpec, NodeTrustStatus, TrustVerdict,
};
use orbivisor_types::node::{HOST_TRUST, NodeSecurity, NodeSpec, TpmInfo};
use orbivisor_types::vm::{VmPhase, VmSpec};
use reqwest::StatusCode;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use serde_json::{Value, json};

const MIN: i64 = 60_000;

/// 가짜 TPM: ring P-256 키로 quote에 서명한다.
struct Tpm {
    key: EcdsaKeyPair,
    rng: SystemRandom,
}

impl Tpm {
    fn new() -> Self {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
            .unwrap();
        Self { key, rng }
    }

    /// `nonce`에 답하는 맞는 quote(정책 PCR 0~7)
    fn quote(&self, nonce: &str, pcrs: &BTreeMap<u8, String>, at: i64) -> NodeAttestation {
        let digest = pcr_digest(pcrs, &DEFAULT_PCRS).unwrap();
        let bytes = quote_bytes(&unhex(nonce), &DEFAULT_PCRS, &digest);
        let sig = self.key.sign(&self.rng, &bytes).unwrap();
        NodeAttestation {
            ak_public: public_key_pem(self.key.public_key().as_ref()),
            nonce: nonce.into(),
            quote: STANDARD.encode(&bytes),
            signature: STANDARD.encode(sig.as_ref()),
            pcrs: pcrs.clone(),
            at,
        }
    }
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// PCR 0~7 값. `bump`의 PCR은 다른 값이다.
fn pcrs(bump: Option<u8>) -> BTreeMap<u8, String> {
    DEFAULT_PCRS
        .iter()
        .map(|p| {
            let seed = if Some(*p) == bump { 0xee } else { *p };
            (*p, hex(&[seed; 32]))
        })
        .collect()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// 이 노드가 기능 `host-trust`를 알리고 TPM 2.0·AK가 있는 것처럼
async fn tpm_node(env: &Env) {
    let mut node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    if !node.status.features.iter().any(|f| f == HOST_TRUST) {
        node.status.features.push(HOST_TRUST.into());
    }
    node.status.security = Some(NodeSecurity {
        tpm: Some(TpmInfo {
            present: true,
            version: Some("2.0".into()),
        }),
        attest_ready: Some(true),
        ..Default::default()
    });
    env.cluster
        .update_status::<NodeSpec>(env.node, &node.status)
        .await
        .unwrap();
}

/// 노드가 quote를 쓴다.
async fn answer(env: &Env, att: NodeAttestation) {
    let mut node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    node.status.attestation = Some(att);
    env.cluster
        .update_status::<NodeSpec>(env.node, &node.status)
        .await
        .unwrap();
}

fn trust(env: &Env) -> NodeTrustStatus {
    env.cluster
        .get::<NodeTrustSpec>(env.node)
        .unwrap()
        .expect("node trust")
        .status
}

fn nonce(env: &Env) -> String {
    trust(env).challenge.unwrap().nonce
}

fn ticker(env: &Env) -> HostTrustTicker {
    let mut t = HostTrustTicker::new(env.state.clone());
    t.timing = TrustTiming::default();
    t
}

async fn set_mode(admin: &Client, body: Value) -> (StatusCode, Value) {
    admin
        .patch("/settings", json!({ "host_trust": body }), None)
        .await
}

/// 켜진 모드·TPM 노드·첫 challenge까지
async fn setup(mode: &str) -> (Env, Client, HostTrustTicker, i64) {
    let env = Env::start().await;
    let admin = env.admin().await;
    tpm_node(&env).await;
    let (status, body) = set_mode(&admin, json!({ "mode": mode, "force": true })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ticker = ticker(&env);
    let base = now_ms();
    assert!(ticker.tick_at(base).await);
    (env, admin, ticker, base)
}

/// challenge → quote → unapproved → 승인(400·403·200) → trusted → PCR 바뀜 → untrusted·차이 표 → 되돌림 → trusted →
/// 취소 → unapproved
#[tokio::test]
async fn challenge_quote_approve_and_revoke() {
    let (env, admin, ticker, base) = setup("audit").await;
    let tpm = Tpm::new();
    let first = trust(&env);
    assert_eq!(first.verdict, TrustVerdict::Unknown);
    let challenge = first.challenge.clone().unwrap();
    assert_eq!(challenge.nonce.len(), 64);
    assert_eq!(challenge.issued_at, base);
    // 답을 기다리는 동안 쓰지 않는다.
    assert!(!ticker.tick_at(base + MIN).await);
    let (status, view) = admin.get("/nodes/node1/trust").await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["verdict"], "unknown", "{view}");
    assert_eq!(view["mode"], "audit", "{view}");
    assert_eq!(view["pcrs"].as_array().unwrap().len(), 8, "{view}");

    // 답이 없으면 승인할 것이 없다.
    let (status, err) = admin
        .post("/nodes/node1/trust/approve", json!({ "confirm": "node1" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "no_fresh_quote", "{err}");

    answer(&env, tpm.quote(&challenge.nonce, &pcrs(None), base + 1000)).await;
    assert!(ticker.tick_at(base + MIN).await);
    let t = trust(&env);
    assert_eq!(t.verdict, TrustVerdict::Unapproved, "{t:?}");
    assert_eq!(t.last_quote_at, Some(base + 1000));
    assert_eq!(t.checked_at, Some(base + MIN));
    // 바뀐 것이 없으면 쓰지 않는다.
    assert!(!ticker.tick_at(base + 2 * MIN).await);

    let (status, err) = admin
        .post("/nodes/node1/trust/approve", json!({ "confirm": "node2" }))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    assert_eq!(err["code"], "confirm_mismatch", "{err}");
    let operator = env.user("op", "operator").await;
    let (status, err) = operator
        .post("/nodes/node1/trust/approve", json!({ "confirm": "node1" }))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{err}");
    let (status, view) = operator.get("/nodes/node1/trust").await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let (status, err) = operator.delete("/nodes/node1/trust/approve").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{err}");

    let (status, view) = admin
        .post("/nodes/node1/trust/approve", json!({ "confirm": "node1" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["verdict"], "trusted", "{view}");
    assert_eq!(view["approved"]["approved_by"], "admin", "{view}");
    assert_eq!(
        view["approved"]["ak_fingerprint"], view["ak_fingerprint"],
        "{view}"
    );
    assert!(
        view["pcrs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["changed"] == false),
        "{view}"
    );
    let approved = env
        .cluster
        .get::<NodeTrustSpec>(env.node)
        .unwrap()
        .unwrap()
        .spec
        .approved
        .unwrap();
    assert_eq!(approved.pcrs, pcrs(None));

    // 10분 뒤 새 challenge. 답을 기다리는 동안은 trusted 그대로다.
    assert!(ticker.tick_at(base + 10 * MIN).await);
    let second = nonce(&env);
    assert_ne!(second, challenge.nonce);
    assert_eq!(trust(&env).verdict, TrustVerdict::Trusted);
    // PCR 4가 바뀐 답 → untrusted와 차이 표
    answer(
        &env,
        tpm.quote(&second, &pcrs(Some(4)), base + 10 * MIN + 500),
    )
    .await;
    assert!(ticker.tick_at(base + 11 * MIN).await);
    let t = trust(&env);
    assert_eq!(t.verdict, TrustVerdict::Untrusted, "{t:?}");
    assert_eq!(t.changed_pcrs, vec![4]);
    let (_, view) = admin.get("/nodes/node1/trust").await;
    assert_eq!(view["changed_pcrs"], json!([4]), "{view}");
    let row4 = &view["pcrs"][4];
    assert_eq!(row4["index"], 4, "{view}");
    assert_eq!(row4["changed"], true, "{view}");
    assert_ne!(row4["approved"], row4["current"], "{view}");
    assert_eq!(view["pcrs"][3]["changed"], false, "{view}");
    // 목록에도 나온다.
    let (status, list) = admin.get("/node-trust").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["mode"], "audit", "{list}");
    assert_eq!(list["items"][0]["verdict"], "untrusted", "{list}");

    // 다른 키(TPM 바뀜)는 승인한 값과 같아도 untrusted
    let other = Tpm::new();
    answer(&env, other.quote(&second, &pcrs(None), base + 11 * MIN)).await;
    assert!(ticker.tick_at(base + 12 * MIN).await);
    let t = trust(&env);
    assert_eq!(t.verdict, TrustVerdict::Untrusted);
    assert_eq!(t.reason.as_deref(), Some("TPM key changed"));

    // 승인한 값으로 돌아오면 trusted
    answer(&env, tpm.quote(&second, &pcrs(None), base + 12 * MIN)).await;
    assert!(ticker.tick_at(base + 13 * MIN).await);
    assert_eq!(trust(&env).verdict, TrustVerdict::Trusted);

    // 취소 → unapproved(곧바로)
    let (status, body) = admin.delete("/nodes/node1/trust/approve").await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let t = trust(&env);
    assert_eq!(t.verdict, TrustVerdict::Unapproved, "{t:?}");
    assert!(
        env.cluster
            .get::<NodeTrustSpec>(env.node)
            .unwrap()
            .unwrap()
            .spec
            .approved
            .is_none()
    );
    // 다시 취소해도 그대로 204
    let (status, _) = admin.delete("/nodes/node1/trust/approve").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
}

/// 최신 challenge에 답이 없으면 기다린 뒤 unknown — trusted는 마지막 판정부터 15분까지 둔다. TPM이 없으면 unavailable.
/// 모드가 off면 리더가 아무것도 하지 않는다.
#[tokio::test]
async fn stale_answers_become_unknown_after_the_grace() {
    let (env, admin, ticker, base) = setup("audit").await;
    let tpm = Tpm::new();
    answer(&env, tpm.quote(&nonce(&env), &pcrs(None), base)).await;
    let (status, view) = admin
        .post("/nodes/node1/trust/approve", json!({ "confirm": "node1" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(trust(&env).verdict, TrustVerdict::Trusted);
    // 10분: 새 challenge, 노드는 답하지 않는다.
    assert!(ticker.tick_at(base + 10 * MIN).await);
    assert!(!ticker.tick_at(base + 13 * MIN).await);
    assert_eq!(trust(&env).verdict, TrustVerdict::Trusted);
    assert!(ticker.tick_at(base + 16 * MIN).await);
    let t = trust(&env);
    assert_eq!(t.verdict, TrustVerdict::Unknown);
    assert_eq!(
        t.reason.as_deref(),
        Some("no quote for the latest challenge")
    );

    // 지난 challenge에 답한 quote는 unknown 그대로(검증하지 않는다).
    answer(&env, tpm.quote(&"cd".repeat(32), &pcrs(None), base)).await;
    assert!(!ticker.tick_at(base + 17 * MIN).await);

    // TPM이 없다고 알리면 unavailable
    let mut node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    node.status.security = Some(NodeSecurity {
        tpm: Some(TpmInfo {
            present: false,
            version: None,
        }),
        ..Default::default()
    });
    env.cluster
        .update_status::<NodeSpec>(env.node, &node.status)
        .await
        .unwrap();
    assert!(ticker.tick_at(base + 18 * MIN).await);
    let t = trust(&env);
    assert_eq!(t.verdict, TrustVerdict::Unavailable);
    assert_eq!(t.reason.as_deref(), Some("the node has no TPM"));

    // off: 새 challenge도 쓰지 않는다.
    let (status, body) = set_mode(&admin, json!({ "mode": "off" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!ticker.tick_at(base + 60 * MIN).await);
}

/// 설정: PCR 400, 기능 `host-trust`가 없는 노드 409, enforce는 VM이 도는 신뢰되지 않은 노드가 있으면 400
/// `untrusted_nodes`(노드 목록) — `force`면 받는다. 바꿈은 설정에 남고 PCR을 빼면 지금 값이다.
#[tokio::test]
async fn settings_are_checked() {
    let env = Env::start().await;
    let admin = env.admin().await;
    for pcrs in [json!([]), json!([24]), json!([4, 4])] {
        let (status, err) = set_mode(&admin, json!({ "mode": "audit", "pcrs": pcrs })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
        assert_eq!(err["code"], "invalid_request", "{err}");
    }
    // 이 노드는 아직 `host-trust`를 알리지 않는다(105-2 전 FEATURES).
    env.without_feature(HOST_TRUST).await;
    let (status, err) = set_mode(&admin, json!({ "mode": "audit" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "feature_unavailable", "{err}");
    let (status, body) = set_mode(&admin, json!({ "mode": "off", "pcrs": [0, 7] })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["spec"]["host_trust"],
        json!({ "mode": "off", "pcrs": [0, 7] })
    );

    tpm_node(&env).await;
    let (status, body) = set_mode(&admin, json!({ "mode": "audit" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["spec"]["host_trust"],
        json!({ "mode": "audit", "pcrs": [0, 7] })
    );
    // VM이 도는 노드가 신뢰되지 않았으면 enforce는 force가 있어야 한다.
    let mut req = vm_request("web");
    req["spec"]["power"] = json!("running");
    let (status, vm) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let deadline = tokio::time::Instant::now() + WAIT;
    while env
        .cluster
        .get_by_name::<VmSpec>("web")
        .unwrap()
        .unwrap()
        .status
        .phase
        != VmPhase::Running
    {
        assert!(tokio::time::Instant::now() < deadline, "the VM never ran");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (status, err) = set_mode(&admin, json!({ "mode": "enforce" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    assert_eq!(err["code"], "untrusted_nodes", "{err}");
    assert_eq!(err["details"]["nodes"][0]["name"], "node1", "{err}");
    assert!(
        err["details"]["nodes"][0]["reason"]
            .as_str()
            .unwrap()
            .starts_with("unknown"),
        "{err}"
    );
    let (status, body) = set_mode(&admin, json!({ "mode": "enforce", "force": true })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["spec"]["host_trust"]["mode"], "enforce", "{body}");
    // 이미 도는 VM은 그대로다.
    assert_eq!(
        env.cluster
            .get_by_name::<VmSpec>("web")
            .unwrap()
            .unwrap()
            .status
            .phase,
        VmPhase::Running
    );
    let (status, body) = set_mode(&admin, json!({ "mode": "off", "pcrs": DEFAULT_PCRS })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["spec"].get("host_trust").is_none(), "{body}");
}

/// enforce: 신뢰되지 않은 노드에는 VM을 놓지 않고(409 `no_node`, 까닭 `node_untrusted`) — 노드를 정해도 — 승인한 뒤에는
/// 놓는다. audit는 거르지 않는다.
#[tokio::test]
async fn enforce_keeps_vms_off_untrusted_nodes() {
    let (env, admin, ticker, base) = setup("enforce").await;
    let running = |name: &str, node: bool| {
        let mut req = vm_request(name);
        req["spec"]["power"] = json!("running");
        if node {
            req["spec"]["node"] = json!(env.node);
        }
        req
    };
    let (status, err) = admin.post("/vms", running("a", false)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "no_node", "{err}");
    let why = err["details"]["nodes"]["node1"]
        .as_str()
        .unwrap_or_default();
    assert!(why.contains("node_untrusted"), "{err}");
    assert!(why.contains("is not trusted: unknown"), "{err}");
    let (status, err) = admin.post("/vms", running("b", true)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "no_node", "{err}");
    assert!(
        err["message"].as_str().unwrap().contains("node_untrusted"),
        "{err}"
    );
    // 꺼진 VM은 만들 수 있다.
    let (status, vm) = admin.post("/vms", vm_request("c")).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");

    let tpm = Tpm::new();
    answer(&env, tpm.quote(&nonce(&env), &pcrs(None), base)).await;
    assert!(ticker.tick_at(base + MIN).await);
    let (status, view) = admin
        .post("/nodes/node1/trust/approve", json!({ "confirm": "node1" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let (status, vm) = admin.post("/vms", running("a", false)).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
    let (status, vm) = admin.post("/vms", running("b", true)).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");

    // audit는 거르지 않는다.
    let (status, _) = admin.delete("/nodes/node1/trust/approve").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = set_mode(&admin, json!({ "mode": "audit" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, vm) = admin.post("/vms", running("d", false)).await;
    assert_eq!(status, StatusCode::CREATED, "{vm}");
}

/// 보안 기준 점검의 `node-trust`는 판정을 따른다(모드 off면 모름).
#[tokio::test]
async fn the_baseline_shows_the_trust_verdict() {
    let (env, admin, ticker, base) = setup("audit").await;
    let result = |baseline: &Value| {
        baseline["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["check"] == "node-trust" && i["target"]["name"] == "node1")
            .unwrap()["result"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let tpm = Tpm::new();
    answer(&env, tpm.quote(&nonce(&env), &pcrs(None), base)).await;
    assert!(ticker.tick_at(base + MIN).await);
    let (_, baseline) = admin.get("/security-baseline").await;
    assert_eq!(result(&baseline), "fail", "{baseline}");
    let (status, _) = admin
        .post("/nodes/node1/trust/approve", json!({ "confirm": "node1" }))
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, baseline) = admin.get("/security-baseline").await;
    assert_eq!(result(&baseline), "pass", "{baseline}");
    let (status, _) = set_mode(&admin, json!({ "mode": "off" })).await;
    assert_eq!(status, StatusCode::OK);
    let (_, baseline) = admin.get("/security-baseline").await;
    assert_eq!(result(&baseline), "unknown", "{baseline}");
}

/// 지운 노드의 `NodeTrust`도 지운다.
#[tokio::test]
async fn deleting_a_node_deletes_its_trust() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let mut gone: orbivisor_types::node::Node = orbivisor_types::resource::Resource::new(
        "gone",
        env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap().spec,
    );
    gone.status.online = false;
    env.cluster.create(&gone).await.unwrap();
    let mut t: orbivisor_types::host_trust::NodeTrust =
        orbivisor_types::resource::Resource::new("gone", NodeTrustSpec::default());
    t.id = gone.id;
    env.cluster.create(&t).await.unwrap();
    let (status, body) = admin.delete("/nodes/gone").await;
    assert!(status.is_success(), "{status} {body}");
    assert!(env.cluster.get::<NodeTrustSpec>(gone.id).unwrap().is_none());
    // 모르는 노드
    let (status, _) = admin.get("/nodes/gone/trust").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
