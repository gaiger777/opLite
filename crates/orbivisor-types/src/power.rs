//! 노드 전력(계획 93-1, 설계 §4·§6): 노드가 자기 전력을 원천 여섯 가운데 하나로 읽는다 — BMC Redfish(`EnvironmentMetrics`
//! `PowerWatts`·옛 `Power.PowerControl`·PSU 입력 합), BMC IPMI over LAN(`dcmi power reading`·SDR W 센서), 호스트 안 IPMI
//! (같은 명령을 `/dev/ipmi0`로), hwmon `power_meter`(ACPI 전력계), RAPL(`intel-rapl` 패키지 + `dram`, CPU·메모리 몫뿐이라
//! 벽 전력보다 작다), 모델(설정한 유휴·최대 W 사이를 CPU 사용률로 직선). 차례는 [`PowerSource`]의 순서이고, 나이가 그
//! 원천 읽기 간격의 3배를 넘은 값은 쓰지 않는다([`pick_source`]). 판정·VM 몫·유휴 배우기는 순수 함수다.
//!
//! 표본 칸(`NodeSample.power_w` …)은 노드 메모리에만 있고, 노드 상태 `NodeStatus.power`([`NodePowerInfo`])는 원천·유휴·
//! WoL 포트가 바뀔 때만 쓴다(값 W는 Raft에 두지 않는다). 기능 상수 `power-metrics`.

use serde::{Deserialize, Serialize};

/// 설정 W 값의 상한(1~20,000)
pub const MAX_WATTS: u32 = 20_000;
/// 원천 값이 이 배수 × 읽기 간격보다 오래되면 쓰지 않는다(다음 원천으로 내려간다).
pub const STALE_FACTOR: u64 = 3;
/// 유휴를 배우려면 전력 기록의 `Min30` 칸이 이만큼 있어야 한다(하루치 — 설계 §6.2).
pub const MIN_IDLE_CELLS: usize = 48;

/// 전력 원천. 선언 순서가 차례다(앞이 더 믿을 만하다).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum PowerSource {
    /// 스마트 랙 PDU 콘센트(계획 123) — 리더가 PDU를 읽어 보낸다. 매핑한 콘센트의 합(이중 전원)
    Pdu,
    /// BMC Redfish — 노드 전체(PSU 입력)
    BmcRedfish,
    /// BMC IPMI over LAN — `dcmi power reading`, 없으면 SDR W 센서
    BmcIpmi,
    /// 호스트 안 IPMI(`/dev/ipmi0`) — 같은 명령
    IpmiInband,
    /// hwmon `power_meter`(ACPI 전력계)
    HwmonMeter,
    /// RAPL(`intel-rapl` 패키지 + `dram`, AMD 포함) + 설정의 `rapl_overhead_w` — 추정
    Rapl,
    /// 설정한 유휴·최대 W와 CPU 사용률의 직선 — 추정
    Model,
}

impl PowerSource {
    pub const ALL: [PowerSource; 7] = [
        PowerSource::Pdu,
        PowerSource::BmcRedfish,
        PowerSource::BmcIpmi,
        PowerSource::IpmiInband,
        PowerSource::HwmonMeter,
        PowerSource::Rapl,
        PowerSource::Model,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            PowerSource::Pdu => "pdu",
            PowerSource::BmcRedfish => "bmc_redfish",
            PowerSource::BmcIpmi => "bmc_ipmi",
            PowerSource::IpmiInband => "ipmi_inband",
            PowerSource::HwmonMeter => "hwmon_meter",
            PowerSource::Rapl => "rapl",
            PowerSource::Model => "model",
        }
    }

    /// 노드 전체를 재지 않고 짐작한다(RAPL은 CPU·메모리 몫뿐, 모델은 직선 추정).
    pub fn estimated(self) -> bool {
        matches!(self, PowerSource::Rapl | PowerSource::Model)
    }

    /// 노드가 이 원천을 읽는 간격(초, 설계 §4.1). BMC는 60초(BMC 요청 예산), 호스트 안 IPMI는 30초, 파일 원천·모델은
    /// 표본마다(5초). PDU는 리더가 15~30초마다 보낸다(계획 123 — 90초 넘으면 다음 원천).
    pub fn interval_s(self) -> u64 {
        match self {
            PowerSource::Pdu => 30,
            PowerSource::BmcRedfish | PowerSource::BmcIpmi => 60,
            PowerSource::IpmiInband => 30,
            PowerSource::HwmonMeter | PowerSource::Rapl | PowerSource::Model => 5,
        }
    }
}

/// 설정의 원천 고르기(설계 §4.2): `auto`(기본)는 차례대로, `none`은 읽지 않음, 나머지는 그 원천만(`bmc`는 Redfish·IPMI
/// 가운데 BMC 설정의 것).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum PowerSourceSetting {
    #[default]
    Auto,
    /// 스마트 PDU 콘센트만(계획 123 — `outlets`가 있어야 한다)
    Pdu,
    Bmc,
    IpmiInband,
    Hwmon,
    Rapl,
    Model,
    None,
}

impl PowerSourceSetting {
    pub fn is_auto(&self) -> bool {
        *self == PowerSourceSetting::Auto
    }

    /// 이 설정이 `source`를 쓴다.
    pub fn allows(self, source: PowerSource) -> bool {
        use PowerSource as S;
        match self {
            PowerSourceSetting::Auto => true,
            PowerSourceSetting::Pdu => source == S::Pdu,
            PowerSourceSetting::Bmc => matches!(source, S::BmcRedfish | S::BmcIpmi),
            PowerSourceSetting::IpmiInband => source == S::IpmiInband,
            PowerSourceSetting::Hwmon => source == S::HwmonMeter,
            PowerSourceSetting::Rapl => source == S::Rapl,
            PowerSourceSetting::Model => source == S::Model,
            PowerSourceSetting::None => false,
        }
    }
}

/// 노드 전력 설정(`NodeHardwareSpec.power`, 계획 93-1). 모든 칸이 선택이다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct PowerMeterConfig {
    /// 원천 고르기(기본 `auto` — 차례대로 처음 되는 것)
    #[serde(default, skip_serializing_if = "PowerSourceSetting::is_auto")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub source: PowerSourceSetting,
    /// 유휴 W(VM 몫의 유휴 기준 — 없으면 배운 값). 모델 원천의 아래 끝.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub idle_w: Option<u32>,
    /// CPU가 모두 바쁠 때의 W(모델 원천의 위 끝)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub max_w: Option<u32>,
    /// RAPL 값에 더할 나머지(팬·디스크·NIC·PSU 손실, W)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub rapl_overhead_w: Option<u32>,
    /// 이 노드에 전원을 주는 스마트 PDU 콘센트(계획 123, 1~8 — 이중 전원이면 둘 다, W는 합). 비면 쓰지 않아 옛 바이트 그대로이고,
    /// 옛 노드는 이 칸을 거절하므로 모든 노드가 `pdu-power`를 알 때만 받는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub outlets: Vec<crate::pdu::OutletRef>,
}

impl PowerMeterConfig {
    /// W 칸은 1~20,000, 유휴 < 최대, 원천 `model`이면 두 값이 모두 있어야 한다.
    pub fn validate(&self) -> Result<(), String> {
        for (name, v) in [
            ("idle_w", self.idle_w),
            ("max_w", self.max_w),
            ("rapl_overhead_w", self.rapl_overhead_w),
        ] {
            if let Some(v) = v
                && !(1..=MAX_WATTS).contains(&v)
            {
                return Err(format!("power.{name}: must be 1-{MAX_WATTS} watts"));
            }
        }
        if let (Some(idle), Some(max)) = (self.idle_w, self.max_w)
            && idle >= max
        {
            return Err("power.idle_w must be below power.max_w".into());
        }
        if self.source == PowerSourceSetting::Model && self.model().is_none() {
            return Err("power.source model needs power.idle_w and power.max_w".into());
        }
        crate::pdu::validate_outlets(&self.outlets)?;
        if self.source == PowerSourceSetting::Pdu && self.outlets.is_empty() {
            return Err("power.source pdu needs power.outlets".into());
        }
        Ok(())
    }

    /// 모델 원천의 (유휴, 최대) W — 둘 다 있을 때만
    pub fn model(&self) -> Option<(f64, f64)> {
        Some((f64::from(self.idle_w?), f64::from(self.max_w?)))
    }
}

/// 물리 이더넷 포트 하나의 Wake-on-LAN(`ethtool IF` — `Supports Wake-on`에 `g`, `Wake-on`에 `g`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WolPort {
    pub iface: String,
    /// 포트의 고유 MAC(본딩 포트면 `perm_hwaddr`)
    pub mac: String,
    /// 매직 패킷으로 깨우기를 지원한다.
    pub supported: bool,
    /// 지금 켜져 있다(`Wake-on: g`).
    pub enabled: bool,
}

/// 노드 전력 요약(`NodeStatus.power`, 계획 93-1). 노드가 원천·유휴·WoL 포트가 바뀔 때만 쓴다(W 값은 없다).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodePowerInfo {
    /// 지금 쓰는 원천(없으면 읽을 원천이 없다 — W를 모른다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub source: Option<PowerSource>,
    /// 값이 있는 원천(차례 순)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub sources: Vec<PowerSource>,
    /// 유휴 W(설정 값 또는 배운 값)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub idle_w: Option<u32>,
    /// `idle_w`가 배운 값이다(아니면 설정 값).
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub idle_learned: bool,
    /// 물리 이더넷 포트의 WoL(`ethtool`이 없거나 포트가 없으면 비었다)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub wol: Vec<WolPort>,
    /// PDU 콘센트 값이 이 노드의 다른 원천과 5분 넘게 크게 어긋남(계획 123 — 잘못 꽂은 콘센트). 어긋남이 시작·끝날 때만 바뀐다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub pdu_check: Option<crate::pdu::PduMismatch>,
}

/// 원천 하나의 지금 값(노드 사이 RPC `ReadHardware` 답의 `power`)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PowerSourceLive {
    pub source: PowerSource,
    /// 마지막으로 읽은 W(없으면 읽지 못함)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub watts: Option<f64>,
    /// 그 값의 나이(초)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub age_s: Option<u64>,
    /// 읽지 못한 이유(일반 이유만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
}

/// 노드 전력의 지금 값(`HardwareLive.power` — 노드에 직접 묻는다, Raft에 두지 않는다)
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PowerLive {
    /// 지금 W(고른 원천, 없으면 모름)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub watts: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub source: Option<PowerSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub age_s: Option<u64>,
    /// 원천이 추정이다(RAPL·모델)
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub estimated: bool,
    /// 원천마다(차례 순 — 이 노드가 시도하는 것만)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub sources: Vec<PowerSourceLive>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub idle_w: Option<u32>,
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub idle_learned: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub wol: Vec<WolPort>,
}

/// 원천 하나의 후보 값
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PowerCandidate {
    pub source: PowerSource,
    pub watts: f64,
    pub age_s: u64,
}

/// 쓸 원천을 고른다: 설정이 허락하는 원천 가운데 차례대로 처음 것. 0 W 이하·유한하지 않은 값과 나이가 읽기 간격의
/// [`STALE_FACTOR`]배를 넘은 값은 건너뛴다(BMC가 끊기면 다음 원천으로).
pub fn pick_source(
    candidates: &[PowerCandidate],
    setting: PowerSourceSetting,
) -> Option<PowerCandidate> {
    candidates
        .iter()
        .filter(|c| setting.allows(c.source))
        .filter(|c| c.watts.is_finite() && c.watts > 0.0)
        .filter(|c| c.age_s <= STALE_FACTOR * c.source.interval_s())
        .min_by_key(|c| c.source)
        .copied()
}

/// 모델 원천: `idle + (max − idle) × CPU 사용률`(사용률은 0~100 %로 자른다)
pub fn model_watts(idle_w: f64, max_w: f64, cpu_pct: f64) -> f64 {
    let u = (cpu_pct / 100.0).clamp(0.0, 1.0);
    idle_w + (max_w - idle_w) * u
}

/// VM 하나의 몫 재료
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VmShareInput {
    /// 이 표본 사이 QEMU 프로세스의 CPU 시간(ns). 없으면(새 VM — 기준 없음) 이 VM의 몫은 없다(0 — 호스트 몫으로).
    pub cpu_ns: Option<u64>,
    /// 할당 메모리(MiB)
    pub mem_mib: u64,
}

/// VM 몫 재료(설계 §6.1)
#[derive(Debug, Clone, PartialEq)]
pub struct ShareInputs {
    /// 노드 W
    pub node_w: f64,
    /// 유휴 W(없으면 0 — 모두 바쁜 몫)
    pub idle_w: Option<f64>,
    /// 같은 사이 호스트 전체의 바쁜 CPU 시간(ns, `/proc/stat`)
    pub host_cpu_ns: u64,
    /// 노드 메모리 전체(MiB)
    pub node_mem_mib: u64,
    pub vms: Vec<VmShareInput>,
}

/// VM마다 추정 W와 나누지 않은 "호스트" 몫: 유휴 `I`(노드 W를 넘지 않게 자름)는 할당 메모리 비로, 바쁜 몫 `D = P − I`는 CPU
/// 시간 비로 나눈다. 분모는 호스트 값과 VM 합 가운데 큰 것이라 VM 합이 노드 W를 넘지 않고, 남는 것(호스트 프로세스·
/// 할당하지 않은 메모리 몫)이 호스트 몫이다 — VM 합 + 호스트 = 노드 W.
pub fn vm_shares(i: &ShareInputs) -> (Vec<f64>, f64) {
    let p = if i.node_w.is_finite() {
        i.node_w.max(0.0)
    } else {
        0.0
    };
    let idle = i
        .idle_w
        .filter(|w| w.is_finite())
        .unwrap_or(0.0)
        .clamp(0.0, p);
    let busy = p - idle;
    let cpu_sum: u64 = i.vms.iter().filter_map(|v| v.cpu_ns).sum();
    let mem_sum: u64 = i
        .vms
        .iter()
        .filter(|v| v.cpu_ns.is_some())
        .map(|v| v.mem_mib)
        .sum();
    let cpu_all = i.host_cpu_ns.max(cpu_sum);
    let mem_all = i.node_mem_mib.max(mem_sum);
    let shares: Vec<f64> = i
        .vms
        .iter()
        .map(|v| {
            let Some(ns) = v.cpu_ns else {
                return 0.0;
            };
            let dynamic = if cpu_all > 0 {
                busy * ns as f64 / cpu_all as f64
            } else {
                0.0
            };
            let rest = if mem_all > 0 {
                idle * v.mem_mib as f64 / mem_all as f64
            } else {
                0.0
            };
            dynamic + rest
        })
        .collect();
    let host = (p - shares.iter().sum::<f64>()).max(0.0);
    (shares, host)
}

/// 유휴 W를 배운다(설계 §6.2, 계획 93-2부터 기록 파일로): 전력 기록 `Min30` 칸(1주)의 MIN 값 `mins`의 5번째 백분위를
/// 0 ~ AVG 값 `avgs`의 중앙값(이상값 막기)·[`MAX_WATTS`]로 자른다. 값 있는 MIN 칸이 [`MIN_IDLE_CELLS`]개보다 적거나 지금 원천
/// `source`가 추정(RAPL·모델)이면 배우지 않는다. 칸에 원천은 기록하지 않으므로 지금 원천의 값으로 본다.
pub fn learn_idle(mins: &[f64], avgs: &[f64], source: PowerSource) -> Option<u32> {
    if source.estimated() {
        return None;
    }
    let sorted = |cells: &[f64]| {
        let mut v: Vec<f64> = cells
            .iter()
            .copied()
            .filter(|w| w.is_finite() && *w > 0.0)
            .collect();
        v.sort_by(f64::total_cmp);
        v
    };
    let (mins, avgs) = (sorted(mins), sorted(avgs));
    if mins.len() < MIN_IDLE_CELLS {
        return None;
    }
    // 백분위는 이웃 두 값 사이를 곧게 잇는다
    let at = |v: &[f64], q: f64| {
        let pos = (v.len() - 1) as f64 * q;
        let (lo, hi) = (pos.floor() as usize, pos.ceil() as usize);
        v[lo] + (v[hi] - v[lo]) * (pos - lo as f64)
    };
    let p5 = at(&mins, 0.05);
    let cap = if avgs.is_empty() { p5 } else { at(&avgs, 0.5) };
    Some((p5.min(cap).round() as u32).min(MAX_WATTS))
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn c(source: PowerSource, watts: f64, age_s: u64) -> PowerCandidate {
        PowerCandidate {
            source,
            watts,
            age_s,
        }
    }

    #[test]
    fn sources_keep_their_order_and_names() {
        assert!(PowerSource::BmcRedfish < PowerSource::Model);
        // 계획 123: PDU가 맨 앞이다.
        assert!(PowerSource::Pdu < PowerSource::BmcRedfish);
        assert!(!PowerSource::Pdu.estimated());
        let names: Vec<String> = PowerSource::ALL
            .iter()
            .map(|s| {
                serde_json::to_value(s)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(
            names,
            [
                "pdu",
                "bmc_redfish",
                "bmc_ipmi",
                "ipmi_inband",
                "hwmon_meter",
                "rapl",
                "model"
            ]
        );
        for s in PowerSource::ALL {
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
        assert!(PowerSource::Rapl.estimated() && PowerSource::Model.estimated());
        assert!(!PowerSource::HwmonMeter.estimated());
    }

    /// 표: BMC가 끊기면(값이 오래됨) RAPL로, 나이는 간격의 3배까지, 0 W·NaN은 값이 아님, 설정이 고른 원천만.
    #[test]
    fn pick_source_table() {
        use PowerSource::*;
        use PowerSourceSetting as Set;
        let all = [
            c(BmcRedfish, 300.0, 30),
            c(Rapl, 120.0, 5),
            c(Model, 200.0, 0),
        ];
        assert_eq!(pick_source(&all, Set::Auto).unwrap().source, BmcRedfish);
        // 계획 123: PDU 값이 있으면 먼저, 90초(3 × 30) 넘으면 BMC로
        let with_pdu = [c(Pdu, 310.0, 25), c(BmcRedfish, 300.0, 30)];
        assert_eq!(pick_source(&with_pdu, Set::Auto).unwrap().source, Pdu);
        let stale_pdu = [c(Pdu, 310.0, 91), c(BmcRedfish, 300.0, 30)];
        assert_eq!(
            pick_source(&stale_pdu, Set::Auto).unwrap().source,
            BmcRedfish
        );
        assert_eq!(pick_source(&stale_pdu, Set::Pdu), None);
        // BMC 값이 180초(3 × 60) 넘게 오래됨 → RAPL
        let stale = [c(BmcRedfish, 300.0, 181), c(Rapl, 120.0, 5)];
        assert_eq!(pick_source(&stale, Set::Auto).unwrap().source, Rapl);
        let edge = [c(BmcRedfish, 300.0, 180), c(Rapl, 120.0, 5)];
        assert_eq!(pick_source(&edge, Set::Auto).unwrap().source, BmcRedfish);
        // 호스트 안 IPMI는 30초 간격 → 90초까지
        let inband = [c(IpmiInband, 250.0, 91), c(HwmonMeter, 240.0, 15)];
        assert_eq!(pick_source(&inband, Set::Auto).unwrap().source, HwmonMeter);
        // RAPL도 15초 넘음 → 모델
        let both = [
            c(BmcRedfish, 300.0, 181),
            c(Rapl, 120.0, 16),
            c(Model, 90.0, 0),
        ];
        assert_eq!(pick_source(&both, Set::Auto).unwrap().source, Model);
        // 0 W(DCMI 꺼짐)·NaN은 값이 아님
        let zero = [
            c(BmcIpmi, 0.0, 0),
            c(HwmonMeter, f64::NAN, 0),
            c(Rapl, 50.0, 0),
        ];
        assert_eq!(pick_source(&zero, Set::Auto).unwrap().source, Rapl);
        // 고른 원천만(차례 무시), `bmc`는 Redfish·IPMI 둘 다, `none`은 아무것도
        assert_eq!(pick_source(&all, Set::Model).unwrap().watts, 200.0);
        assert_eq!(pick_source(&all, Set::Hwmon), None);
        assert_eq!(pick_source(&all, Set::Bmc).unwrap().source, BmcRedfish);
        assert_eq!(
            pick_source(&[c(BmcIpmi, 210.0, 0), c(Rapl, 50.0, 0)], Set::Bmc)
                .unwrap()
                .source,
            BmcIpmi
        );
        assert_eq!(pick_source(&all, Set::None), None);
        assert_eq!(pick_source(&[], Set::Auto), None);
    }

    #[test]
    fn model_is_a_line_between_idle_and_max() {
        assert_eq!(model_watts(100.0, 400.0, 0.0), 100.0);
        assert_eq!(model_watts(100.0, 400.0, 50.0), 250.0);
        assert_eq!(model_watts(100.0, 400.0, 100.0), 400.0);
        assert_eq!(model_watts(100.0, 400.0, 130.0), 400.0);
        assert_eq!(model_watts(100.0, 400.0, -5.0), 100.0);
    }

    fn total(shares: &(Vec<f64>, f64)) -> f64 {
        shares.0.iter().sum::<f64>() + shares.1
    }

    /// 표: 합 = 노드 W, 유휴 0, CPU 0(나누기 없음), 새 VM(기준 없음)은 몫 없음.
    #[test]
    fn vm_shares_table() {
        let vm = |cpu_ns: Option<u64>, mem_mib: u64| VmShareInput { cpu_ns, mem_mib };
        // P 300, I 100 → D 200. 호스트 CPU 10 s 중 VM 둘이 4 s·1 s, 메모리 64 GiB 중 16·16.
        let i = ShareInputs {
            node_w: 300.0,
            idle_w: Some(100.0),
            host_cpu_ns: 10_000_000_000,
            node_mem_mib: 65_536,
            vms: vec![
                vm(Some(4_000_000_000), 16_384),
                vm(Some(1_000_000_000), 16_384),
            ],
        };
        let s = vm_shares(&i);
        assert!((s.0[0] - (80.0 + 25.0)).abs() < 1e-9, "{s:?}");
        assert!((s.0[1] - (20.0 + 25.0)).abs() < 1e-9, "{s:?}");
        assert!((s.1 - 150.0).abs() < 1e-9);
        assert!((total(&s) - 300.0).abs() < 1e-9);
        // 유휴 0(모름도 같음): 모두 CPU 비
        for idle in [Some(0.0), None] {
            let s = vm_shares(&ShareInputs {
                idle_w: idle,
                ..i.clone()
            });
            assert!((s.0[0] - 120.0).abs() < 1e-9);
            assert!((total(&s) - 300.0).abs() < 1e-9);
        }
        // 유휴가 노드 W를 넘으면 노드 W로 자름(바쁜 몫 0)
        let s = vm_shares(&ShareInputs {
            idle_w: Some(500.0),
            ..i.clone()
        });
        assert!((s.0[0] - 75.0).abs() < 1e-9);
        // CPU 시간 0: 바쁜 몫은 모두 호스트, 0으로 나누지 않음. 새 VM(기준 없음)은 몫 없음.
        let s = vm_shares(&ShareInputs {
            host_cpu_ns: 0,
            vms: vec![vm(Some(0), 16_384), vm(None, 16_384)],
            ..i.clone()
        });
        assert!((s.0[0] - 25.0).abs() < 1e-9, "{s:?}");
        assert_eq!(s.0[1], 0.0);
        assert!((total(&s) - 300.0).abs() < 1e-9);
        // VM CPU 합이 호스트 값보다 크면(재는 때가 조금 다름) 분모는 VM 합 — VM 합이 노드 W를 넘지 않는다
        let s = vm_shares(&ShareInputs {
            host_cpu_ns: 1_000_000_000,
            ..i.clone()
        });
        assert!(s.0.iter().sum::<f64>() <= 300.0 + 1e-9);
        assert!(s.1 >= 0.0);
        // VM 없음·노드 W NaN
        let s = vm_shares(&ShareInputs {
            vms: vec![],
            ..i.clone()
        });
        assert_eq!(s, (vec![], 300.0));
        let s = vm_shares(&ShareInputs {
            node_w: f64::NAN,
            ..i
        });
        assert_eq!(s.0, vec![0.0, 0.0]);
        assert_eq!(s.1, 0.0);
    }

    #[test]
    fn learn_idle_table() {
        use PowerSource::*;
        // 모자라면 없음(하루치 48칸)
        let few = vec![100.0; MIN_IDLE_CELLS - 1];
        assert_eq!(learn_idle(&few, &few, BmcIpmi), None);
        // MIN 100~299 W 고르게 200칸 → 5번째 백분위 109.95 → 110, AVG 중앙값이 더 크면 그대로
        let mins: Vec<f64> = (0..200).map(|i| 100.0 + f64::from(i)).collect();
        let avgs = vec![250.0; 200];
        assert_eq!(learn_idle(&mins, &avgs, BmcIpmi), Some(110));
        // AVG 중앙값이 상한(이상값 막기)
        assert_eq!(learn_idle(&mins, &[90.0; 10], HwmonMeter), Some(90));
        // AVG를 모르면 MIN만
        assert_eq!(learn_idle(&mins, &[], HwmonMeter), Some(110));
        // RAPL·모델은 배우지 않는다
        assert_eq!(learn_idle(&mins, &avgs, Rapl), None);
        assert_eq!(learn_idle(&mins, &avgs, Model), None);
        // 0·NaN은 값이 아님, 상한 20,000
        let huge = vec![90_000.0; 200];
        assert_eq!(learn_idle(&huge, &huge, HwmonMeter), Some(MAX_WATTS));
        let zeros: Vec<f64> = (0..200)
            .map(|i| if i % 2 == 0 { 0.0 } else { f64::NAN })
            .collect();
        assert_eq!(learn_idle(&zeros, &avgs, HwmonMeter), None);
    }

    #[test]
    fn config_checks() {
        let ok = PowerMeterConfig {
            source: PowerSourceSetting::Model,
            idle_w: Some(90),
            max_w: Some(400),
            rapl_overhead_w: Some(60),
            outlets: Vec::new(),
        };
        assert!(ok.validate().is_ok());
        assert_eq!(ok.model(), Some((90.0, 400.0)));
        assert!(PowerMeterConfig::default().validate().is_ok());
        let bad = |c: PowerMeterConfig| c.validate().unwrap_err();
        assert_eq!(
            bad(PowerMeterConfig {
                idle_w: Some(0),
                ..Default::default()
            }),
            "power.idle_w: must be 1-20000 watts"
        );
        assert!(
            bad(PowerMeterConfig {
                max_w: Some(20_001),
                ..Default::default()
            })
            .contains("max_w")
        );
        assert_eq!(
            bad(PowerMeterConfig {
                idle_w: Some(400),
                max_w: Some(400),
                ..Default::default()
            }),
            "power.idle_w must be below power.max_w"
        );
        assert!(
            bad(PowerMeterConfig {
                source: PowerSourceSetting::Model,
                idle_w: Some(90),
                ..Default::default()
            })
            .contains("model")
        );
        // 모르는 칸은 거절, 빈 설정은 빈 객체(auto는 쓰지 않음)
        assert!(serde_json::from_value::<PowerMeterConfig>(json!({ "nope": 1 })).is_err());
        assert_eq!(
            serde_json::to_value(PowerMeterConfig::default()).unwrap(),
            json!({})
        );
        let c: PowerMeterConfig =
            serde_json::from_value(json!({ "source": "ipmi_inband", "rapl_overhead_w": 40 }))
                .unwrap();
        assert_eq!(c.source, PowerSourceSetting::IpmiInband);
        assert!(serde_json::from_value::<PowerMeterConfig>(json!({ "source": "nope" })).is_err());
        // 계획 123: 원천 pdu는 콘센트가 있어야 하고, 콘센트는 검사된다.
        let pdu: PowerMeterConfig = serde_json::from_value(json!({ "source": "pdu" })).unwrap();
        assert!(bad(pdu).contains("outlets"));
        let pdu: PowerMeterConfig = serde_json::from_value(json!({
            "source": "pdu", "outlets": [{ "pdu": "rack3-a", "outlet": "7" }, { "pdu": "rack3-b", "outlet": "7" }]
        }))
        .unwrap();
        assert!(pdu.validate().is_ok());
        assert_eq!(
            serde_json::to_value(&pdu).unwrap()["outlets"][1]["pdu"],
            "rack3-b"
        );
        assert!(PowerSourceSetting::Pdu.allows(PowerSource::Pdu));
        assert!(!PowerSourceSetting::Pdu.allows(PowerSource::BmcRedfish));
    }

    #[test]
    fn node_power_info_is_small_when_empty() {
        assert_eq!(
            serde_json::to_value(NodePowerInfo::default()).unwrap(),
            json!({})
        );
        let info = NodePowerInfo {
            source: Some(PowerSource::Rapl),
            sources: vec![PowerSource::Rapl, PowerSource::Model],
            idle_w: Some(85),
            idle_learned: true,
            wol: vec![WolPort {
                iface: "eno1".into(),
                mac: "3c:ec:ef:12:34:56".into(),
                supported: true,
                enabled: false,
            }],
            pdu_check: None,
        };
        let v = serde_json::to_value(&info).unwrap();
        assert_eq!(v["source"], "rapl");
        assert_eq!(serde_json::from_value::<NodePowerInfo>(v).unwrap(), info);
    }
}
