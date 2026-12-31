//! 의심 백업 탐지(계획 78 설계 §5): 저장소 백업 Task가 `ready`로 쓸 때 판정하고(`check`), 의심이면 그 VM의 마지막 깨끗한
//! 백업을 자동으로 잠그며, 오탐 표시 API `POST /backups/{key}/actions/dismiss-suspicion`을 둔다. 판정 자체는
//! `orbivisor_types::backup_suspicion::assess`(순수 함수)다. 경보 `backup_suspicious`는 경보 엔진이 `status.suspicion`을 본다.

use std::sync::Arc;

use axum::extract::{Path, State};
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::backup::{Backup, BackupPhase, BackupSpec, StoreBackupStats};
use orbivisor_types::backup_lock::{DAY_SECS, auto_reason};
use orbivisor_types::backup_suspicion::{Assessment, Sample, Suspicion, assess};
use orbivisor_types::node::BACKUP_SUSPICION;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::backup_locks::{BackupStatusView, BackupView, Policies};
use crate::backups::{mask_backup, now};
use crate::cluster::{missing_feature, require_feature};
use crate::error::{ApiError, Json};
use crate::resources::lookup;
use crate::state::AppState;

/// 의심 백업이 나오면 마지막 깨끗한 백업을 지금부터 이만큼 잠근다(§5.2).
pub(crate) const AUTO_LOCK_DAYS: u64 = 14;

/// 의심 판정이 없거나 오탐으로 표시했다(기준에 들어가고, 자동 잠금의 "깨끗한 백업"이 된다).
pub(crate) fn is_clean(backup: &Backup) -> bool {
    backup
        .status
        .suspicion
        .as_ref()
        .is_none_or(|s| s.dismissed_at.is_some())
}

/// `current`(VM·저장소)보다 앞선(`created_at`이 `at` 이하) 같은 VM·같은 저장소의 `ready` 깨끗한 백업, 오래된 것부터
fn earlier_clean<'a>(backups: &'a [Backup], current: &Backup, at: u64) -> Vec<&'a Backup> {
    let mut out: Vec<&Backup> = backups
        .iter()
        .filter(|b| {
            b.id != current.id
                && b.spec.vm == current.spec.vm
                && b.spec.store.is_some()
                && b.spec.store == current.spec.store
                && b.status.phase == BackupPhase::Ready
                && b.status.created_at.is_some_and(|t| t <= at)
                && is_clean(b)
        })
        .collect();
    out.sort_by_key(|b| (b.status.created_at, b.id));
    out
}

/// 백업 `current`(이번에 쓴 통계 `stats`, 만든 시각 `at`)를 같은 VM·같은 저장소의 앞선 깨끗한 백업들과 견준다. 기준에는
/// 이 클러스터의 백업 Task가 만든 것만 든다 — 옮기거나 복사하거나 받은 백업(`source`·`origin`)의 통계는 바뀐 양이 아니다.
/// 옛 노드가 만든 백업(`new_raw_bytes`가 없음)도 빠진다.
pub(crate) fn judge(
    backups: &[Backup],
    current: &Backup,
    stats: &StoreBackupStats,
    at: u64,
) -> Option<Assessment> {
    let sample = Sample::from_stats(stats)?;
    let history: Vec<Sample> = earlier_clean(backups, current, at)
        .into_iter()
        .filter(|b| b.spec.source.is_none() && b.spec.origin.is_none())
        .filter_map(|b| b.status.store_stats.as_ref().and_then(Sample::from_stats))
        .collect();
    Some(assess(&history, sample))
}

/// 저장소 백업 Task가 `ready`로 쓰기 바로 앞에 부른다: 모든 노드가 `backup-suspicion`을 알면 판정하고, 의심이면 그 VM의
/// 마지막 깨끗한 백업(같은 저장소)을 자동으로 잠근 뒤 판정과 Task 경고 문구를 돌려준다. 의심이 아니거나 판정할 수 없으면
/// 없다. 목록을 읽지 못하거나 잠그지 못해도 백업은 끝낸다(경고 문구에 적는다).
pub(crate) async fn check(
    cluster: &Cluster,
    current: &Backup,
    stats: &StoreBackupStats,
    at: u64,
) -> Option<(Suspicion, String)> {
    match missing_feature(cluster, BACKUP_SUSPICION) {
        Ok(old) if old.is_empty() => {}
        _ => return None,
    }
    let backups = match cluster.list::<BackupSpec>() {
        Ok((_, b)) => b,
        Err(e) => {
            tracing::warn!(backup = %current.name, error = %e, "cannot list backups to assess the backup");
            return None;
        }
    };
    let assessment = judge(&backups, current, stats, at)?;
    let Assessment::Suspicious(signals) = assessment else {
        tracing::debug!(backup = %current.name, assessment = assessment.kind(), "backup assessed");
        return None;
    };
    let suspicion = signals.into_suspicion(now());
    let mut warning = format!("suspicious backup: {}", suspicion.reason);
    let clean = earlier_clean(&backups, current, at).last().map(|b| b.id);
    match clean {
        None => warning.push_str("; there is no earlier clean backup to lock"),
        Some(id) => match auto_lock(cluster, id, auto_reason(&current.name)).await {
            Ok((name, until)) => {
                warning.push_str(&format!(
                    "; the last clean backup {name} is locked until {}",
                    crate::backup_locks::rfc3339(until)
                ));
            }
            Err(e) => {
                tracing::warn!(backup = %current.name, error = %e, "cannot lock the last clean backup");
                warning.push_str(&format!("; cannot lock the last clean backup: {e}"));
            }
        },
    }
    tracing::warn!(backup = %current.name, reason = %suspicion.reason, "suspicious backup");
    Some((suspicion, warning))
}

/// 백업 `id`에 `locked_until = max(지금 값, now + 14일)`·자동 잠금 까닭을 쓴다(revision 확인 — 겹치면 다시). 이미 더 길게
/// 잠겼으면(손 잠금 따위) 그대로 둔다. 잠긴 백업 이름과 끝 시각.
pub(crate) async fn auto_lock(
    cluster: &Cluster,
    id: Uuid,
    reason: String,
) -> Result<(String, u64), String> {
    for _ in 0..10 {
        let b = cluster
            .get::<BackupSpec>(id)
            .map_err(|e| e.to_string())?
            .ok_or("the backup was deleted")?;
        let until = now() + AUTO_LOCK_DAYS * DAY_SECS;
        if b.status.locked_until.is_some_and(|t| t >= until) {
            return Ok((b.name, b.status.locked_until.unwrap_or(until)));
        }
        let mut status = b.status.clone();
        status.locked_until = Some(until);
        status.lock_reason = Some(reason.clone());
        match cluster
            .update_status_checked::<BackupSpec>(id, b.revision, &status)
            .await
        {
            Ok(_) => {
                tracing::info!(backup = %b.name, until, reason, "last clean backup locked");
                return Ok((b.name, until));
            }
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("the backup kept changing".into())
}

/// 의심 백업을 오탐으로 표시한다(200 — 백업): `dismissed_by`·`dismissed_at`을 적어 경보가 풀리고 다음 판정의 기준에 다시
/// 든다. 의심 판정이 없으면 409 `backup_not_suspicious`, 이미 표시했으면 그대로 200. 옛 노드가 있으면 409
/// `cluster_upgrading`. 권한은 루트 `backup.lock`(내장 admin만 — 자동 잠금처럼 보호를 거두는 일이다).
#[utoipa::path(post, path = "/backups/{key}/actions/dismiss-suspicion", tag = "backups",
    params(("key" = String, Path, description = "id or name")),
    responses(
        (status = 200, body = orbivisor_types::resource::Resource<BackupSpec, BackupStatusView>),
        (status = "4XX", body = crate::error::ErrorBody),
    ))]
pub async fn dismiss_suspicion(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Json<BackupView>, ApiError> {
    require_feature(&state.cluster, BACKUP_SUSPICION)?;
    for _ in 0..10 {
        let backup = lookup::<BackupSpec>(&state.cluster, &key)?;
        let Some(suspicion) = &backup.status.suspicion else {
            return Err(ApiError::conflict(
                "backup_not_suspicious",
                format!("backup {:?} is not marked suspicious", backup.name),
            ));
        };
        if suspicion.dismissed_at.is_none() {
            let mut status = backup.status.clone();
            if let Some(s) = status.suspicion.as_mut() {
                s.dismissed_by = Some(principal.name.clone());
                s.dismissed_at = Some(now());
            }
            match state
                .cluster
                .update_status_checked::<BackupSpec>(backup.id, backup.revision, &status)
                .await
            {
                Ok(_) => {}
                Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
                Err(e) => return Err(e.into()),
            }
            audit.detail(format!(
                "backup dismiss-suspicion {} ({})",
                backup.name, suspicion.reason
            ));
            tracing::info!(backup = %backup.name, user = %principal.name, "backup suspicion dismissed");
        }
        let mut written = lookup::<BackupSpec>(&state.cluster, &backup.id.to_string())?;
        mask_backup(&state, &principal, &mut written);
        return Ok(Json(Policies::load(&state.cluster)?.view(written)));
    }
    Err(ApiError::conflict(
        "busy",
        "the backup kept changing while being dismissed; try again",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbivisor_types::backup::{BackupOrigin, BackupSource, BackupSourceKind};
    use orbivisor_types::resource::Resource;
    use serde_json::json;

    const MIB: u64 = 1 << 20;
    const DISK: u64 = 1024 * MIB;

    fn backup(vm: Uuid, store: &str, at: u64, stats: Option<StoreBackupStats>) -> Backup {
        let spec: BackupSpec = serde_json::from_value(json!({
            "vm": vm, "vm_name": "web", "store": store,
            "vm_spec": { "cpu": { "cores": 1 }, "memory_mib": 512, "machine": "virt", "disks": [] }
        }))
        .unwrap();
        let mut b: Backup = Resource::new(format!("web-{at}"), spec);
        b.status.phase = BackupPhase::Ready;
        b.status.created_at = Some(at);
        b.status.store_stats = stats;
        b
    }

    /// 바뀐 양 `changed`(누르기 전), 압축률 `ratio`
    fn stats(changed: u64, ratio: f64) -> StoreBackupStats {
        StoreBackupStats {
            logical_bytes: DISK,
            new_chunks: changed.div_ceil(4 * MIB),
            new_raw_bytes: changed,
            new_bytes: (changed as f64 * ratio) as u64,
            ..Default::default()
        }
    }

    fn calm() -> StoreBackupStats {
        stats(30 * MIB, 0.4)
    }

    fn attacked() -> StoreBackupStats {
        stats(800 * MIB, 0.99)
    }

    /// 기준은 같은 VM·같은 저장소의 앞선 ready 깨끗한(또는 오탐 표시한) 백업이고, 옮긴·복사한·받은·옛 노드 백업은 빠진다.
    #[test]
    fn the_baseline_is_earlier_clean_task_backups_of_the_vm_in_the_store() {
        let vm = Uuid::now_v7();
        let current = backup(vm, "st", 100, None);
        let mut all = vec![current.clone()];
        for t in 1..=2 {
            all.push(backup(vm, "st", t, Some(calm())));
        }
        // 두 개뿐 → 기록 부족
        assert_eq!(
            judge(&all, &current, &attacked(), 100),
            Some(Assessment::InsufficientHistory)
        );
        // 기준에 들지 않는 것들
        all.push(backup(Uuid::now_v7(), "st", 3, Some(calm()))); // 다른 VM
        all.push(backup(vm, "other", 3, Some(calm()))); // 다른 저장소
        all.push(backup(vm, "st", 200, Some(calm()))); // 뒤에 만든 것
        let mut pending = backup(vm, "st", 3, Some(calm()));
        pending.status.phase = BackupPhase::Pending;
        all.push(pending);
        let mut suspect = backup(vm, "st", 3, Some(calm()));
        suspect.status.suspicion = Some(Suspicion {
            at: 3,
            change: 0.8,
            ratio: 0.99,
            baseline_change: 0.03,
            baseline_ratio: 0.4,
            reason: "x".into(),
            dismissed_by: None,
            dismissed_at: None,
        });
        all.push(suspect.clone());
        let mut copied = backup(vm, "st", 3, Some(calm()));
        copied.spec.source = Some(BackupSource {
            backup: Uuid::now_v7(),
            kind: BackupSourceKind::Copy,
        });
        all.push(copied);
        let mut received = backup(vm, "st", 3, Some(calm()));
        received.spec.origin = Some(BackupOrigin {
            cluster: "dc1".into(),
            ca_fingerprint: "sha256:00".into(),
            backup: Uuid::now_v7(),
            job: None,
        });
        all.push(received);
        let mut old = calm();
        old.new_raw_bytes = 0;
        all.push(backup(vm, "st", 3, Some(old)));
        assert_eq!(
            judge(&all, &current, &attacked(), 100),
            Some(Assessment::InsufficientHistory)
        );
        // 오탐으로 표시한 것은 기준에 든다 → 세 개로 판정
        let mut dismissed = suspect;
        dismissed.id = Uuid::now_v7();
        if let Some(s) = dismissed.status.suspicion.as_mut() {
            s.dismissed_at = Some(4);
            s.dismissed_by = Some("admin".into());
        }
        dismissed.status.store_stats = Some(calm());
        all.push(dismissed);
        assert!(matches!(
            judge(&all, &current, &attacked(), 100),
            Some(Assessment::Suspicious(_))
        ));
        assert_eq!(judge(&all, &current, &calm(), 100), Some(Assessment::Clean));
        // 이번 백업의 통계가 옛 노드 것(누르기 전 바이트 없음)이면 판정하지 않는다.
        let mut none = attacked();
        none.new_raw_bytes = 0;
        assert_eq!(judge(&all, &current, &none, 100), None);
    }

    /// 원래 잘 안 눌리는 VM은 판정하지 않는다.
    #[test]
    fn incompressible_vms_are_not_assessed() {
        let vm = Uuid::now_v7();
        let current = backup(vm, "st", 100, None);
        let mut all = vec![current.clone()];
        for t in 1..=4 {
            all.push(backup(vm, "st", t, Some(stats(30 * MIB, 0.97))));
        }
        assert_eq!(
            judge(&all, &current, &attacked(), 100),
            Some(Assessment::NotAssessed)
        );
    }

    #[test]
    fn clean_means_no_suspicion_or_dismissed() {
        let mut b = backup(Uuid::now_v7(), "st", 1, None);
        assert!(is_clean(&b));
        b.status.suspicion = Some(Suspicion {
            at: 1,
            change: 0.5,
            ratio: 0.99,
            baseline_change: 0.01,
            baseline_ratio: 0.4,
            reason: "r".into(),
            dismissed_by: None,
            dismissed_at: None,
        });
        assert!(!is_clean(&b));
        b.status.suspicion.as_mut().unwrap().dismissed_at = Some(2);
        assert!(is_clean(&b));
    }
}
