//! 복제 시점으로 장애 조치할 때의 기록(계획 196 3부): 회차와 겹치지 않게 머리를 잡고, 만든 VM에 머리와 옛 시점을 넘긴다. 디스크를
//! 되돌리고 VM을 만드는 일은 Task([`crate::tasks`]의 `replica_recover`)가 한다.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::backup::Backup;
use orbivisor_types::dr::PointKind;
use orbivisor_types::dr::replica::{
    ReplicaPhase, VmReplica, VmReplicaSpec, VmReplicaStatus, kept_points, recovery_copies,
};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::resource::Resource;
use orbivisor_types::snapshot::{Snapshot, SnapshotPhase, SnapshotSpec};
use orbivisor_types::storage::{StoragePoolSpec, VolumeSpec, is_shared};
use orbivisor_types::task::{TaskOp, TaskSpec};
use orbivisor_types::vm::{Vm, VmSpec};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::AppState;

/// 장애 조치가 VM에 남긴 시점의 스냅샷 설명. 사용자가 만든 스냅샷과 가린다.
const KEPT_POINT: &str = "recovery point replicated from the source cluster";

/// 이 프로세스에서 머리를 쓰는 것(회차, 장애 조치)들의 잠금. 복제마다 하나다.
static HEADS: LazyLock<Mutex<HashMap<Uuid, Arc<AsyncMutex<()>>>>> = LazyLock::new(Mutex::default);

/// 복제 `id`의 머리를 잡는다. 놓을 때까지 회차도 장애 조치도 그 머리를 쓰지 않는다.
pub(crate) async fn lock(id: Uuid) -> OwnedMutexGuard<()> {
    let head = HEADS.lock().unwrap().entry(id).or_default().clone();
    head.lock_owned().await
}

/// 시점 `point`가 있는 복제
pub(crate) fn holder(cluster: &Cluster, point: Uuid) -> Result<Option<VmReplica>, ClusterError> {
    let (_, replicas) = cluster.list::<VmReplicaSpec>()?;
    let has = |r: &VmReplica| r.status.points.iter().any(|p| p.id == point);
    Ok(replicas.into_iter().find(has))
}

/// 복구 지점이 공유 풀에 있는 복제 시점인데 그 복제를 맡은 노드가 꺼져 있으면, 다른 노드가 맡기를 기다린다는 말
pub(crate) fn moving(cluster: &Cluster, copy: &Backup) -> Result<Option<String>, String> {
    let text = |e: ClusterError| e.to_string();
    if PointKind::of(copy) != PointKind::Replica {
        return Ok(None);
    }
    let Some(r) = holder(cluster, copy.id).map_err(text)? else {
        return Ok(None);
    };
    let node = cluster.get::<NodeSpec>(r.spec.node).map_err(text)?;
    let pool = cluster.get_by_name::<StoragePoolSpec>(&r.spec.pool);
    let away = !node.as_ref().is_some_and(|n| n.status.online)
        && pool.map_err(text)?.as_ref().is_some_and(is_shared);
    let name = node.map_or_else(|| r.spec.node.to_string(), |n| n.name);
    Ok(away.then(|| {
        format!(
            "node {name} is offline; waiting for another node to take over the replica of VM {}",
            r.spec.vm
        )
    }))
}

/// 계획 `plan`의 VM `vm`을 간격을 기다리지 않고 곧 한 번 더 받게 한다.
pub(crate) async fn sync_now(cluster: &Cluster, plan: Uuid, vm: &str) -> Result<(), String> {
    let replicas = super::replicas_of(cluster, plan).map_err(|e| e.to_string())?;
    let r = replicas
        .iter()
        .find(|r| r.spec.vm == vm)
        .ok_or_else(|| format!("VM {vm} has no replica on this cluster"))?;
    if r.spec.paused {
        return Err(format!(
            "replication of VM {vm} is paused; resume it to go on"
        ));
    }
    update_status(cluster, r.id, |s| s.last_try = None)
        .await
        .map_err(|e| e.to_string())
}

/// 시점 `id`와 그 복제. VM 설정은 이 클러스터에서 쓸 수 있게 고친 것이다(운영 쪽이 준 값이므로 받은 백업 사본과 같은 검사를 지난다).
pub(crate) fn point(state: &AppState, id: Uuid) -> Result<(VmReplica, Backup), ApiError> {
    let gone = || ApiError::not_found(format!("recovery point {id} is gone"));
    let replica = holder(&state.cluster, id)?.ok_or_else(gone)?;
    let source = replica.status.source_ca.clone().unwrap_or_default();
    let mut copies = recovery_copies(&replica, &source, usize::MAX);
    copies.retain(|c| c.id == id);
    let mut copy = copies.pop().ok_or_else(|| {
        ApiError::conflict(
            "dr_settings_unreadable",
            format!("the VM settings of recovery point {id} were made by a newer version; upgrade this cluster first"),
        )
    })?;
    crate::backup_receive::adapt_spec(state, &mut copy.spec.vm_spec, false, id)?;
    Ok((replica, copy))
}

/// 복제의 디스크 크기의 합(펌웨어 상태를 담는 볼륨은 뺀다)
pub(crate) fn disk_bytes(cluster: &Cluster, replica: &VmReplica) -> Result<u64, ClusterError> {
    let mut sum = 0u64;
    for d in replica.spec.volumes.iter().filter(|d| d.source.is_some()) {
        if let Some(v) = cluster.get::<VolumeSpec>(d.volume)? {
            sum = sum.saturating_add(v.spec.size_bytes);
        }
    }
    Ok(sum)
}

/// 다시 돌려도 되는지. 장애 조치하는 중이거나 되살린 VM이 있으면 409 `dr_recovered`: 지금 도는 VM 위로 다시 복제하지 않는다.
/// `overwrite`면 디스크를 넘겨받을 그 VM을 돌려준다.
pub(super) fn check_resume(
    state: &AppState,
    replica: &VmReplica,
    overwrite: bool,
) -> Result<Option<Vm>, ApiError> {
    let cluster = &state.cluster;
    let (_, tasks) = cluster.list::<TaskSpec>()?;
    let recovering = tasks.iter().any(|t| {
        !t.status.state.is_finished()
            && matches!(t.spec.op, TaskOp::ReplicaRecover { replica: r, test: false, .. } if r == replica.id)
    });
    let vm = match replica.status.failover {
        Some(f) => cluster.get::<VmSpec>(f.vm)?,
        None => None,
    };
    let why = match (recovering, vm) {
        (true, _) => "is being failed over; wait for the task to finish".to_string(),
        (false, Some(vm)) if overwrite && replica.status.phase == ReplicaPhase::Recovered => {
            check_overwritable(state, &vm)?;
            return Ok(Some(vm));
        }
        (false, Some(vm)) => format!(
            "was failed over to VM {:?} on this cluster; repeat with overwrite=true to delete that VM and replicate over its disks",
            vm.name
        ),
        (false, None) => return Ok(None),
    };
    Err(ApiError::conflict(
        "dr_recovered",
        format!("VM {:?} {why}", replica.spec.vm),
    ))
}

/// VM의 스냅샷 가운데 장애 조치가 남긴 시점. 사용자가 만든 것은 뺀다.
fn kept_snapshots(cluster: &Cluster, vm: Uuid) -> Result<Vec<Uuid>, ClusterError> {
    let (_, all) = cluster.list::<SnapshotSpec>()?;
    let kept = |s: &&Snapshot| s.spec.vm == vm && s.spec.description == KEPT_POINT;
    Ok(all.iter().filter(kept).map(|s| s.id).collect())
}

/// 복제가 디스크를 넘겨받으며 VM을 지워도 되는지. 장애 조치가 남긴 시점은 함께 지우므로 막지 않는다.
pub(super) fn check_overwritable(state: &AppState, vm: &Vm) -> Result<(), ApiError> {
    let kept = kept_snapshots(&state.cluster, vm.id)?;
    crate::vms::check_deletable_with(state, vm, kept.len())
}

/// 디스크를 넘겨받으려고 VM과 장애 조치가 남긴 시점을 지운다([`check_overwritable`]).
pub(super) async fn delete_overwritten(state: &AppState, vm: &Vm) -> Result<(), ApiError> {
    check_overwritable(state, vm)?;
    for id in kept_snapshots(&state.cluster, vm.id)? {
        state.cluster.delete::<SnapshotSpec>(id, None).await?;
    }
    crate::vms::delete_checked(state, vm, Some(vm.revision)).await
}

/// 상태를 읽어 `change`로 바꾼다. 그사이 다른 쪽이 썼으면 다시 읽는다. 복제가 없어졌으면 `NotFound`다.
pub(crate) async fn update_status(
    cluster: &Cluster,
    id: Uuid,
    change: impl Fn(&mut VmReplicaStatus),
) -> Result<(), ClusterError> {
    loop {
        let r = existing(cluster, id)?;
        let mut status = r.status.clone();
        change(&mut status);
        let written = cluster
            .update_status_checked::<VmReplicaSpec>(id, r.revision, &status)
            .await;
        if !lost_race(&written) {
            return written.map(|_| ());
        }
    }
}

/// 스펙을 읽어 `change`로 바꾼다([`update_status`]와 같다).
pub(crate) async fn update_spec(
    cluster: &Cluster,
    id: Uuid,
    change: impl Fn(&mut VmReplicaSpec),
) -> Result<(), ClusterError> {
    loop {
        let r = existing(cluster, id)?;
        let mut spec = r.spec.clone();
        change(&mut spec);
        let written = cluster
            .update_spec(id, Some(r.revision), r.labels.clone(), &spec)
            .await;
        if !lost_race(&written) {
            return written.map(|_| ());
        }
    }
}

fn existing(cluster: &Cluster, id: Uuid) -> Result<VmReplica, ClusterError> {
    let kind = orbivisor_types::resource::Kind::VmReplica;
    cluster
        .get::<VmReplicaSpec>(id)?
        .ok_or(ClusterError::Rejected(Rejection::NotFound { kind, id }))
}

fn lost_race(written: &Result<u64, ClusterError>) -> bool {
    matches!(
        written,
        Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. }))
    )
}

/// 장애 조치해 만든 VM에 머리를 넘긴다: 남긴 시점을 VM의 스냅샷으로 적고, 볼륨에서 복제 표시를 떼고, 복제를 끝낸다. VM이 아직 없거나
/// 이미 넘겼으면 거짓이다. 다시 해도 같으므로, Task가 끊기면 리더가 마저 한다([`super::keeper`]).
pub(crate) async fn finish(cluster: &Cluster, id: Uuid) -> Result<bool, ClusterError> {
    let Some(replica) = cluster.get::<VmReplicaSpec>(id)? else {
        return Ok(false);
    };
    let status = &replica.status;
    let Some(to) = status
        .failover
        .filter(|_| status.phase != ReplicaPhase::Recovered)
    else {
        return Ok(false);
    };
    let Some(vm) = cluster.get::<VmSpec>(to.vm)? else {
        return Ok(false);
    };
    // 스냅샷 기록이 볼륨의 표시보다 먼저다: 표시가 없는 볼륨에서 기록 없는 태그는 치워진다.
    let mut parent = None;
    for p in kept_points(status, to.point) {
        let mut snapshot: Snapshot = Resource::new(
            p.id.to_string(),
            SnapshotSpec {
                vm: vm.id,
                name: snapshot_name(p.at),
                parent,
                memory: false,
                description: KEPT_POINT.into(),
                scheduled: false,
                vm_spec: vm.spec.clone(),
                hardware: None,
            },
        );
        snapshot.id = p.id;
        snapshot.status.phase = SnapshotPhase::Ready;
        snapshot.status.created_at = Some(p.at);
        snapshot.status.consistency = p.consistency;
        let made = cluster.create(&snapshot).await;
        if made.is_err() && cluster.get::<SnapshotSpec>(p.id)?.is_none() {
            return made.map(|_| false);
        }
        parent = Some(p.id);
    }
    loop {
        let Some(vm) = cluster.get::<VmSpec>(to.vm)? else {
            return Ok(false);
        };
        let mut status = vm.status.clone();
        if status.snapshot.is_some() {
            break;
        }
        status.snapshot = parent;
        let written = cluster
            .update_status_checked::<VmSpec>(vm.id, vm.revision, &status)
            .await;
        if !lost_race(&written) {
            written?;
            break;
        }
    }
    for d in &replica.spec.volumes {
        while let Some(v) = cluster.get::<VolumeSpec>(d.volume)?
            && v.spec.replica_of.is_some()
            && vm.spec.disks.iter().any(|disk| disk.volume == v.name)
        {
            let mut spec = v.spec.clone();
            spec.replica_of = None;
            let written = cluster
                .update_spec(v.id, Some(v.revision), v.labels.clone(), &spec)
                .await;
            if !lost_race(&written) {
                written?;
            }
        }
    }
    // 넘기지 않은 볼륨(펌웨어 상태, 그 시점 전에 뺀 디스크)은 리더가 치운다.
    update_spec(cluster, id, |s| {
        s.paused = true;
        s.volumes.clear();
    })
    .await?;
    update_status(cluster, id, |s| {
        s.phase = ReplicaPhase::Recovered;
        // 무엇으로 되살렸는지 남긴다. 실행을 다시 돌리면 이 시점을 골라 되살린 VM을 찾는다.
        s.points.retain(|p| p.id == to.point);
        let used = s.points.first().map(|p| p.settings.clone());
        s.settings.retain(|k, _| Some(k) == used.as_ref());
        s.error = None;
        s.warning = None;
    })
    .await?;
    Ok(true)
}

/// 시점의 스냅샷 이름 `dr-YYYYMMDD-HHMMSS`(UTC)
fn snapshot_name(at: u64) -> String {
    let at = i64::try_from(at).ok();
    let at = at.and_then(|s| time::OffsetDateTime::from_unix_timestamp(s).ok());
    let t = at.unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    format!(
        "dr-{:04}{:02}{:02}-{:02}{:02}{:02}",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}
