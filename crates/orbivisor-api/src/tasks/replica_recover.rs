//! 복제 시점으로 VM 만들기(계획 196 3부). 시험은 시점의 디스크를 새 볼륨으로 복사하고, 장애 조치는 머리를 시점으로 되돌려 그대로 VM의
//! 디스크로 쓴다(크기와 무관하게 곧 끝난다).
//!
//! 장애 조치는 어디서 끊겨도 고른 시점과 그 앞의 시점들이 남는다: 복제를 멈추고, 되돌리기 전에 그 사실을 적고(다시 돌리면 다음 회차가
//! 디스크를 모두 견준다), VM을 만든 뒤에야 볼륨을 넘긴다([`failover::finish`]).

use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::time::Duration;

use orbivisor_driver::{tpm_state_path, uefi_vars_path};
use orbivisor_store::nbd::{NbdClient, NbdError};
use orbivisor_types::backup::RestoreRemap;
use orbivisor_types::backup_api::{FIRMWARE_TPM, FIRMWARE_UEFI_VARS};
use orbivisor_types::disk_key::Purpose;
use orbivisor_types::dr::replica::{
    ReplicaFailover, VmReplica, VmReplicaSpec, kept_points, parse_point_tag, point_tag,
};
use orbivisor_types::resource::Resource;
use orbivisor_types::storage::{StoragePool, Volume, VolumeSpec};
use orbivisor_types::task::Task;
use orbivisor_types::task_failure::{TaskFailure, code};
use orbivisor_types::vm::{Vm, VmSpec};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::backup::{apply_remap, available_media, ready_pool};
use super::backup_store::socket_path;
use super::clone::{create_vm, identity_warning, made, volume_name};
use super::failure::coded;
use super::firmware::place_private_bytes;
use super::snapshot::record_size;
use super::{Ctx, fresh_encryption, mark_ready, volume_secret};
use crate::dr::replica::{failover, point as recovery_point};

/// 펌웨어 볼륨에서 한 번에 읽는 크기
const READ: u32 = 4 << 20;
/// 펌웨어 상태 하나와 그 목록의 크기 한도(회차가 받는 한도보다 크다)
const MAX_STATE: u64 = 128 << 20;
const MAX_HEAD: u64 = 64 << 10;

/// 만들 VM
pub(super) struct NewVm<'a> {
    pub name: &'a str,
    pub folder: Option<Uuid>,
    pub remap: Option<&'a RestoreRemap>,
}

pub(super) async fn recover(
    ctx: &Ctx,
    task: &Task,
    replica: Uuid,
    point: Uuid,
    to: NewVm<'_>,
    test: bool,
) -> Result<Option<String>, String> {
    let now = || ctx.cluster.get::<VmReplicaSpec>(replica).ok().flatten();
    let running = now().is_some_and(|r| !r.spec.paused);
    let done = make(ctx, task, replica, point, to, test).await;
    // 디스크를 건드리기 전에 실패한 장애 조치는 복제를 멈춰 둘 까닭이 없다.
    if done.is_err() && !test && running && now().is_some_and(|r| r.status.failover.is_none()) {
        let resumed = failover::update_spec(&ctx.cluster, replica, |s| s.paused = false).await;
        if let Err(e) = resumed {
            tracing::warn!(error = %e, "cannot resume a replica after a failover that did not start");
        }
    }
    done
}

async fn make(
    ctx: &Ctx,
    task: &Task,
    replica: Uuid,
    point: Uuid,
    to: NewVm<'_>,
    test: bool,
) -> Result<Option<String>, String> {
    let text = |e: orbivisor_cluster::ClusterError| e.to_string();
    if (ctx.cluster.get_by_name::<VmSpec>(to.name).map_err(text)?).is_some() {
        return Err(coded(
            TaskFailure::new(code::RESTORE_NAME_TAKEN).param("name", to.name),
            format!("VM {:?} already exists", to.name),
        ));
    }
    // 장애 조치면 도는 회차가 머리를 놓기를 기다리고, 끝날 때까지 쥔다.
    let _head = match test {
        true => None,
        false => {
            failover::update_spec(&ctx.cluster, replica, |s| s.paused = true)
                .await
                .map_err(text)?;
            Some(failover::lock(replica).await)
        }
    };
    let api = ctx.config.api.as_ref().ok_or("this node runs no API")?;
    let (replica, copy) = recovery_point(api, point).map_err(|e| e.message)?;
    if replica.spec.node != ctx.config.node {
        return Err(format!(
            "the replica of VM {:?} moved to another node; try again",
            replica.spec.vm
        ));
    }
    let pool = ready_pool(ctx, &replica.spec.pool)?;
    let mut spec = copy.spec.vm_spec;
    let heads = disk_heads(ctx, &replica, &spec)?;
    let tag = point_tag(point);
    let firmware = firmware_head(ctx, &replica, &pool, &tag).await?;
    for v in &heads {
        let tags = ctx.storage.snapshot_tags(&pool, v.id, v.spec.format).await;
        let tags = tags.map_err(|e| format!("cannot read volume {:?}: {e}", v.name))?;
        if !tags.contains(&tag) {
            return Err(format!(
                "volume {:?} does not hold this recovery point",
                v.name
            ));
        }
    }

    let mut new: Vm = Resource::new(to.name, VmSpec::clone(&spec));
    new.id = task.spec.target;
    if let Some(enc) = spec.encryption.take() {
        new.spec.encryption = Some(fresh_encryption(ctx, &enc, new.id, Purpose::Tpm).await?);
    }
    new.spec.folder = to.folder;
    let strict = apply_remap(ctx, &mut new.spec, to.remap)?;
    if let Some(r) = to.remap {
        new.labels.extend(r.labels.clone());
    }
    let mut warnings = available_media(ctx, &mut new.spec)?;
    warnings.extend(identity_warning("the recovered VM", &new.spec));
    if let Some(v) = &firmware {
        place_firmware(ctx, task, &pool, v, &tag, &mut new).await?;
    }
    let disks = match test {
        true => copy_disks(ctx, task, &pool, &heads, &tag, to.name).await?,
        false => heads,
    };
    for (disk, volume) in new.spec.disks.iter_mut().zip(&disks) {
        disk.volume.clone_from(&volume.name);
    }
    new.spec.ha = None;
    for nic in &mut new.spec.nics {
        nic.mac = None;
    }
    new.spec
        .validate()
        .map_err(|e| format!("invalid VM settings in the recovery point: {e}"))?;
    let old = match test {
        true => Vec::new(),
        false => revert(ctx, &replica, &pool, point, new.id).await?,
    };
    create_vm(ctx, task, new, None, false, strict, &mut warnings).await?;
    if !test {
        drop_points(ctx, &pool, &disks, &old).await;
        failover::finish(&ctx.cluster, replica.id)
            .await
            .map_err(text)?;
    }
    Ok((!warnings.is_empty()).then(|| warnings.join("; ")))
}

/// 시점의 VM 설정에 적힌 차례의 디스크 머리들
fn disk_heads(ctx: &Ctx, replica: &VmReplica, spec: &VmSpec) -> Result<Vec<Volume>, String> {
    let mut heads = Vec::with_capacity(spec.disks.len());
    for disk in &spec.disks {
        let volume = ctx
            .cluster
            .get_by_name::<VolumeSpec>(&disk.volume)
            .map_err(|e| e.to_string())?
            .filter(|v| v.spec.replica_of == Some(replica.id))
            .ok_or_else(|| format!("disk {:?} is not part of the replica", disk.volume))?;
        heads.push(volume);
    }
    Ok(heads)
}

async fn firmware_head(
    ctx: &Ctx,
    replica: &VmReplica,
    pool: &StoragePool,
    tag: &str,
) -> Result<Option<Volume>, String> {
    for d in replica.spec.volumes.iter().filter(|d| d.source.is_none()) {
        let volume = ctx.cluster.get::<VolumeSpec>(d.volume);
        let Some(v) = volume.map_err(|e| e.to_string())? else {
            continue;
        };
        let tags = ctx.storage.snapshot_tags(pool, v.id, v.spec.format).await;
        let tags = tags.map_err(|e| format!("cannot read volume {:?}: {e}", v.name))?;
        if tags.iter().any(|t| t == tag) {
            return Ok(Some(v));
        }
    }
    Ok(None)
}

/// 시험: 시점의 디스크를 새 볼륨으로 복사한다. 그사이 회차가 머리에 써도 스냅샷은 바뀌지 않는다.
async fn copy_disks(
    ctx: &Ctx,
    task: &Task,
    pool: &StoragePool,
    heads: &[Volume],
    tag: &str,
    vm: &str,
) -> Result<Vec<Volume>, String> {
    let (_, volumes) = ctx
        .cluster
        .list::<VolumeSpec>()
        .map_err(|e| e.to_string())?;
    let mut taken: HashSet<String> = volumes.into_iter().map(|v| v.name).collect();
    let mut copies = Vec::with_capacity(heads.len());
    for (i, head) in heads.iter().enumerate() {
        let name = volume_name(vm, &format!("disk{i}"), |n| taken.contains(n));
        taken.insert(name.clone());
        let spec = VolumeSpec {
            encryption: None,
            replica_of: None,
            ..head.spec.clone()
        };
        let mut copy: Volume = Resource::new(name, spec);
        copy.status.node = Some(ctx.config.node);
        if let Some(enc) = &head.spec.encryption {
            copy.spec.encryption = Some(fresh_encryption(ctx, enc, copy.id, Purpose::Disk).await?);
        }
        // 만들기 전에 적는다. 만들기가 끝났는지 모르는 채 끊겨도 정리가 찾는다.
        made(ctx, task.id, |m| m.volumes.push(copy.id));
        ctx.cluster
            .create(&copy)
            .await
            .map_err(|e| format!("cannot create volume {:?}: {e}", copy.name))?;
        let format = head.spec.format;
        ctx.storage
            .copy_volume(
                pool,
                head.id,
                format,
                Some(tag),
                true,
                pool,
                copy.id,
                format,
            )
            .await
            .map_err(|e| format!("cannot copy volume {:?}: {e}", head.name))?;
        copies.push(copy);
    }
    for copy in &copies {
        mark_ready(ctx, copy, pool).await;
    }
    Ok(copies)
}

/// 장애 조치: 머리들을 시점 `point`로 되돌린다. 그보다 새 시점은 먼저 지운다(ZFS는 가장 새 스냅샷으로만 되돌린다). 앞의 시점은 VM을
/// 만들 때까지 모두 남기고, 그 뒤에 지울 것([`kept_points`] 밖)을 돌려준다.
async fn revert(
    ctx: &Ctx,
    replica: &VmReplica,
    pool: &StoragePool,
    point: Uuid,
    vm: Uuid,
) -> Result<Vec<Uuid>, String> {
    // 그사이 다른 노드가 이 복제를 맡았으면 머리를 건드리지 않는다.
    ctx.cluster
        .read_index(Duration::from_secs(5))
        .await
        .map_err(|e| e.to_string())?;
    failover::update_status(&ctx.cluster, replica.id, |s| {
        s.failover = Some(ReplicaFailover { vm, point });
        s.checkpoint = None;
        s.pending = None;
        let at = s.points.iter().position(|p| p.id == point);
        s.points.truncate(at.map_or(0, |at| at + 1));
    })
    .await
    .map_err(|e| e.to_string())?;
    let now = ctx
        .cluster
        .get::<VmReplicaSpec>(replica.id)
        .map_err(|e| e.to_string())?
        .filter(|r| r.spec.node == ctx.config.node && r.status.points.iter().any(|p| p.id == point))
        .ok_or("the replica changed while it was being failed over; try again")?;
    let left: BTreeSet<Uuid> = now.status.points.iter().map(|p| p.id).collect();
    for d in &now.spec.volumes {
        let volume = ctx
            .cluster
            .get::<VolumeSpec>(d.volume)
            .map_err(|e| e.to_string())?;
        let Some(v) = volume else { continue };
        let (id, format) = (v.id, v.spec.format);
        let failed = |e| format!("cannot prepare volume {:?}: {e}", v.name);
        let tags = ctx.storage.snapshot_tags(pool, id, format).await;
        let tags = tags.map_err(failed)?;
        for tag in &tags {
            if parse_point_tag(tag).is_some_and(|p| !left.contains(&p)) {
                let gone = ctx.storage.snapshot_delete(pool, id, format, tag).await;
                gone.map_err(failed)?;
            }
        }
        let tag = point_tag(point);
        if d.source.is_some() && tags.contains(&tag) {
            // 넘겨받은 디스크에는 그 VM을 백업하던 비트맵이 있을 수 있다. 비트맵이 있는 qcow2는 되돌릴 수 없다.
            let dropped = ctx.storage.drop_backup_bitmaps(pool, id, format).await;
            dropped.map_err(failed)?;
            let done = ctx.storage.snapshot_revert(pool, id, format, &tag).await;
            done.map_err(failed)?;
            // 시점 뒤에 늘린 크기는 되돌아간다.
            record_size(ctx, &v, pool).await;
        }
    }
    let kept = kept_points(&now.status, point);
    let old = left
        .into_iter()
        .filter(|p| !kept.iter().any(|k| k.id == *p));
    Ok(old.collect())
}

/// 장애 조치한 VM에 남기지 않는 시점 `points`의 스냅샷을 지운다. 지우지 못한 것은 자리만 차지한다.
async fn drop_points(ctx: &Ctx, pool: &StoragePool, heads: &[Volume], points: &[Uuid]) {
    for v in heads {
        for tag in points.iter().map(|p| point_tag(*p)) {
            let (id, format) = (v.id, v.spec.format);
            if let Err(e) = ctx.storage.snapshot_delete(pool, id, format, &tag).await {
                tracing::warn!(volume = %v.name, tag, error = %e, "cannot remove an old recovery point");
            }
        }
    }
}

/// 시점의 UEFI 변수와 TPM 상태를 새 VM의 것으로 둔다. 다른 노드에서 켜면 이 노드에서 받아 간다.
async fn place_firmware(
    ctx: &Ctx,
    task: &Task,
    pool: &StoragePool,
    volume: &Volume,
    tag: &str,
    new: &mut Vm,
) -> Result<(), String> {
    let Some(dir) = &ctx.config.state_dir else {
        return Ok(());
    };
    for (name, state) in read_firmware(ctx, task, pool, volume, tag).await? {
        let failed = |e| format!("cannot restore the firmware state {name:?}: {e}");
        match name.as_str() {
            FIRMWARE_UEFI_VARS => {
                let to = uefi_vars_path(dir, new.id);
                made(ctx, task.id, |m| m.vars = Some(to.clone()));
                let placed = place_private_bytes(state.to_vec(), &to).await;
                placed.map_err(failed)?;
                new.status.firmware_node = Some(ctx.config.node);
            }
            FIRMWARE_TPM if new.spec.tpm => {
                let to = tpm_state_path(dir, new.id);
                made(ctx, task.id, |m| m.tpm = to.parent().map(Path::to_path_buf));
                let placed = place_private_bytes(state.to_vec(), &to).await;
                new.status.tpm_sha256 = Some(placed.map_err(failed)?);
                new.status.firmware_node = Some(ctx.config.node);
                new.status.tpm_node = Some(ctx.config.node);
            }
            _ => {}
        }
    }
    Ok(())
}

type States = Vec<(String, Zeroizing<Vec<u8>>)>;

/// 펌웨어 볼륨의 내용(회차가 쓴 모양 — `dr::replica::agent`의 `firmware`)
async fn read_firmware(
    ctx: &Ctx,
    task: &Task,
    pool: &StoragePool,
    volume: &Volume,
    tag: &str,
) -> Result<States, String> {
    let failed = |e: String| format!("cannot read the firmware state of the recovery point: {e}");
    let (id, format) = (volume.id, volume.spec.format);
    let mut src = ctx
        .storage
        .volume_source(pool, id, format, Some(tag))
        .await
        .map_err(|e| failed(e.to_string()))?;
    src.key = volume_secret(ctx, volume)?;
    let socket = socket_path(ctx, "drf", task.id);
    let opened = ctx
        .storage
        .open_source(&ctx.config.qemu_nbd, &src, &socket)
        .await;
    let read = match opened {
        Ok(nbd) => {
            let read = async {
                let mut client = NbdClient::connect(&nbd.socket, &nbd.export, &[]).await?;
                let states = parse_firmware(&mut client).await;
                let _ = client.disconnect().await;
                states
            }
            .await;
            nbd.close().await;
            read.map_err(|e| failed(e.to_string()))
        }
        Err(e) => Err(failed(e.to_string())),
    };
    if let Err(e) = ctx
        .storage
        .release_source(pool, id, format, Some(tag))
        .await
    {
        tracing::warn!(volume = %volume.name, error = %e, "cannot release the firmware state of a replica");
    }
    read
}

async fn parse_firmware(client: &mut NbdClient) -> Result<States, NbdError> {
    let bad = |what: &str| NbdError::from(std::io::Error::other(format!("bad {what}")));
    let len = client.read(0, 8).await?;
    let len = u64::from_le_bytes(len.try_into().map_err(|_| bad("length"))?);
    if len > MAX_HEAD {
        return Err(bad("header"));
    }
    let head = client.read(8, len as u32).await?;
    let head: Vec<(String, u64)> = serde_json::from_slice(&head).map_err(|_| bad("header"))?;
    let mut at = 8 + len;
    let mut states = Vec::new();
    for (name, len) in head {
        if len > MAX_STATE {
            return Err(bad("state size"));
        }
        let end = at + len;
        let mut state = Zeroizing::new(Vec::with_capacity(len as usize));
        while at < end {
            let n = u32::try_from(end - at).unwrap_or(READ).min(READ);
            state.extend(client.read(at, n).await?);
            at += u64::from(n);
        }
        states.push((name, state));
    }
    Ok(states)
}
