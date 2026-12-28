//! 노드 간 암호화(계획 182)의 공개 키를 알리는 RPC(`AnnounceWireKey`). 구성원은 복제 상태를 무엇이든 쓸 수 있으므로 키는 거기에
//! 두지 않는다. 링크 주소도 복제 상태라 부른 쪽은 답한 것이 정말 그 노드인지 확신할 수 없다. 그래서 답에는 키를 싣지 않고, 받는
//! 쪽이 부른 노드의 인증서로 확인한 키만 믿는다.

use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 부른 노드의 WireGuard 공개 키와 터널 주소
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireKey {
    pub public_key: String,
    pub underlay: IpAddr,
    /// 부른 노드가 받는 노드의 키를 모르거나 연결되지 않는다. 받는 노드가 자기 키를 다시 알린다.
    #[serde(default)]
    pub need: bool,
}

/// 알려 온 키를 받아 두는 처리
pub trait WireKeys: Send + Sync {
    /// 노드 `node`(상대 인증서로 확인한 id)의 키를 받는다.
    fn announced(&self, node: Uuid, key: WireKey) -> Result<(), String>;
}
