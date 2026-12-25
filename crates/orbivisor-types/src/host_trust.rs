//! 호스트 신뢰(계획 105 §3): 노드 TPM quote를 리더가 검증해 관리자가 승인한 PCR과 견준다. 이 파일은 타입만 둔다:
//!
//! - 설정 `SettingsSpec.host_trust`([`HostTrustSettings`] — 모드·PCR 선택).
//! - 노드가 쓰는 quote [`NodeAttestation`](`NodeStatus.attestation`).
//! - 내부 종류 `NodeTrust`(노드마다 하나, id·이름 = 노드 — `Task`처럼 이력·선언형·Terraform 밖): spec은 관리자의 승인
//!   [`TrustApproval`], status는 리더의 challenge·판정([`TrustVerdict`]).
//!
//! 검증(순수 함수)은 [`crate::attest`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::resource::{Kind, Resource, ResourceSpec};

/// PCR 번호의 상한(TPM 2.0 PC 클라이언트 — 0~23)
pub const MAX_PCR: u8 = 23;
/// 기본 PCR 선택: 펌웨어·부트 로더·Secure Boot 정책(설계 §3.3)
pub const DEFAULT_PCRS: [u8; 8] = [0, 1, 2, 3, 4, 5, 6, 7];

/// 호스트 신뢰 모드
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum HostTrustMode {
    /// 검증하지 않는다.
    #[default]
    Off,
    /// 검증해 경보·점검만 한다.
    Audit,
    /// `audit`에 더해 신뢰되지 않은 노드는 VM을 새로 받지 않는다.
    Enforce,
}

impl HostTrustMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Audit => "audit",
            Self::Enforce => "enforce",
        }
    }
}

/// 클러스터 설정의 호스트 신뢰(`SettingsSpec.host_trust`). `off`이고 PCR이 기본이면 설정에 쓰지 않는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct HostTrustSettings {
    pub mode: HostTrustMode,
    /// quote에 넣을 PCR(0~23, 겹침 없이). 없으면 [`DEFAULT_PCRS`]이고 쓰지 않는다.
    #[serde(default = "default_pcrs", skip_serializing_if = "is_default_pcrs")]
    #[cfg_attr(feature = "openapi", schema(default = json!([0, 1, 2, 3, 4, 5, 6, 7])))]
    pub pcrs: Vec<u8>,
    /// 신뢰할 TPM 제조사 CA(PEM 묶음, 계획 168). 없으면 어떤 TPM도 "제조사 확인"이 되지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub tpm_ca_pem: Option<String>,
    /// 제조사가 확인된 TPM만 승인한다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub require_tpm_cert: bool,
}

impl Default for HostTrustSettings {
    fn default() -> Self {
        Self {
            mode: HostTrustMode::Off,
            pcrs: default_pcrs(),
            tpm_ca_pem: None,
            require_tpm_cert: false,
        }
    }
}

impl HostTrustSettings {
    /// 기본값과 같다(설정에 쓰지 않는다).
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

fn default_pcrs() -> Vec<u8> {
    DEFAULT_PCRS.to_vec()
}

fn is_default_pcrs(pcrs: &[u8]) -> bool {
    pcrs == DEFAULT_PCRS
}

/// PCR 선택을 검사한다(설계 §3.3): 비지 않고, 0~23이고, 겹치지 않는다(그래서 24개까지).
pub fn check_pcrs(pcrs: &[u8]) -> Result<(), String> {
    if pcrs.is_empty() {
        return Err("select at least one PCR".into());
    }
    if pcrs.len() > usize::from(MAX_PCR) + 1 {
        return Err(format!(
            "at most {} PCRs (got {})",
            usize::from(MAX_PCR) + 1,
            pcrs.len()
        ));
    }
    for (i, p) in pcrs.iter().enumerate() {
        if *p > MAX_PCR {
            return Err(format!("PCR {p} does not exist (0-{MAX_PCR})"));
        }
        if pcrs[..i].contains(p) {
            return Err(format!("PCR {p} is given twice"));
        }
    }
    Ok(())
}

/// 노드가 리더의 challenge에 답한 TPM quote(`NodeStatus.attestation`, 설계 §3.1). 새 nonce일 때만 쓴다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeAttestation {
    /// AK 공개 키(PEM `PUBLIC KEY` — SubjectPublicKeyInfo, ECC P-256)
    pub ak_public: String,
    /// 답한 challenge의 nonce(hex)
    pub nonce: String,
    /// TPM이 서명한 `TPMS_ATTEST` 바이트(base64)
    pub quote: String,
    /// `quote`의 ECDSA P-256 SHA-256 서명(base64) — **r‖s 64바이트**(각 32바이트 big-endian, DER 아님). 노드가 tpm2-tools
    /// 출력을 이 꼴로 바꿔 쓴다.
    pub signature: String,
    /// 선택한 PCR의 sha256 값(번호 → hex)
    #[cfg_attr(feature = "openapi", schema(value_type = BTreeMap<String, String>))]
    pub pcrs: BTreeMap<u8, String>,
    /// 만든 때(유닉스 ms)
    pub at: i64,
    /// TPM 신원(계획 168). 옛 노드는 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub identity: Option<TpmIdentity>,
    /// 리더의 [`Credential`]을 TPM이 푼 비밀(hex, 32바이트)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub activation: Option<String>,
}

/// 노드가 알린 TPM 신원(계획 168 §3). 리더가 [`crate::tpm_identity::check_identity`]로 본다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TpmIdentity {
    /// AK의 `TPMT_PUBLIC`(base64)
    pub ak_area: String,
    /// EK 공개 키(PEM, ECC P-256 표준 템플릿)
    pub ek_public: String,
    /// EK 인증서(base64 DER — NV `0x01c0000a`에 있으면)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub ek_cert: Option<String>,
}

/// 리더가 EK와 AK 이름으로 잠근 비밀(계획 168 §3). 비밀 자체는 저장하지 않는다 — 모든 노드가 이 상태를 읽는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Credential {
    /// `tpm2_activatecredential -i`가 읽는 바이트(base64)
    pub blob: String,
    /// 비밀의 sha256(hex)
    pub secret_sha256: String,
    /// 잠근 AK의 지문
    pub ak: String,
    /// 잠근 EK의 지문
    pub ek: String,
}

/// AK가 EK와 같은 TPM에 있음을 확인한 기록
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KeyProof {
    /// AK의 지문(비압축 P-256 점의 sha256 hex)
    pub ak: String,
    /// EK의 지문
    pub ek: String,
    /// 확인한 때(유닉스 ms)
    pub at: i64,
}

/// 노드 하나의 신뢰 상태. 리소스 id·이름은 노드의 것이다.
pub type NodeTrust = Resource<NodeTrustSpec, NodeTrustStatus>;

/// 관리자가 쓰는 것(설계 §3.4)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NodeTrustSpec {
    /// 승인한 AK와 PCR 값. 없으면 판정은 `unapproved`다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub approved: Option<TrustApproval>,
}

impl ResourceSpec for NodeTrustSpec {
    const KIND: Kind = Kind::NodeTrust;
    type Status = NodeTrustStatus;
}

/// 승인(검증된 최신 quote의 AK와 PCR)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct TrustApproval {
    /// AK 공개 키(PEM, P-256)
    pub ak_public: String,
    /// 승인한 PCR 값(번호 → sha256 hex)
    #[cfg_attr(feature = "openapi", schema(value_type = BTreeMap<String, String>))]
    pub pcrs: BTreeMap<u8, String>,
    /// 승인한 때(유닉스 ms)
    pub approved_at: i64,
    /// 승인한 사용자
    pub approved_by: String,
    /// 증명된 EK의 지문(계획 168 — 기능 `tpm-identity`가 모든 노드에 있을 때만 쓴다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub ek: Option<String>,
}

/// 리더가 쓰는 것(설계 §3.3). 바뀔 때만 쓴다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct NodeTrustStatus {
    /// 노드에 보낸 최신 challenge
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub challenge: Option<Challenge>,
    pub verdict: TrustVerdict,
    /// 판정 까닭(영어)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub reason: Option<String>,
    /// 마지막으로 판정한 때(유닉스 ms)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub checked_at: Option<i64>,
    /// 승인한 값과 다른 PCR(번호 순)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub changed_pcrs: Vec<u8>,
    /// 마지막으로 검증한 quote의 `at`(유닉스 ms)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub last_quote_at: Option<i64>,
    /// 노드 TPM이 풀 비밀. 키가 증명되면 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub credential: Option<Credential>,
    /// 확인한 키 증명
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub proven: Option<KeyProof>,
    /// 승인한 노드의 키가 증명되지 않은 것을 처음 본 때(유닉스 ms)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub unproven_since: Option<i64>,
}

/// 리더가 노드에 보낸 challenge
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Challenge {
    /// 32바이트 난수(hex). quote의 `extraData`가 이것이어야 한다.
    pub nonce: String,
    /// 보낸 때(유닉스 ms)
    pub issued_at: i64,
}

/// 노드 신뢰 판정(설계 §1)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum TrustVerdict {
    /// quote가 맞고 승인한 AK·PCR과 같다.
    Trusted,
    /// quote가 맞지 않거나(서명·nonce·다이제스트) AK·PCR이 승인한 것과 다르다.
    Untrusted,
    /// quote는 맞으나 승인이 없다.
    Unapproved,
    /// 노드에 TPM이 없거나 quote를 만들 수 없다.
    Unavailable,
    /// 아직 모른다(답 없음·기능 없는 노드).
    #[default]
    Unknown,
}

impl TrustVerdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Trusted => "trusted",
            Self::Untrusted => "untrusted",
            Self::Unapproved => "unapproved",
            Self::Unavailable => "unavailable",
            Self::Unknown => "unknown",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pcr_selection_is_checked() {
        assert!(check_pcrs(&DEFAULT_PCRS).is_ok());
        assert!(check_pcrs(&[23]).is_ok());
        let all: Vec<u8> = (0..=23).collect();
        assert!(check_pcrs(&all).is_ok());
        assert!(check_pcrs(&[]).unwrap_err().contains("at least one"));
        assert!(check_pcrs(&[0, 24]).unwrap_err().contains("PCR 24"));
        assert!(check_pcrs(&[4, 7, 4]).unwrap_err().contains("twice"));
        let too_many: Vec<u8> = (0..=23).chain([0]).collect();
        assert!(check_pcrs(&too_many).unwrap_err().contains("at most 24"));
    }

    /// 기본 PCR은 쓰지 않고, 빠지면 기본으로 푼다. 모르는 칸은 거절한다.
    #[test]
    fn settings_serialize_without_default_pcrs() {
        let s = HostTrustSettings {
            mode: HostTrustMode::Audit,
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(&s).unwrap(),
            json!({ "mode": "audit" })
        );
        assert_eq!(
            serde_json::from_value::<HostTrustSettings>(json!({ "mode": "audit" })).unwrap(),
            s
        );
        let s = HostTrustSettings {
            mode: HostTrustMode::Enforce,
            pcrs: vec![0, 4, 8, 9],
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(&s).unwrap(),
            json!({ "mode": "enforce", "pcrs": [0, 4, 8, 9] })
        );
        assert!(HostTrustSettings::default().is_default());
        assert!(!s.is_default());
        assert!(
            serde_json::from_value::<HostTrustSettings>(json!({ "mode": "off", "x": 1 })).is_err()
        );
    }

    /// 판정 기본은 `unknown`이고, 빈 상태는 `verdict`만 쓴다. PCR 표의 키는 JSON 글자 번호다.
    #[test]
    fn node_trust_round_trips() {
        assert_eq!(NodeTrustSpec::KIND, Kind::NodeTrust);
        assert_eq!(Kind::NodeTrust.as_str(), "node-trust");
        assert!(!Kind::NodeTrust.history_tracked());
        let status = NodeTrustStatus::default();
        assert_eq!(status.verdict, TrustVerdict::Unknown);
        assert_eq!(
            serde_json::to_value(&status).unwrap(),
            json!({ "verdict": "unknown" })
        );
        assert_eq!(
            serde_json::to_value(NodeTrustSpec::default()).unwrap(),
            json!({})
        );
        let spec = NodeTrustSpec {
            approved: Some(TrustApproval {
                ak_public: "PEM".into(),
                pcrs: BTreeMap::from([(0, "aa".into()), (7, "bb".into())]),
                approved_at: 1,
                approved_by: "admin".into(),
                ek: None,
            }),
        };
        let v = serde_json::to_value(&spec).unwrap();
        assert_eq!(v["approved"]["pcrs"], json!({ "0": "aa", "7": "bb" }));
        assert_eq!(serde_json::from_value::<NodeTrustSpec>(v).unwrap(), spec);
        let status = NodeTrustStatus {
            challenge: Some(Challenge {
                nonce: "00".into(),
                issued_at: 2,
            }),
            verdict: TrustVerdict::Untrusted,
            reason: Some("PCR 4 changed".into()),
            checked_at: Some(3),
            changed_pcrs: vec![4],
            last_quote_at: Some(2),
            ..Default::default()
        };
        let v = serde_json::to_value(&status).unwrap();
        assert_eq!(v["verdict"], "untrusted");
        assert_eq!(
            serde_json::from_value::<NodeTrustStatus>(v).unwrap(),
            status
        );
    }
}
