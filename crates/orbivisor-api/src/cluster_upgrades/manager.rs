//! 클러스터 업그레이드 실행기(계획 118): 리더가 틱마다(2초) 끝나지 않은 업그레이드의 관찰(노드의 온라인·유지보수·시작 시각·
//! 판·기능, Task 결과, 켜진 VM의 노드)을 모아 순수 상태 기계 [`upgrade::next`]에 넣고, 나온 할 일(유지보수, 비우기 Task,
//! 꾸러미 Task, 다시 켜기 Task, 되돌리기 마이그레이션)을 한 뒤 결과를 [`upgrade::record`]로 적어 저장한다. 상태는 Raft에
//! 있으므로 리더가 바뀌면(지금 리더는 마지막 노드 — 그 노드를 다시 켜면 새 리더가) 이어 간다. 저장이 어긋나면 사람의
//! 표시(일시정지·중단·결정)만 합쳐 다시 쓰고, 그 밖이면 이번 걸음을 버린다(다음 틱에 기록에서 — 이미 낸 Task는 찾아 쓴다).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::node::{CLUSTER_UPGRADE, NodeSpec};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskState};
use orbivisor_types::upgrade::{
    self, ActResult, Action, ClusterUpgrade, ClusterUpgradeSpec, ClusterUpgradeStatus,
    KEEP_FINISHED, NodeSeen, Observation, PackageStep, TaskSeen, VmAction,
};
use orbivisor_types::vm::{PowerState, VmSpec};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::audit::system_entry;
use crate::cluster::missing_feature;
use crate::state::AppState;
use crate::tasks::create_task;
use crate::vms::{RuleCheck, start_migration};
use orbivisor_types::audit::AuditTarget;

/// 한 틱에 업그레이드 하나로 하는 걸음 수의 한도
const STEPS_PER_TICK: usize = 12;

#[derive(Debug, Clone)]
pub struct UpgradeManagerConfig {
    pub tick: Duration,
}

impl Default for UpgradeManagerConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(2),
        }
    }
}

/// 업그레이드 반복 작업. 모든 노드에서 띄우고 리더인 노드에서만 일한다.
pub struct UpgradeManager {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl UpgradeManager {
    pub fn spawn(state: Arc<AppState>, config: UpgradeManagerConfig) -> Self {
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
    config: UpgradeManagerConfig,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut interval = tokio::time::interval(config.tick);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
        }
        tokio::select! {
            _ = &mut shutdown => return,
            _ = Box::pin(tick(&state)) => {}
        }
    }
}

async fn tick(state: &Arc<AppState>) {
    let cluster = &state.cluster;
    if cluster.members().leader != Some(cluster.id()) {
        return;
    }
    if cluster.read_barrier().await.is_err() {
        return;
    }
    // 복구 보류(계획 143-3) 중에는 노드를 비우거나 다시 시작하지 않는다(확인 뒤 잇는다).
    if crate::restore_hold::active(cluster) {
        return;
    }
    // 옛 노드는 업그레이드 기록을 풀지 못한다(이미 만든 것도 — 다시 켠 노드가 옛 판이면 기다린다).
    if !missing_feature(cluster, CLUSTER_UPGRADE).is_ok_and(|old| old.is_empty()) {
        return;
    }
    let Ok((_, upgrades)) = cluster.list::<ClusterUpgradeSpec>() else {
        return;
    };
    for u in upgrades.iter().filter(|u| !u.status.state.is_finished()) {
        Box::pin(step(state, u.clone())).await;
    }
    prune(cluster, &upgrades).await;
}

async fn step(state: &Arc<AppState>, mut u: ClusterUpgrade) {
    for _ in 0..STEPS_PER_TICK {
        let obs = match observe(&state.cluster, &u) {
            Ok(obs) => obs,
            Err(e) => {
                tracing::warn!(upgrade = %u.name, error = %e, "cannot observe the cluster upgrade");
                return;
            }
        };
        let action = upgrade::next(&u.spec, &u.status, &obs);
        let mut next = match &action {
            Action::Wait => return,
            Action::Update(s) | Action::Finish(s) => (**s).clone(),
            _ => {
                let result = Box::pin(act(state, &u, &action)).await;
                if let ActResult::Failed(e) = &result {
                    // 예약한 것은 틱마다 다시 해 본다: 같은 까닭은 한 번만 적는다.
                    if action == Action::Start && u.status.start_error.as_ref() == Some(e) {
                        return;
                    }
                    tracing::warn!(upgrade = %u.name, ?action, error = %e, "cluster upgrade action failed");
                } else {
                    tracing::info!(upgrade = %u.name, ?action, "cluster upgrade step");
                }
                let mut next = u.status.clone();
                upgrade::record(&mut next, &action, result, obs.now);
                next
            }
        };
        if next == u.status {
            return;
        }
        match save(&state.cluster, &u, &mut next).await {
            Some(revision) => {
                if let Action::Finish(s) = &action {
                    let detail = s.summary.clone().unwrap_or_default();
                    tracing::info!(upgrade = %u.name, %detail, "cluster upgrade finished");
                    state.audit.record(system_entry(
                        "cluster-upgrade.finish",
                        AuditTarget {
                            kind: "cluster-upgrades".into(),
                            key: u.name.clone(),
                        },
                        detail,
                    ));
                }
                u.status = next;
                u.revision = revision;
                // 시작할 때 계획(spec)이 바뀌었을 수 있다: 다음 틱에 다시 읽는다.
                if action == Action::Start {
                    return;
                }
            }
            None => return,
        }
    }
}

/// 상태를 저장한다. 그사이 사람의 표시(일시정지·중단·결정, 이어 가기)만 바뀌었으면 합쳐 다시 쓴다.
async fn save(
    cluster: &Cluster,
    u: &ClusterUpgrade,
    next: &mut ClusterUpgradeStatus,
) -> Option<u64> {
    let mut base = u.status.clone();
    let mut revision = u.revision;
    for _ in 0..5 {
        match cluster
            .update_status_checked::<ClusterUpgradeSpec>(u.id, revision, next)
            .await
        {
            Ok(r) => return Some(r),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {
                let Ok(Some(fresh)) = cluster.get::<ClusterUpgradeSpec>(u.id) else {
                    return None;
                };
                let f = &fresh.status;
                // 사람이 건드리는 칸을 뺀 나머지가 같아야 한다(이어 가기는 `paused` → `running`).
                let mut same = f.clone();
                same.pause_requested = base.pause_requested;
                same.abort_requested = base.abort_requested;
                same.decision = base.decision;
                if base.state == upgrade::UpgradeState::Paused
                    && f.state == upgrade::UpgradeState::Running
                {
                    same.state = base.state;
                }
                if same != base {
                    return None;
                }
                next.pause_requested |= f.pause_requested;
                next.abort_requested |= f.abort_requested;
                if next.decision.is_none() && base.decision.is_none() {
                    next.decision = f.decision;
                }
                if base.state == upgrade::UpgradeState::Paused
                    && f.state == upgrade::UpgradeState::Running
                    && next.state == upgrade::UpgradeState::Paused
                {
                    next.state = upgrade::UpgradeState::Running;
                }
                base = fresh.status;
                revision = fresh.revision;
            }
            Err(e) => {
                tracing::warn!(upgrade = %u.name, error = %e, "cannot store the cluster upgrade");
                return None;
            }
        }
    }
    None
}

fn task_seen(task: &Task) -> TaskSeen {
    match task.status.state {
        TaskState::Succeeded => TaskSeen::Succeeded,
        TaskState::Failed => TaskSeen::Failed(
            task.status
                .error
                .clone()
                .unwrap_or_else(|| "the task failed".into()),
        ),
        _ => TaskSeen::Running,
    }
}

fn observe(cluster: &Cluster, u: &ClusterUpgrade) -> Result<Observation, ClusterError> {
    let members = cluster.members();
    let leader = members.leader.map(|n| n.0);
    let nodes = cluster
        .list::<NodeSpec>()?
        .1
        .into_iter()
        .map(|n| {
            let seen = NodeSeen {
                online: n.status.online,
                maintenance: n.spec.maintenance,
                started_at: n.status.started_at,
                version: n.status.version.clone(),
                features: n.status.features.clone(),
                kernel_update: super::kernel_update(&n),
                reboot_required: (n.status.os_patches.as_ref()).is_some_and(|r| r.reboot_required),
            };
            (n.id, seen)
        })
        .collect();
    let mut tasks = BTreeMap::new();
    for x in &u.status.nodes {
        for t in x.task.iter().chain(&x.tasks) {
            if let Some(task) = cluster.get::<TaskSpec>(*t)? {
                tasks.insert(*t, task_seen(&task));
            }
        }
    }
    let running_vms = cluster
        .list::<VmSpec>()?
        .1
        .into_iter()
        .filter(|v| v.spec.power == PowerState::Running)
        .filter_map(|v| Some((v.id, v.spec.node?)))
        .collect();
    Ok(Observation {
        // 상태 기계의 시각은 유닉스 ms다(노드 `started_at`과 같은 단위).
        now: orbivisor_types::task::now_ms(),
        leader,
        quorum: leader.is_some(),
        nodes,
        tasks,
        running_vms,
    })
}

/// 이 노드에서 낸 끝나지 않은 Task(`op`가 맞는 것). 기록을 저장하기 전에 리더가 바뀌었으면 이미 낸 것을 쓴다(끝난 것을
/// 놓치면 한 번 더 낸다 — 비우기·꾸러미는 다시 해도 같다).
fn open_task(cluster: &Cluster, node: Uuid, op: impl Fn(&TaskOp) -> bool) -> Option<Uuid> {
    let (_, tasks) = cluster.list::<TaskSpec>().ok()?;
    tasks
        .into_iter()
        .filter(|t| t.spec.node == node && op(&t.spec.op) && !t.status.state.is_finished())
        .max_by_key(|t| t.id)
        .map(|t| t.id)
}

/// 노드에 꾸러미를 까는 Task
fn package_op(spec: &ClusterUpgradeSpec) -> TaskOp {
    if spec.packages == PackageStep::Os {
        return TaskOp::NodeOsPatch {
            scope: spec.os_scope.unwrap_or_default(),
        };
    }
    match spec.bundle {
        Some(bundle) => TaskOp::NodePackageInstall {
            bundle,
            accept_loss: spec.rollback.as_ref().is_some_and(|r| r.accept_loss),
            rollback: spec.rollback.is_some(),
        },
        None => TaskOp::NodeUpgrade,
    }
}

/// 예약할 때의 계획 `before`에는 멈춘다고 하지 않았는데 지금의 계획 `after`로는 멈추는 VM. 예약은 새벽에 저절로 시작하므로 그것을 승인한
/// 사람이 없다.
fn new_stops(before: &ClusterUpgradeSpec, after: &ClusterUpgradeSpec) -> Vec<Uuid> {
    let stops = |spec: &ClusterUpgradeSpec, vm: &Uuid| {
        let action = spec.vm_actions.get(vm);
        matches!(action, Some(VmAction::Cold | VmAction::Stay))
    };
    let vms = after.vm_actions.keys().copied();
    vms.filter(|vm| stops(after, vm) && !stops(before, vm))
        .collect()
}

/// 예약한 시각이 됐다: 지금 상태로 계획을 다시 세우고(그사이 노드·VM이 바뀌었을 수 있다) 막히는 것이 없으면 그 계획으로 시작한다.
async fn start(state: &AppState, u: &ClusterUpgrade) -> Result<ActResult, crate::error::ApiError> {
    let info = crate::cluster::cluster_info(state)?;
    crate::ca_rotation::refuse_during_rotation(&info.spec)?;
    let (plan, spec) = super::build_plan(state, &super::options_of(&u.spec), Some(u.id))?;
    if !plan.can_start {
        return Ok(ActResult::Failed(super::blocked_by(&plan)));
    }
    let name = |vm: Uuid| {
        let now = state.cluster.get::<VmSpec>(vm).ok().flatten();
        now.map_or_else(|| vm.to_string(), |v| v.name)
    };
    let new: Vec<String> = new_stops(&u.spec, &spec).into_iter().map(name).collect();
    if !new.is_empty() {
        return Ok(ActResult::Failed(format!(
            "not started: since it was scheduled, these VMs can no longer be moved without stopping: {}. Review the plan and start it again",
            new.join(", ")
        )));
    }
    let spec = ClusterUpgradeSpec {
        start_at: u.spec.start_at,
        allow_no_quorum_margin: u.spec.allow_no_quorum_margin,
        ..spec
    };
    if spec != u.spec {
        let labels = u.labels.clone();
        (state.cluster)
            .update_spec(u.id, Some(u.revision), labels, &spec)
            .await?;
    }
    let now = orbivisor_types::task::now_ms();
    Ok(ActResult::Started(
        ClusterUpgradeStatus::new(&spec, now, None).nodes,
    ))
}

async fn act(state: &AppState, u: &ClusterUpgrade, action: &Action) -> ActResult {
    let cluster = &state.cluster;
    let spec = &u.spec;
    let task = |r: Result<Task, crate::error::ApiError>| match r {
        Ok(t) => ActResult::Task(t.id),
        Err(e) => ActResult::Failed(e.message),
    };
    match action {
        Action::Start => match start(state, u).await {
            Ok(r) => r,
            Err(e) => ActResult::Failed(e.message),
        },
        Action::Maintenance { node, on } => {
            match crate::drain::set_maintenance_to(state, *node, *on).await {
                Ok(()) => ActResult::Done,
                Err(e) => ActResult::Failed(e.message),
            }
        }
        Action::Drain { node, .. } => {
            if let Some(t) = open_task(cluster, *node, |op| *op == TaskOp::NodeDrain) {
                return ActResult::Task(t);
            }
            task(create_task(cluster, TaskOp::NodeDrain, *node, *node).await)
        }
        Action::Packages { node } => {
            let op = package_op(spec);
            if let Some(t) = open_task(cluster, *node, |open| *open == op) {
                return ActResult::Task(t);
            }
            task(create_task(cluster, op, *node, *node).await)
        }
        Action::Restart { node, reboot, .. } => {
            if let Some(t) = open_task(cluster, *node, |op| {
                matches!(op, TaskOp::NodeRestart { .. })
            }) {
                return ActResult::Task(t);
            }
            task(
                create_task(
                    cluster,
                    TaskOp::NodeRestart { reboot: *reboot },
                    *node,
                    *node,
                )
                .await,
            )
        }
        Action::MoveBack { node, vms } => {
            let mut tasks = Vec::new();
            let mut errors = Vec::new();
            for vm in vms {
                match start_migration(state, *vm, *node, None, None, RuleCheck::Enforce).await {
                    Ok((t, _)) => tasks.push(t.id),
                    Err(e) => {
                        let name = cluster
                            .get::<VmSpec>(*vm)
                            .ok()
                            .flatten()
                            .map_or_else(|| vm.to_string(), |v| v.name);
                        errors.push(format!("{name}: {}", e.message));
                    }
                }
            }
            ActResult::Tasks(tasks, errors)
        }
        Action::Wait | Action::Update(_) | Action::Finish(_) => ActResult::Done,
    }
}

/// 끝난 업그레이드는 [`KEEP_FINISHED`]개만 남긴다(오래된 것부터 지운다).
async fn prune(cluster: &Cluster, upgrades: &[ClusterUpgrade]) {
    let mut finished: Vec<&ClusterUpgrade> = upgrades
        .iter()
        .filter(|u| u.status.state.is_finished())
        .collect();
    if finished.len() <= KEEP_FINISHED {
        return;
    }
    finished.sort_by_key(|u| std::cmp::Reverse(u.id));
    for u in finished.into_iter().skip(KEEP_FINISHED) {
        match cluster.delete::<ClusterUpgradeSpec>(u.id, None).await {
            Ok(_) | Err(ClusterError::Rejected(Rejection::NotFound { .. })) => {}
            Err(e) => {
                tracing::info!(upgrade = %u.name, error = %e, "cannot prune a finished cluster upgrade")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_os_step_makes_a_patch_task_with_its_scope() {
        let spec = |scope: serde_json::Value| {
            serde_json::from_value::<ClusterUpgradeSpec>(serde_json::json!({
                "packages": "os", "restart": "auto", "nodes": [], "os_scope": scope
            }))
            .unwrap()
        };
        let op = |scope| TaskOp::NodeOsPatch { scope };
        assert_eq!(
            package_op(&spec("all".into())),
            op(orbivisor_types::os_patch::OsPatchScope::All)
        );
        assert_eq!(
            package_op(&spec(serde_json::Value::Null)),
            op(orbivisor_types::os_patch::OsPatchScope::Security)
        );
    }

    /// 예약한 업그레이드는 예약할 때 보지 못한 멈추는 VM이 생기면 시작하지 않는다.
    #[test]
    fn a_scheduled_start_knows_which_stops_are_new() {
        let spec = |actions: serde_json::Value| {
            serde_json::from_value::<ClusterUpgradeSpec>(serde_json::json!({
                "packages": "os", "restart": "auto", "nodes": [], "vm_actions": actions
            }))
            .unwrap()
        };
        let [a, b, c] = [1, 2, 3].map(Uuid::from_u128);
        let action = |a: VmAction| serde_json::to_value(a).unwrap();
        let before = spec(serde_json::json!({ (a.to_string()): action(VmAction::Cold) }));
        let after = spec(serde_json::json!({
            (a.to_string()): action(VmAction::Stay),
            (b.to_string()): action(VmAction::Cold),
            (c.to_string()): action(VmAction::Stay),
        }));
        assert_eq!(new_stops(&before, &after), [b, c]);
        assert!(new_stops(&after, &before).is_empty());
    }

    /// 롤백에서 고른 것이 설치 Task까지 간다. 보통 업그레이드의 Task는 내려 깔지 못한다.
    #[test]
    fn the_install_task_says_whether_it_goes_back() {
        let bundle = Uuid::from_u128(9);
        let op = |rollback: serde_json::Value| {
            let mut spec = serde_json::json!({"packages": "file", "restart": "auto", "nodes": [], "bundle": bundle});
            if !rollback.is_null() {
                spec["rollback"] = rollback;
            }
            package_op(&serde_json::from_value(spec).unwrap())
        };
        let want = |rollback, accept_loss| TaskOp::NodePackageInstall {
            bundle,
            accept_loss,
            rollback,
        };
        assert_eq!(op(serde_json::Value::Null), want(false, false));
        assert_eq!(op(serde_json::json!({"features": []})), want(true, false));
        let accepted = serde_json::json!({"features": [], "accept_loss": true});
        assert_eq!(op(accepted), want(true, true));
    }
}
