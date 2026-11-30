//! 의심 백업 탐지(계획 78 설계 §5). 게스트 안 랜섬웨어가 디스크를 암호화하면 다음 저장소 백업은 한꺼번에 많이 바뀌고
//! 새 데이터가 거의 눌리지 않는다. 저장소 백업 하나의 바뀐 비율(`new_raw_bytes / logical_bytes`)과 압축률
//! (`new_bytes / new_raw_bytes`)을 같은 VM·같은 저장소의 앞선 깨끗한 백업들의 중앙값과 견준다. 풀 백업(qcow2)은 보지
//! 않는다. 문턱은 상수다(설정 없음 — 첫판).

use serde::{Deserialize, Serialize};

use crate::backup::StoreBackupStats;

/// 기준으로 보는 앞선 백업 수(가장 최근 것부터)
pub const HISTORY: usize = 10;

/// 기준에 있어야 하는 앞선 백업 수. 모자라면 판정하지 않는다.
pub const MIN_HISTORY: usize = 3;

/// 새 청크의 누르기 전 바이트가 이보다 적으면 압축률을 보지 않는다(작은 표본은 흔들린다).
pub const MIN_RATIO_BYTES: u64 = 1 << 20;

/// 바뀐 비율이 기준의 이 배 이상이어야 의심이다.
pub const CHANGE_FACTOR: f64 = 3.0;

/// 바뀐 비율이 적어도 이만큼은 되어야 의심이다(디스크의 10%).
pub const MIN_CHANGE: f64 = 0.10;

/// 새 데이터의 압축률이 이 이상이면(거의 눌리지 않음) 의심이다.
pub const INCOMPRESSIBLE_RATIO: f64 = 0.90;

/// 기준 압축률이 이보다 크면(원래 잘 눌리지 않는 VM — 미디어·암호화된 DB) 판정하지 않는다.
pub const MAX_BASELINE_RATIO: f64 = 0.80;

/// 저장소 백업 하나의 신호
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    /// 바뀐 비율(`new_raw_bytes / logical_bytes`, 0~1)
    pub change: f64,
    /// 압축률(`new_bytes / new_raw_bytes`). 새 청크가 [`MIN_RATIO_BYTES`] 미만이면 없다.
    pub ratio: Option<f64>,
}

impl Sample {
    /// 저장소 백업의 통계로 센다. 디스크 크기가 0이거나 새 청크를 올렸는데 누르기 전 바이트가 없으면(옛 노드가 만든
    /// 백업 — `new_raw_bytes`를 세지 않았다) 없다.
    pub fn from_stats(s: &StoreBackupStats) -> Option<Self> {
        if s.logical_bytes == 0 || (s.new_chunks > 0 && s.new_raw_bytes == 0) {
            return None;
        }
        let change = (s.new_raw_bytes as f64 / s.logical_bytes as f64).min(1.0);
        let ratio = (s.new_raw_bytes >= MIN_RATIO_BYTES)
            .then(|| s.new_bytes as f64 / s.new_raw_bytes as f64);
        Some(Self { change, ratio })
    }
}

/// 의심으로 본 신호와 기준
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Signals {
    pub change: f64,
    pub ratio: f64,
    pub baseline_change: f64,
    pub baseline_ratio: f64,
}

impl Signals {
    /// 사람이 읽는 까닭(예: `62% of the disk changed (usual 3%) and new data does not compress (0.99, usual 0.41)`)
    pub fn reason(&self) -> String {
        format!(
            "{} of the disk changed (usual {}) and new data does not compress ({:.2}, usual {:.2})",
            percent(self.change),
            percent(self.baseline_change),
            self.ratio,
            self.baseline_ratio
        )
    }

    /// `at`(유닉스 초)에 판정한 결과로 [`Suspicion`]을 만든다.
    pub fn into_suspicion(self, at: u64) -> Suspicion {
        Suspicion {
            at,
            change: self.change,
            ratio: self.ratio,
            baseline_change: self.baseline_change,
            baseline_ratio: self.baseline_ratio,
            reason: self.reason(),
            dismissed_by: None,
            dismissed_at: None,
        }
    }
}

/// 백분율: 1% 이상은 정수, 그 아래는 소수 한 자리
fn percent(v: f64) -> String {
    let p = v * 100.0;
    if p >= 1.0 {
        format!("{p:.0}%")
    } else {
        format!("{p:.1}%")
    }
}

/// [`assess`]의 판정
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Assessment {
    /// 평소와 같다(또는 새 데이터가 적어 압축률을 볼 수 없다).
    Clean,
    /// 바뀐 양과 압축률이 평소와 크게 다르다.
    Suspicious(Signals),
    /// 기준이 될 앞선 백업이 [`MIN_HISTORY`]개보다 적다.
    InsufficientHistory,
    /// 원래 잘 눌리지 않는 VM이라 판정하지 않는다.
    NotAssessed,
}

impl Assessment {
    /// 결과 문구·Task 결과에 쓰는 이름
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Suspicious(_) => "suspicious",
            Self::InsufficientHistory => "insufficient_history",
            Self::NotAssessed => "not_assessed",
        }
    }
}

/// 중앙값(짝수 개면 가운데 둘의 평균). 비면 없다.
fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let mid = v.len() / 2;
    Some(if v.len().is_multiple_of(2) {
        (v[mid - 1] + v[mid]) / 2.0
    } else {
        v[mid]
    })
}

/// 백업 `current`를 판정한다. `history`는 같은 VM·같은 저장소의 앞선 `ready` 백업 가운데 의심이 아닌 것(또는 오탐으로
/// 표시한 것)을 오래된 것부터 둔 것이고, 그 가운데 마지막 [`HISTORY`]개를 기준으로 본다. 바뀐 비율의 기준은 그 중앙값,
/// 압축률의 기준은 압축률을 잰 백업들의 중앙값이다 — 둘 다 [`MIN_HISTORY`]개 이상이어야 판정한다.
///
/// 의심 = 바뀐 비율 ≥ max(3 × 기준, 0.10) **그리고** 압축률 ≥ 0.90 **그리고** 기준 압축률 ≤ 0.80.
pub fn assess(history: &[Sample], current: Sample) -> Assessment {
    let recent = &history[history.len().saturating_sub(HISTORY)..];
    let ratios: Vec<f64> = recent.iter().filter_map(|s| s.ratio).collect();
    if recent.len() < MIN_HISTORY || ratios.len() < MIN_HISTORY {
        return Assessment::InsufficientHistory;
    }
    let baseline_change = median(recent.iter().map(|s| s.change).collect()).unwrap_or(0.0);
    let baseline_ratio = median(ratios).unwrap_or(1.0);
    if baseline_ratio > MAX_BASELINE_RATIO {
        return Assessment::NotAssessed;
    }
    let Some(ratio) = current.ratio else {
        return Assessment::Clean;
    };
    if current.change >= (CHANGE_FACTOR * baseline_change).max(MIN_CHANGE)
        && ratio >= INCOMPRESSIBLE_RATIO
    {
        Assessment::Suspicious(Signals {
            change: current.change,
            ratio,
            baseline_change,
            baseline_ratio,
        })
    } else {
        Assessment::Clean
    }
}

/// 백업 하나의 의심 판정(계획 78 §5.2, `BackupStatus.suspicion`)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct Suspicion {
    /// 판정한 시각(유닉스 초)
    pub at: u64,
    /// 바뀐 비율(0~1)
    pub change: f64,
    /// 새 데이터의 압축률
    pub ratio: f64,
    /// 앞선 깨끗한 백업들의 바뀐 비율 중앙값
    pub baseline_change: f64,
    /// 앞선 깨끗한 백업들의 압축률 중앙값
    pub baseline_ratio: f64,
    /// 사람이 읽는 까닭
    pub reason: String,
    /// 오탐으로 표시한 사용자. 없으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub dismissed_by: Option<String>,
    /// 오탐으로 표시한 시각(유닉스 초). 없으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub dismissed_at: Option<u64>,
}

/// 값은 늘 유한하다(JSON에는 NaN이 없고 [`assess`]는 유한한 비율만 낸다). `BackupStatus`가 `Eq`라 둔다.
impl Eq for Suspicion {}

impl Suspicion {
    /// 아직 오탐으로 표시하지 않았는지(경보·자동 잠금·기준에서 뺌)
    pub fn is_active(&self) -> bool {
        self.dismissed_at.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;
    const GIB: u64 = 1 << 30;

    fn s(change: f64, ratio: f64) -> Sample {
        Sample {
            change,
            ratio: Some(ratio),
        }
    }

    fn calm() -> Vec<Sample> {
        vec![s(0.02, 0.40), s(0.03, 0.41), s(0.04, 0.45)]
    }

    #[test]
    fn samples_from_stats() {
        let stats = StoreBackupStats {
            logical_bytes: 10 * GIB,
            new_chunks: 100,
            new_bytes: 205 * MIB,
            new_raw_bytes: 500 * MIB,
            ..Default::default()
        };
        let got = Sample::from_stats(&stats).unwrap();
        assert!((got.change - 500.0 / 10240.0).abs() < 1e-9);
        assert!((got.ratio.unwrap() - 0.41).abs() < 1e-9);
        // 새 청크 1 MiB 미만은 압축률을 보지 않는다(바로 위는 본다).
        let small = StoreBackupStats {
            new_raw_bytes: MIB - 1,
            new_bytes: MIB - 1,
            ..stats
        };
        assert_eq!(Sample::from_stats(&small).unwrap().ratio, None);
        let edge = StoreBackupStats {
            new_raw_bytes: MIB,
            new_bytes: MIB / 2,
            ..stats
        };
        assert_eq!(Sample::from_stats(&edge).unwrap().ratio, Some(0.5));
        // 바뀐 것이 없으면 0, 옛 노드가 만든 백업(새 청크는 있는데 누르기 전 바이트가 없음)·빈 디스크는 표본이 아니다.
        let none = StoreBackupStats {
            logical_bytes: GIB,
            ..Default::default()
        };
        assert_eq!(
            Sample::from_stats(&none),
            Some(Sample {
                change: 0.0,
                ratio: None
            })
        );
        let old = StoreBackupStats {
            new_raw_bytes: 0,
            ..stats
        };
        assert_eq!(Sample::from_stats(&old), None);
        assert_eq!(Sample::from_stats(&StoreBackupStats::default()), None);
    }

    #[test]
    fn ransomware_is_suspicious_with_a_reason() {
        let got = assess(&calm(), s(0.62, 0.99));
        let Assessment::Suspicious(sig) = got else {
            panic!("{got:?}");
        };
        assert_eq!(sig.baseline_change, 0.03);
        assert_eq!(sig.baseline_ratio, 0.41);
        assert_eq!(
            sig.reason(),
            "62% of the disk changed (usual 3%) and new data does not compress (0.99, usual 0.41)"
        );
        assert_eq!(got.kind(), "suspicious");
        let susp = sig.into_suspicion(1_700_000_000);
        assert_eq!(susp.at, 1_700_000_000);
        assert!(susp.is_active());
        // 1% 아래 기준은 소수 한 자리
        let tiny = vec![s(0.004, 0.4); 3];
        let Assessment::Suspicious(sig) = assess(&tiny, s(0.5, 0.95)) else {
            panic!();
        };
        assert!(
            sig.reason()
                .starts_with("50% of the disk changed (usual 0.4%)")
        );
    }

    #[test]
    fn too_little_history_is_not_judged() {
        assert_eq!(assess(&[], s(0.9, 1.0)), Assessment::InsufficientHistory);
        assert_eq!(
            assess(&calm()[..2], s(0.9, 1.0)),
            Assessment::InsufficientHistory
        );
        // 압축률을 잰 백업이 셋보다 적어도 판정하지 않는다.
        let mut h = calm();
        h[0].ratio = None;
        assert_eq!(assess(&h, s(0.9, 1.0)), Assessment::InsufficientHistory);
        assert_eq!(
            Assessment::InsufficientHistory.kind(),
            "insufficient_history"
        );
    }

    #[test]
    fn incompressible_vms_are_not_judged() {
        let media = vec![s(0.02, 0.81); 3];
        assert_eq!(assess(&media, s(0.9, 1.0)), Assessment::NotAssessed);
        assert_eq!(Assessment::NotAssessed.kind(), "not_assessed");
        // 기준 0.80은 판정한다(경계).
        let edge = vec![s(0.02, 0.80); 3];
        assert!(matches!(
            assess(&edge, s(0.9, 1.0)),
            Assessment::Suspicious(_)
        ));
    }

    #[test]
    fn thresholds_are_inclusive() {
        let h = calm(); // 기준 바뀐 비율 0.03 → 문턱 max(0.09, 0.10) = 0.10
        assert!(matches!(
            assess(&h, s(0.10, 0.90)),
            Assessment::Suspicious(_)
        ));
        assert_eq!(assess(&h, s(0.099, 0.99)), Assessment::Clean);
        assert_eq!(assess(&h, s(0.5, 0.899)), Assessment::Clean);
        // 기준이 크면 3배가 문턱이다.
        let busy = vec![s(0.25, 0.4); 3];
        assert_eq!(assess(&busy, s(0.749, 0.99)), Assessment::Clean);
        assert!(matches!(
            assess(&busy, s(0.75, 0.99)),
            Assessment::Suspicious(_)
        ));
        // 새 데이터가 적어 압축률이 없으면 깨끗하다.
        let small = Sample {
            change: 0.5,
            ratio: None,
        };
        assert_eq!(assess(&h, small), Assessment::Clean);
        assert_eq!(Assessment::Clean.kind(), "clean");
    }

    #[test]
    fn baseline_is_the_median_of_the_last_ten() {
        // 오래된 것 셋은 바뀐 비율이 커서 들어가면 기준이 올라가지만, 마지막 열만 본다.
        let mut h = vec![s(0.9, 0.4); 3];
        h.extend(vec![s(0.02, 0.4); 10]);
        let Assessment::Suspicious(sig) = assess(&h, s(0.5, 0.95)) else {
            panic!();
        };
        assert_eq!(sig.baseline_change, 0.02);
        // 짝수 개면 가운데 둘의 평균, 튀는 값 하나는 기준을 끌지 않는다.
        let h = vec![s(0.02, 0.3), s(0.9, 0.5), s(0.04, 0.4), s(0.03, 0.6)];
        let Assessment::Suspicious(sig) = assess(&h, s(0.5, 0.95)) else {
            panic!();
        };
        assert!((sig.baseline_change - 0.035).abs() < 1e-9);
        assert!((sig.baseline_ratio - 0.45).abs() < 1e-9);
        assert_eq!(median(vec![]), None);
    }

    #[test]
    fn suspicion_json_round_trips_and_omits_dismissal() {
        let mut susp = Signals {
            change: 0.62,
            ratio: 0.99,
            baseline_change: 0.03,
            baseline_ratio: 0.41,
        }
        .into_suspicion(10);
        let json = serde_json::to_value(&susp).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "at": 10, "change": 0.62, "ratio": 0.99, "baseline_change": 0.03, "baseline_ratio": 0.41,
                "reason": "62% of the disk changed (usual 3%) and new data does not compress (0.99, usual 0.41)"
            })
        );
        assert_eq!(serde_json::from_value::<Suspicion>(json).unwrap(), susp);
        susp.dismissed_by = Some("admin".into());
        susp.dismissed_at = Some(20);
        assert!(!susp.is_active());
        let json = serde_json::to_value(&susp).unwrap();
        assert_eq!(json["dismissed_by"], "admin");
        assert_eq!(serde_json::from_value::<Suspicion>(json).unwrap(), susp);
    }
}
