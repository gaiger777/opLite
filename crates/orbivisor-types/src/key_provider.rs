//! 키 공급자와 볼륨 암호화 기록(계획 103 설계 §2·§3). 공급자는 KEK(키 암호화 키) 하나를 가진 루트 종류다 — builtin은 KEK를
//! 노드 로컬 파일(`{state_dir}/keys/<kek_id>.key`)에 두고 Raft에는 두지 않는다. 볼륨·VM의 DEK는 KEK로 감싸 스펙의
//! [`VolumeEncryption`]에 둔다(감싸기는 [`crate::disk_key`]). 감싼 DEK·KMIP 클라이언트 키는 API 보기·watch·이력·감사에서 뺀다.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::resource::{Kind, Resource, ResourceSpec};
use crate::secret::Secret;

pub type KeyProvider = Resource<KeyProviderSpec, KeyProviderStatus>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct KeyProviderSpec {
    pub kind: KeyProviderKind,
    /// 기본 공급자(암호화를 청하며 공급자를 말하지 않으면 이것). 클러스터에 하나뿐이다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub default: bool,
    /// 지금 KEK의 id. builtin은 KEK에서 셈한 지문([`crate::disk_key::Kek::id`])이라 복구 키가 맞는지 이것으로 본다.
    pub kek_id: String,
}

impl ResourceSpec for KeyProviderSpec {
    const KIND: Kind = Kind::KeyProvider;
    type Status = KeyProviderStatus;
}

impl KeyProviderSpec {
    /// 보기에서 비밀(KMIP 클라이언트 키)을 뺀다.
    pub fn redact(&mut self) {
        if let KeyProviderKind::Kmip(k) = &mut self.kind {
            k.client_key = Secret::default();
        }
    }
}

/// 공급자 종류. JSON은 `{"builtin": {}}` 또는 `{"kmip": {...}}`이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum KeyProviderKind {
    /// 클러스터 내장(노드 로컬 KEK 파일 + 피어 `KekFetch` + 종이 복구 키)
    Builtin {},
    /// 외부 KMS(KMIP 1.4 — 계획 103-4)
    Kmip(KmipConfig),
}

/// KMIP 서버 연결
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct KmipConfig {
    /// `host:port`(앞부터 차례로 시도)
    pub addresses: Vec<String>,
    /// 서버 CA(PEM)
    pub ca_pem: String,
    /// 클라이언트 인증서(PEM)
    pub client_cert_pem: String,
    /// 클라이언트 키(PEM). Raft에만 있고 보기·watch·이력·감사에서 뺀다.
    #[serde(default, skip_serializing_if = "Secret::is_empty")]
    #[cfg_attr(feature = "openapi", schema(value_type = String, default))]
    pub client_key: Secret,
    /// KMIP 사용자 이름(선택 — 암호 없는 Username and Password 자격으로 보낸다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub username: Option<String>,
    /// 이 공급자가 KMS에 만든 키(서버가 채움 — 만들기 본문에는 넣지 않는다). 지금 KEK(`kek_id`)와 회전 전 KEK의 KMIP 고유
    /// 식별자 — 노드가 이것으로 `Get`한다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub keys: Vec<KmipKey>,
}

impl KmipConfig {
    /// KEK `kek_id`의 KMIP 고유 식별자
    pub fn key_id(&self, kek_id: &str) -> Option<&str> {
        self.keys
            .iter()
            .find(|k| k.kek_id == kek_id)
            .map(|k| k.key_id.as_str())
    }
}

/// KMS의 키 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct KmipKey {
    /// KEK 지문([`crate::disk_key::Kek::id`])
    pub kek_id: String,
    /// KMIP 고유 식별자(Unique Identifier)
    pub key_id: String,
}

/// 공급자 상태(아직 칸 없음 — KMS에 닿는지는 노드마다 `NodeStatus.crypto.provider_errors`)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct KeyProviderStatus {}

/// 볼륨·VM의 감싼 DEK(봉투 암호화). 볼륨 스펙에 있으면 암호화 볼륨, VM 스펙에 있으면 암호화 VM(vTPM DEK)이다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct VolumeEncryption {
    /// 키 공급자 이름. 만들기 본문에서는 쓸 공급자(비면 기본 공급자 — `{}`나 `{"provider": "…"}`만 받는다, 103-3).
    #[serde(default)]
    pub provider: String,
    /// DEK를 감싼 KEK의 id(서버가 정한다)
    #[serde(default)]
    pub kek_id: String,
    /// 감싼 DEK(AES-256-GCM 암호문 ‖ 태그, base64). Raft에만 있고 보기·watch·이력·감사에서 뺀다(빈 값).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub wrapped: String,
    /// 감쌀 때의 nonce(12바이트, base64). `wrapped`와 함께 뺀다.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub nonce: String,
    /// 블록 풀 원래 클론처럼 바탕 볼륨의 LUKS 머리를 함께 쓰면 그 볼륨 id(DEK를 감쌀 때 붙는 자료도 그 id — 103-3)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub shared_from: Option<Uuid>,
}

impl VolumeEncryption {
    /// 만들기 본문의 암호화 요청(`{}`·`{"provider": …}`)인지: 서버가 정하는 칸이 모두 비었다.
    pub fn is_request(&self) -> bool {
        self.kek_id.is_empty()
            && self.wrapped.is_empty()
            && self.nonce.is_empty()
            && self.shared_from.is_none()
    }

    /// 보기에서 감싼 DEK를 뺀다(공급자·KEK id만 남음).
    pub fn redact(&mut self) {
        self.wrapped.clear();
        self.nonce.clear();
    }
}

/// 스펙 JSON(`encryption` 칸이 있는 볼륨·VM 스펙)에서 감싼 DEK를 뺀다. watch 이벤트가 쓴다.
pub fn redact_encryption_json(spec: &mut Value) {
    if let Some(e) = spec.get_mut("encryption").and_then(Value::as_object_mut) {
        e.remove("wrapped");
        e.remove("nonce");
    }
}

/// 공급자 스펙 JSON에서 KMIP 클라이언트 키를 뺀다. watch 이벤트가 쓴다.
pub fn redact_provider_json(spec: &mut Value) {
    if let Some(k) = spec
        .pointer_mut("/kind/kmip")
        .and_then(Value::as_object_mut)
    {
        k.remove("client_key");
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn kinds_round_trip_and_builtin_is_an_empty_object() {
        let spec = KeyProviderSpec {
            kind: KeyProviderKind::Builtin {},
            default: true,
            kek_id: "kek-1".into(),
        };
        let v = serde_json::to_value(&spec).unwrap();
        assert_eq!(
            v,
            json!({ "kind": { "builtin": {} }, "default": true, "kek_id": "kek-1" })
        );
        assert_eq!(serde_json::from_value::<KeyProviderSpec>(v).unwrap(), spec);
        let kmip: KeyProviderSpec = serde_json::from_value(json!({
            "kind": { "kmip": { "addresses": ["kms:5696"], "ca_pem": "C", "client_cert_pem": "P",
                                "client_key": "K" } },
            "kek_id": "uid-7"
        }))
        .unwrap();
        assert!(!kmip.default);
        assert_eq!(KeyProviderSpec::KIND.as_str(), "key-provider");
    }

    #[test]
    fn redaction_drops_secrets_only() {
        let mut spec: KeyProviderSpec = serde_json::from_value(json!({
            "kind": { "kmip": { "addresses": ["kms:5696"], "ca_pem": "C", "client_cert_pem": "P",
                                "client_key": "K", "username": "u" } },
            "kek_id": "uid-7"
        }))
        .unwrap();
        let mut v = serde_json::to_value(&spec).unwrap();
        spec.redact();
        redact_provider_json(&mut v);
        assert_eq!(serde_json::to_value(&spec).unwrap(), v);
        assert!(v.pointer("/kind/kmip/client_key").is_none(), "{v}");
        assert_eq!(v["kind"]["kmip"]["username"], "u");

        let mut enc = VolumeEncryption {
            provider: "p".into(),
            kek_id: "k".into(),
            wrapped: "W".into(),
            nonce: "N".into(),
            shared_from: None,
        };
        let mut v = json!({ "pool": "a", "encryption": serde_json::to_value(&enc).unwrap() });
        enc.redact();
        redact_encryption_json(&mut v);
        assert_eq!(v["encryption"], serde_json::to_value(&enc).unwrap());
        assert_eq!(v["encryption"], json!({ "provider": "p", "kek_id": "k" }));
    }
}
