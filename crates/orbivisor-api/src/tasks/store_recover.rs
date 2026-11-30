//! S3 저장소의 시점 되돌리기 Task `backup-store-recover`(계획 78 설계 §4.2). 버전 관리를 켠 버킷에서 키마다 `before`
//! 시점의 상태로 돌린다([`plan`]): 옛 버전을 현재로 복사하고(`CopyObject ?versionId`), 그 뒤에 생긴 메타데이터 키는
//! 버전 없이 지워 지우기 표식으로 가린다. 청크부터 되살리고 매니페스트를 다룬다. 끝나면 저장소의 Backup 리소스를 맞춘다
//! (되살린 매니페스트는 Backup을 만들거나 `failed`를 `ready`로 되살리고, 없어진 매니페스트의 잠기지 않은 Backup은
//! `failed`). `dry_run`이면 바꾸지 않고 센다.
//!
//! 리뷰 1: 이 클러스터의 Backup 리소스(어떤 phase든, 어느 저장소든 — 별칭 저장소로 붙여도)가 가진 스냅샷 키는 가리지 않는다
//! (되살리기만). `owner.json`(주인은 지금 Raft의 사실)과 `gc/`는 건드리지 않는다. 나열·고르기는 잠금 없이 하고, 적용할
//! 때만 저장소의 쓰기 잠금을 쥔다(GC와 같은 `gc`·`sweeping`, `purpose: recover` — 커밋 구간이 빌 때 쥐고 그동안 새
//! 매니페스트를 쓰지 않으며, 다른 GC는 시작하지 못한다). 쥔 뒤 저장소를 쓰는 일이 있으면([`stores::store_busy`]) 실패한다.
//! 리뷰 2 I1: 나열하는 사이 끝난 GC(쓸기)나 검증(`bad/`로 옮기기)은 고른 결과를 낡게 만든다(있다고 본 청크가 이미 없다).
//! 나열 앞에 `sweep_epoch`를 적어 두고 잠금을 쥘 때 바뀌었거나, 잠금 뒤 `bad/`에 나열 때 없던 키가 있으면 실패한다
//! (다시 하라는 문구 — 청크만 다시 나열하면 잠금을 몇 시간 쥐어 백업을 막는다).
//! 결과는 저장소 `status.last_recover`에 둔다(Task에는 결과 칸이 없다).

use std::collections::{BTreeMap, HashSet};

use futures_util::{StreamExt, TryStreamExt};
use orbivisor_driver::MirrorProgress;
use orbivisor_store::StoreError;
use orbivisor_store::backend::{Backend, BucketProtection};
use orbivisor_store::format::manifest::MANIFEST_NAME;
use orbivisor_types::backup::{BackupPhase, BackupSpec};
use orbivisor_types::backup_store::{
    BackupStore, BackupStoreSpec, BackupStoreStatus, BucketVersioning, GcPhase, GcPurpose, GcRun,
    StoreBackend, StorePhase,
};
use orbivisor_types::store_recover::{
    ObjectVersion, RecoverAction, RecoverResult, RecoverStep, RecoverSummary, plan, present_after,
    snapshot_backup,
};
use orbivisor_types::task::Task;
use uuid::Uuid;

use super::Ctx;
use super::backup_store::{Step, update_store};
use super::migrate::write_progress;
use super::snapshot::now_secs;
use super::store_tasks::{LOCKED_STAYS, reconcile_backups};
use crate::stores;

/// 진행률을 적는 간격(키 수)
const PROGRESS_EVERY: u64 = 1000;

/// 나열하는 사이 GC·검증이 청크를 지우거나 옮겼다(리뷰 2 I1).
const CHANGED: &str = "a GC or a verification removed chunks from the store while recover was listing it; \
                       recover again (pause the store's GC and verification schedules if this keeps happening)";

/// 되돌리지 않는 키: GC 실행 표식(`gc/` — 그 실행마다 하나, 지난 실행의 것을 되살릴 까닭이 없다), 주인 표식(`owner.json`
/// — 지금 주인은 Raft의 사실이다. 넘겨받은 뒤 되돌려도 옛 주인으로 돌아가지 않는다, 리뷰 1 B S2)
fn ignored(key: &str) -> bool {
    key.starts_with("gc/") || key == "owner.json"
}

/// 이 클러스터의 Backup 리소스 id(어떤 phase든, 어느 저장소든). 이 id의 스냅샷 키는 가리지 않는다.
fn owned_backups(ctx: &Ctx) -> Result<HashSet<Uuid>, String> {
    let (_, all) = ctx
        .cluster
        .list::<BackupSpec>()
        .map_err(|e| e.to_string())?;
    Ok(all.into_iter().map(|b| b.id).collect())
}

/// 가리게 된 키가 이 클러스터의 Backup 스냅샷이면 그대로 둔다(`Keep`으로 바꾼 것인가).
fn spare(key: &str, action: &RecoverAction, owned: &HashSet<Uuid>) -> bool {
    *action == RecoverAction::Hide && snapshot_backup(key).is_some_and(|b| owned.contains(&b))
}

/// 사람이 읽는 시각(RFC 3339, 읽지 못하면 유닉스 초)
fn rfc3339(t: u64) -> String {
    time::OffsetDateTime::from_unix_timestamp(t as i64)
        .ok()
        .and_then(|d| {
            d.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_else(|| t.to_string())
}

/// 저장소의 쓰기 잠금을 쥔다(GC의 쓸기 잠금과 같다 — 커밋 구간·검증의 옮기기가 빌 때). 이 Task가 이미 쥐었으면 그대로.
/// `epoch`는 나열 앞에 본 `sweep_epoch`다 — 그사이 쓸기가 있었으면 실패한다(리뷰 2 I1).
async fn lock(ctx: &Ctx, task: Uuid, store: Uuid, epoch: u64) -> Result<(), String> {
    let now = now_secs();
    update_store(ctx, store, |s| {
        match &s.gc {
            Some(g) if g.task == task => return Ok(Step::Skip),
            Some(g) => {
                return Err(format!(
                    "a GC (task {}) is running on the store; recover when it has finished",
                    g.task
                ));
            }
            None => {}
        }
        if s.sweeping || s.quarantining.is_some() || !s.committing.is_empty() {
            return Ok(Step::Wait);
        }
        if s.sweep_epoch != epoch {
            return Err(CHANGED.to_string());
        }
        s.gc = Some(GcRun {
            task,
            started_at: now,
            marker_at: now,
            phase: GcPhase::Sweep,
            purpose: GcPurpose::Recover,
        });
        s.sweeping = true;
        s.sweep_epoch += 1;
        Ok(Step::Write)
    })
    .await
    .map(|_| ())
}

/// 이 Task가 쥔 쓰기 잠금을 놓고 결과를 적는다(`result`가 있으면).
async fn release(ctx: &Ctx, task: Uuid, store: Uuid, result: Option<RecoverResult>) {
    let r = update_store(ctx, store, |s: &mut BackupStoreStatus| {
        let mut changed = false;
        if s.gc.as_ref().is_some_and(|g| g.task == task) {
            s.gc = None;
            s.sweeping = false;
            changed = true;
        }
        if let Some(r) = &result
            && s.last_recover.as_ref() != Some(r)
        {
            s.last_recover = Some(r.clone());
            changed = true;
        }
        Ok(if changed { Step::Write } else { Step::Skip })
    })
    .await;
    if let Err(e) = r {
        tracing::warn!(store = %store, error = %e, "cannot release the recover lock; the janitor will");
    }
}

/// 버킷 버전 관리가 켜져 있는지 다시 본다(API가 본 뒤 꺼졌을 수 있다).
async fn check_versioned(res: &BackupStore, backend: &dyn Backend) -> Result<(), String> {
    let p = backend
        .protection()
        .await
        .map_err(|e| stores::store_error(&res.name, e))?;
    match p {
        Some(BucketProtection {
            versioning: BucketVersioning::Enabled,
            ..
        }) => Ok(()),
        _ => Err(format!(
            "backup store {:?}: bucket versioning is not enabled; there are no old versions to recover",
            res.name
        )),
    }
}

/// 나열·고르기의 결과
#[derive(Default)]
struct Survey {
    summary: RecoverSummary,
    /// 바꿀 키만(청크가 수백만이어도 공격이 바꾼 만큼만 쥔다)
    todo: Vec<(String, RecoverAction)>,
    /// 할 일을 한 뒤 매니페스트가 있을 backup id
    manifests: HashSet<Uuid>,
    /// 나열 때 (지우기 표식이 아닌) 지금 버전이 있던 `bad/` 키(리뷰 2 I1 — 검증이 옮긴 청크)
    bad: HashSet<String>,
}

impl Survey {
    fn decide(&mut self, key: String, group: &[ObjectVersion], before: u64, owned: &HashSet<Uuid>) {
        if key.starts_with("bad/") && present_after(group, &RecoverAction::Skip) {
            self.bad.insert(key.clone());
        }
        let mut action = if ignored(&key) {
            RecoverAction::Skip
        } else {
            plan(group, before)
        };
        if spare(&key, &action, owned) {
            action = RecoverAction::Keep;
            self.summary.skipped_owned += 1;
        }
        self.summary.record(&key, &action);
        if key.ends_with(&format!("/{MANIFEST_NAME}"))
            && let Some(b) = snapshot_backup(&key)
            && present_after(group, &action)
        {
            self.manifests.insert(b);
        }
        if matches!(action, RecoverAction::Restore(_) | RecoverAction::Hide) {
            self.todo.push((key, action));
        }
    }
}

/// 버전을 모두 나열해 키마다 할 일을 고른다(잠금 없이). 한 쪽 안의 차례에 기대지 않는다(리뷰 1 I4): 쪽마다 키로 모으고,
/// 쪽의 마지막 키는 다음 쪽에 이어질 수 있어 다음 쪽까지 들고 간다.
async fn survey(
    ctx: &Ctx,
    task: Uuid,
    backend: &dyn Backend,
    before: u64,
    owned: &HashSet<Uuid>,
) -> Result<Survey, StoreError> {
    let mut out = Survey::default();
    let mut pending: BTreeMap<String, Vec<ObjectVersion>> = BTreeMap::new();
    let mut token = None;
    loop {
        let page = backend.list_versions("", token).await?;
        let last = page.versions.iter().map(|v| v.key.clone()).max();
        for v in page.versions {
            pending.entry(v.key.clone()).or_default().push(v);
        }
        let done = match (&page.next, last) {
            // 마지막 키보다 앞의 키는 끝났다.
            (Some(_), Some(last)) => {
                let carry = pending.split_off(&last);
                std::mem::replace(&mut pending, carry)
            }
            (Some(_), None) => BTreeMap::new(),
            (None, _) => std::mem::take(&mut pending),
        };
        for (key, group) in done {
            out.decide(key, &group, before, owned);
            if out.summary.keys.is_multiple_of(PROGRESS_EVERY) {
                let p = MirrorProgress {
                    done_bytes: out.summary.keys,
                    total_bytes: 0,
                };
                write_progress(ctx, task, "listing", p).await;
            }
        }
        match page.next {
            Some(t) => token = Some(t),
            None => break,
        }
    }
    for (key, group) in std::mem::take(&mut pending) {
        out.decide(key, &group, before, owned);
    }
    Ok(out)
}

/// 지금 (지우기 표식이 아닌) 버전이 있는 `bad/` 키
async fn quarantined(backend: &dyn Backend) -> Result<HashSet<String>, StoreError> {
    let mut groups: BTreeMap<String, Vec<ObjectVersion>> = BTreeMap::new();
    let mut token = None;
    loop {
        let page = backend.list_versions("bad/", token).await?;
        for v in page.versions {
            groups.entry(v.key.clone()).or_default().push(v);
        }
        match page.next {
            Some(t) => token = Some(t),
            None => break,
        }
    }
    Ok(groups
        .into_iter()
        .filter(|(_, g)| present_after(g, &RecoverAction::Skip))
        .map(|(k, _)| k)
        .collect())
}

/// 고른 일을 한다: 청크를 먼저 모두 되살리고 그다음 매니페스트·인덱스·키(매니페스트가 보일 때 청크가 있다).
async fn apply(
    ctx: &Ctx,
    task: Uuid,
    backend: &dyn Backend,
    todo: Vec<(String, RecoverAction)>,
) -> Result<(), StoreError> {
    let total = todo.len() as u64;
    let (chunks, rest): (Vec<_>, Vec<_>) = todo
        .into_iter()
        .partition(|(k, _)| k.starts_with("chunks/"));
    let mut done = 0u64;
    for batch in [chunks, rest] {
        let mut results = futures_util::stream::iter(batch)
            .map(|(key, action)| async move {
                match action {
                    RecoverAction::Restore(v) => backend.copy_version(&key, &v).await,
                    RecoverAction::Hide => backend.delete(&key).await,
                    RecoverAction::Keep | RecoverAction::Skip => Ok(()),
                }
            })
            .buffer_unordered(backend.max_streams().max(1));
        while results.try_next().await?.is_some() {
            done += 1;
            if done.is_multiple_of(PROGRESS_EVERY) || done == total {
                let p = MirrorProgress {
                    done_bytes: done,
                    total_bytes: total,
                };
                write_progress(ctx, task, "recovering", p).await;
            }
        }
    }
    Ok(())
}

/// 되돌리기(§4.2). 나열 → 고르기 → (미리 보기가 아니면) 잠금 → 다시 확인 → 되살리기·가리기 → Backup 맞추기 → 잠금을 놓고
/// `last_recover`를 적는다. 결과 문구에 메타데이터 검증을 권한다.
pub(super) async fn run(
    ctx: &Ctx,
    task: &Task,
    before: u64,
    dry_run: bool,
) -> Result<Option<String>, String> {
    let res = ctx
        .cluster
        .get::<BackupStoreSpec>(task.spec.target)
        .map_err(|e| e.to_string())?
        .ok_or("backup store was deleted")?;
    if res.status.phase != StorePhase::Ready {
        return Err(format!("backup store {:?} is not ready", res.name));
    }
    if res.spec.read_only {
        return Err(format!("backup store {:?} is read-only", res.name));
    }
    if !matches!(res.spec.backend, StoreBackend::S3(_)) {
        return Err(format!(
            "backup store {:?} is not an S3 store; only versioned S3 buckets can be recovered",
            res.name
        ));
    }
    // 저장소를 열지 않고(키 확인 없이) 백엔드로 한다 — 공격자가 `store.json`을 덮어썼어도 되돌린다.
    let backend =
        stores::open_backend(&ctx.cluster, &res, ctx.config.node, &ctx.config.mount_root)?;
    check_versioned(&res, backend.as_ref()).await?;
    let started_at = now_secs();
    let outcome = recover(ctx, task, &res, backend.as_ref(), before, dry_run).await;
    let result = outcome
        .as_ref()
        .ok()
        .map(|(summary, created, failed, _)| RecoverResult {
            task: task.id,
            before,
            dry_run,
            started_at,
            finished_at: now_secs(),
            summary: summary.clone(),
            backups_created: *created,
            backups_failed: *failed,
            error: None,
        });
    release(ctx, task.id, res.id, result).await;
    let (summary, created, failed, stayed) = outcome?;
    let at = rfc3339(before);
    let kept = if summary.skipped_owned > 0 {
        format!(
            "; kept {} key(s) of backups this cluster still has",
            summary.skipped_owned
        )
    } else {
        String::new()
    };
    Ok(Some(if dry_run {
        format!(
            "dry run: recovering to {at} would restore {} and hide {} of {} keys{kept}; {} backup(s) would be missing from the store",
            summary.restore,
            summary.hide,
            summary.keys,
            summary.backups_missing.len()
        )
    } else {
        let locked = if stayed > 0 {
            format!("; {stayed} locked backup(s) are missing from the store but stay ready")
        } else {
            String::new()
        };
        format!(
            "recovered to {at}: restored {} and hid {} of {} keys{kept}; {created} backup(s) came back, {} were revived and {failed} \
             are no longer in the store{locked}; run a metadata verification of the store to check the backups",
            summary.restore,
            summary.hide,
            summary.keys,
            summary.backups_revived.len()
        )
    }))
}

/// 몸통: (셈, 만든 Backup 수, `failed`로 둔 Backup 수, 잠겨 `ready`로 둔 Backup 수). 미리 보기가 아니면 적용 앞에 잠금을 쥔다(놓기는 [`run`]·[`failed`]).
async fn recover(
    ctx: &Ctx,
    task: &Task,
    res: &BackupStore,
    backend: &dyn Backend,
    before: u64,
    dry_run: bool,
) -> Result<(RecoverSummary, u64, u64, u64), String> {
    let fail = |e: StoreError| stores::store_error(&res.name, e);
    let busy = |except| {
        stores::store_busy(&ctx.cluster, res, except)
            .map(|w| w.map(|why| format!("{why}; recover when it has finished")))
    };
    // 나열 앞에 본 쓸기 세대(리뷰 2 I1). 지금 GC·검증이 돌고 있으면 나열하기 전에 실패한다(미리 보기는 읽기만 한다).
    let epoch = res.status.sweep_epoch;
    if !dry_run && let Some(why) = busy(Some(task.id))? {
        return Err(why);
    }
    let owned = owned_backups(ctx)?;
    let Survey {
        mut summary,
        mut todo,
        manifests,
        bad,
    } = survey(ctx, task.id, backend, before, &owned)
        .await
        .map_err(fail)?;
    // 저장소가 그 시점에 없었다(`store.json`을 가리게 된다) — 저장소를 통째로 지우게 된다.
    if todo
        .iter()
        .any(|(k, a)| k == "store.json" && *a == RecoverAction::Hide)
    {
        return Err(format!(
            "backup store {:?} did not exist at {}; pick a later point",
            res.name,
            rfc3339(before)
        ));
    }
    if dry_run {
        let (_, all) = ctx
            .cluster
            .list::<BackupSpec>()
            .map_err(|e| e.to_string())?;
        summary.backups_missing = all
            .into_iter()
            .filter(|b| {
                b.spec.store.as_deref() == Some(res.name.as_str())
                    && b.status.phase == BackupPhase::Ready
                    && !manifests.contains(&b.id)
            })
            .map(|b| b.name)
            .collect();
        return Ok((summary, 0, 0, 0));
    }
    if let Some(why) = busy(Some(task.id))? {
        return Err(why);
    }
    lock(ctx, task.id, res.id, epoch).await?;
    // 잠금을 쥐는 사이 시작한 일, 나열한 뒤 생긴 Backup(리뷰 1 B S1·I6)
    if let Some(why) = busy(Some(task.id))? {
        return Err(why);
    }
    // 나열한 사이 검증이 청크를 `bad/`로 옮겼다(리뷰 2 I1 — 잠금을 쥐었으니 더 옮기지 않는다).
    if !quarantined(backend).await.map_err(fail)?.is_subset(&bad) {
        return Err(CHANGED.to_string());
    }
    let owned = owned_backups(ctx)?;
    todo.retain(|(key, action)| {
        if spare(key, action, &owned) {
            summary.hide -= 1;
            summary.skipped_owned += 1;
            summary
                .sample
                .retain(|s| !(s.key == *key && s.action == RecoverStep::Hide));
            false
        } else {
            true
        }
    });
    apply(ctx, task.id, backend, todo).await.map_err(fail)?;
    // 되돌린 저장소를 연다(키 확인 — 되살린 `store.json`).
    let store = stores::open(&ctx.cluster, res, ctx.config.node, &ctx.config.mount_root).await?;
    let at = rfc3339(before);
    let gone = format!("not in the store after recover to {at}");
    let locked = format!("missing from the store after recover to {at}; {LOCKED_STAYS}");
    let r = reconcile_backups(ctx, res, &store, None, &gone, &locked).await?;
    for w in &r.warnings {
        tracing::warn!(store = %res.name, warning = %w, "backup store recover");
    }
    summary.backups_revived = r.revived;
    summary.backups_missing = r.missing;
    Ok((summary, r.created, r.failed, r.kept_locked))
}

/// 실패한 되돌리기: 이 Task의 잠금을 놓고 `last_recover`에 오류를 남긴다.
pub(super) async fn failed(ctx: &Ctx, task: &Task, before: u64, dry_run: bool, error: &str) {
    let now = now_secs();
    let started_at = task.id.get_timestamp().map_or(now, |t| t.to_unix().0);
    let result = RecoverResult {
        task: task.id,
        before,
        dry_run,
        started_at,
        finished_at: now,
        summary: RecoverSummary::default(),
        backups_created: 0,
        backups_failed: 0,
        error: Some(error.to_string()),
    };
    release(ctx, task.id, task.spec.target, Some(result)).await;
}
