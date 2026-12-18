//! 클러스터 사이 옮기기의 원본 쪽 공통 단계(계획 90-7 — 설계 §8.8·§8.9): 대상 예약 부르기(`renew`·`wait`·`commit`·
//! `abort`·상태), commit 응답이 모호할 때의 판정, 옮기기 표시(`VmStatus.fleet_move`) 쓰기, 확정 전 되돌림의 기록 쓰기,
//! 확정 뒤 원본 기록 지우기. 라이브 Task(`tasks/fleet_migrate.rs`)·꺼진 채 옮기기 Task(`tasks/fleet_move.rs`, 90-8)와
//! `resolve` 끝점이 함께 쓴다 — 노드 로컬 일(QEMU·디스크 파일)은 넣지 않는다.

use std::time::Duration;

use axum::http::Method;
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::fleet_move::{
    self as fm, CommitVerdict, FleetIncomingStatus, FleetMove, FleetMoveState,
};
use orbivisor_types::storage::VolumeSpec;
use orbivisor_types::vm::{Vm, VmPhase, VmSpec};
use serde_json::json;
use uuid::Uuid;

use crate::fleet_move::remote_json;
use crate::remote_client::RemoteClient;

/// 예약 임대를 늘리는 간격(임대 120초)
pub(crate) const RENEW_EVERY: Duration = Duration::from_secs(30);
/// commit이 모호할 때 상태를 다시 묻는 간격
const ASK_EVERY: Duration = Duration::from_secs(2);

/// 대상의 예약 경로 `/fleet/incoming/{vm}/{what}`
pub(crate) fn incoming_path(vm: Uuid, what: &str) -> String {
    format!("/fleet/incoming/{vm}/{what}")
}

/// 원격 답의 오류 글(`message (code)`)
fn answer_error(status: axum::http::StatusCode, body: &serde_json::Value) -> String {
    format!(
        "{} ({}, HTTP {status})",
        body["message"].as_str().unwrap_or_default(),
        body["code"].as_str().unwrap_or("error"),
    )
}

/// 예약 하나에 `POST …/{what} {task}`를 보낸다. 2xx가 아니면 오류 글.
pub(crate) async fn call(
    client: &RemoteClient,
    vm: Uuid,
    task: Uuid,
    what: &str,
) -> Result<(), String> {
    let body = json!({ "task": task });
    match remote_json(client, Method::POST, &incoming_path(vm, what), Some(&body)).await {
        Ok((s, _)) if s.is_success() => Ok(()),
        Ok((s, body)) => Err(answer_error(s, &body)),
        Err(e) => Err(e.to_string()),
    }
}

/// 예약의 지금 모습(`GET /fleet/incoming/{vm}`). 닿지 않거나 답이 이상하면 오류.
pub(crate) async fn status(client: &RemoteClient, vm: Uuid) -> Result<FleetIncomingStatus, String> {
    let path = format!("/fleet/incoming/{vm}");
    match remote_json(client, Method::GET, &path, None).await {
        Ok((s, body)) if s.is_success() => serde_json::from_value(body)
            .map_err(|e| format!("the remote cluster answered an invalid status: {e}")),
        Ok((s, body)) => Err(answer_error(s, &body)),
        Err(e) => Err(e.to_string()),
    }
}

/// 대상에 물어 확정됐는지 판정한다(설계 §8.9). 닿지 않으면 [`CommitVerdict::Unknown`].
pub(crate) async fn ask(client: &RemoteClient, vm: Uuid, task: Uuid) -> CommitVerdict {
    fm::commit_verdict(status(client, vm).await.ok().as_ref(), task)
}

/// 확정을 보냈을 수 있는 옮기기를 다시 뜬 원본이 판정한다(설계 §8.9 "S 워커 다시 뜸 규칙" — 라이브·꺼진 채 함께): 대상에
/// 묻고, 이 Task의 예약이 아직 있으면(`ready`·`preparing`) 되돌림을 먼저 보내 확정을 막는다(막지 못하면 다시 묻는다).
/// 원격을 모르거나 닿지 않으면 [`CommitVerdict::Unknown`].
pub(crate) async fn settle(client: Option<&RemoteClient>, vm: Uuid, task: Uuid) -> CommitVerdict {
    let Some(client) = client else {
        return CommitVerdict::Unknown;
    };
    let Ok(s) = status(client, vm).await else {
        return CommitVerdict::Unknown;
    };
    match fm::commit_verdict(Some(&s), task) {
        CommitVerdict::NotCommitted
            if matches!(
                s.phase,
                fm::FleetIncomingPhase::Ready | fm::FleetIncomingPhase::Preparing
            ) =>
        {
            match call(client, vm, task, "abort").await {
                Ok(()) => CommitVerdict::NotCommitted,
                Err(_) => ask(client, vm, task).await,
            }
        }
        v => v,
    }
}

/// 임대를 늘리는 뒤 일(버리면 멈춘다)
pub(crate) struct Renewer(tokio::task::JoinHandle<()>);

impl Renewer {
    pub(crate) fn spawn(client: RemoteClient, vm: Uuid, task: Uuid) -> Self {
        Self(tokio::spawn(async move {
            loop {
                tokio::time::sleep(RENEW_EVERY).await;
                if let Err(e) = call(&client, vm, task, "renew").await {
                    tracing::warn!(vm = %vm, error = %e, "cannot renew the fleet reservation");
                }
            }
        }))
    }
}

impl Drop for Renewer {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// commit 결과
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Commit {
    /// 대상이 확정했다 — VM은 대상 것이다.
    Done,
    /// 확정되지 않았음이 확실하다(4xx — 대상이 되돌렸거나 되돌리는 중·임대 끝, 또는 물어 보니 예약이 없음)
    Refused(String),
    /// `wait` 동안 끝내 모른다 — `in_doubt`
    Unknown(String),
}

/// 확정을 보낸다(설계 §8.9 7): 2xx면 확정, 4xx면 확정 안 됨. 닿지 않거나 5xx면(모호) `wait` 동안 `GET` 상태로 판정한다 —
/// 확정이면 [`Commit::Done`], 예약이 없거나 되돌리는 중이면 [`Commit::Refused`], 아직 이 Task의 예약이 `ready`면 commit이
/// 닿지 않은 것이라 commit을 다시 보낸다(같은 Task로 멱등).
pub(crate) async fn commit(client: &RemoteClient, vm: Uuid, task: Uuid, wait: Duration) -> Commit {
    let deadline = tokio::time::Instant::now() + wait;
    let body = json!({ "task": task });
    let mut send = true;
    loop {
        let last = if send {
            match remote_json(
                client,
                Method::POST,
                &incoming_path(vm, "commit"),
                Some(&body),
            )
            .await
            {
                Ok((s, _)) if s.is_success() => return Commit::Done,
                Ok((s, body)) if s.is_client_error() => {
                    return Commit::Refused(answer_error(s, &body));
                }
                Ok((s, body)) => answer_error(s, &body),
                Err(e) => e.to_string(),
            }
        } else {
            "the commit did not answer".to_string()
        };
        match status(client, vm).await {
            Ok(s) => match fm::commit_verdict(Some(&s), task) {
                CommitVerdict::Committed => return Commit::Done,
                CommitVerdict::NotCommitted
                    if matches!(
                        s.phase,
                        fm::FleetIncomingPhase::Absent | fm::FleetIncomingPhase::Aborting
                    ) =>
                {
                    return Commit::Refused(format!(
                        "the target cluster rolled the reservation back ({last})"
                    ));
                }
                // 이 Task의 예약이 아직 준비됨 — commit을 다시 보낸다.
                CommitVerdict::NotCommitted => send = true,
                CommitVerdict::Unknown => send = false,
            },
            Err(_) => send = false,
        }
        if tokio::time::Instant::now() >= deadline {
            return Commit::Unknown(last);
        }
        tokio::time::sleep(ASK_EVERY).await;
    }
}

/// VM `id`의 status를 바꾼다: 옮기기 표시가 `task`의 것일 때만(revision 확인 — reconciler의 상태 쓰기와 다투면 다시).
/// 바꾼 VM을 돌려준다(바뀐 것이 없으면 읽은 VM). 표시가 다른 Task의 것이거나 없으면 오류.
pub(crate) async fn write_mark(
    cluster: &Cluster,
    id: Uuid,
    task: Uuid,
    change: impl Fn(&mut orbivisor_types::vm::VmStatus),
) -> Result<Vm, String> {
    for _ in 0..20 {
        let vm = cluster
            .get::<VmSpec>(id)
            .map_err(|e| e.to_string())?
            .ok_or("the VM was deleted")?;
        if vm.status.fleet_move.as_ref().map(|m| m.task) != Some(task) {
            return Err(format!(
                "VM {:?} is not being moved by task {task}",
                vm.name
            ));
        }
        let mut status = vm.status.clone();
        change(&mut status);
        if status == vm.status {
            return Ok(vm);
        }
        match cluster
            .update_status_checked::<VmSpec>(id, vm.revision, &status)
            .await
        {
            Ok(revision) => {
                return Ok(Vm {
                    revision,
                    status,
                    ..vm
                });
            }
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("the VM record kept changing".into())
}

/// 옮기기 단계를 적는다(`target`이 있으면 대상 노드도)
pub(crate) async fn set_state(
    cluster: &Cluster,
    id: Uuid,
    task: Uuid,
    state: FleetMoveState,
    target: Option<Uuid>,
) -> Result<(), String> {
    write_mark(cluster, id, task, |s| {
        if let Some(m) = &mut s.fleet_move {
            m.state = state;
            if target.is_some() {
                m.target_node = target;
            }
        }
    })
    .await
    .map(drop)
}

/// 확정 전 되돌림의 기록 쓰기(설계 §8.9): 옮기기 표시를 지우고 `Migrating`이면 `Running`으로. 표시가 지워지면 원본 노드의
/// reconciler가 멈춘 원본(`postmigrate`)을 이어서 실행한다(Task가 먼저 이어서 실행했으면 할 일이 없다). 이미 지워졌으면
/// 할 일이 없다.
pub(crate) async fn release(cluster: &Cluster, id: Uuid, task: Uuid) -> Result<(), String> {
    match write_mark(cluster, id, task, |s| {
        s.fleet_move = None;
        if s.phase == VmPhase::Migrating {
            s.phase = VmPhase::Running;
        }
    })
    .await
    {
        Ok(_) => Ok(()),
        Err(e) => match cluster.get::<VmSpec>(id) {
            Ok(Some(vm)) if vm.status.fleet_move.as_ref().map(|m| m.task) != Some(task) => Ok(()),
            Ok(None) => Ok(()),
            _ => Err(e),
        },
    }
}

/// 확정 뒤 원본 클러스터의 기록을 지운다(설계 §8.8 — VM 지우기 Task를 쓰지 않는다: 그것은 디스크를 지운다): 디스크의 볼륨
/// 기록 뒤 VM 기록(IPAM이 함께 풀린다). 이미 없으면 건너뛴다(멱등). 디스크 파일은 지우지 않는다 — 복사한 원본은 원본 노드의
/// 기록 파일(`source`)대로 그 노드가 지우고, 같은 저장소 모드 이미지는 대상이 쓴다. 볼륨 기록을 먼저 지운다: VM 기록이
/// 먼저 사라지면 그 사이 노드 정리가 이 노드에 아직 기록된 볼륨을 진짜 디스크로 보고 기록 파일만 잊어 복사한 원본
/// 이미지가 영영 남았다(VM이 있는 동안은 표시의 Task가 기록을 붙든다). 도중에 멈춰도 다시 부르면 남은 VM 기록을 지운다.
pub(crate) async fn remove_records(cluster: &Cluster, vm: &Vm) -> Result<(), String> {
    let gone = |e: &ClusterError| matches!(e, ClusterError::Rejected(Rejection::NotFound { .. }));
    let volumes: Vec<_> = vm
        .spec
        .disks
        .iter()
        .filter_map(|d| cluster.get_by_name::<VolumeSpec>(&d.volume).ok().flatten())
        .collect();
    for v in volumes {
        match cluster.delete::<VolumeSpec>(v.id, None).await {
            Err(e) if !gone(&e) => {
                return Err(format!(
                    "cannot remove the record of volume {:?}: {e}",
                    v.name
                ));
            }
            _ => {}
        }
    }
    match cluster.delete::<VmSpec>(vm.id, None).await {
        Err(e) if !gone(&e) => return Err(format!("cannot remove the moved VM record: {e}")),
        _ => {}
    }
    Ok(())
}

/// 표시의 단계가 확정을 보냈을 수 있는 단계인지(`committing`·`finalizing`·`in_doubt`) — 이 뒤로는 대상에 확정이 아님을
/// 확인한 뒤에만 원본을 다시 돌린다(설계 §8.9).
pub(crate) fn maybe_committed(mark: &FleetMove) -> bool {
    matches!(
        mark.state,
        FleetMoveState::Committing | FleetMoveState::Finalizing | FleetMoveState::InDoubt
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_after_the_commit_was_sent() {
        let mark = |state| FleetMove {
            remote: "b".into(),
            cluster: "b".into(),
            task: Uuid::nil(),
            state,
            target_node: None,
            started_at: 0,
        };
        use FleetMoveState::*;
        for (state, want) in [
            (Reserving, false),
            (Copying, false),
            (Migrating, false),
            (Committing, true),
            (Finalizing, true),
            (InDoubt, true),
        ] {
            assert_eq!(maybe_committed(&mark(state)), want, "{state:?}");
        }
        assert_eq!(
            incoming_path(Uuid::nil(), "commit"),
            format!("/fleet/incoming/{}/commit", Uuid::nil())
        );
    }
}
