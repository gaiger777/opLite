//! 라이브 클러스터 사이 옮기기 Task `vm-fleet-migrate`(계획 90-7 — 설계 §8). 원본 노드 S(VM이 도는 노드)에서 돈다. API가
//! VM을 잠그고(`Migrating` + 옮기기 표시 `reserving`) 만든다.
//!
//! 1. **예약**: 대상 클러스터에 `POST /fleet/incoming`(대상 노드 T가 받는 QEMU를 유닉스 소켓으로 띄우고 복사 모드 볼륨을
//!    NBD로 내보낸다). 임대는 30초마다 늘린다.
//! 2. **통로**: `{backup_run_dir}/fleet/<task>/`의 채널 소켓(`migration`·`nbd`) ⇄ HTTPS Upgrade ⇄ T의 받는 소켓.
//! 3. **디스크**: 복사 모드 디스크마다 `blockdev-mirror` → 통로 채널 `nbd`(TLS 없음 — 통로가 감싼다). 같은 저장소 모드는
//!    복사하지 않는다. 복사하는 원본 볼륨은 이 노드의 기록 파일(`source`)에 먼저 적는다 — 확정 뒤 그 파일을 지우는 근거.
//! 4. **메모리**: `migrate unix:` → 통로 채널 `migration`, 미러는 `pause-before-switchover`에서 끝낸다.
//! 5. **기다림**: `POST …/wait`(T의 QEMU가 다 받았는지).
//! 6. **확정**: `state: committing`을 쓴 뒤 `POST …/commit`. 4xx면 확정 안 됨(되돌림), 모호하면 `[fleet] commit_timeout`
//!    동안 대상에 묻고 끝내 모르면 `in_doubt`(Task 실패 `fleet_commit_unknown` — `resolve`가 푼다).
//! 7. **원본 정리**: 멈춘 원본 QEMU를 끄고 디스크를 끈 뒤 VM·볼륨 기록을 지우고(IPAM이 함께 풀린다) 기록 파일대로 복사한
//!    원본 볼륨을 지운다(같은 저장소 모드 이미지는 어떤 길에서도 지우지 않는다), UEFI 변수·TPM 파일을 지운다.
//!
//! 공유 LVM(sanlock VG, 계획 91-4 §9.4)은 클러스터 안 라이브 마이그레이션처럼 활성화를 넘긴다: 예약 전에 같은 저장소가 될 수
//! 있는 디스크(정체가 있는 공유 LVM)를 이 노드에서 공유로 바꾸고(T가 받는 QEMU 전에 공유로 켠다), 같은 저장소가 아니게
//! 정해진 디스크는 곧바로 배타로 되돌린다. 확정 뒤 T reconciler가 배타로 바꾸고(이 노드가 끌 때까지 일시 오류로 다시), 원본
//! 정리가 이 노드에서 끈다. 되돌리면 T가 끄고 이 노드가 다시 배타로. 어느 길에서도 LV를 지우지 않는다.
//!
//! 확정 전 실패와 중단은 [`discard`](실행기의 실패 정리)가 다룬다 — 확정을 보냈을 수 있는 단계면 대상에 먼저 묻는다
//! (설계 §8.9 "S 워커 다시 뜸 규칙"). 그동안 reconciler는 표시가 있는 VM을 건드리지 않는다.

use orbivisor_driver::{
    MigrateOptions, MigrateTarget, MirrorOptions, MirrorProgress, MirrorTarget, RuntimeStatus,
};
use orbivisor_types::audit::AuditTarget;
use orbivisor_types::fleet_move::{
    CommitVerdict, FleetDiskMode, FleetMigrateRequest, FleetMoveState, FleetReservation,
};
use orbivisor_types::hotplug;
use orbivisor_types::remote::{Remote, RemoteSpec};
use orbivisor_types::storage::{StoragePoolSpec, VolumeSpec};
use orbivisor_types::task::Task;
use orbivisor_types::vm::Vm;
use tokio::sync::watch;
use uuid::Uuid;

use super::Ctx;
use super::migrate::{DISK_STALL, report_copy, write_progress};
use super::snapshot::get_vm;
use crate::fleet_commit::{self as fc, Commit, Renewer};
use crate::fleet_move::{remote_json, remote_rejected};
use crate::fleet_tunnel::{Tunnel, TunnelTarget, tunnel_endpoints};
use crate::migration_disks::{self, DiskRecord, RecordedVolume, Role};
use crate::remote_client::RemoteClient;

/// 원격 호출 오류를 Task 오류 글로
fn remote_error(remote: &str, e: impl std::fmt::Display) -> String {
    format!("cannot reach remote cluster {remote:?}: {e}")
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

/// 진행률 단계만 적는다(바이트 없음)
async fn stage(ctx: &Ctx, task: Uuid, stage: &str) {
    write_progress(ctx, task, stage, MirrorProgress::default()).await;
}

/// 감사 한 줄(원본 클러스터 — `vm.fleet_migrate.*`). API가 없는 노드면 적지 않는다.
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

/// 예약에서 볼륨의 디스크 모드(없으면 복사)
fn mode_of(reservation: &FleetReservation, volume: Uuid) -> FleetDiskMode {
    reservation
        .disks
        .iter()
        .find(|d| d.volume == volume)
        .map_or(FleetDiskMode::Copy, |d| d.mode)
}

/// 대역폭(바이트/초, 0 = 없음): 요청의 `bandwidth_mib`, 없으면 `[fleet] bandwidth_mib`
pub(super) fn bandwidth(ctx: &Ctx, req: &FleetMigrateRequest) -> u64 {
    match req.bandwidth_mib {
        Some(mib) if mib > 0 => mib << 20,
        _ => ctx.config.fleet_bandwidth.unwrap_or(0),
    }
}

/// 라이브 옮기기 Task(모듈 설명). 경고가 있으면 `;`로 이어 돌려준다.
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
    let (remote, client) = remote_of(ctx, remote)?;
    let user = task
        .labels
        .get(super::REQUESTED_BY_NAME)
        .cloned()
        .unwrap_or_default();

    // 1. 예약
    stage(ctx, task.id, "reserving").await;
    let principal = crate::auth::Principal {
        user: Uuid::nil(),
        name: user.clone(),
        role: orbivisor_types::auth::Role::Admin,
        token: None,
    };
    let body = crate::fleet_move::incoming_request(&api, &principal, &vm, req, task.id)
        .map_err(|e| e.message)?;
    // 공유 LVM 활성화 넘기기(계획 91-4 §9.4): 대상이 받는 QEMU를 띄우기 전에 공유로. 작업자는 보류가 풀리면 다시 배타로
    // 바꿀 수 있게 표시해 둔다(되돌림 뒤 다른 쪽이 끌 때까지 다시 한다).
    let handed: Vec<Uuid> = body
        .disks
        .iter()
        .filter(|d| d.pool_identity.is_some() && d.volume_group_uuid.is_some())
        .map(|d| d.volume)
        .collect();
    let _hold = if handed.is_empty() {
        None
    } else {
        Some(super::migrate::Hold::begin(&ctx.reconciler, id).await)
    };
    set_volumes_shared(ctx, &handed, true)
        .await
        .map_err(|e| format!("cannot share the disks with the target cluster: {e}"))?;
    let value = serde_json::to_value(&body).map_err(|e| e.to_string())?;
    let (status, answer) = remote_json(
        &client,
        axum::http::Method::POST,
        "/fleet/incoming",
        Some(&value),
    )
    .await
    .map_err(|e| remote_error(&remote.name, e))?;
    if !status.is_success() {
        return Err(remote_rejected(&remote.name, status, &answer).message);
    }
    let reservation: FleetReservation = serde_json::from_value(answer)
        .map_err(|e| format!("the remote cluster answered an invalid reservation: {e}"))?;
    // 같은 저장소가 아니게 정해진(복사) 공유 디스크는 다시 이 노드만 쓴다.
    let copied: Vec<Uuid> = handed
        .iter()
        .copied()
        .filter(|v| mode_of(&reservation, *v) != FleetDiskMode::Shared)
        .collect();
    if let Err(e) = set_volumes_shared(ctx, &copied, false).await {
        tracing::warn!(vm = %id, error = %e, "cannot make a copied shared lvm disk exclusive again; the reconciler retries");
    }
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

    // 2. 통로
    let bandwidth = bandwidth(ctx, req);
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
    let tunnel_error = |e: String| match tunnel.last_error() {
        Some(t) => format!("{e} (tunnel: {t})"),
        None => e,
    };

    // 3. 디스크
    let devices = hotplug::qemu_devices(&vm.spec, vm.status.hardware.as_ref());
    ctx.hv
        .check_devices(id, &devices)
        .await
        .map_err(|e| e.to_string())?;
    let (targets, copies) = plan_copies(ctx, &vm, &reservation, &tunnel)?;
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
            volumes: copies.clone(),
        };
        let _records = migration_disks::lock(dir).await;
        migration_disks::write(dir, &record)
            .map_err(|e| format!("cannot record the disks to copy: {e}"))?;
    }
    if !targets.is_empty() {
        let (tx, rx) = watch::channel(MirrorProgress::default());
        let opts = MirrorOptions {
            cancel: None,
            speed: (bandwidth > 0).then(|| bandwidth / targets.len() as u64),
            timeout: ctx.config.migration_disk_timeout,
            stall: DISK_STALL,
            progress: Some(tx),
        };
        // 미러가 끝나면 opts(보내는 쪽)가 버려져 진행률 쓰기도 끝난다.
        let mirror = {
            let targets = targets.clone();
            async move { ctx.hv.mirror_disks(id, &targets, &opts).await }
        };
        let (mirrored, last) = tokio::join!(mirror, report_copy(ctx, task.id, "copying-disks", rx));
        mirrored.map_err(|e| tunnel_error(format!("copying the disks failed: {e}")))?;
        write_progress(ctx, task.id, "migrating-memory", last).await;
    } else {
        stage(ctx, task.id, "migrating-memory").await;
    }

    // 4. 메모리
    fc::set_state(&ctx.cluster, id, task.id, FleetMoveState::Migrating, None).await?;
    let migration = tunnel
        .channel("migration")
        .map_err(|e| format!("cannot open the migration channel: {e}"))?;
    let opts = MigrateOptions {
        bandwidth: (bandwidth > 0)
            .then_some(bandwidth)
            .or(ctx.config.migration_bandwidth),
        timeout: ctx.config.migration_timeout,
        switchover_mirrors: !targets.is_empty(),
        switchover_catch_up: None,
        devices: Some(devices),
        before_switchover: None,
    };
    ctx.hv
        .migrate(id, &MigrateTarget::unix(&migration), &opts)
        .await
        .map_err(|e| tunnel_error(format!("migrating the memory failed: {e}")))?;

    // 5. 기다림
    fc::call(&client, id, task.id, "wait")
        .await
        .map_err(|e| format!("the target cluster did not receive the VM: {e}"))?;
    let sent = tunnel.sent();
    drop(tunnel);

    // 6. 확정
    stage(ctx, task.id, "committing").await;
    fc::set_state(&ctx.cluster, id, task.id, FleetMoveState::Committing, None).await?;
    match fc::commit(&client, id, task.id, ctx.config.fleet_commit_timeout).await {
        Commit::Done => {}
        Commit::Refused(e) => {
            // 확정되지 않았음이 확실하다: 실패 정리가 되돌린다.
            fc::set_state(&ctx.cluster, id, task.id, FleetMoveState::Migrating, None).await?;
            return Err(format!(
                "remote cluster {:?} did not commit the move: {e}",
                remote.name
            ));
        }
        Commit::Unknown(e) => {
            fc::set_state(&ctx.cluster, id, task.id, FleetMoveState::InDoubt, None).await?;
            audit(
                ctx,
                "vm.fleet_migrate.in_doubt",
                &vm.name,
                format!("to={} task={} error={e}", remote.name, task.id),
            );
            return Err(format!(
                "fleet_commit_unknown: cannot tell whether remote cluster {:?} committed VM {:?} ({e}); \
                 the VM is paused in both clusters until the move is resolved",
                remote.name, vm.name
            ));
        }
    }
    drop(renewer);

    // 7. 원본 정리
    stage(ctx, task.id, "finalizing").await;
    fc::set_state(&ctx.cluster, id, task.id, FleetMoveState::Finalizing, None).await?;
    finalize(ctx, &vm, &mut warnings).await?;
    let shared = !vm.spec.disks.is_empty() && copies.len() < vm.spec.disks.len();
    audit(
        ctx,
        "vm.fleet_migrate.out",
        &vm.name,
        format!(
            "to={}/{} task={} vm={} mode={} bytes={sent} user={user}",
            remote.name,
            reservation.target_node,
            task.id,
            vm.id,
            if shared { "shared" } else { "copy" }
        ),
    );
    Ok((!warnings.is_empty()).then(|| warnings.join("; ")))
}

/// 볼륨 `volumes`를 이 노드에서 공유(`share_volume`) 또는 다시 배타(`exclusive_volume`)로 바꾼다(공유 LVM — 다른 풀은 할
/// 일이 없다). 처음 실패에서 멈춘다.
async fn set_volumes_shared(ctx: &Ctx, volumes: &[Uuid], shared: bool) -> Result<(), String> {
    for id in volumes {
        let volume = ctx
            .cluster
            .get::<VolumeSpec>(*id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("volume {id} not found"))?;
        let pool = ctx
            .cluster
            .get_by_name::<StoragePoolSpec>(&volume.spec.pool)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("storage pool {:?} not found", volume.spec.pool))?;
        let done = if shared {
            ctx.storage
                .share_volume(&pool, volume.id, volume.spec.format)
                .await
        } else {
            ctx.storage
                .exclusive_volume(&pool, volume.id, volume.spec.format)
                .await
        };
        done.map_err(|e| format!("disk {:?}: {e}", volume.name))?;
    }
    Ok(())
}

/// 복사 모드 디스크의 미러 대상(통로 채널 `nbd` 소켓의 `disk{i}`)과 기록 파일에 적을 원본 볼륨. 같은 저장소 모드 디스크는
/// 어디에도 넣지 않는다.
fn plan_copies(
    ctx: &Ctx,
    vm: &Vm,
    reservation: &FleetReservation,
    tunnel: &Tunnel,
) -> Result<(Vec<MirrorTarget>, Vec<RecordedVolume>), String> {
    let mut targets = Vec::new();
    let mut copies = Vec::new();
    for (i, disk) in vm.spec.disks.iter().enumerate() {
        let volume = ctx
            .cluster
            .get_by_name::<VolumeSpec>(&disk.volume)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("volume {:?} not found", disk.volume))?;
        if mode_of(reservation, volume.id) != FleetDiskMode::Copy {
            continue;
        }
        if targets.is_empty() {
            // 채널 소켓은 한 번만 연다(디스크마다 연결이 따로 온다).
            let nbd = tunnel
                .channel("nbd")
                .map_err(|e| format!("cannot open the disk channel: {e}"))?;
            targets.push(MirrorTarget::unix(i, &nbd, volume.spec.format));
        } else {
            let path = std::path::PathBuf::from(&targets[0].host);
            targets.push(MirrorTarget::unix(i, &path, volume.spec.format));
        }
        copies.push(RecordedVolume {
            source: false,
            id: volume.id,
            pool: volume.spec.pool.clone(),
            format: volume.spec.format,
            created: false,
        });
    }
    Ok((targets, copies))
}

/// 원본 정리(설계 §8.8, 확정 뒤 — 멱등): 멈춘 원본 QEMU를 끄고 디스크를 끈 뒤 VM·볼륨 기록을 지우고, 기록 파일대로 복사한
/// 원본 볼륨을 지우고(QEMU가 남았으면 정리가 나중에), UEFI 변수·TPM 파일을 지운다. 파일을 지우지 못한 것은 경고.
async fn finalize(ctx: &Ctx, vm: &Vm, warnings: &mut Vec<String>) -> Result<(), String> {
    let id = vm.id;
    // 계량(계획 87-3): 넘긴 뒤 원본 QEMU가 쓴 마지막 몇 초를 끄기 전에 읽는다.
    if let Some(meter) = &ctx.config.final_read {
        meter.final_read(id).await;
    }
    let stopped = match ctx.hv.stop_migrated(id).await {
        Ok(true) => true,
        Ok(false) => matches!(ctx.hv.inspect(id).await, Ok(None)),
        Err(e) => {
            tracing::warn!(vm = %id, error = %e, "cannot stop the migrated source QEMU");
            false
        }
    };
    if stopped {
        let copies = recorded(ctx, id);
        crate::incoming::deactivate_disks(&ctx.cluster, &*ctx.storage, vm, &copies).await;
    } else {
        warnings.push("the source QEMU is still there; the node sweep stops it".into());
    }
    fc::remove_records(&ctx.cluster, vm).await?;
    if let Some(dir) = &ctx.config.migration_disks {
        let records = migration_disks::lock(dir).await;
        migration_disks::clean_up(
            &ctx.cluster,
            &*ctx.storage,
            &*ctx.hv,
            ctx.config.node,
            &records,
            Some(id),
            None,
        )
        .await;
    }
    if let Some(state) = &ctx.config.state_dir {
        match tokio::fs::remove_dir_all(orbivisor_driver::vm_state_dir(state, id)).await {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                warnings.push(format!("cannot remove the firmware files of the VM: {e}"));
            }
            _ => {}
        }
    }
    Ok(())
}

/// 이 노드의 기록 파일에 적힌 VM `vm`의 원본 볼륨(복사 모드)
fn recorded(ctx: &Ctx, vm: Uuid) -> Vec<RecordedVolume> {
    let Some(dir) = &ctx.config.migration_disks else {
        return Vec::new();
    };
    migration_disks::list(dir)
        .into_iter()
        .filter(|r| r.vm == vm && r.role == Role::Source)
        .flat_map(|r| r.volumes)
        .collect()
}

/// 확정 전 되돌림(설계 §8.9): 나가는 미러·마이그레이션을 취소하고, 대상에 되돌림을 보내고(닿지 않으면 대상 임대가 끝나
/// 대상이 되돌린다), 멈춘 원본을 이어서 실행하고(HA VM은 reconciler가 리스를 본 뒤), 기록 파일과 표시를 지운다.
async fn roll_back(ctx: &Ctx, vm: &Vm, task: Uuid, client: Option<&RemoteClient>, why: &str) {
    let id = vm.id;
    if let Err(e) = ctx.hv.cancel_migration(id).await {
        tracing::warn!(vm = %id, error = %e, "cannot cancel the outgoing migration");
    }
    if let Some(client) = client
        && let Err(e) = fc::call(client, id, task, "abort").await
    {
        tracing::warn!(vm = %id, error = %e, "cannot abort the fleet reservation; it expires with its lease");
    }
    // 공유 LVM 활성화 되돌리기(계획 91-4 §9.4): 대상이 끈 뒤 다시 이 노드만. 대상에 닿지 않아 아직 공유면 작업자가 다시
    // 한다(대상 임대가 끝나면 대상이 끈다). 공유 LVM이 아닌 풀은 할 일이 없다.
    if let Err(e) =
        orbivisor_reconciler::resolve::set_disks_shared(&ctx.cluster, vm, &*ctx.storage, false)
            .await
    {
        tracing::info!(vm = %id, error = %e, "the disks are still shared with the target cluster; the reconciler retries");
    }
    match ctx.hv.inspect(id).await {
        Ok(Some(state))
            if !vm.spec.ha_active()
                && (state.status == RuntimeStatus::Other("postmigrate".into())
                    || state.status == RuntimeStatus::Paused) =>
        {
            tracing::info!(vm = %id, "resuming the source of a failed move to another cluster");
            if let Err(e) = ctx.hv.resume(id).await {
                tracing::warn!(vm = %id, error = %e, "cannot resume the source; the reconciler retries");
            }
        }
        Ok(_) => {}
        Err(e) => tracing::warn!(vm = %id, error = %e, "cannot inspect the source QEMU"),
    }
    if let Some(dir) = &ctx.config.migration_disks {
        let _records = migration_disks::lock(dir).await;
        if let Err(e) = migration_disks::remove(dir, task) {
            tracing::warn!(vm = %id, error = %e, "cannot remove a migration disk record");
        }
    }
    if let Err(e) = fc::release(&ctx.cluster, id, task).await {
        tracing::warn!(vm = %id, error = %e, "cannot release the fleet move mark");
    }
    audit(
        ctx,
        "vm.fleet_migrate.rollback",
        &vm.name,
        format!("task={task} error={why}"),
    );
}

/// 실패 정리(실행기 `cleanup` — 실패와 opld 재시작으로 중단된 Task 모두): 이 Task의 표시가 남았으면
/// - 확정을 보내기 전(`reserving`·`copying`·`migrating`)이면 되돌린다(원본을 이어서 실행).
/// - 확정을 보냈을 수 있으면(`committing`·`finalizing`) 대상에 묻는다: 확정이면 원본 정리를 잇고, 확정 안 됨이면(이
///   Task의 예약이 아직 있으면 되돌림을 보낸 뒤) 되돌리고, 모르면 `in_doubt`(원본은 멈춘 채 — `resolve`가 푼다).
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
        roll_back(ctx, &vm, task.id, client.as_ref(), error).await;
        return;
    }
    if mark.state == FleetMoveState::InDoubt {
        return;
    }
    let verdict = fc::settle(client.as_ref(), id, task.id).await;
    match verdict {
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
                "vm.fleet_migrate.out",
                &vm.name,
                format!(
                    "to={} task={} vm={} resumed-cleanup",
                    mark.remote, task.id, vm.id
                ),
            );
        }
        CommitVerdict::NotCommitted => roll_back(ctx, &vm, task.id, None, error).await,
        CommitVerdict::Unknown => {
            if let Err(e) =
                fc::set_state(&ctx.cluster, id, task.id, FleetMoveState::InDoubt, None).await
            {
                tracing::warn!(vm = %vm.name, error = %e, "cannot mark the move in doubt");
            }
            audit(
                ctx,
                "vm.fleet_migrate.in_doubt",
                &vm.name,
                format!("to={} task={} error={error}", mark.remote, task.id),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbivisor_types::fleet_move::IncomingDisk;

    #[test]
    fn disk_modes_default_to_copy() {
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let r = FleetReservation {
            ticket: "t".into(),
            endpoints: vec![],
            target_node: Uuid::nil(),
            disks: vec![IncomingDisk {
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
