//! 노드 하드웨어 감시(계획 82 §7): 노드 에이전트가 자기 하드웨어(hwmon·EDAC·SMART·mdraid·in-band IPMI)를 읽어 부품마다
//! 건강 단계를 정하고, 단계가 바뀔 때만 노드 상태에 요약([`HardwareStatus`])을 쓴다. 온도·RPM 같은 값은 Raft에 두지 않고
//! 노드에 직접 묻는다(노드 사이 RPC `ReadHardware`, [`HardwareLive`]). 요약을 만드는 [`summarize`]는 순수 함수다.

use serde::{Deserialize, Serialize};

/// 노드 상태에 적는 부품 수의 상한(나쁜 것 먼저)
pub const MAX_COMPONENTS: usize = 128;
/// 부품 id의 최대 길이(바이트)
pub const MAX_COMPONENT_ID: usize = 64;
/// 이유·오류 글의 최대 길이(바이트)
pub const MAX_REASON: usize = 120;
/// 지금 값에 싣는 최근 하드웨어 이벤트 수의 상한
pub const MAX_EVENTS: usize = 20;

/// 건강 단계. 순서는 나쁜 정도다(`ok` < `unknown` < `warning` < `critical`).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
// API 문서 이름은 `HwHealth`(헬스 체크 응답 `Health`와 겹치지 않게)
#[cfg_attr(feature = "openapi", schema(as = HwHealth))]
#[serde(rename_all = "snake_case")]
pub enum Health {
    #[default]
    Ok,
    /// 읽었지만 판정할 수 없음(BMC가 상태를 주지 않음, SMART를 지원하지 않는 장치)
    Unknown,
    Warning,
    Critical,
}

impl Health {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Unknown => "unknown",
            Self::Warning => "warning",
            Self::Critical => "critical",
        }
    }
}

/// 하드웨어 정보의 원천
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    /// 커널 hwmon(`/sys/class/hwmon`) — 온도·팬·전압
    Hwmon,
    /// 커널 EDAC(`/sys/devices/system/edac/mc`) — 메모리 ECC 오류
    Edac,
    /// `smartctl` — 디스크 SMART
    Smart,
    /// 소프트웨어 RAID(`/sys/block/md*`)
    Mdraid,
    /// IPMI 센서(`ipmitool` — 호스트 안 `/dev/ipmi0` 또는 BMC에 LAN으로)
    Ipmi,
    /// BMC Redfish
    Redfish,
}

impl SourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hwmon => "hwmon",
            Self::Edac => "edac",
            Self::Smart => "smart",
            Self::Mdraid => "mdraid",
            Self::Ipmi => "ipmi",
            Self::Redfish => "redfish",
        }
    }
}

/// 원천 하나의 상태
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SourceStatus {
    /// 읽었다.
    Ok,
    /// 이 노드에 없다(장치·모듈·명령 없음, 꺼 둠). 오류가 아니다.
    Unavailable,
    /// 있는데 읽지 못했다.
    Error,
}

/// 원천 하나의 상태(노드 상태·지금 값)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SourceState {
    pub kind: SourceKind,
    pub state: SourceStatus,
    /// 읽지 못한 이유(일반 이유만 — 주소·명령 출력 없이, 120바이트까지)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
}

/// 부품의 종류
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ComponentKind {
    /// 전원 공급 장치
    Psu,
    Fan,
    Temperature,
    Voltage,
    /// 메모리 모듈(DIMM)
    Memory,
    Disk,
    Raid,
    Processor,
    Bmc,
    /// 섀시(침입·그 밖의 섀시 센서)
    Chassis,
    /// 그 밖의 센서(전류·전력 …)
    Other,
}

impl ComponentKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Psu => "psu",
            Self::Fan => "fan",
            Self::Temperature => "temperature",
            Self::Voltage => "voltage",
            Self::Memory => "memory",
            Self::Disk => "disk",
            Self::Raid => "raid",
            Self::Processor => "processor",
            Self::Bmc => "bmc",
            Self::Chassis => "chassis",
            Self::Other => "other",
        }
    }
}

/// 부품 하나의 건강(노드 상태 — 바뀔 때만 쓴다)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Component {
    pub kind: ComponentKind,
    /// 노드 안에서 부품을 가리키는 이름(`PSU2`·`coretemp Package id 0`·`nvme0`·`md0`·`DIMM_A1`, 64바이트까지)
    pub id: String,
    pub health: Health,
    /// 단계의 이유(`below lower critical`·`SMART overall-health FAILED`·`ignored`, 120바이트까지)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub reason: Option<String>,
    pub source: SourceKind,
    /// 디스크의 마모(NVMe `percentage_used`, %). 천천히 바뀌므로 상태에 둔다(경보 `wear_percent`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub wear_percent: Option<u8>,
}

/// 전원 공급 장치 이중화(BMC·IPMI가 알릴 때만)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Redundancy {
    Ok,
    Lost,
    Unknown,
}

/// 메모리 ECC 오류 수(EDAC, 부팅 뒤 누적). 바뀌면 많아야 1분에 한 번 쓴다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MemoryErrors {
    /// 정정한 오류(CE) 누적
    pub corrected_total: u64,
    /// 정정하지 못한 오류(UE) 누적
    pub uncorrected_total: u64,
    /// 지난 1시간에 늘어난 정정 오류
    pub corrected_1h: u64,
}

/// BMC 연결 방법(계획 82-5)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum BmcKind {
    Redfish,
    Ipmi,
}

/// BMC에 닿는지(계획 82-5). 세 번 이어 읽지 못해야 `reachable: false`다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BmcState {
    pub reachable: bool,
    pub kind: BmcKind,
    /// 지금 `reachable` 값이 된 시각(유닉스 초)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub since: Option<u64>,
    /// 닿지 않는 이유(일반 이유만 — `GET returned 401 Unauthorized`·`GET timed out`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
}

/// BMC 연결 시험의 결과(계획 82-5 — 롤업 한 번, IPMI는 센서 목록 한 번). 오류는 일반 이유만이다(주소·비밀번호 없이).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BmcTest {
    pub kind: BmcKind,
    pub reachable: bool,
    /// BMC가 알린 전체 단계(Redfish `HealthRollup`, IPMI는 센서의 가장 나쁜 것)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub health: Option<Health>,
    /// 전원(Redfish `PowerState`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub power: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
}

/// 하드웨어 이벤트(IPMI SEL·Redfish 로그의 새 항목)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HardwareEvent {
    /// 노드가 이 항목을 읽은 시각(유닉스 초)
    pub at: u64,
    /// `warning`·`critical`(그보다 가벼운 항목은 싣지 않는다)
    pub level: Health,
    pub source: SourceKind,
    /// 항목 글(120바이트까지)
    pub text: String,
}

/// 노드 하드웨어 요약(`NodeStatus.hardware`, 계획 82 §7.2). 노드가 단계·이유·원천 상태·이중화·BMC 닿음·마지막 이벤트가
/// 바뀌면 바로, 메모리 오류 수만 바뀌면 많아야 1분에 한 번 쓴다. 값(온도·RPM)은 없다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HardwareStatus {
    /// 부품의 가장 나쁜 단계. 읽은 원천이 하나도 없으면 `unknown`이다.
    pub overall: Health,
    /// 원천마다(종류 순)
    pub sources: Vec<SourceState>,
    /// 부품(128개까지 — 나쁜 것 먼저, 같은 단계는 종류·id 순)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub components: Vec<Component>,
    /// 부품이 128개를 넘어 뒤를 잘랐다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub psu_redundancy: Option<Redundancy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub memory: Option<MemoryErrors>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub bmc: Option<BmcState>,
    /// 가장 최근의 `warning` 이상 하드웨어 이벤트
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub last_event: Option<HardwareEvent>,
}

impl HardwareStatus {
    /// 메모리 오류 수만 빼고 같다(쓰기 묶음 판단 — 오류 수만 바뀌었으면 1분에 한 번만 쓴다).
    pub fn same_but_memory(&self, other: &Self) -> bool {
        let strip = |s: &Self| Self {
            memory: s.memory.map(|_| MemoryErrors::default()),
            ..s.clone()
        };
        strip(self) == strip(other)
    }
}

/// 값의 단위
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Celsius,
    Rpm,
    Volts,
    Watts,
    Amps,
    Percent,
}

/// 디스크 SMART 요약(지금 값에만)
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SmartDetail {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub model: Option<String>,
    /// `nvme`·`ata`·`scsi`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub protocol: Option<String>,
    /// SMART 전체 판정(없으면 모름)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub passed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub temperature_c: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub power_on_hours: Option<u64>,
    /// ATA 5(재할당 섹터)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub reallocated: Option<u64>,
    /// ATA 197(재할당 기다리는 섹터)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub pending: Option<u64>,
    /// ATA 198(오프라인 정정 불가 섹터)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub offline_uncorrectable: Option<u64>,
    /// NVMe `percentage_used`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub wear_percent: Option<u8>,
    /// NVMe `critical_warning`(비트)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub critical_warning: Option<u8>,
    /// NVMe `media_errors`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub media_errors: Option<u64>,
}

/// 부품 하나의 지금 값
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Reading {
    pub kind: ComponentKind,
    pub id: String,
    pub health: Health,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub reason: Option<String>,
    pub source: SourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub value: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub unit: Option<Unit>,
    /// 디스크의 SMART 요약
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub smart: Option<SmartDetail>,
}

impl Reading {
    /// 값이 없는 부품
    pub fn new(kind: ComponentKind, id: impl Into<String>, source: SourceKind) -> Self {
        Self {
            kind,
            id: clip(id.into(), MAX_COMPONENT_ID),
            health: Health::Ok,
            reason: None,
            source,
            value: None,
            unit: None,
            smart: None,
        }
    }

    pub fn health(mut self, health: Health, reason: Option<String>) -> Self {
        self.health = health;
        self.reason = reason.map(|r| clip(r, MAX_REASON));
        self
    }

    pub fn value(mut self, value: f64, unit: Unit) -> Self {
        self.value = Some(value);
        self.unit = Some(unit);
        self
    }
}

/// 원천 하나의 지금 상태(지금 값에만 — 마지막으로 읽은 시각)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SourceLive {
    #[serde(flatten)]
    pub state: SourceState,
    /// 마지막으로 읽은 시각(유닉스 초, 읽은 적이 없으면 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub read_at: Option<u64>,
}

/// 노드에 직접 물은 하드웨어의 지금 값(노드 사이 RPC `ReadHardware` — Raft에 두지 않는다)
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HardwareLive {
    /// 답한 시각(유닉스 초)
    pub at: u64,
    /// 원천마다(종류 순)
    pub sources: Vec<SourceLive>,
    /// 모든 부품(무시 목록의 것도 — 단계 `ok`, 이유 `ignored`), 종류·id 순
    pub readings: Vec<Reading>,
    /// 하드웨어 이벤트(새것 먼저, 20개까지 — 노드가 다시 시작하면 비어 시작)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub events: Vec<HardwareEvent>,
    /// 전력의 지금 값(계획 93-1 — 원천마다 값·고른 원천·유휴·WoL). 옛 노드는 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub power: Option<crate::power::PowerLive>,
}

/// 요약을 만드는 재료
#[derive(Debug, Clone, Default)]
pub struct Collected<'a> {
    pub sources: Vec<SourceState>,
    pub readings: &'a [Reading],
    /// 무시할 부품 id(단계 `ok`, 이유 `ignored`)
    pub ignore: &'a [String],
    pub psu_redundancy: Option<Redundancy>,
    pub memory: Option<MemoryErrors>,
    pub bmc: Option<BmcState>,
    pub last_event: Option<HardwareEvent>,
}

/// 무시 목록을 적용한 부품의 단계와 이유
pub fn effective(reading: &Reading, ignore: &[String]) -> (Health, Option<String>) {
    if ignore.contains(&reading.id) {
        (Health::Ok, Some("ignored".into()))
    } else {
        (reading.health, reading.reason.clone())
    }
}

/// 노드 상태에 쓸 요약(순수 함수 — 같은 재료면 같은 값이라 값만 바뀐 회차는 쓰지 않는다). 부품은 나쁜 것 먼저, 같은 단계는
/// 종류·id 순으로 [`MAX_COMPONENTS`]개까지. 전체 단계는 부품의 가장 나쁜 것이고, 읽은(`ok`) 원천이 하나도 없으면 `unknown`이다.
pub fn summarize(c: Collected<'_>) -> HardwareStatus {
    let mut components: Vec<Component> = c
        .readings
        .iter()
        .map(|r| {
            let (health, reason) = effective(r, c.ignore);
            Component {
                kind: r.kind,
                id: r.id.clone(),
                health,
                reason,
                source: r.source,
                wear_percent: r.smart.as_ref().and_then(|s| s.wear_percent),
            }
        })
        .collect();
    components.sort_by(|a, b| {
        b.health
            .cmp(&a.health)
            .then(a.kind.cmp(&b.kind))
            .then_with(|| a.id.cmp(&b.id))
    });
    let truncated = components.len() > MAX_COMPONENTS;
    components.truncate(MAX_COMPONENTS);
    let mut sources = c.sources;
    sources.sort_by_key(|s| s.kind);
    let read_any = sources.iter().any(|s| s.state == SourceStatus::Ok);
    let mut overall = components
        .iter()
        .map(|c| c.health)
        .max()
        .unwrap_or_default();
    if c.psu_redundancy == Some(Redundancy::Lost) {
        overall = overall.max(Health::Warning);
    }
    if c.bmc.as_ref().is_some_and(|b| !b.reachable) {
        overall = overall.max(Health::Unknown);
    }
    if !read_any {
        overall = overall.max(Health::Unknown);
    }
    HardwareStatus {
        overall,
        sources,
        components,
        truncated,
        psu_redundancy: c.psu_redundancy,
        memory: c.memory,
        bmc: c.bmc,
        last_event: c.last_event,
    }
}

/// 노드 상태 쓰기 판단(계획 82 §7.2)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Write {
    /// 같다 — 쓰지 않는다.
    No,
    /// 지금 쓴다(단계·이유·원천·이중화·BMC·이벤트가 바뀜, 또는 오류 수만 바뀌었고 1분이 지남).
    Now,
    /// 오류 수만 바뀌었고 마지막 쓰기 뒤 1분이 지나지 않았다 — 나중에.
    Later,
}

/// 저장된 요약 `stored`를 `new`로 바꿀지. `memory_due`는 마지막 쓰기 뒤 1분이 지났는지다.
pub fn write_decision(
    stored: Option<&HardwareStatus>,
    new: &HardwareStatus,
    memory_due: bool,
) -> Write {
    match stored {
        None => Write::Now,
        Some(s) if s == new => Write::No,
        Some(s) if !s.same_but_memory(new) => Write::Now,
        Some(_) if memory_due => Write::Now,
        Some(_) => Write::Later,
    }
}

/// `max` 바이트 안으로 자른다(글자 경계에서).
pub fn clip(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
    s
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(id: &str, health: Health) -> Reading {
        Reading::new(ComponentKind::Temperature, id, SourceKind::Hwmon)
            .health(health, (health != Health::Ok).then(|| "hot".to_string()))
            .value(50.0, Unit::Celsius)
    }

    fn ok_source(kind: SourceKind) -> SourceState {
        SourceState {
            kind,
            state: SourceStatus::Ok,
            error: None,
        }
    }

    #[test]
    fn health_orders_by_badness() {
        assert!(Health::Ok < Health::Unknown);
        assert!(Health::Unknown < Health::Warning);
        assert!(Health::Warning < Health::Critical);
        assert_eq!(serde_json::to_value(Health::Critical).unwrap(), "critical");
        assert_eq!(serde_json::to_value(ComponentKind::Psu).unwrap(), "psu");
        assert_eq!(serde_json::to_value(SourceKind::Mdraid).unwrap(), "mdraid");
    }

    /// 나쁜 것 먼저, 같은 단계는 종류·id 순. 무시한 부품은 `ok`·`ignored`. 값은 요약에 없다.
    #[test]
    fn summary_puts_the_worst_first_and_drops_values() {
        let readings = vec![
            temp("b", Health::Ok),
            temp("a", Health::Ok),
            Reading::new(ComponentKind::Psu, "PSU2", SourceKind::Ipmi)
                .health(Health::Critical, Some("Failure detected".into())),
            Reading::new(ComponentKind::Psu, "PSU3", SourceKind::Ipmi)
                .health(Health::Critical, Some("absent".into())),
            Reading::new(ComponentKind::Fan, "Fan1", SourceKind::Ipmi)
                .health(Health::Warning, Some("nc".into())),
        ];
        let ignore = vec!["PSU3".to_string()];
        let s = summarize(Collected {
            sources: vec![ok_source(SourceKind::Ipmi), ok_source(SourceKind::Hwmon)],
            readings: &readings,
            ignore: &ignore,
            ..Default::default()
        });
        assert_eq!(s.overall, Health::Critical);
        let ids: Vec<&str> = s.components.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["PSU2", "Fan1", "PSU3", "a", "b"]);
        assert_eq!(s.components[2].reason.as_deref(), Some("ignored"));
        assert_eq!(s.components[2].health, Health::Ok);
        assert_eq!(s.sources[0].kind, SourceKind::Hwmon);
        let json = serde_json::to_string(&s).unwrap();
        assert!(!json.contains("50"), "{json}");
        assert!(!json.contains("truncated"), "{json}");
    }

    #[test]
    fn nothing_read_is_unknown_and_lost_redundancy_warns() {
        let s = summarize(Collected {
            sources: vec![SourceState {
                kind: SourceKind::Smart,
                state: SourceStatus::Unavailable,
                error: None,
            }],
            ..Default::default()
        });
        assert_eq!(s.overall, Health::Unknown);
        let s = summarize(Collected {
            sources: vec![ok_source(SourceKind::Ipmi)],
            psu_redundancy: Some(Redundancy::Lost),
            ..Default::default()
        });
        assert_eq!(s.overall, Health::Warning);
    }

    #[test]
    fn components_are_capped() {
        let readings: Vec<Reading> = (0..200)
            .map(|i| temp(&format!("t{i:03}"), Health::Ok))
            .collect();
        let mut readings = readings;
        readings.push(temp("zz", Health::Critical));
        let s = summarize(Collected {
            sources: vec![ok_source(SourceKind::Hwmon)],
            readings: &readings,
            ..Default::default()
        });
        assert_eq!(s.components.len(), MAX_COMPONENTS);
        assert!(s.truncated);
        assert_eq!(s.components[0].id, "zz");
    }

    /// 값만 바뀌면 같은 요약이라 쓰지 않고, 오류 수만 바뀌면 1분에 한 번, 단계가 바뀌면 바로 쓴다.
    #[test]
    fn writes_only_on_change_and_batches_error_counts() {
        let base = summarize(Collected {
            sources: vec![ok_source(SourceKind::Edac)],
            readings: &[temp("a", Health::Ok)],
            memory: Some(MemoryErrors::default()),
            ..Default::default()
        });
        assert_eq!(write_decision(None, &base, false), Write::Now);
        let mut hotter = vec![temp("a", Health::Ok)];
        hotter[0].value = Some(80.0);
        let same = summarize(Collected {
            sources: vec![ok_source(SourceKind::Edac)],
            readings: &hotter,
            memory: Some(MemoryErrors::default()),
            ..Default::default()
        });
        assert_eq!(write_decision(Some(&base), &same, false), Write::No);
        let counted = HardwareStatus {
            memory: Some(MemoryErrors {
                corrected_total: 5,
                uncorrected_total: 0,
                corrected_1h: 5,
            }),
            ..base.clone()
        };
        assert_eq!(write_decision(Some(&base), &counted, false), Write::Later);
        assert_eq!(write_decision(Some(&base), &counted, true), Write::Now);
        let worse = HardwareStatus {
            overall: Health::Warning,
            ..counted
        };
        assert_eq!(write_decision(Some(&base), &worse, false), Write::Now);
    }

    #[test]
    fn clip_keeps_char_boundaries() {
        assert_eq!(clip("가나다".into(), 4), "가");
        assert_eq!(clip("abc".into(), 10), "abc");
        let r = Reading::new(ComponentKind::Other, "x".repeat(100), SourceKind::Ipmi);
        assert_eq!(r.id.len(), MAX_COMPONENT_ID);
    }
}
