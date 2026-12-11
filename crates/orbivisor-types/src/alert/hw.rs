//! 하드웨어 경보 조건(`hw_*`, 계획 82 §7.4)의 순수 판정. 노드 레코드의 하드웨어 요약(`NodeStatus.hardware` — 바뀔 때만 쓰는
//! 건강 단계)만 보므로 노드(자기 레코드)·리더 어느 쪽에서나 같은 답이다(평가 자리 `either`). 하나짜리 규칙은 발견마다
//! (부품마다) 경보 하나, 트리 안에서는 "하나라도 있으면 참"이다.

use super::{AlertCondition, HwLevel};
use crate::hardware::{ComponentKind, HardwareStatus, Health, Redundancy};
use crate::node::Node;

/// `hw_sensor`의 `kinds`가 비었을 때 보는 부품 종류(다른 `hw_*` 조건이 보지 않는 것)
pub const DEFAULT_SENSOR_KINDS: [ComponentKind; 4] = [
    ComponentKind::Voltage,
    ComponentKind::Processor,
    ComponentKind::Chassis,
    ComponentKind::Other,
];

/// 발견 하나: 부품(노드 전체의 것이면 없음)과 알림에 싣는 설명
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HwFinding {
    pub component: Option<String>,
    pub detail: String,
}

/// 노드의 하드웨어 요약을 믿을 수 있으면 그것. 오프라인·유지 보수 노드의 요약은 낡았고, 요약이 없는 노드(옛 노드·위트니스·
/// macOS·아직 읽지 않음)는 모른다.
pub fn status(node: &Node) -> Option<&HardwareStatus> {
    if !node.status.online || node.spec.maintenance {
        return None;
    }
    node.status.hardware.as_ref()
}

/// 상태 조건(`hw_*`, `hw_event` 빼고)의 발견. 모르면 None, 거짓이면 빈 목록이다. 하드웨어 조건이 아니면 None.
/// 같은 부품(노드 전체 포함)의 발견은 하나로 합친다(리뷰 2 — 경보 대상 키가 겹치면 엔진이 틱마다 새 경보로 본다).
pub fn findings(c: &AlertCondition, node: &Node) -> Option<Vec<HwFinding>> {
    raw_findings(c, node).map(merge)
}

/// 같은 `component`의 발견을 처음 자리에 하나로(설명은 `; `로 잇는다)
fn merge(found: Vec<HwFinding>) -> Vec<HwFinding> {
    let mut out: Vec<HwFinding> = Vec::with_capacity(found.len());
    for f in found {
        match out.iter_mut().find(|o| o.component == f.component) {
            Some(o) => {
                o.detail.push_str("; ");
                o.detail.push_str(&f.detail);
            }
            None => out.push(f),
        }
    }
    out
}

fn raw_findings(c: &AlertCondition, node: &Node) -> Option<Vec<HwFinding>> {
    let hw = status(node)?;
    let parts = |kinds: &[ComponentKind], level: HwLevel| -> Vec<HwFinding> {
        hw.components
            .iter()
            .filter(|p| kinds.contains(&p.kind) && level.met_by(p.health))
            .map(|p| HwFinding {
                component: Some(p.id.clone()),
                detail: part_text(&p.id, p.health, p.reason.as_deref()),
            })
            .collect()
    };
    Some(match c {
        AlertCondition::HwPsuRedundancyLost => {
            let psus: Vec<_> = hw
                .components
                .iter()
                .filter(|p| p.kind == ComponentKind::Psu)
                .collect();
            let ok = psus.iter().filter(|p| p.health == Health::Ok).count();
            let lost = hw.psu_redundancy == Some(Redundancy::Lost) || (psus.len() >= 2 && ok <= 1);
            if !lost {
                return Some(Vec::new());
            }
            let bad: Vec<String> = psus
                .iter()
                .filter(|p| p.health != Health::Ok)
                .map(|p| part_text(&p.id, p.health, p.reason.as_deref()))
                .collect();
            let mut detail = if psus.is_empty() {
                "PSU redundancy lost".to_string()
            } else {
                format!("PSU redundancy lost ({ok} of {} PSUs ok)", psus.len())
            };
            if !bad.is_empty() {
                detail.push_str(": ");
                detail.push_str(&bad.join(", "));
            }
            vec![HwFinding {
                component: None,
                detail,
            }]
        }
        AlertCondition::HwPsuFailed => parts(&[ComponentKind::Psu], HwLevel::Critical),
        AlertCondition::HwFanFailed => parts(&[ComponentKind::Fan], HwLevel::Critical),
        AlertCondition::HwTemperature { level } => parts(&[ComponentKind::Temperature], *level),
        AlertCondition::HwDiskFailing {
            level,
            wear_percent,
        } => hw
            .components
            .iter()
            .filter(|p| p.kind == ComponentKind::Disk)
            .filter_map(|p| {
                let worn = p.wear_percent.filter(|w| *w >= *wear_percent);
                if level.met_by(p.health) {
                    let mut detail = part_text(&p.id, p.health, p.reason.as_deref());
                    if let Some(w) = worn {
                        detail.push_str(&format!(", wear {w}%"));
                    }
                    Some(HwFinding {
                        component: Some(p.id.clone()),
                        detail,
                    })
                } else {
                    worn.map(|w| HwFinding {
                        component: Some(p.id.clone()),
                        detail: format!("{}: wear {w}%", p.id),
                    })
                }
            })
            .collect(),
        AlertCondition::HwMemoryErrors { corrected_per_hour } => {
            // 정정 불가 오류가 있는 모듈(EDAC가 그 DIMM을 위험으로 적음)
            let mut out = parts(&[ComponentKind::Memory], HwLevel::Critical);
            let mem = hw.memory.unwrap_or_default();
            if out.is_empty() && mem.uncorrected_total > 0 {
                out.push(HwFinding {
                    component: None,
                    detail: format!("{} uncorrected ECC errors", mem.uncorrected_total),
                });
            }
            if *corrected_per_hour > 0 && mem.corrected_1h >= u64::from(*corrected_per_hour) {
                out.push(HwFinding {
                    component: None,
                    detail: format!(
                        "{} corrected ECC errors in the last hour (limit {corrected_per_hour})",
                        mem.corrected_1h
                    ),
                });
            }
            out
        }
        AlertCondition::HwRaidDegraded => parts(&[ComponentKind::Raid], HwLevel::Warning),
        AlertCondition::HwBmcUnreachable => match &hw.bmc {
            Some(b) if !b.reachable => vec![HwFinding {
                component: None,
                detail: match &b.error {
                    Some(e) => format!("BMC unreachable: {e}"),
                    None => "BMC unreachable".into(),
                },
            }],
            _ => Vec::new(),
        },
        AlertCondition::HwSensor { kinds, level } => {
            if kinds.is_empty() {
                parts(&DEFAULT_SENSOR_KINDS, *level)
            } else {
                parts(kinds, *level)
            }
        }
        _ => return None,
    })
}

/// `hw_event`: 노드가 마지막으로 읽은 `level` 이상 하드웨어 이벤트의 때(ms)와 글. 모르면 None, 그런 이벤트가 없으면
/// `Some(None)`
pub fn last_event(level: HwLevel, node: &Node) -> Option<Option<(i64, String)>> {
    let hw = status(node)?;
    Some(
        hw.last_event
            .as_ref()
            .filter(|e| level.met_by(e.level))
            .map(|e| (e.at as i64 * 1000, e.text.clone())),
    )
}

/// 부품 한 줄: `PSU2: no input power`, 이유가 없으면 `PSU2 critical`
fn part_text(id: &str, health: Health, reason: Option<&str>) -> String {
    match reason {
        Some(r) if !r.is_empty() => format!("{id}: {r}"),
        _ => format!("{id} {}", health.as_str()),
    }
}

/// 트리 잎의 설명: 발견들을 한 줄로(`PSU2: no input power, PSU3 critical`)
pub fn join(found: &[HwFinding]) -> Option<String> {
    (!found.is_empty()).then(|| {
        found
            .iter()
            .map(|f| f.detail.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hardware::{BmcKind, BmcState, Component, HardwareEvent, MemoryErrors, SourceKind};
    use crate::node::{NodeSpec, NodeStatus};
    use crate::resource::Resource;

    fn part(kind: ComponentKind, id: &str, health: Health, reason: Option<&str>) -> Component {
        Component {
            kind,
            id: id.into(),
            health,
            reason: reason.map(str::to_string),
            source: SourceKind::Ipmi,
            wear_percent: None,
        }
    }

    fn node(hw: Option<HardwareStatus>) -> Node {
        let mut n: Node = Resource::new(
            "svc01",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "127.0.0.1:1".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        n.status = NodeStatus {
            online: true,
            hardware: hw,
            ..NodeStatus::default()
        };
        n
    }

    fn with(components: Vec<Component>) -> Node {
        node(Some(HardwareStatus {
            components,
            ..HardwareStatus::default()
        }))
    }

    fn ids(f: &[HwFinding]) -> Vec<Option<&str>> {
        f.iter().map(|f| f.component.as_deref()).collect()
    }

    /// 요약이 없거나 오프라인·유지 보수면 모름, 원천이 없는 노드(부품 없음)는 늘 거짓이다.
    #[test]
    fn unknown_without_a_fresh_summary_and_false_without_parts() {
        assert_eq!(findings(&AlertCondition::HwPsuFailed, &node(None)), None);
        let mut n = with(vec![part(
            ComponentKind::Psu,
            "PSU1",
            Health::Critical,
            None,
        )]);
        n.status.online = false;
        assert_eq!(findings(&AlertCondition::HwPsuFailed, &n), None);
        n.status.online = true;
        n.spec.maintenance = true;
        assert_eq!(findings(&AlertCondition::HwPsuFailed, &n), None);
        let empty = with(Vec::new());
        for c in [
            AlertCondition::HwPsuRedundancyLost,
            AlertCondition::HwPsuFailed,
            AlertCondition::HwFanFailed,
            AlertCondition::HwRaidDegraded,
            AlertCondition::HwBmcUnreachable,
            AlertCondition::HwMemoryErrors {
                corrected_per_hour: 0,
            },
        ] {
            assert_eq!(findings(&c, &empty), Some(Vec::new()), "{}", c.kind());
        }
        assert_eq!(findings(&AlertCondition::NodeOffline, &empty), None);
    }

    #[test]
    fn psu_redundancy_from_the_bmc_or_the_count() {
        let c = AlertCondition::HwPsuRedundancyLost;
        let two_ok = with(vec![
            part(ComponentKind::Psu, "PSU1", Health::Ok, None),
            part(ComponentKind::Psu, "PSU2", Health::Ok, None),
        ]);
        assert_eq!(findings(&c, &two_ok), Some(Vec::new()));
        let one_bad = with(vec![
            part(ComponentKind::Psu, "PSU1", Health::Ok, None),
            part(
                ComponentKind::Psu,
                "PSU2",
                Health::Critical,
                Some("no input power"),
            ),
        ]);
        let f = findings(&c, &one_bad).unwrap();
        assert_eq!(ids(&f), [None]);
        assert_eq!(
            f[0].detail,
            "PSU redundancy lost (1 of 2 PSUs ok): PSU2: no input power"
        );
        // 하나뿐인 PSU는 이중화가 없던 것 — BMC가 알릴 때만
        let single = with(vec![part(ComponentKind::Psu, "PSU1", Health::Ok, None)]);
        assert_eq!(findings(&c, &single), Some(Vec::new()));
        let mut bmc = single.clone();
        bmc.status.hardware.as_mut().unwrap().psu_redundancy = Some(Redundancy::Lost);
        assert_eq!(
            findings(&c, &bmc).unwrap()[0].detail,
            "PSU redundancy lost (1 of 1 PSUs ok)"
        );
        // 무시한 빈 슬롯(단계 ok)은 정상으로 센다.
        let ignored = with(vec![
            part(ComponentKind::Psu, "PSU1", Health::Ok, None),
            part(ComponentKind::Psu, "PSU3", Health::Ok, Some("ignored")),
        ]);
        assert_eq!(findings(&c, &ignored), Some(Vec::new()));
    }

    /// 부품마다 하나, 단계 문턱(`level`)을 따른다. 모름 단계는 넘지 않는다.
    #[test]
    fn parts_per_component_and_levels() {
        let n = with(vec![
            part(ComponentKind::Psu, "PSU2", Health::Critical, Some("absent")),
            part(ComponentKind::Fan, "Fan1", Health::Warning, Some("nc")),
            part(ComponentKind::Fan, "Fan3", Health::Critical, None),
            part(
                ComponentKind::Temperature,
                "CPU1",
                Health::Warning,
                Some("hot"),
            ),
            part(ComponentKind::Temperature, "CPU2", Health::Unknown, None),
            part(
                ComponentKind::Raid,
                "md0",
                Health::Warning,
                Some("degraded"),
            ),
            part(ComponentKind::Voltage, "12V", Health::Critical, None),
            part(ComponentKind::Chassis, "Intrusion", Health::Warning, None),
        ]);
        let f = findings(&AlertCondition::HwPsuFailed, &n).unwrap();
        assert_eq!(ids(&f), [Some("PSU2")]);
        assert_eq!(f[0].detail, "PSU2: absent");
        let f = findings(&AlertCondition::HwFanFailed, &n).unwrap();
        assert_eq!(ids(&f), [Some("Fan3")]);
        assert_eq!(f[0].detail, "Fan3 critical");
        let t = |level| AlertCondition::HwTemperature { level };
        assert!(findings(&t(HwLevel::Critical), &n).unwrap().is_empty());
        assert_eq!(
            ids(&findings(&t(HwLevel::Warning), &n).unwrap()),
            [Some("CPU1")]
        );
        assert_eq!(
            ids(&findings(&AlertCondition::HwRaidDegraded, &n).unwrap()),
            [Some("md0")]
        );
        let s = |kinds: Vec<ComponentKind>, level| AlertCondition::HwSensor { kinds, level };
        assert_eq!(
            ids(&findings(&s(vec![], HwLevel::Critical), &n).unwrap()),
            [Some("12V")]
        );
        assert_eq!(
            ids(&findings(&s(vec![], HwLevel::Warning), &n).unwrap()),
            [Some("12V"), Some("Intrusion")]
        );
        assert_eq!(
            ids(&findings(&s(vec![ComponentKind::Fan], HwLevel::Warning), &n).unwrap()),
            [Some("Fan1"), Some("Fan3")]
        );
    }

    #[test]
    fn disks_by_level_or_wear() {
        let mut worn = part(ComponentKind::Disk, "nvme0n1", Health::Ok, None);
        worn.wear_percent = Some(93);
        let mut failing = part(
            ComponentKind::Disk,
            "sda",
            Health::Critical,
            Some("SMART overall-health FAILED"),
        );
        failing.wear_percent = Some(95);
        let n = with(vec![
            worn,
            failing,
            part(
                ComponentKind::Disk,
                "sdb",
                Health::Warning,
                Some("reallocated sectors grew"),
            ),
        ]);
        let c = |level, wear_percent| AlertCondition::HwDiskFailing {
            level,
            wear_percent,
        };
        let f = findings(&c(HwLevel::Critical, 90), &n).unwrap();
        assert_eq!(ids(&f), [Some("nvme0n1"), Some("sda")]);
        assert_eq!(f[0].detail, "nvme0n1: wear 93%");
        assert_eq!(f[1].detail, "sda: SMART overall-health FAILED, wear 95%");
        let f = findings(&c(HwLevel::Warning, 100), &n).unwrap();
        assert_eq!(ids(&f), [Some("sda"), Some("sdb")]);
    }

    #[test]
    fn memory_errors_uncorrected_or_corrected_rate() {
        let mut n = with(vec![part(
            ComponentKind::Memory,
            "DIMM_A1",
            Health::Critical,
            Some("1 uncorrected errors"),
        )]);
        n.status.hardware.as_mut().unwrap().memory = Some(MemoryErrors {
            corrected_total: 40,
            uncorrected_total: 1,
            corrected_1h: 12,
        });
        let c = |corrected_per_hour| AlertCondition::HwMemoryErrors { corrected_per_hour };
        let f = findings(&c(10), &n).unwrap();
        assert_eq!(ids(&f), [Some("DIMM_A1"), None]);
        assert_eq!(
            f[1].detail,
            "12 corrected ECC errors in the last hour (limit 10)"
        );
        // 0이면 정정 불가만
        assert_eq!(ids(&findings(&c(0), &n).unwrap()), [Some("DIMM_A1")]);
        assert!(findings(&c(20), &n).unwrap().len() == 1);
        // 모듈 이름이 없는 정정 불가 오류(메모리 컨트롤러 수만)
        let mut mc = with(Vec::new());
        mc.status.hardware.as_mut().unwrap().memory = Some(MemoryErrors {
            corrected_total: 0,
            uncorrected_total: 2,
            corrected_1h: 0,
        });
        let f = findings(&c(0), &mc).unwrap();
        assert_eq!(f[0].detail, "2 uncorrected ECC errors");
        // 리뷰 2: 모듈 없는 정정 불가와 정정 오류 문턱이 함께면 노드 전체 발견 하나(대상 키가 겹치지 않게)
        mc.status.hardware.as_mut().unwrap().memory = Some(MemoryErrors {
            corrected_total: 30,
            uncorrected_total: 2,
            corrected_1h: 30,
        });
        let f = findings(&c(10), &mc).unwrap();
        assert_eq!(ids(&f), [None]);
        assert_eq!(
            f[0].detail,
            "2 uncorrected ECC errors; 30 corrected ECC errors in the last hour (limit 10)"
        );
    }

    #[test]
    fn bmc_and_events() {
        let mut n = with(Vec::new());
        let hw = n.status.hardware.as_mut().unwrap();
        hw.bmc = Some(BmcState {
            reachable: false,
            kind: BmcKind::Redfish,
            since: Some(1),
            error: Some("GET timed out".into()),
        });
        hw.last_event = Some(HardwareEvent {
            at: 1_700_000_000,
            level: Health::Warning,
            source: SourceKind::Redfish,
            text: "Fan 3 lower critical".into(),
        });
        let f = findings(&AlertCondition::HwBmcUnreachable, &n).unwrap();
        assert_eq!(f[0].detail, "BMC unreachable: GET timed out");
        assert_eq!(last_event(HwLevel::Critical, &n), Some(None));
        assert_eq!(
            last_event(HwLevel::Warning, &n),
            Some(Some((1_700_000_000_000, "Fan 3 lower critical".into())))
        );
        assert_eq!(last_event(HwLevel::Warning, &node(None)), None);
        assert_eq!(
            join(&findings(&AlertCondition::HwBmcUnreachable, &n).unwrap()).as_deref(),
            Some("BMC unreachable: GET timed out")
        );
    }
}
