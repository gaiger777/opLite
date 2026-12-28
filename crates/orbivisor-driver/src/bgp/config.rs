//! 라우터 BGP(계획 184)와 EVPN(계획 185)의 bgpd 설정 글과, 도는 bgpd를 세션을 끊지 않고 새 글로 옮기는 명령. 모두 순수 함수다.

use std::collections::BTreeSet;
use std::fmt::Write;
use std::net::{IpAddr, Ipv4Addr};

use orbivisor_types::evpn::EvpnFabric;
use orbivisor_types::router::bgp::{BgpNeighbor, MAX_PREFIXES, RouterBgp, vrf_name};
use orbivisor_types::security_group::Cidr;
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// 이 노드가 게이트웨이인 라우터 하나
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Speaker {
    pub router: Uuid,
    /// 라우터의 외부 주소와 접두사 길이
    pub addresses: Vec<(IpAddr, u8)>,
    pub bgp: RouterBgp,
    /// 알릴 접두사
    pub advertise: Vec<Cidr>,
    /// 이웃에게서 받지 않을 곳(안쪽·외부 서브넷과 유동 IP)
    pub own: Vec<Cidr>,
}

/// 이 노드의 EVPN
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evpn {
    /// 노드의 underlay(VTEP) 주소
    pub local: Ipv4Addr,
    pub fabric: EvpnFabric,
    /// evpn 영역 네트워크의 VNI(정렬)
    pub vnis: Vec<u32>,
    /// 클러스터의 나머지 VNI(정렬). 이것이 표적에 든 경로는 받지 않는다.
    pub others: Vec<u32>,
}

/// 세션이 끊긴 뒤 이웃이 이 노드의 경로를 지키는 시간(초). bgpd 재시작(1초쯤)보다 길고 HA 전환보다 짧다: 노드가 죽어 VM이 옮겨 간
/// 뒤에도 leaf가 죽은 노드로 보내지 않는다.
const EVPN_RESTART_TIME: u32 = 15;
/// EVPN 이웃 하나에서 받는 경로 수 상한. 넘으면 세션을 내린다.
const MAX_EVPN_PREFIXES: u32 = 10_000;

/// bgpd 설정 글. 접두사 목록의 이름에 내용의 해시가 들어 있어, 바뀐 목록은 새 이름으로 만들고 한 번에 바꿔 건다.
pub fn config(speakers: &[Speaker], evpn: Option<&Evpn>) -> String {
    let mut lists = String::new();
    let mut routers = String::new();
    if let Some(e) = evpn {
        fabric(e, &mut lists, &mut routers);
    }
    for s in speakers {
        speaker(s, &mut lists, &mut routers);
    }
    lists + &routers
}

/// EVPN 인스턴스. 들어오고 나가는 경로를 VTEP과 VNI로 거른다. VNI는 경로 표적으로 본다: `match evpn vni`는 type-3 경로를 거르지
/// 않아 evpn 영역이 아닌 네트워크까지 물리망과 이어진다. bgpd는 경로를 표적마다 맞는 VNI에 모두 넣으므로, 다른 VNI의 표적이 하나라도
/// 있으면 거절한다. 다음 홉은 주소 하나씩만 견줄 수 있다(접두사 목록은 모두 거절한다). 받는 필터의 이름에는 VTEP의 해시가 들어 있어,
/// 다 만든 필터로 한 번에 바꿔 건다.
fn fabric(e: &Evpn, lists: &mut String, out: &mut String) {
    for (list, vnis) in [("opl-vni", &e.vnis), ("opl-other", &e.others)] {
        for vni in vnis {
            let _ = writeln!(
                lists,
                "bgp extcommunity-list expanded {list} seq {vni} permit RT:[0-9]+:{vni}( |$)"
            );
        }
    }
    lists.push_str("bgp as-path access-list opl-own seq 1 permit ^$\n");
    let vteps: Vec<String> = e.fabric.vteps.iter().map(|v| v.to_string()).collect();
    let import = format!("opl-in-{}", short_hash(&vteps.join("\n")));
    let _ = write!(
        out,
        "route-map {import} deny 1\n match extcommunity opl-other\nexit\n"
    );
    for (i, vtep) in vteps.iter().enumerate() {
        let _ = write!(
            out,
            "route-map {import} permit {}\n match ip next-hop address {vtep}\n \
             match extcommunity opl-vni\nexit\n",
            i + 2
        );
    }
    let _ = write!(
        out,
        "route-map opl-out permit 1\n match as-path opl-own\n match extcommunity opl-vni\nexit\n\
         router bgp {}\n bgp router-id {}\n bgp graceful-restart\n \
         bgp graceful-restart restart-time {EVPN_RESTART_TIME}\n \
         bgp graceful-restart preserve-fw-state\n no bgp ebgp-requires-policy\n \
         no bgp default ipv4-unicast\n",
        e.fabric.asn, e.local
    );
    for n in &e.fabric.neighbors {
        neighbor(n, out);
        let a = n.address;
        let _ = writeln!(out, " neighbor {a} update-source {}", e.local);
        if n.asn != e.fabric.asn {
            let _ = writeln!(out, " neighbor {a} ebgp-multihop 8");
        }
    }
    out.push_str(" address-family l2vpn evpn\n");
    for n in &e.fabric.neighbors {
        let a = n.address;
        let _ = write!(
            out,
            "  neighbor {a} activate\n  neighbor {a} route-map {import} in\n  \
             neighbor {a} route-map opl-out out\n  \
             neighbor {a} maximum-prefix {MAX_EVPN_PREFIXES} restart 10\n"
        );
    }
    out.push_str("  advertise-all-vni\n exit-address-family\nexit\n");
}

fn short_hash(text: &str) -> String {
    hex::encode(&Sha256::digest(text)[..6])
}

/// 이웃의 AS·시간·비밀번호
fn neighbor(n: &BgpNeighbor, out: &mut String) {
    let a = n.address.to_canonical();
    let _ = write!(
        out,
        " neighbor {a} remote-as {}\n neighbor {a} timers 3 9\n neighbor {a} timers connect 5\n",
        n.asn
    );
    if let Some(p) = &n.password {
        let _ = writeln!(out, " neighbor {a} password {}", p.expose());
    }
}

fn speaker(s: &Speaker, lists: &mut String, out: &mut String) {
    let vrf = vrf_name(s.router);
    let v4 = |ip: &IpAddr| ip.is_ipv4();
    let first = s.addresses.iter().find_map(|(ip, _)| match ip {
        IpAddr::V4(ip) => Some(*ip),
        IpAddr::V6(_) => None,
    });
    // IPv4 주소가 없는 라우터의 식별자. 0이 아니기만 하면 된다.
    let id = first.unwrap_or_else(|| Ipv4Addr::from(s.router.as_u128() as u32 | 1));
    let _ = write!(
        out,
        "router bgp {} vrf {vrf}\n bgp router-id {id}\n bgp graceful-restart\n \
         bgp graceful-restart preserve-fw-state\n no bgp ebgp-requires-policy\n \
         no bgp default ipv4-unicast\n no bgp network import-check\n",
        s.bgp.asn
    );
    for n in &s.bgp.neighbors {
        let a = n.address.to_canonical();
        neighbor(n, out);
        if n.bfd() {
            let _ = write!(
                out,
                " neighbor {a} bfd\n neighbor {a} bfd check-control-plane-failure\n"
            );
        }
    }
    for (family, ip, max) in [("ipv4", "ip", 32), ("ipv6", "ipv6", 128)] {
        let ours = |a: &IpAddr| v4(&a.to_canonical()) == (max == 32);
        let neighbors: Vec<IpAddr> = (s.bgp.neighbors.iter())
            .map(|n| n.address.to_canonical())
            .filter(ours)
            .collect();
        if neighbors.is_empty() {
            continue;
        }
        let nets = || s.advertise.iter().filter(|c| ours(&c.addr));
        let mut export: Vec<String> = nets().map(|c| format!("permit {c}")).collect();
        export.push("deny any".into());
        let inside = |c: &Cidr| match c.prefix {
            p if p == max => format!("{c}"),
            _ => format!("{c} le {max}"),
        };
        let mut import: Vec<String> = (s.own.iter().filter(|c| ours(&c.addr)))
            .map(|c| format!("deny {}", inside(c)))
            .collect();
        import.extend(
            (s.bgp.accept.iter().filter(|c| ours(&c.addr))).map(|c| match c.prefix {
                0 => format!("permit {c}"),
                _ => format!("permit {}", inside(c)),
            }),
        );
        import.push("deny any".into());
        let mut list = |rules: Vec<String>| {
            let name = format!("{vrf}-{}", short_hash(&rules.join("\n")));
            for (i, rule) in rules.iter().enumerate() {
                let _ = writeln!(lists, "{ip} prefix-list {name} seq {} {rule}", i + 1);
            }
            name
        };
        let (import, export) = (list(import), list(export));
        let _ = writeln!(out, " address-family {family} unicast");
        for c in nets() {
            let _ = writeln!(out, "  network {c}");
        }
        for a in neighbors {
            let _ = write!(
                out,
                "  neighbor {a} activate\n  neighbor {a} prefix-list {import} in\n  \
                 neighbor {a} prefix-list {export} out\n  \
                 neighbor {a} maximum-prefix {MAX_PREFIXES} restart 10\n"
            );
        }
        out.push_str(" exit-address-family\n");
    }
    out.push_str("exit\n");
}

/// 설정 한 줄과 그 줄이 든 자리(`router bgp …`이나 `route-map …`, `address-family …`)
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Line<'a> {
    router: Option<&'a str>,
    family: Option<&'a str>,
    text: &'a str,
}

fn lines(config: &str) -> Vec<Line<'_>> {
    let (mut router, mut family) = (None, None);
    let mut out = Vec::new();
    for text in config.lines().map(str::trim) {
        match text {
            "exit" => router = None,
            "exit-address-family" => family = None,
            t if t.starts_with("router bgp ") || t.starts_with("route-map ") => router = Some(t),
            t if t.starts_with("address-family ") => family = Some(t),
            text => out.push(Line {
                router,
                family,
                text,
            }),
        }
    }
    out
}

/// 새 줄이 덮어쓰는 것: 값을 뺀 줄
fn slot(text: &str) -> String {
    let words: Vec<&str> = text.split(' ').collect();
    match words[..] {
        ["neighbor", a, kind @ ("prefix-list" | "route-map"), _, way] => {
            format!("neighbor {a} {kind} {way}")
        }
        ["neighbor", a, what @ ("remote-as" | "password"), ..] => format!("neighbor {a} {what}"),
        ["bgp", "router-id", _] => "bgp router-id".into(),
        ["neighbor", a, "update-source", _] => format!("neighbor {a} update-source"),
        _ => text.into(),
    }
}

/// `old`로 도는 bgpd를 `new`로 옮기는 vtysh 명령. 더하기를 먼저 하고 빼기를 나중에 해 그대로인 경로를 거두지 않는다.
pub fn changes(old: &str, new: &str) -> String {
    let (was, want) = (lines(old), lines(new));
    let routers = |l: &[Line<'_>]| -> BTreeSet<String> {
        l.iter()
            .filter_map(|l| l.router)
            .map(String::from)
            .collect()
    };
    let gone: BTreeSet<String> = (routers(&was).difference(&routers(&want)).cloned()).collect();
    let mut out = String::new();
    // AS 번호가 바뀌면 같은 VRF의 옛것을 먼저 없애야 한다. 필터는 이웃이 새것으로 옮긴 뒤에 없앤다: 없는 필터를 건 이웃의 경로는 모두
    // 거절된다.
    let (first, filters): (Vec<_>, Vec<_>) = gone.iter().partition(|r| r.starts_with("router "));
    for r in first {
        let _ = writeln!(out, "no {r}");
    }
    let is_list = |l: &Line<'_>| l.router.is_none();
    let had: BTreeSet<&Line<'_>> = was.iter().collect();
    for l in want.iter().filter(|l| !had.contains(l)) {
        put(&mut out, l, l.text);
    }
    let kept: BTreeSet<_> = want
        .iter()
        .map(|l| (l.router, l.family, slot(l.text)))
        .collect();
    let left = |l: &&Line<'_>| {
        l.router.is_none_or(|r| !gone.contains(r))
            && !kept.contains(&(l.router, l.family, slot(l.text)))
    };
    // 이웃을 없애면 그 이웃의 줄이 모두 없어진다.
    let lost: BTreeSet<(Option<&str>, &str)> = (was.iter().filter(left))
        .filter_map(|l| {
            let (a, rest) = l.text.strip_prefix("neighbor ")?.split_once(' ')?;
            rest.starts_with("remote-as ").then_some((l.router, a))
        })
        .collect();
    for (router, a) in &lost {
        let l = Line {
            router: *router,
            family: None,
            text: "",
        };
        put(&mut out, &l, &format!("no neighbor {a}"));
    }
    // 걸려 있는 필터와 목록을 지우지 않게, 이웃의 줄 다음에 필터를, 맨 뒤에 목록을 뺀다.
    let (lists, others): (Vec<_>, Vec<_>) = was.iter().filter(left).partition(|l| is_list(l));
    for l in others {
        let words: Vec<&str> = l.text.split(' ').collect();
        match words[..] {
            ["neighbor", a, ..] if lost.contains(&(l.router, a)) => {}
            // `no … bfd`가 함께 없앤다. 뒤이어 이것까지 빼면 bgpd가 BFD를 되살린다.
            ["neighbor", _, "bfd", "check-control-plane-failure"] => {}
            ["neighbor", a, "password", ..] => {
                put(&mut out, l, &format!("no neighbor {a} password"))
            }
            _ => put(&mut out, l, &format!("no {}", l.text)),
        }
    }
    for f in filters {
        let _ = writeln!(out, "no {f}");
    }
    let mut dropped = BTreeSet::new();
    for l in lists {
        let words: Vec<&str> = l.text.split(' ').collect();
        match words[..] {
            [ip, "prefix-list", name, ..] => {
                if dropped.insert((ip, name)) {
                    put(&mut out, l, &format!("no {ip} prefix-list {name}"));
                }
            }
            _ => put(&mut out, l, &format!("no {}", l.text)),
        }
    }
    out
}

/// 줄의 자리로 들어가 명령 하나를 하고 나온다.
fn put(out: &mut String, at: &Line<'_>, command: &str) {
    for c in [at.router, at.family, Some(command)].into_iter().flatten() {
        let _ = writeln!(out, "{c}");
    }
    if at.family.is_some() {
        out.push_str("exit-address-family\n");
    }
    if at.router.is_some() {
        out.push_str("exit\n");
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn cidrs(l: &[&str]) -> Vec<Cidr> {
        l.iter().map(|c| c.parse().unwrap()).collect()
    }

    fn one() -> Speaker {
        Speaker {
            router: Uuid::from_u128(0xabc),
            addresses: vec![
                ("172.24.4.10".parse().unwrap(), 24),
                ("fd24::10".parse().unwrap(), 64),
            ],
            bgp: serde_json::from_value(json!({
                "asn": 65010,
                "neighbors": [
                    {"address": "172.24.4.1", "asn": 65000, "password": "s3cret"},
                    {"address": "fd24::1", "asn": 65000, "bfd": false}
                ],
                "accept": ["0.0.0.0/0", "203.0.113.0/24"]
            }))
            .unwrap(),
            advertise: cidrs(&["172.24.4.100/32", "10.10.0.0/24"]),
            own: cidrs(&["10.10.0.0/24", "198.51.100.7/32"]),
        }
    }

    /// 목록 이름의 해시를 뺀 글
    fn plain(text: &str) -> String {
        let mut out = String::new();
        for line in text.lines() {
            let words: Vec<String> = line
                .split(' ')
                .map(|w| match w.strip_prefix("oplr00000000abc-") {
                    Some(_) => "LIST".into(),
                    None => w.into(),
                })
                .collect();
            out += &(words.join(" ") + "\n");
        }
        out
    }

    #[test]
    fn the_config_filters_both_ways() {
        assert_eq!(
            plain(&config(&[one()], None)),
            "\
ip prefix-list LIST seq 1 deny 10.10.0.0/24 le 32
ip prefix-list LIST seq 2 deny 198.51.100.7/32
ip prefix-list LIST seq 3 permit 0.0.0.0/0
ip prefix-list LIST seq 4 permit 203.0.113.0/24 le 32
ip prefix-list LIST seq 5 deny any
ip prefix-list LIST seq 1 permit 172.24.4.100/32
ip prefix-list LIST seq 2 permit 10.10.0.0/24
ip prefix-list LIST seq 3 deny any
ipv6 prefix-list LIST seq 1 deny any
ipv6 prefix-list LIST seq 1 deny any
router bgp 65010 vrf oplr00000000abc
 bgp router-id 172.24.4.10
 bgp graceful-restart
 bgp graceful-restart preserve-fw-state
 no bgp ebgp-requires-policy
 no bgp default ipv4-unicast
 no bgp network import-check
 neighbor 172.24.4.1 remote-as 65000
 neighbor 172.24.4.1 timers 3 9
 neighbor 172.24.4.1 timers connect 5
 neighbor 172.24.4.1 password s3cret
 neighbor 172.24.4.1 bfd
 neighbor 172.24.4.1 bfd check-control-plane-failure
 neighbor fd24::1 remote-as 65000
 neighbor fd24::1 timers 3 9
 neighbor fd24::1 timers connect 5
 address-family ipv4 unicast
  network 172.24.4.100/32
  network 10.10.0.0/24
  neighbor 172.24.4.1 activate
  neighbor 172.24.4.1 prefix-list LIST in
  neighbor 172.24.4.1 prefix-list LIST out
  neighbor 172.24.4.1 maximum-prefix 1000 restart 10
 exit-address-family
 address-family ipv6 unicast
  neighbor fd24::1 activate
  neighbor fd24::1 prefix-list LIST in
  neighbor fd24::1 prefix-list LIST out
  neighbor fd24::1 maximum-prefix 1000 restart 10
 exit-address-family
exit
"
        );
    }

    #[test]
    fn a_new_prefix_is_added_before_the_old_filter_goes() {
        let old = config(&[one()], None);
        assert_eq!(changes(&old, &old), "");
        let mut s = one();
        s.advertise.push("172.24.4.101/32".parse().unwrap());
        let text = plain(&changes(&old, &config(&[s], None)));
        assert_eq!(
            text,
            "\
ip prefix-list LIST seq 1 permit 172.24.4.100/32
ip prefix-list LIST seq 2 permit 10.10.0.0/24
ip prefix-list LIST seq 3 permit 172.24.4.101/32
ip prefix-list LIST seq 4 deny any
router bgp 65010 vrf oplr00000000abc
address-family ipv4 unicast
network 172.24.4.101/32
exit-address-family
exit
router bgp 65010 vrf oplr00000000abc
address-family ipv4 unicast
neighbor 172.24.4.1 prefix-list LIST out
exit-address-family
exit
no ip prefix-list LIST
"
        );
    }

    #[test]
    fn neighbors_and_routers_go_with_one_command() {
        let old = config(&[one()], None);
        let mut s = one();
        s.bgp.neighbors[0].password = None;
        s.bgp.neighbors.pop();
        let text = changes(&old, &config(&[s], None));
        let undo: Vec<&str> = text.lines().filter(|l| l.starts_with("no ")).collect();
        assert_eq!(
            undo[..2],
            ["no neighbor fd24::1", "no neighbor 172.24.4.1 password"]
        );
        assert!(!text.contains("s3cret"), "{text}");
        // 남는 것은 IPv6 목록 하나(두 방향이 같은 내용)뿐이다.
        assert_eq!(undo.len(), 3, "{text}");

        // BFD는 한 줄로 끈다.
        let mut s = one();
        s.bgp.neighbors[0].bfd = Some(false);
        let text = changes(&old, &config(&[s], None));
        let undo: Vec<&str> = text.lines().filter(|l| l.starts_with("no ")).collect();
        assert_eq!(undo, ["no neighbor 172.24.4.1 bfd"]);

        let mut s = one();
        s.bgp.asn = 65011;
        let text = changes(&old, &config(&[s], None));
        assert!(text.starts_with("no router bgp 65010 vrf oplr00000000abc\nrouter bgp 65011 "));
        assert_eq!(
            changes(&old, "").lines().next(),
            Some("no router bgp 65010 vrf oplr00000000abc")
        );
    }
    fn evpn(vteps: &[&str], vnis: &[u32]) -> Evpn {
        Evpn {
            local: "10.0.0.1".parse().unwrap(),
            fabric: serde_json::from_value(json!({
                "asn": 65010,
                "neighbors": [{"address": "10.0.0.3", "asn": 65000, "password": "s3cret"}],
                "vteps": vteps,
            }))
            .unwrap(),
            vnis: vnis.to_vec(),
            others: (1..=3)
                .map(|n| n * 100)
                .filter(|v| !vnis.contains(v))
                .collect(),
        }
    }

    #[test]
    fn evpn_takes_and_tells_only_its_vnis() {
        let text = config(&[], Some(&evpn(&["10.0.0.3", "10.0.0.4"], &[100, 200])));
        assert_eq!(
            text,
            "\
bgp extcommunity-list expanded opl-vni seq 100 permit RT:[0-9]+:100( |$)
bgp extcommunity-list expanded opl-vni seq 200 permit RT:[0-9]+:200( |$)
bgp extcommunity-list expanded opl-other seq 300 permit RT:[0-9]+:300( |$)
bgp as-path access-list opl-own seq 1 permit ^$
route-map opl-in-d59cffed9bd1 deny 1
 match extcommunity opl-other
exit
route-map opl-in-d59cffed9bd1 permit 2
 match ip next-hop address 10.0.0.3
 match extcommunity opl-vni
exit
route-map opl-in-d59cffed9bd1 permit 3
 match ip next-hop address 10.0.0.4
 match extcommunity opl-vni
exit
route-map opl-out permit 1
 match as-path opl-own
 match extcommunity opl-vni
exit
router bgp 65010
 bgp router-id 10.0.0.1
 bgp graceful-restart
 bgp graceful-restart restart-time 15
 bgp graceful-restart preserve-fw-state
 no bgp ebgp-requires-policy
 no bgp default ipv4-unicast
 neighbor 10.0.0.3 remote-as 65000
 neighbor 10.0.0.3 timers 3 9
 neighbor 10.0.0.3 timers connect 5
 neighbor 10.0.0.3 password s3cret
 neighbor 10.0.0.3 update-source 10.0.0.1
 neighbor 10.0.0.3 ebgp-multihop 8
 address-family l2vpn evpn
  neighbor 10.0.0.3 activate
  neighbor 10.0.0.3 route-map opl-in-d59cffed9bd1 in
  neighbor 10.0.0.3 route-map opl-out out
  neighbor 10.0.0.3 maximum-prefix 10000 restart 10
  advertise-all-vni
 exit-address-family
exit
"
        );
    }

    #[test]
    fn evpn_changes_touch_only_what_changed() {
        let old = config(
            &[one()],
            Some(&evpn(&["10.0.0.3", "10.0.0.4"], &[100, 200])),
        );
        let new = config(&[one()], Some(&evpn(&["10.0.0.4"], &[100, 300])));
        assert_eq!(
            changes(&old, &new),
            "\
bgp extcommunity-list expanded opl-vni seq 300 permit RT:[0-9]+:300( |$)
bgp extcommunity-list expanded opl-other seq 200 permit RT:[0-9]+:200( |$)
route-map opl-in-180d338d162d deny 1
match extcommunity opl-other
exit
route-map opl-in-180d338d162d permit 2
match ip next-hop address 10.0.0.4
exit
route-map opl-in-180d338d162d permit 2
match extcommunity opl-vni
exit
router bgp 65010
address-family l2vpn evpn
neighbor 10.0.0.3 route-map opl-in-180d338d162d in
exit-address-family
exit
no route-map opl-in-d59cffed9bd1 deny 1
no route-map opl-in-d59cffed9bd1 permit 2
no route-map opl-in-d59cffed9bd1 permit 3
no bgp extcommunity-list expanded opl-vni seq 200 permit RT:[0-9]+:200( |$)
no bgp extcommunity-list expanded opl-other seq 300 permit RT:[0-9]+:300( |$)
"
        );
        // 라우터만 남으면 EVPN 인스턴스와 목록이 모두 없어진다.
        let off = changes(&old, &config(&[one()], None));
        assert!(off.contains("no router bgp 65010\n"), "{off}");
        assert!(!off.contains("no router bgp 65010 vrf"), "{off}");
        assert!(off.contains("no bgp as-path access-list opl-own"), "{off}");
    }
}
