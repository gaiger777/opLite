//! 실행 기록 읽기 RPC(`ReadExecLog`, 계획 170-2): 리더가 새 nonce를 보내면 노드가 PCR 10의 quote를 먼저 만들고 커널의 측정 기록을 읽어
//! 함께 답한다. 판정의 근거인 RPM 헤더와 서명 키도 싣는다. 모두 리더가 다시 확인하는 자료라 Raft에 두지 않는다. 답하는 처리는
//! 데몬이 [`ExecLogSource`]로 넣는다(없으면 `unimplemented`).

use async_trait::async_trait;
use orbivisor_types::host_trust::NodeAttestation;
use serde::{Deserialize, Serialize};

/// 한 답에 싣는 기록의 상한(바이트)
pub const MAX_LOG_CHUNK: usize = 8 << 20;
/// 한 답에 싣는 헤더의 상한(바이트). 헤더 하나가 이보다 크면 그것만 싣는다.
pub const MAX_HEADER_CHUNK: usize = 16 << 20;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecLogRequest {
    /// 새 난수(hex). 있으면 quote와 서명 키도 싣는다. 남은 조각을 이어 받을 때는 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
    /// 기록을 받을 자리(앞에서 확인한 바이트 수)
    pub from: u64,
    /// 리더가 이미 확인한 헤더(sha256 hex)
    #[serde(default)]
    pub have: Vec<String>,
    /// 헤더를 이어 받을 자리(앞 답의 `next_header`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecLogReply {
    /// PCR 10만의 quote
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<NodeAttestation>,
    /// 커널의 바이너리 기록에서 `from`부터(base64)
    pub log: String,
    pub more_log: bool,
    /// 실행된 파일이 든 꾸러미의 RPM 헤더(base64)
    #[serde(default)]
    pub headers: Vec<String>,
    /// 헤더가 남았으면 마지막으로 실은 것의 이름
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_header: Option<String>,
    /// 노드에 있는 RPM 서명 키(ASCII)
    #[serde(default)]
    pub keys: Vec<String>,
}

/// 이 노드의 실행 기록을 읽는 처리
#[async_trait]
pub trait ExecLogSource: Send + Sync {
    /// 읽지 못하면 오류다(`failed_precondition`).
    async fn read(&self, req: ExecLogRequest) -> Result<ExecLogReply, String>;
}
