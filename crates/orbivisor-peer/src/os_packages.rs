//! 노드와 그 노드에서 도는 게스트에 설치된 OS 패키지 이름의 RPC(계획 199, `OsPackages`): 폐쇄망의 패치 파일에 무엇을 담을지 정할 때 다른 노드에 묻는다. 목록은 크고 늘
//! 바뀌므로 Raft에 두지 않는다. 답하는 처리는 orbivisor-api가 넣는다(없으면 `unimplemented`).

use async_trait::async_trait;
use orbivisor_types::os_patch::OsPatchReport;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsPackagesRequest {
    /// OS 이름표(`rocky-10-x86_64`)
    pub os: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsPackagesReply {
    /// 노드 자신의 것. OS가 다르면 비어 있다.
    pub names: Vec<String>,
    /// 게스트들의 것. 게스트가 준 것이라 노드의 것과 섞지 않는다.
    pub guest_names: Vec<String>,
    /// 이름이 든 게스트의 수
    pub guests: u32,
}

/// 노드의 보안 공지 목록(값 없음)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsPatchesRequest {}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsPatchesReply {
    /// 지난 확인에서 본 것(CVE마다의 설명까지). 켜고 아직 확인하지 않았으면 None
    pub report: Option<OsPatchReport>,
}

/// 이 노드와 게스트들 가운데 OS가 `os`인 것에 설치된 패키지의 이름
#[async_trait]
pub trait OsPackagesSource: Send + Sync {
    async fn names(&self, os: &str) -> Result<OsPackagesReply, String>;

    /// 노드 자신의 보안 공지. 상태에는 CVE의 설명이 없다.
    async fn patches(&self) -> Option<OsPatchReport> {
        None
    }
}
