//! VM NIC의 방화벽(보안 그룹). 클러스터의 방화벽 NIC를 nftables bridge family 규칙 글 하나로 만들고
//! `nft -f -`로 한 번에(원자적으로) 넣는다. opld가 root(또는 CAP_NET_ADMIN)로 돌아야 한다.

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;

use async_trait::async_trait;
use orbivisor_types::flow::{FlowDir, LogTag, RuleRef, Verdict, group_prefix};
use orbivisor_types::flow_watch::LogPolicy;
use orbivisor_types::security_group::{Action, Cidr, Direction, Protocol, Rule};
use orbivisor_types::vm::MacAddr;
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use crate::error::DriverError;
use crate::net::failure_text;

/// 방화벽이 켜진 NIC 하나
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirewallNic {
    /// NIC의 tap 장치 이름
    pub tap: String,
    /// NIC의 MAC. 나가는 패킷의 보낸 MAC이 이것이 아니면 막는다.
    pub mac: MacAddr,
    /// NIC 그룹 순서, 그룹 안 순서로 펼친 규칙
    pub rules: Vec<Rule>,
    /// 기록만(`mode: audit`) 그룹의 `drop` 규칙(계획 89 §7.2): `rules` 순번 → 기록 꼬리표(`ov1:w:…`). 막지 않고 기록한 뒤
    /// 통과시킨다. 비면 모두 집행.
    pub audit: BTreeMap<usize, LogTag>,
    /// 들어오기 기본 막기도 기록만(NIC의 그룹이 모두 기록만일 때 — `NicPolicy::audit_default_in`)
    pub audit_default_in: bool,
    /// 관측 NIC(계획 89-3 — `FlowWatch`가 덮거나 기록만 그룹을 건 NIC)면 무엇을 기록하나. 없으면 계획 89-2 전과 같은 글이다.
    pub observe: Option<Observe>,
    /// 포트 보안(계획 107 §6 — IPAM 주소가 있는 커널 NIC). 없으면 계획 107 전과 같은 글이다.
    pub port: Option<PortSecurity>,
}

/// 주소 있는 커널 NIC의 포트 보안(계획 107 §6): 나가기 체인 머리(MAC 검사 다음)에서 IPAM 주소가 아닌 보낸 주소(IPv4·ARP·
/// IPv6)와, 내장 DHCP NIC면 브리지로 새는 DHCP 요청을 버린다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortSecurity {
    /// NIC의 IPAM 주소(비지 않음)
    pub ips: Vec<IpAddr>,
    /// 주소와 함께 받는 보낸 주소 대역(계획 139-2 — NIC 허용 주소). 비면 계획 139-2 전과 같은 글이다.
    pub prefixes: Vec<Cidr>,
    /// 내장 DHCP NIC: 게스트의 `udp dport 67`을 브리지로 넘기지 않는다(노드 DHCP가 tap에서 먼저 받는다 — §5.1).
    pub dhcp_guard: bool,
    /// 보안 그룹이 없는 NIC: 규칙 체인 없이 위 검사만 하고 받아들인다.
    pub only: bool,
}

/// 관측 NIC의 기록(계획 89 §4.1): 판정 줄마다 앞에 같은 맞춤의 기록 줄(카운터 `fl_<tap>` + 상한 + NFLOG)을 둔다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observe {
    /// 허용·막힘 중 무엇을 기록하나
    pub log: LogPolicy,
    /// `rules[i]`에 맞은 새 연결의 꼬리표(`rules`와 같은 길이 — `NicPolicy::tag`)
    pub tags: Vec<LogTag>,
    /// 그룹이 없는 NIC: 거르지 않고(MAC 검사·기본 막기 없음) 새 연결만 `ov1:o:observe`로 기록한다.
    pub only: bool,
}

/// 기록 줄의 NFLOG 그룹과 상한(설정 `[flows]` — 기본은 [`NFLOG_GROUP`]·[`LOG_RATE`]·[`LOG_BURST`])
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogLimits {
    pub group: u16,
    /// 기록 줄마다(NIC마다 규칙 줄마다) 초당 상한
    pub rate: u32,
    pub burst: u32,
}

impl Default for LogLimits {
    fn default() -> Self {
        Self {
            group: NFLOG_GROUP,
            rate: LOG_RATE,
            burst: LOG_BURST,
        }
    }
}

/// 관측 NIC의 카운터 이름(`fl_<tap>` — 기록 줄에 맞은 새 연결 수, 상한 앞에서 센다)
pub fn counter_name(tap: &str) -> String {
    format!("fl_{tap}")
}

/// NFLOG 기록의 접두사(`log prefix`): 꼬리표 뒤에 빈칸과 기록한 체인의 방향(`in` — NIC로 들어옴, `out` — NIC에서 나감).
/// 그룹 없는 관측 NIC는 두 체인이 같은 꼬리표를 쓰고, 같은 브리지의 두 VM 사이 연결은 한 패킷이 두 NIC 체인을 함께 지나므로
/// 방향이 있어야 어느 NIC의 기록인지 안다.
pub fn log_prefix(tag: &LogTag, dir: FlowDir) -> String {
    let dir = match dir {
        FlowDir::In => "in",
        FlowDir::Out => "out",
    };
    format!("{tag} {dir}")
}

/// 원격 그룹 규칙(`Rule.remote_group`)이 가리키는 그룹과 그 구성원 주소(계획 89 §7.1). 테이블 안 이름 있는 집합
/// `sg_<id 끝 12자>_v4`·`_v6`이 된다. 구성원이 바뀌면 집합 원소만 바뀌고 규칙 줄은 그대로다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteSet {
    /// 그룹 이름(규칙의 `remote_group`)
    pub name: String,
    pub id: Uuid,
    pub addrs: BTreeSet<IpAddr>,
}

/// 기록 줄이 쓰는 NFLOG 그룹(계획 89 §4.1 — 수집기가 붙는다. 붙은 것이 없으면 커널이 버린다)
pub const NFLOG_GROUP: u16 = 4211;
/// 기록 줄마다(NIC마다 규칙 줄마다) 초당 상한과 몰림(§4.3)
pub const LOG_RATE: u32 = 200;
pub const LOG_BURST: u32 = 100;
/// 기록에 담는 머리 바이트(IP·L4 머리 — 페이로드는 모으지 않는다, §13)
pub const LOG_SNAPLEN: u32 = 128;

/// 클러스터 태그 `tag`의 테이블 `bridge opl_<tag>`를 `nics`로 바꾸는 nft 글. 테이블을 (없으면) 만들고
/// 지운 뒤 새로 정의하므로 한 번에 넣으면 원자적으로 바뀐다. 방화벽 NIC가 없으면 지우기만 한다.
/// 사용자 글자(이름·설명)는 넣지 않고, tap 이름이 `[a-z0-9]`가 아닌 NIC와 앞 NIC와 tap 이름이 같은
/// NIC는 건너뛴다.
/// NIC를 tap 이름 순으로 정렬하므로 같은 입력이면 같은 글이다.
///
/// 계획 89: 원격 그룹 규칙은 `sets`의 그 그룹 집합(`ip saddr @sg_<h12>_v4` — 주소 체계마다 한 줄)으로 맞춘다. 집합은 규칙이
/// 가리키는 것만 적고, `sets`에 없는 그룹을 가리키는 규칙은 아무것에도 맞지 않으므로 적지 않는다. 기록만 규칙은 같은 맞춤의
/// 기록 줄(`limit` + `log`) 뒤에 통과 줄이다(`limit`를 넘은 패킷이 판정까지 건너뛰지 않게 줄을 나눈다). 원격 그룹·기록만을
/// 쓰지 않는 NIC의 글은 계획 89 전과 바이트까지 같다.
pub fn ruleset(tag: &str, nics: &[FirewallNic], sets: &[RemoteSet]) -> String {
    ruleset_with(tag, nics, sets, &LogLimits::default())
}

/// [`ruleset`]에 기록 줄의 NFLOG 그룹·상한을 준다(계획 89-3). 관측 NIC(`observe`)는 기록 줄마다 카운터 `fl_<tap>`을 세고
/// (상한 앞), 그룹이 있으면 판정 줄마다 앞에 기록 줄을, 끝 기본 판정(들어오기 막기·나가기 보내기)에도 기록 줄을 둔다. 그룹이
/// 없는 관측 NIC는 두 체인 모두 새 연결을 기록하고 통과시킨다(뜻은 지금과 같다 — 거르지 않음). 관측 아닌 NIC의 글은 바이트까지
/// 그대로다.
pub fn ruleset_with(
    tag: &str,
    nics: &[FirewallNic],
    sets: &[RemoteSet],
    limits: &LogLimits,
) -> String {
    let table = format!("bridge opl_{tag}");
    let mut out = format!("table {table} {{}}\ndelete table {table}\n");
    let mut nics: Vec<&FirewallNic> = nics
        .iter()
        .filter(|nic| {
            let ok = safe_ifname(&nic.tap);
            if !ok {
                tracing::warn!(tap = %nic.tap, "skipping a firewall NIC with an unexpected tap name");
            }
            ok
        })
        .collect();
    if nics.is_empty() {
        return out;
    }
    // 같은 tap 이름이 둘이면(맵 원소가 겹쳐 글 전체가 실패한다) 첫 것만 쓴다. 정렬은 안정적이다.
    nics.sort_by(|a, b| a.tap.cmp(&b.tap));
    nics.dedup_by(|later, first| {
        let same = later.tap == first.tap;
        if same {
            tracing::warn!(tap = %later.tap, "skipping a firewall NIC with a duplicate tap name");
        }
        same
    });

    out.push_str(&format!("table {table} {{\n"));
    // 규칙이 가리키는 원격 그룹 집합(이름 순 — 그룹 이름은 겹치지 않는다). 체인보다 먼저 적는다.
    let used: BTreeSet<&str> = nics
        .iter()
        .flat_map(|n| n.rules.iter().filter_map(|r| r.remote_group.as_deref()))
        .collect();
    let sets: BTreeMap<&str, &RemoteSet> = sets
        .iter()
        .filter(|s| used.contains(s.name.as_str()))
        .map(|s| (s.name.as_str(), s))
        .collect();
    let mut seen = BTreeSet::new();
    for set in sets.values() {
        let base = set_name(set.id);
        if !seen.insert(base.clone()) {
            continue;
        }
        for (suffix, kind, v4) in [("v4", "ipv4_addr", true), ("v6", "ipv6_addr", false)] {
            out.push_str(&format!(
                "\tset {base}_{suffix} {{\n\t\ttype {kind}\n\t\tflags interval\n"
            ));
            let elements: Vec<String> = set
                .addrs
                .iter()
                .map(|a| a.to_canonical())
                .filter(|a| a.is_ipv4() == v4)
                .map(|a| a.to_string())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            if !elements.is_empty() {
                out.push_str(&format!("\t\telements = {{ {} }}\n", elements.join(", ")));
            }
            out.push_str("\t}\n");
        }
    }
    let set_of = |rule: &Rule| -> Option<String> {
        rule.remote_group
            .as_deref()
            .and_then(|g| sets.get(g))
            .map(|s| set_name(s.id))
    };
    // 관측 NIC의 카운터(쓰는 줄보다 먼저)
    for nic in nics.iter().filter(|n| n.observe.is_some()) {
        out.push_str(&format!("\tcounter {} {{\n\t}}\n", counter_name(&nic.tap)));
    }
    // 맵이 가리키는 체인, 훅 체인이 가리키는 맵을 먼저 적는다.
    for nic in &nics {
        let port_only = nic.port.as_ref().is_some_and(|p| p.only);
        if port_only || nic.observe.as_ref().is_some_and(|o| o.only) {
            only_chains(&mut out, nic, limits);
            continue;
        }
        // 규칙 `i`(그 방향의 체인)의 기록 문장: 기록만 규칙은 늘, 관측 NIC는 그 판정을 기록할 때
        let log_of = |i: usize, dir: FlowDir| -> Option<String> {
            let counter = nic.observe.as_ref().map(|_| counter_name(&nic.tap));
            if let Some(tag) = nic.audit.get(&i) {
                return Some(log_statement(limits, tag, dir, counter.as_deref()));
            }
            let observe = nic.observe.as_ref()?;
            let tag = observe.tags.get(i)?;
            wants(observe.log, tag.verdict)
                .then(|| log_statement(limits, tag, dir, counter.as_deref()))
        };
        out.push_str(&format!("\tchain o_{} {{\n", nic.tap));
        out.push_str(&format!("\t\tether saddr != {} drop\n", nic.mac));
        port_lines(&mut out, nic.port.as_ref());
        for line in [
            "meta protocol arp return",
            "ct state established,related return",
            "ct state invalid drop",
        ] {
            out.push_str(&format!("\t\t{line}\n"));
        }
        for (i, rule) in nic.rules.iter().enumerate() {
            if rule.direction == Direction::Out {
                let log = log_of(i, FlowDir::Out);
                let pass = nic.audit.contains_key(&i);
                for line in rule_lines(rule, set_of(rule).as_deref(), log.as_deref(), pass) {
                    out.push_str(&format!("\t\t{line}\n"));
                }
            }
        }
        // 맞는 나가기 규칙이 없어 보냄(관측 NIC가 허용을 기록할 때)
        if let Some(observe) = &nic.observe
            && observe.log.allowed
        {
            let tag = LogTag {
                verdict: Verdict::Allow,
                rule: RuleRef::DefaultOut,
            };
            let counter = counter_name(&nic.tap);
            out.push_str(&format!(
                "\t\t{}\n",
                log_statement(limits, &tag, FlowDir::Out, Some(&counter))
            ));
        }
        out.push_str("\t}\n");

        out.push_str(&format!("\tchain i_{} {{\n", nic.tap));
        for line in [
            "meta protocol arp accept",
            "icmpv6 type { nd-neighbor-solicit, nd-neighbor-advert, nd-router-advert } accept",
            "udp sport 67 udp dport 68 accept",
            "udp sport 547 udp dport 546 accept",
            "ct state established,related accept",
            "ct state invalid drop",
        ] {
            out.push_str(&format!("\t\t{line}\n"));
        }
        for (i, rule) in nic.rules.iter().enumerate() {
            if rule.direction == Direction::In {
                let log = log_of(i, FlowDir::In);
                let pass = nic.audit.contains_key(&i);
                for line in rule_lines(rule, set_of(rule).as_deref(), log.as_deref(), pass) {
                    out.push_str(&format!("\t\t{line}\n"));
                }
            }
        }
        let counter = nic.observe.as_ref().map(|_| counter_name(&nic.tap));
        if nic.audit_default_in {
            let tag = LogTag {
                verdict: Verdict::WouldDeny,
                rule: RuleRef::DefaultIn,
            };
            out.push_str(&format!(
                "\t\t{}\n\t\taccept\n\t}}\n",
                log_statement(limits, &tag, FlowDir::In, counter.as_deref())
            ));
        } else {
            if let Some(observe) = &nic.observe
                && observe.log.denied
            {
                let tag = LogTag {
                    verdict: Verdict::Deny,
                    rule: RuleRef::DefaultIn,
                };
                out.push_str(&format!(
                    "\t\t{}\n",
                    log_statement(limits, &tag, FlowDir::In, counter.as_deref())
                ));
            }
            out.push_str("\t\tdrop\n\t}\n");
        }
    }
    for (map, prefix) in [("out_nics", "o_"), ("in_nics", "i_")] {
        let elements: Vec<String> = nics
            .iter()
            .map(|nic| format!("\"{}\" : jump {prefix}{}", nic.tap, nic.tap))
            .collect();
        out.push_str(&format!(
            "\tmap {map} {{\n\t\ttype ifname : verdict\n\t\telements = {{ {} }}\n\t}}\n",
            elements.join(", ")
        ));
    }
    for (hook, lines) in [
        (
            "forward",
            &["iifname vmap @out_nics", "oifname vmap @in_nics"][..],
        ),
        ("input", &["iifname vmap @out_nics"][..]),
        ("output", &["oifname vmap @in_nics"][..]),
    ] {
        out.push_str(&format!(
            "\tchain {hook} {{\n\t\ttype filter hook {hook} priority 0; policy accept;\n"
        ));
        for line in lines {
            out.push_str(&format!("\t\t{line}\n"));
        }
        out.push_str("\t}\n");
    }
    out.push_str("}\n");
    out
}

/// nft 글에 그대로 넣어도 되는 장치 이름(tap 이름 모양 `op…`, 1~15자 `[a-z0-9]`)
pub(crate) fn safe_ifname(name: &str) -> bool {
    (1..=15).contains(&name.len())
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// 원격 그룹 집합 이름의 앞부분 `sg_<그룹 id 끝 12자>`(뒤에 `_v4`·`_v6`)
fn set_name(id: Uuid) -> String {
    format!("sg_{}", group_prefix(id))
}

/// 기록 문장([새 연결 + 카운터 +] 상한 + NFLOG). 꼬리표는 우리가 만든 `[a-z0-9:.-]` 글자뿐이다. 카운터는 상한 앞이라 상한으로 놓친
/// 새 연결까지 센다(수집기가 기록 수와 견주어 `sampled`를 셈).
fn log_statement(limits: &LogLimits, tag: &LogTag, dir: FlowDir, counter: Option<&str>) -> String {
    // 관측 NIC는 새 연결만 센다(conntrack이 따지지 않는 IPv6 이웃 찾기·IP 아닌 프레임은 기록하지 않음).
    let counter = counter
        .map(|c| format!("ct state new counter name \"{c}\" "))
        .unwrap_or_default();
    format!(
        "{counter}limit rate {}/second burst {} packets log prefix \"{}\" group {} snaplen {LOG_SNAPLEN}",
        limits.rate,
        limits.burst,
        log_prefix(tag, dir),
        limits.group
    )
}

/// 관측이 이 판정을 기록하나(막힐 뻔함은 막힘 쪽, 관측만은 허용 쪽)
fn wants(log: LogPolicy, verdict: Verdict) -> bool {
    match verdict {
        Verdict::Allow | Verdict::Observe => log.allowed,
        Verdict::Deny | Verdict::WouldDeny => log.denied,
    }
}

/// 포트 보안 줄(계획 107 §6, 나가기 체인의 MAC 검사 다음): 보낸 주소가 IPAM 주소가 아니면 버린다 — IPv4(0.0.0.0은 DHCP
/// DISCOVER), ARP(0.0.0.0은 ARP 탐침), IPv6(링크 로컬·`::`는 이웃 찾기·DAD). 주소 체계는 다른 줄처럼 `meta protocol`로 본다.
/// 내장 DHCP NIC는 DHCP 요청(`udp dport 67`)도 브리지로 넘기지 않는다. 허용 주소 대역(`prefixes`, 계획 139-2)은 같은 집합에
/// 주소 다음에 든다. 익명 집합의 원소가 겹치면 nft가 거절하므로 다른 원소에 덮이는 원소(같은 것은 뒤의 것)는 뺀다.
fn port_lines(out: &mut String, port: Option<&PortSecurity>) {
    let Some(port) = port else {
        return;
    };
    let list = |v4: bool, extra: &[Cidr]| -> String {
        let host = |a: IpAddr| Cidr {
            addr: a,
            prefix: if a.is_ipv4() { 32 } else { 128 },
        };
        let mut items: Vec<Cidr> = port
            .ips
            .iter()
            .map(|a| a.to_canonical())
            .filter(|a| a.is_ipv4() == v4)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(host)
            .collect();
        items.extend(
            port.prefixes
                .iter()
                .filter(|c| c.addr.is_ipv4() == v4)
                .collect::<BTreeSet<_>>(),
        );
        items.extend(extra);
        let covers =
            |big: &Cidr, small: &Cidr| big.prefix <= small.prefix && big.contains(small.addr);
        let kept: Vec<String> = items
            .iter()
            .enumerate()
            .filter(|(i, c)| {
                !items
                    .iter()
                    .enumerate()
                    .any(|(j, o)| j != *i && covers(o, c) && (o != *c || j < *i))
            })
            .map(|(_, c)| {
                if c.prefix == if c.addr.is_ipv4() { 32 } else { 128 } {
                    c.addr.to_string()
                } else {
                    c.to_string()
                }
            })
            .collect();
        kept.join(", ")
    };
    let any = |s: &str| -> Cidr { s.parse().expect("fixed address") };
    for line in [
        format!(
            "meta protocol ip ip saddr != {{ {} }} drop",
            list(true, &[any("0.0.0.0")])
        ),
        format!(
            "meta protocol arp arp saddr ip != {{ {} }} drop",
            list(true, &[any("0.0.0.0")])
        ),
        format!(
            "meta protocol ip6 ip6 saddr != {{ {} }} drop",
            list(false, &[any("fe80::/10"), any("::")])
        ),
    ] {
        out.push_str(&format!("\t\t{line}\n"));
    }
    if port.dhcp_guard {
        out.push_str("\t\tudp dport 67 drop\n");
    }
}

/// 그룹 없는 NIC의 두 체인: 포트 보안 NIC(`port.only`)는 MAC·포트 보안 검사를, 관측 NIC는 새 연결 기록을 하고 모두 통과
/// (나가기 `return` — 받는 NIC의 들어오기 검사가 남는다).
fn only_chains(out: &mut String, nic: &FirewallNic, limits: &LogLimits) {
    let tag = LogTag {
        verdict: Verdict::Observe,
        rule: RuleRef::Observe,
    };
    let counter = counter_name(&nic.tap);
    let observe = nic.observe.as_ref().filter(|o| o.only);
    for (prefix, dir, verdict) in [
        ("o_", FlowDir::Out, "return"),
        ("i_", FlowDir::In, "accept"),
    ] {
        out.push_str(&format!("\tchain {prefix}{} {{\n", nic.tap));
        if dir == FlowDir::Out
            && let Some(port) = &nic.port
        {
            out.push_str(&format!("\t\tether saddr != {} drop\n", nic.mac));
            port_lines(out, Some(port));
        }
        if observe.is_some_and(|o| o.log.allowed) {
            out.push_str(&format!(
                "\t\t{}\n",
                log_statement(limits, &tag, dir, Some(&counter))
            ));
        }
        out.push_str(&format!("\t\t{verdict}\n\t}}\n"));
    }
}

/// 규칙 하나 → nft 규칙 줄들(계획 89). 원격 그룹 규칙은 집합 `set`(없으면 맞는 것이 없어 줄도 없음)으로 주소 체계마다 한
/// 줄. 기록 문장 `log`가 있으면 맞춤마다 같은 맞춤의 기록 줄을 판정 줄 앞에 두고, 기록만 규칙(`pass`)은 판정 대신 통과.
/// 그 밖은 [`rule_line`] 한 줄.
fn rule_lines(rule: &Rule, set: Option<&str>, log: Option<&str>, pass: bool) -> Vec<String> {
    let field = match rule.direction {
        Direction::In => "saddr",
        Direction::Out => "daddr",
    };
    let addrs: Vec<Option<String>> = match (&rule.remote_group, set) {
        (None, _) => vec![None],
        (Some(_), None) => return Vec::new(),
        (Some(_), Some(set)) => {
            let v4 = format!("meta protocol ip ip {field} @{set}_v4");
            let v6 = format!("meta protocol ip6 ip6 {field} @{set}_v6");
            match rule.protocol {
                Some(Protocol::Icmp) => vec![Some(v4)],
                Some(Protocol::Icmpv6) => vec![Some(v6)],
                _ => vec![Some(v4), Some(v6)],
            }
        }
    };
    let mut out = Vec::new();
    for addr in addrs {
        let mut parts = match addr {
            Some(a) => vec![a],
            None => address_part(rule).into_iter().collect(),
        };
        parts.extend(l4_parts(rule));
        if let Some(log) = log {
            let mut line = parts.clone();
            line.push(log.to_string());
            out.push(line.join(" "));
        }
        parts.push(
            if pass {
                match rule.direction {
                    Direction::In => "accept",
                    Direction::Out => "return",
                }
            } else {
                verdict(rule)
            }
            .to_string(),
        );
        out.push(parts.join(" "));
    }
    out
}

/// 규칙 하나 → nft 규칙 한 줄. 나가기 체인의 허용은 `return`(받는 쪽 들어오기 검사가 남는다).
#[cfg(test)]
fn rule_line(rule: &Rule) -> String {
    let mut parts: Vec<String> = address_part(rule).into_iter().collect();
    parts.extend(l4_parts(rule));
    parts.push(verdict(rule).to_string());
    parts.join(" ")
}

/// 원격 CIDR의 맞춤(없으면 None)
fn address_part(rule: &Rule) -> Option<String> {
    let remote = rule.remote?;
    let field = match rule.direction {
        Direction::In => "saddr",
        Direction::Out => "daddr",
    };
    // 주소 체계는 `ether type`(nft가 `ip daddr`에 저절로 붙이는 조건) 대신 `meta protocol`로 본다.
    // VLAN-aware 브리지에서 태그가 붙은 프레임은 `ether type`이 802.1Q로 보일 수 있다. 접두사
    // 0(`0.0.0.0/0`, `::/0`)은 그 주소 체계의 모든 패킷이다.
    Some(match (remote.addr, remote.prefix) {
        (IpAddr::V4(_), 0) => "meta protocol ip".to_string(),
        (IpAddr::V6(_), 0) => "meta protocol ip6".to_string(),
        (IpAddr::V4(_), _) => format!("meta protocol ip ip {field} {remote}"),
        (IpAddr::V6(_), _) => format!("meta protocol ip6 ip6 {field} {remote}"),
    })
}

/// 프로토콜·포트 맞춤
fn l4_parts(rule: &Rule) -> Vec<String> {
    let mut parts = Vec::new();
    if let Some(protocol) = rule.protocol {
        parts.push(
            match protocol {
                Protocol::Tcp => "meta l4proto tcp",
                Protocol::Udp => "meta l4proto udp",
                Protocol::Icmp => "meta l4proto icmp",
                Protocol::Icmpv6 => "meta l4proto ipv6-icmp",
            }
            .to_string(),
        );
    }
    if let Some(ports) = rule.ports {
        parts.push(format!("th dport {ports}"));
    }
    parts
}

/// 규칙의 판정 문장. 나가기 체인의 허용은 `return`(받는 쪽 들어오기 검사가 남는다).
fn verdict(rule: &Rule) -> &'static str {
    match (rule.direction, rule.action) {
        (Direction::In, Action::Accept) => "accept",
        (Direction::Out, Action::Accept) => "return",
        (_, Action::Drop) => "drop",
    }
}

/// 방화벽 규칙 글을 넣는다. 테스트에서 바꿔 끼울 수 있게 트레이트로 둔다.
#[async_trait]
pub trait Firewall: Send + Sync + std::fmt::Debug {
    /// `ruleset`이 만든 글을 한 번에 넣는다.
    async fn apply(&self, ruleset: &str) -> Result<(), DriverError>;
}

/// `nft -f -`로 규칙 글을 넣는다.
#[derive(Debug, Default)]
pub struct Nft {
    /// 있으면 이 네트워크 이름공간에서 `nft`를 부른다(`ip netns exec NAME`, 시험용).
    netns: Option<String>,
}

impl Nft {
    pub fn in_netns(name: impl Into<String>) -> Self {
        Self {
            netns: Some(name.into()),
        }
    }
}

#[async_trait]
impl Firewall for Nft {
    async fn apply(&self, ruleset: &str) -> Result<(), DriverError> {
        let mut cmd = match &self.netns {
            Some(ns) => {
                let mut cmd = tokio::process::Command::new("ip");
                cmd.args(["netns", "exec", ns, "nft", "-f", "-"]);
                cmd
            }
            None => {
                let mut cmd = tokio::process::Command::new("nft");
                cmd.args(["-f", "-"]);
                cmd
            }
        };
        let mut child = cmd
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let mut stdin = child.stdin.take().expect("stdin is piped");
        // 쓰다 실패하면(nft가 먼저 끝남) 종료 상태와 stderr가 까닭을 말한다.
        let _ = stdin.write_all(ruleset.as_bytes()).await;
        drop(stdin);
        let output = child.wait_with_output().await?;
        if !output.status.success() {
            return Err(DriverError::ToolFailed {
                tool: "nft",
                stderr: failure_text(&output.stderr, output.status),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "table bridge opl_abc {}\ndelete table bridge opl_abc\n";

    /// 내장 체인(나가기 앞부분)
    fn out_head(mac: &str) -> String {
        format!(
            "\t\tether saddr != {mac} drop\n\
             \t\tmeta protocol arp return\n\
             \t\tct state established,related return\n\
             \t\tct state invalid drop\n"
        )
    }

    const IN_HEAD: &str = "\t\tmeta protocol arp accept\n\
        \t\ticmpv6 type { nd-neighbor-solicit, nd-neighbor-advert, nd-router-advert } accept\n\
        \t\tudp sport 67 udp dport 68 accept\n\
        \t\tudp sport 547 udp dport 546 accept\n\
        \t\tct state established,related accept\n\
        \t\tct state invalid drop\n";

    const HOOKS: &str = "\tchain forward {\n\
        \t\ttype filter hook forward priority 0; policy accept;\n\
        \t\tiifname vmap @out_nics\n\
        \t\toifname vmap @in_nics\n\
        \t}\n\
        \tchain input {\n\
        \t\ttype filter hook input priority 0; policy accept;\n\
        \t\tiifname vmap @out_nics\n\
        \t}\n\
        \tchain output {\n\
        \t\ttype filter hook output priority 0; policy accept;\n\
        \t\toifname vmap @in_nics\n\
        \t}\n";

    fn rule(json: &str) -> Rule {
        serde_json::from_str(json).unwrap()
    }

    fn nic(tap: &str, mac: &str, rules: Vec<Rule>) -> FirewallNic {
        FirewallNic {
            tap: tap.into(),
            mac: mac.parse().unwrap(),
            rules,
            audit: BTreeMap::new(),
            audit_default_in: false,
            observe: None,
            port: None,
        }
    }

    #[test]
    fn no_nics_only_deletes_the_table() {
        assert_eq!(ruleset("abc", &[], &[]), HEAD);
    }

    #[test]
    fn one_nic_without_rules_drops_everything_in() {
        let text = ruleset(
            "abc",
            &[nic("op0123456789n0", "52:54:00:aa:bb:cc", vec![])],
            &[],
        );
        let expected = format!(
            "{HEAD}table bridge opl_abc {{\n\
             \tchain o_op0123456789n0 {{\n{out}\t}}\n\
             \tchain i_op0123456789n0 {{\n{IN_HEAD}\t\tdrop\n\t}}\n\
             \tmap out_nics {{\n\
             \t\ttype ifname : verdict\n\
             \t\telements = {{ \"op0123456789n0\" : jump o_op0123456789n0 }}\n\
             \t}}\n\
             \tmap in_nics {{\n\
             \t\ttype ifname : verdict\n\
             \t\telements = {{ \"op0123456789n0\" : jump i_op0123456789n0 }}\n\
             \t}}\n\
             {HOOKS}}}\n",
            out = out_head("52:54:00:aa:bb:cc"),
        );
        assert_eq!(text, expected);
    }

    #[test]
    fn two_nics_are_sorted_by_tap_name() {
        let a = nic(
            "opbbbbbbbbbbn0",
            "52:54:00:00:00:02",
            vec![rule(
                r#"{"direction":"in","action":"accept","protocol":"tcp","ports":"22"}"#,
            )],
        );
        let b = nic(
            "opaaaaaaaaaan1",
            "52:54:00:00:00:01",
            vec![rule(
                r#"{"direction":"out","action":"drop","protocol":"tcp","ports":"25"}"#,
            )],
        );
        let text = ruleset("abc", &[a.clone(), b.clone()], &[]);
        // 입력 순서가 달라도 같은 글
        assert_eq!(text, ruleset("abc", &[b, a], &[]));
        let expected = format!(
            "{HEAD}table bridge opl_abc {{\n\
             \tchain o_opaaaaaaaaaan1 {{\n{out1}\t\tmeta l4proto tcp th dport 25 drop\n\t}}\n\
             \tchain i_opaaaaaaaaaan1 {{\n{IN_HEAD}\t\tdrop\n\t}}\n\
             \tchain o_opbbbbbbbbbbn0 {{\n{out2}\t}}\n\
             \tchain i_opbbbbbbbbbbn0 {{\n{IN_HEAD}\t\tmeta l4proto tcp th dport 22 accept\n\t\tdrop\n\t}}\n\
             \tmap out_nics {{\n\
             \t\ttype ifname : verdict\n\
             \t\telements = {{ \"opaaaaaaaaaan1\" : jump o_opaaaaaaaaaan1, \"opbbbbbbbbbbn0\" : jump o_opbbbbbbbbbbn0 }}\n\
             \t}}\n\
             \tmap in_nics {{\n\
             \t\ttype ifname : verdict\n\
             \t\telements = {{ \"opaaaaaaaaaan1\" : jump i_opaaaaaaaaaan1, \"opbbbbbbbbbbn0\" : jump i_opbbbbbbbbbbn0 }}\n\
             \t}}\n\
             {HOOKS}}}\n",
            out1 = out_head("52:54:00:00:00:01"),
            out2 = out_head("52:54:00:00:00:02"),
        );
        assert_eq!(text, expected);
    }

    #[test]
    fn rules_keep_their_order_within_a_direction() {
        let rules = vec![
            rule(r#"{"direction":"in","action":"drop","remote":"10.0.0.5"}"#),
            rule(r#"{"direction":"out","action":"accept","protocol":"udp","ports":"53"}"#),
            rule(r#"{"direction":"in","action":"accept","remote":"10.0.0.0/8"}"#),
            rule(r#"{"direction":"out","action":"drop"}"#),
        ];
        let text = ruleset("abc", &[nic("op0n0", "52:54:00:aa:bb:cc", rules)], &[]);
        let out = format!(
            "\tchain o_op0n0 {{\n{}\t\tmeta l4proto udp th dport 53 return\n\t\tdrop\n\t}}\n",
            out_head("52:54:00:aa:bb:cc")
        );
        assert!(text.contains(&out), "{text}");
        let inn = format!(
            "\tchain i_op0n0 {{\n{IN_HEAD}\t\tmeta protocol ip ip saddr 10.0.0.5/32 drop\n\
             \t\tmeta protocol ip ip saddr 10.0.0.0/8 accept\n\t\tdrop\n\t}}\n"
        );
        assert!(text.contains(&inn), "{text}");
    }

    #[test]
    fn each_rule_shape() {
        let cases = [
            (r#"{"direction":"in","action":"accept"}"#, "accept"),
            (r#"{"direction":"in","action":"drop"}"#, "drop"),
            (r#"{"direction":"out","action":"accept"}"#, "return"),
            (r#"{"direction":"out","action":"drop"}"#, "drop"),
            (
                r#"{"direction":"in","action":"accept","protocol":"tcp","ports":"8000-8080"}"#,
                "meta l4proto tcp th dport 8000-8080 accept",
            ),
            (
                r#"{"direction":"in","action":"accept","protocol":"udp"}"#,
                "meta l4proto udp accept",
            ),
            (
                r#"{"direction":"in","action":"accept","protocol":"icmp"}"#,
                "meta l4proto icmp accept",
            ),
            (
                r#"{"direction":"in","action":"accept","protocol":"icmpv6"}"#,
                "meta l4proto ipv6-icmp accept",
            ),
            (
                r#"{"direction":"in","action":"accept","protocol":"tcp","ports":"22","remote":"10.0.0.0/8"}"#,
                "meta protocol ip ip saddr 10.0.0.0/8 meta l4proto tcp th dport 22 accept",
            ),
            (
                r#"{"direction":"out","action":"drop","protocol":"udp","ports":"53","remote":"192.168.1.1"}"#,
                "meta protocol ip ip daddr 192.168.1.1/32 meta l4proto udp th dport 53 drop",
            ),
            (
                r#"{"direction":"in","action":"accept","protocol":"icmpv6","remote":"2001:db8::/32"}"#,
                "meta protocol ip6 ip6 saddr 2001:db8::/32 meta l4proto ipv6-icmp accept",
            ),
            (
                r#"{"direction":"out","action":"accept","remote":"fd00::1"}"#,
                "meta protocol ip6 ip6 daddr fd00::1/128 return",
            ),
            (
                r#"{"direction":"in","action":"accept","protocol":"tcp","ports":"80","remote":"0.0.0.0/0"}"#,
                "meta protocol ip meta l4proto tcp th dport 80 accept",
            ),
            (
                r#"{"direction":"out","action":"drop","remote":"::/0"}"#,
                "meta protocol ip6 drop",
            ),
        ];
        for (json, line) in cases {
            assert_eq!(rule_line(&rule(json)), line, "{json}");
        }
    }

    #[test]
    fn only_the_first_nic_of_a_tap_name_is_used() {
        let first = nic(
            "op0n0",
            "52:54:00:00:00:01",
            vec![rule(r#"{"direction":"in","action":"accept"}"#)],
        );
        let second = nic("op0n0", "52:54:00:00:00:02", vec![]);
        let text = ruleset(
            "abc",
            &[
                nic("op1n0", "52:54:00:00:00:03", vec![]),
                first.clone(),
                second,
            ],
            &[],
        );
        assert_eq!(
            text,
            ruleset(
                "abc",
                &[nic("op1n0", "52:54:00:00:00:03", vec![]), first],
                &[]
            )
        );
        assert_eq!(text.matches("chain o_op0n0 {").count(), 1, "{text}");
        assert!(
            text.contains("ether saddr != 52:54:00:00:00:01 drop"),
            "{text}"
        );
        assert!(!text.contains("52:54:00:00:00:02"), "{text}");
    }

    #[test]
    fn nics_with_unsafe_tap_names_are_skipped() {
        for tap in ["", "op0123456789n0xy", "Op0n0", "op0n0\"", "op0 n0", "op-0"] {
            assert_eq!(
                ruleset("abc", &[nic(tap, "52:54:00:aa:bb:cc", vec![])], &[]),
                HEAD,
                "{tap:?}"
            );
        }
        let text = ruleset(
            "abc",
            &[
                nic("op;drop", "52:54:00:aa:bb:cc", vec![]),
                nic("op0n0", "52:54:00:aa:bb:cd", vec![]),
            ],
            &[],
        );
        assert!(!text.contains("op;"), "{text}");
        assert!(text.contains("\"op0n0\" : jump o_op0n0 }"), "{text}");
    }

    /// 계획 89 §7.1: 원격 그룹 규칙은 집합 둘(주소 체계마다)과 그것을 가리키는 줄이 된다. 집합은 가리키는 것만, 원소는
    /// 정렬·겹침 없이, 빈 집합은 원소 줄 없이. `sets`에 없는 그룹을 가리키는 규칙은 줄이 없다.
    #[test]
    fn remote_groups_become_named_sets() {
        let app: Uuid = "3f2a9c01-b2d4-4e5f-8a9b-0c1d2e3f4a5b".parse().unwrap();
        let other: Uuid = "aaaaaaaa-b2d4-4e5f-8a9b-0c1d2e3f4a5b".parse().unwrap();
        let ip = |s: &str| -> IpAddr { s.parse().unwrap() };
        let sets = vec![
            RemoteSet {
                name: "app".into(),
                id: app,
                addrs: BTreeSet::from([ip("10.1.0.6"), ip("10.1.0.5"), ip("fd00::5")]),
            },
            // 아무 규칙도 가리키지 않는 그룹은 적지 않는다.
            RemoteSet {
                name: "unused".into(),
                id: other,
                addrs: BTreeSet::from([ip("10.9.9.9")]),
            },
        ];
        let rules = vec![
            rule(
                r#"{"direction":"in","action":"accept","protocol":"tcp","ports":"5432","remote_group":"app"}"#,
            ),
            rule(r#"{"direction":"in","action":"accept","protocol":"icmp","remote_group":"app"}"#),
            rule(r#"{"direction":"out","action":"drop","protocol":"icmpv6","remote_group":"app"}"#),
            rule(r#"{"direction":"in","action":"accept","remote_group":"gone"}"#),
        ];
        let text = ruleset("abc", &[nic("op0n0", "52:54:00:aa:bb:cc", rules)], &sets);
        let expected_sets = "table bridge opl_abc {\n\
             \tset sg_0c1d2e3f4a5b_v4 {\n\t\ttype ipv4_addr\n\t\tflags interval\n\
             \t\telements = { 10.1.0.5, 10.1.0.6 }\n\t}\n\
             \tset sg_0c1d2e3f4a5b_v6 {\n\t\ttype ipv6_addr\n\t\tflags interval\n\
             \t\telements = { fd00::5 }\n\t}\n\
             \tchain o_op0n0 {\n";
        assert!(text.contains(expected_sets), "{text}");
        assert!(!text.contains("sg_aaaaaaaab2d4"), "{text}");
        let inn = format!(
            "\tchain i_op0n0 {{\n{IN_HEAD}\
             \t\tmeta protocol ip ip saddr @sg_0c1d2e3f4a5b_v4 meta l4proto tcp th dport 5432 accept\n\
             \t\tmeta protocol ip6 ip6 saddr @sg_0c1d2e3f4a5b_v6 meta l4proto tcp th dport 5432 accept\n\
             \t\tmeta protocol ip ip saddr @sg_0c1d2e3f4a5b_v4 meta l4proto icmp accept\n\
             \t\tdrop\n\t}}\n"
        );
        assert!(text.contains(&inn), "{text}");
        assert!(
            text.contains(
                "\t\tmeta protocol ip6 ip6 daddr @sg_0c1d2e3f4a5b_v6 meta l4proto ipv6-icmp drop\n\t}\n"
            ),
            "{text}"
        );
        assert!(!text.contains("gone"), "{text}");

        // 구성원이 없으면 빈 집합(원소 줄 없음) — 규칙 줄은 그대로
        let empty = vec![RemoteSet {
            name: "app".into(),
            id: app,
            addrs: BTreeSet::new(),
        }];
        let rules = vec![rule(
            r#"{"direction":"in","action":"accept","remote_group":"app"}"#,
        )];
        let text = ruleset("abc", &[nic("op0n0", "52:54:00:aa:bb:cc", rules)], &empty);
        assert!(
            text.contains(
                "\tset sg_0c1d2e3f4a5b_v4 {\n\t\ttype ipv4_addr\n\t\tflags interval\n\t}\n"
            ),
            "{text}"
        );
        assert!(!text.contains("elements = {  }"), "{text}");
        assert!(text.contains("\t\tmeta protocol ip6 ip6 saddr @sg_0c1d2e3f4a5b_v6 accept\n"));
    }

    /// 계획 89 §7.2: 기록만 규칙은 기록 줄(상한 + NFLOG, 꼬리표) 뒤 통과 줄, 모두 기록만인 NIC의 들어오기 기본 막기도 기록 뒤
    /// 통과. 집행 규칙은 그대로.
    #[test]
    fn audit_rules_log_and_pass() {
        let g: Uuid = "3f2a9c01-b2d4-4e5f-8a9b-0c1d2e3f4a5b".parse().unwrap();
        let tag = |i| LogTag {
            verdict: orbivisor_types::flow::Verdict::WouldDeny,
            rule: orbivisor_types::flow::RuleRef::group(g, i),
        };
        let mut n = nic(
            "op0n0",
            "52:54:00:aa:bb:cc",
            vec![
                rule(r#"{"direction":"in","action":"drop","protocol":"tcp","ports":"22"}"#),
                rule(r#"{"direction":"in","action":"accept","protocol":"tcp","ports":"80"}"#),
                rule(r#"{"direction":"out","action":"drop","remote":"10.0.0.0/8"}"#),
            ],
        );
        n.audit = BTreeMap::from([(0, tag(0)), (2, tag(2))]);
        n.audit_default_in = true;
        let text = ruleset("abc", &[n], &[]);
        let out = format!(
            "\tchain o_op0n0 {{\n{}\
             \t\tmeta protocol ip ip daddr 10.0.0.0/8 limit rate 200/second burst 100 packets log prefix \"ov1:w:0c1d2e3f4a5b.2 out\" group 4211 snaplen 128\n\
             \t\tmeta protocol ip ip daddr 10.0.0.0/8 return\n\t}}\n",
            out_head("52:54:00:aa:bb:cc")
        );
        assert!(text.contains(&out), "{text}");
        let inn = format!(
            "\tchain i_op0n0 {{\n{IN_HEAD}\
             \t\tmeta l4proto tcp th dport 22 limit rate 200/second burst 100 packets log prefix \"ov1:w:0c1d2e3f4a5b.0 in\" group 4211 snaplen 128\n\
             \t\tmeta l4proto tcp th dport 22 accept\n\
             \t\tmeta l4proto tcp th dport 80 accept\n\
             \t\tlimit rate 200/second burst 100 packets log prefix \"ov1:w:default-in in\" group 4211 snaplen 128\n\
             \t\taccept\n\t}}\n"
        );
        assert!(text.contains(&inn), "{text}");
        assert!(!text.contains("drop\n\t}\n\tmap"), "{text}");
    }

    /// 원격 그룹·기록만을 쓰지 않는 NIC는 집합을 넘겨도 글이 바이트까지 같다(계획 89 완료 기준).
    #[test]
    fn groups_without_new_fields_keep_their_bytes() {
        let sets = vec![RemoteSet {
            name: "app".into(),
            id: Uuid::nil(),
            addrs: BTreeSet::from(["10.0.0.1".parse().unwrap()]),
        }];
        let nics = [nic(
            "op0n0",
            "52:54:00:aa:bb:cc",
            vec![
                rule(
                    r#"{"direction":"in","action":"accept","protocol":"tcp","ports":"22","remote":"10.0.0.0/8"}"#,
                ),
                rule(r#"{"direction":"out","action":"drop"}"#),
            ],
        )];
        let text = ruleset("abc", &nics, &sets);
        assert_eq!(text, ruleset("abc", &nics, &[]));
        assert!(!text.contains("set ") && !text.contains("log "), "{text}");
    }

    fn g() -> Uuid {
        "3f2a9c01-b2d4-4e5f-8a9b-0c1d2e3f4a5b".parse().unwrap()
    }

    /// 계획 89-3: 그룹 있는 관측 NIC는 판정 줄마다 앞에 같은 맞춤의 기록 줄(카운터 + 상한 + NFLOG, 꼬리표 뒤 방향), 기본 막기·
    /// 보내기도 기록. 카운터는 테이블 맨 앞에 NIC마다 하나. 관측 아닌 NIC는 그대로.
    #[test]
    fn observed_nics_log_every_verdict_line() {
        let rules = vec![
            rule(r#"{"direction":"in","action":"accept","protocol":"tcp","ports":"22"}"#),
            rule(r#"{"direction":"in","action":"drop","protocol":"udp"}"#),
            rule(r#"{"direction":"out","action":"drop","protocol":"tcp","ports":"25"}"#),
        ];
        let tags = (0..rules.len())
            .map(|i| LogTag {
                verdict: if i == 0 {
                    Verdict::Allow
                } else {
                    Verdict::Deny
                },
                rule: RuleRef::group(g(), i),
            })
            .collect();
        let plain = nic("op1n0", "52:54:00:aa:bb:cd", rules.clone());
        let mut watched = nic("op0n0", "52:54:00:aa:bb:cc", rules);
        watched.observe = Some(Observe {
            log: LogPolicy::default(),
            tags,
            only: false,
        });
        let limits = LogLimits {
            group: 7,
            rate: 50,
            burst: 10,
        };
        let text = ruleset_with("abc", &[watched.clone(), plain.clone()], &[], &limits);
        let log = |tag: &str| {
            format!(
                "ct state new counter name \"fl_op0n0\" limit rate 50/second burst 10 packets log prefix \"{tag}\" group 7 snaplen 128"
            )
        };
        let expected = format!(
            "{HEAD}table bridge opl_abc {{\n\
             \tcounter fl_op0n0 {{\n\t}}\n\
             \tchain o_op0n0 {{\n{out}\
             \t\tmeta l4proto tcp th dport 25 {d2}\n\
             \t\tmeta l4proto tcp th dport 25 drop\n\
             \t\t{dout}\n\t}}\n\
             \tchain i_op0n0 {{\n{IN_HEAD}\
             \t\tmeta l4proto tcp th dport 22 {a0}\n\
             \t\tmeta l4proto tcp th dport 22 accept\n\
             \t\tmeta l4proto udp {d1}\n\
             \t\tmeta l4proto udp drop\n\
             \t\t{din}\n\
             \t\tdrop\n\t}}\n",
            out = out_head("52:54:00:aa:bb:cc"),
            d2 = log("ov1:d:0c1d2e3f4a5b.2 out"),
            dout = log("ov1:a:default-out out"),
            a0 = log("ov1:a:0c1d2e3f4a5b.0 in"),
            d1 = log("ov1:d:0c1d2e3f4a5b.1 in"),
            din = log("ov1:d:default-in in"),
        );
        assert!(text.starts_with(&expected), "{text}");
        // 관측 아닌 NIC는 관측 NIC와 함께여도 바이트 그대로
        let alone = ruleset("abc", &[plain], &[]);
        let chains = |t: &str| {
            t[t.find("\tchain o_op1n0").unwrap()..t.find("\tmap out_nics").unwrap()].to_string()
        };
        assert_eq!(chains(&text), chains(&alone));

        // 막힌 것만 기록하는 관측(적용 뒤 지켜보기): 허용 줄·기본 보내기는 기록하지 않는다.
        watched.observe.as_mut().unwrap().log = LogPolicy {
            allowed: false,
            denied: true,
        };
        let text = ruleset("abc", &[watched], &[]);
        assert!(!text.contains("ov1:a:"), "{text}");
        assert!(
            text.contains("log prefix \"ov1:d:0c1d2e3f4a5b.1 in\" group 4211"),
            "{text}"
        );
        assert!(
            text.contains("log prefix \"ov1:d:default-in in\" group 4211"),
            "{text}"
        );
    }

    /// 그룹 없는 관측 NIC: 거르지 않고(MAC 검사·기본 막기 없음) 새 연결만 기록하고 통과. 허용을 기록하지 않는 관측이면
    /// 기록 줄도 없다.
    #[test]
    fn observe_only_nics_log_new_connections_and_pass() {
        let mut n = nic("op0n0", "52:54:00:aa:bb:cc", vec![]);
        n.observe = Some(Observe {
            log: LogPolicy::default(),
            tags: vec![],
            only: true,
        });
        let text = ruleset("abc", &[n.clone()], &[]);
        let expected = format!(
            "{HEAD}table bridge opl_abc {{\n\
             \tcounter fl_op0n0 {{\n\t}}\n\
             \tchain o_op0n0 {{\n\
             \t\tct state new counter name \"fl_op0n0\" limit rate 200/second burst 100 packets log prefix \"ov1:o:observe out\" group 4211 snaplen 128\n\
             \t\treturn\n\t}}\n\
             \tchain i_op0n0 {{\n\
             \t\tct state new counter name \"fl_op0n0\" limit rate 200/second burst 100 packets log prefix \"ov1:o:observe in\" group 4211 snaplen 128\n\
             \t\taccept\n\t}}\n\
             \tmap out_nics {{\n"
        );
        assert!(text.starts_with(&expected), "{text}");
        assert!(!text.contains("drop"), "{text}");
    }

    /// 관측 NIC의 기록만 규칙은 기록 줄 하나(카운터가 붙음)뿐 — 같은 판정을 두 번 기록하지 않는다.
    #[test]
    fn observed_audit_rules_log_once() {
        let mut n = nic(
            "op0n0",
            "52:54:00:aa:bb:cc",
            vec![rule(
                r#"{"direction":"in","action":"drop","protocol":"tcp","ports":"22"}"#,
            )],
        );
        let tag = LogTag {
            verdict: Verdict::WouldDeny,
            rule: RuleRef::group(g(), 0),
        };
        n.audit = BTreeMap::from([(0, tag.clone())]);
        n.audit_default_in = true;
        n.observe = Some(Observe {
            log: LogPolicy {
                allowed: false,
                denied: true,
            },
            tags: vec![tag],
            only: false,
        });
        let text = ruleset("abc", &[n], &[]);
        let inn = format!(
            "\tchain i_op0n0 {{\n{IN_HEAD}\
             \t\tmeta l4proto tcp th dport 22 ct state new counter name \"fl_op0n0\" limit rate 200/second burst 100 packets log prefix \"ov1:w:0c1d2e3f4a5b.0 in\" group 4211 snaplen 128\n\
             \t\tmeta l4proto tcp th dport 22 accept\n\
             \t\tct state new counter name \"fl_op0n0\" limit rate 200/second burst 100 packets log prefix \"ov1:w:default-in in\" group 4211 snaplen 128\n\
             \t\taccept\n\t}}\n"
        );
        assert!(text.contains(&inn), "{text}");
        assert_eq!(text.matches("log prefix").count(), 2, "{text}");
    }

    fn port(ips: &[&str], dhcp_guard: bool, only: bool) -> Option<PortSecurity> {
        Some(PortSecurity {
            ips: ips.iter().map(|a| a.parse().unwrap()).collect(),
            prefixes: Vec::new(),
            dhcp_guard,
            only,
        })
    }

    /// 계획 139-2: 허용 주소 대역은 세 집합에 주소 다음으로 든다. 다른 원소에 덮이는 원소는 빠진다(nft의 익명 집합은 겹침을
    /// 거절할 수 있다). MAC 검사는 그대로다.
    #[test]
    fn allowed_prefixes_join_the_source_sets() {
        let mut n = nic("op0n0", "52:54:00:aa:bb:cc", vec![]);
        let mut p = port(&["10.0.0.5", "2001:db8::5"], false, true).unwrap();
        p.prefixes = vec![
            "192.168.0.0/16".parse().unwrap(),
            "10.10.0.0/16".parse().unwrap(),
            "fd00::/8".parse().unwrap(),
        ];
        n.port = Some(p.clone());
        let text = ruleset("abc", std::slice::from_ref(&n), &[]);
        assert!(
            text.contains(
                "\t\tether saddr != 52:54:00:aa:bb:cc drop\n\
                 \t\tmeta protocol ip ip saddr != { 10.0.0.5, 10.10.0.0/16, 192.168.0.0/16, 0.0.0.0 } drop\n\
                 \t\tmeta protocol arp arp saddr ip != { 10.0.0.5, 10.10.0.0/16, 192.168.0.0/16, 0.0.0.0 } drop\n\
                 \t\tmeta protocol ip6 ip6 saddr != { 2001:db8::5, fd00::/8, fe80::/10, :: } drop\n"
            ),
            "{text}"
        );
        // 모든 주소(라우터 VNF): 덮인 주소·0.0.0.0·링크 로컬은 빠진다.
        p.prefixes = vec!["0.0.0.0/0".parse().unwrap(), "::/0".parse().unwrap()];
        n.port = Some(p.clone());
        let text = ruleset("abc", std::slice::from_ref(&n), &[]);
        assert!(
            text.contains(
                "\t\tether saddr != 52:54:00:aa:bb:cc drop\n\
                 \t\tmeta protocol ip ip saddr != { 0.0.0.0/0 } drop\n\
                 \t\tmeta protocol arp arp saddr ip != { 0.0.0.0/0 } drop\n\
                 \t\tmeta protocol ip6 ip6 saddr != { ::/0 } drop\n"
            ),
            "{text}"
        );
        // 주소를 덮는 대역과 주소 하나짜리 대역
        p.prefixes = vec![
            "10.0.0.0/24".parse().unwrap(),
            "10.0.1.7/32".parse().unwrap(),
        ];
        n.port = Some(p);
        let text = ruleset("abc", &[n], &[]);
        assert!(
            text.contains("ip saddr != { 10.0.0.0/24, 10.0.1.7, 0.0.0.0 } drop"),
            "{text}"
        );
    }

    /// 계획 107 §6: 그룹 있는 NIC의 포트 보안 — MAC 검사 다음, ARP `return` 앞에 IPv4·ARP·IPv6 보낸 주소 검사와 DHCP 가드.
    /// 들어오기 체인은 그대로다.
    #[test]
    fn port_security_heads_the_out_chain_of_a_grouped_nic() {
        let mut n = nic("op0n0", "52:54:00:aa:bb:cc", vec![]);
        n.port = port(&["10.0.0.6", "2001:db8::5", "10.0.0.5"], true, false);
        let text = ruleset("abc", &[n], &[]);
        let expected = format!(
            "{HEAD}table bridge opl_abc {{\n\
             \tchain o_op0n0 {{\n\
             \t\tether saddr != 52:54:00:aa:bb:cc drop\n\
             \t\tmeta protocol ip ip saddr != {{ 10.0.0.5, 10.0.0.6, 0.0.0.0 }} drop\n\
             \t\tmeta protocol arp arp saddr ip != {{ 10.0.0.5, 10.0.0.6, 0.0.0.0 }} drop\n\
             \t\tmeta protocol ip6 ip6 saddr != {{ 2001:db8::5, fe80::/10, :: }} drop\n\
             \t\tudp dport 67 drop\n\
             \t\tmeta protocol arp return\n\
             \t\tct state established,related return\n\
             \t\tct state invalid drop\n\
             \t}}\n\
             \tchain i_op0n0 {{\n{IN_HEAD}\t\tdrop\n\t}}\n"
        );
        assert!(text.starts_with(&expected), "{text}");
    }

    /// IPv4만·가드 없음(고정 주소 서브넷): IPv6은 링크 로컬·`::`만, 가드 줄 없음
    #[test]
    fn port_security_without_ipv6_addresses_or_guard() {
        let mut n = nic("op0n0", "52:54:00:aa:bb:cc", vec![]);
        n.port = port(&["192.168.10.20"], false, false);
        let text = ruleset("abc", &[n], &[]);
        assert!(
            text.contains(
                "\t\tether saddr != 52:54:00:aa:bb:cc drop\n\
                 \t\tmeta protocol ip ip saddr != { 192.168.10.20, 0.0.0.0 } drop\n\
                 \t\tmeta protocol arp arp saddr ip != { 192.168.10.20, 0.0.0.0 } drop\n\
                 \t\tmeta protocol ip6 ip6 saddr != { fe80::/10, :: } drop\n\
                 \t\tmeta protocol arp return\n"
            ),
            "{text}"
        );
        assert!(!text.contains("dport 67"), "{text}");
    }

    /// 그룹 없는 주소 NIC: 검사만 하고 받아들인다(규칙·기본 막기 없음). 관측만 NIC와 함께면 검사 뒤 기록한다. 그룹·주소가
    /// 없는 NIC의 글은 그대로다.
    #[test]
    fn port_only_nics_check_and_pass() {
        let mut n = nic("op0n0", "52:54:00:aa:bb:cc", vec![]);
        n.port = port(&["10.0.0.5"], true, true);
        let text = ruleset("abc", std::slice::from_ref(&n), &[]);
        let checks = "\t\tether saddr != 52:54:00:aa:bb:cc drop\n\
             \t\tmeta protocol ip ip saddr != { 10.0.0.5, 0.0.0.0 } drop\n\
             \t\tmeta protocol arp arp saddr ip != { 10.0.0.5, 0.0.0.0 } drop\n\
             \t\tmeta protocol ip6 ip6 saddr != { fe80::/10, :: } drop\n\
             \t\tudp dport 67 drop\n";
        let expected = format!(
            "{HEAD}table bridge opl_abc {{\n\
             \tchain o_op0n0 {{\n{checks}\t\treturn\n\t}}\n\
             \tchain i_op0n0 {{\n\t\taccept\n\t}}\n\
             \tmap out_nics {{\n\
             \t\ttype ifname : verdict\n\
             \t\telements = {{ \"op0n0\" : jump o_op0n0 }}\n\
             \t}}\n\
             \tmap in_nics {{\n\
             \t\ttype ifname : verdict\n\
             \t\telements = {{ \"op0n0\" : jump i_op0n0 }}\n\
             \t}}\n\
             {HOOKS}}}\n"
        );
        assert_eq!(text, expected);
        n.observe = Some(Observe {
            log: LogPolicy::default(),
            tags: Vec::new(),
            only: true,
        });
        let text = ruleset("abc", &[n], &[]);
        let log = |dir: &str| {
            format!(
                "\t\tct state new counter name \"fl_op0n0\" limit rate 200/second burst 100 packets log prefix \"ov1:o:observe {dir}\" group 4211 snaplen 128\n"
            )
        };
        let expected = format!(
            "{HEAD}table bridge opl_abc {{\n\
             \tcounter fl_op0n0 {{\n\t}}\n\
             \tchain o_op0n0 {{\n{checks}{}\t\treturn\n\t}}\n\
             \tchain i_op0n0 {{\n{}\t\taccept\n\t}}\n",
            log("out"),
            log("in"),
        );
        assert!(text.starts_with(&expected), "{text}");
    }
}
