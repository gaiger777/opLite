//! 실제 qemu-img를 쓰는 스토리지 통합 테스트. `cargo test -p orbivisor-driver --features storage-it`
#![cfg(feature = "storage-it")]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use orbivisor_driver::{
    Capacity, DirStorage, DriverError, SourceFormat, Storage, Storages, VolumeInfo, VolumeSource,
};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::{PoolBackend, StoragePool, StoragePoolSpec};
use uuid::Uuid;

const MIB: u64 = 1 << 20;

/// `dir` 풀만 쓰므로 NFS 마운트 루트는 쓰이지 않는다.
const MNT: &str = "/nonexistent/opl-pools";

fn pool(dir: &Path) -> StoragePool {
    Resource::new(
        "local",
        StoragePoolSpec {
            backend: PoolBackend::Dir {
                path: dir.to_path_buf(),
            },
            nodes: vec![],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    )
}

fn volume_path(pool: &StoragePool, id: Uuid, format: ImageFormat) -> PathBuf {
    DirStorage::volume_path(pool, Path::new(MNT), id, format)
}

fn qemu_img(args: &[&str]) {
    let status = std::process::Command::new("qemu-img")
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "qemu-img {args:?} failed");
}

#[tokio::test]
async fn create_inspect_and_delete_volume() {
    let tmp = tempfile::tempdir().unwrap();
    let pool = pool(tmp.path());
    let storage = DirStorage::new("qemu-img", MNT);
    let id = Uuid::now_v7();

    let path = storage
        .create_volume(&pool, id, 64 * MIB, ImageFormat::Qcow2)
        .await
        .unwrap();
    assert_eq!(path, volume_path(&pool, id, ImageFormat::Qcow2));
    let info = storage
        .volume_info(&pool, id, ImageFormat::Qcow2)
        .await
        .unwrap();
    assert_eq!(info.virtual_bytes, 64 * MIB);
    assert!(
        info.allocated_bytes < 64 * MIB,
        "qcow2 should be thin: {info:?}"
    );

    let again = storage
        .create_volume(&pool, id, 64 * MIB, ImageFormat::Qcow2)
        .await;
    assert!(matches!(again, Err(DriverError::VolumeExists(_))));

    storage
        .delete_volume(&pool, id, ImageFormat::Qcow2)
        .await
        .unwrap();
    assert!(!path.exists());
    let gone = storage.volume_info(&pool, id, ImageFormat::Qcow2).await;
    assert!(matches!(gone, Err(DriverError::VolumeNotFound(_))));
}

#[tokio::test]
async fn imports_vmdk_preserving_contents() {
    let tmp = tempfile::tempdir().unwrap();
    let pool_dir = tmp.path().join("pool");
    std::fs::create_dir(&pool_dir).unwrap();
    let pool = pool(&pool_dir);

    // VMware에서 가져온 디스크를 흉내 낸다: 알려진 패턴의 raw → vmdk
    let pattern: Vec<u8> = (0..MIB as usize).map(|i| (i % 251) as u8).collect();
    let raw = tmp.path().join("src.raw");
    std::fs::write(&raw, &pattern).unwrap();
    let vmdk = tmp.path().join("src.vmdk");
    qemu_img(&[
        "convert",
        "-q",
        "-f",
        "raw",
        "-O",
        "vmdk",
        raw.to_str().unwrap(),
        vmdk.to_str().unwrap(),
    ]);

    let storage = DirStorage::new("qemu-img", MNT);
    let id = Uuid::now_v7();
    let path = storage
        .import_volume(&pool, id, &vmdk, SourceFormat::Vmdk, ImageFormat::Qcow2)
        .await
        .unwrap();

    let back = tmp.path().join("back.raw");
    qemu_img(&[
        "convert",
        "-q",
        "-f",
        "qcow2",
        "-O",
        "raw",
        path.to_str().unwrap(),
        back.to_str().unwrap(),
    ]);
    assert_eq!(std::fs::read(&back).unwrap(), pattern);
}

#[tokio::test]
async fn import_source_must_be_a_single_file() {
    let tmp = tempfile::tempdir().unwrap();
    let storage = DirStorage::new("qemu-img", MNT);
    let raw = tmp.path().join("disk.raw");
    std::fs::write(&raw, vec![0u8; MIB as usize]).unwrap();
    let vmdk = tmp.path().join("disk.vmdk");
    let raw_s = raw.to_str().unwrap();
    qemu_img(&[
        "convert",
        "-q",
        "-f",
        "raw",
        "-O",
        "vmdk",
        raw_s,
        vmdk.to_str().unwrap(),
    ]);
    storage
        .check_import_source(&vmdk, SourceFormat::Vmdk)
        .await
        .unwrap();
    storage
        .check_import_source(&raw, SourceFormat::Raw)
        .await
        .unwrap();

    // monolithicFlat 디스크립터는 호스트의 임의 파일을 extent로 가리킬 수 있다.
    let desc = tmp.path().join("desc.vmdk");
    std::fs::write(
        &desc,
        format!(
            "# Disk DescriptorFile\nversion=1\nCID=fffffffe\nparentCID=ffffffff\n\
             createType=\"monolithicFlat\"\n\nRW 2048 FLAT \"{raw_s}\" 0\n"
        ),
    )
    .unwrap();
    let err = storage
        .check_import_source(&desc, SourceFormat::Vmdk)
        .await
        .unwrap_err();
    assert!(
        matches!(err, DriverError::InvalidSpec(ref m) if m.contains("descriptor")),
        "{err:?}"
    );

    // backing file도 다른 파일이다.
    let overlay = tmp.path().join("overlay.qcow2");
    qemu_img(&[
        "create",
        "-q",
        "-f",
        "qcow2",
        "-b",
        raw_s,
        "-F",
        "raw",
        overlay.to_str().unwrap(),
    ]);
    let err = storage
        .check_import_source(&overlay, SourceFormat::Qcow2)
        .await
        .unwrap_err();
    assert!(matches!(err, DriverError::InvalidSpec(_)), "{err:?}");

    // qcow2 외부 데이터 파일도 마찬가지다.
    let external = tmp.path().join("external.qcow2");
    let data_file = format!("data_file={raw_s},data_file_raw=on");
    qemu_img(&[
        "create",
        "-q",
        "-f",
        "qcow2",
        "-o",
        &data_file,
        external.to_str().unwrap(),
        "1M",
    ]);
    let err = storage
        .check_import_source(&external, SourceFormat::Qcow2)
        .await
        .unwrap_err();
    assert!(matches!(err, DriverError::InvalidSpec(_)), "{err:?}");
}

#[tokio::test]
async fn failed_import_leaves_no_partial_volume() {
    let tmp = tempfile::tempdir().unwrap();
    let pool = pool(tmp.path());
    let storage = DirStorage::new("qemu-img", MNT);
    let id = Uuid::now_v7();

    let err = storage
        .import_volume(
            &pool,
            id,
            &tmp.path().join("missing.vmdk"),
            SourceFormat::Vmdk,
            ImageFormat::Qcow2,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, DriverError::ToolFailed { .. }), "{err:?}");
    assert!(!volume_path(&pool, id, ImageFormat::Qcow2).exists());
}

/// `qemu-io` 명령 하나를 실행하고 성공했는지 돌려준다. `read -P`는 패턴이 다르면 실패한다.
fn qemu_io(path: &Path, cmd: &str) -> bool {
    qemu_io_fmt(path, ImageFormat::Qcow2, cmd)
}

fn qemu_io_fmt(path: &Path, format: ImageFormat, cmd: &str) -> bool {
    let format = match format {
        ImageFormat::Qcow2 => "qcow2",
        ImageFormat::Raw => "raw",
    };
    std::process::Command::new("qemu-io")
        .args(["-f", format, "-c", cmd, path.to_str().unwrap()])
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// 암호화 볼륨을 문구 파일 `secret`으로 열어 `qemu-io` 명령 하나를 실행한다(계획 103).
fn qemu_io_keyed(path: &Path, format: ImageFormat, secret: &Path, cmd: &str) -> bool {
    let driver = match format {
        ImageFormat::Qcow2 => "driver=qcow2,encrypt.key-secret=s0",
        ImageFormat::Raw => "driver=luks,key-secret=s0",
    };
    std::process::Command::new("qemu-io")
        .args([
            "--object",
            &format!("secret,id=s0,file={},format=raw", secret.display()),
            "--image-opts",
            &format!("{driver},file.filename={}", path.display()),
            "-c",
            cmd,
        ])
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// 계획 103 §4: 암호화 qcow2(내장 LUKS)·raw(LUKS 형식)를 만들면 문구로 열어 쓰고 읽을 수 있고, 파일에는 쓴 평문이 없다.
/// 문구 없이는 열리지 않는다. 평문 볼륨은 같은 쓰기가 파일에 그대로 보인다(대조).
#[tokio::test]
async fn encrypted_volumes_keep_no_plaintext_on_disk() {
    use orbivisor_types::disk_key::{Dek, DiskSecret};
    let tmp = tempfile::tempdir().unwrap();
    let pool = pool(tmp.path());
    let storage = DirStorage::new("qemu-img", MNT);
    let key = DiskSecret::from(&Dek::generate());
    let secret = tmp.path().join("pass");
    std::fs::write(&secret, key.expose()).unwrap();
    // 0x5a = 'Z'
    let marker = [b'Z'; 64];
    let holds_marker = |p: &Path| std::fs::read(p).unwrap().windows(64).any(|w| w == marker);
    for format in [ImageFormat::Qcow2, ImageFormat::Raw] {
        let id = Uuid::now_v7();
        let path = storage
            .create_encrypted_volume(&pool, id, 16 * MIB, format, &key)
            .await
            .unwrap();
        assert!(qemu_io_keyed(&path, format, &secret, "write -P 0x5a 1M 1M"));
        assert!(qemu_io_keyed(&path, format, &secret, "read -P 0x5a 1M 1M"));
        // 가상 크기 끝까지 쓸 수 있다(raw는 파일이 머리만큼 더 크다).
        assert!(qemu_io_keyed(
            &path,
            format,
            &secret,
            "write -P 0x01 15M 1M"
        ));
        assert!(!holds_marker(&path), "{format:?} volume holds plaintext");
        assert!(!qemu_io_fmt(&path, format, "read -P 0x5a 1M 1M"));
        let again = storage
            .create_encrypted_volume(&pool, id, 16 * MIB, format, &key)
            .await;
        assert!(matches!(again, Err(DriverError::VolumeExists(_))));
    }
    let plain = storage
        .create_volume(&pool, Uuid::now_v7(), 16 * MIB, ImageFormat::Raw)
        .await
        .unwrap();
    assert!(qemu_io_fmt(&plain, ImageFormat::Raw, "write -P 0x5a 1M 1M"));
    assert!(holds_marker(&plain));
}

#[tokio::test]
async fn snapshot_revert_restores_contents_and_delete_is_idempotent() {
    let tmp = tempfile::tempdir().unwrap();
    // 경로의 쉼표는 `--image-opts` 옵션 문자열에서 `,,`로 써야 한다.
    let dir = tmp.path().join("a,b");
    std::fs::create_dir(&dir).unwrap();
    let pool = pool(&dir);
    let storage = DirStorage::new("qemu-img", MNT);
    let id = Uuid::now_v7();
    let qcow2 = ImageFormat::Qcow2;
    let path = storage
        .create_volume(&pool, id, 64 * MIB, qcow2)
        .await
        .unwrap();
    assert!(storage.supports_snapshots(&pool, qcow2));
    assert!(!storage.supports_snapshots(&pool, ImageFormat::Raw));

    assert!(qemu_io(&path, "write -P 0xab 0 64k"));
    let tag = Uuid::now_v7().to_string();
    storage
        .snapshot_create(&pool, id, qcow2, &tag)
        .await
        .unwrap();
    assert_eq!(
        storage.snapshot_tags(&pool, id, qcow2).await.unwrap(),
        vec![tag.clone()]
    );
    // 같은 태그를 또 만들지 않는다(qemu-img는 이름이 겹치는 스냅샷을 허용한다).
    let dup = storage.snapshot_create(&pool, id, qcow2, &tag).await;
    assert!(matches!(dup, Err(DriverError::InvalidSpec(_))), "{dup:?}");

    assert!(qemu_io(&path, "write -P 0xcd 0 64k"));
    storage
        .snapshot_revert(&pool, id, qcow2, &tag)
        .await
        .unwrap();
    assert!(qemu_io(&path, "read -P 0xab 0 64k"));

    let missing = Uuid::now_v7().to_string();
    let err = storage
        .snapshot_revert(&pool, id, qcow2, &missing)
        .await
        .unwrap_err();
    assert!(matches!(err, DriverError::ToolFailed { .. }), "{err:?}");

    storage
        .snapshot_delete(&pool, id, qcow2, &tag)
        .await
        .unwrap();
    assert!(
        storage
            .snapshot_tags(&pool, id, qcow2)
            .await
            .unwrap()
            .is_empty()
    );
    // 태그가 이미 없어도 성공한다(다시 시도해도 된다).
    storage
        .snapshot_delete(&pool, id, qcow2, &tag)
        .await
        .unwrap();
    // 스냅샷을 지워도 현재 내용은 그대로다.
    assert!(qemu_io(&path, "read -P 0xab 0 64k"));
}

#[tokio::test]
async fn resize_grows_volume_with_snapshots() {
    let tmp = tempfile::tempdir().unwrap();
    let pool = pool(tmp.path());
    let storage = DirStorage::new("qemu-img", MNT);

    for format in [ImageFormat::Qcow2, ImageFormat::Raw] {
        let id = Uuid::now_v7();
        storage
            .create_volume(&pool, id, 64 * MIB, format)
            .await
            .unwrap();
        if format == ImageFormat::Qcow2 {
            // 내부 스냅샷이 있어도 크기를 늘릴 수 있다.
            storage
                .snapshot_create(&pool, id, format, "s")
                .await
                .unwrap();
        }
        storage
            .resize_volume(&pool, id, format, 128 * MIB)
            .await
            .unwrap();
        let info = storage.volume_info(&pool, id, format).await.unwrap();
        assert_eq!(info.virtual_bytes, 128 * MIB, "{format:?}");

        // 줄이기는 하지 않는다.
        let err = storage
            .resize_volume(&pool, id, format, 32 * MIB)
            .await
            .unwrap_err();
        assert!(matches!(err, DriverError::ToolFailed { .. }), "{err:?}");
        let info = storage.volume_info(&pool, id, format).await.unwrap();
        assert_eq!(info.virtual_bytes, 128 * MIB, "{format:?}");
    }
}

#[tokio::test]
async fn copy_volume_copies_snapshot_or_current_contents() {
    let tmp = tempfile::tempdir().unwrap();
    // 다른 풀로 복사한다. 경로의 쉼표는 옵션 문자열에서 `,,`로 써야 한다.
    let (src_dir, dst_dir) = (tmp.path().join("src"), tmp.path().join("d,st"));
    std::fs::create_dir(&src_dir).unwrap();
    std::fs::create_dir(&dst_dir).unwrap();
    let (src_pool, dst_pool) = (pool(&src_dir), pool(&dst_dir));
    let storage = DirStorage::new("qemu-img", MNT);
    let qcow2 = ImageFormat::Qcow2;

    let src = Uuid::now_v7();
    let src_path = storage
        .create_volume(&src_pool, src, 64 * MIB, qcow2)
        .await
        .unwrap();
    assert!(qemu_io(&src_path, "write -P 0xab 0 64k"));
    let tag = Uuid::now_v7().to_string();
    storage
        .snapshot_create(&src_pool, src, qcow2, &tag)
        .await
        .unwrap();
    assert!(qemu_io(&src_path, "write -P 0xcd 0 64k"));

    // 스냅샷 때의 내용. -U(실행 중인 VM의 스냅샷에서 복사할 때)도 받아들인다.
    for force_share in [false, true] {
        let dst = Uuid::now_v7();
        storage
            .copy_volume(
                &src_pool,
                src,
                qcow2,
                Some(&tag),
                force_share,
                &dst_pool,
                dst,
                qcow2,
            )
            .await
            .unwrap();
        let dst_path = volume_path(&dst_pool, dst, qcow2);
        assert!(qemu_io(&dst_path, "read -P 0xab 0 64k"), "{force_share}");
        let info = storage.volume_info(&dst_pool, dst, qcow2).await.unwrap();
        assert_eq!(info.virtual_bytes, 64 * MIB);
        // 사본에는 스냅샷이 따라오지 않는다.
        assert!(
            storage
                .snapshot_tags(&dst_pool, dst, qcow2)
                .await
                .unwrap()
                .is_empty()
        );
    }

    // 태그가 없으면 지금 내용
    let now = Uuid::now_v7();
    storage
        .copy_volume(&src_pool, src, qcow2, None, false, &dst_pool, now, qcow2)
        .await
        .unwrap();
    assert!(qemu_io(
        &volume_path(&dst_pool, now, qcow2),
        "read -P 0xcd 0 64k"
    ));
    // 대상이 있으면 덮어쓰지 않는다.
    let err = storage
        .copy_volume(&src_pool, src, qcow2, None, false, &dst_pool, now, qcow2)
        .await
        .unwrap_err();
    assert!(matches!(err, DriverError::VolumeExists(_)), "{err:?}");

    // 없는 태그는 실패하고 파일을 남기지 않는다.
    let missing = Uuid::now_v7();
    let err = storage
        .copy_volume(
            &src_pool,
            src,
            qcow2,
            Some("gone"),
            false,
            &dst_pool,
            missing,
            qcow2,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, DriverError::ToolFailed { .. }), "{err:?}");
    assert_eq!(std::fs::read_dir(&dst_dir).unwrap().count(), 3);
    assert!(!volume_path(&dst_pool, missing, qcow2).exists());

    // raw도 같은 형식으로 복사한다.
    let raw = ImageFormat::Raw;
    let src_raw = Uuid::now_v7();
    let src_raw_path = storage
        .create_volume(&src_pool, src_raw, 64 * MIB, raw)
        .await
        .unwrap();
    assert!(qemu_io_fmt(&src_raw_path, raw, "write -P 0x5a 0 64k"));
    let dst_raw = Uuid::now_v7();
    storage
        .copy_volume(
            &src_pool, src_raw, raw, None, false, &dst_pool, dst_raw, raw,
        )
        .await
        .unwrap();
    let dst_raw_path = volume_path(&dst_pool, dst_raw, raw);
    assert!(qemu_io_fmt(&dst_raw_path, raw, "read -P 0x5a 0 64k"));
    let info = storage.volume_info(&dst_pool, dst_raw, raw).await.unwrap();
    assert_eq!(info.virtual_bytes, 64 * MIB);
}

/// 다른 백엔드 대신 쓰는 저장소: 어떤 풀이 와도 디렉터리 풀 `dir`의 파일로 다룬다.
struct InDir {
    storage: DirStorage,
    dir: StoragePool,
}

#[async_trait]
impl Storage for InDir {
    async fn create_volume(
        &self,
        _: &StoragePool,
        id: Uuid,
        size_bytes: u64,
        format: ImageFormat,
    ) -> Result<PathBuf, DriverError> {
        self.storage
            .create_volume(&self.dir, id, size_bytes, format)
            .await
    }
    async fn import_volume(
        &self,
        _: &StoragePool,
        id: Uuid,
        src: &Path,
        src_format: SourceFormat,
        format: ImageFormat,
    ) -> Result<PathBuf, DriverError> {
        self.storage
            .import_volume(&self.dir, id, src, src_format, format)
            .await
    }
    async fn check_import_source(
        &self,
        src: &Path,
        src_format: SourceFormat,
    ) -> Result<(), DriverError> {
        self.storage.check_import_source(src, src_format).await
    }
    async fn delete_volume(
        &self,
        _: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<(), DriverError> {
        self.storage.delete_volume(&self.dir, id, format).await
    }
    async fn activate_volume(
        &self,
        _: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<(), DriverError> {
        self.storage.activate_volume(&self.dir, id, format).await
    }
    async fn volume_info(
        &self,
        _: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<VolumeInfo, DriverError> {
        self.storage.volume_info(&self.dir, id, format).await
    }
    async fn capacity(&self, _: &StoragePool) -> Result<Capacity, DriverError> {
        self.storage.capacity(&self.dir).await
    }
    fn supports_snapshots(&self, _: &StoragePool, format: ImageFormat) -> bool {
        self.storage.supports_snapshots(&self.dir, format)
    }
    async fn snapshot_create(
        &self,
        _: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        tag: &str,
    ) -> Result<(), DriverError> {
        self.storage
            .snapshot_create(&self.dir, id, format, tag)
            .await
    }
    async fn snapshot_revert(
        &self,
        _: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        tag: &str,
    ) -> Result<(), DriverError> {
        self.storage
            .snapshot_revert(&self.dir, id, format, tag)
            .await
    }
    async fn snapshot_delete(
        &self,
        _: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        tag: &str,
    ) -> Result<(), DriverError> {
        self.storage
            .snapshot_delete(&self.dir, id, format, tag)
            .await
    }
    async fn snapshot_tags(
        &self,
        _: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<Vec<String>, DriverError> {
        self.storage.snapshot_tags(&self.dir, id, format).await
    }
    async fn resize_volume(
        &self,
        _: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        size_bytes: u64,
    ) -> Result<(), DriverError> {
        self.storage
            .resize_volume(&self.dir, id, format, size_bytes)
            .await
    }
    async fn volume_source(
        &self,
        _: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        tag: Option<&str>,
    ) -> Result<VolumeSource, DriverError> {
        self.storage.volume_source(&self.dir, id, format, tag).await
    }
    async fn release_source(
        &self,
        _: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        tag: Option<&str>,
    ) -> Result<(), DriverError> {
        self.storage
            .release_source(&self.dir, id, format, tag)
            .await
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
        unreachable!("copies between backends go through Storages")
    }
}

/// 백엔드가 다른 풀 사이 복사는 대상에 만든 볼륨에 `qemu-img convert -n`으로 써 넣는다.
/// 같은 백엔드 사이 복사는 그 저장소가 그대로 한다.
#[tokio::test]
async fn storages_copy_between_backends() {
    let tmp = tempfile::tempdir().unwrap();
    let (src_dir, other_dir) = (tmp.path().join("src"), tmp.path().join("other"));
    std::fs::create_dir(&src_dir).unwrap();
    std::fs::create_dir(&other_dir).unwrap();
    let src_pool = pool(&src_dir);
    let other = InDir {
        storage: DirStorage::new("qemu-img", MNT),
        dir: pool(&other_dir),
    };
    let other_pool = Resource::new(
        "lvm",
        StoragePoolSpec {
            backend: PoolBackend::LvmThin {
                vg: "vg0".into(),
                thinpool: "tp".into(),
            },
            nodes: vec![],
            shared: false,
            backups: false,
            folder: None,
            backup_lock_days: None,
            wipe_on_delete: Default::default(),
        },
    );
    let storages = Storages::new("qemu-img", Arc::new(DirStorage::new("qemu-img", MNT)))
        .with_lvm_thin(Arc::new(other));
    let other_path = |id, format| volume_path(&pool(&other_dir), id, format);
    let qcow2 = ImageFormat::Qcow2;

    let src = Uuid::now_v7();
    let src_path = storages
        .create_volume(&src_pool, src, 64 * MIB, qcow2)
        .await
        .unwrap();
    assert!(qemu_io(&src_path, "write -P 0xab 0 64k"));
    storages
        .snapshot_create(&src_pool, src, qcow2, "s1")
        .await
        .unwrap();
    assert!(qemu_io(&src_path, "write -P 0xcd 0 64k"));

    // 스냅샷 때의 내용을 다른 백엔드로
    let dst = Uuid::now_v7();
    storages
        .copy_volume(
            &src_pool,
            src,
            qcow2,
            Some("s1"),
            true,
            &other_pool,
            dst,
            qcow2,
        )
        .await
        .unwrap();
    assert!(qemu_io(&other_path(dst, qcow2), "read -P 0xab 0 64k"));
    let info = storages.volume_info(&other_pool, dst, qcow2).await.unwrap();
    assert_eq!(info.virtual_bytes, 64 * MIB);

    // 다시 돌아오는 방향, 지금 내용
    let back = Uuid::now_v7();
    storages
        .copy_volume(&other_pool, dst, qcow2, None, false, &src_pool, back, qcow2)
        .await
        .unwrap();
    assert!(qemu_io(
        &volume_path(&src_pool, back, qcow2),
        "read -P 0xab 0 64k"
    ));

    // 없는 태그는 실패하고 만든 볼륨을 지운다.
    let missing = Uuid::now_v7();
    let err = storages
        .copy_volume(
            &src_pool,
            src,
            qcow2,
            Some("gone"),
            false,
            &other_pool,
            missing,
            qcow2,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, DriverError::ToolFailed { .. }), "{err:?}");
    assert!(!other_path(missing, qcow2).exists());

    // 같은 백엔드 사이(디렉터리 풀끼리)는 파일 저장소의 복사다.
    let same = Uuid::now_v7();
    storages
        .copy_volume(&src_pool, src, qcow2, None, false, &src_pool, same, qcow2)
        .await
        .unwrap();
    assert!(qemu_io(
        &volume_path(&src_pool, same, qcow2),
        "read -P 0xcd 0 64k"
    ));
}

/// `qemu-img info`의 JSON
fn image_info(path: &Path) -> serde_json::Value {
    let out = std::process::Command::new("qemu-img")
        .args(["info", "--output=json", path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

/// VM 내보내기(계획 72): qcow2·raw 볼륨을 streamOptimized VMDK로 쓴다. 쓴 파일은 `qemu-img`가 VMDK(streamOptimized)로
/// 읽고 원본과 같은 크기·내용이며, 디스크립터에 어댑터·하드웨어 버전이 적힌다.
#[tokio::test]
async fn export_vmdk_writes_stream_optimized_vmdk() {
    let tmp = tempfile::tempdir().unwrap();
    let (src_dir, out) = (tmp.path().join("src"), tmp.path().join("out"));
    std::fs::create_dir(&src_dir).unwrap();
    std::fs::create_dir(&out).unwrap();
    let src_pool = pool(&src_dir);
    let storages = Storages::new("qemu-img", Arc::new(DirStorage::new("qemu-img", MNT)));
    for (i, format) in [ImageFormat::Qcow2, ImageFormat::Raw]
        .into_iter()
        .enumerate()
    {
        let id = Uuid::now_v7();
        let path = storages
            .create_volume(&src_pool, id, 16 * MIB, format)
            .await
            .unwrap();
        assert!(qemu_io_fmt(&path, format, "write -P 0x6b 1M 128k"));
        let source = storages
            .volume_source(&src_pool, id, format, None)
            .await
            .unwrap();
        let dest = out.join(format!("web-disk{i}.vmdk"));
        storages.export_vmdk(&source, &dest, 19).await.unwrap();
        let info = image_info(&dest);
        assert_eq!(info["format"], "vmdk", "{info}");
        assert_eq!(info["virtual-size"], 16 * MIB);
        assert_eq!(
            info["format-specific"]["data"]["create-type"], "streamOptimized",
            "{info}"
        );
        // qemu-io는 VMDK를 형식 이름으로 연다.
        let read = std::process::Command::new("qemu-io")
            .args([
                "-f",
                "vmdk",
                "-c",
                "read -P 0x6b 1M 128k",
                dest.to_str().unwrap(),
            ])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(read.success());
        let head = std::fs::read(&dest).unwrap();
        let text = String::from_utf8_lossy(&head[..head.len().min(64 << 10)]).into_owned();
        assert!(text.contains("ddb.adapterType = \"lsilogic\""), "{text}");
        assert!(text.contains("ddb.virtualHWVersion = \"19\""), "{text}");
    }
    let mut files: Vec<String> = std::fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(files, ["web-disk0.vmdk", "web-disk1.vmdk"]);
}

/// 백업 내보내기: qcow2 볼륨의 스냅샷(실행 중인 VM처럼 `-U`)과 raw 볼륨의 지금 내용을 압축 qcow2
/// 파일로 쓴다. 내보낸 파일은 스냅샷 없는 qcow2이고 원본의 크기와 내용을 갖는다.
#[tokio::test]
async fn export_volume_writes_compressed_qcow2_of_snapshot_or_current_contents() {
    let tmp = tempfile::tempdir().unwrap();
    let (src_dir, out) = (tmp.path().join("src"), tmp.path().join("out"));
    std::fs::create_dir(&src_dir).unwrap();
    std::fs::create_dir(&out).unwrap();
    let src_pool = pool(&src_dir);
    let storages = Storages::new("qemu-img", Arc::new(DirStorage::new("qemu-img", MNT)));
    let (qcow2, raw) = (ImageFormat::Qcow2, ImageFormat::Raw);

    let src = Uuid::now_v7();
    let src_path = storages
        .create_volume(&src_pool, src, 64 * MIB, qcow2)
        .await
        .unwrap();
    assert!(qemu_io(&src_path, "write -P 0xab 0 1M"));
    let tag = Uuid::now_v7().simple().to_string();
    storages
        .snapshot_create(&src_pool, src, qcow2, &tag)
        .await
        .unwrap();
    assert_eq!(
        storages.snapshot_tags(&src_pool, src, qcow2).await.unwrap(),
        vec![tag.clone()]
    );
    assert!(qemu_io(&src_path, "write -P 0xcd 0 1M"));

    let source = storages
        .volume_source(&src_pool, src, qcow2, Some(&tag))
        .await
        .unwrap();
    let dest = out.join("disk0.qcow2");
    storages.export_volume(&source, true, &dest).await.unwrap();
    storages
        .release_source(&src_pool, src, qcow2, Some(&tag))
        .await
        .unwrap();
    assert!(qemu_io(&dest, "read -P 0xab 0 1M"));
    let info = image_info(&dest);
    assert_eq!(info["format"], "qcow2");
    assert_eq!(info["virtual-size"], 64 * MIB);
    assert!(info.get("snapshots").is_none(), "{info}");
    // 압축했으므로 같은 바이트로 채운 1 MiB보다 작다.
    assert!(std::fs::metadata(&dest).unwrap().len() < MIB);
    // 원본의 태그는 그대로다.
    assert_eq!(
        storages.snapshot_tags(&src_pool, src, qcow2).await.unwrap(),
        vec![tag.clone()]
    );

    let src_raw = Uuid::now_v7();
    let raw_path = storages
        .create_volume(&src_pool, src_raw, 32 * MIB, raw)
        .await
        .unwrap();
    assert!(qemu_io_fmt(&raw_path, raw, "write -P 0x5a 0 64k"));
    let source = storages
        .volume_source(&src_pool, src_raw, raw, None)
        .await
        .unwrap();
    let dest1 = out.join("disk1.qcow2");
    storages
        .export_volume(&source, false, &dest1)
        .await
        .unwrap();
    assert!(qemu_io(&dest1, "read -P 0x5a 0 64k"));
    assert_eq!(image_info(&dest1)["virtual-size"], 32 * MIB);

    // 없는 태그면 실패하고 `.part`를 남기지 않는다.
    let gone = storages
        .volume_source(&src_pool, src, qcow2, Some("gone"))
        .await
        .unwrap();
    let err = storages
        .export_volume(&gone, true, &out.join("disk2.qcow2"))
        .await
        .unwrap_err();
    assert!(matches!(err, DriverError::ToolFailed { .. }), "{err:?}");
    let mut files: Vec<String> = std::fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(files, ["disk0.qcow2", "disk1.qcow2"]);
}

/// qcow2 이미지의 dirty bitmap (이름, 플래그)
fn bitmaps(path: &Path) -> Vec<(String, Vec<String>)> {
    let info = image_info(path);
    info["format-specific"]["data"]["bitmaps"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|b| {
            let flags = b["flags"].as_array().unwrap().iter();
            let flags = flags.map(|f| f.as_str().unwrap().to_string()).collect();
            (b["name"].as_str().unwrap().to_string(), flags)
        })
        .collect()
}

/// 꺼진 qcow2 볼륨의 증분 백업 비트맵: 백업 비트맵을 하나만 남기고(복제 비트맵과 다른 비트맵은 그대로), 지울
/// 수 있다(지우기는 `opl-` 비트맵을 모두).
/// raw 볼륨은 할 일이 없다.
#[tokio::test]
async fn backup_bitmaps_of_stopped_volumes() {
    let tmp = tempfile::tempdir().unwrap();
    let pool = pool(tmp.path());
    let storages = Storages::new("qemu-img", Arc::new(DirStorage::new("qemu-img", MNT)));
    let (qcow2, raw) = (ImageFormat::Qcow2, ImageFormat::Raw);
    let id = Uuid::now_v7();
    let path = storages
        .create_volume(&pool, id, 64 * MIB, qcow2)
        .await
        .unwrap();
    qemu_img(&["bitmap", "--add", path.to_str().unwrap(), "user"]);
    // 복제 비트맵은 백업 비트맵이 아니다(꺼진 동안의 쓰기를 복제도 따라간다).
    let repl = orbivisor_types::replication::replica_bitmap(Uuid::now_v7(), Uuid::now_v7());
    qemu_img(&["bitmap", "--add", path.to_str().unwrap(), &repl]);
    let (a, b) = (
        orbivisor_types::backup::bitmap_name(Uuid::now_v7()),
        orbivisor_types::backup::bitmap_name(Uuid::now_v7()),
    );

    storages
        .set_backup_bitmap(&pool, id, qcow2, &a)
        .await
        .unwrap();
    storages
        .set_backup_bitmap(&pool, id, qcow2, &b)
        .await
        .unwrap();
    // 다시 해도(같은 이름) 하나다.
    storages
        .set_backup_bitmap(&pool, id, qcow2, &b)
        .await
        .unwrap();
    let auto = vec!["auto".to_string()];
    assert_eq!(
        bitmaps(&path),
        [
            ("user".to_string(), auto.clone()),
            (repl.clone(), auto.clone()),
            (b.clone(), auto)
        ]
    );

    // 지운 뒤에는 스냅샷으로 되돌릴 수 있다(비트맵이 있으면 qemu-img가 거절한다, QEMU 11에서 확인).
    let tag = Uuid::now_v7().to_string();
    storages
        .snapshot_create(&pool, id, qcow2, &tag)
        .await
        .unwrap();
    qemu_img(&["bitmap", "--remove", path.to_str().unwrap(), "user"]);
    // 되돌리기 전 지우기는 복제 비트맵도 덮는다(되돌린 디스크는 복제도 다음이 전체다).
    storages
        .drop_backup_bitmaps(&pool, id, qcow2)
        .await
        .unwrap();
    assert!(bitmaps(&path).is_empty());
    storages
        .snapshot_revert(&pool, id, qcow2, &tag)
        .await
        .unwrap();
    // 없어도 성공한다.
    storages
        .drop_backup_bitmaps(&pool, id, qcow2)
        .await
        .unwrap();

    let raw_id = Uuid::now_v7();
    storages
        .create_volume(&pool, raw_id, MIB, raw)
        .await
        .unwrap();
    storages
        .set_backup_bitmap(&pool, raw_id, raw, "opl-a")
        .await
        .unwrap();
    storages
        .drop_backup_bitmaps(&pool, raw_id, raw)
        .await
        .unwrap();
    let missing = storages
        .set_backup_bitmap(&pool, Uuid::now_v7(), qcow2, "opl-a")
        .await;
    assert!(
        matches!(missing, Err(DriverError::VolumeNotFound(_))),
        "{missing:?}"
    );
}

/// 두 이미지의 내용이 같은지(`qemu-img compare`, 형식은 추측)
fn same_contents(a: &Path, b: &Path) -> bool {
    std::process::Command::new("qemu-img")
        .args(["compare", "-q", a.to_str().unwrap(), b.to_str().unwrap()])
        .status()
        .unwrap()
        .success()
}

/// 증분 백업 체인 가져오기: 전체 백업과 바뀐 블록만 담은 backing 없는 qcow2를 체인으로 열어 원본과
/// 같은 새 볼륨(qcow2, raw)을 만든다. 증분 파일만으로는 원본이 아니다.
#[tokio::test]
async fn imports_a_backup_chain() {
    let tmp = tempfile::tempdir().unwrap();
    let (src_dir, out, dst_dir) = (
        tmp.path().join("src"),
        tmp.path().join("out"),
        tmp.path().join("dst"),
    );
    for dir in [&src_dir, &out, &dst_dir] {
        std::fs::create_dir(dir).unwrap();
    }
    let (src_pool, dst_pool) = (pool(&src_dir), pool(&dst_dir));
    let storages = Storages::new("qemu-img", Arc::new(DirStorage::new("qemu-img", MNT)));
    let (qcow2, raw) = (ImageFormat::Qcow2, ImageFormat::Raw);

    let src = Uuid::now_v7();
    let src_path = storages
        .create_volume(&src_pool, src, 64 * MIB, qcow2)
        .await
        .unwrap();
    assert!(qemu_io(&src_path, "write -P 0xab 0 1M"));
    let source = storages
        .volume_source(&src_pool, src, qcow2, None)
        .await
        .unwrap();
    let full = out.join("full.qcow2");
    storages.export_volume(&source, false, &full).await.unwrap();

    // 바뀐 블록을 원본과 빈 증분 파일에 같이 쓴다(QEMU의 증분 백업처럼).
    let incr = out.join("incr.qcow2");
    storages
        .create_backup_target(&incr, 64 * MIB)
        .await
        .unwrap();
    let info = image_info(&incr);
    assert_eq!(info["format"], "qcow2");
    assert_eq!(info["virtual-size"], 64 * MIB);
    for cmd in ["write -P 0xcd 512k 64k", "write -P 0xef 32M 64k"] {
        assert!(qemu_io(&src_path, cmd));
        assert!(qemu_io(&incr, cmd));
    }
    for file in [&full, &incr] {
        storages
            .check_import_source(file, SourceFormat::Qcow2)
            .await
            .unwrap();
    }

    let chain = [incr.clone(), full.clone()];
    for format in [qcow2, raw] {
        let id = Uuid::now_v7();
        let path = storages
            .import_chain(&dst_pool, id, &chain, format)
            .await
            .unwrap();
        assert_eq!(path, volume_path(&dst_pool, id, format));
        assert!(same_contents(&path, &src_path));
    }
    assert!(!same_contents(&incr, &src_path));
    assert!(!same_contents(&full, &src_path));

    // 체인의 파일이 없으면 실패하고 볼륨을 남기지 않는다.
    let id = Uuid::now_v7();
    let broken = [incr.clone(), out.join("gone.qcow2")];
    let err = storages
        .import_chain(&dst_pool, id, &broken, qcow2)
        .await
        .unwrap_err();
    assert!(matches!(err, DriverError::ToolFailed { .. }), "{err:?}");
    assert!(!volume_path(&dst_pool, id, qcow2).exists());
}

/// 복제본 겹층: dir 풀의 qcow2·raw 볼륨을 backing으로 둔 겹층에 쓴 것만 합치면 볼륨에 들어가고 겹층은 지워진다.
/// 다시 합쳐도(겹층 없음) 같다. 겹층을 버리면 볼륨은 그대로다.
#[tokio::test]
async fn replica_overlays_commit_into_the_volume() {
    let tmp = tempfile::tempdir().unwrap();
    let pool = pool(tmp.path());
    let storages = Storages::new("qemu-img", Arc::new(DirStorage::new("qemu-img", MNT)));
    for format in [ImageFormat::Qcow2, ImageFormat::Raw] {
        let id = Uuid::now_v7();
        let path = storages
            .create_volume(&pool, id, 4 * MIB, format)
            .await
            .unwrap();
        assert!(qemu_io_fmt(&path, format, "write -P 0x11 0 4M"));
        let overlay = tmp.path().join(format!("{id}-overlay.qcow2"));
        storages
            .create_overlay(&pool, id, format, &overlay)
            .await
            .unwrap();
        assert!(qemu_io(&overlay, "write -P 0x22 1M 64k"));
        // 겹층을 통해 읽으면 볼륨 위에 바뀐 것이다. 볼륨은 아직 그대로다.
        assert!(qemu_io(&overlay, "read -P 0x11 0 1M"));
        assert!(qemu_io_fmt(&path, format, "read -P 0x11 1M 64k"));
        storages
            .commit_overlay(&pool, id, format, &overlay)
            .await
            .unwrap();
        assert!(!overlay.exists());
        assert!(qemu_io_fmt(&path, format, "read -P 0x22 1M 64k"));
        assert!(qemu_io_fmt(&path, format, "read -P 0x11 0 1M"));
        storages
            .commit_overlay(&pool, id, format, &overlay)
            .await
            .unwrap();

        // 버린 겹층(끝나지 않은 회차)은 볼륨에 닿지 않는다.
        storages
            .create_overlay(&pool, id, format, &overlay)
            .await
            .unwrap();
        assert!(qemu_io(&overlay, "write -P 0x33 0 64k"));
        std::fs::remove_file(&overlay).unwrap();
        assert!(qemu_io_fmt(&path, format, "read -P 0x11 0 64k"));
    }
}

/// 연결 복제(파일 풀): 기반(raw·qcow2)을 상대 경로 backing으로 둔 qcow2 겹층이다. 복제는 기반의 내용을 읽고, 복제에
/// 써도 기반 파일은 바이트까지 그대로다. 풀 디렉터리를 다른 이름으로 옮겨도(노드마다 다른 NFS 마운트 지점) 열린다.
/// 전체 복사·내보내기는 backing 없는 전체 데이터다. 평탄화(`rebase`) 뒤에는 기반을 지워도 내용이 같고, 다시 해도
/// 된다. 내부 스냅샷이 있는 복제는 평탄화하지 않는다.
#[tokio::test]
async fn linked_clones_share_the_base_through_a_relative_backing_path() {
    for base_format in [ImageFormat::Raw, ImageFormat::Qcow2] {
        let tmp = tempfile::tempdir().unwrap();
        let first = tmp.path().join("a");
        std::fs::create_dir(&first).unwrap();
        let pool_a = pool(&first);
        let storage = DirStorage::new("qemu-img", MNT);
        let (base, clone) = (Uuid::now_v7(), Uuid::now_v7());
        let base_path = storage
            .create_volume(&pool_a, base, 16 * MIB, base_format)
            .await
            .unwrap();
        assert!(qemu_io_fmt(&base_path, base_format, "write -P 0x5a 0 1M"));
        let base_bytes = std::fs::read(&base_path).unwrap();

        let (path, format) = storage
            .link_clone(&pool_a, base, base_format, clone)
            .await
            .unwrap();
        assert_eq!(path, volume_path(&pool_a, clone, ImageFormat::Qcow2));
        assert_eq!(format, ImageFormat::Qcow2);
        let info = image_info(&path);
        let backing = format!(
            "{base}.{}",
            if base_format == ImageFormat::Raw {
                "raw"
            } else {
                "qcow2"
            }
        );
        assert_eq!(info["backing-filename"], backing.as_str(), "{info}");
        assert_eq!(info["virtual-size"], 16 * MIB, "{info}");
        // 만드는 동안의 임시 파일은 남지 않는다.
        let mut names: Vec<String> = std::fs::read_dir(&first)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        let mut want = vec![backing.clone(), format!("{clone}.qcow2")];
        want.sort();
        assert_eq!(names, want);
        let err = storage
            .link_clone(&pool_a, base, base_format, clone)
            .await
            .unwrap_err();
        assert!(
            matches!(err, DriverError::VolumeExists(v) if v == clone),
            "{err:?}"
        );

        assert!(qemu_io(&path, "read -P 0x5a 0 1M"));
        assert!(qemu_io(&path, "write -P 0x77 1M 1M"));
        assert_eq!(std::fs::read(&base_path).unwrap(), base_bytes);

        // 풀 디렉터리를 옮겨도 상대 backing으로 열린다.
        let second = tmp.path().join("b");
        std::fs::rename(&first, &second).unwrap();
        let pool_b = pool(&second);
        let path = volume_path(&pool_b, clone, ImageFormat::Qcow2);
        assert!(qemu_io(&path, "read -P 0x5a 0 1M"));
        assert!(qemu_io(&path, "read -P 0x77 1M 1M"));
        let info = storage
            .volume_info(&pool_b, clone, ImageFormat::Qcow2)
            .await
            .unwrap();
        assert_eq!(info.virtual_bytes, 16 * MIB);

        // 전체 복사와 내보내기는 기반 없이 같은 내용이다.
        let copy = Uuid::now_v7();
        storage
            .copy_volume(
                &pool_b,
                clone,
                ImageFormat::Qcow2,
                None,
                false,
                &pool_b,
                copy,
                ImageFormat::Qcow2,
            )
            .await
            .unwrap();
        let copy_path = volume_path(&pool_b, copy, ImageFormat::Qcow2);
        assert!(image_info(&copy_path).get("backing-filename").is_none());
        assert!(same_contents(&copy_path, &path));
        let src = storage
            .volume_source(&pool_b, clone, ImageFormat::Qcow2, None)
            .await
            .unwrap();
        let exported = tmp.path().join("export.qcow2");
        storage.export_volume(&src, false, &exported).await.unwrap();
        assert!(image_info(&exported).get("backing-filename").is_none());
        assert!(same_contents(&exported, &path));

        // 내부 스냅샷이 있으면 평탄화하지 않는다(스냅샷이 기반을 잃는다).
        storage
            .snapshot_create(&pool_b, clone, ImageFormat::Qcow2, "s1")
            .await
            .unwrap();
        let err = storage
            .flatten_volume(&pool_b, clone, ImageFormat::Qcow2)
            .await
            .unwrap_err();
        assert!(
            matches!(err, DriverError::InvalidSpec(ref m) if m.contains("snapshots")),
            "{err:?}"
        );
        storage
            .snapshot_delete(&pool_b, clone, ImageFormat::Qcow2, "s1")
            .await
            .unwrap();

        storage
            .flatten_volume(&pool_b, clone, ImageFormat::Qcow2)
            .await
            .unwrap();
        assert!(image_info(&path).get("backing-filename").is_none());
        storage
            .delete_volume(&pool_b, base, base_format)
            .await
            .unwrap();
        assert!(qemu_io(&path, "read -P 0x5a 0 1M"));
        assert!(qemu_io(&path, "read -P 0x77 1M 1M"));
        storage
            .flatten_volume(&pool_b, clone, ImageFormat::Qcow2)
            .await
            .unwrap();
        // 기반이 없으면 복제를 만들지 못한다.
        let err = storage
            .link_clone(&pool_b, base, base_format, Uuid::now_v7())
            .await
            .unwrap_err();
        assert!(
            matches!(err, DriverError::VolumeNotFound(v) if v == base),
            "{err:?}"
        );
    }
}

/// 평탄화가 끊겨도(qemu-img를 죽임) 옛 사슬이 그대로이므로 다시 하면 된다.
#[tokio::test]
async fn interrupted_flatten_can_be_redone() {
    let tmp = tempfile::tempdir().unwrap();
    let pool = pool(tmp.path());
    let storage = DirStorage::new("qemu-img", MNT);
    let (base, clone) = (Uuid::now_v7(), Uuid::now_v7());
    let base_path = storage
        .create_volume(&pool, base, 256 * MIB, ImageFormat::Raw)
        .await
        .unwrap();
    assert!(qemu_io_fmt(
        &base_path,
        ImageFormat::Raw,
        "write -P 0x42 0 192M"
    ));
    let (path, _) = storage
        .link_clone(&pool, base, ImageFormat::Raw, clone)
        .await
        .unwrap();
    assert!(qemu_io(&path, "write -P 0x24 200M 1M"));

    // 곧 끊는다(취소하면 qemu-img를 죽인다). 그사이 끝났을 수도 있다.
    let flatten = storage.flatten_volume(&pool, clone, ImageFormat::Qcow2);
    let _ = tokio::time::timeout(std::time::Duration::from_millis(30), flatten).await;
    // 취소는 qemu-img에 SIGKILL을 보내고 거두기는 tokio가 뒤에서 한다. 죽은 프로세스가 이미지 잠금을 놓을 때까지 기다린다
    // (잠금이 남아 있으면 qemu-io가 열지 못한다).
    // 느린 노드(TCG ARM 시험기)에서는 SIGKILL 거두기와 잠금 풀림이 5초를 넘기도 해서 넉넉히 둔다.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !qemu_io(&path, "read -P 0x42 0 192M") {
        assert!(
            std::time::Instant::now() < deadline,
            "the interrupted flatten changed the data"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(qemu_io(&path, "read -P 0x24 200M 1M"));

    storage
        .flatten_volume(&pool, clone, ImageFormat::Qcow2)
        .await
        .unwrap();
    assert!(image_info(&path).get("backing-filename").is_none());
    std::fs::remove_file(&base_path).unwrap();
    assert!(qemu_io(&path, "read -P 0x42 0 192M"));
    assert!(qemu_io(&path, "read -P 0x24 200M 1M"));
    assert!(qemu_io(&path, "read -P 0 192M 8M"));
}

/// 꺼진 VM의 저장소 백업 원본(계획 68 설계 §8.2): `qemu-nbd`가 볼륨(지금 내용과 qcow2 내부 스냅샷)을 유닉스 소켓에
/// 읽기 전용으로 내보내고, orbivisor-store의 NBD 클라이언트가 읽고 구멍을 본다. 끝나면 `qemu-nbd`가 사라진다.
/// 쓰기로 연 볼륨(계획 72 §9.1·§14): `write`·`write_zeroes`·`flush` → `qemu-img compare`로 같은 내용, 0으로 쓴 곳과 쓰지 않은
/// 곳은 qcow2에서 할당되지 않은 채(씬 유지 — `qemu-img map`), 닫은 뒤 이미지가 깨끗하다(`qemu-img check`). qcow2·raw.
#[tokio::test]
async fn qemu_nbd_target_writes_zeroes_and_flushes_a_volume_thin() {
    use orbivisor_store::nbd::NbdClient;
    let tmp = tempfile::Builder::new()
        .prefix("opl")
        .tempdir_in("/tmp")
        .unwrap();
    let pool = pool(tmp.path());
    let storage = DirStorage::new("qemu-img", MNT);
    for format in [ImageFormat::Qcow2, ImageFormat::Raw] {
        let f = if format == ImageFormat::Qcow2 {
            "qcow2"
        } else {
            "raw"
        };
        let id = Uuid::now_v7();
        let path = storage
            .create_volume(&pool, id, 16 * MIB, format)
            .await
            .unwrap();
        let src = storage
            .volume_source(&pool, id, format, None)
            .await
            .unwrap();
        let sock = tmp.path().join(format!("w-{f}.sock"));
        let target = storage
            .open_target(Path::new("qemu-nbd"), &src, &sock)
            .await
            .unwrap();
        assert_eq!(target.size_bytes, 16 * MIB);
        let mut c = NbdClient::connect(&target.socket, &target.export, &[])
            .await
            .unwrap();
        assert!(!c.read_only());
        let data: Vec<u8> = (0..(4 * MIB) as usize)
            .map(|i| (i % 251) as u8 + 1)
            .collect();
        c.write(MIB, &data).await.unwrap();
        // 쓴 곳 일부를 0으로(델타가 0으로 바꾼 블록), 쓰지 않은 곳도 0으로(새 볼륨의 빈 곳)
        c.write_zeroes(2 * MIB, MIB).await.unwrap();
        c.write_zeroes(8 * MIB, 4 * MIB).await.unwrap();
        c.flush().await.unwrap();
        c.disconnect().await.unwrap();
        target.close().await;
        assert!(NbdClient::list(&sock).await.is_err());

        let mut want = vec![0u8; (16 * MIB) as usize];
        want[MIB as usize..(5 * MIB) as usize].copy_from_slice(&data);
        want[(2 * MIB) as usize..(3 * MIB) as usize].fill(0);
        let expect = tmp.path().join(format!("want-{f}.raw"));
        std::fs::write(&expect, &want).unwrap();
        let p = path.to_str().unwrap();
        qemu_img(&["compare", "-f", f, "-F", "raw", p, expect.to_str().unwrap()]);
        if format == ImageFormat::Qcow2 {
            qemu_img(&["check", p]);
            let out = std::process::Command::new("qemu-img")
                .args(["map", "--output=json", "-f", f, p])
                .output()
                .unwrap();
            let map: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            let allocated: u64 = map
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["data"] == true)
                .map(|e| e["length"].as_u64().unwrap())
                .sum();
            // 데이터는 쓴 4 MiB 중 0으로 바꾼 1 MiB를 뺀 3 MiB뿐(0 블록은 구멍)
            assert_eq!(allocated, 3 * MIB, "{map}");
        }
    }
    // 스냅샷에는 쓰지 않는다.
    let snap = VolumeSource {
        key: None,
        path: tmp.path().join("x.qcow2"),
        format: ImageFormat::Qcow2,
        snapshot: Some("t".into()),
        size_bytes: 0,
        rbd: None,
    };
    let e = orbivisor_driver::nbd_target(Path::new("qemu-nbd"), &snap, &tmp.path().join("y.sock"))
        .await
        .unwrap_err();
    assert!(matches!(e, DriverError::InvalidSpec(_)), "{e}");
}

/// 꺼진 채 클러스터 사이 옮기기의 디스크 길(계획 90-8): 대상은 새 볼륨을 쓰기 `qemu-nbd`로 유닉스 소켓에 내보내고, 원본은
/// `qemu-img convert -n --target-is-zero`로 그 소켓에 쓴다(`write_to_nbd`). 내용이 같고(`qemu-img compare`), 0인 곳은 쓰지
/// 않아 대상 qcow2가 씬으로 남는다(`qemu-img map` — 데이터 2 MiB만). 원본 qcow2 → 대상 qcow2·raw.
#[tokio::test]
async fn a_volume_is_converted_into_a_qemu_nbd_target() {
    let tmp = tempfile::Builder::new()
        .prefix("opl")
        .tempdir_in("/tmp")
        .unwrap();
    let pool = pool(tmp.path());
    let storage = DirStorage::new("qemu-img", MNT);
    let src_id = Uuid::now_v7();
    let src_path = storage
        .create_volume(&pool, src_id, 32 * MIB, ImageFormat::Qcow2)
        .await
        .unwrap();
    assert!(qemu_io(&src_path, "write -P 0x5a 1M 1M"));
    assert!(qemu_io(&src_path, "write -P 0xa5 20M 1M"));
    let src = storage
        .volume_source(&pool, src_id, ImageFormat::Qcow2, None)
        .await
        .unwrap();
    for format in [ImageFormat::Qcow2, ImageFormat::Raw] {
        let f = if format == ImageFormat::Qcow2 {
            "qcow2"
        } else {
            "raw"
        };
        let id = Uuid::now_v7();
        let path = storage
            .create_volume(&pool, id, 32 * MIB, format)
            .await
            .unwrap();
        let dst = storage
            .volume_source(&pool, id, format, None)
            .await
            .unwrap();
        let sock = tmp.path().join(format!("nbd-{f}.sock"));
        let target = storage
            .open_target(Path::new("qemu-nbd"), &dst, &sock)
            .await
            .unwrap();
        storage
            .write_to_nbd(
                Path::new("qemu-img"),
                &src,
                &target.socket,
                &target.export,
                true,
            )
            .await
            .unwrap();
        target.close().await;
        qemu_img(&[
            "compare",
            "-f",
            "qcow2",
            "-F",
            f,
            src_path.to_str().unwrap(),
            path.to_str().unwrap(),
        ]);
        if format == ImageFormat::Qcow2 {
            qemu_img(&["check", path.to_str().unwrap()]);
            let out = std::process::Command::new("qemu-img")
                .args(["map", "--output=json", "-f", f, path.to_str().unwrap()])
                .output()
                .unwrap();
            let map: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            let allocated: u64 = map
                .as_array()
                .unwrap()
                .iter()
                .filter(|e| e["data"] == true)
                .map(|e| e["length"].as_u64().unwrap())
                .sum();
            assert_eq!(allocated, 2 * MIB, "{map}");
        }
    }
    // 듣지 않는 소켓: qemu-img가 실패하고 그 까닭을 돌려준다.
    let e = storage
        .write_to_nbd(
            Path::new("qemu-img"),
            &src,
            &tmp.path().join("none.sock"),
            "",
            true,
        )
        .await
        .unwrap_err();
    assert!(matches!(e, DriverError::ToolFailed { .. }), "{e}");
}

#[tokio::test]
async fn qemu_nbd_exports_a_volume_and_its_snapshot() {
    use orbivisor_store::nbd::{BASE_ALLOCATION, NbdClient, STATE_ZERO};
    let tmp = tempfile::Builder::new()
        .prefix("opl")
        .tempdir_in("/tmp")
        .unwrap();
    let pool = pool(tmp.path());
    let storage = DirStorage::new("qemu-img", MNT);
    for format in [ImageFormat::Qcow2, ImageFormat::Raw] {
        let id = Uuid::now_v7();
        let path = storage
            .create_volume(&pool, id, 16 * MIB, format)
            .await
            .unwrap();
        let f = if format == ImageFormat::Qcow2 {
            "qcow2"
        } else {
            "raw"
        };
        let io = |cmd: &str| {
            let ok = std::process::Command::new("qemu-io")
                .args(["-f", f, "-c", cmd, path.to_str().unwrap()])
                .status()
                .unwrap()
                .success();
            assert!(ok, "{cmd}");
        };
        io("write -P 0x5a 1M 64k");
        let tag = (format == ImageFormat::Qcow2).then(|| {
            let tag = Uuid::now_v7().to_string();
            qemu_img(&["snapshot", "-c", &tag, path.to_str().unwrap()]);
            io("write -P 0x6b 1M 64k");
            tag
        });
        let sock = tmp.path().join(format!("{f}.sock"));
        let src = storage
            .volume_source(&pool, id, format, None)
            .await
            .unwrap();
        let nbd = orbivisor_driver::nbd_source(Path::new("qemu-nbd"), &src, &sock)
            .await
            .unwrap();
        assert_eq!(nbd.size_bytes, 16 * MIB);
        let mut c = NbdClient::connect(&nbd.socket, &nbd.export, &[BASE_ALLOCATION])
            .await
            .unwrap();
        assert!(c.read_only());
        assert_eq!(c.size(), 16 * MIB);
        let now = if tag.is_some() { 0x6b } else { 0x5a };
        assert_eq!(c.read(MIB, 4096).await.unwrap(), vec![now; 4096]);
        let alloc = c.extents(BASE_ALLOCATION, 0, 16 * MIB).await.unwrap();
        // raw 파일의 구멍은 플랫폼마다 다르다(macOS QEMU는 모두 데이터로 알린다). qcow2는 어디서나 안다.
        if format == ImageFormat::Qcow2 {
            assert!(alloc[0].flags & STATE_ZERO != 0, "{f}: {alloc:?}");
        }
        // 여러 연결(백업 파이프라인이 나란히 읽는다)
        let mut c2 = NbdClient::connect(&nbd.socket, &nbd.export, &[])
            .await
            .unwrap();
        assert_eq!(c2.read(MIB, 1).await.unwrap(), vec![now]);
        nbd.close().await;
        assert!(NbdClient::list(&sock).await.is_err());
        if let Some(tag) = tag {
            let src = storage
                .volume_source(&pool, id, format, Some(&tag))
                .await
                .unwrap();
            let nbd = orbivisor_driver::nbd_source(Path::new("qemu-nbd"), &src, &sock)
                .await
                .unwrap();
            let mut c = NbdClient::connect(&nbd.socket, &nbd.export, &[])
                .await
                .unwrap();
            assert_eq!(c.read(MIB, 4096).await.unwrap(), vec![0x5a; 4096]);
            drop(nbd);
        }
    }
    // 없는 파일: qemu-nbd가 끝나며 그 까닭을 돌려준다.
    let missing = VolumeSource {
        key: None,
        path: tmp.path().join("nope.qcow2"),
        format: ImageFormat::Qcow2,
        snapshot: None,
        size_bytes: 0,
        rbd: None,
    };
    let e =
        orbivisor_driver::nbd_source(Path::new("qemu-nbd"), &missing, &tmp.path().join("x.sock"))
            .await
            .unwrap_err();
    assert!(matches!(e, DriverError::ToolFailed { .. }), "{e}");
}

/// 이미지(`snapshot`이 있으면 그 내부 스냅샷 때)의 raw 내용 SHA-256
fn content_hash(path: &Path, snapshot: Option<&str>) -> String {
    use sha2::Digest;
    let out = tempfile::NamedTempFile::new().unwrap();
    let mut args = vec!["convert", "-U", "-O", "raw"];
    let opt;
    if let Some(s) = snapshot {
        opt = format!("snapshot.name={s}");
        args.extend(["-l", opt.as_str()]);
    }
    args.extend([path.to_str().unwrap(), out.path().to_str().unwrap()]);
    qemu_img(&args);
    hex::encode(sha2::Sha256::digest(std::fs::read(out.path()).unwrap()))
}

/// 계획 88-3: 볼륨 스냅샷(태그 `vs-<id>`)에서 같은 풀에 새 볼륨을 복사하면 내용이 스냅샷 때와 같고(해시), 출처를 그 뒤에
/// 바꿔도 새 볼륨은 그대로다. 태그 없이 복사하면 지금 내용이고, 새 볼륨에는 스냅샷이 따라오지 않는다.
#[tokio::test]
async fn a_volume_snapshot_copies_into_a_new_volume_of_the_same_pool() {
    let tmp = tempfile::tempdir().unwrap();
    let pool = pool(tmp.path());
    let storage = DirStorage::new("qemu-img", MNT);
    let qcow2 = ImageFormat::Qcow2;
    let src = Uuid::now_v7();
    let src_path = storage
        .create_volume(&pool, src, 64 * MIB, qcow2)
        .await
        .unwrap();
    assert!(qemu_io(&src_path, "write -P 0x5a 1M 512k"));
    let tag = orbivisor_types::storage::volume_snapshot_tag(Uuid::now_v7());
    storage
        .snapshot_create(&pool, src, qcow2, &tag)
        .await
        .unwrap();
    let at_snapshot = content_hash(&src_path, Some(&tag));
    assert!(qemu_io(&src_path, "write -P 0x77 1M 512k"));
    assert_ne!(content_hash(&src_path, None), at_snapshot);

    let copy = Uuid::now_v7();
    storage
        .copy_volume(&pool, src, qcow2, Some(&tag), false, &pool, copy, qcow2)
        .await
        .unwrap();
    let copy_path = volume_path(&pool, copy, qcow2);
    assert_eq!(content_hash(&copy_path, None), at_snapshot);
    assert!(
        storage
            .snapshot_tags(&pool, copy, qcow2)
            .await
            .unwrap()
            .is_empty()
    );
    // 출처의 스냅샷을 지워도 새 볼륨은 그대로(연결 복제가 아니다)
    storage
        .snapshot_delete(&pool, src, qcow2, &tag)
        .await
        .unwrap();
    assert_eq!(content_hash(&copy_path, None), at_snapshot);

    let now = Uuid::now_v7();
    storage
        .copy_volume(&pool, src, qcow2, None, false, &pool, now, qcow2)
        .await
        .unwrap();
    assert!(same_contents(&src_path, &volume_path(&pool, now, qcow2)));
}

/// 파일 풀에 바로 받은 qcow2(2차 고도화 3일차): 온전하면 통과, 헤더를 깨뜨린 것은 거절. 암호화한 qcow2는 원본 확인이 거절한다.
#[tokio::test]
async fn in_place_qcow2_is_checked_and_encrypted_images_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let storage = DirStorage::new("qemu-img", MNT);
    let good = tmp.path().join("good.qcow2");
    qemu_img(&["create", "-q", "-f", "qcow2", good.to_str().unwrap(), "1M"]);
    storage
        .check_in_place(&good, ImageFormat::Qcow2)
        .await
        .unwrap();
    // raw는 볼 것이 없다.
    storage
        .check_in_place(&good, ImageFormat::Raw)
        .await
        .unwrap();

    // L1 표 자리(헤더 40바이트째의 8바이트)를 파일 밖으로 돌리면 손상이다.
    let bad = tmp.path().join("bad.qcow2");
    std::fs::copy(&good, &bad).unwrap();
    let mut bytes = std::fs::read(&bad).unwrap();
    bytes[40..48].copy_from_slice(&0x7fff_ffff_0000u64.to_be_bytes());
    std::fs::write(&bad, bytes).unwrap();
    let err = storage
        .check_in_place(&bad, ImageFormat::Qcow2)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            DriverError::InvalidSpec(_) | DriverError::ToolFailed { .. }
        ),
        "{err:?}"
    );

    let enc = tmp.path().join("enc.qcow2");
    qemu_img(&[
        "create",
        "-q",
        "--object",
        "secret,id=sec0,data=orbivisor",
        "-f",
        "qcow2",
        "-o",
        "encrypt.format=luks,encrypt.key-secret=sec0",
        enc.to_str().unwrap(),
        "1M",
    ]);
    let err = storage
        .check_import_source(&enc, SourceFormat::Qcow2)
        .await
        .unwrap_err();
    assert!(
        matches!(err, DriverError::InvalidSpec(ref m) if m.contains("encrypted")),
        "{err:?}"
    );
}

/// 계획 103-3: 암호화 볼륨의 생애 작업 — 내부 스냅샷(만들기·되돌리기·지우기)·늘리기(qcow2·raw LUKS)·`volume_info`(raw는
/// 가상 크기)·복사(새 DEK)·연결 복제(겹층 자기 DEK)·평탄화·백업 내보내기(같은 DEK, 압축 없음)·백업 체인 가져오기(원본 문구
/// → 새 DEK)가 문구 찾기([`orbivisor_driver::with_volume_keys`])로 키를 붙인다. 어디에도 평문이 남지 않는다.
#[tokio::test]
async fn encrypted_volume_lifecycle_passes_the_keys() {
    use orbivisor_types::disk_key::{Dek, DiskSecret};
    use std::collections::HashMap;
    let tmp = tempfile::tempdir().unwrap();
    let pool = pool(tmp.path());
    let storage = DirStorage::new("qemu-img", MNT);
    let qcow2 = ImageFormat::Qcow2;
    let (a, raw, copy, clone, restored) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    let keys: HashMap<Uuid, DiskSecret> = [a, raw, copy, clone, restored]
        .into_iter()
        .map(|id| (id, DiskSecret::from(&Dek::generate())))
        .collect();
    let secret = |id: Uuid| {
        let p = tmp.path().join(format!("{id}.pass"));
        std::fs::write(&p, keys[&id].expose()).unwrap();
        p
    };
    let marker = [b'Z'; 64];
    let holds_marker = |p: &Path| std::fs::read(p).unwrap().windows(64).any(|w| w == marker);
    let work = async {
        let path = storage
            .create_encrypted_volume(&pool, a, 16 * MIB, qcow2, &keys[&a])
            .await
            .unwrap();
        assert!(qemu_io_keyed(
            &path,
            qcow2,
            &secret(a),
            "write -P 0x5a 0 1M"
        ));
        // 스냅샷: 만든 뒤 덮어쓰고 되돌리면 옛 내용이다.
        storage
            .snapshot_create(&pool, a, qcow2, "s1")
            .await
            .unwrap();
        assert_eq!(
            storage.snapshot_tags(&pool, a, qcow2).await.unwrap(),
            ["s1"]
        );
        assert!(qemu_io_keyed(
            &path,
            qcow2,
            &secret(a),
            "write -P 0x11 0 1M"
        ));
        storage
            .snapshot_revert(&pool, a, qcow2, "s1")
            .await
            .unwrap();
        assert!(qemu_io_keyed(&path, qcow2, &secret(a), "read -P 0x5a 0 1M"));
        storage
            .snapshot_delete(&pool, a, qcow2, "s1")
            .await
            .unwrap();
        assert!(
            storage
                .snapshot_tags(&pool, a, qcow2)
                .await
                .unwrap()
                .is_empty()
        );
        // 늘리기
        storage
            .resize_volume(&pool, a, qcow2, 32 * MIB)
            .await
            .unwrap();
        let info = storage.volume_info(&pool, a, qcow2).await.unwrap();
        assert_eq!(info.virtual_bytes, 32 * MIB);
        // raw LUKS: 가상 크기를 알리고 늘린다.
        storage
            .create_encrypted_volume(&pool, raw, 16 * MIB, ImageFormat::Raw, &keys[&raw])
            .await
            .unwrap();
        let info = storage
            .volume_info(&pool, raw, ImageFormat::Raw)
            .await
            .unwrap();
        assert_eq!(info.virtual_bytes, 16 * MIB);
        storage
            .resize_volume(&pool, raw, ImageFormat::Raw, 24 * MIB)
            .await
            .unwrap();
        let info = storage
            .volume_info(&pool, raw, ImageFormat::Raw)
            .await
            .unwrap();
        assert_eq!(info.virtual_bytes, 24 * MIB);
        // 복사는 대상의 새 DEK로 암호화한다.
        storage
            .copy_volume(&pool, a, qcow2, None, false, &pool, copy, qcow2)
            .await
            .unwrap();
        let copied = tmp.path().join(format!("{copy}.qcow2"));
        assert!(qemu_io_keyed(
            &copied,
            qcow2,
            &secret(copy),
            "read -P 0x5a 0 1M"
        ));
        assert!(!qemu_io_keyed(
            &copied,
            qcow2,
            &secret(a),
            "read -P 0x5a 0 1M"
        ));
        // 연결 복제: 겹층은 자기 DEK, 평탄화는 두 층의 문구로 연다.
        storage.link_clone(&pool, a, qcow2, clone).await.unwrap();
        let cloned = tmp.path().join(format!("{clone}.qcow2"));
        storage.flatten_volume(&pool, clone, qcow2).await.unwrap();
        assert!(qemu_io_keyed(
            &cloned,
            qcow2,
            &secret(clone),
            "read -P 0x5a 0 1M"
        ));
        // 백업 내보내기: 같은 DEK의 암호화 qcow2
        let src = storage.volume_source(&pool, a, qcow2, None).await.unwrap();
        assert!(src.key.is_some());
        let backup = tmp.path().join("bk").join("disk0.qcow2");
        std::fs::create_dir_all(backup.parent().unwrap()).unwrap();
        storage.export_volume(&src, false, &backup).await.unwrap();
        assert!(qemu_io_keyed(
            &backup,
            qcow2,
            &secret(a),
            "read -P 0x5a 0 1M"
        ));
        // 복원: 원본 문구로 백업을 열어 새 DEK로 쓴다.
        orbivisor_driver::with_source_key(
            keys[&a].clone(),
            storage.import_chain(&pool, restored, std::slice::from_ref(&backup), qcow2),
        )
        .await
        .unwrap();
        let back = tmp.path().join(format!("{restored}.qcow2"));
        assert!(qemu_io_keyed(
            &back,
            qcow2,
            &secret(restored),
            "read -P 0x5a 0 1M"
        ));
        for p in [&path, &copied, &cloned, &backup, &back] {
            assert!(!holds_marker(p), "{} holds plaintext", p.display());
        }
    };
    orbivisor_driver::with_volume_keys(Arc::new(keys.clone()), work).await;
}

/// 꺼진 복사·백업 내보내기는 암호화 연결 복제(겹층 + 다른 DEK의 기반)를 두 층의 문구로 읽는다 — 기반 문구가 없으면
/// qemu-img가 기반을 열지 못해 실패했다(계획 145 보안 검토 낮음).
#[tokio::test]
async fn an_encrypted_linked_clone_copies_and_exports_with_both_keys() {
    use orbivisor_types::disk_key::{Dek, DiskSecret};
    use std::collections::HashMap;
    let tmp = tempfile::tempdir().unwrap();
    let other_dir = tmp.path().join("other");
    std::fs::create_dir(&other_dir).unwrap();
    let other = pool(&other_dir);
    let pool = pool(tmp.path());
    let storage = DirStorage::new("qemu-img", MNT);
    let qcow2 = ImageFormat::Qcow2;
    let (base, clone, copy) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let keys: HashMap<Uuid, DiskSecret> = [base, clone, copy]
        .into_iter()
        .map(|id| (id, DiskSecret::from(&Dek::generate())))
        .collect();
    let secret = |id: Uuid| {
        let p = tmp.path().join(format!("{id}.pass"));
        std::fs::write(&p, keys[&id].expose()).unwrap();
        p
    };
    let marker = [b'Z'; 64];
    let holds_marker = |p: &Path| std::fs::read(p).unwrap().windows(64).any(|w| w == marker);
    let work = async {
        let path = storage
            .create_encrypted_volume(&pool, base, 16 * MIB, qcow2, &keys[&base])
            .await
            .unwrap();
        assert!(qemu_io_keyed(
            &path,
            qcow2,
            &secret(base),
            "write -P 0x5a 0 1M"
        ));
        storage.link_clone(&pool, base, qcow2, clone).await.unwrap();
        // 꺼진 복사(다른 풀로 옮기기의 복사 단계): 기반의 내용까지 대상 DEK로
        storage
            .copy_volume(&pool, clone, qcow2, None, false, &other, copy, qcow2)
            .await
            .unwrap();
        let copied = volume_path(&other, copy, qcow2);
        assert!(qemu_io_keyed(
            &copied,
            qcow2,
            &secret(copy),
            "read -P 0x5a 0 1M"
        ));
        // 백업 내보내기: 겹층 DEK의 평탄한 암호화 qcow2
        let src = storage
            .volume_source(&pool, clone, qcow2, None)
            .await
            .unwrap();
        let backup = tmp.path().join("bk").join("disk0.qcow2");
        std::fs::create_dir_all(backup.parent().unwrap()).unwrap();
        storage.export_volume(&src, false, &backup).await.unwrap();
        assert!(qemu_io_keyed(
            &backup,
            qcow2,
            &secret(clone),
            "read -P 0x5a 0 1M"
        ));
        for p in [&path, &copied, &backup] {
            assert!(!holds_marker(p), "{} holds plaintext", p.display());
        }
    };
    orbivisor_driver::with_volume_keys(Arc::new(keys.clone()), work).await;
}
