//! 노드가 VM의 디스크 쓰기를 보고 배운 것의 RPC(`ReadWriteWatch`, 계획 203): VM을 받은 노드가 앞 노드에서 평소를 이어받고, API가
//! 화면에 보일 상태를 모은다. 1분마다 바뀌어 Raft에 두지 않는다.

use orbivisor_types::ransomware::writes::WatchRecord;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteWatchRequest {
    /// 물을 VM. 비면 그 노드가 아는 모두다.
    pub vms: Vec<Uuid>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteWatchReply {
    pub records: Vec<WatchRecord>,
}

/// 이 노드가 배운 것을 읽는 처리(메모리에서 바로 답한다)
pub trait WriteWatchSource: Send + Sync {
    fn read(&self, request: &WriteWatchRequest) -> WriteWatchReply;
}
