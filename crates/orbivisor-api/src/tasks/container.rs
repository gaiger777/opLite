//! 이미지로 컨테이너 만들기(계획 175): 묶음을 받아 확인하고 → 루트 볼륨을 만들어 풀고 → 그 볼륨을 쓰는 컨테이너를 만든다. 컨테이너는 루트가
//! 다 된 뒤에 생기므로 반쯤 푼 루트로 켜지지 않는다. 실패하면 Task 정리가 볼륨과 받은 파일을 지운다. 복제하거나 되살린 루트를 새
//! 컨테이너의 것으로 고치는 일([`adopt`])도 여기서 한다.

use std::path::PathBuf;

use orbivisor_driver::container::RootfsRequest;
use orbivisor_driver::{DiskLocation, MirrorProgress};
use orbivisor_types::cloud_init::{CloudInit, CloudInitNet, networkd};
use orbivisor_types::container::ContainerDraft;
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::{StoragePool, Volume, VolumeContent, VolumeSpec};
use orbivisor_types::task::Task;
use orbivisor_types::vm::{PowerState, Vm};
use uuid::Uuid;

use super::backup::ready_pool;
use super::clone::{StrictIps, create_vm, made};
use super::migrate::write_progress;
use super::snapshot::ready_disks;
use super::{Ctx, download, mark_ready};

const FORMAT: ImageFormat = ImageFormat::Raw;

pub(super) async fn create(
    ctx: &Ctx,
    task: &Task,
    draft: &ContainerDraft,
) -> Result<Option<String>, String> {
    let pool = ready_pool(ctx, &draft.pool)?;
    let expected = download::Expected {
        sha256: draft.sha256.as_deref(),
        sha512: draft.sha512.as_deref(),
        checksum_url: draft.checksum_url.as_deref(),
    };
    let (archive, _) = download::fetch_checked(ctx, task, &draft.url, expected).await?;

    let disk = draft.spec.disks.first().ok_or("the draft has no root")?;
    let mut volume: Volume = Resource::new(
        disk.volume.clone(),
        VolumeSpec {
            shared: false,
            encryption: None,
            pool: pool.name.clone(),
            size_bytes: draft.size_bytes,
            format: FORMAT,
            content: draft.spec.root_content().unwrap_or(VolumeContent::Rootfs),
            base: None,
            replica_of: None,
        },
    );
    volume.status.node = Some(ctx.config.node);
    // 만들기 전에 적는다. 만들기가 끝났는지 모르는 채 끊겨도 정리가 찾는다.
    made(ctx, task.id, |m| m.volumes.push(volume.id));
    ctx.cluster
        .create(&volume)
        .await
        .map_err(|e| format!("cannot create volume {:?}: {e}", volume.name))?;
    let failed = |e: &dyn std::fmt::Display| format!("cannot make volume {:?}: {e}", volume.name);
    ctx.storage
        .create_volume(&pool, volume.id, draft.size_bytes, FORMAT)
        .await
        .map_err(|e| failed(&e))?;

    write_progress(ctx, task.id, "unpacking", MirrorProgress::default()).await;
    let ci = &draft.cloud_init;
    let nics = &draft.spec.nics;
    let managed = orbivisor_reconciler::resolve::managed_subnets(&ctx.cluster, nics)
        .map_err(|e| e.to_string())?;
    let request = RootfsRequest {
        archive: Some(archive.clone()),
        own_kernel: !draft.spec.shares_kernel(),
        volume: PathBuf::new(),
        hostname: ci.hostname.clone().unwrap_or_else(|| draft.name.clone()),
        ssh_keys: ci.ssh_keys.clone(),
        password_hash: ci.password.clone(),
        networks: networkd(ci, nics, &managed).into_iter().map(Some).collect(),
    };
    write_root(ctx, &volume, &pool, request).await?;
    mark_ready(ctx, &volume, &pool).await;

    let mut new: Vm = Resource::new(draft.name.clone(), draft.spec.clone());
    new.id = task.spec.target;
    new.labels = draft.labels.clone();
    let start = draft.spec.power == PowerState::Running;
    // 루트에 이미 적은 주소이므로 그새 남이 가져갔으면 바꾸지 않고 실패한다.
    create_vm(
        ctx,
        task,
        new,
        draft.spec.node,
        start,
        StrictIps::All,
        &mut Vec::new(),
    )
    .await?;
    let _ = tokio::fs::remove_file(&archive).await;
    Ok(None)
}

/// 복제하거나 되살린 컨테이너 `vm`의 루트에 새 이름과 주소를 적고 id와 SSH 호스트 키를 새로 만들게 한다. 비밀번호와 SSH 키는 둔다.
/// 주소를 관리하지 않는 네트워크의 NIC는 `settings`에 설정이 있을 때만 고친다. 그대로 둔 것이 있으면 알릴 말을 돌려준다.
pub(super) async fn adopt(
    ctx: &Ctx,
    task: Uuid,
    vm: &Vm,
    settings: &CloudInit,
) -> Result<Option<String>, String> {
    let disks = ready_disks(ctx, &vm.spec)?;
    let [disk] = &disks[..] else {
        return Err("a container has exactly one root volume".into());
    };
    let nics = &vm.spec.nics;
    let managed = orbivisor_reconciler::resolve::managed_subnets(&ctx.cluster, nics)
        .map_err(|e| e.to_string())?;
    let networks: Vec<Option<String>> = networkd(settings, nics, &managed)
        .into_iter()
        .enumerate()
        .map(|(i, text)| {
            let given = settings.networks.get(i);
            let write = managed.contains_key(&nics[i].network)
                || given.is_some_and(|n| *n != CloudInitNet::default());
            write.then_some(text)
        })
        .collect();
    let kept: Vec<String> = (networks.iter().enumerate())
        .filter(|(_, n)| n.is_none())
        .map(|(i, _)| format!("eth{i}"))
        .collect();
    let request = RootfsRequest {
        archive: None,
        own_kernel: !vm.spec.shares_kernel(),
        volume: PathBuf::new(),
        hostname: vm.name.clone(),
        ssh_keys: Vec::new(),
        password_hash: None,
        networks,
    };
    let (volume, pool) = disk;
    // 손님이 고친 파일 시스템은 노드 커널이 마운트하지 않는다(계획 176).
    if volume.spec.content == VolumeContent::Rootfs {
        write_root(ctx, volume, pool, request).await?;
    } else {
        super::agent_inject::personalise(ctx, task, disk, request.settings()).await?;
    }
    Ok((!kept.is_empty()).then(|| {
        format!(
            "the container keeps the address settings of {} from its root; if they are fixed addresses, change them before starting it",
            kept.join(", ")
        )
    }))
}

/// 볼륨 `volume`을 켜고 도우미가 `request`대로 쓰게 한다.
async fn write_root(
    ctx: &Ctx,
    volume: &Volume,
    pool: &StoragePool,
    mut request: RootfsRequest,
) -> Result<(), String> {
    let failed = |e: &dyn std::fmt::Display| format!("cannot make volume {:?}: {e}", volume.name);
    // 손님이 고친 파일 시스템은 노드 커널이 마운트하지 않는다(계획 176). 새로 포맷하는 것은 우리 것이다.
    if request.archive.is_none() && volume.spec.content != VolumeContent::Rootfs {
        return Err(failed(
            &"nodes do not mount the root of a container with strong isolation",
        ));
    }
    ctx.storage
        .activate_volume(pool, volume.id, FORMAT)
        .await
        .map_err(|e| failed(&e))?;
    let located = ctx
        .storage
        .disk_location(pool, &ctx.config.mount_root, volume.id, FORMAT)
        .map_err(|e| failed(&e))?;
    let DiskLocation::Path(path, _) = located else {
        return Err(failed(&"nodes cannot mount volumes of this pool"));
    };
    request.volume = path;
    ctx.hv
        .build_rootfs(volume.id, &request)
        .await
        .map_err(|e| e.to_string())?;
    if let Err(e) = ctx.storage.deactivate_volume(pool, volume.id, FORMAT).await {
        tracing::warn!(volume = %volume.id, error = %e, "cannot deactivate the new root volume");
    }
    Ok(())
}
