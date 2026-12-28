//! QEMU 커맨드라인 생성과 QMP 클라이언트.

pub mod cmdline;
pub mod cpu;
pub mod cvm_measure;
pub mod firmware;
pub mod gpu;
pub mod host;
pub mod iso9660;
pub mod paths;
pub mod qga;
pub mod qmp;
pub mod secret;

pub use cmdline::{
    CmdlineError, HELPER_PROTO, HELPER_SANDBOX, HELPER_SANDBOX_DROPPED, HelperDisk, HelperDrop,
    LIVE_RESTORE_RECONNECT_SECS, LiveRestoreDisk, LiveRestoreSource, MAX_HELPER_DISKS, PROXY_PORT,
    PassedDisk, PassedFds, PassedImage, PassedTap, RestoreHelperArgs, VM_SANDBOX, build_cmdline,
    build_incoming_cmdline, build_live_restore_cmdline, build_replica_receiver_cmdline,
    build_restore_helper_cmdline, build_vm_cmdline,
};
pub use cpu::{CpuProbe, CpuProbeError, CpuProbeReplies};
pub use firmware::FirmwarePair;
pub use gpu::gpu_args;
pub use host::{
    Accel, BoxImage, HostCvm, HostProfile, SnpHost, TdxHost, hotplug_caps, kvm_available,
};
pub use paths::{PathError, RuntimePaths};
pub use qmp::{
    BackupSync, BitmapInfo, BlockNode, BlockStats, FdSet, HotpluggableCpu, JobInfo, MEDIUM_OPAQUE,
    MigrationInfo, MigrationParameters, MigrationRam, MigrationState, NbdBlockdev, QmpClient,
    QmpError, QmpEvent, RunState, TlsEndpoint, TransactionAction, change_drive_medium,
    change_medium, medium_opaque,
};
pub use secret::{
    LaunchSecrets, MASTER_KEY_FILE, MASTER_SECRET, MasterKey, SealedDisk, SealedSecret,
};
