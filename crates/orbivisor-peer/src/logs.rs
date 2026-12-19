//! 노드 로그 읽기의 노드 사이 RPC(계획 138-1): 한 노드의 API가 다른 노드의 journald를 정해 둔 출처로만 읽는다(`ReadLogs`)·출처
//! 목록을 묻는다(`LogSources`). 답하는 처리는 opld가 [`NodeLogsSource`]로 넣는다(Linux만 — 없으면 `unimplemented`).

use async_trait::async_trait;
use orbivisor_driver::journal::Journal;
use orbivisor_types::logs::{LogsError, NodeLogQuery, NodeLogSourceInfo, NodeLogs};
use serde::{Deserialize, Serialize};

/// 출처 목록 읽기(값 없음)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogSourcesRequest {}

/// 그 노드의 출처마다 유닛이 있는지
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogSourcesReply {
    pub sources: Vec<NodeLogSourceInfo>,
}

/// 이 노드의 로그를 읽는 처리
#[async_trait]
pub trait NodeLogsSource: Send + Sync {
    async fn sources(&self) -> Result<Vec<NodeLogSourceInfo>, LogsError>;
    async fn read(&self, query: NodeLogQuery) -> Result<NodeLogs, LogsError>;
}

#[async_trait]
impl NodeLogsSource for Journal {
    async fn sources(&self) -> Result<Vec<NodeLogSourceInfo>, LogsError> {
        Journal::sources(self).await
    }

    async fn read(&self, query: NodeLogQuery) -> Result<NodeLogs, LogsError> {
        Journal::read(self, &query).await
    }
}

/// 처리의 오류를 gRPC 상태로(받는 쪽이 [`from_status`]로 되돌린다)
pub(crate) fn to_status(e: LogsError) -> tonic::Status {
    match e {
        LogsError::Unavailable(m) => tonic::Status::failed_precondition(m),
        LogsError::Invalid(m) => tonic::Status::invalid_argument(m),
        LogsError::Failed(m) | LogsError::Unreachable(m) => tonic::Status::internal(m),
    }
}

/// 받은 gRPC 상태를 오류로: 소스가 없는 노드(`unimplemented`)·journald가 없는 노드는 Unavailable
pub(crate) fn from_status(s: tonic::Status) -> LogsError {
    match s.code() {
        tonic::Code::Unimplemented | tonic::Code::FailedPrecondition => {
            LogsError::Unavailable(s.message().to_string())
        }
        tonic::Code::InvalidArgument => LogsError::Invalid(s.message().to_string()),
        tonic::Code::Internal => LogsError::Failed(s.message().to_string()),
        _ => LogsError::Unreachable(s.message().to_string()),
    }
}
