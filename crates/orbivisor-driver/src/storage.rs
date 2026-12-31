use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use orbivisor_types::backup::{BITMAP_PREFIX, is_backup_bitmap};
use orbivisor_types::disk_key::DiskSecret;
use orbivisor_types::runtime::{DiskKind, ImageFormat, RbdTarget};
use orbivisor_types::storage::{PoolBackend, SourceFormat, StoragePool};
use serde_json::Value;
use uuid::Uuid;

use crate::error::DriverError;
use crate::mounts::{MOUNTINFO, is_pool_mounted};

mod blockcmd;
pub mod luks;
mod lvm;
mod rbd;
mod share_dir;
mod storages;
mod wipe;
mod zfs;

pub use luks::{VolumeKeys, add_volume_keys, set_secret_dir, with_source_key, with_volume_keys};
pub use lvm::{
    LvInfo, LvmOps, LvmSharedStorage, LvmThinStorage, SystemLvm, VgInfo, parse_lvs, parse_vgs,
    vg_has_old_size,
};
pub use rbd::{
    DEFAULT_USER as RBD_DEFAULT_USER, RbdOps, RbdSnapshot, RbdSpace, RbdStorage, SystemRbd,
    parse_ceph_df, parse_ceph_fsid,
};
pub use storages::Storages;
pub use wipe::{LUKS_HEADER_BYTES, Wipe, WipeProgress};
pub use zfs::{
    SystemZfs, ZfsDataset, ZfsOps, ZfsSnapshot, ZfsSpace, ZfsStorage, ZvolInfo, parse_zfs_dataset,
};

/// 올린 이미지를 검사하는 `qemu-img info`가 멈추면(이상한 extent 등) 무한정 기다리지 않는다.
const INFO_TIMEOUT: Duration = Duration::from_secs(60);

/// 풀 경로의 파일시스템 호출(있는지 보기·링크·지우기·용량)을 기다리는 시간. hard 마운트한 NFS의
/// 서버가 멈추면 끝나지 않으므로 blocking 스레드에서 돌리고 이 시간이 지나면 `PoolNotResponding`이다.
const FS_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VolumeInfo {
    pub virtual_bytes: u64,
    pub allocated_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capacity {
    pub total_bytes: u64,
    pub available_bytes: u64,
}

/// 복사할 때 읽을 볼륨 내용([`Storage::volume_source`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeSource {
    /// 볼륨 파일 또는 블록 장치. RBD 이미지면 빈 경로다.
    pub path: PathBuf,
    pub format: ImageFormat,
    /// 이미지 안의 내부 스냅샷(qcow2)에서 읽으면 그 이름(`qemu-img convert -l snapshot.name=`).
    /// RBD 이미지면 읽을 RBD 스냅샷의 이름이다.
    pub snapshot: Option<String>,
    /// 읽을 내용의 가상 크기. 백엔드 사이 복사는 대상 볼륨을 이 크기로 만든다. LV 스냅샷이면 그
    /// 스냅샷 때의 크기다(뒤에 볼륨을 되돌려 지금이 더 작을 수 있다).
    pub size_bytes: u64,
    /// RBD 이미지면 그 이미지(`qemu-img`가 `rbd` 드라이버로 연다)
    pub rbd: Option<RbdTarget>,
    /// 암호화 볼륨이면 그 LUKS 문구(계획 103 — 읽는 qemu-img·qemu-nbd에 비밀 파일로 넘긴다). `volume_source`는 채우지 않고
    /// 부르는 쪽이 볼륨의 DEK를 풀어 넣는다.
    pub key: Option<DiskSecret>,
}

/// [`Storage::reclaim_snapshot`]이 줄인 볼륨의 저장소 크기
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reclaimed {
    pub before_bytes: u64,
    pub after_bytes: u64,
}

/// [`Storage::make_room`]의 결과
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Room {
    /// 저장소에서 볼륨의 자리를 `from`에서 `to` 바이트로 늘렸다.
    Grown { from: u64, to: u64 },
    /// 풀에 남은 공간이 없다.
    PoolFull,
    /// 이 볼륨에 줄 수 있는 만큼 이미 다 줬다.
    AtLimit,
}

/// 볼륨 파일의 생성, 가져오기, 삭제. 볼륨은 풀 안에서 id로 식별한다.
/// 같은 볼륨 id에 대한 호출은 호출자가 직렬화한다.
#[async_trait]
pub trait Storage: Send + Sync {
    /// 이미 있으면 `VolumeExists`. qemu-img는 크기를 512바이트 단위로 올림하므로
    /// 실제 크기는 `VolumeInfo::virtual_bytes`로 확인한다.
    async fn create_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        size_bytes: u64,
        format: ImageFormat,
    ) -> Result<PathBuf, DriverError>;

    /// 암호화 볼륨을 만든다(계획 103 §4 — `key`는 볼륨 DEK의 LUKS 문구): qcow2는 내장 LUKS, raw는 LUKS 형식(블록 장치는
    /// 가상 크기 + LUKS 머리). 그 밖은 [`create_volume`](Self::create_volume)과 같다. 기본은 지원하지 않는다.
    async fn create_encrypted_volume(
        &self,
        _pool: &StoragePool,
        _id: Uuid,
        _size_bytes: u64,
        _format: ImageFormat,
        _key: &DiskSecret,
    ) -> Result<PathBuf, DriverError> {
        Err(DriverError::InvalidSpec(
            "this storage cannot create encrypted volumes".into(),
        ))
    }

    /// 외부 이미지(VMDK 등)를 변환해 새 볼륨으로 만든다. 실패하면 만들다 만 파일을 남기지 않는다.
    ///
    /// `src`와 그것이 참조하는 VMDK extent 파일은 믿을 수 있는 경로여야 한다.
    /// monolithicFlat VMDK 디스크립터는 호스트의 임의 파일을 extent로 가리킬 수 있다.
    /// 사용자가 올린 파일을 검증하는 것은 API(계획 5)의 책임이다.
    async fn import_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        src: &Path,
        src_format: SourceFormat,
        format: ImageFormat,
    ) -> Result<PathBuf, DriverError>;

    /// 증분 백업 체인 `chain`(qcow2 백업 파일들, 자식부터 전체 백업까지)을 이미지 하나로 열어 형식
    /// `format`의 새 볼륨으로 만든다. 부모는 체인의 순서로만 잇는다(파일 헤더의 backing은 보지 않으므로
    /// 파일마다 `check_import_source`로 먼저 확인한다). 실패하면 만들다 만 볼륨을 남기지 않는다. 기본은
    /// 지원하지 않는다.
    async fn import_chain(
        &self,
        _pool: &StoragePool,
        _id: Uuid,
        _chain: &[PathBuf],
        _format: ImageFormat,
    ) -> Result<PathBuf, DriverError> {
        Err(DriverError::InvalidSpec(
            "this storage cannot import backup chains".into(),
        ))
    }

    /// 유닉스 소켓 `socket`의 읽기 전용 NBD 내보내기 `export`(저장소 백업을 내보내는 NBD 서버 — 계획 68 설계 §8.6)를
    /// 읽어 형식 `format`의 새 볼륨으로 만든다. 0으로 알린 범위는 쓰지 않는다(`qemu-img convert`). 실패하면 만들다 만
    /// 볼륨을 남기지 않는다. 기본은 지원하지 않는다.
    async fn import_nbd(
        &self,
        _pool: &StoragePool,
        _id: Uuid,
        _socket: &Path,
        _export: &str,
        _format: ImageFormat,
    ) -> Result<PathBuf, DriverError> {
        Err(DriverError::InvalidSpec(
            "this storage cannot import from a backup store".into(),
        ))
    }

    /// `src`가 다른 파일을 참조하지 않는 이미지 하나인지 확인한다(VMDK extent, backing file).
    /// 사용자가 올린 파일을 `import_volume`에 넘기기 전에 부른다.
    async fn check_import_source(
        &self,
        src: &Path,
        src_format: SourceFormat,
    ) -> Result<(), DriverError>;

    /// 변환 없이 볼륨이 될 파일(조각 업로드가 파일 풀에 바로 받은 것)이 그 형식으로 온전한지 본다 — 변환이 대신 보던 것.
    /// qcow2는 `qemu-img check`(누수만 있으면 괜찮음, 손상은 거절). raw는 볼 것이 없다. 기본은 할 일이 없다.
    async fn check_in_place(&self, _src: &Path, _format: ImageFormat) -> Result<(), DriverError> {
        Ok(())
    }

    async fn delete_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<(), DriverError>;

    /// 지우기 전에 볼륨 내용을 지운다(계획 127-5 — 풀 `wipe_on_delete`, [`Wipe`]). 지운 바이트 수를 돌려준다. 볼륨이 없으면
    /// `VolumeNotFound`. 실패하면 볼륨은 그대로라 다시 지울 수 있다. 기본은 지원하지 않는다.
    async fn wipe_volume(
        &self,
        _pool: &StoragePool,
        _id: Uuid,
        _format: ImageFormat,
        _wipe: &Wipe,
    ) -> Result<u64, DriverError> {
        Err(DriverError::InvalidSpec(
            "this storage cannot wipe volumes".into(),
        ))
    }

    /// VM이 볼륨을 디스크로 쓸 수 있게 한다([`disk_location`]의 장치를 만든다). 이미 쓸 수 있으면
    /// 아무것도 하지 않는다. 파일 볼륨은 할 일이 없다.
    async fn activate_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<(), DriverError>;

    /// `activate_volume`·`share_volume`으로 켠 볼륨을 VM 디스크로 열 위치. 기본은 [`disk_location`]이다(시험의 가짜
    /// 저장소는 장치 노드 없이 위치를 준다).
    fn disk_location(
        &self,
        pool: &StoragePool,
        mount_root: &Path,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<DiskLocation, DriverError> {
        disk_location(pool, mount_root, id, format)
    }

    /// `activate_volume`이 이 노드에서 쓸 수 있게 한 것을 되돌린다(VM이 멈춘 뒤). 이미 되돌렸으면
    /// 아무것도 하지 않는다. 기본은 할 일이 없다(공유 LVM 풀만 LV를 끈다).
    async fn deactivate_volume(
        &self,
        _pool: &StoragePool,
        _id: Uuid,
        _format: ImageFormat,
    ) -> Result<(), DriverError> {
        Ok(())
    }

    /// 이 노드의 캐시에 남은 볼륨의 쓰기를 저장소에 내보낸다(SIGKILL로 끈 VM을 다른 노드에서 켜기 전에 — 늦게
    /// 내보낸 쓰기가 다른 노드의 VM이 쓴 이미지를 덮지 않게). 저장소가 멈추면 끝나지 않을 수 있다. 기본은 할 일이
    /// 없다(파일 풀만 `fsync`한다 — 블록 장치는 QEMU가 캐시 없이 쓴다).
    async fn sync_volume(
        &self,
        _pool: &StoragePool,
        _id: Uuid,
        _format: ImageFormat,
    ) -> Result<(), DriverError> {
        Ok(())
    }

    /// 라이브 마이그레이션 동안 원본·대상 두 노드가 볼륨을 함께 쓸 수 있게 한다: 이 노드에서 켜져
    /// 있으면 다른 노드도 켤 수 있게 바꾸고, 꺼져 있으면 그렇게 켠다. 기본은 할 일이 없다(공유 LVM
    /// 풀만 LV 잠금을 공유로 바꾼다).
    async fn share_volume(
        &self,
        _pool: &StoragePool,
        _id: Uuid,
        _format: ImageFormat,
    ) -> Result<(), DriverError> {
        Ok(())
    }

    /// [`share_volume`](Self::share_volume)으로 함께 쓰게 한 볼륨을 다시 이 노드만 쓰게 한다. 이
    /// 노드에서 꺼져 있으면 할 일이 없다. 기본은 할 일이 없다.
    async fn exclusive_volume(
        &self,
        _pool: &StoragePool,
        _id: Uuid,
        _format: ImageFormat,
    ) -> Result<(), DriverError> {
        Ok(())
    }

    /// 이 노드에서 `activate_volume`으로 켜져 있는 `pool`의 볼륨들. 켜진 채 남은 볼륨을 찾아 끄는
    /// 정리가 쓴다. 기본은 없다(켜고 끌 것이 없다).
    async fn active_volumes(&self, _pool: &StoragePool) -> Result<Vec<Uuid>, DriverError> {
        Ok(Vec::new())
    }

    /// VM이 실행 중이어도 조회할 수 있다.
    async fn volume_info(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<VolumeInfo, DriverError>;

    async fn capacity(&self, pool: &StoragePool) -> Result<Capacity, DriverError>;

    /// `pool`에 새로 만든 볼륨이 쓰기 전에 0으로 읽히는지. 그러면 새 볼륨에 써 넣을 때 0인 부분을
    /// 쓰지 않는다(`qemu-img convert --target-is-zero`). 파일 풀의 새 파일은 그렇다.
    async fn target_reads_zero(&self, _pool: &StoragePool) -> Result<bool, DriverError> {
        Ok(true)
    }

    /// 이 백엔드가 `pool`의 `format` 볼륨의 스냅샷을 지원하는지. 지원하지 않는 형식에 스냅샷
    /// 메서드를 부르면 `InvalidSpec`.
    fn supports_snapshots(&self, pool: &StoragePool, format: ImageFormat) -> bool;

    /// 정지한 볼륨에 스냅샷 `tag`를 만든다. 같은 태그가 이미 있으면 `InvalidSpec`.
    async fn snapshot_create(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        tag: &str,
    ) -> Result<(), DriverError>;

    /// 같은 풀의 볼륨들(`ids`)에 같은 스냅샷 `tag`를 만든다. 기본은 하나씩 만든다(중간에 실패하면
    /// 앞서 만든 것은 남는다). 여러 볼륨을 한 번에 찍을 수 있는 백엔드(ZFS)는 덮어쓴다.
    async fn snapshot_many(
        &self,
        pool: &StoragePool,
        ids: &[Uuid],
        format: ImageFormat,
        tag: &str,
    ) -> Result<(), DriverError> {
        for &id in ids {
            self.snapshot_create(pool, id, format, tag).await?;
        }
        Ok(())
    }

    /// 정지한 볼륨의 내용을 스냅샷 `tag` 때로 되돌린다.
    async fn snapshot_revert(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        tag: &str,
    ) -> Result<(), DriverError>;

    /// 정지한 볼륨에서 스냅샷 `tag`를 지운다. 태그가 없으면 성공(다시 시도해도 된다).
    async fn snapshot_delete(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        tag: &str,
    ) -> Result<(), DriverError>;

    /// 볼륨에 있는 스냅샷 태그들. VM이 실행 중이어도 조회할 수 있다.
    async fn snapshot_tags(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<Vec<String>, DriverError>;

    /// 볼륨의 스냅샷 태그 중 만든 지 `age`가 지난 것(만든 순서). 공유 풀의 남은 태그 정리가 다른
    /// 노드에서 막 찍는 스냅샷을 건드리지 않게 쓴다. 기본은 만든 시각을 모르므로 모든 태그다.
    async fn snapshot_tags_older_than(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        _age: Duration,
    ) -> Result<Vec<String>, DriverError> {
        self.snapshot_tags(pool, id, format).await
    }

    /// 볼륨의 스냅샷 `from`과 `to` 사이에 바뀐 (시작, 길이) 구역(차례대로, 지운 곳도 담는다 — 계획 196). RBD만 된다.
    async fn snapshot_diff(
        &self,
        _pool: &StoragePool,
        _id: Uuid,
        _format: ImageFormat,
        _from: &str,
        _to: &str,
    ) -> Result<Vec<(u64, u64)>, DriverError> {
        Err(DriverError::InvalidSpec(
            "this storage cannot compare snapshots".into(),
        ))
    }

    /// 내부 스냅샷을 찍기 전에 볼륨이 저장소에서 `bytes`만큼의 자리를 갖게 한다(계획 91 §7.3 — 공유 LVM qcow2는 LV를
    /// 그만큼 늘리고 줄이지 않는다). 이미 그 이상이면 할 일이 없다. 늘렸으면 `true`. 기본은 할 일이 없다(파일 풀은
    /// 파일이 자라고, 블록 스냅샷 풀은 스냅샷이 스스로 자리를 잡는다). VM이 실행 중이어도 부를 수 있다(그 VM의 노드에서).
    async fn reserve_snapshot(
        &self,
        _pool: &StoragePool,
        _id: Uuid,
        _format: ImageFormat,
        _bytes: u64,
    ) -> Result<bool, DriverError> {
        Ok(false)
    }

    /// 이 노드에서 도는 VM의 볼륨이 쓸 자리가 없어 멈췄을 때 자리를 더 준다(계획 191 — 공유 LVM qcow2의 LV를 늘린다). 다른
    /// 백엔드는 볼륨이 풀의 빈 곳으로 스스로 자라므로, 자리가 없다면 풀이 가득 찬 것이다(기본).
    async fn make_room(
        &self,
        _pool: &StoragePool,
        _id: Uuid,
        _format: ImageFormat,
    ) -> Result<Room, DriverError> {
        Ok(Room::PoolFull)
    }

    /// 스냅샷을 지운 뒤 [`reserve_snapshot`](Self::reserve_snapshot)이 잡았던 자리를 저장소에 돌려준다(계획 190 — 공유 LVM
    /// qcow2의 LV를 줄인다). 쓰는 VM이 꺼져 있어야 한다. `bytes`는 남은 스냅샷까지 센 예약이고, 백엔드가 이미지에서 센 예약과
    /// 자료 끝보다 작게는 줄이지 않는다. `wipe`의 방법으로 돌려줄 부분을 먼저 지운다. 돌려준 것이 없으면 None(기본 — 다른
    /// 백엔드는 스냅샷을 지우면 스스로 돌려준다).
    async fn reclaim_snapshot(
        &self,
        _pool: &StoragePool,
        _id: Uuid,
        _format: ImageFormat,
        _bytes: u64,
        _wipe: &Wipe,
    ) -> Result<Option<Reclaimed>, DriverError> {
        Ok(None)
    }

    /// 공유 폴더 `id`의 자리를 풀 안에 만든다(계획 194 2부 — NFS와 Orbivisor가 만들지 않은 CephFS). 있으면 그대로 둔다.
    async fn create_share(&self, _pool: &StoragePool, _id: Uuid) -> Result<(), DriverError> {
        Err(DriverError::InvalidSpec(
            "this pool cannot hold shared folders".into(),
        ))
    }

    /// 공유 폴더 `id`를 안의 파일과 함께 지운다. 없으면 할 일이 없다.
    async fn delete_share(&self, _pool: &StoragePool, _id: Uuid) -> Result<(), DriverError> {
        Err(DriverError::InvalidSpec(
            "this pool cannot hold shared folders".into(),
        ))
    }

    /// 풀 안의 `place`에 있는 공유 폴더가 쓰는 크기. CephFS가 아니면 알 수 없어 None이다.
    async fn share_used(
        &self,
        _pool: &StoragePool,
        _place: &Path,
    ) -> Result<Option<u64>, DriverError> {
        Ok(None)
    }

    /// 정지한 볼륨의 크기를 `size_bytes`로 늘린다. 줄이지는 않는다(실패한다).
    /// 실제 크기는 `volume_info`로 확인한다.
    async fn resize_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        size_bytes: u64,
    ) -> Result<(), DriverError>;

    /// 볼륨(`tag`가 있으면 그 스냅샷 때)의 내용을 읽을 수 있게 하고 그 위치를 돌려준다. 백엔드가 다른
    /// 풀 사이 복사([`Storages`])의 원본이다. 볼륨이 없으면 `VolumeNotFound`, 스냅샷을 지원하지 않는
    /// 형식에 `tag`를 주면 `InvalidSpec`. 다 읽으면 같은 인자로 `release_source`를 부른다.
    async fn volume_source(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        tag: Option<&str>,
    ) -> Result<VolumeSource, DriverError>;

    /// `volume_source`가 읽을 수 있게 한 것을 되돌린다. 파일 볼륨은 할 일이 없다.
    async fn release_source(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        tag: Option<&str>,
    ) -> Result<(), DriverError>;

    /// 볼륨(형식 `format`)을 형식 `dst_format`의 새 볼륨 `dst_id`로 복사한다. `tag`가 있으면 그
    /// 스냅샷 때의 내용을, 없으면 지금 내용을 복사한다. `force_share`는 실행 중인 VM이 쥔 볼륨의
    /// 스냅샷을 읽을 때만 쓴다(스냅샷 데이터는 바뀌지 않는다). 대상이 이미 있으면 `VolumeExists`.
    /// 실패하면 만들다 만 파일을 남기지 않는다.
    #[allow(clippy::too_many_arguments)]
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
    ) -> Result<(), DriverError>;

    /// 원본 `src`(`volume_source`가 돌려준 것)를 압축 qcow2 파일 `dest`로 내보낸다(백업). 원본을 여는
    /// 인자는 복사와 같다(`force_share`도). `{dest}.part`에 쓰고 다 쓰면 `dest`로 이름을 바꾼다(있으면
    /// 덮어쓴다). 실패하면 `.part`를 남기지 않는다. `dest`는 절대 경로여야 한다. 기본은 지원하지 않는다.
    async fn export_volume(
        &self,
        _src: &VolumeSource,
        _force_share: bool,
        _dest: &Path,
    ) -> Result<(), DriverError> {
        Err(DriverError::InvalidSpec(
            "this storage cannot export volumes".into(),
        ))
    }

    /// 원본 `src`(`volume_source`가 돌려준 것)를 VMware가 받는 streamOptimized VMDK 파일 `dest`로 내보낸다(VM 내보내기 —
    /// 계획 72 §12). 디스크립터의 하드웨어 버전은 `hw_version`(`ddb.virtualHWVersion`), 어댑터는 `lsilogic`이다(장치는
    /// OVF가 정한다). [`export_volume`](Storage::export_volume)처럼 `{dest}.part`에 쓰고 이름을 바꾸며, 실패하면 `.part`를
    /// 남기지 않는다. `dest`는 절대 경로여야 한다. 기본은 지원하지 않는다.
    async fn export_vmdk(
        &self,
        _src: &VolumeSource,
        _dest: &Path,
        _hw_version: u8,
    ) -> Result<(), DriverError> {
        Err(DriverError::InvalidSpec(
            "this storage cannot export VMDK files".into(),
        ))
    }

    /// 볼륨 원본 `src`([`volume_source`](Storage::volume_source)가 돌려준 것)를 유닉스 소켓 `socket`에 읽기 전용으로 내보낸다.
    /// 기본은 `qemu_nbd`로 연다([`nbd_source`]).
    async fn open_source(
        &self,
        qemu_nbd: &Path,
        src: &VolumeSource,
        socket: &Path,
    ) -> Result<NbdSource, DriverError> {
        nbd_source(qemu_nbd, src, socket).await
    }

    /// 볼륨 `src`([`volume_source`](Storage::volume_source)가 돌려준 것, 스냅샷 없이)를 유닉스 소켓 `socket`에 **쓰기로**
    /// 내보낸다(VMware 이전이 받은 구역을 대상 볼륨에 그 자리 쓰기 — 계획 72 §9.1). 기본은 `qemu_nbd`로 연다([`nbd_target`]
    /// — 모든 풀 형식). 다 쓰면 [`NbdTarget::close`] 뒤 `release_source`를 부른다.
    async fn open_target(
        &self,
        qemu_nbd: &Path,
        src: &VolumeSource,
        socket: &Path,
    ) -> Result<NbdTarget, DriverError> {
        nbd_target(qemu_nbd, src, socket).await
    }

    /// 볼륨 원본 `src`([`volume_source`](Storage::volume_source)가 돌려준 것)를 유닉스 소켓 `socket`의 NBD 내보내기
    /// `export`에 날 바이트로 쓴다(꺼진 채 클러스터 사이 옮기기 — 계획 90-8: 소켓은 통로 채널, 그 끝은 대상 노드의 쓰기
    /// `qemu-nbd`). `target_is_zero`면 대상이 새로 만든 0으로 읽히는 볼륨이라 0인 부분은 쓰지 않는다. 기본은
    /// `qemu_img`로 한다([`convert_to_nbd`]).
    async fn write_to_nbd(
        &self,
        qemu_img: &Path,
        src: &VolumeSource,
        socket: &Path,
        export: &str,
        target_is_zero: bool,
    ) -> Result<(), DriverError> {
        convert_to_nbd(qemu_img, src, socket, export, target_is_zero).await
    }

    /// 증분 백업의 대상으로 backing 없는 빈 qcow2 파일 `dest`(절대 경로)를 가상 크기 `size_bytes`로
    /// 만든다(있으면 덮어쓴다). 기본은 지원하지 않는다.
    async fn create_backup_target(
        &self,
        _dest: &Path,
        _size_bytes: u64,
    ) -> Result<(), DriverError> {
        Err(DriverError::InvalidSpec(
            "this storage cannot create backup targets".into(),
        ))
    }

    /// 꺼진 볼륨에 증분 백업의 dirty bitmap `name`(지금부터 바뀐 블록)만 남긴다: 다른 백업 비트맵
    /// ([`orbivisor_types::backup::is_backup_bitmap`])을 지우고 `name`을 새로 만든다. 복제 비트맵(`opl-repl-…`)은
    /// 남긴다(꺼진 동안 쓴 것은 백업만 아니라 복제 비트맵도 기록한다). raw 볼륨은 비트맵을 담을 수 없으므로
    /// 아무것도 하지 않는다. 기본은 raw만 받는다.
    async fn set_backup_bitmap(
        &self,
        _pool: &StoragePool,
        _id: Uuid,
        format: ImageFormat,
        _name: &str,
    ) -> Result<(), DriverError> {
        match format {
            ImageFormat::Raw => Ok(()),
            ImageFormat::Qcow2 => Err(DriverError::InvalidSpec(
                "this storage cannot keep dirty bitmaps".into(),
            )),
        }
    }

    /// 꺼진 볼륨에서 이름이 `opl-`로 시작하는 dirty bitmap(복제·마이그레이션 비트맵도 덮는다)을 모두 지운다.
    /// 스냅샷으로 되돌리기 전에 부른다: 되돌린 디스크의 비트맵은 맞지 않고, 비트맵이 있으면 qcow2의 내부 스냅샷으로 되돌릴 수
    /// 없다(`Device has active dirty bitmaps`). raw 볼륨은 아무것도 하지 않는다. 기본은 raw만 받는다.
    async fn drop_backup_bitmaps(
        &self,
        _pool: &StoragePool,
        _id: Uuid,
        format: ImageFormat,
    ) -> Result<(), DriverError> {
        match format {
            ImageFormat::Raw => Ok(()),
            ImageFormat::Qcow2 => Err(DriverError::InvalidSpec(
                "this storage cannot keep dirty bitmaps".into(),
            )),
        }
    }

    /// 노드 로컬 풀의 볼륨(복제본)을 backing으로 둔 빈 qcow2 겹층 `overlay`(절대 경로)를 만든다(있으면
    /// 덮어쓴다). 복제의 증분 회차가 복제본 대신 겹층에 쓴다. 공유 풀은 오류다. 기본은 지원하지 않는다.
    async fn create_overlay(
        &self,
        _pool: &StoragePool,
        _id: Uuid,
        _format: ImageFormat,
        _overlay: &Path,
    ) -> Result<(), DriverError> {
        Err(DriverError::InvalidSpec(
            "this storage cannot keep replica overlays".into(),
        ))
    }

    /// [`create_overlay`](Self::create_overlay)로 만든 겹층 `overlay`를 볼륨에 합치고(`qemu-img commit`) 겹층을
    /// 지운다. 겹층이 없으면(이미 합치고 지웠다) 아무것도 하지 않는다. 합치다 끊겨도 겹층이 남으므로 다시 하면 같아진다.
    /// 볼륨을 쓰는 QEMU가 없어야 한다. 기본은 지원하지 않는다.
    async fn commit_overlay(
        &self,
        _pool: &StoragePool,
        _id: Uuid,
        _format: ImageFormat,
        _overlay: &Path,
    ) -> Result<(), DriverError> {
        Err(DriverError::InvalidSpec(
            "this storage cannot keep replica overlays".into(),
        ))
    }

    /// 꺼진 기반 볼륨 `base_id`(템플릿 디스크, 형식 `base_format`)와 데이터를 함께 쓰는 연결 복제 `clone_id`를
    /// 같은 풀에 만들고 그 위치와 형식을 돌려준다. 기반 스냅샷([`BASE_TAG`](orbivisor_types::storage::BASE_TAG))이 필요한
    /// 백엔드는 없을 때만 만든다(다시 해도 된다). 기반이 없으면 `VolumeNotFound`, 대상이 이미 있으면 `VolumeExists`.
    /// 실패하면 만들다 만 복제를 남기지 않는다. 기본은 지원하지 않는다.
    async fn link_clone(
        &self,
        _pool: &StoragePool,
        _base_id: Uuid,
        _base_format: ImageFormat,
        _clone_id: Uuid,
    ) -> Result<(PathBuf, ImageFormat), DriverError> {
        Err(DriverError::InvalidSpec(
            "this storage cannot make linked clones".into(),
        ))
    }

    /// [`link_clone`](Self::link_clone)이 기반 볼륨에 만든 기반 스냅샷을 풀고 지운다(템플릿을 VM으로 되돌릴 때).
    /// 연결 복제가 남아 있으면 실패하고, 기반 스냅샷이나 볼륨이 없으면 성공이다(다시 해도 된다). 기본은 할 일이
    /// 없다(연결 복제를 만들지 못하는 저장소에는 기반 스냅샷도 없다).
    async fn release_base(
        &self,
        _pool: &StoragePool,
        _id: Uuid,
        _format: ImageFormat,
    ) -> Result<(), DriverError> {
        Ok(())
    }

    /// 연결 복제 볼륨의 기반과의 연결을 끊어 독립 볼륨으로 만든다(기반의 데이터를 복제 안으로 가져온다). 이미
    /// 독립이면 성공이다(다시 해도 된다). 볼륨을 쓰는 QEMU가 없어야 한다. 기본은 지원하지 않는다.
    async fn flatten_volume(
        &self,
        _pool: &StoragePool,
        _id: Uuid,
        _format: ImageFormat,
    ) -> Result<(), DriverError> {
        Err(DriverError::InvalidSpec(
            "this storage cannot flatten linked clones".into(),
        ))
    }
}

/// 풀의 볼륨 파일이 놓이는 디렉터리. `dir` 풀은 그 경로, `nfs`·`cephfs` 풀은 이 노드의 마운트 지점
/// `{mount_root}/{풀 id}`, `lvm-thin` 풀은 VG의 장치 디렉터리 `/dev/{vg}`, `zfs` 풀은 데이터셋의 zvol
/// 장치 디렉터리 `/dev/zvol/{dataset}`, `lvm-shared` 풀은 공유 VG의 장치 디렉터리 `/dev/{vg}`이다(블록
/// 풀에는 볼륨 파일이 없다). `rbd` 풀은 노드에 놓이는 곳이 없으므로 빈 경로다.
pub fn pool_root(pool: &StoragePool, mount_root: &Path) -> PathBuf {
    match &pool.spec.backend {
        PoolBackend::Dir { path } => path.clone(),
        PoolBackend::Nfs { .. } | PoolBackend::Cephfs { .. } => {
            mount_root.join(pool.id.to_string())
        }
        PoolBackend::LvmThin { vg, .. } | PoolBackend::LvmShared { vg, .. } => {
            Path::new("/dev").join(vg)
        }
        PoolBackend::Zfs { dataset } => Path::new("/dev/zvol").join(dataset),
        PoolBackend::Rbd { .. } => PathBuf::new(),
    }
}

/// Orbivisor가 만들지 않은 CephFS와 NFS 풀에서 공유 폴더 `id`의 자리(풀 루트에서 본 상대 경로)
pub fn share_place(id: Uuid) -> PathBuf {
    Path::new(share_dir::DIR).join(id.to_string())
}

/// mountinfo를 읽는 함수. 테스트는 내용을 주입한다.
type ReadMountinfo = dyn Fn() -> std::io::Result<String> + Send + Sync;

fn read_mountinfo() -> std::io::Result<String> {
    std::fs::read_to_string(MOUNTINFO)
}

/// 풀 루트를 확인해 돌려준다. NFS·CephFS 풀은 루트가 `/proc/self/mountinfo`의 그 마운트 지점이어야 한다.
/// 마운트되지 않았으면(mountinfo를 읽을 수 없거나 Linux가 아니어도) `PoolNotMounted` — 그 자리에
/// 볼륨을 만들거나 디스크로 쓰면 로컬 디스크의 빈 디렉터리를 쓰게 된다.
pub fn check_pool_root(pool: &StoragePool, mount_root: &Path) -> Result<PathBuf, DriverError> {
    check_pool_root_with(pool, mount_root, &read_mountinfo)
}

fn check_pool_root_with(
    pool: &StoragePool,
    mount_root: &Path,
    mountinfo: &ReadMountinfo,
) -> Result<PathBuf, DriverError> {
    let root = pool_root(pool, mount_root);
    // 블록 풀의 볼륨은 파일이 아니다(`/dev/{vg}`, `/dev/zvol/{dataset}`에 파일을 만들지 않는다).
    // RBD 풀의 볼륨은 Ceph 이미지다.
    match &pool.spec.backend {
        PoolBackend::LvmThin { .. } => {
            return Err(DriverError::InvalidSpec(
                "lvm-thin pools hold no volume files".into(),
            ));
        }
        PoolBackend::Zfs { .. } => {
            return Err(DriverError::InvalidSpec(
                "zfs pools hold no volume files".into(),
            ));
        }
        PoolBackend::Rbd { .. } => {
            return Err(DriverError::InvalidSpec(
                "rbd pools hold no volume files".into(),
            ));
        }
        PoolBackend::LvmShared { .. } => {
            return Err(DriverError::InvalidSpec(
                "lvm-shared pools hold no volume files".into(),
            ));
        }
        PoolBackend::Dir { .. } | PoolBackend::Nfs { .. } | PoolBackend::Cephfs { .. } => {}
    }
    if !matches!(pool.spec.backend, PoolBackend::Dir { .. }) {
        // mountinfo는 실제 경로를 적는다. 마운트 지점은 stat하지 않고(NFS 서버나 MDS가 멈추면 끝나지 않는다)
        // 로컬 디렉터리인 마운트 루트만 실제 경로로 바꾼다.
        let mounted = std::fs::canonicalize(mount_root)
            .ok()
            .zip(mountinfo().ok())
            .is_some_and(|(real, info)| {
                is_pool_mounted(&pool.spec.backend, &info, &real.join(pool.id.to_string()))
            });
        if !mounted {
            return Err(DriverError::PoolNotMounted(root));
        }
    }
    Ok(root)
}

/// VM 디스크의 소스([`disk_location`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiskLocation {
    /// 볼륨 파일 또는 블록 장치의 경로와 그 종류(`File`, `Block`)
    Path(PathBuf, DiskKind),
    /// QEMU가 네트워크로 여는 RBD 이미지
    Rbd(RbdTarget),
}

/// VM 디스크로 쓸 볼륨의 위치와 종류. 파일 풀은 풀 루트([`check_pool_root`]로 확인한다) 안의
/// 볼륨 파일이다. LVM-thin 풀은 LV 장치 `/dev/{vg}/opl-{id}`(없으면 `/dev/mapper`의 노드)이고, 장치
/// 노드가 없으면(비활성) `VolumeNotActive`다(활성화는 저장소의 `activate_volume`이 한다). ZFS 풀은
/// zvol 장치 `/dev/zvol/{dataset}/opl-{id}`이고, 노드가 없으면(아직 생기지 않음) `VolumeNotActive`다.
/// 공유 LVM 풀은 LVM-thin과 같은 LV 장치다(이 노드에서 켜야 생긴다). RBD 풀은 경로가 아니라 RBD 이미지 `opl-{id}`다(있는지는 `activate_volume`이 확인한다).
pub fn disk_location(
    pool: &StoragePool,
    mount_root: &Path,
    id: Uuid,
    format: ImageFormat,
) -> Result<DiskLocation, DriverError> {
    disk_location_in(Path::new(lvm::DEV), pool, mount_root, id, format)
}

/// [`disk_location`]. 블록 장치 노드를 `dev` 아래에서 찾는다.
fn disk_location_in(
    dev: &Path,
    pool: &StoragePool,
    mount_root: &Path,
    id: Uuid,
    format: ImageFormat,
) -> Result<DiskLocation, DriverError> {
    if let PoolBackend::LvmThin { vg, .. } = &pool.spec.backend {
        lvm::require_raw(format)?;
        return Ok(DiskLocation::Path(
            lvm::volume_device(dev, vg, id)?,
            DiskKind::Block,
        ));
    }
    if let PoolBackend::Zfs { dataset } = &pool.spec.backend {
        zfs::require_raw(format)?;
        return Ok(DiskLocation::Path(
            zfs::volume_device(dev, dataset, id)?,
            DiskKind::Block,
        ));
    }
    if let PoolBackend::Rbd {
        pool: rbd_pool,
        namespace,
        user,
        conf,
    } = &pool.spec.backend
    {
        rbd::require_raw(format)?;
        return Ok(DiskLocation::Rbd(rbd::volume_target(
            rbd_pool,
            namespace.as_ref(),
            user.as_ref(),
            conf.as_ref(),
            id,
        )));
    }
    // 공유 LVM은 블록 장치 위 raw·qcow2 둘 다다(계획 91 §6 — 형식은 QEMU의 형식 노드가 정한다).
    if let PoolBackend::LvmShared { vg, .. } = &pool.spec.backend {
        return Ok(DiskLocation::Path(
            lvm::volume_device(dev, vg, id)?,
            DiskKind::Block,
        ));
    }
    check_pool_root(pool, mount_root)?;
    Ok(DiskLocation::Path(
        DirStorage::volume_path(pool, mount_root, id, format),
        DiskKind::File,
    ))
}

/// 파일 풀(`dir`, `nfs`): 풀 루트([`pool_root`]) 안에 `{id}.qcow2` / `{id}.raw` 파일을 두고
/// `qemu-img`로 다룬다. 풀 루트는 hard link를 지원하는 파일시스템이어야 한다.
pub struct DirStorage {
    qemu_img: PathBuf,
    /// NFS 풀을 마운트하는 디렉터리(opld의 `{data_dir}/pools`)
    mount_root: PathBuf,
    mountinfo: Arc<ReadMountinfo>,
}

impl DirStorage {
    pub fn new(qemu_img: impl Into<PathBuf>, mount_root: impl Into<PathBuf>) -> Self {
        Self {
            qemu_img: qemu_img.into(),
            mount_root: mount_root.into(),
            mountinfo: Arc::new(read_mountinfo),
        }
    }

    pub fn volume_path(
        pool: &StoragePool,
        mount_root: &Path,
        id: Uuid,
        format: ImageFormat,
    ) -> PathBuf {
        pool_root(pool, mount_root).join(format!("{id}.{}", fmt_name(format)))
    }

    /// 풀 루트. qemu-img에 넘기므로 절대 경로여야 하고, NFS 풀은 마운트돼 있어야 한다.
    fn pool_dir(&self, pool: &StoragePool) -> Result<PathBuf, DriverError> {
        let root = check_pool_root_with(pool, &self.mount_root, &*self.mountinfo)?;
        require_absolute(&root)?;
        Ok(root)
    }

    /// 볼륨 파일이 없을 때의 오류. 그사이 NFS 풀의 마운트가 풀렸으면 빈 마운트 지점을 본 것이므로
    /// `PoolNotMounted`다.
    fn not_found(&self, pool: &StoragePool, id: Uuid) -> DriverError {
        match self.pool_dir(pool) {
            Err(e) => e,
            Ok(_) => DriverError::VolumeNotFound(id),
        }
    }

    /// 풀 안의 볼륨 파일 경로. 파일이 있는지는 보지 않는다.
    fn file_path(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<PathBuf, DriverError> {
        self.pool_dir(pool)?;
        Ok(Self::volume_path(pool, &self.mount_root, id, format))
    }

    async fn qemu_img(&self, args: &[&str]) -> Result<Vec<u8>, DriverError> {
        run_qemu_img(&self.qemu_img, args).await
    }

    /// 풀 안의 파일시스템 호출. [`on_pool`]에 풀 루트를 넘긴다.
    async fn on_pool<T: Send + 'static>(
        &self,
        pool: &StoragePool,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, DriverError> {
        on_pool(FS_TIMEOUT, &pool_root(pool, &self.mount_root), f).await
    }

    /// 풀 안의 `path`가 있는지. 알 수 없으면(입출력 오류·끊긴 마운트) 없다고 하지 않고 오류다.
    async fn exists(&self, pool: &StoragePool, path: &Path) -> Result<bool, DriverError> {
        let path = path.to_path_buf();
        Ok(self.on_pool(pool, move || path.try_exists()).await??)
    }

    /// 있는 볼륨의 경로. 없으면 `VolumeNotFound`.
    async fn existing_path(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<PathBuf, DriverError> {
        let path = self.file_path(pool, id, format)?;
        if !self.exists(pool, &path).await? {
            return Err(self.not_found(pool, id));
        }
        Ok(path)
    }

    /// 스냅샷을 다룰 볼륨의 경로. 형식이 스냅샷을 지원해야 한다.
    async fn snapshot_path(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<PathBuf, DriverError> {
        if !self.supports_snapshots(pool, format) {
            return Err(DriverError::InvalidSpec(format!(
                "{} volumes do not support snapshots",
                fmt_name(format)
            )));
        }
        self.existing_path(pool, id, format).await
    }

    /// 파일 `path`의 qemu-img 이미지([`Image`])
    fn image<'a>(&'a self, path: &'a Path, format: ImageFormat) -> Image<'a> {
        Image {
            qemu_img: &self.qemu_img,
            path,
            format,
            block: false,
            key: None,
        }
    }

    /// 볼륨 `id`의 파일 `path`의 이미지 — 암호화 볼륨이면 문구를 붙인다([`luks::volume_key`]).
    fn keyed_image<'a>(
        &'a self,
        path: &'a Path,
        format: ImageFormat,
        id: Uuid,
    ) -> Result<Image<'a>, DriverError> {
        Ok(Image {
            key: luks::volume_key(id)?,
            ..self.image(path, format)
        })
    }

    /// `qemu-img info`의 JSON 출력.
    async fn info_json(&self, path: &Path, format: ImageFormat) -> Result<Value, DriverError> {
        self.image(path, format).info().await
    }

    /// 풀 안의 임시 파일(`.{id}.{fmt}.{난수}.part`)에 이미지를 만든 뒤 `path`로 하드 링크한다. qemu-img는 기존 파일을
    /// 경고 없이 덮어쓰므로, 같은 볼륨을 동시에 만들어도 먼저 생긴 파일을 덮어쓰지 않게 한다.
    /// 출력 경로는 `before`와 `after` 인자 사이에 들어간다.
    async fn write_new(
        &self,
        pool: &StoragePool,
        id: Uuid,
        path: &Path,
        before: &[&str],
        after: &[&str],
    ) -> Result<(), DriverError> {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        // 호출마다 고유한 이름을 쓴다. opld가 죽은 뒤에도 이전 시도의 qemu-img가 같은 이름의
        // 파일을 쓰고 있을 수 있고, qemu-img는 기존 파일을 잘라 덮어쓰므로 이름을 공유하면
        // 손상된 볼륨이 성공으로 게시될 수 있다. 크래시로 남은 .part는 용량만 차지한다.
        let tmp = TempFile(path.with_file_name(format!(".{name}.{}.part", Uuid::new_v4())));
        let mut args = before.to_vec();
        args.push(path_str(&tmp.0)?);
        args.extend_from_slice(after);
        let linked = match self.qemu_img(&args).await {
            Ok(_) => {
                let (from, to) = (tmp.0.clone(), path.to_path_buf());
                self.on_pool(pool, move || std::fs::hard_link(from, to))
                    .await
            }
            Err(e) => Err(e),
        };
        // 임시 파일은 결과와 상관없이 기다려서 지운다(이 future가 버려지면 drop이 지운다).
        tmp.remove(self, pool).await;
        match linked? {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                Err(DriverError::VolumeExists(id))
            }
            other => Ok(other?),
        }
    }

    /// 원본 `src`를 변환해 새 볼륨 파일로 만든다.
    async fn import_from(
        &self,
        pool: &StoragePool,
        id: Uuid,
        src: ImportSource<'_>,
        format: ImageFormat,
    ) -> Result<PathBuf, DriverError> {
        let path = self.file_path(pool, id, format)?;
        // 암호화 볼륨(계획 103-3)은 대상에 문구를 붙여 암호화로 쓰고, 암호화 풀 백업 체인은 원본 문구로 연다.
        let target = luks::SecretFile::for_key(luks::volume_key(id)?.as_ref())?;
        let source = match src {
            ImportSource::Chain(_) => luks::SecretFile::for_key(luks::source_key().as_ref())?,
            _ => None,
        };
        let mut from =
            src.args_keyed(target.is_none().then(|| fmt_name(format)), source.as_ref())?;
        if let Some(t) = &target {
            let at = from.len() - 1;
            from.splice(at..at, luks::target_args(format, t)?);
        }
        if self.exists(pool, &path).await? {
            return Err(DriverError::VolumeExists(id));
        }
        let mut before = vec!["convert", "-q"];
        before.extend(from.iter().map(String::as_str));
        self.write_new(pool, id, &path, &before, &[]).await?;
        Ok(path)
    }

    /// 이름이 `opl-`로 시작하는 dirty bitmap을 모두 지운다([`Image::remove_backup_bitmaps`]).
    async fn remove_backup_bitmaps(
        &self,
        path: &Path,
        format: ImageFormat,
        id: Uuid,
    ) -> Result<(), DriverError> {
        self.keyed_image(path, format, id)?
            .remove_backup_bitmaps()
            .await
    }
}

/// 가져올 원본([`Storage::import_volume`], [`Storage::import_chain`])
#[derive(Debug, Clone, Copy)]
enum ImportSource<'a> {
    /// 이미지 파일 하나
    File(&'a Path, SourceFormat),
    /// 증분 백업 체인: qcow2 백업 파일들(자식부터 전체 백업까지). 파일 헤더에는 backing이 없다.
    Chain(&'a [PathBuf]),
    /// 유닉스 소켓 NBD 내보내기(소켓, 내보내기 이름) — 저장소 백업(계획 68)
    Nbd(&'a Path, &'a str),
}

impl ImportSource<'_> {
    /// `qemu-img convert`(`out_format`이 있으면 `-O`)와 `info`가 원본을 여는 인자. 파일은 `-f 형식
    /// [-O 형식] 경로`, 체인은 `[-O 형식] json:{…}`이다.
    fn args(&self, out_format: Option<&str>) -> Result<Vec<String>, DriverError> {
        self.args_keyed(out_format, None)
    }

    /// [`args`](Self::args). 체인이 암호화 풀 백업이면 `key`(그 문구의 비밀 파일 — 계획 103-3)로 층마다 연다.
    fn args_keyed(
        &self,
        out_format: Option<&str>,
        key: Option<&luks::SecretFile>,
    ) -> Result<Vec<String>, DriverError> {
        let out = out_format.map(|f| ["-O".to_string(), f.to_string()]);
        match *self {
            ImportSource::File(path, format) => {
                require_absolute(path)?;
                let mut args = vec!["-f".to_string(), src_fmt_name(format).to_string()];
                args.extend(out.into_iter().flatten());
                args.push(path_str(path)?.to_string());
                Ok(args)
            }
            ImportSource::Chain(files) => {
                let mut args: Vec<String> = match key {
                    Some(k) => vec!["--object".into(), k.object()?],
                    None => Vec::new(),
                };
                args.extend(out.into_iter().flatten());
                args.push(chain_json_keyed(files, key.is_some())?);
                Ok(args)
            }
            ImportSource::Nbd(socket, export) => {
                let mut args: Vec<String> = out.into_iter().flatten().collect();
                args.push(nbd_json(socket, export)?);
                Ok(args)
            }
        }
    }
}

/// 백업 체인(자식부터)을 이미지 하나로 여는 `json:` 원본. 부모를 `backing`으로 명시하고 맨
/// 끝(전체 백업)은 `backing: null`이다. 파일 헤더의 backing file은 따르지 않는다.
fn chain_json(files: &[PathBuf]) -> Result<String, DriverError> {
    chain_json_keyed(files, false)
}

/// [`chain_json`]. `keyed`면 층마다 암호화 qcow2의 문구 secret([`luks::SECRET_ID`])을 붙인다(암호화 풀 백업).
fn chain_json_keyed(files: &[PathBuf], keyed: bool) -> Result<String, DriverError> {
    if files.is_empty() {
        return Err(DriverError::InvalidSpec("backup chain is empty".into()));
    }
    let mut image = Value::Null;
    for file in files.iter().rev() {
        require_absolute(file)?;
        image = serde_json::json!({
            "driver": "qcow2",
            "file": { "driver": "file", "filename": path_str(file)? },
            "backing": image,
        });
        if keyed {
            image["encrypt"] = serde_json::json!({ "key-secret": luks::SECRET_ID });
        }
    }
    Ok(format!("json:{image}"))
}

/// 유닉스 소켓 NBD 내보내기를 여는 `json:` 원본(읽기 전용)
fn nbd_json(socket: &Path, export: &str) -> Result<String, DriverError> {
    require_absolute(socket)?;
    let image = serde_json::json!({
        "driver": "nbd",
        "server": { "type": "unix", "path": path_str(socket)? },
        "export": export,
    });
    Ok(format!("json:{image}"))
}

/// 백업 체인 `files`(자식부터, 하나면 전체 백업)를 `qemu-nbd`로 유닉스 소켓 `socket`에 읽기 전용으로 내보낸다(옛 백업
/// 옮기기 — 계획 68 설계 §12.2). 부모는 [`chain_json`]처럼 순서로만 잇는다(파일 헤더의 backing은 따르지 않는다).
/// `size_bytes`는 디스크 가상 크기다.
pub async fn nbd_chain_source(
    qemu_nbd: &Path,
    files: &[PathBuf],
    size_bytes: u64,
    socket: &Path,
) -> Result<NbdSource, DriverError> {
    let mut args = vec![
        "--read-only".to_string(),
        "--persistent".into(),
        "--shared=0".into(),
        format!("--socket={}", path_str(socket)?),
    ];
    args.push(chain_json(files)?);
    spawn_nbd(qemu_nbd, args, socket, size_bytes).await
}

/// `qemu-img`를 돌려 표준 출력을 돌려준다. 실패하면 stderr를 담은 `ToolFailed`.
/// 라이브 복원 오버레이(계획 68 §11.2): 가상 크기 `size`의 빈 qcow2를 `path`에 만든다(헤더에 backing 없음 — backing은
/// QEMU 명령줄에서만). 이미 있으면 그대로 둔다(게스트가 쓴 블록이 들어 있다).
pub async fn create_overlay(qemu_img: &Path, path: &Path, size: u64) -> Result<(), DriverError> {
    if tokio::fs::try_exists(path).await? {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let tmp = path.with_extension("tmp");
    let tmp_str = tmp.to_string_lossy().into_owned();
    let size = size.to_string();
    run_qemu_img(qemu_img, &["create", "-q", "-f", "qcow2", &tmp_str, &size]).await?;
    tokio::fs::rename(&tmp, path).await?;
    Ok(())
}

/// `qemu-img convert`의 진행 알림(0~100, 퍼센트). [`with_convert_progress`]로 건다.
pub type ConvertProgress = Arc<dyn Fn(f64) + Send + Sync>;

tokio::task_local! {
    static CONVERT_PROGRESS: ConvertProgress;
}

/// `f` 안에서 도는 `qemu-img convert`가 `-q` 대신 `-p`로 돌며 진행을 `report`로 알린다(계획 77-8 — 올린 이미지의
/// 변환 진행). 백엔드(디렉터리·LVM·ZFS·RBD)마다 따로 고치지 않고 같은 future 안의 변환에 건다. 다른 명령과 이 future
/// 밖의 변환은 그대로다.
pub async fn with_convert_progress<F: std::future::Future>(
    report: ConvertProgress,
    f: F,
) -> F::Output {
    CONVERT_PROGRESS.scope(report, f).await
}

/// `qemu-img -p`의 진행 줄(`    (12.34/100%)`)의 퍼센트
fn parse_convert_progress(line: &[u8]) -> Option<f64> {
    let line = std::str::from_utf8(line).ok()?.trim();
    let percent: f64 = line
        .strip_prefix('(')?
        .strip_suffix("/100%)")?
        .parse()
        .ok()?;
    (0.0..=100.0).contains(&percent).then_some(percent)
}

/// 진행을 알리며 `qemu-img convert`를 돌린다: `-q`를 빼고 `-p`를 넣어 표준 출력의 진행 줄(`\r`로 나뉨)을 읽는다.
async fn run_convert_with_progress(
    qemu_img: &Path,
    args: &[&str],
    report: ConvertProgress,
) -> Result<Vec<u8>, DriverError> {
    use tokio::io::AsyncReadExt;

    let mut args: Vec<&str> = args.iter().copied().filter(|a| *a != "-q").collect();
    args.insert(1, "-p");
    let mut child = tokio::process::Command::new(qemu_img)
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let errors = async {
        let mut text = Vec::new();
        stderr.read_to_end(&mut text).await.map(|_| text)
    };
    let progress = async {
        let mut buf = [0u8; 512];
        let mut line = Vec::new();
        loop {
            let n = stdout.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if b == b'\r' || b == b'\n' {
                    if let Some(p) = parse_convert_progress(&line) {
                        report(p);
                    }
                    line.clear();
                } else {
                    line.push(b);
                }
            }
        }
        if let Some(p) = parse_convert_progress(&line) {
            report(p);
        }
        Ok::<_, std::io::Error>(())
    };
    let (errors, progress) = tokio::join!(errors, progress);
    let status = child.wait().await?;
    let errors = errors?;
    progress?;
    if !status.success() {
        return Err(DriverError::ToolFailed {
            tool: "qemu-img",
            stderr: String::from_utf8_lossy(&errors).trim().to_string(),
        });
    }
    Ok(Vec::new())
}

async fn run_qemu_img(qemu_img: &Path, args: &[&str]) -> Result<Vec<u8>, DriverError> {
    if args.first() == Some(&"convert")
        && let Ok(report) = CONVERT_PROGRESS.try_with(Arc::clone)
    {
        return run_convert_with_progress(qemu_img, args, report).await;
    }
    let out = qemu_img_output(qemu_img, args).await?;
    if !out.status.success() {
        return Err(DriverError::ToolFailed {
            tool: "qemu-img",
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    Ok(out.stdout)
}

async fn qemu_img_output(
    qemu_img: &Path,
    args: &[&str],
) -> Result<std::process::Output, DriverError> {
    Ok(tokio::process::Command::new(qemu_img)
        .args(args)
        .stdin(std::process::Stdio::null())
        // 호출자가 취소하면 qemu-img도 끝낸다.
        .kill_on_drop(true)
        .output()
        .await?)
}

/// 가져올 원본 `src`의 가상 크기(`qemu-img info`). 블록 풀은 이 크기로 볼륨을 만든 뒤 써 넣는다.
async fn source_virtual_size(qemu_img: &Path, src: ImportSource<'_>) -> Result<u64, DriverError> {
    let mut args = vec!["info".to_string(), "--output=json".to_string()];
    args.extend(src.args(None)?);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = tokio::time::timeout(INFO_TIMEOUT, run_qemu_img(qemu_img, &args))
        .await
        .map_err(|_| DriverError::Timeout("qemu-img info"))??;
    serde_json::from_slice::<Value>(&out)
        .ok()
        .and_then(|json| json.get("virtual-size").and_then(Value::as_u64))
        .ok_or_else(|| DriverError::ToolFailed {
            tool: "qemu-img",
            stderr: "info output has no virtual-size".into(),
        })
}

/// `qemu-img convert`가 `src`를 읽어 `out_format`으로 쓰게 하는 인자. 출력 경로는 뒤에 붙인다.
/// 대상을 옵션 문자열로 줄 때(`--target-image-opts`, RBD 이미지)는 형식도 그 안에 있으므로
/// `out_format`이 `None`이다(`-O`를 함께 쓰면 qemu-img가 거부한다). RBD 원본은 옵션
/// 문자열(`--image-opts`)로 연다. `force_share`면 실행 중인 VM이 쥔 이미지의 잠금을 무시하고
/// 읽는다(`-U`).
/// `key`(원본이 암호화 볼륨이면 그 문구의 비밀 파일 — 계획 103)가 있으면 `--object`로 넘기고 원본은 옵션 문자열로 연다.
fn convert_from(
    src: &VolumeSource,
    force_share: bool,
    out_format: Option<ImageFormat>,
    key: Option<&luks::SecretFile>,
) -> Result<Vec<String>, DriverError> {
    let mut args = match (&src.rbd, key) {
        (_, Some(key)) => vec!["--object".to_string(), key.object()?, "--image-opts".into()],
        (Some(_), None) => vec!["--image-opts".to_string()],
        (None, None) => vec!["-f".to_string(), fmt_name(src.format).to_string()],
    };
    if force_share {
        args.push("-U".into());
    }
    // `-l`의 값은 옵션 문자열이므로 `,`를 `,,`로 쓴다. RBD 스냅샷은 옵션 문자열 안에 있다.
    if let (Some(name), None) = (&src.snapshot, &src.rbd) {
        args.push("-l".into());
        args.push(format!("snapshot.name={}", name.replace(',', ",,")));
    }
    if let Some(out_format) = out_format {
        args.push("-O".into());
        args.push(fmt_name(out_format).into());
    }
    match (&src.rbd, key) {
        (Some(image), _) => args.push(keyed(
            rbd::image_opts(image, src.snapshot.as_deref()),
            key.is_some(),
        )),
        (None, Some(_)) => args.push(format!(
            "{},file.driver={},file.filename={}",
            luks::open_opts(src.format),
            if is_block_device(&src.path) {
                "host_device"
            } else {
                "file"
            },
            path_str(&src.path)?.replace(',', ",,")
        )),
        (None, None) => args.push(path_str(&src.path)?.into()),
    }
    Ok(args)
}

/// 암호화 연결 복제(계획 103-3)의 기반 층 문구: 파일 qcow2 원본의 헤더가 가리키는 기반(`{기반 id}.{형식}`)이 암호화 볼륨이면
/// 그 비밀 파일. 이것 없이는 꺼진 복사·내보내기의 qemu-img가 기반을 열지 못한다(계획 145 보안 검토 낮음). 비밀 파일은 명령이
/// 끝날 때까지 쥔다.
pub struct BackingKey {
    secret: luks::SecretFile,
    /// 원본 옵션 문자열에 더할 키(기반이 qcow2면 `backing.encrypt.key-secret`, raw LUKS면 `backing.key-secret`)
    opt: &'static str,
}

impl BackingKey {
    /// `src`의 기반이 암호화 볼륨이면 그 문구. RBD·블록 장치·raw 원본은 연결 복제가 아니고, 문구 찾기가 없으면 암호화
    /// 볼륨도 없다(헤더를 읽지 않는다).
    pub async fn of(qemu_img: &Path, src: &VolumeSource) -> Result<Option<Self>, DriverError> {
        if src.rbd.is_some()
            || src.format != ImageFormat::Qcow2
            || is_block_device(&src.path)
            || !luks::volume_keys_set()
        {
            return Ok(None);
        }
        let info = Image {
            qemu_img,
            path: &src.path,
            format: src.format,
            block: false,
            key: None,
        }
        .info()
        .await?;
        let Some(base) = info
            .get("backing-filename")
            .and_then(Value::as_str)
            .and_then(|f| Path::new(f).file_stem()?.to_str()?.parse::<Uuid>().ok())
        else {
            return Ok(None);
        };
        let Some(secret) = luks::SecretFile::for_key(luks::volume_key(base)?.as_ref())? else {
            return Ok(None);
        };
        let opt = match info.get("backing-filename-format").and_then(Value::as_str) {
            Some("raw") => "backing.key-secret",
            _ => "backing.encrypt.key-secret",
        };
        Ok(Some(Self { secret, opt }))
    }

    /// [`convert_from`]의 인자(원본이 마지막)에 기반 문구를 붙인다: `--object`를 앞에 넣고 원본 옵션 문자열에 기반의
    /// key-secret을 더한다. 원본이 평문이면 원본도 옵션 문자열로 연다.
    fn apply(&self, from: &mut Vec<String>, src: &VolumeSource) -> Result<(), DriverError> {
        if src.key.is_none() {
            let at = from.iter().position(|a| a == "-f").ok_or_else(|| {
                DriverError::InvalidSpec("the volume source has no format".into())
            })?;
            from.splice(at..at + 2, ["--image-opts".to_string()]);
            let last = from.len() - 1;
            from[last] = image_opts(&src.path, src.format)?;
        }
        let last = from.len() - 1;
        from[last].push_str(&format!(",{}={}", self.opt, luks::BACKING_SECRET_ID));
        from.splice(
            0..0,
            [
                "--object".to_string(),
                self.secret.object_as(luks::BACKING_SECRET_ID)?,
            ],
        );
        Ok(())
    }
}

/// RBD 옵션 문자열(`driver=raw,…`)을 암호화 볼륨(`driver=luks,key-secret=sec0,…`)으로 바꾼다(`keyed`일 때만).
fn keyed(rbd_opts: String, keyed: bool) -> String {
    match rbd_opts.strip_prefix("driver=raw") {
        Some(rest) if keyed => format!("{}{rest}", luks::open_opts(ImageFormat::Raw)),
        _ => rbd_opts,
    }
}

fn is_block_device(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    std::fs::metadata(path).is_ok_and(|m| m.file_type().is_block_device())
}

/// `qemu-nbd`가 읽기 전용으로 내보낸 볼륨(꺼진 VM의 저장소 백업 — 계획 68 설계 §8.2). drop되면 `qemu-nbd`를 끝내고
/// 소켓을 지운다.
#[derive(Debug)]
pub struct NbdSource {
    /// `qemu-nbd`(없으면 시험의 같은 프로세스 서버 — `guard`가 쥔다)
    child: Option<tokio::process::Child>,
    guard: Option<tokio::sync::oneshot::Sender<()>>,
    /// 유닉스 소켓
    pub socket: PathBuf,
    /// 내보내기 이름(`qemu-nbd`의 기본 — 빈 이름)
    pub export: String,
    /// 읽을 내용의 가상 크기
    pub size_bytes: u64,
}

impl Drop for NbdSource {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.start_kill();
        }
        let _ = std::fs::remove_file(&self.socket);
    }
}

impl NbdSource {
    /// 같은 프로세스 안의 서버(시험의 가짜 스토리지): `guard`를 버리면 서버가 멈춘다.
    pub fn in_process(
        socket: PathBuf,
        size_bytes: u64,
        guard: tokio::sync::oneshot::Sender<()>,
    ) -> Self {
        NbdSource {
            child: None,
            guard: Some(guard),
            socket,
            export: String::new(),
            size_bytes,
        }
    }

    /// `qemu-nbd`를 끝내고 기다린다([`stop_server`]).
    pub async fn close(mut self) {
        if let Some(child) = self.child.take() {
            stop_server(child).await;
        }
        self.guard.take();
    }
}

/// `qemu-nbd`가 볼륨 원본 `src`([`Storage::volume_source`])를 여는 인자: 파일·블록 장치는 `--image-opts`로 형식과
/// 원본 드라이버(`file`·`host_device`)를 정하고 잠금을 끈다(`qemu-img -U`와 같은 뜻 — 백업은 VM 잠금 안에서 읽는다).
/// qcow2 내부 스냅샷은 `-l`, RBD는 그 옵션 문자열이다.
/// 암호화 볼륨(`key` — 계획 103)은 문구를 `--object`로 넘기고 형식 드라이버를 LUKS로 연다.
fn nbd_source_args(
    src: &VolumeSource,
    block: bool,
    key: Option<&luks::SecretFile>,
) -> Result<Vec<String>, DriverError> {
    let mut args = vec![];
    if let Some(key) = key {
        args.extend(["--object".to_string(), key.object()?]);
    }
    match &src.rbd {
        Some(image) => {
            args.push("--image-opts".into());
            args.push(keyed(
                rbd::image_opts(image, src.snapshot.as_deref()),
                key.is_some(),
            ));
        }
        None => {
            require_absolute(&src.path)?;
            if let Some(name) = &src.snapshot {
                args.push(format!(
                    "--load-snapshot=snapshot.name={}",
                    name.replace(',', ",,")
                ));
            }
            args.push("--image-opts".into());
            let driver = match key {
                Some(_) => luks::open_opts(src.format),
                None => format!("driver={}", fmt_name(src.format)),
            };
            args.push(format!(
                "{driver},file.driver={},file.filename={},file.locking=off",
                if block { "host_device" } else { "file" },
                path_str(&src.path)?.replace(',', ",,")
            ));
        }
    }
    Ok(args)
}

/// 볼륨 원본 `src`를 `qemu-nbd`(`qemu_nbd`)로 유닉스 소켓 `socket`(있으면 지움)에 읽기 전용으로 내보내고(여러 연결,
/// 끊겨도 계속) 답할 때까지 기다린다(30초). 실패하면 `ToolFailed`(stderr).
pub async fn nbd_source(
    qemu_nbd: &Path,
    src: &VolumeSource,
    socket: &Path,
) -> Result<NbdSource, DriverError> {
    use std::os::unix::fs::FileTypeExt;
    let block = src.rbd.is_none()
        && std::fs::metadata(&src.path).is_ok_and(|m| m.file_type().is_block_device());
    let mut args = vec![
        "--read-only".to_string(),
        "--persistent".into(),
        "--shared=0".into(),
        format!("--socket={}", path_str(socket)?),
    ];
    // qemu-nbd는 뜰 때 비밀 파일을 읽는다: 답한 뒤 지운다.
    let key = luks::SecretFile::for_key(src.key.as_ref())?;
    args.extend(nbd_source_args(src, block, key.as_ref())?);
    spawn_nbd(qemu_nbd, args, socket, src.size_bytes).await
}

/// `qemu-nbd args`를 띄우고(남은 소켓 `socket`은 지운다) 답할 때까지 기다린다(30초).
async fn spawn_nbd(
    qemu_nbd: &Path,
    args: Vec<String>,
    socket: &Path,
    size_bytes: u64,
) -> Result<NbdSource, DriverError> {
    let child = spawn_qemu_nbd(qemu_nbd, args, socket).await?;
    Ok(NbdSource {
        child: Some(child),
        guard: None,
        socket: socket.to_path_buf(),
        export: String::new(),
        size_bytes,
    })
}

/// `qemu-nbd args`를 띄우고(남은 소켓 `socket`은 지운다) 답할 때까지 기다린다(30초). 실패하면 프로세스를 끝낸다.
async fn spawn_qemu_nbd(
    qemu_nbd: &Path,
    args: Vec<String>,
    socket: &Path,
) -> Result<tokio::process::Child, DriverError> {
    match std::fs::remove_file(socket) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    // 소켓 디렉터리(새 데이터 디렉터리면 아직 없다 — qemu-nbd는 만들지 않는다). 소켓만 두므로 opld만 들어간다.
    if let Some(dir) = socket.parent() {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    let child = tokio::process::Command::new(qemu_nbd)
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| DriverError::ToolFailed {
            tool: "qemu-nbd",
            stderr: format!("{}: {e}", qemu_nbd.display()),
        })?;
    let mut child = child;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        if orbivisor_store::nbd::NbdClient::list(socket).await.is_ok() {
            return Ok(child);
        }
        if let Some(status) = child.try_wait()? {
            let mut stderr = String::new();
            if let Some(mut e) = child.stderr.take() {
                use tokio::io::AsyncReadExt;
                let _ = e.read_to_string(&mut stderr).await;
            }
            let _ = std::fs::remove_file(socket);
            return Err(DriverError::ToolFailed {
                tool: "qemu-nbd",
                stderr: format!("{status}: {}", stderr.trim()),
            });
        }
        if tokio::time::Instant::now() >= deadline {
            let _ = child.start_kill();
            let _ = std::fs::remove_file(socket);
            return Err(DriverError::Timeout("qemu-nbd to listen"));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// `qemu-nbd`를 SIGTERM으로 끝내 이미지를 닫게 한다(30초 안에 끝나지 않으면 SIGKILL). 바로 죽이면 Ceph가 30초 동안 그 클라이언트의
/// 답을 기다려, 그 이미지의 다음 스냅샷과 그것을 찍는 VM의 쓰기가 함께 멈춘다.
async fn stop_server(mut child: tokio::process::Child) {
    if let Some(pid) = child.id().and_then(|p| i32::try_from(p).ok()) {
        // SAFETY: 우리가 띄운 자식 프로세스에 보내는 신호다.
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
    if tokio::time::timeout(Duration::from_secs(30), child.wait())
        .await
        .is_err()
    {
        let _ = child.kill().await;
    }
}

/// 쓰기로 연 볼륨의 NBD 내보내기(계획 72 VMware 이전의 대상 — 설계 §9.1). 연결 하나로 쓰고 [`NbdTarget::close`] 전에
/// `FLUSH`한다. drop되면 서버를 끝내고 소켓을 지운다.
pub struct NbdTarget {
    /// `qemu-nbd`(없으면 시험의 같은 프로세스 서버 — `guard`가 쥔다)
    child: Option<tokio::process::Child>,
    guard: Option<Box<dyn std::any::Any + Send + Sync>>,
    /// 유닉스 소켓
    pub socket: PathBuf,
    /// 내보내기 이름(`qemu-nbd`의 기본 — 빈 이름)
    pub export: String,
    /// 볼륨의 가상 크기
    pub size_bytes: u64,
}

impl std::fmt::Debug for NbdTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NbdTarget")
            .field("socket", &self.socket)
            .field("export", &self.export)
            .field("size_bytes", &self.size_bytes)
            .finish_non_exhaustive()
    }
}

impl NbdTarget {
    /// 같은 프로세스 안의 서버(시험의 가짜 스토리지): `guard`를 버리면 서버가 멈춘다.
    pub fn in_process(
        socket: PathBuf,
        export: impl Into<String>,
        size_bytes: u64,
        guard: Box<dyn std::any::Any + Send + Sync>,
    ) -> Self {
        NbdTarget {
            child: None,
            guard: Some(guard),
            socket,
            export: export.into(),
            size_bytes,
        }
    }

    /// 서버를 끝내고 기다린 뒤([`stop_server`]) 소켓을 지운다. 쓴 내용은 그 전에 클라이언트가 `FLUSH`했다.
    pub async fn close(mut self) {
        if let Some(child) = self.child.take() {
            stop_server(child).await;
        }
        self.guard.take();
        let _ = std::fs::remove_file(&self.socket);
    }
}

impl Drop for NbdTarget {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.start_kill();
        }
        let _ = std::fs::remove_file(&self.socket);
    }
}

/// `qemu-nbd`가 볼륨 `src`를 쓰기로 여는 인자: 연결 하나(`--shared=1`, 띄웠는지 보는 탐침이 끊긴 뒤에도 남게
/// `--persistent`), 0 블록은 구멍으로(`--detect-zeroes=unmap --discard=unmap` — 씬 볼륨이 씬으로 남는다). 캐시는 기본
/// (writeback)이고 클라이언트의 `FLUSH`가 내려 쓴다(`cache=none`·`aio=native`는 O_DIRECT를 받지 않는 파일 시스템에서
/// 열리지 않는다). 파일·블록 장치는 형식과 원본 드라이버를 정하고, RBD는 그 옵션 문자열이다. 스냅샷에는 쓸 수 없다.
fn nbd_target_args(
    src: &VolumeSource,
    socket: &Path,
    block: bool,
    key: Option<&luks::SecretFile>,
) -> Result<Vec<String>, DriverError> {
    if src.snapshot.is_some() {
        return Err(DriverError::InvalidSpec(
            "cannot write to a volume snapshot".into(),
        ));
    }
    let mut args = vec![
        "--shared=1".to_string(),
        "--persistent".into(),
        "--discard=unmap".into(),
        "--detect-zeroes=unmap".into(),
        format!("--socket={}", path_str(socket)?),
    ];
    // 암호화 볼륨(계획 103)은 문구를 `--object`로 넘기고 LUKS로 연다.
    if let Some(key) = key {
        args.extend(["--object".to_string(), key.object()?]);
    }
    args.push("--image-opts".into());
    match &src.rbd {
        Some(image) => args.push(keyed(rbd::image_opts(image, None), key.is_some())),
        None => {
            require_absolute(&src.path)?;
            let driver = match key {
                Some(_) => luks::open_opts(src.format),
                None => format!("driver={}", fmt_name(src.format)),
            };
            args.push(format!(
                "{driver},file.driver={},file.filename={}",
                if block { "host_device" } else { "file" },
                path_str(&src.path)?.replace(',', ",,")
            ));
        }
    }
    Ok(args)
}

/// 볼륨 `src`([`Storage::volume_source`], 스냅샷 없이)를 `qemu-nbd`(`qemu_nbd`)로 유닉스 소켓 `socket`(있으면 지움)에
/// **쓰기로** 내보내고 답할 때까지 기다린다(30초). 실패하면 `ToolFailed`(stderr).
pub async fn nbd_target(
    qemu_nbd: &Path,
    src: &VolumeSource,
    socket: &Path,
) -> Result<NbdTarget, DriverError> {
    use std::os::unix::fs::FileTypeExt;
    let block = src.rbd.is_none()
        && std::fs::metadata(&src.path).is_ok_and(|m| m.file_type().is_block_device());
    let key = luks::SecretFile::for_key(src.key.as_ref())?;
    let args = nbd_target_args(src, socket, block, key.as_ref())?;
    let child = spawn_qemu_nbd(qemu_nbd, args, socket).await?;
    drop(key);
    Ok(NbdTarget {
        child: Some(child),
        guard: None,
        socket: socket.to_path_buf(),
        export: String::new(),
        size_bytes: src.size_bytes,
    })
}

/// [`Storage::write_to_nbd`]의 `qemu-img convert` 인자(계획 90-8): `-n`(대상은 만들어 둔 NBD 내보내기), 새 볼륨이면
/// `--target-is-zero`(0인 부분을 쓰지 않음 — 씬 유지), `-t writeback`(끝에 `FLUSH`를 보내 대상 `qemu-nbd`가 내려 쓴다 —
/// convert의 기본 `unsafe`는 보내지 않는다), 대상은 옵션 문자열 `driver=nbd,server.type=unix,…`(형식이 그 안에 있어 `-O`
/// 없음 — 날 바이트). 원본을 여는 인자는 복사와 같다(잠금을 무시하지 않음 — 꺼진 VM).
pub fn nbd_convert_args(
    src: &VolumeSource,
    socket: &Path,
    export: &str,
    target_is_zero: bool,
    key: Option<&luks::SecretFile>,
    backing: Option<&BackingKey>,
) -> Result<Vec<String>, DriverError> {
    let mut args: Vec<String> = vec!["convert".into(), "-q".into(), "-n".into()];
    if target_is_zero {
        args.push("--target-is-zero".into());
    }
    args.extend([
        "-t".into(),
        "writeback".into(),
        "--target-image-opts".into(),
    ]);
    let mut from = convert_from(src, false, None, key)?;
    if let Some(b) = backing {
        b.apply(&mut from, src)?;
    }
    args.extend(from);
    let mut target = format!(
        "driver=nbd,server.type=unix,server.path={}",
        path_str(socket)?.replace(',', ",,")
    );
    if !export.is_empty() {
        target.push_str(&format!(",export={}", export.replace(',', ",,")));
    }
    args.push(target);
    Ok(args)
}

/// 볼륨 원본 `src`를 `qemu-img convert`(`qemu_img`)로 유닉스 소켓 `socket`의 NBD 내보내기 `export`에 쓴다
/// ([`nbd_convert_args`]). 실패하면 `ToolFailed`(stderr).
pub async fn convert_to_nbd(
    qemu_img: &Path,
    src: &VolumeSource,
    socket: &Path,
    export: &str,
    target_is_zero: bool,
) -> Result<(), DriverError> {
    let key = luks::SecretFile::for_key(src.key.as_ref())?;
    let backing = BackingKey::of(qemu_img, src).await?;
    let args = nbd_convert_args(
        src,
        socket,
        export,
        target_is_zero,
        key.as_ref(),
        backing.as_ref(),
    )?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    run_qemu_img(qemu_img, &args).await.map(|_| ())
}

/// [`Storage::export_volume`]: `qemu-img convert -c -O qcow2`로 `{dest}.part`에 쓰고(`-t writeback`:
/// 닫을 때 디스크에 내려 쓴다) `dest`로 이름을 바꾼다. 파일시스템 호출은 [`on_pool`]로 한다(백업 풀이
/// 멈춘 NFS일 수 있다).
async fn export_to(
    qemu_img: &Path,
    src: &VolumeSource,
    force_share: bool,
    dest: &Path,
) -> Result<(), DriverError> {
    require_absolute(dest)?;
    let mut part = dest.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let key = luks::SecretFile::for_key(src.key.as_ref())?;
    // 암호화 볼륨(계획 103-3)은 같은 문구로 암호화한 qcow2로 쓴다. qemu-img는 압축과 암호화를 함께 하지 못해 압축하지 않는다.
    let out = key.is_none().then_some(ImageFormat::Qcow2);
    let mut from = convert_from(src, force_share, out, key.as_ref())?;
    let backing = BackingKey::of(qemu_img, src).await?;
    if let Some(b) = &backing {
        b.apply(&mut from, src)?;
    }
    let target = match &src.key {
        Some(k) => {
            let t = luks::SecretFile::write(k)?;
            let at = from.len() - 1;
            from.splice(at..at, luks::target_args(ImageFormat::Qcow2, &t)?);
            Some(t)
        }
        None => None,
    };
    let mut args = vec!["convert", "-q", "-t", "writeback"];
    if target.is_none() {
        args.insert(2, "-c");
    }
    args.extend(from.iter().map(String::as_str));
    args.push(path_str(&part)?);
    let dir = dest.parent().unwrap_or(dest);
    let written = match run_qemu_img(qemu_img, &args).await {
        Ok(_) => {
            let (from, to) = (part.clone(), dest.to_path_buf());
            on_pool(FS_TIMEOUT, dir, move || std::fs::rename(from, to))
                .await
                .and_then(|r| Ok(r?))
        }
        Err(e) => Err(e),
    };
    if written.is_err() {
        let _ = on_pool(FS_TIMEOUT, dir, move || std::fs::remove_file(part)).await;
    }
    written
}

/// [`Storage::export_vmdk`]: `qemu-img convert -O vmdk -o subformat=streamOptimized,…`로 `{dest}.part`에 쓰고(`-t
/// writeback`) `dest`로 이름을 바꾼다. streamOptimized는 grain마다 deflate로 압축하므로 `-c`는 쓰지 않는다. 실행 중인 VM은
/// 내보내지 않으므로 잠금을 지킨다(`-U` 없음 — 그새 VM을 켜면 둘 중 하나가 잠금에 막힌다).
async fn export_vmdk_to(
    qemu_img: &Path,
    src: &VolumeSource,
    dest: &Path,
    hw_version: u8,
) -> Result<(), DriverError> {
    require_absolute(dest)?;
    let mut part = dest.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let key = luks::SecretFile::for_key(src.key.as_ref())?;
    let mut from = convert_from(src, false, None, key.as_ref())?;
    let backing = BackingKey::of(qemu_img, src).await?;
    if let Some(b) = &backing {
        b.apply(&mut from, src)?;
    }
    // 원본(경로·이미지 옵션)은 마지막이다. 출력 형식과 옵션을 그 앞에 둔다.
    let source = from
        .pop()
        .ok_or_else(|| DriverError::InvalidSpec("the volume source has no path".into()))?;
    let options = format!("subformat=streamOptimized,adapter_type=lsilogic,hwversion={hw_version}");
    let mut args = vec!["convert", "-q", "-t", "writeback"];
    args.extend(from.iter().map(String::as_str));
    args.extend(["-O", "vmdk", "-o", options.as_str(), source.as_str()]);
    args.push(path_str(&part)?);
    let dir = dest.parent().unwrap_or(dest);
    let written = match run_qemu_img(qemu_img, &args).await {
        Ok(_) => {
            let (from, to) = (part.clone(), dest.to_path_buf());
            on_pool(FS_TIMEOUT, dir, move || std::fs::rename(from, to))
                .await
                .and_then(|r| Ok(r?))
        }
        Err(e) => Err(e),
    };
    if written.is_err() {
        let _ = on_pool(FS_TIMEOUT, dir, move || std::fs::remove_file(part)).await;
    }
    written
}

/// `f`를 blocking 스레드에서 돌린다. 멈춘 NFS에서 끝나지 않는 호출이 tokio 워커를 붙잡지 않게
/// 하고, `timeout`이 지나면 기다리지 않고 `PoolNotResponding(root)`(일시 오류)를 돌려준다.
/// 끝나지 않은 호출은 blocking 스레드에 남는다.
async fn on_pool<T: Send + 'static>(
    timeout: Duration,
    root: &Path,
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, DriverError> {
    match tokio::time::timeout(timeout, tokio::task::spawn_blocking(f)).await {
        Ok(joined) => joined.map_err(|e| DriverError::Io(std::io::Error::other(e))),
        Err(_) => Err(DriverError::PoolNotResponding(root.to_path_buf())),
    }
}

/// drop되면 파일을 지운다. 실패하거나 취소돼도 임시 파일이 남지 않게 한다.
struct TempFile(PathBuf);

impl TempFile {
    /// 기다려서 지운다. 결과는 보지 않는다.
    async fn remove(mut self, storage: &DirStorage, pool: &StoragePool) {
        let path = std::mem::take(&mut self.0);
        let _ = storage
            .on_pool(pool, move || std::fs::remove_file(path))
            .await;
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        // `remove`로 이미 지웠다.
        if self.0.as_os_str().is_empty() {
            return;
        }
        // 취소된 경우. 멈춘 NFS에서 워커를 붙잡지 않게 blocking 스레드에서 지운다.
        let path = std::mem::take(&mut self.0);
        let remove = move || {
            let _ = std::fs::remove_file(path);
        };
        match tokio::runtime::Handle::try_current() {
            Ok(rt) => drop(rt.spawn_blocking(remove)),
            Err(_) => remove(),
        }
    }
}

/// qemu-img는 상대 경로를 `json:{...}`, `nbd:` 같은 프로토콜로 해석할 수 있으므로 절대 경로만 받는다.
fn require_absolute(p: &Path) -> Result<(), DriverError> {
    if p.is_absolute() {
        Ok(())
    } else {
        Err(DriverError::InvalidSpec(format!(
            "path must be absolute: {p:?}"
        )))
    }
}

pub(crate) fn fmt_name(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Qcow2 => "qcow2",
        ImageFormat::Raw => "raw",
    }
}

/// `--image-opts`로 줄 옵션 문자열. `qemu-img snapshot`은 QEMU 8.2에서 `-f`를 받지 않으므로
/// 형식을 추측하지 않게 드라이버를 이렇게 정한다. 옵션 값 안의 `,`는 `,,`로 쓴다.
fn image_opts(path: &Path, format: ImageFormat) -> Result<String, DriverError> {
    Ok(format!(
        "driver={},file.filename={}",
        fmt_name(format),
        path_str(path)?.replace(',', ",,")
    ))
}

/// qemu-img로 다루는 꺼진 이미지 하나: 파일 풀의 볼륨 파일이나 공유 LVM의 LV 장치(계획 91 §7.2 — LV 위 qcow2). 내부
/// 스냅샷·dirty bitmap의 몸을 파일 풀과 공유 LVM이 함께 쓴다.
pub(super) struct Image<'a> {
    pub qemu_img: &'a Path,
    pub path: &'a Path,
    pub format: ImageFormat,
    /// 블록 장치(`file.driver=host_device`)
    pub block: bool,
    /// 암호화 볼륨의 LUKS 문구(계획 103-3 — `--object secret`으로 넘기고 형식 드라이버에 `encrypt.key-secret`)
    pub key: Option<DiskSecret>,
}

/// 깨진 곳이 없는 qcow2 이미지의 [`Image::check`] 결과
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ImageCheck {
    /// 쓰인 클러스터 가운데 마지막의 끝(바이트)
    pub end: u64,
    /// 지금 디스크가 쓰는 자료 클러스터 수. 스냅샷만 가리키는 것과 메타데이터는 세지 않는다.
    pub clusters: u64,
}

impl Image<'_> {
    /// `--image-opts` 옵션 문자열([`image_opts`] — 블록 장치면 `file.driver=host_device`를 더한다). 암호화 볼륨은 형식
    /// 드라이버에 문구 secret을 붙인다.
    fn opts(&self) -> Result<String, DriverError> {
        let opts = match self.key {
            Some(_) => format!(
                "{},file.filename={}",
                luks::open_opts(self.format),
                path_str(self.path)?.replace(',', ",,")
            ),
            None => image_opts(self.path, self.format)?,
        };
        Ok(match self.block {
            true => format!("{opts},file.driver=host_device"),
            false => opts,
        })
    }

    /// `qemu-img args`. 암호화 볼륨이면 하위 명령 뒤에 문구의 `--object`를 넣는다(비밀 파일은 명령이 끝나면 지운다).
    async fn qemu_img(&self, args: &[&str]) -> Result<Vec<u8>, DriverError> {
        let Some(key) = &self.key else {
            return run_qemu_img(self.qemu_img, args).await;
        };
        let secret = luks::SecretFile::write(key)?;
        let object = secret.object()?;
        let mut keyed = args.to_vec();
        keyed.splice(1..1, ["--object", object.as_str()]);
        run_qemu_img(self.qemu_img, &keyed).await
    }

    /// `qemu-img check`(고치지 않는다): 자료의 끝과 쓰는 양. 오류나 깨진 곳이 있거나 끝을 알 수 없으면 실패한다. 쓰는
    /// VM이 없어야 한다.
    pub async fn check(&self) -> Result<ImageCheck, DriverError> {
        let failed = |stderr: String| DriverError::ToolFailed {
            tool: "qemu-img",
            stderr,
        };
        let opts = self.opts()?;
        let secret = self.key.as_ref().map(luks::SecretFile::write).transpose()?;
        let object = secret.as_ref().map(|s| s.object()).transpose()?;
        let mut args = vec!["check"];
        if let Some(object) = &object {
            args.extend(["--object", object.as_str()]);
        }
        args.extend(["--output=json", "--image-opts", opts.as_str()]);
        let out = qemu_img_output(self.qemu_img, &args).await?;
        // 3은 새는 클러스터만 있다는 뜻이다.
        if !matches!(out.status.code(), Some(0 | 3)) {
            return Err(failed(format!(
                "the image is damaged or cannot be checked: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        let json: Value = serde_json::from_slice(&out.stdout)
            .map_err(|e| failed(format!("unparseable check output: {e}")))?;
        let number = |key: &str| json.get(key).and_then(Value::as_u64);
        let bad = number("check-errors").unwrap_or(0) + number("corruptions").unwrap_or(0);
        if bad > 0 {
            return Err(failed(format!("the image has {bad} errors")));
        }
        Ok(ImageCheck {
            end: number("image-end-offset")
                .ok_or_else(|| failed("check output has no image-end-offset".into()))?,
            // 쓴 클러스터가 없으면 알리지 않는다.
            clusters: number("allocated-clusters").unwrap_or(0),
        })
    }

    /// `qemu-img info`의 JSON 출력.
    pub async fn info(&self) -> Result<Value, DriverError> {
        // -U: 실행 중인 VM이 잡고 있는 이미지 잠금을 무시하고 읽기만 한다.
        let out = self
            .qemu_img(&[
                "info",
                "-U",
                "--output=json",
                "-f",
                fmt_name(self.format),
                path_str(self.path)?,
            ])
            .await?;
        serde_json::from_slice(&out).map_err(|e| DriverError::ToolFailed {
            tool: "qemu-img",
            stderr: format!("unparseable info output: {e}"),
        })
    }

    /// 내부 스냅샷 태그들(만든 순서)
    pub async fn tags(&self) -> Result<Vec<String>, DriverError> {
        let json = self.info().await?;
        // 스냅샷이 없으면 snapshots 항목이 없다.
        let Some(snapshots) = json.get("snapshots") else {
            return Ok(Vec::new());
        };
        snapshots
            .as_array()
            .into_iter()
            .flatten()
            .map(|s| {
                s.get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .ok_or_else(|| DriverError::ToolFailed {
                        tool: "qemu-img",
                        stderr: format!("info output has a snapshot without name: {s}"),
                    })
            })
            .collect()
    }

    /// 내부 스냅샷 `tag`를 만든다. 같은 태그가 이미 있으면 `InvalidSpec`(`id`는 글에 쓰는 볼륨).
    pub async fn snapshot_create(&self, id: Uuid, tag: &str) -> Result<(), DriverError> {
        // qemu-img는 이름이 겹치는 스냅샷도 만든다.
        if self.tags().await?.iter().any(|t| t == tag) {
            return Err(DriverError::InvalidSpec(format!(
                "snapshot {tag} already exists on volume {id}"
            )));
        }
        let opts = self.opts()?;
        self.qemu_img(&["snapshot", "-q", "--image-opts", "-c", tag, &opts])
            .await?;
        Ok(())
    }

    /// 내부 스냅샷 `tag`로 되돌린다.
    pub async fn snapshot_revert(&self, tag: &str) -> Result<(), DriverError> {
        let opts = self.opts()?;
        self.qemu_img(&["snapshot", "-q", "--image-opts", "-a", tag, &opts])
            .await?;
        Ok(())
    }

    /// 내부 스냅샷 `tag`를 지운다. `-d`는 태그가 없으면 실패하므로 먼저 확인한다. 겹친 태그가 있으면 모두 지운다.
    pub async fn snapshot_delete(&self, tag: &str) -> Result<(), DriverError> {
        let count = self.tags().await?.iter().filter(|t| *t == tag).count();
        let opts = self.opts()?;
        for _ in 0..count {
            self.qemu_img(&["snapshot", "-q", "--image-opts", "-d", tag, &opts])
                .await?;
        }
        Ok(())
    }

    /// 꺼진 qcow2 볼륨의 dirty bitmap 이름들(`qemu-img info`의 `format-specific.data.bitmaps`)
    pub async fn bitmaps(&self) -> Result<Vec<String>, DriverError> {
        let json = self.info().await?;
        Ok(json
            .pointer("/format-specific/data/bitmaps")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|b| b.get("name").and_then(Value::as_str))
            .map(str::to_string)
            .collect())
    }

    /// `qemu-img bitmap {op} … {name}`. 볼륨을 쓰는 VM이 없어야 한다.
    pub async fn bitmap_op(&self, op: &str, name: &str) -> Result<(), DriverError> {
        let opts = self.opts()?;
        self.qemu_img(&["bitmap", op, "--image-opts", &opts, name])
            .await?;
        Ok(())
    }

    /// 이름이 `opl-`로 시작하는 dirty bitmap을 모두 지운다(백업 비트맵만 아니라 복제·마이그레이션 비트맵도 덮는다
    /// — 스냅샷 되돌리기·오프라인 크기 바꾸기처럼 QEMU 밖에서 디스크가 바뀌면 복제도 다음은 전체여야 한다).
    pub async fn remove_backup_bitmaps(&self) -> Result<(), DriverError> {
        for name in self.bitmaps().await? {
            if name.starts_with(BITMAP_PREFIX) {
                self.bitmap_op("--remove", &name).await?;
            }
        }
        Ok(())
    }

    /// 증분 백업의 dirty bitmap `name`만 남긴다([`Storage::set_backup_bitmap`]): 다른 백업 비트맵과 같은 이름을 지우고
    /// `name`을 새로 만든다.
    pub async fn set_backup_bitmap(&self, name: &str) -> Result<(), DriverError> {
        for other in self.bitmaps().await? {
            if is_backup_bitmap(&other) || other == name {
                self.bitmap_op("--remove", &other).await?;
            }
        }
        self.bitmap_op("--add", name).await
    }
}

fn src_fmt_name(format: SourceFormat) -> &'static str {
    match format {
        SourceFormat::Vmdk => "vmdk",
        SourceFormat::Qcow2 => "qcow2",
        SourceFormat::Raw => "raw",
    }
}

/// [`is_iso_image`]가 보는 원본 앞부분의 길이: 시스템 영역 16섹터(32 KiB) 뒤 첫 볼륨 기술자의 형식 바이트와 식별자 5바이트
pub const ISO_HEADER_LEN: usize = 16 * 2048 + 6;

/// 원본 이미지의 앞부분(`header`, [`ISO_HEADER_LEN`]바이트 이상)이 설치 매체인지: 섹터 16의 볼륨 기술자 식별자가
/// `CD001`(ISO 9660)이나 `BEA01`(UDF 볼륨 인식 순서 — Windows 설치 매체)이다. 짧으면 아니다.
pub fn is_iso_image(header: &[u8]) -> bool {
    let at = 16 * 2048 + 1;
    matches!(header.get(at..at + 5), Some(b"CD001" | b"BEA01"))
}

/// qcow2 `path`가 데이터를 다른 파일에 두면 거절한다. `qemu-img`는 그 파일을 말없이 열고 쓴다.
pub(crate) async fn refuse_external_data(path: &Path) -> Result<(), DriverError> {
    no_external_data(&read_header(path).await?)
}

async fn read_header(path: &Path) -> Result<Vec<u8>, DriverError> {
    use tokio::io::AsyncReadExt;

    let mut header = Vec::with_capacity(80);
    let file = tokio::fs::File::open(path).await?;
    file.take(80).read_to_end(&mut header).await?;
    Ok(header)
}

/// incompatible_features(빅엔디언, 72바이트부터) bit 2: 외부 데이터 파일 (version 3부터)
fn no_external_data(header: &[u8]) -> Result<(), DriverError> {
    if header.len() >= 80 && header[4..8] >= [0, 0, 0, 3][..] && header[79] & 4 != 0 {
        return Err(DriverError::InvalidSpec(
            "qcow2 image has an external data file".into(),
        ));
    }
    Ok(())
}

/// `qemu-img info`가 다른 파일이나 연결을 열기 전에 헤더만 보고 거부한다.
/// info는 보고하려고 VMDK extent와 qcow2 외부 데이터 파일을 실제로 연다.
async fn check_source_header(src: &Path, src_format: SourceFormat) -> Result<(), DriverError> {
    let header = read_header(src).await?;
    match src_format {
        // 텍스트 디스크립터는 다른 파일만 가리킬 수 있다.
        SourceFormat::Vmdk if header.starts_with(b"# Disk DescriptorFile") => {
            Err(DriverError::InvalidSpec(
                "descriptor-only VMDK cannot be imported; \
                 upload a monolithicSparse or streamOptimized VMDK"
                    .into(),
            ))
        }
        // 헤더는 빅엔디언이다. 매직이 틀리면 qemu-img가 거부한다.
        SourceFormat::Qcow2 if header.len() >= 16 && header.starts_with(b"QFI\xfb") => {
            if header[8..16] != [0; 8] {
                return Err(DriverError::InvalidSpec(
                    "qcow2 image has a backing file".into(),
                ));
            }
            no_external_data(&header)
        }
        SourceFormat::Vmdk | SourceFormat::Qcow2 | SourceFormat::Raw => Ok(()),
    }
}

/// [`Storage::check_import_source`]: 헤더를 본 뒤 `qemu-img info`로 이미지가 `src` 말고 다른 파일을
/// 참조하지 않는지 확인한다.
async fn check_image(
    qemu_img: &Path,
    src: &Path,
    src_format: SourceFormat,
) -> Result<(), DriverError> {
    require_absolute(src)?;
    check_source_header(src, src_format).await?;
    let src = path_str(src)?;
    let args = ["info", "--output=json", "-f", src_fmt_name(src_format), src];
    // 시간이 지나 future가 버려지면 kill_on_drop이 qemu-img를 끝낸다.
    let out = tokio::time::timeout(INFO_TIMEOUT, run_qemu_img(qemu_img, &args))
        .await
        .map_err(|_| DriverError::Timeout("qemu-img info"))??;
    let json: Value = serde_json::from_slice(&out).map_err(|e| DriverError::ToolFailed {
        tool: "qemu-img",
        stderr: format!("unparseable info output: {e}"),
    })?;
    // 암호화한 이미지는 열쇠 없이 쓸 수 없다(변환도 실패한다 — 까닭을 먼저 알린다). 암호화 풀 백업의 원본 문구를 받았으면
    // 받는다(계획 103-3, [`luks::with_source_key`]).
    if json["encrypted"] == Value::Bool(true) && luks::source_key().is_none() {
        return Err(DriverError::InvalidSpec("image is encrypted".into()));
    }
    // 이미지 자신과 그 하위 노드(extent 등)가 가리키는 파일이 모두 src여야 한다.
    let mut files = Vec::new();
    referenced_files(&json, &mut files);
    match files.into_iter().find(|f| f != src) {
        None => Ok(()),
        Some(other) => Err(DriverError::InvalidSpec(format!(
            "image refers to another file: {other}"
        ))),
    }
}

/// `qemu-img check`(qcow2): 끝 코드 0은 온전, 3은 누수만(쓸 수 있음 — 빈 클러스터를 잃을 뿐), 2는 손상(거절), 그 밖은 도구 실패.
async fn check_qcow2(qemu_img: &Path, src: &Path) -> Result<(), DriverError> {
    require_absolute(src)?;
    let check = tokio::process::Command::new(qemu_img)
        .args(["check", "-q", "-f", "qcow2", path_str(src)?])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(CHECK_TIMEOUT, check)
        .await
        .map_err(|_| DriverError::Timeout("qemu-img check"))??;
    match out.status.code() {
        Some(0 | 3) => Ok(()),
        Some(2) => Err(DriverError::InvalidSpec("qcow2 image is corrupt".into())),
        _ => Err(DriverError::ToolFailed {
            tool: "qemu-img",
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        }),
    }
}

/// `qemu-img check`를 기다리는 시간(큰 이미지는 메타데이터를 다 읽는다)
const CHECK_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// `qemu-img info` 출력에서 이미지가 여는(열 수 있는) 파일 이름을 모두 모은다.
fn referenced_files(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(map) => {
            for (k, v) in map {
                match (k.as_str(), v) {
                    (
                        "filename" | "backing-filename" | "full-backing-filename" | "data-file",
                        Value::String(f),
                    ) => out.push(f.clone()),
                    _ => referenced_files(v, out),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|v| referenced_files(v, out)),
        _ => {}
    }
}

fn path_str(p: &Path) -> Result<&str, DriverError> {
    p.to_str()
        .ok_or_else(|| DriverError::InvalidSpec(format!("path is not UTF-8: {p:?}")))
}

#[async_trait]
impl Storage for DirStorage {
    async fn create_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        size_bytes: u64,
        format: ImageFormat,
    ) -> Result<PathBuf, DriverError> {
        let path = self.file_path(pool, id, format)?;
        if self.exists(pool, &path).await? {
            return Err(DriverError::VolumeExists(id));
        }
        let size = size_bytes.to_string();
        self.write_new(
            pool,
            id,
            &path,
            &["create", "-q", "-f", fmt_name(format)],
            &[&size],
        )
        .await?;
        Ok(path)
    }

    async fn create_encrypted_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        size_bytes: u64,
        format: ImageFormat,
        key: &DiskSecret,
    ) -> Result<PathBuf, DriverError> {
        let path = self.file_path(pool, id, format)?;
        if self.exists(pool, &path).await? {
            return Err(DriverError::VolumeExists(id));
        }
        let secret = luks::SecretFile::write(key)?;
        let before = luks::create_args(format, None, &secret)?;
        let before: Vec<&str> = before.iter().map(String::as_str).collect();
        let size = size_bytes.to_string();
        self.write_new(pool, id, &path, &before, &[&size]).await?;
        Ok(path)
    }

    async fn import_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        src: &Path,
        src_format: SourceFormat,
        format: ImageFormat,
    ) -> Result<PathBuf, DriverError> {
        self.import_from(pool, id, ImportSource::File(src, src_format), format)
            .await
    }

    async fn import_chain(
        &self,
        pool: &StoragePool,
        id: Uuid,
        chain: &[PathBuf],
        format: ImageFormat,
    ) -> Result<PathBuf, DriverError> {
        self.import_from(pool, id, ImportSource::Chain(chain), format)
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
        self.import_from(pool, id, ImportSource::Nbd(socket, export), format)
            .await
    }

    async fn check_import_source(
        &self,
        src: &Path,
        src_format: SourceFormat,
    ) -> Result<(), DriverError> {
        check_image(&self.qemu_img, src, src_format).await
    }

    async fn check_in_place(&self, src: &Path, format: ImageFormat) -> Result<(), DriverError> {
        match format {
            ImageFormat::Qcow2 => check_qcow2(&self.qemu_img, src).await,
            _ => Ok(()),
        }
    }

    async fn delete_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<(), DriverError> {
        let path = self.file_path(pool, id, format)?;
        match self
            .on_pool(pool, move || std::fs::remove_file(path))
            .await?
        {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(self.not_found(pool, id)),
            other => Ok(other?),
        }
    }

    async fn create_share(&self, pool: &StoragePool, id: Uuid) -> Result<(), DriverError> {
        let root = self.pool_dir(pool)?;
        share_dir::create(&root, &id.to_string(), &share_dir::Owner::default()).await
    }

    async fn delete_share(&self, pool: &StoragePool, id: Uuid) -> Result<(), DriverError> {
        let root = self.pool_dir(pool)?;
        share_dir::remove(&root, &id.to_string(), &share_dir::Owner::default()).await
    }

    async fn share_used(
        &self,
        pool: &StoragePool,
        place: &Path,
    ) -> Result<Option<u64>, DriverError> {
        if !matches!(pool.spec.backend, PoolBackend::Cephfs { .. }) {
            return Ok(None);
        }
        let dir = self.pool_dir(pool)?.join(place);
        Ok(self.on_pool(pool, move || share_dir::used(&dir)).await??)
    }

    /// 파일에서 쓰인 부분을 0으로 덮거나 구멍을 뚫는다([`wipe::wipe_file`]). 파일 시스템이 제자리에 쓰지 않으면(CoW·스냅샷)
    /// 옛 블록은 남을 수 있다.
    async fn wipe_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        wipe: &Wipe,
    ) -> Result<u64, DriverError> {
        let path = self.existing_path(pool, id, format).await?;
        wipe::wipe_file(path, wipe).await
    }

    /// 볼륨 파일을 열어 `fsync`한다(NFS는 이 노드의 더러운 페이지를 서버에 보낸다). 파일이 없으면 할 일이 없다.
    /// 마운트를 확인하지 않는다(마운트가 풀렸으면 내보낼 것도 없다).
    async fn sync_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<(), DriverError> {
        let path = Self::volume_path(pool, &self.mount_root, id, format);
        let synced = tokio::task::spawn_blocking(move || match std::fs::File::open(&path) {
            Ok(file) => file.sync_all(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        })
        .await
        .map_err(|e| DriverError::Io(std::io::Error::other(e)))?;
        Ok(synced?)
    }

    async fn volume_info(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<VolumeInfo, DriverError> {
        let path = self.existing_path(pool, id, format).await?;
        let json = match format {
            // raw 암호화 볼륨(계획 103-3)은 LUKS 형식으로 읽어야 가상 크기다(문구 없이 머리만 읽는다).
            ImageFormat::Raw if luks::volume_key(id)?.is_some() => {
                let out = self
                    .qemu_img(&[
                        "info",
                        "-U",
                        "--output=json",
                        "-f",
                        "luks",
                        path_str(&path)?,
                    ])
                    .await?;
                serde_json::from_slice(&out).map_err(|e| DriverError::ToolFailed {
                    tool: "qemu-img",
                    stderr: format!("unparseable info output: {e}"),
                })?
            }
            _ => self.info_json(&path, format).await?,
        };
        let field = |k: &str| {
            json.get(k)
                .and_then(Value::as_u64)
                .ok_or_else(|| DriverError::ToolFailed {
                    tool: "qemu-img",
                    stderr: format!("info output has no {k}: {json}"),
                })
        };
        Ok(VolumeInfo {
            virtual_bytes: field("virtual-size")?,
            allocated_bytes: field("actual-size")?,
        })
    }

    async fn capacity(&self, pool: &StoragePool) -> Result<Capacity, DriverError> {
        let path = self.pool_dir(pool)?;
        let space = move || -> std::io::Result<Capacity> {
            Ok(Capacity {
                total_bytes: fs4::total_space(&path)?,
                available_bytes: fs4::available_space(&path)?,
            })
        };
        Ok(self.on_pool(pool, space).await??)
    }

    async fn activate_volume(
        &self,
        _: &StoragePool,
        _: Uuid,
        _: ImageFormat,
    ) -> Result<(), DriverError> {
        Ok(())
    }

    /// 내부 스냅샷은 qcow2만 담을 수 있다.
    fn supports_snapshots(&self, _: &StoragePool, format: ImageFormat) -> bool {
        format == ImageFormat::Qcow2
    }

    async fn snapshot_create(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        tag: &str,
    ) -> Result<(), DriverError> {
        let path = self.snapshot_path(pool, id, format).await?;
        self.keyed_image(&path, format, id)?
            .snapshot_create(id, tag)
            .await
    }

    async fn snapshot_revert(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        tag: &str,
    ) -> Result<(), DriverError> {
        let path = self.snapshot_path(pool, id, format).await?;
        self.keyed_image(&path, format, id)?
            .snapshot_revert(tag)
            .await
    }

    async fn snapshot_delete(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        tag: &str,
    ) -> Result<(), DriverError> {
        let path = self.snapshot_path(pool, id, format).await?;
        self.keyed_image(&path, format, id)?
            .snapshot_delete(tag)
            .await
    }

    async fn snapshot_tags(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<Vec<String>, DriverError> {
        let path = self.snapshot_path(pool, id, format).await?;
        self.image(&path, format).tags().await
    }

    async fn resize_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        size_bytes: u64,
    ) -> Result<(), DriverError> {
        let path = self.existing_path(pool, id, format).await?;
        // inconsistent 비트맵(QEMU가 비정상으로 끝났다)이 있으면 qemu-img가 크기를 바꾸지 못한다. 크기가
        // 바뀐 디스크의 다음 백업은 어차피 전체이므로 증분 백업의 비트맵을 모두 지운다.
        if format == ImageFormat::Qcow2 {
            self.remove_backup_bitmaps(&path, format, id).await?;
        }
        let size = size_bytes.to_string();
        // 암호화 볼륨(계획 103-3)은 문구를 붙여 연다(raw는 LUKS 형식 — 머리 뒤를 늘린다).
        let image = self.keyed_image(&path, format, id)?;
        if image.key.is_some() {
            let opts = image.opts()?;
            image
                .qemu_img(&["resize", "-q", "--image-opts", &opts, &size])
                .await?;
            return Ok(());
        }
        // --shrink 없이는 qemu-img가 줄이기를 거부한다.
        self.qemu_img(&[
            "resize",
            "-q",
            "-f",
            fmt_name(format),
            path_str(&path)?,
            &size,
        ])
        .await?;
        Ok(())
    }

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
        let src = self.volume_source(src_pool, src_id, format, tag).await?;
        let dst = self.file_path(dst_pool, dst_id, dst_format)?;
        if self.exists(dst_pool, &dst).await? {
            return Err(DriverError::VolumeExists(dst_id));
        }
        let key = luks::SecretFile::for_key(src.key.as_ref())?;
        // 대상이 암호화 볼륨이면(계획 103-3) 그 문구로 암호화해 쓴다.
        let target = luks::SecretFile::for_key(luks::volume_key(dst_id)?.as_ref())?;
        let out = target.is_none().then_some(dst_format);
        let mut from = convert_from(&src, force_share, out, key.as_ref())?;
        let backing = BackingKey::of(&self.qemu_img, &src).await?;
        if let Some(b) = &backing {
            b.apply(&mut from, &src)?;
        }
        if let Some(t) = &target {
            let at = from.len() - 1;
            from.splice(at..at, luks::target_args(dst_format, t)?);
        }
        let mut before = vec!["convert", "-q"];
        before.extend(from.iter().map(String::as_str));
        self.write_new(dst_pool, dst_id, &dst, &before, &[]).await
    }

    /// 볼륨 파일. 스냅샷은 qcow2 안의 내부 스냅샷으로 읽는다. 크기는 지금 볼륨의 가상 크기다
    /// (`qemu-img info`는 내부 스냅샷의 크기를 알려 주지 않고, `convert -l`도 지금 크기만큼 읽는다).
    async fn volume_source(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
        tag: Option<&str>,
    ) -> Result<VolumeSource, DriverError> {
        let path = match tag {
            Some(_) => self.snapshot_path(pool, id, format).await?,
            None => self.existing_path(pool, id, format).await?,
        };
        let size_bytes = self.volume_info(pool, id, format).await?.virtual_bytes;
        Ok(VolumeSource {
            key: luks::volume_key(id)?,
            path,
            format,
            snapshot: tag.map(str::to_string),
            size_bytes,
            rbd: None,
        })
    }

    async fn release_source(
        &self,
        _: &StoragePool,
        _: Uuid,
        _: ImageFormat,
        _: Option<&str>,
    ) -> Result<(), DriverError> {
        Ok(())
    }

    async fn export_volume(
        &self,
        src: &VolumeSource,
        force_share: bool,
        dest: &Path,
    ) -> Result<(), DriverError> {
        export_to(&self.qemu_img, src, force_share, dest).await
    }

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
        if format == ImageFormat::Raw {
            return Ok(());
        }
        let path = self.existing_path(pool, id, format).await?;
        // 다른 백업 비트맵만 지운다. 같은 이름이 남아 있어도(다시 시도) 지운 뒤 새로 만든다.
        self.keyed_image(&path, format, id)?
            .set_backup_bitmap(name)
            .await
    }

    async fn drop_backup_bitmaps(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<(), DriverError> {
        if format == ImageFormat::Raw {
            return Ok(());
        }
        let path = self.existing_path(pool, id, format).await?;
        self.remove_backup_bitmaps(&path, format, id).await
    }

    /// 기반 파일을 backing으로 둔 qcow2 겹층 `{clone_id}.qcow2`를 만든다. backing은 **상대 경로**(`{base_id}.{형식}`,
    /// 겹층과 같은 디렉터리)로 적는다: NFS 풀의 마운트 지점이 노드마다 달라도, dir 풀의 경로를 옮겨도 열린다. 기반
    /// 스냅샷은 필요 없다(템플릿은 켜지지 않으므로 기반 파일이 바뀌지 않는다).
    async fn link_clone(
        &self,
        pool: &StoragePool,
        base_id: Uuid,
        base_format: ImageFormat,
        clone_id: Uuid,
    ) -> Result<(PathBuf, ImageFormat), DriverError> {
        let base = self.existing_path(pool, base_id, base_format).await?;
        let path = self.file_path(pool, clone_id, ImageFormat::Qcow2)?;
        if self.exists(pool, &path).await? {
            return Err(DriverError::VolumeExists(clone_id));
        }
        let backing = base
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| DriverError::InvalidSpec(format!("bad volume path {base:?}")))?;
        let mut before = vec![
            "create",
            "-q",
            "-f",
            "qcow2",
            "-b",
            backing,
            "-F",
            fmt_name(base_format),
        ];
        // 암호화(계획 103-3): 겹층은 자기 DEK로 암호화하고, 기반이 암호화면 열지 않고(`-u`) 기반의 가상 크기로 만든다.
        let key = luks::SecretFile::for_key(luks::volume_key(clone_id)?.as_ref())?;
        let base_keyed = luks::volume_key(base_id)?.is_some();
        let (object, opts, size);
        if let Some(k) = &key {
            object = k.object()?;
            opts = format!(
                "encrypt.format=luks,encrypt.key-secret={},encrypt.iter-time={}",
                luks::SECRET_ID,
                luks::ITER_TIME_MS
            );
            before.extend(["--object", &object, "-o", &opts]);
        }
        let mut after = Vec::new();
        if key.is_some() || base_keyed {
            size = self
                .volume_info(pool, base_id, base_format)
                .await?
                .virtual_bytes
                .to_string();
            before.push("-u");
            after.push(size.as_str());
        }
        self.write_new(pool, clone_id, &path, &before, &after)
            .await?;
        Ok((path, ImageFormat::Qcow2))
    }

    /// 파일 풀에는 기반 스냅샷이 없다.
    async fn release_base(
        &self,
        _: &StoragePool,
        _: Uuid,
        _: ImageFormat,
    ) -> Result<(), DriverError> {
        Ok(())
    }

    /// `qemu-img rebase -b ""`(안전 모드): 기반에서 읽히는 클러스터를 겹층에 모두 쓴 뒤 마지막에 헤더의 backing을
    /// 지운다. 중간에 끊겨도 옛 사슬이 그대로이므로 다시 하면 된다. raw 볼륨이거나 backing이 없으면 할 일이 없다.
    /// 내부 스냅샷이 있으면 거절한다: `rebase`는 지금 내용만 채우므로 스냅샷의 비어 있는 클러스터가 기반 대신 0으로
    /// 읽히게 된다.
    async fn flatten_volume(
        &self,
        pool: &StoragePool,
        id: Uuid,
        format: ImageFormat,
    ) -> Result<(), DriverError> {
        let path = self.existing_path(pool, id, format).await?;
        if format == ImageFormat::Raw {
            return Ok(());
        }
        let info = self.info_json(&path, format).await?;
        if info.get("backing-filename").is_none() {
            return Ok(());
        }
        if info
            .get("snapshots")
            .and_then(Value::as_array)
            .is_some_and(|s| !s.is_empty())
        {
            return Err(DriverError::InvalidSpec(format!(
                "volume {id} has snapshots; delete them before flattening it"
            )));
        }
        // `-t writethrough`: 기본(writeback)은 백킹을 끊는 헤더가 복사한 클러스터의 L2 표보다 먼저 디스크에 닿아,
        // 도중에 죽으면(취소의 SIGKILL, opld 강제 종료) 백킹도 데이터도 없는 이미지가 남는다(svc01 Rocky에서 재현).
        // writethrough는 쓰기마다 내려 써서 헤더가 맨 끝에 닿는다 — 끊겨도 옛 사슬이 그대로다.
        // 암호화(계획 103-3): 겹층과 기반(헤더의 `{기반 id}.{형식}`)의 문구를 따로 붙여 연다.
        let base_id = info
            .get("backing-filename")
            .and_then(Value::as_str)
            .and_then(|f| Path::new(f).file_stem()?.to_str()?.parse::<Uuid>().ok());
        let key = luks::volume_key(id)?;
        let base_key = match base_id {
            Some(b) => luks::volume_key(b)?,
            None => None,
        };
        if key.is_some() || base_key.is_some() {
            let own = luks::SecretFile::for_key(key.as_ref())?;
            let base = luks::SecretFile::for_key(base_key.as_ref())?;
            let mut args = vec!["rebase".to_string(), "-q".into()];
            let mut opts = format!(
                "driver=qcow2,file.filename={}",
                path_str(&path)?.replace(',', ",,")
            );
            if let Some(f) = &own {
                args.extend(["--object".into(), f.object()?]);
                opts.push_str(&format!(",encrypt.key-secret={}", luks::SECRET_ID));
            }
            if let Some(f) = &base {
                args.extend(["--object".into(), f.object_as(luks::TARGET_SECRET_ID)?]);
                opts.push_str(&format!(
                    ",backing.encrypt.key-secret={}",
                    luks::TARGET_SECRET_ID
                ));
            }
            args.extend(["-t", "writethrough", "-b", "", "--image-opts", &opts].map(String::from));
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            self.qemu_img(&args).await?;
            return Ok(());
        }
        self.qemu_img(&[
            "rebase",
            "-q",
            "-t",
            "writethrough",
            "-f",
            "qcow2",
            "-b",
            "",
            path_str(&path)?,
        ])
        .await?;
        Ok(())
    }
}

/// [`Storage::create_backup_target`]: `qemu-img create -f qcow2`. 파일시스템 호출은 하지 않는다.
async fn create_target(qemu_img: &Path, dest: &Path, size_bytes: u64) -> Result<(), DriverError> {
    require_absolute(dest)?;
    let size = size_bytes.to_string();
    run_qemu_img(
        qemu_img,
        &["create", "-q", "-f", "qcow2", path_str(dest)?, &size],
    )
    .await?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use orbivisor_types::resource::Resource;
    use orbivisor_types::storage::StoragePoolSpec;

    /// `dir` 풀만 쓰는 테스트의 마운트 루트. 쓰이지 않는다.
    const MNT: &str = "/nonexistent/opl-pools";

    /// ISO 9660·UDF 이미지는 섹터 16의 식별자로 알아본다. 다른 식별자·빈 이미지·짧은 파일은 아니다.
    #[test]
    fn iso_images_are_recognized_by_the_sector_16_descriptor() {
        let image = |id: &[u8]| {
            let mut v = vec![0u8; ISO_HEADER_LEN];
            v[16 * 2048] = 1;
            v[16 * 2048 + 1..16 * 2048 + 6].copy_from_slice(id);
            v
        };
        assert!(is_iso_image(&image(b"CD001")));
        assert!(is_iso_image(&image(b"BEA01")));
        assert!(!is_iso_image(&image(b"CD002")));
        assert!(!is_iso_image(&vec![0u8; ISO_HEADER_LEN]));
        assert!(!is_iso_image(&image(b"CD001")[..ISO_HEADER_LEN - 1]));
        let built = orbivisor_qemu::iso9660::build("cidata", &[("meta-data", b"{}")]).unwrap();
        assert!(is_iso_image(&built));
    }

    fn pool(path: &str) -> StoragePool {
        Resource::new(
            "local",
            StoragePoolSpec {
                backend: PoolBackend::Dir { path: path.into() },
                nodes: vec![],
                shared: false,
                backups: false,
                folder: None,
                backup_lock_days: None,
                wipe_on_delete: Default::default(),
            },
        )
    }

    fn dir_storage(qemu_img: impl Into<PathBuf>) -> DirStorage {
        DirStorage::new(qemu_img, MNT)
    }

    fn volume_path(pool: &StoragePool, id: Uuid, format: ImageFormat) -> PathBuf {
        DirStorage::volume_path(pool, Path::new(MNT), id, format)
    }

    /// 파일 볼륨은 열어 `fsync`하고, 없는 파일은 할 일이 없다.
    #[tokio::test]
    async fn sync_volume_flushes_the_file_and_skips_a_missing_one() {
        let tmp = tempfile::tempdir().unwrap();
        let p = pool(tmp.path().to_str().unwrap());
        let s = dir_storage("qemu-img");
        let id = Uuid::now_v7();
        s.sync_volume(&p, id, ImageFormat::Qcow2).await.unwrap();
        std::fs::write(volume_path(&p, id, ImageFormat::Qcow2), b"image").unwrap();
        s.sync_volume(&p, id, ImageFormat::Qcow2).await.unwrap();
        // 열 수 없는 경로(디렉터리가 아닌 풀 루트)는 오류다.
        let file = tmp.path().join("plain");
        std::fs::write(&file, b"").unwrap();
        let bad = pool(file.to_str().unwrap());
        assert!(s.sync_volume(&bad, id, ImageFormat::Qcow2).await.is_err());
    }

    #[test]
    fn volume_path_uses_id_and_format() {
        let id = Uuid::nil();
        assert_eq!(
            volume_path(&pool("/pools/local"), id, ImageFormat::Qcow2),
            PathBuf::from("/pools/local/00000000-0000-0000-0000-000000000000.qcow2")
        );
        assert_eq!(
            volume_path(&pool("/pools/local"), id, ImageFormat::Raw),
            PathBuf::from("/pools/local/00000000-0000-0000-0000-000000000000.raw")
        );
    }

    #[test]
    fn image_opts_escapes_commas() {
        assert_eq!(
            image_opts(Path::new("/pools/a,b/v.qcow2"), ImageFormat::Qcow2).unwrap(),
            "driver=qcow2,file.filename=/pools/a,,b/v.qcow2"
        );
    }

    #[test]
    fn chain_json_names_each_parent_as_backing() {
        let chain = [
            PathBuf::from("/b/c,x/disk0.qcow2"),
            PathBuf::from("/b/b/disk0.qcow2"),
            PathBuf::from("/b/a/disk0.qcow2"),
        ];
        let text = chain_json(&chain).unwrap();
        let json: Value = serde_json::from_str(text.strip_prefix("json:").unwrap()).unwrap();
        let image = |file: &str, backing: Value| {
            serde_json::json!({
                "driver": "qcow2",
                "file": { "driver": "file", "filename": file },
                "backing": backing,
            })
        };
        assert_eq!(
            json,
            image(
                "/b/c,x/disk0.qcow2",
                image("/b/b/disk0.qcow2", image("/b/a/disk0.qcow2", Value::Null))
            )
        );
        assert!(matches!(chain_json(&[]), Err(DriverError::InvalidSpec(_))));
        assert!(matches!(
            chain_json(&[PathBuf::from("a.qcow2")]),
            Err(DriverError::InvalidSpec(_))
        ));
        // 파일 원본은 지금과 같은 인자다.
        let file = ImportSource::File(Path::new("/up/a.vmdk"), SourceFormat::Vmdk);
        assert_eq!(
            file.args(Some("raw")).unwrap(),
            ["-f", "vmdk", "-O", "raw", "/up/a.vmdk"]
        );
        assert_eq!(file.args(None).unwrap(), ["-f", "vmdk", "/up/a.vmdk"]);
        let one = [PathBuf::from("/b/a/disk0.qcow2")];
        let args = ImportSource::Chain(&one).args(Some("qcow2")).unwrap();
        assert_eq!(args[..2], ["-O", "qcow2"]);
        assert!(args[2].starts_with("json:{"), "{args:?}");
    }

    #[tokio::test]
    async fn tool_failure_carries_stderr() {
        let storage = dir_storage("/bin/sh");
        // `sh create ...`는 파일이 없어 실패하고 stderr를 남긴다.
        let tmp = tempfile::tempdir().unwrap();
        let p = pool(tmp.path().to_str().unwrap());
        let err = storage
            .create_volume(&p, Uuid::nil(), 1 << 20, ImageFormat::Qcow2)
            .await
            .unwrap_err();
        match err {
            DriverError::ToolFailed { tool, stderr } => {
                assert_eq!(tool, "qemu-img");
                assert!(!stderr.is_empty());
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    fn nfs_pool() -> StoragePool {
        Resource::new(
            "nas",
            StoragePoolSpec {
                backend: PoolBackend::Nfs {
                    server: "nas".into(),
                    export: "/srv/vm".into(),
                    options: None,
                },
                nodes: vec![],
                shared: true,
                backups: false,
                folder: None,
                backup_lock_days: None,
                wipe_on_delete: Default::default(),
            },
        )
    }

    #[test]
    fn pool_root_depends_on_backend() {
        let mnt = Path::new("/var/lib/orbivisor/pools");
        assert_eq!(
            pool_root(&pool("/pools/local"), mnt),
            PathBuf::from("/pools/local")
        );
        let nfs = nfs_pool();
        assert_eq!(pool_root(&nfs, mnt), mnt.join(nfs.id.to_string()));
        assert_eq!(
            DirStorage::volume_path(&nfs, mnt, Uuid::nil(), ImageFormat::Qcow2),
            mnt.join(nfs.id.to_string())
                .join("00000000-0000-0000-0000-000000000000.qcow2")
        );
    }

    /// 계획 127-5: 파일 풀의 볼륨 파일을 제자리에서 0으로 덮는다(길이는 그대로). 없는 볼륨은 `VolumeNotFound`
    #[tokio::test]
    async fn dir_wipe_zeroes_the_volume_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = pool(dir.path().to_str().unwrap());
        let storage = dir_storage("/nonexistent/qemu-img");
        let id = Uuid::now_v7();
        let path = DirStorage::volume_path(&p, Path::new(MNT), id, ImageFormat::Qcow2);
        std::fs::write(&path, vec![0x42; 70_000]).unwrap();
        let zero = Wipe::new(orbivisor_types::storage::WipeMode::Zero, false);
        assert_eq!(
            storage
                .wipe_volume(&p, id, ImageFormat::Qcow2, &zero)
                .await
                .unwrap(),
            70_000
        );
        assert_eq!(std::fs::read(&path).unwrap(), vec![0; 70_000]);
        let gone = Uuid::now_v7();
        let err = storage
            .wipe_volume(&p, gone, ImageFormat::Qcow2, &zero)
            .await
            .unwrap_err();
        assert!(
            matches!(err, DriverError::VolumeNotFound(v) if v == gone),
            "{err:?}"
        );
    }

    /// 파일 풀의 디스크는 볼륨 파일이다. 활성화할 것이 없다.
    #[tokio::test]
    async fn file_pool_disks_are_volume_files() {
        let mnt = tempfile::tempdir().unwrap();
        let p = pool("/pools/local");
        let id = Uuid::nil();
        assert_eq!(
            disk_location(&p, mnt.path(), id, ImageFormat::Raw).unwrap(),
            DiskLocation::Path(
                PathBuf::from("/pools/local/00000000-0000-0000-0000-000000000000.raw"),
                DiskKind::File
            )
        );
        // 없는 볼륨이어도 dir 저장소는 아무것도 하지 않는다.
        let storage = dir_storage("/nonexistent/qemu-img");
        storage
            .activate_volume(&p, id, ImageFormat::Qcow2)
            .await
            .unwrap();
        // 마운트되지 않은 NFS 풀의 디스크는 쓸 수 없다(일시 오류).
        let nfs = nfs_pool();
        match disk_location(&nfs, mnt.path(), id, ImageFormat::Qcow2).unwrap_err() {
            DriverError::PoolNotMounted(path) => {
                assert_eq!(path, mnt.path().join(nfs.id.to_string()))
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    fn lvm_pool() -> StoragePool {
        Resource::new(
            "vg",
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
        )
    }

    /// 파일 저장소는 LVM 풀을 다루지 않는다(`/dev/{vg}`에 파일을 만들지 않는다).
    #[tokio::test]
    async fn file_storage_refuses_lvm_thin_pools() {
        let tools = tempfile::tempdir().unwrap();
        let mnt = tempfile::tempdir().unwrap();
        let p = lvm_pool();
        assert_eq!(pool_root(&p, mnt.path()), PathBuf::from("/dev/vg0"));
        let storage = DirStorage::new(fake_tool(tools.path(), "exit 1"), mnt.path());
        let refused = |e: DriverError| match e {
            DriverError::InvalidSpec(msg) => assert!(msg.contains("no volume files"), "{msg}"),
            other => panic!("unexpected error: {other:?}"),
        };
        refused(check_pool_root(&p, mnt.path()).unwrap_err());
        let (id, f) = (Uuid::nil(), ImageFormat::Raw);
        refused(storage.create_volume(&p, id, 1 << 20, f).await.unwrap_err());
        refused(storage.delete_volume(&p, id, f).await.unwrap_err());
        refused(storage.volume_info(&p, id, f).await.unwrap_err());
        refused(storage.capacity(&p).await.unwrap_err());
    }

    /// 파일 저장소는 ZFS 풀도 다루지 않는다(`/dev/zvol/{dataset}`에 파일을 만들지 않는다).
    #[tokio::test]
    async fn zfs_pools_are_not_file_pools() {
        let tools = tempfile::tempdir().unwrap();
        let mnt = tempfile::tempdir().unwrap();
        let p: StoragePool = Resource::new(
            "z",
            StoragePoolSpec {
                backend: PoolBackend::Zfs {
                    dataset: "tank/opl".into(),
                },
                nodes: vec![],
                shared: false,
                backups: false,
                folder: None,
                backup_lock_days: None,
                wipe_on_delete: Default::default(),
            },
        );
        assert_eq!(
            pool_root(&p, mnt.path()),
            PathBuf::from("/dev/zvol/tank/opl")
        );
        let storage = DirStorage::new(fake_tool(tools.path(), "exit 1"), mnt.path());
        let refused = |e: DriverError| match e {
            DriverError::InvalidSpec(msg) => assert!(msg.contains("no volume files"), "{msg}"),
            other => panic!("unexpected error: {other:?}"),
        };
        refused(check_pool_root(&p, mnt.path()).unwrap_err());
        let (id, f) = (Uuid::nil(), ImageFormat::Raw);
        refused(storage.create_volume(&p, id, 1 << 20, f).await.unwrap_err());
        refused(storage.capacity(&p).await.unwrap_err());
    }

    /// 파일 저장소는 RBD 풀도 다루지 않는다.
    #[tokio::test]
    async fn rbd_pools_are_not_file_pools() {
        let tools = tempfile::tempdir().unwrap();
        let mnt = tempfile::tempdir().unwrap();
        let p: StoragePool = Resource::new(
            "r",
            StoragePoolSpec {
                backend: PoolBackend::Rbd {
                    pool: "rbd".into(),
                    namespace: None,
                    user: None,
                    conf: None,
                },
                nodes: vec![],
                shared: true,
                backups: false,
                folder: None,
                backup_lock_days: None,
                wipe_on_delete: Default::default(),
            },
        );
        assert_eq!(pool_root(&p, mnt.path()), PathBuf::new());
        let storage = DirStorage::new(fake_tool(tools.path(), "exit 1"), mnt.path());
        let refused = |e: DriverError| match e {
            DriverError::InvalidSpec(msg) => assert_eq!(msg, "rbd pools hold no volume files"),
            other => panic!("unexpected error: {other:?}"),
        };
        refused(check_pool_root(&p, mnt.path()).unwrap_err());
        let (id, f) = (Uuid::nil(), ImageFormat::Raw);
        refused(storage.create_volume(&p, id, 1 << 20, f).await.unwrap_err());
        refused(storage.capacity(&p).await.unwrap_err());
    }

    /// 파일 저장소는 공유 LVM 풀을 다루지 않는다. 풀 루트는 VG의 장치 디렉터리다.
    #[tokio::test]
    async fn lvm_shared_pools_are_not_file_pools() {
        let tools = tempfile::tempdir().unwrap();
        let mnt = tempfile::tempdir().unwrap();
        let p = lvm_shared_pool();
        assert_eq!(pool_root(&p, mnt.path()), PathBuf::from("/dev/san"));
        let storage = DirStorage::new(fake_tool(tools.path(), "exit 1"), mnt.path());
        let refused = |e: DriverError| match e {
            DriverError::InvalidSpec(msg) => {
                assert_eq!(msg, "lvm-shared pools hold no volume files")
            }
            other => panic!("unexpected error: {other:?}"),
        };
        refused(check_pool_root(&p, mnt.path()).unwrap_err());
        let (id, f) = (Uuid::nil(), ImageFormat::Raw);
        refused(storage.create_volume(&p, id, 1 << 20, f).await.unwrap_err());
        refused(storage.capacity(&p).await.unwrap_err());
    }

    fn lvm_shared_pool() -> StoragePool {
        Resource::new(
            "s",
            StoragePoolSpec {
                backend: PoolBackend::LvmShared {
                    vg: "san".into(),
                    iscsi: None,
                    nvme: None,
                },
                nodes: vec![],
                shared: true,
                backups: false,
                folder: None,
                backup_lock_days: None,
                wipe_on_delete: Default::default(),
            },
        )
    }

    /// 공유 LVM 풀의 디스크는 LVM-thin과 같은 LV 장치다(raw·qcow2). 이 노드에서 켜지 않았으면 장치 노드가 없다.
    #[test]
    fn lvm_shared_disks_are_lv_devices() {
        let dev = tempfile::tempdir().unwrap();
        let mnt = Path::new(MNT);
        let (p, id) = (lvm_shared_pool(), Uuid::nil());
        let path = dev
            .path()
            .join("san/opl-00000000-0000-0000-0000-000000000000");
        match disk_location_in(dev.path(), &p, mnt, id, ImageFormat::Raw).unwrap_err() {
            DriverError::VolumeNotActive(missing) => assert_eq!(missing, path),
            other => panic!("unexpected error: {other:?}"),
        }
        std::fs::create_dir(dev.path().join("san")).unwrap();
        std::fs::write(&path, b"").unwrap();
        assert_eq!(
            disk_location_in(dev.path(), &p, mnt, id, ImageFormat::Raw).unwrap(),
            DiskLocation::Path(path.clone(), DiskKind::Block)
        );
        // 계획 91-2: LV 위 qcow2도 같은 장치다(형식은 QEMU의 형식 노드).
        assert_eq!(
            disk_location_in(dev.path(), &p, mnt, id, ImageFormat::Qcow2).unwrap(),
            DiskLocation::Path(path, DiskKind::Block)
        );
    }

    /// RBD 풀의 디스크는 경로가 아니라 RBD 이미지 `opl-{id}`다. 사용자가 없으면 `admin`이다.
    #[test]
    fn rbd_disks_are_rbd_images() {
        let mnt = Path::new(MNT);
        let rbd =
            |namespace: Option<&str>, user: Option<&str>, conf: Option<&str>| -> StoragePool {
                Resource::new(
                    "r",
                    StoragePoolSpec {
                        backend: PoolBackend::Rbd {
                            pool: "rbd".into(),
                            namespace: namespace.map(Into::into),
                            user: user.map(Into::into),
                            conf: conf.map(Into::into),
                        },
                        nodes: vec![],
                        shared: true,
                        backups: false,
                        folder: None,
                        backup_lock_days: None,
                        wipe_on_delete: Default::default(),
                    },
                )
            };
        let id = Uuid::nil();
        let image = "opl-00000000-0000-0000-0000-000000000000".to_string();
        assert_eq!(
            disk_location(&rbd(None, None, None), mnt, id, ImageFormat::Raw).unwrap(),
            DiskLocation::Rbd(RbdTarget {
                pool: "rbd".into(),
                namespace: None,
                image: image.clone(),
                user: "admin".into(),
                conf: None,
            })
        );
        let p = rbd(Some("opl"), Some("opl"), Some("/etc/ceph/opl.conf"));
        assert_eq!(
            disk_location(&p, mnt, id, ImageFormat::Raw).unwrap(),
            DiskLocation::Rbd(RbdTarget {
                pool: "rbd".into(),
                namespace: Some("opl".into()),
                image,
                user: "opl".into(),
                conf: Some("/etc/ceph/opl.conf".into()),
            })
        );
        // RBD 풀은 raw 볼륨만 담는다.
        match disk_location(&p, mnt, id, ImageFormat::Qcow2).unwrap_err() {
            DriverError::InvalidSpec(msg) => assert_eq!(msg, "rbd pools hold raw volumes"),
            other => panic!("unexpected error: {other:?}"),
        }
    }

    /// ZFS 풀의 디스크는 zvol 장치다. 장치 노드가 없으면(아직 생기지 않음) 일시 오류다.
    #[test]
    fn zfs_disks_are_zvol_devices() {
        let dev = tempfile::tempdir().unwrap();
        let mnt = Path::new(MNT);
        let p: StoragePool = Resource::new(
            "z",
            StoragePoolSpec {
                backend: PoolBackend::Zfs {
                    dataset: "tank/opl".into(),
                },
                nodes: vec![],
                shared: false,
                backups: false,
                folder: None,
                backup_lock_days: None,
                wipe_on_delete: Default::default(),
            },
        );
        let id = Uuid::nil();
        let path = dev
            .path()
            .join("zvol/tank/opl/opl-00000000-0000-0000-0000-000000000000");
        match disk_location_in(dev.path(), &p, mnt, id, ImageFormat::Raw).unwrap_err() {
            DriverError::VolumeNotActive(missing) => assert_eq!(missing, path),
            other => panic!("unexpected error: {other:?}"),
        }
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"").unwrap();
        assert_eq!(
            disk_location_in(dev.path(), &p, mnt, id, ImageFormat::Raw).unwrap(),
            DiskLocation::Path(path, DiskKind::Block)
        );
        // ZFS 풀은 raw 볼륨만 담는다.
        let err = disk_location_in(dev.path(), &p, mnt, id, ImageFormat::Qcow2).unwrap_err();
        assert!(matches!(err, DriverError::InvalidSpec(_)), "{err:?}");
        // 실제 장치 디렉터리
        let id = Uuid::now_v7();
        match disk_location(&p, mnt, id, ImageFormat::Raw).unwrap_err() {
            DriverError::VolumeNotActive(missing) => {
                assert_eq!(
                    missing,
                    PathBuf::from(format!("/dev/zvol/tank/opl/opl-{id}"))
                )
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    /// LVM 풀의 디스크는 LV 장치다. 장치 노드가 없으면 비활성(일시 오류)이다.
    #[test]
    fn lvm_thin_disks_are_lv_devices() {
        let dev = tempfile::tempdir().unwrap();
        let mnt = Path::new(MNT);
        let p = lvm_pool();
        let id = Uuid::nil();
        let path = dev
            .path()
            .join("vg0/opl-00000000-0000-0000-0000-000000000000");
        match disk_location_in(dev.path(), &p, mnt, id, ImageFormat::Raw).unwrap_err() {
            DriverError::VolumeNotActive(missing) => assert_eq!(missing, path),
            other => panic!("unexpected error: {other:?}"),
        }
        std::fs::create_dir(dev.path().join("vg0")).unwrap();
        std::fs::write(&path, b"").unwrap();
        assert_eq!(
            disk_location_in(dev.path(), &p, mnt, id, ImageFormat::Raw).unwrap(),
            DiskLocation::Path(path, DiskKind::Block)
        );
        // LVM 풀은 raw 볼륨만 담는다.
        let err = disk_location_in(dev.path(), &p, mnt, id, ImageFormat::Qcow2).unwrap_err();
        assert!(matches!(err, DriverError::InvalidSpec(_)), "{err:?}");
        // 실제 장치 디렉터리
        let id = Uuid::now_v7();
        match disk_location(&p, mnt, id, ImageFormat::Raw).unwrap_err() {
            DriverError::VolumeNotActive(missing) => {
                assert_eq!(missing, PathBuf::from(format!("/dev/vg0/opl-{id}")))
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[tokio::test]
    async fn unmounted_nfs_pool_is_refused_everywhere() {
        let tools = tempfile::tempdir().unwrap();
        let mnt = tempfile::tempdir().unwrap();
        let p = nfs_pool();
        // 마운트되지 않은 빈 마운트 지점(mountinfo에 없다). 여기에 볼륨을 만들면 로컬 디스크에 쌓인다.
        let root = mnt.path().join(p.id.to_string());
        std::fs::create_dir(&root).unwrap();
        let body = format!("{INFO_5}\necho new > \"$last\"");
        let storage = DirStorage::new(fake_tool(tools.path(), &body), mnt.path());
        let not_mounted = |e: DriverError| match e {
            DriverError::PoolNotMounted(path) => {
                assert_eq!(path, root);
                assert!(DriverError::PoolNotMounted(path).is_transient());
            }
            other => panic!("unexpected error: {other:?}"),
        };
        assert_eq!(
            check_pool_root(&pool(tmp_str(&mnt)), mnt.path()).unwrap(),
            mnt.path()
        );
        not_mounted(check_pool_root(&p, mnt.path()).unwrap_err());
        let (id, f) = (Uuid::nil(), ImageFormat::Qcow2);
        let src = tools.path().join("src.qcow2");
        not_mounted(storage.create_volume(&p, id, 1 << 20, f).await.unwrap_err());
        not_mounted(
            storage
                .import_volume(&p, id, &src, SourceFormat::Qcow2, f)
                .await
                .unwrap_err(),
        );
        not_mounted(storage.delete_volume(&p, id, f).await.unwrap_err());
        not_mounted(storage.volume_info(&p, id, f).await.unwrap_err());
        not_mounted(storage.capacity(&p).await.unwrap_err());
        not_mounted(storage.snapshot_create(&p, id, f, "t").await.unwrap_err());
        not_mounted(storage.snapshot_revert(&p, id, f, "t").await.unwrap_err());
        not_mounted(storage.snapshot_delete(&p, id, f, "t").await.unwrap_err());
        not_mounted(storage.snapshot_tags(&p, id, f).await.unwrap_err());
        not_mounted(storage.resize_volume(&p, id, f, 2 << 20).await.unwrap_err());
        // 복사는 원본이 있는 로컬 풀에서 마운트되지 않은 풀로 가도 거절된다.
        let local_dir = tempfile::tempdir().unwrap();
        let local = pool(tmp_str(&local_dir));
        std::fs::write(volume_path(&local, id, f), b"x").unwrap();
        not_mounted(
            storage
                .copy_volume(&local, id, f, None, false, &p, id, f)
                .await
                .unwrap_err(),
        );
        not_mounted(
            storage
                .copy_volume(&p, id, f, None, false, &local, id, f)
                .await
                .unwrap_err(),
        );
        // 마운트 지점이 아예 없어도 같다.
        std::fs::remove_dir(&root).unwrap();
        not_mounted(storage.capacity(&p).await.unwrap_err());
        assert_eq!(pool_files(mnt.path()), Vec::<String>::new());
    }

    #[tokio::test]
    async fn stuck_pool_calls_time_out() {
        let root = Path::new("/pools/nas");
        let stuck = || std::thread::sleep(Duration::from_millis(300));
        match on_pool(Duration::from_millis(20), root, stuck).await {
            Err(DriverError::PoolNotResponding(path)) => {
                assert_eq!(path, root);
                assert!(DriverError::PoolNotResponding(path).is_transient());
            }
            other => panic!("unexpected result: {other:?}"),
        }
        assert_eq!(on_pool(FS_TIMEOUT, root, || 7).await.unwrap(), 7);
    }

    fn tmp_str(dir: &tempfile::TempDir) -> &str {
        dir.path().to_str().unwrap()
    }

    /// 실행 파일 `path`(가짜 도구 스크립트)를 `text`로 만든다. 이 프로세스가 쓰려고 연 파일은 그동안
    /// 다른 테스트가 띄우는 자식 프로세스가 물려받을 수 있고, 그러면 스크립트 실행이 ETXTBSY("Text
    /// file busy")로 실패한다. 그래서 파일은 자식 셸이 열고 쓰고 닫는다.
    pub(crate) fn write_script(path: &Path, text: &str) {
        use std::io::Write;
        let mut sh = std::process::Command::new("/bin/sh")
            .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
            .arg(path)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        sh.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
        assert!(sh.wait().unwrap().success(), "cannot write {path:?}");
    }

    /// 진행을 걸면 변환이 `-q` 대신 `-p`로 돌고 진행 줄(`\r`로 나뉨)을 알린다. 걸지 않으면 `-q` 그대로다(계획 77-8).
    #[tokio::test]
    async fn convert_reports_progress_only_inside_the_scope() {
        let tools = tempfile::tempdir().unwrap();
        let args = tools.path().join("args");
        let body = format!(
            "printf '%s\\n' \"$@\" > {args:?}; printf '    (0.00/100%%)\\r    (42.50/100%%)\\r    (100.00/100%%)\\r\\n'"
        );
        let tool = fake_tool(tools.path(), &body);
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let report: ConvertProgress = {
            let seen = seen.clone();
            Arc::new(move |p| seen.lock().unwrap().push(p))
        };
        let out = with_convert_progress(
            report,
            run_qemu_img(&tool, &["convert", "-q", "-O", "raw", "a", "b"]),
        )
        .await
        .unwrap();
        assert!(out.is_empty());
        assert_eq!(*seen.lock().unwrap(), [0.0, 42.5, 100.0]);
        let used = std::fs::read_to_string(&args).unwrap();
        assert_eq!(
            used.lines().collect::<Vec<_>>(),
            ["convert", "-p", "-O", "raw", "a", "b"]
        );

        run_qemu_img(&tool, &["convert", "-q", "a", "b"])
            .await
            .unwrap();
        let used = std::fs::read_to_string(&args).unwrap();
        assert_eq!(
            used.lines().collect::<Vec<_>>(),
            ["convert", "-q", "a", "b"]
        );
        assert_eq!(seen.lock().unwrap().len(), 3);
        assert_eq!(parse_convert_progress(b"garbage"), None);
        assert_eq!(parse_convert_progress(b"(140.00/100%)"), None);
    }

    /// 진행을 건 변환도 실패하면 표준 오류를 알린다.
    #[tokio::test]
    async fn convert_with_progress_reports_failures() {
        let tools = tempfile::tempdir().unwrap();
        let tool = fake_tool(tools.path(), "echo 'no space left' >&2; exit 1");
        let err = with_convert_progress(
            Arc::new(|_| {}),
            run_qemu_img(&tool, &["convert", "a", "b"]),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(&err, DriverError::ToolFailed { stderr, .. } if stderr == "no space left"),
            "{err:?}"
        );
    }

    /// 실행 파일 셸 스크립트를 만든다. `"$last"`에 마지막 인자가 들어 있다.
    fn fake_tool(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("fake-qemu-img");
        write_script(&path, &format!("#!/bin/sh\nfor last; do :; done\n{body}\n"));
        path
    }

    /// [`fake_tool`]의 본문 앞에 두면 `info`에 가상 크기 5를 답한다(복사 원본의 크기).
    const INFO_5: &str =
        "if [ \"$1\" = info ]; then echo '{\"virtual-size\": 5, \"actual-size\": 0}'; exit 0; fi";

    fn pool_files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// 연결 복제는 기반 파일 이름(상대 경로)을 backing으로 둔 qcow2 겹층이다. 기반이 없으면 `VolumeNotFound`,
    /// 복제가 이미 있으면 `VolumeExists`이고 아무것도 쓰지 않는다.
    #[tokio::test]
    async fn linked_clones_name_the_base_file_relatively() {
        let tools = tempfile::tempdir().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let p = pool(tmp.path().to_str().unwrap());
        let (base, clone) = (Uuid::now_v7(), Uuid::now_v7());
        let args = tools.path().join("args");
        let body = format!("printf '%s\\n' \"$@\" > {args:?}; echo clone > \"$last\"");
        let storage = dir_storage(fake_tool(tools.path(), &body));

        let err = storage
            .link_clone(&p, base, ImageFormat::Raw, clone)
            .await
            .unwrap_err();
        assert!(
            matches!(err, DriverError::VolumeNotFound(v) if v == base),
            "{err:?}"
        );
        std::fs::write(volume_path(&p, base, ImageFormat::Raw), b"base").unwrap();

        let (path, format) = storage
            .link_clone(&p, base, ImageFormat::Raw, clone)
            .await
            .unwrap();
        assert_eq!(path, volume_path(&p, clone, ImageFormat::Qcow2));
        assert_eq!(format, ImageFormat::Qcow2);
        assert_eq!(std::fs::read(&path).unwrap(), b"clone\n");
        let args = std::fs::read_to_string(&args).unwrap();
        let args: Vec<&str> = args.lines().collect();
        let backing = format!("{base}.raw");
        assert_eq!(
            args[..8],
            ["create", "-q", "-f", "qcow2", "-b", &backing, "-F", "raw"]
        );
        // 임시 파일에 만든 뒤 하드 링크한다.
        assert!(args[8].ends_with(".part"), "{args:?}");

        let err = storage
            .link_clone(&p, base, ImageFormat::Raw, clone)
            .await
            .unwrap_err();
        assert!(
            matches!(err, DriverError::VolumeExists(v) if v == clone),
            "{err:?}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"clone\n");
        // 파일 풀에는 기반 스냅샷이 없다. raw 볼륨은 평탄화할 것이 없다.
        storage
            .release_base(&p, base, ImageFormat::Raw)
            .await
            .unwrap();
        storage
            .flatten_volume(&p, base, ImageFormat::Raw)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn existing_volume_is_never_overwritten() {
        let tools = tempfile::tempdir().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let p = pool(tmp.path().to_str().unwrap());
        let id = Uuid::now_v7();
        let fin = volume_path(&p, id, ImageFormat::Raw);
        std::fs::write(&fin, b"precious").unwrap();
        let storage = dir_storage(fake_tool(tools.path(), "echo new > \"$last\""));

        let err = storage
            .create_volume(&p, id, 1 << 20, ImageFormat::Raw)
            .await
            .unwrap_err();
        assert!(matches!(err, DriverError::VolumeExists(_)), "{err:?}");
        assert_eq!(std::fs::read(&fin).unwrap(), b"precious");
    }

    #[tokio::test]
    async fn volume_created_concurrently_wins_over_ours() {
        let tools = tempfile::tempdir().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let p = pool(tmp.path().to_str().unwrap());
        let id = Uuid::now_v7();
        let fin = volume_path(&p, id, ImageFormat::Qcow2);
        // 도구가 도는 사이에 다른 누군가가 같은 볼륨을 만든다.
        let storage = dir_storage(fake_tool(
            tools.path(),
            &format!("echo other > {fin:?}\necho ours > \"$last\""),
        ));
        let src = tools.path().join("src.vmdk");
        std::fs::write(&src, b"x").unwrap();

        let err = storage
            .import_volume(&p, id, &src, SourceFormat::Vmdk, ImageFormat::Qcow2)
            .await
            .unwrap_err();
        assert!(matches!(err, DriverError::VolumeExists(_)), "{err:?}");
        assert_eq!(std::fs::read(&fin).unwrap(), b"other\n");
        assert_eq!(pool_files(tmp.path()), vec![format!("{id}.qcow2")]);
    }

    #[tokio::test]
    async fn temp_file_of_an_earlier_attempt_is_not_reused() {
        let tools = tempfile::tempdir().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let p = pool(tmp.path().to_str().unwrap());
        let id = Uuid::now_v7();
        // opld가 죽은 뒤에도 고아 qemu-img가 이전 시도의 임시 파일을 계속 쓰고 있을 수 있다.
        let orphan = tmp.path().join(format!(".{id}.raw.part"));
        std::fs::write(&orphan, b"orphan").unwrap();
        // create는 크기가 마지막 인자이므로 .part로 끝나는 출력 인자를 찾는다.
        let storage = dir_storage(fake_tool(
            tools.path(),
            "for a; do case \"$a\" in *.part) out=\"$a\";; esac; done\necho ours > \"$out\"",
        ));

        let path = storage
            .create_volume(&p, id, 1 << 20, ImageFormat::Raw)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"ours\n");
        assert_eq!(std::fs::read(&orphan).unwrap(), b"orphan");
        assert_eq!(pool_files(tmp.path()).len(), 2);
    }

    #[tokio::test]
    async fn failed_import_leaves_no_files() {
        let tools = tempfile::tempdir().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let p = pool(tmp.path().to_str().unwrap());
        // 출력 파일을 반쯤 쓰고 실패한다.
        let storage = dir_storage(fake_tool(
            tools.path(),
            "echo partial > \"$last\"\necho broken >&2\nexit 1",
        ));
        let src = tools.path().join("src.vmdk");
        std::fs::write(&src, b"x").unwrap();

        let err = storage
            .import_volume(
                &p,
                Uuid::now_v7(),
                &src,
                SourceFormat::Vmdk,
                ImageFormat::Qcow2,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, DriverError::ToolFailed { .. }), "{err:?}");
        assert!(pool_files(tmp.path()).is_empty());

        let storage = dir_storage("/usr/bin/false");
        storage
            .import_volume(
                &p,
                Uuid::now_v7(),
                &src,
                SourceFormat::Vmdk,
                ImageFormat::Qcow2,
            )
            .await
            .unwrap_err();
        assert!(pool_files(tmp.path()).is_empty());
    }

    #[tokio::test]
    async fn relative_paths_are_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        // qemu-img는 상대 경로를 `json:{...}`, `nbd:` 같은 프로토콜로 해석할 수 있다.
        let storage = dir_storage("/usr/bin/true");
        let rel = pool("pools/local");
        let id = Uuid::nil();
        let raw = ImageFormat::Raw;
        assert!(matches!(
            storage.create_volume(&rel, id, 1 << 20, raw).await,
            Err(DriverError::InvalidSpec(_))
        ));
        assert!(matches!(
            storage
                .import_volume(&rel, id, Path::new("/a.vmdk"), SourceFormat::Vmdk, raw)
                .await,
            Err(DriverError::InvalidSpec(_))
        ));
        assert!(matches!(
            storage.delete_volume(&rel, id, raw).await,
            Err(DriverError::InvalidSpec(_))
        ));
        assert!(matches!(
            storage.volume_info(&rel, id, raw).await,
            Err(DriverError::InvalidSpec(_))
        ));
        assert!(matches!(
            storage.capacity(&rel).await,
            Err(DriverError::InvalidSpec(_))
        ));
        assert!(matches!(
            storage.resize_volume(&rel, id, raw, 2 << 20).await,
            Err(DriverError::InvalidSpec(_))
        ));
        let qcow2 = ImageFormat::Qcow2;
        assert!(matches!(
            storage.snapshot_create(&rel, id, qcow2, "t").await,
            Err(DriverError::InvalidSpec(_))
        ));
        assert!(matches!(
            storage.snapshot_tags(&rel, id, qcow2).await,
            Err(DriverError::InvalidSpec(_))
        ));

        let abs = pool(tmp.path().to_str().unwrap());
        assert!(matches!(
            storage
                .import_volume(&abs, id, Path::new("json:{}"), SourceFormat::Vmdk, raw)
                .await,
            Err(DriverError::InvalidSpec(_))
        ));
        assert!(pool_files(tmp.path()).is_empty());
    }

    #[tokio::test]
    async fn import_source_header_is_rejected_before_running_tool() {
        // 도구까지 가면 다른 오류(Io NotFound)가 난다.
        let storage = dir_storage("/nonexistent/qemu-img");
        let tmp = tempfile::tempdir().unwrap();
        let file = |name: &str, mut bytes: Vec<u8>| {
            bytes.resize(bytes.len().max(80), 0);
            let path = tmp.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let qcow2 = |version: u32, backing: u64, incompatible: u64| {
            let mut h = vec![0u8; 80];
            h[..4].copy_from_slice(b"QFI\xfb");
            h[4..8].copy_from_slice(&version.to_be_bytes());
            h[8..16].copy_from_slice(&backing.to_be_bytes());
            h[72..80].copy_from_slice(&incompatible.to_be_bytes());
            h
        };

        let desc = file(
            "desc.vmdk",
            b"# Disk DescriptorFile\nversion=1\nRW 2048 FLAT \"/dev/zero\" 0\n".to_vec(),
        );
        let backing = file("backing.qcow2", qcow2(3, 512, 0));
        let external = file("external.qcow2", qcow2(3, 0, 4));
        for (path, format, reason) in [
            (desc, SourceFormat::Vmdk, "descriptor"),
            (backing, SourceFormat::Qcow2, "backing file"),
            (external, SourceFormat::Qcow2, "external data file"),
        ] {
            let err = storage
                .check_import_source(&path, format)
                .await
                .unwrap_err();
            assert!(
                matches!(err, DriverError::InvalidSpec(ref m) if m.contains(reason)),
                "{reason}: {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn volume_info_without_sizes_is_tool_failure() {
        let tools = tempfile::tempdir().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let p = pool(tmp.path().to_str().unwrap());
        let id = Uuid::nil();
        std::fs::write(volume_path(&p, id, ImageFormat::Raw), b"").unwrap();
        let storage = dir_storage(fake_tool(tools.path(), "echo '{\"virtual-size\": 5}'"));

        let err = storage
            .volume_info(&p, id, ImageFormat::Raw)
            .await
            .unwrap_err();
        assert!(matches!(err, DriverError::ToolFailed { .. }), "{err:?}");
    }

    #[tokio::test]
    async fn snapshots_need_qcow2_and_existing_volume() {
        // 도구까지 가면 다른 오류(Io NotFound)가 난다.
        let storage = dir_storage("/nonexistent/qemu-img");
        let tmp = tempfile::tempdir().unwrap();
        let p = pool(tmp.path().to_str().unwrap());
        let id = Uuid::nil();
        let (raw, qcow2) = (ImageFormat::Raw, ImageFormat::Qcow2);
        assert!(storage.supports_snapshots(&p, qcow2));
        assert!(!storage.supports_snapshots(&p, raw));

        std::fs::write(volume_path(&p, id, raw), b"").unwrap();
        for res in [
            storage.snapshot_create(&p, id, raw, "t").await,
            storage.snapshot_revert(&p, id, raw, "t").await,
            storage.snapshot_delete(&p, id, raw, "t").await,
            storage.snapshot_tags(&p, id, raw).await.map(|_| ()),
        ] {
            assert!(matches!(res, Err(DriverError::InvalidSpec(_))), "{res:?}");
        }

        for res in [
            storage.snapshot_create(&p, id, qcow2, "t").await,
            storage.snapshot_revert(&p, id, qcow2, "t").await,
            storage.snapshot_delete(&p, id, qcow2, "t").await,
            storage.snapshot_tags(&p, id, qcow2).await.map(|_| ()),
            storage.resize_volume(&p, id, qcow2, 1 << 20).await,
        ] {
            assert!(
                matches!(res, Err(DriverError::VolumeNotFound(_))),
                "{res:?}"
            );
        }
    }

    /// 파일 볼륨의 복사 원본은 볼륨 파일이고, 스냅샷은 qcow2 안의 내부 스냅샷이다.
    #[tokio::test]
    async fn file_volume_source_is_the_volume_file() {
        let tools = tempfile::tempdir().unwrap();
        let storage = dir_storage(fake_tool(tools.path(), &format!("{INFO_5}\nexit 1")));
        let tmp = tempfile::tempdir().unwrap();
        let p = pool(tmp_str(&tmp));
        let id = Uuid::now_v7();
        let (raw, qcow2) = (ImageFormat::Raw, ImageFormat::Qcow2);

        let res = storage.volume_source(&p, id, qcow2, None).await;
        assert!(
            matches!(res, Err(DriverError::VolumeNotFound(v)) if v == id),
            "{res:?}"
        );
        for format in [raw, qcow2] {
            std::fs::write(volume_path(&p, id, format), b"").unwrap();
            assert_eq!(
                storage.volume_source(&p, id, format, None).await.unwrap(),
                VolumeSource {
                    key: None,
                    path: volume_path(&p, id, format),
                    format,
                    snapshot: None,
                    size_bytes: 5,
                    rbd: None,
                }
            );
        }
        assert_eq!(
            storage
                .volume_source(&p, id, qcow2, Some("t1"))
                .await
                .unwrap(),
            VolumeSource {
                key: None,
                path: volume_path(&p, id, qcow2),
                format: qcow2,
                snapshot: Some("t1".into()),
                size_bytes: 5,
                rbd: None,
            }
        );
        // raw 볼륨에는 스냅샷이 없다.
        let res = storage.volume_source(&p, id, raw, Some("t1")).await;
        assert!(matches!(res, Err(DriverError::InvalidSpec(_))), "{res:?}");
        // 내놓을 것이 없다.
        storage
            .release_source(&p, id, qcow2, Some("t1"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn snapshot_delete_skips_missing_tag() {
        let tools = tempfile::tempdir().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let p = pool(tmp.path().to_str().unwrap());
        let id = Uuid::nil();
        std::fs::write(volume_path(&p, id, ImageFormat::Qcow2), b"").unwrap();
        // info만 답하고 다른 명령(snapshot -d)은 실패한다.
        let storage = dir_storage(fake_tool(
            tools.path(),
            "case \"$1\" in info) echo '{\"snapshots\": [{\"name\": \"other\"}]}';; \
             *) echo unexpected >&2; exit 1;; esac",
        ));

        assert_eq!(
            storage
                .snapshot_tags(&p, id, ImageFormat::Qcow2)
                .await
                .unwrap(),
            vec!["other".to_string()]
        );
        storage
            .snapshot_delete(&p, id, ImageFormat::Qcow2, "gone")
            .await
            .unwrap();
        let err = storage
            .snapshot_delete(&p, id, ImageFormat::Qcow2, "other")
            .await
            .unwrap_err();
        assert!(matches!(err, DriverError::ToolFailed { .. }), "{err:?}");
    }

    #[tokio::test]
    async fn volume_without_snapshots_has_no_tags() {
        let tools = tempfile::tempdir().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let p = pool(tmp.path().to_str().unwrap());
        let id = Uuid::nil();
        std::fs::write(volume_path(&p, id, ImageFormat::Qcow2), b"").unwrap();
        // 스냅샷이 없으면 qemu-img info는 snapshots 항목을 내지 않는다.
        let storage = dir_storage(fake_tool(tools.path(), "echo '{\"virtual-size\": 5}'"));
        assert!(
            storage
                .snapshot_tags(&p, id, ImageFormat::Qcow2)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn copy_volume_passes_snapshot_and_share_options() {
        let tools = tempfile::tempdir().unwrap();
        let src_dir = tempfile::tempdir().unwrap();
        // 경로와 태그의 쉼표는 옵션 문자열에서 `,,`로 쓴다.
        let dst_dir = tools.path().join("dst");
        std::fs::create_dir(&dst_dir).unwrap();
        let (src_pool, dst_pool) = (
            pool(src_dir.path().to_str().unwrap()),
            pool(dst_dir.to_str().unwrap()),
        );
        let (src, dst) = (Uuid::now_v7(), Uuid::now_v7());
        let qcow2 = ImageFormat::Qcow2;
        let src_path = volume_path(&src_pool, src, qcow2);
        std::fs::write(&src_path, b"").unwrap();
        // 인자를 한 줄에 하나씩 적고 출력 파일을 만든다.
        let args = tools.path().join("args");
        let storage = dir_storage(fake_tool(
            tools.path(),
            &format!("{INFO_5}\nprintf '%s\\n' \"$@\" > {args:?}\necho copy > \"$last\""),
        ));

        storage
            .copy_volume(
                &src_pool,
                src,
                qcow2,
                Some("a,b"),
                true,
                &dst_pool,
                dst,
                qcow2,
            )
            .await
            .unwrap();
        let dst_path = volume_path(&dst_pool, dst, qcow2);
        assert_eq!(std::fs::read(&dst_path).unwrap(), b"copy\n");
        let got = std::fs::read_to_string(&args).unwrap();
        let got: Vec<&str> = got.lines().collect();
        assert_eq!(
            got[..got.len() - 1],
            [
                "convert",
                "-q",
                "-f",
                "qcow2",
                "-U",
                "-l",
                "snapshot.name=a,,b",
                "-O",
                "qcow2",
                src_path.to_str().unwrap(),
            ]
        );
        assert!(got[got.len() - 1].ends_with(".part"), "{got:?}");

        // 태그 없이, 잠금을 지키며 지금 내용을 복사한다.
        let dst2 = Uuid::now_v7();
        storage
            .copy_volume(&src_pool, src, qcow2, None, false, &dst_pool, dst2, qcow2)
            .await
            .unwrap();
        let got = std::fs::read_to_string(&args).unwrap();
        let got: Vec<&str> = got.lines().collect();
        assert_eq!(
            got[..got.len() - 1],
            [
                "convert",
                "-q",
                "-f",
                "qcow2",
                "-O",
                "qcow2",
                src_path.to_str().unwrap()
            ]
        );

        // 대상 형식이 다르면 그 형식으로 바꿔 쓴다.
        let dst3 = Uuid::now_v7();
        let raw = ImageFormat::Raw;
        storage
            .copy_volume(&src_pool, src, qcow2, None, false, &dst_pool, dst3, raw)
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(volume_path(&dst_pool, dst3, raw)).unwrap(),
            b"copy\n"
        );
        let got = std::fs::read_to_string(&args).unwrap();
        let got: Vec<&str> = got.lines().collect();
        assert_eq!(
            got[..got.len() - 1],
            [
                "convert",
                "-q",
                "-f",
                "qcow2",
                "-O",
                "raw",
                src_path.to_str().unwrap()
            ]
        );
    }

    #[tokio::test]
    async fn copy_volume_checks_source_and_never_overwrites() {
        // 원본 크기(`info`)만 답한다. 복사까지 가면 다른 오류(ToolFailed)가 난다.
        let tools = tempfile::tempdir().unwrap();
        let storage = dir_storage(fake_tool(tools.path(), &format!("{INFO_5}\nexit 1")));
        let tmp = tempfile::tempdir().unwrap();
        let p = pool(tmp.path().to_str().unwrap());
        let (src, dst) = (Uuid::now_v7(), Uuid::now_v7());
        let raw = ImageFormat::Raw;

        let res = storage
            .copy_volume(&p, src, raw, None, false, &p, dst, raw)
            .await;
        assert!(
            matches!(res, Err(DriverError::VolumeNotFound(id)) if id == src),
            "{res:?}"
        );

        std::fs::write(volume_path(&p, src, raw), b"").unwrap();
        // raw 볼륨에는 스냅샷이 없다.
        let res = storage
            .copy_volume(&p, src, raw, Some("t"), false, &p, dst, raw)
            .await;
        assert!(matches!(res, Err(DriverError::InvalidSpec(_))), "{res:?}");

        let dst_path = volume_path(&p, dst, raw);
        std::fs::write(&dst_path, b"precious").unwrap();
        let res = storage
            .copy_volume(&p, src, raw, None, false, &p, dst, raw)
            .await;
        assert!(
            matches!(res, Err(DriverError::VolumeExists(id)) if id == dst),
            "{res:?}"
        );
        assert_eq!(std::fs::read(&dst_path).unwrap(), b"precious");

        let rel = pool("pools/local");
        let res = storage
            .copy_volume(&p, src, raw, None, false, &rel, dst, raw)
            .await;
        assert!(matches!(res, Err(DriverError::InvalidSpec(_))), "{res:?}");
    }

    #[tokio::test]
    async fn failed_copy_leaves_no_files() {
        let tools = tempfile::tempdir().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let p = pool(tmp.path().to_str().unwrap());
        let src = Uuid::now_v7();
        std::fs::write(volume_path(&p, src, ImageFormat::Raw), b"").unwrap();
        // 원본 크기를 읽은 뒤 출력 파일을 반쯤 쓰고 실패한다.
        let storage = dir_storage(fake_tool(
            tools.path(),
            &format!("{INFO_5}\necho partial > \"$last\"\necho broken >&2\nexit 1"),
        ));

        let err = storage
            .copy_volume(
                &p,
                src,
                ImageFormat::Raw,
                None,
                false,
                &p,
                Uuid::now_v7(),
                ImageFormat::Raw,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, DriverError::ToolFailed { .. }), "{err:?}");
        assert_eq!(pool_files(tmp.path()), vec![format!("{src}.raw")]);
    }

    /// 내보내기는 원본을 복사와 같은 인자로 열어 압축 qcow2(`-c -O qcow2`)로 `.part`에 쓰고 이름을
    /// 바꾼다. 실패하면 `.part`를 지운다.
    #[tokio::test]
    async fn export_volume_writes_compressed_qcow2_through_a_part_file() {
        let tools = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let args = tools.path().join("args");
        let storage = dir_storage(fake_tool(
            tools.path(),
            &format!("printf '%s\\n' \"$@\" > {args:?}\necho data > \"$last\""),
        ));
        let src = VolumeSource {
            key: None,
            path: "/pools/local/v.qcow2".into(),
            format: ImageFormat::Qcow2,
            snapshot: Some("a,b".into()),
            size_bytes: 5,
            rbd: None,
        };
        let dest = out.path().join("disk0.qcow2");
        storage.export_volume(&src, true, &dest).await.unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"data\n");
        assert_eq!(pool_files(out.path()), vec!["disk0.qcow2".to_string()]);
        let got = std::fs::read_to_string(&args).unwrap();
        let part = format!("{}.part", dest.to_str().unwrap());
        assert_eq!(
            got.lines().collect::<Vec<_>>(),
            [
                "convert",
                "-q",
                "-c",
                "-t",
                "writeback",
                "-f",
                "qcow2",
                "-U",
                "-l",
                "snapshot.name=a,,b",
                "-O",
                "qcow2",
                "/pools/local/v.qcow2",
                part.as_str(),
            ]
        );

        // 지금 내용(raw), 잠금을 지킨다.
        let raw = VolumeSource {
            key: None,
            path: "/pools/local/w.raw".into(),
            format: ImageFormat::Raw,
            snapshot: None,
            size_bytes: 5,
            rbd: None,
        };
        let dest1 = out.path().join("disk1.qcow2");
        storage.export_volume(&raw, false, &dest1).await.unwrap();
        let got = std::fs::read_to_string(&args).unwrap();
        let part1 = format!("{}.part", dest1.to_str().unwrap());
        assert_eq!(
            got.lines().collect::<Vec<_>>(),
            [
                "convert",
                "-q",
                "-c",
                "-t",
                "writeback",
                "-f",
                "raw",
                "-O",
                "qcow2",
                "/pools/local/w.raw",
                part1.as_str(),
            ]
        );

        // 반쯤 쓰고 실패하면 `.part`를 남기지 않는다.
        let failing = dir_storage(fake_tool(
            tools.path(),
            "echo partial > \"$last\"\necho full >&2\nexit 1",
        ));
        let dest2 = out.path().join("disk2.qcow2");
        let err = failing
            .export_volume(&raw, false, &dest2)
            .await
            .unwrap_err();
        assert!(matches!(err, DriverError::ToolFailed { .. }), "{err:?}");
        assert_eq!(
            pool_files(out.path()),
            vec!["disk0.qcow2".to_string(), "disk1.qcow2".to_string()]
        );

        // 상대 경로는 받지 않는다.
        let err = storage
            .export_volume(&raw, false, Path::new("backups/disk0.qcow2"))
            .await
            .unwrap_err();
        assert!(matches!(err, DriverError::InvalidSpec(_)), "{err:?}");
    }

    /// 꺼진 채 클러스터 사이 옮기기(계획 90-8): 원본을 복사와 같은 인자로 열고 `-n --target-is-zero -t writeback`으로 통로
    /// 소켓의 NBD 내보내기에 날 바이트로 쓴다(대상은 옵션 문자열 — `-O` 없음, `,`는 `,,`). 새 볼륨이 아니면 0도 쓰고,
    /// 내보내기 이름이 있으면 붙인다. 실패하면 `ToolFailed`.
    #[tokio::test]
    async fn write_to_nbd_converts_into_the_tunnel_socket() {
        let tools = tempfile::tempdir().unwrap();
        let args = tools.path().join("args");
        let qemu_img = fake_tool(tools.path(), &format!("printf '%s\\n' \"$@\" > {args:?}"));
        let storage = dir_storage(qemu_img.clone());
        let src = VolumeSource {
            key: None,
            path: "/pools/local/v.qcow2".into(),
            format: ImageFormat::Qcow2,
            snapshot: None,
            size_bytes: 5,
            rbd: None,
        };
        let sock = Path::new("/run/orbivisor/fleet/t,1/nbd:0.sock");
        storage
            .write_to_nbd(&qemu_img, &src, sock, "", true)
            .await
            .unwrap();
        let got = std::fs::read_to_string(&args).unwrap();
        assert_eq!(
            got.lines().collect::<Vec<_>>(),
            [
                "convert",
                "-q",
                "-n",
                "--target-is-zero",
                "-t",
                "writeback",
                "--target-image-opts",
                "-f",
                "qcow2",
                "/pools/local/v.qcow2",
                "driver=nbd,server.type=unix,server.path=/run/orbivisor/fleet/t,,1/nbd:0.sock",
            ]
        );
        let got = nbd_convert_args(&src, Path::new("/s"), "disk0", false, None, None).unwrap();
        assert_eq!(
            got[2..5],
            ["-n".to_string(), "-t".into(), "writeback".into()]
        );
        assert_eq!(
            got.last().unwrap(),
            "driver=nbd,server.type=unix,server.path=/s,export=disk0"
        );
        let failing = fake_tool(tools.path(), "echo 'Connection refused' >&2\nexit 1");
        let err = convert_to_nbd(&failing, &src, sock, "", true)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, DriverError::ToolFailed { stderr, .. } if stderr.contains("refused")),
            "{err:?}"
        );
    }

    /// 볼륨을 읽던 `qemu-nbd`는 SIGTERM을 받아 이미지를 닫고 끝난다.
    #[tokio::test]
    async fn closing_a_source_lets_qemu_nbd_close_the_image() {
        let dir = tempfile::tempdir().unwrap();
        let script = "trap 'touch closed; exit 0' TERM; touch ready; while :; do sleep 0.02; done";
        let child = tokio::process::Command::new("sh")
            .args(["-c", script])
            .current_dir(dir.path())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        while !dir.path().join("ready").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let source = NbdSource {
            child: Some(child),
            guard: None,
            socket: dir.path().join("s.sock"),
            export: String::new(),
            size_bytes: 0,
        };
        source.close().await;
        assert!(dir.path().join("closed").exists());
    }

    /// VM 내보내기(계획 72): 원본을 복사와 같은 인자로 열고(잠금은 지킨다) `-O vmdk -o subformat=streamOptimized,…`로
    /// `.part`에 쓴 뒤 이름을 바꾼다. 실패하면 `.part`를 지우고, 상대 경로는 받지 않는다.
    #[tokio::test]
    async fn export_vmdk_writes_stream_optimized_through_a_part_file() {
        let tools = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let args = tools.path().join("args");
        let storage = dir_storage(fake_tool(
            tools.path(),
            &format!("printf '%s\\n' \"$@\" > {args:?}\necho vmdk > \"$last\""),
        ));
        let src = VolumeSource {
            key: None,
            path: "/pools/local/v.qcow2".into(),
            format: ImageFormat::Qcow2,
            snapshot: None,
            size_bytes: 5,
            rbd: None,
        };
        let dest = out.path().join("web-disk0.vmdk");
        storage.export_vmdk(&src, &dest, 14).await.unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"vmdk\n");
        assert_eq!(pool_files(out.path()), vec!["web-disk0.vmdk".to_string()]);
        let got = std::fs::read_to_string(&args).unwrap();
        let part = format!("{}.part", dest.to_str().unwrap());
        assert_eq!(
            got.lines().collect::<Vec<_>>(),
            [
                "convert",
                "-q",
                "-t",
                "writeback",
                "-f",
                "qcow2",
                "-O",
                "vmdk",
                "-o",
                "subformat=streamOptimized,adapter_type=lsilogic,hwversion=14",
                "/pools/local/v.qcow2",
                part.as_str(),
            ]
        );

        let failing = dir_storage(fake_tool(
            tools.path(),
            "echo partial > \"$last\"\necho full >&2\nexit 1",
        ));
        let err = failing
            .export_vmdk(&src, &out.path().join("web-disk1.vmdk"), 14)
            .await
            .unwrap_err();
        assert!(matches!(err, DriverError::ToolFailed { .. }), "{err:?}");
        assert_eq!(pool_files(out.path()), vec!["web-disk0.vmdk".to_string()]);

        let err = storage
            .export_vmdk(&src, Path::new("exports/web-disk0.vmdk"), 14)
            .await
            .unwrap_err();
        assert!(matches!(err, DriverError::InvalidSpec(_)), "{err:?}");
    }

    #[tokio::test]
    async fn delete_missing_volume_is_not_found() {
        let tmp = tempfile::tempdir().unwrap();
        let storage = dir_storage("qemu-img");
        let err = storage
            .delete_volume(
                &pool(tmp.path().to_str().unwrap()),
                Uuid::nil(),
                ImageFormat::Raw,
            )
            .await
            .unwrap_err();
        assert!(matches!(err, DriverError::VolumeNotFound(_)));
    }

    /// 볼륨 파일이 있는지 알 수 없으면(입출력 오류·끊긴 마운트) 없다고 하지 않는다: 부르는 쪽이 새로 만들거나 지운다.
    #[tokio::test]
    async fn a_volume_that_cannot_be_looked_up_is_not_reported_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let p = pool(tmp.path().to_str().unwrap());
        // 자기를 가리키는 심볼릭 링크는 stat이 ELOOP로 실패한다.
        let path = volume_path(&p, Uuid::nil(), ImageFormat::Raw);
        std::os::unix::fs::symlink(&path, &path).unwrap();
        let err = dir_storage("qemu-img")
            .volume_info(&p, Uuid::nil(), ImageFormat::Raw)
            .await
            .unwrap_err();
        assert!(matches!(err, DriverError::Io(_)), "{err:?}");
    }

    #[tokio::test]
    async fn capacity_reports_filesystem_space() {
        let tmp = tempfile::tempdir().unwrap();
        let cap = dir_storage("qemu-img")
            .capacity(&pool(tmp.path().to_str().unwrap()))
            .await
            .unwrap();
        assert!(cap.total_bytes > 0);
        assert!(cap.available_bytes <= cap.total_bytes);
    }

    /// `dir`의 NFS 마운트가 있다고 적은 mountinfo
    fn mountinfo_with(dir: &Path) -> String {
        format!(
            "22 1 8:1 / / rw - ext4 /dev/sda1 rw\n40 22 0:45 / {} rw - nfs4 nas:/srv/vm rw\n",
            dir.display()
        )
    }

    #[test]
    fn nfs_pool_is_mounted_only_when_mountinfo_lists_it() {
        let mnt = tempfile::tempdir().unwrap();
        let p = nfs_pool();
        let root = mnt.path().join(p.id.to_string());
        // mountinfo는 실제 경로를 적는다(macOS의 임시 디렉터리는 심볼릭 링크 아래에 있다).
        let real = mnt.path().canonicalize().unwrap().join(p.id.to_string());
        let ok = |info: String| move || Ok::<_, std::io::Error>(info.clone());
        assert_eq!(
            check_pool_root_with(&p, mnt.path(), &ok(mountinfo_with(&real))).unwrap(),
            root
        );
        // 마운트 지점은 stat하지 않는다. 디렉터리가 없어도 mountinfo에 있으면 마운트된 것이다.
        assert!(!root.exists());
        let not_mounted = |res: Result<PathBuf, DriverError>| match res {
            Err(DriverError::PoolNotMounted(path)) => assert_eq!(path, root),
            other => panic!("unexpected result: {other:?}"),
        };
        // 다른 풀의 마운트, NFS가 아닌 마운트(CephFS도), 읽을 수 없는 mountinfo
        not_mounted(check_pool_root_with(
            &p,
            mnt.path(),
            &ok(format!(
                "43 22 0:48 / {} rw - ceph 10.0.0.1:6789:/ rw\n",
                real.display()
            )),
        ));
        let other = mnt
            .path()
            .canonicalize()
            .unwrap()
            .join(Uuid::nil().to_string());
        not_mounted(check_pool_root_with(
            &p,
            mnt.path(),
            &ok(mountinfo_with(&other)),
        ));
        not_mounted(check_pool_root_with(
            &p,
            mnt.path(),
            &ok(format!(
                "43 22 0:48 / {} rw - tmpfs tmpfs rw\n",
                real.display()
            )),
        ));
        not_mounted(check_pool_root_with(&p, mnt.path(), &|| {
            Err(std::io::Error::from(std::io::ErrorKind::NotFound))
        }));
        // 마운트 루트가 없다.
        let missing = mnt.path().join("missing");
        let res = check_pool_root_with(&p, &missing, &ok(mountinfo_with(&real)));
        assert!(
            matches!(res, Err(DriverError::PoolNotMounted(_))),
            "{res:?}"
        );
        // 디렉터리 풀은 mountinfo를 보지 않는다.
        let local = pool(tmp_str(&mnt));
        assert_eq!(
            check_pool_root_with(&local, Path::new(MNT), &|| panic!("read mountinfo")).unwrap(),
            mnt.path()
        );
    }

    /// 파일이 없다는 결과는 풀이 마운트된 채일 때만 믿는다. 그사이 마운트가 풀렸으면 빈 마운트
    /// 지점을 본 것이다.
    #[tokio::test]
    async fn missing_volume_on_a_pool_unmounted_meanwhile_is_not_mounted() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let mnt = tempfile::tempdir().unwrap();
        let p = nfs_pool();
        let root = mnt.path().join(p.id.to_string());
        std::fs::create_dir(&root).unwrap();
        let info = mountinfo_with(&mnt.path().canonicalize().unwrap().join(p.id.to_string()));
        // `mounted_reads`번 읽을 때까지만 마운트돼 있다.
        let storage = |mounted_reads: usize| {
            let reads = AtomicUsize::new(0);
            let info = info.clone();
            let mut s = DirStorage::new("qemu-img", mnt.path());
            s.mountinfo = Arc::new(move || {
                let n = reads.fetch_add(1, Ordering::SeqCst);
                Ok(if n < mounted_reads {
                    info.clone()
                } else {
                    String::new()
                })
            });
            s
        };
        let (id, f) = (Uuid::nil(), ImageFormat::Qcow2);
        // 계속 마운트돼 있으면 정말 없는 볼륨이다.
        let mounted = storage(usize::MAX);
        let err = mounted.delete_volume(&p, id, f).await.unwrap_err();
        assert!(matches!(err, DriverError::VolumeNotFound(_)), "{err:?}");
        let err = mounted.volume_info(&p, id, f).await.unwrap_err();
        assert!(matches!(err, DriverError::VolumeNotFound(_)), "{err:?}");
        // 처음 확인 뒤에 마운트가 풀렸다.
        let err = storage(1).delete_volume(&p, id, f).await.unwrap_err();
        assert!(matches!(err, DriverError::PoolNotMounted(_)), "{err:?}");
        let err = storage(1).volume_info(&p, id, f).await.unwrap_err();
        assert!(matches!(err, DriverError::PoolNotMounted(_)), "{err:?}");
        let err = storage(1).snapshot_tags(&p, id, f).await.unwrap_err();
        assert!(matches!(err, DriverError::PoolNotMounted(_)), "{err:?}");
    }
}
