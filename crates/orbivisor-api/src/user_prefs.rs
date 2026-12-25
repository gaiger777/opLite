//! 사용자별 화면 설정(계획 161): `GET`·`PATCH /auth/preferences`. 늘 요청한 본인의 것이고 남의 것을 읽거나 쓰는 길은 없다(관리자도).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::auth::UserSpec;
use orbivisor_types::node::USER_PREFS;
use orbivisor_types::resource::Resource;
use orbivisor_types::user_prefs::{UserPrefs, UserPrefsError, UserPrefsSpec};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::Principal;
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::state::AppState;

/// 다른 쓰기와 엇갈린 CAS를 다시 해 보는 횟수
const CAS_RETRIES: usize = 5;
/// 사용자마다 1분에 받는 쓰기. 쓰기마다 설정 전체(64 KiB까지)가 Raft로 모든 노드에 간다. 웹은 1초쯤 모아서 보내고, 넘은 것은
/// 다음에 다시 보낸다.
const WRITES_PER_MINUTE: usize = 60;

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct Preferences {
    /// 주인. 다른 탭이 그새 다른 사용자로 로그인했는지 웹이 본다(탭은 쿠키를 함께 쓴다).
    pub user: Uuid,
    /// 이름 → 값. 값은 웹 화면이 정한 글자 그대로다.
    pub values: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PreferencesPatch {
    /// 이 변경의 주인. 요청한 사용자가 아니면 409 `user_changed`(다른 탭이 다른 사용자로 로그인했다).
    pub user: Uuid,
    /// 바꿀 이름 → 값(`null`이면 지운다). 적지 않은 이름은 그대로다.
    pub values: BTreeMap<String, Option<String>>,
}

/// 화면 설정은 사람의 것이다. API 토큰(범위가 좁을 수 있다)은 주인의 화면을 읽거나 바꾸지 못한다.
fn session_only(principal: &Principal) -> Result<(), ApiError> {
    if principal.token.is_some() {
        return Err(ApiError::forbidden());
    }
    Ok(())
}

fn load(cluster: &Cluster, user: Uuid) -> Result<Option<UserPrefs>, ClusterError> {
    cluster.get_by_name::<UserPrefsSpec>(&user.to_string())
}

/// 내 화면 설정(테마·언어·대시보드 배치·표의 칸 등). 웹 세션만 쓴다(API 토큰은 403).
#[utoipa::path(get, path = "/auth/preferences", tag = "auth",
    responses((status = 200, body = Preferences), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_preferences(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<Preferences>, ApiError> {
    session_only(&principal)?;
    let values = load(&state.cluster, principal.user)?
        .map(|p| p.spec.values)
        .unwrap_or_default();
    Ok(Json(Preferences {
        user: principal.user,
        values,
    }))
}

/// 내 화면 설정 가운데 적은 이름만 바꾼다. 값 하나 16 KiB, 모두 64 KiB까지다(넘으면 400 `preferences_too_large`).
/// `user`가 요청한 사용자가 아니면 409 `user_changed`, 사용자마다 1분에 60번을 넘으면 429.
#[utoipa::path(patch, path = "/auth/preferences", tag = "auth",
    request_body = PreferencesPatch,
    responses((status = 200, body = Preferences), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn update_preferences(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Json(req): Json<PreferencesPatch>,
) -> Result<Json<Preferences>, ApiError> {
    session_only(&principal)?;
    let user = principal.user;
    if req.user != user {
        return Err(ApiError::conflict(
            "user_changed",
            "these preferences belong to another user; this browser is now signed in as someone else",
        ));
    }
    require_feature(&state.cluster, USER_PREFS)?;
    state
        .pref_writes
        .check_in(user, WRITES_PER_MINUTE, Duration::from_secs(60), || {
            format!("at most {WRITES_PER_MINUTE} preference changes a minute; try again later")
        })?;
    for _ in 0..CAS_RETRIES {
        let current = load(&state.cluster, user)?;
        let mut spec = current.as_ref().map_or_else(
            || UserPrefsSpec {
                user,
                values: BTreeMap::new(),
            },
            |p| p.spec.clone(),
        );
        spec.apply(&req.values).map_err(|e| {
            let code = match e {
                UserPrefsError::BadName => "bad_request",
                UserPrefsError::ValueTooLong | UserPrefsError::TooLarge => "preferences_too_large",
            };
            ApiError::new(axum::http::StatusCode::BAD_REQUEST, code, e.to_string())
        })?;
        let written = match &current {
            // 바뀐 것이 없으면 Raft에 쓰지 않는다.
            Some(p) if p.spec == spec => Ok(p.revision),
            None if spec.values.is_empty() => Ok(0),
            Some(p) => {
                state
                    .cluster
                    .update_spec(p.id, Some(p.revision), p.labels.clone(), &spec)
                    .await
            }
            None => {
                let new: UserPrefs = Resource::new(user.to_string(), spec.clone());
                state.cluster.create(&new).await
            }
        };
        match written {
            Ok(_) => {
                return Ok(Json(Preferences {
                    user,
                    values: spec.values,
                }));
            }
            Err(ClusterError::Rejected(
                Rejection::RevisionMismatch { .. }
                | Rejection::NameTaken { .. }
                | Rejection::NotFound { .. },
            )) => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(ApiError::conflict(
        "busy",
        "the preferences changed concurrently; try again",
    ))
}

/// 주인이 없는 설정을 지운다(사용자를 지울 때 놓쳤거나, 지우는 것과 엇갈린 쓰기). 리더의 정리 작업이 부른다.
pub(crate) async fn drop_ownerless(cluster: &Cluster) -> Result<(), ClusterError> {
    let (_, all) = cluster.list::<UserPrefsSpec>()?;
    for prefs in all {
        if cluster.get::<UserSpec>(prefs.spec.user)?.is_none() {
            delete_of(cluster, prefs.spec.user).await?;
        }
    }
    Ok(())
}

/// 지운 사용자의 설정을 지운다.
pub(crate) async fn delete_of(cluster: &Cluster, user: Uuid) -> Result<(), ClusterError> {
    let Some(prefs) = load(cluster, user)? else {
        return Ok(());
    };
    match cluster.delete::<UserPrefsSpec>(prefs.id, None).await {
        Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => Ok(()),
        Err(e) => Err(e),
    }
}
