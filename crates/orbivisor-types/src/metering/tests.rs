use super::*;
use crate::history::{Actor, ChangeMeta, ChangeSource};
use crate::vm::{Vm, VmSpec, VmStatus};
use serde_json::{Value, json};

const DAY: u64 = MS_PER_DAY;
const HOUR: u64 = MS_PER_HOUR;
/// 2026-11-01 00:00 UTC
const T0: u64 = 1_793_491_200_000;

fn spec(vcpus: u16, memory_mib: u32, disks: &[&str]) -> Value {
    json!({
        "cpu": { "cores": vcpus, "max_vcpus": 8 },
        "memory_mib": memory_mib,
        "max_memory_mib": 8192,
        "machine": "virt",
        "disks": disks.iter().map(|d| json!({ "volume": d, "bus": "virtio-blk" })).collect::<Vec<_>>(),
        "nics": [
            { "network": "vmbr", "model": "virtio" },
            { "network": "user", "model": "virtio" }
        ],
    })
}

fn hardware(boot_vcpus: u16, vcpus: u16, memory_mib: u32, plugged: u32, disks: &[&str]) -> Value {
    json!({
        "cpu": { "cores": boot_vcpus, "max_vcpus": 8 },
        "memory_mib": memory_mib,
        "firmware": "uefi",
        "machine": "virt",
        "layout": { "vcpus": vcpus, "max_memory_mib": 8192, "plugged_mib": plugged, "ports": 4, "boot_disks": 1, "boot_nics": 2 },
        "disks": disks.iter().map(|d| json!({ "volume": d, "bus": "virtio-blk" })).collect::<Vec<_>>(),
        "nics": [
            { "network": "vmbr", "model": "virtio" },
            { "network": "user", "model": "virtio" }
        ],
    })
}

/// 저장된 꼴 그대로(VmSpec·VmStatus로 한 번 왕복 — 보기가 실제 JSON을 푼다)
fn vm(spec: Value, status: Value) -> VmView {
    let spec: VmSpec = serde_json::from_value(spec).unwrap();
    let status: VmStatus = serde_json::from_value(status).unwrap();
    let mut vm: Vm = crate::resource::Resource::new("web-01", spec);
    vm.status = status;
    serde_json::from_value(serde_json::to_value(&vm).unwrap()).unwrap()
}

fn stopped() -> Value {
    json!({ "phase": "stopped", "node": null, "pid": null, "last_error": null, "snapshot": null, "schedule_error": null })
}

fn running(hw: Value) -> Value {
    let mut s = stopped();
    s["phase"] = json!("running");
    s["node"] = json!(Uuid::from_u128(9));
    s["pid"] = json!(42);
    s["hardware"] = hw;
    s
}

fn ids(name: &str) -> Option<Uuid> {
    match name {
        "root" => Some(Uuid::from_u128(101)),
        "data" => Some(Uuid::from_u128(102)),
        _ => None,
    }
}

#[test]
fn stopped_vm_bills_its_spec() {
    let s = shape_of(&vm(spec(2, 2048, &["root", "gone"]), stopped()), ids);
    assert_eq!(s.power, Power::Stopped);
    assert_eq!((s.vcpus, s.memory_mib), (2, 2048));
    assert_eq!((s.configured_vcpus, s.configured_memory_mib), (None, None));
    // 없는 볼륨 이름은 빠진다.
    assert_eq!(s.disks, vec![Uuid::from_u128(101)]);
    assert_eq!((s.nics, s.nics_tap), (2, 1));
    assert_eq!((s.name.as_str(), s.node), ("web-01", None));
}

#[test]
fn running_vm_bills_the_running_hardware_and_marks_pending_values() {
    // 핫플러그로 2 → 3 vCPU, 스펙은 4(다음 재시작 때) — 실효 3, 보류 4.
    let v = vm(
        spec(4, 2048, &["root"]),
        running(hardware(2, 3, 2048, 0, &["root"])),
    );
    let s = shape_of(&v, ids);
    assert_eq!(s.power, Power::Running);
    assert_eq!((s.vcpus, s.configured_vcpus), (3, Some(4)));
    assert_eq!((s.memory_mib, s.configured_memory_mib), (2048, None));
    assert_eq!(s.node, Some(Uuid::from_u128(9)));
    // 줄이기 실패로 도는 메모리(2048 + 1024 꽂음)가 스펙(2048)보다 크다 — 실효는 도는 값.
    let v = vm(
        spec(2, 2048, &["root"]),
        running(hardware(2, 2, 2048, 1024, &["root"])),
    );
    let s = shape_of(&v, ids);
    assert_eq!((s.memory_mib, s.configured_memory_mib), (3072, Some(2048)));
    // 실행 중 붙인 디스크는 도는 QEMU의 것(스펙에만 있는 것은 아직 아님).
    let v = vm(
        spec(2, 2048, &["root", "data"]),
        running(hardware(2, 2, 2048, 0, &["root"])),
    );
    assert_eq!(shape_of(&v, ids).disks, vec![Uuid::from_u128(101)]);
}

#[test]
fn writes_that_do_not_change_the_bill_make_no_event() {
    let a = vm(
        spec(2, 2048, &["root"]),
        running(hardware(2, 2, 2048, 0, &["root"])),
    );
    // 같은 값 쓰기
    assert_eq!(
        diff(Some(&shape_of(&a, ids)), Some(&shape_of(&a, ids))),
        None
    );
    // 청구와 무관한 status 칸(오류·복제 상태·TPM 해시·게스트 OS)만 바뀜
    let mut status = running(hardware(2, 2, 2048, 0, &["root"]));
    status["last_error"] = json!("boom");
    status["guest_os"] = json!("Debian GNU/Linux 13");
    status["tpm_sha256"] = json!("ab");
    status["replication"] = json!([]);
    let b = vm(spec(2, 2048, &["root"]), status);
    assert_eq!(
        diff(Some(&shape_of(&a, ids)), Some(&shape_of(&b, ids))),
        None
    );
    // 원하는 전원(spec.power)만 바뀜(HA·reconciler가 실제로 켜기 전)
    let mut sp = spec(2, 2048, &["root"]);
    sp["power"] = json!("stopped");
    let c = vm(sp, running(hardware(2, 2, 2048, 0, &["root"])));
    assert_eq!(
        diff(Some(&shape_of(&a, ids)), Some(&shape_of(&c, ids))),
        None
    );
}

/// 설계 §6.1 쓰기 길(C1~C14)의 앞/뒤 모양 → 사건 0/1개
#[test]
fn write_paths_make_one_event_each() {
    let stopped_vm = vm(spec(1, 2048, &["root"]), stopped());
    let s0 = shape_of(&stopped_vm, ids);
    // C1 만들기
    assert_eq!(diff(None, Some(&s0)), Some(EventKind::Created));
    // C2 꺼진 VM의 스펙 고치기(vCPU·메모리·디스크 붙이기·NIC·폴더) — 실효가 바뀜
    for changed in [
        spec(2, 2048, &["root"]),
        spec(1, 4096, &["root"]),
        spec(1, 2048, &["root", "data"]),
        {
            let mut s = spec(1, 2048, &["root"]);
            s["folder"] = json!(Uuid::from_u128(5));
            s
        },
        {
            let mut s = spec(1, 2048, &["root"]);
            s["nics"] = json!([]);
            s
        },
    ] {
        let s1 = shape_of(&vm(changed, stopped()), ids);
        assert_eq!(diff(Some(&s0), Some(&s1)), Some(EventKind::Changed));
    }
    // C4 켜기
    let on = shape_of(
        &vm(
            spec(1, 2048, &["root"]),
            running(hardware(1, 1, 2048, 0, &["root"])),
        ),
        ids,
    );
    assert_eq!(diff(Some(&s0), Some(&on)), Some(EventKind::Changed));
    assert_eq!(on.power, Power::Running);
    // C2 도는 VM의 스펙 고치기(핫플러그 전) — 보류 값만 바뀜(그래도 사건: 화면이 "다음 재시작 때"를 보인다)
    let pending = shape_of(
        &vm(
            spec(2, 2048, &["root"]),
            running(hardware(1, 1, 2048, 0, &["root"])),
        ),
        ids,
    );
    assert_eq!(diff(Some(&on), Some(&pending)), Some(EventKind::Changed));
    assert_eq!((pending.vcpus, pending.configured_vcpus), (1, Some(2)));
    // C3 핫플러그가 실효를 바꿈
    let plugged = shape_of(
        &vm(
            spec(2, 2048, &["root"]),
            running(hardware(1, 2, 2048, 0, &["root"])),
        ),
        ids,
    );
    assert_eq!(
        diff(Some(&pending), Some(&plugged)),
        Some(EventKind::Changed)
    );
    assert_eq!((plugged.vcpus, plugged.configured_vcpus), (2, None));
    // C3 디스크 핫플러그(붙이기·떼기)
    let attached = shape_of(
        &vm(
            spec(2, 2048, &["root", "data"]),
            running(hardware(1, 2, 2048, 0, &["root", "data"])),
        ),
        ids,
    );
    assert_eq!(attached.disks.len(), 2);
    assert_eq!(
        diff(Some(&plugged), Some(&attached)),
        Some(EventKind::Changed)
    );
    // C13 마이그레이션: 노드만 바뀜(사건은 있되 값은 그대로)
    let mut moved_status = running(hardware(1, 2, 2048, 0, &["root", "data"]));
    moved_status["node"] = json!(Uuid::from_u128(10));
    let moved = shape_of(&vm(spec(2, 2048, &["root", "data"]), moved_status), ids);
    assert_eq!(
        diff(Some(&attached), Some(&moved)),
        Some(EventKind::Changed)
    );
    assert_eq!(
        (moved.vcpus, moved.memory_mib),
        (attached.vcpus, attached.memory_mib)
    );
    // C4 끄기(크래시 포함): 재시작으로 보류 값이 실효가 된다
    let off = shape_of(&vm(spec(4, 2048, &["root", "data"]), stopped()), ids);
    assert_eq!((off.power, off.vcpus), (Power::Stopped, 4));
    // C14 지우기
    assert_eq!(
        diff(Some(&off), None::<&BillingShape>),
        Some(EventKind::Deleted)
    );
}

#[test]
fn volume_shapes_follow_size_pool_and_kind() {
    let view = |size: u64, base: Option<Uuid>| -> VolumeView {
        serde_json::from_value(json!({
            "name": "root",
            "spec": { "pool": "local", "size_bytes": size, "format": "qcow2", "base": base },
            "status": { "phase": "ready", "allocated_bytes": null, "attached_to": null, "node": null }
        }))
        .unwrap()
    };
    let pool = Some((
        Uuid::from_u128(7),
        "dir".to_string(),
        Some(Uuid::from_u128(8)),
    ));
    let a = volume_shape(&view(10 << 30, None), pool.clone());
    assert_eq!(a.pool.id, Some(Uuid::from_u128(7)));
    assert_eq!(a.pool.backend.as_deref(), Some("dir"));
    assert_eq!(a.folder, Some(Uuid::from_u128(8)));
    assert!(!a.linked);
    // C5 늘리기
    let b = volume_shape(&view(20 << 30, None), pool.clone());
    assert_eq!(diff(Some(&a), Some(&b)), Some(EventKind::Changed));
    // 연결 복제
    assert!(volume_shape(&view(10 << 30, Some(Uuid::from_u128(1))), pool).linked);
    // 풀 기록이 없으면 이름만
    let c = volume_shape(&view(10 << 30, None), None);
    assert_eq!((c.pool.id, c.pool.name.as_str()), (None, "local"));
}

fn event(index: u64, at_ms: u64, kind: EventKind, shape: Shape) -> MeterEvent {
    MeterEvent {
        subject: Uuid::from_u128(1),
        at_ms,
        raft_index: index,
        kind,
        shape,
        folder_path: None,
        changed_by: None,
        approx_time: false,
    }
}

fn vm_at(vcpus: u32, memory_mib: u32, power: Power, disks: &[u128]) -> Shape {
    Shape::Vm(BillingShape {
        power,
        vcpus,
        memory_mib,
        configured_vcpus: None,
        configured_memory_mib: None,
        cpu_policy: CpuPolicy::Shared,
        hugepages: None,
        disks: disks.iter().map(|d| Uuid::from_u128(*d)).collect(),
        nics: 1,
        nics_tap: 1,
        folder: None,
        name: "web-01".into(),
        template: false,
        node: None,
    })
}

fn vol_at(size_gib: u64) -> Shape {
    Shape::Volume(VolumeShape {
        size_bytes: size_gib << 30,
        pool: PoolRef {
            id: None,
            name: "local".into(),
            backend: None,
        },
        format: ImageFormat::Qcow2,
        linked: false,
        content: VolumeContent::Disk,
        folder: None,
        name: "root".into(),
    })
}

/// 주인의 예: 1 vCPU로 쓰다가 3일째부터 2 vCPU. 한 달(30일) 동안 돌았다.
#[test]
fn one_then_two_vcpus_from_day_three() {
    let events = vec![
        event(
            10,
            T0,
            EventKind::Created,
            vm_at(1, 2048, Power::Running, &[]),
        ),
        event(
            20,
            T0 + 3 * DAY,
            EventKind::Changed,
            vm_at(2, 2048, Power::Running, &[]),
        ),
    ];
    let segs = vm_spans(&events, T0, T0 + 30 * DAY);
    assert_eq!(segs.len(), 2);
    assert_eq!(
        (segs[0].from_ms, segs[0].until_ms, segs[0].value.vcpus),
        (T0, T0 + 3 * DAY, 1)
    );
    assert_eq!(segs[1].value.vcpus, 2);
    let t = alloc_totals(&segs, &[]);
    // 3일 × 24 × 1 + 27일 × 24 × 2 = 72 + 1296 = 1368 vCPU·시간
    assert_eq!(t.vcpu_hours_milli(true), 1_368_000);
    assert_eq!(fmt3(t.vcpu_hours_milli(true)), "1368.000");
    assert_eq!(t.running_hours_milli(), 720_000);
    // 2 GiB × 720시간
    assert_eq!(fmt3(t.memory_gib_hours_milli(false)), "1440.000");
    // 기간이 사건 뒤에서 시작하면 앞 사건이 첫 구간의 값이다.
    let segs = vm_spans(&events, T0 + 5 * DAY, T0 + 6 * DAY);
    assert_eq!(segs.len(), 1);
    assert_eq!((segs[0].value.vcpus, segs[0].len_ms()), (2, DAY));
}

#[test]
fn stopped_and_deleted_spans() {
    let events = vec![
        event(
            1,
            T0,
            EventKind::Created,
            vm_at(2, 1024, Power::Stopped, &[]),
        ),
        event(
            2,
            T0 + HOUR,
            EventKind::Changed,
            vm_at(2, 1024, Power::Running, &[]),
        ),
        event(
            3,
            T0 + 3 * HOUR,
            EventKind::Changed,
            vm_at(2, 1024, Power::Stopped, &[]),
        ),
        event(
            4,
            T0 + 4 * HOUR,
            EventKind::Deleted,
            vm_at(2, 1024, Power::Stopped, &[]),
        ),
    ];
    let segs = vm_spans(&events, T0, T0 + 10 * HOUR);
    assert_eq!(segs.len(), 3);
    let t = alloc_totals(&segs, &[]);
    assert_eq!((t.present_ms, t.running_ms), (4 * HOUR, 2 * HOUR));
    assert_eq!(t.vcpu_ms_allocated, 2 * u128::from(4 * HOUR));
    assert_eq!(t.vcpu_ms_running, 2 * u128::from(2 * HOUR));
    // 같은 id로 살리면 지운 구간 뒤 새 구간
    let mut again = events.clone();
    again.push(event(
        5,
        T0 + 6 * HOUR,
        EventKind::Created,
        vm_at(1, 1024, Power::Stopped, &[]),
    ));
    let segs = vm_spans(&again, T0, T0 + 10 * HOUR);
    assert_eq!(segs.len(), 4);
    assert_eq!(
        (segs[3].from_ms, segs[3].until_ms),
        (T0 + 6 * HOUR, T0 + 10 * HOUR)
    );
}

/// VM 붙음 ∩ 볼륨 크기: 둘째 날 붙이고, 셋째 날 10 → 20 GiB, 다섯째 날 뗀다. 꺼져 있어도 센다.
#[test]
fn disk_hours_join_attachment_and_size() {
    let vm_events = vec![
        event(
            1,
            T0,
            EventKind::Created,
            vm_at(1, 1024, Power::Stopped, &[]),
        ),
        event(
            5,
            T0 + DAY,
            EventKind::Changed,
            vm_at(1, 1024, Power::Stopped, &[101]),
        ),
        event(
            9,
            T0 + 4 * DAY,
            EventKind::Changed,
            vm_at(1, 1024, Power::Stopped, &[]),
        ),
    ];
    let vol_events = vec![
        MeterEvent {
            subject: Uuid::from_u128(101),
            ..event(2, T0, EventKind::Created, vol_at(10))
        },
        MeterEvent {
            subject: Uuid::from_u128(101),
            ..event(7, T0 + 2 * DAY, EventKind::Changed, vol_at(20))
        },
    ];
    let (from, until) = (T0, T0 + 7 * DAY);
    let segs = vm_spans(&vm_events, from, until);
    let mut vols = BTreeMap::new();
    vols.insert(Uuid::from_u128(101), volume_spans(&vol_events, from, until));
    let disks = attach_join(&segs, &vols);
    assert_eq!(disks.len(), 2);
    assert_eq!(
        (disks[0].size_bytes, disks[0].until_ms - disks[0].from_ms),
        (10 << 30, DAY)
    );
    assert_eq!(
        (disks[1].size_bytes, disks[1].until_ms - disks[1].from_ms),
        (20 << 30, 2 * DAY)
    );
    assert_eq!(disks[0].power, Power::Stopped);
    let t = alloc_totals(&segs, &disks);
    // 10 GiB × 24 h + 20 GiB × 48 h = 240 + 960
    assert_eq!(fmt3(t.disk_gib_hours_milli()), "1200.000");
}

/// 반올림은 마지막 한 번: 1/3시간 세 구간의 합은 1.000이지만 따로 반올림해 더하면 0.999
#[test]
fn rounding_happens_once_at_the_end() {
    let third = u128::from(HOUR) / 3;
    let one = round_div3(third, u128::from(HOUR));
    assert_eq!(one, 333);
    assert_eq!(one * 3, 999);
    assert_eq!(round_div3(third * 3 + 1, u128::from(HOUR)), 1000);
    // 반 올림
    assert_eq!(round_div3(1, 2000), 1);
    assert_eq!(round_div3(1, 2001), 0);
    assert_eq!(fmt3(12_345), "12.345");
    assert_eq!(fmt3(5), "0.005");
    assert_eq!(round_div3(5, 0), 0);
}

#[test]
fn coverage_is_measured_over_running_time() {
    assert_eq!(coverage(0, 0), 1.0);
    assert_eq!(coverage(HOUR / 2, HOUR), 0.5);
    assert_eq!(coverage(2 * HOUR, HOUR), 1.0);
}

fn ms(s: &str) -> u64 {
    s.parse::<jiff::Timestamp>().unwrap().as_millisecond() as u64
}

#[test]
fn days_follow_the_time_zone_across_dst() {
    // America/New_York 2026-03-08: 02:00 → 03:00(23시간), 2026-11-01: 25시간
    let p = periods(
        ms("2026-03-07T05:00:00Z"),
        ms("2026-03-10T04:00:00Z"),
        Step::Day,
        "America/New_York",
    )
    .unwrap();
    let lens: Vec<u64> = p
        .periods
        .iter()
        .map(|x| (x.until_ms - x.from_ms) / HOUR)
        .collect();
    assert_eq!(lens, [24, 23, 24]);
    assert_eq!(p.periods[1].label, "2026-03-08");
    assert!(p.hour_aligned);
    let p = periods(
        ms("2026-10-31T04:00:00Z"),
        ms("2026-11-02T05:00:00Z"),
        Step::Day,
        "America/New_York",
    )
    .unwrap();
    let lens: Vec<u64> = p
        .periods
        .iter()
        .map(|x| (x.until_ms - x.from_ms) / HOUR)
        .collect();
    assert_eq!(lens, [24, 25]);
}

#[test]
fn half_hour_offsets_are_not_hour_aligned() {
    // Asia/Kolkata(+05:30)의 날 경계는 UTC 18:30
    let p = periods(
        ms("2026-12-01T18:30:00Z"),
        ms("2026-12-03T18:30:00Z"),
        Step::Day,
        "Asia/Kolkata",
    )
    .unwrap();
    assert_eq!(p.periods.len(), 2);
    assert_eq!(p.periods[0].label, "2026-12-02");
    assert_eq!(p.periods[1].from_ms, ms("2026-12-02T18:30:00Z"));
    assert!(!p.hour_aligned);
    // Asia/Seoul(+09:00)은 정시
    let p = periods(
        ms("2026-11-30T15:00:00Z"),
        ms("2026-12-03T05:27:00Z"),
        Step::Day,
        "Asia/Seoul",
    )
    .unwrap();
    assert!(p.hour_aligned);
    assert_eq!(p.periods[0].label, "2026-12-01");
    assert_eq!(
        p.periods.last().unwrap().until_ms,
        ms("2026-12-03T05:27:00Z")
    );
}

#[test]
fn weeks_months_and_years() {
    // 2026-12-03은 목요일 — ISO 주는 월요일 11-30에 시작
    let p = periods(
        ms("2026-12-03T00:00:00Z"),
        ms("2026-12-10T00:00:00Z"),
        Step::Week,
        "UTC",
    )
    .unwrap();
    assert_eq!(p.periods[0].label, "2026-11-30");
    assert_eq!(p.periods[1].from_ms, ms("2026-12-07T00:00:00Z"));
    let p = periods(
        ms("2026-01-15T00:00:00Z"),
        ms("2026-04-01T00:00:00Z"),
        Step::Month,
        "",
    )
    .unwrap();
    let labels: Vec<&str> = p.periods.iter().map(|x| x.label.as_str()).collect();
    assert_eq!(labels, ["2026-01", "2026-02", "2026-03"]);
    let p = periods(
        ms("2025-06-01T00:00:00Z"),
        ms("2026-12-01T00:00:00Z"),
        Step::Year,
        "",
    )
    .unwrap();
    assert_eq!(p.periods.len(), 2);
    assert!(periods(0, 2_000 * HOUR, Step::Hour, "").is_err());
    assert!(matches!(
        periods(0, HOUR, Step::Day, "Mars/Olympus"),
        Err(MeteringError::TimeZone(_))
    ));
    assert!(periods(5, 5, Step::Day, "").unwrap().periods.is_empty());
}

#[test]
fn named_periods_resolve_in_the_zone() {
    let now = ms("2026-12-03T05:27:00Z"); // 서울 14:27
    let (f, u) = NamedPeriod::ThisMonth.resolve(now, "Asia/Seoul").unwrap();
    assert_eq!((f, u), (ms("2026-11-30T15:00:00Z"), now));
    let (f, u) = NamedPeriod::PrevMonth.resolve(now, "Asia/Seoul").unwrap();
    assert_eq!(
        (f, u),
        (ms("2026-10-31T15:00:00Z"), ms("2026-11-30T15:00:00Z"))
    );
    let (f, _) = NamedPeriod::LastHour.resolve(now, "").unwrap();
    assert_eq!(f, now - HOUR);
    let (f, u) = NamedPeriod::Yesterday.resolve(now, "UTC").unwrap();
    assert_eq!(
        (f, u),
        (ms("2026-12-02T00:00:00Z"), ms("2026-12-03T00:00:00Z"))
    );
    let (f, _) = NamedPeriod::ThisWeek.resolve(now, "UTC").unwrap();
    assert_eq!(f, ms("2026-11-30T00:00:00Z"));
    let (f, u) = NamedPeriod::PrevYear.resolve(now, "UTC").unwrap();
    assert_eq!(
        (f, u),
        (ms("2025-01-01T00:00:00Z"), ms("2026-01-01T00:00:00Z"))
    );
    for p in NamedPeriod::ALL {
        assert_eq!(NamedPeriod::parse(p.as_str()), Ok(p));
        let (f, u) = p.resolve(now, "America/New_York").unwrap();
        assert!(f < u && u <= now, "{p:?}");
    }
    assert!(NamedPeriod::parse("2w").is_err());
}

#[test]
fn settings_ranges_and_defaults() {
    let s = MeteringSettings::default();
    assert!(s.enabled && s.valid());
    assert_eq!((s.hourly_retention_days, s.retention_years), (400, 5));
    let parsed: MeteringSettings = serde_json::from_str("{}").unwrap();
    assert_eq!(parsed, s);
    for (days, years, ok) in [
        (31, 1, true),
        (1100, 10, true),
        (30, 5, false),
        (1101, 5, false),
        (400, 0, false),
        (400, 11, false),
    ] {
        let m = MeteringSettings {
            enabled: false,
            hourly_retention_days: days,
            retention_years: years,
        };
        assert_eq!(m.valid(), ok, "{days} {years}");
        let e = m.effective();
        assert!(e.valid() && !e.enabled);
    }
    assert_eq!(s.hourly_retention_ms(), 400 * DAY);
    assert!(serde_json::from_str::<MeteringSettings>(r#"{"days":3}"#).is_err());
}

#[test]
fn quality_bits_and_day_folding() {
    let q = Quality::default().with(Quality::LATE).with(Quality::NO_TAP);
    assert_eq!(q.names(), ["late", "no_tap"]);
    let slot = |hour: u64, rx: u64, q: u16| UsageSlot {
        vm: Uuid::from_u128(1),
        hour,
        net_rx_packets: rx,
        measured_ms: HOUR,
        quality: Quality(q),
        ..UsageSlot::default()
    };
    let slots = [slot(24, 10, 0), slot(25, 5, Quality::COUNTER_RESET)];
    let t = fold_day(&slots);
    assert_eq!((t.net_rx_packets, t.measured_ms), (15, 2 * HOUR));
    assert!(t.quality.has(Quality::COUNTER_RESET));
    assert_eq!(day_of_hour(25), 1);
    assert_eq!(utc_day(T0), (T0 / DAY) as u32);
}

/// 계획 93-3: 전력 칸은 0이면 쓰지 않아 옛 칸 바이트 그대로, 있으면 왕복하고 합에 더한다.
#[test]
fn energy_fields_are_optional_and_add_up() {
    let old = UsageSlot {
        vm: Uuid::from_u128(1),
        hour: 24,
        cpu_ns: 5,
        quality: Quality(Quality::LATE),
        ..UsageSlot::default()
    };
    let json = serde_json::to_string(&old).unwrap();
    assert!(!json.contains("energy") && !json.contains("co2"));
    assert_eq!(serde_json::from_str::<UsageSlot>(&json).unwrap(), old);
    let t = serde_json::to_string(&UsageTotals::default()).unwrap();
    assert!(!t.contains("energy") && !t.contains("co2"));

    let new = UsageSlot {
        energy_mwh: 1_500,
        co2_mg: 636,
        quality: Quality(Quality::POWER_ESTIMATED),
        ..old.clone()
    };
    let v = serde_json::to_value(&new).unwrap();
    assert_eq!(
        (v["energy_mwh"].as_u64(), v["co2_mg"].as_u64()),
        (Some(1_500), Some(636))
    );
    assert_eq!(serde_json::from_value::<UsageSlot>(v).unwrap(), new);
    assert_eq!(new.quality.names(), ["power_estimated"]);

    let t = fold_day(&[new.clone(), new, old]);
    assert_eq!((t.energy_mwh, t.co2_mg, t.cpu_ns), (3_000, 1_272, 15));
    let mut sum = UsageTotals::default();
    sum.add(&t);
    sum.add(&t);
    assert_eq!((sum.energy_mwh, sum.co2_mg), (6_000, 2_544));
    assert!(sum.quality.has(Quality::POWER_ESTIMATED));
}

#[test]
fn changed_by_comes_from_the_change_meta() {
    let meta = ChangeMeta {
        at_ms: 5,
        actor: Actor {
            user: Some("kim".into()),
            task: Some(Uuid::from_u128(3)),
            ..Actor::default()
        },
        source: ChangeSource::Web,
        request: Some(Uuid::from_u128(4)),
        ..ChangeMeta::default()
    };
    let c = ChangedBy::from(&meta);
    assert_eq!(c.actor.as_deref(), Some("kim"));
    assert_eq!(
        (c.source, c.task, c.request),
        (
            ChangeSource::Web,
            Some(Uuid::from_u128(3)),
            Some(Uuid::from_u128(4))
        )
    );
    // 사건은 JSON으로 왕복한다(곁 장부의 값).
    let e = MeterEvent {
        changed_by: Some(c),
        ..event(1, T0, EventKind::Baseline, vm_at(1, 1, Power::Stopped, &[]))
    };
    let back: MeterEvent = serde_json::from_slice(&serde_json::to_vec(&e).unwrap()).unwrap();
    assert_eq!(back, e);
}
