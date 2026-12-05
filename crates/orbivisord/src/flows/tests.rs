use std::collections::HashMap;

use orbivisor_types::flow::{FlowDir, PeerKind, RuleRef, Verdict};
use orbivisor_types::network::{Network, tap_name};
use orbivisor_types::resource::Resource;
use orbivisor_types::vm::Vm;
use serde_json::json;

use super::resolve::Inputs;
use super::*;

fn vm(macs: &[&str]) -> Vm {
    let nics: Vec<_> = macs
        .iter()
        .map(|m| json!({ "network": "lan", "model": "virtio", "mac": m }))
        .collect();
    Resource::new(
        "v",
        serde_json::from_value(json!({
            "cpu": { "cores": 1 }, "memory_mib": 512, "machine": "virt", "nics": nics,
        }))
        .unwrap(),
    )
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// 192.168.89.1:51590 → 192.168.89.2:5432 TCP SYN 머리(실제 커널 기록)
const TCP: &str = "4500003c9135400040067632c0a85901c0a85902c9861538";

struct Fx {
    a: Vm,
    b: Vm,
    table: Arc<Table>,
}

impl Fx {
    fn new() -> Self {
        let a = vm(&["0e:08:5a:95:f6:b0"]);
        let b = vm(&["e6:98:22:8b:3b:b1"]);
        let lan: Network = Resource::new(
            "lan",
            serde_json::from_value(json!({ "bridge": "br0" })).unwrap(),
        );
        let vms = [a.clone(), b.clone()];
        let networks = [lan];
        let table = Arc::new(Table::build(Inputs {
            vms: &vms,
            networks: &networks,
            ..Default::default()
        }));
        Self { a, b, table }
    }

    /// 장치 번호 3 = A의 tap, 4 = B의 tap, 2 = 브리지
    fn ifname(&self) -> impl FnMut(u32) -> Option<String> + use<> {
        let (a, b) = (tap_name(self.a.id, 0), tap_name(self.b.id, 0));
        move |i| match i {
            2 => Some("br0".into()),
            3 => Some(a.clone()),
            4 => Some(b.clone()),
            _ => None,
        }
    }
}

/// A → B 패킷 하나를 `prefix`로 기록한 것(브리지 family, br_netfilter 커널)
fn packet(prefix: &str) -> NflogPacket {
    NflogPacket {
        prefix: prefix.into(),
        hw_protocol: 0x0800,
        indev: Some(2),
        outdev: Some(2),
        physindev: Some(3),
        physoutdev: Some(4),
        hw_header: Some(hex("e698228b3bb10e085a95f6b00800").try_into().unwrap()),
        payload: hex(TCP),
    }
}

#[test]
fn prefixes_carry_the_tag_and_the_chain_direction() {
    let (tag, dir) = parse_prefix("ov1:a:3f2a9c01b2d4.0 in").unwrap();
    assert_eq!((tag.verdict, dir), (Verdict::Allow, FlowDir::In));
    assert_eq!(parse_prefix("ov1:o:observe out").unwrap().1, FlowDir::Out);
    for bad in ["ov1:o:observe", "ov1:o:observe up", "neutron in", "", " in"] {
        assert_eq!(parse_prefix(bad), None, "{bad:?}");
    }
}

/// 같은 브리지의 두 VM 사이 새 연결은 한 패킷이 두 NIC 체인을 지난다: 나가기 체인 기록은 A(보낸 쪽)의 out, 들어오기 체인
/// 기록은 B(받는 쪽)의 in이고, 상대는 각각 B·A(MAC으로 풂), 포트는 둘 다 서버 포트 5432.
#[test]
fn nflog_packets_become_observations_on_the_logging_nic() {
    let fx = Fx::new();
    let mut ifname = fx.ifname();
    let (out, tap) = from_nflog(&packet("ov1:o:observe out"), &fx.table, &mut ifname, 7).unwrap();
    assert_eq!(tap, tap_name(fx.a.id, 0));
    assert_eq!(
        out.nic,
        NicRef {
            vm: fx.a.id,
            index: 0
        }
    );
    assert_eq!(out.dir, FlowDir::Out);
    assert_eq!(out.peer, "192.168.89.2".parse::<IpAddr>().unwrap());
    assert_eq!(out.peer_mac, Some("e6:98:22:8b:3b:b1".parse().unwrap()));
    assert_eq!((out.proto, out.port, out.at_ms), (6, 5432, 7));
    assert_eq!(fx.table.peer(out.peer, out.peer_mac).id, Some(fx.b.id));

    let (inn, tap) = from_nflog(&packet("ov1:d:default-in in"), &fx.table, &mut ifname, 7).unwrap();
    assert_eq!(tap, tap_name(fx.b.id, 0));
    assert_eq!(
        (inn.dir, inn.tag.verdict, inn.tag.rule),
        (FlowDir::In, Verdict::Deny, RuleRef::DefaultIn)
    );
    assert_eq!(inn.peer, "192.168.89.1".parse::<IpAddr>().unwrap());
    assert_eq!(fx.table.peer(inn.peer, inn.peer_mac).id, Some(fx.a.id));

    // 남의 접두사·모르는 tap·IP 아닌 것
    assert_eq!(
        from_nflog(&packet("other"), &fx.table, &mut ifname, 0).unwrap_err(),
        Unusable::Prefix
    );
    let mut p = packet("ov1:o:observe out");
    p.physindev = Some(9);
    assert_eq!(
        from_nflog(&p, &fx.table, &mut ifname, 0).unwrap_err(),
        Unusable::Nic
    );
    p.physindev = Some(2);
    assert_eq!(
        from_nflog(&p, &fx.table, &mut ifname, 0).unwrap_err(),
        Unusable::Nic
    );
    let mut p = packet("ov1:o:observe out");
    p.payload = vec![0; 20];
    assert_eq!(
        from_nflog(&p, &fx.table, &mut ifname, 0).unwrap_err(),
        Unusable::Headers
    );
    // 방송 MAC은 상대 MAC으로 쓰지 않는다.
    let mut p = packet("ov1:o:observe out");
    p.hw_header = Some(hex("ffffffffffff0e085a95f6b00800").try_into().unwrap());
    assert_eq!(
        from_nflog(&p, &fx.table, &mut ifname, 0)
            .unwrap()
            .0
            .peer_mac,
        None
    );
}

#[test]
fn counters_are_read_from_nft_json() {
    let json = r#"{"nftables": [{"metainfo": {"version": "1.1.5", "json_schema_version": 1}},
        {"counter": {"family": "bridge", "name": "fl_op0123456789n0", "table": "opl_t", "handle": 4, "packets": 9, "bytes": 367}},
        {"counter": {"family": "bridge", "name": "other", "table": "opl_t", "handle": 5, "packets": 1, "bytes": 1}}]}"#;
    assert_eq!(
        parse_counters(json),
        HashMap::from([("op0123456789n0".to_string(), 9)])
    );
    assert!(parse_counters("not json").is_empty());
    assert!(parse_counters(r#"{"nftables": []}"#).is_empty());
}

/// 놓친 기록 = 카운터 늘어난 수 − 받은 기록. 처음 읽기는 기준만, 카운터가 줄면(규칙 글을 다시 넣음) 그 값을 늘어난 수로.
#[test]
fn sampling_compares_counters_with_records() {
    let mut s = Sampling::default();
    let c = |v: u64| HashMap::from([("t".to_string(), v)]);
    s.record("t");
    assert_eq!(
        s.read(c(100), 0),
        Missed {
            taps: vec![],
            counted: 1,
            missed: 0
        }
    );
    for _ in 0..30 {
        s.record("t");
    }
    assert_eq!(
        s.read(c(150), 10_000),
        Missed {
            taps: vec![("t".into(), 20)],
            counted: 30,
            missed: 20
        }
    );
    for _ in 0..5 {
        s.record("t");
    }
    // 다시 넣은 테이블: 0부터 5
    assert_eq!(
        s.read(c(5), 20_000),
        Missed {
            taps: vec![],
            counted: 5,
            missed: 0
        }
    );
    // 받은 기록이 더 많아도(읽기 사이에 다시 넣음) 0
    for _ in 0..9 {
        s.record("t");
    }
    assert_eq!(s.read(c(7), 30_000).missed, 0);
}

/// 수집기 전체: 기록이 분 칸에 들어가고, 놓친 NIC의 칸이 `sampled`, 상태는 초당 기록·놓친 몫·풀지 못한 수.
#[test]
fn collector_fills_minutes_and_reports_status() {
    let fx = Fx::new();
    let mut ifname = fx.ifname();
    let mut c = Collector::new(fx.table.clone());
    let base = 1_000 * 60_000;
    assert_eq!(c.status(base, false), None);
    let a_tap = tap_name(fx.a.id, 0);
    c.counters(HashMap::from([(a_tap.clone(), 0)]), base);
    for i in 0..6 {
        c.packet(&packet("ov1:o:observe out"), base + i, &mut ifname);
    }
    c.packet(&packet("ov1:a:3f2a9c01b2d4.0 in"), base + 10, &mut ifname);
    c.packet(&packet("junk"), base + 11, &mut ifname);
    // A의 카운터는 10 — 4개를 놓쳤다.
    c.counters(HashMap::from([(a_tap.clone(), 10)]), base + 20_000);
    let minutes = c.aggregator.lock().unwrap().minutes();
    let cells = &minutes[&1_000];
    assert_eq!(cells.len(), 2);
    let a = cells.iter().find(|r| r.key.vm == fx.a.id).unwrap();
    assert_eq!(
        (a.count, a.sampled, a.key.verdict),
        (6, true, Verdict::Observe)
    );
    assert_eq!(a.peer_ref.as_ref().unwrap().kind, PeerKind::Vm);
    let b = cells.iter().find(|r| r.key.vm == fx.b.id).unwrap();
    assert!(!b.sampled);
    assert_eq!(
        b.key.rule,
        RuleRef::group(
            uuid::Uuid::parse_str("3f2a9c01-b2d4-4e5f-8a9b-0c1d2e3f4a5b").unwrap(),
            0
        )
    );

    let status = c.status(base + 60_000, true).unwrap();
    assert_eq!(
        status,
        NodeFlows {
            records_per_s: 0,
            parse_errors: 1,
            overloaded: false,
            last_record_ms: Some((base + 10) as u64),
            // 받은 6(카운터가 있는 tap) + 놓친 4 → 40 %
            sampled_pct: Some(40),
        }
    );
    // 다음 1분: 기록이 없고 관측 NIC도 없으면 없음, 관측 NIC가 있으면 0으로
    assert_eq!(c.status(base + 120_000, false), None);
    let idle = c.status(base + 180_000, true).unwrap();
    assert_eq!(
        (idle.records_per_s, idle.parse_errors, idle.sampled_pct),
        (0, 1, None)
    );
    // 받기 넘침은 overloaded
    c.overflowed();
    assert!(c.status(base + 240_000, true).unwrap().overloaded);
}

#[test]
fn observed_here_lists_taps_of_vms_running_on_this_node() {
    let me = uuid::Uuid::from_u128(7);
    let mut a = vm(&["52:54:00:00:00:01", "52:54:00:00:00:02"]);
    a.status.node = Some(me);
    let b = vm(&["52:54:00:00:00:03"]);
    let observed = std::collections::BTreeMap::from([
        (NicRef { vm: a.id, index: 1 }, Default::default()),
        (NicRef { vm: b.id, index: 0 }, Default::default()),
    ]);
    assert_eq!(
        observed_here(&observed, &[a.clone(), b], me),
        BTreeSet::from([tap_name(a.id, 1)])
    );
}
