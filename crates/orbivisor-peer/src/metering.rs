//! 계량 곁 장부 메우기 RPC(`ReadMeteringRange`, 계획 87-2 §4.4): 스냅샷을 받아 Raft 로그의 한 구간을 적용하지 않은 구성원이
//! 이웃 구성원에게 그 구간이 만든 사건·시간 칸을 쪽으로 받는다. 관찰 노드는 장부가 없어 `failed_precondition`이다.

use orbivisor_cluster::metering::MeteringCursor;
use serde::{Deserialize, Serialize};

/// 답 한 쪽의 바이트 예산(설계 §4.4 — 4 MiB)
pub const MAX_METERING_PAGE_BYTES: usize = 4 << 20;

/// Raft index [from, to] 구간이 만든 줄을 `cursor` 다음부터
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeteringRangeRequest {
    pub from: u64,
    pub to: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<MeteringCursor>,
}
