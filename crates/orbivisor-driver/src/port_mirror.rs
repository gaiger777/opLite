//! 포트 미러링(계획 183)의 장치와 tc 필터. 읽은 것과 바라는 것의 차이를 명령으로 바꾸는 순수 함수다. 부르는 것은
//! [`crate::HostNet::sync_mirrors`]다.
//!
//! 장치에는 별칭 `opl:<태그>:<설정의 해시>`를 **마지막에** 단다. 별칭이 바라는 것과 같으면 장치가 온전히 만들어졌고 설정도
//! 같다는 뜻이다. 다르면 지우고 다시 만든다. 센서 tap의 번호(ifindex)도 해시에 넣어, 센서 VM을 다시 켜 tap이 바뀐 때도 안다.

use std::collections::{BTreeMap, BTreeSet};

use orbivisor_types::network::VXLAN_PORT;
use orbivisor_types::port_mirror::{
    MAX_MIRRORS_PER_NIC, MIRROR_TC_PREF, MirrorDevice, MirrorProtocol, TapMirror, is_mirror_device,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::error::DriverError;

/// 미러 장치의 MTU. 점보 프레임(9000)까지 통째로 담는다. 물리망보다 크면 바깥 패킷이 조각난다.
const MIRROR_MTU: &str = "9216";
/// 한도(`tbf`)의 버스트 하한(바이트). 커널이 한 번에 넘기는 큰 덩어리(64 KiB)보다 커야 한다.
const MIN_BURST: u64 = 256 * 1024;

/// 맞춘 결과: 두지 못한 장치와 까닭, 필터를 걸지 못한 tap과 까닭
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MirrorSync {
    pub devices: BTreeMap<String, String>,
    pub taps: BTreeMap<String, String>,
}

/// 명령 하나(프로그램과 인자)
pub(crate) type Cmd = (&'static str, Vec<String>);

/// `ip -j link show`에서 읽은 장치
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Link {
    pub ifindex: u32,
    pub ifname: String,
    #[serde(default)]
    pub ifalias: Option<String>,
}

pub(crate) fn parse_links(json: &str) -> Result<Vec<Link>, DriverError> {
    serde_json::from_str(json).map_err(|e| bad_json("ip", &e))
}

fn bad_json(tool: &'static str, e: &serde_json::Error) -> DriverError {
    DriverError::ToolFailed {
        tool,
        stderr: format!("unexpected JSON output: {e}"),
    }
}

/// 장치를 맞추는 명령
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct DevicePlan {
    /// 지울 장치
    pub remove: Vec<String>,
    /// 만들 장치와 그 명령(차례대로)
    pub create: Vec<(String, Vec<Cmd>)>,
    /// 센서 tap이 아직 없어 만들지 못한 장치
    pub waiting: Vec<String>,
}

fn cmd(program: &'static str, line: &str) -> Cmd {
    (program, line.split_whitespace().map(String::from).collect())
}

fn alias(tag: &str, dev: &MirrorDevice, tap: Option<u32>) -> String {
    let hash = Sha256::digest(format!("{dev:?} {tap:?}"));
    let hex: String = hash[..6].iter().map(|b| format!("{b:02x}")).collect();
    format!("opl:{tag}:{hex}")
}

/// 내 장치(별칭이 `opl:<태그>`로 시작)를 바라는 것에 맞춘다. 이름이 같아도 별칭이 없거나 다른 것은 만들다 멈춘 것이거나 설정이
/// 바뀐 것이라 다시 만든다. 다른 클러스터의 장치는 건드리지 않는다.
pub(crate) fn device_plan(tag: &str, desired: &[MirrorDevice], links: &[Link]) -> DevicePlan {
    let mut plan = DevicePlan::default();
    let find = |name: &str| links.iter().find(|l| l.ifname == name);
    let mut keep = BTreeSet::new();
    for dev in desired {
        let tap = match dev {
            MirrorDevice::VxlanIn { tap, .. } | MirrorDevice::Pair { tap, .. } => match find(tap) {
                Some(l) => Some(l.ifindex),
                None => {
                    plan.waiting.push(dev.name().to_owned());
                    continue;
                }
            },
            MirrorDevice::VxlanOut { .. } | MirrorDevice::Collector { .. } => None,
        };
        let alias = alias(tag, dev, tap);
        let same = find(dev.name()).is_some_and(|l| l.ifalias.as_deref() == Some(&alias));
        if let MirrorDevice::Pair { peer, .. } = dev {
            keep.insert(peer.as_str());
        }
        if same {
            keep.insert(dev.name());
        } else {
            plan.create
                .push((dev.name().to_owned(), create(dev, &alias)));
        }
    }
    let mine = format!("opl:{tag}:");
    plan.remove = links
        .iter()
        .filter(|l| is_mirror_device(&l.ifname) && !keep.contains(l.ifname.as_str()))
        .filter(|l| {
            l.ifalias.as_deref().is_none_or(|a| a.starts_with(&mine))
                || desired.iter().any(|d| d.name() == l.ifname)
        })
        .map(|l| l.ifname.clone())
        .collect();
    plan
}

/// 장치 하나를 만드는 명령. 받는 쪽은 넘기는 필터를 건 다음에 올린다(복사본이 노드의 네트워크로 새지 않게).
fn create(dev: &MirrorDevice, alias: &str) -> Vec<Cmd> {
    let name = dev.name();
    let quiet = |n: &str| {
        cmd(
            "ip",
            &format!("link set dev {n} mtu {MIRROR_MTU} arp off addrgenmode none"),
        )
    };
    let up = |n: &str| cmd("ip", &format!("link set dev {n} up"));
    let limit = |mbps: u32| {
        // 1 Mbit/s로 4 ms 동안 보내는 양이 500바이트다.
        let burst = (u64::from(mbps) * 500).max(MIN_BURST);
        cmd(
            "tc",
            &format!("qdisc add dev {name} root tbf rate {mbps}mbit burst {burst} latency 50ms"),
        )
    };
    // 보내기만 하는 장치로 들어온 것은 버린다(노드의 네트워크로 새지 않게).
    let deaf = || {
        [
            cmd("tc", &format!("qdisc add dev {name} clsact")),
            cmd(
                "tc",
                &format!("filter add dev {name} ingress pref 1 matchall action drop"),
            ),
        ]
    };
    let to_tap = |n: &str, tap: &str| {
        [
            cmd("tc", &format!("qdisc add dev {n} clsact")),
            cmd(
                "tc",
                &format!(
                    "filter add dev {n} ingress pref 1 matchall action mirred egress redirect dev {tap}"
                ),
            ),
        ]
    };
    let mut out = Vec::new();
    match dev {
        MirrorDevice::VxlanOut {
            vni,
            local,
            remote,
            limit_mbps,
            ..
        } => {
            out.push(cmd("ip", &format!("link add {name} type vxlan id {vni} local {local} remote {remote} dstport {VXLAN_PORT} nolearning")));
            out.extend([quiet(name), limit(*limit_mbps)]);
            out.extend(deaf());
        }
        MirrorDevice::VxlanIn {
            vni, local, tap, ..
        } => {
            out.push(cmd("ip", &format!("link add {name} type vxlan id {vni} local {local} dstport {VXLAN_PORT} nolearning")));
            out.push(quiet(name));
            out.extend(to_tap(name, tap));
        }
        MirrorDevice::Pair {
            peer,
            tap,
            limit_mbps,
            ..
        } => {
            out.push(cmd(
                "ip",
                &format!("link add {name} type veth peer name {peer}"),
            ));
            out.extend([quiet(name), quiet(peer), limit(*limit_mbps)]);
            out.extend(deaf());
            out.extend(to_tap(peer, tap));
            out.push(up(peer));
        }
        MirrorDevice::Collector {
            protocol,
            id,
            local,
            remote,
            limit_mbps,
            ..
        } => {
            let kind = match protocol {
                MirrorProtocol::Gre => "gretap",
                MirrorProtocol::Erspan | MirrorProtocol::Erspan3 => "erspan",
            };
            let session = match protocol {
                MirrorProtocol::Gre => String::new(),
                MirrorProtocol::Erspan => format!("seq erspan_ver 1 erspan {id}"),
                MirrorProtocol::Erspan3 => {
                    "seq erspan_ver 2 erspan_dir ingress erspan_hwid 0".to_owned()
                }
            };
            // `nopmtudisc ignore-df`가 없으면 물리망 MTU를 넘는 복사본이 사라진다(설계 §2.1).
            out.push(cmd("ip", &format!("link add {name} type {kind} local {local} remote {remote} key {id} {session} nopmtudisc ignore-df")));
            out.extend([quiet(name), limit(*limit_mbps)]);
            out.extend(deaf());
        }
    }
    out.push(up(name));
    out.push((
        "ip",
        ["link", "set", "dev", name, "alias", alias]
            .map(String::from)
            .to_vec(),
    ));
    out
}

/// tap 한쪽 훅의 미러 필터(자리 → 보낼 장치). 모양이 다르면 장치 이름을 비워 다시 넣게 한다.
type Hook = BTreeMap<u32, String>;

/// tap에서 읽은 것
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TapState {
    pub clsact: bool,
    pub ingress: Hook,
    pub egress: Hook,
}

/// `tc filter show dev X ingress|egress`(글)에서 미러 자리의 필터를 읽는다. police가 있으면 tc의 JSON이 깨지므로 글을 읽는다.
pub(crate) fn parse_filters(text: &str) -> Hook {
    let mut out = Hook::new();
    let mut slot = None;
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        if words.first() == Some(&"filter") {
            slot = words
                .iter()
                .position(|w| *w == "pref")
                .and_then(|i| words.get(i + 1)?.parse::<u32>().ok())
                .and_then(|p| p.checked_sub(MIRROR_TC_PREF))
                .filter(|s| (*s as usize) < MAX_MIRRORS_PER_NIC);
            if let Some(s) = slot {
                out.entry(s).or_default();
            }
        } else if let Some(s) = slot
            && let Some((_, rest)) = line.split_once("mirred (Egress Mirror to device ")
            && let Some((dev, "continue")) = rest.trim_end().split_once(") ")
        {
            out.insert(s, dev.to_owned());
        }
    }
    out
}

/// `tc -j qdisc show`(모든 장치)에서 `clsact`가 있는 장치
pub(crate) fn clsact_devices(json: &str) -> Result<BTreeSet<String>, DriverError> {
    #[derive(Deserialize)]
    struct Qdisc {
        kind: String,
        #[serde(default)]
        dev: String,
    }
    let all: Vec<Qdisc> = serde_json::from_str(json).map_err(|e| bad_json("tc", &e))?;
    Ok(all
        .into_iter()
        .filter(|q| q.kind == "clsact")
        .map(|q| q.dev)
        .collect())
}

/// 미러 장치 하나가 보낸 양과 한도를 넘어 버린 패킷 수(장치를 만든 뒤부터)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MirrorTraffic {
    pub device: String,
    pub bytes: u64,
    pub dropped: u64,
}

/// `tc -s -j qdisc show`(모든 장치)에서 미러 장치의 한도(`tbf`)가 센 것
pub(crate) fn mirror_traffic(json: &str) -> Result<Vec<MirrorTraffic>, DriverError> {
    #[derive(Deserialize)]
    struct Qdisc {
        kind: String,
        #[serde(default)]
        dev: String,
        #[serde(default)]
        bytes: u64,
        #[serde(default)]
        drops: u64,
    }
    let all: Vec<Qdisc> = serde_json::from_str(json).map_err(|e| bad_json("tc", &e))?;
    Ok(all
        .into_iter()
        .filter(|q| q.kind == "tbf" && is_mirror_device(&q.dev))
        .map(|q| MirrorTraffic {
            device: q.dev,
            bytes: q.bytes,
            dropped: q.drops,
        })
        .collect())
}

/// tap `tap`의 미러 필터를 `want`에 맞추는 명령(다른 것만). 필터의 동작은 꼭 `continue`여야 뒤의 속도 제한이 계속 돈다.
pub(crate) fn tap_commands(tap: &str, want: &[TapMirror], have: &TapState) -> Vec<Cmd> {
    let mut out = Vec::new();
    if !want.is_empty() && !have.clsact {
        out.push(cmd("tc", &format!("qdisc add dev {tap} clsact")));
    }
    for (hook, have, on) in [
        (
            "ingress",
            &have.ingress,
            (|m| m.out) as fn(&TapMirror) -> bool,
        ),
        ("egress", &have.egress, |m| m.r#in),
    ] {
        let want: Hook = want
            .iter()
            .filter(|m| on(m))
            .map(|m| (m.slot, m.to.clone()))
            .collect();
        for slot in have.keys().filter(|s| have.get(s) != want.get(s)) {
            let pref = MIRROR_TC_PREF + slot;
            out.push(cmd(
                "tc",
                &format!("filter del dev {tap} {hook} pref {pref}"),
            ));
        }
        for (slot, dev) in want.iter().filter(|(s, d)| have.get(s) != Some(d)) {
            let pref = MIRROR_TC_PREF + slot;
            out.push(cmd("tc", &format!("filter add dev {tap} {hook} pref {pref} matchall action mirred egress mirror dev {dev} continue")));
        }
    }
    out
}

/// VM tap의 이름인지(`op<16진 10자리>n<순번>`)
pub(crate) fn is_vm_tap(name: &str) -> bool {
    name.strip_prefix("op")
        .and_then(|r| r.split_at_checked(10))
        .is_some_and(|(id, rest)| {
            id.bytes().all(|c| c.is_ascii_hexdigit())
                && rest
                    .strip_prefix('n')
                    .is_some_and(|i| !i.is_empty() && i.bytes().all(|c| c.is_ascii_digit()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traffic_counts_only_the_limit_of_mirror_devices() {
        let json = r#"[
            {"kind":"tbf","handle":"8001:","dev":"oplmabcd1234o","root":true,"bytes":1500,"packets":1,"drops":7},
            {"kind":"clsact","dev":"oplmabcd1234i","bytes":9,"drops":1},
            {"kind":"tbf","dev":"op0123456789n0","bytes":9,"drops":1},
            {"kind":"noqueue","dev":"lo","options":{}}]"#;
        let want = MirrorTraffic {
            device: "oplmabcd1234o".into(),
            bytes: 1500,
            dropped: 7,
        };
        assert_eq!(mirror_traffic(json).unwrap(), [want]);
    }

    fn out(limit: u32) -> MirrorDevice {
        MirrorDevice::VxlanOut {
            name: "oplmabcd1234o".into(),
            vni: 77,
            local: "10.1.0.1".parse().unwrap(),
            remote: "10.1.0.2".parse().unwrap(),
            limit_mbps: limit,
        }
    }

    fn pair() -> MirrorDevice {
        MirrorDevice::Pair {
            name: "oplmabcd1234p".into(),
            peer: "oplmabcd1234q".into(),
            tap: "op0123456789n0".into(),
            limit_mbps: 1000,
        }
    }

    fn link(ifindex: u32, name: &str, alias: Option<&str>) -> Link {
        Link {
            ifindex,
            ifname: name.into(),
            ifalias: alias.map(String::from),
        }
    }

    fn lines(cmds: &[Cmd]) -> Vec<String> {
        cmds.iter()
            .map(|(p, a)| format!("{p} {}", a.join(" ")))
            .collect()
    }

    /// 만든 명령에서 별칭을 꺼낸다.
    fn alias_of(plan: &DevicePlan) -> String {
        plan.create[0].1.last().unwrap().1.last().unwrap().clone()
    }

    #[test]
    fn a_sender_is_limited_before_it_goes_up() {
        let plan = device_plan("t", &[out(50)], &[]);
        let alias = alias_of(&plan);
        assert_eq!(
            lines(&plan.create[0].1),
            [
                "ip link add oplmabcd1234o type vxlan id 77 local 10.1.0.1 remote 10.1.0.2 dstport 4789 nolearning",
                "ip link set dev oplmabcd1234o mtu 9216 arp off addrgenmode none",
                "tc qdisc add dev oplmabcd1234o root tbf rate 50mbit burst 262144 latency 50ms",
                "tc qdisc add dev oplmabcd1234o clsact",
                "tc filter add dev oplmabcd1234o ingress pref 1 matchall action drop",
                "ip link set dev oplmabcd1234o up",
                &format!("ip link set dev oplmabcd1234o alias {alias}"),
            ]
        );
        assert!(alias.starts_with("opl:t:") && alias.len() == 18, "{alias}");
        // 그대로면 아무것도 하지 않고, 설정이 바뀌면 다시 만든다.
        let have = [link(5, "oplmabcd1234o", Some(&alias))];
        assert_eq!(device_plan("t", &[out(50)], &have), DevicePlan::default());
        let changed = device_plan("t", &[out(60)], &have);
        assert_eq!(changed.remove, ["oplmabcd1234o"]);
        assert_eq!(changed.create.len(), 1);
    }

    #[test]
    fn a_receiver_redirects_before_it_goes_up() {
        let dev = MirrorDevice::VxlanIn {
            name: "oplmabcd1234i".into(),
            vni: 77,
            local: "10.1.0.2".parse().unwrap(),
            tap: "op0123456789n0".into(),
        };
        let taps = [link(9, "op0123456789n0", None)];
        let plan = device_plan("t", std::slice::from_ref(&dev), &taps);
        let cmds = lines(&plan.create[0].1);
        let at = |s: &str| cmds.iter().position(|c| c.contains(s)).unwrap();
        assert!(at("redirect dev op0123456789n0") < at(" up"));
        assert!(cmds[0].contains("local 10.1.0.2 dstport 4789") && !cmds[0].contains("remote"));
        // 센서 VM을 다시 켜면 tap의 번호가 바뀐다.
        let alias = alias_of(&plan);
        let have = |tap| {
            [
                link(tap, "op0123456789n0", None),
                link(5, dev.name(), Some(&alias)),
            ]
        };
        let again = |tap| device_plan("t", std::slice::from_ref(&dev), &have(tap));
        assert_eq!(again(9), DevicePlan::default());
        assert_eq!(again(10).create.len(), 1);
        // tap이 없으면 기다린다.
        let none = device_plan("t", &[dev], &[]);
        assert_eq!(none.waiting, ["oplmabcd1234i"]);
        assert!(none.create.is_empty());
    }

    #[test]
    fn a_pair_keeps_both_ends() {
        let tap = link(9, "op0123456789n0", None);
        let plan = device_plan("t", &[pair()], std::slice::from_ref(&tap));
        let cmds = lines(&plan.create[0].1);
        let at = |s: &str| cmds.iter().position(|c| c.contains(s)).unwrap();
        assert!(at("dev oplmabcd1234q ingress") < at("dev oplmabcd1234q up"));
        assert!(at("dev oplmabcd1234p root tbf") < at("dev oplmabcd1234p up"));
        let have = [
            tap,
            link(5, "oplmabcd1234p", Some(&alias_of(&plan))),
            link(6, "oplmabcd1234q", None),
        ];
        assert_eq!(device_plan("t", &[pair()], &have), DevicePlan::default());
    }

    #[test]
    fn only_our_devices_are_removed() {
        let have = [
            link(1, "oplm00000001o", Some("opl:t:0011")),
            // 만들다 멈춘 것
            link(2, "oplm00000002o", None),
            // 다른 클러스터의 것
            link(3, "oplm00000003o", Some("opl:other:0011")),
            link(4, "oplx7", Some("opl:t")),
            link(5, "oplmine", None),
        ];
        assert_eq!(
            device_plan("t", &[], &have).remove,
            ["oplm00000001o", "oplm00000002o"]
        );
    }

    #[test]
    fn collectors_may_fragment() {
        let dev = |protocol, local: &str, remote: &str| MirrorDevice::Collector {
            name: "oplmabcd1234e".into(),
            protocol,
            id: 7,
            local: local.parse().unwrap(),
            remote: remote.parse().unwrap(),
            limit_mbps: 1000,
        };
        let first = |d: MirrorDevice| lines(&device_plan("t", &[d], &[]).create[0].1)[0].clone();
        assert_eq!(
            first(dev(MirrorProtocol::Erspan, "10.1.0.1", "10.9.0.9")),
            "ip link add oplmabcd1234e type erspan local 10.1.0.1 remote 10.9.0.9 key 7 seq erspan_ver 1 erspan 7 nopmtudisc ignore-df"
        );
        assert_eq!(
            first(dev(MirrorProtocol::Erspan3, "10.1.0.1", "10.9.0.9")),
            "ip link add oplmabcd1234e type erspan local 10.1.0.1 remote 10.9.0.9 key 7 seq erspan_ver 2 erspan_dir ingress erspan_hwid 0 nopmtudisc ignore-df"
        );
        assert_eq!(
            first(dev(MirrorProtocol::Gre, "10.1.0.1", "10.9.0.9")),
            "ip link add oplmabcd1234e type gretap local 10.1.0.1 remote 10.9.0.9 key 7 nopmtudisc ignore-df"
        );
    }

    /// 노드에서 읽은 글 그대로(속도 제한과 함께)
    const FILTERS: &str = "filter protocol all pref 49100 matchall chain 0 \n\
        filter protocol all pref 49100 matchall chain 0 handle 0x1 \n  not_in_hw\n\
        \taction order 1: mirred (Egress Mirror to device oplmabcd1234o) continue\n\
        \tindex 3 ref 1 bind 1\n\n\
        filter protocol all pref 49101 matchall chain 0 \n\
        filter protocol all pref 49101 matchall chain 0 handle 0x1 \n  not_in_hw\n\
        \taction order 1: mirred (Egress Mirror to device *) continue\n\
        \tindex 1 ref 1 bind 1\n\n\
        filter protocol all pref 49102 matchall chain 0 handle 0x1 \n\
        \taction order 1: mirred (Egress Mirror to device oplmabcd1234o) pipe\n\
        filter protocol all pref 49152 matchall chain 0 handle 0x1 \n\
        \taction order 1:  police 0x1 rate 100Mbit burst 1000000b mtu 2Kb action drop overhead 0b \n";

    #[test]
    fn reads_only_mirror_filters() {
        assert_eq!(
            parse_filters(FILTERS),
            BTreeMap::from([
                (0, "oplmabcd1234o".to_owned()),
                (1, "*".to_owned()),
                // `pipe`는 뒤의 속도 제한을 끄므로 우리 것이 아닌 모양이다.
                (2, String::new()),
            ])
        );
    }

    #[test]
    fn taps_change_only_where_they_differ() {
        let m = |slot, to: &str, out, r#in| TapMirror {
            slot,
            to: to.into(),
            out,
            r#in,
        };
        let add = tap_commands("tap", &[m(0, "a", true, true)], &TapState::default());
        assert_eq!(
            lines(&add),
            [
                "tc qdisc add dev tap clsact",
                "tc filter add dev tap ingress pref 49100 matchall action mirred egress mirror dev a continue",
                "tc filter add dev tap egress pref 49100 matchall action mirred egress mirror dev a continue",
            ]
        );
        let have = TapState {
            clsact: true,
            ingress: BTreeMap::from([(0, "a".into()), (1, "*".into())]),
            egress: BTreeMap::from([(0, "a".into())]),
        };
        let same = [m(0, "a", true, true)];
        assert_eq!(
            lines(&tap_commands("tap", &same, &have)),
            ["tc filter del dev tap ingress pref 49101"]
        );
        // 받는 쪽만 남기고, 장치가 사라진 자리는 다시 건다.
        assert_eq!(
            lines(&tap_commands(
                "tap",
                &[m(0, "a", false, true), m(1, "b", true, false)],
                &have
            )),
            [
                "tc filter del dev tap ingress pref 49100",
                "tc filter del dev tap ingress pref 49101",
                "tc filter add dev tap ingress pref 49101 matchall action mirred egress mirror dev b continue",
            ]
        );
        assert_eq!(tap_commands("tap", &[], &have).len(), 3);
    }

    #[test]
    fn finds_vm_taps_and_clsact() {
        for (name, yes) in [
            ("op0123456789n0", true),
            ("op01234abcden10", true),
            ("op0123456789n", false),
            ("op012345678n0", false),
            ("oplmabcd1234o", false),
            ("eth0", false),
        ] {
            assert_eq!(is_vm_tap(name), yes, "{name}");
        }
        let json = r#"[{"kind":"noqueue","handle":"0:","dev":"lo","root":true},{"kind":"clsact","handle":"ffff:","dev":"op0123456789n0","parent":"ffff:fff1"}]"#;
        assert_eq!(
            clsact_devices(json).unwrap(),
            BTreeSet::from(["op0123456789n0".to_owned()])
        );
    }
}
