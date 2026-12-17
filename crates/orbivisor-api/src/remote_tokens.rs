//! 원격 연결 토큰의 기한 읽기와 자동 교체(계획 122 §2·§3.2). 리더가 원격 상태 수집 반복([`crate::fleet_collector`])의 끝에
//! 부른다. 원격마다 10분에 한 번(실패하면 물러섬, 저장한 토큰이 바뀌면 곧바로) 원격의 `GET /auth/whoami`로 기한을 읽어
//! `RemoteStatus.token`에 적고, 때가 되면 `POST /auth/tokens/self/rotate`로 바꿔 새 토큰을 `RemoteSpec.token`에 Raft로 쓴다.
//! 모든 호출은 저장한 CA 하나만 믿는다. 토큰 값은 로그·감사·상태 어디에도 적지 않는다.

use std::collections::HashMap;
use std::time::Duration;

use axum::http::Method;
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::remote::{Remote, RemoteSpec, RemoteTokenState, token_id};
use serde::Deserialize;
use serde_json::json;
use tokio::time::Instant;
use uuid::Uuid;

use crate::auth::unix_now;
use crate::remote_client::{RemoteClient, RemoteError};
use crate::state::AppState;

/// 원격마다 기한을 다시 읽는 간격
const CHECK_EVERY: Duration = Duration::from_secs(600);
/// 실패한 뒤 물러섬 상한
const BACKOFF_MAX: Duration = Duration::from_secs(3600);
/// 교체할 수 없는 원격(옛 원격·보통 토큰)을 다시 보는 간격
const UNSUPPORTED_EVERY: Duration = Duration::from_secs(86_400);
/// 남은 기간이 이만큼이면 수명의 2/3 전이라도 교체한다(초)
pub(crate) const ROTATE_LEFT_SECS: u64 = 14 * 86_400;
/// 기한 읽기(whoami) 시간 제한. 교체 요청과 새 토큰 쓰기에는 두지 않는다 — 원격이 이미 바꾼 뒤 끊으면 새 토큰을 잃고, 옛
/// 토큰은 유예 뒤 재사용으로 보여 계열이 폐기된다(보안 검토 M4). 교체 요청은 원격 클라이언트의 연결·응답 제한이 묶는다.
const WORK_TIMEOUT: Duration = Duration::from_secs(20);
/// 교체한 새 토큰을 Raft에 쓰는 물러섬(초) — 합쳐 1분, 원격 유예(10분) 안
const WRITE_BACKOFF: [u64; 6] = [1, 2, 4, 8, 16, 32];

/// 원격마다 다음 확인 시각(리더 메모리 — 리더가 바뀌면 곧 다시 본다)
#[derive(Debug, Default)]
pub(crate) struct TokenKeeper {
    next: HashMap<Uuid, Slot>,
}

#[derive(Debug, Clone)]
struct Slot {
    /// 이 토큰(id)을 본 것이다 — 사람이 토큰을 바꾸면 곧 다시 본다.
    token: Option<Uuid>,
    at: Instant,
    failures: u32,
}

#[derive(Deserialize)]
struct WhoAmI {
    #[serde(default)]
    token: Option<WhoAmIToken>,
}

#[derive(Deserialize)]
struct WhoAmIToken {
    #[serde(default)]
    expires_at: Option<u64>,
    #[serde(default)]
    rotatable: bool,
    #[serde(default)]
    rotation_ends_at: Option<u64>,
    #[serde(default)]
    rotated: bool,
}

/// 토큰을 바꿀 시각(계획 122 §3.2): 수명의 2/3이 지났거나 남은 기간이 14일 이하가 되는 때 가운데 먼저. 다만 수명이 짧은
/// 토큰(28일 미만)은 14일 규칙 대신 수명의 절반에서 — 새 토큰이 곧바로 다시 교체되지 않게. 기한이 없으면 없음.
pub(crate) fn rotation_due_at(issued: u64, expires_at: Option<u64>) -> Option<u64> {
    let at = expires_at?;
    let life = at.saturating_sub(issued);
    let left = (life / 3).max(ROTATE_LEFT_SECS.min(life / 2));
    Some(at.saturating_sub(left))
}

/// 지금 바꿀 때인지
pub(crate) fn rotation_due(issued: u64, expires_at: Option<u64>, now: u64) -> bool {
    rotation_due_at(issued, expires_at).is_some_and(|at| now >= at)
}

/// UUIDv7 id의 시각(유닉스 초)
fn issued(id: Uuid) -> u64 {
    id.get_timestamp().map_or(0, |t| t.to_unix().0)
}

impl TokenKeeper {
    /// 원격 목록에 없는 칸을 버린다.
    fn retain(&mut self, remotes: &[Remote]) {
        self.next
            .retain(|id, _| remotes.iter().any(|r| r.id == *id));
    }

    fn due(&self, remote: &Remote, now: Instant) -> bool {
        match self.next.get(&remote.id) {
            None => true,
            Some(slot) => slot.token != token_id(&remote.spec.token) || now >= slot.at,
        }
    }

    fn schedule(
        &mut self,
        remote: &Remote,
        token: Option<Uuid>,
        outcome: &Outcome,
        due_in: Option<Duration>,
    ) {
        let failures = match outcome {
            Outcome::Failed => self.next.get(&remote.id).map_or(1, |s| s.failures + 1),
            _ => 0,
        };
        let wait = match outcome {
            // 교체할 때가 10분보다 가까우면 그때 깬다.
            Outcome::Ok => due_in.map_or(CHECK_EVERY, |d| d.min(CHECK_EVERY)),
            // 바꿨으면 곧 새 토큰의 기한을 읽는다.
            Outcome::Rotated => Duration::ZERO,
            Outcome::Unsupported => UNSUPPORTED_EVERY,
            Outcome::Failed => {
                (CHECK_EVERY / 2 * 2u32.saturating_pow(failures.min(4))).min(BACKOFF_MAX)
            }
        };
        self.next.insert(
            remote.id,
            Slot {
                token,
                at: Instant::now() + wait,
                failures,
            },
        );
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Ok,
    Rotated,
    Unsupported,
    Failed,
}

/// 리더의 한 차례: 때가 된 원격마다 기한을 읽고 필요하면 바꾼다(차례로 — 원격 수 64개, 대개 할 일이 없다).
pub(crate) async fn tick(state: &AppState, keeper: &mut TokenKeeper, remotes: &[Remote]) {
    keeper.retain(remotes);
    let now = Instant::now();
    let cluster_id = local_cluster_id(state);
    for remote in remotes {
        if !keeper.due(remote, now) {
            continue;
        }
        let token = token_id(&remote.spec.token);
        let mut due_in = None;
        let outcome = keep(state, remote, cluster_id.as_deref(), &mut due_in).await;
        keeper.schedule(remote, token, &outcome, due_in);
    }
}

/// 이 클러스터의 ID(CA 지문 16진수) — 교체 묶기
fn local_cluster_id(state: &AppState) -> Option<String> {
    let info = crate::cluster::cluster_info(state).ok()?;
    let fp = orbivisor_peer::pki::fingerprint(&info.spec.ca_cert_pem).ok()?;
    orbivisor_types::subscription::normalize_cluster_id(&fp)
}

/// 원격 하나: whoami → 상태 → (때가 되면) 교체 → spec. 아직 때가 아니면 `due_in`에 교체까지 남은 시간.
async fn keep(
    state: &AppState,
    remote: &Remote,
    cluster_id: Option<&str>,
    due_in: &mut Option<Duration>,
) -> Outcome {
    let client = match RemoteClient::new(&remote.spec.url, &remote.spec.ca_pem, &remote.spec.token)
    {
        Ok(c) => c,
        Err(_) => return Outcome::Failed,
    };
    let me: WhoAmI = match tokio::time::timeout(WORK_TIMEOUT, client.get_json("/auth/whoami")).await
    {
        Ok(Ok(me)) => me,
        // 토큰 거절·닿지 못함은 상태 수집의 `remote_unauthorized`·`unreachable`이 알린다.
        _ => return Outcome::Failed,
    };
    let prev = remote.status.token.clone().unwrap_or_default();
    let Some(t) = me.token else {
        // 계획 122 전 원격: 기한을 알려 주지 않는다.
        let next = RemoteTokenState {
            error: Some("the remote cluster does not report token expiry (upgrade it)".into()),
            ..prev
        };
        write_status(&state.cluster, remote, next).await;
        return Outcome::Unsupported;
    };
    let mut next = RemoteTokenState {
        expires_at: t.expires_at,
        rotatable: t.rotatable,
        rotation_ends_at: t.rotation_ends_at,
        rotated_at: prev.rotated_at,
        error: None,
    };
    let now = unix_now();
    let issued = token_id(&remote.spec.token).map_or(0, issued);
    if !rotation_due(issued, t.expires_at, now) {
        *due_in = rotation_due_at(issued, t.expires_at)
            .filter(|_| t.rotatable)
            .map(|at| Duration::from_secs(at.saturating_sub(now) + 1));
        write_status(&state.cluster, remote, next).await;
        return Outcome::Ok;
    }
    // 이미 교체된 토큰(새 토큰을 받고도 저장하지 못함)으로 다시 교체하면 원격이 재사용으로 보고 계열을 폐기한다 — 하지 않고
    // 사람에게 맡긴다(경보 `remote_token_expiring`이 `error`로 울린다).
    if t.rotated {
        next.error = Some(
            "this token was already rotated but the new token was not stored; get a new token (Edit)"
                .into(),
        );
        write_status(&state.cluster, remote, next).await;
        return Outcome::Unsupported;
    }
    if !t.rotatable {
        next.error =
            Some("the token cannot rotate itself; get a new token before it expires".into());
        write_status(&state.cluster, remote, next).await;
        return Outcome::Unsupported;
    }
    let Some(cluster_id) = cluster_id else {
        return Outcome::Failed;
    };
    let rotated = client
        .exchange(
            Method::POST,
            "/auth/tokens/self/rotate",
            Some(&json!({ "cluster_id": cluster_id })),
            None,
        )
        .await;
    let secret = match rotated {
        Ok(r) if r.status == 201 => r.body["secret"]
            .as_str()
            .filter(|s| token_id(s).is_some())
            .map(str::to_string),
        Ok(r) => {
            let (code, message) = r.error();
            let unsupported = matches!(r.status, 404 | 409 | 403);
            next.error = Some(format!(
                "the remote refused to rotate the token: {message} ({code})"
            ));
            audit(
                state,
                remote,
                "remote.token_rotation_failed",
                next.error.clone().unwrap_or_default(),
            );
            write_status(&state.cluster, remote, next).await;
            return if unsupported && code != "busy" {
                Outcome::Unsupported
            } else {
                Outcome::Failed
            };
        }
        Err(e) => {
            next.error = Some(format!("cannot rotate the token: {}", plain(&e)));
            write_status(&state.cluster, remote, next).await;
            return Outcome::Failed;
        }
    };
    let Some(secret) = secret else {
        next.error = Some("the remote did not return a new token".into());
        write_status(&state.cluster, remote, next).await;
        return Outcome::Failed;
    };
    let old_id = token_id(&remote.spec.token);
    let new_id = token_id(&secret);
    match store_token(&state.cluster, remote.id, &remote.spec.token, &secret).await {
        Ok(true) => {
            tracing::info!(remote = %remote.name, "rotated the remote API token");
            audit(
                state,
                remote,
                "remote.token_rotated",
                format!(
                    "token {} rotated to {}",
                    old_id.map(|i| i.to_string()).unwrap_or_default(),
                    new_id.map(|i| i.to_string()).unwrap_or_default()
                ),
            );
            // 새 상태는 다음 차례(곧)에 새 토큰으로 읽는다 — 교체 시각만 적어 둔다.
            next.rotated_at = Some(now);
            write_status(&state.cluster, remote, next).await;
            Outcome::Rotated
        }
        Ok(false) => {
            // 그 사이 사람이 토큰을 바꿨다 — 사람이 이긴다(새 토큰은 원격에서 기한에 사라진다).
            tracing::info!(remote = %remote.name, "the remote token changed while rotating; kept the new one");
            Outcome::Rotated
        }
        Err(e) => {
            tracing::error!(remote = %remote.name, error = %e, "rotated the remote token but cannot store the new one");
            next.error = Some(format!(
                "rotated the token on the remote but cannot store the new one: {e}"
            ));
            audit(
                state,
                remote,
                "remote.token_rotation_failed",
                next.error.clone().unwrap_or_default(),
            );
            write_status(&state.cluster, remote, next).await;
            Outcome::Failed
        }
    }
}

/// 원격이 준 말에 토큰이 섞이지 않게 오류 종류만
fn plain(e: &RemoteError) -> String {
    match e {
        RemoteError::Status(code, _) => format!("HTTP {code}"),
        e => e.to_string(),
    }
}

/// 새 토큰을 spec에 쓴다(revision 확인, 물러서며 다시). 저장된 토큰이 `old`가 아니게 됐으면 쓰지 않고 `false`.
async fn store_token(
    cluster: &Cluster,
    id: Uuid,
    old: &str,
    new: &str,
) -> Result<bool, ClusterError> {
    let mut last = None;
    for wait in std::iter::once(0).chain(WRITE_BACKOFF) {
        if wait > 0 {
            tokio::time::sleep(Duration::from_secs(wait)).await;
        }
        let remote = match cluster.get::<RemoteSpec>(id) {
            Ok(Some(r)) => r,
            Ok(None) => return Ok(false),
            Err(e) => {
                last = Some(e);
                continue;
            }
        };
        if remote.spec.token != old {
            return Ok(false);
        }
        let spec = RemoteSpec {
            token: new.to_string(),
            ..remote.spec.clone()
        };
        match cluster
            .update_spec(id, Some(remote.revision), remote.labels.clone(), &spec)
            .await
        {
            Ok(_) => return Ok(true),
            Err(ClusterError::Rejected(Rejection::NotFound { .. })) => return Ok(false),
            Err(e) => last = Some(e),
        }
    }
    Err(last.expect("tried at least once"))
}

/// `RemoteStatus.token`만 바꿔 쓴다. 지금 레코드를 다시 읽어 쓰고(revision 확인), 겹치면 한 번 더 한다.
async fn write_status(cluster: &Cluster, remote: &Remote, token: RemoteTokenState) {
    for _ in 0..2 {
        let Ok(Some(fresh)) = cluster.get::<RemoteSpec>(remote.id) else {
            return;
        };
        match write_status_once(cluster, &fresh, token.clone()).await {
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Ok(()) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => return,
            Err(e) => {
                tracing::warn!(remote = %remote.name, error = %e, "cannot record the remote token state");
                return;
            }
        }
    }
}

async fn write_status_once(
    cluster: &Cluster,
    remote: &Remote,
    token: RemoteTokenState,
) -> Result<(), ClusterError> {
    if remote.status.token.as_ref() == Some(&token) {
        return Ok(());
    }
    let mut status = remote.status.clone();
    status.token = Some(token);
    cluster
        .update_status_checked::<RemoteSpec>(remote.id, remote.revision, &status)
        .await
        .map(|_| ())
}

fn audit(state: &AppState, remote: &Remote, action: &str, detail: String) {
    state.audit.record(crate::audit::system_entry(
        action,
        AuditTarget {
            kind: "remotes".into(),
            key: remote.name.clone(),
        },
        detail,
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_is_due_at_two_thirds_or_fourteen_days_left() {
        let day = 86_400;
        // 90일 토큰: 60일째에
        assert!(!rotation_due(0, Some(90 * day), 59 * day));
        assert!(rotation_due(0, Some(90 * day), 60 * day));
        // 30일 토큰: 14일 남은 16일째에(2/3 = 20일보다 먼저)
        assert!(!rotation_due(0, Some(30 * day), 15 * day));
        assert!(rotation_due(0, Some(30 * day), 16 * day));
        // 10일 토큰: 절반에서 — 새 토큰이 곧바로 다시 교체되지 않는다.
        assert!(!rotation_due(0, Some(10 * day), 4 * day));
        assert!(rotation_due(0, Some(10 * day), 5 * day));
        assert!(!rotation_due(100, Some(100 + 3600), 100));
        // 기한 없음
        assert!(!rotation_due(0, None, 1_000 * day));
        assert_eq!(rotation_due_at(0, None), None);
    }
}
