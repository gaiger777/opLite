//! DPM 순수 판단 시험(계획 93-4): 설계 §10 규칙마다 거절 하나 이상과 지나는 경우, 비대칭 창, 내다보기, 한 번에 하나, 후보·깨우기
//! 차례, HA 신호로 여럿, 모드별 깨우기, 단계 옮김, WoL, 설정·spec 검사.

use std::cell::RefCell;
use std::collections::BTreeSet;

use serde_json::json;

use super::*;
use crate::node::InterfaceKind;

const NOW: u64 = 1_796_000_000;

fn id(n: u8) -> Uuid {
    Uuid::from_u128(u128::from(n))
}

fn verified() -> Option<WakeVerified> {
    Some(WakeVerified {
        method: WakeKind::Wol,
        at: NOW - 10 * DAY,
        secs: 120,
    })
}

/// 켜진 learner 노드 하나 — 끄기 규칙을 모두 지나는 모양(분마다 U 20 %, 60분 기록)
fn node(n: u8, name: &str) -> DpmNode {
    DpmNode {
        id: id(n),
        name: name.into(),
        power: Some(NodePowerSpec {
            wake: vec![WakeMethod::Wol {
                mac: format!("02:00:00:00:00:{n:02x}"),
                iface: None,
            }],
            ..NodePowerSpec::default()
        }),
        status: NodePowerStatus {
            wake_verified: verified(),
            ..NodePowerStatus::default()
        },
        u_minutes: vec![Some(20.0); 60],
        capacity_mib: 65_536,
        move_mib: 8_192,
        idle_w: Some(150.0),
        observed: Observed {
            online: true,
            ..Observed::default()
        },
        ..DpmNode::default()
    }
}

fn voter(n: u8, name: &str) -> DpmNode {
    DpmNode {
        voter: true,
        ..node(n, name)
    }
}

/// 투표 셋(v1 리더) + learner 셋(l4·l5·l6) — 켜진 노드 6, 최소 3·투표+1 = 4라 하나는 끌 수 있다.
fn cluster() -> Vec<DpmNode> {
    vec![
        DpmNode {
            leader: true,
            ..voter(1, "v1")
        },
        voter(2, "v2"),
        voter(3, "v3"),
        node(4, "l4"),
        node(5, "l5"),
        node(6, "l6"),
    ]
}

fn auto() -> DpmSettings {
    DpmSettings {
        mode: DpmMode::Auto,
        ..DpmSettings::default()
    }
}

fn history() -> Lookahead {
    Lookahead {
        yesterday: Some(25.0),
        last_week: Some(30.0),
    }
}

fn ok_off(node: Uuid) -> OffSim {
    OffSim {
        blocked: vec![],
        moves: 2,
        projected_u: vec![(node, 30.0)],
        readiness: ReadinessLevel::Ok,
        reserve_ok: true,
        admission_ok: true,
    }
}

fn ok_on(_: &[Uuid]) -> OnSim {
    OnSim {
        readiness: ReadinessLevel::Ok,
        reserve_ok: true,
    }
}

struct Case {
    settings: DpmSettings,
    nodes: Vec<DpmNode>,
    all_have_dpm: bool,
    upgrading: bool,
    joint: bool,
    readiness: Option<ReadinessLevel>,
    reserve_ok: bool,
    lookahead: Lookahead,
    shortfall: bool,
    timezone: &'static str,
    now: u64,
}

impl Default for Case {
    fn default() -> Self {
        Self {
            settings: auto(),
            nodes: cluster(),
            all_have_dpm: true,
            upgrading: false,
            joint: false,
            readiness: Some(ReadinessLevel::Ok),
            reserve_ok: true,
            lookahead: history(),
            shortfall: false,
            timezone: "UTC",
            now: NOW,
        }
    }
}

impl Case {
    fn node_mut(&mut self, name: &str) -> &mut DpmNode {
        self.nodes.iter_mut().find(|n| n.name == name).unwrap()
    }

    fn run_with(
        &self,
        off: &dyn Fn(Uuid) -> OffSim,
        on: &dyn Fn(&[Uuid]) -> OnSim,
    ) -> (DpmPlan, Vec<Uuid>) {
        let called = RefCell::new(Vec::new());
        let off_logged = |n: Uuid| {
            called.borrow_mut().push(n);
            off(n)
        };
        let inputs = DpmInputs {
            settings: &self.settings,
            now: self.now,
            timezone: self.timezone,
            nodes: &self.nodes,
            all_have_dpm: self.all_have_dpm,
            upgrading: self.upgrading,
            joint: self.joint,
            readiness: self.readiness,
            reserve_ok: self.reserve_ok,
            lookahead: self.lookahead,
            shortfall: self.shortfall,
            minute_secs: 60,
            simulate_off: &off_logged,
            simulate_on: on,
        };
        let plan = plan(&inputs);
        (plan, called.into_inner())
    }

    fn run(&self) -> DpmPlan {
        self.run_with(&ok_off, &ok_on).0
    }

    fn judge(&self, node: &str, asker: Asker) -> Result<OffPlan, Skip> {
        self.judge_with(node, asker, &ok_off)
    }

    fn judge_with(
        &self,
        node: &str,
        asker: Asker,
        off: &dyn Fn(Uuid) -> OffSim,
    ) -> Result<OffPlan, Skip> {
        let target = self.nodes.iter().find(|n| n.name == node).unwrap().id;
        let inputs = DpmInputs {
            settings: &self.settings,
            now: self.now,
            timezone: self.timezone,
            nodes: &self.nodes,
            all_have_dpm: self.all_have_dpm,
            upgrading: self.upgrading,
            joint: self.joint,
            readiness: self.readiness,
            reserve_ok: self.reserve_ok,
            lookahead: self.lookahead,
            shortfall: self.shortfall,
            minute_secs: 60,
            simulate_off: off,
            simulate_on: &ok_on,
        };
        judge_off(&inputs, target, asker)
    }

    /// 노드 하나의 첫 거절 코드(DPM 판단)
    fn refusal(&self, node: &str) -> Option<DpmRefusal> {
        self.judge(node, Asker::Dpm).err().map(|s| s.code)
    }
}

fn name_of(case: &Case, id: Uuid) -> &str {
    &case.nodes.iter().find(|n| n.id == id).unwrap().name
}

// ----- 끄기: 기본과 차례 -------------------------------------------------------------------------------------------

#[test]
fn an_idle_cluster_powers_off_one_learner() {
    let case = Case::default();
    let (plan, simulated) = case.run_with(&ok_off, &ok_on);
    let off = plan.off.expect("one node to power off");
    assert_eq!(
        name_of(&case, off.node),
        "l4",
        "same move size and W → name order"
    );
    assert_eq!(off.saved_w, Some(150.0));
    assert_eq!(off.readiness_after, ReadinessLevel::Ok);
    assert!(plan.wake.is_empty());
    assert_eq!(plan.hold, None);
    // 투표 멤버는 까닭과 함께 빠지고, 시뮬레이션은 첫 후보에만
    let codes: Vec<(String, DpmRefusal)> = plan
        .skipped
        .iter()
        .map(|s| (name_of(&case, s.node).to_string(), s.code))
        .collect();
    assert_eq!(
        codes,
        vec![
            ("v1".into(), DpmRefusal::Leader),
            ("v2".into(), DpmRefusal::Voter),
            ("v3".into(), DpmRefusal::Voter)
        ]
    );
    assert_eq!(simulated, vec![id(4)]);
}

#[test]
fn candidates_go_by_memory_to_move_then_idle_watts_then_name() {
    let mut case = Case::default();
    case.node_mut("l4").move_mib = 16_384;
    case.node_mut("l5").idle_w = Some(100.0);
    // l5·l6 같은 옮길 메모리, l6이 유휴 W가 커서 먼저
    assert_eq!(name_of(&case, case.run().off.unwrap().node), "l6");
    case.node_mut("l6").move_mib = 32_768;
    assert_eq!(name_of(&case, case.run().off.unwrap().node), "l5");
    // VIP를 든 노드는 다른 후보 뒤로
    case.node_mut("l5").vip = true;
    assert_eq!(name_of(&case, case.run().off.unwrap().node), "l4");
}

#[test]
fn a_failed_simulation_moves_on_to_the_next_candidate() {
    let case = Case::default();
    let off = |n: Uuid| {
        if n == id(4) {
            OffSim {
                blocked: vec!["db".into()],
                ..ok_off(n)
            }
        } else {
            ok_off(n)
        }
    };
    let (plan, simulated) = case.run_with(&off, &ok_on);
    assert_eq!(plan.off.unwrap().node, id(5));
    assert_eq!(simulated, vec![id(4), id(5)]);
    let l4 = plan.skipped.iter().find(|s| s.node == id(4)).unwrap();
    assert_eq!(l4.code, DpmRefusal::UnmovableVm);
    assert_eq!(l4.detail, "cannot move db");
}

#[test]
fn the_same_inputs_give_the_same_plan() {
    let mut case = Case::default();
    case.node_mut("l5").local_disk_vms = 1;
    let a = case.run();
    let b = case.run();
    assert_eq!(a, b);
    let mut shuffled = Case::default();
    shuffled.nodes.reverse();
    shuffled.node_mut("l5").local_disk_vms = 1;
    assert_eq!(shuffled.run(), a, "input order does not matter");
}

// ----- 설계 §10 규칙마다 ---------------------------------------------------------------------------------------------

/// 규칙 하나를 깨는 바꿈과 그 거절 코드. 표는 §10의 코드 모두를 덮는다(시험 `every_refusal_code_is_tested`).
type RuleCase = (DpmRefusal, Box<dyn Fn(&mut Case)>);
type SimCase = (DpmRefusal, Box<dyn Fn(Uuid) -> OffSim>);

fn rule_cases() -> Vec<RuleCase> {
    vec![
        (
            DpmRefusal::Voter,
            Box::new(|c| c.node_mut("l4").voter = true),
        ),
        (
            DpmRefusal::Leader,
            Box::new(|c| c.node_mut("l4").leader = true),
        ),
        (
            DpmRefusal::Witness,
            Box::new(|c| c.node_mut("l4").witness = true),
        ),
        (DpmRefusal::ClusterDegraded, Box::new(|c| c.joint = true)),
        (
            DpmRefusal::ClusterDegraded,
            Box::new(|c| c.node_mut("v2").observed.online = false),
        ),
        (
            DpmRefusal::ClusterDegraded,
            Box::new(|c| c.node_mut("l6").observed.online = false),
        ),
        (
            DpmRefusal::StandbyLearner,
            Box::new(|c| {
                c.node_mut("l5").voter = true;
                c.node_mut("l6").voter = true;
            }),
        ),
        (
            DpmRefusal::SdnCentral,
            Box::new(|c| c.node_mut("l4").sdn_central = true),
        ),
        (
            DpmRefusal::SdnGateway,
            Box::new(|c| c.node_mut("l4").sdn_gateway_spares = Some(1)),
        ),
        (DpmRefusal::Ceph, Box::new(|c| c.node_mut("l4").ceph = true)),
        (
            DpmRefusal::Excluded,
            Box::new(|c| c.node_mut("l4").power.as_mut().unwrap().dpm = DpmMembership::Exclude),
        ),
        (
            DpmRefusal::Maintenance,
            Box::new(|c| c.node_mut("l4").observed.maintenance = true),
        ),
        (DpmRefusal::Busy, Box::new(|c| c.node_mut("l4").busy = true)),
        (
            DpmRefusal::NoWake,
            Box::new(|c| c.node_mut("l4").power = None),
        ),
        (
            DpmRefusal::WakeUnverified,
            Box::new(|c| c.node_mut("l4").status.wake_verified = None),
        ),
        (
            DpmRefusal::BmcUnreachable,
            Box::new(|c| {
                let n = c.node_mut("l4");
                n.power.as_mut().unwrap().wake = vec![WakeMethod::Bmc];
                n.bmc_reachable = Some(false);
            }),
        ),
        (
            DpmRefusal::Hardware,
            Box::new(|c| c.node_mut("l4").hardware_critical = true),
        ),
        (
            DpmRefusal::WakeFailed,
            Box::new(|c| c.node_mut("l4").status.wake_failed_at = Some(NOW - 3600)),
        ),
        (
            DpmRefusal::LocalDisks,
            Box::new(|c| c.node_mut("l4").local_disk_vms = 2),
        ),
        (
            DpmRefusal::GpuVms,
            Box::new(|c| c.node_mut("l4").gpu_vms = 1),
        ),
        (
            DpmRefusal::ReplicaTarget,
            Box::new(|c| c.node_mut("l4").replica_target = true),
        ),
        (
            DpmRefusal::Backup,
            Box::new(|c| c.node_mut("l4").backup = true),
        ),
        (
            DpmRefusal::MinHosts,
            Box::new(|c| c.settings.min_on_hosts = 6),
        ),
        (
            DpmRefusal::Cooldown,
            Box::new(|c| {
                c.node_mut("l6").status.cycles = vec![PowerCycle {
                    off_at: NOW - 600,
                    on_at: Some(NOW - 300),
                    ..PowerCycle::default()
                }];
            }),
        ),
        (
            DpmRefusal::Cooldown,
            Box::new(|c| {
                c.node_mut("l4").status.cycles = vec![PowerCycle {
                    off_at: NOW - 5 * 3600,
                    on_at: Some(NOW - 1800),
                    ..PowerCycle::default()
                }];
            }),
        ),
        (
            DpmRefusal::Cooldown,
            Box::new(|c| {
                c.node_mut("l4").status.cycles = vec![
                    PowerCycle {
                        off_at: NOW - 20 * 3600,
                        on_at: Some(NOW - 18 * 3600),
                        ..PowerCycle::default()
                    },
                    PowerCycle {
                        off_at: NOW - 10 * 3600,
                        on_at: Some(NOW - 8 * 3600),
                        ..PowerCycle::default()
                    },
                ];
            }),
        ),
        (
            DpmRefusal::Window,
            Box::new(|c| {
                // NOW = 2026-11-30(월) 00:53:20 UTC — 월요일 밤 창 밖(그 새벽은 일요일 창의 꼬리)
                c.settings.windows = vec![DpmWindow {
                    days: vec![Weekday::Mon],
                    from: "20:00".into(),
                    until: "07:00".into(),
                }];
            }),
        ),
    ]
}

/// 시뮬레이션이 깨는 규칙(8·11)
fn simulated_cases() -> Vec<SimCase> {
    vec![
        (
            DpmRefusal::UnmovableVm,
            Box::new(|n| OffSim {
                blocked: vec!["pinned-db".into()],
                ..ok_off(n)
            }),
        ),
        (
            DpmRefusal::HaReadiness,
            Box::new(|n| OffSim {
                readiness: ReadinessLevel::Degraded,
                ..ok_off(n)
            }),
        ),
        (
            DpmRefusal::HaReserve,
            Box::new(|n| OffSim {
                reserve_ok: false,
                ..ok_off(n)
            }),
        ),
        (
            DpmRefusal::Overcommit,
            Box::new(|n| OffSim {
                admission_ok: false,
                ..ok_off(n)
            }),
        ),
        (
            DpmRefusal::Load,
            Box::new(|n| OffSim {
                projected_u: vec![(id(5), 75.0)],
                ..ok_off(n)
            }),
        ),
        (
            DpmRefusal::Load,
            Box::new(|n| OffSim {
                projected_u: vec![(id(5), 64.0), (id(6), 64.0)],
                ..ok_off(n)
            }),
        ),
    ]
}

#[test]
fn every_rule_refuses_with_its_code_and_passes_otherwise() {
    assert_eq!(Case::default().refusal("l4"), None, "the base case passes");
    for (code, change) in rule_cases() {
        let mut case = Case::default();
        change(&mut case);
        assert_eq!(case.refusal("l4"), Some(code), "{code:?}");
        // 계획도 같은 코드로 l4를 뺀다(규칙 2·12처럼 클러스터 전체면 모두)
        let plan = case.run();
        if let Some(s) = plan.skipped.iter().find(|s| s.node == id(4)) {
            assert_eq!(s.code, code, "plan {code:?}");
        } else {
            assert_ne!(plan.off.as_ref().map(|o| o.node), Some(id(4)), "{code:?}");
        }
    }
    for (code, sim) in simulated_cases() {
        let case = Case::default();
        let got = case.judge_with("l4", Asker::Dpm, &*sim).unwrap_err();
        assert_eq!(got.code, code, "{code:?}: {}", got.detail);
    }
}

#[test]
fn every_refusal_code_is_tested_and_maps_to_a_rule() {
    let tested: BTreeSet<DpmRefusal> = rule_cases()
        .into_iter()
        .map(|(c, _)| c)
        .chain(simulated_cases().into_iter().map(|(c, _)| c))
        .collect();
    let all: BTreeSet<DpmRefusal> = DpmRefusal::ALL.into_iter().collect();
    assert_eq!(tested, all, "설계 §10 표의 코드마다 시험 한 경우 이상");
    // 규칙 1~12 모두에 코드가 있다
    let rules: BTreeSet<u8> = DpmRefusal::ALL.iter().map(|c| c.rule()).collect();
    assert_eq!(rules, (1..=12).collect());
    for c in DpmRefusal::ALL {
        let text = serde_json::to_value(c).unwrap();
        assert_eq!(text, json!(c.as_str()));
        assert_eq!(c.needs_simulation(), matches!(c.rule(), 8 | 11));
    }
}

#[test]
fn rules_pass_at_their_edges() {
    // 게이트웨이 둘이 남으면 됨, BMC 닿음을 모르면 됨, 하루 지난 깨우기 실패는 됨, 하루 한 번은 됨
    let mut case = Case::default();
    case.node_mut("l4").sdn_gateway_spares = Some(2);
    case.node_mut("l4").status.wake_failed_at = Some(NOW - DAY);
    case.node_mut("l4").status.cycles = vec![PowerCycle {
        off_at: NOW - 20 * 3600,
        on_at: Some(NOW - 18 * 3600),
        ..PowerCycle::default()
    }];
    assert_eq!(case.refusal("l4"), None);
    case.node_mut("l4").power.as_mut().unwrap().wake = vec![WakeMethod::Bmc];
    assert_eq!(case.refusal("l4"), None);
    // 대기 learner: 다른 비투표 노드 하나면 됨
    let mut case = Case::default();
    case.node_mut("l6").voter = true;
    assert_eq!(case.refusal("l4"), None);
    // 전원 관리가 켠 유지보수(evacuating에서 되돌아온 것)는 사람 유지보수가 아님
    let mut case = Case::default();
    case.node_mut("l4").observed.maintenance = true;
    case.node_mut("l4").status.maintenance_by_power = true;
    assert_eq!(case.refusal("l4"), None);
}

#[test]
fn recommend_shows_an_untested_wake_as_a_note_not_a_refusal() {
    let mut case = Case {
        settings: DpmSettings {
            mode: DpmMode::Recommend,
            ..DpmSettings::default()
        },
        ..Case::default()
    };
    for n in &mut case.nodes {
        n.status.wake_verified = None;
    }
    let off = case.run().off.unwrap();
    assert!(off.reasons.iter().any(|r| r.contains("not been tested")));
}

#[test]
fn manual_standby_skips_the_wake_test_and_optionally_the_limits() {
    let mut case = Case::default();
    case.node_mut("l4").status.wake_verified = None;
    case.settings.min_on_hosts = 6;
    let manual = Asker::Manual {
        ignore_limits: false,
    };
    assert_eq!(
        case.judge("l4", manual).unwrap_err().code,
        DpmRefusal::MinHosts
    );
    assert!(
        case.judge(
            "l4",
            Asker::Manual {
                ignore_limits: true
            }
        )
        .is_ok()
    );
    // 그 밖의 규칙은 넘지 못한다(force 없음)
    case.node_mut("l4").local_disk_vms = 1;
    assert_eq!(
        case.judge(
            "l4",
            Asker::Manual {
                ignore_limits: true
            }
        )
        .unwrap_err()
        .code,
        DpmRefusal::LocalDisks
    );
    // 투표 멤버·리더는 어떤 길로도 아님
    for name in ["v1", "v2"] {
        let code = case
            .judge(
                name,
                Asker::Manual {
                    ignore_limits: true,
                },
            )
            .unwrap_err()
            .code;
        assert_eq!(code.rule(), 1);
    }
}

#[test]
fn manual_standby_is_one_node_at_a_time() {
    let mut case = Case::default();
    case.node_mut("l5").status.phase = PowerPhase::Evacuating;
    case.node_mut("l5").observed.maintenance = true;
    let err = case
        .judge(
            "l4",
            Asker::Manual {
                ignore_limits: true,
            },
        )
        .unwrap_err();
    assert_eq!(err.code, DpmRefusal::Busy);
    assert!(err.detail.contains("l5 is evacuating"), "{}", err.detail);
    // 이미 대기인 노드
    let mut case = Case::default();
    case.node_mut("l4").status.phase = PowerPhase::Standby;
    case.node_mut("l4").observed.online = false;
    assert_eq!(
        case.judge(
            "l4",
            Asker::Manual {
                ignore_limits: true
            }
        )
        .unwrap_err()
        .detail,
        "the node is standby"
    );
}

#[test]
fn a_not_ok_readiness_now_refuses_before_simulating() {
    let case = Case {
        readiness: Some(ReadinessLevel::Degraded),
        ..Case::default()
    };
    let calls = RefCell::new(0);
    let off = |n: Uuid| {
        *calls.borrow_mut() += 1;
        ok_off(n)
    };
    assert_eq!(
        case.judge_with("l4", Asker::Dpm, &off).unwrap_err().code,
        DpmRefusal::HaReadiness
    );
    assert_eq!(*calls.borrow(), 0);
}

// ----- 창·내다보기·멈춤 ---------------------------------------------------------------------------------------------

#[test]
fn powering_off_needs_the_whole_off_window_below_low() {
    let mut case = Case::default();
    // 39분만 낮음 아래(40분 전에 50 %)
    let mut u = vec![Some(20.0); 60];
    u[60 - 40] = Some(50.0);
    case.node_mut("l5").u_minutes = u;
    assert_eq!(case.run().hold, Some(OffHold::NotIdle));
    // 41분 전의 높은 값은 창 밖
    let mut u = vec![Some(20.0); 60];
    u[60 - 41] = Some(50.0);
    case.node_mut("l5").u_minutes = u;
    assert!(case.run().off.is_some());
    // 모르는 분이 있으면 끄지 않음, 기록이 창보다 짧아도
    case.node_mut("l5").u_minutes = vec![Some(20.0); 39];
    assert_eq!(case.run().hold, Some(OffHold::NotIdle));
    let mut u = vec![Some(20.0); 60];
    u[59] = None;
    case.node_mut("l5").u_minutes = u;
    assert_eq!(case.run().hold, Some(OffHold::NotIdle));
}

#[test]
fn waking_for_load_needs_only_the_short_on_window() {
    let mut case = Case::default();
    case.node_mut("l4").status.phase = PowerPhase::Standby;
    case.node_mut("l4").observed.online = false;
    // 4분 높음 → 아직, 5분 높음 → 깨움
    let mut u = vec![Some(20.0); 60];
    for v in &mut u[56..] {
        *v = Some(90.0);
    }
    case.node_mut("l5").u_minutes = u.clone();
    assert!(case.run().wake.is_empty());
    u[55] = Some(90.0);
    case.node_mut("l5").u_minutes = u;
    let plan = case.run();
    assert_eq!(
        plan.wake,
        vec![WakePlan {
            node: id(4),
            reason: WakeReason::Load,
            method: WakeKind::Wol,
            auto: true
        }]
    );
    assert_eq!(plan.off, None);
    assert_eq!(plan.hold, Some(OffHold::Waking));
}

#[test]
fn the_cluster_average_above_the_middle_also_wakes() {
    let mut case = Case::default();
    case.node_mut("l4").status.phase = PowerPhase::Standby;
    case.node_mut("l4").observed.online = false;
    // 모두 70 % (가운데 63 위, 높음 81 아래)
    for n in &mut case.nodes {
        n.u_minutes = vec![Some(70.0); 60];
    }
    assert_eq!(case.run().wake[0].reason, WakeReason::Load);
}

#[test]
fn lookahead_blocks_power_off_and_wakes_ahead_of_load() {
    let mut case = Case {
        lookahead: Lookahead {
            yesterday: Some(20.0),
            last_week: Some(55.0),
        },
        ..Case::default()
    };
    assert_eq!(case.run().hold, Some(OffHold::Lookahead));
    // 기록이 없으면 끄지 않음 — require_history를 끄면 됨
    case.lookahead = Lookahead {
        yesterday: Some(20.0),
        last_week: None,
    };
    assert_eq!(case.run().hold, Some(OffHold::NoHistory));
    case.settings.require_history = false;
    assert!(case.run().off.is_some());
    case.lookahead = Lookahead::default();
    assert!(case.run().off.is_some());
    // 내다보기가 높음 위 → 대기 노드 하나 깨움
    case.node_mut("l4").status.phase = PowerPhase::Standby;
    case.node_mut("l4").observed.online = false;
    case.lookahead.yesterday = Some(85.0);
    let plan = case.run();
    assert_eq!(plan.wake.len(), 1);
    assert_eq!(plan.wake[0].reason, WakeReason::Lookahead);
}

#[test]
fn only_one_node_changes_at_a_time() {
    for phase in [PowerPhase::Evacuating, PowerPhase::PoweringOff] {
        let mut case = Case::default();
        let n = case.node_mut("l6");
        n.status.phase = phase;
        n.status.since = NOW - 60;
        n.observed.maintenance = true;
        n.observed.online = true;
        n.observed.task = TaskSeen::Running;
        let plan = case.run();
        assert_eq!(plan.off, None, "{phase:?}");
        assert_eq!(plan.hold, Some(OffHold::InTransition));
    }
    // 깨우는 중이면 부하 깨우기도 더하지 않음
    let mut case = Case::default();
    for (name, phase) in [("l5", PowerPhase::Waking), ("l6", PowerPhase::Standby)] {
        let n = case.node_mut(name);
        n.status.phase = phase;
        n.status.since = NOW - 60;
        n.observed.online = false;
        n.observed.wake_kinds = vec![WakeKind::Wol];
    }
    case.shortfall = true;
    let plan = case.run();
    assert!(plan.wake.is_empty());
    assert_eq!(plan.hold, Some(OffHold::InTransition));
}

#[test]
fn mixed_versions_and_upgrades_stop_power_off_but_not_waking() {
    let mut case = Case {
        all_have_dpm: false,
        ..Case::default()
    };
    assert_eq!(case.run().hold, Some(OffHold::MixedVersions));
    case.all_have_dpm = true;
    case.upgrading = true;
    let plan = case.run();
    assert_eq!((plan.off, plan.hold), (None, Some(OffHold::Upgrading)));
    // 대기 노드가 있으면 깨우기는 함
    case.node_mut("l4").status.phase = PowerPhase::Standby;
    case.node_mut("l4").observed.online = false;
    case.shortfall = true;
    assert_eq!(case.run().wake[0].reason, WakeReason::Shortfall);
}

#[test]
fn the_window_follows_the_time_zone_and_crosses_midnight() {
    let night = vec![DpmWindow {
        days: vec![Weekday::Mon],
        from: "20:00".into(),
        until: "07:00".into(),
    }];
    // NOW = 2026-11-30 00:53:20 UTC(월) = 09:53:20 서울(월)
    assert!(
        !in_windows(&night, "UTC", NOW),
        "Monday small hours belong to Sunday's window"
    );
    assert!(!in_windows(&night, "Asia/Seoul", NOW));
    assert!(in_windows(&night, "Asia/Seoul", NOW + 11 * 3600)); // 월 20:53 서울
    assert!(in_windows(&night, "Asia/Seoul", NOW + 21 * 3600)); // 화 06:53 — 월 창의 꼬리
    assert!(!in_windows(&night, "Asia/Seoul", NOW + 22 * 3600)); // 화 07:53
    assert!(!in_windows(&night, "Asia/Seoul", NOW - 4 * 3600)); // 월 05:53 — 일요일 창이 없음
    assert!(in_windows(&[], "UTC", NOW));
    let all_day = vec![DpmWindow {
        days: vec![Weekday::Mon],
        from: "00:00".into(),
        until: "24:00".into(),
    }];
    assert!(in_windows(&all_day, "UTC", NOW));
    assert!(!in_windows(&all_day, "UTC", NOW + DAY));
    // 모르는 시간대는 UTC
    assert_eq!(
        in_windows(&night, "Mars/Base", NOW),
        in_windows(&night, "UTC", NOW)
    );
}

// ----- 깨우기 --------------------------------------------------------------------------------------------------------

/// l4·l5·l6이 대기, 투표 셋만 켜짐(최소 노드 규칙과 상관없이 깨우기만 본다)
fn standby_three() -> Case {
    let mut case = Case::default();
    for name in ["l4", "l5", "l6"] {
        let n = case.node_mut(name);
        n.status.phase = PowerPhase::Standby;
        n.observed.online = false;
    }
    case
}

#[test]
fn wake_order_is_verified_then_capacity_then_idle_watts_then_name() {
    let mut case = standby_three();
    case.shortfall = true;
    assert_eq!(case.run().wake[0].node, id(4));
    case.node_mut("l4").status.wake_verified = None;
    assert_eq!(case.run().wake[0].node, id(5));
    case.node_mut("l6").capacity_mib = 131_072;
    case.node_mut("l4").capacity_mib = 262_144;
    assert_eq!(case.run().wake[0].node, id(6), "verified before capacity");
    case.node_mut("l6").capacity_mib = 65_536;
    case.node_mut("l5").idle_w = Some(200.0);
    assert_eq!(case.run().wake[0].node, id(6), "lower idle W first");
    // 깨우기 실패·방법 없음 노드는 고르지 않음
    case.node_mut("l6").status.phase = PowerPhase::WakeFailed;
    case.node_mut("l5").power = None;
    assert_eq!(case.run().wake[0].node, id(4));
}

/// 계획 94-5: GPU 자리를 기다리는 HA VM의 풀 장치를 가진 대기 노드를 깨운다(차례가 앞선 다른 노드보다 먼저, `recommend`에서도
/// 스스로). 그런 노드가 없으면 이 까닭으로 깨우지 않는다.
#[test]
fn a_vm_waiting_for_gpus_wakes_the_standby_node_with_that_pool() {
    let mut case = standby_three();
    case.node_mut("l6").gpu_wanted = true;
    let plan = case.run();
    let woken: Vec<(Uuid, WakeReason, bool)> = plan
        .wake
        .iter()
        .map(|w| (w.node, w.reason, w.auto))
        .collect();
    assert_eq!(woken, vec![(id(6), WakeReason::InsufficientGpu, true)]);
    case.settings.mode = DpmMode::Recommend;
    assert!(case.run().wake[0].auto);
    case.node_mut("l6").gpu_wanted = false;
    assert!(case.run().wake.is_empty());
}

#[test]
fn an_ha_signal_wakes_nodes_until_readiness_is_ok() {
    let mut case = standby_three();
    case.readiness = Some(ReadinessLevel::Insufficient);
    let on = |ids: &[Uuid]| OnSim {
        readiness: if ids.len() >= 2 {
            ReadinessLevel::Ok
        } else {
            ReadinessLevel::Insufficient
        },
        reserve_ok: true,
    };
    let (plan, _) = case.run_with(&ok_off, &on);
    let woken: Vec<(Uuid, WakeReason)> = plan.wake.iter().map(|w| (w.node, w.reason)).collect();
    assert_eq!(
        woken,
        vec![
            (id(4), WakeReason::HaReadiness),
            (id(5), WakeReason::HaReadiness)
        ]
    );
    // reserve만 깨져도 같음, 모두 깨워도 모자라면 있는 만큼
    case.readiness = Some(ReadinessLevel::Ok);
    case.reserve_ok = false;
    let never = |_: &[Uuid]| OnSim {
        readiness: ReadinessLevel::Ok,
        reserve_ok: false,
    };
    assert_eq!(case.run_with(&ok_off, &never).0.wake.len(), 3);
}

#[test]
fn a_node_failure_wakes_at_least_one() {
    let mut case = standby_three();
    case.node_mut("v3").observed.online = false;
    let plan = case.run();
    assert_eq!(plan.wake.len(), 1);
    assert_eq!(plan.wake[0].reason, WakeReason::NodeFailure);
    assert!(plan.wake[0].auto);
    assert_eq!(plan.off, None);
}

#[test]
fn recommend_wakes_on_its_own_only_for_safety() {
    let mut case = standby_three();
    case.settings.mode = DpmMode::Recommend;
    case.shortfall = true;
    assert!(
        !case.run().wake[0].auto,
        "load-type wakes are recommendations"
    );
    case.readiness = Some(ReadinessLevel::Degraded);
    let one = |ids: &[Uuid]| OnSim {
        readiness: if ids.is_empty() {
            ReadinessLevel::Degraded
        } else {
            ReadinessLevel::Ok
        },
        reserve_ok: true,
    };
    let plan = case.run_with(&ok_off, &one).0;
    assert_eq!(plan.wake.len(), 1);
    assert!(plan.wake[0].auto, "HA wakes are automatic");
    case.settings.auto_wake_for_ha = false;
    assert!(!case.run_with(&ok_off, &one).0.wake[0].auto);
    // 빼기로 바꾼 노드는 깨움
    case.readiness = Some(ReadinessLevel::Ok);
    case.shortfall = false;
    case.node_mut("l6").power.as_mut().unwrap().dpm = DpmMembership::Exclude;
    let plan = case.run();
    assert_eq!(plan.wake.len(), 1);
    assert_eq!(
        (plan.wake[0].node, plan.wake[0].reason),
        (id(6), WakeReason::Excluded)
    );
    assert!(plan.wake[0].auto);
}

#[test]
fn mode_off_wakes_every_standby_node() {
    let mut case = standby_three();
    case.settings.mode = DpmMode::Off;
    case.node_mut("l5").power.as_mut().unwrap().wake = vec![WakeMethod::Bmc];
    let plan = case.run();
    let woken: Vec<(Uuid, WakeKind)> = plan.wake.iter().map(|w| (w.node, w.method)).collect();
    assert_eq!(
        woken,
        vec![
            (id(4), WakeKind::Wol),
            (id(5), WakeKind::Bmc),
            (id(6), WakeKind::Wol)
        ]
    );
    assert!(
        plan.wake
            .iter()
            .all(|w| w.auto && w.reason == WakeReason::ModeOff)
    );
    assert_eq!(plan.hold, Some(OffHold::ModeOff));
    // 손으로 넣은 대기(수동·깨우기 시험)는 깨우지 않는다(DPM을 켜지 않은 클러스터의 `node standby`).
    case.node_mut("l5").status.by = Some(PowerBy::Manual);
    let woken: Vec<Uuid> = case.run().wake.iter().map(|w| w.node).collect();
    assert_eq!(woken, vec![id(4), id(6)]);
    // 끌 노드가 있어도 끄지 않음
    let case = Case {
        settings: DpmSettings::default(),
        ..Case::default()
    };
    let plan = case.run();
    assert_eq!((plan.off, plan.hold), (None, Some(OffHold::ModeOff)));
}

// ----- 단계 옮김 -----------------------------------------------------------------------------------------------------

fn status(phase: PowerPhase, since: u64) -> NodePowerStatus {
    NodePowerStatus {
        phase,
        since,
        by: Some(PowerBy::Dpm),
        task: Some(id(99)),
        maintenance_by_power: true,
        ..NodePowerStatus::default()
    }
}

fn seen(online: bool, task: TaskSeen) -> Observed {
    Observed {
        online,
        maintenance: true,
        task,
        vms: 0,
        bmc_power: None,
        wake_kinds: vec![WakeKind::Wol, WakeKind::Bmc],
    }
}

#[test]
fn advance_table() {
    let t0 = NOW - 60;
    let ev = status(PowerPhase::Evacuating, t0);
    // 비우기 도는 중 → 그대로, 성공 + VM 0 → powering_off, 성공인데 VM 남음 → 그대로
    assert_eq!(advance(&ev, &seen(true, TaskSeen::Running), NOW), None);
    let next = advance(&ev, &seen(true, TaskSeen::Succeeded), NOW).unwrap();
    assert_eq!(
        (next.phase, next.since, next.task),
        (PowerPhase::PoweringOff, NOW, None)
    );
    assert!(next.maintenance_by_power);
    let left = Observed {
        vms: 1,
        ..seen(true, TaskSeen::Succeeded)
    };
    assert_eq!(advance(&ev, &left, NOW), None);
    // 비우기 실패 → active(되돌림), 손으로 유지보수를 끔 → active
    let next = advance(
        &ev,
        &seen(true, TaskSeen::Failed("1 VM(s) were not moved".into())),
        NOW,
    )
    .unwrap();
    assert_eq!(next.phase, PowerPhase::Active);
    assert_eq!(
        next.last_error.as_deref(),
        Some("evacuation failed: 1 VM(s) were not moved")
    );
    let hand = Observed {
        maintenance: false,
        ..seen(true, TaskSeen::Running)
    };
    assert_eq!(advance(&ev, &hand, NOW).unwrap().phase, PowerPhase::Active);

    // powering_off: 리스 끊김 → standby(대기 기록), BMC가 아직 On이면 기다림, 거절 → active, 10분 넘게 온라인 → active
    let po = status(PowerPhase::PoweringOff, t0);
    let next = advance(&po, &seen(false, TaskSeen::Succeeded), NOW).unwrap();
    assert_eq!(next.phase, PowerPhase::Standby);
    assert_eq!(
        next.cycles,
        vec![PowerCycle {
            off_at: NOW,
            ..PowerCycle::default()
        }]
    );
    let still_on = Observed {
        bmc_power: Some(Power::On),
        ..seen(false, TaskSeen::Succeeded)
    };
    assert_eq!(advance(&po, &still_on, NOW), None);
    let off = Observed {
        bmc_power: Some(Power::Off),
        ..seen(false, TaskSeen::Succeeded)
    };
    assert_eq!(advance(&po, &off, NOW).unwrap().phase, PowerPhase::Standby);
    assert_eq!(
        advance(&po, &seen(true, TaskSeen::Failed("vm left".into())), NOW)
            .unwrap()
            .phase,
        PowerPhase::Active
    );
    assert_eq!(advance(&po, &seen(true, TaskSeen::Succeeded), NOW), None);
    let late = advance(&po, &seen(true, TaskSeen::Succeeded), t0 + 600).unwrap();
    assert_eq!(late.phase, PowerPhase::Active);
    assert!(late.last_error.unwrap().contains("did not power off"));

    // standby: 오프라인 그대로 → 그대로, 손 유지보수를 꺼도 그대로, 누가 켬 → active(대기 기록 닫힘)
    let mut sb = status(PowerPhase::Standby, t0);
    sb.cycles = vec![PowerCycle {
        off_at: t0,
        ..PowerCycle::default()
    }];
    assert_eq!(advance(&sb, &seen(false, TaskSeen::None), NOW), None);
    let hand_off = Observed {
        maintenance: false,
        ..seen(false, TaskSeen::None)
    };
    assert_eq!(advance(&sb, &hand_off, NOW), None);
    let next = advance(&sb, &seen(true, TaskSeen::None), NOW).unwrap();
    assert_eq!(next.phase, PowerPhase::Active);
    assert_eq!(next.cycles[0].on_at, Some(NOW));
    assert_eq!(next.cycles[0].method, None);
}

#[test]
fn waking_tries_each_method_for_five_minutes_then_fails_after_fifteen() {
    let start = NOW;
    let mut wk = status(PowerPhase::Waking, start);
    wk.cycles = vec![PowerCycle {
        off_at: start - 3600,
        ..PowerCycle::default()
    }];
    let off = seen(false, TaskSeen::None);
    assert_eq!(advance(&wk, &off, start + 299), None);
    let next = advance(&wk, &off, start + 300).unwrap();
    assert_eq!(next.phase, PowerPhase::Waking);
    assert_eq!(next.since, start, "the wake keeps its start");
    assert_eq!(
        next.wake_try,
        Some(WakeTry {
            index: 1,
            at: start + 300
        })
    );
    // 둘째(BMC)로 깨어남 → active, 시험 기록
    let up = advance(&next, &seen(true, TaskSeen::None), start + 400).unwrap();
    assert_eq!(up.phase, PowerPhase::Active);
    assert_eq!(
        up.wake_verified,
        Some(WakeVerified {
            method: WakeKind::Bmc,
            at: start + 400,
            secs: 400
        })
    );
    assert_eq!(up.cycles[0].on_at, Some(start + 400));
    assert_eq!(up.cycles[0].method, Some(WakeKind::Bmc));
    // 방법 둘이 다 되면(10분) wake_failed
    let failed = advance(&next, &off, start + 600).unwrap();
    assert_eq!(failed.phase, PowerPhase::WakeFailed);
    assert_eq!(failed.wake_failed_at, Some(start + 600));
    // 방법이 많아도 15분이면
    let many = Observed {
        wake_kinds: vec![WakeKind::Wol, WakeKind::Bmc, WakeKind::Command],
        ..off.clone()
    };
    let third = advance(&next, &many, start + 600).unwrap();
    assert_eq!(third.wake_try.unwrap().index, 2);
    let late = advance(&third, &many, start + 900).unwrap();
    assert_eq!(late.phase, PowerPhase::WakeFailed);
    assert!(late.last_error.as_deref().unwrap().contains("15 minutes"));
    // wake_failed에서 깨어나면 active
    assert_eq!(
        advance(&late, &seen(true, TaskSeen::None), start + 2000)
            .unwrap()
            .phase,
        PowerPhase::Active
    );
    assert_eq!(advance(&status(PowerPhase::Active, 0), &off, NOW), None);
}

#[test]
fn plan_applies_transitions_before_deciding() {
    // l6이 powering_off였고 꺼짐 확인 → standby. 그 회차에는 다른 노드를 끄지 않음(쿨다운)
    let mut case = Case::default();
    let n = case.node_mut("l6");
    n.status = status(PowerPhase::PoweringOff, NOW - 120);
    n.observed.maintenance = true;
    n.observed.online = false;
    n.observed = seen(false, TaskSeen::Succeeded);
    let plan = case.run();
    assert_eq!(plan.transitions.len(), 1);
    assert_eq!(plan.transitions[0].from, PowerPhase::PoweringOff);
    assert_eq!(plan.transitions[0].status.phase, PowerPhase::Standby);
    assert_eq!(plan.off, None);
    assert!(plan.skipped.iter().any(|s| s.code == DpmRefusal::Cooldown));
}

#[test]
fn cycles_keep_the_last_fifty() {
    let mut s = NodePowerStatus::default();
    for i in 0..60 {
        s.push_cycle(PowerCycle {
            off_at: i,
            ..PowerCycle::default()
        });
    }
    assert_eq!(s.cycles.len(), MAX_CYCLES);
    assert_eq!(s.cycles[0].off_at, 10);
}

// ----- WoL ----------------------------------------------------------------------------------------------------------

#[test]
fn the_magic_packet_is_102_bytes() {
    let mac = parse_mac("3C:EC:EF:12:34:56").unwrap();
    let p = magic_packet(mac);
    assert_eq!(p.len(), 102);
    assert_eq!(&p[..6], &[0xff; 6]);
    for i in 0..16 {
        assert_eq!(&p[6 + i * 6..12 + i * 6], &mac);
    }
    assert_eq!(parse_mac("3c-ec-ef-12-34-56"), Some(mac));
    for bad in [
        "",
        "3c:ec:ef:12:34",
        "3c:ec:ef:12:34:5g",
        "00:00:00:00:00:00",
        "ff:ff:ff:ff:ff:ff",
        "01:00:5e:00:00:01",
        "3cec.ef12.3456",
    ] {
        assert_eq!(parse_mac(bad), None, "{bad}");
    }
}

fn iface(name: &str, mac: Option<&str>, addresses: &[&str]) -> NodeInterface {
    serde_json::from_value(json!({
        "name": name,
        "kind": InterfaceKind::Ethernet,
        "state": "up",
        "mac": mac,
        "addresses": addresses,
    }))
    .unwrap()
}

#[test]
fn the_sender_shares_the_subnet_leader_first() {
    let mac = parse_mac("3c:ec:ef:12:34:56").unwrap();
    let target = vec![
        iface(
            "eno1",
            Some("3c:ec:ef:12:34:56"),
            &["10.0.0.13/24", "fd00::13/64", "fe80::1/64"],
        ),
        iface("eno2", Some("3c:ec:ef:12:34:57"), &["10.9.0.13/24"]),
    ];
    let a = vec![iface("eno1", None, &["10.0.0.11/24"])];
    let b = vec![iface("eno9", None, &["10.0.0.12/24"])];
    let other = vec![iface("eno1", None, &["10.9.0.14/24"])];
    let six = vec![iface("ens3", None, &["fd00::14/64", "fe80::2/64"])];
    let link_local_only = vec![iface("ens3", None, &["fe80::3/64"])];
    let c = |n: u8, name: &'static str, leader: bool, ifs: &'static [NodeInterface]| WolCandidate {
        node: id(n),
        name,
        leader,
        interfaces: ifs,
    };
    let leak = |v: Vec<NodeInterface>| -> &'static [NodeInterface] { Vec::leak(v) };
    let (a, b, other, six, ll) = (
        leak(a),
        leak(b),
        leak(other),
        leak(six),
        leak(link_local_only),
    );
    // 이름 순 → a, 리더 먼저 → b
    let got = wake_sender(
        mac,
        &target,
        &[c(2, "svc-b", false, b), c(1, "svc-a", false, a)],
    )
    .unwrap();
    assert_eq!((got.node, got.iface.as_str()), (id(1), "eno1"));
    assert_eq!(got.address, "10.0.0.255".parse::<IpAddr>().unwrap());
    let got = wake_sender(
        mac,
        &target,
        &[c(1, "svc-a", false, a), c(2, "svc-b", true, b)],
    )
    .unwrap();
    assert_eq!((got.node, got.iface.as_str()), (id(2), "eno9"));
    // 다른 서브넷(그 MAC의 포트가 아님)뿐이면 IPv6로, 링크 로컬은 치지 않음
    let got = wake_sender(
        mac,
        &target,
        &[c(3, "x", true, other), c(4, "y", false, six)],
    )
    .unwrap();
    assert_eq!(got.node, id(4));
    assert_eq!(got.address, "ff02::1".parse::<IpAddr>().unwrap());
    assert_eq!(
        wake_sender(
            mac,
            &target,
            &[c(3, "x", true, other), c(5, "z", false, ll)]
        ),
        None
    );
    // 모르는 MAC
    assert_eq!(
        wake_sender(
            parse_mac("02:00:00:00:00:01").unwrap(),
            &target,
            &[c(1, "svc-a", false, a)]
        ),
        None
    );
    // /31·/32
    let p2p = vec![iface("eno1", Some("3c:ec:ef:12:34:56"), &["10.1.0.0/31"])];
    let peer = leak(vec![iface("eno1", None, &["10.1.0.1/31"])]);
    assert_eq!(
        wake_sender(mac, &p2p, &[c(6, "p", false, peer)])
            .unwrap()
            .address,
        "10.1.0.1".parse::<IpAddr>().unwrap()
    );
}

// ----- 설정·spec ----------------------------------------------------------------------------------------------------

#[test]
fn settings_write_only_changed_fields_and_validate_ranges() {
    let d = DpmSettings::default();
    assert!(d.is_default());
    assert_eq!(serde_json::to_value(&d).unwrap(), json!({}));
    assert_eq!(serde_json::from_value::<DpmSettings>(json!({})).unwrap(), d);
    assert!(d.validate().is_ok());
    let s: DpmSettings = serde_json::from_value(json!({
        "mode": "auto", "target_low_pct": 40, "require_history": false,
        "windows": [{ "days": ["mon", "tue"], "from": "20:00", "until": "07:00" }]
    }))
    .unwrap();
    assert_eq!(
        serde_json::to_value(&s).unwrap(),
        json!({ "mode": "auto", "target_low_pct": 40, "require_history": false,
                "windows": [{ "days": ["mon", "tue"], "from": "20:00", "until": "07:00" }] })
    );
    assert!(s.validate().is_ok());
    assert!(serde_json::from_value::<DpmSettings>(json!({ "nope": 1 })).is_err());
    assert!(serde_json::from_value::<DpmSettings>(json!({ "mode": "manual" })).is_err());

    let bad = |f: &dyn Fn(&mut DpmSettings)| {
        let mut s = DpmSettings::default();
        f(&mut s);
        s.validate().unwrap_err().to_string()
    };
    assert_eq!(
        bad(&|s| s.target_low_pct = 19),
        "target_low_pct must be between 20 and 95"
    );
    assert_eq!(
        bad(&|s| s.target_high_pct = 96),
        "target_high_pct must be between 20 and 95"
    );
    assert_eq!(
        bad(&|s| s.target_low_pct = 75),
        "target_high_pct must be at least target_low_pct + 10"
    );
    assert!(bad(&|s| s.off_window_mins = 10).starts_with("off_window_mins"));
    assert!(bad(&|s| s.on_window_mins = 31).starts_with("on_window_mins"));
    assert!(bad(&|s| s.lookahead_hours = 0).starts_with("lookahead_hours"));
    assert!(bad(&|s| s.min_on_hosts = 1).starts_with("min_on_hosts"));
    assert!(bad(&|s| s.off_cooldown_mins = 2000).starts_with("off_cooldown_mins"));
    assert!(bad(&|s| s.min_on_mins = 5).starts_with("min_on_mins"));
    assert!(bad(&|s| s.max_cycles_per_day = 0).starts_with("max_cycles_per_day"));
    let w = |days: Vec<Weekday>, from: &str, until: &str| DpmWindow {
        days,
        from: from.into(),
        until: until.into(),
    };
    assert_eq!(
        bad(&|s| s.windows = vec![w(vec![], "20:00", "07:00")]),
        "window 1: days must be 1-7 different days"
    );
    assert!(
        bad(&|s| s.windows = vec![w(vec![Weekday::Mon, Weekday::Mon], "20:00", "07:00")])
            .starts_with("window 1")
    );
    for (from, until) in [
        ("20:00", "20:00"),
        ("24:00", "07:00"),
        ("7:00", "08:00"),
        ("20:60", "07:00"),
        ("20:00", "24:01"),
    ] {
        assert!(
            bad(&|s| s.windows = vec![w(vec![Weekday::Sun], from, until)])
                .starts_with("window 1: from"),
            "{from}-{until}"
        );
    }
    assert!(
        bad(&|s| s.windows = vec![w(vec![Weekday::Sun], "00:00", "24:00"); 17])
            .starts_with("windows")
    );
}

#[test]
fn node_power_spec_round_trips_and_validates() {
    let spec: NodePowerSpec = serde_json::from_value(json!({
        "wake": [
            { "kind": "wol", "mac": "3c:ec:ef:12:34:56", "iface": "eno1" },
            { "kind": "bmc" },
            { "kind": "command", "on": "/usr/local/bin/pdu-on node3", "status": "/usr/local/bin/pdu-status node3" }
        ],
        "standby_w": 6.0
    }))
    .unwrap();
    assert_eq!(spec.dpm, DpmMembership::Auto);
    assert!(spec.validate().is_ok());
    assert_eq!(
        serde_json::to_value(&spec).unwrap()["wake"][1],
        json!({ "kind": "bmc" })
    );
    assert_eq!(NodePowerSpec::KIND, Kind::NodePower);
    assert_eq!(Kind::NodePower.as_str(), "node-power");
    assert_eq!(Kind::parse("node-power"), Some(Kind::NodePower));
    // 모르는 칸
    assert!(serde_json::from_value::<NodePowerSpec>(json!({ "wake": [], "x": 1 })).is_err());
    assert!(
        serde_json::from_value::<NodePowerSpec>(
            json!({ "wake": [{ "kind": "wol", "mac": "02:00:00:00:00:01", "x": 1 }] })
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<NodePowerSpec>(json!({ "wake": [{ "kind": "ipmi" }] })).is_err()
    );

    let err = |v: serde_json::Value| {
        serde_json::from_value::<NodePowerSpec>(v)
            .unwrap()
            .validate()
            .unwrap_err()
            .to_string()
    };
    assert_eq!(err(json!({ "wake": [] })), "wake: give 1-3 methods");
    assert_eq!(
        err(
            json!({ "wake": [{ "kind": "bmc" }, { "kind": "wol", "mac": "02:00:00:00:00:01" }, { "kind": "wol", "mac": "02:00:00:00:00:02" }, { "kind": "wol", "mac": "02:00:00:00:00:03" }] })
        ),
        "wake: give 1-3 methods"
    );
    assert!(
        err(json!({ "wake": [{ "kind": "wol", "mac": "zz:00:00:00:00:01" }] })).contains("mac")
    );
    assert!(
        err(json!({ "wake": [{ "kind": "wol", "mac": "02:00:00:00:00:01", "iface": "eno 1" }] }))
            .contains("iface")
    );
    assert!(err(json!({ "wake": [{ "kind": "wol", "mac": "02:00:00:00:00:01", "iface": "a-very-long-iface-name" }] })).contains("iface"));
    assert_eq!(
        err(
            json!({ "wake": [{ "kind": "wol", "mac": "02:00:00:00:00:01" }, { "kind": "wol", "mac": "02-00-00-00-00-01" }] })
        ),
        "wake method 2 repeats method 1"
    );
    assert_eq!(
        err(json!({ "wake": [{ "kind": "bmc" }, { "kind": "bmc" }] })),
        "wake method 2 repeats method 1"
    );
    assert!(
        err(json!({ "wake": [{ "kind": "command", "on": " ", "status": "s" }] }))
            .contains("on must")
    );
    assert!(
        err(json!({ "wake": [{ "kind": "command", "on": "a\nb", "status": "s" }] }))
            .contains("on must")
    );
    let long = "x".repeat(MAX_COMMAND_LEN + 1);
    assert!(
        err(json!({ "wake": [{ "kind": "command", "on": "on", "status": long }] }))
            .contains("status must")
    );
    assert_eq!(
        err(json!({ "wake": [{ "kind": "bmc" }], "standby_w": 201 })),
        "standby_w must be between 0 and 200"
    );
    assert!(err(json!({ "wake": [{ "kind": "bmc" }], "standby_w": -1 })).contains("standby_w"));
}

#[test]
fn node_power_status_writes_only_what_it_has() {
    assert_eq!(
        serde_json::to_value(NodePowerStatus::default()).unwrap(),
        json!({ "phase": "active" })
    );
    let s = NodePowerStatus {
        phase: PowerPhase::Standby,
        since: NOW,
        by: Some(PowerBy::Manual),
        wake_verified: verified(),
        cycles: vec![PowerCycle {
            off_at: NOW,
            ..PowerCycle::default()
        }],
        ..NodePowerStatus::default()
    };
    let v = serde_json::to_value(&s).unwrap();
    assert_eq!(v["phase"], "standby");
    assert_eq!(v["by"], "manual");
    assert_eq!(v["cycles"], json!([{ "off_at": NOW }]));
    assert_eq!(serde_json::from_value::<NodePowerStatus>(v).unwrap(), s);
    // 모르는 칸은 버림(status는 뒤 판이 칸을 더할 수 있다)
    assert_eq!(
        serde_json::from_value::<NodePowerStatus>(json!({ "phase": "waking", "future": 1 }))
            .unwrap()
            .phase,
        PowerPhase::Waking
    );
}

#[test]
fn a_cluster_of_voters_only_has_no_candidate() {
    let case = Case {
        nodes: vec![
            DpmNode {
                leader: true,
                ..voter(1, "v1")
            },
            voter(2, "v2"),
            voter(3, "v3"),
        ],
        settings: DpmSettings {
            min_on_hosts: 2,
            ..auto()
        },
        ..Case::default()
    };
    let (plan, simulated) = case.run_with(&ok_off, &ok_on);
    assert_eq!(plan.off, None);
    assert!(simulated.is_empty());
    let codes: Vec<u8> = plan.skipped.iter().map(|s| s.code.rule()).collect();
    assert_eq!(codes, vec![1, 1, 1]);
}

// ---------------------------------------------------------------------------------------------------------------------
// 계획 93-5: 대기 들어가기 확인·WoL 포트·깨우기 시험 표시

fn facts() -> StandbyFacts {
    StandbyFacts {
        phase: Some(PowerPhase::PoweringOff),
        maintenance: true,
        vms: Vec::new(),
        incoming: Vec::new(),
        tasks: 0,
    }
}

/// `node-standby`가 노드에서 스스로 보는 차례(설계 §11.1 (1)): 하나라도 어긋나면 끄지 않는다.
#[test]
fn standby_check_refuses_when_the_node_is_not_ready() {
    assert_eq!(standby_check(&facts()), Ok(()));
    let cases: Vec<(StandbyFacts, &str)> = vec![
        (
            StandbyFacts {
                phase: None,
                ..facts()
            },
            "no power settings",
        ),
        (
            StandbyFacts {
                phase: Some(PowerPhase::Active),
                ..facts()
            },
            "is active, not powering_off",
        ),
        (
            StandbyFacts {
                maintenance: false,
                ..facts()
            },
            "not in maintenance",
        ),
        (
            StandbyFacts {
                vms: vec!["web-1".into(), "db".into()],
                ..facts()
            },
            "2 VM(s) still run here: db, web-1",
        ),
        (
            StandbyFacts {
                incoming: vec!["web-2".into()],
                ..facts()
            },
            "1 VM(s) are migrating here: web-2",
        ),
        (
            StandbyFacts {
                tasks: 3,
                ..facts()
            },
            "3 other unfinished task(s)",
        ),
    ];
    for (f, want) in cases {
        let err = standby_check(&f).unwrap_err();
        assert!(err.contains(want), "{err} / {want}");
    }
}

/// WoL을 켤 포트: 방법의 `iface`가 이기고, 없으면 그 MAC의 이더넷 포트(본딩 포트도). 찾지 못하면 None.
#[test]
fn the_wol_port_is_the_given_iface_or_the_port_with_the_mac() {
    let ports = vec![
        iface("eno1", Some("3c:ec:ef:12:34:56"), &["10.0.0.5/24"]),
        iface("eno2", Some("3c:ec:ef:12:34:57"), &[]),
    ];
    let wol = |mac: &str, iface: Option<&str>| WakeMethod::Wol {
        mac: mac.into(),
        iface: iface.map(Into::into),
    };
    assert_eq!(
        wol_port(&wol("3C-EC-EF-12-34-57", None), &ports).as_deref(),
        Some("eno2")
    );
    assert_eq!(
        wol_port(&wol("3c:ec:ef:12:34:56", Some("bond0")), &ports).as_deref(),
        Some("bond0")
    );
    assert_eq!(wol_port(&wol("3c:ec:ef:00:00:01", None), &ports), None);
    assert_eq!(wol_port(&WakeMethod::Bmc, &ports), None);
}

/// 깨우기 시험 표시는 대기·깨우는 동안 남고, 깨어나거나(성공은 `wake_verified`) 실패하거나 되돌아가면 지운다.
#[test]
fn the_power_test_mark_lasts_until_the_node_is_back() {
    let mut s = status(PowerPhase::PoweringOff, NOW - 60);
    s.test_wake_after_secs = Some(60);
    let off = advance(&s, &seen(false, TaskSeen::Succeeded), NOW).unwrap();
    assert_eq!(off.phase, PowerPhase::Standby);
    assert_eq!(off.test_wake_after_secs, Some(60));
    let waking = NodePowerStatus {
        phase: PowerPhase::Waking,
        since: NOW,
        ..off
    };
    let back = advance(&waking, &seen(true, TaskSeen::None), NOW + 90).unwrap();
    assert_eq!(back.phase, PowerPhase::Active);
    assert_eq!(back.test_wake_after_secs, None);
    assert_eq!(back.wake_verified.as_ref().unwrap().secs, 90);
    let failed = advance(&waking, &seen(false, TaskSeen::None), NOW + 901).unwrap();
    assert_eq!(failed.phase, PowerPhase::WakeFailed);
    assert_eq!(failed.test_wake_after_secs, None);
    // 비우기 실패로 되돌아감
    let mut e = status(PowerPhase::Evacuating, NOW - 60);
    e.test_wake_after_secs = Some(60);
    let undone = advance(&e, &seen(true, TaskSeen::Failed("x".into())), NOW).unwrap();
    assert_eq!(undone.phase, PowerPhase::Active);
    assert_eq!(undone.test_wake_after_secs, None);
    // 칸이 없으면 쓰지 않는다
    assert!(
        serde_json::to_value(&back)
            .unwrap()
            .get("test_wake_after_secs")
            .is_none()
    );
}

// ---- 93-6: 아낀 Wh·대기 구간·게시판 ----

fn cycle(off_at: u64, on_at: Option<u64>) -> PowerCycle {
    PowerCycle {
        off_at,
        on_at,
        method: None,
        saved_wh: None,
    }
}

/// 아낀 Wh = 대기 시간 × (유휴 W − 대기 W): 대기 W가 없으면 0, 유휴 W를 모르면 없음, 대기 W가 더 크면 0. 열린 기록은 `now`까지.
#[test]
fn saved_wh_counts_idle_minus_standby_watts() {
    let two_hours = cycle(NOW, Some(NOW + 7200));
    assert_eq!(saved_wh(&two_hours, Some(150.0), Some(10.0), 0), Some(280));
    assert_eq!(saved_wh(&two_hours, Some(150.0), None, 0), Some(300));
    assert_eq!(saved_wh(&two_hours, None, Some(10.0), 0), None);
    assert_eq!(saved_wh(&two_hours, Some(5.0), Some(10.0), 0), Some(0));
    assert_eq!(
        saved_wh(&cycle(NOW, None), Some(100.0), None, NOW + 1800),
        Some(50)
    );
    // 닫힌 기록만 채운다(이미 있는 값은 그대로).
    let mut status = NodePowerStatus {
        cycles: vec![
            PowerCycle {
                saved_wh: Some(7),
                ..cycle(NOW - 9000, Some(NOW - 8000))
            },
            two_hours.clone(),
            cycle(NOW + 9000, None),
        ],
        ..NodePowerStatus::default()
    };
    assert!(fill_saved(&mut status, Some(150.0), Some(10.0)));
    let saved: Vec<Option<u64>> = status.cycles.iter().map(|c| c.saved_wh).collect();
    assert_eq!(saved, [Some(7), Some(280), None]);
    assert!(!fill_saved(&mut status, Some(150.0), Some(10.0)));
    assert!(!fill_saved(&mut status, None, None));
}

/// 대기 구간은 `[from, until)`로 잘리고 열린 기록은 `now`까지다.
#[test]
fn standby_spans_are_clipped_to_the_range() {
    let status = NodePowerStatus {
        cycles: vec![
            cycle(100, Some(200)),
            cycle(300, Some(400)),
            cycle(500, None),
        ],
        ..NodePowerStatus::default()
    };
    assert_eq!(
        standby_spans(&status, 0, 1000, 600),
        [(100, 200), (300, 400), (500, 600)]
    );
    assert_eq!(
        standby_spans(&status, 150, 350, 600),
        [(150, 200), (300, 350)]
    );
    assert_eq!(
        standby_spans(&status, 200, 300, 600),
        Vec::<(u64, u64)>::new()
    );
}

/// 게시판의 최근 행동은 [`MAX_DPM_ACTIONS`]개까지(오래된 것부터, 넘치면 오래된 것을 버림)
#[test]
fn the_board_keeps_the_latest_actions() {
    let mut board = DpmBoard::default();
    for i in 0..(MAX_DPM_ACTIONS as u64 + 5) {
        board.push_action(DpmAction {
            at: i,
            node: id(1),
            name: "n1".into(),
            action: DpmActionKind::Standby,
            detail: String::new(),
        });
    }
    assert_eq!(board.actions.len(), MAX_DPM_ACTIONS);
    assert_eq!(board.actions[0].at, 5);
    assert_eq!(board.actions.last().unwrap().at, MAX_DPM_ACTIONS as u64 + 4);
    let v = serde_json::to_value(&board).unwrap();
    assert_eq!(v["actions"][0]["action"], "standby");
    assert!(v.get("recommendations").is_none());
}
