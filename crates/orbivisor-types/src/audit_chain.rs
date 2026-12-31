//! 감사 로그의 해시 사슬(계획 127-1). 줄마다 `seq`(1씩 늘어남)·`prev`(앞 줄의 해시, 사슬 첫 줄은 `""`)·`hash`를 둔다.
//!
//! 해시는 **쓴 바이트 그대로**를 덮는다: `hash` 없이 직렬화한 줄 `B`(끝이 `}`)의 SHA-256(소문자 16진)을 `B`의 끝 `}` 앞에
//! `,"hash":"…"`로 붙여 쓴다. 확인은 줄 끝의 `,"hash":"<64자>"}`를 떼어 `}`로 되돌린 바이트를 해시한다 — 다시 직렬화하지
//! 않으므로 뒤 판이 칸을 더해도 옛 확인기가 맞게 확인한다. 확인([`ChainVerifier`])은 API와 서버 없는 CLI가 함께 쓴다.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::audit::AuditEntry;
use crate::audit_sign::{KeyCert, LineSigner, SIGNATURE_LEN, SignError};

/// 감사 로그 파일 이름(회전한 것은 `audit.log.1`, `.2`… — 수가 클수록 오래됨)
pub const LOG_FILE_NAME: &str = "audit.log";
/// 줄 끝의 해시 칸 앞부분
const HASH_PREFIX: &[u8] = b",\"hash\":\"";
/// 해시 칸 전체 길이: `,"hash":"` + 64자 + `"}`
const HASH_SUFFIX_LEN: usize = HASH_PREFIX.len() + 64 + 2;
/// 서명 칸(해시 칸 바로 앞, 계획 151-1) 앞부분
const SIG_PREFIX: &[u8] = b",\"sig\":\"";
/// 서명 칸 전체 길이: `,"sig":"` + 86자 + `"}`
const SIG_SUFFIX_LEN: usize = SIG_PREFIX.len() + SIGNATURE_LEN + 2;
/// 뒤 줄에 서명한 키의 인증서(PEM)를 `detail`에 담은 항목
pub const KEY_NOTICE: &str = "audit.signing-key";
/// 기간 보존(계획 151-3)을 켜거나 바꾼 표시. `detail`은 `days=<일> since_seq=<켠 때의 가장 오래된 줄>`(`days=0`은 끔)
pub const RETENTION_MARK: &str = "audit.retention";
/// 기한이 지나 지운 줄의 기록. `detail`은 `from_seq= to_seq= from= to= reason=age|disk`
pub const EXPIRED: &str = "audit.expired";
/// 시계가 뛴 기록(그 뒤 얼마 동안 기한 지우기를 멈춘다). `detail`은 `expected= now= hold_until=`(유닉스 밀리초)
pub const CLOCK_JUMPED: &str = "audit.clock-jumped";
/// 보고에 담는 문제의 최대 수(넘는 것은 `problem_count`로만 센다)
pub const MAX_PROBLEMS: usize = 50;
/// 줄 하나의 최대 길이. 넘는 줄은 읽을 수 없는 줄로 보고 끝까지 건너뛴다(쓰기는 그런 줄을 만들지 않는다).
pub const MAX_LINE_BYTES: usize = 1 << 20;

/// 바이트의 SHA-256(소문자 16진)
pub fn sha256_hex(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref())
}

/// 항목에 사슬 칸(`seq`·`prev`)을 넣고 해시를 붙인 줄(줄바꿈 없음)을 돌려준다. `entry.hash`도 채운다.
pub fn seal(entry: &mut AuditEntry, seq: u64, prev: String) -> serde_json::Result<String> {
    seal_signed(entry, seq, prev, None)
}

/// [`seal`]과 같고, `signer`가 있으면 해시 앞에 서명 칸(`sig`)을 붙인다. 해시가 서명도 덮으므로 서명을 모르는 옛 확인기도 맞게
/// 확인한다. 서명하지 못하면 서명 없이 적는다(기록을 잃지 않게 — 확인이 `unsigned`로 알린다).
pub fn seal_signed(
    entry: &mut AuditEntry,
    seq: u64,
    prev: String,
    signer: Option<&LineSigner>,
) -> serde_json::Result<String> {
    entry.seq = Some(seq);
    entry.prev = Some(prev);
    entry.hash = None;
    let mut body = serde_json::to_string(entry)?;
    if let Some(sig) = signer.and_then(|s| s.sign(body.as_bytes()).ok()) {
        body = format!("{},\"sig\":\"{sig}\"}}", &body[..body.len() - 1]);
    }
    let hash = sha256_hex(body.as_bytes());
    let line = format!("{},\"hash\":\"{hash}\"}}", &body[..body.len() - 1]);
    entry.hash = Some(hash);
    Ok(line)
}

/// 줄의 사슬 칸만(확인은 다른 칸을 보지 않는다)
#[derive(Deserialize)]
struct Links {
    seq: Option<u64>,
    prev: Option<String>,
    #[serde(default)]
    time: u64,
    #[serde(default)]
    action: String,
}

/// 사슬 줄의 서명 확인에 쓰는 것
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Signed {
    /// 서명이 덮는 바이트와 서명
    pub sig: Option<(Vec<u8>, String)>,
    pub time: u64,
    /// `audit.signing-key` 줄이다.
    pub key_notice: bool,
    pub mark: Option<Mark>,
}

/// 보존에 관한 줄이 말하는 것
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Retention { days: u32, since_seq: u64 },
    Expired { to_seq: u64 },
}

/// `detail`의 `key=값` 수
pub fn detail_number(detail: &str, key: &str) -> Option<u64> {
    detail
        .split(' ')
        .find_map(|kv| kv.strip_prefix(key)?.strip_prefix('='))?
        .parse()
        .ok()
}

fn mark(action: &str, line: &[u8]) -> Option<Mark> {
    if action != RETENTION_MARK && action != EXPIRED {
        return None;
    }
    let detail = line_detail(line)?;
    if action == EXPIRED {
        let to_seq = detail_number(&detail, "to_seq")?;
        return Some(Mark::Expired { to_seq });
    }
    Some(Mark::Retention {
        days: detail_number(&detail, "days")?.try_into().ok()?,
        since_seq: detail_number(&detail, "since_seq")?,
    })
}

fn line_detail(line: &[u8]) -> Option<String> {
    #[derive(Deserialize)]
    struct Detail {
        detail: String,
    }
    Some(serde_json::from_slice::<Detail>(line).ok()?.detail)
}

/// 줄 하나를 가른 것
#[derive(Debug, PartialEq, Eq)]
pub enum ChainLine {
    /// 사슬 줄: 적힌 해시(`hash`)와 바이트로 다시 센 해시가 같은지(`intact`)
    Chained {
        seq: u64,
        prev: String,
        hash: String,
        intact: bool,
        signed: Signed,
    },
    /// 해시 없는 JSON 줄(사슬 전의 옛 줄)
    Unchained,
    /// JSON 객체가 아닌 줄
    Unparsable,
}

/// 줄 하나(끝 줄바꿈 없이)를 가른다.
pub fn classify(line: &[u8]) -> ChainLine {
    let links = serde_json::from_slice::<Links>(line);
    let n = line.len();
    let suffix = n > HASH_SUFFIX_LEN
        && line.ends_with(b"\"}")
        && &line[n - HASH_SUFFIX_LEN..n - HASH_SUFFIX_LEN + HASH_PREFIX.len()] == HASH_PREFIX;
    let hex = &line[n.saturating_sub(66)..n.saturating_sub(2)];
    match links {
        Ok(Links {
            seq: Some(seq),
            prev: Some(prev),
            time,
            action,
        }) if suffix && hex.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) => {
            let mut body = line[..n - HASH_SUFFIX_LEN].to_vec();
            body.push(b'}');
            let hash = String::from_utf8_lossy(hex).into_owned();
            ChainLine::Chained {
                seq,
                prev,
                intact: sha256_hex(&body) == hash,
                hash,
                signed: Signed {
                    sig: split_sig(body),
                    time,
                    key_notice: action == KEY_NOTICE,
                    mark: mark(&action, line),
                },
            }
        }
        Ok(_) => ChainLine::Unchained,
        Err(_) => ChainLine::Unparsable,
    }
}

/// 해시 칸을 뗀 줄에서 서명 칸을 뗀다: 서명이 덮는 바이트와 서명
fn split_sig(mut body: Vec<u8>) -> Option<(Vec<u8>, String)> {
    let at = body.len().checked_sub(SIG_SUFFIX_LEN)?;
    if !body[at..].starts_with(SIG_PREFIX) || !body.ends_with(b"\"}") {
        return None;
    }
    let sig = String::from_utf8(body[at + SIG_PREFIX.len()..body.len() - 2].to_vec()).ok()?;
    body.truncate(at);
    body.push(b'}');
    Some((body, sig))
}

/// 키 알림 줄의 인증서
fn notice_cert(body: &[u8]) -> Option<KeyCert> {
    KeyCert::parse(&line_detail(body)?).ok()
}

/// 파일에서 동작이 `action`인 마지막 줄의 `detail`. 쓰기가 다시 켤 때 같은 알림을 되풀이하지 않으려고 본다.
pub fn last_detail(path: &Path, action: &str) -> io::Result<Option<String>> {
    let LogFile::File(file) = open_log(path)? else {
        return Ok(None);
    };
    let mut last = None;
    for_each_line(file, false, |_, line| {
        if let Some(line) = line
            && line.windows(action.len()).any(|w| w == action.as_bytes())
            && let Ok(e) = serde_json::from_slice::<AuditEntry>(line)
            && e.action == action
        {
            last = e.detail;
        }
        true
    })?;
    Ok(last)
}

/// 서명 확인에 믿는 것
#[derive(Debug, Clone, Default)]
pub struct Trust {
    /// 클러스터 CA. 없으면 서명이 로그 안의 인증서와 맞는지만 본다.
    pub ca_pem: Option<String>,
    /// 교체한 옛 CA들. 교체할 때 노드들이 쓰던 키의 줄만 믿는다.
    pub past: Vec<crate::ca::PastCa>,
    /// 이 로그의 노드. 모르면(바깥 사본) 노드 인증서이기만 하면 된다.
    pub node: Option<Uuid>,
    /// 마지막 키의 지문(감사자가 미리 받은 것)
    pub fingerprint: Option<String>,
    /// 모든 줄의 서명을 본다. 아니면 뒤 서명이 덮는 앞 줄은 건너뛴다.
    pub every_signature: bool,
    /// 서명이 하나도 없으면 문제로 본다.
    pub required: bool,
}

impl Trust {
    /// 때 `at_ms`의 줄에 서명한 키를 믿는지. 옛 CA의 키는 샜을 수 있으므로, 옛 CA의 인증서는 교체 때 남긴 지문의 것이고 교체
    /// 앞의 줄일 때만 받는다.
    fn check(&self, key: &KeyCert, ca_pem: &str, at_ms: u64) -> Result<(), SignError> {
        let trusted = key.trusted(ca_pem, self.node, at_ms).or_else(|e| {
            self.past
                .iter()
                .filter(|p| at_ms / 1000 <= p.until)
                .filter(|p| p.node_certs.iter().any(|f| f == key.fingerprint()))
                .find_map(|p| key.trusted(&p.cert_pem, self.node, at_ms).ok())
                .ok_or(e)
        });
        trusted.map(drop)
    }
}

/// 줄에 서명한 키 하나(키 알림마다)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ChainKey {
    /// 공개 키의 지문 `sha256:<16진수>`
    pub fingerprint: String,
    /// 이 키의 알림 줄 `seq`
    pub from_seq: u64,
    /// 이 클러스터의 CA가 이 노드에 낸 인증서인지. 다른 클러스터에 있던 때의 옛 키는 거짓이고, 뒤의 믿는 서명이 그 줄들을
    /// 덮으므로 문제가 아니다. CA 없이 확인했으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub trusted: Option<bool>,
}

/// 노드가 Raft 노드 상태(`NodeStatus.audit`)에 남기는 닻: 이 노드의 감사 사슬 머리(1분마다, 바뀌었을 때만)와 지난 확인.
/// 다른 노드에 남으므로 그 노드의 root가 로그를 통째로 다시 써도 닻과 어긋난다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AuditAnchor {
    /// 디스크에 쓴(fsync한) 마지막 줄의 `seq`
    pub seq: u64,
    /// 그 줄의 해시
    pub hash: String,
    /// 그때 남은 가장 오래된 사슬 줄의 `seq`(회전으로 바뀐다). 이보다 뒤에서 시작하는 로그는 앞 줄이 지워진 것이다
    /// (닻 뒤에 회전했으면 빼고). 옛 닻에는 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub oldest_seq: Option<u64>,
    /// 이 닻을 적은 때(유닉스 밀리초)
    pub at: u64,
    /// 노드가 자기 로그 전체를 마지막으로 확인한 때(유닉스 밀리초, 켤 때와 1시간마다). 아직 없으면 0
    #[serde(default)]
    pub checked_at: u64,
    /// 마지막 확인에서 사슬이 깨졌으면 그 까닭(경보 `audit_chain_broken`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub broken: Option<String>,
    /// 닻 줄에 서명한 키의 지문(계획 151-1). 모든 노드가 `audit-hardening`을 알릴 때만 쓴다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub key: Option<String>,
    /// 지금 감사 로그를 쓰지 못하면 그때와 까닭(계획 151-2, 경보 `audit_write_failed`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub failing: Option<AuditFailing>,
    /// 기간 보존의 상태(계획 151-3, 경보 `audit_retention_short`). 기간을 정하지 않았으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub retention: Option<AuditRetention>,
}

/// 노드에 남은 감사 로그와 디스크 예상(1시간마다)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AuditRetention {
    /// 남은 가장 오래된 줄의 시각(유닉스 밀리초)
    pub oldest_at: u64,
    /// 감사 로그 파일의 크기 합(바이트)
    pub bytes: u64,
    /// 지난 7일의 속도로 디스크 바닥에 닿기까지 남은 날. 닿지 않을 만큼 넉넉하면(3650일 넘음) 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub days_left: Option<u32>,
    /// 정한 기간을 채우지 못한다: 기한 전에 바닥에 닿을 것이거나 디스크 때문에 일찍 지웠다.
    pub short: bool,
}

/// 감사 로그를 쓰지 못하는 상태
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AuditFailing {
    /// 시작한 때(유닉스 밀리초)
    pub since: u64,
    pub reason: AuditFailReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AuditFailReason {
    /// 파일에 쓰지 못함(디스크가 참, 입출력 오류, 파일을 열지 못함)
    Write,
    /// 디스크까지 내리지(`fsync`) 못함
    Sync,
    /// 쓰기 스레드가 멈춤
    Stopped,
    /// 쓰는 것보다 빨리 쌓여 대기열이 넘침
    Overflow,
    /// 디스크의 빈 자리가 바닥 아래(기간 보존 중)
    Disk,
    /// 노드 설정에서 감사 로그를 끔
    Disabled,
}

impl AuditFailReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Write => "write",
            Self::Sync => "sync",
            Self::Stopped => "stopped",
            Self::Overflow => "overflow",
            Self::Disk => "disk",
            Self::Disabled => "disabled",
        }
    }
}

/// 사슬 문제의 종류
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ChainProblemKind {
    /// 줄 내용이 해시와 맞지 않거나(고침) 앞 줄과의 연결이 어긋남(앞 줄을 바꿔 넣음)
    Modified,
    /// `seq`가 건너뜀 — 줄이 지워짐
    Missing,
    /// `seq`가 거꾸로 감 — 순서가 바뀜
    Reordered,
    /// 사슬 중간의 해시 없는 줄 — 끼워 넣음
    Inserted,
    /// 사슬 중간의 JSON이 아닌 줄
    Unparsable,
    /// 사슬 중간에서 새 사슬이 시작됨(`prev`가 빈 줄) — 앞 기록을 버렸을 수 있음
    Restarted,
    /// 로그가 닻(`NodeStatus.audit`)보다 짧음 — 꼬리를 잘라 냄
    Truncated,
    /// 닻의 `seq` 줄의 해시가 닻과 다름 — 다시 씀
    AnchorMismatch,
    /// 로그 파일 자리에 보통 파일이 아닌 것(심볼릭 링크 등)이 있어 읽지 않음
    NotAFile,
    /// 서명이 줄이나 키 알림의 인증서와 맞지 않음 — 노드 키 없이 다시 씀
    BadSignature,
    /// 서명하던 로그가 서명 없는 줄로 끝나거나, 있어야 할 서명이 없음
    Unsigned,
    /// 마지막에 서명한 키를 믿을 수 없음(다른 CA·노드, 기한 밖, 지문이 다름)
    UnknownKey,
}

/// 확인에 쓰는 닻: 닻 줄(`seq`·해시)과 그때의 가장 오래된 사슬 줄
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainAnchor {
    pub seq: u64,
    pub hash: String,
    pub oldest_seq: Option<u64>,
}

impl From<&AuditAnchor> for ChainAnchor {
    fn from(a: &AuditAnchor) -> Self {
        Self {
            seq: a.seq,
            hash: a.hash.clone(),
            oldest_seq: a.oldest_seq,
        }
    }
}

impl From<(u64, String)> for ChainAnchor {
    fn from((seq, hash): (u64, String)) -> Self {
        Self {
            seq,
            hash,
            oldest_seq: None,
        }
    }
}

/// 사슬 문제 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ChainProblem {
    /// 파일 이름(`audit.log.2`). 닻 문제는 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub file: Option<String>,
    /// 파일 안의 줄 번호(1부터). 닻 문제는 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub line: Option<u64>,
    /// 그 줄의 `seq`(사슬 줄일 때)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub seq: Option<u64>,
    pub kind: ChainProblemKind,
    /// 영어 설명
    pub message: String,
}

/// 사슬 확인 결과
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ChainReport {
    /// 사슬 줄 수
    pub entries: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub first_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub last_seq: Option<u64>,
    /// 마지막 사슬 줄의 해시
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub last_hash: Option<String>,
    /// 사슬 앞의 해시 없는 옛 줄 수(업그레이드 전 기록 — 문제가 아니다)
    pub unchained: u64,
    /// 가장 오래된 줄의 앞 줄이 회전으로 지워짐(정상 — 그 앞은 확인할 수 없다)
    pub starts_after_rotation: bool,
    /// 줄에 서명한 키(오래된 것부터, 같은 키가 이어지면 하나로). 서명을 확인하지 않았으면 비었다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<ChainKey>,
    /// 찾은 문제(앞 [`MAX_PROBLEMS`]개)
    pub problems: Vec<ChainProblem>,
    /// 찾은 문제의 전체 수
    pub problem_count: u64,
}

impl ChainReport {
    /// 문제가 하나라도 있다.
    pub fn broken(&self) -> bool {
        self.problem_count > 0
    }

    /// 경보·감사 항목에 넣을 한 줄 요약
    pub fn summary(&self) -> Option<String> {
        let first = self.problems.first()?;
        let place = match (&first.file, first.line) {
            (Some(f), Some(l)) => format!(" ({f}:{l})"),
            _ => String::new(),
        };
        Some(if self.problem_count > 1 {
            format!(
                "{}{place} and {} more problems",
                first.message,
                self.problem_count - 1
            )
        } else {
            format!("{}{place}", first.message)
        })
    }
}

/// 줄을 오래된 것부터 받아 사슬을 확인한다.
#[derive(Clone)]
pub struct ChainVerifier {
    anchor: Option<ChainAnchor>,
    /// 닻의 `seq` 줄을 같은 해시로 본 파일
    anchor_file: Option<String>,
    /// 마지막으로 읽은(가장 새) 파일
    last_file: String,
    report: ChainReport,
    /// 사슬의 마지막 줄(`seq`, 적힌 해시)
    last: Option<(u64, String)>,
    /// 사슬 시작 전에 본 줄이 있다.
    before_chain: bool,
    signatures: Option<Signatures>,
    /// 가장 새 보존 표시(일수, 켠 때의 가장 오래된 줄)와 지운 기록이 덮는 마지막 줄
    retention: Option<(u32, u64)>,
    expired_to: u64,
    /// 로그의 일부만 본다(떼어 온 파일 하나) — 앞이 없는 것이 정상이다.
    partial: bool,
    cancel: Option<Arc<AtomicBool>>,
}

/// 서명 확인의 상태
#[derive(Clone)]
struct Signatures {
    trust: Trust,
    /// 지금 줄들에 서명하는 키
    key: Option<KeyCert>,
    /// 지금 키를 믿지 못하는 까닭
    distrust: Option<String>,
    /// 아직 확인하지 않은 마지막 서명 줄
    pending: Option<PendingSignature>,
    /// 마지막 사슬 줄에 서명이 있다.
    last_signed: bool,
    /// 서명 줄을 본 적 있다.
    any: bool,
}

#[derive(Clone)]
struct PendingSignature {
    file: String,
    line: u64,
    seq: u64,
    time: u64,
    body: Vec<u8>,
    sig: String,
}

impl ChainVerifier {
    /// `anchor`가 있으면 로그가 그 줄을 같은 해시로 담는지(회전으로 지워졌으면 괜찮다), 그때의 가장 오래된 줄이 남았는지도
    /// 본다.
    pub fn new(anchor: Option<ChainAnchor>) -> Self {
        Self {
            anchor,
            anchor_file: None,
            last_file: String::new(),
            report: ChainReport::default(),
            last: None,
            before_chain: false,
            signatures: None,
            retention: None,
            expired_to: 0,
            partial: false,
            cancel: None,
        }
    }

    /// 참이 되면 읽기를 곧 멈춘다. 그때의 결과는 버려야 한다.
    pub fn cancelled_by(mut self, cancel: Arc<AtomicBool>) -> Self {
        self.cancel = Some(cancel);
        self
    }

    /// 로그의 일부(떼어 온 파일 하나)만 확인한다: 지운 기록 없이 앞이 없어도 문제가 아니다.
    pub fn partial(mut self) -> Self {
        self.partial = true;
        self
    }

    /// 지금까지 본 마지막 줄의 `seq`
    pub fn last_seq(&self) -> Option<u64> {
        self.report.last_seq
    }

    /// 닻을 바꾼다. 닻 줄은 아직 읽지 않은 줄이어야 한다(앞부분을 미리 확인해 둔 확인기를 이어 쓸 때).
    pub fn set_anchor(&mut self, anchor: Option<ChainAnchor>) {
        self.anchor = anchor;
        self.anchor_file = None;
    }

    /// 서명도 확인한다. 사슬이 이어지면 뒤 서명이 앞 줄을 덮으므로 파일마다 마지막 서명과 사슬 문제 바로 앞의 서명만 본다.
    pub fn with_trust(mut self, trust: Trust) -> Self {
        self.signatures = Some(Signatures {
            trust,
            key: None,
            distrust: None,
            pending: None,
            last_signed: false,
            any: false,
        });
        self
    }

    /// 미뤄 둔 마지막 서명을 확인한다.
    fn check_pending(&mut self) {
        let Some(s) = &mut self.signatures else {
            return;
        };
        let Some(p) = s.pending.take() else { return };
        let (kind, m) = match &s.key {
            None => (
                ChainProblemKind::UnknownKey,
                format!(
                    "entry {} is signed but no signing key entry comes before it",
                    p.seq
                ),
            ),
            Some(key) if !key.verify(&p.body, &p.sig) => (
                ChainProblemKind::BadSignature,
                format!(
                    "the signature of entry {} does not match the signing key",
                    p.seq
                ),
            ),
            Some(key) => {
                if s.distrust.is_none()
                    && let Some(ca) = &s.trust.ca_pem
                    && let Err(e) = s.trust.check(key, ca, p.time)
                {
                    s.distrust = Some(e.to_string());
                }
                return;
            }
        };
        self.problem(&p.file, p.line, Some(p.seq), kind, m);
    }

    /// 사슬 줄 하나의 서명을 받아 둔다.
    fn signed_line(&mut self, file: &str, number: u64, seq: u64, intact: bool, line: Signed) {
        let Some(s) = &mut self.signatures else {
            return;
        };
        s.last_signed = line.sig.is_some();
        s.any |= s.last_signed;
        // 고친 줄은 이미 문제로 알렸다.
        let Some((body, sig)) = line.sig.filter(|_| intact) else {
            return;
        };
        let every = s.trust.every_signature;
        let pending = PendingSignature {
            file: file.to_string(),
            line: number,
            seq,
            time: line.time,
            body,
            sig,
        };
        if line.key_notice {
            // 앞 키로 서명한 마지막 줄을 먼저 본다.
            self.check_pending();
            let cert = notice_cert(&pending.body).filter(|c| c.verify(&pending.body, &pending.sig));
            let Some(cert) = cert else {
                let m = format!("the signing key entry {seq} is not signed by the key it names");
                return self.problem(file, number, Some(seq), ChainProblemKind::BadSignature, m);
            };
            let Some(s) = &mut self.signatures else {
                return;
            };
            s.distrust = s
                .trust
                .ca_pem
                .as_ref()
                .and_then(|ca| s.trust.check(&cert, ca, line.time).err())
                .map(|e| e.to_string());
            let key = ChainKey {
                fingerprint: cert.fingerprint().to_string(),
                from_seq: seq,
                trusted: s.trust.ca_pem.is_some().then_some(s.distrust.is_none()),
            };
            s.key = Some(cert);
            let same = self
                .report
                .keys
                .last()
                .is_some_and(|k| k.fingerprint == key.fingerprint && k.trusted == key.trusted);
            if !same {
                self.report.keys.push(key);
            }
            return;
        }
        s.pending = Some(pending);
        if every {
            self.check_pending();
        }
    }

    /// 기간 보존을 켠 뒤에 사라진 앞 줄은 지운 기록(`audit.expired`)이 덮어야 한다.
    fn finish_retention(&mut self) {
        let (Some((days, since)), Some(first)) = (self.retention, self.report.first_seq) else {
            return;
        };
        if days == 0 || self.partial || first <= since || self.expired_to >= first - 1 {
            return;
        }
        let from = since.max(self.expired_to + 1);
        let m = format!(
            "entries {from} to {} were removed without an audit.expired entry",
            first - 1
        );
        self.problem("", 0, Some(first), ChainProblemKind::Missing, m);
    }

    /// 끝의 서명 확인: 마지막 서명, 서명 없는 꼬리, 마지막 키를 믿는지
    fn finish_signatures(&mut self) {
        use ChainProblemKind as K;
        self.check_pending();
        let Some(s) = &self.signatures else { return };
        let last = self.report.last_seq;
        let current = s.key.as_ref().map(|k| k.fingerprint().to_string());
        let pinned = s.trust.fingerprint.as_ref();
        let mut found = Vec::new();
        if s.any && !s.last_signed {
            found.push((
                K::Unsigned,
                "the log ends with entries without a signature".to_string(),
            ));
        } else if !s.any && last.is_some() && (s.trust.required || pinned.is_some()) {
            found.push((K::Unsigned, "the log has no signatures".to_string()));
        }
        if let (Some(key), Some(why)) = (&current, &s.distrust) {
            found.push((
                K::UnknownKey,
                format!("the signing key {key} is not trusted: {why}"),
            ));
        } else if let (Some(key), Some(want)) = (&current, pinned)
            && key != want
        {
            found.push((
                K::UnknownKey,
                format!("the signing key is {key}, not {want}"),
            ));
        }
        if s.distrust.is_some()
            && let Some(k) = self.report.keys.last_mut()
        {
            k.trusted = Some(false);
        }
        for (kind, m) in found {
            self.problem("", 0, last, kind, m);
        }
    }

    fn problem(
        &mut self,
        file: &str,
        line: u64,
        seq: Option<u64>,
        kind: ChainProblemKind,
        message: String,
    ) {
        self.report.problem_count += 1;
        if self.report.problems.len() < MAX_PROBLEMS {
            self.report.problems.push(ChainProblem {
                file: (!file.is_empty()).then(|| file.to_string()),
                line: (line > 0).then_some(line),
                seq,
                kind,
                message,
            });
        }
    }

    /// 파일 `file`의 `number`번째 줄(1부터, 끝 줄바꿈 없이). 빈 줄은 건너뛴다.
    pub fn line(&mut self, file: &str, number: u64, bytes: &[u8]) {
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return;
        }
        self.add(file, number, classify(bytes));
    }

    fn add(&mut self, file: &str, number: u64, line: ChainLine) {
        use ChainProblemKind as K;
        if self.last_file != file || !matches!(line, ChainLine::Chained { intact: true, .. }) {
            self.check_pending();
        }
        file.clone_into(&mut self.last_file);
        let started = self.last.is_some();
        let (seq, prev, hash, intact, signed) = match line {
            ChainLine::Chained {
                seq,
                prev,
                hash,
                intact,
                signed,
            } => (seq, prev, hash, intact, signed),
            // 사슬 전의 옛 줄(망가진 옛 줄도 옛 기록이다)
            ChainLine::Unchained | ChainLine::Unparsable if !started => {
                self.report.unchained += 1;
                self.before_chain = true;
                return;
            }
            ChainLine::Unchained => {
                let m = "an entry without a hash inside the chain".to_string();
                return self.problem(file, number, None, K::Inserted, m);
            }
            ChainLine::Unparsable => {
                let m = "a line that is not an audit entry inside the chain".to_string();
                return self.problem(file, number, None, K::Unparsable, m);
            }
        };
        if !intact {
            let m = format!("entry {seq} does not match its hash");
            self.problem(file, number, Some(seq), K::Modified, m);
        }
        match self.last.take() {
            None if prev.is_empty() => {}
            None if self.before_chain => {
                let m = format!(
                    "entry {seq} follows entries without a hash; the chain start is missing"
                );
                self.problem(file, number, Some(seq), K::Missing, m);
            }
            None => self.report.starts_after_rotation = true,
            Some((last, _)) if prev.is_empty() => {
                let m = format!("a new chain starts at entry {seq} after entry {last}");
                self.check_pending();
                self.problem(file, number, Some(seq), K::Restarted, m);
            }
            Some((last, last_hash)) if prev != last_hash || seq != last + 1 => {
                let (kind, m) = if seq > last + 1 {
                    let gap = seq - last - 1;
                    (
                        K::Missing,
                        format!("{gap} entries missing between entry {last} and entry {seq}"),
                    )
                } else if seq <= last {
                    (
                        K::Reordered,
                        format!("entry {seq} comes after entry {last}"),
                    )
                } else {
                    (
                        K::Modified,
                        format!("entry {seq} does not link to entry {last}"),
                    )
                };
                self.check_pending();
                self.problem(file, number, Some(seq), kind, m);
            }
            Some(_) => {}
        }
        if let Some(a) = &self.anchor
            && a.seq == seq
            && a.hash == hash
        {
            self.anchor_file = Some(file.to_string());
        }
        let r = &mut self.report;
        r.entries += 1;
        r.first_seq.get_or_insert(seq);
        r.last_seq = Some(seq);
        r.last_hash = Some(hash.clone());
        self.last = Some((seq, hash));
        match signed.mark.filter(|_| intact) {
            Some(Mark::Retention { days, since_seq }) => self.retention = Some((days, since_seq)),
            Some(Mark::Expired { to_seq }) => self.expired_to = self.expired_to.max(to_seq),
            None => {}
        }
        self.signed_line(file, number, seq, intact, signed);
    }

    /// 닻과 견주고 결과를 돌려준다.
    pub fn finish(mut self) -> ChainReport {
        self.finish_signatures();
        self.finish_retention();
        if let Some(ChainAnchor {
            seq,
            hash,
            oldest_seq,
        }) = self.anchor.take()
        {
            let first = self.report.first_seq;
            // 닻 줄이 아직 가장 새 파일에 있으면 닻 뒤에 회전하지 않았다 — 그때의 가장 오래된 줄도 남아 있어야 한다.
            let rotated = self.anchor_file.as_ref() != Some(&self.last_file);
            if let (Some(oldest), Some(first)) = (oldest_seq, first)
                && first > oldest
                && !rotated
                && self.expired_to < first - 1
            {
                let m = format!(
                    "entries {oldest} to {} were removed from the start of the log",
                    first - 1
                );
                self.problem("", 0, Some(first), ChainProblemKind::Missing, m);
            }
            match self.report.last_seq {
                Some(last) if last < seq => {
                    let m = format!("the log ends at entry {last} but entry {seq} was anchored");
                    self.problem("", 0, Some(seq), ChainProblemKind::Truncated, m);
                }
                None => {
                    let m = format!("the log has no chained entries but entry {seq} was anchored");
                    self.problem("", 0, Some(seq), ChainProblemKind::Truncated, m);
                }
                // 닻 줄이 회전으로 지워졌으면 확인할 수 없다(정상).
                Some(_) if first.is_some_and(|f| f > seq) => {}
                Some(_) if self.anchor_file.is_none() => {
                    let short = &hash[..hash.len().min(12)];
                    let m = format!("entry {seq} differs from the anchored hash {short}…");
                    self.problem("", 0, Some(seq), ChainProblemKind::AnchorMismatch, m);
                }
                Some(_) => {}
            }
        }
        self.report
    }

    /// 파일 하나를 줄마다 넣는다. `newest`면 끝의 줄바꿈 없는 조각(쓰는 중인 줄)은 건너뛴다.
    pub fn read(&mut self, name: &str, reader: impl Read, newest: bool) -> io::Result<()> {
        if self.last_file != name {
            self.check_pending();
        }
        name.clone_into(&mut self.last_file);
        let cancel = self.cancel.clone();
        for_each_line(reader, newest, |number, line| {
            if cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
                return false;
            }
            match line {
                Some(line) => self.line(name, number, line),
                None => self.add(name, number, ChainLine::Unparsable),
            }
            true
        })
    }
}

/// 줄마다(1부터 센 번호, 끝 줄바꿈 없는 바이트 — [`MAX_LINE_BYTES`]보다 길면 None) `f`를 부른다. `f`가 거짓이면 멈춘다.
/// `newest`면 끝의 줄바꿈 없는 조각(쓰는 중인 줄)은 건너뛴다.
fn for_each_line(
    reader: impl Read,
    newest: bool,
    mut f: impl FnMut(u64, Option<&[u8]>) -> bool,
) -> io::Result<()> {
    let mut reader = BufReader::new(reader);
    let mut buf = Vec::new();
    let mut number = 0;
    loop {
        buf.clear();
        let limit = MAX_LINE_BYTES as u64 + 1;
        if (&mut reader).take(limit).read_until(b'\n', &mut buf)? == 0 {
            return Ok(());
        }
        number += 1;
        let mut complete = buf.last() == Some(&b'\n');
        let too_long = !complete && buf.len() > MAX_LINE_BYTES;
        if too_long {
            complete = skip_line(&mut reader)?;
        }
        if !complete && newest {
            return Ok(());
        }
        let line = (!too_long).then(|| buf.strip_suffix(b"\n").unwrap_or(&buf));
        if !f(number, line) {
            return Ok(());
        }
    }
}

/// 줄 끝(줄바꿈)까지 버린다. 줄바꿈을 만났으면 참
fn skip_line(reader: &mut impl BufRead) -> io::Result<bool> {
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(false);
        }
        if let Some(i) = available.iter().position(|b| *b == b'\n') {
            reader.consume(i + 1);
            return Ok(true);
        }
        let n = available.len();
        reader.consume(n);
    }
}

/// 로그 파일을 연 것
pub enum LogFile {
    File(File),
    /// 없다(회전으로 지워짐).
    Missing,
    /// 보통 파일이 아니다(심볼릭 링크, FIFO 등) — 따라가거나 기다리지 않는다.
    NotAFile,
}

/// 로그 파일을 읽으려고 연다. 심볼릭 링크를 따라가지 않고(`O_NOFOLLOW`) FIFO에서 기다리지 않으며(`O_NONBLOCK`) 보통
/// 파일만 돌려준다.
pub fn open_log(path: &Path) -> io::Result<LogFile> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = match options.open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(LogFile::Missing),
        #[cfg(unix)]
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => return Ok(LogFile::NotAFile),
        Err(e) => return Err(e),
    };
    if !file.metadata()?.is_file() {
        return Ok(LogFile::NotAFile);
    }
    Ok(LogFile::File(file))
}

/// 파일 이름의 회전 번호: `audit.log`는 0, `audit.log.N`은 N(앞에 0이나 부호가 없는 수만). 아니면 None
pub fn log_file_number(name: &str) -> Option<usize> {
    if name == LOG_FILE_NAME {
        return Some(0);
    }
    let n = name.strip_prefix(LOG_FILE_NAME)?.strip_prefix('.')?;
    if n.is_empty() || n.starts_with('0') || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    n.parse::<u32>().ok().map(|n| n as usize)
}

/// 파일들(오래된 것부터)에서 첫 사슬 줄의 `seq`. 읽지 못하는 파일은 건너뛴다.
pub fn first_chained_seq(files: &[PathBuf]) -> Option<u64> {
    for path in files {
        let Ok(LogFile::File(file)) = open_log(path) else {
            continue;
        };
        let mut found = None;
        let read = for_each_line(file, false, |_, line| {
            if let Some(ChainLine::Chained { seq, .. }) = line.map(classify) {
                found = Some(seq);
                return false;
            }
            true
        });
        if read.is_ok() && found.is_some() {
            return found;
        }
    }
    None
}

/// 줄들(오래된 것부터)을 확인한다. 각 줄은 (파일 이름, 줄 번호, 바이트)다.
pub fn verify_lines<'a>(
    lines: impl IntoIterator<Item = (&'a str, u64, &'a [u8])>,
    anchor: Option<ChainAnchor>,
) -> ChainReport {
    let mut v = ChainVerifier::new(anchor);
    for (file, number, bytes) in lines {
        v.line(file, number, bytes);
    }
    v.finish()
}

/// 디렉터리의 감사 로그 파일(`audit.log`, `audit.log.N`)을 오래된 것부터. 지금 파일이 없어도 회전한 것은 돌려준다.
/// 보통 파일이 아닌 것도 돌려준다([`verify_files`]가 문제로 알린다).
pub fn log_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files: Vec<(usize, PathBuf)> = Vec::new();
    for item in std::fs::read_dir(dir)? {
        let item = item?;
        let name = item.file_name();
        let Some(name) = name.to_str() else { continue };
        if let Some(n) = log_file_number(name) {
            files.push((n, item.path()));
        }
    }
    files.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
    Ok(files.into_iter().map(|(_, p)| p).collect())
}

/// 파일들(오래된 것부터)을 확인한다. 마지막 파일의 줄바꿈 없는 끝 조각은 쓰는 중인 줄로 보고 건너뛴다. 보통 파일이 아닌
/// 것은 읽지 않고 문제로 알린다.
pub fn verify_files(files: &[PathBuf], anchor: Option<ChainAnchor>) -> io::Result<ChainReport> {
    verify_files_with(files, ChainVerifier::new(anchor))
}

/// [`verify_files`]와 같고 확인기를 받는다(서명도 보려면 [`ChainVerifier::with_trust`]).
pub fn verify_files_with(files: &[PathBuf], mut v: ChainVerifier) -> io::Result<ChainReport> {
    read_files(files, &mut v, true)?;
    Ok(v.finish())
}

/// 파일들(오래된 것부터)을 확인기에 넣는다. `newest`면 마지막 파일이 지금 쓰는 파일이다.
pub fn read_files(files: &[PathBuf], v: &mut ChainVerifier, newest: bool) -> io::Result<()> {
    for (i, path) in files.iter().enumerate() {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let file = match open_log(path)? {
            LogFile::File(f) => f,
            // 읽는 사이에 회전으로 지워졌다.
            LogFile::Missing => continue,
            LogFile::NotAFile => {
                let m = format!("{name} is not a regular file; it was not read");
                v.problem(&name, 0, None, ChainProblemKind::NotAFile, m);
                continue;
            }
        };
        v.read(&name, file, newest && i + 1 == files.len())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::AuditAuth;
    use crate::audit_sign::testing::ca;

    fn entry(action: &str) -> AuditEntry {
        AuditEntry {
            id: Uuid::now_v7(),
            time: 1_000,
            node: "n1".into(),
            user: Some("alice".into()),
            user_id: None,
            role: None,
            auth: AuditAuth::Session,
            ip: "127.0.0.1".into(),
            method: "POST".into(),
            path: "/vms".into(),
            action: action.into(),
            target: None,
            status: 201,
            duration_ms: 1,
            detail: None,
            outcome: None,
            task: None,
            folders: Vec::new(),
            seq: None,
            prev: None,
            hash: None,
        }
    }

    /// `n`줄짜리 사슬(`seq` `from`부터, 첫 줄의 prev는 `prev`)
    fn chain(from: u64, n: u64, prev: &str) -> Vec<String> {
        let mut prev = prev.to_string();
        (from..from + n)
            .map(|seq| {
                let mut e = entry(&format!("a{seq}"));
                let line = seal(&mut e, seq, prev.clone()).unwrap();
                prev = e.hash.unwrap();
                line
            })
            .collect()
    }

    fn verify(lines: &[String], anchor: Option<(u64, String)>) -> ChainReport {
        verify_lines(
            lines
                .iter()
                .enumerate()
                .map(|(i, l)| ("audit.log", i as u64 + 1, l.as_bytes())),
            anchor.map(Into::into),
        )
    }

    fn kinds(r: &ChainReport) -> Vec<ChainProblemKind> {
        r.problems.iter().map(|p| p.kind).collect()
    }

    fn hash_of(line: &str) -> String {
        match classify(line.as_bytes()) {
            ChainLine::Chained { hash, .. } => hash,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_sealed_line_parses_back_and_hashes_its_bytes() {
        let mut e = entry("x");
        let line = seal(&mut e, 7, "ab".into()).unwrap();
        assert!(line.ends_with(&format!(",\"hash\":\"{}\"}}", e.hash.as_ref().unwrap())));
        let back: AuditEntry = serde_json::from_str(&line).unwrap();
        assert_eq!(back, e);
        assert_eq!(
            classify(line.as_bytes()),
            ChainLine::Chained {
                seq: 7,
                prev: "ab".into(),
                hash: e.hash.clone().unwrap(),
                intact: true,
                signed: Signed {
                    time: 1_000,
                    ..Signed::default()
                }
            }
        );
        // 옛 줄(사슬 칸 없음)은 쓰지 않는다.
        let json = serde_json::to_value(entry("x")).unwrap();
        assert!(
            json.get("seq").is_none() && json.get("prev").is_none() && json.get("hash").is_none()
        );
        assert_eq!(classify(b"{\"id\":1}"), ChainLine::Unchained);
        assert_eq!(classify(b"not json"), ChainLine::Unparsable);
    }

    /// 뒤 판이 더한 칸도 다시 직렬화하지 않으므로 맞다.
    #[test]
    fn unknown_fields_of_a_newer_writer_still_verify() {
        let body = r#"{"seq":1,"prev":"","future":{"b":[1,2]},"z":"가"}"#;
        let hash = sha256_hex(body.as_bytes());
        let line = format!("{},\"hash\":\"{hash}\"}}", &body[..body.len() - 1]);
        let r = verify(&[line], None);
        assert!(!r.broken(), "{r:?}");
        assert_eq!((r.entries, r.first_seq, r.last_seq), (1, Some(1), Some(1)));
    }

    #[test]
    fn an_intact_chain_is_ok() {
        let lines = chain(1, 5, "");
        let r = verify(&lines, Some((3, hash_of(&lines[2]))));
        assert!(!r.broken(), "{r:?}");
        assert_eq!((r.entries, r.first_seq, r.last_seq), (5, Some(1), Some(5)));
        assert_eq!(r.last_hash, Some(hash_of(&lines[4])));
        assert!(!r.starts_after_rotation);
        assert_eq!(r.summary(), None);
    }

    #[test]
    fn an_edited_line_is_modified() {
        let mut lines = chain(1, 4, "");
        lines[1] = lines[1].replace("\"alice\"", "\"mallory\"");
        let r = verify(&lines, None);
        assert_eq!(kinds(&r), [ChainProblemKind::Modified]);
        let p = &r.problems[0];
        assert_eq!(
            (p.file.as_deref(), p.line, p.seq),
            (Some("audit.log"), Some(2), Some(2))
        );
        assert_eq!(
            r.summary().unwrap(),
            "entry 2 does not match its hash (audit.log:2)"
        );
    }

    #[test]
    fn deleted_lines_are_missing() {
        let mut lines = chain(1, 6, "");
        lines.drain(2..4);
        let r = verify(&lines, None);
        assert_eq!(kinds(&r), [ChainProblemKind::Missing]);
        assert_eq!(
            r.problems[0].message,
            "2 entries missing between entry 2 and entry 5"
        );
        assert_eq!(r.problems[0].line, Some(3));
    }

    #[test]
    fn swapped_lines_are_reordered() {
        let mut lines = chain(1, 5, "");
        lines.swap(1, 2);
        let r = verify(&lines, None);
        assert!(kinds(&r).contains(&ChainProblemKind::Reordered), "{r:?}");
    }

    #[test]
    fn an_inserted_line_without_a_hash_and_garbage_are_problems() {
        let mut lines = chain(1, 4, "");
        lines.insert(2, serde_json::to_string(&entry("forged")).unwrap());
        lines.insert(4, "garbage".into());
        let r = verify(&lines, None);
        assert_eq!(
            kinds(&r),
            [ChainProblemKind::Inserted, ChainProblemKind::Unparsable]
        );
        // 가짜 줄을 사슬로 끼워 넣어도(해시를 새로 셈) 다음 줄과 이어지지 않는다.
        let mut lines = chain(1, 3, "");
        let mut fake = entry("forged");
        let fake = seal(&mut fake, 2, hash_of(&lines[0])).unwrap();
        lines.insert(1, fake);
        let r = verify(&lines, None);
        assert_eq!(kinds(&r), [ChainProblemKind::Reordered]);
    }

    #[test]
    fn a_shortened_log_is_truncated_against_the_anchor() {
        let lines = chain(1, 5, "");
        let anchor = Some((5, hash_of(&lines[4])));
        let r = verify(&lines[..3], anchor.clone());
        assert_eq!(kinds(&r), [ChainProblemKind::Truncated]);
        assert_eq!(r.problems[0].file, None);
        assert_eq!(
            r.problems[0].message,
            "the log ends at entry 3 but entry 5 was anchored"
        );
        assert_eq!(
            kinds(&verify(&[], anchor.clone())),
            [ChainProblemKind::Truncated]
        );
        // 꼬리를 자르고 새 줄로 다시 채워도(해시를 모두 새로 셈) 닻의 해시와 어긋난다.
        let mut fixed = lines[..3].to_vec();
        let mut prev = hash_of(&lines[2]);
        for seq in 4..=6 {
            let mut e = entry(&format!("b{seq}"));
            fixed.push(seal(&mut e, seq, prev).unwrap());
            prev = e.hash.unwrap();
        }
        assert_eq!(
            kinds(&verify(&fixed, anchor)),
            [ChainProblemKind::AnchorMismatch]
        );
    }

    #[test]
    fn a_rotated_start_is_normal_but_a_start_after_old_lines_is_not() {
        let lines = chain(1, 6, "");
        // 앞 두 줄이 든 파일이 회전으로 지워졌다. 닻이 지워진 줄이어도 괜찮다.
        let r = verify(&lines[2..], Some((1, hash_of(&lines[0]))));
        assert!(!r.broken(), "{r:?}");
        assert!(r.starts_after_rotation);
        assert_eq!(r.first_seq, Some(3));
        // 옛 줄 뒤에 사슬이 처음부터(prev "") 시작하면 정상이고 옛 줄은 센다.
        let legacy = serde_json::to_string(&entry("old")).unwrap();
        let mut with_legacy = vec![legacy.clone(), "broken old line".into(), legacy.clone()];
        with_legacy.extend(lines.iter().cloned());
        let r = verify(&with_legacy, None);
        assert!(!r.broken() && !r.starts_after_rotation, "{r:?}");
        assert_eq!((r.unchained, r.entries), (3, 6));
        // 옛 줄 뒤에 사슬 중간부터 시작하면 사슬의 앞이 지워졌다.
        let mut cut = vec![legacy];
        cut.extend(lines[2..].iter().cloned());
        assert_eq!(kinds(&verify(&cut, None)), [ChainProblemKind::Missing]);
    }

    #[test]
    fn a_new_chain_in_the_middle_is_restarted() {
        let mut lines = chain(1, 3, "");
        lines.extend(chain(1, 2, ""));
        assert_eq!(kinds(&verify(&lines, None)), [ChainProblemKind::Restarted]);
    }

    #[test]
    fn problems_are_capped_but_counted() {
        let mut lines = chain(1, 2, "");
        lines.extend((0..80).map(|_| "x".to_string()));
        let r = verify(&lines, None);
        assert_eq!((r.problems.len(), r.problem_count), (MAX_PROBLEMS, 80));
        assert!(r.summary().unwrap().ends_with("and 79 more problems"));
    }

    #[test]
    fn files_are_read_oldest_first_and_a_partial_tail_is_skipped() {
        let tmp = std::env::temp_dir().join(format!("opl-chain-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&tmp).unwrap();
        let lines = chain(1, 7, "");
        let text = |l: &[String]| l.iter().map(|l| format!("{l}\n")).collect::<String>();
        std::fs::write(tmp.join("audit.log.10"), text(&lines[..2])).unwrap();
        std::fs::write(tmp.join("audit.log.2"), text(&lines[2..4])).unwrap();
        std::fs::write(tmp.join("audit.log.1"), text(&lines[4..6])).unwrap();
        // 지금 파일 끝은 쓰는 중인 조각이다.
        std::fs::write(tmp.join("audit.log"), format!("{}\n{{\"seq\":8,", lines[6])).unwrap();
        std::fs::write(tmp.join("other.txt"), "x").unwrap();
        let files = log_files(&tmp).unwrap();
        let names: Vec<_> = files
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap().to_string())
            .collect();
        assert_eq!(
            names,
            ["audit.log.10", "audit.log.2", "audit.log.1", "audit.log"]
        );
        let r = verify_files(&files, Some((7, hash_of(&lines[6])).into())).unwrap();
        assert!(!r.broken(), "{r:?}");
        assert_eq!(r.entries, 7);
        // 오래된 파일의 같은 조각은 문제다.
        std::fs::write(
            tmp.join("audit.log.1"),
            format!("{}\n{}\n{{\"seq\":", lines[4], lines[5]),
        )
        .unwrap();
        let r = verify_files(&files, None).unwrap();
        assert_eq!(kinds(&r), [ChainProblemKind::Unparsable]);
        assert_eq!(r.problems[0].file.as_deref(), Some("audit.log.1"));
        assert_eq!(r.problems[0].line, Some(3));
        std::fs::remove_dir_all(&tmp).unwrap();
    }
    fn anchor(lines: &[String], seq: u64, oldest: u64) -> Option<ChainAnchor> {
        Some(ChainAnchor {
            seq,
            hash: hash_of(&lines[seq as usize - 1]),
            oldest_seq: Some(oldest),
        })
    }

    fn verify_in(files: &[(&str, &[String])], anchor: Option<ChainAnchor>) -> ChainReport {
        let mut v = ChainVerifier::new(anchor);
        for (i, (name, lines)) in files.iter().enumerate() {
            let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
            v.read(name, text.as_bytes(), i + 1 == files.len()).unwrap();
        }
        v.finish()
    }

    /// 가장 오래된 파일의 앞 줄을 지우거나 로그를 통째로 비워도(쓰기가 이어서 N+1부터 씀) 닻의 가장 오래된 줄과 어긋난다.
    #[test]
    fn removing_the_start_of_the_log_is_found_against_the_anchor() {
        let lines = chain(1, 8, "");
        // 회전 없이 앞 세 줄을 지움
        let r = verify_in(&[("audit.log", &lines[3..])], anchor(&lines, 8, 1));
        assert_eq!(kinds(&r), [ChainProblemKind::Missing], "{r:?}");
        assert_eq!(
            r.problems[0].message,
            "entries 1 to 3 were removed from the start of the log"
        );
        // 두 파일 중 오래된 파일의 앞 줄을 지움(닻 줄은 지금 파일에)
        let r = verify_in(
            &[("audit.log.1", &lines[2..4]), ("audit.log", &lines[4..])],
            anchor(&lines, 7, 1),
        );
        assert_eq!(kinds(&r), [ChainProblemKind::Missing], "{r:?}");
        // 통째로 비운 뒤 쓰기가 이어 씀: 다음 닻(가장 오래된 줄 1)과 어긋난다.
        let r = verify_in(&[("audit.log", &lines[6..])], anchor(&lines, 8, 1));
        assert_eq!(kinds(&r), [ChainProblemKind::Missing], "{r:?}");
        // 닻 뒤에 회전했으면(닻 줄이 오래된 파일로 밀림) 앞 파일이 지워진 것은 정상이다.
        let r = verify_in(
            &[("audit.log.1", &lines[3..6]), ("audit.log", &lines[6..])],
            anchor(&lines, 5, 1),
        );
        assert!(!r.broken() && r.starts_after_rotation, "{r:?}");
        // 옛 닻(가장 오래된 줄 없음)은 보지 않는다.
        let r = verify_in(
            &[("audit.log", &lines[3..])],
            Some((8, hash_of(&lines[7])).into()),
        );
        assert!(!r.broken(), "{r:?}");
        // 닻 칸이 없던 옛 JSON도 읽는다.
        let old: AuditAnchor =
            serde_json::from_str(r#"{"seq":3,"hash":"ab","at":1,"checked_at":2}"#).unwrap();
        assert_eq!(old.oldest_seq, None);
    }

    /// `signers`마다 키 알림 하나와 줄 둘. `seq`와 사슬은 이어진다.
    fn signed_chain(signers: &[&LineSigner]) -> Vec<String> {
        let (mut prev, mut seq, mut out) = (String::new(), 0, Vec::new());
        for s in signers {
            for i in 0..3 {
                let mut e = entry(if i == 0 { KEY_NOTICE } else { "x" });
                e.detail = (i == 0).then(|| s.cert_pem().to_string());
                seq += 1;
                out.push(seal_signed(&mut e, seq, prev, Some(s)).unwrap());
                prev = e.hash.unwrap();
            }
        }
        out
    }

    fn trusted(lines: &[String], trust: Trust) -> ChainReport {
        let mut v = ChainVerifier::new(None).with_trust(trust);
        for (i, l) in lines.iter().enumerate() {
            v.line("audit.log", i as u64 + 1, l.as_bytes());
        }
        v.finish()
    }

    fn trust(ca: &str, node: Uuid) -> Trust {
        Trust {
            ca_pem: Some(ca.to_string()),
            node: Some(node),
            required: true,
            ..Trust::default()
        }
    }

    /// 계획 127의 규칙(끝 해시 칸을 떼고 `}`를 붙여 해시)을 그대로 옮긴 옛 확인기도 서명 줄을 맞게 본다.
    #[test]
    fn old_verifier_accepts_a_signed_line() {
        let s = ca().node(Uuid::now_v7(), 0, 100, None);
        for line in signed_chain(&[&s]) {
            let (body, tail) = line.split_at(line.len() - 75);
            let hash = tail.strip_prefix(",\"hash\":\"").unwrap();
            assert_eq!(sha256_hex(format!("{body}}}").as_bytes()), hash[..64]);
            assert!(body.ends_with('"') && body.contains(",\"sig\":\""));
        }
        assert!(!verify(&signed_chain(&[&s]), None).broken());
    }

    #[test]
    fn a_log_signed_by_this_node_is_ok() {
        let (ca, node) = (ca(), Uuid::now_v7());
        let s = ca.node(node, 0, 100, None);
        let lines = signed_chain(&[&s, &s]);
        for every_signature in [false, true] {
            let t = Trust {
                fingerprint: Some(s.fingerprint().into()),
                every_signature,
                ..trust(&ca.pem, node)
            };
            let r = trusted(&lines, t);
            assert!(!r.broken(), "{r:?}");
            assert_eq!(
                r.keys,
                [ChainKey {
                    fingerprint: s.fingerprint().into(),
                    from_seq: 1,
                    trusted: Some(true)
                }]
            );
        }
    }

    /// 노드 키 없이 고치고 해시를 모두 새로 세도 서명은 만들지 못한다.
    #[test]
    fn an_edited_signed_line_with_a_new_hash_is_bad_signature() {
        let (ca, node) = (ca(), Uuid::now_v7());
        let mut lines = signed_chain(&[&ca.node(node, 0, 100, None)]);
        let old = lines[2].replace("alice", "mallory");
        let body = format!("{}}}", &old[..old.len() - 75]);
        lines[2] = format!(
            "{},\"hash\":\"{}\"}}",
            &body[..body.len() - 1],
            sha256_hex(body.as_bytes())
        );
        assert!(!verify(&lines, None).broken());
        let r = trusted(&lines, trust(&ca.pem, node));
        assert_eq!(kinds(&r), [ChainProblemKind::BadSignature], "{r:?}");
        assert_eq!(r.problems[0].line, Some(3));
    }

    #[test]
    fn a_line_signed_by_another_nodes_key_is_unknown_key() {
        let (ca1, node) = (ca(), Uuid::now_v7());
        let mine = ca1.node(node, 0, 100, None);
        for other in [
            ca1.node(Uuid::now_v7(), 0, 100, None),
            ca().node(node, 0, 100, None),
        ] {
            let r = trusted(&signed_chain(&[&mine, &other]), trust(&ca1.pem, node));
            assert_eq!(kinds(&r), [ChainProblemKind::UnknownKey], "{r:?}");
        }
        // 지문을 미리 아는 감사자는 CA가 낸 다른 키도 찾는다(어느 노드의 root든 CA 키로 인증서를 만들 수 있다).
        let again = ca1.node(node, 0, 100, None);
        let t = Trust {
            fingerprint: Some(mine.fingerprint().into()),
            ..trust(&ca1.pem, node)
        };
        let r = trusted(&signed_chain(&[&mine, &again]), t);
        assert_eq!(kinds(&r), [ChainProblemKind::UnknownKey], "{r:?}");
    }

    /// CA를 교체한 뒤에도 옛 줄은 맞다. 옛 CA의 키를 가진 사람이 만든 다른 인증서나 교체 뒤의 줄은 믿지 않는다.
    #[test]
    fn lines_from_before_a_ca_rotation_need_a_kept_key() {
        let (old, new, node) = (ca(), ca(), Uuid::now_v7());
        let mine = old.node(node, 0, 100, None);
        let past = |keys: &[&LineSigner], until: u64| crate::ca::PastCa {
            cert_pem: old.pem.clone(),
            node_certs: keys.iter().map(|k| k.fingerprint().to_string()).collect(),
            until,
        };
        let lines = signed_chain(&[&mine]);
        for (past, broken) in [
            (vec![past(&[&mine], 50)], false),
            (vec![], true),
            (vec![past(&[&old.node(node, 0, 100, None)], 50)], true),
            (vec![past(&[&mine], 0)], true),
        ] {
            let t = Trust {
                past,
                ..trust(&new.pem, node)
            };
            let r = trusted(&lines, t);
            assert_eq!(r.broken(), broken, "{r:?}");
        }
        // 교체하는 동안은 둘 다 믿는다.
        let both = format!("{}{}", old.pem, new.pem);
        assert!(!trusted(&lines, trust(&both, node)).broken());
    }

    /// 줄의 시각은 1초다. 지금은 끝난 인증서여도 그때 유효했으면 맞다.
    #[test]
    fn an_expired_cert_is_fine_for_lines_written_while_valid() {
        let (ca, node) = (ca(), Uuid::now_v7());
        let r = trusted(
            &signed_chain(&[&ca.node(node, 0, 5, None)]),
            trust(&ca.pem, node),
        );
        assert!(!r.broken(), "{r:?}");
        let r = trusted(
            &signed_chain(&[&ca.node(node, 5, 9, None)]),
            trust(&ca.pem, node),
        );
        assert_eq!(kinds(&r), [ChainProblemKind::UnknownKey], "{r:?}");
    }

    /// 다른 클러스터에서 쓰던 로그가 남은 채 합류한 노드: 옛 키는 보이기만 한다.
    #[test]
    fn a_rejoined_node_with_a_new_key_and_ca_has_no_problem_and_an_untrusted_old_key() {
        let (old, new, node) = (ca(), ca(), Uuid::now_v7());
        let lines = signed_chain(&[&old.node(node, 0, 100, None), &new.node(node, 0, 100, None)]);
        let r = trusted(&lines, trust(&new.pem, node));
        assert!(!r.broken(), "{r:?}");
        assert_eq!(
            r.keys
                .iter()
                .map(|k| (k.from_seq, k.trusted))
                .collect::<Vec<_>>(),
            [(1, Some(false)), (4, Some(true))]
        );
    }

    /// 옛 판으로 내렸다가 다시 올린 노드의 서명 없는 줄은 뒤 서명이 덮는다. 끝이 서명 없는 줄이면 덮는 것이 없다.
    #[test]
    fn unsigned_middle_lines_are_covered_but_an_unsigned_tail_is_unsigned() {
        let (ca, node) = (ca(), Uuid::now_v7());
        let s = ca.node(node, 0, 100, None);
        let mut lines = signed_chain(&[&s]);
        let mut e = entry("old build");
        lines.push(seal(&mut e, 4, hash_of(&lines[2])).unwrap());
        let r = trusted(&lines, trust(&ca.pem, node));
        assert_eq!(kinds(&r), [ChainProblemKind::Unsigned], "{r:?}");
        let mut back = entry("new build");
        lines.push(seal_signed(&mut back, 5, e.hash.unwrap(), Some(&s)).unwrap());
        let r = trusted(&lines, trust(&ca.pem, node));
        assert!(!r.broken(), "{r:?}");
        // 서명이 있어야 하는데 하나도 없는 로그
        let r = trusted(&chain(1, 2, ""), trust(&ca.pem, node));
        assert_eq!(kinds(&r), [ChainProblemKind::Unsigned], "{r:?}");
    }

    #[test]
    fn a_key_notice_with_a_bad_certificate_is_refused() {
        let (ca, node) = (ca(), Uuid::now_v7());
        let s = ca.node(node, 0, 100, None);
        for detail in [
            "junk".to_string(),
            "x".repeat(crate::audit_sign::MAX_CERT_PEM + 1),
        ] {
            let mut e = entry(KEY_NOTICE);
            e.detail = Some(detail);
            let line = seal_signed(&mut e, 1, String::new(), Some(&s)).unwrap();
            let r = trusted(&[line], trust(&ca.pem, node));
            assert_eq!(kinds(&r), [ChainProblemKind::BadSignature], "{r:?}");
        }
    }

    /// 줄마다 (동작, detail)로 만든 사슬
    fn marked(rows: &[(&str, &str)]) -> Vec<String> {
        let mut prev = String::new();
        rows.iter()
            .zip(1..)
            .map(|((action, detail), seq)| {
                let mut e = entry(action);
                e.detail = Some(detail.to_string());
                let line = seal(&mut e, seq, prev.clone()).unwrap();
                prev = e.hash.unwrap();
                line
            })
            .collect()
    }

    #[test]
    fn a_removed_file_without_expired_is_missing() {
        let mut rows = vec![("x", ""); 10];
        rows[3] = (RETENTION_MARK, "days=365 since_seq=1");
        let lines = marked(&rows);
        assert!(!verify(&lines, None).broken());
        let r = verify(&lines[2..], None);
        assert_eq!(kinds(&r), [ChainProblemKind::Missing], "{r:?}");
        assert_eq!(
            r.problems[0].message,
            "entries 1 to 2 were removed without an audit.expired entry"
        );
        // 떼어 온 파일 하나는 앞이 없는 것이 정상이다.
        let mut v = ChainVerifier::new(None).partial();
        for (i, l) in lines[2..].iter().enumerate() {
            v.line("audit.log.3", i as u64 + 1, l.as_bytes());
        }
        assert!(!v.finish().broken());
        // 지운 기록이 덮는 만큼만 된다.
        rows[8] = (EXPIRED, "from_seq=1 to_seq=2 from=0 to=1 reason=age");
        let lines = marked(&rows);
        assert!(!verify(&lines[2..], None).broken());
        assert_eq!(
            kinds(&verify(&lines[3..], None)),
            [ChainProblemKind::Missing]
        );
        // 켜기 전에 크기로 지워진 줄은 보지 않고, 끈 뒤도 그렇다.
        rows[8] = ("x", "");
        rows[3].1 = "days=365 since_seq=3";
        assert!(!verify(&marked(&rows)[2..], None).broken());
        rows[3].1 = "days=0 since_seq=1";
        assert!(!verify(&marked(&rows)[2..], None).broken());
    }

    #[test]
    fn a_too_long_line_is_unparsable_and_skipped() {
        let lines = chain(1, 3, "");
        let long = format!("{{\"x\":\"{}\"}}", "a".repeat(MAX_LINE_BYTES));
        let text = format!("{}\n{long}\n{}\n{}\n", lines[0], lines[1], lines[2]);
        let mut v = ChainVerifier::new(None);
        v.read("audit.log", text.as_bytes(), true).unwrap();
        let r = v.finish();
        assert_eq!(kinds(&r), [ChainProblemKind::Unparsable], "{r:?}");
        assert_eq!((r.problems[0].line, r.entries), (Some(2), 3));
    }

    #[test]
    fn only_canonical_file_numbers_count() {
        assert_eq!(log_file_number("audit.log"), Some(0));
        assert_eq!(log_file_number("audit.log.12"), Some(12));
        for bad in [
            "audit.log.+1",
            "audit.log.01",
            "audit.log.0",
            "audit.log.",
            "audit.log1",
            "audit.log.1a",
        ] {
            assert_eq!(log_file_number(bad), None, "{bad}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_in_place_of_a_log_file_is_reported_not_followed() {
        let tmp = std::env::temp_dir().join(format!("opl-chain-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&tmp).unwrap();
        let lines = chain(1, 2, "");
        std::fs::write(
            tmp.join("audit.log"),
            format!("{}\n{}\n", lines[0], lines[1]),
        )
        .unwrap();
        std::fs::write(tmp.join("elsewhere"), "secret\n").unwrap();
        std::os::unix::fs::symlink(tmp.join("elsewhere"), tmp.join("audit.log.1")).unwrap();
        let files = log_files(&tmp).unwrap();
        assert_eq!(files.len(), 2);
        let r = verify_files(&files, None).unwrap();
        assert_eq!(kinds(&r), [ChainProblemKind::NotAFile], "{r:?}");
        assert_eq!(r.problems[0].file.as_deref(), Some("audit.log.1"));
        assert_eq!(r.entries, 2);
        assert_eq!(first_chained_seq(&files), Some(1));
        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
