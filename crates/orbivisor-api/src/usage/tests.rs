//! 사용량 셈·기간·내보내기의 단위 시험(계획 87-4). 끝점 전체는 `tests/usage.rs`.

use std::collections::BTreeMap;

use orbivisor_cluster::metering::ActiveRange;
use orbivisor_types::metering::{
    BillingShape, EventKind, MS_PER_DAY, MS_PER_HOUR, MeterEvent, Power, Quality, Shape, UsageSlot,
    UsageTotals,
};
use uuid::Uuid;

use super::calc::{self, Acc, OpenSlots, VmCalc, Window};
use super::export::{self, Cell, Format, Table};
use super::*;

/// 2026-11-01 00:00 UTC
const T0: u64 = 1_793_491_200_000;
const H: u64 = MS_PER_HOUR;

fn shape(vcpus: u32, folder: Option<Uuid>) -> BillingShape {
    BillingShape {
        power: Power::Running,
        vcpus,
        memory_mib: 1024,
        configured_vcpus: None,
        configured_memory_mib: None,
        cpu_policy: Default::default(),
        hugepages: None,
        disks: vec![],
        nics: 1,
        nics_tap: 1,
        folder,
        name: "web".into(),
        template: false,
        node: None,
    }
}

fn event(index: u64, at: u64, kind: EventKind, s: BillingShape) -> MeterEvent {
    MeterEvent {
        subject: Uuid::from_u128(1),
        at_ms: at,
        raft_index: index,
        kind,
        shape: Shape::Vm(s),
        folder_path: None,
        changed_by: None,
        approx_time: false,
    }
}

fn always() -> Vec<(u64, u64)> {
    vec![(0, u64::MAX)]
}

/// 롤링 1시간을 13:47에 물으면 할당은 12:47부터 ms로, 사용 칸은 13:00 칸부터 지금까지(설계 §7.1 "13:00 ~ 지금").
#[test]
fn usage_window_takes_the_hours_that_start_inside() {
    let now = T0 + 13 * H + 47 * 60_000;
    let w = Window::new(now - H, now, now);
    assert_eq!((w.first_hour, w.end_hour), (T0 / H + 13, T0 / H + 14));
    assert_eq!(w.usage_from_ms, T0 + 13 * H);
    assert_eq!(w.usage_until_ms, now);
    assert_eq!(
        w.days(),
        Some(((T0 / MS_PER_DAY) as u32, (T0 / MS_PER_DAY) as u32))
    );
    // 정시 창
    let w = Window::new(T0, T0 + MS_PER_DAY, T0 + 10 * MS_PER_DAY);
    assert_eq!(w.end_hour - w.first_hour, 24);
    assert_eq!(w.usage_until_ms, T0 + MS_PER_DAY);
}

/// 고정 기간·사용자 지정 기간과 시간대(Asia/Seoul 이번 달은 UTC 전날 15:00에 시작), 잘못된 조건은 400.
#[test]
fn periods_resolve_in_the_time_zone() {
    // 2026-12-04 03:00 UTC = 서울 12:00
    let now = T0 + 33 * MS_PER_DAY + 3 * H;
    let q = |period: &str, tz: &str| UsageQuery {
        period: Some(period.into()),
        tz: Some(tz.into()),
        ..UsageQuery::default()
    };
    let r = range_of(&q("this_month", "Asia/Seoul"), now).unwrap();
    // 서울 2026-12-01 00:00 = 2026-11-30 15:00 UTC
    assert_eq!(r.from_ms, T0 + 29 * MS_PER_DAY + 15 * H);
    assert_eq!(r.until_ms, now);
    let r = range_of(&q("prev_month", "UTC"), now).unwrap();
    assert_eq!((r.from_ms, r.until_ms), (T0, T0 + 30 * MS_PER_DAY));
    // 기본은 이번 달(UTC)
    let r = range_of(&UsageQuery::default(), now).unwrap();
    assert_eq!(r.from_ms, T0 + 30 * MS_PER_DAY);
    let custom = UsageQuery {
        from: Some("2026-11-01T00:00:00Z".into()),
        until: Some((T0 + 5 * MS_PER_DAY).to_string()),
        ..UsageQuery::default()
    };
    let r = range_of(&custom, now).unwrap();
    assert_eq!(
        (r.from_ms, r.until_ms, r.tz.as_str()),
        (T0, T0 + 5 * MS_PER_DAY, "UTC")
    );
    // 끝이 지금 뒤면 지금
    let future = UsageQuery {
        from: Some(T0.to_string()),
        until: Some((now + MS_PER_DAY).to_string()),
        ..UsageQuery::default()
    };
    assert_eq!(range_of(&future, now).unwrap().until_ms, now);
    for bad in [
        UsageQuery {
            period: Some("1mo".into()),
            from: Some(T0.to_string()),
            ..UsageQuery::default()
        },
        UsageQuery {
            period: Some("fortnight".into()),
            ..UsageQuery::default()
        },
        q("today", "Mars/Olympus"),
        UsageQuery {
            from: Some((now + 1).to_string()),
            ..UsageQuery::default()
        },
        UsageQuery {
            from: Some("0".into()),
            ..UsageQuery::default()
        },
        UsageQuery {
            from: Some("yesterday".into()),
            ..UsageQuery::default()
        },
    ] {
        let e = range_of(&bad, now).unwrap_err();
        assert_eq!(e.status, StatusCode::BAD_REQUEST, "{bad:?}: {}", e.message);
    }
}

/// 계량을 끈 동안(켜진 구간 밖)은 할당 구간에서 빠진다(87-3이 남긴 고리) — 끄기 전 마지막 사건이 끈 동안까지 이어지지 않는다.
#[test]
fn segments_are_cut_by_the_metering_on_ranges() {
    let events = vec![event(1, T0, EventKind::Created, shape(2, None))];
    let w = Window::new(T0, T0 + 4 * MS_PER_DAY, T0 + 10 * MS_PER_DAY);
    let active = calc::active_ms(&[
        ActiveRange {
            from_index: 1,
            from_ms: T0,
            until_index: Some(5),
            until_ms: Some(T0 + MS_PER_DAY),
        },
        ActiveRange {
            from_index: 9,
            from_ms: T0 + 3 * MS_PER_DAY,
            until_index: None,
            until_ms: None,
        },
    ]);
    let segs = calc::vm_segments(&events, &BTreeMap::new(), &w, &active);
    assert_eq!(segs.len(), 2);
    let mut acc = Acc::default();
    for s in &segs {
        acc.add(&s.acc);
    }
    assert_eq!(acc.alloc.present_ms, 2 * MS_PER_DAY);
    assert_eq!(acc.alloc.vcpu_hours_milli(true), 2 * 48 * 1000);
}

/// 시간 칸은 그 시간과 겹치는 첫 구간(정시의 폴더)에 든다. 겹치는 구간이 없으면 가까운 앞 구간.
#[test]
fn an_hour_lands_in_the_segment_it_started_in() {
    let (a, b) = (Uuid::from_u128(10), Uuid::from_u128(11));
    let events = vec![
        event(1, T0, EventKind::Created, shape(1, Some(a))),
        event(
            2,
            T0 + 10 * H + H / 2,
            EventKind::Changed,
            shape(1, Some(b)),
        ),
    ];
    let w = Window::new(T0, T0 + MS_PER_DAY, T0 + MS_PER_DAY);
    let mut calc = VmCalc::new(
        calc::vm_segments(&events, &BTreeMap::new(), &w, &always()),
        true,
    );
    let t = UsageTotals {
        net_rx_packets: 1,
        measured_ms: H,
        ..UsageTotals::default()
    };
    for h in 0..24 {
        calc.add(T0 / H + h, &t);
    }
    // 0~10시(11칸)는 a, 11~23시(13칸)는 b
    assert_eq!(calc.segs[0].acc.usage.net_rx_packets, 11);
    assert_eq!(calc.segs[1].acc.usage.net_rx_packets, 13);
    assert_eq!(calc::seg_of_hour(&calc.segs, T0 / H + 100), Some(1));
    assert_eq!(calc::seg_of_hour(&calc.segs, T0 / H - 5), Some(0));
    // 단계 막대(날 하나)의 합 = 전체
    let p = orbivisor_types::metering::periods(T0, T0 + MS_PER_DAY, Step::Hour, "UTC").unwrap();
    let bars = calc::bars(&calc, &[true, true], &p.periods, &w);
    assert_eq!(bars.len(), 24);
    assert_eq!(bars.iter().map(|b| b.usage.net_rx_packets).sum::<u64>(), 24);
    assert_eq!(
        bars.iter().map(|b| b.alloc.vcpu_ms_running).sum::<u128>(),
        u128::from(MS_PER_DAY)
    );
    // 가린 구간의 몫은 막대에서도 빠진다.
    let bars = calc::bars(&calc, &[true, false], &p.periods, &w);
    assert_eq!(bars.iter().map(|b| b.usage.net_rx_packets).sum::<u64>(), 11);
}

/// 장부 칸과 열린 칸: 같은 열쇠면 높은 rev, 같으면 장부. 남은 열린 칸은 열쇠 차례.
#[test]
fn open_slots_merge_with_the_ledger_by_key_and_rev() {
    let slot = |hour: u64, rev: u32, rx: u64| UsageSlot {
        vm: Uuid::from_u128(1),
        hour,
        node: Uuid::from_u128(2),
        instance: 7,
        rev,
        net_rx_packets: rx,
        ..UsageSlot::default()
    };
    let mut open = OpenSlots::new([
        slot(5, 1, 50),
        slot(5, 0, 1),
        slot(6, 0, 60),
        slot(4, 0, 40),
    ]);
    assert!(!open.take_ledger(&slot(5, 0, 5)), "the open slot is newer");
    assert!(
        open.take_ledger(&slot(6, 0, 6)),
        "same rev: the ledger wins"
    );
    assert!(open.take_ledger(&slot(9, 0, 9)));
    let rest = open.rest();
    assert_eq!(
        rest.iter()
            .map(|s| (s.hour, s.net_rx_packets))
            .collect::<Vec<_>>(),
        [(4, 40), (5, 50)]
    );
}

/// 덮음: 잃은 칸(노드가 죽은 시간)은 지어내지 않고 덮음 < 99 %면 `partial`.
#[test]
fn lost_hours_show_as_coverage() {
    let events = vec![event(1, T0, EventKind::Created, shape(1, None))];
    let w = Window::new(T0, T0 + 10 * H, T0 + MS_PER_DAY);
    let mut calc = VmCalc::new(
        calc::vm_segments(&events, &BTreeMap::new(), &w, &always()),
        false,
    );
    for h in 0..9 {
        calc.add(
            T0 / H + h,
            &UsageTotals {
                measured_ms: H,
                quality: Quality(Quality::LATE),
                ..UsageTotals::default()
            },
        );
    }
    let acc = calc.segs[0].acc.clone();
    assert_eq!(acc.coverage_milli(), 900);
    assert_eq!(acc.quality(false).names(), ["partial", "late"]);
    assert_eq!(
        acc.quality(true).names(),
        ["partial", "late", "before_start"]
    );
    let a = UsageAmounts::of(&acc, false);
    assert_eq!(a.coverage, 0.9);
    assert_eq!(a.running_hours, 10.0);
}

/// 볼륨 조각: 붙지 않은 동안·붙은 동안·전부
#[test]
fn volume_pieces_split_by_attachment() {
    assert_eq!(
        calc::merge_ranges(vec![(5, 9), (1, 3), (2, 4)]),
        [(1, 4), (5, 9)]
    );
    assert_eq!(
        calc::split_by(0, 10, &[(1, 4), (5, 9)], false),
        [(0, 1), (4, 5), (9, 10)]
    );
    assert_eq!(
        calc::split_by(0, 10, &[(1, 4), (5, 9)], true),
        [(1, 4), (5, 9)]
    );
    assert_eq!(
        calc::split_by(2, 6, &[(1, 4), (5, 9)], true),
        [(2, 4), (5, 6)]
    );
}

fn small_table() -> Table {
    Table {
        from_ms: T0,
        until_ms: T0 + H,
        tz: "Asia/Seoul".into(),
        usage_from_ms: T0,
        usage_until_ms: T0 + H,
        columns: ["name", "hours", "byte_ms", "folder", "deleted"]
            .map(std::borrow::Cow::Borrowed)
            .to_vec(),
        rows: vec![
            vec![
                Cell::Text("a,\"b\"".into()),
                Cell::Milli(12_345),
                Cell::Big(u128::from(u64::MAX) * 10),
                Cell::Null,
                Cell::Bool(true),
            ],
            vec![
                Cell::Text("c".into()),
                Cell::Milli(5),
                Cell::Int(0),
                Cell::Text("/x".into()),
                Cell::Bool(false),
            ],
        ],
    }
}

/// CSV: RFC 4180 따옴표, 고정 소수 셋째 자리, 빈 칸은 비움, LF. JSON: 열 이름 차례 그대로, 128비트는 글. 흘려 낸 바이트 =
/// 한 번에 만든 글.
#[tokio::test]
async fn export_renders_fixed_columns_and_decimals() {
    let t = small_table();
    let csv = export::render(&t, "vms", Format::Csv);
    assert_eq!(
        csv,
        "name,hours,byte_ms,folder,deleted\n\"a,\"\"b\"\"\",12.345,184467440737095516150,,true\nc,0.005,0,/x,false\n"
    );
    // 수식처럼 시작하는 글은 `'`를 앞에(CSV만 — JSON은 그대로)
    let mut f = small_table();
    f.rows[1][0] = Cell::Text("=HYPERLINK(\"x\")".into());
    f.rows[1][3] = Cell::Text("-1+2".into());
    let csv_f = export::render(&f, "vms", Format::Csv);
    assert!(
        csv_f.ends_with("\n\"'=HYPERLINK(\"\"x\"\")\",0.005,0,'-1+2,false\n"),
        "{csv_f}"
    );
    let json_f = export::render(&f, "vms", Format::Json);
    assert!(
        json_f.contains("\"name\":\"=HYPERLINK(\\\"x\\\")\""),
        "{json_f}"
    );
    let json = export::render(&t, "vms", Format::Json);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["period_from"], "2026-11-01T00:00:00Z");
    assert_eq!(v["tz"], "Asia/Seoul");
    assert_eq!(v["rows"][0]["byte_ms"], "184467440737095516150");
    assert_eq!(v["rows"][1]["hours"], serde_json::json!(0.005));
    assert!(json.contains("\"hours\":12.345,"));
    let keys: Vec<&str> = json
        .lines()
        .nth(1)
        .unwrap()
        .split("\":")
        .filter_map(|s| s.rsplit('"').next())
        .collect();
    assert_eq!(
        &keys[..5],
        ["name", "hours", "byte_ms", "folder", "deleted"]
    );
    use futures_util::StreamExt;
    let mut streamed = Vec::new();
    let mut s = Box::pin(export::stream(small_table(), "vms".into(), Format::Json));
    while let Some(chunk) = s.next().await {
        streamed.extend_from_slice(&chunk.unwrap());
    }
    assert_eq!(String::from_utf8(streamed).unwrap(), json);
}
