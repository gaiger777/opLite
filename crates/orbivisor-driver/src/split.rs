//! 한 노드의 VM과 컨테이너(계획 175)를 하나의 [`Hypervisor`]로 보인다. 켤 때는 정의가, 그 뒤로는 컨테이너의 실행 디렉터리가 어느 쪽인지
//! 정한다. 컨테이너에 없는 일은 오류로, 데몬이 켜진 VM마다 묻는 것(게스트 에이전트, 마이그레이션 흔적 등)은 "없음"으로 답한다.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use orbivisor_qemu::qga::Decoys;
use tokio::sync::broadcast;
use uuid::Uuid;

use orbivisor_types::guest::GuestInfo;
use orbivisor_types::node::{FirmwareCaps, NodeHotplug};
use orbivisor_types::ransomware::Restraint;
use orbivisor_types::runtime::{
    LiveRestoreDisk, RuntimeDisk, RuntimeMedium, RuntimeNic, RuntimePinning, VmRuntimeSpec,
};
use orbivisor_types::vm::{CpuSpec, RunningHardware};

use crate::container::{ContainerHypervisor, RootfsRequest};
use crate::error::DriverError;
use crate::file_restore::{HelperConfig, HelperLaunch, RestoreHelper};
use crate::hypervisor::*;
use crate::migration::{
    CatchUp, CatchUpState, IncomingPorts, MigrateOptions, MigrateTarget, MirrorOptions,
    MirrorTarget,
};
use crate::replication::{ReceiverExport, ReplicateRequest};

pub struct SplitHypervisor {
    qemu: Arc<dyn Hypervisor>,
    containers: Arc<ContainerHypervisor>,
    events: broadcast::Sender<HypervisorEvent>,
}

impl SplitHypervisor {
    pub fn new(qemu: Arc<dyn Hypervisor>, containers: Arc<ContainerHypervisor>) -> Self {
        let events = broadcast::channel(64).0;
        for mut from in [qemu.subscribe(), containers.subscribe()] {
            let to = events.clone();
            tokio::spawn(async move {
                loop {
                    match from.recv().await {
                        Ok(event) => {
                            let _ = to.send(event);
                        }
                        // 놓친 것은 reconciler가 주기마다 상태를 견주며 찾는다.
                        Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => return,
                    }
                }
            });
        }
        Self {
            qemu,
            containers,
            events,
        }
    }
}

fn unsupported() -> DriverError {
    DriverError::InvalidSpec("containers do not support this operation".into())
}

#[async_trait]
impl Hypervisor for SplitHypervisor {
    async fn start(&self, vm: &VmRuntimeSpec, restore: Option<&str>) -> Result<(), DriverError> {
        if !vm.shares_kernel() {
            return self.qemu.start(vm, restore).await;
        }
        if restore.is_some() {
            return Err(unsupported());
        }
        self.containers.start(vm).await
    }

    async fn list(&self) -> Result<Vec<ActualState>, DriverError> {
        let mut all = self.qemu.list().await?;
        all.extend(self.containers.list()?);
        Ok(all)
    }

    fn subscribe(&self) -> broadcast::Receiver<HypervisorEvent> {
        self.events.subscribe()
    }

    async fn stop(&self, id: Uuid, mode: StopMode) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return self.containers.stop(id, mode).await;
        }
        self.qemu.stop(id, mode).await
    }

    async fn inspect(&self, id: Uuid) -> Result<Option<ActualState>, DriverError> {
        if self.containers.has(id) {
            return Ok(self.containers.inspect(id));
        }
        self.qemu.inspect(id).await
    }

    async fn build_rootfs(&self, volume: Uuid, req: &RootfsRequest) -> Result<(), DriverError> {
        self.containers.build_rootfs(volume, req).await
    }

    async fn console_endpoint(&self, id: Uuid) -> Result<PathBuf, DriverError> {
        if self.containers.has(id) {
            return self.containers.console_endpoint(id);
        }
        self.qemu.console_endpoint(id).await
    }

    async fn snapshot_save(
        &self,
        id: Uuid,
        tag: &str,
        memory: bool,
        quiesce: bool,
    ) -> Result<Quiesced, DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.snapshot_save(id, tag, memory, quiesce).await
    }

    async fn snapshot_save_with_bitmap(
        &self,
        id: Uuid,
        tag: &str,
        bitmap: &str,
        quiesce: bool,
    ) -> Result<Quiesced, DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu
            .snapshot_save_with_bitmap(id, tag, bitmap, quiesce)
            .await
    }

    async fn backup_bitmaps(&self, id: Uuid) -> Result<Vec<DiskBitmaps>, DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.backup_bitmaps(id).await
    }

    async fn add_bitmaps(&self, id: Uuid, name: &str) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.add_bitmaps(id, name).await
    }

    async fn remove_bitmaps(&self, id: Uuid, keep: Option<&str>) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.remove_bitmaps(id, keep).await
    }

    async fn remove_named_bitmaps(&self, id: Uuid, names: &[String]) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.remove_named_bitmaps(id, names).await
    }

    async fn incremental_backup(
        &self,
        id: Uuid,
        parent: &str,
        new: &str,
        targets: &[BackupTarget],
        quiesce: bool,
    ) -> Result<Quiesced, DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu
            .incremental_backup(id, parent, new, targets, quiesce)
            .await
    }

    async fn clear_backup_leftovers(&self, id: Uuid) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return Ok(());
        }
        self.qemu.clear_backup_leftovers(id).await
    }

    async fn replicate_disks(
        &self,
        id: Uuid,
        req: &ReplicateRequest,
    ) -> Result<(u64, Quiesced), DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.replicate_disks(id, req).await
    }

    async fn start_replica_receiver(
        &self,
        run: Uuid,
        exports: &[ReceiverExport],
        listen_host: &str,
        ports: RangeInclusive<u16>,
    ) -> Result<u16, DriverError> {
        self.qemu
            .start_replica_receiver(run, exports, listen_host, ports)
            .await
    }

    async fn finish_replica_receiver(&self, run: Uuid) -> Result<(), DriverError> {
        self.qemu.finish_replica_receiver(run).await
    }

    async fn stop_replica_receiver(&self, run: Uuid) -> Result<(), DriverError> {
        self.qemu.stop_replica_receiver(run).await
    }

    async fn replica_receivers(&self) -> Result<Vec<Uuid>, DriverError> {
        self.qemu.replica_receivers().await
    }

    async fn fleece_begin(
        &self,
        id: Uuid,
        req: &FleeceRequest,
    ) -> Result<FleeceExport, DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.fleece_begin(id, req).await
    }

    async fn fleece_end(
        &self,
        id: Uuid,
        req: &FleeceRequest,
        success: bool,
    ) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.fleece_end(id, req, success).await
    }

    async fn set_live_restore(
        &self,
        id: Uuid,
        disks: Option<&[LiveRestoreDisk]>,
    ) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return Ok(());
        }
        self.qemu.set_live_restore(id, disks).await
    }

    fn live_restore_wired(&self, id: Uuid) -> bool {
        if self.containers.has(id) {
            return false;
        }
        self.qemu.live_restore_wired(id)
    }

    async fn start_live_restore(&self, id: Uuid) -> Result<Vec<LiveRestoreJob>, DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.start_live_restore(id).await
    }

    async fn pivot_live_restore(&self, id: Uuid) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.pivot_live_restore(id).await
    }

    async fn snapshot_delete(&self, id: Uuid, tag: &str) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.snapshot_delete(id, tag).await
    }

    async fn snapshot_disk(&self, id: Uuid, disk: usize, tag: &str) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.snapshot_disk(id, disk, tag).await
    }

    async fn snapshot_disk_delete(
        &self,
        id: Uuid,
        disk: usize,
        tag: &str,
    ) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.snapshot_disk_delete(id, disk, tag).await
    }

    async fn block_resize(
        &self,
        id: Uuid,
        disk: usize,
        size_bytes: u64,
    ) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return self.containers.grow_root(id).await;
        }
        self.qemu.block_resize(id, disk, size_bytes).await
    }

    async fn refresh_disk(&self, id: Uuid, disk: usize) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return Ok(());
        }
        self.qemu.refresh_disk(id, disk).await
    }

    async fn nospace_disks(&self, id: Uuid) -> Result<Vec<usize>, DriverError> {
        if self.containers.has(id) {
            return Ok(Vec::new());
        }
        self.qemu.nospace_disks(id).await
    }

    async fn resume_nospace(&self, id: Uuid) -> Result<bool, DriverError> {
        if self.containers.has(id) {
            return Ok(false);
        }
        self.qemu.resume_nospace(id).await
    }

    async fn io_errors(&self, id: Uuid) -> Result<Vec<DiskIoError>, DriverError> {
        if self.containers.has(id) {
            return Ok(Vec::new());
        }
        self.qemu.io_errors(id).await
    }

    async fn restrain(&self, id: Uuid, want: Restraint) -> Result<bool, DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.restrain(id, want).await
    }

    async fn sample_writes(&self, id: Uuid, window: Duration) -> Result<Option<u8>, DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.sample_writes(id, window).await
    }

    async fn guest_decoys(
        &self,
        id: Uuid,
        enabled: bool,
        epoch: u64,
    ) -> Result<Option<Decoys>, DriverError> {
        if self.containers.has(id) {
            return Ok(None);
        }
        self.qemu.guest_decoys(id, enabled, epoch).await
    }

    async fn guest_agent_open(&self, id: Uuid) -> Result<Option<bool>, DriverError> {
        if self.containers.has(id) {
            return Ok(None);
        }
        self.qemu.guest_agent_open(id).await
    }

    async fn pause(&self, id: Uuid) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return self.containers.pause(id).await;
        }
        self.qemu.pause(id).await
    }

    async fn resume(&self, id: Uuid) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return self.containers.resume(id);
        }
        self.qemu.resume(id).await
    }

    async fn resume_left_stopped(&self, id: Uuid) -> Result<bool, DriverError> {
        if self.containers.has(id) {
            return self.containers.resume_left_stopped(id);
        }
        self.qemu.resume_left_stopped(id).await
    }

    async fn qemu_version(&self) -> Result<String, DriverError> {
        self.qemu.qemu_version().await
    }

    async fn running_qemu_version(&self, id: Uuid) -> Result<String, DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.running_qemu_version(id).await
    }

    async fn running_machine(&self, id: Uuid) -> Result<Option<String>, DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.running_machine(id).await
    }

    async fn dirty_rate(&self, id: Uuid) -> Result<u64, DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.dirty_rate(id).await
    }

    async fn migration_progress(&self, id: Uuid) -> Result<Option<MigrationProgress>, DriverError> {
        if self.containers.has(id) {
            return Ok(None);
        }
        self.qemu.migration_progress(id).await
    }

    async fn disk_stats(&self, id: Uuid) -> Result<DiskCounters, DriverError> {
        if self.containers.has(id) {
            return self.containers.disk_stats(id);
        }
        self.qemu.disk_stats(id).await
    }

    async fn disk_stats_by_device(
        &self,
        id: Uuid,
    ) -> Result<Vec<(String, DiskCounters)>, DriverError> {
        if self.containers.has(id) {
            return Ok(vec![("disk0".into(), self.containers.disk_stats(id)?)]);
        }
        self.qemu.disk_stats_by_device(id).await
    }

    async fn guest_ping(&self, id: Uuid) -> Result<bool, DriverError> {
        if self.containers.has(id) {
            return Ok(false);
        }
        self.qemu.guest_ping(id).await
    }

    async fn freeze_guest(&self, id: Uuid) -> Result<Box<dyn GuestFreeze>, DriverError> {
        if self.containers.has(id) {
            return self.containers.freeze_guest(id).await;
        }
        self.qemu.freeze_guest(id).await
    }

    async fn guest_health(&self, id: Uuid) -> Result<Option<Vec<String>>, DriverError> {
        if self.containers.has(id) {
            return Ok(None);
        }
        self.qemu.guest_health(id).await
    }

    async fn guest_info(&self, id: Uuid) -> Result<GuestInfo, DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.guest_info(id).await
    }

    async fn set_user_password(
        &self,
        id: Uuid,
        user: &str,
        password: &str,
    ) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.set_user_password(id, user, password).await
    }

    async fn guest_file(
        &self,
        id: Uuid,
        op: &orbivisor_types::file_restore::GuestFileOp,
    ) -> Result<orbivisor_types::file_restore::GuestFileAnswer, DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.guest_file(id, op).await
    }

    async fn guest_exec(
        &self,
        id: Uuid,
        path: &str,
        args: &[String],
        timeout: Duration,
    ) -> Result<GuestExecOutput, DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.guest_exec(id, path, args, timeout).await
    }

    async fn start_incoming(
        &self,
        vm: &VmRuntimeSpec,
        task: Uuid,
        listen_host: &str,
        ports: RangeInclusive<u16>,
        exports: &[usize],
        machine: Option<&str>,
    ) -> Result<IncomingPorts, DriverError> {
        self.qemu
            .start_incoming(vm, task, listen_host, ports, exports, machine)
            .await
    }

    async fn incoming_wait(&self, id: Uuid) -> Result<(), DriverError> {
        self.qemu.incoming_wait(id).await
    }

    async fn finish_incoming(&self, id: Uuid, bitmap: Option<&str>) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return Ok(());
        }
        self.qemu.finish_incoming(id, bitmap).await
    }

    async fn list_incoming(&self) -> Result<Vec<(Uuid, Uuid)>, DriverError> {
        self.qemu.list_incoming().await
    }

    async fn mirror_disks(
        &self,
        id: Uuid,
        targets: &[MirrorTarget],
        opts: &MirrorOptions,
    ) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.mirror_disks(id, targets, opts).await
    }

    async fn catch_up_disks(&self, id: Uuid, req: &CatchUp) -> Result<CatchUpState, DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.catch_up_disks(id, req).await
    }

    async fn migrate(
        &self,
        id: Uuid,
        target: &MigrateTarget,
        opts: &MigrateOptions,
    ) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.migrate(id, target, opts).await
    }

    async fn stop_migrated(&self, id: Uuid) -> Result<bool, DriverError> {
        if self.containers.has(id) {
            return Ok(false);
        }
        self.qemu.stop_migrated(id).await
    }

    async fn cancel_migration(&self, id: Uuid) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return Ok(());
        }
        self.qemu.cancel_migration(id).await
    }

    async fn check_devices(&self, id: Uuid, expected: &[String]) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.check_devices(id, expected).await
    }

    async fn hotplug_caps(&self) -> NodeHotplug {
        self.qemu.hotplug_caps().await
    }

    async fn firmware_caps(&self) -> FirmwareCaps {
        self.qemu.firmware_caps().await
    }

    async fn confidential_caps(&self) -> Option<orbivisor_types::cvm::NodeConfidential> {
        self.qemu.confidential_caps().await
    }

    fn stopped_shares(&self, id: Uuid, count: usize) -> Vec<usize> {
        if self.containers.has(id) {
            return Vec::new();
        }
        self.qemu.stopped_shares(id, count)
    }

    fn confidential_launch(&self, id: Uuid) -> Option<orbivisor_types::cvm::VmConfidentialStatus> {
        if self.containers.has(id) {
            return None;
        }
        self.qemu.confidential_launch(id)
    }

    async fn convert_tpm_state(
        &self,
        id: Uuid,
        from: Option<&orbivisor_types::disk_key::Dek>,
        to: Option<&orbivisor_types::disk_key::Dek>,
    ) -> Result<String, DriverError> {
        self.qemu.convert_tpm_state(id, from, to).await
    }

    async fn uefi_vars_template_bytes(&self, secure_boot: bool) -> Option<u64> {
        self.qemu.uefi_vars_template_bytes(secure_boot).await
    }

    async fn cpu_catalog(&self) -> Result<CpuProbe, DriverError> {
        self.qemu.cpu_catalog().await
    }

    async fn vcpu_props(
        &self,
        id: Uuid,
        names: &[String],
    ) -> Result<Vec<BTreeMap<String, bool>>, DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.vcpu_props(id, names).await
    }

    async fn set_vcpus(
        &self,
        id: Uuid,
        cpu: &CpuSpec,
        from: u16,
        to: u16,
        timeout: Duration,
    ) -> Result<VcpuChange, DriverError> {
        if self.containers.has(id) {
            return self.containers.set_vcpus(id, to);
        }
        self.qemu.set_vcpus(id, cpu, from, to, timeout).await
    }

    async fn set_memory(
        &self,
        id: Uuid,
        plugged_mib: u32,
        timeout: Duration,
    ) -> Result<u32, DriverError> {
        if self.containers.has(id) {
            return self.containers.set_memory(id, plugged_mib);
        }
        self.qemu.set_memory(id, plugged_mib, timeout).await
    }

    async fn balloon(&self, id: Uuid, take: Option<u64>) -> Result<u64, DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.balloon(id, take).await
    }

    async fn add_disk(
        &self,
        id: Uuid,
        index: usize,
        disk: &RuntimeDisk,
        port: u8,
    ) -> Result<AddOutcome, DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.add_disk(id, index, disk, port).await
    }

    async fn move_disk(
        &self,
        id: Uuid,
        position: usize,
        target: &RuntimeDisk,
        opts: &MirrorOptions,
    ) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.move_disk(id, position, target, opts).await
    }

    async fn settle_disk_move(&self, id: Uuid) -> Result<Option<bool>, DriverError> {
        if self.containers.has(id) {
            return Ok(None);
        }
        self.qemu.settle_disk_move(id).await
    }

    async fn remove_disk(
        &self,
        id: Uuid,
        index: usize,
        timeout: Duration,
    ) -> Result<bool, DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.remove_disk(id, index, timeout).await
    }

    async fn add_nic(
        &self,
        id: Uuid,
        index: usize,
        nic: &RuntimeNic,
        port: u8,
    ) -> Result<AddOutcome, DriverError> {
        if self.containers.has(id) {
            return self.containers.add_nic(id, nic).await;
        }
        self.qemu.add_nic(id, index, nic, port).await
    }

    async fn remove_nic(
        &self,
        id: Uuid,
        index: usize,
        timeout: Duration,
    ) -> Result<bool, DriverError> {
        if self.containers.has(id) {
            return self.containers.remove_nic(id, index).await;
        }
        self.qemu.remove_nic(id, index, timeout).await
    }

    async fn change_medium(
        &self,
        id: Uuid,
        index: usize,
        medium: Option<&RuntimeMedium>,
    ) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return Err(unsupported());
        }
        self.qemu.change_medium(id, index, medium).await
    }

    async fn set_tools_medium(
        &self,
        id: Uuid,
        iso: Option<&std::path::Path>,
    ) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return Ok(());
        }
        self.qemu.set_tools_medium(id, iso).await
    }

    async fn set_nic_qos(
        &self,
        id: Uuid,
        index: usize,
        nic: &RuntimeNic,
    ) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return self.containers.set_nic_qos(id, nic).await;
        }
        self.qemu.set_nic_qos(id, index, nic).await
    }

    async fn relink_nic(
        &self,
        id: Uuid,
        index: usize,
        from: &RuntimeNic,
        to: &RuntimeNic,
        timeout: Duration,
    ) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return self.containers.relink_nic(id, from, to, timeout).await;
        }
        self.qemu.relink_nic(id, index, from, to, timeout).await
    }

    async fn attach_usb(&self, id: Uuid, slot: u8) -> Result<crate::UsbEnds, DriverError> {
        self.qemu.attach_usb(id, slot).await
    }

    async fn detach_usb(&self, id: Uuid, slot: u8) -> Result<bool, DriverError> {
        self.qemu.detach_usb(id, slot).await
    }

    async fn usb_slots(&self, id: Uuid) -> Result<Vec<u8>, DriverError> {
        self.qemu.usb_slots(id).await
    }

    fn save_hardware(&self, id: Uuid, hw: &RunningHardware) -> Result<(), DriverError> {
        if self.containers.has(id) {
            return self.containers.save_hardware(id, hw);
        }
        self.qemu.save_hardware(id, hw)
    }

    fn saved_hardware(&self, id: Uuid) -> Option<RunningHardware> {
        if self.containers.has(id) {
            return self.containers.saved_hardware(id);
        }
        self.qemu.saved_hardware(id)
    }

    async fn repin(&self, id: Uuid, pin: &RuntimePinning) -> Result<usize, DriverError> {
        if self.containers.has(id) {
            return self.containers.repin(id, pin);
        }
        self.qemu.repin(id, pin).await
    }

    fn saved_pinning(&self, id: Uuid) -> Option<RuntimePinning> {
        if self.containers.has(id) {
            return self.containers.saved_pinning(id);
        }
        self.qemu.saved_pinning(id)
    }

    fn forget_pinning(&self, id: Uuid) {
        if self.containers.has(id) {
            return self.containers.forget_pinning(id);
        }
        self.qemu.forget_pinning(id)
    }

    async fn read_log(
        &self,
        id: Uuid,
        kind: orbivisor_types::vm_log::VmLogKind,
        tail_bytes: u64,
    ) -> Result<orbivisor_types::vm_log::VmLogTail, DriverError> {
        self.qemu.read_log(id, kind, tail_bytes).await
    }

    async fn start_restore_helper(
        &self,
        cfg: &HelperConfig,
        launch: &HelperLaunch,
    ) -> Result<RestoreHelper, DriverError> {
        self.qemu.start_restore_helper(cfg, launch).await
    }

    async fn sweep_restore_helpers(&self) -> usize {
        self.qemu.sweep_restore_helpers().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container::tests::{FakeUnits, fake, root};
    use crate::mock::MockHypervisor;

    fn spec(container: bool, disk: &std::path::Path) -> VmRuntimeSpec {
        let mut spec = serde_json::json!({
            "id": Uuid::now_v7(), "name": "x", "cpu": { "cores": 1 }, "memory_mib": 256,
            "firmware": "uefi", "machine": "virt", "nics": [],
            "disks": [{ "path": disk, "format": "raw", "bus": "virtio-blk", "boot_order": null }],
        });
        if container {
            spec["container"] = serde_json::json!({});
        }
        serde_json::from_value(spec).unwrap()
    }

    async fn event(events: &mut broadcast::Receiver<HypervisorEvent>) -> HypervisorEvent {
        tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .expect("an event")
            .unwrap()
    }

    #[tokio::test]
    async fn calls_go_to_the_side_that_runs_the_vm() {
        let dir = tempfile::tempdir().unwrap();
        let disk = root(dir.path(), "opl-rootfs");
        let units = Arc::new(FakeUnits::default());
        let qemu = Arc::new(MockHypervisor::default());
        let hv = SplitHypervisor::new(
            qemu.clone(),
            Arc::new(fake(dir.path(), units.clone()).await),
        );
        let mut events = hv.subscribe();
        let (vm, ct) = (spec(false, &disk), spec(true, &disk));
        hv.start(&vm, None).await.unwrap();
        assert_eq!(event(&mut events).await.id, vm.id);
        hv.start(&ct, None).await.unwrap();
        let started = event(&mut events).await;
        assert_eq!((started.id, started.kind), (ct.id, EventKind::Started));
        assert_eq!(units.started(), [ct.id]);
        assert!(qemu.inspect(ct.id).await.unwrap().is_none());

        let ids = |all: Vec<ActualState>| {
            let mut ids: Vec<_> = all.into_iter().map(|s| s.id).collect();
            ids.sort();
            ids
        };
        let mut both = vec![vm.id, ct.id];
        both.sort();
        assert_eq!(ids(hv.list().await.unwrap()), both);
        assert_eq!(
            hv.inspect(ct.id).await.unwrap().unwrap().status,
            RuntimeStatus::Running
        );
        assert!(!hv.guest_ping(ct.id).await.unwrap());
        let refused = hv.snapshot_save(ct.id, "t", false, false).await;
        assert!(matches!(refused, Err(DriverError::InvalidSpec(_))));

        hv.stop(ct.id, StopMode::Acpi).await.unwrap();
        let stopped = event(&mut events).await;
        let clean = EventKind::Stopped {
            guest_initiated: true,
        };
        assert_eq!((stopped.id, stopped.kind), (ct.id, clean));
        assert_eq!(ids(hv.list().await.unwrap()), [vm.id]);
        // 메모리를 되살려 켜는 것은 컨테이너에 없다.
        assert!(hv.start(&ct, Some("t")).await.is_err());
    }
}
