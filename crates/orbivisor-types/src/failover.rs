//! 노드 2대 자동 넘겨받기(계획 142)의 상태. 노드마다 자기 자리를 알린다(`GET /cluster/failover` — 응답한 노드의 것).

use serde::{Deserialize, Serialize};

/// 넘겨받기에서 이 노드의 자리
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum FailoverRole {
    /// 노드가 둘(투표 하나 + 대기 하나)이 아니다(3대 이상이면 Raft 과반수, 감시 노드가 있으면 투표 셋).
    #[default]
    Off,
    /// 단독 투표 노드(주 노드)
    Primary,
    /// 대기 노드(learner): 주 노드가 응답하지 않으면 전원을 끄고 넘겨받는다.
    Standby,
    /// 다시 켜진 주 노드가 상대를 확인할 때까지 선거를 끄고 기다린다.
    Held,
}

/// 넘겨받지 못하는 까닭
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum FailoverProblem {
    /// 상대 노드에 전원 끄기 펜싱 설정이 없다.
    NoFencing,
    /// 상대 노드의 전원을 끄지 못했거나 꺼진 것을 확인하지 못했다.
    FenceFailed,
    /// 이 노드(대기)가 켜진 뒤 주 노드의 답을 받은 적이 없다(옛 버전 주 노드이거나 이 노드의 기록이 낡았을 수 있음) —
    /// 저절로 넘겨받지 않는다.
    NotSeen,
    /// 저장소를 옆으로 옮기고 돌아오는 이 노드가 따르는 리더가 옛 버전이라 따라잡았는지 확인하지 못한다 — 리더 노드를
    /// 올릴 때까지 선거를 끈 채 기다린다.
    RejoinOldLeader,
}

/// 이 노드의 넘겨받기 상태
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FailoverStatus {
    pub role: FailoverRole,
    /// 상대 노드 이름(모르면 id)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub peer: Option<String>,
    /// 마지막으로 물었을 때 상대가 답했는지(아직 묻지 않았으면 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub peer_reachable: Option<bool>,
    /// 상대가 답하지 않은 지 몇 초
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub unreachable_secs: Option<u64>,
    /// 상대가 이만큼 답하지 않으면 전원을 끄고 넘겨받는다(초)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub takeover_after_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub problem: Option<FailoverProblem>,
    /// 지금 손으로 올릴 수 있다(`POST /cluster/promote`)
    #[serde(default)]
    pub can_promote: bool,
}

/// `POST /cluster/promote`: 상대 노드가 꺼졌다고 운영자가 보증하고 이 노드를 단독 투표 노드로 올린다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct PromoteRequest {
    /// 상대 노드 이름을 그대로(잘못 누르기 막기)
    pub confirm: String,
}
