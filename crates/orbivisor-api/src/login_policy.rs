//! 로그인 정책(계획 127): 비밀번호 정책(길이·종류·재사용·사용 기간)과 계정 잠금, 비밀번호 바꾸기가 남은 세션이 쓸 수 있는
//! 경로, 로그인 경고문. 로컬 사용자만 — LDAP·OIDC 사용자는 그 IdP가 정한다.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{Method, StatusCode};
use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::auth::{Lockout, User, UserSpec, UserStatus};
use orbivisor_types::node::LOGIN_POLICY;
use orbivisor_types::resource::ResourceSpec;
use orbivisor_types::settings::{PasswordPolicy, PasswordProblem};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::auth::{Action, Principal, unix_now, verify_password};
use crate::error::{ApiError, Json};
use crate::resources::lookup;
use crate::state::AppState;
use crate::users::UserView;

/// 모든 노드가 `login-policy`를 안다(사용자 칸·잠금을 써도 된다). 읽지 못하면 거짓이다.
pub(crate) fn enabled(state: &AppState) -> bool {
    crate::cluster::missing_feature(&state.cluster, LOGIN_POLICY).is_ok_and(|m| m.is_empty())
}

/// 지금의 비밀번호 정책. 설정을 읽지 못하면 기본값이다.
pub(crate) fn policy(state: &AppState) -> PasswordPolicy {
    crate::settings::current(&state.cluster)
        .map(|s| s.spec.passwords())
        .unwrap_or_default()
}

fn weak(problem: PasswordProblem) -> ApiError {
    ApiError::bad_request(problem.to_string()).with_code("weak_password")
}

/// 새 비밀번호를 정책으로 본다: 길이·종류(400 `weak_password`), `user`가 있으면 지금 비밀번호와 이력의 재사용(400
/// `password_reused`). 이력 확인은 argon2 비교라 해시마다 시간이 든다(정책 최대 24개).
pub(crate) async fn check_new_password(
    policy: &PasswordPolicy,
    user: Option<&User>,
    password: &str,
) -> Result<(), ApiError> {
    policy.check_password(password).map_err(weak)?;
    let Some(user) = user else { return Ok(()) };
    let earlier = std::iter::once(&user.spec.password_hash)
        .chain(
            user.spec
                .password
                .history
                .iter()
                .take(policy.history as usize),
        )
        .filter(|h| !h.is_empty());
    for hash in earlier {
        if verify_password(password.to_owned(), hash.clone()).await {
            return Err(ApiError::bad_request(format!(
                "the password was used recently; choose one that is not among the last {} passwords",
                policy.history.max(1)
            ))
            .with_code("password_reused"));
        }
    }
    Ok(())
}

/// 비밀번호를 바꾼 사용자의 정책 상태: 바꾼 때를 지금으로, 앞 해시를 이력 앞에(정책 `history`개까지), 다음 로그인에
/// 바꾸기는 `must_change`. 모든 노드가 `login-policy`를 알 때만 채운다(옛 노드는 이 칸이 든 사용자를 풀지 못한다).
pub(crate) fn record_change(
    state: &AppState,
    spec: &mut UserSpec,
    old_hash: &str,
    must_change: bool,
) {
    if !enabled(state) {
        return;
    }
    let keep = policy(state).history as usize;
    let mut history = Vec::with_capacity(keep);
    if keep > 0 && !old_hash.is_empty() {
        history.push(old_hash.to_owned());
        history.extend(spec.password.history.iter().take(keep - 1).cloned());
    }
    spec.password.history = history;
    spec.password.changed_at = unix_now();
    spec.password.must_change = must_change;
}

/// 로컬 사용자가 비밀번호를 바꿔야 하나(관리자가 정했거나 사용 기간이 지났다). 외부 사용자는 늘 거짓이다.
pub(crate) fn change_required(user: &User, policy: &PasswordPolicy, now: u64) -> bool {
    user.spec.realm.is_none()
        && (user.spec.password.must_change || policy.expired(user.spec.password.changed_at, now))
}

/// 비밀번호를 바꿔야 하는 세션이 쓸 수 있는 요청: 나·로그아웃·정책 읽기·로그인 경고문, 자기 비밀번호 바꾸기(`PUT
/// /users/{나}`). `path`는 `/api/v1` 아래가 아닐 수도 있어 끝을 본다.
pub(crate) fn allowed_while_changing(method: &Method, path: &str, user: &User) -> bool {
    let path = path.strip_prefix("/api/v1").unwrap_or(path);
    match (method, path) {
        (&Method::GET, "/auth/whoami" | "/auth/password-policy" | "/auth/login-notice") => true,
        (&Method::POST, "/auth/logout") => true,
        (&Method::PUT, p) => p.strip_prefix("/users/").is_some_and(|key| {
            key == user.name || key == user.id.to_string() || key == user.id.simple().to_string()
        }),
        _ => false,
    }
}

pub(crate) fn change_required_error() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "password_change_required",
        "the password must be changed before anything else (PUT /users/{you} with password and current_password)",
    )
}

/// 로컬 사용자가 잠겨 있나
pub(crate) fn is_locked(user: &User, policy: &PasswordPolicy, now: u64) -> bool {
    policy.lockout_threshold != 0
        && user
            .status
            .lockout
            .is_some_and(|l| l.locked(now, policy.lockout_minutes))
}

/// 로컬 로그인이 틀렸다: 연속 실패를 늘리고 문턱에 닿으면 잠근다(감사 `user.locked`). 잠금이 저절로 풀린 뒤의 첫 실패는
/// 1부터 다시 센다. 응답 시간으로 사용자가 있는지 드러나지 않게 Raft 쓰기는 뒤에서 한다. 여러 노드·IP에서 한꺼번에 틀려도
/// 하나도 잃지 않게 revision을 보고 쓰고(어긋나면 다시 읽어 다시), 관리자가 푼 것을 옛 값으로 덮지 않는다.
pub(crate) fn record_failure(state: &AppState, user: &User) {
    let policy = policy(state);
    if policy.lockout_threshold == 0 || user.spec.realm.is_some() || !enabled(state) {
        return;
    }
    let cluster = state.cluster.clone();
    let audit = state.audit.clone();
    let id = user.id;
    let name = user.name.clone();
    tokio::spawn(async move {
        for _ in 0..8 {
            let current = match cluster.get::<UserSpec>(id) {
                Ok(Some(u)) => u,
                Ok(None) => return,
                Err(e) => {
                    tracing::warn!(user = %name, error = %e, "failed login not counted for the lockout");
                    return;
                }
            };
            let now = unix_now();
            let mut lockout = current.status.lockout.unwrap_or_default();
            if lockout.locked_at.is_some() && !lockout.locked(now, policy.lockout_minutes) {
                lockout = Lockout::default();
            }
            lockout.failures = lockout.failures.saturating_add(1);
            let locks = lockout.locked_at.is_none() && lockout.failures >= policy.lockout_threshold;
            if locks {
                lockout.locked_at = Some(now);
            }
            let status = UserStatus {
                lockout: Some(lockout),
                ..current.status.clone()
            };
            match cluster
                .update_status_checked::<UserSpec>(id, current.revision, &status)
                .await
            {
                Ok(_) => {
                    if locks {
                        tracing::warn!(user = %name, failures = lockout.failures, "account locked");
                        audit.record(crate::audit::system_entry(
                            "user.locked",
                            AuditTarget {
                                kind: "users".into(),
                                key: name.clone(),
                            },
                            format!("{} failed logins", lockout.failures),
                        ));
                    }
                    return;
                }
                Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
                Err(e) => {
                    tracing::warn!(user = %name, error = %e, "failed login not counted for the lockout");
                    return;
                }
            }
        }
        tracing::warn!(user = %name, "failed login not counted for the lockout: too many concurrent writes");
    });
}

/// 로컬 로그인이 맞았다: 실패 수를 지우고, 바꾼 때를 모르는 사용자(계획 127 전에 정한 비밀번호)는 지금부터 사용 기간을
/// 센다. 로그인이 Raft를 기다리지 않게(정족수가 없어도 로그인한다) 뒤에서 쓰고, 쓰지 못하면 다음 로그인에 다시 한다.
pub(crate) fn record_success(state: &AppState, user: &User) {
    if user.spec.realm.is_some() || !enabled(state) {
        return;
    }
    let start_age = user.spec.password.changed_at == 0 && !user.spec.password_hash.is_empty();
    if user.status.lockout.is_none() && !start_age {
        return;
    }
    let cluster = state.cluster.clone();
    let user = user.clone();
    tokio::spawn(async move {
        if user.status.lockout.is_some()
            && let Err(e) = update_status(&cluster, user.id, |s| s.lockout.take().is_some()).await
        {
            tracing::warn!(user = %user.name, error = %e, "failed login count not cleared");
        }
        // 같은 로그인의 로그인 때 쓰기(`record_login`)가 revision을 올릴 수 있으므로 어긋나면 다시 읽는다. 그사이 비밀번호가 바뀌었으면
        // 그 바꾸기가 바꾼 때를 적었다.
        if start_age {
            for _ in 0..8 {
                let current = match cluster.get::<UserSpec>(user.id) {
                    Ok(Some(u)) => u,
                    _ => return,
                };
                if current.spec.password.changed_at != 0
                    || current.spec.password_hash != user.spec.password_hash
                {
                    return;
                }
                let mut spec = current.spec.clone();
                spec.password.changed_at = unix_now();
                match cluster
                    .update_spec(
                        user.id,
                        Some(current.revision),
                        current.labels.clone(),
                        &spec,
                    )
                    .await
                {
                    Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    }
                    Err(e) => {
                        tracing::debug!(user = %user.name, error = %e, "password age not started");
                        return;
                    }
                    Ok(_) => return,
                }
            }
        }
    });
}

/// 사용자 상태를 읽어 `change`로 고쳐 revision을 보고 쓴다(어긋나면 다시 읽어 다시). 상태 칸 하나만 고치는 쓰기가 다른
/// 칸(잠금·로그인 때)을 옛 값으로 덮지 않게 한다. `change`가 거짓이면 쓰지 않고 `None`이다. 사용자가 없어도 `None`이다.
pub(crate) async fn update_status(
    cluster: &orbivisor_cluster::Cluster,
    id: uuid::Uuid,
    change: impl Fn(&mut UserStatus) -> bool,
) -> Result<Option<u64>, ClusterError> {
    for _ in 0..8 {
        let Some(current) = cluster.get::<UserSpec>(id)? else {
            return Ok(None);
        };
        let mut status = current.status.clone();
        if !change(&mut status) {
            return Ok(None);
        }
        match cluster
            .update_status_checked::<UserSpec>(id, current.revision, &status)
            .await
        {
            Ok(r) => return Ok(Some(r)),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            Err(e) => return Err(e),
        }
    }
    Err(ClusterError::Timeout)
}

/// 대화형 로그인(비밀번호·LDAP·OIDC, 2단계까지 마침)을 마쳤다: 앞 로그인 때를 `previous_login_at`으로 옮기고
/// `last_login_at`을 지금으로 적는다(홈 화면의 "마지막 접속 이후"). API 토큰 요청은 부르지 않는다. 로그인 바로 뒤의
/// whoami가 새 값을 보게 잠깐(2초) 기다리되, 정족수가 없거나 쓰지 못해도 로그인은 그대로다(기록만 남긴다 — 다음 로그인에 다시).
pub(crate) async fn record_login(state: &AppState, user: &User) {
    if !state.cluster.health().quorum {
        tracing::debug!(user = %user.name, "the cluster has no quorum; the login time is not recorded");
        return;
    }
    let cluster = state.cluster.clone();
    let id = user.id;
    let name = user.name.clone();
    let write = tokio::spawn(async move {
        let now = unix_now();
        let result = update_status(&cluster, id, |s| {
            s.previous_login_at = s.last_login_at;
            s.last_login_at = Some(now);
            true
        })
        .await;
        if let Err(e) = result {
            tracing::warn!(user = %name, error = %e, "the login time is not recorded");
        }
    });
    if tokio::time::timeout(std::time::Duration::from_secs(2), write)
        .await
        .is_err()
    {
        tracing::debug!(user = %user.name, "the login time is still being written");
    }
}

/// 잠긴 계정을 푼다(관리자). 잠기지 않았어도 실패 수를 지우고 200이다.
#[utoipa::path(post, path = "/users/{key}/unlock", tag = "auth",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = UserView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn unlock_user(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<UserView>, ApiError> {
    state.authorize(&principal, Action::Write, UserSpec::KIND)?;
    crate::cluster::require_feature(&state.cluster, LOGIN_POLICY)?;
    let user = lookup::<UserSpec>(&state.cluster, &key)?;
    if user.status.lockout.is_some() {
        state
            .cluster
            .update_status::<UserSpec>(
                user.id,
                &UserStatus {
                    lockout: None,
                    ..user.status.clone()
                },
            )
            .await?;
    }
    state.attempts.forget_user(&user.name);
    Ok(Json(crate::users::view(
        &state.cluster,
        lookup::<UserSpec>(&state.cluster, &user.id.to_string())?,
    )?))
}

/// 비밀번호 정책(로그인한 누구나 — 비밀번호 바꾸기 화면이 규칙을 보인다)
#[utoipa::path(get, path = "/auth/password-policy", tag = "auth",
    responses((status = 200, body = PasswordPolicy), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn password_policy(
    State(state): State<Arc<AppState>>,
    _principal: Principal,
) -> Result<Json<PasswordPolicy>, ApiError> {
    Ok(Json(
        crate::settings::current(&state.cluster)?.spec.passwords(),
    ))
}

/// 로그인 화면의 경고문. 없으면 `text`가 빈 값이다.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct LoginNoticeView {
    pub text: String,
    /// 로그인 전에 읽었다고 체크해야 한다(`LoginRequest.acknowledge_notice`)
    pub require_ack: bool,
}

/// 로그인 경고문. 로그인 전에 읽는다(로그인 화면에 보이는 글이라 비밀이 아니다).
#[utoipa::path(get, path = "/auth/login-notice", tag = "auth", security(()),
    responses((status = 200, body = LoginNoticeView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn login_notice(
    State(state): State<Arc<AppState>>,
) -> Result<Json<LoginNoticeView>, ApiError> {
    let notice = crate::settings::current(&state.cluster)?.spec.login_notice;
    Ok(Json(match notice {
        Some(n) => LoginNoticeView {
            text: n.text,
            require_ack: n.require_ack,
        },
        None => LoginNoticeView {
            text: String::new(),
            require_ack: false,
        },
    }))
}

/// 동의가 필요한 경고문이 있는데 동의하지 않았으면 400 `notice_not_acknowledged`
pub(crate) fn check_acknowledged(state: &AppState, acknowledged: bool) -> Result<(), ApiError> {
    let notice = crate::settings::current(&state.cluster)?.spec.login_notice;
    if notice.is_some_and(|n| n.require_ack) && !acknowledged {
        return Err(ApiError::bad_request(
            "acknowledge the login notice first (acknowledge_notice: true)",
        )
        .with_code("notice_not_acknowledged"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use orbivisor_types::auth::{PasswordState, Role};
    use orbivisor_types::resource::Resource;

    use super::*;

    fn user(name: &str) -> User {
        Resource::new(
            name,
            UserSpec {
                password_hash: String::new(),
                role: Role::Viewer,
                session_epoch: 0,
                realm: None,
                subject: None,
                external_groups: vec![],
                password: PasswordState::default(),
                scim: None,
            },
        )
    }

    #[test]
    fn only_self_service_paths_are_open_while_changing() {
        let u = user("alice");
        let ok = |m: Method, p: &str| allowed_while_changing(&m, p, &u);
        assert!(ok(Method::GET, "/api/v1/auth/whoami"));
        assert!(ok(Method::POST, "/api/v1/auth/logout"));
        assert!(ok(Method::GET, "/api/v1/auth/password-policy"));
        assert!(ok(Method::PUT, "/api/v1/users/alice"));
        assert!(ok(Method::PUT, &format!("/api/v1/users/{}", u.id)));
        assert!(!ok(Method::PUT, "/api/v1/users/bob"));
        assert!(!ok(Method::GET, "/api/v1/vms"));
        assert!(!ok(Method::POST, "/api/v1/auth/tokens/self/rotate"));
        assert!(!ok(Method::DELETE, "/api/v1/users/alice"));
    }

    #[test]
    fn change_is_required_by_flag_or_age_for_local_users_only() {
        let policy = PasswordPolicy::default();
        let mut u = user("alice");
        assert!(!change_required(&u, &policy, 1_000_000_000));
        u.spec.password.must_change = true;
        assert!(change_required(&u, &policy, 1_000_000_000));
        u.spec.password.must_change = false;
        u.spec.password.changed_at = 1_000;
        assert!(change_required(&u, &policy, 1_000 + 90 * 86_400));
        assert!(!change_required(&u, &policy, 1_000 + 90 * 86_400 - 1));
        u.spec.realm = Some("corp".into());
        assert!(!change_required(&u, &policy, 1_000 + 900 * 86_400));
    }

    #[test]
    fn lock_expires_unless_minutes_is_zero() {
        let mut policy = PasswordPolicy::default();
        let mut u = user("alice");
        u.status.lockout = Some(Lockout {
            failures: 5,
            locked_at: Some(100),
        });
        assert!(is_locked(&u, &policy, 100 + 30 * 60 - 1));
        assert!(!is_locked(&u, &policy, 100 + 30 * 60));
        policy.lockout_minutes = 0;
        assert!(is_locked(&u, &policy, 100 + 9_999_999));
        policy.lockout_threshold = 0;
        assert!(!is_locked(&u, &policy, 100));
    }

    #[tokio::test]
    async fn new_password_is_checked_for_strength_and_reuse() {
        let policy = PasswordPolicy::default();
        assert_eq!(
            check_new_password(&policy, None, "short1")
                .await
                .unwrap_err()
                .code,
            "weak_password"
        );
        assert_eq!(
            check_new_password(&policy, None, "onlyletters")
                .await
                .unwrap_err()
                .code,
            "weak_password"
        );
        check_new_password(&policy, None, "letters-and-1")
            .await
            .unwrap();
        let mut u = user("alice");
        u.spec.password_hash = crate::auth::hash_password("current-pass-1".into())
            .await
            .unwrap();
        u.spec.password.history = vec![
            crate::auth::hash_password("older-pass-1".into())
                .await
                .unwrap(),
        ];
        for reused in ["current-pass-1", "older-pass-1"] {
            assert_eq!(
                check_new_password(&policy, Some(&u), reused)
                    .await
                    .unwrap_err()
                    .code,
                "password_reused"
            );
        }
        check_new_password(&policy, Some(&u), "brand-new-pass-1")
            .await
            .unwrap();
    }
}
