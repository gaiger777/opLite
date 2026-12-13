//! 계획 100-1: API의 HTTP/2. 노드 인증서로 TLS를 열고 ALPN h2로 붙어 REST, 같은 출처 쿠키 요청(`Host` 대신 `:authority`),
//! WebSocket 확장 CONNECT(RFC 8441)의 watch를 본다. h2를 고르지 않는 클라이언트는 HTTP/1.1 그대로다.

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::serve::ListenerExt;
use bytes::Bytes;
use common::{ADMIN_PASSWORD, Env, vm_request};
use futures_util::StreamExt;
use http_body_util::{BodyExt, Empty, Full};
use hyper::client::conn::http2::SendRequest;
use hyper::{Method, Request, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo};
use orbivisor_peer::pki::{ClusterCa, NodeTls, certs, node_key_and_csr};
use orbivisor_peer::tls::{TlsListener, api_server_config};
use rustls_pki_types::ServerName;
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::Role;

/// `env`의 API를 h2 손질을 거쳐 TLS로 연다. (주소, CA PEM)
async fn serve_tls(env: &Env) -> (SocketAddr, String) {
    let ca = ClusterCa::generate("h2").unwrap();
    let (key_pem, csr) = node_key_and_csr().unwrap();
    let tls = NodeTls {
        ca_pem: ca.cert_pem.clone(),
        cert_pem: ca
            .sign_node(&csr, uuid::Uuid::now_v7(), &["127.0.0.1".into()])
            .unwrap(),
        key_pem,
    };
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = tcp.local_addr().unwrap();
    let listener = TlsListener::new(tcp, api_server_config(&tls).unwrap())
        .unwrap()
        .tap_io(|_| {});
    let app = orbivisor_api::h2_compatible(orbivisor_api::router(env.state.clone()));
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    (addr, ca.cert_pem)
}

/// ALPN `alpn`으로 TLS를 열고 고른 프로토콜과 스트림을 돌려준다.
async fn connect(
    addr: SocketAddr,
    ca_pem: &str,
    alpn: &[&[u8]],
) -> (Option<Vec<u8>>, tokio_rustls::client::TlsStream<TcpStream>) {
    let mut roots = rustls::RootCertStore::empty();
    for cert in certs(ca_pem).unwrap() {
        roots.add(cert).unwrap();
    }
    let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    config.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    let tcp = TcpStream::connect(addr).await.unwrap();
    let stream = tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(ServerName::try_from("127.0.0.1").unwrap(), tcp)
        .await
        .unwrap();
    let alpn = stream.get_ref().1.alpn_protocol().map(<[u8]>::to_vec);
    (alpn, stream)
}

async fn h2_client(addr: SocketAddr, ca_pem: &str) -> SendRequest<Full<Bytes>> {
    let (alpn, stream) = connect(addr, ca_pem, &[b"h2", b"http/1.1"]).await;
    assert_eq!(alpn.as_deref(), Some(&b"h2"[..]));
    let (send, conn) =
        hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(stream))
            .await
            .unwrap();
    tokio::spawn(conn);
    send
}

async fn send(
    client: &mut SendRequest<Full<Bytes>>,
    req: Request<Full<Bytes>>,
) -> (StatusCode, hyper::HeaderMap, Value) {
    let resp = client.send_request(req).await.unwrap();
    let (parts, body) = resp.into_parts();
    let bytes = body.collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (parts.status, parts.headers, value)
}

#[tokio::test]
async fn the_api_speaks_h2_with_rest_same_origin_cookies_and_websockets() {
    let env = Env::start().await;
    let (addr, ca_pem) = serve_tls(&env).await;
    let base = format!("https://{addr}");
    let mut client = h2_client(addr, &ca_pem).await;

    // 로그인(쿠키) — 브라우저처럼 Origin을 붙인다. h2에는 Host가 없어 `:authority`로 같은 출처를 본다.
    let login = Request::post(format!("{base}/api/v1/auth/login"))
        .header("origin", &base)
        .header("content-type", "application/json")
        .body(Full::from(
            json!({ "username": "admin", "password": ADMIN_PASSWORD }).to_string(),
        ))
        .unwrap();
    let (status, headers, body) = send(&mut client, login).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let cookie = headers["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let get = |path: &str| {
        Request::get(format!("{base}/api/v1{path}"))
            .header("cookie", &cookie)
            .header("origin", &base)
            .body(Full::default())
            .unwrap()
    };
    let (status, _, list) = send(&mut client, get("/vms")).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let since = list["revision"].as_u64().unwrap();

    // 다른 출처는 그대로 막힌다(Host 채우기가 아무 출처나 받게 하지 않음).
    let foreign = Request::post(format!("{base}/api/v1/vms"))
        .header("cookie", &cookie)
        .header("origin", "https://evil.example")
        .header("content-type", "application/json")
        .body(Full::from(vm_request("x").to_string()))
        .unwrap();
    let (status, _, body) = send(&mut client, foreign).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // WebSocket: 같은 h2 연결 위 확장 CONNECT(:protocol websocket)로 watch를 연다.
    let mut connect = Request::builder()
        .method(Method::CONNECT)
        .uri(format!("{base}/api/v1/watch?kinds=vm&since={since}"))
        .header("sec-websocket-version", "13")
        .header("cookie", &cookie)
        .header("origin", &base)
        .body(Full::default())
        .unwrap();
    connect
        .extensions_mut()
        .insert(hyper::ext::Protocol::from_static("websocket"));
    let resp = client.send_request(connect).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "{:?}", resp.headers());
    let upgraded = hyper::upgrade::on(resp).await.unwrap();
    let mut ws = tokio_tungstenite::WebSocketStream::from_raw_socket(
        TokioIo::new(upgraded),
        Role::Client,
        None,
    )
    .await;

    // 같은 연결로 VM을 만들면 watch에 온다.
    let create = Request::post(format!("{base}/api/v1/vms"))
        .header("cookie", &cookie)
        .header("origin", &base)
        .header("content-type", "application/json")
        .body(Full::from(vm_request("h2-web").to_string()))
        .unwrap();
    let (status, _, body) = send(&mut client, create).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let event = loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("no watch event")
            .unwrap()
            .unwrap();
        if let Message::Text(text) = msg {
            break serde_json::from_str::<Value>(&text).unwrap();
        }
    };
    assert_eq!(event["type"], "put", "{event}");
    assert_eq!(event["resource"]["name"], "h2-web", "{event}");
}

/// h2를 고르지 않는 클라이언트(orbivisorctl·옛 도구)는 HTTP/1.1로 그대로 쓴다.
#[tokio::test]
async fn http1_clients_still_work() {
    let env = Env::start().await;
    let (addr, ca_pem) = serve_tls(&env).await;
    let (alpn, stream) = connect(addr, &ca_pem, &[b"http/1.1"]).await;
    assert_eq!(alpn.as_deref(), Some(&b"http/1.1"[..]));
    let (mut send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .unwrap();
    tokio::spawn(conn);
    let resp = send
        .send_request(
            Request::get("/api/v1/health")
                .header("host", addr.to_string())
                .body(Empty::<Bytes>::new())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.version(), hyper::Version::HTTP_11);
    assert!(resp.status().is_success(), "{}", resp.status());
}
