//! 흐름 → 보안 그룹 제안 엔진(계획 89 §8, 기능 `flow-suggestions`) — 순수 함수 [`suggest`].
//!
//! **입력 약속**([`SuggestInput`]): 클러스터 상태([`World`]), 제안 범위의 NIC(`scope` — [`watch_nics`]로 셈), 기간 동안 관측된
//! NIC와 그 구간(`observed` — [`observed_spans`]), 그리고 **기간 전체로 모은 흐름 줄**([`SuggestRow`]): 열쇠([`FlowKey`](crate::flow::FlowKey)
//! — 기록한 VM·NIC·방향·상대·프로토콜·포트·판정·규칙)마다 한 줄, 값은 연결 수·처음·마지막·풀린 상대·`sampled`·`folded`와
//! **본 날 수**(`days` — 그 열쇠가 기록된 UTC 날 수). 흐름 출처(API `RecordedFlows` — 노드 `flows.redb`·`ReadFlows`, 계획 89-5)는
//! [`SuggestQuery`]를 받아 [`SuggestRows`]를 돌려주면 된다 — 같은 열쇠가 여러 줄로 와도(노드 둘에 걸친 VM) 엔진이 더한다.
//! (89-5의 API 줄 [`FlowRow`](crate::flow::FlowRow)·질의 [`FlowQuery`](crate::flow::FlowQuery)와 다른, 엔진 입력만의 꼴이다.)
//!
//! **차례**: (1) 구성원 NIC = 범위 안·그룹 없음·관측된 NIC, (2) VM 묶음(§8.2 — 레이블·폴더·행동 닮음·auto·none, 고치기
//! [`SuggestionEdits`]), (3) 묶음마다 들어오기 규칙(§8.3 — 서비스로 접고, 보낸 쪽을 원격으로: 묶음 원격 그룹(SDN 구성원만)·
//! 범위 밖 VM의 기존 그룹·LB·노드 주소·바깥 주소 접기, 포트 범위·동적 포트, ICMP), 고르면 나가기 규칙 + 끝 `out drop`,
//! (4) 기존 그룹 좁히기·안 쓰는 규칙(§8.4 — 그 그룹의 모든 NIC가 기간 내내 관측된 때만), (5) 확신도·근거·크기(§8.5).
//! 같은 입력은 같은 답이다(줄 차례와 상관없이).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::flow::{FlowDir, FlowRecord, PeerKind, PeerRef, RuleRef, Verdict};
use crate::flow_watch::{FlowWatch, NicRef, World, watch_nics};
use crate::network::USER_NETWORK;
use crate::resource::validate_name;
use crate::security_group::{
    Action, Cidr, Direction, MAX_RULES, PortRange, Protocol, Rule, SecurityGroupSpec, group_members,
};
use crate::vm::{NicSpec, Vm};

/// 묶음 수 상한
pub const MAX_GROUPS: usize = 64;
/// 바깥 주소가 이만큼 다르면(또는 /16을 넘어 퍼지면) "어디서나"로 접는다
pub const EXTERNAL_ANY_ADDRS: usize = 16;
/// 이 포트 이상이 [`DYNAMIC_PORTS`]개 넘게 같은 원격에서 오면 범위 하나(동적 포트)
pub const DYNAMIC_PORT_MIN: u16 = 1024;
pub const DYNAMIC_PORTS: usize = 32;
/// 규칙마다 근거 흐름 수
pub const EVIDENCE_PER_RULE: usize = 20;
/// 제안 하나의 근거 합(직렬화 바이트) 상한
pub const MAX_EVIDENCE_BYTES: usize = 64 * 1024;
/// 제안 결과(직렬화 바이트) 상한
pub const MAX_RESULT_BYTES: usize = 256 * 1024;
/// 한 주(이보다 짧은 기간은 경고·높음을 보통으로)
pub const WEEK_SECS: u64 = 7 * 86_400;
/// 확신도 높음·보통의 점수 문턱(백분율)
pub const HIGH_SCORE: u8 = 70;
pub const MEDIUM_SCORE: u8 = 40;
/// 좁히기 제안이 바꿀 규칙 수 상한(넘으면 좁히지 않음)
pub const MAX_NARROWED_RULES: usize = 8;
/// "기간 내내 관측"의 여유(관측 시작·끝이 기간 끝에서 이만큼 안이면 내내로 본다)
pub const COVERAGE_SLACK_SECS: u64 = 3_600;
/// 묶음 이름 글자 수 상한(`sg-` + 이름 + 겹침 꼬리가 63자 안에 들게)
const MAX_GROUP_NAME: usize = 50;

// ---------------------------------------------------------------------------------------------------------------------
// 입력 약속

/// 기간 동안 모은 흐름 한 줄(입력 약속): 열쇠·값([`FlowRecord`])과 본 날 수
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SuggestRow {
    #[serde(flatten)]
    pub record: FlowRecord,
    /// 기간 안에서 이 열쇠가 기록된 서로 다른 UTC 날 수(1 이상 — 0은 1로 본다). 날마다 칸이 없는 출처는
    /// `1 + (last_ms − first_ms) / 하루`(위쪽 어림)를 줄 수 있다.
    pub days: u32,
}

/// 흐름 출처에 묻는 것: 이 VM들의 `[from, to)`(유닉스 초) 흐름을 열쇠마다 모아서
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuggestQuery {
    pub vms: Vec<Uuid>,
    pub from: u64,
    pub to: u64,
}

/// 흐름 출처의 답
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SuggestRows {
    pub rows: Vec<SuggestRow>,
    /// 답하지 못한 노드 이름(그 노드의 기록은 빠짐 — 제안에 경고)
    #[serde(default)]
    pub incomplete_nodes: Vec<String>,
    /// 어느 노드가 답 상한으로 수가 작은 줄을 뺐음(제안에 경고)
    #[serde(default)]
    pub truncated: bool,
    /// 노드 보관의 파일 상한으로 이 시각(유닉스 초) 앞의 기록이 지워짐(제안에 경고)
    #[serde(default)]
    pub truncated_before: Option<u64>,
}

/// 제안 기간(유닉스 초, `from` ≤ t < `to`)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct Window {
    pub from: u64,
    pub to: u64,
}

impl Window {
    pub fn secs(&self) -> u64 {
        self.to.saturating_sub(self.from)
    }
}

/// NIC 하나가 기간 안에서 관측된(허용 연결까지 기록된) 구간(유닉스 초)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObservedSpan {
    pub from: u64,
    pub to: u64,
}

/// 기간 `window` 안에서 허용 연결까지 기록한 관측(`log.allowed`)이 덮은 NIC와 그 구간(관측 시작 = 관측 id의 UUIDv7 시각,
/// 끝 = `until`, 기간으로 자름; 여럿이면 처음 시작 ~ 마지막 끝). 범위는 **지금** 셈한다 — 기간 중에 범위에 든 VM도 처음부터
/// 관측된 것으로 보는 어림이다. 기록만(audit) 그룹의 막힘만 기록은 허용을 모르므로 넣지 않는다.
pub fn observed_spans(
    watches: &[FlowWatch],
    world: &World<'_>,
    window: Window,
) -> BTreeMap<NicRef, ObservedSpan> {
    let mut out: BTreeMap<NicRef, ObservedSpan> = BTreeMap::new();
    for w in watches.iter().filter(|w| w.spec.log.allowed) {
        let started =
            w.id.get_timestamp()
                .map_or(0, |t| t.to_unix().0)
                .max(window.from);
        let ended = w.spec.until.min(window.to);
        if started >= ended {
            continue;
        }
        for nic in watch_nics(&w.spec, world) {
            out.entry(nic)
                .and_modify(|s| {
                    s.from = s.from.min(started);
                    s.to = s.to.max(ended);
                })
                .or_insert(ObservedSpan {
                    from: started,
                    to: ended,
                });
        }
    }
    out
}

/// VM을 묶는 방법(§8.2). `"auto"`·`"label:<키>"`·`"folder"`·`"behavior"`·`"none"`으로 직렬화한다.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum GroupBy {
    /// 고른 레이블 키 → 폴더 → 행동 닮음
    #[default]
    Auto,
    /// 그 레이블 값마다(없는 VM은 `unlabeled`)
    Label(String),
    /// VM 폴더마다(폴더 없는 VM은 `root`)
    Folder,
    /// 들어오기 서비스(손님은 나가기) 집합의 자카드 닮음 0.75 이상끼리
    Behavior,
    /// VM마다 하나
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("group_by must be auto, label:<key>, folder, behavior or none, not {0:?}")]
pub struct BadGroupBy(pub String);

impl FromStr for GroupBy {
    type Err = BadGroupBy;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s {
            "auto" => GroupBy::Auto,
            "folder" => GroupBy::Folder,
            "behavior" => GroupBy::Behavior,
            "none" => GroupBy::None,
            _ => match s.strip_prefix("label:") {
                Some(key) if !key.is_empty() && key.len() <= 253 => GroupBy::Label(key.into()),
                _ => return Err(BadGroupBy(s.into())),
            },
        })
    }
}

impl fmt::Display for GroupBy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GroupBy::Auto => f.write_str("auto"),
            GroupBy::Label(k) => write!(f, "label:{k}"),
            GroupBy::Folder => f.write_str("folder"),
            GroupBy::Behavior => f.write_str("behavior"),
            GroupBy::None => f.write_str("none"),
        }
    }
}

impl TryFrom<String> for GroupBy {
    type Error = BadGroupBy;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        s.parse()
    }
}

impl From<GroupBy> for String {
    fn from(g: GroupBy) -> String {
        g.to_string()
    }
}

/// 사람이 고친 것(`PATCH`) — 다시 셈할 때 묶음 이름·규칙 열쇠가 같으면 이어받는다. 차례: 이름 바꾸기 → VM 옮기기 → 빼기.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields, default)]
pub struct SuggestionEdits {
    /// 묶음 이름 바꾸기(옛 이름 → 새 이름, `sg-` 앞 이름). 이미 있는 이름이면 두 묶음을 합친다.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub renames: BTreeMap<String, String>,
    /// VM을 다른 묶음으로(VM id → 묶음 이름, 없는 이름이면 새 묶음)
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub moves: BTreeMap<Uuid, String>,
    /// 뺄 규칙·고치기 열쇠([`SuggestedRule::key`]·[`SuggestedFix::key`])
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub drop: BTreeSet<String>,
}

impl SuggestionEdits {
    pub fn is_empty(&self) -> bool {
        self.renames.is_empty() && self.moves.is_empty() && self.drop.is_empty()
    }
}

/// 엔진 입력(입력 약속 — 모듈 설명)
#[derive(Debug, Clone, Copy)]
pub struct SuggestInput<'a> {
    /// 클러스터 상태(모든 VM·폴더·네트워크·그룹)
    pub world: World<'a>,
    /// 제안 범위의 NIC
    pub scope: &'a BTreeSet<NicRef>,
    /// 기간 안에서 관측된 NIC와 구간
    pub observed: &'a BTreeMap<NicRef, ObservedSpan>,
    /// 범위 VM의 기간 흐름
    pub flows: &'a [SuggestRow],
    pub window: Window,
    pub group_by: &'a GroupBy,
    /// 나가기 규칙도(+ 끝 `out drop`)
    pub egress: bool,
    /// 막힌(그리고 막힐 뻔한) 흐름도 규칙으로(확신도 낮음)
    pub include_denied: bool,
    pub edits: &'a SuggestionEdits,
}

// ---------------------------------------------------------------------------------------------------------------------
// 출력

/// 확신도(§8.5)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    High,
    Medium,
    Low,
}

/// 제안 결과
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct SuggestOutput {
    /// 실제로 쓴 묶기(`auto`면 고른 것)
    #[cfg_attr(feature = "openapi", schema(value_type = String, example = "label:tier"))]
    pub group_by: GroupBy,
    pub groups: Vec<SuggestedGroup>,
    /// 새 그룹의 규칙(그룹 차례, 그룹 안 적용 차례)
    pub rules: Vec<SuggestedRule>,
    /// 기존 그룹 고치기(좁히기·안 쓰는 규칙)
    pub fixes: Vec<SuggestedFix>,
    pub warnings: Vec<SuggestionWarning>,
    pub stats: SuggestionStats,
}

/// 묶음 하나 → 새 그룹 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SuggestedGroup {
    /// 묶음 이름(`web`)
    pub name: String,
    /// 만들 보안 그룹 이름(`sg-web`, 이미 있는 그룹과 겹치면 꼬리 숫자)
    pub security_group: String,
    /// 묶은 까닭(`label tier=web`·`folder prod`·`behavior tcp/80,tcp/443`·`vm`·`edit`)
    pub basis: String,
    pub members: Vec<GroupMember>,
    /// 구성원 NIC가 모두 주소 있는 SDN NIC — 다른 규칙이 이 그룹을 원격 그룹으로 쓴다(아니면 주소)
    pub sdn_only: bool,
}

/// 묶음의 VM과 새 그룹을 걸 NIC(그룹 없던·관측된 NIC)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GroupMember {
    pub vm: Uuid,
    pub name: String,
    pub nics: Vec<u16>,
}

/// 새 그룹의 규칙 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SuggestedRule {
    /// 고정 열쇠 `<그룹>/<in|out>/<프로토콜>/<포트|*>/<@그룹|CIDR|any>`(끝 막기는 `<그룹>/out/drop`)
    pub key: String,
    /// 보안 그룹 이름
    pub group: String,
    pub rule: Rule,
    pub confidence: Confidence,
    /// 점수(0~100)
    pub score: u8,
    /// 본 날 수(줄의 가장 큰 값)
    pub days: u32,
    /// 이 흐름이 있는 구성원 VM 수 / 구성원 VM 수
    pub members_seen: u32,
    pub members: u32,
    pub connections: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<RuleFlag>,
    /// 위쪽 흐름(연결 수 차례, 규칙마다 20개까지 — 크기 상한에 줄어듦)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<Evidence>,
    /// 이 규칙을 만든 흐름 줄 수(근거가 줄어도 그대로)
    pub flows: u32,
}

/// 규칙 표시
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum RuleFlag {
    /// 1024 이상 포트가 많아 범위 하나로(FTP·RPC?)
    DynamicPorts,
    /// 상한으로 놓친 기록이 있던 칸에서
    Sampled,
    /// 상대가 접힌 칸에서
    Folded,
    /// 막힌(막힐 뻔한) 흐름에서만
    Denied,
    /// 바깥 주소를 "어디서나"로 접음
    Anywhere,
    /// 규칙 수 상한으로 원격을 넓힘
    Widened,
}

/// 근거 흐름 한 줄
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Evidence {
    pub vm: Uuid,
    pub nic: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default, value_type = String))]
    pub peer: Option<Cidr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub peer_ref: Option<PeerRef>,
    pub proto: u8,
    pub port: u16,
    pub count: u64,
    pub first_ms: i64,
    pub last_ms: i64,
}

/// 기존 그룹 고치기의 갈래
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum FixKind {
    /// 원격을 관측된 보낸 쪽으로 좁힘(`replacement`가 규칙을 바꿈)
    Narrow,
    /// 기간 내내 맞은 적 없는 accept 규칙 빼기
    Remove,
}

/// 기존 그룹 고치기 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SuggestedFix {
    /// 고정 열쇠 `fix/<그룹>/<순번>/<narrow|remove>`
    pub key: String,
    pub kind: FixKind,
    pub group: String,
    pub group_id: Uuid,
    /// 그룹 안 규칙 순번(0부터 — 사람에게는 1부터)
    pub index: u32,
    /// 지금 규칙
    pub rule: Rule,
    /// 바꿀 규칙(좁히기 — 빼기는 비어 있음)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replacement: Vec<Rule>,
    pub confidence: Confidence,
    pub score: u8,
    pub connections: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<Evidence>,
}

/// 경고(코드 + 사람 글 + 묶음·그룹)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SuggestionWarning {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub group: Option<String>,
}

/// 경고 코드
pub mod warn {
    /// 기간이 7일보다 짧음
    pub const SHORT_WINDOW: &str = "short_window";
    /// 범위에 그룹 없는 NIC가 관측되지 않음(그룹을 걸지 않음)
    pub const UNOBSERVED_NICS: &str = "unobserved_nics";
    /// 흐름이 하나도 없음
    pub const NO_FLOWS: &str = "no_flows";
    /// 들어오기 규칙이 없는 묶음(집행하면 들어오는 새 연결이 모두 막힘)
    pub const IDLE_GROUP: &str = "idle_group";
    /// 단순 NIC 구성원 — 원격 그룹 대신 주소
    pub const SIMPLE_MEMBERS: &str = "simple_members";
    /// 규칙으로 나타낼 수 없는 프로토콜
    pub const UNSUPPORTED_PROTOCOL: &str = "unsupported_protocol";
    /// 규칙 수 상한으로 원격을 넓힘·잘라 냄
    pub const RULES_WIDENED: &str = "rules_widened";
    pub const RULES_TRUNCATED: &str = "rules_truncated";
    /// 나가기를 막는데 DNS·NTP·DHCP를 못 봄
    pub const EGRESS_SERVICES_UNSEEN: &str = "egress_services_unseen";
    /// 기존 그룹의 NIC가 기간 내내 관측되지 않아 고치기를 못 냄
    pub const FIX_UNOBSERVED: &str = "fix_unobserved";
    /// 이어받지 못한 고친 것
    pub const EDIT_IGNORED: &str = "edit_ignored";
    /// 크기 상한으로 근거를 줄임
    pub const EVIDENCE_TRIMMED: &str = "evidence_trimmed";
    /// 답하지 못한 노드가 있음(API가 더함)
    pub const INCOMPLETE_NODES: &str = "incomplete_nodes";
    /// 흐름 기록의 일부가 빠짐(노드 답 상한·보관 파일 상한 — API가 더함)
    pub const FLOWS_TRUNCATED: &str = "flows_truncated";
}

/// 셈한 양
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct SuggestionStats {
    /// 받은 흐름 줄·연결 수
    pub flows: u64,
    pub connections: u64,
    /// 범위의 NIC·관측된 NIC·새 그룹을 걸 NIC
    pub nics: u32,
    pub nics_observed: u32,
    pub nics_grouped: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SuggestError {
    #[error(
        "{0} groups would be suggested (at most {MAX_GROUPS}); narrow the scope or group by a label"
    )]
    TooManyGroups(usize),
    #[error(
        "the suggestion is {0} bytes even without evidence (at most {MAX_RESULT_BYTES}); narrow the scope"
    )]
    TooLarge(usize),
    #[error("invalid edit: {0}")]
    BadEdit(String),
}

// ---------------------------------------------------------------------------------------------------------------------
// 엔진

fn protocol_of(proto: u8) -> Option<Protocol> {
    Some(match proto {
        6 => Protocol::Tcp,
        17 => Protocol::Udp,
        1 => Protocol::Icmp,
        58 => Protocol::Icmpv6,
        _ => return None,
    })
}

fn proto_name(p: Protocol) -> &'static str {
    match p {
        Protocol::Tcp => "tcp",
        Protocol::Udp => "udp",
        Protocol::Icmp => "icmp",
        Protocol::Icmpv6 => "icmpv6",
    }
}

fn proto_rank(p: Protocol) -> u8 {
    match p {
        Protocol::Tcp => 0,
        Protocol::Udp => 1,
        Protocol::Icmp => 2,
        Protocol::Icmpv6 => 3,
    }
}

fn has_ports(p: Protocol) -> bool {
    matches!(p, Protocol::Tcp | Protocol::Udp)
}

/// 사설·링크 로컬 주소(바깥이어도 "어디서나"로 넓히지 않음)
fn is_private(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(a) => a.is_private() || a.is_link_local() || a.is_loopback(),
        IpAddr::V6(a) => {
            let s = a.segments()[0];
            (s & 0xfe00) == 0xfc00 || (s & 0xffc0) == 0xfe80 || a.is_loopback()
        }
    }
}

fn any_of(v4: bool) -> Cidr {
    if v4 {
        Cidr {
            addr: IpAddr::V4(0.into()),
            prefix: 0,
        }
    } else {
        Cidr {
            addr: IpAddr::V6(0u128.into()),
            prefix: 0,
        }
    }
}

/// 주소 체계마다 "넷"(/16·/48)과 "칸"(/24·/64) 접두사
fn net_prefix(v4: bool) -> u8 {
    if v4 { 16 } else { 48 }
}
fn block_prefix(v4: bool) -> u8 {
    if v4 { 24 } else { 64 }
}

/// 주소 모음을 접는다(§8.3): `allow_any`면 서로 다른 것이 [`EXTERNAL_ANY_ADDRS`]개 이상이거나 한 /16(/48) 넷에 들지 않으면
/// 그 체계의 "어디서나", 아니면 같은 /24(/64)에 둘 이상이면 /24, 나머지는 그대로. 돌려주는 표는 원래 범위 → 접힌 범위.
fn collapse(addrs: &BTreeSet<Cidr>, allow_any: bool) -> BTreeMap<Cidr, Cidr> {
    let mut out = BTreeMap::new();
    for v4 in [true, false] {
        let fam: Vec<Cidr> = addrs
            .iter()
            .copied()
            .filter(|c| c.addr.is_ipv4() == v4)
            .collect();
        if fam.is_empty() {
            continue;
        }
        let nets: BTreeSet<Option<Cidr>> = fam
            .iter()
            .map(|c| {
                (c.prefix >= net_prefix(v4))
                    .then(|| Cidr::network(c.addr, net_prefix(v4)))
                    .flatten()
            })
            .collect();
        let spread = nets.len() > 1 || nets.contains(&None);
        if allow_any && (fam.len() >= EXTERNAL_ANY_ADDRS || spread) {
            for c in fam {
                out.insert(c, any_of(v4));
            }
            continue;
        }
        let mut blocks: BTreeMap<Cidr, Vec<Cidr>> = BTreeMap::new();
        for c in &fam {
            match (c.prefix >= block_prefix(v4))
                .then(|| Cidr::network(c.addr, block_prefix(v4)))
                .flatten()
            {
                Some(b) => blocks.entry(b).or_default().push(*c),
                None => {
                    out.insert(*c, *c);
                }
            }
        }
        for (block, members) in blocks {
            let wide = members.len() >= 2;
            for c in members {
                out.insert(c, if wide { block } else { c });
            }
        }
    }
    out
}

/// `inner`가 `outer` 안에 든다
fn within(inner: &Cidr, outer: &Cidr) -> bool {
    outer.prefix <= inner.prefix && outer.contains(inner.addr)
}

/// 원격(규칙 하나의 원격 칸)
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Remote {
    /// 원격 그룹 이름
    Group(String),
    Cidr(Cidr),
    /// 어디서나(원격 칸 없음 — 다 접힌 상대)
    Any,
}

impl Remote {
    fn key(&self) -> String {
        match self {
            Remote::Group(g) => format!("@{g}"),
            Remote::Cidr(c) => c.to_string(),
            Remote::Any => "any".into(),
        }
    }

    /// 넓은 원격이 이것을 덮는다(그룹은 그룹끼리만 — 주소 집합이 바뀌므로)
    fn covered_by(&self, other: &Remote) -> bool {
        match (self, other) {
            (_, Remote::Any) => !matches!(self, Remote::Any),
            (Remote::Cidr(a), Remote::Cidr(b)) => a != b && within(a, b),
            _ => false,
        }
    }
}

/// 흐름 줄의 보낸 쪽(들어오기) 또는 받는 쪽(나가기)
#[derive(Debug, Clone)]
enum Party {
    /// 제안 묶음의 구성원 NIC
    Member(usize, Option<Cidr>),
    /// 제안 구성원이 아닌 VM의 NIC(그 NIC의 그룹)
    Outside {
        groups: Vec<String>,
        addr: Option<Cidr>,
    },
    /// 주소 그대로(LB·노드·못 찾는 VM)
    Fixed(Option<Cidr>),
    /// 바깥 주소(접기 대상)
    External { addr: Option<Cidr>, private: bool },
}

/// 묶음 초안
#[derive(Debug, Clone)]
struct Draft {
    name: String,
    basis: String,
    vms: Vec<Uuid>,
}

/// 이름을 그룹 이름 규칙에 맞게(소문자·숫자·`-`, 앞뒤 `-` 없이, 50자)
fn sanitize(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out: String = out.trim_matches('-').chars().take(MAX_GROUP_NAME).collect();
    out.trim_end_matches('-').to_string()
}

/// 구성원 이름의 가장 긴 공통 머리에서 끝 숫자·`-`·`_`·`.`을 뗀 것(`web-01`·`web-02` → `web`)
fn common_name(names: &[&str]) -> String {
    let Some(first) = names.first() else {
        return String::new();
    };
    let mut len = first.len();
    for n in &names[1..] {
        len = len.min(
            first
                .bytes()
                .zip(n.bytes())
                .take_while(|(a, b)| a == b)
                .count(),
        );
    }
    while !first.is_char_boundary(len) {
        len -= 1;
    }
    let head = first[..len]
        .trim_end_matches(|c: char| c.is_ascii_digit() || c == '-' || c == '_' || c == '.');
    sanitize(head)
}

/// 자카드 닮음 ≥ 0.75(둘 다 비면 같음)
fn similar<T: Ord>(a: &BTreeSet<T>, b: &BTreeSet<T>) -> bool {
    let inter = a.intersection(b).count();
    let union = a.len() + b.len() - inter;
    union == 0 || inter * 4 >= union * 3
}

/// 단일 연결 묶기(차례대로 — 결정적): 같은 묶음의 첫 구성원 차례로 돌려준다
fn single_linkage<T: Ord>(sigs: &[BTreeSet<T>]) -> Vec<Vec<usize>> {
    let mut parent: Vec<usize> = (0..sigs.len()).collect();
    fn root(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    for i in 0..sigs.len() {
        for j in i + 1..sigs.len() {
            if similar(&sigs[i], &sigs[j]) {
                let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                if a != b {
                    parent[a.max(b)] = a.min(b);
                }
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..sigs.len() {
        let r = root(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    groups.into_values().collect()
}

struct Engine<'a> {
    input: &'a SuggestInput<'a>,
    vms: BTreeMap<Uuid, &'a Vm>,
    sdn: BTreeSet<&'a str>,
    /// 구성원 NIC 후보(VM → NIC 순번들)
    candidates: BTreeMap<Uuid, Vec<u16>>,
    /// NIC → 그 NIC의 흐름 줄(입력 차례와 상관없게 열쇠 차례로)
    rows: BTreeMap<NicRef, Vec<&'a SuggestRow>>,
    warnings: Vec<SuggestionWarning>,
}

fn warning(code: &str, message: impl Into<String>, group: Option<&str>) -> SuggestionWarning {
    SuggestionWarning {
        code: code.into(),
        message: message.into(),
        group: group.map(str::to_string),
    }
}

impl<'a> Engine<'a> {
    fn nic(&self, nic: NicRef) -> Option<&'a NicSpec> {
        self.vms.get(&nic.vm)?.spec.nics.get(nic.index as usize)
    }

    fn counts(&self, row: &SuggestRow) -> bool {
        match row.record.key.verdict {
            Verdict::Allow | Verdict::Observe => true,
            Verdict::Deny | Verdict::WouldDeny => self.input.include_denied,
        }
    }

    /// 묶는 데 쓰는 날 수 문턱(2일, 기간이 2일보다 짧으면 1일)
    fn day_floor(&self) -> u32 {
        if self.input.window.secs() >= 2 * 86_400 {
            2
        } else {
            1
        }
    }

    fn vm_rows(&self, vm: Uuid, dir: FlowDir) -> impl Iterator<Item = &'a SuggestRow> + '_ {
        self.candidates
            .get(&vm)
            .into_iter()
            .flatten()
            .flat_map(move |nic| {
                self.rows
                    .get(&NicRef {
                        vm,
                        index: u32::from(*nic),
                    })
                    .into_iter()
                    .flatten()
                    .copied()
            })
            .filter(move |r| r.record.key.dir == dir && self.counts(r))
    }

    fn members_sorted(&self) -> Vec<&'a Vm> {
        let mut out: Vec<&Vm> = self.candidates.keys().map(|id| self.vms[id]).collect();
        out.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        out
    }

    /// auto(§8.2-4): 레이블 키 → 폴더 → 행동
    fn auto(&self, vms: &[&Vm]) -> GroupBy {
        let n = vms.len();
        let mut keys: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        let mut present: BTreeMap<&str, usize> = BTreeMap::new();
        for vm in vms {
            for (k, v) in &vm.labels {
                keys.entry(k).or_default().insert(v);
                *present.entry(k).or_default() += 1;
            }
        }
        let mut fit: Vec<&str> = keys
            .iter()
            .filter(|(k, vals)| present[*k] * 5 >= n * 4 && vals.len() >= 2 && vals.len() * 2 <= n)
            .map(|(k, _)| *k)
            .collect();
        const PREFERRED: [&str; 4] = ["tier", "role", "app", "k8s.orbivisor.io/role"];
        fit.sort_by_key(|k| {
            (
                PREFERRED
                    .iter()
                    .position(|p| p == k)
                    .unwrap_or(PREFERRED.len()),
                *k,
            )
        });
        if let Some(k) = fit.first() {
            return GroupBy::Label((*k).to_string());
        }
        let folders: BTreeSet<Option<Uuid>> = vms.iter().map(|vm| vm.spec.folder).collect();
        if folders.len() >= 2 {
            GroupBy::Folder
        } else {
            GroupBy::Behavior
        }
    }

    /// `key`가 (묶는 값, 묶음 이름, 까닭)을 준다. 묶음은 처음 나온 차례.
    fn by_key(vms: &[&Vm], key: impl Fn(&Vm) -> (String, String, String)) -> Vec<Draft> {
        let mut out: Vec<Draft> = Vec::new();
        let mut at: BTreeMap<String, usize> = BTreeMap::new();
        for vm in vms {
            let (value, name, basis) = key(vm);
            match at.get(&value) {
                Some(i) => out[*i].vms.push(vm.id),
                None => {
                    at.insert(value, out.len());
                    out.push(Draft {
                        name,
                        basis,
                        vms: vec![vm.id],
                    });
                }
            }
        }
        out
    }

    fn by_label(vms: &[&Vm], key: &str) -> Vec<Draft> {
        Self::by_key(vms, |vm| match vm.labels.get(key) {
            Some(v) => (v.clone(), v.clone(), format!("label {key}={v}")),
            None => (
                "\0".into(),
                "unlabeled".into(),
                format!("label {key} missing"),
            ),
        })
    }

    fn by_folder(&self, vms: &[&Vm]) -> Vec<Draft> {
        let names: BTreeMap<Uuid, &str> = self
            .input
            .world
            .folders
            .iter()
            .map(|f| (f.id, f.spec.name.as_str()))
            .collect();
        Self::by_key(vms, |vm| match vm.spec.folder {
            Some(f) => {
                let name = names.get(&f).copied().unwrap_or("folder");
                (f.to_string(), name.to_string(), format!("folder {name}"))
            }
            None => (String::new(), "root".into(), "folder /".into()),
        })
    }

    /// 행동 닮음(§8.2-3): 서버는 들어오기 `(proto, port)` 집합, 손님은 나가기 `(proto, port, 상대 묶음)` 집합
    fn by_behavior(&self, vms: &[&Vm]) -> Vec<Draft> {
        let floor = self.day_floor();
        let sig_in = |vm: &Vm| -> BTreeSet<(u8, u16)> {
            self.vm_rows(vm.id, FlowDir::In)
                .filter(|r| r.days.max(1) >= floor)
                .map(|r| (r.record.key.proto, r.record.key.port))
                .collect()
        };
        let ins: Vec<BTreeSet<(u8, u16)>> = vms.iter().map(|vm| sig_in(vm)).collect();
        let servers: Vec<usize> = (0..vms.len()).filter(|i| !ins[*i].is_empty()).collect();
        let clients: Vec<usize> = (0..vms.len()).filter(|i| ins[*i].is_empty()).collect();
        let server_sigs: Vec<_> = servers.iter().map(|i| ins[*i].clone()).collect();
        let server_clusters: Vec<Vec<usize>> = single_linkage(&server_sigs)
            .into_iter()
            .map(|c| c.into_iter().map(|j| servers[j]).collect())
            .collect();
        let mut cluster_of: BTreeMap<Uuid, usize> = BTreeMap::new();
        for (ci, c) in server_clusters.iter().enumerate() {
            for i in c {
                cluster_of.insert(vms[*i].id, ci);
            }
        }
        let client_sigs: Vec<BTreeSet<(u8, u16, String)>> = clients
            .iter()
            .map(|i| {
                self.vm_rows(vms[*i].id, FlowDir::Out)
                    .filter(|r| r.days.max(1) >= floor)
                    .map(|r| {
                        let peer = match &r.record.peer_ref {
                            Some(PeerRef {
                                kind: PeerKind::Vm,
                                id: Some(id),
                                ..
                            }) => match cluster_of.get(id) {
                                Some(c) => format!("g{c}"),
                                None => format!("vm{id}"),
                            },
                            _ => "ext".into(),
                        };
                        (r.record.key.proto, r.record.key.port, peer)
                    })
                    .collect()
            })
            .collect();
        let client_clusters: Vec<Vec<usize>> = single_linkage(&client_sigs)
            .into_iter()
            .map(|c| c.into_iter().map(|j| clients[j]).collect())
            .collect();
        let mut out = Vec::new();
        for c in server_clusters.into_iter().chain(client_clusters) {
            let services: Vec<String> = ins[c[0]]
                .iter()
                .take(6)
                .map(|(p, port)| match protocol_of(*p) {
                    Some(proto) if has_ports(proto) => format!("{}/{port}", proto_name(proto)),
                    Some(proto) => proto_name(proto).to_string(),
                    None => format!("ip/{p}"),
                })
                .collect();
            let names: Vec<&str> = c.iter().map(|i| vms[*i].name.as_str()).collect();
            out.push(Draft {
                name: common_name(&names),
                basis: if services.is_empty() {
                    "behavior client".into()
                } else {
                    format!("behavior {}", services.join(","))
                },
                vms: c.iter().map(|i| vms[*i].id).collect(),
            });
        }
        out
    }

    fn by_vm(vms: &[&Vm]) -> Vec<Draft> {
        vms.iter()
            .map(|vm| Draft {
                name: vm.name.clone(),
                basis: "vm".into(),
                vms: vec![vm.id],
            })
            .collect()
    }

    /// 이름을 규칙에 맞추고 겹치지 않게(빈 이름은 `group-<n>`, 겹치면 `-2`·`-3`)
    fn name_drafts(drafts: &mut [Draft], sanitize_names: bool) {
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for (i, d) in drafts.iter_mut().enumerate() {
            let mut base = if sanitize_names {
                sanitize(&d.name)
            } else {
                d.name.clone()
            };
            if base.is_empty() {
                base = format!("group-{}", i + 1);
            }
            let mut name = base.clone();
            let mut n = 2;
            while seen.contains(&name) {
                name = format!("{base}-{n}");
                n += 1;
            }
            seen.insert(name.clone());
            d.name = name;
        }
    }

    /// 고친 것(이름 바꾸기 → 옮기기)
    fn edit(&mut self, drafts: &mut Vec<Draft>) -> Result<(), SuggestError> {
        let edits = self.input.edits;
        let mut ignored = 0usize;
        for (old, new) in &edits.renames {
            if validate_name(&format!("sg-{new}")).is_err() {
                return Err(SuggestError::BadEdit(format!(
                    "group name {new:?} must be lowercase letters, digits and '-'"
                )));
            }
            let Some(from) = drafts.iter().position(|d| &d.name == old) else {
                ignored += 1;
                continue;
            };
            match drafts.iter().position(|d| &d.name == new) {
                Some(to) if to != from => {
                    let moved = std::mem::take(&mut drafts[from].vms);
                    drafts[to].vms.extend(moved);
                }
                _ => drafts[from].name = new.clone(),
            }
        }
        for (vm, target) in &edits.moves {
            if validate_name(&format!("sg-{target}")).is_err() {
                return Err(SuggestError::BadEdit(format!(
                    "group name {target:?} must be lowercase letters, digits and '-'"
                )));
            }
            let Some(from) = drafts.iter().position(|d| d.vms.contains(vm)) else {
                ignored += 1;
                continue;
            };
            drafts[from].vms.retain(|v| v != vm);
            match drafts.iter_mut().find(|d| &d.name == target) {
                Some(d) => d.vms.push(*vm),
                None => drafts.push(Draft {
                    name: target.clone(),
                    basis: "edit".into(),
                    vms: vec![*vm],
                }),
            }
        }
        drafts.retain(|d| !d.vms.is_empty());
        if ignored > 0 {
            self.warnings.push(warning(
                warn::EDIT_IGNORED,
                format!("{ignored} edit(s) no longer match a group or VM and were ignored"),
                None,
            ));
        }
        Ok(())
    }

    fn party(&self, row: &SuggestRow, member_of: &BTreeMap<NicRef, usize>) -> Party {
        let addr = row.record.key.peer;
        match &row.record.peer_ref {
            Some(PeerRef {
                kind: PeerKind::Vm,
                id: Some(id),
                nic,
            }) if self.vms.contains_key(id) => {
                let Some(nic) = nic else {
                    return Party::Outside {
                        groups: vec![],
                        addr,
                    };
                };
                let at = NicRef {
                    vm: *id,
                    index: u32::from(*nic),
                };
                match member_of.get(&at) {
                    Some(g) => Party::Member(*g, addr),
                    None => Party::Outside {
                        groups: self
                            .nic(at)
                            .map(|n| n.security_groups.clone())
                            .unwrap_or_default(),
                        addr,
                    },
                }
            }
            Some(PeerRef {
                kind:
                    PeerKind::Vm
                    | PeerKind::VmHidden
                    | PeerKind::Lb
                    | PeerKind::LbMonitor
                    | PeerKind::Node,
                ..
            }) => Party::Fixed(addr),
            other => Party::External {
                addr,
                private: matches!(
                    other,
                    Some(PeerRef {
                        kind: PeerKind::ExternalPrivate,
                        ..
                    })
                ) || addr.is_some_and(|c| is_private(c.addr)),
            },
        }
    }
}

/// 묶음 하나의 한 방향 규칙을 셈하는 중간 결과: (프로토콜, 원격) → 포트 → 줄
type Entries<'r> = BTreeMap<(Protocol, Remote), BTreeMap<u16, Vec<&'r SuggestRow>>>;

/// 규칙 초안(확신도 셈 전)
struct RuleDraft<'r> {
    rule: Rule,
    key: String,
    rows: Vec<&'r SuggestRow>,
    dynamic: bool,
    anywhere: bool,
    widened: bool,
}

fn rule_key(group: &str, rule: &Rule, remote: &Remote) -> String {
    let dir = match rule.direction {
        Direction::In => "in",
        Direction::Out => "out",
    };
    let proto = rule.protocol.map_or("all", proto_name);
    let ports = rule
        .ports
        .map_or_else(|| "*".to_string(), |p| p.to_string());
    format!("{group}/{dir}/{proto}/{ports}/{}", remote.key())
}

/// 점수(§8.5): 0.5 × min(1, 날/7) + 0.3 × (본 구성원/구성원) + 0.2 × min(1, log10(연결)/3)
fn score(days: u32, seen: u32, members: u32, connections: u64) -> u8 {
    let d = (f64::from(days) / 7.0).min(1.0);
    let m = if members == 0 {
        0.0
    } else {
        f64::from(seen) / f64::from(members)
    };
    let c = ((connections.max(1) as f64).log10() / 3.0).min(1.0);
    ((0.5 * d + 0.3 * m + 0.2 * c) * 100.0)
        .round()
        .clamp(0.0, 100.0) as u8
}

fn confidence(score: u8, short: bool, low: bool) -> Confidence {
    if low {
        Confidence::Low
    } else if score >= HIGH_SCORE && !short {
        Confidence::High
    } else if score >= MEDIUM_SCORE {
        Confidence::Medium
    } else {
        Confidence::Low
    }
}

fn evidence(rows: &[&SuggestRow], n: usize) -> Vec<Evidence> {
    let mut sorted: Vec<&SuggestRow> = rows.to_vec();
    sorted.sort_by(|a, b| {
        b.record
            .count
            .cmp(&a.record.count)
            .then_with(|| a.record.key.cmp(&b.record.key))
    });
    sorted
        .into_iter()
        .take(n)
        .map(|r| Evidence {
            vm: r.record.key.vm,
            nic: r.record.key.nic,
            peer: r.record.key.peer,
            peer_ref: r.record.peer_ref.clone(),
            proto: r.record.key.proto,
            port: r.record.key.port,
            count: r.record.count,
            first_ms: r.record.first_ms,
            last_ms: r.record.last_ms,
        })
        .collect()
}

/// 포트 모음 → 범위(이어진 포트는 하나로, 1024 이상이 32개 넘으면 그것들은 최소~최대 하나 — 동적)
fn port_ranges(ports: &BTreeSet<u16>) -> Vec<(PortRange, bool)> {
    let high: Vec<u16> = ports
        .iter()
        .copied()
        .filter(|p| *p >= DYNAMIC_PORT_MIN)
        .collect();
    let dynamic = high.len() > DYNAMIC_PORTS;
    let mut out: Vec<(PortRange, bool)> = Vec::new();
    for p in ports
        .iter()
        .copied()
        .filter(|p| *p != 0 && (!dynamic || *p < DYNAMIC_PORT_MIN))
    {
        match out.last_mut() {
            Some((r, false)) if r.end.checked_add(1) == Some(p) => r.end = p,
            _ => out.push((PortRange { start: p, end: p }, false)),
        }
    }
    if dynamic {
        out.push((
            PortRange {
                start: high[0],
                end: high[high.len() - 1],
            },
            true,
        ));
    }
    out
}

/// 엔진. 모듈 설명의 차례대로.
pub fn suggest(input: &SuggestInput<'_>) -> Result<SuggestOutput, SuggestError> {
    let world = input.world;
    let vms: BTreeMap<Uuid, &Vm> = world.vms.iter().map(|vm| (vm.id, vm)).collect();
    let sdn: BTreeSet<&str> = world
        .networks
        .iter()
        .filter(|n| n.spec.is_sdn())
        .map(|n| n.name.as_str())
        .collect();
    let mut rows: BTreeMap<NicRef, Vec<&SuggestRow>> = BTreeMap::new();
    for r in input.flows {
        rows.entry(NicRef {
            vm: r.record.key.vm,
            index: u32::from(r.record.key.nic),
        })
        .or_default()
        .push(r);
    }
    for list in rows.values_mut() {
        list.sort_by(|a, b| {
            a.record
                .key
                .cmp(&b.record.key)
                .then_with(|| a.record.count.cmp(&b.record.count))
                .then_with(|| a.record.first_ms.cmp(&b.record.first_ms))
        });
    }
    let mut e = Engine {
        input,
        vms,
        sdn,
        candidates: BTreeMap::new(),
        rows,
        warnings: Vec::new(),
    };
    let short = input.window.secs() < WEEK_SECS;
    if short {
        e.warnings.push(warning(
            warn::SHORT_WINDOW,
            format!(
                "the window is {:.1} days, shorter than a week: weekly jobs (weekend work, backups) may be missing; no rule is rated high",
                input.window.secs() as f64 / 86_400.0
            ),
            None,
        ));
    }
    if input.flows.is_empty() {
        e.warnings.push(warning(
            warn::NO_FLOWS,
            "no flows were recorded for the scope in this window",
            None,
        ));
    }
    // (1) 구성원 NIC 후보
    let mut unobserved = 0u32;
    for nic in input.scope {
        let Some(spec) = e.nic(*nic) else { continue };
        if spec.network == USER_NETWORK || !spec.security_groups.is_empty() {
            continue;
        }
        if input.observed.contains_key(nic) {
            e.candidates
                .entry(nic.vm)
                .or_default()
                .push(u16::try_from(nic.index).unwrap_or(u16::MAX));
        } else {
            unobserved += 1;
        }
    }
    if unobserved > 0 {
        e.warnings.push(warning(
            warn::UNOBSERVED_NICS,
            format!("{unobserved} NIC(s) without a security group were not observed in this window and get no group"),
            None,
        ));
    }
    // (2) 묶음
    let members = e.members_sorted();
    let group_by = match input.group_by {
        GroupBy::Auto => e.auto(&members),
        other => other.clone(),
    };
    let mut drafts = match &group_by {
        GroupBy::Label(k) => Engine::by_label(&members, k),
        GroupBy::Folder => e.by_folder(&members),
        GroupBy::Behavior | GroupBy::Auto => e.by_behavior(&members),
        GroupBy::None => Engine::by_vm(&members),
    };
    Engine::name_drafts(&mut drafts, true);
    e.edit(&mut drafts)?;
    if drafts.len() > MAX_GROUPS {
        return Err(SuggestError::TooManyGroups(drafts.len()));
    }
    let existing: BTreeSet<&str> = world.groups.iter().map(|g| g.name.as_str()).collect();
    let mut taken: BTreeSet<String> = BTreeSet::new();
    let mut groups: Vec<SuggestedGroup> = Vec::new();
    let mut member_of: BTreeMap<NicRef, usize> = BTreeMap::new();
    for (gi, d) in drafts.iter().enumerate() {
        let base = format!("sg-{}", d.name);
        let mut sg = base.clone();
        let mut n = 2;
        while existing.contains(sg.as_str()) || taken.contains(&sg) {
            sg = format!("{base}-{n}");
            n += 1;
        }
        taken.insert(sg.clone());
        let mut vms_sorted: Vec<&Vm> = d.vms.iter().map(|id| e.vms[id]).collect();
        vms_sorted.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        let mut sdn_only = true;
        let mut ms = Vec::new();
        for vm in vms_sorted {
            let nics = e.candidates[&vm.id].clone();
            for nic in &nics {
                let at = NicRef {
                    vm: vm.id,
                    index: u32::from(*nic),
                };
                member_of.insert(at, gi);
                if let Some(spec) = e.nic(at) {
                    sdn_only &= e.sdn.contains(spec.network.as_str()) && !spec.ips.is_empty();
                }
            }
            ms.push(GroupMember {
                vm: vm.id,
                name: vm.name.clone(),
                nics,
            });
        }
        groups.push(SuggestedGroup {
            name: d.name.clone(),
            security_group: sg,
            basis: d.basis.clone(),
            members: ms,
            sdn_only,
        });
    }
    for g in groups.iter().filter(|g| !g.sdn_only) {
        e.warnings.push(warning(
            warn::SIMPLE_MEMBERS,
            format!(
                "{} has members on simple (non-SDN) networks: rules naming it use their observed addresses instead of a remote group",
                g.security_group
            ),
            Some(&g.security_group),
        ));
    }
    // (3) 새 그룹 규칙
    let existing_members = group_members(world.vms, world.networks);
    let mut unsupported: BTreeSet<u8> = BTreeSet::new();
    let mut rules: Vec<SuggestedRule> = Vec::new();
    for g in &groups {
        let member_ids: BTreeSet<Uuid> = g.members.iter().map(|m| m.vm).collect();
        let dirs: &[FlowDir] = if input.egress {
            &[FlowDir::In, FlowDir::Out]
        } else {
            &[FlowDir::In]
        };
        let mut drafted: Vec<RuleDraft<'_>> = Vec::new();
        let mut widened = false;
        for widen in [false, true] {
            drafted.clear();
            for dir in dirs {
                let mut by_service: BTreeMap<(Protocol, u16), Vec<&SuggestRow>> = BTreeMap::new();
                for id in &member_ids {
                    for r in e.vm_rows(*id, *dir) {
                        match protocol_of(r.record.key.proto) {
                            Some(p) => by_service
                                .entry((p, if has_ports(p) { r.record.key.port } else { 0 }))
                                .or_default()
                                .push(r),
                            None => {
                                unsupported.insert(r.record.key.proto);
                            }
                        }
                    }
                }
                let entries = remotes(
                    &e,
                    &groups,
                    &member_of,
                    &existing_members,
                    by_service,
                    widen,
                );
                drafted.extend(draft_rules(&g.security_group, *dir, entries, widen));
            }
            let total = drafted.len() + usize::from(input.egress);
            if total <= MAX_RULES || widen {
                widened = widen;
                break;
            }
        }
        if widened {
            e.warnings.push(warning(
                warn::RULES_WIDENED,
                format!(
                    "{} needed more than {MAX_RULES} rules: addresses were widened to whole address families",
                    g.security_group
                ),
                Some(&g.security_group),
            ));
        }
        let n = u32::try_from(g.members.len()).unwrap_or(u32::MAX);
        let mut scored: Vec<SuggestedRule> = drafted
            .into_iter()
            .map(|d| {
                let days = d.rows.iter().map(|r| r.days.max(1)).max().unwrap_or(1);
                let seen: BTreeSet<Uuid> = d.rows.iter().map(|r| r.record.key.vm).collect();
                let seen = u32::try_from(seen.len()).unwrap_or(u32::MAX);
                let connections: u64 = d.rows.iter().map(|r| r.record.count).sum();
                let denied = d
                    .rows
                    .iter()
                    .all(|r| matches!(r.record.key.verdict, Verdict::Deny | Verdict::WouldDeny));
                let s = score(days, seen, n, connections);
                let mut flags = Vec::new();
                if d.dynamic {
                    flags.push(RuleFlag::DynamicPorts);
                }
                if d.rows.iter().any(|r| r.record.sampled) {
                    flags.push(RuleFlag::Sampled);
                }
                if d.rows.iter().any(|r| r.record.folded) {
                    flags.push(RuleFlag::Folded);
                }
                if denied {
                    flags.push(RuleFlag::Denied);
                }
                if d.anywhere {
                    flags.push(RuleFlag::Anywhere);
                }
                if d.widened {
                    flags.push(RuleFlag::Widened);
                }
                SuggestedRule {
                    key: d.key,
                    group: g.security_group.clone(),
                    confidence: confidence(s, short, d.dynamic || denied),
                    rule: d.rule,
                    score: s,
                    days,
                    members_seen: seen,
                    members: n,
                    connections,
                    flags,
                    evidence: evidence(&d.rows, EVIDENCE_PER_RULE),
                    flows: u32::try_from(d.rows.len()).unwrap_or(u32::MAX),
                }
            })
            .collect();
        // 차례: 들어오기 → 나가기, 그 안에서 확신도 높음 먼저, 그다음 프로토콜·포트·원격(모두 accept라 뜻은 같음)
        scored.sort_by(|a, b| {
            let k = |r: &SuggestedRule| {
                (
                    r.rule.direction == Direction::Out,
                    r.confidence,
                    r.rule.protocol.map_or(9, proto_rank),
                    r.rule.ports.map_or(0, |p| p.start),
                    r.key.clone(),
                )
            };
            k(a).cmp(&k(b))
        });
        if scored.len() + usize::from(input.egress) > MAX_RULES {
            let keep = MAX_RULES - usize::from(input.egress);
            let mut by_conf = scored.clone();
            by_conf.sort_by(|a, b| a.confidence.cmp(&b.confidence).then(b.score.cmp(&a.score)));
            let kept: BTreeSet<String> = by_conf.into_iter().take(keep).map(|r| r.key).collect();
            scored.retain(|r| kept.contains(&r.key));
            e.warnings.push(warning(
                warn::RULES_TRUNCATED,
                format!(
                    "{} still needed more than {MAX_RULES} rules: the least confident ones were left out",
                    g.security_group
                ),
                Some(&g.security_group),
            ));
        }
        if !scored.iter().any(|r| r.rule.direction == Direction::In) {
            e.warnings.push(warning(
                warn::IDLE_GROUP,
                format!(
                    "{} has no inbound rule: once enforced, every new inbound connection to its members is blocked",
                    g.security_group
                ),
                Some(&g.security_group),
            ));
        }
        if input.egress {
            let seen = |p: Protocol, port: u16| {
                scored.iter().any(|r| {
                    r.rule.direction == Direction::Out
                        && r.rule.protocol == Some(p)
                        && r.rule
                            .ports
                            .is_some_and(|x| (x.start..=x.end).contains(&port))
                })
            };
            let missing: Vec<&str> = [
                ("DNS", seen(Protocol::Udp, 53) || seen(Protocol::Tcp, 53)),
                ("NTP", seen(Protocol::Udp, 123)),
                ("DHCP", seen(Protocol::Udp, 67)),
            ]
            .into_iter()
            .filter(|(_, s)| !s)
            .map(|(n, _)| n)
            .collect();
            if !missing.is_empty() {
                e.warnings.push(warning(
                    warn::EGRESS_SERVICES_UNSEEN,
                    format!(
                        "{}: outbound {} not seen — once enforced they are blocked (e.g. name resolution fails)",
                        g.security_group,
                        missing.join(", ")
                    ),
                    Some(&g.security_group),
                ));
            }
            let drop = Rule {
                direction: Direction::Out,
                action: Action::Drop,
                protocol: None,
                ports: None,
                remote: None,
                remote_group: None,
            };
            scored.push(SuggestedRule {
                key: format!("{}/out/drop", g.security_group),
                group: g.security_group.clone(),
                rule: drop,
                confidence: Confidence::High,
                score: 100,
                days: 0,
                members_seen: 0,
                members: n,
                connections: 0,
                flags: vec![],
                evidence: vec![],
                flows: 0,
            });
        }
        rules.extend(scored);
    }
    for p in unsupported {
        e.warnings.push(warning(
            warn::UNSUPPORTED_PROTOCOL,
            format!("IP protocol {p} cannot be expressed as a rule (tcp, udp, icmp, icmpv6 only) and was left out"),
            None,
        ));
    }
    // (4) 기존 그룹 고치기
    let mut fixes = fixes(&mut e, short);
    // 사람이 뺀 규칙·고치기
    if !input.edits.drop.is_empty() {
        let before = rules.len() + fixes.len();
        rules.retain(|r| !input.edits.drop.contains(&r.key));
        fixes.retain(|f| !input.edits.drop.contains(&f.key));
        let gone = before - rules.len() - fixes.len();
        if gone < input.edits.drop.len() {
            e.warnings.push(warning(
                warn::EDIT_IGNORED,
                format!(
                    "{} dropped rule key(s) no longer match a rule",
                    input.edits.drop.len() - gone
                ),
                None,
            ));
        }
    }
    let stats = SuggestionStats {
        flows: input.flows.len() as u64,
        connections: input.flows.iter().map(|r| r.record.count).sum(),
        nics: u32::try_from(input.scope.len()).unwrap_or(u32::MAX),
        nics_observed: u32::try_from(
            input
                .scope
                .iter()
                .filter(|n| input.observed.contains_key(n))
                .count(),
        )
        .unwrap_or(u32::MAX),
        nics_grouped: u32::try_from(member_of.len()).unwrap_or(u32::MAX),
    };
    let mut out = SuggestOutput {
        group_by,
        groups,
        rules,
        fixes,
        warnings: e.warnings,
        stats,
    };
    fit(&mut out)?;
    Ok(out)
}

/// 서비스마다 보낸 쪽을 원격으로(§8.3-2) 바꿔 (프로토콜, 원격) → 포트 → 줄로 모은다. `widen`이면 주소 원격을 그 체계의
/// "어디서나"로(규칙 상한).
fn remotes<'r>(
    e: &Engine<'r>,
    groups: &[SuggestedGroup],
    member_of: &BTreeMap<NicRef, usize>,
    existing: &crate::security_group::GroupMembers,
    by_service: BTreeMap<(Protocol, u16), Vec<&'r SuggestRow>>,
    widen: bool,
) -> Entries<'r> {
    let mut entries: Entries<'r> = BTreeMap::new();
    for ((proto, port), list) in by_service {
        let parties: Vec<Party> = list.iter().map(|r| e.party(r, member_of)).collect();
        // 범위 밖 VM이 모두 같은 기존 그룹이면 그 그룹(구성원 주소가 모두 풀릴 때)
        let outside: Vec<&Vec<String>> = parties
            .iter()
            .filter_map(|p| match p {
                Party::Outside { groups, .. } => Some(groups),
                _ => None,
            })
            .collect();
        let common: Option<String> = outside.first().and_then(|first| {
            first
                .iter()
                .filter(|g| outside.iter().all(|o| o.contains(g)))
                .filter(|g| {
                    existing.unresolved.get(g.as_str()).copied().unwrap_or(0) == 0
                        && existing
                            .addrs
                            .get(g.as_str())
                            .is_some_and(|a| !a.is_empty())
                })
                .min()
                .cloned()
        });
        // 바깥 주소 접기(공인은 "어디서나"까지, 사설은 /24까지)
        let mut public = BTreeSet::new();
        let mut private = BTreeSet::new();
        let mut external_any = false;
        for p in &parties {
            if let Party::External { addr, private: pv } = p {
                match addr {
                    Some(c) if *pv => {
                        private.insert(*c);
                    }
                    Some(c) => {
                        public.insert(*c);
                    }
                    None => external_any = true,
                }
            }
        }
        let mut folded = collapse(&public, true);
        folded.extend(collapse(&private, false));
        let cidr = |c: Option<Cidr>| match c {
            Some(c) if widen => Remote::Cidr(any_of(c.addr.is_ipv4())),
            Some(c) => Remote::Cidr(c),
            None => Remote::Any,
        };
        let mut per_row: Vec<Remote> = parties
            .iter()
            .map(|p| match p {
                Party::Member(h, addr) => {
                    if groups[*h].sdn_only {
                        Remote::Group(groups[*h].security_group.clone())
                    } else {
                        cidr(*addr)
                    }
                }
                Party::Outside { addr, .. } => match &common {
                    Some(g) => Remote::Group(g.clone()),
                    None => cidr(*addr),
                },
                Party::Fixed(addr) => cidr(*addr),
                Party::External { addr, .. } => match addr {
                    _ if external_any => Remote::Any,
                    Some(c) => cidr(folded.get(c).copied()),
                    None => Remote::Any,
                },
            })
            .collect();
        // 넓은 원격이 덮는 좁은 원격은 그 넓은 것으로
        let distinct: BTreeSet<Remote> = per_row.iter().cloned().collect();
        for r in &mut per_row {
            if let Some(wider) = distinct.iter().find(|w| r.covered_by(w)) {
                *r = wider.clone();
            }
        }
        for (row, remote) in list.into_iter().zip(per_row) {
            entries
                .entry((proto, remote))
                .or_default()
                .entry(port)
                .or_default()
                .push(row);
        }
    }
    entries
}

fn draft_rules<'r>(
    group: &str,
    dir: FlowDir,
    entries: Entries<'r>,
    widen: bool,
) -> Vec<RuleDraft<'r>> {
    let direction = match dir {
        FlowDir::In => Direction::In,
        FlowDir::Out => Direction::Out,
    };
    let mut out = Vec::new();
    for ((proto, remote), ports) in entries {
        // ICMP 형 칸은 없다 — 본 형은 모두 프로토콜 하나로(§8.3-5)
        let ranges: Vec<(Option<PortRange>, bool, Vec<&SuggestRow>)> = if has_ports(proto) {
            let set: BTreeSet<u16> = ports.keys().copied().collect();
            port_ranges(&set)
                .into_iter()
                .map(|(range, dynamic)| {
                    let rows: Vec<&SuggestRow> = ports
                        .iter()
                        .filter(|(p, _)| (range.start..=range.end).contains(*p))
                        .flat_map(|(_, rows)| rows.iter().copied())
                        .collect();
                    (Some(range), dynamic, rows)
                })
                .filter(|(_, _, rows)| !rows.is_empty())
                .collect()
        } else {
            vec![(None, false, ports.into_values().flatten().collect())]
        };
        let (remote_cidr, remote_group) = match &remote {
            Remote::Group(g) => (None, Some(g.clone())),
            Remote::Cidr(c) => (Some(*c), None),
            Remote::Any => (None, None),
        };
        // icmp는 IPv4, icmpv6은 IPv6 원격만(규칙 검사와 같게)
        if let Some(c) = remote_cidr
            && matches!(
                (proto, c.addr),
                (Protocol::Icmp, IpAddr::V6(_)) | (Protocol::Icmpv6, IpAddr::V4(_))
            )
        {
            continue;
        }
        let anywhere = matches!(remote, Remote::Any) || remote_cidr.is_some_and(|c| c.prefix == 0);
        for (ports, dynamic, rows) in ranges {
            let rule = Rule {
                direction,
                action: Action::Accept,
                protocol: Some(proto),
                ports,
                remote: remote_cidr,
                remote_group: remote_group.clone(),
            };
            out.push(RuleDraft {
                key: rule_key(group, &rule, &remote),
                rule,
                rows,
                dynamic,
                anywhere,
                widened: widen && remote_cidr.is_some(),
            });
        }
    }
    out
}

/// 기존 그룹 고치기(§8.4): 범위 NIC에 걸린 그룹마다, 그 그룹을 건 모든 NIC가 범위 안이고 기간 내내 관측되었을 때만
fn fixes(e: &mut Engine<'_>, short: bool) -> Vec<SuggestedFix> {
    let input = e.input;
    let window = input.window;
    let full = |nic: &NicRef| {
        input.scope.contains(nic)
            && input.observed.get(nic).is_some_and(|s| {
                s.from <= window.from.saturating_add(COVERAGE_SLACK_SECS)
                    && s.to.saturating_add(COVERAGE_SLACK_SECS) >= window.to
            })
    };
    let mut names: BTreeSet<&str> = BTreeSet::new();
    for nic in input.scope {
        if let Some(spec) = e.nic(*nic) {
            names.extend(spec.security_groups.iter().map(String::as_str));
        }
    }
    let window_days = u32::try_from(window.secs() / 86_400).unwrap_or(u32::MAX);
    let mut out = Vec::new();
    for g in input
        .world
        .groups
        .iter()
        .filter(|g| names.contains(g.name.as_str()))
    {
        let mut carriers: Vec<NicRef> = Vec::new();
        for vm in input.world.vms.iter().filter(|vm| !vm.spec.template) {
            for (i, nic) in vm.spec.nics.iter().enumerate() {
                if nic.network != USER_NETWORK && nic.security_groups.contains(&g.name) {
                    carriers.push(NicRef {
                        vm: vm.id,
                        index: i as u32,
                    });
                }
            }
        }
        let missing = carriers.iter().filter(|n| !full(n)).count();
        if missing > 0 {
            e.warnings.push(warning(
                warn::FIX_UNOBSERVED,
                format!(
                    "{missing} NIC(s) with security group {} were not observed for the whole window: no narrowing or unused-rule fixes",
                    g.name
                ),
                Some(&g.name),
            ));
            continue;
        }
        let carrier_vms: BTreeSet<Uuid> = carriers.iter().map(|n| n.vm).collect();
        let members = u32::try_from(carrier_vms.len()).unwrap_or(u32::MAX);
        let hits: Vec<&SuggestRow> = carriers
            .iter()
            .flat_map(|n| e.rows.get(n).into_iter().flatten().copied())
            .filter(|r| r.record.key.verdict == Verdict::Allow && r.record.key.rule.is_group(g.id))
            .collect();
        for (i, rule) in g.spec.rules.iter().enumerate() {
            if rule.action != Action::Accept {
                continue;
            }
            let mine: Vec<&SuggestRow> = hits
                .iter()
                .copied()
                .filter(|r| matches!(&r.record.key.rule, RuleRef::Group { index, .. } if usize::from(*index) == i))
                .collect();
            let index = u32::try_from(i).unwrap_or(u32::MAX);
            if mine.is_empty() {
                let s = u8::try_from((u64::from(window_days) * 100 / 7).min(100)).unwrap_or(100);
                out.push(SuggestedFix {
                    key: format!("fix/{}/{i}/remove", g.name),
                    kind: FixKind::Remove,
                    group: g.name.clone(),
                    group_id: g.id,
                    index,
                    rule: rule.clone(),
                    replacement: vec![],
                    confidence: confidence(s, short, false),
                    score: s,
                    connections: 0,
                    evidence: vec![],
                });
                continue;
            }
            if let Some(replacement) = narrow(rule, &mine) {
                let days = mine.iter().map(|r| r.days.max(1)).max().unwrap_or(1);
                let seen: BTreeSet<Uuid> = mine.iter().map(|r| r.record.key.vm).collect();
                let connections: u64 = mine.iter().map(|r| r.record.count).sum();
                let s = score(days, seen.len() as u32, members, connections);
                out.push(SuggestedFix {
                    key: format!("fix/{}/{i}/narrow", g.name),
                    kind: FixKind::Narrow,
                    group: g.name.clone(),
                    group_id: g.id,
                    index,
                    rule: rule.clone(),
                    replacement,
                    confidence: confidence(s, short, mine.iter().any(|r| r.record.folded)),
                    score: s,
                    connections,
                    evidence: evidence(&mine, EVIDENCE_PER_RULE),
                });
            }
        }
    }
    out
}

/// 맞은 흐름의 상대가 규칙 원격(없음 또는 /24·/64보다 넓은 것)보다 좁으면 좁힌 규칙들(원격마다 하나, [`MAX_NARROWED_RULES`]까지)
fn narrow(rule: &Rule, hits: &[&SuggestRow]) -> Option<Vec<Rule>> {
    // 이미 /24(/64)만큼 좁은 원격은 더 좁히지 않는다(관측 기간의 손님 몇에 맞춰 버리지 않게)
    if rule.remote_group.is_some()
        || rule
            .remote
            .is_some_and(|c| c.prefix >= block_prefix(c.addr.is_ipv4()))
    {
        return None;
    }
    let mut addrs = BTreeSet::new();
    for r in hits {
        addrs.insert(r.record.key.peer?);
    }
    let all_private = addrs.iter().all(|c| is_private(c.addr));
    let folded: BTreeSet<Cidr> = collapse(&addrs, !all_private).into_values().collect();
    if folded.iter().any(|c| c.prefix == 0) || folded.len() > MAX_NARROWED_RULES {
        return None;
    }
    if let Some(outer) = rule.remote
        && (!folded.iter().all(|c| within(c, &outer)) || folded.iter().all(|c| *c == outer))
    {
        return None;
    }
    Some(
        folded
            .into_iter()
            .map(|c| Rule {
                remote: Some(c),
                ..rule.clone()
            })
            .collect(),
    )
}

fn json_len<T: Serialize>(v: &T) -> usize {
    serde_json::to_vec(v).map_or(usize::MAX, |b| b.len())
}

/// 크기 상한(§8.5): 근거 합 64 KiB, 결과 256 KiB — 넘으면 규칙마다 근거를 줄인다(20 → 10 → 5 → 2 → 1 → 0).
fn fit(out: &mut SuggestOutput) -> Result<(), SuggestError> {
    let evidence_len = |o: &SuggestOutput| -> usize {
        o.rules.iter().map(|r| json_len(&r.evidence)).sum::<usize>()
            + o.fixes.iter().map(|f| json_len(&f.evidence)).sum::<usize>()
    };
    let mut trimmed = false;
    for keep in [10, 5, 2, 1, 0] {
        if evidence_len(out) <= MAX_EVIDENCE_BYTES && json_len(out) <= MAX_RESULT_BYTES {
            break;
        }
        trimmed = true;
        for r in &mut out.rules {
            r.evidence.truncate(keep);
        }
        for f in &mut out.fixes {
            f.evidence.truncate(keep);
        }
    }
    if trimmed {
        out.warnings.push(warning(
            warn::EVIDENCE_TRIMMED,
            "evidence was shortened to keep the suggestion within its size limit",
            None,
        ));
    }
    let len = json_len(out);
    if len > MAX_RESULT_BYTES {
        return Err(SuggestError::TooLarge(len));
    }
    Ok(())
}

/// 제안을 셈한 입력의 지문(stale 판정 — §8.6): 범위 NIC의 VM(레이블·폴더·NIC의 네트워크·그룹·주소)과, 그 NIC가 건
/// 그룹·제안이 만들거나 가리키는 이름의 그룹(스펙). 이 가운데 하나라도 바뀌면 지문이 바뀐다(VM 상태·다른 그룹은 상관없음).
pub fn fingerprint(world: &World<'_>, scope: &BTreeSet<NicRef>, out: &SuggestOutput) -> String {
    let mut names: BTreeSet<&str> = BTreeSet::new();
    for g in &out.groups {
        names.insert(&g.security_group);
    }
    for r in &out.rules {
        if let Some(g) = &r.rule.remote_group {
            names.insert(g);
        }
    }
    for f in &out.fixes {
        names.insert(&f.group);
    }
    let vm_ids: BTreeSet<Uuid> = scope.iter().map(|n| n.vm).collect();
    let mut vms = Vec::new();
    for vm in world.vms.iter().filter(|vm| vm_ids.contains(&vm.id)) {
        for nic in &vm.spec.nics {
            names.extend(nic.security_groups.iter().map(String::as_str));
        }
        let nics: Vec<_> = vm
            .spec
            .nics
            .iter()
            .map(|n| (&n.network, &n.security_groups, &n.ips))
            .collect();
        vms.push((vm.id, &vm.labels, vm.spec.folder, nics));
    }
    vms.sort_by_key(|v| v.0);
    let mut groups: Vec<(&Uuid, &str, &SecurityGroupSpec)> = world
        .groups
        .iter()
        .filter(|g| names.contains(g.name.as_str()))
        .map(|g| (&g.id, g.name.as_str(), &g.spec))
        .collect();
    groups.sort_by_key(|g| *g.0);
    let scope: Vec<&NicRef> = scope.iter().collect();
    let scope: Vec<(Uuid, u32)> = scope.iter().map(|n| (n.vm, n.index)).collect();
    let bytes = serde_json::to_vec(&(scope, vms, groups)).unwrap_or_default();
    let digest = ring::digest::digest(&ring::digest::SHA256, &bytes);
    digest.as_ref()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// 제안이 만들 그룹 문서(돌려 보기·적용·시험): 새 그룹마다 규칙을 차례대로 담은 스펙
pub fn group_specs(out: &SuggestOutput) -> Vec<(String, SecurityGroupSpec)> {
    out.groups
        .iter()
        .map(|g| {
            (
                g.security_group.clone(),
                SecurityGroupSpec {
                    description: Some(format!("suggested from flows ({})", g.basis)).map(|d| {
                        d.chars()
                            .take(crate::security_group::MAX_DESCRIPTION)
                            .collect()
                    }),
                    rules: out
                        .rules
                        .iter()
                        .filter(|r| r.group == g.security_group)
                        .map(|r| r.rule.clone())
                        .collect(),
                    mode: Default::default(),
                    folder: None,
                },
            )
        })
        .collect()
}

#[cfg(test)]
mod tests;
