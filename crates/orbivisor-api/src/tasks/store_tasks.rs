//! 백업 저장소 Task(계획 68 설계 §10·§12.6): 초기화(`BackupStoreInit` — S3면 버킷 보호 상태도, 계획 78), GC(`BackupStoreGc` —
//! 표시·기다림·쓸기 잠금·늦은 표시·쓸기), 검증(`BackupStoreVerify`), 읽기 전용 저장소의 가져오기(`BackupStoreScan` — Backup
//! 맞추기는 시점 되돌리기도 쓴다). 대상은 저장소 리소스이고
//! 저장소의 줄에 서서 같은 저장소의 GC·검증은 차례로 돈다(백업과는 나란히).

use std::time::Instant;

use orbivisor_store::format::OwnerFile;
use orbivisor_store::format::manifest::{CONFIG_BLOB, ConfigBlob};
use orbivisor_store::gc::{self, Marker};
use orbivisor_store::store::OwnerClaim;
use orbivisor_store::verify::{ExpectedDisk, Verifier};
use orbivisor_store::{Store, StoreError};
use orbivisor_types::backup::{
    Backup, BackupOrigin, BackupPhase, BackupSpec, BackupStatus, BackupTarget, BackupVerify,
    VerifyState, default_backup_name,
};
use orbivisor_types::backup_job::next_run;
use orbivisor_types::backup_store::{
    BackupStore, BackupStoreSpec, GcPhase, GcResult, GcRun, StoreOwner, StorePhase, StoreUsage,
    VerifyMode, VerifyResult, default_reverify_days, verify::due,
};
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::is_shared;
use orbivisor_types::task::Task;
use uuid::Uuid;

use super::Ctx;
use super::backup_store::{Step, update_store};
use super::snapshot::now_secs;
use crate::stores;

fn get_store(ctx: &Ctx, id: Uuid) -> Result<BackupStore, String> {
    ctx.cluster
        .get::<BackupStoreSpec>(id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "backup store was deleted".into())
}

/// 이 클러스터의 이름과 id(`owner.json`)
fn this_cluster(ctx: &Ctx) -> Result<(String, String), String> {
    stores::this_cluster(&ctx.cluster)
}

fn owner_file(ctx: &Ctx, store: &BackupStore, now: u64) -> Result<OwnerFile, String> {
    let (cluster, ca_fingerprint) = this_cluster(ctx)?;
    Ok(OwnerFile {
        cluster,
        ca_fingerprint,
        store_resource: store.id,
        heartbeat: now,
    })
}

// ---- 초기화 ----

/// 저장소를 만들거나(쓰기 저장소: `store.json`·주인 표식) 붙인다(읽기 전용: `store.json`을 읽어 키를 확인하고 주인을
/// 읽음). `ready`와 `store_id`·`owner`·다음 GC·검증 시각을 적는다. 공유가 아닌 dir 풀의 저장소는 이 노드에 묶는다.
/// 이미 준비된 저장소면 할 일이 없다. 다른 클러스터가 주인인 곳에 쓰기 저장소를 만들면 실패한다.
pub(super) async fn init(ctx: &Ctx, task: &Task) -> Result<Option<String>, String> {
    let mut res = get_store(ctx, task.spec.target)?;
    if res.status.phase == StorePhase::Ready {
        return Ok(None);
    }
    let fail = |e: StoreError| stores::store_error(&res.name, e);
    // 공유가 아닌 풀의 저장소는 여기서 만든다 — 이 노드에 묶는다.
    let pool = stores::backend_pool(&ctx.cluster, &res)?;
    let node = pool
        .as_ref()
        .filter(|p| !is_shared(p))
        .map(|_| ctx.config.node);
    if node.is_some() {
        res.status.node = node;
    }
    let backend =
        stores::open_backend(&ctx.cluster, &res, ctx.config.node, &ctx.config.mount_root)?;
    let key = stores::master_key(&res)?;
    let now = now_secs();
    let (store, owner) = if res.spec.read_only {
        let store = Store::open(backend, key.as_ref()).await.map_err(fail)?;
        let owner = store.read_owner().await.map_err(fail)?;
        (store, owner)
    } else {
        let store = Store::init(backend, res.id, key.as_ref(), now)
            .await
            .map_err(fail)?;
        let me = owner_file(ctx, &res, now)?;
        let owner = match store.claim_owner(&me).await.map_err(fail)? {
            OwnerClaim::Claimed | OwnerClaim::Ours => me,
            OwnerClaim::Other(o) => {
                return Err(format!(
                    "the store location is owned by cluster {:?}; attach it read-only or take it over",
                    o.cluster
                ));
            }
        };
        (store, Some(owner))
    };
    let store_id = store.id();
    // 같은 저장소를 가리키는 다른 리소스(별칭 주소 — API가 미리 보지 못했으면 여기서, 리뷰 1 A I2)
    let (_, others) = ctx
        .cluster
        .list::<BackupStoreSpec>()
        .map_err(|e| e.to_string())?;
    if let Some(o) = others
        .iter()
        .find(|o| o.id != res.id && stores::store_id(o) == store_id)
    {
        return Err(format!(
            "store_duplicate: backup store {:?} is already this store (id {store_id}); one store has one resource",
            o.name
        ));
    }
    let (gc_at, verify_at) = (
        (!res.spec.read_only).then(|| next_run(&res.spec.gc, now)),
        res.spec.verify.as_ref().map(|v| next_run(&v.schedule, now)),
    );
    update_store(ctx, res.id, |s| {
        s.phase = StorePhase::Ready;
        s.store_id = Some(store_id);
        s.node = node.or(s.node);
        s.owner = owner.as_ref().map(|o| StoreOwner {
            cluster: o.cluster.clone(),
            ca_fingerprint: o.ca_fingerprint.clone(),
        });
        s.next_gc = s.next_gc.or(gc_at);
        s.next_verify = s.next_verify.or(verify_at);
        s.error = None;
        Ok(Step::Write)
    })
    .await?;
    // S3 버킷의 보호 상태(계획 78 §4.1) — 읽지 못해도 저장소는 준비됐다(하루 한 번 다시 읽는다).
    if stores::protection_due(&res, now)
        && let Err(e) = stores::refresh_protection(&ctx.cluster, &res, store.backend(), now).await
    {
        tracing::warn!(store = %res.name, error = %e, "cannot read the bucket protection");
    }
    Ok(None)
}

/// 실패한 초기화: 저장소를 `failed`와 그 까닭으로(이미 준비된 저장소는 건드리지 않는다)
pub(super) async fn init_failed(ctx: &Ctx, task: &Task, error: &str) {
    let r = update_store(ctx, task.spec.target, |s| {
        if s.phase == StorePhase::Ready {
            return Ok(Step::Skip);
        }
        s.phase = StorePhase::Failed;
        s.error = Some(error.to_string());
        Ok(Step::Write)
    })
    .await;
    if let Err(e) = r {
        tracing::warn!(store = %task.spec.target, error = %e, "cannot record the failed store init");
    }
}

/// 준비된 저장소와 이 노드에서 연 것. 쓰기가 필요하면(`write`) 읽기 전용 저장소를 거절한다.
async fn ready_store(ctx: &Ctx, id: Uuid, write: bool) -> Result<(BackupStore, Store), String> {
    let res = get_store(ctx, id)?;
    if res.status.phase != StorePhase::Ready {
        return Err(format!("backup store {:?} is not ready", res.name));
    }
    if write && res.spec.read_only {
        return Err(format!("backup store {:?} is read-only", res.name));
    }
    let store = stores::open(&ctx.cluster, &res, ctx.config.node, &ctx.config.mount_root).await?;
    Ok((res, store))
}

// ---- GC(§10.2) ----

/// 기다림 집합 W의 상태: 이 저장소에 아직 쓰는 중인 백업(만드는 중). 원격에서 받는 사본(`receiving`)은 넣지 않는다 — 받기
/// 완료가 커밋 구간 안에서 인덱스의 모든 청크가 있는지 보고 없으면 보내는 쪽이 다시 보내므로(계획 68 스테이지 6) 쓸기를
/// 막을 까닭이 없고, 보내는 쪽이 멈춘 사본이 GC를 하루 동안 붙잡지 않는다.
fn writing(b: &Backup, store: &str) -> bool {
    b.spec.target() == Ok(BackupTarget::Store(store)) && b.status.phase == BackupPhase::Pending
}

/// 다른 클러스터가 넘겨받은 저장소를 `failed`로 멈추고 그 오류 글을 돌려준다.
async fn taken_over(ctx: &Ctx, store: Uuid, by: &str) -> String {
    let error = format!("store was taken over by cluster {by:?}");
    let _ = update_store(ctx, store, |s| {
        s.phase = StorePhase::Failed;
        s.error = Some(error.clone());
        Ok(Step::Write)
    })
    .await;
    error
}

/// 저장소 GC(§10.2): 표식과 T0 → Raft에 `gc`(L) → 기다림 집합 W → 모든 인덱스 표시 → W가 끝나기를 기다림(그새 생긴
/// 인덱스도 표시) → `committing`이 빌 때 쓸기 잠금(`sweeping`, `sweep_epoch` + 1) → 늦은 표시 → 쓸기 → 결과·사용량·주인
/// 하트비트(아직 주인일 때만). 시작·쓸기 잠금 뒤·쓸기 뒤에 주인이 이 클러스터가 아니면(넘겨받음) 저장소를 `failed`로 멈춘다.
pub(super) async fn gc(ctx: &Ctx, task: &Task) -> Result<Option<String>, String> {
    let (res, store) = ready_store(ctx, task.spec.target, true).await?;
    let fail = |e: StoreError| stores::store_error(&res.name, e);
    let (_, fp) = this_cluster(ctx)?;
    if let Some(o) = store.read_owner().await.map_err(fail)?
        && (o.ca_fingerprint != fp || o.store_resource != res.id)
    {
        return Err(taken_over(ctx, res.id, &o.cluster).await);
    }
    let start = gc::start(&store, task.id).await.map_err(fail)?;
    let started_at = now_secs();
    // L
    update_store(ctx, res.id, |s| match &s.gc {
        Some(g) if g.task == task.id => Ok(Step::Skip),
        Some(g) => Err(format!("another GC (task {}) is running", g.task)),
        None => {
            s.gc = Some(GcRun {
                task: task.id,
                started_at,
                marker_at: start.t0,
                phase: GcPhase::Mark,
                purpose: Default::default(),
            });
            Ok(Step::Write)
        }
    })
    .await?;
    // W: L이 이 노드에 적용된 뒤의 목록(쓰기는 적용을 기다린다)
    let (_, backups) = ctx
        .cluster
        .list::<BackupSpec>()
        .map_err(|e| e.to_string())?;
    let waiting: Vec<Uuid> = backups
        .iter()
        .filter(|b| writing(b, &res.name))
        .map(|b| b.id)
        .collect();
    let capacity = gc::capacity(&store, res.status.usage.map(|u| u.chunks))
        .await
        .map_err(fail)?;
    let mut marker = Marker::new(capacity, gc::seed_for(task.id));
    marker.mark(&store).await.map_err(fail)?;
    let set_phase = |phase: GcPhase| {
        move |s: &mut orbivisor_types::backup_store::BackupStoreStatus| match &mut s.gc {
            Some(g) if g.task == task.id => {
                if g.phase == phase {
                    return Ok(Step::Skip);
                }
                g.phase = phase;
                Ok(Step::Write)
            }
            _ => Err("the GC record was cleared".to_string()),
        }
    };
    update_store(ctx, res.id, set_phase(GcPhase::Wait)).await?;
    let deadline = Instant::now() + ctx.config.gc_wait_max;
    loop {
        let (_, backups) = ctx
            .cluster
            .list::<BackupSpec>()
            .map_err(|e| e.to_string())?;
        let still: Vec<&Backup> = backups
            .iter()
            .filter(|b| waiting.contains(&b.id) && writing(b, &res.name))
            .collect();
        if still.is_empty() {
            break;
        }
        if Instant::now() >= deadline {
            let names: Vec<&str> = still.iter().map(|b| b.name.as_str()).collect();
            return Err(format!(
                "backups {} did not finish in time; nothing was removed",
                names.join(", ")
            ));
        }
        tokio::time::sleep(ctx.config.store_poll).await;
        marker.mark(&store).await.map_err(fail)?;
    }
    // 쓸기 잠금: 커밋 구간이 비었을 때만
    update_store(ctx, res.id, |s| {
        match &s.gc {
            Some(g) if g.task == task.id => {}
            _ => return Err("the GC record was cleared".into()),
        }
        if s.sweeping {
            return Ok(Step::Skip);
        }
        if !s.committing.is_empty() {
            return Ok(Step::Wait);
        }
        s.sweeping = true;
        s.sweep_epoch += 1;
        if let Some(g) = &mut s.gc {
            g.phase = GcPhase::Sweep;
        }
        Ok(Step::Write)
    })
    .await?;
    // 쓸기 잠금을 쥔 뒤 주인을 다시 본다(리뷰 1 I4): 표시하는 동안 넘겨받혔으면 새 주인의 백업이 건너뛴 청크를 지우게 된다.
    if let Some(o) = store.read_owner().await.map_err(fail)?
        && (o.ca_fingerprint != fp || o.store_resource != res.id)
    {
        let error = taken_over(ctx, res.id, &o.cluster).await;
        return Err(format!("{error}; nothing was removed"));
    }
    // 늦은 표시: 표시 뒤에 생긴 인덱스
    marker.mark(&store).await.map_err(fail)?;
    let stats = gc::sweep(&store, &marker, &start).await.map_err(fail)?;
    let finished_at = now_secs();
    if let Err(e) = gc::finish(&store, &start).await {
        tracing::warn!(store = %res.name, error = %e, "cannot remove the GC marker");
    }
    // 쓸기 뒤 주인을 다시 본다(리뷰 2 N1): 쓸기 동안(`--force`로) 넘겨받혔으면 표식을 덮지 않고(넘겨받기를 되돌리지
    // 않는다) 저장소를 멈춰 알린다. 아직 이 클러스터면 하트비트만 새로 쓴다(`refresh_heartbeat` — 주인이 아니면 쓰지 않음).
    match store.read_owner().await {
        Ok(Some(o)) if o.ca_fingerprint != fp || o.store_resource != res.id => {
            let error = taken_over(ctx, res.id, &o.cluster).await;
            return Err(format!("{error} while this GC was sweeping"));
        }
        Ok(_) => {
            if let Err(e) = store.refresh_heartbeat(&fp, res.id, finished_at, 0).await {
                tracing::warn!(store = %res.name, error = %e, "cannot write the owner heartbeat");
            }
        }
        Err(e) => {
            tracing::warn!(store = %res.name, error = %e, "cannot read the owner after the sweep")
        }
    }
    let usage = StoreUsage {
        snapshots: marker.snapshots,
        chunks: stats.chunks,
        stored_bytes: stats.stored_bytes,
        logical_bytes: marker.logical_bytes,
        measured_at: finished_at,
    };
    let result = GcResult {
        started_at,
        finished_at,
        removed_chunks: stats.removed_chunks,
        removed_bytes: stats.removed_bytes,
        kept_young: stats.kept_young,
        error: None,
    };
    update_store(ctx, res.id, |s| {
        if s.gc.as_ref().is_some_and(|g| g.task == task.id) {
            s.gc = None;
            s.sweeping = false;
        }
        s.last_gc = Some(result.clone());
        s.usage = Some(usage);
        Ok(Step::Write)
    })
    .await?;
    tracing::info!(store = %res.name, removed = stats.removed_chunks, bytes = stats.removed_bytes, "backup store GC finished");
    Ok(None)
}

/// 실패한 GC: 이 Task의 `gc`·쓸기 잠금을 풀고 `last_gc`에 오류를 남긴다.
pub(super) async fn gc_failed(ctx: &Ctx, task: &Task, error: &str) {
    let now = now_secs();
    let r = update_store(ctx, task.spec.target, |s| {
        let Some(g) = s.gc.clone().filter(|g| g.task == task.id) else {
            return Ok(Step::Skip);
        };
        s.gc = None;
        s.sweeping = false;
        s.last_gc = Some(GcResult {
            started_at: g.started_at,
            finished_at: now,
            removed_chunks: 0,
            removed_bytes: 0,
            kept_young: 0,
            error: Some(error.to_string()),
        });
        Ok(Step::Write)
    })
    .await;
    if let Err(e) = r {
        tracing::warn!(store = %task.spec.target, error = %e, "cannot release the GC lock of a failed GC");
    }
}

// ---- 검증(§10.5) ----

/// 백업 상태의 `verify`를 읽은 revision에서만 바꾼다.
async fn record_verify(ctx: &Ctx, id: Uuid, verify: &BackupVerify) -> Result<(), String> {
    loop {
        let Some(b) = ctx
            .cluster
            .get::<BackupSpec>(id)
            .map_err(|e| e.to_string())?
        else {
            return Ok(());
        };
        let status = BackupStatus {
            verify: Some(verify.clone()),
            ..b.status
        };
        match ctx
            .cluster
            .update_status_checked::<BackupSpec>(id, b.revision, &status)
            .await
        {
            Ok(_) => return Ok(()),
            Err(orbivisor_cluster::ClusterError::Rejected(
                orbivisor_cluster::types::Rejection::RevisionMismatch { .. },
            )) => {}
            Err(orbivisor_cluster::ClusterError::Rejected(
                orbivisor_cluster::types::Rejection::NotFound { .. },
            )) => return Ok(()),
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// 찾은 깨진 청크를 `bad/`로 옮긴다(리뷰 1 I5): 커밋 구간이 빌 때 `quarantining`을 쥐고(그동안 새 커밋은 기다린다) 옮긴 뒤
/// 놓는다. 그 뒤의 커밋은 `bad/`의 id 가운데 건너뛰었거나 base에서 옮긴 것을 다시 올린다 — 옮기는 사이에 "있음"으로 본
/// 청크를 가리키는 매니페스트가 생기지 않는다.
async fn quarantine(
    ctx: &Ctx,
    task: Uuid,
    store: Uuid,
    verifier: &mut Verifier<'_>,
) -> Result<u64, String> {
    update_store(ctx, store, |s| {
        // 이 Task가 앞서 놓지 못한 잠금이면 그대로 다시 쥔다(리뷰 2 N3 — 제 잠금을 끝없이 기다리지 않는다).
        if s.quarantining == Some(task) {
            return Ok(Step::Skip);
        }
        if s.quarantining.is_some() || !s.committing.is_empty() {
            return Ok(Step::Wait);
        }
        s.quarantining = Some(task);
        Ok(Step::Write)
    })
    .await?;
    let moved = verifier.quarantine().await.map_err(|e| e.to_string());
    let released = update_store(ctx, store, |s| {
        if s.quarantining != Some(task) {
            return Ok(Step::Skip);
        }
        s.quarantining = None;
        Ok(Step::Write)
    })
    .await;
    if let Err(e) = released {
        tracing::warn!(store = %store, error = %e, "cannot release the quarantine lock; the janitor will");
    }
    moved
}

/// 저장소 검증(§10.5): `backups`(비면 일정대로 [`due`])의 매니페스트·블롭·인덱스·청크를 확인하고 백업마다
/// `status.verify`, 저장소에 `last_verify`·`bad_chunks`를 적는다. 깨진 청크는 `bad/`로 옮긴다(읽기 전용이면 옮기지
/// 않음). 실패한 백업이 있으면 경고로 돌려준다.
pub(super) async fn verify(
    ctx: &Ctx,
    task: &Task,
    backups: &[Uuid],
) -> Result<Option<String>, String> {
    let (res, store) = ready_store(ctx, task.spec.target, false).await?;
    let started_at = now_secs();
    let mode = res
        .spec
        .verify
        .as_ref()
        .map_or(VerifyMode::Full, |p| p.mode);
    let (_, all) = ctx
        .cluster
        .list::<BackupSpec>()
        .map_err(|e| e.to_string())?;
    let ids = if backups.is_empty() {
        let days = res
            .spec
            .verify
            .as_ref()
            .map_or_else(default_reverify_days, |p| p.reverify_days);
        due(&all, &res.name, days, started_at)
    } else {
        backups.to_vec()
    };
    let mut verifier = Verifier::new(&store, mode, !res.spec.read_only, started_at);
    let (mut snapshots, mut failed) = (0u64, Vec::new());
    for id in ids {
        let Some(b) = all.iter().find(|b| b.id == id) else {
            continue;
        };
        if b.spec.target() != Ok(BackupTarget::Store(&res.name))
            || b.status.phase != BackupPhase::Ready
        {
            continue;
        }
        let expected: Vec<ExpectedDisk> = b
            .status
            .disks
            .iter()
            .map(|d| ExpectedDisk {
                name: d.name.clone(),
                virtual_bytes: d.virtual_bytes,
            })
            .collect();
        let report = verifier
            .verify_snapshot(b.spec.vm, b.id, Some(&expected))
            .await
            .map_err(|e| stores::store_error(&res.name, e))?;
        if verifier.has_pending() {
            quarantine(ctx, task.id, res.id, &mut verifier)
                .await
                .map_err(|e| format!("cannot move bad chunks aside: {e}"))?;
        }
        snapshots += 1;
        let verify = BackupVerify {
            at: now_secs(),
            state: if report.ok() {
                VerifyState::Ok
            } else {
                VerifyState::Failed
            },
            bad_chunks: report.bad_chunks.len() as u64,
            error: report.error.clone(),
        };
        if !report.ok() {
            failed.push(b.name.clone());
        }
        record_verify(ctx, b.id, &verify).await?;
    }
    let result = VerifyResult {
        started_at,
        finished_at: now_secs(),
        snapshots,
        chunks: verifier.chunks_checked(),
        bad: verifier.bad_chunks().len() as u64,
        error: None,
    };
    let moved = verifier.moved;
    update_store(ctx, res.id, |s| {
        s.last_verify = Some(result.clone());
        s.bad_chunks += moved;
        Ok(Step::Write)
    })
    .await?;
    Ok((!failed.is_empty()).then(|| {
        format!(
            "{} backup(s) failed verification: {}",
            failed.len(),
            failed.join(", ")
        )
    }))
}

/// 실패한 검증(저장소에 닿지 못함 따위): 저장소 `last_verify`에 오류를 남긴다.
pub(super) async fn verify_failed(ctx: &Ctx, task: &Task, error: &str) {
    let now = now_secs();
    let started_at = task.id.get_timestamp().map_or(now, |t| t.to_unix().0);
    let r = update_store(ctx, task.spec.target, |s| {
        s.last_verify = Some(VerifyResult {
            started_at,
            finished_at: now,
            snapshots: 0,
            chunks: 0,
            bad: 0,
            error: Some(error.to_string()),
        });
        Ok(Step::Write)
    })
    .await;
    if let Err(e) = r {
        tracing::warn!(store = %task.spec.target, error = %e, "cannot record the failed verification");
    }
}

// ---- scan(§12.6) ----

/// 읽기 전용으로 붙인 저장소의 매니페스트마다 `ready` Backup을 만든다(리소스 id = 저장소의 백업 id, `origin` = 주인
/// 클러스터). 다시 하면 새것만 더하고, 저장소에서 사라진 백업은 `failed`("snapshot is gone from the store")로 둔다.
/// 읽지 못한 스냅샷은 건너뛰고 경고로 알린다.
pub(super) async fn scan(ctx: &Ctx, task: &Task) -> Result<Option<String>, String> {
    let (res, store) = ready_store(ctx, task.spec.target, false).await?;
    if !res.spec.read_only {
        return Err(format!(
            "backup store {:?} belongs to this cluster; scan reads stores attached read-only",
            res.name
        ));
    }
    let fail = |e: StoreError| stores::store_error(&res.name, e);
    let owner = match store.read_owner().await.map_err(fail)? {
        Some(o) => StoreOwner {
            cluster: o.cluster,
            ca_fingerprint: o.ca_fingerprint,
        },
        None => res
            .status
            .owner
            .clone()
            .ok_or("the store has no owner.json")?,
    };
    let r = reconcile_backups(
        ctx,
        &res,
        &store,
        Some(&owner),
        "snapshot is gone from the store",
        &format!("snapshot is gone from the store; {LOCKED_STAYS}"),
    )
    .await?;
    Ok((!r.warnings.is_empty()).then(|| r.warnings.join("; ")))
}

/// 매니페스트의 디스크(Backup 상태 꼴)
fn backup_disks(
    m: &orbivisor_store::format::manifest::Manifest,
) -> Vec<orbivisor_types::backup::BackupDisk> {
    m.disks
        .iter()
        .map(|d| orbivisor_types::backup::BackupDisk {
            name: d.name.clone(),
            file: d.index.clone(),
            virtual_bytes: d.virtual_bytes,
            stored_bytes: 0,
            sha256: None,
            encryption: None,
        })
        .collect()
}

/// [`reconcile_backups`]가 한 일
#[derive(Debug, Default)]
pub(super) struct Reconciled {
    /// 새로 만든 Backup 수
    pub created: u64,
    /// `failed`로 둔 Backup 수
    pub failed: u64,
    /// 저장소에 없지만 잠겨 `ready`로 둔 Backup 수(리뷰 2 — 상태를 쓰지 못한 것은 빼고 센다)
    pub kept_locked: u64,
    /// `failed`에서 `ready`로 되살린 Backup 이름
    pub revived: Vec<String>,
    /// 저장소에 매니페스트가 없는 `ready` Backup 이름(잠기지 않은 것은 `failed`로 둠)
    pub missing: Vec<String>,
    pub warnings: Vec<String>,
}

/// 저장소에 없는 잠긴 Backup의 `status.error` 끝(`locked_note`가 이것으로 끝난다). 매니페스트가 돌아오면 지운다(리뷰 2).
pub(super) const LOCKED_STAYS: &str = "the backup is locked, so it stays ready — verify the store";

/// 저장소의 매니페스트와 Backup 리소스를 맞춘다(scan·시점 되돌리기 — 계획 78 §4.2): 리소스가 없는 완전한 스냅샷마다
/// `ready` Backup을 만들고(리소스 id = 저장소의 백업 id), 완전한 스냅샷이 돌아온 `failed` Backup은 `ready`로 되살리고(오류만
/// 지움 — 잠금·의심·복제 기록은 그대로, 리뷰 1 I2), 저장소에 없는 `ready` Backup은 `failed`(`gone`)로 둔다. 다만 지금 잠긴
/// Backup은 절대 `failed`로 만들지 않고 `status.error`에 `locked_note`만 적는다(리뷰 1 C1 — `failed`면 잠금이 없어져 지울 수
/// 있다). `origin`이
/// 있으면 남의 저장소(읽기 전용)라 그 클러스터를 `origin`에 적고 폴더·복제 대상을 버린다. 없으면 이 클러스터의 저장소라
/// `origin`이 없고 복제 대상은 그대로, 폴더는 이 클러스터에 아직 있을 때만 둔다. 읽지 못한 스냅샷은 건너뛰고 경고로 남긴다.
pub(super) async fn reconcile_backups(
    ctx: &Ctx,
    res: &BackupStore,
    store: &Store,
    origin: Option<&StoreOwner>,
    gone: &str,
    locked_note: &str,
) -> Result<Reconciled, String> {
    let fail = |e: StoreError| stores::store_error(&res.name, e);
    let snaps = store.list_snapshots().await.map_err(fail)?;
    let (_, mut all) = ctx
        .cluster
        .list::<BackupSpec>()
        .map_err(|e| e.to_string())?;
    let mut done = Reconciled::default();
    for s in snaps.iter().filter(|s| s.complete) {
        if all.iter().any(|b| b.id == s.backup) {
            continue;
        }
        let read = async {
            let m = store.read_manifest(s.vm, s.backup).await?;
            let raw = store.get_blob(&m, CONFIG_BLOB).await?;
            let config: ConfigBlob = serde_json::from_slice(&raw)
                .map_err(|e| StoreError::Corrupt(format!("config blob: {e}")))?;
            Ok::<_, StoreError>((m, config))
        };
        let (m, config) = match read.await {
            Ok(r) => r,
            Err(e @ (StoreError::Unavailable(_) | StoreError::Denied(_))) => return Err(fail(e)),
            Err(e) => {
                done.warnings.push(format!("snapshot {}: {e}", s.backup));
                continue;
            }
        };
        let base = default_backup_name(&config.vm_name, m.created_at);
        let name = (1..)
            .map(|n| {
                if n == 1 {
                    base.clone()
                } else {
                    format!("{}-{n}", &base[..base.len().min(60)])
                }
            })
            .find(|n| !all.iter().any(|b| &b.name == n))
            .expect("a free name");
        let mut vm_spec = config.vm_spec.clone();
        if origin.is_some() {
            // 다른 클러스터의 폴더는 여기에 없고 복제 대상은 그 클러스터의 노드다(받은 사본과 같다 — 루트, 복제 없음).
            vm_spec.folder = None;
            vm_spec.replication.clear();
            vm_spec.ft = None;
        } else if let Some(f) = vm_spec.folder
            && !matches!(
                ctx.cluster.get::<orbivisor_types::folder::FolderSpec>(f),
                Ok(Some(_))
            )
        {
            vm_spec.folder = None;
        }
        let mut b: Backup = Resource::new(
            name,
            BackupSpec {
                vm: s.vm,
                vm_name: config.vm_name.clone(),
                pool: String::new(),
                store: Some(res.name.clone()),
                source: None,
                vm_spec,
                job: None,
                origin: origin.map(|o| BackupOrigin {
                    cluster: o.cluster.clone(),
                    ca_fingerprint: o.ca_fingerprint.clone(),
                    backup: s.backup,
                    job: None,
                }),
                incremental: false,
                max_chain: None,
            },
        );
        b.id = s.backup;
        b.status = BackupStatus {
            phase: BackupPhase::Ready,
            created_at: Some(m.created_at),
            disks: backup_disks(&m),
            uefi_vars: config.uefi_vars,
            tpm_state: config.tpm_state,
            ..Default::default()
        };
        match ctx.cluster.create(&b).await {
            Ok(_) => {
                done.created += 1;
                all.push(b);
            }
            Err(e) => done.warnings.push(format!("snapshot {}: {e}", s.backup)),
        }
    }
    let complete = |id: Uuid| snaps.iter().any(|s| s.complete && s.backup == id);
    let here = |b: &Backup| b.spec.target() == Ok(BackupTarget::Store(&res.name));
    for b in all
        .iter()
        .filter(|b| here(b) && b.status.phase == BackupPhase::Failed && complete(b.id))
    {
        // 공격 전의 검증 결과는 지금 내용을 말하지 않는다 — 비워 다시 검증하게 한다(리뷰 2).
        let mut status = BackupStatus {
            phase: BackupPhase::Ready,
            error: None,
            verify: None,
            ..b.status.clone()
        };
        if status.created_at.is_none() || status.disks.is_empty() {
            match store.read_manifest(b.spec.vm, b.id).await {
                Ok(m) => {
                    status.created_at = status.created_at.or(Some(m.created_at));
                    if status.disks.is_empty() {
                        status.disks = backup_disks(&m);
                    }
                }
                Err(e @ (StoreError::Unavailable(_) | StoreError::Denied(_))) => {
                    return Err(fail(e));
                }
                Err(e) => {
                    done.warnings.push(format!("backup {:?}: {e}", b.name));
                    continue;
                }
            }
        }
        match ctx
            .cluster
            .update_status_checked::<BackupSpec>(b.id, b.revision, &status)
            .await
        {
            Ok(_) => done.revived.push(b.name.clone()),
            Err(e) => done.warnings.push(format!("backup {:?}: {e}", b.name)),
        }
    }
    // 잠겨 `ready`로 남았던 Backup의 매니페스트가 돌아왔다 — 남긴 문구를 지운다(리뷰 2).
    for b in all.iter().filter(|b| {
        here(b)
            && b.status.phase == BackupPhase::Ready
            && complete(b.id)
            && b.status
                .error
                .as_deref()
                .is_some_and(|e| e.ends_with(LOCKED_STAYS))
    }) {
        let status = BackupStatus {
            error: None,
            ..b.status.clone()
        };
        if let Err(e) = ctx
            .cluster
            .update_status_checked::<BackupSpec>(b.id, b.revision, &status)
            .await
        {
            done.warnings.push(format!("backup {:?}: {e}", b.name));
        }
    }
    let policies = crate::backup_locks::Policies::load(&ctx.cluster).map_err(|e| e.to_string())?;
    let now = super::snapshot::now_secs();
    for b in all
        .iter()
        .filter(|b| here(b) && b.status.phase == BackupPhase::Ready && !complete(b.id))
    {
        done.missing.push(b.name.clone());
        let locked = crate::backup_locks::locked(&policies, b, now).is_some();
        let status = if locked {
            if b.status.error.as_deref() == Some(locked_note) {
                done.kept_locked += 1;
                continue;
            }
            BackupStatus {
                error: Some(locked_note.to_string()),
                ..b.status.clone()
            }
        } else {
            BackupStatus {
                phase: BackupPhase::Failed,
                error: Some(gone.to_string()),
                ..b.status.clone()
            }
        };
        match ctx
            .cluster
            .update_status_checked::<BackupSpec>(b.id, b.revision, &status)
            .await
        {
            Ok(_) if !locked => done.failed += 1,
            Ok(_) => done.kept_locked += 1,
            Err(e) => done.warnings.push(format!("backup {:?}: {e}", b.name)),
        }
    }
    Ok(done)
}
