//! 제안 엔진 시험: 고정 흐름 → 고정 제안(결정적), 그리고 무작위 세계의 성질(제안 규칙이 기록된 흐름을 모두 통과시킴,
//! 규칙 검사 통과, 구성원 나눔, 줄 차례와 상관없음).

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;

use proptest::prelude::*;
use serde_json::json;
use uuid::Uuid;

use super::*;
use crate::flow::{FlowKey, FlowRecord};
use crate::flow_watch::FlowWatchSpec;
use crate::folder::Folder;
use crate::network::Network;
use crate::resource::Resource;
use crate::security_group::{SecurityGroup, nic_policy};

const DAY: u64 = 86_400;
const T0: u64 = 1_765_000_000;

fn window(days: u64) -> Window {
    Window {
        from: T0,
        to: T0 + days * DAY,
    }
}

fn net(name: &str, sdn: bool) -> Network {
    let spec = if sdn {
        json!({ "sdn": {} })
    } else {
        json!({ "bridge": "br0" })
    };
    Resource::new(name, serde_json::from_value(spec).unwrap())
}

fn vm(name: &str, labels: &[(&str, &str)], nics: serde_json::Value) -> Vm {
    let req = json!({ "cpu": { "sockets": 1, "cores": 1, "model": "host" }, "memory_mib": 64,
                      "firmware": "uefi", "machine": "q35", "disks": [], "nics": nics, "power": "stopped" });
    let mut v: Vm = Resource::new(name, serde_json::from_value(req).unwrap());
    v.labels = labels
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    v
}

fn sdn_nic(ip: &str) -> serde_json::Value {
    json!([{ "network": "ovn", "model": "virtio", "ips": [ip] }])
}

fn lan_nic() -> serde_json::Value {
    json!([{ "network": "lan", "model": "virtio" }])
}

fn group(name: &str, rules: serde_json::Value) -> SecurityGroup {
    Resource::new(
        name,
        serde_json::from_value(json!({ "rules": rules })).unwrap(),
    )
}

#[derive(Default)]
struct W {
    vms: Vec<Vm>,
    networks: Vec<Network>,
    folders: Vec<Folder>,
    groups: Vec<SecurityGroup>,
}

impl W {
    fn new(vms: Vec<Vm>) -> Self {
        Self {
            vms,
            networks: vec![net("ovn", true), net("lan", false)],
            ..Default::default()
        }
    }

    fn world(&self) -> World<'_> {
        World {
            vms: &self.vms,
            folders: &self.folders,
            networks: &self.networks,
            groups: &self.groups,
        }
    }

    fn vm(&self, name: &str) -> &Vm {
        self.vms.iter().find(|v| v.name == name).unwrap()
    }

    /// VM의 첫 NIC 주소(SDN이면 `ips`, 단순이면 192.168.0.<차례+1>)
    fn ip(&self, name: &str) -> IpAddr {
        let i = self.vms.iter().position(|v| v.name == name).unwrap();
        let v = &self.vms[i];
        v.spec.nics[0]
            .ips
            .first()
            .copied()
            .unwrap_or_else(|| format!("192.168.0.{}", i + 1).parse().unwrap())
    }

    fn all_nics(&self) -> BTreeSet<NicRef> {
        self.vms
            .iter()
            .flat_map(|v| {
                (0..v.spec.nics.len()).map(move |i| NicRef {
                    vm: v.id,
                    index: i as u32,
                })
            })
            .collect()
    }
}

fn cidr(ip: IpAddr) -> Cidr {
    let prefix = if ip.is_ipv4() { 32 } else { 128 };
    Cidr { addr: ip, prefix }
}

#[allow(clippy::too_many_arguments)]
fn row(
    vm: Uuid,
    dir: FlowDir,
    peer: Option<Cidr>,
    peer_ref: Option<PeerRef>,
    proto: u8,
    port: u16,
    count: u64,
    days: u32,
) -> SuggestRow {
    SuggestRow {
        record: FlowRecord {
            key: FlowKey {
                vm,
                nic: 0,
                dir,
                peer,
                proto,
                port,
                verdict: Verdict::Observe,
                rule: RuleRef::Observe,
            },
            count,
            first_ms: (T0 * 1000) as i64,
            last_ms: ((T0 + DAY) * 1000) as i64,
            peer_ref,
            sampled: false,
            folded: false,
        },
        days,
    }
}

fn vm_ref(v: &Vm) -> Option<PeerRef> {
    Some(PeerRef {
        kind: PeerKind::Vm,
        id: Some(v.id),
        nic: Some(0),
    })
}

fn ext_ref(ip: IpAddr) -> Option<PeerRef> {
    Some(PeerRef {
        kind: if is_private(ip) {
            PeerKind::ExternalPrivate
        } else {
            PeerKind::External
        },
        id: None,
        nic: None,
    })
}

/// `src` VM → `dst` VM 새 연결(받는 쪽 in 줄과 보낸 쪽 out 줄)
fn vm_flow(
    w: &W,
    src: &str,
    dst: &str,
    proto: u8,
    port: u16,
    count: u64,
    days: u32,
) -> [SuggestRow; 2] {
    let (s, d) = (w.vm(src), w.vm(dst));
    [
        row(
            d.id,
            FlowDir::In,
            Some(cidr(w.ip(src))),
            vm_ref(s),
            proto,
            port,
            count,
            days,
        ),
        row(
            s.id,
            FlowDir::Out,
            Some(cidr(w.ip(dst))),
            vm_ref(d),
            proto,
            port,
            count,
            days,
        ),
    ]
}

fn ext_flow(w: &W, ip: &str, dst: &str, proto: u8, port: u16, count: u64, days: u32) -> SuggestRow {
    let ip: IpAddr = ip.parse().unwrap();
    row(
        w.vm(dst).id,
        FlowDir::In,
        Some(cidr(ip)),
        ext_ref(ip),
        proto,
        port,
        count,
        days,
    )
}

struct Run<'a> {
    w: &'a W,
    flows: Vec<SuggestRow>,
    window: Window,
    group_by: GroupBy,
    egress: bool,
    include_denied: bool,
    edits: SuggestionEdits,
    scope: BTreeSet<NicRef>,
    observed: BTreeMap<NicRef, ObservedSpan>,
}

impl<'a> Run<'a> {
    fn new(w: &'a W, flows: Vec<SuggestRow>) -> Self {
        let scope = w.all_nics();
        let window = window(7);
        let observed = scope
            .iter()
            .map(|n| {
                (
                    *n,
                    ObservedSpan {
                        from: window.from,
                        to: window.to,
                    },
                )
            })
            .collect();
        Self {
            w,
            flows,
            window,
            group_by: GroupBy::Auto,
            egress: false,
            include_denied: false,
            edits: SuggestionEdits::default(),
            scope,
            observed,
        }
    }

    fn go(&self) -> Result<SuggestOutput, SuggestError> {
        suggest(&SuggestInput {
            world: self.w.world(),
            scope: &self.scope,
            observed: &self.observed,
            flows: &self.flows,
            window: self.window,
            group_by: &self.group_by,
            egress: self.egress,
            include_denied: self.include_denied,
            edits: &self.edits,
        })
    }

    fn ok(&self) -> SuggestOutput {
        self.go().unwrap()
    }
}

/// 묶음 이름 → 구성원 이름
fn members(out: &SuggestOutput) -> BTreeMap<String, Vec<String>> {
    out.groups
        .iter()
        .map(|g| {
            (
                g.security_group.clone(),
                g.members.iter().map(|m| m.name.clone()).collect(),
            )
        })
        .collect()
}

fn keys(out: &SuggestOutput) -> Vec<String> {
    out.rules.iter().map(|r| r.key.clone()).collect()
}

fn codes(out: &SuggestOutput) -> Vec<&str> {
    out.warnings.iter().map(|w| w.code.as_str()).collect()
}

/// 3계층 예: web 둘·app 둘·db 하나(`tier` 레이블, SDN)와 손님 하나(레이블 없음, SDN). 바깥 두 주소(같은 /24)가 web 443,
/// 손님도 web 443, web → app 8080, app → db 5432, app → web ICMP echo.
fn three_tier(labels: bool) -> (W, Vec<SuggestRow>) {
    let l = |t: &'static str| -> Vec<(&'static str, &'static str)> {
        if labels { vec![("tier", t)] } else { vec![] }
    };
    let w = W::new(vec![
        vm("web-01", &l("web"), sdn_nic("10.1.0.11")),
        vm("web-02", &l("web"), sdn_nic("10.1.0.12")),
        vm("app-01", &l("app"), sdn_nic("10.1.0.21")),
        vm("app-02", &l("app"), sdn_nic("10.1.0.22")),
        vm("db-01", &l("db"), sdn_nic("10.1.0.31")),
        vm("client-01", &[], sdn_nic("10.1.0.41")),
    ]);
    let mut flows = vec![];
    for web in ["web-01", "web-02"] {
        flows.push(ext_flow(&w, "203.0.113.10", web, 6, 443, 500, 7));
        flows.push(ext_flow(&w, "203.0.113.11", web, 6, 443, 300, 7));
        flows.extend(vm_flow(&w, "client-01", web, 6, 443, 40, 7));
        for app in ["app-01", "app-02"] {
            flows.extend(vm_flow(&w, web, app, 6, 8080, 900, 7));
            flows.extend(vm_flow(&w, app, web, 1, 8, 5, 3));
        }
    }
    for app in ["app-01", "app-02"] {
        flows.extend(vm_flow(&w, app, "db-01", 6, 5432, 2000, 7));
    }
    (w, flows)
}

#[test]
fn three_tier_by_label() {
    let (w, flows) = three_tier(true);
    let out = Run::new(&w, flows).ok();
    assert_eq!(out.group_by, GroupBy::Label("tier".into()));
    assert_eq!(
        members(&out),
        BTreeMap::from([
            ("sg-app".into(), vec!["app-01".into(), "app-02".into()]),
            ("sg-db".into(), vec!["db-01".into()]),
            ("sg-unlabeled".into(), vec!["client-01".into()]),
            ("sg-web".into(), vec!["web-01".into(), "web-02".into()]),
        ])
    );
    assert!(out.groups.iter().all(|g| g.sdn_only));
    assert_eq!(
        out.groups.iter().find(|g| g.name == "web").unwrap().basis,
        "label tier=web"
    );
    assert_eq!(
        keys(&out),
        vec![
            "sg-app/in/tcp/8080/@sg-web",
            "sg-db/in/tcp/5432/@sg-app",
            "sg-web/in/tcp/443/203.0.113.0/24",
            "sg-web/in/tcp/443/@sg-unlabeled",
            "sg-web/in/icmp/*/@sg-app",
        ]
    );
    let r = |k: &str| out.rules.iter().find(|r| r.key == k).unwrap();
    let db = r("sg-db/in/tcp/5432/@sg-app");
    assert_eq!(db.confidence, Confidence::High);
    assert_eq!((db.members_seen, db.members, db.connections), (1, 1, 4000));
    assert_eq!(db.rule.remote_group.as_deref(), Some("sg-app"));
    assert_eq!(
        db.rule.ports,
        Some(PortRange {
            start: 5432,
            end: 5432
        })
    );
    assert_eq!(db.evidence.len(), 2);
    assert_eq!(db.evidence[0].count, 2000);
    // ICMP: 3일·적은 연결 → 보통
    assert_eq!(r("sg-web/in/icmp/*/@sg-app").confidence, Confidence::Medium);
    assert_eq!(r("sg-web/in/icmp/*/@sg-app").rule.ports, None);
    // 손님 묶음은 들어오기가 없다
    assert_eq!(codes(&out), vec![warn::IDLE_GROUP]);
    assert_eq!(out.warnings[0].group.as_deref(), Some("sg-unlabeled"));
    assert!(out.fixes.is_empty());
    assert_eq!(out.stats.nics_grouped, 6);
    // 만든 그룹 문서는 모두 검사를 통과한다
    for (_, spec) in group_specs(&out) {
        spec.validate().unwrap();
    }
}

/// 레이블 없는 같은 예: 행동 닮음이 같은 묶음과 같은 규칙을 낸다(이름은 공통 머리).
#[test]
fn three_tier_by_behavior_matches_labels() {
    let (w, flows) = three_tier(false);
    let out = Run::new(&w, flows).ok();
    assert_eq!(out.group_by, GroupBy::Behavior);
    assert_eq!(
        members(&out),
        BTreeMap::from([
            ("sg-app".into(), vec!["app-01".into(), "app-02".into()]),
            ("sg-client".into(), vec!["client-01".into()]),
            ("sg-db".into(), vec!["db-01".into()]),
            ("sg-web".into(), vec!["web-01".into(), "web-02".into()]),
        ])
    );
    assert_eq!(
        keys(&out),
        vec![
            "sg-app/in/tcp/8080/@sg-web",
            "sg-db/in/tcp/5432/@sg-app",
            "sg-web/in/tcp/443/203.0.113.0/24",
            "sg-web/in/tcp/443/@sg-client",
            "sg-web/in/icmp/*/@sg-app",
        ]
    );
    let web = out.groups.iter().find(|g| g.name == "web").unwrap();
    assert_eq!(web.basis, "behavior icmp,tcp/443");
    assert_eq!(
        out.groups
            .iter()
            .find(|g| g.name == "client")
            .unwrap()
            .basis,
        "behavior client"
    );
}

/// 줄 차례와 상관없이 같은 답
#[test]
fn row_order_does_not_matter() {
    let (w, mut flows) = three_tier(false);
    let a = Run::new(&w, flows.clone()).ok();
    flows.reverse();
    flows.rotate_left(7);
    let b = Run::new(&w, flows).ok();
    assert_eq!(a, b);
}

/// 바깥 주소 접기 표(§8.3-2)
#[test]
fn external_collapse_table() {
    let set = |xs: &[&str]| -> BTreeSet<Cidr> { xs.iter().map(|x| x.parse().unwrap()).collect() };
    let folded = |xs: &[&str], any: bool| -> BTreeSet<String> {
        collapse(&set(xs), any)
            .into_values()
            .map(|c| c.to_string())
            .collect()
    };
    let s = |xs: &[&str]| -> BTreeSet<String> { xs.iter().map(|x| x.to_string()).collect() };
    // 하나 → /32
    assert_eq!(folded(&["203.0.113.9/32"], true), s(&["203.0.113.9/32"]));
    // 같은 /24 둘 → /24
    assert_eq!(
        folded(&["203.0.113.9/32", "203.0.113.10/32"], true),
        s(&["203.0.113.0/24"])
    );
    // 같은 /16의 다른 /24 → 그대로
    assert_eq!(
        folded(&["198.51.1.1/32", "198.51.2.1/32"], true),
        s(&["198.51.1.1/32", "198.51.2.1/32"])
    );
    // /16 둘에 퍼짐 → 어디서나
    assert_eq!(
        folded(&["198.51.1.1/32", "203.0.113.1/32"], true),
        s(&["0.0.0.0/0"])
    );
    // 16개(한 /24 안이어도) → 어디서나
    let many: Vec<String> = (1..=16).map(|i| format!("203.0.113.{i}/32")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    assert_eq!(folded(&many, true), s(&["0.0.0.0/0"]));
    assert_eq!(folded(&many[..15], true), s(&["203.0.113.0/24"]));
    // 사설은 넓히지 않음(/24만)
    assert_eq!(
        folded(&["10.0.1.1/32", "10.9.1.1/32", "10.9.1.2/32"], false),
        s(&["10.0.1.1/32", "10.9.1.0/24"])
    );
    // 접힌 칸(/24)은 그대로 칸 하나
    assert_eq!(folded(&["203.0.113.0/24"], true), s(&["203.0.113.0/24"]));
    // IPv6: /64·/48
    assert_eq!(
        folded(&["2001:db8:1:1::1/128", "2001:db8:1:1::2/128"], true),
        s(&["2001:db8:1:1::/64"])
    );
    assert_eq!(
        folded(&["2001:db8:1::1/128", "2001:db9:1::1/128"], true),
        s(&["::/0"])
    );
    // 두 체계는 따로
    assert_eq!(
        folded(&["203.0.113.9/32", "2001:db8::1/128"], true),
        s(&["203.0.113.9/32", "2001:db8::1/128"])
    );
    assert!(is_private("192.168.3.4".parse().unwrap()));
    assert!(is_private("fd00::1".parse().unwrap()));
    assert!(is_private("fe80::1".parse().unwrap()));
    assert!(!is_private("2001:db8::1".parse().unwrap()));
    assert!(!is_private("8.8.8.8".parse().unwrap()));
}

/// 많은 공인 주소에서 오면 "어디서나" 규칙 하나, 다 접힌 상대(`*`)는 원격 칸 없는 규칙
#[test]
fn anywhere_rules() {
    let w = W::new(vec![vm("web-01", &[], sdn_nic("10.1.0.11"))]);
    let mut flows: Vec<SuggestRow> = (1..=20)
        .map(|i| ext_flow(&w, &format!("198.51.{i}.7"), "web-01", 6, 80, 3, 7))
        .collect();
    let out = Run::new(&w, flows.clone()).ok();
    assert_eq!(keys(&out), vec!["sg-web/in/tcp/80/0.0.0.0/0"]);
    assert_eq!(out.rules[0].flags, vec![RuleFlag::Anywhere]);
    assert_eq!(out.rules[0].rule.remote, Some("0.0.0.0/0".parse().unwrap()));
    let mut folded = row(w.vm("web-01").id, FlowDir::In, None, None, 6, 80, 9, 7);
    folded.record.folded = true;
    flows.push(folded);
    let out = Run::new(&w, flows).ok();
    assert_eq!(keys(&out), vec!["sg-web/in/tcp/80/any"]);
    assert_eq!(out.rules[0].rule.remote, None);
    assert_eq!(
        out.rules[0].flags,
        vec![RuleFlag::Folded, RuleFlag::Anywhere]
    );
}

/// 포트 접기: 이어진 포트는 범위, 1024 이상 32개 넘으면 동적 포트 하나(확신도 낮음)
#[test]
fn port_folding_and_dynamic_ports() {
    let w = W::new(vec![
        vm("ftp-01", &[], sdn_nic("10.1.0.11")),
        vm("cli-01", &[], sdn_nic("10.1.0.21")),
    ]);
    let mut flows = vec![];
    for port in [21, 80, 81, 82, 443] {
        flows.extend(vm_flow(&w, "cli-01", "ftp-01", 6, port, 50, 7));
    }
    for port in 30_000..30_040 {
        flows.extend(vm_flow(&w, "cli-01", "ftp-01", 6, port, 1, 7));
    }
    let mut run = Run::new(&w, flows);
    run.group_by = GroupBy::None;
    let out = run.ok();
    assert_eq!(
        keys(&out),
        vec![
            "sg-ftp-01/in/tcp/21/@sg-cli-01",
            "sg-ftp-01/in/tcp/80-82/@sg-cli-01",
            "sg-ftp-01/in/tcp/443/@sg-cli-01",
            "sg-ftp-01/in/tcp/30000-30039/@sg-cli-01",
        ]
    );
    let dynamic = out.rules.last().unwrap();
    assert_eq!(dynamic.confidence, Confidence::Low);
    assert_eq!(dynamic.flags, vec![RuleFlag::DynamicPorts]);
    assert_eq!(dynamic.flows, 40);
    // 32개 이하면 그대로(이어진 것은 범위)
    let set: BTreeSet<u16> = (30_000..30_031).chain([30_100]).collect();
    assert_eq!(
        port_ranges(&set),
        vec![
            (
                PortRange {
                    start: 30_000,
                    end: 30_030
                },
                false
            ),
            (
                PortRange {
                    start: 30_100,
                    end: 30_100
                },
                false
            )
        ]
    );
    // 이름 규칙(`none` → VM 이름 그대로)
    assert_eq!(out.groups[0].basis, "vm");
}

/// 단순 NIC 구성원이 섞인 묶음은 원격 그룹 대신 관측된 주소(CIDR), 경고
#[test]
fn simple_members_use_addresses() {
    let w = W::new(vec![
        vm("web-01", &[("tier", "web")], sdn_nic("10.1.0.11")),
        vm("web-02", &[("tier", "web")], lan_nic()),
        vm("app-01", &[("tier", "app")], sdn_nic("10.1.0.21")),
        vm("app-02", &[("tier", "app")], sdn_nic("10.1.0.22")),
    ]);
    let mut flows = vec![];
    for web in ["web-01", "web-02"] {
        for app in ["app-01", "app-02"] {
            flows.extend(vm_flow(&w, web, app, 6, 8080, 100, 7));
            flows.extend(vm_flow(&w, app, web, 6, 80, 100, 7));
        }
    }
    let out = Run::new(&w, flows).ok();
    assert_eq!(
        keys(&out),
        vec![
            "sg-app/in/tcp/8080/10.1.0.11/32",
            "sg-app/in/tcp/8080/192.168.0.2/32",
            "sg-web/in/tcp/80/@sg-app",
        ]
    );
    let web = out.groups.iter().find(|g| g.name == "web").unwrap();
    assert!(!web.sdn_only);
    assert_eq!(codes(&out), vec![warn::SIMPLE_MEMBERS]);
}

/// 범위 밖 VM: 모두 같은 기존 그룹(SDN 구성원만)이면 그 그룹, 아니면 주소
#[test]
fn outside_senders_use_their_common_group() {
    let mut w = W::new(vec![
        vm("db-01", &[], sdn_nic("10.1.0.31")),
        vm(
            "ext-01",
            &[],
            json!([{ "network": "ovn", "model": "virtio", "ips": ["10.1.0.51"], "security_groups": ["ops"] }]),
        ),
        vm(
            "ext-02",
            &[],
            json!([{ "network": "ovn", "model": "virtio", "ips": ["10.1.0.52"], "security_groups": ["ops", "x"] }]),
        ),
        vm(
            "ext-03",
            &[],
            json!([{ "network": "ovn", "model": "virtio", "ips": ["10.1.0.53"], "security_groups": ["x"] }]),
        ),
    ]);
    w.groups = vec![group("ops", json!([])), group("x", json!([]))];
    let mut flows = vec![];
    flows.extend(vm_flow(&w, "ext-01", "db-01", 6, 5432, 10, 7));
    flows.extend(vm_flow(&w, "ext-02", "db-01", 6, 5432, 10, 7));
    flows.extend(vm_flow(&w, "ext-02", "db-01", 6, 22, 1, 7));
    flows.extend(vm_flow(&w, "ext-03", "db-01", 6, 22, 1, 7));
    let mut run = Run::new(&w, flows);
    // 범위는 db-01만(나머지는 범위 밖)
    run.scope = BTreeSet::from([NicRef {
        vm: w.vm("db-01").id,
        index: 0,
    }]);
    let out = run.ok();
    assert_eq!(
        keys(&out),
        vec!["sg-db/in/tcp/22/@x", "sg-db/in/tcp/5432/@ops",]
    );
    // 한 VM은 그룹 없음 → 주소
    let mut w2 = w;
    w2.vms[3].spec.nics[0].security_groups.clear();
    let mut flows = vec![];
    flows.extend(vm_flow(&w2, "ext-02", "db-01", 6, 22, 1, 7));
    flows.extend(vm_flow(&w2, "ext-03", "db-01", 6, 22, 1, 7));
    let mut run = Run::new(&w2, flows);
    run.scope = BTreeSet::from([NicRef {
        vm: w2.vm("db-01").id,
        index: 0,
    }]);
    assert_eq!(
        keys(&run.ok()),
        vec![
            "sg-db/in/tcp/22/10.1.0.52/32",
            "sg-db/in/tcp/22/10.1.0.53/32"
        ]
    );
}

/// 기존 그룹 좁히기·안 쓰는 규칙(§8.4) — 그 그룹의 NIC가 모두 범위 안·기간 내내 관측일 때만
#[test]
fn fixes_for_existing_groups() {
    let mut w = W::new(vec![
        vm(
            "old-01",
            &[],
            json!([{ "network": "ovn", "model": "virtio", "ips": ["10.1.0.61"], "security_groups": ["legacy"] }]),
        ),
        vm(
            "old-02",
            &[],
            json!([{ "network": "ovn", "model": "virtio", "ips": ["10.1.0.62"], "security_groups": ["legacy"] }]),
        ),
    ]);
    let legacy = group(
        "legacy",
        json!([
            { "direction": "in", "action": "accept", "protocol": "tcp", "ports": "22" },
            { "direction": "in", "action": "accept", "protocol": "tcp", "ports": "80", "remote": "10.0.0.0/8" },
            { "direction": "in", "action": "drop", "protocol": "tcp", "ports": "23" },
            { "direction": "in", "action": "accept", "protocol": "tcp", "ports": "443", "remote": "10.0.5.0/24" },
        ]),
    );
    let gid = legacy.id;
    w.groups = vec![legacy];
    let hit = |vm: &str, peer: &str, index: usize, port: u16| -> SuggestRow {
        let mut r = row(
            w.vm(vm).id,
            FlowDir::In,
            Some(peer.parse().unwrap()),
            ext_ref(peer.split('/').next().unwrap().parse().unwrap()),
            6,
            port,
            30,
            7,
        );
        r.record.key.verdict = Verdict::Allow;
        r.record.key.rule = RuleRef::group(gid, index);
        r
    };
    let flows = vec![
        hit("old-01", "10.0.5.7/32", 0, 22),
        hit("old-02", "10.0.5.9/32", 0, 22),
        // 443은 이미 그 /24 — 좁힐 것 없음
        hit("old-01", "10.0.5.7/32", 3, 443),
    ];
    let run = Run::new(&w, flows.clone());
    let out = run.ok();
    assert!(out.groups.is_empty(), "grouped NICs get no new group");
    let fixes: Vec<(&str, FixKind)> = out.fixes.iter().map(|f| (f.key.as_str(), f.kind)).collect();
    assert_eq!(
        fixes,
        vec![
            ("fix/legacy/0/narrow", FixKind::Narrow),
            ("fix/legacy/1/remove", FixKind::Remove)
        ]
    );
    assert_eq!(
        out.fixes[0].replacement,
        vec![Rule {
            remote: Some("10.0.5.0/24".parse().unwrap()),
            ..w.groups[0].spec.rules[0].clone()
        }]
    );
    assert_eq!(out.fixes[0].evidence.len(), 2);
    assert_eq!(out.fixes[1].confidence, Confidence::High);
    assert_eq!(out.fixes[1].group_id, gid);
    // 관측이 기간 중간에 시작 → 고치기 없음, 경고
    let mut late = Run::new(&w, flows.clone());
    late.observed.values_mut().next().unwrap().from = T0 + 2 * DAY;
    let out = late.ok();
    assert!(out.fixes.is_empty());
    assert_eq!(codes(&out), vec![warn::FIX_UNOBSERVED]);
    // 그 그룹을 건 NIC가 범위 밖에 있음 → 고치기 없음
    let mut partial = Run::new(&w, flows.clone());
    partial.scope.remove(&NicRef {
        vm: w.vm("old-02").id,
        index: 0,
    });
    let out = partial.ok();
    assert!(out.fixes.is_empty());
    assert_eq!(out.warnings[0].message.split(' ').next(), Some("1"));
    // 짧은 기간: 안 쓰는 규칙은 기간 길이만큼(3일 → 43 → 보통)
    let mut short = Run::new(&w, flows.clone());
    short.window = window(3);
    for s in short.observed.values_mut() {
        s.to = short.window.to;
    }
    let out = short.ok();
    let remove = out
        .fixes
        .iter()
        .find(|f| f.kind == FixKind::Remove)
        .unwrap();
    assert_eq!((remove.score, remove.confidence), (42, Confidence::Medium));
    // 공인 주소가 /16 넘어 퍼지면 좁히지 않음
    let flows = vec![
        hit("old-01", "198.51.1.1/32", 0, 22),
        hit("old-02", "203.0.113.1/32", 0, 22),
        hit("old-01", "10.0.5.7/32", 1, 80),
    ];
    let out = Run::new(&w, flows).ok();
    let fixes: Vec<&str> = out.fixes.iter().map(|f| f.key.as_str()).collect();
    assert_eq!(fixes, vec!["fix/legacy/1/narrow", "fix/legacy/3/remove"]);
    assert_eq!(
        out.fixes[0].replacement[0].remote,
        Some("10.0.5.7/32".parse().unwrap())
    );
}

/// 확신도 경계(§8.5)
#[test]
fn confidence_boundaries() {
    assert_eq!(score(7, 1, 1, 1000), 100);
    assert_eq!(score(7, 1, 1, 1), 80);
    assert_eq!(score(7, 1, 2, 1), 65);
    assert_eq!(score(1, 1, 1, 1000), 57);
    assert_eq!(score(1, 1, 4, 1), 15);
    assert_eq!(score(30, 3, 3, u64::MAX), 100);
    assert_eq!(score(0, 0, 0, 0), 0);
    assert_eq!(confidence(70, false, false), Confidence::High);
    assert_eq!(confidence(69, false, false), Confidence::Medium);
    assert_eq!(confidence(70, true, false), Confidence::Medium);
    assert_eq!(confidence(40, false, false), Confidence::Medium);
    assert_eq!(confidence(39, false, false), Confidence::Low);
    assert_eq!(confidence(100, false, true), Confidence::Low);
}

/// 7일보다 짧은 기간: 경고, 높음 없음
#[test]
fn short_windows_warn_and_cap_confidence() {
    let (w, flows) = three_tier(true);
    let mut run = Run::new(&w, flows);
    run.window = window(3);
    let out = run.ok();
    assert_eq!(codes(&out)[0], warn::SHORT_WINDOW);
    assert!(out.rules.iter().all(|r| r.confidence != Confidence::High));
}

/// 나가기(고르면): accept 규칙 + 끝 막기, 못 본 DNS·NTP·DHCP 경고
#[test]
fn egress_rules() {
    let (w, mut flows) = three_tier(true);
    let mut run = Run::new(&w, flows.clone());
    run.egress = true;
    let out = run.ok();
    let db: Vec<&str> = out
        .rules
        .iter()
        .filter(|r| r.group == "sg-app")
        .map(|r| r.key.as_str())
        .collect();
    assert_eq!(
        db,
        vec![
            "sg-app/in/tcp/8080/@sg-web",
            "sg-app/out/tcp/5432/@sg-db",
            "sg-app/out/icmp/*/@sg-web",
            "sg-app/out/drop",
        ]
    );
    let warned: Vec<_> = out
        .warnings
        .iter()
        .filter(|w| w.code == warn::EGRESS_SERVICES_UNSEEN)
        .collect();
    assert_eq!(warned.len(), 4);
    assert!(warned[0].message.contains("DNS, NTP, DHCP"));
    // DNS를 보면 경고에서 빠짐
    let dns: IpAddr = "10.1.0.2".parse().unwrap();
    flows.push(row(
        w.vm("db-01").id,
        FlowDir::Out,
        Some(cidr(dns)),
        Some(PeerRef {
            kind: PeerKind::Router,
            id: None,
            nic: None,
        }),
        17,
        53,
        100,
        7,
    ));
    let mut run = Run::new(&w, flows);
    run.egress = true;
    let out = run.ok();
    let db = out
        .warnings
        .iter()
        .find(|w| w.group.as_deref() == Some("sg-db") && w.code == warn::EGRESS_SERVICES_UNSEEN)
        .unwrap();
    assert!(db.message.contains("outbound NTP, DHCP"), "{}", db.message);
    for (_, spec) in group_specs(&out) {
        spec.validate().unwrap();
    }
}

/// 고치기: 이름 바꾸기(같은 이름이면 합침) → 옮기기 → 빼기, 이어받지 못한 것은 경고
#[test]
fn edits() {
    let (w, flows) = three_tier(true);
    let mut run = Run::new(&w, flows);
    run.edits = SuggestionEdits {
        renames: BTreeMap::from([
            ("unlabeled".into(), "clients".into()),
            ("gone".into(), "x".into()),
        ]),
        moves: BTreeMap::from([(w.vm("app-02").id, "db".into())]),
        drop: BTreeSet::from(["sg-web/in/icmp/*/@sg-app".into(), "nope".into()]),
    };
    let out = run.ok();
    assert_eq!(
        members(&out),
        BTreeMap::from([
            ("sg-app".into(), vec!["app-01".into()]),
            ("sg-clients".into(), vec!["client-01".into()]),
            ("sg-db".into(), vec!["app-02".into(), "db-01".into()]),
            ("sg-web".into(), vec!["web-01".into(), "web-02".into()]),
        ])
    );
    assert!(keys(&out).contains(&"sg-web/in/tcp/443/@sg-clients".to_string()));
    assert!(!keys(&out).contains(&"sg-web/in/icmp/*/@sg-app".to_string()));
    assert!(keys(&out).contains(&"sg-web/in/icmp/*/@sg-db".to_string()));
    // app-02 → db 흐름은 이제 자기 묶음(sg-db) 안
    assert!(keys(&out).contains(&"sg-db/in/tcp/5432/@sg-app".to_string()));
    assert!(keys(&out).contains(&"sg-db/in/tcp/5432/@sg-db".to_string()));
    assert_eq!(
        codes(&out)
            .iter()
            .filter(|c| **c == warn::EDIT_IGNORED)
            .count(),
        2
    );
    // 이름을 합침
    run.edits = SuggestionEdits {
        renames: BTreeMap::from([("db".into(), "app".into())]),
        ..Default::default()
    };
    let out = run.ok();
    assert_eq!(members(&out)["sg-app"], vec!["app-01", "app-02", "db-01"]);
    // 이름 규칙에 맞지 않는 새 이름은 오류
    run.edits = SuggestionEdits {
        moves: BTreeMap::from([(w.vm("app-02").id, "Bad Name".into())]),
        ..Default::default()
    };
    assert!(matches!(run.go(), Err(SuggestError::BadEdit(_))));
}

/// 그룹 이름: 이미 있는 그룹과 겹치면 꼬리 숫자, 규칙에 맞게 다듬음, 공통 머리가 없으면 `group-<n>`
#[test]
fn group_names() {
    assert_eq!(common_name(&["web-01", "web-02"]), "web");
    assert_eq!(common_name(&["web01"]), "web");
    assert_eq!(common_name(&["Web_Front.1", "Web_Front.22"]), "web-front");
    assert_eq!(common_name(&["a1", "b1"]), "");
    assert_eq!(common_name(&["데이터-1", "데이터-2"]), "");
    assert_eq!(sanitize("--Prod  DB--"), "prod-db");
    assert_eq!(sanitize(&"x".repeat(80)).len(), MAX_GROUP_NAME);
    let mut w = W::new(vec![
        vm("a1", &[("tier", "Web Tier")], sdn_nic("10.1.0.1")),
        vm("b1", &[("tier", "db")], sdn_nic("10.1.0.2")),
        vm("c1", &[("tier", "db")], sdn_nic("10.1.0.3")),
        vm("d1", &[("tier", "x")], sdn_nic("10.1.0.4")),
    ]);
    w.groups = vec![group("sg-db", json!([]))];
    let mut run = Run::new(&w, vec![]);
    run.group_by = GroupBy::Label("tier".into());
    let out = run.ok();
    let names: Vec<(&str, &str)> = out
        .groups
        .iter()
        .map(|g| (g.name.as_str(), g.security_group.as_str()))
        .collect();
    assert_eq!(
        names,
        vec![
            ("web-tier", "sg-web-tier"),
            ("db", "sg-db-2"),
            ("x", "sg-x")
        ]
    );
    for g in &out.groups {
        validate_name(&g.security_group).unwrap();
    }
    assert!(codes(&out).contains(&warn::NO_FLOWS));
    // 행동 묶음에서 공통 머리가 없으면 group-<n>
    let w = W::new(vec![
        vm("alpha", &[], sdn_nic("10.1.0.1")),
        vm("beta", &[], sdn_nic("10.1.0.2")),
    ]);
    let mut run = Run::new(&w, vec![]);
    run.group_by = GroupBy::Behavior;
    let out = run.ok();
    assert_eq!(out.groups.len(), 1, "two silent VMs are alike");
    assert_eq!(out.groups[0].name, "group-1");
}

/// auto: 레이블(80 % 이상·값 2개 이상·VM 수 절반 이하, 선호 차례) → 폴더 둘 이상 → 행동
#[test]
fn auto_choice() {
    let mk = |labels: &[&[(&str, &str)]]| -> W {
        W::new(
            labels
                .iter()
                .enumerate()
                .map(|(i, l)| vm(&format!("vm-{i}"), l, sdn_nic(&format!("10.1.0.{}", i + 1))))
                .collect(),
        )
    };
    let pick = |w: &W| Run::new(w, vec![]).ok().group_by;
    // app과 tier 둘 다 맞으면 tier
    let w = mk(&[
        &[("app", "a"), ("tier", "x")],
        &[("app", "a"), ("tier", "x")],
        &[("app", "b"), ("tier", "y")],
        &[("app", "b"), ("tier", "y")],
    ]);
    assert_eq!(pick(&w), GroupBy::Label("tier".into()));
    // 값이 VM마다 다르면(절반 넘음) 쓰지 않음, 80 % 못 미치면 쓰지 않음
    let w = mk(&[
        &[("host", "1"), ("zone", "a")],
        &[("host", "2"), ("zone", "a")],
        &[("host", "3"), ("zone", "b")],
        &[("host", "4")],
        &[("host", "5")],
    ]);
    assert_eq!(pick(&w), GroupBy::Behavior);
    // 폴더 둘 이상
    let mut w = mk(&[&[], &[]]);
    let f: Folder = Resource::new(
        "prod",
        serde_json::from_value(json!({ "name": "prod", "kind": "vm" })).unwrap(),
    );
    w.vms[0].spec.folder = Some(f.id);
    w.folders = vec![f];
    assert_eq!(pick(&w), GroupBy::Folder);
    let out = Run::new(&w, vec![]).ok();
    let names: Vec<(&str, &str)> = out
        .groups
        .iter()
        .map(|g| (g.name.as_str(), g.basis.as_str()))
        .collect();
    assert_eq!(names, vec![("prod", "folder prod"), ("root", "folder /")]);
}

/// 그룹 있는 NIC·관측 안 된 NIC는 구성원이 아님, 사용자 NAT NIC도
#[test]
fn membership() {
    let w = W::new(vec![
        vm("a-1", &[], sdn_nic("10.1.0.1")),
        vm(
            "b-1",
            &[],
            json!([{ "network": "ovn", "model": "virtio", "ips": ["10.1.0.2"] },
                   { "network": "user", "model": "virtio" }]),
        ),
        vm(
            "c-1",
            &[],
            json!([{ "network": "ovn", "model": "virtio", "ips": ["10.1.0.3"], "security_groups": ["g"] }]),
        ),
    ]);
    let mut run = Run::new(&w, vec![]);
    run.group_by = GroupBy::None;
    run.observed.remove(&NicRef {
        vm: w.vm("a-1").id,
        index: 0,
    });
    let out = run.ok();
    assert_eq!(
        members(&out).into_keys().collect::<Vec<_>>(),
        vec!["sg-b-1"]
    );
    assert_eq!(out.groups[0].members[0].nics, vec![0]);
    assert!(codes(&out).contains(&warn::UNOBSERVED_NICS));
    assert_eq!(
        (
            out.stats.nics,
            out.stats.nics_observed,
            out.stats.nics_grouped
        ),
        (4, 3, 1)
    );
}

/// 묶음 64 상한, 규칙으로 나타낼 수 없는 프로토콜, 막힌 흐름(고르면 낮음)
#[test]
fn limits_and_odd_flows() {
    let w = W::new(
        (0..65)
            .map(|i| {
                vm(
                    &format!("v{i}"),
                    &[],
                    sdn_nic(&format!("10.1.{}.{}", i / 200, i % 200 + 1)),
                )
            })
            .collect(),
    );
    let mut run = Run::new(&w, vec![]);
    run.group_by = GroupBy::None;
    assert_eq!(run.go(), Err(SuggestError::TooManyGroups(65)));

    let w = W::new(vec![vm("gre-1", &[], sdn_nic("10.1.0.1"))]);
    let ip: IpAddr = "203.0.113.5".parse().unwrap();
    let mut denied = row(
        w.vm("gre-1").id,
        FlowDir::In,
        Some(cidr(ip)),
        ext_ref(ip),
        6,
        22,
        5,
        7,
    );
    denied.record.key.verdict = Verdict::WouldDeny;
    let flows = vec![
        row(
            w.vm("gre-1").id,
            FlowDir::In,
            Some(cidr(ip)),
            ext_ref(ip),
            47,
            0,
            5,
            7,
        ),
        denied,
    ];
    let mut run = Run::new(&w, flows);
    let out = run.ok();
    assert!(out.rules.is_empty());
    assert!(codes(&out).contains(&warn::UNSUPPORTED_PROTOCOL));
    run.include_denied = true;
    let out = run.ok();
    assert_eq!(keys(&out), vec!["sg-gre/in/tcp/22/203.0.113.5/32"]);
    assert_eq!(out.rules[0].confidence, Confidence::Low);
    assert_eq!(out.rules[0].flags, vec![RuleFlag::Denied]);
}

/// 규칙 200 상한: 원격을 넓히고, 그래도 넘으면 낮은 것부터 뺌
#[test]
fn rule_limit_widens_then_truncates() {
    let w = W::new(vec![vm("big-1", &[], sdn_nic("10.1.0.1"))]);
    // 사설 주소 220개(서로 다른 /24)에서 서로 다른 포트(이어지지 않게)
    let flows: Vec<SuggestRow> = (0..220u16)
        .map(|i| {
            let ip = format!("10.{}.{}.9", 100 + i / 200, i % 200);
            ext_flow(&w, &ip, "big-1", 6, 2 * i + 1, 1, 7)
        })
        .collect();
    let out = Run::new(&w, flows).ok();
    assert!(codes(&out).contains(&warn::RULES_WIDENED));
    assert!(
        out.rules
            .iter()
            .all(|r| r.rule.remote == Some("0.0.0.0/0".parse().unwrap()))
    );
    // 넓혀도 포트가 220개 — 200개로 자름
    assert!(codes(&out).contains(&warn::RULES_TRUNCATED));
    assert_eq!(out.rules.len(), MAX_RULES);
    for (_, spec) in group_specs(&out) {
        spec.validate().unwrap();
    }
}

/// 크기 상한: 근거를 줄이고(경고), 근거 없이도 넘으면 오류
#[test]
fn size_limits() {
    // 묶음 하나·규칙 150개 × 근거 20 → 근거 합이 64 KiB를 넘음
    let w = W::new(vec![vm("web-1", &[], sdn_nic("10.1.0.1"))]);
    let mut flows = vec![];
    for i in 0..150u16 {
        for j in 0..20u16 {
            let ip = format!("10.{}.{}.{}", 50 + i / 200, i % 200, j + 1);
            flows.push(ext_flow(
                &w,
                &ip,
                "web-1",
                6,
                2 * i + 1,
                u64::from(j) + 1,
                7,
            ));
        }
    }
    let out = Run::new(&w, flows).ok();
    assert!(codes(&out).contains(&warn::EVIDENCE_TRIMMED));
    let evidence: usize = out.rules.iter().map(|r| json_len(&r.evidence)).sum();
    assert!(evidence <= MAX_EVIDENCE_BYTES, "{evidence}");
    assert!(json_len(&out) <= MAX_RESULT_BYTES);
    assert!(out.rules.iter().all(|r| r.flows == 20));
    assert!(out.rules[0].evidence.len() < EVIDENCE_PER_RULE);

    // 묶음 64개 × 규칙 199개 → 근거 없이도 256 KiB 넘음
    let w = W::new(
        (0..64)
            .map(|i| vm(&format!("v{i}"), &[], sdn_nic(&format!("10.1.0.{}", i + 1))))
            .collect(),
    );
    let mut flows = vec![];
    for v in 0..64 {
        for p in 0..199u16 {
            flows.push(ext_flow(
                &w,
                "10.200.0.1",
                &format!("v{v}"),
                6,
                2 * p + 1,
                1,
                7,
            ));
        }
    }
    let mut run = Run::new(&w, flows);
    run.group_by = GroupBy::None;
    assert!(matches!(run.go(), Err(SuggestError::TooLarge(n)) if n > MAX_RESULT_BYTES));
}

#[test]
fn group_by_round_trip() {
    for s in [
        "auto",
        "folder",
        "behavior",
        "none",
        "label:tier",
        "label:k8s.orbivisor.io/role",
    ] {
        let g: GroupBy = s.parse().unwrap();
        assert_eq!(g.to_string(), s);
        assert_eq!(serde_json::to_value(&g).unwrap(), json!(s));
    }
    for bad in ["", "label:", "labels:tier", "Auto"] {
        assert!(bad.parse::<GroupBy>().is_err(), "{bad}");
    }
    assert!(serde_json::from_value::<GroupBy>(json!("tier")).is_err());
    let edits: SuggestionEdits = serde_json::from_value(json!({ "drop": ["a"] })).unwrap();
    assert_eq!(
        serde_json::to_value(&edits).unwrap(),
        json!({ "drop": ["a"] })
    );
    assert!(serde_json::from_value::<SuggestionEdits>(json!({ "nope": 1 })).is_err());
    let r: SuggestRow = serde_json::from_value(json!({
        "vm": Uuid::nil(), "nic": 0, "dir": "in", "proto": 6, "port": 22, "verdict": "observe",
        "rule": "observe", "count": 3, "first_ms": 0, "last_ms": 1, "days": 2
    }))
    .unwrap();
    assert_eq!((r.record.count, r.days), (3, 2));
}

/// 관측 구간: 허용을 기록하는 관측만, 기간으로 자르고, 여럿이면 넓게
#[test]
fn observed_spans_follow_watches() {
    let w = W::new(vec![
        vm("a-1", &[], sdn_nic("10.1.0.1")),
        vm("b-1", &[], sdn_nic("10.1.0.2")),
    ]);
    let watch = |vms: Vec<Uuid>, started: u64, until: u64, allowed: bool| -> FlowWatch {
        let spec: FlowWatchSpec = serde_json::from_value(json!({
            "scope": { "vms": vms }, "until": until, "log": { "allowed": allowed, "denied": true }
        }))
        .unwrap();
        let mut r = Resource::new("w", spec);
        r.id = Uuid::new_v7(uuid::Timestamp::from_unix(uuid::NoContext, started, 0));
        r
    };
    let (a, b) = (w.vm("a-1").id, w.vm("b-1").id);
    let win = window(7);
    let watches = vec![
        watch(vec![a], T0 - DAY, T0 + 2 * DAY, true),
        watch(vec![a], T0 + 5 * DAY, T0 + 30 * DAY, true),
        watch(vec![b], T0, T0 + 30 * DAY, false),
        watch(vec![b], T0 + 30 * DAY, T0 + 31 * DAY, true),
    ];
    let spans = observed_spans(&watches, &w.world(), win);
    assert_eq!(
        spans,
        BTreeMap::from([(
            NicRef { vm: a, index: 0 },
            ObservedSpan {
                from: T0,
                to: win.to
            }
        )])
    );
}

/// 지문: 범위 VM의 NIC·레이블·그룹 스펙이 바뀌면 바뀌고, VM 상태·관계없는 그룹은 상관없음
#[test]
fn fingerprint_tracks_inputs() {
    let (mut w, flows) = three_tier(true);
    w.groups = vec![group("other", json!([]))];
    let run = Run::new(&w, flows.clone());
    let out = run.ok();
    let scope = run.scope.clone();
    let fp = fingerprint(&w.world(), &scope, &out);
    assert_eq!(fp.len(), 32);
    let mut w2 = W::new(w.vms.clone());
    w2.groups = w.groups.clone();
    w2.vms[0].status.pid = Some(42);
    w2.groups[0].spec.rules =
        vec![serde_json::from_value(json!({ "direction": "in", "action": "accept" })).unwrap()];
    assert_eq!(fingerprint(&w2.world(), &scope, &out), fp);
    w2.vms[0].labels.insert("tier".into(), "app".into());
    assert_ne!(fingerprint(&w2.world(), &scope, &out), fp);
    let mut w3 = W::new(w.vms.clone());
    w3.groups = vec![group("sg-web", json!([]))];
    assert_ne!(fingerprint(&w3.world(), &scope, &out), fp);
}

// ---------------------------------------------------------------------------------------------------------------------
// 성질 시험

/// 무작위 세계: VM 2~9대(SDN 또는 단순 NIC, `tier` 레이블 셋 중 하나 또는 없음), 흐름은 VM → VM 또는 바깥 → VM
#[derive(Debug, Clone)]
struct Case {
    vms: Vec<(bool, Option<u8>)>,
    flows: Vec<(Option<usize>, usize, u8, u16, u64, u32)>,
    group_by: u8,
    egress: bool,
}

const EXT: [&str; 8] = [
    "203.0.113.5",
    "203.0.113.6",
    "198.51.100.1",
    "8.8.8.8",
    "192.168.7.1",
    "192.168.7.2",
    "2001:db8::1",
    "fd00::9",
];

fn case() -> impl Strategy<Value = Case> {
    (2usize..10).prop_flat_map(|n| {
        let vms = proptest::collection::vec((any::<bool>(), proptest::option::of(0u8..3)), n);
        let flow = (
            proptest::option::of(0usize..n + EXT.len()),
            0usize..n,
            prop_oneof![Just(6u8), Just(17u8), Just(1u8), Just(58u8)],
            prop_oneof![
                Just(22u16),
                Just(80),
                Just(81),
                Just(443),
                Just(5432),
                30_000u16..30_050
            ],
            1u64..5_000,
            1u32..9,
        );
        (
            vms,
            proptest::collection::vec(flow, 0..60),
            0u8..5,
            any::<bool>(),
        )
            .prop_map(|(vms, flows, group_by, egress)| Case {
                vms,
                flows,
                group_by,
                egress,
            })
    })
}

fn build(c: &Case) -> (W, Vec<SuggestRow>) {
    let tiers = ["web", "app", "db"];
    let w = W::new(
        c.vms
            .iter()
            .enumerate()
            .map(|(i, (sdn, tier))| {
                let labels: Vec<(&str, &str)> = tier
                    .map(|t| vec![("tier", tiers[t as usize])])
                    .unwrap_or_default();
                let nics = if *sdn {
                    sdn_nic(&format!("10.1.0.{}", i + 1))
                } else {
                    lan_nic()
                };
                vm(&format!("vm-{i}"), &labels, nics)
            })
            .collect(),
    );
    let n = c.vms.len();
    let mut flows = vec![];
    for (src, dst, proto, port, count, days) in &c.flows {
        let dst_name = format!("vm-{dst}");
        let port = if matches!(proto, 1 | 58) { 8 } else { *port };
        match src {
            Some(s) if *s < n && s != dst => {
                // VM 주소는 모두 IPv4 — icmpv6 대신 icmp
                let proto = if *proto == 58 { 1 } else { *proto };
                flows.extend(vm_flow(
                    &w,
                    &format!("vm-{s}"),
                    &dst_name,
                    proto,
                    port,
                    *count,
                    *days,
                ));
            }
            Some(s) if *s >= n => {
                let ip: IpAddr = EXT[*s - n].parse().unwrap();
                // icmp는 IPv4, icmpv6은 IPv6 상대만(실제 꼴)
                let proto = match (proto, ip.is_ipv4()) {
                    (1, false) => 58,
                    (58, true) => 1,
                    (p, _) => *p,
                };
                flows.push(row(
                    w.vm(&dst_name).id,
                    FlowDir::In,
                    Some(cidr(ip)),
                    ext_ref(ip),
                    proto,
                    port,
                    *count,
                    *days,
                ));
            }
            // 다 접힌 상대
            None => {
                let mut r = row(
                    w.vm(&dst_name).id,
                    FlowDir::In,
                    None,
                    None,
                    *proto,
                    port,
                    *count,
                    *days,
                );
                r.record.folded = true;
                flows.push(r);
            }
            _ => {}
        }
    }
    (w, flows)
}

/// 제안 그룹을 걸었다고 보고 흐름 줄마다 그 NIC의 판정을 셈한다
fn admitted(w: &W, out: &SuggestOutput, flows: &[SuggestRow], egress: bool) -> Result<(), String> {
    let mut vms = w.vms.clone();
    for g in &out.groups {
        for m in &g.members {
            let vm = vms.iter_mut().find(|v| v.id == m.vm).unwrap();
            for nic in &m.nics {
                vm.spec.nics[*nic as usize].security_groups = vec![g.security_group.clone()];
            }
        }
    }
    let mut groups = w.groups.clone();
    for (name, spec) in group_specs(out) {
        spec.validate().map_err(|e| format!("{name}: {e}"))?;
        groups.push(Resource::new(name, spec));
    }
    let members = group_members(&vms, &w.networks);
    for r in flows {
        let k = &r.record.key;
        let Some(protocol) = protocol_of(k.proto) else {
            continue;
        };
        let Some(peer) = k.peer else { continue };
        let vm = vms.iter().find(|v| v.id == k.vm).unwrap();
        let nic = &vm.spec.nics[k.nic as usize];
        if nic.security_groups.is_empty() {
            continue;
        }
        let direction = match k.dir {
            FlowDir::In => Direction::In,
            FlowDir::Out if egress => Direction::Out,
            FlowDir::Out => continue,
        };
        let verdict = nic_policy(&nic.security_groups, &groups)
            .judge(direction, protocol, k.port, peer.addr, &members)
            .verdict;
        if verdict != Verdict::Allow {
            return Err(format!("{:?} of {} is {verdict:?}", k, vm.name));
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 300, ..ProptestConfig::default() })]

    /// 제안 규칙은 관측된 모든 흐름을 통과시키고(넓히기·자르기 없는 크기에서), 모든 그룹 문서가 검사를 통과하며,
    /// 구성원은 묶음을 정확히 나누고, 줄 차례와 상관없이 같은 답이다.
    #[test]
    fn suggestions_admit_what_was_observed(c in case()) {
        let (w, flows) = build(&c);
        let mut run = Run::new(&w, flows.clone());
        run.group_by = [GroupBy::Auto, GroupBy::Behavior, GroupBy::None, GroupBy::Folder, GroupBy::Label("tier".into())]
            [c.group_by as usize].clone();
        run.egress = c.egress;
        let out = run.go().map_err(|e| TestCaseError::fail(e.to_string()))?;
        admitted(&w, &out, &flows, c.egress).map_err(TestCaseError::fail)?;
        let mut seen = BTreeSet::new();
        for g in &out.groups {
            prop_assert!(validate_name(&g.security_group).is_ok());
            for m in &g.members {
                prop_assert!(seen.insert(m.vm), "VM in two groups");
            }
        }
        prop_assert_eq!(seen.len(), w.vms.len());
        prop_assert!(out.groups.len() <= MAX_GROUPS);
        let keys: BTreeSet<&String> = out.rules.iter().map(|r| &r.key).collect();
        prop_assert_eq!(keys.len(), out.rules.len(), "rule keys are unique");
        let mut reversed = flows;
        reversed.reverse();
        run.flows = reversed;
        prop_assert_eq!(run.go().unwrap(), out);
    }
}
