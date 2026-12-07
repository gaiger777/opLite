//! 에너지 설정(계획 93 §7·§9.4): `SettingsSpec.energy`. 탄소(`carbon`, 93-2)와 DPM(`dpm`, 93-4) 두 칸 모두 선택 칸이고, 없으면
//! 쓰지 않아 옛 노드도 설정을 계속 푼다(API는 기능 `power-metrics`·`dpm`이 모두 있을 때만 받는다). 두 단계가 나란히 가므로
//! 먼저 끝난 쪽이 이 파일을 두 칸으로 만들고 다른 쪽은 칸 몸만 채운다(계획 93 "함께 할 수 있는 것").

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::backup_job::Weekday;
use crate::dpm::{DpmSettings, hhmm};
use crate::metrics::Tier;

/// `SettingsSpec.energy`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct EnergySettings {
    /// 탄소 강도·일정·PUE(설계 §7.1 — 93-2가 칸 몸을 채운다). 없으면 탄소는 "모름"이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub carbon: Option<CarbonSettings>,
    /// DPM(설계 §9.4). 없으면 `off`와 기본 문턱이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub dpm: Option<DpmSettings>,
}

impl EnergySettings {
    /// 두 칸 모두 없음 — `SettingsSpec.energy`를 쓰지 않는다.
    pub fn is_empty(&self) -> bool {
        self.carbon.is_none() && self.dpm.is_none()
    }
}

/// 탄소 강도 상한(g CO2e/kWh)
pub const MAX_INTENSITY: u16 = 2000;
/// 주간 일정 줄 수 상한
pub const MAX_SCHEDULE: usize = 64;
/// PUE 범위
pub const PUE_RANGE: std::ops::RangeInclusive<f64> = 1.0..=3.0;

/// `SettingsSpec.energy.carbon`(설계 §7.1): 기본 강도·시간대·주간 일정·PUE. 측정기가 표본마다 [`carbon::intensity_at`]으로 그
/// 순간의 강도를 셈해 기록에 남긴다(§7.2 — 설정을 바꿔도 지난 기록은 그대로).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CarbonSettings {
    /// 기본 강도(g CO2e/kWh, 0~2000) — 일정 줄에 들지 않는 시각에 쓴다.
    #[cfg_attr(
        feature = "openapi",
        schema(minimum = 0, maximum = 2000, example = 424)
    )]
    pub intensity_g_per_kwh: u16,
    /// 일정의 시간대(IANA 이름). 비면 UTC이고 쓰지 않는다.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default, example = "Asia/Seoul"))]
    pub timezone: String,
    /// 주간 일정(최대 64줄, 겹치면 뒤 줄이 이김). 비면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub schedule: Vec<CarbonSchedule>,
    /// PUE(1.0~3.0) — 응답의 kWh·탄소에 곱한다(기록에는 곱하지 않음, §7.3). 없으면 1.0이고 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, minimum = 1.0, maximum = 3.0)
    )]
    pub pue: Option<f64>,
}

/// 값은 늘 유한하다(JSON에는 NaN이 없고 [`CarbonSettings::validate`]가 PUE 범위를 본다). `SettingsSpec`이 `Eq`라 둔다.
impl Eq for CarbonSettings {}

/// 주간 일정 한 줄: `days`에 시작하는 `from`~`until`의 강도(`until`이 `from`보다 이르면 자정을 넘겨 다음 날 `until`까지,
/// `24:00` 받음 — DPM 허용 창과 같은 꼴)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CarbonSchedule {
    pub days: Vec<Weekday>,
    /// `HH:MM`
    #[cfg_attr(feature = "openapi", schema(example = "09:00"))]
    pub from: String,
    /// `HH:MM` 또는 `24:00`
    #[cfg_attr(feature = "openapi", schema(example = "18:00"))]
    pub until: String,
    /// 이 시간의 강도(g CO2e/kWh, 0~2000)
    #[cfg_attr(
        feature = "openapi",
        schema(minimum = 0, maximum = 2000, example = 480)
    )]
    pub intensity_g_per_kwh: u16,
}

/// `CarbonSettings` 검사 오류
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CarbonSettingsError {
    #[error("intensity_g_per_kwh must be between 0 and {MAX_INTENSITY}")]
    Intensity,
    #[error("unknown timezone {0:?}")]
    TimeZone(String),
    #[error("schedule: give at most {MAX_SCHEDULE} rows")]
    Schedule,
    #[error("schedule row {0}: days must be 1-7 different days")]
    Days(usize),
    #[error("schedule row {0}: from and until must be HH:MM (until may be 24:00) and differ")]
    Time(usize),
    #[error("schedule row {0}: intensity_g_per_kwh must be between 0 and {MAX_INTENSITY}")]
    RowIntensity(usize),
    #[error("pue must be between 1.0 and 3.0")]
    Pue,
}

impl CarbonSettings {
    pub fn validate(&self) -> Result<(), CarbonSettingsError> {
        if self.intensity_g_per_kwh > MAX_INTENSITY {
            return Err(CarbonSettingsError::Intensity);
        }
        carbon::zone(&self.timezone)
            .ok_or_else(|| CarbonSettingsError::TimeZone(self.timezone.clone()))?;
        if self.schedule.len() > MAX_SCHEDULE {
            return Err(CarbonSettingsError::Schedule);
        }
        for (i, row) in self.schedule.iter().enumerate() {
            let n = i + 1;
            let days: BTreeSet<_> = row.days.iter().collect();
            if row.days.is_empty() || days.len() != row.days.len() {
                return Err(CarbonSettingsError::Days(n));
            }
            match (hhmm(&row.from, false), hhmm(&row.until, true)) {
                (Some(a), Some(b)) if a != b => {}
                _ => return Err(CarbonSettingsError::Time(n)),
            }
            if row.intensity_g_per_kwh > MAX_INTENSITY {
                return Err(CarbonSettingsError::RowIntensity(n));
            }
        }
        if let Some(pue) = self.pue
            && !PUE_RANGE.contains(&pue)
        {
            return Err(CarbonSettingsError::Pue);
        }
        Ok(())
    }

    /// 응답에 곱할 PUE(없으면 1.0)
    pub fn pue(&self) -> f64 {
        self.pue.unwrap_or(1.0)
    }
}

/// 탄소 강도 셈(설계 §7.1)
pub mod carbon {
    use super::{CarbonSettings, hhmm};
    use crate::dpm::weekday_of;

    /// IANA 시간대(빈 값·`UTC`는 UTC — 계량 `metering::zone`과 같은 규칙). 모르는 이름은 `None`.
    pub(crate) fn zone(tz: &str) -> Option<jiff::tz::TimeZone> {
        if tz.is_empty() || tz == "UTC" {
            return Some(jiff::tz::TimeZone::UTC);
        }
        jiff::tz::TimeZone::get(tz).ok()
    }

    /// `unix_ms` 순간의 탄소 강도(g CO2e/kWh). 설정이 없으면 `None`(모름). 일정 줄은 설정 시간대의 지역 시각으로 보고(일광 절약
    /// 바뀜 포함) 겹치면 뒤 줄이 이기며, 든 줄이 없으면 기본 강도다. 저장된 설정의 시간대를 이 판이 모르면 UTC로 본다.
    pub fn intensity_at(settings: Option<&CarbonSettings>, unix_ms: u64) -> Option<f32> {
        let c = settings?;
        let base = f32::from(c.intensity_g_per_kwh);
        if c.schedule.is_empty() {
            return Some(base);
        }
        let tz = zone(&c.timezone).unwrap_or(jiff::tz::TimeZone::UTC);
        let Ok(ts) = jiff::Timestamp::from_millisecond(i64::try_from(unix_ms).unwrap_or(i64::MAX))
        else {
            return Some(base);
        };
        let z = ts.to_zoned_datetime(tz);
        let minute = u32::from(z.hour().unsigned_abs()) * 60 + u32::from(z.minute().unsigned_abs());
        let today = weekday_of(z.weekday());
        let yesterday = weekday_of(z.weekday().wrapping_sub(1));
        let hit = c.schedule.iter().rev().find(|row| {
            let (Some(from), Some(until)) = (hhmm(&row.from, false), hhmm(&row.until, true)) else {
                return false;
            };
            if from < until {
                row.days.contains(&today) && (from..until).contains(&minute)
            } else {
                // 자정을 넘김: 시작한 날의 `from`부터 다음 날 `until`까지
                (row.days.contains(&today) && minute >= from)
                    || (row.days.contains(&yesterday) && minute < until)
            }
        });
        Some(hit.map_or(base, |row| f32::from(row.intensity_g_per_kwh)))
    }
}

/// 기간 kWh·탄소(설계 §5.2). PUE를 곱한 값이다(기록에는 곱하지 않음 — §7.3).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EnergyTotals {
    /// 값이 있는 칸의 에너지(kWh, PUE 곱함, 대기 몫 빼고)
    pub kwh: f64,
    /// 탄소(g CO2e, PUE 곱함). 탄소율을 아는 칸이 없으면(강도 설정 없음) `null`
    pub co2_g: Option<f64>,
    /// 값이 있는 칸 시간 ÷ (기간 − 대기 시간), 0~1
    pub coverage: f64,
    /// 기간 안 대기 시간(초)
    pub standby_s: u64,
    /// 대기 시간 × `standby_w`(kWh, PUE 곱함 — `kwh`에 넣지 않음)
    pub standby_kwh: f64,
    /// 원천이 추정(RAPL·모델)인 노드가 섞임(칸별 원천은 기록하지 않아 노드의 지금 원천으로 근사)
    pub estimated: bool,
    /// 6시간 층을 씀(기간이 1주를 넘거나 오래됨 — 칸 경계에서 잘린 몫과 `recompute`의 강도가 근사)
    pub approx: bool,
}

/// 한 노드 전력 기록의 층 칸들(`HistoryScope::Power`의 답 — AVG 열)
#[derive(Debug, Clone, Copy)]
pub struct PowerCells<'a> {
    pub tier: Tier,
    /// 첫 칸의 시작(유닉스 ms)
    pub start: i64,
    /// 칸마다 평균 W
    pub power_w: &'a [Option<f32>],
    /// 칸마다 평균 g/h(잰 때의 강도)
    pub co2_rate: &'a [Option<f32>],
}

/// `[a, b)`와 `[c, d)`가 겹치는 길이(ms)
fn overlap(a: i64, b: i64, c: i64, d: i64) -> i64 {
    (b.min(d) - a.max(c)).max(0)
}

/// 기간 `[from, until)`의 kWh·탄소를 칸의 `AVG × 칸 길이`로 셈한다(설계 §5.2). 기간 끝에서 잘린 칸은 겹친 몫만 센다. 빈 칸은
/// 더하지 않고 `coverage`로 보인다. `standby`(대기 구간, 유닉스 ms)는 기간과 겹친 만큼 `standby_s`·`standby_kwh`(`standby_w`
/// × 시간)로 따로 셈한다. `recompute`가 있으면 기록된 탄소율 대신 지금 설정의 강도(칸 가운데 시각)로 다시 셈한다(§7.2).
/// 결과에 `pue`를 곱한다.
pub fn integrate(
    cells: &PowerCells<'_>,
    (from, until): (i64, i64),
    standby: &[(i64, i64)],
    standby_w: f64,
    pue: f64,
    recompute: Option<&CarbonSettings>,
) -> EnergyTotals {
    let step = cells.tier.step_ms();
    let (mut wh, mut g, mut known_ms, mut co2_known) = (0f64, 0f64, 0i64, false);
    for (k, w) in cells.power_w.iter().enumerate() {
        let s = cells.start + k as i64 * step;
        let o = overlap(s, s + step, from, until);
        let Some(w) = w.filter(|w| w.is_finite() && o > 0) else {
            continue;
        };
        let hours = o as f64 / 3_600_000.0;
        let cell_wh = f64::from(w) * hours;
        wh += cell_wh;
        known_ms += o;
        let rate = match recompute {
            Some(c) => {
                let mid = s.max(from) + o / 2;
                let at = u64::try_from(mid).unwrap_or(0);
                carbon::intensity_at(Some(c), at).map(|i| cell_wh / 1000.0 * f64::from(i))
            }
            None => cells
                .co2_rate
                .get(k)
                .copied()
                .flatten()
                .filter(|r| r.is_finite())
                .map(|r| f64::from(r) * hours),
        };
        if let Some(cell_g) = rate {
            g += cell_g;
            co2_known = true;
        }
    }
    let standby_ms: i64 = standby
        .iter()
        .map(|(a, b)| overlap(*a, *b, from, until))
        .sum::<i64>()
        .min((until - from).max(0));
    let measurable = (until - from - standby_ms).max(0);
    let coverage = if measurable > 0 {
        (known_ms as f64 / measurable as f64).min(1.0)
    } else {
        0.0
    };
    let standby_s = u64::try_from(standby_ms / 1000).unwrap_or(0);
    EnergyTotals {
        kwh: wh / 1000.0 * pue,
        co2_g: co2_known.then_some(g * pue),
        coverage,
        standby_s,
        standby_kwh: standby_s as f64 * standby_w / 3_600_000.0 * pue,
        estimated: false,
        approx: cells.tier == Tier::Hour6,
    }
}

impl EnergyTotals {
    /// 노드들의 합(같은 기간): 에너지·탄소·대기는 더하고, `coverage`는 평균, 표시는 하나라도. 탄소는 아는 노드가 있을 때만.
    pub fn sum<'a>(list: impl IntoIterator<Item = &'a EnergyTotals>) -> EnergyTotals {
        let mut out = EnergyTotals::default();
        let mut n = 0usize;
        for t in list {
            n += 1;
            out.kwh += t.kwh;
            if let Some(g) = t.co2_g {
                out.co2_g = Some(out.co2_g.unwrap_or(0.0) + g);
            }
            out.coverage += t.coverage;
            out.standby_s += t.standby_s;
            out.standby_kwh += t.standby_kwh;
            out.estimated |= t.estimated;
            out.approx |= t.approx;
        }
        if n > 0 {
            out.coverage /= n as f64;
        }
        out
    }
}

/// 오늘·이번 달의 시작(유닉스 ms): 시간대 `tz`(빈 값·모르는 이름은 UTC)의 지역 자정과 1일 자정
pub fn period_starts(tz: &str, now_ms: i64) -> (i64, i64) {
    let tz = carbon::zone(tz).unwrap_or(jiff::tz::TimeZone::UTC);
    let Ok(ts) = jiff::Timestamp::from_millisecond(now_ms) else {
        return (now_ms, now_ms);
    };
    let z = ts.to_zoned_datetime(tz);
    let ms = |z: Result<jiff::ZonedDateTime, jiff::Error>| {
        z.map_or(now_ms, |z| z.timestamp().as_millisecond())
    };
    let day = ms(z.start_of_day());
    let month = ms(z.first_of_month().and_then(|m| m.start_of_day()));
    (day, month)
}

/// `GET /energy`(설계 §13): 클러스터 지금 W·오늘/이번 달 kWh·탄소·노드별 줄
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EnergySummary {
    /// 지금 클러스터 W(답한 노드의 마지막 표본 합 — PUE 곱하지 않음). 아는 노드가 없으면 `null`
    pub power_w: Option<f64>,
    /// 지금 탄소 강도(g CO2e/kWh). 설정이 없으면 `null`
    pub intensity_g_per_kwh: Option<f32>,
    /// kWh·탄소에 곱한 PUE(설정이 없으면 1.0)
    pub pue: f64,
    /// 오늘·이번 달을 가른 시간대(탄소 설정의 것, 없으면 `UTC`)
    pub timezone: String,
    /// 오늘(지역 자정부터 지금까지) 합
    pub today: EnergyTotals,
    /// 이번 달(1일 자정부터) 합
    pub month: EnergyTotals,
    /// 노드마다(위트니스 빼고, 이름 순)
    pub nodes: Vec<EnergyNodeRow>,
    /// 대기(`standby`) 중인 노드 수
    pub standby_nodes: u32,
    /// 답하지 않은 노드
    pub unreachable: Vec<String>,
    /// 전력 기록을 모르는 옛 노드(기능 `power-metrics` 없음)
    pub unsupported: Vec<String>,
}

/// `GET /energy`의 노드 한 줄
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EnergyNodeRow {
    pub node: uuid::Uuid,
    pub name: String,
    /// 지금 W(마지막 표본, 원천이 없거나 답이 없으면 `null`)
    pub power_w: Option<f64>,
    pub source: Option<crate::power::PowerSource>,
    /// 원천이 추정(RAPL·모델)
    pub estimated: bool,
    /// 전원 관리 단계(`NodePower`가 있을 때만)
    pub phase: Option<crate::dpm::PowerPhase>,
    /// 오늘·이번 달 합(읽지 못했으면 `null`)
    pub today: Option<EnergyTotals>,
    pub month: Option<EnergyTotals>,
}

/// `GET /energy/history`(설계 §13): 노드 하나나 클러스터 합의 전력 열과 기간 합
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EnergyHistory {
    pub tier: crate::metrics::Tier,
    /// 점 하나의 길이(층 간격 × 묶은 칸 수)
    pub step_ms: i64,
    /// 첫 점의 시각(유닉스 ms)
    pub start: i64,
    /// 점마다 평균 W(클러스터면 노드 합 — PUE 곱하지 않음)
    pub power_w: Vec<Option<f32>>,
    /// 점마다 평균 g CO2e/h(잰 때의 강도, `recompute=current`면 지금 설정의 강도)
    pub co2_rate: Vec<Option<f32>>,
    /// 기간 합(PUE 곱함)
    pub totals: EnergyTotals,
    pub pue: f64,
    /// 지금 설정의 강도로 다시 셈했다(`recompute=current`)
    pub recomputed: bool,
    /// 노드마다 기간 합(이름 순)
    pub nodes: Vec<EnergyNodeTotals>,
    /// 답하지 않은 노드
    pub unreachable: Vec<String>,
    /// 전력 기록을 모르는 옛 노드
    pub unsupported: Vec<String>,
    /// 시계가 크게 어긋나 다른 층·칸으로 답해 합에서 뺀 노드
    pub skewed: Vec<String>,
}

/// 노드 하나의 기간 합
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct EnergyNodeTotals {
    pub node: uuid::Uuid,
    pub name: String,
    pub totals: EnergyTotals,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::dpm::DpmMode;

    #[test]
    fn empty_fields_are_not_written() {
        let e = EnergySettings::default();
        assert!(e.is_empty());
        assert_eq!(serde_json::to_value(&e).unwrap(), json!({}));
        let e = EnergySettings {
            dpm: Some(DpmSettings {
                mode: DpmMode::Recommend,
                ..DpmSettings::default()
            }),
            ..EnergySettings::default()
        };
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            json!({ "dpm": { "mode": "recommend" } })
        );
        assert!(serde_json::from_value::<EnergySettings>(json!({ "other": 1 })).is_err());
    }

    fn row(days: &[Weekday], from: &str, until: &str, g: u16) -> CarbonSchedule {
        CarbonSchedule {
            days: days.to_vec(),
            from: from.into(),
            until: until.into(),
            intensity_g_per_kwh: g,
        }
    }

    fn seoul() -> CarbonSettings {
        use Weekday::*;
        CarbonSettings {
            intensity_g_per_kwh: 424,
            timezone: "Asia/Seoul".into(),
            schedule: vec![
                row(&[Mon, Tue, Wed, Thu, Fri], "09:00", "18:00", 480),
                row(&[Sat, Sun], "00:00", "24:00", 390),
            ],
            pue: Some(1.4),
        }
    }

    /// RFC 3339 시각을 유닉스 ms로
    fn ms(text: &str) -> u64 {
        u64::try_from(text.parse::<jiff::Timestamp>().unwrap().as_millisecond()).unwrap()
    }

    #[test]
    fn carbon_round_trip_and_empty_fields() {
        let c = seoul();
        let v = serde_json::to_value(&c).unwrap();
        assert_eq!(
            v,
            json!({
                "intensity_g_per_kwh": 424, "timezone": "Asia/Seoul", "pue": 1.4,
                "schedule": [
                    { "days": ["mon","tue","wed","thu","fri"], "from": "09:00", "until": "18:00", "intensity_g_per_kwh": 480 },
                    { "days": ["sat","sun"], "from": "00:00", "until": "24:00", "intensity_g_per_kwh": 390 }
                ]
            })
        );
        assert_eq!(serde_json::from_value::<CarbonSettings>(v).unwrap(), c);
        // 기본 강도만이면 다른 칸은 쓰지 않는다.
        let bare = CarbonSettings {
            intensity_g_per_kwh: 0,
            ..CarbonSettings::default()
        };
        assert_eq!(
            serde_json::to_value(&bare).unwrap(),
            json!({ "intensity_g_per_kwh": 0 })
        );
        assert_eq!(bare.validate(), Ok(()));
        assert_eq!(bare.pue(), 1.0);
        assert!(serde_json::from_value::<CarbonSettings>(json!({})).is_err());
        assert!(
            serde_json::from_value::<CarbonSettings>(json!({ "intensity_g_per_kwh": 1, "x": 1 }))
                .is_err()
        );
        // 두 칸이 함께 든 `energy`
        let e = EnergySettings {
            carbon: Some(bare),
            dpm: None,
        };
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            json!({ "carbon": { "intensity_g_per_kwh": 0 } })
        );
    }

    #[test]
    fn carbon_validation() {
        use CarbonSettingsError as E;
        use Weekday::*;
        assert_eq!(seoul().validate(), Ok(()));
        let with = |f: &dyn Fn(&mut CarbonSettings)| {
            let mut c = seoul();
            f(&mut c);
            c.validate()
        };
        assert_eq!(with(&|c| c.intensity_g_per_kwh = 2000), Ok(()));
        assert_eq!(with(&|c| c.intensity_g_per_kwh = 2001), Err(E::Intensity));
        assert_eq!(
            with(&|c| c.timezone = "Mars/Base".into()),
            Err(E::TimeZone("Mars/Base".into()))
        );
        assert_eq!(with(&|c| c.timezone = "UTC".into()), Ok(()));
        assert_eq!(with(&|c| c.timezone = String::new()), Ok(()));
        assert_eq!(
            with(&|c| c.schedule = vec![row(&[Mon], "00:00", "01:00", 1); 64]),
            Ok(())
        );
        assert_eq!(
            with(&|c| c.schedule = vec![row(&[Mon], "00:00", "01:00", 1); 65]),
            Err(E::Schedule)
        );
        assert_eq!(with(&|c| c.schedule[1].days.clear()), Err(E::Days(2)));
        assert_eq!(with(&|c| c.schedule[0].days.push(Mon)), Err(E::Days(1)));
        assert_eq!(
            with(&|c| c.schedule[0].from = "9:00".into()),
            Err(E::Time(1))
        );
        assert_eq!(
            with(&|c| c.schedule[0].from = "24:00".into()),
            Err(E::Time(1))
        );
        assert_eq!(
            with(&|c| c.schedule[0].until = "18:60".into()),
            Err(E::Time(1))
        );
        assert_eq!(
            with(&|c| c.schedule[0].until = "09:00".into()),
            Err(E::Time(1))
        );
        // 자정을 넘기는 줄은 받는다.
        assert_eq!(with(&|c| c.schedule[0].until = "06:00".into()), Ok(()));
        assert_eq!(
            with(&|c| c.schedule[1].intensity_g_per_kwh = 2001),
            Err(E::RowIntensity(2))
        );
        assert_eq!(with(&|c| c.pue = Some(1.0)), Ok(()));
        assert_eq!(with(&|c| c.pue = Some(3.0)), Ok(()));
        assert_eq!(with(&|c| c.pue = Some(0.99)), Err(E::Pue));
        assert_eq!(with(&|c| c.pue = Some(3.01)), Err(E::Pue));
    }

    #[test]
    fn intensity_at_table() {
        use carbon::intensity_at;
        let c = seoul();
        let at = |t: &str| intensity_at(Some(&c), ms(t));
        // 설정 없음 → 모름
        assert_eq!(intensity_at(None, ms("2026-12-07T00:00:00Z")), None);
        // 2026-12-07은 월요일. 서울(+09:00) 09:00~18:00 = 00:00~09:00Z
        assert_eq!(at("2026-12-07T00:00:00Z"), Some(480.0));
        assert_eq!(at("2026-12-07T08:59:59Z"), Some(480.0));
        assert_eq!(at("2026-12-07T09:00:00Z"), Some(424.0)); // 18:00 서울 — 끝은 들지 않음
        assert_eq!(at("2026-12-06T23:59:59Z"), Some(424.0)); // 월요일 08:59 서울
        assert_eq!(at("2026-12-06T14:59:00Z"), Some(390.0)); // 일요일 23:59 서울
        // 금요일 18:00 서울 → 기본, 토요일 00:00 서울(금 15:00Z) → 주말 강도
        assert_eq!(at("2026-12-11T09:00:00Z"), Some(424.0));
        assert_eq!(at("2026-12-11T15:00:00Z"), Some(390.0));
        // UTC 일정: 같은 순간이 시간대에 따라 다른 요일
        let utc = CarbonSettings {
            timezone: String::new(),
            ..seoul()
        };
        assert_eq!(
            intensity_at(Some(&utc), ms("2026-12-11T15:00:00Z")),
            Some(480.0) // 금요일 15:00 UTC — 평일 낮
        );
        // 빈 일정 → 늘 기본 강도
        let flat = CarbonSettings {
            schedule: Vec::new(),
            ..seoul()
        };
        assert_eq!(
            intensity_at(Some(&flat), ms("2026-12-12T03:00:00Z")),
            Some(424.0)
        );
    }

    #[test]
    fn intensity_at_midnight_overlap_and_dst() {
        use Weekday::*;
        use carbon::intensity_at;
        // 자정 넘김: 월요일 22:00 ~ 화요일 06:00(UTC)
        let night = CarbonSettings {
            intensity_g_per_kwh: 400,
            schedule: vec![row(&[Mon], "22:00", "06:00", 300)],
            ..CarbonSettings::default()
        };
        let at = |t: &str| intensity_at(Some(&night), ms(t));
        assert_eq!(at("2026-12-07T21:59:00Z"), Some(400.0));
        assert_eq!(at("2026-12-07T22:00:00Z"), Some(300.0));
        assert_eq!(at("2026-12-08T05:59:00Z"), Some(300.0)); // 화요일 아침
        assert_eq!(at("2026-12-08T06:00:00Z"), Some(400.0));
        assert_eq!(at("2026-12-08T23:00:00Z"), Some(400.0)); // 화요일 밤은 아님
        // 겹치면 뒤 줄이 이김
        let both = CarbonSettings {
            intensity_g_per_kwh: 400,
            schedule: vec![
                row(&[Mon], "00:00", "24:00", 100),
                row(&[Mon], "12:00", "13:00", 200),
            ],
            ..CarbonSettings::default()
        };
        assert_eq!(
            intensity_at(Some(&both), ms("2026-12-07T12:30:00Z")),
            Some(200.0)
        );
        assert_eq!(
            intensity_at(Some(&both), ms("2026-12-07T13:00:00Z")),
            Some(100.0)
        );
        // 일광 절약: 뉴욕 08:00~09:00 지역 시각은 겨울 13:00Z, 여름 12:00Z
        let ny = CarbonSettings {
            intensity_g_per_kwh: 400,
            timezone: "America/New_York".into(),
            schedule: vec![row(
                &[Mon, Tue, Wed, Thu, Fri, Sat, Sun],
                "08:00",
                "09:00",
                500,
            )],
            ..CarbonSettings::default()
        };
        let at = |t: &str| intensity_at(Some(&ny), ms(t));
        assert_eq!(at("2026-01-15T13:30:00Z"), Some(500.0));
        assert_eq!(at("2026-01-15T12:30:00Z"), Some(400.0));
        assert_eq!(at("2026-07-15T12:30:00Z"), Some(500.0));
        assert_eq!(at("2026-07-15T13:30:00Z"), Some(400.0));
        // 바뀌는 날(2026-03-08, 02:00 → 03:00): 그 날 08:00 지역 = 12:00Z
        assert_eq!(at("2026-03-08T12:00:00Z"), Some(500.0));
        assert_eq!(at("2026-03-07T12:00:00Z"), Some(400.0));
        // 저장된 시간대를 모르면 UTC로
        let odd = CarbonSettings {
            timezone: "Mars/Base".into(),
            ..ny.clone()
        };
        assert_eq!(
            intensity_at(Some(&odd), ms("2026-01-15T08:30:00Z")),
            Some(500.0)
        );
    }

    const H: i64 = 3_600_000;
    /// 2026-12-07T00:00Z(월요일)
    const T0: i64 = 1_796_601_600_000;

    fn cells<'a>(
        tier: Tier,
        start: i64,
        w: &'a [Option<f32>],
        co2: &'a [Option<f32>],
    ) -> PowerCells<'a> {
        PowerCells {
            tier,
            start,
            power_w: w,
            co2_rate: co2,
        }
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn t0_is_monday_midnight_utc() {
        assert_eq!(ms("2026-12-07T00:00:00Z"), T0 as u64);
    }

    #[test]
    fn integrate_sums_avg_times_cell_length() {
        // 1분 칸 60개 × 600 W = 1시간 → 0.6 kWh, 탄소 300 g/h → 300 g
        let w = vec![Some(600.0); 60];
        let co2 = vec![Some(300.0); 60];
        let t = integrate(
            &cells(Tier::Min1, T0, &w, &co2),
            (T0, T0 + H),
            &[],
            0.0,
            1.0,
            None,
        );
        assert!(near(t.kwh, 0.6), "{t:?}");
        assert!(near(t.co2_g.unwrap(), 300.0));
        assert!(near(t.coverage, 1.0));
        assert!(!t.approx && !t.estimated);
        assert_eq!((t.standby_s, t.standby_kwh), (0, 0.0));
        // 기간 끝에서 잘린 칸은 겹친 몫만: 30초 시작 → 59.5분
        let t = integrate(
            &cells(Tier::Min1, T0, &w, &co2),
            (T0 + 30_000, T0 + H),
            &[],
            0.0,
            1.0,
            None,
        );
        assert!(near(t.kwh, 0.6 * 59.5 / 60.0));
        assert!(near(t.coverage, 1.0));
    }

    #[test]
    fn integrate_leaves_unknown_cells_to_coverage() {
        // 반은 모름, 탄소 설정 없음
        let mut w = vec![Some(1000.0); 30];
        w.extend(vec![None; 30]);
        let co2 = vec![None; 60];
        let t = integrate(
            &cells(Tier::Min1, T0, &w, &co2),
            (T0, T0 + H),
            &[],
            0.0,
            1.0,
            None,
        );
        assert!(near(t.kwh, 0.5));
        assert_eq!(t.co2_g, None);
        assert!(near(t.coverage, 0.5));
        // 칸이 하나도 없으면 0과 coverage 0
        let t = integrate(
            &cells(Tier::Min1, T0, &[], &[]),
            (T0, T0 + H),
            &[],
            0.0,
            1.0,
            None,
        );
        assert_eq!((t.kwh, t.co2_g, t.coverage), (0.0, None, 0.0));
    }

    #[test]
    fn integrate_counts_standby_apart_and_applies_pue() {
        // 첫 30분 대기(칸 모름), 뒤 30분 400 W. 대기 전력 10 W, PUE 1.5
        let mut w = vec![None; 30];
        w.extend(vec![Some(400.0); 30]);
        let co2 = w.iter().map(|v| v.map(|w| w * 0.5)).collect::<Vec<_>>();
        let t = integrate(
            &cells(Tier::Min1, T0, &w, &co2),
            (T0, T0 + H),
            &[(T0 - H, T0 + H / 2)],
            10.0,
            1.5,
            None,
        );
        assert_eq!(t.standby_s, 1800);
        assert!(near(t.standby_kwh, 10.0 * 0.5 / 1000.0 * 1.5));
        assert!(near(t.kwh, 0.2 * 1.5));
        assert!(near(t.co2_g.unwrap(), 100.0 * 1.5));
        // 대기 시간은 coverage의 분모에서 뺀다
        assert!(near(t.coverage, 1.0));
    }

    #[test]
    fn integrate_on_six_hour_cells_is_approximate() {
        let w = vec![Some(100.0); 4];
        let t = integrate(
            &cells(Tier::Hour6, T0, &w, &[]),
            (T0, T0 + 24 * H),
            &[],
            0.0,
            1.0,
            None,
        );
        assert!(near(t.kwh, 2.4));
        assert!(t.approx);
        let w = vec![Some(100.0); 12];
        let t = integrate(
            &cells(Tier::Raw5s, T0, &w, &[]),
            (T0, T0 + 60_000),
            &[],
            0.0,
            1.0,
            None,
        );
        assert!(near(t.kwh, 100.0 / 60.0 / 1000.0));
        assert!(!t.approx);
    }

    #[test]
    fn integrate_recomputes_with_the_current_schedule() {
        use Weekday::*;
        // 기록은 0 g/h(그때 강도 0), 지금 설정은 평일 00:00~01:00 1000, 그 밖 500
        let now = CarbonSettings {
            intensity_g_per_kwh: 500,
            schedule: vec![row(&[Mon], "00:00", "01:00", 1000)],
            ..CarbonSettings::default()
        };
        let w = vec![Some(1000.0); 120];
        let co2 = vec![Some(0.0); 120];
        let c = cells(Tier::Min1, T0, &w, &co2);
        let recorded = integrate(&c, (T0, T0 + 2 * H), &[], 0.0, 1.0, None);
        assert_eq!(recorded.co2_g, Some(0.0));
        let t = integrate(&c, (T0, T0 + 2 * H), &[], 0.0, 1.0, Some(&now));
        // 1 kWh × 1000 + 1 kWh × 500
        assert!(near(t.co2_g.unwrap(), 1500.0), "{t:?}");
        assert!(near(t.kwh, 2.0));
    }

    #[test]
    fn totals_add_up_over_nodes() {
        let a = EnergyTotals {
            kwh: 1.0,
            co2_g: Some(400.0),
            coverage: 1.0,
            standby_s: 10,
            standby_kwh: 0.1,
            estimated: false,
            approx: false,
        };
        let b = EnergyTotals {
            kwh: 2.0,
            co2_g: None,
            coverage: 0.5,
            estimated: true,
            ..EnergyTotals::default()
        };
        let s = EnergyTotals::sum([&a, &b]);
        assert!(near(s.kwh, 3.0));
        assert_eq!(s.co2_g, Some(400.0));
        assert!(near(s.coverage, 0.75));
        assert_eq!(s.standby_s, 10);
        assert!(s.estimated && !s.approx);
        assert_eq!(EnergyTotals::sum([]), EnergyTotals::default());
        // 응답 꼴: 모든 칸을 쓴다(탄소 모름은 null)
        assert_eq!(
            serde_json::to_value(b).unwrap(),
            json!({ "kwh": 2.0, "co2_g": null, "coverage": 0.5, "standby_s": 0, "standby_kwh": 0.0,
                    "estimated": true, "approx": false })
        );
    }

    #[test]
    fn periods_follow_the_time_zone() {
        // 2026-12-07T10:00Z — UTC는 그날 자정·12월 1일, 서울(+9)도 같은 날, 뉴욕(-5)은 전날 6일
        let now = ms("2026-12-07T10:00:00Z") as i64;
        assert_eq!(
            period_starts("", now),
            (T0, ms("2026-12-01T00:00:00Z") as i64)
        );
        assert_eq!(
            period_starts("Asia/Seoul", now),
            (
                ms("2026-12-06T15:00:00Z") as i64,
                ms("2026-11-30T15:00:00Z") as i64
            )
        );
        assert_eq!(
            period_starts("America/New_York", ms("2026-12-01T03:00:00Z") as i64),
            (
                ms("2026-11-30T05:00:00Z") as i64,
                ms("2026-11-01T04:00:00Z") as i64 // 11월 1일은 아직 일광 절약(-4)
            )
        );
        assert_eq!(period_starts("Mars/Base", now).0, T0);
    }
}
