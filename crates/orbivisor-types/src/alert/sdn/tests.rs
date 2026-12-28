//! SDN 경보 평가 표(계획 67 §14 순수 시험)

use std::net::IpAddr;

use serde_json::json;

use super::*;
use crate::node::{NodeSpec, NodeStatus};
use crate::resource::Resource;
use crate::sdn::{
    CentralHealth, LockdownNodeState, LockdownState, NodeSdn, NodeSdnConfig, PhysnetState,
    SdnCentral, SdnSpec, SdnStatus, SdnSync,
};

const NOW: i64 = 1_800_000_000_000;

fn node(n: u128, online: bool, sdn: Option<NodeSdn>) -> Node {
    let mut node = Resource::new(
        format!("n{n}"),
        NodeSpec {
            folder: None,
            sdn: None,
            address: format!("10.0.0.{n}:8006"),
            maintenance: false,
            witness: false,
            roles: None,
            host_resources: None,
            gpu: None,
        },
    );
    node.id = Uuid::from_u128(n);
    node.status = NodeStatus {
        online,
        sdn,
        ..NodeStatus::default()
    };
    node
}

fn central(nb: RaftRole, sb: RaftRole) -> Option<NodeSdn> {
    Some(NodeSdn {
        chassis: ChassisState::Ready,
        central: Some(CentralHealth {
            nb,
            sb,
            northd_active: false,
        }),
        ..NodeSdn::default()
    })
}

fn sdn(centrals: &[u128]) -> Sdn {
    let mut s: Sdn = Resource::new("sdn", SdnSpec::default());
    s.status = SdnStatus {
        phase: SdnPhase::Ready,
        centrals: centrals
            .iter()
            .map(|n| SdnCentral {
                node: Uuid::from_u128(*n),
                address: format!("10.0.0.{n}").parse::<IpAddr>().unwrap(),
            })
            .collect(),
        sync: Some(SdnSync {
            at: (NOW / 1000) as u64 - 10,
            ..SdnSync::default()
        }),
        ..SdnStatus::default()
    };
    s
}

fn rule(kind: &str) -> AlertRuleSpec {
    serde_json::from_value(json!({
        "condition": {"kind": kind}, "severity": "warning", "targets": ["ops"]
    }))
    .unwrap()
}

fn inputs<'a>(s: Option<&'a Sdn>, nodes: &'a [Node]) -> SdnInputs<'a> {
    SdnInputs {
        sdn: s,
        nodes,
        networks: &[],
        routers: &[],
        load_balancers: &[],
        lb_certificates: &[],
        lb_proxies: None,
        vms: &[],
        observed: None,
        previous: None,
        now_ms: NOW,
    }
}

fn holds(f: &[SdnFinding]) -> Vec<(String, Option<bool>)> {
    f.iter()
        .map(|f| (f.subject.name.clone(), f.holds))
        .collect()
}

use RaftRole::{Candidate, Down, Follower, Leader};

/// 정족수: 셋 가운데 하나가 죽으면 그대로, 둘이 죽거나(오프라인 보고 포함) 리더가 없으면 잃음
#[test]
fn quorum_of_three_centrals() {
    let s = sdn(&[1, 2, 3]);
    let r = rule("sdn_quorum_lost");
    let case = |nodes: Vec<Node>| {
        let f = evaluate(&r, &inputs(Some(&s), &nodes));
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].subject.kind, SubjectKind::Sdn);
        (f[0].holds, f[0].detail.clone())
    };
    let all = vec![
        node(1, true, central(Leader, Leader)),
        node(2, true, central(Follower, Follower)),
        node(3, true, central(Follower, Follower)),
    ];
    assert_eq!(case(all), (Some(false), None));
    let one_dead = vec![
        node(1, true, central(Leader, Leader)),
        node(2, true, central(Follower, Follower)),
        node(3, true, central(Down, Down)),
    ];
    assert_eq!(case(one_dead).0, Some(false));
    let two_dead = vec![
        node(1, true, central(Leader, Follower)),
        node(2, true, central(Down, Down)),
        node(3, true, central(Down, Down)),
    ];
    let (h, detail) = case(two_dead);
    assert_eq!(h, Some(true));
    let detail = detail.unwrap();
    assert!(detail.contains("NB: 1 of 3"), "{detail}");
    assert!(
        detail.contains("SB: 1 of 3 centrals in the cluster, no leader"),
        "{detail}"
    );
    // 오프라인 노드(orbivisord가 내려감)의 보고는 낡았다 — 그 중앙의 OVN은 돌 수 있으므로 모름이다. 모름을 모두 살아
    // 있다고 쳐도 과반이 안 될 때만 잃음이다.
    let offline = vec![
        node(1, true, central(Leader, Leader)),
        node(2, false, central(Follower, Follower)),
        node(3, false, central(Follower, Follower)),
    ];
    assert_eq!(case(offline).0, None);
    let one_offline = vec![
        node(1, true, central(Leader, Leader)),
        node(2, true, central(Follower, Follower)),
        node(3, false, central(Follower, Follower)),
    ];
    assert_eq!(case(one_offline).0, Some(false));
    let lost_anyway = vec![
        node(1, true, central(Down, Down)),
        node(2, true, central(Candidate, Candidate)),
        node(3, false, central(Leader, Leader)),
    ];
    let (h, detail) = case(lost_anyway);
    assert_eq!(h, Some(true));
    assert!(
        detail.unwrap().contains("n3 unknown (node offline)"),
        "offline centrals are named as unknown"
    );
    // 과반이 따라도 리더가 없으면(선거 중) 잃음
    let electing = vec![
        node(1, true, central(Candidate, Leader)),
        node(2, true, central(Follower, Follower)),
        node(3, true, central(Follower, Follower)),
    ];
    let (h, detail) = case(electing);
    assert_eq!(h, Some(true));
    assert!(
        detail
            .unwrap()
            .starts_with("The OVN central quorum is lost: NB:")
    );
}

/// 롤링 재시작(2026-12-03 실험실): 중앙이 하나·둘인 클러스터에서 중앙 노드의 orbivisord를 다시 켜면 노드가 스스로
/// 오프라인으로 적고 다시 리스를 갱신할 때까지 오프라인이다. OVN 중앙(`orbivisor-ovn-nb`·`sb`)은 따로 돌아 정족수는
/// 그대로이므로 critical `sdn_quorum_lost`가 울리면 안 된다(모름 — 엔진은 단계를 그대로 둔다).
#[test]
fn a_restarting_central_node_is_unknown_not_lost() {
    let r = rule("sdn_quorum_lost");
    let one = sdn(&[1]);
    let nodes = vec![node(1, false, central(Leader, Leader)), node(2, true, None)];
    assert_eq!(
        holds(&evaluate(&r, &inputs(Some(&one), &nodes))),
        [("sdn".into(), None)]
    );
    let two = sdn(&[1, 2]);
    let nodes = vec![
        node(1, false, central(Leader, Leader)),
        node(2, true, central(Follower, Follower)),
    ];
    assert_eq!(
        holds(&evaluate(&r, &inputs(Some(&two), &nodes))),
        [("sdn".into(), None)]
    );
    // 온라인 중앙이 스스로 down이라 알리면 그것은 증거다.
    let nodes = vec![
        node(1, true, central(Down, Down)),
        node(2, true, central(Follower, Follower)),
    ];
    assert_eq!(
        holds(&evaluate(&r, &inputs(Some(&two), &nodes))),
        [("sdn".into(), Some(true))]
    );
}

/// SDN이 설정 전이거나 준비되지 않았으면 대상이 없다(모든 조건).
#[test]
fn nothing_before_the_sdn_is_ready() {
    let nodes = vec![node(1, false, central(Down, Down))];
    let mut s = sdn(&[1]);
    s.status.phase = SdnPhase::Bootstrapping;
    for kind in [
        "sdn_quorum_lost",
        "sdn_central_down",
        "sdn_chassis_down",
        "sdn_sync_failed",
        "sdn_physnet_not_ready",
    ] {
        assert!(evaluate(&rule(kind), &inputs(None, &nodes)).is_empty());
        assert!(evaluate(&rule(kind), &inputs(Some(&s), &nodes)).is_empty());
    }
}

/// 중앙 꺼짐: 오프라인, 보고 없음, NB·SB가 down·candidate. 노드 거르기를 따른다.
#[test]
fn central_down_per_node() {
    let s = sdn(&[1, 2, 3, 4]);
    let nodes = vec![
        node(1, true, central(Leader, Follower)),
        node(2, false, central(Follower, Follower)),
        node(3, true, central(Follower, Candidate)),
        node(4, true, None),
        node(5, true, central(Down, Down)), // 중앙이 아님
    ];
    let r = rule("sdn_central_down");
    let f = evaluate(&r, &inputs(Some(&s), &nodes));
    assert_eq!(
        holds(&f),
        [
            ("n1".into(), Some(false)),
            ("n2".into(), Some(true)),
            ("n3".into(), Some(true)),
            ("n4".into(), Some(true)),
        ]
    );
    assert_eq!(
        f[1].detail.as_deref(),
        Some("OVN central n2 is down: the node is offline")
    );
    assert_eq!(
        f[2].detail.as_deref(),
        Some("OVN central n3 is down: NB follower, SB candidate")
    );
    let mut only = r.clone();
    only.nodes = vec!["n3".into()];
    assert_eq!(
        holds(&evaluate(&only, &inputs(Some(&s), &nodes))),
        [("n3".into(), Some(true))]
    );
}

/// chassis 꺼짐: 구성한 노드만, 오프라인 노드는 모름
#[test]
fn chassis_down_per_node() {
    let s = sdn(&[1]);
    let with = |c: ChassisState| {
        Some(NodeSdn {
            chassis: c,
            ..NodeSdn::default()
        })
    };
    let nodes = vec![
        node(1, true, with(ChassisState::Ready)),
        node(2, true, with(ChassisState::Down)),
        node(3, true, with(ChassisState::Configuring)),
        node(4, false, with(ChassisState::Down)),
        node(5, true, with(ChassisState::Missing)),
        node(6, true, None),
    ];
    let f = evaluate(&rule("sdn_chassis_down"), &inputs(Some(&s), &nodes));
    assert_eq!(
        holds(&f),
        [
            ("n1".into(), Some(false)),
            ("n2".into(), Some(true)),
            ("n3".into(), Some(true)),
            ("n4".into(), None),
        ]
    );
    assert_eq!(
        f[1].detail.as_deref(),
        Some("OVN chassis n2 is down: ovn-controller is not running")
    );
}

fn provider(name: &str) -> Network {
    let spec = serde_json::from_value(json!({
        "sdn": {"provider": {"physnet": "ext"}},
        "subnets": [{"cidr": "203.0.113.0/24", "gateway": "203.0.113.1"}]
    }))
    .unwrap();
    Resource::new(name, spec)
}

fn router(n: u128, external: bool) -> Router {
    let spec = if external {
        json!({"external": {"network": "ext", "ips": ["203.0.113.50"]}})
    } else {
        json!({})
    };
    let mut r: Router = Resource::new(format!("r{n}"), serde_json::from_value(spec).unwrap());
    r.id = Uuid::from_u128(100 + n);
    r
}

fn gateway(n: u128, online: bool, priority: Option<u16>, ready: bool) -> Node {
    let mut node = node(
        n,
        online,
        Some(NodeSdn {
            chassis: ChassisState::Ready,
            physnets: vec![PhysnetState {
                name: "ext".into(),
                bridge: "vmbr1".into(),
                ready,
                error: (!ready).then(|| "no bridge vmbr1".into()),
            }],
            ..NodeSdn::default()
        }),
    );
    node.spec.sdn = Some(NodeSdnConfig {
        physnets: [("ext".to_string(), "vmbr1".to_string())].into(),
        gateway: priority,
    });
    node
}

/// 게이트웨이 없음: 후보가 없거나(우선순위 없음·physnet 준비 안 됨·유지보수) 모두 오프라인. 바깥 없는 라우터는 대상이 아님
#[test]
fn gateway_unavailable_per_router() {
    let s = sdn(&[1]);
    let networks = vec![provider("ext")];
    let routers = vec![router(1, true), router(2, false)];
    let run = |nodes: &[Node]| {
        let mut i = inputs(Some(&s), nodes);
        i.networks = &networks;
        i.routers = &routers;
        evaluate(&rule("sdn_gateway_unavailable"), &i)
    };
    let ok = vec![
        gateway(1, true, Some(200), true),
        gateway(2, true, None, true),
    ];
    assert_eq!(holds(&run(&ok)), [("r1".into(), Some(false))]);
    let none = vec![
        gateway(1, true, None, true),
        gateway(2, true, Some(100), false),
    ];
    let f = run(&none);
    assert_eq!(f[0].holds, Some(true));
    assert_eq!(
        f[0].detail.as_deref(),
        Some("Router r1 has no gateway to ext: no gateway node has physnet ext ready")
    );
    let offline = vec![
        gateway(1, false, Some(200), true),
        gateway(2, false, Some(100), true),
    ];
    let f = run(&offline);
    assert_eq!(f[0].holds, Some(true));
    assert!(
        f[0].detail
            .as_deref()
            .unwrap()
            .ends_with("all gateway candidates are offline (n1, n2)"),
        "{f:?}"
    );
}

fn observed(term: u64, at: i64, hosting: &[(u128, u128)]) -> SdnObservations {
    SdnObservations {
        term,
        at,
        hosting: hosting
            .iter()
            .map(|(r, n)| (Uuid::from_u128(100 + r), Uuid::from_u128(*n).to_string()))
            .collect(),
        monitors: Vec::new(),
    }
}

/// 게이트웨이 넘김(이벤트): 같은 임기의 앞 관찰과 견주어 바뀐 라우터만. 앞 관찰이 없거나 임기가 다르면 견주지 않는다.
#[test]
fn gateway_failover_compares_observations() {
    let s = sdn(&[1]);
    let nodes = vec![node(1, true, None), node(2, true, None)];
    let routers = vec![router(1, true), router(2, true)];
    let before = observed(7, NOW - 10_000, &[(1, 1), (2, 1)]);
    let after = observed(7, NOW - 1_000, &[(1, 2), (2, 1)]);
    let run = |obs: Option<&SdnObservations>, prev: Option<&SdnObservations>| {
        let mut i = inputs(Some(&s), &nodes);
        i.routers = &routers;
        i.observed = obs;
        i.previous = prev;
        evaluate(&rule("sdn_gateway_failover"), &i)
    };
    let f = run(Some(&after), Some(&before));
    assert_eq!(holds(&f), [("r1".into(), Some(true))]);
    assert_eq!(
        f[0].detail.as_deref(),
        Some("The gateway of router r1 moved from n1 to n2")
    );
    assert!(run(Some(&after), None).is_empty());
    let other_term = observed(6, NOW - 10_000, &[(1, 1)]);
    assert!(run(Some(&after), Some(&other_term)).is_empty());
    // 낡은 관찰은 쓰지 않는다.
    let old = observed(7, NOW - OBSERVATION_STALE_MS - 1, &[(1, 2)]);
    assert!(run(Some(&old), Some(&before)).is_empty());
}

/// 동기화 실패: 오류, 300초 넘게 낡음, 실패한 묶음 이름이 문구에, 잠금 표가 맞지 않는 온라인 노드
#[test]
fn sync_failed_reasons() {
    let r = rule("sdn_sync_failed");
    let run = |s: &Sdn, nodes: &[Node]| {
        let f = evaluate(&r, &inputs(Some(s), nodes));
        (f[0].holds, f[0].detail.clone())
    };
    let nodes = vec![node(1, true, central(Leader, Leader))];
    let mut s = sdn(&[1]);
    assert_eq!(run(&s, &nodes), (Some(false), None));
    s.status.sync.as_mut().unwrap().error = Some("NB unreachable".into());
    s.status.sync.as_mut().unwrap().failed = vec!["port-group web,ssh".into()];
    let (h, d) = run(&s, &nodes);
    assert_eq!(h, Some(true));
    assert_eq!(
        d.as_deref(),
        Some(
            "OVN sync is failing: the last sync failed: NB unreachable; failed batches: port-group web,ssh"
        )
    );
    let mut s = sdn(&[1]);
    s.status.sync.as_mut().unwrap().at = (NOW / 1000) as u64 - SYNC_STALE_SECS - 5;
    let (h, d) = run(&s, &nodes);
    assert_eq!(h, Some(true));
    assert!(d.unwrap().contains("no sync for 305 s"));
}

/// 잠금이 켜졌고 모든 중앙이 바뀐 뒤 어떤 온라인 노드의 허용 목록이 맞지 않으면 `sdn_sync_failed`. 중앙을 바꾸는 중이거나
/// 오프라인 노드는 보지 않는다.
#[test]
fn sync_failed_when_the_allow_list_is_not_applied() {
    let r = rule("sdn_sync_failed");
    let firewall = |ok: bool| {
        let mut s = central(Leader, Leader).unwrap();
        s.lockdown = Some(LockdownNodeState {
            firewall: ok,
            allowed: 3,
            error: (!ok).then(|| "nft failed".into()),
        });
        Some(s)
    };
    let mut s = sdn(&[1, 2]);
    s.spec.lockdown = true;
    s.status.lockdown = Some(LockdownState {
        applied: vec![Uuid::from_u128(1), Uuid::from_u128(2)],
        pending: false,
        error: None,
    });
    let nodes = vec![
        node(1, true, firewall(true)),
        node(2, true, firewall(false)),
    ];
    let f = evaluate(&r, &inputs(Some(&s), &nodes));
    assert_eq!(f[0].holds, Some(true));
    assert_eq!(
        f[0].detail.as_deref(),
        Some("OVN sync is failing: the OVN allow-list is not applied on n2 (nft failed)")
    );
    // 바꾸는 중
    let mut busy = s.clone();
    busy.status.lockdown.as_mut().unwrap().pending = true;
    assert_eq!(
        evaluate(&r, &inputs(Some(&busy), &nodes))[0].holds,
        Some(false)
    );
    let mut half = s.clone();
    half.status.lockdown.as_mut().unwrap().applied.pop();
    assert_eq!(
        evaluate(&r, &inputs(Some(&half), &nodes))[0].holds,
        Some(false)
    );
    // 오프라인 노드
    let nodes = vec![
        node(1, true, firewall(true)),
        node(2, false, firewall(false)),
    ];
    assert_eq!(
        evaluate(&r, &inputs(Some(&s), &nodes))[0].holds,
        Some(false)
    );
    // 잠금을 끄면 보지 않는다.
    let mut off = s.clone();
    off.spec.lockdown = false;
    let nodes = vec![
        node(1, true, firewall(true)),
        node(2, true, firewall(false)),
    ];
    assert_eq!(
        evaluate(&r, &inputs(Some(&off), &nodes))[0].holds,
        Some(false)
    );
}

/// physnet 준비 안 됨(옮기기 다리 포함): 까닭이 문구에, 오프라인은 모름, physnet이 없는 노드는 대상이 아님
#[test]
fn physnet_not_ready_per_node() {
    let s = sdn(&[1]);
    let mut bridge = node(
        3,
        true,
        Some(NodeSdn {
            chassis: ChassisState::Ready,
            physnets: vec![PhysnetState {
                name: "mig0123abcd".into(),
                bridge: "oplv100".into(),
                ready: false,
                error: None,
            }],
            ..NodeSdn::default()
        }),
    );
    bridge.spec.sdn = None;
    let nodes = vec![
        gateway(1, true, None, true),
        gateway(2, true, None, false),
        bridge,
        gateway(4, false, None, false),
        node(5, true, central(Leader, Leader)),
    ];
    let f = evaluate(&rule("sdn_physnet_not_ready"), &inputs(Some(&s), &nodes));
    assert_eq!(
        holds(&f),
        [
            ("n1".into(), Some(false)),
            ("n2".into(), Some(true)),
            ("n3".into(), Some(true)),
            ("n4".into(), None),
        ]
    );
    assert_eq!(
        f[1].detail.as_deref(),
        Some("physnets not ready on n2: ext (no bridge vmbr1)")
    );
    assert_eq!(
        f[2].detail.as_deref(),
        Some("physnets not ready on n3: mig0123abcd")
    );
}

/// LB 멤버 죽음: 건강 검사가 있는 NIC 멤버만, LB마다 하나, 관찰이 없으면 모름
#[test]
fn lb_member_down_per_load_balancer() {
    let s = sdn(&[1]);
    let vm_id = Uuid::from_u128(500);
    let mac = "52:54:00:00:00:01";
    let mut vm: Vm = Resource::new(
        "web1",
        serde_json::from_value(json!({"cpu": {"cores": 1}, "memory_mib": 128, "machine": "virt"}))
            .unwrap(),
    );
    vm.id = vm_id;
    let lb = |name: &str, health: bool| {
        let mut listener = json!({"protocol": "tcp", "port": 80, "members": [
            {"vm": vm_id, "mac": mac, "port": 8080},
            {"ip": "10.10.0.9", "port": 8080}
        ]});
        if health {
            listener["health"] = json!({});
        }
        let spec = serde_json::from_value(json!({
            "network": "t1", "vip": "10.10.0.50", "listeners": [listener]
        }))
        .unwrap();
        Resource::new(name, spec)
    };
    let lbs = vec![lb("web", true), lb("plain", false)];
    let vms = vec![vm];
    let lport = port_name(vm_id, mac.parse().unwrap());
    let obs = |status: &str| SdnObservations {
        term: 1,
        at: NOW,
        hosting: BTreeMap::new(),
        monitors: vec![MonitorObservation {
            logical_port: lport.clone(),
            port: 8080,
            protocol: String::new(),
            status: status.into(),
        }],
    };
    let run = |o: Option<&SdnObservations>| {
        let mut i = inputs(Some(&s), &[]);
        i.load_balancers = &lbs;
        i.vms = &vms;
        i.observed = o;
        evaluate(&rule("sdn_lb_member_down"), &i)
    };
    assert_eq!(holds(&run(None)), [("web".into(), None)]);
    assert_eq!(
        holds(&run(Some(&obs("online")))),
        [("web".into(), Some(false))]
    );
    let f = run(Some(&obs("offline")));
    assert_eq!(f[0].holds, Some(true));
    assert_eq!(f[0].subject.kind, SubjectKind::LoadBalancer);
    assert_eq!(
        f[0].detail.as_deref(),
        Some("Load balancer web has members down: web1:8080 (tcp/80) offline")
    );
    assert_eq!(run(Some(&obs("error")))[0].holds, Some(true));
}

/// 살아 있는 대상 없음: 리스너의 대상이 모두 죽었을 때만. 검사하지 못하는 주소 대상이 있으면 아니다.
#[test]
fn lb_no_members_needs_every_member_dead() {
    let s = sdn(&[1]);
    let (a, b) = (Uuid::from_u128(500), Uuid::from_u128(501));
    let mac = "52:54:00:00:00:01";
    let member = |vm: Uuid| json!({"vm": vm, "mac": mac, "port": 8080});
    let lb = |members: serde_json::Value| {
        let spec = serde_json::from_value(json!({
            "network": "t1", "vip": "10.10.0.50",
            "listeners": [{"protocol": "tcp", "port": 80, "health": {}, "members": members}]
        }))
        .unwrap();
        Resource::new("web", spec)
    };
    let monitor = |vm: Uuid, status: &str| MonitorObservation {
        logical_port: port_name(vm, mac.parse().unwrap()),
        port: 8080,
        protocol: "tcp".into(),
        status: status.into(),
    };
    let run = |members: serde_json::Value, status_b: Option<&str>| {
        let lbs = vec![lb(members)];
        let obs = SdnObservations {
            term: 1,
            at: NOW,
            hosting: BTreeMap::new(),
            monitors: [
                Some(monitor(a, "offline")),
                status_b.map(|st| monitor(b, st)),
            ]
            .into_iter()
            .flatten()
            .collect(),
        };
        let mut i = inputs(Some(&s), &[]);
        i.load_balancers = &lbs;
        i.observed = Some(&obs);
        let f = evaluate(&rule("sdn_lb_no_members"), &i).remove(0);
        (f.holds, f.detail)
    };
    let both = json!([member(a), member(b)]);
    assert_eq!(run(both.clone(), Some("online")).0, Some(false));
    assert_eq!(run(both.clone(), None).0, Some(false));
    let (holds, detail) = run(both, Some("error"));
    assert_eq!(holds, Some(true));
    assert_eq!(
        detail.as_deref(),
        Some("Load balancer web has no live members on tcp/80")
    );
    let with_address = json!([member(a), {"ip": "10.10.0.9", "port": 8080}]);
    assert_eq!(run(with_address, None).0, Some(false));
}

/// `proxy` 방식: 멤버의 건강과 5xx는 프록시들이 본 것을 쓴다. 한 프록시만 못 본 멤버는 살아 있다. 프록시가 답하지 않으면 모른다.
#[test]
fn members_behind_proxies_and_their_errors() {
    let s = sdn(&[1]);
    let spec = json!({
        "network": "t1", "vip": "10.10.0.50", "proxy": {},
        "listeners": [{
            "protocol": "tcp", "port": 80, "health": {},
            "members": [{"ip": "10.10.0.8", "port": 8080}, {"ip": "10.10.0.9", "port": 8080}],
            "http": {"rules": [{"hosts": ["a.test"], "members": [{"ip": "10.10.0.9", "port": 81}]}]}
        }]
    });
    let mut lb: LoadBalancer = Resource::new("web", serde_json::from_value(spec).unwrap());
    let (one_vm, other_vm) = (Uuid::from_u128(71), Uuid::from_u128(72));
    let vm = |id, mac: &str| json!({"vm": id, "mac": mac, "phase": "in-service", "since": 0});
    let state = json!({"serving": true, "failures": 0, "retry_at": 0,
        "vms": [vm(one_vm, "52:54:00:00:00:71"), vm(other_vm, "52:54:00:00:00:72")]});
    lb.status.proxy = Some(serde_json::from_value(state).unwrap());
    let mut obs = SdnObservations {
        term: 1,
        at: NOW,
        ..Default::default()
    };
    // 프록시 하나가 본 것: (끝자리, 멤버 포트, 규칙, 삶)과 답·5xx의 수
    let proxy = |vm, members: &[(u8, u16, Option<u32>, bool)], answers, errors| LbProxyTraffic {
        lb: lb.id,
        vm,
        whole: true,
        answers,
        errors,
        members: (members.iter())
            .map(
                |&(last, member_port, rule, up)| crate::metrics::LbMemberRate {
                    protocol: crate::load_balancer::LbProtocol::Tcp,
                    port: 80,
                    rule,
                    ip: [10, 10, 0, last].into(),
                    member_port,
                    up: Some(up),
                    new: 0.0,
                    open: 0.0,
                    bytes_in: 0.0,
                    bytes_out: 0.0,
                },
            )
            .collect(),
    };
    let run_with = |obs: &SdnObservations, condition, seen: Option<&[LbProxyTraffic]>| {
        let lbs = [lb.clone()];
        let mut i = inputs(Some(&s), &[]);
        i.load_balancers = &lbs;
        i.lb_proxies = seen;
        i.observed = Some(obs);
        let mut r = rule("sdn_lb_member_down");
        r.condition = condition;
        let f = evaluate(&r, &i).remove(0);
        (f.holds, f.detail.unwrap_or_default())
    };
    let quiet = obs.clone();
    let run = |condition, seen: Option<&[LbProxyTraffic]>| run_with(&quiet, condition, seen);
    let errors = || AlertCondition::SdnLbServerErrors { percent: 5 };
    for c in [
        AlertCondition::SdnLbMemberDown,
        AlertCondition::SdnLbNoMembers,
        errors(),
    ] {
        assert_eq!(run(c.clone(), None).0, None, "{c:?}");
        assert_eq!(run(c.clone(), Some(&[])).0, None, "{c:?}");
    }
    let one = proxy(
        one_vm,
        &[
            (8, 8080, None, false),
            (9, 8080, None, true),
            (9, 81, Some(1), false),
        ],
        100,
        4,
    );
    let other = proxy(
        other_vm,
        &[
            (8, 8080, None, false),
            (9, 8080, None, false),
            (9, 81, Some(1), true),
        ],
        100,
        5,
    );
    let both = [one.clone(), other];
    let (down, none) = (
        || AlertCondition::SdnLbMemberDown,
        || AlertCondition::SdnLbNoMembers,
    );
    assert_eq!(
        run(down(), Some(&both)),
        (
            Some(true),
            "Load balancer web has members down: 10.10.0.8:8080 (tcp/80) offline".into()
        )
    );
    assert_eq!(run(none(), Some(&both)).0, Some(false));
    // 프록시 하나가 답하지 않으면 그 프록시에는 닿는 멤버일 수 있다.
    assert_eq!(run(down(), Some(&both[..1])).0, None);
    assert_eq!(run(none(), Some(&both[..1])).0, None);
    let dead = |vm| proxy(vm, &[(8, 8080, None, true), (9, 81, Some(1), false)], 0, 0);
    assert_eq!(
        run(none(), Some(&[dead(one_vm), dead(other_vm)])).1,
        "Load balancer web has no live members on tcp/80 rule 1"
    );
    let up = [
        (8, 8080, None, true),
        (9, 8080, None, true),
        (9, 81, Some(1), true),
    ];
    let up = proxy(one_vm, &up, 0, 0);
    assert_eq!(run(down(), Some(std::slice::from_ref(&up))).0, Some(false));

    // 200개 가운데 9개는 5%가 안 된다. 못 본 프록시가 있으면 낮다고 정하지 않는다.
    assert_eq!(run(errors(), Some(&both)).0, Some(false));
    assert_eq!(run(errors(), Some(&both[..1])).0, None);
    assert_eq!(
        run(errors(), Some(&[proxy(one_vm, &[], 200, 10)])),
        (
            Some(true),
            "Load balancer web answered 10 of 200 requests with a 5xx error in the last 5 minutes"
                .into()
        )
    );
    // 답이 적으면 보지 않는다. 5분을 다 보기 전이면 모른다.
    let mut few = [proxy(one_vm, &[], 19, 19), proxy(other_vm, &[], 0, 0)];
    assert_eq!(run(errors(), Some(&few)).0, Some(false));
    few[1].whole = false;
    assert_eq!(run(errors(), Some(&few)).0, None);

    // 프록시가 모두 멈추면 답은 없고 OVN만 안다.
    let offline = |vm, mac: &str| MonitorObservation {
        logical_port: port_name(vm, mac.parse().unwrap()),
        protocol: "tcp".into(),
        port: 80,
        status: "offline".into(),
    };
    obs.monitors = vec![
        offline(one_vm, "52:54:00:00:00:71"),
        offline(other_vm, "52:54:00:00:00:72"),
    ];
    assert_eq!(
        run_with(&obs, none(), Some(&[])),
        (
            Some(true),
            "Load balancer web has no live members on tcp/80".into()
        )
    );
}

/// 인증서 만료: 기한 안의 것이 붙은 부하 분산기에만 하나. TLS가 없으면 대상이 아니다.
#[test]
fn lb_certificates_near_their_end_hold() {
    let s = sdn(&[1]);
    let certs: Vec<LbCertExpiry> = [("old.test", -1), ("soon.test", 13), ("later.test", 14)]
        .into_iter()
        .enumerate()
        .map(|(i, (domain, days))| LbCertExpiry {
            certificate: LbCertRef::Uploaded(Uuid::from_u128(i as u128)),
            domain: domain.into(),
            not_after: NOW / 1000 + days * 86_400,
        })
        .collect();
    let lb = |name: &str, used: &[u128]| -> LoadBalancer {
        let used: Vec<_> = used
            .iter()
            .map(|i| json!({ "uploaded": Uuid::from_u128(*i) }))
            .collect();
        let mut listener = json!({ "protocol": "tcp", "port": 443 });
        if !used.is_empty() {
            listener["tls"] = json!({ "certificates": used });
        }
        let spec = json!({ "network": "n", "listeners": [listener] });
        Resource::new(name, serde_json::from_value(spec).unwrap())
    };
    // 9는 아직 받지 않은 인증서다.
    let lbs = [lb("plain", &[]), lb("fine", &[2, 9]), lb("due", &[0, 1, 2])];
    let mut i = inputs(Some(&s), &[]);
    i.load_balancers = &lbs;
    i.lb_certificates = &certs;
    let mut r = rule("sdn_lb_autoscale_max");
    r.condition = AlertCondition::SdnLbCertificateExpiring { days: 14 };
    let f = evaluate(&r, &i);
    assert_eq!(
        holds(&f),
        [("fine".into(), Some(false)), ("due".into(), Some(true))]
    );
    assert_eq!(
        f[1].detail.as_deref(),
        Some(
            "Certificates of load balancer due: old.test has expired, soon.test expires in 13 day(s)"
        )
    );
}

/// 기본 안전 규칙이 맡는 권하는 규칙: 묶음에 있고, 기본 규칙도 있으며 조건·심각도·지속 시간이 같다.
#[test]
fn covered_rules_match_their_default_rule() {
    let defaults = super::super::default_safety_rules();
    let rules = default_rules(&[]);
    assert!(!COVERED_BY_DEFAULT.is_empty());
    for (name, default) in COVERED_BY_DEFAULT {
        let mine = &rules.iter().find(|(n, _)| n == name).unwrap().1;
        let theirs = &defaults.iter().find(|(n, _)| n == default).unwrap().1;
        assert_eq!(mine.condition, theirs.condition, "{name}");
        assert_eq!(
            (mine.severity, mine.for_secs),
            (theirs.severity, theirs.for_secs),
            "{name}"
        );
    }
}

/// 권하는 묶음(§11): 열두 조건, 이름·심각도·지속 시간, 모두 검증을 지난다.
#[test]
fn default_rules_cover_every_condition() {
    let rules = default_rules(&["ops".into()]);
    assert_eq!(rules.len(), 12);
    let mut kinds = BTreeSet::new();
    for (name, spec) in &rules {
        spec.validate().unwrap();
        assert!(spec.condition.is_sdn());
        assert_eq!(*name, spec.condition.kind().replace('_', "-"));
        kinds.insert(spec.condition.kind());
    }
    assert_eq!(kinds.len(), 12);
    let find = |n: &str| rules.iter().find(|(name, _)| *name == n).unwrap().1.clone();
    assert_eq!(
        (
            find("sdn-quorum-lost").severity,
            find("sdn-quorum-lost").for_secs
        ),
        (Severity::Critical, 0)
    );
    assert_eq!(find("sdn-gateway-unavailable").for_secs, 30);
    assert_eq!(find("sdn-gateway-failover").severity, Severity::Info);
    assert_eq!(find("sdn-sync-failed").for_secs, 120);
    assert_eq!(find("sdn-lb-member-down").for_secs, 30);
}

/// 자동 관리 실패(계획 92): 자동 관리가 없으면 대상이 없고, 둘째 실패·멈춤이면 참, 첫 실패는 거짓, 오프라인 노드는 모름. 첫
/// 세우기 중(준비 전)에도 본다. 지운 노드의 기록은 대상이 아니다.
#[test]
fn auto_failed_per_node() {
    use crate::sdn::{AutoNodeState, AutoRole, SdnAuto, SdnAutoState};
    let rec = |role, attempts, blocked: bool| AutoNodeState {
        role,
        task: None,
        attempts,
        last_error: Some("apt-get update failed".into()),
        last_code: Some("package_install_failed".into()),
        next_at: (!blocked).then_some((NOW / 1000) as u64 + 600),
        blocked,
        blocked_on: None,
    };
    let mut s = sdn(&[]);
    s.status.phase = SdnPhase::Bootstrapping;
    let mut state = SdnAutoState::default();
    state
        .nodes
        .insert(Uuid::from_u128(1), rec(AutoRole::Init, 2, false));
    state
        .nodes
        .insert(Uuid::from_u128(2), rec(AutoRole::Chassis, 1, false));
    state
        .nodes
        .insert(Uuid::from_u128(3), rec(AutoRole::Chassis, 1, true));
    state
        .nodes
        .insert(Uuid::from_u128(4), rec(AutoRole::Chassis, 5, false));
    state
        .nodes
        .insert(Uuid::from_u128(9), rec(AutoRole::Chassis, 5, false));
    s.status.auto = Some(state);
    let nodes = vec![
        node(1, true, None),
        node(2, true, None),
        node(3, true, None),
        node(4, false, None),
    ];
    let r = rule("sdn_auto_failed");
    // 손 관리(auto 없음)면 기록이 남아도 대상이 없다.
    assert!(evaluate(&r, &inputs(Some(&s), &nodes)).is_empty());
    assert!(evaluate(&r, &inputs(None, &nodes)).is_empty());
    s.spec.auto = Some(SdnAuto::default());
    let f = evaluate(&r, &inputs(Some(&s), &nodes));
    assert_eq!(
        holds(&f),
        [
            ("n1".into(), Some(true)),
            ("n2".into(), Some(false)),
            ("n3".into(), Some(true)),
            ("n4".into(), None),
        ]
    );
    assert_eq!(f[0].subject.kind, SubjectKind::Node);
    assert_eq!(
        f[0].detail.as_deref(),
        Some(
            "SDN (OVN) automatic setup on n1 keeps failing (attempt 2, next try in 10m): apt-get update failed"
        )
    );
    assert_eq!(
        f[2].detail.as_deref(),
        Some(
            "SDN (OVN) automatic setup on n3 stopped: apt-get update failed; fix it and run `orbivisorctl sdn chassis install n3`"
        )
    );
    // 노드 거르기
    let mut r = r;
    r.nodes = vec!["n3".into()];
    assert_eq!(
        holds(&evaluate(&r, &inputs(Some(&s), &nodes))),
        [("n3".into(), Some(true))]
    );
}
