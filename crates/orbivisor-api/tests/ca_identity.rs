//! CA를 교체한 클러스터(계획 171): 클러스터 id로 쓰던 CA 지문을 굳힌 값이 대신하고, 평문 CA 키 없이도 돈다.

mod common;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use common::Env;
use orbivisor_peer::pki::{ClusterCa, NodeTls, fingerprint, node_key_and_csr};
use orbivisor_types::audit_sign::{KeyCert, LineSigner};
use orbivisor_types::ca::SharedKey;
use orbivisor_types::cluster::ClusterSpec;
use orbivisor_types::remote::RemoteSpec;
use reqwest::StatusCode;
use serde_json::{Value, json};

/// 교체를 끝낸 것처럼 클러스터 정보를 바꾼다: 새 CA, 굳힌 id. `keep_key`면 새 CA의 키를 남긴다(시험 서버가 인증서를 낸다).
async fn rotate(env: &Env, identity: &str, keep_key: bool) -> ClusterCa {
    let info = env.cluster.list::<ClusterSpec>().unwrap().1.remove(0);
    let ca = ClusterCa::generate("test 2").unwrap();
    let spec = ClusterSpec {
        ca_cert_pem: ca.cert_pem.clone(),
        ca_key_pem: if keep_key {
            ca.key_pem.clone()
        } else {
            String::new()
        },
        shared_key: Some(SharedKey::new("c2hhcmVk")),
        identity: Some(identity.into()),
        ..info.spec
    };
    env.cluster
        .update_spec(info.id, None, info.labels, &spec)
        .await
        .unwrap();
    ca
}

#[tokio::test]
async fn the_cluster_id_stays_when_the_ca_changes() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let before = env.ca_fingerprint();
    let id = admin.get("/license").await.1["cluster_id"].clone();
    rotate(&env, &before, false).await;
    assert_ne!(env.ca_fingerprint(), before);

    assert_eq!(admin.get("/license").await.1["cluster_id"], id);
    assert_eq!(admin.get("/auth/whoami").await.1["cluster_id"], id);
    let (_, owner) = orbivisor_api::stores::this_cluster(&env.cluster).unwrap();
    assert_eq!(owner, before, "the owner of its backup stores");
    // TLS로 고정할 지문은 새 CA의 것이다.
    let (_, view) = admin.get("/cluster").await;
    assert_eq!(view["ca_fingerprint"], env.ca_fingerprint());
}

/// 형식 2: 노드 키로 서명하고 노드 인증서와 CA를 함께 담는다.
#[tokio::test]
async fn a_locked_cluster_signs_the_usage_report_with_the_node_key() {
    let ca = ClusterCa::generate("node").unwrap();
    let node = uuid::Uuid::now_v7();
    let (key, csr) = node_key_and_csr().unwrap();
    let tls = NodeTls {
        cert_pem: ca.sign_node(&csr, node, &["10.0.0.1".into()]).unwrap(),
        ca_pem: ca.cert_pem.clone(),
        key_pem: key,
    };
    let signer = std::sync::Arc::new(LineSigner::new(&tls.key_pem, &tls.cert_pem).unwrap());
    let env = Env::start_with_state(move |s| s.node_signer = Some(signer)).await;
    let admin = env.admin().await;
    let before = env.ca_fingerprint();
    rotate(&env, &before, false).await;

    let (status, report) = admin.get("/license/report").await;
    assert_eq!(status, StatusCode::OK, "{report}");
    let payload = STANDARD
        .decode(report["payload"].as_str().unwrap())
        .unwrap();
    let signature = report["signature"].as_str().unwrap();
    let cert = KeyCert::parse(report["certificate"].as_str().unwrap()).unwrap();
    assert!(cert.verify_report(&payload, signature));
    assert!(!cert.verify(&payload, signature), "not an audit signature");
    let mut forged = payload.clone();
    *forged.last_mut().unwrap() ^= 1;
    assert!(!cert.verify_report(&forged, signature));
    assert_eq!(report["ca_certificate"], env.ca_pem());
    let body: Value = serde_json::from_slice(&payload).unwrap();
    assert_eq!(body["schema"], 2);
    assert_eq!(
        format!("sha256:{}", body["cluster_id"].as_str().unwrap()),
        before
    );
}

/// 원격이 CA를 교체했으면 등록할 때 그 id를 함께 적고, 남의 id를 대는 원격은 받지 않는다.
#[tokio::test]
async fn a_rotated_remote_is_known_by_its_first_ca() {
    let far = Env::start().await;
    let first = far.ca_fingerprint();
    rotate(&far, &first, true).await;
    let server = far.serve_tls().await;
    let token = far.admin().await.token.unwrap();
    let body = |name: &str| json!({ "name": name, "url": server.url, "ca_fingerprint": far.ca_fingerprint(), "token": token });

    let env = Env::start().await;
    let admin = env.admin().await;
    let (status, made) = admin.post("/remotes", body("dr")).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(made["cluster_identity"], first);
    let stored = env
        .cluster
        .get_by_name::<RemoteSpec>("dr")
        .unwrap()
        .unwrap();
    assert_eq!(stored.spec.identity(), first);
    assert_eq!(stored.spec.ca_fingerprint, far.ca_fingerprint());

    // 이 클러스터라고 말하는 원격
    rotate(&far, &env.ca_fingerprint(), true).await;
    let liar = far.serve_tls().await;
    let mut lie = body("liar");
    lie["url"] = json!(liar.url);
    let (status, got) = admin.post("/remotes", lie).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{got}");
    assert_eq!(got["code"], "remote_is_local");

    // 이미 등록한 원격의 id를 대는 다른 원격
    rotate(&far, &first, true).await;
    let twin = far.serve_tls().await;
    let mut lie = body("twin");
    lie["url"] = json!(twin.url);
    let (status, got) = admin.post("/remotes", lie).await;
    assert_eq!(status, StatusCode::CONFLICT, "{got}");
    assert_eq!(got["code"], "remote_identity_taken");
}

/// CA 지문을 클러스터 id로 새로 쓰지 못하게 한다. 지금 CA의 지문이 맞는 곳(TLS 고정·보여 주기)만 여기 적는다.
#[test]
fn only_tls_pinning_uses_the_current_ca_fingerprint() {
    let allowed = [
        // CA 교체: 노드가 믿는 CA를 지문으로 가린다.
        ("orbivisor-api/src/ca_rotation.rs", 1),
        ("orbivisor-api/src/cert_keeper.rs", 1),
        ("orbivisor-api/src/cluster.rs", 1),
        ("orbivisor-api/src/remotes.rs", 1),
        ("orbivisor-api/src/remote_login.rs", 1),
    ];
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let mut found = Vec::new();
    let mut dirs = vec![root.join("orbivisor-api/src"), root.join("orbivisord/src")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text: String = std::fs::read_to_string(&path)
                    .unwrap()
                    .split_whitespace()
                    .collect();
                let n = text
                    .match_indices("fingerprint(&")
                    .filter(|(i, m)| {
                        let arg = &text[i + m.len()..];
                        arg[..arg.find(')').unwrap_or(0)].ends_with("ca_cert_pem")
                    })
                    .count();
                if n > 0 {
                    let name = path
                        .strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned();
                    found.push((name, n));
                }
            }
        }
    }
    found.sort();
    let mut want: Vec<_> = allowed.iter().map(|(p, n)| (p.to_string(), *n)).collect();
    want.sort();
    assert_eq!(
        found, want,
        "use orbivisor_peer::pki::cluster_identity for a cluster ID"
    );
    // 고정 지문은 인증서에서 셈한 값이다.
    let ca = ClusterCa::generate("c").unwrap();
    assert!(fingerprint(&ca.cert_pem).unwrap().starts_with("sha256:"));
}
