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
//!
//! 두 클러스터가 같은 저장소를 쓰면 대상 풀에 보이는 같은 id의 이미지가 원본이다. 그래서 없던 것을 이 옮기기가 만든 이미지만
//! (볼륨, 풀)로 기억하고, 기억에 없는 이미지는 지우지 않는다.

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
use orbivisor_types::disk_key::DiskSecret;
use orbivisor_types::fleet_move::{self as fm, FileReceipt, FleetDiskMode, MAX_FILE_BYTES};
use orbivisor_types::runtime::ImageFormat;
use orbivisor_types::storage::{StoragePool, StoragePoolSpec, Volume, VolumeSpec};
use orbivisor_types::vm::{Firmware, Vm, VmSpec};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use uuid::Uuid;

use crate::fleet_tunnel::STILL_PREPARING;

/// 확정되지 않은 받기를 치우는 간격
pub(crate) const REAP_EVERY: Duration = Duration::from_secs(2);

/// 볼륨을 다 만들기를 기다리는 시간. 원본은 답을 [`CONNECT_EACH`](crate::fleet_tunnel::CONNECT_EACH)까지만 기다린다.
const PREPARE_WAIT: Duration = Duration::from_secs(2);

/// 지우거나 덮기 전에 최신 기록을 확인하는 시간
const READ_TIMEOUT: Duration = Duration::from_secs(5);

/// 통로 연결이 끝날 때까지 쥐는 것
pub(crate) type Held = Box<dyn std::any::Any + Send + Sync>;

/// 이 노드가 VM 하나를 받으려고 만든 것
#[derive(Default)]
struct Made {
    volumes: Vec<MadeVolume>,
    /// 지금 만들거나 치우는 볼륨
    busy: Vec<Uuid>,
    /// 다 만들었고 아직 원본에 넘기지 않은 (볼륨, 그것을 만든 예약의 표 id). 같은 예약이 다시 열면 그대로 쓴다.
    fresh: Vec<(Uuid, Uuid)>,
    /// 펌웨어 파일을 두었다
    firmware: bool,
    /// 치우지 못하는 볼륨이 있다고 알렸다
    warned: bool,
}

/// 없던 것을 이 노드가 만든(또는 만들기 시작한) 볼륨 이미지
#[derive(Clone, Copy, PartialEq, Eq)]
struct MadeVolume {
    id: Uuid,
    pool: Uuid,
    format: ImageFormat,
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

/// 표 `ticket`의 예약이 아직 VM `vm`을 받고 있는지. 끊겼다 돌아온 노드의 뒤처진 기록으로 답하지 않는다.
async fn reserved(cluster: &Cluster, vm: Uuid, ticket: Uuid) -> bool {
    if cluster.read_index(READ_TIMEOUT).await.is_err() {
        return false;
    }
    let vm = cluster.get::<VmSpec>(vm).ok().flatten();
    vm.and_then(|v| v.status.incoming).map(|i| i.ticket_id) == Some(ticket)
}

/// 볼륨을 아직 만들거나 치우는 중 — 원본이 잠시 뒤 다시 연다([`STILL_PREPARING`]).
fn preparing(volume: &str) -> TunnelRefusal {
    unavailable(format!("volume {volume:?} is {STILL_PREPARING}"))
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
        self: &Arc<Self>,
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

    fn remember<T>(&self, vm: Uuid, f: impl FnOnce(&mut Made) -> T) -> T {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        f(made.entry(vm).or_default())
    }

    /// 받을 새 이미지를 만든다. 앞 연결이 쓰다 끊겼으면 남은 것을 지우고 새로 만든다. 3초 안에 답하지 못하면 원본이 연결을 끊으므로
    /// 부르는 쪽과 따로 띄운다(도중에 버려지면 만들던 것을 아무도 모른다). `ticket`은 예약의 표 id다.
    async fn create_image(
        &self,
        vm: Uuid,
        ticket: Uuid,
        pool: &StoragePool,
        volume: &Volume,
        key: Option<DiskSecret>,
    ) -> Result<(), TunnelRefusal> {
        let this = (volume.id, ticket);
        let ready = self.remember(vm, |m| {
            if m.busy.contains(&volume.id) {
                return Err(preparing(&volume.name));
            }
            let ready = m.fresh.contains(&this);
            if !ready {
                m.busy.push(volume.id);
            }
            Ok(ready)
        })?;
        if ready {
            return Ok(());
        }
        let done = self.create_or_replace(vm, ticket, pool, volume, key).await;
        self.remember(vm, |m| {
            m.busy.retain(|v| *v != volume.id);
            m.fresh.retain(|(v, _)| *v != volume.id);
            if done.is_ok() {
                m.fresh.push(this);
            }
        });
        done
    }

    async fn create_or_replace(
        &self,
        vm: Uuid,
        ticket: Uuid,
        pool: &StoragePool,
        volume: &Volume,
        key: Option<DiskSecret>,
    ) -> Result<(), TunnelRefusal> {
        let (id, format, size) = (volume.id, volume.spec.format, volume.spec.size_bytes);
        let failed = |e: DriverError| unavailable(format!("volume {:?}: {e}", volume.name));
        // 두 클러스터가 같은 저장소를 쓰면 이것이 원본이다.
        let not_ours = || {
            unavailable(format!(
                "storage pool {:?} already holds an image of volume {:?} that this move did not create, so it was left \
                 alone; if both clusters use this storage it is the disk of the source VM: do not delete it, register the \
                 source cluster as a remote of this one so that the disk is not copied; delete the image only if an \
                 earlier move left it behind",
                pool.name, volume.name
            ))
        };
        let create = || async {
            match &key {
                Some(k) => {
                    self.storage
                        .create_encrypted_volume(pool, id, size, format, k)
                        .await
                }
                None => self.storage.create_volume(pool, id, size, format).await,
            }
        };
        let this = MadeVolume {
            id,
            pool: pool.id,
            format,
        };
        let ours = self.remember(vm, |m| m.volumes.contains(&this));
        if !ours {
            match self.storage.volume_info(pool, id, format).await {
                Err(DriverError::VolumeNotFound(_)) => {}
                Ok(_) => return Err(not_ours()),
                Err(e) => return Err(failed(e)),
            }
            // 만들기 전에 적는다: 시간을 넘긴 명령은 실패한 뒤에도 이미지를 만들 수 있다.
            self.remember(vm, |m| m.volumes.push(this));
        }
        match create().await {
            Ok(_) => Ok(()),
            Err(DriverError::VolumeExists(_)) if ours => {
                // 멈춘 풀에 걸려 있던 옛 요청이면, 이것은 그새 다른 노드가 받아 확정한 디스크일 수 있다.
                if !reserved(&self.cluster, vm, ticket).await {
                    return Err(TunnelRefusal::Gone(format!(
                        "VM {vm}: the reservation is gone"
                    )));
                }
                self.storage
                    .delete_volume(pool, id, format)
                    .await
                    .map_err(failed)?;
                create().await.map(drop).map_err(failed)
            }
            Err(DriverError::VolumeExists(_)) => {
                self.remember(vm, |m| m.volumes.retain(|v| *v != this));
                Err(not_ours())
            }
            Err(e) => Err(failed(e)),
        }
    }

    async fn open_disk(
        self: &Arc<Self>,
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
        let (id, format) = (volume.id, volume.spec.format);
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
        // 암호화 볼륨(계획 103-3 — 예약이 이 클러스터 공급자로 새 DEK를 정했다)은 그 DEK로 만든다.
        let key = match self
            .cluster
            .get::<VolumeSpec>(id)
            .map_err(|e| unavailable(e.to_string()))?
        {
            Some(v) => orbivisor_reconciler::resolve::volume_secret(self.keys.as_deref(), &v)
                .map_err(|e| unavailable(e.to_string()))?,
            None => None,
        };
        let (me, vm_id, ticket) = (self.clone(), vm.id, incoming.ticket_id);
        let (to, record) = (pool.clone(), volume.clone());
        let made =
            tokio::spawn(async move { me.create_image(vm_id, ticket, &to, &record, key).await });
        match tokio::time::timeout(PREPARE_WAIT, made).await {
            Ok(done) => done.map_err(|e| unavailable(e.to_string()))??,
            // 만들기는 계속 돈다(공유 LVM의 raw는 디스크 전체를 0으로 채운다).
            Err(_) => return Err(preparing(&volume.name)),
        }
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
        // 이제 원본이 쓸 수 있다: 끊기면 새로 만든다.
        self.remember(vm.id, |m| m.fresh.retain(|(v, _)| *v != id));
        Ok((stream, Box::new(guard)))
    }

    fn open_file(&self, vm: &Vm, channel: &str) -> Result<(UnixStream, Held), TunnelRefusal> {
        let ticket = (vm.status.incoming.as_ref().map(|i| i.ticket_id))
            .ok_or_else(|| TunnelRefusal::Gone(format!("VM {} was already committed", vm.id)))?;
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
            ticket,
            secure_boot: vm.spec.secure_boot,
            tpm: channel == fm::CHANNEL_TPM,
        };
        self.remember(vm.id, |m| m.firmware = true);
        tokio::spawn(me.run(ours));
        Ok((theirs, Box::new(())))
    }

    /// 끝난 받기를 치운다: VM 기록이 없어졌으면(되돌림·임대 끝) 만든 볼륨 이미지(그 기록이 없거나 아직 `incoming`일 때만)와
    /// 펌웨어 파일을 지운다. 확정됐으면 앞 시도가 다른 풀에 남긴 이미지만 지우고 잊는다.
    pub(crate) async fn reap(&self) {
        let vms: Vec<Uuid> = self
            .made
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .copied()
            .collect();
        for id in vms {
            match self.cluster.get::<VmSpec>(id) {
                Ok(Some(v)) if v.status.incoming.is_some() => continue,
                Ok(_) => {}
                Err(_) => continue,
            }
            // 만드는 중이면 끝난 뒤에 치운다. 치우는 동안 같은 VM을 다시 받으면 그 볼륨은 기다리게 한다.
            let Some((volumes, firmware)) = self.remember(id, |m| {
                m.busy.is_empty().then(|| {
                    m.busy = m.volumes.iter().map(|v| v.id).collect();
                    m.fresh.clear();
                    (
                        std::mem::take(&mut m.volumes),
                        std::mem::take(&mut m.firmware),
                    )
                })
            }) else {
                continue;
            };
            let cleaned: Vec<Uuid> = volumes.iter().map(|v| v.id).collect();
            let mut left = Vec::new();
            for made in volumes {
                if !self.remove(id, &made).await {
                    left.push(made);
                }
            }
            let firmware = firmware && !self.remove_firmware(id).await;
            let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(m) = made.get_mut(&id) {
                m.busy.retain(|v| !cleaned.contains(v));
                m.volumes.extend(left);
                m.firmware |= firmware;
                if m.volumes.is_empty() && m.busy.is_empty() && !m.firmware {
                    made.remove(&id);
                }
            }
        }
    }

    /// 받기가 끝난 VM `vm`의 볼륨 이미지 하나를 치운다. 더 할 일이 없으면 `true`, 다음에 다시 해야 하면 `false`다(풀이 답하지 않음,
    /// 쓰는 것이 있음, 시간을 넘긴 만들기가 아직 돎).
    async fn remove(&self, vm: Uuid, made: &MadeVolume) -> bool {
        let MadeVolume { id, pool, format } = *made;
        let pool = match self.cluster.get::<StoragePoolSpec>(pool) {
            Ok(Some(p)) => p,
            Ok(None) => return true,
            Err(_) => return false,
        };
        // 답하지 않는 풀에 지우기를 걸어 두면 풀이 돌아온 뒤에야, 그새 다른 노드가 다시 받은 이미지를 지울 수 있다.
        if let Err(e) = self.storage.volume_info(&pool, id, format).await
            && e.is_transient()
        {
            tracing::debug!(%vm, volume = %id, error = %e, "cannot look at a volume of an aborted stopped move yet");
            return false;
        }
        match self.is_leftover(vm, made).await {
            Some(true) => {}
            Some(false) => return true,
            None => return false,
        }
        match self.storage.delete_volume(&pool, id, format).await {
            Ok(()) | Err(DriverError::VolumeNotFound(_)) => {
                tracing::info!(%vm, volume = %id, "removed a volume of an aborted stopped move");
                true
            }
            Err(e) => {
                // 다시 할 때마다(2초) 경고하지 않는다.
                if e.is_transient() || self.remember(vm, |m| std::mem::replace(&mut m.warned, true))
                {
                    tracing::debug!(%vm, volume = %id, error = %e, "cannot remove a volume of an aborted stopped move yet");
                } else {
                    tracing::warn!(%vm, volume = %id, error = %e, "cannot remove a volume of an aborted stopped move; trying again");
                }
                false
            }
        }
    }

    /// 만든 이미지가 이제 아무것도 아닌지. `None`이면 아직 모른다(기록을 읽지 못함, 같은 VM을 다시 받는 중).
    async fn is_leftover(&self, vm: Uuid, made: &MadeVolume) -> Option<bool> {
        // 뒤처진 기록으로 판단하지 않는다([`reserved`]).
        self.cluster.read_index(READ_TIMEOUT).await.ok()?;
        let vm = self.cluster.get::<VmSpec>(vm).ok()?;
        let volume = self.cluster.get::<VolumeSpec>(made.id).ok()?;
        match (vm, volume) {
            (Some(vm), _) if vm.status.incoming.is_some() => None,
            (None, None) => Some(true),
            (None, Some(v)) if v.status.incoming => Some(true),
            // 확정은 VM 기록을 먼저 쓴다: 볼륨 기록에 `incoming`이 남아 있어도 이 클러스터의 디스크다. 정말 다른 풀에 있을 때만
            // 이 이미지가 앞 시도의 것이다.
            (_, Some(v)) => {
                let now = self.cluster.get_by_name::<StoragePoolSpec>(&v.spec.pool);
                Some(now.ok()?.is_some_and(|p| p.id != made.pool))
            }
            (Some(_), None) => Some(false),
        }
    }

    /// 받은 펌웨어 파일을 지운다. 확정된 VM의 것이면 두고 잊는다. 볼륨을 치우는 동안 다시 받기 시작했으면 새 파일일 수 있어
    /// 그대로 두고 `false`다(그 받기가 끝난 뒤에 다시 본다).
    async fn remove_firmware(&self, vm: Uuid) -> bool {
        match self.cluster.get::<VmSpec>(vm) {
            Ok(None) => {}
            Ok(Some(v)) => return v.status.incoming.is_none(),
            Err(_) => return false,
        }
        if let Some(dir) = &self.state_dir {
            match tokio::fs::remove_dir_all(vm_state_dir(dir, vm)).await {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => tracing::warn!(%vm, error = %e, "cannot remove received firmware files"),
            }
        }
        true
    }
}

/// 파일 채널 하나 받기
struct FileJob {
    cluster: Arc<Cluster>,
    node: Uuid,
    hv: Arc<dyn Hypervisor>,
    state_dir: PathBuf,
    vm: Uuid,
    /// 이 채널을 연 예약의 표 id
    ticket: Uuid,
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
        // 끊긴 연결도 파일 끝으로 보인다. 그새 예약이 끝났으면(확정·되돌림·새 예약) 지금 VM의 파일을 덮지 않는다.
        if !reserved(&self.cluster, self.vm, self.ticket).await {
            return FileReceipt {
                error: Some("the reservation is gone".into()),
                ..Default::default()
            };
        }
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
