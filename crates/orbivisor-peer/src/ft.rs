//! 무중단 이중화(계획 177)의 심장 박동. FT VM의 두 노드가 0.2초마다 주고받아 상대를 잃었는지 안다. VM마다가 아니라 상대 노드마다 한 번에
//! 묶어 보낸다.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 보내는 노드가 `vm`의 회차 `epoch`를 함께 돌리고 있다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FtBeat {
    pub vm: Uuid,
    pub epoch: u64,
    /// 보내는 노드에서 늘기만 한다. 늦게 온 박동이 살아 있는 것으로 보이지 않게 한다.
    pub seq: u64,
    /// 보내는 데몬이 곧 다시 뜬다. 손님은 그대로 도므로 한동안 박동이 없어도 잃은 것으로 보지 말라.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub leaving: bool,
    /// 받는 데몬이 다시 뜨기를 기다린다(`leaving`의 답)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waits: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FtBeats {
    pub beats: Vec<FtBeat>,
}

/// 받은 박동의 처리
#[async_trait]
pub trait FtSource: Send + Sync {
    /// `from`(인증서로 확인한 노드)의 박동을 듣고, 함께 돌리는 VM에 대한 이 노드의 박동을 돌려준다.
    async fn beat(&self, from: Uuid, beats: Vec<FtBeat>) -> Vec<FtBeat>;
}
