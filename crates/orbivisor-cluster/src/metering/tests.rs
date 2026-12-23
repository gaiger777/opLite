use std::time::Instant;

use openraft::{CommittedLeaderId, Entry, EntryPayload, LogId};
use orbivisor_types::history::{ChangeMeta, ChangeSource};
use orbivisor_types::metering::{
    BillingShape, MS_PER_DAY, MS_PER_HOUR, PoolRef, VolumeShape, utc_day,
};
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::VolumeContent;
use serde_json::{Value, json};

use super::*;
use crate::state_machine::StateMachine;
use crate::store::Store;
use crate::types::{NodeId, TypeConfig};

/// 2026-11-01 00:00 UTC
const T0: u64 = 1_793_491_200_000;

struct Fixture {
    store: Store,
    ledger: Arc<Ledger>,
    next: u64,
}

impl Fixture {
    fn new() -> Self {
        let ledger = Arc::new(Ledger::open_in_memory().unwrap());
        Self {
            store: Store::open_in_memory().unwrap().with_ledger(ledger.clone()),
            ledger,
            next: 1,
        }
    }

    /// 같은 곁 장부에 새(빈) 상태 머신 — `cluster.redb` 커밋 전에 죽은 것처럼 처음부터 다시 적용한다.
    fn reopened(&self) -> Self {
        Self {
            store: Store::open_in_memory()
                .unwrap()
                .with_ledger(self.ledger.clone()),
            ledger: self.ledger.clone(),
            next: 1,
        }
    }

    fn apply(&mut self, cmds: Vec<Command>) -> Vec<Result<WatchEvent, Rejection>> {
        let entries = cmds
            .into_iter()
            .map(|c| {
                let e = entry(self.next, c);
                self.next += 1;
                e
            })
            .collect();
        self.apply_entries(entries)
    }

    fn apply_entries(
        &mut self,
        entries: Vec<Entry<TypeConfig>>,
    ) -> Vec<Result<WatchEvent, Rejection>> {
        if let Some(last) = entries.last() {
            self.next = last.log_id.index + 1;
        }
        let (responses, _) =
            StateMachine::apply_entries(self.store.db(), Some(&self.ledger), entries).unwrap();
        responses
            .into_iter()
            .map(|r| r.0.map(|_| todo_event()))
            .collect()
    }

    fn events(&self, kind: SubjectKind, id: u128) -> Vec<MeterEvent> {
        self.ledger.events_of(kind, Uuid::from_u128(id)).unwrap()
    }
}

/// 응답에는 index만 있다 — 시험은 성공/거부만 본다.
fn todo_event() -> WatchEvent {
    WatchEvent::Reset { revision: 0 }
}

fn entry(index: u64, cmd: Command) -> Entry<TypeConfig> {
    Entry {
        log_id: LogId::new(CommittedLeaderId::new(1, NodeId::from(1)), index),
        payload: EntryPayload::Normal(cmd),
    }
}

fn web(at_ms: u64) -> ChangeMeta {
    ChangeMeta {
        at_ms,
        source: ChangeSource::Web,
        actor: orbivisor_types::history::Actor {
            user: Some("kim".into()),
            ..Default::default()
        },
        ..ChangeMeta::default()
    }
}

fn wrap(meta: ChangeMeta, cmd: Command) -> Command {
    Command::Attributed {
        meta,
        command: Box::new(cmd),
    }
}

fn create(kind: Kind, id: u128, name: &str, spec: Value, status: Value) -> Command {
    let mut resource: RawResource = orbivisor_types::resource::Resource::new(name, spec);
    resource.id = Uuid::from_u128(id);
    resource.status = status;
    Command::Create { kind, resource }
}

fn update_spec(kind: Kind, id: u128, spec: Value) -> Command {
    Command::UpdateSpec {
        kind,
        id: Uuid::from_u128(id),
        expected_revision: None,
        labels: Default::default(),
        spec,
    }
}

fn status(kind: Kind, id: u128, status: Value) -> Command {
    Command::UpdateStatus {
        kind,
        id: Uuid::from_u128(id),
        status,
    }
}

fn settings(enabled: bool) -> Value {
    json!({ "updates": { "channel": "stable" }, "metering": { "enabled": enabled } })
}

const SETTINGS: u128 = 900;
const VM: u128 = 1;
const ROOT: u128 = 101;
const POOL: u128 = 50;
const FOLDER: u128 = 60;

fn vm_spec(vcpus: u16, memory_mib: u32, disks: &[&str]) -> Value {
    json!({
        "cpu": { "cores": vcpus }, "memory_mib": memory_mib, "machine": "virt",
        "disks": disks.iter().map(|d| json!({ "volume": d, "bus": "virtio-blk" })).collect::<Vec<_>>(),
        "nics": [{ "network": "vmbr", "model": "virtio" }],
        "folder": Uuid::from_u128(FOLDER),
    })
}

fn running(vcpus: u16, memory_mib: u32, disks: &[&str], node: u128) -> Value {
    json!({
        "phase": "running", "node": Uuid::from_u128(node), "pid": 7,
        "hardware": {
            "cpu": { "cores": vcpus }, "memory_mib": memory_mib, "firmware": "uefi", "machine": "virt",
            "disks": disks.iter().map(|d| json!({ "volume": d, "bus": "virtio-blk" })).collect::<Vec<_>>(),
            "nics": [{ "network": "vmbr", "model": "virtio" }],
        }
    })
}

fn stopped() -> Value {
    json!({ "phase": "stopped" })
}

fn volume_spec(gib: u64) -> Value {
    json!({ "pool": "local", "size_bytes": gib << 30, "format": "qcow2" })
}

/// 풀·폴더·볼륨·설정(계량 켬)이 있는 장부
fn folder() -> Command {
    create(
        Kind::Folder,
        FOLDER,
        "prod",
        json!({ "name": "prod", "kind": "vm" }),
        json!({}),
    )
}

fn ready() -> Fixture {
    let mut f = Fixture::new();
    f.apply(vec![
        create(
            Kind::StoragePool,
            POOL,
            "local",
            json!({ "backend": { "kind": "dir", "path": "/srv" }, "nodes": [], "shared": false }),
            json!({}),
        ),
        folder(),
        create(
            Kind::Volume,
            ROOT,
            "root",
            volume_spec(10),
            json!({ "phase": "ready" }),
        ),
        wrap(
            web(T0),
            create(
                Kind::Settings,
                SETTINGS,
                "cluster",
                settings(true),
                json!({}),
            ),
        ),
    ]);
    f
}

#[test]
fn turning_metering_on_writes_a_baseline_of_what_exists() {
    let f = ready();
    let root = f.events(SubjectKind::Volume, ROOT);
    assert_eq!(root.len(), 1);
    assert_eq!(
        (root[0].kind, root[0].at_ms, root[0].raft_index),
        (EventKind::Baseline, T0, 4)
    );
    let Shape::Volume(v) = &root[0].shape else {
        panic!("{root:?}")
    };
    assert_eq!(v.size_bytes, 10 << 30);
    assert_eq!(v.pool.id, Some(Uuid::from_u128(POOL)));
    assert_eq!(v.pool.backend.as_deref(), Some("dir"));
    let state = f.ledger.state().unwrap();
    assert_eq!(state.active.len(), 1);
    assert_eq!(
        (state.active[0].from_index, state.active[0].from_ms),
        (4, T0)
    );
    assert!(state.gaps.is_empty());
}

#[test]
fn nothing_is_recorded_while_metering_is_off() {
    let mut f = Fixture::new();
    f.apply(vec![
        folder(),
        create(Kind::Vm, VM, "web-01", vm_spec(1, 1024, &[]), stopped()),
        wrap(
            web(T0),
            create(
                Kind::Settings,
                SETTINGS,
                "cluster",
                settings(false),
                json!({}),
            ),
        ),
        status(Kind::Vm, VM, running(1, 1024, &[], 9)),
    ]);
    assert!(f.events(SubjectKind::Vm, VM).is_empty());
    // 켜면 지금 모양의 baseline
    f.apply(vec![wrap(
        web(T0 + 10),
        update_spec(Kind::Settings, SETTINGS, settings(true)),
    )]);
    let e = f.events(SubjectKind::Vm, VM);
    assert_eq!(e.len(), 1);
    assert_eq!(e[0].kind, EventKind::Baseline);
    // 끄면 구간이 닫히고 그 뒤 바뀜은 없다
    f.apply(vec![
        wrap(
            web(T0 + 20),
            update_spec(Kind::Settings, SETTINGS, settings(false)),
        ),
        status(Kind::Vm, VM, stopped()),
    ]);
    assert_eq!(f.events(SubjectKind::Vm, VM).len(), 1);
    let active = f.ledger.state().unwrap().active;
    assert_eq!(
        (active[0].until_index, active[0].until_ms),
        (Some(6), Some(T0 + 20))
    );
}

/// VM의 쓰기 길: 만들기·켜기·같은 값·무관한 status·핫플러그·디스크 붙이기·마이그레이션·끄기·지우기
#[test]
fn vm_writes_make_exactly_the_billing_events() {
    let mut f = ready();
    let at = |h: u64| T0 + h * MS_PER_HOUR;
    f.apply(vec![
        wrap(
            web(at(1)),
            create(
                Kind::Vm,
                VM,
                "web-01",
                vm_spec(1, 1024, &["root"]),
                stopped(),
            ),
        ),
        wrap(
            ChangeMeta {
                at_ms: at(2),
                ..ChangeMeta::system()
            },
            status(Kind::Vm, VM, running(1, 1024, &["root"], 9)),
        ),
        // 같은 값 쓰기
        wrap(
            ChangeMeta {
                at_ms: at(3),
                ..ChangeMeta::system()
            },
            status(Kind::Vm, VM, running(1, 1024, &["root"], 9)),
        ),
        // 청구와 무관한 칸
        wrap(
            ChangeMeta {
                at_ms: at(4),
                ..ChangeMeta::system()
            },
            status(Kind::Vm, VM, {
                let mut s = running(1, 1024, &["root"], 9);
                s["guest_os"] = json!("Debian");
                s["last_error"] = json!("x");
                s
            }),
        ),
        // 스펙 2 vCPU(돌고 있어 보류)
        wrap(
            web(at(5)),
            update_spec(Kind::Vm, VM, vm_spec(2, 1024, &["root"])),
        ),
        // 핫플러그 반영
        wrap(
            web(at(6)),
            status(Kind::Vm, VM, running(2, 1024, &["root"], 9)),
        ),
        // 마이그레이션(노드만)
        wrap(
            ChangeMeta {
                at_ms: at(7),
                ..ChangeMeta::system()
            },
            status(Kind::Vm, VM, running(2, 1024, &["root"], 10)),
        ),
        // 끄기(출처 없는 reconciler 쓰기 — 앞서 본 리더 시각)
        status(Kind::Vm, VM, stopped()),
        wrap(
            web(at(9)),
            Command::Delete {
                kind: Kind::Vm,
                id: Uuid::from_u128(VM),
                expected_revision: None,
            },
        ),
    ]);
    let e = f.events(SubjectKind::Vm, VM);
    let kinds: Vec<EventKind> = e.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        [
            EventKind::Created,
            EventKind::Changed, // 켬
            EventKind::Changed, // 보류 2 vCPU
            EventKind::Changed, // 핫플러그
            EventKind::Changed, // 노드
            EventKind::Changed, // 끔
            EventKind::Deleted
        ]
    );
    let vm = |i: usize| match &e[i].shape {
        Shape::Vm(v) => v.clone(),
        Shape::Volume(_) => panic!(),
    };
    assert_eq!(vm(0).disks, vec![Uuid::from_u128(ROOT)]);
    assert_eq!(e[0].folder_path.as_deref(), Some("/prod"));
    assert_eq!(
        e[0].changed_by.as_ref().and_then(|c| c.actor.as_deref()),
        Some("kim")
    );
    assert_eq!((vm(2).vcpus, vm(2).configured_vcpus), (1, Some(2)));
    assert_eq!((vm(3).vcpus, vm(3).configured_vcpus), (2, None));
    assert_eq!(vm(4).node, Some(Uuid::from_u128(10)));
    // 출처 없는 쓰기: 앞서 본 리더 시각(7시)을 쓰고 표시한다.
    assert_eq!((e[5].at_ms, e[5].approx_time), (at(7), true));
    assert!(e[5].changed_by.is_none());
    assert_eq!((vm(6).power, e[6].at_ms), (Power::Deleted, at(9)));
    // 지워도 남는다.
    let subjects = f.ledger.subjects().unwrap();
    let info = subjects
        .iter()
        .find(|s| s.1 == Uuid::from_u128(VM))
        .unwrap();
    assert_eq!(
        (info.2.last_kind, info.2.name.as_str()),
        (EventKind::Deleted, "web-01")
    );
}

#[test]
fn rejected_writes_and_volume_status_writes_make_no_event() {
    let mut f = ready();
    f.apply(vec![
        // 없는 VM
        status(Kind::Vm, 77, running(1, 1, &[], 1)),
        // 이름 겹침
        create(Kind::Volume, 102, "root", volume_spec(1), json!({})),
        // 볼륨 status
        status(
            Kind::Volume,
            ROOT,
            json!({ "phase": "ready", "allocated_bytes": 5 }),
        ),
    ]);
    assert!(f.events(SubjectKind::Vm, 77).is_empty());
    assert!(f.events(SubjectKind::Volume, 102).is_empty());
    assert_eq!(f.events(SubjectKind::Volume, ROOT).len(), 1);
    // C5 늘리기
    f.apply(vec![wrap(
        web(T0 + 5),
        update_spec(Kind::Volume, ROOT, volume_spec(20)),
    )]);
    let e = f.events(SubjectKind::Volume, ROOT);
    assert_eq!(e.len(), 2);
    assert!(matches!(&e[1].shape, Shape::Volume(v) if v.size_bytes == 20 << 30));
}

/// 리더가 바뀌어 시계가 뒤로 가도 주체마다 시각은 줄지 않는다.
#[test]
fn event_times_never_go_back_per_subject() {
    let mut f = ready();
    f.apply(vec![
        wrap(
            web(T0 + 100),
            create(Kind::Vm, VM, "a", vm_spec(1, 1024, &[]), stopped()),
        ),
        wrap(
            web(T0 + 50),
            update_spec(Kind::Vm, VM, vm_spec(2, 1024, &[])),
        ),
        wrap(
            web(T0 + 70),
            update_spec(Kind::Vm, VM, vm_spec(3, 1024, &[])),
        ),
        wrap(
            web(T0 + 200),
            update_spec(Kind::Vm, VM, vm_spec(4, 1024, &[])),
        ),
    ]);
    let times: Vec<u64> = f
        .events(SubjectKind::Vm, VM)
        .iter()
        .map(|e| e.at_ms)
        .collect();
    assert_eq!(times, [T0 + 100, T0 + 100, T0 + 100, T0 + 200]);
}

/// 곁 장부 커밋 뒤·`cluster.redb` 커밋 전에 죽으면 다시 적용한다 — 같은 열쇠·같은 값이라 장부가 바이트까지 같다.
#[test]
fn reapplying_after_a_crash_writes_the_same_rows() {
    let script = |f: &mut Fixture| {
        f.apply(vec![
            create(
                Kind::StoragePool,
                POOL,
                "local",
                json!({ "backend": { "kind": "dir", "path": "/srv" } }),
                json!({}),
            ),
            create(Kind::Volume, ROOT, "root", volume_spec(10), json!({})),
            wrap(
                web(T0),
                create(
                    Kind::Settings,
                    SETTINGS,
                    "cluster",
                    settings(true),
                    json!({}),
                ),
            ),
        ]);
        f.apply(vec![
            wrap(
                web(T0 + 10),
                create(Kind::Vm, VM, "a", vm_spec(1, 1024, &["root"]), stopped()),
            ),
            wrap(
                web(T0 + 5),
                status(Kind::Vm, VM, running(1, 1024, &["root"], 9)),
            ),
            wrap(
                web(T0 + 30),
                update_spec(Kind::Volume, ROOT, volume_spec(30)),
            ),
            status(Kind::Vm, VM, stopped()),
        ]);
    };
    let mut f = Fixture::new();
    script(&mut f);
    let digest = f.ledger.digest().unwrap();
    let before = f.events(SubjectKind::Vm, VM);
    let mut again = f.reopened();
    script(&mut again);
    assert_eq!(again.ledger.digest().unwrap(), digest);
    assert_eq!(again.events(SubjectKind::Vm, VM), before);
    // 같은 엔트리를 한 번 더(반쯤) — 열쇠가 같아 줄 수가 그대로다.
    let mut third = f.reopened();
    script(&mut third);
    assert_eq!(third.ledger.digest().unwrap(), digest);
}

/// 스냅샷을 설치하면 책갈피가 뒤처져 다음 적용이 빈 구간을 적는다(계량을 켠 뒤에만).
#[test]
fn a_snapshot_install_leaves_a_gap_to_fill() {
    let mut leader = ready();
    for i in 0..5u16 {
        leader.apply(vec![wrap(
            web(T0 + u64::from(i)),
            update_spec(Kind::Volume, ROOT, volume_spec(11 + u64::from(i))),
        )]);
    }
    let mut follower = Fixture::new();
    follower.apply(vec![wrap(
        web(T0),
        create(
            Kind::Settings,
            SETTINGS,
            "cluster",
            settings(true),
            json!({}),
        ),
    )]);
    // 지도자 상태(index 9까지)를 스냅샷으로 받는다.
    let (applied, membership, objects) =
        crate::state_machine::snapshot_objects(leader.store.db()).unwrap();
    crate::state_machine::install_objects(follower.store.db(), applied, membership, objects)
        .unwrap();
    follower.next = leader.next;
    // 스냅샷만 설치하고 아직 엔트리를 적용하지 않았다: 빈 구간을 아직 모르니 메우기 읽기에 답하면 안 된다(책갈피가 뒤처짐).
    assert!(follower.ledger.state().unwrap().gaps.is_empty());
    assert!(applied_through(follower.store.db(), &follower.ledger).unwrap() < 9);
    let cmds = vec![wrap(
        web(T0 + 99),
        update_spec(Kind::Volume, ROOT, volume_spec(99)),
    )];
    leader.apply(cmds.clone());
    follower.apply(cmds);
    assert_eq!(follower.ledger.state().unwrap().gaps, vec![(2, 9)]);
    assert_eq!(
        applied_through(follower.store.db(), &follower.ledger).unwrap(),
        10
    );
    // 스냅샷 뒤의 바뀜은 같다(앞 값은 `cluster.redb`에서 — 장부와 무관).
    assert_eq!(
        follower.events(SubjectKind::Volume, ROOT).last(),
        leader.events(SubjectKind::Volume, ROOT).last()
    );
    // 이웃에서 메운다(작은 쪽으로 여러 번).
    let mut cursor = None;
    let mut pages = 0;
    loop {
        let page = leader.ledger.export_range(2, 9, cursor, 300).unwrap();
        follower.ledger.import(&page).unwrap();
        // 두 번 받아도 같다.
        follower.ledger.import(&page).unwrap();
        pages += 1;
        match page.next {
            Some(c) => cursor = Some(c),
            None => break,
        }
    }
    assert!(pages > 1, "the budget splits the range");
    follower.ledger.close_gap(2, 9).unwrap();
    // 켜진 구간도 받는다(지도자는 index 4에서 켰다).
    assert!(
        follower
            .ledger
            .state()
            .unwrap()
            .active
            .iter()
            .any(|r| r.from_index == 4)
    );
    // 따르미 장부의 처음(설정 baseline — 볼륨이 아직 없었다)은 지도자와 다르다: 지도자의 baseline(index 4)도 받았다.
    assert_eq!(
        follower.events(SubjectKind::Volume, ROOT),
        leader.events(SubjectKind::Volume, ROOT)
    );
    assert!(follower.ledger.state().unwrap().gaps.is_empty());
}

/// 장부 파일을 새로 만들었으면(모르는 판으로 치움) 처음부터가 빈 구간이다.
#[test]
fn a_new_ledger_file_is_one_big_gap_and_an_unknown_version_is_moved_aside() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join(METERING_FILE);
    {
        let l = Ledger::open(&path, 8 << 20).unwrap();
        let txn = l.db.begin_write().unwrap();
        put_json(&mut txn.open_table(META).unwrap(), KEY_VERSION, &99u32).unwrap();
        txn.commit().unwrap();
    }
    let l = Ledger::open(&path, 8 << 20).unwrap();
    assert!(l.state().unwrap().gaps.is_empty());
    let aside: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains(".v99-"))
        .collect();
    assert_eq!(aside.len(), 1);

    let f = ready();
    let mut fresh = Fixture {
        store: f.store,
        ledger: Arc::new(Ledger::open_in_memory().unwrap()),
        next: f.next,
    };
    // 책갈피의 인스턴스가 다르다 → [1, index-1]
    fresh.apply(vec![status(Kind::Volume, ROOT, json!({}))]);
    assert_eq!(fresh.ledger.state().unwrap().gaps, vec![(1, 4)]);
    // 다시 빈 저장소로 합류하면 같은 앞 구간이 또 빈다(랩 12-22) — 겹치는 빈 구간과 하나로 합친다.
    let g = ready();
    let mut again = Fixture {
        store: g.store,
        ledger: fresh.ledger.clone(),
        next: g.next,
    };
    again.apply(vec![status(Kind::Volume, ROOT, json!({}))]);
    assert_eq!(again.ledger.state().unwrap().gaps, vec![(1, 4)]);
}

/// 메우기 결과: 아직 못 받은 부분은 빈 구간으로 남고, 어느 구성원에게도 없던 부분은 잃은 구간이 된다(요약에도 실림).
#[test]
fn settling_a_gap_keeps_what_is_still_missing_and_records_what_is_lost() {
    let l = Ledger::open_in_memory().unwrap();
    l.settle_gap((0, 0), &[(300, 400), (1, 100)], &[]).unwrap();
    assert_eq!(l.state().unwrap().gaps, vec![(1, 100), (300, 400)]);
    l.settle_gap((1, 100), &[(50, 60)], &[(1, 49)]).unwrap();
    let s = l.state().unwrap();
    assert_eq!(s.gaps, vec![(50, 60), (300, 400)]);
    assert_eq!(s.lost, vec![(1, 49)]);
    l.settle_gap((50, 60), &[], &[(50, 60)]).unwrap();
    l.close_gap(300, 400).unwrap();
    let s = l.state().unwrap();
    assert!(s.gaps.is_empty(), "{s:?}");
    assert_eq!(s.lost, vec![(1, 60)], "adjacent lost ranges merge");
    let d = Ledger::digest_at(&l.begin_read().unwrap(), 7).unwrap();
    assert_eq!(d.lost, vec![(1, 60)]);
}

#[test]
fn ranges_merge_and_clip() {
    assert_eq!(
        merge_ranges(vec![(5, 9), (1, 3), (4, 4), (20, 30), (25, 26), (1, 3)]),
        vec![(1, 9), (20, 30)]
    );
    assert_eq!(
        clip_ranges(&[(1, 10), (20, 30)], 5, 25),
        vec![(5, 10), (20, 25)]
    );
    assert!(clip_ranges(&[(1, 3)], 5, 9).is_empty());
    assert_eq!(clip_ranges(&[(1, u64::MAX)], 5, 9), vec![(5, 9)]);
    assert!(clip_ranges(&[(8, 6)], 5, 9).is_empty());
}

fn slot(vm: u128, hour: u64, node: u128, rev: u32, rx: u64) -> UsageSlot {
    UsageSlot {
        vm: Uuid::from_u128(vm),
        hour,
        node: Uuid::from_u128(node),
        instance: 1_700_000_000_000,
        rev,
        cpu_ns: 3_600_000_000_000,
        disk_read_bytes: 1 << 30,
        disk_write_bytes: 1 << 29,
        disk_read_ops: 10_000,
        disk_write_ops: 20_000,
        net_rx_bytes: rx * 1400,
        net_tx_bytes: rx * 900,
        net_rx_packets: rx,
        net_tx_packets: rx / 2,
        measured_ms: MS_PER_HOUR,
        quality: Quality::default(),
        ..UsageSlot::default()
    }
}

fn put(l: &Ledger, index: u64, slots: &[UsageSlot]) {
    let txn = l.db.begin_write().unwrap();
    Ledger::put_usage(&txn, index, slots).unwrap();
    txn.commit().unwrap();
}

#[test]
fn usage_slots_merge_by_key_and_rev() {
    let l = Ledger::open_in_memory().unwrap();
    let h = T0 / MS_PER_HOUR;
    put(&l, 10, &[slot(1, h, 5, 0, 100), slot(1, h + 1, 5, 0, 200)]);
    // 같은 칸 다시(같은 rev) — 한 번
    put(&l, 11, &[slot(1, h, 5, 0, 100)]);
    // 늦은 몫(rev 1)이 이기고, 낮은 rev는 무시
    put(&l, 12, &[slot(1, h, 5, 1, 150)]);
    put(&l, 13, &[slot(1, h, 5, 0, 1)]);
    // 같은 시간 다른 노드(마이그레이션) — 따로
    put(&l, 14, &[slot(1, h, 6, 0, 7)]);
    let day = utc_day(T0);
    let slots = l.usage_of(Uuid::from_u128(1), day).unwrap();
    let rx: Vec<(u64, u64)> = slots
        .iter()
        .map(|s| (s.slot.net_rx_packets, s.raft_index))
        .collect();
    assert_eq!(rx, [(150, 12), (7, 14), (200, 10)]);
    assert_eq!(fold_day(slots.iter().map(|s| &s.slot)).net_rx_packets, 357);
}

fn meter(node: u128, at_ms: u64, sent_at_ms: u64, slots: Vec<UsageSlot>) -> Command {
    Command::Meter {
        node: Uuid::from_u128(node),
        hour: slots.first().map_or(0, |s| s.hour),
        sent_at_ms,
        at_ms,
        slots,
    }
}

/// 계획 87-3: `Meter`는 곁 장부의 시간 칸에만 들어간다 — 같은 명령 두 번은 한 번, 늦은 `rev`가 이기고 낮은 `rev` 재전송은
/// 무시, 노드 시계가 리더와 60초 넘게 다르면 `clock_skew`(60초 딱은 아님). 메우기는 그 index가 쓴 칸만 낸다.
#[test]
fn meter_commands_land_once_and_late_revisions_win() {
    let mut f = Fixture::new();
    let h = T0 / MS_PER_HOUR;
    let at = (h + 1) * MS_PER_HOUR + 120_000;
    let first = meter(5, at, at, vec![slot(1, h, 5, 0, 100), slot(2, h, 5, 0, 10)]);
    let results = f.apply(vec![
        first.clone(),
        first,
        meter(5, at + 1_000, at + 1_000, vec![slot(1, h, 5, 1, 150)]),
        meter(5, at + 2_000, at + 2_000, vec![slot(1, h, 5, 0, 100)]),
        meter(6, at, at - 60_001, vec![slot(3, h, 6, 0, 5)]),
        meter(6, at, at + 60_000, vec![slot(4, h, 6, 0, 5)]),
        meter(6, at, at, Vec::new()),
    ]);
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    let day = utc_day(T0);
    let of = |vm: u128| f.ledger.usage_of(Uuid::from_u128(vm), day).unwrap();
    let one = of(1);
    assert_eq!(one.len(), 1);
    assert_eq!(
        (
            one[0].slot.rev,
            one[0].slot.net_rx_packets,
            one[0].raft_index
        ),
        (1, 150, 3)
    );
    assert_eq!(
        of(2)
            .iter()
            .map(|s| (s.slot.net_rx_packets, s.raft_index))
            .collect::<Vec<_>>(),
        [(10, 2)]
    );
    assert!(of(3)[0].slot.quality.has(Quality::CLOCK_SKEW));
    assert!(!of(4)[0].slot.quality.has(Quality::CLOCK_SKEW));
    // `Meter`는 리소스를 만들지 않는다(사건도 없다).
    assert!(f.ledger.subjects().unwrap().is_empty());
    // 메우기: index 3이 쓴 칸은 VM 1의 날 줄뿐
    let page = f.ledger.export_range(3, 3, None, usize::MAX).unwrap();
    let vms: Vec<Uuid> = page.usage.iter().map(|u| u.0).collect();
    assert_eq!(vms, [Uuid::from_u128(1)]);
    // 곁 장부 커밋 뒤 `cluster.redb` 커밋 전에 죽은 것처럼 다시 적용해도 같다.
    let digest = f.ledger.digest().unwrap();
    let mut again = f.reopened();
    again.apply(vec![
        meter(5, at, at, vec![slot(1, h, 5, 0, 100), slot(2, h, 5, 0, 10)]),
        meter(5, at, at, vec![slot(1, h, 5, 0, 100), slot(2, h, 5, 0, 10)]),
        meter(5, at + 1_000, at + 1_000, vec![slot(1, h, 5, 1, 150)]),
        meter(5, at + 2_000, at + 2_000, vec![slot(1, h, 5, 0, 100)]),
        meter(6, at, at - 60_001, vec![slot(3, h, 6, 0, 5)]),
        meter(6, at, at + 60_000, vec![slot(4, h, 6, 0, 5)]),
        meter(6, at, at, Vec::new()),
    ]);
    assert_eq!(f.ledger.digest().unwrap(), digest);
}

/// 메우기는 index 구간이 쓴 날(`usage_seq`)만 훑는다: 다른 날의 줄은 내지 않고, 작은 예산으로 쪽을 나눠도 같은 줄을 낸다.
/// 보존이 날 줄을 접으면 그 날의 차례 줄도 지운다.
#[test]
fn refill_scans_only_the_days_the_range_wrote() {
    let l = Ledger::open_in_memory().unwrap();
    let h0 = T0 / MS_PER_HOUR;
    // 날마다(30일) VM 50개의 칸을 엔트리 하나로
    for d in 0..30u64 {
        let slots: Vec<UsageSlot> = (0..50)
            .map(|vm| slot(vm + 1, h0 + d * 24 + 3, 5, 0, d + 1))
            .collect();
        put(&l, 100 + d, &slots);
    }
    // 늦은 몫: index 200이 3일째 칸 하나를 고침
    put(&l, 200, &[slot(7, h0 + 2 * 24 + 3, 5, 1, 999)]);
    let all = |from, to, budget| {
        let mut out = Vec::new();
        let mut cursor = None;
        loop {
            let page = l.export_range(from, to, cursor, budget).unwrap();
            out.extend(page.usage.iter().map(|(vm, day, _)| (*day, vm.as_u128())));
            match page.next {
                Some(c) => cursor = Some(c),
                None => return out,
            }
        }
    };
    let day0 = utc_day(T0);
    let one = all(105, 105, usize::MAX);
    assert_eq!(one.len(), 50);
    assert!(one.iter().all(|(d, _)| *d == day0 + 5));
    assert_eq!(all(200, 200, usize::MAX), [(day0 + 2, 7)]);
    // 쪽 나눔(작은 예산)도 같은 줄 — VM 7의 3일째 칸은 index 200이 덮어써 이 구간에서 빠진다.
    let paged = all(100, 129, 1);
    assert_eq!(paged.len(), 30 * 50 - 1);
    assert_eq!(paged, all(100, 129, usize::MAX));
    // 보존: 모든 날을 접으면 차례 줄도 없다.
    let settings = MeteringSettings {
        hourly_retention_days: 31,
        ..MeteringSettings::default()
    };
    let later = T0 + 100 * MS_PER_DAY;
    while l.prune(later, settings).unwrap().more {}
    assert!(all(0, u64::MAX, usize::MAX).is_empty());
    let txn = l.db.begin_read().unwrap();
    assert!(
        txn.open_table(USAGE_SEQ)
            .unwrap()
            .iter()
            .unwrap()
            .next()
            .is_none()
    );
}

#[test]
fn slot_rows_round_trip() {
    let slots: Vec<StoredSlot> = (0..24)
        .map(|h| StoredSlot {
            slot: UsageSlot {
                quality: Quality(Quality::LATE | Quality::NO_TAP),
                ..slot(9, 1000 + h, 3, h as u32, u64::MAX / 2000 - h)
            },
            raft_index: h * 1000,
        })
        .collect();
    assert_eq!(decode_slots(&encode_slots(&slots)).unwrap(), slots);
    assert!(decode_slots(b"junk").is_err());
}

/// 계획 93-3: 전력 칸이 없는 줄은 판 1 바이트 그대로, 하나라도 있으면 판 2(칸마다 두 값 더)로 왕복한다. 날 합도 같다.
#[test]
fn energy_rows_use_version_two_only_when_present() {
    let plain: Vec<StoredSlot> = (0..3)
        .map(|h| StoredSlot {
            slot: slot(9, 1000 + h, 3, 0, 5),
            raft_index: h,
        })
        .collect();
    let v1 = encode_slots(&plain);
    assert_eq!(lz4_flex::decompress_size_prepended(&v1).unwrap()[0], 1);
    let mut energy = plain.clone();
    energy[1].slot.energy_mwh = 1_234;
    energy[1].slot.co2_mg = 567;
    let v2 = encode_slots(&energy);
    assert_eq!(lz4_flex::decompress_size_prepended(&v2).unwrap()[0], 2);
    assert_eq!(decode_slots(&v2).unwrap(), energy);
    assert_eq!(decode_slots(&v1).unwrap(), plain);

    let t = fold_day(plain.iter().map(|s| &s.slot));
    assert_eq!(encode_totals(&t)[0], 1);
    let t2 = fold_day(energy.iter().map(|s| &s.slot));
    assert_eq!((t2.energy_mwh, t2.co2_mg), (1_234, 567));
    assert_eq!(encode_totals(&t2)[0], 2);
    assert_eq!(decode_totals(&encode_totals(&t2)).unwrap(), t2);
    assert_eq!(decode_totals(&encode_totals(&t)).unwrap(), t);
}

/// 계획 94-7: GPU 줄이 하나라도 있으면 판 3(전력 칸 뒤에 GPU 줄 — 프로필 없음·있음)으로 왕복하고, 날 합도 GPU 초를 더해 판 3이다.
/// 없으면 판 1·2 그대로.
#[test]
fn gpu_rows_use_version_three_only_when_present() {
    let mut rows: Vec<StoredSlot> = (0..3)
        .map(|h| StoredSlot {
            slot: slot(9, 1000 + h, 3, 0, 5),
            raft_index: h,
        })
        .collect();
    rows[0].slot.gpu = vec![
        GpuUsage {
            pool: "a100".into(),
            profile: None,
            seconds: 3600,
        },
        GpuUsage {
            pool: "mig".into(),
            profile: Some("1g.10gb".into()),
            seconds: 7,
        },
    ];
    rows[2].slot.gpu = vec![GpuUsage {
        pool: "a100".into(),
        profile: None,
        seconds: 5,
    }];
    let v3 = encode_slots(&rows);
    assert_eq!(lz4_flex::decompress_size_prepended(&v3).unwrap()[0], 3);
    assert_eq!(decode_slots(&v3).unwrap(), rows);

    let t = fold_day(rows.iter().map(|s| &s.slot));
    assert_eq!(
        t.gpu.iter().map(|g| g.seconds).collect::<Vec<_>>(),
        [3605, 7]
    );
    assert_eq!(encode_totals(&t)[0], 3);
    assert_eq!(decode_totals(&encode_totals(&t)).unwrap(), t);
}

/// 질의 읽기(계획 87-4): 날 범위·VM 거르기, 예산으로 끊은 쪽을 이어 읽으면 한 번에 읽은 것과 같고, 사건은 주체마다.
#[test]
fn query_reads_page_by_budget_and_filter_by_vm() {
    let l = Ledger::open_in_memory().unwrap();
    let day0 = utc_day(T0) as u64;
    for vm in 1..=3u128 {
        for d in 0..4u64 {
            put(&l, 10 + d, &[slot(vm, (day0 + d) * 24 + 5, 7, 0, 100)]);
        }
    }
    l.import(&MeteringPage {
        events: vec![vm_event(1, 3, T0, EventKind::Created)],
        ..MeteringPage::default()
    })
    .unwrap();
    let usage = |vms: Vec<Uuid>, after, budget| match l
        .read(
            &LedgerRead::Usage {
                from_day: day0 as u32 + 1,
                to_day: day0 as u32 + 2,
                vms,
                after,
            },
            budget,
        )
        .unwrap()
    {
        LedgerReply::Usage { rows, next } => (rows, next),
        other => panic!("{other:?}"),
    };
    let (all, next) = usage(vec![], None, usize::MAX);
    assert_eq!(next, None);
    assert_eq!(all.len(), 6, "two days × three VMs");
    assert!(
        all.iter()
            .all(|(d, _, s)| s.len() == 1 && s[0].hour / 24 == *d as u64)
    );
    // 한 줄씩 끊어 읽기
    let mut paged = Vec::new();
    let mut after = None;
    loop {
        let (rows, next) = usage(vec![], after, 1);
        paged.extend(rows);
        match next {
            Some(n) => after = Some(n),
            None => break,
        }
    }
    assert_eq!(paged, all);
    let (two, _) = usage(vec![Uuid::from_u128(2)], None, usize::MAX);
    assert_eq!(two.len(), 2);
    assert!(two.iter().all(|(_, vm, _)| *vm == Uuid::from_u128(2)));
    let (_, next) = usage(vec![Uuid::from_u128(2), Uuid::from_u128(3)], None, 1);
    assert_eq!(next, Some((day0 as u32 + 1, Uuid::from_u128(2))));
    match l
        .read(
            &LedgerRead::Events {
                kind: SubjectKind::Vm,
                ids: vec![Uuid::from_u128(1), Uuid::from_u128(2)],
            },
            usize::MAX,
        )
        .unwrap()
    {
        LedgerReply::Events { events } => {
            assert_eq!(events.len(), 2);
            assert_eq!(events[0].1.len(), 1);
            assert!(events[1].1.is_empty());
        }
        other => panic!("{other:?}"),
    }
    match l.read(&LedgerRead::Subjects, usize::MAX).unwrap() {
        LedgerReply::Subjects { subjects, .. } => assert_eq!(subjects.len(), 1),
        other => panic!("{other:?}"),
    }
}

fn vm_event(id: u128, index: u64, at: u64, kind: EventKind) -> MeterEvent {
    MeterEvent {
        subject: Uuid::from_u128(id),
        at_ms: at,
        raft_index: index,
        kind,
        shape: Shape::Vm(BillingShape {
            power: Power::Stopped,
            vcpus: 1,
            memory_mib: 1,
            configured_vcpus: None,
            configured_memory_mib: None,
            cpu_policy: Default::default(),
            hugepages: None,
            disks: vec![],
            nics: 0,
            nics_tap: 0,
            folder: None,
            name: format!("vm{id}"),
            template: false,
            node: None,
        }),
        folder_path: None,
        changed_by: None,
        approx_time: false,
    }
}

/// 보존: 400일 넘은 시간 칸은 날 합으로 접혀 합이 그대로이고, 5년 넘은 사건은 주체마다 근거 하나만 남는다.
#[test]
fn retention_folds_hours_and_keeps_the_last_event_before_the_cutoff() {
    let l = Ledger::open_in_memory().unwrap();
    let settings = MeteringSettings::default();
    let day0 = T0 / MS_PER_DAY;
    // VM 1: 500일 동안 날마다 두 칸
    for d in 0..500u64 {
        let h = (day0 + d) * 24;
        put(&l, d + 1, &[slot(1, h, 5, 0, 10), slot(1, h + 1, 5, 0, 20)]);
    }
    let year = orbivisor_types::metering::MS_PER_YEAR;
    l.write_events(&[
        // VM 1: 6년 전 만들고 5.5년 전 바뀜, 그 뒤 없음 → 근거(5.5년 전 것)만 남는다.
        vm_event(1, 1, T0, EventKind::Created),
        vm_event(1, 2, T0 + year / 2, EventKind::Changed),
        // VM 2: 6년 전 만들고 지움 → 모두 지움
        vm_event(2, 3, T0, EventKind::Created),
        vm_event(2, 4, T0 + 1000, EventKind::Deleted),
        // VM 3: 기한 안
        vm_event(3, 5, T0 + 3 * year, EventKind::Created),
    ])
    .unwrap();
    let now = T0 + 6 * year;
    // 시간 칸: 지금은 6년 뒤라 500일 모두 접힘 → 먼저 "지금 = 500일째 + 1일"로 접기만 본다.
    let soon = T0 + 501 * MS_PER_DAY;
    let mut folded = 0;
    loop {
        let r = l.prune(soon, settings).unwrap();
        folded += r.folded_days;
        if !r.more {
            break;
        }
    }
    // 400일 안(어제까지 400일)은 남고 앞 101일이 접혔다.
    assert_eq!(folded, 101);
    let first = Uuid::from_u128(1);
    assert!(l.usage_of(first, day0 as u32).unwrap().is_empty());
    let d = l.daily_of(first, day0 as u32).unwrap().unwrap();
    assert_eq!((d.net_rx_packets, d.measured_ms), (30, 2 * MS_PER_HOUR));
    assert_eq!(l.usage_of(first, (day0 + 499) as u32).unwrap().len(), 2);
    assert_eq!(l.pruned_day().unwrap(), Some(utc_day(soon)));

    let mut report = PruneReport::default();
    loop {
        let r = l.prune(now, settings).unwrap();
        report.deleted_events += r.deleted_events;
        report.deleted_subjects += r.deleted_subjects;
        report.deleted_daily += r.deleted_daily;
        if !r.more {
            break;
        }
    }
    let kinds = |id| -> Vec<u64> {
        l.events_of(SubjectKind::Vm, Uuid::from_u128(id))
            .unwrap()
            .iter()
            .map(|e| e.raft_index)
            .collect()
    };
    assert_eq!(kinds(1), [2]);
    assert!(kinds(2).is_empty());
    assert_eq!(kinds(3), [5]);
    assert_eq!((report.deleted_events, report.deleted_subjects), (3, 1));
    // 날 합은 5년(365.25일 × 5) 앞의 것만 지웠다 — 첫 365일.
    assert_eq!(report.deleted_daily, 365);
    assert!(l.daily_of(first, day0 as u32).unwrap().is_none());
    assert!(l.daily_of(first, (day0 + 400) as u32).unwrap().is_some());
    assert!(
        l.subjects()
            .unwrap()
            .iter()
            .all(|s| s.1 != Uuid::from_u128(2))
    );
}

/// 보존(계획 87-7 리뷰 1): 기한 앞에 남겨야 하는 근거 사건(살아 있는 VM의 마지막 사건)이 한 번에 훑는 수보다 많아도, 그 뒤의
/// 지울 사건(지운 VM)을 지운다 — 앞에 쌓인 근거가 보존을 막지 않는다.
#[test]
fn retention_is_not_stuck_behind_many_kept_events() {
    let l = Ledger::open_in_memory().unwrap();
    let settings = MeteringSettings::default();
    let year = orbivisor_types::metering::MS_PER_YEAR;
    let kept = (PRUNE_BUDGET * 4 + 10) as u128;
    // 6년 전 만든 뒤 바뀌지 않은 VM이 많고(근거로 남음), 그 뒤에 6년 전 만들고 지운 VM 하나
    let mut events: Vec<MeterEvent> = (0..kept)
        .map(|i| vm_event(1000 + i, i as u64 + 1, T0, EventKind::Created))
        .collect();
    events.push(vm_event(7, kept as u64 + 1, T0 + 1, EventKind::Created));
    events.push(vm_event(7, kept as u64 + 2, T0 + 2, EventKind::Deleted));
    l.write_events(&events).unwrap();
    let mut deleted = 0;
    for _ in 0..100 {
        let r = l.prune(T0 + 6 * year, settings).unwrap();
        deleted += r.deleted_events;
        if !r.more {
            break;
        }
    }
    assert_eq!(deleted, 2);
    assert!(
        l.events_of(SubjectKind::Vm, Uuid::from_u128(7))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        l.events_of(SubjectKind::Vm, Uuid::from_u128(1000))
            .unwrap()
            .len(),
        1
    );
}

/// 크기(설계 §4.3, 리뷰의 "실험실 12시간 결과" 교훈): 보존보다 긴 자료를 넣고 접기를 16바퀴 하면 파일이 정상 상태에 머문다(±10%).
/// 줄 크기도 잰다(시간 칸 날 줄·사건).
#[test]
fn the_ledger_file_stays_bounded_under_insert_and_prune() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join(METERING_FILE);
    let l = Ledger::open(&path, 8 << 20).unwrap();
    // 보존을 줄여(시간 칸 31일, 날 합 1년) 10바퀴 안에 정상 상태에 닿게 한다.
    let settings = MeteringSettings {
        enabled: true,
        hourly_retention_days: 31,
        retention_years: 1,
    };
    const VMS: u128 = 8;
    let day0 = T0 / MS_PER_DAY;
    let mut index = 0;
    let mut sizes = Vec::new();
    for round in 0..16u64 {
        // 한 "해"는 60일(시험 시간) — 날마다 VM마다 24칸
        for d in 0..60u64 {
            let day = day0 + round * 60 + d;
            let slots: Vec<UsageSlot> = (0..VMS)
                .flat_map(|vm| (0..24).map(move |h| slot(vm + 1, day * 24 + h, 5, 0, 1000 + h)))
                .collect();
            index += 1;
            put(&l, index, &slots);
        }
        let now = (day0 + (round + 1) * 60) * MS_PER_DAY;
        let mut events = Vec::new();
        for vm in 0..VMS {
            index += 1;
            events.push(vm_event(vm + 1, index, now - 1, EventKind::Changed));
            index += 1;
            events.push(MeterEvent {
                subject: Uuid::from_u128(100 + vm),
                at_ms: now - 1,
                raft_index: index,
                kind: EventKind::Changed,
                shape: Shape::Volume(VolumeShape {
                    size_bytes: index,
                    pool: PoolRef {
                        id: None,
                        name: "local".into(),
                        backend: Some("dir".into()),
                    },
                    format: ImageFormat::Qcow2,
                    linked: false,
                    content: VolumeContent::Disk,
                    folder: None,
                    name: "v".into(),
                }),
                folder_path: None,
                changed_by: None,
                approx_time: false,
            });
        }
        l.write_events(&events).unwrap();
        while l.prune(now, settings).unwrap().more {}
        sizes.push(std::fs::metadata(&path).unwrap().len());
    }
    // 줄 크기: 시간 칸 날 줄 하나(24칸)
    let row = {
        let txn = l.db.begin_read().unwrap();
        let t = txn.open_table(USAGE_DAY).unwrap();
        let mut n = 0usize;
        let mut bytes = 0usize;
        for item in t.iter().unwrap() {
            let (_, v) = item.unwrap();
            n += 1;
            bytes += v.value().len();
        }
        bytes.checked_div(n).unwrap_or(0)
    };
    let event = {
        let txn = l.db.begin_read().unwrap();
        let t = txn.open_table(EVENTS).unwrap();
        let v: Vec<usize> = t
            .iter()
            .unwrap()
            .map(|i| i.unwrap().1.value().1.len())
            .collect();
        v.iter().sum::<usize>() / v.len().max(1)
    };
    println!("metering ledger file per round: {sizes:?}; usage day row {row} B; event {event} B");
    // redb가 파일을 한 번 계단으로 늘린 뒤(시간 칸 index 표 `usage_seq`를 더한 87-3부터 8바퀴째) 같은 크기에 머문다 —
    // 30바퀴까지 재어도 8바퀴째부터 같았다.
    let steady = &sizes[9..];
    let (min, max) = (steady.iter().min().unwrap(), steady.iter().max().unwrap());
    assert!(
        (*max as f64) <= (*min as f64) * 1.1,
        "the file keeps growing: {sizes:?}"
    );
    // 1,000 VM × 400일 시간 칸의 위쪽 한계를 셀 근거(설계 §4.3의 0.6 KiB 견적보다 크면 알린다)
    assert!(row < 1024, "a usage day row is {row} bytes");
    assert!(event < 400, "an event is {event} bytes");
}

/// 적용 길의 비용(설계 §8.4 — VM 쓰기당 ≤ 20 µs 목표, 디버그 빌드라 넉넉히 본다): 청구와 무관한 status 쓰기 1만 개와
/// 바뀜 1만 개.
#[test]
fn apply_stays_fast_on_ten_thousand_writes() {
    let mut f = ready();
    let mut setup = vec![];
    for i in 0..100u128 {
        setup.push(create(
            Kind::Vm,
            1000 + i,
            &format!("vm{i}"),
            vm_spec(1, 1024, &["root"]),
            running(1, 1024, &["root"], 9),
        ));
    }
    f.apply(setup);
    let run = |f: &mut Fixture, change: bool| {
        let mut cmds = Vec::with_capacity(10_000);
        for n in 0..10_000u64 {
            let vm = 1000 + u128::from(n % 100);
            let mut s = running(1, 1024, &["root"], 9);
            if change {
                s["node"] = json!(Uuid::from_u128(u128::from(n % 7)));
            } else {
                s["guest_os"] = json!(format!("os {n}"));
            }
            cmds.push(wrap(
                ChangeMeta {
                    at_ms: T0 + n,
                    ..ChangeMeta::system()
                },
                status(Kind::Vm, vm, s),
            ));
        }
        let start = Instant::now();
        for chunk in cmds.chunks(100) {
            f.apply(chunk.to_vec());
        }
        start.elapsed()
    };
    // 기준: 계량 없는 저장소
    let base = {
        let mut cmds = vec![];
        for i in 0..100u128 {
            cmds.push(create(
                Kind::Vm,
                1000 + i,
                &format!("vm{i}"),
                vm_spec(1, 1024, &["root"]),
                running(1, 1024, &["root"], 9),
            ));
        }
        let store = Store::open_in_memory().unwrap();
        let mut next = 1;
        let mk = |cmds: Vec<Command>, next: &mut u64| -> Vec<Entry<TypeConfig>> {
            cmds.into_iter()
                .map(|c| {
                    let e = entry(*next, c);
                    *next += 1;
                    e
                })
                .collect()
        };
        StateMachine::apply_entries(store.db(), None, mk(cmds, &mut next)).unwrap();
        let mut cmds = Vec::with_capacity(10_000);
        for n in 0..10_000u64 {
            let mut s = running(1, 1024, &["root"], 9);
            s["guest_os"] = json!(format!("os {n}"));
            cmds.push(wrap(
                ChangeMeta {
                    at_ms: T0 + n,
                    ..ChangeMeta::system()
                },
                status(Kind::Vm, 1000 + u128::from(n % 100), s),
            ));
        }
        let start = Instant::now();
        for chunk in cmds.chunks(100) {
            StateMachine::apply_entries(store.db(), None, mk(chunk.to_vec(), &mut next)).unwrap();
        }
        start.elapsed()
    };
    let quiet = run(&mut f, false);
    let busy = run(&mut f, true);
    let per = |d: std::time::Duration| d.as_secs_f64() * 1e6 / 10_000.0;
    println!(
        "apply 10k VM status writes: no metering {:.1} µs/entry, metering without events {:.1} µs/entry (+{:.1}), with events {:.1} µs/entry",
        per(base),
        per(quiet),
        per(quiet) - per(base),
        per(busy)
    );
    let events: usize = (0..100u128)
        .map(|i| f.events(SubjectKind::Vm, 1000 + i).len())
        .sum();
    // baseline 없음(설정 뒤에 만듦): 만들기 100 + 노드 바뀜(같은 노드 연속은 사건 없음)
    assert!(events > 100 && events <= 10_100, "{events}");
    // 디버그 빌드에서도 사건 없는 쓰기의 더한 비용은 엔트리당 1 ms 아래
    assert!(per(quiet) - per(base) < 1000.0);
}

#[test]
fn baseline_covers_every_vm_and_volume_in_one_entry() {
    let mut f = Fixture::new();
    let mut cmds = vec![
        folder(),
        create(
            Kind::StoragePool,
            POOL,
            "local",
            json!({ "backend": { "kind": "dir", "path": "/srv" } }),
            json!({}),
        ),
    ];
    for i in 0..50u128 {
        cmds.push(create(
            Kind::Volume,
            2000 + i,
            &format!("v{i}"),
            volume_spec(1),
            json!({}),
        ));
        cmds.push(create(
            Kind::Vm,
            3000 + i,
            &format!("vm{i}"),
            vm_spec(1, 512, &[&format!("v{i}")]),
            stopped(),
        ));
    }
    f.apply(cmds);
    let index = f.next;
    f.apply(vec![wrap(
        web(T0),
        create(
            Kind::Settings,
            SETTINGS,
            "cluster",
            settings(true),
            json!({}),
        ),
    )]);
    for i in 0..50u128 {
        let e = f.events(SubjectKind::Vm, 3000 + i);
        assert_eq!(
            (e.len(), e[0].raft_index, e[0].kind),
            (1, index, EventKind::Baseline)
        );
        assert!(matches!(&e[0].shape, Shape::Vm(v) if v.disks == [Uuid::from_u128(2000 + i)]));
        assert_eq!(f.events(SubjectKind::Volume, 2000 + i).len(), 1);
    }
}

/// 실제 크기 재기(설계 §4.3·§8.4 — 1,000 VM): 시간 칸 400일 + 날 합 5년 + VM마다 사건 50개를 넣은 파일. 오래 걸려 따로 돈다:
/// `cargo test --release -p orbivisor-cluster --lib full_scale -- --ignored --nocapture`
#[test]
#[ignore]
fn full_scale_ledger_size() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join(METERING_FILE);
    let l = Ledger::open(&path, 8 << 20).unwrap();
    const VMS: u128 = 1000;
    let day0 = T0 / MS_PER_DAY;
    let mut index = 0;
    for d in 0..400u64 {
        let day = day0 + d;
        let slots: Vec<UsageSlot> = (0..VMS)
            .flat_map(|vm| {
                (0..24).map(move |h| slot(vm + 1, day * 24 + h, 5, 0, 1000 + h * 37 + vm as u64))
            })
            .collect();
        index += 1;
        put(&l, index, &slots);
    }
    let hourly = std::fs::metadata(&path).unwrap().len();
    let txn = l.db.begin_write().unwrap();
    {
        let mut daily = txn.open_table(USAGE_DAILY).unwrap();
        let total = fold_day(
            &(0..24)
                .map(|h| slot(1, h, 5, 0, 1000 + h))
                .collect::<Vec<_>>(),
        );
        for d in 0..1826u32 {
            for vm in 1..=VMS {
                daily
                    .insert((d, vm), encode_totals(&total).as_slice())
                    .unwrap();
            }
        }
    }
    txn.commit().unwrap();
    let with_daily = std::fs::metadata(&path).unwrap().len();
    let mut events = Vec::new();
    for vm in 1..=VMS {
        for n in 0..50u64 {
            index += 1;
            events.push(vm_event(vm, index, T0 + n * MS_PER_DAY, EventKind::Changed));
        }
    }
    for chunk in events.chunks(5000) {
        l.write_events(chunk).unwrap();
    }
    let all = std::fs::metadata(&path).unwrap().len();
    let mib = |b: u64| b as f64 / (1 << 20) as f64;
    let allocated = |l: &Ledger| {
        let txn = l.db.begin_write().unwrap();
        let st = txn.stats().unwrap();
        let a = st.allocated_pages() * st.page_size() as u64;
        txn.abort().unwrap();
        a
    };
    let stored = |name: &str| {
        use redb::{ReadableTableMetadata, TableHandle};
        let txn = l.db.begin_read().unwrap();
        let h = txn
            .list_tables()
            .unwrap()
            .find(|h| h.name() == name)
            .unwrap();
        let t = txn.open_untyped_table(h).unwrap();
        (t.len().unwrap(), t.stats().unwrap().stored_bytes())
    };
    for name in [
        "usage_day",
        "usage_daily",
        "events",
        "event_seq",
        "subjects",
    ] {
        let (rows, bytes) = stored(name);
        println!("  {name}: {rows} rows, {:.1} MiB stored", mib(bytes));
    }
    println!(
        "  allocated {:.1} MiB in a {:.1} MiB file",
        mib(allocated(&l)),
        mib(all)
    );
    drop(l);
    let mut db = redb::Database::open(&path).unwrap();
    db.compact().unwrap();
    drop(db);
    println!(
        "  after compact: file {:.1} MiB",
        mib(std::fs::metadata(&path).unwrap().len())
    );
    println!(
        "1000 VMs: hourly 400 d {:.1} MiB; + daily 5 y {:.1} MiB; + 50 events/VM {:.1} MiB",
        mib(hourly),
        mib(with_daily),
        mib(all)
    );
}

/// 장부 페이지 캐시: 저장소 캐시의 1/4(8 MiB 이상), 정하지 않으면 64 MiB(redb 기본 1 GiB가 아님)
#[test]
fn ledger_cache_follows_the_store_cache() {
    assert_eq!(super::ledger_cache_bytes(None), 64 << 20);
    assert_eq!(super::ledger_cache_bytes(Some(256 << 20)), 64 << 20);
    assert_eq!(super::ledger_cache_bytes(Some(16 << 20)), 8 << 20);
}
