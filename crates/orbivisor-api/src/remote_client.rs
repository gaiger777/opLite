//! 원격 Orbivisor 클러스터의 HTTPS 클라이언트. TLS는 원격 클러스터 CA 하나만 믿고 호스트 이름은 확인하지
//! 않는다(노드 인증서의 이름은 노드마다 다르다). CA는 등록할 때 받아 지문을 확인하고 저장한 인증서
//! 하나다. 요청마다 새 연결을 연다(HTTP/1.1). 리다이렉트는 따르지 않는다(3xx는 그대로 응답).
//! WebSocket(watch·콘솔 중계, 계획 90-3)과 클러스터 사이 옮기기 통로의 HTTP Upgrade(계획 90-6)도 같은 TLS·토큰으로 연다.

use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use http_body_util::{BodyExt, Empty, Full};
use hyper::body::{Body, Bytes, Frame, Incoming, SizeHint};
use hyper::client::conn::http1::SendRequest;
use hyper::header::{
    ACCEPT, ACCEPT_ENCODING, AUTHORIZATION, CONNECTION, CONTENT_ENCODING, ETAG, HOST, HeaderMap,
    HeaderValue, IF_NONE_MATCH, UPGRADE,
};
use hyper::{Method, Request, Response, Uri};
use hyper_util::rt::TokioIo;
use orbivisor_types::remote::normalize_url;
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::WebPkiSupportedAlgorithms;
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
};
use rustls_pki_types::{CertificateDer, ServerName, UnixTime};
use serde::de::DeserializeOwned;
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use tokio::time::{Instant, Sleep};
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

/// TCP 연결과 TLS 핸드셰이크의 시간 제한
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// 요청을 다 보낸 뒤 응답 헤더를 기다리는 기본 시간
const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
/// 본문(보내는 것과 받는 것) 조각 사이의 최대 시간
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// `GET /cluster/ca` 본문의 최대 크기
const MAX_CA_BYTES: usize = 64 << 10;
/// [`RemoteClient::get_json`] 본문의 최대 크기
const MAX_JSON_BYTES: usize = 4 << 20;
/// [`RemoteClient::get_conditional`] 본문의 최대 크기(압축을 푼 뒤 — 인벤토리 8 MiB 상한의 두 배)
const MAX_CONDITIONAL_BYTES: usize = 16 << 20;
/// 오류 응답에서 메시지를 읽을 본문의 최대 크기
const MAX_ERROR_BYTES: usize = 64 << 10;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// 원격 클러스터에 요청하지 못한 이유. 메시지는 사용자에게 그대로 보인다.
#[derive(Debug, thiserror::Error)]
pub enum RemoteError {
    #[error("cannot reach the remote cluster: {0}")]
    Unreachable(String),
    #[error("TLS with the remote cluster failed: {0}")]
    Tls(String),
    /// 원격이 2xx가 아닌 상태로 답했다(오류 본문의 `message`, 없으면 상태 이름)
    #[error("the remote cluster answered HTTP {0}: {1}")]
    Status(u16, String),
    #[error("{0}")]
    Invalid(String),
}

fn unreachable(e: impl std::fmt::Display) -> RemoteError {
    RemoteError::Unreachable(e.to_string())
}

fn invalid(e: impl std::fmt::Display) -> RemoteError {
    RemoteError::Invalid(e.to_string())
}

/// 원격 클러스터의 CA 인증서(PEM, 정확히 하나). 서버 인증서를 검증하지 않고 `GET /api/v1/cluster/ca`를
/// 읽으므로, 부르는 쪽이 지문을 비교해야 한다. 아무 주소에나 연결하므로 오류에 원격이 준 말(오류 본문,
/// 연결·TLS 오류의 자세한 내용)을 옮기지 않는다.
pub async fn fetch_ca(url: &str) -> Result<String, RemoteError> {
    fetch_cert(url, "/cluster/ca").await
}

/// CA를 교체하는 원격의 새 CA. 교체하지 않는 원격이면 오류다. 조심할 것은 [`fetch_ca`]와 같다.
pub async fn fetch_next_ca(url: &str) -> Result<String, RemoteError> {
    fetch_cert(url, "/cluster/ca/next").await
}

async fn fetch_cert(url: &str, path: &str) -> Result<String, RemoteError> {
    let target = Target::parse(url)?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = Arc::new(AnyCert {
        algorithms: provider.signature_verification_algorithms,
    });
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(invalid)?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let request = Request::get(target.uri(path)?)
        .header(HOST, &target.authority)
        .body(Empty::<Bytes>::new())
        .map_err(invalid)?;
    let response = send(&target, Arc::new(config), request, HEADER_TIMEOUT)
        .await
        .map_err(plain)?;
    let status = response.status();
    if !status.is_success() {
        let reason = status.canonical_reason().unwrap_or("error");
        return Err(RemoteError::Status(status.as_u16(), reason.to_string()));
    }
    let body = read_limited(&mut response.into_body(), MAX_CA_BYTES)
        .await
        .map_err(plain)?
        .ok_or_else(|| {
            invalid(format!(
                "the CA certificate is larger than {MAX_CA_BYTES} bytes"
            ))
        })?;
    let pem = String::from_utf8(body)
        .ok()
        .filter(|pem| orbivisor_peer::pki::certs(pem).is_ok())
        .ok_or_else(|| invalid("the address is not an Orbivisor cluster (no CA certificate)"))?;
    single_cert(&pem)?;
    Ok(pem)
}

/// 시간 제한 밖의 연결·TLS 오류를 정해진 말로 바꾼다(원격이 준 말을 옮기지 않게).
fn plain(e: RemoteError) -> RemoteError {
    match e {
        RemoteError::Unreachable(m) if m.starts_with("timed out") => RemoteError::Unreachable(m),
        RemoteError::Unreachable(_) => unreachable("cannot connect"),
        RemoteError::Tls(_) => RemoteError::Tls("TLS handshake failed".into()),
        e => e,
    }
}

/// PEM의 인증서 하나. 덧붙인 다른 CA를 믿게 되지 않게 둘 이상이면 받지 않는다.
fn single_cert(pem: &str) -> Result<CertificateDer<'static>, RemoteError> {
    let mut certs = orbivisor_peer::pki::certs(pem).map_err(invalid)?;
    if certs.len() != 1 {
        return Err(invalid("the remote CA must be a single certificate"));
    }
    Ok(certs.remove(0))
}

/// 원격 클러스터 하나의 클라이언트. 경로는 `/api/v1` 아래 경로다(예: `/vms`).
#[derive(Clone)]
pub struct RemoteClient {
    target: Target,
    config: Arc<ClientConfig>,
    /// 저장한 토큰(`Bearer`). 없으면 익명(계획 122 — 아이디·암호 로그인)이다.
    authorization: Option<HeaderValue>,
}

// 토큰이 로그에 나가지 않게 주소만 보인다.
impl std::fmt::Debug for RemoteClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteClient")
            .field("authority", &self.target.authority)
            .finish_non_exhaustive()
    }
}

impl RemoteClient {
    /// `ca_pem`(정확히 인증서 하나)이 서명한 인증서만 믿는다(호스트 이름은 보지 않는다). `token`은
    /// 원격의 API 토큰이다.
    pub fn new(url: &str, ca_pem: &str, token: &str) -> Result<Self, RemoteError> {
        let mut authorization = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| invalid("the API token is not a valid header value"))?;
        authorization.set_sensitive(true);
        Ok(Self {
            authorization: Some(authorization),
            ..Self::anonymous(url, ca_pem)?
        })
    }

    /// 토큰 없는 클라이언트(계획 122 §4 — 로그인해 토큰을 받을 때). TLS는 [`Self::new`]와 같이 `ca_pem`만 믿는다.
    pub fn anonymous(url: &str, ca_pem: &str) -> Result<Self, RemoteError> {
        let target = Target::parse(url)?;
        let mut roots = RootCertStore::empty();
        // 원격이 CA를 교체하는 동안은 둘이다. 하나하나 지문을 확인해 저장한 것이다.
        for ca in orbivisor_peer::pki::certs(ca_pem).map_err(invalid)? {
            roots.add(ca).map_err(invalid)?;
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let webpki = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
            .build()
            .map_err(invalid)?;
        let mut config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(invalid)?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyName(webpki)))
            .with_no_client_auth();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Self {
            target,
            config: Arc::new(config),
            authorization: None,
        })
    }

    /// `GET <path>`의 JSON 본문(4 MiB까지). 2xx가 아니면 [`RemoteError::Status`].
    pub async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, RemoteError> {
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        let response = self
            .request(Method::GET, path, headers, Empty::<Bytes>::new())
            .await?;
        let body = success(response, MAX_JSON_BYTES, path).await?;
        serde_json::from_slice(&body).map_err(|e| {
            invalid(format!(
                "the remote cluster answered invalid JSON for {path}: {e}"
            ))
        })
    }

    /// JSON 요청 하나(계획 122 §4 — 로그인 흐름): `cookie`가 있으면 `Cookie`로 보내고, 상태·JSON 본문(4 MiB까지, JSON이
    /// 아니면 `null`)·첫 `Set-Cookie`의 `이름=값`을 돌려준다. 상태로 실패하지 않는다(부르는 쪽이 본다).
    pub async fn exchange(
        &self,
        method: Method,
        path: &str,
        body: Option<&serde_json::Value>,
        cookie: Option<&str>,
    ) -> Result<Exchange, RemoteError> {
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        if let Some(c) = cookie {
            let mut v = HeaderValue::from_str(c).map_err(invalid)?;
            v.set_sensitive(true);
            headers.insert(hyper::header::COOKIE, v);
        }
        let bytes = match body {
            Some(b) => {
                headers.insert(
                    hyper::header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json"),
                );
                Bytes::from(serde_json::to_vec(b).map_err(invalid)?)
            }
            None => Bytes::new(),
        };
        let response = self
            .request(method, path, headers, http_body_util::Full::new(bytes))
            .await?;
        let status = response.status().as_u16();
        let set_cookie = response
            .headers()
            .get(hyper::header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .map(str::to_string);
        let retry_after = response
            .headers()
            .get(hyper::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let mut body = response.into_body();
        let json = read_limited(&mut body, MAX_JSON_BYTES)
            .await?
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or(serde_json::Value::Null);
        Ok(Exchange {
            status,
            body: json,
            set_cookie,
            retry_after,
        })
    }

    /// 조건부 `GET <path>`(계획 90-2 — fleet 인벤토리): `etag`를 주면 `If-None-Match`로 보내 바뀌지 않았으면
    /// [`Conditional::NotModified`]. gzip으로 받고(`Accept-Encoding: gzip`) 풀어 JSON으로 읽는다(푼 뒤 16 MiB까지).
    /// 2xx·304가 아니면 [`RemoteError::Status`].
    pub async fn get_conditional<T: DeserializeOwned>(
        &self,
        path: &str,
        etag: Option<&str>,
    ) -> Result<Conditional<T>, RemoteError> {
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
        if let Some(etag) = etag {
            let value = HeaderValue::from_str(&format!("\"{etag}\""))
                .map_err(|_| invalid("the ETag is not a valid header value"))?;
            headers.insert(IF_NONE_MATCH, value);
        }
        let response = self
            .request(Method::GET, path, headers, Empty::<Bytes>::new())
            .await?;
        if response.status() == hyper::StatusCode::NOT_MODIFIED {
            return Ok(Conditional::NotModified);
        }
        let got_etag = response
            .headers()
            .get(ETAG)
            .and_then(|v| v.to_str().ok())
            .map(|v| {
                v.trim()
                    .trim_start_matches("W/")
                    .trim_matches('"')
                    .to_string()
            });
        let gzip = response
            .headers()
            .get(CONTENT_ENCODING)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("gzip"));
        let body = success(response, MAX_CONDITIONAL_BYTES, path).await?;
        let body = if gzip {
            gunzip(&body, MAX_CONDITIONAL_BYTES)
                .map_err(|e| invalid(format!("cannot decompress {path}: {e}")))?
        } else {
            body
        };
        let value = serde_json::from_slice(&body).map_err(|e| {
            invalid(format!(
                "the remote cluster answered invalid JSON for {path}: {e}"
            ))
        })?;
        Ok(Conditional::Changed {
            value,
            etag: got_etag,
        })
    }

    /// 요청 하나를 보내고 응답을 그대로 돌려준다(상태를 보지 않고 본문 한도도 없다). 본문은 흘려
    /// 보내고, 보내는 본문과 받는 본문 모두 조각 사이가 60초를 넘으면 끊는다. 응답 헤더는 본문을 다
    /// 보낸 뒤 10초까지 기다린다. `headers`에 더해 `Host`와 `Authorization`(저장한 토큰)을 이
    /// 클라이언트가 채운다.
    pub async fn request<B>(
        &self,
        method: Method,
        path_and_query: &str,
        headers: HeaderMap,
        body: B,
    ) -> Result<Response<RemoteBody>, RemoteError>
    where
        B: Body<Data = Bytes> + Send + Unpin + 'static,
        B::Error: Into<BoxError>,
    {
        self.request_with_timeout(method, path_and_query, headers, body, HEADER_TIMEOUT)
            .await
    }

    /// [`Self::request`]와 같되 응답 헤더를 본문을 다 보낸 뒤 `header_timeout`까지 기다린다. 받는 쪽이
    /// 큰 파일을 내려 쓰고 답하는 업로드가 쓴다.
    pub async fn request_with_timeout<B>(
        &self,
        method: Method,
        path_and_query: &str,
        headers: HeaderMap,
        body: B,
        header_timeout: Duration,
    ) -> Result<Response<RemoteBody>, RemoteError>
    where
        B: Body<Data = Bytes> + Send + Unpin + 'static,
        B::Error: Into<BoxError>,
    {
        let mut request = Request::builder()
            .method(method)
            .uri(self.target.uri(path_and_query)?)
            .body(body)
            .map_err(invalid)?;
        *request.headers_mut() = headers;
        request.headers_mut().insert(
            HOST,
            HeaderValue::from_str(&self.target.authority).map_err(invalid)?,
        );
        if let Some(a) = &self.authorization {
            request.headers_mut().insert(AUTHORIZATION, a.clone());
        }
        send(&self.target, self.config.clone(), request, header_timeout).await
    }
}

/// [`RemoteClient::exchange`]의 답
pub struct Exchange {
    pub status: u16,
    pub body: serde_json::Value,
    /// 첫 `Set-Cookie`의 `이름=값`(세션 — 로그에 넣지 않는다)
    pub set_cookie: Option<String>,
    pub retry_after: Option<String>,
}

// 세션 쿠키와 본문(토큰 비밀일 수 있음)이 로그에 나가지 않게 상태만 보인다.
impl std::fmt::Debug for Exchange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Exchange")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl Exchange {
    /// 오류 본문의 `code`·`message`(없으면 빈 글·상태 이름)
    pub fn error(&self) -> (String, String) {
        let s = |k: &str| {
            self.body
                .get(k)
                .and_then(|v| v.as_str())
                .map(str::to_string)
        };
        (
            s("code").unwrap_or_default(),
            s("message").unwrap_or_else(|| format!("HTTP {}", self.status)),
        )
    }
}

/// [`RemoteClient::get_conditional`]의 답
#[derive(Debug)]
pub enum Conditional<T> {
    /// 304 — 준 `ETag`와 같다
    NotModified,
    /// 새 값과 그 `ETag`(머리가 없으면 없음)
    Changed { value: T, etag: Option<String> },
}

/// gzip 본문을 `limit`바이트까지 푼다(넘으면 오류 — 압축 폭탄).
pub(crate) fn gunzip(data: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(data)
        .take(limit as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| e.to_string())?;
    if out.len() > limit {
        return Err(format!("larger than {limit} bytes"));
    }
    Ok(out)
}

/// 원격 클러스터와 연 WebSocket
pub type RemoteSocket = WebSocketStream<TlsStream<TcpStream>>;

impl RemoteClient {
    /// `/api/v1` 아래 `path_and_query`로 WebSocket을 연다. `headers`에 더해 `Host`·`Authorization`(저장한 토큰)과
    /// WebSocket 머리를 채운다. TCP·TLS는 10초, 핸드셰이크 응답은 10초까지 기다린다. 원격이 101이 아니게 답하면
    /// [`RemoteError::Status`]의 둘째 값이 오류 본문의 `code`(없으면 상태 이름)다 — 중계가 닫는 까닭으로 옮긴다.
    pub async fn websocket(
        &self,
        path_and_query: &str,
        headers: HeaderMap,
    ) -> Result<RemoteSocket, RemoteError> {
        let uri = self.target.uri(path_and_query)?;
        let mut request = format!("wss://{}{uri}", self.target.authority)
            .into_client_request()
            .map_err(invalid)?;
        for (name, value) in &headers {
            request.headers_mut().append(name, value.clone());
        }
        request.headers_mut().insert(
            HOST,
            HeaderValue::from_str(&self.target.authority).map_err(invalid)?,
        );
        if let Some(a) = &self.authorization {
            request.headers_mut().insert(AUTHORIZATION, a.clone());
        }
        let tls = connect(&self.target, self.config.clone()).await?;
        let handshake = tokio_tungstenite::client_async(request, tls);
        match tokio::time::timeout(HEADER_TIMEOUT, handshake).await {
            Err(_) => Err(unreachable("timed out waiting for a response")),
            Ok(Ok((socket, _))) => Ok(socket),
            Ok(Err(tokio_tungstenite::tungstenite::Error::Http(response))) => {
                let status = response.status();
                let code = response
                    .body()
                    .as_deref()
                    .and_then(|b| serde_json::from_slice::<serde_json::Value>(b).ok())
                    .and_then(|v| v.get("code")?.as_str().map(str::to_string))
                    .unwrap_or_else(|| status.canonical_reason().unwrap_or("error").to_string());
                Err(RemoteError::Status(status.as_u16(), code))
            }
            Ok(Err(e)) => Err(unreachable(e)),
        }
    }
}

/// 연결 하나를 이어 쓰는 요청(계획 196 — 작은 구역을 많이 읽을 때 요청마다 TLS를 새로 맺지 않는다). 저장한 토큰은 보내지 않는다.
pub struct RemoteConnection {
    target: Target,
    config: Arc<ClientConfig>,
    sender: Option<SendRequest<IdleTimeout<Full<Bytes>>>>,
}

impl RemoteClient {
    /// 같은 CA만 믿고 토큰 없이 `url`에 붙는 연결. 첫 요청 때 맺는다.
    pub fn connection(&self, url: &str) -> Result<RemoteConnection, RemoteError> {
        Ok(RemoteConnection {
            target: Target::parse(url)?,
            config: self.config.clone(),
            sender: None,
        })
    }
}

impl RemoteConnection {
    /// 2xx의 본문(`limit`까지), 아니면 [`RemoteError::Status`]. 이어 쓰던 연결이 끊겼으면 새로 맺어 한 번 더 보내므로 되풀이해도 되는
    /// 요청에만 쓴다.
    pub async fn request(
        &mut self,
        method: Method,
        path_and_query: &str,
        headers: HeaderMap,
        body: Bytes,
        limit: usize,
        header_timeout: Duration,
    ) -> Result<Vec<u8>, RemoteError> {
        let uri = self.target.uri(path_and_query)?;
        let host = HeaderValue::from_str(&self.target.authority).map_err(invalid)?;
        let request = || {
            let (body, method) = (Full::new(body.clone()), method.clone());
            let mut request = Request::new(IdleTimeout::new(body, None));
            *request.method_mut() = method;
            *request.uri_mut() = uri.clone();
            *request.headers_mut() = headers.clone();
            request.headers_mut().insert(HOST, host.clone());
            request
        };
        if let Some(mut sender) = self.sender.take()
            && sender.ready().await.is_ok()
        {
            match answer(
                &mut sender,
                request(),
                limit,
                header_timeout,
                path_and_query,
            )
            .await
            {
                Err(RemoteError::Unreachable(_)) => {}
                done => {
                    self.sender = done.is_ok().then_some(sender);
                    return done;
                }
            }
        }
        let tls = connect(&self.target, self.config.clone()).await?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .map_err(unreachable)?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        let done = answer(
            &mut sender,
            request(),
            limit,
            header_timeout,
            path_and_query,
        )
        .await;
        self.sender = done.is_ok().then_some(sender);
        done
    }
}

async fn answer(
    sender: &mut SendRequest<IdleTimeout<Full<Bytes>>>,
    request: Request<IdleTimeout<Full<Bytes>>>,
    limit: usize,
    header_timeout: Duration,
    what: &str,
) -> Result<Vec<u8>, RemoteError> {
    let response = tokio::time::timeout(header_timeout, sender.send_request(request))
        .await
        .map_err(|_| unreachable("timed out waiting for a response"))?
        .map_err(unreachable)?;
    success(
        response.map(|body| IdleTimeout::new(body, None)),
        limit,
        what,
    )
    .await
}

/// 원격 클러스터와 HTTP Upgrade로 연 날 바이트 연결(계획 90-6 통로)
pub type RemoteUpgraded = TokioIo<hyper::upgrade::Upgraded>;

/// 앞단 프록시가 Upgrade를 넘기지 않을 때의 문구(설계 §8.2)
pub const NO_UPGRADE: &str = "the API endpoint does not pass HTTP upgrade; if a front proxy (HAProxy, nginx) sits before \
     the API, forward the Connection and Upgrade headers";

impl RemoteClient {
    /// 같은 CA·토큰으로 다른 주소(`url`)에 요청하는 클라이언트(계획 90-6 — 통로가 대상 노드의 API에 바로 붙을 때)
    pub fn at(&self, url: &str) -> Result<Self, RemoteError> {
        Ok(Self {
            target: Target::parse(url)?,
            config: self.config.clone(),
            authorization: self.authorization.clone(),
        })
    }

    /// `GET <path>`를 HTTP/1.1 Upgrade(`Connection: Upgrade`, `Upgrade: <protocol>`)로 보내 101이면 날 바이트 연결을
    /// 돌려준다(계획 90-6 통로). `headers`에 더해 `Host`·`Authorization`(저장한 토큰)을 채운다. TCP·TLS는 10초, 응답은
    /// 10초까지 기다린다(부르는 쪽이 더 짧게 끊을 수 있다). 101이 아니면 [`RemoteError::Status`](오류 본문의 `message`),
    /// 426이거나 2xx이거나 101의 `Upgrade`가 다르면 앞단이 Upgrade를 넘기지 않은 것으로 보고 [`NO_UPGRADE`].
    pub async fn upgrade(
        &self,
        path_and_query: &str,
        headers: HeaderMap,
        protocol: &str,
    ) -> Result<RemoteUpgraded, RemoteError> {
        let mut request = Request::get(self.target.uri(path_and_query)?)
            .body(Empty::<Bytes>::new())
            .map_err(invalid)?;
        *request.headers_mut() = headers;
        let h = request.headers_mut();
        h.insert(
            HOST,
            HeaderValue::from_str(&self.target.authority).map_err(invalid)?,
        );
        if let Some(a) = &self.authorization {
            h.insert(AUTHORIZATION, a.clone());
        }
        h.insert(CONNECTION, HeaderValue::from_static("upgrade"));
        h.insert(UPGRADE, HeaderValue::from_str(protocol).map_err(invalid)?);
        let tls = connect(&self.target, self.config.clone()).await?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .map_err(unreachable)?;
        tokio::spawn(async move {
            let _ = connection.with_upgrades().await;
        });
        let response = tokio::time::timeout(HEADER_TIMEOUT, sender.send_request(request))
            .await
            .map_err(|_| unreachable("timed out waiting for a response"))?
            .map_err(unreachable)?;
        let status = response.status();
        if status != hyper::StatusCode::SWITCHING_PROTOCOLS {
            if status == hyper::StatusCode::UPGRADE_REQUIRED || status.is_success() {
                return Err(RemoteError::Status(status.as_u16(), NO_UPGRADE.into()));
            }
            let response = response.map(|body| IdleTimeout::new(body, None));
            return Err(success(response, 0, path_and_query)
                .await
                .err()
                .unwrap_or_else(|| RemoteError::Status(status.as_u16(), NO_UPGRADE.into())));
        }
        let agreed = response
            .headers()
            .get(UPGRADE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case(protocol));
        if !agreed {
            return Err(invalid(NO_UPGRADE));
        }
        let upgraded = hyper::upgrade::on(response).await.map_err(unreachable)?;
        Ok(TokioIo::new(upgraded))
    }
}

/// [`RemoteClient::request`] 응답의 본문(조각 사이 60초 제한)
pub type RemoteBody = IdleTimeout<Incoming>;

/// 연결할 곳
#[derive(Clone)]
struct Target {
    /// 연결할 호스트(IPv6 주소는 괄호 없이)
    host: String,
    port: u16,
    /// `Host` 헤더 값(URL의 `<호스트>[:포트]` 그대로)
    authority: String,
}

impl Target {
    fn parse(url: &str) -> Result<Self, RemoteError> {
        let url = normalize_url(url).map_err(invalid)?;
        let authority = url["https://".len()..].to_string();
        let (host, port) = match authority.strip_prefix('[') {
            Some(v6) => {
                let (host, after) = v6.split_once(']').unwrap_or((v6, ""));
                (host, after.strip_prefix(':'))
            }
            None => match authority.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (authority.as_str(), None),
            },
        };
        let port = match port {
            Some(port) => port.parse().map_err(invalid)?,
            None => 443,
        };
        Ok(Self {
            host: host.to_string(),
            port,
            authority,
        })
    }

    /// `/api/v1` 아래 경로(`/`로 시작)의 요청 URI
    fn uri(&self, path_and_query: &str) -> Result<Uri, RemoteError> {
        if !path_and_query.starts_with('/') {
            return Err(invalid(format!("invalid remote path {path_and_query:?}")));
        }
        format!("/api/v1{path_and_query}")
            .parse()
            .map_err(|_| invalid(format!("invalid remote path {path_and_query:?}")))
    }
}

/// 새 연결을 열어 요청 하나를 보내고 응답 헤더를 본문을 다 보낸 뒤 `header_timeout`까지 기다린다.
async fn send<B>(
    target: &Target,
    config: Arc<ClientConfig>,
    request: Request<B>,
    header_timeout: Duration,
) -> Result<Response<RemoteBody>, RemoteError>
where
    B: Body<Data = Bytes> + Send + Unpin + 'static,
    B::Error: Into<BoxError>,
{
    let (parts, body) = request.into_parts();
    let (sent_tx, sent_rx) = oneshot::channel();
    // 본문이 없으면 곧바로 응답 헤더 시간 제한을 센다.
    let sent_tx = (!body.is_end_stream()).then_some(sent_tx);
    let request = Request::from_parts(parts, IdleTimeout::new(body, sent_tx));
    let tls = connect(target, config).await?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
        .await
        .map_err(unreachable)?;
    tokio::spawn(async move {
        let _ = connection.await;
    });
    // 응답 헤더는 본문을 다 보낸 뒤(또는 보내기를 그만둔 뒤) `header_timeout`까지 기다린다.
    let header_deadline = async {
        let _ = sent_rx.await;
        tokio::time::sleep(header_timeout).await;
    };
    let response = tokio::select! {
        response = sender.send_request(request) => response.map_err(unreachable)?,
        () = header_deadline => return Err(unreachable("timed out waiting for a response")),
    };
    Ok(response.map(|body| IdleTimeout::new(body, None)))
}

/// TCP와 TLS를 연다.
async fn connect(
    target: &Target,
    config: Arc<ClientConfig>,
) -> Result<TlsStream<TcpStream>, RemoteError> {
    // IP 주소면 SNI를 보내지 않는다(rustls가 알아서 뺀다).
    let name = ServerName::try_from(target.host.clone())
        .map_err(|_| invalid(format!("invalid host name {}", target.host)))?;
    let connector = TlsConnector::from(config);
    let result = tokio::time::timeout(CONNECT_TIMEOUT, async {
        let tcp = TcpStream::connect((target.host.as_str(), target.port))
            .await
            .map_err(unreachable)?;
        connector.connect(name, tcp).await.map_err(|e| {
            // 핸드셰이크 중 원격이 연결을 끊으면(멈추는 중인 서버 등) 인증서 문제가 아니라 닿지 못한 것이다.
            use std::io::ErrorKind::{
                BrokenPipe, ConnectionAborted, ConnectionReset, UnexpectedEof,
            };
            match e.kind() {
                ConnectionReset | ConnectionAborted | BrokenPipe | UnexpectedEof => unreachable(e),
                _ => RemoteError::Tls(e.to_string()),
            }
        })
    })
    .await;
    match result {
        Err(_) => Err(unreachable("timed out connecting")),
        Ok(result) => result,
    }
}

/// 2xx면 본문(`limit`까지), 아니면 [`RemoteError::Status`]
async fn success(
    response: Response<RemoteBody>,
    limit: usize,
    what: &str,
) -> Result<Vec<u8>, RemoteError> {
    let status = response.status();
    let mut body = response.into_body();
    if status.is_success() {
        return read_limited(&mut body, limit)
            .await?
            .ok_or_else(|| invalid(format!("{what} is larger than {limit} bytes")));
    }
    // 오류 본문의 `message`(Orbivisor 오류 응답), 없으면 상태 이름
    let message = read_limited(&mut body, MAX_ERROR_BYTES)
        .await
        .ok()
        .flatten()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v.get("message")?.as_str().map(str::to_string))
        .unwrap_or_else(|| status.canonical_reason().unwrap_or("error").to_string());
    Err(RemoteError::Status(status.as_u16(), message))
}

/// 본문을 `limit`까지 읽는다. 넘으면 None.
async fn read_limited(body: &mut RemoteBody, limit: usize) -> Result<Option<Vec<u8>>, RemoteError> {
    let mut out = Vec::new();
    while let Some(frame) = body.frame().await {
        let Ok(data) = frame.map_err(unreachable)?.into_data() else {
            continue;
        };
        if out.len() + data.len() > limit {
            return Ok(None);
        }
        out.extend_from_slice(&data);
    }
    Ok(Some(out))
}

/// 조각 사이가 60초를 넘으면 오류로 끝나는 본문. `done`은 본문이 끝나거나 버려질 때 닫힌다.
pub struct IdleTimeout<B> {
    inner: B,
    idle: Pin<Box<Sleep>>,
    done: Option<oneshot::Sender<()>>,
}

impl<B> IdleTimeout<B> {
    fn new(inner: B, done: Option<oneshot::Sender<()>>) -> Self {
        Self {
            inner,
            idle: Box::pin(tokio::time::sleep(IDLE_TIMEOUT)),
            done,
        }
    }
}

impl<B> Body for IdleTimeout<B>
where
    B: Body<Data = Bytes> + Unpin,
    B::Error: Into<BoxError>,
{
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        let this = &mut *self;
        match Pin::new(&mut this.inner).poll_frame(cx) {
            Poll::Ready(frame) => {
                this.idle.as_mut().reset(Instant::now() + IDLE_TIMEOUT);
                if !matches!(frame, Some(Ok(_))) {
                    this.done.take();
                }
                Poll::Ready(frame.map(|f| f.map_err(Into::into)))
            }
            Poll::Pending => match this.idle.as_mut().poll(cx) {
                Poll::Ready(()) => {
                    this.done.take();
                    Poll::Ready(Some(Err("timed out waiting for body data".into())))
                }
                Poll::Pending => Poll::Pending,
            },
        }
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

/// 원격 CA가 서명했는지는 확인하고 이름이 맞지 않는 것만 받아들인다.
#[derive(Debug)]
struct AnyName(Arc<WebPkiServerVerifier>);

impl ServerCertVerifier for AnyName {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        // webpki는 서명·기간을 먼저 확인하고 이름은 마지막에 본다.
        match self
            .0
            .verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
        {
            Err(rustls::Error::InvalidCertificate(
                CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. },
            )) => Ok(ServerCertVerified::assertion()),
            other => other,
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.0.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.0.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_verify_schemes()
    }
}

/// 서버 인증서를 검증하지 않는다(CA를 받을 때만 쓴다). 핸드셰이크 서명은 확인한다.
#[derive(Debug)]
struct AnyCert {
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for AnyCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_split_host_and_port() {
        for (url, host, port, authority) in [
            ("https://h", "h", 443, "h"),
            ("https://h:8443/", "h", 8443, "h:8443"),
            ("https://10.0.0.1:8443", "10.0.0.1", 8443, "10.0.0.1:8443"),
            ("https://[::1]", "::1", 443, "[::1]"),
            ("https://[::1]:8443", "::1", 8443, "[::1]:8443"),
        ] {
            let t = Target::parse(url).unwrap();
            assert_eq!(
                (t.host.as_str(), t.port, t.authority.as_str()),
                (host, port, authority),
                "{url}"
            );
        }
        assert!(matches!(
            Target::parse("http://h"),
            Err(RemoteError::Invalid(_))
        ));
    }

    #[test]
    fn gzip_bodies_are_limited() {
        use std::io::Write;
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(&[b'a'; 1000]).unwrap();
        let gz = enc.finish().unwrap();
        assert_eq!(gunzip(&gz, 1000).unwrap().len(), 1000);
        assert!(gunzip(&gz, 999).is_err());
        assert!(gunzip(b"not gzip", 1000).is_err());
    }

    #[test]
    fn paths_go_under_api_v1() {
        let t = Target::parse("https://h").unwrap();
        assert_eq!(t.uri("/vms?x=1").unwrap(), "/api/v1/vms?x=1");
        for bad in ["vms", "", "/a b"] {
            assert!(matches!(t.uri(bad), Err(RemoteError::Invalid(_))), "{bad}");
        }
    }
}
