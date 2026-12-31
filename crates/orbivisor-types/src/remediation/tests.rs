use serde_json::json;

use super::*;

const NOW: u64 = 1_798_800_000;

fn policy(name: &str, extra: serde_json::Value) -> RemediationPolicy {
    let mut spec = json!({ "enabled": true, "account": Uuid::nil() });
    let more = extra.as_object().unwrap().clone();
    spec.as_object_mut().unwrap().extend(more);
    Resource::new(name, serde_json::from_value(spec).unwrap())
}

fn alert(rule: &str, kind: SubjectKind, name: &str, node: Option<&str>) -> AlertView {
    let id = |s: &str| Uuid::from_u128(s.bytes().fold(7, |n, b| n * 31 + u128::from(b)));
    serde_json::from_value(json!({
        "rule": id(rule), "rule_name": rule, "severity": "warning", "condition": "vm_crashed",
        "subject": { "kind": kind, "id": id(name), "name": name, "node": node },
        "state": "firing", "since": (NOW - 600) * 1000,
    }))
    .unwrap()
}

/// 모두 볼 수 있는 계정으로
fn to_open(
    policies: &[RemediationPolicy],
    alerts: &[AlertView],
    existing: &[Remediation],
    now: u64,
) -> Vec<RemediationSpec> {
    super::to_open(policies, alerts, existing, |_, _| true, Uuid::nil(), now)
}

fn vm(name: &str) -> AlertView {
    alert("crash", SubjectKind::Vm, name, None)
}

fn stored(spec: RemediationSpec) -> Remediation {
    Resource::new("fix-1", spec)
}

fn proposed(action: RemediationAction) -> ProposedAction {
    ProposedAction {
        action,
        kind: AiProposalKind::VmAction,
        request: AiProposalRequest {
            method: "POST".into(),
            path: "/vms/x/actions/start".into(),
            query: None,
            body: None,
        },
        target: "web".into(),
        at: NOW,
    }
}

fn names(open: &[RemediationSpec]) -> Vec<&str> {
    (open.iter())
        .map(|r| r.alert.subject.name.as_str())
        .collect()
}

#[test]
fn a_policy_is_off_until_enabled_and_allows_only_mild_actions() {
    let spec: RemediationPolicySpec =
        serde_json::from_value(json!({ "account": Uuid::nil() })).unwrap();
    assert!(!spec.enabled);
    assert_eq!(
        (spec.approvals, spec.verify_minutes, spec.max_per_hour),
        (1, 10, 4)
    );
    for strong in [
        RemediationAction::VmStop,
        RemediationAction::VmShutdown,
        RemediationAction::Apply,
        RemediationAction::NodeDrain,
    ] {
        assert!(!spec.actions.contains(&strong), "{strong:?}");
    }
    assert_eq!(spec.validate(), Ok(()));
    let bad = |v| policy("p", v).spec.validate().unwrap_err();
    assert_eq!(
        bad(json!({ "approvals": 3 })),
        RemediationPolicyError::Approvals
    );
    assert_eq!(
        bad(json!({ "actions": [] })),
        RemediationPolicyError::NoActions
    );
    assert_eq!(
        bad(json!({ "verify_minutes": 4 })),
        RemediationPolicyError::VerifyMinutes
    );
    assert_eq!(
        bad(json!({ "max_per_hour": 0 })),
        RemediationPolicyError::MaxPerHour
    );
    assert_eq!(bad(json!({ "rules": [""] })), RemediationPolicyError::Rules);
}

#[test]
fn only_settled_alerts_that_a_policy_wants_are_investigated() {
    let on = [policy("all", json!({}))];
    let count = |p: &[RemediationPolicy], a: AlertView| to_open(p, &[a], &[], NOW).len();
    assert_eq!(count(&on, vm("web")), 1);
    assert_eq!(
        count(&[policy("all", json!({ "enabled": false }))], vm("web")),
        0
    );
    assert_eq!(
        count(
            &[policy("p", json!({ "min_severity": "critical" }))],
            vm("web")
        ),
        0
    );
    assert_eq!(
        count(&[policy("p", json!({ "rules": ["other"] }))], vm("web")),
        0
    );
    assert_eq!(
        count(&[policy("p", json!({ "rules": ["crash"] }))], vm("web")),
        1
    );
    let but = |edit: fn(&mut AlertView)| {
        let mut a = vm("web");
        edit(&mut a);
        count(&on, a)
    };
    assert_eq!(but(|a| a.since = (NOW as i64 - 60) * 1000), 0);
    assert_eq!(but(|a| a.state = AlertState::Pending), 0);
    assert_eq!(but(|a| a.clear_since = Some(1)), 0);
    assert_eq!(but(|a| a.silenced_by = Some("night".into())), 0);
    assert_eq!(but(|a| a.subject.kind = SubjectKind::Remediation), 0);
}

#[test]
fn a_policy_investigates_only_what_its_account_can_see() {
    let p = [policy("a-web", json!({})), policy("b-all", json!({}))];
    let sees = |p: &RemediationPolicy, a: &AlertView| p.name == "b-all" || a.subject.name == "web";
    let open = super::to_open(&p, &[vm("web"), vm("db")], &[], sees, Uuid::nil(), NOW);
    let of: Vec<_> = (open.iter())
        .map(|r| (r.policy_name.as_str(), r.alert.subject.name.as_str()))
        .collect();
    assert_eq!(of, [("a-web", "web"), ("b-all", "db")]);
}

#[test]
fn the_same_target_rests_for_six_hours() {
    let p = [policy("all", json!({}))];
    let mut r = stored(to_open(&p, &[vm("web")], &[], NOW).remove(0));
    // 조사하는 동안에도, 끝난 뒤 6시간도 다시 열지 않는다. 다른 규칙이 같은 VM에 울려도 같다.
    let other = alert("slow", SubjectKind::Vm, "web", None);
    let again = |r: &Remediation, at| {
        let found = [vm("web"), other.clone()];
        to_open(&p, &found, std::slice::from_ref(r), at).len()
    };
    assert_eq!(again(&r, NOW + 30), 0);
    r.status.enter(RemediationState::NoAction, NOW + 60, "");
    assert_eq!(again(&r, NOW + 60 + REST_SECS - 1), 0);
    assert_eq!(again(&r, NOW + 60 + REST_SECS), 1);
    // 조사하지 못했으면 30분 뒤에 다시 한다.
    r.status.state = RemediationState::Failed;
    assert_eq!(again(&r, NOW + 60 + RETRY_SECS - 1), 0);
    assert_eq!(again(&r, NOW + 60 + RETRY_SECS), 1);
}

#[test]
fn alerts_of_one_cause_are_one_investigation() {
    let p = [policy("all", json!({ "max_per_hour": 20 }))];
    // 같은 VM의 두 경보는 하나다.
    let two = [vm("web"), alert("slow", SubjectKind::Vm, "web", None)];
    let open = to_open(&p, &two, &[], NOW);
    assert_eq!(
        (open.len(), open[0].related_total, open[0].storm),
        (1, 1, false)
    );
    // 꺼진 노드와 그 노드의 VM은 노드 하나다. 다른 노드의 VM은 따로다.
    let node = alert("offline", SubjectKind::Node, "n1", None);
    let on = |vm: &str, node| alert("crash", SubjectKind::Vm, vm, Some(node));
    let open = to_open(
        &p,
        &[on("a", "n1"), on("b", "n1"), node, on("c", "n2")],
        &[],
        NOW,
    );
    assert_eq!(names(&open), ["n1", "c"]);
    assert_eq!(open[0].related.len(), 2);
    // 노드보다 조금 늦게 울린 VM도 같은 일이다. 승인을 기다리는 동안 한참 뒤에 울린 것은 따로다.
    let mut n1 = stored(open[0].clone());
    n1.status.state = RemediationState::Proposed;
    let mut late = on("d", "n1");
    late.since = i64::try_from(NOW + FOLLOW_SECS).unwrap() * 1000;
    let open = |a: &AlertView| {
        to_open(
            &p,
            std::slice::from_ref(a),
            std::slice::from_ref(&n1),
            NOW + 3600,
        )
        .len()
    };
    assert_eq!(open(&late), 0);
    late.since += 1000;
    assert_eq!(open(&late), 1);
    late.subject.node = Some("n2".into());
    late.since -= 1000;
    assert_eq!(open(&late), 1);
}

#[test]
fn a_storm_is_one_investigation() {
    let p = [policy("all", json!({ "max_per_hour": 20 }))];
    let mut found: Vec<AlertView> = (0..40).map(|n| vm(&format!("vm-{n}"))).collect();
    assert_eq!(to_open(&p, &found[..STORM], &[], NOW).len(), STORM);
    found.push(alert("full", SubjectKind::Pool, "ssd", None));
    let mut open = to_open(&p, &found, &[], NOW);
    assert_eq!(names(&open), ["ssd"]);
    let mut storm = stored(open.remove(0));
    assert!(storm.spec.storm);
    assert_eq!(
        (storm.spec.related.len(), storm.spec.related_total),
        (MAX_RELATED, 40)
    );
    // 조사하는 동안 뒤따라 울린 것은 기다린다.
    let again = |storm: &Remediation, found: &[AlertView]| {
        names(&to_open(&p, found, std::slice::from_ref(storm), NOW + 3600)).join(",")
    };
    let mut new = alert("offline", SubjectKind::Node, "n9", None);
    new.since = i64::try_from(NOW + FOLLOW_SECS + 1).unwrap() * 1000;
    assert_eq!(again(&storm, std::slice::from_ref(&new)), "");
    // 승인을 기다리는 동안에는 그때 울린 것만 묶음이다(다 적지 못한 것도). 새로 생긴 일은 조사한다.
    storm.status.state = RemediationState::Proposed;
    found.push(new);
    assert_eq!(again(&storm, &found), "n9");
}

#[test]
fn a_policy_has_an_hourly_limit() {
    let p = [policy("all", json!({ "max_per_hour": 2 }))];
    let found = [vm("a"), vm("b"), vm("c")];
    let mut open = to_open(&p, &found, &[], NOW);
    assert_eq!(open.len(), 2);
    let mut old: Vec<Remediation> = open.drain(..).map(stored).collect();
    assert!(to_open(&p, &found, &old, NOW + 60).is_empty());
    old[0].spec.opened -= HOUR;
    assert_eq!(names(&to_open(&p, &found, &old, NOW + 60)), ["c"]);
}

#[test]
fn an_investigation_ends_in_a_proposal_only_if_the_policy_allows_it() {
    let allowed = default_actions();
    let run = |p: Option<ProposedAction>| {
        let mut s = RemediationStatus::default();
        s.investigated(" cause ", vec![], p, &allowed, NOW);
        s
    };
    let s = run(Some(proposed(RemediationAction::VmStart)));
    assert_eq!(
        (s.state, s.summary.as_str(), s.closed_at),
        (RemediationState::Proposed, "cause", None)
    );
    let s = run(None);
    assert_eq!(
        (s.state, s.closed_at),
        (RemediationState::NoAction, Some(NOW))
    );
    let s = run(Some(proposed(RemediationAction::VmStop)));
    assert_eq!((s.state, s.proposal), (RemediationState::NoAction, None));
    let mut big = proposed(RemediationAction::VmStart);
    big.request.body = Some(json!("x".repeat(MAX_REQUEST)));
    assert_eq!(run(Some(big)).state, RemediationState::NoAction);
}

#[test]
fn two_people_must_approve_the_same_preview() {
    let by = |user: u128, hash: &str| Approval {
        user: Uuid::from_u128(user),
        name: "x".into(),
        at: NOW,
        preview_hash: hash.into(),
    };
    let mut a = Vec::new();
    assert_eq!(approve(&mut a, by(1, "h1"), 1), Approved::Ready);
    a.clear();
    assert_eq!(approve(&mut a, by(1, "h1"), 2), Approved::Waiting);
    assert_eq!(approve(&mut a, by(1, "h1"), 2), Approved::Already);
    // 달라진 미리 보기는 처음부터 다시 받는다.
    assert_eq!(approve(&mut a, by(2, "h2"), 2), Approved::Waiting);
    assert_eq!(approve(&mut a, by(1, "h2"), 2), Approved::Ready);
}

fn at(state: RemediationState, applied: Option<u64>) -> Remediation {
    let p = [policy("all", json!({}))];
    let mut r = stored(to_open(&p, &[vm("web")], &[], NOW).remove(0));
    r.status.state = state;
    r.status.proposal = Some(proposed(RemediationAction::VmStart));
    r.status.applied_at = applied;
    r
}

#[test]
fn a_proposal_waits_a_day_or_until_the_alert_clears() {
    let mut r = at(RemediationState::Proposed, None);
    assert_eq!(verify(&r, AlertNow::Firing, NOW, NOW + 60), None);
    let s = verify(&r, AlertNow::Firing, NOW, NOW + PROPOSAL_SECS).unwrap();
    assert_eq!(s.state, RemediationState::Expired);
    r.status = verify(&r, AlertNow::Clear, NOW, NOW + 60).unwrap();
    assert_eq!(r.status.state, RemediationState::Proposed);
    let s = verify(&r, AlertNow::Clear, NOW, NOW + 60 + CLEAR_SECS).unwrap();
    assert_eq!(
        (s.state, s.closed_at),
        (RemediationState::Cleared, Some(NOW + 60 + CLEAR_SECS))
    );
}

#[test]
fn an_action_counts_only_if_the_alert_stays_clear() {
    let mut r = at(RemediationState::Verifying, Some(NOW));
    r.status = verify(&r, AlertNow::Clear, NOW, NOW + 60).unwrap();
    // 다시 울리면 처음부터 센다.
    r.status = verify(&r, AlertNow::Firing, NOW, NOW + 120).unwrap();
    r.status = verify(&r, AlertNow::Clear, NOW, NOW + 580).unwrap();
    // 기한이 지났어도 막 풀린 것은 마저 본다.
    assert_eq!(verify(&r, AlertNow::Clear, NOW, NOW + 600), None);
    let s = verify(&r, AlertNow::Clear, NOW, NOW + 580 + CLEAR_SECS).unwrap();
    assert_eq!(s.state, RemediationState::Resolved);
}

#[test]
fn an_action_that_did_not_help_is_unresolved() {
    let r = at(RemediationState::Verifying, Some(NOW));
    assert_eq!(verify(&r, AlertNow::Firing, NOW, NOW + 599), None);
    let s = verify(&r, AlertNow::Firing, NOW, NOW + 600).unwrap();
    assert_eq!(s.state, RemediationState::Unresolved);
    assert!(s.detail.contains("still firing"));
    let s = verify(&r, AlertNow::Unknown, NOW, NOW + 600).unwrap();
    assert!(s.detail.contains("did not answer"));
    // 조사하거나 실행하는 중인 것은 여기서 넘기지 않는다.
    let r = at(RemediationState::Investigating, None);
    assert_eq!(verify(&r, AlertNow::Firing, NOW, NOW + PROPOSAL_SECS), None);
}

#[test]
fn old_ones_are_deleted() {
    let closed = |at: Option<u64>| {
        let mut r = self::at(RemediationState::Resolved, None);
        r.status.closed_at = at;
        r
    };
    let all = [
        closed(None),
        closed(Some(NOW - KEEP_DAYS * DAY - 1)),
        closed(Some(NOW)),
    ];
    assert_eq!(expired(&all, NOW), [all[1].id]);
    let many: Vec<_> = (0..KEEP_CLOSED as u64 + 2)
        .map(|n| closed(Some(NOW - n)))
        .collect();
    assert_eq!(expired(&many, NOW).len(), 2);
}
