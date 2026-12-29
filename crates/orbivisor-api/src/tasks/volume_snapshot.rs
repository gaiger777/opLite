//! 볼륨 스냅샷 Task(계획 88 §7.3): 찍기(`volume-snapshot`)·지우기(`volume-snapshot-delete`)와 출처에서 새 볼륨 채우기
//! (`volume-copy`). 볼륨 하나만 다룬다: 켜진 VM이 쓰는 파일 풀(qcow2) 디스크는 그 QEMU로(QMP 내부 스냅샷 — 디스크 하나), 그 밖은
//! 저장소로 찍는다(블록 풀은 VM이 켜져 있어도 저장소로 — 충돌 일관, 게스트를 얼리지 않는다). 태그는 `vs-<스냅샷 id>`라 VM
//! 스냅샷·백업 태그 정리가 건드리지 않는다. API가 확인한 뒤 줄에서 기다리는 사이 VM이 켜지거나 옮겨 갔을 수 있어 다시 본다.

use orbivisor_cluster::ClusterError;
use orbivisor_driver::DriverError;
use orbivisor_types::storage::{
    StoragePool, Volume, VolumeSnapshot, VolumeSnapshotSpec, VolumeSnapshotState,
    VolumeSnapshotStatus, volume_snapshot_tag,
};
use orbivisor_types::vm::{Vm, VmPhase, VmSpec};
use uuid::Uuid;

use super::snapshot::{check_local, check_settled, now_secs};
use super::{Ctx, mark_ready, volume_and_pool};

fn get_snapshot(ctx: &Ctx, id: Uuid) -> Result<Option<VolumeSnapshot>, String> {
    ctx.cluster
        .get::<VolumeSnapshotSpec>(id)
        .map_err(|e| e.to_string())
}

/// 볼륨을 쓰는 켜진 VM과 그 QEMU 디스크 순번. qcow2 내부 스냅샷(파일 풀, 공유 LVM의 qcow2)만 QEMU로 찍으므로 블록
/// 스냅샷 풀이면 없다. VM이
/// 켜지거나 꺼지는 중이면, 켜진 VM이 다른 노드에서 돌면, 떼는 중인 디스크면 오류다.
fn running_user(
    ctx: &Ctx,
    volume: &Volume,
    pool: &StoragePool,
) -> Result<Option<(Vm, usize)>, String> {
    let (_, vms) = ctx.cluster.list::<VmSpec>().map_err(|e| e.to_string())?;
    let Some(vm) = vms
        .into_iter()
        .find(|vm| crate::vms::vm_uses_volume(vm, &volume.name))
    else {
        return Ok(None);
    };
    check_settled(&vm)?;
    if vm.status.phase != VmPhase::Running || crate::snapshots::uses_block_snapshots(pool) {
        return Ok(None);
    }
    if vm.status.node != Some(ctx.config.node) {
        return Err(format!(
            "VM {:?} that uses volume {:?} runs on another node; try again",
            vm.name, volume.name
        ));
    }
    // 실행 중인 디스크 순번은 QEMU에 붙은 차례(기록)다. 기록이 없으면 스펙 차례.
    let position = match &vm.status.hardware {
        Some(hw) => hw.disks.iter().position(|d| d.volume == volume.name),
        None => vm.spec.disks.iter().position(|d| d.volume == volume.name),
    };
    match position {
        Some(disk) => Ok(Some((vm, disk))),
        None => Err(format!(
            "volume {:?} is being released by VM {:?}",
            volume.name, vm.name
        )),
    }
}

/// 볼륨에 태그 `tag`를 찍는다(켜진 VM의 파일 풀 디스크는 QEMU로).
async fn take(
    ctx: &Ctx,
    volume: &Volume,
    pool: &StoragePool,
    user: Option<&(Vm, usize)>,
    tag: &str,
) -> Result<(), DriverError> {
    match user {
        Some((vm, disk)) => ctx.hv.snapshot_disk(vm.id, *disk, tag).await,
        None => {
            ctx.storage
                .snapshot_create(pool, volume.id, volume.spec.format, tag)
                .await
        }
    }
}

/// 볼륨에서 태그 `tag`를 지운다(없어도 성공). 볼륨 파일이 없으면 태그도 없다.
async fn drop_tag(
    ctx: &Ctx,
    volume: &Volume,
    pool: &StoragePool,
    user: Option<&(Vm, usize)>,
    tag: &str,
) -> Result<(), DriverError> {
    let r = match user {
        Some((vm, disk)) => ctx.hv.snapshot_disk_delete(vm.id, *disk, tag).await,
        None => {
            ctx.storage
                .snapshot_delete(pool, volume.id, volume.spec.format, tag)
                .await
        }
    };
    match r {
        Err(DriverError::VolumeNotFound(_)) => Ok(()),
        r => r,
    }
}

/// 스냅샷 리소스의 상태를 쓴다. 다른 쓰기(레이블)와 엇갈려도 상태만 바꾸므로 그대로 덮는다. 기록될 때까지 다시 시도한다
/// (리소스가 지워졌으면 그만).
async fn set_status(ctx: &Ctx, id: Uuid, status: &VolumeSnapshotStatus) {
    loop {
        match ctx
            .cluster
            .update_status::<VolumeSnapshotSpec>(id, status)
            .await
        {
            Ok(_) | Err(ClusterError::Rejected(_)) => return,
            Err(e) => {
                tracing::warn!(snapshot = %id, error = %e, "cannot record volume snapshot; will retry");
                tokio::time::sleep(ctx.config.poll_interval).await;
            }
        }
    }
}

/// 볼륨 스냅샷 `id`를 찍고 `ready`(찍은 때 크기·시각)로 적는다. 찍지 못하면 남았을지 모르는 태그를 지워 본다(시간을 넘겼으면
/// 명령이 아직 돌 수 있어 두고, 지우기 Task가 다시 지운다).
pub(super) async fn create(ctx: &Ctx, id: Uuid) -> Result<(), String> {
    let snapshot = get_snapshot(ctx, id)?.ok_or("volume snapshot was deleted")?;
    let (volume, pool) = volume_and_pool(ctx, snapshot.spec.volume)?;
    if !ctx.storage.supports_snapshots(&pool, volume.spec.format) {
        return Err(format!(
            "storage pool {:?} cannot snapshot volume {:?}",
            pool.name, volume.name
        ));
    }
    check_local(ctx, &volume, &pool)?;
    let user = running_user(ctx, &volume, &pool)?;
    let disks = [(volume.clone(), pool.clone())];
    super::snapshot::reserve_lvs(ctx, user.as_ref().map(|(vm, _)| vm), &disks).await?;
    let tag = volume_snapshot_tag(id);
    if let Err(e) = take(ctx, &volume, &pool, user.as_ref(), &tag).await {
        if !e.may_be_in_progress()
            && let Err(d) = drop_tag(ctx, &volume, &pool, user.as_ref(), &tag).await
        {
            tracing::warn!(snapshot = %id, error = %d, "cannot remove the tag of a failed volume snapshot");
        }
        return Err(format!("cannot snapshot volume {:?}: {e}", volume.name));
    }
    let status = VolumeSnapshotStatus {
        state: VolumeSnapshotState::Ready,
        size_bytes: Some(volume.spec.size_bytes),
        created_at: Some(now_secs()),
        error: None,
    };
    set_status(ctx, id, &status).await;
    Ok(())
}

/// 실패한 찍기를 `failed`와 까닭으로 적는다(리소스는 남긴다 — 지우면 이름을 다시 쓴다).
pub(super) async fn failed(ctx: &Ctx, id: Uuid, error: &str) {
    match get_snapshot(ctx, id) {
        Ok(Some(s)) if s.status.state == VolumeSnapshotState::Creating => {
            let status = VolumeSnapshotStatus {
                state: VolumeSnapshotState::Failed,
                error: Some(error.to_string()),
                ..s.status
            };
            set_status(ctx, id, &status).await;
        }
        _ => {}
    }
}

/// 볼륨 스냅샷 `id`의 태그를 지우고 리소스를 지운다. 이미 없으면 성공이다. 공유 LVM 볼륨이 꺼져 있으면 잡아 둔 몫을 돌려주는
/// Task를 뒤에 만든다(계획 190).
pub(super) async fn delete(ctx: &Ctx, id: Uuid) -> Result<(), String> {
    let Some(snapshot) = get_snapshot(ctx, id)? else {
        return Ok(());
    };
    if let Ok(Some(volume)) = ctx
        .cluster
        .get::<orbivisor_types::storage::VolumeSpec>(snapshot.spec.volume)
    {
        let (volume, pool) = volume_and_pool(ctx, volume.id)?;
        check_local(ctx, &volume, &pool)?;
        let user = running_user(ctx, &volume, &pool)?;
        drop_tag(ctx, &volume, &pool, user.as_ref(), &volume_snapshot_tag(id))
            .await
            .map_err(|e| format!("cannot remove volume snapshot {:?}: {e}", snapshot.name))?;
    }
    match ctx.cluster.delete::<VolumeSnapshotSpec>(id, None).await {
        Ok(_) | Err(ClusterError::Rejected(_)) => {}
        Err(e) => return Err(e.to_string()),
    }
    if let Ok((volume, pool)) = volume_and_pool(ctx, snapshot.spec.volume) {
        super::volume_reclaim::offer(ctx, &[(volume, pool)]).await;
    }
    Ok(())
}

/// 새 볼륨 `id`를 같은 풀의 볼륨 `source`에서 전체 복사로 채운다. `snapshot`이 있으면 그 스냅샷 때, 없으면 지금 내용이다
/// (켜진 VM이 쓰면 잠깐 태그 `vs-<새 볼륨 id>`를 찍어 거기서 읽고 지운다). 스펙 크기가 출처보다 크면 늘린 뒤 `ready`로
/// 적는다. 실패하면 실행기의 정리가 새 볼륨을 지운다.
pub(super) async fn copy(
    ctx: &Ctx,
    id: Uuid,
    source: Uuid,
    snapshot: Option<Uuid>,
) -> Result<(), String> {
    let (volume, pool) = volume_and_pool(ctx, id)?;
    let (src, src_pool) = volume_and_pool(ctx, source)?;
    check_local(ctx, &src, &src_pool)?;
    let user = running_user(ctx, &src, &src_pool)?;
    // 켜진 VM이 쓰는 블록 풀 볼륨도 지금 내용은 잠깐 찍은 스냅샷에서 읽는다(쓰는 중인 장치를 통째로 읽지 않게).
    let in_use = {
        let (_, vms) = ctx.cluster.list::<VmSpec>().map_err(|e| e.to_string())?;
        vms.iter().any(|vm| {
            crate::vms::vm_uses_volume(vm, &src.name) && vm.status.phase == VmPhase::Running
        })
    };
    let (tag, temporary) = match snapshot {
        Some(s) => {
            let s = get_snapshot(ctx, s)?
                .filter(|s| s.spec.volume == source)
                .ok_or("volume snapshot was deleted")?;
            if s.status.state != VolumeSnapshotState::Ready {
                return Err(format!("volume snapshot {:?} is not ready", s.name));
            }
            (Some(volume_snapshot_tag(s.id)), false)
        }
        None if in_use => {
            if !ctx.storage.supports_snapshots(&src_pool, src.spec.format) {
                return Err(format!(
                    "volume {:?} is used by a running VM and its pool cannot snapshot it",
                    src.name
                ));
            }
            let tag = volume_snapshot_tag(id);
            // 앞선 시도가 찍고 지우지 못한 같은 태그(노드가 멈춤)가 있으면 찍기가 "이미 있음"으로 지므로 먼저 지워 본다.
            if let Err(e) = drop_tag(ctx, &src, &src_pool, user.as_ref(), &tag).await {
                tracing::warn!(volume = %src.name, tag, error = %e, "cannot remove a temporary snapshot left by an earlier try");
            }
            let disks = [(src.clone(), src_pool.clone())];
            super::snapshot::reserve_lvs(ctx, user.as_ref().map(|(vm, _)| vm), &disks).await?;
            take(ctx, &src, &src_pool, user.as_ref(), &tag)
                .await
                .map_err(|e| format!("cannot snapshot volume {:?}: {e}", src.name))?;
            (Some(tag), true)
        }
        None => (None, false),
    };
    // 실행 중인 VM이 쥔 파일 이미지의 스냅샷은 잠금을 무시하고 읽는다(스냅샷 데이터는 바뀌지 않는다).
    let force_share = tag.is_some() && in_use;
    let copied = ctx
        .storage
        .copy_volume(
            &src_pool,
            src.id,
            src.spec.format,
            tag.as_deref(),
            force_share,
            &pool,
            id,
            volume.spec.format,
        )
        .await;
    if temporary
        && let Some(tag) = &tag
        && let Err(e) = drop_tag(ctx, &src, &src_pool, user.as_ref(), tag).await
    {
        tracing::warn!(volume = %src.name, tag, error = %e, "cannot remove the temporary snapshot of a copy");
    }
    match copied {
        // 볼륨 id는 유일하므로 이미 있는 파일은 이 Task의 이전 시도가 다 만든 것이다(복사는 실패하면 파일을 남기지 않는다).
        Ok(()) | Err(DriverError::VolumeExists(_)) => {}
        Err(e) => return Err(format!("cannot copy volume {:?}: {e}", src.name)),
    }
    let size = ctx
        .storage
        .volume_info(&pool, id, volume.spec.format)
        .await
        .map_err(|e| format!("cannot read the copied size: {e}"))?
        .virtual_bytes;
    if volume.spec.size_bytes > size {
        ctx.storage
            .resize_volume(&pool, id, volume.spec.format, volume.spec.size_bytes)
            .await
            .map_err(|e| format!("cannot grow volume {:?}: {e}", volume.name))?;
    }
    mark_ready(ctx, &volume, &pool).await;
    Ok(())
}
