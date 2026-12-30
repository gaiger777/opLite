//! SAML 로그인의 끝점(계획 193 설계 §4). `start`는 요청 id를 서명한 상태 쿠키에 넣고 IdP로 보내고, `acs`는 IdP가 브라우저로 보낸
//! 응답을 그 쿠키와 견주어 확인한 뒤 외부 사용자의 세션을 만든다. 상태가 쿠키에 있으므로 어느 노드나 응답을 받는다. 실패는 까닭을
//! 로그에 남기고 `/login?error=<코드>`로 돌려보낸다. OIDC 콜백처럼 시도 제한을 쓰지 않는다(맞힐 비밀이 없다).

use std::sync::Arc;
use std::time::Duration;

use axum::extract::rejection::FormRejection;
use axum::extract::{Path, Query, State};
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Form};
use orbivisor_types::audit::AuditAuth;
use orbivisor_types::auth::{User, external_name_oidc};
use orbivisor_types::realm::{Realm, RealmBackend, SamlRealm};
use serde::Deserialize;
use utoipa::ToSchema;

use crate::audit::AuditNote;
use crate::auth::{Principal, SESSION_TTL};
use crate::error::ApiError;
use crate::oidc::{LoginState, STATE_TTL_SECS, unix_now};
use crate::oidc_login::{
    Code, Failed, StartQuery, failed, no_host, own_uri, realm_named, redirect,
};
use crate::proxy::ForwardedProto;
use crate::saml;
use crate::state::AppState;

const STATE_COOKIE: &str = "orbivisor_saml";
/// 요청 없이 온 응답을 버리고 다시 시작했다는 표시(값은 `1`). 다시 시작한 로그인의 응답도 어느 요청의 답인지 적지 않았으면 IdP가 늘
/// 적지 않는 것이므로, 끝없이 돌지 않고 실패로 끝낸다.
const RESTARTED_COOKIE: &str = "orbivisor_saml_restarted";
/// 상태 쿠키의 Path
const STATE_COOKIE_PATH: &str = "/api/v1/auth/saml";

/// 영역의 ACS 경로. 노드 주소 앞에 붙여 IdP에 등록한다.
fn acs_path(realm: &str) -> String {
    format!("{STATE_COOKIE_PATH}/{realm}/acs")
}

/// 로그인하는 동안의 쿠키(값이 비고 `max_age`가 0이면 지우기). IdP가 다른 사이트에서 POST로 돌려보내므로 `SameSite=None`이고,
/// 브라우저는 `Secure`일 때만 그것을 받는다.
fn login_cookie(name: &str, value: &str, max_age: u64) -> HeaderValue {
    let cookie = format!(
        "{name}={value}; Path={STATE_COOKIE_PATH}; HttpOnly; SameSite=None; Secure; Max-Age={max_age}"
    );
    HeaderValue::from_str(&cookie).expect("ASCII cookie")
}

fn clear_cookies() -> [HeaderValue; 2] {
    [STATE_COOKIE, RESTARTED_COOKIE].map(|name| login_cookie(name, "", 0))
}

/// 이름의 SAML 영역
fn saml_realm(state: &AppState, name: &str) -> Result<(Realm, SamlRealm), Failed> {
    let realm = realm_named(state, name)?;
    match &realm.spec.backend {
        RealmBackend::Saml(saml) => {
            let saml = saml.clone();
            Ok((realm, saml))
        }
        RealmBackend::Ldap(_) | RealmBackend::Oidc(_) => Err(failed(
            Code::SsoFailed,
            format!("realm {name} is not a SAML realm"),
        )),
    }
}

fn state_key(state: &AppState) -> Result<ring::hmac::Key, Failed> {
    let info = crate::cluster::cluster_info(state)?;
    Ok(crate::oidc::saml_state_key(crate::cluster::shared_secret(
        &info,
    )?))
}

/// 영역의 IdP로 SAML 로그인을 시작한다. 요청 id를 서명한 쿠키 `orbivisor_saml`(10분)에 넣고 IdP의 로그인 주소로 보낸다(HTTP-Redirect
/// 바인딩). SAML 영역이 아니면 `/login?error=sso_failed`. 로그인 경고문에 동의해야 하는데(계획 127) `ack=1`이 없으면
/// `/login?error=notice_not_acknowledged`로 보낸다.
#[utoipa::path(get, path = "/auth/saml/{realm}/start", tag = "auth", security(()),
    params(("realm" = String, Path, description = "SAML realm name"), StartQuery),
    responses(
        (status = 302, description = "To the identity provider with the login state cookie, or to /login?error=<code>",
            headers(("location" = String), ("set-cookie" = String))),
        (status = 400, description = "The request has no valid Host header", body = crate::error::ErrorBody)))]
pub async fn saml_start(
    State(state): State<Arc<AppState>>,
    Path(realm): Path<String>,
    Query(q): Query<StartQuery>,
    proto: Option<Extension<ForwardedProto>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    if crate::login_policy::check_acknowledged(&state, q.acknowledged()).is_err() {
        return Ok(redirect("/login?error=notice_not_acknowledged", []));
    }
    let proto = proto.map(|Extension(p)| p.0);
    let acs = own_uri(&state, &headers, proto, &acs_path(&realm)).ok_or_else(no_host)?;
    match begin(&state, &realm, &acs) {
        Ok((location, cookie)) => Ok(redirect(
            &location,
            [login_cookie(STATE_COOKIE, &cookie, STATE_TTL_SECS)],
        )),
        Err(f) => {
            tracing::warn!(realm, reason = %f.reason, "cannot start a SAML login");
            Ok(redirect(&format!("/login?error={}", f.code.as_str()), []))
        }
    }
}

/// IdP 주소와 상태 쿠키 값
fn begin(state: &AppState, name: &str, acs: &str) -> Result<(String, String), Failed> {
    let (realm, saml) = saml_realm(state, name)?;
    let now = unix_now();
    let login = LoginState::new(&realm.name, acs, now);
    let url = saml::redirect_url(
        &saml,
        &saml.sp_entity_id(realm.id),
        acs,
        &saml::request_id(&login.state),
        now,
    )
    .map_err(|e| failed(Code::SsoFailed, e))?;
    Ok((url, login.seal(&state_key(state)?)))
}

/// 우리 쪽(SP) SAML 메타데이터. IdP에 넣으면 entityID와 ACS 주소가 채워진다. 비밀이 없어 로그인 없이 읽는다. SAML 영역이 아니면
/// 없는 영역과 같은 404다.
#[utoipa::path(get, path = "/auth/saml/{realm}/metadata", tag = "auth", security(()),
    params(("realm" = String, Path, description = "SAML realm name")),
    responses(
        (status = 200, description = "Service provider metadata", content_type = "application/samlmetadata+xml", body = String),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn saml_metadata(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
    proto: Option<Extension<ForwardedProto>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let (realm, saml) = saml_realm(&state, &name)
        .map_err(|_| ApiError::not_found(format!("there is no SAML realm {name:?}")))?;
    let proto = proto.map(|Extension(p)| p.0);
    let acs = own_uri(&state, &headers, proto, &acs_path(&realm.name)).ok_or_else(no_host)?;
    Ok((
        [(CONTENT_TYPE, "application/samlmetadata+xml")],
        saml::sp_metadata(&saml.sp_entity_id(realm.id), &acs),
    )
        .into_response())
}

/// IdP가 브라우저로 보내는 폼(HTTP-POST 바인딩). `RelayState`는 쓰지 않는다(로그인하면 늘 `/`로 간다).
#[derive(Debug, Deserialize, ToSchema)]
pub struct AcsForm {
    /// base64로 적은 SAML 응답
    #[serde(rename = "SAMLResponse")]
    pub saml_response: String,
}

/// IdP가 돌려보내는 곳(assertion consumer service). 응답이 답한 요청이 상태 쿠키의 것인지, 영역에 등록한 인증서로 서명했는지, 보낸
/// 곳·받는 곳·기한이 맞는지 보고, 한 번만 받아 외부 사용자 `<이름>@<영역>`의 세션 쿠키를 놓고 `/`로 보낸다. 요청 없이 온 응답(IdP에서
/// 시작한 로그인)은 쓰지 않고 `start`로 보내 한 번만 다시 시작한다. 실패하면
/// `/login?error=<sso_failed|no_role|not_provisioned>`로 보낸다.
#[utoipa::path(post, path = "/auth/saml/{realm}/acs", tag = "auth", security(()),
    params(("realm" = String, Path, description = "SAML realm name")),
    request_body(content = AcsForm, content_type = "application/x-www-form-urlencoded"),
    responses(
        (status = 303, description = "To / with the session cookie, or to /login?error=<code>",
            headers(("location" = String), ("set-cookie" = String)))))]
pub async fn saml_acs(
    State(state): State<Arc<AppState>>,
    Path(realm): Path<String>,
    audit: AuditNote,
    headers: HeaderMap,
    form: Result<Form<AcsForm>, FormRejection>,
) -> Result<Response, ApiError> {
    let mut response = match complete(&state, &realm, &headers, form).await {
        Ok(Some(done)) => {
            audit.principal(
                Principal {
                    user: done.user.id,
                    name: done.user.name.clone(),
                    role: done.user.spec.role,
                    token: None,
                },
                AuditAuth::Session,
            );
            audit.detail(format!("realm={realm} username={}", done.username));
            let session = crate::users::new_session(&state, &done.user, done.ttl).await?;
            redirect("/", session.into_iter().chain(clear_cookies()))
        }
        Ok(None) => {
            audit.detail(format!("realm={realm} started at the identity provider"));
            redirect(
                &format!("{STATE_COOKIE_PATH}/{realm}/start"),
                [login_cookie(RESTARTED_COOKIE, "1", STATE_TTL_SECS)],
            )
        }
        Err(f) => {
            tracing::warn!(realm, code = f.code.as_str(), reason = %f.reason, "a SAML login failed");
            audit.detail(f.audit_detail(&realm));
            audit.failed();
            redirect(
                &format!("/login?error={}", f.code.as_str()),
                clear_cookies(),
            )
        }
    };
    // POST의 답이므로 다음 요청이 GET이 되게 303으로 보낸다.
    *response.status_mut() = StatusCode::SEE_OTHER;
    Ok(response)
}

struct Done {
    user: User,
    /// 영역 안의 이름(소문자)
    username: String,
    ttl: Duration,
}

/// 응답을 읽고 확인한다. 요청 없이 온 응답이면 None이다. CPU만 쓴다.
fn read(
    form: &AcsForm,
    cookie: Option<&str>,
    key: &ring::hmac::Key,
    realm: &Realm,
    saml: &SamlRealm,
    now: i64,
) -> Result<Option<(String, saml::Login)>, Failed> {
    let fail = |reason: String| failed(Code::SsoFailed, reason);
    let xml = saml::decode(&form.saml_response).map_err(fail)?;
    // 1. 우리가 이 브라우저에서 시작한 로그인의 답인가
    let Some(request_id) = saml::in_response_to(&xml).map_err(fail)? else {
        return Ok(None);
    };
    let cookie = cookie.ok_or_else(|| {
        fail("there is no login state cookie (the browser blocked it, or the sign-in took longer than 10 minutes)".into())
    })?;
    let login = LoginState::open(cookie, key, saml::state_of(&request_id), now)?;
    if login.realm != realm.name {
        return Err(fail(format!("the sign-in began at realm {}", login.realm)));
    }
    // 2. 응답
    let found = saml::check(
        &xml,
        &saml::Expect {
            saml,
            realm: realm.id,
            acs: &login.redirect_uri,
            request_id: &request_id,
            now,
        },
    )
    .map_err(fail)?;
    Ok(Some((request_id, found)))
}

/// 응답을 확인하고 로그인을 끝낸다. 요청 없이 온 응답이면 None이다.
async fn complete(
    state: &AppState,
    realm: &str,
    headers: &HeaderMap,
    form: Result<Form<AcsForm>, FormRejection>,
) -> Result<Option<Done>, Failed> {
    let fail = |reason: String| failed(Code::SsoFailed, reason);
    let (realm, saml) = saml_realm(state, realm)?;
    let Form(form) = form.map_err(|e| fail(e.body_text()))?;
    let cookie = crate::auth::cookie_value(headers, STATE_COOKIE).map(str::to_string);
    let key = state_key(state)?;
    let now = unix_now();
    // 로그인하지 않은 누구나 보낼 수 있는 XML이다. 비밀번호 확인처럼 API 실행기 밖에서 읽는다.
    let answer = {
        let (realm, saml) = (realm.clone(), saml.clone());
        tokio::task::spawn_blocking(move || {
            read(&form, cookie.as_deref(), &key, &realm, &saml, now)
        })
        .await
        .map_err(|e| fail(format!("the response could not be read: {e}")))??
    };
    let Some((request_id, found)) = answer else {
        if crate::auth::cookie_value(headers, RESTARTED_COOKIE).is_some() {
            return Err(fail(
                "the identity provider does not say which request it answers (InResponseTo is missing)".into(),
            ));
        }
        return Ok(None);
    };
    // 3. 한 번만. 표시는 상태 쿠키가 살아 있는 동안 남으면 된다(그 뒤로는 쿠키가 막는다).
    let keep = Duration::from_secs(2 * STATE_TTL_SECS);
    if !state.use_once(&format!("saml:{request_id}"), keep).await? {
        return Err(fail("this response was already used".into()));
    }
    // 4. 사용자
    if found.groups_omitted && realm.spec.scim.is_none() {
        tracing::warn!(
            realm = realm.name,
            user = found.username,
            "the identity provider sent a link instead of the groups (too many groups); assign fewer groups to this application or use SCIM"
        );
    }
    let name = external_name_oidc(&found.username, &realm.name).map_err(|e| {
        fail(format!(
            "the username {:?} cannot be used: {e}",
            found.username
        ))
    })?;
    // 이름을 다시 쓴 다른 사람이 이 사용자로 로그인하지 못하게 IdP의 사용자에 묶는다(OIDC의 iss·sub와 같다).
    let subject = format!("{} {}", saml.idp_entity_id, found.name_id);
    let user = crate::users::external_login(state, &realm, &name, &subject, &found.groups).await?;
    let username = name[..name.len() - realm.name.len() - 1].to_string();
    // 시계 차로 음수가 되지 않는다(`check`가 지난 것을 거절했다).
    let ttl = found.session_until.map_or(SESSION_TTL, |until| {
        Duration::from_secs(until.saturating_sub(now).max(1) as u64)
    });
    Ok(Some(Done {
        user,
        username,
        ttl,
    }))
}
