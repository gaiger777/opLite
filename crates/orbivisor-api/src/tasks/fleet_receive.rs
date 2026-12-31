//! 꺼진 채 클러스터 사이 옮기기의 대상 노드 받기(계획 90-8 — 설계 §9). 통로의 받는 끝([`crate::FleetTunnels`])이 꺼진 채
//! 옮기기 채널(`nbd:<i>`·`file:<이름>`)을 받는 소켓 대신 여기로 넘긴다:
//!
//! - **`nbd:<i>`**: 예약한 VM의 `i`번째 디스크(복사 모드)를 이 노드의 대상 풀에 만들고(앞 연결에서 만들었으면 지우고 새로 —
//!   0으로 읽혀야 원본의 `--target-is-zero`가 맞다. 만들지 않은 것이 있으면 거절) 쓰기 `qemu-nbd`(계획 68·72의 내보내기 — [`Storage::open_target`])로 내보낸 뒤 그 소켓에
//!   잇는다. 연결이 끝나면 `qemu-nbd`를 SIGTERM으로 닫는다(원본 `qemu-img`가 끝에 `FLUSH`를 보냈다).
//! - **`file:uefi-vars`·`file:tpm`**: 원본이 쓰기를 닫을 때까지 받아(256 MiB 상한) 임시 파일 → fsync → 이름 바꾸기로 VM 상태
//!   디렉터리에 두고 한 줄 JSON [`FileReceipt`]로 답한다. 변수 파일 크기가 이 노드의 템플릿과 다르면 버리고 경고(처음 켤 때
//!   템플릿에서 새로). TPM 상태는 해시와 이 노드를 예약 기록에 적는다(확정 뒤 켜기가 이 노드의 파일을 쓴다).
//!
//! 만든 것은 VM마다 기억하고, 예약이 확정되지 않고 사라지면(되돌림·임대 끝) 이 노드의 정리([`FleetReceiver::reap`])가
//! 볼륨 이미지와 펌웨어 파일을 지운다(받는 쪽 되돌림은 기록만 지운다 — 같은 저장소 모드는 여기 오지 않는다).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use orbivisor_cluster::Cluster;
use orbivisor_cluster::ClusterError;
use orbivisor_cluster::types::Rejection;
use orbivisor_driver::{
    DriverError, Hypervisor, NbdTarget, Storage, tpm_state_path, uefi_vars_path, vm_state_dir,
};
use orbivisor_peer::TunnelRefusal;
use orbivisor_types::fleet_move::{self as fm, FileReceipt, FleetDiskMode, MAX_FILE_BYTES};
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::{StoragePool, StoragePoolSpec, VolumeSpec};
use orbivisor_types::vm::{Firmware, Vm, VmSpec};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use uuid::Uuid;

/// 확정되지 않은 받기를 치우는 간격
pub(crate) const REAP_EVERY: Duration = Duration::from_secs(2);

/// 통로 연결이 끝날 때까지 쥐는 것
pub(crate) type Held = Box<dyn std::any::Any + Send + Sync>;

/// 이 노드가 VM 하나를 받으려고 만든 것
#[derive(Default)]
struct Made {
    /// (볼륨 id, 풀 이름, 형식)
    volumes: Vec<(Uuid, String, ImageFormat)>,
    /// 펌웨어 파일을 두었다
    firmware: bool,
}

/// 대상 노드의 꺼진 채 옮기기 받기(이 노드의 Task 실행기가 [`attach`]로 통로 받는 끝에 건다)
pub struct FleetReceiver {
    /// 이 노드의 KEK 고리(계획 103-3 — 암호화 볼륨을 만든다)
    keys: Option<Arc<dyn orbivisor_types::disk_key::KekLookup>>,
    cluster: Arc<Cluster>,
    node: Uuid,
    storage: Arc<dyn Storage>,
    hv: Arc<dyn Hypervisor>,
    qemu_nbd: PathBuf,
    state_dir: Option<PathBuf>,
    made: Mutex<HashMap<Uuid, Made>>,
}

/// Task 실행기의 저장소·하이퍼바이저로 받기를 만들어 이 노드 API의 통로 받는 끝에 걸고 정리를 띄운다(API가 없으면 할
/// 것이 없다).
pub(crate) fn attach(
    api: Option<&Arc<crate::state::AppState>>,
    cluster: Arc<Cluster>,
    node: Uuid,
    storage: Arc<dyn Storage>,
    hv: Arc<dyn Hypervisor>,
    qemu_nbd: PathBuf,
    state_dir: Option<PathBuf>,
) {
    let Some(api) = api else {
        return;
    };
    let receiver = Arc::new(FleetReceiver {
        keys: Some(api.keys.clone()),
        cluster,
        node,
        storage,
        hv,
        qemu_nbd,
        state_dir,
        made: Mutex::default(),
    });
    let weak = Arc::downgrade(&receiver);
    api.fleet_tunnels.set_receiver(receiver);
    tokio::spawn(reap_every(weak));
}

async fn reap_every(receiver: Weak<FleetReceiver>) {
    loop {
        tokio::time::sleep(REAP_EVERY).await;
        let Some(r) = receiver.upgrade() else {
            return;
        };
        r.reap().await;
    }
}

fn unavailable(m: impl Into<String>) -> TunnelRefusal {
    TunnelRefusal::Unavailable(m.into())
}

/// 연결이 끝나면 `qemu-nbd`를 닫고 원본을 내놓는다
struct DiskGuard {
    target: Option<NbdTarget>,
    storage: Arc<dyn Storage>,
    pool: StoragePool,
    id: Uuid,
    format: ImageFormat,
}

impl Drop for DiskGuard {
    fn drop(&mut self) {
        let Some(target) = self.target.take() else {
            return;
        };
        let (storage, pool, id, format) = (
            self.storage.clone(),
            self.pool.clone(),
            self.id,
            self.format,
        );
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                target.close().await;
                if let Err(e) = storage.release_source(&pool, id, format, None).await {
                    tracing::warn!(volume = %id, error = %e, "cannot release a received volume");
                }
            });
        }
    }
}

impl FleetReceiver {
    /// 꺼진 채 옮기기 채널 하나를 연다(표·예약은 부르는 쪽이 확인했다). `dir`은 이 VM의 받는 소켓 디렉터리다.
    pub(crate) async fn open(
        &self,
        vm: &Vm,
        channel: &str,
        dir: &Path,
    ) -> Result<(UnixStream, Held), TunnelRefusal> {
        match fm::cold_channel(channel) {
            Some(Some(index)) => self.open_disk(vm, index, dir).await,
            Some(None) => self.open_file(vm, channel),
            None => Err(TunnelRefusal::Forbidden(format!(
                "{channel:?} is not a channel of a stopped move"
            ))),
        }
    }

    fn remember(&self, vm: Uuid, f: impl FnOnce(&mut Made)) {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        f(made.entry(vm).or_default());
    }

    /// 이 노드가 VM `vm`을 받으려고 볼륨 `volume`을 만들었는지(데몬이 다시 켜지면 모른다)
    fn made_volume(&self, vm: Uuid, volume: Uuid) -> bool {
        let made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        made.get(&vm)
            .is_some_and(|m| m.volumes.iter().any(|(v, ..)| *v == volume))
    }

    async fn open_disk(
        &self,
        vm: &Vm,
        index: usize,
        dir: &Path,
    ) -> Result<(UnixStream, Held), TunnelRefusal> {
        let incoming =
            vm.status.incoming.as_ref().ok_or_else(|| {
                TunnelRefusal::Gone(format!("VM {} was already committed", vm.id))
            })?;
        let disk =
            vm.spec.disks.get(index).ok_or_else(|| {
                TunnelRefusal::Forbidden(format!("VM {} has no disk {index}", vm.id))
            })?;
        let volume = self
            .cluster
            .get_by_name::<VolumeSpec>(&disk.volume)
            .map_err(|e| unavailable(e.to_string()))?
            .filter(|v| v.status.incoming)
            .ok_or_else(|| {
                TunnelRefusal::Gone(format!("volume {:?} is not being received", disk.volume))
            })?;
        let copied = incoming
            .disks
            .iter()
            .any(|d| d.volume == volume.id && d.mode == FleetDiskMode::Copy);
        if !copied {
            return Err(TunnelRefusal::Forbidden(format!(
                "disk {index} of VM {} is not copied (it stays on the same storage)",
                vm.id
            )));
        }
        let pool = self
            .cluster
            .get_by_name::<StoragePoolSpec>(&volume.spec.pool)
            .map_err(|e| unavailable(e.to_string()))?
            .ok_or_else(|| unavailable(format!("storage pool {:?} not found", volume.spec.pool)))?;
        let (id, format, size) = (volume.id, volume.spec.format, volume.spec.size_bytes);
        let storage_error = |e: DriverError| unavailable(format!("volume {:?}: {e}", volume.name));
        // 원본은 0인 부분을 쓰지 않는다 — 새 볼륨이 0으로 읽혀야 한다(LVM thin 풀의 0 채우기를 끈 경우만 아니다).
        if !self
            .storage
            .target_reads_zero(&pool)
            .await
            .map_err(storage_error)?
        {
            return Err(unavailable(format!(
                "storage pool {:?} does not zero new volumes; it cannot receive a disk of a stopped move",
                pool.name
            )));
        }
        // 앞 연결이 쓰다 끊겼으면 남은 것을 지우고 새로 만든다. 암호화 볼륨(계획 103-3 — 예약이 이 클러스터 공급자로 새 DEK를
        // 정했다)은 그 DEK로 만든다.
        let key = match self
            .cluster
            .get::<VolumeSpec>(id)
            .map_err(|e| unavailable(e.to_string()))?
        {
            Some(v) => orbivisor_reconciler::resolve::volume_secret(self.keys.as_deref(), &v)
                .map_err(|e| unavailable(e.to_string()))?,
            None => None,
        };
        let create = || async {
            match &key {
                Some(k) => {
                    self.storage
                        .create_encrypted_volume(&pool, id, size, format, k)
                        .await
                }
                None => self.storage.create_volume(&pool, id, size, format).await,
            }
        };
        match create().await {
            Ok(_) => {}
            // 같은 id의 이미지를 이 이동이 만들지 않았다: 두 클러스터가 같은 저장소를 쓰면 그것이 원본이다. 지우지 않는다.
            Err(DriverError::VolumeExists(_)) if !self.made_volume(vm.id, id) => {
                return Err(unavailable(format!(
                    "storage pool {:?} already holds an image of volume {:?} that this move did not create, so it was \
                     left alone; if both clusters use this storage, register the source cluster as a remote of this one so \
                     that the disk is not copied, or delete the image if an earlier move left it behind",
                    pool.name, volume.name
                )));
            }
            Err(DriverError::VolumeExists(_)) => {
                self.storage
                    .delete_volume(&pool, id, format)
                    .await
                    .map_err(storage_error)?;
                create().await.map_err(storage_error)?;
            }
            Err(e) => return Err(storage_error(e)),
        }
        self.remember(vm.id, |m| {
            if !m.volumes.iter().any(|(v, ..)| *v == id) {
                m.volumes.push((id, pool.name.clone(), format));
            }
        });
        let src = self
            .storage
            .volume_source(&pool, id, format, None)
            .await
            .map_err(storage_error)?;
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(|e| unavailable(format!("cannot make the receive directory: {e}")))?;
        }
        let socket = dir.join(format!("rx-{index}.sock"));
        let target = match self
            .storage
            .open_target(&self.qemu_nbd, &src, &socket)
            .await
        {
            Ok(t) => t,
            Err(e) => {
                let _ = self.storage.release_source(&pool, id, format, None).await;
                return Err(storage_error(e));
            }
        };
        let guard = DiskGuard {
            target: Some(target),
            storage: self.storage.clone(),
            pool,
            id,
            format,
        };
        let stream = UnixStream::connect(&socket)
            .await
            .map_err(|e| unavailable(format!("cannot reach the volume export: {e}")))?;
        Ok((stream, Box::new(guard)))
    }

    fn open_file(&self, vm: &Vm, channel: &str) -> Result<(UnixStream, Held), TunnelRefusal> {
        let wanted = match channel {
            fm::CHANNEL_UEFI_VARS => vm.spec.firmware == Firmware::Uefi,
            fm::CHANNEL_TPM => vm.spec.tpm,
            _ => false,
        };
        if !wanted {
            return Err(TunnelRefusal::Forbidden(format!(
                "VM {} takes no {channel:?}",
                vm.id
            )));
        }
        let state_dir = self
            .state_dir
            .clone()
            .ok_or_else(|| unavailable("this node keeps no VM firmware files"))?;
        let (ours, theirs) = UnixStream::pair()
            .map_err(|e| unavailable(format!("cannot open a file channel: {e}")))?;
        let me = FileJob {
            cluster: self.cluster.clone(),
            node: self.node,
            hv: self.hv.clone(),
            state_dir,
            vm: vm.id,
            secure_boot: vm.spec.secure_boot,
            tpm: channel == fm::CHANNEL_TPM,
        };
        self.remember(vm.id, |m| m.firmware = true);
        tokio::spawn(me.run(ours));
        Ok((theirs, Box::new(())))
    }

    /// 확정되지 않은 받기를 치운다: VM 기록이 없어졌으면(되돌림·임대 끝) 만든 볼륨 이미지(그 기록이 없거나 아직
    /// `incoming`일 때만)와 펌웨어 파일을 지운다. 확정됐으면 잊는다.
    pub(crate) async fn reap(&self) {
        let vms: Vec<Uuid> = self
            .made
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .copied()
            .collect();
        for id in vms {
            let vm = match self.cluster.get::<VmSpec>(id) {
                Ok(v) => v,
                Err(_) => continue,
            };
            match vm {
                Some(v) if v.status.incoming.is_some() => continue,
                Some(_) => {
                    self.made
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&id);
                }
                None => {
                    let Some(made) = self
                        .made
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&id)
                    else {
                        continue;
                    };
                    self.remove(id, made).await;
                }
            }
        }
    }

    async fn remove(&self, vm: Uuid, made: Made) {
        for (volume, pool, format) in made.volumes {
            match self.cluster.get::<VolumeSpec>(volume) {
                Ok(Some(v)) if !v.status.incoming => continue,
                Ok(_) => {}
                Err(_) => continue,
            }
            let Ok(Some(pool)) = self.cluster.get_by_name::<StoragePoolSpec>(&pool) else {
                continue;
            };
            match self.storage.delete_volume(&pool, volume, format).await {
                Ok(()) | Err(DriverError::VolumeNotFound(_)) => {
                    tracing::info!(%vm, %volume, "removed a volume of an aborted stopped move")
                }
                Err(e) => {
                    tracing::warn!(%vm, %volume, error = %e, "cannot remove a volume of an aborted stopped move")
                }
            }
        }
        if made.firmware
            && let Some(dir) = &self.state_dir
        {
            match tokio::fs::remove_dir_all(vm_state_dir(dir, vm)).await {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => tracing::warn!(%vm, error = %e, "cannot remove received firmware files"),
            }
        }
    }
}

/// 파일 채널 하나 받기
struct FileJob {
    cluster: Arc<Cluster>,
    node: Uuid,
    hv: Arc<dyn Hypervisor>,
    state_dir: PathBuf,
    vm: Uuid,
    secure_boot: bool,
    tpm: bool,
}

impl FileJob {
    async fn run(self, mut stream: UnixStream) {
        let mut bytes = Vec::new();
        let read = (&mut stream)
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .await;
        let receipt = match read {
            Err(e) => FileReceipt {
                error: Some(format!("the file was cut off: {e}")),
                ..Default::default()
            },
            Ok(_) if bytes.len() as u64 > MAX_FILE_BYTES => FileReceipt {
                error: Some(format!(
                    "the file is larger than {} MiB",
                    MAX_FILE_BYTES >> 20
                )),
                ..Default::default()
            },
            Ok(_) => self.place(bytes).await,
        };
        let mut line = serde_json::to_vec(&receipt).unwrap_or_default();
        line.push(b'\n');
        if stream.write_all(&line).await.is_ok() {
            let _ = stream.shutdown().await;
        }
    }

    async fn place(&self, bytes: Vec<u8>) -> FileReceipt {
        if !self.tpm {
            let template = self.hv.uefi_vars_template_bytes(self.secure_boot).await;
            if let Err(warning) = fm::vars_fit(bytes.len() as u64, template) {
                return FileReceipt {
                    kept: false,
                    warning: Some(warning),
                    error: None,
                };
            }
            let to = uefi_vars_path(&self.state_dir, self.vm);
            return match super::firmware::place_private_bytes(bytes, &to).await {
                Ok(_) => FileReceipt {
                    kept: true,
                    ..Default::default()
                },
                Err(e) => FileReceipt {
                    error: Some(format!("cannot write the UEFI variables: {e}")),
                    ..Default::default()
                },
            };
        }
        let to = tpm_state_path(&self.state_dir, self.vm);
        let sha256 = match super::firmware::place_private_bytes(bytes, &to).await {
            Ok(h) => h,
            Err(e) => {
                return FileReceipt {
                    error: Some(format!("cannot write the TPM state: {e}")),
                    ..Default::default()
                };
            }
        };
        match self.record_tpm(&sha256).await {
            Ok(()) => FileReceipt {
                kept: true,
                ..Default::default()
            },
            Err(e) => FileReceipt {
                error: Some(e),
                ..Default::default()
            },
        }
    }

    /// TPM 상태의 해시와 이 노드를 예약 기록에 적는다(revision 확인 — 늘리기와 다투면 다시)
    async fn record_tpm(&self, sha256: &str) -> Result<(), String> {
        for _ in 0..10 {
            let vm = self
                .cluster
                .get::<VmSpec>(self.vm)
                .map_err(|e| e.to_string())?
                .filter(|v| v.status.incoming.is_some())
                .ok_or("the reservation is gone")?;
            let mut status = vm.status.clone();
            status.tpm_sha256 = Some(sha256.to_string());
            status.tpm_node = Some(self.node);
            status.firmware_node = Some(self.node);
            match self
                .cluster
                .update_status_checked::<VmSpec>(self.vm, vm.revision, &status)
                .await
            {
                Ok(_) => return Ok(()),
                Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
                Err(e) => return Err(e.to_string()),
            }
        }
        Err("the reservation kept changing".into())
    }
}
