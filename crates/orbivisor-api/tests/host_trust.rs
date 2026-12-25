//! 계획 105-3: 호스트 신뢰 — 리더의 challenge·판정([`HostTrustTicker`]를 시험이 시각을 주어 부른다), 승인·취소 API, 설정
//! `host_trust` 검사, enforce 배치 거르기(`node_untrusted`), 보안 기준 점검의 `node-trust`. 노드의 TPM은 ring P-256 키로
//! 서명한 가짜 quote를 시험이 노드 상태(`NodeStatus.attestation`)에 쓴다. 디스크 없는 VM이라 저장소를 쓰지 않는다.

mod common;

use std::collections::BTreeMap;
use std::time::Duration;

use aes::cipher::{BlockEncrypt, KeyInit};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use common::{Client, Env, WAIT, vm_request};
use orbivisor_api::{HostTrustTicker, TrustTiming};
use orbivisor_types::attest::{hex, pcr_digest, public_key_pem, quote_bytes};
use orbivisor_types::host_trust::{
    Credential, DEFAULT_PCRS, NodeAttestation, NodeTrustSpec, NodeTrustStatus, TpmIdentity,
    TrustVerdict,
};
use orbivisor_types::node::{HOST_TRUST, NodeSecurity, NodeSpec, TpmInfo};
use orbivisor_types::vm::{VmPhase, VmSpec};
use reqwest::StatusCode;
use ring::digest::{SHA256, digest};
use ring::hmac;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use serde_json::{Value, json};

const MIN: i64 = 60_000;

/// 가짜 TPM: ring P-256 키로 quote에 서명한다.
struct Tpm {
    key: EcdsaKeyPair,
    rng: SystemRandom,
    /// EK 인증서(base64 DER)
    cert: Option<String>,
}

impl Tpm {
    fn new() -> Self {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
            .unwrap();
        Self {
            key,
            rng,
            cert: None,
        }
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
            identity: Some(self.identity()),
            activation: None,
        }
    }

    /// AK의 `TPMT_PUBLIC`(tpm2_createak와 같은 속성)과 EK(개인 키 1 — 점 G)
    fn identity(&self) -> TpmIdentity {
        let point = self.key.public_key().as_ref();
        let mut area = unhex("0023000b00050072000000100018000b00030010");
        for half in point[1..].chunks(32) {
            area.extend([0, 32]);
            area.extend(half);
        }
        TpmIdentity {
            ak_area: STANDARD.encode(area),
            ek_public: public_key_pem(&unhex(G)),
            ek_cert: self.cert.clone(),
        }
    }

    /// 리더의 비밀을 푼다(`TPM2_ActivateCredential`). EK의 개인 키가 1이라 ECDH의 Z는 상대 점의 x다.
    fn activate(&self, credential: &Credential) -> String {
        let area = STANDARD.decode(self.identity().ak_area).unwrap();
        let mut name = vec![0x00, 0x0b];
        name.extend(digest(&SHA256, &area).as_ref());
        let blob = STANDARD.decode(&credential.blob).unwrap();
        // 머리 8, 객체 길이 2, HMAC 2+32, 잠긴 값 34, 점: 길이 2, x 2+32, y 2+32
        assert_eq!(blob.len(), 8 + 2 + 34 + 34 + 2 + 34 + 34);
        let (locked, x) = (&blob[44..78], &blob[82..114]);
        let g = unhex(G);
        let mut seed = unhex("00000001");
        seed.extend(x);
        seed.extend(b"IDENTITY\0");
        seed.extend(x);
        seed.extend(&g[1..33]);
        let seed = digest(&SHA256, &seed);
        let mut info = unhex("00000001");
        info.extend(b"STORAGE\0");
        info.extend(&name);
        info.extend(128u32.to_be_bytes());
        let key = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, seed.as_ref()), &info);
        let cipher = aes::Aes128::new_from_slice(&key.as_ref()[..16]).unwrap();
        let mut feedback = [0u8; 16];
        let mut plain = Vec::new();
        for chunk in locked.chunks(16) {
            let mut stream = feedback.into();
            cipher.encrypt_block(&mut stream);
            plain.extend(chunk.iter().zip(stream).map(|(c, s)| c ^ s));
            feedback[..chunk.len()].copy_from_slice(chunk);
        }
        hex(&plain[2..])
    }
}

/// P-256 기저점(비압축)
const G: &str = "046b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c2964fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5";

/// 최신 challenge에 답하고 키를 증명한다: quote → 리더의 비밀 → 푼 답.
async fn enroll(env: &Env, ticker: &HostTrustTicker, tpm: &Tpm, at: i64) {
    let mut att = tpm.quote(&nonce(env), &pcrs(None), at);
    answer(env, att.clone()).await;
    ticker.tick_at(at).await;
    if let Some(credential) = trust(env).credential {
        att.activation = Some(tpm.activate(&credential));
        answer(env, att).await;
        ticker.tick_at(at).await;
    }
    assert!(trust(env).proven.is_some(), "{:?}", trust(env));
}

async fn approve(admin: &Client, accept: bool) -> (StatusCode, Value) {
    let body = json!({ "confirm": "node1", "accept_unverified_tpm": accept });
    admin.post("/nodes/node1/trust/approve", body).await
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

    enroll(&env, &ticker, &tpm, base + 2 * MIN).await;
    let (status, view) = approve(&admin, true).await;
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
    enroll(&env, &ticker, &tpm, base).await;
    let (status, view) = approve(&admin, true).await;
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
    enroll(&env, &ticker, &tpm, base + MIN).await;
    let (status, view) = approve(&admin, true).await;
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
    enroll(&env, &ticker, &tpm, base + MIN).await;
    let (status, _) = approve(&admin, true).await;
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

/// 이 노드의 `NodeTrust`를 바꾼다(계획 168 앞의 기록을 흉내 낸다).
async fn legacy_approval(env: &Env, tpm: &Tpm) {
    let t = env.cluster.get::<NodeTrustSpec>(env.node).unwrap().unwrap();
    let spec = NodeTrustSpec {
        approved: Some(orbivisor_types::host_trust::TrustApproval {
            ak_public: public_key_pem(tpm.key.public_key().as_ref()),
            pcrs: pcrs(None),
            approved_at: 1,
            approved_by: "admin".into(),
            ek: None,
        }),
        approved_files: Vec::new(),
    };
    env.cluster
        .update_spec(t.id, Some(t.revision), t.labels.clone(), &spec)
        .await
        .unwrap();
}

/// 오래된 challenge에 답한 quote로는 승인하지 않는다(모드를 껐다 켜면 옛 quote와 증명이 남아 있다). 새 challenge에 답하면 된다.
#[tokio::test]
async fn an_old_quote_is_not_approved() {
    let (env, admin, ticker, base) = setup("audit").await;
    let tpm = Tpm::new();
    enroll(&env, &ticker, &tpm, base).await;
    let mut status = trust(&env);
    status.challenge.as_mut().unwrap().issued_at = base - 13 * MIN;
    env.cluster
        .update_status::<NodeTrustSpec>(env.node, &status)
        .await
        .unwrap();
    let (code, err) = approve(&admin, true).await;
    assert_eq!(code, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "no_fresh_quote", "{err}");

    assert!(ticker.tick_at(base).await);
    enroll(&env, &ticker, &tpm, base).await;
    let (code, view) = approve(&admin, true).await;
    assert_eq!(code, StatusCode::OK, "{view}");
}

/// 계획 168: 키가 증명되기 전에는 승인하지 않는다. 증명 뒤에도 제조사를 모르면 받아들여야 승인된다. 비밀은 저장하지 않고 증명 뒤
/// 지운다.
#[tokio::test]
async fn approval_needs_a_proven_key_and_an_accepted_tpm() {
    let (env, admin, ticker, base) = setup("audit").await;
    let tpm = Tpm::new();
    let mut att = tpm.quote(&nonce(&env), &pcrs(None), base);

    // 소프트웨어 키: 신원을 알리지 않거나, restricted 키가 아니다.
    let mut fake = att.clone();
    fake.identity = None;
    answer(&env, fake).await;
    ticker.tick_at(base).await;
    let (status, err) = approve(&admin, true).await;
    assert_eq!(
        (status, &err["code"]),
        (StatusCode::CONFLICT, &json!("key_not_proven")),
        "{err}"
    );
    let mut fake = att.clone();
    let id = fake.identity.as_mut().unwrap();
    let mut area = STANDARD.decode(&id.ak_area).unwrap();
    area[5] &= !1; // restricted
    id.ak_area = STANDARD.encode(area);
    answer(&env, fake).await;
    ticker.tick_at(base).await;
    assert!(trust(&env).credential.is_none());
    let (_, err) = approve(&admin, true).await;
    assert_eq!(err["code"], "key_not_proven", "{err}");
    assert!(
        err["message"].as_str().unwrap().contains("restricted"),
        "{err}"
    );

    // 비밀을 받고 틀린 답·답 없음
    answer(&env, att.clone()).await;
    assert!(ticker.tick_at(base).await);
    let credential = trust(&env).credential.unwrap();
    for wrong in [
        None,
        Some("00".repeat(32)),
        Some(credential.secret_sha256.clone()),
    ] {
        att.activation = wrong;
        answer(&env, att.clone()).await;
        ticker.tick_at(base).await;
        assert!(trust(&env).proven.is_none());
        assert_eq!(trust(&env).credential.as_ref(), Some(&credential));
        let (_, err) = approve(&admin, true).await;
        assert_eq!(err["code"], "key_not_proven", "{err}");
    }
    // 다음 challenge에는 새 비밀이라 앞 비밀의 답은 쓸모가 없다.
    let old = tpm.activate(&credential);
    assert!(ticker.tick_at(base + 10 * MIN).await);
    assert!(trust(&env).credential.is_none());
    let mut late = tpm.quote(&nonce(&env), &pcrs(None), base);
    late.activation = Some(old);
    answer(&env, late).await;
    ticker.tick_at(base + 10 * MIN).await;
    ticker.tick_at(base + 10 * MIN).await;
    assert!(trust(&env).proven.is_none());
    assert_ne!(trust(&env).credential.as_ref(), Some(&credential));

    enroll(&env, &ticker, &tpm, base + 11 * MIN).await;
    assert!(trust(&env).credential.is_none());
    let (_, view) = admin.get("/nodes/node1/trust").await;
    assert_eq!(view["key_proven"], true, "{view}");
    assert_eq!(view["tpm_verified"], false, "{view}");
    let (status, err) = approve(&admin, false).await;
    assert_eq!(
        (status, &err["code"]),
        (StatusCode::CONFLICT, &json!("tpm_unverified")),
        "{err}"
    );
    assert!(
        err["details"]["reason"]
            .as_str()
            .unwrap()
            .contains("no TPM manufacturer CA"),
        "{err}"
    );
    let (status, view) = approve(&admin, true).await;
    assert_eq!(
        (status, &view["verdict"]),
        (StatusCode::OK, &json!("trusted")),
        "{view}"
    );
}

/// 계획 168: 설정의 CA로 이어지는 EK 인증서면 묻지 않고 승인한다. 필수로 켜면 확인되지 않은 TPM은 받아들여도 승인하지 않는다.
#[tokio::test]
async fn manufacturer_certificates_are_checked_against_the_settings() {
    use rcgen::{
        BasicConstraints, CertificateParams, CertifiedIssuer, ExtendedKeyUsagePurpose, IsCa,
        KeyPair as CertKey, SubjectPublicKeyInfo,
    };
    let mut p = CertificateParams::new(vec![]).unwrap();
    p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca = CertifiedIssuer::self_signed(p, CertKey::generate().unwrap()).unwrap();
    let mut p = CertificateParams::new(vec![]).unwrap();
    p.extended_key_usages = vec![ExtendedKeyUsagePurpose::Other(vec![2, 23, 133, 8, 1])];
    let ek = SubjectPublicKeyInfo::from_pem(&public_key_pem(&unhex(G))).unwrap();
    let cert = p.signed_by(&ek, &ca).unwrap();

    let (env, admin, ticker, base) = setup("audit").await;
    let bad = |body: Value| {
        let admin = &admin;
        async move { set_mode(admin, body).await }
    };
    let (status, err) = bad(json!({ "mode": "audit", "require_tpm_cert": true })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    let (status, err) = bad(json!({ "mode": "audit", "tpm_ca_pem": cert.pem() })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    let body = json!({ "mode": "audit", "tpm_ca_pem": ca.pem(), "require_tpm_cert": true });
    let (status, body) = set_mode(&admin, body).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let mut tpm = Tpm::new();
    enroll(&env, &ticker, &tpm, base).await;
    let (status, err) = approve(&admin, true).await;
    assert_eq!(
        (status, &err["code"]),
        (StatusCode::CONFLICT, &json!("tpm_cert_required")),
        "{err}"
    );
    // 인증서를 알리는 것만으로는 증명된 EK가 바뀌지 않는다.
    tpm.cert = Some(STANDARD.encode(cert.der()));
    answer(&env, tpm.quote(&nonce(&env), &pcrs(None), base)).await;
    let (_, view) = admin.get("/nodes/node1/trust").await;
    assert_eq!(view["tpm_verified"], true, "{view}");
    assert!(view.get("tpm_unverified_reason").is_none(), "{view}");
    let (status, view) = approve(&admin, false).await;
    assert_eq!(status, StatusCode::OK, "{view}");

    // 모드만 바꾸면 CA·필수는 그대로고, 빈 글이면 지운다.
    let (_, body) = set_mode(&admin, json!({ "mode": "audit" })).await;
    assert_eq!(
        body["spec"]["host_trust"]["require_tpm_cert"], true,
        "{body}"
    );
    let clear = json!({ "mode": "audit", "tpm_ca_pem": "" });
    let (status, err) = set_mode(&admin, clear).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    let clear = json!({ "mode": "audit", "tpm_ca_pem": "", "require_tpm_cert": false });
    let (status, body) = set_mode(&admin, clear).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["spec"]["host_trust"].get("tpm_ca_pem").is_none(),
        "{body}"
    );
    // CA를 지워도 이미 한 승인은 그대로다.
    assert_eq!(trust(&env).verdict, TrustVerdict::Trusted);
}

/// 계획 168: 앞서 승인한 노드는 관리자 없이 증명한다. 증명하지 못하면 24시간까지 판정을 두고, 그 뒤 untrusted다.
#[tokio::test]
async fn nodes_approved_before_must_prove_their_key_within_a_day() {
    const DAY: i64 = 24 * 60 * MIN;
    let (env, _admin, ticker, base) = setup("audit").await;
    let tpm = Tpm::new();
    legacy_approval(&env, &tpm).await;
    let old_node = |at: i64| {
        let mut att = tpm.quote(&nonce(&env), &pcrs(None), at);
        att.identity = None;
        att
    };
    answer(&env, old_node(base)).await;
    ticker.tick_at(base).await;
    assert_eq!(trust(&env).verdict, TrustVerdict::Trusted);
    assert_eq!(trust(&env).unproven_since, Some(base));
    ticker.tick_at(base + DAY - MIN).await;
    answer(&env, old_node(base + DAY - MIN)).await;
    ticker.tick_at(base + DAY - MIN).await;
    assert_eq!(trust(&env).verdict, TrustVerdict::Trusted);
    assert!(ticker.tick_at(base + DAY).await);
    let t = trust(&env);
    assert_eq!(t.verdict, TrustVerdict::Untrusted);
    assert!(t.reason.unwrap().contains("not proven"));
    // 판정이 같으면 쓰지 않는다.
    assert!(!ticker.tick_at(base + DAY + MIN).await);
    // 증명하면 승인 없이 되돌아온다.
    enroll(&env, &ticker, &tpm, base + DAY + 2 * MIN).await;
    assert_eq!(trust(&env).verdict, TrustVerdict::Trusted);
    assert_eq!(trust(&env).unproven_since, None);
}

/// 계획 168: 다른 노드가 승인받은 TPM은 승인하지 않는다. 기능을 모르는 노드(위트니스 포함)가 있으면 승인·CA 설정을 받지 않는다.
#[tokio::test]
async fn a_tpm_serves_one_node_and_old_nodes_block_approval() {
    let (env, admin, ticker, base) = setup("audit").await;
    let tpm = Tpm::new();
    enroll(&env, &ticker, &tpm, base).await;
    let mut twin: orbivisor_types::host_trust::NodeTrust =
        orbivisor_types::resource::Resource::new("twin", NodeTrustSpec::default());
    twin.spec.approved = Some(orbivisor_types::host_trust::TrustApproval {
        ak_public: public_key_pem(Tpm::new().key.public_key().as_ref()),
        pcrs: pcrs(None),
        approved_at: 1,
        approved_by: "admin".into(),
        ek: trust(&env).proven.map(|p| p.ek),
    });
    env.cluster.create(&twin).await.unwrap();
    let (status, err) = approve(&admin, true).await;
    assert_eq!(
        (status, &err["code"]),
        (StatusCode::CONFLICT, &json!("tpm_in_use")),
        "{err}"
    );
    env.cluster
        .delete::<NodeTrustSpec>(twin.id, None)
        .await
        .unwrap();

    let mut witness: orbivisor_types::node::Node = orbivisor_types::resource::Resource::new(
        "witness",
        env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap().spec,
    );
    witness.spec.witness = true;
    env.cluster.create(&witness).await.unwrap();
    let (status, err) = approve(&admin, true).await;
    assert_eq!(
        (status, &err["code"]),
        (StatusCode::CONFLICT, &json!("feature_unavailable")),
        "{err}"
    );
    env.cluster
        .delete::<NodeSpec>(witness.id, None)
        .await
        .unwrap();
    let (status, view) = approve(&admin, true).await;
    assert_eq!(status, StatusCode::OK, "{view}");
}

/// 계획 170: 실행 파일 감시의 설정 검사(키 꼴·옛 노드), 파일 승인·거두기, TPM 승인과 서로 지우지 않음, 권한, 한도
#[tokio::test]
async fn executables_are_approved_by_hash() {
    let (env, admin, ticker, base) = setup("audit").await;
    let key = "ab".repeat(20);
    let watch = |keys: Value| json!({ "mode": "audit", "exec_watch_keys": keys });
    let (status, err) = set_mode(&admin, watch(json!(["6fedfc85"]))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    // 옛 노드가 있으면 켜지도 승인하지도 못한다. 끄기는 된다.
    let features = |on: bool| {
        let cluster = env.cluster.clone();
        let id = env.node;
        async move {
            let mut status = cluster.get::<NodeSpec>(id).unwrap().unwrap().status;
            status.features.retain(|f| f != "exec-watch");
            if on {
                status.features.push("exec-watch".into());
            }
            cluster
                .update_status::<NodeSpec>(id, &status)
                .await
                .unwrap();
        }
    };
    let file = |hash: &str, path: &str| json!({ "sha256": hash, "path": path });
    let (a, b) = ("aa".repeat(32), "bb".repeat(32));
    let body = json!({ "files": [file(&a, "/opt/a\nb"), file(&b.to_uppercase(), "/opt/b")] });
    features(false).await;
    let (status, err) = set_mode(&admin, watch(json!([key]))).await;
    assert_eq!(
        (status, &err["code"]),
        (StatusCode::CONFLICT, &json!("feature_unavailable"))
    );
    let (status, err) = admin.post("/nodes/node1/trust/files", body.clone()).await;
    assert_eq!(
        (status, &err["code"]),
        (StatusCode::CONFLICT, &json!("feature_unavailable"))
    );
    let (status, _) = set_mode(&admin, watch(json!([]))).await;
    assert_eq!(status, StatusCode::OK);
    features(true).await;
    let (status, set) = set_mode(&admin, watch(json!([key]))).await;
    assert_eq!(status, StatusCode::OK, "{set}");
    assert_eq!(set["spec"]["host_trust"]["exec_watch_keys"], json!([key]));
    // 칸을 빼면 그대로다.
    let (_, set) = set_mode(&admin, json!({ "mode": "audit" })).await;
    assert_eq!(set["spec"]["host_trust"]["exec_watch_keys"], json!([key]));

    let operator = env.user("op", "operator").await;
    let (status, _) = operator
        .post("/nodes/node1/trust/files", body.clone())
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = operator
        .delete(&format!("/nodes/node1/trust/files/{a}"))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    for bad in [json!([]), json!([file("xyz", "/x")])] {
        let (status, err) = admin
            .post("/nodes/node1/trust/files", json!({ "files": bad }))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    }
    let (status, view) = admin.post("/nodes/node1/trust/files", body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let files = view["approved_files"].as_array().unwrap().clone();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0]["path"], "/opt/a\\u{a}b");
    assert_eq!(files[1]["sha256"], json!(b));
    assert_eq!(files[1]["approved_by"], "admin");
    // 다시 승인해도 늘지 않는다.
    let mut all = body.clone();
    all["all_nodes"] = json!(true);
    let (_, view) = admin.post("/nodes/node1/trust/files", all).await;
    assert_eq!(view["approved_files"], json!(files));

    // TPM 승인과 거두기는 파일 승인을 지우지 않는다. 거꾸로도.
    enroll(&env, &ticker, &Tpm::new(), base + MIN).await;
    let (status, view) = approve(&admin, true).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["approved_files"], json!(files));
    let (status, _) = admin
        .delete(&format!("/nodes/node1/trust/files/{}", a.to_uppercase()))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, view) = admin.get("/nodes/node1/trust").await;
    assert_eq!(view["approved_files"], json!([files[1]]));
    assert_eq!(view["verdict"], "trusted", "{view}");
    let (status, _) = admin.delete("/nodes/node1/trust/approve").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, view) = admin.get("/nodes/node1/trust").await;
    assert_eq!(view["approved_files"], json!([files[1]]));

    let many: Vec<Value> = (0..4096)
        .map(|i| file(&format!("{i:064x}"), "/x"))
        .collect();
    let (status, err) = admin
        .post("/nodes/node1/trust/files", json!({ "files": many }))
        .await;
    assert_eq!(
        (status, &err["code"]),
        (StatusCode::BAD_REQUEST, &json!("too_many_files"))
    );
}
