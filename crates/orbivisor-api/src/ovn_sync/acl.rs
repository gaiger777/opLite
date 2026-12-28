//! SDN NIC의 보안 그룹 → OVN `Port_Group`·`ACL`(계획 66 §11). 순수 부분: 그룹 목록마다 Port_Group 하나([`port_group`]),
//! 규칙 하나의 match 글([`acl_match`]), 읽은 행과 견준 Port_Group 묶음([`plan_port_group`]), 네트워크 묶음에 넣는 포트
//! 멤버 연산([`membership_ops`]), 지울 Port_Group([`delete_port_group`]), 원격 그룹의 `Address_Set`([`address_sets`]·
//! [`plan_address_sets`], 계획 89 §7.1), 관측 NIC의 기록 ACL과 그 `Meter`([`meter_rows`]·[`plan_meters`], 계획 89 §4.1).
//!
//! **관측 NIC**(계획 89-4)는 같은 그룹 목록이라도 따로 된 Port_Group(열쇠 [`observed_key`])에 들고, 그 ACL만 기록한다
//! (`log`·`name` = 꼬리표·`severity=info`·`meter`). 기록하는 허용 ACL은 둘로 나눈다: `ct.new && (…)`에 기록을 단 행과 그 바로
//! 아래 우선순위에 같은 match의 기록 없는 짝. OVN은 맺은 연결의 원래 방향 패킷도 허용 ACL로 다시 판정하므로(`acl_hint`
//! `reg0[8]`) 기록을 단 허용 ACL 하나는 **패킷마다** 한 줄을 남긴다(실험실 OVN 26.03에서 확인) — 짝으로 나누면 새 연결마다
//! 한 줄이고 뜻(판정·conntrack 커밋)은 그대로다. 그래서 관측 Port_Group의 규칙 띠는 두 칸씩(`RULE_TOP − 2i`, 짝 `− 1`)이다.
//!
//! **뜻**은 단순 NIC(nftables)와 같다: NIC의 그룹 순서 → 그룹 안 순서로 **처음 맞는 규칙**. NIC의 뜻은 그 NIC의 그룹
//! 목록이 정하므로([`NicPolicy::key`]) 같은 목록의 NIC는 Port_Group 하나에 든다. OVN은 한 층(tier) 안에서 가장 높은 맞는
//! ACL 하나로 판정하므로 펼친 규칙 i번째를 우선순위 `32000 − i`에 두면 처음 맞는 규칙이 이긴다.
//!
//! **실패하면 닫힘**(§11.3): Port_Group 묶음(ACL을 만들고 맞춤, `ports`는 건드리지 않음)이 네트워크 묶음보다 먼저 간다.
//! 네트워크 묶음은 포트를 넣거나 바꾸는 같은 트랜잭션에서 그 포트를 목록 Port_Group에 넣는데, 앞에 그 Port_Group이 있는지
//! `wait`한다 — Port_Group이 없으면(그 묶음이 실패) 트랜잭션이 통째로 실패해 포트가 생기지 않는다. ACL 없는 포트가 없다.
//! 쓰이지 않는 Port_Group은 맨 끝에 `ports`가 빈 때만 지운다(포트를 옮기는 네트워크 묶음이 실패했으면 옛 Port_Group이
//! 남아 그 포트를 계속 거른다).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::{IpAddr, Ipv4Addr};
use std::time::{Duration, Instant};

use orbivisor_driver::ovn::ovsdb::{cond, map_value, named_uuid, set_value, uuid_value};
use orbivisor_types::flow::{LogTag, RuleRef, Verdict, group_prefix};
use orbivisor_types::flow_watch::LogPolicy;
use orbivisor_types::load_balancer::{
    LbListener, LbMember, LoadBalancer, member_networks, member_nic,
};
use orbivisor_types::router::Router;
use orbivisor_types::security_group::{
    Action, Direction, GroupMembers, NicPolicy, Protocol, Rule, RuleOrigin, SecurityGroup,
};
use orbivisor_types::vm::Vm;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::nb::{CLUSTER_KEY, NbState};

/// 그룹 이름 목록(사람이 보는 칸, `Port_Group.external_ids`)
pub const SG_LIST_KEY: &str = "orbivisor:sg-list";
/// 규칙이 나온 그룹 id(`ACL.external_ids`)
pub const SG_KEY: &str = "orbivisor:sg";
/// 규칙의 자리(`ACL.external_ids`): 그룹 안 순번, 또는 `dhcp`·`default-in`·`default-out`·`missing`
pub const RULE_KEY: &str = "orbivisor:rule";

/// DHCP 응답 늘 허용(물리 망 DHCP 서버 — OVN 자기 응답은 34000이 먼저 보낸다)
pub const DHCP_PRIORITY: i64 = 32767;
/// 펼친 규칙 0번의 우선순위(i번째는 `RULE_TOP − i`, 8 × 200 = 1600개라도 30401 이상)
pub const RULE_TOP: i64 = 32000;
/// 들어오기 기본 막기·나가기 기본 보내기
pub const DEFAULT_PRIORITY: i64 = 1000;
/// 관측 Port_Group의 기록 정책(`Port_Group.external_ids`, 계획 89): `allowed,denied`·`allowed`·`denied`
pub const OBSERVE_KEY: &str = "orbivisor:observe";

/// 목록 Port_Group 하나(§11.2)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortGroupRow {
    pub name: String,
    pub external_ids: BTreeMap<String, String>,
    pub acls: Vec<AclRow>,
}

/// ACL 하나(층 0)
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct AclRow {
    pub priority: i64,
    /// `to-lport`(VM이 받음)·`from-lport`(VM이 보냄)
    pub direction: String,
    pub matches: String,
    pub action: String,
    pub external_ids: BTreeMap<String, String>,
    /// 기록(계획 89): 있으면 `log=true`·`name=<이것>`·`severity=info`. 없으면 그 칸을 쓰지 않는다(계획 89 전과 같은 행).
    pub log: Option<String>,
    /// 기록의 상한 미터 이름(계획 89-4, 기록할 때만 — [`meter_name`])
    pub meter: Option<String>,
}

/// 클러스터 `tag`의 그룹 목록 열쇠 `key`([`NicPolicy::key`])의 Port_Group 이름 `opl_<태그>_<h16>`. OVN 이름 문법
/// `[a-zA-Z_.][a-zA-Z_.0-9]*`에 맞다(태그는 16진수, 하이픈이 없다).
pub fn port_group_name(tag: &str, key: &str) -> String {
    let digest = Sha256::digest(key.as_bytes());
    format!("opl_{tag}_{}", &hex::encode(digest)[..16])
}

/// 관측 NIC의 Port_Group 열쇠: 그룹 목록 열쇠 `key`([`NicPolicy::key`]) + 기록 정책. 같은 목록이라도 관측 NIC는 따로 된
/// Port_Group에 들어 관측 아닌 NIC의 행은 그대로다.
pub fn observed_key(key: &str, log: LogPolicy) -> String {
    format!("{key},observe={}", observe_value(log))
}

fn observe_value(log: LogPolicy) -> &'static str {
    match (log.allowed, log.denied) {
        (true, false) => "allowed",
        (false, true) => "denied",
        _ => "allowed,denied",
    }
}

/// 그룹이 없는 관측 NIC의 "관측만" Port_Group 열쇠(모두 통과하고 새 연결을 `ov1:o:observe`로 기록)
pub const OBSERVE_ONLY_KEY: &str = "observe";

/// 기록 ACL의 상한 `Meter` 이름(클러스터마다 하나 — `fair`라 ACL마다 따로 센다)
pub fn meter_name(tag: &str) -> String {
    format!("opl_{tag}_flowlog")
}

/// 원격 그룹 `id`의 `Address_Set` 이름 앞부분 `opl_<태그>_sg_<id 끝 12자>`(뒤에 `_ip4`·`_ip6`, 계획 89 §7.1)
pub fn address_set_base(tag: &str, id: uuid::Uuid) -> String {
    format!("opl_{tag}_sg_{}", group_prefix(id))
}

/// 규칙 하나의 ACL match 글. 사용자 글은 들어가지 않는다(모두 검증된 타입에서 만든다). `in`은 Port_Group 포트로 나가는
/// 패킷(`outport`, 원격 = 보낸 주소), `out`은 Port_Group 포트에서 들어오는 패킷(`inport`, 원격 = 받는 주소). 접두사 0이면
/// 그 주소 체계 전체, 프로토콜도 원격도 없으면 모든 IP. 원격 그룹 규칙은 `remote_set`(그 그룹의 [`address_set_base`])의
/// 주소 집합 둘로 맞춘다(icmp는 IPv4, icmpv6은 IPv6 것만).
pub fn acl_match(rule: &Rule, pg: &str, remote_set: Option<&str>) -> String {
    let mut parts = vec![match rule.direction {
        Direction::In => format!("outport == @{pg}"),
        Direction::Out => format!("inport == @{pg}"),
    }];
    let field = match rule.direction {
        Direction::In => "src",
        Direction::Out => "dst",
    };
    if let (Some(_), Some(set)) = (&rule.remote_group, remote_set) {
        let v4 = format!("ip4.{field} == ${set}_ip4");
        let v6 = format!("ip6.{field} == ${set}_ip6");
        parts.push(match rule.protocol {
            Some(Protocol::Icmp) => v4,
            Some(Protocol::Icmpv6) => v6,
            _ => format!("({v4} || {v6})"),
        });
    }
    if let Some(remote) = rule.remote {
        parts.push(match (remote.addr, remote.prefix) {
            (IpAddr::V4(_), 0) => "ip4".to_string(),
            (IpAddr::V6(_), 0) => "ip6".to_string(),
            (IpAddr::V4(_), _) => format!("ip4.{field} == {remote}"),
            (IpAddr::V6(_), _) => format!("ip6.{field} == {remote}"),
        });
    }
    let l4 = match rule.protocol {
        Some(Protocol::Tcp) => Some("tcp"),
        Some(Protocol::Udp) => Some("udp"),
        Some(Protocol::Icmp) => Some("icmp4"),
        Some(Protocol::Icmpv6) => Some("icmp6"),
        None => None,
    };
    match l4 {
        Some(p) => parts.push(p.to_string()),
        None if rule.remote.is_none() && rule.remote_group.is_none() => {
            parts.push("ip".to_string())
        }
        None => {}
    }
    if let Some(ports) = rule.ports {
        let range = |p: &str| {
            if ports.start == ports.end {
                format!("{p}.dst == {}", ports.start)
            } else {
                format!("{p}.dst >= {} && {p}.dst <= {}", ports.start, ports.end)
            }
        };
        parts.push(match rule.protocol {
            Some(Protocol::Tcp) => range("tcp"),
            Some(Protocol::Udp) => range("udp"),
            // 검증이 막는다(포트는 tcp·udp만). nftables의 `th dport`처럼 둘 다 본다.
            _ => format!("(({}) || ({}))", range("tcp"), range("udp")),
        });
    }
    parts.join(" && ")
}

/// 그룹 목록 `policy`(이름 순서 그대로 펼친 것, `groups`는 클러스터의 그룹)의 Port_Group(§11.2 표): DHCP 응답 허용,
/// 펼친 규칙의 우선순위 띠, 들어오기 기본 막기, 나가기 기본 보내기. 없는 그룹이 낀 목록의 "나가기 막기"는 [`nic_policy`]가
/// 규칙 끝에 더한 것이 띠의 마지막 자리가 된다(nftables가 그 NIC 규칙 끝에 더하는 `out drop`과 같은 자리).
///
/// 계획 89: 기록만 그룹의 drop 규칙은 `allow-related`(막지 않음), 모두 기록만인 목록의 들어오기 기본 막기도 그렇다. 원격
/// 그룹 규칙은 그 그룹의 `Address_Set`([`address_sets`])으로 맞추고, 클러스터에 없는 그룹을 가리키는 규칙은 아무것에도 맞지
/// 않으므로 ACL을 두지 않는다. `observe`가 있으면 관측 NIC의 Port_Group([`observed_key`])이고 정책대로 기록한다(허용·관측은
/// `allowed`, 막음·막힐 뻔함은 `denied` — 기록하는 허용 ACL은 `ct.new` 짝으로). 관측 아닌 목록은 기록하지 않고, 원격 그룹·
/// 기록만을 쓰지 않으면 계획 89 전과 같은 행이다.
///
/// [`nic_policy`]: orbivisor_types::security_group::nic_policy
pub fn port_group(
    tag: &str,
    policy: &NicPolicy,
    groups: &[SecurityGroup],
    observe: Option<LogPolicy>,
) -> PortGroupRow {
    let name = match observe {
        None => port_group_name(tag, &policy.key()),
        Some(log) => port_group_name(tag, &observed_key(&policy.key(), log)),
    };
    let ids = |rule: &str, sg: Option<String>| {
        let mut m = BTreeMap::from([
            (CLUSTER_KEY.to_string(), tag.to_string()),
            (RULE_KEY.to_string(), rule.to_string()),
        ]);
        if let Some(sg) = sg {
            m.insert(SG_KEY.to_string(), sg);
        }
        m
    };
    let acl =
        |priority: i64, direction: &str, matches: String, action: &str, external_ids| AclRow {
            priority,
            direction: direction.into(),
            matches,
            action: action.into(),
            external_ids,
            log: None,
            meter: None,
        };
    let mut names = Vec::new();
    for id in &policy.groups {
        if let Some(g) = groups.iter().find(|g| g.id == *id) {
            names.push(g.name.clone());
        }
    }
    names.extend(policy.missing.iter().cloned());
    let mut acls = vec![acl(
        DHCP_PRIORITY,
        "to-lport",
        format!(
            "outport == @{name} && udp && ((udp.src == 67 && udp.dst == 68) || (udp.src == 547 && udp.dst == 546))"
        ),
        "allow-related",
        ids("dhcp", None),
    )];
    // 관측 Port_Group은 규칙마다 두 칸(기록 행과 그 짝)
    let step = if observe.is_some() { 2 } else { 1 };
    for (i, rule) in policy.rules.iter().enumerate() {
        // 펼친 규칙의 자리(그룹 id, 그룹 안 순번) — nic_policy가 적은 것
        let (sg, at) = match policy.origins.get(i) {
            Some(RuleOrigin::Group { id, index, .. }) => (Some(id.to_string()), index.to_string()),
            Some(RuleOrigin::Missing) | None => (None, "missing".to_string()),
        };
        let remote_set = match &rule.remote_group {
            Some(g) => match groups.iter().find(|x| &x.name == g) {
                Some(x) => Some(address_set_base(tag, x.id)),
                None => continue,
            },
            None => None,
        };
        let row = acl(
            RULE_TOP - step * i as i64,
            match rule.direction {
                Direction::In => "to-lport",
                Direction::Out => "from-lport",
            },
            acl_match(rule, &name, remote_set.as_deref()),
            match (rule.direction, rule.action) {
                // 나가기 허용은 보낸 쪽 판정만 끝낸다 — 받는 VM 포트의 to-lport ACL이 따로 본다(nftables의 `return`).
                (_, Action::Accept) => "allow-related",
                // 기록만(계획 89 §7.2): 막지 않는다.
                (_, Action::Drop) if policy.would_deny(i) => "allow-related",
                (_, Action::Drop) => "drop",
            },
            ids(&at, sg),
        );
        push_logged(&mut acls, row, policy.tag(i), observe, tag);
    }
    let default_in = acl(
        DEFAULT_PRIORITY,
        "to-lport",
        format!("outport == @{name} && ip"),
        if policy.audit_default_in {
            "allow-related"
        } else {
            "drop"
        },
        ids("default-in", None),
    );
    let verdict = if policy.audit_default_in {
        Verdict::WouldDeny
    } else {
        Verdict::Deny
    };
    push_logged(
        &mut acls,
        default_in,
        LogTag {
            verdict,
            rule: RuleRef::DefaultIn,
        },
        observe,
        tag,
    );
    // `NB_Global options:default_acl_drop`을 관리자가 켜도 같은 뜻이게 명시한다.
    let default_out = acl(
        DEFAULT_PRIORITY,
        "from-lport",
        format!("inport == @{name} && ip"),
        "allow-related",
        ids("default-out", None),
    );
    push_logged(
        &mut acls,
        default_out,
        LogTag {
            verdict: Verdict::Allow,
            rule: RuleRef::DefaultOut,
        },
        observe,
        tag,
    );
    let mut external_ids = BTreeMap::from([
        (CLUSTER_KEY.to_string(), tag.to_string()),
        (SG_LIST_KEY.to_string(), names.join(",")),
    ]);
    if let Some(log) = observe {
        external_ids.insert(OBSERVE_KEY.to_string(), observe_value(log).to_string());
    }
    PortGroupRow {
        external_ids,
        name,
        acls,
    }
}

/// 그룹이 없는 관측 NIC의 "관측만" Port_Group(계획 89 §4.1 3): 들어오기·나가기 모든 IP를 `allow-related`로 통과시키며 새
/// 연결을 `ov1:o:observe`로 기록한다(뜻은 그룹 없는 NIC와 같다 — 모두 통과, 비용은 그 스위치의 conntrack). 허용을 기록하지
/// 않는 정책(`denied`만 — 막을 것이 없음)이면 없음: 그 NIC는 지금처럼 Port_Group 없이 둔다.
pub fn observe_only_group(tag: &str, log: LogPolicy) -> Option<PortGroupRow> {
    if !log.allowed {
        return None;
    }
    let name = port_group_name(tag, OBSERVE_ONLY_KEY);
    let ids = BTreeMap::from([
        (CLUSTER_KEY.to_string(), tag.to_string()),
        (RULE_KEY.to_string(), "observe".to_string()),
    ]);
    let observe = LogTag {
        verdict: Verdict::Observe,
        rule: RuleRef::Observe,
    };
    let mut acls = Vec::new();
    for (direction, port) in [("to-lport", "outport"), ("from-lport", "inport")] {
        let row = AclRow {
            priority: DEFAULT_PRIORITY,
            direction: direction.into(),
            matches: format!("{port} == @{name} && ip"),
            action: "allow-related".into(),
            external_ids: ids.clone(),
            log: None,
            meter: None,
        };
        push_logged(&mut acls, row, observe.clone(), Some(log), tag);
    }
    Some(PortGroupRow {
        external_ids: BTreeMap::from([
            (CLUSTER_KEY.to_string(), tag.to_string()),
            (SG_LIST_KEY.to_string(), String::new()),
            (OBSERVE_KEY.to_string(), "allowed".to_string()),
        ]),
        name,
        acls,
    })
}

/// 부하 분산기 `lb`의 프록시 NIC가 드는 Port_Group의 열쇠(계획 178-2 설계 §7.6)
pub fn proxy_key(lb: uuid::Uuid) -> String {
    format!("lb-proxy:{lb}")
}

/// 프록시 NIC의 시스템 규칙: 들어오는 것은 리스너 포트의 TCP만(앞단의 건강 검사도 같은 포트다), 나가는 것은 멤버의
/// 주소·포트만. 나머지 IP는 두 쪽 모두 막는다. 부하 분산기가 없어졌으면(`None`) 모두 막는다. 멤버의 주소는 HAProxy 설정과
/// 같은 함수([`member_nic`]·[`member_networks`])로 찾는다. `leaving`은 방금 빠진 멤버다([`LeavingMembers`]).
pub fn proxy_group(
    tag: &str,
    id: uuid::Uuid,
    lb: Option<&LoadBalancer>,
    leaving: &[LbMember],
    vms: &[Vm],
    routers: &[Router],
) -> PortGroupRow {
    let name = port_group_name(tag, &proxy_key(id));
    let mut listen = BTreeSet::new();
    // 포트 → 그 포트로 받는 멤버의 주소
    let mut members: BTreeMap<u16, BTreeSet<Ipv4Addr>> = BTreeMap::new();
    if let Some(lb) = lb {
        let near = member_networks(routers, &lb.spec.network);
        let spec = lb.effective_spec();
        listen.extend(spec.listeners.iter().map(|l| l.port));
        let listed = spec.listeners.iter().flat_map(LbListener::all_members);
        for m in listed.chain(leaving) {
            let nic = m.nic().and_then(|(vm, mac)| member_nic(vms, vm, mac));
            let nic = nic.filter(|n| near.contains(n.network.as_str()));
            if let Some(ip) = m.ip.or(nic.map(|n| n.ip)) {
                members.entry(m.port).or_default().insert(ip);
            }
        }
    }
    let row = |priority, direction: &str, matches: String, action: &str| AclRow {
        priority,
        direction: direction.into(),
        matches,
        action: action.into(),
        external_ids: BTreeMap::from([
            (CLUSTER_KEY.to_string(), tag.to_string()),
            (RULE_KEY.to_string(), "lb-proxy".to_string()),
        ]),
        log: None,
        meter: None,
    };
    let mut acls = Vec::new();
    if !listen.is_empty() {
        let ports: Vec<String> = listen.iter().map(u16::to_string).collect();
        acls.push(row(
            RULE_TOP,
            "to-lport",
            format!(
                "outport == @{name} && ip4 && tcp.dst == {{{}}}",
                ports.join(", ")
            ),
            "allow-related",
        ));
    }
    for (i, (port, ips)) in members.iter().enumerate() {
        let ips: Vec<String> = ips.iter().map(Ipv4Addr::to_string).collect();
        acls.push(row(
            RULE_TOP - i as i64,
            "from-lport",
            format!(
                "inport == @{name} && ip4.dst == {{{}}} && tcp.dst == {port}",
                ips.join(", ")
            ),
            "allow-related",
        ));
    }
    for (direction, port) in [("to-lport", "outport"), ("from-lport", "inport")] {
        acls.push(row(
            DEFAULT_PRIORITY,
            direction,
            format!("{port} == @{name} && ip"),
            "drop",
        ));
    }
    PortGroupRow {
        external_ids: BTreeMap::from([
            (CLUSTER_KEY.to_string(), tag.to_string()),
            (SG_LIST_KEY.to_string(), String::new()),
        ]),
        name,
        acls,
    }
}

/// 멤버를 뺀 뒤에도 프록시가 그 멤버로 보낼 수 있는 시간: 설정을 바꾸면 HAProxy의 옛 작업자가 남은 연결을 이만큼
/// (`hard-stop-after 5m`과 설정이 닿는 시간) 더 섬긴다. 곧바로 막으면 그 연결이 답 없이 멈춘다.
const LEAVING: Duration = Duration::from_secs(310);

/// 부하 분산기마다 멤버와 그것이 마지막으로 스펙에 있던 때. 리더의 메모리에만 있다(리더가 바뀌면 일찍 막힐 뿐이다).
#[derive(Debug, Default)]
pub struct LeavingMembers(HashMap<uuid::Uuid, Vec<(LbMember, Instant)>>);

impl LeavingMembers {
    /// 지금 멤버를 적고, 빠진 지 [`LEAVING`]이 안 된 멤버를 `want`의 프록시 규칙에 남긴다.
    pub fn keep(
        &mut self,
        want: &mut NbState,
        lbs: &[LoadBalancer],
        vms: &[Vm],
        routers: &[Router],
        tag: &str,
        now: Instant,
    ) {
        self.0.retain(|id, _| lbs.iter().any(|l| l.id == *id));
        for lb in lbs {
            let seen = self.0.entry(lb.id).or_default();
            let spec = lb.effective_spec();
            let members: Vec<LbMember> = (spec.listeners.iter())
                .flat_map(LbListener::all_members)
                .copied()
                .collect();
            seen.retain(|(m, at)| !members.contains(m) && now.duration_since(*at) < LEAVING);
            let leaving: Vec<LbMember> = seen.iter().map(|(m, _)| *m).collect();
            seen.extend(members.into_iter().map(|m| (m, now)));
            if leaving.is_empty() {
                continue;
            }
            let name = port_group_name(tag, &proxy_key(lb.id));
            if let Some(row) = want.port_groups.iter_mut().find(|g| g.name == name) {
                *row = proxy_group(tag, lb.id, Some(lb), &leaving, vms, routers);
            }
        }
    }
}

/// 판정 꼬리표 `tag`의 새 연결을 정책 `log`가 기록하나(허용·관측은 `allowed`, 막음·막힐 뻔함은 `denied`)
pub fn logs(log: LogPolicy, tag: &LogTag) -> bool {
    match tag.verdict {
        Verdict::Allow | Verdict::Observe => log.allowed,
        Verdict::Deny | Verdict::WouldDeny => log.denied,
    }
}

/// ACL `row`를 넣는다. 관측 Port_Group(`observe`)이고 정책이 그 판정을 기록하면 기록 칸을 단다: `drop`은 그대로(막힌
/// 패킷마다 한 줄 — 다시 보낸 SYN도), 허용(`allow-related`)은 `ct.new && (…)`에 기록을 달고 우선순위 하나 아래에 같은 match의
/// 기록 없는 짝을 둔다 — 맺은 연결의 패킷은 짝이 같은 판정으로 받는다(새 연결마다 한 줄).
fn push_logged(
    acls: &mut Vec<AclRow>,
    mut row: AclRow,
    tag_: LogTag,
    observe: Option<LogPolicy>,
    tag: &str,
) {
    if !observe.is_some_and(|log| logs(log, &tag_)) {
        acls.push(row);
        return;
    }
    row.log = Some(tag_.to_string());
    row.meter = Some(meter_name(tag));
    if row.action == "drop" {
        acls.push(row);
        return;
    }
    let twin = AclRow {
        priority: row.priority - 1,
        log: None,
        meter: None,
        ..row.clone()
    };
    row.matches = format!("ct.new && ({})", row.matches);
    acls.push(row);
    acls.push(twin);
}

// ---- NB에서 읽은 것 ----

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActualPortGroup {
    pub uuid: String,
    pub name: String,
    /// 논리 포트(약한 참조) uuid
    pub ports: Vec<String>,
    pub acls: Vec<String>,
    pub external_ids: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActualAcl {
    pub uuid: String,
    pub acl: AclRow,
}

/// 읽은 Port_Group·ACL의 찾아보기 표(한 차례에 한 번 만든다 — 포트 5천·ACL 수천에서 포트마다 훑지 않게)
pub struct PortGroupIndex<'a> {
    by_name: BTreeMap<&'a str, &'a ActualPortGroup>,
    /// 포트 uuid → 그 포트를 가진 우리 Port_Group
    members: BTreeMap<&'a str, Vec<&'a ActualPortGroup>>,
    acls: BTreeMap<&'a str, &'a AclRow>,
}

impl<'a> PortGroupIndex<'a> {
    pub fn new(groups: &'a [ActualPortGroup], acls: &'a [ActualAcl]) -> Self {
        let mut members: BTreeMap<&str, Vec<&ActualPortGroup>> = BTreeMap::new();
        for g in groups {
            for p in &g.ports {
                members.entry(p.as_str()).or_default().push(g);
            }
        }
        Self {
            by_name: groups.iter().map(|g| (g.name.as_str(), g)).collect(),
            members,
            acls: acls.iter().map(|a| (a.uuid.as_str(), &a.acl)).collect(),
        }
    }
}

fn by_uuid(uuid: &str) -> Value {
    json!([cond("_uuid", "==", uuid_value(uuid))])
}

fn acl_columns(a: &AclRow) -> Value {
    let mut row = json!({"priority": a.priority, "direction": a.direction, "match": a.matches, "action": a.action,
           "external_ids": map_value(&a.external_ids)});
    // 기록하지 않는 ACL은 그 칸을 쓰지 않는다(계획 89 전과 같은 연산).
    if let Some(name) = &a.log {
        row["log"] = json!(true);
        row["name"] = json!(name);
        row["severity"] = json!("info");
        if let Some(meter) = &a.meter {
            row["meter"] = json!(meter);
        }
    }
    row
}

/// 우리 Port_Group(이름, 태그 조건)을 고르는 where
fn ours(tag: &str, name: &str) -> Value {
    json!([
        cond("name", "==", json!(name)),
        cond(
            "external_ids",
            "includes",
            map_value(&BTreeMap::from([(
                CLUSTER_KEY.to_string(),
                tag.to_string()
            )]))
        ),
    ])
}

/// 바라는 Port_Group `pg`(묶음 번호 `n`)를 읽은 것과 견준 연산(한 트랜잭션). 없으면 ACL과 함께 넣고(`ports`는 비움),
/// 있으면 우리 표시가 있는 ACL만 견주어 같은 것은 두고 다른 것만 넣고 뺀다(빠진 ACL은 참조를 잃고 OVSDB가 지운다 —
/// 관리자가 우리 Port_Group에 넣은 ACL은 둔다). 규칙이 바뀌어도 한 트랜잭션이라 중간에 열리는 순간이 없다.
pub fn plan_port_group(n: usize, pg: &PortGroupRow, have: &PortGroupIndex) -> Vec<Value> {
    let mut ops = Vec::new();
    let current = have.by_name.get(pg.name.as_str()).copied();
    let by_uuid_acl = &have.acls;
    let mut kept = BTreeSet::new();
    let mut add = Vec::new();
    for (i, want) in pg.acls.iter().enumerate() {
        let found = current.and_then(|c| {
            c.acls
                .iter()
                .find(|u| !kept.contains(u.as_str()) && by_uuid_acl.get(u.as_str()) == Some(&want))
        });
        match found {
            Some(u) => {
                kept.insert(u.as_str());
            }
            None => {
                let name = format!("g{n}_{i}");
                ops.push(json!({"op": "insert", "table": "ACL", "uuid-name": name, "row": acl_columns(want)}));
                add.push(named_uuid(&name));
            }
        }
    }
    match current {
        None => {
            ops.push(json!({"op": "insert", "table": "Port_Group", "row": {
            "name": pg.name, "external_ids": map_value(&pg.external_ids), "acls": set_value(add)}}))
        }
        Some(c) => {
            if c.external_ids != pg.external_ids {
                ops.push(
                    json!({"op": "update", "table": "Port_Group", "where": by_uuid(&c.uuid),
                    "row": {"external_ids": map_value(&pg.external_ids)}}),
                );
            }
            let remove: Vec<Value> = c
                .acls
                .iter()
                .filter(|u| by_uuid_acl.contains_key(u.as_str()) && !kept.contains(u.as_str()))
                .map(|u| uuid_value(u))
                .collect();
            let mut mutations = Vec::new();
            if !remove.is_empty() {
                mutations.push(json!(["acls", "delete", set_value(remove)]));
            }
            if !add.is_empty() {
                mutations.push(json!(["acls", "insert", set_value(add)]));
            }
            if !mutations.is_empty() {
                ops.push(
                    json!({"op": "mutate", "table": "Port_Group", "where": by_uuid(&c.uuid),
                    "mutations": mutations}),
                );
            }
        }
    }
    ops
}

/// 네트워크 묶음에 넣는 포트 하나의 멤버 연산: 포트 `port`(있는 행 uuid나 넣는 행의 named-uuid, 읽은 uuid `uuid`)를
/// 바라는 Port_Group `want`에 넣고 우리 다른 Port_Group에서 뺀다. `want`에 넣을 때는 그 Port_Group이 (우리 표시로) 있는지
/// 먼저 `wait`한다 — 없으면 트랜잭션 전체가 실패한다(포트를 만들거나 바꾸지 않는다, §11.3).
pub fn membership_ops(
    tag: &str,
    port: &Value,
    uuid: Option<&str>,
    want: Option<&str>,
    have: &PortGroupIndex,
) -> Vec<Value> {
    let mut ops = Vec::new();
    let member_of: &[&ActualPortGroup] = uuid
        .and_then(|u| have.members.get(u))
        .map_or(&[], Vec::as_slice);
    for g in member_of {
        if Some(g.name.as_str()) != want {
            ops.push(
                json!({"op": "mutate", "table": "Port_Group", "where": by_uuid(&g.uuid),
                "mutations": [["ports", "delete", set_value(vec![port.clone()])]]}),
            );
        }
    }
    if let Some(name) = want {
        let already = member_of.iter().any(|g| g.name == name);
        if !already {
            ops.push(
                json!({"op": "wait", "table": "Port_Group", "where": ours(tag, name),
                "columns": ["name"], "until": "==", "rows": [{"name": name}], "timeout": 0}),
            );
            ops.push(
                json!({"op": "mutate", "table": "Port_Group", "where": ours(tag, name),
                "mutations": [["ports", "insert", set_value(vec![port.clone()])]]}),
            );
        }
    }
    ops
}

/// 쓰이지 않는 우리 Port_Group `g` 지우기. 남의 포트(우리 포트가 아닌 uuid)가 들어 있으면 지우지 않는다(None). 우리
/// 포트가 남아 있으면 앞 네트워크 묶음이 옮길 것이므로 `ports`가 빈 때만 지운다 — 그 묶음이 실패했으면 지우지 않고(그
/// 포트를 계속 거른다) 다음 차례에 다시 본다. 그 ACL은 참조를 잃고 OVSDB가 지운다.
pub fn delete_port_group(g: &ActualPortGroup, our_ports: &BTreeSet<&str>) -> Option<Value> {
    if g.ports.iter().any(|p| !our_ports.contains(p.as_str())) {
        return None;
    }
    Some(json!({"op": "delete", "table": "Port_Group", "where": [
        cond("_uuid", "==", uuid_value(&g.uuid)),
        cond("ports", "==", set_value(Vec::new())),
    ]}))
}

// ---- 원격 그룹의 Address_Set(계획 89 §7.1) ----

/// 원격 그룹 하나의 `Address_Set` 행(주소 체계마다 하나)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddressSetRow {
    pub name: String,
    /// 정렬된 주소 글
    pub addresses: Vec<String>,
    pub external_ids: BTreeMap<String, String>,
}

/// NB에서 읽은 우리 `Address_Set`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActualAddressSet {
    pub uuid: String,
    pub name: String,
    pub addresses: Vec<String>,
    pub external_ids: BTreeMap<String, String>,
}

/// 원격 그룹 이름 `used`(Port_Group 규칙이 가리키는 것)마다 `Address_Set` 둘(`_ip4`·`_ip6`, 이름 순). 주소는 그 그룹
/// 구성원 SDN NIC의 `ips`([`GroupMembers`]). 클러스터에 없는 그룹은 건너뛴다(그 규칙은 ACL이 없다 — [`port_group`]).
pub fn address_sets(
    tag: &str,
    used: &BTreeSet<String>,
    groups: &[SecurityGroup],
    members: &GroupMembers,
) -> Vec<AddressSetRow> {
    let mut out = Vec::new();
    for g in groups.iter().filter(|g| used.contains(&g.name)) {
        let base = address_set_base(tag, g.id);
        let addrs = members.addrs.get(&g.name);
        for (suffix, v4) in [("ip4", true), ("ip6", false)] {
            let mut addresses: Vec<String> = addrs
                .into_iter()
                .flatten()
                .filter(|a| a.is_ipv4() == v4)
                .map(|a| a.to_string())
                .collect();
            addresses.sort();
            addresses.dedup();
            out.push(AddressSetRow {
                name: format!("{base}_{suffix}"),
                addresses,
                external_ids: BTreeMap::from([
                    (CLUSTER_KEY.to_string(), tag.to_string()),
                    (SG_KEY.to_string(), g.id.to_string()),
                ]),
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// 바라는 `Address_Set`을 읽은 것과 견준 연산(한 트랜잭션): 없으면 넣고, 주소·표시가 다르면 바꾼다. 같으면 빈 목록.
pub fn plan_address_sets(want: &[AddressSetRow], have: &[ActualAddressSet]) -> Vec<Value> {
    let mut ops = Vec::new();
    for w in want {
        let addresses = set_value(w.addresses.iter().map(|a| json!(a)).collect());
        match have.iter().find(|h| h.name == w.name) {
            None => ops.push(json!({"op": "insert", "table": "Address_Set", "row": {
                "name": w.name, "addresses": addresses, "external_ids": map_value(&w.external_ids)}})),
            Some(h) => {
                let mut had = h.addresses.clone();
                had.sort();
                if had != w.addresses || h.external_ids != w.external_ids {
                    ops.push(json!({"op": "update", "table": "Address_Set", "where": by_uuid(&h.uuid),
                        "row": {"addresses": addresses, "external_ids": map_value(&w.external_ids)}}));
                }
            }
        }
    }
    ops
}

/// 바라지 않는 우리 `Address_Set` 지우기(Port_Group 묶음 뒤 — 가리키던 ACL이 먼저 바뀐다). 읽은 우리 ACL이 아직 가리키는
/// 것은 두고(앞 Port_Group 묶음이 실패했으면 그 drop 규칙이 열리지 않게) 다음 차례에 다시 본다. 없으면 빈 목록.
pub fn delete_address_sets(
    want: &[AddressSetRow],
    have: &[ActualAddressSet],
    acls: &[ActualAcl],
) -> Vec<Value> {
    have.iter()
        .filter(|h| !want.iter().any(|w| w.name == h.name))
        .filter(|h| {
            let r = format!("${}", h.name);
            !acls.iter().any(|a| {
                a.acl.matches.match_indices(&r).any(|(i, _)| {
                    // 이름이 더 긴 다른 집합의 앞부분이 아님
                    a.acl.matches[i + r.len()..]
                        .chars()
                        .next()
                        .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'))
                })
            })
        })
        .map(|h| json!({"op": "delete", "table": "Address_Set", "where": by_uuid(&h.uuid)}))
        .collect()
}

// ---- 기록 ACL의 상한 Meter(계획 89 §4.3) ----

/// 기록 ACL이 가리키는 `Meter` 하나(`fair` — ACL마다 chassis마다 따로 센다, 띠 하나 `drop`)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeterRow {
    pub name: String,
    /// 초당 패킷
    pub rate: i64,
    pub burst: i64,
    pub external_ids: BTreeMap<String, String>,
}

/// NB에서 읽은 우리 `Meter`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActualMeter {
    pub uuid: String,
    pub name: String,
    pub unit: String,
    pub fair: Option<bool>,
    pub bands: Vec<String>,
    pub external_ids: BTreeMap<String, String>,
}

/// NB에서 읽은 우리 `Meter_Band`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActualMeterBand {
    pub uuid: String,
    pub action: String,
    pub rate: i64,
    pub burst: i64,
}

/// 바라는 Port_Group의 ACL이 기록 미터를 가리키면 그 `Meter` 하나(상한은 nftables 기록 줄과 같은 수 —
/// [`LOG_RATE`](orbivisor_driver::firewall::LOG_RATE)·[`LOG_BURST`](orbivisor_driver::firewall::LOG_BURST)). 관측이
/// 없으면 비어 있다(계획 89 전과 같은 NB).
pub fn meter_rows(tag: &str, port_groups: &[PortGroupRow]) -> Vec<MeterRow> {
    let name = meter_name(tag);
    if !port_groups.iter().any(|g| {
        g.acls
            .iter()
            .any(|a| a.meter.as_deref() == Some(name.as_str()))
    }) {
        return Vec::new();
    }
    vec![MeterRow {
        name,
        rate: orbivisor_driver::firewall::LOG_RATE.into(),
        burst: orbivisor_driver::firewall::LOG_BURST.into(),
        external_ids: BTreeMap::from([(CLUSTER_KEY.to_string(), tag.to_string())]),
    }]
}

/// 바라는 `Meter`를 읽은 것과 견준 연산(한 트랜잭션, Port_Group 묶음보다 먼저 — ACL이 이름으로 가리킨다): 없으면 띠와 함께
/// 넣고, 단위·`fair`·띠·표시가 다르면 새 띠로 바꾼다(옛 띠는 참조를 잃고 OVSDB가 지운다). 같으면 빈 목록.
pub fn plan_meters(
    want: &[MeterRow],
    have: &[ActualMeter],
    bands: &[ActualMeterBand],
) -> Vec<Value> {
    let mut ops = Vec::new();
    for (n, w) in want.iter().enumerate() {
        let current = have.iter().find(|h| h.name == w.name);
        let same = current.is_some_and(|h| {
            h.unit == "pktps"
                && h.fair == Some(true)
                && h.external_ids == w.external_ids
                && match h.bands.as_slice() {
                    [b] => bands.iter().any(|x| {
                        x.uuid == *b && x.action == "drop" && x.rate == w.rate && x.burst == w.burst
                    }),
                    _ => false,
                }
        });
        if same {
            continue;
        }
        let band = format!("mb{n}");
        ops.push(json!({"op": "insert", "table": "Meter_Band", "uuid-name": band, "row": {
            "action": "drop", "rate": w.rate, "burst_size": w.burst, "external_ids": map_value(&w.external_ids)}}));
        let row = json!({"unit": "pktps", "fair": true, "bands": set_value(vec![named_uuid(&band)]),
            "external_ids": map_value(&w.external_ids)});
        match current {
            None => {
                let mut row = row;
                row["name"] = json!(w.name);
                ops.push(json!({"op": "insert", "table": "Meter", "row": row}));
            }
            Some(h) => ops.push(
                json!({"op": "update", "table": "Meter", "where": by_uuid(&h.uuid), "row": row}),
            ),
        }
    }
    ops
}

/// 바라지 않는 우리 `Meter` 지우기(Port_Group 묶음 뒤). 읽은 우리 ACL이 아직 가리키는 것은 두고 다음 차례에 다시 본다
/// (앞 묶음이 실패했으면 그 ACL의 기록이 상한 없이 남지 않게). 띠는 참조를 잃고 OVSDB가 지운다.
pub fn delete_meters(want: &[MeterRow], have: &[ActualMeter], acls: &[ActualAcl]) -> Vec<Value> {
    have.iter()
        .filter(|h| !want.iter().any(|w| w.name == h.name))
        .filter(|h| {
            !acls
                .iter()
                .any(|a| a.acl.meter.as_deref() == Some(h.name.as_str()))
        })
        .map(|h| json!({"op": "delete", "table": "Meter", "where": by_uuid(&h.uuid)}))
        .collect()
}
