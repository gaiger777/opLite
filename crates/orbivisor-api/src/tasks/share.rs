//! 공유 폴더의 Task(계획 194 2부). Orbivisor가 만든 CephFS면 mon 노드에서 subvolume을, 그 밖에는 풀 안의 폴더를 다룬다. 단계는 모두
//! 멱등이라 도중에 끊겼으면 다시 해서 잇는다.

use orbivisor_driver::ceph::CephHost;
use orbivisor_types::share::{MAX_SNAPSHOTS, ShareSnapshot, ShareSpec, ShareStatus, SharedFolder};
use orbivisor_types::storage::StoragePoolSpec;
use orbivisor_types::task::{Task, TaskOp, now_ms};
use uuid::Uuid;

use super::Ctx;
use crate::ceph_fs::managed_fs;
use crate::shares::update_status;

/// 스냅샷 Task가 남기는 오류의 머리말. 다음 스냅샷이 되면 이 오류만 지운다.
const SNAPSHOT_FAILED: &str = "snapshot failed: ";

pub(super) async fn perform(ctx: &Ctx, task: &Task) -> Result<(), String> {
    let result = run(ctx, task).await;
    let snapshot = matches!(
        task.spec.op,
        TaskOp::ShareSnapshotCreate { .. } | TaskOp::ShareSnapshotDelete { .. }
    );
    let error = result.as_ref().err().map(|e| {
        let head = if snapshot { SNAPSHOT_FAILED } else { "" };
        format!("{head}{e}")
    });
    let recorded = update_status(&ctx.cluster, task.spec.target, |s| {
        let keep = error.is_none()
            && snapshot
            && s.error
                .as_ref()
                .is_some_and(|e| !e.starts_with(SNAPSHOT_FAILED));
        if keep || s.error == error {
            return false;
        }
        s.error = error.clone();
        true
    });
    if let Err(e) = recorded.await {
        tracing::warn!(error = %e, "cannot record the result of a shared folder task");
    }
    result
}

/// Orbivisor가 만든 파일 시스템의 공유 폴더
struct Managed<'a> {
    host: &'a CephHost,
    fs: String,
    id: Uuid,
}

async fn run(ctx: &Ctx, task: &Task) -> Result<(), String> {
    let text = |e: orbivisor_cluster::ClusterError| e.to_string();
    let cluster = &ctx.cluster;
    let deleting = task.spec.op == TaskOp::ShareDelete;
    let Some(share) = cluster.get::<ShareSpec>(task.spec.target).map_err(text)? else {
        return if deleting {
            Ok(())
        } else {
            Err("the shared folder does not exist any more".into())
        };
    };
    if share.status.deleting && !deleting {
        return Err("the shared folder is being deleted".into());
    }
    let pool = cluster
        .get_by_name::<StoragePoolSpec>(&share.spec.pool)
        .map_err(text)?;
    let Some(pool) = pool else {
        // 풀이 없으면 파일에 닿을 길도 없다. 기록만 지운다.
        if deleting {
            return forget(ctx, &share).await;
        }
        return Err(format!("storage pool {:?} not found", share.spec.pool));
    };
    let managed = match managed_fs(cluster, &pool).map_err(text)? {
        Some((_, fs)) => Some(Managed {
            host: ctx
                .config
                .ceph
                .as_deref()
                .ok_or("this node cannot run Ceph tasks")?,
            fs,
            id: share.id,
        }),
        // Ceph의 경로가 있으면 Orbivisor가 만든 파일 시스템의 것이다. 풀 안의 폴더로 보고 지우면 파일이 남는다.
        None if share.status.path.is_some() => {
            return Err("the file system of this shared folder is not available".into());
        }
        None => None,
    };
    match (&task.spec.op, managed) {
        (TaskOp::ShareCreate, Some(m)) => {
            let made = m
                .host
                .create_subvolume(&m.fs, m.id, share.spec.quota_bytes)
                .await
                .map_err(|e| e.to_string())?;
            // 앞 시도가 다른 제한으로 만들었을 수 있다(있는 subvolume은 `create`가 제한을 바꾸지 않는다).
            m.resize(&share).await?;
            ready(ctx, share.id, |s| {
                s.path = Some(made.path.clone());
                s.used_bytes = Some(made.bytes_used);
            })
            .await
        }
        (TaskOp::ShareCreate, None) => {
            ctx.storage
                .create_share(&pool, share.id)
                .await
                .map_err(|e| e.to_string())?;
            ready(ctx, share.id, |_| {}).await
        }
        (TaskOp::ShareUpdate, Some(m)) => m.resize(&share).await,
        // 관리자 키가 없는 풀에는 바꿀 제한이 없다.
        (TaskOp::ShareUpdate, None) => Ok(()),
        (TaskOp::ShareDelete, managed) => {
            match managed {
                Some(m) => m.delete().await?,
                None => ctx
                    .storage
                    .delete_share(&pool, share.id)
                    .await
                    .map_err(|e| e.to_string())?,
            }
            forget(ctx, &share).await
        }
        (TaskOp::ShareSnapshotCreate { name, scheduled }, Some(m)) => {
            m.snapshot(ctx, &share, name, *scheduled).await
        }
        (TaskOp::ShareSnapshotDelete { name }, Some(m)) => m.remove_snapshot(ctx, name).await,
        _ => Err("snapshots need a CephFS file system that Orbivisor manages".into()),
    }
}

async fn ready(ctx: &Ctx, id: Uuid, fill: impl Fn(&mut ShareStatus)) -> Result<(), String> {
    update_status(&ctx.cluster, id, |s| {
        s.ready = true;
        fill(s);
        true
    })
    .await
    .map_err(|e| e.to_string())
}

/// 기록을 지운다.
async fn forget(ctx: &Ctx, share: &SharedFolder) -> Result<(), String> {
    ctx.cluster
        .delete::<ShareSpec>(share.id, None)
        .await
        .map_err(|e| e.to_string())?;
    crate::permissions::drop_orphans(&ctx.cluster).await;
    Ok(())
}

impl Managed<'_> {
    async fn resize(&self, share: &SharedFolder) -> Result<(), String> {
        self.host
            .resize_subvolume(&self.fs, self.id, share.spec.quota_bytes)
            .await
            .map_err(|e| e.to_string())
    }

    /// 스냅샷까지 지운다. 기록이 아니라 Ceph의 목록을 본다(만들고 적기 전에 끊긴 것이 있을 수 있다).
    async fn delete(&self) -> Result<(), String> {
        let text = |e: orbivisor_driver::ceph::host::CephError| e.to_string();
        for name in self
            .host
            .subvolume_snapshots(&self.fs, self.id)
            .await
            .map_err(text)?
        {
            self.host
                .remove_subvolume_snapshot(&self.fs, self.id, &name)
                .await
                .map_err(text)?;
        }
        self.host
            .remove_subvolume(&self.fs, self.id)
            .await
            .map_err(text)
    }

    async fn snapshot(
        &self,
        ctx: &Ctx,
        share: &SharedFolder,
        name: &str,
        scheduled: bool,
    ) -> Result<(), String> {
        let mut taken = share.status.snapshots.len();
        if scheduled && taken >= MAX_SNAPSHOTS {
            // 보존 수를 줄였거나 앞에서 지우지 못해 남은 것을 먼저 지운다.
            self.trim(ctx).await?;
            taken = ctx
                .cluster
                .get::<ShareSpec>(self.id)
                .map_err(|e| e.to_string())?
                .map_or(0, |s| s.status.snapshots.len());
        }
        if taken >= MAX_SNAPSHOTS {
            return Err(format!(
                "a shared folder can have at most {MAX_SNAPSHOTS} snapshots"
            ));
        }
        self.host
            .snapshot_subvolume(&self.fs, self.id, name)
            .await
            .map_err(|e| e.to_string())?;
        let made = ShareSnapshot {
            name: name.to_string(),
            created_at: now_ms(),
            scheduled,
        };
        update_status(&ctx.cluster, self.id, |s| {
            if s.snapshots.iter().any(|x| x.name == made.name) {
                return false;
            }
            s.snapshots.push(made.clone());
            true
        })
        .await
        .map_err(|e| e.to_string())?;
        if scheduled {
            self.trim(ctx).await?;
        }
        Ok(())
    }

    /// 일정이 만든 것 가운데 `keep`을 넘은 오래된 것을 지운다.
    async fn trim(&self, ctx: &Ctx) -> Result<(), String> {
        let share = ctx
            .cluster
            .get::<ShareSpec>(self.id)
            .map_err(|e| e.to_string())?;
        for name in share.iter().flat_map(surplus) {
            self.remove_snapshot(ctx, &name).await?;
        }
        Ok(())
    }

    async fn remove_snapshot(&self, ctx: &Ctx, name: &str) -> Result<(), String> {
        self.host
            .remove_subvolume_snapshot(&self.fs, self.id, name)
            .await
            .map_err(|e| e.to_string())?;
        update_status(&ctx.cluster, self.id, |s| {
            let before = s.snapshots.len();
            s.snapshots.retain(|x| x.name != name);
            s.snapshots.len() != before
        })
        .await
        .map_err(|e| e.to_string())
    }
}

/// 일정이 만든 스냅샷 가운데 `keep`을 넘은 오래된 것들의 이름
fn surplus(share: &SharedFolder) -> Vec<String> {
    let Some(plan) = share.spec.snapshots else {
        return Vec::new();
    };
    let list = &share.status.snapshots;
    let mut made: Vec<_> = list.iter().filter(|s| s.scheduled).collect();
    made.sort_by_key(|s| std::cmp::Reverse(s.created_at));
    made.iter()
        .skip(usize::from(plan.keep))
        .map(|s| s.name.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use orbivisor_types::resource::Resource;
    use orbivisor_types::share::ShareSnapshots;

    use super::*;

    #[test]
    fn only_old_scheduled_snapshots_are_surplus() {
        let snap = |name: &str, created_at, scheduled| ShareSnapshot {
            name: name.into(),
            created_at,
            scheduled,
        };
        let mut share: SharedFolder = Resource::new(
            "docs",
            ShareSpec {
                folder: None,
                pool: "files".into(),
                quota_bytes: None,
                snapshots: Some(ShareSnapshots {
                    every_hours: 1,
                    keep: 2,
                }),
            },
        );
        share.status.snapshots = vec![
            snap("by-hand", 1, false),
            snap("a", 2, true),
            snap("d", 5, true),
            snap("b", 3, true),
            snap("c", 4, true),
        ];
        assert_eq!(surplus(&share), ["b", "a"]);
        share.spec.snapshots = None;
        assert!(surplus(&share).is_empty());
    }
}
