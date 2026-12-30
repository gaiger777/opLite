//! 공유 폴더 관리자(계획 194 2부): 리더는 일정이 된 공유 폴더의 스냅샷 Task를 만들고, 풀을 쓸 수 있는 노드 가운데 id가 가장 작은
//! 노드는 CephFS 공유 폴더가 쓰는 크기를 읽어 상태에 적는다(NFS는 알 길이 없다).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::ClusterError;
use orbivisor_driver::Storage;
use orbivisor_types::share::{ShareSpec, SharedFolder};
use orbivisor_types::storage::{PoolBackend, StoragePoolSpec};
use orbivisor_types::task::{TaskOp, now_ms};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::state::AppState;

/// 일정을 보는 간격
pub const SHARE_KEEPER_INTERVAL: Duration = Duration::from_secs(60);
/// 이만큼의 고리마다 쓰는 크기를 읽는다.
const USAGE_EVERY: u32 = 5;
const HOUR_MS: u64 = 3_600_000;
/// 만들지 못한 스냅샷을 다시 하기까지
const RETRY_MS: u64 = 600_000;

/// 모든 노드에서 띄운다.
pub struct ShareKeeper {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl ShareKeeper {
    pub fn spawn(state: Arc<AppState>, storage: Arc<dyn Storage>, every: Duration) -> Self {
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run(state, storage, every, rx)),
        }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

async fn run(
    state: Arc<AppState>,
    storage: Arc<dyn Storage>,
    every: Duration,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut interval = tokio::time::interval(every);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut tried = HashMap::new();
    let mut round = 0u32;
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
        }
        let work = async {
            snapshots(&state, &mut tried).await;
            if round.is_multiple_of(USAGE_EVERY)
                && let Err(e) = usage(&state, &*storage).await
            {
                tracing::warn!(error = %e, "cannot read how much the shared folders use");
            }
        };
        tokio::select! {
            _ = &mut shutdown => return,
            _ = Box::pin(work) => {}
        }
        round = round.wrapping_add(1);
    }
}

/// 일정이 되었는지: 일정이 만든 마지막 스냅샷에서 주기가 지났다.
fn due(share: &SharedFolder, now: u64) -> bool {
    let Some(plan) = share.spec.snapshots else {
        return false;
    };
    let list = share.status.snapshots.iter();
    let last = list.filter(|s| s.scheduled).map(|s| s.created_at).max();
    share.status.ready
        && !share.status.deleting
        && last.is_none_or(|t| now >= t + u64::from(plan.every_hours) * HOUR_MS)
}

/// `auto-YYYYMMDD-HHMMSS`(UTC)
fn auto_name(now: u64) -> String {
    let t = time::OffsetDateTime::from_unix_timestamp((now / 1000) as i64)
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    format!(
        "auto-{:04}{:02}{:02}-{:02}{:02}{:02}",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

/// 리더만. `tried`는 공유 폴더마다 마지막으로 해 본 때다(실패한 것을 고리마다 다시 하지 않는다).
async fn snapshots(state: &AppState, tried: &mut HashMap<Uuid, u64>) {
    let cluster = &state.cluster;
    if cluster.members().leader != Some(cluster.id()) {
        tried.clear();
        return;
    }
    // 복구 보류(계획 143-3) 중에는 예약 작업을 하지 않는다.
    if cluster.read_barrier().await.is_err() || crate::restore_hold::active(cluster) {
        return;
    }
    let Ok((_, shares)) = cluster.list::<ShareSpec>() else {
        return;
    };
    tried.retain(|id, _| shares.iter().any(|s| s.id == *id));
    let now = now_ms();
    for share in shares.iter().filter(|s| due(s, now)) {
        if tried.get(&share.id).is_some_and(|t| now < t + RETRY_MS) {
            continue;
        }
        tried.insert(share.id, now);
        let op = TaskOp::ShareSnapshotCreate {
            name: auto_name(now),
            scheduled: true,
        };
        if let Err(e) = crate::shares::start_snapshot(state, share, op).await {
            tracing::warn!(share = %share.name, error = %e.message, "cannot take a scheduled snapshot");
        }
    }
}

/// 이 노드가 맡은 풀의 공유 폴더가 쓰는 크기를 적는다. 바뀐 것만 쓴다.
async fn usage(state: &AppState, storage: &dyn Storage) -> Result<(), ClusterError> {
    let cluster = &state.cluster;
    let (_, shares) = cluster.list::<ShareSpec>()?;
    for share in shares
        .iter()
        .filter(|s| s.status.ready && !s.status.deleting)
    {
        let Some(pool) = cluster.get_by_name::<StoragePoolSpec>(&share.spec.pool)? else {
            continue;
        };
        if !matches!(pool.spec.backend, PoolBackend::Cephfs { .. })
            || crate::volumes::usable_node(cluster, &pool, None)? != Some(state.node)
        {
            continue;
        }
        let used = match storage.share_used(&pool, &place(share)).await {
            Ok(used) => used,
            Err(e) => {
                tracing::warn!(share = %share.name, error = %e, "cannot read how much a shared folder uses");
                continue;
            }
        };
        crate::shares::update_status(cluster, share.id, |s| {
            let changed = used.is_some() && s.used_bytes != used;
            if changed {
                s.used_bytes = used;
            }
            changed
        })
        .await?;
    }
    Ok(())
}

/// 풀 안에서 공유 폴더의 자리(풀 루트에서 본 상대 경로)
pub(crate) fn place(share: &SharedFolder) -> PathBuf {
    match &share.status.path {
        Some(path) => path.trim_start_matches('/').into(),
        None => orbivisor_driver::storage::share_place(share.id),
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_types::resource::Resource;
    use orbivisor_types::share::{ShareSnapshot, ShareSnapshots};

    use super::*;

    fn share() -> SharedFolder {
        let mut share: SharedFolder = Resource::new(
            "docs",
            ShareSpec {
                folder: None,
                pool: "files".into(),
                quota_bytes: None,
                snapshots: Some(ShareSnapshots {
                    every_hours: 2,
                    keep: 2,
                }),
            },
        );
        share.status.ready = true;
        share
    }

    #[test]
    fn a_schedule_counts_from_the_last_snapshot_it_took() {
        let mut s = share();
        assert!(due(&s, 0));
        let snap = |created_at, scheduled| ShareSnapshot {
            name: "x".into(),
            created_at,
            scheduled,
        };
        s.status.snapshots = vec![snap(1000, true), snap(5 * HOUR_MS, false)];
        assert!(!due(&s, 999 + 2 * HOUR_MS));
        assert!(due(&s, 1000 + 2 * HOUR_MS));
        s.status.deleting = true;
        assert!(!due(&s, u64::MAX));
        s.status.deleting = false;
        s.spec.snapshots = None;
        assert!(!due(&s, u64::MAX));
    }

    #[test]
    fn scheduled_names_are_valid_snapshot_names() {
        let name = auto_name(1_798_600_000_123);
        assert!(crate::resources::check_name(&name).is_ok(), "{name}");
        assert_eq!(name.len(), "auto-20261230-000000".len());
    }

    #[test]
    fn a_managed_folder_is_where_ceph_put_it() {
        let mut s = share();
        assert_eq!(place(&s), PathBuf::from(format!("shares/{}", s.id)));
        s.status.path = Some("/volumes/orbivisor/a/b".into());
        assert_eq!(place(&s), PathBuf::from("volumes/orbivisor/a/b"));
    }
}
