//! 인증서 서명 요청의 노드 사이 RPC(`SyncCerts` — 계획 171 §5): CA 키가 잠긴 클러스터에서 노드가 바라는 인증서를 알리고 서명된 것을
//! 받아 간다. 늘 바라는 노드가 건다 — 주소가 바뀐 노드에는 옛 인증서의 이름 때문에 다른 노드가 걸지 못한다.

use async_trait::async_trait;
use orbivisor_types::ca::{CertPurpose, SignRequest};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 부른 노드가 지금 바라는 인증서 전부(쓰임마다 하나까지). 여기 없는 쓰임의 옛 요청은 지운다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertSyncRequest {
    pub wants: Vec<SignRequest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssuedCert {
    pub purpose: CertPurpose,
    pub cert_pem: String,
}

/// 서명을 마친 것
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertSyncReply {
    pub certs: Vec<IssuedCert>,
}

/// 요청을 클러스터 저장소에 두는 처리
#[async_trait]
pub trait CertDesk: Send + Sync {
    /// 노드 `node`(상대 인증서로 확인한 id)의 요청을 `wants`에 맞추고 서명된 인증서를 돌려준다.
    async fn sync(&self, node: Uuid, wants: Vec<SignRequest>) -> Result<Vec<IssuedCert>, String>;
}
