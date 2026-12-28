use serde_json::json;

use super::*;
use crate::network::NetworkSpec;
use crate::node::NodeSpec;
use crate::vm::VmSpec;

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn mac(n: u8) -> MacAddr {
    MacAddr([0x52, 0x54, 0, 0, 0, n])
}

/// 노드 `node`에서 도는 VM. NIC마다 (네트워크, MAC 끝, 주소)
fn vm(n: u128, node: Option<u128>, nics: &[(&str, u8, &str)]) -> Vm {
    let nics: Vec<_> = nics
        .iter()
        .map(|(net, m, ip)| {
            let ips: Vec<_> = Some(*ip).filter(|i| !i.is_empty()).into_iter().collect();
            json!({ "network": net, "model": "virtio", "mac": mac(*m), "ips": ips })
        })
        .collect();
    let spec: VmSpec = serde_json::from_value(json!({
        "cpu": { "cores": 1 }, "memory_mib": 512, "machine": "virt", "nics": nics,
    }))
    .unwrap();
    let mut vm: Vm = Resource::new(format!("vm-{n}"), spec);
    vm.id = id(n);
    if let Some(node) = node {
        vm.status.phase = VmPhase::Running;
        vm.status.node = Some(id(node));
    }
    vm
}

fn node(n: u128, underlay: Option<&str>) -> Node {
    let spec: NodeSpec = serde_json::from_value(json!({ "address": "https://n:1" })).unwrap();
    let mut node: Node = Resource::new(format!("n{n}"), spec);
    node.id = id(n);
    node.status.underlay = underlay.map(|u| u.parse().unwrap());
    node
}

fn mirror(n: u128, spec: serde_json::Value) -> PortMirror {
    let mut m: PortMirror = Resource::new(format!("m{n}"), spec_of(spec));
    m.id = id(n);
    m
}

fn spec_of(v: serde_json::Value) -> PortMirrorSpec {
    serde_json::from_value(v).unwrap()
}

fn to_vm(vm: u128, m: u8) -> serde_json::Value {
    json!({ "kind": "vm", "vm": id(vm), "mac": mac(m) })
}

fn sources(mirrors: &[PortMirror], vms: &[Vm], now: u64) -> BTreeMap<Uuid, MirrorSources> {
    let networks: Vec<Network> = ["lan", "db"]
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let spec: NetworkSpec = serde_json::from_value(json!({ "bridge": "vmbr0" })).unwrap();
            let mut net: Network = Resource::new(*name, spec);
            net.id = id(200 + i as u128);
            net
        })
        .collect();
    let world = World {
        vms,
        folders: &[],
        networks: &networks,
        groups: &[],
    };
    mirror_sources(mirrors, &world, now)
}

fn nic(vm: u128, index: u32) -> NicRef {
    NicRef { vm: id(vm), index }
}

#[test]
fn storage_format_and_defaults() {
    let v = json!({
        "source": { "vms": [id(1)] },
        "destination": { "kind": "collector", "address": "10.0.0.9", "id": 7 },
    });
    let s = spec_of(v);
    assert_eq!(s.validate(), Ok(()));
    assert_eq!(
        serde_json::to_value(&s).unwrap(),
        json!({
            "source": { "vms": [id(1)] },
            "direction": "both",
            "destination": { "kind": "collector", "address": "10.0.0.9", "protocol": "erspan", "id": 7 },
            "limit_mbps": 1000,
            "vni": 0,
        })
    );
    assert!(!s.expired(u64::MAX));
}

#[test]
fn bad_specs_are_refused() {
    let good = json!({
        "source": { "vms": [id(1)] }, "source_mac": mac(1), "destination": to_vm(9, 9),
    });
    assert_eq!(spec_of(good.clone()).validate(), Ok(()));
    let with = |patch: serde_json::Value| {
        let mut v = good.clone();
        for (k, x) in patch.as_object().unwrap() {
            v[k] = x.clone();
        }
        spec_of(v).validate().unwrap_err()
    };
    assert!(matches!(
        with(json!({ "source": {}, "source_mac": null })),
        PortMirrorError::Source(FlowWatchError::Scope)
    ));
    assert_eq!(
        with(json!({ "source": { "vms": [id(1), id(2)] } })),
        PortMirrorError::MacWithoutVm
    );
    assert_eq!(with(json!({ "limit_mbps": 0 })), PortMirrorError::Limit);
    assert_eq!(
        with(json!({ "limit_mbps": 100_001 })),
        PortMirrorError::Limit
    );
    assert_eq!(
        with(json!({ "destination": to_vm(1, 1) })),
        PortMirrorError::SameNic
    );
    for ip in [
        "127.0.0.1",
        "0.0.0.0",
        "224.0.0.1",
        "255.255.255.255",
        "169.254.1.1",
        "240.0.0.1",
        "::1",
        "::ffff:10.0.0.1",
        "fd00::9",
    ] {
        assert_eq!(
            with(json!({ "destination": { "kind": "collector", "address": ip, "id": 1 } })),
            PortMirrorError::Address,
            "{ip}"
        );
    }
    for (protocol, session, ok) in [
        ("erspan", 0, false),
        ("erspan", 1023, true),
        ("erspan3", 1024, false),
        ("gre", 0, false),
        ("gre", 1024, true),
    ] {
        let mut v = good.clone();
        v["destination"] = json!({ "kind": "collector", "address": "10.0.0.9", "protocol": protocol, "id": session });
        assert_eq!(spec_of(v).validate().is_ok(), ok, "{protocol} {session}");
    }
}

#[test]
fn vnis_avoid_networks_and_other_mirrors() {
    let net = |vni: u32| -> Network {
        let spec: NetworkSpec = serde_json::from_value(json!({ "vxlan": { "vni": vni } })).unwrap();
        Resource::new(format!("v{vni}"), spec)
    };
    let mut m = mirror(
        1,
        json!({ "source": { "vms": [id(1)] }, "destination": to_vm(9, 9) }),
    );
    assert_eq!(free_vni(&[], &[]), 0xff_ffff);
    m.spec.vni = 0xff_fffe;
    assert_eq!(free_vni(&[net(0xff_ffff), net(5)], &[m]), 0xff_fffd);
}

#[test]
fn a_mirrored_copy_is_never_mirrored_again() {
    let mut proxy = vm(4, Some(1), &[("lan", 4, "")]);
    proxy.spec.appliance =
        Some(serde_json::from_value(json!({ "load_balancer": id(50) })).unwrap());
    let vms = [
        vm(1, Some(1), &[("lan", 1, ""), ("db", 11, "")]),
        vm(2, Some(1), &[("lan", 2, "10.0.0.9")]),
        vm(9, Some(2), &[("lan", 9, "")]),
        proxy,
    ];
    let lan = json!({ "network": id(200) });
    let mirrors = [
        mirror(100, json!({ "source": lan, "destination": to_vm(9, 9) })),
        mirror(
            101,
            json!({ "source": { "vms": [id(1)] }, "source_mac": mac(11), "until": 50,
                    "destination": { "kind": "collector", "address": "10.0.0.9", "id": 1 } }),
        ),
    ];
    let s = sources(&mirrors, &vms, 10);
    assert_eq!(s[&id(100)].nics, BTreeMap::from([(nic(1, 0), 0)]));
    assert_eq!(
        s[&id(100)].skipped,
        BTreeMap::from([
            (nic(2, 0), MirrorSkip::Collector),
            (nic(4, 0), MirrorSkip::Managed),
            (nic(9, 0), MirrorSkip::Destination),
        ])
    );
    assert_eq!(s[&id(101)].nics, BTreeMap::from([(nic(1, 1), 0)]));
    // 끝난 미러는 없는 것과 같다. 그 수집기 주소도 더는 빼지 않는다.
    let s = sources(&mirrors, &vms, 50);
    assert_eq!(s.len(), 1);
    assert_eq!(
        s[&id(100)].nics,
        BTreeMap::from([(nic(1, 0), 0), (nic(2, 0), 0)])
    );
}

/// 스펙에서 뺐지만 게스트가 아직 내려 주지 않은 NIC도 계속 복사하고, 순번은 QEMU의 것을 따른다.
#[test]
fn a_nic_still_plugged_in_stays_mirrored() {
    let before = vm(1, Some(1), &[("lan", 1, ""), ("lan", 2, "")]);
    let hardware = |v: &Vm| {
        Some(
            serde_json::from_value(json!({
                "cpu": v.spec.cpu, "memory_mib": 512, "firmware": v.spec.firmware,
                "machine": "virt", "nics": v.spec.nics,
            }))
            .unwrap(),
        )
    };
    let mut v = before.clone();
    v.status.hardware = hardware(&before);
    assert!(matches!(live_nics(&v), Cow::Borrowed(_)));
    // 앞의 NIC를 빼고 새 NIC를 더했다: 0·1번 tap은 아직 QEMU의 두 NIC다.
    v.spec.nics.remove(0);
    let sensor = vm(9, Some(1), &[("db", 9, "")]);
    let m = [mirror(
        100,
        json!({ "source": { "network": id(200) }, "destination": to_vm(9, 9) }),
    )];
    let covered = |v: &Vm| {
        let s = sources(&m, &[v.clone(), sensor.clone()], 0);
        s[&id(100)].nics.keys().copied().collect::<Vec<_>>()
    };
    assert_eq!(covered(&v), [nic(1, 0), nic(1, 1)]);
    // 꺼지면 스펙만 본다.
    v.status.phase = VmPhase::Stopped;
    assert_eq!(covered(&v), [nic(1, 0)]);

    // 센서의 순번도 같다.
    let mut s = vm(9, Some(1), &[("db", 8, ""), ("db", 9, "")]);
    s.status.hardware = hardware(&s);
    s.spec.nics.remove(0);
    let vms = [vm(1, Some(1), &[("lan", 1, "")]), s];
    let plan = node_plan(&m, &sources(&m, &vms, 0), &vms, &[], id(1));
    let MirrorDevice::Pair { tap, .. } = &plan.devices[0] else {
        panic!("{plan:?}");
    };
    assert_eq!(*tap, tap_name(id(9), 1));
}

/// 테넌트 네트워크에서 수집기와 같은 주소를 써도 미러링을 피하지 못한다.
#[test]
fn tenant_addresses_do_not_hide_a_nic() {
    let net = |name: &str, spec: serde_json::Value| -> Network {
        Resource::new(name, serde_json::from_value(spec).unwrap())
    };
    let networks = [
        net("vx", json!({ "vxlan": { "vni": 5 } })),
        net("ovn", json!({ "sdn": {} })),
        net("ext", json!({ "sdn": { "provider": { "physnet": "p" } } })),
    ];
    let same = "10.0.0.9";
    let vms = [vm(
        1,
        Some(1),
        &[("vx", 1, same), ("ovn", 2, same), ("ext", 3, same)],
    )];
    let world = World {
        vms: &vms,
        folders: &[],
        networks: &networks,
        groups: &[],
    };
    let m = [mirror(
        100,
        json!({ "source": { "vms": [id(1)] },
                "destination": { "kind": "collector", "address": same, "id": 1 } }),
    )];
    let s = mirror_sources(&m, &world, 0);
    assert_eq!(
        s[&id(100)].skipped,
        BTreeMap::from([(nic(1, 2), MirrorSkip::Collector)])
    );
}

#[test]
fn limits_report_what_they_leave_out() {
    let mut vms: Vec<Vm> = (0..MAX_MIRROR_NICS as u128 + 1)
        .map(|n| vm(1000 + n, Some(1), &[("lan", 1, "")]))
        .collect();
    vms.push(vm(9, Some(2), &[("db", 9, "")]));
    let all = |n| {
        mirror(
            n,
            json!({ "source": { "network": id(200) }, "destination": to_vm(9, 9) }),
        )
    };
    let one = |n| {
        mirror(
            n,
            json!({ "source": { "vms": [id(1000)] }, "destination": to_vm(9, 9) }),
        )
    };
    let s = sources(&[all(100)], &vms, 0);
    assert_eq!(s[&id(100)].nics.len(), MAX_MIRROR_NICS);
    assert_eq!(
        s[&id(100)].skipped.values().collect::<Vec<_>>(),
        [&MirrorSkip::MirrorLimit]
    );
    let s = sources(&(100..105).map(one).collect::<Vec<_>>(), &vms, 0);
    let slots: Vec<_> = (100..104).map(|n| s[&id(n)].nics[&nic(1000, 0)]).collect();
    assert_eq!(slots, [0, 1, 2, 3]);
    assert_eq!(
        s[&id(104)].skipped,
        BTreeMap::from([(nic(1000, 0), MirrorSkip::NicLimit)])
    );
}

/// 출발이 두 노드에 있고 센서는 노드 2에 있다.
#[test]
fn each_node_gets_its_part() {
    let vms = [
        vm(1, Some(1), &[("lan", 1, "")]),
        vm(2, Some(2), &[("lan", 2, "")]),
        vm(3, None, &[("lan", 3, "")]),
        vm(9, Some(2), &[("db", 8, ""), ("db", 9, "")]),
    ];
    let nodes = [
        node(1, Some("10.1.0.1")),
        node(2, Some("10.1.0.2")),
        node(3, Some("10.1.0.3")),
    ];
    let mut m = mirror(
        0xabcd_1234,
        json!({ "source": { "network": id(200) }, "direction": "out", "destination": to_vm(9, 9), "limit_mbps": 50 }),
    );
    m.spec.vni = 77;
    let ms = [m];
    let s = sources(&ms, &vms, 0);
    let plan = |me: u128| node_plan(&ms, &s, &vms, &nodes, id(me));
    let one = plan(1);
    assert_eq!(
        one.devices,
        [MirrorDevice::VxlanOut {
            name: "oplmabcd1234o".into(),
            vni: 77,
            local: "10.1.0.1".parse().unwrap(),
            remote: "10.1.0.2".parse().unwrap(),
            limit_mbps: 50,
        }]
    );
    assert_eq!(
        one.taps,
        BTreeMap::from([(
            tap_name(id(1), 0),
            vec![TapMirror {
                slot: 0,
                to: "oplmabcd1234o".into(),
                out: true,
                r#in: false,
            }]
        )])
    );
    let ok = |nics| NodeMirror {
        id: id(0xabcd_1234),
        nics,
        error: None,
    };
    assert_eq!(one.report, [ok(1)]);
    let two = plan(2);
    assert_eq!(
        two.devices,
        [
            MirrorDevice::VxlanIn {
                name: "oplmabcd1234i".into(),
                vni: 77,
                local: "10.1.0.2".parse().unwrap(),
                tap: tap_name(id(9), 1),
            },
            MirrorDevice::Pair {
                name: "oplmabcd1234p".into(),
                peer: "oplmabcd1234q".into(),
                tap: tap_name(id(9), 1),
                limit_mbps: 50,
            },
        ]
    );
    assert_eq!(two.taps.len(), 1);
    assert_eq!(two.taps[&tap_name(id(2), 0)][0].to, "oplmabcd1234p");
    assert_eq!(plan(3), MirrorPlan::default());
    for d in one.devices.iter().chain(&two.devices) {
        assert!(is_mirror_device(d.name()) && crate::network::valid_ifname(d.name()));
    }
    for other in [
        "oplm",
        "oplv1",
        "oplmabcd1234",
        "oplmabcd1234z",
        "oplmabcdxyz4o",
    ] {
        assert!(!is_mirror_device(other), "{other}");
    }
}

#[test]
fn problems_are_reported_where_the_source_runs() {
    let vms = [
        vm(1, Some(1), &[("lan", 1, "")]),
        vm(8, None, &[("db", 8, "")]),
        vm(9, Some(2), &[("db", 9, "")]),
    ];
    let nodes = [node(1, Some("10.1.0.1")), node(2, None)];
    let run = |dest: serde_json::Value| {
        let ms = [mirror(
            100,
            json!({ "source": { "vms": [id(1)] }, "destination": dest }),
        )];
        let plan = node_plan(&ms, &sources(&ms, &vms, 0), &vms, &nodes, id(1));
        assert!(plan.devices.is_empty() && plan.taps.is_empty());
        assert_eq!(plan.report[0].nics, 0);
        plan.report[0].error.clone().unwrap()
    };
    assert_eq!(run(to_vm(7, 7)), MirrorProblem::DestinationMissing);
    assert_eq!(run(to_vm(9, 1)), MirrorProblem::DestinationMissing);
    assert_eq!(run(to_vm(8, 8)), MirrorProblem::DestinationStopped);
    assert_eq!(run(to_vm(9, 9)), MirrorProblem::NoTunnelAddress);
}

/// IPv6 물리망으로는 꽉 찬 복사본이 사라지므로 어느 쪽 노드도 장치를 두지 않는다.
#[test]
fn copies_do_not_use_an_ipv6_underlay() {
    let vms = [
        vm(1, Some(1), &[("lan", 1, "")]),
        vm(9, Some(2), &[("db", 9, "")]),
    ];
    let nodes = [node(1, Some("fd00::1")), node(2, Some("fd00::2"))];
    let collector = json!({ "kind": "collector", "address": "192.0.2.9", "id": 1 });
    for (dest, on) in [(to_vm(9, 9), 1), (to_vm(9, 9), 2), (collector, 1)] {
        let ms = [mirror(
            100,
            json!({ "source": { "vms": [id(1)] }, "destination": dest }),
        )];
        let plan = node_plan(&ms, &sources(&ms, &vms, 0), &vms, &nodes, id(on));
        assert!(plan.devices.is_empty() && plan.taps.is_empty());
        assert_eq!(plan.report[0].error, Some(MirrorProblem::NoTunnelAddress));
    }
}
