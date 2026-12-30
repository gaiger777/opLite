//! 영역의 SCIM 설정(계획 193 설계 §6): 토큰 만들기·지우기와 상태. 첫 토큰을 만들면 SCIM이 켜지고 마지막을 지우면 꺼진다.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::auth::{Role, User, UserSpec};
use orbivisor_types::node::SAML_SCIM;
use orbivisor_types::realm::{
    MAX_SCIM_TOKENS, Realm, RealmBackend, RealmSpec, ScimAccess, ScimToken,
};
use orbivisor_types::resource::ResourceSpec;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Action, Principal, random_hex, sha256_hex, unix_now};
use crate::error::{ApiError, Json};
use crate::resources::lookup;
use crate::scim_sync::{aliases, groups_of};
use crate::state::AppState;

/// 기본 기한(일). API 토큰 정책의 최대가 더 짧으면 그것이다.
const DEFAULT_DAYS: u32 = 365;
/// 프로비저닝되지 않은 사용자의 이름을 보이는 최대 수
const MAX_NAMES: usize = 100;

#[derive(Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateScimTokenRequest {
    /// 만료 시각(유닉스 초). 없으면 365일(API 토큰 정책의 최대가 더 짧으면 그것). 정책의 최대보다 길면 400
    /// `token_expiry_too_long`
    #[serde(default)]
    #[schema(nullable = false)]
    pub expires_at: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ScimTokenView {
    pub id: Uuid,
    /// 만든 때(유닉스 초)
    pub created_at: u64,
    /// 만료 시각(유닉스 초)
    pub expires_at: u64,
}

impl From<&ScimToken> for ScimTokenView {
    fn from(t: &ScimToken) -> Self {
        Self {
            id: t.id,
            created_at: t.created_at,
            expires_at: t.expires_at,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct CreatedScimToken {
    pub token: ScimTokenView,
    /// IdP에 넣을 토큰. 다시 볼 수 없다.
    pub secret: String,
}

/// 영역의 프로비저닝 상태
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ScimView {
    /// 토큰이 하나는 있다. 꺼져 있으면 로그인할 때 받은 그룹으로 역할을 정한다.
    pub enabled: bool,
    /// IdP에 넣을 SCIM 주소의 경로(노드 주소 뒤에 붙인다)
    pub path: String,
    pub tokens: Vec<ScimTokenView>,
    /// 마지막 요청의 때(유닉스 초, 10분쯤 늦을 수 있다). 아직 없으면 null
    #[schema(required = true)]
    pub last_request_at: Option<u64>,
    /// IdP가 넣은 사용자 수(끈 사용자 포함)
    pub users: usize,
    /// 그 가운데 IdP가 끈 사용자 수
    pub disabled_users: usize,
    /// 전에 로그인했지만 IdP가 넣지 않은 사용자 수. SCIM이 켜져 있으면 새로 로그인하지 못한다.
    pub unprovisioned_users: usize,
    /// 그 이름들(100개까지)
    pub unprovisioned: Vec<String>,
    pub groups: Vec<ScimGroupView>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ScimGroupView {
    pub id: Uuid,
    pub display_name: String,
    /// IdP가 붙인 id. 역할 매핑과 로컬 그룹은 이름 대신 이것으로도 이 그룹을 가리킬 수 있다.
    #[schema(required = true)]
    pub external_id: Option<String>,
    pub members: usize,
    /// 역할 매핑이 이 그룹에 주는 역할. 매핑이 없으면 null
    #[schema(required = true)]
    pub role: Option<Role>,
}

/// 영역의 SCIM 토큰, 마지막 요청, 프로비저닝한 사용자와 그룹
#[utoipa::path(get, path = "/realms/{key}/scim", tag = "auth",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = ScimView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_scim(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<ScimView>, ApiError> {
    state.authorize(&principal, Action::Read, RealmSpec::KIND)?;
    let realm = lookup::<RealmSpec>(&state.cluster, &key)?;
    let mut users = state.cluster.list::<UserSpec>()?.1;
    users.retain(|u| u.spec.realm.as_deref() == Some(&realm.name));
    let mut unprovisioned: Vec<String> = Vec::new();
    let mut provisioned = Vec::new();
    for user in users {
        match user.spec.scim {
            Some(scim) => provisioned.push(scim),
            None => unprovisioned.push(user.name),
        }
    }
    unprovisioned.sort();
    let groups = groups_of(&state.cluster, realm.id)?
        .into_iter()
        .map(|g| ScimGroupView {
            id: g.id,
            members: provisioned
                .iter()
                .filter(|s| s.groups.contains(&g.id))
                .count(),
            role: mapped_role(&realm.spec, aliases(&g.spec)),
            display_name: g.spec.display_name,
            external_id: g.spec.external_id,
        })
        .collect();
    let tokens = realm.spec.scim.iter().flat_map(|s| &s.tokens);
    Ok(Json(ScimView {
        enabled: realm.spec.scim.is_some(),
        path: crate::scim::base_path(&realm.name),
        tokens: tokens.map(ScimTokenView::from).collect(),
        last_request_at: realm.status.scim_last_request_at,
        users: provisioned.len(),
        disabled_users: provisioned.iter().filter(|s| !s.active).count(),
        unprovisioned_users: unprovisioned.len(),
        unprovisioned: unprovisioned.into_iter().take(MAX_NAMES).collect(),
        groups,
    }))
}

/// 매핑된 역할(기본 역할은 세지 않는다)
fn mapped_role<'a>(realm: &RealmSpec, names: impl Iterator<Item = &'a str>) -> Option<Role> {
    let mut roles = realm.roles.clone();
    roles.default = None;
    roles.role_for(&names.map(str::to_string).collect::<Vec<_>>())
}

/// SCIM 토큰을 만든다. 처음이면 SCIM이 켜진다: 그때부터 IdP가 넣은 사용자만 로그인하고 그룹과 역할은 SCIM이 정한다. 토큰은 둘까지라
/// 새것을 IdP에 넣은 뒤 옛것을 지워 끊지 않고 바꾼다(더 만들면 409 `too_many_scim_tokens`). IdP가 모두를 꺼도 들어올 수 있게 로컬
/// 관리자가 있어야 한다(409 `local_admin_required`).
#[utoipa::path(post, path = "/realms/{key}/scim-tokens", tag = "auth",
    params(("key" = String, Path, description = "id or name")),
    request_body = CreateScimTokenRequest,
    responses((status = 201, body = CreatedScimToken), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn create_scim_token(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    audit: AuditNote,
    Json(req): Json<CreateScimTokenRequest>,
) -> Result<(StatusCode, Json<CreatedScimToken>), ApiError> {
    state.authorize(&principal, Action::Write, RealmSpec::KIND)?;
    crate::cluster::require_feature(&state.cluster, SAML_SCIM)?;
    let realm = lookup::<RealmSpec>(&state.cluster, &key)?;
    if matches!(realm.spec.backend, RealmBackend::Ldap(_)) {
        return Err(ApiError::bad_request(
            "SCIM provisioning needs an OIDC or SAML realm",
        ));
    }
    require_local_admin(&state.cluster, None)?;
    let now = unix_now();
    let max_days = crate::settings::current(&state.cluster)?
        .spec
        .api_tokens()
        .max_days;
    let day = 86_400;
    let expires_at = match req.expires_at {
        None => now + u64::from(DEFAULT_DAYS.min(max_days)) * day,
        Some(at) if at <= now => {
            return Err(ApiError::bad_request("expires_at must be in the future"));
        }
        // API 토큰처럼 날짜로 고른 기한(그날 끝)을 받게 하루 여유를 둔다.
        Some(at) if at > now + (u64::from(max_days) + 1) * day => {
            return Err(ApiError::bad_request(format!(
                "tokens can last at most {max_days} days (cluster policy)"
            ))
            .with_code("token_expiry_too_long"));
        }
        Some(at) => at,
    };
    let secret = random_hex(32);
    let token = ScimToken {
        id: Uuid::now_v7(),
        secret_hash: sha256_hex(&secret),
        created_at: now,
        expires_at,
    };
    change_tokens(&state, realm.id, |tokens| {
        if tokens.len() >= MAX_SCIM_TOKENS {
            return Err(ApiError::conflict(
                "too_many_scim_tokens",
                "a realm can have at most 2 SCIM tokens; delete one first",
            ));
        }
        tokens.push(token.clone());
        Ok(())
    })
    .await?;
    audit.detail(format!("scim token {}", token.id));
    Ok((
        StatusCode::CREATED,
        Json(CreatedScimToken {
            token: (&token).into(),
            secret: format!(
                "{}{}_{}_{secret}",
                crate::scim::TOKEN_PREFIX,
                realm.id.simple(),
                token.id.simple()
            ),
        }),
    ))
}

/// SCIM 토큰을 지운다. 마지막이면 SCIM이 꺼진다: 사용자와 역할은 그대로 두고, 다음 로그인부터 그때 받은 그룹으로 역할을 정한다. IdP가
/// 끈 사용자는 꺼진 채로 남는다.
#[utoipa::path(delete, path = "/realms/{key}/scim-tokens/{id}", tag = "auth",
    params(("key" = String, Path, description = "id or name"), ("id" = Uuid, Path, description = "token id")),
    responses((status = 204, description = "Deleted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_scim_token(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path((key, id)): Path<(String, Uuid)>,
) -> Result<StatusCode, ApiError> {
    state.authorize(&principal, Action::Write, RealmSpec::KIND)?;
    let realm = lookup::<RealmSpec>(&state.cluster, &key)?;
    change_tokens(&state, realm.id, |tokens| {
        let before = tokens.len();
        tokens.retain(|t| t.id != id);
        if tokens.len() == before {
            return Err(ApiError::not_found("there is no such SCIM token"));
        }
        Ok(())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 이 사용자 말고 로컬 관리자가 있어야 한다: SCIM을 켠 영역의 계정은 IdP가 모두 끌 수 있다.
fn require_local_admin(cluster: &Cluster, except: Option<Uuid>) -> Result<(), ApiError> {
    let users = cluster.list::<UserSpec>()?.1;
    if users
        .iter()
        .any(|u| Some(u.id) != except && u.spec.realm.is_none() && u.spec.role == Role::Admin)
    {
        return Ok(());
    }
    Err(ApiError::conflict(
        "local_admin_required",
        "create another local administrator first: the identity provider can turn off every other account",
    ))
}

/// 관리자를 지우거나 역할을 내리기 전에: SCIM을 켠 영역이 있으면 마지막 로컬 관리자는 남아야 한다.
pub(crate) fn keep_local_admin(cluster: &Cluster, user: &User) -> Result<(), ApiError> {
    if user.spec.realm.is_some() || user.spec.role != Role::Admin {
        return Ok(());
    }
    let realms = cluster.list::<RealmSpec>()?.1;
    if realms.iter().all(|r| r.spec.scim.is_none()) {
        return Ok(());
    }
    require_local_admin(cluster, Some(user.id))
}

/// 토큰 목록을 읽고 고쳐 쓴다. 비면 SCIM을 끈다.
async fn change_tokens(
    state: &AppState,
    realm: Uuid,
    change: impl Fn(&mut Vec<ScimToken>) -> Result<(), ApiError>,
) -> Result<(), ApiError> {
    for _ in 0..10 {
        let realm: Realm = lookup::<RealmSpec>(&state.cluster, &realm.to_string())?;
        let mut spec = realm.spec.clone();
        let mut tokens = spec.scim.take().map(|s| s.tokens).unwrap_or_default();
        change(&mut tokens)?;
        spec.scim = (!tokens.is_empty()).then_some(ScimAccess { tokens });
        spec.validate()
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        match state
            .cluster
            .update_spec(realm.id, Some(realm.revision), realm.labels.clone(), &spec)
            .await
        {
            Ok(_) => return Ok(()),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Err(ApiError::conflict(
        "busy",
        "the realm kept changing while being updated; try again",
    ))
}
