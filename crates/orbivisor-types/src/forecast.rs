//! 용량 예측(계획 81 설계 §3.2)의 순수 계산: 6시간 칸(`Hour6`)을 UTC 하루 값으로 접고, 창 안의 하루 값에 최소제곱
//! 직선을 맞춰 "주의(80 %)·가득(100 %)이 되는 날"과 80 % 예측 구간을 낸다. 입력(칸·지금 시각·창)만으로 정해지고
//! 시계를 읽지 않는다.
//!
//! - 하루 값: 하루 4칸 가운데 3칸 이상 알아야 값이 있다(모르는 날은 빼고 0으로 채우지 않는다). 사용(CPU·메모리 RSS·
//!   풀과 데이터 파일 시스템의 사용)은 AVG의 최대(가장 바쁜 6시간의 평균), 수준(할당·프로비전)은 MAX의 최대다.
//! - 직선: 창(오늘 앞 `window_days`일 — 끝나지 않은 오늘은 뺀다)의 알려진 날 `(x = 오늘부터의 날 수, y)`에 최소제곱.
//! - 구간: `ŷ(x) ± t₀.₉₀(n−2)·s·√(1 + 1/n + (x−x̄)²/Sxx)`(양쪽 80 %). 위 끝이 기준에 닿는 날이 `early`, 아래 끝이
//!   닿는 날이 `late`(지평선 안에 안 닿으면 없음).
//! - 지평선: `min(horizon_cap_days, 3 × days_used)` — 관찰한 기간의 세 배보다 먼 날은 말하지 않는다.

use serde::{Deserialize, Serialize};

use crate::capacity::NodeCapacity;
use crate::metrics::{Cf, Tier};

/// 하루(ms)
pub const DAY_MS: i64 = 86_400_000;
/// 하루 값을 내는 데 알아야 하는 칸 수(4칸 중)
pub const MIN_CELLS_PER_DAY: usize = 3;
/// 예측을 내는 데 필요한 알려진 날 수(그보다 적으면 `insufficient_data`)
pub const MIN_DAYS: u32 = 7;
/// 이만큼 미만이면 계산하되 `low_confidence`
pub const CONFIDENT_DAYS: u32 = 14;
/// 주의 선(기준 대비)
pub const WARN_RATIO: f64 = 0.8;
/// 결정 계수가 이보다 낮으면 `ok`여도 "추세가 흔들림"(`unsteady`)
pub const UNSTEADY_R2: f64 = 0.3;
/// 지평선 동안 늘어나는 양이 기준의 이 몫보다 작으면 `no_growth`
pub const NO_GROWTH_SHARE: f64 = 0.01;
/// 지평선의 상한(일)
pub const HORIZON_CAP_DAYS: u32 = 365;
/// 고를 수 있는 창(일, 주 단위 — 요일 무늬를 지운다)과 기본값
pub const WINDOWS: [u32; 4] = [14, 28, 56, 91];
pub const DEFAULT_WINDOW: u32 = 28;
/// 할당 vCPU 기준 = 공유 스레드 × 이 비율(웹 `CPU_OVERCOMMIT_LIMIT`과 같은 기본값)과 받는 범위
pub const DEFAULT_VCPU_RATIO: f64 = 4.0;
pub const MAX_VCPU_RATIO: f64 = 64.0;

/// 6시간 칸 하나(모르면 `None`)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hour6Cell {
    /// 칸 시작(유닉스 ms, 6시간 경계)
    pub start: i64,
    pub avg: Option<f64>,
    pub max: Option<f64>,
}

/// `Hour6` 층 열(`start`에서 6시간마다, 점을 묶지 않은 것)을 칸으로. 유한하지 않은 값은 모름이다.
pub fn cells_from_cf(start: i64, cf: &Cf) -> Vec<Hour6Cell> {
    let step = Tier::Hour6.step_ms();
    let finite = |v: Option<&Option<f32>>| {
        v.copied()
            .flatten()
            .filter(|v| v.is_finite())
            .map(f64::from)
    };
    (0..cf.avg.len())
        .map(|k| Hour6Cell {
            start: start + k as i64 * step,
            avg: finite(cf.avg.get(k)),
            max: finite(cf.max.get(k)),
        })
        .collect()
}

/// 하루 값의 종류
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DayKind {
    /// 사용(CPU·메모리 RSS·풀과 데이터 파일 시스템의 사용): 칸 AVG의 최대. 디스크도 빌드·백업이 몇 분 채웠다 비우므로
    /// MAX로 보면 그 순간이 "지금 값"이 되어 헛경보가 난다.
    Usage,
    /// 수준(할당·프로비전): 칸 MAX의 최대(MAX가 없으면 AVG)
    Level,
}

/// UTC 하루 하나의 값
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DayValue {
    /// 그날 시작(UTC 자정, 유닉스 ms)
    pub t: i64,
    /// 그날의 대표값. 4칸 중 3칸 이상 알지 못하면 없다.
    pub value: Option<f64>,
}

/// 칸을 UTC 날로 접는다(날 순, 칸이 하나라도 있는 날마다 하나).
pub fn fold_daily(cells: &[Hour6Cell], kind: DayKind) -> Vec<DayValue> {
    let mut days: Vec<(i64, usize, Option<f64>)> = Vec::new();
    let mut sorted: Vec<&Hour6Cell> = cells.iter().collect();
    sorted.sort_by_key(|c| c.start);
    for c in sorted {
        let day = c.start.div_euclid(DAY_MS);
        let v = match kind {
            DayKind::Usage => c.avg,
            DayKind::Level => c.max.or(c.avg),
        };
        if days.last().is_none_or(|(d, _, _)| *d != day) {
            days.push((day, 0, None));
        }
        let (_, known, best) = days.last_mut().unwrap();
        if let Some(v) = v {
            *known += 1;
            *best = Some(best.map_or(v, |b: f64| b.max(v)));
        }
    }
    days.into_iter()
        .map(|(day, known, best)| DayValue {
            t: day * DAY_MS,
            value: best.filter(|_| known >= MIN_CELLS_PER_DAY),
        })
        .collect()
}

/// 예측의 상태
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum TrendStatus {
    /// 14일 이상의 자료로 가득 차는 날을 지평선 안에서 냈다.
    Ok,
    /// 7~13일의 자료로 냈다(날짜를 믿기 어렵다).
    LowConfidence,
    /// 알려진 날이 7일보다 적다(`days_needed`일 더 필요).
    InsufficientData,
    /// 늘지 않는다(기울기 ≤ 0, 또는 지평선 동안 기준의 1 %도 늘지 않음).
    NoGrowth,
    /// 지금 이미 기준 이상이다.
    AlreadyFull,
    /// 가득 차는 날이 지평선(관찰 기간의 세 배·365일)보다 뒤다.
    BeyondHorizon,
    /// 기준(가득) 값이 0이다(공유 스레드가 없음, 풀 전체가 0 따위) — 견줄 것이 없어 날짜를 내지 않고 경보도 울리지
    /// 않는다(계획 81 리뷰 1).
    NoBaseline,
}

/// 예측의 단위
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum TrendUnit {
    /// 바쁜 CPU 스레드 수(사용률 × 스레드)
    Cores,
    /// vCPU 수
    Vcpus,
    /// MiB
    Mib,
}

/// 가득 차는 날의 80 % 예측 구간
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FullRange {
    /// 구간 위 끝이 기준에 닿는 날(UTC 자정 ms) — "빠르면"
    pub early: i64,
    /// 구간 아래 끝이 기준에 닿는 날 — "늦으면". 지평선 안에 닿지 않으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub late: Option<i64>,
}

/// 자원 하나의 추세와 예측
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Trend {
    pub status: TrendStatus,
    pub unit: TrendUnit,
    /// 지금 값: 창에서 가장 최근의 알려진 하루 값(없으면 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub current: Option<f64>,
    /// 기준(가득) 값 — 지금 용량
    pub capacity: f64,
    /// 하루 증가(직선 기울기). 자료가 모자라면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub slope_per_day: Option<f64>,
    /// 오늘(자정)의 직선 값. 자료가 모자라면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub intercept: Option<f64>,
    /// 결정 계수(0~1). 자료가 모자라면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub r2: Option<f64>,
    /// `r2`가 0.3보다 낮다(추세가 흔들림)
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub unsteady: bool,
    /// 창에서 값이 있는 날 수와 없는 날 수
    pub days_used: u32,
    pub days_missing: u32,
    /// `insufficient_data`면 예측까지 더 필요한 날 수
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub days_needed: u32,
    /// 말하는 앞날의 끝(오늘부터 일 수 = `min(365, 3 × days_used)`)
    pub horizon_days: u32,
    /// 직선이 주의 선(80 %)에 닿는 날(UTC 자정 ms). 이미 넘었거나 지평선 밖이면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub warn_at: Option<i64>,
    /// 직선이 기준에 닿는 날. `ok`·`low_confidence`일 때만 있다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub full_at: Option<i64>,
    /// 가득 차는 날의 80 % 구간. `full_at`이 있을 때만 있다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub full_range: Option<FullRange>,
    /// 창 안의 하루 값(차트용, 날 순 — 값 없는 날 포함)
    pub daily: Vec<DayValue>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// 양쪽 80 % 구간의 t 값(`t₀.₉₀`, 자유도 1~30, 그 위는 정규 근사 1.282)
pub fn t90(df: usize) -> f64 {
    const T: [f64; 30] = [
        3.078, 1.886, 1.638, 1.533, 1.476, 1.440, 1.415, 1.397, 1.383, 1.372, 1.363, 1.356, 1.350,
        1.345, 1.341, 1.337, 1.333, 1.330, 1.328, 1.325, 1.323, 1.321, 1.319, 1.318, 1.316, 1.315,
        1.314, 1.313, 1.311, 1.310,
    ];
    match df {
        0 => f64::INFINITY,
        1..=30 => T[df - 1],
        _ => 1.282,
    }
}

/// 맞춘 직선
struct Line {
    a: f64,
    b: f64,
    n: f64,
    xbar: f64,
    sxx: f64,
    s: f64,
    r2: f64,
}

impl Line {
    fn fit(points: &[(f64, f64)]) -> Option<Line> {
        let n = points.len() as f64;
        if points.len() < 3 {
            return None;
        }
        let xbar = points.iter().map(|p| p.0).sum::<f64>() / n;
        let ybar = points.iter().map(|p| p.1).sum::<f64>() / n;
        let sxx: f64 = points.iter().map(|p| (p.0 - xbar).powi(2)).sum();
        if sxx <= 0.0 {
            return None;
        }
        let sxy: f64 = points.iter().map(|p| (p.0 - xbar) * (p.1 - ybar)).sum();
        let b = sxy / sxx;
        let a = ybar - b * xbar;
        let sse: f64 = points.iter().map(|p| (p.1 - (a + b * p.0)).powi(2)).sum();
        let sst: f64 = points.iter().map(|p| (p.1 - ybar).powi(2)).sum();
        let r2 = if sst > 0.0 {
            (1.0 - sse / sst).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let s = (sse / (n - 2.0)).sqrt();
        Some(Line {
            a,
            b,
            n,
            xbar,
            sxx,
            s,
            r2,
        })
    }

    fn at(&self, x: f64) -> f64 {
        self.a + self.b * x
    }

    /// 80 % 예측 구간의 반폭
    fn half(&self, x: f64) -> f64 {
        t90(self.n as usize - 2)
            * self.s
            * (1.0 + 1.0 / self.n + (x - self.xbar).powi(2) / self.sxx).sqrt()
    }
}

/// 오늘(0)부터 `horizon`일까지 `f(x)`가 처음 참인 날
fn first_day(horizon: u32, f: impl Fn(f64) -> bool) -> Option<i64> {
    (0..=i64::from(horizon)).find(|x| f(*x as f64))
}

/// 창 안의 하루 값에 직선을 맞춰 예측한다. `days`는 [`fold_daily`]의 결과(창보다 넓어도 된다), `capacity`는 기준
/// (가득) 값, `now`는 지금(유닉스 ms), 창은 오늘 앞 `window_days`일이다.
pub fn fit(
    days: &[DayValue],
    capacity: f64,
    unit: TrendUnit,
    now: i64,
    window_days: u32,
    horizon_cap_days: u32,
) -> Trend {
    let today = now.div_euclid(DAY_MS);
    let first = today - i64::from(window_days);
    let daily: Vec<DayValue> = (first..today)
        .map(|d| DayValue {
            t: d * DAY_MS,
            value: days
                .iter()
                .find(|v| v.t.div_euclid(DAY_MS) == d)
                .and_then(|v| v.value)
                .filter(|v| v.is_finite()),
        })
        .collect();
    let points: Vec<(f64, f64)> = daily
        .iter()
        .filter_map(|d| Some(((d.t.div_euclid(DAY_MS) - today) as f64, d.value?)))
        .collect();
    let used = points.len() as u32;
    let mut trend = Trend {
        status: TrendStatus::InsufficientData,
        unit,
        current: points.last().map(|p| p.1),
        capacity,
        slope_per_day: None,
        intercept: None,
        r2: None,
        unsteady: false,
        days_used: used,
        days_missing: window_days.saturating_sub(used),
        days_needed: 0,
        horizon_days: horizon_cap_days.min(used.saturating_mul(3)),
        warn_at: None,
        full_at: None,
        full_range: None,
        daily,
    };
    let line = if used >= MIN_DAYS {
        Line::fit(&points)
    } else {
        None
    };
    let Some(line) = line else {
        trend.days_needed = MIN_DAYS.saturating_sub(used).max(1);
        return trend;
    };
    trend.slope_per_day = Some(line.b);
    trend.intercept = Some(line.a);
    trend.r2 = Some(line.r2);
    trend.unsteady = line.r2 < UNSTEADY_R2;
    let horizon = trend.horizon_days;
    let day_ms = |x: i64| (today + x) * DAY_MS;
    let current = trend.current.unwrap_or(line.a);
    if capacity.is_nan() || capacity <= 0.0 {
        trend.status = TrendStatus::NoBaseline;
        return trend;
    }
    if current >= capacity {
        trend.status = TrendStatus::AlreadyFull;
        return trend;
    }
    if line.b <= 0.0 || line.b * f64::from(horizon) < capacity * NO_GROWTH_SHARE {
        trend.status = TrendStatus::NoGrowth;
        return trend;
    }
    let warn = capacity * WARN_RATIO;
    if current < warn {
        trend.warn_at = first_day(horizon, |x| line.at(x) >= warn).map(day_ms);
    }
    let Some(full) = first_day(horizon, |x| line.at(x) >= capacity) else {
        trend.status = TrendStatus::BeyondHorizon;
        return trend;
    };
    trend.status = if used < CONFIDENT_DAYS {
        TrendStatus::LowConfidence
    } else {
        TrendStatus::Ok
    };
    trend.full_at = Some(day_ms(full));
    let early = first_day(horizon, |x| line.at(x) + line.half(x) >= capacity).unwrap_or(full);
    let late = first_day(horizon, |x| line.at(x) - line.half(x) >= capacity);
    trend.full_range = Some(FullRange {
        early: day_ms(early.min(full)),
        late: late.map(|l| day_ms(l.max(full))),
    });
    trend
}

/// 예측의 기준(가득) 값(설계 §3.2). 모두 지금 값이다.
///
/// 계획 81 리뷰 1: 견주는 값과 기준은 같은 몫을 센다 — 메모리는 hugepages 풀을 뺀 보통 메모리끼리(사용 값에서도 풀
/// 예약을 뺀다: [`Baseline::hugepages_mib`]), 할당 vCPU·클러스터 바쁜 코어는 공유 정책 VM끼리(`capacity::build`의
/// `vcpus_shared`와 같다), 노드 CPU %는 전용 코어에서 도는 VM도 들어 있으므로 기준도 전용 스레드를 더한 몫이다.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Baseline {
    /// 공유 스레드(`threads − reserved − dedicated`) — 클러스터 바쁜 코어(공유 VM)의 100 %
    pub cpu_cores: f64,
    /// 예약을 뺀 스레드(`threads − reserved` = 공유 + 전용) — 노드 CPU %(모든 VM·호스트)의 100 %
    pub node_cpu_cores: f64,
    /// 노드 메모리 − hugepages 풀(보통 VM이 쓸 수 있는 몫) — 실제 메모리의 100 %
    pub memory_mib: f64,
    /// 그 가운데 호스트 예약(계획 147)을 뺀 몫 — 할당 메모리의 100 %(스케줄러가 VM에 주는 몫과 같다)
    pub alloc_memory_mib: f64,
    /// hugepages 풀 예약(MiB) — 노드가 잰 사용 메모리(`MemTotal − MemAvailable`)에 들어 있으므로 뺀 뒤 견준다.
    pub hugepages_mib: f64,
    /// 공유 스레드 × `vcpu_ratio` — 할당 vCPU(공유 VM)의 100 %
    pub vcpus: f64,
}

/// 노드 하나의 기준
pub fn node_baseline(cap: &NodeCapacity, vcpu_ratio: f64) -> Baseline {
    let unreserved = cap.cpu.threads.saturating_sub(cap.cpu.reserved);
    let shared = unreserved.saturating_sub(cap.cpu.dedicated_total);
    let normal = cap.memory.total_mib.saturating_sub(cap.memory.reserved_mib);
    Baseline {
        cpu_cores: f64::from(shared),
        node_cpu_cores: f64::from(unreserved),
        memory_mib: normal as f64,
        alloc_memory_mib: normal.saturating_sub(cap.memory.host_reserve_mib.unwrap_or(0)) as f64,
        hugepages_mib: cap.memory.reserved_mib.min(cap.memory.total_mib) as f64,
        vcpus: f64::from(shared) * vcpu_ratio,
    }
}

/// 클러스터 기준: 온라인 노드 기준의 합(웹 `clusterCapacity`와 같이 오프라인 노드는 뺀다)
pub fn cluster_baseline(nodes: &[NodeCapacity], vcpu_ratio: f64) -> Baseline {
    nodes
        .iter()
        .filter(|n| n.online)
        .map(|n| node_baseline(n, vcpu_ratio))
        .fold(Baseline::default(), |a, b| Baseline {
            cpu_cores: a.cpu_cores + b.cpu_cores,
            node_cpu_cores: a.node_cpu_cores + b.node_cpu_cores,
            memory_mib: a.memory_mib + b.memory_mib,
            alloc_memory_mib: a.alloc_memory_mib + b.alloc_memory_mib,
            hugepages_mib: a.hugepages_mib + b.hugepages_mib,
            vcpus: a.vcpus + b.vcpus,
        })
}

/// `Demand` 답의 열(계획 81 §3.3): 바쁜 코어(VM CPU % × vCPU ÷ 100의 합), RSS 합, 할당 vCPU·메모리 합, 이 노드
/// 기록이 살아 있던 칸(1, 모르면 없음)과 할당 칸이 기록되던 칸(같은 뜻 — 업그레이드 전 칸은 할당을 모른다)
pub const DEMAND_BUSY_CORES: &str = "busy_cores";
pub const DEMAND_MEM_RSS: &str = "mem_rss";
pub const DEMAND_VCPUS_ALLOC: &str = "vcpus_alloc";
pub const DEMAND_MEM_ALLOC: &str = "mem_alloc";
pub const DEMAND_COVERED: &str = "covered";
pub const DEMAND_ALLOC_COVERED: &str = "alloc_covered";

/// `GET /forecast`의 클러스터 추세(클러스터 = VM 수요의 합)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ClusterForecast {
    /// 바쁜 CPU 스레드 — 기준은 온라인 노드 공유 스레드 합
    pub cpu: Trend,
    /// 실제 메모리(VM RSS 합 + 노드 호스트 몫) — 기준은 온라인 노드의 메모리 − hugepages 풀 합
    pub memory: Trend,
    /// 할당 vCPU — 기준은 공유 스레드 × `vcpu_ratio`
    pub vcpus_alloc: Trend,
    /// 할당 메모리 — 기준은 실제 메모리와 같다
    pub memory_alloc: Trend,
}

/// `GET /forecast`의 노드 하나(그 노드 기록 그대로 — VM 옮기기 계단이 있을 수 있다)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeForecast {
    pub id: uuid::Uuid,
    pub node: String,
    pub cpu: Trend,
    pub memory: Trend,
    pub vcpus_alloc: Trend,
    pub memory_alloc: Trend,
    /// 데이터 디렉터리 파일 시스템(`fs_used` / `fs_total`)
    pub data_fs: Trend,
}

/// `GET /forecast`의 풀 하나(그 풀이 `ready`인 노드 하나의 기록)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PoolForecast {
    pub id: uuid::Uuid,
    pub pool: String,
    pub shared: bool,
    /// 기록을 읽은 노드 이름. 노드 로컬 풀은 노드마다 한 줄(그 노드의 디스크 값)이고 공유 풀은 한 줄이다.
    pub node: String,
    /// 사용 — 기준은 `pool_total`
    pub used: Trend,
    /// 프로비전(볼륨 크기 합) — 기준은 `pool_total`(씬 프로비전이 전체를 넘기 시작하는 날)
    pub provisioned: Trend,
}

/// `GET /forecast`가 다 읽지 못한 것
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ForecastPartial {
    /// 답하지 않은 노드 이름(정렬). 그 노드의 VM은 클러스터 수요에서 빠지고 노드 줄도 없다.
    pub unreachable: Vec<String>,
    /// 예측을 모르는 옛 노드 이름(정렬). 위와 같다.
    pub unsupported: Vec<String>,
    /// 기록을 읽을 수 있는 노드가 없거나 한 노드라도 읽지 못한 풀 이름(정렬 — 읽은 노드의 줄은 `pools`에 있다)
    pub unknown_pools: Vec<String>,
}

impl ForecastPartial {
    pub fn is_empty(&self) -> bool {
        self.unreachable.is_empty() && self.unsupported.is_empty()
    }
}

/// 예측의 할당 기준 비율이 어디서 왔나(계획 86)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum RatioSource {
    /// 설정 `overcommit`(노드마다 실효 CPU·메모리 비율 — 할당 vCPU 기준 = 공유 스레드 × CPU 비율, 할당 메모리 기준 = 보통
    /// 메모리 × 메모리 비율)
    Settings,
    /// 질의 `vcpu_ratio`("만약 이 비율이면")
    Query,
    /// 한도가 없음(옛 기본 — vCPU × 4.0, 메모리 × 1.0)
    Default,
}

/// `GET /forecast`의 응답
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ForecastResponse {
    /// 계산한 때(유닉스 ms). 같은 조건은 15분 동안 이 답을 다시 준다.
    pub generated_at: i64,
    pub window_days: u32,
    /// 할당 vCPU 기준의 비율. 설정을 따르면(`ratio_source: settings`) 클러스터 CPU 비율이다(덮어쓴 노드는 그 노드 값으로 셈).
    pub vcpu_ratio: f64,
    /// 비율이 어디서 왔나(계획 86). 옛 노드의 답에는 없다(늘 질의나 기본).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ratio_source: Option<RatioSource>,
    /// 설정을 따르면 클러스터 메모리 비율(할당 메모리 기준 = 보통 메모리 × 이것, 덮어쓴 노드는 그 노드 값)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub memory_ratio: Option<f64>,
    /// 기준을 읽은 Raft 리비전
    pub revision: u64,
    pub cluster: ClusterForecast,
    /// 위트니스가 아닌, 답한 노드(이름 순)
    pub nodes: Vec<NodeForecast>,
    /// 볼 수 있는 풀(이름 순)
    pub pools: Vec<PoolForecast>,
    pub partial: ForecastPartial,
}

/// 클러스터 추세는 노드가 빠졌으면(`partial`) `ok`를 `low_confidence`로 낮춘다(빠진 노드의 VM 수요를 모른다).
pub fn lower_if_partial(trend: &mut Trend, partial: &ForecastPartial) {
    if !partial.is_empty() && trend.status == TrendStatus::Ok {
        trend.status = TrendStatus::LowConfidence;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capacity::{CpuCapacity, MemoryCapacity};

    const H6: i64 = 6 * 3_600_000;
    /// 2026-12-01 12:00 UTC(오늘 = 그날)
    const NOW: i64 = 1_796_126_400_000;

    fn today() -> i64 {
        NOW.div_euclid(DAY_MS)
    }

    /// 오늘 앞 `n`일(가장 오래된 날부터) 하루 값 `f(x)`(x = 오늘부터의 날 수, 음수)
    fn days(n: i64, f: impl Fn(i64) -> Option<f64>) -> Vec<DayValue> {
        (-n..0)
            .map(|x| DayValue {
                t: (today() + x) * DAY_MS,
                value: f(x),
            })
            .collect()
    }

    fn at(x: i64) -> i64 {
        (today() + x) * DAY_MS
    }

    fn fit28(d: &[DayValue], cap: f64) -> Trend {
        fit(d, cap, TrendUnit::Mib, NOW, 28, HORIZON_CAP_DAYS)
    }

    #[test]
    fn days_fold_the_busiest_cell_and_need_three_of_four() {
        let day0 = 20_000 * DAY_MS;
        let cell = |k: i64, avg: Option<f64>, max: Option<f64>| Hour6Cell {
            start: day0 + k * H6,
            avg,
            max,
        };
        let cells = vec![
            // 날 0: 4칸 모두 — 사용은 AVG의 최대, 수준은 MAX의 최대
            cell(0, Some(1.0), Some(5.0)),
            cell(1, Some(3.0), Some(4.0)),
            cell(2, Some(2.0), Some(9.0)),
            cell(3, Some(1.0), Some(2.0)),
            // 날 1: 3칸만 앎 — 값 있음
            cell(4, Some(7.0), None),
            cell(5, None, None),
            cell(6, Some(6.0), Some(6.5)),
            cell(7, Some(5.0), Some(5.5)),
            // 날 2: 2칸 모름 — 뺀다(0으로 채우지 않음)
            cell(8, Some(100.0), Some(100.0)),
            cell(9, None, None),
            cell(10, None, None),
            cell(11, Some(100.0), Some(100.0)),
        ];
        let usage = fold_daily(&cells, DayKind::Usage);
        assert_eq!(
            usage,
            vec![
                DayValue {
                    t: day0,
                    value: Some(3.0)
                },
                DayValue {
                    t: day0 + DAY_MS,
                    value: Some(7.0)
                },
                DayValue {
                    t: day0 + 2 * DAY_MS,
                    value: None
                },
            ]
        );
        let level = fold_daily(&cells, DayKind::Level);
        assert_eq!(level[0].value, Some(9.0));
        // MAX가 없는 칸은 AVG로
        assert_eq!(level[1].value, Some(7.0));
        assert_eq!(level[2].value, None);
        // 차례가 섞여도 같다.
        let mut shuffled = cells.clone();
        shuffled.reverse();
        assert_eq!(fold_daily(&shuffled, DayKind::Usage), usage);
        assert!(fold_daily(&[], DayKind::Usage).is_empty());
    }

    #[test]
    fn cells_come_from_an_hour6_column() {
        let cf = Cf {
            avg: vec![Some(1.0), None, Some(f32::NAN)],
            max: vec![Some(2.0), Some(3.0)],
            min: vec![],
        };
        let cells = cells_from_cf(H6 * 10, &cf);
        assert_eq!(cells.len(), 3);
        assert_eq!(
            cells[0],
            Hour6Cell {
                start: H6 * 10,
                avg: Some(1.0),
                max: Some(2.0)
            }
        );
        assert_eq!((cells[1].avg, cells[1].max), (None, Some(3.0)));
        assert_eq!(
            (cells[2].start, cells[2].avg, cells[2].max),
            (H6 * 12, None, None)
        );
    }

    /// 알려진 직선: 하루 +10씩, 오늘 값 500(어제 490), 기준 1000 → 가득은 50일 뒤, 주의(800)는 30일 뒤.
    #[test]
    fn a_known_line_gives_exact_days() {
        let d = days(28, |x| Some(500.0 + 10.0 * x as f64));
        let t = fit28(&d, 1000.0);
        assert_eq!(t.status, TrendStatus::Ok);
        assert_eq!(t.days_used, 28);
        assert_eq!(t.days_missing, 0);
        assert_eq!(t.horizon_days, 84);
        assert!((t.slope_per_day.unwrap() - 10.0).abs() < 1e-9);
        assert!((t.intercept.unwrap() - 500.0).abs() < 1e-9);
        assert!((t.r2.unwrap() - 1.0).abs() < 1e-12);
        assert!(!t.unsteady);
        assert_eq!(t.current, Some(490.0));
        assert_eq!(t.warn_at, Some(at(30)));
        assert_eq!(t.full_at, Some(at(50)));
        // 잡음이 없으면 구간 폭이 0이다.
        assert_eq!(
            t.full_range,
            Some(FullRange {
                early: at(50),
                late: Some(at(50))
            })
        );
        assert_eq!(t.daily.len(), 28);
        assert_eq!(t.daily[0].t, at(-28));
        assert_eq!(t.daily[27].t, at(-1));
    }

    /// 경계: 알려진 날 6일은 자료 모자람(1일 더), 7일은 낮은 신뢰, 13일도 낮은 신뢰, 14일부터 `ok`.
    #[test]
    fn data_boundaries_6_7_13_14() {
        let line = |x: i64| Some(500.0 + 10.0 * x as f64);
        let only = |n: i64| days(28, move |x| if x >= -n { line(x) } else { None });
        let t6 = fit28(&only(6), 1000.0);
        assert_eq!(t6.status, TrendStatus::InsufficientData);
        assert_eq!((t6.days_used, t6.days_missing, t6.days_needed), (6, 22, 1));
        assert_eq!(t6.slope_per_day, None);
        assert_eq!(t6.full_at, None);
        assert_eq!(t6.current, Some(490.0));
        let t7 = fit28(&only(7), 1000.0);
        assert_eq!(t7.status, TrendStatus::BeyondHorizon);
        assert_eq!(t7.days_needed, 0);
        assert_eq!(t7.horizon_days, 21);
        // 가득(50일 뒤)이 지평선 21일보다 멀다 → 낮은 신뢰가 아니라 지평선 밖. 기준을 낮추면 낮은 신뢰.
        let t7 = fit28(&only(7), 600.0);
        assert_eq!(t7.status, TrendStatus::LowConfidence);
        assert_eq!(t7.full_at, Some(at(10)));
        let t13 = fit28(&only(13), 600.0);
        assert_eq!(t13.status, TrendStatus::LowConfidence);
        let t14 = fit28(&only(14), 600.0);
        assert_eq!(t14.status, TrendStatus::Ok);
        // 빈 입력
        let none = fit28(&[], 600.0);
        assert_eq!(none.status, TrendStatus::InsufficientData);
        assert_eq!(
            (none.days_used, none.days_needed, none.current),
            (0, 7, None)
        );
        assert_eq!(none.daily.len(), 28);
    }

    /// 지평선: 관찰 기간의 세 배(28일 → 84일)보다 먼 날은 말하지 않는다. 365일 상한.
    #[test]
    fn dates_beyond_three_times_the_observation_are_refused() {
        // 하루 +1, 오늘 500, 기준 600 → 100일 뒤(84일 밖). 주의(480)는 이미 넘음.
        let d = days(28, |x| Some(500.0 + x as f64));
        let t = fit28(&d, 600.0);
        assert_eq!(t.status, TrendStatus::BeyondHorizon);
        assert_eq!((t.full_at, t.full_range, t.warn_at), (None, None, None));
        // 기준 580 → 80일 뒤, 지평선 안
        let t = fit28(&d, 580.0);
        assert_eq!(t.status, TrendStatus::Ok);
        assert_eq!(t.full_at, Some(at(80)));
        // 주의 선은 지평선 안이면 가득이 지평선 밖이어도 낸다: 기준 1000 → 주의 800은 300일 뒤 — 밖.
        let d = days(28, |x| Some(500.0 + 5.0 * x as f64));
        let t = fit28(&d, 1000.0);
        assert_eq!(t.status, TrendStatus::BeyondHorizon);
        assert_eq!(t.warn_at, Some(at(60)));
        // 365일 상한: 91일 창 × 3 = 273일, 상한을 100으로 주면 100일
        let d = days(91, |x| Some(500.0 + x as f64));
        let t = fit(&d, 2000.0, TrendUnit::Mib, NOW, 91, HORIZON_CAP_DAYS);
        assert_eq!(t.horizon_days, 273);
        let t = fit(&d, 2000.0, TrendUnit::Mib, NOW, 91, 100);
        assert_eq!(t.horizon_days, 100);
        assert_eq!(t.status, TrendStatus::BeyondHorizon);
    }

    #[test]
    fn flat_and_shrinking_are_no_growth() {
        let flat = days(28, |_| Some(500.0));
        let t = fit28(&flat, 1000.0);
        assert_eq!(t.status, TrendStatus::NoGrowth);
        assert_eq!(t.slope_per_day, Some(0.0));
        assert_eq!((t.full_at, t.warn_at), (None, None));
        let down = days(28, |x| Some(500.0 - 3.0 * x as f64));
        assert_eq!(fit28(&down, 1000.0).status, TrendStatus::NoGrowth);
        // 지평선 84일 동안 기준의 1 %(10)도 안 늘면 늘지 않는 것이다: 하루 0.1 → 8.4
        let tiny = days(28, |x| Some(500.0 + 0.1 * x as f64));
        assert_eq!(fit28(&tiny, 1000.0).status, TrendStatus::NoGrowth);
    }

    #[test]
    fn already_full_wins_over_the_line() {
        let d = days(28, |x| Some(1200.0 - x as f64));
        let t = fit28(&d, 1000.0);
        assert_eq!(t.status, TrendStatus::AlreadyFull);
        assert_eq!(t.current, Some(1201.0));
        assert_eq!(t.full_at, None);
        // 기준이 0이면(공유 스레드 없음·풀 전체 0) 가득이 아니라 "기준 없음"이다(경보도 울리지 않음, 리뷰 1).
        for cap in [0.0, f64::NAN] {
            let t = fit28(&days(28, |_| Some(1.0)), cap);
            assert_eq!(t.status, TrendStatus::NoBaseline);
            assert_eq!((t.full_at, t.warn_at), (None, None));
        }
        // 자료가 모자라면 그것이 먼저다.
        assert_eq!(
            fit28(&days(3, |_| Some(1.0)), 0.0).status,
            TrendStatus::InsufficientData
        );
    }

    /// 계단(큰 이전)과 튀는 날은 R²를 낮춘다 — `ok`여도 흔들림 표시.
    #[test]
    fn steps_and_spikes_are_unsteady() {
        let spiky = days(28, |x| {
            Some(if x % 2 == 0 { 400.0 } else { 700.0 } + x as f64 * 2.0)
        });
        let t = fit28(&spiky, 900.0);
        assert!(t.r2.unwrap() < UNSTEADY_R2, "{:?}", t.r2);
        assert!(t.unsteady);
        let step = days(28, |x| Some(if x < -14 { 300.0 } else { 600.0 }));
        let t = fit28(&step, 2000.0);
        assert!(t.r2.unwrap() < 0.9);
        assert!(t.slope_per_day.unwrap() > 0.0);
    }

    /// 빈 날·NaN 날은 빼고 맞춘다(빠진 수를 센다).
    #[test]
    fn missing_and_nan_days_are_skipped() {
        let d = days(28, |x| match x {
            -5 | -6 => None,
            -7 => Some(f64::NAN),
            x => Some(500.0 + 10.0 * x as f64),
        });
        let t = fit28(&d, 1000.0);
        assert_eq!((t.days_used, t.days_missing), (25, 3));
        assert_eq!(t.full_at, Some(at(50)));
        // 창 밖의 날은 보지 않는다.
        let mut wide = days(60, |x| {
            Some(if x < -28 {
                9999.0
            } else {
                500.0 + 10.0 * x as f64
            })
        });
        assert_eq!(fit28(&wide, 1000.0).full_at, Some(at(50)));
        // 오늘(끝나지 않은 날)도 보지 않는다.
        wide.push(DayValue {
            t: at(0),
            value: Some(9999.0),
        });
        assert_eq!(fit28(&wide, 1000.0), fit28(&wide[..60], 1000.0));
    }

    /// 고정 씨앗 xorshift + Box-Muller(새 의존성 없이)
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            ((self.0 >> 11) as f64 + 0.5) / (1u64 << 53) as f64
        }

        fn normal(&mut self) -> f64 {
            let (u, v) = (self.next(), self.next());
            (-2.0 * u.ln()).sqrt() * (2.0 * std::f64::consts::PI * v).cos()
        }
    }

    /// 잡음 직선 1000번: 참 직선이 기준에 닿는 날(40일 뒤)이 80 % 구간 안에 드는 몫이 75 % 이상이다.
    #[test]
    fn noisy_lines_are_covered_by_the_range() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let (cap, slope, today_value, sigma) = (1000.0, 10.0, 600.0, 25.0);
        let true_full = ((cap - today_value) / slope) as i64;
        let mut covered = 0;
        for _ in 0..1000 {
            let noise: Vec<f64> = (0..28).map(|_| rng.normal() * sigma).collect();
            let d = days(28, |x| {
                Some(today_value + slope * x as f64 + noise[(x + 28) as usize])
            });
            let t = fit28(&d, cap);
            let Some(range) = t.full_range else {
                continue;
            };
            let late = range.late.unwrap_or(i64::MAX);
            if range.early <= at(true_full) && at(true_full) <= late {
                covered += 1;
            }
        }
        assert!(covered >= 750, "covered {covered} of 1000");
    }

    #[test]
    fn same_input_same_answer() {
        let d = days(28, |x| Some(500.0 + 7.0 * x as f64 + (x % 3) as f64 * 11.0));
        let a = serde_json::to_string(&fit28(&d, 1000.0)).unwrap();
        let b = serde_json::to_string(&fit28(&d, 1000.0)).unwrap();
        assert_eq!(a, b);
        let mut rev = d.clone();
        rev.reverse();
        assert_eq!(serde_json::to_string(&fit28(&rev, 1000.0)).unwrap(), a);
    }

    #[test]
    fn trend_json_leaves_out_empty_fields() {
        let t = fit28(&[], 100.0);
        let json = serde_json::to_value(&t).unwrap();
        assert_eq!(json["status"], "insufficient_data");
        assert_eq!(json["unit"], "mib");
        assert_eq!(json["days_needed"], 7);
        for k in [
            "current",
            "slope_per_day",
            "r2",
            "unsteady",
            "warn_at",
            "full_at",
            "full_range",
        ] {
            assert!(json.get(k).is_none(), "{k}");
        }
        assert_eq!(serde_json::from_value::<Trend>(json).unwrap(), t);
    }

    #[test]
    fn t_table() {
        assert_eq!(t90(0), f64::INFINITY);
        assert_eq!(t90(1), 3.078);
        assert_eq!(t90(26), 1.315);
        assert_eq!(t90(30), 1.310);
        assert_eq!(t90(31), 1.282);
    }

    fn node_cap(
        online: bool,
        threads: u32,
        reserved: u32,
        dedicated: u32,
        mem: u64,
        pages: u64,
    ) -> NodeCapacity {
        NodeCapacity {
            id: uuid::Uuid::nil(),
            node: "n".into(),
            online,
            cpu: CpuCapacity {
                threads,
                reserved,
                dedicated_total: dedicated,
                ..Default::default()
            },
            memory: MemoryCapacity {
                total_mib: mem,
                reserved_mib: pages,
                ..Default::default()
            },
            numa: vec![],
            storage: vec![],
            disks: vec![],
            limits: None,
        }
    }

    #[test]
    fn baselines_use_shared_threads_and_normal_memory() {
        let a = node_cap(true, 16, 2, 4, 65_536, 8_192);
        let b = node_cap(true, 8, 0, 0, 32_768, 0);
        let off = node_cap(false, 64, 0, 0, 262_144, 0);
        assert_eq!(
            node_baseline(&a, 4.0),
            Baseline {
                cpu_cores: 10.0,
                node_cpu_cores: 14.0,
                memory_mib: 57_344.0,
                alloc_memory_mib: 57_344.0,
                hugepages_mib: 8_192.0,
                vcpus: 40.0
            }
        );
        assert_eq!(
            cluster_baseline(&[a, b, off], 2.0),
            Baseline {
                cpu_cores: 18.0,
                node_cpu_cores: 22.0,
                memory_mib: 90_112.0,
                alloc_memory_mib: 90_112.0,
                hugepages_mib: 8_192.0,
                vcpus: 36.0
            }
        );
        // 예약이 스레드보다 많아도 0
        assert_eq!(
            node_baseline(&node_cap(true, 2, 4, 0, 0, 8), 4.0).cpu_cores,
            0.0
        );
    }
}
