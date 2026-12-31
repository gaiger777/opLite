//! 디스크 옮기기 Task(계획 121 설계 §5.3, `volume-move`): 볼륨을 같은 id로 다른 풀에 옮긴다. 켜진 VM이 이 노드에서 쓰면
//! 멈추지 않고(`Hypervisor::move_disk` — mirror → 갈아타기), 아니면 복사해서(`Storage::copy_volume`). 그다음 볼륨 기록의
//! 풀·형식을 고치고(`move_volume`) 원본을 지운다. 이 노드의 정리 기록(`migration-disks/{task}.json`, 역할 `move`)에 원본과
//! 새 사본을 적어 두어 실패·재시작 뒤 남은 사본을 정리가 지운다.

use std::time::Duration;

use orbivisor_cluster::Cluster;
use orbivisor_driver::migration::{MirrorOptions, MirrorProgress};
use orbivisor_driver::{DiskLocation, DriverError};
use orbivisor_types::runtime::{DiskKind, ImageFormat, RuntimeDisk};
use orbivisor_types::storage::{PoolBackend, StoragePool, StoragePoolSpec, Volume, VolumeSpec};
use orbivisor_types::task::{Task, TaskSpec, cancel_requested};
use orbivisor_types::vm::{PowerState, Vm, VmPhase, VmSpec};
use tokio::sync::watch;
use uuid::Uuid;

use super::Ctx;
use super::failure::CANCELLED;
use super::migrate::{DISK_STALL, report_copy};
use crate::disk_move::{move_format, same_volume_group};
use crate::migration_disks::{self, DiskRecord, RecordedVolume, Role};

/// 취소 레이블을 볼 간격
const CANCEL_POLL: Duration = Duration::from_secs(1);

/// Task에 취소 요청이 붙을 때까지 기다리며 붙으면 `tx`에 참을 보낸다. 끝나지 않는다(부르는 쪽이 버린다).
pub(super) async fn watch_cancel(
    cluster: &Cluster,
    task: Uuid,
    tx: watch::Sender<bool>,
) -> std::convert::Infallible {
    loop {
        if let Ok(Some(t)) = cluster.get::<TaskSpec>(task)
            && cancel_requested(&t)
        {
            tx.send_replace(true);
        }
        tokio::time::sleep(CANCEL_POLL).await;
    }
}

/// Task에 취소 요청이 붙으면 돌아온다.
pub(super) async fn until_cancelled(cluster: &Cluster, task: Uuid) {
    loop {
        if let Ok(Some(t)) = cluster.get::<TaskSpec>(task)
            && cancel_requested(&t)
        {
            return;
        }
        tokio::time::sleep(CANCEL_POLL).await;
    }
}

fn pool(ctx: &Ctx, name: &str) -> Result<StoragePool, String> {
    ctx.cluster
        .get_by_name::<StoragePoolSpec>(name)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("storage pool {name:?} not found"))
}

/// 볼륨을 디스크로 쓰는 VM(공유 볼륨은 첫 VM)과 그 디스크 순번
fn user(ctx: &Ctx, volume: &Volume) -> Result<Option<(Vm, usize)>, String> {
    let (_, vms) = ctx.cluster.list::<VmSpec>().map_err(|e| e.to_string())?;
    Ok(vms.into_iter().find_map(|vm| {
        let i = vm.spec.disks.iter().position(|d| d.volume == volume.name)?;
        Some((vm, i))
    }))
}

/// 정리 기록을 쓴다(기록 디렉터리가 없는 실행기 — 시험 — 는 적지 않는다).
async fn record(ctx: &Ctx, record: &DiskRecord) -> Result<(), String> {
    if let Some(dir) = &ctx.config.migration_disks {
        let _records = migration_disks::lock(dir).await;
        migration_disks::write(dir, record)
            .map_err(|e| format!("cannot write the disk record: {e}"))?;
    }
    Ok(())
}

async fn forget(ctx: &Ctx, task: Uuid) {
    if let Some(dir) = &ctx.config.migration_disks {
        let _records = migration_disks::lock(dir).await;
        if let Err(e) = migration_disks::remove(dir, task) {
            tracing::warn!(task = %task, error = %e, "cannot remove a disk move record");
        }
    }
}

/// 이 노드의 볼륨 사본 하나를 끄고 지운다(없으면 지운 것). 지웠으면 참.
async fn delete_copy(ctx: &Ctx, pool: &StoragePool, id: Uuid, format: ImageFormat) -> bool {
    if let Err(e) = ctx.storage.deactivate_volume(pool, id, format).await {
        tracing::warn!(volume = %id, error = %e, "cannot deactivate a volume copy");
    }
    match ctx.storage.delete_volume(pool, id, format).await {
        Ok(()) | Err(DriverError::VolumeNotFound(_)) => true,
        Err(e) => {
            tracing::warn!(volume = %id, pool = %pool.name, error = %e, "cannot delete a volume copy");
            false
        }
    }
}

pub(super) async fn run(ctx: &Ctx, task: &Task, to_name: &str) -> Result<(), String> {
    let id = task.spec.target;
    let volume = ctx
        .cluster
        .get::<VolumeSpec>(id)
        .map_err(|e| e.to_string())?
        .ok_or("volume not found")?;
    if volume.spec.pool == to_name {
        return Ok(());
    }
    let from = pool(ctx, &volume.spec.pool)?;
    let to = pool(ctx, to_name)?;
    // 옛 노드의 API가 받은 Task일 수 있다. 정리 기록을 쓰기 전에 막는다(정리가 원본을 지운다).
    if let Some(why) = same_volume_group(&from, &to) {
        return Err(why);
    }
    let qcow2_ok = ctx
        .cluster
        .list::<orbivisor_types::node::NodeSpec>()
        .map_err(|e| e.to_string())?
        .1
        .iter()
        .all(|n| {
            n.status
                .features
                .iter()
                .any(|f| f == orbivisor_types::node::LVM_SHARED_QCOW2)
        });
    let format = if volume.spec.shared {
        ImageFormat::Raw
    } else {
        move_format(volume.spec.format, &to, qcow2_ok)
    };
    let me = ctx.config.node;
    let using = user(ctx, &volume)?;
    let live = match &using {
        Some((vm, _))
            if vm.spec.power == PowerState::Running || vm.status.phase != VmPhase::Stopped =>
        {
            if vm.status.phase != VmPhase::Running || vm.status.node != Some(me) {
                return Err(format!(
                    "VM {:?} is not running on this node (phase {:?}); try again when it has settled",
                    vm.name, vm.status.phase
                ));
            }
            if volume.spec.shared {
                return Err(format!(
                    "shared volume {:?} is used by a running VM; stop every VM that uses it first",
                    volume.name
                ));
            }
            true
        }
        _ => false,
    };
    super::backup_api::rbd::close_readers(ctx, &[id], "the disk is being moved to another pool")
        .await;
    let mut rec = DiskRecord {
        vm: using.as_ref().map_or(id, |(vm, _)| vm.id),
        task: task.id,
        role: Role::Move,
        volumes: vec![
            RecordedVolume {
                id,
                pool: volume.spec.pool.clone(),
                format: volume.spec.format,
                created: false,
                source: true,
            },
            RecordedVolume {
                id,
                pool: to.name.clone(),
                format,
                created: false,
                source: false,
            },
        ],
    };
    record(ctx, &rec).await?;
    let copied = match (&using, live) {
        (Some((vm, position)), true) => {
            // 암호화 볼륨(계획 145)은 같은 DEK로 LUKS 머리를 쓴 사본을 만들고 QEMU가 LUKS를 거쳐 쓴다 — 평문이 닿지 않는다.
            let key = match super::volume_secret(ctx, &volume) {
                Ok(key) => key,
                Err(e) => {
                    forget(ctx, task.id).await;
                    return Err(e);
                }
            };
            let size = volume.spec.size_bytes;
            let created = match &key {
                Some(key) => {
                    ctx.storage
                        .create_encrypted_volume(&to, id, size, format, key)
                        .await
                }
                None => ctx.storage.create_volume(&to, id, size, format).await,
            };
            match created {
                Ok(_) => {}
                Err(e) => {
                    forget(ctx, task.id).await;
                    return Err(format!("cannot create the copy in pool {:?}: {e}", to.name));
                }
            }
            rec.volumes[1].created = true;
            record(ctx, &rec).await?;
            live_copy(ctx, task, vm, *position, &to, id, format, key).await
        }
        _ => {
            // 복사가 대상을 만든다. 끊긴 복사가 남긴 것도 지우도록 먼저 만든 것으로 적는다(이미 있던 남의 파일이면 아래에서 되돌린다).
            rec.volumes[1].created = true;
            record(ctx, &rec).await?;
            offline_copy(ctx, task, &from, &volume, &to, format).await
        }
    };
    if let Err(e) = copied {
        if e.starts_with("volume exists:") || e.contains("already exists") {
            // 남의 파일일 수 있으므로 지우지 않는다.
            forget(ctx, task.id).await;
        } else if delete_copy(ctx, &to, id, format).await {
            forget(ctx, task.id).await;
        }
        return Err(e);
    }
    // 확정: 볼륨 기록을 새 위치로(연결 복제는 평탄화됐다 — `base`를 지운다).
    orbivisor_reconciler::resolve::move_volume(&ctx.cluster, id, &to.name, format, me)
        .await
        .map_err(|e| format!("cannot record the moved volume: {e}"))?;
    record_moved_size(ctx, &to, &volume, format).await;
    // 원본 사본은 원본 풀의 `wipe_on_delete`대로 남은 데이터를 지운 뒤 지운다(계획 127-5). 옮기기는 이미 확정됐으므로 지우지
    // 못해도(감사 `volume.wipe-failed`) 사본은 지운다.
    if let Err(e) = super::wipe_before_delete(ctx, task.id, &volume, &from).await {
        tracing::warn!(volume = %volume.name, pool = %from.name, error = %e, "cannot wipe the moved volume's old copy");
    }
    if delete_copy(ctx, &from, id, volume.spec.format).await {
        forget(ctx, task.id).await;
    }
    tracing::info!(volume = %volume.name, from = %from.name, to = %to.name, live, "moved volume");
    Ok(())
}

/// 켜진 VM의 디스크 `position`을 새 사본으로 갈아탄다(진행률 `copying-disks`, 취소되면 원본 그대로). 암호화 볼륨이면 `key`로
/// 새 사본을 연다.
#[allow(clippy::too_many_arguments)]
async fn live_copy(
    ctx: &Ctx,
    task: &Task,
    vm: &Vm,
    position: usize,
    to: &StoragePool,
    id: Uuid,
    format: ImageFormat,
    key: Option<orbivisor_types::disk_key::DiskSecret>,
) -> Result<(), String> {
    ctx.storage
        .activate_volume(to, id, format)
        .await
        .map_err(|e| format!("cannot activate the copy: {e}"))?;
    let located = ctx
        .storage
        .disk_location(to, &ctx.config.mount_root, id, format)
        .map_err(|e| format!("cannot locate the copy: {e}"))?;
    let (path, kind, rbd) = match located {
        DiskLocation::Path(path, kind) => (path, kind, None),
        DiskLocation::Rbd(target) => (std::path::PathBuf::new(), DiskKind::Rbd, Some(target)),
    };
    let disk = &vm.spec.disks[position];
    let runtime = RuntimeDisk {
        path,
        kind,
        rbd,
        format,
        bus: disk.bus,
        boot_order: disk.boot_order,
        serial: disk.serial.clone(),
        wwn: disk.wwn,
        read_only: disk.read_only,
        discard: matches!(to.spec.backend, PoolBackend::LvmShared { .. }),
        shared: false,
        secrets: orbivisor_types::runtime::DiskSecrets {
            image: key,
            backing: Vec::new(),
        },
    };
    let (tx, rx) = watch::channel(MirrorProgress::default());
    let (cancel_tx, cancel_rx) = watch::channel(false);
    let opts = MirrorOptions {
        speed: ctx.config.migration_bandwidth,
        timeout: ctx.config.migration_disk_timeout,
        stall: DISK_STALL,
        progress: Some(tx),
        cancel: Some(cancel_rx),
    };
    let vm_id = vm.id;
    // 옮기기가 끝나면 opts(보내는 쪽)가 버려져 진행률 쓰기도 끝난다.
    let moving = async move { ctx.hv.move_disk(vm_id, position, &runtime, &opts).await };
    let work = async { tokio::join!(moving, report_copy(ctx, task.id, "copying-disks", rx)) };
    let (moved, _) = tokio::select! {
        r = work => r,
        never = watch_cancel(&ctx.cluster, task.id, cancel_tx) => match never {},
    };
    match moved {
        Ok(()) => Ok(()),
        Err(e) if until_cancelled_now(&ctx.cluster, task.id) => {
            tracing::info!(task = %task.id, error = %e, "disk move cancelled");
            Err(CANCELLED.to_string())
        }
        Err(e) => Err(format!("cannot move the disk: {e}")),
    }
}

/// 지금 취소 요청이 붙어 있는지
fn until_cancelled_now(cluster: &Cluster, task: Uuid) -> bool {
    cluster
        .get::<TaskSpec>(task)
        .ok()
        .flatten()
        .is_some_and(|t| cancel_requested(&t))
}

/// 꺼진 디스크를 복사한다(같은 볼륨 id, 대상 형식). 취소되면 복사를 끊는다(대상은 부르는 쪽이 지운다).
async fn offline_copy(
    ctx: &Ctx,
    task: &Task,
    from: &StoragePool,
    volume: &Volume,
    to: &StoragePool,
    format: ImageFormat,
) -> Result<(), String> {
    super::migrate::write_progress(ctx, task.id, "copying-disks", MirrorProgress::default()).await;
    let copy = ctx.storage.copy_volume(
        from,
        volume.id,
        volume.spec.format,
        None,
        false,
        to,
        volume.id,
        format,
    );
    tokio::select! {
        r = copy => r.map_err(|e| match e {
            DriverError::VolumeExists(_) => format!(
                "volume exists: volume {:?} already exists in pool {:?}; is that pool really a different place?",
                volume.name, to.name
            ),
            e => format!("cannot copy the volume: {e}"),
        }),
        () = until_cancelled(&ctx.cluster, task.id) => Err(CANCELLED.to_string()),
    }
}

/// 옮긴 사본의 실제 크기를 기록한다(계획 150). 블록 풀은 사본을 LVM extent·LUKS 머리·ZFS 단위만큼 크게 만들어 게스트가 다음
/// 켜기에 보는 크기가 기록보다 클 수 있다 — 볼륨을 만들 때(`mark_ready`)·늘릴 때와 같이 기록이 실제 크기를 따른다. 늘리기처럼
/// `record_grown_size`로 적어 폴더 할당량에 막히지 않는다(이미 커진 디스크를 기록에서 숨기지 않게). 줄이지 않는다(복사는 원본보다
/// 작은 사본을 만들지 않는다). 옮기기는 이미 확정됐으므로 실패는 경고만 남긴다.
async fn record_moved_size(ctx: &Ctx, to: &StoragePool, volume: &Volume, format: ImageFormat) {
    match ctx.storage.volume_info(to, volume.id, format).await {
        Ok(info) if info.virtual_bytes > volume.spec.size_bytes => {
            if let Err(e) = super::record_grown_size(ctx, volume.id, info.virtual_bytes).await {
                tracing::warn!(volume = %volume.name, error = %e, "cannot record the size of the moved volume");
            }
        }
        Ok(_) => {}
        Err(e) => {
            tracing::warn!(volume = %volume.name, error = %e, "cannot read the size of the moved volume");
        }
    }
}

/// 끊긴(재시작으로 중단된) 옮기기를 맞춘다(설계 §5.3): 도는 QEMU의 옮기기를 끝내고, 장치가 새 사본에 붙었으면 볼륨 기록을
/// 새 위치로 고친다(원본은 정리가 지운다). 아니면 새 사본은 정리가 지운다.
pub(super) async fn settle(ctx: &Ctx, task: &Task, to_name: &str) {
    let Ok(Some(volume)) = ctx.cluster.get::<VolumeSpec>(task.spec.target) else {
        return;
    };
    let Ok(Some((vm, _))) = user(ctx, &volume) else {
        return;
    };
    match ctx.hv.settle_disk_move(vm.id).await {
        Ok(Some(true)) => {
            let Ok(to) = pool(ctx, to_name) else { return };
            let qcow2_ok = true;
            let format = if volume.spec.shared {
                ImageFormat::Raw
            } else {
                move_format(volume.spec.format, &to, qcow2_ok)
            };
            // 기록의 대상 형식이 더 정확하다(그때의 셈).
            let format = ctx
                .config
                .migration_disks
                .as_ref()
                .and_then(|dir| migration_disks::load(dir, task.id))
                .and_then(|r| r.volumes.iter().find(|v| !v.source).map(|v| v.format))
                .unwrap_or(format);
            if let Err(e) = orbivisor_reconciler::resolve::move_volume(
                &ctx.cluster,
                volume.id,
                &to.name,
                format,
                ctx.config.node,
            )
            .await
            {
                tracing::warn!(volume = %volume.name, error = %e, "cannot record a disk move that switched before a restart");
            } else {
                tracing::info!(volume = %volume.name, "a disk move switched before a restart; recorded the new pool");
                record_moved_size(ctx, &to, &volume, format).await;
            }
        }
        Ok(_) => {}
        Err(e) => tracing::warn!(vm = %vm.id, error = %e, "cannot settle an interrupted disk move"),
    }
}
