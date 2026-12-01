//! 계획 82 §5.3: 식 언어의 정한 꼴 표(`tests/fixtures/rule-expr.json` — 웹 출력기와 같이 쓴다)와 무작위 트리 왕복.

use orbivisor_types::alert::expr::{parse, print};
use orbivisor_types::alert::{
    AlertCondition, AlertOp, AlertRuleSpec, HwLevel, LinkRole, NodeAlertMetric, Term, TermOn,
    VmAlertMetric,
};
use orbivisor_types::hardware::ComponentKind;

fn cases() -> Vec<(String, serde_json::Value)> {
    let text = include_str!("fixtures/rule-expr.json");
    let doc: serde_json::Value = serde_json::from_str(text).unwrap();
    doc["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["expr"].as_str().unwrap().to_string(), c["term"].clone()))
        .collect()
}

/// 표의 항마다: 출력기가 그 글을 내고, 파서가 그 글을 같은 항으로 읽고, 규칙으로 검증을 지난다.
#[test]
fn fixture_table_round_trips() {
    let cases = cases();
    assert!(cases.len() >= 15);
    for (expr, json) in cases {
        let term: Term =
            serde_json::from_value(json.clone()).unwrap_or_else(|e| panic!("{expr}: {e}"));
        assert_eq!(print(&term), expr);
        assert_eq!(parse(&expr).unwrap(), term, "{expr}");
        // JSON도 그대로 돌아온다(수는 값으로 견준다).
        let back = serde_json::to_value(&term).unwrap();
        let back: Term = serde_json::from_value(back).unwrap();
        assert_eq!(back, term);
        let spec = AlertRuleSpec {
            enabled: true,
            condition: term.condition.clone(),
            for_secs: term.for_secs,
            severity: orbivisor_types::alert::Severity::Warning,
            targets: vec![],
            repeat_secs: orbivisor_types::alert::DEFAULT_REPEAT_SECS,
            send_resolved: true,
            nodes: vec![],
            vms: vec![],
        };
        spec.validate().unwrap_or_else(|e| panic!("{expr}: {e}"));
        assert_eq!(
            orbivisor_types::alert::expr::print_rule(&spec.condition, spec.for_secs),
            expr
        );
    }
}

/// 씨앗을 고정한 xorshift(새 의존성 없이)
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn leaf(r: &mut Rng) -> Term {
    let value = r.below(2000) as f64 / 2.0;
    let op = if r.below(2) == 0 {
        AlertOp::Gt
    } else {
        AlertOp::Lt
    };
    let level = |r: &mut Rng| {
        if r.below(2) == 0 {
            HwLevel::Warning
        } else {
            HwLevel::Critical
        }
    };
    let mut t = Term::new(match r.below(12) {
        0 => AlertCondition::NodeMetric {
            metric: [
                NodeAlertMetric::Cpu,
                NodeAlertMetric::NetRx,
                NodeAlertMetric::FsPercent,
                NodeAlertMetric::TempMax,
                NodeAlertMetric::NetErrors,
            ][r.below(5) as usize],
            op,
            value,
        },
        1 => AlertCondition::VmMetric {
            metric: [VmAlertMetric::MemRss, VmAlertMetric::DiskReadIops][r.below(2) as usize],
            op,
            value,
        },
        2 => AlertCondition::PoolUsage { percent: value },
        3 => AlertCondition::NodeLinkDown {
            ports: [None, Some("eno*".to_string()), Some("bond0".to_string())][r.below(3) as usize]
                .clone(),
            role: if r.below(2) == 0 {
                LinkRole::Any
            } else {
                LinkRole::Uplink
            },
            speed_drop: r.below(2) == 0,
        },
        4 => AlertCondition::TaskFailed {
            ops: (0..r.below(3)).map(|i| format!("op-{i}")).collect(),
        },
        5 => AlertCondition::CertificateExpiring {
            days: r.below(365) as u16 + 1,
        },
        6 => AlertCondition::NodeOffline,
        8 => AlertCondition::HwDiskFailing {
            level: level(r),
            wear_percent: r.below(100) as u8 + 1,
        },
        9 => AlertCondition::HwSensor {
            kinds: [
                vec![],
                vec![ComponentKind::Voltage],
                vec![ComponentKind::Chassis, ComponentKind::Other],
            ][r.below(3) as usize]
                .clone(),
            level: level(r),
        },
        10 => AlertCondition::HwEvent { level: level(r) },
        11 => [
            AlertCondition::HwPsuFailed,
            AlertCondition::HwPsuRedundancyLost,
            AlertCondition::HwMemoryErrors {
                corrected_per_hour: r.below(100) as u32,
            },
        ][r.below(3) as usize]
            .clone(),
        _ => AlertCondition::BondDegraded,
    });
    if t.condition.is_event() {
        if r.below(2) == 0 {
            t.within_secs = Some(r.below(3600) as u32 + 1);
        }
    } else if r.below(3) == 0 {
        t.for_secs = r.below(86_400) as u32 + 1;
    }
    if (matches!(
        t.condition,
        AlertCondition::NodeMetric { .. } | AlertCondition::NodeLinkDown { .. }
    ) || t.condition.is_hw())
        && r.below(4) == 0
    {
        t.on = TermOn::Host;
    }
    t
}

/// 정한 꼴의 무작위 트리: 같은 종류 묶음은 지속 시간이 있을 때만 겹치고, not 아래 not은 없다.
fn tree(r: &mut Rng, depth: u32, parent: Option<&'static str>) -> Term {
    if depth == 0 || r.below(3) == 0 {
        return leaf(r);
    }
    let for_secs = if r.below(4) == 0 {
        r.below(7200) as u32 + 1
    } else {
        0
    };
    match r.below(3) {
        0 if parent != Some("not") => {
            let mut t = Term::new(AlertCondition::Not {
                of: vec![tree(r, depth - 1, Some("not"))],
            });
            t.for_secs = for_secs;
            t
        }
        k => {
            let all = k == 1;
            let kind = if all { "all" } else { "any" };
            let for_secs = if parent == Some(kind) && for_secs == 0 {
                60
            } else {
                for_secs
            };
            let of = (0..r.below(3) + 2)
                .map(|_| tree(r, depth - 1, Some(kind)))
                .collect();
            let mut t = Term::new(if all {
                AlertCondition::All { of }
            } else {
                AlertCondition::Any { of }
            });
            t.for_secs = for_secs;
            t
        }
    }
}

/// 무작위 트리 1000개: 출력 → 파싱이 같은 항, 다시 찍어도 같은 글
#[test]
fn random_trees_round_trip() {
    let mut r = Rng(0x82_2026_1201);
    for i in 0..1000 {
        let t = tree(&mut r, 3, None);
        let text = print(&t);
        let back = parse(&text).unwrap_or_else(|e| panic!("#{i} {text}: {e}"));
        assert_eq!(back, t, "#{i} {text}");
        assert_eq!(print(&back), text);
    }
}
