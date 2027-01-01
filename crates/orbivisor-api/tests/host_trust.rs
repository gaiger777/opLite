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
use orbivisor_api::{ExecLogTicker, HostTrustTicker, TrustTiming};
use orbivisor_types::attest::{hex, pcr_digest, public_key_pem, quote_bytes};
use orbivisor_types::host_trust::{
    Credential, DEFAULT_PCRS, ExecLogState, ExecWatchState, NodeAttestation, NodeExecWatch,
    NodeTrustSpec, NodeTrustStatus, TpmIdentity, TrustVerdict,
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
    /// TPM이 서명하는 재시작 횟수
    resets: u32,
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
            resets: 0,
        }
    }

    /// `nonce`에 답하는 맞는 quote(정책 PCR 0~7)
    fn quote(&self, nonce: &str, pcrs: &BTreeMap<u8, String>, at: i64) -> NodeAttestation {
        let digest = pcr_digest(pcrs, &DEFAULT_PCRS).unwrap();
        let mut bytes = quote_bytes(&unhex(nonce), &DEFAULT_PCRS, &digest);
        // 머리 8, nonce 2+32, 시계 8 뒤가 재시작 횟수
        bytes[50..54].copy_from_slice(&self.resets.to_be_bytes());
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
            boot_id: Some(BOOT.into()),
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

/// 노드의 첫 부팅 id
const BOOT: &str = "boot-1";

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
    node.status.boot_id = Some(BOOT.into());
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

/// 노드를 승인해 신뢰되게 한다.
async fn trusted(env: &Env, admin: &Client, ticker: &HostTrustTicker, tpm: &Tpm, at: i64) {
    enroll(env, ticker, tpm, at).await;
    let (status, view) = approve(admin, true).await;
    assert_eq!(status, StatusCode::OK, "{view}");
}

async fn runs(env: &Env, name: &str) {
    let deadline = tokio::time::Instant::now() + WAIT;
    let phase = || {
        let vm = env.cluster.get_by_name::<VmSpec>(name).unwrap().unwrap();
        (vm.status.phase, vm.status.last_error)
    };
    while phase().0 != VmPhase::Running {
        assert!(tokio::time::Instant::now() < deadline, "{:?}", phase());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn vm(name: &str, power: &str, trusted: bool) -> Value {
    let mut req = vm_request(name);
    req["spec"]["power"] = json!(power);
    if trusted {
        req["spec"]["placement"] = json!({ "trusted_host": true });
    }
    req
}

/// 계획 205: audit 모드에서도 요구가 있는 VM은 신뢰된 노드에만 놓고, 요구가 없는 VM은 그대로 놓는다. 모드가 off면 요구를 새로 켤 수
/// 없고, 요구하는 VM이 있으면 끌 수 없다.
#[tokio::test]
async fn a_vm_that_requires_a_trusted_host_waits_for_one() {
    let env = Env::start().await;
    let admin = env.admin().await;
    tpm_node(&env).await;
    let (status, err) = admin.post("/vms", vm("a", "running", true)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "host_trust_off", "{err}");

    let (status, body) = set_mode(&admin, json!({ "mode": "audit" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ticker = ticker(&env);
    let base = now_ms();
    assert!(ticker.tick_at(base).await);
    let (status, body) = admin.post("/vms", vm("free", "running", false)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, err) = admin.post("/vms", vm("a", "running", true)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    let why = err["details"]["nodes"]["node1"].as_str().unwrap();
    assert!(
        why.contains("node_untrusted: the VM requires a trusted host"),
        "{err}"
    );

    trusted(&env, &admin, &ticker, &Tpm::new(), base).await;
    let (status, body) = admin.post("/vms", vm("a", "running", true)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["spec"]["placement"]["trusted_host"], true, "{body}");
    runs(&env, "a").await;
    let (_, view) = admin.get("/vms/a/trust").await;
    assert_eq!(view["state"], "met", "{view}");
    assert_eq!(view["requirement"]["from"], "vm", "{view}");
    let (_, view) = admin.get("/vms/free/trust").await;
    assert_eq!(view["state"], "not_required", "{view}");

    let (status, err) = set_mode(&admin, json!({ "mode": "off" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "trust_required", "{err}");
    assert_eq!(err["details"]["vms"], 1, "{err}");
    let (status, body) = set_mode(&admin, json!({ "mode": "off", "force": true })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, view) = admin.get("/vms/a/trust").await;
    assert_eq!(view["state"], "violated", "{view}");
    assert_eq!(view["reason"], "host trust is off", "{view}");
}

/// 계획 205: 승인을 거두면 요구하는 도는 VM만 위반이고, 갈 곳이 없으면 멈추지 않고 까닭을 말한다. 감사에 시작과 끝이 한 번씩 남는다.
#[tokio::test]
async fn revoking_trust_marks_the_running_vms_that_require_it() {
    let (env, admin, ticker, base) = setup("audit").await;
    trusted(&env, &admin, &ticker, &Tpm::new(), base).await;
    for (name, need) in [("free", false), ("safe", true)] {
        let mut req = vm(name, "running", need);
        req["spec"]["restart"] = json!("on-failure");
        let (status, body) = admin.post("/vms", req).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        runs(&env, name).await;
    }
    ticker.tick_at(base + MIN).await;
    assert!(trust(&env).violating.is_empty());
    assert_eq!(trust(&env).untrusted_since, None);

    let (status, _) = admin.delete("/nodes/node1/trust/approve").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    ticker.tick_at(base + 2 * MIN).await;
    ticker.tick_at(base + 3 * MIN).await;
    let safe = env.cluster.get_by_name::<VmSpec>("safe").unwrap().unwrap();
    assert_eq!(trust(&env).violating, [safe.id]);
    assert_eq!(safe.status.phase, VmPhase::Running);
    let (_, view) = admin.get("/vms/safe/trust").await;
    assert_eq!(view["state"], "violated", "{view}");
    assert_eq!(view["node"], "node1", "{view}");
    assert!(view["reason"].as_str().unwrap().contains("unapproved"));
    assert_eq!(view["verdict"], "unapproved", "{view}");
    assert!(view["blocked"].as_str().unwrap().contains("no node can"));
    // 다른 노드가 없다: 신뢰가 까닭이 아니다.
    assert_eq!(view["blocked_code"], "no_capacity", "{view}");
    // 끄면 이 노드가 다시 켜지 않으므로 재부팅은 끄기 전에 거절한다.
    let (status, err) = admin.post("/vms/safe/actions/reboot", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert_eq!(err["code"], "host_untrusted", "{err}");
    // 비정상 종료한 VM은 켜지 않고 기다리며, 그동안도 위반이다.
    env.hv.crash(safe.id);
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (_, view) = admin.get("/vms/safe/trust").await;
        let vm = env.cluster.get::<VmSpec>(safe.id).unwrap().unwrap();
        if view["state"] == "waiting" && vm.status.last_error.is_some() {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "{view}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    ticker.tick_at(base + 3 * MIN + 1).await;
    assert_eq!(trust(&env).violating, [safe.id]);
    trusted(&env, &admin, &ticker, &Tpm::new(), base + 4 * MIN).await;
    ticker.tick_at(base + 5 * MIN).await;
    assert!(trust(&env).violating.is_empty());
    let (_, log) = admin.get("/audit?limit=200").await;
    let count = |action: &str| {
        let lines = log["entries"].as_array().unwrap().iter();
        lines
            .filter(|l| l["action"] == action && l["target"]["key"] == "safe")
            .count()
    };
    assert_eq!(count("vm.trust_violated"), 1, "{log}");
    assert_eq!(count("vm.trust_restored"), 1, "{log}");
}

/// 계획 205: 폴더의 요구는 하위 VM에 걸리고 VM에서 끌 수 없다. 끄려면 부모 쪽의 권한이 있어야 한다.
#[tokio::test]
async fn a_folder_requires_trusted_hosts_for_every_vm_below() {
    let (env, admin, ticker, base) = setup("audit").await;
    let folder = async |name: &str, parent: Option<&Value>, need: bool| {
        let mut body = json!({ "name": name, "kind": "workspace", "trusted_hosts": need });
        if let Some(p) = parent {
            body["parent"] = p.clone();
        }
        let (status, f) = admin.post("/folders", body).await;
        assert_eq!(status, StatusCode::CREATED, "{f}");
        f["id"].clone()
    };
    let team = folder("team", None, true).await;
    let web = folder("web", Some(&team), false).await;
    let mut req = vm("a", "running", false);
    req["spec"]["folder"] = web.clone();
    let (status, err) = admin.post("/vms", req.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    let why = err["details"]["nodes"]["node1"].as_str().unwrap();
    assert!(
        why.contains("the folder \"team\" requires trusted hosts"),
        "{err}"
    );
    trusted(&env, &admin, &ticker, &Tpm::new(), base).await;
    let (status, body) = admin.post("/vms", req).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, view) = admin.get("/vms/a/trust").await;
    assert_eq!(
        view["requirement"],
        json!({ "from": "folder", "id": team, "name": "team" })
    );

    // 요구가 없는 폴더에 만든 복제본은 원본 폴더의 요구를 제 것으로 가진다.
    let (status, task) = admin
        .post("/vms/a/actions/stop?mode=force", Value::Null)
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    admin.wait_task(&task).await;
    let open = folder("open", None, false).await;
    let req = json!({ "name": "copy", "folder": open });
    let (status, task) = admin.post("/vms/a/clone", req).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{task}");
    let task = admin.wait_task(&task).await;
    assert_eq!(task["status"]["state"], "succeeded", "{task}");
    let (_, copy) = admin.get("/vms/copy").await;
    assert_eq!(copy["spec"]["folder"], open, "{copy}");
    assert_eq!(copy["spec"]["placement"]["trusted_host"], true, "{copy}");

    // 상위 폴더를 볼 수 없는 사람에게는 그 이름을 보이지 않는다.
    let guest = env.user("guest", "none").await;
    let (_, users) = admin.get("/users").await;
    let me = (users["items"].as_array().unwrap().iter()).find(|u| u["name"] == "guest");
    let grant = json!({ "principal": { "type": "user", "id": me.unwrap()["id"] }, "role": { "type": "builtin", "role": "viewer" },
        "target": { "type": "folder", "id": web } });
    let (status, body) = admin.post("/grants", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (_, view) = guest.get("/vms/a/trust").await;
    assert_eq!(view["requirement"], json!({ "from": "parent_folder" }));

    // 요구가 있는 공간 밖으로 폴더를 옮기면 감사에 남는다.
    let path = format!("/folders/{}", web.as_str().unwrap());
    for parent in [Value::Null, team.clone()] {
        let (status, body) = admin.patch(&path, json!({ "parent": parent }), None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let (_, log) = admin.get("/audit?limit=200").await;
    let dropped = log["entries"].as_array().unwrap().iter();
    let dropped = dropped.filter(|l| l.to_string().contains("trusted-hosts requirement dropped"));
    assert_eq!(dropped.count(), 1, "{log}");

    // 폴더 안의 관리자는 위에서 정한 요구를 끄지 못한다.
    let lead = env.user("lead", "none").await;
    let (_, users) = admin.get("/users").await;
    let me = (users["items"].as_array().unwrap().iter()).find(|u| u["name"] == "lead");
    let grant = json!({ "principal": { "type": "user", "id": me.unwrap()["id"] }, "role": { "type": "builtin", "role": "admin" },
        "target": { "type": "folder", "id": team } });
    let (status, body) = admin.post("/grants", grant).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let path = format!("/folders/{}", team.as_str().unwrap());
    let off = json!({ "trusted_hosts": false });
    let (status, err) = lead.patch(&path, off.clone(), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{err}");
    let (status, body) = admin.patch(&path, off, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, view) = admin.get("/vms/a/trust").await;
    assert_eq!(view["state"], "not_required", "{view}");
}

/// 계획 205: 노드가 다시 부팅하면 10분을 기다리지 않고 새로 묻고, 새 부팅의 quote가 확인될 때까지 그 노드를 믿지 않는다.
#[tokio::test]
async fn a_reboot_is_verified_before_the_node_is_trusted_again() {
    let (env, admin, ticker, base) = setup("audit").await;
    let tpm = Tpm::new();
    trusted(&env, &admin, &ticker, &tpm, base).await;
    ticker.tick_at(base + MIN).await;
    assert_eq!(trust(&env).boot_id.as_deref(), Some(BOOT));
    let asked = nonce(&env);
    ticker.tick_at(base + 2 * MIN).await;
    assert_eq!(
        nonce(&env),
        asked,
        "the same boot is asked every 10 minutes"
    );

    let mut node = env.cluster.get::<NodeSpec>(env.node).unwrap().unwrap();
    node.status.boot_id = Some("boot-2".into());
    let status = &node.status;
    (env.cluster
        .update_status::<NodeSpec>(env.node, status)
        .await)
        .unwrap();
    ticker.tick_at(base + 3 * MIN).await;
    let again = nonce(&env);
    assert_ne!(again, asked, "a new boot is asked at once");
    ticker.tick_at(base + 3 * MIN + 1).await;
    assert_eq!(nonce(&env), again, "asked once");
    assert_eq!(trust(&env).verdict, TrustVerdict::Trusted);
    let (status, err) = admin.post("/vms", vm("a", "running", true)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{err}");
    assert!(
        err.to_string().contains("has not verified this boot"),
        "{err}"
    );

    let mut att = tpm.quote(&again, &pcrs(None), base + 4 * MIN);
    att.boot_id = Some("boot-2".into());
    answer(&env, att).await;
    ticker.tick_at(base + 4 * MIN).await;
    assert_eq!(trust(&env).boot_id.as_deref(), Some("boot-2"));
    let (status, body) = admin.post("/vms", vm("a", "running", true)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// 계획 205: 부팅의 id는 노드가 스스로 말한다. TPM이 다시 시작했는데 앞 부팅의 id를 대면 믿지 않고, 관리자가 다시 승인하면 풀린다.
#[tokio::test]
async fn a_tpm_reset_under_the_same_boot_is_not_trusted() {
    let (env, admin, mut ticker, base) = setup("audit").await;
    let mut tpm = Tpm::new();
    trusted(&env, &admin, &ticker, &tpm, base).await;
    ticker.tick_at(now_ms()).await;
    assert_eq!(trust(&env).verdict, TrustVerdict::Trusted);
    assert_eq!(trust(&env).reset_count, Some(0));

    // 새 challenge를 바로 받는다.
    let asked = nonce(&env);
    let every = std::mem::replace(&mut ticker.timing.challenge_every_ms, 0);
    ticker.tick_at(now_ms()).await;
    ticker.timing.challenge_every_ms = every;
    assert_ne!(nonce(&env), asked);
    tpm.resets = 1;
    answer(&env, tpm.quote(&nonce(&env), &pcrs(None), now_ms())).await;
    ticker.tick_at(now_ms()).await;
    let status = trust(&env);
    assert_eq!(status.verdict, TrustVerdict::Untrusted, "{status:?}");
    assert!(status.reason.unwrap().contains("the TPM was reset"));

    tokio::time::sleep(Duration::from_millis(5)).await;
    let (status, body) = approve(&admin, true).await;
    assert!(status.is_success(), "{body}");
    for _ in 0..2 {
        ticker.tick_at(now_ms()).await;
        assert_eq!(trust(&env).verdict, TrustVerdict::Trusted);
    }
    assert_eq!(trust(&env).reset_count, Some(1));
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

/// 실행 기록을 내주는 가짜 노드(계획 170-2)
#[derive(Default)]
struct FakeLog(std::sync::Mutex<FakeKernel>);

#[derive(Default)]
struct FakeKernel {
    tpm: Option<Tpm>,
    log: Vec<u8>,
    /// quote에 넣을 PCR 10. 없으면 `log`를 다시 계산한 값
    pcr: Option<[u8; 32]>,
    /// quote 뒤에 는 줄
    late: Vec<u8>,
    headers: Vec<Vec<u8>>,
    /// 답하지 않는다.
    down: bool,
    /// 앞서 준 quote를 다시 쓴다.
    replay: Option<NodeAttestation>,
    /// 받은 요청의 (`from`, 새 nonce인지)
    asked: Vec<(u64, bool)>,
    /// 이어 받으려 하면 엉터리 기록을 준다.
    junk_after_start: bool,
    /// 한 답에 싣는 기록의 바이트 수
    chunk: Option<usize>,
}

impl FakeLog {
    fn with<T>(&self, f: impl FnOnce(&mut FakeKernel) -> T) -> T {
        f(&mut self.0.lock().unwrap())
    }

    /// 커널이 파일 하나를 잰다.
    fn ran(&self, hash: [u8; 32], path: &str) {
        self.with(|k| k.log.extend(line(hash, path)));
    }
}

/// `ima-sig` 틀의 기록 한 줄
fn line(hash: [u8; 32], path: &str) -> Vec<u8> {
    let hash = [b"sha256:\0", &hash[..]].concat();
    let path = [path.as_bytes(), &[0]].concat();
    let mut data = Vec::new();
    for field in [&hash[..], &path, &[]] {
        data.extend((field.len() as u32).to_le_bytes());
        data.extend(field);
    }
    let mut out = 10u32.to_le_bytes().to_vec();
    out.extend([7; 20]);
    for field in [&b"ima-sig"[..], &data] {
        out.extend((field.len() as u32).to_le_bytes());
        out.extend(field);
    }
    out
}

fn replay(log: &[u8]) -> [u8; 32] {
    let entries = orbivisor_types::ima::parse(log).unwrap();
    entries.iter().fold([0; 32], orbivisor_types::ima::extend)
}

const ROCKY: &[u8] = include_bytes!("../../orbivisor-types/tests/fixtures/exec-watch/rocky.hdr");
const ROCKY_KEY: &str = include_str!("../../orbivisor-types/tests/fixtures/exec-watch/rocky.asc");
const ROCKY_FINGERPRINT: &str = "fc226859c0860bf0ddb95b085b106c736fedfc85";

#[async_trait::async_trait]
impl orbivisor_peer::ExecLogSource for FakeLog {
    async fn read(
        &self,
        req: orbivisor_peer::ExecLogRequest,
    ) -> Result<orbivisor_peer::ExecLogReply, String> {
        self.with(|k| {
            if k.down {
                return Err("tpm2_quote failed".into());
            }
            k.asked.push((req.from, req.nonce.is_some()));
            let quote = req.nonce.map(|nonce| {
                if let Some(old) = &k.replay {
                    return old.clone();
                }
                let pcr = k.pcr.unwrap_or_else(|| replay(&k.log));
                let pcrs = BTreeMap::from([(10, hex(&pcr))]);
                let tpm = k.tpm.as_ref().unwrap();
                let bytes = quote_bytes(&unhex(&nonce), &[10], &pcr_digest(&pcrs, &[10]).unwrap());
                let sig = tpm.key.sign(&tpm.rng, &bytes).unwrap();
                NodeAttestation {
                    ak_public: public_key_pem(tpm.key.public_key().as_ref()),
                    nonce,
                    quote: STANDARD.encode(&bytes),
                    signature: STANDARD.encode(sig.as_ref()),
                    pcrs,
                    at: 1,
                    identity: None,
                    activation: None,
                    boot_id: None,
                }
            });
            let log = [&k.log[..], &k.late].concat();
            let rest = log.get(req.from as usize..).unwrap_or_default();
            let mut part = &rest[..rest.len().min(k.chunk.unwrap_or(usize::MAX))];
            if k.junk_after_start && req.from > 0 {
                part = b"junk";
            }
            let new = |h: &&Vec<u8>| !req.have.contains(&hex(digest(&SHA256, h).as_ref()));
            Ok(orbivisor_peer::ExecLogReply {
                quote,
                log: STANDARD.encode(part),
                more_log: k.chunk.is_some() && part.len() < rest.len(),
                headers: k
                    .headers
                    .iter()
                    .filter(new)
                    .map(|h| STANDARD.encode(h))
                    .collect(),
                next_header: None,
                keys: vec![ROCKY_KEY.into()],
            })
        })
    }
}

/// 승인된 노드, 켜진 감시, 실행 기록을 내주는 가짜 커널까지
async fn exec_setup() -> (
    Env,
    Client,
    HostTrustTicker,
    ExecLogTicker,
    std::sync::Arc<FakeLog>,
    i64,
) {
    let fake = std::sync::Arc::new(FakeLog::default());
    let source = fake.clone();
    let env = Env::start_with_state(move |s| s.exec_log = Some(source)).await;
    let admin = env.admin().await;
    tpm_node(&env).await;
    watch_state(&env, ExecWatchState::Active).await;
    let body = json!({ "mode": "audit", "exec_watch_keys": [ROCKY_FINGERPRINT] });
    let (status, body) = set_mode(&admin, body).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ticker = ticker(&env);
    let base = now_ms();
    assert!(ticker.tick_at(base).await);
    let tpm = Tpm::new();
    enroll(&env, &ticker, &tpm, base).await;
    let (status, view) = approve(&admin, true).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    fake.with(|k| k.tpm = Some(tpm));
    fake.ran([1; 32], "boot_aggregate");
    let exec = ExecLogTicker::new(env.state.clone());
    (env, admin, ticker, exec, fake, base)
}

async fn watch_state(env: &Env, state: ExecWatchState) {
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    status.features.retain(|f| f != "exec-watch");
    status.features.push("exec-watch".into());
    status.exec_watch = Some(NodeExecWatch {
        state,
        ..Default::default()
    });
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
}

fn packaged() -> [u8; 32] {
    use orbivisor_types::rpm_header::{PgpKey, verify};
    let keys = [PgpKey::parse(ROCKY_KEY).unwrap()];
    verify(ROCKY, &keys).unwrap().digests[0]
}

/// 임시 폴더에 먼저 생긴 수백 개가 다른 폴더의 한 개를 밀어내지 않는다: 리더의 목록도 폴더마다 고르고, 폴더 표가 함께 온다.
#[tokio::test]
async fn the_leader_lists_unknown_files_from_every_folder() {
    let (env, admin, _, mut exec, fake, base) = exec_setup().await;
    for i in 0..150u8 {
        let mut hash = [7; 32];
        hash[0] = i;
        fake.ran(hash, &format!("/tmp/build/{i:03}"));
    }
    // 이름 순으로도 맨 뒤다.
    fake.ran([9; 32], "/usr/local/bin/tool");
    exec.tick_at(base).await;
    exec.tick_at(base + 3 * MIN).await;
    let log = trust(&env).exec_log.unwrap();
    assert_eq!((log.unknown_total, log.unknown.len()), (151, 100));
    let (_, view) = admin.get("/nodes/node1/trust").await;
    let watch = &view["exec_watch"];
    assert_eq!(
        watch["folders"],
        json!([{ "path": "/tmp/build", "count": 150 }, { "path": "/usr/local/bin", "count": 1 }]),
        "{watch}"
    );
    let listed = watch["unknown"].as_array().unwrap();
    assert!(listed.iter().any(|f| f["path"] == "/usr/local/bin/tool"));
}

/// 계획 170-2: 리더가 기록을 quote와 맞춰 확인하고, 노드가 숨긴 모르는 파일을 스스로 찾는다. 새 줄만 이어 받고, 승인하면 곧 사라진다.
#[tokio::test]
async fn the_leader_checks_the_execution_log() {
    let (env, admin, _, mut exec, fake, base) = exec_setup().await;
    fake.ran(packaged(), "/usr/bin/good");
    fake.ran([9; 32], "/tmp/a\nb");
    fake.with(|k| {
        k.headers = vec![ROCKY.to_vec(), b"not a header".to_vec()];
        k.chunk = Some(100);
        k.late = line([8; 32], "/tmp/late");
    });
    exec.tick_at(base).await;
    let log = trust(&env).exec_log.unwrap();
    // quote 뒤에 는 줄은 아직 세지 않는다. 처음 본 모르는 파일은 한 번 더 확인한 뒤 알린다.
    assert_eq!(
        (log.state, log.entries),
        (ExecLogState::Verified, 3),
        "{log:?}"
    );
    assert_eq!((log.checked_at, log.unknown_total), (Some(base), 0));
    let first = fake.with(|k| std::mem::take(&mut k.asked));
    assert!(first.len() > 2 && first[0] == (0, true) && first[1..].iter().all(|a| !a.1));
    let seen = fake.with(|k| k.log.len() as u64);
    fake.with(|k| k.chunk = None);
    exec.tick_at(base + 2 * MIN).await;
    assert!(fake.with(|k| k.asked.is_empty()));
    exec.tick_at(base + 3 * MIN).await;
    assert_eq!(fake.with(|k| std::mem::take(&mut k.asked)), [(seen, true)]);
    let log = trust(&env).exec_log.unwrap();
    assert_eq!((log.unknown_total, log.unknown.len()), (1, 1), "{log:?}");
    assert_eq!(log.unknown[0].path, "/tmp/a\\u{a}b");
    assert_eq!(log.unknown[0].first_seen, base);
    // 노드는 알리지 않았지만 뷰에는 보인다.
    let (_, view) = admin.get("/nodes/node1/trust").await;
    assert_eq!(view["exec_watch"]["unknown_total"], 1, "{view}");
    assert_eq!(view["exec_watch"]["unknown"][0]["sha256"], "09".repeat(32));
    assert_eq!(view["exec_log"]["state"], "verified");
    // 리더가 바뀌어도 알린 것은 그대로 남는다.
    exec = ExecLogTicker::new(env.state.clone());
    exec.tick_at(base + 4 * MIN).await;
    let again = trust(&env).exec_log.unwrap();
    assert_eq!(again.unknown, log.unknown);
    let files = json!({ "files": [{ "sha256": "09".repeat(32), "path": "/tmp/a" }] });
    let (status, _) = admin.post("/nodes/node1/trust/files", files).await;
    assert_eq!(status, StatusCode::OK);
    exec.tick_at(base + 4 * MIN + 15_000).await;
    assert_eq!(trust(&env).exec_log.unwrap().unknown_total, 0);
    // 노드를 다시 켜면 기록이 짧아진다: 처음부터 다시 받는다.
    fake.with(|k| (k.log, k.late) = (line([1; 32], "boot_aggregate"), Vec::new()));
    exec.tick_at(base + 20 * MIN).await;
    let log = trust(&env).exec_log.unwrap();
    assert_eq!(
        (log.state, log.entries),
        (ExecLogState::Verified, 1),
        "{log:?}"
    );
    // 감시를 끄면 결과도 없앤다.
    let (status, _) = set_mode(&admin, json!({ "mode": "audit", "exec_watch_keys": [] })).await;
    assert_eq!(status, StatusCode::OK);
    exec.tick_at(base + 21 * MIN).await;
    assert_eq!(trust(&env).exec_log, None);
}

/// 고치거나 지우거나 차례를 바꾼 기록, 다른 TPM, 다시 쓴 quote는 `mismatch`다. 바로잡히면 풀린다.
#[tokio::test]
async fn a_changed_execution_log_is_reported() {
    let (env, _, _, mut exec, fake, base) = exec_setup().await;
    fake.ran([2; 32], "/usr/bin/a");
    fake.ran([3; 32], "/tmp/evil");
    let honest = fake.with(|k| k.log.clone());
    let pcr = replay(&honest);
    exec.tick_at(base).await;
    assert_eq!(trust(&env).exec_log.unwrap().state, ExecLogState::Verified);
    let [a, b, evil] = [
        line([1; 32], "boot_aggregate"),
        line([2; 32], "/usr/bin/a"),
        line([3; 32], "/tmp/evil"),
    ];
    let mut at = base + 10 * MIN;
    let cases = [
        ("removed", [&a[..], &b].concat()),
        ("edited", [&a[..], &b, &line([4; 32], "/tmp/evil")].concat()),
        ("reordered", [&a[..], &evil, &b].concat()),
        ("cut", honest[..honest.len() - 1].to_vec()),
        ("empty", Vec::new()),
    ];
    for (what, log) in cases {
        fake.with(|k| (k.log, k.pcr) = (log, Some(pcr)));
        // 이어 받는 것만 보면 앞부분을 고친 것을 모른다: 새 리더처럼 처음부터 본다.
        exec = ExecLogTicker::new(env.state.clone());
        exec.tick_at(at).await;
        let got = trust(&env).exec_log.unwrap();
        assert_eq!(got.state, ExecLogState::Mismatch, "{what}: {got:?}");
        assert!(got.reason.is_some() && got.checked_at.is_some());
        fake.with(|k| k.log = honest.clone());
        at += MIN;
        exec.tick_at(at).await;
        let got = trust(&env).exec_log.unwrap();
        assert_eq!((got.state, got.reason), (ExecLogState::Verified, None));
        at += 10 * MIN;
    }
    // 앞서 맞던 quote를 다시 쓴다.
    let source = env.state.exec_log.clone().unwrap();
    let old = source
        .read(orbivisor_peer::ExecLogRequest {
            nonce: Some("ab".repeat(32)),
            ..Default::default()
        })
        .await
        .unwrap();
    fake.with(|k| k.replay = old.quote);
    exec.tick_at(at).await;
    let got = trust(&env).exec_log.unwrap();
    assert!(got.reason.unwrap().contains("latest challenge"));
    // 승인하지 않은 TPM
    fake.with(|k| (k.replay, k.tpm) = (None, Some(Tpm::new())));
    exec.tick_at(at + MIN).await;
    let got = trust(&env).exec_log.unwrap();
    assert_eq!(got.state, ExecLogState::Mismatch);
    assert!(got.reason.unwrap().contains("approved TPM"));
}

/// 답하지 않는 노드는 15분 뒤에 알리고, 한 번 확인한 노드는 감시하지 않는다고 말해도 계속 본다. 커널이 이 TPM에 재지 않으면
/// 처음에는 `unmeasured`, 재던 노드면 `mismatch`다.
#[tokio::test]
async fn a_silent_node_is_reported_after_the_grace() {
    let (env, _, _, mut exec, fake, base) = exec_setup().await;
    fake.with(|k| k.pcr = Some([0; 32]));
    exec.tick_at(base).await;
    let got = trust(&env).exec_log.unwrap();
    assert_eq!(
        (got.state, got.checked_at),
        (ExecLogState::Unmeasured, None)
    );
    fake.with(|k| k.pcr = None);
    exec.tick_at(base + MIN).await;
    assert_eq!(trust(&env).exec_log.unwrap().state, ExecLogState::Verified);

    watch_state(&env, ExecWatchState::Unsupported).await;
    // 노드 상태를 쓰면서 quote가 지워지지 않았다: 판정은 그대로 `trusted`다.
    assert_eq!(trust(&env).verdict, TrustVerdict::Trusted);
    fake.with(|k| k.down = true);
    let quiet = base + 11 * MIN;
    exec.tick_at(quiet).await;
    exec.tick_at(quiet + 14 * MIN).await;
    assert_eq!(trust(&env).exec_log.unwrap().state, ExecLogState::Verified);
    exec.tick_at(quiet + 16 * MIN).await;
    let got = trust(&env).exec_log.unwrap();
    assert_eq!(got.state, ExecLogState::Unanswered);
    assert_eq!(got.reason.as_deref(), Some("tpm2_quote failed"));
    fake.with(|k| (k.down, k.pcr) = (false, Some([0; 32])));
    exec.tick_at(quiet + 18 * MIN).await;
    let got = trust(&env).exec_log.unwrap();
    assert_eq!(got.state, ExecLogState::Mismatch);
    assert!(got.reason.unwrap().contains("no longer measures"));
    fake.with(|k| k.pcr = None);
    exec.tick_at(quiet + 20 * MIN).await;
    assert_eq!(trust(&env).exec_log.unwrap().state, ExecLogState::Verified);
}

/// 보안 검토(계획 170-2): 노드의 root가 숨기려는 길 — 매번 처음부터 다시 받게 하기, `boot_aggregate`라는 이름, 다른 해시로 재기, 감시 상태
/// 지우기, 같은 해시에 다른 경로 붙이기, 호스트 신뢰 판정 바꾸기.
#[tokio::test]
async fn a_rooted_node_cannot_hide_a_measured_file() {
    let (env, admin, _, mut exec, fake, base) = exec_setup().await;
    let mut other = line([5; 32], "/tmp/other-hash");
    let at = other.windows(6).position(|w| w == b"sha256").unwrap();
    other[at..at + 6].copy_from_slice(b"sm3xyz");
    fake.ran([4; 32], "boot_aggregate");
    fake.ran([9; 32], "/tmp/evil");
    fake.with(|k| {
        k.log.extend(other);
        k.junk_after_start = true;
    });
    // 노드는 TPM이 없다고 하고 감시 상태를 지운다.
    let mut status = env
        .cluster
        .get::<NodeSpec>(env.node)
        .unwrap()
        .unwrap()
        .status;
    exec.tick_at(base).await;
    status.exec_watch = None;
    status.security = None;
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    let mut t = env.cluster.get::<NodeTrustSpec>(env.node).unwrap().unwrap();
    t.status.verdict = TrustVerdict::Unavailable;
    env.cluster
        .update_status::<NodeTrustSpec>(t.id, &t.status)
        .await
        .unwrap();
    exec.tick_at(base + 3 * MIN).await;
    let log = trust(&env).exec_log.unwrap();
    assert_eq!(
        (log.state, log.entries),
        (ExecLogState::Verified, 4),
        "{log:?}"
    );
    let paths: Vec<&str> = log.unknown.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "/tmp/evil",
            "boot_aggregate",
            "/tmp/other-hash (measured with sm3xyz, not sha256)"
        ]
    );
    let (_, view) = admin.get("/nodes/node1/trust").await;
    assert_eq!(view["exec_watch"]["unknown_total"], 3, "{view}");
    // 노드가 붙인 이름은 리더가 확인한 이름을 이기지 못하고, 제어 문자와 해시가 아닌 줄은 걸러진다.
    let file = |hash: String, path: &str| orbivisor_types::host_trust::UnknownFile {
        path: path.into(),
        sha256: hash,
        first_seen: 1,
    };
    status.exec_watch = Some(NodeExecWatch {
        state: ExecWatchState::Active,
        unknown_total: 3,
        unknown: vec![
            file("09".repeat(32), "/usr/bin/ls"),
            file("cc".repeat(32), "/x\u{1b}[2J"),
            file("junk".into(), "/y"),
        ],
        ..Default::default()
    });
    env.cluster
        .update_status::<NodeSpec>(env.node, &status)
        .await
        .unwrap();
    let (_, view) = admin.get("/nodes/node1/trust").await;
    let unknown = view["exec_watch"]["unknown"].as_array().unwrap();
    assert_eq!(unknown.len(), 4, "{view}");
    assert_eq!(unknown[0]["path"], "/tmp/evil");
    assert_eq!(unknown[3]["path"], "/x\\u{1b}[2J");
    // 어긋난 뒤에는 다시 맞을 때까지 옛 결과로 돌아가지 않는다.
    fake.with(|k| k.pcr = Some([1; 32]));
    exec.tick_at(base + 14 * MIN).await;
    exec.tick_at(base + 14 * MIN + 15_000).await;
    let got = trust(&env).exec_log.unwrap();
    assert_eq!((got.state, got.unknown_total), (ExecLogState::Mismatch, 3));
}
