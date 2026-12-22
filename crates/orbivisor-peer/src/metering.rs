//! 계량 RPC.
//! - `ReadMeteringRange`(계획 87-2 §4.4): 스냅샷을 받아 Raft 로그의 한 구간을 적용하지 않은 구성원이 이웃 구성원에게 그
//!   구간이 만든 사건·시간 칸을 쪽으로 받는다. 관찰 노드는 장부가 없어 `failed_precondition`이다.
//! - `ReadOpenUsage`(계획 87-3): 노드 계량기가 아직 장부에 넣지 않은 시간 칸(열린 칸·대기열의 닫은 칸). 질의가 "지금
//!   시간"을 채운다(87-4). 노드 로컬 값이라 관찰 노드도 답한다.

use orbivisor_cluster::metering::MeteringCursor;
use orbivisor_types::metering::UsageSlot;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 답 한 쪽의 바이트 예산(설계 §4.4 — 4 MiB)
pub const MAX_METERING_PAGE_BYTES: usize = 4 << 20;

/// Raft index [from, to] 구간이 만든 줄을 `cursor` 다음부터
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeteringRangeRequest {
    pub from: u64,
    pub to: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<MeteringCursor>,
    /// 답하는 구성원의 장부에도 빈 구간이 있으면 거절하지 말고 가진 것만 주고 빠진 부분을 `MeteringPage::missing`에 알린다.
    /// 옛 판은 이 칸을 모르니 보내는 쪽만 켠다(옛 판 노드는 예전처럼 거절한다).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
}

/// 아직 장부에 없는 시간 칸 읽기. `vms`가 비면 이 노드의 모든 VM이다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenUsageRequest {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vms: Vec<Uuid>,
}

/// 이 노드의 열린 칸과 대기열(닫았지만 Raft 커밋 전)의 칸. 같은 칸 열쇠는 하나만(높은 `rev`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenUsageReply {
    pub slots: Vec<UsageSlot>,
}

/// 이 노드 계량기의 열린 칸을 읽는 처리(opld가 넣는다)
pub trait OpenUsageSource: Send + Sync {
    fn open_usage(&self, vms: &[Uuid]) -> Vec<UsageSlot>;
}
