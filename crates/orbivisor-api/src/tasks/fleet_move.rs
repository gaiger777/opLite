//! 꺼진 채 클러스터 사이 옮기기 Task `vm-fleet-move`(계획 90-8 — 설계 §9). 원본 노드 S(디스크가 있는 노드)에서 돈다.
//! API가 VM에 옮기기 표시(`fleet_move`, `reserving`)를 쓰고 만든다.
//!
//! 1. (`shutdown`이면) VM이 꺼지기를 기다린다.
//! 2. **예약**: 대상 클러스터에 `POST /fleet/incoming`(라이브와 같은 예약 — CPU를 싣지 않아 QEMU·CPU·가속기 검사 없음,
//!    `power: stopped`, `new_ips`). 거절이면 `remote_rejected`. 임대는 30초마다 늘린다.
//! 3. **디스크**: 복사 모드 디스크마다 통로 채널 `nbd:<i>`(대상 노드의 쓰기 `qemu-nbd`)에 `qemu-img convert -n
//!    --target-is-zero`([`Storage::write_to_nbd`](orbivisor_driver::Storage::write_to_nbd)). 같은 저장소 모드는 복사 없음.
//! 4. **펌웨어**: UEFI 변수·TPM 상태를 `file:uefi-vars`·`file:tpm`으로 보낸다(대상이 템플릿 크기가 다른 변수는 버리고 경고).
//! 5. **확정**: `state: committing`을 쓴 뒤 `POST …/commit`. 4xx면 확정 안 됨(되돌림), 닿지 않거나 5xx면 [`COMMIT_WAIT`]
//!    동안 다시 보내고(멱등) 끝내 모르면 `in_doubt`(`fleet_commit_unknown`).
//! 6. **원본 정리**: 복사한 원본 볼륨 이미지를 지우고(같은 저장소는 기록만), 이 노드의 펌웨어 파일, VM 기록(IPAM이 함께
//!    풀린다)·볼륨 기록을 지운다. 감사 `vm.fleet_move.out`.
//! 7. `start`면 대상에서 켠다(대상의 켜기 Task) — 실패해도 옮기기는 성공(경고).
//!
//! 확정 전 실패는 [`discard`](실행기의 실패 정리)가 대상에 `abort`를 보내고 표시를 지운다 — VM은 꺼진 채 원본에 남는다.

use std::path::Path;
use std::time::Duration;

use axum::http::Method;
use orbivisor_driver::{uefi_vars_path, vm_state_dir};
use orbivisor_types::fleet_move::{
    self as fm, FileReceipt, FleetDiskMode, FleetMigrateRequest, FleetMoveState, FleetReservation,
};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::remote::{Remote, RemoteSpec};
use orbivisor_types::storage::{StoragePool, Volume, VolumeSpec};
use orbivisor_types::task::{Task, TaskProgress, TaskSpec, TaskState, TaskStatus};
use orbivisor_types::vm::{Firmware, PowerState, Vm, VmSpec};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

use super::Ctx;
use super::snapshot::{check_local, fetch_vars, get_vm, is_down, ready_disks};
use crate::fleet_move::{remote_json, remote_rejected, write_fleet_move};
use crate::fleet_tunnel::{Tunnel, TunnelTarget, tunnel_endpoints};
use crate::remote_client::RemoteClient;

/// 꺼지기를 기다리는 한도(`shutdown=true` — ACPI가 듣지 않으면 reconciler가 그 전에 강제로 끈다)
const STOP_WAIT: Duration = Duration::from_secs(15 * 60);
/// 예약 임대를 늘리는 간격(임대 120초)
const RENEW_EVERY: Duration = Duration::from_secs(30);
/// commit 응답이 모호할 때 다시 보내는 동안(설계 §8.9 — `[fleet] commit_timeout` 기본과 같다)
const COMMIT_WAIT: Duration = Duration::from_secs(10 * 60);
/// 파일 채널 답의 크기 상한
const MAX_RECEIPT: u64 = 64 * 1024;

fn path(vm: Uuid, what: &str) -> String {
    format!("/fleet/incoming/{vm}/{what}")
}

/// 원격 호출 오류를 Task 오류 글로
fn remote_error(remote: &str, e: impl std::fmt::Display) -> String {
    format!("cannot reach remote cluster {remote:?}: {e}")
}

/// 진행률(단계·바이트)을 적는다(실패는 무시 — 진행률일 뿐)
async fn progress(ctx: &Ctx, task: Uuid, stage: &str, done: u64, total: u64) {
    let progress = TaskProgress {
        stage: stage.into(),
        done_bytes: done,
        total_bytes: total,
    };
    for _ in 0..5 {
        let Ok(Some(current)) = ctx.cluster.get::<TaskSpec>(task) else {
            return;
        };
        if current.status.state != TaskState::Running {
            return;
        }
        let status = TaskStatus::running(Some(progress.clone()), Some(&current.status));
        if ctx
            .cluster
            .update_status_checked::<TaskSpec>(task, current.revision, &status)
            .await
            .is_ok()
        {
            return;
        }
    }
}

/// 옮기기 단계를 적는다(표시가 이 Task의 것일 때만)
async fn set_state(
    ctx: &Ctx,
    vm: Uuid,
    task: Uuid,
    state: FleetMoveState,
    target: Option<Uuid>,
) -> Result<(), String> {
    write_fleet_move(&ctx.cluster, vm, task, |m| {
        if let Some(m) = m {
            m.state = state;
            if target.is_some() {
                m.target_node = target;
            }
        }
    })
    .await
}

fn remote_of(ctx: &Ctx, id: Uuid) -> Result<(Remote, RemoteClient), String> {
    let remote = ctx
        .cluster
        .get::<RemoteSpec>(id)
        .map_err(|e| e.to_string())?
        .ok_or("the remote cluster was removed")?;
    let client = RemoteClient::new(&remote.spec.url, &remote.spec.ca_pem, &remote.spec.token)
        .map_err(|e| remote_error(&remote.name, e))?;
    Ok((remote, client))
}

/// 꺼진 채 옮기기 Task(모듈 설명). 경고가 있으면 `;`로 이어 돌려준다.
pub(super) async fn run(
    ctx: &Ctx,
    task: &Task,
    remote: Uuid,
    req: &FleetMigrateRequest,
) -> Result<Option<String>, String> {
    let id = task.spec.target;
    let api = ctx.config.api.clone().ok_or("this node runs no API")?;
    let vm = get_vm(ctx, id)?;
    if vm.status.fleet_move.as_ref().map(|m| m.task) != Some(task.id) {
        return Err(format!(
            "VM {:?} is not marked for this move (it was released)",
            vm.name
        ));
    }
    // 1. 꺼짐 기다림(API가 `shutdown`으로 원하는 상태를 꺼짐으로 썼다)
    let stopped = tokio::time::timeout(
        STOP_WAIT,
        super::wait_vm(ctx, id, |vm| {
            if vm.spec.power != PowerState::Stopped {
                return Some(Err(format!("VM {:?} was started again", vm.name)));
            }
            is_down(vm).then_some(Ok(()))
        }),
    )
    .await
    .map_err(|_| format!("VM {:?} did not stop in time", vm.name))?;
    stopped?;
    let vm = get_vm(ctx, id)?;
    let disks = ready_disks(ctx, &vm.spec)?;
    for (volume, pool) in &disks {
        check_local(ctx, volume, pool)?;
    }
    let (remote, client) = remote_of(ctx, remote)?;
    let user = task
        .labels
        .get(super::REQUESTED_BY_NAME)
        .cloned()
        .unwrap_or_default();
    let node = ctx
        .cluster
        .get::<NodeSpec>(ctx.config.node)
        .map_err(|e| e.to_string())?
        .ok_or("this node is not a member")?;

    // 2. 예약
    progress(ctx, task.id, "reserving", 0, 0).await;
    let mut body = crate::fleet_move::base_incoming_request(&api, &user, &vm, req, task.id, &node)
        .map_err(|e| e.message)?;
    body.new_ips = req.new_ips;
    let value = serde_json::to_value(&body).map_err(|e| e.to_string())?;
    let (status, answer) = remote_json(&client, Method::POST, "/fleet/incoming", Some(&value))
        .await
        .map_err(|e| remote_error(&remote.name, e))?;
    if !status.is_success() {
        return Err(remote_rejected(&remote.name, status, &answer).message);
    }
    let reservation: FleetReservation = serde_json::from_value(answer)
        .map_err(|e| format!("the remote cluster answered an invalid reservation: {e}"))?;
    set_state(
        ctx,
        id,
        task.id,
        FleetMoveState::Copying,
        Some(reservation.target_node),
    )
    .await?;
    let again = || {
        client
            .at(&remote.spec.url)
            .map_err(|e| remote_error(&remote.name, e))
    };
    let renewer = Renewer::spawn(again()?, id, task.id);
    let mut warnings = reservation.warnings.clone();

    // 3·4. 통로로 디스크와 펌웨어
    let bandwidth = req.bandwidth_mib.unwrap_or(0) << 20;
    let tunnel = Tunnel::open(
        &ctx.config.backup_run_dir,
        task.id,
        TunnelTarget {
            client: again()?,
            endpoints: tunnel_endpoints(&reservation.endpoints, &remote.spec.url),
            vm: id,
            ticket: reservation.ticket.clone(),
            bandwidth,
        },
    )
    .map_err(|e| format!("cannot open the tunnel: {e}"))?;
    copy_disks(ctx, task.id, &vm, &disks, &reservation, &tunnel).await?;
    send_firmware(ctx, &vm, &tunnel, &mut warnings).await?;
    drop(tunnel);

    // 5. 확정
    progress(ctx, task.id, "committing", 0, 0).await;
    set_state(ctx, id, task.id, FleetMoveState::Committing, None).await?;
    match commit(&client, id, task.id).await {
        Commit::Done => {}
        Commit::Refused(e) => {
            // 확정되지 않았다(대상이 되돌렸거나 되돌리는 중): 실패 정리가 표시를 지운다.
            set_state(ctx, id, task.id, FleetMoveState::Copying, None).await?;
            return Err(format!(
                "remote cluster {:?} did not commit the move: {e}",
                remote.name
            ));
        }
        Commit::Unknown(e) => {
            set_state(ctx, id, task.id, FleetMoveState::InDoubt, None).await?;
            return Err(format!(
                "fleet_commit_unknown: cannot tell whether remote cluster {:?} committed VM {:?} ({e}); \
                 the VM stays stopped in both clusters until the move is resolved",
                remote.name, vm.name
            ));
        }
    }
    drop(renewer);

    // 6. 원본 정리
    progress(ctx, task.id, "finalizing", 0, 0).await;
    set_state(ctx, id, task.id, FleetMoveState::Finalizing, None).await?;
    finalize(ctx, &vm, &disks, &reservation, &mut warnings).await?;
    let copied: u64 = disks
        .iter()
        .filter(|(v, _)| mode_of(&reservation, v.id) == FleetDiskMode::Copy)
        .map(|(v, _)| v.spec.size_bytes)
        .sum();
    api.audit.record(crate::audit::system_entry(
        "vm.fleet_move.out",
        orbivisor_types::audit::AuditTarget {
            kind: "vms".into(),
            key: vm.name.clone(),
        },
        format!(
            "to={}/{} task={} vm={} bytes={copied} user={user}",
            remote.name, reservation.target_node, task.id, vm.id
        ),
    ));

    // 7. 대상에서 켜기
    if req.start {
        match remote_json(
            &client,
            Method::POST,
            &format!("/vms/{id}/actions/start"),
            None,
        )
        .await
        {
            Ok((s, _)) if s.is_success() => {}
            Ok((s, body)) => warnings.push(format!(
                "the VM moved but remote cluster {:?} did not start it: {}",
                remote.name,
                remote_rejected(&remote.name, s, &body).message
            )),
            Err(e) => warnings.push(format!(
                "the VM moved but it was not started: {}",
                remote_error(&remote.name, e)
            )),
        }
    }
    Ok((!warnings.is_empty()).then(|| warnings.join("; ")))
}

fn mode_of(reservation: &FleetReservation, volume: Uuid) -> FleetDiskMode {
    reservation
        .disks
        .iter()
        .find(|d| d.volume == volume)
        .map_or(FleetDiskMode::Copy, |d| d.mode)
}

/// 예약 임대를 늘리는 일(버리면 멈춘다)
struct Renewer(tokio::task::AbortHandle);

impl Renewer {
    fn spawn(client: RemoteClient, vm: Uuid, task: Uuid) -> Self {
        let handle = tokio::spawn(async move {
            loop {
                tokio::time::sleep(RENEW_EVERY).await;
                let body = json!({ "task": task });
                if let Err(e) =
                    remote_json(&client, Method::POST, &path(vm, "renew"), Some(&body)).await
                {
                    tracing::warn!(%vm, error = %e, "cannot renew the fleet reservation");
                }
            }
        });
        Self(handle.abort_handle())
    }
}

impl Drop for Renewer {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// 복사 모드 디스크마다 통로 채널 `nbd:<i>`로 쓴다.
async fn copy_disks(
    ctx: &Ctx,
    task: Uuid,
    vm: &Vm,
    disks: &[(Volume, StoragePool)],
    reservation: &FleetReservation,
    tunnel: &Tunnel,
) -> Result<(), String> {
    let total: u64 = disks
        .iter()
        .filter(|(v, _)| mode_of(reservation, v.id) == FleetDiskMode::Copy)
        .map(|(v, _)| v.spec.size_bytes)
        .sum();
    let mut done = 0;
    for (i, (volume, pool)) in disks.iter().enumerate() {
        if mode_of(reservation, volume.id) != FleetDiskMode::Copy {
            continue;
        }
        progress(ctx, task, "copying-disks", done, total).await;
        let format = volume.spec.format;
        let src = ctx
            .storage
            .volume_source(pool, volume.id, format, None)
            .await
            .map_err(|e| format!("cannot read volume {:?}: {e}", volume.name))?;
        let socket = tunnel
            .channel(&fm::cold_disk_channel(i))
            .map_err(|e| format!("cannot open the tunnel channel: {e}"))?;
        let written = ctx
            .storage
            .write_to_nbd(&ctx.config.qemu_img, &src, &socket, "", true)
            .await;
        if let Err(e) = ctx
            .storage
            .release_source(pool, volume.id, format, None)
            .await
        {
            tracing::warn!(volume = %volume.name, error = %e, "cannot release a moved volume");
        }
        written.map_err(|e| {
            let why = tunnel
                .last_error()
                .map(|t| format!(" (tunnel: {t})"))
                .unwrap_or_default();
            format!(
                "cannot copy disk {:?} of VM {:?}: {e}{why}",
                volume.name, vm.name
            )
        })?;
        done += volume.spec.size_bytes;
    }
    progress(ctx, task, "copying-disks", done, total).await;
    Ok(())
}

/// 파일 하나를 파일 채널로 보내고 대상의 답을 받는다.
async fn send_file(tunnel: &Tunnel, channel: &str, bytes: &[u8]) -> Result<FileReceipt, String> {
    let socket = tunnel
        .channel(channel)
        .map_err(|e| format!("cannot open the tunnel channel: {e}"))?;
    let cut = |e: std::io::Error| {
        let why = tunnel
            .last_error()
            .map(|t| format!(" (tunnel: {t})"))
            .unwrap_or_default();
        format!("cannot send {channel:?}: {e}{why}")
    };
    let mut stream = tokio::net::UnixStream::connect(&socket)
        .await
        .map_err(cut)?;
    stream.write_all(bytes).await.map_err(cut)?;
    stream.shutdown().await.map_err(cut)?;
    let mut reply = Vec::new();
    (&mut stream)
        .take(MAX_RECEIPT)
        .read_to_end(&mut reply)
        .await
        .map_err(cut)?;
    serde_json::from_slice::<FileReceipt>(reply.trim_ascii()).map_err(|_| {
        cut(std::io::Error::other(
            "the target node did not acknowledge the file",
        ))
    })
}

/// UEFI 변수·TPM 상태를 보낸다(설계 §9). 대상이 버린 변수는 경고.
async fn send_firmware(
    ctx: &Ctx,
    vm: &Vm,
    tunnel: &Tunnel,
    warnings: &mut Vec<String>,
) -> Result<(), String> {
    let Some(state) = &ctx.config.state_dir else {
        return Ok(());
    };
    let mut files = Vec::new();
    if vm.spec.firmware == Firmware::Uefi {
        fetch_vars(ctx, vm).await;
        match tokio::fs::read(uefi_vars_path(state, vm.id)).await {
            Ok(bytes) => files.push((fm::CHANNEL_UEFI_VARS, bytes)),
            // 한 번도 켜지 않은 UEFI VM — 대상이 처음 켤 때 템플릿에서 만든다.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("cannot read the UEFI variables: {e}")),
        }
    }
    if let Some(tpm) = super::firmware::current_tpm(ctx, vm).await? {
        let bytes = tokio::fs::read(&tpm)
            .await
            .map_err(|e| format!("cannot read the TPM state: {e}"))?;
        files.push((fm::CHANNEL_TPM, bytes));
    }
    for (channel, bytes) in files {
        if bytes.len() as u64 > fm::MAX_FILE_BYTES {
            return Err(format!(
                "{channel:?} is larger than {} MiB",
                fm::MAX_FILE_BYTES >> 20
            ));
        }
        let receipt = send_file(tunnel, channel, &bytes).await?;
        if let Some(e) = receipt.error {
            return Err(format!("the target node refused {channel:?}: {e}"));
        }
        if let Some(w) = receipt.warning {
            warnings.push(w);
        }
    }
    Ok(())
}

enum Commit {
    Done,
    /// 확정되지 않음이 확실하다(4xx — 되돌렸거나 되돌리는 중·임대 끝)
    Refused(String),
    /// 모른다(닿지 않음·5xx가 [`COMMIT_WAIT`] 동안)
    Unknown(String),
}

/// 확정을 보낸다(설계 §8.9 7): 2xx면 확정, 4xx면 확정 안 됨, 닿지 않거나 5xx면 [`COMMIT_WAIT`] 동안 다시 보낸다(대상의
/// commit은 같은 Task로 멱등 — 이미 확정됐으면 200).
async fn commit(client: &RemoteClient, vm: Uuid, task: Uuid) -> Commit {
    let body = json!({ "task": task });
    let deadline = tokio::time::Instant::now() + COMMIT_WAIT;
    loop {
        let last = match remote_json(client, Method::POST, &path(vm, "commit"), Some(&body)).await {
            Ok((s, _)) if s.is_success() => return Commit::Done,
            Ok((s, body)) if s.is_client_error() => {
                return Commit::Refused(format!(
                    "{} ({})",
                    body["message"].as_str().unwrap_or_default(),
                    body["code"].as_str().unwrap_or("error")
                ));
            }
            Ok((s, body)) => format!("HTTP {s}: {}", body["message"].as_str().unwrap_or_default()),
            Err(e) => e.to_string(),
        };
        if tokio::time::Instant::now() >= deadline {
            return Commit::Unknown(last);
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

/// 원본 정리(설계 §8.8): 복사한 원본 볼륨 이미지(같은 저장소는 기록만), 이 노드의 펌웨어 파일, VM 기록(IPAM이 함께
/// 풀린다), 볼륨 기록. 이미지·파일을 지우지 못하면 경고만(기록은 지운다 — VM은 이미 대상 것이다).
async fn finalize(
    ctx: &Ctx,
    vm: &Vm,
    disks: &[(Volume, StoragePool)],
    reservation: &FleetReservation,
    warnings: &mut Vec<String>,
) -> Result<(), String> {
    match ctx.cluster.delete::<VmSpec>(vm.id, None).await {
        Ok(_)
        | Err(orbivisor_cluster::ClusterError::Rejected(
            orbivisor_cluster::types::Rejection::NotFound { .. },
        )) => {}
        Err(e) => return Err(format!("cannot remove the moved VM record: {e}")),
    }
    for (volume, pool) in disks {
        // 같은 저장소 모드의 이미지는 어떤 길에서도 지우지 않는다(대상이 같은 이미지를 연다).
        if mode_of(reservation, volume.id) == FleetDiskMode::Copy
            && let Err(e) = ctx
                .storage
                .delete_volume(pool, volume.id, volume.spec.format)
                .await
        {
            warnings.push(format!(
                "cannot remove the source copy of volume {:?}: {e}",
                volume.name
            ));
        }
        match ctx.cluster.delete::<VolumeSpec>(volume.id, None).await {
            Ok(_)
            | Err(orbivisor_cluster::ClusterError::Rejected(
                orbivisor_cluster::types::Rejection::NotFound { .. },
            )) => {}
            Err(e) => warnings.push(format!(
                "cannot remove the record of volume {:?}: {e}",
                volume.name
            )),
        }
    }
    if let Some(state) = &ctx.config.state_dir {
        let removed = remove_dir(&vm_state_dir(state, vm.id)).await;
        if let Err(e) = removed {
            warnings.push(format!("cannot remove the firmware files of the VM: {e}"));
        }
    }
    Ok(())
}

async fn remove_dir(dir: &Path) -> std::io::Result<()> {
    match tokio::fs::remove_dir_all(dir).await {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// 실패 정리(실행기 `cleanup`): 확정 전이면(`reserving`·`copying`) 대상에 `abort`를 보내고(닿지 않으면 대상 임대가 끝나
/// 대상이 되돌린다) 표시를 지운다. 확정을 보낸 뒤(`committing`·`finalizing`·`in_doubt`)는 표시를 둔다 — 확정됐을 수 있어
/// 사람이 풀거나(90-7 `resolve`) 다시 뜬 워커가 대상에 물어 잇는다.
pub(super) async fn discard(ctx: &Ctx, task: &Task, remote: Uuid) {
    let id = task.spec.target;
    let Ok(vm) = get_vm(ctx, id) else {
        return;
    };
    let Some(mark) = vm.status.fleet_move.as_ref().filter(|m| m.task == task.id) else {
        return;
    };
    if !matches!(
        mark.state,
        FleetMoveState::Reserving | FleetMoveState::Copying
    ) {
        tracing::warn!(vm = %vm.name, state = ?mark.state, "a failed fleet move keeps its mark; resolve it");
        return;
    }
    if let Ok((remote, client)) = remote_of(ctx, remote) {
        let body = json!({ "task": task.id });
        match remote_json(&client, Method::POST, &path(id, "abort"), Some(&body)).await {
            Ok((s, _)) if s.is_success() => {}
            Ok((s, body)) => tracing::warn!(vm = %vm.name, remote = %remote.name, status = %s,
                message = %body["message"].as_str().unwrap_or_default(), "the remote did not abort the fleet reservation"),
            Err(e) => tracing::warn!(vm = %vm.name, remote = %remote.name, error = %e,
                "cannot abort the fleet reservation; it expires with its lease"),
        }
    }
    if let Err(e) = write_fleet_move(&ctx.cluster, id, task.id, |m| *m = None).await {
        tracing::warn!(vm = %vm.name, error = %e, "cannot release the fleet move mark");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_modes_default_to_copy() {
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let r = FleetReservation {
            ticket: "t".into(),
            endpoints: vec![],
            target_node: Uuid::nil(),
            disks: vec![fm::IncomingDisk {
                volume: a,
                mode: FleetDiskMode::Shared,
            }],
            lease_secs: 120,
            warnings: vec![],
        };
        assert_eq!(mode_of(&r, a), FleetDiskMode::Shared);
        assert_eq!(mode_of(&r, b), FleetDiskMode::Copy);
        assert_eq!(path(a, "commit"), format!("/fleet/incoming/{a}/commit"));
    }
}
