use serde_json::json;

use super::*;
use crate::backup::{BackupSpec, BackupStatus, BackupVerify};
use crate::backup_suspicion::Suspicion;

fn vm_spec(networks: &[&str]) -> VmSpec {
    let nics: Vec<_> = networks
        .iter()
        .map(|n| json!({ "network": n, "model": "virtio" }))
        .collect();
    serde_json::from_value(json!({
        "cpu": { "cores": 1 },
        "memory_mib": 512,
        "machine": "virt",
        "disks": [ { "volume": "root", "bus": "virtio-blk" } ],
        "nics": nics
    }))
    .unwrap()
}

fn vm_id() -> Uuid {
    Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0001)
}

/// 저장소 `offsite`의 `ready` 백업
fn store_backup(name: &str, created_at: u64) -> Backup {
    let mut b = Resource::new(
        name,
        BackupSpec {
            vm: vm_id(),
            vm_name: "web".into(),
            pool: String::new(),
            store: Some("offsite".into()),
            source: None,
            vm_spec: vm_spec(&["lan"]),
            job: None,
            origin: None,
            incremental: false,
            max_chain: None,
        },
    );
    b.status = BackupStatus {
        phase: BackupPhase::Ready,
        created_at: Some(created_at),
        ..Default::default()
    };
    b
}

/// 풀 `bk`의 `ready` 백업
fn pool_backup(name: &str, created_at: u64) -> Backup {
    let mut b = store_backup(name, created_at);
    b.spec.pool = "bk".into();
    b.spec.store = None;
    b
}

fn suspicion(dismissed: bool) -> Suspicion {
    Suspicion {
        at: 1,
        change: 0.6,
        ratio: 0.99,
        baseline_change: 0.03,
        baseline_ratio: 0.4,
        reason: "60% of the disk changed".into(),
        dismissed_by: dismissed.then(|| "admin".into()),
        dismissed_at: dismissed.then_some(2),
    }
}

fn suspicious(mut b: Backup) -> Backup {
    b.status.suspicion = Some(suspicion(false));
    b
}

fn verify(state: VerifyState) -> Option<BackupVerify> {
    Some(BackupVerify {
        at: 5,
        state,
        bad_chunks: 0,
        error: None,
    })
}

fn boot(state: BootState) -> Option<BootCheck> {
    Some(BootCheck {
        at: 6,
        state,
        wait: CheckWait::Agent,
        detail: "VM stopped after 12s".into(),
        check: Uuid::now_v7(),
        os: None,
    })
}

fn verdicts(p: &RecoveryPoints) -> Vec<(&str, PointVerdict)> {
    p.points
        .iter()
        .map(|p| (p.name.as_str(), p.verdict))
        .collect()
}

fn name_of(bs: &[Backup], id: Option<Uuid>) -> Option<&str> {
    id.and_then(|id| bs.iter().find(|b| b.id == id))
        .map(|b| b.name.as_str())
}

// ---- recovery_points ----

#[test]
fn no_suspicion_recommends_the_newest() {
    let bs = vec![
        store_backup("b1", 100),
        store_backup("b3", 300),
        store_backup("b2", 200),
    ];
    let p = recovery_points(&bs, vm_id(), None);
    assert_eq!(
        verdicts(&p),
        vec![
            ("b3", PointVerdict::Clean),
            ("b2", PointVerdict::Clean),
            ("b1", PointVerdict::Clean)
        ]
    );
    assert_eq!(name_of(&bs, p.recommended), Some("b3"));
    assert_eq!(p.cutoff, None);
    assert_eq!(p.points[0].target, "store:offsite");
    assert_eq!(p.points[0].created_at, 300);
    assert_eq!(p.points[0].reason, "no suspicion");
}

#[test]
fn one_suspicion_cuts_it_and_later_backups() {
    let bs = vec![
        store_backup("b1", 100),
        store_backup("b2", 200),
        suspicious(store_backup("b3", 300)),
        store_backup("b4", 400),
    ];
    let p = recovery_points(&bs, vm_id(), None);
    assert_eq!(
        verdicts(&p),
        vec![
            ("b4", PointVerdict::AfterSuspicion),
            ("b3", PointVerdict::Suspicious),
            ("b2", PointVerdict::Clean),
            ("b1", PointVerdict::Clean)
        ]
    );
    assert_eq!(name_of(&bs, p.recommended), Some("b2"));
    assert_eq!(
        p.cutoff,
        Some(Cutoff {
            at: 300,
            reason: CutoffReason::Suspicion {
                backup: bs[2].id,
                name: "b3".into()
            }
        })
    );
    assert_eq!(p.points[0].reason, "made at or after suspicious backup b3");
    assert_eq!(p.points[1].reason, "60% of the disk changed");
}

#[test]
fn two_suspicions_cut_at_the_earliest() {
    let bs = vec![
        store_backup("b1", 100),
        suspicious(store_backup("b2", 200)),
        store_backup("b3", 300),
        suspicious(store_backup("b4", 400)),
    ];
    let p = recovery_points(&bs, vm_id(), None);
    assert_eq!(
        verdicts(&p),
        vec![
            ("b4", PointVerdict::Suspicious),
            ("b3", PointVerdict::AfterSuspicion),
            ("b2", PointVerdict::Suspicious),
            ("b1", PointVerdict::Clean)
        ]
    );
    assert_eq!(p.cutoff.as_ref().map(|c| c.at), Some(200));
    assert_eq!(name_of(&bs, p.recommended), Some("b1"));
}

#[test]
fn dismissed_suspicion_is_clean_and_does_not_cut() {
    let mut b2 = store_backup("b2", 200);
    b2.status.suspicion = Some(suspicion(true));
    let bs = vec![store_backup("b1", 100), b2];
    let p = recovery_points(&bs, vm_id(), None);
    assert_eq!(
        verdicts(&p),
        vec![("b2", PointVerdict::Dismissed), ("b1", PointVerdict::Clean)]
    );
    assert_eq!(p.cutoff, None);
    assert_eq!(name_of(&bs, p.recommended), Some("b2"));
    assert_eq!(p.points[0].reason, "suspicion dismissed by admin");
}

#[test]
fn before_cuts_alone_and_the_earlier_of_both_wins() {
    let bs = vec![
        store_backup("b1", 100),
        store_backup("b2", 200),
        store_backup("b3", 300),
    ];
    // `before`만: 그 시각과 같거나 뒤는 자른다.
    let p = recovery_points(&bs, vm_id(), Some(200));
    assert_eq!(
        p.cutoff,
        Some(Cutoff {
            at: 200,
            reason: CutoffReason::Before
        })
    );
    assert_eq!(
        verdicts(&p),
        vec![
            ("b3", PointVerdict::AfterSuspicion),
            ("b2", PointVerdict::AfterSuspicion),
            ("b1", PointVerdict::Clean)
        ]
    );
    assert_eq!(p.points[0].reason, "made at or after the given time");
    assert_eq!(name_of(&bs, p.recommended), Some("b1"));

    // 둘 다: 이른 것
    let bs = vec![
        store_backup("b1", 100),
        store_backup("b2", 200),
        suspicious(store_backup("b3", 300)),
    ];
    let p = recovery_points(&bs, vm_id(), Some(150));
    assert_eq!(p.cutoff.as_ref().map(|c| c.at), Some(150));
    assert_eq!(p.cutoff.as_ref().unwrap().reason, CutoffReason::Before);
    assert_eq!(name_of(&bs, p.recommended), Some("b1"));
    let p = recovery_points(&bs, vm_id(), Some(1000));
    assert_eq!(p.cutoff.as_ref().map(|c| c.at), Some(300));
    assert!(matches!(
        p.cutoff.as_ref().unwrap().reason,
        CutoffReason::Suspicion { .. }
    ));
    assert_eq!(name_of(&bs, p.recommended), Some("b2"));
}

#[test]
fn verify_and_boot_failures_are_skipped() {
    let mut b2 = store_backup("b2", 200);
    b2.status.boot_check = boot(BootState::Failed);
    let mut b3 = store_backup("b3", 300);
    b3.status.verify = verify(VerifyState::Failed);
    let bs = vec![store_backup("b1", 100), b2, b3];
    let p = recovery_points(&bs, vm_id(), None);
    assert_eq!(
        verdicts(&p),
        vec![
            ("b3", PointVerdict::VerifyFailed),
            ("b2", PointVerdict::BootFailed),
            ("b1", PointVerdict::Clean)
        ]
    );
    assert_eq!(p.points[0].reason, "verification failed");
    assert_eq!(
        p.points[1].reason,
        "boot check failed: VM stopped after 12s"
    );
    assert_eq!(name_of(&bs, p.recommended), Some("b1"));
}

#[test]
fn broken_incremental_chains() {
    // b1 ← b2 ← b3(풀 증분 체인), 조상의 흠마다
    let chain = || {
        let b1 = pool_backup("b1", 100);
        let mut b2 = pool_backup("b2", 200);
        b2.status.parent = Some(b1.id);
        let mut b3 = pool_backup("b3", 300);
        b3.status.parent = Some(b2.id);
        vec![b1, b2, b3]
    };
    // 온전한 체인
    let bs = chain();
    let p = recovery_points(&bs, vm_id(), None);
    assert!(p.points.iter().all(|p| p.verdict == PointVerdict::Clean));

    // 조상이 없음(목록에 없음): b2·b3 모두 깨짐
    let mut bs = chain();
    let b1 = bs.remove(0);
    let p = recovery_points(&bs, vm_id(), None);
    assert_eq!(
        verdicts(&p),
        vec![
            ("b3", PointVerdict::BrokenChain),
            ("b2", PointVerdict::BrokenChain)
        ]
    );
    assert_eq!(
        p.points[1].reason,
        format!("parent backup {} is missing", b1.id)
    );
    assert_eq!(p.recommended, None);

    // 조상이 ready가 아님(실패한 백업은 목록에 들지 않지만 체인은 깬다)
    let mut bs = chain();
    bs[0].status.phase = BackupPhase::Failed;
    let p = recovery_points(&bs, vm_id(), None);
    assert_eq!(
        verdicts(&p),
        vec![
            ("b3", PointVerdict::BrokenChain),
            ("b2", PointVerdict::BrokenChain)
        ]
    );
    assert_eq!(p.points[1].reason, "parent backup b1 is not ready");

    // 조상이 검증 실패: 그 자신은 verify-failed, 자손은 broken-chain
    let mut bs = chain();
    bs[1].status.verify = verify(VerifyState::Failed);
    let p = recovery_points(&bs, vm_id(), None);
    assert_eq!(
        verdicts(&p),
        vec![
            ("b3", PointVerdict::BrokenChain),
            ("b2", PointVerdict::VerifyFailed),
            ("b1", PointVerdict::Clean)
        ]
    );
    assert_eq!(p.points[0].reason, "parent backup b2 failed verification");
    assert_eq!(name_of(&bs, p.recommended), Some("b1"));
}

#[test]
fn pool_backups_are_cut_by_time_too() {
    let bs = vec![
        pool_backup("p1", 100),
        store_backup("s1", 150),
        pool_backup("p2", 250),
        suspicious(store_backup("s2", 200)),
    ];
    let p = recovery_points(&bs, vm_id(), None);
    assert_eq!(
        verdicts(&p),
        vec![
            ("p2", PointVerdict::AfterSuspicion),
            ("s2", PointVerdict::Suspicious),
            ("s1", PointVerdict::Clean),
            ("p1", PointVerdict::Clean)
        ]
    );
    assert_eq!(p.points[3].target, "bk");
    assert_eq!(
        p.points[3].reason,
        "pool backup, not assessed for suspicion"
    );
}

#[test]
fn other_vms_and_unready_backups_are_ignored() {
    let mut other = suspicious(store_backup("other", 50));
    other.spec.vm = Uuid::now_v7();
    let mut pending = store_backup("pending", 400);
    pending.status.phase = BackupPhase::Pending;
    let mut no_time = store_backup("no-time", 500);
    no_time.status.created_at = None;
    let bs = vec![store_backup("b1", 100), other, pending, no_time];
    let p = recovery_points(&bs, vm_id(), None);
    assert_eq!(verdicts(&p), vec![("b1", PointVerdict::Clean)]);
    assert_eq!(p.cutoff, None);
}

#[test]
fn confidence_levels() {
    let mut booted = store_backup("booted", 300);
    booted.status.boot_check = boot(BootState::Ok);
    booted.status.verify = verify(VerifyState::Ok);
    let mut verified = store_backup("verified", 200);
    verified.status.verify = verify(VerifyState::Ok);
    let bs = vec![booted, verified, store_backup("plain", 100)];
    let p = recovery_points(&bs, vm_id(), None);
    let conf: Vec<Confidence> = p.points.iter().map(|p| p.confidence).collect();
    assert_eq!(
        conf,
        vec![
            Confidence::BootChecked,
            Confidence::Verified,
            Confidence::Unchecked
        ]
    );
    assert_eq!(p.points[0].reason, "no suspicion; boot check passed");
    assert_eq!(p.points[1].reason, "no suspicion; verified");
    // 신뢰도는 고르는 순서를 바꾸지 않는다(새것 우선).
    assert_eq!(name_of(&bs, p.recommended), Some("booted"));
}

#[test]
fn no_candidate_recommends_nothing() {
    let bs = vec![suspicious(store_backup("b1", 100))];
    let p = recovery_points(&bs, vm_id(), None);
    assert_eq!(p.recommended, None);
    assert_eq!(recovery_points(&[], vm_id(), None).points, vec![]);
}

#[test]
fn recovery_points_serialize_without_empty_fields() {
    let p = recovery_points(&[], vm_id(), None);
    assert_eq!(serde_json::to_value(&p).unwrap(), json!({ "points": [] }));
    let bs = vec![store_backup("b1", 100), suspicious(store_backup("b2", 200))];
    let p = recovery_points(&bs, vm_id(), None);
    let v = serde_json::to_value(&p).unwrap();
    assert_eq!(v["cutoff"]["reason"]["kind"], "suspicion");
    assert_eq!(v["cutoff"]["reason"]["name"], "b2");
    assert_eq!(v["points"][0]["verdict"], "suspicious");
    assert_eq!(v["points"][1]["confidence"], "unchecked");
    assert_eq!(serde_json::from_value::<RecoveryPoints>(v).unwrap(), p);
    let before = Cutoff {
        at: 9,
        reason: CutoffReason::Before,
    };
    assert_eq!(
        serde_json::to_value(&before).unwrap(),
        json!({ "at": 9, "reason": { "kind": "before" } })
    );
    for (v, s) in [
        (PointVerdict::AfterSuspicion, "after-suspicion"),
        (PointVerdict::VerifyFailed, "verify-failed"),
        (PointVerdict::BootFailed, "boot-failed"),
        (PointVerdict::BrokenChain, "broken-chain"),
    ] {
        assert_eq!(serde_json::to_value(v).unwrap(), s);
    }
    assert_eq!(
        serde_json::to_value(Confidence::BootChecked).unwrap(),
        "boot-checked"
    );
}

// ---- 이름·검증·직렬화 ----

#[test]
fn names() {
    assert_eq!(check_vm_name("web", |_| false), "web-chk");
    assert_eq!(check_vm_name("web", |n| n == "web-chk"), "web-chk-2");
    assert_eq!(
        check_vm_name("web", |n| n == "web-chk" || n == "web-chk-2"),
        "web-chk-3"
    );
    let long = "a".repeat(63);
    let n = check_vm_name(&long, |_| false);
    assert_eq!(n.len(), 63);
    assert!(n.ends_with("-chk"));
    assert_eq!(validate_name(&n), Ok(()));
    let first = n.clone();
    let n2 = check_vm_name(&long, |x| x == first);
    assert_eq!(n2.len(), 63);
    assert!(n2.ends_with("-chk-2"), "{n2}");
    assert_ne!(
        check_vm_name(&"b".repeat(63), |_| false),
        first,
        "줄인 이름끼리 겹치지 않는다"
    );

    let id = Uuid::parse_str("0190a0b0-0000-7000-8000-00000000abcd").unwrap();
    assert_eq!(bubble_name(id, 1), "rc-0000abcd-1");
    assert_eq!(bubble_name(id, 2), "rc-0000abcd-2");
    assert_eq!(validate_name(&bubble_name(id, 12)), Ok(()));
}

fn spec(backups: Vec<Uuid>) -> RecoveryCheckSpec {
    RecoveryCheckSpec {
        backups,
        pool: "local".into(),
        node: None,
        networks: BTreeMap::new(),
        wait: CheckWait::Running,
        timeout_secs: DEFAULT_TIMEOUT_SECS,
        settle_secs: DEFAULT_SETTLE_SECS,
        keep: false,
        allow_routed_networks: false,
    }
}

#[test]
fn validate_spec() {
    let one = || spec(vec![Uuid::now_v7()]);
    assert_eq!(one().validate(), Ok(()));
    assert_eq!(spec(vec![]).validate(), Err(RecoveryCheckError::Candidates));
    let six: Vec<Uuid> = (0..6).map(|_| Uuid::now_v7()).collect();
    assert_eq!(spec(six).validate(), Err(RecoveryCheckError::Candidates));
    let five: Vec<Uuid> = (0..5).map(|_| Uuid::now_v7()).collect();
    assert_eq!(spec(five).validate(), Ok(()));
    let id = Uuid::now_v7();
    assert_eq!(
        spec(vec![id, id]).validate(),
        Err(RecoveryCheckError::Duplicate(id))
    );
    let mut s = one();
    s.pool = "Bad Pool".into();
    assert!(matches!(s.validate(), Err(RecoveryCheckError::Name(_))));
    let mut s = one();
    s.node = Some("-n".into());
    assert!(matches!(s.validate(), Err(RecoveryCheckError::Name(_))));
    let mut s = one();
    s.networks.insert("lan".into(), "BAD".into());
    assert!(matches!(s.validate(), Err(RecoveryCheckError::Name(_))));
    for (t, ok) in [(59, false), (60, true), (3600, true), (3601, false)] {
        let mut s = one();
        s.timeout_secs = t;
        s.settle_secs = 0;
        assert_eq!(s.validate().is_ok(), ok, "{t}");
        if !ok {
            assert_eq!(s.validate(), Err(RecoveryCheckError::Timeout));
        }
    }
    for (settle, ok) in [(0, true), (600, true), (601, false)] {
        let mut s = one();
        s.timeout_secs = 3600;
        s.settle_secs = settle;
        assert_eq!(s.validate().is_ok(), ok, "{settle}");
    }
    let mut s = one();
    s.timeout_secs = 60;
    s.settle_secs = 60;
    assert_eq!(s.validate(), Err(RecoveryCheckError::Settle));
}

#[test]
fn spec_and_status_round_trip_without_empty_fields() {
    let id = Uuid::parse_str("0190a0b0-0000-7000-8000-000000000001").unwrap();
    let parsed: RecoveryCheckSpec =
        serde_json::from_value(json!({ "backups": [id], "pool": "local" })).unwrap();
    assert_eq!(parsed, spec(vec![id]));
    assert_eq!(
        serde_json::to_value(&parsed).unwrap(),
        json!({ "backups": [id], "pool": "local", "wait": "running",
                "timeout_secs": 900, "settle_secs": 60 })
    );
    assert!(
        serde_json::from_value::<RecoveryCheckSpec>(
            json!({ "backups": [id], "pool": "local", "nope": 1 })
        )
        .is_err()
    );
    let mut full = spec(vec![id]);
    full.node = Some("n1".into());
    full.networks.insert("lan".into(), "iso".into());
    full.wait = CheckWait::Ip;
    full.keep = true;
    full.allow_routed_networks = true;
    let v = serde_json::to_value(&full).unwrap();
    assert_eq!(v["wait"], "ip");
    assert_eq!(
        serde_json::from_value::<RecoveryCheckSpec>(v).unwrap(),
        full
    );

    let empty = RecoveryCheckStatus::default();
    assert_eq!(
        serde_json::to_value(&empty).unwrap(),
        json!({ "state": "pending" })
    );
    assert_eq!(
        serde_json::from_value::<RecoveryCheckStatus>(json!({})).unwrap(),
        empty
    );
    let attempt = CheckAttempt {
        backup: id,
        backup_name: "b1".into(),
        phase: AttemptPhase::Networks,
        result: None,
        vm: None,
        vm_id: None,
        networks: Vec::new(),
        task: None,
        started_at: 5,
        booted_at: None,
        finished_at: None,
        guest: None,
        detail: String::new(),
        boot_recorded: false,
        decided_at: None,
        level: None,
    };
    assert_eq!(
        serde_json::to_value(&attempt).unwrap(),
        json!({ "backup": id, "backup_name": "b1", "phase": "networks", "started_at": 5 })
    );
    let mut st = empty.clone();
    st.state = CheckState::Kept;
    st.attempts.push(CheckAttempt {
        phase: AttemptPhase::Passed,
        result: Some(BootState::Ok),
        guest: Some(GuestSeen {
            os: Some("Rocky Linux 10".into()),
            hostname: None,
            ips: vec!["10.0.0.5".parse().unwrap()],
            health: None,
        }),
        boot_recorded: true,
        ..attempt
    });
    st.bubbles.insert("lan".into(), "rc-00000001-1".into());
    st.passed = Some(id);
    st.cleanup_requested = true;
    let v = serde_json::to_value(&st).unwrap();
    assert_eq!(
        v["attempts"][0]["guest"],
        json!({ "os": "Rocky Linux 10", "ips": ["10.0.0.5"] })
    );
    assert_eq!(v["attempts"][0]["result"], "ok");
    assert_eq!(
        serde_json::from_value::<RecoveryCheckStatus>(v).unwrap(),
        st
    );

    for (s, name) in [
        (CheckState::Pending, "pending"),
        (CheckState::Running, "running"),
        (CheckState::Passed, "passed"),
        (CheckState::Failed, "failed"),
        (CheckState::Kept, "kept"),
        (CheckState::Promoted, "promoted"),
        (CheckState::Cancelled, "cancelled"),
    ] {
        assert_eq!(serde_json::to_value(s).unwrap(), name);
    }
    assert!(CheckState::Pending.is_active() && CheckState::Running.is_active());
    assert!(!CheckState::Kept.is_active() && !CheckState::Kept.is_finished());
    assert!(CheckState::Promoted.is_finished() && CheckState::Cancelled.is_finished());
}

#[test]
fn boot_check_in_backup_status() {
    let st = BackupStatus::default();
    assert!(
        serde_json::to_value(&st)
            .unwrap()
            .get("boot_check")
            .is_none()
    );
    let check = Uuid::now_v7();
    let st = BackupStatus {
        boot_check: Some(BootCheck {
            at: 7,
            state: BootState::Ok,
            wait: CheckWait::Agent,
            detail: "guest agent answered".into(),
            check,
            os: None,
        }),
        ..Default::default()
    };
    let v = serde_json::to_value(&st).unwrap();
    assert_eq!(
        v["boot_check"],
        json!({ "at": 7, "state": "ok", "wait": "agent", "detail": "guest agent answered", "check": check })
    );
    assert_eq!(serde_json::from_value::<BackupStatus>(v).unwrap(), st);
}

#[test]
fn kind_and_defaults() {
    assert_eq!(RecoveryCheckSpec::KIND, Kind::RecoveryCheck);
    assert_eq!(Kind::RecoveryCheck.as_str(), "recovery-check");
    assert_eq!(Kind::parse("recovery-check"), Some(Kind::RecoveryCheck));
    assert!(Kind::ALL.contains(&Kind::RecoveryCheck));
    assert!(!Kind::RecoveryCheck.history_tracked());
    let mut vm = vm_spec(&["lan"]);
    assert_eq!(CheckWait::default_for(&vm), CheckWait::Running);
    vm.guest_agent = Some(Default::default());
    assert_eq!(CheckWait::default_for(&vm), CheckWait::Agent);
    assert!(CheckWait::Ip.needs_agent() && !CheckWait::Running.needs_agent());
}

// ---- plan ----

const T0: u64 = 1_000;

fn check_with(backups: usize, keep: bool) -> (RecoveryCheck, Vec<Uuid>) {
    let ids: Vec<Uuid> = (0..backups).map(|_| Uuid::now_v7()).collect();
    let mut s = spec(ids.clone());
    s.keep = keep;
    s.wait = CheckWait::Agent;
    s.settle_secs = 60;
    s.timeout_secs = 900;
    let mut c = Resource::new("web-20261215-030000", s);
    c.id = Uuid::parse_str("0190a0b0-0000-7000-8000-0000000000c1").unwrap();
    (c, ids)
}

/// 후보 백업 모두가 보이는 관찰. 백업 VM은 `lan`과 `mgmt`에 NIC가 있다.
fn obs(ids: &[Uuid], now: u64) -> CheckObservation {
    let mut o = CheckObservation {
        now,
        ..Default::default()
    };
    for (i, id) in ids.iter().enumerate() {
        o.backups.insert(
            *id,
            BackupSeen {
                name: format!("web-b{}", i + 1),
                vm_name: "web".into(),
                ready: true,
                networks: vec!["lan".into(), "mgmt".into()],
            },
        );
    }
    o.taken_names.insert("web".into());
    o
}

fn vm_seen(running: bool, since: Option<u64>, guest: Option<GuestSeen>) -> VmSeen {
    VmSeen {
        id: Uuid::parse_str("0190a0b0-0000-7000-8000-0000000000a1").unwrap(),
        running,
        running_since: since,
        guest,
    }
}

/// `Update`면 상태를 쓴 시험, 아니면 그 할 일
fn apply(c: &RecoveryCheck, a: CheckAction) -> RecoveryCheck {
    match a {
        CheckAction::Update(s) => {
            let mut next = c.clone();
            next.status = *s;
            next
        }
        other => panic!("expected an update, got {other:?}"),
    }
}

fn step(c: &RecoveryCheck, o: &CheckObservation) -> RecoveryCheck {
    apply(c, plan(c, o))
}

/// 할 일을 하고 결과를 적은 시험
fn did(
    c: &RecoveryCheck,
    o: &CheckObservation,
    want: CheckAction,
    r: CheckResult,
) -> RecoveryCheck {
    let a = plan(c, o);
    assert_eq!(a, want);
    let mut next = c.clone();
    next.status.record(&a, r);
    next
}

fn last(c: &RecoveryCheck) -> &CheckAttempt {
    c.status.attempts.last().unwrap()
}

fn agent_guest() -> GuestSeen {
    GuestSeen {
        os: Some("Rocky Linux 10".into()),
        hostname: Some("web".into()),
        ips: vec!["10.0.0.5".parse().unwrap()],
        health: None,
    }
}

/// 첫 후보를 켜서 `waiting`까지 데려간다. 거품 둘(`lan`·`mgmt`)을 만든다.
fn to_waiting(c: &RecoveryCheck, ids: &[Uuid]) -> (RecoveryCheck, CheckObservation) {
    let mut o = obs(ids, T0);
    let c = step(c, &o);
    assert_eq!(c.status.state, CheckState::Running);
    assert_eq!(c.status.started_at, Some(T0));
    assert_eq!(last(&c).phase, AttemptPhase::Networks);
    assert_eq!(last(&c).backup_name, "web-b1");
    // 거품 이름을 먼저 적고 만든다.
    let c = step(&c, &o);
    assert_eq!(
        c.status.bubbles.get("lan").map(String::as_str),
        Some("rc-000000c1-1")
    );
    let c = step(&c, &o);
    assert_eq!(
        c.status.bubbles.get("mgmt").map(String::as_str),
        Some("rc-000000c1-2")
    );
    let c = did(
        &c,
        &o,
        CheckAction::CreateBubble {
            name: "rc-000000c1-1".into(),
            like: "lan".into(),
        },
        CheckResult::Done,
    );
    o.networks.insert("rc-000000c1-1".into());
    let c = did(
        &c,
        &o,
        CheckAction::CreateBubble {
            name: "rc-000000c1-2".into(),
            like: "mgmt".into(),
        },
        CheckResult::Done,
    );
    o.networks.insert("rc-000000c1-2".into());
    // 이름을 정하고 복원
    let c = step(&c, &o);
    assert_eq!(last(&c).phase, AttemptPhase::Restoring);
    assert_eq!(last(&c).vm.as_deref(), Some("web-chk"));
    assert_eq!(last(&c).networks, vec!["rc-000000c1-1", "rc-000000c1-2"]);
    let restore_task = Uuid::now_v7();
    let vm = vm_seen(false, None, None);
    let c = did(
        &c,
        &o,
        CheckAction::Restore {
            backup: ids[0],
            vm_name: "web-chk".into(),
            networks: BTreeMap::from([
                ("lan".into(), "rc-000000c1-1".into()),
                ("mgmt".into(), "rc-000000c1-2".into()),
            ]),
        },
        CheckResult::Restored {
            task: restore_task,
            vm: vm.id,
        },
    );
    assert_eq!(last(&c).task, Some(restore_task));
    assert_eq!(last(&c).vm_id, Some(vm.id));
    o.tasks.insert(restore_task, TaskOutcome::Running);
    assert_eq!(plan(&c, &o), CheckAction::Wait);
    o.tasks.insert(restore_task, TaskOutcome::Succeeded);
    o.vm = Some(vm);
    let c = step(&c, &o);
    assert_eq!(last(&c).phase, AttemptPhase::Starting);
    assert_eq!(last(&c).task, None);
    let start_task = Uuid::now_v7();
    let c = did(
        &c,
        &o,
        CheckAction::Start {
            vm: "web-chk".into(),
        },
        CheckResult::Task(start_task),
    );
    o.tasks.insert(start_task, TaskOutcome::Running);
    assert_eq!(plan(&c, &o), CheckAction::Wait);
    o.tasks.insert(start_task, TaskOutcome::Succeeded);
    o.vm = Some(vm_seen(true, Some(T0), None));
    let c = step(&c, &o);
    assert_eq!(last(&c).phase, AttemptPhase::Waiting);
    assert_eq!(last(&c).booted_at, Some(T0));
    (c, o)
}

/// 시험 VM을 끄고 지워 `cleaned`까지
fn clean_up(c: &RecoveryCheck, o: &mut CheckObservation) -> RecoveryCheck {
    assert_eq!(last(c).phase, AttemptPhase::Cleaning);
    let stop = Uuid::now_v7();
    let c = did(
        c,
        o,
        CheckAction::Stop {
            vm: last(c).vm.clone().unwrap(),
        },
        CheckResult::Task(stop),
    );
    o.tasks.insert(stop, TaskOutcome::Running);
    assert_eq!(plan(&c, o), CheckAction::Wait);
    o.tasks.insert(stop, TaskOutcome::Succeeded);
    let id = o.vm.as_ref().unwrap().id;
    o.vm.as_mut().unwrap().running = false;
    let del = Uuid::now_v7();
    let c = did(
        &c,
        o,
        CheckAction::DeleteVm { vm_id: id },
        CheckResult::Task(del),
    );
    o.tasks.insert(del, TaskOutcome::Running);
    o.vm = None;
    assert_eq!(plan(&c, o), CheckAction::Wait, "디스크 지우기를 기다린다");
    o.tasks.insert(del, TaskOutcome::Succeeded);
    let c = step(&c, o);
    assert_eq!(last(&c).phase, AttemptPhase::Cleaned);
    assert_eq!(last(&c).finished_at, Some(o.now));
    c
}

#[test]
fn passing_attempt_records_cleans_up_and_deletes_bubbles() {
    let (c, ids) = check_with(1, false);
    let (c, mut o) = to_waiting(&c, &ids);
    // settle 전: 에이전트가 답해도 기다린다.
    o.now = T0 + 30;
    o.vm = Some(vm_seen(true, Some(T0), Some(agent_guest())));
    assert_eq!(plan(&c, &o), CheckAction::Wait);
    // settle 뒤: 통과
    o.now = T0 + 60;
    let c = step(&c, &o);
    assert_eq!(last(&c).phase, AttemptPhase::Passed);
    assert_eq!(last(&c).result, Some(BootState::Ok));
    assert_eq!(last(&c).detail, "guest agent answered (Rocky Linux 10)");
    assert_eq!(last(&c).guest, Some(agent_guest()));
    assert_eq!(c.status.passed, Some(ids[0]));
    // 결과 쓰기
    let c = did(
        &c,
        &o,
        CheckAction::RecordBoot {
            backup: ids[0],
            boot: BootCheck {
                at: T0 + 60,
                state: BootState::Ok,
                wait: CheckWait::Agent,
                detail: "guest agent answered (Rocky Linux 10)".into(),
                check: c.id,
                os: Some("Rocky Linux 10".into()),
            },
        },
        CheckResult::Done,
    );
    assert!(last(&c).boot_recorded);
    let c = step(&c, &o);
    let c = clean_up(&c, &mut o);
    // 거품을 지우고 끝
    let c = did(
        &c,
        &o,
        CheckAction::DeleteBubble {
            name: "rc-000000c1-1".into(),
        },
        CheckResult::Done,
    );
    o.networks.remove("rc-000000c1-1");
    let c = did(
        &c,
        &o,
        CheckAction::DeleteBubble {
            name: "rc-000000c1-2".into(),
        },
        CheckResult::Done,
    );
    o.networks.remove("rc-000000c1-2");
    let c = step(&c, &o);
    assert_eq!(c.status.state, CheckState::Passed);
    assert_eq!(c.status.finished_at, Some(o.now));
    assert_eq!(plan(&c, &o), CheckAction::Wait);
}

#[test]
fn existing_bubbles_are_not_created_again() {
    let (c, ids) = check_with(1, false);
    let mut o = obs(&ids, T0);
    // 백업 VM의 `mgmt`는 사람이 고른 격리 네트워크로 간다: 거품은 `lan` 하나.
    let mut c = c;
    c.spec.networks.insert("mgmt".into(), "iso".into());
    let c = step(&c, &o);
    let c = step(&c, &o);
    assert_eq!(c.status.bubbles.len(), 1);
    o.networks.insert("rc-000000c1-1".into());
    let c = step(&c, &o);
    assert_eq!(last(&c).phase, AttemptPhase::Restoring);
    assert_eq!(
        plan(&c, &o),
        CheckAction::Restore {
            backup: ids[0],
            vm_name: "web-chk".into(),
            networks: BTreeMap::from([
                ("lan".into(), "rc-000000c1-1".into()),
                ("mgmt".into(), "iso".into()),
            ]),
        }
    );
}

#[test]
fn bubbles_are_shared_between_attempts() {
    let (c, ids) = check_with(2, false);
    let (c, mut o) = to_waiting(&c, &ids);
    o.now = T0 + 20;
    o.vm = Some(vm_seen(false, None, None));
    let c = step(&c, &o);
    assert_eq!(last(&c).phase, AttemptPhase::Failed);
    let c = did(&c, &o, plan(&c, &o), CheckResult::Done);
    let c = step(&c, &o);
    assert_eq!(last(&c).phase, AttemptPhase::Cleaning);
    let del = Uuid::now_v7();
    let vm_id = o.vm.as_ref().unwrap().id;
    let c = did(
        &c,
        &o,
        CheckAction::DeleteVm { vm_id },
        CheckResult::Task(del),
    );
    o.vm = None;
    o.tasks.insert(del, TaskOutcome::Succeeded);
    let c = step(&c, &o);
    assert_eq!(last(&c).phase, AttemptPhase::Cleaned);
    // 다음 후보: 거품은 그대로 쓰고 지우지 않는다.
    let c = step(&c, &o);
    assert_eq!(c.status.attempts.len(), 2);
    assert_eq!(last(&c).backup, ids[1]);
    assert_eq!(last(&c).backup_name, "web-b2");
    let c = step(&c, &o);
    assert_eq!(last(&c).phase, AttemptPhase::Restoring);
    assert_eq!(c.status.bubbles.len(), 2);
    assert_eq!(last(&c).networks, vec!["rc-000000c1-1", "rc-000000c1-2"]);
}

#[test]
fn failed_restore_moves_to_the_next_candidate() {
    let (c, ids) = check_with(2, false);
    let mut o = obs(&ids, T0);
    o.networks.insert("rc-000000c1-1".into());
    o.networks.insert("rc-000000c1-2".into());
    let mut c = c;
    for _ in 0..4 {
        c = step(&c, &o);
    }
    assert_eq!(last(&c).phase, AttemptPhase::Restoring);
    let task = Uuid::now_v7();
    let vm = vm_seen(false, None, None);
    let a = plan(&c, &o);
    c.status
        .record(&a, CheckResult::Restored { task, vm: vm.id });
    o.tasks
        .insert(task, TaskOutcome::Failed("no space left".into()));
    let c = step(&c, &o);
    assert_eq!(last(&c).phase, AttemptPhase::Failed);
    assert_eq!(last(&c).detail, "restore failed: no space left");
    assert_eq!(last(&c).result, Some(BootState::Failed));
    // 켜지 않았으니 부팅 결과는 쓰지 않고 바로 치운다.
    let c = step(&c, &o);
    assert_eq!(last(&c).phase, AttemptPhase::Cleaning);
    let c = step(&c, &o);
    assert_eq!(last(&c).phase, AttemptPhase::Cleaned);
    let c = step(&c, &o);
    assert_eq!(c.status.attempts.len(), 2);
    assert_eq!(last(&c).backup, ids[1]);
    assert_eq!(last(&c).phase, AttemptPhase::Networks);
    assert_eq!(c.status.state, CheckState::Running);
}

#[test]
fn restore_error_from_the_executor_fails_the_attempt() {
    let (c, ids) = check_with(1, false);
    let mut o = obs(&ids, T0);
    o.networks.insert("rc-000000c1-1".into());
    o.networks.insert("rc-000000c1-2".into());
    let mut c = c;
    for _ in 0..4 {
        c = step(&c, &o);
    }
    let a = plan(&c, &o);
    c.status
        .record(&a, CheckResult::Failed("pool local is full".into()));
    assert_eq!(last(&c).phase, AttemptPhase::Failed);
    assert_eq!(last(&c).detail, "restore failed: pool local is full");
    // 바깥 오류도 같은 길: 거품 만들기 실패
    let (c, ids) = check_with(1, false);
    let o = obs(&ids, T0);
    let mut c = c;
    for _ in 0..3 {
        c = step(&c, &o);
    }
    let a = plan(&c, &o);
    assert!(matches!(a, CheckAction::CreateBubble { .. }));
    c.status
        .record(&a, CheckResult::Failed("SDN is not ready".into()));
    assert_eq!(last(&c).phase, AttemptPhase::Failed);
    assert_eq!(
        last(&c).detail,
        "cannot create isolated network rc-000000c1-1: SDN is not ready"
    );
}

#[test]
fn stopping_before_settle_fails_and_records_boot() {
    let (c, ids) = check_with(1, false);
    let (c, mut o) = to_waiting(&c, &ids);
    o.now = T0 + 12;
    o.vm = Some(vm_seen(false, None, None));
    let c = step(&c, &o);
    assert_eq!(last(&c).phase, AttemptPhase::Failed);
    assert_eq!(last(&c).detail, "VM stopped after 12s");
    assert_eq!(c.status.passed, None);
    match plan(&c, &o) {
        CheckAction::RecordBoot { backup, boot } => {
            assert_eq!(backup, ids[0]);
            assert_eq!(boot.state, BootState::Failed);
            assert_eq!(boot.detail, "VM stopped after 12s");
            assert_eq!(boot.check, c.id);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn restart_during_settle_waits_for_a_full_settle() {
    let (mut c, ids) = check_with(1, false);
    c.spec.wait = CheckWait::Running;
    let (c, mut o) = to_waiting(&c, &ids);
    // 다시 켜졌다(running_since가 뒤로) — settle을 새로 센다.
    o.now = T0 + 70;
    o.vm = Some(vm_seen(true, Some(T0 + 40), None));
    assert_eq!(plan(&c, &o), CheckAction::Wait);
    o.now = T0 + 100;
    let c = step(&c, &o);
    assert_eq!(last(&c).phase, AttemptPhase::Passed);
    assert_eq!(last(&c).detail, "VM kept running for 1m");
}

#[test]
fn ip_wait_needs_a_global_address() {
    let (mut c, ids) = check_with(1, false);
    c.spec.wait = CheckWait::Ip;
    let (c, mut o) = to_waiting(&c, &ids);
    o.now = T0 + 120;
    let link_local = GuestSeen {
        ips: vec!["fe80::1".parse().unwrap(), "127.0.0.1".parse().unwrap()],
        ..Default::default()
    };
    o.vm = Some(vm_seen(true, Some(T0), Some(link_local)));
    assert_eq!(plan(&c, &o), CheckAction::Wait);
    o.vm = Some(vm_seen(true, Some(T0), Some(agent_guest())));
    let c = step(&c, &o);
    assert_eq!(last(&c).phase, AttemptPhase::Passed);
    assert_eq!(last(&c).detail, "guest reported address 10.0.0.5");
}

/// 앱 검사(계획 202): 통과할 때까지 기다리고, 검사가 없는 게스트는 에이전트까지만 확인했다고 적는다.
#[test]
fn app_wait_needs_passing_health_checks() {
    let (mut c, ids) = check_with(1, false);
    c.spec.wait = CheckWait::App;
    let (c, mut o) = to_waiting(&c, &ids);
    let mut see = |health: Option<(bool, &[&str])>, now: u64| {
        let mut guest = agent_guest();
        guest.health = health.map(|(checked, failed)| GuestHealth {
            checked,
            failed: failed.iter().map(|f| f.to_string()).collect(),
        });
        o.now = now;
        o.vm = Some(vm_seen(true, Some(T0 + 60), Some(guest)));
        o.clone()
    };
    let up = T0 + 60 + c.spec.settle_secs;
    assert_eq!(plan(&c, &see(None, up)), CheckAction::Wait);
    let failing: Option<(bool, &[&str])> = Some((true, &["db", "web"]));
    assert_eq!(plan(&c, &see(failing, up)), CheckAction::Wait);

    let passed = step(&c, &see(Some((true, &[])), up + 5));
    let a = last(&passed);
    assert_eq!(
        (a.level, a.decided_at),
        (Some(CheckWait::App), Some(up + 5))
    );
    assert!(
        a.detail.ends_with("app health checks passed"),
        "{}",
        a.detail
    );

    let bare = step(&c, &see(Some((false, &[])), up + 5));
    let a = last(&bare);
    assert_eq!(
        (a.result, a.level),
        (Some(BootState::Ok), Some(CheckWait::Agent))
    );
    assert!(
        a.detail.ends_with("no app health checks to run"),
        "{}",
        a.detail
    );
    let CheckAction::RecordBoot { boot, .. } = plan(&bare, &see(None, up + 5)) else {
        panic!("no boot result");
    };
    assert_eq!(boot.wait, CheckWait::Agent);

    let late = up + c.spec.timeout_secs;
    let failed = step(&c, &see(failing, late));
    let a = last(&failed);
    assert_eq!((a.result, a.level), (Some(BootState::Failed), None));
    assert_eq!(a.decided_at, Some(late));
    assert!(a.detail.ends_with("db, web"), "{}", a.detail);
}

#[test]
fn timeout_fails_with_the_wait_in_the_reason() {
    for (wait, reason) in [
        (CheckWait::Agent, "guest agent did not answer within 15m"),
        (CheckWait::Ip, "guest reported no global address within 15m"),
    ] {
        let (mut c, ids) = check_with(1, false);
        c.spec.wait = wait;
        let (c, mut o) = to_waiting(&c, &ids);
        o.now = T0 + 899;
        assert_eq!(plan(&c, &o), CheckAction::Wait);
        o.now = T0 + 900;
        let c = step(&c, &o);
        assert_eq!(last(&c).phase, AttemptPhase::Failed);
        assert_eq!(last(&c).detail, reason);
    }
}

#[test]
fn keep_leaves_the_vm_running_and_cleanup_finishes_passed() {
    let (c, ids) = check_with(1, true);
    let (c, mut o) = to_waiting(&c, &ids);
    o.now = T0 + 60;
    o.vm = Some(vm_seen(true, Some(T0), Some(agent_guest())));
    let c = step(&c, &o);
    let c = did(&c, &o, plan(&c, &o), CheckResult::Done);
    let c = step(&c, &o);
    assert_eq!(c.status.state, CheckState::Kept);
    assert_eq!(last(&c).phase, AttemptPhase::Passed);
    assert_eq!(c.status.finished_at, None);
    // 켜 둔 동안 아무것도 하지 않는다(VM·거품을 남긴다).
    assert_eq!(plan(&c, &o), CheckAction::Wait);
    // 뒷정리
    let mut c = c;
    c.status.cleanup_requested = true;
    let c = step(&c, &o);
    assert_eq!(c.status.state, CheckState::Running);
    let c = clean_up(&c, &mut o);
    let c = did(
        &c,
        &o,
        CheckAction::DeleteBubble {
            name: "rc-000000c1-1".into(),
        },
        CheckResult::Done,
    );
    o.networks.clear();
    let c = step(&c, &o);
    assert_eq!(c.status.state, CheckState::Passed);
    assert_eq!(c.status.passed, Some(ids[0]));
}

/// `keep`으로 통과해 `kept`가 된 시험과 관찰(VM이 돈다, 거품 둘)
fn kept() -> (RecoveryCheck, CheckObservation) {
    let (c, ids) = check_with(1, true);
    let (c, mut o) = to_waiting(&c, &ids);
    o.now = T0 + 60;
    o.vm = Some(vm_seen(true, Some(T0), Some(agent_guest())));
    let c = step(&c, &o);
    let c = did(&c, &o, plan(&c, &o), CheckResult::Done);
    let c = step(&c, &o);
    assert_eq!(c.status.state, CheckState::Kept);
    (c, o)
}

#[test]
fn promote_stops_remaps_and_deletes_bubbles() {
    let (mut c, mut o) = kept();
    // 사람이 `lan`을 고른 격리 네트워크 `iso`에 맡겼다고 친다(넘길 때 원본으로 돌린다).
    c.spec.networks.insert("db".into(), "iso".into());
    c.status.promote = Some(PromoteRequest {
        networks: BTreeMap::from([("mgmt".into(), "mgmt2".into())]),
        remapped: false,
    });
    let stop = Uuid::now_v7();
    let c = did(
        &c,
        &o,
        CheckAction::Stop {
            vm: "web-chk".into(),
        },
        CheckResult::Task(stop),
    );
    o.tasks.insert(stop, TaskOutcome::Running);
    assert_eq!(plan(&c, &o), CheckAction::Wait);
    o.tasks.insert(stop, TaskOutcome::Succeeded);
    o.vm.as_mut().unwrap().running = false;
    let id = o.vm.as_ref().unwrap().id;
    let c = did(
        &c,
        &o,
        CheckAction::Promote {
            vm_id: id,
            networks: BTreeMap::from([
                ("iso".into(), "db".into()),
                ("rc-000000c1-1".into(), "lan".into()),
                ("rc-000000c1-2".into(), "mgmt2".into()),
            ]),
        },
        CheckResult::Done,
    );
    assert!(c.status.promote.as_ref().unwrap().remapped);
    // 라벨을 뗐으니 시험의 VM으로 보이지 않는다.
    o.vm = None;
    let c = did(
        &c,
        &o,
        CheckAction::DeleteBubble {
            name: "rc-000000c1-1".into(),
        },
        CheckResult::Done,
    );
    o.networks.remove("rc-000000c1-1");
    let c = did(
        &c,
        &o,
        CheckAction::DeleteBubble {
            name: "rc-000000c1-2".into(),
        },
        CheckResult::Done,
    );
    o.networks.clear();
    let c = step(&c, &o);
    assert_eq!(c.status.state, CheckState::Promoted);
    assert_eq!(c.status.finished_at, Some(o.now));
    assert!(c.status.state.is_finished());
}

#[test]
fn promote_failure_or_a_gone_vm_withdraws_the_request() {
    let (mut c, mut o) = kept();
    c.status.promote = Some(PromoteRequest::default());
    o.vm.as_mut().unwrap().running = false;
    let a = plan(&c, &o);
    assert!(matches!(a, CheckAction::Promote { .. }), "{a:?}");
    let mut failed = c.clone();
    failed
        .status
        .record(&a, CheckResult::Failed("ip_in_use".into()));
    assert_eq!(failed.status.state, CheckState::Kept);
    assert_eq!(failed.status.promote, None);
    assert_eq!(
        failed.status.error.as_deref(),
        Some("cannot promote: ip_in_use")
    );
    assert_eq!(last(&failed).phase, AttemptPhase::Passed);
    assert_eq!(plan(&failed, &o), CheckAction::Wait);
    o.vm = None;
    let gone = step(&c, &o);
    assert_eq!(gone.status.state, CheckState::Kept);
    assert_eq!(gone.status.promote, None);
    assert!(gone.status.error.is_some());
}

#[test]
fn last_candidate_failing_fails_the_check() {
    let (c, ids) = check_with(1, false);
    let (c, mut o) = to_waiting(&c, &ids);
    o.now = T0 + 900;
    o.vm = Some(vm_seen(true, Some(T0), None));
    let c = step(&c, &o);
    let c = did(&c, &o, plan(&c, &o), CheckResult::Done);
    let c = step(&c, &o);
    let c = clean_up(&c, &mut o);
    o.networks.clear();
    let c = step(&c, &o);
    assert_eq!(c.status.state, CheckState::Failed);
    assert_eq!(c.status.passed, None);
    assert_eq!(c.status.finished_at, Some(T0 + 900));
}

#[test]
fn missing_or_unready_candidates_fail_without_booting() {
    let (c, ids) = check_with(2, false);
    let mut o = obs(&ids, T0);
    o.backups.remove(&ids[0]);
    o.backups.get_mut(&ids[1]).unwrap().ready = false;
    let c = step(&c, &o);
    assert_eq!(last(&c).phase, AttemptPhase::Failed);
    assert_eq!(last(&c).detail, "backup is gone");
    assert_eq!(last(&c).backup_name, ids[0].to_string());
    let c = step(&c, &o);
    let c = step(&c, &o);
    let c = step(&c, &o);
    assert_eq!(last(&c).backup, ids[1]);
    assert_eq!(last(&c).detail, "backup is not ready");
    let c = step(&c, &o);
    let c = step(&c, &o);
    let c = step(&c, &o);
    assert_eq!(c.status.state, CheckState::Failed);
}

#[test]
fn cancel_cleans_the_current_attempt_and_ends_cancelled() {
    let (c, ids) = check_with(3, false);
    let (mut c, mut o) = to_waiting(&c, &ids);
    c.status.cancel_requested = true;
    let c = step(&c, &o);
    assert_eq!(last(&c).phase, AttemptPhase::Cleaning);
    assert_eq!(last(&c).detail, "cancelled");
    assert_eq!(last(&c).result, None);
    let c = clean_up(&c, &mut o);
    o.networks.clear();
    let c = step(&c, &o);
    assert_eq!(c.status.state, CheckState::Cancelled);
    assert_eq!(c.status.attempts.len(), 1, "다음 후보로 가지 않는다");

    // 시작 전 취소
    let (mut c, ids) = check_with(1, false);
    c.status.cancel_requested = true;
    let c = step(&c, &obs(&ids, T0));
    assert_eq!(c.status.state, CheckState::Cancelled);
    assert!(c.status.attempts.is_empty());

    // 복원 Task가 도는 중의 취소는 Task를 기다린다.
    let (c, ids) = check_with(1, false);
    let mut o = obs(&ids, T0);
    o.networks.insert("rc-000000c1-1".into());
    o.networks.insert("rc-000000c1-2".into());
    let mut c = c;
    for _ in 0..4 {
        c = step(&c, &o);
    }
    let task = Uuid::now_v7();
    let a = plan(&c, &o);
    c.status.record(
        &a,
        CheckResult::Restored {
            task,
            vm: Uuid::now_v7(),
        },
    );
    o.tasks.insert(task, TaskOutcome::Running);
    c.status.cancel_requested = true;
    let c = step(&c, &o);
    assert_eq!(last(&c).phase, AttemptPhase::Cleaning);
    assert_eq!(plan(&c, &o), CheckAction::Wait);
}

#[test]
fn same_observation_gives_the_same_action_after_a_leader_change() {
    let (c, ids) = check_with(1, false);
    let (c, o) = to_waiting(&c, &ids);
    // 새 리더가 같은 기록·관찰을 보면 같은 답이다.
    assert_eq!(plan(&c, &o), plan(&c.clone(), &o.clone()));
    // 켜기 Task를 적기 전에 리더가 바뀌어 VM이 이미 돌면 다시 켜지 않고 기다림으로 간다.
    let (c2, ids2) = check_with(1, false);
    let mut o2 = obs(&ids2, T0);
    o2.networks.insert("rc-000000c1-1".into());
    o2.networks.insert("rc-000000c1-2".into());
    let mut c2 = c2;
    for _ in 0..4 {
        c2 = step(&c2, &o2);
    }
    let task = Uuid::now_v7();
    let a = plan(&c2, &o2);
    c2.status.record(
        &a,
        CheckResult::Restored {
            task,
            vm: Uuid::now_v7(),
        },
    );
    o2.tasks.insert(task, TaskOutcome::Succeeded);
    o2.vm = Some(vm_seen(false, None, None));
    let c2 = step(&c2, &o2);
    assert_eq!(last(&c2).phase, AttemptPhase::Starting);
    o2.vm = Some(vm_seen(true, Some(T0 - 5), None));
    let c2 = step(&c2, &o2);
    assert_eq!(last(&c2).phase, AttemptPhase::Waiting);
    assert_eq!(last(&c2).booted_at, Some(T0 - 5));
    // 지워진 Task는 VM으로 판단한다.
    let _ = c;
}

#[test]
fn cleanup_failures_are_retried_with_the_error_kept() {
    let (c, ids) = check_with(1, false);
    let (mut c, mut o) = to_waiting(&c, &ids);
    c.status.cancel_requested = true;
    let c = step(&c, &o);
    let a = plan(&c, &o);
    assert!(matches!(a, CheckAction::Stop { .. }));
    let mut c = c;
    c.status
        .record(&a, CheckResult::Failed("node n1 is offline".into()));
    assert_eq!(c.status.error.as_deref(), Some("node n1 is offline"));
    assert_eq!(last(&c).phase, AttemptPhase::Cleaning);
    assert_eq!(plan(&c, &o), a, "다음 걸음에 다시 한다");
    c.status.record(&a, CheckResult::Done);
    assert_eq!(c.status.error, None);
    o.vm.as_mut().unwrap().running = false;
    assert!(matches!(plan(&c, &o), CheckAction::DeleteVm { .. }));
}
