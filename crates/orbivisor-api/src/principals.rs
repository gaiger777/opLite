//! 위임자의 주체 찾기(계획 83-2 설계 §8 `GET /principals`): 사용자·그룹 목록은 루트 `cluster.admin`만 읽으므로, 어딘가에
//! `permission.modify`가 있는 위임자(팀 관리자)가 권한을 줄 사람을 **이름으로** 찾게 한다(UUID를 손으로 넣지 않게). 이름
//! 열거를 줄이려고 2자 이상만 받고 20개까지, 역할·영역 밖 정보·구성원 목록은 주지 않으며 찾을 때마다 감사에 남긴다.

use std::sync::Arc;

use axum::extract::State;
use orbivisor_types::auth::UserSpec;
use orbivisor_types::authz::{GroupSpec, Privilege};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::error::{ApiError, Json, Query};
use crate::state::AppState;

/// 한 번에 돌려주는 최대 수
pub const MAX_PRINCIPALS: usize = 20;
/// 찾는 글자의 최소 길이(문자 수)
pub const MIN_QUERY: usize = 2;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct PrincipalQuery {
    /// 이름에 든 글자(2자 이상, 대소문자 무시 — 앞부분이 맞는 것이 먼저)
    pub q: Option<String>,
    /// 최대 수(1~20, 기본 20)
    pub limit: Option<usize>,
}

/// 주체 종류
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PrincipalType {
    User,
    Group,
}

/// 찾은 주체 하나(grant의 `principal`에 쓴다)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PrincipalMatch {
    #[serde(rename = "type")]
    pub kind: PrincipalType,
    pub id: Uuid,
    pub name: String,
    /// 외부 사용자의 영역(LDAP·OIDC). 로컬 사용자는 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub realm: Option<String>,
    /// 그룹의 구성원 수(로컬 구성원)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub members: Option<usize>,
    /// 그룹에 연결된 외부 그룹이 있다(그 영역 사용자도 이 그룹이다).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[schema(default)]
    pub external: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PrincipalList {
    pub items: Vec<PrincipalMatch>,
}

/// 이름 `name`이 찾는 글자 `q`(소문자)에 맞는 정도: 앞부분 0, 부분 1, 아니면 None
fn rank(name: &str, q: &str) -> Option<u8> {
    let lower = name.to_lowercase();
    if lower.starts_with(q) {
        Some(0)
    } else if lower.contains(q) {
        Some(1)
    } else {
        None
    }
}

/// 권한을 줄 사용자·그룹을 이름으로 찾는다(그룹이 먼저, 앞부분이 맞는 것이 먼저, 그다음 이름순). 어딘가에
/// `permission.modify`가 있어야 하고(없으면 403), `q`는 2자 이상이어야 한다(400). 최대 20개, 역할·구성원 목록은 주지
/// 않는다. 찾을 때마다 감사에 남긴다.
#[utoipa::path(get, path = "/principals", tag = "permissions",
    params(PrincipalQuery),
    responses((status = 200, body = PrincipalList), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_principals(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Query(q): Query<PrincipalQuery>,
) -> Result<Json<PrincipalList>, ApiError> {
    state
        .authz
        .require_anywhere(&principal, Privilege::PermissionModify)?;
    let text = q.q.as_deref().map(str::trim).unwrap_or_default();
    if text.chars().count() < MIN_QUERY {
        return Err(ApiError::bad_request(format!(
            "q must be at least {MIN_QUERY} characters"
        )));
    }
    let limit = q.limit.unwrap_or(MAX_PRINCIPALS);
    if !(1..=MAX_PRINCIPALS).contains(&limit) {
        return Err(ApiError::bad_request(format!(
            "limit must be 1-{MAX_PRINCIPALS}"
        )));
    }
    let lower = text.to_lowercase();
    let mut found: Vec<(u8, u8, PrincipalMatch)> = Vec::new();
    for g in state.cluster.list::<GroupSpec>()?.1 {
        if let Some(r) = rank(&g.name, &lower) {
            found.push((
                0,
                r,
                PrincipalMatch {
                    kind: PrincipalType::Group,
                    id: g.id,
                    name: g.name,
                    realm: None,
                    members: Some(g.spec.members.len()),
                    external: !g.spec.external.is_empty(),
                },
            ));
        }
    }
    for u in state.cluster.list::<UserSpec>()?.1 {
        if let Some(r) = rank(&u.name, &lower) {
            found.push((
                1,
                r,
                PrincipalMatch {
                    kind: PrincipalType::User,
                    id: u.id,
                    name: u.name,
                    realm: u.spec.realm,
                    members: None,
                    external: false,
                },
            ));
        }
    }
    found.sort_by(|a, b| (a.0, a.1, &a.2.name).cmp(&(b.0, b.1, &b.2.name)));
    found.truncate(limit);
    audit.detail(format!("principal search {text:?}: {} found", found.len()));
    Ok(Json(PrincipalList {
        items: found.into_iter().map(|(_, _, m)| m).collect(),
    }))
}
