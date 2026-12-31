//! 클러스터 사이 연속 복제(계획 196 2부): 계획의 복제 규칙대로 `VmReplica`를 두고([`keeper`]), 그 볼륨을 사람이 건드리지
//! 못하게 하고, 시점을 잃는 계획 수정·삭제를 확인받는다.

pub(crate) mod agent;
pub(crate) mod failover;
mod head;
pub(crate) mod keeper;
pub(crate) mod reuse;
mod source;

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::extract::{Path, State};
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::backup::{Backup, BackupSpec};
use orbivisor_types::dr::replica::{
    REPLICA_CHAIN, ReplicaPhase, VmReplica, VmReplicaSpec, VmReplicaStatus, recovery_copies,
};
use orbivisor_types::dr::{RecoveryPlan, RecoveryPlanSpec};
use orbivisor_types::node::DR_REPLICATION;
use orbivisor_types::resource::{Resource, ResourceSpec};
use orbivisor_types::storage::{Volume, VolumeSpec};
use orbivisor_types::task::TaskOp;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use utoipa::IntoParams;
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Action, Principal};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json, Query};
use crate::resources::{List, lookup};
use crate::state::AppState;

pub(crate) use failover::{disk_bytes, holder, moving, point, sync_now};

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct OverwriteVmsQuery {
    /// 이 클러스터에 남은 옛 VM 가운데 지우고 그 디스크에 복제를 받을 것의 이름(쉼표로 나눔). 되돌리기가 달라진 조각만 받게 한다. VM이
    /// 꺼져 있고 스냅샷이 없어야 한다.
    pub overwrite_vms: Option<String>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct ResumeReplicaQuery {
    /// 장애 조치해 되살린 VM을 지우고 그 디스크에 이어 받는다. VM이 꺼져 있고 스냅샷이 없어야 한다.
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct DeleteReplicasQuery {
    /// 이 요청으로 복제 시점을 잃는 VM이 있어도 진행하고 그 시점과 볼륨을 지운다. 거짓이면 409 `dr_replicas_remain`
    /// (`details.vms`).
    #[serde(default)]
    pub delete_replicas: bool,
}

/// 계획 `plan`의 VM `vm`을 복제하는 것의 이름
fn replica_name(vm: &str, plan: Uuid) -> String {
    let vm_part: String = vm.chars().take(50).collect();
    format!("{vm_part}-{}", short_hash(plan, vm, 4))
}

/// 클러스터 `cluster`의 계획 `plan`이 운영 쪽에서 쓰는 사슬. 계획을 지우고 같은 이름으로 다시 만들어도 같다(사슬은 VM마다 몇 개뿐이다).
fn chain(cluster: Uuid, plan: &str) -> String {
    format!("{REPLICA_CHAIN}{}", short_hash(cluster, plan, 6))
}

fn short_hash(id: Uuid, name: &str, bytes: usize) -> String {
    let hash = Sha256::new()
        .chain_update(id.as_bytes())
        .chain_update(name)
        .finalize();
    hex::encode(&hash[..bytes])
}

/// 계획 `plan`의 복제
pub(crate) fn replicas_of(cluster: &Cluster, plan: Uuid) -> Result<Vec<VmReplica>, ClusterError> {
    let (_, mut all) = cluster.list::<VmReplicaSpec>()?;
    all.retain(|r| r.spec.plan == plan);
    Ok(all)
}

/// 계획 `plan`이 고를 수 있는 복구 지점: 백업 사본 모두와 그 계획의 복제 시점([`recovery_copies`])
pub(crate) fn recovery_sources(
    cluster: &Cluster,
    plan: Uuid,
    source_ca: Option<&str>,
) -> Result<Vec<Backup>, ClusterError> {
    let mut all = cluster.list::<BackupSpec>()?.1;
    if let Some(ca) = source_ca {
        for r in replicas_of(cluster, plan)? {
            all.extend(recovery_copies(&r, ca, usize::MAX));
        }
    }
    Ok(all)
}

/// 계획이 복제하는 (VM, 풀)
fn wanted(plan: &RecoveryPlanSpec) -> BTreeSet<(&str, &str)> {
    plan.replicated()
        .map(|v| (v.vm.as_str(), v.pool.as_deref().unwrap_or(&plan.pool)))
        .collect()
}

/// 복제를 쓰는 계획은 모든 노드가 알 때만 저장한다(옛 노드는 새 칸과 새 종류를 풀지 못한다).
pub(super) fn check_feature(cluster: &Cluster, plan: &RecoveryPlanSpec) -> Result<(), ApiError> {
    match plan.replication.is_some() || plan.vms().any(|(_, v)| v.replicate.is_some()) {
        true => require_feature(cluster, DR_REPLICATION),
        false => Ok(()),
    }
}

/// 계획을 `next`로 바꾸면(없으면 계획을 지우면) 없어지는 복제 가운데 시점이 있는 것. `delete`가 거짓인데 그런 것이 있으면 409
/// `dr_replicas_remain`.
pub(super) fn check_removal(
    cluster: &Cluster,
    plan: &RecoveryPlan,
    next: Option<&RecoveryPlanSpec>,
    delete: bool,
) -> Result<Vec<VmReplica>, ApiError> {
    let keep = next.map(wanted).unwrap_or_default();
    let mut lost = replicas_of(cluster, plan.id)?;
    lost.retain(|r| {
        r.status.holds_points() && !keep.contains(&(r.spec.vm.as_str(), r.spec.pool.as_str()))
    });
    if lost.is_empty() || delete {
        return Ok(lost);
    }
    let vms: Vec<&str> = lost.iter().map(|r| r.spec.vm.as_str()).collect();
    let mut e = ApiError::conflict(
        "dr_replicas_remain",
        format!(
            "this would delete the replicated recovery points of {}; repeat with delete_replicas=true to delete them",
            vms.join(", ")
        ),
    );
    e.details = Some(serde_json::json!({ "vms": vms }));
    Err(e)
}

/// 확인받은 복제를 지운다. 볼륨은 리더가 치운다([`keeper`]).
pub(super) async fn delete_replicas(
    cluster: &Cluster,
    lost: &[VmReplica],
    audit: &AuditNote,
) -> Result<(), ApiError> {
    for r in lost {
        match cluster.delete::<VmReplicaSpec>(r.id, None).await {
            Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => {}
            Err(e) => return Err(e.into()),
        }
        audit.also(format!(
            "deleted the replica of {} ({} recovery points)",
            r.spec.vm,
            r.status.points.len()
        ));
    }
    Ok(())
}

/// 볼륨이 복제의 것이면 409 `replica_volume`. 복제가 이미 없어졌거나 더 쓰지 않으면(뺀 디스크) 아니다 — 리더가 치운다([`keeper`]).
pub(crate) fn check_volume(cluster: &Cluster, volume: &Volume) -> Result<(), ApiError> {
    let Some(id) = volume.spec.replica_of else {
        return Ok(());
    };
    let replica = cluster.get::<VmReplicaSpec>(id)?;
    let uses = |r: &VmReplica| r.spec.volumes.iter().any(|d| d.volume == volume.id);
    let Some(replica) = replica.filter(uses) else {
        return Ok(());
    };
    let plan = cluster.get::<RecoveryPlanSpec>(replica.spec.plan)?;
    let plan = plan.map_or_else(|| replica.spec.plan.to_string(), |p| p.name);
    let mut e = ApiError::conflict(
        "replica_volume",
        format!(
            "volume {:?} belongs to the replica of VM {:?} in recovery plan {plan:?}; fail over the plan to use it",
            volume.name, replica.spec.vm
        ),
    );
    e.details = Some(serde_json::json!({ "plan": plan, "vm": replica.spec.vm }));
    Err(e)
}

/// 복제의 볼륨을 건드리는 Task를 만들지 않는다. 경로마다 빠뜨리지 않게 Task를 만드는 곳에서 본다.
pub(crate) fn check_op(cluster: &Cluster, op: &TaskOp, target: Uuid) -> Result<(), ApiError> {
    match crate::ft_api::volume_of(cluster, op, target)? {
        Some(volume) if *op != TaskOp::VolumeCreate => check_volume(cluster, &volume),
        _ => Ok(()),
    }
}

/// 볼륨을 만드는 요청은 `replica_of`를 정하지 못한다.
pub(crate) fn check_new(spec: &VolumeSpec) -> Result<(), ApiError> {
    match spec.replica_of {
        Some(_) => Err(ApiError::bad_request(
            "replica_of is set only by the replication of a recovery plan",
        )),
        None => Ok(()),
    }
}

/// 시점의 VM 설정은 뺀다. 운영 쪽 VM의 cloud-init 등이 들어 있고, 장애 조치만 쓴다.
fn public(mut replica: VmReplica) -> VmReplica {
    replica.status.settings.clear();
    for p in &mut replica.status.points {
        p.settings.clear();
    }
    replica
}

/// 복구 계획이 이어서 복제하는 VM들. 시점마다의 VM 설정(`status.settings`, `status.points[].settings`)은 비워서 낸다.
#[utoipa::path(get, path = "/dr-replicas", tag = "dr",
    responses((status = 200, body = List<Resource<VmReplicaSpec, VmReplicaStatus>>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn list_dr_replicas(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<List<VmReplica>>, ApiError> {
    state.authorize(&principal, Action::Read, RecoveryPlanSpec::KIND)?;
    let (revision, items) = state.cluster.list::<VmReplicaSpec>()?;
    Ok(Json(List {
        revision,
        items: items.into_iter().map(public).collect(),
    }))
}

/// 복제 하나(목록과 같은 모양)
#[utoipa::path(get, path = "/dr-replicas/{key}", tag = "dr",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<VmReplicaSpec, VmReplicaStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_dr_replica(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
) -> Result<Json<VmReplica>, ApiError> {
    state.authorize(&principal, Action::Read, RecoveryPlanSpec::KIND)?;
    Ok(Json(public(lookup::<VmReplicaSpec>(&state.cluster, &key)?)))
}

/// 회차를 멈춘다. 도는 회차는 곧 그만두고, 이미 있는 시점은 그대로 남는다.
#[utoipa::path(post, path = "/dr-replicas/{key}/actions/pause", tag = "dr",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<VmReplicaSpec, VmReplicaStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn pause_dr_replica(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Json<VmReplica>, ApiError> {
    set_paused(&state, &principal, &audit, &key, None).await
}

/// 멈춘 복제를 다시 돌린다. 장애 조치해 되살린 VM이 있으면 409 `dr_recovered`이고, `overwrite=true`면 그 VM을 지우고 그 디스크에
/// 이어 받는다. 되살린 VM을 지운 뒤에는 처음부터 받는다.
#[utoipa::path(post, path = "/dr-replicas/{key}/actions/resume", tag = "dr",
    params(("key" = String, Path, description = "id or name"), ResumeReplicaQuery),
    responses((status = 200, body = Resource<VmReplicaSpec, VmReplicaStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn resume_dr_replica(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    Query(query): Query<ResumeReplicaQuery>,
) -> Result<Json<VmReplica>, ApiError> {
    let resume = Some(query);
    set_paused(&state, &principal, &audit, &key, resume).await
}

async fn set_paused(
    state: &AppState,
    principal: &Principal,
    audit: &AuditNote,
    key: &str,
    resume: Option<ResumeReplicaQuery>,
) -> Result<Json<VmReplica>, ApiError> {
    state.authorize(principal, Action::Write, RecoveryPlanSpec::KIND)?;
    let mut replica = lookup::<VmReplicaSpec>(&state.cluster, key)?;
    let paused = resume.is_none();
    let what = if paused { "pause" } else { "resume" };
    audit.detail(format!("dr-replica {what} {}", replica.name));
    let mut reuse = replica.spec.reuse;
    if let Some(ResumeReplicaQuery { overwrite }) = resume
        && let Some(vm) = failover::check_resume(state, &replica, overwrite)?
    {
        audit.also(format!("overwrite the disks of VM {}", vm.name));
        reuse = Some(vm.id);
    }
    if !paused && replica.status.phase == ReplicaPhase::Recovered {
        let status = VmReplicaStatus::default();
        let (id, revision) = (replica.id, replica.revision);
        replica.revision = state
            .cluster
            .update_status_checked::<VmReplicaSpec>(id, revision, &status)
            .await?;
    }
    if replica.spec.paused != paused {
        let mut spec = replica.spec.clone();
        spec.paused = paused;
        spec.reuse = reuse;
        let (id, revision) = (replica.id, Some(replica.revision));
        let cluster = &state.cluster;
        cluster
            .update_spec(id, revision, replica.labels.clone(), &spec)
            .await?;
    }
    let id = replica.id.to_string();
    Ok(Json(public(lookup::<VmReplicaSpec>(&state.cluster, &id)?)))
}

/// 간격을 기다리지 않고 곧 회차를 돈다. 이미 도는 회차가 있으면 그 뒤에 한 번 더 돈다. 멈춘 복제면 409 `dr_replica_paused`.
#[utoipa::path(post, path = "/dr-replicas/{key}/actions/sync", tag = "dr",
    params(("key" = String, Path, description = "id or name")),
    responses((status = 200, body = Resource<VmReplicaSpec, VmReplicaStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn sync_dr_replica(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<Json<VmReplica>, ApiError> {
    state.authorize(&principal, Action::Write, RecoveryPlanSpec::KIND)?;
    let replica = lookup::<VmReplicaSpec>(&state.cluster, &key)?;
    audit.detail(format!("dr-replica sync {}", replica.name));
    if replica.spec.paused {
        return Err(ApiError::conflict(
            "dr_replica_paused",
            format!(
                "replication of VM {:?} is paused; resume it first",
                replica.spec.vm
            ),
        ));
    }
    let mut status = replica.status.clone();
    status.last_try = None;
    let cluster = &state.cluster;
    cluster
        .update_status_checked::<VmReplicaSpec>(replica.id, replica.revision, &status)
        .await?;
    let id = replica.id.to_string();
    Ok(Json(public(lookup::<VmReplicaSpec>(&state.cluster, &id)?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replica_names_are_valid_and_differ_by_plan() {
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let long = "x".repeat(63);
        for name in [replica_name("web1", a), replica_name(&long, a)] {
            orbivisor_types::resource::validate_name(&name).unwrap();
        }
        assert_eq!(replica_name("web1", a), replica_name("web1", a));
        assert_ne!(replica_name("web1", a), replica_name("web1", b));
        assert_ne!(replica_name(&long, a), replica_name(&"x".repeat(62), a));
    }
}
