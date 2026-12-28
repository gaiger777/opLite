//! 자동 관리 판단(계획 92 §14 순수): chassis 거르기·동시 수·물러서기·영구/일시·홀수 늘리기·후보 차례·줄이지 않음·바꾸기·stray·
//! `no_central`·`pending`, 미리 보기, 직렬화·검사.

use serde_json::json;

use super::*;
use crate::node::{NodeSpec, NodeStatus};
use crate::resource::Resource;
use crate::sdn::{SdnPending, SdnSpec, SdnStatus};
use crate::task::{TaskSpec, TaskState, TaskStatus};

const NOW: u64 = 10_000_000;
const RELEASE: &str = "24.03.4";

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

/// 온라인 Linux 노드 `n{n}`(underlay 10.0.0.n, 기능 `sdn-builtin`), chassis 아님
fn node(n: u128) -> Node {
    let mut node = Resource::new(
        format!("n{n}"),
        NodeSpec {
            folder: None,
            sdn: None,
            address: format!("10.0.0.{n}:8006"),
            maintenance: false,
            witness: false,
            roles: None,
            host_resources: None,
            gpu: None,
        },
    );
    node.id = id(n);
    node.status = NodeStatus {
        online: true,
        hypervisor: "qemu-kvm".into(),
        underlay: Some(IpAddr::from([10, 0, 0, n as u8])),
        version: Some("0.92.0".into()),
        features: vec![SDN_BUILTIN.into()],
        ..NodeStatus::default()
    };
    node
}

fn with_chassis(mut n: Node, chassis: ChassisState) -> Node {
    n.status.sdn = Some(NodeSdn {
        chassis,
        ovn_version: Some(RELEASE.into()),
        ..NodeSdn::default()
    });
    n
}

fn ready(n: u128) -> Node {
    with_chassis(node(n), ChassisState::Ready)
}

/// 준비된 chassis이고 NB·SB 팔로워인 중앙 노드
fn central(n: u128) -> Node {
    let mut node = ready(n);
    node.status.sdn.as_mut().unwrap().central = Some(CentralHealth {
        nb: RaftRole::Follower,
        sb: RaftRole::Follower,
        northd_active: false,
    });
    node
}

fn sdn(phase: SdnPhase, centrals: &[u128]) -> Sdn {
    let mut sdn: Sdn = Resource::new(
        "sdn",
        SdnSpec {
            lockdown: true,
            auto: Some(SdnAuto::default()),
        },
    );
    sdn.status = SdnStatus {
        phase,
        release: (phase == SdnPhase::Ready).then(|| RELEASE.to_string()),
        centrals: centrals
            .iter()
            .map(|n| SdnCentral {
                node: id(*n),
                address: IpAddr::from([10, 0, 0, *n as u8]),
            })
            .collect(),
        ..SdnStatus::default()
    };
    sdn
}

fn task(op: TaskOp, node: u128) -> Task {
    let mut t: Task = Resource::new(
        "t",
        TaskSpec {
            op,
            target: Uuid::nil(),
            node: id(node),
        },
    );
    t.id = Uuid::now_v7();
    t.status = TaskStatus {
        state: TaskState::Running,
        ..TaskStatus::default()
    };
    t
}

/// 판단 세계
struct World {
    sdn: Sdn,
    nodes: Vec<Node>,
    tasks: Vec<Task>,
    voters: BTreeSet<Uuid>,
    offline: BTreeMap<Uuid, u64>,
    now: u64,
}

impl World {
    fn new(sdn: Sdn, nodes: Vec<Node>) -> Self {
        Self {
            sdn,
            nodes,
            tasks: Vec::new(),
            voters: BTreeSet::new(),
            offline: BTreeMap::new(),
            now: NOW,
        }
    }

    fn inputs(&self) -> AutoInputs<'_> {
        AutoInputs {
            sdn: &self.sdn,
            nodes: &self.nodes,
            unfinished_sdn_tasks: &self.tasks,
            voters: &self.voters,
            now: self.now,
            offline_since: &self.offline,
        }
    }

    fn plan(&self) -> AutoPlan {
        plan(&self.inputs())
    }

    fn auto(&mut self) -> &mut SdnAuto {
        self.sdn.spec.auto.as_mut().unwrap()
    }

    fn record(&mut self, n: u128, r: AutoNodeState) {
        self.sdn
            .status
            .auto
            .get_or_insert_default()
            .nodes
            .insert(id(n), r);
    }

    fn node(&mut self, n: u128) -> &mut Node {
        self.nodes.iter_mut().find(|x| x.id == id(n)).unwrap()
    }
}

fn failed(role: AutoRole, attempts: u32, next_at: Option<u64>, blocked: bool) -> AutoNodeState {
    AutoNodeState {
        role,
        task: None,
        attempts,
        last_error: Some("apt-get failed".into()),
        last_code: Some(code::PACKAGE_INSTALL_FAILED.into()),
        next_at,
        blocked,
        blocked_on: None,
    }
}

fn chassis_of(p: &AutoPlan) -> Vec<Uuid> {
    p.actions
        .iter()
        .filter_map(|a| match a {
            AutoAction::InstallChassis { node } => Some(*node),
            _ => None,
        })
        .collect()
}

fn central_of(p: &AutoPlan) -> Vec<AutoAction> {
    p.actions
        .iter()
        .filter(|a| {
            matches!(
                a,
                AutoAction::Init { .. }
                    | AutoAction::AddCentral { .. }
                    | AutoAction::RemoveCentral { .. }
                    | AutoAction::RebuildCentral { .. }
            )
        })
        .cloned()
        .collect()
}

#[test]
fn nothing_without_auto_or_with_old_nodes() {
    let mut w = World::new(sdn(SdnPhase::Bootstrapping, &[]), vec![node(1)]);
    w.sdn.spec.auto = None;
    assert_eq!(w.plan(), AutoPlan::default());
    let mut w = World::new(sdn(SdnPhase::Bootstrapping, &[]), vec![node(1), node(2)]);
    w.node(2).status.features.clear();
    let p = w.plan();
    assert!(p.actions.is_empty());
    assert!(p.waiting.unwrap().contains("sdn-builtin"));
}

/// 첫 세우기: 정해진 첫 노드, 없으면 투표 멤버 → 이름. 자리가 잡혀 돌면 쉬고, 물러서는 중·멈춤이면 까닭.
#[test]
fn first_central() {
    let mut w = World::new(sdn(SdnPhase::Bootstrapping, &[]), vec![node(2), node(1)]);
    assert_eq!(central_of(&w.plan()), [AutoAction::Init { node: id(1) }]);
    w.voters.insert(id(2));
    assert_eq!(central_of(&w.plan()), [AutoAction::Init { node: id(2) }]);
    w.sdn.status.init_node = Some(id(1));
    assert_eq!(central_of(&w.plan()), [AutoAction::Init { node: id(1) }]);
    // 도는 sdn-init
    let t = task(TaskOp::SdnInit { address: None }, 1);
    w.sdn.status.pending = Some(SdnPending {
        op: t.spec.op.clone(),
        node: id(1),
        task: t.id,
    });
    w.tasks.push(t);
    assert_eq!(w.plan(), AutoPlan::default());
    w.tasks.clear();
    // 물러서는 중
    w.record(1, failed(AutoRole::Init, 1, Some(NOW + 60), false));
    let p = w.plan();
    assert!(p.actions.is_empty());
    let why = p.waiting.unwrap();
    assert!(
        why.contains("n1 failed (attempt 1); next try in 1m"),
        "{why}"
    );
    w.now = NOW + 60;
    assert_eq!(central_of(&w.plan()), [AutoAction::Init { node: id(1) }]);
    // 멈춤(모양이 같으면 그대로)
    let mut r = failed(AutoRole::Init, 1, None, true);
    r.blocked_on = Some(node_shape(&w.nodes[1]));
    w.record(1, r);
    let p = w.plan();
    assert!(p.actions.is_empty());
    assert!(p.waiting.unwrap().contains("stopped: apt-get failed"));
    // 첫 노드가 꺼짐: 30분 전에는 기다리고, 뒤에는 다른 노드로
    w.sdn.status.auto = None;
    w.node(1).status.online = false;
    w.offline.insert(id(1), NOW - 600);
    let p = w.plan();
    assert!(p.actions.is_empty());
    let why = p.waiting.unwrap();
    assert!(why.contains("n1 is offline (11m)"), "{why}");
    w.offline.insert(id(1), NOW - 1800);
    assert_eq!(central_of(&w.plan()), [AutoAction::Init { node: id(2) }]);
    // 유지보수 첫 노드
    w.node(1).status.online = true;
    w.node(1).spec.maintenance = true;
    assert!(w.plan().waiting.unwrap().contains("maintenance"));
    // 쓸 노드가 없다(macOS뿐)
    let mut mac = node(3);
    mac.status.hypervisor = "qemu-hvf".into();
    let w = World::new(sdn(SdnPhase::Bootstrapping, &[]), vec![mac]);
    assert!(w.plan().waiting.unwrap().contains("no online Linux node"));
}

/// chassis 대상 거르기 아홉 가지: 위트니스·macOS·underlay 없음·오프라인·`no_chassis`·이미 chassis·도는 Task·멈춤·다음 시각 전
#[test]
fn chassis_targets() {
    let mut nodes = vec![central(1)];
    let mut witness = node(2);
    witness.spec.witness = true;
    let mut mac = node(3);
    mac.status.hypervisor = "qemu-hvf".into();
    let mut no_underlay = node(4);
    no_underlay.status.underlay = None;
    let mut offline = node(5);
    offline.status.online = false;
    nodes.extend([
        witness,
        mac,
        no_underlay,
        offline,
        node(6),
        ready(7),
        node(8),
    ]);
    nodes.extend([node(9), node(10), node(11)]);
    nodes.push(with_chassis(node(12), ChassisState::Configuring));
    nodes.push(with_chassis(node(13), ChassisState::Down));
    let mut maintenance = node(14);
    maintenance.spec.maintenance = true;
    nodes.push(maintenance);
    let mut w = World::new(sdn(SdnPhase::Ready, &[1]), nodes);
    w.auto().no_chassis.insert(id(6));
    w.tasks.push(task(TaskOp::SdnChassisInstall, 8));
    w.record(9, failed(AutoRole::Chassis, 3, None, true));
    // 모양이 같아 멈춤이 이어진다.
    let shape = node_shape(w.nodes.iter().find(|n| n.id == id(9)).unwrap());
    w.sdn
        .status
        .auto
        .as_mut()
        .unwrap()
        .nodes
        .get_mut(&id(9))
        .unwrap()
        .blocked_on = Some(shape);
    w.record(10, failed(AutoRole::Chassis, 1, Some(NOW + 1), false));
    w.record(11, failed(AutoRole::Chassis, 1, Some(NOW), false));
    // 유지보수 노드도 된다(VM이 없어 깔기 좋은 때).
    assert_eq!(chassis_of(&w.plan()), [id(11), id(14)]);
}

/// 동시에 넷까지(도는 것을 빼고)
#[test]
fn chassis_installs_at_most_four_at_once() {
    let mut nodes = vec![central(1)];
    nodes.extend((2..=8).map(node));
    let mut w = World::new(sdn(SdnPhase::Ready, &[1]), nodes);
    assert_eq!(chassis_of(&w.plan()), [id(2), id(3), id(4), id(5)]);
    w.tasks.push(task(TaskOp::SdnChassisInstall, 2));
    assert_eq!(chassis_of(&w.plan()), [id(3), id(4), id(5)]);
    for n in 3..=5 {
        w.tasks.push(task(TaskOp::SdnChassisInstall, n));
    }
    assert!(chassis_of(&w.plan()).is_empty());
}

#[test]
fn backoff_table() {
    let got: Vec<u64> = (0..=7).map(backoff).collect();
    assert_eq!(got, [0, 120, 600, 1800, 3600, 21_600, 21_600, 21_600]);
}

/// 영구/일시 나눔과 Task 끝 기록
#[test]
fn outcomes_back_off_or_block() {
    for c in [
        code::SDN_UNSUPPORTED_HOST,
        code::SDN_FOREIGN_OVN,
        code::SDN_RELEASE_MISMATCH,
        code::SDN_NO_OVN_PACKAGES,
    ] {
        assert!(is_permanent(Some(c)), "{c}");
    }
    for c in [
        Some(code::PACKAGE_INSTALL_FAILED),
        Some(code::NODE_OFFLINE),
        None,
    ] {
        assert!(!is_permanent(c), "{c:?}");
    }
    let mut state = SdnAutoState::default();
    let t1 = Uuid::from_u128(101);
    state
        .nodes
        .insert(id(4), AutoNodeState::started(None, AutoRole::Chassis, t1));
    // 모르는 Task는 그대로
    assert_eq!(
        record_outcome(&mut state, Uuid::from_u128(999), Outcome::Succeeded, NOW),
        None
    );
    let fail = |code| Outcome::Failed {
        error: "boom",
        code,
        shape: Some("abc".into()),
    };
    assert_eq!(
        record_outcome(
            &mut state,
            t1,
            fail(Some(code::PACKAGE_INSTALL_FAILED)),
            NOW
        ),
        Some(id(4))
    );
    let r = &state.nodes[&id(4)];
    assert_eq!(
        (r.attempts, r.next_at, r.blocked, r.task),
        (1, Some(NOW + 120), false, None)
    );
    assert_eq!(r.last_code.as_deref(), Some("package_install_failed"));
    // 같은 Task를 두 번 적지 않는다(관리자와 Task 끝이 함께 볼 때).
    assert_eq!(record_outcome(&mut state, t1, fail(None), NOW), None);
    let t2 = Uuid::from_u128(102);
    let next = AutoNodeState::started(state.nodes.get(&id(4)), AutoRole::Chassis, t2);
    assert_eq!((next.attempts, next.next_at), (1, None));
    state.nodes.insert(id(4), next);
    record_outcome(&mut state, t2, fail(None), NOW);
    assert_eq!(state.nodes[&id(4)].next_at, Some(NOW + 600));
    let t3 = Uuid::from_u128(103);
    state.nodes.insert(
        id(4),
        AutoNodeState::started(state.nodes.get(&id(4)), AutoRole::Chassis, t3),
    );
    record_outcome(&mut state, t3, fail(Some(code::SDN_FOREIGN_OVN)), NOW);
    let r = &state.nodes[&id(4)];
    assert_eq!(
        (r.attempts, r.next_at, r.blocked, r.blocked_on.as_deref()),
        (3, None, true, Some("abc"))
    );
    // chassis가 성공하면 실패 기록을 지우고 노드가 chassis를 알릴 때까지 첫 물러서기만큼 기다린다.
    let t4 = Uuid::from_u128(104);
    state.nodes.insert(
        id(4),
        AutoNodeState::started(state.nodes.get(&id(4)), AutoRole::Chassis, t4),
    );
    assert!(!state.nodes[&id(4)].blocked);
    record_outcome(&mut state, t4, Outcome::Succeeded, NOW);
    let r = &state.nodes[&id(4)];
    assert_eq!(
        (
            r.attempts,
            r.next_at,
            r.blocked,
            r.task,
            r.last_error.as_deref()
        ),
        (0, Some(NOW + 120), false, None, None)
    );
    // 중앙은 성공하면 기록을 지운다.
    let t5 = Uuid::from_u128(105);
    state
        .nodes
        .insert(id(4), AutoNodeState::started(None, AutoRole::Central, t5));
    record_outcome(&mut state, t5, Outcome::Succeeded, NOW);
    assert!(state.nodes.is_empty());
    // 역할이 바뀌면 시도 수를 새로 센다.
    let mut r = failed(AutoRole::Chassis, 3, Some(NOW), false);
    r.task = None;
    let s = AutoNodeState::started(Some(&r), AutoRole::Central, t1);
    assert_eq!((s.attempts, s.last_error), (0, None));
}

/// chassis 설치가 성공해도 노드가 chassis를 알리기까지 걸린다(실험실 80초) — 그동안 다시 깔지 않고, 알리면 기록을 지운다.
#[test]
fn a_succeeded_chassis_waits_for_the_node_to_report() {
    let mut w = World::new(sdn(SdnPhase::Ready, &[1]), vec![central(1), node(2)]);
    let t = Uuid::from_u128(201);
    w.record(2, AutoNodeState::started(None, AutoRole::Chassis, t));
    record_outcome(
        w.sdn.status.auto.as_mut().unwrap(),
        t,
        Outcome::Succeeded,
        NOW,
    );
    // 아직 missing: 다시 깔지 않는다.
    assert!(chassis_of(&w.plan()).is_empty());
    w.now = NOW + 119;
    assert!(chassis_of(&w.plan()).is_empty());
    // 첫 물러서기가 지나도 알리지 않으면 다시 깐다(확인 단계가 firewalld 따위를 경고한다).
    w.now = NOW + 120;
    assert_eq!(chassis_of(&w.plan()), [id(2)]);
    // 알리면(준비·맞추는 중) 기록을 지운다.
    w.now = NOW + 30;
    *w.node(2) = with_chassis(node(2), ChassisState::Configuring);
    let p = w.plan();
    assert_eq!(
        p.actions,
        [AutoAction::Record {
            node: id(2),
            state: None
        }]
    );
    // 실패 기록은 chassis가 알려도 그대로다(시작하지 못한 409 따위 — 까닭을 보인다).
    w.record(2, failed(AutoRole::Chassis, 0, Some(NOW + 100), false));
    assert!(w.plan().actions.is_empty());
}

/// 기록 치우기: 지운 노드, 모양이 바뀐 멈춘 노드(판이 바뀜)
#[test]
fn records_of_gone_or_changed_nodes_are_cleared() {
    let mut w = World::new(sdn(SdnPhase::Ready, &[1]), vec![central(1), node(2)]);
    w.record(9, failed(AutoRole::Chassis, 1, Some(NOW + 100), false));
    let mut r = failed(AutoRole::Chassis, 2, None, true);
    r.blocked_on = Some(node_shape(&w.nodes[1]));
    w.record(2, r);
    let p = w.plan();
    assert_eq!(
        p.actions,
        [AutoAction::Record {
            node: id(9),
            state: None
        }]
    );
    w.node(2).status.version = Some("0.92.1".into());
    let p = w.plan();
    assert!(p.actions.contains(&AutoAction::Record {
        node: id(2),
        state: None
    }));
    assert_eq!(chassis_of(&p), [id(2)]);
}

#[test]
fn target_centrals_is_the_largest_odd_count() {
    let table = [
        // (목표, 쓸 수 있는 노드, 중앙 수)
        (1, 1, 1),
        (1, 6, 1),
        (3, 1, 1),
        (3, 2, 1),
        (3, 3, 3),
        (3, 6, 3),
        (5, 2, 1),
        (5, 4, 3),
        (5, 5, 5),
        (5, 6, 5),
        (3, 0, 0),
    ];
    for (target, available, want) in table {
        assert_eq!(
            target_centrals(target, available),
            want,
            "{target} {available}"
        );
    }
}

/// 노드 1~6 × 목표 1·3·5: 모두 준비된 chassis에서 끝까지 늘리면 홀수만(노드 둘이면 하나)
#[test]
fn centrals_grow_by_odd_counts() {
    for count in 1..=6u128 {
        for target in [1u8, 3, 5] {
            let mut nodes = vec![central(1)];
            nodes.extend((2..=count).map(ready));
            let mut w = World::new(sdn(SdnPhase::Ready, &[1]), nodes);
            w.auto().centrals = target;
            let p = preview(&w.inputs());
            let total = 1 + p.centrals_to_add.len();
            assert_eq!(
                total,
                target_centrals(target, count as usize),
                "{count} nodes, target {target}"
            );
            assert_eq!(total % 2, 1);
        }
    }
    // 한 걸음: 중앙 하나에 후보 하나면 기다리고(까닭), 둘이면 하나 더한다.
    let w = World::new(sdn(SdnPhase::Ready, &[1]), vec![central(1), ready(2)]);
    let p = w.plan();
    assert!(central_of(&p).is_empty());
    assert_eq!(
        p.waiting.as_deref(),
        Some("1 central: 1 more ready chassis needed for 3")
    );
    let w = World::new(
        sdn(SdnPhase::Ready, &[1]),
        vec![central(1), ready(2), ready(3)],
    );
    let p = w.plan();
    assert_eq!(central_of(&p), [AutoAction::AddCentral { node: id(2) }]);
    assert_eq!(p.waiting.as_deref(), Some("adding central 2 of 3"));
    // 중간의 2: 다음 틱에 셋째
    let mut w = World::new(
        sdn(SdnPhase::Ready, &[1, 2]),
        vec![central(1), central(2), ready(3)],
    );
    assert_eq!(
        central_of(&w.plan()),
        [AutoAction::AddCentral { node: id(3) }]
    );
    // 줄이지 않는다
    w.auto().centrals = 1;
    assert!(central_of(&w.plan()).is_empty());
    let w = World::new(
        sdn(SdnPhase::Ready, &[1, 2, 3, 4, 5]),
        (1..=5).map(central).chain([ready(6)]).collect(),
    );
    let p = w.plan();
    assert!(central_of(&p).is_empty());
    assert_eq!(p.waiting, None);
}

/// 후보 차례: 투표 멤버 → 지금 중앙과 다른 영역 → 이름. 판이 다르거나 `no_central`·chassis 준비 전·물러서는 노드는 빠진다.
#[test]
fn central_candidates_order_and_filters() {
    let mut nodes = vec![central(1)];
    for n in 2..=7 {
        nodes.push(ready(n));
    }
    nodes.push(node(8));
    let mut w = World::new(sdn(SdnPhase::Ready, &[1]), nodes);
    let zone = |w: &mut World, n, z: &str| {
        w.node(n)
            .labels
            .insert(ZONE_LABEL.to_string(), z.to_string());
    };
    zone(&mut w, 1, "a");
    zone(&mut w, 2, "a");
    zone(&mut w, 3, "b");
    zone(&mut w, 5, "a");
    w.voters.extend([id(1), id(5), id(6)]);
    w.node(4).status.sdn.as_mut().unwrap().ovn_version = Some("24.09.1".into());
    w.auto().no_central.insert(id(7));
    let names = |w: &World| -> Vec<String> {
        let auto = w.sdn.spec.auto.clone().unwrap();
        central_candidates(&w.inputs(), &auto)
            .iter()
            .map(|n| n.name.clone())
            .collect()
    };
    assert_eq!(names(&w), ["n6", "n5", "n3", "n2"]);
    w.record(6, failed(AutoRole::Central, 1, Some(NOW + 5), false));
    w.node(3).spec.maintenance = true;
    assert_eq!(names(&w), ["n5", "n2"]);
    assert_eq!(
        central_of(&w.plan()),
        [AutoAction::AddCentral { node: id(5) }]
    );
}

/// 꺼진 중앙 바꾸기: 30분 전에는 그대로, 뒤에는 새 중앙을 더하고 다음 틱에 내쫓는다. 유지보수·정족수 없음·후보 없음은 바꾸지 않는다.
#[test]
fn offline_centrals_are_replaced_after_a_new_one_is_added() {
    let mut nodes: Vec<Node> = (1..=3).map(central).collect();
    nodes.push(ready(4));
    let mut w = World::new(sdn(SdnPhase::Ready, &[1, 2, 3]), nodes);
    w.node(3).status.online = false;
    w.offline.insert(id(3), NOW - 1799);
    let p = w.plan();
    assert!(central_of(&p).is_empty());
    assert_eq!(p.waiting, None);
    w.offline.insert(id(3), NOW - 1800);
    assert_eq!(
        central_of(&w.plan()),
        [AutoAction::AddCentral { node: id(4) }]
    );
    // 더한 뒤 꺼진 중앙을 뺀다(넷 가운데 셋이 정족수).
    w.sdn.status.centrals.push(SdnCentral {
        node: id(4),
        address: IpAddr::from([10, 0, 0, 4]),
    });
    *w.node(4) = central(4);
    assert_eq!(
        central_of(&w.plan()),
        [AutoAction::RemoveCentral { node: id(3) }]
    );
    // 바꾸는 중(자리)이면 쉰다.
    let t = task(TaskOp::SdnCentralAdd, 4);
    w.tasks.push(t);
    assert!(central_of(&w.plan()).is_empty());
    w.tasks.clear();
    w.sdn.status.centrals.pop();
    *w.node(4) = ready(4);
    // 유지보수 노드는 바꾸지 않는다.
    w.node(3).spec.maintenance = true;
    assert!(central_of(&w.plan()).is_empty());
    w.node(3).spec.maintenance = false;
    // 후보 없음
    w.auto().no_central.insert(id(4));
    let p = w.plan();
    assert!(central_of(&p).is_empty());
    assert_eq!(
        p.waiting.as_deref(),
        Some("central n3 offline for 30m; no node can replace it")
    );
    // 정족수 없음(셋 가운데 둘이 꺼짐)
    w.node(2).status.online = false;
    w.offline.insert(id(2), NOW - 7200);
    let p = w.plan();
    assert!(central_of(&p).is_empty());
    assert!(p.waiting.unwrap().starts_with("no quorum: 1 of 3"));
}

/// 다섯이 가득이면 먼저 빼고 다음에 더한다(중앙 상한).
#[test]
fn a_full_set_removes_before_adding() {
    let mut nodes: Vec<Node> = (1..=5).map(central).collect();
    nodes.push(ready(6));
    let mut w = World::new(sdn(SdnPhase::Ready, &[1, 2, 3, 4, 5]), nodes);
    w.auto().centrals = 5;
    w.node(5).status.online = false;
    w.offline.insert(id(5), NOW - 3600);
    assert_eq!(
        central_of(&w.plan()),
        [AutoAction::RemoveCentral { node: id(5) }]
    );
}

/// 목록 밖에서 이 SDN의 DB를 가진 온라인 노드(돌아온 옛 중앙)를 치운다. 자리를 잡은 노드는 그대로.
#[test]
fn online_strays_are_removed() {
    let mut w = World::new(
        sdn(SdnPhase::Ready, &[1, 2, 3]),
        (1..=4).map(central).collect(),
    );
    assert_eq!(
        central_of(&w.plan()),
        [AutoAction::RemoveCentral { node: id(4) }]
    );
    let t = task(TaskOp::SdnCentralAdd, 4);
    w.sdn.status.pending = Some(SdnPending {
        op: TaskOp::SdnCentralAdd,
        node: id(4),
        task: t.id,
    });
    assert!(central_of(&w.plan()).is_empty());
    // 자리의 Task가 이미 끝났으면(목록에 없음) 자리가 아니다.
    w.sdn.status.pending.as_mut().unwrap().node = id(9);
    assert_eq!(
        central_of(&w.plan()),
        [AutoAction::RemoveCentral { node: id(4) }]
    );
}

/// 중앙 일이 돌면 중앙 일은 쉬고 chassis는 한다.
#[test]
fn central_work_waits_for_the_running_central_task() {
    let mut w = World::new(
        sdn(SdnPhase::Ready, &[1]),
        vec![central(1), ready(2), ready(3), node(4)],
    );
    let t = task(TaskOp::SdnCentralAdd, 2);
    w.sdn.status.pending = Some(SdnPending {
        op: TaskOp::SdnCentralAdd,
        node: id(2),
        task: t.id,
    });
    w.tasks.push(t);
    let p = w.plan();
    assert!(central_of(&p).is_empty());
    assert_eq!(chassis_of(&p), [id(4)]);
    // 손으로 켠 잠금 Task도 중앙 일이다.
    w.sdn.status.pending = None;
    w.tasks = vec![task(TaskOp::SdnLockdown { enabled: true }, 1)];
    assert!(central_of(&w.plan()).is_empty());
}

/// 미리 보기는 같은 판단을 끝까지 돌린 것이다: 새 클러스터 — 첫 노드에 중앙·chassis, 나머지 chassis 뒤 중앙.
#[test]
fn preview_runs_the_plan_to_the_end() {
    let mut mac = node(5);
    mac.status.hypervisor = "qemu-hvf".into();
    let mut w = World::new(
        sdn(SdnPhase::Bootstrapping, &[]),
        vec![node(1), node(2), node(3), node(4), mac],
    );
    w.auto().no_chassis.insert(id(4));
    w.voters.insert(id(1));
    let first = w.plan();
    let p = preview(&w.inputs());
    assert_eq!(central_of(&first), [AutoAction::Init { node: id(1) }]);
    assert_eq!(p.init_node, Some(id(1)));
    assert_eq!(p.chassis_to_install, [id(2), id(3)]);
    assert_eq!(p.centrals_to_add, [id(2), id(3)]);
    assert_eq!(
        p.skipped,
        [
            AutoSkipped {
                node: id(4),
                reason: "excluded (no_chassis)".into()
            },
            AutoSkipped {
                node: id(5),
                reason: "runs macOS".into()
            },
        ]
    );
    // 준비된 손 SDN(노드 둘): 중앙 하나 그대로, chassis 할 일 없음
    let w = World::new(sdn(SdnPhase::Ready, &[1]), vec![central(1), ready(2)]);
    assert_eq!(preview(&w.inputs()), AutoPreview::default());
    // 멈춘 노드는 빠진다.
    let mut w = World::new(sdn(SdnPhase::Ready, &[1]), vec![central(1), node(2)]);
    let mut r = failed(AutoRole::Chassis, 2, None, true);
    r.blocked_on = Some(node_shape(&w.nodes[1]));
    w.record(2, r);
    let p = preview(&w.inputs());
    assert!(p.chassis_to_install.is_empty());
    assert_eq!(p.skipped[0].reason, "stopped: apt-get failed");
}

#[test]
fn spec_without_auto_keeps_its_bytes() {
    let old = r#"{"lockdown":true}"#;
    let spec: SdnSpec = serde_json::from_str(old).unwrap();
    assert_eq!(spec.auto, None);
    assert_eq!(serde_json::to_string(&spec).unwrap(), old);
    let status: SdnStatus = serde_json::from_str(r#"{"phase":"ready"}"#).unwrap();
    assert_eq!(status.auto, None);
    assert_eq!(
        serde_json::to_string(&status).unwrap(),
        r#"{"phase":"ready"}"#
    );
    // 새 칸 왕복
    let spec = SdnSpec {
        lockdown: true,
        auto: Some(SdnAuto {
            no_central: [id(2)].into(),
            ..SdnAuto::default()
        }),
    };
    let json = serde_json::to_value(&spec).unwrap();
    assert_eq!(
        json,
        json!({"lockdown": true, "auto": {"centrals": 3, "replace_after_secs": 1800,
            "no_central": [id(2)]}})
    );
    assert_eq!(serde_json::from_value::<SdnSpec>(json).unwrap(), spec);
    assert_eq!(
        serde_json::from_value::<SdnAuto>(json!({})).unwrap(),
        SdnAuto::default()
    );
    assert!(serde_json::from_value::<SdnAuto>(json!({"target": 3})).is_err());
    let mut state = SdnAutoState {
        created_with_cluster: true,
        ..SdnAutoState::default()
    };
    state
        .nodes
        .insert(id(4), failed(AutoRole::Chassis, 2, Some(9), false));
    let status = SdnStatus {
        auto: Some(state),
        ..SdnStatus::default()
    };
    let json = serde_json::to_value(&status).unwrap();
    assert_eq!(
        json["auto"],
        json!({"created_with_cluster": true, "nodes": {id(4).to_string(): {
            "role": "chassis", "attempts": 2, "last_error": "apt-get failed",
            "last_code": "package_install_failed", "next_at": 9}}})
    );
    assert_eq!(serde_json::from_value::<SdnStatus>(json).unwrap(), status);
}

#[test]
fn auto_is_validated() {
    assert_eq!(SdnAuto::default().validate(), Ok(()));
    for (change, bad) in [
        (
            SdnAuto {
                centrals: 2,
                ..SdnAuto::default()
            },
            "centrals",
        ),
        (
            SdnAuto {
                centrals: 7,
                ..SdnAuto::default()
            },
            "centrals",
        ),
        (
            SdnAuto {
                centrals: 0,
                ..SdnAuto::default()
            },
            "centrals",
        ),
        (
            SdnAuto {
                replace_after_secs: 299,
                ..SdnAuto::default()
            },
            "replace_after_secs",
        ),
        (
            SdnAuto {
                replace_after_secs: 86_401,
                ..SdnAuto::default()
            },
            "replace_after_secs",
        ),
        (
            SdnAuto {
                no_chassis: (0..65).map(Uuid::from_u128).collect(),
                ..SdnAuto::default()
            },
            "no_chassis",
        ),
    ] {
        assert!(change.validate().unwrap_err().starts_with(bad), "{bad}");
    }
    for ok in [1, 5] {
        assert_eq!(
            SdnAuto {
                centrals: ok,
                replace_after_secs: 300,
                no_central: (0..64).map(Uuid::from_u128).collect(),
                ..SdnAuto::default()
            }
            .validate(),
            Ok(())
        );
    }
}

/// 보기는 노드 이름을 붙이고(지운 노드는 id) 이름 순이다. 자동 관리가 없으면 없다.
#[test]
fn view_names_the_nodes() {
    let mut w = World::new(sdn(SdnPhase::Ready, &[1]), vec![central(1), node(3)]);
    w.record(3, failed(AutoRole::Chassis, 1, Some(5), false));
    w.record(2, failed(AutoRole::Chassis, 1, Some(5), false));
    let v = SdnAutoView::new(&w.sdn, &w.nodes).unwrap();
    let names: Vec<&str> = v.nodes.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names, [id(2).to_string().as_str(), "n3"]);
    assert_eq!(v.spec, SdnAuto::default());
    w.sdn.spec.auto = None;
    assert_eq!(SdnAutoView::new(&w.sdn, &w.nodes), None);
}

/// 하나뿐인 중앙이 죽으면(계획 186): 겹칠 게이트웨이가 있으면 터널까지 끊겼을 때 곧바로, 없으면 `replace_after_secs` 뒤에 다른
/// chassis(중앙이 없어 `Down`)에 새로 세운다.
#[test]
fn a_dead_sole_central_is_rebuilt() {
    let gateway = |n: &mut Node| {
        n.spec.sdn = Some(crate::sdn::NodeSdnConfig {
            gateway: Some(100),
            ..Default::default()
        });
        let ip = n.status.underlay;
        n.status.sdn.as_mut().unwrap().encap_ip = ip;
    };
    let mut nodes = vec![central(1), with_chassis(node(2), ChassisState::Down)];
    for n in &mut nodes {
        n.status.features.push(SDN_FAILOVER.into());
    }
    let mut w = World::new(sdn(SdnPhase::Ready, &[1]), nodes);
    let rebuild = [AutoAction::RebuildCentral { node: id(2) }];
    w.node(1).status.online = false;

    // 게이트웨이가 없으면 시간으로
    w.offline.insert(id(1), NOW - 1799);
    let p = w.plan();
    assert!(central_of(&p).is_empty());
    assert_eq!(
        p.waiting.as_deref(),
        Some(
            "no quorum: 0 of 1 OVN centrals are in the NB and SB clusters; central n1 is offline (29m); it is \
             replaced after 30m"
        )
    );
    w.offline.insert(id(1), NOW - 1800);
    assert_eq!(central_of(&w.plan()), rebuild);

    // 게이트웨이가 있어도 BFD가 없으면(외부 라우터가 없음) 시간으로, 있으면 터널로
    gateway(w.node(1));
    gateway(w.node(2));
    assert_eq!(central_of(&w.plan()), rebuild);
    let old = vec![IpAddr::from([10, 0, 0, 1])];
    w.node(2).status.sdn.as_mut().unwrap().tunnels_up = old.clone();
    let p = w.plan();
    assert!(central_of(&p).is_empty());
    assert!(p.waiting.unwrap().contains("tunnels are up"));
    let n2 = w.node(2).status.sdn.as_mut().unwrap();
    n2.tunnels_up.clear();
    n2.tunnels_down = old;
    w.offline.insert(id(1), NOW);
    assert_eq!(central_of(&w.plan()), rebuild);

    // 유지보수, 옛 버전이 섞임, 후보 없음, 온라인, 중앙이 여럿이면 하지 않는다.
    w.node(1).spec.maintenance = true;
    assert!(central_of(&w.plan()).is_empty());
    w.node(1).spec.maintenance = false;
    let features = std::mem::replace(&mut w.node(1).status.features, vec![SDN_BUILTIN.into()]);
    assert!(central_of(&w.plan()).is_empty());
    w.node(1).status.features = features;
    w.auto().no_central.insert(id(2));
    let p = w.plan();
    assert!(central_of(&p).is_empty());
    assert!(
        p.waiting
            .unwrap()
            .contains("no node can replace central n1")
    );
    w.auto().no_central.clear();
    w.node(1).status.online = true;
    assert!(central_of(&w.plan()).is_empty());
    w.node(1).status.online = false;
    w.sdn.status.centrals.push(SdnCentral {
        node: id(3),
        address: IpAddr::from([10, 0, 0, 3]),
    });
    assert!(central_of(&w.plan()).is_empty());
}
