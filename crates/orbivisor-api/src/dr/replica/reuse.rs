//! 되돌리기(계획 196 3부): 돌아온 운영 클러스터에 남은 옛 VM의 디스크를 머리로 넘겨받는다. 첫 회차는 해시로 견주어 달라진 조각만
//! 받는다. 넘겨받으면서 그 VM을 지우므로 관리자가 요청에 VM 이름을 적어야 한다.

use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::backup_api::DataDisk;
use orbivisor_types::dr::RecoveryPlan;
use orbivisor_types::dr::replica::{ReplicaDisk, VmReplica, VmReplicaSpec};
use orbivisor_types::storage::{Volume, VolumeSpec};
use orbivisor_types::vm::{Vm, VmSpec};
use uuid::Uuid;

use super::failover::update_spec;
use super::keeper;
use crate::audit::AuditNote;
use crate::error::ApiError;
use crate::state::AppState;
use crate::vms::check_deletable;

/// 새 계획 `plan`이 복제하는 VM 가운데, 디스크를 덮어써도 된다고 요청이 이름 댄(쉼표로 나눔) 이 클러스터의 VM에서 시작하는 복제들.
/// 넘겨받을 수 없으면 409다.
pub(crate) fn prepare(
    state: &AppState,
    plan: &RecoveryPlan,
    names: Option<&str>,
    audit: &AuditNote,
) -> Result<Vec<VmReplica>, ApiError> {
    let cluster = &state.cluster;
    let names = names.unwrap_or_default().split(',').map(str::trim);
    let mut replicas = Vec::new();
    for name in names.filter(|n| !n.is_empty()) {
        let v = plan.spec.replicated().find(|v| v.vm == name);
        let v = v.ok_or_else(|| {
            ApiError::bad_request(format!(
                "overwrite_vms names VM {name:?}, which this plan does not replicate"
            ))
        })?;
        let vm = cluster
            .get_by_name::<VmSpec>(name)?
            .ok_or_else(|| ApiError::not_found(format!("VM {name:?} not found on this cluster")))?;
        check_deletable(state, &vm)?;
        let refused = |why| ApiError::conflict("dr_overwrite_refused", why);
        let pool = v.pool.as_deref().unwrap_or(&plan.spec.pool);
        let disks = disks(cluster, &vm)?;
        if !disks.iter().flatten().any(|d| d.spec.pool == pool) {
            return Err(refused(format!(
                "no disk of VM {name:?} is in storage pool {pool:?}; choose the pool that holds its disks"
            )));
        }
        let replica = keeper::replica_for(cluster, plan, v, Some(&vm))?.ok_or_else(|| {
            refused(format!(
                "the node that holds the disks of VM {name:?} is offline or cannot use storage pool {pool:?}"
            ))
        })?;
        audit.also(format!("overwrite the disks of VM {name}"));
        replicas.push(replica);
    }
    Ok(replicas)
}

/// [`prepare`]가 정한 복제들을 만든다. 넘겨받기는 첫 회차가 운영 쪽 세션을 연 뒤에 한다([`super::agent`]).
pub(crate) async fn start(cluster: &Cluster, replicas: &[VmReplica]) -> Result<(), ClusterError> {
    for replica in replicas {
        match cluster.create(replica).await {
            // 방금 만든 계획을 리더가 먼저 보았다. 디스크를 만들기 전이면 넘겨받는다.
            Err(ClusterError::Rejected(Rejection::NameTaken { .. } | Rejection::InUse { .. })) => {
                let Some(made) = cluster.get_by_name::<VmReplicaSpec>(&replica.name)? else {
                    continue;
                };
                update_spec(cluster, made.id, |s| {
                    if s.volumes.is_empty() {
                        s.node = replica.spec.node;
                        s.reuse = replica.spec.reuse;
                    }
                })
                .await?;
            }
            made => {
                made?;
            }
        }
    }
    Ok(())
}

/// VM의 디스크 볼륨(설정의 차례대로, 없어진 것은 `None`)
pub(super) fn disks(cluster: &Cluster, vm: &Vm) -> Result<Vec<Option<Volume>>, ClusterError> {
    let names = vm.spec.disks.iter();
    names
        .map(|d| cluster.get_by_name::<VolumeSpec>(&d.volume))
        .collect()
}

/// 옛 VM의 디스크를 차례대로 운영 쪽 디스크 `source`의 머리로 맞춘다. 풀이나 암호화 여부가 다르거나 더 큰 것은 쓰지 않는다. 짝이
/// 틀려도 내용은 해시로 견주므로 더 받을 뿐이다.
pub(super) fn heads(
    old: &[Option<Volume>],
    source: &[DataDisk],
    pool: &str,
    id: Uuid,
) -> Vec<ReplicaDisk> {
    let fits = |v: &Volume, d: &DataDisk| {
        v.spec.pool == pool
            && !v.spec.shared
            && v.spec.replica_of.is_none_or(|r| r == id)
            && v.spec.encryption.is_some() == d.encrypted
            && v.spec.size_bytes <= d.size.next_multiple_of(1 << 20)
    };
    let pairs = old.iter().zip(source);
    pairs
        .filter_map(|(v, d)| {
            let v = v.as_ref().filter(|v| fits(v, d))?;
            Some(ReplicaDisk {
                source: Some(d.volume_id),
                volume: v.id,
            })
        })
        .collect()
}
