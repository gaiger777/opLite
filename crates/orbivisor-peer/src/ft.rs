//! 무중단 이중화(계획 177)의 심장 박동. FT VM의 두 노드가 0.2초마다 주고받아 상대를 잃었는지 안다. VM마다가 아니라 상대 노드마다 한 번에
//! 묶어 보낸다.

use async_trait::async_trait;
use orbivisor_driver::qemu::ft::{FtLinks, FtProgress};
use orbivisor_types::ft::FtReason;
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

/// 부르는 노드가 주인 `vm`의 한 회차. 볼륨과 노드는 요청이 아니라 기록에서 읽는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FtRound {
    pub vm: Uuid,
    pub epoch: u64,
}

pub type FtPrepared = Result<FtLinks, FtReason>;
pub type FtProgressReply = Result<FtProgress, String>;

/// FT VM의 다른 쪽 노드가 부르는 일. `from`은 인증서로 확인한 노드다.
#[async_trait]
pub trait FtSource: Send + Sync {
    /// `from`의 박동을 듣고, 함께 돌리는 VM에 대한 이 노드의 박동을 돌려준다.
    async fn beat(&self, from: Uuid, beats: Vec<FtBeat>) -> Vec<FtBeat>;
    /// 이 노드에 보조를 띄우고 그것이 듣는 포트를 돌려준다.
    async fn prepare(&self, from: Uuid, round: FtRound) -> FtPrepared;
    /// 이 노드의 보조가 나아간 만큼
    async fn progress(&self, from: Uuid, round: FtRound) -> FtProgressReply;
}
