//! S3 버킷 관리자(계획 195 2부): 답하는 게이트웨이 가운데 id가 가장 작은 노드가 버킷마다 쓰는 크기를 상태에 적고, 손으로 바꾼 정책·설정·제한을
//! Raft의 스펙대로 되돌린다. 끊긴 만들기와 지우기는 실패로 적는다. 만들다 만 접근 키와 겹침이 끝난 옛 키도 지운다. 비밀 키는 다루지 않는다.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use orbivisor_types::audit::AuditTarget;
use orbivisor_types::bucket::{BucketKey, BucketSpec, S3Bucket};
use orbivisor_types::ceph::{CephAdminOp, S3BucketUsage};
use orbivisor_types::task::{TaskSpec, now_ms};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::audit::system_entry;
use crate::buckets::{change, gateway_node, update_status};
use crate::s3_agent::S3Gateway;
use crate::state::AppState;
use crate::tasks::bucket::Buckets;

/// 쓰는 크기를 읽는 간격
pub const BUCKET_KEEPER_INTERVAL: Duration = Duration::from_secs(300);
/// 이만큼의 고리마다 되돌린다.
const PUT_BACK_EVERY: u32 = 2;
/// 만들기 시작한 지 이만큼 지난 키는 만들다 만 것이다.
const UNFINISHED_MS: u64 = 600_000;
const INTERRUPTED: &str = "the task stopped before it finished; try again";

/// 모든 노드에서 띄운다.
pub struct BucketKeeper {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl BucketKeeper {
    pub fn spawn(state: Arc<AppState>, gateway: Arc<S3Gateway>, every: Duration) -> Self {
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run(state, gateway, every, rx)),
        }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

async fn run(
    state: Arc<AppState>,
    gateway: Arc<S3Gateway>,
    every: Duration,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut interval = tokio::time::interval(every);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut round = 0u32;
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
        }
        let work = keep(&state, &gateway, round.is_multiple_of(PUT_BACK_EVERY));
        tokio::select! {
            _ = &mut shutdown => return,
            done = Box::pin(work) => if let Err(e) = done {
                tracing::warn!(error = %e, "cannot look after the S3 buckets");
            }
        }
        round = round.wrapping_add(1);
    }
}

async fn keep(state: &AppState, gateway: &S3Gateway, put_back: bool) -> Result<(), String> {
    let cluster = &state.cluster;
    // S3를 켜지 않았거나 다른 노드의 일이면 여기서 끝난다.
    if gateway_node(cluster).ok() != Some(state.node) || crate::restore_hold::active(cluster) {
        return Ok(());
    }
    let Some(host) = state.ceph.as_deref() else {
        return Ok(());
    };
    let text = |e: orbivisor_cluster::ClusterError| e.to_string();
    let (_, mut list) = cluster.list::<BucketSpec>().map_err(text)?;
    if list.is_empty() {
        return Ok(());
    }
    let (_, tasks) = cluster.list::<TaskSpec>().map_err(text)?;
    let busy: BTreeSet<Uuid> = tasks
        .iter()
        .filter(|t| t.spec.op.is_bucket() && !t.status.state.is_finished())
        .map(|t| t.spec.target)
        .collect();
    // 만들거나 지우다 끊겨 까닭을 적지 못한 버킷: 끝나지 않는 "생성 중"이나 "삭제 중"으로 두지 않는다.
    let cut = |b: &&S3Bucket| {
        (!b.status.ready || b.status.deleting) && b.status.error.is_none() && !busy.contains(&b.id)
    };
    for bucket in list.iter().filter(cut) {
        update_status(cluster, bucket.id, |s| {
            let cut = (!s.ready || s.deleting) && s.error.is_none();
            if cut {
                s.error = Some(INTERRUPTED.into());
            }
            cut
        })
        .await
        .map_err(text)?;
    }
    list.retain(|b| b.status.ready && !b.status.deleting);
    if list.is_empty() {
        return Ok(());
    }
    let buckets = Buckets {
        cluster,
        node: state.node,
        host,
        gateway,
        peers: state.peers.as_deref(),
    };
    let reply = buckets.admin(CephAdminOp::S3Buckets).await?;
    let known: HashMap<&str, &S3BucketUsage> =
        reply.buckets.iter().map(|b| (b.name.as_str(), b)).collect();
    for bucket in &list {
        let Some(now) = known.get(bucket.name.as_str()) else {
            continue;
        };
        update_status(cluster, bucket.id, |s| {
            let used = (Some(now.bytes), Some(now.objects));
            let changed = (s.used_bytes, s.objects) != used;
            (s.used_bytes, s.objects) = used;
            changed
        })
        .await
        .map_err(text)?;
    }
    if !put_back {
        return Ok(());
    }
    for bucket in list.iter().filter(|b| !busy.contains(&b.id)) {
        let known = known.get(bucket.name.as_str()).copied();
        let error = settle(state, &buckets, bucket, known).await.err();
        if let Some(e) = &error {
            tracing::warn!(bucket = %bucket.name, error = %e, "cannot keep a bucket as declared");
        }
        update_status(cluster, bucket.id, |s| {
            let changed = !s.deleting && s.error != error;
            if changed {
                s.error = error.clone();
            }
            changed
        })
        .await
        .map_err(text)?;
    }
    Ok(())
}

/// 이제 지울 키인지: 만들다 만 것이거나, 교체로 물러나 기한이 지난 것
fn finished(key: &BucketKey, now: u64) -> bool {
    match key.access_key {
        None => now >= key.created_at + UNFINISHED_MS,
        Some(_) => key.replaced && key.expires_at.is_some_and(|t| t <= now),
    }
}

/// `bucket`을 마지막으로 맞춘 뒤에 저절로 달라질 일이 있었는지. 그러면 고친 것은 누가 손으로 바꾼 것이 아니다.
fn moved_on(bucket: &S3Bucket, now: u64) -> bool {
    let Some(applied) = bucket.status.applied_at else {
        return true;
    };
    let mut ends = bucket.spec.keys.iter().filter_map(|k| k.expires_at);
    bucket.status.error.is_some() || ends.any(|t| applied <= t && t <= now)
}

/// 끝난 키를 지우고 버킷을 스펙대로 맞춘다. 손으로 바꾼 것을 되돌렸으면 감사에 남긴다.
async fn settle(
    state: &AppState,
    buckets: &Buckets<'_>,
    bucket: &S3Bucket,
    known: Option<&S3BucketUsage>,
) -> Result<(), String> {
    let record = |action: &str, detail: String| {
        let target = AuditTarget {
            kind: "buckets".into(),
            key: bucket.name.clone(),
        };
        state.audit.record(system_entry(action, target, detail));
    };
    let now = now_ms();
    for key in bucket.spec.keys.iter().filter(|k| finished(k, now)) {
        // 사용자를 먼저 지운다. 여기서 멈춰도 이름이 남아 다시 지울 수 있다.
        let uid = key.uid.clone();
        buckets.admin(CephAdminOp::S3UserRemove { uid }).await?;
        change(&state.cluster, bucket.id, |b| {
            b.spec.keys.retain(|k| k.uid != key.uid);
            Ok(())
        })
        .await
        .map_err(|e| e.message)?;
        record(
            "bucket.key-removed",
            match key.access_key {
                None => format!("removed the unfinished access key {}", key.name),
                Some(_) => format!("removed the rotated access key {}", key.name),
            },
        );
    }
    let changed = buckets.apply(bucket.id, known).await?;
    let same = state
        .cluster
        .get::<BucketSpec>(bucket.id)
        .is_ok_and(|b| b.is_some_and(|b| b.spec == bucket.spec));
    if !changed.is_empty() && same && !moved_on(bucket, now) {
        let what: Vec<&str> = changed.into_iter().collect();
        record(
            "bucket.put-back",
            format!(
                "changed outside Orbivisor and put back: {}",
                what.join(", ")
            ),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use orbivisor_types::resource::Resource;

    use super::*;

    fn key(access_key: Option<&str>, expires_at: Option<u64>, replaced: bool) -> BucketKey {
        BucketKey {
            name: "app".into(),
            uid: BucketKey::new_uid(),
            access_key: access_key.map(Into::into),
            access: Default::default(),
            expires_at,
            sources: Vec::new(),
            disabled: false,
            replaced,
            created_by: "admin".into(),
            created_at: 1_000,
        }
    }

    /// 기한이 지난 것만으로는 지우지 않는다: 사람이 기한을 늘려 다시 쓸 수 있다.
    #[test]
    fn only_unfinished_and_rotated_keys_are_removed() {
        assert!(!finished(
            &key(None, None, false),
            1_000 + UNFINISHED_MS - 1
        ));
        assert!(finished(&key(None, None, false), 1_000 + UNFINISHED_MS));
        assert!(!finished(&key(Some("AK"), Some(5_000), false), 9_000));
        assert!(!finished(&key(Some("AK"), Some(5_000), true), 4_999));
        assert!(finished(&key(Some("AK"), Some(5_000), true), 5_000));
        assert!(!finished(&key(Some("AK"), None, false), u64::MAX));
    }

    /// 기한이 지나 정책에서 빠진 키, 실패했던 맞추기를 이어서 한 것은 손으로 바꾼 것이 아니다.
    #[test]
    fn an_expired_key_is_not_a_change_from_outside() {
        let mut bucket: S3Bucket = Resource::new("logs", BucketSpec::default());
        assert!(moved_on(&bucket, 9_000));
        bucket.status.applied_at = Some(4_000);
        assert!(!moved_on(&bucket, 9_000));
        bucket.spec.keys = vec![key(Some("AK"), Some(5_000), false)];
        assert!(moved_on(&bucket, 9_000));
        assert!(!moved_on(&bucket, 4_999));
        bucket.status.applied_at = Some(6_000);
        assert!(!moved_on(&bucket, 9_000));
        bucket.status.error = Some("x".into());
        assert!(moved_on(&bucket, 9_000));
    }
}
