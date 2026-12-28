//! 올린 TLS 인증서(종류 `tls-certificate`, 계획 178-3 설계 §8.1): 회사 CA나 폐쇄망의 인증서를 부하 분산기의 TLS 리스너에 붙인다.
//! 부하 분산기처럼 네트워크 폴더에 산다. 개인 키는 잠그는 칸(계획 172)이고 보기·watch·감사·이력에서 뺀다.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::resource::{Kind, Resource, ResourceSpec};
use crate::vmware::Secret;

pub type TlsCertificate = Resource<TlsCertificateSpec, TlsCertificateStatus>;

/// 사슬의 길이 상한
pub const MAX_CHAIN: usize = 64 << 10;
/// 개인 키의 길이 상한
pub const MAX_KEY: usize = 16 << 10;
/// 클러스터 전체의 개수 상한
pub const MAX_TLS_CERTIFICATES: usize = 1_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct TlsCertificateSpec {
    /// 네트워크 폴더(없으면 루트)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub folder: Option<Uuid>,
    /// 인증서 사슬(PEM): 서버 인증서가 먼저, 중간 인증서가 뒤
    pub chain_pem: String,
    /// 암호를 걸지 않은 개인 키(PEM). 보기·watch·감사·이력에서 뺀다.
    #[serde(default, skip_serializing_if = "Secret::is_empty")]
    #[cfg_attr(feature = "openapi", schema(value_type = String, write_only))]
    pub key_pem: Secret,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct TlsCertificateStatus {}

impl ResourceSpec for TlsCertificateSpec {
    const KIND: Kind = Kind::TlsCertificate;
    type Status = TlsCertificateStatus;
}

/// 스펙 JSON에서 개인 키를 뺀다. API 보기·watch 이벤트가 쓴다.
pub fn redact_json(spec: &mut serde_json::Value) {
    if let Some(s) = spec.as_object_mut() {
        s.remove("key_pem");
    }
}
