//! Task `vm-os-patch`(계획 199): 스냅샷 → 게스트에 패치 설치 → 다시 확인 → 재부팅(고르고 필요할 때) → 새 커널로 켜졌는지 확인.
//!
//! 실패하면 스냅샷을 남긴다. 저절로 되돌리지 않는다: 그 사이에 쓴 자료를 잃는다. 성공하면 스냅샷에 지울 때를 적고, 예약 작업이 그때 지운다.

use std::sync::Arc;

use orbivisor_types::guest_patch::GuestPatchInstall;
use orbivisor_types::resource::Resource;
use orbivisor_types::snapshot::{Snapshot, SnapshotSpec};
use orbivisor_types::task::Task;
use orbivisor_types::vm::Vm;
use uuid::Uuid;

use super::snapshot::{self, get_snapshot, get_vm};
use super::{Ctx, reboot};
use crate::guest_patches::GuestPatches;

const STAGES: u64 = 4;
/// VM을 끄고 켜는 한도. 게스트가 끄라는 말을 듣지 않으면 드라이버가 먼저 끊으므로 이보다 오래 걸리지 않는다.
const RESTART: std::time::Duration = std::time::Duration::from_secs(1800);

fn patches(ctx: &Ctx) -> Result<Arc<GuestPatches>, String> {
    let patches = ctx.config.guest_patches.clone();
    patches.ok_or_else(|| "this node cannot patch guests".into())
}

/// Task `vm-os-patch-check`
pub(super) async fn check(ctx: &Ctx, id: Uuid, source: Option<Uuid>) -> Result<(), String> {
    let vm = get_vm(ctx, id)?;
    let checked = patches(ctx)?.check(&vm, source).await;
    checked.map(drop).map_err(|f| f.message)
}

pub(super) async fn install(
    ctx: &Ctx,
    task: &Task,
    install: &GuestPatchInstall,
) -> Result<Option<String>, String> {
    let patches = patches(ctx)?;
    let vm = get_vm(ctx, task.spec.target)?;
    let stage = async |name: &str, done: u64| {
        crate::declarative::task_progress(&ctx.cluster, task.id, name, done, STAGES).await;
    };
    let before = patches.ready(vm.id).await.map_err(|f| f.message)?;
    let mut notes = Vec::new();
    let mut taken = None;
    if install.snapshot_days.is_some() {
        stage("snapshot", 0).await;
        let (id, name, note) = snapshot(ctx, &vm).await?;
        notes.extend(note);
        taken = Some((id, name));
    }
    let done = async {
        stage("installing patches", 1).await;
        let installed = patches.install(&vm, install).await;
        let installed = installed.map_err(|f| f.message)?;
        notes.extend(installed.notes);
        if installed.reboot_required && install.reboot {
            stage("restarting the VM", 2).await;
            tokio::time::timeout(RESTART, reboot(ctx, task))
                .await
                .map_err(|_| "the patches were installed, but the VM did not restart in time")??;
            stage("waiting for the guest", 3).await;
            let booted = patches.booted(vm.id, &before.boot_id).await;
            if !booted.map_err(|f| f.message)? {
                notes.push(
                    "the VM did not start with the new kernel; check its boot settings".into(),
                );
            }
        } else if installed.reboot_required {
            notes.push("restart the VM to finish applying the patches".into());
        }
        Ok::<_, String>(())
    }
    .await;
    match (done, taken) {
        (Ok(()), Some((id, _))) => {
            let days = u64::from(install.snapshot_days.unwrap_or(1));
            if let Err(e) = crate::schedule::delete_later(&ctx.cluster, id, days * 86_400).await {
                notes.push(format!("cannot schedule the deletion of the snapshot: {e}"));
            }
        }
        (Ok(()), None) => {}
        (Err(e), Some((_, name))) => {
            return Err(format!(
                "{e}\nsnapshot {name:?} was kept: revert to it to undo"
            ));
        }
        (Err(e), None) => return Err(e),
    }
    Ok((!notes.is_empty()).then(|| notes.join("; ")))
}

/// 패치하기 전의 스냅샷(메모리 없음). (id, 이름, 경고)
async fn snapshot(ctx: &Ctx, vm: &Vm) -> Result<(Uuid, String, Option<String>), String> {
    let id = Uuid::now_v7();
    let name = format!("before-patch-{}", &id.simple().to_string()[20..]);
    let mut new: Snapshot = Resource::new(
        id.to_string(),
        SnapshotSpec {
            vm: vm.id,
            name: name.clone(),
            parent: vm.status.snapshot,
            memory: false,
            description: "taken before installing OS patches".into(),
            scheduled: false,
            vm_spec: vm.spec.clone(),
            hardware: None,
        },
    );
    new.id = id;
    (ctx.cluster.create(&new).await).map_err(|e| format!("cannot create the snapshot: {e}"))?;
    match snapshot::create(ctx, vm.id, id, true).await {
        Ok(note) => Ok((id, name, note)),
        Err(e) => {
            if let Ok(Some(s)) = get_snapshot(ctx, id)
                && let Err(e) = snapshot::discard(ctx, &s).await
            {
                tracing::warn!(snapshot = %id, error = %e, "cannot clean up failed snapshot");
            }
            Err(format!(
                "cannot take the snapshot, so nothing was patched: {e}"
            ))
        }
    }
}

/// 끊긴 Task가 시킨 일이 게스트에서 끝나기를 기다리고 패치 디스크를 뗀다.
pub(super) async fn settle(ctx: &Ctx, vm: Uuid) {
    if let Ok(p) = patches(ctx)
        && let Err(e) = p.settle(vm).await
    {
        tracing::warn!(%vm, error = %e, "a patch disk stays attached");
    }
}
