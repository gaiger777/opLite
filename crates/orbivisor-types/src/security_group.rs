//! 보안 그룹: VM NIC에 거는 방화벽 규칙 묶음. 노드가 nftables bridge 규칙으로 적용한다.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::flow::{LogTag, RuleRef, Verdict};
use crate::network::Network;
use crate::resource::{Kind, Resource, ResourceSpec};
use crate::vm::Vm;

/// 그룹 하나의 최대 규칙 수
pub const MAX_RULES: usize = 200;

/// 설명의 최대 글자 수
pub const MAX_DESCRIPTION: usize = 200;

pub type SecurityGroup = Resource<SecurityGroupSpec, SecurityGroupStatus>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct SecurityGroupSpec {
    /// 200자 이하
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub description: Option<String>,
    /// 적힌 순서대로 보고 처음 맞는 규칙을 따른다(200개 이하).
    #[serde(default)]
    pub rules: Vec<Rule>,
    /// `enforce`(기본 — 비면 쓰지 않음) 또는 `audit`(계획 89, 기능 `sg-audit`): 기록만 그룹의 `drop` 규칙은 막지 않고
    /// 기록한 뒤 통과시킨다. NIC의 그룹이 모두 기록만이면 들어오기 기본 막기도 기록하고 통과.
    #[serde(default, skip_serializing_if = "SecurityGroupMode::is_enforce")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub mode: SecurityGroupMode,
    /// 든 폴더(계획 102-3 — 네트워크 폴더나 공간). 없으면 루트(공용: 공간 구성원이 보고 NIC에 건다). 옛 노드는 이 칸을
    /// 풀지 못하므로 모든 노드가 `spaces-only`를 알 때만 쓴다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub folder: Option<uuid::Uuid>,
}

/// 보안 그룹의 집행 모드(계획 89 §7.2)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum SecurityGroupMode {
    /// 규칙대로 막는다.
    #[default]
    Enforce,
    /// 막을 것을 기록하고 통과시킨다(판정 `would_deny`).
    Audit,
}

impl SecurityGroupMode {
    pub fn is_enforce(&self) -> bool {
        *self == SecurityGroupMode::Enforce
    }
}

impl ResourceSpec for SecurityGroupSpec {
    const KIND: Kind = Kind::SecurityGroup;
    type Status = SecurityGroupStatus;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct SecurityGroupStatus {
    /// 이 그룹을 건 VM NIC 수(계획 66 §11.4). API가 응답에서만 채운다(Raft에 쓰지 않는다).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub nics: Option<SecurityGroupNics>,
    /// 다른 그룹의 규칙이 이 그룹을 원격 그룹으로 가리킬 때, 주소를 모으지 못한 구성원 NIC 수(계획 89 §7.1 — 단순 NIC와
    /// 주소 없는 SDN NIC; 원격 그룹 규칙에 맞지 않는다). API가 응답에서만 채운다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub unresolved_members: Option<usize>,
}

/// 보안 그룹을 건 NIC 수: 단순 NIC(노드 nftables)와 SDN NIC(OVN ACL)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SecurityGroupNics {
    pub simple: usize,
    pub sdn: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub direction: Direction,
    pub action: Action,
    /// 없으면 모든 프로토콜
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub protocol: Option<Protocol>,
    /// 목적지 포트 `"22"` 또는 `"8000-8080"`. tcp·udp에서만.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, value_type = String, example = "8000-8080")
    )]
    pub ports: Option<PortRange>,
    /// `in`이면 보낸 쪽, `out`이면 받는 쪽 주소(CIDR). 없으면 어디든.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, value_type = String, example = "10.0.0.0/8")
    )]
    pub remote: Option<Cidr>,
    /// 원격 그룹(계획 89, 기능 `sg-remote-group`): 이 이름의 그룹을 건 SDN NIC의 주소(`ips`). 자기 그룹도 된다. 단순 NIC
    /// 구성원은 주소가 없어 들지 않는다. `remote`와 함께 쓸 수 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, example = "web")
    )]
    pub remote_group: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// VM으로 들어옴
    In,
    /// VM에서 나감
    Out,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Accept,
    Drop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Tcp,
    Udp,
    Icmp,
    Icmpv6,
}

/// NIC 하나의 보안 그룹을 펼친 것(계획 66 §11): NIC의 그룹 순서 → 그룹 안 순서로 이은 규칙. 없는 그룹이 하나라도
/// 있으면 찾은 그룹의 규칙 뒤에 나가기 막기를 더한다(들어오기는 원래 기본 막기). nftables(단순 NIC)와 OVN ACL(SDN NIC)이
/// 같은 함수로 펼쳐 같은 뜻이 된다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NicPolicy {
    /// 찾은 그룹의 id(NIC의 순서)
    pub groups: Vec<uuid::Uuid>,
    /// 찾지 못한 그룹 이름(NIC의 순서)
    pub missing: Vec<String>,
    pub rules: Vec<Rule>,
    /// `rules[i]`가 나온 자리(같은 길이, 계획 89 — 기록 꼬리표·기록만 펼치기)
    pub origins: Vec<RuleOrigin>,
    /// 들어오기 기본 막기도 기록만(계획 89 §7.2): 찾은 그룹이 하나 이상이고 모두 `audit`이며 없는 그룹이 없을 때만.
    /// 하나라도 집행이면 이미 집행 중인 NIC를 느슨하게 하지 않는다.
    pub audit_default_in: bool,
}

/// 펼친 규칙 하나가 나온 자리
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleOrigin {
    /// 그룹 `id`의 `index`번(0부터) 규칙. `audit`은 그 그룹이 기록만인지.
    Group {
        id: uuid::Uuid,
        index: usize,
        audit: bool,
    },
    /// 없는 그룹이 낀 NIC의 끝 나가기 막기
    Missing,
}

/// 그룹마다 원격 그룹으로 쓸 구성원 주소(계획 89 §7.1 — [`group_members`])
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupMembers {
    /// 그룹 이름 → 그 그룹을 건 SDN NIC의 주소(겹침 없이 정렬)
    pub addrs: BTreeMap<String, BTreeSet<IpAddr>>,
    /// 그룹 이름 → 주소를 모으지 못한 구성원 NIC 수(단순 NIC, 주소 없는 SDN NIC)
    pub unresolved: BTreeMap<String, usize>,
}

impl GroupMembers {
    /// 그룹 `name`의 구성원 주소에 `ip`가 있다(IPv4에 대응한 IPv6 주소는 IPv4로 본다).
    pub fn contains(&self, name: &str, ip: IpAddr) -> bool {
        self.addrs
            .get(name)
            .is_some_and(|a| a.contains(&ip.to_canonical()))
    }
}

/// 클러스터의 VM NIC에서 그룹마다 구성원 주소를 모은다(순수 함수). SDN 네트워크(`networks`에서 `sdn`) NIC의 `ips`만 넣는다 —
/// 단순 NIC는 스펙에 주소가 없고 보낸 IP 위조를 막지 않아 정체가 약하다(설계 §7.1). 그런 NIC와 주소 없는 SDN NIC는
/// `unresolved`로 센다.
pub fn group_members(vms: &[Vm], networks: &[Network]) -> GroupMembers {
    let sdn: BTreeSet<&str> = networks
        .iter()
        .filter(|n| n.spec.is_sdn())
        .map(|n| n.name.as_str())
        .collect();
    let mut out = GroupMembers::default();
    for nic in vms.iter().flat_map(|v| v.spec.nics.iter()) {
        let resolved = sdn.contains(nic.network.as_str()) && !nic.ips.is_empty();
        for name in &nic.security_groups {
            if resolved {
                out.addrs
                    .entry(name.clone())
                    .or_default()
                    .extend(nic.ips.iter().map(|ip| ip.to_canonical()));
            } else {
                *out.unresolved.entry(name.clone()).or_default() += 1;
            }
        }
    }
    out
}

impl NicPolicy {
    /// 같은 뜻의 NIC를 묶는 열쇠: 찾은 그룹 id(순서대로)와 없는 그룹 이름. 같은 열쇠면 같은 규칙이다.
    pub fn key(&self) -> String {
        let mut out: Vec<String> = self.groups.iter().map(|g| g.to_string()).collect();
        out.extend(self.missing.iter().map(|m| format!("missing:{m}")));
        out.join(",")
    }
}

impl NicPolicy {
    /// 펼친 규칙 `i`가 기록만 그룹의 `drop`이라 막지 않고 기록만 하는지(판정 `would_deny`)
    pub fn would_deny(&self, i: usize) -> bool {
        self.rules[i].action == Action::Drop
            && matches!(
                self.origins.get(i),
                Some(RuleOrigin::Group { audit: true, .. })
            )
    }

    /// 펼친 규칙 `i`에 맞은 새 연결의 기록 꼬리표(계획 89 §4.1)
    pub fn tag(&self, i: usize) -> LogTag {
        let verdict = match self.rules[i].action {
            Action::Accept => Verdict::Allow,
            Action::Drop if self.would_deny(i) => Verdict::WouldDeny,
            Action::Drop => Verdict::Deny,
        };
        let rule = match self.origins.get(i) {
            Some(RuleOrigin::Group { id, index, .. }) => RuleRef::group(*id, *index),
            Some(RuleOrigin::Missing) | None => RuleRef::Missing,
        };
        LogTag { verdict, rule }
    }

    /// `direction` 쪽으로 이 NIC를 지나는 `protocol`·목적지 포트 `port`·상대 주소 `peer`(들어오기면 보낸 주소, 나가기면 받는
    /// 주소)의 새 연결을 처음 맞는 규칙으로 판정한다. 맞는 것이 없으면 들어오기는 막음(모두 기록만이면 `would_deny`),
    /// 나가기는 보냄. 원격 그룹 규칙은 `members`의 주소로 본다. 그룹이 없는 NIC는 거르지 않으므로 부르는 쪽이 먼저 본다.
    pub fn judge(
        &self,
        direction: Direction,
        protocol: Protocol,
        port: u16,
        peer: IpAddr,
        members: &GroupMembers,
    ) -> LogTag {
        self.decide(direction, protocol, port, peer, members).0
    }

    /// [`judge`](Self::judge)와 같고, 맞은 규칙의 펼친 순번(`rules[i]` — 기본 판정이면 없음)도 준다(돌려 보기가 판정한 그룹을
    /// 찾는다 — 계획 89-7).
    pub fn decide(
        &self,
        direction: Direction,
        protocol: Protocol,
        port: u16,
        peer: IpAddr,
        members: &GroupMembers,
    ) -> (LogTag, Option<usize>) {
        let found = self.rules.iter().position(|r| {
            r.direction == direction
                && r.protocol.is_none_or(|p| p == protocol)
                && r.ports.is_none_or(|p| (p.start..=p.end).contains(&port))
                && r.remote.is_none_or(|c| c.contains(peer))
                && r.remote_group
                    .as_deref()
                    .is_none_or(|g| members.contains(g, peer))
        });
        let tag = match (found, direction) {
            (Some(i), _) => self.tag(i),
            (None, Direction::In) => LogTag {
                verdict: if self.audit_default_in {
                    Verdict::WouldDeny
                } else {
                    Verdict::Deny
                },
                rule: RuleRef::DefaultIn,
            },
            (None, Direction::Out) => LogTag {
                verdict: Verdict::Allow,
                rule: RuleRef::DefaultOut,
            },
        };
        (tag, found)
    }

    /// 이 NIC로 **들어오는** `protocol`·목적지 포트 `port`·출발 주소 `src`의 패킷이 지나가는지(처음 맞는 `in` 규칙, 맞는
    /// 것이 없으면 막음 — 기록만으로 통과하는 것도 지나감). 부하 분산기의 보안 그룹 경고(계획 67 §7.3)가 쓴다.
    pub fn admits_in(
        &self,
        protocol: Protocol,
        port: u16,
        src: IpAddr,
        members: &GroupMembers,
    ) -> bool {
        self.judge(Direction::In, protocol, port, src, members)
            .verdict
            != Verdict::Deny
    }

    /// 이 NIC에서 **나가는** `protocol`·목적지 포트 `port`·받는 주소 `dst`의 패킷이 지나가는지(처음 맞는 `out` 규칙, 맞는
    /// 것이 없으면 보냄).
    pub fn admits_out(
        &self,
        protocol: Protocol,
        port: u16,
        dst: IpAddr,
        members: &GroupMembers,
    ) -> bool {
        self.judge(Direction::Out, protocol, port, dst, members)
            .verdict
            != Verdict::Deny
    }

    /// 원격 그룹으로 가리키는 그룹 이름(규칙 차례, 겹침 없이)
    pub fn remote_groups(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for g in self.rules.iter().filter_map(|r| r.remote_group.as_deref()) {
            if !out.contains(&g) {
                out.push(g);
            }
        }
        out
    }
}

/// NIC의 그룹 이름 목록 `nic_groups`를 클러스터의 그룹 `groups`로 펼친다([`NicPolicy`]).
pub fn nic_policy(nic_groups: &[String], groups: &[SecurityGroup]) -> NicPolicy {
    let mut policy = NicPolicy {
        groups: Vec::new(),
        missing: Vec::new(),
        rules: Vec::new(),
        origins: Vec::new(),
        audit_default_in: false,
    };
    let mut all_audit = true;
    for name in nic_groups {
        match groups.iter().find(|g| &g.name == name) {
            Some(g) => {
                let audit = g.spec.mode == SecurityGroupMode::Audit;
                all_audit &= audit;
                policy.groups.push(g.id);
                policy.rules.extend(g.spec.rules.iter().cloned());
                policy
                    .origins
                    .extend((0..g.spec.rules.len()).map(|index| RuleOrigin::Group {
                        id: g.id,
                        index,
                        audit,
                    }));
            }
            None => policy.missing.push(name.clone()),
        }
    }
    if !policy.missing.is_empty() {
        policy.rules.push(Rule {
            direction: Direction::Out,
            action: Action::Drop,
            protocol: None,
            ports: None,
            remote: None,
            remote_group: None,
        });
        policy.origins.push(RuleOrigin::Missing);
    }
    policy.audit_default_in = all_audit && !policy.groups.is_empty() && policy.missing.is_empty();
    policy
}

impl SecurityGroupSpec {
    pub fn validate(&self) -> Result<(), SecurityGroupError> {
        if let Some(d) = &self.description
            && d.chars().count() > MAX_DESCRIPTION
        {
            return Err(SecurityGroupError::LongDescription);
        }
        if self.rules.len() > MAX_RULES {
            return Err(SecurityGroupError::TooManyRules);
        }
        for (i, rule) in self.rules.iter().enumerate() {
            // 규칙 번호는 1부터(oplctl `rule rm`과 같다)
            rule.validate()
                .map_err(|reason| SecurityGroupError::Rule(i + 1, reason))?;
        }
        Ok(())
    }
}

impl Rule {
    fn validate(&self) -> Result<(), RuleError> {
        if let Some(ports) = self.ports {
            ports.check()?;
            if !matches!(self.protocol, Some(Protocol::Tcp | Protocol::Udp)) {
                return Err(RuleError::PortsNeedTcpOrUdp);
            }
        }
        if let Some(remote) = self.remote {
            remote.check()?;
        }
        if let Some(group) = &self.remote_group {
            if self.remote.is_some() {
                return Err(RuleError::RemoteConflict);
            }
            if crate::resource::validate_name(group).is_err() {
                return Err(RuleError::BadRemoteGroup(group.clone()));
            }
        }
        match (self.protocol, self.remote.map(|c| c.addr)) {
            (Some(Protocol::Icmp), Some(IpAddr::V6(_))) => Err(RuleError::IcmpWithIpv6),
            (Some(Protocol::Icmpv6), Some(IpAddr::V4(_))) => Err(RuleError::Icmpv6WithIpv4),
            _ => Ok(()),
        }
    }
}

/// 목적지 포트 범위. `"22"` 또는 `"8000-8080"`으로 직렬화한다(1~65535, 시작 ≤ 끝).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PortRange {
    pub start: u16,
    pub end: u16,
}

impl PortRange {
    fn check(self) -> Result<(), RuleError> {
        if self.start == 0 || self.start > self.end {
            return Err(RuleError::BadPorts(self.to_string()));
        }
        Ok(())
    }
}

impl FromStr for PortRange {
    type Err = RuleError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || RuleError::BadPorts(s.to_string());
        let (start, end) = s.split_once('-').unwrap_or((s, s));
        let range = PortRange {
            start: parse_digits(start).ok_or_else(err)?,
            end: parse_digits(end).ok_or_else(err)?,
        };
        range.check().map_err(|_| err())?;
        Ok(range)
    }
}

impl fmt::Display for PortRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.start == self.end {
            write!(f, "{}", self.start)
        } else {
            write!(f, "{}-{}", self.start, self.end)
        }
    }
}

impl TryFrom<String> for PortRange {
    type Error = RuleError;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        s.parse()
    }
}

impl From<PortRange> for String {
    fn from(p: PortRange) -> String {
        p.to_string()
    }
}

/// IP 주소 범위. `"10.0.0.0/8"`, `"2001:db8::/32"`로 직렬화한다.
/// 접두사를 빼면 주소 하나(/32, /128)이고, 접두사 밖의 비트가 켜져 있으면 받지 않는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Cidr {
    pub addr: IpAddr,
    pub prefix: u8,
}

impl Cidr {
    fn max_prefix(addr: IpAddr) -> u8 {
        match addr {
            IpAddr::V4(_) => 32,
            IpAddr::V6(_) => 128,
        }
    }

    /// 접두사 밖(호스트) 비트의 마스크. 128비트를 모두 밀면 넘치므로 그때는 전부.
    pub(crate) fn host_mask(self) -> u128 {
        let max = Self::max_prefix(self.addr);
        1u128
            .checked_shl(u32::from(max - self.prefix))
            .map_or(u128::MAX, |b| b - 1)
    }

    pub(crate) fn bits(addr: IpAddr) -> u128 {
        match addr {
            IpAddr::V4(a) => u128::from(u32::from(a)),
            IpAddr::V6(a) => u128::from(a),
        }
    }

    fn check(self) -> Result<(), RuleError> {
        if self.prefix > Self::max_prefix(self.addr) {
            return Err(RuleError::BadCidr(self.to_string()));
        }
        if Self::bits(self.addr) & self.host_mask() != 0 {
            return Err(RuleError::HostBits(self.to_string()));
        }
        Ok(())
    }

    /// 주소 `addr`이 든 `/prefix` 망(호스트 비트를 지운 범위). 접두사가 주소보다 길면 None.
    pub fn network(addr: IpAddr, prefix: u8) -> Option<Cidr> {
        if prefix > Self::max_prefix(addr) {
            return None;
        }
        let mask = Cidr { addr, prefix }.host_mask();
        let bits = Self::bits(addr) & !mask;
        let addr = match addr {
            IpAddr::V4(_) => IpAddr::V4((bits as u32).into()),
            IpAddr::V6(_) => IpAddr::V6(bits.into()),
        };
        Some(Cidr { addr, prefix })
    }

    /// `ip`가 이 범위 안에 있다. IPv4에 대응한 IPv6 주소(`::ffff:a.b.c.d`)는 IPv4로 본다.
    pub fn contains(&self, ip: IpAddr) -> bool {
        let ip = ip.to_canonical();
        ip.is_ipv4() == self.addr.is_ipv4()
            && Self::bits(ip) & !self.host_mask() == Self::bits(self.addr)
    }

    /// 두 범위가 겹친다(같은 체계이고 한쪽이 다른 쪽의 망 주소를 품음).
    pub fn overlaps(&self, other: &Cidr) -> bool {
        self.contains(other.addr) || other.contains(self.addr)
    }
}

impl FromStr for Cidr {
    type Err = RuleError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || RuleError::BadCidr(s.to_string());
        let (addr, prefix) = match s.split_once('/') {
            Some((addr, prefix)) => (addr, Some(prefix)),
            None => (s, None),
        };
        let addr: IpAddr = addr.parse().map_err(|_| err())?;
        let prefix = match prefix {
            Some(p) => parse_digits(p).ok_or_else(err)?,
            None => u16::from(Self::max_prefix(addr)),
        };
        let cidr = Cidr {
            addr,
            prefix: u8::try_from(prefix).map_err(|_| err())?,
        };
        cidr.check().map_err(|e| match e {
            RuleError::HostBits(_) => RuleError::HostBits(s.to_string()),
            _ => err(),
        })?;
        Ok(cidr)
    }
}

impl fmt::Display for Cidr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.addr, self.prefix)
    }
}

impl TryFrom<String> for Cidr {
    type Error = RuleError;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        s.parse()
    }
}

impl From<Cidr> for String {
    fn from(c: Cidr) -> String {
        c.to_string()
    }
}

/// 10진 숫자만(부호·공백 없이) 받는다. u16을 넘으면 None.
fn parse_digits(s: &str) -> Option<u16> {
    if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SecurityGroupError {
    #[error("description must be at most {MAX_DESCRIPTION} characters")]
    LongDescription,
    #[error("a security group can have at most {MAX_RULES} rules")]
    TooManyRules,
    #[error("rule {0}: {1}")]
    Rule(usize, RuleError),
}

/// 규칙 하나의 문제. `SecurityGroupError::Rule`이 규칙 번호를 붙인다.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RuleError {
    #[error("invalid ports {0:?}: use a port like \"22\" or a range like \"8000-8080\" (1-65535)")]
    BadPorts(String),
    #[error("invalid CIDR {0:?}: use an address like \"10.0.0.0/8\" or \"2001:db8::/32\"")]
    BadCidr(String),
    #[error("CIDR {0:?} has bits set after the prefix length")]
    HostBits(String),
    #[error("ports can only be used with protocol tcp or udp")]
    PortsNeedTcpOrUdp,
    #[error("protocol icmp can only be used with an IPv4 remote; use icmpv6 for IPv6")]
    IcmpWithIpv6,
    #[error("protocol icmpv6 can only be used with an IPv6 remote; use icmp for IPv4")]
    Icmpv6WithIpv4,
    #[error("remote and remote_group cannot be used together")]
    RemoteConflict,
    #[error("invalid remote group name {0:?}")]
    BadRemoteGroup(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rule(json: serde_json::Value) -> Rule {
        serde_json::from_value(json).unwrap()
    }

    fn group(rules: Vec<Rule>) -> SecurityGroupSpec {
        SecurityGroupSpec {
            description: None,
            rules,
            mode: SecurityGroupMode::Enforce,
            folder: None,
        }
    }

    #[test]
    fn kind_is_security_group() {
        assert_eq!(
            serde_json::to_value(Kind::SecurityGroup).unwrap(),
            "security-group"
        );
        assert_eq!(Kind::SecurityGroup.as_str(), "security-group");
    }

    #[test]
    fn spec_round_trips_and_omits_empty_fields() {
        let json = json!({
            "description": "web servers",
            "rules": [
                { "direction": "in", "action": "accept", "protocol": "tcp", "ports": "80", "remote": "0.0.0.0/0" },
                { "direction": "in", "action": "accept", "protocol": "tcp", "ports": "8000-8080", "remote": "2001:db8::/32" },
                { "direction": "out", "action": "drop", "protocol": "udp", "ports": "53" },
                { "direction": "in", "action": "accept", "protocol": "icmpv6" },
                { "direction": "out", "action": "drop" }
            ]
        });
        let spec: SecurityGroupSpec = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(spec.validate(), Ok(()));
        assert_eq!(serde_json::to_value(&spec).unwrap(), json);
        assert_eq!(
            spec.rules[1],
            Rule {
                direction: Direction::In,
                action: Action::Accept,
                protocol: Some(Protocol::Tcp),
                ports: Some(PortRange {
                    start: 8000,
                    end: 8080
                }),
                remote: Some(Cidr {
                    addr: "2001:db8::".parse().unwrap(),
                    prefix: 32
                }),
                remote_group: None,
            }
        );

        // 빈 그룹: 설명·규칙 없이 읽고, 쓸 때 설명은 빠진다.
        let empty: SecurityGroupSpec = serde_json::from_value(json!({})).unwrap();
        assert_eq!(empty, group(vec![]));
        assert_eq!(
            serde_json::to_value(&empty).unwrap(),
            json!({ "rules": [] })
        );
        assert_eq!(
            serde_json::to_value(SecurityGroupStatus::default()).unwrap(),
            json!({})
        );
    }

    #[cfg(feature = "openapi")]
    #[test]
    fn openapi_shows_ports_and_remote_as_strings() {
        let schema = serde_json::to_value(<Rule as utoipa::PartialSchema>::schema()).unwrap();
        for field in ["ports", "remote"] {
            assert_eq!(schema["properties"][field]["type"], "string", "{schema}");
        }
        assert_eq!(schema["required"], json!(["direction", "action"]));
    }

    #[test]
    fn rejects_unknown_fields_and_values() {
        for bad in [
            json!({ "rules": [], "policy": "drop" }),
            json!({ "rules": [{ "direction": "in", "action": "accept", "port": "22" }] }),
            json!({ "rules": [{ "direction": "both", "action": "accept" }] }),
            json!({ "rules": [{ "direction": "in", "action": "reject" }] }),
            json!({ "rules": [{ "direction": "in", "action": "accept", "protocol": "sctp" }] }),
            json!({ "rules": [{ "action": "accept" }] }),
        ] {
            assert!(
                serde_json::from_value::<SecurityGroupSpec>(bad.clone()).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn port_ranges_parse_and_format() {
        for (text, start, end) in [
            ("22", 22, 22),
            ("1", 1, 1),
            ("65535", 65535, 65535),
            ("8000-8080", 8000, 8080),
            ("1-65535", 1, 65535),
            ("5-5", 5, 5),
        ] {
            let p: PortRange = text.parse().unwrap();
            assert_eq!(p, PortRange { start, end }, "{text}");
        }
        // 같은 시작·끝은 한 포트로 쓴다.
        assert_eq!("5-5".parse::<PortRange>().unwrap().to_string(), "5");
        assert_eq!(PortRange { start: 1, end: 2 }.to_string(), "1-2");
        for bad in [
            "", "0", "65536", "0-10", "10-9", "-", "1-", "-1", "+22", " 22", "22 ", "1-2-3", "a",
            "1-65536",
        ] {
            assert_eq!(
                bad.parse::<PortRange>(),
                Err(RuleError::BadPorts(bad.into())),
                "{bad:?}"
            );
        }
        assert!(serde_json::from_value::<PortRange>(json!(22)).is_err());
        assert!(serde_json::from_value::<PortRange>(json!("0")).is_err());
    }

    #[test]
    fn cidrs_contain_addresses_in_their_prefix() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let c: Cidr = "10.0.0.0/8".parse().unwrap();
        assert!(c.contains(ip("10.0.0.0")));
        assert!(c.contains(ip("10.255.255.255")));
        assert!(!c.contains(ip("11.0.0.0")));
        assert!(!c.contains(ip("::a00:1")));
        // IPv6 소켓으로 받은 IPv4 연결
        assert!(c.contains(ip("::ffff:10.1.2.3")));
        let one: Cidr = "192.168.1.5".parse().unwrap();
        assert!(one.contains(ip("192.168.1.5")));
        assert!(!one.contains(ip("192.168.1.4")));
        let all: Cidr = "0.0.0.0/0".parse().unwrap();
        assert!(all.contains(ip("1.2.3.4")));
        assert!(!all.contains(ip("2001:db8::1")));
        let v6: Cidr = "2001:db8::/32".parse().unwrap();
        assert!(v6.contains(ip("2001:db8:ffff::1")));
        assert!(!v6.contains(ip("2001:db9::1")));
        assert!("::/0".parse::<Cidr>().unwrap().contains(ip("fe80::1")));
    }

    /// 주소와 접두사로 그 주소가 든 망을 만든다(호스트 비트를 지움).
    #[test]
    fn network_of_an_address_clears_host_bits() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let net = |a: &str, p| Cidr::network(ip(a), p).map(|c| c.to_string());
        assert_eq!(net("10.0.0.5", 24).as_deref(), Some("10.0.0.0/24"));
        assert_eq!(net("10.0.0.5", 32).as_deref(), Some("10.0.0.5/32"));
        assert_eq!(net("10.0.0.5", 0).as_deref(), Some("0.0.0.0/0"));
        assert_eq!(net("fd00::1:5", 64).as_deref(), Some("fd00::/64"));
        assert_eq!(net("fd00::1:5", 128).as_deref(), Some("fd00::1:5/128"));
        assert_eq!(net("10.0.0.5", 33), None);
        assert!(
            Cidr::network(ip("10.0.0.5"), 24)
                .unwrap()
                .contains(ip("10.0.0.9"))
        );
    }

    #[test]
    fn cidrs_parse_and_format() {
        for (text, canonical) in [
            ("10.0.0.0/8", "10.0.0.0/8"),
            ("0.0.0.0/0", "0.0.0.0/0"),
            ("192.168.1.5", "192.168.1.5/32"),
            ("192.168.1.5/32", "192.168.1.5/32"),
            ("2001:db8::/32", "2001:db8::/32"),
            ("::/0", "::/0"),
            ("2001:db8::1", "2001:db8::1/128"),
            ("2001:DB8::/32", "2001:db8::/32"),
            ("10.0.0.0/08", "10.0.0.0/8"),
        ] {
            let c: Cidr = text.parse().unwrap();
            assert_eq!(c.to_string(), canonical, "{text}");
            assert_eq!(serde_json::to_value(c).unwrap(), canonical);
        }
        for bad in [
            "",
            "/8",
            "10.0.0.0/",
            "10.0.0.0/33",
            "2001:db8::/129",
            "10.0.0.0/+8",
            "10.0.0.0/-1",
            "10.0.0/8",
            "example.com",
            "10.0.0.0/8/8",
            "10.0.0.0/256",
            "fe80::1%eth0/128",
        ] {
            assert_eq!(
                bad.parse::<Cidr>(),
                Err(RuleError::BadCidr(bad.into())),
                "{bad:?}"
            );
        }
        // 접두사 밖 비트가 켜진 주소는 받지 않는다(경계: 마지막 비트, 첫 비트).
        for bad in [
            "10.0.0.1/8",
            "10.0.0.1/31",
            "128.0.0.0/0",
            "2001:db8::1/127",
            "8000::/0",
        ] {
            assert_eq!(
                bad.parse::<Cidr>(),
                Err(RuleError::HostBits(bad.into())),
                "{bad:?}"
            );
        }
        for ok in ["10.0.0.2/31", "255.255.255.255/32", "2001:db8::2/127"] {
            assert!(ok.parse::<Cidr>().is_ok(), "{ok}");
        }
        assert!(serde_json::from_value::<Cidr>(json!("10.0.0.1/8")).is_err());
    }

    #[test]
    fn validates_description_and_rule_count() {
        let mut s = group(vec![]);
        s.description = Some("가".repeat(MAX_DESCRIPTION));
        assert_eq!(s.validate(), Ok(()));
        s.description = Some("a".repeat(MAX_DESCRIPTION + 1));
        assert_eq!(s.validate(), Err(SecurityGroupError::LongDescription));

        let any = rule(json!({ "direction": "in", "action": "accept" }));
        assert_eq!(group(vec![any.clone(); MAX_RULES]).validate(), Ok(()));
        assert_eq!(
            group(vec![any; MAX_RULES + 1]).validate(),
            Err(SecurityGroupError::TooManyRules)
        );
    }

    #[test]
    fn validates_each_rule_with_its_number() {
        let ok = rule(json!({ "direction": "in", "action": "accept" }));
        let check = |bad: Rule| group(vec![ok.clone(), ok.clone(), bad]).validate();

        for protocol in [None, Some(Protocol::Icmp), Some(Protocol::Icmpv6)] {
            let mut r = rule(json!({ "direction": "in", "action": "accept", "ports": "22" }));
            r.protocol = protocol;
            assert_eq!(
                check(r),
                Err(SecurityGroupError::Rule(3, RuleError::PortsNeedTcpOrUdp))
            );
        }
        for protocol in ["tcp", "udp"] {
            let r = rule(
                json!({ "direction": "out", "action": "drop", "protocol": protocol, "ports": "1-65535" }),
            );
            assert_eq!(check(r), Ok(()));
        }

        let r = rule(
            json!({ "direction": "in", "action": "accept", "protocol": "icmp", "remote": "::/0" }),
        );
        assert_eq!(
            check(r),
            Err(SecurityGroupError::Rule(3, RuleError::IcmpWithIpv6))
        );
        let r = rule(
            json!({ "direction": "in", "action": "accept", "protocol": "icmpv6", "remote": "10.0.0.0/8" }),
        );
        assert_eq!(
            check(r),
            Err(SecurityGroupError::Rule(3, RuleError::Icmpv6WithIpv4))
        );
        for (protocol, remote) in [("icmp", "10.0.0.0/8"), ("icmpv6", "fd00::/8")] {
            let r = rule(
                json!({ "direction": "in", "action": "accept", "protocol": protocol, "remote": remote }),
            );
            assert_eq!(check(r), Ok(()));
        }

        // 필드를 직접 채운 잘못된 값도 검증에서 걸린다.
        let mut r = ok.clone();
        r.protocol = Some(Protocol::Tcp);
        r.ports = Some(PortRange { start: 10, end: 9 });
        assert_eq!(
            check(r),
            Err(SecurityGroupError::Rule(
                3,
                RuleError::BadPorts("10-9".into())
            ))
        );
        let mut r = ok.clone();
        r.remote = Some(Cidr {
            addr: "10.0.0.1".parse().unwrap(),
            prefix: 8,
        });
        assert_eq!(
            check(r),
            Err(SecurityGroupError::Rule(
                3,
                RuleError::HostBits("10.0.0.1/8".into())
            ))
        );
        let mut r = ok.clone();
        r.remote = Some(Cidr {
            addr: "10.0.0.0".parse().unwrap(),
            prefix: 33,
        });
        assert_eq!(
            check(r),
            Err(SecurityGroupError::Rule(
                3,
                RuleError::BadCidr("10.0.0.0/33".into())
            ))
        );

        assert_eq!(
            SecurityGroupError::Rule(3, RuleError::PortsNeedTcpOrUdp).to_string(),
            "rule 3: ports can only be used with protocol tcp or udp"
        );
    }

    /// 계획 66: NIC의 그룹 순서 → 그룹 안 순서로 펼치고, 없는 그룹이 있으면 끝에 나가기 막기. 열쇠는 같은 뜻끼리 같다.
    #[test]
    fn admits_in_follows_the_first_matching_in_rule() {
        let rule = |s: serde_json::Value| -> Rule { serde_json::from_value(s).unwrap() };
        let policy = NicPolicy {
            groups: Vec::new(),
            missing: Vec::new(),
            origins: Vec::new(),
            audit_default_in: false,
            rules: vec![
                rule(serde_json::json!({ "direction": "out", "action": "accept" })),
                rule(serde_json::json!({
                    "direction": "in", "action": "drop", "protocol": "tcp", "ports": "80",
                    "remote": "10.0.0.9/32"
                })),
                rule(serde_json::json!({
                    "direction": "in", "action": "accept", "protocol": "tcp", "ports": "80-90"
                })),
            ],
        };
        let ip = |s: &str| s.parse().unwrap();
        let none = GroupMembers::default();
        assert!(policy.admits_in(Protocol::Tcp, 80, ip("10.0.0.5"), &none));
        assert!(!policy.admits_in(Protocol::Tcp, 80, ip("10.0.0.9"), &none));
        assert!(policy.admits_in(Protocol::Tcp, 85, ip("10.0.0.9"), &none));
        assert!(!policy.admits_in(Protocol::Udp, 80, ip("10.0.0.5"), &none));
        assert!(!policy.admits_in(Protocol::Tcp, 22, ip("10.0.0.5"), &none));
    }

    /// 계획 89 §7.1: 원격 그룹 칸은 비면 쓰지 않고, `remote`와 함께면 거절, 이름 꼴이 틀리면 거절.
    #[test]
    fn remote_group_round_trips_and_conflicts_with_remote() {
        let json = json!({ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "5432",
                           "remote_group": "app" });
        let r = rule(json.clone());
        assert_eq!(r.remote_group.as_deref(), Some("app"));
        assert_eq!(serde_json::to_value(&r).unwrap(), json);
        assert_eq!(group(vec![r]).validate(), Ok(()));
        let both = rule(
            json!({ "direction": "in", "action": "accept", "remote": "10.0.0.0/8",
                                "remote_group": "app" }),
        );
        assert_eq!(
            group(vec![both]).validate(),
            Err(SecurityGroupError::Rule(1, RuleError::RemoteConflict))
        );
        let bad = rule(json!({ "direction": "in", "action": "accept", "remote_group": "App!" }));
        assert_eq!(
            group(vec![bad]).validate(),
            Err(SecurityGroupError::Rule(
                1,
                RuleError::BadRemoteGroup("App!".into())
            ))
        );
        // 옛 규칙은 원격 그룹 없이 같은 모양
        let old = rule(json!({ "direction": "in", "action": "accept", "remote": "10.0.0.0/8" }));
        assert_eq!(old.remote_group, None);
        assert!(
            !serde_json::to_string(&old)
                .unwrap()
                .contains("remote_group")
        );
    }

    /// 계획 89 §7.2: 모드는 `enforce`면 쓰지 않고(옛 모양 그대로), `audit`만 쓴다. 모르는 값은 거절.
    #[test]
    fn mode_is_omitted_when_enforcing() {
        let audit: SecurityGroupSpec =
            serde_json::from_value(json!({ "rules": [], "mode": "audit" })).unwrap();
        assert_eq!(audit.mode, SecurityGroupMode::Audit);
        assert_eq!(
            serde_json::to_value(&audit).unwrap(),
            json!({ "rules": [], "mode": "audit" })
        );
        let enforce: SecurityGroupSpec =
            serde_json::from_value(json!({ "rules": [], "mode": "enforce" })).unwrap();
        assert_eq!(enforce, group(vec![]));
        assert_eq!(
            serde_json::to_value(&enforce).unwrap(),
            json!({ "rules": [] })
        );
        assert!(
            serde_json::from_value::<SecurityGroupSpec>(json!({ "rules": [], "mode": "log" }))
                .is_err()
        );
    }

    fn named(name: &str, mode: SecurityGroupMode, rules: Vec<Rule>) -> SecurityGroup {
        let mut g = Resource::new(name, group(rules));
        g.spec.mode = mode;
        g
    }

    /// 계획 89 §7.2 펼치기 표: 기록만 그룹의 drop은 `would_deny`, 들어오기 기본 막기는 NIC 그룹이 모두 기록만일 때만 늦춘다.
    #[test]
    fn audit_groups_expand_to_would_deny() {
        use SecurityGroupMode::{Audit, Enforce};
        let drop22 =
            rule(json!({ "direction": "in", "action": "drop", "protocol": "tcp", "ports": "22" }));
        let web = rule(
            json!({ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "80" }),
        );
        let groups = vec![
            named("a", Audit, vec![drop22.clone(), web.clone()]),
            named("b", Audit, vec![]),
            named("e", Enforce, vec![drop22.clone()]),
        ];
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let ip = "10.0.0.5".parse().unwrap();
        let none = GroupMembers::default();
        let verdict = |p: &NicPolicy, port| p.judge(Direction::In, Protocol::Tcp, port, ip, &none);

        // 모두 기록만: drop → would_deny(그 규칙), 기본 막기도 would_deny
        let p = nic_policy(&names(&["a", "b"]), &groups);
        assert!(p.audit_default_in);
        assert_eq!(
            p.origins,
            vec![
                RuleOrigin::Group {
                    id: groups[0].id,
                    index: 0,
                    audit: true
                },
                RuleOrigin::Group {
                    id: groups[0].id,
                    index: 1,
                    audit: true
                },
            ]
        );
        assert!(p.would_deny(0) && !p.would_deny(1));
        let t = verdict(&p, 22);
        assert_eq!(t.verdict, Verdict::WouldDeny);
        assert_eq!(t.rule, RuleRef::group(groups[0].id, 0));
        assert_eq!(verdict(&p, 80).verdict, Verdict::Allow);
        assert_eq!(
            verdict(&p, 443),
            LogTag {
                verdict: Verdict::WouldDeny,
                rule: RuleRef::DefaultIn
            }
        );
        assert!(p.admits_in(Protocol::Tcp, 22, ip, &none));
        assert!(p.admits_in(Protocol::Tcp, 443, ip, &none));

        // 섞임: 기록만 그룹의 drop은 그래도 would_deny, 기본 막기는 그대로
        let m = nic_policy(&names(&["a", "e"]), &groups);
        assert!(!m.audit_default_in);
        assert_eq!(verdict(&m, 22).verdict, Verdict::WouldDeny);
        assert_eq!(
            verdict(&m, 443),
            LogTag {
                verdict: Verdict::Deny,
                rule: RuleRef::DefaultIn
            }
        );
        // 집행 그룹이 먼저면 그 drop이 이긴다
        let e = nic_policy(&names(&["e", "a"]), &groups);
        assert_eq!(verdict(&e, 22).verdict, Verdict::Deny);
        assert_eq!(verdict(&e, 22).rule, RuleRef::group(groups[2].id, 0));
        assert!(!e.admits_in(Protocol::Tcp, 22, ip, &none));
        // 없는 그룹이 끼면 기본 막기는 늦추지 않고, 끝 나가기 막기는 `missing`
        let g = nic_policy(&names(&["a", "gone"]), &groups);
        assert!(!g.audit_default_in);
        assert_eq!(g.origins.last(), Some(&RuleOrigin::Missing));
        assert_eq!(
            g.judge(Direction::Out, Protocol::Udp, 53, ip, &none),
            LogTag {
                verdict: Verdict::Deny,
                rule: RuleRef::Missing
            }
        );
        // 그룹 없는 목록은 늦출 것이 없다
        assert!(!nic_policy(&[], &groups).audit_default_in);
        // 기록만 모드는 열쇠를 바꾸지 않는다(같은 Port_Group, ACL만 바뀜)
        let mut enforced = groups.clone();
        enforced[0].spec.mode = Enforce;
        assert_eq!(
            nic_policy(&names(&["a"]), &enforced).key(),
            nic_policy(&names(&["a"]), &groups).key()
        );
    }

    /// 계획 89 §7.1: 원격 그룹 규칙은 구성원 주소로 맞추고, 나가기 판정(`admits_out`)도 같은 규칙.
    #[test]
    fn remote_groups_match_member_addresses_both_ways() {
        let groups = vec![named(
            "db",
            SecurityGroupMode::Enforce,
            vec![
                rule(
                    json!({ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "5432",
                             "remote_group": "app" }),
                ),
                rule(
                    json!({ "direction": "out", "action": "accept", "protocol": "udp", "ports": "53",
                             "remote_group": "dns" }),
                ),
                rule(json!({ "direction": "out", "action": "drop" })),
            ],
        )];
        let p = nic_policy(&["db".to_string()], &groups);
        assert_eq!(p.remote_groups(), vec!["app", "dns"]);
        let ip = |s: &str| -> IpAddr { s.parse().unwrap() };
        let members = GroupMembers {
            addrs: BTreeMap::from([
                (
                    "app".to_string(),
                    BTreeSet::from([ip("10.1.0.5"), ip("fd00::5")]),
                ),
                ("dns".to_string(), BTreeSet::from([ip("10.9.0.53")])),
            ]),
            unresolved: BTreeMap::new(),
        };
        assert!(p.admits_in(Protocol::Tcp, 5432, ip("10.1.0.5"), &members));
        assert!(p.admits_in(Protocol::Tcp, 5432, ip("fd00::5"), &members));
        assert!(p.admits_in(Protocol::Tcp, 5432, ip("::ffff:10.1.0.5"), &members));
        assert!(!p.admits_in(Protocol::Tcp, 5432, ip("10.1.0.6"), &members));
        assert!(!p.admits_in(
            Protocol::Tcp,
            5432,
            ip("10.1.0.5"),
            &GroupMembers::default()
        ));
        assert!(p.admits_out(Protocol::Udp, 53, ip("10.9.0.53"), &members));
        assert!(!p.admits_out(Protocol::Udp, 53, ip("1.1.1.1"), &members));
        assert_eq!(
            p.judge(Direction::Out, Protocol::Udp, 53, ip("1.1.1.1"), &members),
            LogTag {
                verdict: Verdict::Deny,
                rule: RuleRef::group(groups[0].id, 2)
            }
        );
        // 나가기 규칙이 없는 NIC는 나가기를 보낸다(기본)
        let open = nic_policy(&[], &groups);
        assert_eq!(
            open.judge(Direction::Out, Protocol::Tcp, 1, ip("1.1.1.1"), &members),
            LogTag {
                verdict: Verdict::Allow,
                rule: RuleRef::DefaultOut
            }
        );
    }

    /// 계획 89 §7.1: 구성원 주소는 SDN NIC의 `ips`만, 단순 NIC·주소 없는 SDN NIC는 `unresolved`.
    #[test]
    fn group_members_take_sdn_nic_addresses_only() {
        let net = |name: &str, sdn: bool| -> Network {
            let mut spec = json!({ "bridge": "br0" });
            if sdn {
                spec = json!({ "sdn": {} });
            }
            Resource::new(name, serde_json::from_value(spec).unwrap())
        };
        let vm = |name: &str, nics: serde_json::Value| -> Vm {
            let req = json!({ "cpu": { "sockets": 1, "cores": 1, "model": "host" }, "memory_mib": 64,
                              "firmware": "uefi", "machine": "q35", "disks": [], "nics": nics,
                              "power": "stopped" });
            Resource::new(name, serde_json::from_value(req).unwrap())
        };
        let networks = vec![net("lan", false), net("tenant", true), net("l2", true)];
        let vms = vec![
            vm(
                "a",
                json!([
                    { "network": "tenant", "model": "virtio", "security_groups": ["app", "all"],
                      "ips": ["10.1.0.5", "fd00::5"] },
                    { "network": "lan", "model": "virtio", "security_groups": ["app"] }
                ]),
            ),
            vm(
                "b",
                json!([
                    { "network": "tenant", "model": "virtio", "security_groups": ["app"], "ips": ["10.1.0.5"] },
                    { "network": "l2", "model": "virtio", "security_groups": ["all"] }
                ]),
            ),
        ];
        let m = group_members(&vms, &networks);
        let ip = |s: &str| -> IpAddr { s.parse().unwrap() };
        assert_eq!(
            m.addrs,
            BTreeMap::from([
                (
                    "all".to_string(),
                    BTreeSet::from([ip("10.1.0.5"), ip("fd00::5")])
                ),
                (
                    "app".to_string(),
                    BTreeSet::from([ip("10.1.0.5"), ip("fd00::5")])
                ),
            ])
        );
        assert_eq!(
            m.unresolved,
            BTreeMap::from([("all".to_string(), 1), ("app".to_string(), 1)])
        );
        assert!(m.contains("app", ip("::ffff:10.1.0.5")));
        assert!(!m.contains("nobody", ip("10.1.0.5")));
    }

    #[test]
    fn nic_policy_expands_groups_in_nic_order() {
        let ssh = rule(
            json!({ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "22" }),
        );
        let web = rule(
            json!({ "direction": "in", "action": "accept", "protocol": "tcp", "ports": "80" }),
        );
        let smtp =
            rule(json!({ "direction": "out", "action": "drop", "protocol": "tcp", "ports": "25" }));
        let out_drop = rule(json!({ "direction": "out", "action": "drop" }));
        let groups = vec![
            Resource::new("ssh", group(vec![ssh.clone()])),
            Resource::new("web", group(vec![web.clone(), smtp.clone()])),
        ];
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let p = nic_policy(&names(&["web", "ssh"]), &groups);
        assert_eq!(p.groups, vec![groups[1].id, groups[0].id]);
        assert!(p.missing.is_empty());
        assert_eq!(p.rules, vec![web.clone(), smtp.clone(), ssh.clone()]);
        let q = nic_policy(&names(&["ssh", "web"]), &groups);
        assert_eq!(q.rules, vec![ssh.clone(), web.clone(), smtp.clone()]);
        // 순서가 다르면 뜻이 다르다.
        assert_ne!(p.key(), q.key());
        assert_eq!(p.key(), nic_policy(&names(&["web", "ssh"]), &groups).key());
        let g = nic_policy(&names(&["ssh", "gone", "web"]), &groups);
        assert_eq!(g.missing, vec!["gone".to_string()]);
        assert_eq!(g.rules, vec![ssh, web, smtp, out_drop.clone()]);
        assert_eq!(
            g.key(),
            format!("{},{},missing:gone", groups[0].id, groups[1].id)
        );
        let none = nic_policy(&names(&["gone"]), &groups);
        assert_eq!(none.rules, vec![out_drop]);
        assert!(nic_policy(&[], &groups).rules.is_empty());
    }
}
