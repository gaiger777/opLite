use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use orbivisor_types::disk_key::DiskSecret;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::{PoolBackend, SourceFormat, StoragePool, is_shared};
use uuid::Uuid;

use super::{
    Capacity, Reclaimed, Room, Storage, VolumeInfo, VolumeSource, Wipe, convert_from,
    create_target, export_to, export_vmdk_to, fmt_name, path_str, rbd, require_absolute,
    run_qemu_img,
};
use crate::error::DriverError;

/// 볼륨을 다루는 방식이 같은 풀 백엔드의 묶음.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// 볼륨 파일(`dir`, `nfs`, `cephfs`)
    File,
    LvmThin,
    Zfs,
    Rbd,
    LvmShared,
}

impl Kind {
    fn of(pool: &StoragePool) -> Self {
        match &pool.spec.backend {
            PoolBackend::Dir { .. } | PoolBackend::Nfs { .. } | PoolBackend::Cephfs { .. } => {
                Kind::File
            }
            PoolBackend::LvmThin { .. } => Kind::LvmThin,
            PoolBackend::Zfs { .. } => Kind::Zfs,
            PoolBackend::Rbd { .. } => Kind::Rbd,
            PoolBackend::LvmShared { .. } => Kind::LvmShared,
        }
    }
}

/// 저장소 호출을 풀 백엔드 종류에 맞는 저장소로 보낸다. 백엔드가 다른 풀 사이의 복사는 여기서
/// 한다(대상 백엔드에 빈 볼륨을 만들고 `qemu-img convert -n`으로 원본을 쓴다).
pub struct Storages {
    qemu_img: PathBuf,
    /// 파일 풀(`dir`, `nfs`, `cephfs`)
    file: Arc<dyn Storage>,
    /// `lvm-thin` 풀. 없으면 그 풀은 쓸 수 없다.
    lvm_thin: Option<Arc<dyn Storage>>,
    /// `zfs` 풀. 없으면 그 풀은 쓸 수 없다.
    zfs: Option<Arc<dyn Storage>>,
    /// `rbd` 풀. 없으면 그 풀은 쓸 수 없다.
    rbd: Option<Arc<dyn Storage>>,
    /// `lvm-shared` 풀. 없으면 그 풀은 쓸 수 없다.
    lvm_shared: Option<Arc<dyn Storage>>,
}

impl Storages {
    pub fn new(qemu_img: impl Into<PathBuf>, file: Arc<dyn Storage>) -> Self {
        Self {
            qemu_img: qemu_img.into(),
            file,
            lvm_thin: None,
            zfs: None,
            rbd: None,
            lvm_shared: None,
        }
    }

    /// `lvm-thin` 풀을 다룰 저장소를 정한다.
    pub fn with_lvm_thin(mut self, storage: Arc<dyn Storage>) -> Self {
        self.lvm_thin = Some(storage);
        self
    }

    /// `zfs` 풀을 다룰 저장소를 정한다.
    pub fn with_zfs(mut self, storage: Arc<dyn Storage>) -> Self {
        self.zfs = Some(storage);
        self
    }

    /// `rbd` 풀을 다룰 저장소를 정한다.
    pub fn with_rbd(mut self, storage: Arc<dyn Storage>) -> Self {
        self.rbd = Some(storage);
        self
    }

    /// `lvm-shared` 풀을 다룰 저장소를 정한다.
    pub fn with_lvm_shared(mut self, storage: Arc<dyn Storage>) -> Self {
        self.lvm_shared = Some(storage);
        self
    }

    fn backend(&self, pool: &StoragePool) -> Result<&dyn Storage, DriverError> {
        self.shared(pool).map(|b| &**b)
    }

    /// [`Self::backend`]의 저장소. 뒤에서 쓰도록 복제할 수 있다.
    fn shared(&self, pool: &StoragePool) -> Result<&Arc<dyn Storage>, DriverError> {
        match Kind::of(pool) {
            Kind::File => Ok(&self.file),
            Kind::LvmThin => self.lvm_thin.as_ref().ok_or_else(|| {
                DriverError::InvalidSpec("lvm-thin pools are not supported yet".into())
            }),
            Kind::Zfs => self
                .zfs
                .as_ref()
                .ok_or_else(|| DriverError::InvalidSpec("zfs pools are not supported yet".into())),
            Kind::Rbd => self
                .rbd
                .as_ref()
                .ok_or_else(|| DriverError::InvalidSpec("rbd pools are not supported yet".into())),
            Kind::LvmShared => self.lvm_shared.as_ref().ok_or_else(|| {
                DriverError::InvalidSpec("lvm-shared pools are not supported yet".into())
            }),
        }
    }

    /// 대상 백엔드에 형식 `format`의 빈 볼륨을 만들고 `src`를 써 넣는다. 쓰다 실패하면 만든
    /// 볼륨을 지운다. 그사이 취소되면 볼륨이 남는다(호출자가 만든 볼륨으로 적어 두고 정리한다).
    /// 공유 LVM 볼륨은 만든 뒤 꺼져 있으므로 쓰는 동안만 켠다.
    #[allow(clippy::too_many_arguments)]
    async fn write_into(
        &self,
        src: &VolumeSource,
        force_share: bool,
        size_bytes: u64,
        dst: &dyn Storage,
        dst_pool: &StoragePool,
        dst_id: Uuid,
        format: ImageFormat,
    ) -> Result<(), DriverError> {
        // 암호화 대상(계획 144)은 LUKS 머리를 쓴 볼륨을 만들고 LUKS를 거쳐 쓴다 — 장치·파일에 평문이 닿지 않는다.
        let key = super::luks::volume_key(dst_id)?;
        let target = super::luks::Target::for_key(key.as_ref())?;
        let zero = dst.target_reads_zero(dst_pool).await?;
        let path = match &key {
            Some(key) => {
                dst.create_encrypted_volume(dst_pool, dst_id, size_bytes, format, key)
                    .await?
            }
            None => {
                dst.create_volume(dst_pool, dst_id, size_bytes, format)
                    .await?
            }
        };
        let activate = Kind::of(dst_pool) == Kind::LvmShared;
        let written = async {
            if activate {
                dst.activate_volume(dst_pool, dst_id, format).await?;
            }
            // RBD 이미지는 경로가 없으므로 옵션 문자열로 준다(형식도 그 안에 있다).
            let image = rbd::pool_target(dst_pool, dst_id);
            let key = super::luks::SecretFile::for_key(src.key.as_ref())?;
            let mut from = convert_from(
                src,
                force_share,
                if image.is_none() {
                    target.out_format(format)
                } else {
                    None
                },
                key.as_ref(),
            )?;
            // 암호화 연결 복제면 기반 층 문구도(계획 145 낮음)
            let backing = super::BackingKey::of(&self.qemu_img, src).await?;
            if let Some(b) = &backing {
                b.apply(&mut from, src)?;
            }
            // -n: 만들어 둔 볼륨(파일, 장치 또는 RBD 이미지)에 쓴다. 새 볼륨이 0으로 읽히면 0인
            // 부분은 쓰지 않는다(--target-is-zero — 암호화 대상은 빼고).
            let mut args: Vec<String> = vec!["convert".into(), "-q".into(), "-n".into()];
            args.extend(target.flags(zero)?);
            if image.is_some() && !target.encrypted() {
                args.push("--target-image-opts".into());
            }
            args.extend(from.iter().cloned());
            // 막 만든 zvol의 udev 링크는 잠시 사라질 수 있어 커널 장치에 쓴다.
            let path = if Kind::of(dst_pool) == Kind::Zfs {
                super::zfs::kernel_node(&path, super::zfs::NODE_WAIT).await?
            } else {
                path.clone()
            };
            let (plain, file) = match &image {
                Some(image) => {
                    let opts = rbd::image_opts(image, None);
                    let file = opts
                        .strip_prefix("driver=raw,")
                        .unwrap_or(&opts)
                        .to_string();
                    (opts, file)
                }
                None => (
                    path_str(&path)?.to_string(),
                    super::luks::device_file_opts(&path)?,
                ),
            };
            args.push(target.arg(format, plain, file));
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            run_qemu_img(&self.qemu_img, &args).await
        };
        if let Err(e) = written.await {
            if let Err(del) = dst.delete_volume(dst_pool, dst_id, format).await {
                tracing::warn!(volume = %dst_id, error = %del, "cannot remove partial copy");
            }
            return Err(e);
        }
        // 복사는 끝났다. 끄지 못하면 켜진 채 남을 뿐이다(opld가 뒤에 정리한다).
        if activate && let Err(e) = dst.deactivate_volume(dst_pool, dst_id, format).await {
            tracing::warn!(volume = %dst_id, error = %e, "cannot deactivate copied volume");
        }
        Ok(())
    }
}

#[async_trait]
impl Storage for Storages {
    async fn create_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        size_bytes: u64,
        format: ImageFormat,
    ) -> Result<PathBuf, DriverError> {
        self.backend(pool)?
            .create_volume(pool, id, size_bytes, format)
            .await
    }

    async fn create_encrypted_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        size_bytes: u64,
        format: ImageFormat,
        key: &DiskSecret,
    ) -> Result<PathBuf, DriverError> {
        self.backend(pool)?
            .create_encrypted_volume(pool, id, size_bytes, format, key)
            .await
    }

    async fn import_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        src: &Path,
        src_format: SourceFormat,
        format: ImageFormat,
    ) -> Result<PathBuf, DriverError> {
        self.backend(pool)?
            .import_volume(pool, id, src, src_format, format)
            .await
    }

    async fn import_chain(
        &self,
        pool: &StoragePool,
        id: Uuid,
        chain: &[PathBuf],
        format: ImageFormat,
    ) -> Result<PathBuf, DriverError> {
        self.backend(pool)?
            .import_chain(pool, id, chain, format)
            .await
    }

    async fn import_nbd(
        &self,
        pool: &StoragePool,
        id: Uuid,
        socket: &Path,
        export: &str,
        format: ImageFormat,
    ) -> Result<PathBuf, DriverError> {
        self.backend(pool)?
            .import_nbd(pool, id, socket, export, format)
            .await
    }

    /// 올린 파일만 본다(풀과 상관없다).
    async fn check_import_source(
        &self,
        src: &Path,
        src_format: SourceFormat,
    ) -> Result<(), DriverError> {
        self.file.check_import_source(src, src_format).await
    }

    /// 파일 풀에 바로 받은 것만 부른다.
    async fn check_in_place(&self, src: &Path, format: ImageFormat) -> Result<(), DriverError> {
        self.file.check_in_place(src, format).await
    }

    async fn delete_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<(), DriverError> {
        self.backend(pool)?.delete_volume(pool, id, format).await
    }

    async fn create_share(&self, pool: &StoragePool, id: Uuid) -> Result<(), DriverError> {
        self.backend(pool)?.create_share(pool, id).await
    }

    async fn share_used(
        &self,
        pool: &StoragePool,
        place: &std::path::Path,
    ) -> Result<Option<u64>, DriverError> {
        self.backend(pool)?.share_used(pool, place).await
    }

    async fn delete_share(&self, pool: &StoragePool, id: Uuid) -> Result<(), DriverError> {
        self.backend(pool)?.delete_share(pool, id).await
    }

    async fn wipe_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        wipe: &Wipe,
    ) -> Result<u64, DriverError> {
        self.backend(pool)?
            .wipe_volume(pool, id, format, wipe)
            .await
    }

    async fn activate_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<(), DriverError> {
        self.backend(pool)?.activate_volume(pool, id, format).await
    }

    async fn deactivate_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<(), DriverError> {
        self.backend(pool)?
            .deactivate_volume(pool, id, format)
            .await
    }

    async fn share_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<(), DriverError> {
        self.backend(pool)?.share_volume(pool, id, format).await
    }

    async fn exclusive_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<(), DriverError> {
        self.backend(pool)?.exclusive_volume(pool, id, format).await
    }

    async fn active_volumes(&self, pool: &StoragePool) -> Result<Vec<Uuid>, DriverError> {
        self.backend(pool)?.active_volumes(pool).await
    }

    async fn sync_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<(), DriverError> {
        self.backend(pool)?.sync_volume(pool, id, format).await
    }

    async fn volume_info(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<VolumeInfo, DriverError> {
        self.backend(pool)?.volume_info(pool, id, format).await
    }

    async fn capacity(&self, pool: &StoragePool) -> Result<Capacity, DriverError> {
        self.backend(pool)?.capacity(pool).await
    }

    async fn target_reads_zero(&self, pool: &StoragePool) -> Result<bool, DriverError> {
        self.backend(pool)?.target_reads_zero(pool).await
    }

    /// 다룰 저장소가 없는 풀은 지원하지 않는다.
    fn supports_snapshots(&self, pool: &StoragePool, format: ImageFormat) -> bool {
        self.backend(pool)
            .is_ok_and(|b| b.supports_snapshots(pool, format))
    }

    async fn snapshot_create(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        tag: &str,
    ) -> Result<(), DriverError> {
        self.backend(pool)?
            .snapshot_create(pool, id, format, tag)
            .await
    }

    async fn snapshot_many(
        &self,
        pool: &StoragePool,
        ids: &[Uuid],
        format: ImageFormat,
        tag: &str,
    ) -> Result<(), DriverError> {
        self.backend(pool)?
            .snapshot_many(pool, ids, format, tag)
            .await
    }

    async fn snapshot_revert(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        tag: &str,
    ) -> Result<(), DriverError> {
        self.backend(pool)?
            .snapshot_revert(pool, id, format, tag)
            .await
    }

    async fn snapshot_delete(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        tag: &str,
    ) -> Result<(), DriverError> {
        self.backend(pool)?
            .snapshot_delete(pool, id, format, tag)
            .await
    }

    async fn snapshot_tags(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<Vec<String>, DriverError> {
        self.backend(pool)?.snapshot_tags(pool, id, format).await
    }

    async fn snapshot_tags_older_than(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        age: Duration,
    ) -> Result<Vec<String>, DriverError> {
        self.backend(pool)?
            .snapshot_tags_older_than(pool, id, format, age)
            .await
    }

    async fn snapshot_diff(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        from: &str,
        to: &str,
    ) -> Result<Vec<(u64, u64)>, DriverError> {
        self.backend(pool)?
            .snapshot_diff(pool, id, format, from, to)
            .await
    }

    async fn reserve_snapshot(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        bytes: u64,
    ) -> Result<bool, DriverError> {
        self.backend(pool)?
            .reserve_snapshot(pool, id, format, bytes)
            .await
    }

    async fn make_room(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<Room, DriverError> {
        self.backend(pool)?.make_room(pool, id, format).await
    }

    async fn reclaim_snapshot(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        bytes: u64,
        wipe: &Wipe,
    ) -> Result<Option<Reclaimed>, DriverError> {
        self.backend(pool)?
            .reclaim_snapshot(pool, id, format, bytes, wipe)
            .await
    }

    async fn resize_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        size_bytes: u64,
    ) -> Result<(), DriverError> {
        self.backend(pool)?
            .resize_volume(pool, id, format, size_bytes)
            .await
    }

    async fn volume_source(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        tag: Option<&str>,
    ) -> Result<VolumeSource, DriverError> {
        self.backend(pool)?
            .volume_source(pool, id, format, tag)
            .await
    }

    async fn release_source(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        tag: Option<&str>,
    ) -> Result<(), DriverError> {
        self.backend(pool)?
            .release_source(pool, id, format, tag)
            .await
    }

    /// 같은 백엔드 사이면 그 저장소가 복사한다. 다르면 원본(`volume_source`)의 크기로 대상 볼륨을
    /// 만들고 `qemu-img convert -n`으로 원본을 써 넣은 뒤 원본을 내놓는다.
    async fn copy_volume(
        &self,
        src_pool: &StoragePool,
        src_id: Uuid,
        format: ImageFormat,
        tag: Option<&str>,
        force_share: bool,
        dst_pool: &StoragePool,
        dst_id: Uuid,
        dst_format: ImageFormat,
    ) -> Result<(), DriverError> {
        let (src, dst) = (self.backend(src_pool)?, self.backend(dst_pool)?);
        if Kind::of(src_pool) == Kind::of(dst_pool) {
            return dst
                .copy_volume(
                    src_pool,
                    src_id,
                    format,
                    tag,
                    force_share,
                    dst_pool,
                    dst_id,
                    dst_format,
                )
                .await;
        }
        let source = src.volume_source(src_pool, src_id, format, tag).await?;
        // 읽는 동안 취소돼도 원본을 내놓는다. 대상은 원본(스냅샷이면 그때)의 크기로 만든다.
        let guard = Source::new(self.shared(src_pool)?, src_pool, src_id, format, tag);
        let size = source.size_bytes;
        let written = self
            .write_into(
                &source,
                force_share,
                size,
                dst,
                dst_pool,
                dst_id,
                dst_format,
            )
            .await;
        // 복사는 끝났으므로 내놓기가 실패해도 성공이다(활성화된 채 남을 뿐이다).
        guard.release().await;
        written
    }

    /// 원본의 백엔드와 상관없이 `qemu-img`로 내보낸다.
    async fn export_volume(
        &self,
        src: &VolumeSource,
        force_share: bool,
        dest: &Path,
    ) -> Result<(), DriverError> {
        export_to(&self.qemu_img, src, force_share, dest).await
    }

    /// 원본의 백엔드와 상관없이 `qemu-img`로 내보낸다(RBD는 이미지 옵션으로 연다).
    async fn export_vmdk(
        &self,
        src: &VolumeSource,
        dest: &Path,
        hw_version: u8,
    ) -> Result<(), DriverError> {
        export_vmdk_to(&self.qemu_img, src, dest, hw_version).await
    }

    async fn create_backup_target(&self, dest: &Path, size_bytes: u64) -> Result<(), DriverError> {
        create_target(&self.qemu_img, dest, size_bytes).await
    }

    async fn set_backup_bitmap(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        name: &str,
    ) -> Result<(), DriverError> {
        self.backend(pool)?
            .set_backup_bitmap(pool, id, format, name)
            .await
    }

    async fn drop_backup_bitmaps(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<(), DriverError> {
        self.backend(pool)?
            .drop_backup_bitmaps(pool, id, format)
            .await
    }

    /// 볼륨의 위치(파일 또는 블록 장치 — dir·LVM-thin·ZFS)를 backing으로 `qemu-img create`한다.
    async fn create_overlay(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        overlay: &Path,
    ) -> Result<(), DriverError> {
        let backend = self.overlay_backend(pool, overlay)?;
        let src = backend.volume_source(pool, id, format, None).await?;
        let made = async {
            let (backing, overlay) = (path_str(&src.path)?, path_str(overlay)?);
            // 암호화 복제본(계획 103-3)의 겹층은 같은 DEK로 암호화하고 backing을 열지 않고(`-u`) 가상 크기로 만든다.
            if let Some(key) = &src.key {
                let secret = super::luks::SecretFile::write(key)?;
                let (object, opts, size) = (
                    secret.object()?,
                    format!(
                        "encrypt.format=luks,encrypt.key-secret={},encrypt.iter-time={}",
                        super::luks::SECRET_ID,
                        super::luks::ITER_TIME_MS
                    ),
                    src.size_bytes.to_string(),
                );
                let backing_format = match format {
                    ImageFormat::Raw => "luks",
                    ImageFormat::Qcow2 => "qcow2",
                };
                let args = [
                    "create",
                    "-q",
                    "--object",
                    &object,
                    "-f",
                    "qcow2",
                    "-o",
                    &opts,
                    "-b",
                    backing,
                    "-F",
                    backing_format,
                    "-u",
                    overlay,
                    &size,
                ];
                return run_qemu_img(&self.qemu_img, &args).await.map(drop);
            }
            let args = [
                "create",
                "-q",
                "-f",
                "qcow2",
                "-b",
                backing,
                "-F",
                fmt_name(format),
                overlay,
            ];
            run_qemu_img(&self.qemu_img, &args).await.map(drop)
        }
        .await;
        if let Err(e) = backend.release_source(pool, id, format, None).await {
            tracing::warn!(volume = %id, error = %e, "cannot release replica volume");
        }
        made
    }

    /// `qemu-img commit`으로 겹층을 볼륨(겹층 헤더의 backing)에 합치고 겹층을 지운다.
    async fn commit_overlay(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        overlay: &Path,
    ) -> Result<(), DriverError> {
        let backend = self.overlay_backend(pool, overlay)?;
        if !overlay.exists() {
            return Ok(());
        }
        // 블록 볼륨의 장치를 켜 둔다(꺼져 있으면 backing을 열지 못한다).
        let src = backend.volume_source(pool, id, format, None).await?;
        let committed = async {
            // -d: 합친 뒤 겹층을 비우지 않는다(곧 지운다). 암호화 복제본(계획 103-3)은 겹층·backing에 같은 문구를 붙인다.
            match &src.key {
                Some(key) => {
                    let secret = super::luks::SecretFile::write(key)?;
                    let sec = super::luks::SECRET_ID;
                    let backing = match format {
                        ImageFormat::Raw => "backing.key-secret",
                        ImageFormat::Qcow2 => "backing.encrypt.key-secret",
                    };
                    let opts = format!(
                        "driver=qcow2,file.filename={},encrypt.key-secret={sec},{backing}={sec}",
                        path_str(overlay)?.replace(',', ",,")
                    );
                    let object = secret.object()?;
                    let args = [
                        "commit",
                        "-q",
                        "-d",
                        "--object",
                        &object,
                        "--image-opts",
                        &opts,
                    ];
                    run_qemu_img(&self.qemu_img, &args).await?;
                }
                None => {
                    let args = ["commit", "-q", "-d", "-f", "qcow2", path_str(overlay)?];
                    run_qemu_img(&self.qemu_img, &args).await?;
                }
            }
            match std::fs::remove_file(overlay) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            }
        }
        .await;
        if let Err(e) = backend.release_source(pool, id, format, None).await {
            tracing::warn!(volume = %id, error = %e, "cannot release replica volume");
        }
        committed
    }

    /// 기반과 복제는 늘 같은 풀이므로 그 풀의 저장소가 만든다.
    async fn link_clone(
        &self,
        pool: &StoragePool,
        base_id: Uuid,
        base_format: ImageFormat,
        clone_id: Uuid,
    ) -> Result<(PathBuf, ImageFormat), DriverError> {
        self.backend(pool)?
            .link_clone(pool, base_id, base_format, clone_id)
            .await
    }

    async fn release_base(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<(), DriverError> {
        self.backend(pool)?.release_base(pool, id, format).await
    }

    async fn flatten_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<(), DriverError> {
        self.backend(pool)?.flatten_volume(pool, id, format).await
    }
}

impl Storages {
    /// 겹층을 둘 수 있는 풀의 저장소. 공유 풀(다른 노드도 같은 볼륨을 연다)에는 복제본이 없다.
    fn overlay_backend(
        &self,
        pool: &StoragePool,
        overlay: &Path,
    ) -> Result<&dyn Storage, DriverError> {
        require_absolute(overlay)?;
        if is_shared(pool) {
            return Err(DriverError::InvalidSpec(format!(
                "storage pool {:?} is shared; replicas are kept only in node-local pools",
                pool.name
            )));
        }
        self.backend(pool)
    }
}

/// [`Storage::volume_source`]로 읽을 수 있게 한 복사 원본. `release`로 내놓지 않고 버려지면(복사
/// future가 취소됨) 뒤에서 내놓는다.
struct Source {
    storage: Arc<dyn Storage>,
    pool: StoragePool,
    id: Uuid,
    format: ImageFormat,
    tag: Option<String>,
    released: bool,
}

impl Source {
    fn new(
        storage: &Arc<dyn Storage>,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        tag: Option<&str>,
    ) -> Self {
        Self {
            storage: storage.clone(),
            pool: pool.clone(),
            id,
            format,
            tag: tag.map(str::to_string),
            released: false,
        }
    }

    /// 원본을 내놓는다. 복사는 끝났으므로 실패해도 로그만 남긴다(활성화된 채 남을 뿐이다).
    async fn release(mut self) {
        self.released = true;
        release(
            &*self.storage,
            &self.pool,
            self.id,
            self.format,
            self.tag.as_deref(),
        )
        .await;
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        if self.released {
            return;
        }
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (storage, pool, tag) = (self.storage.clone(), self.pool.clone(), self.tag.take());
        let (id, format) = (self.id, self.format);
        rt.spawn(async move { release(&*storage, &pool, id, format, tag.as_deref()).await });
    }
}

async fn release(
    storage: &dyn Storage,
    pool: &StoragePool,
    id: Uuid,
    format: ImageFormat,
    tag: Option<&str>,
) {
    if let Err(e) = storage.release_source(pool, id, format, tag).await {
        tracing::warn!(volume = %id, error = %e, "cannot release copy source");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use orbivisor_types::resource::Resource;
    use orbivisor_types::storage::StoragePoolSpec;

    use super::*;

    type Log = Arc<Mutex<Vec<String>>>;

    /// 호출을 `{이름}.{메서드}`로 적는 저장소. 볼륨은 `{dir}/{id}`에 있다고 한다. 복사 원본의 크기는
    /// 2GiB이고(`volume_info`는 1GiB), 만든 볼륨의 크기를 `created`에 적는다.
    /// `fail`에 적은 메서드는 `ToolFailed`로 실패한다.
    struct Recorder {
        name: &'static str,
        dir: PathBuf,
        log: Log,
        fail: Vec<&'static str>,
        created: Mutex<Vec<u64>>,
        /// 새 볼륨이 0으로 읽히는지([`Storage::target_reads_zero`])
        reads_zero: bool,
    }

    impl Recorder {
        fn new(name: &'static str, dir: &Path, log: &Log) -> Self {
            Self {
                name,
                dir: dir.to_path_buf(),
                log: log.clone(),
                fail: vec![],
                created: Mutex::default(),
                reads_zero: true,
            }
        }

        fn failing(mut self, method: &'static str) -> Self {
            self.fail.push(method);
            self
        }

        fn call(&self, method: &'static str) -> Result<(), DriverError> {
            self.log
                .lock()
                .unwrap()
                .push(format!("{}.{method}", self.name));
            if self.fail.contains(&method) {
                return Err(DriverError::ToolFailed {
                    tool: "fake",
                    stderr: method.into(),
                });
            }
            Ok(())
        }
    }

    #[async_trait]
    impl Storage for Recorder {
        async fn create_volume(
            &self,
            _: &StoragePool,
            id: Uuid,
            size_bytes: u64,
            _: ImageFormat,
        ) -> Result<PathBuf, DriverError> {
            self.call("create_volume")?;
            self.created.lock().unwrap().push(size_bytes);
            Ok(self.dir.join(id.to_string()))
        }
        async fn import_volume(
            &self,
            _: &StoragePool,
            id: Uuid,
            _: &Path,
            _: SourceFormat,
            _: ImageFormat,
        ) -> Result<PathBuf, DriverError> {
            self.call("import_volume")?;
            Ok(self.dir.join(id.to_string()))
        }
        async fn import_chain(
            &self,
            _: &StoragePool,
            id: Uuid,
            _: &[PathBuf],
            _: ImageFormat,
        ) -> Result<PathBuf, DriverError> {
            self.call("import_chain")?;
            Ok(self.dir.join(id.to_string()))
        }
        async fn set_backup_bitmap(
            &self,
            _: &StoragePool,
            _: Uuid,
            _: ImageFormat,
            _: &str,
        ) -> Result<(), DriverError> {
            self.call("set_backup_bitmap")
        }
        async fn drop_backup_bitmaps(
            &self,
            _: &StoragePool,
            _: Uuid,
            _: ImageFormat,
        ) -> Result<(), DriverError> {
            self.call("drop_backup_bitmaps")
        }
        async fn check_import_source(&self, _: &Path, _: SourceFormat) -> Result<(), DriverError> {
            self.call("check_import_source")
        }
        async fn delete_volume(
            &self,
            _: &StoragePool,
            _: Uuid,
            _: ImageFormat,
        ) -> Result<(), DriverError> {
            self.call("delete_volume")
        }
        async fn activate_volume(
            &self,
            _: &StoragePool,
            _: Uuid,
            _: ImageFormat,
        ) -> Result<(), DriverError> {
            self.call("activate_volume")
        }
        async fn deactivate_volume(
            &self,
            _: &StoragePool,
            _: Uuid,
            _: ImageFormat,
        ) -> Result<(), DriverError> {
            self.call("deactivate_volume")
        }
        async fn share_volume(
            &self,
            _: &StoragePool,
            _: Uuid,
            _: ImageFormat,
        ) -> Result<(), DriverError> {
            self.call("share_volume")
        }
        async fn exclusive_volume(
            &self,
            _: &StoragePool,
            _: Uuid,
            _: ImageFormat,
        ) -> Result<(), DriverError> {
            self.call("exclusive_volume")
        }
        async fn active_volumes(&self, _: &StoragePool) -> Result<Vec<Uuid>, DriverError> {
            self.call("active_volumes")?;
            Ok(Vec::new())
        }
        async fn volume_info(
            &self,
            _: &StoragePool,
            _: Uuid,
            _: ImageFormat,
        ) -> Result<VolumeInfo, DriverError> {
            self.call("volume_info")?;
            Ok(VolumeInfo {
                virtual_bytes: 1 << 30,
                allocated_bytes: 0,
            })
        }
        async fn capacity(&self, _: &StoragePool) -> Result<Capacity, DriverError> {
            self.call("capacity")?;
            Ok(Capacity {
                total_bytes: 0,
                available_bytes: 0,
            })
        }
        fn supports_snapshots(&self, _: &StoragePool, _: ImageFormat) -> bool {
            self.call("supports_snapshots").is_ok()
        }
        async fn target_reads_zero(&self, _: &StoragePool) -> Result<bool, DriverError> {
            Ok(self.reads_zero)
        }
        async fn snapshot_create(
            &self,
            _: &StoragePool,
            _: Uuid,
            _: ImageFormat,
            _: &str,
        ) -> Result<(), DriverError> {
            self.call("snapshot_create")
        }
        async fn snapshot_many(
            &self,
            _: &StoragePool,
            _: &[Uuid],
            _: ImageFormat,
            _: &str,
        ) -> Result<(), DriverError> {
            self.call("snapshot_many")
        }
        async fn snapshot_revert(
            &self,
            _: &StoragePool,
            _: Uuid,
            _: ImageFormat,
            _: &str,
        ) -> Result<(), DriverError> {
            self.call("snapshot_revert")
        }
        async fn snapshot_delete(
            &self,
            _: &StoragePool,
            _: Uuid,
            _: ImageFormat,
            _: &str,
        ) -> Result<(), DriverError> {
            self.call("snapshot_delete")
        }
        async fn snapshot_tags(
            &self,
            _: &StoragePool,
            _: Uuid,
            _: ImageFormat,
        ) -> Result<Vec<String>, DriverError> {
            self.call("snapshot_tags")?;
            Ok(vec![])
        }
        async fn snapshot_tags_older_than(
            &self,
            _: &StoragePool,
            _: Uuid,
            _: ImageFormat,
            _: Duration,
        ) -> Result<Vec<String>, DriverError> {
            self.call("snapshot_tags_older_than")?;
            Ok(vec![])
        }
        async fn snapshot_diff(
            &self,
            _: &StoragePool,
            _: Uuid,
            _: ImageFormat,
            _: &str,
            _: &str,
        ) -> Result<Vec<(u64, u64)>, DriverError> {
            self.call("snapshot_diff")?;
            Ok(vec![])
        }
        async fn resize_volume(
            &self,
            _: &StoragePool,
            _: Uuid,
            _: ImageFormat,
            _: u64,
        ) -> Result<(), DriverError> {
            self.call("resize_volume")
        }
        async fn volume_source(
            &self,
            pool: &StoragePool,
            id: Uuid,
            format: ImageFormat,
            tag: Option<&str>,
        ) -> Result<VolumeSource, DriverError> {
            self.call("volume_source")?;
            // RBD 풀이면 RBD 이미지다.
            let image = rbd::pool_target(pool, id);
            Ok(VolumeSource {
                key: None,
                path: match image {
                    Some(_) => PathBuf::new(),
                    None => self.dir.join(id.to_string()),
                },
                format,
                snapshot: tag.map(str::to_string),
                size_bytes: 2 << 30,
                rbd: image,
            })
        }
        async fn release_source(
            &self,
            _: &StoragePool,
            _: Uuid,
            _: ImageFormat,
            _: Option<&str>,
        ) -> Result<(), DriverError> {
            self.call("release_source")
        }
        async fn copy_volume(
            &self,
            _: &StoragePool,
            _: Uuid,
            _: ImageFormat,
            _: Option<&str>,
            _: bool,
            _: &StoragePool,
            _: Uuid,
            _: ImageFormat,
        ) -> Result<(), DriverError> {
            self.call("copy_volume")
        }
        async fn link_clone(
            &self,
            _: &StoragePool,
            _: Uuid,
            _: ImageFormat,
            clone_id: Uuid,
        ) -> Result<(PathBuf, ImageFormat), DriverError> {
            self.call("link_clone")?;
            Ok((self.dir.join(clone_id.to_string()), ImageFormat::Raw))
        }
        async fn release_base(
            &self,
            _: &StoragePool,
            _: Uuid,
            _: ImageFormat,
        ) -> Result<(), DriverError> {
            self.call("release_base")
        }
        async fn flatten_volume(
            &self,
            _: &StoragePool,
            _: Uuid,
            _: ImageFormat,
        ) -> Result<(), DriverError> {
            self.call("flatten_volume")
        }
    }

    fn pool(backend: PoolBackend) -> StoragePool {
        Resource::new(
            "p",
            StoragePoolSpec {
                backend,
                nodes: vec![],
                shared: false,
                backups: false,
                folder: None,
                backup_lock_days: None,
                wipe_on_delete: Default::default(),
            },
        )
    }

    fn dir_pool() -> StoragePool {
        pool(PoolBackend::Dir {
            path: "/pools/local".into(),
        })
    }

    fn nfs_pool() -> StoragePool {
        pool(PoolBackend::Nfs {
            server: "nas".into(),
            export: "/srv/vm".into(),
            options: None,
        })
    }

    fn lvm_pool() -> StoragePool {
        pool(PoolBackend::LvmThin {
            vg: "vg0".into(),
            thinpool: "tp".into(),
        })
    }

    fn zfs_pool() -> StoragePool {
        pool(PoolBackend::Zfs {
            dataset: "tank/opl".into(),
        })
    }

    fn rbd_pool() -> StoragePool {
        pool(PoolBackend::Rbd {
            pool: "rbd".into(),
            namespace: None,
            user: Some("opl".into()),
            conf: None,
        })
    }

    fn lvm_shared_pool() -> StoragePool {
        pool(PoolBackend::LvmShared {
            vg: "san".into(),
            iscsi: None,
            nvme: None,
        })
    }

    /// 인자를 한 줄에 하나씩 `{dir}/args`에 적는 가짜 qemu-img. `fail`이면 실패한다.
    fn fake_qemu_img(dir: &Path, fail: bool) -> PathBuf {
        let path = dir.join("fake-qemu-img");
        let args = dir.join("args");
        let end = if fail { "echo broken >&2\nexit 1" } else { "" };
        crate::storage::tests::write_script(
            &path,
            &format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > {args:?}\n{end}\n"),
        );
        path
    }

    fn taken(log: &Log) -> Vec<String> {
        std::mem::take(&mut *log.lock().unwrap())
    }

    /// 파일 풀(dir, nfs)은 파일 저장소로, lvm-thin 풀은 LVM 저장소로, zfs 풀은 ZFS 저장소로, rbd
    /// 풀은 RBD 저장소로, lvm-shared 풀은 공유 LVM 저장소로 간다.
    #[tokio::test]
    async fn calls_go_to_the_pool_backend() {
        let log = Log::default();
        let storages = Storages::new(
            "qemu-img",
            Arc::new(Recorder::new("file", "/f".as_ref(), &log)),
        )
        .with_lvm_thin(Arc::new(Recorder::new("lvm", "/l".as_ref(), &log)))
        .with_zfs(Arc::new(Recorder::new("zfs", "/z".as_ref(), &log)))
        .with_rbd(Arc::new(Recorder::new("rbd", "".as_ref(), &log)))
        .with_lvm_shared(Arc::new(Recorder::new("shared", "/s".as_ref(), &log)));
        let (id, f) = (Uuid::nil(), ImageFormat::Raw);
        for (p, name) in [
            (dir_pool(), "file"),
            (nfs_pool(), "file"),
            (lvm_pool(), "lvm"),
            (zfs_pool(), "zfs"),
            (rbd_pool(), "rbd"),
            (lvm_shared_pool(), "shared"),
        ] {
            storages.create_volume(&p, id, 1, f).await.unwrap();
            let src = Path::new("/up/x.vmdk");
            storages
                .import_volume(&p, id, src, SourceFormat::Vmdk, f)
                .await
                .unwrap();
            storages
                .import_chain(&p, id, &[src.to_path_buf()], f)
                .await
                .unwrap();
            storages
                .set_backup_bitmap(&p, id, f, "opl-a")
                .await
                .unwrap();
            storages.drop_backup_bitmaps(&p, id, f).await.unwrap();
            storages.delete_volume(&p, id, f).await.unwrap();
            storages.activate_volume(&p, id, f).await.unwrap();
            storages.deactivate_volume(&p, id, f).await.unwrap();
            storages.share_volume(&p, id, f).await.unwrap();
            storages.exclusive_volume(&p, id, f).await.unwrap();
            storages.active_volumes(&p).await.unwrap();
            storages.volume_info(&p, id, f).await.unwrap();
            storages.capacity(&p).await.unwrap();
            assert!(storages.supports_snapshots(&p, f));
            storages.snapshot_create(&p, id, f, "t").await.unwrap();
            storages.snapshot_many(&p, &[id], f, "t").await.unwrap();
            storages.snapshot_revert(&p, id, f, "t").await.unwrap();
            storages.snapshot_delete(&p, id, f, "t").await.unwrap();
            storages.snapshot_tags(&p, id, f).await.unwrap();
            storages
                .snapshot_tags_older_than(&p, id, f, Duration::from_secs(60))
                .await
                .unwrap();
            storages.snapshot_diff(&p, id, f, "a", "b").await.unwrap();
            storages.resize_volume(&p, id, f, 2).await.unwrap();
            storages.volume_source(&p, id, f, None).await.unwrap();
            storages.release_source(&p, id, f, None).await.unwrap();
            // 같은 백엔드 사이 복사는 그 저장소가 한다.
            storages
                .copy_volume(&p, id, f, None, false, &p, Uuid::now_v7(), f)
                .await
                .unwrap();
            storages
                .link_clone(&p, id, f, Uuid::now_v7())
                .await
                .unwrap();
            storages.release_base(&p, id, f).await.unwrap();
            storages.flatten_volume(&p, id, f).await.unwrap();
            let methods = [
                "create_volume",
                "import_volume",
                "import_chain",
                "set_backup_bitmap",
                "drop_backup_bitmaps",
                "delete_volume",
                "activate_volume",
                "deactivate_volume",
                "share_volume",
                "exclusive_volume",
                "active_volumes",
                "volume_info",
                "capacity",
                "supports_snapshots",
                "snapshot_create",
                "snapshot_many",
                "snapshot_revert",
                "snapshot_delete",
                "snapshot_tags",
                "snapshot_tags_older_than",
                "snapshot_diff",
                "resize_volume",
                "volume_source",
                "release_source",
                "copy_volume",
                "link_clone",
                "release_base",
                "flatten_volume",
            ];
            let want: Vec<String> = methods.iter().map(|m| format!("{name}.{m}")).collect();
            assert_eq!(taken(&log), want);
        }
        // 올린 파일 검사는 풀과 상관없이 파일 저장소가 한다.
        storages
            .check_import_source(Path::new("/up/x.vmdk"), SourceFormat::Vmdk)
            .await
            .unwrap();
        assert_eq!(taken(&log), ["file.check_import_source"]);
        // dir과 nfs는 같은 백엔드다.
        storages
            .copy_volume(&dir_pool(), id, f, None, false, &nfs_pool(), id, f)
            .await
            .unwrap();
        assert_eq!(taken(&log), ["file.copy_volume"]);
    }

    /// LVM 저장소가 없으면 lvm-thin 풀은 쓸 수 없다.
    #[tokio::test]
    async fn lvm_thin_pool_without_backend_is_unsupported() {
        let log = Log::default();
        let storages = Storages::new(
            "qemu-img",
            Arc::new(Recorder::new("file", "/f".as_ref(), &log)),
        );
        let (p, id, f) = (lvm_pool(), Uuid::nil(), ImageFormat::Raw);
        let unsupported = |e: DriverError| match e {
            DriverError::InvalidSpec(msg) => assert!(msg.contains("not supported"), "{msg}"),
            other => panic!("unexpected error: {other:?}"),
        };
        unsupported(storages.create_volume(&p, id, 1, f).await.unwrap_err());
        unsupported(storages.delete_volume(&p, id, f).await.unwrap_err());
        unsupported(storages.activate_volume(&p, id, f).await.unwrap_err());
        unsupported(storages.capacity(&p).await.unwrap_err());
        unsupported(storages.volume_source(&p, id, f, None).await.unwrap_err());
        assert!(!storages.supports_snapshots(&p, f));
        unsupported(
            storages
                .copy_volume(&dir_pool(), id, f, None, false, &p, id, f)
                .await
                .unwrap_err(),
        );
        assert_eq!(taken(&log), Vec::<String>::new());
    }

    /// ZFS 저장소가 없으면 zfs 풀은 쓸 수 없다(다른 저장소로 보내지 않는다).
    #[tokio::test]
    async fn zfs_pool_without_backend_is_unsupported() {
        let log = Log::default();
        let storages = Storages::new(
            "qemu-img",
            Arc::new(Recorder::new("file", "/f".as_ref(), &log)),
        )
        .with_lvm_thin(Arc::new(Recorder::new("lvm", "/l".as_ref(), &log)));
        let p = pool(PoolBackend::Zfs {
            dataset: "tank/opl".into(),
        });
        let (id, f) = (Uuid::nil(), ImageFormat::Raw);
        let unsupported = |e: DriverError| match e {
            DriverError::InvalidSpec(msg) => {
                assert_eq!(msg, "zfs pools are not supported yet")
            }
            other => panic!("unexpected error: {other:?}"),
        };
        unsupported(storages.create_volume(&p, id, 1, f).await.unwrap_err());
        unsupported(storages.activate_volume(&p, id, f).await.unwrap_err());
        unsupported(storages.capacity(&p).await.unwrap_err());
        assert!(!storages.supports_snapshots(&p, f));
        unsupported(
            storages
                .copy_volume(&lvm_pool(), id, f, None, false, &p, id, f)
                .await
                .unwrap_err(),
        );
        assert_eq!(taken(&log), Vec::<String>::new());
    }

    /// RBD 저장소가 없으면 rbd 풀은 쓸 수 없다(다른 저장소로 보내지 않는다).
    #[tokio::test]
    async fn rbd_pool_without_backend_is_unsupported() {
        let log = Log::default();
        let storages = Storages::new(
            "qemu-img",
            Arc::new(Recorder::new("file", "/f".as_ref(), &log)),
        )
        .with_lvm_thin(Arc::new(Recorder::new("lvm", "/l".as_ref(), &log)))
        .with_zfs(Arc::new(Recorder::new("zfs", "/z".as_ref(), &log)));
        let p = pool(PoolBackend::Rbd {
            pool: "rbd".into(),
            namespace: None,
            user: None,
            conf: None,
        });
        let (id, f) = (Uuid::nil(), ImageFormat::Raw);
        let unsupported = |e: DriverError| match e {
            DriverError::InvalidSpec(msg) => {
                assert_eq!(msg, "rbd pools are not supported yet")
            }
            other => panic!("unexpected error: {other:?}"),
        };
        unsupported(storages.create_volume(&p, id, 1, f).await.unwrap_err());
        unsupported(storages.activate_volume(&p, id, f).await.unwrap_err());
        unsupported(storages.capacity(&p).await.unwrap_err());
        assert!(!storages.supports_snapshots(&p, f));
        unsupported(
            storages
                .copy_volume(&zfs_pool(), id, f, None, false, &p, id, f)
                .await
                .unwrap_err(),
        );
        assert_eq!(taken(&log), Vec::<String>::new());
    }

    /// 공유 LVM 저장소가 없으면 lvm-shared 풀은 쓸 수 없다(다른 저장소로 보내지 않는다).
    #[tokio::test]
    async fn lvm_shared_pool_without_backend_is_unsupported() {
        let log = Log::default();
        let storages = Storages::new(
            "qemu-img",
            Arc::new(Recorder::new("file", "/f".as_ref(), &log)),
        )
        .with_lvm_thin(Arc::new(Recorder::new("lvm", "/l".as_ref(), &log)))
        .with_zfs(Arc::new(Recorder::new("zfs", "/z".as_ref(), &log)))
        .with_rbd(Arc::new(Recorder::new("rbd", "/r".as_ref(), &log)));
        let p = lvm_shared_pool();
        let (id, f) = (Uuid::nil(), ImageFormat::Raw);
        let unsupported = |e: DriverError| match e {
            DriverError::InvalidSpec(msg) => {
                assert_eq!(msg, "lvm-shared pools are not supported yet")
            }
            other => panic!("unexpected error: {other:?}"),
        };
        unsupported(storages.create_volume(&p, id, 1, f).await.unwrap_err());
        unsupported(storages.activate_volume(&p, id, f).await.unwrap_err());
        unsupported(storages.deactivate_volume(&p, id, f).await.unwrap_err());
        unsupported(storages.active_volumes(&p).await.unwrap_err());
        unsupported(storages.capacity(&p).await.unwrap_err());
        assert!(!storages.supports_snapshots(&p, f));
        unsupported(
            storages
                .copy_volume(&lvm_pool(), id, f, None, false, &p, id, f)
                .await
                .unwrap_err(),
        );
        assert_eq!(taken(&log), Vec::<String>::new());
    }

    /// 복제본 겹층: 볼륨 위치(파일 또는 블록 장치)를 backing으로 `qemu-img create`하고, `qemu-img commit` 뒤
    /// 겹층을 지운다. 겹층이 없으면 합칠 것이 없다. 공유 풀과 상대 경로는 거절한다.
    #[tokio::test]
    async fn replica_overlays_use_the_volume_as_backing() {
        let tools = tempfile::tempdir().unwrap();
        let log = Log::default();
        let storages = Storages::new(
            fake_qemu_img(tools.path(), false),
            Arc::new(Recorder::new("file", "/f".as_ref(), &log)),
        )
        .with_lvm_thin(Arc::new(Recorder::new("lvm", "/dev/vg0".as_ref(), &log)));
        let id = Uuid::now_v7();
        let overlay = tools.path().join("r-v.qcow2");
        let args = || std::fs::read_to_string(tools.path().join("args")).unwrap();

        storages
            .create_overlay(&lvm_pool(), id, ImageFormat::Raw, &overlay)
            .await
            .unwrap();
        assert_eq!(
            args(),
            format!(
                "create\n-q\n-f\nqcow2\n-b\n/dev/vg0/{id}\n-F\nraw\n{}\n",
                overlay.display()
            )
        );
        assert_eq!(taken(&log), ["lvm.volume_source", "lvm.release_source"]);

        // 없는 겹층(이미 합치고 지움)은 할 일이 없다.
        storages
            .commit_overlay(&dir_pool(), id, ImageFormat::Qcow2, &overlay)
            .await
            .unwrap();
        assert_eq!(taken(&log), Vec::<String>::new());
        std::fs::write(&overlay, b"overlay").unwrap();
        storages
            .commit_overlay(&dir_pool(), id, ImageFormat::Qcow2, &overlay)
            .await
            .unwrap();
        assert_eq!(
            args(),
            format!("commit\n-q\n-d\n-f\nqcow2\n{}\n", overlay.display())
        );
        assert!(!overlay.exists());
        assert_eq!(taken(&log), ["file.volume_source", "file.release_source"]);

        // 합치다 실패하면 겹층이 남는다(다시 하면 같아진다).
        let failing = Storages::new(
            fake_qemu_img(tools.path(), true),
            Arc::new(Recorder::new("file", "/f".as_ref(), &log)),
        );
        std::fs::write(&overlay, b"overlay").unwrap();
        assert!(
            failing
                .commit_overlay(&dir_pool(), id, ImageFormat::Qcow2, &overlay)
                .await
                .is_err()
        );
        assert!(overlay.exists());
        taken(&log);

        for (p, path) in [
            (nfs_pool(), overlay.clone()),
            (lvm_shared_pool(), overlay.clone()),
            (dir_pool(), PathBuf::from("r-v.qcow2")),
        ] {
            let err = storages
                .create_overlay(&p, id, ImageFormat::Raw, &path)
                .await
                .unwrap_err();
            assert!(matches!(err, DriverError::InvalidSpec(_)), "{err:?}");
            let err = storages
                .commit_overlay(&p, id, ImageFormat::Raw, &path)
                .await
                .unwrap_err();
            assert!(matches!(err, DriverError::InvalidSpec(_)), "{err:?}");
        }
        let mut shared_dir = dir_pool();
        shared_dir.spec.shared = true;
        assert!(
            storages
                .create_overlay(&shared_dir, id, ImageFormat::Raw, &overlay)
                .await
                .is_err()
        );
        assert_eq!(taken(&log), Vec::<String>::new());
    }

    /// 공유 LVM 풀로 복사하면 만든 볼륨(꺼져 있다)을 쓰는 동안만 켠다. 쓰다 실패하면 지운다.
    #[tokio::test]
    async fn copy_into_lvm_shared_activates_the_new_volume_while_writing() {
        let tools = tempfile::tempdir().unwrap();
        let log = Log::default();
        let (src, dst) = (Uuid::now_v7(), Uuid::now_v7());
        let raw = ImageFormat::Raw;
        let (from, to) = (dir_pool(), lvm_shared_pool());
        for (fail, want) in [
            (
                false,
                [
                    "file.volume_source",
                    "shared.create_volume",
                    "shared.activate_volume",
                    "shared.deactivate_volume",
                    "file.release_source",
                ],
            ),
            (
                true,
                [
                    "file.volume_source",
                    "shared.create_volume",
                    "shared.activate_volume",
                    "shared.delete_volume",
                    "file.release_source",
                ],
            ),
        ] {
            let storages = Storages::new(
                fake_qemu_img(tools.path(), fail),
                Arc::new(Recorder::new("file", "/f".as_ref(), &log)),
            )
            .with_lvm_shared(Arc::new(Recorder::new(
                "shared",
                "/dev/san".as_ref(),
                &log,
            )));
            let copied = storages
                .copy_volume(&from, src, raw, None, false, &to, dst, raw)
                .await;
            assert_eq!(copied.is_err(), fail);
            assert_eq!(taken(&log), want);
        }
        let args = std::fs::read_to_string(tools.path().join("args")).unwrap();
        assert!(args.ends_with(&format!("/dev/san/{dst}\n")), "{args}");

        // 다른 백엔드로는 켜고 끄지 않는다.
        let storages = Storages::new(
            fake_qemu_img(tools.path(), false),
            Arc::new(Recorder::new("file", "/f".as_ref(), &log)),
        )
        .with_lvm_thin(Arc::new(Recorder::new("lvm", "/l".as_ref(), &log)));
        storages
            .copy_volume(&from, src, raw, None, false, &lvm_pool(), dst, raw)
            .await
            .unwrap();
        assert_eq!(
            taken(&log),
            [
                "file.volume_source",
                "lvm.create_volume",
                "file.release_source"
            ]
        );
    }

    /// 백엔드가 다르면 대상에 빈 볼륨을 만들고 원본을 써 넣은 뒤 원본을 내놓는다.
    #[tokio::test]
    async fn copy_between_backends_converts_into_new_volume() {
        let tools = tempfile::tempdir().unwrap();
        let log = Log::default();
        let storages = Storages::new(
            fake_qemu_img(tools.path(), false),
            Arc::new(Recorder::new("file", "/f".as_ref(), &log)),
        )
        .with_lvm_thin(Arc::new(Recorder::new("lvm", "/dev/vg0".as_ref(), &log)));
        let (src, dst) = (Uuid::now_v7(), Uuid::now_v7());
        let (raw, qcow2) = (ImageFormat::Raw, ImageFormat::Qcow2);

        // 실행 중인 VM의 qcow2 스냅샷을 raw로 바꿔 읽는다. 태그의 쉼표는 옵션 문자열에서 `,,`로 쓴다.
        storages
            .copy_volume(
                &dir_pool(),
                src,
                qcow2,
                Some("a,b"),
                true,
                &lvm_pool(),
                dst,
                raw,
            )
            .await
            .unwrap();
        assert_eq!(
            taken(&log),
            [
                "file.volume_source",
                "lvm.create_volume",
                "file.release_source",
            ]
        );
        let args = std::fs::read_to_string(tools.path().join("args")).unwrap();
        let (src_path, dst_path) = (format!("/f/{src}"), format!("/dev/vg0/{dst}"));
        assert_eq!(
            args.lines().collect::<Vec<_>>(),
            [
                "convert",
                "-q",
                "-n",
                "--target-is-zero",
                "-f",
                "qcow2",
                "-U",
                "-l",
                "snapshot.name=a,,b",
                "-O",
                "raw",
                &src_path,
                &dst_path,
            ]
        );

        // 반대 방향, 지금 내용
        storages
            .copy_volume(&lvm_pool(), src, raw, None, false, &nfs_pool(), dst, raw)
            .await
            .unwrap();
        assert_eq!(
            taken(&log),
            [
                "lvm.volume_source",
                "file.create_volume",
                "lvm.release_source",
            ]
        );
        let args = std::fs::read_to_string(tools.path().join("args")).unwrap();
        let (src_path, dst_path) = (format!("/dev/vg0/{src}"), format!("/f/{dst}"));
        assert_eq!(
            args.lines().collect::<Vec<_>>(),
            [
                "convert",
                "-q",
                "-n",
                "--target-is-zero",
                "-f",
                "raw",
                "-O",
                "raw",
                &src_path,
                &dst_path,
            ]
        );
    }

    /// LVM과 ZFS는 다른 백엔드다(원본을 읽어 대상에 새로 써 넣는다). zvol에는 udev 링크가 아닌
    /// 커널 장치로 쓴다.
    #[tokio::test]
    async fn copy_between_lvm_and_zfs_converts_into_new_volume() {
        let tools = tempfile::tempdir().unwrap();
        let dev = tempfile::tempdir().unwrap();
        let log = Log::default();
        let storages = Storages::new(
            fake_qemu_img(tools.path(), false),
            Arc::new(Recorder::new("file", "/f".as_ref(), &log)),
        )
        .with_lvm_thin(Arc::new(Recorder::new("lvm", "/dev/vg0".as_ref(), &log)))
        .with_zfs(Arc::new(Recorder::new("zfs", dev.path(), &log)));
        let (src, dst, raw) = (Uuid::now_v7(), Uuid::now_v7(), ImageFormat::Raw);
        let zd = dev.path().join("zd0");
        std::fs::write(&zd, b"").unwrap();
        std::os::unix::fs::symlink(&zd, dev.path().join(dst.to_string())).unwrap();
        storages
            .copy_volume(
                &lvm_pool(),
                src,
                raw,
                Some("t"),
                false,
                &zfs_pool(),
                dst,
                raw,
            )
            .await
            .unwrap();
        assert_eq!(
            taken(&log),
            [
                "lvm.volume_source",
                "zfs.create_volume",
                "lvm.release_source",
            ]
        );
        let args = std::fs::read_to_string(tools.path().join("args")).unwrap();
        let zd = std::fs::canonicalize(&zd).unwrap();
        assert_eq!(args.lines().last(), zd.to_str());
    }

    /// RBD 이미지는 경로가 없으므로 `qemu-img`에 옵션 문자열로 준다: 대상은 `--target-image-opts`
    /// (`-O` 없이), 원본은 `--image-opts`(스냅샷도 그 안에)다.
    #[tokio::test]
    async fn copy_to_and_from_rbd_uses_image_opts() {
        let tools = tempfile::tempdir().unwrap();
        let log = Log::default();
        let storages = Storages::new(
            fake_qemu_img(tools.path(), false),
            Arc::new(Recorder::new("file", "/f".as_ref(), &log)),
        )
        .with_rbd(Arc::new(Recorder::new("rbd", "".as_ref(), &log)));
        let (src, dst) = (Uuid::now_v7(), Uuid::now_v7());
        let (raw, qcow2) = (ImageFormat::Raw, ImageFormat::Qcow2);

        storages
            .copy_volume(
                &dir_pool(),
                src,
                qcow2,
                Some("t"),
                true,
                &rbd_pool(),
                dst,
                raw,
            )
            .await
            .unwrap();
        assert_eq!(
            taken(&log),
            [
                "file.volume_source",
                "rbd.create_volume",
                "file.release_source",
            ]
        );
        let (src_path, to) = (
            format!("/f/{src}"),
            format!("driver=raw,file.driver=rbd,file.pool=rbd,file.image=opl-{dst},file.user=opl"),
        );
        assert_eq!(
            std::fs::read_to_string(tools.path().join("args"))
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            [
                "convert",
                "-q",
                "-n",
                "--target-is-zero",
                "--target-image-opts",
                "-f",
                "qcow2",
                "-U",
                "-l",
                "snapshot.name=t",
                &src_path,
                &to,
            ]
        );

        storages
            .copy_volume(
                &rbd_pool(),
                src,
                raw,
                Some("t"),
                false,
                &nfs_pool(),
                dst,
                qcow2,
            )
            .await
            .unwrap();
        assert_eq!(
            taken(&log),
            [
                "rbd.volume_source",
                "file.create_volume",
                "rbd.release_source",
            ]
        );
        let (from, dst_path) = (
            format!(
                "driver=raw,file.driver=rbd,file.pool=rbd,file.image=opl-{src},file.snapshot=t,file.user=opl"
            ),
            format!("/f/{dst}"),
        );
        assert_eq!(
            std::fs::read_to_string(tools.path().join("args"))
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            [
                "convert",
                "-q",
                "-n",
                "--target-is-zero",
                "--image-opts",
                "-O",
                "qcow2",
                &from,
                &dst_path,
            ]
        );
    }

    /// 써 넣다 실패하면 만든 볼륨을 지우고, 원본은 어느 경우에도 내놓는다.
    #[tokio::test]
    async fn failed_copy_between_backends_cleans_up() {
        let tools = tempfile::tempdir().unwrap();
        let log = Log::default();
        let (src, dst) = (Uuid::now_v7(), Uuid::now_v7());
        let raw = ImageFormat::Raw;
        let (from, to) = (dir_pool(), lvm_pool());

        let storages = Storages::new(
            fake_qemu_img(tools.path(), true),
            Arc::new(Recorder::new("file", "/f".as_ref(), &log)),
        )
        .with_lvm_thin(Arc::new(Recorder::new("lvm", "/l".as_ref(), &log)));
        let err = storages
            .copy_volume(&from, src, raw, None, false, &to, dst, raw)
            .await
            .unwrap_err();
        match err {
            DriverError::ToolFailed { tool, stderr } => {
                assert_eq!((tool, stderr.as_str()), ("qemu-img", "broken"))
            }
            other => panic!("unexpected error: {other:?}"),
        }
        assert_eq!(
            taken(&log),
            [
                "file.volume_source",
                "lvm.create_volume",
                "lvm.delete_volume",
                "file.release_source",
            ]
        );

        // 대상을 만들지 못하면(이미 있음 등) 지우지 않는다.
        let storages = Storages::new(
            fake_qemu_img(tools.path(), false),
            Arc::new(Recorder::new("file", "/f".as_ref(), &log)),
        )
        .with_lvm_thin(Arc::new(
            Recorder::new("lvm", "/l".as_ref(), &log).failing("create_volume"),
        ));
        storages
            .copy_volume(&from, src, raw, None, false, &to, dst, raw)
            .await
            .unwrap_err();
        assert_eq!(
            taken(&log),
            [
                "file.volume_source",
                "lvm.create_volume",
                "file.release_source",
            ]
        );

        // 원본을 읽을 수 없으면 아무것도 만들지 않는다.
        let storages = Storages::new(
            fake_qemu_img(tools.path(), false),
            Arc::new(Recorder::new("file", "/f".as_ref(), &log).failing("volume_source")),
        )
        .with_lvm_thin(Arc::new(Recorder::new("lvm", "/l".as_ref(), &log)));
        storages
            .copy_volume(&from, src, raw, Some("t"), false, &to, dst, raw)
            .await
            .unwrap_err();
        assert_eq!(taken(&log), ["file.volume_source"]);

        // 복사가 끝났으면 원본을 내놓지 못해도 성공이다.
        let storages = Storages::new(
            fake_qemu_img(tools.path(), false),
            Arc::new(Recorder::new("file", "/f".as_ref(), &log)),
        )
        .with_lvm_thin(Arc::new(
            Recorder::new("lvm", "/l".as_ref(), &log).failing("release_source"),
        ));
        storages
            .copy_volume(&to, src, raw, None, false, &from, dst, raw)
            .await
            .unwrap();
        assert_eq!(
            taken(&log),
            [
                "lvm.volume_source",
                "file.create_volume",
                "lvm.release_source",
            ]
        );
    }

    /// 대상은 원본(`volume_source`, 스냅샷이면 그때)의 크기로 만든다. 볼륨을 되돌려 지금이 더 작아도
    /// 스냅샷의 내용이 다 담긴다.
    #[tokio::test]
    async fn copy_between_backends_uses_the_source_size() {
        let tools = tempfile::tempdir().unwrap();
        let log = Log::default();
        let lvm = Arc::new(Recorder::new("lvm", "/l".as_ref(), &log));
        let storages = Storages::new(
            fake_qemu_img(tools.path(), false),
            Arc::new(Recorder::new("file", "/f".as_ref(), &log)),
        )
        .with_lvm_thin(lvm.clone());
        let (src, dst) = (Uuid::now_v7(), Uuid::now_v7());
        let (raw, from, to) = (ImageFormat::Raw, dir_pool(), lvm_pool());
        storages
            .copy_volume(&from, src, raw, Some("t"), false, &to, dst, raw)
            .await
            .unwrap();
        assert_eq!(*lvm.created.lock().unwrap(), [2 << 30]);
    }

    /// 복사가 취소돼도(future가 버려짐) 원본을 뒤에서 내놓는다.
    #[tokio::test]
    async fn cancelled_copy_between_backends_releases_the_source() {
        let tools = tempfile::tempdir().unwrap();
        let slow = tools.path().join("slow-qemu-img");
        crate::storage::tests::write_script(&slow, "#!/bin/sh\nsleep 5\n");
        let log = Log::default();
        let storages = Storages::new(slow, Arc::new(Recorder::new("file", "/f".as_ref(), &log)))
            .with_lvm_thin(Arc::new(Recorder::new("lvm", "/l".as_ref(), &log)));
        let (src, dst) = (Uuid::now_v7(), Uuid::now_v7());
        let raw = ImageFormat::Raw;

        let (from, to) = (lvm_pool(), dir_pool());
        let copy = storages.copy_volume(&from, src, raw, Some("t"), false, &to, dst, raw);
        let res = tokio::time::timeout(std::time::Duration::from_millis(300), copy).await;
        assert!(res.is_err(), "copy should still be running");
        for _ in 0..200 {
            if log
                .lock()
                .unwrap()
                .iter()
                .any(|c| c == "lvm.release_source")
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(
            taken(&log),
            [
                "lvm.volume_source",
                "file.create_volume",
                "lvm.release_source",
            ]
        );
    }

    /// 백엔드 사이 복사는 대상 백엔드가 새 볼륨이 0으로 읽힌다고 하지 않으면(0으로 채우지 않는 thin
    /// pool) `--target-is-zero`를 쓰지 않는다.
    #[tokio::test]
    async fn copy_between_backends_asks_the_target_whether_it_reads_zero() {
        let tools = tempfile::tempdir().unwrap();
        let log = Log::default();
        let lvm = Recorder {
            reads_zero: false,
            ..Recorder::new("lvm", "/l".as_ref(), &log)
        };
        let storages = Storages::new(
            fake_qemu_img(tools.path(), false),
            Arc::new(Recorder::new("file", "/f".as_ref(), &log)),
        )
        .with_lvm_thin(Arc::new(lvm));
        assert!(storages.target_reads_zero(&dir_pool()).await.unwrap());
        assert!(!storages.target_reads_zero(&lvm_pool()).await.unwrap());
        let (src, dst, raw) = (Uuid::now_v7(), Uuid::now_v7(), ImageFormat::Raw);
        let source = VolumeSource {
            key: None,
            path: format!("/f/{src}").into(),
            format: raw,
            snapshot: None,
            size_bytes: 1 << 20,
            rbd: None,
        };
        let target = storages.backend(&lvm_pool()).unwrap();
        storages
            .write_into(&source, false, 1 << 20, target, &lvm_pool(), dst, raw)
            .await
            .unwrap();
        let args = std::fs::read_to_string(tools.path().join("args")).unwrap();
        let (src_path, dst_path) = (format!("/f/{src}"), format!("/l/{dst}"));
        assert_eq!(
            args.lines().collect::<Vec<_>>(),
            [
                "convert", "-q", "-n", "-f", "raw", "-O", "raw", &src_path, &dst_path
            ]
        );
    }
}
