//! Orbivisor REST API 클라이언트.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use reqwest::header::{HeaderMap, HeaderValue};
use reqwest::{Method, RequestBuilder, StatusCode};
use serde_json::Value;

/// Task가 이보다 오래 끝나지 않으면 기다리기를 그만둔다. Task 실행기의 제한 시간(10분)보다 길다.
const TASK_WAIT: Duration = Duration::from_secs(15 * 60);

/// 라이브 마이그레이션 Task를 기다리는 시간. 마이그레이션은 서버 설정(로컬 디스크 복사의
/// `[migration] disk_timeout`과 메모리의 `timeout`)만큼 걸릴 수 있다.
pub const MIGRATE_WAIT: Duration = Duration::from_secs(24 * 60 * 60);

/// 백업·복원 Task를 기다리는 시간. 디스크를 모두 복사하므로 Task 실행기는 시간 제한을 두지 않는다.
pub const BACKUP_WAIT: Duration = Duration::from_secs(24 * 60 * 60);

/// VM 가져오기 Task를 기다리는 시간. 디스크를 모두 옮기므로 Task 실행기는 시간 제한을 두지 않는다.
pub const IMPORT_WAIT: Duration = Duration::from_secs(24 * 60 * 60);

/// 노드 업그레이드 Task를 기다리는 시간. 큰 업그레이드는 오래 걸리므로 Task 실행기는 시간 제한을 두지 않는다.
pub const UPGRADE_WAIT: Duration = Duration::from_secs(24 * 60 * 60);

/// 노드 비우기 Task를 기다리는 시간. VM마다 마이그레이션(서버 `[migration] timeout`)을 하나씩 하므로 Task
/// 실행기는 시간 제한을 두지 않는다.
pub const DRAIN_WAIT: Duration = Duration::from_secs(24 * 60 * 60);

/// Ceph Task를 기다리는 시간. 꾸러미 설치(`[ceph] install_timeout_secs`, 기본 30분씩)와 데몬 대기가 이어지므로 Task
/// 실행기는 시간 제한을 두지 않는다.
pub const CEPH_WAIT: Duration = Duration::from_secs(2 * 60 * 60);

/// Task 조회 요청 하나의 제한 시간. 서버가 응답하지 않아도 전체 기다리기 제한(`TASK_WAIT`)이 지켜지게 한다.
const TASK_POLL_TIMEOUT: Duration = Duration::from_secs(30);

/// 실행 중인 VM의 하드웨어를 바꾼 `PUT /vms/{key}`가 만든 핫플러그 Task의 id를 담는 응답 헤더
pub const TASK_HEADER: &str = "orbivisor-task";

/// 응답 헤더의 핫플러그 Task id([`TASK_HEADER`]). 없으면 Task를 만들지 않았다.
pub fn task_header(headers: &HeaderMap) -> Option<String> {
    headers
        .get(TASK_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

/// 요청은 됐지만 알릴 것이 있을 때(cloud-init `user_data`가 만든 user-data를 덮음) 영어 문장 하나를 담는 응답 헤더
pub const WARNING_HEADER: &str = "orbivisor-warning";

/// 응답 헤더의 경고([`WARNING_HEADER`]). 없으면 None이다.
pub fn warning_header(headers: &HeaderMap) -> Option<String> {
    headers
        .get(WARNING_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

/// 검증 없이 받는 CA 인증서 본문의 최대 크기
const CA_MAX_BYTES: usize = 64 * 1024;

/// CA를 받을 때 서버에 연결하는 제한 시간
const CA_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// CA를 받는 요청 전체의 제한 시간. 응답하지 않는 서버에서 `login`이 멈추지 않게 한다.
const CA_TIMEOUT: Duration = Duration::from_secs(30);

/// API 오류 응답. 보일 때는 `메시지 (코드)`이고, 명령이 코드와 `details`를 보고 더 알릴 수 있다.
#[derive(Debug)]
pub struct ApiError {
    pub code: String,
    pub message: String,
    pub details: Value,
    /// 응답의 `Retry-After`(초 — 429 `ai_busy`·`ai_budget`)
    pub retry_after: Option<u64>,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}

impl std::error::Error for ApiError {}

/// 로그인하지 않았거나 토큰이 더 이상 맞지 않다(401 `unauthorized`). 명령이 오류 타입으로 알아본다.
#[derive(Debug)]
pub struct NotLoggedIn;

impl std::fmt::Display for NotLoggedIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("not logged in or the token is no longer valid; run `orbivisorctl login`")
    }
}

impl std::error::Error for NotLoggedIn {}

/// 이름·키를 API 경로의 한 조각으로 넣을 때 쓴다. RFC 3986 unreserved(영문·숫자·`-._~`) 밖은 UTF-8
/// 바이트마다 `%XX`로 바꾼다(OIDC 사용자 이름의 `+`·`@` 등이 서버에서 같은 이름으로 풀리게).
pub fn seg(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// 실패한 응답을 오류로: 401 `unauthorized`는 [`NotLoggedIn`], `{code, message}` 몸은 [`ApiError`], 그 밖은 상태와 몸 그대로.
pub(crate) fn failure(status: StatusCode, headers: &HeaderMap, body: &Value) -> anyhow::Error {
    if status == StatusCode::UNAUTHORIZED && body["code"] == "unauthorized" {
        return NotLoggedIn.into();
    }
    match (body["message"].as_str(), body["code"].as_str()) {
        (Some(message), Some(code)) => ApiError {
            code: code.into(),
            message: message.into(),
            details: body["details"].clone(),
            retry_after: headers
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse().ok()),
        }
        .into(),
        _ => anyhow::anyhow!("{status}: {body}"),
    }
}

/// 쓰기를 한 도구(설정 이력·사용량의 출처 `Orbivisor-Client`)
const CLIENT: &str = concat!("cli/", env!("CARGO_PKG_VERSION"));

#[derive(Clone)]
pub struct Client {
    pub base: String,
    pub(crate) http: reqwest::Client,
    pub token: Option<String>,
    /// 서버의 클러스터 CA(PEM). 있으면 서버 인증서를 이 CA로만 확인한다(콘솔 WebSocket도).
    pub ca_pem: Option<String>,
}

impl Client {
    pub fn new(base: &str, token: Option<String>, ca_pem: Option<String>) -> anyhow::Result<Self> {
        // 바꾼 것의 출처(설정 이력·사용량의 "무엇으로") — 모든 요청에
        let mut headers = HeaderMap::new();
        headers.insert("orbivisor-client", HeaderValue::from_static(CLIENT));
        let mut http = reqwest::Client::builder().default_headers(headers);
        if let Some(pem) = &ca_pem {
            // CA를 교체하는 동안은 둘이다.
            http = http.tls_certs_only(reqwest::Certificate::from_pem_bundle(pem.as_bytes())?);
        }
        Ok(Self {
            base: base.trim_end_matches('/').to_string(),
            http: http.build()?,
            token,
            ca_pem,
        })
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}/api/v1{path}", self.base)
    }

    pub fn request(&self, method: Method, path: &str) -> RequestBuilder {
        let r = self.http.request(method, self.url(path));
        match &self.token {
            Some(t) => r.bearer_auth(t),
            None => r,
        }
    }

    /// 성공하면 본문(JSON, 없으면 null), 실패하면 API 오류의 메시지와 코드
    pub async fn send(&self, r: RequestBuilder) -> anyhow::Result<Value> {
        Ok(self.send_with_headers(r).await?.1)
    }

    /// `send`와 같고 성공한 응답의 헤더도 돌려준다(`PUT /vms/{key}`의 [`TASK_HEADER`]).
    pub async fn send_with_headers(&self, r: RequestBuilder) -> anyhow::Result<(HeaderMap, Value)> {
        let resp = r
            .send()
            .await
            .map_err(|e| {
                // 믿는 CA의 것이 아닌 서버: 중간자이거나, 클러스터가 CA를 교체했다.
                let cause = format!("{:?}", e);
                let e = anyhow::Error::new(e);
                if self.ca_pem.is_some() && cause.contains("UnknownIssuer") {
                    return e.context(
                        "the server's certificate is not from the pinned cluster CA; if the cluster replaced its CA, \
                         check the new fingerprint and run `orbivisorctl login --ca-fingerprint <new>`",
                    );
                }
                e
            })
            .with_context(|| format!("cannot reach {}", self.base))?;
        let status = resp.status();
        let headers = resp.headers().clone();
        let text = resp.text().await?;
        let body: Value = if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(Value::String(text))
        };
        if status.is_success() {
            return Ok((headers, body));
        }
        Err(failure(status, &headers, &body))
    }

    pub async fn get(&self, path: &str) -> anyhow::Result<Value> {
        self.send(self.request(Method::GET, path)).await
    }

    pub async fn post(&self, path: &str, body: &Value) -> anyhow::Result<Value> {
        self.send(self.request(Method::POST, path).json(body)).await
    }

    pub async fn put(&self, path: &str, body: &Value) -> anyhow::Result<Value> {
        self.send(self.request(Method::PUT, path).json(body)).await
    }

    pub async fn patch(&self, path: &str, body: &Value) -> anyhow::Result<Value> {
        self.send(self.request(Method::PATCH, path).json(body))
            .await
    }

    pub async fn delete(&self, path: &str) -> anyhow::Result<Value> {
        self.send(self.request(Method::DELETE, path)).await
    }

    /// 파일을 읽어 가며 본문으로 보낸다(이미지는 수 GB일 수 있다).
    pub async fn upload(
        &self,
        path: &str,
        query: &[(&str, &str)],
        file: &Path,
    ) -> anyhow::Result<Value> {
        let f = tokio::fs::File::open(file)
            .await
            .with_context(|| format!("cannot open {}", file.display()))?;
        let len = f.metadata().await?.len();
        let body = reqwest::Body::wrap_stream(tokio_util::io::ReaderStream::new(f));
        let r = self
            .request(Method::POST, path)
            .query(query)
            .header(reqwest::header::CONTENT_LENGTH, len)
            .body(body);
        self.send(r).await
    }

    /// Task가 끝날 때까지 기다린다. 실패했으면 그 오류를 돌려준다.
    pub async fn wait_task(&self, task: &Value) -> anyhow::Result<Value> {
        let id = task["id"].as_str().context("response has no task id")?;
        match self.poll_task(id, TASK_WAIT, |_| Ok(())).await? {
            Ok(task) => Ok(task),
            Err(task) => bail!(
                "task {id} did not finish in {} minutes (state: {}); is orbivisord running on node {}?",
                TASK_WAIT.as_secs() / 60,
                task["status"]["state"].as_str().unwrap_or("unknown"),
                task["spec"]["node"].as_str().unwrap_or("?")
            ),
        }
    }

    /// `wait_task`와 같지만 `wait`만큼 기다린다. 시간이 지나도 Task는 아직 돌고 있을 수 있다.
    pub async fn wait_task_for(&self, task: &Value, wait: Duration) -> anyhow::Result<Value> {
        self.wait_task_watch(task, wait, |_| Ok(())).await
    }

    /// `wait_task_for`와 같고 읽은 Task마다 `watch`를 부른다(진행률 알리기).
    pub async fn wait_task_watch(
        &self,
        task: &Value,
        wait: Duration,
        watch: impl FnMut(&Value) -> anyhow::Result<()>,
    ) -> anyhow::Result<Value> {
        let id = task["id"].as_str().context("response has no task id")?;
        match self.poll_task(id, wait, watch).await? {
            Ok(task) => Ok(task),
            Err(task) => bail!(
                "stopped waiting for task {id} after {} minutes (state: {}); it may still be running, see `orbivisorctl task get {id}`",
                wait.as_secs() / 60,
                task["status"]["state"].as_str().unwrap_or("unknown"),
            ),
        }
    }

    /// Task가 끝나면 `Ok(Task)`, 실패하면 오류, `wait`이 지나면 마지막으로 읽은 Task를 `Err`로.
    async fn poll_task(
        &self,
        id: &str,
        wait: Duration,
        mut watch: impl FnMut(&Value) -> anyhow::Result<()>,
    ) -> anyhow::Result<Result<Value, Value>> {
        let deadline = Instant::now() + wait;
        loop {
            let poll = self
                .request(Method::GET, &format!("/tasks/{}", seg(id)))
                .timeout(TASK_POLL_TIMEOUT);
            let task = self.send(poll).await?;
            watch(&task)?;
            match task["status"]["state"].as_str() {
                Some("succeeded") => return Ok(Ok(task)),
                Some("failed") => bail!(
                    "task {id} failed: {}",
                    task["status"]["error"].as_str().unwrap_or("unknown error")
                ),
                _ if Instant::now() > deadline => return Ok(Err(task)),
                _ => tokio::time::sleep(Duration::from_millis(200)).await,
            }
        }
    }
}

/// 서버의 CA 인증서(PEM)를 인증서 검증 없이 받는다. 받는 쪽은 지문을 확인해야 한다.
pub async fn fetch_ca(server: &str) -> anyhow::Result<String> {
    let http = reqwest::Client::builder()
        .tls_danger_accept_invalid_certs(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CA_CONNECT_TIMEOUT)
        .timeout(CA_TIMEOUT)
        .build()?;
    let url = format!("{}/api/v1/cluster/ca", server.trim_end_matches('/'));
    let mut resp = http
        .get(&url)
        .send()
        .await
        .with_context(|| format!("cannot reach {server}"))?;
    if !resp.status().is_success() {
        bail!(
            "cannot read the cluster CA from {server}: {}",
            resp.status()
        );
    }
    // 검증 없이 받는 본문이므로 크기를 제한한다.
    let too_big = || anyhow::anyhow!("the cluster CA from {server} is larger than 64 KiB");
    if resp
        .content_length()
        .is_some_and(|n| n > CA_MAX_BYTES as u64)
    {
        return Err(too_big());
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        if body.len() + chunk.len() > CA_MAX_BYTES {
            return Err(too_big());
        }
        body.extend_from_slice(&chunk);
    }
    String::from_utf8(body).context("the cluster CA is not valid UTF-8")
}

/// 인증서(PEM)의 SHA-256 지문(`sha256:<16진수>`). 인증서가 꼭 하나여야 한다: TLS는 PEM의 인증서를
/// 모두 믿으므로, 첫 것만 지문을 보면 중간자가 공개된 클러스터 CA 뒤에 제 CA를 붙일 수 있다.
pub fn fingerprint(pem: &str) -> anyhow::Result<String> {
    use rustls_pki_types::CertificateDer;
    use rustls_pki_types::pem::PemObject;
    use sha2::{Digest, Sha256};
    let mut certs = CertificateDer::pem_slice_iter(pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| anyhow::anyhow!("invalid certificate: {e}"))?;
    if certs.len() != 1 {
        bail!("the cluster CA must be exactly one certificate");
    }
    let der = certs.remove(0);
    Ok(format!("sha256:{}", hex::encode(Sha256::digest(&der))))
}

/// 이 기계의 opld 제어 소켓으로 보내는 요청(`oplctl cluster init|join|leave`)
pub async fn local(socket: &Path, path: &str, body: &Value) -> anyhow::Result<Value> {
    let http = reqwest::Client::builder().unix_socket(socket).build()?;
    let resp = http
        .post(format!("http://opld/v1{path}"))
        .json(body)
        .send()
        .await
        .with_context(|| {
            format!(
                "cannot reach orbivisord at {}; is it running?",
                socket.display()
            )
        })?;
    let status = resp.status();
    if status.is_success() {
        // 일회용 비밀번호 등이 들어 있을 수 있으니 해석 오류를 숨기지 않는다.
        return resp
            .json()
            .await
            .context("cannot parse the response from orbivisord");
    }
    let body: Value = resp.json().await.unwrap_or_default();
    match body["message"].as_str() {
        Some(message) => bail!("{message}"),
        None => bail!("request failed: {status}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 경로 조각은 RFC 3986 unreserved(영문·숫자·`-._~`) 밖을 모두 퍼센트 인코딩한다(UTF-8 바이트마다).
    #[test]
    fn path_segments_are_percent_encoded() {
        assert_eq!(seg("web-1.a_b~"), "web-1.a_b~");
        assert_eq!(
            seg("alice+ops@corp.com@okta"),
            "alice%2Bops%40corp.com%40okta"
        );
        assert_eq!(seg("a b/c?d#e%f"), "a%20b%2Fc%3Fd%23e%25f");
        assert_eq!(seg("é"), "%C3%A9");
        assert_eq!(seg(""), "");
    }

    /// 핫플러그 Task id는 `orbivisor-task` 헤더에서 읽고, 없으면 None이다.
    #[test]
    fn task_header_reads_the_hotplug_task_id() {
        let mut headers = HeaderMap::new();
        assert_eq!(task_header(&headers), None);
        headers.insert("orbivisor-revision", "7".parse().unwrap());
        assert_eq!(task_header(&headers), None);
        headers.insert("orbivisor-task", "t1".parse().unwrap());
        assert_eq!(task_header(&headers).as_deref(), Some("t1"));
    }

    /// 경고는 `orbivisor-warning` 헤더에서 읽는다.
    #[test]
    fn warning_header_reads_the_warning() {
        let mut headers = HeaderMap::new();
        assert_eq!(warning_header(&headers), None);
        headers.insert("orbivisor-warning", "user_data wins".parse().unwrap());
        assert_eq!(warning_header(&headers).as_deref(), Some("user_data wins"));
    }

    fn cert_pem(name: &str) -> String {
        rcgen::generate_simple_self_signed(vec![name.to_string()])
            .unwrap()
            .cert
            .pem()
    }

    #[test]
    fn fingerprint_format_and_determinism() {
        let a = cert_pem("a.example");
        let fp = fingerprint(&a).unwrap();
        let hex = fp.strip_prefix("sha256:").unwrap();
        assert_eq!(hex.len(), 64);
        assert!(hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        assert_eq!(fp, fingerprint(&a).unwrap());
        assert_ne!(fp, fingerprint(&cert_pem("b.example")).unwrap());
    }

    #[test]
    fn fingerprint_rejects_garbage() {
        assert!(fingerprint("not a pem").is_err());
        // 인증서 묶음은 받지 않는다(리뷰 1: 첫 것만 고정하면 나머지도 믿게 된다).
        let bundle = cert_pem("a.example") + &cert_pem("evil.example");
        assert!(fingerprint(&bundle).is_err());
    }

    /// 어떤 요청에도 `body`(JSON)로 답하는 HTTP 서버의 주소
    async fn serve_json(body: Value) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (mut s, _) = listener.accept().await.unwrap();
                let body = body.to_string();
                tokio::spawn(async move {
                    let mut buf = vec![0; 4096];
                    let mut req = Vec::new();
                    while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                        let n = s.read(&mut buf).await.unwrap();
                        if n == 0 {
                            return;
                        }
                        req.extend_from_slice(&buf[..n]);
                    }
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    s.write_all(resp.as_bytes()).await.unwrap();
                });
            }
        });
        format!("http://{addr}")
    }

    /// 모든 요청이 `Orbivisor-Client: cli/<판>`을 보낸다 — 선언형 적용만이 아니라 보통 명령으로 바꾼 것도 설정 이력·사용량의
    /// "무엇으로"에 CLI로 남는다.
    #[tokio::test]
    async fn every_request_says_it_comes_from_the_cli() {
        let (client, seen) = crate::fake_api::fake_api(|_, _| (200, json!({}))).await;
        client
            .send(client.request(Method::POST, "/vms/web/start"))
            .await
            .unwrap();
        let want = concat!("cli/", env!("CARGO_PKG_VERSION"));
        assert_eq!(seen.lock().unwrap()[0].client.as_deref(), Some(want));
    }

    /// 정한 시간이 지나면 기다리기를 그만두고, Task가 아직 돌 수 있다고 Task id와 함께 알린다.
    #[tokio::test]
    async fn wait_task_for_gives_up_after_the_given_time() {
        let id = "0b7f3a52-3f0e-4d5c-9a51-2b8f0c1d2e3f";
        let task = json!({ "id": id, "spec": { "node": "n1" }, "status": { "state": "running" } });
        let client = Client::new(&serve_json(task.clone()).await, None, None).unwrap();
        let err = client
            .wait_task_for(&task, Duration::ZERO)
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            format!(
                "stopped waiting for task {id} after 0 minutes (state: running); it may still be running, see `orbivisorctl task get {id}`"
            )
        );
        // 끝난 Task는 그대로 돌려준다.
        let done = json!({ "id": id, "status": { "state": "succeeded" } });
        let client = Client::new(&serve_json(done.clone()).await, None, None).unwrap();
        assert_eq!(
            client.wait_task_for(&done, MIGRATE_WAIT).await.unwrap(),
            done
        );
    }
}
