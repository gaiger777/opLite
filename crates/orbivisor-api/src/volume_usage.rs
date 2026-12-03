//! 볼륨의 실제 사용(`Volume.status.allocated_bytes`) 다시 재기. 볼륨이 준비될 때 한 번 적은 값은 VM이 쓰는 동안 낡는다 —
//! 노드마다 [`REFRESH_EVERY`]마다(흔들어) 이 노드가 잴 볼륨([`usage_owner`] — 로컬 풀은 볼륨이 있는 노드, 공유 풀은 한
//! 노드)을 백엔드의 `volume_info`(qcow2·raw 파일은 `qemu-img info`의 actual-size = 할당 블록, LVM-thin은
//! data_percent × 크기, RBD는 `rbd du`, ZFS zvol은 `used`)로 재고, [`usage_needs_write`]일 때만(64 MiB·1 % 넘게 바뀌었거나
//! 한 시간이 지남) 쓴다. 볼륨마다 한 시간에 한 번 남짓의 상태 쓰기다(설정 이력 줄이 아니다).

use std::time::Duration;

use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_driver::Storage;
use orbivisor_types::node::NodeSpec;
use orbivisor_types::storage::{
    StoragePoolSpec, VolumeSpec, VolumeStatus, usage_needs_write, usage_owner,
};
use orbivisor_types::vm::VmSpec;
use uuid::Uuid;

/// 다시 재는 간격(노드마다 흔든다 — [`jittered`])
pub const REFRESH_EVERY: Duration = Duration::from_secs(300);
/// 볼륨 하나를 재는 한도(멈춘 NFS·Ceph에서 끝나지 않으면 그 볼륨은 넘어간다)
pub const MEASURE_TIMEOUT: Duration = Duration::from_secs(60);

/// 한 바퀴의 결과
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Refreshed {
    /// 잰 볼륨
    pub measured: u32,
    /// 상태를 쓴 볼륨
    pub written: u32,
    /// 재지 못한 볼륨(오류·시간 넘김)
    pub failed: u32,
}

/// `every`를 노드와 바퀴로 흔든 간격(±20 %): 노드들이 같은 때에 저장소를 읽고 Raft에 쓰지 않게.
pub fn jittered(every: Duration, node: Uuid, round: u64) -> Duration {
    let seed = node.as_u128() as u64 ^ round.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mixed = seed.wrapping_mul(0xBF58_476D_1CE4_E5B9).rotate_left(31);
    let span = every.as_millis() as u64 / 5;
    let offset = if span == 0 { 0 } else { mixed % (2 * span + 1) };
    Duration::from_millis((every.as_millis() as u64 - span) + offset)
}

/// 이 노드가 잴 볼륨을 한 번 재고, 바뀌었으면 쓴다. `now_ms`는 잰 시각(유닉스 ms)이다.
pub async fn refresh_once(
    cluster: &Cluster,
    storage: &dyn Storage,
    node: Uuid,
    now_ms: impl Fn() -> u64,
) -> Result<Refreshed, ClusterError> {
    let (_, nodes) = cluster.list::<NodeSpec>()?;
    let (_, pools) = cluster.list::<StoragePoolSpec>()?;
    let (_, vms) = cluster.list::<VmSpec>()?;
    let (_, volumes) = cluster.list::<VolumeSpec>()?;
    let mut out = Refreshed::default();
    for volume in &volumes {
        let Some(pool) = pools.iter().find(|p| p.name == volume.spec.pool) else {
            continue;
        };
        if usage_owner(volume, pool, &nodes, &vms) != Some(node) {
            continue;
        }
        let measured = tokio::time::timeout(
            MEASURE_TIMEOUT,
            storage.volume_info(pool, volume.id, volume.spec.format),
        )
        .await;
        let bytes = match measured {
            Ok(Ok(info)) => info.allocated_bytes,
            Ok(Err(e)) => {
                tracing::debug!(volume = %volume.name, error = %e, "cannot measure volume usage");
                out.failed += 1;
                continue;
            }
            Err(_) => {
                tracing::debug!(volume = %volume.name, "measuring volume usage timed out");
                out.failed += 1;
                continue;
            }
        };
        out.measured += 1;
        if write(cluster, volume.id, bytes, now_ms()).await? {
            out.written += 1;
        }
    }
    Ok(out)
}

/// 다시 읽은 볼륨의 상태에 쓸 만하면(문턱) 실제 사용과 잰 시각을 쓴다. 그 사이 다른 쪽이 상태를 썼으면 다시 읽는다.
/// 볼륨이 사라졌거나 준비 상태가 아니게 됐으면 쓰지 않는다. 썼으면 참.
async fn write(cluster: &Cluster, id: Uuid, bytes: u64, now_ms: u64) -> Result<bool, ClusterError> {
    for _ in 0..3 {
        let Some(volume) = cluster.get::<VolumeSpec>(id)? else {
            return Ok(false);
        };
        if volume.status.phase != orbivisor_types::storage::VolumePhase::Ready
            || !usage_needs_write(&volume.status, bytes, now_ms)
        {
            return Ok(false);
        }
        let status = VolumeStatus {
            allocated_bytes: Some(bytes),
            allocated_at: Some(now_ms),
            ..volume.status
        };
        match cluster
            .update_status_checked::<VolumeSpec>(id, volume.revision, &status)
            .await
        {
            Ok(_) => return Ok(true),
            Err(ClusterError::Rejected(Rejection::NotFound { .. })) => return Ok(false),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 흔든 간격은 ±20 % 안이고, 노드·바퀴마다 다르다.
    #[test]
    fn jitter_stays_within_a_fifth() {
        let every = REFRESH_EVERY;
        let mut seen = std::collections::BTreeSet::new();
        for round in 0..50 {
            for node in [Uuid::from_u128(1), Uuid::now_v7(), Uuid::now_v7()] {
                let d = jittered(every, node, round);
                assert!(d >= every * 4 / 5 && d <= every * 6 / 5, "{d:?}");
                seen.insert(d);
            }
        }
        assert!(seen.len() > 50, "{}", seen.len());
        assert_eq!(jittered(Duration::ZERO, Uuid::nil(), 1), Duration::ZERO);
    }
}
