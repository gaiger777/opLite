use std::collections::HashSet;

use serde_json::json;

use super::report::{ChainFault, OpenReport, ReportBody, ReportError, SignedReport, check_chain};
use super::*;
use crate::audit_sign::SignError;
use crate::audit_sign::testing::{Ca, ca};
use crate::backup::{BackupPhase, BackupSpec};
use crate::recovery_check::{AttemptPhase, RecoveryCheckSpec};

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

/// 한 적 없는 VM과 오래된 VM이 먼저다. 늘 실패하는 VM도 차례를 양보한다.
#[test]
fn the_longest_unproven_vms_go_first() {
    let mut p = proof(json!({ "per_run": 2 }));
    let vms = ["a", "b", "c", "d"].map(vm);
    p.status.tried = [(vms[0].id, NOW - 10), (vms[1].id, NOW - 500)].into();
    let backups: Vec<Backup> = vms.iter().map(|v| backup(v, &v.name, NOW - 60)).collect();
    let names = |p: &RecoveryProof| -> Vec<String> {
        let items = choose(&p.spec, &p.status, &vms, &backups, NOW);
        items.into_iter().map(|i| i.name).collect()
    };
    assert_eq!(names(&p), ["c", "d"]);
    p.status.tried.extend([(vms[2].id, NOW), (vms[3].id, NOW)]);
    assert_eq!(names(&p), ["b", "a"]);
}

/// 믿을 백업이 없는 VM도 까닭과 함께 보고서에 남는다.
#[test]
fn a_vm_without_a_trusted_backup_is_recorded() {
    let p = proof(json!({}));
    let vms = ["none", "bad"].map(vm);
    let mut broken = backup(&vms[1], "bad-1", NOW - 60);
    broken.status.suspicion =
        Some(serde_json::from_value(json!({ "at": NOW, "reason": "80% changed", "change": 0.8, "ratio": 0.9, "baseline_change": 0.1, "baseline_ratio": 0.4 })).unwrap());
    let items = choose(&p.spec, &p.status, &vms, &[broken], NOW);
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
        items: choose(&p.spec, &p.status, &vms, &backups, at),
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
    assert_eq!(
        choose(&p.spec, &p.status, &vms, &backups, obs.now)[0].name,
        "c"
    );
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
    p.status.tried = [(a, 1), (b, 2)].into();
    let left = HashSet::from([b]);
    p.status.forget(|id| left.contains(&id));
    assert_eq!(p.status.tried, [(b, 2)].into());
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
