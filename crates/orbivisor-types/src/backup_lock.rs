//! 백업 잠금(계획 78 설계 §3). 잠긴 백업은 누구도(관리자도) 지우거나 잠금을 앞당길 수 없다. 잠금의 근원은 둘이다:
//! (a) 대상 정책 — 저장소 `immutability.days`·풀 `backup_lock_days`. 그 대상의 `ready` 백업은 `created_at + days`까지
//! 잠긴다. 정책은 늘리기만 되므로 그때그때 셈해도 앞당겨지지 않는다. (b) 손 잠금·자동 잠금 — `status.locked_until`
//! (늘리기만). 실제 잠금은 둘 가운데 늦은 것이다. `ready`가 아닌 백업(만드는 중·실패·받는 중)은 잠그지 않는다.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::backup::{Backup, BackupPhase};

/// 잠금 날 수(정책·손 잠금)의 한도
pub const MAX_LOCK_DAYS: u32 = 3650;

/// 하루(초)
pub const DAY_SECS: u64 = 86_400;

/// 손 잠금 까닭의 머리(`manual by <user>`)
const MANUAL_PREFIX: &str = "manual by ";

/// 잠금이 어디서 왔나
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum LockSource {
    /// 대상(저장소·풀)의 정책
    Policy,
    /// 관리자가 손으로 건 잠금
    Manual,
    /// 의심 백업을 찾아 마지막 깨끗한 백업에 건 잠금
    Auto,
}

/// 백업 하나의 실제 잠금(계획 78 §3.1, API 백업 뷰의 `status.lock` — 뷰에서 셈하고 Raft에는 쓰지 않는다)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct BackupLock {
    /// 잠금이 끝나는 시각(유닉스 초)
    pub until: u64,
    pub source: LockSource,
    /// 손·자동 잠금의 까닭(`status.lock_reason`). 정책 잠금이면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub reason: Option<String>,
}

/// 손 잠금의 까닭
pub fn manual_reason(user: &str) -> String {
    format!("{MANUAL_PREFIX}{user}")
}

/// 자동 잠금의 까닭(의심 백업 `suspicious`의 이름)
pub fn auto_reason(suspicious: &str) -> String {
    format!("last clean backup before suspicious {suspicious}")
}

/// 랜섬웨어 사건 `incident`(이름)이 한 자동 잠금의 까닭(계획 203)
pub fn incident_reason(incident: &str) -> String {
    format!("last clean backup before ransomware incident {incident}")
}

/// 백업 `backup`의 실제 잠금. `policy_days`는 그 백업이 든 대상(저장소·풀)의 정책 날 수다. `ready`가 아니면 없고,
/// 만든 시각이 없으면 정책 몫은 없다. 받은 사본(`origin`이 있음)은 받은 시각이 더 늦으면 그때부터 센다(리뷰 1 A S1 — 늦게
/// 복제한 옛 백업이 받자마자 풀려 있지 않게). 이미 끝난 잠금도 돌려준다(지금 잠겼는지는 [`is_locked`]). 두 근원의 끝이
/// 같으면 정책으로 본다.
pub fn effective_lock(backup: &Backup, policy_days: Option<u32>) -> Option<BackupLock> {
    let status = &backup.status;
    if status.phase != BackupPhase::Ready {
        return None;
    }
    let start = status.created_at.map(|at| match backup.spec.origin {
        Some(_) => at.max(status.received_at.unwrap_or(0)),
        None => at,
    });
    let policy = policy_days.zip(start).map(|(days, at)| BackupLock {
        until: at.saturating_add(u64::from(days) * DAY_SECS),
        source: LockSource::Policy,
        reason: None,
    });
    let held = status.locked_until.map(|until| BackupLock {
        until,
        source: match &status.lock_reason {
            Some(r) if !r.starts_with(MANUAL_PREFIX) => LockSource::Auto,
            _ => LockSource::Manual,
        },
        reason: status.lock_reason.clone(),
    });
    match (policy, held) {
        (Some(p), Some(h)) => Some(if h.until > p.until { h } else { p }),
        (p, h) => p.or(h),
    }
}

/// 백업이 `now`(유닉스 초)에 잠겼는지
pub fn is_locked(backup: &Backup, policy_days: Option<u32>, now: u64) -> bool {
    effective_lock(backup, policy_days).is_some_and(|l| l.until > now)
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum LockPolicyError {
    #[error("the backup lock policy cannot be turned off (it is {old} days): locks only ever grow")]
    Disable { old: u32 },
    #[error(
        "the backup lock policy cannot be shortened from {old} to {new} days: locks only ever grow"
    )]
    Decrease { old: u32, new: u32 },
}

/// 대상 정책 날 수를 `old`에서 `new`로 바꿀 수 있는지(켜기·늘리기·그대로는 됨, 끄기·줄이기는 오류 — API
/// 409 `lock_policy_decrease`). 날 수의 범위는 스펙 검사가 본다.
pub fn check_policy_change(old: Option<u32>, new: Option<u32>) -> Result<(), LockPolicyError> {
    match (old, new) {
        (None, _) => Ok(()),
        (Some(old), None) => Err(LockPolicyError::Disable { old }),
        (Some(old), Some(new)) if new < old => Err(LockPolicyError::Decrease { old, new }),
        _ => Ok(()),
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum LockRequestError {
    #[error("give exactly one of days or until")]
    OneOf,
    #[error("days {0} is out of range: use 1-{MAX_LOCK_DAYS}")]
    Days(u32),
    #[error("until {until} is not in the future (now {now})")]
    Past { until: u64, now: u64 },
    #[error("until {until} is before the current lock ({current}): locks can only be extended")]
    Earlier { until: u64, current: u64 },
    #[error("until {until} is more than {MAX_LOCK_DAYS} days from now")]
    TooLong { until: u64 },
}

/// 잠금을 `current`에서 `until`로 늘린다(`now`는 유닉스 초). 지금보다 앞이거나 같으면, 지금 잠금보다 앞이면, 지금부터
/// [`MAX_LOCK_DAYS`]일을 넘으면 오류다. 지금 잠금과 같으면 그대로다. 새 잠금 끝을 돌려준다.
pub fn extend(current: Option<u64>, until: u64, now: u64) -> Result<u64, LockRequestError> {
    if until <= now {
        return Err(LockRequestError::Past { until, now });
    }
    if let Some(current) = current
        && until < current
    {
        return Err(LockRequestError::Earlier { until, current });
    }
    if until > now.saturating_add(u64::from(MAX_LOCK_DAYS) * DAY_SECS) {
        return Err(LockRequestError::TooLong { until });
    }
    Ok(until)
}

/// 손 잠금 요청(`POST /backups/{key}/actions/lock`): `days`(지금부터 1~3650일) 또는 `until`(유닉스 초) 가운데 정확히 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct LockRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, minimum = 1, maximum = 3650)
    )]
    pub days: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub until: Option<u64>,
}

impl LockRequest {
    /// 요청한 잠금 끝(유닉스 초). 정확히 하나가 있어야 하고 `days`는 1~3650이다. 늘리기 검사는 [`extend`]가 한다.
    pub fn until(&self, now: u64) -> Result<u64, LockRequestError> {
        match (self.days, self.until) {
            (Some(days), None) => {
                if !(1..=MAX_LOCK_DAYS).contains(&days) {
                    return Err(LockRequestError::Days(days));
                }
                Ok(now.saturating_add(u64::from(days) * DAY_SECS))
            }
            (None, Some(until)) => Ok(until),
            _ => Err(LockRequestError::OneOf),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::{BackupSpec, BackupStatus};
    use crate::resource::Resource;

    const T: u64 = 1_800_000_000;

    fn backup(phase: BackupPhase, created_at: Option<u64>) -> Backup {
        let spec: BackupSpec = serde_json::from_value(serde_json::json!({
            "vm": uuid::Uuid::nil(), "vm_name": "web", "store": "st",
            "vm_spec": { "cpu": { "cores": 1 }, "memory_mib": 512, "machine": "virt", "disks": [] }
        }))
        .unwrap();
        let mut b = Resource::new("b1", spec);
        b.status = BackupStatus {
            phase,
            created_at,
            ..Default::default()
        };
        b
    }

    /// 리뷰 1 A S1: 받은 사본은 받은 시각이 늦으면 그때부터 센다. 이 클러스터의 백업은 `received_at`을 보지 않는다.
    #[test]
    fn received_copies_are_locked_from_when_they_arrived() {
        let mut b = backup(BackupPhase::Ready, Some(T));
        b.status.received_at = Some(T + 40 * DAY_SECS);
        assert_eq!(
            effective_lock(&b, Some(30)).unwrap().until,
            T + 30 * DAY_SECS
        );
        b.spec.origin = Some(crate::backup::BackupOrigin {
            cluster: "prod".into(),
            ca_fingerprint: "sha256:ab".into(),
            backup: uuid::Uuid::nil(),
            job: None,
        });
        assert_eq!(
            effective_lock(&b, Some(30)).unwrap().until,
            T + 70 * DAY_SECS
        );
        b.status.received_at = Some(T - 5);
        assert_eq!(
            effective_lock(&b, Some(30)).unwrap().until,
            T + 30 * DAY_SECS
        );
        b.status.received_at = None;
        assert_eq!(
            effective_lock(&b, Some(30)).unwrap().until,
            T + 30 * DAY_SECS
        );
    }

    #[test]
    fn policy_locks_ready_backups_from_created_at() {
        let b = backup(BackupPhase::Ready, Some(T));
        let lock = effective_lock(&b, Some(30)).unwrap();
        assert_eq!(
            lock,
            BackupLock {
                until: T + 30 * DAY_SECS,
                source: LockSource::Policy,
                reason: None
            }
        );
        assert!(is_locked(&b, Some(30), T + 30 * DAY_SECS - 1));
        assert!(!is_locked(&b, Some(30), T + 30 * DAY_SECS));
        // 끝난 잠금도 돌려준다.
        assert!(effective_lock(&b, Some(1)).is_some());
        assert!(!is_locked(&b, Some(1), T + 2 * DAY_SECS));
        // 정책이 없으면 잠기지 않는다.
        assert_eq!(effective_lock(&b, None), None);
        assert!(!is_locked(&b, None, T));
    }

    #[test]
    fn only_ready_backups_lock() {
        for phase in [
            BackupPhase::Pending,
            BackupPhase::Failed,
            BackupPhase::Receiving,
        ] {
            let mut b = backup(phase, Some(T));
            b.status.locked_until = Some(T + DAY_SECS);
            assert_eq!(effective_lock(&b, Some(30)), None, "{phase:?}");
            assert!(!is_locked(&b, Some(30), T));
        }
        // 만든 시각이 없으면 정책 몫은 없고 손 잠금만 본다.
        let mut b = backup(BackupPhase::Ready, None);
        assert_eq!(effective_lock(&b, Some(30)), None);
        b.status.locked_until = Some(T);
        assert_eq!(
            effective_lock(&b, Some(30)).unwrap().source,
            LockSource::Manual
        );
    }

    #[test]
    fn the_later_source_wins() {
        let mut b = backup(BackupPhase::Ready, Some(T));
        b.status.locked_until = Some(T + 40 * DAY_SECS);
        b.status.lock_reason = Some(manual_reason("admin"));
        let lock = effective_lock(&b, Some(30)).unwrap();
        assert_eq!(
            lock,
            BackupLock {
                until: T + 40 * DAY_SECS,
                source: LockSource::Manual,
                reason: Some("manual by admin".into())
            }
        );
        // 정책이 더 길면 정책, 같으면 정책
        assert_eq!(
            effective_lock(&b, Some(41)).unwrap().source,
            LockSource::Policy
        );
        assert_eq!(
            effective_lock(&b, Some(40)).unwrap().source,
            LockSource::Policy
        );
        // 자동 잠금
        b.status.lock_reason = Some(auto_reason("web-2026-11-30"));
        let lock = effective_lock(&b, None).unwrap();
        assert_eq!(lock.source, LockSource::Auto);
        assert_eq!(
            lock.reason.as_deref(),
            Some("last clean backup before suspicious web-2026-11-30")
        );
        // 까닭이 없는 손 잠금
        b.status.lock_reason = None;
        assert_eq!(effective_lock(&b, None).unwrap().source, LockSource::Manual);
        // 정책 끝이 넘쳐도 터지지 않는다.
        b.status.created_at = Some(u64::MAX - 1);
        assert_eq!(effective_lock(&b, Some(3650)).unwrap().until, u64::MAX);
    }

    #[test]
    fn policies_only_grow() {
        assert_eq!(check_policy_change(None, None), Ok(()));
        assert_eq!(check_policy_change(None, Some(7)), Ok(()));
        assert_eq!(check_policy_change(Some(7), Some(7)), Ok(()));
        assert_eq!(check_policy_change(Some(7), Some(8)), Ok(()));
        assert_eq!(
            check_policy_change(Some(7), Some(6)),
            Err(LockPolicyError::Decrease { old: 7, new: 6 })
        );
        assert_eq!(
            check_policy_change(Some(7), None),
            Err(LockPolicyError::Disable { old: 7 })
        );
        assert_eq!(
            LockPolicyError::Decrease { old: 7, new: 6 }.to_string(),
            "the backup lock policy cannot be shortened from 7 to 6 days: locks only ever grow"
        );
    }

    #[test]
    fn extend_only_moves_forward_within_the_limit() {
        let max = T + u64::from(MAX_LOCK_DAYS) * DAY_SECS;
        assert_eq!(extend(None, T + 1, T), Ok(T + 1));
        assert_eq!(extend(None, max, T), Ok(max));
        assert_eq!(
            extend(None, max + 1, T),
            Err(LockRequestError::TooLong { until: max + 1 })
        );
        assert_eq!(
            extend(None, T, T),
            Err(LockRequestError::Past { until: T, now: T })
        );
        assert_eq!(
            extend(Some(T + 10), T + 9, T),
            Err(LockRequestError::Earlier {
                until: T + 9,
                current: T + 10
            })
        );
        assert_eq!(extend(Some(T + 10), T + 10, T), Ok(T + 10));
        assert_eq!(extend(Some(T + 10), T + 11, T), Ok(T + 11));
        // 끝난 잠금보다 뒤이기만 하면 되지만 지금보다는 뒤여야 한다.
        assert_eq!(extend(Some(T - 10), T + 1, T), Ok(T + 1));
        assert!(matches!(
            extend(Some(T - 10), T - 5, T),
            Err(LockRequestError::Past { .. })
        ));
    }

    #[test]
    fn lock_requests_take_exactly_one() {
        let req = |v: serde_json::Value| serde_json::from_value::<LockRequest>(v).unwrap();
        assert_eq!(
            req(serde_json::json!({"days": 1})).until(T),
            Ok(T + DAY_SECS)
        );
        assert_eq!(
            req(serde_json::json!({"days": 3650})).until(T),
            Ok(T + 3650 * DAY_SECS)
        );
        assert_eq!(
            req(serde_json::json!({"days": 0})).until(T),
            Err(LockRequestError::Days(0))
        );
        assert_eq!(
            req(serde_json::json!({"days": 3651})).until(T),
            Err(LockRequestError::Days(3651))
        );
        assert_eq!(req(serde_json::json!({"until": T + 5})).until(T), Ok(T + 5));
        assert_eq!(
            req(serde_json::json!({})).until(T),
            Err(LockRequestError::OneOf)
        );
        assert_eq!(
            req(serde_json::json!({"days": 1, "until": T + 5})).until(T),
            Err(LockRequestError::OneOf)
        );
        assert!(serde_json::from_value::<LockRequest>(serde_json::json!({"hours": 1})).is_err());
    }

    #[test]
    fn lock_view_json() {
        let lock = BackupLock {
            until: T,
            source: LockSource::Policy,
            reason: None,
        };
        assert_eq!(
            serde_json::to_value(&lock).unwrap(),
            serde_json::json!({"until": T, "source": "policy"})
        );
        for (s, j) in [
            (LockSource::Policy, "policy"),
            (LockSource::Manual, "manual"),
            (LockSource::Auto, "auto"),
        ] {
            assert_eq!(serde_json::to_value(s).unwrap(), j);
        }
    }
}
