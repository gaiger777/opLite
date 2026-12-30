//! 클러스터 CA 키를 잠근 자료(계획 171). 잠그고 푸는 코드는 `orbivisor-pki`에 있다.

use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::resource::{Kind, Resource, ResourceSpec};

/// 복구 코드로 잠근 클러스터 CA 개인 키. 코드 없이는 풀 수 없으므로 복제한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct LockedCaKey {
    /// AES-256-GCM nonce(base64, 12바이트)
    pub nonce: String,
    /// 잠근 키 PEM과 태그(base64)
    pub sealed: String,
}

/// 노드들이 함께 쓰는 비밀(무작위 32바이트의 base64). 로그인 상태 쿠키·내려받기 링크 따위의 HMAC 키를 여기서 뽑는다.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SharedKey(String);

impl SharedKey {
    pub fn new(base64: impl Into<String>) -> Self {
        Self(base64.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SharedKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SharedKey(<redacted>)")
    }
}

/// 교체하기 전의 CA
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PastCa {
    pub cert_pem: String,
    /// 교체할 때 노드들이 쓰던 키의 지문. 옛 CA가 낸 인증서는 여기 있을 때만 믿는다(옛 키를 가진 사람이 날짜를 앞당긴
    /// 인증서를 새로 만들 수 있어 유효 기간만으로는 부족하다).
    pub node_certs: Vec<String>,
    /// 교체를 끝낸 때(unix 초)
    pub until: u64,
}

/// CA 교체의 단계(계획 171 §6). 모든 구성원이 마쳤다고 알려야 다음으로 간다. 끝내기는 단계가 아니라 새 CA를 `ca_cert_pem`으로
/// 옮기고 교체를 비우는 한 번의 바꿈이다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum CaStep {
    /// 새 CA를 함께 믿는다.
    Trust,
    /// 노드 인증서를 새 CA의 것으로 바꾼다. 바깥 API는 옛 인증서를 쓴다.
    Reissue,
    /// 옛 노드 인증서로 돌아간다.
    Abort,
}

/// 도는 CA 교체
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaRotation {
    pub step: CaStep,
    pub new_ca_pem: String,
    /// 옛 CA가 새 CA에 한 서명. 없으면 노드마다 root가 `orbivisord trust-ca`로 확인해야 믿는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    /// 새 CA의 잠근 키
    pub new_key: LockedCaKey,
    /// 시작한 때(unix 초)
    pub started_at: u64,
    /// 노드들이 옛 CA의 인증서와 쓰던 키의 지문. 끝나면 [`PastCa::node_certs`]가 된다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub node_keys: Vec<String>,
}

/// 노드가 지금 쓰는 CA(도는 데몬의 것 — 디스크에 바꿔 두고 아직 다시 시작하지 않은 것은 아니다)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeCa {
    /// 노드 사이 통신에서 믿는 CA들의 지문
    pub trusted: Vec<String>,
    /// 노드 키의 지문(감사 줄의 서명 키와 같다)
    pub key: String,
    /// 마친 교체 단계. 어느 교체의 것인지는 `next`가 말한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub done: Option<CaStep>,
    /// 그 교체의 새 CA 지문
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub next: Option<String>,
    /// 단계를 마치지 못하는 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub error: Option<String>,
}

/// 합류 토큰의 비밀로 감싼 노드 묶음(노드 키·API 키와 인증서, CA). 서버는 풀 수 없다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct WrappedBundle {
    /// AES-256-GCM nonce(base64, 12바이트)
    pub nonce: String,
    /// 감싼 묶음(JSON)과 태그(base64)
    pub sealed: String,
}

/// 미리 서명한 합류(계획 171 §4): 이 토큰으로는 여기 적힌 노드 하나만 합류한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct SignedJoin {
    pub bundle: WrappedBundle,
    /// 새 노드의 id(인증서의 CN). 새 노드가 아니라 토큰이 정한다.
    pub node: Uuid,
    pub name: String,
    /// 새 노드의 API 주소(`host:port`)
    pub address: String,
    /// 새 노드의 노드 간 링크(`host:port`, 앞이 우선). 하나 이상
    pub cluster_addresses: Vec<String>,
    #[serde(default)]
    pub witness: bool,
}

/// 서명받을 인증서의 쓰임
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum CertPurpose {
    /// 노드 사이 통신과 QEMU 마이그레이션(CN이 노드 id)
    Node,
    /// 바깥 API(HTTPS)
    Api,
    /// S3 게이트웨이(계획 195)
    S3,
}

impl CertPurpose {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Node => "node",
            Self::Api => "api",
            Self::S3 => "s3",
        }
    }
}

/// CA 키가 잠겨 스스로 서명하지 못하는 노드의 서명 요청. 노드가 지금 키로 서명하므로 다른 노드의 이름으로는 지어낼 수 없다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct SignRequest {
    pub node: Uuid,
    pub purpose: CertPurpose,
    /// 새 키의 CSR(PEM). 이름은 여기 말고 `names`에 있다.
    pub csr_pem: String,
    /// 인증서에 넣을 이름과 IP
    pub names: Vec<String>,
    /// 관리자에게 보여 줄 까닭(영어)
    pub reason: String,
    /// 지금 쓰는 노드 인증서(PEM)
    pub cert_pem: String,
    /// 그 인증서의 키로 한 서명(위 칸들)
    pub signature: String,
}

impl SignRequest {
    /// 서명하는 바이트
    pub fn signed_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(&(
            self.node,
            self.purpose,
            &self.csr_pem,
            &self.names,
            &self.reason,
        ))
        .expect("strings are always valid JSON")
    }
}

/// 기다리는 서명 요청. 리소스 이름은 `<노드 id>.<쓰임>`이라 노드·쓰임마다 하나다.
pub type CaRequest = Resource<CaRequestSpec, CaRequestStatus>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaRequestSpec {
    pub request: SignRequest,
    /// 처음 올린 때(unix 초)
    pub created_at: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaRequestStatus {
    /// 관리자가 서명한 인증서(PEM). 노드가 가져가면 요청을 지운다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cert_pem: Option<String>,
}

impl ResourceSpec for CaRequestSpec {
    const KIND: Kind = Kind::CaRequest;
    type Status = CaRequestStatus;
}
