//! 복구 보류(계획 143-3). `orbivisord restore-state`로 되살린 클러스터는 `ClusterSpec.restore_hold`를 켠 채 시작한다. 백업은 최대
//! 하루 옛 상태라 그 뒤 옮기거나 지운 VM의 자리가 틀릴 수 있다 — 되살린 리더가 바로 VM을 켜거나 옮기면 한 디스크를 두 노드에서
//! 돌릴 수 있다. 그래서 보류 중에는 HA 다시 켜기·자동 시작(노드가 원하는 상태대로 켜기)·자동 배치/균형·전원 관리·예약 작업(VM
//! 백업·스냅숏 일정·상태 백업·복제·복구 시험·DR 실행)·클러스터 업그레이드·VMware 이전·지우는 정리·두 노드 넘겨받기를 하지
//! 않는다. 되살린 백업에 있던 끝나지 않은 Task는 돌리지 않고 실패로 끝낸다(옛 디스크 기준의 되돌리기·지우기·옮기기). 루트
//! `cluster.admin`이 손으로 켜는 VM은 켠다(`started`에 적는다) — 다른 사용자의 켜기는 409 `restore_hold`. 관리자가
//! 확인하면(`POST /cluster/restore-confirm`, 감사) 지운다. 리더는 보류를 처음 볼 때 감사 `cluster.restore`를 남긴다.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::authz::Action;
use orbivisor_types::authz::Privilege;
use orbivisor_types::cluster::{ClusterSpec, RestoreHold};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::resource::ResourceSpec;
use orbivisor_types::task::{TaskSpec, TaskState, TaskStatus};
use orbivisor_types::vm::{PowerState, VmSpec};
use uuid::Uuid;

use crate::audit::{AuditNote, system_entry};
use crate::auth::Principal;
use crate::error::ApiError;
use crate::state::AppState;

/// 보류 중인지. 읽지 못하면 보류로 본다(움직이지 않는 쪽이 안전하다).
pub fn active(cluster: &Cluster) -> bool {
    cluster.restore_hold().map_or(true, |h| h.is_some())
}

/// 보류를 고쳐 쓴다(그사이 바뀌었으면 다시 읽어 다시). `f`가 거짓을 돌려주면 쓰지 않는다. 쓴 뒤의 보류를 돌려준다.
async fn modify(
    cluster: &Cluster,
    f: impl Fn(&mut Option<RestoreHold>) -> bool,
) -> Result<Option<RestoreHold>, ClusterError> {
    for _ in 0..10 {
        let Some(info) = cluster.list::<ClusterSpec>()?.1.into_iter().next() else {
            return Ok(None);
        };
        let mut spec = info.spec.clone();
        if !f(&mut spec.restore_hold) {
            return Ok(spec.restore_hold);
        }
        match cluster
            .update_spec(info.id, Some(info.revision), info.labels.clone(), &spec)
            .await
        {
            Ok(_) => return Ok(spec.restore_hold),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {}
            Err(e) => return Err(e),
        }
    }
    Err(ClusterError::Raft(
        "the cluster record kept changing".into(),
    ))
}

/// 리더의 회차마다(백업 작업 스케줄러): 보류 중인지 돌려준다. 보류 중이면 되살린 Task를 실패로 끝내고([`fail_restored_tasks`]),
/// 처음 보면 감사 `cluster.restore`를 남긴다. 감사를 먼저 남기고 표시를 쓴다 — 표시를 쓰지 못하면 다음 회차에 다시 남긴다(감사를
/// 잃지 않는다, 두 번 남을 수는 있다 — 설명에 파일·때가 있어 같은 복구인 줄 안다).
pub(crate) async fn leader_tick(state: &AppState) -> bool {
    let cluster = &state.cluster;
    match cluster.restore_hold() {
        Ok(None) => false,
        Ok(Some(hold)) => {
            let _ = fail_restored_tasks(cluster, &hold).await;
            if !hold.audited {
                let name = cluster
                    .list::<ClusterSpec>()
                    .ok()
                    .and_then(|(_, l)| l.into_iter().next())
                    .map(|c| c.shown_name().to_string())
                    .unwrap_or_default();
                state.audit.record(system_entry(
                    "cluster.restore",
                    AuditTarget {
                        kind: "cluster".into(),
                        key: name,
                    },
                    describe(&hold),
                ));
                let written = modify(cluster, |h| match h {
                    Some(h) if !h.audited => {
                        h.audited = true;
                        true
                    }
                    _ => false,
                })
                .await;
                if let Err(e) = written {
                    tracing::warn!(error = %e, "cannot mark the restore as audited; will record it again");
                }
            }
            true
        }
        Err(_) => true,
    }
}

/// 되살린 Task를 실패로 끝낼 때의 까닭
pub const RESTORED_TASK: &str = "not run: the cluster was restored from a state backup and this task \
     is from before the restore (its disks and placement may have changed since); start it again if it is still needed";

/// Task가 되살린 백업에서 왔는지: id(UUIDv7)의 만든 때가 복구한 때보다 앞선다. 때가 없는 id도 옛 것으로 본다.
pub(crate) fn from_backup(hold: &RestoreHold, task: Uuid) -> bool {
    task.get_timestamp()
        .is_none_or(|t| t.to_unix().0 < hold.restored_at)
}

/// 실행기가 이 Task를 시작하면 안 되는지(보류 중 되살린 Task). 보류를 읽지 못하면 시작한다 — 되살린 Task는 리더가 어차피 실패로
/// 끝내고, 읽기 실패로 새 Task가 멈춰 있지 않게 한다.
pub(crate) fn holds_task(cluster: &Cluster, task: Uuid) -> bool {
    matches!(cluster.restore_hold(), Ok(Some(h)) if from_backup(&h, task))
}

/// 끝나지 않은 되살린 Task를 실패로 적는다(상태만 — 실행하지 않고 실패 정리도 하지 않는다: 정리는 옛 상태를 믿고 볼륨·스냅샷을
/// 지운다). 그사이 바뀌었으면 다음 회차에 다시 본다. 모두 끝냈으면 참이다.
async fn fail_restored_tasks(cluster: &Cluster, hold: &RestoreHold) -> bool {
    let Ok((_, tasks)) = cluster.list::<TaskSpec>() else {
        return false;
    };
    let mut done = true;
    for t in tasks
        .iter()
        .filter(|t| !t.status.state.is_finished() && from_backup(hold, t.id))
    {
        let status = TaskStatus::finished(
            TaskState::Failed,
            Some(RESTORED_TASK.into()),
            Some(&t.status),
        );
        match cluster
            .update_status_checked::<TaskSpec>(t.id, t.revision, &status)
            .await
        {
            Ok(_) => {
                tracing::warn!(task = %t.id, "restore hold: ended a task from before the restore")
            }
            Err(e) => {
                tracing::info!(task = %t.id, error = %e, "restore hold: cannot end a restored task yet");
                done = false;
            }
        }
    }
    done
}

fn describe(h: &RestoreHold) -> String {
    format!(
        "restored from {} (made at {}, restored at {}){}",
        h.file,
        h.created_at,
        h.restored_at,
        h.as_node
            .as_deref()
            .map(|n| format!(", this machine took over node {n}"))
            .unwrap_or_default()
    )
}

/// 보류 중 손으로 켜기: 루트 `cluster.admin`만 켠다(백업 뒤 다른 노드로 옮겨 도는 VM일 수 있다 — 켜면 한 디스크를 두 노드에서
/// 돌린다). 보류가 아니면 `Ok(false)`, 관리자면 `Ok(true)`(켠 뒤 [`allow_start`]로 적는다), 아니면 409 `restore_hold`.
pub(crate) fn check_start(state: &AppState, principal: &Principal) -> Result<bool, ApiError> {
    if !active(&state.cluster) {
        return Ok(false);
    }
    if state
        .authz
        .require_root(principal, Privilege::ClusterAdmin)
        .is_ok()
    {
        return Ok(true);
    }
    Err(ApiError::conflict(
        "restore_hold",
        "the cluster was restored from a state backup and is in restore hold; \
         only a cluster admin can start VMs until the restore is confirmed",
    ))
}

/// 보류 중 관리자가 손으로 켠 VM을 적는다(노드가 그 VM은 켠다). 켜기를 쓴 뒤에 부른다. 보류가 아니면 아무것도 하지 않는다.
/// 다른 노드에서 도는 것으로 적힌 VM(`running_on`)은 적지 않고 409 `vm_running_elsewhere` — 같은 기록을 리비전을 걸어 고치므로 노드가
/// 적는 것과 둘 중 하나만 된다.
pub(crate) async fn allow_start(cluster: &Cluster, vm: Uuid) -> Result<(), ApiError> {
    let hold = modify(cluster, |h| match h {
        Some(h) if !h.started.contains(&vm) && !h.running_on.contains_key(&vm) => {
            h.started.push(vm);
            true
        }
        _ => false,
    })
    .await?;
    match hold {
        Some(h) if !h.started.contains(&vm) => match h.running_on.get(&vm) {
            Some(node) => Err(running_elsewhere(cluster, *node)),
            None => Ok(()),
        },
        _ => Ok(()),
    }
}

/// 보류 중 다른 노드에서 도는 것으로 적힌 VM이면 409 `vm_running_elsewhere`(켜기를 쓰기 전에 부른다 — 마지막 판단은
/// [`allow_start`]).
pub(crate) fn check_not_running_elsewhere(cluster: &Cluster, vm: Uuid) -> Result<(), ApiError> {
    match cluster.restore_hold() {
        Ok(Some(h)) => match h.running_on.get(&vm) {
            Some(node) => Err(running_elsewhere(cluster, *node)),
            None => Ok(()),
        },
        _ => Ok(()),
    }
}

fn running_elsewhere(cluster: &Cluster, node: Uuid) -> ApiError {
    let name = cluster
        .get::<NodeSpec>(node)
        .ok()
        .flatten()
        .map_or_else(|| node.to_string(), |n| n.name);
    ApiError::conflict(
        "vm_running_elsewhere",
        format!(
            "this VM runs on node {name} (found there after the restore); do not start it again — \
             confirming the restore assigns it to {name}"
        ),
    )
}

/// 확인할 때 `running_on`의 VM을 실제로 도는 노드에 켜진 채 배정한다(옛 기록대로 두면 배정된 노드가 켜 한 디스크를 두 노드에서
/// 돌리고, 원하는 상태가 꺼짐이면 도는 노드가 끈다). 지운 VM과 없는 노드는 건너뛴다(노드는 VM이 더는 돌지 않으면 제 항목을
/// 지운다). 옮긴 "VM→노드" 이름을 돌려준다(감사).
async fn assign_running(cluster: &Cluster, hold: &RestoreHold) -> Result<Vec<String>, ApiError> {
    let mut moved = Vec::new();
    for (vm, node) in &hold.running_on {
        let Some(node_name) = cluster.get::<NodeSpec>(*node)?.map(|n| n.name) else {
            tracing::warn!(vm = %vm, node = %node, "restore confirm: the node a VM ran on is gone; not assigning it");
            continue;
        };
        let mut done = false;
        for _ in 0..10 {
            let Some(current) = cluster.get::<VmSpec>(*vm)? else {
                done = true;
                break;
            };
            if current.spec.node == Some(*node) && current.spec.power == PowerState::Running {
                done = true;
                break;
            }
            let mut spec = current.spec.clone();
            spec.node = Some(*node);
            spec.power = PowerState::Running;
            match cluster
                .update_spec(*vm, Some(current.revision), current.labels.clone(), &spec)
                .await
            {
                Ok(_) => {
                    tracing::warn!(vm = %current.name, node = %node_name, "restore confirm: assigned the VM to the node it runs on");
                    moved.push(format!("{}→{node_name}", current.name));
                    done = true;
                    break;
                }
                Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {}
                Err(e) => return Err(e.into()),
            }
        }
        if !done {
            return Err(ApiError::conflict(
                "restore_busy",
                "a VM found running on another node kept changing; try again",
            ));
        }
    }
    Ok(moved)
}

/// 복구 보류를 푼다: 관리자가 VM의 실제 자리를 확인했다. 그 뒤 HA·자동 시작·배치·예약 작업이 다시 돈다. 보류가 아니면 409
/// `not_in_restore_hold`.
#[utoipa::path(post, path = "/cluster/restore-confirm", tag = "cluster",
    responses((status = 204, description = "The restore hold is lifted"), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn confirm_restore(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
) -> Result<StatusCode, ApiError> {
    state.authorize(&principal, Action::Write, ClusterSpec::KIND)?;
    let Some(hold) = state.cluster.restore_hold()? else {
        return Err(ApiError::conflict(
            "not_in_restore_hold",
            "the cluster is not in restore hold",
        ));
    };
    // 확인 전에 리더 회차가 아직 돌지 않았어도 되살린 Task가 확인 뒤 돌지 않게 먼저 끝낸다.
    if !fail_restored_tasks(&state.cluster, &hold).await {
        return Err(ApiError::conflict(
            "restore_tasks_busy",
            "cannot end the tasks restored from the backup yet; try again",
        ));
    }
    // 백업 뒤 옮겨 다른 노드에서 도는 VM은 그 노드에 배정한다(보류를 지우기 전에 — 지운 뒤에는 옛 노드가 켠다). 그사이 노드가
    // 새로 적었으면 지우지 않고 다시 배정한다: 배정한 목록과 같을 때만 보류를 지운다.
    let mut hold = hold;
    let mut moved = Vec::new();
    let mut lifted = false;
    for _ in 0..5 {
        moved.extend(assign_running(&state.cluster, &hold).await?);
        let expected = hold.running_on.clone();
        let left = modify(&state.cluster, |h| match h {
            Some(now) if now.running_on == expected => h.take().is_some(),
            _ => false,
        })
        .await?;
        match left {
            None => {
                lifted = true;
                break;
            }
            Some(now) => hold = now,
        }
    }
    if !lifted {
        return Err(ApiError::conflict(
            "restore_busy",
            "nodes keep recording VMs that run elsewhere; try again",
        ));
    }
    let moved = if moved.is_empty() {
        String::new()
    } else {
        format!(
            "; assigned {} VM(s) to the node they run on: {}",
            moved.len(),
            moved.join(", ")
        )
    };
    audit.detail(format!("restore-confirm: {}{moved}", describe(&hold)));
    Ok(StatusCode::NO_CONTENT)
}
