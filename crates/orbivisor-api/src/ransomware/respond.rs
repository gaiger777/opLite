//! 리더의 반복 작업(계획 203 §4): 열린 사건마다 순수 함수 [`respond`]가 정한 대응을 하나씩 하고 결과를 사건에 적는다. 막기는 사건에
//! 적기만 하고, VM을 돌리는 노드가 맞춘다.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::backup::{Backup, BackupPhase, BackupSpec};
use orbivisor_types::backup_lock::incident_reason;
use orbivisor_types::node::RANSOMWARE_GUARD;
use orbivisor_types::ransomware::{
    ContainState, Containment, IncidentEventKind, RansomwareIncident, RansomwareIncidentSpec,
    RansomwarePolicySpec, Response, Taken, TakenResult, contained_recently, expired, respond,
};
use orbivisor_types::snapshot::{SnapshotPhase, SnapshotSpec};
use orbivisor_types::storage::{StoragePoolSpec, VolumeSpec};
use orbivisor_types::task::{TaskSpec, TaskState};
use orbivisor_types::vm::{Vm, VmSpec};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::audit::system_entry;
use crate::backup_suspicion::{auto_lock, is_clean};
use crate::backups::now;
use crate::cluster::missing_feature;
use crate::error::ApiError;
use crate::snapshots::start_create;
use crate::state::AppState;

/// 한 틱에 사건 하나로 하는 대응 수의 한도(막기, 잠그기, 스냅샷)
const STEPS_PER_TICK: usize = 4;
/// VM의 데이터를 모두 다시 써도 풀에 남아야 하는 몫(퍼센트)
const POOL_SPARE: u64 = 10;
/// VM이 다른 일(이전, 백업)로 바쁘면 이만큼 다시 해 본다(초).
const BUSY_WAIT_SECS: u64 = 900;

#[derive(Debug, Clone)]
pub struct RansomwareResponderConfig {
    pub tick: Duration,
}

impl Default for RansomwareResponderConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(3),
        }
    }
}

/// 모든 노드에서 띄우고 리더인 노드에서만 일한다.
pub struct RansomwareResponder {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl RansomwareResponder {
    pub fn spawn(state: Arc<AppState>, config: RansomwareResponderConfig) -> Self {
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
    config: RansomwareResponderConfig,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut interval = tokio::time::interval(config.tick);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // 사건마다 만들기를 청한 스냅샷의 Task. 리더가 바뀌어 잃으면 이름으로 스냅샷을 찾고, 없으면 한 번 더 청한다.
    let mut asked = HashMap::new();
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
        }
        // 선거 중에는 기록이 오래 걸릴 수 있으므로 종료 요청과 겨룬다.
        tokio::select! {
            _ = &mut shutdown => return,
            done = Box::pin(tick(&state, &mut asked)) => {
                if let Err(e) = done {
                    tracing::warn!(error = %e.message, "cannot respond to the ransomware incidents");
                }
            }
        }
    }
}

async fn tick(state: &Arc<AppState>, asked: &mut HashMap<Uuid, Uuid>) -> Result<(), ApiError> {
    let cluster = &state.cluster;
    if cluster.members().leader != Some(cluster.id()) {
        asked.clear();
        return Ok(());
    }
    // 새 리더는 이전 커밋을 아직 적용하지 않았을 수 있으므로 장벽 뒤에 목록을 읽는다.
    if cluster.read_barrier().await.is_err() || crate::restore_hold::active(cluster) {
        return Ok(());
    }
    if !missing_feature(cluster, RANSOMWARE_GUARD)?.is_empty() {
        return Ok(());
    }
    let (_, incidents) = cluster.list::<RansomwareIncidentSpec>()?;
    asked.retain(|id, _| incidents.iter().any(|i| i.id == *id && i.status.is_open()));
    for incident in incidents.iter().filter(|i| i.status.is_open()) {
        if let Err(e) = Box::pin(advance(state, incident.clone(), asked)).await {
            tracing::warn!(incident = %incident.name, error = %e.message, "cannot respond to a ransomware incident");
        }
    }
    for id in expired(&incidents, now()) {
        match cluster.delete::<RansomwareIncidentSpec>(id, None).await {
            Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// 사건 하나의 대응을 할 것이 없을 때까지 한다.
async fn advance(
    state: &Arc<AppState>,
    mut incident: RansomwareIncident,
    asked: &mut HashMap<Uuid, Uuid>,
) -> Result<(), ApiError> {
    let cluster = &state.cluster;
    for _ in 0..STEPS_PER_TICK {
        let now = now();
        let policy = cluster.get::<RansomwarePolicySpec>(incident.spec.policy)?;
        // 앞 사건에서 막은 것도 세도록 다시 읽는다.
        let (_, all) = cluster.list::<RansomwareIncidentSpec>()?;
        let contained = match incident.status.containment {
            Some(_) => 0,
            None => {
                let neighbors = same_folder(cluster, incident.spec.vm)?;
                contained_recently(&all, incident.spec.policy, &neighbors, now)
            }
        };
        let next = respond(
            &incident.status,
            policy.as_ref().map(|p| &p.spec),
            contained,
        );
        let Some(next) = next else {
            return Ok(());
        };
        let mut status = incident.status.clone();
        let (kind, detail) = match next {
            Response::Contain {
                isolate,
                limit_writes,
            } => {
                status.containment = Some(contain(ContainState::On, isolate, limit_writes, now));
                let detail = actions(isolate, limit_writes).to_string();
                (IncidentEventKind::Contained, detail)
            }
            Response::Hold {
                isolate,
                limit_writes,
            } => {
                status.containment = Some(contain(ContainState::Held, isolate, limit_writes, now));
                let detail = format!(
                    "{contained} VMs in this folder were already contained in the last hour; waiting for confirmation"
                );
                (IncidentEventKind::Held, detail)
            }
            Response::Lock => {
                let taken = lock(cluster, &incident).await?;
                let detail = taken.detail.clone();
                status.lock = Some(taken);
                (IncidentEventKind::Locked, detail)
            }
            Response::Snapshot => {
                let Some(taken) = Box::pin(snapshot(state, &incident, &all, asked)).await? else {
                    return Ok(());
                };
                let detail = taken.detail.clone();
                status.snapshot = Some(taken);
                (IncidentEventKind::Snapshot, detail)
            }
        };
        status.note(now, kind, None, detail.clone());
        let saved = cluster
            .update_status_checked::<RansomwareIncidentSpec>(
                incident.id,
                incident.revision,
                &status,
            )
            .await;
        match saved {
            Ok(revision) => {
                tracing::warn!(vm = %incident.spec.vm_name, ?kind, detail, "responded to suspected ransomware");
                if kind == IncidentEventKind::Contained {
                    let target = AuditTarget {
                        kind: "ransomware-incidents".into(),
                        key: incident.name.clone(),
                    };
                    let what = format!("VM {}: {detail}", incident.spec.vm_name);
                    let entry = system_entry("ransomware.contain", target, what);
                    state.audit.record(entry);
                }
                incident.status = status;
                incident.revision = revision;
            }
            // 그새 사람이나 노드가 고쳤다. 다음 틱에 새 상태로 다시 정한다.
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => return Ok(()),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

pub(super) fn contain(
    state: ContainState,
    isolate: bool,
    limit_writes: bool,
    at: u64,
) -> Containment {
    Containment {
        state,
        at,
        isolate,
        limit_writes,
        by: None,
        applied_at: None,
        error: None,
    }
}

/// 막기가 하는 일(영어 한 줄)
pub(super) fn actions(isolate: bool, limit_writes: bool) -> &'static str {
    match (isolate, limit_writes) {
        (true, true) => "network links down, disk writes limited",
        (true, false) => "network links down",
        (false, _) => "disk writes limited",
    }
}

/// VM `vm`과 같은 폴더의 VM들(자신도)
fn same_folder(cluster: &Cluster, vm: Uuid) -> Result<BTreeSet<Uuid>, ClusterError> {
    let (_, vms) = cluster.list::<VmSpec>()?;
    let folder = vms.iter().find(|v| v.id == vm).map(|v| v.spec.folder);
    let same = vms.iter().filter(|v| Some(v.spec.folder) == folder);
    Ok(same.map(|v| v.id).collect())
}

fn taken(result: TakenResult, detail: impl Into<String>) -> Taken {
    Taken {
        at: now(),
        result,
        detail: detail.into(),
    }
}

/// 의심이 시작되기 앞의 가장 새 깨끗한 백업. 둔 곳(풀이나 저장소)마다 하나다.
fn last_clean(backups: &[Backup], vm: Uuid, before: u64) -> Vec<&Backup> {
    let mut newest: BTreeMap<(Option<&str>, &str), &Backup> = BTreeMap::new();
    for b in backups.iter().filter(|b| {
        b.spec.vm == vm
            && b.status.phase == BackupPhase::Ready
            && b.status.created_at.is_some_and(|at| at <= before)
            && is_clean(b)
    }) {
        let place = (b.spec.store.as_deref(), b.spec.pool.as_str());
        let best = newest.entry(place).or_insert(b);
        if (best.status.created_at, best.id) < (b.status.created_at, b.id) {
            *best = b;
        }
    }
    newest.into_values().collect()
}

async fn lock(cluster: &Cluster, incident: &RansomwareIncident) -> Result<Taken, ApiError> {
    let before = incident.distrust_after().unwrap_or(incident.spec.since);
    let (_, backups) = cluster.list::<BackupSpec>()?;
    let clean = last_clean(&backups, incident.spec.vm, before);
    if clean.is_empty() {
        let detail = "there is no clean backup from before the suspicious activity";
        return Ok(taken(TakenResult::Skipped, detail));
    }
    let (mut locked, mut failed) = (Vec::new(), Vec::new());
    for backup in clean {
        match auto_lock(cluster, backup.id, incident_reason(&incident.name)).await {
            Ok((name, _)) => locked.push(name),
            Err(e) => failed.push(format!("{}: {e}", backup.name)),
        }
    }
    Ok(match failed.is_empty() {
        true => taken(TakenResult::Done, locked.join(", ")),
        false => taken(TakenResult::Failed, failed.join("; ")),
    })
}

/// 사건의 보호 스냅샷 이름. 리더가 바뀌어도 이 이름으로 다시 찾는다.
pub(super) fn snapshot_name(incident: &RansomwareIncident) -> String {
    format!("ransomware-{}", incident.spec.opened_at)
}

/// 보호 스냅샷을 만들고 끝을 기다린다. 아직이면 None이다.
async fn snapshot(
    state: &Arc<AppState>,
    incident: &RansomwareIncident,
    all: &[RansomwareIncident],
    asked: &mut HashMap<Uuid, Uuid>,
) -> Result<Option<Taken>, ApiError> {
    let cluster = &state.cluster;
    let Some(vm) = cluster.get::<VmSpec>(incident.spec.vm)? else {
        return Ok(Some(taken(TakenResult::Skipped, "the VM was deleted")));
    };
    let name = snapshot_name(incident);
    let (_, snapshots) = cluster.list::<SnapshotSpec>()?;
    let mine = |s: &&orbivisor_types::snapshot::Snapshot| s.spec.vm == vm.id && s.spec.name == name;
    if let Some(made) = snapshots.iter().find(mine) {
        return Ok(match made.status.phase {
            SnapshotPhase::Ready => Some(taken(TakenResult::Done, name)),
            _ => None,
        });
    }
    if let Some(task) = asked.get(&incident.id) {
        // 스냅샷이 없는데 Task가 끝났거나 없으면 만들지 못한 것이다.
        let why = match cluster.get::<TaskSpec>(*task)? {
            Some(t) if !t.status.state.is_finished() => return Ok(None),
            Some(t) if t.status.state == TaskState::Succeeded => "the snapshot was deleted".into(),
            Some(t) => (t.status.error).unwrap_or_else(|| "the snapshot task failed".into()),
            None => "the snapshot task is gone".into(),
        };
        return Ok(Some(taken(TakenResult::Failed, why)));
    }
    let protected: Vec<Uuid> = (all.iter())
        .filter(|i| i.id != incident.id && i.status.is_open())
        .filter(|i| {
            let done = |t: &Taken| t.result == TakenResult::Done;
            i.status.snapshot.as_ref().is_some_and(done) || asked.contains_key(&i.id)
        })
        .map(|i| i.spec.vm)
        .collect();
    if no_room(cluster, &vm, &protected)? {
        let why = "the storage pool has too little free space to keep a snapshot while the data is rewritten";
        return Ok(Some(taken(TakenResult::Skipped, why)));
    }
    let note = format!("before responding to ransomware incident {}", incident.name);
    match start_create(state, &vm, name, note, Some(false), false).await {
        Ok(task) => {
            asked.insert(incident.id, task.id);
            Ok(None)
        }
        Err(e) if e.code == "vm_busy" && now() < incident.spec.opened_at + BUSY_WAIT_SECS => {
            Ok(None)
        }
        Err(e) if e.status.is_client_error() || e.code == "insufficient_storage" => {
            Ok(Some(taken(TakenResult::Skipped, e.message)))
        }
        Err(e) => Err(e),
    }
}

/// 스냅샷을 찍은 뒤 암호화가 VM의 데이터를 모두 다시 쓰면 풀이 차는가. 이미 찍어 둔 다른 사건의 VM들(`protected`)도 함께 다시 쓴다고
/// 본다. 풀이 차면 다른 VM도 멈추므로 그럴 수 있으면 찍지 않는다. 크기를 모르는 풀은 보지 않는다.
fn no_room(cluster: &Cluster, vm: &Vm, protected: &[Uuid]) -> Result<bool, ClusterError> {
    let mut rewritten: BTreeMap<String, u64> = BTreeMap::new();
    let mut add = |vm: &Vm, new: bool| -> Result<(), ClusterError> {
        for disk in &vm.spec.disks {
            if let Some(v) = cluster.get_by_name::<VolumeSpec>(&disk.volume)?
                && (new || rewritten.contains_key(&v.spec.pool))
            {
                let used = v.status.allocated_bytes.unwrap_or(v.spec.size_bytes);
                *rewritten.entry(v.spec.pool).or_default() += used;
            }
        }
        Ok(())
    };
    add(vm, true)?;
    for id in protected {
        if let Some(other) = cluster.get::<VmSpec>(*id)? {
            add(&other, false)?;
        }
    }
    for (pool, needs) in rewritten {
        let status = cluster
            .get_by_name::<StoragePoolSpec>(&pool)?
            .map(|p| p.status);
        let Some((total, free)) = status.and_then(|s| Some((s.total_bytes?, s.available_bytes?)))
        else {
            continue;
        };
        if free.saturating_sub(needs) < total / 100 * POOL_SPARE {
            // 사건은 VM을 볼 수 있는 사람이 모두 보므로 풀의 이름과 크기는 로그에만 남긴다.
            tracing::warn!(vm = %vm.name, pool, free, needs, "no room for a protective snapshot");
            return Ok(true);
        }
    }
    Ok(false)
}
