//! S3 저장소의 시점 되돌리기 Task `backup-store-recover`(계획 78 설계 §4.2). 버전 관리를 켠 버킷에서 키마다 `before`
//! 시점의 상태로 돌린다([`plan`]): 옛 버전을 현재로 복사하고(`CopyObject ?versionId`), 그 뒤에 생긴 메타데이터 키는
//! 버전 없이 지워 지우기 표식으로 가린다. 청크부터 되살리고 매니페스트를 다룬다. 끝나면 저장소의 Backup 리소스를 맞춘다
//! (되살린 매니페스트는 Backup을 만들고, 없어진 매니페스트의 Backup은 `failed`). `dry_run`이면 바꾸지 않고 센다.
//!
//! 되돌리는 동안 저장소의 쓰기 잠금을 쥔다(GC와 같은 `gc`·`sweeping` — 커밋 구간이 빌 때 쥐고 그동안 새 매니페스트를
//! 쓰지 않으며, 다른 GC는 시작하지 못한다). 결과는 저장소 `status.last_recover`에 둔다(Task에는 결과 칸이 없다).

use futures_util::{StreamExt, TryStreamExt};
use orbivisor_driver::MirrorProgress;
use orbivisor_store::StoreError;
use orbivisor_store::backend::{Backend, BucketProtection};
use orbivisor_types::backup_store::{
    BackupStore, BackupStoreSpec, BackupStoreStatus, BucketVersioning, GcPhase, GcRun,
    StoreBackend, StorePhase,
};
use orbivisor_types::store_recover::{
    ObjectVersion, RecoverAction, RecoverResult, RecoverSummary, plan,
};
use orbivisor_types::task::Task;
use uuid::Uuid;

use super::Ctx;
use super::backup_store::{Step, update_store};
use super::migrate::write_progress;
use super::snapshot::now_secs;
use super::store_tasks::reconcile_backups;
use crate::stores;

/// 진행률을 적는 간격(키 수)
const PROGRESS_EVERY: u64 = 1000;

/// 되돌리지 않는 키: GC 실행 표식(`gc/` — 그 실행마다 하나, 지난 실행의 것을 되살릴 까닭이 없다)
fn ignored(key: &str) -> bool {
    key.starts_with("gc/")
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
async fn lock(ctx: &Ctx, task: Uuid, store: Uuid) -> Result<(), String> {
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
        s.gc = Some(GcRun {
            task,
            started_at: now,
            marker_at: now,
            phase: GcPhase::Sweep,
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

/// 버전을 모두 나열해 키마다 할 일을 고른다(바꿀 키만 모음 — 청크가 수백만이어도 공격이 바꾼 만큼만 쥔다).
async fn survey(
    ctx: &Ctx,
    task: Uuid,
    backend: &dyn Backend,
    before: u64,
) -> Result<(RecoverSummary, Vec<(String, RecoverAction)>), StoreError> {
    let mut summary = RecoverSummary::default();
    let mut todo = Vec::new();
    let mut group: Vec<ObjectVersion> = Vec::new();
    let mut decide = |group: &mut Vec<ObjectVersion>, summary: &mut RecoverSummary| {
        let Some(key) = group.first().map(|v| v.key.clone()) else {
            return;
        };
        let action = if ignored(&key) {
            RecoverAction::Skip
        } else {
            plan(group, before)
        };
        summary.record(&key, &action);
        if matches!(action, RecoverAction::Restore(_) | RecoverAction::Hide) {
            todo.push((key, action));
        }
        group.clear();
    };
    let mut token = None;
    loop {
        let page = backend.list_versions("", token).await?;
        for v in page.versions {
            if group.first().is_some_and(|g| g.key != v.key) {
                decide(&mut group, &mut summary);
                if summary.keys.is_multiple_of(PROGRESS_EVERY) {
                    let p = MirrorProgress {
                        done_bytes: summary.keys,
                        total_bytes: 0,
                    };
                    write_progress(ctx, task, "listing", p).await;
                }
            }
            group.push(v);
        }
        match page.next {
            Some(t) => token = Some(t),
            None => break,
        }
    }
    decide(&mut group, &mut summary);
    Ok((summary, todo))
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

/// 되돌리기(§4.2). 잠금을 쥐고(미리 보기는 쥐지 않음) 나열 → 고르기 → (미리 보기가 아니면) 되살리기·가리기 → Backup
/// 맞추기 → 잠금을 놓고 `last_recover`를 적는다. 결과 문구에 메타데이터 검증을 권한다.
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
    if !dry_run {
        lock(ctx, task.id, res.id).await?;
    }
    let outcome = recover(ctx, task, &res, backend.as_ref(), before, dry_run).await;
    let result = outcome
        .as_ref()
        .ok()
        .map(|(summary, created, failed)| RecoverResult {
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
    let (summary, created, failed) = outcome?;
    let at = rfc3339(before);
    Ok(Some(if dry_run {
        format!(
            "dry run: recovering to {at} would restore {} and hide {} of {} keys",
            summary.restore, summary.hide, summary.keys
        )
    } else {
        format!(
            "recovered to {at}: restored {} and hid {} of {} keys; {created} backup(s) came back and {failed} \
             are no longer in the store; run a metadata verification of the store to check the backups",
            summary.restore, summary.hide, summary.keys
        )
    }))
}

/// 잠금을 쥔 채 하는 몸통: (셈, 만든 Backup 수, `failed`로 둔 Backup 수)
async fn recover(
    ctx: &Ctx,
    task: &Task,
    res: &BackupStore,
    backend: &dyn Backend,
    before: u64,
    dry_run: bool,
) -> Result<(RecoverSummary, u64, u64), String> {
    let fail = |e: StoreError| stores::store_error(&res.name, e);
    let (summary, todo) = survey(ctx, task.id, backend, before).await.map_err(fail)?;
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
        return Ok((summary, 0, 0));
    }
    apply(ctx, task.id, backend, todo).await.map_err(fail)?;
    // 되돌린 저장소를 연다(키 확인 — 되살린 `store.json`).
    let store = stores::open(&ctx.cluster, res, ctx.config.node, &ctx.config.mount_root).await?;
    let gone = format!("not in the store after recover to {}", rfc3339(before));
    let r = reconcile_backups(ctx, res, &store, None, &gone).await?;
    for w in &r.warnings {
        tracing::warn!(store = %res.name, warning = %w, "backup store recover");
    }
    Ok((summary, r.created, r.failed))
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
