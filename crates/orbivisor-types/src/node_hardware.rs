//! 노드 하드웨어 감시 설정(계획 82 §7.3): 노드마다 `NodeHardware` 리소스 하나(id·이름 = 노드 id·이름)에 BMC 연결(Redfish·
//! IPMI over LAN·펜싱 설정에서 가져오기)과 원천 켜기(호스트 안 IPMI·SMART), 무시할 부품을 둔다. 읽는 쪽은 그 노드 자신이다
//! (자기 BMC를 관리망으로). `NodeSpec`은 `deny_unknown_fields`라 옛 노드가 풀지 못하므로 펜싱처럼 따로 둔다. BMC 비밀번호는
//! 펜싱과 같은 길이다(Raft에만 — API는 `has_password`만, watch로 내보내지 않고 admin만 읽는다, `Debug`는 가린다).

use serde::{Deserialize, Serialize};

use crate::fence::{FenceMethod, IpmiFence, NodeFenceSpec, RedfishFence};
use crate::resource::{Kind, Resource, ResourceSpec};

pub type NodeHardware = Resource<NodeHardwareSpec, NodeHardwareStatus>;

/// 무시할 부품 id 수의 상한
pub const MAX_IGNORE: usize = 32;
/// 무시할 부품 id 하나의 최대 길이(부품 id와 같다)
pub const MAX_IGNORE_ID: usize = crate::hardware::MAX_COMPONENT_ID;

/// 노드 하나의 하드웨어 감시 설정
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NodeHardwareSpec {
    /// 이 노드의 BMC(없으면 BMC를 읽지 않는다). Redfish면 호스트 안 IPMI는 읽지 않는다(같은 부품을 두 번 세지 않게).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub bmc: Option<BmcConfig>,
    /// `/dev/ipmi0`가 있으면 호스트 안 IPMI(자격 증명 없음)로 센서·이벤트 기록을 읽는다.
    #[serde(default = "yes")]
    #[cfg_attr(feature = "openapi", schema(default = true))]
    pub inband_ipmi: bool,
    /// `smartctl`로 디스크 SMART를 읽는다.
    #[serde(default = "yes")]
    #[cfg_attr(feature = "openapi", schema(default = true))]
    pub smart: bool,
    /// 무시할 부품 id(32개까지 — 빈 PSU 슬롯·늘 빨간 센서). 단계 `ok`, 이유 `ignored`로 적는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub ignore: Vec<String>,
    /// 전력 읽기(계획 93-1): 원천 고르기·유휴/최대 W(모델·VM 몫의 유휴 기준)·RAPL 덧셈. 없으면 쓰지 않아 옛 바이트 그대로이고,
    /// 옛 노드는 이 칸을 거절하므로 모든 노드가 `power-metrics`를 알 때만 받는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub power: Option<crate::power::PowerMeterConfig>,
}

impl Default for NodeHardwareSpec {
    fn default() -> Self {
        Self {
            bmc: None,
            inband_ipmi: true,
            smart: true,
            ignore: Vec::new(),
            power: None,
        }
    }
}

impl ResourceSpec for NodeHardwareSpec {
    const KIND: Kind = Kind::NodeHardware;
    type Status = NodeHardwareStatus;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct NodeHardwareStatus {}

/// BMC 연결. `from_fence`는 이 노드 `NodeFence`의 첫 Redfish·IPMI 방법을 그대로 읽기에 쓴다(전원 권한이 있는 계정 —
/// 읽기 전용 계정을 따로 두기를 권한다).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BmcConfig {
    Redfish(RedfishFence),
    Ipmi(IpmiFence),
    FromFence,
}

/// 읽기에 쓸 BMC(`from_fence`를 푼 것)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bmc {
    Redfish(RedfishFence),
    Ipmi(IpmiFence),
}

impl BmcConfig {
    /// 읽기에 쓸 BMC: `from_fence`면 `fence`의 첫 Redfish·IPMI 방법(없으면 None).
    pub fn resolve(&self, fence: Option<&NodeFenceSpec>) -> Option<Bmc> {
        match self {
            Self::Redfish(r) => Some(Bmc::Redfish(r.clone())),
            Self::Ipmi(i) => Some(Bmc::Ipmi(i.clone())),
            Self::FromFence => fence?.methods.iter().find_map(|m| match m {
                FenceMethod::Redfish(r) => Some(Bmc::Redfish(r.clone())),
                FenceMethod::Ipmi(i) => Some(Bmc::Ipmi(i.clone())),
                FenceMethod::Command(_) | FenceMethod::Pdu(_) => None,
            }),
        }
    }
}

impl NodeHardwareSpec {
    /// 형식만 본다(노드·펜싱 설정이 있는지는 API가 본다). BMC 칸은 펜싱 방법과 같은 규칙이다.
    pub fn validate(&self) -> Result<(), String> {
        let method = match &self.bmc {
            Some(BmcConfig::Redfish(r)) => Some(FenceMethod::Redfish(r.clone())),
            Some(BmcConfig::Ipmi(i)) => Some(FenceMethod::Ipmi(i.clone())),
            _ => None,
        };
        if let Some(m) = method {
            NodeFenceSpec { methods: vec![m] }.validate().map_err(|e| {
                let text = e.to_string();
                format!("bmc: {}", text.strip_prefix("method 1: ").unwrap_or(&text))
            })?;
        }
        if self.ignore.len() > MAX_IGNORE {
            return Err(format!("ignore: give at most {MAX_IGNORE} part ids"));
        }
        for id in &self.ignore {
            if id.trim().is_empty() || id.len() > MAX_IGNORE_ID || id.chars().any(char::is_control)
            {
                return Err(format!(
                    "ignore: {id:?} must be 1-{MAX_IGNORE_ID} bytes without control characters"
                ));
            }
        }
        if let Some(power) = &self.power {
            power.validate()?;
        }
        Ok(())
    }
}

fn yes() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::fence::CommandFence;

    #[test]
    fn kind_and_defaults() {
        assert_eq!(NodeHardwareSpec::KIND, Kind::NodeHardware);
        assert_eq!(Kind::NodeHardware.as_str(), "node-hardware");
        let s: NodeHardwareSpec = serde_json::from_value(json!({})).unwrap();
        assert_eq!(s, NodeHardwareSpec::default());
        assert_eq!(
            serde_json::to_value(&s).unwrap(),
            json!({ "inband_ipmi": true, "smart": true })
        );
        let s: NodeHardwareSpec =
            serde_json::from_value(json!({ "bmc": { "kind": "from_fence" }, "ignore": ["PSU3"] }))
                .unwrap();
        assert_eq!(s.bmc, Some(BmcConfig::FromFence));
        assert!(serde_json::from_value::<NodeHardwareSpec>(json!({ "nope": 1 })).is_err());
        assert!(
            serde_json::from_value::<NodeHardwareSpec>(
                json!({ "bmc": { "kind": "redfish", "url": "https://b", "user": "u", "extra": 1 } })
            )
            .is_err()
        );
    }

    /// 계획 93-1: `power`가 없으면 옛 바이트 그대로, 있으면 오가고 검사된다.
    #[test]
    fn power_settings_are_optional() {
        let old =
            r#"{"bmc":{"kind":"from_fence"},"inband_ipmi":true,"smart":false,"ignore":["PSU3"]}"#;
        let s: NodeHardwareSpec = serde_json::from_str(old).unwrap();
        assert_eq!(s.power, None);
        assert_eq!(serde_json::to_string(&s).unwrap(), old);
        let s: NodeHardwareSpec = serde_json::from_value(json!({
            "power": { "source": "model", "idle_w": 90, "max_w": 400 }
        }))
        .unwrap();
        assert!(s.validate().is_ok());
        assert_eq!(
            serde_json::to_value(&s).unwrap()["power"],
            json!({ "source": "model", "idle_w": 90, "max_w": 400 })
        );
        let bad: NodeHardwareSpec =
            serde_json::from_value(json!({ "power": { "idle_w": 500, "max_w": 400 } })).unwrap();
        assert!(bad.validate().unwrap_err().contains("idle_w"));
    }

    #[test]
    fn the_password_never_shows_in_debug() {
        let s: NodeHardwareSpec = serde_json::from_value(json!({
            "bmc": { "kind": "ipmi", "address": "10.0.9.11", "user": "monitor", "password": "s3cret" }
        }))
        .unwrap();
        assert!(!format!("{s:?}").contains("s3cret"));
    }

    #[test]
    fn validates_like_fencing() {
        let bad: NodeHardwareSpec = serde_json::from_value(json!({
            "bmc": { "kind": "redfish", "url": "https://bmc/redfish/v1", "user": "u" }
        }))
        .unwrap();
        assert_eq!(
            bad.validate().unwrap_err(),
            "bmc: url must be only the scheme, host and port (no path, query or fragment)"
        );
        let many = NodeHardwareSpec {
            ignore: (0..33).map(|i| format!("p{i}")).collect(),
            ..Default::default()
        };
        assert!(many.validate().is_err());
        let blank = NodeHardwareSpec {
            ignore: vec![" ".into()],
            ..Default::default()
        };
        assert!(blank.validate().is_err());
        assert!(NodeHardwareSpec::default().validate().is_ok());
    }

    #[test]
    fn from_fence_takes_the_first_bmc_method() {
        let fence = NodeFenceSpec {
            methods: vec![
                FenceMethod::Command(CommandFence {
                    off: "pdu off".into(),
                    status: "pdu status".into(),
                    on: None,
                }),
                FenceMethod::Ipmi(IpmiFence {
                    address: "10.0.9.11".into(),
                    port: 623,
                    user: "admin".into(),
                    password: Some("pw".into()),
                    lanplus: true,
                }),
            ],
        };
        let got = BmcConfig::FromFence.resolve(Some(&fence));
        assert!(matches!(got, Some(Bmc::Ipmi(i)) if i.address == "10.0.9.11"));
        assert_eq!(BmcConfig::FromFence.resolve(None), None);
    }
}
