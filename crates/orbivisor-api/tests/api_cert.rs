//! API 이름(클러스터 설정 `api_names`): 관리자가 바꾸면 노드가 API 인증서를 다시 서명해 리스너를 멈추지
//! 않고 바꿔 끼운다. 그 이름으로 TLS 확인이 통과한다.

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use common::{Env, WAIT};
use orbivisor_api::ApiCertAgent;
use orbivisor_peer::pki::{NodeTls, first_cert, node_key_and_csr};
use orbivisor_peer::tls::{ApiCert, TlsListener, api_server_config_with};
use orbivisor_types::cluster::ClusterSpec;
use reqwest::StatusCode;
use rustls_pki_types::ServerName;
use serde_json::json;
use tokio::net::TcpStream;

/// 이 클러스터 CA로 `127.0.0.1` 노드 인증서를 만든다(합류 때처럼).
fn node_tls(env: &Env) -> NodeTls {
    let info = env.cluster.list::<ClusterSpec>().unwrap().1.remove(0);
    let ca = orbivisor_peer::pki::ClusterCa {
        cert_pem: info.spec.ca_cert_pem,
        key_pem: info.spec.ca_key_pem,
    };
    let (key_pem, csr) = node_key_and_csr().unwrap();
    NodeTls {
        cert_pem: ca.sign_node(&csr, env.node, &["127.0.0.1".into()]).unwrap(),
        ca_pem: ca.cert_pem,
        key_pem,
    }
}

/// opld처럼 노드 인증서로 리스너를 열고 API 인증서 작업을 띄운다.
async fn serve(env: &Env) -> (SocketAddr, ApiCertAgent) {
    let tls = node_tls(env);
    let cert = ApiCert::new(&tls.cert_pem, &tls.key_pem).unwrap();
    let agent = ApiCertAgent::spawn(env.cluster.clone(), tls, cert.clone());
    (listen(cert).await, agent)
}

/// `cert`를 내보이는 HTTPS 리스너
async fn listen(cert: Arc<ApiCert>) -> SocketAddr {
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = tcp.local_addr().unwrap();
    let listener = TlsListener::new(tcp, api_server_config_with(cert).unwrap()).unwrap();
    let app = axum::Router::new().route("/", axum::routing::get(|| async { "ok" }));
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    addr
}

/// 서버 인증서를 클러스터 CA와 이름 `name`으로 확인하며 연결되는지
async fn verifies(env: &Env, addr: SocketAddr, name: &str) -> bool {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(first_cert(&env.ca_pem()).unwrap()).unwrap();
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    let tcp = TcpStream::connect(addr).await.unwrap();
    tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(ServerName::try_from(name.to_string()).unwrap(), tcp)
        .await
        .is_ok()
}

/// `name`의 확인 결과가 `expected`가 될 때까지 기다린다.
async fn wait_verifies(env: &Env, addr: SocketAddr, name: &str, expected: bool) {
    let deadline = Instant::now() + WAIT;
    while verifies(env, addr, name).await != expected {
        assert!(Instant::now() < deadline, "{name}: never became {expected}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// CA 키를 잠근 클러스터(계획 171): 스스로 서명하지 못하는 노드는 있는 인증서로 돌다가, 서명받아 온 것을 신호에 끼우고 다시
/// 띄워도 그것을 쓴다.
#[tokio::test]
async fn a_locked_cluster_serves_the_certificate_kept_on_disk() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let tls = node_tls(&env);
    let info = env.cluster.list::<ClusterSpec>().unwrap().1.remove(0);
    let ca = orbivisor_peer::pki::ClusterCa {
        cert_pem: info.spec.ca_cert_pem.clone(),
        key_pem: info.spec.ca_key_pem.clone(),
    };
    let spec = ClusterSpec {
        ca_key_pem: String::new(),
        ..info.spec
    };
    env.cluster
        .update_spec(info.id, None, info.labels, &spec)
        .await
        .unwrap();
    let name = "orbivisor.example.com";
    let (status, body) = admin
        .patch("/settings", json!({ "api_names": [name] }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let dir = tempfile::TempDir::new().unwrap();
    let start = async || {
        let cert = ApiCert::new(&tls.cert_pem, &tls.key_pem).unwrap();
        let renewed = Arc::new(tokio::sync::Notify::new());
        let own = Some((dir.path().to_path_buf(), renewed.clone()));
        let agent =
            ApiCertAgent::spawn_with(env.cluster.clone(), tls.clone(), cert.clone(), None, own);
        (listen(cert).await, agent, renewed)
    };
    let (addr, agent, renewed) = start().await;
    assert!(verifies(&env, addr, "127.0.0.1").await);
    assert!(!verifies(&env, addr, name).await);
    let (cert_pem, key_pem) =
        orbivisor_peer::pki::api_cert(&ca, &tls.cert_pem, &[name.into()]).unwrap();
    orbivisor_peer::pki::ApiTls { cert_pem, key_pem }
        .save(dir.path())
        .unwrap();
    renewed.notify_one();
    wait_verifies(&env, addr, name, true).await;
    agent.shutdown().await;
    let (again, agent, renewed) = start().await;
    assert!(verifies(&env, again, name).await);
    // 같은 이름으로 갱신한 것도 다시 시작하지 않고 내보인다.
    let served = async || {
        let http = reqwest::Client::builder()
            .danger_accept_invalid_certs(true)
            .tls_info(true)
            .build()
            .unwrap();
        let resp = http.get(format!("https://{again}/")).send().await.unwrap();
        let info = resp.extensions().get::<reqwest::tls::TlsInfo>().unwrap();
        info.peer_certificate().unwrap().to_vec()
    };
    let before = served().await;
    let (cert_pem, key_pem) =
        orbivisor_peer::pki::api_cert(&ca, &tls.cert_pem, &[name.into()]).unwrap();
    orbivisor_peer::pki::ApiTls { cert_pem, key_pem }
        .save(dir.path())
        .unwrap();
    renewed.notify_one();
    let deadline = Instant::now() + WAIT;
    while served().await == before {
        assert!(
            Instant::now() < deadline,
            "the renewed certificate is not served"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    agent.shutdown().await;
}

#[tokio::test]
async fn api_names_are_added_to_the_api_certificate() {
    let env = Env::start().await;
    let admin = env.admin().await;
    let (addr, agent) = serve(&env).await;
    assert!(verifies(&env, addr, "127.0.0.1").await);
    assert!(!verifies(&env, addr, "orbivisor.example.com").await);

    // 관리자만, 이름이나 IP만
    let viewer = env.user("v", "viewer").await;
    let (status, _) = viewer
        .patch(
            "/settings",
            json!({ "api_names": ["orbivisor.example.com"] }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = admin
        .patch("/settings", json!({ "api_names": ["*.example.com"] }), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let (status, body) = admin
        .patch(
            "/settings",
            json!({ "api_names": ["Orbivisor.Example.com", "192.168.0.200"] }),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["spec"]["api_names"],
        json!(["orbivisor.example.com", "192.168.0.200"])
    );
    wait_verifies(&env, addr, "orbivisor.example.com", true).await;
    assert!(verifies(&env, addr, "192.168.0.200").await);
    // 노드 이름은 그대로 통과한다.
    assert!(verifies(&env, addr, "127.0.0.1").await);
    assert!(!verifies(&env, addr, "other.example.com").await);

    // 다시 시작한 노드는 리스너를 열기 전에 API 이름을 더한다.
    let (restarted, second) = serve(&env).await;
    assert!(verifies(&env, restarted, "orbivisor.example.com").await);
    second.shutdown().await;

    // 비우면 노드 인증서로 돌아간다.
    let (status, body) = admin
        .patch("/settings", json!({ "api_names": [] }), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["spec"].get("api_names").is_none(), "{body}");
    wait_verifies(&env, addr, "orbivisor.example.com", false).await;
    assert!(verifies(&env, addr, "127.0.0.1").await);
    agent.shutdown().await;
}
