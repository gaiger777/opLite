//! 백업 잠금(계획 78 설계 §3): 응답의 셈한 잠금(`status.lock`), 손 잠금 API `POST /backups/{key}/actions/lock`, 지우기
//! 강제(409 `backup_locked`), 대상 정책 바꾸기 검사(409 `lock_policy_decrease`), 상태를 새로 쓰는 Task가 손·자동 잠금을
//! 지우지 않게 이어 쓰기. 잠금의 셈은 `orbivisor_types::backup_lock`의 순수 함수다. 대상 정책(저장소 `immutability.days`·
//! 풀 `backup_lock_days`)의 잠금은 Raft에 쓰지 않고 읽을 때마다 센다 — 정책은 늘리기만 되므로 앞당겨지지 않는다.

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::backup::{Backup, BackupSpec, BackupStatus};
use orbivisor_types::backup_lock::{
    BackupLock, LockRequest, LockSource, check_policy_change, effective_lock, extend, manual_reason,
};
use orbivisor_types::backup_store::BackupStoreSpec;
use orbivisor_types::node::BACKUP_LOCKS;
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::StoragePoolSpec;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::ToSchema;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::backups::{mask_backup, now};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::resources::lookup;
use crate::state::AppState;

/// 응답의 백업 상태: 저장한 상태에 셈한 잠금을 더한 것(계획 78 §3.1). `lock`은 읽기 전용이고 Raft에는 쓰지 않는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct BackupStatusView {
    #[serde(flatten)]
    pub status: BackupStatus,
    /// 지금 실제 잠금(대상 정책과 손·자동 잠금 가운데 늦은 것). `ready`가 아니거나 잠금이 없으면 없다. 끝난 잠금도 보인다
    /// (`until`이 지났으면 지울 수 있다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub lock: Option<BackupLock>,
}

/// 응답의 백업
pub type BackupView = Resource<BackupSpec, BackupStatusView>;

/// 대상(저장소·풀)마다의 잠금 정책 날 수
#[derive(Debug, Default)]
pub(crate) struct Policies {
    stores: HashMap<String, u32>,
    pools: HashMap<String, u32>,
}

impl Policies {
    pub(crate) fn load(cluster: &Cluster) -> Result<Self, ClusterError> {
        let (_, stores) = cluster.list::<BackupStoreSpec>()?;
        let (_, pools) = cluster.list::<StoragePoolSpec>()?;
        Ok(Self {
            stores: stores
                .into_iter()
                .filter_map(|s| Some((s.name, s.spec.immutability?.days)))
                .collect(),
            pools: pools
                .into_iter()
                .filter_map(|p| Some((p.name, p.spec.backup_lock_days?)))
                .collect(),
        })
    }

    /// 백업이 든 대상의 정책 날 수(저장소 백업은 저장소, 풀 백업은 풀)
    pub(crate) fn of(&self, spec: &BackupSpec) -> Option<u32> {
        match &spec.store {
            Some(store) => self.stores.get(store).copied(),
            None => self.pools.get(&spec.pool).copied(),
        }
    }

    pub(crate) fn lock(&self, backup: &Backup) -> Option<BackupLock> {
        effective_lock(backup, self.of(&backup.spec))
    }

    /// 백업 `backup`의 응답
    pub(crate) fn view(&self, backup: Backup) -> BackupView {
        let lock = self.lock(&backup);
        Resource {
            id: backup.id,
            name: backup.name,
            revision: backup.revision,
            labels: backup.labels,
            spec: backup.spec,
            status: BackupStatusView {
                status: backup.status,
                lock,
            },
        }
    }
}

/// 유닉스 초의 RFC 3339(UTC)
pub(crate) fn rfc3339(t: u64) -> String {
    i64::try_from(t)
        .ok()
        .and_then(|t| time::OffsetDateTime::from_unix_timestamp(t).ok())
        .and_then(|t| {
            t.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_else(|| t.to_string())
}

/// 잠금의 까닭(사람이 읽는 말)
fn why(lock: &BackupLock, spec: &BackupSpec, days: Option<u32>) -> String {
    match (lock.source, &lock.reason) {
        (LockSource::Policy, _) => {
            let days = days.unwrap_or_default();
            match &spec.store {
                Some(store) => {
                    format!("backup store {store:?} keeps its backups for {days} days")
                }
                None => format!(
                    "storage pool {:?} keeps its backups for {days} days",
                    spec.pool
                ),
            }
        }
        (_, Some(reason)) => reason.clone(),
        (_, None) => "locked by hand".into(),
    }
}

/// 백업이 지금 잠겼으면 거절 문구(언제까지·왜)와 잠금. 지우기 API·보존·지우기 Task가 쓴다.
pub(crate) fn locked(
    policies: &Policies,
    backup: &Backup,
    now: u64,
) -> Option<(String, BackupLock)> {
    let lock = policies.lock(backup).filter(|l| l.until > now)?;
    let message = format!(
        "backup {:?} is locked until {} ({}); nobody can delete it or shorten the lock before then",
        backup.name,
        rfc3339(lock.until),
        why(&lock, &backup.spec, policies.of(&backup.spec))
    );
    Some((message, lock))
}

/// 백업이 잠겼으면 409 `backup_locked`(`details`: `until`·`source`·`reason`)
pub(crate) fn check_not_locked(cluster: &Cluster, backup: &Backup) -> Result<(), ApiError> {
    let policies = Policies::load(cluster)?;
    match locked(&policies, backup, now()) {
        None => Ok(()),
        Some((message, lock)) => {
            let mut e = ApiError::conflict("backup_locked", message);
            e.details = Some(json!(lock));
            Err(e)
        }
    }
}

/// watch 이벤트의 백업 JSON에 셈한 `status.lock`을 넣는다(목록·조회 응답과 같게). 풀지 못하면 그대로 둔다.
pub(crate) fn lock_json(cluster: &Cluster, spec: &Value, status: &mut Value) {
    let (Ok(spec), Ok(st)) = (
        serde_json::from_value::<BackupSpec>(spec.clone()),
        serde_json::from_value::<BackupStatus>(status.clone()),
    ) else {
        return;
    };
    let Ok(policies) = Policies::load(cluster) else {
        return;
    };
    let mut backup = Resource::new("", spec);
    backup.status = st;
    if let (Some(lock), Some(obj)) = (policies.lock(&backup), status.as_object_mut())
        && let Ok(v) = serde_json::to_value(lock)
    {
        obj.insert("lock".into(), v);
    }
}

/// 새로 쓰는 상태 `status`에 지금 상태 `current`의 손·자동 잠금과 의심 판정을 이어 쓴다(계획 78 — 상태를 통째로 새로
/// 쓰는 Task가 그사이 걸린 잠금을 지우지 않게). 잠금은 늘리기만 하므로 늦은 쪽을 둔다. 새 상태가 의심 판정을 담으면 그것을 둔다.
pub(crate) fn keep_lock(status: &mut BackupStatus, current: &BackupStatus) {
    if current.locked_until > status.locked_until {
        status.locked_until = current.locked_until;
        status.lock_reason = current.lock_reason.clone();
    }
    if status.suspicion.is_none() {
        status.suspicion = current.suspicion.clone();
    }
}

/// `status`에 지금 Raft의 백업 `id` 상태의 잠금을 이어 쓴 것([`keep_lock`]). 상태를 revision 없이 통째로 쓰는 Task가 쓰기 바로
/// 앞에 부른다. 읽지 못하면 그대로다.
pub(crate) fn kept(cluster: &Cluster, id: uuid::Uuid, status: &BackupStatus) -> BackupStatus {
    let mut status = status.clone();
    if let Ok(Some(current)) = cluster.get::<BackupSpec>(id) {
        keep_lock(&mut status, &current.status);
    }
    status
}

/// 대상 정책을 `old`에서 `new`로 바꿀 수 있는지: 줄이기·끄기는 409 `lock_policy_decrease`. 켜기·늘리기는 되돌릴 수 없는
/// 결정이고 대상의 모든 백업을 곧바로 잠그므로(공간 고갈) 루트 `backup.lock`이 더 든다(리뷰 1 C I2 — 폴더에서 물려받은
/// `storage.config`로는 안 된다, 403). 그리고 모든 노드가 `backup-locks`를 알아야 한다(409 `cluster_upgrading`). `what`은
/// 문구의 대상(`backup store "st"`)이다.
pub(crate) fn check_policy(
    state: &AppState,
    principal: &Principal,
    what: &str,
    old: Option<u32>,
    new: Option<u32>,
) -> Result<(), ApiError> {
    if old == new {
        return Ok(());
    }
    check_policy_change(old, new)
        .map_err(|e| ApiError::conflict("lock_policy_decrease", format!("{what}: {e}")))?;
    state
        .authz
        .require_root(principal, orbivisor_types::authz::Privilege::BackupLock)?;
    require_feature(&state.cluster, BACKUP_LOCKS)
}

/// 백업에 손 잠금을 걸거나 늘린다(200 — 백업). `days`(지금부터 1~3650일)나 `until`(유닉스 초) 가운데 하나다. 잠금은
/// 늘리기만 된다: 지금 실제 잠금(정책 포함)보다 앞이거나 과거이거나 3650일을 넘으면 400. 풀기 API는 없다. `ready`가 아니면
/// 409 `backup_not_ready`, 옛 노드가 있으면 409 `cluster_upgrading`. 권한은 루트 `backup.lock`(내장 admin만).
#[utoipa::path(post, path = "/backups/{key}/actions/lock", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    request_body = LockRequest,
    responses(
        (status = 200, body = Resource<BackupSpec, BackupStatusView>),
        (status = "4XX", body = crate::error::ErrorBody),
    ))]
pub async fn lock_backup(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Json(req): Json<LockRequest>,
) -> Result<Json<BackupView>, ApiError> {
    require_feature(&state.cluster, BACKUP_LOCKS)?;
    for _ in 0..10 {
        let backup = lookup::<BackupSpec>(&state.cluster, &key)?;
        if backup.status.phase != orbivisor_types::backup::BackupPhase::Ready {
            return Err(ApiError::conflict(
                "backup_not_ready",
                format!(
                    "backup {:?} is not ready; only ready backups lock",
                    backup.name
                ),
            ));
        }
        let now = now();
        let policies = Policies::load(&state.cluster)?;
        let current = policies.lock(&backup).map(|l| l.until);
        let until = req
            .until(now)
            .and_then(|until| extend(current, until, now))
            .map_err(|e| ApiError::bad_request(e.to_string()))?;
        let mut status = backup.status.clone();
        status.locked_until = Some(until);
        status.lock_reason = Some(manual_reason(&principal.name));
        if status != backup.status {
            match state
                .cluster
                .update_status_checked::<BackupSpec>(backup.id, backup.revision, &status)
                .await
            {
                Ok(_) => {}
                Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
                Err(e) => return Err(e.into()),
            }
        }
        audit.detail(format!(
            "backup lock {} until {}{}",
            backup.name,
            rfc3339(until),
            current
                .map(|c| format!(" (was {})", rfc3339(c)))
                .unwrap_or_default()
        ));
        tracing::info!(backup = %backup.name, until, user = %principal.name, "backup locked by hand");
        let mut written = lookup::<BackupSpec>(&state.cluster, &backup.id.to_string())?;
        mask_backup(&state, &principal, &mut written);
        return Ok(Json(Policies::load(&state.cluster)?.view(written)));
    }
    Err(ApiError::conflict(
        "busy",
        "the backup kept changing while being locked; try again",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbivisor_types::backup::BackupPhase;
    use orbivisor_types::backup_lock::{DAY_SECS, auto_reason};

    const T: u64 = 1_800_000_000;

    fn backup(store: Option<&str>) -> Backup {
        let spec: BackupSpec = serde_json::from_value(json!({
            "vm": uuid::Uuid::nil(), "vm_name": "web", "pool": "bk", "store": store,
            "vm_spec": { "cpu": { "cores": 1 }, "memory_mib": 512, "machine": "virt", "disks": [] }
        }))
        .unwrap();
        let mut b: Backup = Resource::new("web-1", spec);
        b.status.phase = BackupPhase::Ready;
        b.status.created_at = Some(T);
        b
    }

    fn policies() -> Policies {
        Policies {
            stores: [("st".to_string(), 30)].into(),
            pools: [("bk".to_string(), 7)].into(),
        }
    }

    /// 정책은 백업이 든 대상(저장소 백업은 저장소, 풀 백업은 풀)의 것이고 문구에 언제까지·왜가 든다.
    #[test]
    fn policies_follow_the_target_and_explain_themselves() {
        let p = policies();
        let store = backup(Some("st"));
        let pool = backup(None);
        assert_eq!(p.lock(&store).unwrap().until, T + 30 * DAY_SECS);
        assert_eq!(p.lock(&pool).unwrap().until, T + 7 * DAY_SECS);
        let (msg, lock) = locked(&p, &store, T).unwrap();
        assert_eq!(lock.source, LockSource::Policy);
        assert!(
            msg.contains(
                "until 2027-02-14T08:00:00Z (backup store \"st\" keeps its backups for 30 days)"
            ),
            "{msg}"
        );
        let (msg, _) = locked(&p, &pool, T).unwrap();
        assert!(
            msg.contains("storage pool \"bk\" keeps its backups for 7 days"),
            "{msg}"
        );
        assert!(locked(&p, &pool, T + 7 * DAY_SECS).is_none());
        assert!(locked(&Policies::default(), &store, T).is_none());
        // 손 잠금이 더 늦으면 그 까닭
        let mut b = backup(None);
        b.status.locked_until = Some(T + 9 * DAY_SECS);
        b.status.lock_reason = Some(manual_reason("alice"));
        let (msg, _) = locked(&p, &b, T).unwrap();
        assert!(msg.contains("(manual by alice)"), "{msg}");
        // 뷰는 끝난 잠금도 보인다.
        let v = p.view(backup(None));
        assert_eq!(v.status.lock.unwrap().until, T + 7 * DAY_SECS);
        let j = serde_json::to_value(p.view(backup(Some("st")))).unwrap();
        assert_eq!(j["status"]["lock"]["source"], "policy");
        assert_eq!(j["status"]["phase"], "ready");
        assert!(
            serde_json::to_value(Policies::default().view(backup(None))).unwrap()["status"]
                .get("lock")
                .is_none()
        );
    }

    /// 상태를 새로 쓸 때 늦은 잠금과 의심 판정을 이어 쓴다.
    #[test]
    fn rewritten_statuses_keep_locks() {
        let mut current = BackupStatus {
            locked_until: Some(T + 5),
            lock_reason: Some(auto_reason("web-2")),
            ..Default::default()
        };
        let mut new = BackupStatus::default();
        keep_lock(&mut new, &current);
        assert_eq!(new.locked_until, Some(T + 5));
        assert_eq!(new.lock_reason.as_deref(), current.lock_reason.as_deref());
        // 새 상태가 더 늦으면 그대로
        let mut later = BackupStatus {
            locked_until: Some(T + 9),
            lock_reason: Some(manual_reason("bob")),
            ..Default::default()
        };
        keep_lock(&mut later, &current);
        assert_eq!(later.locked_until, Some(T + 9));
        assert_eq!(later.lock_reason.as_deref(), Some("manual by bob"));
        current.locked_until = None;
        let mut none = BackupStatus::default();
        keep_lock(&mut none, &current);
        assert_eq!(none.locked_until, None);
    }
}
