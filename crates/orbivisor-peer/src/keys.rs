//! 디스크 암호화 KEK 나누기 RPC(`KekFetch`, 계획 103 §3): builtin 키 공급자의 KEK는 Raft에 두지 않고 노드 로컬 파일에 둔다.
//! KEK가 없는 노드(새 노드·회전 뒤)는 다른 멤버에게 받는다 — 노드 사이 mTLS와 멤버 확인을 지난 상대에게만 준다. 답하는
//! 처리는 opld가 [`KekSource`]로 넣는다(없으면 `unimplemented` — 옛 노드와 같다).

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// KEK 하나를 달라는 요청
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KekFetchRequest {
    pub kek_id: String,
}

/// KEK(32바이트). `Debug`는 값을 보이지 않는다.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KekFetchReply {
    pub key: Vec<u8>,
}

impl std::fmt::Debug for KekFetchReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KekFetchReply(<redacted>)")
    }
}

/// 이 노드가 가진 KEK를 찾는 처리
#[async_trait]
pub trait KekSource: Send + Sync {
    /// `kek_id`의 KEK(32바이트). 없으면 None(`not_found`).
    async fn kek(&self, kek_id: &str) -> Option<[u8; 32]>;
}
