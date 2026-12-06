//! 흐름 관측(계획 89)의 함께 쓰는 타입: 집행 평면 기록 줄의 꼬리표([`LogTag`] — nftables `log prefix`·OVN ACL `name`),
//! 흐름 한 칸의 열쇠([`FlowKey`])와 값([`FlowRecord`]), 판정([`Verdict`]), 풀린 상대([`PeerRef`]).
//!
//! 꼬리표 꼴은 `ov1:<판정>:<규칙>` — 판정 `a`(허용)·`d`(막음)·`w`(막을 뻔함 — 기록만 그룹)·`o`(관측만), 규칙은
//! `<그룹 id 끝 12자>.<그룹 안 순번(0부터)>` 또는 `default-in`·`default-out`·`missing`·`observe`. 사용자 글자는 들어가지
//! 않는다(그룹 이름이 아니라 id). nftables `log prefix`(127자)와 OVN ACL `name`(63자) 안에 늘 든다.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::security_group::Cidr;

/// 꼬리표 판 머리. 판이 바뀌면 파서가 옛 판도 함께 읽는다.
pub const LOG_TAG_VERSION: &str = "ov1";

/// 새 연결 하나의 판정
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// 규칙(또는 나가기 기본)이 보냄
    Allow,
    /// 규칙(또는 들어오기 기본)이 막음
    Deny,
    /// 기록만(`mode: audit`) 그룹이라 막지 않았지만 집행이었다면 막혔음
    WouldDeny,
    /// 그룹이 없는 관측 NIC — 거르지 않고 기록만
    Observe,
}

impl Verdict {
    /// 꼬리표의 한 글자
    pub fn letter(self) -> char {
        match self {
            Verdict::Allow => 'a',
            Verdict::Deny => 'd',
            Verdict::WouldDeny => 'w',
            Verdict::Observe => 'o',
        }
    }

    fn from_letter(s: &str) -> Option<Self> {
        Some(match s {
            "a" => Verdict::Allow,
            "d" => Verdict::Deny,
            "w" => Verdict::WouldDeny,
            "o" => Verdict::Observe,
            _ => return None,
        })
    }
}

/// 판정한 규칙의 자리. `"<그룹 id 끝 12자>.<순번>"`·`"default-in"`·`"default-out"`·`"missing"`·`"observe"`로 직렬화한다.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum RuleRef {
    /// 그룹 규칙: 그룹 id 끝 12자(소문자 16진수 — [`group_prefix`])와 그룹 안 순번(0부터)
    Group { group: String, index: u16 },
    /// 맞는 들어오기 규칙이 없어 기본 막기
    DefaultIn,
    /// 맞는 나가기 규칙이 없어 기본 보내기
    DefaultOut,
    /// 없는 그룹이 낀 NIC의 끝 나가기 막기
    Missing,
    /// 그룹 없는 관측 NIC
    Observe,
}

/// 그룹 id의 꼬리표 이름(소문자 16진수 끝 12자). nftables 집합 `sg_<이것>_v4`·OVN `Address_Set`도 같은 것을 쓴다.
/// 앞 12자는 UUIDv7의 밀리초 시각이라 같은 밀리초에 만든 그룹끼리 겹친다 — 끝 12자(48비트)는 무작위 부분이다.
pub fn group_prefix(id: Uuid) -> String {
    id.simple().to_string()[20..].to_string()
}

impl RuleRef {
    /// 그룹 `id`의 `index`번(0부터) 규칙
    pub fn group(id: Uuid, index: usize) -> Self {
        RuleRef::Group {
            group: group_prefix(id),
            index: u16::try_from(index).unwrap_or(u16::MAX),
        }
    }

    /// 이 자리가 그룹 `id`의 규칙인지
    pub fn is_group(&self, id: Uuid) -> bool {
        matches!(self, RuleRef::Group { group, .. } if *group == group_prefix(id))
    }
}

impl fmt::Display for RuleRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RuleRef::Group { group, index } => write!(f, "{group}.{index}"),
            RuleRef::DefaultIn => f.write_str("default-in"),
            RuleRef::DefaultOut => f.write_str("default-out"),
            RuleRef::Missing => f.write_str("missing"),
            RuleRef::Observe => f.write_str("observe"),
        }
    }
}

/// 꼬리표가 우리 꼴이 아님(남의 로그 줄·깨진 줄)
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("not an Orbivisor flow log tag: {0:?}")]
pub struct BadLogTag(pub String);

impl FromStr for RuleRef {
    type Err = BadLogTag;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bad = || BadLogTag(s.to_string());
        Ok(match s {
            "default-in" => RuleRef::DefaultIn,
            "default-out" => RuleRef::DefaultOut,
            "missing" => RuleRef::Missing,
            "observe" => RuleRef::Observe,
            _ => {
                let (group, index) = s.split_once('.').ok_or_else(bad)?;
                let hex = |c: u8| c.is_ascii_digit() || (b'a'..=b'f').contains(&c);
                if group.len() != 12 || !group.bytes().all(hex) {
                    return Err(bad());
                }
                if index.is_empty()
                    || !index.bytes().all(|c| c.is_ascii_digit())
                    || (index.len() > 1 && index.starts_with('0'))
                {
                    return Err(bad());
                }
                RuleRef::Group {
                    group: group.to_string(),
                    index: index.parse().map_err(|_| bad())?,
                }
            }
        })
    }
}

impl TryFrom<String> for RuleRef {
    type Error = BadLogTag;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        s.parse()
    }
}

impl From<RuleRef> for String {
    fn from(r: RuleRef) -> String {
        r.to_string()
    }
}

/// 기록 줄의 꼬리표 `ov1:<판정>:<규칙>`
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LogTag {
    pub verdict: Verdict,
    pub rule: RuleRef,
}

impl fmt::Display for LogTag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{LOG_TAG_VERSION}:{}:{}",
            self.verdict.letter(),
            self.rule
        )
    }
}

impl FromStr for LogTag {
    type Err = BadLogTag;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bad = || BadLogTag(s.to_string());
        let rest = s
            .strip_prefix(LOG_TAG_VERSION)
            .and_then(|r| r.strip_prefix(':'))
            .ok_or_else(bad)?;
        let (verdict, rule) = rest.split_once(':').ok_or_else(bad)?;
        Ok(LogTag {
            verdict: Verdict::from_letter(verdict).ok_or_else(bad)?,
            rule: rule.parse().map_err(|_| bad())?,
        })
    }
}

/// 새 연결의 방향(기록한 NIC 쪽에서)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum FlowDir {
    /// 이 NIC로 들어오는 새 연결(이 VM이 서버)
    In,
    /// 이 NIC에서 나가는 새 연결(이 VM이 손님)
    Out,
}

/// 흐름 한 칸의 열쇠(설계 §6.1). 시간 칸은 담는 쪽(분 칸·시간 칸)이 정한다.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FlowKey {
    /// 기록한 NIC의 VM
    pub vm: Uuid,
    /// 그 VM의 NIC 순번
    pub nic: u16,
    pub dir: FlowDir,
    /// 상대 주소: 보통 `/32`·`/128`, 열쇠가 넘쳐 접힌 칸은 `/24`·`/64`, 다 접힌 칸은 없음(어디든)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default, value_type = String, example = "10.0.0.5/32"))]
    pub peer: Option<Cidr>,
    /// IP 프로토콜 번호(6 tcp, 17 udp, 1 icmp, 58 icmpv6 …)
    pub proto: u8,
    /// tcp·udp는 목적지(서버) 포트, icmp·icmpv6은 형, 그 밖은 0
    pub port: u16,
    pub verdict: Verdict,
    #[cfg_attr(feature = "openapi", schema(value_type = String, example = "0c1d2e3f4a5b.0"))]
    pub rule: RuleRef,
}

/// 흐름 한 칸의 값
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FlowRecord {
    #[serde(flatten)]
    pub key: FlowKey,
    /// 기록된 새 연결 수
    pub count: u64,
    /// 처음·마지막 기록 시각(유닉스 밀리초)
    pub first_ms: i64,
    pub last_ms: i64,
    /// 기록 때 푼 상대(못 풀었으면 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub peer_ref: Option<PeerRef>,
    /// 이 칸 동안 상한으로 놓친 기록이 있었음
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sampled: bool,
    /// 열쇠 상한으로 상대를 접은 칸
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub folded: bool,
}

/// 풀린 상대의 종류(설계 §6.3)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum PeerKind {
    Vm,
    /// 보는 사람이 볼 수 없는 VM(이름·id를 지우고 주소만)
    VmHidden,
    Lb,
    LbMonitor,
    Router,
    Node,
    External,
    /// 사설 대역의 바깥 주소
    ExternalPrivate,
    /// 이 빌드가 모르는 종류(뒤 판이 더한 것)
    #[serde(other)]
    Unknown,
}

/// 풀린 상대
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PeerRef {
    pub kind: PeerKind,
    /// VM·LB·라우터·노드 id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub id: Option<Uuid>,
    /// VM이면 그 NIC 순번
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub nic: Option<u16>,
}

/// 노드 흐름 수집기의 상태(계획 89-3 — 노드 status `flows`, 관측 NIC가 있거나 기록이 있었던 노드만). 수집기가 1분에 한 번
/// 바뀔 때만 쓰고, 리더 정리가 관측 상태 `nodes[]`의 `last_record_ms`·`sampled_pct`로 옮긴다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct NodeFlows {
    /// 지난 1분의 초당 기록 수
    pub records_per_s: u32,
    /// 수집기가 시작한 뒤 풀지 못한 기록 수(깨진 메시지·모르는 꼬리표·모르는 NIC)
    pub parse_errors: u64,
    /// 예산(초당 1만 줄·열쇠 상한)을 넘었다 — 관측 범위를 줄이거나 설정 `[flows] rate`를 낮추라는 표시
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub overloaded: bool,
    /// 마지막 기록 시각(유닉스 밀리초)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub last_record_ms: Option<u64>,
    /// 지난 1분에 상한으로 놓친 새 연결의 몫(백분율, 놓친 것이 없으면 0). 관측 NIC 카운터를 읽지 못했으면 없음.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub sampled_pct: Option<u8>,
}

// ---------------------------------------------------------------- 질의(계획 89-5)
//
// 노드 로컬 `flows.redb`의 시간 칸과 노드 메모리의 분 칸을 묻는 꼴. 노드가 자기 칸을 먼저 [`FlowGroupBy`]로 접어
// [`FlowRows`]로 합치고(피어 RPC `ReadFlows`), API 노드가 모든 노드의 답을 같은 [`FlowRows`]로 다시 합친다. 제안(89-6)처럼
// 접지 않은 흐름이 필요하면 `group_by: flow`(기본) — 줄마다 [`FlowKey`]의 칸이 모두 있고 [`FlowRow::record`]로
// [`FlowRecord`]가 된다(기간 전체를 하나로 합친 수·처음·마지막).

/// 한 시간(밀리초)
pub const MS_PER_HOUR: i64 = 3_600_000;

/// 하루(밀리초)
pub const MS_PER_DAY: i64 = 24 * MS_PER_HOUR;

/// 시간 칸 번호(유닉스 밀리초 / 3,600,000 — UTC 정시)
pub fn hour_of(ms: i64) -> u32 {
    u32::try_from(ms.div_euclid(MS_PER_HOUR)).unwrap_or(0)
}

/// 흐름 질의의 묶기: 줄 열쇠로 남길 칸. 빠진 칸은 그 줄에서 없음이고 수는 더한다.
///
/// | 값 | 열쇠 |
/// |---|---|
/// | `flow`(기본) | VM·NIC·방향·상대·프로토콜·포트·판정·규칙 — 접지 않은 흐름 |
/// | `peer` | VM·방향·상대 — 누구와 말하나 |
/// | `port` | VM·방향·프로토콜·포트·판정 — 어느 서비스로 |
/// | `vm_pair` | VM·방향·상대·프로토콜·포트·판정 — VM 사이 선(상대는 `peer_ref`로 VM을 잇고, 판정으로 막힌 선을 가림) |
/// | `rule` | 방향·판정·규칙 — 규칙마다 |
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum FlowGroupBy {
    #[default]
    Flow,
    Peer,
    Port,
    VmPair,
    Rule,
}

/// 기록한 NIC 하나(VM id, NIC 순번)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FlowNic {
    pub vm: Uuid,
    pub nic: u16,
}

/// 흐름 질의의 거르기(모두 맞는 칸만). 빈 칸은 거르지 않음.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct FlowFilter {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub dir: Option<FlowDir>,
    /// 이 판정 가운데 하나(비면 모두)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub verdicts: Vec<Verdict>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub proto: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub port: Option<u16>,
    /// 이 NIC들만(비면 질의한 VM의 모든 NIC — 네트워크·보안 그룹 범위가 쓴다)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub nics: Vec<FlowNic>,
}

impl FlowFilter {
    /// 칸 하나가 거르기에 드나
    pub fn admits(&self, k: &FlowKey) -> bool {
        self.dir.is_none_or(|d| d == k.dir)
            && (self.verdicts.is_empty() || self.verdicts.contains(&k.verdict))
            && self.proto.is_none_or(|p| p == k.proto)
            && self.port.is_none_or(|p| p == k.port)
            && (self.nics.is_empty()
                || self.nics.contains(&FlowNic {
                    vm: k.vm,
                    nic: k.nic,
                }))
    }
}

/// 흐름 질의(피어 RPC `ReadFlows`의 흐름 읽기). 시간 칸(UTC 정시) 단위로 자른다 — `from_ms`가 든 시간부터 `to_ms`가 든
/// 시간까지. `live`면 노드 메모리의 분 칸(최근 60분)을 분 단위로 읽는다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowQuery {
    /// 이 VM들이 기록한 칸(비면 그 노드의 모든 VM)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vms: Vec<Uuid>,
    pub from_ms: i64,
    pub to_ms: i64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub live: bool,
    #[serde(default)]
    pub group_by: FlowGroupBy,
    #[serde(default)]
    pub filter: FlowFilter,
    /// 줄마다 기록된 UTC 날을 [`FlowRow::days`]에 담는다(흐름 제안 — 계획 89-6). 옛 노드는 모르는 칸이라 버리고 날 없이 답한다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub days: bool,
}

impl FlowQuery {
    /// 칸 하나를 이 질의의 줄로(묶기, `days`면 그 칸의 날 비트)
    pub fn row(&self, r: &FlowRecord) -> FlowRow {
        let mut row = self.group_by.row(r);
        if self.days {
            let day = r.first_ms.div_euclid(MS_PER_DAY) - self.from_ms.div_euclid(MS_PER_DAY);
            row.days = u32::try_from(day)
                .ok()
                .and_then(|d| 1u128.checked_shl(d))
                .unwrap_or(0);
        }
        row
    }
}

/// 흐름 질의 답의 한 줄. 열쇠 칸은 묶기([`FlowGroupBy`])가 남긴 것만 있고, 값은 그 열쇠로 접은 칸들의 합.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FlowRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub vm: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub nic: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub dir: Option<FlowDir>,
    /// 상대 주소(`/32`·`/128`, 접힌 칸은 `/24`·`/64`). 상대를 남기는 묶기인데 없으면 다 접힌 칸(어디든)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, value_type = String, example = "10.0.0.5/32"))]
    pub peer: Option<Cidr>,
    /// 기록 때 푼 상대(같은 상대 주소의 칸 가운데 마지막 것). 보는 사람이 볼 수 없는 VM이면 `vm_hidden`(id·NIC 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub peer_ref: Option<PeerRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub proto: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub verdict: Option<Verdict>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, value_type = String, example = "0c1d2e3f4a5b.0"))]
    pub rule: Option<RuleRef>,
    /// 기록된 새 연결 수
    pub count: u64,
    /// 처음·마지막 기록 시각(유닉스 밀리초)
    pub first_ms: i64,
    pub last_ms: i64,
    /// 접은 칸 가운데 상한으로 놓친 기록이 있던 칸이 있음
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sampled: bool,
    /// 접은 칸 가운데 열쇠 상한으로 상대를 접은 칸이 있음
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub folded: bool,
    /// 이 줄이 기록된 UTC 날(질의 `from_ms`의 날이 비트 0) — 질의가 `days`를 물었을 때만(피어 답 안쪽, API 응답에는 없음)
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(ignore))]
    pub days: u128,
}

fn is_zero(v: &u128) -> bool {
    *v == 0
}

/// 줄 열쇠(묶기가 남긴 칸)
type RowKey = (
    Option<Uuid>,
    Option<u16>,
    Option<FlowDir>,
    Option<Cidr>,
    Option<u8>,
    Option<u16>,
    Option<Verdict>,
    Option<RuleRef>,
);

impl FlowRow {
    fn key(&self) -> RowKey {
        (
            self.vm,
            self.nic,
            self.dir,
            self.peer,
            self.proto,
            self.port,
            self.verdict,
            self.rule.clone(),
        )
    }

    /// 같은 열쇠의 줄을 더한다(상대 풀기는 더 늦은 줄의 것).
    fn absorb(&mut self, other: FlowRow) {
        self.count += other.count;
        if other.peer_ref.is_some() && (self.peer_ref.is_none() || other.last_ms > self.last_ms) {
            self.peer_ref = other.peer_ref;
        }
        self.first_ms = self.first_ms.min(other.first_ms);
        self.last_ms = self.last_ms.max(other.last_ms);
        self.sampled |= other.sampled;
        self.folded |= other.folded;
        self.days |= other.days;
    }

    /// 기록된 서로 다른 UTC 날 수: 날 비트가 있으면 그 수, 없으면(옛 노드) `1 + (last_ms − first_ms) / 하루`(위쪽 어림)
    pub fn seen_days(&self) -> u32 {
        if self.days != 0 {
            self.days.count_ones()
        } else {
            u32::try_from(1 + (self.last_ms - self.first_ms).max(0) / MS_PER_DAY)
                .unwrap_or(u32::MAX)
        }
    }

    /// `group_by: flow` 줄의 [`FlowRecord`](열쇠 칸이 하나라도 없으면 없음)
    pub fn record(&self) -> Option<FlowRecord> {
        Some(FlowRecord {
            key: FlowKey {
                vm: self.vm?,
                nic: self.nic?,
                dir: self.dir?,
                peer: self.peer,
                proto: self.proto?,
                port: self.port?,
                verdict: self.verdict?,
                rule: self.rule.clone()?,
            },
            count: self.count,
            first_ms: self.first_ms,
            last_ms: self.last_ms,
            peer_ref: self.peer_ref.clone(),
            sampled: self.sampled,
            folded: self.folded,
        })
    }
}

impl FlowGroupBy {
    /// 칸 하나를 이 묶기의 줄로
    pub fn row(self, r: &FlowRecord) -> FlowRow {
        let k = &r.key;
        let (vm, nic, peer, proto, port, verdict, rule) = match self {
            FlowGroupBy::Flow => (true, true, true, true, true, true, true),
            FlowGroupBy::Peer => (true, false, true, false, false, false, false),
            FlowGroupBy::Port => (true, false, false, true, true, true, false),
            FlowGroupBy::VmPair => (true, false, true, true, true, true, false),
            FlowGroupBy::Rule => (false, false, false, false, false, true, true),
        };
        FlowRow {
            vm: vm.then_some(k.vm),
            nic: nic.then_some(k.nic),
            dir: Some(k.dir),
            peer: if peer { k.peer } else { None },
            peer_ref: if peer { r.peer_ref.clone() } else { None },
            proto: proto.then_some(k.proto),
            port: port.then_some(k.port),
            verdict: verdict.then_some(k.verdict),
            rule: rule.then(|| k.rule.clone()),
            count: r.count,
            first_ms: r.first_ms,
            last_ms: r.last_ms,
            sampled: r.sampled,
            folded: r.folded,
            days: 0,
        }
    }
}

/// 줄 모으기: 같은 열쇠의 줄을 더한다(노드가 자기 칸을, API 노드가 노드들의 답을).
#[derive(Debug, Default)]
pub struct FlowRows {
    rows: std::collections::HashMap<RowKey, FlowRow>,
}

impl FlowRows {
    pub fn add(&mut self, row: FlowRow) {
        match self.rows.entry(row.key()) {
            std::collections::hash_map::Entry::Occupied(mut e) => e.get_mut().absorb(row),
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(row);
            }
        }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// 수가 큰 것부터(같으면 마지막 기록이 늦은 것, 그다음 열쇠 차례 — 결정적) 줄들. `keep`이 참인 동안만 담고, 거짓을
    /// 돌려준 줄에서 멈추면 둘째 값이 참(잘림).
    pub fn finish(self, mut keep: impl FnMut(&FlowRow) -> bool) -> (Vec<FlowRow>, bool) {
        let mut rows: Vec<FlowRow> = self.rows.into_values().collect();
        rows.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then(b.last_ms.cmp(&a.last_ms))
                .then_with(|| a.key().cmp(&b.key()))
        });
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            if !keep(&row) {
                return (out, true);
            }
            out.push(row);
        }
        (out, false)
    }
}

/// 흐름 질의의 답(노드 하나)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowAnswer {
    pub rows: Vec<FlowRow>,
    /// 답 상한(16 MiB)으로 수가 작은 줄을 뺐음
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// 파일 상한으로 이 시각 앞의 시간 칸을 지웠고 질의가 그 앞을 물었음
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated_before_ms: Option<i64>,
}

/// 판정마다 센 새 연결과 마지막 시각(규칙 맞은 수)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VerdictCounts {
    /// 허용(`allow`)
    pub allowed: u64,
    /// 막음(`deny`)
    pub denied: u64,
    /// 막을 뻔함(기록만 — `would_deny`)
    pub would_deny: u64,
    /// 마지막 기록 시각(유닉스 밀리초)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub last_ms: Option<i64>,
}

impl VerdictCounts {
    /// 판정 하나의 `count`개(마지막 `last_ms`)를 더한다. `observe`는 규칙이 없어 세지 않는다.
    pub fn add(&mut self, verdict: Verdict, count: u64, last_ms: i64) {
        match verdict {
            Verdict::Allow => self.allowed += count,
            Verdict::Deny => self.denied += count,
            Verdict::WouldDeny => self.would_deny += count,
            Verdict::Observe => return,
        }
        self.last_ms = Some(self.last_ms.map_or(last_ms, |l| l.max(last_ms)));
    }

    pub fn merge(&mut self, other: &VerdictCounts) {
        self.allowed += other.allowed;
        self.denied += other.denied;
        self.would_deny += other.would_deny;
        self.last_ms = match (self.last_ms, other.last_ms) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
    }

    pub fn total(&self) -> u64 {
        self.allowed + self.denied + self.would_deny
    }
}

/// 규칙 맞은 수 질의(피어 RPC `ReadFlows`의 맞은 수 읽기): 그룹(꼬리표 이름 — [`group_prefix`])의 규칙마다, 그리고 그 그룹을
/// 건 NIC(`nics`)의 기본 들어오기 막기(`default-in`)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HitsQuery {
    pub group: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nics: Vec<FlowNic>,
    pub from_ms: i64,
    pub to_ms: i64,
}

/// 규칙 맞은 수의 답(노드 하나). 규칙은 그룹 안 순번(0부터)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HitsAnswer {
    pub rules: std::collections::BTreeMap<u16, VerdictCounts>,
    pub default_in: VerdictCounts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated_before_ms: Option<i64>,
}

impl HitsAnswer {
    pub fn merge(&mut self, other: &HitsAnswer) {
        for (index, c) in &other.rules {
            self.rules.entry(*index).or_default().merge(c);
        }
        self.default_in.merge(&other.default_in);
        self.truncated_before_ms = match (self.truncated_before_ms, other.truncated_before_ms) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn id() -> Uuid {
        "3f2a9c01-b2d4-4e5f-8a9b-0c1d2e3f4a5b".parse().unwrap()
    }

    #[test]
    fn tags_round_trip() {
        let cases = [
            (
                Verdict::Allow,
                RuleRef::group(id(), 0),
                "ov1:a:0c1d2e3f4a5b.0",
            ),
            (
                Verdict::Deny,
                RuleRef::group(id(), 199),
                "ov1:d:0c1d2e3f4a5b.199",
            ),
            (Verdict::WouldDeny, RuleRef::DefaultIn, "ov1:w:default-in"),
            (Verdict::Allow, RuleRef::DefaultOut, "ov1:a:default-out"),
            (Verdict::Deny, RuleRef::Missing, "ov1:d:missing"),
            (Verdict::Observe, RuleRef::Observe, "ov1:o:observe"),
        ];
        for (verdict, rule, text) in cases {
            let tag = LogTag { verdict, rule };
            assert_eq!(tag.to_string(), text);
            assert_eq!(text.parse::<LogTag>(), Ok(tag));
            // OVN ACL name 칸(63자) 안
            assert!(text.len() <= 63, "{text}");
        }
        assert!(RuleRef::group(id(), 3).is_group(id()));
        assert!(!RuleRef::DefaultIn.is_group(id()));
        assert_eq!(group_prefix(id()), "0c1d2e3f4a5b");
    }

    /// 같은 밀리초에 만든 그룹(UUIDv7 앞 48비트가 같음)도 꼬리표·집합 이름이 다르다.
    #[test]
    fn groups_made_in_the_same_millisecond_get_different_prefixes() {
        let ts = uuid::Timestamp::from_unix(uuid::NoContext, 1_765_000_000, 123_000_000);
        let a = Uuid::new_v7(ts);
        let b = Uuid::new_v7(ts);
        assert_eq!(a.simple().to_string()[..12], b.simple().to_string()[..12]);
        assert_ne!(group_prefix(a), group_prefix(b));
        assert_ne!(RuleRef::group(a, 0), RuleRef::group(b, 0));
        assert!(!RuleRef::group(a, 0).is_group(b));
        assert_eq!(group_prefix(a).len(), 12);
    }

    #[test]
    fn foreign_or_broken_tags_are_refused() {
        for bad in [
            "",
            "ov1",
            "ov1:",
            "ov1:a",
            "ov1:x:default-in",
            "ov2:a:default-in",
            "OV1:a:default-in",
            "ov1:a:default",
            "ov1:a:3f2a9c01b2d4",
            "ov1:a:3f2a9c01b2d4.",
            "ov1:a:3f2a9c01b2d.0",
            "ov1:a:3F2A9C01B2D4.0",
            "ov1:a:3f2a9c01b2d4.01",
            "ov1:a:3f2a9c01b2d4.-1",
            "ov1:a:3f2a9c01b2d4.65536",
            "ov1:a:3f2a9c01b2d4.0 ",
            "ov1:a:default-in:x",
            "neutron-acl-1",
        ] {
            assert_eq!(bad.parse::<LogTag>(), Err(BadLogTag(bad.into())), "{bad:?}");
        }
    }

    #[test]
    fn flow_records_serialize_flat_and_omit_empty_fields() {
        let record = FlowRecord {
            key: FlowKey {
                vm: id(),
                nic: 0,
                dir: FlowDir::In,
                peer: Some("10.0.0.5/32".parse().unwrap()),
                proto: 6,
                port: 5432,
                verdict: Verdict::WouldDeny,
                rule: RuleRef::group(id(), 2),
            },
            count: 3,
            first_ms: 1,
            last_ms: 2,
            peer_ref: Some(PeerRef {
                kind: PeerKind::Vm,
                id: Some(id()),
                nic: Some(1),
            }),
            sampled: false,
            folded: false,
        };
        let json = json!({
            "vm": id(), "nic": 0, "dir": "in", "peer": "10.0.0.5/32", "proto": 6, "port": 5432,
            "verdict": "would_deny", "rule": "0c1d2e3f4a5b.2", "count": 3, "first_ms": 1, "last_ms": 2,
            "peer_ref": { "kind": "vm", "id": id(), "nic": 1 }
        });
        assert_eq!(serde_json::to_value(&record).unwrap(), json);
        assert_eq!(serde_json::from_value::<FlowRecord>(json).unwrap(), record);
        // 다 접힌 칸: 상대 없음, 표시 둘
        let folded = json!({
            "vm": id(), "nic": 1, "dir": "out", "proto": 17, "port": 53, "verdict": "allow",
            "rule": "default-out", "count": 9, "first_ms": 1, "last_ms": 2, "sampled": true, "folded": true
        });
        let r: FlowRecord = serde_json::from_value(folded.clone()).unwrap();
        assert_eq!(r.key.peer, None);
        assert_eq!(serde_json::to_value(&r).unwrap(), folded);
        assert_eq!(
            serde_json::from_value::<PeerRef>(json!({ "kind": "satellite" }))
                .unwrap()
                .kind,
            PeerKind::Unknown
        );
        assert!(serde_json::from_value::<FlowKey>(json!({
            "vm": id(), "nic": 0, "dir": "in", "proto": 6, "port": 1, "verdict": "allow", "rule": "nope"
        }))
        .is_err());
    }

    fn rec(vm: u128, peer: &str, port: u16, verdict: Verdict, count: u64, last: i64) -> FlowRecord {
        FlowRecord {
            key: FlowKey {
                vm: Uuid::from_u128(vm),
                nic: 0,
                dir: FlowDir::In,
                peer: Some(peer.parse().unwrap()),
                proto: 6,
                port,
                verdict,
                rule: RuleRef::DefaultIn,
            },
            count,
            first_ms: last - 10,
            last_ms: last,
            peer_ref: None,
            sampled: false,
            folded: false,
        }
    }

    /// 묶기는 남길 칸만 열쇠로 두고, 같은 열쇠는 수를 더하며 상대 풀기는 늦은 것을 따른다. 줄은 수가 큰 것부터, 같으면 늦은 것부터.
    #[test]
    fn rows_group_merge_and_sort() {
        let mut a = rec(1, "10.0.0.5", 22, Verdict::Deny, 2, 100);
        a.peer_ref = Some(PeerRef {
            kind: PeerKind::External,
            id: None,
            nic: None,
        });
        let mut b = rec(1, "10.0.0.5", 22, Verdict::Deny, 3, 200);
        b.key.nic = 1;
        b.peer_ref = Some(PeerRef {
            kind: PeerKind::Vm,
            id: Some(id()),
            nic: Some(0),
        });
        b.sampled = true;
        let c = rec(1, "10.0.0.6", 80, Verdict::Allow, 5, 50);
        let d = rec(2, "10.0.0.5", 22, Verdict::Deny, 1, 300);
        let mut rows = FlowRows::default();
        for r in [&a, &b, &c, &d] {
            rows.add(FlowGroupBy::Peer.row(r));
        }
        let (out, cut) = rows.finish(|_| true);
        assert!(!cut);
        assert_eq!(out.len(), 3);
        // vm 1·10.0.0.5: 두 NIC를 합침(5), 늦은 풀기, sampled
        assert_eq!(out[0].count, 5);
        assert_eq!((out[0].first_ms, out[0].last_ms), (90, 200));
        assert_eq!(out[0].peer_ref.as_ref().unwrap().kind, PeerKind::Vm);
        assert!(out[0].sampled);
        assert_eq!(
            (out[0].nic, out[0].port, out[0].verdict),
            (None, None, None)
        );
        // 같은 수(5)면 늦은 것이 앞
        assert_eq!(out[1].peer, Some("10.0.0.6/32".parse().unwrap()));
        assert_eq!(out[2].vm, Some(Uuid::from_u128(2)));
        // flow 묶기는 FlowRecord로 돌아간다.
        let row = FlowGroupBy::Flow.row(&b);
        assert_eq!(row.record(), Some(b.clone()));
        assert_eq!(FlowGroupBy::Rule.row(&b).record(), None);
        let r = FlowGroupBy::Rule.row(&b);
        assert_eq!(
            (r.vm, r.dir, r.verdict, r.rule.clone(), r.peer),
            (
                None,
                Some(FlowDir::In),
                Some(Verdict::Deny),
                Some(RuleRef::DefaultIn),
                None
            )
        );
        // VM 사이 선은 판정도 남긴다 — 다이어그램이 막힌(막힐 뻔한) 선을 끊은 선으로(계획 89-9 실험실)
        let r = FlowGroupBy::VmPair.row(&b);
        assert_eq!(
            (r.peer.is_some(), r.port, r.verdict, r.nic, r.rule.clone()),
            (true, Some(22), Some(Verdict::Deny), None, None)
        );
        // 잘라 담기
        let mut rows = FlowRows::default();
        for r in [&a, &c, &d] {
            rows.add(FlowGroupBy::Flow.row(r));
        }
        let mut n = 0;
        let (out, cut) = rows.finish(|_| {
            n += 1;
            n <= 2
        });
        assert!(cut);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn filters_and_counts() {
        let r = rec(1, "10.0.0.5", 22, Verdict::WouldDeny, 1, 0);
        assert!(FlowFilter::default().admits(&r.key));
        let f = FlowFilter {
            dir: Some(FlowDir::In),
            verdicts: vec![Verdict::Deny, Verdict::WouldDeny],
            proto: Some(6),
            port: Some(22),
            nics: vec![FlowNic {
                vm: Uuid::from_u128(1),
                nic: 0,
            }],
        };
        assert!(f.admits(&r.key));
        for bad in [
            FlowFilter {
                dir: Some(FlowDir::Out),
                ..f.clone()
            },
            FlowFilter {
                verdicts: vec![Verdict::Allow],
                ..f.clone()
            },
            FlowFilter {
                proto: Some(17),
                ..f.clone()
            },
            FlowFilter {
                port: Some(23),
                ..f.clone()
            },
            FlowFilter {
                nics: vec![FlowNic {
                    vm: Uuid::from_u128(1),
                    nic: 1,
                }],
                ..f.clone()
            },
        ] {
            assert!(!bad.admits(&r.key), "{bad:?}");
        }
        let mut c = VerdictCounts::default();
        c.add(Verdict::Allow, 2, 10);
        c.add(Verdict::Deny, 1, 5);
        c.add(Verdict::Observe, 9, 99);
        assert_eq!(
            (c.allowed, c.denied, c.would_deny, c.last_ms, c.total()),
            (2, 1, 0, Some(10), 3)
        );
        let mut h = HitsAnswer::default();
        h.rules.insert(0, c);
        let mut other = HitsAnswer {
            truncated_before_ms: Some(7),
            ..HitsAnswer::default()
        };
        other.rules.insert(
            0,
            VerdictCounts {
                would_deny: 4,
                last_ms: Some(20),
                ..VerdictCounts::default()
            },
        );
        h.merge(&other);
        assert_eq!(
            (
                h.rules[&0].would_deny,
                h.rules[&0].last_ms,
                h.truncated_before_ms
            ),
            (4, Some(20), Some(7))
        );
        assert_eq!(hour_of(MS_PER_HOUR * 5 + 1), 5);
        assert_eq!(hour_of(-1), 0);
        // 질의 JSON(피어 RPC): 빈 칸은 쓰지 않음
        let q = FlowQuery {
            from_ms: 1,
            to_ms: 2,
            ..FlowQuery::default()
        };
        assert_eq!(
            serde_json::to_value(&q).unwrap(),
            json!({"from_ms": 1, "to_ms": 2, "group_by": "flow", "filter": {}})
        );
        // 날 비트(흐름 제안): 질의 `from_ms`의 날이 비트 0, 같은 날 두 칸은 한 날, 노드 둘의 같은 날도 한 날(합집합)
        let from_ms = 10 * MS_PER_DAY + 5 * MS_PER_HOUR;
        let q = FlowQuery {
            from_ms,
            to_ms: from_ms + 3 * MS_PER_DAY,
            days: true,
            ..FlowQuery::default()
        };
        let cell = |at: i64| FlowRecord {
            first_ms: at,
            last_ms: at,
            ..rec(1, "10.0.0.1/32", 22, Verdict::Allow, 1, 0)
        };
        let mut rows = FlowRows::default();
        for at in [
            from_ms,
            from_ms + MS_PER_HOUR,
            11 * MS_PER_DAY,
            13 * MS_PER_DAY + 1,
        ] {
            rows.add(q.row(&cell(at)));
        }
        let mut other = FlowRows::default();
        other.add(q.row(&cell(11 * MS_PER_DAY + 7)));
        rows.add(other.finish(|_| true).0.remove(0));
        let row = rows.finish(|_| true).0.remove(0);
        assert_eq!((row.days, row.seen_days(), row.count), (0b1011, 3, 5));
        assert!(serde_json::to_value(&row).unwrap()["days"].is_number());
        // 날을 묻지 않은 줄(옛 노드·API 응답)은 칸이 없고 날 수는 처음~마지막 어림
        let mut plain = FlowQuery::default().row(&cell(0));
        assert!(serde_json::to_value(&plain).unwrap().get("days").is_none());
        plain.last_ms = 2 * MS_PER_DAY;
        assert_eq!(plain.seen_days(), 3);
    }
}
