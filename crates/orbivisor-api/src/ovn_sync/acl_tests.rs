//! 계획 66 §11 SDN NIC 보안 그룹 → OVN Port_Group·ACL: match 글, 그룹 목록마다 Port_Group, 우선순위 띠, 가짜 NB 적용,
//! 실패하면 닫히는 트랜잭션 순서(§11.3), 다시 맞추면 연산 0개, 규모.

use std::time::{Duration, Instant};

use orbivisor_driver::ovn::NB_DB;
use orbivisor_driver::ovn::ovsdb::parse_uuids;
use orbivisor_types::flow_watch::{LogPolicy, NicRef};
use orbivisor_types::network::Network;
use orbivisor_types::resource::Resource;
use orbivisor_types::security_group::{SecurityGroup, nic_policy};
use orbivisor_types::vm::Vm;
use serde_json::{Value, json};

use super::acl::*;
use super::nb::*;
use super::tests::{Nb, TAG, vm_on};

fn group(name: &str, rules: Value) -> SecurityGroup {
    Resource::new(
        name,
        serde_json::from_value(json!({ "rules": rules })).unwrap(),
    )
}

fn rule(v: Value) -> orbivisor_types::security_group::Rule {
    serde_json::from_value(v).unwrap()
}

fn tenant() -> Network {
    Resource::new(
        "tenant",
        serde_json::from_value(json!({"sdn": {}, "subnets": [{"cidr": "10.0.0.0/24"}]})).unwrap(),
    )
}

/// `tenant` 네트워크의 NIC 하나(MAC 끝 `n`, 주소 10.0.0.`n`)와 그룹 `groups`인 VM
fn vm(name: &str, n: u8, groups: &[&str]) -> Vm {
    vm_on(
        name,
        json!([{ "network": "tenant", "model": "virtio", "mac": format!("52:54:00:00:00:{n:02x}"),
                 "ips": [format!("10.0.0.{n}")], "security_groups": groups }]),
    )
}

fn want(vms: &[Vm], groups: &[SecurityGroup]) -> NbState {
    desired_all(&[tenant()], vms, &[], &[], &[], groups, TAG)
}

fn port_of<'a>(w: &'a NbState, vm: &Vm) -> &'a PortRow {
    w.switches
        .iter()
        .flat_map(|s| &s.ports)
        .find(|p| p.external_ids.get(VM_KEY) == Some(&vm.id.to_string()))
        .unwrap()
}

#[test]
fn rules_become_ovn_matches() {
    let m = |v: Value| acl_match(&rule(v), "pg", None);
    assert_eq!(
        m(json!({"direction": "in", "action": "accept"})),
        "outport == @pg && ip"
    );
    assert_eq!(
        m(json!({"direction": "out", "action": "drop"})),
        "inport == @pg && ip"
    );
    assert_eq!(
        m(
            json!({"direction": "in", "action": "accept", "protocol": "tcp", "ports": "22", "remote": "10.1.0.0/16"})
        ),
        "outport == @pg && ip4.src == 10.1.0.0/16 && tcp && tcp.dst == 22"
    );
    assert_eq!(
        m(
            json!({"direction": "out", "action": "accept", "protocol": "udp", "ports": "8000-8080", "remote": "2001:db8::/32"})
        ),
        "inport == @pg && ip6.dst == 2001:db8::/32 && udp && udp.dst >= 8000 && udp.dst <= 8080"
    );
    assert_eq!(
        m(json!({"direction": "in", "action": "accept", "protocol": "icmp"})),
        "outport == @pg && icmp4"
    );
    assert_eq!(
        m(json!({"direction": "in", "action": "accept", "protocol": "icmpv6", "remote": "::/0"})),
        "outport == @pg && ip6 && icmp6"
    );
    assert_eq!(
        m(json!({"direction": "in", "action": "drop", "remote": "0.0.0.0/0"})),
        "outport == @pg && ip4"
    );
    assert_eq!(
        m(json!({"direction": "in", "action": "drop", "remote": "192.0.2.7"})),
        "outport == @pg && ip4.src == 192.0.2.7/32"
    );

    // 계획 89: 원격 그룹은 주소 집합 둘(icmp는 IPv4, icmpv6은 IPv6 것만)
    let g = |v: Value| acl_match(&rule(v), "pg", Some("opl_t_sg_x"));
    assert_eq!(
        g(
            json!({"direction": "in", "action": "accept", "protocol": "tcp", "ports": "5432", "remote_group": "app"})
        ),
        "outport == @pg && (ip4.src == $opl_t_sg_x_ip4 || ip6.src == $opl_t_sg_x_ip6) && tcp && tcp.dst == 5432"
    );
    assert_eq!(
        g(json!({"direction": "out", "action": "accept", "remote_group": "app"})),
        "inport == @pg && (ip4.dst == $opl_t_sg_x_ip4 || ip6.dst == $opl_t_sg_x_ip6)"
    );
    assert_eq!(
        g(
            json!({"direction": "in", "action": "accept", "protocol": "icmp", "remote_group": "app"})
        ),
        "outport == @pg && ip4.src == $opl_t_sg_x_ip4 && icmp4"
    );
    assert_eq!(
        g(
            json!({"direction": "in", "action": "accept", "protocol": "icmpv6", "remote_group": "app"})
        ),
        "outport == @pg && ip6.src == $opl_t_sg_x_ip6 && icmp6"
    );
}

/// 계획 89 §7.2: 기록만 그룹의 drop은 `allow-related`(막지 않음), 들어오기 기본 막기는 NIC 그룹이 모두 기록만일 때만
/// 통과. 기록 칸은 관측 Port_Group에만 있다(계획 89-4 — 기록만 그룹의 NIC는 `observed_nics`가 늘 `denied`로 관측한다):
/// 기록하는 허용은 `ct.new` 짝, 막음은 한 행. 집행 그룹의 행은 그대로.
#[test]
fn audit_groups_become_logged_allow_acls() {
    let mut audit = group(
        "audit",
        json!([{"direction": "in", "action": "drop", "protocol": "tcp", "ports": "22"},
               {"direction": "in", "action": "accept", "protocol": "tcp", "ports": "80"}]),
    );
    audit.spec.mode = orbivisor_types::security_group::SecurityGroupMode::Audit;
    let enforce = group(
        "enforce",
        json!([{"direction": "in", "action": "drop", "protocol": "tcp", "ports": "23"}]),
    );
    let groups = vec![audit.clone(), enforce.clone()];
    let a = vm("a", 2, &["audit"]);
    let b = vm("b", 3, &["audit", "enforce"]);
    let vms = [a.clone(), b.clone()];
    let h = &orbivisor_types::flow::group_prefix(audit.id);
    type Rows = Vec<(i64, String, bool, Option<String>)>;
    let rows = |w: &NbState, v: &Vm| -> Rows {
        let name = port_of(w, v).port_group.clone().unwrap();
        let g = w.port_groups.iter().find(|g| g.name == name).unwrap();
        g.acls
            .iter()
            .map(|r| {
                (
                    r.priority,
                    r.action.clone(),
                    r.matches.starts_with("ct.new && "),
                    r.log.clone(),
                )
            })
            .collect()
    };
    // 관측하지 않으면(계획 89-1 단독): 막지 않지만 기록하지 않는다.
    let plain = want(&vms, &groups);
    assert_eq!(
        rows(&plain, &a),
        [
            (32767, "allow-related".into(), false, None),
            (32000, "allow-related".into(), false, None),
            (31999, "allow-related".into(), false, None),
            (1000, "allow-related".into(), false, None),
            (1000, "allow-related".into(), false, None),
        ]
    );
    assert!(plain.meters.is_empty());
    // OvnSync가 넘기는 관측: 기록만 그룹의 NIC는 막힌 것만
    let observed = orbivisor_types::flow_watch::observed_nics(
        &[],
        &orbivisor_types::flow_watch::World {
            vms: &vms,
            folders: &[],
            networks: &[tenant()],
            groups: &groups,
        },
        &|g| g.spec.mode == orbivisor_types::security_group::SecurityGroupMode::Audit,
        0,
    );
    assert_eq!(observed.len(), 2);
    let w = observe(&vms, &groups, &observed);
    // 모두 기록만
    assert_eq!(
        rows(&w, &a),
        [
            (32767, "allow-related".into(), false, None),
            (
                32000,
                "allow-related".into(),
                true,
                Some(format!("ov1:w:{h}.0"))
            ),
            (31999, "allow-related".into(), false, None),
            (31998, "allow-related".into(), false, None),
            (
                1000,
                "allow-related".into(),
                true,
                Some("ov1:w:default-in".into())
            ),
            (999, "allow-related".into(), false, None),
            (1000, "allow-related".into(), false, None),
        ]
    );
    // 섞임: 기록만 그룹의 drop은 막힐 뻔함, 집행 그룹의 drop과 기본 막기는 막음(한 행)
    assert_eq!(
        rows(&w, &b),
        [
            (32767, "allow-related".into(), false, None),
            (
                32000,
                "allow-related".into(),
                true,
                Some(format!("ov1:w:{h}.0"))
            ),
            (31999, "allow-related".into(), false, None),
            (31998, "allow-related".into(), false, None),
            (
                31996,
                "drop".into(),
                false,
                Some(format!(
                    "ov1:d:{}.0",
                    orbivisor_types::flow::group_prefix(enforce.id)
                ))
            ),
            (1000, "drop".into(), false, Some("ov1:d:default-in".into())),
            (1000, "allow-related".into(), false, None),
        ]
    );
    let pb = port_of(&w, &b).port_group.clone().unwrap();
    let g = w.port_groups.iter().find(|g| g.name == pb).unwrap();
    assert_eq!(
        g.acls[1].external_ids[RULE_KEY], "0",
        "the rule place stays"
    );
    assert_eq!(g.acls[2].external_ids, g.acls[1].external_ids, "the twin");
    assert_eq!(g.external_ids[OBSERVE_KEY], "denied");
}

fn observe(
    vms: &[Vm],
    groups: &[SecurityGroup],
    observed: &std::collections::BTreeMap<NicRef, LogPolicy>,
) -> NbState {
    desired_observed(&[tenant()], vms, &[], &[], &[], groups, &[], observed, TAG)
}

fn nic(v: &Vm) -> NicRef {
    NicRef { vm: v.id, index: 0 }
}

const BOTH: LogPolicy = LogPolicy {
    allowed: true,
    denied: true,
};

/// 계획 89-4: 관측 NIC는 같은 그룹 목록이라도 따로 된 Port_Group에 들고 그 ACL만 기록한다 — 허용은 `ct.new && (…)`에
/// 기록 + 기록 없는 짝(맺은 연결의 패킷마다 줄이 나지 않게), 막음은 한 행, 모두 미터 `opl_<태그>_flowlog`. 관측 아닌
/// NIC의 Port_Group과 포트는 관측이 없을 때와 바이트까지 같다.
#[test]
fn observed_nics_get_their_own_logged_port_group() {
    let web = group(
        "web",
        json!([{"direction": "in", "action": "accept", "protocol": "tcp", "ports": "80"},
               {"direction": "in", "action": "drop", "protocol": "tcp", "ports": "22"}]),
    );
    let groups = [web.clone()];
    let a = vm("a", 2, &["web"]);
    let c = vm("c", 4, &["web"]);
    let vms = [a.clone(), c.clone()];
    let plain = want(&vms, &groups);
    let w = observe(&vms, &groups, &[(nic(&a), BOTH)].into());
    let pa = port_of(&w, &a).port_group.clone().unwrap();
    let pc = port_of(&w, &c).port_group.clone().unwrap();
    assert_ne!(pa, pc);
    assert_eq!(
        pa,
        port_group_name(TAG, &format!("{},observe=allowed,denied", web.id))
    );
    // 관측 아닌 NIC: 같은 Port_Group·같은 포트
    assert_eq!(port_of(&plain, &c), port_of(&w, &c));
    let plain_pc = plain.port_groups.iter().find(|g| g.name == pc).unwrap();
    assert_eq!(w.port_groups.iter().find(|g| g.name == pc), Some(plain_pc));
    assert!(
        plain_pc
            .acls
            .iter()
            .all(|r| r.log.is_none() && r.meter.is_none())
    );

    let g = w.port_groups.iter().find(|g| g.name == pa).unwrap();
    assert_eq!(g.external_ids[SG_LIST_KEY], "web");
    assert_eq!(g.external_ids[OBSERVE_KEY], "allowed,denied");
    let h = orbivisor_types::flow::group_prefix(web.id);
    let meter = format!("opl_{TAG}_flowlog");
    let at = |m: &str| m.replace("PG", &pa);
    let rows: Vec<AclRow> = g.acls.clone();
    let row = |priority,
               direction: &str,
               matches: &str,
               action: &str,
               rule: &str,
               log: Option<String>| AclRow {
        priority,
        direction: direction.into(),
        matches: at(matches),
        action: action.into(),
        external_ids: {
            let mut m: std::collections::BTreeMap<String, String> = [
                (CLUSTER_KEY.to_string(), TAG.to_string()),
                (RULE_KEY.to_string(), rule.to_string()),
            ]
            .into();
            if rule == "0" || rule == "1" {
                m.insert(SG_KEY.into(), web.id.to_string());
            }
            m
        },
        meter: log.as_ref().map(|_| meter.clone()),
        log,
    };
    assert_eq!(
        rows,
        [
            row(
                32767,
                "to-lport",
                "outport == @PG && udp && ((udp.src == 67 && udp.dst == 68) || (udp.src == 547 && udp.dst == 546))",
                "allow-related",
                "dhcp",
                None
            ),
            row(
                32000,
                "to-lport",
                "ct.new && (outport == @PG && tcp && tcp.dst == 80)",
                "allow-related",
                "0",
                Some(format!("ov1:a:{h}.0"))
            ),
            row(
                31999,
                "to-lport",
                "outport == @PG && tcp && tcp.dst == 80",
                "allow-related",
                "0",
                None
            ),
            row(
                31998,
                "to-lport",
                "outport == @PG && tcp && tcp.dst == 22",
                "drop",
                "1",
                Some(format!("ov1:d:{h}.1"))
            ),
            row(
                1000,
                "to-lport",
                "outport == @PG && ip",
                "drop",
                "default-in",
                Some("ov1:d:default-in".into())
            ),
            row(
                1000,
                "from-lport",
                "ct.new && (inport == @PG && ip)",
                "allow-related",
                "default-out",
                Some("ov1:a:default-out".into())
            ),
            row(
                999,
                "from-lport",
                "inport == @PG && ip",
                "allow-related",
                "default-out",
                None
            ),
        ]
    );
    assert_eq!(
        w.meters,
        [MeterRow {
            name: meter.clone(),
            rate: 200,
            burst: 100,
            external_ids: [(CLUSTER_KEY.to_string(), TAG.to_string())].into(),
        }]
    );

    // 막힌 것만(적용 뒤 지켜보기): 허용은 기록하지 않아 짝도 없다 — 다른 Port_Group
    let w = observe(
        &vms,
        &groups,
        &[(
            nic(&a),
            LogPolicy {
                allowed: false,
                denied: true,
            },
        )]
        .into(),
    );
    let pd = port_of(&w, &a).port_group.clone().unwrap();
    assert_ne!(pd, pa);
    let g = w.port_groups.iter().find(|g| g.name == pd).unwrap();
    let logged: Vec<(i64, Option<&str>)> = g
        .acls
        .iter()
        .map(|r| (r.priority, r.log.as_deref()))
        .collect();
    let deny = format!("ov1:d:{h}.1");
    assert_eq!(
        logged,
        [
            (32767, None),
            (32000, None),
            (31998, Some(deny.as_str())),
            (1000, Some("ov1:d:default-in")),
            (1000, None)
        ]
    );
}

/// 그룹 없는 관측 NIC는 "관측만" Port_Group(모두 통과, `ov1:o:observe`), 막힌 것만 기록하는 관측이면 Port_Group 없이 그대로.
/// 관측이 없으면 미터도 없다.
#[test]
fn groupless_observed_nics_only_observe() {
    let a = vm("a", 2, &[]);
    let b = vm("b", 3, &[]);
    let vms = [a.clone(), b.clone()];
    let w = observe(
        &vms,
        &[],
        &[
            (nic(&a), BOTH),
            (
                nic(&b),
                LogPolicy {
                    allowed: false,
                    denied: true,
                },
            ),
        ]
        .into(),
    );
    assert_eq!(port_of(&w, &b).port_group, None);
    let pa = port_of(&w, &a).port_group.clone().unwrap();
    assert_eq!(pa, port_group_name(TAG, OBSERVE_ONLY_KEY));
    assert_eq!(w.port_groups.len(), 1);
    let g = &w.port_groups[0];
    let rows: Vec<(i64, &str, &str, &str, Option<&str>)> = g
        .acls
        .iter()
        .map(|r| {
            (
                r.priority,
                r.direction.as_str(),
                r.matches.as_str(),
                r.action.as_str(),
                r.log.as_deref(),
            )
        })
        .collect();
    let m = |s: &str| s.replace("PG", &pa);
    assert_eq!(
        rows,
        [
            (
                1000,
                "to-lport",
                m("ct.new && (outport == @PG && ip)").as_str(),
                "allow-related",
                Some("ov1:o:observe")
            ),
            (
                999,
                "to-lport",
                m("outport == @PG && ip").as_str(),
                "allow-related",
                None
            ),
            (
                1000,
                "from-lport",
                m("ct.new && (inport == @PG && ip)").as_str(),
                "allow-related",
                Some("ov1:o:observe")
            ),
            (
                999,
                "from-lport",
                m("inport == @PG && ip").as_str(),
                "allow-related",
                None
            ),
        ]
    );
    assert_eq!(w.meters.len(), 1);
    // 관측 없음 = 계획 89 전
    let net = tenant();
    let none = desired_observed(
        std::slice::from_ref(&net),
        &vms,
        &[],
        &[],
        &[],
        &[],
        &[],
        &Default::default(),
        TAG,
    );
    assert_eq!(none, desired_all(&[net], &vms, &[], &[], &[], &[], TAG));
    assert!(none.port_groups.is_empty() && none.meters.is_empty());
}

/// 가짜 NB: 미터 묶음이 Port_Group보다 먼저 가고, 기록 칸·미터가 NB에 남으며, 다시 맞추면 연산 0개. 관측을 끄면 포트가
/// 원래 Port_Group으로 돌아가고 관측 Port_Group은 지워지며, 미터는 가리키는 ACL이 없어진 다음 차례에 지운다.
#[tokio::test]
async fn observation_reaches_the_nb_and_goes_away() {
    let nb = Nb::new().await;
    let web = group(
        "web",
        json!([{"direction": "in", "action": "accept", "protocol": "tcp", "ports": "80"}]),
    );
    let groups = [web];
    let a = vm("a", 2, &["web"]);
    let vms = [a.clone()];
    let plain = want(&vms, &groups);
    nb.sync(&plain, "1:1").await;
    assert!(plan(&plain, &nb.read().await).is_empty());

    let w = observe(&vms, &groups, &[(nic(&a), BOTH)].into());
    let batches = plan(&w, &nb.read().await);
    assert_eq!(batches[0].key, "Meter", "{batches:?}");
    // 미터가 없으면 기록 Port_Group 묶음은 가지 않는다(상한 없는 기록을 두지 않음)
    let pg_batch = &batches[1];
    assert_eq!(pg_batch.ops[0]["op"], "wait");
    let r = nb.client.transact(NB_DB, pg_batch.ops.clone()).await;
    assert!(
        r.as_ref()
            .map_or(true, |v| v.iter().any(|x| x.get("error").is_some())),
        "{r:?}"
    );
    assert!(nb.rows("Meter").is_empty());
    nb.sync(&w, "1:2").await;
    assert!(plan(&w, &nb.read().await).is_empty());
    let meters = nb.rows("Meter");
    assert_eq!(meters.len(), 1);
    assert_eq!(meters[0]["name"], json!(format!("opl_{TAG}_flowlog")));
    assert_eq!(meters[0]["unit"], json!("pktps"));
    let bands = nb.rows("Meter_Band");
    assert_eq!(
        (bands[0]["rate"].clone(), bands[0]["burst_size"].clone()),
        (json!(200), json!(100))
    );
    let logged: Vec<_> = nb
        .rows("ACL")
        .into_iter()
        .filter(|r| r["log"] == json!(true))
        .collect();
    assert_eq!(
        logged.len(),
        3,
        "allow 80, default-in, default-out: {logged:?}"
    );
    assert!(logged.iter().all(
        |r| r["meter"] == json!(format!("opl_{TAG}_flowlog")) && r["severity"] == json!("info")
    ));

    // 관측 끝
    nb.sync(&plain, "1:3").await;
    assert_eq!(
        nb.rows("Meter").len(),
        1,
        "an ACL still pointed at it when read"
    );
    let batches = plan(&plain, &nb.read().await);
    let keys: Vec<&str> = batches.iter().map(|b| b.key.as_str()).collect();
    assert_eq!(keys, ["Meter"]);
    nb.sync(&plain, "1:4").await;
    assert!(nb.rows("Meter").is_empty());
    assert!(nb.rows("Meter_Band").is_empty());
    assert!(!nb.rows("ACL").iter().any(|r| r["log"] == json!(true)));
    assert_eq!(nb.rows("Port_Group").len(), 1);
    assert!(plan(&plain, &nb.read().await).is_empty());
}

/// 계획 89 §7.1: 원격 그룹 규칙은 그 그룹의 Address_Set 둘을 가리키고, 집합은 구성원 SDN NIC의 주소다. 가짜 NB에서
/// 주소 집합 묶음이 Port_Group보다 먼저 가고, 구성원만 바뀌면 주소 집합만 바뀌며, 가리키는 규칙이 없어지면 지운다.
/// 원격 그룹을 쓰지 않는 클러스터는 주소 집합도, 기록 칸도 없다.
#[tokio::test]
async fn remote_groups_become_address_sets() {
    let nb = Nb::new().await;
    let app = group("app", json!([]));
    let db = group(
        "db",
        json!([{"direction": "in", "action": "accept", "protocol": "tcp", "ports": "5432", "remote_group": "app"}]),
    );
    let mut groups = vec![app.clone(), db.clone()];
    let a = vm("a", 2, &["app"]);
    let mut c = vm("c", 4, &[]);
    let d = vm("d", 3, &["db"]);
    let base = address_set_base(TAG, app.id);
    let w = want(&[a.clone(), c.clone(), d.clone()], &groups);
    assert_eq!(
        w.address_sets,
        vec![
            AddressSetRow {
                name: format!("{base}_ip4"),
                addresses: vec!["10.0.0.2".into()],
                external_ids: [
                    (CLUSTER_KEY.to_string(), TAG.to_string()),
                    (SG_KEY.to_string(), app.id.to_string())
                ]
                .into(),
            },
            AddressSetRow {
                name: format!("{base}_ip6"),
                addresses: vec![],
                external_ids: [
                    (CLUSTER_KEY.to_string(), TAG.to_string()),
                    (SG_KEY.to_string(), app.id.to_string())
                ]
                .into(),
            },
        ]
    );
    let pd = port_of(&w, &d).port_group.clone().unwrap();
    let g = w.port_groups.iter().find(|g| g.name == pd).unwrap();
    assert_eq!(
        g.acls[1].matches,
        format!(
            "outport == @{pd} && (ip4.src == ${base}_ip4 || ip6.src == ${base}_ip6) && tcp && tcp.dst == 5432"
        )
    );
    let batches = plan(&w, &nb.read().await);
    assert_eq!(batches[0].key, "Address_Set");
    // 기록하지 않는 ACL은 기록 칸을 쓰지 않는다(계획 89 전과 같은 연산).
    assert!(
        !batches
            .iter()
            .any(|b| b.ops.iter().any(|o| o.to_string().contains("\"log\""))),
        "{batches:?}"
    );
    nb.sync(&w, "1:1").await;
    assert_eq!(nb.rows("Address_Set").len(), 2);
    assert!(plan(&w, &nb.read().await).is_empty());

    // 구성원만 바뀜(c가 app을 검): 주소 집합 묶음 하나만, ACL·Port_Group 묶음 없음
    c.spec.nics[0].security_groups = vec!["app".into()];
    let w2 = want(&[a.clone(), c.clone(), d.clone()], &groups);
    let batches = plan(&w2, &nb.read().await);
    let keys: Vec<&str> = batches.iter().map(|b| b.key.as_str()).collect();
    assert!(keys.contains(&"Address_Set"), "{keys:?}");
    assert!(!keys.contains(&pd.as_str()), "{keys:?}");
    nb.sync(&w2, "1:2").await;
    let set = nb
        .rows("Address_Set")
        .into_iter()
        .find(|r| r["name"] == json!(format!("{base}_ip4")))
        .unwrap();
    assert_eq!(
        orbivisor_driver::ovn::ovsdb::parse_strings(&set["addresses"]).len(),
        2
    );
    assert!(plan(&w2, &nb.read().await).is_empty());

    // 가리키는 규칙을 빼면 주소 집합을 지운다 — 읽은 ACL이 아직 가리키는 동안은 두고, ACL이 바뀐 다음 차례에.
    groups[1].spec.rules.clear();
    let w3 = want(&[a, c, d], &groups);
    assert!(w3.address_sets.is_empty());
    let batches = plan(&w3, &nb.read().await);
    assert!(
        !batches.iter().any(|b| b.key == "Address_Set"),
        "{batches:?}"
    );
    nb.sync(&w3, "1:3").await;
    assert_eq!(nb.rows("Address_Set").len(), 2);
    let batches = plan(&w3, &nb.read().await);
    let keys: Vec<&str> = batches.iter().map(|b| b.key.as_str()).collect();
    assert_eq!(keys, ["Address_Set"]);
    nb.sync(&w3, "1:4").await;
    assert!(nb.rows("Address_Set").is_empty());
    assert!(plan(&w3, &nb.read().await).is_empty());
}

/// 집합 이름의 그룹 부분이 바뀌면(계획 89 합치기 — `group_prefix`를 id 앞 12자에서 끝 12자로 바꾼 판으로 올림) 새 이름의
/// 집합을 먼저 만들고 ACL을 그리로 옮긴 뒤, 옛 이름의 집합은 다음 차례에 지운다(가리키는 ACL이 없는 순간 없음).
#[tokio::test]
async fn renamed_address_sets_replace_the_old_ones() {
    let nb = Nb::new().await;
    let mut groups = vec![
        group("app", json!([])),
        group(
            "db",
            json!([{"direction": "in", "action": "accept", "protocol": "tcp", "ports": "5432", "remote_group": "app"}]),
        ),
    ];
    let vms = [vm("a", 2, &["app"]), vm("d", 3, &["db"])];
    let w = want(&vms, &groups);
    nb.sync(&w, "1:1").await;
    let old = address_set_base(TAG, groups[0].id);
    // 같은 그룹이 다른 이름을 받는다(옛 판의 이름 → 새 판의 이름과 같은 상황).
    groups[0].id = uuid::Uuid::now_v7();
    let new = address_set_base(TAG, groups[0].id);
    assert_ne!(old, new);
    let w2 = want(&vms, &groups);
    let names = |nb_rows: Vec<serde_json::Map<String, Value>>| -> Vec<String> {
        let mut n: Vec<String> = nb_rows
            .iter()
            .map(|r| r["name"].as_str().unwrap().to_string())
            .collect();
        n.sort();
        n
    };
    nb.sync(&w2, "1:2").await;
    let mut both = vec![
        format!("{old}_ip4"),
        format!("{old}_ip6"),
        format!("{new}_ip4"),
        format!("{new}_ip6"),
    ];
    both.sort();
    assert_eq!(
        names(nb.rows("Address_Set")),
        both,
        "the old sets stay one round"
    );
    assert!(
        nb.rows("ACL")
            .iter()
            .all(|a| !a["match"].as_str().unwrap().contains(&old)),
        "ACLs moved to the new sets"
    );
    nb.sync(&w2, "1:3").await;
    let mut fresh = vec![format!("{new}_ip4"), format!("{new}_ip6")];
    fresh.sort();
    assert_eq!(names(nb.rows("Address_Set")), fresh);
    assert!(plan(&w2, &nb.read().await).is_empty());
}

/// 지울 주소 집합을 읽은 우리 ACL이 아직 가리키면(앞 Port_Group 묶음 실패) 두고, 이름이 앞부분만 같은 집합은 상관없다.
#[test]
fn address_sets_still_referenced_are_kept() {
    let have = vec![
        ActualAddressSet {
            uuid: "u1".into(),
            name: "opl_t_sg_aaaaaaaaaaaa_ip4".into(),
            addresses: vec![],
            external_ids: Default::default(),
        },
        ActualAddressSet {
            uuid: "u2".into(),
            name: "opl_t_sg_bbbbbbbbbbbb_ip4".into(),
            addresses: vec![],
            external_ids: Default::default(),
        },
    ];
    let acl = |m: &str| ActualAcl {
        uuid: "a".into(),
        acl: AclRow {
            priority: 1,
            direction: "to-lport".into(),
            matches: m.into(),
            action: "drop".into(),
            external_ids: Default::default(),
            log: None,
            meter: None,
        },
    };
    let ops = delete_address_sets(
        &[],
        &have,
        &[
            acl("outport == @p && ip4.src == $opl_t_sg_aaaaaaaaaaaa_ip4"),
            acl("outport == @p && ip4.src == $opl_t_sg_bbbbbbbbbbbb_ip4x"),
        ],
    );
    assert_eq!(ops.len(), 1);
    assert!(ops[0].to_string().contains("u2"), "{ops:?}");
}

#[test]
fn port_group_names_fit_the_ovn_grammar() {
    let name = port_group_name(TAG, "a,b,missing:x");
    assert_eq!(name.len(), "opl_".len() + 12 + 1 + 16);
    assert!(name.starts_with("opl_abcdef012345_"));
    assert!(
        name.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
    );
    assert_ne!(name, port_group_name(TAG, "b,a,missing:x"));
}

/// 같은 목록의 NIC 둘은 Port_Group 하나, 순서가 다른 목록은 다른 Port_Group. 우선순위 띠는 펼친 차례대로 내려가고
/// 기본 막기·보내기와 DHCP 허용이 있다. 없는 그룹이 낀 목록은 띠 끝에 나가기 막기.
#[test]
fn each_distinct_group_list_is_one_port_group_with_a_priority_band() {
    let web = group(
        "web",
        json!([
            {"direction": "in", "action": "drop", "protocol": "tcp", "ports": "8080", "remote": "203.0.113.0/24"},
            {"direction": "in", "action": "accept", "protocol": "tcp", "ports": "8080"}
        ]),
    );
    let ssh = group(
        "ssh",
        json!([{"direction": "in", "action": "accept", "protocol": "tcp", "ports": "22"}]),
    );
    let groups = [web.clone(), ssh.clone()];
    let a = vm("a", 2, &["web", "ssh"]);
    let b = vm("b", 3, &["web", "ssh"]);
    let c = vm("c", 4, &["ssh", "web"]);
    let d = vm("d", 5, &["ssh", "gone"]);
    let e = vm("e", 6, &[]);
    let w = want(
        &[a.clone(), b.clone(), c.clone(), d.clone(), e.clone()],
        &groups,
    );
    assert_eq!(w.port_groups.len(), 3);
    let pa = port_of(&w, &a).port_group.clone().unwrap();
    assert_eq!(port_of(&w, &b).port_group.as_ref(), Some(&pa));
    let pc = port_of(&w, &c).port_group.clone().unwrap();
    assert_ne!(pa, pc);
    assert_eq!(port_of(&w, &e).port_group, None);
    let names: Vec<&str> = w.port_groups.iter().map(|g| g.name.as_str()).collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted, "port groups are in name order");

    let g = w.port_groups.iter().find(|g| g.name == pa).unwrap();
    assert_eq!(g.external_ids[SG_LIST_KEY], "web,ssh");
    assert_eq!(g.external_ids[CLUSTER_KEY], TAG);
    let rows: Vec<(i64, &str, &str, &str)> = g
        .acls
        .iter()
        .map(|a| {
            (
                a.priority,
                a.direction.as_str(),
                a.matches.as_str(),
                a.action.as_str(),
            )
        })
        .collect();
    let at = |m: &str| m.replace("PG", &pa);
    assert_eq!(
        rows,
        [
            (
                32767,
                "to-lport",
                at("outport == @PG && udp && ((udp.src == 67 && udp.dst == 68) || (udp.src == 547 && udp.dst == 546))").as_str(),
                "allow-related"
            ),
            (
                32000,
                "to-lport",
                at("outport == @PG && ip4.src == 203.0.113.0/24 && tcp && tcp.dst == 8080").as_str(),
                "drop"
            ),
            (
                31999,
                "to-lport",
                at("outport == @PG && tcp && tcp.dst == 8080").as_str(),
                "allow-related"
            ),
            (
                31998,
                "to-lport",
                at("outport == @PG && tcp && tcp.dst == 22").as_str(),
                "allow-related"
            ),
            (1000, "to-lport", at("outport == @PG && ip").as_str(), "drop"),
            (1000, "from-lport", at("inport == @PG && ip").as_str(), "allow-related"),
        ]
    );
    // 규칙이 나온 그룹과 자리
    assert_eq!(g.acls[1].external_ids[SG_KEY], web.id.to_string());
    assert_eq!(g.acls[2].external_ids[RULE_KEY], "1");
    assert_eq!(g.acls[3].external_ids[SG_KEY], ssh.id.to_string());
    assert_eq!(g.acls[3].external_ids[RULE_KEY], "0");

    // 순서가 다른 목록: ssh가 먼저
    let g = w.port_groups.iter().find(|g| g.name == pc).unwrap();
    assert_eq!(g.external_ids[SG_LIST_KEY], "ssh,web");
    assert_eq!(g.acls[1].priority, 32000);
    assert!(g.acls[1].matches.ends_with("tcp.dst == 22"));

    // 없는 그룹: 찾은 그룹의 규칙 뒤 나가기 막기
    let pd = port_of(&w, &d).port_group.clone().unwrap();
    let g = w.port_groups.iter().find(|g| g.name == pd).unwrap();
    assert_eq!(g.external_ids[SG_LIST_KEY], "ssh,gone");
    assert_eq!(
        pd,
        port_group_name(
            TAG,
            &nic_policy(&["ssh".into(), "gone".into()], &groups).key()
        )
    );
    let missing = &g.acls[2];
    assert_eq!(
        (
            missing.priority,
            missing.direction.as_str(),
            missing.action.as_str()
        ),
        (31999, "from-lport", "drop")
    );
    assert_eq!(missing.matches, format!("inport == @{pd} && ip"));
    assert_eq!(missing.external_ids[RULE_KEY], "missing");
}

/// 그룹을 건 SDN NIC가 없으면 Port_Group이 없고 포트는 계획 65 그대로다(그룹이 클러스터에 있어도).
#[test]
fn no_groups_on_sdn_nics_means_no_port_groups() {
    let groups = [group("web", json!([]))];
    let a = vm("a", 2, &[]);
    let net = tenant();
    let w = desired_all(
        std::slice::from_ref(&net),
        std::slice::from_ref(&a),
        &[],
        &[],
        &[],
        &groups,
        TAG,
    );
    assert!(w.port_groups.is_empty());
    assert_eq!(w, desired_routing(&[net], &[a], &[], &[], &[], TAG));
}

/// 묶음 차례: 목록 Port_Group → 네트워크 → … → 지울 Port_Group
#[tokio::test]
async fn port_groups_reach_the_nb_before_their_ports_and_follow_changes() {
    let nb = Nb::new().await;
    let ssh = group(
        "ssh",
        json!([{"direction": "in", "action": "accept", "protocol": "tcp", "ports": "22"}]),
    );
    let icmp = group(
        "icmp",
        json!([{"direction": "in", "action": "accept", "protocol": "icmp"}]),
    );
    let mut groups = vec![ssh, icmp];
    let mut a = vm("a", 2, &["icmp", "ssh"]);
    let b = vm("b", 3, &[]);
    let net = tenant();
    let world = |vms: &[Vm], groups: &[SecurityGroup]| {
        desired_all(std::slice::from_ref(&net), vms, &[], &[], &[], groups, TAG)
    };
    let w = world(&[a.clone(), b.clone()], &groups);
    let pg1 = port_of(&w, &a).port_group.clone().unwrap();
    let batches = plan(&w, &nb.read().await);
    let keys: Vec<&str> = batches.iter().map(|b| b.key.as_str()).collect();
    assert_eq!(keys, [pg1.as_str(), switch_name(net.id).as_str()]);
    // Port_Group 묶음은 포트를 건드리지 않는다. 네트워크 묶음은 Port_Group이 있는지 기다린 뒤 넣는다.
    assert!(
        !batches[0]
            .ops
            .iter()
            .any(|o| o.to_string().contains("ports")),
        "{:?}",
        batches[0].ops
    );
    let net_ops: Vec<&str> = batches[1]
        .ops
        .iter()
        .filter(|o| o["table"] == "Port_Group")
        .map(|o| o["op"].as_str().unwrap())
        .collect();
    assert_eq!(net_ops, ["wait", "mutate"]);

    assert_eq!(nb.sync(&w, "1:1").await, 2);
    let pgs = nb.rows("Port_Group");
    assert_eq!(pgs.len(), 1);
    assert_eq!(pgs[0]["name"], json!(pg1));
    let ports = nb.rows("Logical_Switch_Port");
    let uuid_of = |name: &str| {
        ports
            .iter()
            .find(|p| p["name"] == json!(name))
            .map(|p| parse_uuids(&p["_uuid"])[0].clone())
            .unwrap()
    };
    let pa = port_of(&w, &a).name.clone();
    assert_eq!(parse_uuids(&pgs[0]["ports"]), [uuid_of(&pa)]);
    assert_eq!(nb.rows("ACL").len(), 5);
    // 다시 맞추면 할 일이 없다.
    assert!(plan(&w, &nb.read().await).is_empty());

    // 관리자가 우리 Port_Group에 넣은 ACL(표시 없음)은 남는다.
    let foreign = nb.fake.with(|s| {
        s.insert(
            "ACL",
            json!({"priority": 5, "direction": "to-lport", "match": "1", "action": "allow"}),
        )
    });
    nb.fake.with(|s| {
        let t = s.tables.get_mut("Port_Group").unwrap();
        let row = t.values_mut().next().unwrap();
        let mut acls = parse_uuids(&row["acls"]);
        acls.push(foreign.clone());
        row.insert(
            "acls".into(),
            json!([
                "set",
                acls.iter().map(|u| json!(["uuid", u])).collect::<Vec<_>>()
            ]),
        );
    });
    assert!(plan(&w, &nb.read().await).is_empty());

    // 그룹의 규칙을 바꾸면 Port_Group 묶음 하나만(같은 목록 — 포트는 그대로, 한 트랜잭션)
    groups[0].spec.rules[0].ports = Some("2222".parse().unwrap());
    let w = world(&[a.clone(), b.clone()], &groups);
    let batches = plan(&w, &nb.read().await);
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].key, pg1);
    nb.sync(&w, "1:2").await;
    assert!(plan(&w, &nb.read().await).is_empty());
    let acls = nb.rows("ACL");
    assert_eq!(acls.len(), 6, "5 ours + the foreign one");
    assert!(
        acls.iter()
            .any(|r| r["match"].as_str().unwrap().ends_with("tcp.dst == 2222"))
    );
    assert!(
        !acls
            .iter()
            .any(|r| r["match"].as_str().unwrap().ends_with("tcp.dst == 22"))
    );

    // 켜진 VM의 그룹 순서를 바꾸면: 새 Port_Group 묶음 → 네트워크 묶음 하나(옛 것에서 빼고 새 것에 넣음) → 옛 Port_Group
    // 지우기
    a.spec.nics[0].security_groups = vec!["ssh".into(), "icmp".into()];
    let w = world(&[a.clone(), b.clone()], &groups);
    let pg2 = port_of(&w, &a).port_group.clone().unwrap();
    assert_ne!(pg1, pg2);
    let batches = plan(&w, &nb.read().await);
    let keys: Vec<&str> = batches.iter().map(|b| b.key.as_str()).collect();
    assert_eq!(
        keys,
        [pg2.as_str(), switch_name(net.id).as_str(), pg1.as_str()]
    );
    let membership: Vec<(String, String)> = batches[1]
        .ops
        .iter()
        .filter(|o| o["table"] == "Port_Group")
        .map(|o| {
            (
                o["op"].as_str().unwrap().to_string(),
                o["mutations"][0][1].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    assert_eq!(
        membership,
        [
            ("mutate".to_string(), "delete".to_string()),
            ("wait".to_string(), String::new()),
            ("mutate".to_string(), "insert".to_string())
        ]
    );
    // 옛 Port_Group은 비었을 때만 지운다.
    assert!(batches[2].ops[0].to_string().contains("\"ports\",\"==\""));
    nb.sync(&w, "1:3").await;
    let pgs = nb.rows("Port_Group");
    assert_eq!(pgs.len(), 1);
    assert_eq!(pgs[0]["name"], json!(pg2));
    assert_eq!(parse_uuids(&pgs[0]["ports"]), [uuid_of(&pa)]);
    // 옛 목록의 우리 ACL은 Port_Group과 함께 사라졌다(남의 ACL도 참조를 잃어 사라진다 — 뿌리가 아님).
    assert_eq!(nb.rows("ACL").len(), 5);
    assert!(plan(&w, &nb.read().await).is_empty());

    // 그룹을 모두 빼면 Port_Group에서 빠지고 Port_Group도 지운다. 포트는 그대로다.
    a.spec.nics[0].security_groups.clear();
    let w = world(&[a.clone(), b.clone()], &groups);
    nb.sync(&w, "1:4").await;
    assert!(nb.rows("Port_Group").is_empty());
    assert!(nb.rows("ACL").is_empty());
    assert_eq!(uuid_of(&pa), {
        let ports = nb.rows("Logical_Switch_Port");
        ports
            .iter()
            .find(|p| p["name"] == json!(pa))
            .map(|p| parse_uuids(&p["_uuid"])[0].clone())
            .unwrap()
    });
    assert!(plan(&w, &nb.read().await).is_empty());
}

/// 견준 묶음을 하나씩 쓰고(펜싱 포함) 실패한 묶음의 이름을 돌려준다.
async fn sync_lenient(nb: &Nb, want: &NbState, token: &str) -> Vec<String> {
    let have = nb.read().await;
    let mut global = have.global.clone();
    let mut failed = Vec::new();
    for b in plan(want, &have) {
        let (mut ops, ext) = fence_ops(global.as_ref(), TAG, token);
        ops.extend(b.ops);
        match nb.client.transact(NB_DB, ops).await {
            Ok(results) => {
                global = Some(Global {
                    uuid: global
                        .map(|g| g.uuid)
                        .unwrap_or_else(|| parse_uuids(&results[1]["uuid"])[0].clone()),
                    external_ids: ext,
                    nb_cfg: 0,
                    hv_cfg: 0,
                });
            }
            Err(e) => failed.push(format!("{}: {e}", b.key)),
        }
    }
    failed
}

/// §11.3 실패하면 닫힘: 목록 Port_Group을 만들지 못하면 그 목록을 쓰는 포트도 생기지 않는다(다른 네트워크는 간다). 켜진
/// VM의 목록을 바꾸다 새 Port_Group을 만들지 못하면 포트는 옛 Port_Group에 남아 계속 걸러지고, 옛 Port_Group도 지우지
/// 않는다.
#[tokio::test]
async fn a_failing_port_group_keeps_its_ports_out_or_on_the_old_rules() {
    let nb = Nb::new().await;
    let ssh = group(
        "ssh",
        json!([{"direction": "in", "action": "accept", "protocol": "tcp", "ports": "22"}]),
    );
    let web = group(
        "web",
        json!([{"direction": "in", "action": "accept", "protocol": "tcp", "ports": "80"}]),
    );
    let groups = [ssh, web];
    let net = tenant();
    let other: Network = Resource::new(
        "other",
        serde_json::from_value(json!({"sdn": {}, "subnets": [{"cidr": "10.1.0.0/24"}]})).unwrap(),
    );
    let mut a = vm("a", 2, &["ssh"]);
    let c = vm_on(
        "c",
        json!([{ "network": "other", "model": "virtio", "mac": "52:54:00:00:01:02", "ips": ["10.1.0.2"] }]),
    );
    let world = |vms: &[Vm]| {
        desired_all(
            &[net.clone(), other.clone()],
            vms,
            &[],
            &[],
            &[],
            &groups,
            TAG,
        )
    };
    let w = world(&[a.clone(), c.clone()]);
    let pg_ssh = port_of(&w, &a).port_group.clone().unwrap();
    // 관리자의 표시 없는 Port_Group이 그 이름을 쓰고 있다 → 우리 Port_Group 묶음이 실패한다.
    nb.fake
        .with(|s| s.insert("Port_Group", json!({"name": pg_ssh})));
    let failed = sync_lenient(&nb, &w, "1:1").await;
    assert_eq!(failed.len(), 2, "{failed:?}");
    assert!(failed[0].starts_with(&pg_ssh), "{failed:?}");
    assert!(failed[1].starts_with(&switch_name(net.id)), "{failed:?}");
    // ACL 없는 포트가 생기지 않았고(스위치째 없음), 남의 Port_Group에 들지도 않았다. 다른 네트워크는 갔다.
    let ports = nb.rows("Logical_Switch_Port");
    assert_eq!(ports.len(), 1);
    assert_eq!(ports[0]["name"], json!(port_of(&w, &c).name));
    assert!(
        parse_uuids(&nb.rows("Port_Group")[0]["ports"]).is_empty(),
        "the squatter got no ports"
    );

    // 막던 것이 사라지면 다음 차례에 둘 다 된다.
    nb.fake
        .with(|s| s.delete_where("Port_Group", "name", &json!(pg_ssh)));
    assert!(sync_lenient(&nb, &w, "1:2").await.is_empty());
    assert!(plan(&w, &nb.read().await).is_empty());
    let pa = port_of(&w, &a).name.clone();
    let port_uuid = nb
        .rows("Logical_Switch_Port")
        .iter()
        .find(|p| p["name"] == json!(pa))
        .map(|p| parse_uuids(&p["_uuid"])[0].clone())
        .unwrap();

    // 목록을 [web]로 바꾸는데 새 Port_Group 이름을 남이 쓰고 있다.
    a.spec.nics[0].security_groups = vec!["web".into()];
    let w = world(&[a.clone(), c.clone()]);
    let pg_web = port_of(&w, &a).port_group.clone().unwrap();
    nb.fake
        .with(|s| s.insert("Port_Group", json!({"name": pg_web})));
    let failed = sync_lenient(&nb, &w, "1:3").await;
    assert_eq!(failed.len(), 2, "{failed:?}");
    // 포트는 옛 [ssh] Port_Group에 남아 그 ACL로 걸러지고, 옛 Port_Group은 지워지지 않았다.
    let have = nb.read().await;
    let old = have
        .port_groups
        .iter()
        .find(|g| g.name == pg_ssh)
        .expect("the old port group stays");
    assert_eq!(old.ports, std::slice::from_ref(&port_uuid));
    assert_eq!(old.acls.len(), 4);

    nb.fake
        .with(|s| s.delete_where("Port_Group", "name", &json!(pg_web)));
    assert!(sync_lenient(&nb, &w, "1:4").await.is_empty());
    let have = nb.read().await;
    assert_eq!(have.port_groups.len(), 1);
    assert_eq!(have.port_groups[0].name, pg_web);
    assert_eq!(have.port_groups[0].ports, [port_uuid]);
}

/// 규모(§11.2): 포트 5천(네트워크 50개), 목록 50개 × 규칙 50(ACL 2500 + 띠 밖 150). 다시 맞추는 읽기·견주기 시간을 적는다.
#[tokio::test]
async fn fifty_lists_of_fifty_rules_resync_quickly() {
    let nb = Nb::new().await;
    let groups: Vec<SecurityGroup> = (0..50)
        .map(|g| {
            group(
                &format!("g{g}"),
                Value::Array(
                    (0..50)
                        .map(|r| {
                            json!({"direction": "in", "action": "accept", "protocol": "tcp",
                                   "ports": format!("{}", 1000 + g * 50 + r)})
                        })
                        .collect(),
                ),
            )
        })
        .collect();
    let networks: Vec<Network> = (0..50)
        .map(|i| {
            Resource::new(
                format!("n{i}"),
                serde_json::from_value(
                    json!({"sdn": {}, "subnets": [{"cidr": format!("10.{i}.0.0/16")}]}),
                )
                .unwrap(),
            )
        })
        .collect();
    let vms: Vec<Vm> = (0..5000u32)
        .map(|j| {
            let i = j / 100;
            vm_on(
                &format!("v{j}"),
                json!([{ "network": format!("n{i}"), "model": "virtio",
                         "mac": format!("52:54:00:00:{:02x}:{:02x}", j / 256, j % 256),
                         "ips": [format!("10.{i}.0.{}", j % 100 + 2)],
                         "security_groups": [format!("g{}", j % 50)] }]),
            )
        })
        .collect();
    let started = Instant::now();
    let w = desired_all(&networks, &vms, &[], &[], &[], &groups, TAG);
    eprintln!("desired with 50 lists: {:?}", started.elapsed());
    assert_eq!(w.port_groups.len(), 50);
    assert_eq!(nb.sync(&w, "1:1").await, 100);
    assert_eq!(nb.rows("ACL").len(), 50 * 53);
    let started = Instant::now();
    let have = nb.read().await;
    let read = started.elapsed();
    let todo = plan(&w, &have);
    let took = started.elapsed();
    assert!(todo.is_empty());
    eprintln!("full resync of 5000 ports and 2650 ACLs: read {read:?}, read + diff {took:?}");
    // 읽기는 가짜 서버(디버그 빌드의 JSON)가 대부분이다. 견주기만은 2초 목표(계획 65)보다 훨씬 짧아야 한다.
    assert!(took - read < Duration::from_secs(2), "{took:?}");
    assert!(took < Duration::from_secs(30), "{took:?}");
    assert!(have.port_groups.iter().all(|g| g.ports.len() == 100));
}

/// 미터가 바라는 것과 다르면(상한이 바뀜·관리자가 고침) 새 띠로 바꾸고, 같으면 연산이 없다.
#[test]
fn meters_are_updated_with_a_new_band() {
    let want = MeterRow {
        name: "opl_t_flowlog".into(),
        rate: 200,
        burst: 100,
        external_ids: [(CLUSTER_KEY.to_string(), "t".to_string())].into(),
    };
    let have = ActualMeter {
        uuid: "m".into(),
        name: "opl_t_flowlog".into(),
        unit: "pktps".into(),
        fair: Some(true),
        bands: vec!["b".into()],
        external_ids: want.external_ids.clone(),
    };
    let band = |rate| ActualMeterBand {
        uuid: "b".into(),
        action: "drop".into(),
        rate,
        burst: 100,
    };
    let w = std::slice::from_ref(&want);
    assert!(plan_meters(w, std::slice::from_ref(&have), &[band(200)]).is_empty());
    let ops = plan_meters(w, std::slice::from_ref(&have), &[band(50)]);
    assert_eq!(ops.len(), 2, "{ops:?}");
    assert_eq!(ops[0]["table"], "Meter_Band");
    assert_eq!(ops[1]["op"], "update");
    let unfair = ActualMeter {
        fair: None,
        ..have.clone()
    };
    assert_eq!(plan_meters(w, &[unfair], &[band(200)]).len(), 2);
    // 아무도 가리키지 않는 우리 미터만 지운다
    assert_eq!(
        delete_meters(&[], std::slice::from_ref(&have), &[]).len(),
        1
    );
    assert!(delete_meters(w, std::slice::from_ref(&have), &[]).is_empty());
}
