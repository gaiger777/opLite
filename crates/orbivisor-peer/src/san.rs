//! SAN 훑어보기(계획 181)의 노드 사이 RPC(`SanScan`). 답하는 처리는 orbivisord가 [`SanSource`]로 넣는다(위트니스는 넣지 않는다).
//! 요청에는 배열에 붙는 비밀이 들 수 있으므로 기록하지 않는다.

use async_trait::async_trait;
use orbivisor_types::san::{SanAccess, SanFcPath, SanLunSize, SanNodeScan, SanVgStep};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanScanRequest {
    pub access: SanAccess,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanVgStepRequest {
    pub step: SanVgStep,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanVgStepReply {
    pub luns: Vec<SanLunSize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanAcceptPathsRequest {
    /// 공유 LVM 풀
    pub pool: Uuid,
    pub paths: Vec<SanFcPath>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanAcceptPathsReply {
    pub paths: Vec<SanFcPath>,
}

/// 이 노드에서 배열에 붙어 보이는 LUN을 읽는 처리
#[async_trait]
pub trait SanSource: Send + Sync {
    /// LUN 목록을 읽지 못하면 오류다(`failed_precondition`). 붙지 못한 것은 결과의 `error`다.
    async fn scan(&self, access: SanAccess) -> Result<SanNodeScan, String>;

    /// 볼륨 그룹을 늘리기 전에 이 노드가 할 일(계획 189). 할 수 없으면 오류다(`failed_precondition`).
    async fn vg_step(&self, step: SanVgStep) -> Result<Vec<SanLunSize>, String>;

    /// 풀 `pool`로 가는 경로 `paths` 가운데 지금도 끊긴 것을 정상으로 받아들이고 받아들인 것을 돌려준다.
    async fn accept_paths(
        &self,
        pool: Uuid,
        paths: Vec<SanFcPath>,
    ) -> Result<Vec<SanFcPath>, String>;
}
