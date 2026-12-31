//! 리더의 HA 상태 검사 판단(설계 §8.2). 노드가 리스 갱신에 실어 보낸 검사 결과(`Leases.checks`)를 틱마다 보고,
//! 살아 있는 노드에서 `grace_secs` 넘게 실패한 검사에 `on_fail`대로 대응한다. grace는 리더 시계로만 재고, 리더를
//! 잃거나 임기가 바뀌면 처음부터 다시 잰다(안전한 쪽).
//!
//! 같은 검사를 보고한 노드의 과반이 실패하면 노드 문제가 아니라 공유 장비 문제로 보고 경고만 한다(기록 Task 한
//! 번). 자동 관리 검사(`cluster-link-*`)는 늘 경고만 한다. 대응은 모든 노드가 `ha-checks`를 알 때만 하고, 아니면
//! 경고 로그만 남긴다. 자동 대응은 HA VM(`ha_active`)만 한다.
//!
//! 대상 거르기([`Health::blocks`]): 노드 장애 복구·재시작 옮기기·되돌아가기·`migrate`는 그 VM에 영향을 주는
//! `storage`·`vm` 검사가 실패한 노드로 옮기지 않는다(grace·과반과 상관없이).
//!
//! `restart_elsewhere`: 받을 노드가 있는 VM만 리더가 VM status에 끄기 요청(`ha.evict`)을 쓰고, 그 노드의
//! reconciler가 QEMU를 SIGKILL로 끄고 파일 볼륨의 캐시를 내보내고 디스크를 끈 뒤 요청을 거두며 옮겨 달라고 한다
//! (`relocate_from`). 그 뒤는 재시작 옮기기와 같다. 노드가 [`EVICT_TIMEOUT`] 안에 거두지 않으면, 검사가 아직 그
//! 노드에서만 실패하면 노드마다 한 번(임기 안) 전원 끄기 펜싱으로 끄고(없으면 경고만) 요청은 그대로 두며, 이유가
//! 사라졌으면(넘긴 뒤에도) 요청을 거둔다.
//!
//! 다중 조건 검사(계획 82 §8, `when`): 리더가 노드의 잎 결과(`parts`)·노드 레코드·리더가 읽은 전원으로 트리를 3값 평가해
//! ([`crate::ha_tree`]) 참이면 실패(`failing`), 거짓이면 통과, 모름이면 `unknown`(대응·막기 없음)으로 지금 길에 태운다.
//! grace가 지나면 펜싱 안전 규칙([`hatree::decide`])을 지난다: 과반 참 → 경고만, 위험 대응(`fence`·`restart_elsewhere`)은
//! 클러스터에서 10분에 노드 하나(다른 노드는 기다리며 경고 한 번 — 새 리더는 기록 Task로 마지막 때를 잇는다), 리더 자신은
//! 끄지 않는다. BMC가 꺼짐을 알린 노드(`power_off` 참)는 끄기 명령 없이 꺼짐 확인으로 복구한다. 관찰 모드(`observe`)는
//! 아무것도 하지 않고 기록 Task `ha-check-observe`(했을 일)만 실패마다 한 번 쓴다. 모든 노드가 `rule-builder`를 알지 못하면
//! 경고만 한다.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;
use std::time::Duration;

use orbivisor_cluster::types::NodeId;
use orbivisor_cluster::{Cluster, ClusterError, Leases};
use orbivisor_types::alert::Truth;
use orbivisor_types::fence::NodeFenceSpec;
use orbivisor_types::ha_check::tree::{
    self as hatree, HaCondition, HaDecision, WarnReason, is_dangerous,
};
use orbivisor_types::ha_check::{
    AUTO_PREFIX, CheckReport, CheckState, DEFAULT_GRACE_SECS, HaCheck, HaCheckAction, HaCheckRole,
    HaCheckSpec, HaCheckTarget,
};
use orbivisor_types::node::{InterfaceKind, Node, NodeSpec, RULE_BUILDER};
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::is_shared;
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState, TaskStatus};
use orbivisor_types::vm::{HaEvict, PowerState, Vm, VmHaStatus, VmPhase, VmSpec, VmStatus};
use tokio::time::Instant;
use uuid::Uuid;

use crate::alerts::power::PowerRead;
use crate::auth::unix_now;
use crate::ha::{
    Ctx, Pick, PowerFencing, RELOCATE_WINDOW, TASK_FAIL_ATTEMPTS, create, pick, pick_live, ready,
    runs_ha, update_status_checked,
};
use crate::ha_tree::{self, TreeEval};
use crate::placement::Assign;
use crate::scheduler::Inventory;
use crate::score::Scorer;
use crate::vms::{RuleCheck, start_migration};

/// 창 안에서 너무 자주 옮긴 VM을 옮기지 않는다는 `ha.error`의 가운데([`relocated_too_often`]). 실패가 끝나면 지운다.
const NOT_MOVING: &str = " failed; not moving the VM: ";

/// 거절된 마이그레이션을 다시 해 보기까지 기다리는 시간
const MIGRATE_RETRY: Duration = Duration::from_secs(60);

/// 노드가 끄기 요청(`ha.evict`)을 거두기를 기다리는 시간. 지나면 전원 끄기 펜싱으로 끈다(한 번).
pub(crate) const EVICT_TIMEOUT: Duration = Duration::from_secs(20);

/// 한 틱의 검사 상태: 켜진 `HaCheck`와 노드마다 마지막 리스 갱신에 실린 결과
pub struct Health<'a> {
    term: u64,
    checks: Vec<HaCheck>,
    reports: &'a BTreeMap<NodeId, Vec<CheckReport>>,
    /// 다중 조건 검사의 리더 평가((노드, 검사) → 판정과 그것으로 만든 보고). [`Health::report`]는 이것을 돌려준다.
    trees: BTreeMap<(Uuid, String), (TreeEval, CheckReport)>,
    /// 이 리더(자신은 끄지 않는다)
    leader: Uuid,
    /// 리더가 읽은 리스가 오래된 노드의 전원과 그 읽기가 끝난 때(꺼짐 확인 — 리뷰 1 H1)
    power: HashMap<Uuid, PowerRead>,
}

/// 다중 조건 검사 평가의 입력(리더의 HA 틱)
pub(crate) struct TreeInputs<'i> {
    pub nodes: &'i [Node],
    pub now: Instant,
    /// 리더가 리스가 오래된 노드의 펜싱 방법으로 읽은 전원과 읽기가 끝난 때(`power_off` 잎)
    pub power: HashMap<Uuid, PowerRead>,
}

/// 노드의 리스가 오래됐다(갱신을 두 번 넘게 놓침, [`ha_tree::stale_after`]). 이 임기에 갱신을 받은 적이 없으면 오래된 것이다.
pub(crate) fn lease_stale(now: Instant, leases: &Leases, node: &Node) -> bool {
    leases
        .renewed
        .get(&NodeId(node.id))
        .is_none_or(|r| now.saturating_duration_since(*r) >= ha_tree::stale_after(node))
}

/// 다중 조건 검사가 걸린 노드 가운데 리스가 오래된 노드와 그 펜싱 설정(`power_off` 잎이 있는 검사가 있을 때만 — 리더가 전원을
/// 읽는다). 리더 자신, HA 가능하지 않은 노드, 얼린 노드·유지보수 노드(리뷰 1 H6 — 대응하지 않는다)는 뺀다.
pub(crate) fn power_targets(
    cluster: &Cluster,
    nodes: &[Node],
    leases: &Leases,
    now: Instant,
) -> Vec<(Node, Option<NodeFenceSpec>)> {
    let wanted = cluster.list::<HaCheckSpec>().is_ok_and(|(_, checks)| {
        checks
            .iter()
            .any(|c| c.spec.enabled && c.spec.when.as_ref().is_some_and(HaCondition::has_power_off))
    });
    if !wanted {
        return Vec::new();
    }
    let me = cluster.id().0;
    nodes
        .iter()
        .filter(|n| n.id != me && n.status.ha.is_some() && !n.spec.witness)
        .filter(|n| !n.status.frozen() && !n.spec.maintenance)
        .filter(|n| lease_stale(now, leases, n))
        .map(|n| {
            let spec = cluster
                .get::<NodeFenceSpec>(n.id)
                .ok()
                .flatten()
                .map(|f| f.spec);
            (n.clone(), spec)
        })
        .collect()
}

/// 검사 하나의 판단 규칙. 자동 관리 검사는 리소스가 없다(`spec` 없음).
struct Rule<'c> {
    action: HaCheckAction,
    grace: Duration,
    spec: Option<&'c HaCheckSpec>,
}

impl<'a> Health<'a> {
    /// 대상 고르기(배치·균형)용: 다중 조건 검사는 전원 읽기 없이 평가한다(`power_off`는 오래된 노드에서 모름).
    pub(crate) fn load(cluster: &Cluster, leases: &'a Leases) -> Result<Self, ClusterError> {
        let (_, nodes) = cluster.list::<NodeSpec>()?;
        Self::load_with(
            cluster,
            leases,
            TreeInputs {
                nodes: &nodes,
                now: Instant::now(),
                power: HashMap::new(),
            },
        )
    }

    /// 리더의 HA 틱: 다중 조건 검사를 `inputs`(노드·지금·읽은 전원)로 평가한다.
    pub(crate) fn load_with(
        cluster: &Cluster,
        leases: &'a Leases,
        inputs: TreeInputs<'_>,
    ) -> Result<Self, ClusterError> {
        let (_, mut checks) = cluster.list::<HaCheckSpec>()?;
        checks.retain(|c| c.spec.enabled);
        let mut health = Self {
            term: leases.term,
            checks,
            reports: &leases.checks,
            trees: BTreeMap::new(),
            leader: cluster.id().0,
            power: inputs.power.clone(),
        };
        health.evaluate(leases, &inputs);
        Ok(health)
    }

    /// 다중 조건 검사를 HA 가능 노드마다 평가해 둔다.
    fn evaluate(&mut self, leases: &Leases, inputs: &TreeInputs<'_>) {
        for check in self.checks.iter().filter(|c| c.spec.when.is_some()) {
            for node in inputs
                .nodes
                .iter()
                .filter(|n| n.status.ha.is_some() && !n.spec.witness)
            {
                let raw = self
                    .reports
                    .get(&NodeId(node.id))
                    .and_then(|rs| rs.iter().find(|r| r.name == check.name));
                let stale = lease_stale(inputs.now, leases, node);
                if let Some(eval) = ha_tree::evaluate(
                    check,
                    node,
                    raw,
                    stale,
                    inputs.power.get(&node.id).map(|r| &r.seen),
                ) {
                    let report = eval.report(&check.name);
                    self.trees
                        .insert((node.id, check.name.clone()), (eval, report));
                }
            }
        }
    }

    /// 시험용: 켜진 검사와 노드별 보고로 만든다.
    #[cfg(test)]
    pub(crate) fn new(
        checks: Vec<HaCheck>,
        reports: &'a BTreeMap<NodeId, Vec<CheckReport>>,
    ) -> Self {
        Self {
            term: 0,
            checks,
            reports,
            trees: BTreeMap::new(),
            leader: Uuid::nil(),
            power: HashMap::new(),
        }
    }

    /// 다중 조건 검사인지(켜진 것)
    fn is_tree(&self, check: &str) -> bool {
        self.checks
            .iter()
            .any(|c| c.name == check && c.spec.when.is_some())
    }

    /// 노드 `node`의 검사 `check` 결과: 다중 조건 검사는 리더의 평가로 만든 보고, 아니면 노드가 마지막 갱신에 보낸 것
    fn report(&self, node: Uuid, check: &str) -> Option<&CheckReport> {
        if let Some((_, r)) = self.trees.get(&(node, check.to_string())) {
            return Some(r);
        }
        if self.is_tree(check) {
            return None;
        }
        self.reports
            .get(&NodeId(node))?
            .iter()
            .find(|r| r.name == check)
    }

    /// 다중 조건 검사의 평가
    fn tree(&self, node: Uuid, check: &str) -> Option<&TreeEval> {
        self.trees.get(&(node, check.to_string())).map(|(e, _)| e)
    }

    /// 노드마다 모든 검사의 결과([`Health::report`]와 같은 것)
    fn all_reports(&self) -> Vec<(Uuid, &CheckReport)> {
        let mut out: Vec<(Uuid, &CheckReport)> = self
            .reports
            .iter()
            .flat_map(|(node, rs)| rs.iter().map(move |r| (node.0, r)))
            .filter(|(_, r)| !self.is_tree(&r.name))
            .collect();
        out.extend(self.trees.iter().map(|((node, _), (_, r))| (*node, r)));
        out
    }

    fn rule(&self, name: &str) -> Option<Rule<'_>> {
        if let Some(c) = self.checks.iter().find(|c| c.name == name) {
            return Some(Rule {
                action: c.spec.action(),
                grace: Duration::from_secs(u64::from(c.spec.grace_secs)),
                spec: Some(&c.spec),
            });
        }
        name.starts_with(AUTO_PREFIX).then_some(Rule {
            action: HaCheckAction::Warn,
            grace: Duration::from_secs(u64::from(DEFAULT_GRACE_SECS)),
            spec: None,
        })
    }

    /// 노드 `node`로 VM `vm`을 옮기면 안 된다: 그 노드가 `failing`으로 보고한 켜진 `storage`·`vm` 검사 가운데 이
    /// VM에 영향을 주는 것이 있다. 보고가 없는 노드(옛 노드)와 `unknown`은 막지 않는다.
    /// 관찰 모드 검사는 막지 않는다(아무 영향이 없다).
    pub(crate) fn blocks(&self, vm: &Vm, node: &Node, inv: &Inventory) -> bool {
        self.checks
            .iter()
            .filter(|c| matches!(c.spec.role, HaCheckRole::Storage | HaCheckRole::Vm))
            .filter(|c| !c.spec.observe)
            .filter(|c| {
                self.report(node.id, &c.name)
                    .is_some_and(|r| r.state == CheckState::Failing)
            })
            .any(|c| affects(&c.spec, vm, node, inv))
    }

    /// 살아 있는 노드(`alive`) 가운데 검사 `check`를 `ok`·`degraded`·`failing`으로 보고한 노드 수와 그 가운데
    /// `failing`인 수(`failing`, `reporting`). `unknown`은 세지 않는다.
    fn tally(&self, check: &str, alive: &BTreeSet<Uuid>) -> (usize, usize) {
        let mut failing = 0;
        let mut reporting = 0;
        for node in alive {
            match self.report(*node, check).map(|r| r.state) {
                Some(CheckState::Failing) => {
                    failing += 1;
                    reporting += 1;
                }
                Some(CheckState::Ok | CheckState::Degraded) => reporting += 1,
                Some(CheckState::Unknown) | None => {}
            }
        }
        (failing, reporting)
    }

    /// 보고한 노드의 과반이 실패한다(공유 장비 문제로 보고 경고만 한다). 보고한 노드가 하나면 늘 과반이다.
    fn shared(&self, check: &str, alive: &BTreeSet<Uuid>) -> bool {
        let (failing, reporting) = self.tally(check, alive);
        reporting > 0 && failing * 2 > reporting
    }

    /// 끄기 요청의 이유가 아직 맞다: 켜진 검사 `check`의 대응이 아직 `restart_elsewhere`이고(모든 노드가 대응을
    /// 알고 — `everywhere`) 노드 `node`가 실패로 보고하며 공유 실패가 아니다.
    fn still_failing(
        &self,
        check: &str,
        node: Uuid,
        alive: &BTreeSet<Uuid>,
        everywhere: bool,
    ) -> bool {
        everywhere
            && self
                .checks
                .iter()
                // 관찰 모드 검사는 대응하지 않는다(리뷰 1 H4).
                .any(|c| {
                    c.name == check
                        && !c.spec.observe
                        && c.spec.action() == HaCheckAction::RestartElsewhere
                })
            && self
                .report(node, check)
                .is_some_and(|r| r.state == CheckState::Failing)
            && !self.shared(check, alive)
    }
}

/// 검사가 노드 `node`에서 VM `vm`에 영향을 주는지(VM이 그 노드에 있는지는 보지 않는다).
/// - `storage` + `pool`: 디스크가 그 풀에 있다. `storage` + `link`·`ping`: 디스크가 공유 풀에 하나라도 있다.
/// - `vm` + `link`(`ping`의 `via`): NIC의 브리지가 그 인터페이스 뒤([`bridges_behind`])에 있다. `vm` + `via` 없는
///   `ping`: NIC가 하나라도 있다.
/// - `management`: 노드 전체(전원 끄기 대응의 기록용)
/// - `node`(계획 82): 노드 전체
/// - 다중 조건 검사: 트리의 `link`·`ping`·`pool` 잎 가운데 하나라도 위처럼 영향을 주면. 그런 잎이 없으면 노드 전체
pub(crate) fn affects(check: &HaCheckSpec, vm: &Vm, node: &Node, inv: &Inventory) -> bool {
    if let Some(target) = check.target_for(&node.name) {
        return affects_target(check.role, target, vm, node, inv);
    }
    let targets: Vec<HaCheckTarget> = check
        .when
        .as_ref()
        .map(|w| {
            w.node_leaves()
                .into_iter()
                .filter_map(|l| match l {
                    HaCondition::Link { iface } => Some(HaCheckTarget::Link {
                        iface: iface.clone(),
                    }),
                    HaCondition::Ping {
                        addresses,
                        via,
                        need,
                    } => Some(HaCheckTarget::Ping {
                        addresses: addresses.clone(),
                        via: via.clone(),
                        need: *need,
                    }),
                    HaCondition::Pool { name, .. } => {
                        Some(HaCheckTarget::Pool { name: name.clone() })
                    }
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    targets.is_empty()
        || targets
            .iter()
            .any(|t| affects_target(check.role, t, vm, node, inv))
}

fn affects_target(
    role: HaCheckRole,
    target: &HaCheckTarget,
    vm: &Vm,
    node: &Node,
    inv: &Inventory,
) -> bool {
    match (role, target) {
        (HaCheckRole::Management | HaCheckRole::Node, _) => true,
        (HaCheckRole::Storage, target) => vm.spec.disks.iter().any(|disk| {
            let Some(volume) = inv.volumes.iter().find(|v| v.name == disk.volume) else {
                return false;
            };
            match target {
                HaCheckTarget::Pool { name } => &volume.spec.pool == name,
                HaCheckTarget::Link { .. } | HaCheckTarget::Ping { .. } => inv
                    .pools
                    .iter()
                    .any(|p| p.name == volume.spec.pool && is_shared(p)),
            }
        }),
        (HaCheckRole::Vm, HaCheckTarget::Link { iface })
        | (
            HaCheckRole::Vm,
            HaCheckTarget::Ping {
                via: Some(iface), ..
            },
        ) => {
            let behind = bridges_behind(node, iface);
            vm.spec.nics.iter().any(|nic| {
                inv.networks
                    .iter()
                    .find(|n| n.name == nic.network)
                    .is_some_and(|n| {
                        if n.spec.vxlan.is_some() {
                            behind.vxlan
                        } else {
                            behind.bridges.contains(&n.spec.bridge_name())
                        }
                    })
            })
        }
        (HaCheckRole::Vm, HaCheckTarget::Ping { via: None, .. }) => !vm.spec.nics.is_empty(),
        (HaCheckRole::Vm, HaCheckTarget::Pool { .. }) => false,
    }
}

/// 노드 `node`에 자리 잡은(`spec.node`, 켜기로 됨) VM 가운데 검사가 영향을 주는 것(이름 순)
pub(crate) fn affected<'i>(check: &HaCheckSpec, node: &Node, inv: &'i Inventory) -> Vec<&'i Vm> {
    let mut vms: Vec<&Vm> = inv
        .vms
        .iter()
        .filter(|vm| vm.spec.node == Some(node.id) && vm.spec.power == PowerState::Running)
        // 이중화한 VM(계획 177)은 끄거나 옮기면 안 된다. 노드가 못 버티면 상대가 이어 간다.
        .filter(|vm| !vm.status.ft_decides())
        .filter(|vm| affects(check, vm, node, inv))
        .collect();
    vms.sort_by(|a, b| a.name.cmp(&b.name));
    vms
}

/// 인터페이스 뒤의 브리지([`bridges_behind`])
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Behind {
    /// 그 인터페이스 자신(브리지면)과 `master`를 위로 따라간 브리지
    pub bridges: BTreeSet<String>,
    /// 그 인터페이스(또는 그 위)가 노드의 underlay IP를 가졌다: VXLAN 브리지(`oplv*`) 모두가 뒤에 있다.
    pub vxlan: bool,
}

/// 노드가 보고한 인터페이스(`status.interfaces`)로 `iface` 뒤의 브리지를 찾는다: `iface`부터 `master`를 따라
/// 올라가며(포트 → 본딩 → 브리지) 브리지를 모은다. 그 사슬의 인터페이스가 노드의 underlay IP를 가졌으면 VXLAN
/// 네트워크도 그 인터페이스를 지난다.
pub(crate) fn bridges_behind(node: &Node, iface: &str) -> Behind {
    let interfaces = &node.status.interfaces;
    let mut behind = Behind::default();
    let mut seen = BTreeSet::new();
    let mut current = Some(iface.to_string());
    while let Some(name) = current.take() {
        if !seen.insert(name.clone()) {
            break;
        }
        let Some(i) = interfaces.iter().find(|i| i.name == name) else {
            break;
        };
        if i.kind == InterfaceKind::Bridge {
            behind.bridges.insert(i.name.clone());
        }
        if let Some(underlay) = node.status.underlay
            && i.addresses.iter().any(|a| has_address(a, underlay))
        {
            behind.vxlan = true;
        }
        current = i.master.clone();
    }
    behind
}

/// CIDR 문자열(`10.0.0.5/24`)이 주소 `ip`다.
fn has_address(cidr: &str, ip: IpAddr) -> bool {
    let addr = cidr.split('/').next().unwrap_or(cidr);
    addr.parse::<IpAddr>().is_ok_and(|a| a == ip)
}

/// 노드 하나에서 검사 하나가 실패하는 동안의 기록(리더 메모리)
#[derive(Debug, Clone, PartialEq, Eq)]
struct Episode {
    /// 이 리더가 실패를 처음 본 때(grace의 기준)
    since: Instant,
    /// 이 실패에 대응했다(경고·전원 끄기는 한 번, `migrate`는 첫 기록 Task).
    acted: bool,
    /// 옮길 노드가 없다고 경고한 VM(한 번만 경고한다)
    no_target: BTreeSet<Uuid>,
    /// 다중 조건 검사: 다른 노드의 위험 대응 10분 안이라 기다린다고 경고했다(한 번).
    held: bool,
}

impl Episode {
    fn new(since: Instant) -> Self {
        Self {
            since,
            acted: false,
            no_target: BTreeSet::new(),
            held: false,
        }
    }
}

/// 리더의 검사 상태. 리더 자리를 잃거나 임기가 바뀌면 비운다.
#[derive(Debug, Default)]
pub(crate) struct CheckWatch {
    term: u64,
    /// 이번 틱의 살아 있는 노드
    alive: BTreeSet<Uuid>,
    /// (노드, 검사) → 실패 기록
    failing: BTreeMap<(Uuid, String), Episode>,
    /// 공유 실패로 기록한 검사(과반 실패가 이어지는 동안 기록 Task를 다시 쓰지 않는다)
    shared: BTreeSet<String>,
    /// 원본 노드 → 이 리더가 시작한 마이그레이션 Task → VM
    migrating: BTreeMap<Uuid, BTreeMap<Uuid, Uuid>>,
    /// 마이그레이션이 거절된 VM과 마지막으로 거절된 때
    refused: BTreeMap<Uuid, Instant>,
    /// 끄기 요청(`ha.evict`)이 남은 VM. 저장소의 요청으로 맞추므로 새 리더도 이어서 센다.
    evicting: BTreeMap<Uuid, Evict>,
    /// 이 임기에 끄기 요청을 넘긴(전원 끄기 요청 또는 실패 기록) 노드. 노드마다 한 번만 넘긴다.
    escalated: BTreeSet<Uuid>,
    /// 기능이 모자라 대응하지 않는다고 이 임기에 경고했다.
    old_warned: bool,
    /// 다중 조건 검사의 위험 대응을 마지막으로 한 노드와 때(유닉스 ms, 계획 82 §8.3 규칙 5). 새 임기는 기록 Task로 잇는다
    /// ([`CheckWatch::seed`]).
    last_dangerous: Option<(Uuid, i64)>,
    /// 이 임기에 `last_dangerous`를 기록 Task에서 읽었다.
    seeded: bool,
}

impl CheckWatch {
    /// 리더가 아니다.
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    /// 이번 틱의 결과를 본다: 살아 있는 노드(`alive`)가 `failing`으로 보고한 검사는 실패 기록을 (없으면) 지금으로
    /// 시작하고, 아니면(회복, 보고가 사라짐, 노드가 죽음) 지운다. 과반 실패가 끝난 검사는 남은 실패의 grace를
    /// 처음부터 다시 잰다(공유 장비가 돌아오는 동안 늦게 회복한 노드에 대응하지 않게).
    pub(crate) fn observe(&mut self, health: &Health<'_>, alive: BTreeSet<Uuid>, now: Instant) {
        if health.term != self.term {
            *self = Self {
                term: health.term,
                ..Self::default()
            };
        }
        self.alive = alive;
        let mut seen = BTreeSet::new();
        for (node, r) in health.all_reports() {
            if !self.alive.contains(&node) || r.state != CheckState::Failing {
                continue;
            }
            let key = (node, r.name.clone());
            self.failing.entry(key.clone()).or_insert_with(|| {
                tracing::info!(node = %node, check = %r.name, error = ?r.error, "HA check is failing");
                Episode::new(now)
            });
            seen.insert(key);
        }
        self.failing.retain(|(node, check), _| {
            let keep = seen.contains(&(*node, check.clone()));
            if !keep {
                tracing::info!(node = %node, check = %check, "HA check is no longer failing");
            }
            keep
        });
        let ended: Vec<String> = self
            .shared
            .iter()
            .filter(|c| !health.shared(c, &self.alive))
            .cloned()
            .collect();
        for check in ended {
            tracing::info!(check = %check, "HA check is no longer failing on most nodes");
            self.shared.remove(&check);
            for ((_, c), episode) in &mut self.failing {
                if *c == check {
                    *episode = Episode::new(now);
                }
            }
        }
    }

    /// 새 임기의 첫 틱: 다중 조건 검사의 위험 대응 기록 Task(`ha-check` — `fence`·`restart_elsewhere`) 가운데 마지막 것의 노드와
    /// 끝난 때를 `last_dangerous`로 읽는다(리더가 바뀌어도 10분에 노드 하나를 지킨다). 읽지 못하면 다음 틱에 다시.
    pub(crate) fn seed(&mut self, cluster: &Cluster) {
        if self.seeded {
            return;
        }
        let Ok((_, tasks)) = cluster.list::<TaskSpec>() else {
            return;
        };
        let seen = last_dangerous(&tasks);
        if let Some(seen) = seen
            && self.last_dangerous.is_none_or(|(_, at)| at < seen.1)
        {
            self.last_dangerous = Some(seen);
        }
        self.seeded = true;
    }

    /// 이 리더가 시작한 마이그레이션이 끝났거나 없어졌으면 뺀다.
    fn prune(&mut self, cluster: &Cluster) {
        for tasks in self.migrating.values_mut() {
            tasks.retain(|task, _| {
                matches!(cluster.get::<TaskSpec>(*task), Ok(Some(t)) if !t.status.state.is_finished())
            });
        }
        self.migrating.retain(|_, tasks| !tasks.is_empty());
    }
}

/// 위험 대응 기록 Task(`ha-check` — `fence`·`restart_elsewhere`) 가운데 마지막 것의 노드와 끝난 때(ms). 검사의 종류·켜짐과
/// 상관없이 모두 본다(리뷰 1 H3 — 그 뒤 꺼지거나 지운 검사, 한 조건 검사의 대응도 10분 간격에 든다).
fn last_dangerous(tasks: &[Task]) -> Option<(Uuid, i64)> {
    tasks
        .iter()
        .filter_map(|t| match &t.spec.op {
            TaskOp::HaCheck { action, .. } if is_dangerous(*action) => {
                Some((t.spec.node, t.status.finished_at? as i64))
            }
            _ => None,
        })
        .max_by_key(|(_, at)| *at)
}

/// 노드가 아직 거두지 않은 끄기 요청(리더 메모리)
#[derive(Debug, Clone, PartialEq, Eq)]
struct Evict {
    node: Uuid,
    check: String,
    /// 이 리더가 요청을 처음 본 때([`EVICT_TIMEOUT`]의 기준)
    at: Instant,
    /// 시간이 지나 넘겼다(전원 끄기 요청 또는 실패 기록, 한 번만).
    escalated: bool,
}

/// [`decide`]의 판단
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Decision {
    /// 경고만(경고 로그 + 기록 Task)
    Warn {
        node: Uuid,
        check: String,
        detail: String,
    },
    /// 보고한 `reporting`개 노드 가운데 `failing`개가 실패한다: 공유 실패로 보고 경고만 한다. `node`는 기록
    /// Task의 대상(실패한 노드 하나)이다.
    Shared {
        node: Uuid,
        check: String,
        failing: usize,
        reporting: usize,
    },
    /// 영향받는 HA VM(`vms`)을 라이브 마이그레이션한다. `unprotected`는 영향받는 HA 아닌 VM 수다.
    Migrate {
        node: Uuid,
        check: String,
        vms: Vec<Uuid>,
        unprotected: usize,
        detail: String,
    },
    /// 영향받는 HA VM(`vms`)을 그 노드에서 끄게 하고 다른 노드에서 켠다. `unprotected`는 영향받는 HA 아닌 VM
    /// 수다.
    RestartElsewhere {
        node: Uuid,
        check: String,
        vms: Vec<Uuid>,
        unprotected: usize,
        detail: String,
    },
    /// 노드 전원을 끈다.
    Fence {
        node: Uuid,
        check: String,
        detail: String,
    },
    /// 다중 조건 검사: BMC가 노드 전원이 꺼졌다고 답했다(`power_off` 참). 끄기 명령 없이 꺼짐 확인으로 복구한다.
    PoweredOff {
        node: Uuid,
        check: String,
        detail: String,
    },
    /// 다중 조건 검사: 다른 노드의 위험 대응 10분 안이라 기다린다(경고 한 번, 그 뒤 다시 판단한다).
    Held {
        node: Uuid,
        check: String,
        detail: String,
    },
    /// 관찰 모드: 대응하지 않고 했을 일(`would`)만 기록한다.
    Observe {
        node: Uuid,
        check: String,
        would: HaCheckAction,
        detail: String,
        branches: Vec<String>,
        leaves: Vec<String>,
    },
}

/// 지금 시각(유닉스 ms — 다중 조건 검사의 위험 대응 간격)
fn wall_ms() -> i64 {
    orbivisor_types::task::now_ms() as i64
}

/// 관찰 기록의 "했을 일" 문구
fn would_text(action: HaCheckAction, powered_off: bool, vms: &[String]) -> String {
    let list = |what: &str| {
        if vms.is_empty() {
            format!("would {what} (no affected HA VMs now)")
        } else {
            format!("would {what}: {}", vms.join(", "))
        }
    };
    match action {
        HaCheckAction::Warn => "would only warn".into(),
        HaCheckAction::Fence | HaCheckAction::RestartElsewhere if powered_off => {
            "would recover the HA VMs without a power-off: the BMC reports the node is off".into()
        }
        HaCheckAction::Fence => "would power off the node".into(),
        HaCheckAction::Migrate => list("migrate the HA VMs"),
        HaCheckAction::RestartElsewhere => list("restart the HA VMs elsewhere"),
    }
}

/// grace가 지난 실패에 할 일. 경고·전원 끄기는 실패마다 한 번, `migrate`·`restart_elsewhere`는 옮길 VM이 남은
/// 동안 틱마다 낸다. 과반 실패면 검사마다 한 번 [`Decision::Shared`]만 낸다. 모든 노드가 `ha-checks`를 알지
/// 못하면(`everywhere`가 아님) 모두 경고다.
pub(crate) fn decide(
    health: &Health<'_>,
    inv: &Inventory,
    watch: &CheckWatch,
    now: Instant,
    everywhere: bool,
) -> Vec<Decision> {
    let mut out = vec![];
    let mut shared = BTreeSet::new();
    // 다중 조건 검사: 모든 노드가 `rule-builder`를 알아야 대응한다. 이 틱에 위험 대응을 낸 노드(한 번에 하나).
    let trees_everywhere = inv
        .nodes
        .iter()
        .all(|n| n.status.features.iter().any(|f| f == RULE_BUILDER));
    let now_ms = wall_ms();
    let mut claimed: Option<Uuid> = None;
    for ((node, check), episode) in &watch.failing {
        let Some(rule) = health.rule(check) else {
            continue;
        };
        if now.saturating_duration_since(episode.since) < rule.grace {
            continue;
        }
        if let Some(spec) = rule.spec.filter(|s| s.when.is_some()) {
            decide_tree(
                &mut out,
                TreeCase {
                    health,
                    inv,
                    watch,
                    node: *node,
                    check,
                    episode,
                    spec,
                    action: if everywhere && trees_everywhere {
                        rule.action
                    } else {
                        HaCheckAction::Warn
                    },
                    now_ms,
                    since_ms: now_ms
                        - now.saturating_duration_since(episode.since).as_millis() as i64,
                },
                &mut shared,
                &mut claimed,
            );
            continue;
        }
        if health.shared(check, &watch.alive) {
            if !watch.shared.contains(check) && shared.insert(check.clone()) {
                let (failing, reporting) = health.tally(check, &watch.alive);
                out.push(Decision::Shared {
                    node: *node,
                    check: check.clone(),
                    failing,
                    reporting,
                });
            }
            continue;
        }
        let detail = health
            .report(*node, check)
            .and_then(|r| r.error.clone())
            .unwrap_or_else(|| "failing".into());
        let action = if everywhere {
            rule.action
        } else {
            HaCheckAction::Warn
        };
        match (action, rule.spec) {
            (HaCheckAction::Migrate | HaCheckAction::RestartElsewhere, Some(spec)) => {
                let Some(n) = inv.nodes.iter().find(|n| n.id == *node) else {
                    continue;
                };
                let (ha, other): (Vec<&Vm>, Vec<&Vm>) = affected(spec, n, inv)
                    .into_iter()
                    .partition(|vm| vm.spec.ha_active());
                let (node, check, vms, unprotected) = (
                    *node,
                    check.clone(),
                    ha.iter().map(|vm| vm.id).collect(),
                    other.len(),
                );
                out.push(if action == HaCheckAction::Migrate {
                    Decision::Migrate {
                        node,
                        check,
                        vms,
                        unprotected,
                        detail,
                    }
                } else {
                    Decision::RestartElsewhere {
                        node,
                        check,
                        vms,
                        unprotected,
                        detail,
                    }
                });
            }
            _ if episode.acted => {}
            (HaCheckAction::Fence, _) => out.push(Decision::Fence {
                node: *node,
                check: check.clone(),
                detail,
            }),
            _ => out.push(Decision::Warn {
                node: *node,
                check: check.clone(),
                detail,
            }),
        }
    }
    out
}

/// 다중 조건 검사 하나의 grace가 지난 실패
struct TreeCase<'h, 'a> {
    health: &'h Health<'a>,
    inv: &'h Inventory,
    watch: &'h CheckWatch,
    node: Uuid,
    check: &'h String,
    episode: &'h Episode,
    spec: &'h HaCheckSpec,
    /// 대응(기능이 모자라면 `warn`)
    action: HaCheckAction,
    now_ms: i64,
    /// 이 실패의 grace가 시작한 때(유닉스 ms — 꺼짐 확인의 읽기는 이 뒤에 끝나야 한다)
    since_ms: i64,
}

/// 다중 조건 검사의 판단(계획 82 §8.3): 펜싱 안전 규칙([`hatree::decide`] — 과반 참은 경고만, 위험 대응은 클러스터에서 10분에
/// 노드 하나, 리더 자신은 끄지 않음)을 지나 지금 길의 판단을 낸다. 관찰 모드는 했을 일만([`Decision::Observe`]).
fn decide_tree(
    out: &mut Vec<Decision>,
    c: TreeCase<'_, '_>,
    shared: &mut BTreeSet<String>,
    claimed: &mut Option<Uuid>,
) {
    let TreeCase {
        health,
        inv,
        watch,
        node,
        check,
        episode,
        spec,
        action,
        now_ms,
        since_ms,
    } = c;
    // 얼린 노드(호스트 종료 정책)·유지보수 노드에는 대응하지 않는다(리뷰 1 H6).
    if inv
        .nodes
        .iter()
        .find(|n| n.id == node)
        .is_some_and(|n| n.status.frozen() || n.spec.maintenance)
    {
        return;
    }
    let (failing, reporting) = health.tally(check, &watch.alive);
    let last = match *claimed {
        Some(other) if other != node => Some(now_ms),
        _ => watch
            .last_dangerous
            .filter(|(n, _)| *n != node)
            .map(|(_, at)| at),
    };
    let decision = hatree::decide(
        Truth::True,
        action,
        failing,
        reporting,
        last,
        node == health.leader,
        now_ms,
    );
    let eval = health.tree(node, check);
    // BMC 꺼짐(`power_off` 참)은 노드가 스스로 꺼질 때(`fence_after`)가 지났고 grace 시작 뒤에 시작해 몇 초 안에 끝난, 모든
    // 방법이 꺼짐이라 답한 읽기일 때만 꺼짐 확인으로 쓴다(리뷰 1 H1·리뷰 2 — [`PowerRead::fresh_off`]).
    let off_seen = eval.is_some_and(|e| e.powered_off);
    let powered_off = off_seen
        && health
            .power
            .get(&node)
            .is_some_and(|r| r.fresh_off(since_ms, now_ms));
    let detail = health
        .report(node, check)
        .and_then(|r| r.error.clone())
        .unwrap_or_else(|| "condition met".into());
    let affected_ha = || -> (Vec<Uuid>, Vec<String>, usize) {
        let Some(n) = inv.nodes.iter().find(|n| n.id == node) else {
            return (vec![], vec![], 0);
        };
        let (ha, other): (Vec<&Vm>, Vec<&Vm>) = affected(spec, n, inv)
            .into_iter()
            .partition(|vm| vm.spec.ha_active());
        (
            ha.iter().map(|vm| vm.id).collect(),
            ha.iter().map(|vm| vm.name.clone()).collect(),
            other.len(),
        )
    };
    if spec.observe {
        if episode.acted {
            return;
        }
        let (would, why) = match decision {
            HaDecision::Nothing => return,
            HaDecision::Respond => {
                let (_, names, _) = affected_ha();
                (action, would_text(action, powered_off, &names))
            }
            HaDecision::Warn(WarnReason::Action) => (HaCheckAction::Warn, would_text(HaCheckAction::Warn, false, &[])),
            HaDecision::Warn(WarnReason::Shared) => (
                HaCheckAction::Warn,
                format!("would only warn: true on {failing} of {reporting} nodes (shared failure)"),
            ),
            HaDecision::Warn(WarnReason::OneAtATime) => (
                HaCheckAction::Warn,
                "would wait: another node was handled by a multi-condition check in the last 10 minutes".into(),
            ),
            HaDecision::Warn(WarnReason::Leader) => (
                HaCheckAction::Warn,
                "would only warn: the node is the leader and cannot power itself off".into(),
            ),
        };
        let eval = eval.cloned();
        out.push(Decision::Observe {
            node,
            check: check.clone(),
            would,
            detail: format!("{detail}; {why}"),
            branches: eval
                .as_ref()
                .map(|e| e.branches.clone())
                .unwrap_or_default(),
            leaves: eval
                .map(|e| e.leaves.into_iter().map(|(_, text)| text).collect())
                .unwrap_or_default(),
        });
        return;
    }
    match decision {
        HaDecision::Nothing => {}
        HaDecision::Warn(WarnReason::Shared) => {
            if !watch.shared.contains(check) && shared.insert(check.clone()) {
                out.push(Decision::Shared {
                    node,
                    check: check.clone(),
                    failing,
                    reporting,
                });
            }
        }
        HaDecision::Warn(WarnReason::OneAtATime) => {
            if !episode.acted && !episode.held {
                out.push(Decision::Held {
                    node,
                    check: check.clone(),
                    detail: format!(
                        "{detail}; another node was handled by a multi-condition HA check in the last 10 minutes; waiting"
                    ),
                });
            }
        }
        HaDecision::Warn(reason) => {
            if !episode.acted {
                let detail = if reason == WarnReason::Leader {
                    format!("{detail}; the node is the leader and cannot power itself off")
                } else {
                    detail
                };
                out.push(Decision::Warn {
                    node,
                    check: check.clone(),
                    detail,
                });
            }
        }
        HaDecision::Respond => {
            if is_dangerous(action) {
                // 새 리더가 마지막 위험 대응을 기록 Task에서 아직 읽지 못했으면 기다린다(리뷰 1 H2 — 10분 간격을 잇지 못함).
                if !watch.seeded {
                    if !episode.acted && !episode.held {
                        out.push(Decision::Held {
                            node,
                            check: check.clone(),
                            detail: format!(
                                "{detail}; the new leader has not read the last dangerous HA response yet; waiting"
                            ),
                        });
                    }
                    return;
                }
                // 꺼짐을 본 읽기가 오래됐으면 새 읽기(5초마다)를 기다린다(끄기 명령도, 꺼짐 확인도 하지 않음).
                if off_seen && !powered_off {
                    return;
                }
                *claimed = Some(node);
                if powered_off {
                    if !episode.acted {
                        out.push(Decision::PoweredOff {
                            node,
                            check: check.clone(),
                            detail,
                        });
                    }
                    return;
                }
            }
            match action {
                HaCheckAction::Migrate | HaCheckAction::RestartElsewhere => {
                    let (vms, _, unprotected) = affected_ha();
                    let check = check.clone();
                    out.push(if action == HaCheckAction::Migrate {
                        Decision::Migrate {
                            node,
                            check,
                            vms,
                            unprotected,
                            detail,
                        }
                    } else {
                        Decision::RestartElsewhere {
                            node,
                            check,
                            vms,
                            unprotected,
                            detail,
                        }
                    });
                }
                _ if episode.acted => {}
                HaCheckAction::Fence => out.push(Decision::Fence {
                    node,
                    check: check.clone(),
                    detail,
                }),
                HaCheckAction::Warn => out.push(Decision::Warn {
                    node,
                    check: check.clone(),
                    detail,
                }),
            }
        }
    }
}

/// 리스·대상 고르기에 쓰는 것
pub(crate) struct Place<'a> {
    pub inv: &'a Inventory,
    pub leases: &'a Leases,
    /// 대상 고르기의 부하 점수(부하 요약과 정책)
    pub scorer: Scorer<'a>,
    pub now: Instant,
    pub b: Instant,
}

/// [`decide`]의 판단대로 한다.
pub(crate) async fn react(
    ctx: Ctx<'_>,
    decisions: Vec<Decision>,
    watch: &mut CheckWatch,
    power: &mut PowerFencing,
    health: &Health<'_>,
    place: Place<'_>,
    everywhere: bool,
) {
    watch.prune(ctx.cluster);
    follow_evictions(ctx, watch, power, health, place.inv, place.now, everywhere).await;
    clear_check_errors(ctx, watch, place.inv).await;
    if !everywhere && !decisions.is_empty() && !watch.old_warned {
        tracing::warn!(
            "some nodes do not support HA checks yet; failing HA checks only warn until every node is upgraded"
        );
        watch.old_warned = true;
    }
    for decision in decisions {
        // 첫 위험 대응은 클러스터의 마지막 위험 대응이 된다(다중 조건 검사는 10분에 노드 하나 — 리뷰 1 H3: 검사 종류와
        // 상관없이 잇는다, 새 리더가 기록 Task에서 읽는 것과 같게).
        let dangerous = match &decision {
            Decision::Fence { node, check, .. }
            | Decision::RestartElsewhere { node, check, .. }
            | Decision::PoweredOff { node, check, .. } => {
                let key = (*node, check.clone());
                watch
                    .failing
                    .get(&key)
                    .is_some_and(|e| !e.acted)
                    .then_some(key)
            }
            _ => None,
        };
        match decision {
            Decision::PoweredOff {
                node,
                check,
                detail,
            } => {
                let name = node_name(place.inv, node);
                let mut vms: Vec<String> = place
                    .inv
                    .vms
                    .iter()
                    .filter(|vm| runs_ha(vm, node))
                    .map(|vm| vm.name.clone())
                    .collect();
                vms.sort();
                tracing::warn!(node = %name, check = %check, "HA check: the BMC reports the node is off; recovering its HA VMs without a power-off");
                power.confirm_off(
                    node,
                    format!("HA check {check}: the BMC reports the node is off"),
                    place.leases.term,
                );
                let detail = format!(
                    "{detail}; the BMC reports the node is off; recovering its HA VMs without a power-off"
                );
                record_check(ctx, node, &check, HaCheckAction::Fence, vms, detail, true).await;
                watch.acted(node, &check);
            }
            Decision::Held {
                node,
                check,
                detail,
            } => {
                tracing::warn!(node = %node_name(place.inv, node), check = %check, "HA check failed, but another node was handled by a multi-condition check in the last 10 minutes; waiting");
                record_check(ctx, node, &check, HaCheckAction::Warn, vec![], detail, true).await;
                if let Some(e) = watch.failing.get_mut(&(node, check)) {
                    e.held = true;
                }
            }
            Decision::Observe {
                node,
                check,
                would,
                detail,
                branches,
                leaves,
            } => {
                tracing::info!(node = %node_name(place.inv, node), check = %check, would = %would, "HA check (observe mode) is true; recording what it would have done");
                record_observe(ctx, node, &check, would, branches, leaves, detail).await;
                watch.acted(node, &check);
            }
            Decision::Shared {
                node,
                check,
                failing,
                reporting,
            } => {
                let detail = format!(
                    "failing on {failing} of {reporting} nodes; treating it as a shared failure"
                );
                tracing::warn!(check = %check, failing, reporting, "HA check fails on most nodes; only warning");
                record_check(ctx, node, &check, HaCheckAction::Warn, vec![], detail, true).await;
                watch.shared.insert(check);
            }
            Decision::Warn {
                node,
                check,
                detail,
            } => {
                tracing::warn!(node = %node_name(place.inv, node), check = %check, detail = %detail, "HA check failed");
                record_check(ctx, node, &check, HaCheckAction::Warn, vec![], detail, true).await;
                watch.acted(node, &check);
            }
            Decision::Fence {
                node,
                check,
                detail,
            } => fence(ctx, watch, power, place.inv, node, check, detail).await,
            Decision::Migrate {
                node,
                check,
                vms,
                unprotected,
                detail,
            } => {
                let detail = if unprotected > 0 {
                    format!("{detail}; also affects {unprotected} VMs without HA")
                } else {
                    detail
                };
                migrate(ctx, watch, health, &place, node, check, vms, detail).await;
            }
            Decision::RestartElsewhere {
                node,
                check,
                vms,
                unprotected,
                detail,
            } => {
                let reason = format!("HA check {check} failed: {detail}");
                let detail = if unprotected > 0 {
                    format!("{detail}; also affects {unprotected} VMs without HA")
                } else {
                    detail
                };
                restart_elsewhere(ctx, watch, health, &place, node, check, vms, reason, detail)
                    .await;
            }
        }
        if let Some(key) = dangerous
            && watch.failing.get(&key).is_some_and(|e| e.acted)
        {
            watch.last_dangerous = Some((key.0, wall_ms()));
        }
    }
}

impl CheckWatch {
    fn acted(&mut self, node: Uuid, check: &str) {
        if let Some(e) = self.failing.get_mut(&(node, check.to_string())) {
            e.acted = true;
        }
    }

    /// 거절된 마이그레이션을 아직 다시 하지 않을 VM
    fn waiting(&self, vm: Uuid, now: Instant) -> bool {
        self.refused
            .get(&vm)
            .is_some_and(|at| now.saturating_duration_since(*at) < MIGRATE_RETRY)
    }
}

fn node_name(inv: &Inventory, node: Uuid) -> String {
    inv.nodes
        .iter()
        .find(|n| n.id == node)
        .map_or_else(|| node.to_string(), |n| n.name.clone())
}

/// 노드 전원 끄기: `NodeFence`가 있으면 전원 끄기 펜싱에 요청한다(다음 틱에 끄고, 꺼짐을 확인하면 노드 장애처럼
/// 모든 HA VM을 옮긴다). 없으면 경고와 실패 기록 Task.
async fn fence(
    ctx: Ctx<'_>,
    watch: &mut CheckWatch,
    power: &mut PowerFencing,
    inv: &Inventory,
    node: Uuid,
    check: String,
    detail: String,
) {
    let name = node_name(inv, node);
    let mut vms: Vec<String> = inv
        .vms
        .iter()
        .filter(|vm| runs_ha(vm, node))
        .map(|vm| vm.name.clone())
        .collect();
    vms.sort();
    let (detail, ok) = match ctx.cluster.get::<NodeFenceSpec>(node) {
        Ok(Some(_)) if node == ctx.cluster.id().0 => {
            tracing::warn!(node = %name, check = %check, "HA check failed on the leader; it cannot power itself off");
            (
                format!("{detail}; the node is the leader and cannot power itself off"),
                false,
            )
        }
        Ok(Some(_)) => {
            tracing::warn!(node = %name, check = %check, detail = %detail, "HA check failed; requesting a power-off of the node");
            power.request(node, format!("HA check {check} failed"));
            (format!("{detail}; requested a power-off of the node"), true)
        }
        Ok(None) => {
            tracing::warn!(node = %name, check = %check, "HA check failed but the node has no power fencing");
            (format!("{detail}; no power fencing configured"), false)
        }
        Err(e) => {
            tracing::warn!(node = %name, error = %e, "cannot read power fencing settings; will retry");
            return;
        }
    };
    record_check(ctx, node, &check, HaCheckAction::Fence, vms, detail, ok).await;
    watch.acted(node, &check);
}

/// 영향받는 HA VM을 이름 순으로 라이브 마이그레이션한다. 원본 노드마다 진행 중 Task는 `ha_start_concurrency`개까지
/// (나머지는 다음 틱), 옮기는 중이거나 실행 중이 아닌 VM은 건너뛴다. 창 안에서 이미 `max_relocate`번 옮긴 VM은
/// 옮기지 않고 `ha.error`를 남긴다. 대상은 그 노드가 아니고 리스가 살아 있으며 같은 검사가 막지 않는 노드다.
/// 시작하면 옮긴 기록(`relocations`, `relocated_from`)을 더한다. 첫 대응과 VM을 옮기기 시작한 틱에 기록 Task를 쓴다.
#[allow(clippy::too_many_arguments)]
async fn migrate(
    ctx: Ctx<'_>,
    watch: &mut CheckWatch,
    health: &Health<'_>,
    place: &Place<'_>,
    node: Uuid,
    check: String,
    vms: Vec<Uuid>,
    detail: String,
) {
    let inv = place.inv;
    let scorer = place.scorer;
    let limit = match crate::settings::current(ctx.cluster) {
        Ok(s) => s.spec.ha_start_concurrency(),
        Err(e) => {
            tracing::warn!(error = %e, "cannot read cluster settings; will retry");
            return;
        }
    };
    let in_flight: BTreeSet<Uuid> = watch
        .migrating
        .values()
        .flat_map(|tasks| tasks.values().copied())
        .collect();
    let mut assign = Assign::default();
    let mut started = vec![];
    let mut no_target = vec![];
    for vm in vms
        .iter()
        .filter_map(|id| inv.vms.iter().find(|vm| vm.id == *id))
    {
        if vm.status.phase != VmPhase::Running
            || vm.status.migration.is_some()
            || in_flight.contains(&vm.id)
            || watch.waiting(vm.id, place.now)
        {
            continue;
        }
        let unix = unix_now();
        if relocated_too_often(ctx, vm, &check, unix).await {
            continue;
        }
        if watch.migrating.get(&node).map_or(0, BTreeMap::len) >= limit {
            continue;
        }
        let eligible = |n: &Node| {
            n.id != node && ready(place.now, place.b, place.leases, n) && !health.blocks(vm, n, inv)
        };
        // 라이브 마이그레이션이므로 복제본이 있는 노드도 받는다. CPU는 켤 때 기록한 것으로 본다.
        let target = match pick_live(vm, inv, &assign, eligible, &scorer) {
            Pick::Node(t) | Pick::Violating(t, _) => t,
            Pick::NoNode(_) | Pick::NoGpu(_) | Pick::Blocked(_) => {
                no_target.push(vm);
                continue;
            }
        };
        match start_migration(
            ctx.state,
            vm.id,
            target,
            None,
            vm.spec.node,
            RuleCheck::Enforce,
        )
        .await
        {
            Ok((task, _)) => {
                tracing::warn!(vm = %vm.name, check = %check, to = %node_name(inv, target), task = %task.id, "HA check failed; migrating the VM");
                watch
                    .migrating
                    .entry(node)
                    .or_default()
                    .insert(task.id, vm.id);
                watch.refused.remove(&vm.id);
                assign.place(vm.id, target);
                started.push(vm.name.clone());
                count_relocation(ctx, vm, node, unix).await;
            }
            Err(e) => {
                if watch.refused.insert(vm.id, place.now).is_none() {
                    tracing::info!(vm = %vm.name, node = %target, error = %e.message, "HA check migration refused");
                }
            }
        }
    }
    let Some(episode) = watch.failing.get_mut(&(node, check.clone())) else {
        return;
    };
    for vm in no_target {
        if episode.no_target.insert(vm.id) {
            tracing::warn!(vm = %vm.name, check = %check, "HA check failed but no node can take the VM");
        }
    }
    if episode.acted && started.is_empty() {
        return;
    }
    episode.acted = true;
    record_check(
        ctx,
        node,
        &check,
        HaCheckAction::Migrate,
        started,
        detail,
        true,
    )
    .await;
}

/// 창 안에서 이미 `max_relocate`번 옮긴 VM이면 옮기지 않고 `ha.error`를 남긴다(같으면 다시 쓰지 않는다). 그러면
/// true다.
async fn relocated_too_often(ctx: Ctx<'_>, vm: &Vm, check: &str, unix: u64) -> bool {
    let policy = vm.spec.ha.clone().unwrap_or_default();
    let mut ha = vm.status.ha.clone().unwrap_or_default();
    ha.relocations
        .retain(|at| at.saturating_add(RELOCATE_WINDOW.as_secs()) > unix);
    if ha.relocations.len() < usize::from(policy.max_relocate) {
        return false;
    }
    let error = format!(
        "HA check {check}{NOT_MOVING}gave up after {} relocations",
        ha.relocations.len()
    );
    if vm.status.ha.as_ref().and_then(|h| h.error.as_ref()) != Some(&error) {
        tracing::warn!(vm = %vm.name, check = %check, error = %error, "not moving HA VM");
        let status = VmStatus {
            ha: Some(VmHaStatus {
                error: Some(error),
                ..vm.status.ha.clone().unwrap_or_default()
            }),
            ..vm.status.clone()
        };
        if let Err(e) = update_status_checked::<VmSpec>(ctx, vm.id, vm.revision, &status).await {
            tracing::info!(vm = %vm.name, error = %e, "cannot record HA error; will retry");
        }
    }
    true
}

/// 영향받는 HA VM마다(이름 순) 그 노드에 끄기 요청(`ha.evict`)을 쓴다. 이미 요청했거나 옮겨 달라고 했거나
/// 마이그레이션 중인 VM은 건너뛰고, 창 안에서 이미 `max_relocate`번 옮긴 VM은 끄지 않고 `ha.error`만 남긴다(끄면
/// 포기로 멈추지만, 그대로 두면 스토리지가 돌아올 때 산다). 받을 노드(그 노드가 아니고 리스가 살아 있으며 같은
/// 검사가 막지 않는 노드, 앞 VM과 앞서 요청한 VM이 갈 곳을 셈)가 없는 VM도 끄지 않는다(끄면 켤 곳 없이 꺼진 채
/// 남는다 — 한 번 경고). 그 노드의 reconciler가 끄고 옮겨 달라고 하면 재시작 옮기기([`crate::ha`]의 `relocate`)가 같은
/// 검사가 실패하지 않는 노드로 옮기며 `max_relocate`에 센다. 첫 대응과 요청을 쓴 틱에 기록 Task를 쓴다.
#[allow(clippy::too_many_arguments)]
async fn restart_elsewhere(
    ctx: Ctx<'_>,
    watch: &mut CheckWatch,
    health: &Health<'_>,
    place: &Place<'_>,
    node: Uuid,
    check: String,
    vms: Vec<Uuid>,
    reason: String,
    detail: String,
) {
    let inv = place.inv;
    let scorer = place.scorer;
    let mut assign = Assign::default();
    let mut started = vec![];
    let mut no_target = vec![];
    for vm in vms
        .iter()
        .filter_map(|id| inv.vms.iter().find(|vm| vm.id == *id))
    {
        let ha = vm.status.ha.clone().unwrap_or_default();
        let eligible = |n: &Node| {
            n.id != node && ready(place.now, place.b, place.leases, n) && !health.blocks(vm, n, inv)
        };
        if ha.evict.is_some() || ha.relocate_from.is_some() {
            // 앞서 요청한 VM도 갈 곳을 센다(아직 이 노드에 있다).
            if let Pick::Node(t) | Pick::Violating(t, _) = pick(
                vm,
                inv,
                &assign,
                eligible,
                &scorer,
                false,
                crate::scheduler::Admission::Normal,
            ) {
                assign.place(vm.id, t);
            }
            continue;
        }
        if vm.status.migration.is_some() {
            continue;
        }
        let unix = unix_now();
        if relocated_too_often(ctx, vm, &check, unix).await {
            continue;
        }
        // 끈 뒤 다른 노드에서 다시 켜므로(재시작 옮기기) 디스크가 있는 노드만 받는다.
        let target = match pick(
            vm,
            inv,
            &assign,
            eligible,
            &scorer,
            false,
            crate::scheduler::Admission::Normal,
        ) {
            Pick::Node(t) | Pick::Violating(t, _) => t,
            Pick::NoNode(_) | Pick::NoGpu(_) | Pick::Blocked(_) => {
                no_target.push(vm);
                continue;
            }
        };
        let status = VmStatus {
            ha: Some(VmHaStatus {
                evict: Some(HaEvict {
                    from: node,
                    check: check.clone(),
                    reason: reason.clone(),
                    at: unix,
                }),
                ..ha
            }),
            ..vm.status.clone()
        };
        match update_status_checked::<VmSpec>(ctx, vm.id, vm.revision, &status).await {
            Ok(_) => {
                tracing::warn!(vm = %vm.name, node = %node_name(inv, node), check = %check, "HA check failed; asking the node to stop the VM so it can restart elsewhere");
                watch.evicting.insert(
                    vm.id,
                    Evict {
                        node,
                        check: check.clone(),
                        at: place.now,
                        escalated: false,
                    },
                );
                assign.place(vm.id, target);
                started.push(vm.name.clone());
            }
            Err(e) => {
                tracing::info!(vm = %vm.name, error = %e, "cannot ask the node to stop the VM; will retry");
            }
        }
    }
    let Some(episode) = watch.failing.get_mut(&(node, check.clone())) else {
        return;
    };
    // 받을 노드가 없어 아무것도 요청하지 않았으면 경고만 한다(빈 기록 Task를 쓰지 않는다).
    let waiting = !no_target.is_empty();
    for vm in no_target {
        if episode.no_target.insert(vm.id) {
            tracing::warn!(vm = %vm.name, check = %check, "HA check failed but no node can take the VM; leaving it running");
        }
    }
    if started.is_empty() && (episode.acted || waiting) {
        return;
    }
    episode.acted = true;
    record_check(
        ctx,
        node,
        &check,
        HaCheckAction::RestartElsewhere,
        started,
        detail,
        true,
    )
    .await;
}

/// 끄기 요청을 따라간다: 저장소에 남은 요청(VM이 아직 그 노드에 있고 켜기로 됨)으로 목록을 맞추고(거둬졌거나
/// 옮겨졌거나 꺼진 VM은 뺀다), [`EVICT_TIMEOUT`] 안에 거두지 않은 요청은 이유를 다시 본다: 검사가 아직 그
/// 노드에서만 실패하고 대응이 그대로면([`Health::still_failing`]) 노드마다 한 번(임기 안 — 이미 넘긴 노드의 뒤
/// 요청은 넘긴 것으로만 둔다) [`escalate`]하고(요청은 그대로 두므로 노드가 나중에 끄면 이어서 옮긴다), 아니면
/// (회복, 공유 실패로 바뀜, 검사를 지우거나 끄거나 대응을 바꿈) 요청을 거둔다. 넘긴 요청도 틱마다 이유를 보고
/// 사라지면 거둔다(전원 끄기는 다시 요청하지 않는다).
async fn follow_evictions(
    ctx: Ctx<'_>,
    watch: &mut CheckWatch,
    power: &mut PowerFencing,
    health: &Health<'_>,
    inv: &Inventory,
    now: Instant,
    everywhere: bool,
) {
    let live: BTreeMap<Uuid, (&Vm, &HaEvict)> = inv
        .vms
        .iter()
        .filter_map(|vm| {
            let evict = vm.status.ha.as_ref()?.evict.as_ref()?;
            (vm.spec.node == Some(evict.from) && vm.spec.power == PowerState::Running)
                .then_some((vm.id, (vm, evict)))
        })
        .collect();
    watch.evicting.retain(|id, _| live.contains_key(id));
    let mut due: BTreeMap<Uuid, Vec<(&Vm, String)>> = BTreeMap::new();
    for (id, (vm, evict)) in live {
        let entry = watch.evicting.entry(id).or_insert_with(|| Evict {
            node: evict.from,
            check: evict.check.clone(),
            at: now,
            escalated: false,
        });
        let (node, check, escalated) = (entry.node, entry.check.clone(), entry.escalated);
        if !escalated && now.saturating_duration_since(entry.at) < EVICT_TIMEOUT {
            continue;
        }
        if !health.still_failing(&check, node, &watch.alive, everywhere) {
            if withdraw(ctx, vm).await {
                watch.evicting.remove(&id);
            }
        } else if !escalated {
            due.entry(node).or_default().push((vm, check));
        }
    }
    for (node, mut vms) in due {
        vms.sort_by(|a, b| a.0.name.cmp(&b.0.name));
        if watch.escalated.contains(&node)
            || escalate(ctx, power, inv, node, &vms, &mut watch.last_dangerous).await
        {
            watch.escalated.insert(node);
            for (vm, _) in &vms {
                if let Some(entry) = watch.evicting.get_mut(&vm.id) {
                    entry.escalated = true;
                }
            }
        }
    }
}

/// 이유가 사라진 끄기 요청을 거둔다(VM은 그 노드에서 그대로 돈다). 썼으면 true(엇갈리면 다음 틱에 다시).
async fn withdraw(ctx: Ctx<'_>, vm: &Vm) -> bool {
    let mut ha = vm.status.ha.clone().unwrap_or_default();
    let check = ha.evict.take().map(|e| e.check).unwrap_or_default();
    let status = VmStatus {
        ha: (ha != VmHaStatus::default()).then_some(ha),
        ..vm.status.clone()
    };
    match update_status_checked::<VmSpec>(ctx, vm.id, vm.revision, &status).await {
        Ok(_) => {
            tracing::info!(vm = %vm.name, check = %check, "HA check no longer fails on the node alone; withdrawing the request to stop the VM");
            true
        }
        Err(e) => {
            tracing::info!(vm = %vm.name, error = %e, "cannot withdraw the request to stop the VM; will retry");
            false
        }
    }
}

/// 노드가 시간 안에 VM들(`vms`, 이름 순, 끄기 요청의 검사와 함께)을 끄지 않았다(답이 없거나 SIGKILL에도 끝나지
/// 않는 QEMU): 노드마다 한 번에, `NodeFence`가 있으면 전원 끄기를 요청하고(확인 뒤 노드 장애 복구가 모든 HA VM을
/// 옮긴다), 없으면 경고와 실패 기록 Task만 남긴다. 기록 Task는 노드마다 하나다(검사는 첫 VM의 것). 펜싱 설정을
/// 읽지 못하면 false(다음 틱에 다시). 리뷰 2: 그사이 얼렸거나 유지보수로 둔 노드는 끄지 않고 false(풀리면 다시 본다),
/// 끄기를 요청하면 그것이 클러스터의 마지막 위험 대응이 된다(`last_dangerous` — 10분에 노드 하나).
async fn escalate(
    ctx: Ctx<'_>,
    power: &mut PowerFencing,
    inv: &Inventory,
    node: Uuid,
    vms: &[(&Vm, String)],
    last_dangerous: &mut Option<(Uuid, i64)>,
) -> bool {
    let Some((_, check)) = vms.first() else {
        return true;
    };
    if inv
        .nodes
        .iter()
        .find(|n| n.id == node)
        .is_some_and(|n| n.status.frozen() || n.spec.maintenance)
    {
        return false;
    }
    let name = node_name(inv, node);
    let secs = EVICT_TIMEOUT.as_secs();
    let names: Vec<String> = vms.iter().map(|(vm, _)| vm.name.clone()).collect();
    let listed = if names.len() == 1 {
        format!("VM {}", names[0])
    } else {
        format!("VMs {}", names.join(", "))
    };
    let (detail, ok) = match ctx.cluster.get::<NodeFenceSpec>(node) {
        Ok(Some(_)) if node == ctx.cluster.id().0 => {
            tracing::warn!(node = %name, vms = ?names, check = %check, "the leader did not stop the VMs for a failed HA check; it cannot power itself off");
            (
                format!(
                    "the node did not stop {listed} within {secs}s; the node is the leader and cannot power itself off"
                ),
                false,
            )
        }
        Ok(Some(_)) => {
            tracing::warn!(node = %name, vms = ?names, check = %check, "the node did not stop the VMs for a failed HA check; requesting a power-off of the node");
            power.request(
                node,
                format!("HA check {check} failed and the node did not stop {listed}"),
            );
            *last_dangerous = Some((node, wall_ms()));
            (
                format!(
                    "the node did not stop {listed} within {secs}s; requested a power-off of the node"
                ),
                true,
            )
        }
        Ok(None) => {
            tracing::warn!(node = %name, vms = ?names, check = %check, "the node did not stop the VMs for a failed HA check and has no power fencing; leaving them");
            let detail = if names.len() == 1 {
                "the node did not stop the VM and has no power fencing; leaving it".to_string()
            } else {
                "the node did not stop the VMs and has no power fencing; leaving them".to_string()
            };
            (detail, false)
        }
        Err(e) => {
            tracing::warn!(node = %name, error = %e, "cannot read power fencing settings; will retry");
            return false;
        }
    };
    record_check(
        ctx,
        node,
        check,
        HaCheckAction::RestartElsewhere,
        names,
        detail,
        ok,
    )
    .await;
    true
}

/// 너무 자주 옮겨 옮기지 않는다는 오류(`ha.error`, [`relocated_too_often`])를 그 검사 실패가 끝나면 지운다(VM이
/// 자리 잡은 노드에서 그 검사의 실패 기록이 없음 — 회복, 검사를 지움, VM이 다른 노드로 감). 엇갈리면 다음 틱에 다시.
async fn clear_check_errors(ctx: Ctx<'_>, watch: &CheckWatch, inv: &Inventory) {
    for vm in &inv.vms {
        let Some(ha) = &vm.status.ha else {
            continue;
        };
        let Some(check) = ha
            .error
            .as_deref()
            .and_then(|e| e.strip_prefix("HA check "))
            .and_then(|e| e.split_once(NOT_MOVING))
            .map(|(check, _)| check)
        else {
            continue;
        };
        if vm
            .spec
            .node
            .is_some_and(|n| watch.failing.contains_key(&(n, check.to_string())))
        {
            continue;
        }
        let mut ha = ha.clone();
        ha.error = None;
        let status = VmStatus {
            ha: (ha != VmHaStatus::default()).then_some(ha),
            ..vm.status.clone()
        };
        match update_status_checked::<VmSpec>(ctx, vm.id, vm.revision, &status).await {
            Ok(_) => {
                tracing::info!(vm = %vm.name, check = %check, "HA check no longer fails; clearing the HA error");
            }
            Err(e) => {
                tracing::info!(vm = %vm.name, error = %e, "cannot clear the HA error; will retry");
            }
        }
    }
}

/// 검사 실패로 옮긴 VM의 기록: 창 밖 기록을 버리고 지금 시각을 더하고 떠난 노드를 `relocated_from`에 둔다(되돌아가기가
/// 창 안에서 그 노드로 되돌리지 않게). 다른 쓰기와 엇갈리면 다시 읽어 쓴다.
async fn count_relocation(ctx: Ctx<'_>, vm: &Vm, from: Uuid, unix: u64) {
    for _ in 0..TASK_FAIL_ATTEMPTS {
        let Ok(Some(current)) = ctx.cluster.get::<VmSpec>(vm.id) else {
            return;
        };
        let mut ha = current.status.ha.clone().unwrap_or_default();
        ha.relocations
            .retain(|at| at.saturating_add(RELOCATE_WINDOW.as_secs()) > unix);
        ha.relocations.push(unix);
        ha.relocated_from = Some(from);
        let status = VmStatus {
            ha: Some(ha),
            ..current.status.clone()
        };
        match update_status_checked::<VmSpec>(ctx, vm.id, current.revision, &status).await {
            Ok(_) => return,
            Err(e) => {
                tracing::info!(vm = %vm.name, error = %e, "cannot count the HA check migration as a relocation");
            }
        }
    }
}

/// 검사 대응의 기록 Task(`ha-check`, 대상 노드, 끝난 상태)를 남긴다. 옛 노드가 이 Task를 풀지 못하므로 모든 노드가
/// `ha-checks`일 때만 쓴다. 실패(`ok`가 아님)면 `detail`이 오류다.
pub(crate) async fn record_check(
    ctx: Ctx<'_>,
    node: Uuid,
    check: &str,
    action: HaCheckAction,
    vms: Vec<String>,
    detail: String,
    ok: bool,
) {
    match crate::cluster::missing_feature(ctx.cluster, orbivisor_types::node::HA_CHECKS) {
        Ok(old) if old.is_empty() => {}
        Ok(_) => return,
        Err(e) => {
            tracing::warn!(node = %node, error = %e, "cannot record the HA check task");
            return;
        }
    }
    let (state, error) = if ok {
        (TaskState::Succeeded, None)
    } else {
        (TaskState::Failed, Some(detail.clone()))
    };
    let mut record: Task = Resource::new(
        "",
        TaskSpec {
            op: TaskOp::HaCheck {
                check: check.to_string(),
                action,
                vms,
                detail,
            },
            target: node,
            node,
        },
    );
    record.name = record.id.to_string();
    // 실행기는 끝난 Task를 실행하지 않는다.
    record.status = TaskStatus::record(state, error);
    if let Err(e) = create(ctx, &record).await {
        tracing::warn!(node = %node, error = %e, "cannot record the HA check task");
    }
}

/// 관찰 모드 검사의 기록 Task(`ha-check-observe`, 대상 노드, 성공으로 끝난 상태)를 남긴다. 옛 노드가 이 Task를 풀지 못하므로
/// 모든 노드가 `rule-builder`일 때만 쓴다.
pub(crate) async fn record_observe(
    ctx: Ctx<'_>,
    node: Uuid,
    check: &str,
    would: HaCheckAction,
    branches: Vec<String>,
    leaves: Vec<String>,
    detail: String,
) {
    match crate::cluster::missing_feature(ctx.cluster, RULE_BUILDER) {
        Ok(old) if old.is_empty() => {}
        Ok(_) => return,
        Err(e) => {
            tracing::warn!(node = %node, error = %e, "cannot record the HA check observation");
            return;
        }
    }
    let mut record: Task = Resource::new(
        "",
        TaskSpec {
            op: TaskOp::HaCheckObserve {
                check: check.to_string(),
                would,
                branches,
                leaves,
                detail,
            },
            target: node,
            node,
        },
    );
    record.name = record.id.to_string();
    record.status = TaskStatus::record(TaskState::Succeeded, None);
    if let Err(e) = create(ctx, &record).await {
        tracing::warn!(node = %node, error = %e, "cannot record the HA check observation");
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_types::network::{NetworkSpec, Vxlan};
    use orbivisor_types::node::{NodeInterface, NodeSpec, NodeStatus};
    use orbivisor_types::runtime::ImageFormat;
    use orbivisor_types::storage::{PoolBackend, StoragePoolSpec, VolumeSpec};
    use orbivisor_types::vm::{
        CpuSpec, DiskBus, DiskSpec, MachineType, NicModel, NicSpec, PowerState, VmHa,
    };

    use super::*;

    fn iface(
        name: &str,
        kind: InterfaceKind,
        master: Option<&str>,
        addresses: &[&str],
    ) -> NodeInterface {
        NodeInterface {
            mtu: None,
            parent: None,
            vlan_id: None,
            lldp: None,
            admin_up: None,
            name: name.into(),
            kind,
            state: "up".into(),
            carrier: Some(true),
            speed_mbps: None,
            mac: None,
            master: master.map(Into::into),
            addresses: addresses.iter().map(|a| a.to_string()).collect(),
            bond: None,
        }
    }

    fn node(name: &str, interfaces: Vec<NodeInterface>, underlay: Option<&str>) -> Node {
        let mut n = Resource::new(
            name,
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
            interfaces,
            underlay: underlay.map(|u| u.parse().unwrap()),
            ..Default::default()
        };
        n
    }

    fn vm(name: &str, node: &Node, disks: &[&str], nics: &[&str], ha: bool) -> Vm {
        Resource::new(
            name,
            VmSpec {
                encryption: None,
                guest_os: None,
                scsi_controller: false,
                hugepages: None,
                numa: None,
                cpu: CpuSpec {
                    emulator: None,
                    policy: Default::default(),
                    thread_policy: None,
                    flags: Vec::new(),
                    sockets: 1,
                    cores: 1,
                    model: Default::default(),
                    max_vcpus: None,
                },
                memory_mib: 1024,
                firmware: Default::default(),
                machine: MachineType::Virt,
                disks: disks
                    .iter()
                    .map(|d| DiskSpec {
                        shared: false,
                        read_only: false,
                        serial: None,
                        wwn: None,
                        volume: d.to_string(),
                        bus: DiskBus::VirtioBlk,
                        boot_order: None,
                    })
                    .collect(),
                nics: nics
                    .iter()
                    .map(|n| NicSpec {
                        ips: Vec::new(),
                        allowed_addresses: Vec::new(),
                        qos: None,
                        network: n.to_string(),
                        model: NicModel::Virtio,
                        queues: None,
                        mac: None,
                        security_groups: vec![],
                        ip_transition: None,
                    })
                    .collect(),
                power: PowerState::Running,
                restart: Default::default(),
                node: Some(node.id),
                snapshot_schedule: None,
                ha: ha.then(VmHa::default),
                placement: None,
                max_memory_mib: None,
                replication: Vec::new(),
                cdroms: vec![],
                cloud_init: None,
                template: false,
                tpm: false,
                secure_boot: false,
                guest_agent: None,
                folder: None,
                gpu_guest_metrics: false,
                usb: vec![],
                shares: vec![],
                memory_guarantee_mib: None,
                gpu_policy: None,
                gpus: vec![],
                hardened: false,
                confidential: None,
                container: None,
                ft: None,
                appliance: None,
            },
        )
    }

    fn pool(
        name: &str,
        backend: PoolBackend,
        shared: bool,
    ) -> orbivisor_types::storage::StoragePool {
        Resource::new(
            name,
            StoragePoolSpec {
                backend,
                nodes: vec![],
                shared,
                backups: false,
                folder: None,
                backup_lock_days: None,
                wipe_on_delete: Default::default(),
            },
        )
    }

    fn dir(path: &str) -> PoolBackend {
        PoolBackend::Dir { path: path.into() }
    }

    fn volume(name: &str, pool: &str) -> orbivisor_types::storage::Volume {
        Resource::new(
            name,
            VolumeSpec {
                shared: false,
                encryption: None,
                pool: pool.into(),
                size_bytes: 1,
                format: ImageFormat::Qcow2,
                content: Default::default(),
                base: None,
                replica_of: None,
            },
        )
    }

    fn bridge_net(name: &str, bridge: &str) -> orbivisor_types::network::Network {
        Resource::new(
            name,
            NetworkSpec {
                sdn: None,
                subnets: Vec::new(),
                bridge: Some(bridge.into()),
                vlan: None,
                vxlan: None,
                mtu: None,
                folder: None,
            },
        )
    }

    fn vxlan_net(name: &str, vni: u32) -> orbivisor_types::network::Network {
        Resource::new(
            name,
            NetworkSpec {
                sdn: None,
                subnets: Vec::new(),
                bridge: None,
                vlan: None,
                vxlan: Some(Vxlan { vni, evpn: false }),
                mtu: None,
                folder: None,
            },
        )
    }

    fn check(role: HaCheckRole, target: HaCheckTarget) -> HaCheckSpec {
        HaCheckSpec {
            role,
            target: Some(target),
            when: None,
            on_fail: None,
            grace_secs: 10,
            nodes: BTreeMap::new(),
            enabled: true,
            observe: false,
        }
    }

    fn link(iface: &str) -> HaCheckTarget {
        HaCheckTarget::Link {
            iface: iface.into(),
        }
    }

    fn ping(via: Option<&str>) -> HaCheckTarget {
        HaCheckTarget::Ping {
            addresses: vec!["10.0.0.1".parse().unwrap()],
            via: via.map(Into::into),
            need: 1,
        }
    }

    fn names(vms: Vec<&Vm>) -> Vec<&str> {
        vms.iter().map(|vm| vm.name.as_str()).collect()
    }

    #[test]
    fn storage_checks_affect_vms_with_disks_on_the_pool_or_on_shared_pools() {
        let n = node("n1", vec![], None);
        let other = node("n2", vec![], None);
        let mut inv = Inventory {
            nodes: vec![n.clone(), other.clone()],
            pools: vec![
                pool(
                    "nas",
                    PoolBackend::Nfs {
                        server: "s".into(),
                        export: "/e".into(),
                        options: None,
                    },
                    false,
                ),
                pool("shared-dir", dir("/srv"), true),
                pool("local", dir("/var"), false),
            ],
            volumes: vec![
                volume("d-nas", "nas"),
                volume("d-shared", "shared-dir"),
                volume("d-local", "local"),
            ],
            ..Default::default()
        };
        inv.vms = vec![
            vm("on-nas", &n, &["d-local", "d-nas"], &[], true),
            vm("on-shared", &n, &["d-shared"], &[], true),
            vm("local-only", &n, &["d-local"], &[], true),
            vm("no-disk", &n, &[], &[], true),
            // 다른 노드의 VM과 꺼진 VM은 이 노드의 영향 목록에 없다.
            vm("elsewhere", &other, &["d-nas"], &[], true),
        ];
        let mut off = vm("off", &n, &["d-nas"], &[], true);
        off.spec.power = PowerState::Stopped;
        inv.vms.push(off);
        let by_pool = check(
            HaCheckRole::Storage,
            HaCheckTarget::Pool { name: "nas".into() },
        );
        assert_eq!(names(affected(&by_pool, &n, &inv)), ["on-nas"]);
        // 링크·핑 검사는 공유 풀(NFS, shared dir)에 디스크가 있는 VM
        for target in [link("eth1"), ping(None)] {
            let c = check(HaCheckRole::Storage, target);
            assert_eq!(names(affected(&c, &n, &inv)), ["on-nas", "on-shared"]);
        }
        // affects는 자리를 보지 않는다(대상 거르기).
        assert!(affects(&by_pool, &inv.vms[4], &n, &inv));
    }

    #[test]
    fn vm_checks_follow_masters_to_bridges_and_the_underlay_to_vxlan() {
        // eno1·eno2 → bond0 → vmbr0(underlay IP), eno3 → vmbr1, eno4는 브리지 없음
        let n = node(
            "n1",
            vec![
                iface("eno1", InterfaceKind::Ethernet, Some("bond0"), &[]),
                iface("eno2", InterfaceKind::Ethernet, Some("bond0"), &[]),
                iface("bond0", InterfaceKind::Bond, Some("vmbr0"), &[]),
                iface("vmbr0", InterfaceKind::Bridge, None, &["10.0.0.5/24"]),
                iface("eno3", InterfaceKind::Ethernet, Some("vmbr1"), &[]),
                iface("vmbr1", InterfaceKind::Bridge, None, &["192.168.1.5/24"]),
                iface("eno4", InterfaceKind::Ethernet, None, &["172.16.0.5/24"]),
            ],
            Some("10.0.0.5"),
        );
        assert_eq!(
            bridges_behind(&n, "eno1"),
            Behind {
                bridges: BTreeSet::from(["vmbr0".to_string()]),
                vxlan: true,
            }
        );
        assert_eq!(
            bridges_behind(&n, "eno3"),
            Behind {
                bridges: BTreeSet::from(["vmbr1".to_string()]),
                vxlan: false,
            }
        );
        assert_eq!(bridges_behind(&n, "eno4"), Behind::default());
        assert_eq!(bridges_behind(&n, "missing"), Behind::default());
        let inv = Inventory {
            nodes: vec![n.clone()],
            networks: vec![
                bridge_net("lan0", "vmbr0"),
                bridge_net("lan1", "vmbr1"),
                vxlan_net("overlay", 100),
            ],
            vms: vec![
                vm("a-lan0", &n, &[], &["lan0"], true),
                vm("b-lan1", &n, &[], &["user", "lan1"], true),
                vm("c-overlay", &n, &[], &["overlay"], true),
                vm("d-user", &n, &[], &["user"], true),
                vm("e-none", &n, &[], &[], true),
            ],
            ..Default::default()
        };
        let on = |target| names(affected(&check(HaCheckRole::Vm, target), &n, &inv));
        // 본딩 포트·본딩·브리지 어디를 보든 그 위의 브리지와 underlay를 지나는 VXLAN
        for i in ["eno2", "bond0", "vmbr0"] {
            assert_eq!(on(link(i)), ["a-lan0", "c-overlay"], "{i}");
        }
        assert_eq!(on(link("eno3")), ["b-lan1"]);
        assert!(on(link("eno4")).is_empty());
        // 핑은 `via`가 있으면 링크처럼, 없으면 NIC가 있는 모든 VM
        assert_eq!(on(ping(Some("eno3"))), ["b-lan1"]);
        assert_eq!(on(ping(None)), ["a-lan0", "b-lan1", "c-overlay", "d-user"]);
        // underlay가 없는 노드는 VXLAN을 어느 인터페이스에도 묶지 않는다.
        let mut plain = n.clone();
        plain.status.underlay = None;
        assert!(!bridges_behind(&plain, "eno1").vxlan);
    }

    #[test]
    fn a_node_override_target_is_used_for_that_node() {
        let n = node(
            "n1",
            vec![
                iface("eth9", InterfaceKind::Ethernet, Some("vmbr9"), &[]),
                iface("vmbr9", InterfaceKind::Bridge, None, &[]),
            ],
            None,
        );
        let inv = Inventory {
            nodes: vec![n.clone()],
            networks: vec![bridge_net("lan9", "vmbr9")],
            vms: vec![vm("a", &n, &[], &["lan9"], true)],
            ..Default::default()
        };
        let mut c = check(HaCheckRole::Vm, link("eth0"));
        assert!(affected(&c, &n, &inv).is_empty());
        c.nodes.insert("n1".into(), link("eth9"));
        assert_eq!(names(affected(&c, &n, &inv)), ["a"]);
        // 이중화한 VM은 상대가 이어 가므로 검사가 건드리지 않는다.
        let mut inv = inv;
        inv.vms[0].status.ft = Some(orbivisor_types::ft::FtStatus {
            state: orbivisor_types::ft::FtState::Protected,
            ..orbivisor_types::ft::FtStatus::new(n.id)
        });
        assert!(affected(&c, &n, &inv).is_empty());
    }

    fn report(name: &str, state: CheckState) -> CheckReport {
        CheckReport::new(name, state, Some(format!("{name} is {state:?}")), None)
    }

    fn resource(name: &str, spec: HaCheckSpec) -> HaCheck {
        Resource::new(name, spec)
    }

    /// 노드마다 검사 `c`의 상태로 [`Health`]의 보고를 만든다.
    fn reports(states: &[(Uuid, CheckState)]) -> BTreeMap<NodeId, Vec<CheckReport>> {
        states
            .iter()
            .map(|(n, s)| (NodeId(*n), vec![report("c", *s)]))
            .collect()
    }

    /// 경고 검사 `c`(grace 10초)가 `states`대로 보고될 때 grace가 지난 뒤의 판단
    fn decided(states: &[(Uuid, CheckState)]) -> Vec<Decision> {
        let reports = reports(states);
        let mut spec = check(HaCheckRole::Management, link("eth0"));
        spec.on_fail = Some(HaCheckAction::Warn);
        let health = Health {
            term: 1,
            checks: vec![resource("c", spec)],
            reports: &reports,
            trees: BTreeMap::new(),
            leader: Uuid::nil(),
            power: HashMap::new(),
        };
        let t0 = Instant::now();
        let mut watch = CheckWatch::default();
        watch.observe(&health, states.iter().map(|(n, _)| *n).collect(), t0);
        let inv = Inventory::default();
        assert!(decide(&health, &inv, &watch, t0 + Duration::from_secs(9), true).is_empty());
        decide(&health, &inv, &watch, t0 + Duration::from_secs(10), true)
    }

    #[test]
    fn a_failure_on_most_reporting_nodes_is_shared_and_unknown_does_not_count() {
        use CheckState::{Degraded, Failing, Ok, Unknown};
        let mut ids: Vec<Uuid> = (0..4).map(|_| Uuid::now_v7()).collect();
        ids.sort();
        let (a, b, c, d) = (ids[0], ids[1], ids[2], ids[3]);
        let warn = |node| Decision::Warn {
            node,
            check: "c".into(),
            detail: "c is Failing".into(),
        };
        let shared = |node, failing, reporting| Decision::Shared {
            node,
            check: "c".into(),
            failing,
            reporting,
        };
        // 두 노드 가운데 하나: 노드 문제
        assert_eq!(decided(&[(a, Failing), (b, Ok)]), [warn(a)]);
        // degraded는 통과다.
        assert_eq!(decided(&[(a, Failing), (b, Degraded)]), [warn(a)]);
        // 세 노드 가운데 둘: 공유 실패(한 번)
        assert_eq!(
            decided(&[(a, Failing), (b, Failing), (c, Ok)]),
            [shared(a, 2, 3)]
        );
        // 보고한 노드가 하나면 늘 과반이다.
        assert_eq!(decided(&[(a, Failing)]), [shared(a, 1, 1)]);
        // unknown은 세지 않는다: 1/1과 1/2
        assert_eq!(decided(&[(a, Failing), (b, Unknown)]), [shared(a, 1, 1)]);
        assert_eq!(decided(&[(a, Failing), (b, Ok), (c, Unknown)]), [warn(a)]);
        // 네 노드 가운데 둘은 과반이 아니다.
        assert_eq!(
            decided(&[(a, Failing), (b, Failing), (c, Ok), (d, Ok)]),
            [warn(a), warn(b)]
        );
    }

    #[test]
    fn grace_restarts_on_a_new_term_and_after_recovery() {
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let mut spec = check(HaCheckRole::Management, link("eth0"));
        spec.on_fail = Some(HaCheckAction::Fence);
        let failing = reports(&[(a, CheckState::Failing), (b, CheckState::Ok)]);
        let passing = reports(&[(a, CheckState::Ok), (b, CheckState::Ok)]);
        let health = |term, reports| Health {
            term,
            checks: vec![resource("c", spec.clone())],
            reports,
            trees: BTreeMap::new(),
            leader: Uuid::nil(),
            power: HashMap::new(),
        };
        let alive = BTreeSet::from([a, b]);
        let inv = Inventory::default();
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut watch = CheckWatch::default();
        watch.observe(&health(1, &failing), alive.clone(), t0);
        let fence = vec![Decision::Fence {
            node: a,
            check: "c".into(),
            detail: "c is Failing".into(),
        }];
        assert_eq!(
            decide(&health(1, &failing), &inv, &watch, t0 + s(10), true),
            fence
        );
        // 대응한 실패에는 다시 내지 않는다.
        watch.acted(a, "c");
        watch.observe(&health(1, &failing), alive.clone(), t0 + s(11));
        assert!(decide(&health(1, &failing), &inv, &watch, t0 + s(11), true).is_empty());
        // 임기가 바뀌면(새 리더) 처음부터 다시 잰다.
        watch.observe(&health(2, &failing), alive.clone(), t0 + s(12));
        assert!(decide(&health(2, &failing), &inv, &watch, t0 + s(21), true).is_empty());
        assert_eq!(
            decide(&health(2, &failing), &inv, &watch, t0 + s(22), true),
            fence
        );
        // 회복하면 지우고, 다시 실패하면 새 실패다.
        watch.observe(&health(2, &passing), alive.clone(), t0 + s(23));
        assert!(watch.failing.is_empty());
        watch.observe(&health(2, &failing), alive.clone(), t0 + s(24));
        assert_eq!(
            decide(&health(2, &failing), &inv, &watch, t0 + s(34), true),
            fence
        );
        // 리스가 끝난 노드(살아 있지 않음)의 보고는 보지 않는다.
        watch.observe(&health(2, &failing), BTreeSet::from([b]), t0 + s(35));
        assert!(watch.failing.is_empty());
        // 기능이 모자라면 경고다.
        watch.observe(&health(2, &failing), alive, t0 + s(36));
        assert_eq!(
            decide(&health(2, &failing), &inv, &watch, t0 + s(46), false),
            [Decision::Warn {
                node: a,
                check: "c".into(),
                detail: "c is Failing".into(),
            }]
        );
    }

    #[test]
    fn a_shared_failure_that_ends_restarts_the_grace_of_the_rest() {
        let (a, b, c) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let mut spec = check(HaCheckRole::Management, link("eth0"));
        spec.on_fail = Some(HaCheckAction::Fence);
        let both = reports(&[
            (a, CheckState::Failing),
            (b, CheckState::Failing),
            (c, CheckState::Ok),
        ]);
        let one = reports(&[
            (a, CheckState::Failing),
            (b, CheckState::Ok),
            (c, CheckState::Ok),
        ]);
        let health = |reports| Health {
            term: 1,
            checks: vec![resource("c", spec.clone())],
            reports,
            trees: BTreeMap::new(),
            leader: Uuid::nil(),
            power: HashMap::new(),
        };
        let alive = BTreeSet::from([a, b, c]);
        let inv = Inventory::default();
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut watch = CheckWatch::default();
        watch.observe(&health(&both), alive.clone(), t0);
        let decisions = decide(&health(&both), &inv, &watch, t0 + s(10), true);
        assert!(matches!(decisions[..], [Decision::Shared { .. }]));
        watch.shared.insert("c".into());
        assert!(decide(&health(&both), &inv, &watch, t0 + s(11), true).is_empty());
        // b가 회복해 1/3: a는 grace를 다시 기다린 뒤에 대응한다.
        watch.observe(&health(&one), alive, t0 + s(12));
        assert!(watch.shared.is_empty());
        assert!(decide(&health(&one), &inv, &watch, t0 + s(21), true).is_empty());
        assert!(matches!(
            decide(&health(&one), &inv, &watch, t0 + s(22), true)[..],
            [Decision::Fence { node, .. }] if node == a
        ));
    }

    #[test]
    fn auto_checks_only_warn_and_unknown_checks_are_ignored() {
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let reports = BTreeMap::from([
            (
                NodeId(a),
                vec![
                    report("cluster-link-1", CheckState::Failing),
                    report("deleted", CheckState::Failing),
                ],
            ),
            (
                NodeId(b),
                vec![
                    report("cluster-link-1", CheckState::Ok),
                    report("deleted", CheckState::Ok),
                ],
            ),
        ]);
        let health = Health {
            term: 1,
            checks: vec![],
            reports: &reports,
            trees: BTreeMap::new(),
            leader: Uuid::nil(),
            power: HashMap::new(),
        };
        let t0 = Instant::now();
        let mut watch = CheckWatch::default();
        watch.observe(&health, BTreeSet::from([a, b]), t0);
        let inv = Inventory::default();
        assert!(decide(&health, &inv, &watch, t0 + Duration::from_secs(9), true).is_empty());
        assert_eq!(
            decide(&health, &inv, &watch, t0 + Duration::from_secs(10), true),
            [Decision::Warn {
                node: a,
                check: "cluster-link-1".into(),
                detail: "cluster-link-1 is Failing".into(),
            }]
        );
    }

    #[test]
    fn only_failing_storage_and_vm_checks_that_affect_the_vm_block_a_node() {
        let n = node("n1", vec![], None);
        let quiet = node("n2", vec![], None);
        let inv = Inventory {
            nodes: vec![n.clone(), quiet.clone()],
            pools: vec![pool("nas", dir("/srv"), true)],
            volumes: vec![volume("d", "nas")],
            vms: vec![
                vm("on-nas", &n, &["d"], &[], true),
                vm("no-disk", &n, &[], &[], true),
            ],
            ..Default::default()
        };
        let nas = check(
            HaCheckRole::Storage,
            HaCheckTarget::Pool { name: "nas".into() },
        );
        let mut mgmt = check(HaCheckRole::Management, link("eth0"));
        mgmt.on_fail = Some(HaCheckAction::Fence);
        let mut off = nas.clone();
        off.enabled = false;
        let reports = BTreeMap::from([(
            NodeId(n.id),
            vec![
                report("nas", CheckState::Failing),
                report("mgmt", CheckState::Failing),
            ],
        )]);
        let health = Health {
            term: 1,
            checks: vec![resource("nas", nas), resource("mgmt", mgmt)],
            reports: &reports,
            trees: BTreeMap::new(),
            leader: Uuid::nil(),
            power: HashMap::new(),
        };
        assert!(health.blocks(&inv.vms[0], &n, &inv));
        assert!(!health.blocks(&inv.vms[1], &n, &inv));
        // 보고가 없는 노드는 막지 않는다.
        assert!(!health.blocks(&inv.vms[0], &quiet, &inv));
        // degraded·unknown은 막지 않는다.
        for state in [CheckState::Degraded, CheckState::Unknown] {
            let reports = BTreeMap::from([(NodeId(n.id), vec![report("nas", state)])]);
            let h = Health {
                reports: &reports,
                trees: BTreeMap::new(),
                leader: Uuid::nil(),
                ..health_with(&health)
            };
            assert!(!h.blocks(&inv.vms[0], &n, &inv));
        }
    }

    /// `storage` 검사의 기본 대응은 `restart_elsewhere`이고 그 풀에 디스크가 있는 HA VM만 옮긴다(HA 아닌 VM은
    /// 수만). 대응한 뒤에도 옮길 VM이 남은 동안 틱마다 낸다. 기능이 모자라면 경고다.
    #[test]
    fn a_storage_check_restarts_its_ha_vms_elsewhere_by_default() {
        let (n, other) = (node("n1", vec![], None), node("n2", vec![], None));
        let mut inv = Inventory {
            nodes: vec![n.clone(), other.clone()],
            pools: vec![pool("nas", dir("/srv"), true)],
            volumes: vec![volume("d1", "nas"), volume("d2", "nas")],
            ..Default::default()
        };
        inv.vms = vec![
            vm("b-ha", &n, &["d1"], &[], true),
            vm("a-plain", &n, &["d2"], &[], false),
            vm("c-local", &n, &[], &[], true),
        ];
        let spec = check(
            HaCheckRole::Storage,
            HaCheckTarget::Pool { name: "nas".into() },
        );
        let reports = reports(&[(n.id, CheckState::Failing), (other.id, CheckState::Ok)]);
        let health = Health {
            term: 1,
            checks: vec![resource("c", spec)],
            reports: &reports,
            trees: BTreeMap::new(),
            leader: Uuid::nil(),
            power: HashMap::new(),
        };
        let t0 = Instant::now();
        let mut watch = CheckWatch::default();
        watch.observe(&health, BTreeSet::from([n.id, other.id]), t0);
        let after = t0 + Duration::from_secs(10);
        let restart = vec![Decision::RestartElsewhere {
            node: n.id,
            check: "c".into(),
            vms: vec![inv.vms[0].id],
            unprotected: 1,
            detail: "c is Failing".into(),
        }];
        assert_eq!(decide(&health, &inv, &watch, after, true), restart);
        assert_eq!(
            decide(&health, &inv, &watch, after, false),
            [Decision::Warn {
                node: n.id,
                check: "c".into(),
                detail: "c is Failing".into(),
            }]
        );
        watch.acted(n.id, "c");
        assert_eq!(decide(&health, &inv, &watch, after, true), restart);
    }

    fn health_with<'a>(h: &Health<'a>) -> Health<'a> {
        Health {
            term: h.term,
            checks: h.checks.clone(),
            reports: h.reports,
            trees: h.trees.clone(),
            leader: h.leader,
            power: h.power.clone(),
        }
    }

    // ---- 다중 조건 검사(계획 82 §8.3) — 끄면 안 되는 경우부터 ----

    fn tree_spec(on_fail: HaCheckAction, observe: bool) -> HaCheckSpec {
        let when: HaCondition = serde_json::from_value(serde_json::json!({"kind": "all", "of": [
            {"kind": "link", "iface": "bond0"}, {"kind": "pool", "name": "nas"}]}))
        .unwrap();
        HaCheckSpec {
            role: HaCheckRole::Storage,
            target: None,
            when: Some(when),
            on_fail: Some(on_fail),
            grace_secs: 30,
            nodes: BTreeMap::new(),
            enabled: true,
            observe,
        }
    }

    /// 노드마다 트리 결과(참·거짓·모름, BMC 꺼짐)로 만든 [`Health`]
    fn tree_health<'a>(
        reports: &'a BTreeMap<NodeId, Vec<CheckReport>>,
        spec: HaCheckSpec,
        evals: &[(Uuid, Truth, bool)],
        leader: Uuid,
    ) -> Health<'a> {
        let trees = evals
            .iter()
            .map(|(n, truth, off)| {
                let e = TreeEval {
                    truth: *truth,
                    leaves: vec![(*truth, "link(bond0): failing".into())],
                    branches: if *truth == Truth::True {
                        vec!["link(bond0) and pool(nas)".into()]
                    } else {
                        vec![]
                    },
                    powered_off: *off,
                };
                let r = e.report("t");
                ((*n, "t".to_string()), (e, r))
            })
            .collect();
        Health {
            term: 1,
            checks: vec![resource("t", spec)],
            reports,
            trees,
            leader,
            // BMC 꺼짐인 노드는 방금 끝난 읽기
            power: evals
                .iter()
                .filter(|(_, _, off)| *off)
                .map(|(n, _, _)| {
                    (
                        *n,
                        PowerRead {
                            seen: crate::alerts::power::PowerSeen::Off("ipmi".into()),
                            started: Some(wall_ms()),
                            finished: Some(wall_ms()),
                            self_fenced: true,
                        },
                    )
                })
                .collect(),
        }
    }

    fn sorted(n: usize) -> Vec<Uuid> {
        let mut ids: Vec<Uuid> = (0..n).map(|_| Uuid::now_v7()).collect();
        ids.sort();
        ids
    }

    /// grace(30초)가 지난 뒤의 판단(마지막 위험 대응을 기록 Task에서 읽은 리더)
    fn tree_decided(health: &Health<'_>, watch: &mut CheckWatch, inv: &Inventory) -> Vec<Decision> {
        tree_decided_as_is(health, watch, inv, true)
    }

    fn tree_decided_as_is(
        health: &Health<'_>,
        watch: &mut CheckWatch,
        inv: &Inventory,
        seeded: bool,
    ) -> Vec<Decision> {
        let t0 = Instant::now();
        let alive = health.trees.keys().map(|(n, _)| *n).collect();
        watch.observe(health, alive, t0);
        // `observe`가 새 임기면 비우므로 그 뒤에 적는다.
        watch.seeded |= seeded;
        assert!(decide(health, inv, watch, t0 + Duration::from_secs(29), true).is_empty());
        decide(health, inv, watch, t0 + Duration::from_secs(30), true)
    }

    const MET: &str = "condition met: link(bond0) and pool(nas)";

    #[test]
    fn an_unknown_tree_never_fails_or_blocks() {
        let ids = sorted(3);
        let empty = BTreeMap::new();
        let h = tree_health(
            &empty,
            tree_spec(HaCheckAction::Fence, false),
            &[
                (ids[0], Truth::Unknown, false),
                (ids[1], Truth::Unknown, false),
                (ids[2], Truth::False, false),
            ],
            Uuid::nil(),
        );
        let mut watch = CheckWatch::default();
        watch.observe(&h, ids.iter().copied().collect(), Instant::now());
        assert!(watch.failing.is_empty());
        assert_eq!(h.report(ids[0], "t").unwrap().state, CheckState::Unknown);
        // 노드가 보낸 날 보고(unknown·parts)는 쓰지 않는다.
        assert!(
            h.all_reports()
                .iter()
                .all(|(_, r)| r.state != CheckState::Failing)
        );
    }

    #[test]
    fn a_tree_true_on_most_nodes_only_warns() {
        let ids = sorted(3);
        let empty = BTreeMap::new();
        let h = tree_health(
            &empty,
            tree_spec(HaCheckAction::Fence, false),
            &[
                (ids[0], Truth::True, false),
                (ids[1], Truth::True, false),
                (ids[2], Truth::False, false),
            ],
            Uuid::nil(),
        );
        let d = tree_decided(&h, &mut CheckWatch::default(), &Inventory::default());
        assert_eq!(
            d,
            [Decision::Shared {
                node: ids[0],
                check: "t".into(),
                failing: 2,
                reporting: 3
            }]
        );
    }

    /// 두 노드가 함께 참이면 하나만 끄고 다른 하나는 기다린다(경고 한 번). 10분 안에 다른 노드에 대응했으면 기다리고,
    /// 10분이 지나면 대응한다.
    #[test]
    fn dangerous_responses_are_one_node_at_a_time() {
        let ids = sorted(5);
        let empty = BTreeMap::new();
        let mut evals: Vec<(Uuid, Truth, bool)> =
            ids.iter().map(|n| (*n, Truth::False, false)).collect();
        evals[0].1 = Truth::True;
        evals[1].1 = Truth::True;
        let h = tree_health(
            &empty,
            tree_spec(HaCheckAction::Fence, false),
            &evals,
            Uuid::nil(),
        );
        let d = tree_decided(&h, &mut CheckWatch::default(), &Inventory::default());
        assert_eq!(
            d,
            [
                Decision::Fence {
                    node: ids[0],
                    check: "t".into(),
                    detail: MET.into()
                },
                Decision::Held {
                    node: ids[1],
                    check: "t".into(),
                    detail: format!(
                        "{MET}; another node was handled by a multi-condition HA check in the last 10 minutes; waiting"
                    )
                }
            ]
        );
        // 한 노드만 참이어도 9분 전에 다른 노드를 껐으면 기다린다.
        evals[1].1 = Truth::False;
        let h = tree_health(
            &empty,
            tree_spec(HaCheckAction::RestartElsewhere, false),
            &evals,
            Uuid::nil(),
        );
        let mut watch = CheckWatch {
            last_dangerous: Some((ids[4], wall_ms() - 540_000)),
            ..Default::default()
        };
        watch.term = 1;
        let d = tree_decided(&h, &mut watch, &Inventory::default());
        assert!(
            matches!(&d[..], [Decision::Held { node, .. }] if *node == ids[0]),
            "{d:?}"
        );
        // 같은 노드의 앞 대응은 막지 않는다.
        watch.last_dangerous = Some((ids[0], wall_ms() - 1000));
        let d = tree_decided(&h, &mut watch, &Inventory::default());
        assert!(
            matches!(&d[..], [Decision::RestartElsewhere { node, .. }] if *node == ids[0]),
            "{d:?}"
        );
        // 10분이 지나면 대응한다.
        watch.last_dangerous = Some((ids[4], wall_ms() - 600_001));
        let d = tree_decided(&h, &mut watch, &Inventory::default());
        assert!(
            matches!(&d[..], [Decision::RestartElsewhere { node, .. }] if *node == ids[0]),
            "{d:?}"
        );
        // 옮기기는 위험 대응이 아니라 막지 않는다.
        let h = tree_health(
            &empty,
            tree_spec(HaCheckAction::Migrate, false),
            &evals,
            Uuid::nil(),
        );
        watch.last_dangerous = Some((ids[4], wall_ms()));
        let d = tree_decided(&h, &mut watch, &Inventory::default());
        assert!(matches!(&d[..], [Decision::Migrate { .. }]), "{d:?}");
    }

    #[test]
    fn the_leader_is_never_powered_off_by_a_tree() {
        let ids = sorted(3);
        let empty = BTreeMap::new();
        let h = tree_health(
            &empty,
            tree_spec(HaCheckAction::Fence, false),
            &[
                (ids[0], Truth::True, false),
                (ids[1], Truth::False, false),
                (ids[2], Truth::False, false),
            ],
            ids[0],
        );
        let d = tree_decided(&h, &mut CheckWatch::default(), &Inventory::default());
        assert_eq!(
            d,
            [Decision::Warn {
                node: ids[0],
                check: "t".into(),
                detail: format!("{MET}; the node is the leader and cannot power itself off")
            }]
        );
    }

    /// 관찰 모드는 대응하지 않고 했을 일만(실패마다 한 번), 과반이면 경고였을 것을 적는다.
    #[test]
    fn observe_mode_only_records() {
        let ids = sorted(3);
        let empty = BTreeMap::new();
        let evals = [
            (ids[0], Truth::True, false),
            (ids[1], Truth::False, false),
            (ids[2], Truth::False, false),
        ];
        let h = tree_health(
            &empty,
            tree_spec(HaCheckAction::Fence, true),
            &evals,
            Uuid::nil(),
        );
        let mut watch = CheckWatch::default();
        let d = tree_decided(&h, &mut watch, &Inventory::default());
        assert_eq!(
            d,
            [Decision::Observe {
                node: ids[0],
                check: "t".into(),
                would: HaCheckAction::Fence,
                detail: format!("{MET}; would power off the node"),
                branches: vec!["link(bond0) and pool(nas)".into()],
                leaves: vec!["link(bond0): failing".into()],
            }]
        );
        watch.acted(ids[0], "t");
        let t = Instant::now() + Duration::from_secs(60);
        assert!(decide(&h, &Inventory::default(), &watch, t, true).is_empty());
        // 관찰 검사는 대상 고르기도 막지 않는다.
        let mut spec = tree_spec(HaCheckAction::Fence, true);
        spec.role = HaCheckRole::Storage;
        assert!(h.checks.iter().all(|c| c.spec.observe));
        let shared = tree_health(
            &empty,
            spec,
            &[
                (ids[0], Truth::True, false),
                (ids[1], Truth::True, false),
                (ids[2], Truth::False, false),
            ],
            Uuid::nil(),
        );
        let d = tree_decided(&shared, &mut CheckWatch::default(), &Inventory::default());
        assert!(
            matches!(&d[..], [Decision::Observe { would: HaCheckAction::Warn, detail, .. }, Decision::Observe { .. }]
                if detail.ends_with("would only warn: true on 2 of 3 nodes (shared failure)")),
            "{d:?}"
        );
    }

    /// BMC가 꺼짐을 알린 노드는 끄기 명령 없이 꺼짐 확인으로 복구한다.
    #[test]
    fn a_powered_off_node_is_recovered_without_a_power_off() {
        let ids = sorted(3);
        let empty = BTreeMap::new();
        let h = tree_health(
            &empty,
            tree_spec(HaCheckAction::Fence, false),
            &[
                (ids[0], Truth::True, true),
                (ids[1], Truth::False, false),
                (ids[2], Truth::False, false),
            ],
            Uuid::nil(),
        );
        let d = tree_decided(&h, &mut CheckWatch::default(), &Inventory::default());
        assert_eq!(
            d,
            [Decision::PoweredOff {
                node: ids[0],
                check: "t".into(),
                detail: MET.into()
            }]
        );
    }

    /// 리뷰 1 H1: 꺼짐 읽기가 grace 시작 전에 끝났거나 오래됐으면 꺼짐 확인도 끄기도 하지 않고 새 읽기를 기다린다.
    #[test]
    fn a_stale_power_off_read_is_not_trusted() {
        let ids = sorted(3);
        let empty = BTreeMap::new();
        let mut h = tree_health(
            &empty,
            tree_spec(HaCheckAction::Fence, false),
            &[
                (ids[0], Truth::True, true),
                (ids[1], Truth::False, false),
                (ids[2], Truth::False, false),
            ],
            Uuid::nil(),
        );
        h.power.get_mut(&ids[0]).unwrap().finished = Some(wall_ms() - 60_000);
        let d = tree_decided(&h, &mut CheckWatch::default(), &Inventory::default());
        assert!(d.is_empty(), "{d:?}");
        h.power.remove(&ids[0]);
        let d = tree_decided(&h, &mut CheckWatch::default(), &Inventory::default());
        assert!(d.is_empty(), "{d:?}");
    }

    /// 리뷰 2: 노드가 watchdog으로 스스로 꺼질 때(`fence_after`)가 지나지 않았으면 새 꺼짐 읽기여도 꺼짐 확인도 끄기도 하지 않고
    /// 기다린다.
    #[test]
    fn a_power_off_read_before_self_fencing_waits() {
        let ids = sorted(3);
        let empty = BTreeMap::new();
        let mut h = tree_health(
            &empty,
            tree_spec(HaCheckAction::Fence, false),
            &[
                (ids[0], Truth::True, true),
                (ids[1], Truth::False, false),
                (ids[2], Truth::False, false),
            ],
            Uuid::nil(),
        );
        h.power.get_mut(&ids[0]).unwrap().self_fenced = false;
        let d = tree_decided(&h, &mut CheckWatch::default(), &Inventory::default());
        assert!(d.is_empty(), "{d:?}");
    }

    /// 리뷰 1 H2: 새 리더가 마지막 위험 대응을 아직 읽지 못했으면 위험 대응은 기다린다(경고 한 번).
    #[test]
    fn an_unseeded_leader_holds_dangerous_tree_responses() {
        let ids = sorted(3);
        let empty = BTreeMap::new();
        let h = tree_health(
            &empty,
            tree_spec(HaCheckAction::Fence, false),
            &[
                (ids[0], Truth::True, false),
                (ids[1], Truth::False, false),
                (ids[2], Truth::False, false),
            ],
            Uuid::nil(),
        );
        let d = tree_decided_as_is(&h, &mut CheckWatch::default(), &Inventory::default(), false);
        assert!(
            matches!(&d[..], [Decision::Held { node, detail, .. }]
                if *node == ids[0] && detail.ends_with("has not read the last dangerous HA response yet; waiting")),
            "{d:?}"
        );
    }

    /// 리뷰 1 H6: 얼린 노드·유지보수 노드에는 다중 조건 검사가 대응하지 않는다.
    #[test]
    fn frozen_and_maintenance_nodes_are_left_alone() {
        let ids = sorted(3);
        let empty = BTreeMap::new();
        let h = tree_health(
            &empty,
            tree_spec(HaCheckAction::Fence, false),
            &[
                (ids[0], Truth::True, false),
                (ids[1], Truth::False, false),
                (ids[2], Truth::False, false),
            ],
            Uuid::nil(),
        );
        let mut n = node("svc01", vec![], None);
        n.id = ids[0];
        n.spec.maintenance = true;
        let inv = Inventory {
            nodes: vec![n.clone()],
            ..Default::default()
        };
        assert!(tree_decided(&h, &mut CheckWatch::default(), &inv).is_empty());
        n.spec.maintenance = false;
        n.status.online = false;
        n.status.shutdown =
            Some(serde_json::from_value(serde_json::json!({"action": "freeze", "at": 1})).unwrap());
        assert!(n.status.frozen());
        let inv = Inventory {
            nodes: vec![n],
            ..Default::default()
        };
        assert!(tree_decided(&h, &mut CheckWatch::default(), &inv).is_empty());
    }

    /// 리뷰 1 H4: 관찰 모드 검사의 끄기 요청 이유는 남지 않는다(`still_failing` 거짓).
    #[test]
    fn an_observing_check_never_keeps_an_eviction() {
        let ids = sorted(2);
        let empty = BTreeMap::new();
        let alive: BTreeSet<Uuid> = ids.iter().copied().collect();
        let evals = [(ids[0], Truth::True, false), (ids[1], Truth::False, false)];
        let h = tree_health(
            &empty,
            tree_spec(HaCheckAction::RestartElsewhere, false),
            &evals,
            Uuid::nil(),
        );
        assert!(h.still_failing("t", ids[0], &alive, true));
        let h = tree_health(
            &empty,
            tree_spec(HaCheckAction::RestartElsewhere, true),
            &evals,
            Uuid::nil(),
        );
        assert!(!h.still_failing("t", ids[0], &alive, true));
    }

    /// 모든 노드가 `rule-builder`를 알지 못하면 경고만 한다.
    #[test]
    fn trees_only_warn_until_every_node_knows_them() {
        let ids = sorted(3);
        let empty = BTreeMap::new();
        let h = tree_health(
            &empty,
            tree_spec(HaCheckAction::Fence, false),
            &[
                (ids[0], Truth::True, false),
                (ids[1], Truth::False, false),
                (ids[2], Truth::False, false),
            ],
            Uuid::nil(),
        );
        let inv = Inventory {
            nodes: vec![node("old", vec![], None)],
            ..Default::default()
        };
        let d = tree_decided(&h, &mut CheckWatch::default(), &inv);
        assert_eq!(
            d,
            [Decision::Warn {
                node: ids[0],
                check: "t".into(),
                detail: MET.into()
            }]
        );
    }

    /// 새 리더는 마지막 위험 대응을 기록 Task에서 읽는다(경고·끝나지 않은 것은 빼고, 검사 종류와 상관없이).
    #[test]
    fn a_new_leader_reads_the_last_dangerous_tree_response() {
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let task = |node, check: &str, action, at: Option<u64>| {
            let mut t: Task = Resource::new(
                "",
                TaskSpec {
                    op: TaskOp::HaCheck {
                        check: check.into(),
                        action,
                        vms: vec![],
                        detail: String::new(),
                    },
                    target: node,
                    node,
                },
            );
            t.status = TaskStatus::record(TaskState::Succeeded, None);
            t.status.finished_at = at;
            t
        };
        let tasks = vec![
            task(a, "rack", HaCheckAction::Fence, Some(1_000)),
            task(b, "rack", HaCheckAction::RestartElsewhere, Some(2_000)),
            task(a, "rack", HaCheckAction::Warn, Some(9_000)),
            task(a, "single", HaCheckAction::Fence, Some(9_000)),
            task(a, "rack", HaCheckAction::Fence, None),
        ];
        // 검사 종류와 상관없이(리뷰 1 H3 — 한 조건 검사 `single`의 전원 끄기도)
        assert_eq!(last_dangerous(&tasks), Some((a, 9_000)));
        assert_eq!(last_dangerous(&tasks[..3]), Some((b, 2_000)));
        assert_eq!(last_dangerous(&tasks[2..3]), None);
    }
}
