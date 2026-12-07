//! 최적 배치 상태의 노드 사이 RPC(`ReadPlacement`): 리더가 아닌 노드의 API가 리더 메모리의 노드 부하와 균형
//! 조정기 결과를 읽는다. 답하는 처리는 opld가 [`PlacementSource`]로 넣는다. 계획 93-6: 배치가 자리 없음으로 거절하면
//! 리더의 전원 관리자에 알린다(`RecordPlacementShortfall` — 리더 메모리 5분, 대기 노드를 깨움).

use async_trait::async_trait;
use orbivisor_types::placement::PlacementStatus;
use serde::{Deserialize, Serialize};

/// 최적 배치 상태 읽기(값 없음)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlacementRequest {}

/// 자리 모자람 알림(계획 93-6): 거절 까닭(사람 글 — 기록용)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortfallRequest {
    pub reason: String,
}

/// 리더의 최적 배치 상태를 만드는 처리
#[async_trait]
pub trait PlacementSource: Send + Sync {
    /// 상태를 만든다. 리더가 아니면 오류다(`failed_precondition`).
    async fn status(&self) -> Result<PlacementStatus, String>;

    /// 다른 노드의 배치가 자리 없음으로 거절했다(계획 93-6). 리더가 아니면 오류다(`failed_precondition`).
    async fn shortfall(&self, reason: String) -> Result<(), String> {
        let _ = reason;
        Err("this node does not keep power management".into())
    }
}
