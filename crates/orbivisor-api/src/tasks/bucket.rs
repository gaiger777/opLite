//! S3 버킷의 Task(계획 195 2부). 게이트웨이 노드에서 버킷 주인의 키로 그 노드의 게이트웨이에 이어, 버킷 하나를 Raft의 스펙대로 통째로
//! 맞춘다. 단계는 모두 멱등이라 도중에 끊겼으면 다시 해서 잇는다. 주인의 키는 메모리에만 있고 로그·Task 오류에 싣지 않는다.

use std::collections::BTreeSet;
use std::time::Duration;

use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_driver::MirrorProgress;
use orbivisor_driver::ceph::CephHost;
use orbivisor_peer::Peers;
use orbivisor_store::backend::s3_admin::{BucketConfig, S3Admin, S3AdminError};
use orbivisor_types::bucket::{BucketKey, BucketSpec, BucketStatus, S3Bucket};
use orbivisor_types::bucket_policy::{OWNER, bucket_policy};
use orbivisor_types::ceph::{
    CEPH_NAME, CephAdminOp, CephAdminReply, CephSpec, S3BucketUsage, S3Keys,
};
use orbivisor_types::task::{Task, TaskOp, now_ms};
use uuid::Uuid;

use super::Ctx;
use super::migrate::write_progress;
use crate::buckets::update_status;
use crate::s3_agent::S3Gateway;

/// 리더를 따라잡기를 기다리는 시간
const CATCH_UP: Duration = Duration::from_secs(10);
/// 비운 버킷에 벽 앞에서 시작한 올리기가 끝나 객체가 다시 생겼을 때 다시 비우는 횟수
const CLEAR_ROUNDS: u32 = 3;

pub(super) async fn perform(ctx: &Ctx, task: &Task) -> Result<(), String> {
    let result = run(ctx, task).await;
    let error = result.as_ref().err().cloned();
    let delete = matches!(task.spec.op, TaskOp::BucketDelete { .. });
    let recorded = update_status(&ctx.cluster, task.spec.target, |s| {
        // 물린 지우기는 Task에만 실패로 남는다. 버킷은 그대로 쓸 수 있다.
        let error = error.clone().filter(|_| !delete || s.deleting || !s.ready);
        let changed = s.error != error;
        s.error = error;
        changed
    });
    if let Err(e) = recorded.await {
        tracing::warn!(error = %e, "cannot record the result of a bucket task");
    }
    result
}

async fn run(ctx: &Ctx, task: &Task) -> Result<(), String> {
    let config = &ctx.config;
    let buckets = Buckets {
        cluster: &ctx.cluster,
        node: config.node,
        host: config.ceph.as_deref().ok_or(NO_GATEWAY)?,
        gateway: config.s3.as_deref().ok_or(NO_GATEWAY)?,
        peers: config.peers.as_deref(),
    };
    let id = task.spec.target;
    match task.spec.op {
        TaskOp::BucketCreate => buckets.create(id).await,
        TaskOp::BucketApply => buckets.apply(id, None).await.map(drop),
        TaskOp::BucketDelete { purge } => {
            let stage = "deleting-bucket";
            write_progress(ctx, task.id, stage, MirrorProgress::default()).await;
            buckets.delete(id, purge).await
        }
        _ => Err("not a bucket task".into()),
    }
}

const NO_GATEWAY: &str = "this node cannot run the S3 gateway";
const GONE: &str = "the bucket does not exist any more";

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// 이 노드의 게이트웨이로 버킷을 다룬다.
pub(crate) struct Buckets<'a> {
    pub cluster: &'a Cluster,
    pub node: Uuid,
    pub host: &'a CephHost,
    pub gateway: &'a S3Gateway,
    pub peers: Option<&'a Peers>,
}

impl Buckets<'_> {
    pub(crate) async fn admin(&self, op: CephAdminOp) -> Result<CephAdminReply, String> {
        let ceph = self.cluster.get_by_name::<CephSpec>(CEPH_NAME);
        let ceph = ceph.map_err(text)?.ok_or("no Ceph cluster is set up")?;
        let host = Some(self.host);
        crate::ceph::run_admin(self.cluster, self.node, host, self.peers, &ceph, &op).await
    }

    /// 버킷 주인의 키. 없으면 주인을 만든다.
    async fn owner(&self) -> Result<S3Keys, String> {
        let uid = || OWNER.to_string();
        let mut reply = self.admin(CephAdminOp::S3UserKey { uid: uid() }).await?;
        if !reply.ok {
            reply = self.admin(CephAdminOp::S3UserCreate { uid: uid() }).await?;
        }
        reply
            .keys
            .ok_or_else(|| "the owner of the buckets has no key".into())
    }

    async fn open(&self, bucket: &str) -> Result<S3Admin, String> {
        self.gateway.bucket(&self.owner().await?, bucket)
    }

    /// 리더가 확인한 지금의 버킷
    async fn now(&self, id: Uuid) -> Result<Option<S3Bucket>, String> {
        self.cluster.read_index(CATCH_UP).await.map_err(text)?;
        self.cluster.get::<BucketSpec>(id).map_err(text)
    }

    async fn create(&self, id: Uuid) -> Result<(), String> {
        let bucket = self.now(id).await?.ok_or(GONE)?;
        let gateway = self.open(&bucket.name).await?;
        let lock = bucket.spec.lock_days.is_some();
        let mut exists = gateway.exists().await.map_err(text)?;
        if exists && !bucket.status.ready {
            if !gateway.is_empty().await.map_err(text)? {
                return Err(format!(
                    "Ceph already has a bucket {:?} with objects in it; it is left as it is",
                    bucket.name
                ));
            }
            // 객체 잠금은 만들 때만 켤 수 있다. 빈 버킷이면 다시 만든다.
            if gateway.has_lock().await.map_err(text)? != lock {
                gateway.delete().await.map_err(text)?;
                exists = false;
            }
        }
        if !exists {
            gateway.create(lock).await.map_err(text)?;
        }
        self.apply(id, None).await?;
        self.record(id, |s| !std::mem::replace(&mut s.ready, true))
            .await
    }

    async fn record(
        &self,
        id: Uuid,
        change: impl FnMut(&mut BucketStatus) -> bool,
    ) -> Result<(), String> {
        let done: Result<(), ClusterError> = update_status(self.cluster, id, change).await;
        done.map_err(text)
    }

    /// 버킷의 설정과 키를 지금의 스펙대로 맞춘다. 맞추는 동안 스펙이 바뀌었으면 다시 한다: 먼저 읽은 스펙으로 늦게 쓴 쪽이 바뀐 것을 되돌려
    /// 놓을 수 있다. 바꾼 것의 이름을 돌려준다. `known`은 게이트웨이가 아는 제한으로, 이미 같으면 다시 걸지 않는다.
    pub(crate) async fn apply(
        &self,
        id: Uuid,
        mut known: Option<&S3BucketUsage>,
    ) -> Result<BTreeSet<&'static str>, String> {
        let mut stopped = BTreeSet::new();
        let mut changed = BTreeSet::new();
        let mut bucket = self.now(id).await?.ok_or(GONE)?;
        loop {
            if bucket.status.deleting {
                return Err("the bucket is being deleted".into());
            }
            // 한 번 걸고 나면 `known`은 옛것이다.
            let done = self.apply_once(&bucket, &mut stopped, known.take());
            let done = done.await;
            let next = self.now(id).await?.ok_or(GONE)?;
            let last = next.spec == bucket.spec && !next.status.deleting;
            match done {
                Ok(names) => changed.extend(names),
                Err(e) if last => return Err(e),
                // 옛 스펙을 반쯤 적었을 수 있다. 지금의 스펙으로 이어서 맞춘다.
                Err(e) => tracing::warn!(bucket = %next.name, error = %e, "applying again"),
            }
            if last {
                break;
            }
            bucket = next;
        }
        let at = now_ms();
        let set = |s: &mut BucketStatus| {
            s.applied_at = Some(at);
            true
        };
        self.record(id, set).await?;
        Ok(changed)
    }

    /// `stopped`는 이 맞추기가 정지한 사용자다. 그사이 다시 살아난 키면 켠다.
    async fn apply_once(
        &self,
        bucket: &S3Bucket,
        stopped: &mut BTreeSet<String>,
        known: Option<&S3BucketUsage>,
    ) -> Result<Vec<&'static str>, String> {
        let spec = &bucket.spec;
        let users = self.switch_users(&spec.keys, stopped).await;
        // 정지하지 못했어도 정책은 맞춘다. 둘 가운데 하나만 되어도 키는 막힌다.
        let gateway = self.open(&bucket.name).await?;
        let mut changed = sync(&gateway, bucket, &spec.keys).await?;
        let limits = (spec.quota_bytes, spec.quota_objects);
        if known.is_none_or(|k| (k.quota_bytes, k.quota_objects) != limits) {
            let quota = CephAdminOp::S3BucketQuota {
                bucket: bucket.name.clone(),
                bytes: spec.quota_bytes,
                objects: spec.quota_objects,
            };
            self.admin(quota).await?;
            changed.push("quota");
        }
        users.map(|()| changed)
    }

    async fn switch_users(
        &self,
        keys: &[BucketKey],
        stopped: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        let now = now_ms();
        for key in keys.iter().filter(|k| k.access_key.is_some()) {
            let on = key.live(now);
            if on && !stopped.contains(&key.uid) {
                continue;
            }
            let uid = key.uid.clone();
            self.admin(CephAdminOp::S3UserEnable { uid, on }).await?;
            match on {
                true => stopped.remove(&key.uid),
                false => stopped.insert(key.uid.clone()),
            };
        }
        Ok(())
    }

    /// 버킷과 그 키의 사용자를 지우고 기록을 지운다. `purge`가 아니거나 객체 잠금이 켜진 버킷은 비어 있을 때만 지운다: 비어 있지 않으면
    /// 그대로 두고 지우기를 물린다.
    async fn delete(&self, id: Uuid, purge: bool) -> Result<(), String> {
        let Some(bucket) = self.now(id).await? else {
            return Ok(());
        };
        if bucket.status.error.is_some() {
            self.record(id, |s| s.error.take().is_some()).await?;
        }
        let purge = purge && bucket.spec.lock_days.is_none() && bucket.status.ready;
        let checked = match bucket.status.ready {
            true => self.check_delete(&bucket, purge).await,
            false => self.check_unready(&bucket).await,
        };
        let gateway = match checked {
            Ok(gateway) => gateway,
            Err(e) => return self.release(id, e).await,
        };
        if let Some(gateway) = gateway {
            // 지우는 동안 새로 올리지 못하게 어느 키도 통과하지 못하는 정책을 건다.
            let wall = bucket_policy(&bucket.name, &[], now_ms());
            gateway.set_policy(&wall).await.map_err(text)?;
            if !empty_out(&gateway, purge).await? {
                return self.release(id, S3AdminError::NotEmpty.to_string()).await;
            }
        }
        for key in &bucket.spec.keys {
            let uid = key.uid.clone();
            self.admin(CephAdminOp::S3UserRemove { uid }).await?;
        }
        let gone = self.cluster.delete::<BucketSpec>(id, None).await;
        gone.map_err(text)?;
        crate::permissions::drop_orphans(self.cluster).await;
        Ok(())
    }

    /// 지울 버킷. 게이트웨이에 없으면 None이고, 비우지 않고는 지울 수 없으면 오류다.
    async fn check_delete(
        &self,
        bucket: &S3Bucket,
        purge: bool,
    ) -> Result<Option<S3Admin>, String> {
        let gateway = self.open(&bucket.name).await?;
        if !gateway.exists().await.map_err(text)? {
            return Ok(None);
        }
        if !purge && !gateway.is_empty().await.map_err(text)? {
            return Err(S3AdminError::NotEmpty.to_string());
        }
        Ok(Some(gateway))
    }

    /// 만들기를 끝내지 못한 버킷. 그 안의 객체는 이 기록의 것이 아니므로 비어 있을 때만 지우고, 아니면 기록만 지운다.
    async fn check_unready(&self, bucket: &S3Bucket) -> Result<Option<S3Admin>, String> {
        let gateway = self.open(&bucket.name).await?;
        let ours = match gateway.exists().await {
            Ok(true) => gateway.is_empty().await.map_err(text)?,
            // 다른 사용자의 버킷이다.
            Ok(false) | Err(S3AdminError::Refused(_)) => false,
            Err(e) => return Err(text(e)),
        };
        Ok(ours.then_some(gateway))
    }

    /// `why` 때문에 지우기를 물린다. 앞서 끊긴 지우기가 걸어 둔 벽도 걷는다.
    async fn release(&self, id: Uuid, why: String) -> Result<(), String> {
        self.record(id, |s| std::mem::take(&mut s.deleting)).await?;
        if self.now(id).await?.is_some_and(|b| b.status.ready)
            && let Err(e) = self.apply(id, None).await
        {
            tracing::warn!(error = %e, "cannot open a bucket again that is not deleted");
        }
        Err(why)
    }
}

/// 버킷의 설정을 스펙대로, 정책을 키 `keys`대로 맞춘다.
async fn sync(
    gateway: &S3Admin,
    bucket: &S3Bucket,
    keys: &[BucketKey],
) -> Result<Vec<&'static str>, String> {
    let spec = &bucket.spec;
    let changed = gateway
        .sync(&BucketConfig {
            policy: &bucket_policy(&bucket.name, keys, now_ms()),
            versioning: spec.versioning,
            lock_days: spec.lock_days,
            lifecycle: &spec.lifecycle_xml(),
        })
        .await
        .map_err(text)?;
    if !changed.is_empty() {
        tracing::info!(bucket = %bucket.name, ?changed, "updated a bucket");
    }
    Ok(changed)
}

/// 벽을 친 버킷을 지운다. `purge`면 비우면서 지우고, 아니면 비어 있지 않을 때 거짓이다.
async fn empty_out(gateway: &S3Admin, purge: bool) -> Result<bool, String> {
    let mut last = Vec::new();
    for _ in 0..CLEAR_ROUNDS {
        if purge {
            loop {
                let page = gateway.clear_page().await.map_err(text)?;
                if page.is_empty() {
                    break;
                }
                if page == last {
                    return Err("the gateway keeps listing objects that were deleted".into());
                }
                last = page;
            }
        } else if !gateway.is_empty().await.map_err(text)? {
            // 끝나지 않은 나눠 올리기는 지우기를 막지 않으므로 따로 본다.
            return Ok(false);
        }
        match gateway.delete().await {
            Ok(()) => return Ok(true),
            Err(S3AdminError::NotEmpty) => {}
            Err(e) => return Err(text(e)),
        }
    }
    if purge {
        return Err("objects keep appearing in the bucket; try again later".into());
    }
    Ok(false)
}
