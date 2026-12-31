//! RBD 스냅샷으로 여는 읽기 세션(계획 196): 디스크가 모두 암호화하지 않은 RBD면 fleecing과 dirty bitmap 대신 스냅샷을 찍어 거기서
//! 읽고, 그 스냅샷을 체크포인트로 남긴다. VM을 껐다 켜거나 옮기거나 지난 스냅샷으로 되돌려도 다음 세션이 증분이고, 꺼진 VM도 증분이
//! 된다. 스냅샷은 VM과 따로 읽히므로 세션이 열려 있는 동안 VM의 줄을 잡지 않는다.
//!
//! RBD 스냅샷은 옛 블록을 붙잡아 풀을 채우므로 쓰지 않는 체크포인트는 [`MAX_AGE`] 뒤 지운다([`left`]).

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use orbivisor_driver::NbdSource;
use orbivisor_types::backup_api::{
    DataDisk, LABEL_CHECKPOINT, LABEL_CLOSE, LABEL_DISKS, checkpoint_name, parse_checkpoint,
};
use orbivisor_types::node::DR_REPLICATION;
use orbivisor_types::snapshot::Consistency;
use orbivisor_types::storage::{PoolBackend, StoragePool, Volume};
use orbivisor_types::task::{Task, TaskOp, TaskSpec};
use orbivisor_types::vm::{PowerState, Vm, VmPhase};
use uuid::Uuid;

use super::{Args, check_chain_room, prune_bitmaps};
use crate::backup_api::{OpenDisk, Ready, set_task_label};
use crate::tasks::Ctx;
use crate::tasks::backup_store::socket_path;
use crate::tasks::snapshot::{check_local, get_vm, is_down};

/// 쓰지 않는 체크포인트를 지우는 때
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

/// 디스크를 바꾸는 Task가 그 디스크를 읽는 세션이 닫히기를 기다리는 한도(도는 요청 30초를 품는다)
const CLOSE_WAIT: Duration = Duration::from_secs(60);
/// 같은 사슬의 앞 세션이 닫히기를 기다리는 시간
const OTHER_CLOSES: Duration = Duration::from_secs(5);

/// 스냅샷으로 여는 VM인지. 되돌린 때를 적지 않는 옛 노드가 있으면 다음 증분이 구역을 빠뜨릴 수 있으므로 모든 노드가 알 때만이다.
pub(super) fn applies(ctx: &Ctx, disks: &[(Volume, StoragePool)]) -> bool {
    disks.iter().all(|(v, p)| {
        matches!(p.spec.backend, PoolBackend::Rbd { .. }) && v.spec.encryption.is_none()
    }) && crate::cluster::require_feature(&ctx.cluster, DR_REPLICATION).is_ok()
}

/// 세션이 찍은 스냅샷과 그것을 읽는 `qemu-nbd`들
pub(super) struct Snapshots {
    tag: String,
    pub disks: Vec<(Volume, StoragePool)>,
    sources: Vec<NbdSource>,
}

impl Snapshots {
    /// 읽기를 끝낸다. `keep`이 아니면 스냅샷도 지운다.
    pub(super) async fn close(self, ctx: &Ctx, keep: bool) {
        for s in self.sources {
            s.close().await;
        }
        if !keep {
            remove(ctx, &self.disks, |tag| tag == self.tag).await;
        }
    }
}

pub(super) async fn open(
    ctx: &Ctx,
    task: &Task,
    args: &Args<'_>,
    vm: &Vm,
    disks: Vec<(Volume, StoragePool)>,
) -> Result<(Snapshots, Ready), String> {
    check_one_session(ctx, task, args.chain).await?;
    let mut tags = Vec::new();
    for (volume, pool) in &disks {
        check_local(ctx, volume, pool)?;
        tags.push(
            ctx.storage
                .snapshot_tags(pool, volume.id, volume.spec.format)
                .await
                .map_err(|e| {
                    format!("cannot read the snapshots of volume {:?}: {e}", volume.name)
                })?,
        );
    }
    check_chain_room(tags.iter().flatten().map(String::as_str), args.chain)?;
    let (parent, full_reason) = match args.since {
        None => (None, None),
        Some(since) => {
            let name = checkpoint_name(args.chain, since);
            let gone = match tags.iter().filter(|t| t.contains(&name)).count() {
                n if n == disks.len() => None,
                0 => Some(format!(
                    "checkpoint {since} is gone (a newer checkpoint, {} days without use or a disk move removed it)",
                    MAX_AGE.as_secs() / 86400
                )),
                _ => Some(format!("a disk was added after checkpoint {since}")),
            };
            match gone {
                None => (Some(name), None),
                Some(why) => (None, Some(format!("{why}; this backup is full"))),
            }
        }
    };
    let mut taken = Snapshots {
        tag: checkpoint_name(args.chain, task.id),
        disks,
        sources: vec![],
    };
    let opened = async {
        let took = take(ctx, task, args, vm, &taken).await?;
        let out = read(ctx, task, &mut taken, parent.as_deref()).await?;
        Ok((took, out))
    }
    .await;
    match opened {
        Ok(((warning, consistency), disks)) => Ok((
            taken,
            Ready {
                disks,
                incremental: parent.is_some(),
                full_reason,
                checkpoint: Some(task.id),
                warning,
                consistency,
                firmware: Default::default(),
            },
        )),
        Err(e) => {
            taken.close(ctx, false).await;
            Err(e)
        }
    }
}

/// 같은 사슬의 다른 세션이 열려 있으면 실패한다(commit이 서로의 스냅샷을 지운다). 방금 닫은 세션은 스냅샷을 지우는 데 잠시 걸리므로
/// [`OTHER_CLOSES`]까지 기다린다.
async fn check_one_session(ctx: &Ctx, task: &Task, chain: Option<&str>) -> Result<(), String> {
    let until = tokio::time::Instant::now() + OTHER_CLOSES;
    loop {
        let (_, tasks) = ctx.cluster.list::<TaskSpec>().map_err(|e| e.to_string())?;
        let other = tasks.iter().find(|t| {
            t.id != task.id
                && t.spec.target == task.spec.target
                && !t.status.state.is_finished()
                && t.labels.contains_key(LABEL_DISKS)
                && matches!(&t.spec.op, TaskOp::BackupApiSession { chain: c, .. } if c.as_deref() == chain)
        });
        match other {
            None => return Ok(()),
            Some(_) if tokio::time::Instant::now() < until => {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Some(t) => {
                return Err(format!(
                    "backup session {} of the same chain is still open; finish or close it first",
                    t.id
                ));
            }
        }
    }
}

/// 모든 디스크에 한 시점의 스냅샷을 찍는다. 켜진 VM은 QEMU가 transaction 하나로 찍는다(VM을 멈추지 않는다). 얼리지 못했으면
/// 그 경고를 돌려준다.
async fn take(
    ctx: &Ctx,
    task: &Task,
    args: &Args<'_>,
    vm: &Vm,
    s: &Snapshots,
) -> Result<(Option<String>, Option<Consistency>), String> {
    let failed = |e| format!("cannot take a snapshot of the disks: {e}");
    if vm.status.phase == VmPhase::Running {
        if let Err(e) = ctx.hv.clear_backup_leftovers(vm.id).await {
            tracing::warn!(vm = %vm.id, error = %e, "cannot clear backup jobs left on the VM");
        }
        // 앞 버전이 이 사슬에 남긴 비트맵은 이제 쓰지 않는다.
        prune_bitmaps(ctx, vm.id, args.chain, task.id).await;
        let quiesce = args.quiesce && vm.spec.guest_agent.is_some();
        let quiesced = ctx
            .hv
            .snapshot_save(vm.id, &s.tag, false, quiesce)
            .await
            .map_err(failed)?;
        let consistency = crate::tasks::snapshot::consistency(&quiesced);
        return Ok((quiesced.warning(), Some(consistency)));
    }
    for (volume, pool) in &s.disks {
        ctx.storage
            .snapshot_create(pool, volume.id, volume.spec.format, &s.tag)
            .await
            .map_err(failed)?;
    }
    // 디스크마다 따로 찍었으므로 그사이 켜졌으면 시점이 어긋난다.
    let now = get_vm(ctx, vm.id)?;
    if now.spec.power != PowerState::Stopped || !is_down(&now) {
        return Err("the VM was started while the snapshot was taken; try again".into());
    }
    Ok((None, None))
}

/// 찍은 스냅샷을 읽기 전용으로 열고, `parent`가 있으면 그 뒤 바뀐 구역을 구한다.
async fn read(
    ctx: &Ctx,
    task: &Task,
    s: &mut Snapshots,
    parent: Option<&str>,
) -> Result<Vec<OpenDisk>, String> {
    let ids: Vec<String> = s.disks.iter().map(|(v, _)| v.id.to_string()).collect();
    set_task_label(&ctx.cluster, task.id, LABEL_DISKS, &ids.join(",")).await?;
    let mut out = Vec::new();
    for (i, (volume, pool)) in s.disks.iter().enumerate() {
        let failed = |e| format!("cannot read volume {:?}: {e}", volume.name);
        let format = volume.spec.format;
        let src = ctx
            .storage
            .volume_source(pool, volume.id, format, Some(&s.tag))
            .await
            .map_err(failed)?;
        let changed = match parent {
            Some(parent) => Some(Arc::new(
                ctx.storage
                    .snapshot_diff(pool, volume.id, format, parent, &s.tag)
                    .await
                    .map_err(failed)?,
            )),
            None => None,
        };
        let socket = socket_path(ctx, &format!("bapi{i}"), task.id);
        let nbd = ctx
            .storage
            .open_source(&ctx.config.qemu_nbd, &src, &socket)
            .await
            .map_err(failed)?;
        out.push(OpenDisk {
            info: DataDisk {
                index: i,
                volume: volume.name.clone(),
                volume_id: volume.id,
                size: nbd.size_bytes,
                encrypted: volume.spec.encryption.is_some(),
            },
            socket: nbd.socket.clone(),
            export: nbd.export.clone(),
            dirty: None,
            changed,
        });
        s.sources.push(nbd);
    }
    Ok(out)
}

/// 사슬 `chain`의 스냅샷을 `keep` 하나만 남긴다. 지우지 못한 것은 다음 commit이나 [`left`]가 지운다.
pub(super) async fn prune(
    ctx: &Ctx,
    disks: &[(Volume, StoragePool)],
    chain: Option<&str>,
    keep: Uuid,
) {
    remove(ctx, disks, |tag| {
        parse_checkpoint(tag).is_some_and(|(c, id)| c.as_deref() == chain && id != keep)
    })
    .await;
}

async fn remove(ctx: &Ctx, disks: &[(Volume, StoragePool)], which: impl Fn(&str) -> bool) {
    for (volume, pool) in disks {
        let format = volume.spec.format;
        let r = async {
            for tag in ctx.storage.snapshot_tags(pool, volume.id, format).await? {
                if which(&tag) {
                    ctx.storage
                        .snapshot_delete(pool, volume.id, format, &tag)
                        .await?;
                }
            }
            Ok::<_, orbivisor_driver::DriverError>(())
        };
        if let Err(e) = r.await {
            tracing::warn!(volume = %volume.name, error = %e, "cannot remove a backup checkpoint");
        }
    }
}

/// 볼륨의 태그 `tags` 가운데 지울 체크포인트: 끝맺지 못한 세션의 것과 [`MAX_AGE`]가 지난 것. 열린 세션의 것과 그 기준은 남긴다.
pub(in crate::tasks) async fn left(
    ctx: &Ctx,
    volume: &Volume,
    pool: &StoragePool,
    tags: &[String],
) -> Vec<String> {
    let mut found: Vec<(&String, Uuid)> = tags
        .iter()
        .filter_map(|t| Some((t, parse_checkpoint(t)?.1)))
        .collect();
    if found.is_empty() {
        return vec![];
    }
    let old = ctx
        .storage
        .snapshot_tags_older_than(pool, volume.id, volume.spec.format, MAX_AGE)
        .await;
    let (Ok(old), Ok((_, tasks))) = (old, ctx.cluster.list::<TaskSpec>()) else {
        return vec![];
    };
    let open: HashSet<Uuid> = tasks
        .iter()
        .filter(|t| !t.status.state.is_finished())
        .filter_map(|t| match t.spec.op {
            TaskOp::BackupApiSession { since, .. } => Some([Some(t.id), since]),
            _ => None,
        })
        .flatten()
        .flatten()
        .collect();
    found.retain(|(tag, id)| {
        let unfinished = tasks
            .iter()
            .any(|t| t.id == *id && !t.labels.contains_key(LABEL_CHECKPOINT));
        !open.contains(id) && (unfinished || old.contains(tag))
    });
    found.into_iter().map(|(tag, _)| tag.clone()).collect()
}

/// 볼륨 `volumes`의 스냅샷을 읽는 세션을 닫는다. 디스크를 바꾸는 Task(되돌리기·지우기·옮기기·평탄화)가 부른다: 읽는 쪽이 이미지를
/// 열고 있으면 Ceph가 그 일을 받지 않으며, 몇 시간 걸리는 백업보다 운영이 먼저다. 세션의 노드가 답하지 않으면 기다리기를 그치고
/// 저장소의 확인에 맡긴다.
pub(in crate::tasks) async fn close_readers(ctx: &Ctx, volumes: &[Uuid], why: &str) {
    let readers = || -> Vec<Uuid> {
        let Ok((_, tasks)) = ctx.cluster.list::<TaskSpec>() else {
            return vec![];
        };
        tasks
            .iter()
            .filter(|t| {
                !t.status.state.is_finished()
                    && t.labels.get(LABEL_DISKS).is_some_and(|ids| {
                        ids.split(',')
                            .any(|id| volumes.iter().any(|v| id.parse() == Ok(*v)))
                    })
            })
            .map(|t| t.id)
            .collect()
    };
    for id in readers() {
        tracing::info!(session = %id, why, "closing a backup API session");
        if let Err(e) = set_task_label(&ctx.cluster, id, LABEL_CLOSE, why).await {
            tracing::warn!(session = %id, error = %e, "cannot close a backup API session");
        }
    }
    let closed = async {
        while !readers().is_empty() {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    if tokio::time::timeout(CLOSE_WAIT, closed).await.is_err() {
        tracing::warn!("a backup API session did not close in time");
    }
}
