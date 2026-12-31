//! 도구 실행(계획 84 §5.2): 도구는 데몬 안에서 **그 사용자의 주체**를 실은 요청을 보통 API 라우터에 `oneshot`으로 보낸다.
//! 경로표·처리기 검사·비밀 가림이 REST와 한 길이라 "보이지 않는 VM은 404"·"감사는 admin만"이 같은 코드다.
//!
//! - 부를 수 있는 길은 고정 허용 표 [`AI_ROUTES`]뿐이다 — GET과 알려진 미리 보기 POST. 쓰기 경로가 아예 없다(시험으로 고정).
//! - 도구 호출마다 주체를 다시 푼다([`AppState::live_principal`]): 사용자가 지워졌거나, 차례를 시작한 세션이 끝났거나,
//!   API 토큰이 폐기됐으면 도구가 실패하고 차례가 끝난다(`end_turn`). 토큰으로 시작한 대화는 토큰 범위를 그대로 진다.
//! - 요청에는 `Principal` 확장(네트워크에서는 넣을 수 없다) + [`AiCallTag`] + `Orbivisor-Client: assistant`가 실린다.
//! - 결과는 믿지 않는 글이다: 투영하고, 자유 글을 따로 꺼내고, 가리고, 크기를 자른 뒤에만 모델에게 간다.

use crate::ai::Locked;
use std::net::IpAddr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use orbivisor_types::ai::{AiAssistantSpec, AiEvidence, AiToolStatus};
use serde_json::Value;
use tower::ServiceExt;
use uuid::Uuid;

use super::{ToolCall, definitions, exec, project};
use crate::ai::evidence::{EvidenceDraft, EvidenceIds, encode};
use crate::ai::proposal::{self, ProposalSink};
use crate::ai::redact::{Pseudonyms, split_free_text};
use crate::auth::Principal;
use crate::error::ApiError;
use crate::limit::ClientIp;
use crate::state::AppState;

/// 도구 하나의 시한
pub const TOOL_TIMEOUT: Duration = Duration::from_secs(10);
/// 라우터 응답에서 읽는 최대 바이트(투영 전)
const MAX_RESPONSE_BYTES: usize = 32 << 20;
/// 오류 글의 최대 글자 수
const MAX_ERROR_CHARS: usize = 300;

/// 도우미가 부를 수 있는 길 하나
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AiRoute {
    pub method: &'static str,
    /// `/api/v1` 아래 경로 템플릿(경로표와 같은 글)
    pub template: &'static str,
    /// 미리 보기 POST가 꼭 지니는 질의(`dry_run=true`). 부르는 쪽이 같은 열쇠를 주어도 이 값이 이긴다.
    pub forced_query: Option<&'static str>,
}

const fn get(template: &'static str) -> AiRoute {
    AiRoute {
        method: "GET",
        template,
        forced_query: None,
    }
}

const fn preview(template: &'static str, forced_query: Option<&'static str>) -> AiRoute {
    AiRoute {
        method: "POST",
        template,
        forced_query,
    }
}

/// 허용 표: 도구가 쓰는 GET과 알려진 미리 보기 POST뿐이다 — 제안(`propose_change`)의 미리 보기도 [`KNOWN_PREVIEWS`]에
/// 있는 것만 들어간다(시험 `the_allowlist_is_reads_and_known_previews`). 승인한 제안을 적용하는 길은 이 표에 없다 —
/// 그것은 사람의 승인 요청이 한다(`proposal.rs`).
pub const AI_ROUTES: &[AiRoute] = &[
    get("/cluster"),
    get("/nodes"),
    get("/nodes/{key}"),
    get("/capacity"),
    get("/alerts"),
    get("/alerts/history"),
    get("/inventory/search"),
    get("/vms/{key}"),
    get("/vms/{key}/guest"),
    get("/storage-pools/{key}"),
    get("/networks/{key}"),
    get("/ha-groups/{key}"),
    get("/nodes/{key}/metrics/history"),
    get("/vms/{key}/metrics/history"),
    get("/storage-pools/{key}/metrics/history"),
    get("/metrics/vms"),
    get("/tasks"),
    get("/tasks/{key}"),
    get("/audit"),
    get("/forecast"),
    get("/ha/readiness"),
    get("/placement/recommendations"),
    get("/topology/physical"),
    get("/network-topology"),
    get("/nodes/{key}/topology"),
    get("/nodes/{key}/hardware"),
    get("/flows"),
    get("/security-groups/{key}/hits"),
    get("/history"),
    get("/history/{kind}/{key}"),
    get("/history/{kind}/{key}/{revision}"),
    get("/backups"),
    get("/backup-jobs"),
    get("/dr-plans"),
    get("/dr-plans/{key}/report"),
    // 원인 찾기·로그(계획 138-4): 처리기가 권한(경로표)·가림·사용자별 속도 제한·감사를 REST와 같이 한다.
    get("/diagnose"),
    get("/nodes/{key}/logs"),
    get("/vms/{key}/logs"),
    preview("/simulate", None),
    // 제안의 미리 보기(§6.1): 쓰는 끝점은 `dry_run=true`를 꼭 지닌다.
    preview("/apply", Some("dry_run=true")),
    preview("/history/{kind}/{key}/restore", Some("dry_run=true")),
    preview("/alert-rules/-preview", None),
    preview("/ha-checks/-preview", None),
    preview("/vms/{key}/actions/{action}", Some("dry_run=true")),
    preview("/vms/{key}/migrate", Some("dry_run=true")),
];

/// 알려진 미리 보기 POST(§5.2): (경로 템플릿, 꼭 지닐 질의). 허용 표의 GET 아닌 항목은 여기 있는 것뿐이어야 한다.
/// 질의가 있는 것은 그 질의 없이는 **쓰는** 끝점이다 — 시험이 하나씩 리비전이 그대로임을 본다.
pub const KNOWN_PREVIEWS: &[(&str, Option<&str>)] = &[
    ("/simulate", None),
    ("/apply", Some("dry_run=true")),
    ("/history/{kind}/{key}/restore", Some("dry_run=true")),
    ("/alert-rules/-preview", None),
    ("/ha-checks/-preview", None),
    ("/vm-checks", None),
    ("/vms/{key}/actions/{action}", Some("dry_run=true")),
    ("/vms/{key}/migrate", Some("dry_run=true")),
];

/// 감사 표시(요청 확장): 이 요청은 도우미의 도구 호출이다. 감사 미들웨어가 미리 보기 POST의 줄에 대화를 적는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiCallTag {
    pub conversation: Uuid,
    pub turn: u32,
    /// 모델이 붙인 `tool_use` id(영숫자·`_`·`-`만 남기고 64자로 자른다)
    pub tool_call: String,
}

impl AiCallTag {
    pub fn new(conversation: Uuid, turn: u32, tool_call: &str) -> Self {
        Self {
            conversation,
            turn,
            tool_call: tool_call
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .take(64)
                .collect(),
        }
    }

    /// 감사 줄의 설명에 붙는 글
    pub(crate) fn audit_detail(&self) -> String {
        format!(
            "assistant conversation={} turn={} call={}",
            self.conversation, self.turn, self.tool_call
        )
    }
}

/// 차례를 시작한 자격 증명. 쿠키 값은 비밀이라 `Debug`에 내지 않는다.
#[derive(Clone, PartialEq, Eq)]
enum Credential {
    Session(String),
    /// 다른 노드가 넘긴 세션: 쿠키 값의 SHA-256(Raft 세션의 이름) — 쿠키 값은 받은 노드를 떠나지 않는다.
    SessionHash(String),
    Token(Uuid),
    /// 경보 조사(계획 204): 사람의 요청이 아니라 켜진 조치 정책이 차례를 시작했다.
    Policy(Uuid),
}

/// 질문한 사람: 도구 호출마다 이 자격 증명이 아직 살아 있는지 보고 주체를 다시 푼다.
#[derive(Clone, PartialEq, Eq)]
pub struct Caller {
    user: Uuid,
    credential: Credential,
    /// 질문 요청의 클라이언트 IP(미리 보기 POST의 감사 줄에 적힌다)
    ip: IpAddr,
}

impl std::fmt::Debug for Caller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let credential = match &self.credential {
            Credential::Session(_) | Credential::SessionHash(_) => "session".to_string(),
            Credential::Token(id) => format!("token {id}"),
            Credential::Policy(id) => format!("remediation policy {id}"),
        };
        f.debug_struct("Caller")
            .field("user", &self.user)
            .field("credential", &credential)
            .field("ip", &self.ip)
            .finish()
    }
}

impl Caller {
    /// 질문 요청(인증된 주체와 머리)에서. 토큰 요청이면 그 토큰, 아니면 그 사용자의 세션 쿠키다.
    pub fn from_request(
        state: &AppState,
        principal: &Principal,
        headers: &HeaderMap,
        ip: IpAddr,
    ) -> Result<Self, ApiError> {
        let credential = match principal.token {
            Some(token) => Credential::Token(token),
            None => crate::auth::session_cookies(headers)
                .into_iter()
                .flatten()
                .find(|cookie| state.session_user(cookie) == Some(principal.user))
                .map(|cookie| Credential::Session(cookie.to_string()))
                .ok_or_else(ApiError::unauthorized)?,
        };
        Ok(Self {
            user: principal.user,
            credential,
            ip,
        })
    }

    /// API 토큰으로 시작한 차례
    pub fn token(user: Uuid, token: Uuid, ip: IpAddr) -> Self {
        Self {
            user,
            credential: Credential::Token(token),
            ip,
        }
    }

    /// 조치 정책(계획 204)이 조사 계정 `user`로 시작한 차례
    pub(crate) fn policy(user: Uuid, policy: Uuid) -> Self {
        Self {
            user,
            credential: Credential::Policy(policy),
            ip: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        }
    }

    /// 세션 쿠키로 시작한 차례
    pub fn session(user: Uuid, cookie: impl Into<String>, ip: IpAddr) -> Self {
        Self {
            user,
            credential: Credential::Session(cookie.into()),
            ip,
        }
    }

    pub fn user(&self) -> Uuid {
        self.user
    }

    pub fn ip(&self) -> IpAddr {
        self.ip
    }

    /// 토큰으로 온 질문이면 그 토큰
    pub fn token_id(&self) -> Option<Uuid> {
        match self.credential {
            Credential::Token(id) => Some(id),
            _ => None,
        }
    }

    /// 토큰으로 온 질문인가(감사 줄의 인증 방법)
    pub fn by_token(&self) -> bool {
        matches!(self.credential, Credential::Token(_))
    }

    /// 집 노드로 넘길 꼴(노드 사이 RPC — 계획 84 §4.4)
    pub fn to_asker(&self) -> orbivisor_peer::AiAsker {
        let (session, token) = match &self.credential {
            Credential::Session(cookie) => (Some(crate::auth::sha256_hex(cookie)), None),
            Credential::SessionHash(hash) => (Some(hash.clone()), None),
            Credential::Token(id) => (None, Some(*id)),
            // 조사는 맡은 노드에서만 돈다. 넘겨도 받는 쪽이 자격 증명 없는 질문으로 거절한다.
            Credential::Policy(_) => (None, None),
        };
        orbivisor_peer::AiAsker {
            user: self.user,
            session,
            token,
            ip: self.ip.to_string(),
        }
    }

    /// 다른 노드가 넘긴 질문의 자격 증명. 세션도 토큰도 없으면 None.
    pub fn from_asker(asker: &orbivisor_peer::AiAsker) -> Option<Self> {
        let credential = match (&asker.session, asker.token) {
            (_, Some(token)) => Credential::Token(token),
            (Some(hash), None) => Credential::SessionHash(hash.clone()),
            (None, None) => return None,
        };
        Some(Self {
            user: asker.user,
            credential,
            ip: asker
                .ip
                .parse()
                .unwrap_or(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)),
        })
    }
}

impl AppState {
    /// 도구 호출 전에(§5.2) 주체를 다시 푼다: 사용자가 있고(외부 사용자는 영역도), 차례를 시작한 세션이 아직 그 사용자의
    /// 살아 있는 정식 세션이거나 토큰이 아직 그 사용자의 것이어야 한다. 아니면 401.
    pub fn live_principal(&self, caller: &Caller) -> Result<Principal, ApiError> {
        let mut principal = self
            .principal_for(caller.user)?
            .ok_or_else(ApiError::unauthorized)?;
        match &caller.credential {
            Credential::Session(cookie) => {
                if !self.session_alive(cookie, caller.user)? {
                    return Err(ApiError::unauthorized());
                }
            }
            Credential::SessionHash(hash) => {
                if !self.session_alive_hashed(hash, caller.user)? {
                    return Err(ApiError::unauthorized());
                }
            }
            Credential::Token(id) => {
                let token = self
                    .cluster
                    .get::<orbivisor_types::auth::ApiTokenSpec>(*id)?
                    .filter(|t| {
                        t.spec.user == caller.user && t.spec.usable(crate::auth::unix_now())
                    })
                    .ok_or_else(ApiError::unauthorized)?;
                principal.token = Some(token.id);
            }
            // 정책을 끄거나 지우거나 계정을 바꾸면 돌던 조사도 다음 도구 호출에서 멈춘다.
            Credential::Policy(id) => {
                self.cluster
                    .get::<orbivisor_types::remediation::RemediationPolicySpec>(*id)?
                    .filter(|p| p.spec.enabled && p.spec.account == caller.user)
                    .ok_or_else(ApiError::unauthorized)?;
            }
        }
        Ok(principal)
    }
}

/// 라우터의 응답
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub status: StatusCode,
    /// JSON 몸(없거나 JSON이 아니면 `null`)
    pub body: Value,
}

impl Reply {
    pub fn ok(&self) -> bool {
        self.status.is_success()
    }
}

/// 도구가 실패한 까닭(모델에게 `is_error`로 간다)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub status: AiToolStatus,
    pub message: String,
    /// REST가 답한 오류면 (서버가 정한 앞머리 — 상태·코드, REST가 쓴 설명). 설명에는 객체 이름·남이 쓴 글이 들 수 있어
    /// 모델에게는 `untrusted_text`로 따로 간다(리뷰 2). `message`는 둘을 이은 글이다(사람에게 보이는 오류).
    pub rest: Option<(String, String)>,
    /// 주체가 더는 유효하지 않다 — 차례를 끝낸다.
    pub end_turn: bool,
}

impl Failure {
    pub fn input(message: impl Into<String>) -> Self {
        Self {
            status: AiToolStatus::Error,
            message: message.into(),
            rest: None,
            end_turn: false,
        }
    }

    /// REST와 같은 말(§5.2): 404는 "없음 또는 볼 권한 없음" — 숨은 객체가 있다는 사실도, 물은 이름도 되풀이하지 않는다.
    /// 403은 권한 없음, 그 밖(400·409 `cluster_upgrading`·503 등)은 REST의 코드와 이유 그대로(같은 사용자가 REST로 받는 글).
    pub fn of(reply: &Reply) -> Self {
        let code = reply.body["code"].as_str().unwrap_or("error");
        let said = reply.body["message"].as_str().unwrap_or_default();
        let (status, head, said) = match reply.status {
            StatusCode::NOT_FOUND => (
                AiToolStatus::NotFound,
                "not found, or the user may not see it".to_string(),
                "",
            ),
            StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED => (
                AiToolStatus::Forbidden,
                if said.is_empty() || said == "permission denied" {
                    "permission denied: the user may not read this".to_string()
                } else {
                    "permission denied".to_string()
                },
                if said == "permission denied" {
                    ""
                } else {
                    said
                },
            ),
            other => (
                AiToolStatus::Error,
                format!("{} {}", other.as_u16(), safe_code(code)),
                said,
            ),
        };
        let said = crate::ai::redact::truncate_chars(said, MAX_ERROR_CHARS);
        let message = if said.is_empty() {
            head.clone()
        } else {
            format!("{head}: {said}")
        };
        Self {
            status,
            message: crate::ai::redact::truncate_chars(&message, MAX_ERROR_CHARS),
            rest: Some((head, said)),
            end_turn: reply.status == StatusCode::UNAUTHORIZED,
        }
    }
}

/// 오류 코드는 `snake_case` 이름일 때만 그대로 쓴다(그 밖은 `error`).
fn safe_code(code: &str) -> &str {
    let ok = !code.is_empty()
        && code.len() <= 64
        && code
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if ok { code } else { "error" }
}

/// 경로 템플릿의 `{…}` 자리에 `params`를 차례로 넣는다(조각 하나에 갇히게 퍼센트 인코딩). 질의는 `forced_query` 먼저.
fn uri(route: &AiRoute, params: &[&str], query: &[(&str, String)]) -> Result<String, String> {
    let mut params = params.iter();
    let mut path = String::from("/api/v1");
    for segment in route.template.split('/').filter(|s| !s.is_empty()) {
        path.push('/');
        if segment.starts_with('{') {
            let value = params.next().ok_or("missing path parameter")?;
            if value.is_empty() || *value == "." || *value == ".." {
                return Err("empty name".into());
            }
            path.push_str(&encode(value));
        } else {
            path.push_str(segment);
        }
    }
    if params.next().is_some() {
        return Err("too many path parameters".into());
    }
    let forced_key = route.forced_query.map(|q| q.split('=').next().unwrap_or(q));
    let pairs: Vec<String> = route
        .forced_query
        .map(str::to_string)
        .into_iter()
        .chain(
            query
                .iter()
                .filter(|(k, _)| Some(*k) != forced_key)
                .map(|(k, v)| format!("{}={}", encode(k), encode(v))),
        )
        .collect();
    if !pairs.is_empty() {
        path.push('?');
        path.push_str(&pairs.join("&"));
    }
    Ok(path)
}

/// 주체 하나로 묶인 API 호출기. 허용 표 밖의 길은 부르지 못한다.
pub struct Api<'a> {
    router: &'a Router,
    pub(crate) principal: Principal,
    ip: IpAddr,
    tag: AiCallTag,
    /// 부른 길(근거의 `api`)
    called: Mutex<Vec<String>>,
}

impl<'a> Api<'a> {
    pub(crate) fn new(
        router: &'a Router,
        principal: Principal,
        ip: IpAddr,
        tag: AiCallTag,
    ) -> Self {
        Self {
            router,
            principal,
            ip,
            tag,
            called: Mutex::default(),
        }
    }

    pub async fn get(&self, template: &str, params: &[&str], query: &[(&str, String)]) -> Reply {
        self.send("GET", template, params, query, None).await
    }

    pub async fn post(&self, template: &str, params: &[&str], body: Value) -> Reply {
        self.send("POST", template, params, &[], Some(body)).await
    }

    /// 질의가 있는 미리 보기 POST(몸은 없을 수 있다). 허용 표의 고정 질의(`dry_run=true`)는 바꾸지 못한다.
    pub async fn post_query(
        &self,
        template: &str,
        params: &[&str],
        query: &[(&str, String)],
        body: Option<Value>,
    ) -> Reply {
        self.send("POST", template, params, query, body).await
    }

    /// 부른 길들(`GET /vms/web/metrics/history?…; GET …`)
    pub(crate) fn called(&self) -> String {
        self.called.locked().join("; ")
    }

    async fn send(
        &self,
        method: &str,
        template: &str,
        params: &[&str],
        query: &[(&str, String)],
        body: Option<Value>,
    ) -> Reply {
        let refused = |message: &str| Reply {
            status: StatusCode::BAD_REQUEST,
            body: serde_json::json!({ "code": "invalid_request", "message": message }),
        };
        let Some(route) = AI_ROUTES
            .iter()
            .find(|r| r.method == method && r.template == template)
        else {
            tracing::error!(
                method,
                template,
                "assistant tool called a route outside the allowlist"
            );
            return refused("this route is not available to the assistant");
        };
        let uri = match uri(route, params, query) {
            Ok(uri) => uri,
            Err(e) => return refused(&e),
        };
        let request = Request::builder()
            .method(Method::from_bytes(route.method.as_bytes()).expect("static method"))
            .uri(&uri)
            .header(crate::audit::CLIENT_HEADER, "assistant")
            .header(header::CONTENT_TYPE, "application/json")
            .extension(self.principal.clone())
            .extension(self.tag.clone())
            .extension(ClientIp(self.ip))
            .body(match &body {
                Some(body) => Body::from(body.to_string()),
                None => Body::empty(),
            });
        let request = match request {
            Ok(request) => request,
            Err(_) => return refused("invalid name"),
        };
        self.called.locked().push(format!(
            "{} {}",
            route.method,
            uri.strip_prefix("/api/v1").unwrap_or(&uri)
        ));
        // 라우터의 오류는 `Infallible`이다.
        let Ok(response) = self.router.clone().oneshot(request).await;
        let status = response.status();
        let body = match axum::body::to_bytes(response.into_body(), MAX_RESPONSE_BYTES).await {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            Err(_) => {
                return Reply {
                    status: StatusCode::INSUFFICIENT_STORAGE,
                    body: serde_json::json!({ "code": "too_large", "message": "the answer is too large; narrow the question" }),
                };
            }
        };
        Reply { status, body }
    }
}

/// 도구가 낸 것(투영한 자료와 근거)
#[derive(Debug, Clone, PartialEq)]
pub struct Done {
    pub data: Value,
    pub evidence: EvidenceDraft,
}

/// 도구 호출 하나의 환경(84-4의 차례가 채운다)
pub struct ToolRun<'a> {
    pub conversation: Uuid,
    pub turn: u32,
    /// 모델이 붙인 `tool_use` id
    pub call_id: &'a str,
    /// 대화를 시작할 때의 설정(허용 묶음·가리기·한도)
    pub settings: &'a AiAssistantSpec,
    /// 대화의 가명 표
    pub pseudonyms: &'a Mutex<Pseudonyms>,
    /// 대화의 근거 번호
    pub evidence: &'a EvidenceIds,
    /// 이 차례의 도구 결과 바이트 합
    pub turn_bytes: &'a AtomicU64,
    /// 제안을 둘 곳(대화). 없으면 `propose_change`는 실패한다.
    pub proposals: Option<&'a dyn ProposalSink>,
    /// 묻는 사람의 화면이 근거 표를 그린다(도우미 대화 — 계획 146). MCP 서버는 아니다(바깥 클라이언트는 표를 모른다).
    pub tables: bool,
}

/// 도구 호출 하나의 결과. `content`가 `tool_result`의 글(가린 뒤)이다.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolOutcome {
    pub status: AiToolStatus,
    pub is_error: bool,
    pub content: String,
    /// 성공했을 때의 근거(사용자에게 보인다 — 가리지 않은 이름)
    pub evidence: Option<AiEvidence>,
    pub bytes: u64,
    /// 부른 길들(`GET /vms/web; GET /vms/web/guest` — 감사 줄용. 모델이 준 이름이 들어 있으니 모델에게 돌려주지 않는다)
    pub api: String,
    /// 주체가 더는 유효하지 않다 — 남은 도구를 돌리지 말고 차례를 끝낸다.
    pub end_turn: bool,
}

fn failed(run: &ToolRun<'_>, failure: Failure, api: String) -> ToolOutcome {
    let code = match failure.status {
        AiToolStatus::NotFound => "not_found",
        AiToolStatus::Forbidden => "forbidden",
        _ => "error",
    };
    let rules = &run.settings.redaction;
    // REST가 쓴 설명은 서버가 정한 글(`message`)과 따로 둔다 — 객체 이름·남이 쓴 글이 들 수 있다.
    let mut body = match failure.rest {
        Some((head, said)) => {
            let mut body = serde_json::json!({ "error": code, "message": head });
            if !said.is_empty() && rules.free_text != orbivisor_types::ai::AiFreeText::Drop {
                body["untrusted_text"] = serde_json::json!([said]);
            }
            body
        }
        None => serde_json::json!({ "error": code, "message": failure.message }),
    };
    run.pseudonyms.locked().redact_value(rules, &mut body);
    let content = body.to_string();
    let bytes = content.len() as u64;
    run.turn_bytes.fetch_add(bytes, Ordering::SeqCst);
    ToolOutcome {
        status: failure.status,
        is_error: true,
        content,
        evidence: None,
        bytes,
        api,
        end_turn: failure.end_turn,
    }
}

/// 도구 하나를 `caller`의 권한으로 돌린다. 실패도 결과다(`is_error`) — 이 함수는 오류를 내지 않는다.
pub async fn run_tool(
    state: &AppState,
    caller: &Caller,
    run: &ToolRun<'_>,
    name: &str,
    mut input: Value,
) -> ToolOutcome {
    let limits = &run.settings.limits;
    let rules = &run.settings.redaction;
    if run.turn_bytes.load(Ordering::SeqCst) >= u64::from(limits.max_turn_tool_bytes) {
        return failed(
            run,
            Failure::input(
                "the tool result budget of this question is used up; answer from what you have",
            ),
            String::new(),
        );
    }
    // 뺀 묶음의 도구는 없는 도구다.
    if !definitions(&run.settings.tools)
        .iter()
        .any(|d| d.name == name)
    {
        return failed(run, Failure::input("unknown tool"), String::new());
    }
    // 잠금은 이 줄에서 푼다(`failed`가 다시 잠근다).
    let restored = run.pseudonyms.locked().restore_value(rules, &mut input);
    if let Err(e) = restored {
        return failed(run, Failure::input(e), String::new());
    }
    let call = match ToolCall::parse(name, input) {
        Ok(call) => call,
        Err(e) => return failed(run, Failure::input(e), String::new()),
    };
    let principal = match state.live_principal(caller) {
        Ok(principal) => principal,
        Err(e) => {
            let ended = e.status == StatusCode::UNAUTHORIZED;
            return failed(
                run,
                Failure {
                    status: if ended {
                        AiToolStatus::Forbidden
                    } else {
                        AiToolStatus::Error
                    },
                    message: if ended {
                        "the session or token that asked this question is no longer valid".into()
                    } else {
                        "the cluster state cannot be read right now".into()
                    },
                    rest: None,
                    end_turn: ended,
                },
                String::new(),
            );
        }
    };
    let Some(router) = state.ai.router() else {
        return failed(
            run,
            Failure::input("the assistant is not ready on this node"),
            String::new(),
        );
    };
    let tag = AiCallTag::new(run.conversation, run.turn, run.call_id);
    let api = Api::new(&router, principal, caller.ip, tag);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let call = match call {
        ToolCall::ProposeChange(input) => {
            return propose_change(state, caller, run, &api, input).await;
        }
        call => call,
    };
    let done = match tokio::time::timeout(TOOL_TIMEOUT, exec::run(&api, call, now)).await {
        Ok(Ok(done)) => done,
        Ok(Err(failure)) => return failed(run, failure, api.called()),
        Err(_) => {
            return failed(
                run,
                Failure::input(format!("timed out after {} s", TOOL_TIMEOUT.as_secs())),
                api.called(),
            );
        }
    };
    let called = api.called();
    let evidence = run.evidence.assign(name, called.clone(), done.evidence);
    let mut data = done.data;
    // 표는 사용자에게만 간다 — 모델에게는 사용자가 줄을 이미 본다는 것만 알린다(계획 146).
    if run.tables
        && evidence.table.is_some()
        && let Some(object) = data.as_object_mut()
    {
        object.insert("table_shown".into(), Value::Bool(true));
    }
    // 이름 칸은 자유 글을 꺼내기 전에 배운다(꺼낸 뒤에는 그 칸이 자리 표시다 — 리뷰 2 I5).
    run.pseudonyms.locked().learn_value(rules, &data);
    let mut texts: Vec<Value> = split_free_text(rules.free_text, &mut data)
        .into_iter()
        .map(Value::String)
        .collect();
    {
        let mut table = run.pseudonyms.locked();
        table.redact_value(rules, &mut data);
        texts.iter_mut().for_each(|t| table.redact_value(rules, t));
    }
    let content = project::envelope(
        &evidence.id,
        data,
        texts,
        limits.max_tool_result_bytes as usize,
    );
    let bytes = content.len() as u64;
    run.turn_bytes.fetch_add(bytes, Ordering::SeqCst);
    ToolOutcome {
        status: AiToolStatus::Ok,
        is_error: false,
        content,
        evidence: Some(evidence),
        bytes,
        api: called,
        end_turn: false,
    }
}

/// `propose_change`(§6): 권한을 먼저 보고, 서버가 그 사용자로 미리 보기를 돌려 제안을 대화에 둔다. 모델에게는 제안 id와
/// 요지만 돌아간다 — 카드는 서버의 미리 보기를 보인다. 아무것도 바꾸지 않는다.
async fn propose_change(
    state: &AppState,
    caller: &Caller,
    run: &ToolRun<'_>,
    api: &Api<'_>,
    input: super::ProposeChangeInput,
) -> ToolOutcome {
    let Some(sink) = run.proposals else {
        return failed(
            run,
            Failure::input("proposals are not available here; describe the change instead"),
            String::new(),
        );
    };
    let proposed = tokio::time::timeout(
        TOOL_TIMEOUT,
        proposal::propose(state, api, run.turn, sink, input),
    )
    .await
    .unwrap_or_else(|_| {
        Err(Failure::input(format!(
            "timed out after {} s",
            TOOL_TIMEOUT.as_secs()
        )))
    });
    let called = api.called();
    let view = match proposed {
        Ok(view) => view,
        Err(failure) => return failed(run, failure, called),
    };
    state.ai.audit(
        state,
        &api.principal,
        caller.ip,
        caller.by_token(),
        "ai.proposal.create",
        // 경보 조사(계획 204)의 제안은 대화에 두지 않으므로 대화 id가 없다.
        if view.conversation.is_nil() {
            run.conversation
        } else {
            view.conversation
        },
        format!(
            "turn={} proposal={} kind={} request={} {} blocked={}{}",
            run.turn,
            view.id,
            proposal::kind_str(view.kind),
            view.request.method,
            crate::ai::redact::truncate_chars(&view.request.path, 200),
            view.blocked,
            sink.audit_note()
        ),
    );
    let mut body = proposal::tool_result(&view);
    let rules = &run.settings.redaction;
    run.pseudonyms.locked().redact_value(rules, &mut body);
    let content = body.to_string();
    let bytes = content.len() as u64;
    run.turn_bytes.fetch_add(bytes, Ordering::SeqCst);
    ToolOutcome {
        status: AiToolStatus::Ok,
        is_error: false,
        content,
        evidence: None,
        bytes,
        api: called,
        end_turn: false,
    }
}

/// 이름 가리기(`names`)가 켜진 대화를 시작할 때: 그 사용자가 **볼 수 있는** 객체 이름(인벤토리 앞 200개와 노드)을 가명
/// 표에 미리 넣는다 — 첫 질문 속 이름도 가명으로 나가게. 볼 수 없는 이름은 배우지 않는다(가명 표가 숨은 객체를 알려 주지
/// 않게). 읽지 못하면 그대로 둔다(도구 결과에서 배운다).
pub async fn learn_visible_names(
    state: &AppState,
    caller: &Caller,
    conversation: Uuid,
    settings: &AiAssistantSpec,
    pseudonyms: &Mutex<Pseudonyms>,
) {
    let rules = &settings.redaction;
    if !rules.names {
        return;
    }
    let (Ok(principal), Some(router)) = (state.live_principal(caller), state.ai.router()) else {
        return;
    };
    let api = Api::new(
        &router,
        principal,
        caller.ip,
        AiCallTag::new(conversation, 0, "names"),
    );
    let read = async {
        let inventory = api
            .get("/inventory/search", &[], &[("limit", "200".to_string())])
            .await;
        let nodes = api.get("/nodes", &[], &[]).await;
        // 백업 작업·DR 계획의 이름과 (지금 울리거나 울렸던) 경보의 규칙 이름도 배운다(리뷰 1 I9) — 읽을 수 없는 것은
        // 건너뛴다. Task의 대상은 id이고 그 이름은 위 목록(VM·노드·풀 …)에서 배운다.
        let mut named = Vec::new();
        for template in ["/backup-jobs", "/dr-plans", "/alerts", "/alerts/history"] {
            named.push(api.get(template, &[], &[]).await);
        }
        (inventory, nodes, named)
    };
    let Ok((inventory, nodes, named)) = tokio::time::timeout(TOOL_TIMEOUT, read).await else {
        return;
    };
    let mut seen = Vec::new();
    if inventory.ok() {
        seen.extend(project::project_search(&inventory.body));
    }
    if nodes.ok() {
        seen.extend(project::project_node_hits(&nodes.body, None));
    }
    let mut table = pseudonyms.locked();
    table.redact_value(rules, &mut Value::Array(seen));
    for reply in named.iter().filter(|r| r.ok()) {
        let items = reply
            .body
            .as_array()
            .or_else(|| reply.body["items"].as_array());
        for item in items.into_iter().flatten().take(500) {
            for name in [item["name"].as_str(), item["rule_name"].as_str()]
                .into_iter()
                .flatten()
            {
                table.learn_name(rules, crate::ai::redact::NameKind::Other, name);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authz_routes::{ROUTES, Rule};

    /// 허용 표는 정적이다: 모든 항목이 경로표에 있고, GET이거나 알려진 미리 보기 POST다. 공개 경로·원격 중계는 없다.
    #[test]
    fn the_allowlist_is_reads_and_known_previews() {
        for route in AI_ROUTES {
            let rule = ROUTES
                .iter()
                .find(|(m, p, _)| *m == route.method && *p == route.template)
                .map(|(_, _, rule)| *rule)
                .unwrap_or_else(|| {
                    panic!(
                        "{} {} is not in the route table",
                        route.method, route.template
                    )
                });
            assert_ne!(rule, Rule::Public, "{}", route.template);
            assert!(!route.template.contains('*'), "{}", route.template);
            assert!(
                !route.template.starts_with("/remotes"),
                "{}",
                route.template
            );
            match route.method {
                "GET" => assert_eq!(route.forced_query, None, "{}", route.template),
                "POST" => assert!(
                    KNOWN_PREVIEWS.contains(&(route.template, route.forced_query)),
                    "POST {} is not a known preview (or lacks its forced query)",
                    route.template
                ),
                other => panic!("{other} {} can write", route.template),
            }
        }
        // 쓰는 미리 보기는 이것뿐이다: 읽기 전용 셋과, `dry_run=true`를 꼭 지니는 넷.
        let posts: Vec<(&str, Option<&str>)> = AI_ROUTES
            .iter()
            .filter(|r| r.method != "GET")
            .map(|r| (r.template, r.forced_query))
            .collect();
        assert_eq!(
            posts,
            [
                ("/simulate", None),
                ("/apply", Some("dry_run=true")),
                ("/history/{kind}/{key}/restore", Some("dry_run=true")),
                ("/alert-rules/-preview", None),
                ("/ha-checks/-preview", None),
                ("/vms/{key}/actions/{action}", Some("dry_run=true")),
                ("/vms/{key}/migrate", Some("dry_run=true")),
            ]
        );
        // 승인한 제안을 적용하는 길(쓰기)은 표에 없다: 같은 템플릿은 `dry_run=true`로만 불린다.
        for route in AI_ROUTES.iter().filter(|r| r.method == "POST") {
            let writes = !matches!(
                route.template,
                "/simulate" | "/alert-rules/-preview" | "/ha-checks/-preview"
            );
            assert_eq!(route.forced_query.is_some(), writes, "{}", route.template);
            if writes {
                let built = uri(
                    route,
                    &["a", "b"][..route.template.matches('{').count()],
                    &[("dry_run", "false".into())],
                )
                .unwrap();
                assert!(built.ends_with("?dry_run=true"), "{built}");
            }
        }
        // 같은 길이 두 번 없다.
        let mut seen = std::collections::BTreeSet::new();
        for r in AI_ROUTES {
            assert!(seen.insert((r.method, r.template)), "{} twice", r.template);
        }
        // 알려진 미리 보기도 모두 경로표의 POST다.
        for (template, _) in KNOWN_PREVIEWS {
            assert!(
                ROUTES.iter().any(|(m, p, _)| *m == "POST" && p == template),
                "{template}"
            );
        }
    }

    #[test]
    fn names_stay_inside_their_path_segment() {
        let vm = get("/vms/{key}/guest");
        assert_eq!(
            uri(&vm, &["web-1"], &[]).unwrap(),
            "/api/v1/vms/web-1/guest"
        );
        assert_eq!(
            uri(&vm, &["a/../../users?x=1#y"], &[]).unwrap(),
            "/api/v1/vms/a%2F..%2F..%2Fusers%3Fx%3D1%23y/guest"
        );
        for bad in ["", ".", ".."] {
            assert!(uri(&vm, &[bad], &[]).is_err(), "{bad:?}");
        }
        assert!(uri(&vm, &[], &[]).is_err());
        assert!(uri(&vm, &["a", "b"], &[]).is_err());
        let history = get("/history/{kind}/{key}/{revision}");
        assert_eq!(
            uri(
                &history,
                &["vm", "web 1", "7"],
                &[("compare", "previous".into())]
            )
            .unwrap(),
            "/api/v1/history/vm/web%201/7?compare=previous"
        );
        assert_eq!(
            uri(
                &get("/audit"),
                &[],
                &[("user", "a&limit=9".into()), ("limit", "5".into())]
            )
            .unwrap(),
            "/api/v1/audit?user=a%26limit%3D9&limit=5"
        );
    }

    /// 미리 보기의 `dry_run=true`는 부르는 쪽이 지우거나 바꾸지 못한다.
    #[test]
    fn a_forced_query_cannot_be_overridden() {
        let apply = AiRoute {
            method: "POST",
            template: "/apply",
            forced_query: Some("dry_run=true"),
        };
        assert_eq!(uri(&apply, &[], &[]).unwrap(), "/api/v1/apply?dry_run=true");
        assert_eq!(
            uri(
                &apply,
                &[],
                &[("dry_run", "false".into()), ("x", "1".into())]
            )
            .unwrap(),
            "/api/v1/apply?dry_run=true&x=1"
        );
        assert_eq!(
            uri(&apply, &[], &[("x", "1&dry_run=false".into())]).unwrap(),
            "/api/v1/apply?dry_run=true&x=1%26dry_run%3Dfalse"
        );
    }

    #[test]
    fn statuses_become_result_wording() {
        let reply = |status: u16, code: &str, message: &str| Reply {
            status: StatusCode::from_u16(status).unwrap(),
            body: serde_json::json!({ "code": code, "message": message }),
        };
        let f = Failure::of(&reply(404, "not_found", "vm \"secret-db\" not found"));
        assert_eq!(f.status, AiToolStatus::NotFound);
        assert_eq!(f.message, "not found, or the user may not see it");
        assert!(!f.end_turn);
        let f = Failure::of(&reply(403, "forbidden", "permission denied"));
        assert_eq!(f.status, AiToolStatus::Forbidden);
        assert!(f.message.starts_with("permission denied"), "{}", f.message);
        let f = Failure::of(&reply(
            409,
            "cluster_upgrading",
            "node svc02 does not know ai-assistant",
        ));
        assert_eq!(f.status, AiToolStatus::Error);
        assert_eq!(
            f.message,
            "409 cluster_upgrading: node svc02 does not know ai-assistant"
        );
        let f = Failure::of(&reply(503, "unavailable", &"x".repeat(1000)));
        assert_eq!(f.message.chars().count(), MAX_ERROR_CHARS + 1);
        let f = Failure::of(&reply(401, "unauthorized", "authentication required"));
        assert!(f.end_turn);
        assert_eq!(f.status, AiToolStatus::Forbidden);
    }

    #[test]
    fn tags_and_callers_do_not_carry_surprises() {
        let tag = AiCallTag::new(Uuid::nil(), 3, "toolu_01\"; drop\n table/../x");
        assert_eq!(tag.tool_call, "toolu_01droptablex");
        assert_eq!(
            tag.audit_detail(),
            "assistant conversation=00000000-0000-0000-0000-000000000000 turn=3 call=toolu_01droptablex"
        );
        let caller = Caller::session(Uuid::nil(), "c00kie-secret", IpAddr::from([10, 0, 0, 9]));
        assert!(!format!("{caller:?}").contains("c00kie"), "{caller:?}");
    }
}
