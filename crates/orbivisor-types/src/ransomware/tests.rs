use serde_json::json;

use crate::dr::DR_TEST_LABEL;
use crate::recovery_check::RECOVERY_CHECK_LABEL;

use super::writes::{Baseline, LEARN_MINUTES, Minute, WriteGuard, WriteWatch};
use super::*;

const NOW: u64 = 1_798_800_000;
const MIB: u64 = 1 << 20;

fn vm(name: &str) -> Vm {
    let spec = json!({ "machine": "q35", "cpu": { "sockets": 1, "cores": 1 }, "memory_mib": 512, "disks": [], "nics": [], "power": "running" });
    Resource::new(name, serde_json::from_value(spec).unwrap())
}

fn policy(name: &str, extra: serde_json::Value) -> RansomwarePolicy {
    let mut spec = json!({ "vms": { "all": true } });
    spec.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    Resource::new(name, serde_json::from_value(spec).unwrap())
}

fn signal(mib: u64) -> WriteSignal {
    WriteSignal {
        written_bytes: mib * MIB,
        read_bytes: mib * MIB,
        incompressible: 98,
        usual_bytes: 32 * MIB,
        usual_incompressible: None,
    }
}

fn canary(changed: &[&str], missing: &[&str]) -> Option<CanarySignal> {
    let own = |p: &[&str]| p.iter().map(|s| s.to_string()).collect();
    CanarySignal::from_guest(own(changed), own(missing))
}

fn incident(vm: Uuid, policy: Uuid, evidence: Evidence, at: u64) -> RansomwareIncident {
    let spec = RansomwareIncidentSpec {
        vm,
        vm_name: "web".into(),
        policy,
        policy_name: "all".into(),
        opened_at: at,
        since: at - 180,
    };
    let mut i: RansomwareIncident = Resource::new("web-1", spec);
    i.status = RansomwareIncidentStatus::open(evidence, at);
    i
}

fn writes(mib: u64) -> Evidence {
    Evidence {
        writes: Some(signal(mib)),
        ..Default::default()
    }
}

fn contained(state: ContainState, at: u64) -> Option<Containment> {
    Some(Containment {
        state,
        at,
        isolate: true,
        limit_writes: false,
        by: None,
        applied_at: None,
        error: None,
    })
}

// ---- 정책 ----

/// 막기는 고른 정책에서만 한다: 기본값은 지켜보고 스냅샷까지다.
#[test]
fn defaults_never_touch_a_running_vm() {
    let p = policy("all", json!({})).spec;
    assert!(p.enabled && p.snapshot);
    assert!(!p.isolate && !p.limit_writes && !p.canary);
    assert_eq!((p.contain_at, p.max_contained), (ThreatLevel::Attack, 3));
    assert_eq!(p.validate(), Ok(()));
    for (bad, want) in [
        (
            json!({ "max_contained": 0 }),
            RansomwarePolicyError::MaxContained,
        ),
        (
            json!({ "max_contained": 101 }),
            RansomwarePolicyError::MaxContained,
        ),
        (
            json!({ "vms": { "labels": {} } }),
            RansomwarePolicyError::NoVms,
        ),
    ] {
        assert_eq!(policy("p", bad).spec.validate(), Err(want));
    }
}

#[test]
fn the_first_enabled_policy_by_name_guards_a_vm() {
    let policies = [
        policy("c-all", json!({})),
        policy("b-web", json!({ "vms": { "names": ["web"] } })),
        policy("a-off", json!({ "enabled": false })),
    ];
    let name = |vm: &Vm| policy_for(&policies, vm).map(|p| p.name.as_str());
    assert_eq!(name(&vm("web")), Some("b-web"));
    assert_eq!(name(&vm("db")), Some("c-all"));
    for label in [RECOVERY_CHECK_LABEL, DR_TEST_LABEL] {
        let mut test = vm("web");
        test.labels.insert(label.into(), "x".into());
        assert_eq!(name(&test), None);
    }
}

// ---- 신호 ----

#[test]
fn evidence_levels() {
    let e = |writes: bool, canary, agent_stopped| Evidence {
        writes: writes.then(|| signal(500)),
        canary,
        agent_stopped,
    };
    use ThreatLevel::{Attack, Suspected};
    for (evidence, want) in [
        (e(false, None, false), None),
        // 에이전트가 꺼진 것만으로는(업데이트, 재부팅) 아무것도 아니다.
        (e(false, None, true), None),
        (e(true, None, false), Some(Suspected)),
        (e(true, None, true), Some(Attack)),
        (
            e(false, canary(&[], &["/home/a/z.docx"]), false),
            Some(Suspected),
        ),
        // 사용자나 폴더를 지우는 일상 작업도 미끼를 여럿 없앤다.
        (e(false, canary(&[], &["/a", "/b"]), false), Some(Suspected)),
        (e(true, canary(&[], &["/a"]), false), Some(Attack)),
        (e(false, canary(&["/a"], &[]), false), Some(Attack)),
    ] {
        assert_eq!(evidence.level(), want, "{evidence:?}");
    }
}

/// 게스트가 알린 경로는 믿지 않는다: 제어 문자를 지우고, 자르고, 개수를 둔다.
#[test]
fn guest_paths_are_cleaned() {
    assert_eq!(canary(&[], &[]), None);
    let c = canary(&["/a\u{1b}[31m\nb"], &[&"x".repeat(9000)]).unwrap();
    assert_eq!(c.changed, ["/a[31mb"]);
    assert_eq!(c.missing[0].len(), 512);
    let many: Vec<String> = (0..500).map(|i| format!("/f{i}")).collect();
    assert_eq!(
        CanarySignal::from_guest(many, vec![])
            .unwrap()
            .changed
            .len(),
        8
    );
}

#[test]
fn the_reason_says_what_was_seen() {
    let e = Evidence {
        writes: Some(signal(700)),
        canary: canary(&["/home/kim/~a.docx", "/srv/~a.docx"], &[]),
        agent_stopped: true,
    };
    assert_eq!(
        e.reason(),
        "decoy file changed: /home/kim/~a.docx and 1 more; 700 MiB rewritten per minute (usually up to 32 MiB) and 98% of it does not compress; the guest agent was stopped during these writes"
    );
}

// ---- 사건 ----

/// 같은 신호가 이어져도 Raft에 다시 쓰지 않고, 단계가 오르거나 새 종류의 신호면 쓴다.
#[test]
fn an_open_incident_changes_only_when_it_learns_something() {
    let mut s = RansomwareIncidentStatus::open(writes(500), NOW);
    assert_eq!(s.level, ThreatLevel::Suspected);
    assert!(!s.add(writes(900), NOW + 60));
    assert_eq!(s.events.len(), 1);
    let touched = Evidence {
        canary: canary(&["/home/a"], &[]),
        ..Default::default()
    };
    assert!(s.add(touched.clone(), NOW + 70));
    assert_eq!(s.level, ThreatLevel::Attack);
    assert!(s.reason.starts_with("decoy file changed") && s.reason.contains("500 MiB"));
    assert_eq!(s.events[1].kind, IncidentEventKind::Raised);
    assert!(!s.add(touched, NOW + 80));
}

#[test]
fn events_are_bounded_and_keep_the_first() {
    let mut s = RansomwareIncidentStatus::open(writes(500), NOW);
    for i in 0..300 {
        s.note(NOW + i, IncidentEventKind::Released, None, i.to_string());
    }
    assert_eq!(s.events.len(), 100);
    assert_eq!(s.events[0].kind, IncidentEventKind::Opened);
    assert_eq!(s.events[99].detail, "299");
}

#[test]
fn responses_go_from_urgent_to_slow() {
    let on = policy("p", json!({ "isolate": true, "limit_writes": true })).spec;
    let mut s = RansomwareIncidentStatus::open(writes(500), NOW);
    // 의심이면 막지 않는다(기본은 공격부터).
    assert_eq!(respond(&s, Some(&on), 0), Some(Response::Lock));
    s.level = ThreatLevel::Attack;
    let (isolate, limit_writes) = (true, true);
    let contain = Response::Contain {
        isolate,
        limit_writes,
    };
    assert_eq!(respond(&s, Some(&on), 2), Some(contain));
    let hold = Response::Hold {
        isolate,
        limit_writes,
    };
    assert_eq!(respond(&s, Some(&on), 3), Some(hold));
    // 사람이 푼 뒤에는 같은 사건이 다시 막지 않는다.
    s.containment = contained(ContainState::Released, NOW);
    assert_eq!(respond(&s, Some(&on), 0), Some(Response::Lock));
    let done = Taken {
        at: NOW,
        result: TakenResult::Done,
        detail: String::new(),
    };
    s.lock = Some(done.clone());
    assert_eq!(respond(&s, Some(&on), 0), Some(Response::Snapshot));
    // 정책이 지워지거나 꺼지면 새로 만들지 않는다.
    assert_eq!(respond(&s, None, 0), None);
    s.snapshot = Some(done);
    assert_eq!(respond(&s, Some(&on), 0), None);
}

/// 한 VM이 몇 번을 부르든 하나로 세고, 기다리는 것과 한 시간이 지난 것은 세지 않는다.
#[test]
fn one_vm_cannot_use_up_the_limit() {
    let (p, a, b) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let make = |vm, state, at| {
        let mut i = incident(vm, p, writes(500), at);
        i.status.containment = contained(state, at);
        i
    };
    let list = [
        make(a, ContainState::Released, NOW - 1000),
        make(a, ContainState::On, NOW - 10),
        make(b, ContainState::Held, NOW - 10),
        make(b, ContainState::On, NOW - 3600),
    ];
    let folder = BTreeSet::from([a, b]);
    assert_eq!(contained_recently(&list, p, &folder, NOW), 1);
    assert_eq!(contained_recently(&list, Uuid::now_v7(), &folder, NOW), 0);
    // 다른 폴더의 VM과 사람이 막은 것은 세지 않는다.
    assert_eq!(contained_recently(&list, p, &BTreeSet::from([b]), NOW), 0);
    let mut by_hand = make(b, ContainState::On, NOW);
    by_hand.status.containment.as_mut().unwrap().by = Some("admin".into());
    assert_eq!(contained_recently(&[by_hand], p, &folder, NOW), 0);
}

/// 사건이 열린 동안 붙잡는 것은 의심이 시작되기 전의 복구 지점이다.
#[test]
fn points_from_before_the_suspicion_are_held() {
    let i = incident(Uuid::now_v7(), Uuid::now_v7(), writes(400), NOW);
    let vm = i.spec.vm;
    assert_eq!(
        held(std::slice::from_ref(&i)),
        BTreeMap::from([(vm, i.spec.since)])
    );
    let mut closed = i;
    closed.status.closed = Some(Closed {
        at: NOW,
        by: "admin".into(),
        false_alarm: false,
        note: String::new(),
    });
    assert!(held(&[closed]).is_empty());
}

#[test]
fn closing_lifts_the_containment_and_a_false_alarm_restores_trust() {
    let mut i = incident(Uuid::now_v7(), Uuid::now_v7(), writes(400), NOW);
    i.status.containment = contained(ContainState::On, NOW);
    assert!(i.status.contains().is_some());
    let set = restraint(std::slice::from_ref(&i), i.spec.vm);
    let c = i.status.containment.as_ref().unwrap();
    assert_eq!((set.isolate, set.limit_writes), (c.isolate, c.limit_writes));
    assert!(set.isolate || set.limit_writes);
    let other = restraint(std::slice::from_ref(&i), Uuid::now_v7());
    assert_eq!(other, Restraint::default());
    assert_eq!(i.distrust_after(), Some(NOW - 180 - 600));
    let vm = i.spec.vm;
    let mut close = |false_alarm| {
        i.status.closed = Some(Closed {
            at: NOW,
            by: "admin".into(),
            false_alarm,
            note: String::new(),
        });
        i.clone()
    };
    let real = close(false);
    assert!(real.status.contains().is_none());
    assert_eq!(
        restraint(std::slice::from_ref(&real), vm),
        Restraint::default()
    );
    assert_eq!(real.distrust_after(), Some(NOW - 780));
    assert_eq!(tolerated(&[real], vm, NOW), 0);
    let wrong = [close(true)];
    assert_eq!(wrong[0].distrust_after(), None);
    assert_eq!(tolerated(&wrong, vm, NOW), 600 * MIB);
    assert_eq!(tolerated(&wrong, Uuid::now_v7(), NOW), 0);
    assert_eq!(tolerated(&wrong, vm, NOW + 31 * DAY), 0);
}

#[test]
fn only_closed_incidents_expire() {
    let old = |days: u64, closed: bool| {
        let mut i = incident(
            Uuid::now_v7(),
            Uuid::now_v7(),
            writes(400),
            NOW - days * DAY,
        );
        i.status.closed = closed.then(|| Closed {
            at: NOW - days * DAY,
            by: "admin".into(),
            false_alarm: false,
            note: String::new(),
        });
        i
    };
    let list = [old(200, false), old(91, true), old(89, true)];
    assert_eq!(expired(&list, NOW), [list[1].id]);
    let many: Vec<_> = (0..205).map(|i| old(i % 50, true)).collect();
    assert_eq!(expired(&many, NOW).len(), 5);
}

// ---- 쓰기 ----

fn minute(mib: u64, read: u64, share: impl Into<Option<u8>>) -> Minute {
    Minute {
        written: mib * MIB,
        read: read * MIB,
        incompressible: share.into(),
    }
}

/// 평소 조용하고 이따금 눌리는 것을 쓰는 VM
fn taught() -> WriteGuard {
    let mut g = WriteGuard::default();
    for i in 0..200 {
        let m = match i % 20 {
            0 => minute(50, 5, 20),
            _ => minute(3, 1, None),
        };
        assert_eq!(g.observe(m, 0), None);
    }
    assert_eq!(g.watch(), WriteWatch::Watching);
    g
}

fn feed(g: &mut WriteGuard, m: Minute, times: usize) -> Vec<bool> {
    (0..times).map(|_| g.observe(m, 0).is_some()).collect()
}

#[test]
fn three_minutes_of_encryption_raise_a_signal() {
    let mut g = taught();
    let bad = minute(600, 580, 99);
    assert_eq!(feed(&mut g, bad, 2), [false, false]);
    assert!(g.is_alert());
    let s = g.observe(bad, 0).unwrap();
    assert_eq!((s.written_bytes, s.incompressible), (600 * MIB, 99));
    assert_eq!(
        (s.usual_bytes, s.usual_incompressible),
        (64 * MIB, Some(25))
    );
    // 신호를 낸 분들은 평소로 배우지 않으므로 이어지면 다시 신호가 난다.
    assert_eq!(feed(&mut g, bad, 3), [false, false, true]);
}

/// 각각 조건 하나씩만 어긴 것은 신호가 아니다.
#[test]
fn ordinary_heavy_work_is_not_a_signal() {
    for (what, m) in [
        ("내려받기·복원(읽지 않음)", minute(600, 10, 99)),
        ("데이터베이스 적재(눌림)", minute(600, 600, 40)),
        ("적은 양", minute(200, 200, 99)),
    ] {
        assert_eq!(feed(&mut taught(), m, 10), [false; 10], "{what}");
    }
}

#[test]
fn a_vm_that_always_writes_media_is_not_assessed() {
    let mut g = WriteGuard::default();
    for _ in 0..100 {
        g.observe(minute(40, 40, 99), 0);
    }
    assert_eq!(g.watch(), WriteWatch::NotAssessed { incompressible: 95 });
    assert_eq!(feed(&mut g, minute(5000, 5000, 99), 5), [false; 5]);
}

#[test]
fn nothing_is_judged_while_learning() {
    let mut g = WriteGuard::default();
    assert_eq!(
        feed(&mut g, minute(900, 900, 99), LEARN_MINUTES as usize - 1),
        vec![false; LEARN_MINUTES as usize - 1]
    );
    assert_eq!(g.watch(), WriteWatch::Learning { minutes: 59 });
}

/// 재지 못한 분(백업 중)은 이어짐을 끊지 않고, 조용한 분은 끊는다.
#[test]
fn unmeasured_minutes_neither_break_nor_extend_the_streak() {
    let bad = minute(600, 600, 99);
    let mut g = taught();
    feed(&mut g, bad, 2);
    assert_eq!(feed(&mut g, minute(600, 600, None), 3), [false; 3]);
    assert!(g.observe(bad, 0).is_some());
    let mut g = taught();
    feed(&mut g, bad, 2);
    g.observe(minute(1, 0, None), 0);
    assert!(!g.is_alert());
    assert_eq!(feed(&mut g, bad, 2), [false; 2]);
}

/// 오탐으로 닫은 양까지는 봐주고, 그보다 많으면 다시 신호다.
#[test]
fn a_dismissed_amount_is_tolerated() {
    let mut g = taught();
    let nightly = minute(600, 600, 99);
    assert!((0..6).all(|_| g.observe(nightly, 900 * MIB).is_none()));
    let more = minute(1000, 1000, 99);
    assert!((0..3).any(|_| g.observe(more, 900 * MIB).is_some()));
}

/// 평소가 많은 VM은 그만큼 문턱이 높고, 오래된 평소는 흐려진다.
#[test]
fn the_threshold_follows_the_vm_and_forgets() {
    let mut g = WriteGuard::default();
    feed(&mut g, minute(300, 300, 30), 300);
    // 평소의 위 끝 512 MiB의 네 배
    assert_eq!(feed(&mut g, minute(2000, 2000, 99), 4), [false; 4]);
    assert_eq!(
        feed(&mut g, minute(2100, 2100, 99), 3),
        [false, false, true]
    );
    let mut b = WriteGuard::default();
    feed(&mut b, minute(3, 0, None), 30_000);
    assert!(b.baseline().minutes() < 7 * 1440);
    // 노드가 파일로 남겼다가 되살린다.
    let json = serde_json::to_string(b.baseline()).unwrap();
    let back: Baseline = serde_json::from_str(&json).unwrap();
    assert_eq!(WriteGuard::new(back).watch(), WriteWatch::Watching);
}
