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
}
