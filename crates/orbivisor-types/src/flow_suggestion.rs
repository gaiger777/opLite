//! 흐름 → 보안 그룹 제안 리소스(계획 89 §8, 기능 `flow-suggestions`): Kind `FlowSuggestion`은 "이 범위·기간의 흐름에서 이런
//! 묶음·규칙·고치기를 권한다"를 Raft에 둔다 — 사람 A가 만들고 관리자 B가 검토·적용하므로 클러스터 어디서나 보인다(§8.5).
//! 셈은 Task `flow-suggest`가 요청을 받은 API 노드에서 [`crate::flow_suggest::suggest`]로 하고 결과를 status에 쓴다.
//!
//! 상태(§8.6): `computing → ready`(→ 89-7 `applied → enforced`), 그 밖 `failed`·`dismissed`·`stale`(셈한 입력의 지문이 바뀜).
//! 활성(`computing`·`ready`·`stale`)은 16개까지, 닫힌 것(`failed`·`dismissed`·`applied`·`enforced`)은 30일 뒤 리더가 지운다.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::flow_suggest::{GroupBy, SuggestOutput, SuggestionEdits, Window};
use crate::flow_watch::{FlowWatchError, FlowWatchScope, FlowWatchSpec};
use crate::resource::{Kind, Resource, ResourceSpec};

/// 활성 제안 수 상한
pub const MAX_ACTIVE_SUGGESTIONS: usize = 16;
/// 닫힌 것까지 센 제안 수 상한(만들기만 — 닫힌 제안은 30일 남으므로 쌓이지 않게)
pub const MAX_STORED_SUGGESTIONS: usize = 4 * MAX_ACTIVE_SUGGESTIONS;
/// 닫힌 제안을 지우기 전에 남겨 두는 시간(리더 정리)
pub const CLOSED_KEEP_SECS: u64 = 30 * 86_400;
/// 기간 상한(흐름 보존 상한 90일)
pub const MAX_WINDOW_SECS: u64 = 90 * 86_400;
/// 기본 기간(지금까지 7일 — 그보다 늦게 시작한 관측이면 관측 시작부터)
pub const DEFAULT_WINDOW_SECS: u64 = 7 * 86_400;

/// 제안 요청(§8.1). 만든 뒤에는 `edits`만 바뀐다(`PATCH` — 다시 셈).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct FlowSuggestionSpec {
    /// 무엇을 보나(관측 범위와 같은 꼴, 칸 하나만)
    pub scope: FlowWatchScope,
    /// 어느 기간의 흐름으로(유닉스 초)
    pub window: Window,
    /// VM을 어떻게 묶나(`auto`·`label:<키>`·`folder`·`behavior`·`none`)
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(value_type = String, default = "auto", example = "label:tier"))]
    pub group_by: GroupBy,
    /// 나가기 규칙도(+ 끝 `out drop`) — 기본은 들어오기만(§18 물음 4)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub egress: bool,
    /// 막힌(막힐 뻔한) 흐름도 규칙으로(확신도 낮음)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_denied: bool,
    /// 사람이 고친 것(묶음 이름·VM 옮기기·뺀 규칙)
    #[serde(default, skip_serializing_if = "SuggestionEdits::is_empty")]
    pub edits: SuggestionEdits,
}

impl ResourceSpec for FlowSuggestionSpec {
    const KIND: Kind = Kind::FlowSuggestion;
    type Status = FlowSuggestionStatus;
}

pub type FlowSuggestion = Resource<FlowSuggestionSpec, FlowSuggestionStatus>;

/// 제안의 상태(§8.6)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SuggestionState {
    /// Task가 셈하는 중
    #[default]
    Computing,
    Ready,
    /// 셈하지 못함(`error`)
    Failed,
    /// 셈한 뒤 범위 VM·NIC·그룹이 바뀜 — 다시 셈해야(`PATCH`) 적용할 수 있다
    Stale,
    /// 기록만으로 적용함(89-7)
    Applied,
    /// 집행으로 올림(89-7)
    Enforced,
    /// 버림
    Dismissed,
}

impl SuggestionState {
    /// 활성(상한을 세는 것): 셈 중·준비·stale
    pub fn is_active(self) -> bool {
        matches!(
            self,
            SuggestionState::Computing | SuggestionState::Ready | SuggestionState::Stale
        )
    }
}

/// 제안의 결과와 상태. 셈 결과([`SuggestOutput`] — 묶음·규칙·고치기·경고·셈한 양)는 같은 높이에 펼친다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct FlowSuggestionStatus {
    pub state: SuggestionState,
    /// 셈하지 못한 까닭
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
    /// 마지막 셈 Task
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub task: Option<Uuid>,
    /// 상태가 마지막으로 바뀐 시각(유닉스 초 — 닫힌 제안 정리)
    pub since: u64,
    /// 셈한 입력의 지문(범위 VM의 레이블·폴더·NIC, 걸린·만들·가리키는 그룹) — 다르면 `stale`
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub fingerprint: Option<String>,
    #[serde(flatten)]
    pub result: SuggestOutput,
}

impl FlowSuggestionSpec {
    /// 모양 검사(시각과 무관한 것): 범위 칸 하나·VM 수·레이블, 기간 `from < to`·90일 안
    pub fn validate(&self) -> Result<(), FlowSuggestionError> {
        FlowWatchSpec {
            scope: self.scope.clone(),
            until: 0,
            log: Default::default(),
            note: None,
        }
        .validate()
        .map_err(FlowSuggestionError::Scope)?;
        if self.window.from >= self.window.to {
            return Err(FlowSuggestionError::EmptyWindow);
        }
        if self.window.secs() > MAX_WINDOW_SECS {
            return Err(FlowSuggestionError::LongWindow);
        }
        Ok(())
    }

    /// 관측 범위 모양(범위 셈 함수를 함께 쓴다)
    pub fn as_watch(&self) -> FlowWatchSpec {
        FlowWatchSpec {
            scope: self.scope.clone(),
            until: self.window.to,
            log: Default::default(),
            note: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FlowSuggestionError {
    #[error("{0}")]
    Scope(FlowWatchError),
    #[error("window.from must be before window.to")]
    EmptyWindow,
    #[error("the window is longer than 90 days")]
    LongWindow,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn spec_and_status_shapes() {
        let spec: FlowSuggestionSpec = serde_json::from_value(json!({
            "scope": { "labels": { "tier": "web" } }, "window": { "from": 1, "to": 2 }
        }))
        .unwrap();
        assert_eq!(spec.group_by, GroupBy::Auto);
        spec.validate().unwrap();
        // 기본 칸은 쓰지 않는다
        assert_eq!(
            serde_json::to_value(&spec).unwrap(),
            json!({ "scope": { "labels": { "tier": "web" } }, "window": { "from": 1, "to": 2 }, "group_by": "auto" })
        );
        for bad in [
            json!({ "scope": {}, "window": { "from": 1, "to": 2 } }),
            json!({ "scope": { "labels": { "a": "b" } }, "window": { "from": 2, "to": 2 } }),
            json!({ "scope": { "labels": { "a": "b" } }, "window": { "from": 0, "to": MAX_WINDOW_SECS + 1 } }),
        ] {
            let spec: FlowSuggestionSpec = serde_json::from_value(bad.clone()).unwrap();
            assert!(spec.validate().is_err(), "{bad}");
        }
        assert!(
            serde_json::from_value::<FlowSuggestionSpec>(json!({
                "scope": { "vms": [] }, "window": { "from": 1, "to": 2 }, "group_by": "tier"
            }))
            .is_err()
        );
        // 상태: 결과 칸은 같은 높이
        let status = FlowSuggestionStatus {
            state: SuggestionState::Ready,
            since: 5,
            ..Default::default()
        };
        let v = serde_json::to_value(&status).unwrap();
        assert_eq!(v["state"], "ready");
        assert_eq!(v["group_by"], "auto");
        assert!(v["groups"].as_array().unwrap().is_empty());
        assert_eq!(
            serde_json::from_value::<FlowSuggestionStatus>(v).unwrap(),
            status
        );
        assert_eq!(
            serde_json::from_value::<FlowSuggestionStatus>(json!({})).unwrap(),
            FlowSuggestionStatus::default()
        );
        assert!(SuggestionState::Stale.is_active() && !SuggestionState::Dismissed.is_active());
    }
}
