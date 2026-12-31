//! 공개 백업 API 세션 Task(계획 113 §6): 디스크를 열어 세션 노드의 등록부([`BackupApiSessions`](crate::backup_api::BackupApiSessions))에
//! 넣고, 끝내기·닫기 요청·리스 만료까지 기다린 뒤 닫는다. 이어 가지 않는다(opld가 다시 뜨면 실패로 남고, 남은 fleecing은 다음
//! `fleece_begin`이 치운다).
//!
//! - 읽기, 디스크가 모두 암호화하지 않은 RBD인 VM: 스냅샷에서([`rbd`] — VM의 줄을 잡지 않는다).
//! - 읽기, 그 밖의 실행 중인 VM: `since` 체크포인트 비트맵이 모든 디스크에 있으면 부모로 주고 fleecing(새 비트맵 = 이 세션의
//!   체크포인트). 끝낼 때 `fleece_end(commit)` — commit이면 부모를 지우고 새 비트맵을 남긴다.
//! - 읽기, 그 밖의 꺼진 VM: 디스크마다 읽기 전용 `qemu-nbd`. 바뀐 구역도 체크포인트도 없다.
//! - 쓰기: 볼륨을 쓰기로 연다(`open_target`). commit이면 flush.

pub(super) mod rbd;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use orbivisor_driver::{FleeceRequest, MirrorProgress, NbdSource, NbdTarget};
use orbivisor_types::backup_api::{
    DataDisk, FIRMWARE_TPM, FIRMWARE_UEFI_VARS, FIRMWARE_VM_SPEC, LABEL_CHECKPOINT, LABEL_CLOSE,
    LABEL_RESULT, MAX_CHAINS, SESSION_MAX_S, SessionMode, checkpoint_name, parse_checkpoint,
};
use orbivisor_types::storage::{StoragePool, Volume, VolumeSpec};
use orbivisor_types::task::{Task, TaskSpec};
use orbivisor_types::vm::{PowerState, VmPhase};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::backup_store::{Firmware, socket_path};
use super::migrate::write_progress;
use super::snapshot::{check_local, check_settled, get_vm, is_down, ready_disks};
use super::{Ctx, volume_secret};
use crate::backup_api::{
    ApiSession, BackupApiSessions, Close, OpenDisk, Ready, STAGE_CLOSING, STAGE_READY,
    SessionFirmware, set_task_label,
};

/// 닫기 전에 도는 데이터 요청을 기다리는 한도
const DRAIN: Duration = Duration::from_secs(30);
/// 리스·닫기 요청을 다시 보는 간격
const TICK: Duration = Duration::from_secs(1);

/// 세션 Task의 인자
pub(super) struct Args<'a> {
    pub mode: SessionMode,
    pub since: Option<Uuid>,
    pub quiesce: bool,
    pub lease_s: u32,
    pub ticket_sha256: &'a str,
    pub chain: Option<&'a str>,
    pub firmware: bool,
}

/// 등록부에서 뺀다(버려도 — 실행기가 멈춰 Task가 끊겨도).
struct Registered {
    sessions: Arc<BackupApiSessions>,
    session: Arc<ApiSession>,
}

impl Drop for Registered {
    fn drop(&mut self) {
        self.session.set_closing();
        self.sessions.remove(self.session.id);
    }
}

/// 연 디스크(닫는 길이 셋)
enum Opened {
    /// 실행 중인 VM의 fleecing
    Fleece(Box<FleeceRequest>),
    /// 꺼진 VM의 읽기 전용 qemu-nbd(볼륨·풀과 함께 — `release_source`)
    Sources(Vec<(NbdSource, Volume, StoragePool)>),
    /// RBD 스냅샷
    Snapshots(rbd::Snapshots),
    /// 쓰기 볼륨
    Target(Box<(NbdTarget, Volume, StoragePool)>),
}

async fn stage(ctx: &Ctx, task: Uuid, stage: &str) {
    let none = MirrorProgress {
        done_bytes: 0,
        total_bytes: 0,
    };
    write_progress(ctx, task, stage, none).await;
}

pub(super) async fn run(ctx: &Ctx, task: &Task, args: Args<'_>) -> Result<Option<String>, String> {
    let api = ctx
        .config
        .api
        .as_ref()
        .ok_or("this node does not run backup API sessions")?;
    let sessions = api.backup_api.clone();
    let session = Arc::new(ApiSession::new(
        task.id,
        args.mode,
        args.since,
        args.ticket_sha256.to_string(),
        args.lease_s,
    ));
    sessions.insert(session.clone());
    let _registered = Registered {
        sessions,
        session: session.clone(),
    };
    let firmware = if args.firmware {
        read_firmware(ctx, task.spec.target).await?
    } else {
        SessionFirmware::default()
    };
    let (opened, mut ready) = match args.mode {
        SessionMode::Read => open_read(ctx, task, &args).await?,
        SessionMode::Write => open_write(ctx, task).await?,
    };
    ready.firmware = firmware;
    let checkpoint = ready.checkpoint;
    let snapshots = match &opened {
        Opened::Snapshots(s) => Some(s.disks.clone()),
        _ => None,
    };
    session.set_ready(ready);
    if snapshots.is_some() {
        ctx.release_lane(task.id);
    }
    stage(ctx, task.id, STAGE_READY).await;
    tracing::info!(session = %task.id, mode = ?args.mode, "backup API session is ready");
    let end = wait(ctx, task.id, &session).await;
    session.set_closing();
    stage(ctx, task.id, STAGE_CLOSING).await;
    session.drain(DRAIN).await;
    let commit = end == Close::Commit;
    let closed = close(ctx, task, opened, &session, commit).await;
    tracing::info!(session = %task.id, end = ?end, "backup API session ended");
    if let Err(e) = closed {
        let _ = set_task_label(&ctx.cluster, task.id, LABEL_RESULT, "aborted").await;
        return Err(e);
    }
    match end {
        Close::Commit => {
            if let Some(c) = checkpoint {
                // 앞 체크포인트는 새것을 적은 뒤에 지운다(사이에 끊겨도 하나는 쓸 수 있다).
                set_task_label(&ctx.cluster, task.id, LABEL_CHECKPOINT, &c.to_string()).await?;
                match &snapshots {
                    Some(disks) => rbd::prune(ctx, disks, args.chain, c).await,
                    None => prune_bitmaps(ctx, task.spec.target, args.chain, c).await,
                }
            }
            set_task_label(&ctx.cluster, task.id, LABEL_RESULT, "committed").await?;
            Ok(None)
        }
        Close::Abort(why) => {
            set_task_label(&ctx.cluster, task.id, LABEL_RESULT, "aborted").await?;
            Ok(Some(format!("{why}; no checkpoint was kept")))
        }
        Close::Expired(why) => {
            let _ = set_task_label(&ctx.cluster, task.id, LABEL_RESULT, "aborted").await;
            Err(format!("{why}; no checkpoint was kept"))
        }
    }
}

/// 끝내기·닫기 요청(레이블)·리스 만료·최대 시간까지 기다린다.
async fn wait(ctx: &Ctx, id: Uuid, session: &ApiSession) -> Close {
    let max = Duration::from_secs(SESSION_MAX_S);
    let mut rx = session.subscribe();
    loop {
        if let Some(c) = rx.borrow().clone() {
            return c;
        }
        if let Some(why) = session.expired(max) {
            return Close::Expired(why);
        }
        if let Ok(Some(t)) = ctx.cluster.get::<TaskSpec>(id)
            && let Some(why) = t.labels.get(LABEL_CLOSE)
        {
            return Close::Abort(match why.as_str() {
                "abort" => "aborted by the client".into(),
                why => why.into(),
            });
        }
        let _ = tokio::time::timeout(TICK, rx.changed()).await;
    }
}

/// 이미 있는 체크포인트 이름들에 사슬 `chain`을 더할 수 있는지(VM마다 [`MAX_CHAINS`]개)
fn check_chain_room<'a>(
    names: impl Iterator<Item = &'a str>,
    chain: Option<&str>,
) -> Result<(), String> {
    let mut chains: BTreeSet<Option<String>> = names
        .filter_map(parse_checkpoint)
        .map(|(chain, _)| chain)
        .collect();
    if chains.contains(&chain.map(Into::into)) || chains.len() < MAX_CHAINS {
        return Ok(());
    }
    let default = chains.remove(&None).then(|| "default".to_string());
    let names: Vec<String> = default
        .into_iter()
        .chain(chains.into_iter().flatten())
        .collect();
    Err(format!(
        "this VM already has {MAX_CHAINS} backup chains ({}); a chain ends when its checkpoint is gone",
        names.join(", ")
    ))
}

/// 사슬 `chain`의 체크포인트 비트맵을 `keep` 하나만 남긴다. `since` 없이 연 세션은 앞 체크포인트를 부모로 삼지 않으므로 하이퍼바이저가
/// 지우지 않는다. 지우지 못하면 다음 commit이 다시 지운다.
async fn prune_bitmaps(ctx: &Ctx, vm: Uuid, chain: Option<&str>, keep: Uuid) {
    let old = match ctx.hv.backup_bitmaps(vm).await {
        Ok(disks) => disks
            .iter()
            .flat_map(|d| &d.bitmaps)
            .filter(|b| {
                parse_checkpoint(&b.name).is_some_and(|(c, id)| c.as_deref() == chain && id != keep)
            })
            .map(|b| b.name.clone())
            .collect::<BTreeSet<_>>(),
        Err(e) => {
            tracing::warn!(%vm, error = %e, "cannot read the dirty bitmaps to remove old checkpoints");
            return;
        }
    };
    if !old.is_empty() {
        super::vm_replicate::drop_bitmaps(ctx, vm, &Vec::from_iter(old)).await;
    }
}

/// VM의 펌웨어 상태와 설정을 메모리에 읽는다(저장소 백업이 담는 것과 같다). 암호화 VM의 TPM 상태와 감싼 키는 담지 않는다.
async fn read_firmware(ctx: &Ctx, vm: Uuid) -> Result<SessionFirmware, String> {
    let vm = super::backup::saved_vm(ctx, vm)?;
    let Firmware { vars, tpm } = super::backup_store::read_firmware(ctx, &vm).await?;
    let tpm_encrypted = tpm.is_some() && vm.spec.encryption.is_some();
    let tpm = tpm.map(Zeroizing::new).filter(|_| !tpm_encrypted);
    let mut spec = vm.spec;
    if let Some(e) = &mut spec.encryption {
        e.redact();
    }
    let spec = serde_json::to_vec(&spec).map_err(|e| e.to_string())?;
    let blobs = [
        (FIRMWARE_UEFI_VARS, vars.map(Bytes::from)),
        (FIRMWARE_TPM, tpm.map(Bytes::from_owner)),
        (
            FIRMWARE_VM_SPEC,
            Some(Bytes::from_owner(Zeroizing::new(spec))),
        ),
    ];
    Ok(SessionFirmware {
        blobs: blobs
            .into_iter()
            .filter_map(|(name, b)| Some((name, b?)))
            .collect(),
        tpm_encrypted,
    })
}

async fn open_read(ctx: &Ctx, task: &Task, args: &Args<'_>) -> Result<(Opened, Ready), String> {
    let vm = get_vm(ctx, task.spec.target)?;
    check_settled(&vm)?;
    let running = vm.status.phase == VmPhase::Running;
    let stopped = vm.spec.power == PowerState::Stopped && is_down(&vm);
    if !running && !stopped {
        return Err("VM is being started; try again when it has settled".into());
    }
    let disks = ready_disks(ctx, &vm.spec)?;
    if disks.is_empty() {
        return Err("the VM has no disks".into());
    }
    if rbd::applies(ctx, &disks) {
        let (snapshots, ready) = rbd::open(ctx, task, args, &vm, disks).await?;
        return Ok((Opened::Snapshots(snapshots), ready));
    }
    let info = |i: usize, (volume, _): &(Volume, StoragePool), size: u64| DataDisk {
        index: i,
        volume: volume.name.clone(),
        volume_id: volume.id,
        size,
        encrypted: volume.spec.encryption.is_some(),
    };
    if running {
        let bitmaps = ctx
            .hv
            .backup_bitmaps(vm.id)
            .await
            .map_err(|e| format!("cannot read the dirty bitmaps: {e}"))?;
        check_chain_room(
            bitmaps.iter().flat_map(|d| &d.bitmaps).map(|b| &*b.name),
            args.chain,
        )?;
        // 체크포인트가 모든 디스크에 살아 있으면 증분
        let (parent, full_reason) = match args.since {
            None => (None, None),
            Some(since) => {
                let name = checkpoint_name(args.chain, since);
                let alive = !bitmaps.is_empty()
                    && bitmaps
                        .iter()
                        .all(|d| d.bitmaps.iter().any(|b| b.name == name && !b.inconsistent));
                if alive {
                    (Some(name), None)
                } else {
                    (
                        None,
                        Some(format!(
                            "checkpoint {since} is gone (a newer checkpoint, a snapshot revert, a disk \
                             change or a migration removed it); this backup is full"
                        )),
                    )
                }
            }
        };
        let req = FleeceRequest {
            run: task.id,
            parent,
            bitmap: checkpoint_name(args.chain, task.id),
            quiesce: args.quiesce && vm.spec.guest_agent.is_some(),
            reserve_min: ctx.config.fleece_reserve_min,
            min_free: ctx.config.fleece_min_free,
        };
        let export = ctx
            .hv
            .fleece_begin(vm.id, &req)
            .await
            .map_err(|e| format!("cannot freeze the disks: {e}"))?;
        let ready = Ready {
            incremental: req.parent.is_some(),
            full_reason,
            checkpoint: Some(task.id),
            warning: export.quiesced.warning(),
            consistency: Some(crate::tasks::snapshot::consistency(&export.quiesced)),
            firmware: Default::default(),
            disks: export
                .disks
                .iter()
                .enumerate()
                .map(|(i, d)| OpenDisk {
                    info: info(i, &disks[i.min(disks.len() - 1)], d.size),
                    socket: export.socket.clone(),
                    export: d.export.clone(),
                    dirty: d.dirty_context.clone(),
                    changed: None,
                })
                .collect(),
        };
        return Ok((Opened::Fleece(Box::new(req)), ready));
    }
    // 꺼진 VM: 읽기 전용 qemu-nbd
    let mut opened = Vec::new();
    let mut out = Vec::new();
    for (i, (volume, pool)) in disks.iter().enumerate() {
        let r = async {
            check_local(ctx, volume, pool)?;
            let mut src = ctx
                .storage
                .volume_source(pool, volume.id, volume.spec.format, None)
                .await
                .map_err(|e| format!("cannot read volume {:?}: {e}", volume.name))?;
            src.key = volume_secret(ctx, volume)?;
            let socket = socket_path(ctx, &format!("bapi{i}"), task.id);
            let s = ctx
                .storage
                .open_source(&ctx.config.qemu_nbd, &src, &socket)
                .await
                .map_err(|e| format!("cannot read volume {:?}: {e}", volume.name));
            if s.is_err() {
                let _ = ctx
                    .storage
                    .release_source(pool, volume.id, volume.spec.format, None)
                    .await;
            }
            s
        }
        .await;
        match r {
            Ok(s) => {
                out.push(OpenDisk {
                    info: info(i, &(volume.clone(), pool.clone()), s.size_bytes),
                    socket: s.socket.clone(),
                    export: s.export.clone(),
                    dirty: None,
                    changed: None,
                });
                opened.push((s, volume.clone(), pool.clone()));
            }
            Err(e) => {
                release_sources(ctx, opened).await;
                return Err(e);
            }
        }
    }
    let ready = Ready {
        incremental: false,
        full_reason: args
            .since
            .map(|_| "the VM is stopped; this backup is full".to_string()),
        checkpoint: None,
        warning: None,
        consistency: None,
        firmware: Default::default(),
        disks: out,
    };
    Ok((Opened::Sources(opened), ready))
}

async fn open_write(ctx: &Ctx, task: &Task) -> Result<(Opened, Ready), String> {
    let volume = ctx
        .cluster
        .get::<VolumeSpec>(task.spec.target)
        .map_err(|e| e.to_string())?
        .ok_or("volume not found")?;
    let api = ctx.config.api.as_ref().ok_or("this node runs no API")?;
    crate::backup_api::check_volume_free(api, &volume).map_err(|e| e.message)?;
    let pool = crate::backups::find_pool(api, &volume.spec.pool).map_err(|e| e.message)?;
    check_local(ctx, &volume, &pool)?;
    let mut src = ctx
        .storage
        .volume_source(&pool, volume.id, volume.spec.format, None)
        .await
        .map_err(|e| format!("cannot open volume {:?}: {e}", volume.name))?;
    src.key = volume_secret(ctx, &volume)?;
    let socket = socket_path(ctx, "bapiw", task.id);
    let target = match ctx
        .storage
        .open_target(&ctx.config.qemu_nbd, &src, &socket)
        .await
    {
        Ok(t) => t,
        Err(e) => {
            let _ = ctx
                .storage
                .release_source(&pool, volume.id, volume.spec.format, None)
                .await;
            return Err(format!(
                "cannot open volume {:?} for writing: {e}",
                volume.name
            ));
        }
    };
    let ready = Ready {
        incremental: false,
        full_reason: None,
        checkpoint: None,
        warning: None,
        consistency: None,
        firmware: Default::default(),
        disks: vec![OpenDisk {
            info: DataDisk {
                index: 0,
                volume: volume.name.clone(),
                volume_id: volume.id,
                size: target.size_bytes,
                encrypted: volume.spec.encryption.is_some(),
            },
            socket: target.socket.clone(),
            export: target.export.clone(),
            dirty: None,
            changed: None,
        }],
    };
    Ok((Opened::Target(Box::new((target, volume, pool))), ready))
}

async fn release_sources(ctx: &Ctx, opened: Vec<(NbdSource, Volume, StoragePool)>) {
    for (s, volume, pool) in opened {
        s.close().await;
        if let Err(e) = ctx
            .storage
            .release_source(&pool, volume.id, volume.spec.format, None)
            .await
        {
            tracing::warn!(volume = %volume.name, error = %e, "cannot release a backup API source");
        }
    }
}

async fn close(
    ctx: &Ctx,
    task: &Task,
    opened: Opened,
    session: &ApiSession,
    commit: bool,
) -> Result<(), String> {
    match opened {
        Opened::Fleece(req) => ctx
            .hv
            .fleece_end(task.spec.target, &req, commit)
            .await
            .map_err(|e| format!("cannot close the disk export: {e}")),
        Opened::Sources(opened) => {
            release_sources(ctx, opened).await;
            Ok(())
        }
        Opened::Snapshots(s) => {
            s.close(ctx, commit).await;
            Ok(())
        }
        Opened::Target(t) => {
            let (target, volume, pool) = *t;
            let mut result = Ok(());
            if let Some(mut c) = session.writer.lock().await.take() {
                if commit && let Err(e) = c.flush().await {
                    result = Err(format!("cannot flush volume {:?}: {e}", volume.name));
                }
                let _ = c.disconnect().await;
            } else if commit {
                // 쓴 것이 없어도 flush는 해 둔다(앞 연결이 깨졌을 수 있다).
                if let Ok(mut c) =
                    orbivisor_store::nbd::NbdClient::connect(&target.socket, &target.export, &[])
                        .await
                {
                    if let Err(e) = c.flush().await {
                        result = Err(format!("cannot flush volume {:?}: {e}", volume.name));
                    }
                    let _ = c.disconnect().await;
                }
            }
            target.close().await;
            if let Err(e) = ctx
                .storage
                .release_source(&pool, volume.id, volume.spec.format, None)
                .await
            {
                tracing::warn!(volume = %volume.name, error = %e, "cannot release a restore target");
            }
            result
        }
    }
}
