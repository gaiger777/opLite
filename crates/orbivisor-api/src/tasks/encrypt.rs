//! 평문 VM ↔ 암호화 VM 바꾸기(계획 103 §7, `vm-encrypt`·`vm-decrypt`): 꺼진 VM의 디스크마다 같은 풀에 새 볼륨(암호화면 공급자의
//! 새 DEK)을 만들고 옛 볼륨의 내용을 옮긴 뒤(쓰기 `qemu-nbd` 대상 + `qemu-img convert -n` — 모든 풀 종류에 같은 길) VM 스펙의
//! 디스크를 바꿔 끼우고 `encryption`을 두거나 빼고 옛 볼륨을 지운다. 스냅샷이 있으면(그 디스크 상태를 옮길 수 없다)·연결
//! 복제 디스크면(평탄화 먼저) 거절한다. vTPM 상태가 있으면(`tpm_sha256`) 이 노드로 맞춘 뒤(`tpm_node`·사본에서 받기) 옛 키에서
//! 새 키로 바꿔 쓰고(swtpm 저장·불러오기 — swtpm은 키가 바뀐 상태를 읽지 못한다, 103-5) 이 노드를 `tpm_node`로, 새 해시를
//! `tpm_sha256`으로 쓰고 사본(옛 키)을 비운다. 실패하면 만든 새 볼륨을 정리가 지운다(옛 볼륨·VM 스펙·TPM 상태는 그대로).

use std::collections::HashSet;

use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_types::disk_key::Purpose;
use orbivisor_types::resource::Resource;
use orbivisor_types::snapshot::SnapshotSpec;
use orbivisor_types::storage::{StoragePool, Volume, VolumeSpec};
use orbivisor_types::task::Task;
use orbivisor_types::vm::{PowerState, VmSpec};

use super::backup_store::socket_path;
use super::clone::{made, volume_name};
use super::snapshot::{get_vm, is_down, ready_disks};
use super::{Ctx, mark_ready, remove_volume_wiping, volume_secret};

/// `provider`가 있으면 그 공급자로 암호화, 없으면 풀기
pub(super) async fn run(ctx: &Ctx, task: &Task, provider: Option<&str>) -> Result<(), String> {
    let encrypt = provider.is_some();
    let vm = get_vm(ctx, task.spec.target)?;
    if vm.spec.power != PowerState::Stopped || !is_down(&vm) {
        return Err("VM is running; stop it first".into());
    }
    if encrypt == vm.spec.encryption.is_some() {
        return Ok(());
    }
    let (_, snapshots) = ctx
        .cluster
        .list::<SnapshotSpec>()
        .map_err(|e| e.to_string())?;
    if snapshots.iter().any(|s| s.spec.vm == vm.id) {
        return Err("VM has snapshots; delete them first".into());
    }
    let api = ctx.config.api.as_ref().ok_or("this node runs no API")?;
    // vTPM 상태를 디스크를 옮기기 전에 이 노드로 맞춘다(받지 못하면 일찍 실패). TPM을 꺼 둔 VM의 상태도 바꾼다.
    let has_tpm = vm.status.tpm_sha256.is_some();
    if has_tpm {
        let mut on = vm.clone();
        on.spec.tpm = true;
        super::firmware::current_tpm(ctx, &on)
            .await?
            .ok_or("no TPM state directory on this node")?;
    }
    let provider = match provider {
        Some(name) => Some(crate::encryption::provider(api, name).map_err(|e| e.message)?),
        None => None,
    };
    let disks = ready_disks(ctx, &vm.spec)?;
    let (_, volumes) = ctx
        .cluster
        .list::<VolumeSpec>()
        .map_err(|e| e.to_string())?;
    let mut taken: HashSet<String> = volumes.into_iter().map(|v| v.name).collect();
    let mut swaps: Vec<(Volume, Volume)> = Vec::new();
    for (old, pool) in &disks {
        // 평문 VM에 이미 붙은 암호화 볼륨은 그대로 쓴다.
        if old.spec.encryption.is_some() == encrypt {
            continue;
        }
        if old.spec.base.is_some() {
            return Err(format!(
                "volume {:?} is a linked clone; flatten it first",
                old.name
            ));
        }
        let name = volume_name(&old.name, if encrypt { "enc" } else { "plain" }, |n| {
            taken.contains(n)
        });
        taken.insert(name.clone());
        let mut new: Volume = Resource::new(
            name,
            VolumeSpec {
                encryption: None,
                base: None,
                ..old.spec.clone()
            },
        );
        new.labels.clone_from(&old.labels);
        new.status.node = Some(ctx.config.node);
        if let Some(p) = &provider {
            new.spec.encryption = Some(
                crate::encryption::fresh(api, p, new.id, Purpose::Disk)
                    .await
                    .map_err(|e| e.message)?,
            );
        }
        // 만들기 전에 적는다(실패하면 정리가 지운다).
        made(ctx, task.id, |m| m.volumes.push(new.id));
        ctx.cluster
            .create(&new)
            .await
            .map_err(|e| format!("cannot create volume {:?}: {e}", new.name))?;
        copy_into(ctx, task, pool, old, &new)
            .await
            .map_err(|e| format!("cannot convert volume {:?}: {e}", old.name))?;
        swaps.push((old.clone(), new));
    }
    for (_, new) in &swaps {
        let pool = &disks
            .iter()
            .find(|(v, _)| v.spec.pool == new.spec.pool)
            .expect("same pool")
            .1;
        mark_ready(ctx, new, pool).await;
    }
    // vTPM DEK(붙는 자료는 VM id)
    let tpm = match &provider {
        Some(p) => Some(
            crate::encryption::fresh(api, p, vm.id, Purpose::Tpm)
                .await
                .map_err(|e| e.message)?,
        ),
        None => None,
    };
    // vTPM 상태를 새 키로 바꿔 쓴다(이 노드의 KEK로 푼 DEK — 붙는 자료는 VM id).
    let keys = if has_tpm {
        let from = tpm_key(api, vm.spec.encryption.as_ref(), vm.id).await?;
        Some((from, tpm_key(api, tpm.as_ref(), vm.id).await?))
    } else {
        None
    };
    let converted = match &keys {
        Some((from, to)) => Some(
            ctx.hv
                .convert_tpm_state(vm.id, from.as_ref(), to.as_ref())
                .await
                .map_err(|e| format!("cannot convert the vTPM state: {e}"))?,
        ),
        None => None,
    };
    if let Err(e) = swap(ctx, vm.id, &swaps, tpm).await {
        if let Some((from, to)) = &keys
            && let Err(e) = ctx
                .hv
                .convert_tpm_state(vm.id, to.as_ref(), from.as_ref())
                .await
        {
            tracing::error!(vm = %vm.id, error = %e, "cannot convert the vTPM state back");
        }
        return Err(e);
    }
    if let Some(hash) = converted {
        let me = ctx.config.node;
        super::firmware::update_vm_status(ctx, vm.id, |s| {
            s.tpm_sha256 = Some(hash.clone());
            s.tpm_node = Some(me);
            s.firmware_copies.clear();
            true
        })
        .await?;
    }
    // 바꿔 끼웠다: 새 볼륨은 VM의 것이다(정리가 지우지 않는다). 옛 평문 볼륨은 풀의 `wipe_on_delete`대로 남은 데이터를
    // 지운 뒤 지운다(계획 127-5).
    ctx.cloned.lock().unwrap().remove(&task.id);
    for (old, _) in &swaps {
        if let Err(e) = remove_volume_wiping(ctx, old.id, task.id).await {
            tracing::warn!(volume = %old.name, error = ?e, "cannot remove the volume replaced by vm encrypt");
        }
    }
    Ok(())
}

/// 감싼 vTPM DEK `enc`(없으면 평문)를 이 노드의 KEK로 푼다.
async fn tpm_key(
    api: &crate::state::AppState,
    enc: Option<&orbivisor_types::key_provider::VolumeEncryption>,
    vm: uuid::Uuid,
) -> Result<Option<orbivisor_types::disk_key::Dek>, String> {
    match enc {
        Some(e) => crate::encryption::unwrap(api, e, vm, Purpose::Tpm)
            .await
            .map(Some)
            .map_err(|e| e.message),
        None => Ok(None),
    }
}

/// 새 볼륨 `new`를 저장소에 만들고(암호화면 그 DEK로) 옛 볼륨 `old`의 내용을 쓴다: 대상은 쓰기 `qemu-nbd`, 원본은 `qemu-img
/// convert -n`. 두 쪽 모두 이 노드의 KEK로 푼 문구를 붙인다.
async fn copy_into(
    ctx: &Ctx,
    task: &Task,
    pool: &StoragePool,
    old: &Volume,
    new: &Volume,
) -> Result<(), String> {
    let (size, format) = (old.spec.size_bytes, old.spec.format);
    match volume_secret(ctx, new)? {
        Some(key) => {
            ctx.storage
                .create_encrypted_volume(pool, new.id, size, format, &key)
                .await
        }
        None => ctx.storage.create_volume(pool, new.id, size, format).await,
    }
    .map_err(|e| e.to_string())?;
    let mut src = ctx
        .storage
        .volume_source(pool, old.id, format, None)
        .await
        .map_err(|e| e.to_string())?;
    src.key = volume_secret(ctx, old)?;
    let copied = async {
        let mut dst = ctx
            .storage
            .volume_source(pool, new.id, format, None)
            .await
            .map_err(|e| e.to_string())?;
        dst.key = volume_secret(ctx, new)?;
        let socket = socket_path(ctx, "enc", task.id);
        let target = ctx
            .storage
            .open_target(&ctx.config.qemu_nbd, &dst, &socket)
            .await
            .map_err(|e| e.to_string())?;
        let written = ctx
            .storage
            .write_to_nbd(
                &ctx.config.qemu_img,
                &src,
                &target.socket,
                &target.export,
                true,
            )
            .await
            .map_err(|e| e.to_string());
        target.close().await;
        if let Err(e) = ctx.storage.release_source(pool, new.id, format, None).await {
            tracing::warn!(volume = %new.name, error = %e, "cannot release converted volume");
        }
        written
    }
    .await;
    if let Err(e) = ctx.storage.release_source(pool, old.id, format, None).await {
        tracing::warn!(volume = %old.name, error = %e, "cannot release source volume");
    }
    copied
}

/// VM 스펙의 디스크를 새 볼륨으로 바꾸고 `encryption`을 `tpm`으로 쓴다(그사이 켜졌으면 실패).
async fn swap(
    ctx: &Ctx,
    vm: uuid::Uuid,
    swaps: &[(Volume, Volume)],
    tpm: Option<orbivisor_types::key_provider::VolumeEncryption>,
) -> Result<(), String> {
    loop {
        let current = get_vm(ctx, vm)?;
        if current.spec.power != PowerState::Stopped || !is_down(&current) {
            return Err("VM was started again".into());
        }
        let mut spec: VmSpec = current.spec.clone();
        for disk in &mut spec.disks {
            if let Some((_, new)) = swaps.iter().find(|(old, _)| old.name == disk.volume) {
                disk.volume.clone_from(&new.name);
            }
        }
        spec.encryption = tpm.clone();
        match ctx
            .cluster
            .update_spec(vm, Some(current.revision), current.labels.clone(), &spec)
            .await
        {
            Ok(_) => return Ok(()),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(format!("cannot write the VM spec: {e}")),
        }
    }
}
