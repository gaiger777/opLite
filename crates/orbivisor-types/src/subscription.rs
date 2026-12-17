//! 라이선스(구독) 키. 오프라인으로 검증하는 서명된 문자열 `opl2.<payload>.<signature>`(옛 판 `opl1`)이다: payload는
//! JSON의 base64url(패딩 없음), signature는 `<접두사>.<payload>` 바이트에 대한 Ed25519 서명의 base64url.
//! 키 하나는 권리 하나(기준 × 형태 × 수량)다. 여러 키를 합한 상태는 [`crate::license`]가 계산한다.

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::rand::SystemRandom;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// 옛 키 문자열의 접두사(형식 판 1)
const PREFIX: &str = "opl1";
/// 키 문자열의 접두사(형식 판 2, 계획 119)
const PREFIX_V2: &str = "opl2";
/// 한 키가 대체할 수 있는 옛 키 수의 상한
pub const MAX_REPLACES: usize = 64;

/// 만료 시각의 상한(9999-12-31T23:59:59Z)
pub const MAX_EXPIRES_AT: u64 = 253_402_300_799;

/// 저장소의 개발 공개 키. 비밀 키는 시험 견본(`tests/fixtures/dev-license.key`)으로 공개되어 있다.
const DEV_KEY: &str = include_str!("../keys/dev-license.pub");

/// 구독 수준
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Standard,
    Premium,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Standard => "standard",
            Level::Premium => "premium",
        }
    }
}

/// 권리를 세는 기준
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = LicenseMetric))]
#[serde(rename_all = "lowercase")]
pub enum Metric {
    /// 위트니스가 아닌 노드 수
    Node,
    /// 위트니스가 아닌 노드의 물리 코어 수 합(소켓당 최소 16)
    Core,
}

impl Metric {
    pub fn as_str(self) -> &'static str {
        match self {
            Metric::Node => "node",
            Metric::Core => "core",
        }
    }
}

/// 키의 형태
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = LicenseTerm))]
#[serde(rename_all = "lowercase")]
pub enum Term {
    /// 시작·끝 날짜가 있다. 끝까지 기능·지원·업데이트.
    Subscription,
    /// 사용 기한이 없다. `support_until`까지 지원·업데이트.
    Perpetual,
}

impl Term {
    pub fn as_str(self) -> &'static str {
        match self {
            Term::Subscription => "subscription",
            Term::Perpetual => "perpetual",
        }
    }
}

/// 옛 판(`opl1`) 키에 서명해 담는 내용. 모르는 필드는 무시한다(나중 판이 더할 수 있게).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LicensePayload {
    /// 키 id(1~64자, 영문자·숫자·`.`·`_`·`-`, 영문자나 숫자로 시작)
    pub id: String,
    /// 고객 이름(1~200자)
    pub customer: String,
    pub level: Level,
    /// 위트니스가 아닌 노드 수 한도(1 이상)
    pub nodes: u32,
    /// 발급 시각(유닉스 초)
    pub issued_at: u64,
    /// 만료 시각(유닉스 초). 발급 시각보다 뒤다.
    pub expires_at: u64,
}

/// 키 id가 안전한 모양인지: 1~64자, 영문자·숫자·`.`·`_`·`-`, 영문자나 숫자로 시작.
/// id는 인증 파일·명령 출력에 그대로 들어가므로 안전한 문자만 받는다.
pub fn valid_id(id: &str) -> bool {
    let id = id.as_bytes();
    id.first().is_some_and(u8::is_ascii_alphanumeric)
        && id.len() <= 64
        && id
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn check_id_and_customer(id: &str, customer: &str) -> Result<(), KeyError> {
    if !valid_id(id) {
        return Err(KeyError::Format(
            "id must be 1-64 letters, digits, '.', '_' or '-' and start with a letter or digit"
                .into(),
        ));
    }
    let len = customer.chars().count();
    if !(1..=200).contains(&len) {
        return Err(KeyError::Format("customer must be 1-200 characters".into()));
    }
    Ok(())
}

/// 클러스터 ID의 정규 모양: 클러스터 CA 인증서 SHA-256의 16진수 소문자 64자. `sha256:`을 붙인 모양(`cluster status`의
/// `ca_fingerprint`)과 대문자도 받는다. 모양이 틀리면 None.
pub fn normalize_cluster_id(text: &str) -> Option<String> {
    let text = text.trim();
    let hex = text.strip_prefix("sha256:").unwrap_or(text);
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| hex.to_ascii_lowercase())
}

impl LicensePayload {
    fn validate(&self) -> Result<(), KeyError> {
        check_id_and_customer(&self.id, &self.customer)?;
        if self.nodes == 0 {
            return Err(KeyError::Format("nodes must be at least 1".into()));
        }
        if self.expires_at > MAX_EXPIRES_AT {
            return Err(KeyError::Format(
                "expires_at must not be after 9999-12-31T23:59:59Z".into(),
            ));
        }
        if self.expires_at <= self.issued_at {
            return Err(KeyError::Format(
                "expires_at must be after issued_at".into(),
            ));
        }
        Ok(())
    }
}

/// `opl2` 키에 서명해 담는 내용(계획 119). 시각은 유닉스 초. 모르는 필드는 무시한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LicensePayloadV2 {
    pub id: String,
    pub customer: String,
    pub level: Level,
    pub metric: Metric,
    /// 노드 수나 코어 수(1 이상)
    pub quantity: u32,
    pub term: Term,
    pub issued_at: u64,
    /// 권리가 시작하는 때. 없으면 `issued_at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts_at: Option<u64>,
    /// 구독형의 끝(그때부터 권리 없음). 영구형은 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    /// 영구형의 유지보수 끝(그때까지 만든 빌드로 업데이트). 구독형은 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub support_until: Option<u64>,
    /// 이 클러스터에서만 유효([`normalize_cluster_id`]). 없으면 어느 클러스터든.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cluster_id: Option<String>,
    /// 이 키가 시작하는 날 내리는 옛 키의 id
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replaces: Vec<String>,
}

impl LicensePayloadV2 {
    fn validate(&self) -> Result<License, KeyError> {
        check_id_and_customer(&self.id, &self.customer)?;
        if self.quantity == 0 {
            return Err(KeyError::Format("quantity must be at least 1".into()));
        }
        let starts_at = self.starts_at.unwrap_or(self.issued_at);
        let capped = |at: u64, name: &str| {
            if at > MAX_EXPIRES_AT {
                Err(KeyError::Format(format!(
                    "{name} must not be after 9999-12-31T23:59:59Z"
                )))
            } else {
                Ok(())
            }
        };
        capped(starts_at, "starts_at")?;
        match self.term {
            Term::Subscription => {
                let Some(expires_at) = self.expires_at else {
                    return Err(KeyError::Format(
                        "a subscription key needs expires_at".into(),
                    ));
                };
                capped(expires_at, "expires_at")?;
                if expires_at <= starts_at {
                    return Err(KeyError::Format(
                        "expires_at must be after starts_at".into(),
                    ));
                }
                if self.support_until.is_some() {
                    return Err(KeyError::Format(
                        "support_until is only for perpetual keys".into(),
                    ));
                }
            }
            Term::Perpetual => {
                if self.expires_at.is_some() {
                    return Err(KeyError::Format("a perpetual key has no expires_at".into()));
                }
                let Some(support) = self.support_until else {
                    return Err(KeyError::Format(
                        "a perpetual key needs support_until".into(),
                    ));
                };
                capped(support, "support_until")?;
                if support <= starts_at {
                    return Err(KeyError::Format(
                        "support_until must be after starts_at".into(),
                    ));
                }
            }
        }
        let cluster_id = match &self.cluster_id {
            None => None,
            Some(c) => Some(normalize_cluster_id(c).ok_or_else(|| {
                KeyError::Format("cluster_id must be the 64 hex digits of a cluster ID".into())
            })?),
        };
        if self.replaces.len() > MAX_REPLACES {
            return Err(KeyError::Format(format!(
                "replaces may list at most {MAX_REPLACES} keys"
            )));
        }
        for (i, old) in self.replaces.iter().enumerate() {
            if !valid_id(old) {
                return Err(KeyError::Format(format!(
                    "replaces has an invalid key id {old:?}"
                )));
            }
            if *old == self.id || self.replaces[..i].contains(old) {
                return Err(KeyError::Format(format!(
                    "replaces must not repeat a key id or name the key itself ({old})"
                )));
            }
        }
        Ok(License {
            id: self.id.clone(),
            customer: self.customer.clone(),
            level: self.level,
            metric: self.metric,
            quantity: self.quantity,
            term: self.term,
            issued_at: self.issued_at,
            starts_at,
            expires_at: self.expires_at,
            support_until: self.support_until,
            cluster_id,
            replaces: self.replaces.clone(),
            format: 2,
            development: false,
        })
    }
}

/// 서명이 맞는 키의 내용(두 판 공통). `opl1`은 `metric=node, term=subscription, starts_at=issued_at`이다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct License {
    pub id: String,
    pub customer: String,
    pub level: Level,
    pub metric: Metric,
    pub quantity: u32,
    pub term: Term,
    pub issued_at: u64,
    pub starts_at: u64,
    /// 구독형의 끝. 영구형은 None.
    pub expires_at: Option<u64>,
    /// 영구형의 유지보수 끝. 구독형은 None.
    pub support_until: Option<u64>,
    /// 묶인 클러스터 ID(정규 모양)
    pub cluster_id: Option<String>,
    pub replaces: Vec<String>,
    /// 키 형식 판(1·2)
    pub format: u8,
    /// 저장소의 개발 키로 검증됨
    pub development: bool,
}

impl License {
    /// 노드 기준 키의 노드 수 한도(옛 `opl1`의 `nodes`). 코어 기준이면 None.
    pub fn nodes(&self) -> Option<u32> {
        (self.metric == Metric::Node).then_some(self.quantity)
    }
}

#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum KeyError {
    #[error("malformed subscription key: {0}")]
    Format(String),
    #[error("the subscription key signature does not match this build")]
    Signature,
    #[error("the subscription key expired on {}", date(*.0))]
    Expired(u64),
}

/// 검증에 쓰는 Ed25519 공개 키
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey {
    pub bytes: [u8; 32],
    /// 저장소의 개발 키
    pub development: bool,
}

impl PublicKey {
    /// base64(표준) 32바이트 공개 키
    pub fn from_base64(text: &str, development: bool) -> Option<PublicKey> {
        let bytes = STANDARD.decode(text.trim()).ok()?.try_into().ok()?;
        Some(PublicKey { bytes, development })
    }
}

/// 이 빌드가 믿는 공개 키. 빌드 값 `ORBIVISOR_LICENSE_KEYS`(base64 표준 공개 키를 쉼표로, 없으면 옛 이름
/// `OPL_LICENSE_KEYS` — 옛 이름으로 빌드하는 릴리스 파이프라인)가 있으면 그것만,
/// 없거나 공백뿐이면 저장소의 개발 키 하나다. 그 밖에 풀리는 키가 없으면(`","` 같은 값) 빈 목록이다.
pub fn license_keys() -> Vec<PublicKey> {
    keys_from(BUILD_LICENSE_KEYS)
}

/// 빌드 값 `ORBIVISOR_LICENSE_KEYS`, 없으면 `OPL_LICENSE_KEYS`
const BUILD_LICENSE_KEYS: Option<&str> = match option_env!("ORBIVISOR_LICENSE_KEYS") {
    Some(v) => Some(v),
    None => option_env!("OPL_LICENSE_KEYS"),
};

/// [`license_keys`]의 본체. 풀리지 않는 항목은 건너뛴다(그 키로 서명한 키는 invalid가 된다).
/// 목록에 든 개발 공개 키도 개발 키로 표시한다.
fn keys_from(list: Option<&str>) -> Vec<PublicKey> {
    let dev = PublicKey::from_base64(DEV_KEY, true);
    match list {
        Some(list) if !list.trim().is_empty() => list
            .split(',')
            .filter(|k| !k.trim().is_empty())
            .filter_map(|k| PublicKey::from_base64(k, false))
            .map(|mut k| {
                k.development = dev.as_ref().is_some_and(|d| d.bytes == k.bytes);
                k
            })
            .collect(),
        _ => dev.into_iter().collect(),
    }
}

/// 서명만 확인하고 내용을 푼다(만료는 보지 않는다). 공개 키 중 하나라도 맞으면 된다.
pub fn verify(key: &str, keys: &[PublicKey]) -> Result<License, KeyError> {
    let key = key.trim();
    let parts: Vec<&str> = key.split('.').collect();
    let [prefix, payload, sig] = parts[..] else {
        return Err(KeyError::Format(
            "expected opl2.<payload>.<signature>".into(),
        ));
    };
    if prefix != PREFIX && prefix != PREFIX_V2 {
        return Err(KeyError::Format(format!("unknown prefix {prefix:?}")));
    }
    let json = URL_SAFE_NO_PAD
        .decode(payload)
        .map_err(|_| KeyError::Format("payload is not base64url".into()))?;
    let sig = URL_SAFE_NO_PAD
        .decode(sig)
        .map_err(|_| KeyError::Format("signature is not base64url".into()))?;
    let signed = &key[..prefix.len() + 1 + payload.len()];
    let signer = keys
        .iter()
        .find(|k| {
            UnparsedPublicKey::new(&ED25519, &k.bytes)
                .verify(signed.as_bytes(), &sig)
                .is_ok()
        })
        .ok_or(KeyError::Signature)?;
    let bad_json =
        |e: serde_json::Error| KeyError::Format(format!("payload is not valid JSON: {e}"));
    let mut license = if prefix == PREFIX {
        let p: LicensePayload = serde_json::from_slice(&json).map_err(bad_json)?;
        p.validate()?;
        License {
            id: p.id,
            customer: p.customer,
            level: p.level,
            metric: Metric::Node,
            quantity: p.nodes,
            term: Term::Subscription,
            issued_at: p.issued_at,
            starts_at: p.issued_at,
            expires_at: Some(p.expires_at),
            support_until: None,
            cluster_id: None,
            replaces: Vec::new(),
            format: 1,
            development: false,
        }
    } else {
        let p: LicensePayloadV2 = serde_json::from_slice(&json).map_err(bad_json)?;
        p.validate()?
    };
    license.development = signer.development;
    Ok(license)
}

/// 키를 풀고 만료(구독형의 `now >= expires_at`)까지 확인한다. 새로 넣는 키에 쓴다. 영구형은 만료되지 않는다.
pub fn parse(key: &str, keys: &[PublicKey], now: u64) -> Result<License, KeyError> {
    let license = verify(key, keys)?;
    if let Some(expires_at) = license.expires_at
        && now >= expires_at
    {
        return Err(KeyError::Expired(expires_at));
    }
    Ok(license)
}

/// PKCS#8(v2) Ed25519 비밀 키로 옛 판(`opl1`) 키 문자열을 만든다. 내용 검사는 [`verify`]와 같다.
pub fn sign(pkcs8: &[u8], license: &LicensePayload) -> Result<String, KeyError> {
    license.validate()?;
    let json = serde_json::to_vec(license).map_err(|e| KeyError::Format(e.to_string()))?;
    sign_bytes(pkcs8, PREFIX, &json)
}

/// PKCS#8(v2) Ed25519 비밀 키로 `opl2` 키 문자열을 만든다. 내용 검사는 [`verify`]와 같다.
pub fn sign_v2(pkcs8: &[u8], license: &LicensePayloadV2) -> Result<String, KeyError> {
    license.validate()?;
    let json = serde_json::to_vec(license).map_err(|e| KeyError::Format(e.to_string()))?;
    sign_bytes(pkcs8, PREFIX_V2, &json)
}

fn sign_bytes(pkcs8: &[u8], prefix: &str, json: &[u8]) -> Result<String, KeyError> {
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8)
        .map_err(|_| KeyError::Format("not a PKCS#8 Ed25519 private key".into()))?;
    let signed = format!("{prefix}.{}", URL_SAFE_NO_PAD.encode(json));
    let sig = pair.sign(signed.as_bytes());
    Ok(format!("{signed}.{}", URL_SAFE_NO_PAD.encode(sig.as_ref())))
}

/// 새로 만든 키 쌍(둘 다 base64 표준 한 줄)
pub struct GeneratedKey {
    /// PKCS#8(v2) 비밀 키
    pub private_key: String,
    /// 32바이트 공개 키(`ORBIVISOR_LICENSE_KEYS`의 항목)
    pub public_key: String,
}

/// 발급용 Ed25519 키 쌍을 만든다.
pub fn generate_key() -> Result<GeneratedKey, KeyError> {
    let doc = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
        .map_err(|_| KeyError::Format("generate a key pair".into()))?;
    let pair = Ed25519KeyPair::from_pkcs8(doc.as_ref())
        .map_err(|_| KeyError::Format("generate a key pair".into()))?;
    Ok(GeneratedKey {
        private_key: STANDARD.encode(doc.as_ref()),
        public_key: STANDARD.encode(pair.public_key().as_ref()),
    })
}

/// PKCS#8(v2) Ed25519 비밀 키의 공개 키(base64 표준, `ORBIVISOR_LICENSE_KEYS`의 항목)
pub fn public_key(pkcs8: &[u8]) -> Result<String, KeyError> {
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8)
        .map_err(|_| KeyError::Format("not a PKCS#8 Ed25519 private key".into()))?;
    Ok(STANDARD.encode(pair.public_key().as_ref()))
}

/// 비밀 키 파일(base64 표준 한 줄)의 PKCS#8 바이트
pub fn decode_private_key(text: &str) -> Result<Vec<u8>, KeyError> {
    STANDARD
        .decode(text.trim())
        .map_err(|_| KeyError::Format("the private key file is not base64".into()))
}

/// 구독 상태
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SubscriptionState {
    /// 키가 없다.
    None,
    Active,
    Expired,
    /// 저장된 키가 이 빌드의 공개 키로 검증되지 않는다.
    Invalid,
    /// 위트니스가 아닌 노드가 한도보다 많다.
    OverLimit,
}

/// 읽을 때 계산한 구독 상태. 키 문자열은 담지 않는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SubscriptionInfo {
    pub state: SubscriptionState,
    // 아래 Option들은 없으면 빼고 쓰므로 API 문서에서도 null·기본값이 아니라 선택 필드다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub customer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub level: Option<Level>,
    /// 노드 수 한도
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub nodes: Option<u32>,
    /// 위트니스가 아닌 노드 수
    pub used_nodes: u32,
    /// 만료 시각(유닉스 초)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub expires_at: Option<u64>,
    /// 개발 키로 검증됨
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub development: Option<bool>,
}

/// 유닉스 초의 UTC 날짜(RFC 3339 full-date, `YYYY-MM-DD`)
pub fn date(at: u64) -> String {
    let t = time::OffsetDateTime::from_unix_timestamp(at.min(i64::MAX as u64) as i64)
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    format!("{:04}-{:02}-{:02}", t.year(), u8::from(t.month()), t.day())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 저장소 개발 키의 비밀 키 견본
    const DEV_PRIVATE: &str = include_str!("../tests/fixtures/dev-license.key");
    const DAY: u64 = 86_400;
    const NOW: u64 = 1_800_000_000;

    fn dev_keys() -> Vec<PublicKey> {
        keys_from(None)
    }

    fn payload() -> LicensePayload {
        LicensePayload {
            id: "lic-0001".into(),
            customer: "Example Corp".into(),
            level: Level::Premium,
            nodes: 3,
            issued_at: NOW - DAY,
            expires_at: NOW + 30 * DAY,
        }
    }

    fn dev_sign(p: &LicensePayload) -> String {
        sign(&decode_private_key(DEV_PRIVATE).unwrap(), p).unwrap()
    }

    fn dev_sign_json(json: &str) -> String {
        sign_bytes(
            &decode_private_key(DEV_PRIVATE).unwrap(),
            PREFIX,
            json.as_bytes(),
        )
        .unwrap()
    }

    fn dev_sign_json_v2(json: &str) -> String {
        sign_bytes(
            &decode_private_key(DEV_PRIVATE).unwrap(),
            PREFIX_V2,
            json.as_bytes(),
        )
        .unwrap()
    }

    fn payload_v2() -> LicensePayloadV2 {
        LicensePayloadV2 {
            id: "acme-2027-a".into(),
            customer: "Acme".into(),
            level: Level::Standard,
            metric: Metric::Core,
            quantity: 64,
            term: Term::Subscription,
            issued_at: NOW - DAY,
            starts_at: Some(NOW),
            expires_at: Some(NOW + 365 * DAY),
            support_until: None,
            cluster_id: Some(format!("sha256:{}", "AB".repeat(32))),
            replaces: vec!["acme-2026-a".into()],
        }
    }

    fn dev_sign_v2(p: &LicensePayloadV2) -> String {
        sign_v2(&decode_private_key(DEV_PRIVATE).unwrap(), p).unwrap()
    }

    #[test]
    fn opl2_keys_round_trip() {
        let key = dev_sign_v2(&payload_v2());
        assert!(key.starts_with("opl2."));
        let license = parse(&key, &dev_keys(), NOW).unwrap();
        assert_eq!(
            license,
            License {
                id: "acme-2027-a".into(),
                customer: "Acme".into(),
                level: Level::Standard,
                metric: Metric::Core,
                quantity: 64,
                term: Term::Subscription,
                issued_at: NOW - DAY,
                starts_at: NOW,
                expires_at: Some(NOW + 365 * DAY),
                support_until: None,
                // 정규 모양(소문자, 접두사 없음)으로 읽는다.
                cluster_id: Some("ab".repeat(32)),
                replaces: vec!["acme-2026-a".into()],
                format: 2,
                development: true,
            }
        );
        assert_eq!(license.nodes(), None);
        // starts_at이 없으면 발급 시각
        let key = dev_sign_v2(&LicensePayloadV2 {
            starts_at: None,
            metric: Metric::Node,
            quantity: 3,
            cluster_id: None,
            replaces: vec![],
            ..payload_v2()
        });
        let license = verify(&key, &dev_keys()).unwrap();
        assert_eq!(license.starts_at, NOW - DAY);
        assert_eq!(license.nodes(), Some(3));
        // 서명은 접두사까지 덮는다: opl2 서명을 opl1로 바꾸면 맞지 않는다.
        let swapped = key.replacen("opl2.", "opl1.", 1);
        assert_eq!(verify(&swapped, &dev_keys()), Err(KeyError::Signature));
    }

    #[test]
    fn perpetual_keys_need_support_until_and_never_expire() {
        let p = LicensePayloadV2 {
            term: Term::Perpetual,
            expires_at: None,
            support_until: Some(NOW + 365 * DAY),
            ..payload_v2()
        };
        let key = dev_sign_v2(&p);
        // 유지보수가 끝나도 키는 유효하다(만료 없음).
        let license = parse(&key, &dev_keys(), NOW + 3650 * DAY).unwrap();
        assert_eq!(license.term, Term::Perpetual);
        assert_eq!(license.expires_at, None);
        assert_eq!(license.support_until, Some(NOW + 365 * DAY));
        let pkcs8 = decode_private_key(DEV_PRIVATE).unwrap();
        for (bad, why) in [
            (
                LicensePayloadV2 {
                    support_until: None,
                    ..p.clone()
                },
                "a perpetual key needs support_until",
            ),
            (
                LicensePayloadV2 {
                    expires_at: Some(NOW + DAY),
                    ..p.clone()
                },
                "a perpetual key has no expires_at",
            ),
            (
                LicensePayloadV2 {
                    support_until: Some(NOW),
                    ..p.clone()
                },
                "support_until must be after starts_at",
            ),
            (
                LicensePayloadV2 {
                    expires_at: None,
                    ..payload_v2()
                },
                "a subscription key needs expires_at",
            ),
            (
                LicensePayloadV2 {
                    support_until: Some(NOW + DAY),
                    ..payload_v2()
                },
                "support_until is only for perpetual keys",
            ),
            (
                LicensePayloadV2 {
                    expires_at: Some(NOW),
                    ..payload_v2()
                },
                "expires_at must be after starts_at",
            ),
            (
                LicensePayloadV2 {
                    quantity: 0,
                    ..payload_v2()
                },
                "quantity must be at least 1",
            ),
        ] {
            assert_eq!(
                sign_v2(&pkcs8, &bad),
                Err(KeyError::Format(why.into())),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn opl2_binding_and_replaces_are_checked() {
        let pkcs8 = decode_private_key(DEV_PRIVATE).unwrap();
        for cluster in ["abc", &"g".repeat(64), &"a".repeat(63), "sha1:00"] {
            let p = LicensePayloadV2 {
                cluster_id: Some(cluster.into()),
                ..payload_v2()
            };
            assert!(
                matches!(sign_v2(&pkcs8, &p), Err(KeyError::Format(_))),
                "{cluster}"
            );
        }
        for replaces in [
            vec!["acme-2027-a".to_string()],
            vec!["a".into(), "a".into()],
            vec!["bad id".into()],
            (0..=MAX_REPLACES).map(|i| format!("k{i}")).collect(),
        ] {
            let p = LicensePayloadV2 {
                replaces: replaces.clone(),
                ..payload_v2()
            };
            assert!(
                matches!(sign_v2(&pkcs8, &p), Err(KeyError::Format(_))),
                "{replaces:?}"
            );
        }
        assert_eq!(
            normalize_cluster_id(&format!(" sha256:{} ", "0F".repeat(32))),
            Some("0f".repeat(32))
        );
        // 서명은 맞지만 내용이 틀림(모르는 기준, 형태)
        for json in [
            r#"{"id":"a","customer":"c","level":"standard","metric":"socket","quantity":1,"term":"subscription","issued_at":1,"expires_at":2}"#,
            r#"{"id":"a","customer":"c","level":"standard","metric":"node","quantity":1,"term":"lease","issued_at":1,"expires_at":2}"#,
            r#"{"id":"a","customer":"c","level":"standard","nodes":1,"issued_at":1,"expires_at":2}"#,
        ] {
            assert!(
                is_format(verify(&dev_sign_json_v2(json), &dev_keys())),
                "{json}"
            );
        }
        // 모르는 필드는 무시한다.
        let json = r#"{"id":"a","customer":"c","level":"premium","metric":"node","quantity":2,"term":"subscription","issued_at":1,"expires_at":2,"support_until":null,"cluster_id":null,"seats":9}"#;
        assert_eq!(
            verify(&dev_sign_json_v2(json), &dev_keys())
                .unwrap()
                .quantity,
            2
        );
    }

    fn is_format(r: Result<License, KeyError>) -> bool {
        matches!(r, Err(KeyError::Format(_)))
    }

    #[test]
    fn a_key_signed_with_the_dev_fixture_parses() {
        let key = dev_sign(&payload());
        assert!(key.starts_with("opl1."));
        let license = parse(&format!("  {key}\n"), &dev_keys(), NOW).unwrap();
        assert_eq!(
            license,
            License {
                id: "lic-0001".into(),
                customer: "Example Corp".into(),
                level: Level::Premium,
                metric: Metric::Node,
                quantity: 3,
                term: Term::Subscription,
                issued_at: NOW - DAY,
                starts_at: NOW - DAY,
                expires_at: Some(NOW + 30 * DAY),
                support_until: None,
                cluster_id: None,
                replaces: vec![],
                format: 1,
                development: true,
            }
        );
    }

    #[test]
    fn the_dev_fixture_matches_the_dev_public_key() {
        let pkcs8 = decode_private_key(DEV_PRIVATE).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(&pkcs8).unwrap();
        assert_eq!(dev_keys().len(), 1);
        assert_eq!(pair.public_key().as_ref(), dev_keys()[0].bytes);
        assert!(dev_keys()[0].development);
        assert_eq!(public_key(&pkcs8).unwrap(), DEV_KEY.trim());
        assert!(public_key(b"not a key").is_err());
    }

    #[test]
    fn tampered_keys_are_rejected() {
        let key = dev_sign(&payload());
        let (signed, sig) = key.rsplit_once('.').unwrap();
        // 다른 내용(노드 수 99)에 원래 서명
        let other = dev_sign(&LicensePayload {
            nodes: 99,
            ..payload()
        });
        let other_payload = other.split('.').nth(1).unwrap();
        let swapped = format!("opl1.{other_payload}.{sig}");
        assert_eq!(verify(&swapped, &dev_keys()), Err(KeyError::Signature));
        // 서명 바이트 하나를 바꿈
        let mut bytes = URL_SAFE_NO_PAD.decode(sig).unwrap();
        bytes[10] ^= 1;
        let flipped = format!("{signed}.{}", URL_SAFE_NO_PAD.encode(&bytes));
        assert_eq!(verify(&flipped, &dev_keys()), Err(KeyError::Signature));
        // 다른 공개 키
        let stranger = generate_key().unwrap();
        let keys = vec![PublicKey::from_base64(&stranger.public_key, false).unwrap()];
        assert_eq!(verify(&key, &keys), Err(KeyError::Signature));
        assert_eq!(verify(&key, &[]), Err(KeyError::Signature));
        assert_eq!(
            KeyError::Signature.to_string(),
            "the subscription key signature does not match this build"
        );
    }

    #[test]
    fn any_listed_key_may_match() {
        let stranger = generate_key().unwrap();
        let mut keys = vec![PublicKey::from_base64(&stranger.public_key, false).unwrap()];
        keys.extend(dev_keys());
        let license = verify(&dev_sign(&payload()), &keys).unwrap();
        assert!(license.development);
        // 다른 키로 서명한 키는 development가 아니다.
        let pkcs8 = decode_private_key(&stranger.private_key).unwrap();
        let key = sign(&pkcs8, &payload()).unwrap();
        assert!(!verify(&key, &keys).unwrap().development);
    }

    #[test]
    fn malformed_keys_are_rejected() {
        let key = dev_sign(&payload());
        let (prefix_payload, sig) = key.rsplit_once('.').unwrap();
        let payload_part = prefix_payload.strip_prefix("opl1.").unwrap();
        for bad in [
            String::new(),
            "opl1".into(),
            prefix_payload.to_string(),
            format!("{key}.x"),
            format!("opl3.{payload_part}.{sig}"),
            format!("opl1.{payload_part}!.{sig}"),
            format!("opl1.{payload_part}.{sig}="),
        ] {
            assert!(is_format(verify(&bad, &dev_keys())), "{bad:?}");
        }
        // 서명은 맞지만 내용이 틀림
        for json in [
            "not json",
            r#"{"id":"a","customer":"c","level":"gold","nodes":1,"issued_at":1,"expires_at":2}"#,
            r#"{"id":"","customer":"c","level":"standard","nodes":1,"issued_at":1,"expires_at":2}"#,
            r#"{"id":"a","customer":"","level":"standard","nodes":1,"issued_at":1,"expires_at":2}"#,
            r#"{"id":"a","customer":"c","level":"standard","nodes":0,"issued_at":1,"expires_at":2}"#,
            r#"{"id":"a","customer":"c","level":"standard","nodes":1,"issued_at":2,"expires_at":2}"#,
            r#"{"id":"a","customer":"c","level":"standard","nodes":1,"issued_at":1}"#,
        ] {
            assert!(
                is_format(verify(&dev_sign_json(json), &dev_keys())),
                "{json}"
            );
        }
        let long_id = "x".repeat(65);
        let json = format!(
            r#"{{"id":"{long_id}","customer":"c","level":"standard","nodes":1,"issued_at":1,"expires_at":2}}"#
        );
        assert!(is_format(verify(&dev_sign_json(&json), &dev_keys())));
        let err = verify("x.y", &dev_keys()).unwrap_err().to_string();
        assert!(err.starts_with("malformed subscription key: "), "{err}");
    }

    #[test]
    fn ids_are_limited_to_safe_characters() {
        let pkcs8 = decode_private_key(DEV_PRIVATE).unwrap();
        for id in ["Acme 2026", "a\nb", "-a", ".a", "a/b", "가"] {
            let p = LicensePayload {
                id: id.into(),
                ..payload()
            };
            assert!(
                matches!(sign(&pkcs8, &p), Err(KeyError::Format(_))),
                "{id:?}"
            );
            let json = serde_json::to_string(&p).unwrap();
            assert!(
                is_format(verify(&dev_sign_json(&json), &dev_keys())),
                "{id:?}"
            );
        }
        for id in ["a", "Acme-2026_01.x", "0", &"x".repeat(64)] {
            let p = LicensePayload {
                id: id.to_string(),
                ..payload()
            };
            assert!(verify(&dev_sign(&p), &dev_keys()).is_ok(), "{id:?}");
        }
    }

    #[test]
    fn expiry_is_capped_at_the_year_9999() {
        let max = LicensePayload {
            expires_at: MAX_EXPIRES_AT,
            ..payload()
        };
        assert!(verify(&dev_sign(&max), &dev_keys()).is_ok());
        let json = serde_json::to_string(&LicensePayload {
            expires_at: MAX_EXPIRES_AT + 1,
            ..payload()
        })
        .unwrap();
        assert!(is_format(verify(&dev_sign_json(&json), &dev_keys())));
        assert_eq!(date(MAX_EXPIRES_AT), "9999-12-31");
    }

    #[test]
    fn sign_checks_the_payload_too() {
        let pkcs8 = decode_private_key(DEV_PRIVATE).unwrap();
        let bad = LicensePayload {
            nodes: 0,
            ..payload()
        };
        assert!(matches!(sign(&pkcs8, &bad), Err(KeyError::Format(_))));
        assert!(matches!(
            sign(b"not a key", &payload()),
            Err(KeyError::Format(_))
        ));
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let json = r#"{"id":"a","customer":"c","level":"standard","nodes":2,"issued_at":1,"expires_at":2,"features":["x"]}"#;
        let license = verify(&dev_sign_json(json), &dev_keys()).unwrap();
        assert_eq!(license.level, Level::Standard);
        assert_eq!(license.nodes(), Some(2));
    }

    #[test]
    fn expired_keys_fail_to_parse_but_verify() {
        let key = dev_sign(&payload());
        let expires = NOW + 30 * DAY;
        assert!(parse(&key, &dev_keys(), expires - 1).is_ok());
        assert_eq!(
            parse(&key, &dev_keys(), expires),
            Err(KeyError::Expired(expires))
        );
        assert!(verify(&key, &dev_keys()).is_ok());
        assert_eq!(
            KeyError::Expired(1_767_225_600).to_string(),
            "the subscription key expired on 2026-01-01"
        );
    }

    #[test]
    fn build_keys_replace_the_dev_key() {
        let a = generate_key().unwrap();
        let b = generate_key().unwrap();
        let keys = keys_from(Some(&format!(" {} ,,{}", a.public_key, b.public_key)));
        assert_eq!(keys.len(), 2);
        assert!(keys.iter().all(|k| !k.development));
        assert_eq!(
            keys[0],
            PublicKey::from_base64(&a.public_key, false).unwrap()
        );
        // 빈 값은 없는 것과 같다.
        assert_eq!(keys_from(Some("")), dev_keys());
        assert_eq!(keys_from(Some(" ")), dev_keys());
        // 빈 항목만 있으면 개발 키로 떨어지지 않고 어떤 키도 믿지 않는다.
        assert_eq!(keys_from(Some(",")), vec![]);
        assert_eq!(keys_from(Some(" , ,")), vec![]);
        // 개발 공개 키를 목록에 넣어도 개발 키다.
        let keys = keys_from(Some(&format!("{},{}", a.public_key, DEV_KEY.trim())));
        assert_eq!(keys.len(), 2);
        assert!(!keys[0].development);
        assert!(keys[1].development);
        // 풀리지 않는 항목은 건너뛴다.
        assert_eq!(keys_from(Some("not-base64,AAAA")), vec![]);
        let want = match option_env!("ORBIVISOR_LICENSE_KEYS").or(option_env!("OPL_LICENSE_KEYS")) {
            Some(v) if !v.trim().is_empty() => keys_from(Some(v)),
            _ => dev_keys(),
        };
        assert_eq!(license_keys(), want);
    }
}
