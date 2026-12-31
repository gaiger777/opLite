//! 시험의 S3 게이트웨이(계획 195 2부): 버킷의 설정과 목록만 흉내 낸다. HTTPS이고, 서명과 `Content-MD5`를 확인한다. 정책은 저장만 하고
//! 지키지 않는다.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use orbivisor_types::ceph::S3Keys;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

use crate::backend::md5;
use crate::backend::s3::child_text;
use crate::backend::s3_admin::percent_decode;
use crate::backend::sigv4::uri_encode;
use crate::fake_s3::{check_signature, parse_query, s3_error};

/// 버킷 하나
#[derive(Debug, Default)]
pub struct FakeBucket {
    /// 객체 잠금을 켜서 만들었는지
    pub lock: bool,
    /// 설정의 이름(`policy` …) → 문서
    pub documents: BTreeMap<String, String>,
    /// (키, 버전) → 잠겼는지
    pub objects: BTreeMap<(String, String), bool>,
    /// 끝나지 않은 나눠 올리기의 (키, 번호)
    pub uploads: BTreeSet<(String, String)>,
    /// 지워도 목록에 계속 나오는 키
    pub stuck: Option<String>,
}

#[derive(Default)]
struct Inner {
    buckets: BTreeMap<String, FakeBucket>,
    requests: Vec<String>,
    stall: Duration,
}

struct Shared {
    keys: S3Keys,
    inner: Mutex<Inner>,
}

/// 떠 있는 가짜 게이트웨이. 버리면 멈춘다.
pub struct FakeGateway {
    shared: Arc<Shared>,
    port: u16,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeGateway {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Tls {
    tcp: TcpListener,
    acceptor: TlsAcceptor,
}

impl axum::serve::Listener for Tls {
    type Io = tokio_rustls::server::TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            if let Ok((tcp, addr)) = self.tcp.accept().await
                && let Ok(io) = self.acceptor.accept(tcp).await
            {
                return (io, addr);
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.tcp.local_addr()
    }
}

impl FakeGateway {
    /// 127.0.0.1의 빈 포트에서 연다. `keys`는 버킷 주인의 것이다.
    pub async fn start(cert_pem: &str, key_pem: &str, keys: &S3Keys) -> Self {
        let certs = CertificateDer::pem_slice_iter(cert_pem.as_bytes())
            .collect::<Result<Vec<_>, _>>()
            .expect("certificate");
        let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes()).expect("private key");
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("TLS versions")
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .expect("TLS certificate");
        let tcp = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = tcp.local_addr().expect("local address").port();
        let shared = Arc::new(Shared {
            keys: keys.clone(),
            inner: Mutex::default(),
        });
        let app = Router::new().fallback(handle).with_state(shared.clone());
        let listener = Tls {
            tcp,
            acceptor: TlsAcceptor::from(Arc::new(config)),
        };
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self { shared, port, task }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// 버킷 `name`을 보거나 바꾼다. 없으면 패닉한다.
    pub fn with<T>(&self, name: &str, f: impl FnOnce(&mut FakeBucket) -> T) -> T {
        let mut inner = self.shared.inner.lock().unwrap();
        f(inner.buckets.get_mut(name).expect("no such bucket"))
    }

    pub fn buckets(&self) -> Vec<String> {
        let inner = self.shared.inner.lock().unwrap();
        inner.buckets.keys().cloned().collect()
    }

    /// 손으로 지운 것처럼 버킷을 없앤다.
    pub fn remove(&self, name: &str) {
        self.shared.inner.lock().unwrap().buckets.remove(name);
    }

    /// 받은 요청들(`PUT docs ?policy`), 받은 차례로
    pub fn requests(&self) -> Vec<String> {
        self.shared.inner.lock().unwrap().requests.clone()
    }

    /// 요청마다 이만큼 멈춘다.
    pub fn stall(&self, time: Duration) {
        self.shared.inner.lock().unwrap().stall = time;
    }
}

fn xml(body: String) -> Response {
    ([("content-type", "application/xml")], body).into_response()
}

async fn handle(State(shared): State<Arc<Shared>>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let bad = |code| s3_error(StatusCode::BAD_REQUEST, code, code);
    let Ok(body) = axum::body::to_bytes(body, 1 << 24).await else {
        return bad("IncompleteBody");
    };
    let stall = shared.inner.lock().unwrap().stall;
    tokio::time::sleep(stall).await;
    let path = parts.uri.path().to_string();
    let Some(query) = parse_query(parts.uri.query().unwrap_or("")) else {
        return bad("InvalidArgument");
    };
    let keys = (
        shared.keys.access_key.as_str(),
        shared.keys.secret_key.expose(),
    );
    if let Err(r) = check_signature(keys, &parts.method, &path, &query, &parts.headers, &body) {
        return *r;
    }
    let sum = base64::engine::general_purpose::STANDARD.encode(md5::digest(&body));
    if !body.is_empty() && parts.headers.get("content-md5").is_none_or(|m| *m != *sum) {
        return bad("InvalidDigest");
    }
    let Some(path) = percent_decode(&path) else {
        return bad("InvalidURI");
    };
    let (name, key) = path[1..].split_once('/').unwrap_or((&path[1..], ""));
    // 질의는 이름 차례로 온다. 목록의 크기·꼴은 동작이 아니다.
    let mut names = query.iter().map(|(k, _)| k.as_str());
    let what = names
        .find(|k| !k.starts_with("max-") && *k != "encoding-type")
        .unwrap_or("");
    let method = &parts.method;
    let mut inner = shared.inner.lock().unwrap();
    inner.requests.push(format!("{method} {name} ?{what}"));
    if method == Method::PUT && what.is_empty() {
        if inner.buckets.contains_key(name) {
            return s3_error(StatusCode::CONFLICT, "BucketAlreadyOwnedByYou", "");
        }
        let mut bucket = FakeBucket {
            lock: parts
                .headers
                .contains_key("x-amz-bucket-object-lock-enabled"),
            ..Default::default()
        };
        if bucket.lock {
            let on = "<VersioningConfiguration><Status>Enabled</Status></VersioningConfiguration>";
            bucket.documents.insert("versioning".into(), on.into());
            let on = "<ObjectLockConfiguration><ObjectLockEnabled>Enabled</ObjectLockEnabled>\
                      </ObjectLockConfiguration>";
            bucket.documents.insert("object-lock".into(), on.into());
        }
        inner.buckets.insert(name.into(), bucket);
        return StatusCode::OK.into_response();
    }
    let Some(bucket) = inner.buckets.get_mut(name) else {
        return s3_error(StatusCode::NOT_FOUND, "NoSuchBucket", "");
    };
    let text = String::from_utf8_lossy(&body).into_owned();
    match (method.as_str(), what) {
        ("HEAD", _) => StatusCode::OK.into_response(),
        ("GET", "versions" | "uploads") => {
            if let Some(key) = &bucket.stuck {
                let id = "v1".to_string();
                bucket.objects.insert((key.clone(), id), false);
            }
            let max = query.iter().find(|(k, _)| k.starts_with("max-"));
            let max = max.and_then(|(_, v)| v.parse().ok()).unwrap_or(1000);
            xml(bucket.list(what, max))
        }
        ("GET", _) => match bucket.documents.get(what) {
            Some(doc) => xml(doc.clone()),
            None if what == "versioning" => xml("<VersioningConfiguration/>".into()),
            None => s3_error(StatusCode::NOT_FOUND, "NoSuchConfiguration", ""),
        },
        ("PUT", "object-lock") if !bucket.lock => {
            s3_error(StatusCode::CONFLICT, "InvalidBucketState", "")
        }
        ("PUT", "versioning") if bucket.lock && text.contains("Suspended") => {
            s3_error(StatusCode::CONFLICT, "InvalidBucketState", "")
        }
        ("PUT", _) => {
            bucket.documents.insert(what.into(), text);
            StatusCode::OK.into_response()
        }
        ("POST", "delete") => xml(bucket.delete_many(&text)),
        ("DELETE", "uploadId") => {
            bucket.uploads.remove(&(key.into(), query[0].1.clone()));
            StatusCode::NO_CONTENT.into_response()
        }
        ("DELETE", "versionId") => match bucket.delete(key, &query[0].1) {
            true => StatusCode::NO_CONTENT.into_response(),
            false => s3_error(StatusCode::FORBIDDEN, "AccessDenied", ""),
        },
        ("DELETE", "") if !bucket.objects.is_empty() => {
            s3_error(StatusCode::CONFLICT, "BucketNotEmpty", "")
        }
        ("DELETE", "") => {
            inner.buckets.remove(name);
            StatusCode::NO_CONTENT.into_response()
        }
        _ => s3_error(StatusCode::NOT_IMPLEMENTED, "NotImplemented", ""),
    }
}

impl FakeBucket {
    fn list(&self, what: &str, max: usize) -> String {
        let mut out = String::new();
        if what == "uploads" {
            for (key, id) in self.uploads.iter().take(max) {
                let key = uri_encode(key, true);
                let _ = write!(
                    out,
                    "<Upload><Key>{key}</Key><UploadId>{id}</UploadId></Upload>"
                );
            }
            return format!("<ListMultipartUploadsResult>{out}</ListMultipartUploadsResult>");
        }
        for (key, id) in self.objects.keys().take(max) {
            let key = uri_encode(key, true);
            let _ = write!(
                out,
                "<Version><Key>{key}</Key><VersionId>{id}</VersionId></Version>"
            );
        }
        format!("<ListVersionsResult><IsTruncated>false</IsTruncated>{out}</ListVersionsResult>")
    }

    /// 잠겼으면 거짓
    fn delete(&mut self, key: &str, version: &str) -> bool {
        let at = (key.to_string(), version.to_string());
        if self.objects.get(&at) == Some(&true) {
            return false;
        }
        self.objects.remove(&at);
        true
    }

    fn delete_many(&mut self, body: &str) -> String {
        let doc = roxmltree::Document::parse(body).expect("a delete request");
        let mut errors = String::new();
        for n in doc.root_element().children() {
            let (Some(key), Some(version)) = (child_text(n, "Key"), child_text(n, "VersionId"))
            else {
                continue;
            };
            if !self.delete(&key, &version) {
                errors.push_str("<Error><Code>AccessDenied</Code></Error>");
            }
        }
        format!("<DeleteResult>{errors}</DeleteResult>")
    }
}
