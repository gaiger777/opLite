//! 임시 스냅샷에서 복제(계획 157): 원본이 켜져 있든 꺼져 있든 전원은 그대로 두고, 스냅샷(메모리 없음)을 찍고 거기서 복제한
//! 뒤 스냅샷을 지운다.
//!
//! 스냅샷을 만들기 전에 그 id를 Task 레이블에 적는다. 그래서 어디서 끊겨도 [`settle`](실패·orbivisord 다시 시작)과
//! [`settle_every`](노드가 죽은 사이 리더가 실패로 끝낸 Task)가 스냅샷을 치운다.

use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex};

use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_types::node::NodeSpec;
use orbivisor_types::resource::Resource;
use orbivisor_types::snapshot::{Snapshot, SnapshotPhase, SnapshotSpec};
use orbivisor_types::task::{CLONE_SNAPSHOT_LABEL, Task, TaskOp, TaskSpec};
use orbivisor_types::vm::{Vm, VmSpec};
use uuid::Uuid;

use super::snapshot::{self, check_settled, get_snapshot, get_vm};
use super::{Ctx, create_task};

/// 이 프로세스에서 도는 Task. 리더가 밖에서 실패로 끝내도 도는 동안에는 [`settle_every`]가 건드리지 않는다.
static RUNNING: LazyLock<Mutex<HashSet<Uuid>>> = LazyLock::new(Default::default);

struct Running(Uuid);

impl Running {
    fn new(task: Uuid) -> Self {
        RUNNING.lock().unwrap().insert(task);
        Self(task)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.lock().unwrap().remove(&self.0);
    }
}

/// 임시 스냅샷을 찍고 `copy`(스냅샷에서 복제하는 본문)를 한 뒤 스냅샷을 지운다. 실패하면 부르는 쪽의 정리가 [`settle`]을
/// 부른다.
pub(super) async fn run<F, Fut>(ctx: &Ctx, task: &Task, copy: F) -> Result<Option<String>, String>
where
    F: FnOnce(Option<Uuid>) -> Fut,
    Fut: Future<Output = Result<Option<String>, String>>,
{
    let _running = Running::new(task.id);
    let vm = get_vm(ctx, task.spec.target)?;
    check_settled(&vm)?;
    let id = Uuid::now_v7();
    label(ctx, task.id, Some(id)).await?;
    let mut snapshot: Snapshot = Resource::new(
        id.to_string(),
        SnapshotSpec {
            vm: vm.id,
            name: format!("clone-{}", &id.simple().to_string()[20..]),
            parent: vm.status.snapshot,
            memory: false,
            description: String::new(),
            scheduled: false,
            vm_spec: vm.spec.clone(),
            hardware: None,
        },
    );
    snapshot.id = id;
    ctx.cluster
        .create(&snapshot)
        .await
        .map_err(|e| format!("cannot create the temporary snapshot: {e}"))?;
    let mut warnings: Vec<String> = snapshot::create(ctx, vm.id, id, false)
        .await?
        .into_iter()
        .collect();
    warnings.extend(copy(Some(id)).await?);
    // 새 VM은 다 만들었다: 스냅샷을 못 지웠다고 실패로 끝내지 않는다([`settle_every`]가 한 번 더 지운다).
    let removed = match snapshot::delete(ctx, vm.id, id, true).await {
        Ok(()) => label(ctx, task.id, None).await,
        Err(e) => Err(e),
    };
    if let Err(e) = removed {
        warnings.push(format!("cannot remove the temporary snapshot: {e}"));
    }
    Ok((!warnings.is_empty()).then(|| warnings.join("; ")))
}

/// Task `id`에 임시 스냅샷을 적거나(`Some`) 지운다. 다른 쓰기와 겹치면 다시 읽어 붙인다. Task가 없으면 할 일이 없다.
async fn label(ctx: &Ctx, id: Uuid, snapshot: Option<Uuid>) -> Result<(), String> {
    loop {
        let Some(task) = ctx.cluster.get::<TaskSpec>(id).map_err(|e| e.to_string())? else {
            return Ok(());
        };
        let mut labels = task.labels.clone();
        match snapshot {
            Some(s) => labels.insert(CLONE_SNAPSHOT_LABEL.into(), s.to_string()),
            None => labels.remove(CLONE_SNAPSHOT_LABEL),
        };
        if labels == task.labels {
            return Ok(());
        }
        match ctx
            .cluster
            .update_spec(id, Some(task.revision), labels, &task.spec)
            .await
        {
            Ok(_) => return Ok(()),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {}
            Err(e) => return Err(format!("cannot record the temporary snapshot: {e}")),
        }
    }
}

/// Task가 적어 둔 임시 스냅샷
pub(crate) fn left_snapshot(task: &Task) -> Option<Uuid> {
    task.labels.get(CLONE_SNAPSHOT_LABEL)?.parse().ok()
}

/// 실패했거나 끊긴 Task `id`의 임시 스냅샷을 지운다. 못 지우면 레이블을 남겨 [`settle_every`]가 다시 본다. 원본의 줄 안에서
/// 부른다.
pub(super) async fn settle(ctx: &Ctx, id: Uuid) {
    let Ok(Some(task)) = ctx.cluster.get::<TaskSpec>(id) else {
        return;
    };
    let Some(id) = left_snapshot(&task) else {
        return;
    };
    let removed = match get_snapshot(ctx, id) {
        Ok(None) => Ok(()),
        Ok(Some(s)) if s.status.phase == SnapshotPhase::Pending => snapshot::discard(ctx, &s).await,
        // VM이 그새 다른 노드로 갔으면(HA) 거기서 지워야 한다: [`settle_every`]가 그 노드에 Task를 만든다.
        Ok(Some(_)) => match get_vm(ctx, task.spec.target) {
            Ok(vm) if home(ctx, &vm) != ctx.config.node => return,
            Ok(vm) => snapshot::delete(ctx, vm.id, id, true).await,
            Err(e) => Err(e),
        },
        Err(e) => Err(e),
    };
    let done = match removed {
        Ok(()) => label(ctx, task.id, None).await,
        Err(e) => Err(e),
    };
    if let Err(e) = done {
        tracing::warn!(vm = %task.spec.target, snapshot = %id, error = %e, "cannot remove the temporary snapshot of a failed clone");
    }
}

/// 스냅샷을 지울 노드: VM이 있는 노드
fn home(ctx: &Ctx, vm: &Vm) -> Uuid {
    crate::snapshots::vm_placement(&ctx.cluster, Some(ctx.config.node), vm)
        .unwrap_or(ctx.config.node)
}

/// 끝난 Task가 남긴 임시 스냅샷을 시작할 때와 `orphan_retry`마다 치운다(노드가 죽은 사이 리더가 실패로 끝낸 Task, 지우지
/// 못한 스냅샷). 원본의 줄에 선 지우기 Task로 한 번 지운다 — 그것도 실패하면 사용자에게 보이는 스냅샷과 실패한 Task로 남는다.
/// 복구 보류 중에는 옛 상태로 가리지 않는다.
pub(super) async fn settle_every(ctx: Arc<Ctx>) {
    loop {
        if !crate::restore_hold::active(&ctx.cluster)
            && let Err(e) = settle_finished(&ctx).await
        {
            tracing::warn!(error = %e, "cannot settle interrupted clones");
        }
        tokio::time::sleep(ctx.config.orphan_retry).await;
    }
}

async fn settle_finished(ctx: &Ctx) -> Result<(), String> {
    let (_, tasks) = ctx.cluster.list::<TaskSpec>().map_err(|e| e.to_string())?;
    let nodes = ctx.cluster.list::<NodeSpec>().map_err(|e| e.to_string())?.1;
    for task in &tasks {
        let Some(id) = left_snapshot(task) else {
            continue;
        };
        let vm = ctx
            .cluster
            .get::<VmSpec>(task.spec.target)
            .map_err(|e| e.to_string())?;
        let home = vm.as_ref().map(|vm| home(ctx, vm));
        // 복제하던 노드가 치운다. 클러스터에서 빠졌으면 VM이 있는 노드가 한다.
        let keeper = nodes
            .iter()
            .any(|n| n.id == task.spec.node)
            .then_some(task.spec.node)
            .or(home);
        if keeper != Some(ctx.config.node)
            || !task.status.state.is_finished()
            || !task.spec.op.needs_clone_snapshot()
            || RUNNING.lock().unwrap().contains(&task.id)
            || tasks
                .iter()
                .any(|t| t.spec.target == task.spec.target && !t.status.state.is_finished())
        {
            continue;
        }
        match get_snapshot(ctx, id)? {
            Some(s) if s.status.phase == SnapshotPhase::Pending => {
                snapshot::discard(ctx, &s).await?;
            }
            Some(_) => {
                let op = TaskOp::SnapshotDelete {
                    snapshot: id,
                    scheduled: false,
                };
                let node = home.unwrap_or(ctx.config.node);
                create_task(&ctx.cluster, op, task.spec.target, node)
                    .await
                    .map_err(|e| e.message)?;
            }
            None => {}
        }
        label(ctx, task.id, None).await?;
    }
    Ok(())
}
