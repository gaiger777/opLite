//! S3 저장소의 시점 되돌리기(계획 78 설계 §4.2, Task `backup-store-recover`). 버전 관리를 켠 버킷에서 공격자가 Orbivisor의
//! 키로 지우거나 덮어써도 옛 버전은 남는다. 키마다 `before` 시점의 상태로 돌린다: 그때 있던 버전을 현재로 복사하고
//! (`CopyObject ?versionId` — `DeleteObjectVersion` 권한이 들지 않는다), 그 뒤에 생긴 매니페스트·인덱스는 지우기 표식으로
//! 가린다. 청크(`chunks/`)는 가리지 않고 GC에 맡긴다. 이 클러스터의 Backup 리소스가 가진 스냅샷은 가리지 않는다
//! (리뷰 1 — [`snapshot_backup`]로 골라 Task가 거른다).

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// dry_run 결과에 담는 키 수의 한도
pub const SAMPLE_KEYS: usize = 20;

/// 그 뒤에 생겼으면 지우기 표식으로 가리는 키(저장소 접두사 아래): 매니페스트·인덱스, 저장소 정보. 키 보관(`keys/`)은
/// 옛 버전을 되살리기만 하고 가리지 않는다(리뷰 1 — 그 뒤에 더한 escrow를 지우면 저장소를 못 열 수 있다).
fn hideable(key: &str) -> bool {
    key.starts_with("snapshots/") || key == "store.json"
}

/// 스냅샷 키 `snapshots/<vm>/<backup id>/…`의 backup id(아니면 없음)
pub fn snapshot_backup(key: &str) -> Option<Uuid> {
    let rest = key.strip_prefix("snapshots/")?;
    let mut it = rest.splitn(3, '/');
    let _vm = it.next()?;
    let backup = Uuid::parse_str(it.next()?).ok()?;
    it.next().filter(|n| !n.is_empty())?;
    Some(backup)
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
    /// 내용의 ETag(따옴표 없이). 지우기 표식이나 모르면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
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

/// 새것부터(시각이 같으면 지금 버전을 앞에, 그 밖에는 받은 차례)
fn newest_first(versions: &[ObjectVersion]) -> Vec<&ObjectVersion> {
    let mut sorted: Vec<&ObjectVersion> = versions.iter().collect();
    sorted.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| b.is_latest.cmp(&a.is_latest))
    });
    sorted
}

/// 한 키의 버전들(`versions` — 차례는 상관없다, 시각이 같으면 지금 버전, 그다음 앞에 둔 것이 새것)로 `before`(유닉스 초, 그 시각 포함)
/// 시점에 맞출 일을 고른다. 그 시점의 상태는 `before` 이하의 가장 새 버전(지우기 표식 포함)이다 — 그때 이미 지운 키는
/// 되살리지 않는다. 멱등이다(리뷰 1 I1): 지금 버전이 지우기 표식이 아니고 그 시점의 버전과 같은 버전이거나 ETag가 같거나
/// 청크(키가 곧 내용의 해시)면 그대로 둔다 — 다시 해도 또 복사하지 않는다.
pub fn plan(versions: &[ObjectVersion], before: u64) -> RecoverAction {
    let sorted = newest_first(versions);
    let Some(latest) = sorted
        .iter()
        .find(|v| v.is_latest)
        .or_else(|| sorted.first())
    else {
        return RecoverAction::Skip;
    };
    match sorted.iter().find(|v| v.modified <= before) {
        Some(then) if !then.delete_marker => {
            let same = then.version_id == latest.version_id
                || (then.etag.is_some() && then.etag == latest.etag);
            if !latest.delete_marker && same {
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

/// 할 일을 한 뒤 키가 (지우기 표식이 아닌) 지금 버전을 가지는가 — 미리 보기가 사라질 매니페스트를 센다.
pub fn present_after(versions: &[ObjectVersion], action: &RecoverAction) -> bool {
    match action {
        RecoverAction::Restore(_) => true,
        RecoverAction::Hide => false,
        RecoverAction::Keep | RecoverAction::Skip => {
            let sorted = newest_first(versions);
            sorted
                .iter()
                .find(|v| v.is_latest)
                .or_else(|| sorted.first())
                .is_some_and(|v| !v.delete_marker)
        }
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
    /// 그 시점 뒤에 생겼지만 이 클러스터의 Backup 리소스가 가진 스냅샷이라 가리지 않은(않을) 키 수(리뷰 1). 리뷰 1의 세 칸은
    /// 늘 쓴다(웹 타입이 늘 있는 칸으로 본다) — 옛 결과 JSON은 기본값으로 읽는다.
    #[serde(default)]
    pub skipped_owned: u64,
    /// `failed`였다가 매니페스트가 돌아와 `ready`로 되살린 Backup 이름(미리 보기에서는 비어 있다)
    #[serde(default)]
    pub backups_revived: Vec<String>,
    /// 되돌린 뒤 저장소에 매니페스트가 없을 `ready` Backup 이름(미리 보기에서도 셈). 잠긴 Backup은 `failed`로 만들지 않고
    /// `status.error`만 적는다.
    #[serde(default)]
    pub backups_missing: Vec<String>,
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
            etag: (!marker).then(|| format!("e{id}")),
        }
    }

    /// 내용(ETag)이 `etag`인 버전
    fn ve(key: &str, id: &str, modified: u64, latest: bool, etag: &str) -> ObjectVersion {
        ObjectVersion {
            etag: Some(etag.into()),
            ..v(key, id, modified, latest, false)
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
        for key in [M, "store.json"] {
            assert_eq!(
                plan(&[v(key, "1", 1100, true, false)], BEFORE),
                RecoverAction::Hide
            );
        }
        // 키 보관은 되살리기만 한다(리뷰 1).
        for key in [
            "chunks/ab/cd",
            "owner.json",
            "bad/x.5",
            "store.json.bak",
            "keys/ab:cd.json",
        ] {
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

    /// 리뷰 1 I1: 두 번 되돌려도 두 번째는 복사하지 않는다.
    #[test]
    fn plans_are_idempotent() {
        // 되살린 버전(새 버전 id, 같은 내용)
        let restored = [
            ve(M, "3", 1300, true, "e1"),
            v(M, "d", 1100, false, true),
            ve(M, "1", 900, false, "e1"),
        ];
        assert_eq!(plan(&restored, BEFORE), RecoverAction::Keep);
        // 내용이 다르면 다시 되살린다.
        let changed = [ve(M, "3", 1300, true, "e9"), ve(M, "1", 900, false, "e1")];
        assert_eq!(plan(&changed, BEFORE), RecoverAction::Restore("1".into()));
        // ETag를 모르면 버전 id로만 본다.
        let mut unknown = changed.clone();
        unknown[0].etag = None;
        unknown[1].etag = None;
        assert_eq!(plan(&unknown, BEFORE), RecoverAction::Restore("1".into()));
        // 청크도 ETag가 같을 때만 그대로다(리뷰 2 S1): 되살린 청크(같은 내용)는 그대로,
        let chunk = [
            ve("chunks/ab/cd", "3", 1300, true, "c1"),
            v("chunks/ab/cd", "d", 1100, false, true),
            ve("chunks/ab/cd", "1", 10, false, "c1"),
        ];
        assert_eq!(plan(&chunk, BEFORE), RecoverAction::Keep);
        // 같은 키에 덮어쓴 암호문(제자리 암호화)은 되살린다.
        let encrypted = [
            ve("chunks/ab/cd", "2", 1100, true, "x9"),
            ve("chunks/ab/cd", "1", 10, false, "c1"),
        ];
        assert_eq!(plan(&encrypted, BEFORE), RecoverAction::Restore("1".into()));
        // ETag를 모르면 다시 복사한다(안전한 쪽).
        let mut unknown = chunk.clone();
        unknown[0].etag = None;
        assert_eq!(plan(&unknown, BEFORE), RecoverAction::Restore("1".into()));
        // 지금 버전이 지우기 표식이면 ETag가 같아도 되살린다.
        let marker = [v(M, "d", 1100, true, true), ve(M, "1", 900, false, "e1")];
        assert_eq!(plan(&marker, BEFORE), RecoverAction::Restore("1".into()));
    }

    #[test]
    fn snapshot_keys_name_their_backup() {
        let id = Uuid::now_v7();
        let vm = Uuid::now_v7();
        assert_eq!(
            snapshot_backup(&format!("snapshots/{vm}/{id}/index.json")),
            Some(id)
        );
        assert_eq!(
            snapshot_backup(&format!("snapshots/{vm}/{id}/disk0.fidx")),
            Some(id)
        );
        assert_eq!(snapshot_backup(&format!("snapshots/{vm}/{id}/")), None);
        assert_eq!(
            snapshot_backup(&format!("snapshots/{vm}/x/index.json")),
            None
        );
        assert_eq!(snapshot_backup(&format!("chunks/{id}/{id}/a")), None);
        assert_eq!(snapshot_backup("store.json"), None);
    }

    #[test]
    fn present_after_follows_the_action() {
        let live = [v(M, "1", 900, true, false)];
        let gone = [v(M, "d", 1100, true, true), v(M, "1", 900, false, false)];
        assert!(present_after(&live, &RecoverAction::Keep));
        assert!(!present_after(&live, &RecoverAction::Hide));
        assert!(present_after(&gone, &RecoverAction::Restore("1".into())));
        assert!(!present_after(&gone, &RecoverAction::Skip));
        assert!(present_after(&live, &RecoverAction::Skip));
        assert!(!present_after(&[], &RecoverAction::Skip));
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
        // 새 칸은 늘 쓰고, 옛 JSON(칸 없음)은 기본값으로 읽는다.
        assert_eq!(json["skipped_owned"], 0);
        assert_eq!(json["backups_missing"], serde_json::json!([]));
        let old: RecoverSummary = serde_json::from_value(
            serde_json::json!({"keys": 1, "restore": 0, "hide": 0, "sample": []}),
        )
        .unwrap();
        assert!(old.backups_revived.is_empty() && old.skipped_owned == 0);
        s.skipped_owned = 2;
        s.backups_missing = vec!["b3".into()];
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["skipped_owned"], 2);
        assert_eq!(json["backups_missing"], serde_json::json!(["b3"]));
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
