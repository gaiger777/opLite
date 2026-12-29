//! 공유 LVM qcow2 디스크의 스냅샷 예약(계획 91 §7.3). 두꺼운 LV는 스스로 자라지 않으므로 내부 스냅샷을 찍기 전에 LV를 최악
//! 몫(스냅샷마다 디스크 한 벌 + 메모리 상태)까지 늘려 둔다. 디스크마다 내부 스냅샷 수(VM 스냅샷 + 볼륨 스냅샷 + 끝나지 않은 백업·
//! 복사의 임시 스냅샷)와 메모리 상태를 Raft에서 세어 LV가 가져야 할 크기([`snapshot_reserve`])를 셈한다. API는 그 몫이 VG의
//! 남은 공간보다 크면 507 `insufficient_storage`로 미리 막고 미리 보기에 보이며, Task는 같은 셈으로 찍기 전에 LV를 늘린다
//! (지운 스냅샷 자리는 qcow2 안에서 다시 쓴다). 스냅샷을 지운 뒤 VM이 꺼져 있으면 같은 셈까지 LV를 줄여 풀에 돌려준다
//! ([`reclaimable`], 계획 190).

use axum::http::StatusCode;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::backup::{BackupPhase, BackupSpec};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::snapshot::SnapshotSpec;
use orbivisor_types::storage::{
    PoolBackend, RECLAIM_MIN_BYTES, SnapshotReserve, StoragePool, StoragePoolSpec, Volume,
    VolumeSnapshotSpec, VolumeSpec, pool_state_on, qcow2_fully_allocated, snapshot_reserve,
};
use orbivisor_types::task::{TaskOp, TaskSpec};
use orbivisor_types::vm::VmSpec;

use crate::error::ApiError;

/// 공유 LVM qcow2 디스크 하나의 예약
#[derive(Debug, Clone)]
pub(crate) struct LvReserve {
    pub volume: Volume,
    pub pool: StoragePool,
    /// LV가 가져야 할 크기
    pub lv_bytes: u64,
    /// 지금 LV보다 더 잡을 몫. 지금 LV는 볼륨 상태의 `allocated_bytes`(공유 LVM은 LV 크기), 없으면 만들 때의 크기다.
    pub grow_bytes: u64,
}

/// 아직 리소스가 없는(이제 찍을) 스냅샷 — API가 요청을 받는 때. Task가 돌 때는 리소스(대기 중인 스냅샷·백업)가 이미 세어진다.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Adding {
    pub snapshots: u32,
    /// 첫 디스크에 들 메모리 상태(바이트)
    pub vmstate_bytes: u64,
}

/// VM 스펙의 디스크(차례대로)의 볼륨과 풀. 없는 볼륨·풀은 넘어간다.
pub(crate) fn vm_disks(
    cluster: &Cluster,
    spec: &VmSpec,
) -> Result<Vec<(Volume, StoragePool)>, ClusterError> {
    let mut out = Vec::new();
    for disk in &spec.disks {
        let Some(volume) = cluster.get_by_name::<VolumeSpec>(&disk.volume)? else {
            continue;
        };
        if let Some(pool) = cluster.get_by_name::<StoragePoolSpec>(&volume.spec.pool)? {
            out.push((volume, pool));
        }
    }
    Ok(out)
}

/// 예약이 드는 디스크인지: 공유 LVM의 qcow2 볼륨
pub(crate) fn needs_reserve(pool: &StoragePool, volume: &Volume) -> bool {
    matches!(pool.spec.backend, PoolBackend::LvmShared { .. })
        && volume.spec.format == ImageFormat::Qcow2
}

/// 디스크 `disks`(VM 디스크 차례 — 첫 디스크가 이제 찍을 메모리 상태를 담는다) 가운데 공유 LVM qcow2 디스크마다의 예약.
/// 내부 스냅샷 수는 그 볼륨을 담은 VM 스냅샷(어떤 단계든)·볼륨 스냅샷(어떤 상태든)·끝나지 않은 풀 백업(임시 스냅샷)·끝나지 않은
/// 지금 내용 복사(임시 스냅샷)에 `adding`을 더한 것이다. 메모리 상태는 메모리 스냅샷의 첫 디스크에만 센다(크기를 모르면 VM의
/// 메모리 크기).
pub(crate) fn reserves(
    cluster: &Cluster,
    disks: &[(Volume, StoragePool)],
    adding: Adding,
) -> Result<Vec<LvReserve>, ClusterError> {
    if !disks.iter().any(|(v, p)| needs_reserve(p, v)) {
        return Ok(Vec::new());
    }
    let (_, snapshots) = cluster.list::<SnapshotSpec>()?;
    let (_, volume_snapshots) = cluster.list::<VolumeSnapshotSpec>()?;
    let (_, backups) = cluster.list::<BackupSpec>()?;
    let (_, tasks) = cluster.list::<TaskSpec>()?;
    let mut out = Vec::new();
    for (i, (volume, pool)) in disks.iter().enumerate() {
        if !needs_reserve(pool, volume) {
            continue;
        }
        let name = volume.name.as_str();
        let mut count = adding.snapshots;
        let mut vmstate = if i == 0 { adding.vmstate_bytes } else { 0 };
        for s in &snapshots {
            if !s.spec.vm_spec.disks.iter().any(|d| d.volume == name) {
                continue;
            }
            count += 1;
            if s.spec.memory
                && s.spec
                    .vm_spec
                    .disks
                    .first()
                    .is_some_and(|d| d.volume == name)
            {
                vmstate += s
                    .status
                    .vmstate_bytes
                    .unwrap_or(u64::from(s.spec.vm_spec.memory_mib) << 20);
            }
        }
        count += volume_snapshots
            .iter()
            .filter(|s| s.spec.volume == volume.id)
            .count() as u32;
        count += backups
            .iter()
            .filter(|b| {
                b.status.phase == BackupPhase::Pending
                    && b.spec.store.is_none()
                    && b.spec.vm_spec.disks.iter().any(|d| d.volume == name)
            })
            .count() as u32;
        count += tasks
            .iter()
            .filter(|t| {
                !t.status.state.is_finished()
                    && matches!(t.spec.op, TaskOp::VolumeCopy { source, snapshot: None } if source == volume.id)
            })
            .count() as u32;
        let fully_allocated = qcow2_fully_allocated(volume.spec.size_bytes);
        let lv_bytes = snapshot_reserve(SnapshotReserve {
            fully_allocated,
            snapshots_after: count,
            vmstate_bytes: vmstate,
        });
        let now = volume.status.allocated_bytes.unwrap_or_else(|| {
            snapshot_reserve(SnapshotReserve {
                fully_allocated,
                ..Default::default()
            })
        });
        out.push(LvReserve {
            volume: volume.clone(),
            pool: pool.clone(),
            lv_bytes,
            grow_bytes: lv_bytes.saturating_sub(now),
        });
    }
    Ok(out)
}

/// 지금 LV에서 남은 예약을 빼고 풀에 돌려줄 수 있는 몫(계획 190). LV 크기를 모르거나 [`RECLAIM_MIN_BYTES`]보다 적으면 0이다.
/// 자료가 예약 뒤까지 있으면 실제로는 더 적게 돌려준다(Task가 이미지를 보고 정한다).
pub(crate) fn reclaimable(r: &LvReserve) -> u64 {
    match r.volume.status.allocated_bytes {
        Some(lv) if lv >= r.lv_bytes + RECLAIM_MIN_BYTES => lv - r.lv_bytes,
        _ => 0,
    }
}

/// 더 잡을 몫의 합
pub(crate) fn grow_bytes(reserves: &[LvReserve]) -> u64 {
    reserves.iter().map(|r| r.grow_bytes).sum()
}

/// 바이트를 GiB(소수 한 자리)로
fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / (1u64 << 30) as f64)
}

/// 풀(VG)마다 더 잡을 몫의 합이 그 VG의 남은 공간(풀을 준비한 노드들이 알린 값 가운데 큰 것)보다 크면 507
/// `insufficient_storage`("snapshot needs N GiB more in volume group V"). 크기를 알린 노드(`total_bytes` > 0)가 없으면 막지
/// 않는다(Task의 `lvextend`가 판정한다).
pub(crate) fn check_room(cluster: &Cluster, reserves: &[LvReserve]) -> Result<(), ApiError> {
    let mut pools: Vec<(&StoragePool, u64)> = Vec::new();
    for r in reserves.iter().filter(|r| r.grow_bytes > 0) {
        match pools.iter_mut().find(|(p, _)| p.id == r.pool.id) {
            Some((_, sum)) => *sum += r.grow_bytes,
            None => pools.push((&r.pool, r.grow_bytes)),
        }
    }
    if pools.is_empty() {
        return Ok(());
    }
    let (_, nodes) = cluster.list::<NodeSpec>()?;
    for (pool, need) in pools {
        let available = nodes
            .iter()
            .filter_map(|n| pool_state_on(pool, n).filter(|s| s.ready && s.total_bytes > 0))
            .map(|s| s.available_bytes)
            .max();
        let Some(available) = available else {
            continue;
        };
        if need > available {
            let vg = match &pool.spec.backend {
                PoolBackend::LvmShared { vg, .. } => vg.as_str(),
                _ => pool.name.as_str(),
            };
            return Err(ApiError::new(
                StatusCode::INSUFFICIENT_STORAGE,
                "insufficient_storage",
                format!(
                    "snapshot needs {} more in volume group {vg} of storage pool {:?} ({} free); \
                     free space in the volume group, delete snapshots or back up to a backup store",
                    gib(need),
                    pool.name,
                    gib(available)
                ),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gib_has_one_decimal() {
        assert_eq!(gib(3 << 29), "1.5 GiB");
        assert_eq!(gib(0), "0.0 GiB");
    }
}
