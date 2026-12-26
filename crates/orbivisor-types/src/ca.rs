//! 클러스터 CA 키를 잠근 자료(계획 171). 잠그고 푸는 코드는 `orbivisor-pki`에 있다.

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
