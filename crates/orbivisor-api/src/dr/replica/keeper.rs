//! 복제 맞추기: 리더가 복구 계획과 `VmReplica`를 맞추고 회차를 돌 노드를 고른다.
//!
//! - 계획이 복제하는 (VM, 풀)마다 하나를 만든다. 계획에서 빠진 것은 시점이 없을 때만 지운다. 시점이 있는 것은 사람이 확인한 계획
//!   수정이 지운다(그 사이에 끊겨 남았으면 다음 수정이 다시 묻는다). 계획이 없어진 것은 이미 확인받은 것이라 지운다.
//! - 공유 풀의 복제는 맡은 노드가 [`ReplicaKeeperConfig::offline_grace`] 넘게 오프라인이면 다른 노드로 옮긴다. 노드 로컬 풀의
//!   복제는 자료가 그 노드에 있으므로 머물고, 까닭을 적는다.
//! - 어느 복제에도 적히지 않은 볼륨은 `volume-delete` Task로 치운다.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::dr::replica::{VmReplica, VmReplicaSpec};
use orbivisor_types::dr::{DrVm, RecoveryPlan, RecoveryPlanSpec};
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{
    StoragePool, StoragePoolSpec, Volume, VolumeSpec, is_shared, pool_usable_on,
};
use orbivisor_types::task::{Task, TaskOp, TaskSpec};
use orbivisor_types::vm::{PowerState, Vm, VmSpec};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

use super::{replica_name, wanted};
use crate::backups::now;
use crate::state::AppState;
use crate::tasks::create_task;
use crate::volumes::volume_node;

/// 지우지 못한 볼륨을 다시 지우기까지(초)
const DELETE_RETRY_SECS: u64 = 600;

#[derive(Debug, Clone)]
pub struct ReplicaKeeperConfig {
    pub tick: Duration,
    /// 공유 풀의 복제를 다른 노드로 옮기기까지 맡은 노드가 오프라인이어야 하는 시간
    pub offline_grace: Duration,
}

impl Default for ReplicaKeeperConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(5),
            offline_grace: Duration::from_secs(300),
        }
    }
}

/// 모든 노드에서 띄우고 리더인 노드에서만 일한다.
pub struct ReplicaKeeper {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl ReplicaKeeper {
    pub fn spawn(state: Arc<AppState>, config: ReplicaKeeperConfig) -> Self {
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
    config: ReplicaKeeperConfig,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut interval = tokio::time::interval(config.tick);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // 노드가 오프라인인 것을 처음 본 때. 리더가 아니게 되면 잊는다.
    let mut offline = HashMap::new();
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
        }
        let done = tokio::select! {
            _ = &mut shutdown => return,
            done = step(&state, &config, &mut offline) => done,
        };
        if let Err(e) = done {
            tracing::warn!(error = %e, "cannot match the replicas to the recovery plans");
        }
    }
}

async fn step(
    state: &AppState,
    config: &ReplicaKeeperConfig,
    offline: &mut HashMap<Uuid, Instant>,
) -> Result<(), String> {
    let cluster = &state.cluster;
    if cluster.members().leader != Some(cluster.id()) {
        offline.clear();
        return Ok(());
    }
    // 복구 보류(계획 143-3) 중에는 예약 작업을 하지 않는다.
    if cluster.read_barrier().await.is_err() || crate::restore_hold::active(cluster) {
        return Ok(());
    }
    let text = |e: ClusterError| e.to_string();
    // 볼륨을 복제보다 먼저 읽는다: 볼륨은 늘 복제보다 뒤에 생기므로, 여기서 본 볼륨의 복제가 없으면 정말 없어진 것이다.
    let (_, volumes) = cluster.list::<VolumeSpec>().map_err(text)?;
    let (_, plans) = cluster.list::<RecoveryPlanSpec>().map_err(text)?;
    let (_, mut replicas) = cluster.list::<VmReplicaSpec>().map_err(text)?;
    if replicas.is_empty()
        && plans.iter().all(|p| p.spec.replication.is_none())
        && volumes.iter().all(|v| v.spec.replica_of.is_none())
    {
        return Ok(());
    }
    let (_, nodes) = cluster.list::<NodeSpec>().map_err(text)?;
    let (_, pools) = cluster.list::<StoragePoolSpec>().map_err(text)?;
    offline.retain(|id, _| nodes.iter().any(|n| n.id == *id && !n.status.online));
    for n in nodes.iter().filter(|n| !n.status.online) {
        offline.entry(n.id).or_insert_with(Instant::now);
    }
    let down = |node: Uuid| {
        offline
            .get(&node)
            .is_some_and(|at| at.elapsed() >= config.offline_grace)
    };

    // 끊긴 장애 조치를 마저 한다. 하나라도 넘겼으면 위에서 읽은 것이 옛것이므로 나머지는 다음에 본다.
    let mut handed_over = false;
    for r in replicas.iter().filter(|r| r.status.failover.is_some()) {
        handed_over |= super::failover::finish(cluster, r.id).await.map_err(text)?;
    }
    if handed_over {
        return Ok(());
    }
    let mut left = Vec::new();
    for r in replicas.drain(..) {
        let plan = plans.iter().find(|p| p.id == r.spec.plan);
        let kept =
            plan.is_some_and(|p| wanted(&p.spec).contains(&(r.spec.vm.as_str(), &r.spec.pool)));
        // 로컬 풀의 복제는 그 노드가 클러스터에서 빠지면 자료도 없다. 다시 만든다.
        let pool = pools.iter().find(|p| p.name == r.spec.pool);
        let lost = !nodes.iter().any(|n| n.id == r.spec.node) && !pool.is_some_and(is_shared);
        if lost || (!kept && (plan.is_none() || !r.status.holds_points())) {
            tracing::info!(vm = %r.spec.vm, points = r.status.points.len(), "removing a replica no recovery plan uses");
            // 그 사이에 첫 시점이 생겼으면 지우지 않는다.
            let seen = (plan.is_some() && !lost).then_some(r.revision);
            settled(cluster.delete::<VmReplicaSpec>(r.id, seen).await)?;
            continue;
        }
        left.push(r);
    }

    // 덮어써도 된다고 한 뒤에 VM을 켰으면 그 디스크에는 새로 쓴 것이 있다. 넘겨받지 않고 다시 묻는다.
    for r in &left {
        let Some(old) = r.spec.reuse else { continue };
        let vm = cluster.get::<VmSpec>(old).map_err(text)?;
        let Some(vm) = vm.filter(|vm| vm.spec.power != PowerState::Stopped) else {
            continue;
        };
        tracing::warn!(vm = %vm.name, "keeping a VM that was started before a replica took over its disks");
        let mut spec = r.spec.clone();
        (spec.reuse, spec.paused) = (None, true);
        spec.volumes.clear();
        let labels = r.labels.clone();
        settled(
            cluster
                .update_spec(r.id, Some(r.revision), labels, &spec)
                .await,
        )?;
        let why = format!(
            "VM {:?} was started after you agreed to overwrite its disks, so it is kept; resume to copy everything to new disks, \
             or delete the plan and create it again to overwrite the VM",
            vm.name
        );
        let noted = super::failover::update_status(cluster, r.id, |s| s.error = Some(why.clone()));
        noted.await.map_err(text)?;
    }

    let mut load = BTreeMap::new();
    for r in &left {
        *load.entry(r.spec.node).or_insert(0usize) += 1;
    }
    for r in &left {
        let node = nodes.iter().find(|n| n.id == r.spec.node);
        let Some(pool) = pools.iter().find(|p| p.name == r.spec.pool) else {
            continue;
        };
        if is_shared(pool) && (node.is_none() || down(r.spec.node)) {
            if let Some(to) = pick(pool, &nodes, &load, None) {
                tracing::info!(vm = %r.spec.vm, node = %to, "moving a replica off a node that is offline");
                let mut spec = r.spec.clone();
                spec.node = to;
                settled(
                    cluster
                        .update_spec(r.id, Some(r.revision), r.labels.clone(), &spec)
                        .await,
                )?;
                *load.entry(to).or_insert(0) += 1;
            }
        } else if let Some(node) = node {
            note_offline(cluster, r, node, down(node.id)).await?;
        }
    }

    for plan in &plans {
        for v in plan.spec.replicated() {
            if left
                .iter()
                .any(|r| r.spec.plan == plan.id && r.spec.vm == v.vm)
            {
                continue;
            }
            let Some(replica) = replica_for(cluster, plan, v, None).map_err(text)? else {
                continue;
            };
            settled(cluster.create(&replica).await)?;
        }
    }

    // 복제에 적힌 볼륨이 아니면(복제가 없어짐, 운영 쪽에서 뺀 디스크의 시점이 다 지남) 치운다.
    let used: BTreeSet<Uuid> = left
        .iter()
        .flat_map(|r| r.spec.volumes.iter().map(|d| d.volume))
        .collect();
    let left_over = |v: &&Volume| v.spec.replica_of.is_some() && !used.contains(&v.id);
    let mut volumes = volumes.iter().filter(left_over).peekable();
    if volumes.peek().is_none() {
        return Ok(());
    }
    let (_, tasks) = cluster.list::<TaskSpec>().map_err(text)?;
    let (_, vms) = cluster.list::<VmSpec>().map_err(text)?;
    for v in volumes {
        // 장애 조치한 VM의 디스크는 표시를 떼기 전이라도 치우지 않는다.
        if (vms.iter()).any(|vm| vm.spec.disks.iter().any(|d| d.volume == v.name)) {
            continue;
        }
        let tried = |t: &Task| {
            t.spec.target == v.id
                && t.spec.op == TaskOp::VolumeDelete
                && (!t.status.state.is_finished() || made_at(t.id) + DELETE_RETRY_SECS > now())
        };
        if tasks.iter().any(tried) {
            continue;
        }
        // 풀이 준비된 노드가 없으면 다음에 다시 본다.
        let Ok(node) = volume_node(state, v) else {
            continue;
        };
        if let Err(e) = create_task(cluster, TaskOp::VolumeDelete, v.id, node).await {
            tracing::warn!(volume = %v.name, error = %e.message, "cannot delete a volume of a removed replica");
        }
    }
    Ok(())
}

/// UUIDv7 id에 담긴 만든 시각(유닉스 초)
fn made_at(id: Uuid) -> u64 {
    id.get_timestamp().map_or(0, |t| t.to_unix().0)
}

/// 그사이 다른 쪽이 바꾼 것은 다음에 다시 본다.
fn settled(done: Result<u64, ClusterError>) -> Result<(), String> {
    match done {
        Ok(_)
        | Err(ClusterError::Rejected(
            Rejection::NotFound { .. }
            | Rejection::RevisionMismatch { .. }
            | Rejection::NameTaken { .. }
            | Rejection::InUse { .. },
        )) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// 계획의 VM `v`를 복제할 새 `VmReplica`. 풀을 쓸 수 있는 노드가 없으면 없다. `old`는 그 디스크를 머리로 넘겨받을 VM이다.
pub(super) fn replica_for(
    cluster: &Cluster,
    plan: &RecoveryPlan,
    v: &DrVm,
    old: Option<&Vm>,
) -> Result<Option<VmReplica>, ClusterError> {
    let name = v.pool.as_deref().unwrap_or(&plan.spec.pool);
    let Some(pool) = cluster.get_by_name::<StoragePoolSpec>(name)? else {
        return Ok(None);
    };
    let (_, nodes) = cluster.list::<NodeSpec>()?;
    let mut load = BTreeMap::new();
    for r in cluster.list::<VmReplicaSpec>()?.1 {
        *load.entry(r.spec.node).or_insert(0usize) += 1;
    }
    // 로컬 풀이면 되살릴 노드에 두어야 켤 수 있고, 넘겨받을 디스크는 있는 노드에서만 쓸 수 있다.
    let mut at = v.node.clone();
    if let Some(vm) = old {
        let disks = super::reuse::disks(cluster, vm)?;
        let here = disks.iter().flatten().find(|d| d.spec.pool == pool.name);
        let home = here.and_then(|d| d.status.node);
        let home = nodes.iter().find(|n| Some(n.id) == home);
        at = home.map(|n| n.name.clone()).or(at);
    }
    let at = at.as_deref().filter(|_| !is_shared(&pool));
    let Some(node) = pick(&pool, &nodes, &load, at) else {
        return Ok(None);
    };
    Ok(Some(Resource::new(
        replica_name(&v.vm, plan.id),
        VmReplicaSpec {
            plan: plan.id,
            vm: v.vm.clone(),
            node,
            pool: pool.name,
            volumes: Vec::new(),
            reuse: old.map(|vm| vm.id),
            paused: false,
        },
    )))
}

/// 풀을 쓸 수 있는 온라인 노드 가운데 맡은 복제가 가장 적은 노드
fn pick(
    pool: &StoragePool,
    nodes: &[Node],
    load: &BTreeMap<Uuid, usize>,
    at: Option<&str>,
) -> Option<Uuid> {
    nodes
        .iter()
        .filter(|n| n.status.online && !n.spec.maintenance && pool_usable_on(pool, n))
        .filter(|n| at.is_none_or(|name| n.name == name))
        .map(|n| n.id)
        .min_by_key(|id| (load.get(id).copied().unwrap_or_default(), *id))
}

/// 맡은 노드가 오프라인이라 회차가 돌지 않는 까닭을 적고, 돌아오면 지운다(그 노드의 에이전트는 적을 수 없다).
async fn note_offline(
    cluster: &Cluster,
    r: &VmReplica,
    node: &Node,
    down: bool,
) -> Result<(), String> {
    let why = format!(
        "node {:?} is offline and the replica is in its local storage pool {:?}; start the node to continue",
        node.name, r.spec.pool
    );
    let noted = r.status.error.as_ref() == Some(&why);
    if noted == down {
        return Ok(());
    }
    let mut status = r.status.clone();
    status.error = down.then_some(why);
    settled(
        cluster
            .update_status_checked::<VmReplicaSpec>(r.id, r.revision, &status)
            .await,
    )
}
