//! 자동 스토리지 균형(계획 192, 기능 `storage-balance`): 서로 대신할 수 있다고 묶은 풀 사이에서, 가득 차기 전에 디스크를 옮길 곳을
//! 정한다. 설정(`storage_balance`)과 리더가 내는 상태(`GET /storage-balance`)의 모양. 셈은 orbivisor-api `storage_balance`가 한다.
//! 설계 `2026-12-30-plan192-storage-balance-design.md`.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::resource::validate_name;
use crate::settings::PlacementMode;

/// 사용률 문턱(%)의 기본값과 범위
pub const DEFAULT_THRESHOLD: u8 = 80;
pub const MIN_THRESHOLD: u8 = 50;
pub const MAX_THRESHOLD: u8 = 95;
/// 가득 차기 전에 볼 날 수의 기본값과 최댓값(0이면 보지 않는다)
pub const DEFAULT_DAYS: u8 = 14;
pub const MAX_DAYS: u8 = 90;
/// 묶음 수와 묶음 하나의 풀 수
pub const MAX_GROUPS: usize = 32;
pub const MAX_GROUP_POOLS: usize = 32;

/// 스토리지 균형 설정. 묶음이 없으면 아무 일도 하지 않는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct StorageBalanceSettings {
    /// `off`, `recommend`(추천만, 기본), `auto`(스스로 옮김)
    #[serde(default, skip_serializing_if = "is_default")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub mode: PlacementMode,
    /// 풀 사용률이 이것(%) 이상이면 옮길 디스크를 찾는다(50~95).
    #[serde(
        default = "default_threshold",
        skip_serializing_if = "is_default_threshold"
    )]
    #[cfg_attr(feature = "openapi", schema(default = 80, minimum = 50, maximum = 95))]
    pub threshold: u8,
    /// 풀이 이 날 수 안에 가득 찰 것 같으면 옮길 디스크를 찾는다(0~90, 0이면 사용률만 본다).
    #[serde(default = "default_days", skip_serializing_if = "is_default_days")]
    #[cfg_attr(feature = "openapi", schema(default = 14, minimum = 0, maximum = 90))]
    pub days: u8,
    /// 서로 대신할 수 있는 풀의 묶음
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub groups: Vec<StorageBalanceGroup>,
}

/// 서로 대신할 수 있는 풀(성능과 안전이 같다고 관리자가 정한 것)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct StorageBalanceGroup {
    pub name: String,
    /// 풀 이름(둘 이상). 풀 하나는 묶음 하나에만 든다.
    pub pools: Vec<String>,
}

fn default_threshold() -> u8 {
    DEFAULT_THRESHOLD
}

fn is_default_threshold(n: &u8) -> bool {
    *n == DEFAULT_THRESHOLD
}

fn default_days() -> u8 {
    DEFAULT_DAYS
}

fn is_default_days(n: &u8) -> bool {
    *n == DEFAULT_DAYS
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

impl Default for StorageBalanceSettings {
    fn default() -> Self {
        Self {
            mode: PlacementMode::default(),
            threshold: DEFAULT_THRESHOLD,
            days: DEFAULT_DAYS,
            groups: Vec::new(),
        }
    }
}

impl StorageBalanceSettings {
    /// 범위, 묶음 이름, 풀이 묶음 하나에만 드는지. 풀이 있는지는 API가 본다.
    pub fn check(&self) -> Result<(), String> {
        if !(MIN_THRESHOLD..=MAX_THRESHOLD).contains(&self.threshold) {
            return Err(format!(
                "storage_balance.threshold must be between {MIN_THRESHOLD} and {MAX_THRESHOLD} (got {})",
                self.threshold
            ));
        }
        if self.days > MAX_DAYS {
            return Err(format!(
                "storage_balance.days must be between 0 and {MAX_DAYS} (got {})",
                self.days
            ));
        }
        if self.groups.len() > MAX_GROUPS {
            return Err(format!(
                "storage_balance.groups can have at most {MAX_GROUPS} groups"
            ));
        }
        let (mut names, mut pools) = (BTreeSet::new(), BTreeSet::new());
        for g in &self.groups {
            validate_name(&g.name).map_err(|e| format!("storage_balance.groups: {e}"))?;
            if !names.insert(&g.name) {
                return Err(format!(
                    "storage_balance.groups: two groups are named {:?}",
                    g.name
                ));
            }
            if !(2..=MAX_GROUP_POOLS).contains(&g.pools.len()) {
                return Err(format!(
                    "storage_balance.groups: group {:?} must have 2 to {MAX_GROUP_POOLS} storage pools",
                    g.name
                ));
            }
            for p in &g.pools {
                if !pools.insert(p) {
                    return Err(format!(
                        "storage_balance.groups: storage pool {p:?} is listed twice; a pool belongs to one group"
                    ));
                }
            }
        }
        Ok(())
    }
}

/// 스토리지 균형의 상태(`GET /storage-balance`): 리더의 마지막 회차. 리더가 만들고 다른 노드는 노드 사이 RPC(`ReadPlacement`)로
/// 읽는다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StorageBalanceStatus {
    pub settings: StorageBalanceSettings,
    /// 마지막 회차(유닉스 초)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub last_run: Option<u64>,
    /// 다음 회차(유닉스 초)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub next_run: Option<u64>,
    /// `auto`인데 스스로 옮기지 않는 까닭(추천은 그대로 낸다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub paused: Option<StorageBalancePause>,
    /// 마지막 회차가 용량 예측을 읽었다. 거짓이면 사용률만 보았다.
    #[serde(default)]
    pub forecast: bool,
    pub groups: Vec<StorageBalanceGroupView>,
    /// 추천한 이동
    pub moves: Vec<StorageMove>,
    /// 요청자가 볼 수 없는 볼륨이나 풀이라 `moves`에서 뺀 수. API가 요청자마다 채운다.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub hidden_moves: u32,
}

/// 스스로 옮기지 않는 까닭
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StorageBalancePause {
    pub code: StorageBalancePauseCode,
    /// 노드 이름(`upgrading`이면 없다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub node: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum StorageBalancePauseCode {
    /// 클러스터 업그레이드가 끝나지 않았다.
    Upgrading,
    /// 유지보수 중인 노드가 있다.
    Maintenance,
    /// 꺼지는 노드가 있다.
    ShuttingDown,
}

/// 묶음 하나의 자리들
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StorageBalanceGroupView {
    pub name: String,
    /// 풀 이름·노드 순
    pub places: Vec<StoragePlace>,
}

/// 풀의 자리 하나: 공유 풀은 하나, 로컬 풀은 노드마다
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StoragePlace {
    pub pool: Uuid,
    pub pool_name: String,
    /// 로컬 풀의 노드 이름
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub node: Option<String>,
    /// 풀을 쓸 수 있는 온라인 노드가 없으면 거짓(크기는 0)
    pub ready: bool,
    pub total_bytes: u64,
    /// 사용(파일 시스템 전체, 진행 중인 이동은 이미 옮긴 것으로 센다)
    pub used_bytes: u64,
    /// 추천을 모두 옮긴 뒤의 사용
    pub after_bytes: u64,
    /// 하루 증가(이웃한 날 차이의 중앙값). 자료가 14일보다 적으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub growth_per_day: Option<u64>,
    /// 지금 속도로 가득 차기까지의 날 수. 늘지 않거나 모르면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub full_in_days: Option<u32>,
    /// 디스크를 옮겨야 하는 까닭. 없으면 넉넉하다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub reason: Option<StoragePressure>,
    /// 추천을 모두 옮겨도 더 비워야 하는 크기
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub short_bytes: u64,
    /// 옮길 수 있는 디스크가 있는데 받을 자리가 없다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub no_room: bool,
    /// 옮길 수 없는 디스크를 까닭마다(넘치는 자리에만)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub blocked: Vec<StorageBlocked>,
}

/// 디스크를 옮겨야 하는 까닭
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum StoragePressure {
    /// 사용률이 문턱 이상
    High,
    /// `days`일 안에 가득 찬다.
    Filling,
}

/// 옮길 수 없는 디스크의 수와 크기(이름은 싣지 않는다 — 볼 수 없는 볼륨일 수 있다)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StorageBlocked {
    pub reason: StorageBlock,
    pub count: u32,
    pub bytes: u64,
}

/// 디스크를 옮길 수 없는 까닭
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum StorageBlock {
    /// VM 스냅샷이나 볼륨 스냅샷이 있다.
    Snapshots,
    /// 연결 복제의 기반이다.
    Base,
    /// 여러 VM이 함께 쓴다.
    Shared,
    /// ISO
    Iso,
    /// 켜진 컨테이너의 루트
    Container,
    /// VM이 무중단 이중화(FT)다.
    FaultTolerance,
    /// VM을 다른 노드로 복제한다.
    Replication,
    /// 만드는 중이거나 VM·볼륨에 끝나지 않은 작업이 있다.
    Busy,
    /// 24시간 안에 옮겼거나 옮기다 실패했다.
    Recent,
    /// 그 밖(이동 미리보기가 막았다)
    Other,
}

/// 추천한 이동 하나: 붙지 않은 디스크 하나, 또는 한 VM이 원본 풀에 둔 디스크 모두(VM의 디스크를 여러 풀로 나누지 않게). 적용은
/// 디스크마다 `POST /volumes/{volume}/move`(`pool` = `to_pool`)다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StorageMove {
    /// 옮길 디스크. 이미 옮긴 것은 뺀다.
    pub disks: Vec<StorageMoveDisk>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub vm_name: Option<String>,
    pub from_pool: String,
    pub to_pool: String,
    /// 복사할 노드
    pub node: String,
    /// 켜진 VM의 디스크다(멈추지 않고 옮긴다).
    pub live: bool,
    /// 옮기면 VM의 디스크가 더 많은 풀로 나뉜다. `auto`도 스스로 시작하지 않는다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub splits_vm: bool,
    /// 선언형(적용 묶음·Terraform)이 관리하는 디스크가 있다. 옮기면 매니페스트의 `pool`도 고쳐야 하므로 `auto`도 스스로 시작하지
    /// 않는다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub declared: bool,
    /// 두 자리의 사용률(0.1 % 단위) — 이 이동 앞과 뒤(앞의 추천은 옮긴 것으로 센다)
    pub from_before: u16,
    pub from_after: u16,
    pub to_before: u16,
    pub to_after: u16,
}

/// 옮길 디스크
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StorageMoveDisk {
    pub volume: Uuid,
    pub name: String,
    /// 복사할 크기
    pub bytes: u64,
    /// 이 볼륨을 옮기고 있는 Task
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub task: Option<Uuid>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(name: &str, pools: &[&str]) -> StorageBalanceGroup {
        StorageBalanceGroup {
            name: name.into(),
            pools: pools.iter().map(|p| p.to_string()).collect(),
        }
    }

    /// 기본값은 쓰지 않고, 빈 객체는 기본값이다.
    #[test]
    fn defaults_are_not_written() {
        let d = StorageBalanceSettings::default();
        assert_eq!(
            (d.mode, d.threshold, d.days),
            (PlacementMode::Recommend, 80, 14)
        );
        assert_eq!(serde_json::to_value(&d).unwrap(), serde_json::json!({}));
        assert_eq!(
            serde_json::from_str::<StorageBalanceSettings>("{}").unwrap(),
            d
        );
        assert!(serde_json::from_str::<StorageBalanceSettings>(r#"{"x":1}"#).is_err());
        let s = StorageBalanceSettings {
            mode: PlacementMode::Auto,
            threshold: 90,
            days: 0,
            groups: vec![group("ssd", &["a", "b"])],
        };
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"mode": "auto", "threshold": 90, "days": 0,
                "groups": [{"name": "ssd", "pools": ["a", "b"]}]})
        );
        assert_eq!(
            serde_json::from_value::<StorageBalanceSettings>(json).unwrap(),
            s
        );
    }

    #[test]
    fn check_refuses_bad_ranges_and_groups() {
        let ok = StorageBalanceSettings {
            groups: vec![group("ssd", &["a", "b"]), group("hdd", &["c", "d"])],
            ..Default::default()
        };
        assert_eq!(ok.check(), Ok(()));
        let with = |f: &dyn Fn(&mut StorageBalanceSettings)| {
            let mut s = ok.clone();
            f(&mut s);
            s.check().unwrap_err()
        };
        assert!(with(&|s| s.threshold = 49).contains("between 50 and 95"));
        assert!(with(&|s| s.threshold = 96).contains("between 50 and 95"));
        assert!(with(&|s| s.days = 91).contains("between 0 and 90"));
        assert!(with(&|s| s.groups[1].name = "ssd".into()).contains("two groups"));
        assert!(with(&|s| s.groups[1].name = "no good".into()).contains("groups"));
        assert!(with(&|s| s.groups[1].pools = vec!["c".into()]).contains("2 to 32"));
        assert!(with(&|s| s.groups[1].pools = vec!["c".into(), "a".into()]).contains("twice"));
        assert!(with(&|s| s.groups[1].pools = vec!["c".into(), "c".into()]).contains("twice"));
        assert!(
            with(&|s| s.groups = (0..33)
                .map(|i| group(&format!("g{i}"), &[&format!("a{i}"), &format!("b{i}")]))
                .collect())
            .contains("at most 32")
        );
    }
}
