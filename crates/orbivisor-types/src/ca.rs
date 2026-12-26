//! 클러스터 CA 키를 잠근 자료(계획 171). 잠그고 푸는 코드는 `orbivisor-pki`에 있다.

use std::fmt;

use serde::{Deserialize, Serialize};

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
    /// 교체할 때 노드들이 쓰던 인증서의 지문. 옛 CA가 낸 인증서는 여기 있을 때만 믿는다(옛 키를 가진 사람이 날짜를 앞당긴
    /// 인증서를 새로 만들 수 있어 유효 기간만으로는 부족하다).
    pub node_certs: Vec<String>,
    /// 교체를 끝낸 때(unix 초)
    pub until: u64,
}
