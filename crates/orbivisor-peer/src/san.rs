//! SAN 훑어보기(계획 181)의 노드 사이 RPC(`SanScan`). 답하는 처리는 orbivisord가 [`SanSource`]로 넣는다(위트니스는 넣지 않는다).
//! 요청에는 배열에 붙는 비밀이 들 수 있으므로 기록하지 않는다.

use async_trait::async_trait;
use orbivisor_types::san::{SanAccess, SanNodeScan};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanScanRequest {
    pub access: SanAccess,
}

/// 이 노드에서 배열에 붙어 보이는 LUN을 읽는 처리
#[async_trait]
pub trait SanSource: Send + Sync {
    /// LUN 목록을 읽지 못하면 오류다(`failed_precondition`). 붙지 못한 것은 결과의 `error`다.
    async fn scan(&self, access: SanAccess) -> Result<SanNodeScan, String>;
}
