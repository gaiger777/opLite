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

/// 수집기 전체: 기록이 분 칸에 들어가고(같은 연결의 1초 안 되풀이는 하나로), 놓친 NIC의 칸이 `sampled`, 상태는 초당
/// 기록·놓친 몫·풀지 못한 수.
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
    c.packet(&packet("ov1:a:0c1d2e3f4a5b.0 in"), base + 10, &mut ifname);
    c.packet(&packet("junk"), base + 11, &mut ifname);
    // A의 카운터는 10 — 4개를 놓쳤다.
    c.counters(HashMap::from([(a_tap.clone(), 10)]), base + 20_000);
    let minutes = c.aggregator.lock().unwrap().minutes();
    let cells = &minutes[&1_000];
    assert_eq!(cells.len(), 2);
    let a = cells.iter().find(|r| r.key.vm == fx.a.id).unwrap();
    // 같은 SYN 6개(다시 보냄) = 연결 하나
    assert_eq!(
        (a.count, a.sampled, a.key.verdict),
        (1, true, Verdict::Observe)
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
            // 받은 6(카운터가 있는 tap — 되풀이도 카운터가 센다) + 놓친 4 → 40 %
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

fn observation(at_ms: i64, sport: u16) -> Observation {
    Observation {
        nic: NicRef {
            vm: uuid::Uuid::from_u128(1),
            index: 0,
        },
        dir: FlowDir::In,
        peer: "10.0.0.1".parse().unwrap(),
        peer_mac: None,
        proto: 6,
        sport,
        port: 22,
        tag: "ov1:d:default-in".parse().unwrap(),
        at_ms,
    }
}

/// 같은 연결(NIC·방향·상대·프로토콜·포트 둘·꼬리표)의 기록은 1초 안이면 하나. 다른 보낸 포트·다른 꼬리표는 따로.
#[test]
fn repeats_within_a_second_count_once() {
    let mut d = Dedup::default();
    assert!(d.admit(&observation(0, 1000)));
    assert!(!d.admit(&observation(508, 1000)), "the retransmitted SYN");
    assert!(d.admit(&observation(600, 1001)), "another connection");
    let mut other = observation(700, 1000);
    other.tag = "ov1:w:default-in".parse().unwrap();
    assert!(d.admit(&other));
    let mut out = observation(700, 1000);
    out.dir = FlowDir::Out;
    assert!(d.admit(&out));
    // 1초가 지나면 다시 셈(창은 처음 센 기록부터)
    assert!(d.admit(&observation(DEDUP_MS, 1000)));
    d.prune(DEDUP_MS + 650);
    assert_eq!(
        d.len(),
        3,
        "the ones from 700 ms and 1000 ms are younger than a second"
    );
    d.prune(3 * DEDUP_MS);
    assert_eq!(d.len(), 0);
}

/// OVN 로그 기록도 같은 수집기 길: MAC → NIC는 풀기 표, 상대는 MAC으로 풂, 되풀이 SYN은 하나, 읽을 수 없는 줄은
/// `parse_errors`, 미터가 버리면 그 사이 OVN 기록이 있던 NIC의 칸이 `sampled`이고 놓친 몫에 듦.
#[test]
fn ovn_log_records_join_the_collector() {
    let fx = Fx::new();
    let mut c = Collector::new(fx.table.clone());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ovn-controller.log");
    std::fs::write(&path, "").unwrap();
    let mut source = ovn_log::OvnLogSource::new(&path);
    c.ovn_log(&mut source).unwrap();
    assert!(!c.ovn_seen());
    // A(0e:08:…) → B(e6:98:…) 새 연결: B의 chassis에서 to-lport 줄, 다시 보낸 SYN, 깨진 우리 줄 하나
    let line = |t: &str, tag: &str| {
        format!(
            "2026-12-05T22:03:{t}Z|00003|acl_log(ovn_pinctrl0)|INFO|name=\"{tag}\", verdict=allow, severity=info, direction=to-lport: tcp,vlan_tci=0x0000,dl_src=0e:08:5a:95:f6:b0,dl_dst=e6:98:22:8b:3b:b1,nw_src=192.168.89.1,nw_dst=192.168.89.2,nw_tos=0,nw_ecn=0,nw_ttl=64,nw_frag=no,tp_src=51590,tp_dst=5432,tcp_flags=syn\n"
        )
    };
    let text = [
        line("13.101", "ov1:a:0c1d2e3f4a5b.0"),
        line("13.609", "ov1:a:0c1d2e3f4a5b.0"),
        line("13.700", "ov1:?:0c1d2e3f4a5b.0"),
    ]
    .concat();
    std::fs::write(&path, text).unwrap();
    c.ovn_log(&mut source).unwrap();
    assert!(c.ovn_seen());
    let minutes = c.aggregator.lock().unwrap().minutes();
    let cells: Vec<_> = minutes.values().flatten().collect();
    assert_eq!(cells.len(), 1);
    let r = cells[0];
    assert_eq!((r.key.vm, r.key.nic, r.key.dir), (fx.b.id, 0, FlowDir::In));
    assert_eq!(r.count, 1, "the retransmitted SYN is the same connection");
    assert_eq!(
        r.peer_ref.as_ref().map(|p| (p.kind, p.id)),
        Some((PeerKind::Vm, Some(fx.a.id)))
    );
    assert!(!r.sampled);
    let at = r.first_ms;
    // 미터: 첫 읽기는 기준, 다음 읽기에서 3개 버림 → 그 사이 OVN 기록이 있던 B의 칸이 sampled
    c.meter_drops(10, at);
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    std::io::Write::write_all(
        &mut f,
        line("14.000", "ov1:a:0c1d2e3f4a5b.0")
            .replace("51590", "51591")
            .as_bytes(),
    )
    .unwrap();
    c.ovn_log(&mut source).unwrap();
    c.meter_drops(13, at + 1_000);
    let minutes = c.aggregator.lock().unwrap().minutes();
    assert!(minutes.values().flatten().all(|r| r.sampled));
    let status = c.status(at + 60_000, true).unwrap();
    assert_eq!(status.parse_errors, 1);
    // 받은 OVN 기록 3(되풀이 포함 — 첫 미터 읽기 앞 2, 뒤 1) + 버림 3 → 50 %
    assert_eq!(status.sampled_pct, Some(50));
}
