//! 복구 증명 보고서: 본문을 노드 키로 서명하고, 클러스터에 닿지 않고 확인한다(계획 202 설계 §3.4).
//!
//! 본문은 앞 보고서 본문의 SHA-256을 가리키므로 한 장을 바꾸거나 빼면 다음 장과 맞지 않는다. [`SignedReport::open`]과
//! [`check_chain`]은 믿지 않는 파일을 읽는다.

use data_encoding::BASE64;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use super::{ProofItem, ProofLevel, ProofResult};
use crate::audit_chain::sha256_hex;
use crate::audit_sign::{KeyCert, LineSigner, SignError};
use crate::resource::{Kind, Resource, ResourceSpec};

pub type RecoveryReport = Resource<RecoveryReportSpec, RecoveryReportStatus>;

/// 일정마다 남기는 보고서 수. 넘치면 오래된 것부터 지운다.
pub const KEEP_REPORTS: usize = 36;
/// 보고서 파일의 최대 크기
pub const MAX_REPORT: usize = 4 * 1024 * 1024;
const SCHEMA: u32 = 1;

/// 끝난 회차의 보고서(Raft 리소스, 이름은 `<일정>-<번호>`). 만든 뒤에는 바뀌지 않는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RecoveryReportSpec {
    /// 일정 id
    pub proof: Uuid,
    pub number: u64,
    pub finished_at: u64,
    pub proven: u32,
    pub failed: u32,
    pub no_point: u32,
    pub skipped: u32,
    pub signed: SignedReport,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct RecoveryReportStatus {}

impl ResourceSpec for RecoveryReportSpec {
    const KIND: Kind = Kind::RecoveryReport;
    type Status = RecoveryReportStatus;
}

/// 서명한 보고서(파일로 받는 것)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct SignedReport {
    /// 본문([`ReportBody`] JSON)의 base64
    pub payload: String,
    /// 노드 키의 서명
    pub signature: String,
    /// 서명한 노드의 인증서(PEM)
    pub certificate: String,
    /// 그 인증서를 낸 클러스터 CA(PEM)
    pub ca_certificate: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ReportBody {
    pub schema: u32,
    pub cluster_id: String,
    pub cluster: String,
    /// 보고서를 만든 Orbivisor 버전
    pub version: String,
    /// 일정 id와 이름
    pub proof: Uuid,
    pub proof_name: String,
    /// 회차 번호(1부터, 빈틈이 없다)
    pub number: u64,
    /// 앞 보고서 본문의 SHA-256(16진수). 첫 보고서면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub previous: Option<String>,
    pub started_at: u64,
    pub finished_at: u64,
    pub level: ProofLevel,
    pub max_age_days: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub target_rto_secs: Option<u64>,
    /// 일정이 맡는 VM 수
    pub covered: u32,
    /// 이 회차가 고른 VM 모두
    pub items: Vec<ProofItem>,
    /// 이 회차가 끝났을 때 기한이 지난 VM의 이름
    pub overdue: Vec<String>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ReportError {
    #[error("the report is larger than {MAX_REPORT} bytes")]
    TooLarge,
    #[error("not a recovery report: {0}")]
    Malformed(String),
    #[error("report schema {0} is newer than this program understands")]
    Schema(u32),
    #[error("the certificate cannot be trusted: {0}")]
    Certificate(#[from] SignError),
    #[error("the signature does not match; the report was changed")]
    Signature,
}

/// 확인한 보고서
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenReport {
    pub body: ReportBody,
    /// 본문의 SHA-256. 다음 보고서의 `previous`다.
    pub hash: String,
    /// 서명한 노드 키의 지문
    pub signer: String,
    /// 그 노드의 인증서를 낸 CA의 지문
    pub ca: String,
}

impl ReportBody {
    pub const SCHEMA: u32 = SCHEMA;

    pub fn count(&self, result: ProofResult) -> u32 {
        let of = |i: &&ProofItem| i.outcome.as_ref().is_some_and(|o| o.result == result);
        self.items.iter().filter(of).count() as u32
    }

    /// 본문에 서명한다. 본문의 SHA-256도 돌려준다.
    pub fn sign(
        &self,
        signer: &LineSigner,
        ca_pem: &str,
    ) -> Result<(SignedReport, String), SignError> {
        let bytes = serde_json::to_vec(self).map_err(|_| SignError::Sign)?;
        let signed = SignedReport {
            payload: BASE64.encode(&bytes),
            signature: signer.sign_proof(&bytes)?,
            certificate: signer.cert_pem().to_string(),
            ca_certificate: ca_pem.to_string(),
        };
        Ok((signed, sha256_hex(&bytes)))
    }
}

impl SignedReport {
    /// 파일을 읽는다.
    pub fn parse(bytes: &[u8]) -> Result<Self, ReportError> {
        if bytes.len() > MAX_REPORT {
            return Err(ReportError::TooLarge);
        }
        serde_json::from_slice(bytes).map_err(|e| ReportError::Malformed(e.to_string()))
    }

    /// 본문의 SHA-256(확인하지 않음)
    pub fn hash(&self) -> Option<String> {
        let bytes = BASE64.decode(self.payload.as_bytes()).ok()?;
        Some(sha256_hex(&bytes))
    }

    /// 서명과 인증서를 확인하고 본문을 연다. `ca`가 없으면 보고서 안의 CA로 확인한다. 그때는 다른 클러스터가 새로 만든 보고서를
    /// 가려내지 못하므로 부르는 쪽이 CA의 지문([`OpenReport::ca`])을 사람에게 보여야 한다.
    pub fn open(&self, ca: Option<&str>) -> Result<OpenReport, ReportError> {
        let malformed = |e: String| ReportError::Malformed(e);
        let bytes = BASE64
            .decode(self.payload.as_bytes())
            .map_err(|e| malformed(e.to_string()))?;
        let cert = KeyCert::parse(&self.certificate)?;
        if !cert.verify_proof(&bytes, &self.signature) {
            return Err(ReportError::Signature);
        }
        #[derive(Deserialize)]
        struct Schema {
            schema: u32,
        }
        let of = serde_json::from_slice::<Schema>(&bytes).map_err(|e| malformed(e.to_string()))?;
        if of.schema != SCHEMA {
            return Err(ReportError::Schema(of.schema));
        }
        let body: ReportBody =
            serde_json::from_slice(&bytes).map_err(|e| malformed(e.to_string()))?;
        let at = body.finished_at.saturating_mul(1000);
        let ca = cert.trusted(ca.unwrap_or(&self.ca_certificate), None, at)?;
        Ok(OpenReport {
            ca,
            hash: sha256_hex(&bytes),
            signer: cert.fingerprint().to_string(),
            body,
        })
    }
}

/// 이어진 보고서들의 흠
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ChainFault {
    #[error("report {0} belongs to another schedule or cluster")]
    Other(u64),
    #[error("two different reports have number {0}")]
    Twice(u64),
    #[error("reports {0} to {1} are missing")]
    Missing(u64, u64),
    #[error("report {0} does not follow the one before it; one of them was replaced")]
    Broken(u64),
}

/// 한 일정의 보고서들이 빠짐없이 이어지는지 본다. 가진 것 가운데 가장 이른 것 앞은 말하지 않는다.
pub fn check_chain(reports: &mut Vec<OpenReport>) -> Vec<ChainFault> {
    reports.sort_by_key(|r| r.body.number);
    reports.dedup_by(|a, b| a.hash == b.hash);
    let mut faults = Vec::new();
    for pair in reports.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        let (from, to) = (a.body.number, b.body.number);
        if (&a.body.cluster_id, a.body.proof) != (&b.body.cluster_id, b.body.proof) {
            faults.push(ChainFault::Other(to));
        } else if from == to {
            faults.push(ChainFault::Twice(to));
        } else if to > from + 1 {
            faults.push(ChainFault::Missing(from + 1, to - 1));
        } else if b.body.previous.as_deref() != Some(&a.hash) {
            faults.push(ChainFault::Broken(to));
        }
    }
    faults
}
