//! 이미지로 컨테이너 만들기(계획 175): 묶음을 받아 확인하고 → 루트 볼륨을 만들어 풀고 → 그 볼륨을 쓰는 컨테이너를 만든다. 컨테이너는 루트가
//! 다 된 뒤에 생기므로 반쯤 푼 루트로 켜지지 않는다. 실패하면 Task 정리가 볼륨과 받은 파일을 지운다.

use orbivisor_driver::container::RootfsRequest;
use orbivisor_driver::{DiskLocation, MirrorProgress};
use orbivisor_types::container::ContainerDraft;
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::{Volume, VolumeContent, VolumeSpec};
use orbivisor_types::task::Task;
use orbivisor_types::vm::{PowerState, Vm};

use super::backup::ready_pool;
use super::clone::{StrictIps, create_vm, made};
use super::migrate::write_progress;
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
            content: VolumeContent::Rootfs,
            base: None,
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
    ctx.storage
        .activate_volume(&pool, volume.id, FORMAT)
        .await
        .map_err(|e| failed(&e))?;
    let located = ctx
        .storage
        .disk_location(&pool, &ctx.config.mount_root, volume.id, FORMAT)
        .map_err(|e| failed(&e))?;
    let DiskLocation::Path(path, _) = located else {
        return Err(failed(&"nodes cannot mount volumes of this pool"));
    };

    write_progress(ctx, task.id, "unpacking", MirrorProgress::default()).await;
    let ci = &draft.cloud_init;
    let nics = &draft.spec.nics;
    let managed = orbivisor_reconciler::resolve::managed_subnets(&ctx.cluster, nics)
        .map_err(|e| e.to_string())?;
    let request = RootfsRequest {
        archive: archive.clone(),
        volume: path,
        hostname: ci.hostname.clone().unwrap_or_else(|| draft.name.clone()),
        ssh_keys: ci.ssh_keys.clone(),
        password_hash: ci.password.clone(),
        networks: orbivisor_types::cloud_init::networkd(ci, nics, &managed),
    };
    ctx.hv
        .build_rootfs(volume.id, &request)
        .await
        .map_err(|e| e.to_string())?;
    if let Err(e) = ctx
        .storage
        .deactivate_volume(&pool, volume.id, FORMAT)
        .await
    {
        tracing::warn!(volume = %volume.id, error = %e, "cannot deactivate the new root volume");
    }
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
