//! 다중 조건 HA 검사의 잎 판정(계획 82 §8.2 — 순수). 리더(`ha_health`)와 지금 평가(`POST /ha-checks/-preview`)가 같이 쓴다.
//!
//! - 노드 잎(`link`·`ping`·`pool`·`cluster_link`): 노드가 리스 갱신에 실어 보낸 `parts`(깊이 우선 차례). 리스가 오래된 노드,
//!   `parts`가 없는 보고(옛 노드), 다른 spec 리비전을 잰 보고, 잎 수가 맞지 않는 보고는 **모름**이다.
//! - `hardware`: 노드 레코드의 하드웨어 요약(경보 `hw_*`과 같은 판정). 리스가 오래된 노드·요약이 없는 노드는 모름.
//! - `power_off`: 리스가 살아 있으면 거짓(노드가 갱신하고 있다), 오래됐으면 리더가 펜싱 방법으로 읽은 전원(꺼짐 참, 켜짐 거짓,
//!   읽는 중·읽지 못함·펜싱 설정 없음은 모름).
//!
//! 모름은 실패가 아니다: 맨 위가 모름이면 대응하지 않는다(`tree::decide`).

use std::time::Duration;

use orbivisor_types::alert::{AlertCondition, HwLevel, Truth, hw};
use orbivisor_types::ha_check::tree::{
    HaCondition, HaHardwareLevel, HaHardwarePart, leaf_name, true_branches,
};
use orbivisor_types::ha_check::{CheckReport, CheckState, HaCheck};
use orbivisor_types::hardware::ComponentKind;
use orbivisor_types::node::Node;

use crate::alerts::power::PowerSeen;

/// 노드 하나에서 다중 조건 검사 하나의 판정
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TreeEval {
    pub truth: Truth,
    /// 잎마다(깊이 우선 차례) 판정과 값 한 줄(`link(bond0): failing — no carrier`)
    pub leaves: Vec<(Truth, String)>,
    /// 참인 가지(`link(bond0) and pool(nas)`)
    pub branches: Vec<String>,
    /// `power_off` 잎이 참(BMC가 꺼짐이라고 답함) — 위험 대응은 끄기 명령 없이 복구한다.
    pub powered_off: bool,
}

impl TreeEval {
    /// 지금의 단일 검사 길에 태울 보고: 참 → `failing`, 거짓 → `ok`, 모름 → `unknown`(대응·막기 없음)
    pub fn report(&self, name: &str) -> CheckReport {
        let (state, error) = match self.truth {
            Truth::True => (
                CheckState::Failing,
                Some(format!("condition met: {}", self.branches.join("; "))),
            ),
            Truth::False => (CheckState::Ok, None),
            Truth::Unknown => (
                CheckState::Unknown,
                Some("some conditions are unknown".to_string()),
            ),
        };
        CheckReport::new(name, state, error, None)
    }
}

/// 리스 갱신 간격의 추정(노드 `[ha]`의 갱신 간격과 같은 식: `fence_after`의 10분의 1을 0.2~2초로 자름)
fn renew_interval(node: &Node) -> Duration {
    let fence_after = node
        .status
        .ha
        .and_then(|ha| ha.fence_after_secs)
        .unwrap_or(10);
    (Duration::from_secs(fence_after) / 10)
        .clamp(Duration::from_millis(200), Duration::from_secs(2))
}

/// 리스가 오래된 것으로 볼 나이: 갱신을 두 번 넘게 놓침(갱신 간격의 2.5배)
pub(crate) fn stale_after(node: &Node) -> Duration {
    renew_interval(node) * 5 / 2
}

/// 하드웨어 잎을 경보 `hw_*` 판정으로(같은 노드 레코드 판정을 쓴다)
fn hardware_condition(part: HaHardwarePart, level: HaHardwareLevel) -> AlertCondition {
    let level = match level {
        HaHardwareLevel::Warning => HwLevel::Warning,
        HaHardwareLevel::Critical => HwLevel::Critical,
    };
    let kinds = |k| AlertCondition::HwSensor {
        kinds: vec![k],
        level,
    };
    match part {
        HaHardwarePart::PsuRedundancy => AlertCondition::HwPsuRedundancyLost,
        HaHardwarePart::Psu => kinds(ComponentKind::Psu),
        HaHardwarePart::Fan => kinds(ComponentKind::Fan),
        HaHardwarePart::Temperature => AlertCondition::HwTemperature { level },
        HaHardwarePart::Disk => kinds(ComponentKind::Disk),
        HaHardwarePart::Memory => kinds(ComponentKind::Memory),
        HaHardwarePart::Raid => kinds(ComponentKind::Raid),
    }
}

/// 노드 보고의 잎 결과(`parts`)를 쓸 수 있으면 그것: 리비전이 지금 spec과 같고 잎 수가 맞아야 한다.
fn usable_parts<'r>(
    check: &HaCheck,
    when: &HaCondition,
    report: Option<&'r CheckReport>,
) -> Option<&'r [CheckState]> {
    let r = report?;
    (r.rev == Some(check.revision) && r.parts.len() == when.node_leaves().len()).then_some(&r.parts)
}

fn state_text(s: CheckState) -> &'static str {
    match s {
        CheckState::Ok => "ok",
        CheckState::Degraded => "degraded",
        CheckState::Failing => "failing",
        CheckState::Unknown => "unknown",
    }
}

/// 노드 `node`에서 다중 조건 검사 `check`(`when`이 있어야 한다)를 평가한다. `report`는 그 노드가 마지막 리스 갱신에 실은
/// 이 검사의 보고, `stale`은 리스가 오래됐는지, `power`는 리더가 읽은 그 노드의 전원(오래된 노드만).
pub(crate) fn evaluate(
    check: &HaCheck,
    node: &Node,
    report: Option<&CheckReport>,
    stale: bool,
    power: Option<&PowerSeen>,
) -> Option<TreeEval> {
    let when = check.spec.when.as_ref()?;
    let node_leaves = when.node_leaves();
    let parts = if stale {
        None
    } else {
        usable_parts(check, when, report)
    };
    let why_unknown = if stale {
        "the node's lease is stale"
    } else if report.is_none_or(|r| r.parts.is_empty()) {
        "the node has not reported it"
    } else {
        "the node reported another version of the check"
    };
    let leaf = |l: &HaCondition| -> (Truth, String) {
        let name = leaf_name(l);
        if l.is_node_leaf() {
            let i = node_leaves.iter().position(|x| std::ptr::eq(*x, l));
            let Some(state) = i.and_then(|i| parts.map(|p| p[i])) else {
                return (Truth::Unknown, format!("{name}: unknown ({why_unknown})"));
            };
            let degraded_counts = matches!(l, HaCondition::Pool { degraded: true, .. });
            let truth = match state {
                CheckState::Failing => Truth::True,
                CheckState::Degraded if degraded_counts => Truth::True,
                CheckState::Ok | CheckState::Degraded => Truth::False,
                CheckState::Unknown => Truth::Unknown,
            };
            return (truth, format!("{name}: {}", state_text(state)));
        }
        match l {
            HaCondition::Hardware { component, level } => {
                if stale {
                    return (Truth::Unknown, format!("{name}: unknown ({why_unknown})"));
                }
                match hw::findings(&hardware_condition(*component, *level), node) {
                    None => (
                        Truth::Unknown,
                        format!("{name}: unknown (no hardware summary)"),
                    ),
                    Some(f) if f.is_empty() => (Truth::False, format!("{name}: ok")),
                    Some(f) => (
                        Truth::True,
                        format!("{name}: {}", hw::join(&f).unwrap_or_default()),
                    ),
                }
            }
            HaCondition::PowerOff => {
                if !stale {
                    return (Truth::False, format!("{name}: no (the lease is alive)"));
                }
                match power {
                    Some(seen) => {
                        let t = match seen.holds() {
                            Some(b) => Truth::from_bool(b),
                            None => Truth::Unknown,
                        };
                        (t, format!("{name}: {}", seen.text()))
                    }
                    None => (Truth::Unknown, format!("{name}: unknown (not read yet)")),
                }
            }
            _ => (Truth::Unknown, format!("{name}: unknown")),
        }
    };
    let mut leaves = Vec::new();
    let truth = when.eval(&mut |l| {
        let (t, text) = leaf(l);
        leaves.push((t, text));
        t
    });
    let branches = if truth == Truth::True {
        true_branches(when, &mut |l| leaf(l).0)
    } else {
        Vec::new()
    };
    let powered_off = when
        .leaves()
        .into_iter()
        .any(|l| matches!(l, HaCondition::PowerOff) && leaf(l).0 == Truth::True);
    Some(TreeEval {
        truth,
        leaves,
        branches,
        powered_off,
    })
}

#[cfg(test)]
mod tests {
    use orbivisor_types::ha_check::HaCheckSpec;
    use orbivisor_types::hardware::{Component, HardwareStatus, Health, Redundancy, SourceKind};
    use orbivisor_types::node::{NodeHa, NodeSpec, NodeStatus};
    use orbivisor_types::resource::Resource;
    use serde_json::json;

    use super::*;

    fn node() -> Node {
        let mut n: Node = Resource::new(
            "n1",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "a".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        n.status = NodeStatus {
            online: true,
            ..Default::default()
        };
        n
    }

    fn check(when: serde_json::Value) -> HaCheck {
        let spec: HaCheckSpec = serde_json::from_value(
            json!({"role": "storage", "when": when, "on_fail": "fence", "grace_secs": 30}),
        )
        .unwrap();
        let mut c = Resource::new("rack", spec);
        c.revision = 7;
        c
    }

    fn parts(states: &[CheckState], rev: u64) -> CheckReport {
        CheckReport::parts("rack", states.to_vec(), rev, None)
    }

    fn link_and_pool() -> HaCheck {
        check(
            json!({"kind": "all", "of": [{"kind": "link", "iface": "bond0"}, {"kind": "pool", "name": "nas"}]}),
        )
    }

    /// 끄면 안 되는 경우부터: 리스가 오래됨·옛 노드(parts 없음)·다른 리비전·잎 수가 다름은 모름이다.
    #[test]
    fn stale_old_or_mismatched_reports_are_unknown() {
        use CheckState::Failing;
        let c = link_and_pool();
        let n = node();
        let both = parts(&[Failing, Failing], 7);
        let eval = |r: Option<&CheckReport>, stale| evaluate(&c, &n, r, stale, None).unwrap();
        assert_eq!(eval(Some(&both), false).truth, Truth::True);
        assert_eq!(eval(Some(&both), true).truth, Truth::Unknown);
        assert_eq!(
            eval(Some(&both), true).leaves[0].1,
            "link(bond0): unknown (the node's lease is stale)"
        );
        let old = CheckReport::new("rack", CheckState::Failing, None, None);
        assert_eq!(eval(Some(&old), false).truth, Truth::Unknown);
        assert_eq!(eval(None, false).truth, Truth::Unknown);
        assert_eq!(
            eval(Some(&parts(&[Failing, Failing], 6)), false).truth,
            Truth::Unknown
        );
        assert_eq!(
            eval(Some(&parts(&[Failing, Failing], 6)), false).leaves[1].1,
            "pool(nas): unknown (the node reported another version of the check)"
        );
        assert_eq!(
            eval(Some(&parts(&[Failing], 7)), false).truth,
            Truth::Unknown
        );
        // 모름은 실패로 보고되지 않는다.
        assert_eq!(eval(None, false).report("rack").state, CheckState::Unknown);
    }

    /// 하나만 실패하면 거짓(아무것도 안 함), 둘 다면 참과 가지
    #[test]
    fn link_and_pool_needs_both() {
        use CheckState::{Degraded, Failing, Ok};
        let c = link_and_pool();
        let n = node();
        let e = evaluate(&c, &n, Some(&parts(&[Failing, Ok], 7)), false, None).unwrap();
        assert_eq!(e.truth, Truth::False);
        assert_eq!(e.report("rack").state, CheckState::Ok);
        let e = evaluate(&c, &n, Some(&parts(&[Failing, Degraded], 7)), false, None).unwrap();
        assert_eq!(e.truth, Truth::False);
        let e = evaluate(&c, &n, Some(&parts(&[Failing, Failing], 7)), false, None).unwrap();
        assert_eq!(e.branches, ["link(bond0) and pool(nas)"]);
        assert_eq!(
            e.report("rack").error.as_deref(),
            Some("condition met: link(bond0) and pool(nas)")
        );
        assert!(!e.powered_off);
        // degraded: true면 저하도 참
        let d = check(
            json!({"kind": "all", "of": [{"kind": "link", "iface": "bond0"}, {"kind": "pool", "name": "nas", "degraded": true}]}),
        );
        let mut d = d;
        d.revision = 7;
        let e = evaluate(&d, &n, Some(&parts(&[Failing, Degraded], 7)), false, None).unwrap();
        assert_eq!(e.truth, Truth::True);
    }

    /// power_off: 살아 있는 리스면 거짓, 오래되면 BMC 읽기(꺼짐 참·켜짐 거짓·모름)
    #[test]
    fn power_off_reads_the_bmc_only_for_stale_leases() {
        let c = check(json!({"kind": "power_off"}));
        let n = node();
        let off = PowerSeen::Off("redfish".into());
        let e = |stale, p: Option<&PowerSeen>| evaluate(&c, &n, None, stale, p).unwrap();
        assert_eq!(e(false, Some(&off)).truth, Truth::False);
        assert_eq!(e(true, Some(&off)).truth, Truth::True);
        assert!(e(true, Some(&off)).powered_off);
        assert_eq!(e(true, Some(&PowerSeen::On)).truth, Truth::False);
        assert_eq!(e(true, Some(&PowerSeen::Reading)).truth, Truth::Unknown);
        assert_eq!(
            e(
                true,
                Some(&PowerSeen::Unknown("no power fencing configured".into()))
            )
            .truth,
            Truth::Unknown
        );
        assert_eq!(e(true, None).truth, Truth::Unknown);
        assert_eq!(
            e(true, Some(&off)).leaves[0].1,
            "power_off: power: off (BMC — redfish)"
        );
    }

    /// 하드웨어 잎: 노드 레코드의 요약(오래된 리스·요약 없음은 모름)
    #[test]
    fn hardware_leaves_read_the_node_record() {
        let c = check(
            json!({"kind": "all", "of": [{"kind": "hardware", "component": "psu_redundancy"}, {"kind": "link", "iface": "bond0"}]}),
        );
        let mut n = node();
        let r = parts(&[CheckState::Failing], 7);
        assert_eq!(
            evaluate(&c, &n, Some(&r), false, None).unwrap().truth,
            Truth::Unknown
        );
        n.status.hardware = Some(HardwareStatus {
            psu_redundancy: Some(Redundancy::Lost),
            components: vec![Component {
                kind: ComponentKind::Psu,
                id: "PSU2".into(),
                health: Health::Critical,
                reason: Some("no input".into()),
                source: SourceKind::Redfish,
                wear_percent: None,
            }],
            ..Default::default()
        });
        let e = evaluate(&c, &n, Some(&r), false, None).unwrap();
        assert_eq!(e.truth, Truth::True);
        assert_eq!(
            e.leaves[0].1,
            "hardware(psu_redundancy): PSU redundancy lost (0 of 1 PSUs ok): PSU2: no input"
        );
        assert_eq!(
            evaluate(&c, &n, Some(&r), true, None).unwrap().truth,
            Truth::Unknown
        );
        n.status.hardware = Some(HardwareStatus::default());
        assert_eq!(
            evaluate(&c, &n, Some(&r), false, None).unwrap().truth,
            Truth::False
        );
    }

    #[test]
    fn stale_after_two_missed_renewals() {
        let mut n = node();
        n.status.ha = Some(NodeHa {
            fencing: orbivisor_types::node::Fencing::Watchdog,
            recover_after_secs: 60,
            fence_after_secs: Some(10),
        });
        assert_eq!(stale_after(&n), Duration::from_millis(2500));
        n.status.ha.as_mut().unwrap().fence_after_secs = Some(60);
        assert_eq!(stale_after(&n), Duration::from_secs(5));
    }
}
