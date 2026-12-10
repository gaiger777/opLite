//! 풀 가져오기 폴더의 파일로 볼륨을 채우는 Task(계획 97 설계 §2.2). 원본 경로는 이 노드가 원본 풀의 루트로 푼다
//! (`<루트>/import/<파일>` — NFS 풀의 마운트 지점은 노드마다 다를 수 있다). 대상이 같은 파일 풀이고 형식을 바꾸지 않으면
//! 파일을 볼륨 자리(`<루트>/<id>.<형식>`)로 옮겨(같은 파일 시스템 — 복사 없음) 가져오기의 제자리 확인만 하고, 아니면
//! 가져오기처럼 변환한 뒤 원본을 지운다([`super::import_volume`]). 실패하면 [`give_back`]이 옮긴 파일을 폴더로 돌려놓는다.

use std::path::{Path, PathBuf};

use orbivisor_driver::{DirStorage, check_pool_root, import_dir};
use orbivisor_types::storage::{SourceFormat, StoragePool, StoragePoolSpec, VolumeSpec};
use orbivisor_types::task_failure::{TaskFailure, code};
use uuid::Uuid;

use super::failure::coded;
use super::{Ctx, import_volume, volume_and_pool};

/// 원본 풀과 그 폴더 안 파일 경로(이 노드의 마운트로)
fn source_path(ctx: &Ctx, source_pool: Uuid, file: &str) -> Result<(StoragePool, PathBuf), String> {
    let pool = ctx
        .cluster
        .get::<StoragePoolSpec>(source_pool)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| {
            coded(
                TaskFailure::new(code::POOL_NOT_FOUND).param("pool", source_pool.to_string()),
                "the source storage pool was deleted",
            )
        })?;
    let root = check_pool_root(&pool, &ctx.config.mount_root).map_err(|e| e.to_string())?;
    let path = import_dir::file_path(&root, file)
        .ok_or_else(|| format!("{file:?} is not a file name in the import folder"))?;
    Ok((pool, path))
}

/// 일반 파일인지(링크를 따라가지 않고) 본다. 없으면 그 까닭으로 실패한다.
async fn check_regular(path: &Path) -> Result<(), String> {
    let checked = path.to_path_buf();
    crate::uploads::on_fs(move || import_dir::open_regular(&checked).map(drop))
        .await
        .map_err(|e| format!("{}: {e}", path.display()))
}

pub(super) async fn import(
    ctx: &Ctx,
    task: Uuid,
    id: Uuid,
    source_pool: Uuid,
    file: &str,
    source_format: SourceFormat,
) -> Result<(), String> {
    let (volume, pool) = volume_and_pool(ctx, id)?;
    let (source, path) = source_path(ctx, source_pool, file)?;
    if source.id == pool.id && crate::uploads::as_is(source_format, volume.spec.format) {
        let dest = DirStorage::volume_path(&pool, &ctx.config.mount_root, id, volume.spec.format);
        // 다시 시작한 Task는 이미 옮겼을 수 있다.
        if tokio::fs::symlink_metadata(&dest).await.is_err() {
            check_regular(&path).await?;
            let (from, to) = (path.clone(), dest.clone());
            crate::uploads::on_fs(move || std::fs::rename(&from, &to))
                .await
                .map_err(|e| format!("cannot move {} into the pool: {e}", path.display()))?;
        }
        return import_volume(ctx, task, id, &dest, source_format).await;
    }
    check_regular(&path).await?;
    import_volume(ctx, task, id, &path, source_format).await
}

/// 실패한 Task의 정리(볼륨을 지우기 전): 볼륨 자리로 옮긴 파일을 가져오기 폴더의 원래 이름으로 돌려놓는다. 변환했으면 원본은
/// 그대로 있다(할 일 없음).
pub(super) async fn give_back(ctx: &Ctx, id: Uuid, source_pool: Uuid, file: &str) {
    let Ok((source, path)) = source_path(ctx, source_pool, file) else {
        return;
    };
    let Ok(Some(volume)) = ctx.cluster.get::<VolumeSpec>(id) else {
        return;
    };
    if volume.spec.pool != source.name {
        return;
    }
    let dest = DirStorage::volume_path(&source, &ctx.config.mount_root, id, volume.spec.format);
    let (from, to) = (dest, path);
    let moved = crate::uploads::on_fs(move || {
        if std::fs::symlink_metadata(&to).is_ok() || std::fs::symlink_metadata(&from).is_err() {
            return Ok(false);
        }
        std::fs::rename(&from, &to).map(|()| true)
    })
    .await;
    match moved {
        Ok(true) => tracing::info!(volume = %id, file, "returned the file to the import folder"),
        Ok(false) => {}
        Err(e) => {
            tracing::warn!(volume = %id, file, error = %e, "cannot return the file to the import folder")
        }
    }
}
