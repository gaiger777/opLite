//! 에너지 설정(계획 93 §7·§9.4): `SettingsSpec.energy`. 탄소(`carbon`, 93-2)와 DPM(`dpm`, 93-4) 두 칸 모두 선택 칸이고, 없으면
//! 쓰지 않아 옛 노드도 설정을 계속 푼다(API는 기능 `power-metrics`·`dpm`이 모두 있을 때만 받는다). 두 단계가 나란히 가므로
//! 먼저 끝난 쪽이 이 파일을 두 칸으로 만들고 다른 쪽은 칸 몸만 채운다(계획 93 "함께 할 수 있는 것").

use serde::{Deserialize, Serialize};

use crate::dpm::DpmSettings;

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

/// 탄소 설정 자리(설계 §7.1). 칸은 93-2가 더한다 — 그 전에는 빈 객체만 받는다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CarbonSettings {}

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
}
