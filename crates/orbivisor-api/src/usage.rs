//! 사용량 질의·내보내기(계획 87-4 — 설계 §7): `GET /usage/vms`(VM마다 기간 합), `/usage/vms/{key}`(VM 하나 — 지운 것도:
//! 할당 구간·단계 막대·합계), `/usage/folders`(구간마다 그때 폴더로 나눈 폴더별 합, 하위 포함), `/usage/volumes`(붙지 않은
//! 볼륨의 GiB·시간), `/usage/export`(같은 질의를 CSV·JSON으로 흘려 냄 — 같은 질의·같은 장부면 바이트까지 같다).
//!
//! - **기간**: 고정 기간(롤링 `1h`·`1d`·`1w`·`1mo`·`1y`, 달력 `today`…`prev_year`) 또는 `from`·`until`(유닉스 ms·RFC 3339),
//!   시간대 `tz`(IANA, 기본 UTC)로 달력 경계를 자른다. 끝은 지금에서 묶는다. 할당 구간은 ms로 정확하고 사용 칸은 시작이 기간 안인
//!   UTC 정시 칸이다(덮은 창 `window`).
//! - **지금 시간**: 아직 닫지 않은 시간이 창에 있으면 노드마다 열린 칸(`ReadOpenUsage`)을 모아 더하고 `open`을 단다.
//! - **권한**(설계 §7.2): 구간마다 그때 폴더의 `system.read`(지운 폴더는 루트). 볼 수 없는 구간은 빼고 수를 `hidden_segments`로.
//! - **장부**: 이 노드의 곁 장부, 관찰 노드이거나 빈 구간이 있으면 빈틈 없는 구성원의 장부([`source`]).
//! - 모든 노드가 기능 `metering`을 알 때만 — 아니면 404 `metering_unavailable`.

mod calc;
pub(crate) mod export;
pub(crate) mod ledger;
mod source;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Instant;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use orbivisor_cluster::metering::SubjectInfo;
use orbivisor_types::authz::Privilege;
use orbivisor_types::authz_eval::{AuthzTarget, FolderNode};
use orbivisor_types::folder::{FolderKind, FolderSpec};
use orbivisor_types::metering::{
    BillingShape, ChangedBy, EventKind, MAX_PERIODS, MS_PER_DAY, MS_PER_HOUR, MS_PER_YEAR,
    MeterEvent, NamedPeriod, PoolRef, Power, Step, SubjectKind, periods,
};
use orbivisor_types::node::{METERING, NodeSpec, all_have};
use orbivisor_types::resource::Kind;
use orbivisor_types::vm::VmSpec;
use serde::{Deserialize, Serialize, Serializer};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::Principal;
use crate::authz::Subject;
use crate::error::{ApiError, Json, Query};
use crate::limit::ClientIp;
use crate::state::AppState;

use calc::{Acc, OpenSlots, Seg, VmCalc, Window};
use source::{Source, Subjects};

/// 질의 범위 한도(설계 §7.1 — 10년)
const MAX_RANGE_MS: u64 = 10 * MS_PER_YEAR;
/// 노드가 시간 H를 닫는 때(H 끝 + 2분 — 87-3)
const SEAL_AFTER_MS: u64 = MS_PER_HOUR + 120_000;
/// 확정: 기간 끝 + 7일(설계 §5.5)
const FINAL_AFTER_MS: u64 = 7 * MS_PER_DAY;
/// 목록 한 쪽의 기본·최대 줄 수
const DEFAULT_PER_PAGE: usize = 100;
const MAX_PER_PAGE: usize = 1000;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

// ---------------------------------------------------------------- 질의 조건

/// 사용량 질의의 조건(모든 `/usage` 끝점이 같은 이름을 쓴다 — 끝점에 없는 조건은 무시한다)
#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct UsageQuery {
    /// 고정 기간: 롤링 `1h`·`1d`·`1w`·`1mo`·`1y`(지금 끝), 달력 `today`·`yesterday`·`this_week`·`prev_week`·`this_month`·
    /// `prev_month`·`this_year`·`prev_year`, 또는 `custom`(`from`·`until`). `from`이 없으면 기본 `this_month`
    pub period: Option<String>,
    /// 시작(유닉스 밀리초 또는 RFC 3339)
    pub from: Option<String>,
    /// 끝(유닉스 밀리초 또는 RFC 3339, 없으면 지금 — 지금 뒤면 지금)
    pub until: Option<String>,
    /// 달력 경계의 시간대(IANA 이름, 기본 `UTC`)
    pub tz: Option<String>,
    /// 이 폴더(VM 폴더 id)와 그 아래에 있던 구간만
    pub folder: Option<Uuid>,
    /// 이름에 이 글자가 든 VM만(대소문자 무시)
    pub q: Option<String>,
    /// 쉼표로: `deleted`(지운 VM·볼륨도), `templates`(템플릿이던 구간도), `energy`(내보내기 끝에 `energy_kwh`·`co2_kg` 열),
    /// `gpu`(내보내기 끝에 GPU 풀·프로필마다 `gpu_hours_<풀>[_<프로필>]` 열 — 계획 94)
    pub include: Option<String>,
    /// 정렬: `name`(기본)·`folder`, 또는 값(큰 것부터): `running_hours`·`vcpu_hours_allocated`·`vcpu_hours_running`·
    /// `memory_gib_hours_allocated`·`memory_gib_hours_running`·`disk_gib_hours`·`cpu_seconds`·`disk_read_bytes`·
    /// `disk_write_bytes`·`net_rx_bytes`·`net_tx_bytes`·`net_rx_packets`·`net_tx_packets`·`coverage`·`energy_kwh`·`co2_kg`
    pub sort: Option<String>,
    /// 쪽(1부터)
    pub page: Option<usize>,
    /// 쪽마다 줄 수(1~1000, 기본 100)
    pub per_page: Option<usize>,
    /// VM 하나의 단계 막대: `hour`·`day`·`week`·`month`·`year`(기본 — 기간 2일까지 시간, 62일까지 날, 2년까지 달, 그 위 해)
    pub step: Option<String>,
    /// 볼륨: `false`면 붙지 않은 동안만, `true`면 붙은 동안만, 없으면 전부
    pub attached: Option<bool>,
    /// 내보내기: `vms`·`vm`·`folders`·`volumes`
    pub kind: Option<String>,
    /// 내보내기: `csv`(기본)·`json`
    pub format: Option<String>,
    /// 내보내기 `kind=vm`의 VM(id 또는 이름)
    pub vm: Option<String>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Include {
    deleted: bool,
    templates: bool,
    /// 내보내기 전력 열(계획 93-3)
    energy: bool,
    /// 내보내기 GPU 시간 열(계획 94)
    gpu: bool,
}

fn parse_include(s: Option<&str>) -> Result<Include, ApiError> {
    let mut inc = Include::default();
    for part in s.unwrap_or("").split(',').map(str::trim) {
        match part {
            "" => {}
            "deleted" => inc.deleted = true,
            "templates" => inc.templates = true,
            "energy" => inc.energy = true,
            "gpu" => inc.gpu = true,
            other => {
                return Err(ApiError::bad_request(format!(
                    "unknown include {other:?} (deleted, templates, energy, gpu)"
                )));
            }
        }
    }
    Ok(inc)
}

/// 시각 인자: 유닉스 밀리초 또는 RFC 3339
fn parse_time(s: &str, what: &str) -> Result<u64, ApiError> {
    if let Ok(ms) = s.parse::<u64>() {
        return Ok(ms);
    }
    let t = time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339)
        .map_err(|_| {
            ApiError::bad_request(format!(
                "{what} {s:?} is not unix milliseconds or an RFC 3339 time"
            ))
        })?;
    u64::try_from(t.unix_timestamp_nanos() / 1_000_000)
        .map_err(|_| ApiError::bad_request(format!("{what} is before 1970")))
}

/// 시각을 ISO 8601 UTC 글로(`2026-12-03T05:00:00Z`)
pub(crate) fn iso(ms: u64) -> String {
    time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .ok()
        .and_then(|t| {
            t.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_else(|| ms.to_string())
}

/// 고른 기간: [from, until)(끝은 지금으로 묶음)과 시간대
#[derive(Debug, Clone, PartialEq, Eq)]
struct Range {
    from_ms: u64,
    until_ms: u64,
    tz: String,
}

fn range_of(q: &UsageQuery, now: u64) -> Result<Range, ApiError> {
    let tz = q.tz.clone().unwrap_or_else(|| "UTC".into());
    let bad = |e: orbivisor_types::metering::MeteringError| ApiError::bad_request(e.to_string());
    let named = match q.period.as_deref() {
        Some("custom") => None,
        Some(p) => Some(NamedPeriod::parse(p).map_err(bad)?),
        None if q.from.is_none() && q.until.is_none() => Some(NamedPeriod::ThisMonth),
        None => None,
    };
    let (from_ms, until_ms) = match named {
        Some(p) => {
            if q.from.is_some() || q.until.is_some() {
                return Err(ApiError::bad_request(
                    "give either a period or from/until, not both",
                ));
            }
            p.resolve(now, &tz).map_err(bad)?
        }
        None => {
            let from = q
                .from
                .as_deref()
                .ok_or_else(|| ApiError::bad_request("from is required with a custom period"))?;
            let from = parse_time(from, "from")?;
            let until = match q.until.as_deref() {
                Some(u) => parse_time(u, "until")?,
                None => now,
            };
            // 시간대 이름을 여기서도 본다(달력 기간이 아니어도 단계 막대·내보내기 열이 쓴다).
            periods(0, 0, Step::Day, &tz).map_err(bad)?;
            (from, until)
        }
    };
    let until_ms = until_ms.min(now);
    if from_ms >= until_ms {
        return Err(ApiError::bad_request(
            "the period is empty (from must be before until and before now)",
        ));
    }
    if until_ms - from_ms > MAX_RANGE_MS {
        return Err(ApiError::bad_request("the period is longer than 10 years"));
    }
    Ok(Range {
        from_ms,
        until_ms,
        tz,
    })
}

fn parse_step(s: Option<&str>, range: &Range) -> Result<Step, ApiError> {
    Ok(match s {
        Some("hour") => Step::Hour,
        Some("day") => Step::Day,
        Some("week") => Step::Week,
        Some("month") => Step::Month,
        Some("year") => Step::Year,
        Some(other) => {
            return Err(ApiError::bad_request(format!(
                "unknown step {other:?} (hour, day, week, month, year)"
            )));
        }
        None => {
            let len = range.until_ms - range.from_ms;
            if len <= 2 * MS_PER_DAY {
                Step::Hour
            } else if len <= 62 * MS_PER_DAY {
                Step::Day
            } else if len <= 2 * MS_PER_YEAR {
                Step::Month
            } else {
                Step::Year
            }
        }
    })
}

// ---------------------------------------------------------------- 응답

fn u128_str<S: Serializer>(v: &u128, s: S) -> Result<S::Ok, S::Error> {
    s.collect_str(v)
}

/// 천분수를 수로(고정 셋째 자리 — 반올림은 정수에서 한 번)
fn milli(v: u128) -> f64 {
    v as f64 / 1000.0
}

/// 기간 합. 시간·GiB·초는 소수 셋째 자리로 반올림한 값(정수에서 한 번), 원 정수 칸(`*_ms`·`cpu_ns`)으로 다시 셀 수 있다.
/// 128비트 정수 칸은 글이다(JavaScript 수의 정밀도 밖).
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct UsageAmounts {
    /// 돌던 시간
    pub running_hours: f64,
    /// vCPU·시간(할당 — 있던 동안, 전원 무관)
    pub vcpu_hours_allocated: f64,
    /// vCPU·시간(실행 — 돌던 동안)
    pub vcpu_hours_running: f64,
    /// 메모리 GiB·시간(할당, GiB = 1024 MiB)
    pub memory_gib_hours_allocated: f64,
    /// 메모리 GiB·시간(실행)
    pub memory_gib_hours_running: f64,
    /// 붙은 볼륨 GiB·시간(전원 무관)
    pub disk_gib_hours: f64,
    /// QEMU 프로세스 CPU 초
    pub cpu_seconds: f64,
    pub disk_read_bytes: u64,
    pub disk_write_bytes: u64,
    pub disk_read_ops: u64,
    pub disk_write_ops: u64,
    /// 게스트 기준 받은 바이트
    pub net_rx_bytes: u64,
    pub net_tx_bytes: u64,
    pub net_rx_packets: u64,
    pub net_tx_packets: u64,
    /// 덮은 비율(0~1, 소수 셋째 자리): 측정이 덮은 시간 ÷ 사용 창 안에서 돌던 시간
    pub coverage: f64,
    /// 품질 표시(`partial`·`counter_reset`·`estimated`·`late`·`clock_skew`·`no_tap`·`no_blockstats`·`before_start`·
    /// `power_estimated`)
    pub quality: Vec<String>,
    pub present_ms: u64,
    pub running_ms: u64,
    #[serde(serialize_with = "u128_str")]
    #[schema(value_type = String)]
    pub vcpu_ms_allocated: u128,
    #[serde(serialize_with = "u128_str")]
    #[schema(value_type = String)]
    pub vcpu_ms_running: u128,
    #[serde(serialize_with = "u128_str")]
    #[schema(value_type = String)]
    pub memory_mib_ms_allocated: u128,
    #[serde(serialize_with = "u128_str")]
    #[schema(value_type = String)]
    pub memory_mib_ms_running: u128,
    #[serde(serialize_with = "u128_str")]
    #[schema(value_type = String)]
    pub disk_byte_ms: u128,
    pub cpu_ns: u64,
    pub measured_ms: u64,
    /// VM 전력 몫의 kWh(소수 셋째 자리, 계획 93-3 — 0이면 빠짐: 전력을 재지 않았거나 기능이 없는 클러스터)
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    #[schema(default)]
    pub energy_kwh: f64,
    /// 그 탄소 kg(잰 때의 강도, 소수 셋째 자리 — 0이면 빠짐)
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    #[schema(default)]
    pub co2_kg: f64,
    /// GPU 풀·프로필마다 GPU 단위·시간(계획 94 — 내보내기 `include=gpu`의 `gpu_hours_*` 열과 같은 값, 풀·프로필 차례). GPU를 쓰지
    /// 않았으면 빠짐.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(default)]
    pub gpu: Vec<UsageGpuHours>,
}

/// GPU 풀·프로필 하나의 GPU 단위·시간
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct UsageGpuHours {
    pub pool: String,
    /// vGPU 형식·MIG 프로필(passthrough는 없다)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub profile: Option<String>,
    /// GPU 단위·시간(소수 셋째 자리)
    pub hours: f64,
}

fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}

impl UsageAmounts {
    fn of(acc: &Acc, before_start: bool) -> Self {
        let a = &acc.alloc;
        let u = &acc.usage;
        Self {
            running_hours: milli(a.running_hours_milli()),
            vcpu_hours_allocated: milli(a.vcpu_hours_milli(false)),
            vcpu_hours_running: milli(a.vcpu_hours_milli(true)),
            memory_gib_hours_allocated: milli(a.memory_gib_hours_milli(false)),
            memory_gib_hours_running: milli(a.memory_gib_hours_milli(true)),
            disk_gib_hours: milli(a.disk_gib_hours_milli()),
            cpu_seconds: milli(acc.cpu_seconds_milli()),
            disk_read_bytes: u.disk_read_bytes,
            disk_write_bytes: u.disk_write_bytes,
            disk_read_ops: u.disk_read_ops,
            disk_write_ops: u.disk_write_ops,
            net_rx_bytes: u.net_rx_bytes,
            net_tx_bytes: u.net_tx_bytes,
            net_rx_packets: u.net_rx_packets,
            net_tx_packets: u.net_tx_packets,
            coverage: milli(acc.coverage_milli()),
            quality: acc
                .quality(before_start)
                .names()
                .into_iter()
                .map(String::from)
                .collect(),
            present_ms: a.present_ms,
            running_ms: a.running_ms,
            vcpu_ms_allocated: a.vcpu_ms_allocated,
            vcpu_ms_running: a.vcpu_ms_running,
            memory_mib_ms_allocated: a.memory_mib_ms_allocated,
            memory_mib_ms_running: a.memory_mib_ms_running,
            disk_byte_ms: a.disk_byte_ms,
            cpu_ns: u.cpu_ns,
            measured_ms: u.measured_ms,
            energy_kwh: milli(acc.energy_kwh_milli()),
            co2_kg: milli(acc.co2_kg_milli()),
            gpu: {
                let mut gpu: Vec<UsageGpuHours> = u
                    .gpu
                    .iter()
                    .filter(|g| g.seconds > 0)
                    .map(|g| UsageGpuHours {
                        pool: g.pool.clone(),
                        profile: g.profile.clone(),
                        hours: milli(orbivisor_types::metering::round_div3(
                            u128::from(g.seconds),
                            3600,
                        )),
                    })
                    .collect();
                gpu.sort_by(|a, b| (&a.pool, &a.profile).cmp(&(&b.pool, &b.profile)));
                gpu
            },
        }
    }
}

/// 사용 칸이 덮은 창
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct UsageWindow {
    pub from_ms: u64,
    pub until_ms: u64,
}

/// 모든 사용량 답의 머리
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct UsagePeriod {
    /// 할당 구간 창 [from, until)(유닉스 ms — 끝은 지금으로 묶임)
    pub from_ms: u64,
    pub until_ms: u64,
    pub tz: String,
    /// 사용 칸(UTC 정시 칸)이 덮은 창
    pub window: UsageWindow,
    /// 경계가 모두 정시다(정시가 아닌 시간대 오프셋·접은 날 합이면 거짓 — 사용 칸은 시간·날 단위로 맞춰진다)
    pub hour_aligned: bool,
    /// 아직 닫지 않은 시간(노드의 열린 칸)을 더했다 — 확정 아님
    pub open: bool,
    /// 확정: 끝 + 7일이 지났고 열린 칸이 없다(청구서에 쓸 기간)
    #[serde(rename = "final")]
    pub is_final: bool,
    /// 계량을 처음 켠 시각(없으면 아직 켜지 않음)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub started_ms: Option<u64>,
    /// 볼 수 없는 폴더에 있던 구간 수(그 몫은 빠졌다)
    pub hidden_segments: u64,
}

/// VM 한 줄
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct UsageVmRow {
    pub vm: Uuid,
    /// 기간 안 마지막 이름
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub folder: Option<Uuid>,
    /// 그때 폴더 경로(루트면 `/`)
    pub folder_path: String,
    /// 지금은 지운 VM
    pub deleted: bool,
    pub template: bool,
    #[serde(flatten)]
    pub amounts: UsageAmounts,
}

/// `GET /usage/vms`
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct UsageVmList {
    #[serde(flatten)]
    pub period: UsagePeriod,
    /// 거른 뒤 모든 줄 수(쪽과 무관)
    pub total_rows: usize,
    /// 거른 모든 줄의 합(쪽과 무관)
    pub totals: UsageAmounts,
    pub rows: Vec<UsageVmRow>,
}

/// 할당 구간 하나(VM 하나 질의)
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct UsageSegment {
    pub from_ms: u64,
    pub until_ms: u64,
    #[serde(flatten)]
    pub shape: BillingShape,
    /// 그때 폴더 경로
    pub folder_path: String,
    /// 이 구간을 연 바뀜의 출처(없으면 시스템)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub changed_by: Option<ChangedBy>,
    pub raft_index: u64,
    /// 시각이 앞서 본 리더 시각이다(출처 없는 쓰기)
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub approx_time: bool,
}

/// 붙어 있던 볼륨의 크기 구간
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct UsageDisk {
    pub volume: Uuid,
    pub name: String,
    pub from_ms: u64,
    pub until_ms: u64,
    pub size_bytes: u64,
    pub pool: PoolRef,
    pub power: Power,
}

/// 단계 막대 하나
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct UsageBar {
    pub from_ms: u64,
    pub until_ms: u64,
    /// 그 조각이 시작한 지역 날짜·시각(`2026-12-03`, `2026-12`, `2026-12-03 14:00`)
    pub label: String,
    #[serde(flatten)]
    pub amounts: UsageAmounts,
}

/// `GET /usage/vms/{key}`
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct UsageVmDetail {
    #[serde(flatten)]
    pub period: UsagePeriod,
    pub vm: Uuid,
    pub name: String,
    pub deleted: bool,
    pub step: Step,
    pub segments: Vec<UsageSegment>,
    pub disks: Vec<UsageDisk>,
    pub bars: Vec<UsageBar>,
    pub totals: UsageAmounts,
}

/// 폴더 한 줄(그 아래 폴더 포함)
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct UsageFolderRow {
    /// 없으면 루트
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub folder: Option<Uuid>,
    /// 경로(지금 있는 폴더는 지금 경로, 지운 폴더는 그때 경로)
    pub path: String,
    /// 지운 폴더(그 몫은 그 아래로 셈하지 않고 루트에만 든다)
    pub deleted: bool,
    /// 이 폴더와 그 아래에 있던 VM 수
    pub vms: usize,
    #[serde(flatten)]
    pub amounts: UsageAmounts,
}

/// `GET /usage/folders`
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct UsageFolderList {
    #[serde(flatten)]
    pub period: UsagePeriod,
    pub rows: Vec<UsageFolderRow>,
}

/// 볼륨 한 줄
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct UsageVolumeRow {
    pub volume: Uuid,
    pub name: String,
    pub pool: PoolRef,
    /// 풀의 폴더(그때)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    pub folder: Option<Uuid>,
    pub deleted: bool,
    /// 기간 안 마지막 크기
    pub size_bytes: u64,
    /// 고른 동안(붙지 않은·붙은·전부)의 길이
    pub ms: u64,
    pub gib_hours: f64,
    #[serde(serialize_with = "u128_str")]
    #[schema(value_type = String)]
    pub byte_ms: u128,
}

/// `GET /usage/volumes`
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct UsageVolumeList {
    #[serde(flatten)]
    pub period: UsagePeriod,
    pub rows: Vec<UsageVolumeRow>,
}

// ---------------------------------------------------------------- 권한

/// 보는 사람: 구간의 폴더에서 `system.read`가 있나(설계 §7.2)
struct Viewer {
    index: Arc<crate::authz::EffectiveIndex>,
    folders: HashMap<Uuid, FolderNode>,
}

impl Viewer {
    fn load(state: &AppState, principal: &Principal) -> Result<Self, ApiError> {
        Ok(Self {
            index: state.authz.index(Subject::from(principal))?,
            folders: state.authz.with_snapshot(|s| s.folders.clone())?,
        })
    }

    fn sees(&self, target: AuthzTarget) -> bool {
        self.index.get(&target).contains(Privilege::SystemRead)
    }

    /// 폴더 `folder`에 있던 VM `vm`의 구간. 지운 폴더면 루트 권한.
    fn sees_vm(&self, vm: Uuid, folder: Option<Uuid>) -> bool {
        match folder {
            Some(f) if !self.folders.contains_key(&f) => self.sees(AuthzTarget::Root),
            folder => self.sees(AuthzTarget::Object {
                kind: Kind::Vm,
                id: vm,
                folder,
            }),
        }
    }

    /// 풀 `pool`(폴더 `folder`)의 볼륨 구간. 풀을 모르거나 지운 폴더면 루트 권한.
    fn sees_pool(&self, pool: &PoolRef, folder: Option<Uuid>) -> bool {
        match (pool.id, folder) {
            (None, _) => self.sees(AuthzTarget::Root),
            (Some(_), Some(f)) if !self.folders.contains_key(&f) => self.sees(AuthzTarget::Root),
            (Some(id), folder) => self.sees(AuthzTarget::Object {
                kind: Kind::StoragePool,
                id,
                folder,
            }),
        }
    }

    /// `folder`가 `root`이거나 그 아래(지금 트리)
    fn within(&self, folder: Option<Uuid>, root: Uuid) -> bool {
        let mut cur = folder;
        for _ in 0..=orbivisor_types::folder::MAX_FOLDER_DEPTH {
            match cur {
                Some(f) if f == root => return true,
                Some(f) => cur = self.folders.get(&f).and_then(|n| n.parent),
                None => return false,
            }
        }
        false
    }
}

// ---------------------------------------------------------------- 셈

/// 질의 준비: 장부·주체·창
struct Prepared {
    source: Source,
    subjects: Subjects,
    range: Range,
    w: Window,
    active: Vec<(u64, u64)>,
    before_start: bool,
    now: u64,
}

/// 모든 노드가 기능 `metering`을 알 때만(섞인 판이면 장부가 없다 — 웹은 끝점이 없는 것처럼 다룬다)
fn gate(state: &AppState) -> Result<(), ApiError> {
    let nodes = state.cluster.list::<NodeSpec>()?.1;
    if all_have(&nodes, METERING) {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "metering_unavailable",
            "usage metering starts once every node runs a version that meters usage",
        ))
    }
}

async fn prepare(state: &AppState, q: &UsageQuery, now: u64) -> Result<Prepared, ApiError> {
    gate(state)?;
    let range = range_of(q, now)?;
    let (source, subjects) = source::open(state).await?;
    Ok(prepared(source, subjects, range, now))
}

fn prepared(source: Source, subjects: Subjects, range: Range, now: u64) -> Prepared {
    let w = Window::new(range.from_ms, range.until_ms, now);
    let active = calc::active_ms(&subjects.state.active);
    let before_start = active.first().is_none_or(|(a, _)| *a > range.from_ms);
    Prepared {
        source,
        subjects,
        range,
        w,
        active,
        before_start,
        now,
    }
}

impl Prepared {
    /// 창과 겹치는 주체(창 앞에 지운 것·창 뒤에 만든 것은 뺀다)
    fn subjects_in(&self, kind: SubjectKind) -> Vec<(Uuid, &SubjectInfo)> {
        self.subjects
            .subjects
            .iter()
            .filter(|(k, _, info)| {
                *k == kind
                    && info.first_at < self.range.until_ms
                    && !(info.last_kind == EventKind::Deleted && info.last_at <= self.range.from_ms)
            })
            .map(|(_, id, info)| (*id, info))
            .collect()
    }

    fn info(&self, kind: SubjectKind, id: Uuid) -> Option<&SubjectInfo> {
        self.subjects
            .subjects
            .iter()
            .find(|(k, i, _)| *k == kind && *i == id)
            .map(|(_, _, info)| info)
    }

    /// 창의 마지막 시간이 아직 닫히지 않았을 수 있다(노드의 열린 칸·대기열을 더해야 한다).
    fn open(&self) -> bool {
        self.w.end_hour > self.w.first_hour
            && (self.w.end_hour - 1) * MS_PER_HOUR + SEAL_AFTER_MS > self.now
    }

    fn period(&self, hidden: u64, daily_used: bool, extra_aligned: bool) -> UsagePeriod {
        let open = self.open();
        let r = &self.range;
        let until_aligned = r.until_ms.is_multiple_of(MS_PER_HOUR) || r.until_ms == self.now;
        let day_aligned =
            r.from_ms.is_multiple_of(MS_PER_DAY) && r.until_ms.is_multiple_of(MS_PER_DAY);
        UsagePeriod {
            from_ms: r.from_ms,
            until_ms: r.until_ms,
            tz: r.tz.clone(),
            window: UsageWindow {
                from_ms: self.w.usage_from_ms,
                until_ms: self.w.usage_until_ms,
            },
            hour_aligned: r.from_ms.is_multiple_of(MS_PER_HOUR)
                && until_aligned
                && (!daily_used || day_aligned)
                && extra_aligned,
            open,
            is_final: !open && r.until_ms + FINAL_AFTER_MS <= self.now,
            started_ms: self.active.first().map(|(a, _)| *a),
            hidden_segments: hidden,
        }
    }
}

/// VM들의 구간과 사용 몫. 돌려주는 참은 접은 날 합을 썼는지.
async fn compute_vms(
    state: &AppState,
    p: &Prepared,
    ids: &[Uuid],
    keep_hours: bool,
) -> Result<(BTreeMap<Uuid, VmCalc>, bool), ApiError> {
    let events = p.source.events(SubjectKind::Vm, ids).await?;
    let mut volume_ids = BTreeSet::new();
    for (_, list) in &events {
        for e in list {
            if let orbivisor_types::metering::Shape::Vm(s) = &e.shape {
                volume_ids.extend(s.disks.iter().copied());
            }
        }
    }
    let volume_ids: Vec<Uuid> = volume_ids.into_iter().collect();
    let volumes: BTreeMap<Uuid, Vec<MeterEvent>> = p
        .source
        .events(SubjectKind::Volume, &volume_ids)
        .await?
        .into_iter()
        .collect();
    let mut calcs: BTreeMap<Uuid, VmCalc> = BTreeMap::new();
    for (id, list) in &events {
        let segs = calc::vm_segments(list, &volumes, &p.w, &p.active);
        if !segs.is_empty() {
            calcs.insert(*id, VmCalc::new(segs, keep_hours));
        }
    }
    let daily_used = add_usage(state, p, &mut calcs).await?;
    Ok((calcs, daily_used))
}

/// 창의 시간 칸(장부 + 열린 칸)과 접은 날 합을 VM 셈에 담는다. 날 합을 썼으면 참.
async fn add_usage(
    state: &AppState,
    p: &Prepared,
    calcs: &mut BTreeMap<Uuid, VmCalc>,
) -> Result<bool, ApiError> {
    let Some(days) = p.w.days() else {
        return Ok(false);
    };
    if calcs.is_empty() {
        return Ok(false);
    }
    let vms: Vec<Uuid> = calcs.keys().copied().collect();
    let mut open = if p.open() {
        let ask: &[Uuid] = if vms.len() <= 64 { &vms } else { &[] };
        OpenSlots::new(
            source::open_usage(state, ask)
                .await
                .into_iter()
                .filter(|s| p.w.has_hour(s.hour) && calcs.contains_key(&s.vm)),
        )
    } else {
        OpenSlots::default()
    };
    let w = p.w;
    p.source
        .usage(days, &vms, |vm, slots| {
            let Some(calc) = calcs.get_mut(&vm) else {
                return;
            };
            for s in slots {
                if w.has_hour(s.hour) && open.take_ledger(&s) {
                    calc.add(s.hour, &calc::totals_of(&s));
                }
            }
        })
        .await?;
    let mut daily_used = false;
    p.source
        .daily(days, &vms, |day, vm, t| {
            let hour = u64::from(day) * 24;
            if let Some(calc) = calcs.get_mut(&vm)
                && w.has_hour(hour)
            {
                calc.add(hour, &t);
                daily_used = true;
            }
        })
        .await?;
    for s in open.rest() {
        if let Some(calc) = calcs.get_mut(&s.vm) {
            calc.add(s.hour, &calc::totals_of(&s));
        }
    }
    Ok(daily_used)
}

/// 구간 거르기(권한 밖은 숨김으로 셈)
struct SegFilter<'a> {
    viewer: &'a Viewer,
    folder: Option<Uuid>,
    include: Include,
}

impl SegFilter<'_> {
    /// (보이고 고른 구간인가, 권한 때문에 가려졌나)
    fn check(&self, vm: Uuid, seg: &Seg) -> (bool, bool) {
        let s = &seg.span.value;
        if !self.viewer.sees_vm(vm, s.folder) {
            return (false, true);
        }
        let picked = (self.include.templates || !s.template)
            && self
                .folder
                .is_none_or(|root| self.viewer.within(s.folder, root));
        (picked, false)
    }
}

fn folder_path(seg: &Seg) -> String {
    seg.folder_path.clone().unwrap_or_else(|| "/".into())
}

/// VM 줄들(거름·이름 찾기까지 — 정렬·쪽 전)과 가려진 구간 수
fn vm_rows(
    p: &Prepared,
    calcs: &BTreeMap<Uuid, VmCalc>,
    filter: &SegFilter,
    q: Option<&str>,
) -> (Vec<(UsageVmRow, Acc)>, u64) {
    let q = q.map(str::to_lowercase);
    let mut hidden = 0u64;
    let mut rows = Vec::new();
    for (id, calc) in calcs {
        let deleted = p
            .info(SubjectKind::Vm, *id)
            .is_some_and(|i| i.last_kind == EventKind::Deleted);
        if deleted && !filter.include.deleted {
            continue;
        }
        let mut acc = Acc::default();
        let mut last: Option<&Seg> = None;
        for seg in &calc.segs {
            let (picked, hid) = filter.check(*id, seg);
            if hid {
                hidden += 1;
            }
            if picked {
                acc.add(&seg.acc);
                last = Some(seg);
            }
        }
        let Some(last) = last else { continue };
        let name = last.span.value.name.clone();
        if q.as_deref()
            .is_some_and(|q| !name.to_lowercase().contains(q))
        {
            continue;
        }
        rows.push((
            UsageVmRow {
                vm: *id,
                name,
                folder: last.span.value.folder,
                folder_path: folder_path(last),
                deleted,
                template: last.span.value.template,
                amounts: UsageAmounts::of(&acc, p.before_start),
            },
            acc,
        ));
    }
    // 내보내기와 같은 기본 차례: (폴더 경로, 이름, id)
    rows.sort_by(|(a, _), (b, _)| {
        (&a.folder_path, &a.name, a.vm).cmp(&(&b.folder_path, &b.name, b.vm))
    });
    (rows, hidden)
}

fn sort_rows(rows: &mut [(UsageVmRow, Acc)], sort: Option<&str>) -> Result<(), ApiError> {
    let key: fn(&UsageAmounts) -> f64 = match sort.unwrap_or("name") {
        "name" => {
            rows.sort_by(|(a, _), (b, _)| {
                (a.name.to_lowercase(), &a.folder_path, a.vm).cmp(&(
                    b.name.to_lowercase(),
                    &b.folder_path,
                    b.vm,
                ))
            });
            return Ok(());
        }
        // 이미 (폴더 경로, 이름, id) 차례
        "folder" => return Ok(()),
        "running_hours" => |a| a.running_hours,
        "vcpu_hours_allocated" => |a| a.vcpu_hours_allocated,
        "vcpu_hours_running" => |a| a.vcpu_hours_running,
        "memory_gib_hours_allocated" => |a| a.memory_gib_hours_allocated,
        "memory_gib_hours_running" => |a| a.memory_gib_hours_running,
        "disk_gib_hours" => |a| a.disk_gib_hours,
        "cpu_seconds" => |a| a.cpu_seconds,
        "disk_read_bytes" => |a| a.disk_read_bytes as f64,
        "disk_write_bytes" => |a| a.disk_write_bytes as f64,
        "net_rx_bytes" => |a| a.net_rx_bytes as f64,
        "net_tx_bytes" => |a| a.net_tx_bytes as f64,
        "net_rx_packets" => |a| a.net_rx_packets as f64,
        "net_tx_packets" => |a| a.net_tx_packets as f64,
        "coverage" => |a| a.coverage,
        "energy_kwh" => |a| a.energy_kwh,
        "co2_kg" => |a| a.co2_kg,
        other => return Err(ApiError::bad_request(format!("unknown sort {other:?}"))),
    };
    // 큰 것부터, 같으면 기본 차례(안정 정렬)
    rows.sort_by(|(a, _), (b, _)| key(&b.amounts).total_cmp(&key(&a.amounts)));
    Ok(())
}

// ---------------------------------------------------------------- 끝점

/// VM마다 기간 합(설계 §7.1)
async fn list_vms(
    state: &AppState,
    principal: &Principal,
    q: &UsageQuery,
    now: u64,
) -> Result<(UsageVmList, Vec<(UsageVmRow, Acc)>, u64), ApiError> {
    let include = parse_include(q.include.as_deref())?;
    let viewer = Viewer::load(state, principal)?;
    if let Some(f) = q.folder
        && !viewer.folders.contains_key(&f)
    {
        return Err(ApiError::not_found(format!("folder {f} not found")));
    }
    let p = prepare(state, q, now).await?;
    let ids: Vec<Uuid> = p
        .subjects_in(SubjectKind::Vm)
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    let (calcs, daily_used) = compute_vms(state, &p, &ids, false).await?;
    let filter = SegFilter {
        viewer: &viewer,
        folder: q.folder,
        include,
    };
    let (mut rows, hidden) = vm_rows(&p, &calcs, &filter, q.q.as_deref());
    let mut total = Acc::default();
    for (_, acc) in &rows {
        total.add(acc);
    }
    let all = rows.clone();
    sort_rows(&mut rows, q.sort.as_deref())?;
    let per_page = q.per_page.unwrap_or(DEFAULT_PER_PAGE);
    if !(1..=MAX_PER_PAGE).contains(&per_page) {
        return Err(ApiError::bad_request(format!(
            "per_page must be between 1 and {MAX_PER_PAGE}"
        )));
    }
    let page = q.page.unwrap_or(1).max(1);
    let total_rows = rows.len();
    let list = UsageVmList {
        period: p.period(hidden, daily_used, true),
        total_rows,
        totals: UsageAmounts::of(&total, p.before_start),
        rows: rows
            .into_iter()
            .skip((page - 1).saturating_mul(per_page))
            .take(per_page)
            .map(|(r, _)| r)
            .collect(),
    };
    Ok((list, all, p.subjects.index))
}

#[utoipa::path(get, path = "/usage/vms", tag = "usage",
    params(UsageQuery),
    responses((status = 200, body = UsageVmList), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn usage_vms(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(q): Query<UsageQuery>,
) -> Result<Json<UsageVmList>, ApiError> {
    Ok(Json(list_vms(&state, &principal, &q, now_ms()).await?.0))
}

/// 키(id 또는 이름 — 지금 VM 이름, 아니면 장부의 마지막 이름)의 VM id
fn resolve_vm(state: &AppState, p: &Prepared, key: &str) -> Result<Uuid, ApiError> {
    if let Ok(id) = key.parse::<Uuid>() {
        return Ok(id);
    }
    if let Some(vm) = state.cluster.get_by_name::<VmSpec>(key)? {
        return Ok(vm.id);
    }
    let found: Vec<Uuid> = p
        .subjects
        .subjects
        .iter()
        .filter(|(k, _, info)| *k == SubjectKind::Vm && info.name == key)
        .map(|(_, id, _)| *id)
        .collect();
    match found.as_slice() {
        [id] => Ok(*id),
        [] => Err(ApiError::not_found(format!("vm {key} not found"))),
        _ => Err(ApiError::bad_request(format!(
            "several deleted VMs were named {key}; use the id"
        ))),
    }
}

/// VM 하나(지운 것도): 할당 구간·디스크 구간·단계 막대·합계
async fn vm_detail(
    state: &AppState,
    principal: &Principal,
    key: &str,
    q: &UsageQuery,
    now: u64,
) -> Result<(UsageVmDetail, Vec<Acc>, u64), ApiError> {
    let include = parse_include(q.include.as_deref())?;
    let viewer = Viewer::load(state, principal)?;
    let p = prepare(state, q, now).await?;
    let step = parse_step(q.step.as_deref(), &p.range)?;
    let id = resolve_vm(state, &p, key)?;
    let not_found = || ApiError::not_found(format!("vm {key} not found"));
    let info = p.info(SubjectKind::Vm, id).cloned();
    let (mut calcs, daily_used) = compute_vms(state, &p, &[id], true).await?;
    let calc = calcs.remove(&id).unwrap_or_default();
    let filter = SegFilter {
        viewer: &viewer,
        folder: q.folder,
        include: Include {
            templates: true,
            ..include
        },
    };
    let checks: Vec<(bool, bool)> = calc.segs.iter().map(|s| filter.check(id, s)).collect();
    let visible: Vec<bool> = checks.iter().map(|(v, _)| *v).collect();
    let hidden = checks.iter().filter(|(_, h)| *h).count() as u64;
    // 볼 수 있는 구간이 없으면 마지막 모양의 폴더로 본다 — 볼 수 없으면 없는 것과 같다.
    if !visible.iter().any(|v| *v) {
        let last_folder = match p.source.events(SubjectKind::Vm, &[id]).await?.pop() {
            Some((_, events)) => match events.last().map(|e| &e.shape) {
                Some(orbivisor_types::metering::Shape::Vm(s)) => Some(s.folder),
                _ => None,
            },
            None => None,
        };
        match last_folder {
            Some(folder) if viewer.sees_vm(id, folder) => {}
            _ => return Err(not_found()),
        }
    }
    let cut = periods(p.range.from_ms, p.range.until_ms, step, &p.range.tz).map_err(|e| {
        ApiError::bad_request(format!(
            "{e}: at most {MAX_PERIODS} {step:?} steps fit in one answer; use a longer step"
        ))
    })?;
    let bar_accs = calc::bars(&calc, &visible, &cut.periods, &p.w);
    let mut total = Acc::default();
    let mut segments = Vec::new();
    let mut disks = Vec::new();
    let mut volume_names: HashMap<Uuid, String> = HashMap::new();
    let volume_ids: Vec<Uuid> = calc
        .segs
        .iter()
        .flat_map(|s| s.disks.iter().map(|d| d.volume))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    for (vid, events) in p.source.events(SubjectKind::Volume, &volume_ids).await? {
        if let Some(orbivisor_types::metering::Shape::Volume(v)) = events.last().map(|e| &e.shape) {
            volume_names.insert(vid, v.name.clone());
        }
    }
    let mut name = info.as_ref().map(|i| i.name.clone()).unwrap_or_default();
    for (seg, show) in calc.segs.iter().zip(&visible) {
        if !show {
            continue;
        }
        total.add(&seg.acc);
        name = seg.span.value.name.clone();
        segments.push(UsageSegment {
            from_ms: seg.span.from_ms,
            until_ms: seg.span.until_ms,
            shape: seg.span.value.clone(),
            folder_path: folder_path(seg),
            changed_by: seg.span.changed_by.clone(),
            raft_index: seg.span.raft_index,
            approx_time: seg.approx_time,
        });
        for d in &seg.disks {
            disks.push(UsageDisk {
                volume: d.volume,
                name: volume_names.get(&d.volume).cloned().unwrap_or_default(),
                from_ms: d.from_ms,
                until_ms: d.until_ms,
                size_bytes: d.size_bytes,
                pool: d.pool.clone(),
                power: d.power,
            });
        }
    }
    let bars = cut
        .periods
        .iter()
        .zip(&bar_accs)
        .map(|(period, acc)| UsageBar {
            from_ms: period.from_ms,
            until_ms: period.until_ms,
            label: period.label.clone(),
            amounts: UsageAmounts::of(acc, p.before_start),
        })
        .collect();
    let detail = UsageVmDetail {
        period: p.period(hidden, daily_used, cut.hour_aligned),
        vm: id,
        name,
        deleted: info.is_some_and(|i| i.last_kind == EventKind::Deleted),
        step,
        segments,
        disks,
        bars,
        totals: UsageAmounts::of(&total, p.before_start),
    };
    Ok((detail, bar_accs, p.subjects.index))
}

#[utoipa::path(get, path = "/usage/vms/{key}", tag = "usage",
    params(("key" = String, Path, description = "VM id (also of a deleted VM) or name"), UsageQuery),
    responses((status = 200, body = UsageVmDetail), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn usage_vm(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    Query(q): Query<UsageQuery>,
) -> Result<Json<UsageVmDetail>, ApiError> {
    Ok(Json(
        vm_detail(&state, &principal, &key, &q, now_ms()).await?.0,
    ))
}

/// 폴더 id → 지금 경로(VM 폴더 트리)
fn folder_paths(state: &AppState) -> Result<HashMap<Uuid, String>, ApiError> {
    let folders = state.cluster.list::<FolderSpec>()?.1;
    let by_id: HashMap<Uuid, (&str, Option<Uuid>)> = folders
        .iter()
        .filter(|f| f.spec.kind == FolderKind::Vm)
        .map(|f| (f.id, (f.spec.name.as_str(), f.spec.parent)))
        .collect();
    let mut out = HashMap::new();
    for id in by_id.keys() {
        let mut parts = Vec::new();
        let mut cur = Some(*id);
        while let Some(f) = cur {
            let Some((name, parent)) = by_id.get(&f) else {
                break;
            };
            parts.push(*name);
            cur = *parent;
            if parts.len() > orbivisor_types::folder::MAX_FOLDER_DEPTH {
                break;
            }
        }
        parts.reverse();
        out.insert(*id, format!("/{}", parts.join("/")));
    }
    Ok(out)
}

/// 폴더별 합(구간마다 그때 폴더로 나눔, 하위 포함)
async fn list_folders(
    state: &AppState,
    principal: &Principal,
    q: &UsageQuery,
    now: u64,
) -> Result<(UsageFolderList, Vec<Acc>, u64), ApiError> {
    let include = parse_include(q.include.as_deref())?;
    let viewer = Viewer::load(state, principal)?;
    if let Some(f) = q.folder
        && !viewer.folders.contains_key(&f)
    {
        return Err(ApiError::not_found(format!("folder {f} not found")));
    }
    let p = prepare(state, q, now).await?;
    let ids: Vec<Uuid> = p
        .subjects_in(SubjectKind::Vm)
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    let (calcs, daily_used) = compute_vms(state, &p, &ids, false).await?;
    let filter = SegFilter {
        viewer: &viewer,
        folder: None,
        include,
    };
    // 폴더(없으면 루트)마다 자기 몫·VM·그때 경로
    let mut own: BTreeMap<Option<Uuid>, (Acc, BTreeSet<Uuid>, String)> = BTreeMap::new();
    let mut hidden = 0u64;
    for (id, calc) in &calcs {
        let deleted = p
            .info(SubjectKind::Vm, *id)
            .is_some_and(|i| i.last_kind == EventKind::Deleted);
        if deleted && !include.deleted {
            continue;
        }
        for seg in &calc.segs {
            let (picked, hid) = filter.check(*id, seg);
            hidden += u64::from(hid);
            if !picked {
                continue;
            }
            let e = own
                .entry(seg.span.value.folder)
                .or_insert_with(|| (Acc::default(), BTreeSet::new(), folder_path(seg)));
            e.0.add(&seg.acc);
            e.1.insert(*id);
            e.2 = folder_path(seg);
        }
    }
    let paths = folder_paths(state)?;
    // 하위 포함: 지금 트리의 조상마다 더한다(지운 폴더는 자기와 루트에만).
    let mut rows: BTreeMap<Option<Uuid>, (Acc, BTreeSet<Uuid>, String, bool)> = BTreeMap::new();
    for (folder, (acc, vms, then_path)) in &own {
        let mut chain: Vec<Option<Uuid>> = vec![None];
        match folder {
            Some(f) if viewer.folders.contains_key(f) => {
                let mut cur = Some(*f);
                while let Some(c) = cur {
                    chain.push(Some(c));
                    cur = viewer.folders.get(&c).and_then(|n| n.parent);
                    if chain.len() > orbivisor_types::folder::MAX_FOLDER_DEPTH + 1 {
                        break;
                    }
                }
            }
            Some(f) => chain.push(Some(*f)),
            None => {}
        }
        for c in chain {
            let (path, deleted) = match c {
                None => ("/".to_string(), false),
                Some(id) => match paths.get(&id) {
                    Some(p) => (p.clone(), false),
                    None => (then_path.clone(), true),
                },
            };
            let e = rows
                .entry(c)
                .or_insert_with(|| (Acc::default(), BTreeSet::new(), path, deleted));
            e.0.add(acc);
            e.1.extend(vms.iter().copied());
        }
    }
    let mut out: Vec<(UsageFolderRow, Acc)> = rows
        .into_iter()
        .filter(|(folder, _)| match q.folder {
            None => true,
            Some(root) => folder.is_some_and(|f| viewer.within(Some(f), root)),
        })
        .map(|(folder, (acc, vms, path, deleted))| {
            (
                UsageFolderRow {
                    folder,
                    path,
                    deleted,
                    vms: vms.len(),
                    amounts: UsageAmounts::of(&acc, p.before_start),
                },
                acc,
            )
        })
        .collect();
    out.sort_by(|(a, _), (b, _)| (&a.path, a.folder).cmp(&(&b.path, b.folder)));
    let (rows, accs): (Vec<_>, Vec<_>) = out.into_iter().unzip();
    Ok((
        UsageFolderList {
            period: p.period(hidden, daily_used, true),
            rows,
        },
        accs,
        p.subjects.index,
    ))
}

#[utoipa::path(get, path = "/usage/folders", tag = "usage",
    params(UsageQuery),
    responses((status = 200, body = UsageFolderList), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn usage_folders(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(q): Query<UsageQuery>,
) -> Result<Json<UsageFolderList>, ApiError> {
    Ok(Json(
        list_folders(&state, &principal, &q, now_ms()).await?.0,
    ))
}

/// 볼륨별 GiB·시간(붙지 않은 동안·붙은 동안·전부)
async fn list_volumes(
    state: &AppState,
    principal: &Principal,
    q: &UsageQuery,
    now: u64,
) -> Result<(UsageVolumeList, u64), ApiError> {
    let include = parse_include(q.include.as_deref())?;
    let viewer = Viewer::load(state, principal)?;
    let p = prepare(state, q, now).await?;
    // 붙은 구간: 창과 겹치는 모든 VM의 구간에서(권한과 무관 — 붙어 있었다는 사실)
    let vm_ids: Vec<Uuid> = p
        .subjects_in(SubjectKind::Vm)
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    let mut attached: HashMap<Uuid, Vec<(u64, u64)>> = HashMap::new();
    if q.attached.is_some() {
        for (_, events) in p.source.events(SubjectKind::Vm, &vm_ids).await? {
            let spans = calc::cut(
                orbivisor_types::metering::vm_spans(&events, p.w.from_ms, p.w.until_ms),
                &p.active,
            );
            for s in spans {
                for d in &s.value.disks {
                    attached
                        .entry(*d)
                        .or_default()
                        .push((s.from_ms, s.until_ms));
                }
            }
        }
    }
    let vol_ids: Vec<(Uuid, bool)> = p
        .subjects_in(SubjectKind::Volume)
        .into_iter()
        .map(|(id, info)| (id, info.last_kind == EventKind::Deleted))
        .filter(|(_, deleted)| include.deleted || !deleted)
        .collect();
    let ids: Vec<Uuid> = vol_ids.iter().map(|(id, _)| *id).collect();
    let deleted: HashMap<Uuid, bool> = vol_ids.into_iter().collect();
    let mut rows = Vec::new();
    let mut hidden = 0u64;
    for (id, events) in p.source.events(SubjectKind::Volume, &ids).await? {
        let ranges = calc::merge_ranges(attached.remove(&id).unwrap_or_default());
        let mut row: Option<UsageVolumeRow> = None;
        for (span, ms, byte_ms) in
            calc::volume_pieces(&events, &ranges, q.attached, &p.w, &p.active)
        {
            let v = &span.value;
            if !viewer.sees_pool(&v.pool, v.folder) {
                hidden += 1;
                continue;
            }
            let r = row.get_or_insert_with(|| UsageVolumeRow {
                volume: id,
                name: String::new(),
                pool: v.pool.clone(),
                folder: None,
                deleted: deleted.get(&id).copied().unwrap_or(false),
                size_bytes: 0,
                ms: 0,
                gib_hours: 0.0,
                byte_ms: 0,
            });
            r.name = v.name.clone();
            r.pool = v.pool.clone();
            r.folder = v.folder;
            r.size_bytes = v.size_bytes;
            r.ms += ms;
            r.byte_ms += byte_ms;
        }
        if let Some(mut r) = row {
            r.gib_hours = milli(orbivisor_types::metering::round_div3(
                r.byte_ms,
                (1u128 << 30) * u128::from(MS_PER_HOUR),
            ));
            rows.push(r);
        }
    }
    rows.sort_by(|a, b| (&a.pool.name, &a.name, a.volume).cmp(&(&b.pool.name, &b.name, b.volume)));
    Ok((
        UsageVolumeList {
            period: p.period(hidden, false, true),
            rows,
        },
        p.subjects.index,
    ))
}

#[utoipa::path(get, path = "/usage/volumes", tag = "usage",
    params(UsageQuery),
    responses((status = 200, body = UsageVolumeList), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn usage_volumes(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Query(q): Query<UsageQuery>,
) -> Result<Json<UsageVolumeList>, ApiError> {
    Ok(Json(
        list_volumes(&state, &principal, &q, now_ms()).await?.0,
    ))
}

/// 같은 질의를 CSV·JSON으로(설계 §7.3): 열·차례 고정, UTC ISO 시각 + 시간대 열, 고정 소수 셋째 자리, 원 정수 칸. 만든 시각과
/// 장부 위치는 본문이 아니라 머리(`Orbivisor-Generated-At`·`Orbivisor-Metering-Index`)에 — 같은 질의·같은 장부면 본문이
/// 바이트까지 같다. 감사 로그에 `usage.export`.
#[utoipa::path(get, path = "/usage/export", tag = "usage",
    params(UsageQuery),
    responses((status = 200, content_type = "text/csv", description = "CSV (RFC 4180, UTF-8, LF) or JSON (`format=json`)"),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn usage_export(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    ClientIp(ip): ClientIp,
    Query(q): Query<UsageQuery>,
) -> Result<Response, ApiError> {
    let started = Instant::now();
    let now = now_ms();
    let format = match q.format.as_deref().unwrap_or("csv") {
        "csv" => export::Format::Csv,
        "json" => export::Format::Json,
        other => {
            return Err(ApiError::bad_request(format!(
                "unknown format {other:?} (csv, json)"
            )));
        }
    };
    let inc = parse_include(q.include.as_deref())?;
    let extra =
        |accs: &mut dyn Iterator<Item = &Acc>| export::Extra::with_gpu(inc.energy, inc.gpu, accs);
    let kind = q.kind.clone().unwrap_or_else(|| "vms".into());
    let (table, index) = match kind.as_str() {
        "vms" => {
            let (list, rows, index) = list_vms(&state, &principal, &q, now).await?;
            let extra = extra(&mut rows.iter().map(|(_, a)| a));
            (export::vms(&list.period, &rows, &extra), index)
        }
        "vm" => {
            let key =
                q.vm.clone()
                    .ok_or_else(|| ApiError::bad_request("kind=vm needs vm (an id or a name)"))?;
            let (detail, accs, index) = vm_detail(&state, &principal, &key, &q, now).await?;
            let extra = extra(&mut accs.iter());
            (export::vm(&detail, &accs, &extra), index)
        }
        "folders" => {
            let (list, accs, index) = list_folders(&state, &principal, &q, now).await?;
            let extra = extra(&mut accs.iter());
            (export::folders(&list, &accs, &extra), index)
        }
        "volumes" => {
            let (list, index) = list_volumes(&state, &principal, &q, now).await?;
            (export::volumes(&list), index)
        }
        other => {
            return Err(ApiError::bad_request(format!(
                "unknown kind {other:?} (vms, vm, folders, volumes)"
            )));
        }
    };
    let rows = table.rows.len();
    let detail = format!(
        "usage.export kind={kind} format={} from={} until={} tz={} folder={} rows={rows}",
        format.name(),
        iso(table.from_ms),
        iso(table.until_ms),
        table.tz,
        q.folder.map_or_else(|| "-".into(), |f| f.to_string()),
    );
    let filename = format!(
        "usage-{kind}-{}-{}.{}",
        iso(table.from_ms).replace(':', ""),
        iso(table.until_ms).replace(':', ""),
        format.name()
    );
    let body = Body::from_stream(export::stream(table, kind, format));
    let mut resp = body.into_response();
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(format.content_type()),
    );
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    if let Ok(v) = HeaderValue::from_str(&iso(now)) {
        h.insert("orbivisor-generated-at", v);
    }
    h.insert("orbivisor-metering-index", HeaderValue::from(index));
    crate::audit::record_stream(
        &state,
        &principal,
        ip,
        "/usage/export",
        "/usage/export",
        200,
        started,
        detail,
    );
    Ok(resp)
}
