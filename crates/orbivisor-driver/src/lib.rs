//! 하이퍼바이저, 스토리지, 호스트 네트워크 드라이버. reconciler와 API는 트레이트만 보고, 구현은 여기서 고른다.

pub mod affinity;
pub mod backup_serve;
pub mod bgp;
pub mod ceph;
pub mod conntrack;
// 시스템 컨테이너(계획 175)
pub mod container;
pub mod core_sched;
// 기밀 VM 능력·증명 재료(계획 106)
pub mod cvm;
// 노드 내장 DHCP(계획 107 §5): 코덱·답 고르기·프레임·tap 소켓
pub mod dhcp;
// 켤 때 디스크를 fd로 넘기기(계획 98-2)
mod disk_fds;
pub mod distro;
pub mod error;
pub mod fc;
pub mod file_restore;
pub mod firewall;
// FT VM의 tap 막기(계획 177)
pub mod ft_gate;
pub mod guest_tools;
// 노드 GPU 찾기·묶기·MIG(계획 94-2)
pub mod gpu;
pub mod hostcheck;
pub mod hypervisor;
pub mod import_dir;
pub mod journal;
pub mod lb_proxy;
pub mod luns;
pub mod migration;
pub mod mock;
pub mod mounts;
pub mod net;
pub mod nflog;
pub mod nvme;
pub mod ovn;
pub mod port_mirror;
pub mod qemu;
pub mod qemu_user;
mod records;
pub mod replication;
pub mod san;
pub mod selinux;
// VM과 컨테이너를 한 하이퍼바이저로(계획 175)
pub mod split;
pub mod storage;
pub mod tpm;
// 노드에 꽂힌 USB 장치(계획 187)
pub mod usb;
pub mod usb_filter;
pub mod usb_relay;
pub mod usb_unit;
pub mod vip;
pub mod virtiofs;
// 노드 간 암호화(계획 182)
pub mod wire;
// DPM 대기·깨우기의 노드 몫(계획 93-5): WoL 보내기, WoL 켜기·OS 정상 종료
pub mod wake;

pub use backup_serve::{
    BACKUP_SERVE_COMMAND, ServeHelper, backup_serve_alive, backup_serve_unit, start_backup_serve,
    stop_backup_serve,
};
pub use distro::Distro;
pub use error::DriverError;
pub use firewall::{
    Firewall, FirewallNic, LogLimits, Nft, Observe, PortSecurity, RemoteSet, ruleset, ruleset_with,
};
pub use hostcheck::{
    IpLink, LLDP_TIMEOUT, LinkProbe, NetFs, PING_TIMEOUT, PROBE_TIMEOUT, Paths, ProbeError,
    ProcBonding, ProcPort, RBD_PROBE_TIMEOUT, attach_lldp, bond_detail, bond_status, find_in_path,
    interfaces, iscsi_logged_in, iscsi_sessions, link_state, lldp_neighbors, parse_ip_addr,
    parse_lldp_neighbors, parse_proc_bonding, parse_pvs, ping, ping_args, probe_dir, pv_paths, pvs,
    rados, rados_args, rados_result, refresh_interfaces, reported_interfaces,
};
pub use hypervisor::{
    ActualState, AddOutcome, BackupTarget, BitmapInfo, CpuProbe, DiskBitmaps, DiskCounters,
    DiskIoError, EventKind, FinalRead, FleeceDisk, FleeceExport, FleeceRequest, GuestExecOutput,
    GuestFreeze, Hypervisor, HypervisorEvent, LiveRestoreJob, MigrationProgress, Quiesced,
    RuntimeStatus, StopMode, UsbEnds, VcpuChange,
};
pub use migration::{
    CatchUp, CatchUpState, FLEET_MIGRATION_SOCKET, FLEET_NBD_SOCKET, IncomingPorts,
    MIGRATION_TLS_ID, MigrateOptions, MigrateTarget, MirrorOptions, MirrorProgress, MirrorTarget,
    NBD_TLS_ID, SwitchoverHook, format_duration, migration_tls_dir, tcp_uri, unix_socket,
    write_migration_tls,
};
pub use mock::{
    CatchUpCall, GuestAnswer, HotplugCall, IncrementalCall, MOCK_INCREMENT_BYTES, MockGuestFs,
    MockGuestPatch, MockHypervisor, ReplicationCall, mock_cpu_probe,
};
pub use net::{HostNet, IpRoute, Overlay, OverlayChanges, Tap, Veth};
pub use orbivisor_types::runtime::{LiveRestoreDisk, LiveRestoreSource};
pub use orbivisor_types::storage::SourceFormat;
pub use qemu::{QemuConfig, QemuHypervisor, sandbox_supported, uefi_vars_path, vm_state_dir};
pub use qemu_user::QemuUser;
pub use records::local_records;
pub use replication::{REPLICA_TLS_ID, ReceiverExport, ReplicaDiskTarget, ReplicateRequest};
pub use storage::{
    Capacity, ConvertProgress, DirStorage, DiskLocation, ISO_HEADER_LEN, LvInfo, LvmOps,
    LvmSharedStorage, LvmThinStorage, NbdSource, NbdTarget, RBD_DEFAULT_USER, RbdOps, RbdSnapshot,
    RbdSpace, RbdStorage, Reclaimed, Room, Storage, Storages, SystemLvm, SystemRbd, SystemZfs,
    VgInfo, VolumeInfo, VolumeKeys, VolumeSource, Wipe, WipeProgress, ZfsDataset, ZfsOps,
    ZfsSnapshot, ZfsSpace, ZfsStorage, ZvolInfo, add_volume_keys, check_pool_root, create_overlay,
    disk_location, is_iso_image, nbd_chain_source, nbd_source, nbd_target, parse_ceph_df,
    parse_ceph_fsid, parse_lvs, parse_vgs, parse_zfs_dataset, pool_root, set_secret_dir,
    vg_has_old_size, with_convert_progress, with_source_key, with_volume_keys,
};
pub use tpm::{
    KeepFirmware, SwtpmConfig, adopt_firmware_epoch, firmware_epoch_differs, read_firmware_epoch,
    tpm_state_path, vm_tpm_dir, write_firmware_epoch,
};
pub use vip::{IpVip, VipAddress, VipNet, VipRecord, on_link, parse_addresses, release_recorded};
pub use wake::{
    CommandHostPower, HostPower, MemoryHostPower, MemoryWakeSender, UdpWakeSender, WakeSender,
};
