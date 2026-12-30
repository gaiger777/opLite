//! 노드에 설치된 OS 패키지 이름의 RPC(계획 199, `OsPackages`): 폐쇄망의 패치 파일에 무엇을 담을지 정할 때 다른 노드에 묻는다. 목록은 크고 늘
//! 바뀌므로 Raft에 두지 않는다. 답하는 처리는 orbivisor-api가 넣는다(없으면 `unimplemented`).

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsPackagesRequest {}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsPackagesReply {
    pub names: Vec<String>,
}

/// 이 노드에 설치된 패키지의 이름
#[async_trait]
pub trait OsPackagesSource: Send + Sync {
    async fn names(&self) -> Result<Vec<String>, String>;
}
