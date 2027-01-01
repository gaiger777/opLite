//! 예약 스냅샷(설계 §5). 리더만 `tick`마다 예약이 있는 VM을 보고, 보관 개수를 넘은 예약 스냅샷을
//! 하나 지우거나 주기가 지났으면 새 예약 스냅샷을 요청한다. 요청은 API 핸들러와 같은 함수로 하므로
//! 같은 검사를 받는다. 거절되면 그 이유(API 오류 code·메시지)를 `status.schedule_error`에 남긴다.
//! 만들기 Task의 결과와 예약 정리 삭제(`scheduled: true`) Task의 실패는 Task 실행기(노드가 끝내기
//! 전에 정리 작업이 끝냈으면 정리 작업)가 `task_failed`로 남긴다.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::backup_job::{JobSchedule, last_run};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::snapshot::{Snapshot, SnapshotPhase, SnapshotSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec};
use orbivisor_types::vm::{ScheduleError, ScheduleEvery, Vm, VmPhase, VmSpec, VmStatus};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::error::ApiError;
use crate::snapshots::{
    memory_as_booted, start_create, start_delete, vm_placement, vm_uses_block_snapshots,
};
use crate::state::AppState;

#[derive(Debug, Clone)]
pub struct SnapshotSchedulerConfig {
    /// 예약을 확인하는 간격
    pub tick: Duration,
    /// 주기의 한 시간. 매일은 24배, 매주는 168배다. 초 단위로 센다(스냅샷의 `created_at`이 초다).
    /// 테스트만 줄인다.
    pub hour: Duration,
}

impl Default for SnapshotSchedulerConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(60),
            hour: Duration::from_secs(3600),
        }
    }
}

/// 예약 스냅샷 반복 작업. 모든 노드에서 띄우고, 리더인 노드에서만 일한다.
pub struct SnapshotScheduler {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl SnapshotScheduler {
    pub fn spawn(state: Arc<AppState>, config: SnapshotSchedulerConfig) -> Self {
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
    config: SnapshotSchedulerConfig,
    mut shutdown: oneshot::Receiver<()>,
) {
    // VM별 마지막 예약 만들기·삭제 시도. 메모리에만 두므로 리더가 바뀌거나 opld가 다시 시작하면 잊고,
    // 그때는 한 번 일찍 다시 시도한다.
    let mut attempts: HashMap<Uuid, Attempts> = HashMap::new();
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
            _ = tick(&state, &config, &mut attempts) => {}
        }
    }
}

/// 예약 작업이 VM에 할 일
#[derive(Debug, Clone, PartialEq, Eq)]
enum Plan {
    /// 보관 개수를 넘은 가장 오래된 예약 스냅샷을 지운다.
    Delete(Uuid),
    /// 이 이름으로 예약 스냅샷을 만든다.
    Create { name: String, memory: bool },
}

/// 마지막 예약 만들기 시도와 그 시각(초)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attempt {
    /// 요청이 4xx로 거절되었다(바쁨, 노드 오프라인 등). 잠깐일 수 있으므로 한 시간 뒤에 다시 한다.
    Refused(u64),
    /// Task를 만들었다. 실패했으면 다음 주기에 다시 한다.
    Sent(u64),
}

/// VM 하나에 예약 작업이 한 마지막 시도
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Attempts {
    create: Option<Attempt>,
    /// 지우려 한(요청했거나 거절된) 예약 스냅샷과 그 시각
    delete: Option<(Uuid, u64)>,
}

/// 주기의 길이(초)
fn period_secs(every: ScheduleEvery, hour: Duration) -> u64 {
    let hours = match every {
        ScheduleEvery::Hourly => 1,
        ScheduleEvery::Daily => 24,
        ScheduleEvery::Weekly => 168,
    };
    hour.as_secs() * hours
}

/// `auto-YYYYMMDD-HHMM`(UTC). VM에 같은 이름이 있으면 `-2`, `-3`…을 붙인다.
fn auto_name(now: u64, snapshots: &[Snapshot]) -> String {
    let t = time::OffsetDateTime::from_unix_timestamp(now as i64)
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    let base = format!(
        "auto-{:04}{:02}{:02}-{:02}{:02}",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute()
    );
    let taken = |name: &str| snapshots.iter().any(|s| s.spec.name == name);
    if !taken(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|name| !taken(name))
        .unwrap()
}

/// 시각을 정한 예약(UTC)이 지금 만들 차례인지. 지나간 마지막 시각(`slot`)의 것을 아직 만들지 않았으면 만든다 — 그때
/// 리더가 없었어도 뒤에 한 번 만든다. 예약 스냅샷이 하나도 없으면 방금 둔 예약일 수 있으므로 그 시각에서 한 시간까지만 그렇게
/// 본다. 그 시각 뒤에 거절된 것은 한 시간 뒤에, 보낸 Task가 실패한 것은 다음 시각에 다시 한다.
fn time_due(
    time: &JobSchedule,
    now: u64,
    hour: Duration,
    last: Option<u64>,
    attempt: Option<Attempt>,
) -> bool {
    let slot = last_run(time, now);
    if last.is_some_and(|last| last >= slot) {
        return false;
    }
    match attempt {
        Some(Attempt::Sent(at)) if at >= slot => false,
        Some(Attempt::Refused(at)) if at >= slot => now >= at + hour.as_secs(),
        _ => last.is_some() || now < slot + hour.as_secs(),
    }
}

/// VM 하나에 지금 할 일. `snapshots`는 이 VM의 스냅샷이다. 예약이 없거나, 이 VM의 스냅샷·복제
/// Task가 끝나지 않았거나, 만드는 중인 스냅샷이 있으면 아무것도 하지 않는다. 보관 개수를 넘었으면
/// 한 번에 하나씩 지우고(만들지 않는다), 아니면 마지막 예약 스냅샷에서 주기가 지났을 때 만든다.
/// 마지막 만들기 시도가 그 뒤면, 거절된 것은 한 시간 뒤에, 보낸 Task가 실패한 것은 다음 주기에
/// 다시 한다. 지우려 한 스냅샷이 아직 있으면(지우기가 실패했다) 그 삭제는 한 시간 뒤에 다시 하고,
/// 그동안은 만들기를 본다(보관 정리가 막혀도 새 스냅샷은 만든다). `block_disks`면 VM의 디스크가 블록
/// 스냅샷을 쓰므로(메모리 상태를 담지 못한다) 예약이 메모리를 원해도 디스크만 찍는다.
fn plan(
    now: u64,
    hour: Duration,
    vm: &Vm,
    snapshots: &[Snapshot],
    tasks: &[Task],
    attempts: &Attempts,
    block_disks: bool,
) -> Option<Plan> {
    let schedule = vm.spec.snapshot_schedule.as_ref()?;
    let busy = tasks.iter().any(|t| {
        t.spec.target == vm.id
            && !t.status.state.is_finished()
            && matches!(
                t.spec.op,
                TaskOp::SnapshotCreate { .. }
                    | TaskOp::SnapshotRevert { .. }
                    | TaskOp::SnapshotDelete { .. }
                    | TaskOp::VmClone { .. }
            )
    });
    if busy
        || snapshots
            .iter()
            .any(|s| s.status.phase == SnapshotPhase::Pending)
    {
        return None;
    }
    let mut scheduled: Vec<&Snapshot> = snapshots
        .iter()
        .filter(|s| s.spec.scheduled && s.status.phase == SnapshotPhase::Ready)
        .collect();
    scheduled.sort_by_key(|s| s.status.created_at);
    if scheduled.len() > schedule.keep as usize {
        let oldest = scheduled[0].id;
        // 끝나지 않은 Task가 없는데 아직 있으면 지우기가 실패했거나 거절되었다.
        let failed = attempts
            .delete
            .is_some_and(|(id, at)| id == oldest && now < at + hour.as_secs());
        if !failed {
            return Some(Plan::Delete(oldest));
        }
    }
    let last = scheduled.last().and_then(|s| s.status.created_at);
    let due = match &schedule.time {
        Some(time) => time_due(time, now, hour, last, attempts.create),
        None => {
            let period = period_secs(schedule.every, hour);
            let retry = attempts.create.map(|a| match a {
                Attempt::Refused(at) => at + hour.as_secs(),
                Attempt::Sent(at) => at + period,
            });
            last.map(|last| last + period)
                .max(retry)
                .is_none_or(|due| now >= due)
        }
    };
    if !due {
        return None;
    }
    let running = vm.status.phase == VmPhase::Running;
    Some(Plan::Create {
        name: auto_name(now, snapshots),
        // 실행 중에 바꾼 하드웨어나 보류가 있으면 디스크만(되돌리기가 켤 때 모양으로 켠다).
        memory: schedule.memory
            && running
            && !vm.spec.disks.is_empty()
            && !block_disks
            // GPU VM·기밀 VM(계획 94-4·106)과 컨테이너, USB 장치나 공유 폴더가 있는 VM은 메모리를 담지 못한다(요청하면 거절된다).
            && crate::scheduler::cold_only(vm).is_none()
            && vm.spec.container.is_none()
            && vm.spec.usb.is_empty()
            && vm.status.usb.is_empty()
            && orbivisor_types::share::in_use(vm).next().is_none()
            && memory_as_booted(vm, tasks),
    })
}

/// 스냅샷을 지울 때(Unix 초). 패치가 끝난 스냅샷(계획 199)에 적는다.
pub(crate) const DELETE_AFTER_LABEL: &str = "orbivisor.io/delete-after";
/// 지우지 못한 스냅샷을 다시 지워 보기까지
const EXPIRED_RETRY_SECS: u64 = 3600;

/// 스냅샷 `id`를 `secs`초 뒤에 지우게 적는다.
pub(crate) async fn delete_later(cluster: &Cluster, id: Uuid, secs: u64) -> Result<(), String> {
    loop {
        let snapshot = cluster.get::<SnapshotSpec>(id).map_err(|e| e.to_string())?;
        let Some(s) = snapshot else { return Ok(()) };
        let mut labels = s.labels.clone();
        labels.insert(DELETE_AFTER_LABEL.into(), (now_secs() + secs).to_string());
        match cluster
            .update_spec(id, Some(s.revision), labels, &s.spec)
            .await
        {
            Ok(_) => return Ok(()),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {}
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// 지울 때가 지난 스냅샷 가운데 VM마다 하나(지우는 Task가 이미 있으면 건너뛴다)
fn expired<'a>(snapshots: &'a [Snapshot], tasks: &[Task], now: u64) -> Vec<&'a Snapshot> {
    let due = |s: &&Snapshot| {
        let at = s
            .labels
            .get(DELETE_AFTER_LABEL)
            .and_then(|v| v.parse().ok());
        at.is_some_and(|at: u64| at <= now) && s.status.phase == SnapshotPhase::Ready
    };
    let deleting = |vm: Uuid| {
        tasks.iter().any(|t| {
            t.spec.target == vm
                && !t.status.state.is_finished()
                && matches!(t.spec.op, TaskOp::SnapshotDelete { .. })
        })
    };
    let mut seen = std::collections::HashSet::new();
    (snapshots.iter().filter(due))
        .filter(|s| !deleting(s.spec.vm) && seen.insert(s.spec.vm))
        .collect()
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

async fn tick(
    state: &AppState,
    config: &SnapshotSchedulerConfig,
    attempts: &mut HashMap<Uuid, Attempts>,
) {
    let cluster = &state.cluster;
    if cluster.members().leader != Some(cluster.id()) {
        attempts.clear();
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
    let lists = (|| {
        Ok::<_, ClusterError>((
            cluster.list::<VmSpec>()?.1,
            cluster.list::<SnapshotSpec>()?.1,
            cluster.list::<TaskSpec>()?.1,
            crate::ransomware::held(cluster)?,
        ))
    })();
    let Ok((mut vms, snapshots, tasks, held)) = lists else {
        return;
    };
    // 랜섬웨어 사건이 열린 VM(계획 203)은 닫을 때까지 스냅샷을 지우지도 만들지도 않는다. 지우지 않으면서 만들면 끝없이 쌓인다.
    vms.retain(|vm| !held.contains_key(&vm.id));
    attempts.retain(|id, _| vms.iter().any(|vm| vm.id == *id));
    let now = now_secs();
    for s in expired(&snapshots, &tasks, now) {
        let Some(vm) = vms.iter().find(|vm| vm.id == s.spec.vm) else {
            continue;
        };
        let tried = attempts.entry(vm.id).or_default();
        let lately = |(id, at)| id == s.id && now < at + EXPIRED_RETRY_SECS;
        if tried.delete.is_some_and(lately)
            || vm.status.fleet_held()
            || check_node(state, vm).is_err()
        {
            continue;
        }
        tried.delete = Some((s.id, now));
        // 예약 스냅샷이 아니므로 실패를 VM의 예약 오류로 적지 않는다.
        match start_delete(state, vm, &s.id.to_string(), false).await {
            Ok(task) => {
                tracing::info!(vm = %vm.name, snapshot = %s.spec.name, task = %task.id, "deleting a snapshot whose time is up");
            }
            Err(e) => {
                tracing::debug!(vm = %vm.name, snapshot = %s.spec.name, error = %e.message, "cannot delete a snapshot yet");
            }
        }
    }
    // 계획 90: 다른 클러스터와 주고받는 중인 VM은 건너뛴다(다음 회차에 다시 본다).
    for vm in vms
        .iter()
        .filter(|vm| vm.spec.snapshot_schedule.is_some() && !vm.status.fleet_held())
    {
        let mine: Vec<Snapshot> = snapshots
            .iter()
            .filter(|s| s.spec.vm == vm.id)
            .cloned()
            .collect();
        let attempted = attempts.get(&vm.id).copied().unwrap_or_default();
        let Ok(block_disks) = vm_uses_block_snapshots(cluster, vm) else {
            continue;
        };
        let Some(plan) = plan(now, config.hour, vm, &mine, &tasks, &attempted, block_disks) else {
            continue;
        };
        let result = match check_node(state, vm) {
            Err(e) => Err(e),
            Ok(()) => match &plan {
                Plan::Delete(id) => start_delete(state, vm, &id.to_string(), true).await,
                Plan::Create { name, memory } => {
                    start_create(state, vm, name.clone(), String::new(), Some(*memory), true).await
                }
            },
        };
        // 요청했거나 거절된 것은 시도로 센다. 저장소 오류는 VM의 잘못이 아니므로 세지 않는다.
        let refused = result.as_ref().is_err_and(|e| e.status.is_client_error());
        if result.is_ok() || refused {
            let entry = attempts.entry(vm.id).or_default();
            match &plan {
                Plan::Delete(id) => entry.delete = Some((*id, now)),
                Plan::Create { .. } if refused => entry.create = Some(Attempt::Refused(now)),
                Plan::Create { .. } => entry.create = Some(Attempt::Sent(now)),
            }
        }
        match result {
            Ok(task) => {
                tracing::info!(vm = %vm.name, task = %task.id, ?plan, "scheduled snapshot task")
            }
            // 검사에 걸렸다. 다음 tick에 다시 본다.
            Err(e) if e.status.is_client_error() => {
                tracing::info!(vm = %vm.name, ?plan, error = %e.message, "scheduled snapshot refused");
                let error = ScheduleError {
                    code: e.code.into(),
                    message: e.message,
                };
                if let Err(w) = set_schedule_error(cluster, vm.id, Some(error)).await {
                    tracing::warn!(vm = %vm.name, error = %w, "cannot record schedule error");
                }
            }
            // 저장소 오류(리더를 잃는 등)는 VM의 잘못이 아니므로 남기지 않는다.
            Err(e) => {
                tracing::warn!(vm = %vm.name, ?plan, error = %e.message, "cannot request scheduled snapshot")
            }
        }
    }
}

/// Task를 실행할 노드가 오프라인이면 요청하지 않는다(Task가 그 노드가 돌아올 때까지 남는다).
fn check_node(state: &AppState, vm: &Vm) -> Result<(), ApiError> {
    let Some(node) = vm_placement(&state.cluster, Some(state.node), vm) else {
        return Ok(());
    };
    match state.cluster.get::<NodeSpec>(node)? {
        Some(n) if n.status.online => Ok(()),
        n => Err(ApiError::conflict(
            "node_offline",
            format!(
                "node {:?} holding VM {:?} is offline",
                n.map_or_else(|| node.to_string(), |n| n.name),
                vm.name
            ),
        )),
    }
}

/// 실패를 VM의 `schedule_error`에 남길 Task면 그 VM: 예약 스냅샷의 만들기와 예약 정리의 삭제.
/// 사용자가 지운 예약 스냅샷의 삭제는 남기지 않는다. `find`는 id로 스냅샷을 찾는다. 예약 정리의
/// 삭제는 스냅샷이 이미 지워졌어도 남기도록 Task의 대상(VM)으로 정한다.
pub(crate) fn recorded_vm(
    task: &TaskSpec,
    find: impl FnOnce(Uuid) -> Option<Snapshot>,
) -> Option<Uuid> {
    match task.op {
        TaskOp::SnapshotCreate { snapshot } => find(snapshot)
            .filter(|s| s.spec.scheduled)
            .map(|s| s.spec.vm),
        TaskOp::SnapshotDelete {
            scheduled: true, ..
        } => Some(task.target),
        _ => None,
    }
}

/// 실패한 Task의 예약 오류
pub(crate) fn task_failed(message: String) -> ScheduleError {
    ScheduleError {
        code: "task_failed".into(),
        message,
    }
}

/// VM의 `status.schedule_error`를 `error`로 바꾼다. 같으면 쓰지 않는다. reconciler·Task 실행기도
/// status를 쓰므로 revision을 확인하며 쓰고, 그 사이 누가 썼으면 다시 읽어 쓴다. VM이 없으면 그만둔다.
pub(crate) async fn set_schedule_error(
    cluster: &Cluster,
    vm: Uuid,
    error: Option<ScheduleError>,
) -> Result<(), ClusterError> {
    loop {
        let Some(current) = cluster.get::<VmSpec>(vm)? else {
            return Ok(());
        };
        if current.status.schedule_error == error {
            return Ok(());
        }
        let status = VmStatus {
            schedule_error: error.clone(),
            ..current.status.clone()
        };
        match cluster
            .update_status_checked::<VmSpec>(vm, current.revision, &status)
            .await
        {
            Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => return Ok(()),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_types::backup_job::Weekday;
    use orbivisor_types::resource::Resource;
    use orbivisor_types::snapshot::SnapshotStatus;
    use orbivisor_types::task::{TaskState, TaskStatus};
    use orbivisor_types::vm::{
        CpuSpec, DiskBus, DiskSpec, MachineType, PowerState, RunningHardware, SnapshotSchedule,
    };

    use super::*;

    const HOUR: Duration = Duration::from_secs(3600);
    /// 2026-10-27 05:07:00 UTC
    const NOW: u64 = 1_793_077_620;

    fn vm(every: ScheduleEvery, keep: u32, memory: bool) -> Vm {
        let mut vm: Vm = Resource::new(
            "web",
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
                memory_mib: 256,
                firmware: Default::default(),
                machine: MachineType::Virt,
                disks: vec![DiskSpec {
                    shared: false,
                    read_only: false,
                    serial: None,
                    wwn: None,
                    volume: "root".into(),
                    bus: DiskBus::VirtioBlk,
                    boot_order: None,
                }],
                nics: vec![],
                power: PowerState::Running,
                restart: Default::default(),
                node: None,
                snapshot_schedule: Some(SnapshotSchedule {
                    every,
                    keep,
                    memory,
                    time: None,
                }),
                ha: None,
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
        );
        vm.status.phase = VmPhase::Running;
        vm
    }

    fn snap(vm: &Vm, name: &str, scheduled: bool, created_at: Option<u64>) -> Snapshot {
        let mut s: Snapshot = Resource::new(
            "",
            SnapshotSpec {
                vm: vm.id,
                name: name.into(),
                parent: None,
                memory: false,
                description: String::new(),
                scheduled,
                vm_spec: vm.spec.clone(),
                hardware: None,
            },
        );
        s.status = SnapshotStatus {
            phase: if created_at.is_some() {
                SnapshotPhase::Ready
            } else {
                SnapshotPhase::Pending
            },
            created_at,
            vmstate_bytes: None,
            tpm_node: None,
            consistency: None,
        };
        s
    }

    /// 패치 전의 스냅샷(계획 199): 때가 지난 것만, VM마다 하나씩, 이미 지우는 중이면 두지 않는다.
    #[test]
    fn a_snapshot_is_deleted_when_its_time_is_up() {
        let vm = vm(ScheduleEvery::Daily, 1, false);
        let until = |name: &str, at: Option<&str>| {
            let mut s = snap(&vm, name, false, Some(NOW - 9));
            if let Some(at) = at {
                s.labels.insert(DELETE_AFTER_LABEL.into(), at.into());
            }
            s
        };
        let (past, later) = (NOW.to_string(), (NOW + 1).to_string());
        let all = [
            until("mine", None),
            until("broken", Some("soon")),
            until("later", Some(&later)),
            until("a", Some(&past)),
            until("b", Some(&past)),
        ];
        let names = |tasks: &[Task]| -> Vec<String> {
            let due = expired(&all, tasks, NOW);
            due.iter().map(|s| s.spec.name.clone()).collect()
        };
        assert_eq!(names(&[]), ["a"]);
        let op = TaskOp::SnapshotDelete {
            snapshot: all[3].id,
            scheduled: false,
        };
        assert!(names(&[task(op.clone(), vm.id, TaskState::Running)]).is_empty());
        assert_eq!(names(&[task(op, vm.id, TaskState::Failed)]), ["a"]);
    }

    fn task(op: TaskOp, target: Uuid, state: TaskState) -> Task {
        let mut t: Task = Resource::new(
            "",
            TaskSpec {
                op,
                target,
                node: Uuid::now_v7(),
            },
        );
        t.status = TaskStatus {
            state,
            error: None,
            progress: None,
            ..Default::default()
        };
        t
    }

    /// 만들기를 시도한 적이 없을 때의 판단
    fn plan(
        now: u64,
        hour: Duration,
        vm: &Vm,
        snapshots: &[Snapshot],
        tasks: &[Task],
    ) -> Option<Plan> {
        super::plan(now, hour, vm, snapshots, tasks, &Attempts::default(), false)
    }

    /// 만들기 시도 `attempt`가 있었을 때의 판단
    fn after(now: u64, vm: &Vm, snapshots: &[Snapshot], attempt: Attempt) -> Option<Plan> {
        let attempts = Attempts {
            create: Some(attempt),
            delete: None,
        };
        super::plan(now, HOUR, vm, snapshots, &[], &attempts, false)
    }

    fn create(name: &str, memory: bool) -> Option<Plan> {
        Some(Plan::Create {
            name: name.into(),
            memory,
        })
    }

    #[test]
    fn names_are_utc_minutes_with_a_number_when_taken() {
        let vm = vm(ScheduleEvery::Hourly, 3, false);
        assert_eq!(auto_name(NOW, &[]), "auto-20261027-0507");
        assert_eq!(auto_name(0, &[]), "auto-19700101-0000");
        let taken = [
            snap(&vm, "auto-20261027-0507", true, Some(1)),
            snap(&vm, "auto-20261027-0507-2", false, Some(2)),
        ];
        assert_eq!(auto_name(NOW, &taken), "auto-20261027-0507-3");
    }

    #[test]
    fn creates_first_and_after_each_period() {
        let hourly = vm(ScheduleEvery::Hourly, 3, false);
        // 예약 스냅샷이 없으면 바로 만든다. 사용자가 만든 스냅샷은 주기에 세지 않는다.
        let user = snap(&hourly, "mine", false, Some(NOW - 10));
        assert_eq!(
            plan(NOW, HOUR, &hourly, std::slice::from_ref(&user), &[]),
            create("auto-20261027-0507", false)
        );
        let last = snap(&hourly, "a", true, Some(NOW - 3599));
        assert_eq!(plan(NOW, HOUR, &hourly, &[last.clone(), user], &[]), None);
        assert_eq!(
            plan(NOW + 1, HOUR, &hourly, std::slice::from_ref(&last), &[]),
            create("auto-20261027-0507", false)
        );
        // 매일은 24시간, 매주는 168시간이다.
        let daily = vm(ScheduleEvery::Daily, 3, false);
        let last = snap(&daily, "a", true, Some(NOW - 24 * 3600 + 1));
        assert_eq!(
            plan(NOW, HOUR, &daily, std::slice::from_ref(&last), &[]),
            None
        );
        assert!(plan(NOW + 1, HOUR, &daily, &[last], &[]).is_some());
        let weekly = vm(ScheduleEvery::Weekly, 3, false);
        let last = snap(&weekly, "a", true, Some(NOW - 167 * 3600));
        assert_eq!(
            plan(NOW, HOUR, &weekly, std::slice::from_ref(&last), &[]),
            None
        );
        assert!(plan(NOW + 3600, HOUR, &weekly, &[last], &[]).is_some());
        // 테스트용 짧은 한 시간
        let last = snap(&hourly, "a", true, Some(NOW - 2));
        assert!(plan(NOW, Duration::from_secs(2), &hourly, &[last], &[]).is_some());
    }

    /// NOW는 2026-10-27(화) 05:07:00 UTC다.
    fn timed(every: ScheduleEvery, at: &str, days: &[Weekday]) -> Vm {
        let mut vm = vm(every, 3, false);
        let schedule = vm.spec.snapshot_schedule.as_mut().unwrap();
        schedule.time = Some(JobSchedule {
            at: at.into(),
            days: days.to_vec(),
        });
        vm
    }

    #[test]
    fn a_time_of_day_is_kept() {
        let daily = timed(ScheduleEvery::Daily, "05:00", &[]);
        let slot = NOW - 7 * 60;
        // 오늘 05:00의 것을 아직 만들지 않았다. 어제 것이 몇 시였는지는 상관없다.
        let late = snap(&daily, "a", true, Some(slot - 3600));
        let snaps = std::slice::from_ref(&late);
        assert_eq!(plan(slot - 1, HOUR, &daily, snaps, &[]), None);
        assert!(plan(slot, HOUR, &daily, snaps, &[]).is_some());
        // 그 시각에 돌지 못했으면(리더가 없었다) 뒤에라도 만든다.
        assert!(plan(slot + 9 * 3600, HOUR, &daily, snaps, &[]).is_some());
        // 만들었으면 내일 05:00까지 기다린다.
        let made = snap(&daily, "b", true, Some(slot + 40));
        let snaps = std::slice::from_ref(&made);
        assert_eq!(plan(slot + 24 * 3600 - 1, HOUR, &daily, snaps, &[]), None);
        assert!(plan(slot + 24 * 3600, HOUR, &daily, snaps, &[]).is_some());
    }

    /// 낮에 새로 둔 예약이 지나간 새벽 것을 바로 만들지 않는다.
    #[test]
    fn a_new_timed_schedule_waits_for_its_time() {
        let daily = timed(ScheduleEvery::Daily, "03:00", &[]);
        assert_eq!(plan(NOW, HOUR, &daily, &[], &[]), None);
        let tomorrow = NOW - 7 * 60 - 2 * 3600 + 24 * 3600;
        assert_eq!(plan(tomorrow - 1, HOUR, &daily, &[], &[]), None);
        assert!(plan(tomorrow, HOUR, &daily, &[], &[]).is_some());
    }

    #[test]
    fn a_weekly_schedule_runs_on_its_days() {
        let weekly = timed(
            ScheduleEvery::Weekly,
            "05:00",
            &[Weekday::Mon, Weekday::Thu],
        );
        let monday = NOW - 7 * 60 - 24 * 3600;
        let made = snap(&weekly, "a", true, Some(monday + 30));
        let snaps = std::slice::from_ref(&made);
        assert_eq!(plan(NOW, HOUR, &weekly, snaps, &[]), None);
        let thursday = monday + 3 * 24 * 3600;
        assert_eq!(plan(thursday - 1, HOUR, &weekly, snaps, &[]), None);
        assert!(plan(thursday, HOUR, &weekly, snaps, &[]).is_some());
    }

    #[test]
    fn a_timed_schedule_retries_refusals_hourly_and_failures_next_time() {
        let daily = timed(ScheduleEvery::Daily, "05:00", &[]);
        let slot = NOW - 7 * 60;
        // 거절(바쁨·노드 오프라인)은 한 시간마다 — 첫 스냅샷이어도 그날을 거르지 않는다.
        let refused = Attempt::Refused(slot);
        assert_eq!(after(slot + 3599, &daily, &[], refused), None);
        assert!(after(slot + 3600, &daily, &[], refused).is_some());
        let refused = Attempt::Refused(slot + 3600);
        assert!(after(slot + 2 * 3600, &daily, &[], refused).is_some());
        // 보낸 Task가 실패했으면 다음 시각에
        let sent = Attempt::Sent(slot);
        assert_eq!(after(slot + 23 * 3600, &daily, &[], sent), None);
        assert!(after(slot + 24 * 3600, &daily, &[], sent).is_some());
    }

    #[test]
    fn a_failed_attempt_waits_a_period() {
        let v = vm(ScheduleEvery::Hourly, 3, false);
        // 예약 스냅샷이 없어도 방금 Task를 보냈으면(실패해 스냅샷이 없다) 다음 tick에 다시 하지 않고
        // 한 주기를 기다린다.
        let attempt = Attempt::Sent(NOW);
        assert_eq!(after(NOW + 60, &v, &[], attempt), None);
        assert_eq!(after(NOW + 3599, &v, &[], attempt), None);
        assert!(after(NOW + 3600, &v, &[], attempt).is_some());
        // 마지막 예약 스냅샷 뒤에 실패한 시도가 있으면 그 시도에서 센다.
        let last = snap(&v, "a", true, Some(NOW - 3600));
        let snaps = std::slice::from_ref(&last);
        assert_eq!(after(NOW + 10, &v, snaps, attempt), None);
        assert!(after(NOW + 3600, &v, snaps, attempt).is_some());
        // 마지막 스냅샷보다 앞선 시도는 상관없다.
        for old in [Attempt::Sent(NOW - 7200), Attempt::Refused(NOW - 7200)] {
            assert_eq!(
                after(NOW + 10, &v, snaps, old),
                create("auto-20261027-0507", false)
            );
        }
        // 매주면 실패한 Task 뒤 일주일을 기다린다.
        let weekly = vm(ScheduleEvery::Weekly, 3, false);
        assert_eq!(after(NOW + 3600, &weekly, &[], attempt), None);
        assert!(after(NOW + 168 * 3600, &weekly, &[], attempt).is_some());
        // 넘친 것을 지우는 일은 시도와 상관없다.
        let keep1 = vm(ScheduleEvery::Hourly, 1, false);
        let (a, b) = (
            snap(&keep1, "a", true, Some(NOW - 10)),
            snap(&keep1, "b", true, Some(NOW - 5)),
        );
        assert_eq!(
            after(NOW, &keep1, &[a.clone(), b], attempt),
            Some(Plan::Delete(a.id))
        );
    }

    #[test]
    fn a_failed_delete_waits_an_hour_and_lets_creation_go_on() {
        let v = vm(ScheduleEvery::Hourly, 1, false);
        let (a, b) = (
            snap(&v, "a", true, Some(NOW - 2 * 3600)),
            snap(&v, "b", true, Some(NOW - 1800)),
        );
        let snaps = [a.clone(), b.clone()];
        // 방금 지우려 한 a가 (끝나지 않은 Task 없이) 아직 있다. 다시 지우지 않고, 만들 때가 아니면
        // 아무것도 하지 않는다.
        let failed = Attempts {
            create: None,
            delete: Some((a.id, NOW - 60)),
        };
        assert_eq!(
            super::plan(NOW, HOUR, &v, &snaps, &[], &failed, false),
            None
        );
        // 만들 때가 되면 만든다.
        assert_eq!(
            super::plan(NOW + 1800, HOUR, &v, &snaps, &[], &failed, false),
            create("auto-20261027-0537", false)
        );
        // 지우기 Task가 아직 끝나지 않았으면 실패가 아니라 기다린다.
        let t = task(
            TaskOp::SnapshotDelete {
                snapshot: a.id,
                scheduled: false,
            },
            v.id,
            TaskState::Running,
        );
        assert_eq!(
            super::plan(NOW, HOUR, &v, &snaps, &[t], &failed, false),
            None
        );
        // 한 시간 뒤에 다시 지운다.
        assert_eq!(
            super::plan(NOW - 60 + 3600, HOUR, &v, &snaps, &[], &failed, false),
            Some(Plan::Delete(a.id))
        );
        // 다른 스냅샷을 지우려 했던 것은 상관없다.
        let other = Attempts {
            create: None,
            delete: Some((b.id, NOW - 60)),
        };
        assert_eq!(
            super::plan(NOW, HOUR, &v, &snaps, &[], &other, false),
            Some(Plan::Delete(a.id))
        );
    }

    #[test]
    fn a_refused_attempt_waits_an_hour() {
        // 거절(바쁨, 노드 오프라인 등)은 잠깐일 수 있으므로 주기가 길어도 한 시간 뒤에 다시 한다.
        let weekly = vm(ScheduleEvery::Weekly, 3, false);
        let attempt = Attempt::Refused(NOW);
        assert_eq!(after(NOW + 60, &weekly, &[], attempt), None);
        assert_eq!(after(NOW + 3599, &weekly, &[], attempt), None);
        assert!(after(NOW + 3600, &weekly, &[], attempt).is_some());
        // 마지막 예약 스냅샷에서 주기가 지나지 않았으면 거절과 상관없이 기다린다.
        let last = snap(&weekly, "a", true, Some(NOW - 3600));
        let snaps = std::slice::from_ref(&last);
        assert_eq!(after(NOW + 7200, &weekly, snaps, attempt), None);
    }

    /// USB 장치가 있거나 뗀 것이 아직 게스트에 있으면 메모리를 담지 못한다: 거절되지 않게 디스크만 담는다.
    #[test]
    fn a_vm_with_usb_devices_is_saved_without_memory() {
        use orbivisor_types::usb::{UsbState, VmUsb, VmUsbStatus};
        let v = vm(ScheduleEvery::Hourly, 3, true);
        let planned = |v: &Vm| plan(NOW, HOUR, v, &[], &[]);
        assert_eq!(planned(&v), create("auto-20261027-0507", true));
        let mut using = v.clone();
        using.spec.usb = vec![VmUsb {
            node: Uuid::now_v7(),
            vendor_id: "0529".into(),
            product_id: "0001".into(),
            serial: Some("A".into()),
            port: None,
        }];
        assert_eq!(planned(&using), create("auto-20261027-0507", false));
        let mut leaving = v;
        leaving.status.usb = vec![VmUsbStatus {
            state: UsbState::Waiting,
            reason: None,
        }];
        assert_eq!(planned(&leaving), create("auto-20261027-0507", false));
    }

    #[test]
    fn a_vm_with_shared_folders_is_saved_without_memory() {
        use orbivisor_types::share::VmShare;
        let mut v = vm(ScheduleEvery::Hourly, 3, true);
        v.spec.shares = vec![VmShare {
            share: "data".into(),
            tag: "data".into(),
            read_only: false,
            owner: None,
        }];
        assert_eq!(
            plan(NOW, HOUR, &v, &[], &[]),
            create("auto-20261027-0507", false)
        );
    }

    #[test]
    fn memory_only_when_asked_running_and_with_disks() {
        let mut v = vm(ScheduleEvery::Hourly, 3, true);
        assert_eq!(
            plan(NOW, HOUR, &v, &[], &[]),
            create("auto-20261027-0507", true)
        );
        v.status.phase = VmPhase::Stopped;
        assert_eq!(
            plan(NOW, HOUR, &v, &[], &[]),
            create("auto-20261027-0507", false)
        );
        v.status.phase = VmPhase::Running;
        v.spec.disks.clear();
        assert_eq!(
            plan(NOW, HOUR, &v, &[], &[]),
            create("auto-20261027-0507", false)
        );
        let off = vm(ScheduleEvery::Hourly, 3, false);
        assert_eq!(
            plan(NOW, HOUR, &off, &[], &[]),
            create("auto-20261027-0507", false)
        );
        // 블록 스냅샷을 쓰는 디스크는 메모리를 담지 못한다(요청하면 거절된다).
        let v = vm(ScheduleEvery::Hourly, 3, true);
        assert_eq!(
            super::plan(NOW, HOUR, &v, &[], &[], &Attempts::default(), true),
            create("auto-20261027-0507", false)
        );
        // 기밀 VM·GPU VM(계획 106·94-4)은 메모리 상태를 담지 못한다(요청하면 거절된다) — 디스크만.
        let mut v = vm(ScheduleEvery::Hourly, 3, true);
        v.spec.confidential = Some(orbivisor_types::cvm::CvmTech::SevSnp);
        assert_eq!(
            plan(NOW, HOUR, &v, &[], &[]),
            create("auto-20261027-0507", false)
        );
        let mut v = vm(ScheduleEvery::Hourly, 3, true);
        v.spec.gpus = vec![orbivisor_types::gpu::GpuRequest::new("a100")];
        assert_eq!(
            plan(NOW, HOUR, &v, &[], &[]),
            create("auto-20261027-0507", false)
        );
        // 자기 커널을 쓰는 컨테이너(계획 176)도 루트가 raw라 담지 못한다.
        let mut v = vm(ScheduleEvery::Hourly, 3, true);
        v.spec.container = Some(orbivisor_types::container::ContainerSpec {
            isolation: orbivisor_types::container::ContainerIsolation::Vm,
            ..Default::default()
        });
        assert_eq!(
            plan(NOW, HOUR, &v, &[], &[]),
            create("auto-20261027-0507", false)
        );
    }

    /// 실행 중에 바꾼 하드웨어나 보류가 있거나 핫플러그 Task가 끝나지 않았으면 디스크만 찍는다.
    #[test]
    fn memory_only_with_the_hardware_as_booted() {
        let mut v = vm(ScheduleEvery::Hourly, 3, true);
        let (mut hw, _) =
            RunningHardware::at_start(v.id, &v.name, &v.spec, Default::default(), true);
        v.status.hardware = Some(hw.clone());
        let memory = create("auto-20261027-0507", true);
        let disks = create("auto-20261027-0507", false);
        assert_eq!(plan(NOW, HOUR, &v, &[], &[]), memory);
        let hot = task(TaskOp::VmHotplug, v.id, TaskState::Running);
        assert_eq!(plan(NOW, HOUR, &v, &[], std::slice::from_ref(&hot)), disks);
        let done = task(TaskOp::VmHotplug, v.id, TaskState::Succeeded);
        assert_eq!(plan(NOW, HOUR, &v, &[], &[done]), memory);
        hw.layout.as_mut().unwrap().vcpus = 2;
        v.status.hardware = Some(hw);
        assert_eq!(plan(NOW, HOUR, &v, &[], &[]), disks);
    }

    #[test]
    fn deletes_the_oldest_scheduled_one_at_a_time_before_creating() {
        let v = vm(ScheduleEvery::Hourly, 2, false);
        let (a, b, c) = (
            snap(&v, "a", true, Some(NOW - 3 * 3600)),
            snap(&v, "b", true, Some(NOW - 2 * 3600)),
            snap(&v, "c", true, Some(NOW - 3 * 3600 - 1)),
        );
        // 사용자가 만든 오래된 스냅샷은 세지도 지우지도 않는다.
        let user = snap(&v, "mine", false, Some(1));
        let all = [a.clone(), user.clone(), b.clone(), c.clone()];
        // 주기가 지났어도 넘친 것을 먼저 지운다.
        assert_eq!(plan(NOW, HOUR, &v, &all, &[]), Some(Plan::Delete(c.id)));
        assert_eq!(
            plan(NOW, HOUR, &v, &[a.clone(), user.clone(), b.clone()], &[]),
            create("auto-20261027-0507", false)
        );
        // keep개 이하면 지우지 않는다.
        assert_eq!(
            plan(NOW - 2 * 3600 + 10, HOUR, &v, &[a, user, b], &[]),
            None
        );
    }

    #[test]
    fn skips_without_schedule_or_with_unfinished_work() {
        let mut none = vm(ScheduleEvery::Hourly, 2, false);
        none.spec.snapshot_schedule = None;
        assert_eq!(plan(NOW, HOUR, &none, &[], &[]), None);

        let v = vm(ScheduleEvery::Hourly, 2, false);
        let pending = snap(&v, "p", false, None);
        assert_eq!(plan(NOW, HOUR, &v, &[pending], &[]), None);
        let some = Uuid::now_v7();
        for op in [
            TaskOp::SnapshotCreate { snapshot: some },
            TaskOp::SnapshotRevert { snapshot: some },
            TaskOp::SnapshotDelete {
                snapshot: some,
                scheduled: false,
            },
            TaskOp::VmClone {
                name: "copy".into(),
                snapshot: None,
                pool: None,
                linked: None,
                overrides: None,
                auto_snapshot: false,
                more: Vec::new(),
            },
        ] {
            for state in [TaskState::Pending, TaskState::Running] {
                let t = task(op.clone(), v.id, state);
                assert_eq!(plan(NOW, HOUR, &v, &[], &[t]), None, "{op:?}");
            }
            // 끝난 Task나 다른 VM의 Task는 상관없다.
            let done = task(op.clone(), v.id, TaskState::Failed);
            let other = task(op, Uuid::now_v7(), TaskState::Running);
            assert!(plan(NOW, HOUR, &v, &[], &[done, other]).is_some());
        }
        // 전원 Task는 만들기 요청의 검사(vm_busy)가 거절한다.
        let start = task(TaskOp::VmStart, v.id, TaskState::Running);
        assert!(plan(NOW, HOUR, &v, &[], &[start]).is_some());
    }

    #[test]
    fn records_scheduled_creation_and_scheduled_deletion() {
        let v = vm(ScheduleEvery::Hourly, 3, false);
        let (auto, manual) = (snap(&v, "a", true, None), snap(&v, "m", false, None));
        let find = |s: &Snapshot| {
            let s = s.clone();
            move |_| Some(s)
        };
        let create = |s: &Snapshot| {
            task(
                TaskOp::SnapshotCreate { snapshot: s.id },
                v.id,
                TaskState::Failed,
            )
        };
        assert_eq!(recorded_vm(&create(&auto).spec, find(&auto)), Some(v.id));
        assert_eq!(recorded_vm(&create(&manual).spec, find(&manual)), None);
        let delete = |scheduled| {
            let op = TaskOp::SnapshotDelete {
                snapshot: auto.id,
                scheduled,
            };
            task(op, v.id, TaskState::Failed)
        };
        // 예약 정리의 삭제는 스냅샷이 이미 지워졌어도 대상 VM으로 남긴다.
        assert_eq!(recorded_vm(&delete(true).spec, |_| None), Some(v.id));
        // 사용자가 지운 예약 스냅샷의 삭제는 남기지 않는다.
        assert_eq!(recorded_vm(&delete(false).spec, find(&auto)), None);
    }
}
