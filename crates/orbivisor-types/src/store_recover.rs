//! S3 저장소의 시점 되돌리기(계획 78 설계 §4.2, Task `backup-store-recover`). 버전 관리를 켠 버킷에서 공격자가 Orbivisor의
//! 키로 지우거나 덮어써도 옛 버전은 남는다. 키마다 `before` 시점의 상태로 돌린다: 그때 있던 버전을 현재로 복사하고
//! (`CopyObject ?versionId` — `DeleteObjectVersion` 권한이 들지 않는다), 그 뒤에 생긴 메타데이터 키는 지우기 표식으로
//! 가린다. 청크(`chunks/`)는 가리지 않고 GC에 맡긴다.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// dry_run 결과에 담는 키 수의 한도
pub const SAMPLE_KEYS: usize = 20;

/// 그 뒤에 생겼으면 지우기 표식으로 가리는 키(저장소 접두사 아래): 매니페스트·인덱스, 키 보관, 저장소 정보
fn hideable(key: &str) -> bool {
    key.starts_with("snapshots/") || key.starts_with("keys/") || key == "store.json"
}

/// 객체 버전 하나(`ListObjectVersions`의 `Version`·`DeleteMarker`). `key`는 저장소 접두사 아래의 키다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectVersion {
    pub key: String,
    pub version_id: String,
    /// 마지막으로 바뀐 시각(유닉스 초)
    pub modified: u64,
    pub is_latest: bool,
    pub delete_marker: bool,
}

/// 키 하나에 할 일
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoverAction {
    /// 지금 버전이 그 시점의 버전이다.
    Keep,
    /// 이 버전을 현재로 복사한다.
    Restore(String),
    /// 그 시점에 없던 메타데이터 키라 지우기 표식으로 가린다.
    Hide,
    /// 할 일이 없다(그 시점에도 지금도 없음, 그 뒤에 생긴 청크·다른 키).
    Skip,
}

/// 한 키의 버전들(`versions` — `ListObjectVersions` 차례, 새것부터)로 `before`(유닉스 초, 그 시각 포함) 시점에 맞출 일을
/// 고른다. 그 시점의 상태는 `before` 이하의 가장 새 버전(지우기 표식 포함)이다 — 그때 이미 지운 키는 되살리지 않는다.
/// 시각이 같으면 앞에 둔 것이 새것이다.
pub fn plan(versions: &[ObjectVersion], before: u64) -> RecoverAction {
    let mut sorted: Vec<&ObjectVersion> = versions.iter().collect();
    sorted.sort_by_key(|v| std::cmp::Reverse(v.modified));
    let Some(latest) = sorted
        .iter()
        .find(|v| v.is_latest)
        .or_else(|| sorted.first())
    else {
        return RecoverAction::Skip;
    };
    match sorted.iter().find(|v| v.modified <= before) {
        Some(then) if !then.delete_marker => {
            if then.version_id == latest.version_id {
                RecoverAction::Keep
            } else {
                RecoverAction::Restore(then.version_id.clone())
            }
        }
        // 그 시점에 없던 키
        _ if latest.delete_marker => RecoverAction::Skip,
        _ if hideable(&latest.key) => RecoverAction::Hide,
        _ => RecoverAction::Skip,
    }
}

/// 되돌리기 요청(`POST /backup-stores/{key}/actions/recover`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RecoverRequest {
    /// 이 시각(유닉스 초, 포함)의 상태로 되돌린다.
    pub before: u64,
    /// 바꾸지 않고 셈만 한다.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub dry_run: bool,
}

/// 표본 키 하나에 한(할) 일
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum RecoverStep {
    Restore,
    Hide,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RecoverSample {
    pub key: String,
    pub action: RecoverStep,
}

/// 되돌리기 결과(Task 결과 — dry_run이면 할 일)
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct RecoverSummary {
    /// 본 키 수
    pub keys: u64,
    /// 옛 버전을 현재로 복사한(할) 키 수
    pub restore: u64,
    /// 지우기 표식으로 가린(가릴) 키 수
    pub hide: u64,
    /// 처음 [`SAMPLE_KEYS`]개의 바뀐(바뀔) 키
    pub sample: Vec<RecoverSample>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// 되돌리기 Task 하나의 결과(`BackupStoreStatus.last_recover` — Task에는 결과 칸이 없어 GC·검증처럼 저장소 상태에 둔다)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RecoverResult {
    pub task: Uuid,
    /// 되돌린(되돌릴) 시점(유닉스 초)
    pub before: u64,
    /// 미리 보기였다(저장소를 바꾸지 않음).
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub dry_run: bool,
    pub started_at: u64,
    pub finished_at: u64,
    pub summary: RecoverSummary,
    /// 되살린 매니페스트로 새로 만든 Backup 수
    #[serde(default)]
    pub backups_created: u64,
    /// 매니페스트가 없어져 `failed`로 둔 Backup 수
    #[serde(default)]
    pub backups_failed: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
}

impl RecoverSummary {
    /// 키 하나의 일을 센다.
    pub fn record(&mut self, key: &str, action: &RecoverAction) {
        self.keys += 1;
        let step = match action {
            RecoverAction::Restore(_) => {
                self.restore += 1;
                RecoverStep::Restore
            }
            RecoverAction::Hide => {
                self.hide += 1;
                RecoverStep::Hide
            }
            RecoverAction::Keep | RecoverAction::Skip => return,
        };
        if self.sample.len() < SAMPLE_KEYS {
            self.sample.push(RecoverSample {
                key: key.to_string(),
                action: step,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEFORE: u64 = 1000;

    fn v(key: &str, id: &str, modified: u64, latest: bool, marker: bool) -> ObjectVersion {
        ObjectVersion {
            key: key.into(),
            version_id: id.into(),
            modified,
            is_latest: latest,
            delete_marker: marker,
        }
    }

    const M: &str = "snapshots/vm/b1/index.json";

    #[test]
    fn untouched_keys_are_kept() {
        assert_eq!(
            plan(&[v(M, "1", 900, true, false)], BEFORE),
            RecoverAction::Keep
        );
        // `before`와 같은 시각은 그 시점에 든다.
        assert_eq!(
            plan(&[v(M, "1", BEFORE, true, false)], BEFORE),
            RecoverAction::Keep
        );
        assert_eq!(plan(&[], BEFORE), RecoverAction::Skip);
    }

    #[test]
    fn deleted_or_overwritten_keys_get_the_old_version_back() {
        // 지움(a — 지우기 표식)
        let deleted = [v(M, "d", 1100, true, true), v(M, "1", 900, false, false)];
        assert_eq!(plan(&deleted, BEFORE), RecoverAction::Restore("1".into()));
        // 덮어씀(a — 뒤 버전), 여러 번 바뀌었으면 그 시점의 가장 새 버전
        let overwritten = [
            v(M, "3", 1200, true, false),
            v(M, "2", 950, false, false),
            v(M, "1", 900, false, false),
        ];
        assert_eq!(
            plan(&overwritten, BEFORE),
            RecoverAction::Restore("2".into())
        );
        // 청크도 되살린다.
        let chunk = [
            v("chunks/ab/cd", "d", 1100, true, true),
            v("chunks/ab/cd", "1", 10, false, false),
        ];
        assert_eq!(plan(&chunk, BEFORE), RecoverAction::Restore("1".into()));
        // 차례가 섞여 와도 시각으로 고르고, `is_latest`가 없으면 가장 새것이 지금 버전이다.
        let shuffled = [v(M, "1", 900, false, false), v(M, "d", 1100, false, true)];
        assert_eq!(plan(&shuffled, BEFORE), RecoverAction::Restore("1".into()));
    }

    #[test]
    fn keys_born_after_are_hidden_only_for_metadata() {
        for key in [M, "keys/ab:cd.json", "store.json"] {
            assert_eq!(
                plan(&[v(key, "1", 1100, true, false)], BEFORE),
                RecoverAction::Hide
            );
        }
        for key in ["chunks/ab/cd", "owner.json", "bad/x.5", "store.json.bak"] {
            assert_eq!(
                plan(&[v(key, "1", 1100, true, false)], BEFORE),
                RecoverAction::Skip
            );
        }
        // 그 뒤에 생겨 이미 지운 키는 그대로
        let gone = [v(M, "d", 1200, true, true), v(M, "1", 1100, false, false)];
        assert_eq!(plan(&gone, BEFORE), RecoverAction::Skip);
    }

    #[test]
    fn keys_deleted_before_the_point_stay_deleted() {
        // 그 시점에 이미 지운 키(보존 규칙·GC)는 되살리지 않는다.
        let pruned = [v(M, "d", 950, true, true), v(M, "1", 900, false, false)];
        assert_eq!(plan(&pruned, BEFORE), RecoverAction::Skip);
        // 그 시점에 지웠고 뒤에 공격자가 다시 썼으면 가린다.
        let rewritten = [
            v(M, "2", 1100, true, false),
            v(M, "d", 950, false, true),
            v(M, "1", 900, false, false),
        ];
        assert_eq!(plan(&rewritten, BEFORE), RecoverAction::Hide);
        // 시각이 같으면 앞에 둔 것이 새것이다.
        let tie = [v(M, "d", 900, true, true), v(M, "1", 900, false, false)];
        assert_eq!(plan(&tie, BEFORE), RecoverAction::Skip);
    }

    #[test]
    fn summary_counts_and_samples_twenty() {
        let mut s = RecoverSummary::default();
        for i in 0..30 {
            s.record(&format!("chunks/{i}"), &RecoverAction::Restore("1".into()));
        }
        s.record(M, &RecoverAction::Hide);
        s.record(M, &RecoverAction::Keep);
        s.record(M, &RecoverAction::Skip);
        assert_eq!((s.keys, s.restore, s.hide), (33, 30, 1));
        assert_eq!(s.sample.len(), SAMPLE_KEYS);
        assert_eq!(s.sample[0].key, "chunks/0");
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(
            json["sample"][0],
            serde_json::json!({"key": "chunks/0", "action": "restore"})
        );
        assert_eq!(serde_json::from_value::<RecoverSummary>(json).unwrap(), s);
    }

    #[test]
    fn results_round_trip_and_omit_empty_fields() {
        let r = RecoverResult {
            task: Uuid::nil(),
            before: 5,
            dry_run: false,
            started_at: 6,
            finished_at: 7,
            summary: RecoverSummary::default(),
            backups_created: 1,
            backups_failed: 0,
            error: None,
        };
        let json = serde_json::to_value(&r).unwrap();
        assert!(json.get("dry_run").is_none() && json.get("error").is_none());
        assert_eq!(json["summary"]["keys"], 0);
        assert_eq!(serde_json::from_value::<RecoverResult>(json).unwrap(), r);
    }

    #[test]
    fn requests_default_to_a_real_run() {
        let r: RecoverRequest = serde_json::from_value(serde_json::json!({"before": 5})).unwrap();
        assert_eq!(
            r,
            RecoverRequest {
                before: 5,
                dry_run: false
            }
        );
        assert!(
            serde_json::from_value::<RecoverRequest>(serde_json::json!({"before": 5, "x": 1}))
                .is_err()
        );
    }
}
