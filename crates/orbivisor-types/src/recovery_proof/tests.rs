use serde_json::json;

use super::report::{ChainFault, OpenReport, ReportBody, ReportError, SignedReport, check_chain};
use super::*;
use crate::audit_sign::SignError;
use crate::audit_sign::testing::{Ca, ca};
use crate::backup::{BackupPhase, BackupSpec};
use crate::dr::DR_TEST_LABEL;
use crate::recovery_check::{
    AttemptPhase, RECOVERY_CHECK_LABEL, RecoveryCheckSpec, drop_test_labels,
};

const NOW: u64 = 1_798_800_000;

fn vm(name: &str) -> Vm {
    let spec = json!({ "machine": "q35", "cpu": { "sockets": 1, "cores": 1 }, "memory_mib": 512, "disks": [], "nics": [], "power": "running" });
    Resource::new(name, serde_json::from_value(spec).unwrap())
}

fn backup(vm: &Vm, name: &str, at: u64) -> Backup {
    let spec: BackupSpec = serde_json::from_value(json!({
        "vm": vm.id, "vm_name": vm.name, "pool": "bk", "vm_spec": vm.spec,
    }))
    .unwrap();
    let mut b: Backup = Resource::new(name, spec);
    b.status.phase = BackupPhase::Ready;
    b.status.created_at = Some(at);
    b
}

fn proof(extra: serde_json::Value) -> RecoveryProof {
    let mut spec =
        json!({ "vms": { "all": true }, "schedule": { "at": "03:00" }, "pool": "local" });
    spec.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    Resource::new("nightly", serde_json::from_value(spec).unwrap())
}

fn check(state: CheckState, result: Option<BootState>, level: Option<CheckWait>) -> RecoveryCheck {
    let spec: RecoveryCheckSpec =
        serde_json::from_value(json!({ "backups": [Uuid::now_v7()], "pool": "local" })).unwrap();
    let mut c: RecoveryCheck = Resource::new("web-1", spec);
    c.status.state = state;
    let attempt = json!({
        "backup": Uuid::now_v7(), "backup_name": "b", "phase": AttemptPhase::Cleaned, "result": result,
        "started_at": NOW, "decided_at": NOW + 95, "level": level, "detail": "why",
    });
    c.status.attempts = vec![serde_json::from_value(attempt).unwrap()];
    c
}

#[test]
fn defaults_and_limits() {
    let p = proof(json!({}));
    assert_eq!((p.spec.per_run, p.spec.max_age_days), (10, 30));
    assert!(p.spec.enabled && p.spec.validate().is_ok());
    for (bad, want) in [
        (json!({ "per_run": 0 }), RecoveryProofError::PerRun),
        (json!({ "per_run": 101 }), RecoveryProofError::PerRun),
        (json!({ "max_age_days": 0 }), RecoveryProofError::MaxAge),
        (json!({ "vms": { "names": [] } }), RecoveryProofError::NoVms),
        (json!({ "timeout_secs": 59 }), RecoveryProofError::Timeout),
        (
            json!({ "settle_secs": 100, "timeout_secs": 100 }),
            RecoveryProofError::Settle,
        ),
        (
            json!({ "target_rto_secs": 0 }),
            RecoveryProofError::TargetRto,
        ),
    ] {
        assert_eq!(proof(bad).spec.validate(), Err(want));
    }
}

fn tried(at: u64) -> ProofOutcome {
    ProofOutcome::unchecked(ProofResult::Failed, at, "why")
}

/// 한 적 없는 VM과 오래된 VM이 먼저다. 늘 실패하는 VM도 차례를 양보한다.
#[test]
fn the_longest_unproven_vms_go_first() {
    let mut p = proof(json!({ "per_run": 2 }));
    let vms = ["a", "b", "c", "d"].map(vm);
    p.status.last = [(vms[0].id, tried(NOW - 10)), (vms[1].id, tried(NOW - 500))].into();
    let backups: Vec<Backup> = vms.iter().map(|v| backup(v, &v.name, NOW - 60)).collect();
    let names = |p: &RecoveryProof| -> Vec<String> {
        let items = choose(p, &vms, &backups, NOW);
        items.into_iter().map(|i| i.name).collect()
    };
    assert_eq!(names(&p), ["c", "d"]);
    p.status
        .last
        .extend([(vms[2].id, tried(NOW)), (vms[3].id, tried(NOW))]);
    assert_eq!(names(&p), ["b", "a"]);
    // 사람이 청한 VM은 차례와 상관없이 그것만, `per_run`보다 많아도 모두 한다.
    p.status.wanted = vec![vms[3].id];
    assert_eq!(names(&p), ["d"]);
    p.status.wanted = vms.iter().map(|v| v.id).collect();
    assert_eq!(names(&p).len(), 4);
    // 일정을 고치면 청한 것도 물린다. 다음 정기 회차가 그 VM들만 시험하지 않는다.
    p.status.next_run = Some(NOW);
    p.status.reschedule();
    assert_eq!((p.status.next_run, p.status.wanted.len()), (None, 0));
}

/// 풀에 자리가 없어 늘 건너뛰는 VM이 다른 VM의 차례를 막지 않는다.
#[test]
fn a_vm_without_room_yields_its_turn() {
    let mut p = proof(json!({ "per_run": 1 }));
    let vms = ["big", "web"].map(vm);
    let backups: Vec<Backup> = vms.iter().map(|v| backup(v, &v.name, NOW - 60)).collect();
    let items = choose(&p, &vms, &backups, NOW);
    assert_eq!(items[0].name, "big");
    p.status.begin(items, NOW);
    let full = ProofOutcome::unchecked(ProofResult::Skipped, NOW, "no room");
    p.status.record_tried(0, full.clone());
    assert_eq!(p.status.last[&vms[0].id], full);
    p.status.run = None;
    assert_eq!(choose(&p, &vms, &backups, NOW)[0].name, "web");
}

/// 뒷정리가 끝나지 않는 시험이 일정을 영영 붙잡지 않는다. 판정이 났으면 그것을 적고, 사람이 취소한 것은 실패가 아니다.
#[test]
fn a_stuck_check_does_not_hold_the_schedule() {
    let a = vm("a");
    let point = backup(&a, "a-1", NOW - 60);
    let after = |state, result, windows: u64| {
        let mut p = proof(json!({}));
        p.status.begin(
            choose(
                &p,
                std::slice::from_ref(&a),
                std::slice::from_ref(&point),
                NOW,
            ),
            NOW,
        );
        let c = check(state, result, Some(CheckWait::App));
        p.status.run.as_mut().unwrap().items[0].check = Some(c.id);
        let obs = ProofObservation {
            now: NOW + windows * WINDOW_SECS,
            checks: [(c.id, c)].into(),
            busy: true,
        };
        match plan(&p, &obs) {
            ProofAction::Record { outcome, .. } => Some(outcome.result),
            _ => None,
        }
    };
    let ok = Some(BootState::Ok);
    assert_eq!(after(CheckState::Running, ok, 0), None);
    assert_eq!(after(CheckState::Running, ok, 1), Some(ProofResult::Proven));
    assert_eq!(after(CheckState::Running, None, 1), None);
    let stuck = after(CheckState::Running, None, 2);
    assert_eq!(stuck, Some(ProofResult::Failed));
    let cancelled = after(CheckState::Cancelled, None, 0);
    assert_eq!(cancelled, Some(ProofResult::Skipped));
}

/// 시험 VM의 라벨은 클러스터만 단다. 사용자가 자기 VM을 증명에서 빼는 데 쓰지 못한다.
#[test]
fn users_cannot_mark_a_vm_as_a_test() {
    let label = |l: &str, v: &str| BTreeMap::from([(l.to_string(), v.to_string())]);
    for l in [RECOVERY_CHECK_LABEL, DR_TEST_LABEL] {
        let mut next = label(l, "x");
        drop_test_labels(&BTreeMap::new(), &mut next);
        assert!(next.is_empty());
        let mut next = label(l, "x");
        drop_test_labels(&label(l, "real"), &mut next);
        assert!(next.is_empty());
        let mut same = label(l, "real");
        drop_test_labels(&label(l, "real"), &mut same);
        assert_eq!(same.len(), 1);
    }
}

/// 템플릿과 시험이 잠깐 만든 VM은 증명할 것이 아니다.
#[test]
fn templates_and_test_vms_are_not_covered() {
    let p = proof(json!({}));
    let mut vms = ["web", "tpl", "check", "drill"].map(vm);
    vms[1].spec.template = true;
    vms[2]
        .labels
        .insert(RECOVERY_CHECK_LABEL.into(), "x".into());
    vms[3].labels.insert(DR_TEST_LABEL.into(), "x".into());
    assert_eq!(vms.map(|vm| p.covers(&vm)), [true, false, false, false]);
}

/// 믿을 백업이 없는 VM도 까닭과 함께 보고서에 남는다.
#[test]
fn a_vm_without_a_trusted_backup_is_recorded() {
    let p = proof(json!({}));
    let vms = ["none", "bad"].map(vm);
    let mut broken = backup(&vms[1], "bad-1", NOW - 60);
    broken.status.suspicion =
        Some(serde_json::from_value(json!({ "at": NOW, "reason": "80% changed", "change": 0.8, "ratio": 0.9, "baseline_change": 0.1, "baseline_ratio": 0.4 })).unwrap());
    let items = choose(&p, &vms, &[broken], NOW);
    let why: Vec<(&str, ProofResult, &str)> = items
        .iter()
        .map(|i| {
            let o = i.outcome.as_ref().unwrap();
            (&*i.name, o.result, &*o.detail)
        })
        .collect();
    assert_eq!(
        why[1],
        ("none", ProofResult::NoPoint, "the VM has no backup")
    );
    assert_eq!((why[0].0, why[0].1), ("bad", ProofResult::NoPoint));
    assert!(why[0].2.contains("bad-1") && why[0].2.contains("80% changed"));
    // 까닭은 VM의 마지막 결과로도 남는다.
    let mut status = p.status.clone();
    status.begin(items, NOW);
    assert_eq!(status.last[&vms[0].id].result, ProofResult::NoPoint);
    assert_eq!(status.run.unwrap().number, 1);
}

#[test]
fn a_run_goes_one_check_at_a_time() {
    let mut p = proof(json!({ "target_rto_secs": 60 }));
    let mut obs = ProofObservation {
        now: NOW,
        ..Default::default()
    };
    let ProofAction::Schedule(Some(at)) = plan(&p, &obs) else {
        panic!("no schedule");
    };
    p.status.next_run = Some(at);
    assert_eq!(plan(&p, &obs), ProofAction::Wait);
    obs.now = at;
    assert_eq!(plan(&p, &obs), ProofAction::Begin);

    let vms = ["a", "b", "c"].map(vm);
    let backups: Vec<Backup> = vms.iter().map(|v| backup(v, &v.name, NOW - 60)).collect();
    p.status.run = Some(ProofRun {
        number: 1,
        started_at: at,
        items: choose(&p, &vms, &backups, at),
    });
    obs.busy = true;
    assert_eq!(plan(&p, &obs), ProofAction::Wait);
    obs.busy = false;
    assert_eq!(plan(&p, &obs), ProofAction::Check { index: 0 });

    let c = check(CheckState::Running, None, None);
    p.status.run.as_mut().unwrap().items[0].check = Some(c.id);
    obs.checks.insert(c.id, c.clone());
    assert_eq!(plan(&p, &obs), ProofAction::Wait);
    let mut done = check(
        CheckState::Passed,
        Some(BootState::Ok),
        Some(CheckWait::Agent),
    );
    done.id = c.id;
    obs.checks.insert(c.id, done);
    let ProofAction::Record { index: 0, outcome } = plan(&p, &obs) else {
        panic!("not recorded");
    };
    assert_eq!(
        (outcome.result, outcome.secs),
        (ProofResult::Proven, Some(95))
    );
    assert!(outcome.slow);
    p.status.record(0, outcome);
    assert_eq!(p.status.proven[&vms[0].id].level, CheckWait::Agent);

    // 지워진 시험은 증명이 아니다.
    p.status.run.as_mut().unwrap().items[1].check = Some(Uuid::now_v7());
    let ProofAction::Record { index: 1, outcome } = plan(&p, &obs) else {
        panic!("not recorded");
    };
    assert_eq!(outcome.result, ProofResult::Failed);
    p.status.record(1, outcome);
    assert!(!p.status.proven.contains_key(&vms[1].id));

    // 시간이 다 된 회차의 남은 VM은 건너뛰고, 다음 회차의 처음이 된다.
    obs.now = at + WINDOW_SECS;
    let ProofAction::Record { index: 2, outcome } = plan(&p, &obs) else {
        panic!("not recorded");
    };
    assert_eq!(outcome.result, ProofResult::Skipped);
    p.status.record(2, outcome);
    assert_eq!(plan(&p, &obs), ProofAction::Finish);
    p.status.run = None;
    assert_eq!(choose(&p, &vms, &backups, obs.now)[0].name, "c");
}

/// `app`을 청한 일정은 검사가 없는 게스트를 증명된 것으로 치지 않는다. `auto`는 확인한 단계를 적는다.
#[test]
fn a_required_app_check_must_run() {
    let done = check(
        CheckState::Passed,
        Some(BootState::Ok),
        Some(CheckWait::Agent),
    );
    let result = |level: &str| judged(&proof(json!({ "level": level })).spec, &done, NOW);
    assert_eq!(result("app").result, ProofResult::Failed);
    assert_eq!(result("auto").result, ProofResult::Proven);
    assert_eq!(result("auto").level, Some(CheckWait::Agent));
    // 게스트가 알린 글(시험의 까닭)은 보고서에 들어가지 않는다.
    assert_eq!(result("auto").detail, "the guest agent answered");
    let mut wanted = done;
    wanted.spec.wait = CheckWait::App;
    let short = judged(&proof(json!({ "level": "app" })).spec, &wanted, NOW);
    assert!(short.detail.ends_with("no app health checks to run"));
}

#[test]
fn a_disabled_schedule_finishes_its_run_and_stops() {
    let mut p = proof(json!({ "enabled": false }));
    let obs = ProofObservation {
        now: NOW,
        ..Default::default()
    };
    assert_eq!(plan(&p, &obs), ProofAction::Wait);
    p.status.next_run = Some(NOW - 5);
    assert_eq!(plan(&p, &obs), ProofAction::Schedule(None));
    let a = vm("a");
    p.status.run = Some(ProofRun {
        number: 1,
        started_at: NOW,
        items: choose(
            &p,
            std::slice::from_ref(&a),
            &[backup(&a, "a-1", NOW - 60)],
            NOW,
        ),
    });
    let ProofAction::Record { outcome, .. } = plan(&p, &obs) else {
        panic!("not stopped");
    };
    assert_eq!(outcome.result, ProofResult::Skipped);
    p.status.run = Some(ProofRun {
        number: 1,
        started_at: NOW,
        items: vec![],
    });
    assert_eq!(plan(&p, &obs), ProofAction::Finish);
}

#[test]
fn deleted_vms_are_forgotten() {
    let mut p = proof(json!({}));
    let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
    p.status.last = [(a, tried(1)), (b, tried(2))].into();
    p.status.forget(|id| id == b);
    assert_eq!(p.status.last, [(b, tried(2))].into());
}

fn body(number: u64, previous: Option<String>) -> ReportBody {
    ReportBody {
        schema: ReportBody::SCHEMA,
        cluster_id: "c1".into(),
        cluster: "prod".into(),
        version: "0.1.65".into(),
        proof: Uuid::from_u128(7),
        proof_name: "nightly".into(),
        number,
        previous,
        started_at: NOW,
        finished_at: NOW + 600,
        level: ProofLevel::Auto,
        max_age_days: 30,
        target_rto_secs: None,
        covered: 1,
        items: vec![],
        overdue: vec!["db".into()],
    }
}

fn signed(ca: &Ca, body: &ReportBody) -> SignedReport {
    let day = 86_400;
    let signer = ca.node(Uuid::now_v7(), NOW as i64 - day, NOW as i64 + day, None);
    body.sign(&signer, &ca.pem).unwrap().0
}

#[test]
fn a_changed_report_does_not_open() {
    let ours = ca();
    let report = signed(&ours, &body(1, None));
    let open = report.open(Some(&ours.pem)).unwrap();
    assert_eq!(open.body, body(1, None));
    assert_eq!(report.open(None).unwrap(), open);
    assert_eq!(report.hash(), Some(open.hash.clone()));

    let mut changed = report.clone();
    let text = String::from_utf8(
        data_encoding::BASE64
            .decode(report.payload.as_bytes())
            .unwrap(),
    );
    let text = text.unwrap().replace("\"db\"", "");
    changed.payload = data_encoding::BASE64.encode(text.as_bytes());
    assert_eq!(changed.open(None), Err(ReportError::Signature));

    // 다른 클러스터가 새로 만든 보고서는 우리 CA로 열리지 않는다.
    let theirs = signed(&ca(), &body(1, None));
    assert!(theirs.open(None).is_ok());
    let e = theirs.open(Some(&ours.pem));
    assert_eq!(e, Err(ReportError::Certificate(SignError::UnknownIssuer)));
    // 진짜 CA 뒤에 다른 이름으로 제 CA를 숨겨도, 보이는 지문은 서명을 통과시킨 CA의 것이다.
    let forger = ca();
    let mut forged = signed(&forger, &body(1, None));
    let own = forged.open(None).unwrap().ca;
    let hidden = forger.pem.replace("CERTIFICATE-", "CERTIFICATE-X-");
    forged.ca_certificate = format!("{}{hidden}", ours.pem);
    assert_eq!(forged.open(None).unwrap().ca, own);
    assert_ne!(own, open.ca);

    let newer = signed(
        &ours,
        &ReportBody {
            schema: 2,
            ..body(1, None)
        },
    );
    assert_eq!(newer.open(None), Err(ReportError::Schema(2)));
    let big = vec![b' '; report::MAX_REPORT + 1];
    assert_eq!(SignedReport::parse(&big), Err(ReportError::TooLarge));
}

#[test]
fn a_missing_or_replaced_report_shows() {
    let ours = ca();
    let open = |b: &ReportBody| signed(&ours, b).open(None).unwrap();
    let one = open(&body(1, None));
    let two = open(&body(2, Some(one.hash.clone())));
    let three = open(&body(3, Some(two.hash.clone())));
    let faults = |r: &[&OpenReport]| check_chain(&mut r.iter().map(|r| (*r).clone()).collect());
    assert_eq!(faults(&[&three, &one, &two, &two]), []);
    assert_eq!(faults(&[&one, &three]), [ChainFault::Missing(2, 2)]);
    let mut other = body(2, Some(one.hash.clone()));
    other.overdue.clear();
    let other = open(&other);
    assert_eq!(faults(&[&one, &other, &three]), [ChainFault::Broken(3)]);
    assert_eq!(faults(&[&two, &other]), [ChainFault::Twice(2)]);
    assert_eq!(
        ChainFault::Broken(3).to_string(),
        "report 3 does not follow the one before it; one of them was replaced"
    );
}
