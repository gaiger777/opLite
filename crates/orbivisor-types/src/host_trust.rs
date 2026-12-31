//! 호스트 신뢰(계획 105 §3): 노드 TPM quote를 리더가 검증해 관리자가 승인한 PCR과 견준다. 이 파일은 타입만 둔다:
//!
//! - 설정 `SettingsSpec.host_trust`([`HostTrustSettings`] — 모드·PCR 선택).
//! - 노드가 쓰는 quote [`NodeAttestation`](`NodeStatus.attestation`).
//! - 내부 종류 `NodeTrust`(노드마다 하나, id·이름 = 노드 — `Task`처럼 이력·선언형·Terraform 밖): spec은 관리자의 승인
//!   [`TrustApproval`], status는 리더의 challenge·판정([`TrustVerdict`]).
//!
//! 검증(순수 함수)은 [`crate::attest`].

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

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
    /// 실행 파일 감시(계획 170)가 믿는 RPM 서명 키의 지문(소문자 hex 40자). 비면 감시하지 않는다. `mode`와 상관없다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub exec_watch_keys: Vec<String>,
}

impl Default for HostTrustSettings {
    fn default() -> Self {
        Self {
            mode: HostTrustMode::Off,
            pcrs: default_pcrs(),
            tpm_ca_pem: None,
            require_tpm_cert: false,
            exec_watch_keys: Vec::new(),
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

/// 믿는 RPM 서명 키의 상한
pub const MAX_EXEC_KEYS: usize = 16;

/// 실행 파일 감시의 키 목록을 검사한다: 지문 꼴, 겹치지 않음, [`MAX_EXEC_KEYS`]개까지.
pub fn check_exec_keys(keys: &[String]) -> Result<(), String> {
    if keys.len() > MAX_EXEC_KEYS {
        return Err(format!("at most {MAX_EXEC_KEYS} keys (got {})", keys.len()));
    }
    for (i, k) in keys.iter().enumerate() {
        if !crate::rpm_header::is_fingerprint(k) {
            return Err(format!(
                "{k:?} is not a key fingerprint (40 lowercase hex digits)"
            ));
        }
        if keys[..i].contains(k) {
            return Err(format!("key {k} is given twice"));
        }
    }
    Ok(())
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
    /// quote를 만든 부팅의 id(계획 205). 옛 노드는 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub boot_id: Option<String>,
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
    /// 이 노드에서 실행해도 되는 파일(계획 170 — 기능 `exec-watch`가 모든 노드에 있을 때만 쓴다). [`MAX_APPROVED_FILES`]개까지.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub approved_files: Vec<ApprovedFile>,
}

/// 노드 하나가 승인하는 파일의 상한
pub const MAX_APPROVED_FILES: usize = 4096;

/// 관리자가 승인한 실행 파일(계획 170). 해시로만 견준다 — 경로는 승인할 때 본 것을 적어 둔 글이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ApprovedFile {
    /// sha256(소문자 hex 64자)
    pub sha256: String,
    pub path: String,
    /// 승인한 때(유닉스 ms)
    pub approved_at: i64,
    /// 승인한 사용자
    pub approved_by: String,
}

/// 노드의 실행 파일 감시(계획 170, `NodeStatus.exec_watch`). RPM 노드의 검사 루프가 바뀔 때만 쓴다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeExecWatch {
    pub state: ExecWatchState,
    /// `blocked`·`unsupported`·`error`의 까닭(영어)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub reason: Option<String>,
    /// 커널 측정 기록의 줄 수(1,000 단위로 내림). 노드를 다시 켤 때까지 커널 메모리에 쌓인다.
    pub entries: u64,
    /// 모르는 파일의 수
    pub unknown_total: u64,
    /// 모르는 파일([`MAX_UNKNOWN_FILES`]개까지 — 폴더마다 고르게, 먼저 본 것부터)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub unknown: Vec<UnknownFile>,
    /// 모르는 파일 모두를 폴더로 묶은 수(많은 것부터, [`MAX_UNKNOWN_FOLDERS`]개까지). 파일은 경로가 가장 길게 맞는 폴더에 든다. 옛
    /// 노드는 알리지 않는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub folders: Vec<UnknownFolder>,
    /// 이 노드에 있는 RPM 서명 키(감시를 켤 때 고른다). 감시가 꺼져 있어도 알린다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub keys: Vec<RpmKey>,
}

/// 노드가 알리는 모르는 파일의 상한
pub const MAX_UNKNOWN_FILES: usize = 100;

/// 노드가 알리는 폴더의 상한
pub const MAX_UNKNOWN_FOLDERS: usize = 20;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ExecWatchState {
    /// 감시하지 않는다.
    #[default]
    Off,
    /// 감시한다.
    Active,
    /// 노드에 다른 IMA 정책이 있어 건드리지 않았다.
    Blocked,
    /// 감시할 수 없는 노드다(RPM이 아님, 커널에 IMA 없음).
    Unsupported,
    /// 읽거나 확인하지 못했다.
    Error,
}

/// 믿는 꾸러미의 것도, 승인한 것도 아닌 실행 파일. 경로는 노드가 보낸 글이다(제어 문자는 이스케이프됨).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UnknownFile {
    pub path: String,
    /// sha256(hex)
    pub sha256: String,
    /// 노드가 처음 본 때(유닉스 ms)
    pub first_seen: i64,
}

/// 모르는 파일이 있는 폴더
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UnknownFolder {
    /// 절대 경로(끝에 `/` 없음, 맨 위는 `/`)
    pub path: String,
    pub count: u64,
}

/// 모르는 파일을 폴더마다의 수와, 폴더마다 하나씩 돌아가며 고른 `limit`개로 만든다: 임시 폴더의 수천 개가 다른 폴더의 몇 개를 밀어내지
/// 않는다. 폴더 안에서는 `files`의 차례를 지킨다.
pub fn spread<T: Copy>(
    files: Vec<T>,
    path: impl Fn(&T) -> &str,
    limit: usize,
) -> (Vec<UnknownFolder>, Vec<T>) {
    let folders = by_folder(files, path);
    let longest = folders.iter().map(|(_, f)| f.len()).max().unwrap_or(0);
    let listed = (0..longest)
        .flat_map(|i| folders.iter().filter_map(move |(_, files)| files.get(i)))
        .copied()
        .take(limit)
        .collect();
    let folders = (folders.into_iter())
        .map(|(path, files)| UnknownFolder {
            path,
            count: files.len() as u64,
        })
        .collect();
    (folders, listed)
}

/// 폴더로 묶는다(많은 것부터, 파일의 차례는 그대로). 파일이 많은 폴더부터 하위 폴더로 나누되, 나누면 [`MAX_UNKNOWN_FOLDERS`]개를 넘는
/// 폴더(`/tmp`처럼 하위 폴더가 많은 것)는 그대로 둔다.
fn by_folder<T>(files: Vec<T>, path: impl Fn(&T) -> &str) -> Vec<(String, Vec<T>)> {
    let mut whole: Vec<(String, Vec<T>)> = Vec::new();
    let mut open = vec![("/".to_string(), files)];
    while let Some(i) = (0..open.len()).max_by_key(|i| open[*i].1.len()) {
        let (folder, files) = open.swap_remove(i);
        let base = format!("{}/", folder.trim_end_matches('/'));
        let child = |f: &T| {
            let (name, _) = path(f).strip_prefix(&base)?.split_once('/')?;
            // 이름이 빈 것(`/memfd:x//y` — 이름은 프로세스가 정한다)은 더 나누지 않는다: 같은 폴더로 끝없이 돌아온다.
            (!name.is_empty()).then(|| format!("{base}{name}"))
        };
        let children: HashSet<Option<String>> = files.iter().map(child).collect();
        let fits = whole.len() + open.len() + children.len() <= MAX_UNKNOWN_FOLDERS;
        if !fits || children.iter().all(Option::is_none) {
            whole.push((folder, files));
            continue;
        }
        let mut parts: BTreeMap<Option<String>, Vec<T>> = BTreeMap::new();
        for f in files {
            parts.entry(child(&f)).or_default().push(f);
        }
        for (name, files) in parts {
            match name {
                Some(name) => open.push((name, files)),
                None => whole.push((folder.clone(), files)),
            }
        }
    }
    whole.retain(|(_, files)| !files.is_empty());
    whole.sort_by(|(a, x), (b, y)| y.len().cmp(&x.len()).then_with(|| a.cmp(b)));
    whole
}

/// 노드의 RPM 서명 키
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RpmKey {
    /// 지문(hex 40자)
    pub fingerprint: String,
    /// 키에 적힌 이름(키를 만든 쪽이 쓴 글)
    pub name: String,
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
    /// 실행 기록 확인(계획 170-2). 감시가 꺼졌거나 승인하지 않은 노드에는 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub exec_log: Option<ExecLogCheck>,
    /// 마지막으로 검증한 quote를 만든 부팅의 id(계획 205). 노드는 이것이 제 부팅과 같을 때만 신뢰를 요구하는 VM을 켠다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub boot_id: Option<String>,
    /// 그 quote에 TPM이 서명한 TPM 재시작 횟수. 부팅의 id는 노드가 스스로 말하므로, id가 그대로인데 이 값이 바뀌면 믿지 않는다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub reset_count: Option<u32>,
    /// 판정이 `trusted`가 아니게 된 때(유닉스 ms). `trusted`면 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub untrusted_since: Option<i64>,
    /// 신뢰된 노드를 요구하는데 이 노드에서 도는 VM(id 순, 계획 205 §5)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub violating: Vec<Uuid>,
}

/// 답이 없거나 TPM을 쓸 수 없는 노드의 VM을 위반으로 보기까지의 시간(재시작·느린 TPM으로 옮기지 않게)
pub const VIOLATION_GRACE_MS: i64 = 10 * 60_000;

impl NodeTrustStatus {
    /// 신뢰를 요구하는 VM이 이 노드에서 도는 것이 위반인지(계획 205 §5)
    pub fn violates(&self, now: i64) -> bool {
        match self.verdict {
            TrustVerdict::Trusted => false,
            TrustVerdict::Untrusted | TrustVerdict::Unapproved => true,
            TrustVerdict::Unavailable | TrustVerdict::Unknown => self
                .untrusted_since
                .is_some_and(|since| now - since >= VIOLATION_GRACE_MS),
        }
    }

    /// 노드를 지금 믿지 못하는 까닭(영어). `boot_id`(노드의 이번 부팅)가 있으면 그 부팅이 만든 quote까지 확인됐어야 한다.
    pub fn doubt(&self, boot_id: Option<&str>) -> Option<String> {
        if self.verdict != TrustVerdict::Trusted {
            return Some(match &self.reason {
                Some(r) => format!("{} ({r})", self.verdict.as_str()),
                None => self.verdict.as_str().to_string(),
            });
        }
        (boot_id.is_some() && self.boot_id.as_deref() != boot_id)
            .then(|| "the leader has not verified this boot yet".into())
    }
}

/// 신뢰된 노드를 요구하는 곳(계획 205 §3)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum TrustRequirement {
    /// VM의 `placement.trusted_host`
    Vm,
    /// 폴더의 `trusted_hosts`(하위의 모든 VM). VM에서 끌 수 없다.
    Folder { id: Uuid, name: String },
    /// 보는 사람이 볼 수 없는 상위 폴더(API의 답에만 쓴다)
    ParentFolder,
}

impl std::fmt::Display for TrustRequirement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Vm => f.write_str("the VM requires a trusted host"),
            Self::Folder { name, .. } => write!(f, "the folder {name:?} requires trusted hosts"),
            Self::ParentFolder => f.write_str("a parent folder requires trusted hosts"),
        }
    }
}

/// 폴더의 요구를 찾는 표
#[derive(Debug, Clone, Default)]
pub struct TrustFolders(BTreeMap<Uuid, (Option<Uuid>, Option<String>)>);

impl TrustFolders {
    pub fn new(folders: &[crate::folder::Folder]) -> Self {
        let row = |f: &crate::folder::Folder| {
            let name = f.spec.trusted_hosts.then(|| f.spec.name.clone());
            (f.id, (f.spec.parent, name))
        };
        // 요구하는 폴더가 없으면 비워 둔다(찾지 않는다).
        if folders.iter().any(|f| f.spec.trusted_hosts) {
            Self(folders.iter().map(row).collect())
        } else {
            Self::default()
        }
    }

    /// VM이 신뢰된 노드를 요구하면 어디에서 온 요구인지. 폴더가 먼저다(VM에서 끌 수 없는 것을 보인다).
    pub fn requirement(&self, vm: &crate::vm::VmSpec) -> Option<TrustRequirement> {
        let own = vm.placement.as_ref().is_some_and(|p| p.trusted_host);
        self.folder(vm.folder)
            .or_else(|| own.then_some(TrustRequirement::Vm))
    }

    /// 폴더 `at`이나 그 상위 폴더가 신뢰된 노드를 요구하면 가장 가까운 것
    pub fn folder(&self, mut at: Option<Uuid>) -> Option<TrustRequirement> {
        for _ in 0..=crate::folder::MAX_FOLDER_DEPTH {
            let Some((id, (parent, name))) = at.and_then(|id| Some((id, self.0.get(&id)?))) else {
                break;
            };
            if let Some(name) = name {
                let name = name.clone();
                return Some(TrustRequirement::Folder { id, name });
            }
            at = *parent;
        }
        None
    }

    /// `vm`이 신뢰된 노드를 요구하면 그 사본(백업, 복제한 VM)에 요구를 적는다. 사본은 폴더 밖에 놓일 수 있어, 폴더의 요구를 잃지 않게 한다.
    pub fn keep(&self, vm: &crate::vm::VmSpec, copy: &mut crate::vm::VmSpec) {
        if self.requirement(vm).is_some() {
            copy.placement.get_or_insert_default().trusted_host = true;
        }
    }
}

/// 리더가 TPM(PCR 10)으로 확인한 노드의 실행 기록(계획 170-2)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ExecLogCheck {
    pub state: ExecLogState,
    /// `verified`가 아닌 까닭(영어)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub reason: Option<String>,
    /// 마지막으로 TPM과 맞은 때(유닉스 ms)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub checked_at: Option<i64>,
    /// 확인한 기록의 줄 수
    pub entries: u64,
    /// 확인한 기록에서 리더가 찾은 모르는 파일의 수
    pub unknown_total: u64,
    /// 그 파일들의 폴더([`MAX_UNKNOWN_FOLDERS`]개까지, 많은 것부터)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub folders: Vec<UnknownFolder>,
    /// 모르는 파일([`MAX_UNKNOWN_FILES`]개까지)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub unknown: Vec<UnknownFile>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ExecLogState {
    /// 기록이 TPM의 PCR 10과 맞는다.
    Verified,
    /// 기록이나 quote가 맞지 않는다 — 기록을 고쳤을 수 있다.
    Mismatch,
    /// 노드가 기록을 보내지 않는다.
    Unanswered,
    /// 커널이 이 TPM에 실행을 재지 않아 확인할 수 없다.
    #[default]
    Unmeasured,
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

    /// 경로는 프로세스가 정할 수 있다(memfd 이름, 컨테이너 안의 파일): 빗금이 겹쳐도 끝나고, 수가 맞는다.
    #[test]
    fn odd_paths_are_grouped_without_looping() {
        let files = [
            "/memfd:x//y (deleted)",
            "//a",
            "/a//b",
            "/a//b/c",
            "/",
            "",
            "relative/x",
            "/opt/tool",
        ];
        let (folders, listed) = spread(files.to_vec(), |p| p, 5);
        assert_eq!(folders.iter().map(|f| f.count).sum::<u64>(), 8);
        assert!(folders.iter().any(|f| f.path == "/memfd:x"), "{folders:?}");
        assert_eq!(listed.len(), 5);
        assert!(
            folders.iter().all(|f| !f.path.contains("//")),
            "{folders:?}"
        );
    }

    /// 계획 205: 폴더의 요구는 하위 VM에 걸리고 VM의 것보다 먼저 보인다. 요구가 없으면 없다.
    #[test]
    fn the_requirement_comes_from_the_nearest_folder_or_the_vm() {
        let id = Uuid::from_u128;
        let folder = |n: u128, parent: Option<u128>, trusted: bool| {
            let mut f: crate::folder::Folder = serde_json::from_value(json!({
                "id": id(n), "name": format!("f{n}"), "labels": {}, "revision": 0,
                "spec": { "name": format!("f{n}"), "kind": "workspace", "trusted_hosts": trusted },
                "status": {},
            }))
            .unwrap();
            f.spec.parent = parent.map(id);
            f
        };
        let minimal = json!({
            "cpu": { "sockets": 1, "cores": 1, "model": "host" }, "memory_mib": 256,
            "firmware": "uefi", "machine": "q35", "disks": [], "nics": [], "power": "stopped",
            "restart": "never", "node": null, "snapshot_schedule": null, "ha": false,
        });
        let vm = |folder: Option<u128>, own: bool| {
            let mut v: crate::vm::VmSpec = serde_json::from_value(minimal.clone()).unwrap();
            v.folder = folder.map(id);
            v.placement = own.then(|| crate::vm::VmPlacement {
                trusted_host: true,
                ..Default::default()
            });
            v
        };
        let folders = TrustFolders::new(&[
            folder(1, None, true),
            folder(2, Some(1), false),
            folder(3, None, false),
        ]);
        let from = |n: u128| {
            let name = format!("f{n}");
            Some(TrustRequirement::Folder { id: id(n), name })
        };
        assert_eq!(folders.requirement(&vm(Some(1), false)), from(1));
        assert_eq!(folders.requirement(&vm(Some(2), true)), from(1));
        assert_eq!(folders.requirement(&vm(Some(3), false)), None);
        assert_eq!(
            folders.requirement(&vm(Some(3), true)),
            Some(TrustRequirement::Vm)
        );
        assert_eq!(folders.requirement(&vm(None, false)), None);
        assert_eq!(folders.folder(Some(id(2))), from(1));
        assert_eq!(folders.folder(Some(id(3))), None);
        // 사본은 폴더의 요구를 제 것으로 가진다.
        for (at, kept) in [(Some(2), true), (Some(3), false)] {
            let mut copy = vm(None, false);
            folders.keep(&vm(at, false), &mut copy);
            assert_eq!(folders.requirement(&copy).is_some(), kept, "{at:?}");
        }
        let none = TrustFolders::default();
        assert_eq!(
            none.requirement(&vm(Some(9), true)),
            Some(TrustRequirement::Vm)
        );
    }

    /// 틀린 증명과 거둔 승인은 바로, 답이 없는 노드는 10분 뒤에 위반이다. 확인된 부팅은 신뢰되고 같은 부팅일 때만.
    #[test]
    fn violations_wait_only_for_missing_answers() {
        let at = |verdict, since: Option<i64>| NodeTrustStatus {
            verdict,
            untrusted_since: since,
            boot_id: Some("b1".into()),
            ..Default::default()
        };
        let now = 100 * 60_000;
        assert!(!at(TrustVerdict::Trusted, None).violates(now));
        assert!(at(TrustVerdict::Untrusted, Some(now)).violates(now));
        assert!(at(TrustVerdict::Unapproved, Some(now)).violates(now));
        for v in [TrustVerdict::Unavailable, TrustVerdict::Unknown] {
            assert!(!at(v, Some(now - VIOLATION_GRACE_MS + 1)).violates(now));
            assert!(at(v, Some(now - VIOLATION_GRACE_MS)).violates(now));
            assert!(!at(v, None).violates(now));
        }
        let ok = at(TrustVerdict::Trusted, None);
        assert_eq!(ok.doubt(Some("b1")), None);
        assert_eq!(ok.doubt(None), None);
        assert!(ok.doubt(Some("b2")).unwrap().contains("this boot"));
        let bad = at(TrustVerdict::Untrusted, Some(1));
        assert_eq!(bad.doubt(Some("b1")).unwrap(), "untrusted");
    }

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

    /// 감시 키는 비면 쓰지 않고, 지문 꼴만 받는다.
    #[test]
    fn exec_watch_keys_are_checked() {
        let key = "fc226859c0860bf0ddb95b085b106c736fedfc85".to_string();
        assert!(check_exec_keys(&[]).is_ok());
        assert!(check_exec_keys(std::slice::from_ref(&key)).is_ok());
        assert!(
            check_exec_keys(&[key.clone(), key.clone()])
                .unwrap_err()
                .contains("twice")
        );
        assert!(check_exec_keys(&[key.to_uppercase()]).is_err());
        assert!(check_exec_keys(&["6fedfc85".into()]).is_err());
        let many: Vec<String> = (0..17).map(|i| format!("{i:040x}")).collect();
        assert!(check_exec_keys(&many).unwrap_err().contains("at most 16"));
        let s = HostTrustSettings {
            exec_watch_keys: vec![key.clone()],
            ..Default::default()
        };
        assert!(!s.is_default());
        assert_eq!(
            serde_json::to_value(&s).unwrap(),
            json!({ "mode": "off", "exec_watch_keys": [key] })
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
            ..Default::default()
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
