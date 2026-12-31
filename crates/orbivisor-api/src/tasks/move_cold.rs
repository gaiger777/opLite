//! 꺼서 옮기기 Task `vm-move-cold`(계획 94-5 — 설계 §9). GPU VM처럼 라이브로 옮길 수 없는 VM을 옮긴다. API가 검사한
//! 뒤 만든다(공유 디스크만 — 노드만 바꾼다).
//!
//! 1. 켜진 VM이면 끄고(ACPI, 듣지 않으면 reconciler가 강제로 끈다) 꺼지기를 기다린다.
//! 2. 대상 노드 조건(켤 때와 같다 — GPU 자리·노드 그룹·아끼기)과 hard 배치 규칙을 다시 본다. 안 되면 원래 노드에서 다시 켠다.
//! 3. `spec.node`를 대상으로 바꾸고 (켜져 있었으면) 켠다. 대상 노드의 reconciler가 켠다.
//! 4. 대상에서 켜지 못하면(오류·시간 넘김) 원래 노드로 되돌려 다시 켜고 실패한다.

use std::time::Duration;

use orbivisor_cluster::ClusterError;
use orbivisor_types::task::Task;
use orbivisor_types::vm::PowerState;
use uuid::Uuid;

use super::snapshot::{get_vm, is_down};
use super::{Ctx, started, wait_vm};
use crate::scheduler::Inventory;

/// 꺼지기를 기다리는 한도(ACPI가 듣지 않으면 reconciler가 그 전에 강제로 끈다)
const STOP_WAIT: Duration = Duration::from_secs(15 * 60);
/// 대상에서 켜지기를 기다리는 한도
const START_WAIT: Duration = Duration::from_secs(5 * 60);

/// VM `id`의 노드와 원하는 전원을 쓴다(reconciler의 쓰기와 부딪치면 다시 읽어 쓴다).
async fn place(ctx: &Ctx, id: Uuid, node: Option<Uuid>, power: PowerState) -> Result<(), String> {
    loop {
        let vm = get_vm(ctx, id)?;
        if vm.spec.node == node && vm.spec.power == power {
            return Ok(());
        }
        let mut spec = vm.spec.clone();
        spec.node = node;
        spec.power = power;
        match ctx
            .cluster
            .update_spec(id, Some(vm.revision), vm.labels.clone(), &spec)
            .await
        {
            Ok(_) => return Ok(()),
            Err(ClusterError::Rejected(_)) => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
}

fn node_name(ctx: &Ctx, id: Option<Uuid>) -> String {
    let Some(id) = id else {
        return "-".into();
    };
    ctx.cluster
        .get::<orbivisor_types::node::NodeSpec>(id)
        .ok()
        .flatten()
        .map_or_else(|| id.to_string(), |n| n.name)
}

/// 꺼서 옮기기(모듈 설명)
pub(super) async fn run(ctx: &Ctx, task: &Task, target: Uuid) -> Result<(), String> {
    let id = task.spec.target;
    let vm = get_vm(ctx, id)?;
    let source = vm.spec.node;
    if source == Some(target) {
        return Ok(());
    }
    let running = vm.spec.power == PowerState::Running;
    // 1. 끔
    if running {
        place(ctx, id, source, PowerState::Stopped).await?;
        let down = tokio::time::timeout(
            STOP_WAIT,
            wait_vm(ctx, id, |vm| {
                if vm.spec.power == PowerState::Running {
                    return Some(Err(format!("VM {:?} was started again", vm.name)));
                }
                is_down(vm).then_some(Ok(()))
            }),
        )
        .await
        .map_err(|_| format!("VM {:?} did not stop in time", vm.name))?;
        down?;
    }
    let to = node_name(ctx, Some(target));
    let from = node_name(ctx, source);
    // 2. 대상 노드 조건을 다시 본다(끈 뒤 — 이 VM의 GPU는 풀렸다).
    let vm = get_vm(ctx, id)?;
    let fits = Inventory::load(&ctx.cluster)
        .map_err(|e| e.to_string())
        .and_then(|inv| crate::vms::cold_move_fits(&vm, &inv, target).map_err(|e| e.message));
    if let Err(e) = fits {
        if running {
            place(ctx, id, source, PowerState::Running).await?;
        }
        return Err(format!(
            "{e}; {} it on node {from:?}",
            if running { "started" } else { "left" }
        ));
    }
    // 3. 노드를 바꾸고 켠다.
    let power = if running {
        PowerState::Running
    } else {
        PowerState::Stopped
    };
    place(ctx, id, Some(target), power).await?;
    if !running {
        return Ok(());
    }
    let result = tokio::time::timeout(START_WAIT, wait_vm(ctx, id, started()))
        .await
        .unwrap_or_else(|_| Err("it did not start in time".into()));
    let Err(e) = result else {
        return Ok(());
    };
    // 4. 원래 노드에서 다시 켠다(그 노드의 reconciler가 켠다). 신뢰를 잃은 노드면 거기서 신뢰된 노드를 기다린다(계획 205).
    tracing::warn!(vm = %vm.name, node = %to, error = %e, "cold move: cannot start the VM on the target node; starting it again on its node");
    place(ctx, id, source, PowerState::Running).await?;
    Err(format!(
        "VM {:?} failed to start on node {to:?}: {e}; starting it again on node {from:?}",
        vm.name
    ))
}
