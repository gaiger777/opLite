//! 서로 고정하는 OVN 인증서의 보증(계획 173): 노드가 스스로 서명한 OVN 인증서에 노드 신원 키로 서명해 올린다. 확인은
//! `orbivisor-pki`의 `ovn_pin::check_pin`이 한다.

use serde::{Deserialize, Serialize};

/// 노드가 올리는 OVN 인증서 하나(`NodeStatus.ovn_pins`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OvnPin {
    /// 스스로 서명한 OVN 인증서
    pub cert_pem: String,
    /// 보증한 노드 인증서(클러스터 CA가 냈다)
    pub node_cert_pem: String,
    /// 노드 키로 한 서명: 클러스터 id, 노드 id, OVN 인증서
    pub sig: String,
}
