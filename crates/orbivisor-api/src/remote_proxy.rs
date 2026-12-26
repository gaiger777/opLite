//! 원격 클러스터 API 중계 `/api/v1/remotes/{key}/api/{*path}`. 그 원격의 `/api/v1/{path}`로 메서드·
//! 쿼리·본문과 몇 헤더만 저장한 토큰으로 보내고, 상태·본문과 몇 헤더를 흘려 돌려준다. 허용 목록의 자원을
//! GET·HEAD로 읽는 것은 원격을 읽을 수 있는 누구나, 그 밖은 admin만(원격 쪽 권한은 토큰 주인의 역할이
//! 다시 정한다). 모든 중계 요청에 `X-Orbivisor-On-Behalf-Of: <이 클러스터>/<사용자>`를 붙인다(원격은 감사 줄에만).
//!
//! 계획 90-3: `watch`와 `vms/{id}/console`은 WebSocket으로 잇는다 — 브라우저 WebSocket(axum)과 원격 WebSocket
//! (저장한 CA·토큰)의 프레임을 그대로 옮긴다. watch는 구독 종류가 모두 [`WATCH_READABLE`]이면 원격을 읽을 수 있는
//! 누구나(아니면 admin), 콘솔은 이 클러스터 루트의 `vm.console`(2초마다 다시 보고 잃으면 닫는다)이 있어야 하고
//! 감사 `remote.console`을 남긴다. 원격이 거절하면(401·403·404 등) 브라우저 연결을 받은 뒤 닫는 까닭
//! (코드 `4000 + 상태`, 까닭은 원격 오류 `code`)으로 알린다. 이 노드에서 원격 하나에 여는 WebSocket은 32개까지(429).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Instant;

use axum::body::Body;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Request, State};
use axum::http::header::{
    ACCEPT, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_SECURITY_POLICY, CONTENT_TYPE, ETAG,
    HeaderName, HeaderValue, IF_MATCH, RETRY_AFTER, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::authz::Privilege;
use orbivisor_types::authz_eval::AuthzTarget;
use orbivisor_types::remote::RemoteSpec;
use orbivisor_types::resource::ResourceSpec;
use tokio_tungstenite::tungstenite::Message as RemoteMessage;
use uuid::Uuid;

use crate::audit::{AuditNote, ON_BEHALF_OF_HEADER, api_path, record_action};
use crate::auth::{Action, Principal};
use crate::error::ApiError;
use crate::limit::ClientIp;
use crate::remote_client::{RemoteClient, RemoteError, RemoteSocket};
use crate::remotes::remote_unreachable;
use crate::resources::lookup;
use crate::state::AppState;
use crate::vm_imports::esxi::percent_decode;

/// 원격으로 보내는 요청 헤더(`Authorization`·`Host`는 클라이언트가 채운다 — 쿠키·`Origin` 등은 보내지
/// 않는다)
const REQUEST_HEADERS: [HeaderName; 4] = [CONTENT_TYPE, CONTENT_LENGTH, IF_MATCH, ACCEPT];
/// 돌려주는 응답 헤더(`Content-Type`은 JSON일 때만 그대로)
const RESPONSE_HEADERS: [HeaderName; 4] = [CONTENT_LENGTH, ETAG, RETRY_AFTER, CONTENT_DISPOSITION];
/// admin이 아니어도 GET·HEAD로 읽을 수 있는 첫 경로 조각(그 밖에는 `auth/whoami`만). 사용자·토큰·영역·
/// 감사·텔레메트리와 원격의 원격(중계 사슬)은 원격 토큰이 읽을 수 있어도 이 클러스터의 admin만 읽는다.
/// `folders`는 권한을 다루는 조각([`FOLDER_ADMIN`])이 든 경로를 뺀다. 계획 90-3이 들어가기 화면(90-4)이 읽는
/// 경로를 더했다(경보·지표·폴더·용량·물리 구성·fleet). 지표 이력은 `vms`·`nodes`·`storage-pools`·`metrics` 아래다.
const READABLE: [&str; 26] = [
    "vms",
    "volumes",
    "storage-pools",
    // 백업 저장소(계획 68): 저장소 백업의 원격 복제 대상을 고른다(보기에 비밀이 없다 — 리뷰 1 웹 I1)
    "backup-stores",
    "networks",
    "security-groups",
    "snapshots",
    "backups",
    "backup-jobs",
    "vm-imports",
    "ha-groups",
    "ha-checks",
    "placement-rules",
    "placement",
    "nodes",
    "tasks",
    "cluster",
    "version",
    "settings",
    "subscription",
    // 계획 90-3: 들어가기 화면(홈·경보·폴더 나무)과 fleet 요약
    "alerts",
    "metrics",
    "folders",
    "capacity",
    "topology",
    "fleet",
];
/// `folders` 아래에서 admin만 읽는 조각(권한 grant·구성원 — 들어가기 화면은 폴더 나무·개수·사용량만 읽는다)
const FOLDER_ADMIN: [&str; 4] = ["grants", "members", "permissions", "access"];
/// admin이 아니어도 원격에서 구독할 수 있는 watch 종류([`READABLE`]의 자원과 같은 것 — grant·역할·그룹은 뺀다)
const WATCH_READABLE: [&str; 17] = [
    "vm",
    "volume",
    "storage-pool",
    "backup-store",
    "node",
    "task",
    "network",
    "snapshot",
    "security-group",
    "backup",
    "backup-job",
    "vm-import",
    "settings",
    "ha-group",
    "placement-rule",
    "folder",
    "volume-snapshot",
];
/// 이 노드에서 원격 하나에 동시에 여는 WebSocket 중계의 최대 수
const MAX_SOCKETS: usize = 32;
/// 원격 id마다 지금 연 WebSocket 중계 수(이 노드 안 — 노드마다 따로 센다)
static SOCKETS: LazyLock<Mutex<HashMap<Uuid, usize>>> = LazyLock::new(Default::default);

/// 원격 API 중계. 경로에 `.`·`..`·빈 조각이 있으면(퍼센트 인코딩 포함) 400, 원격에 닿지 못하면 502
/// `remote_unreachable`, 원격이 저장한 토큰을 거절하면(401) 502 `remote_unauthorized`. `GET watch`와
/// `GET vms/{id}/console`은 WebSocket 중계([`relay`])다.
#[allow(clippy::too_many_arguments)]
pub async fn proxy(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    note: AuditNote,
    ClientIp(ip): ClientIp,
    Path((key, _)): Path<(String, String)>,
    crate::h2::WsUpgrade(ws): crate::h2::WsUpgrade,
    request: Request,
) -> Result<Response, ApiError> {
    let (parts, body) = request.into_parts();
    let (method, uri) = (parts.method, parts.uri);
    let path = remote_path(uri.path());
    let segments = segments(path);
    match (method == Method::GET)
        .then(|| ws_route(&segments))
        .flatten()
    {
        Some(WsRoute::Watch) => {
            return relay(&state, &principal, &key, &uri, &segments, false, ws)
                .await
                .map(|(response, _)| response);
        }
        Some(WsRoute::Console(vm)) => {
            // 콘솔 열기는 성공·실패 모두 남긴다(이 클러스터의 콘솔 열기와 같다). 상태는 원격이 답한 것이다.
            let started = Instant::now();
            let result = relay(&state, &principal, &key, &uri, &segments, true, ws).await;
            let status = match &result {
                Ok((_, status)) => *status,
                Err(e) => e.status.as_u16(),
            };
            record_action(
                &state,
                &principal,
                ip,
                "remote.console".into(),
                Some(AuditTarget {
                    kind: "remotes".into(),
                    key: key.clone(),
                }),
                api_path(uri.path()).to_string(),
                status,
                started,
                format!("remote={key} vm={vm}"),
            );
            return result.map(|(response, _)| response);
        }
        None => {}
    }
    let action = match method {
        Method::GET | Method::HEAD if readable(&segments) => Action::Read,
        _ => Action::Write,
    };
    state.authorize(&principal, action, RemoteSpec::KIND)?;
    check_path(&segments)?;
    let remote = lookup::<RemoteSpec>(&state.cluster, &key)?;
    note.detail(format!("remote={} {method} /{path}", remote.name));
    let path_and_query = match uri.query() {
        Some(query) => format!("/{path}?{query}"),
        None => format!("/{path}"),
    };
    // 등록할 때 확인해 저장한 CA만 믿는다(연결할 때 CA를 다시 받지 않는다).
    let client = RemoteClient::new(&remote.spec.url, &remote.spec.ca_pem, &remote.spec.token)
        .map_err(remote_unreachable)?;
    let mut headers = copy(&parts.headers, &REQUEST_HEADERS);
    headers.insert(ON_BEHALF_OF_HEADER, on_behalf_of(&state, &principal));
    let response = client
        .request(method, &path_and_query, headers, body)
        .await
        .map_err(remote_unreachable)?;
    let (parts, body) = response.into_parts();
    // 원격의 401은 이 클러스터의 로그인 문제가 아니다(본문은 버린다).
    if parts.status == StatusCode::UNAUTHORIZED {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "remote_unauthorized",
            "the remote cluster refused the stored token; update it with `orbivisorctl remote set --token-file`",
        ));
    }
    let mut out = Response::new(Body::new(body));
    *out.status_mut() = parts.status;
    *out.headers_mut() = response_headers(&parts.headers);
    Ok(out)
}

/// WebSocket으로 잇는 중계 경로
#[derive(Debug, PartialEq)]
enum WsRoute {
    Watch,
    /// 콘솔(VM 경로 조각)
    Console(String),
}

/// `GET`의 디코딩한 경로 조각이 WebSocket 중계 경로인지
fn ws_route(segments: &[String]) -> Option<WsRoute> {
    match segments {
        [watch] if watch == "watch" => Some(WsRoute::Watch),
        [vms, vm, console] if vms == "vms" && console == "console" => {
            Some(WsRoute::Console(vm.clone()))
        }
        _ => None,
    }
}

/// 요청 경로(퍼센트 인코딩 그대로)가 원격 콘솔을 여는지
pub(crate) fn is_console(path: &str) -> bool {
    matches!(
        ws_route(&segments(remote_path(path))),
        Some(WsRoute::Console(_))
    )
}

/// watch 쿼리의 `kinds`가 비지 않았고 모두 [`WATCH_READABLE`]인지
fn watch_readable(query: Option<&str>) -> bool {
    let Some(kinds) = query.unwrap_or_default().split('&').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        (percent_decode(name) == "kinds").then(|| percent_decode(value))
    }) else {
        return false;
    };
    !kinds.is_empty()
        && kinds
            .split(',')
            .all(|kind| WATCH_READABLE.contains(&kind.trim()))
}

/// 이 노드에서 원격 하나에 연 WebSocket 중계 하나의 자리. 버리면 돌려준다.
struct SocketSlot(Uuid);

impl SocketSlot {
    /// 자리가 없으면 429 `too_many_connections`
    fn take(remote: Uuid) -> Result<Self, ApiError> {
        let mut open = SOCKETS.lock().unwrap();
        let n = open.entry(remote).or_default();
        if *n >= MAX_SOCKETS {
            let mut e = ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_connections",
                format!(
                    "this node already relays {MAX_SOCKETS} WebSocket connections to the remote cluster; close one or try again later"
                ),
            );
            e.retry_after = Some(10);
            return Err(e);
        }
        *n += 1;
        Ok(Self(remote))
    }
}

impl Drop for SocketSlot {
    fn drop(&mut self) {
        let mut open = SOCKETS.lock().unwrap();
        if let Some(n) = open.get_mut(&self.0) {
            *n -= 1;
            if *n == 0 {
                open.remove(&self.0);
            }
        }
    }
}

/// WebSocket 중계: 이 클러스터 권한(watch는 종류에 따라 읽기·admin, 콘솔은 원격 읽기 + 루트 `vm.console`)과 경로를 보고,
/// 자리를 잡고 원격 WebSocket을 연 뒤 브라우저 연결을 받는다. 원격이 거절하면 받은 연결을 그 까닭으로 닫는다. 돌려주는
/// 상태는 감사용으로 원격이 답한 것(101, 원격 오류 상태, 닿지 못하면 502)이다.
async fn relay(
    state: &Arc<AppState>,
    principal: &Principal,
    key: &str,
    uri: &Uri,
    segments: &[String],
    console: bool,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Result<(Response, u16), ApiError> {
    if console {
        state.authorize(principal, Action::Read, RemoteSpec::KIND)?;
        // 원격 VM은 이 클러스터에 객체가 없어 폴더 grant를 걸 자리가 없다 — 루트 grant만 센다.
        state.authz.require_root(principal, Privilege::VmConsole)?;
    } else {
        let action = if watch_readable(uri.query()) {
            Action::Read
        } else {
            Action::Write
        };
        state.authorize(principal, action, RemoteSpec::KIND)?;
    }
    check_path(segments)?;
    let ws = ws?;
    let remote = lookup::<RemoteSpec>(&state.cluster, key)?;
    let slot = SocketSlot::take(remote.id)?;
    let client = RemoteClient::new(&remote.spec.url, &remote.spec.ca_pem, &remote.spec.token)
        .map_err(remote_unreachable)?;
    let path = remote_path(uri.path());
    let path_and_query = match uri.query() {
        Some(query) => format!("/{path}?{query}"),
        None => format!("/{path}"),
    };
    let mut headers = HeaderMap::new();
    headers.insert(ON_BEHALF_OF_HEADER, on_behalf_of(state, principal));
    let (remote_socket, status) = match client.websocket(&path_and_query, headers).await {
        Ok(socket) => (Ok(socket), 101),
        Err(e) => {
            let (close, status) = refusal(&e);
            (Err(close), status)
        }
    };
    let lost = console.then(|| revoked(state.clone(), principal.clone()));
    let response = ws.on_upgrade(move |mut socket| async move {
        let _slot = slot;
        match remote_socket {
            Ok(remote) => pipe(socket, remote, lost).await,
            Err(close) => {
                let _ = socket.send(Message::Close(Some(close))).await;
            }
        }
    });
    Ok((response, status))
}

/// 원격이 WebSocket을 열지 않은 까닭을 브라우저에 보낼 닫기 프레임과 감사 상태로 바꾼다. 원격 오류 상태는 `4000 + 상태`와
/// 원격 오류 `code`, 저장한 토큰 거절(401)은 HTTP 중계처럼 `4502 remote_unauthorized`, 닿지 못하면 `4502 remote_unreachable`.
fn refusal(e: &RemoteError) -> (CloseFrame, u16) {
    let (code, reason, status) = match e {
        RemoteError::Status(401, _) => (4502, "remote_unauthorized".to_string(), 502),
        RemoteError::Status(status @ 400..=599, code) => (4000 + status, code.clone(), *status),
        _ => (4502, "remote_unreachable".to_string(), 502),
    };
    // 닫는 까닭은 123바이트까지다.
    let mut reason = reason;
    while reason.len() > 120 {
        reason.pop();
    }
    (
        CloseFrame {
            code,
            reason: reason.into(),
        },
        status,
    )
}

/// 콘솔을 연 사용자가 이 클러스터 루트의 `vm.console`을 잃으면 끝나는 future. [`crate::console::RECHECK`]마다 다시 본다
/// (색인은 캐시라 싸다). 저장소를 읽지 못하면 다음 번에 다시 본다.
async fn revoked(state: Arc<AppState>, principal: Principal) {
    loop {
        tokio::time::sleep(crate::console::RECHECK).await;
        match state.authz.effective(&principal, &AuthzTarget::Root) {
            Ok(set) if !set.contains(Privilege::VmConsole) => return,
            _ => {}
        }
    }
}

/// 브라우저와 원격의 WebSocket을 잇는다. 글·바이너리 프레임만 옮기고(핑·퐁은 양쪽이 스스로 답한다) 어느 한쪽이 닫히거나
/// `lost`가 끝나면 둘 다 닫는다. 원격이 닫으면 그 닫기 프레임을 브라우저에 그대로 옮긴다.
async fn pipe(socket: WebSocket, remote: RemoteSocket, lost: Option<impl Future<Output = ()>>) {
    let (mut to_browser, mut from_browser) = socket.split();
    let (mut to_remote, mut from_remote) = remote.split();
    let up = async {
        while let Some(Ok(msg)) = from_browser.next().await {
            let msg = match msg {
                Message::Text(text) => RemoteMessage::text(text.as_str()),
                Message::Binary(data) => RemoteMessage::Binary(data),
                Message::Close(_) => break,
                Message::Ping(_) | Message::Pong(_) => continue,
            };
            if to_remote.send(msg).await.is_err() {
                break;
            }
        }
        None
    };
    let down = async {
        while let Some(Ok(msg)) = from_remote.next().await {
            let msg = match msg {
                RemoteMessage::Text(text) => Message::text(text.as_str()),
                RemoteMessage::Binary(data) => Message::Binary(data),
                RemoteMessage::Close(frame) => {
                    return frame.map(|f| CloseFrame {
                        code: f.code.into(),
                        reason: f.reason.as_str().into(),
                    });
                }
                RemoteMessage::Ping(_) | RemoteMessage::Pong(_) | RemoteMessage::Frame(_) => {
                    continue;
                }
            };
            if to_browser.send(msg).await.is_err() {
                break;
            }
        }
        None
    };
    let lost = async {
        match lost {
            Some(lost) => lost.await,
            None => std::future::pending().await,
        }
        Some(CloseFrame {
            code: 4403,
            reason: "forbidden".into(),
        })
    };
    let close = tokio::select! {
        close = up => close,
        close = down => close,
        close = lost => close,
    };
    let _ = to_browser.send(Message::Close(close)).await;
    let _ = to_remote.send(RemoteMessage::Close(None)).await;
}

/// 중계 요청의 `X-Orbivisor-On-Behalf-Of` 값 `<이 클러스터 이름>/<사용자 이름>`. 보이는 ASCII가 아닌 바이트와 `%`는
/// 퍼센트 인코딩한다(머리 값으로 늘 쓸 수 있게).
fn on_behalf_of(state: &AppState, principal: &Principal) -> HeaderValue {
    let cluster = crate::cluster::cluster_info(state)
        .map(|c| c.shown_name().to_string())
        .unwrap_or_default();
    on_behalf_of_value(&cluster, &principal.name)
}

fn on_behalf_of_value(cluster: &str, user: &str) -> HeaderValue {
    let mut value = String::new();
    for b in format!("{cluster}/{user}").bytes() {
        if b.is_ascii_graphic() && b != b'%' {
            value.push(char::from(b));
        } else {
            value.push_str(&format!("%{b:02X}"));
        }
    }
    HeaderValue::try_from(value).unwrap_or_else(|_| HeaderValue::from_static("-"))
}

/// 돌려줄 응답 헤더. 원격의 본문을 브라우저가 이 클러스터의 페이지로 실행하지 못하게 JSON이 아니면
/// `application/octet-stream`으로 하고, 늘 `nosniff`와 아무것도 허락하지 않는 CSP를 붙인다.
fn response_headers(from: &HeaderMap) -> HeaderMap {
    let mut to = copy(from, &RESPONSE_HEADERS);
    let json = from
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"));
    let content_type = match from.get(CONTENT_TYPE) {
        Some(v) if json => v.clone(),
        _ => HeaderValue::from_static("application/octet-stream"),
    };
    to.insert(CONTENT_TYPE, content_type);
    to.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    to.insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    to
}

/// 요청 경로에서 `/remotes/{key}/api/` 뒤(퍼센트 인코딩 그대로)
fn remote_path(path: &str) -> &str {
    let path = path.strip_prefix("/api/v1").unwrap_or(path);
    path.splitn(5, '/').nth(4).unwrap_or_default()
}

/// 디코딩한 경로 조각
fn segments(path: &str) -> Vec<String> {
    path.split('/').map(percent_decode).collect()
}

/// admin이 아니어도 읽을 수 있는 경로인지([`READABLE`]와 `auth/whoami`, `folders`는 [`FOLDER_ADMIN`] 조각이 없을 때)
fn readable(segments: &[String]) -> bool {
    match segments {
        [auth, whoami] if auth == "auth" && whoami == "whoami" => true,
        // 계획 119: 라이선스 요약만(보고서·합류 확인은 admin이나 클러스터 안에서)
        [license] if license == "license" => true,
        [first, rest @ ..] if first == "folders" => {
            !rest.iter().any(|s| FOLDER_ADMIN.contains(&s.as_str()))
        }
        [first, ..] => READABLE.contains(&first.as_str()),
        [] => false,
    }
}

fn check_path(segments: &[String]) -> Result<(), ApiError> {
    if segments
        .iter()
        .any(|s| s.is_empty() || s == "." || s == "..")
    {
        return Err(ApiError::bad_request(
            "the remote path must not have empty, \".\" or \"..\" segments",
        ));
    }
    Ok(())
}

/// `names`의 헤더만 옮긴다.
fn copy(from: &HeaderMap, names: &[HeaderName]) -> HeaderMap {
    let mut to = HeaderMap::new();
    for name in names {
        for value in from.get_all(name) {
            to.append(name.clone(), value.clone());
        }
    }
    to
}

#[cfg(test)]
mod tests {
    use axum::http::header::{AUTHORIZATION, COOKIE, HOST, ORIGIN, SET_COOKIE};

    use super::*;

    #[test]
    fn only_listed_headers_cross() {
        let mut headers = HeaderMap::new();
        for (name, value) in [
            (AUTHORIZATION, "Bearer opl_local"),
            (COOKIE, "orbivisor_session=s3cret"),
            (ORIGIN, "https://here"),
            (HOST, "here"),
            (CONTENT_TYPE, "application/json"),
            (CONTENT_LENGTH, "2"),
            (IF_MATCH, "7"),
            (ACCEPT, "application/json"),
            (SET_COOKIE, "x=y"),
            (ETAG, "\"1\""),
        ] {
            headers.insert(name, HeaderValue::from_static(value));
        }
        let sent = copy(&headers, &REQUEST_HEADERS);
        let mut names: Vec<&str> = sent.keys().map(HeaderName::as_str).collect();
        names.sort();
        assert_eq!(
            names,
            ["accept", "content-length", "content-type", "if-match"]
        );
        let returned = response_headers(&headers);
        let mut names: Vec<&str> = returned.keys().map(HeaderName::as_str).collect();
        names.sort();
        assert_eq!(
            names,
            [
                "content-length",
                "content-security-policy",
                "content-type",
                "etag",
                "x-content-type-options"
            ]
        );
    }

    /// JSON만 그 Content-Type 그대로, 그 밖(없음 포함)은 octet-stream
    #[test]
    fn only_json_keeps_its_content_type() {
        for (given, sent) in [
            (Some("application/json"), "application/json"),
            (
                Some("Application/JSON; charset=utf-8"),
                "Application/JSON; charset=utf-8",
            ),
            (Some("text/html"), "application/octet-stream"),
            (Some("application/json+x"), "application/octet-stream"),
            (Some("image/svg+xml"), "application/octet-stream"),
            (None, "application/octet-stream"),
        ] {
            let mut headers = HeaderMap::new();
            if let Some(given) = given {
                headers.insert(CONTENT_TYPE, HeaderValue::from_static(given));
            }
            let out = response_headers(&headers);
            assert_eq!(out[CONTENT_TYPE], sent, "{given:?}");
            assert_eq!(out[X_CONTENT_TYPE_OPTIONS], "nosniff");
            assert_eq!(out[CONTENT_SECURITY_POLICY], "default-src 'none'; sandbox");
        }
    }

    #[test]
    fn non_admins_read_only_listed_paths() {
        for ok in [
            "vms",
            "vms/web",
            "storage-pools/p/volumes",
            "backup-stores",
            "tasks",
            "auth/whoami",
            "%76ms",
            "subscription",
            "ha-groups/g",
            "ha-checks/stor",
            "placement-rules",
            "placement",
            "placement/recommendations",
            // 계획 90-3
            "alerts",
            "alerts/history",
            "metrics/cluster",
            "folders",
            "folders/counts",
            "folders/f1",
            "folders/f1/contents",
            "folders/f1/usage",
            "capacity",
            "topology/physical",
            "fleet/summary",
            "fleet/inventory",
            "vms/web/metrics/history",
            "license",
        ] {
            assert!(readable(&segments(ok)), "{ok}");
        }
        for admin in [
            "license/report",
            "license/join-check",
            "users",
            "tokens/x",
            "realms",
            "audit",
            "telemetry",
            "remotes",
            "remotes/dr/api/vms",
            "auth",
            "auth/sessions",
            "auth/whoami/x",
            "%75sers",
            "watch",
            "",
            "unknown",
            // 권한 grant·구성원 경로는 폴더 아래여도 admin만
            "grants",
            "permissions/mine",
            "folders/f1/members",
            "folders/f1/grants",
            "folders/f1/%67rants",
            "alert-rules",
            "notification-targets",
        ] {
            assert!(!readable(&segments(admin)), "{admin}");
        }
    }

    #[test]
    fn paths_follow_the_api_prefix() {
        for uri in ["/api/v1/remotes/dr/api/vms/web", "/remotes/dr/api/vms/web"] {
            assert_eq!(remote_path(uri), "vms/web", "{uri}");
        }
        assert_eq!(remote_path("/remotes/dr/api/a%2Fb"), "a%2Fb");
    }

    #[test]
    fn dot_and_empty_paths_are_refused() {
        for ok in [
            "vms",
            "vms/web",
            "vms/a.b/actions/start",
            "vms/web/console",
            "vms/web/console/x",
            "watch",
            "nodes/watch",
        ] {
            assert!(check_path(&segments(ok)).is_ok(), "{ok}");
        }
        for bad in ["vms/..", "%2e%2E/vms", ".", "vms//web", "vms/", ""] {
            assert_eq!(
                check_path(&segments(bad)).unwrap_err().code,
                "invalid_request",
                "{bad}"
            );
        }
    }

    /// watch와 콘솔(퍼센트 인코딩도 디코딩해서)만 WebSocket 중계다.
    #[test]
    fn watch_and_console_are_websocket_routes() {
        for (path, route) in [
            ("watch", Some(WsRoute::Watch)),
            ("%77atch", Some(WsRoute::Watch)),
            ("vms/web/console", Some(WsRoute::Console("web".into()))),
            ("vms/%77eb/console", Some(WsRoute::Console("web".into()))),
            ("vms/web/c%6Fnsole", Some(WsRoute::Console("web".into()))),
            ("watch/x", None),
            ("nodes/watch", None),
            ("vms/web/console/x", None),
            ("vms/console", None),
            ("nodes/n1/console", None),
        ] {
            assert_eq!(ws_route(&segments(path)), route, "{path}");
        }
    }

    /// watch는 구독 종류가 모두 읽기 허용 종류일 때만 admin이 아니어도 된다.
    #[test]
    fn watch_kinds_decide_who_may_subscribe() {
        for ok in [
            "kinds=vm,task&since=1",
            "since=1&kinds=vm",
            "kinds=vm%2Cnode,folder&since=0",
            "kinds=volume-snapshot&since=0",
        ] {
            assert!(watch_readable(Some(ok)), "{ok}");
        }
        for admin in [
            "kinds=vm,grant&since=1",
            "kinds=group&since=1",
            "kinds=access-role&since=1",
            "kinds=alert-rule&since=1",
            "kinds=&since=1",
            "since=1",
            "",
        ] {
            assert!(!watch_readable(Some(admin)), "{admin}");
        }
        assert!(!watch_readable(None));
    }

    /// 원격 거절은 `4000 + 상태`와 원격 오류 코드, 토큰 거절·닿지 못함은 4502.
    #[test]
    fn remote_refusals_become_close_reasons() {
        for (e, code, reason, status) in [
            (
                RemoteError::Status(403, "forbidden".into()),
                4403,
                "forbidden",
                403,
            ),
            (
                RemoteError::Status(404, "not_found".into()),
                4404,
                "not_found",
                404,
            ),
            (
                RemoteError::Status(409, "vm_not_running".into()),
                4409,
                "vm_not_running",
                409,
            ),
            (
                RemoteError::Status(401, "unauthorized".into()),
                4502,
                "remote_unauthorized",
                502,
            ),
            (
                RemoteError::Status(302, "Found".into()),
                4502,
                "remote_unreachable",
                502,
            ),
            (
                RemoteError::Unreachable("down".into()),
                4502,
                "remote_unreachable",
                502,
            ),
        ] {
            let (frame, got) = refusal(&e);
            assert_eq!(
                (frame.code, frame.reason.as_str(), got),
                (code, reason, status)
            );
        }
        let (frame, _) = refusal(&RemoteError::Status(400, "x".repeat(300)));
        assert!(frame.reason.len() <= 123);
    }

    /// 누가 보냈나 머리는 늘 보이는 ASCII다.
    #[test]
    fn on_behalf_of_is_percent_encoded() {
        for (cluster, user, value) in [
            ("lab", "alice", "lab/alice"),
            ("lab", "김 철수", "lab/%EA%B9%80%20%EC%B2%A0%EC%88%98"),
            ("a%b", "x\r\ny", "a%25b/x%0D%0Ay"),
        ] {
            assert_eq!(on_behalf_of_value(cluster, user), value, "{user}");
        }
    }
}
