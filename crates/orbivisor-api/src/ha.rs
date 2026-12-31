//! 리더의 HA 복구(설계 2026-11-02-ha-fencing-witness-design.md §4.1·§4.2). 리더만 `tick`마다 노드의
//! 리스를 보고, 리스가 `recover_after`보다 오래 끝난 노드의 HA VM(실행하기로 된 것)을 다른 HA 가능
//! 노드로 옮긴다. 그 노드는 그사이 HA VM을 스스로 껐다(펜싱). 옮기는 동안 그 노드를 펜싱 중으로
//! 표시해 갱신을 거부한다.
//!
//! 대상은 배치 규칙과 HA 그룹([`crate::placement`])을 따른다(설계 §8). 복구할 노드가 없을 때는 그룹의 더
//! 우선인 노드로 되돌아가고(라이브 마이그레이션, 한 번에 하나), 틱마다 자리 잡은 VM의 규칙 위반
//! (`rule_violations`)을 고친다. 재시작 횟수를 넘긴 VM(`status.ha.relocate_from`)은 다른 노드로 옮기고,
//! 창 안에서 `max_relocate`번 옮겼으면 끈다. 호스트 종료 정책 `freeze`로 얼린 오프라인 노드의 HA VM은 옮기지
//! 않는다(그 노드가 돌아와 켠다, `POST /nodes/{key}/unfreeze`가 표시를 지우면 옮긴다).
//!
//! 복구는 우선순위(`ha.priority`) 높은 VM부터, 같으면 이름 순이다. 대상 노드마다 이 리더가 옮겼고 아직
//! 켜지지 않은 VM이 `ha_start_concurrency`개면 그 노드로는 더 옮기지 않는다(그 VM은 다음 틱에 다시 본다).
//! 복구할 노드가 없을 때 `plan_every`마다 노드마다 "그 노드가 죽으면" 옮길 대상을 미리 골라 두고, 복구 때
//! 그 대상이 지금도 맞으면 그대로 쓴다(설계 §8.1).
//!
//! 전원 끄기 펜싱(설계 §8.1): 리스가 `fence_after`보다 오래 끝났고 `NodeFence`가 있는 노드(HA VM이 있는 계획 51
//! 노드)를 그 방법으로 한 번 끈다. 꺼짐을 확인했고 그 뒤 받은 갱신이 없으면 `recover_after`를 기다리지 않고
//! 복구한다. 끄지 못하면 이 임기에는 다시 하지 않고 `recover_after`(watchdog)를 기다린다.
//!
//! HA 상태 검사(설계 §8.2, [`crate::ha_health`]): 복구할 노드가 없는 틱에 노드가 리스 갱신에 실어 보낸 검사 결과로
//! 경고·마이그레이션·다른 노드에서 다시 켜기·전원 끄기를 하고, 모든 대상 고르기에서 그 VM에 영향을 주는 검사가 실패한 노드를 뺀다.
//!
//! 로컬 디스크 복제(계획 55): 노드 로컬 풀 디스크가 있는 VM은 쓸 수 있는 복제본이 있는 노드로만 복구하고(시점이 새로운
//! 쪽 먼저), 그 노드에 승격 표시를 하고 복제 방향을 뒤집는다. 대상 노드의 reconciler가 켜기 전에 복제본을 승격한다.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use orbivisor_cluster::types::{Command, LeaderRequest, NodeId, Rejection};
use orbivisor_cluster::{Cluster, ClusterError, Leases, Typed};
use orbivisor_types::fence::NodeFenceSpec;
use orbivisor_types::firmware::tpm_unavailable;
use orbivisor_types::gpu::GpuMovePolicy;
use orbivisor_types::node::{FAST_HA, HA_CHECKS, Node, NodeSpec, ha_capable};
use orbivisor_types::replication::{
    ReplicaRecovery, ReplicaStatus, ReplicationState, ReplicationTarget,
};
use orbivisor_types::resource::{Resource, ResourceSpec};
use orbivisor_types::settings::{HaReserve, PlacementPolicy};
use orbivisor_types::simulate::HaReadiness;
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState, TaskStatus};
use orbivisor_types::vm::{
    DEFAULT_HA_PRIORITY, HaState, PowerState, Vm, VmHaStatus, VmPhase, VmSpec, VmStatus,
};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use uuid::Uuid;

use crate::alerts::power::{PowerRead, PowerReads};
use crate::auth::unix_now;
use crate::ha_health::{self, CheckWatch, Health, Place, TreeInputs};
use crate::placement::{self, Assign, Candidate};
use crate::placement_board::HaBoard;
use crate::power_fence::{PowerFence, PowerOff, power_off};
use crate::scheduler::{
    Admission, Inventory, cold_only, disk_moves, failover_shortfall, gpu_policy, gpu_shortfall,
    node_fits_admit, replica_fits_admit, replica_migration_fits, replica_migration_fits_with,
    replica_moves, reserve_check, vm_fits, vm_fits_admit,
};
use crate::score::{Loads, Scorer};
use crate::simulate::{failure_outcome, readiness};
use crate::state::AppState;
use crate::vms::{RuleCheck, start_cold_move, start_migration};

/// 옮길 노드를 찾지 못한 HA VM의 `last_error`
const NO_NODE: &str = "HA cannot find a node for this VM";

/// GPU 자리가 없어 기다리는 HA VM의 `ha.waiting`(계획 94-5)
pub(crate) const INSUFFICIENT_GPU: &str = "insufficient_gpu";

/// 옮긴 기록(`status.ha.relocations`)을 세는 창. reconciler가 재시작을 세는 창(`restart.window`)과 같다.
pub(crate) const RELOCATE_WINDOW: Duration = Duration::from_secs(600);

/// 실행 중인 다른 쪽(그 노드의 실행기, 정리 작업)과 엇갈려 Task를 실패로 끝내지 못했을 때 다시 읽는 횟수
pub(crate) const TASK_FAIL_ATTEMPTS: usize = 3;

/// 옮긴 VM이 대상 노드에서 켜지기를 기다리는 시간. 지나면 동시 시작 수에서 뺀다.
const HA_START_TIMEOUT: Duration = Duration::from_secs(120);

/// 리스가 `fence_after`보다 오래 끝나 리더가 노드를 끈 이유(기록 Task의 `reason`)
pub const LEASE_EXPIRED: &str = "lease expired";

/// 끄기가 실패했지만 그사이 watchdog 기다림으로 HA VM을 이미 옮겼다(경고·기록 Task의 오류).
const ALREADY_RECOVERED: &str =
    "power off failed; the node's VMs were already recovered after the watchdog wait";

#[derive(Debug, Clone)]
pub struct HaManagerConfig {
    /// 리스를 확인하는 간격
    pub tick: Duration,
    /// 그룹의 더 우선인 노드로 되돌아가기 전에 이 리더가 그 노드의 리스가 살아 있음을 본 시간
    pub failback_after: Duration,
    /// 노드마다 복구 대상을 미리 고르는 간격. 이보다 세 배 넘게 오래된 계획은 쓰지 않는다.
    pub plan_every: Duration,
}

impl Default for HaManagerConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(1),
            failback_after: Duration::from_secs(30),
            plan_every: Duration::from_secs(10),
        }
    }
}

/// HA 복구 반복 작업. 모든 노드(위트니스 빼고)에서 띄우고, 리더인 노드에서만 일한다.
pub struct HaManager {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
    /// [`HaManager::power_off`]의 요청(노드, 이유)
    requests: mpsc::UnboundedSender<(Uuid, String)>,
}

impl HaManager {
    /// 노드를 끌 때 `state.fence`를 쓴다.
    pub fn spawn(state: Arc<AppState>, config: HaManagerConfig) -> Self {
        Self::spawn_with_writer(state, config, Arc::new(LeaderWriter))
    }

    /// 복구 쓰기 경로를 바꿔 끼워 띄운다(시험).
    pub fn spawn_with_writer(
        state: Arc<AppState>,
        config: HaManagerConfig,
        writer: Arc<dyn RecoveryWriter>,
    ) -> Self {
        let fence = state.fence.clone();
        Self::start(state, config, writer, fence)
    }

    /// 전원 끄기 실행기를 바꿔 끼워 띄운다(시험).
    pub fn spawn_with_fence(
        state: Arc<AppState>,
        config: HaManagerConfig,
        fence: Arc<dyn PowerFence>,
    ) -> Self {
        Self::start(state, config, Arc::new(LeaderWriter), fence)
    }

    fn start(
        state: Arc<AppState>,
        config: HaManagerConfig,
        writer: Arc<dyn RecoveryWriter>,
        fence: Arc<dyn PowerFence>,
    ) -> Self {
        let (shutdown, rx) = oneshot::channel();
        let (requests, wanted) = mpsc::unbounded_channel();
        let power = PowerFencing::new(fence, wanted);
        Self {
            shutdown,
            task: tokio::spawn(run(state, config, writer, power, rx)),
            requests,
        }
    }

    /// 노드 `node`를 전원 끄기 펜싱으로 끄라고 한다(리스가 살아 있어도). 이 노드가 리더면 다음 틱에 그 노드의
    /// `NodeFence` 방법으로 끄고, 꺼짐을 확인하면 리스가 끝난 노드처럼 HA VM을 옮긴다. 리더가 아니거나, 그
    /// 노드가 이 노드이거나, `NodeFence`가 없거나, 이 임기에 이미 끄는 중이거나 끈 노드면 하지 않는다. 리스가 끝난
    /// 노드와 함께 한 임기에 HA 가능 노드의 소수(`(n - 1) / 2`, 적어도 1)까지만 끈다.
    pub fn power_off(&self, node: Uuid, reason: impl Into<String>) {
        let _ = self.requests.send((node, reason.into()));
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

/// 리더로 본 임기와 그 임기에서 리더인 것을 처음 본 시각(기준점 b). 리스를 받은 적 없는 노드의
/// 리스는 b에 끝난 것으로 본다(리더가 바뀌면 리스 표가 비므로).
type Base = Option<(u64, Instant)>;

/// 결과를 모르는 복구 쓰기(`Timeout` 등). 리더 로그에 남아 나중에 커밋될 수 있으므로, 같은 임기에서는
/// 결과를 알 때까지 그 노드의 펜싱 표시를 지우지 않고 같은 쓰기(revision 검사라 다시 해도 된다)를 다시
/// 보낸다. 임기가 바뀌면 새 임기의 리더가 커밋한 인덱스가 살아남은 옛 쓰기를 포함하므로 지워도 된다
/// (spec 쓰기였으면 남은 단계는 `Moved`로 이어 간다).
struct Unknown {
    /// 쓰기가 실패로 돌아온 뒤 본 임기(쓰기의 임기보다 작지 않다)
    term: u64,
    vm: Uuid,
    command: Command,
    /// spec 쓰기였으면 옮긴 노드(결과를 안 뒤 남은 단계를 한다)
    moved_to: Option<Uuid>,
}

/// 결과를 모르는 쓰기가 있는 노드
type Unknowns = BTreeMap<Uuid, Unknown>;

/// 거절된 되돌아가기를 다시 해 보기까지 기다리는 시간
const FAILBACK_RETRY: Duration = Duration::from_secs(60);

/// 되돌아가기 상태. 리더 자리를 잃으면 비운다.
#[derive(Default)]
struct Failback {
    /// 노드마다 이 리더가 리스 갱신을 받아 살아 있음을 처음 본 때
    alive_since: BTreeMap<Uuid, Instant>,
    /// 진행 중인 되돌아가기 Task(클러스터에 한 번에 하나)
    task: Option<Uuid>,
    /// 되돌아가기가 거절된 VM과 마지막으로 거절된 때. [`FAILBACK_RETRY`] 동안 다시 하지 않고, 로그는 처음
    /// 한 번만 남긴다.
    refused: BTreeMap<Uuid, Instant>,
    /// 되돌아가기 Task가 실패한 VM. 이 리더는 다시 하지 않는다.
    failed: BTreeSet<Uuid>,
}

/// 대상 노드마다 이 리더가 옮겼고 아직 그 노드에서 켜지지 않은 VM과 옮긴 때. 리더 자리를 잃으면 비운다
/// (새 리더는 빈 표로 시작해 한 번 상한을 넘을 수 있다).
#[derive(Debug, Default)]
pub(crate) struct Starting(BTreeMap<Uuid, BTreeMap<Uuid, Instant>>);

impl Starting {
    /// 그 노드에서 켜졌거나, 다른 노드로 갔거나, 꺼졌거나, 없어졌거나, [`HA_START_TIMEOUT`]이 지난 VM을 뺀다.
    pub(crate) fn prune(&mut self, inv: &Inventory, now: Instant) {
        for (target, vms) in &mut self.0 {
            vms.retain(|id, at| {
                now.saturating_duration_since(*at) < HA_START_TIMEOUT
                    && inv
                        .vms
                        .iter()
                        .find(|vm| vm.id == *id)
                        .is_some_and(|vm| starting_on(vm, *target))
            });
        }
        self.0.retain(|_, vms| !vms.is_empty());
    }

    /// 이 노드로 옮겨 켜지기를 기다리는 VM이 `limit`개 이상이다.
    pub(crate) fn full(&self, target: Uuid, limit: usize) -> bool {
        self.0.get(&target).map_or(0, BTreeMap::len) >= limit
    }

    pub(crate) fn add(&mut self, target: Uuid, vm: Uuid, now: Instant) {
        self.0.entry(target).or_default().insert(vm, now);
    }
}

/// 노드 `target`으로 옮긴 VM이 아직 거기서 켜지기를 기다린다.
fn starting_on(vm: &Vm, target: Uuid) -> bool {
    vm.spec.node == Some(target)
        && vm.spec.power == PowerState::Running
        && !(vm.status.phase == VmPhase::Running && vm.status.node == Some(target))
}

/// 미리 고른 복구 노드: 노드마다 "그 노드가 죽으면" VM마다 옮길 노드. 리더 메모리에만 있다(Raft 아님).
#[derive(Debug, Default)]
struct Plans {
    /// 계산한 때
    at: Option<Instant>,
    /// 노드 → VM → 대상 노드
    targets: BTreeMap<Uuid, BTreeMap<Uuid, Uuid>>,
    /// HA 가능 노드마다의 결과로 낸 N+1 판정(설계 §3.4)
    readiness: Option<HaReadiness>,
    /// 판정을 계산한 때. 복구 중에는 대상(`targets`)은 쉬어도 판정은 복구 틱 뒤에 계속 새로 셈한다(리뷰 1 — 장애가
    /// 길어도 경보가 낡은 판정에 머물지 않게).
    readiness_at: Option<Instant>,
}

/// 미리 고르기 계산([`plan`])은 HA VM × 노드 × VM만큼 걸리므로 core 실행기 밖(`spawn_blocking`)에서 한다. 결과는
/// 다음 틱에 받고, 계산 중에는 새로 시작하지 않는다. 리더 자리를 잃으면 버린다(계산은 끝까지 가지만 결과를 버린다).
/// 복구 중에 시작한 계산은 판정만 쓴다(`true`).
#[derive(Default)]
struct Planner(Option<(JoinHandle<Plans>, bool)>);

impl Planner {
    /// 끝난 계산을 `plans`에 들인다(복구 중에 시작한 것은 판정만). 지금 복구 중(`recovering`)이면 복구 전에 시작한
    /// 계산도 판정만 들인다 — 복구가 쓰는 대상을 바꾸지 않고, 판정은 이미 든 것보다 새것일 때만(리뷰 2). 계산 중이거나
    /// 시작하지 않았으면 그대로다.
    async fn finished(&mut self, plans: &mut Plans, recovering: bool) {
        if !self.0.as_ref().is_some_and(|(h, _)| h.is_finished()) {
            return;
        }
        let Some((handle, readiness_only)) = self.0.take() else {
            return;
        };
        match handle.await {
            Ok(done) if readiness_only || recovering => {
                if plans
                    .readiness_at
                    .is_none_or(|at| done.at.is_some_and(|d| d >= at))
                {
                    plans.readiness = done.readiness;
                    plans.readiness_at = done.at;
                }
            }
            Ok(done) => *plans = done,
            Err(e) => {
                tracing::warn!(error = %e, "cannot choose HA recovery targets in advance");
            }
        }
    }

    /// 계산 중이 아니면 `compute`를 시작한다(시작했으면 true). `readiness_only`면 끝난 뒤 판정만 쓴다.
    fn start(
        &mut self,
        readiness_only: bool,
        compute: impl FnOnce() -> Plans + Send + 'static,
    ) -> bool {
        if self.0.is_some() {
            return false;
        }
        self.0 = Some((tokio::task::spawn_blocking(compute), readiness_only));
        true
    }
}

impl Plans {
    /// 다시 계산할 때다.
    fn due(&self, now: Instant, every: Duration) -> bool {
        self.at
            .is_none_or(|at| now.saturating_duration_since(at) >= every)
    }

    /// 판정을 다시 셀 때다(복구 중).
    fn readiness_due(&self, now: Instant, every: Duration) -> bool {
        self.readiness_at
            .is_none_or(|at| now.saturating_duration_since(at) >= every)
    }

    /// 노드 `node`의 계획. 없거나 `every`의 세 배보다 오래됐으면 None.
    fn of(&self, node: Uuid, now: Instant, every: Duration) -> Option<&BTreeMap<Uuid, Uuid>> {
        let at = self.at?;
        (now.saturating_duration_since(at) <= every * 3)
            .then(|| self.targets.get(&node))
            .flatten()
    }
}

/// 이 리더가 노드를 끄는 시도의 결과
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// 끄는 중
    Running,
    /// 이때 꺼짐을 확인했다.
    Off(Instant),
    /// 이때 모든 방법이 실패했다.
    Failed(Instant),
}

/// 노드 하나를 끄는 시도
#[derive(Debug, Clone, PartialEq, Eq)]
struct Attempt {
    /// 결과를 이 시도와 짝짓는 번호
    id: u64,
    /// 시작한 임기
    term: u64,
    reason: String,
    outcome: Outcome,
}

/// 노드마다 이 리더의 끄기 시도. 노드마다 한 번만 하고(실패해도 이 임기에는 다시 하지 않는다), 그 노드가 끝난
/// 뒤 리스를 다시 갱신하면 지운다.
#[derive(Debug, Default)]
struct Attempts(BTreeMap<Uuid, Attempt>);

impl Attempts {
    /// 꺼짐을 확인했고 그 뒤 받은 갱신이 없으면 확인한 때
    fn confirmed_off(&self, node: Uuid, leases: &Leases) -> Option<Instant> {
        match self.0.get(&node)?.outcome {
            Outcome::Off(at) if renewed_after(leases, node, at).is_none() => Some(at),
            _ => None,
        }
    }

    /// 끝난 시도 뒤 리스를 다시 갱신한 노드(다시 켜졌거나 이어졌다)와 다른 임기의 시도를 지운다.
    fn forget_revived(&mut self, leases: &Leases) {
        self.0.retain(|node, a| {
            a.term == leases.term
                && match a.outcome {
                    Outcome::Running => true,
                    Outcome::Off(at) | Outcome::Failed(at) => {
                        renewed_after(leases, *node, at).is_none()
                    }
                }
        });
    }

    /// 끄는 중이거나 끈 노드(복구 대상으로 고르지 않는다)
    fn down(&self) -> BTreeSet<Uuid> {
        self.0.keys().copied().collect()
    }
}

/// 노드가 `at` 뒤에 리스를 갱신했으면 그 때
fn renewed_after(leases: &Leases, node: Uuid, at: Instant) -> Option<Instant> {
    leases
        .renewed
        .get(&NodeId(node))
        .copied()
        .filter(|renewed| *renewed > at)
}

/// 끄기 작업이 끝나 보낸 결과
struct Done {
    node: Uuid,
    id: u64,
    result: PowerOff,
    /// 결과가 나온 때
    at: Instant,
}

/// 한 임기에 끄기를 시작한 노드 수. 리더 쪽 문제(리스 갱신이 멈춤 등)로 여러 건강한 노드를 한꺼번에 끄지 않게
/// HA 가능 노드의 소수(`(n - 1) / 2`, 적어도 1)까지만 끈다.
#[derive(Debug, Default)]
struct Budget {
    term: u64,
    started: usize,
    /// 상한에 걸려 끄지 않은 노드(경고는 한 번)
    capped: BTreeSet<Uuid>,
}

impl Budget {
    /// 임기가 바뀌었으면 처음부터 센다.
    fn begin(&mut self, term: u64) {
        if self.term != term {
            *self = Budget {
                term,
                ..Budget::default()
            };
        }
    }

    /// 노드 하나를 더 끌 수 있으면 센다. 넘으면 false다.
    fn take(&mut self, limit: usize) -> bool {
        if self.started >= limit {
            return false;
        }
        self.started += 1;
        true
    }
}

/// 한 임기에 끌 수 있는 노드 수: HA 가능 노드 `n`의 소수(`(n - 1) / 2`, 적어도 1)
pub(crate) fn power_off_limit(inv: &Inventory) -> usize {
    let n = inv.nodes.iter().filter(|n| ha_capable(n)).count();
    (n.saturating_sub(1) / 2).max(1)
}

/// 리더의 전원 끄기 펜싱 상태. 끄기는 따로 띄운 작업에서 하고(틱을 막지 않는다) 결과는 다음 틱에 받는다. 리더
/// 자리를 잃으면 시도를 비운다(진행 중인 끄기는 끝까지 가지만 결과는 버린다).
pub(crate) struct PowerFencing {
    fence: Arc<dyn PowerFence>,
    attempts: Attempts,
    budget: Budget,
    next: u64,
    done_tx: mpsc::UnboundedSender<Done>,
    done_rx: mpsc::UnboundedReceiver<Done>,
    requests: mpsc::UnboundedReceiver<(Uuid, String)>,
    /// 리더 안에서 온 요청(HA 검사의 `fence`, [`PowerFencing::request`])
    queued: Vec<(Uuid, String)>,
    /// HA 검사의 `power_off` 잎: 리스가 오래된 노드의 전원 읽기(계획 82 §8.2 — 끄지 않고 읽기만)
    reads: PowerReads,
}

/// HA 검사의 `power_off` 잎을 위해 리스가 오래된 노드의 전원을 다시 읽는 간격(ms, 방법마다 시한은 15초)
const POWER_READ_EVERY_MS: i64 = 5_000;

impl PowerFencing {
    fn new(fence: Arc<dyn PowerFence>, requests: mpsc::UnboundedReceiver<(Uuid, String)>) -> Self {
        let (done_tx, done_rx) = mpsc::unbounded_channel();
        Self {
            fence,
            attempts: Attempts::default(),
            budget: Budget::default(),
            next: 0,
            done_tx,
            done_rx,
            requests,
            queued: vec![],
            reads: PowerReads::default(),
        }
    }

    /// 노드 `node`를 `reason` 때문에 끄라고 한다. 다음 틱에 [`HaManager::power_off`]의 요청과 같은 규칙(`NodeFence`,
    /// 임기 예산, 이 노드가 아님)으로 끈다.
    pub(crate) fn request(&mut self, node: Uuid, reason: String) {
        self.queued.push((node, reason));
    }

    /// HA 검사의 `power_off`(계획 82 §8.2): BMC가 노드 전원이 꺼졌다고 답했다. 끄기 명령 없이 꺼짐을 확인한 것으로 적어
    /// 다음 틱에 리스가 끝난 노드처럼 HA VM을 옮긴다(그 뒤 갱신이 오면 지운다). 이미 끄는 중이거나 끈 노드면 그대로 둔다.
    pub(crate) fn confirm_off(&mut self, node: Uuid, reason: String, term: u64) {
        if self.attempts.0.contains_key(&node) {
            return;
        }
        self.next += 1;
        self.attempts.0.insert(
            node,
            Attempt {
                id: self.next,
                term,
                reason,
                outcome: Outcome::Off(Instant::now()),
            },
        );
    }

    /// 리더가 아니다: 시도와 요청을 버린다.
    fn reset(&mut self) {
        self.attempts = Attempts::default();
        self.budget = Budget::default();
        self.queued.clear();
        self.reads.clear();
        while let Ok((node, reason)) = self.requests.try_recv() {
            tracing::info!(node = %node, reason = %reason, "not the leader; ignoring a power-off request");
        }
    }

    /// 노드 `node`를 `spec`의 방법으로 끄기 시작한다.
    fn start(&mut self, node: Node, spec: NodeFenceSpec, reason: String, term: u64) {
        self.next += 1;
        let id = self.next;
        tracing::warn!(node = %node.name, reason = %reason, "powering off a node (power fencing)");
        self.attempts.0.insert(
            node.id,
            Attempt {
                id,
                term,
                reason,
                outcome: Outcome::Running,
            },
        );
        let (fence, tx) = (self.fence.clone(), self.done_tx.clone());
        tokio::spawn(async move {
            let result = power_off(fence.as_ref(), &node, &spec).await;
            let _ = tx.send(Done {
                node: node.id,
                id,
                result,
                at: Instant::now(),
            });
        });
    }
}

/// 노드마다 그 노드가 지금 죽으면 HA VM을 옮길 노드를 고른다: 그 노드의 VM을 모두 자리에서 빼고, 옮길 VM을
/// 복구 순서([`recovery_order`])로 [`recovery_pick`](복구가 다시 고를 때와 같은 판단 — TPM 사본·꺼진 채 두는 VM)해 앞
/// VM의 자리를 다음 VM에 센다(복구와 같은 셈).
fn plan(
    inv: &Inventory,
    leases: &Leases,
    now: Instant,
    b: Instant,
    down: &BTreeSet<Uuid>,
    policy: PlacementPolicy,
    reserve: Option<HaReserve>,
) -> Plans {
    let loads = Loads::from_leases(leases, &inv.nodes, now);
    let scorer = Scorer {
        loads: &loads,
        policy,
    };
    let eligible = |n: &Node| !down.contains(&n.id) && ready(now, b, leases, n);
    let mut targets = BTreeMap::new();
    let mut cases = Vec::new();
    for node in inv.nodes.iter().filter(|n| n.status.ha.is_some()) {
        let outcome = failure_outcome(inv, &[node.id], eligible, &scorer);
        if inv.vms.iter().any(|vm| recoverable(vm, node.id)) {
            let chosen = outcome.moves.iter().map(|m| (m.vm, m.to)).collect();
            targets.insert(node.id, chosen);
        }
        cases.push((node, outcome));
    }
    let reserve = reserve.map(|r| reserve_check(inv, r));
    Plans {
        at: Some(now),
        targets,
        readiness: Some(readiness(inv, &cases, reserve)),
        readiness_at: Some(now),
    }
}

/// 노드 `node`의 복구 회차를 연다: 그 노드의 옮길 VM([`recoverable`])을 복구 순서([`recovery_order`])로 돌려주고, 그 노드의
/// VM을 모두 `assign`에서 자리 잡지 않은 것으로 둔다(죽은 노드의 VM은 펜싱으로 꺼졌으므로 자리로 세지 않는다). 복구
/// ([`recover_node`])와 미리 고르기·시뮬레이션([`failure_outcome`])이 함께 쓴다.
pub(crate) fn recovery_round<'a>(
    inv: &'a Inventory,
    node: Uuid,
    assign: &mut Assign,
) -> Vec<&'a Vm> {
    let mut vms: Vec<&Vm> = inv.vms.iter().filter(|vm| recoverable(vm, node)).collect();
    vms.sort_by(|a, b| recovery_order(a, b));
    for vm in inv.vms.iter().filter(|vm| vm.spec.node == Some(node)) {
        assign.unplace(vm.id);
    }
    vms
}

/// VM `vm`을 받을 수 있는 노드인지(복구의 공통 조건): 죽은 노드(`failed`)와 그 VM의 마이그레이션을 받던 노드(같은 실행
/// 디렉터리를 쓰는 QEMU가 남아 있을 수 있다)가 아니다. 나머지(리스·HA 검사·끄는 중)는 부르는 쪽이 더한다.
pub(crate) fn may_receive(n: &Node, vm: &Vm, failed: &[Uuid]) -> bool {
    !failed.contains(&n.id) && vm.status.migration.as_ref().map(|m| m.node) != Some(n.id)
}

/// 노드 `target`으로 옮긴 VM을 다음 VM의 규칙과 미할당 메모리에 센다: 켜는 VM은 그 노드에 자리 잡고, 꺼진 채 두는 VM
/// (`state: stopped`)은 자리 잡지 않는다.
pub(crate) fn count_move(assign: &mut Assign, vm: &Vm, target: Uuid) {
    if stays_stopped(vm) {
        assign.unplace(vm.id);
    } else {
        assign.place(vm.id, target);
    }
}

/// 복구 순서: `ha.priority`가 높은 VM이 먼저, 같으면 이름 순
pub(crate) fn recovery_order(a: &Vm, b: &Vm) -> Ordering {
    priority(b)
        .cmp(&priority(a))
        .then_with(|| a.name.cmp(&b.name))
}

fn priority(vm: &Vm) -> u8 {
    vm.spec
        .ha
        .as_ref()
        .map_or(DEFAULT_HA_PRIORITY, |ha| ha.priority)
}

/// 죽은 노드의 VM을 복구할 때 오버커밋 한도의 천장(계획 86 §5.3): 켜는 VM은 비상 천장([`Admission::Failover`]), 꺼진 채
/// 두는 VM은 옮겨도 자리를 잡지 않으므로([`count_move`]) 한도를 보지 않는다([`Admission::Unlimited`] — 리뷰 I1: 한도에 막혀
/// 죽은 노드에 남지 않게).
pub(crate) fn recovery_admission(vm: &Vm) -> Admission {
    if stays_stopped(vm) {
        Admission::Unlimited
    } else {
        Admission::Failover
    }
}

/// `state: stopped`인 HA VM: 옮기되 켜지 않는다.
pub(crate) fn stays_stopped(vm: &Vm) -> bool {
    vm.spec
        .ha
        .as_ref()
        .is_some_and(|ha| ha.state == HaState::Stopped)
}

/// 한 노드를 복구하는 동안 쓰는 것: 그 노드의 계획, 대상 노드마다의 진행 중 시작과 상한, 셈(로그)
struct Queue<'a> {
    plan: Option<&'a BTreeMap<Uuid, Uuid>>,
    /// 끄는 중이거나 끈 노드(대상으로 고르지 않는다)
    down: &'a BTreeSet<Uuid>,
    starting: &'a mut Starting,
    limit: usize,
    /// 계획대로 옮긴 수
    planned: usize,
    /// 계획이 없거나 맞지 않아 다시 고른 수
    repicked: usize,
    /// 대상 노드가 상한에 걸려 다음 틱으로 미룬 수
    waiting: usize,
    /// 이 틱에 옮긴 VM의 이름(로그)
    moved: Vec<String>,
}

/// 결과를 모른 채 임기 변경으로 정리한 spec 쓰기. 이 노드가 리더일 때 VM이 `to`로 가 있으면 남은 단계를
/// 한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Moved {
    vm: Uuid,
    from: Uuid,
    to: Uuid,
}

async fn run(
    state: Arc<AppState>,
    config: HaManagerConfig,
    writer: Arc<dyn RecoveryWriter>,
    mut power: PowerFencing,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut base: Base = None;
    let mut unknown = Unknowns::new();
    let mut moved: Vec<Moved> = vec![];
    let mut failback = Failback::default();
    let mut starting = Starting::default();
    let mut plans = Plans::default();
    let mut planner = Planner::default();
    let mut watch = CheckWatch::default();
    let mut flaps = crate::flap::Gaps::default();
    let mut interval = tokio::time::interval(config.tick);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
        }
        // 선거 중에는 기록이 오래 걸릴 수 있으므로 종료 요청과 겨룬다. 멈추면 펜싱 표시는
        // `Fence`가 지운다. 쓰는 중이었거나 결과를 모르는 쓰기가 있으면 지우지 않는다(리더 자리는 곧
        // 없어지고 새 리더는 빈 표에서 다시 센다).
        let ctx = Ctx {
            state: &state,
            cluster: &state.cluster,
            writer: writer.as_ref(),
        };
        tokio::select! {
            _ = &mut shutdown => return,
            _ = tick(ctx, &config, &mut base, &mut unknown, &mut moved, &mut failback, &mut starting, &mut plans, &mut planner, &mut power, &mut watch, &mut flaps) => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn tick(
    ctx: Ctx<'_>,
    config: &HaManagerConfig,
    base: &mut Base,
    unknown: &mut Unknowns,
    moved: &mut Vec<Moved>,
    failback: &mut Failback,
    starting: &mut Starting,
    plans: &mut Plans,
    planner: &mut Planner,
    power: &mut PowerFencing,
    watch: &mut CheckWatch,
    flaps: &mut crate::flap::Gaps,
) {
    let cluster = ctx.cluster;
    for node in settled_by_term(unknown, ctx.writer.term(cluster), moved) {
        cluster.end_fence(NodeId(node));
    }
    if cluster.members().leader != Some(cluster.id()) {
        *base = None;
        *failback = Failback::default();
        *starting = Starting::default();
        *plans = Plans::default();
        *planner = Planner::default();
        ctx.state.placement.update(|b| b.ha = None);
        power.reset();
        watch.reset();
        return;
    }
    // 새 리더는 이전 커밋을 아직 적용하지 않았을 수 있으므로 장벽 뒤에 읽는다.
    if cluster.read_barrier().await.is_err() {
        return;
    }
    // 복구 보류(계획 143-3): 되살린 옛 상태의 자리로 HA VM을 다시 켜거나 옮기지 않는다(한 디스크를 두 노드에서 돌릴 수 있다).
    if crate::restore_hold::active(cluster) {
        return;
    }
    let leases = cluster.leases();
    let now = Instant::now();
    let b = base_at(base, leases.term, now);
    finish_moved(ctx, moved).await;
    resend(ctx, unknown).await;
    let Ok(inv) = Inventory::load(cluster) else {
        return;
    };
    // 노드가 리스 갱신에 실어 보낸 부하 요약과 배치 정책. 이 틱의 모든 대상 고르기가 쓴다.
    let loads = Loads::from_leases(&leases, &inv.nodes, now);
    let settings = crate::settings::current(cluster).ok();
    let policy = settings
        .as_ref()
        .map(|s| s.spec.placement().policy)
        .unwrap_or_default();
    let flap = settings
        .as_ref()
        .map(|s| s.spec.ha_flap())
        .unwrap_or_default();
    let reserve = settings.and_then(|s| s.spec.ha_reserve);
    let scorer = Scorer {
        loads: &loads,
        policy,
    };
    // 다중 조건 검사(계획 82 §8.2): `power_off` 잎이 있으면 리스가 오래된 노드의 전원을 읽고, 트리를 평가한다.
    let targets = ha_health::power_targets(cluster, &inv.nodes, &leases, now);
    power.reads.refresh_for(
        &power.fence,
        targets,
        orbivisor_types::task::now_ms() as i64,
        POWER_READ_EVERY_MS,
    );
    let inputs = TreeInputs {
        nodes: &inv.nodes,
        now,
        power: self_fenced(power.reads.reads(), &inv.nodes, &leases, now, b),
    };
    let Ok(health) = Health::load_with(cluster, &leases, inputs) else {
        return;
    };
    let alive_nodes = inv
        .nodes
        .iter()
        .filter(|n| alive(now, b, &leases, n))
        .map(|n| n.id)
        .collect();
    watch.observe(&health, alive_nodes, now);
    // 새 임기면 다중 조건 검사의 마지막 위험 대응을 기록 Task에서 읽는다(`observe`가 임기를 바꾼 뒤에).
    watch.seed(cluster);
    let me = cluster.id().0;
    fence_power(ctx, power, &inv, &leases, now, b, unknown).await;
    // 플랩 감지(계획 117 §b): 리스가 `fence_after`의 절반 넘게 끊겼다 돌아온 노드를 센다.
    let ages = flap_ages(&inv, &leases, now, b, me);
    let leader_fresh = leases
        .renewed
        .get(&NodeId(me))
        .is_none_or(|renewed| now.saturating_duration_since(*renewed) < LEADER_FRESH);
    crate::flap::tick(
        ctx,
        flaps,
        &inv,
        leases.term,
        &ages,
        leader_fresh,
        flap,
        &scorer,
        |n| ready(now, b, &leases, n),
        now,
    )
    .await;
    let failed: Vec<Uuid> = inv
        .nodes
        .iter()
        .filter(|n| n.id != me && !unknown.contains_key(&n.id))
        // 호스트 종료 정책으로 얼린 노드의 HA VM은 그 노드가 돌아와 켠다.
        .filter(|n| !n.status.frozen())
        .filter(|n| dead(now, b, &leases, n, &power.attempts))
        .filter(|n| inv.vms.iter().any(|vm| recoverable(vm, n.id)))
        .map(|n| n.id)
        .collect();
    let recovering = !failed.is_empty();
    let down = power.attempts.down();
    starting.prune(&inv, now);
    planner.finished(plans, recovering).await;
    publish(ctx.state, plans, config.plan_every, now);
    if !recovering && plans.due(now, config.plan_every) {
        let (inv, leases, down) = (inv.clone(), leases.clone(), down.clone());
        planner.start(false, move || {
            plan(&inv, &leases, now, b, &down, policy, reserve)
        });
    }
    for node in failed {
        let plan = plans.of(node, now, config.plan_every);
        let recovered = recover_node(
            ctx,
            leases.term,
            b,
            node,
            plan,
            starting,
            &power.attempts,
            &down,
            &health,
            &scorer,
        )
        .await;
        if let Some(u) = recovered {
            unknown.insert(node, u);
        }
    }
    let inv = if recovering {
        match Inventory::load(cluster) {
            Ok(inv) => inv,
            Err(_) => return,
        }
    } else {
        inv
    };
    // 복구 중에도 N+1 판정은 복구한 뒤의 자리로 다시 센다(대상 미리 고르기는 쉰다 — 리뷰 1).
    if recovering && plans.readiness_due(now, config.plan_every) {
        let (inv, leases, down) = (inv.clone(), leases.clone(), down.clone());
        planner.start(true, move || {
            plan(&inv, &leases, now, b, &down, policy, reserve)
        });
    }
    let relocated = relocate(ctx, &inv, &leases, now, b, &health, &scorer).await;
    // 옮긴 뒤의 자리로 위반을 센다.
    let inv = if relocated {
        match Inventory::load(cluster) {
            Ok(inv) => inv,
            Err(_) => return,
        }
    } else {
        inv
    };
    // 복구할 노드가 있는 틱에는 검사에 대응하지 않는다(다음 틱).
    if !recovering {
        let everywhere = inv
            .nodes
            .iter()
            .all(|n| n.status.features.iter().any(|f| f == HA_CHECKS));
        let decisions = ha_health::decide(&health, &inv, watch, now, everywhere);
        let place = Place {
            inv: &inv,
            leases: &leases,
            scorer,
            now,
            b,
        };
        ha_health::react(ctx, decisions, watch, power, &health, place, everywhere).await;
    }
    update_violations(ctx, &inv).await;
    failback.observe(now, &leases, &inv);
    if !recovering && unknown.is_empty() {
        fail_back(
            ctx,
            failback,
            &inv,
            now,
            config.failback_after,
            &health,
            &scorer,
        )
        .await;
    }
}

/// 리더 자기 리스가 이보다 새로워야 다른 노드의 끊김을 센다(리더 쪽 멈춤을 노드 탓으로 세지 않음 — 계획 117 §b)
const LEADER_FRESH: Duration = Duration::from_secs(3);

/// 플랩 셈의 입력: 이 리더가 아닌 HA 가능 노드마다 (노드, 리스 나이, 끊김 문턱 — `fence_after`의 절반). 유지보수·호스트 종료
/// 중인 노드는 일부러 끊는 것이므로 세지 않는다.
fn flap_ages(
    inv: &Inventory,
    leases: &Leases,
    now: Instant,
    b: Instant,
    me: Uuid,
) -> Vec<crate::flap::Age> {
    inv.nodes
        .iter()
        .filter(|n| n.id != me && !n.spec.maintenance && n.status.shutdown.is_none())
        .filter_map(|n| {
            let ha = n.status.ha?;
            let after = Duration::from_secs(ha.fence_after_secs.unwrap_or(ha.recover_after_secs));
            Some(crate::flap::Age {
                node: n.id,
                age: lease_age(now, b, leases, n.id),
                after: crate::flap::loss_after(after),
                renewed: leases.renewed.contains_key(&NodeId(n.id)),
            })
        })
        .collect()
}

/// 마지막 미리 고르기의 N+1 판정을 게시판에 쓴다(`GET /ha/readiness`, `ReadPlacement`의 `ha_readiness` — 계획 81).
fn publish(state: &AppState, plans: &Plans, plan_every: Duration, now: Instant) {
    let computed_at = plans
        .readiness_at
        .map(|at| unix_now().saturating_sub(now.saturating_duration_since(at).as_secs()));
    let ha = HaBoard {
        readiness: plans.readiness.clone(),
        computed_at,
        plan_every,
    };
    state.placement.update(|b| {
        if b.ha.as_ref() != Some(&ha) {
            b.ha = Some(ha);
        }
    });
}

/// 임기 `term`의 기준점 b. 그 임기에서 처음이면(임기가 바뀌었거나 리더가 아니었으면) `now`로 잡는다.
fn base_at(base: &mut Base, term: u64, now: Instant) -> Instant {
    match *base {
        Some((t, b)) if t == term => b,
        _ => {
            *base = Some((term, now));
            now
        }
    }
}

/// 임기가 바뀌어 펜싱을 풀어도 되는 노드를 `unknown`에서 빼 돌려준다. spec 쓰기였으면 남은 단계를 하도록
/// `moved`에 옮긴다(그 쓰기는 커밋됐을 수도 버려졌을 수도 있다).
fn settled_by_term(unknown: &mut Unknowns, term: u64, moved: &mut Vec<Moved>) -> Vec<Uuid> {
    let nodes: Vec<Uuid> = unknown
        .iter()
        .filter(|(_, u)| u.term != term)
        .map(|(node, _)| *node)
        .collect();
    for node in &nodes {
        if let Some(Unknown {
            vm,
            moved_to: Some(to),
            ..
        }) = unknown.remove(node)
        {
            moved.push(Moved {
                vm,
                from: *node,
                to,
            });
        }
    }
    nodes
}

/// 임기 변경으로 정리한 spec 쓰기의 남은 단계. 장벽 뒤라 그 쓰기의 결과가 정해져 있다. VM이 그 노드로 가
/// 있으면 남은 단계를 하고, 아니면(쓰기가 버려졌거나, 다른 리더가 끝냈거나, 사용자가 옮겼거나, VM이 없다)
/// 그냥 지운다. 버려졌으면 VM은 아직 죽은 노드에 있어 평소대로 다시 옮긴다.
async fn finish_moved(ctx: Ctx<'_>, moved: &mut Vec<Moved>) {
    let mut kept = vec![];
    for m in moved.drain(..) {
        let (vm, failed) = match (
            ctx.cluster.get::<VmSpec>(m.vm),
            ctx.cluster.get::<NodeSpec>(m.from),
        ) {
            (Ok(vm), Ok(failed)) => (vm, failed),
            // 읽지 못하면 다음 tick에 다시 본다.
            _ => {
                kept.push(m);
                continue;
            }
        };
        if let (Some(vm), Some(failed)) = (vm, failed)
            && vm.spec.node == Some(m.to)
        {
            finish(ctx, &vm, &failed, m.to).await;
        }
    }
    *moved = kept;
}

/// 결과를 모르는 쓰기를 다시 보낸다. 결과를 알면(이번에 적용됐거나, 앞의 것이 커밋됐거나 다른 쓰기가
/// 이겨 revision이 다르다) 펜싱을 풀고, spec 쓰기였으면 남은 단계를 한다. 나머지는 다음 tick에 평소대로
/// VM을 다시 읽어 이어 간다.
async fn resend(ctx: Ctx<'_>, unknown: &mut Unknowns) {
    let nodes: Vec<Uuid> = unknown.keys().copied().collect();
    for node in nodes {
        let command = unknown[&node].command.clone();
        let result = ctx.writer.write(ctx.cluster, command).await;
        if !settled(&result) {
            tracing::warn!(node = %node, result = ?result, "HA recovery write has no result yet; keeping the node fenced");
            if let Some(u) = unknown.get_mut(&node) {
                u.term = ctx.writer.term(ctx.cluster);
            }
            continue;
        }
        let Some(u) = unknown.remove(&node) else {
            continue;
        };
        if let Some(target) = u.moved_to {
            let vm = ctx.cluster.get::<VmSpec>(u.vm);
            let failed = ctx.cluster.get::<NodeSpec>(node);
            if let (Ok(Some(vm)), Ok(Some(failed))) = (vm, failed)
                && vm.spec.node == Some(target)
            {
                finish(ctx, &vm, &failed, target).await;
            }
        }
        ctx.cluster.end_fence(NodeId(node));
    }
}

/// 쓰기의 결과를 안다(펜싱을 풀어도 된다): 적용됐거나(`Ok`), 상태 머신이 거부했거나(`Rejected`), 리더를
/// 잃었다(`NotLeader`). `NotLeader`여도 항목은 이미 로그에 들어갔을 수 있다. 하지만 리더를 잃었다는 것은
/// 임기가 바뀐다는 뜻이고, 다음 임기의 리더는 자기 임기의 첫 항목을 커밋한 뒤에야 — 곧 그 항목을 커밋하거나
/// 버린 뒤에야 — 갱신을 확인해 주며 그 인덱스를 돌려준다. 죽은 노드는 그것을 적용한 뒤에야 fresh가 되므로
/// 그 결과를 본 뒤에 VM을 켠다. 그 밖(`Timeout` 등)은 같은 임기의 리더 로그에 남아 이 리더가 나중에 커밋할 수
/// 있으므로, 그 사이 이 리더가 확인해 준 갱신이 그 항목을 포함하지 않을 수 있다.
fn settled(result: &Result<u64, ClusterError>) -> bool {
    matches!(
        result,
        Ok(_) | Err(ClusterError::Rejected(_) | ClusterError::NotLeader { .. })
    )
}

/// 전원 끄기 펜싱 한 틱: 끝난 끄기의 결과를 받아 기록하고, 다시 갱신한 노드의 시도를 지운 뒤, 요청받은 노드와
/// 끌 노드를 끄기 시작한다. 끌 노드는 HA 가능하고 `fence_after`를 알리며(계획 51 노드) 얼리지 않았고 켜기로 된
/// HA VM이 있으며 리스가 `fence_after`보다 오래 끝났고 결과를 모르는 복구 쓰기가 없는 노드다(이 리더의 리스가
/// `fence_after`보다 새로울 때만, 리스를 갱신한 적이 없으면 끄지 않는다). 둘 다 `NodeFence`가 있어야 하고, 한 임기에
/// [`power_off_limit`]개까지만 끈다(넘으면 watchdog 기다림).
async fn fence_power(
    ctx: Ctx<'_>,
    power: &mut PowerFencing,
    inv: &Inventory,
    leases: &Leases,
    now: Instant,
    b: Instant,
    unknown: &Unknowns,
) {
    while let Ok(done) = power.done_rx.try_recv() {
        let Some(attempt) = power
            .attempts
            .0
            .get_mut(&done.node)
            .filter(|a| a.id == done.id && a.outcome == Outcome::Running)
        else {
            continue;
        };
        let name = inv
            .nodes
            .iter()
            .find(|n| n.id == done.node)
            .map_or_else(|| done.node.to_string(), |n| n.name.clone());
        // 끄기가 오래 걸려 그사이 watchdog 기다림(`recover_after`)으로 HA VM을 이미 옮겼다.
        let recovered = !inv.vms.iter().any(|vm| recoverable(vm, done.node));
        match &done.result {
            PowerOff::Off { method } => {
                attempt.outcome = Outcome::Off(done.at);
                tracing::warn!(node = %name, method = method.as_str(), "powered off the node; recovering its HA VMs");
            }
            PowerOff::Failed(errors) => {
                attempt.outcome = Outcome::Failed(done.at);
                if recovered {
                    tracing::warn!(node = %name, errors = ?errors, "{ALREADY_RECOVERED}");
                } else {
                    tracing::warn!(node = %name, errors = ?errors, "cannot power off the node; waiting for recover_after instead");
                }
            }
        }
        let reason = attempt.reason.clone();
        record_power_off(ctx, done.node, reason, &done.result, recovered).await;
    }
    power.attempts.forget_revived(leases);
    power.budget.begin(leases.term);
    let me = ctx.cluster.id().0;
    let mut wanted: Vec<(Uuid, String)> = std::mem::take(&mut power.queued);
    while let Ok(request) = power.requests.try_recv() {
        wanted.push(request);
    }
    // 이 리더의 리스도 갱신되고 있어야 한다: 리더 쪽 문제로 갱신이 멈췄으면 모든 노드의 리스가 함께 끝나 보인다.
    let my_age = leases
        .renewed
        .get(&NodeId(me))
        .map(|renewed| now.saturating_duration_since(*renewed));
    for n in &inv.nodes {
        if !unknown.contains_key(&n.id)
            && !power.attempts.0.contains_key(&n.id)
            && power_off_due(n, me, my_age, lease_age(now, b, leases, n.id), inv)
        {
            wanted.push((n.id, LEASE_EXPIRED.into()));
        }
    }
    if wanted.is_empty() {
        return;
    }
    let fences = match ctx.cluster.list::<NodeFenceSpec>() {
        Ok((_, fences)) => fences,
        Err(e) => {
            tracing::warn!(error = %e, "cannot read power fencing settings");
            return;
        }
    };
    let limit = power_off_limit(inv);
    for (node, reason) in wanted {
        let requested = reason != LEASE_EXPIRED;
        let Some(target) = inv.nodes.iter().find(|n| n.id == node) else {
            tracing::warn!(node = %node, "cannot power off an unknown node");
            continue;
        };
        if node == me || power.attempts.0.contains_key(&node) {
            if requested {
                tracing::info!(node = %target.name, reason = %reason, "not powering off the node: it is this node or was already powered off");
            }
            continue;
        }
        let Some(fence) = fences.iter().find(|f| f.id == node) else {
            if requested {
                tracing::warn!(node = %target.name, reason = %reason, "cannot power off the node: it has no power fencing");
            }
            continue;
        };
        if !power.budget.take(limit) {
            if power.budget.capped.insert(node) {
                tracing::warn!(node = %target.name, reason = %reason, limit, "not powering off the node: too many nodes were powered off in this term; waiting for recover_after instead");
            }
            continue;
        }
        power.start(target.clone(), fence.spec.clone(), reason, leases.term);
    }
}

/// 리스가 끝나 전원을 끌 노드인지(전원 끄기 펜싱 방법이 있는지와 이 리더의 시도·결과를 모르는 쓰기는 부르는 쪽이 본다):
/// 이 리더가 아니고, HA 가능하며 `fence_after`를 알리고(계획 51 노드) 얼리지 않았고, 켜기로 된 HA VM이 있으며, 리스가
/// `fence_after`보다 오래 끝났다. 이 리더의 리스(`my_age`)도 `fence_after`보다 새로워야 한다(리더 쪽 문제로 갱신이 멈췄으면 모든
/// 노드의 리스가 함께 끝나 보인다). 실제 틱([`fence_power`])과 장애 미리보기가 함께 쓴다.
pub(crate) fn power_off_due(
    n: &Node,
    me: Uuid,
    my_age: Option<Duration>,
    lease_age: Duration,
    inv: &Inventory,
) -> bool {
    let Some(after) = n.status.ha.and_then(|ha| ha.fence_after_secs) else {
        return false;
    };
    let after = Duration::from_secs(after);
    n.id != me
        && my_age.is_some_and(|age| age < after)
        && ha_capable(n)
        && !n.status.frozen()
        && lease_age >= after
        && inv.vms.iter().any(|vm| runs_ha(vm, n.id))
}

/// 끄기의 기록 Task(`node-power-off`)를 남긴다. 옛 노드가 이 Task를 풀지 못하므로 모든 노드가 `fast-ha`일 때만
/// 쓴다. `recovered`면 실패가 HA VM을 이미 옮긴 뒤에 왔다(오류 앞에 그것을 적는다).
async fn record_power_off(
    ctx: Ctx<'_>,
    node: Uuid,
    reason: String,
    result: &PowerOff,
    recovered: bool,
) {
    match crate::cluster::missing_feature(ctx.cluster, FAST_HA) {
        Ok(old) if old.is_empty() => {}
        Ok(_) => return,
        Err(e) => {
            tracing::warn!(node = %node, error = %e, "cannot record the node power-off task");
            return;
        }
    }
    let (method, state, error) = match result {
        PowerOff::Off { method } => (Some(*method), TaskState::Succeeded, None),
        PowerOff::Failed(errors) if recovered => (
            None,
            TaskState::Failed,
            Some(format!("{ALREADY_RECOVERED}: {}", errors.join("; "))),
        ),
        PowerOff::Failed(errors) => (None, TaskState::Failed, Some(errors.join("; "))),
    };
    let mut record: Task = Resource::new(
        "",
        TaskSpec {
            op: TaskOp::NodePowerOff { method, reason },
            target: node,
            node,
        },
    );
    record.name = record.id.to_string();
    // 실행기는 끝난 Task를 실행하지 않는다.
    record.status = TaskStatus::record(state, error);
    if let Err(e) = create(ctx, &record).await {
        tracing::warn!(node = %node, error = %e, "cannot record the node power-off task");
    }
}

/// 노드 `node`를 펜싱 중으로 표시하고, 리스가 여전히 끝났거나 꺼짐을 확인한 그대로면([`dead`]) 그 HA VM을
/// [`recovery_order`]로 옮긴다 (대상은 `plan`이 맞고 동시 시작 상한에 걸리지 않으면 그것, 아니면 그 자리에서
/// 고른다 — 다른 노드가 나오면 그리로). 고른 노드가 상한에 걸린 VM은 다음 틱으로 미룬다. 결과를 모르는 쓰기가
/// 생기면 펜싱 표시를 지우지 않고 그 쓰기를 돌려준다.
#[allow(clippy::too_many_arguments)]
async fn recover_node(
    ctx: Ctx<'_>,
    term: u64,
    b: Instant,
    node: Uuid,
    plan: Option<&BTreeMap<Uuid, Uuid>>,
    starting: &mut Starting,
    attempts: &Attempts,
    down: &BTreeSet<Uuid>,
    health: &Health<'_>,
    scorer: &Scorer<'_>,
) -> Option<Unknown> {
    let cluster = ctx.cluster;
    let mut fence = Fence::begin(cluster, node);
    // 표시하기 직전에 받은 갱신이 있을 수 있으므로 표시한 뒤 다시 본다.
    let leases = cluster.leases();
    if leases.term != term {
        return None;
    }
    let Ok(inv) = Inventory::load(cluster) else {
        return None;
    };
    let failed = inv.nodes.iter().find(|n| n.id == node).cloned()?;
    if !dead(Instant::now(), b, &leases, &failed, attempts) || failed.status.frozen() {
        return None;
    }
    let Ok(settings) = crate::settings::current(cluster) else {
        return None;
    };
    let mut queue = Queue {
        plan,
        down,
        starting,
        limit: settings.spec.ha_start_concurrency(),
        planned: 0,
        repicked: 0,
        waiting: 0,
        moved: vec![],
    };
    // 죽은 노드의 VM은 펜싱으로 꺼졌으므로 자리로 세지 않는다. 옮긴 VM은 새 자리로 센다(같은 노드의 affinity
    // 상대는 먼저 옮긴 VM을 따라간다).
    let mut assign = Assign::default();
    let vms = recovery_round(&inv, node, &mut assign);
    for vm in vms {
        let result = recover_vm(
            ctx,
            &mut fence,
            &inv,
            &mut assign,
            &mut queue,
            &leases,
            b,
            &failed,
            vm,
            health,
            scorer,
        )
        .await;
        if let Some((command, moved_to)) = fence.unknown.take() {
            tracing::warn!(vm = %vm.name, result = ?result, "HA recovery write has no result; keeping the node fenced");
            return Some(Unknown {
                term: ctx.writer.term(cluster),
                vm: vm.id,
                command,
                moved_to,
            });
        }
        match result {
            Ok(()) => {}
            // 그사이 바뀌었으면 다음 tick에 다시 본다.
            Err(ClusterError::Rejected(e)) => {
                tracing::info!(vm = %vm.name, error = %e, "HA recovery not applied; will retry");
            }
            // 리더를 잃었거나 쓰지 못한다. 나머지도 다음 tick(이나 새 리더)에 다시 한다.
            Err(e) => {
                tracing::warn!(vm = %vm.name, error = %e, "cannot recover HA VM; will retry");
                return None;
            }
        }
    }
    // 동시 시작 상한·놓을 노드를 기다리는 동안은 틱마다 다시 보므로 실제로 옮긴 틱에만 알린다.
    if queue.moved.is_empty() {
        tracing::debug!(node = %failed.name, waiting = queue.waiting, "HA VMs of a failed node are waiting to be recovered");
    } else {
        tracing::warn!(node = %failed.name, vms = ?queue.moved, "recovered HA VMs from a failed node");
    }
    tracing::debug!(node = %failed.name, planned = queue.planned, repicked = queue.repicked, waiting = queue.waiting, "HA recovery targets");
    None
}

/// VM 하나를 옮긴다: status를 먼저 쓰고 spec의 노드를 바꾼 뒤, 죽은 노드의 그 VM Task를 실패로
/// 끝내고 기록 Task를 남긴다. 대상이 없으면 그 이유만 status에 남긴다. `state: stopped`는 옮기고 끈다.
#[allow(clippy::too_many_arguments)]
async fn recover_vm(
    ctx: Ctx<'_>,
    fence: &mut Fence<'_>,
    inv: &Inventory,
    assign: &mut Assign,
    queue: &mut Queue<'_>,
    leases: &Leases,
    b: Instant,
    failed: &Node,
    vm: &Vm,
    health: &Health<'_>,
    scorer: &Scorer<'_>,
) -> Result<(), ClusterError> {
    let now = Instant::now();
    // 죽은 노드와 마이그레이션을 받던 노드는 빼고([`may_receive`]), 리스가 살아 있어야 하며 이 VM에 영향을 주는 HA
    // 검사가 실패하지 않아야 한다.
    let eligible = |n: &Node| {
        may_receive(n, vm, &[failed.id])
            && !queue.down.contains(&n.id)
            && ready(now, b, leases, n)
            && !health.blocks(vm, n, inv)
    };
    let starts = !stays_stopped(vm);
    // 꺼진 채 두는 VM은 복제본으로 옮기지 않는다([`recovery_pick`]). 켜는 VM의 전용 CPU·hugepages는 이 회차에 먼저
    // 옮긴 VM의 자리(`assign`)까지 센다(계획 64). 꺼진 채 두는 VM은 자리를 잡지 않으므로 오버커밋 한도를 보지 않는다
    // ([`recovery_admission`]).
    let fits = |n: &Node| {
        if starts {
            replica_fits_admit(vm, inv, n, assign, Admission::Failover).is_ok()
        } else {
            node_fits_admit(&vm.spec, inv, n, Admission::Unlimited).is_ok()
        }
    };
    let limit = queue.limit;
    let full = |starting: &Starting, t: Uuid| starts && starting.full(t, limit);
    // 미리 고른 대상이 지금도 조건·hard 규칙에 맞고 상한에 걸리지 않으면 그대로 쓴다.
    let planned = queue
        .plan
        .and_then(|p| p.get(&vm.id))
        .and_then(|t| inv.nodes.iter().find(|n| n.id == *t))
        .filter(|n| eligible(n) && fits(n))
        .filter(|n| placement::hard_violations(vm, n, inv, assign).is_empty())
        .filter(|n| !full(queue.starting, n.id))
        .map(|n| n.id);
    let choice = match planned {
        Some(t) => {
            queue.planned += 1;
            Pick::Node(t)
        }
        None => {
            queue.repicked += 1;
            recovery_pick(vm, inv, assign, eligible, scorer, failed)
        }
    };
    let Some(target) = placed(ctx, vm, choice).await? else {
        return Ok(());
    };
    // 미리 고른 대상이 상한이면 위에서 다시 골랐다(다른 노드가 나오면 그리로 옮긴다). 고른 노드가 상한이면 다음
    // 후보는 쓰지 않고 다음 틱에 다시 본다(그 노드에서 순서가 지켜지게).
    if full(queue.starting, target) {
        queue.waiting += 1;
        return Ok(());
    }
    // 노드를 바꾸기 전에 실행 상태를 지운다. 사이에 리더가 바뀌면 새 리더가 다시 한다(아직 그 노드).
    // 놓지 못한 이유(`ha.error`)와 옮겨 달라는 요청은 지운다(노드 장애 복구는 옮긴 횟수에 세지 않는다).
    let ha = vm
        .status
        .ha
        .clone()
        .map(|ha| VmHaStatus {
            error: None,
            relocate_from: None,
            waiting: None,
            ..ha
        })
        .filter(|ha| *ha != VmHaStatus::default());
    // 노드 로컬 풀 디스크를 대상의 복제본으로 켜면 그 시점을 알리고, 대상 노드가 복제본을 승격하게 표시하며 복제
    // 방향을 뒤집는다(옛 원본은 전체 복사가 필요한 `stale` 대상이 된다).
    let promoted = promotion(vm, inv, target);
    let mut replication = vm.status.replication.clone();
    // 복제본으로 켜면 그 복구를 남긴다(다음 복구가 덮는다 — 복제가 다시 돌아도 남는다).
    let last_recovery = match promoted {
        Some(replica) => Some(ReplicaRecovery {
            from: failed.id,
            node: target,
            synced_at: replica.synced_at.unwrap_or_default(),
            at: crate::backups::now(),
        }),
        None => vm.status.last_recovery,
    };
    let last_error = match promoted {
        Some(replica) => {
            let name = inv
                .nodes
                .iter()
                .find(|n| n.id == target)
                .map_or_else(|| target.to_string(), |n| n.name.clone());
            reverse_replicas(&mut replication, failed.id, target);
            format!(
                "recovering: node {} failed; restarting from the replica on node {name} taken at {} (writes after that are lost)",
                failed.name,
                utc(replica.synced_at.unwrap_or_default())
            )
        }
        None => {
            // 복제본 없이 복제 대상 노드에서 켜면 그 노드는 이제 VM의 노드라 대상이 아니다: 그 항목과 (끝나지 못한 앞
            // 복구의) 승격 표시를 지운다(스펙에서도 뺀다 — 아래).
            if vm.spec.replication.iter().any(|t| t.node == target) {
                replication.retain(|r| r.node != target);
                for r in &mut replication {
                    r.promote = false;
                }
            }
            format!("recovering: node {} failed", failed.name)
        }
    };
    let status = VmStatus {
        phase: VmPhase::Stopped,
        node: None,
        pid: None,
        migration: None,
        last_error: Some(last_error),
        ha,
        replication,
        last_recovery,
        ..vm.status.clone()
    };
    let command = status_command::<VmSpec>(vm.id, vm.revision, &status)?;
    let revision = fence.write(ctx, command, None).await?;
    let mut spec = vm.spec.clone();
    spec.node = Some(target);
    if promoted.is_some() {
        reverse_targets(&mut spec, vm, inv, failed.id, target);
    } else {
        spec.replication.retain(|t| t.node != target);
    }
    if stays_stopped(vm) {
        spec.power = PowerState::Stopped;
    }
    let command = Command::UpdateSpec {
        kind: VmSpec::KIND,
        id: vm.id,
        expected_revision: Some(revision),
        labels: vm.labels.clone(),
        spec: serde_json::to_value(&spec)?,
    };
    fence.write(ctx, command, Some(target)).await?;
    queue.moved.push(vm.name.clone());
    // 다음 VM의 규칙과 미할당 메모리에 센다.
    if spec.power == PowerState::Running {
        queue.starting.add(target, vm.id, Instant::now());
    }
    count_move(assign, vm, target);
    finish(ctx, vm, failed, target).await;
    Ok(())
}

/// 창 안에서 이미 `max_relocate`번 옮긴 VM을 끈다(`error`): spec power를 Stopped로 쓴 뒤 status에 phase
/// Failed와 `ha.error`를 쓰고 요청을 지운다. spec을 먼저 쓴다: 요청을 먼저 지우면 그 노드가 spec을 쓰기 전에
/// 다시 켤 수 있다. 그 사이 그 노드가 꺼진 VM의 요청을 지우며 status를 썼으면 다시 읽어 쓴다. 그 사이 리더를
/// 잃으면 오류 표시 없이 꺼진 채 남는다(안전한 쪽).
async fn give_up(ctx: Ctx<'_>, vm: &Vm, from: &Node, ha: VmHaStatus) -> Result<(), ClusterError> {
    let error = format!("gave up after {} relocations", ha.relocations.len());
    tracing::warn!(vm = %vm.name, node = %from.name, error = %error, "HA VM keeps failing; leaving it stopped");
    let mut spec = vm.spec.clone();
    spec.power = PowerState::Stopped;
    let mut revision = write(ctx, spec_command(vm, vm.revision, &spec)?).await?;
    let mut current = vm.status.clone();
    for _ in 0..TASK_FAIL_ATTEMPTS {
        let status = VmStatus {
            phase: VmPhase::Failed,
            pid: None,
            last_error: Some(format!("HA {error}")),
            ha: Some(VmHaStatus {
                relocate_from: None,
                error: Some(error.clone()),
                ..ha.clone()
            }),
            ..current
        };
        match update_status_checked::<VmSpec>(ctx, vm.id, revision, &status).await {
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {
                match ctx.cluster.get::<VmSpec>(vm.id)? {
                    Some(v)
                        if v.spec.power == PowerState::Stopped && v.spec.node == vm.spec.node =>
                    {
                        revision = v.revision;
                        current = v.status;
                    }
                    // 사용자가 다시 켰거나 옮겼다.
                    _ => return Ok(()),
                }
            }
            r => return r.map(|_| ()),
        }
    }
    Ok(())
}

/// [`pick`]의 결과에서 옮길 노드. 놓을 곳이 없으면 그 이유를 status에 남기고(같으면 다시 쓰지 않는다)
/// None이다.
async fn placed(ctx: Ctx<'_>, vm: &Vm, pick: Pick) -> Result<Option<Uuid>, ClusterError> {
    match pick {
        Pick::Node(target) => Ok(Some(target)),
        Pick::Violating(target, rules) => {
            tracing::warn!(vm = %vm.name, rules = ?rules, "HA recovery breaks placement rules that allow it (ha_may_violate)");
            Ok(Some(target))
        }
        Pick::NoNode(_) | Pick::NoGpu(_) => {
            let error = pick_error(&pick).unwrap_or_default();
            // 계획 94-5: GPU 자리가 없으면 `ha.waiting: insufficient_gpu`(DPM이 그 풀의 대기 노드를 깨운다)
            let waiting = matches!(pick, Pick::NoGpu(_)).then(|| INSUFFICIENT_GPU.to_string());
            let was = vm.status.ha.as_ref().and_then(|ha| ha.waiting.clone());
            if vm.status.last_error.as_ref() != Some(&error) || was != waiting {
                let ha = if was == waiting {
                    vm.status.ha.clone()
                } else {
                    Some(VmHaStatus {
                        waiting,
                        ..vm.status.ha.clone().unwrap_or_default()
                    })
                    .filter(|ha| *ha != VmHaStatus::default())
                };
                let status = VmStatus {
                    last_error: Some(error.clone()),
                    ha,
                    ..vm.status.clone()
                };
                update_status_checked::<VmSpec>(ctx, vm.id, vm.revision, &status).await?;
                tracing::warn!(vm = %vm.name, error = %error, "HA cannot find a node for the VM");
            }
            Ok(None)
        }
        Pick::Blocked(ref rules) => {
            let error = pick_error(&pick).unwrap_or_default();
            let ha = vm.status.ha.clone().unwrap_or_default();
            if vm.status.last_error.as_ref() != Some(&error) || ha.error.as_ref() != Some(&error) {
                let status = VmStatus {
                    last_error: Some(error.clone()),
                    ha: Some(VmHaStatus {
                        error: Some(error),
                        ..ha
                    }),
                    ..vm.status.clone()
                };
                update_status_checked::<VmSpec>(ctx, vm.id, vm.revision, &status).await?;
                tracing::warn!(vm = %vm.name, rules = ?rules, "placement rules leave no node for the HA VM");
            }
            Ok(None)
        }
    }
}

/// 놓을 곳이 없는 [`Pick`]의 문구: 복구가 VM의 `last_error`에 남기는 것([`placed`])이고 시뮬레이션의 `stranded` 이유다.
/// 놓을 곳이 있으면 None.
pub(crate) fn pick_error(pick: &Pick) -> Option<String> {
    match pick {
        Pick::NoNode(detail) => Some(detail.clone().unwrap_or_else(|| NO_NODE.into())),
        Pick::NoGpu(why) => Some(format!("{NO_NODE}: {why}")),
        Pick::Blocked(rules) => Some(format!(
            "HA cannot place this VM: placement rule {}",
            rules.join(", ")
        )),
        Pick::Node(_) | Pick::Violating(..) => None,
    }
}

/// 옮겨 달라고 한 노드: 재시작 횟수를 넘긴 HA VM이 아직 그 노드에 배정되어 있고 켜져 있다.
fn relocating(vm: &Vm) -> Option<Uuid> {
    let from = vm.status.ha.as_ref()?.relocate_from?;
    (vm.spec.node == Some(from)
        && vm.spec.power == PowerState::Running
        && vm.spec.ha_active()
        && !vm.status.ft_decides()
        && vm.status.live_restore.is_none()
        && !vm.status.fleet_held())
    .then_some(from)
}

/// 옮기기 창 안에서 다른 노드로 옮긴 기록이 있는 VM
fn relocated_recently(vm: &Vm, unix: u64) -> bool {
    vm.status.ha.as_ref().is_some_and(|ha| {
        ha.relocations
            .iter()
            .any(|at| at.saturating_add(RELOCATE_WINDOW.as_secs()) > unix)
    })
}

/// 재시작 횟수를 넘겨 옮겨 달라고 한 HA VM(이름 순)을 그 노드를 뺀 곳으로 옮긴다(복구와 같은 순서·쓰기:
/// status를 먼저 쓰고 spec의 노드를 바꾼다). 창 안에서 이미 `max_relocate`번 옮겼으면 옮기지 않고 끈다
/// ([`give_up`]). 그 노드가 살아 있을 때만 한다(죽었으면 복구가 옮긴다). 그 노드의 reconciler는 요청이
/// 있는 동안 VM을 켜지 않고 status도 쓰지 않으므로 펜싱하지 않는다. 쓰기는 revision을 확인하므로 결과를
/// 모르면 다음 tick에 다시 읽어 남은 단계를 한다: 옮기는 status(`node` 없음)를 이미 썼으면 기록을 다시
/// 세지 않고 spec만 쓴다. 옮기거나 껐으면 true.
async fn relocate(
    ctx: Ctx<'_>,
    inv: &Inventory,
    leases: &Leases,
    now: Instant,
    b: Instant,
    health: &Health<'_>,
    scorer: &Scorer<'_>,
) -> bool {
    let mut vms: Vec<(&Vm, &Node)> = inv
        .vms
        .iter()
        .filter_map(|vm| {
            let from = relocating(vm)?;
            let node = inv.nodes.iter().find(|n| n.id == from)?;
            alive(now, b, leases, node).then_some((vm, node))
        })
        .collect();
    vms.sort_by(|a, b| a.0.name.cmp(&b.0.name));
    let mut assign = Assign::default();
    let mut changed = false;
    for (vm, from) in vms {
        match relocate_vm(
            ctx,
            inv,
            &mut assign,
            leases,
            now,
            b,
            vm,
            from,
            health,
            scorer,
        )
        .await
        {
            Ok(done) => changed |= done,
            Err(e) => {
                tracing::info!(vm = %vm.name, error = %e, "cannot relocate HA VM; will retry");
            }
        }
    }
    changed
}

/// VM 하나를 옮기거나 끈다([`relocate`]). 옮기거나 껐으면 true.
#[allow(clippy::too_many_arguments)]
async fn relocate_vm(
    ctx: Ctx<'_>,
    inv: &Inventory,
    assign: &mut Assign,
    leases: &Leases,
    now: Instant,
    b: Instant,
    vm: &Vm,
    from: &Node,
    health: &Health<'_>,
    scorer: &Scorer<'_>,
) -> Result<bool, ClusterError> {
    let policy = vm.spec.ha.clone().unwrap_or_default();
    let mut ha = vm.status.ha.clone().unwrap_or_default();
    // 옮기는 status를 이미 썼다(spec 쓰기만 남았다).
    let prepared = vm.status.node.is_none();
    let mut revision = vm.revision;
    if !prepared {
        let unix = unix_now();
        ha.relocations
            .retain(|at| at.saturating_add(RELOCATE_WINDOW.as_secs()) > unix);
        if ha.relocations.len() >= usize::from(policy.max_relocate) {
            give_up(ctx, vm, from, ha).await?;
            return Ok(true);
        }
        ha.relocations.push(unix);
        ha.relocated_from = Some(from.id);
    }
    let migrating = vm.status.migration.as_ref().map(|m| m.node);
    let eligible = |n: &Node| {
        n.id != from.id
            && Some(n.id) != migrating
            && alive(now, b, leases, n)
            && !health.blocks(vm, n, inv)
    };
    // 노드가 살아 있으므로 복제본(옛 시점)이 아니라 그 노드의 디스크로만 다시 켤 수 있다.
    let choice = pick(vm, inv, assign, eligible, scorer, false, Admission::Normal);
    let Some(target) = placed(ctx, vm, choice).await? else {
        return Ok(false);
    };
    if !prepared {
        // 요청(`relocate_from`)은 남긴다: spec을 바꾸기 전에 그 노드가 다시 켜지 않게. 받은 노드가 켤 때 지운다.
        let status = VmStatus {
            phase: VmPhase::Stopped,
            node: None,
            pid: None,
            migration: None,
            // HA 검사(`restart_elsewhere`)로 끈 VM은 노드가 남긴 이유를 그대로 보인다.
            last_error: Some(match vm.status.last_error.as_deref() {
                Some(error) if error.starts_with("HA check ") => format!("relocating: {error}"),
                // 크래시로 옮기는 VM은 Failed다.
                _ if vm.status.phase == VmPhase::Stopped => {
                    format!("relocating: node {} is not trusted", from.name)
                }
                _ => format!("relocating: the VM failed too often on node {}", from.name),
            }),
            ha: Some(VmHaStatus {
                error: None,
                waiting: None,
                ..ha
            }),
            ..vm.status.clone()
        };
        revision = update_status_checked::<VmSpec>(ctx, vm.id, revision, &status).await?;
    }
    let mut spec = vm.spec.clone();
    spec.node = Some(target);
    if policy.state == HaState::Stopped {
        spec.power = PowerState::Stopped;
    }
    write(ctx, spec_command(vm, revision, &spec)?).await?;
    tracing::warn!(vm = %vm.name, from = %from.name, to = %target, "relocated HA VM that failed too often");
    if spec.power == PowerState::Running {
        assign.place(vm.id, target);
    }
    Ok(true)
}

/// [`pick`]의 결과
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Pick {
    /// 조건과 hard 규칙에 맞는 가장 나은 노드
    Node(Uuid),
    /// hard 규칙에 맞는 노드는 없지만, 막는 규칙이 모두 `ha_may_violate`라 어기고 놓을 노드(위반이 가장
    /// 적은 노드)와 그 규칙
    Violating(Uuid, Vec<String>),
    /// 노드 조건부터 맞는 노드가 없다. 노드 로컬 풀 디스크에 쓸 수 있는 복제본이 없어서이면 그 문구다.
    NoNode(Option<String>),
    /// GPU VM: 노드 조건에 맞는 노드가 없다(GPU 자리가 모자란 노드가 있으면 무엇이 왜 모자란지 — 계획 94-5 `insufficient_gpu`)
    NoGpu(String),
    /// 노드 조건에 맞는 노드를 모두 막는 hard 규칙(이름 순)
    Blocked(Vec<String>),
}

/// 복구할 노드를 고른다: `eligible`이고 노드 조건에 맞는 노드 가운데 hard 규칙을 어기지 않는 노드를 [`placement::compare`]
/// 순서(부하 점수 포함)로 견줘 가장 나은 것. `replicas`면 노드 로컬 풀 디스크가 있는 VM은 쓸 수 있는 복제본이 있는
/// 노드도 받고([`crate::scheduler::replica_fits`]) 복제본의 시점이 새로운 노드가 먼저다(잃는 데이터가 적은 쪽, [`data_point`]). 아니면
/// (살아 있는 노드에서 옮기는 다시 켜기) 디스크가 있는 노드만 본다. 오버커밋 한도는 `admission`의 천장으로 본다(계획 86 —
/// 죽은 노드의 복구는 [`Admission::Failover`], 살아 있는 노드에서 옮기는 다시 켜기는 보통 한도). 비상 천장에도 들지 않아
/// 놓을 곳이 없으면 그 까닭([`failover_shortfall`])이다.
pub(crate) fn pick(
    vm: &Vm,
    inv: &Inventory,
    assign: &Assign,
    eligible: impl Fn(&Node) -> bool,
    scorer: &Scorer,
    replicas: bool,
    admission: Admission,
) -> Pick {
    let fits_on = |n: &Node| {
        if replicas {
            replica_fits_admit(vm, inv, n, assign, admission).is_ok()
        } else {
            vm_fits_admit(vm, inv, n, assign, admission).is_ok()
        }
    };
    match pick_by(vm, inv, assign, &eligible, scorer, replicas, fits_on) {
        // 계획 94-5: GPU VM은 GPU 자리를 기다린다(GPU 노드가 모두 꺼졌거나 대기여도 — DPM이 그 풀의 노드를 깨운다).
        Pick::NoNode(None) if !vm.spec.gpus.is_empty() => Pick::NoGpu(
            gpu_shortfall(vm, inv, assign, &eligible, admission)
                .unwrap_or_else(|| "no online node can take its GPUs".into()),
        ),
        Pick::NoNode(None) if admission == Admission::Failover => Pick::NoNode(
            failover_shortfall(vm, inv, assign, &eligible, replicas)
                .map(|why| format!("{NO_NODE}: {why}")),
        ),
        other => other,
    }
}

/// [`pick`]과 같되 도는 VM을 라이브 마이그레이션으로 옮길 곳이다(HA 검사의 옮기기): 복제본이 있는 노드도 받고 CPU는
/// 켤 때 기록한 것으로 본다([`replica_migration_fits`] — 리뷰 1 I3). 스펙을 새로 해석하면 보류 CPU 바뀜이 있는 VM이
/// 옮길 곳을 잃는다.
pub(crate) fn pick_live(
    vm: &Vm,
    inv: &Inventory,
    assign: &Assign,
    eligible: impl Fn(&Node) -> bool,
    scorer: &Scorer,
) -> Pick {
    // 계획 94-5·106: GPU VM·기밀 VM은 라이브로 옮기지 않는다.
    match cold_only(vm) {
        Some("has GPUs") => {
            return Pick::NoNode(Some(format!("{NO_NODE}: GPU VMs cannot be migrated live")));
        }
        Some("container") => {
            return Pick::NoNode(Some(format!(
                "{NO_NODE}: containers cannot be migrated live"
            )));
        }
        Some(_) => {
            return Pick::NoNode(Some(format!(
                "{NO_NODE}: confidential VMs cannot be migrated live"
            )));
        }
        None => {}
    }
    let fits_on = |n: &Node| replica_migration_fits_with(vm, inv, n, assign).is_ok();
    pick_by(vm, inv, assign, eligible, scorer, true, fits_on)
}

fn pick_by(
    vm: &Vm,
    inv: &Inventory,
    assign: &Assign,
    eligible: impl Fn(&Node) -> bool,
    scorer: &Scorer,
    replicas: bool,
    fits_on: impl Fn(&Node) -> bool,
) -> Pick {
    let fits: Vec<&Node> = inv
        .nodes
        .iter()
        .filter(|n| eligible(n) && fits_on(n))
        .collect();
    if fits.is_empty() {
        return Pick::NoNode(if replicas {
            no_replica(vm, inv, &eligible)
        } else {
            None
        });
    }
    let ids: BTreeSet<Uuid> = fits.iter().map(|n| n.id).collect();
    let mut found: Vec<Candidate> = fits
        .iter()
        .filter(|n| placement::hard_violations(vm, n, inv, assign).is_empty())
        .map(|n| placement::score_with(vm, n, inv, assign, scorer))
        .collect();
    // 고를 수 있는 노드 가운데 요약이 있는 노드가 없으면 점수를 쓰지 않는다(다른 노드의 요약만 있을 때).
    placement::level_scores(&mut found, scorer);
    let point = |node: Uuid| data_point(vm, inv, node);
    let best = found.iter().copied().min_by(|a, b| {
        point(b.node)
            .cmp(&point(a.node))
            .then(placement::compare(a, b))
    });
    if let Some(c) = best {
        return Pick::Node(c.node);
    }
    let may_violate = |name: &String| {
        inv.rules
            .iter()
            .any(|r| &r.name == name && r.spec.ha_may_violate)
    };
    let mut blocking = BTreeSet::new();
    let mut fallback: Option<(Vec<String>, Candidate)> = None;
    let unscored = placement::unscored(scorer, ids);
    for node in fits {
        let broken = placement::hard_violations(vm, node, inv, assign);
        if broken.iter().all(may_violate) {
            let mut c = placement::score_with(vm, node, inv, assign, scorer);
            if unscored {
                c.score = 0;
            }
            let better = fallback.as_ref().is_none_or(|(rules, best)| {
                point(best.node)
                    .cmp(&point(c.node))
                    .then(broken.len().cmp(&rules.len()))
                    .then(placement::compare(&c, best))
                    == Ordering::Less
            });
            if better {
                fallback = Some((broken.clone(), c));
            }
        }
        blocking.extend(broken);
    }
    match fallback {
        Some((rules, c)) => Pick::Violating(c.node, rules),
        None => Pick::Blocked(blocking.into_iter().collect()),
    }
}

/// 죽은 노드 `failed`의 VM을 복구할 노드를 고른다([`pick`]). 꺼진 채 두는 VM은 복제본을 쓰지 않고(꺼진 동안 복제가
/// 멈춰 낡았을 수 있고, 거기로 옮기면 옛 원본이 돌아온 뒤 그 좋은 디스크가 낡은 복제본으로 덮인다) 노드 로컬 풀 디스크
/// 때문에 놓을 곳이 없으면 그 이유를 알린다(그 노드가 돌아오기를 기다린다).
pub(crate) fn recovery_pick(
    vm: &Vm,
    inv: &Inventory,
    assign: &Assign,
    eligible: impl Fn(&Node) -> bool,
    scorer: &Scorer,
    failed: &Node,
) -> Pick {
    let replicas = !stays_stopped(vm);
    let admission = recovery_admission(vm);
    // 계획 59: TPM 상태를 가진 노드가 죽었으면 지금 것의 사본을 가진 노드에서만 켠다. 없으면 켜지 않는다(새 TPM으로
    // 몰래 켜면 게스트가 복구 키를 묻고 멈추거나 봉인한 비밀을 잃는다 — 사람이 고른다).
    if replicas && let Some((holder, copies)) = tpm_copies(vm, inv, failed) {
        let eligible = |n: &Node| eligible(n) && copies.contains(&n.id);
        return match pick(vm, inv, assign, eligible, scorer, replicas, admission) {
            Pick::NoNode(_) => Pick::NoNode(Some(tpm_unavailable(&vm.name, Some(&holder)))),
            other => other,
        };
    }
    match pick(vm, inv, assign, eligible, scorer, replicas, admission) {
        Pick::NoNode(None) if !replicas && !disk_moves(&vm.spec, inv, None).is_empty() => {
            Pick::NoNode(Some(format!(
                "{NO_NODE}: VM is stopped; its newest data is on node {:?}",
                failed.name
            )))
        }
        other => other,
    }
}

/// TPM VM의 지금 TPM 상태를 가진 노드(`tpm_node`)가 죽은 노드 `failed`이거나 오프라인이면 그 노드의 이름과 사본을
/// 가진 노드(`firmware_copies`)다. 기록된 TPM 상태가 없거나(어디서든 새로 만든다) 그 노드가 살아 있으면(받아 온다) None이다.
fn tpm_copies(vm: &Vm, inv: &Inventory, failed: &Node) -> Option<(String, Vec<Uuid>)> {
    if !vm.spec.tpm || vm.status.tpm_sha256.is_none() {
        return None;
    }
    let holder = vm.status.tpm_node?;
    let node = inv.nodes.iter().find(|n| n.id == holder);
    if holder != failed.id && node.is_some_and(|n| n.status.online) {
        return None;
    }
    let name = node.map_or_else(|| holder.to_string(), |n| n.name.clone());
    Some((name, vm.status.firmware_copies.clone()))
}

/// VM을 노드 `node`에서 켜려면 복제본이 있어야 한다: 노드 로컬 풀 디스크가 있고 그 가운데 다른 노드에 있는 것이 있다.
fn needs_replica(vm: &Vm, inv: &Inventory, node: Uuid) -> bool {
    disk_moves(&vm.spec, inv, None).iter().any(|m| {
        inv.volumes
            .iter()
            .find(|v| v.id == m.volume)
            .is_some_and(|v| v.status.node.is_some_and(|n| n != node))
    })
}

/// VM을 노드 `node`에서 켤 때의 디스크 시점(클수록 새롭다): 복제본이 필요 없으면 가장 크고, 쓸 수 있는 복제본이면 그
/// 회차의 시점, 없으면 0이다. [`pick`]이 잃는 데이터가 적은 노드를 먼저 고른다.
fn data_point(vm: &Vm, inv: &Inventory, node: Uuid) -> u64 {
    if !needs_replica(vm, inv, node) {
        return u64::MAX;
    }
    promotion(vm, inv, node)
        .and_then(|r| r.synced_at)
        .unwrap_or_default()
}

/// VM을 노드 `node`에서 켜려면 승격할 복제본: 복제본이 필요하고([`needs_replica`]) 그 노드에 쓸 수 있는 복제본이 있다.
pub(crate) fn promotion<'a>(vm: &'a Vm, inv: &Inventory, node: Uuid) -> Option<&'a ReplicaStatus> {
    if !needs_replica(vm, inv, node) {
        return None;
    }
    replica_moves(vm, inv, node)?;
    vm.status.replication.iter().find(|r| r.node == node)
}

/// 노드 로컬 풀 디스크가 있는 VM에 `eligible` 노드 가운데 쓸 수 있는 복제본을 가진 노드가 없으면 그 이유(첫 로컬 디스크)
fn no_replica(vm: &Vm, inv: &Inventory, eligible: &impl Fn(&Node) -> bool) -> Option<String> {
    let first = disk_moves(&vm.spec, inv, None).into_iter().next()?;
    if inv
        .nodes
        .iter()
        .any(|n| eligible(n) && replica_moves(vm, inv, n.id).is_some())
    {
        return None;
    }
    let volume = inv.volumes.iter().find(|v| v.id == first.volume)?;
    Some(format!(
        "{NO_NODE}: disk {:?} is on node-local pool {:?} and has no ready replica on a live node",
        volume.name, volume.spec.pool
    ))
}

/// 복제본으로 복구할 때의 `status.replication`: 대상 `target`의 항목에만 승격 표시를 하고(대상 노드가 승격하며 지운다 —
/// 앞서 끝나지 못한 복구의 다른 표시는 지운다), 옛 원본 `failed`의 항목을 전체 복사가 필요한 `stale`로 새로 둔다. 다른
/// 대상의 항목은 그대로다.
fn reverse_replicas(replication: &mut Vec<ReplicaStatus>, failed: Uuid, target: Uuid) {
    replication.retain(|r| r.node != failed);
    for r in replication.iter_mut() {
        r.promote = r.node == target;
    }
    replication.push(ReplicaStatus {
        state: ReplicationState::Stale,
        ..ReplicaStatus::pending(failed)
    });
}

/// 복제본으로 복구할 때의 `spec.replication`: 대상 `target`을 옛 원본 `failed`로 바꾼다(복제 방향을 뒤집는다, 일정은
/// 그대로). 옛 원본의 풀은 디스크마다 승격 뒤 풀과 같은 이름이면 비우고, 아니면 첫 로컬 디스크의 옛 풀이다(대상
/// 하나에는 풀을 하나만 둘 수 있다).
fn reverse_targets(spec: &mut VmSpec, vm: &Vm, inv: &Inventory, failed: Uuid, target: Uuid) {
    let moves = replica_moves(vm, inv, target).unwrap_or_default();
    let old: Vec<&str> = moves
        .iter()
        .filter_map(|m| inv.volumes.iter().find(|v| v.id == m.volume))
        .map(|v| v.spec.pool.as_str())
        .collect();
    let same = moves.iter().zip(&old).all(|(m, pool)| m.pool == *pool);
    let pool = (!same)
        .then(|| old.first().map(|p| p.to_string()))
        .flatten();
    for t in spec.replication.iter_mut().filter(|t| t.node == target) {
        *t = ReplicationTarget {
            node: failed,
            schedule: t.schedule.clone(),
            pool: pool.clone(),
        };
    }
}

/// 유닉스 초를 `2026-10-27 05:07:00 UTC` 모양으로
fn utc(secs: u64) -> String {
    let t = time::OffsetDateTime::from_unix_timestamp(secs as i64)
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

/// 자리 잡은 VM(꺼지지 않았고 노드가 있음)이 지금 노드에서 어기는 hard·soft 규칙의 이름(이름 순)
fn violations(vm: &Vm, inv: &Inventory) -> Vec<String> {
    let node = vm
        .spec
        .node
        .filter(|_| vm.spec.power == PowerState::Running)
        .and_then(|id| inv.nodes.iter().find(|n| n.id == id));
    let Some(node) = node else {
        return Vec::new();
    };
    let assign = Assign::default();
    let mut names: BTreeSet<String> = placement::hard_violations(vm, node, inv, &assign)
        .into_iter()
        .collect();
    names.extend(placement::soft_violations(vm, node, inv, &assign));
    names.into_iter().collect()
}

/// 달라진 VM의 `rule_violations`만 쓴다. 그사이 바뀌었으면(revision) 다음 tick에 다시 본다.
async fn update_violations(ctx: Ctx<'_>, inv: &Inventory) {
    for vm in &inv.vms {
        let found = violations(vm, inv);
        if found == vm.status.rule_violations {
            continue;
        }
        let status = VmStatus {
            rule_violations: found,
            ..vm.status.clone()
        };
        if let Err(e) = update_status_checked::<VmSpec>(ctx, vm.id, vm.revision, &status).await {
            tracing::debug!(vm = %vm.name, error = %e, "cannot update rule violations; will retry");
        }
    }
}

impl Failback {
    /// 리스 갱신을 받은 지 `recover_after`가 지나지 않은 HA 가능 노드를 살아 있다고 본다. 이 리더가 갱신을
    /// 받지 않은 노드(기준점 b로 센 노드)는 보지 않는다.
    fn observe(&mut self, now: Instant, leases: &Leases, inv: &Inventory) {
        for n in &inv.nodes {
            let fresh = n.status.ha.is_some_and(|ha| {
                leases.renewed.get(&NodeId(n.id)).is_some_and(|renewed| {
                    now.saturating_duration_since(*renewed)
                        < Duration::from_secs(ha.recover_after_secs)
                })
            });
            // 신뢰되지 않은 노드(계획 205)로는 되돌리지 않는다. 신뢰를 되찾으면 처음부터 센다.
            if fresh && !inv.untrusted.contains_key(&n.id) {
                self.alive_since.entry(n.id).or_insert(now);
            } else {
                self.alive_since.remove(&n.id);
            }
        }
    }

    /// 거절된 되돌아가기를 아직 다시 하지 않을 VM
    fn waiting(&self, vm: Uuid, now: Instant) -> bool {
        self.refused
            .get(&vm)
            .is_some_and(|at| now.saturating_duration_since(*at) < FAILBACK_RETRY)
    }

    /// 이 VM이 되돌아갈 노드: 그룹이 있고 `nofailback`이 아니면, 지금 노드보다 그룹 우선순위가 높고
    /// `after` 넘게 살아 있으며 노드 조건(노드 로컬 풀 디스크가 있는 VM은 쓸 수 있는 복제본이 있는 노드만 —
    /// [`replica_migration_fits`], CPU는 켤 때 기록한 것)과 hard 규칙에 맞고 이 VM에 영향을 주는 HA 검사가 실패하지 않는 노드 가운데 가장 나은 것.
    fn target(
        &self,
        vm: &Vm,
        inv: &Inventory,
        now: Instant,
        after: Duration,
        health: &Health<'_>,
        scorer: &Scorer,
    ) -> Option<Uuid> {
        let name = vm.spec.ha.as_ref()?.group.as_ref()?;
        let group = inv.groups.iter().find(|g| &g.name == name)?;
        if group.spec.nofailback {
            return None;
        }
        let current = inv.nodes.iter().find(|n| Some(n.id) == vm.spec.node)?;
        let here = group.spec.priority(&current.name, &inv.node_groups);
        let assign = Assign::default();
        let mut found: Vec<Candidate> = inv
            .nodes
            .iter()
            .filter(|n| n.id != current.id && group.spec.priority(&n.name, &inv.node_groups) > here)
            .filter(|n| {
                self.alive_since
                    .get(&n.id)
                    .is_some_and(|since| now.saturating_duration_since(*since) >= after)
            })
            // GPU VM·기밀 VM(정책 `restart`)은 꺼서 옮기므로 켤 때의 조건(GPU 자리·기밀 자리)을 본다(계획 94-5·106).
            .filter(|n| {
                if cold_only(vm).is_some() {
                    vm_fits(vm, inv, n, &assign).is_ok()
                } else {
                    replica_migration_fits(vm, inv, n).is_ok()
                }
            })
            .filter(|n| placement::hard_violations(vm, n, inv, &assign).is_empty())
            .filter(|n| !health.blocks(vm, n, inv))
            .map(|n| placement::score_with(vm, n, inv, &assign, scorer))
            .collect();
        placement::level_scores(&mut found, scorer);
        placement::best(&found).map(|c| c.node)
    }
}

/// 되돌아가기: 진행 중인 되돌아가기 Task가 없으면 실행 중인 HA VM(이름 순) 가운데 그룹의 더 우선인 노드가
/// 있는 첫 VM을 그 노드로 라이브 마이그레이션한다(규칙을 지킨다). 거절되면 VM마다 한 번 로그를 남기고
/// 다음 VM을 본다(유지보수·HVF 노드, affinity 상대가 있는 VM 등은 `start_migration`이 거절한다). 거절된
/// VM은 [`FAILBACK_RETRY`] 뒤에 다시 본다. 옮겨 떠난 노드로 되돌아가면 옮기기 한 번으로 센다([`count_failback`]).
/// HA 검사의 끄기 요청(`ha.evict`)이 있는 VM은 보지 않는다.
async fn fail_back(
    ctx: Ctx<'_>,
    failback: &mut Failback,
    inv: &Inventory,
    now: Instant,
    after: Duration,
    health: &Health<'_>,
    scorer: &Scorer<'_>,
) {
    if let Some(task) = failback.task {
        match ctx.cluster.get::<TaskSpec>(task) {
            Ok(Some(t)) if !t.status.state.is_finished() => return,
            Err(_) => return,
            Ok(Some(t)) => {
                if t.status.state == TaskState::Failed {
                    tracing::warn!(vm = %t.spec.target, error = ?t.status.error, "HA failback migration failed; not retrying it");
                    failback.failed.insert(t.spec.target);
                }
                failback.task = None;
            }
            Ok(None) => failback.task = None,
        }
    }
    let unix = unix_now();
    let mut vms: Vec<&Vm> = inv
        .vms
        .iter()
        .filter(|vm| vm.spec.ha_active() && vm.spec.power == PowerState::Running)
        .filter(|vm| vm.status.phase == VmPhase::Running && vm.status.migration.is_none())
        .filter(|vm| vm.status.live_restore.is_none())
        // FT VM은 라이브로 옮길 수 없다. 보조가 어디 있는지가 앞선다.
        .filter(|vm| vm.spec.ft.is_none())
        .filter(|vm| !failback.failed.contains(&vm.id))
        .filter(|vm| !failback.waiting(vm.id, now))
        // 재시작 횟수를 넘겨 옮겨 온 VM은 옮기기 창 안에서 되돌리지 않는다(그 노드에서 다시 크래시하면 error다).
        .filter(|vm| !relocated_recently(vm, unix))
        // HA 검사가 다른 노드에서 다시 켜려고 끄게 한 VM(`ha.evict`)은 건드리지 않는다.
        .filter(|vm| vm.status.ha.as_ref().is_none_or(|ha| ha.evict.is_none()))
        .collect();
    vms.sort_by(|a, b| a.name.cmp(&b.name));
    let gpu_default = crate::scheduler::cluster_gpu_policy(ctx.cluster);
    for vm in vms {
        // 계획 94-5·106: GPU VM·기밀 VM은 라이브로 옮기지 않는다. 정책이 `restart`면 꺼서 옮긴다.
        let gpu = cold_only(vm).is_some();
        if gpu && gpu_policy(vm, gpu_default) != GpuMovePolicy::Restart {
            continue;
        }
        let Some(target) = failback.target(vm, inv, now, after, health, scorer) else {
            continue;
        };
        let started = if gpu {
            start_cold_move(ctx.state, vm.id, target, ctx.state.node).await
        } else {
            start_migration(
                ctx.state,
                vm.id,
                target,
                None,
                vm.spec.node,
                RuleCheck::Enforce,
            )
            .await
            .map(|(task, _)| task)
        };
        match started {
            Ok(task) => {
                tracing::info!(vm = %vm.name, node = %target, task = %task.id, "HA failback: migrating the VM to a preferred node of its group");
                failback.task = Some(task.id);
                failback.refused.remove(&vm.id);
                if vm.status.ha.as_ref().and_then(|ha| ha.relocated_from) == Some(target) {
                    count_failback(ctx, vm, unix).await;
                }
                return;
            }
            Err(e) => {
                if failback.refused.insert(vm.id, now).is_none() {
                    tracing::info!(vm = %vm.name, node = %target, error = %e.message, "HA failback refused");
                }
            }
        }
    }
}

/// 옮겨 떠난 노드(`relocated_from`)로의 되돌아가기를 옮기기 한 번으로 센다: 창 밖 기록을 버리고 지금 시각을
/// 더하고 `relocated_from`을 지운다. 그 노드에서 다시 크래시하면 `max_relocate`에 닿는다(되돌아가기와
/// 옮기기가 창마다 끝없이 돌지 않게). 마이그레이션 Task와 엇갈리면 다시 읽어 쓴다.
async fn count_failback(ctx: Ctx<'_>, vm: &Vm, unix: u64) {
    for _ in 0..TASK_FAIL_ATTEMPTS {
        // 마이그레이션 시작이 status를 썼으므로 다시 읽는다.
        let Ok(Some(current)) = ctx.cluster.get::<VmSpec>(vm.id) else {
            return;
        };
        let mut ha = current.status.ha.clone().unwrap_or_default();
        ha.relocations
            .retain(|at| at.saturating_add(RELOCATE_WINDOW.as_secs()) > unix);
        ha.relocations.push(unix);
        ha.relocated_from = None;
        let status = VmStatus {
            ha: Some(ha),
            ..current.status.clone()
        };
        match update_status_checked::<VmSpec>(ctx, vm.id, current.revision, &status).await {
            Ok(_) => return,
            Err(e) => {
                tracing::info!(vm = %vm.name, error = %e, "cannot count HA failback as a relocation");
            }
        }
    }
}

/// 옮긴 VM의 남은 일: 죽은 노드의 그 VM Task를 실패로 끝내고 기록 Task를 남긴다.
async fn finish(ctx: Ctx<'_>, vm: &Vm, failed: &Node, target: Uuid) {
    // 그 노드의 끝나지 않은 Task가 남으면 VM 조작이 막힌다(`vm_busy`). spec을 쓴 뒤에 읽어야 그
    // 사이에 만든 Task도 본다.
    let error = format!("node {} failed; the VM was recovered by HA", failed.name);
    match ctx.cluster.list::<TaskSpec>() {
        Ok((_, tasks)) => {
            for task in tasks.iter().filter(|t| {
                t.spec.node == failed.id && t.spec.target == vm.id && !t.status.state.is_finished()
            }) {
                fail_task(ctx, task, &error, &failed.name).await;
            }
        }
        Err(e) => tracing::warn!(vm = %vm.name, error = %e, "cannot list tasks of a failed node"),
    }
    let mut record: Task = Resource::new(
        "",
        TaskSpec {
            op: TaskOp::VmHaRecover { from: failed.id },
            target: vm.id,
            node: target,
        },
    );
    record.name = record.id.to_string();
    // 실행기는 끝난 Task를 실행하지 않는다.
    record.status = TaskStatus::record(TaskState::Succeeded, None);
    if let Err(e) = create(ctx, &record).await {
        tracing::warn!(vm = %vm.name, error = %e, "cannot record HA recovery task");
    }
}

/// Task를 실패로 끝낸다. 그사이 바뀌었으면 다시 읽어 끝나지 않았을 때만 다시 쓴다.
async fn fail_task(ctx: Ctx<'_>, task: &Task, error: &str, node: &str) {
    let mut prev = task.status.clone();
    let mut revision = task.revision;
    for _ in 0..TASK_FAIL_ATTEMPTS {
        // 다시 읽은 사이에 시작했으면 그 시작 시각을 잇는다(리뷰 S5).
        let status = TaskStatus::finished(TaskState::Failed, Some(error.into()), Some(&prev))
            .with_failure(Some(
                orbivisor_types::task_failure::TaskFailure::new(
                    orbivisor_types::task_failure::code::HA_NODE_FAILED,
                )
                .param("node", node),
            ));
        match update_status_checked::<TaskSpec>(ctx, task.id, revision, &status).await {
            Ok(_) => return,
            Err(e) => {
                tracing::info!(task = %task.id, error = %e, "cannot fail task of a failed node");
                match ctx.cluster.get::<TaskSpec>(task.id) {
                    Ok(Some(t)) if !t.status.state.is_finished() => {
                        revision = t.revision;
                        prev = t.status;
                    }
                    _ => return,
                }
            }
        }
    }
}

/// 노드 `node`에서 켜져 있기로 된 HA VM. 이런 VM이 없는 노드는 전원을 끄지 않는다(꺼진 `state: stopped` VM은
/// `recover_after` 뒤 자리만 옮긴다).
pub(crate) fn runs_ha(vm: &Vm, node: Uuid) -> bool {
    vm.spec.node == Some(node) && protected(vm) && vm.spec.power == PowerState::Running
}

/// 활성 HA VM이고 그 노드가 펜싱을 맡았다고 알렸다(계획 135). 켜진 채 HA를 켠 뒤 노드가 아직 알리지 않은 VM(`ha.protect_pending`)은
/// HA가 아닌 것처럼 다룬다: 그 노드가 끊겨 새 스펙을 받지 못했으면 VM을 끄지 않으므로 다른 노드에서 켜면 두 벌이 돈다.
///
/// 이중화 기록이 누가 돌릴지 정하는 중인 VM(계획 177)도 HA가 옮기거나 그 몫으로 노드를 끄지 않는다. 살아남은 쪽이 이미 이어 간다. 그 밖의
/// FT VM은 보통 HA VM이다.
pub(crate) fn protected(vm: &Vm) -> bool {
    vm.spec.ha_active() && !vm.status.ha_pending() && !vm.status.ft_decides()
}

/// 노드 `node`에 배정된 HA VM으로 실행하기로 된 것. `state: stopped`는 꺼져 있어도 노드를 옮긴다.
/// 라이브 복원 중인 VM(계획 68 §11.4)은 오버레이가 그 노드에만 있어 다른 노드로 옮기지 않는다. 다른 클러스터와 주고받는
/// 중인 VM(계획 90)도 건드리지 않는다.
pub(crate) fn recoverable(vm: &Vm, node: Uuid) -> bool {
    vm.spec.node == Some(node)
        && protected(vm)
        && vm.status.live_restore.is_none()
        // 계획 90: 다른 클러스터와 주고받는 중인 VM은 아직(또는 더는) 이 클러스터 것이 아니다.
        && !vm.status.fleet_held()
        && (vm.spec.power == PowerState::Running || stays_stopped(vm))
}

/// 노드의 마지막 리스 갱신(없으면 기준점 b) 뒤 지난 시간
pub(crate) fn lease_age(now: Instant, b: Instant, leases: &Leases, node: Uuid) -> Duration {
    let last = leases
        .renewed
        .get(&NodeId(node))
        .map_or(b, |renewed| (*renewed).max(b));
    now.saturating_duration_since(last)
}

/// HA 가능 노드이고 리스가 `recover_after`보다 오래 끝났다.
pub(crate) fn expired(now: Instant, b: Instant, leases: &Leases, node: &Node) -> bool {
    node.status.ha.is_some_and(|ha| {
        lease_age(now, b, leases, node.id) >= Duration::from_secs(ha.recover_after_secs)
    })
}

/// 죽은 것으로 보는 노드: 리스가 `recover_after`보다 오래 끝났거나([`expired`]), 이 리더가 끄고 꺼짐을 확인한 뒤
/// 받은 갱신이 없다.
fn dead(now: Instant, b: Instant, leases: &Leases, node: &Node, attempts: &Attempts) -> bool {
    expired(now, b, leases, node) || attempts.confirmed_off(node.id, leases).is_some()
}

/// 전원 읽기마다 그 노드가 watchdog으로 스스로 꺼졌을 때가 지났는지 적는다: 리스가 `fence_after`(알리지 않는 계획 51 전
/// 노드는 `recover_after`)보다 오래 끝났다. 리뷰 2: HA 검사의 꺼짐 확인(끄기 명령 없이 복구)은 BMC 읽기 하나만 믿지 않고 이때가
/// 지나야 한다 — BMC가 다른 서버를 가리키게 잘못 설정됐어도 그 노드는 이미 스스로 꺼졌으므로 두 번 켜지지 않는다. 끄기 요청
/// ([`PowerFencing::request`])으로 돌리지 않은 까닭: 잘못된 BMC면 다른 서버를 끄고, 끄기도 `fence_after` 전에는 노드가 스스로
/// 꺼졌다는 보장이 없다.
fn self_fenced(
    mut reads: HashMap<Uuid, PowerRead>,
    nodes: &[Node],
    leases: &Leases,
    now: Instant,
    b: Instant,
) -> HashMap<Uuid, PowerRead> {
    for (id, read) in &mut reads {
        read.self_fenced = nodes.iter().find(|n| n.id == *id).is_some_and(|n| {
            n.status.ha.is_some_and(|ha| {
                let after = ha.fence_after_secs.unwrap_or(ha.recover_after_secs);
                lease_age(now, b, leases, n.id) >= Duration::from_secs(after)
            })
        });
    }
    reads
}

/// 복구·미리 고르기의 대상이 될 수 있는 노드: HA 가능 노드이고 리스가 `fence_after`(알리지 않는 계획 51 전 노드는
/// `recover_after`)보다 새롭다. 함께 죽어 아직 `recover_after`가 지나지 않은 노드로 옮기지 않는다.
pub(crate) fn ready(now: Instant, b: Instant, leases: &Leases, node: &Node) -> bool {
    node.status.ha.is_some_and(|ha| {
        let fresh = ha.fence_after_secs.unwrap_or(ha.recover_after_secs);
        lease_age(now, b, leases, node.id) < Duration::from_secs(fresh)
    })
}

/// HA 가능 노드이고 리스가 살아 있다.
fn alive(now: Instant, b: Instant, leases: &Leases, node: &Node) -> bool {
    node.status.ha.is_some_and(|ha| {
        lease_age(now, b, leases, node.id) < Duration::from_secs(ha.recover_after_secs)
    })
}

/// 펜싱 중 표시. 버려질 때(오류, 리더를 잃음, 종료로 멈춤 포함) 지운다. 표시는 리스 표에 있어 임기가
/// 바뀌어도 남으므로 꼭 지워야 한다. 단, 복구 쓰기의 결과를 모르면(쓰는 중 멈춤, `Timeout` 등) 지우지
/// 않는다. 그 쓰기가 나중에 커밋될 수 있기 때문이다.
struct Fence<'a> {
    cluster: &'a Cluster,
    node: NodeId,
    /// 결과를 모르는 쓰기가 있다(쓰는 중이거나 결과를 모름).
    hold: bool,
    /// 결과를 모르는 쓰기와 그것이 spec 쓰기였으면 옮긴 노드
    unknown: Option<(Command, Option<Uuid>)>,
}

impl<'a> Fence<'a> {
    fn begin(cluster: &'a Cluster, node: Uuid) -> Self {
        let node = NodeId(node);
        cluster.begin_fence(node);
        Self {
            cluster,
            node,
            hold: false,
            unknown: None,
        }
    }

    /// 복구 쓰기. 결과를 알 때까지 표시를 쥔다.
    async fn write(
        &mut self,
        ctx: Ctx<'_>,
        command: Command,
        moved_to: Option<Uuid>,
    ) -> Result<u64, ClusterError> {
        self.hold = true;
        let result = ctx.writer.write(ctx.cluster, command.clone()).await;
        if settled(&result) {
            self.hold = false;
        } else {
            self.unknown = Some((command, moved_to));
        }
        result
    }
}

impl Drop for Fence<'_> {
    fn drop(&mut self) {
        if !self.hold {
            self.cluster.end_fence(self.node);
        }
    }
}

/// 복구 쓰기를 적용한다. 시험에서 결과를 모르는 쓰기(`Timeout`)와 임기 변경을 흉내 내려고 바꿔 끼운다.
#[async_trait]
pub trait RecoveryWriter: Send + Sync {
    async fn write(&self, cluster: &Cluster, command: Command) -> Result<u64, ClusterError>;

    /// 결과를 모르는 쓰기를 판정하는 임기(이 임기가 바뀌면 그 쓰기를 정리한다)
    fn term(&self, cluster: &Cluster) -> u64 {
        cluster.leases().term
    }
}

/// 복구 쓰기는 이 노드가 리더일 때만 한다. 다른 노드로 전달하지 않으므로 리더를 잃었으면 `NotLeader`로
/// 끝난다. 펜싱 표시는 이 노드의 리스 표에만 있어, 새 리더에 전달된 쓰기는 그 노드의 갱신(새 리더는
/// 거부하지 않는다)과 엇갈릴 수 있다.
struct LeaderWriter;

#[async_trait]
impl RecoveryWriter for LeaderWriter {
    async fn write(&self, cluster: &Cluster, command: Command) -> Result<u64, ClusterError> {
        cluster
            .execute_as_leader(LeaderRequest::Write { command })
            .await
    }
}

/// 복구에 쓰는 것: 앱 상태(되돌아가기의 마이그레이션), 클러스터와 쓰기 경로
#[derive(Clone, Copy)]
pub(crate) struct Ctx<'a> {
    pub state: &'a AppState,
    pub cluster: &'a Cluster,
    writer: &'a dyn RecoveryWriter,
}

async fn write(ctx: Ctx<'_>, command: Command) -> Result<u64, ClusterError> {
    ctx.writer.write(ctx.cluster, command).await
}

fn spec_command(vm: &Vm, expected_revision: u64, spec: &VmSpec) -> Result<Command, ClusterError> {
    Ok(Command::UpdateSpec {
        kind: VmSpec::KIND,
        id: vm.id,
        expected_revision: Some(expected_revision),
        labels: vm.labels.clone(),
        spec: serde_json::to_value(spec)?,
    })
}

fn status_command<S: ResourceSpec>(
    id: Uuid,
    expected_revision: u64,
    status: &S::Status,
) -> Result<Command, ClusterError> {
    Ok(Command::UpdateStatusIf {
        kind: S::KIND,
        id,
        expected_revision,
        status: serde_json::to_value(status)?,
    })
}

pub(crate) async fn update_status_checked<S: ResourceSpec>(
    ctx: Ctx<'_>,
    id: Uuid,
    expected_revision: u64,
    status: &S::Status,
) -> Result<u64, ClusterError> {
    write(ctx, status_command::<S>(id, expected_revision, status)?).await
}

pub(crate) async fn create<S: ResourceSpec>(
    ctx: Ctx<'_>,
    resource: &Typed<S>,
) -> Result<u64, ClusterError> {
    let command = Command::Create {
        kind: S::KIND,
        resource: serde_json::from_value(serde_json::to_value(resource)?)?,
    };
    write(ctx, command).await
}

#[cfg(test)]
mod tests {
    use orbivisor_cluster::types::Rejection;
    use orbivisor_types::vm::{CpuSpec, MachineType, VmHa};

    use super::*;
    use crate::scheduler::replica_fits;

    fn unknown_at(term: u64) -> Unknown {
        Unknown {
            term,
            vm: Uuid::now_v7(),
            command: Command::Delete {
                kind: VmSpec::KIND,
                id: Uuid::now_v7(),
                expected_revision: None,
            },
            moved_to: None,
        }
    }

    #[test]
    fn the_base_is_taken_again_when_the_term_changes() {
        let t0 = Instant::now();
        let later = t0 + Duration::from_secs(5);
        let mut base: Base = None;
        assert_eq!(base_at(&mut base, 3, t0), t0);
        // 같은 임기에서는 처음 본 시각 그대로다.
        assert_eq!(base_at(&mut base, 3, later), t0);
        // 임기가 바뀌면 다시 잡는다.
        let next = later + Duration::from_secs(5);
        assert_eq!(base_at(&mut base, 4, next), next);
        assert_eq!(base, Some((4, next)));
    }

    #[test]
    fn unknown_writes_of_another_term_are_settled() {
        let (old, same) = (Uuid::now_v7(), Uuid::now_v7());
        let mut unknown = Unknowns::from([(old, unknown_at(3)), (same, unknown_at(4))]);
        let mut moved = vec![];
        assert_eq!(settled_by_term(&mut unknown, 4, &mut moved), vec![old]);
        assert_eq!(unknown.keys().copied().collect::<Vec<_>>(), vec![same]);
        assert!(settled_by_term(&mut unknown, 4, &mut moved).is_empty());
        // 이 노드가 리더가 아니어도 임기가 바뀌면 푼다.
        assert_eq!(settled_by_term(&mut unknown, 5, &mut moved), vec![same]);
        assert!(unknown.is_empty());
        // status 쓰기였으면 남은 단계가 없다.
        assert!(moved.is_empty());
    }

    #[test]
    fn a_spec_write_settled_by_term_keeps_its_remaining_steps() {
        let (node, to) = (Uuid::now_v7(), Uuid::now_v7());
        let u = Unknown {
            moved_to: Some(to),
            ..unknown_at(3)
        };
        let vm = u.vm;
        let mut unknown = Unknowns::from([(node, u)]);
        let mut moved = vec![];
        assert_eq!(settled_by_term(&mut unknown, 4, &mut moved), vec![node]);
        assert!(unknown.is_empty());
        assert_eq!(moved, vec![Moved { vm, from: node, to }]);
    }

    #[test]
    fn only_ok_rejected_and_not_leader_are_settled() {
        assert!(settled(&Ok(1)));
        assert!(settled(&Err(ClusterError::Rejected(
            Rejection::RevisionMismatch {
                expected: 1,
                actual: 2
            }
        ))));
        assert!(settled(&Err(ClusterError::NotLeader {
            leader_id: None,
            leader_addr: None
        })));
        assert!(!settled(&Err(ClusterError::Timeout)));
        assert!(!settled(&Err(ClusterError::Raft("shutting down".into()))));
        assert!(!settled(&Err(ClusterError::Unreachable("x".into()))));
    }

    fn vm(name: &str, priority: Option<u8>, node: Uuid) -> Vm {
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
                disks: vec![],
                nics: vec![],
                power: PowerState::Running,
                restart: Default::default(),
                node: Some(node),
                snapshot_schedule: None,
                ha: priority.map(|priority| VmHa {
                    priority,
                    ..Default::default()
                }),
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

    fn inventory(vms: Vec<Vm>) -> Inventory {
        Inventory {
            nodes: vec![],
            vms,
            volumes: vec![],
            pools: vec![],
            networks: vec![],
            rules: vec![],
            groups: vec![],
            ..Inventory::default()
        }
    }

    /// 이중화 기록이 정하는 VM은 HA의 어느 길로도 건드리지 않고, 보호되지 않은 FT VM은 보통 HA VM이다(계획 177).
    #[test]
    fn ha_leaves_ft_vms_alone() {
        use orbivisor_types::ft::{FtOverlay, FtReason, FtState, FtStatus};
        let (node, other) = (Uuid::now_v7(), Uuid::now_v7());
        let solo = FtState::Solo {
            node: other,
            reason: FtReason::PeerLost,
        };
        let waiting = FtState::Unprotected {
            reason: FtReason::Waiting,
        };
        let paused = FtState::Paused { task: None };
        for (state, unmerged, ours) in [
            (FtState::Protected, false, false),
            (solo.clone(), true, false),
            // 이긴 뒤 바로 푼 것도 합치기 전이면 이긴 노드의 것이다.
            (paused.clone(), true, false),
            (solo, false, true),
            (waiting, false, true),
            (FtState::Seeding, false, true),
            (paused, false, true),
        ] {
            let mut v = vm("ft", Some(50), node);
            v.status.ha = Some(VmHaStatus {
                relocate_from: Some(node),
                ..Default::default()
            });
            v.status.ft = Some(FtStatus {
                state: state.clone(),
                overlay: unmerged.then(|| FtOverlay {
                    node: other,
                    disks: vec![],
                }),
                ..FtStatus::new(node)
            });
            assert_eq!(recoverable(&v, node), ours, "{state:?}");
            assert_eq!(runs_ha(&v, node), ours, "{state:?}");
            assert_eq!(relocating(&v), ours.then_some(node), "{state:?}");
        }
    }

    /// 계획 135: 켜진 채 HA를 켠 뒤 노드가 펜싱을 맡았다고 알리지 않은 VM(`protect_pending`)은 복구하지 않고 그 노드를 그 VM
    /// 몫으로 끄지 않는다. 노드가 표를 지우면(알림) 다시 HA VM이다. 표가 없으면(계획 135 전부터 돌던 VM) 늘 보호 중이다.
    #[test]
    fn unconfirmed_ha_vms_are_not_recovered() {
        let node = Uuid::now_v7();
        let mut pending = vm("p", Some(50), node);
        pending.status.ha = Some(VmHaStatus {
            protect_pending: Some(Uuid::now_v7()),
            ..Default::default()
        });
        assert!(!protected(&pending));
        assert!(!recoverable(&pending, node));
        assert!(!runs_ha(&pending, node));
        // 노드가 알렸다(표를 지움).
        pending.status.ha = None;
        assert!(protected(&pending));
        assert!(recoverable(&pending, node));
        assert!(runs_ha(&pending, node));
    }

    #[test]
    fn recovery_order_is_priority_then_name() {
        let node = Uuid::now_v7();
        let mut vms = [
            vm("b", Some(50), node),
            vm("a", Some(10), node),
            vm("d", Some(90), node),
            // 정책이 `true`인 VM(기본 50)
            vm("c", None, node),
            vm("e", Some(90), node),
        ];
        vms.sort_by(recovery_order);
        let names: Vec<&str> = vms.iter().map(|vm| vm.name.as_str()).collect();
        assert_eq!(names, ["d", "e", "b", "c", "a"]);
    }

    #[test]
    fn starting_vms_leave_when_running_moved_stopped_gone_or_timed_out() {
        let (target, other) = (Uuid::now_v7(), Uuid::now_v7());
        let t0 = Instant::now();
        let t1 = t0 + HA_START_TIMEOUT;
        let waiting = vm("waiting", None, target);
        let mut running = vm("running", None, target);
        running.status.phase = VmPhase::Running;
        running.status.node = Some(target);
        // 다른 노드에서 실행 중이라고 남은 status는 아직 기다린다.
        let mut stale = vm("stale", None, target);
        stale.status.phase = VmPhase::Running;
        stale.status.node = Some(other);
        let moved = vm("moved", None, other);
        let mut off = vm("off", None, target);
        off.spec.power = PowerState::Stopped;
        let late = vm("late", None, target);
        let gone = Uuid::now_v7();
        let mut starting = Starting::default();
        for v in [&waiting, &running, &stale, &moved, &off] {
            starting.add(target, v.id, t1);
        }
        starting.add(target, gone, t1);
        starting.add(target, late.id, t0);
        assert!(starting.full(target, 7));
        let inv = inventory(vec![
            waiting.clone(),
            running,
            stale.clone(),
            moved,
            off,
            late,
        ]);
        starting.prune(&inv, t1);
        let left: Vec<Uuid> = starting.0[&target].keys().copied().collect();
        let mut expected = vec![waiting.id, stale.id];
        expected.sort();
        assert_eq!(left, expected);
        assert!(starting.full(target, 2));
        assert!(!starting.full(target, 3));
        assert!(!starting.full(other, 1));
        // 120초가 지나면 기다리던 VM도 빠지고 빈 노드는 지운다.
        starting.prune(&inv, t1 + HA_START_TIMEOUT);
        assert!(starting.0.is_empty());
    }

    #[test]
    fn plans_are_made_again_after_plan_every_and_not_used_when_old() {
        let every = Duration::from_secs(10);
        let t0 = Instant::now();
        let (node, vm_id, target) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let mut plans = Plans::default();
        assert!(plans.due(t0, every));
        assert!(plans.of(node, t0, every).is_none());
        plans = Plans {
            at: Some(t0),
            targets: BTreeMap::from([(node, BTreeMap::from([(vm_id, target)]))]),
            readiness: None,
            readiness_at: Some(t0),
        };
        assert!(!plans.due(t0 + Duration::from_secs(9), every));
        assert!(plans.due(t0 + every, every));
        assert_eq!(
            plans.of(node, t0 + every * 3, every).unwrap()[&vm_id],
            target
        );
        assert!(
            plans
                .of(node, t0 + every * 3 + Duration::from_secs(1), every)
                .is_none()
        );
        assert!(plans.of(Uuid::now_v7(), t0, every).is_none());
    }

    /// 계획 계산은 실행기 밖에서 하고, 끝나기 전에는 겹쳐 시작하지 않는다. 결과는 끝난 뒤에 받는다. 복구 중에 시작한
    /// 계산(리뷰 1)은 판정과 그 때만 들이고 대상은 그대로 둔다.
    #[tokio::test]
    async fn planning_runs_off_the_runtime_one_at_a_time() {
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let mut planner = Planner::default();
        let mut plans = Plans::default();
        planner.finished(&mut plans, false).await;
        assert_eq!(plans.at, None);
        let at = Instant::now();
        assert!(planner.start(false, move || {
            wait.recv().unwrap();
            Plans {
                at: Some(at),
                readiness_at: Some(at),
                ..Default::default()
            }
        }));
        // 계산 중에는 새로 시작하지 않고 결과도 없다.
        assert!(!planner.start(false, || panic!("started twice")));
        tokio::time::sleep(Duration::from_millis(50)).await;
        planner.finished(&mut plans, false).await;
        assert_eq!(plans.at, None);
        release.send(()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while plans.at.is_none() {
            planner.finished(&mut plans, false).await;
            assert!(std::time::Instant::now() < deadline, "plan never finished");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(plans.at, Some(at));
        // 끝났으니 다시 시작할 수 있다. 판정만 쓰는 계산은 대상과 그 때를 바꾸지 않는다.
        let node = Uuid::now_v7();
        plans.targets = BTreeMap::from([(node, BTreeMap::new())]);
        let later = at + Duration::from_secs(30);
        let readiness = HaReadiness {
            level: orbivisor_types::simulate::ReadinessLevel::Ok,
            spare_mib: 1,
            worst: None,
            reserve: None,
            nodes: vec![],
        };
        let r = readiness.clone();
        assert!(planner.start(true, move || Plans {
            at: Some(later),
            readiness: Some(r),
            readiness_at: Some(later),
            ..Default::default()
        }));
        while plans.readiness_at != Some(later) {
            planner.finished(&mut plans, false).await;
            assert!(std::time::Instant::now() < deadline, "plan never finished");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(plans.at, Some(at));
        assert!(plans.targets.contains_key(&node));
        assert_eq!(plans.readiness, Some(readiness.clone()));
        assert!(!plans.readiness_due(later, Duration::from_secs(10)));
        assert!(plans.readiness_due(later + Duration::from_secs(10), Duration::from_secs(10)));
        // 리뷰 2: 복구 전에 시작한 온전한 계산이 복구 중에 끝나면 판정만 — 대상은 그대로, 이미 든 판정보다 옛것이면 버린다.
        let earlier = at + Duration::from_secs(20);
        assert!(planner.start(false, move || Plans {
            at: Some(earlier),
            targets: BTreeMap::new(),
            readiness: None,
            readiness_at: Some(earlier),
        }));
        while planner.0.is_some() {
            planner.finished(&mut plans, true).await;
            assert!(std::time::Instant::now() < deadline, "plan never finished");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(plans.at, Some(at));
        assert!(plans.targets.contains_key(&node));
        assert_eq!(plans.readiness, Some(readiness.clone()));
        assert_eq!(plans.readiness_at, Some(later));
        let newest = at + Duration::from_secs(40);
        let r = readiness.clone();
        assert!(planner.start(false, move || Plans {
            at: Some(newest),
            targets: BTreeMap::new(),
            readiness: Some(HaReadiness { spare_mib: 2, ..r }),
            readiness_at: Some(newest),
        }));
        while planner.0.is_some() {
            planner.finished(&mut plans, true).await;
            assert!(std::time::Instant::now() < deadline, "plan never finished");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(plans.at, Some(at));
        assert!(plans.targets.contains_key(&node));
        assert_eq!(plans.readiness.as_ref().map(|r| r.spare_mib), Some(2));
        assert_eq!(plans.readiness_at, Some(newest));
    }

    fn attempt(term: u64, outcome: Outcome) -> Attempt {
        Attempt {
            id: 1,
            term,
            reason: LEASE_EXPIRED.into(),
            outcome,
        }
    }

    #[test]
    fn a_node_is_dead_once_its_power_off_is_confirmed_until_it_renews_again() {
        let (off, failed, running, other) = (
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
        );
        let t0 = Instant::now();
        let confirmed = t0 + Duration::from_secs(5);
        let mut attempts = Attempts(BTreeMap::from([
            (off, attempt(3, Outcome::Off(confirmed))),
            (failed, attempt(3, Outcome::Failed(confirmed))),
            (running, attempt(3, Outcome::Running)),
        ]));
        // 끄기 전에 받은 갱신은 상관없다.
        let mut leases = Leases {
            term: 3,
            renewed: BTreeMap::from([(NodeId(off), t0), (NodeId(failed), t0)]),
            ..Default::default()
        };
        assert_eq!(attempts.confirmed_off(off, &leases), Some(confirmed));
        assert_eq!(attempts.confirmed_off(failed, &leases), None);
        assert_eq!(attempts.confirmed_off(running, &leases), None);
        assert_eq!(attempts.confirmed_off(other, &leases), None);
        attempts.forget_revived(&leases);
        assert_eq!(attempts.down(), BTreeSet::from([off, failed, running]));
        // 꺼짐을 확인한 뒤 갱신이 오면(다시 켜졌다) 죽은 것으로 보지 않고 시도를 지운다. 실패한 노드도 다시
        // 갱신하면 지워 다음에 다시 끌 수 있다.
        let later = confirmed + Duration::from_millis(1);
        leases.renewed.insert(NodeId(off), later);
        leases.renewed.insert(NodeId(failed), later);
        leases.renewed.insert(NodeId(running), later);
        assert_eq!(attempts.confirmed_off(off, &leases), None);
        attempts.forget_revived(&leases);
        assert_eq!(attempts.down(), BTreeSet::from([running]));
        // 임기가 바뀌면 지운다.
        leases.term = 4;
        attempts.forget_revived(&leases);
        assert!(attempts.0.is_empty());
    }

    /// HA 가능하고 온라인인 노드
    fn ha_node(name: &str) -> Node {
        use orbivisor_types::node::{Fencing, NodeHa, NodeStatus};
        let mut n: Node = Resource::new(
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
            cpus: 4,
            memory_mib: 8192,
            arch: Some(orbivisor_types::vm::Arch::Aarch64),
            ha: Some(NodeHa {
                fencing: Fencing::Process,
                recover_after_secs: 7,
                fence_after_secs: Some(10),
            }),
            ..Default::default()
        };
        n
    }

    /// 노드 `failed`의 로컬 풀 `local`에 디스크 `root`를 둔 HA VM `web`(복제 대상 `targets`)과 그 클러스터 상태
    fn replicated(failed: &Node, targets: &[&Node]) -> Inventory {
        use orbivisor_types::storage::{PoolBackend, StoragePoolSpec, VolumeSpec};
        use orbivisor_types::vm::{DiskBus, DiskSpec};
        let pool = Resource::new(
            "local",
            StoragePoolSpec {
                backend: PoolBackend::Dir {
                    path: "/srv/local".into(),
                },
                nodes: vec![],
                shared: false,
                backups: false,
                folder: None,
                backup_lock_days: None,
                wipe_on_delete: Default::default(),
            },
        );
        let mut root: orbivisor_types::storage::Volume = Resource::new(
            "root",
            VolumeSpec {
                shared: false,
                encryption: None,
                pool: "local".into(),
                size_bytes: 1 << 30,
                format: orbivisor_types::runtime::ImageFormat::Qcow2,
                content: Default::default(),
                base: None,
                replica_of: None,
            },
        );
        root.status.node = Some(failed.id);
        let mut web = vm("web", Some(50), failed.id);
        web.spec.disks.push(DiskSpec {
            shared: false,
            read_only: false,
            serial: None,
            wwn: None,
            volume: "root".into(),
            bus: DiskBus::VirtioBlk,
            boot_order: None,
        });
        web.spec.replication = targets
            .iter()
            .map(|t| ReplicationTarget {
                node: t.id,
                schedule: "*/5".into(),
                pool: None,
            })
            .collect();
        let mut inv = inventory(vec![web]);
        inv.nodes.push(failed.clone());
        inv.nodes.extend(targets.iter().map(|t| (*t).clone()));
        inv.pools.push(pool);
        inv.volumes.push(root);
        inv
    }

    /// 노드 `node`의 쓸 수 있는 복제본(시점 `synced_at`, 디스크 `root`)
    fn ready_replica(inv: &Inventory, node: &Node, synced_at: u64) -> ReplicaStatus {
        let root = &inv.volumes[0];
        ReplicaStatus {
            state: ReplicationState::Ready,
            generation: Some(Uuid::now_v7()),
            synced_at: Some(synced_at),
            volumes: vec![orbivisor_types::replication::ReplicaVolume {
                id: root.id,
                size_bytes: root.spec.size_bytes,
            }],
            ..ReplicaStatus::pending(node.id)
        }
    }

    /// TPM VM의 상태를 가진 노드가 죽으면 지금 사본을 가진 노드로만 옮기고, 없으면 켜지 않고 그 이유를 남긴다. 상태를
    /// 가진 노드가 살아 있거나 기록된 TPM 상태가 없으면 어디로든 옮긴다(켜는 노드가 받아 오거나 새로 만든다).
    #[test]
    fn a_tpm_vm_is_recovered_only_on_a_node_with_a_current_copy() {
        use orbivisor_types::node::FirmwareCaps;
        let caps = |mut n: Node| {
            n.status.firmware_caps = Some(FirmwareCaps {
                tpm: true,
                secure_boot: false,
            });
            n
        };
        let (failed, a, b) = (
            caps(ha_node("failed")),
            caps(ha_node("a")),
            caps(ha_node("b")),
        );
        let mut web = vm("web", Some(50), failed.id);
        web.spec.firmware = orbivisor_types::vm::Firmware::Uefi;
        web.spec.tpm = true;
        web.status.firmware_node = Some(failed.id);
        web.status.tpm_node = Some(failed.id);
        web.status.tpm_sha256 = Some("ab".repeat(32));
        web.status.firmware_copies = vec![b.id];
        let inv = Inventory {
            nodes: vec![failed.clone(), a.clone(), b.clone()],
            vms: vec![web],
            ..Default::default()
        };
        let eligible = |n: &Node| n.id != failed.id;
        let scorer = Scorer::default();
        let recover = |inv: &Inventory| {
            recovery_pick(
                &inv.vms[0],
                inv,
                &Assign::default(),
                eligible,
                &scorer,
                &failed,
            )
        };
        assert_eq!(recover(&inv), Pick::Node(b.id));
        let mut none = inv.clone();
        none.vms[0].status.firmware_copies.clear();
        assert_eq!(
            recover(&none),
            Pick::NoNode(Some(tpm_unavailable("web", Some("failed"))))
        );
        // 기록된 TPM 상태가 없으면 어디든(메모리가 같으면 이름순 등 배치 순서) 된다.
        none.vms[0].status.tpm_sha256 = None;
        assert!(matches!(recover(&none), Pick::Node(_)));
    }

    /// 미리 고르기도 복구가 다시 고를 때와 같은 판단([`recovery_pick`])이다: TPM 상태를 가진 노드가 죽으면 사본을 가진
    /// 노드를 미리 고르고(배치 순서로는 앞서는 노드가 있어도), 사본이 없으면 미리 고르지 않는다. 미리 고른 대상은 복구가
    /// TPM 사본을 다시 보지 않고 쓰므로 여기서 맞아야 한다.
    #[test]
    fn the_plan_picks_a_tpm_vm_only_a_node_with_a_current_copy() {
        use orbivisor_types::node::FirmwareCaps;
        let caps = |mut n: Node| {
            n.status.firmware_caps = Some(FirmwareCaps {
                tpm: true,
                secure_boot: false,
            });
            n
        };
        let (failed, a, b) = (
            caps(ha_node("failed")),
            caps(ha_node("a")),
            caps(ha_node("b")),
        );
        // 배치 순서(메모리가 같으면 id)로는 a가 앞선다.
        assert!(a.id < b.id);
        let mut web = vm("web", Some(50), failed.id);
        web.spec.firmware = orbivisor_types::vm::Firmware::Uefi;
        web.spec.tpm = true;
        web.status.tpm_node = Some(failed.id);
        web.status.tpm_sha256 = Some("ab".repeat(32));
        web.status.firmware_copies = vec![b.id];
        let mut inv = Inventory {
            nodes: vec![failed.clone(), a.clone(), b.clone()],
            vms: vec![web],
            ..Default::default()
        };
        let leases = Leases::default();
        let now = Instant::now();
        let planned = |inv: &Inventory| {
            plan(
                inv,
                &leases,
                now,
                now,
                &BTreeSet::new(),
                PlacementPolicy::default(),
                None,
            )
            .targets
            .get(&failed.id)
            .cloned()
            .unwrap_or_default()
        };
        let web = inv.vms[0].id;
        assert_eq!(planned(&inv).get(&web), Some(&b.id));
        inv.vms[0].status.firmware_copies.clear();
        assert_eq!(planned(&inv).get(&web), None);
        // 미리 고르지 못한 VM은 버리지 않고 N+1 판정에 남는다(설계 §3.4).
        let plans = plan(
            &inv,
            &leases,
            now,
            now,
            &BTreeSet::new(),
            PlacementPolicy::default(),
            None,
        );
        let readiness = plans.readiness.unwrap();
        assert_eq!(
            readiness.level,
            orbivisor_types::simulate::ReadinessLevel::Insufficient
        );
        let failed_case = readiness
            .nodes
            .iter()
            .find(|n| n.node == failed.id)
            .unwrap();
        assert_eq!(failed_case.stranded[0].vm_name, "web");
        assert_eq!(
            failed_case.stranded[0].reason,
            tpm_unavailable("web", Some("failed"))
        );
        // 기록된 TPM 상태가 없으면 배치 순서대로다.
        inv.vms[0].status.tpm_sha256 = None;
        assert_eq!(planned(&inv).get(&web), Some(&a.id));
    }

    /// 노드 로컬 풀 디스크가 있는 VM은 쓸 수 있는 복제본이 있는 노드로만 옮기고, 둘이면 시점이 새로운 쪽이다. 복사
    /// 중·옛 원본·디스크가 더해진 복제본은 쓰지 않고 그러면 자세한 이유를 남긴다.
    #[test]
    fn a_vm_with_local_disks_is_recovered_only_from_a_ready_replica_newest_first() {
        let (failed, t1, t2, other) = (
            ha_node("failed"),
            ha_node("t1"),
            ha_node("t2"),
            ha_node("other"),
        );
        let mut inv = replicated(&failed, &[&t1, &t2]);
        inv.nodes.push(other.clone());
        let eligible = |n: &Node| n.id != failed.id;
        let scorer = Scorer::default();
        let pick_web = |inv: &Inventory| {
            pick(
                &inv.vms[0],
                inv,
                &Assign::default(),
                eligible,
                &scorer,
                true,
                Admission::Failover,
            )
        };
        let no_replica = Pick::NoNode(Some(
            "HA cannot find a node for this VM: disk \"root\" is on node-local pool \"local\" and has no ready replica on a live node".into(),
        ));
        // 끝난 회차가 없다.
        assert_eq!(pick_web(&inv), no_replica);
        // 살아 있는 노드에서 옮기는 다시 켜기는 복제본을 보지 않는다.
        assert_eq!(
            pick(
                &inv.vms[0],
                &inv,
                &Assign::default(),
                eligible,
                &scorer,
                false,
                Admission::Normal
            ),
            Pick::NoNode(None)
        );
        let (r1, r2) = (ready_replica(&inv, &t1, 100), ready_replica(&inv, &t2, 200));
        inv.vms[0].status.replication = vec![r1.clone(), r2.clone()];
        assert_eq!(pick_web(&inv), Pick::Node(t2.id));
        assert!(replica_fits(&inv.vms[0], &inv, &t1).is_ok());
        assert!(replica_fits(&inv.vms[0], &inv, &other).is_err());
        // 복사 중이면 다른 쪽, 옛 원본도 쓰지 않는다.
        inv.vms[0].status.replication[1].state = ReplicationState::Syncing;
        assert_eq!(pick_web(&inv), Pick::Node(t1.id));
        inv.vms[0].status.replication[0].state = ReplicationState::Stale;
        assert_eq!(pick_web(&inv), no_replica);
        // 디스크 크기가 바뀌었거나 디스크가 더해졌으면 그 회차에 없다.
        inv.vms[0].status.replication = vec![r1, r2];
        inv.volumes[0].spec.size_bytes *= 2;
        assert_eq!(pick_web(&inv), no_replica);
        inv.volumes[0].spec.size_bytes /= 2;
        assert_eq!(pick_web(&inv), Pick::Node(t2.id));
        // 시점이 같으면 지금의 배치 순서다(메모리가 많은 쪽).
        inv.vms[0].status.replication[1].synced_at = Some(100);
        inv.nodes[1].status.memory_mib = 16384;
        assert_eq!(pick_web(&inv), Pick::Node(t1.id));
        // 꺼진 채 두는 VM은 복제본으로 옮기지 않는다(죽은 노드를 기다린다).
        let recover = |inv: &Inventory| {
            recovery_pick(
                &inv.vms[0],
                inv,
                &Assign::default(),
                eligible,
                &scorer,
                &failed,
            )
        };
        assert_eq!(recover(&inv), Pick::Node(t1.id));
        inv.vms[0].spec.ha.as_mut().unwrap().state = HaState::Stopped;
        assert_eq!(
            recover(&inv),
            Pick::NoNode(Some(
                "HA cannot find a node for this VM: VM is stopped; its newest data is on node \"failed\""
                    .into()
            ))
        );
    }

    /// 노드 로컬 풀 디스크의 볼륨이 어느 노드에 있는지 모르면(`status.node` 없음) 복제본이 있어도 그리로 옮기지 않는다
    /// (승격 없이 복제본 파일로 켜지 않게 — 승격도 거절한다). 복제본이 없을 때와 같은 이유를 남긴다.
    #[test]
    fn a_volume_on_an_unknown_node_is_not_recovered_from_a_replica() {
        let (failed, t) = (ha_node("failed"), ha_node("t"));
        let mut inv = replicated(&failed, &[&t]);
        inv.vms[0].status.replication = vec![ready_replica(&inv, &t, 100)];
        let eligible = |n: &Node| n.id != failed.id;
        let scorer = Scorer::default();
        let pick_web = |inv: &Inventory| {
            pick(
                &inv.vms[0],
                inv,
                &Assign::default(),
                eligible,
                &scorer,
                true,
                Admission::Failover,
            )
        };
        assert_eq!(pick_web(&inv), Pick::Node(t.id));
        inv.volumes[0].status.node = None;
        assert_eq!(
            pick_web(&inv),
            Pick::NoNode(Some(
                "HA cannot find a node for this VM: disk \"root\" is on node-local pool \"local\" and has no ready replica on a live node".into(),
            ))
        );
        assert_eq!(promotion(&inv.vms[0], &inv, t.id), None);
    }

    /// 복제본으로 복구하면 대상의 항목에 승격 표시를 하고 옛 원본은 `stale` 대상이 되며, 스펙의 대상도 옛 원본으로
    /// 뒤집힌다(다른 대상은 그대로). 대상 풀이 옛 풀과 다르면 옛 풀을 적는다.
    #[test]
    fn recovering_from_a_replica_reverses_the_replication() {
        use orbivisor_types::storage::{PoolBackend, StoragePoolSpec};
        let (failed, t, u) = (ha_node("failed"), ha_node("t"), ha_node("u"));
        let mut inv = replicated(&failed, &[&t, &u]);
        let (rt, ru) = (ready_replica(&inv, &t, 100), ready_replica(&inv, &u, 50));
        inv.vms[0].status.replication = vec![
            ReplicaStatus {
                error: Some("node \"failed\" is offline".into()),
                ..ReplicaStatus::pending(failed.id)
            },
            rt.clone(),
            // 앞서 끝나지 못한 복구의 승격 표시는 지운다.
            ReplicaStatus {
                promote: true,
                ..ru.clone()
            },
        ];
        let vm = inv.vms[0].clone();
        let promoted = promotion(&vm, &inv, t.id).unwrap();
        assert_eq!(promoted.synced_at, Some(100));
        assert!(promotion(&vm, &inv, failed.id).is_none());
        let mut replication = vm.status.replication.clone();
        reverse_replicas(&mut replication, failed.id, t.id);
        assert_eq!(
            replication,
            [
                ReplicaStatus {
                    promote: true,
                    ..rt.clone()
                },
                ru.clone(),
                ReplicaStatus {
                    state: ReplicationState::Stale,
                    ..ReplicaStatus::pending(failed.id)
                },
            ]
        );
        let mut spec = vm.spec.clone();
        reverse_targets(&mut spec, &vm, &inv, failed.id, t.id);
        assert_eq!(spec.replication[0].node, failed.id);
        assert_eq!(spec.replication[0].schedule, "*/5");
        assert_eq!(spec.replication[0].pool, None);
        assert_eq!(spec.replication[1], vm.spec.replication[1]);
        // T 쪽 풀이 `b`면 옛 원본의 풀 `local`을 적는다.
        let mut b = inv.pools[0].clone();
        b.id = Uuid::now_v7();
        b.name = "b".into();
        b.spec = StoragePoolSpec {
            backend: PoolBackend::Dir {
                path: "/srv/b".into(),
            },
            ..b.spec
        };
        inv.pools.push(b);
        inv.vms[0].spec.replication[0].pool = Some("b".into());
        let vm = inv.vms[0].clone();
        let mut spec = vm.spec.clone();
        reverse_targets(&mut spec, &vm, &inv, failed.id, t.id);
        assert_eq!(spec.replication[0].pool.as_deref(), Some("local"));
        assert_eq!(utc(1_793_077_620), "2026-10-27 05:07:00 UTC");
    }

    #[test]
    fn a_refused_failback_waits_before_it_is_tried_again() {
        let (vm, other) = (Uuid::now_v7(), Uuid::now_v7());
        let t0 = Instant::now();
        let mut failback = Failback::default();
        failback.refused.insert(vm, t0);
        assert!(failback.waiting(vm, t0 + Duration::from_secs(59)));
        assert!(!failback.waiting(vm, t0 + FAILBACK_RETRY));
        assert!(!failback.waiting(other, t0));
    }
}
