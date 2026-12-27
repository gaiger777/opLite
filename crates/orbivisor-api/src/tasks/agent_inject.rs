//! 꺼진 디스크를 쓰기 도우미 VM으로 고치기: 강한 격리 컨테이너의 루트([`personalise`], 계획 176)와 게스트 에이전트 넣기(계획 96-8 — cloud-init 없는 Linux 템플릿). 디스크마다 쓰기 `qemu-nbd`로 내보내고
//! ([`Storage::open_target`](orbivisor_driver::Storage::open_target) — 모든 풀·암호화 볼륨에 같은 길) 일회용 도우미 VM에 붙인다. 게스트
//! 파일시스템은 도우미만 읽고 쓴다. 중간에 끊겨도 디스크는 저널로 온전하고, 다시 하면 된다(에이전트는 켜는 링크를 맨 나중에 놓는다).

use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_driver::file_restore::{
    CheckedImage, FileRestoreState, HelperClient, HelperConfig, HelperError, HelperLaunch,
    HelperPaths, HelperSource, InjectedAgent, Settings, stop_helper,
};
use orbivisor_driver::{LiveRestoreSource, MirrorProgress, NbdTarget};
use orbivisor_types::snapshot::SnapshotSpec;
use orbivisor_types::storage::{StoragePool, Volume, VolumeContent, VolumeSpec};
use orbivisor_types::task::Task;
use orbivisor_types::vm::{GuestAgentSpec, PowerState, Vm, VmSpec};
use uuid::Uuid;

use super::migrate::write_progress;
use super::snapshot::{get_vm, is_down, ready_disks};
use super::{Ctx, volume_secret};

/// 도우미의 답 하나를 기다리는 한도(루트 찾기·쓰기·`sync`가 한 답이다 — 느린 저장소·TCG)
const REPLY_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// 루트를 고칠 도우미의 자리가 나기를 기다리는 한도(한꺼번에 여럿을 복제할 때)
const SLOT_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// 세션 디렉터리를 지운다(어디서 끝나든)
struct Dirs(HelperPaths);

impl Drop for Dirs {
    fn drop(&mut self) {
        self.0.remove();
    }
}

/// 대상 VM의 디스크에 에이전트를 넣고 템플릿으로 바꾼다(`vm-template-tools`).
pub(super) async fn template(ctx: &Ctx, task: &Task) -> Result<(), String> {
    let vm = get_vm(ctx, task.spec.target)?;
    if vm.spec.template {
        return Err("the VM is already a template".into());
    }
    check_stopped(&vm)?;
    let (_, snapshots) = ctx
        .cluster
        .list::<SnapshotSpec>()
        .map_err(|e| e.to_string())?;
    if snapshots.iter().any(|s| s.spec.vm == vm.id) {
        return Err("VM has snapshots; delete them first".into());
    }
    let disks = ready_disks(ctx, &vm.spec)?;
    // 공유 디스크(다른 켜진 VM이 쓸 수 있다)·연결 복제·연결 복제의 기반에는 쓰지 않는다. API가 막지만 줄에서 기다리는 사이
    // 바뀌었을 수 있다.
    let (_, volumes) = ctx
        .cluster
        .list::<VolumeSpec>()
        .map_err(|e| e.to_string())?;
    for (v, _) in &disks {
        if v.spec.shared
            || v.spec.base.is_some()
            || volumes.iter().any(|c| c.spec.base == Some(v.id))
        {
            return Err(format!(
                "volume {:?} is shared, a linked clone or the base of one",
                v.name
            ));
        }
    }
    // 디스크를 연 뒤 다시 본다: 다른 노드의 API가 Task를 보기 전에 켰을 수 있다(그 뒤의 켜기는 Task를 보고 막힌다).
    let id = vm.id;
    inject(ctx, task.id, &disks, || check_stopped(&get_vm(ctx, id)?)).await?;
    let injected = vm.spec.disks;
    loop {
        let vm = get_vm(ctx, id)?;
        check_stopped(&vm)?;
        if vm.spec.disks != injected {
            return Err("the disks of the VM changed while the guest tools were added".into());
        }
        let spec = VmSpec {
            template: true,
            guest_agent: Some(GuestAgentSpec::with_injected(vm.spec.guest_agent)),
            ..vm.spec.clone()
        };
        spec.validate().map_err(|e| e.to_string())?;
        match ctx
            .cluster
            .update_spec(vm.id, Some(vm.revision), vm.labels.clone(), &spec)
            .await
        {
            Ok(_) => return Ok(()),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {}
            Err(e) => return Err(format!("cannot record the template: {e}")),
        }
    }
}

fn check_stopped(vm: &Vm) -> Result<(), String> {
    if vm.spec.power != PowerState::Stopped || !is_down(vm) {
        return Err("VM is running; stop it first".into());
    }
    Ok(())
}

/// 디스크들의 하나뿐인 Linux에 이 노드의 도구 ISO에 든 에이전트를 넣는다. `id`는 도우미 세션 id(Task id)다. `check`는 디스크를 다 연
/// 뒤, 쓰기 전에 부른다.
pub(super) async fn inject(
    ctx: &Ctx,
    id: Uuid,
    disks: &[(Volume, StoragePool)],
    check: impl Fn() -> Result<(), String>,
) -> Result<InjectedAgent, String> {
    let none = MirrorProgress {
        done_bytes: 0,
        total_bytes: 0,
    };
    write_progress(ctx, id, "guest_tools", none).await;
    let node = helper_node(ctx)?;
    let iso = ctx
        .config
        .guest_tools
        .clone()
        .ok_or("this node has no guest tools ISO")?;
    let arch = node.arch;
    let files = tokio::task::spawn_blocking(move || {
        let mut f = std::fs::File::open(&iso).map_err(|e| e.to_string())?;
        orbivisor_driver::guest_tools::inject_files(&mut f, arch)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("cannot read the guest tools ISO: {e}"))?;
    // 파일 복원 세션과 같은 상한을 나눠 쓴다(도우미 VM의 메모리).
    let _slot = node
        .try_open()
        .ok_or("this node already runs its maximum number of file restore helpers")?;
    let done = with_writable_helper(ctx, id, &node, disks, check, async |client| {
        client.probe().await?;
        client.inject(&files).await
    });
    let done = done
        .await?
        .map_err(|e| untrusted("cannot add the guest tools", &e))?;
    tracing::info!(task = %id, volume = ?done.volume, os = ?done.os, init = ?done.init, "added the guest agent to the disk");
    Ok(done)
}

/// 종류가 `content`인 디스크를 이 노드에서 복제하거나 되살린 뒤 고칠 수 있는지. 디스크를 복사하기 전에 본다.
pub(super) fn check_personalise(ctx: &Ctx, content: VolumeContent) -> Result<(), String> {
    if content != VolumeContent::GuestRootfs {
        return Ok(());
    }
    let node = helper_node(ctx)?;
    if node.limits.max_sessions == 0 {
        return Err(
            "this node runs no file restore helpers ([file_restore] max_sessions is 0)".into(),
        );
    }
    helper_image(&node).map(|_| ())
}

/// 손님이 켠 적 있는 컨테이너의 루트를 `settings`대로 고친다. 그 파일 시스템은 도우미의 커널만 마운트한다.
pub(super) async fn personalise(
    ctx: &Ctx,
    id: Uuid,
    disk: &(Volume, StoragePool),
    settings: Settings,
) -> Result<(), String> {
    let node = helper_node(ctx)?;
    let slot = async {
        loop {
            match node.try_open() {
                Some(slot) => return slot,
                None => tokio::time::sleep(Duration::from_secs(1)).await,
            }
        }
    };
    let _slot = tokio::time::timeout(SLOT_TIMEOUT, slot)
        .await
        .map_err(|_| "this node already runs its maximum number of file restore helpers")?;
    let done = with_writable_helper(
        ctx,
        id,
        &node,
        std::slice::from_ref(disk),
        || Ok(()),
        async |client| client.personalise(settings).await,
    );
    done.await?
        .map_err(|e| untrusted("cannot set up the container root", &e))
}

/// 도우미가 보낸 글은 게스트 디스크를 읽은 뒤라 믿지 않는다: 로그 줄을 지어내지 못하게 제어 문자를 바꾼다.
fn untrusted(what: &str, e: &HelperError) -> String {
    format!("{what}: {e}").replace(char::is_control, " ")
}

fn helper_node(ctx: &Ctx) -> Result<Arc<FileRestoreState>, String> {
    let api = ctx.config.api.as_ref().ok_or("this node runs no API")?;
    let node = api.file_restore.node.clone();
    Ok(node.ok_or("file restore is not set up on this node")?)
}

fn helper_image(node: &FileRestoreState) -> Result<CheckedImage, String> {
    node.image().ok_or_else(|| {
        node.image_error()
            .unwrap_or_else(|| "no file restore helper image on this node".into())
    })
}

/// 디스크들을 쓰기로 붙인 도우미 VM을 띄워 `work`를 하고 치운다. 바깥 오류는 띄우기까지, 안쪽은 `work`의 것이다.
async fn with_writable_helper<T>(
    ctx: &Ctx,
    id: Uuid,
    node: &FileRestoreState,
    disks: &[(Volume, StoragePool)],
    check: impl Fn() -> Result<(), String>,
    work: impl AsyncFnOnce(&HelperClient) -> Result<T, HelperError>,
) -> Result<Result<T, HelperError>, String> {
    let api = ctx.config.api.as_ref().ok_or("this node runs no API")?;
    let sessions = &api.file_restore;
    let image = helper_image(node)?;
    let paths = HelperPaths::new(&sessions.run_dir, &sessions.state_dir, id);
    let _dirs = Dirs(paths.clone());
    paths
        .prepare()
        .map_err(|e| format!("cannot create the helper directories: {e}"))?;

    let mut targets = Vec::new();
    let mut opened = Vec::new();
    let result = async {
        let mut sources = Vec::new();
        for (i, (volume, pool)) in disks.iter().enumerate() {
            opened.push((volume, pool));
            let (target, size) = open(ctx, volume, pool, &paths, i)
                .await
                .map_err(|e| format!("cannot open volume {:?}: {e}", volume.name))?;
            sources.push(HelperSource {
                source: LiveRestoreSource::Nbd {
                    socket: target.socket.clone(),
                    export: target.export.clone(),
                },
                size,
                key: None,
            });
            targets.push(target);
        }
        check()?;
        let mut cfg: HelperConfig = node.helper.clone();
        cfg.client.reply_timeout = REPLY_TIMEOUT;
        let launch = HelperLaunch {
            id,
            image,
            disks: sources,
            writable: true,
        };
        let helper = ctx
            .hv
            .start_restore_helper(&cfg, &launch)
            .await
            .map_err(|e| format!("cannot start the helper VM: {e}"))?;
        let done = work(&helper.client).await;
        stop_helper(helper).await;
        Ok(done)
    }
    .await;
    for t in targets {
        t.close().await;
    }
    for (volume, pool) in opened {
        if let Err(e) = ctx
            .storage
            .release_source(pool, volume.id, volume.spec.format, None)
            .await
        {
            tracing::warn!(volume = %volume.name, error = %e, "cannot release the volume after the helper VM");
        }
    }
    result
}

/// 볼륨을 쓰기 NBD로 연다(암호화 볼륨은 이 노드의 KEK로 푼 문구로). 크기는 볼륨의 가상 크기다.
async fn open(
    ctx: &Ctx,
    volume: &Volume,
    pool: &StoragePool,
    paths: &HelperPaths,
    i: usize,
) -> Result<(NbdTarget, u64), String> {
    let mut src = ctx
        .storage
        .volume_source(pool, volume.id, volume.spec.format, None)
        .await
        .map_err(|e| e.to_string())?;
    src.key = volume_secret(ctx, volume)?;
    let size = src.size_bytes;
    let target = ctx
        .storage
        .open_target(&ctx.config.qemu_nbd, &src, &paths.disk_socket(i))
        .await
        .map_err(|e| e.to_string())?;
    Ok((target, size))
}
