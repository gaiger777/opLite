//! 공개 백업 API(계획 113 §4~§6): 바깥 백업 소프트웨어가 VM 디스크를 스냅샷 시점으로 전체·증분(바뀐 블록) 읽고, 끝낼 때
//! 다음 증분의 시작점(체크포인트)을 받고, 볼륨에 되돌려 쓰는 세션의 타입.
//!
//! - 세션 = Task `backup-api-session`(id가 세션 id). 읽기는 대상 VM, 쓰기는 대상 볼륨.
//! - 체크포인트 = 성공으로 끝낸 읽기 세션의 id. 그 시점 뒤 바뀐 곳을 따라가는 dirty bitmap [`checkpoint_name`]이 VM 디스크에
//!   남는다(VM마다 마지막 하나만).
//! - 티켓 = 세션을 열 때 한 번 보이는 무작위 값. Raft에는 SHA-256([`ticket_digest`])만 Task op에 간다.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::backup::BITMAP_PREFIX;
use crate::snapshot::Consistency;

/// 기능 표시(옛 노드는 새 Task를 풀지 못한다)
pub use crate::node::BACKUP_API;

/// 리스 기본값·한계(초)
pub const LEASE_DEFAULT_S: u32 = 600;
pub const LEASE_MIN_S: u32 = 60;
pub const LEASE_MAX_S: u32 = 3600;
/// 세션 하나의 최대 길이(초)
pub const SESSION_MAX_S: u64 = 24 * 3600;
/// 데이터 요청 하나의 최대 바이트(읽기 Range·쓰기 본문)
pub const MAX_TRANSFER: u64 = 64 << 20;
/// 구역 질의 한 쪽이 덮는 디스크 길이
pub const EXTENT_PAGE: u64 = 1 << 30;
/// 해시 하나가 덮는 길이(1 MiB)
pub const HASH_CHUNK: u32 = 1 << 20;
/// 해시 질의 한 쪽이 덮는 디스크 길이
pub const HASH_PAGE: u64 = 256 << 20;
/// 펌웨어 상태의 이름(`GET /backup-data/{id}/firmware/{kind}`)
pub const FIRMWARE_UEFI_VARS: &str = "uefi-vars";
pub const FIRMWARE_TPM: &str = "tpm";
/// 펌웨어 상태와 함께 주는 VM 설정(JSON). cloud-init의 비밀번호 해시와 user-data를 가리지 않는다: 되살린 VM이 그대로 쓴다.
pub const FIRMWARE_VM_SPEC: &str = "vm-spec";
/// 데이터 평면 티켓 헤더
pub const TICKET_HEADER: &str = "x-backup-ticket";

/// 세션 Task의 레이블: 끝 결과(`committed`·`aborted`) — 세션 Task가 끝나기 직전에 적는다
pub const LABEL_RESULT: &str = "backup-api.result";
/// 세션 Task의 레이블: 남긴 체크포인트(uuid)
pub const LABEL_CHECKPOINT: &str = "backup-api.checkpoint";
/// 세션 Task의 레이블: 닫기 요청. 제어 평면은 `abort`를, 디스크를 바꾸는 Task는 그 까닭을 적는다.
pub const LABEL_CLOSE: &str = "backup-api.close";
/// 세션 Task의 레이블: 스냅샷으로 읽고 있는 볼륨 id들(쉼표로 이음, 계획 196)
pub const LABEL_DISKS: &str = "backup-api.disks";

/// 세션 종류
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SessionMode {
    /// VM 디스크 읽기(백업)
    Read,
    /// 볼륨 쓰기(복원)
    Write,
}

/// 세션 상태(제어 평면이 Task에서 셈한다)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SessionState {
    /// 디스크를 여는 중(데이터 평면 409 `session_not_ready`)
    Starting,
    /// 읽고 쓸 수 있다
    Ready,
    /// 닫는 중
    Closing,
    /// 성공으로 끝남(읽기면 체크포인트가 있을 수 있다)
    Committed,
    /// 체크포인트 없이 닫힘
    Aborted,
    /// 실패(리스 만료·디스크 오류·노드 재시작)
    Failed,
}

/// 읽기 세션 열기 본문
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct OpenBackupSession {
    /// 앞 세션이 남긴 체크포인트(세션 id). 있으면 그 뒤 바뀐 곳을 묻는 증분 세션이다(없어졌으면 전체 — `full_reason`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub since: Option<Uuid>,
    /// 시점을 잡을 때 게스트 파일 시스템을 얼린다(게스트 에이전트, 기본 true — 얼리지 못하면 경고만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub quiesce: Option<bool>,
    /// 리스(초, 60~3600, 기본 600): 이만큼 데이터 요청이 없으면 세션이 만료된다
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub lease_s: Option<u32>,
    /// 백업 사슬의 이름(`[a-z0-9-]` 1~32자, 계획 196). 체크포인트는 사슬마다 하나라, 이름이 다른 백업 제품끼리 서로의
    /// 체크포인트를 지우지 않는다. VM마다 4개까지. 없으면 기본 사슬이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub chain: Option<String>,
    /// 펌웨어 상태(UEFI 변수, TPM)와 VM 설정도 받는다(계획 196). TPM 상태에는 게스트가 봉인한 비밀이 있으므로 달라고 할 때만 읽는다.
    /// 읽지 못하면 세션이 실패한다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub firmware: bool,
}

/// 복원(쓰기) 세션 열기 본문
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct OpenRestoreSession {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub lease_s: Option<u32>,
}

/// 리스 값을 고른다(없으면 기본, 범위 밖이면 `Err`)
pub fn lease(given: Option<u32>) -> Result<u32, String> {
    match given {
        None => Ok(LEASE_DEFAULT_S),
        Some(s) if (LEASE_MIN_S..=LEASE_MAX_S).contains(&s) => Ok(s),
        Some(s) => Err(format!(
            "lease_s {s} is out of range ({LEASE_MIN_S}..={LEASE_MAX_S})"
        )),
    }
}

/// 세션을 연 답(202). `ticket`은 이 답에서 한 번만 보인다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SessionOpened {
    pub id: Uuid,
    pub mode: SessionMode,
    /// 대상(읽기는 VM, 쓰기는 볼륨) id
    pub target: Uuid,
    /// 세션 노드
    pub node: Uuid,
    /// 데이터 평면의 주소(`https://<세션 노드>/api/v1/backup-data/<id>`)
    pub data_url: String,
    /// 데이터 평면 요청의 `X-Backup-Ticket` 값
    pub ticket: String,
    pub lease_s: u32,
    /// 이 VM에 열린 랜섬웨어 사건이 있으면(계획 203), 이 시각(유닉스 초) 뒤의 복구 지점은 믿지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub distrust_after: Option<u64>,
}

/// 제어 평면의 세션 보기
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SessionView {
    pub id: Uuid,
    pub mode: SessionMode,
    pub target: Uuid,
    /// 연 때의 대상 이름
    pub target_name: String,
    pub node: Uuid,
    pub data_url: String,
    pub state: SessionState,
    /// 성공으로 끝난 읽기 세션이 남긴 체크포인트(다음 세션의 `since`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub checkpoint: Option<Uuid>,
    /// 실패 까닭이나 경고
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub error: Option<String>,
    /// 백업 사슬의 이름(기본 사슬이면 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub chain: Option<String>,
    /// 연 사용자 id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub opened_by: Option<Uuid>,
}

/// 데이터 평면의 디스크 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DataDisk {
    /// 디스크 차례(VM 스펙의 디스크 차례)
    pub index: usize,
    /// 볼륨 이름
    pub volume: String,
    /// 볼륨 id
    pub volume_id: Uuid,
    /// 가상 크기(바이트)
    pub size: u64,
    /// 볼륨이 암호화되어 있다(계획 196). 읽는 내용은 풀린 것이다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub encrypted: bool,
}

/// 데이터 평면의 세션 정보(`GET /backup-data/{id}`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DataInfo {
    pub id: Uuid,
    pub mode: SessionMode,
    pub state: SessionState,
    /// 바뀐 구역(`kind=changed`)을 물을 수 있다
    pub incremental: bool,
    /// 증분을 바랐는데 전체가 된 까닭(체크포인트가 없어짐, 꺼진 VM)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub full_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub since: Option<Uuid>,
    /// 성공으로 끝내면 남을 체크포인트(실행 중인 VM의 읽기 세션만 — 꺼진 VM·쓰기는 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub checkpoint: Option<Uuid>,
    /// 시점을 잡을 때의 얼리기 경고
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub warning: Option<String>,
    /// 켜진 VM의 디스크를 잡은 시점의 일관성(계획 196). 꺼진 VM이면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub consistency: Option<Consistency>,
    pub disks: Vec<DataDisk>,
    /// 받을 수 있는 펌웨어 상태와 VM 설정(`uefi-vars`, `tpm`, `vm-spec`). 열 때 `firmware`를 달라고 한 세션만
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub firmware: Vec<String>,
    /// 리스가 끝날 때까지(초)
    pub expires_in_s: u64,
}

/// 구역 질의의 종류
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ExtentKind {
    /// 체크포인트 뒤 바뀐 구역(증분 세션만)
    Changed,
    /// 데이터가 있는(0이 아닐 수 있는) 구역
    Allocated,
}

/// 구역 하나
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DataExtent {
    pub offset: u64,
    pub length: u64,
}

/// 구역 질의의 답: `[offset, offset+length)` 안에서 고른 구역(차례대로, 붙은 것은 합침). `next`가 있으면 거기서 다시 묻는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ExtentPage {
    pub extents: Vec<DataExtent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub next: Option<u64>,
}

/// 해시 질의의 답: `offset`부터 `chunk` 바이트마다의 SHA-256(16진). 디스크 끝의 조각은 남은 길이만 셈한다. `next`가 있으면
/// 거기서 다시 묻는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HashPage {
    pub offset: u64,
    pub chunk: u32,
    pub sha256: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub next: Option<u64>,
}

/// 끝내기 본문
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct FinishSession {
    /// 성공으로 끝낸다(읽기: 체크포인트를 남김, 쓰기: flush). false면 체크포인트 없이(쓰기는 flush 없이) 닫는다.
    pub commit: bool,
}

/// 0 쓰기 본문
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ZeroRange {
    pub offset: u64,
    pub length: u64,
}

/// VM 하나에 둘 수 있는 백업 사슬 수(기본 사슬 포함)
pub const MAX_CHAINS: usize = 4;

/// 사슬 이름을 검사한다.
pub fn check_chain(chain: &str) -> Result<(), String> {
    let ok = (1..=32).contains(&chain.len())
        && chain
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'));
    ok.then_some(()).ok_or_else(|| {
        format!("chain {chain:?} must be 1 to 32 lowercase letters, digits or hyphens")
    })
}

/// 체크포인트(읽기 세션 `session`)가 VM 디스크에 남기는 dirty bitmap·RBD 스냅샷의 이름: 기본 사슬은 `opl-ext-<id simple>`,
/// 그 밖은 `opl-ext-<사슬>-<id simple>`. 안쪽 백업 비트맵([`crate::backup::is_backup_bitmap`])이 아니므로 안쪽 백업이 지우지
/// 않고, UUID로 읽히지 않으므로 남은 스냅샷 치우기도 지우지 않는다.
pub fn checkpoint_name(chain: Option<&str>, session: Uuid) -> String {
    let id = session.simple();
    match chain {
        Some(chain) => format!("{BITMAP_PREFIX}ext-{chain}-{id}"),
        None => format!("{BITMAP_PREFIX}ext-{id}"),
    }
}

/// [`checkpoint_name`]의 반대: `(사슬, 세션 id)`. 체크포인트의 이름이 아니면 `None`.
pub fn parse_checkpoint(name: &str) -> Option<(Option<String>, Uuid)> {
    let rest = name.strip_prefix(BITMAP_PREFIX)?.strip_prefix("ext-")?;
    let (chain, id) = match rest.rsplit_once('-') {
        Some((chain, id)) => (Some(chain), id),
        None => (None, rest),
    };
    if let Some(chain) = chain {
        check_chain(chain).ok()?;
    }
    Some((chain.map(Into::into), crate::replication::parse_simple(id)?))
}

/// 티켓의 SHA-256(소문자 16진)
pub fn ticket_digest(ticket: &str) -> String {
    let d = ring::digest::digest(&ring::digest::SHA256, ticket.as_bytes());
    d.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// 받은 티켓이 적힌 해시와 맞는지(일정 시간 비교)
pub fn ticket_matches(ticket: &str, digest: &str) -> bool {
    let got = ticket_digest(ticket);
    got.len() == digest.len()
        && got
            .bytes()
            .zip(digest.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

/// `Range: bytes=a-b`(한 범위, 닫힌 끝)를 `(시작, 길이)`로. 크기 `size` 안으로 자르고, 비었거나 시작이 크기 밖이면 `None`.
/// `a-`(끝 없음)는 크기까지. 접미사(`-n`)·여러 범위는 받지 않는다.
pub fn parse_range(header: &str, size: u64) -> Option<(u64, u64)> {
    let spec = header.trim().strip_prefix("bytes=")?;
    if spec.contains(',') {
        return None;
    }
    let (a, b) = spec.split_once('-')?;
    let start: u64 = a.trim().parse().ok()?;
    if start >= size {
        return None;
    }
    let end = match b.trim() {
        "" => size - 1,
        b => b.parse::<u64>().ok()?.min(size - 1),
    };
    (end >= start).then(|| (start, end - start + 1))
}

/// `Content-Range: bytes a-b/*`(또는 `/<크기>`)를 `(시작, 길이)`로
pub fn parse_content_range(header: &str) -> Option<(u64, u64)> {
    let spec = header.trim().strip_prefix("bytes ")?;
    let (range, _total) = spec.split_once('/')?;
    let (a, b) = range.split_once('-')?;
    let start: u64 = a.trim().parse().ok()?;
    let end: u64 = b.trim().parse().ok()?;
    (end >= start).then(|| (start, end - start + 1))
}

/// 구역 목록(`(오프셋, 길이)`, 차례대로)에서 `[from, from+len)` 안의 것을 자르고 붙은 것을 합친다.
pub fn clip_extents(ranges: &[(u64, u64)], from: u64, len: u64) -> Vec<DataExtent> {
    let end = from.saturating_add(len);
    let mut out: Vec<DataExtent> = Vec::new();
    for &(off, l) in ranges {
        let (s, e) = (off.max(from), off.saturating_add(l).min(end));
        if s >= e {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.offset + last.length == s => last.length += e - s,
            _ => out.push(DataExtent {
                offset: s,
                length: e - s,
            }),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chain_is_part_of_the_checkpoint_name() {
        let id = Uuid::from_u128(7);
        assert_eq!(
            checkpoint_name(None, id),
            format!("opl-ext-{}", id.simple())
        );
        assert_eq!(
            checkpoint_name(Some("dr-1"), id),
            format!("opl-ext-dr-1-{}", id.simple())
        );
        let long = "0123456789abcdef0123456789abcdef";
        for chain in [None, Some("dr-1"), Some("a"), Some("-"), Some(long)] {
            let name = checkpoint_name(chain, id);
            assert_eq!(parse_checkpoint(&name), Some((chain.map(Into::into), id)));
            assert!(name.parse::<Uuid>().is_err() && !crate::backup::is_backup_bitmap(&name));
        }
        let upper = format!("opl-ext-A-{}", id.simple());
        for other in ["opl-ext-", "opl-ext-x", "opl-repl-1", "s1", &upper] {
            assert_eq!(parse_checkpoint(other), None, "{other}");
        }
        for bad in ["", "A", "a b", "a_b", "opl/x", &"a".repeat(33)] {
            assert!(check_chain(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn tickets_match_only_their_digest() {
        let d = ticket_digest("abc");
        assert_eq!(
            d,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(ticket_matches("abc", &d));
        assert!(!ticket_matches("abd", &d));
        assert!(!ticket_matches("abc", "short"));
    }

    #[test]
    fn leases_have_bounds() {
        assert_eq!(lease(None), Ok(600));
        assert_eq!(lease(Some(60)), Ok(60));
        assert_eq!(lease(Some(3600)), Ok(3600));
        assert!(lease(Some(59)).is_err() && lease(Some(3601)).is_err());
    }

    #[test]
    fn ranges_parse_and_clip() {
        assert_eq!(parse_range("bytes=0-99", 1000), Some((0, 100)));
        assert_eq!(parse_range("bytes=900-", 1000), Some((900, 100)));
        assert_eq!(parse_range("bytes=900-5000", 1000), Some((900, 100)));
        assert_eq!(parse_range("bytes=1000-1001", 1000), None);
        assert_eq!(parse_range("bytes=5-4", 1000), None);
        assert_eq!(parse_range("bytes=-10", 1000), None);
        assert_eq!(parse_range("bytes=0-1,5-6", 1000), None);
        assert_eq!(parse_range("items=0-1", 1000), None);
        assert_eq!(parse_content_range("bytes 0-511/*"), Some((0, 512)));
        assert_eq!(parse_content_range("bytes 512-1023/2048"), Some((512, 512)));
        assert_eq!(parse_content_range("bytes 9-8/*"), None);
        assert_eq!(parse_content_range("bytes 0-1"), None);
    }

    #[test]
    fn extents_clip_and_merge() {
        let r = [(0, 10), (10, 5), (20, 10), (40, 100)];
        assert_eq!(
            clip_extents(&r, 5, 30),
            vec![
                DataExtent {
                    offset: 5,
                    length: 10
                },
                DataExtent {
                    offset: 20,
                    length: 10
                }
            ]
        );
        assert_eq!(
            clip_extents(&r, 100, 1000),
            vec![DataExtent {
                offset: 100,
                length: 40
            }]
        );
        assert!(clip_extents(&r, 30, 10).is_empty());
    }

    #[test]
    fn requests_take_only_known_fields() {
        let r: OpenBackupSession = serde_json::from_str(r#"{"since":null}"#).unwrap();
        assert_eq!(r, OpenBackupSession::default());
        assert!(serde_json::from_str::<OpenBackupSession>(r#"{"bogus":1}"#).is_err());
        assert_eq!(
            serde_json::to_value(SessionState::Committed).unwrap(),
            "committed"
        );
    }
}
