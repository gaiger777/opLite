//! 꺼진 채 클러스터 사이 옮기기 Task `vm-fleet-move`(계획 90-8 — 설계 §9). 원본 노드 S(디스크가 있는 노드)에서 돈다.
//! API가 VM에 옮기기 표시(`fleet_move`, `reserving`)를 쓰고 만든다.
//!
//! 1. (`shutdown`이면) VM이 꺼지기를 기다린다.
//! 2. **예약**: 대상 클러스터에 `POST /fleet/incoming`(라이브와 같은 예약 — CPU를 싣지 않아 QEMU·CPU·가속기 검사 없음,
//!    `power: stopped`, `new_ips`). 거절이면 `remote_rejected`. 임대는 30초마다 늘린다.
//! 3. **디스크**: 복사 모드 디스크마다 통로 채널 `nbd:<i>`(대상 노드의 쓰기 `qemu-nbd`)에 `qemu-img convert -n
//!    --target-is-zero`([`Storage::write_to_nbd`](orbivisor_driver::Storage::write_to_nbd)). 같은 저장소 모드는 복사 없음.
//! 4. **펌웨어**: UEFI 변수·TPM 상태를 `file:uefi-vars`·`file:tpm`으로 보낸다(대상이 템플릿 크기가 다른 변수는 버리고 경고).
//! 5. **확정**: `state: committing`을 쓴 뒤 `POST …/commit`(라이브와 같은 [`fleet_commit::commit`](crate::fleet_commit::commit)):
//!    4xx면 확정 안 됨(되돌림), 모호하면 `[fleet] commit_timeout` 동안 대상에 묻고 끝내 모르면 `in_doubt`(Task 실패
//!    `fleet_commit_unknown` — `POST /vms/{key}/fleet-migrate/resolve`가 푼다).
//! 6. **원본 정리**: VM 기록(IPAM이 함께 풀린다)·볼륨 기록을 지우고, 이 노드의 기록 파일(`source` — 복사한 디스크만 적는다)대로
//!    원본 이미지를 지운다(같은 저장소 모드 이미지는 어떤 길에서도 지우지 않는다), 펌웨어 파일을 지운다. 감사 `vm.fleet_move.out`.
//! 7. `start`면 대상에서 켠다(대상의 켜기 Task) — 실패해도 옮기기는 성공(경고).
//!
//! 실패와 중단은 [`discard`](실행기의 실패 정리)가 라이브와 같은 규칙으로 다룬다: 확정 전이면 대상에 `abort`를 보내고 표시를
//! 지운다(VM은 꺼진 채 원본에 남는다), 확정을 보냈을 수 있으면 대상에 물어 정리를 잇거나 되돌리거나 `in_doubt`로 둔다.

use std::time::Duration;

use axum::http::Method;
use orbivisor_driver::{uefi_vars_path, vm_state_dir};
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::fleet_move::{
    self as fm, CommitVerdict, FileReceipt, FleetDiskMode, FleetMigrateRequest, FleetMoveState,
    FleetReservation,
};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::remote::{Remote, RemoteSpec};
use orbivisor_types::storage::{StoragePool, Volume};
use orbivisor_types::task::{Task, TaskProgress, TaskSpec, TaskState, TaskStatus};
use orbivisor_types::vm::{Firmware, PowerState, Vm};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

use super::Ctx;
use super::snapshot::{check_local, fetch_vars, get_vm, is_down, ready_disks};
use crate::fleet_commit::{self as fc, Commit, Renewer};
use crate::fleet_move::{remote_json, remote_rejected};
use crate::fleet_tunnel::{Tunnel, TunnelTarget, tunnel_endpoints};
use crate::migration_disks::{self, DiskRecord, RecordedVolume, Role};
use crate::remote_client::RemoteClient;

/// 꺼지기를 기다리는 한도(`shutdown=true` — ACPI가 듣지 않으면 reconciler가 그 전에 강제로 끈다)
const STOP_WAIT: Duration = Duration::from_secs(15 * 60);
/// 파일 채널 답의 크기 상한
const MAX_RECEIPT: u64 = 64 * 1024;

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

        ..Default::default()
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

/// 감사 한 줄(원본 클러스터 — `vm.fleet_move.*`). API가 없는 노드면 적지 않는다.
fn audit(ctx: &Ctx, action: &str, vm: &str, detail: String) {
    if let Some(api) = &ctx.config.api {
        api.audit.record(crate::audit::system_entry(
            action,
            AuditTarget {
                kind: "vms".into(),
                key: vm.to_string(),
            },
            detail,
        ));
    }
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
    fc::set_state(
        &ctx.cluster,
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

    // 복사하는 원본 볼륨을 이 노드의 기록 파일(`source`)에 먼저 적는다 — 확정 뒤(또는 `resolve` 뒤 노드 정리가) 원본
    // 이미지를 지우는 근거. 같은 저장소 모드 볼륨은 적지 않는다(어떤 길에서도 지우지 않음).
    let copies: Vec<RecordedVolume> = disks
        .iter()
        .filter(|(v, _)| mode_of(&reservation, v.id) == FleetDiskMode::Copy)
        .map(|(v, _)| RecordedVolume {
            source: false,
            id: v.id,
            pool: v.spec.pool.clone(),
            format: v.spec.format,
            created: false,
        })
        .collect();
    if !copies.is_empty() {
        let dir = ctx
            .config
            .migration_disks
            .as_ref()
            .ok_or("this node keeps no migration disk records")?;
        let record = DiskRecord {
            vm: id,
            task: task.id,
            role: Role::Source,
            volumes: copies,
        };
        let _records = migration_disks::lock(dir).await;
        migration_disks::write(dir, &record)
            .map_err(|e| format!("cannot record the disks to copy: {e}"))?;
    }

    // 3·4. 통로로 디스크와 펌웨어
    let bandwidth = super::fleet_migrate::bandwidth(ctx, req);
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
    fc::set_state(&ctx.cluster, id, task.id, FleetMoveState::Committing, None).await?;
    match fc::commit(&client, id, task.id, ctx.config.fleet_commit_timeout).await {
        Commit::Done => {}
        Commit::Refused(e) => {
            // 확정되지 않았다(대상이 되돌렸거나 되돌리는 중): 실패 정리가 표시를 지운다.
            fc::set_state(&ctx.cluster, id, task.id, FleetMoveState::Copying, None).await?;
            return Err(format!(
                "remote cluster {:?} did not commit the move: {e}",
                remote.name
            ));
        }
        Commit::Unknown(e) => {
            fc::set_state(&ctx.cluster, id, task.id, FleetMoveState::InDoubt, None).await?;
            audit(
                ctx,
                "vm.fleet_move.in_doubt",
                &vm.name,
                format!("to={} task={} error={e}", remote.name, task.id),
            );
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
    fc::set_state(&ctx.cluster, id, task.id, FleetMoveState::Finalizing, None).await?;
    finalize(ctx, &vm, &mut warnings).await?;
    let copied: u64 = disks
        .iter()
        .filter(|(v, _)| mode_of(&reservation, v.id) == FleetDiskMode::Copy)
        .map(|(v, _)| v.spec.size_bytes)
        .sum();
    audit(
        ctx,
        "vm.fleet_move.out",
        &vm.name,
        format!(
            "to={}/{} task={} vm={} bytes={copied} user={user}",
            remote.name, reservation.target_node, task.id, vm.id
        ),
    );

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

/// 원본 정리(설계 §8.8, 확정 뒤 — 멱등): VM·볼륨 기록을 지우고(IPAM이 함께 풀린다), 기록 파일대로 복사한 원본 이미지를
/// 지우고(같은 저장소 모드 이미지는 적지 않아 지우지 않는다), 이 노드의 펌웨어 파일을 지운다. 지우지 못한 파일은 경고(이미지는
/// 노드 정리가 다시 지운다).
async fn finalize(ctx: &Ctx, vm: &Vm, warnings: &mut Vec<String>) -> Result<(), String> {
    fc::remove_records(&ctx.cluster, vm).await?;
    if let Some(dir) = &ctx.config.migration_disks {
        let records = migration_disks::lock(dir).await;
        migration_disks::clean_up(
            &ctx.cluster,
            &*ctx.storage,
            &*ctx.hv,
            ctx.config.node,
            &records,
            Some(vm.id),
            None,
        )
        .await;
        if migration_disks::list(dir)
            .iter()
            .any(|r| r.vm == vm.id && r.role == Role::Source)
        {
            warnings.push(
                "the source copy of a moved disk is still there; the node sweep removes it".into(),
            );
        }
    }
    if let Some(state) = &ctx.config.state_dir {
        match tokio::fs::remove_dir_all(vm_state_dir(state, vm.id)).await {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                warnings.push(format!("cannot remove the firmware files of the VM: {e}"));
            }
            _ => {}
        }
    }
    Ok(())
}

/// 확정 전 되돌림(설계 §9): 대상에 되돌림을 보내고(닿지 않으면 대상 임대가 끝나 대상이 되돌린다) 기록 파일과 표시를 지운다
/// — VM은 꺼진 채 원본에 남는다(원본 이미지는 그대로).
async fn roll_back(ctx: &Ctx, vm: &Vm, task: Uuid, client: Option<&RemoteClient>) {
    let id = vm.id;
    if let Some(client) = client
        && let Err(e) = fc::call(client, id, task, "abort").await
    {
        tracing::warn!(vm = %vm.name, error = %e, "cannot abort the fleet reservation; it expires with its lease");
    }
    if let Some(dir) = &ctx.config.migration_disks {
        let _records = migration_disks::lock(dir).await;
        if let Err(e) = migration_disks::remove(dir, task) {
            tracing::warn!(vm = %vm.name, error = %e, "cannot remove a migration disk record");
        }
    }
    if let Err(e) = fc::release(&ctx.cluster, id, task).await {
        tracing::warn!(vm = %vm.name, error = %e, "cannot release the fleet move mark");
    }
}

/// 실패 정리(실행기 `cleanup` — 실패와 opld 재시작으로 중단된 Task 모두, 라이브 [`super::fleet_migrate::discard`]와 같은
/// 규칙): 이 Task의 표시가 남았으면
/// - 확정을 보내기 전(`reserving`·`copying`)이면 되돌린다(VM은 꺼진 채 원본에).
/// - 확정을 보냈을 수 있으면(`committing`·`finalizing`) 대상에 묻는다([`fc::settle`]): 확정이면 원본 정리를 잇고, 확정 안
///   됨이면 되돌리고, 모르면 `in_doubt`(`resolve`가 푼다).
/// - `in_doubt`면 그대로 둔다.
pub(super) async fn discard(ctx: &Ctx, task: &Task, remote: Uuid, error: &str) {
    let id = task.spec.target;
    let Ok(vm) = get_vm(ctx, id) else {
        return;
    };
    let Some(mark) = vm.status.fleet_move.clone().filter(|m| m.task == task.id) else {
        return;
    };
    let client = remote_of(ctx, remote).ok().map(|(_, c)| c);
    if !fc::maybe_committed(&mark) {
        roll_back(ctx, &vm, task.id, client.as_ref()).await;
        return;
    }
    if mark.state == FleetMoveState::InDoubt {
        return;
    }
    match fc::settle(client.as_ref(), id, task.id).await {
        CommitVerdict::Committed => {
            tracing::info!(vm = %vm.name, "the target cluster committed the move; finishing the source cleanup");
            let mut warnings = Vec::new();
            let _ =
                fc::set_state(&ctx.cluster, id, task.id, FleetMoveState::Finalizing, None).await;
            if let Err(e) = finalize(ctx, &vm, &mut warnings).await {
                tracing::warn!(vm = %vm.name, error = %e, "cannot finish the source cleanup; resolve the move");
                return;
            }
            audit(
                ctx,
                "vm.fleet_move.out",
                &vm.name,
                format!(
                    "to={} task={} vm={} resumed-cleanup",
                    mark.remote, task.id, vm.id
                ),
            );
        }
        CommitVerdict::NotCommitted => roll_back(ctx, &vm, task.id, None).await,
        CommitVerdict::Unknown => {
            if let Err(e) =
                fc::set_state(&ctx.cluster, id, task.id, FleetMoveState::InDoubt, None).await
            {
                tracing::warn!(vm = %vm.name, error = %e, "cannot mark the move in doubt");
            }
            audit(
                ctx,
                "vm.fleet_move.in_doubt",
                &vm.name,
                format!("to={} task={} error={error}", mark.remote, task.id),
            );
        }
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
    }
}
