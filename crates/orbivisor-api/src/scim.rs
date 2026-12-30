//! SCIM 2.0(RFC 7643·7644) 끝점 `/api/v1/scim/v2/{realm}`(계획 193 설계 §5). IdP가 영역의 사용자와 그룹을 넣고 뺀다. 경로표의
//! [`Scim`](crate::authz_routes::Rule::Scim) 규칙이 영역의 SCIM 토큰을 확인하고 영역을 [`ScimCaller`]로 싣는다. 표준 규약이라
//! API 문서(OpenAPI)에는 넣지 않는다.
//!
//! IdP마다 다른 버릇을 받는다: Entra ID의 대문자 `Replace`, 글로 적은 `"False"`, `path` 없는 값 묶음, 값으로 고른 `members` 빼기.
//! 우리가 두지 않는 속성은 버리고 성공으로 답한다(그 밖의 바꾸기가 막히지 않게).

use std::collections::HashSet;
use std::sync::Arc;

use axum::Extension;
use axum::body::Bytes;
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, LOCATION};
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_types::audit::AuditAuth;
use orbivisor_types::auth::{
    ApiTokenSpec, Role, ScimGroup, ScimGroupSpec, ScimUser, User, UserSpec, external_name_oidc,
};
use orbivisor_types::realm::{Realm, RealmSpec, same_group};
use orbivisor_types::resource::Resource;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::error::ApiError;
use crate::proxy::ForwardedProto;
use crate::scim_sync::{GroupNames, aliases, change_user, groups_of, settle, settle_all, users_of};
use crate::state::AppState;

const USER_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:User";
const GROUP_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:Group";
const LIST_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:ListResponse";
const ERROR_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:Error";
const CONFIG_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:ServiceProviderConfig";
const TYPE_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:ResourceType";
const SCHEMA_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:Schema";

/// 토큰의 앞. 뒤는 `<영역 id>_<토큰 id>_<비밀>`(id는 하이픈 없이)이다.
pub(crate) const TOKEN_PREFIX: &str = "opl_scim_";
const MAX_PAGE: usize = 200;
const DEFAULT_PAGE: usize = 100;
/// 영역 하나의 사용자·그룹 최대 수와 한 사용자가 드는 그룹 최대 수
const MAX_USERS: usize = 10_000;
const MAX_GROUPS: usize = 1_000;
const MAX_USER_GROUPS: usize = 200;
/// 이름·메일·IdP id의 최대 글자 수
const MAX_TEXT: usize = 256;
/// `scim_last_request_at`을 적는 간격(초). 적을 때마다 영역의 revision이 오르므로(그사이 연 영역 수정이 409가 된다) 드물게 적는다.
const TOUCH_SECS: u64 = 600;
/// 멤버를 여럿 바꿀 때 함께 쓰는 수
const PARALLEL: usize = 8;

/// SCIM 토큰으로 인증된 요청의 영역(미들웨어가 싣는다)
#[derive(Clone)]
pub(crate) struct ScimCaller(Arc<Realm>);

/// 영역 아래의 경로들
pub(crate) fn routes() -> axum::Router<Arc<AppState>> {
    use axum::routing::{any, get};
    axum::Router::new()
        .route("/scim/v2/{realm}/Users", get(list_users).post(create_user))
        .route(
            "/scim/v2/{realm}/Users/{id}",
            get(get_user)
                .put(put_user)
                .patch(patch_user_route)
                .delete(delete_user),
        )
        .route(
            "/scim/v2/{realm}/Groups",
            get(list_groups).post(create_group),
        )
        .route(
            "/scim/v2/{realm}/Groups/{id}",
            get(get_group)
                .put(put_group)
                .patch(patch_group)
                .delete(delete_group),
        )
        .route(
            "/scim/v2/{realm}/ServiceProviderConfig",
            get(service_provider_config),
        )
        .route("/scim/v2/{realm}/ResourceTypes", get(resource_types))
        .route("/scim/v2/{realm}/Schemas", get(schemas))
        .route("/scim/v2/{realm}/{*path}", any(unsupported))
}

/// SCIM 꼴의 오류 응답(RFC 7644 §3.12)
#[derive(Debug)]
pub(crate) struct ScimError {
    status: StatusCode,
    kind: Option<&'static str>,
    detail: String,
}

impl ScimError {
    fn new(status: StatusCode, kind: Option<&'static str>, detail: impl Into<String>) -> Self {
        Self {
            status,
            kind,
            detail: detail.into(),
        }
    }

    fn value(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, Some("invalidValue"), detail)
    }

    fn taken(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, Some("uniqueness"), detail)
    }

    fn missing(what: &str) -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            None,
            format!("there is no such {what} in this realm"),
        )
    }
}

impl From<ApiError> for ScimError {
    fn from(e: ApiError) -> Self {
        Self::new(e.status, None, e.message)
    }
}

impl From<ClusterError> for ScimError {
    fn from(e: ClusterError) -> Self {
        ApiError::from(e).into()
    }
}

impl IntoResponse for ScimError {
    fn into_response(self) -> Response {
        let mut body = json!({
            "schemas": [ERROR_SCHEMA],
            "status": self.status.as_u16().to_string(),
            "detail": self.detail,
        });
        if let Some(kind) = self.kind {
            body["scimType"] = kind.into();
        }
        scim_json(self.status, body)
    }
}

fn scim_json(status: StatusCode, body: Value) -> Response {
    (
        status,
        [(CONTENT_TYPE, "application/scim+json")],
        body.to_string(),
    )
        .into_response()
}

/// `Authorization: Bearer opl_scim_…`이 경로의 영역에 등록된, 기한이 남은 토큰인가. 비밀은 256비트라 맞혀 볼 수 없으므로 시도 제한을
/// 쓰지 않는다. 무엇이 틀렸는지는 알리지 않는다.
pub(crate) fn authenticate(
    state: &AppState,
    parts: &Parts,
    realm: &str,
) -> Result<ScimCaller, ScimError> {
    let denied = || {
        ScimError::new(
            StatusCode::UNAUTHORIZED,
            None,
            "the SCIM token is not valid for this realm",
        )
    };
    let (realm_id, token_id, secret) = parts
        .headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .and_then(|(_, token)| token.trim().strip_prefix(TOKEN_PREFIX))
        .and_then(|rest| {
            let mut fields = rest.splitn(3, '_');
            Some((
                Uuid::try_parse(fields.next()?).ok()?,
                Uuid::try_parse(fields.next()?).ok()?,
                fields.next()?,
            ))
        })
        .ok_or_else(denied)?;
    let realm = state
        .cluster
        .get_by_name::<RealmSpec>(realm)?
        .filter(|r| r.id == realm_id)
        .ok_or_else(denied)?;
    let hash = crate::auth::sha256_hex(secret);
    let now = crate::auth::unix_now();
    let valid = realm.spec.scim.as_ref().is_some_and(|s| {
        s.tokens.iter().any(|t| {
            t.id == token_id
                && t.expires_at > now
                && crate::oidc::same(t.secret_hash.as_bytes(), hash.as_bytes())
        })
    });
    if !valid {
        return Err(denied());
    }
    AuditNote::of(parts).principal(
        Principal {
            user: Uuid::nil(),
            // 사용자 이름에는 `:`이 없으므로 사람과 섞이지 않는다.
            name: format!("scim:{}", realm.name),
            role: Role::None,
            token: Some(token_id),
        },
        AuditAuth::Token,
    );
    if realm
        .status
        .scim_last_request_at
        .is_none_or(|at| at + TOUCH_SECS <= now)
    {
        touch(state, &realm, now);
    }
    Ok(ScimCaller(Arc::new(realm)))
}

/// 마지막 요청의 때를 적는다(영역 화면이 동기화가 멈췄는지 보인다). 놓쳐도 다음 요청이 적는다.
fn touch(state: &AppState, realm: &Realm, now: u64) {
    let cluster = state.cluster.clone();
    let (id, revision) = (realm.id, realm.revision);
    let mut status = realm.status.clone();
    status.scim_last_request_at = Some(now);
    tokio::spawn(async move {
        if let Err(e) = cluster
            .update_status_checked::<RealmSpec>(id, revision, &status)
            .await
        {
            tracing::debug!(error = %e, "the time of the last SCIM request is not recorded");
        }
    });
}

// ── 요청에서 읽기 ──

fn body(bytes: &Bytes) -> Result<Map<String, Value>, ScimError> {
    match serde_json::from_slice(bytes) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(ScimError::new(
            StatusCode::BAD_REQUEST,
            Some("invalidSyntax"),
            "the body must be a JSON object",
        )),
    }
}

/// 속성 이름은 대소문자를 가리지 않는다(RFC 7643 §2.1).
fn attribute<'a>(map: &'a Map<String, Value>, name: &str) -> Option<&'a Value> {
    map.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v)
}

/// 글 속성. null과 빈 글은 없는 것이다.
fn text(name: &str, value: &Value) -> Result<Option<String>, ScimError> {
    match value {
        Value::Null => Ok(None),
        Value::String(s) => {
            let s = s.trim();
            if s.chars().count() > MAX_TEXT || s.chars().any(char::is_control) {
                return Err(ScimError::value(format!(
                    "{name} must be at most {MAX_TEXT} characters without control characters"
                )));
            }
            Ok((!s.is_empty()).then(|| s.to_string()))
        }
        _ => Err(ScimError::value(format!("{name} must be a string"))),
    }
}

/// 참·거짓. Entra ID는 글(`"False"`)로 보내기도 한다.
fn boolean(name: &str, value: &Value) -> Result<bool, ScimError> {
    match value {
        Value::Bool(b) => Ok(*b),
        Value::String(s) if s.eq_ignore_ascii_case("true") => Ok(true),
        Value::String(s) if s.eq_ignore_ascii_case("false") => Ok(false),
        _ => Err(ScimError::value(format!("{name} must be true or false"))),
    }
}

/// `emails`에서 하나: 기본 주소, 없으면 직장 주소, 없으면 처음 것
fn email(value: &Value) -> Result<Option<String>, ScimError> {
    let Value::Array(list) = value else {
        return if value.is_null() {
            Ok(None)
        } else {
            Err(ScimError::value("emails must be an array"))
        };
    };
    let list: Vec<&Map<String, Value>> = list.iter().filter_map(Value::as_object).collect();
    let chosen = list
        .iter()
        .find(|m| attribute(m, "primary").is_some_and(|p| boolean("primary", p).unwrap_or(false)))
        .or_else(|| {
            list.iter()
                .find(|m| attribute(m, "type").and_then(Value::as_str) == Some("work"))
        })
        .or(list.first());
    match chosen.and_then(|m| attribute(m, "value")) {
        Some(v) => text("emails", v),
        None => Ok(None),
    }
}

/// 사용자의 속성 하나를 적는다. `name`은 소문자로 바꾼 경로다. 두지 않는 속성은 버린다. 이름(`userName`)은 바꿀 수 없다.
fn set_user(
    user: &mut ScimUser,
    user_name: &str,
    name: &str,
    value: &Value,
) -> Result<(), ScimError> {
    match name {
        "active" => user.active = boolean("active", value)?,
        "externalid" => user.external_id = text("externalId", value)?,
        "displayname" => user.display_name = text("displayName", value)?,
        "name" => {
            if let Value::Object(map) = value {
                for (key, value) in map {
                    let name = format!("name.{}", key.to_ascii_lowercase());
                    set_user(user, user_name, &name, value)?;
                }
            }
        }
        "name.givenname" => user.given_name = text("name.givenName", value)?,
        "name.familyname" => user.family_name = text("name.familyName", value)?,
        "emails" => user.email = email(value)?,
        "username" => {
            let same = value
                .as_str()
                .is_some_and(|v| v.trim().eq_ignore_ascii_case(user_name));
            if !same {
                return Err(ScimError::new(
                    StatusCode::CONFLICT,
                    Some("mutability"),
                    "userName cannot be changed; remove the user from the application at the identity provider and add them again",
                ));
            }
        }
        // `emails[type eq "work"].value`
        _ if name.starts_with("emails[")
            && name.ends_with("].value")
            && (name.contains("\"work\"") || name.contains("primary eq true")) =>
        {
            user.email = text("emails", value)?;
        }
        _ => {}
    }
    Ok(())
}

/// PATCH 동작 하나
struct Op {
    kind: OpKind,
    /// 소문자, 스키마 이름을 뗀 것
    path: Option<String>,
    value: Value,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpKind {
    Add,
    Replace,
    Remove,
}

/// `urn:…:User:active` → `active`
fn strip_schema(path: &str) -> String {
    let path = path.trim();
    [USER_SCHEMA, GROUP_SCHEMA]
        .iter()
        .find_map(|s| {
            path.get(..s.len())
                .filter(|p| p.eq_ignore_ascii_case(s))
                .and_then(|_| path[s.len()..].strip_prefix(':'))
        })
        .unwrap_or(path)
        .to_ascii_lowercase()
}

fn operations(bytes: &Bytes) -> Result<Vec<Op>, ScimError> {
    let syntax = |m: &str| ScimError::new(StatusCode::BAD_REQUEST, Some("invalidSyntax"), m);
    let map = body(bytes)?;
    let Some(Value::Array(list)) = attribute(&map, "Operations") else {
        return Err(syntax("Operations must be an array"));
    };
    list.iter()
        .map(|op| {
            let op = op
                .as_object()
                .ok_or_else(|| syntax("each operation must be an object"))?;
            let kind = attribute(op, "op")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let kind = match kind.to_ascii_lowercase().as_str() {
                "add" => OpKind::Add,
                "replace" => OpKind::Replace,
                "remove" => OpKind::Remove,
                _ => return Err(syntax("op must be add, replace or remove")),
            };
            let path = attribute(op, "path")
                .and_then(Value::as_str)
                .map(strip_schema)
                .filter(|p| !p.is_empty());
            if kind == OpKind::Remove && path.is_none() {
                return Err(ScimError::new(
                    StatusCode::BAD_REQUEST,
                    Some("noTarget"),
                    "remove needs a path",
                ));
            }
            let value = attribute(op, "value").cloned().unwrap_or(Value::Null);
            if path.is_none() && !value.is_object() {
                return Err(ScimError::value("value must be an object without a path"));
            }
            Ok(Op { kind, path, value })
        })
        .collect()
}

fn patch_user(user: &mut ScimUser, user_name: &str, ops: &[Op]) -> Result<(), ScimError> {
    for op in ops {
        match (&op.path, &op.value) {
            // 지운 `active`는 뜻이 없으므로 그대로 둔다(꺼진 사용자를 켜지 않는다).
            (Some(path), _) if op.kind == OpKind::Remove => {
                if path != "active" && path != "username" {
                    set_user(user, user_name, path, &Value::Null)?;
                }
            }
            (Some(path), value) => set_user(user, user_name, path, value)?,
            (None, Value::Object(map)) => {
                for (key, value) in map {
                    set_user(user, user_name, &strip_schema(key), value)?;
                }
            }
            (None, _) => {}
        }
    }
    Ok(())
}

/// 그룹의 멤버 바꾸기
#[derive(Debug, PartialEq, Eq)]
enum Members {
    Add(Vec<Uuid>),
    Remove(Vec<Uuid>),
    /// 이 사용자들만 남긴다.
    Set(Vec<Uuid>),
}

fn member_ids(value: &Value) -> Result<Vec<Uuid>, ScimError> {
    let one = |v: &Value| {
        v.as_object()
            .and_then(|m| attribute(m, "value"))
            .and_then(Value::as_str)
            .and_then(|s| Uuid::try_parse(s).ok())
            .ok_or_else(|| ScimError::value("each member needs the id of a user of this realm"))
    };
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Array(list) => list.iter().map(one).collect(),
        one_member => Ok(vec![one(one_member)?]),
    }
}

/// `members[value eq "<id>"]`의 id
fn selected_member(path: &str) -> Option<Uuid> {
    let filter = path.strip_prefix("members[")?.strip_suffix(']')?;
    match conditions(filter).ok()?.as_slice() {
        [(name, value)] if name == "value" => Uuid::try_parse(value).ok(),
        _ => None,
    }
}

/// 그룹 요청이 바꾸는 것
#[derive(Default)]
struct GroupChange {
    display_name: Option<String>,
    external_id: Option<Option<String>>,
    members: Vec<Members>,
}

impl GroupChange {
    fn set(&mut self, name: &str, value: &Value) -> Result<(), ScimError> {
        match name {
            "displayname" => {
                let name = text("displayName", value)?;
                self.display_name =
                    Some(name.ok_or_else(|| ScimError::value("displayName must not be empty"))?);
            }
            "externalid" => self.external_id = Some(text("externalId", value)?),
            "members" => self.members.push(Members::Set(member_ids(value)?)),
            _ => {}
        }
        Ok(())
    }

    fn from_patch(ops: &[Op]) -> Result<Self, ScimError> {
        let mut change = Self::default();
        for op in ops {
            match (op.kind, op.path.as_deref()) {
                (OpKind::Add, Some("members")) => {
                    change.members.push(Members::Add(member_ids(&op.value)?));
                }
                (OpKind::Remove, Some("members")) => change.members.push(if op.value.is_null() {
                    Members::Set(Vec::new())
                } else {
                    Members::Remove(member_ids(&op.value)?)
                }),
                (OpKind::Remove, Some(path)) if path.starts_with("members[") => {
                    let id = selected_member(path).ok_or_else(|| {
                        ScimError::new(
                            StatusCode::BAD_REQUEST,
                            Some("invalidPath"),
                            "members can be selected only with: members[value eq \"<id>\"]",
                        )
                    })?;
                    change.members.push(Members::Remove(vec![id]));
                }
                (OpKind::Remove, Some("displayname")) => {
                    return Err(ScimError::value("displayName must not be empty"));
                }
                (OpKind::Remove, Some("externalid")) => change.external_id = Some(None),
                (OpKind::Remove, _) => {}
                (_, Some(path)) => change.set(path, &op.value)?,
                (kind, None) => {
                    for (key, value) in op.value.as_object().into_iter().flatten() {
                        let key = strip_schema(key);
                        if kind == OpKind::Add && key == "members" {
                            change.members.push(Members::Add(member_ids(value)?));
                        } else {
                            change.set(&key, value)?;
                        }
                    }
                }
            }
        }
        Ok(change)
    }

    fn from_body(map: &Map<String, Value>) -> Result<Self, ScimError> {
        let mut change = Self::default();
        for (key, value) in map {
            change.set(&strip_schema(key), value)?;
        }
        Ok(change)
    }
}

/// 목록의 쿼리
#[derive(Deserialize)]
pub(crate) struct ListQuery {
    filter: Option<String>,
    #[serde(rename = "startIndex")]
    start_index: Option<i64>,
    count: Option<i64>,
    #[serde(rename = "excludedAttributes")]
    excluded_attributes: Option<String>,
}

impl ListQuery {
    fn conditions(&self) -> Result<Vec<(String, String)>, ScimError> {
        self.filter.as_deref().map_or(Ok(Vec::new()), conditions)
    }

    fn without_members(&self) -> bool {
        self.excluded_attributes
            .as_deref()
            .is_some_and(|a| a.split(',').any(|a| strip_schema(a) == "members"))
    }
}

/// `속성 eq 값`을 `and`로 이은 필터 → (소문자 속성, 값)
fn conditions(filter: &str) -> Result<Vec<(String, String)>, ScimError> {
    fn next(rest: &str) -> Option<((String, String), &str)> {
        let (name, rest) = rest.split_once(' ')?;
        let (op, rest) = rest.trim_start().split_once(' ')?;
        if !op.eq_ignore_ascii_case("eq") {
            return None;
        }
        let rest = rest.trim_start();
        let (value, end) = if rest.starts_with('"') {
            let mut values = serde_json::Deserializer::from_str(rest).into_iter::<String>();
            (values.next()?.ok()?, values.byte_offset())
        } else {
            // 따옴표 없는 값은 참·거짓뿐이다(Entra ID는 `True`로도 보낸다).
            let word = rest.split(' ').next()?;
            let value = word.to_ascii_lowercase();
            if value != "true" && value != "false" {
                return None;
            }
            (value, word.len())
        };
        Some(((strip_schema(name), value), rest[end..].trim_start()))
    }
    let mut found = Vec::new();
    let mut rest = Some(filter.trim());
    while let Some(text) = rest {
        let Some((condition, after)) = next(text) else {
            return Err(ScimError::new(
                StatusCode::BAD_REQUEST,
                Some("invalidFilter"),
                "only filters like: userName eq \"alice\" and active eq true are supported",
            ));
        };
        found.push(condition);
        rest = match after.split_once(' ') {
            _ if after.is_empty() => None,
            Some((and, more)) if and.eq_ignore_ascii_case("and") => Some(more.trim_start()),
            // `or`나 남은 글: 다음 바퀴에서 거절된다.
            _ => Some(""),
        };
    }
    Ok(found)
}

/// 거른 것에서 한 쪽을 골라 답한다. `startIndex`는 1부터다.
fn page<T>(items: &[T], q: &ListQuery, show: impl Fn(&T) -> Value) -> Response {
    let start = usize::try_from(q.start_index.unwrap_or(1).max(1)).unwrap_or(usize::MAX);
    let count = q.count.map_or(DEFAULT_PAGE, |c| {
        usize::try_from(c.max(0)).unwrap_or(MAX_PAGE).min(MAX_PAGE)
    });
    let resources: Vec<Value> = items.iter().skip(start - 1).take(count).map(show).collect();
    scim_json(
        StatusCode::OK,
        json!({
            "schemas": [LIST_SCHEMA],
            "totalResults": items.len(),
            "startIndex": start,
            "itemsPerPage": resources.len(),
            "Resources": resources,
        }),
    )
}

// ── 답 ──

/// 응답의 `location`을 만드는 데 쓰는 이 요청의 주소
pub(crate) struct Base(String);

impl FromRequestParts<Arc<AppState>> for Base {
    type Rejection = ScimError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, ScimError> {
        let caller = parts
            .extensions
            .get::<ScimCaller>()
            .ok_or_else(|| ScimError::missing("realm"))?;
        let proto = parts.extensions.get::<ForwardedProto>().map(|p| p.0);
        let path = base_path(&caller.0.name);
        crate::oidc_login::own_uri(state, &parts.headers, proto, &path)
            .map(Self)
            .ok_or_else(|| crate::oidc_login::no_host().into())
    }
}

/// 영역의 SCIM 주소(노드 주소 뒤). IdP에 등록한다.
pub(crate) fn base_path(realm: &str) -> String {
    format!("/api/v1/scim/v2/{realm}")
}

/// 영역 안의 이름
fn user_name<'a>(user: &'a User, realm: &Realm) -> &'a str {
    user.name
        .strip_suffix(realm.name.as_str())
        .and_then(|n| n.strip_suffix('@'))
        .unwrap_or(&user.name)
}

fn show_user(user: &User, realm: &Realm, groups: &[ScimGroup], base: &Base) -> Value {
    let scim = user.spec.scim.as_ref().expect("a provisioned user");
    let mut out = json!({
        "schemas": [USER_SCHEMA],
        "id": user.id,
        "userName": user_name(user, realm),
        "active": scim.active,
        "groups": groups
            .iter()
            .filter(|g| scim.groups.contains(&g.id))
            .map(|g| json!({ "value": g.id, "display": g.spec.display_name }))
            .collect::<Vec<_>>(),
        "meta": { "resourceType": "User", "location": format!("{}/Users/{}", base.0, user.id) },
    });
    if let Some(v) = &scim.external_id {
        out["externalId"] = v.as_str().into();
    }
    if let Some(v) = &scim.display_name {
        out["displayName"] = v.as_str().into();
    }
    if let Some(v) = &scim.given_name {
        out["name"]["givenName"] = v.as_str().into();
    }
    if let Some(v) = &scim.family_name {
        out["name"]["familyName"] = v.as_str().into();
    }
    if let Some(v) = &scim.email {
        out["emails"] = json!([{ "value": v, "type": "work", "primary": true }]);
    }
    out
}

/// `users`가 None이면 멤버를 뺀다(`excludedAttributes=members`).
fn show_group(group: &ScimGroup, realm: &Realm, users: Option<&[User]>, base: &Base) -> Value {
    let mut out = json!({
        "schemas": [GROUP_SCHEMA],
        "id": group.id,
        "displayName": group.spec.display_name,
        "meta": { "resourceType": "Group", "location": format!("{}/Groups/{}", base.0, group.id) },
    });
    if let Some(v) = &group.spec.external_id {
        out["externalId"] = v.as_str().into();
    }
    if let Some(users) = users {
        out["members"] = users
            .iter()
            .filter(|u| in_group(u, group.id))
            .map(|u| json!({ "value": u.id, "display": user_name(u, realm), "type": "User" }))
            .collect();
    }
    out
}

fn in_group(user: &User, group: Uuid) -> bool {
    user.spec
        .scim
        .as_ref()
        .is_some_and(|s| s.groups.contains(&group))
}

fn created(location: &Value, body: &Value) -> Response {
    let mut response = scim_json(StatusCode::CREATED, body.clone());
    if let Some(location) = location.as_str().and_then(|l| l.parse().ok()) {
        response.headers_mut().insert(LOCATION, location);
    }
    response
}

// ── 사용자 ──

fn user_of(state: &AppState, realm: &Realm, id: &str) -> Result<User, ScimError> {
    let missing = || ScimError::missing("user");
    let id = Uuid::try_parse(id).map_err(|_| missing())?;
    state
        .cluster
        .get::<UserSpec>(id)?
        .filter(|u| u.spec.scim.is_some() && u.spec.realm.as_deref() == Some(&realm.name))
        .ok_or_else(missing)
}

pub(crate) async fn list_users(
    State(state): State<Arc<AppState>>,
    Extension(ScimCaller(realm)): Extension<ScimCaller>,
    base: Base,
    Query(q): Query<ListQuery>,
) -> Result<Response, ScimError> {
    let conditions = q.conditions()?;
    let mut users = users_of(&state.cluster, &realm.name)?;
    for (name, value) in &conditions {
        let scim = |u: &User| u.spec.scim.clone().expect("a provisioned user");
        let same = |v: Option<String>| v.is_some_and(|v| v.eq_ignore_ascii_case(value));
        match name.as_str() {
            "username" => users.retain(|u| user_name(u, &realm).eq_ignore_ascii_case(value.trim())),
            "id" => users.retain(|u| u.id.to_string().eq_ignore_ascii_case(value)),
            "externalid" => users.retain(|u| scim(u).external_id.as_ref() == Some(value)),
            "displayname" => users.retain(|u| same(scim(u).display_name)),
            "emails.value" | "emails[type eq \"work\"].value" => {
                users.retain(|u| same(scim(u).email));
            }
            "active" => users.retain(|u| scim(u).active.to_string() == value.to_ascii_lowercase()),
            other => return Err(unsupported_filter(other)),
        }
    }
    users.sort_by_key(|u| u.id);
    let groups = groups_of(&state.cluster, realm.id)?;
    Ok(page(&users, &q, |u| show_user(u, &realm, &groups, &base)))
}

fn unsupported_filter(name: &str) -> ScimError {
    ScimError::new(
        StatusCode::BAD_REQUEST,
        Some("invalidFilter"),
        format!("filtering by {name} is not supported"),
    )
}

pub(crate) async fn get_user(
    State(state): State<Arc<AppState>>,
    Extension(ScimCaller(realm)): Extension<ScimCaller>,
    base: Base,
    Path((_, id)): Path<(String, String)>,
) -> Result<Response, ScimError> {
    let user = user_of(&state, &realm, &id)?;
    let groups = groups_of(&state.cluster, realm.id)?;
    Ok(scim_json(
        StatusCode::OK,
        show_user(&user, &realm, &groups, &base),
    ))
}

/// 사용자를 넣는다. 로그인한 적이 있어 이미 있는 사용자는 이어받는다(id·권한·토큰이 남는다). 처음 로그인하기 전에도 권한을 줄 수 있다.
pub(crate) async fn create_user(
    State(state): State<Arc<AppState>>,
    Extension(ScimCaller(realm)): Extension<ScimCaller>,
    audit: AuditNote,
    base: Base,
    bytes: Bytes,
) -> Result<Response, ScimError> {
    let map = body(&bytes)?;
    let given = attribute(&map, "userName")
        .map(|v| text("userName", v))
        .transpose()?
        .flatten()
        .ok_or_else(|| ScimError::value("userName is required"))?;
    let name = external_name_oidc(&given, &realm.name)
        .map_err(|e| ScimError::value(format!("userName {given:?} cannot be used: {e}")))?;
    let mut scim = ScimUser {
        active: true,
        external_id: None,
        display_name: None,
        given_name: None,
        family_name: None,
        email: None,
        groups: Vec::new(),
    };
    for (key, value) in &map {
        set_user(&mut scim, &given, &strip_schema(key), value)?;
    }
    let taken = || ScimError::taken(format!("userName {given:?} is already provisioned"));
    if users_of(&state.cluster, &realm.name)?.len() >= MAX_USERS {
        return Err(ScimError::value(format!(
            "a realm can have at most {MAX_USERS} users"
        )));
    }
    let groups = groups_of(&state.cluster, realm.id)?;
    let (user, how) = match state.cluster.get_by_name::<UserSpec>(&name)? {
        Some(user) if user.spec.scim.is_some() => return Err(taken()),
        Some(user) => {
            let user = change_user::<ScimError>(&state.cluster, &realm, user.id, |spec| {
                if spec.scim.is_some() {
                    return Err(taken());
                }
                turn(spec, &scim);
                Ok(())
            })
            .await?
            .ok_or_else(|| ScimError::missing("user"))?;
            let tokens = state.cluster.list::<ApiTokenSpec>()?.1;
            let kept = tokens.iter().filter(|t| t.spec.user == user.id).count();
            (user, format!("adopted (API tokens: {kept})"))
        }
        None => {
            let mut spec = UserSpec {
                password_hash: String::new(),
                role: Role::None,
                session_epoch: 0,
                realm: Some(realm.name.clone()),
                subject: None,
                external_groups: Vec::new(),
                password: Default::default(),
                scim: Some(scim.clone()),
            };
            settle(&realm.spec, &GroupNames::new(&groups), &mut spec);
            let mut user: User = Resource::new(name, spec);
            user.revision = match state.cluster.create(&user).await {
                Err(ClusterError::Rejected(
                    Rejection::NameTaken { .. } | Rejection::AlreadyExists { .. },
                )) => return Err(taken()),
                other => other?,
            };
            (user, "created".to_string())
        }
    };
    audit.detail(format!("{how} {}{}", user.name, off_note(&user)));
    let shown = show_user(&user, &realm, &groups, &base);
    Ok(created(&shown["meta"]["location"], &shown))
}

fn off_note(user: &User) -> &'static str {
    if user.spec.active() { "" } else { " (off)" }
}

/// SCIM 칸을 바꾼다. 끄면 세션 세대를 올려 모든 노드의 세션을 끊는다(다시 켜도 옛 세션은 살아나지 않는다). API 토큰은 꺼진 동안
/// 막히고, 다시 켜면 그대로 쓴다.
fn turn(spec: &mut UserSpec, scim: &ScimUser) {
    let was = spec.active();
    spec.scim = Some(scim.clone());
    if was && !scim.active {
        spec.session_epoch += 1;
    }
}

/// 사용자 하나를 바꾸고 무엇이 바뀌었는지 감사에 적는다.
async fn write_user(
    state: &AppState,
    realm: &Realm,
    audit: &AuditNote,
    before: &User,
    change: impl Fn(&mut ScimUser) -> Result<(), ScimError>,
) -> Result<User, ScimError> {
    let after = change_user::<ScimError>(&state.cluster, realm, before.id, |spec| {
        let mut scim = spec
            .scim
            .clone()
            .ok_or_else(|| ScimError::missing("user"))?;
        let (was_active, person) = (scim.active, scim.external_id.clone());
        change(&mut scim)?;
        // 끈 사용자의 IdP id가 바뀌면 같은 이름을 다시 쓴 다른 사람이다. 앞사람의 API 토큰과 권한을 물려주지 않는다. id 없이 꺼진 채로
        // 두는 요청(PUT)에는 id를 남긴다: 지우면 다음 요청이 다른 id로 켤 수 있다.
        if !was_active && !scim.active && scim.external_id.is_none() {
            scim.external_id.clone_from(&person);
        }
        if !was_active && person.is_some() && scim.external_id != person {
            return Err(ScimError::taken(format!(
                "{} is a disabled account of another person (externalId differs): delete it first",
                before.name
            )));
        }
        turn(spec, &scim);
        Ok(())
    })
    .await?
    .ok_or_else(|| ScimError::missing("user"))?;
    let mut detail = after.name.clone();
    match (before.spec.active(), after.spec.active()) {
        (true, false) => detail.push_str(" turned off"),
        (false, true) => detail.push_str(" turned on"),
        _ => {}
    }
    if before.spec.role != after.spec.role {
        detail.push_str(&format!(
            " role {} -> {}",
            before.spec.role.as_str(),
            after.spec.role.as_str()
        ));
    }
    audit.detail(detail);
    if after.spec.session_epoch != before.spec.session_epoch
        && let Err(e) = state.end_user_sessions(after.id).await
    {
        // 세대가 올라 이미 쓸 수 없다. 지우기는 정리다.
        tracing::warn!(user = %after.name, error = %e.message, "old sessions not deleted");
    }
    Ok(after)
}

pub(crate) async fn put_user(
    State(state): State<Arc<AppState>>,
    Extension(ScimCaller(realm)): Extension<ScimCaller>,
    audit: AuditNote,
    base: Base,
    Path((_, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Result<Response, ScimError> {
    let map = body(&bytes)?;
    let before = user_of(&state, &realm, &id)?;
    let user = write_user(&state, &realm, &audit, &before, |scim| {
        // 통째로 바꾼다. `active`가 없으면 그대로 둔다: 끈 사용자를 빠뜨린 칸 때문에 켜지 않는다.
        *scim = ScimUser {
            active: scim.active,
            groups: std::mem::take(&mut scim.groups),
            external_id: None,
            display_name: None,
            given_name: None,
            family_name: None,
            email: None,
        };
        for (key, value) in &map {
            set_user(scim, user_name(&before, &realm), &strip_schema(key), value)?;
        }
        Ok(())
    })
    .await?;
    let groups = groups_of(&state.cluster, realm.id)?;
    Ok(scim_json(
        StatusCode::OK,
        show_user(&user, &realm, &groups, &base),
    ))
}

pub(crate) async fn patch_user_route(
    State(state): State<Arc<AppState>>,
    Extension(ScimCaller(realm)): Extension<ScimCaller>,
    audit: AuditNote,
    base: Base,
    Path((_, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Result<Response, ScimError> {
    let ops = operations(&bytes)?;
    let before = user_of(&state, &realm, &id)?;
    let user = write_user(&state, &realm, &audit, &before, |scim| {
        patch_user(scim, user_name(&before, &realm), &ops)
    })
    .await?;
    let groups = groups_of(&state.cluster, realm.id)?;
    Ok(scim_json(
        StatusCode::OK,
        show_user(&user, &realm, &groups, &base),
    ))
}

/// 관리자의 사용자 삭제와 같은 길(토큰·2단계 인증·grant·화면 설정·세션까지)
pub(crate) async fn delete_user(
    State(state): State<Arc<AppState>>,
    Extension(ScimCaller(realm)): Extension<ScimCaller>,
    audit: AuditNote,
    Path((_, id)): Path<(String, String)>,
) -> Result<StatusCode, ScimError> {
    let user = user_of(&state, &realm, &id)?;
    audit.detail(user.name.clone());
    crate::users::remove_user(&state, &user).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ── 그룹 ──

fn group_of(state: &AppState, realm: &Realm, id: &str) -> Result<ScimGroup, ScimError> {
    let missing = || ScimError::missing("group");
    let id = Uuid::try_parse(id).map_err(|_| missing())?;
    state
        .cluster
        .get::<ScimGroupSpec>(id)?
        .filter(|g| g.spec.realm == realm.id)
        .ok_or_else(missing)
}

pub(crate) async fn list_groups(
    State(state): State<Arc<AppState>>,
    Extension(ScimCaller(realm)): Extension<ScimCaller>,
    base: Base,
    Query(q): Query<ListQuery>,
) -> Result<Response, ScimError> {
    let conditions = q.conditions()?;
    let mut groups = groups_of(&state.cluster, realm.id)?;
    let users = users_of(&state.cluster, &realm.name)?;
    for (name, value) in &conditions {
        match name.as_str() {
            "displayname" => groups.retain(|g| same_group(&g.spec.display_name, value)),
            "id" => groups.retain(|g| g.id.to_string().eq_ignore_ascii_case(value)),
            "externalid" => groups.retain(|g| g.spec.external_id.as_ref() == Some(value)),
            "members" | "members.value" => groups.retain(|g| {
                users
                    .iter()
                    .any(|u| in_group(u, g.id) && u.id.to_string().eq_ignore_ascii_case(value))
            }),
            other => return Err(unsupported_filter(other)),
        }
    }
    let users = (!q.without_members()).then_some(users.as_slice());
    Ok(page(&groups, &q, |g| show_group(g, &realm, users, &base)))
}

pub(crate) async fn get_group(
    State(state): State<Arc<AppState>>,
    Extension(ScimCaller(realm)): Extension<ScimCaller>,
    base: Base,
    Path((_, id)): Path<(String, String)>,
    Query(q): Query<ListQuery>,
) -> Result<Response, ScimError> {
    let group = group_of(&state, &realm, &id)?;
    let users = users_of(&state.cluster, &realm.name)?;
    let users = (!q.without_members()).then_some(users.as_slice());
    Ok(scim_json(
        StatusCode::OK,
        show_group(&group, &realm, users, &base),
    ))
}

/// 역할 매핑과 로컬 그룹이 부르는 이름(표시 이름·IdP id)은 영역 안에서 한 그룹만 쓴다: 매핑된 그룹과 이름이 같은 그룹을 만들어 그
/// 역할을 얻지 못하게 한다.
fn check_names(
    groups: &[ScimGroup],
    this: Option<Uuid>,
    spec: &ScimGroupSpec,
) -> Result<(), ScimError> {
    for alias in aliases(spec) {
        let taken = groups
            .iter()
            .filter(|g| Some(g.id) != this)
            .any(|g| aliases(&g.spec).any(|a| same_group(a, alias)));
        if taken {
            return Err(ScimError::taken(format!(
                "another group of this realm is already called {alias:?}"
            )));
        }
    }
    Ok(())
}

pub(crate) async fn create_group(
    State(state): State<Arc<AppState>>,
    Extension(ScimCaller(realm)): Extension<ScimCaller>,
    audit: AuditNote,
    base: Base,
    bytes: Bytes,
) -> Result<Response, ScimError> {
    let change = GroupChange::from_body(&body(&bytes)?)?;
    let spec = ScimGroupSpec {
        realm: realm.id,
        display_name: change
            .display_name
            .ok_or_else(|| ScimError::value("displayName is required"))?,
        external_id: change.external_id.flatten(),
    };
    let groups = groups_of(&state.cluster, realm.id)?;
    if groups.len() >= MAX_GROUPS {
        return Err(ScimError::value(format!(
            "a realm can have at most {MAX_GROUPS} groups"
        )));
    }
    check_names(&groups, None, &spec)?;
    // 멤버를 먼저 보아 나쁜 요청이 빈 그룹을 남기지 않게 한다.
    let members = resolve(&state, &realm, None, &change.members)?;
    let mut group: ScimGroup = Resource::new("", spec);
    group.name = group.id.to_string();
    group.revision = state.cluster.create(&group).await?;
    let note = write_members(&state, &realm, group.id, members).await?;
    audit.detail(format!("created {:?}{note}", group.spec.display_name));
    let users = users_of(&state.cluster, &realm.name)?;
    let shown = show_group(&group, &realm, Some(&users), &base);
    Ok(created(&shown["meta"]["location"], &shown))
}

/// 바꿀 멤버: (넣을 사용자, 뺄 사용자). 이 영역의 SCIM 사용자가 아닌 것을 넣으면 거절하고, 빼는 것은 없어도 된다.
fn resolve(
    state: &AppState,
    realm: &Realm,
    group: Option<Uuid>,
    changes: &[Members],
) -> Result<(Vec<Uuid>, Vec<Uuid>), ScimError> {
    if changes.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let users = users_of(&state.cluster, &realm.name)?;
    let known: HashSet<Uuid> = users.iter().map(|u| u.id).collect();
    let before: HashSet<Uuid> = users
        .iter()
        .filter(|u| group.is_some_and(|g| in_group(u, g)))
        .map(|u| u.id)
        .collect();
    let mut after = before.clone();
    for change in changes {
        match change {
            Members::Remove(ids) => after.retain(|id| !ids.contains(id)),
            Members::Add(ids) | Members::Set(ids) => {
                if let Some(id) = ids.iter().find(|id| !known.contains(id)) {
                    return Err(ScimError::value(format!(
                        "member {id} is not a provisioned user of this realm"
                    )));
                }
                if matches!(change, Members::Set(_)) {
                    after.clear();
                }
                after.extend(ids);
            }
        }
    }
    Ok((
        after.difference(&before).copied().collect(),
        before.difference(&after).copied().collect(),
    ))
}

/// 멤버를 사용자 기록에 쓴다. 중간에 실패하면 오류로 답해 IdP가 다시 보내게 한다(다시 해도 같다). 감사에 적을 글을 돌려준다.
async fn write_members(
    state: &AppState,
    realm: &Realm,
    group: Uuid,
    (add, remove): (Vec<Uuid>, Vec<Uuid>),
) -> Result<String, ScimError> {
    let note = |sign: char, ids: &[Uuid]| match ids.len() {
        0 => String::new(),
        n => format!(" {sign}{n} members"),
    };
    let text = format!("{}{}", note('+', &add), note('-', &remove));
    let changes = add
        .into_iter()
        .map(|id| (id, true))
        .chain(remove.into_iter().map(|id| (id, false)));
    let mut writes = futures_util::stream::iter(changes)
        .map(|(id, add)| async move {
            change_user::<ScimError>(&state.cluster, realm, id, |spec| {
                if let Some(scim) = &mut spec.scim {
                    scim.groups.retain(|g| *g != group);
                    if add {
                        if scim.groups.len() >= MAX_USER_GROUPS {
                            return Err(ScimError::value(format!(
                                "a user can be in at most {MAX_USER_GROUPS} groups"
                            )));
                        }
                        scim.groups.push(group);
                    }
                }
                Ok(())
            })
            .await
        })
        .buffer_unordered(PARALLEL);
    while let Some(result) = writes.next().await {
        result?;
    }
    Ok(text)
}

/// 이름·IdP id와 멤버를 바꾼다.
async fn write_group(
    state: &AppState,
    realm: &Realm,
    audit: &AuditNote,
    id: &str,
    change: GroupChange,
) -> Result<ScimGroup, ScimError> {
    let mut group = group_of(state, realm, id)?;
    let members = resolve(state, realm, Some(group.id), &change.members)?;
    let old = group.spec.display_name.clone();
    let mut spec = group.spec.clone();
    let named = change.display_name.is_some() || change.external_id.is_some();
    if let Some(name) = change.display_name {
        spec.display_name = name;
    }
    if let Some(id) = change.external_id {
        spec.external_id = id;
    }
    if spec != group.spec {
        check_names(&groups_of(&state.cluster, realm.id)?, Some(group.id), &spec)?;
        group.revision = state
            .cluster
            .update_spec(group.id, Some(group.revision), group.labels.clone(), &spec)
            .await?;
        group.spec = spec;
    }
    if named {
        // 같은 이름이어도 한다: 앞 요청이 여기서 끊겨 IdP가 다시 보낸 것일 수 있다.
        settle_all(&state.cluster, realm.id).await?;
    }
    let note = write_members(state, realm, group.id, members).await?;
    let renamed = if old == group.spec.display_name {
        String::new()
    } else {
        format!(" -> {:?}", group.spec.display_name)
    };
    audit.detail(format!("{old:?}{renamed}{note}"));
    Ok(group)
}

pub(crate) async fn put_group(
    State(state): State<Arc<AppState>>,
    Extension(ScimCaller(realm)): Extension<ScimCaller>,
    audit: AuditNote,
    base: Base,
    Path((_, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Result<Response, ScimError> {
    let change = GroupChange::from_body(&body(&bytes)?)?;
    let group = write_group(&state, &realm, &audit, &id, change).await?;
    let users = users_of(&state.cluster, &realm.name)?;
    Ok(scim_json(
        StatusCode::OK,
        show_group(&group, &realm, Some(&users), &base),
    ))
}

/// 멤버가 많은 그룹을 다시 보내지 않게 본문 없이 답한다(RFC 7644 §3.5.2).
pub(crate) async fn patch_group(
    State(state): State<Arc<AppState>>,
    Extension(ScimCaller(realm)): Extension<ScimCaller>,
    audit: AuditNote,
    Path((_, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Result<StatusCode, ScimError> {
    let change = GroupChange::from_patch(&operations(&bytes)?)?;
    write_group(&state, &realm, &audit, &id, change).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 멤버를 먼저 뺀다: 중간에 실패해 IdP가 다시 보내도 그룹이 남아 있어 끝까지 간다.
pub(crate) async fn delete_group(
    State(state): State<Arc<AppState>>,
    Extension(ScimCaller(realm)): Extension<ScimCaller>,
    audit: AuditNote,
    Path((_, id)): Path<(String, String)>,
) -> Result<StatusCode, ScimError> {
    let group = group_of(&state, &realm, &id)?;
    let members = resolve(&state, &realm, Some(group.id), &[Members::Set(Vec::new())])?;
    let note = write_members(&state, &realm, group.id, members).await?;
    audit.detail(format!("{:?}{note}", group.spec.display_name));
    match state.cluster.delete::<ScimGroupSpec>(group.id, None).await {
        Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => {}
        Err(e) => return Err(e.into()),
    }
    Ok(StatusCode::NO_CONTENT)
}

// ── 서버가 할 수 있는 것 ──

pub(crate) async fn service_provider_config(base: Base) -> Response {
    let no = json!({ "supported": false });
    scim_json(
        StatusCode::OK,
        json!({
            "schemas": [CONFIG_SCHEMA],
            "patch": { "supported": true },
            "bulk": { "supported": false, "maxOperations": 0, "maxPayloadSize": 0 },
            "filter": { "supported": true, "maxResults": MAX_PAGE },
            "changePassword": no,
            "sort": no,
            "etag": no,
            "authenticationSchemes": [{
                "type": "oauthbearertoken",
                "name": "Bearer token",
                "description": "The SCIM token of the realm",
                "primary": true,
            }],
            "meta": {
                "resourceType": "ServiceProviderConfig",
                "location": format!("{}/ServiceProviderConfig", base.0),
            },
        }),
    )
}

/// 다 담은 목록
fn all(resources: Vec<Value>) -> Response {
    scim_json(
        StatusCode::OK,
        json!({
            "schemas": [LIST_SCHEMA],
            "totalResults": resources.len(),
            "startIndex": 1,
            "itemsPerPage": resources.len(),
            "Resources": resources,
        }),
    )
}

pub(crate) async fn resource_types(base: Base) -> Response {
    let one = |name: &str, schema: &str| {
        json!({
            "schemas": [TYPE_SCHEMA],
            "id": name,
            "name": name,
            "endpoint": format!("/{name}s"),
            "schema": schema,
            "meta": {
                "resourceType": "ResourceType",
                "location": format!("{}/ResourceTypes/{name}", base.0),
            },
        })
    };
    all(vec![one("User", USER_SCHEMA), one("Group", GROUP_SCHEMA)])
}

pub(crate) async fn schemas(base: Base) -> Response {
    let field = |name: &str, kind: &str, mutability: &str, required: bool| {
        json!({
            "name": name,
            "type": kind,
            "multiValued": false,
            "required": required,
            "caseExact": name == "externalId",
            "mutability": mutability,
            "returned": "default",
            "uniqueness": if required { "server" } else { "none" },
        })
    };
    let many = |name: &str, mutability: &str, sub: Vec<Value>| {
        json!({
            "name": name,
            "type": "complex",
            "multiValued": true,
            "required": false,
            "mutability": mutability,
            "returned": "default",
            "subAttributes": sub,
        })
    };
    let text = |name: &str| field(name, "string", "readWrite", false);
    let read = |name: &str| field(name, "string", "readOnly", false);
    let one = |id: &str, name: &str, attributes: Value| {
        json!({
            "schemas": [SCHEMA_SCHEMA],
            "id": id,
            "name": name,
            "attributes": attributes,
            "meta": { "resourceType": "Schema", "location": format!("{}/Schemas/{id}", base.0) },
        })
    };
    let mut name = many(
        "name",
        "readWrite",
        vec![text("givenName"), text("familyName")],
    );
    name["multiValued"] = false.into();
    all(vec![
        one(
            USER_SCHEMA,
            "User",
            json!([
                field("userName", "string", "immutable", true),
                field("active", "boolean", "readWrite", false),
                text("externalId"),
                text("displayName"),
                name,
                many(
                    "emails",
                    "readWrite",
                    vec![
                        text("value"),
                        text("type"),
                        field("primary", "boolean", "readWrite", false)
                    ]
                ),
                many("groups", "readOnly", vec![read("value"), read("display")]),
            ]),
        ),
        one(
            GROUP_SCHEMA,
            "Group",
            json!([
                field("displayName", "string", "readWrite", true),
                text("externalId"),
                many(
                    "members",
                    "readWrite",
                    vec![
                        field("value", "string", "immutable", false),
                        read("display")
                    ]
                ),
            ]),
        ),
    ])
}

/// 두지 않는 경로와 메서드(`/Bulk`, `/Me`, `.search`)
pub(crate) async fn unsupported() -> ScimError {
    ScimError::new(
        StatusCode::NOT_IMPLEMENTED,
        None,
        "this SCIM endpoint is not supported",
    )
}

#[cfg(test)]
#[path = "scim_tests.rs"]
mod tests;
