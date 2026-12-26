//! 원격 클러스터에 아이디·암호(필요하면 OTP)로 로그인해 API 토큰을 받는다 — `POST /remotes/token`(계획 122 §4). 고정 CA로만
//! 연결하고(사람이 확인한 지문), 암호·OTP는 저장·로그·감사·응답 어디에도 넣지 않는다(`Zeroizing`, 가린 `Debug`). 받은
//! 토큰은 웹이 원격 만들기·고치기의 토큰 칸에 넣어 보낸다 — 이 처리기는 원격을 저장하지 않는다.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::{Method, StatusCode};
use orbivisor_types::node::API_TOKEN_POLICY;
use orbivisor_types::remote::{normalize_ca_fingerprint, normalize_url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::ToSchema;
use zeroize::Zeroizing;

use crate::audit::AuditNote;
use crate::auth::{Action, Principal};
use crate::error::{ApiError, Json};
use crate::remote_client::{Exchange, RemoteClient, fetch_ca};
use crate::remotes::remote_unreachable;
use crate::state::AppState;

/// 로그인부터 로그아웃까지 전체 시간 제한
const LOGIN_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoteTokenRequest {
    /// `https://<호스트>[:포트]`
    pub url: String,
    /// 사람이 확인한 원격 CA 지문. 받은 CA가 다르면 암호를 보내기 전에 400 `remote_fingerprint_mismatch`.
    pub ca_fingerprint: String,
    /// 원격 사용자 이름. LDAP 영역 사용자는 `<이름>@<영역>`.
    pub username: String,
    /// 원격 비밀번호(저장하지 않는다 — 요청이 끝나면 메모리에서 지운다)
    pub password: String,
    /// 2단계 인증 코드(TOTP 6자리). 원격 계정이 요구할 때.
    #[serde(default)]
    #[schema(nullable = false)]
    pub otp: Option<String>,
    /// 토큰 만료(유닉스 초). 이것도 `no_expiry`도 없으면 원격의 기본(90일).
    #[serde(default)]
    #[schema(nullable = false)]
    pub expires_at: Option<u64>,
    /// 기한 없는 토큰(원격 정책이 허락할 때만 — 자동 교체가 꺼진다)
    #[serde(default)]
    #[schema(default)]
    pub no_expiry: bool,
}

// 요청이 끝나면 암호·OTP를 메모리에서 지운다.
impl Drop for RemoteTokenRequest {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.password);
        if let Some(otp) = &mut self.otp {
            zeroize::Zeroize::zeroize(otp);
        }
    }
}

// 암호·OTP가 로그에 나가지 않게 가린다.
impl std::fmt::Debug for RemoteTokenRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteTokenRequest")
            .field("url", &self.url)
            .field("ca_fingerprint", &self.ca_fingerprint)
            .field("username", &self.username)
            .field("password", &"***")
            .field("otp", &self.otp.as_ref().map(|_| "***"))
            .finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct RemoteTokenResponse {
    /// 원격에서 만든 API 토큰(`opl_<id>_<비밀>`) — 원격 만들기·고치기의 `token`에 넣는다. 다시 볼 수 없다.
    pub token: String,
    /// 원격의 토큰 이름
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub expires_at: Option<u64>,
    /// 자동 교체 가능 토큰이다(원격이 `api-token-policy`를 안다).
    pub rotatable: bool,
}

impl std::fmt::Debug for RemoteTokenResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteTokenResponse")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

fn bad(code: &'static str, message: impl Into<String>) -> ApiError {
    ApiError::bad_request(message).with_code(code)
}

/// 원격 클러스터에 로그인해 이 클러스터가 쓸 API 토큰(`remote-<이 클러스터 이름>`, 자동 교체 가능)을 만든다(계획 122 §4).
/// 원격의 거절: 틀린 아이디·암호·OTP 400 `remote_login_failed`, 시도 제한 429 `remote_too_many_attempts`, OTP 필요 400
/// `remote_otp_required`, 패스키만 있는 계정 400 `remote_passkey_only`(원격 웹에서 토큰을 만든다), 2단계 인증 등록 필요 400
/// `remote_second_factor_enroll`. 401에 다시 하지 않는다(시도 제한·잠금은 원격의 일). 30초 제한.
#[utoipa::path(post, path = "/remotes/token", tag = "remotes",
    request_body = RemoteTokenRequest,
    responses((status = 200, body = RemoteTokenResponse), (status = "4XX", body = crate::error::ErrorBody),
              (status = 502, body = crate::error::ErrorBody)))]
pub async fn remote_token(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<RemoteTokenRequest>,
) -> Result<Json<RemoteTokenResponse>, ApiError> {
    state.authorize(
        &principal,
        Action::Write,
        <orbivisor_types::remote::RemoteSpec as orbivisor_types::resource::ResourceSpec>::KIND,
    )?;
    let url = normalize_url(&req.url).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let fingerprint = normalize_ca_fingerprint(&req.ca_fingerprint).ok_or_else(|| {
        ApiError::bad_request("ca_fingerprint must be sha256: followed by 64 hexadecimal digits")
    })?;
    let username = req.username.trim();
    if username.is_empty() || username.len() > 256 || username.chars().any(char::is_control) {
        return Err(ApiError::bad_request("username is required"));
    }
    if req.expires_at.is_some() && req.no_expiry {
        return Err(ApiError::bad_request(
            "give expires_at or no_expiry, not both",
        ));
    }
    let local = crate::cluster::cluster_info(&state)?;
    let local_fp =
        orbivisor_peer::pki::fingerprint(&local.spec.ca_cert_pem).map_err(ApiError::internal)?;
    let identity =
        orbivisor_peer::pki::cluster_identity(&local.spec).map_err(ApiError::internal)?;
    let cluster_id = orbivisor_types::subscription::normalize_cluster_id(&identity)
        .ok_or_else(|| ApiError::internal("the cluster identity is not a cluster ID"))?;
    let name = token_name(local.shown_name());
    // 감사: 누가 어느 원격에서 어느 사용자로 — 암호·토큰은 넣지 않는다.
    audit.detail(format!("token for remote {url} as user {username}"));
    let work = obtain(
        &url,
        &fingerprint,
        &local_fp,
        username,
        &req,
        &name,
        &cluster_id,
    );
    let got = tokio::time::timeout(LOGIN_TIMEOUT, work)
        .await
        .map_err(|_| remote_unreachable("timed out signing in to the remote cluster"))??;
    audit.detail(format!(
        "token {} obtained from remote {url} as user {username}",
        got.name
    ));
    Ok(Json(got))
}

/// 암호·OTP가 든 요청 본문. 버릴 때(시간 제한으로 요청이 끊겨도) 문자열 값을 메모리에서 지운다 — 직렬화한 요청 버퍼는
/// hyper가 버린다(할 수 있는 만큼).
struct SecretBody(Value);

impl Drop for SecretBody {
    fn drop(&mut self) {
        if let Some(map) = self.0.as_object_mut() {
            for value in map.values_mut() {
                if let Value::String(s) = value {
                    zeroize::Zeroize::zeroize(s);
                }
            }
        }
    }
}

/// 원격 토큰 이름 `remote-<이 클러스터 이름>`(63자에 맞게 자름)
fn token_name(cluster: &str) -> String {
    let name = format!("remote-{cluster}");
    name[..name.len().min(60)].trim_end_matches('-').to_string()
}

#[allow(clippy::too_many_arguments)]
async fn obtain(
    url: &str,
    fingerprint: &str,
    local_fp: &str,
    username: &str,
    req: &RemoteTokenRequest,
    name: &str,
    cluster_id: &str,
) -> Result<RemoteTokenResponse, ApiError> {
    // 1. CA를 받아 사람이 확인한 지문과 견준다 — 다르면 암호를 보내지 않는다.
    let pem = fetch_ca(url).await.map_err(remote_unreachable)?;
    let actual = orbivisor_peer::pki::fingerprint(&pem).map_err(remote_unreachable)?;
    if actual != fingerprint {
        return Err(bad(
            "remote_fingerprint_mismatch",
            format!("the remote CA fingerprint is {actual}, not {fingerprint}"),
        ));
    }
    if actual == local_fp {
        return Err(bad("remote_is_local", "the remote is this cluster"));
    }
    let client = RemoteClient::anonymous(url, &pem).map_err(remote_unreachable)?;
    // 2. 로그인. `alice@corp`는 영역 `corp`의 `alice`다.
    let body = SecretBody(match username.rsplit_once('@') {
        Some((user, realm)) if !user.is_empty() && !realm.is_empty() => {
            json!({ "username": user, "password": req.password.as_str(), "realm": realm })
        }
        _ => json!({ "username": username, "password": req.password.as_str() }),
    });
    let login = client
        .exchange(Method::POST, "/auth/login", Some(&body.0), None)
        .await
        .map_err(remote_unreachable);
    // 본문의 암호를 곧 지운다.
    drop(body);
    let login = login?;
    if login.status != 200 {
        return Err(login_error(&login));
    }
    let Some(cookie) = login.set_cookie.clone() else {
        return Err(remote_unreachable(
            "the remote cluster did not return a session",
        ));
    };
    let cookie = Zeroizing::new(cookie);
    let result = with_session(&client, &cookie, &login.body, req, name, cluster_id).await;
    // 4. 세션은 곧 닫는다(실패 무시).
    let _ = client
        .exchange(Method::POST, "/auth/logout", None, Some(&cookie))
        .await;
    result
}

/// 로그인 뒤: 둘째 단계, 기능 읽기, 토큰 만들기
async fn with_session(
    client: &RemoteClient,
    cookie: &str,
    login: &Value,
    req: &RemoteTokenRequest,
    name: &str,
    cluster_id: &str,
) -> Result<RemoteTokenResponse, ApiError> {
    if let Some(prompt) = login.get("second_factor").filter(|p| p.is_object()) {
        if prompt["enroll"].as_bool() == Some(true) {
            return Err(bad(
                "remote_second_factor_enroll",
                "the remote account must enroll a second factor first; sign in to the remote cluster's web UI",
            ));
        }
        let methods: Vec<&str> = prompt["methods"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m.as_str())
            .collect();
        if !methods.contains(&"totp") {
            return Err(bad(
                "remote_passkey_only",
                "the remote account signs in with a passkey only; create an API token in the remote cluster's web UI and paste it",
            ));
        }
        let Some(otp) = req.otp.as_ref().filter(|o| !o.trim().is_empty()) else {
            return Err(bad(
                "remote_otp_required",
                "the remote account needs a two-factor code",
            ));
        };
        let body = SecretBody(json!({ "totp": otp.trim() }));
        let step = client
            .exchange(
                Method::POST,
                "/auth/login/second-factor",
                Some(&body.0),
                Some(cookie),
            )
            .await
            .map_err(remote_unreachable);
        drop(body);
        let step = step?;
        if step.status != 200 {
            return Err(login_error(&step));
        }
    }
    // 3. 원격이 자동 교체를 알면 교체 가능 토큰, 아니면 보통 토큰(기한 경보가 맡는다).
    let features = client
        .exchange(Method::GET, "/cluster/features", None, Some(cookie))
        .await
        .map_err(remote_unreachable)?;
    let rotatable = features.status == 200
        && features.body["features"]
            .as_array()
            .is_some_and(|f| f.iter().any(|f| f == API_TOKEN_POLICY));
    let mut body = json!({ "name": name });
    if let Some(at) = req.expires_at {
        body["expires_at"] = json!(at);
    }
    if req.no_expiry {
        body["no_expiry"] = json!(true);
    } else if rotatable {
        body["rotatable"] = json!(true);
        body["bound_cluster"] = json!(cluster_id);
    }
    for attempt in 0..9 {
        if attempt > 0 {
            body["name"] = json!(format!("{name}-{}", attempt + 1));
        }
        let created = client
            .exchange(Method::POST, "/tokens", Some(&body), Some(cookie))
            .await
            .map_err(remote_unreachable)?;
        match created.status {
            201 | 200 => {
                let token = created.body["secret"]
                    .as_str()
                    .filter(|t| orbivisor_types::remote::token_id(t).is_some())
                    .ok_or_else(|| remote_unreachable("the remote cluster did not return a token"))?
                    .to_string();
                return Ok(RemoteTokenResponse {
                    token,
                    name: created.body["token"]["name"]
                        .as_str()
                        .unwrap_or(name)
                        .to_string(),
                    expires_at: created.body["token"]["expires_at"].as_u64(),
                    rotatable: created.body["token"]["rotation"].is_object(),
                });
            }
            // 같은 이름이 있으면 `-2`…`-9`
            409 if matches!(created.error().0.as_str(), "already_exists" | "name_taken") => {
                continue;
            }
            _ => {
                let (code, message) = created.error();
                return Err(ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "remote_token_refused",
                    format!("the remote cluster refused to create the token: {message} ({code})"),
                ));
            }
        }
    }
    Err(ApiError::conflict(
        "remote_token_refused",
        format!("the remote cluster already has tokens named {name}…-9; delete old ones there"),
    ))
}

/// 원격 로그인 거절을 이 클러스터의 오류로(원격의 말을 옮기되 401은 400 — 이 클러스터의 로그인 문제로 보이지 않게)
fn login_error(r: &Exchange) -> ApiError {
    let (code, message) = r.error();
    match r.status {
        429 => ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "remote_too_many_attempts",
            format!(
                "the remote cluster blocked sign-ins for a while: {message}{}",
                r.retry_after
                    .as_deref()
                    .map(|s| format!(" (retry after {s} s)"))
                    .unwrap_or_default()
            ),
        ),
        400 | 401 | 403 => bad(
            "remote_login_failed",
            format!(
                "the remote cluster refused the sign-in: {message}{}",
                if code.is_empty() {
                    String::new()
                } else {
                    format!(" ({code})")
                }
            ),
        ),
        _ => remote_unreachable(format!(
            "the remote cluster answered HTTP {}: {message}",
            r.status
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_names_fit() {
        assert_eq!(token_name("lab"), "remote-lab");
        assert!(token_name(&"a".repeat(63)).len() <= 60);
        let req: RemoteTokenRequest = serde_json::from_value(json!({
            "url": "https://x", "ca_fingerprint": "f", "username": "u", "password": "hunter2-secret", "otp": "123456"
        }))
        .unwrap();
        let debug = format!("{req:?}");
        assert!(
            !debug.contains("hunter2") && !debug.contains("123456"),
            "{debug}"
        );
    }
}
