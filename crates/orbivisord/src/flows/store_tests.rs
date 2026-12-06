use std::collections::HashSet;

use orbivisor_types::flow::{FlowFilter, FlowGroupBy, FlowNic, FlowQuery, FlowRows};
use orbivisor_types::flow::{FlowKey, PeerKind, PeerRef, RuleRef, Verdict};

use super::*;

const H: i64 = MS_PER_HOUR;
/// 2026-12-01 00:00 UTC쯤의 시간 번호
const BASE_HOUR: i64 = 492_000;

fn vm(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn group_id() -> Uuid {
    "3f2a9c01-b2d4-4e5f-8a9b-0c1d2e3f4a5b".parse().unwrap()
}

fn cell(
    vm_id: Uuid,
    peer: &str,
    port: u16,
    verdict: Verdict,
    rule: RuleRef,
    at: i64,
) -> FlowRecord {
    FlowRecord {
        key: FlowKey {
            vm: vm_id,
            nic: 0,
            dir: FlowDir::In,
            peer: Some(peer.parse().unwrap()),
            proto: 6,
            port,
            verdict,
            rule,
        },
        count: 1,
        first_ms: at,
        last_ms: at,
        peer_ref: None,
        sampled: false,
        folded: false,
    }
}

fn mem() -> FlowStore {
    FlowStore::open_in_memory(StoreLimits::default()).unwrap()
}

fn query(vms: Vec<Uuid>, from_ms: i64, to_ms: i64, group_by: FlowGroupBy) -> FlowQuery {
    FlowQuery {
        vms,
        from_ms,
        to_ms,
        live: false,
        group_by,
        filter: FlowFilter::default(),
        days: false,
    }
}

fn read(store: &FlowStore, q: &FlowQuery) -> Vec<orbivisor_types::flow::FlowRow> {
    let mut rows = FlowRows::default();
    store.read(q, &mut rows).unwrap();
    rows.finish(|_| true).0
}

/// 칸 부호 왕복: IPv4·IPv6·다 접힌 칸, 그룹·기본 규칙, 풀린 상대(id·NIC), 표시 둘, 처음·마지막 시각.
#[test]
fn cells_round_trip() {
    let hour = BASE_HOUR as u32;
    let t = BASE_HOUR * H;
    let mut a = cell(
        vm(1),
        "10.0.0.5/32",
        5432,
        Verdict::WouldDeny,
        RuleRef::group(group_id(), 7),
        t + 61_000,
    );
    a.count = 300;
    a.last_ms = t + 3_599_999;
    a.peer_ref = Some(PeerRef {
        kind: PeerKind::Vm,
        id: Some(vm(9)),
        nic: Some(2),
    });
    let mut b = cell(
        vm(1),
        "2001:db8::/64",
        53,
        Verdict::Allow,
        RuleRef::DefaultOut,
        t,
    );
    b.key.dir = FlowDir::Out;
    b.key.proto = 17;
    b.key.nic = 3;
    b.folded = true;
    b.sampled = true;
    let mut c = cell(
        vm(1),
        "10.0.0.1/32",
        0,
        Verdict::Observe,
        RuleRef::Observe,
        t + 5,
    );
    c.key.peer = None;
    c.key.proto = 1;
    c.peer_ref = Some(PeerRef {
        kind: PeerKind::Unknown,
        id: None,
        nic: None,
    });
    let d = cell(
        vm(1),
        "8.8.8.8",
        443,
        Verdict::Deny,
        RuleRef::DefaultIn,
        t + 7,
    );
    let e = cell(
        vm(1),
        "8.8.8.8",
        443,
        Verdict::Deny,
        RuleRef::Missing,
        t + 7,
    );
    let cells = vec![a, b, c, d, e];
    let bytes = encode_cells(&cells, hour);
    assert_eq!(decode_cells(&bytes, vm(1), hour).unwrap(), cells);
    // 깨진 줄은 오류(패닉 없음)
    assert!(decode_cells(&bytes[..bytes.len() - 3], vm(1), hour).is_err());
    assert!(decode_cells(b"junk", vm(1), hour).is_err());
    let rules = BTreeMap::from([
        (
            3u16,
            VerdictCounts {
                allowed: 1,
                denied: 2,
                would_deny: 3,
                last_ms: Some(9),
            },
        ),
        (4, VerdictCounts::default()),
    ]);
    assert_eq!(decode_rules(&encode_rules(&rules)).unwrap(), rules);
}

/// 분 칸을 더하면 같은 열쇠는 수를 더하고, 질의는 시간 범위·VM·거르기·묶기로 접는다. 맞은 수는 그룹 규칙(`rule_hour`)과
/// 그룹을 건 NIC의 기본 들어오기 막기.
#[test]
fn added_cells_are_merged_and_queried() {
    let s = mem();
    let t = BASE_HOUR * H;
    let g = RuleRef::group(group_id(), 0);
    s.add(&[
        cell(vm(1), "10.0.0.5", 80, Verdict::Allow, g.clone(), t + 1_000),
        cell(vm(1), "10.0.0.6", 80, Verdict::Allow, g.clone(), t + 2_000),
        cell(
            vm(2),
            "10.0.0.5",
            22,
            Verdict::Deny,
            RuleRef::DefaultIn,
            t + 3_000,
        ),
    ])
    .unwrap();
    // 다음 분: 같은 열쇠(수 더함)와 다음 시간
    s.add(&[
        cell(vm(1), "10.0.0.5", 80, Verdict::Allow, g.clone(), t + 61_000),
        cell(vm(1), "10.0.0.5", 80, Verdict::Allow, g.clone(), t + H + 5),
        cell(
            vm(2),
            "10.0.0.7",
            22,
            Verdict::WouldDeny,
            RuleRef::group(group_id(), 1),
            t + H + 9,
        ),
    ])
    .unwrap();
    let all = read(&s, &query(vec![], t, t + H, FlowGroupBy::Flow));
    assert_eq!(all.len(), 4);
    assert_eq!(
        (all[0].count, all[0].first_ms, all[0].last_ms),
        (3, t + 1_000, t + H + 5)
    );
    // 한 시간만(시간 칸 단위): 앞 시간
    let first = read(&s, &query(vec![vm(1)], t + 10, t + 20, FlowGroupBy::Port));
    assert_eq!(first.len(), 1);
    assert_eq!(
        (first[0].port, first[0].count, first[0].peer),
        (Some(80), 3, None)
    );
    // 묶기 peer: VM·방향·상대
    let peers = read(&s, &query(vec![vm(1)], t, t + H, FlowGroupBy::Peer));
    assert_eq!(peers.len(), 2);
    assert_eq!(peers[0].peer, Some("10.0.0.5/32".parse().unwrap()));
    assert_eq!(peers[0].count, 3);
    // 거르기: 판정·NIC
    let mut q = query(vec![], t, t + H, FlowGroupBy::Rule);
    q.filter.verdicts = vec![Verdict::Deny, Verdict::WouldDeny];
    let rules = read(&s, &q);
    assert_eq!(rules.len(), 2);
    assert!(rules.iter().all(|r| r.vm.is_none() && r.rule.is_some()));
    q.filter.nics = vec![FlowNic { vm: vm(1), nic: 0 }];
    assert!(read(&s, &q).is_empty());
    // 많은 VM(골라 찾지 않고 훑기)도 같은 답
    let many: Vec<Uuid> = (1..=100).map(vm).collect();
    assert_eq!(read(&s, &query(many, t, t + H, FlowGroupBy::Flow)), all);

    let hits = s
        .hits(&HitsQuery {
            group: orbivisor_types::flow::group_prefix(group_id()),
            nics: vec![FlowNic { vm: vm(2), nic: 0 }],
            from_ms: t,
            to_ms: t + H,
        })
        .unwrap();
    assert_eq!(hits.rules[&0].allowed, 4);
    assert_eq!(hits.rules[&0].last_ms, Some(t + H + 5));
    assert_eq!(hits.rules[&1].would_deny, 1);
    assert_eq!(
        (hits.default_in.denied, hits.default_in.last_ms),
        (1, Some(t + 3_000))
    );
    // 다른 그룹·범위 밖
    let none = s
        .hits(&HitsQuery {
            group: "000000000000".into(),
            nics: vec![],
            from_ms: t + 2 * H,
            to_ms: t + 3 * H,
        })
        .unwrap();
    assert_eq!(none, HitsAnswer::default());
}

/// VM·시간마다 열쇠 상한: 넘으면 /24로, 그것도 넘으면 상대 없이(풀린 상대는 버림).
#[test]
fn hour_rows_fold_past_the_key_limit() {
    let s = mem();
    let t = BASE_HOUR * H;
    let ip = |i: usize| format!("10.{}.{}.{}", i / 65_536, (i / 256) % 256, i % 256);
    let cells: Vec<FlowRecord> = (0..MAX_KEYS_PER_VM)
        .map(|i| cell(vm(1), &ip(i), 80, Verdict::Allow, RuleRef::DefaultOut, t))
        .collect();
    s.add(&cells).unwrap();
    let mut over = cell(
        vm(1),
        "192.168.7.9",
        80,
        Verdict::Allow,
        RuleRef::DefaultOut,
        t + 1,
    );
    over.peer_ref = Some(PeerRef {
        kind: PeerKind::External,
        id: None,
        nic: None,
    });
    s.add(&[
        over.clone(),
        cell(
            vm(1),
            "192.168.7.10",
            80,
            Verdict::Allow,
            RuleRef::DefaultOut,
            t + 2,
        ),
    ])
    .unwrap();
    let rows = read(&s, &query(vec![vm(1)], t, t, FlowGroupBy::Flow));
    assert_eq!(rows.len(), MAX_KEYS_PER_VM + 1);
    let folded: Vec<_> = rows.iter().filter(|r| r.folded).collect();
    assert_eq!(folded.len(), 1);
    assert_eq!(folded[0].peer, Some("192.168.7.0/24".parse().unwrap()));
    assert_eq!((folded[0].count, folded[0].peer_ref.clone()), (2, None));
    let fill: Vec<FlowRecord> = (0..(MAX_FOLDED_PER_VM - MAX_KEYS_PER_VM - 1))
        .map(|i| {
            cell(
                vm(1),
                &format!("172.16.{}.1", i % 250),
                81 + (i / 250) as u16,
                Verdict::Allow,
                RuleRef::DefaultOut,
                t,
            )
        })
        .collect();
    s.add(&fill).unwrap();
    s.add(&[
        cell(
            vm(1),
            "8.8.8.8",
            443,
            Verdict::Allow,
            RuleRef::DefaultOut,
            t,
        ),
        cell(
            vm(1),
            "9.9.9.9",
            443,
            Verdict::Allow,
            RuleRef::DefaultOut,
            t,
        ),
    ])
    .unwrap();
    let rows = read(&s, &query(vec![vm(1)], t, t, FlowGroupBy::Flow));
    let star: Vec<_> = rows.iter().filter(|r| r.peer.is_none()).collect();
    assert_eq!(star.len(), 1);
    assert_eq!(
        (star[0].count, star[0].port, star[0].folded),
        (2, Some(443), true)
    );
}

/// 보존: 30일 앞의 시간 줄과 지운 VM의 줄을 지운다(하루 한 번 — 그 사이 부르면 아무것도 하지 않음).
#[test]
fn prune_drops_expired_hours_and_deleted_vms() {
    let s = mem();
    let now = (BASE_HOUR + 31 * 24) * H;
    let cells: Vec<FlowRecord> = (0..=31 * 24)
        .flat_map(|h| {
            [vm(1), vm(2)].map(|v| {
                cell(
                    v,
                    "10.0.0.1",
                    80,
                    Verdict::Allow,
                    RuleRef::group(group_id(), 0),
                    (BASE_HOUR + h) * H,
                )
            })
        })
        .collect();
    s.add(&cells).unwrap();
    let live = HashSet::from([vm(1)]);
    let r = s.prune(now, Some(&live), false).unwrap().unwrap();
    // 30일 앞(24시간 + 1)은 두 VM 모두, 남은 30일의 vm(2)
    assert_eq!(r.expired, 2 * 24);
    assert_eq!(r.deleted_vms, 30 * 24 + 1);
    assert_eq!(s.prune(now + H, Some(&live), false).unwrap(), None);
    let rows = read(&s, &query(vec![], BASE_HOUR * H, now, FlowGroupBy::Flow));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].vm, Some(vm(1)));
    assert_eq!(rows[0].count, 30 * 24 + 1);
    assert_eq!(rows[0].first_ms, (BASE_HOUR + 24) * H);
    let hits = s
        .hits(&HitsQuery {
            group: orbivisor_types::flow::group_prefix(group_id()),
            nics: vec![],
            from_ms: BASE_HOUR * H,
            to_ms: now,
        })
        .unwrap();
    // 규칙 줄은 시간으로만 지운다(지운 VM 몫은 그 시간이 지나면 빠짐).
    assert_eq!(hits.rules[&0].allowed, 2 * (30 * 24 + 1));
}

/// 모르는 판의 파일은 옆으로 치우고 새로 만든다.
#[test]
fn unknown_versions_are_moved_aside() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FLOWS_FILE);
    {
        let s = FlowStore::open(&path, StoreLimits::default()).unwrap();
        s.add(&[cell(
            vm(1),
            "10.0.0.1",
            80,
            Verdict::Allow,
            RuleRef::DefaultOut,
            BASE_HOUR * H,
        )])
        .unwrap();
        let txn = s.db.begin_write().unwrap();
        txn.open_table(META)
            .unwrap()
            .insert(KEY_VERSION, 9u64)
            .unwrap();
        txn.commit().unwrap();
    }
    let s = FlowStore::open(&path, StoreLimits::default()).unwrap();
    assert!(
        read(
            &s,
            &query(vec![], 0, (BASE_HOUR + 1) * H, FlowGroupBy::Flow)
        )
        .is_empty()
    );
    let aside: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with("flows.redb.v9-"))
        .collect();
    assert_eq!(aside.len(), 1, "{aside:?}");
}

/// 파일 상한: 31일치를 넣고 보존 정리·상한을 되풀이해도 파일이 상한 언저리에 머물고, 상한으로 지운 앞을 물으면 경계를 알린다.
#[test]
fn the_file_stays_within_its_cap_over_repeated_months() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FLOWS_FILE);
    let max = 8 << 20;
    let s = FlowStore::open(
        &path,
        StoreLimits {
            retention_days: 30,
            max_bytes: max,
        },
    )
    .unwrap();
    // 시간마다 VM 하나에 서로 다른 상대 400개(줄이기 어려운 줄)
    let mut hour = BASE_HOUR;
    let mut truncated = 0;
    for round in 0..3 {
        for _ in 0..31 * 24 {
            let t = hour * H;
            let cells: Vec<FlowRecord> = (0..400u32)
                .map(|i| {
                    let x = (i.wrapping_mul(2_654_435_761) ^ hour as u32).to_be_bytes();
                    let mut c = cell(
                        vm(1),
                        &format!("{}.{}.{}.{}", 10, x[1], x[2], x[3]),
                        1024 + (x[0] as u16) * 7,
                        Verdict::Allow,
                        RuleRef::DefaultOut,
                        t + i64::from(x[3]) * 1000,
                    );
                    c.count = u64::from(x[2]) + 1;
                    c
                })
                .collect();
            s.add(&cells).unwrap();
            truncated += s.enforce_cap().unwrap();
            hour += 1;
        }
        s.prune(hour * H, None, true).unwrap();
        let len = std::fs::metadata(&path).unwrap().len();
        assert!(
            len <= max + max / 4,
            "round {round}: file {len} bytes, cap {max}"
        );
        assert!(s.used_bytes().unwrap() <= max, "round {round}");
    }
    assert!(truncated > 0);
    let mut rows = FlowRows::default();
    let cut = s
        .read(
            &query(vec![vm(1)], BASE_HOUR * H, hour * H, FlowGroupBy::Peer),
            &mut rows,
        )
        .unwrap()
        .expect("asked before the truncation");
    // 마지막으로 상한이 지운 시간의 다음(보존 정리가 그 뒤를 더 지웠어도 경계는 그대로)
    assert!(cut > BASE_HOUR * H && cut < hour * H, "{cut}");
    // 경계 뒤만 물으면 알리지 않는다.
    let mut rows = FlowRows::default();
    assert_eq!(
        s.read(
            &query(vec![vm(1)], cut, hour * H, FlowGroupBy::Peer),
            &mut rows
        )
        .unwrap(),
        None
    );
    assert!(!rows.is_empty());
}
