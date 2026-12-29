//! 스냅샷 공간 회수 Task(`volume-reclaim`, 계획 190). 공유 LVM qcow2 디스크는 스냅샷을 찍기 전에 LV를 최악 몫까지 늘려 두므로
//! ([`reserve_lvs`](super::snapshot::reserve_lvs)), 스냅샷을 지운 뒤 VM이 꺼져 있을 때 남은 예약까지 줄여 풀에 돌려준다. 스냅샷을
//! 지운 Task가 저절로 만들거나([`offer`]) 사용자가 직접 청한다(`POST /volumes/{key}/reclaim`). 줄이는 일과 그 안전은 저장소가 맡는다
//! ([`Storage::reclaim_snapshot`](orbivisor_driver::Storage::reclaim_snapshot)).

use orbivisor_types::storage::{
    StoragePool, Volume, VolumePhase, VolumeSpec, VolumeStatus, WipeMode,
};
use orbivisor_types::task::{TaskOp, TaskSpec, TaskState, now_ms};
use orbivisor_types::vm::{Vm, VmSpec};
use std::time::Duration;

use uuid::Uuid;

use super::{Ctx, audit_wipe, counted_wipe, create_task, report_wipe, volume_and_pool};
use crate::snapshot_reserve::{reclaimable, reserves, vm_disks};
use crate::vms::{is_stopped, vm_uses_volume};

/// 볼륨을 쓰는 VM 가운데 꺼져 있지 않은 것
fn awake<'a>(vms: &'a [Vm], volume: &Volume) -> Option<&'a Vm> {
    vms.iter()
        .find(|vm| vm_uses_volume(vm, &volume.name) && !is_stopped(vm))
}

/// VM 스냅샷을 지운 뒤: 그 스냅샷이 담았던 디스크마다 [`offer`].
pub(super) async fn after_delete(ctx: &Ctx, spec: &VmSpec) {
    match vm_disks(&ctx.cluster, spec) {
        Ok(disks) => offer(ctx, &disks).await,
        Err(e) => tracing::warn!(error = %e, "cannot look for snapshot space to reclaim"),
    }
}

/// 스냅샷을 지운 디스크 가운데 돌려줄 몫이 있고 쓰는 VM이 꺼진 것마다 회수 Task를 이 노드에 만든다. 삭제는 이미 끝났으므로 만들지
/// 못해도 로그만 남긴다(직접 청할 수 있다). 아직 시작하지 않은 회수가 있으면 그것이 함께 돌려준다. 모든 노드가 이 Task를 알기
/// 전에는 만들지 않는다. 풀이 지운 자리를 0으로 덮으면(`wipe_on_delete: zero`) 오래 걸리고 그동안 VM을 켤 수 없으므로 저절로
/// 하지 않는다.
pub(super) async fn offer(ctx: &Ctx, disks: &[(Volume, StoragePool)]) {
    let make = async {
        let found = reserves(&ctx.cluster, disks, Default::default()).map_err(|e| e.to_string())?;
        let (_, vms) = ctx.cluster.list::<VmSpec>().map_err(|e| e.to_string())?;
        let (_, tasks) = ctx.cluster.list::<TaskSpec>().map_err(|e| e.to_string())?;
        for r in found
            .iter()
            .filter(|r| reclaimable(r) > 0 && r.pool.spec.wipe_on_delete != WipeMode::Zero)
        {
            let waiting = tasks.iter().any(|t| {
                t.spec.target == r.volume.id
                    && !t.status.state.is_finished()
                    && matches!(t.spec.op, TaskOp::VolumeReclaim { .. })
            });
            if waiting || awake(&vms, &r.volume).is_some() {
                continue;
            }
            let op = TaskOp::VolumeReclaim { auto: true };
            create_task(&ctx.cluster, op, r.volume.id, ctx.config.node)
                .await
                .map_err(|e| e.message)?;
        }
        Ok::<_, String>(())
    };
    let known = orbivisor_types::node::VOLUME_RECLAIM;
    if crate::cluster::require_feature(&ctx.cluster, known).is_ok()
        && let Err(e) = make.await
    {
        tracing::warn!(error = %e, "cannot start reclaiming snapshot space");
    }
}

/// 볼륨 `id`의 도는 회수 Task가 끝날 때까지 기다린다. 회수는 VM의 줄에 섰는데 그사이 VM이 지워졌으면 볼륨 지우기는 볼륨의 줄이라
/// 겹칠 수 있다. 아직 시작하지 않은 회수는 기다리지 않는다(볼륨이 없으면 할 일 없이 끝난다).
pub(super) async fn until_done(ctx: &Ctx, id: Uuid) -> Result<(), String> {
    loop {
        let (_, tasks) = ctx.cluster.list::<TaskSpec>().map_err(|e| e.to_string())?;
        let running = tasks.iter().any(|t| {
            t.spec.target == id
                && t.status.state == TaskState::Running
                && matches!(t.spec.op, TaskOp::VolumeReclaim { .. })
        });
        if !running {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// 볼륨 `id`의 LV를 남은 스냅샷까지 센 예약으로 줄이고 볼륨 상태의 `allocated_bytes`를 고친다. API가 확인했지만 줄에서 기다리는
/// 사이 바뀌었을 수 있으므로 다시 본다. 풀의 `wipe_on_delete`가 켜져 있으면 돌려줄 부분을 먼저 지우고 감사 `volume.wiped`를
/// 남긴다(지우지 못하면 줄이지 않고 실패한다). `auto`면 볼륨이 없어졌거나 VM이 켜졌거나 돌려줄 것이 없을 때 할 일
/// 없이 끝난다.
pub(super) async fn run(ctx: &Ctx, task: Uuid, id: Uuid, auto: bool) -> Result<(), String> {
    let gone = ctx.cluster.get::<VolumeSpec>(id).is_ok_and(|v| v.is_none());
    if auto && gone {
        return Ok(());
    }
    let (volume, pool) = volume_and_pool(ctx, id)?;
    if volume.status.phase != VolumePhase::Ready {
        return Err("volume is not ready".into());
    }
    let (_, vms) = ctx.cluster.list::<VmSpec>().map_err(|e| e.to_string())?;
    if let Some(vm) = awake(&vms, &volume) {
        if auto {
            return Ok(());
        }
        return Err(format!(
            "VM {:?} is running; stop it before reclaiming the space of its disk",
            vm.name
        ));
    }
    let mode = pool.spec.wipe_on_delete;
    let disk = [(volume, pool)];
    let reserve = reserves(&ctx.cluster, &disk, Default::default())
        .map_err(|e| e.to_string())?
        .pop()
        .ok_or("the volume holds no space for snapshots")?;
    let (volume, pool) = (&reserve.volume, &reserve.pool);
    let (wipe, done) = counted_wipe(mode, false);
    let work = ctx
        .storage
        .reclaim_snapshot(pool, id, volume.spec.format, reserve.lv_bytes, &wipe);
    let got = match report_wipe(ctx, task, &done, work).await {
        Ok(Some(got)) => got,
        Ok(None) if auto => return Ok(()),
        Ok(None) => {
            return Err(format!(
                "nothing to reclaim on volume {:?}: its data is spread over the space it holds, or a \
                 remaining snapshot of a larger disk needs it; moving the disk to another storage pool \
                 rewrites it without the gaps",
                volume.name
            ));
        }
        // 돌려주지 않았으므로 지우지 못했다는 감사는 남기지 않는다(까닭은 Task에 있다).
        Err(e) => {
            return Err(format!(
                "cannot reclaim the space of volume {:?}: {e}",
                volume.name
            ));
        }
    };
    let freed = got.before_bytes - got.after_bytes;
    if !mode.is_none() {
        audit_wipe(
            ctx,
            task,
            volume,
            "volume.wiped",
            format!(
                "mode={} pool={} part=reclaimed bytes={freed}",
                mode.as_str(),
                pool.name
            ),
        );
    }
    tracing::info!(volume = %volume.name, pool = %pool.name, before = got.before_bytes, after = got.after_bytes, "reclaimed snapshot space");
    // 덮는 데 오래 걸렸을 수 있으므로 지금 상태를 다시 읽어 크기만 고친다.
    if let Ok(Some(now)) = ctx.cluster.get::<VolumeSpec>(id) {
        let status = VolumeStatus {
            allocated_bytes: Some(got.after_bytes),
            allocated_at: Some(now_ms()),
            ..now.status
        };
        if let Err(e) = ctx.cluster.update_status::<VolumeSpec>(id, &status).await {
            tracing::warn!(volume = %id, error = %e, "cannot record the reclaimed size");
        }
    }
    Ok(())
}
