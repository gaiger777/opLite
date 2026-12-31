//! 복구 시험 실행기(계획 108 설계 §3.2): 리더가 틱마다(5초) 끝나지 않은 시험마다 관찰(Task 결과, 시험 VM — 이 시험의
//! 라벨이 붙은 것 — 의 실행·게스트 에이전트, 이 시험의 거품 네트워크, 후보 백업)을 모아 순수 상태 기계
//! [`recovery_check::plan`]에 넣고, 나온 할 일을 지금 길(거품 [`crate::bubble`], 복원 [`start_restore`], 켜기·끄기·지우기는
//! DR과 같은 길)로 한 뒤 결과를 [`RecoveryCheckStatus::record`]로 적어 저장한다(버전이 어긋나면 사람이 단 표시만 합쳐 다시
//! 쓰고, 그 밖이면 이번 걸음을 버린다 — 다음 틱에 기록에서 다시).
//!
//! - 이어 가기: 할 일을 내기 전에 이미 낸 것을 찾는다 — 같은 이름·백업·시험 라벨의 복원 Task, 시험을 만든 뒤 낸 그 VM의
//!   켜기·끄기 Task. 그래서 기록을 저장하기 전에 리더가 바뀌어도 같은 일을 두 번 하지 않는다.
//! - 시험 VM은 복원 Task가 만들 때부터 라벨 `orbivisor.io/recovery-check=<시험 id>`를 단다. 지우기·넘기기는 라벨이 맞는
//!   VM만, 거품 지우기도 라벨이 맞는 네트워크만 한다.
//! - 끝난 시험은 남은 것(VM·거품)이 없는 것만 [`KEEP_FINISHED`]개를 넘으면 오래된 것부터 지운다.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::backup::BackupSpec;
use orbivisor_types::network::NetworkSpec;
use orbivisor_types::node::RECOVERY_CHECK;
use orbivisor_types::recovery_check::{
    self, AttemptPhase, BackupSeen, CheckAction, CheckObservation, CheckResult, KEEP_FINISHED,
    RECOVERY_CHECK_LABEL, RecoveryCheck, RecoveryCheckSpec, RecoveryCheckStatus, VmSeen,
};
use orbivisor_types::task::{Task, TaskOp, TaskSpec};
use orbivisor_types::vm::{Vm, VmPhase, VmSpec};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

use super::{label_value, leftovers};
use crate::backups::{RestoreRequest, now, start_restore};
use crate::cluster::missing_feature;
use crate::dr::scheduler::{api_error, outcome, power_task, remove_vm_task, task_since};
use crate::state::AppState;
use crate::vms::{StopMode, is_stopped};

/// 한 틱에 시험 하나로 하는 걸음 수의 한도(상태만 바꾸는 걸음은 이어서 한다)
const STEPS_PER_TICK: usize = 12;

#[derive(Debug, Clone)]
pub struct RecoveryCheckSchedulerConfig {
    /// 시험을 보는 간격
    pub tick: Duration,
}

impl Default for RecoveryCheckSchedulerConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(5),
        }
    }
}

/// 복구 시험 반복 작업. 모든 노드에서 띄우고 리더인 노드에서만 일한다.
pub struct RecoveryCheckScheduler {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl RecoveryCheckScheduler {
    pub fn spawn(state: Arc<AppState>, config: RecoveryCheckSchedulerConfig) -> Self {
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run(state, config, rx)),
        }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

async fn run(
    state: Arc<AppState>,
    config: RecoveryCheckSchedulerConfig,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut interval = tokio::time::interval(config.tick);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
        }
        // 선거 중에는 기록이 오래 걸릴 수 있으므로 종료 요청과 겨룬다.
        tokio::select! {
            _ = &mut shutdown => return,
            _ = Box::pin(tick(&state)) => {}
        }
    }
}

/// 스케줄러가 볼 시험인지: 끝나지 않았고, 켜 둔 시험이면 무언가(뒷정리·취소·넘기기)를 청했다.
fn wants_work(check: &RecoveryCheck) -> bool {
    let s = &check.status;
    match s.state {
        recovery_check::CheckState::Kept => {
            s.cleanup_requested || s.cancel_requested || s.promote.is_some()
        }
        state => !state.is_finished(),
    }
}

async fn tick(state: &Arc<AppState>) {
    let cluster = &state.cluster;
    if cluster.members().leader != Some(cluster.id()) {
        return;
    }
    // 새 리더는 이전 커밋을 아직 적용하지 않았을 수 있으므로 장벽 뒤에 목록을 읽는다.
    if cluster.read_barrier().await.is_err() {
        return;
    }
    // 복구 보류(계획 143-3) 중에는 예약 작업을 하지 않는다.
    if crate::restore_hold::active(cluster) {
        return;
    }
    // 옛 노드는 시험 기록을 풀지 못한다.
    if !missing_feature(cluster, RECOVERY_CHECK).is_ok_and(|old| old.is_empty()) {
        return;
    }
    let Ok((_, checks)) = cluster.list::<RecoveryCheckSpec>() else {
        return;
    };
    for check in checks.iter().filter(|c| wants_work(c)) {
        if let Err(e) = Box::pin(step_check(state, check.clone())).await {
            tracing::warn!(check = %check.name, error = %e, "recovery check step failed");
        }
    }
    prune(cluster, &checks).await;
}

/// 시험 하나의 걸음들: 할 일이 없거나(`Wait`) 저장하지 못할 때까지, 한도 안에서
async fn step_check(state: &Arc<AppState>, mut check: RecoveryCheck) -> Result<(), String> {
    for _ in 0..STEPS_PER_TICK {
        let obs = Box::pin(observe(state, &check)).await?;
        let action = recovery_check::plan(&check, &obs);
        let mut next = match &action {
            CheckAction::Wait => return Ok(()),
            CheckAction::Update(s) => (**s).clone(),
            _ => {
                let result = Box::pin(act(state, &check, &action)).await;
                if let CheckResult::Failed(e) = &result {
                    tracing::info!(check = %check.name, ?action, error = %e, "recovery check action failed");
                }
                let mut next = check.status.clone();
                next.record(&action, result);
                next
            }
        };
        if next == check.status {
            return Ok(());
        }
        match save(&state.cluster, &check, &mut next).await {
            Some(revision) => {
                check.status = next;
                check.revision = revision;
            }
            None => return Ok(()),
        }
    }
    Ok(())
}

/// 상태를 저장한다. 그사이 사람이 단 표시(취소·뒷정리·넘기기)만 바뀌었으면 합쳐 다시 쓰고, 다른 것이 바뀌었으면 이번
/// 걸음을 버린다(다음 틱에 기록에서 다시 — 이미 낸 Task는 찾아 쓴다). 저장했으면 새 버전.
async fn save(
    cluster: &Cluster,
    check: &RecoveryCheck,
    next: &mut RecoveryCheckStatus,
) -> Option<u64> {
    let mut base = check.status.clone();
    let mut revision = check.revision;
    for _ in 0..5 {
        match cluster
            .update_status_checked::<RecoveryCheckSpec>(check.id, revision, next)
            .await
        {
            Ok(r) => return Some(r),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {
                let Ok(Some(fresh)) = cluster.get::<RecoveryCheckSpec>(check.id) else {
                    return None;
                };
                let mut same = fresh.status.clone();
                same.cancel_requested = base.cancel_requested;
                same.cleanup_requested = base.cleanup_requested;
                same.promote.clone_from(&base.promote);
                if same != base {
                    return None;
                }
                next.cancel_requested |= fresh.status.cancel_requested;
                next.cleanup_requested |= fresh.status.cleanup_requested;
                if base.promote.is_none() && next.promote.is_none() {
                    next.promote.clone_from(&fresh.status.promote);
                }
                base = fresh.status;
                revision = fresh.revision;
            }
            Err(e) => {
                tracing::warn!(check = %check.name, error = %e, "cannot store the recovery check");
                return None;
            }
        }
    }
    None
}

// ---- 관찰 ----

/// VM이 돌고 있다(켜는 중·끄는 중 포함 — 꺼졌거나 실패했으면 아님)
fn running(vm: &Vm) -> bool {
    !matches!(vm.status.phase, VmPhase::Stopped | VmPhase::Failed)
}

async fn observe(state: &Arc<AppState>, check: &RecoveryCheck) -> Result<CheckObservation, String> {
    let cluster = &state.cluster;
    let err = |e: ClusterError| e.to_string();
    let id = label_value(check);
    let mut obs = CheckObservation {
        now: now(),
        ..Default::default()
    };
    for t in check.status.attempts.iter().filter_map(|a| a.task) {
        if let Some(task) = cluster.get::<TaskSpec>(t).map_err(err)? {
            obs.tasks
                .insert(t, outcome(task.status.state, task.status.error.clone()));
        }
    }
    for b in &check.spec.backups {
        if let Some(backup) = cluster.get::<BackupSpec>(*b).map_err(err)? {
            obs.backups.insert(*b, BackupSeen::of(&backup));
        }
    }
    let vms = cluster.list::<VmSpec>().map_err(err)?.1;
    let attempt = check.status.attempts.last();
    let wanted = attempt.and_then(|a| a.vm.as_deref());
    if let Some(vm) = vms.iter().find(|v| {
        Some(v.name.as_str()) == wanted && v.labels.get(RECOVERY_CHECK_LABEL) == Some(&id)
    }) {
        let up = running(vm);
        let waiting = attempt.is_some_and(|a| a.phase == AttemptPhase::Waiting);
        let guest = if up && waiting {
            Box::pin(crate::guest::cached_info(state, vm))
                .await
                .map(|info| recovery_check::GuestSeen::from(&info))
        } else {
            None
        };
        obs.vm = Some(VmSeen {
            id: vm.id,
            running: up,
            // `started_at`은 밀리초다.
            running_since: vm.status.started_at.filter(|_| up).map(|ms| ms / 1000),
            guest,
        });
    }
    obs.taken_names = vms.into_iter().map(|v| v.name).collect();
    obs.networks = cluster
        .list::<NetworkSpec>()
        .map_err(err)?
        .1
        .into_iter()
        .filter(|n| n.labels.get(RECOVERY_CHECK_LABEL) == Some(&id))
        .map(|n| n.name)
        .collect();
    Ok(obs)
}

// ---- 할 일 ----

async fn act(state: &Arc<AppState>, check: &RecoveryCheck, action: &CheckAction) -> CheckResult {
    let done = |r: Result<(), String>| r.map_or_else(CheckResult::Failed, |()| CheckResult::Done);
    let task = |r: Result<Option<Uuid>, String>| match r {
        Ok(Some(t)) => CheckResult::Task(t),
        Ok(None) => CheckResult::Done,
        Err(e) => CheckResult::Failed(e),
    };
    match action {
        CheckAction::CreateBubble { name, like } => {
            done(Box::pin(create_bubble(state, check, name, like)).await)
        }
        CheckAction::Restore { .. } => Box::pin(restore(state, check, action))
            .await
            .unwrap_or_else(CheckResult::Failed),
        CheckAction::Start { vm } => task(Box::pin(start(state, check, vm)).await),
        CheckAction::Stop { vm } => task(Box::pin(stop(state, check, vm)).await),
        CheckAction::DeleteVm { vm_id } => task(Box::pin(delete_vm(state, check, *vm_id)).await),
        CheckAction::DeleteBubble { name } => done(
            crate::bubble::remove(state, name, (RECOVERY_CHECK_LABEL, &label_value(check))).await,
        ),
        CheckAction::RecordBoot { backup, boot } => {
            done(record_boot(&state.cluster, *backup, boot).await)
        }
        CheckAction::Promote { vm_id, networks } => {
            done(Box::pin(promote(state, check, *vm_id, networks)).await)
        }
        CheckAction::Update(_) | CheckAction::Wait => CheckResult::Done,
    }
}

/// 시험을 만든 뒤 낸 Task 가운데 `pick`이 고른 것(새것부터). uuid v7이라 id 차례가 만든 차례다.
fn task_after(
    cluster: &Cluster,
    check: &RecoveryCheck,
    pick: impl Fn(&Task) -> bool,
) -> Result<Option<Uuid>, String> {
    task_since(cluster, None, |t| t.id > check.id && pick(t))
}

/// 거품: 원본 네트워크 `like`의 서브넷(유동 풀·IPv6 알리기 빼고)과 MTU(SDN이면)를 본뜬다. 원본이 없거나(사용자 NAT 등)
/// 서브넷이 없으면 서브넷 없음(L2만).
async fn create_bubble(
    state: &Arc<AppState>,
    check: &RecoveryCheck,
    name: &str,
    like: &str,
) -> Result<(), String> {
    let source = state
        .cluster
        .get_by_name::<NetworkSpec>(like)
        .map_err(|e| e.to_string())?;
    let subnets = source
        .as_ref()
        .map(|n| crate::bubble::subnets_like(&n.spec))
        .unwrap_or_default();
    let mtu = source
        .as_ref()
        .filter(|n| n.spec.is_sdn())
        .and_then(|n| n.spec.mtu);
    crate::bubble::ensure(
        state,
        name,
        (RECOVERY_CHECK_LABEL, &label_value(check)),
        subnets,
        mtu,
    )
    .await
}

/// 복원: 백업을 시험 VM으로(네트워크 맵·시험 라벨, 풀·노드는 spec, 폴더는 복원 기본). 이 시험 라벨의 같은 이름 VM이나
/// 이미 낸 같은 복원 Task가 있으면 그것.
async fn restore(
    state: &Arc<AppState>,
    check: &RecoveryCheck,
    action: &CheckAction,
) -> Result<CheckResult, String> {
    let CheckAction::Restore {
        backup,
        vm_name,
        networks,
    } = action
    else {
        return Err("not a restore".into());
    };
    let cluster = &state.cluster;
    let id = label_value(check);
    let same = |t: &Task| match &t.spec.op {
        TaskOp::BackupRestore {
            backup: b,
            name: n,
            remap,
            ..
        } => {
            b == backup
                && n == vm_name
                && remap
                    .as_ref()
                    .is_some_and(|r| r.labels.get(RECOVERY_CHECK_LABEL) == Some(&id))
        }
        _ => false,
    };
    if let Some(t) = task_after(cluster, check, same)? {
        let vm = cluster
            .get::<TaskSpec>(t)
            .map_err(|e| e.to_string())?
            .map(|t| t.spec.target);
        return Ok(match vm {
            Some(vm) => CheckResult::Restored { task: t, vm },
            None => CheckResult::Task(t),
        });
    }
    if let Some(vm) = cluster
        .get_by_name::<VmSpec>(vm_name)
        .map_err(|e| e.to_string())?
        && vm.labels.get(RECOVERY_CHECK_LABEL) == Some(&id)
    {
        // 그 VM을 만든 복원 Task(기록이 지워졌으면 빈 id — 상태 기계는 없는 Task를 VM이 있으면 끝난 것으로 본다)
        let made = task_after(cluster, check, |t| {
            t.spec.target == vm.id && matches!(t.spec.op, TaskOp::BackupRestore { .. })
        })?;
        return Ok(CheckResult::Restored {
            task: made.unwrap_or(Uuid::nil()),
            vm: vm.id,
        });
    }
    let Some(b) = cluster
        .get::<BackupSpec>(*backup)
        .map_err(|e| e.to_string())?
    else {
        return Err("backup is gone".into());
    };
    let req = RestoreRequest {
        name: vm_name.clone(),
        pool: check.spec.pool.clone(),
        node: check.spec.node.clone(),
        folder: None,
        live: false,
        networks: networks
            .iter()
            .filter(|(k, v)| k != v)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        security_groups: BTreeMap::new(),
        cloud_init_networks: None,
        cloud_init_dns: None,
        gpu_pools: BTreeMap::new(),
        no_gpu: false,
        no_shares: true,
        // VM이 생기는 때부터 시험 라벨(라벨 없는 틈이 없다)
        labels: [(RECOVERY_CHECK_LABEL.to_string(), id)].into(),
        test: true,
    };
    match start_restore(state, None, &b, req).await {
        Ok(task) => Ok(CheckResult::Restored {
            task: task.id,
            vm: task.spec.target,
        }),
        Err(e) => Err(api_error(e)),
    }
}

/// 이 시험 라벨이 붙은 이름 `name`의 VM
fn labelled(cluster: &Cluster, check: &RecoveryCheck, name: &str) -> Result<Option<Vm>, String> {
    Ok(cluster
        .get_by_name::<VmSpec>(name)
        .map_err(|e| e.to_string())?
        .filter(|v| v.labels.get(RECOVERY_CHECK_LABEL) == Some(&label_value(check))))
}

/// 켜기: `vm-start` Task(이미 낸 것이 있으면 그것, 이미 돌면 `Done`)
async fn start(
    state: &Arc<AppState>,
    check: &RecoveryCheck,
    name: &str,
) -> Result<Option<Uuid>, String> {
    let cluster = &state.cluster;
    let vm = labelled(cluster, check, name)?.ok_or_else(|| format!("VM {name} is gone"))?;
    if vm.status.phase == VmPhase::Running {
        return Ok(None);
    }
    if let Some(t) = task_after(cluster, check, |t| {
        t.spec.target == vm.id && t.spec.op == TaskOp::VmStart
    })? {
        return Ok(Some(t));
    }
    power_task(state, &vm, "start", StopMode::Acpi)
        .await
        .map(Some)
}

/// 강제로 끄기(이미 꺼졌으면 `Done`, 도는 끄기 Task가 있으면 그것)
async fn stop(
    state: &Arc<AppState>,
    check: &RecoveryCheck,
    name: &str,
) -> Result<Option<Uuid>, String> {
    let cluster = &state.cluster;
    let Some(vm) = labelled(cluster, check, name)? else {
        return Ok(None);
    };
    if is_stopped(&vm) {
        return Ok(None);
    }
    let stopping = |t: &Task| {
        t.spec.target == vm.id
            && matches!(t.spec.op, TaskOp::VmStop | TaskOp::VmForceStop)
            && !t.status.state.is_finished()
    };
    if let Some(t) = task_since(cluster, None, stopping)? {
        return Ok(Some(t));
    }
    power_task(state, &vm, "stop", StopMode::Force)
        .await
        .map(Some)
}

/// 시험 VM을 지우고 디스크 지우기 Task를 낸다(시험 라벨이 이 시험이어야, 켜져 있으면 끄는 Task부터).
async fn delete_vm(
    state: &Arc<AppState>,
    check: &RecoveryCheck,
    id: Uuid,
) -> Result<Option<Uuid>, String> {
    let Some(vm) = state.cluster.get::<VmSpec>(id).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    if vm.labels.get(RECOVERY_CHECK_LABEL) != Some(&label_value(check)) {
        return Err(format!(
            "VM {} is not a test VM of recovery check {} (no label {RECOVERY_CHECK_LABEL}={}); not deleting it",
            vm.name, check.name, check.id
        ));
    }
    remove_vm_task(state, &vm).await
}

/// 백업 `status.boot_check`를 쓴다(늘 마지막 것 하나). 백업이 없으면 `Ok`.
async fn record_boot(
    cluster: &Cluster,
    backup: Uuid,
    boot: &recovery_check::BootCheck,
) -> Result<(), String> {
    for _ in 0..10 {
        let Some(b) = cluster
            .get::<BackupSpec>(backup)
            .map_err(|e| e.to_string())?
        else {
            return Ok(());
        };
        if b.status.boot_check.as_ref() == Some(boot) {
            return Ok(());
        }
        let mut status = b.status.clone();
        status.boot_check = Some(boot.clone());
        match cluster
            .update_status_checked::<BackupSpec>(b.id, b.revision, &status)
            .await
        {
            Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => return Ok(()),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("the backup kept changing; will retry".into())
}

/// 운영으로 넘기기: 꺼진 시험 VM의 NIC 네트워크를 맵대로 바꾸고 시험 라벨을 뗀다(VM 고치기와 같은 길 — 검사·주소 배정).
async fn promote(
    state: &Arc<AppState>,
    check: &RecoveryCheck,
    vm_id: Uuid,
    networks: &BTreeMap<String, String>,
) -> Result<(), String> {
    let id = label_value(check);
    crate::vms::write_spec(state, &vm_id.to_string(), None, false, |current| {
        if current.labels.get(RECOVERY_CHECK_LABEL) != Some(&id) {
            return Err(crate::error::ApiError::bad_request(format!(
                "VM {} is not a test VM of this recovery check",
                current.name
            )));
        }
        let mut spec = current.spec.clone();
        for nic in &mut spec.nics {
            if let Some(to) = networks.get(&nic.network) {
                nic.network.clone_from(to);
            }
        }
        let mut labels = current.labels.clone();
        labels.remove(RECOVERY_CHECK_LABEL);
        Ok((spec, labels))
    })
    .await
    .map(|_| ())
    .map_err(api_error)
}

// ---- 정리 ----

/// 끝났고 남은 것이 없는 시험을 [`KEEP_FINISHED`]개만 남긴다(오래된 것부터 지움).
async fn prune(cluster: &Cluster, checks: &[RecoveryCheck]) {
    let mut finished: Vec<&RecoveryCheck> = checks
        .iter()
        .filter(|c| c.status.state.is_finished())
        .collect();
    if finished.len() <= KEEP_FINISHED {
        return;
    }
    finished.sort_by_key(|c| std::cmp::Reverse(c.id));
    let mut kept = 0;
    let mut gone: BTreeSet<Uuid> = BTreeSet::new();
    for c in finished {
        let clean = leftovers(cluster, c).is_ok_and(|(v, n)| v.is_empty() && n.is_empty());
        if !clean {
            continue;
        }
        kept += 1;
        if kept > KEEP_FINISHED && gone.insert(c.id) {
            match cluster.delete::<RecoveryCheckSpec>(c.id, None).await {
                Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => {}
                Err(e) => {
                    tracing::info!(check = %c.name, error = %e, "cannot prune a finished recovery check")
                }
            }
        }
    }
}
