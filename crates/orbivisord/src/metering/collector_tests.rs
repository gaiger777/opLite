//! 계량기 시험(계획 87-3): 가짜 읽기와 시험 시계(읽기마다 시각을 준다).

use std::sync::atomic::AtomicUsize;

use super::*;

/// 시험의 노드
const NODE: Uuid = Uuid::from_u128(0xA);
const VM: Uuid = Uuid::from_u128(1);
/// 2026-01-21 08:00 UTC(정시)
const H: u64 = 491_000;
const T0: u64 = H * MS_PER_HOUR;
const SEC: u64 = 1_000;

fn tap(host_rx: u64, host_tx: u64, ifindex: u32) -> TapCounters {
    TapCounters {
        rx_bytes: host_rx * 100,
        tx_bytes: host_tx * 100,
        rx_packets: host_rx,
        tx_packets: host_tx,
        ifindex,
    }
}

fn disk(n: u64) -> DiskCount {
    DiskCount {
        rd_bytes: n * 4096,
        wr_bytes: n * 512,
        rd_ops: n,
        wr_ops: n * 2,
    }
}

/// QEMU 인스턴스 하나(pid, 켠 시각)
#[derive(Clone, Copy)]
struct Qemu {
    pid: u32,
    started_ms: u64,
}

const Q1: Qemu = Qemu {
    pid: 100,
    started_ms: T0 + 10 * SEC,
};

fn read(
    q: Qemu,
    at_ms: u64,
    cpu_s: u64,
    disks: &[(&str, u64)],
    taps: &[(&str, TapCounters)],
) -> Reading {
    Reading {
        vm: VM,
        at_ms,
        pid: q.pid,
        start_ticks: Some(q.started_ms / 10),
        started_ms: Some(q.started_ms),
        cpu_ns: Some(cpu_s * 1_000_000_000),
        disks: Some(
            disks
                .iter()
                .map(|(n, v)| (n.to_string(), disk(*v)))
                .collect(),
        ),
        taps: taps
            .iter()
            .map(|(n, t)| (n.to_string(), Some(*t)))
            .collect(),
        untapped: false,
        power_mw: None,
        power_estimated: false,
        gpus: Vec::new(),
    }
}

fn live() -> HashSet<Uuid> {
    HashSet::from([VM])
}

/// 켠 계량기(`T0`부터 본다)
fn collector(dir: &Path) -> Collector {
    let c = Collector::open(NODE, dir, T0);
    c.set_enabled(true, T0);
    c
}

fn slots(c: &Collector) -> Vec<UsageSlot> {
    c.open_usage(&[])
}

fn one(c: &Collector) -> UsageSlot {
    let s = slots(c);
    assert_eq!(s.len(), 1, "{s:#?}");
    s.into_iter().next().unwrap()
}

/// 켜진 뒤 켠 QEMU는 처음부터 센다(첫 값 전부). 게스트 기준 방향: 받은 = 호스트 tap의 tx. 패킷도.
#[test]
fn a_fresh_qemu_counts_from_zero_and_flips_tap_direction() {
    let dir = tempfile::tempdir().unwrap();
    let c = collector(dir.path());
    c.observe_tick(
        vec![read(
            Q1,
            T0 + 15 * SEC,
            2,
            &[("disk0", 10)],
            &[("tap0", tap(7, 30, 5))],
        )],
        &live(),
    );
    c.observe_tick(
        vec![read(
            Q1,
            T0 + 20 * SEC,
            3,
            &[("disk0", 12)],
            &[("tap0", tap(9, 50, 5))],
        )],
        &live(),
    );
    let s = one(&c);
    assert_eq!(
        (s.vm, s.hour, s.node, s.instance, s.rev),
        (VM, H, NODE, Q1.started_ms, 0)
    );
    assert_eq!(s.cpu_ns, 3_000_000_000);
    assert_eq!(s.disk_read_bytes, 12 * 4096);
    assert_eq!(s.disk_write_ops, 24);
    // 게스트가 받은 것 = 호스트가 tap으로 보낸 것
    assert_eq!((s.net_rx_packets, s.net_tx_packets), (50, 9));
    assert_eq!((s.net_rx_bytes, s.net_tx_bytes), (5_000, 900));
    // 켠 시각부터 덮었다.
    assert_eq!(s.measured_ms, 10 * SEC);
    assert_eq!(s.quality, Quality::default());
}

/// 계량을 켜기 전부터 돈 QEMU는 기준만 잡는다(그 앞의 사용은 모른다).
#[test]
fn a_qemu_older_than_the_meter_only_sets_a_baseline() {
    let dir = tempfile::tempdir().unwrap();
    let c = collector(dir.path());
    let old = Qemu {
        pid: 7,
        started_ms: T0 - 3 * MS_PER_HOUR,
    };
    c.observe_tick(vec![read(old, T0 + 5 * SEC, 9_000, &[], &[])], &live());
    assert!(slots(&c).is_empty());
    c.observe_tick(vec![read(old, T0 + 10 * SEC, 9_004, &[], &[])], &live());
    let s = one(&c);
    assert_eq!(s.cpu_ns, 4_000_000_000);
    assert_eq!(s.measured_ms, 5 * SEC);
    // 계량이 꺼져 있으면 아무것도 쌓지 않는다.
    c.set_enabled(false, T0 + 11 * SEC);
    c.observe_tick(vec![read(old, T0 + 15 * SEC, 9_010, &[], &[])], &live());
    assert!(slots(&c).is_empty());
}

/// tap을 다시 만들면(`ifindex` 바뀜) 0부터 센다 — 지금 값 전부를 차이로, `counter_reset`. 같은 ifindex인데 값이 줄어도 같다.
#[test]
fn a_tap_counter_reset_counts_the_new_value_whole() {
    let dir = tempfile::tempdir().unwrap();
    let c = collector(dir.path());
    let t = |s| T0 + s * SEC;
    c.observe_tick(
        vec![read(Q1, t(15), 1, &[], &[("tap0", tap(0, 1_000, 3))])],
        &live(),
    );
    c.observe_tick(
        vec![read(Q1, t(20), 1, &[], &[("tap0", tap(0, 1_100, 3))])],
        &live(),
    );
    assert!(!one(&c).quality.has(Quality::COUNTER_RESET));
    // ifindex 3 → 4: 새 장치가 40을 셌다(줄지 않았어도 다시 센 것이다).
    c.observe_tick(
        vec![read(Q1, t(25), 1, &[], &[("tap0", tap(0, 1_140, 4))])],
        &live(),
    );
    let s = one(&c);
    assert_eq!(s.net_rx_packets, 1_100 + 1_140);
    assert!(s.quality.has(Quality::COUNTER_RESET));
    // 같은 ifindex에서 값이 줄면(드라이버가 카운터를 지움) 지금 값 전부
    c.observe_tick(
        vec![read(Q1, t(30), 1, &[], &[("tap0", tap(0, 5, 4))])],
        &live(),
    );
    assert_eq!(one(&c).net_rx_packets, 1_100 + 1_140 + 5);
    c.observe_tick(
        vec![read(Q1, t(35), 1, &[], &[("tap0", tap(0, 8, 4))])],
        &live(),
    );
    assert_eq!(one(&c).net_rx_packets, 1_100 + 1_140 + 5 + 3);
}

/// NIC를 핫플러그하면 새 tap이 0부터 — 그 값 전부를 더하고, 뗀 tap은 기준에서 사라진다. 사용자 모드 NIC가 있으면 `no_tap`.
#[test]
fn nic_hotplug_and_user_mode_nics() {
    let dir = tempfile::tempdir().unwrap();
    let c = collector(dir.path());
    let t = |s| T0 + s * SEC;
    c.observe_tick(
        vec![read(Q1, t(15), 1, &[], &[("tap0", tap(10, 10, 3))])],
        &live(),
    );
    c.observe_tick(
        vec![read(
            Q1,
            t(20),
            1,
            &[],
            &[("tap0", tap(20, 20, 3)), ("tap1", tap(2, 6, 9))],
        )],
        &live(),
    );
    assert_eq!(one(&c).net_rx_packets, 20 + 6);
    // tap0을 뗌 — tap1만 이어서
    c.observe_tick(
        vec![read(Q1, t(25), 1, &[], &[("tap1", tap(3, 8, 9))])],
        &live(),
    );
    assert_eq!(one(&c).net_rx_packets, 20 + 6 + 2);
    // 사용자 모드 NIC를 더함: 잴 수 없는 트래픽이 있다.
    let mut r = read(Q1, t(30), 1, &[], &[("tap1", tap(3, 9, 9))]);
    r.untapped = true;
    c.observe_tick(vec![r], &live());
    let s = one(&c);
    assert_eq!(s.net_rx_packets, 20 + 6 + 2 + 1);
    assert!(s.quality.has(Quality::NO_TAP));
    // 읽지 못한 tap도 `no_tap`이고 그 기준은 남아 다음에 이어서 센다.
    let mut r = read(Q1, t(35), 1, &[], &[]);
    r.taps = vec![("tap1".into(), None)];
    c.observe_tick(vec![r], &live());
    c.observe_tick(
        vec![read(Q1, t(40), 1, &[], &[("tap1", tap(3, 12, 9))])],
        &live(),
    );
    assert_eq!(one(&c).net_rx_packets, 20 + 6 + 2 + 1 + 3);
}

/// 디스크 장치를 떼고 붙임: 장치별 기준이라 남은 장치는 이어서, 새 장치는 0부터 센다. `query-blockstats` 실패는 `no_blockstats`.
#[test]
fn disk_detach_and_attach_and_failed_blockstats() {
    let dir = tempfile::tempdir().unwrap();
    let c = collector(dir.path());
    let t = |s| T0 + s * SEC;
    c.observe_tick(
        vec![read(Q1, t(15), 1, &[("disk0", 100), ("disk1", 50)], &[])],
        &live(),
    );
    assert_eq!(one(&c).disk_read_ops, 150);
    // disk1을 뗌 — disk0만 늘어남(합이 줄어도 초기화가 아니다)
    c.observe_tick(vec![read(Q1, t(20), 1, &[("disk0", 110)], &[])], &live());
    let s = one(&c);
    assert_eq!(s.disk_read_ops, 160);
    assert!(!s.quality.has(Quality::COUNTER_RESET));
    // 새 disk1(같은 이름, 0부터)을 붙임
    c.observe_tick(
        vec![read(Q1, t(25), 1, &[("disk0", 111), ("disk1", 4)], &[])],
        &live(),
    );
    let s = one(&c);
    assert_eq!(s.disk_read_ops, 165);
    assert!(s.quality.has(Quality::COUNTER_RESET));
    // 실패한 읽기는 기준을 그대로 두어 다음 성공이 그 사이를 센다.
    let mut r = read(Q1, t(30), 1, &[], &[]);
    r.disks = None;
    c.observe_tick(vec![r], &live());
    c.observe_tick(
        vec![read(Q1, t(35), 1, &[("disk0", 121), ("disk1", 4)], &[])],
        &live(),
    );
    let s = one(&c);
    assert_eq!(s.disk_read_ops, 175);
    assert!(s.quality.has(Quality::NO_BLOCKSTATS));
}

/// QEMU를 다시 켜면(pid·시작 시각 바뀜) 새 인스턴스의 칸이 따로 생기고 첫 값 전부를 센다(`counter_reset`).
#[test]
fn a_qemu_restart_opens_a_new_instance_slot() {
    let dir = tempfile::tempdir().unwrap();
    let c = collector(dir.path());
    let t = |s| T0 + s * SEC;
    c.observe_tick(
        vec![read(
            Q1,
            t(15),
            2,
            &[("disk0", 10)],
            &[("tap0", tap(1, 10, 3))],
        )],
        &live(),
    );
    // 사라짐(꺼짐) — 기준을 지운다.
    c.observe_tick(Vec::new(), &HashSet::new());
    let q2 = Qemu {
        pid: 200,
        started_ms: t(40),
    };
    c.observe_tick(
        vec![read(
            q2,
            t(45),
            1,
            &[("disk0", 3)],
            &[("tap0", tap(1, 2, 8))],
        )],
        &live(),
    );
    let mut s = slots(&c);
    s.sort_by_key(|s| s.instance);
    assert_eq!(s.len(), 2);
    assert_eq!(
        (s[0].instance, s[0].cpu_ns, s[0].net_rx_packets),
        (Q1.started_ms, 2_000_000_000, 10)
    );
    assert_eq!(
        (s[1].instance, s[1].cpu_ns, s[1].net_rx_packets),
        (q2.started_ms, 1_000_000_000, 2)
    );
    assert_eq!(s[1].measured_ms, 5 * SEC);
    // 같은 pid 자리에서 바로 다시 켜도(기준이 남은 채) 새 인스턴스로 센다 — 앞 인스턴스가 있었으니 초기화 표시.
    let q3 = Qemu {
        pid: 200,
        started_ms: t(50),
    };
    c.observe_tick(vec![read(q3, t(55), 4, &[], &[])], &live());
    let s3 = slots(&c)
        .into_iter()
        .find(|s| s.instance == q3.started_ms)
        .unwrap();
    assert_eq!(s3.cpu_ns, 4_000_000_000);
    assert!(s3.quality.has(Quality::COUNTER_RESET));
}

/// 리뷰 1: 한 번 `/proc`을 읽지 못해도(시작 틱·CPU 없음) 같은 pid면 같은 인스턴스로 이어 센다 — 그 구간의 디스크·tap 차이를
/// 버리거나 새 인스턴스 칸을 열지 않는다. CPU는 다음 읽기에서 따라잡고, 못 읽은 구간은 `measured_ms`에 들지 않는다.
/// 부팅 시각이 초 단위라 켠 시각이 마지막 읽기보다 1초 안쪽으로 앞서 보여도 새 QEMU는 처음부터 센다.
#[test]
fn a_failed_process_read_keeps_the_instance() {
    let dir = tempfile::tempdir().unwrap();
    let c = collector(dir.path());
    let t = |s| T0 + s * SEC;
    c.observe_tick(
        vec![read(
            Q1,
            t(15),
            2,
            &[("disk0", 10)],
            &[("tap0", tap(0, 10, 3))],
        )],
        &live(),
    );
    let mut failed = read(Q1, t(20), 0, &[("disk0", 12)], &[("tap0", tap(0, 15, 3))]);
    failed.start_ticks = None;
    failed.started_ms = None;
    failed.cpu_ns = None;
    c.observe_tick(vec![failed], &live());
    c.observe_tick(
        vec![read(
            Q1,
            t(25),
            5,
            &[("disk0", 13)],
            &[("tap0", tap(0, 16, 3))],
        )],
        &live(),
    );
    let s = one(&c);
    assert_eq!(s.instance, Q1.started_ms);
    assert_eq!(s.cpu_ns, 5_000_000_000);
    assert_eq!(s.disk_read_ops, 13);
    assert_eq!(s.net_rx_packets, 16);
    assert_eq!(s.measured_ms, 10 * SEC);
    assert!(!s.quality.has(Quality::COUNTER_RESET));
    // 다시 켠 QEMU의 켠 시각이 반올림으로 마지막 읽기(t(25))보다 0.5초 앞서 보인다.
    let q2 = Qemu {
        pid: 300,
        started_ms: t(25) - 500,
    };
    c.observe_tick(vec![read(q2, t(30), 1, &[], &[])], &live());
    let s2 = slots(&c)
        .into_iter()
        .find(|s| s.instance == q2.started_ms)
        .unwrap();
    assert_eq!(s2.cpu_ns, 1_000_000_000);
    assert!(s2.quality.has(Quality::COUNTER_RESET));
}

/// 정시를 넘는 5초 구간은 시간 비율로 나뉘고(합 그대로), 어림 표시는 1분보다 긴 구간에만.
#[test]
fn an_interval_across_the_hour_is_split_by_time() {
    let dir = tempfile::tempdir().unwrap();
    let c = collector(dir.path());
    let end = T0 + MS_PER_HOUR;
    c.observe_tick(
        vec![read(
            Q1,
            end - 3 * SEC,
            100,
            &[],
            &[("tap0", tap(0, 1_000, 1))],
        )],
        &live(),
    );
    c.observe_tick(
        vec![read(
            Q1,
            end + 2 * SEC,
            105,
            &[],
            &[("tap0", tap(0, 1_500, 1))],
        )],
        &live(),
    );
    let mut s = slots(&c);
    s.sort_by_key(|s| s.hour);
    assert_eq!(s.len(), 2);
    assert_eq!(s[1].hour, H + 1);
    // 마지막 5초의 500패킷: 3초 → H, 2초 → H+1
    assert_eq!(s[0].net_rx_packets, 1_000 + 300);
    assert_eq!(s[1].net_rx_packets, 200);
    assert_eq!(s[0].cpu_ns + s[1].cpu_ns, 105_000_000_000);
    assert_eq!(s[1].measured_ms, 2 * SEC);
    assert_eq!(s[0].measured_ms, MS_PER_HOUR - 10 * SEC - 3 * SEC + 3 * SEC);
    assert!(!s[0].quality.has(Quality::ESTIMATED) && !s[1].quality.has(Quality::ESTIMATED));
}

/// 데몬을 다시 켬: 같은 시간 안이면 체크포인트의 기준에서 정확히 이어 세고, 정시를 넘었으면 그 사이 차이를 두 칸에 시간
/// 비율로 나눠 `estimated`. 그 사이 다른 QEMU로 바뀌었으면 그 QEMU를 처음부터 센다.
#[test]
fn a_daemon_restart_recovers_from_the_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let t = |s| T0 + s * SEC;
    {
        let c = collector(dir.path());
        c.observe_tick(
            vec![read(Q1, t(15), 5, &[], &[("tap0", tap(0, 100, 3))])],
            &live(),
        );
        c.checkpoint(t(16)).unwrap();
        // 체크포인트 뒤의 읽기는 잃는다(데몬이 죽음).
        c.observe_tick(
            vec![read(Q1, t(20), 6, &[], &[("tap0", tap(0, 110, 3))])],
            &live(),
        );
    }
    // 같은 시간: 체크포인트 시각에서 다시 — 그 사이 차이를 잃지 않는다(누적 카운터).
    let same_hour = dir.path().join("same");
    std::fs::create_dir_all(&same_hour).unwrap();
    std::fs::copy(
        dir.path().join(CHECKPOINT_FILE),
        same_hour.join(CHECKPOINT_FILE),
    )
    .unwrap();
    let c = Collector::open(NODE, &same_hour, t(600));
    c.set_enabled(true, t(600));
    c.observe_tick(
        vec![read(Q1, t(600), 50, &[], &[("tap0", tap(0, 900, 3))])],
        &live(),
    );
    let s = one(&c);
    assert_eq!((s.cpu_ns, s.net_rx_packets), (50_000_000_000, 900));
    assert_eq!(s.measured_ms, 590 * SEC);
    assert!(!s.quality.has(Quality::ESTIMATED));

    // 정시를 넘음: 체크포인트(15초) → 다시 켬(H+1의 15분)
    let c = Collector::open(NODE, dir.path(), T0 + MS_PER_HOUR + 15 * 60 * SEC);
    c.set_enabled(true, T0 + MS_PER_HOUR + 15 * 60 * SEC);
    let at = T0 + MS_PER_HOUR + 15 * 60 * SEC;
    c.observe_tick(
        vec![read(
            Q1,
            at,
            5 + 3_600,
            &[],
            &[("tap0", tap(0, 100 + 4_500, 3))],
        )],
        &live(),
    );
    let mut s = slots(&c);
    s.sort_by_key(|s| s.hour);
    assert_eq!(s.len(), 2);
    // 구간 [15초, 1시간 15분]: H에 3,585초, H+1에 900초(합 4,485초)
    let span = at - t(15);
    assert_eq!(
        s[0].net_rx_packets - 100,
        4_500 * (MS_PER_HOUR - 15 * SEC) / span
    );
    assert_eq!(s[0].net_rx_packets + s[1].net_rx_packets, 100 + 4_500);
    assert!(s.iter().all(|s| s.quality.has(Quality::ESTIMATED)));
    assert_eq!(s[1].measured_ms, 15 * 60 * SEC);

    // 그 사이 VM을 다시 켬(다른 QEMU): 체크포인트 뒤에 켰으니 처음부터
    let restarted = dir.path().join("restarted");
    std::fs::create_dir_all(&restarted).unwrap();
    std::fs::copy(
        dir.path().join(CHECKPOINT_FILE),
        restarted.join(CHECKPOINT_FILE),
    )
    .unwrap();
    let c = Collector::open(NODE, &restarted, t(600));
    c.set_enabled(true, t(600));
    let q2 = Qemu {
        pid: 300,
        started_ms: t(100),
    };
    c.observe_tick(vec![read(q2, t(600), 7, &[], &[])], &live());
    let s = slots(&c)
        .into_iter()
        .find(|s| s.instance == q2.started_ms)
        .unwrap();
    assert_eq!((s.cpu_ns, s.measured_ms), (7_000_000_000, 500 * SEC));
}

/// 마지막 읽기: 끄기 직전에 읽으면 마지막 몇 초도 덮는다. 그 뒤에 끝난 늦은 표본(앞 시각)은 버린다(두 번 세지 않음).
#[test]
fn the_last_read_covers_the_end_and_a_late_tick_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let t = |s| T0 + s * SEC;
    let without = collector(dir.path());
    without.observe_tick(
        vec![read(Q1, t(15), 1, &[], &[("tap0", tap(0, 10, 3))])],
        &live(),
    );
    // QEMU가 t(19)에 꺼짐 — 다음 표본은 없다.
    without.observe_tick(Vec::new(), &HashSet::new());
    assert_eq!(one(&without).measured_ms, 5 * SEC);

    let dir = tempfile::tempdir().unwrap();
    let with = collector(dir.path());
    with.observe_tick(
        vec![read(Q1, t(15), 1, &[], &[("tap0", tap(0, 10, 3))])],
        &live(),
    );
    with.observe(read(Q1, t(19), 2, &[], &[("tap0", tap(0, 14, 3))]));
    // 마지막 읽기 전에 시작한 표본이 뒤에 끝남
    with.observe_tick(
        vec![read(Q1, t(18), 2, &[], &[("tap0", tap(0, 13, 3))])],
        &live(),
    );
    let s = one(&with);
    assert_eq!(s.measured_ms, 9 * SEC);
    assert_eq!(s.net_rx_packets, 14);
}

/// 마이그레이션 중간: 원본(마지막 읽기로 닫음)과 대상이 같은 시간에 칸을 따로 낸다 — 합 = 두 노드 tap 차이 합(겹침 0).
#[test]
fn a_migration_leaves_separate_source_and_target_slots() {
    let t = |s| T0 + s * SEC;
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = collector(da.path());
    let b = Collector::open(Uuid::from_u128(0xB), db.path(), T0);
    b.set_enabled(true, T0);
    a.observe_tick(
        vec![read(Q1, t(15), 10, &[], &[("tap0", tap(0, 1_000, 3))])],
        &live(),
    );
    // 대상 QEMU가 t(20)에 켜져 기다림(트래픽 없음)
    let target = Qemu {
        pid: 77,
        started_ms: t(20),
    };
    b.observe_tick(
        vec![read(target, t(25), 1, &[], &[("tap0", tap(0, 0, 41))])],
        &live(),
    );
    // 넘김 t(30): 원본의 마지막 읽기
    a.observe(read(Q1, t(30), 12, &[], &[("tap0", tap(0, 1_200, 3))]));
    a.observe_tick(Vec::new(), &HashSet::new());
    // 대상이 이어서 트래픽을 받음
    b.observe_tick(
        vec![read(target, t(35), 2, &[], &[("tap0", tap(0, 300, 41))])],
        &live(),
    );
    let (sa, sb) = (one(&a), one(&b));
    assert_eq!((sa.node, sb.node), (NODE, Uuid::from_u128(0xB)));
    assert_ne!(sa.instance, sb.instance);
    assert_eq!(sa.net_rx_packets + sb.net_rx_packets, 1_200 + 300);
    assert_eq!(sa.measured_ms, 20 * SEC);
    assert_eq!(sb.measured_ms, 15 * SEC);
}

/// 닫기: H+1시간+2분에 닫아 대기열에 쓰고 낸다. 닫은 뒤 그 시간에 몫이 더 오면 칸 전체를 `rev + 1`·`late`로 다시 낸다.
#[test]
fn sealing_writes_the_outbox_and_late_usage_bumps_the_revision() {
    let dir = tempfile::tempdir().unwrap();
    let c = collector(dir.path());
    let t = |s| T0 + s * SEC;
    c.observe_tick(
        vec![read(Q1, t(15), 1, &[], &[("tap0", tap(0, 10, 3))])],
        &live(),
    );
    let close = (H + 1) * MS_PER_HOUR + SEAL_AFTER_MS;
    assert_eq!(c.seal(close - 1).unwrap(), 0);
    assert_eq!(c.seal(close).unwrap(), 1);
    assert_eq!(c.outbox_len(), 1);
    let files: Vec<_> = std::fs::read_dir(dir.path().join(OUTBOX_DIR))
        .unwrap()
        .collect();
    assert_eq!(files.len(), 1);
    // 대기열의 칸도 아직 장부에 없는 칸이다.
    assert_eq!(one(&c).rev, 0);
    // 늦은 몫(멈춰 있던 표본 — 구간이 닫은 시간 안)
    c.observe(read(Q1, t(40), 1, &[], &[("tap0", tap(0, 13, 3))]));
    let late = c
        .open_usage(&[VM])
        .into_iter()
        .find(|s| s.rev == 1)
        .unwrap();
    assert_eq!(late.net_rx_packets, 13);
    assert!(late.quality.has(Quality::LATE));
    assert_eq!(c.seal(close + 10 * SEC).unwrap(), 1);
    assert_eq!(c.outbox_len(), 2);
}

/// 많은 VM은 시간마다 256칸씩 나눠 낸다.
#[test]
fn a_big_hour_is_split_into_meter_batches() {
    let dir = tempfile::tempdir().unwrap();
    let c = collector(dir.path());
    let vms: Vec<Uuid> = (0..600u128).map(|i| Uuid::from_u128(1000 + i)).collect();
    let readings = |at, cpu| {
        vms.iter()
            .map(|vm| Reading {
                vm: *vm,
                ..read(Q1, at, cpu, &[], &[])
            })
            .collect::<Vec<_>>()
    };
    let all: HashSet<Uuid> = vms.iter().copied().collect();
    c.observe_tick(readings(T0 + 15 * SEC, 1), &all);
    assert_eq!(c.seal((H + 1) * MS_PER_HOUR + SEAL_AFTER_MS).unwrap(), 600);
    let st = c.state.lock().unwrap();
    let sizes: Vec<usize> = st.outbox.values().map(|b| b.slots.len()).collect();
    assert_eq!(sizes, [256, 256, 88]);
}

/// 내는 곳: 처음 `fail`번은 리더가 없고 그 뒤로는 받는다.
struct Sink {
    fail: AtomicUsize,
    got: Mutex<Vec<(u64, u64, Vec<UsageSlot>)>>,
}

#[async_trait::async_trait]
impl MeterSink for Sink {
    async fn send(
        &self,
        hour: u64,
        sent_at_ms: u64,
        slots: Vec<UsageSlot>,
    ) -> Result<bool, String> {
        // `fetch_update`는 새 툴체인에서 deprecated이고 `try_update`는 옛 툴체인에 없다.
        let mut cur = self.fail.load(Ordering::Relaxed);
        while cur > 0 {
            match self
                .fail
                .compare_exchange(cur, cur - 1, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => return Err("no leader".into()),
                Err(now) => cur = now,
            }
        }
        self.got.lock().unwrap().push((hour, sent_at_ms, slots));
        Ok(true)
    }
}

/// 대기열 다시 내기: 리더가 없으면 파일로 남아(데몬을 다시 켜도) 다음에 내고, 커밋된 뒤에 지운다.
#[tokio::test]
async fn the_outbox_is_resent_until_committed() {
    let dir = tempfile::tempdir().unwrap();
    let close = (H + 1) * MS_PER_HOUR + SEAL_AFTER_MS;
    {
        let c = collector(dir.path());
        c.observe_tick(
            vec![read(Q1, T0 + 15 * SEC, 1, &[], &[("tap0", tap(0, 10, 3))])],
            &live(),
        );
        c.seal(close).unwrap();
        c.checkpoint(close).unwrap();
        let sink = Sink {
            fail: AtomicUsize::new(usize::MAX),
            got: Mutex::default(),
        };
        assert_eq!(c.flush(&sink, close).await, 0);
        assert_eq!(c.outbox_len(), 1);
    }
    // 데몬을 다시 켬: 대기열이 남아 있다(체크포인트에는 열린 칸이 없다 — 두 번 닫지 않음).
    let c = Collector::open(NODE, dir.path(), close + 60 * SEC);
    c.set_enabled(true, close + 60 * SEC);
    assert_eq!(c.outbox_len(), 1);
    assert_eq!(c.seal(close + 60 * SEC).unwrap(), 0);
    let sink = Sink {
        fail: AtomicUsize::new(1),
        got: Mutex::default(),
    };
    assert_eq!(c.flush(&sink, close + 60 * SEC).await, 0);
    assert_eq!(c.flush(&sink, close + 70 * SEC).await, 1);
    let got = sink.got.lock().unwrap().clone();
    assert_eq!(got.len(), 1);
    // 보낸 시각은 낼 때의 시계(리더가 시계 차를 견준다)
    assert_eq!((got[0].0, got[0].1), (H, close + 70 * SEC));
    assert_eq!(got[0].2[0].net_rx_packets, 10);
    assert_eq!(c.outbox_len(), 0);
    assert_eq!(
        std::fs::read_dir(dir.path().join(OUTBOX_DIR))
            .unwrap()
            .count(),
        0
    );
    assert!(c.open_usage(&[]).is_empty());
}

/// 남의 체크포인트(다른 노드)나 깨진 파일은 버리고 지금부터 센다.
#[test]
fn a_foreign_or_broken_checkpoint_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    {
        let c = collector(dir.path());
        c.observe_tick(vec![read(Q1, T0 + 15 * SEC, 1, &[], &[])], &live());
        c.checkpoint(T0 + 16 * SEC).unwrap();
    }
    let other = Collector::open(Uuid::from_u128(0xB), dir.path(), T0 + 20 * SEC);
    assert!(other.pid_of(VM).is_none());
    std::fs::write(dir.path().join(CHECKPOINT_FILE), b"{junk").unwrap();
    let broken = Collector::open(NODE, dir.path(), T0 + 20 * SEC);
    assert!(broken.pid_of(VM).is_none());
}

// ---- 계획 93-3: VM 전력 몫의 적분 ----

/// 시험 강도: 앞 30분 400 g/kWh, 뒤 30분 800 g/kWh
fn intensity() -> Intensity {
    Arc::new(|ms: u64| {
        Some(if ms % MS_PER_HOUR < MS_PER_HOUR / 2 {
            400.0
        } else {
            800.0
        })
    })
}

/// 전력을 단 읽기(W)
fn powered(at_ms: u64, cpu_s: u64, watts: u64) -> Reading {
    Reading {
        power_mw: Some(watts * 1_000),
        ..read(Q1, at_ms, cpu_s, &[], &[])
    }
}

fn energy_collector(dir: &Path) -> Collector {
    let c = collector(dir);
    c.set_energy(Some(intensity()));
    c
}

/// 5초 표본 W × 간격을 시간 칸에 쌓고 같은 표본 시각의 강도로 탄소. 전력 없는 표본은 아무것도 더하지 않고, 첫 표본(기준
/// 없음)의 몫은 버린다. 1 mWh보다 작은 나머지는 다음 표본으로 넘겨 버리지 않는다.
#[test]
fn power_is_integrated_over_the_interval_with_the_samples_intensity() {
    let dir = tempfile::tempdir().unwrap();
    let c = energy_collector(dir.path());
    // 첫 표본(켠 뒤 처음 — 칸은 열리지만 전력 구간 없음)
    c.observe_tick(vec![powered(T0 + 15 * SEC, 1, 360)], &live());
    assert_eq!(one(&c).energy_mwh, 0);
    // 360 W × 5초 = 500 mWh, 두 번 = 1,000 mWh, 탄소 1 Wh × 400 g/kWh = 400 mg
    c.observe_tick(vec![powered(T0 + 20 * SEC, 2, 360)], &live());
    c.observe_tick(vec![powered(T0 + 25 * SEC, 3, 360)], &live());
    // 전력 없는 표본: 측정 시간은 늘고 에너지는 그대로
    c.observe_tick(vec![read(Q1, T0 + 30 * SEC, 4, &[], &[])], &live());
    let s = one(&c);
    assert_eq!((s.energy_mwh, s.co2_mg), (1_000, 400));
    assert!(!s.quality.has(Quality::POWER_ESTIMATED));
    // 1 W × 5초 = 1.39 mWh — 열두 번이면 16.7 mWh(표본마다 내림하면 12)
    for i in 1..=12 {
        c.observe_tick(vec![powered(T0 + (30 + 5 * i) * SEC, 4, 1)], &live());
    }
    assert_eq!(one(&c).energy_mwh, 1_016);
    // 뒤 30분(800 g/kWh): 720 W × 5초 = 1 Wh → 탄소 800 mg 더
    let late = T0 + MS_PER_HOUR / 2 + 60 * SEC;
    c.observe_tick(vec![powered(late, 5, 0)], &live());
    c.observe_tick(vec![powered(late + 5 * SEC, 6, 720)], &live());
    let s = one(&c);
    assert_eq!(s.energy_mwh, 2_016);
    assert_eq!(s.co2_mg, 400 + 6 + 800);
}

/// 정시를 넘는 구간은 시간 비율로 두 칸에 나뉜다(합 그대로).
#[test]
fn power_across_the_hour_is_split_by_time() {
    let dir = tempfile::tempdir().unwrap();
    let c = energy_collector(dir.path());
    let end = T0 + MS_PER_HOUR;
    c.observe_tick(vec![powered(end - 2 * SEC, 10, 0)], &live());
    c.observe_tick(vec![powered(end + 3 * SEC, 11, 360)], &live());
    let mut s = slots(&c);
    s.sort_by_key(|s| s.hour);
    assert_eq!(s.len(), 2);
    // 360 W: 2초 → 200 mWh, 3초 → 300 mWh. 강도는 표본 시각(다음 시간 앞 30분 — 400 g/kWh)으로 둘 다.
    assert_eq!((s[0].hour, s[0].energy_mwh), (H, 200));
    assert_eq!((s[1].hour, s[1].energy_mwh), (H + 1, 300));
    assert_eq!(s[0].co2_mg + s[1].co2_mg, 200);
}

/// QEMU가 바뀌면(새 인스턴스) 새 칸이고 그 첫 구간의 전력은 버린다. 추정 원천이면 `power_estimated`.
#[test]
fn a_new_instance_starts_without_power_and_estimates_are_marked() {
    let dir = tempfile::tempdir().unwrap();
    let c = energy_collector(dir.path());
    c.observe_tick(vec![powered(T0 + 15 * SEC, 1, 0)], &live());
    let mut r = powered(T0 + 20 * SEC, 2, 360);
    r.power_estimated = true;
    c.observe_tick(vec![r], &live());
    let q2 = Qemu {
        pid: 200,
        started_ms: T0 + 22 * SEC,
    };
    c.observe_tick(
        vec![Reading {
            power_mw: Some(360_000),
            ..read(q2, T0 + 25 * SEC, 1, &[], &[])
        }],
        &live(),
    );
    let mut s = slots(&c);
    s.sort_by_key(|s| s.instance);
    assert_eq!(s.len(), 2);
    assert_eq!(s[0].energy_mwh, 500);
    assert!(s[0].quality.has(Quality::POWER_ESTIMATED));
    assert_eq!(s[1].energy_mwh, 0);
    assert!(!s[1].quality.has(Quality::POWER_ESTIMATED));
}

/// 기능이 모두에게 없으면(또는 강도 모름) 칸을 쓰지 않는다 — 옛 칸 바이트 그대로. 강도를 모르면 kWh만.
#[tokio::test]
async fn without_the_feature_slots_stay_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let c = collector(dir.path());
    c.observe_tick(vec![powered(T0 + 15 * SEC, 1, 0)], &live());
    c.observe_tick(vec![powered(T0 + 20 * SEC, 2, 360)], &live());
    let s = one(&c);
    assert_eq!((s.energy_mwh, s.co2_mg), (0, 0));
    let json = serde_json::to_string(&s).unwrap();
    assert!(!json.contains("energy") && !json.contains("co2"));

    c.set_energy(Some(Arc::new(|_| None)));
    c.observe_tick(vec![powered(T0 + 25 * SEC, 3, 360)], &live());
    assert_eq!((one(&c).energy_mwh, one(&c).co2_mg), (500, 0));

    // 쌓은 뒤 기능이 사라지면(옛 노드가 들어옴) 낼 때 전력 칸을 뺀다.
    c.set_energy(None);
    let close = (H + 1) * MS_PER_HOUR + SEAL_AFTER_MS;
    c.seal(close).unwrap();
    let sink = Sink {
        fail: AtomicUsize::new(0),
        got: Mutex::default(),
    };
    assert_eq!(c.flush(&sink, close).await, 1);
    let got = sink.got.lock().unwrap().clone();
    assert_eq!(
        (got[0].2[0].energy_mwh, got[0].2[0].cpu_ns),
        (0, 3_000_000_000)
    );
}

/// 나머지는 체크포인트에 남아 다시 켜도 잃지 않는다.
#[test]
fn the_remainder_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    {
        let c = energy_collector(dir.path());
        c.observe_tick(vec![powered(T0 + 15 * SEC, 1, 0)], &live());
        // 2 W × 5초 = 2.78 mWh → 2, 나머지 0.78
        c.observe_tick(vec![powered(T0 + 20 * SEC, 2, 2)], &live());
        c.checkpoint(T0 + 21 * SEC).unwrap();
    }
    let c = Collector::open(NODE, dir.path(), T0 + 22 * SEC);
    c.set_enabled(true, T0 + 22 * SEC);
    c.set_energy(Some(intensity()));
    assert_eq!(one(&c).energy_mwh, 2);
    c.observe_tick(vec![powered(T0 + 25 * SEC, 3, 2)], &live());
    assert_eq!(one(&c).energy_mwh, 5);
}

/// 계획 94-7: GPU 할당(풀, 프로필)마다 구간의 초를 같은 시간 칸 나눔으로 쌓는다(이어진 조각의 합 = 구간의 초). 기능 `gpu`가
/// 모두에게 없으면 낼 때 GPU 줄을 뺀다.
#[tokio::test]
async fn gpu_seconds_follow_the_hour_split_and_need_the_feature() {
    let dir = tempfile::tempdir().unwrap();
    let c = collector(dir.path());
    let end = T0 + MS_PER_HOUR;
    let gpus = vec![
        ("a100".to_string(), None),
        ("mig".to_string(), Some("1g.10gb".to_string())),
    ];
    let at = |ms, cpu| Reading {
        gpus: gpus.clone(),
        ..read(Q1, ms, cpu, &[], &[])
    };
    c.observe_tick(vec![at(end - 2 * SEC, 10)], &live());
    c.observe_tick(vec![at(end + 3_500, 11)], &live());
    let mut s = slots(&c);
    s.sort_by_key(|s| s.hour);
    assert_eq!(s.len(), 2);
    let secs = |s: &UsageSlot| s.gpu.iter().map(|g| g.seconds).collect::<Vec<_>>();
    // 첫 칸: 켠 뒤(T0+10초)부터 정시까지, 둘째 칸: 정시부터 3.5초 → 3초(남은 0.5초는 다음 조각과 이어 센다)
    assert_eq!(secs(&s[0]), [3590, 3590]);
    assert_eq!(secs(&s[1]), [3, 3]);
    assert_eq!(s[1].gpu[1].profile.as_deref(), Some("1g.10gb"));
    c.observe_tick(vec![at(end + 5 * SEC, 12)], &live());
    let mut s = slots(&c);
    s.sort_by_key(|s| s.hour);
    assert_eq!(secs(&s[1]), [5, 5]);

    // 기능이 모두에게 없으면 낼 때 뺀다.
    let close = (H + 2) * MS_PER_HOUR + SEAL_AFTER_MS;
    c.seal(close).unwrap();
    let sink = Sink {
        fail: AtomicUsize::new(0),
        got: Mutex::default(),
    };
    c.flush(&sink, close).await;
    assert!(
        sink.got
            .lock()
            .unwrap()
            .iter()
            .all(|(_, _, s)| s.iter().all(|s| s.gpu.is_empty()))
    );
}

/// 기능이 있으면 GPU 줄을 그대로 낸다.
#[tokio::test]
async fn gpu_seconds_are_sent_with_the_feature() {
    let dir = tempfile::tempdir().unwrap();
    let c = collector(dir.path());
    c.set_gpu(true);
    let at = |ms, cpu| Reading {
        gpus: vec![("a100".to_string(), None)],
        ..read(Q1, ms, cpu, &[], &[])
    };
    c.observe_tick(vec![at(T0 + 15 * SEC, 1)], &live());
    c.observe_tick(vec![at(T0 + 20 * SEC, 2)], &live());
    let close = (H + 1) * MS_PER_HOUR + SEAL_AFTER_MS;
    c.seal(close).unwrap();
    let sink = Sink {
        fail: AtomicUsize::new(0),
        got: Mutex::default(),
    };
    assert_eq!(c.flush(&sink, close).await, 1);
    let got = sink.got.lock().unwrap().clone();
    assert_eq!(got[0].2[0].gpu[0].seconds, 10);
}
