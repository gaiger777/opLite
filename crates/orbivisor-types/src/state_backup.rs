//! 클러스터 상태 백업 설정(계획 143-2): 싱글턴 리소스 `StateBackup`(이름 `default`). Raft 상태 전체를 전용 키로 봉인해 백업
//! 저장소에 `state/<클러스터 id>/<시각>.osb`로 쓴다. 키는 비밀이다 — Raft에만 두고 API 응답·watch·이력·감사에는 내지 않는다
//! (`Debug`는 가린다). 운영자는 키를 만들 때 한 번 보인 복구 키로만 푼다.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::backup_job::{BackupJobError, JobSchedule};
use crate::resource::{Kind, Resource, ResourceSpec};
use crate::secret::Secret;

pub type StateBackup = Resource<StateBackupSpec, StateBackupStatus>;

/// 싱글턴 리소스의 이름
pub const STATE_BACKUP_NAME: &str = "default";
/// 기본 일정(매일, UTC)
pub const DEFAULT_AT: &str = "02:30";
/// 기본 보관 개수
pub const DEFAULT_KEEP: u32 = 14;
/// 보관 개수 범위
pub const KEEP_RANGE: std::ops::RangeInclusive<u32> = 1..=365;

/// 상태 백업 설정(관리자만 읽고 쓴다)
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StateBackupSpec {
    /// 쓸 백업 저장소 이름. 없으면 예약 실행을 하지 않는다.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub store: Option<String>,
    pub schedule: JobSchedule,
    /// 남길 파일 수(1–365). 넘는 오래된 것부터 지운다.
    pub keep: u32,
    /// 봉인 키 32바이트(16진). 비밀 — 응답에는 `key_fingerprint`만.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<Secret>,
    /// 키 지문(`ab:cd:…`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_fingerprint: Option<String>,
}

impl Default for StateBackupSpec {
    fn default() -> Self {
        StateBackupSpec {
            store: None,
            schedule: JobSchedule {
                at: DEFAULT_AT.into(),
                days: Vec::new(),
            },
            keep: DEFAULT_KEEP,
            key: None,
            key_fingerprint: None,
        }
    }
}

impl fmt::Debug for StateBackupSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StateBackupSpec")
            .field("store", &self.store)
            .field("schedule", &self.schedule)
            .field("keep", &self.keep)
            .field("key", &self.key.as_ref().map(|_| "***"))
            .field("key_fingerprint", &self.key_fingerprint)
            .finish()
    }
}

impl ResourceSpec for StateBackupSpec {
    const KIND: Kind = Kind::StateBackup;
    type Status = StateBackupStatus;
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum StateBackupError {
    #[error("keep must be between 1 and 365")]
    Keep,
    #[error(transparent)]
    Schedule(#[from] BackupJobError),
}

impl StateBackupSpec {
    pub fn validate(&self) -> Result<(), StateBackupError> {
        if !KEEP_RANGE.contains(&self.keep) {
            return Err(StateBackupError::Keep);
        }
        self.schedule.validate()?;
        Ok(())
    }
}

/// 상태 백업의 지난 결과와 다음 실행(리더가 쓴다)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct StateBackupStatus {
    /// 마지막 성공 시각(unix 초)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub last_ok: Option<u64>,
    /// 마지막 실패의 까닭(성공하면 지운다)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub last_error: Option<String>,
    /// 마지막으로 쓴 파일 이름(`YYYYMMDDTHHMMSSZ.osb`)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub last_file: Option<String>,
    /// 다음 예약 실행(unix 초)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub next_run: Option<u64>,
    /// 마지막으로 성공한 파일에 든, 저장된 비밀의 키 id(계획 172)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub secret_keys: Vec<String>,
}

/// `PUT /api/v1/cluster/state-backup` 몸. 키는 받지 않는다(`POST …/key`로 만든다).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct StateBackupSettings {
    /// 백업 저장소 이름(없으면 예약 실행을 하지 않는다). 클러스터 밖 저장소(NFS·S3)를 권한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub store: Option<String>,
    pub schedule: JobSchedule,
    /// 남길 파일 수(1–365)
    #[cfg_attr(feature = "openapi", schema(minimum = 1, maximum = 365))]
    pub keep: u32,
}

/// `GET /api/v1/cluster/state-backup` 응답. 키는 지문만.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StateBackupView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub store: Option<String>,
    pub schedule: JobSchedule,
    pub keep: u32,
    /// 키가 있으면 그 지문(없으면 키를 아직 만들지 않았다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub key_fingerprint: Option<String>,
    pub status: StateBackupStatus,
}

impl From<&StateBackup> for StateBackupView {
    fn from(r: &StateBackup) -> Self {
        StateBackupView {
            store: r.spec.store.clone(),
            schedule: r.spec.schedule.clone(),
            keep: r.spec.keep,
            key_fingerprint: r.spec.key_fingerprint.clone(),
            status: r.status.clone(),
        }
    }
}

/// `POST /api/v1/cluster/state-backup/key` 응답 — 복구 키는 이때 한 번만 보인다.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StateBackupKey {
    /// 복구 키(`OPK1-…`). 서버에는 남지 않는다 — 운영자가 보관한다.
    pub recovery_key: String,
    pub key_fingerprint: String,
}

impl fmt::Debug for StateBackupKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StateBackupKey")
            .field("recovery_key", &"***")
            .field("key_fingerprint", &self.key_fingerprint)
            .finish()
    }
}

/// 상태 백업 파일 하나(`GET …/state-backup/files`). 머리에서 읽는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StateBackupFile {
    /// `YYYYMMDDTHHMMSSZ.osb`(같은 초에 또 쓰면 `YYYYMMDDTHHMMSSZ-N.osb`)
    pub name: String,
    pub size: u64,
    /// 만든 때(unix 초)
    pub created_at: u64,
    pub last_log_index: u64,
    pub orbivisord_version: String,
}

/// 파일 이름이 `YYYYMMDDTHHMMSSZ.osb` 꼴인지(같은 초에 또 쓰면 `YYYYMMDDTHHMMSSZ-N.osb`, N은 1–999 — 경로 넘김 막기)
pub fn valid_file_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".osb") else {
        return false;
    };
    let stem = match stem.split_once('-') {
        Some((stem, n)) => {
            let ok = (1..=3).contains(&n.len())
                && !n.starts_with('0')
                && n.bytes().all(|c| c.is_ascii_digit());
            if !ok {
                return false;
            }
            stem
        }
        None => stem,
    };
    let b = stem.as_bytes();
    b.len() == 16
        && b[8] == b'T'
        && b[15] == b'Z'
        && b[..8].iter().chain(&b[9..15]).all(u8::is_ascii_digit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_backup_defaults() {
        let s: StateBackupSpec = serde_json::from_str("{}").unwrap();
        assert_eq!(s.schedule.at, "02:30");
        assert!(s.schedule.days.is_empty());
        assert_eq!(s.keep, 14);
        assert_eq!(s.key, None);
        s.validate().unwrap();
    }

    #[test]
    fn keep_range() {
        for (keep, ok) in [(0, false), (1, true), (365, true), (366, false)] {
            let s = StateBackupSpec {
                keep,
                ..Default::default()
            };
            assert_eq!(s.validate().is_ok(), ok, "keep {keep}");
        }
        let s = StateBackupSpec {
            schedule: JobSchedule {
                at: "25:00".into(),
                days: Vec::new(),
            },
            ..Default::default()
        };
        assert!(s.validate().is_err());
    }

    #[test]
    fn debug_hides_key() {
        let s = StateBackupSpec {
            key: Some(Secret::new("ab".repeat(32))),
            key_fingerprint: Some("01:02".into()),
            ..Default::default()
        };
        let d = format!("{s:?}");
        assert!(!d.contains("abab"), "{d}");
        assert!(d.contains("01:02"), "{d}");
        let k = StateBackupKey {
            recovery_key: "OPK1-SECRET".into(),
            key_fingerprint: "01:02".into(),
        };
        assert!(!format!("{k:?}").contains("SECRET"));
    }

    #[test]
    fn file_names() {
        assert!(valid_file_name("20261222T023000Z.osb"));
        assert!(valid_file_name("20261222T023000Z-1.osb"));
        assert!(valid_file_name("20261222T023000Z-999.osb"));
        for bad in [
            "20261222T023000Z-.osb",
            "20261222T023000Z-0.osb",
            "20261222T023000Z-1000.osb",
            "20261222T023000Z-1-2.osb",
            "20261222T023000Z-x.osb",
            "20261222T023000Z-/.osb",
            "../x",
            "20261222T023000Z.osb/..",
            "20261222T023000Z",
            "2026122xT023000Z.osb",
            "20261222-023000Z.osb",
            "../2026122T023000Z.osb",
        ] {
            assert!(!valid_file_name(bad), "{bad}");
        }
    }
}
