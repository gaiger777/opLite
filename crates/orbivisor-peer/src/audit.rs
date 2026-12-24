//! 감사 로그 읽기의 노드 사이 RPC: 한 노드의 API가 다른 노드의 감사 로그를 읽고(`ReadAudit`) 해시 사슬을 확인한다
//! (`VerifyAudit`, 계획 127-1). 읽는 쪽 처리는 opld가 [`AuditSource`]로 넣는다.

use async_trait::async_trait;
use orbivisor_types::audit::{AuditEntry, AuditQuery};
use orbivisor_types::audit_chain::{AuditAnchor, ChainReport};
use serde::{Deserialize, Serialize};

/// 읽은 항목(새 것부터, 최대 `limit + 1`개)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditReply {
    pub entries: Vec<AuditEntry>,
}

/// 해시 사슬 확인 요청(계획 127-1)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditVerifyRequest {
    /// 견줄 닻(부르는 쪽이 Raft의 그 노드 상태 `audit`에서 읽는다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<AuditAnchor>,
    /// 부르는 쪽이 서명 문제의 종류(계획 151-1)를 안다. 옛 노드는 싣지 않으므로 그때는 서명을 보지 않는다.
    #[serde(default)]
    pub signatures: bool,
}

/// 해시 사슬 확인의 결과(부르는 쪽)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuditVerifyOutcome {
    Report(ChainReport),
    /// 그 노드가 감사 로그를 껐다.
    Disabled,
    /// 그 노드가 확인을 모른다(옛 노드, 감사 로그가 없는 노드).
    Unsupported,
}

/// 이 노드의 감사 로그를 읽는 처리
#[async_trait]
pub trait AuditSource: Send + Sync {
    /// 조건에 맞는 항목을 새 것부터 `limit + 1`개까지 돌려준다.
    async fn read(&self, query: AuditQuery) -> Result<Vec<AuditEntry>, String>;

    /// 해시 사슬을 확인한다(계획 127-1). 확인을 모르는 소스는 `unimplemented`로 거부한다.
    async fn verify(
        &self,
        _anchor: Option<AuditAnchor>,
        _signatures: bool,
    ) -> Option<Result<ChainReport, String>> {
        None
    }

    /// 감사 로그가 꺼져 있으면 거짓이다. 읽기 요청은 `failed_precondition`으로 거부한다.
    fn enabled(&self) -> bool {
        true
    }
}
