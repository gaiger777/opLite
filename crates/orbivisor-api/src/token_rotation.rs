//! API 토큰 자동 교체(계획 122 §3): `POST /auth/tokens/self/rotate`와 재사용을 알아챈 계열 폐기. 교체는 요청에 쓴 토큰
//! 그 자체만 다룬다(경로·본문에 대상이 없다) — 남의 토큰을 바꾸거나 범위를 넓힐 길이 없다. 비밀은 응답에 한 번만 나가고
//! 로그·감사에는 이름·id만 적는다.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::auth::{ApiToken, ApiTokenSpec, TokenRotation, rotation_name};
use orbivisor_types::authz::MAX_USER_TOKENS;
use orbivisor_types::node::API_TOKEN_POLICY;
use orbivisor_types::resource::Resource;
use serde::Deserialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Principal, new_token, unix_now};
use crate::error::{ApiError, Json};
use crate::state::AppState;
use crate::users::CreatedToken;

/// 기한이 없던 교체 가능 토큰(옛 데이터)의 새 수명(일)
const FALLBACK_DAYS: u64 = orbivisor_types::settings::DEFAULT_TOKEN_DAYS as u64;

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RotateTokenRequest {
    /// 요청하는 클러스터의 ID(CA 지문 16진수 64자). 토큰이 다른 클러스터에 묶여 있으면 403 `token_cluster_mismatch` —
    /// 심층 방어이지 인증이 아니다(ID는 공개 값).
    pub cluster_id: String,
}

fn forbidden(code: &'static str, message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, code, message)
}

/// 요청에 쓴 교체 가능 토큰을 새 토큰으로 바꾼다(계획 122 §3.1). 새 토큰은 같은 주인·같은 범위(울타리 포함)·같은 계열이고,
/// 기한은 옛 토큰의 수명을 정책 최대와 계열 끝으로 자른 것이다. 옛 토큰은 10분 유예 동안 그대로 쓰이고, 그 뒤에 쓰거나
/// 그것으로 다시 교체하면 계열 전체가 폐기된다(401 `token_revoked`). 세션은 400 `token_required`, 보통 토큰은 403
/// `token_not_rotatable`, 다른 클러스터는 403 `token_cluster_mismatch`, 계열 최대 기간이 지났으면 403 `token_rotation_ended`
/// (사람이 다시 인증한다).
#[utoipa::path(post, path = "/auth/tokens/self/rotate", tag = "auth",
    request_body = RotateTokenRequest,
    responses((status = 201, body = CreatedToken), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn rotate_token(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<RotateTokenRequest>,
) -> Result<(StatusCode, Json<CreatedToken>), ApiError> {
    let Some(id) = principal.token else {
        return Err(
            ApiError::bad_request("rotate with the API token itself").with_code("token_required")
        );
    };
    crate::cluster::require_feature(&state.cluster, API_TOKEN_POLICY)?;
    let old = state
        .cluster
        .get::<ApiTokenSpec>(id)?
        .ok_or_else(ApiError::unauthorized)?;
    let Some(rotation) = old.spec.rotation.clone() else {
        return Err(forbidden(
            "token_not_rotatable",
            "this API token cannot rotate itself",
        ));
    };
    let now = unix_now();
    // 이미 교체된 토큰으로 다시 교체: 재사용이다(유예 안이라도 — 교체는 한 번뿐).
    if rotation.rotated_to.is_some() {
        revoke_family(&state, &old, now).await;
        return Err(revoked());
    }
    match &rotation.bound_cluster {
        Some(bound) if *bound != req.cluster_id => {
            audit.detail(format!(
                "token {} refused rotation for another cluster",
                old.name
            ));
            return Err(forbidden(
                "token_cluster_mismatch",
                "this API token belongs to another cluster",
            ));
        }
        _ => {}
    }
    if req.cluster_id.len() != 64
        || !req
            .cluster_id
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(ApiError::bad_request(
            "cluster_id must be 64 lowercase hexadecimal digits",
        ));
    }
    let policy = crate::settings::current(&state.cluster)?.spec.api_tokens();
    let ends = rotation.ends_at(policy.rotation_max_days);
    if ends.is_some_and(|end| now >= end) {
        return Err(forbidden(
            "token_rotation_ended",
            "the rotation chain of this API token reached its maximum age; sign in again and create a new token",
        ));
    }
    let issued = issued_at(&old);
    let lifetime = old
        .spec
        .expires_at
        .map_or(FALLBACK_DAYS * 86_400, |at| at.saturating_sub(issued))
        // 교체가 수명을 늘리지 않는다: 짧게 만든 토큰은 짧게 남는다(바닥 1분은 0초 토큰만 막는다).
        .clamp(60, u64::from(policy.max_days) * 86_400);
    let expires_at = ends.map_or(now + lifetime, |end| (now + lifetime).min(end));
    let mut token: ApiToken = Resource::new(
        rotation_name(&old.name, &chrono_stamp(now)),
        ApiTokenSpec {
            user: old.spec.user,
            secret_hash: String::new(),
            // 범위·울타리는 그대로 — 넓어질 수 없다.
            scope: old.spec.scope.clone(),
            expires_at: Some(expires_at),
            rotation: Some(TokenRotation {
                bound_cluster: Some(req.cluster_id.clone()),
                rotated_to: None,
                rotated_at: None,
                revoked_at: None,
                reused_at: None,
                ..rotation.clone()
            }),
        },
    );
    token.labels = old.labels.clone();
    let (hash, secret) = new_token(token.id);
    token.spec.secret_hash = hash;
    // 주인의 토큰 수 한도(만들기와 같음) — 교체된 토큰은 원래 기한까지 남으므로 교체를 되풀이해 저장소를 불리지 못하게.
    let owned = state
        .cluster
        .list::<ApiTokenSpec>()?
        .1
        .iter()
        .filter(|t| t.spec.user == old.spec.user)
        .count();
    if owned >= MAX_USER_TOKENS {
        return Err(ApiError::conflict(
            "too_many_tokens",
            format!("a user can have at most {MAX_USER_TOKENS} API tokens"),
        ));
    }
    // 같은 분에 두 번 교체했으면(드묾) 이름의 분을 하나씩 뒤로 민다.
    let mut tries = 1;
    token.revision = loop {
        match state.cluster.create(&token).await {
            Err(ClusterError::Rejected(Rejection::NameTaken { .. })) if tries < 5 => {
                token.name = rotation_name(&old.name, &chrono_stamp(now + 60 * tries));
                tries += 1;
            }
            r => break r?,
        }
    };
    let mut marked = old.spec.clone();
    marked.rotation = Some(TokenRotation {
        rotated_to: Some(token.id),
        rotated_at: Some(now),
        bound_cluster: Some(req.cluster_id),
        ..rotation.clone()
    });
    if let Err(e) = mark_rotated(&state, &old, &marked).await {
        // 두 토큰이 함께 살아 있지 않게 새 토큰을 지운다.
        let _ = state.cluster.delete::<ApiTokenSpec>(token.id, None).await;
        return Err(match e {
            ClusterError::Rejected(
                Rejection::RevisionMismatch { .. } | Rejection::NotFound { .. },
            ) => ApiError::conflict("busy", "the token changed while rotating; try again"),
            e => e.into(),
        });
    }
    // 그 사이 계열이 폐기됐으면(재사용 감지와 겨룸) 새 토큰도 살려 두지 않는다.
    if family_revoked(&state, rotation.family)? {
        let _ = state.cluster.delete::<ApiTokenSpec>(token.id, None).await;
        return Err(revoked());
    }
    audit.detail(format!(
        "token {} rotated to {} (family {})",
        old.name, token.name, rotation.family
    ));
    Ok((
        StatusCode::CREATED,
        Json(CreatedToken {
            token: token.into(),
            secret,
        }),
    ))
}

/// 옛 토큰에 교체 표시를 쓴다. 판 번호는 마지막 사용 시각(상태) 쓰기에도 오르므로, 판이 바뀌었으면 다시 읽어 spec이 그대로일
/// 때만 다시 쓴다(spec이 바뀌었으면 — 동시 교체·폐기 — 판 불일치를 그대로 돌려준다).
async fn mark_rotated(
    state: &AppState,
    old: &ApiToken,
    marked: &ApiTokenSpec,
) -> Result<(), ClusterError> {
    let mut revision = old.revision;
    for _ in 0..3 {
        match state
            .cluster
            .update_spec(old.id, Some(revision), old.labels.clone(), marked)
            .await
        {
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {
                match state.cluster.get::<ApiTokenSpec>(old.id)? {
                    Some(fresh) if fresh.spec == old.spec && fresh.labels == old.labels => {
                        revision = fresh.revision;
                    }
                    _ => break,
                }
            }
            r => return r.map(|_| ()),
        }
    }
    state
        .cluster
        .update_spec(old.id, Some(revision), old.labels.clone(), marked)
        .await
        .map(|_| ())
}

/// 토큰의 발급 시각(id UUIDv7의 시각, 유닉스 초)
pub(crate) fn issued_at(token: &ApiToken) -> u64 {
    token.id.get_timestamp().map_or(0, |t| t.to_unix().0)
}

/// `YYMMDDHHMM`(UTC)
fn chrono_stamp(now: u64) -> String {
    let days = now / 86_400;
    let secs = now % 86_400;
    let (y, m, d) = civil_from_days(days as i64);
    format!(
        "{:02}{:02}{:02}{:02}{:02}",
        y % 100,
        m,
        d,
        secs / 3600,
        (secs % 3600) / 60
    )
}

/// 1970-01-01부터 날 수 → (해, 달, 날)(Howard Hinnant의 civil_from_days)
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

pub(crate) fn revoked() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        "token_revoked",
        "this API token was revoked",
    )
}

/// 재사용을 알아챘다(계획 122 §3.4): `reused`와 같은 계열의 모든 토큰에 `revoked_at`, `reused`에 `reused_at`을 쓰고 감사에
/// 남긴다. 쓰지 못한 토큰은 다음 사용 때 다시 본다(경고 로그). 비밀은 적지 않는다.
pub(crate) async fn revoke_family(state: &AppState, reused: &ApiToken, now: u64) {
    let Some(family) = reused.spec.rotation.as_ref().map(|r| r.family) else {
        return;
    };
    let mut count = 0;
    // 도중에 교체가 새 토큰을 만들 수 있으니 바꿀 것이 없을 때까지 다시 훑는다(교체 쪽도 끝에 폐기를 확인한다).
    for _ in 0..3 {
        let changed = revoke_pass(state, reused, family, now).await;
        count += changed;
        if changed == 0 {
            break;
        }
    }
    tracing::warn!(token = %reused.name, %family, count, "a rotated API token was reused; its family was revoked");
    state.audit.record(crate::audit::system_entry(
        "api_token.reuse_detected",
        AuditTarget {
            kind: "tokens".into(),
            key: reused.name.clone(),
        },
        format!("rotated token reused; family {family} revoked ({count} token(s))"),
    ));
}

/// 계열 폐기 한 번 훑기 — 바꾼 토큰 수
async fn revoke_pass(state: &AppState, reused: &ApiToken, family: Uuid, now: u64) -> usize {
    let tokens = match state.cluster.list::<ApiTokenSpec>() {
        Ok((_, tokens)) => tokens,
        Err(e) => {
            tracing::warn!(error = %e, "cannot list API tokens to revoke a rotation family");
            return 0;
        }
    };
    let mut count = 0;
    for t in tokens
        .into_iter()
        .filter(|t| t.spec.rotation.as_ref().is_some_and(|r| r.family == family))
    {
        let mut spec = t.spec.clone();
        let r = spec.rotation.as_mut().expect("filtered");
        if r.revoked_at.is_none() {
            r.revoked_at = Some(now);
        }
        if t.id == reused.id && r.reused_at.is_none() {
            r.reused_at = Some(now);
        }
        if spec == t.spec {
            continue;
        }
        match state
            .cluster
            .update_spec(t.id, None, t.labels.clone(), &spec)
            .await
        {
            Ok(_) => count += 1,
            Err(e) => {
                tracing::warn!(token = %t.name, error = %e, "cannot revoke an API token of a reused rotation family")
            }
        }
    }
    count
}

/// 계열의 토큰 가운데 폐기된 것이 있는지
fn family_revoked(state: &AppState, family: Uuid) -> Result<bool, ApiError> {
    Ok(state.cluster.list::<ApiTokenSpec>()?.1.iter().any(|t| {
        t.spec
            .rotation
            .as_ref()
            .is_some_and(|r| r.family == family && r.revoked_at.is_some())
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_are_utc_minutes() {
        // 2026-12-17 10:30:59 UTC
        assert_eq!(chrono_stamp(1_797_503_459), "2612171030");
        assert_eq!(chrono_stamp(0), "7001010000");
        // 윤년의 2월 29일
        assert_eq!(chrono_stamp(951_782_400), "0002290000");
    }
}
