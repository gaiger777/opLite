use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use orbivisor_qemu::QmpError;
use orbivisor_qemu::cmdline::SCSI_CONTROLLER;
use orbivisor_qemu::qga::Decoys;
use orbivisor_types::backup::{BITMAP_PREFIX, is_backup_bitmap};
use orbivisor_types::cloud_init::CloudInitSeed;
use orbivisor_types::cpu::{Bits, CatalogModel, CpuCatalogSpec};
use orbivisor_types::file_restore::{
    GuestFileAnswer, GuestFileOp, GuestOsKind, guest_restore_caps,
};
use orbivisor_types::guest::GuestInfo;
use orbivisor_types::node::{FirmwareCaps, NodeHotplug};
use orbivisor_types::ransomware::Restraint;
use orbivisor_types::replication::{MIGRATION_BITMAP_PREFIX, migration_bitmap};
use orbivisor_types::runtime::{
    ImageFormat, LiveRestoreDisk, NO_PORT, RuntimeDisk, RuntimeMedium, RuntimeNic, RuntimePinning,
    VmRuntimeSpec,
};
use orbivisor_types::vm::{Arch, CpuSpec, DiskBus, MachineType, RunningHardware};
use tokio::sync::{Notify, broadcast};
use uuid::Uuid;

use crate::container::RootfsRequest;
use crate::error::DriverError;
use crate::hypervisor::{
    ActualState, AddOutcome, BackupTarget, BitmapInfo, CpuProbe, DiskBitmaps, DiskCounters,
    DiskIoError, EventKind, FleeceDisk, FleeceExport, FleeceRequest, GuestExecOutput, GuestFreeze,
    Hypervisor, HypervisorEvent, LiveRestoreJob, Quiesced, RuntimeStatus, StopMode, VcpuChange,
};
use crate::migration::{
    CatchUp, CatchUpState, IncomingPorts, MigrateOptions, MigrateTarget, MirrorOptions,
    MirrorProgress, MirrorTarget, format_duration,
};
use crate::replication::{ReceiverExport, ReplicaDiskTarget, ReplicateRequest};

/// 따로 정하지 않았을 때 `qemu_version`이 돌려주는 버전
pub const MOCK_QEMU_VERSION: &str = "8.2.2";

/// 따로 정하지 않았을 때 `cpu_catalog`가 돌려주는 탐침 결과: x86_64 KVM Intel 노드, 플래그 다섯, 모델 셋(`Skylake-Server-v5`는
/// 켤 수 있고, `Icelake-Server-v7`은 `avx512vbmi`가 없어 못 켜며, `Icelake-Server`는 그 별칭)
pub fn mock_cpu_probe() -> CpuProbe {
    let flags: Vec<String> = ["aes", "avx2", "avx512f", "avx512vbmi", "sse4.2"]
        .map(String::from)
        .to_vec();
    let bits = |names: &[&str]| {
        Bits::from_indices(
            names
                .iter()
                .map(|n| flags.iter().position(|f| f == n).unwrap()),
        )
    };
    let model = |name: &str, missing: &[&str], features: &[&str]| CatalogModel {
        name: name.into(),
        alias_of: None,
        vendor: Some("GenuineIntel".into()),
        missing: bits(missing),
        missing_other: Vec::new(),
        features: Some(bits(features)),
        migration_safe: true,
        deprecated: false,
    };
    let catalog = CpuCatalogSpec {
        arch: Arch::X86_64,
        accel: "kvm".into(),
        qemu: MOCK_QEMU_VERSION.into(),
        machine: MachineType::Q35,
        supported: bits(&["aes", "avx2", "avx512f", "sse4.2"]),
        vendor: Some("GenuineIntel".into()),
        models: vec![
            CatalogModel {
                alias_of: Some("Icelake-Server-v7".into()),
                features: None,
                ..model("Icelake-Server", &["avx512vbmi"], &[])
            },
            model(
                "Icelake-Server-v7",
                &["avx512vbmi"],
                &["aes", "avx2", "avx512f", "avx512vbmi", "sse4.2"],
            ),
            model(
                "Skylake-Server-v5",
                &[],
                &["aes", "avx2", "avx512f", "sse4.2"],
            ),
        ],
        flags: flags.clone(),
    };
    CpuProbe {
        catalog,
        vendor: Some("GenuineIntel".into()),
        model_id: Some("Mock Intel Xeon".into()),
    }
}

/// `mirror_disks`가 디스크 하나마다 복사한 것으로 알리는 바이트(가짜 진행률)
pub const MOCK_MIRROR_BYTES: u64 = 1 << 30;

/// `incremental_backup` 호출 한 번: (VM, 앞 비트맵, 새 비트맵, 대상)
pub type IncrementalCall = (Uuid, String, String, Vec<BackupTarget>);

/// `replicate_disks`가 증분(기준 비트맵 있음) 디스크 하나마다 보낸 것으로 알리는 바이트
pub const MOCK_INCREMENT_BYTES: u64 = 1 << 20;

/// `replicate_disks` 호출 하나([`MockHypervisor::replications`]). 실패한 호출 포함
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplicationCall {
    pub vm: Uuid,
    /// 새 비트맵
    pub bitmap: String,
    /// 디스크마다의 대상(기준 비트맵이 있으면 증분)
    pub targets: Vec<ReplicaDiskTarget>,
    /// 성공했으면 보낸 바이트(전체 디스크는 [`MOCK_MIRROR_BYTES`], 증분은 [`MOCK_INCREMENT_BYTES`])
    pub bytes: Option<u64>,
}

/// `catch_up_disks` 호출 하나([`MockHypervisor::catch_ups`]). 실패한 호출 포함
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatchUpCall {
    pub vm: Uuid,
    /// 마이그레이션 Task
    pub task: Uuid,
    pub targets: Vec<MirrorTarget>,
    /// 디스크마다 첫 패스의 기준 비트맵
    pub base: Vec<Option<String>>,
    /// 성공했으면 한 패스 수와 보낸 바이트(첫 패스는 기준이 있는 디스크마다 [`MOCK_INCREMENT_BYTES`], 없는 디스크마다
    /// [`MOCK_MIRROR_BYTES`], 다음 패스는 디스크마다 [`MOCK_INCREMENT_BYTES`])
    pub done: Option<(u8, u64)>,
}

/// 핫플러그 호출 하나([`MockHypervisor::hotplug_calls`]). 실패한 호출 포함
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotplugCall {
    SetVcpus {
        id: Uuid,
        from: u16,
        to: u16,
    },
    SetMemory {
        id: Uuid,
        plugged_mib: u32,
    },
    AddDisk {
        id: Uuid,
        index: usize,
        port: u8,
    },
    RemoveDisk {
        id: Uuid,
        index: usize,
    },
    AddNic {
        id: Uuid,
        index: usize,
        port: u8,
    },
    RemoveNic {
        id: Uuid,
        index: usize,
    },
    /// CD-ROM 드라이브 `index`의 매체 바꾸기(None = 빼기)
    ChangeMedium {
        id: Uuid,
        index: usize,
        medium: Option<PathBuf>,
    },
    /// NIC `index`의 속도 제한(계획 67 — 런타임 tap의 `qos`, SDN·user NIC는 None)
    SetNicQos {
        id: Uuid,
        index: usize,
        qos: Option<orbivisor_types::qos::NicQos>,
    },
    /// NIC `index`의 tap을 다른 브리지로(계획 67 §9.4 — `to_ovn`이면 OVS `br-int`)
    RelinkNic {
        id: Uuid,
        index: usize,
        to_ovn: bool,
    },
}

/// 실행 중인 VM의 핫플러그 상태(켤 때 런타임 스펙에서 정하고 핫플러그 호출이 바꾼다)
#[derive(Debug, Clone, Default)]
struct HotState {
    vcpus: u16,
    plugged_mib: u32,
    /// virtio-mem 크기(상한 − 켤 때 메모리). 0이면 virtio-mem이 없다.
    vmem_mib: u32,
    /// 빈 루트 포트 수
    ports: u8,
    /// 장치 id(`disk{i}-dev`·`nic{i}`·`cd{i}-dev`·`cidata-dev`)와 그 루트 포트(켤 때 단 장치는 None — `pcie.0`이라 뗄 수
    /// 없다)
    devices: BTreeMap<String, Option<u8>>,
    /// CD-ROM 드라이브마다 넣은 매체 파일(빈 드라이브는 None)
    media: Vec<Option<PathBuf>>,
    /// 켤 때 넣은 cloud-init 씨앗
    seed: Option<CloudInitSeed>,
    /// 게스트 도구 CD 드라이브(계획 96)의 매체. 드라이브가 없으면 None, 빈 드라이브는 Some(None).
    tools: Option<Option<PathBuf>>,
    /// virtio-scsi 디스크 컨트롤러가 있다(계획 88). scsi 디스크는 루트 포트 대신 [`NO_PORT`]로 적는다(언제든 뗀다).
    scsi: bool,
}

/// [`MockHypervisor::freeze_guest`]의 손잡이. 녹이거나 버려지면 `pause_calls`에 `thaw`를 적는다.
struct MockFreeze {
    state: Arc<Mutex<MockState>>,
    id: Uuid,
    quiesced: Option<Quiesced>,
}

#[async_trait]
impl GuestFreeze for MockFreeze {
    async fn thaw(mut self: Box<Self>) -> Quiesced {
        self.quiesced.take().unwrap_or_default()
    }
}

impl Drop for MockFreeze {
    fn drop(&mut self) {
        self.state.lock().unwrap().pauses.push((self.id, "thaw"));
    }
}

/// 게스트 에이전트가 `guest_ping`에 어떻게 답하는지([`MockHypervisor::set_guest_agent`])
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestAnswer {
    /// 채널이 없다(오류).
    None,
    /// 답한다(true).
    Ok,
    /// 답하지 않는다(false, 게스트 에이전트 없음·멈춤).
    Hang,
    /// 얼리기·녹이기(훅)를 하는 중이다([`DriverError::GuestAgentBusy`]).
    Busy,
}

/// 가짜 게스트 파일시스템([`MockHypervisor::set_guest_fs`]): 게스트 에이전트의 `guest-file-*`·`guest-exec`(Linux의
/// `/bin/mkdir -p`·`/bin/mv -f -T`·`/bin/rm -f`)를 메모리 나무로 흉내 낸다. 부모 디렉터리가 없으면 쓰기를 거절한다.
#[derive(Debug, Clone)]
pub struct MockGuestFs {
    pub os: GuestOsKind,
    /// `guest-file-*`를 허락하는지
    pub file_write: bool,
    /// `guest-exec`를 허락하는지
    pub exec: bool,
    /// Orbivisor 에이전트의 `orbivisor-net-apply`를 알리는지(계획 128). 받으면 `nmcli`·이번 켜짐에만으로 답한다.
    pub net_apply: bool,
    /// `orbivisor-update`(계획 140): None이면 경로의 `SHA256SUMS`·`SHA256SUMS.sig`·`VERSION`을 보고 바꾼다(게스트 정보의
    /// 에이전트 판이 `VERSION`이 됨), Some이면 그 문구로 거절한다(키 없는 빌드·정책 `deny`).
    pub agent_update_refusal: Option<String>,
    pub files: BTreeMap<String, Vec<u8>>,
    pub dirs: BTreeSet<String>,
    /// 한 일(`open /a`, `write 3`, `exec /bin/mkdir -p -- /a` …)
    pub ops: Vec<String>,
    /// 이만큼 쓰기를 받은 뒤 쓰기를 거절한다(시험).
    pub fail_writes_after: Option<usize>,
    /// 있는지 알 수 없는 경로(읽기로 열 수 없음 — `Exists`가 `Refused`)
    pub unreadable: BTreeSet<String>,
    /// 지금 열린 핸들
    open: HashMap<i64, String>,
    next_handle: i64,
    writes: usize,
    /// `orbivisor-patch-*`(계획 199). None이면 명령을 모르는 에이전트다.
    pub patch: Option<MockGuestPatch>,
}

/// 가짜 게스트의 패치 명령: 시작하면 다음 상태 물음에 끝나 있다.
#[derive(Debug, Clone, Default)]
pub struct MockGuestPatch {
    /// 끝난 일이 알리는 상태(`op`·`error`·`boot_id`·`kernel_waits`는 덮어쓴다)
    pub status: orbivisor_types::guest_patch::GuestPatchStatus,
    /// 확인한 글
    pub texts: BTreeMap<String, String>,
    /// 설치한 뒤의 글(비었으면 그대로)
    pub after: BTreeMap<String, String>,
    /// 설치한 뒤 다시 켜야 커널이 바뀐다.
    pub new_kernel: bool,
    /// 이 말로 끝나는 일(`check`·`apply`)
    pub fail: BTreeMap<String, String>,
    /// 도는 채로 끝나지 않는다.
    pub stuck: bool,
    op: Option<String>,
    boot: u32,
    installed_on: Option<u32>,
}

impl MockGuestPatch {
    fn run(&mut self, op: &orbivisor_types::guest_patch::GuestPatchOp) -> GuestFileAnswer {
        use base64::Engine;
        use orbivisor_types::guest_patch::GuestPatchOp;
        match op {
            GuestPatchOp::Check { .. } => self.op = Some("check".into()),
            GuestPatchOp::Apply { .. } => {
                self.op = Some("apply".into());
                if !self.fail.contains_key("apply") && !self.stuck {
                    if !self.after.is_empty() {
                        self.texts = std::mem::take(&mut self.after);
                    }
                    self.installed_on = self.new_kernel.then_some(self.boot);
                }
            }
            GuestPatchOp::Status => {
                let mut status = Box::new(self.status.clone());
                status.error = (self.op.as_ref()).and_then(|op| self.fail.get(op).cloned());
                status.op.clone_from(&self.op);
                status.running = self.stuck && self.op.is_some();
                status.boot_id = format!("boot-{}", self.boot);
                status.kernel_waits = self.installed_on == Some(self.boot);
                status.reboot_required = status.kernel_waits;
                return GuestFileAnswer::PatchStatus { status };
            }
            GuestPatchOp::Read { section, offset } => {
                let text = self.texts.get(section).cloned().unwrap_or_default();
                let rest = &text.as_bytes()[(*offset).min(text.len())..];
                // 조각이 여럿이 되게 조금씩 준다.
                let piece = &rest[..rest.len().min(1024)];
                return GuestFileAnswer::PatchText {
                    data: base64::engine::general_purpose::STANDARD.encode(piece),
                    size: text.len(),
                };
            }
        }
        GuestFileAnswer::PatchStatus {
            status: Box::default(),
        }
    }
}

impl MockGuestFs {
    /// 모든 명령을 허락하는 Linux 게스트(디렉터리 `/`와 `dirs`)
    pub fn linux(dirs: &[&str]) -> Self {
        let mut all: BTreeSet<String> = BTreeSet::from(["/".to_string()]);
        all.extend(dirs.iter().map(|d| d.to_string()));
        MockGuestFs {
            os: GuestOsKind::Linux,
            file_write: true,
            exec: true,
            net_apply: false,
            agent_update_refusal: None,
            files: BTreeMap::new(),
            dirs: all,
            ops: Vec::new(),
            fail_writes_after: None,
            unreadable: BTreeSet::new(),
            open: HashMap::new(),
            next_handle: 1000,
            writes: 0,
            patch: None,
        }
    }

    /// 지금 열린 핸들 수(닫지 않은 것)
    pub fn open_handles(&self) -> usize {
        self.open.len()
    }

    fn parent(path: &str) -> String {
        match path.rsplit_once('/') {
            Some(("", _)) | None => "/".into(),
            Some((p, _)) => p.into(),
        }
    }

    fn refused(message: &str) -> GuestFileAnswer {
        GuestFileAnswer::Refused {
            message: format!("guest agent error (GenericError): {message}"),
        }
    }

    fn run(&mut self, op: &GuestFileOp) -> GuestFileAnswer {
        use base64::Engine;
        match op {
            GuestFileOp::Caps => {
                let on = |c: &str, yes: bool| (c.to_string(), yes);
                let commands = [
                    on("guest-file-open", self.file_write),
                    on("guest-file-write", self.file_write),
                    on("guest-file-flush", self.file_write),
                    on("guest-file-close", self.file_write),
                    on("guest-exec", self.exec),
                    on("guest-exec-status", self.exec),
                    on("orbivisor-net-apply", self.net_apply),
                ];
                GuestFileAnswer::Caps {
                    caps: guest_restore_caps(self.os, &commands),
                }
            }
            GuestFileOp::Exists { path } => {
                self.ops.push(format!("exists {path}"));
                if self.unreadable.contains(path) {
                    return Self::refused("failed to open file: Permission denied");
                }
                GuestFileAnswer::Exists {
                    exists: self.files.contains_key(path) || self.dirs.contains(path),
                }
            }
            GuestFileOp::Open { path } => {
                self.ops.push(format!("open {path}"));
                if !self.file_write {
                    return Self::refused("command guest-file-open has been disabled");
                }
                if !self.dirs.contains(&Self::parent(path)) {
                    return Self::refused("failed to open file: No such file or directory");
                }
                if self.dirs.contains(path) {
                    return Self::refused("failed to open file: Is a directory");
                }
                self.files.insert(path.clone(), Vec::new());
                self.next_handle += 1;
                self.open.insert(self.next_handle, path.clone());
                GuestFileAnswer::Opened {
                    handle: self.next_handle,
                }
            }
            GuestFileOp::Write { handle, data } => {
                self.ops.push(format!("write {handle}"));
                if self.fail_writes_after.is_some_and(|n| self.writes >= n) {
                    return Self::refused("failed to write to file: No space left on device");
                }
                let Some(path) = self.open.get(handle) else {
                    return Self::refused("handle not found");
                };
                let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) else {
                    return Self::refused("invalid base64");
                };
                self.writes += 1;
                self.files
                    .entry(path.clone())
                    .or_default()
                    .extend_from_slice(&bytes);
                GuestFileAnswer::Written {
                    count: bytes.len() as u64,
                }
            }
            GuestFileOp::Close { handle } => {
                self.ops.push(format!("close {handle}"));
                match self.open.remove(handle) {
                    Some(_) => GuestFileAnswer::Closed,
                    None => Self::refused("handle not found"),
                }
            }
            GuestFileOp::NetApply { request } => {
                self.ops.push(format!(
                    "net-apply {}",
                    serde_json::to_string(request).unwrap_or_default()
                ));
                if !self.net_apply {
                    return Self::refused("command orbivisor-net-apply has been disabled");
                }
                GuestFileAnswer::NetApplied {
                    method: "nmcli".into(),
                    persistent: false,
                }
            }
            // 에이전트처럼: 서명·체크섬 목록을 읽지 못하면 "cannot read …"로 거절하고, 바꾸면 `VERSION` 첫 줄을 답한다.
            GuestFileOp::AgentUpdate { path } => {
                self.ops.push(format!("agent-update {path}"));
                if let Some(why) = &self.agent_update_refusal {
                    return Self::refused(why);
                }
                for f in ["SHA256SUMS", "SHA256SUMS.sig"] {
                    if !self.files.contains_key(&format!("{path}/{f}")) {
                        return Self::refused(&format!(
                            "cannot read {path}/{f}: No such file or directory (os error 2)"
                        ));
                    }
                }
                let version = self.files.get(&format!("{path}/VERSION")).and_then(|v| {
                    String::from_utf8_lossy(v)
                        .lines()
                        .next()
                        .map(|l| l.trim().to_string())
                });
                GuestFileAnswer::AgentUpdated { version }
            }
            GuestFileOp::Patch { patch } => {
                let (command, args) = patch.command();
                self.ops.push(format!("{command} {args}"));
                match &mut self.patch {
                    Some(p) => p.run(patch),
                    None => GuestFileAnswer::Refused {
                        message: format!(
                            "guest agent error (CommandNotFound): The command {command} has not been found"
                        ),
                    },
                }
            }
            GuestFileOp::Exec { path, args } => {
                self.ops.push(format!("exec {path} {}", args.join(" ")));
                if !self.exec {
                    return Self::refused("command guest-exec has been disabled");
                }
                let code = match (path.as_str(), args.as_slice()) {
                    ("/bin/mkdir", [p, dd, dir]) if p == "-p" && dd == "--" => {
                        let mut d = dir.clone();
                        let mut add = Vec::new();
                        while d != "/" {
                            if self.files.contains_key(&d) {
                                return GuestFileAnswer::Exited {
                                    code: 1,
                                    stderr: format!("mkdir: {d}: File exists"),
                                };
                            }
                            add.push(d.clone());
                            d = Self::parent(&d);
                        }
                        self.dirs.extend(add);
                        0
                    }
                    ("/bin/mv", [f, t, dd, from, to]) if f == "-f" && t == "-T" && dd == "--" => {
                        if self.dirs.contains(to) || !self.dirs.contains(&Self::parent(to)) {
                            1
                        } else if let Some(data) = self.files.remove(from) {
                            self.files.insert(to.clone(), data);
                            0
                        } else {
                            1
                        }
                    }
                    ("/bin/rm", [f, dd, p]) if f == "-f" && dd == "--" => {
                        self.files.remove(p);
                        0
                    }
                    _ => 0,
                };
                GuestFileAnswer::Exited {
                    code,
                    stderr: if code == 0 {
                        String::new()
                    } else {
                        format!("{path} failed")
                    },
                }
            }
        }
    }
}

/// 메모리 안에서만 동작하는 하이퍼바이저. reconciler 테스트에서 장애를 주입하는 데 쓴다.
pub struct MockHypervisor {
    state: Arc<Mutex<MockState>>,
    events: broadcast::Sender<HypervisorEvent>,
    /// 멈춘 `snapshot_save`가 들어왔다
    save_reached: Notify,
    /// 멈춘 `start`가 들어왔다
    start_reached: Notify,
    /// 멈춘 `start`를 놓아준다
    start_released: Notify,
    /// 성공한 `snapshot_save`마다 (VM, 태그)로 부른다.
    #[allow(clippy::type_complexity)]
    on_snapshot: Mutex<Option<Box<dyn Fn(Uuid, &str) + Send + Sync>>>,
    /// 멈춘 `mirror_disks`가 들어왔다
    mirror_reached: Notify,
    /// 멈춘 `mirror_disks`를 놓아준다
    mirror_released: Notify,
    /// 멈춘 `incoming_wait`가 들어왔다
    incoming_wait_reached: Notify,
    /// 멈춘 `incoming_wait`를 놓아준다
    incoming_wait_released: Notify,
    /// 멈춘 `set_vcpus`가 들어왔다
    hotplug_reached: Notify,
    /// 멈춘 `set_vcpus`를 놓아준다
    hotplug_released: Notify,
    /// 멈춘 `replicate_disks`가 들어왔다
    replicate_reached: Notify,
    /// 멈춘 `replicate_disks`를 놓아준다
    replicate_released: Notify,
}

#[derive(Default)]
struct MockState {
    vms: HashMap<Uuid, u32>,
    /// 붙은 USB 자리와 QEMU 쪽 연결
    usb: BTreeMap<(Uuid, u8), std::os::unix::net::UnixStream>,
    next_pid: u32,
    fail_next_start: Option<DriverError>,
    /// 이후의 `start`를 차례로 실패시킬 오류들(`fail_next_start` 다음에 쓴다)
    fail_starts: VecDeque<DriverError>,
    /// `start`가 이만큼 기다린 뒤에 동작한다.
    start_delay: Option<Duration>,
    /// 다음 `start` 한 번을 `release_start`까지 멈춘다.
    hold_next_start: bool,
    /// 켠 컨테이너. 에이전트 없이 얼린다.
    containers: HashSet<Uuid>,
    /// 만든 컨테이너 루트와 다음 한 번을 실패시킬 오류
    rootfs_builds: Vec<(Uuid, RootfsRequest)>,
    fail_next_rootfs: Option<DriverError>,
    /// 다음 `snapshot_save`·`snapshot_delete` 한 번을 실패시킬 오류
    fail_next_snapshot: Option<DriverError>,
    /// 다음 `snapshot_save` 한 번을 VM이 꺼지거나 `release_snapshot_save`까지 멈춘다.
    hang_next_save: bool,
    /// 멈춘 `snapshot_save`를 놓아준다.
    release_save: bool,
    /// QMP를 붙잡는 작업(멈춘 `snapshot_save`)이 도는 VM과 그 작업 이름
    busy: HashMap<Uuid, &'static str>,
    /// 살아 있지만 QMP로 다룰 수 없는 VM
    unresponsive: HashSet<Uuid>,
    /// SIGKILL에도 끝나지 않는(D 상태) VM. `stop(Kill)`이 시간 초과로 실패한다.
    unkillable: HashSet<Uuid>,
    console_dir: Option<PathBuf>,
    /// 새로 띄우려 한 VM과 불러오려 한 스냅샷 태그 (실패한 시도 포함)
    launches: Vec<(Uuid, Option<String>)>,
    /// VM별 내부 스냅샷 (태그, 메모리 포함)
    snapshots: HashMap<Uuid, Vec<(String, bool)>>,
    /// `block_resize`로 바꾼 (VM, 디스크 번호)별 크기
    disk_sizes: HashMap<(Uuid, usize), u64>,
    /// `refresh_disk`로 다시 연 (VM, 디스크 순번)(차례대로)
    refreshed_disks: Vec<(Uuid, usize)>,
    /// `nospace_disks`가 알릴 VM별 디스크 순번
    nospace: HashMap<Uuid, Vec<usize>>,
    /// `io_errors`가 알릴 VM별 디스크 I/O 오류(계획 109)
    io_errors: HashMap<Uuid, Vec<DiskIoError>>,
    /// `restrain`이 정한 VM별 제한
    restraints: HashMap<Uuid, Restraint>,
    /// `guest_decoys`의 답과 받은 (둘지, 번호)
    decoys: HashMap<Uuid, Decoys>,
    decoy_calls: Vec<(Uuid, bool, u64)>,
    /// 게스트가 에이전트 포트를 닫은 VM
    agents_closed: HashSet<Uuid>,
    /// `sample_writes`가 알릴 VM별 눌리지 않는 몫
    write_samples: HashMap<Uuid, u8>,
    /// `snapshot_disk`로 디스크 하나에 만든 (VM, 디스크 번호)별 태그(볼륨 스냅샷, 계획 88)
    disk_snapshots: HashMap<(Uuid, usize), Vec<String>>,
    /// `pause`로 멈추고 아직 `resume`하지 않은 VM
    paused: HashSet<Uuid>,
    /// 멈춘 채 남은 표시(`paused-by-opl`)가 있는 VM(이전 opld가 멈춘 채 죽었다)
    marked: HashSet<Uuid>,
    /// `pause`·`resume` 호출 (VM, 이름)
    pauses: Vec<(Uuid, &'static str)>,
    /// 조회에 드러낼 상태(QEMU가 스스로 멈춘 상태 등)
    statuses: HashMap<Uuid, RuntimeStatus>,
    /// `set_qemu_version`으로 정한 QEMU 버전
    qemu_version: Option<String>,
    /// `set_running_machine`으로 정한 판 있는 머신 꼴 이름(계획 143-4)
    running_machine: Option<String>,
    /// `start_incoming`이 받은 머신 꼴 이름(VM별 마지막, 계획 143-4)
    incoming_machines: HashMap<Uuid, Option<String>>,
    /// 받는 중 표시가 있는 VM(`start_incoming`으로 띄우고 아직 `finish_incoming`하지 않음)과 그
    /// 마이그레이션 Task
    incoming: HashMap<Uuid, Uuid>,
    /// 마이그레이션이 만든 상태: 받는 쪽 `inmigrate`·받은 뒤 멈춤, 보낸 원본 `postmigrate`.
    /// VM이 꺼지면 사라진다.
    migration_status: HashMap<Uuid, RuntimeStatus>,
    /// 다음 `migrate` 한 번을 실패시킬 오류
    fail_next_migrate: Option<DriverError>,
    /// 다음 `incoming_wait` 한 번을 실패시킬 오류. 실제 QEMU처럼 받는 QEMU는 끝난다.
    fail_next_incoming: Option<DriverError>,
    /// `migrate` 호출 (VM, 보낸 곳). 실패한 호출 포함
    migrations: Vec<(Uuid, MigrateTarget)>,
    /// 보내는 중인 마이그레이션이 있는 VM(누구도 끝을 기다리지 않는다). 원본은 돈다.
    outgoing: HashSet<Uuid>,
    /// 다음 `migrate` 한 번을 이 오류로 실패시키되 마이그레이션은 보내는 중으로 남긴다.
    fail_next_migrate_unfinished: Option<DriverError>,
    /// `cancel_migration`이 취소하는 사이에 마이그레이션이 끝난다(원본은 `postmigrate`).
    complete_on_cancel: bool,
    /// `migrate`가 이만큼 기다린 뒤에 동작한다.
    migrate_delay: Option<Duration>,
    /// VM별 더러워지는 속도(바이트/초, 계획 118). 없으면 0이다.
    dirty_rates: HashMap<Uuid, u64>,
    /// `migrate` 호출의 대역폭 상한(VM, `MigrateOptions::bandwidth`)
    migrate_bandwidths: Vec<(Uuid, Option<u64>)>,
    /// 지금 `migrate` 안에 있는 VM(기다리는 중)과 그 수의 최댓값
    sending: HashSet<Uuid>,
    max_sending: usize,
    /// VM별 디스크 형식(마지막으로 띄운 스펙의 디스크 순서). 비트맵이 persistent인지 정한다.
    disk_formats: HashMap<Uuid, Vec<ImageFormat>>,
    /// VM별 디스크마다의 dirty bitmap. 실행 중일 때만 다룬다. VM이 꺼지면 persistent인 것만 남는다
    /// (qcow2 이미지에 저장된 것처럼).
    bitmaps: HashMap<Uuid, Vec<Vec<BitmapInfo>>>,
    /// 다음 `incremental_backup` 한 번을 실패시킬 오류. 실제 드라이버처럼 비트맵은 그대로다.
    fail_next_incremental: Option<DriverError>,
    /// `incremental_backup` 호출(실패 포함)
    incrementals: Vec<IncrementalCall>,
    /// `fleece_begin`이 내보낼 VM별 디스크 이미지(없으면 디스크마다 1 MiB의 0)
    fleece_images: HashMap<Uuid, Vec<Vec<u8>>>,
    /// `fleece_begin`이 부모 비트맵 문맥으로 알릴 VM별 디스크마다의 바뀐 (시작, 길이) 범위
    fleece_dirty: HashMap<Uuid, Vec<Vec<(u64, u64)>>>,
    /// 열린 가짜 fleecing 내보내기(VM별 소켓과 NBD 서버)
    fleece_servers: HashMap<Uuid, (PathBuf, tokio::task::JoinHandle<()>)>,
    /// `fleece_begin`(`None`)·`fleece_end`(`Some(success)`) 호출(실패 포함)
    fleece_calls: Vec<(Uuid, FleeceRequest, Option<bool>)>,
    /// 파일 복원 도우미 띄우기(계획 69, 실패 포함)
    restore_launches: Vec<crate::file_restore::HelperLaunch>,
    /// 다음 `start_restore_helper` 한 번을 실패시킬 오류
    fail_next_restore_helper: Option<DriverError>,
    /// 가짜 도우미가 보일 볼륨(없으면 [`mock_restore_volumes`])
    restore_volumes: Option<crate::file_restore::FakeVolumes>,
    /// 쓰기 도우미(계획 96-8)가 게스트 루트로 볼 디렉터리
    restore_root: Option<PathBuf>,
    /// `sweep_restore_helpers` 호출 수
    restore_sweeps: usize,
    /// 라이브 복원 배선(계획 68, `set_live_restore`)
    live_restore: HashMap<Uuid, Vec<LiveRestoreDisk>>,
    /// 배선으로 켠 VM(켤 때마다)
    live_launches: Vec<Uuid>,
    /// mirror가 `ready`인(다 옮긴) VM — 시험이 [`MockHypervisor::finish_live_restore_copy`]로 정한다
    live_ready: HashSet<Uuid>,
    /// `start_live_restore` 호출 수(VM별)
    live_polls: HashMap<Uuid, usize>,
    /// 갈아탄 VM(`pivot_live_restore` 성공)
    pivots: Vec<Uuid>,
    /// 다음 `pivot_live_restore` 한 번을 실패시킬 오류
    fail_next_pivot: Option<DriverError>,
    /// 갈아타기가 실패해 mirror 작업이 없어진 VM(실제 QEMU처럼 다음 `start_live_restore`가 다시 걸 때까지 갈아타지 못한다)
    live_unmirrored: HashSet<Uuid>,
    /// 다음 `fleece_begin` 한 번을 실패시킬 오류(비트맵은 그대로)
    fail_next_fleece: Option<DriverError>,
    /// `clear_backup_leftovers`를 부른 VM(실패 포함)
    leftover_clears: Vec<Uuid>,
    /// 받는 QEMU가 NBD로 내보내는 디스크(`start_incoming`의 `exports`, `finish_incoming`까지)
    exports: HashMap<Uuid, Vec<usize>>,
    /// `mirror_disks` 호출 (VM, 대상). 실패한 호출 포함
    mirror_calls: Vec<(Uuid, Vec<MirrorTarget>)>,
    /// 디스크 옮기기 호출(VM, 디스크 순번, 새 사본) — 계획 121
    disk_moves: Vec<(Uuid, usize, RuntimeDisk)>,
    /// ready인 미러가 남은 VM과 그 디스크 순서 번호
    mirroring: HashMap<Uuid, Vec<usize>>,
    /// 스위치오버에서 미러를 끝내고 보낸 마이그레이션의 VM
    switchovers: Vec<Uuid>,
    /// 다음 `mirror_disks` 한 번을 실패시킬 오류
    fail_next_mirror: Option<DriverError>,
    /// 다음 `mirror_disks` 한 번이 복사하지 못하고 정체로 실패한다.
    stall_next_mirror: bool,
    /// 다음 스위치오버 한 번에 미러가 이 오류로 끝난다(마이그레이션은 취소된다).
    fail_next_switchover: Option<String>,
    /// 다음 `mirror_disks` 한 번을 미러를 시작한 채 `release_mirror`까지 멈춘다.
    hold_next_mirror: bool,
    /// 다음 `incoming_wait` 한 번을 받기를 마친 뒤 `release_incoming_wait`까지 멈춘다.
    hold_next_incoming_wait: bool,
    /// 다음 `cancel_migration`들을 차례로 실패시킬 오류
    fail_next_cancel: VecDeque<DriverError>,
    /// `set_disk_stats`로 정한 VM별 디스크 카운터. VM이 꺼지면 사라진다(다시 켜면 0).
    disk_stats: HashMap<Uuid, DiskCounters>,
    /// `disk_stats`가 시간 초과로 실패하는 VM. VM이 꺼지면 사라진다.
    failing_disk_stats: HashSet<Uuid>,
    /// 도는지 알 수 없는 VM(`set_unknown`)
    unknown: HashSet<Uuid>,
    /// `list`가 이만큼 기다린 뒤에 답한다.
    list_delay: Option<Duration>,
    /// `disk_stats`가 이만큼 기다린 뒤에 답한다.
    disk_stats_delay: Option<Duration>,
    /// 게스트 에이전트 채널(`guest_agent`)을 달고 띄운 VM. VM이 꺼지면 사라진다.
    guest_channels: HashSet<Uuid>,
    /// `set_guest_agent`로 정한 VM별 답. 다시 켜도 남는다.
    guest_answers: HashMap<Uuid, GuestAnswer>,
    /// `guest_ping` 호출(실패 포함)
    guest_pings: Vec<Uuid>,
    /// `guest_health`의 답과 걸리는 시간([`MockHypervisor::set_guest_health`])
    guest_healths: HashMap<Uuid, (Option<Vec<String>>, Duration)>,
    /// 새로 띄우려 한 VM의 런타임 스펙(`launches`와 같은 순서, 실패한 시도 포함)
    launch_specs: Vec<VmRuntimeSpec>,
    /// `start_incoming`으로 받으려 한 VM의 런타임 스펙(실패한 시도 포함)
    incoming_specs: Vec<VmRuntimeSpec>,
    /// `start_incoming`의 듣는 곳(VM별 마지막 — 통로 받기는 소켓 디렉터리, 계획 90-7)
    incoming_listens: HashMap<Uuid, String>,
    /// 실행 중인 VM의 핫플러그 상태. VM이 꺼지면 사라진다.
    hot: HashMap<Uuid, HotState>,
    /// `set_hotplug_caps`로 정한 능력(없으면 vCPU·메모리 모두)
    hotplug_caps: Option<NodeHotplug>,
    /// 떼기·줄이기를 게스트가 내려 주지 않는 VM(시간 제한 길)
    hold_unplug: HashSet<Uuid>,
    /// QEMU가 vCPU 떼기를 거절하는 VM(게스트가 vCPU 떼기를 켜지 않은 q35)
    refuse_vcpu_unplug: HashSet<Uuid>,
    /// 다음 핫플러그 호출 한 번을 이 문구의 QMP 오류로 실패시킨다(아무것도 바꾸지 않는다).
    fail_next_hotplug: Option<String>,
    /// 다음 `set_vcpus` 한 번이 `release_hotplug`까지 멈춘다.
    hold_next_hotplug: bool,
    /// 핫플러그 호출(실패 포함)
    hotplug_calls: Vec<HotplugCall>,
    /// `save_hardware`로 남긴 하드웨어 기록. VM이 꺼지면 사라진다.
    saved_hardware: HashMap<Uuid, RunningHardware>,
    /// 켤 때(`VmRuntimeSpec.pinning`)나 `repin`으로 건 스레드 고정(계획 64). VM이 꺼지면 사라진다.
    pinned: HashMap<Uuid, RuntimePinning>,
    /// `repin` 호출
    repins: Vec<(Uuid, RuntimePinning)>,
    /// `replicate_disks` 호출(실패 포함)
    replications: Vec<ReplicationCall>,
    /// 다음 `replicate_disks` 한 번을 실패시킬 오류. 새 비트맵은 만들지 않는다.
    fail_next_replicate: Option<DriverError>,
    /// 다음 `replicate_disks` 한 번을 `release_replicate`까지 멈춘다.
    hold_next_replicate: bool,
    /// 살아 있는 받는 QEMU(회차별 내보내기)
    receivers: BTreeMap<Uuid, Vec<ReceiverExport>>,
    /// 다음 `start_replica_receiver` 한 번을 실패시킬 오류(받는 QEMU는 남지 않는다)
    fail_next_receiver_start: Option<DriverError>,
    /// 다음 `finish_replica_receiver` 한 번을 실패시킬 오류(받는 QEMU는 남는다)
    fail_next_receiver_finish: Option<DriverError>,
    /// `catch_up_disks` 호출(실패 포함)
    catch_ups: Vec<CatchUpCall>,
    /// 다음 `catch_up_disks` 한 번을 실패시킬 오류(임시 비트맵은 남지 않는다)
    fail_next_catch_up: Option<DriverError>,
    /// `catch_up_disks`가 할 패스 수(요청의 최댓값까지, 정하지 않으면 1)
    catch_up_passes: Option<u8>,
    /// 따라잡기를 마치고 스위치오버를 기다리는 VM
    catching_up: HashMap<Uuid, CatchUpState>,
    /// 벌룬이 가져온 메모리(바이트)
    balloons: HashMap<Uuid, u64>,
    /// `set_guest_info`로 정한 VM별 게스트 정보. 다시 켜도 남는다.
    guest_infos: HashMap<Uuid, GuestInfo>,
    /// `set_log`로 정한 VM 로그(계획 138-2)
    logs: HashMap<(Uuid, orbivisor_types::vm_log::VmLogKind), String>,
    /// `guest_info` 호출(실패 포함)
    guest_info_calls: Vec<Uuid>,
    /// `set_user_password` 호출의 (VM, 사용자). 비밀번호는 남기지 않는다.
    password_sets: Vec<(Uuid, String)>,
    /// `set_guest_fs`로 정한 VM별 가짜 게스트 파일시스템(되돌려 쓰기). 다시 켜도 남는다.
    guest_fs: HashMap<Uuid, MockGuestFs>,
    /// `set_guest_exec`로 정한 VM·프로그램별 표준 출력(계획 94-6). 없으면 에이전트가 거절한다.
    guest_exec: HashMap<(Uuid, String), String>,
    /// `guest_exec` 호출의 (VM, "프로그램 인자…")
    guest_exec_calls: Vec<(Uuid, String)>,
    /// `stop(Acpi|Agent)`가 실제로 보낸 종료 요청(에이전트가 답하지 않으면 `Acpi`)
    stop_requests: Vec<(Uuid, StopMode)>,
    /// 얼리기가 이 이유로 실패하는 VM(`fail_freeze`)
    freeze_failures: HashMap<Uuid, String>,
    /// 시점을 찍는 호출의 (VM, `quiesce`)(실패 포함)
    quiesce_calls: Vec<(Uuid, bool)>,
    /// `convert_tpm_state` 호출의 (VM, 옛 키 있음, 새 키 있음)
    tpm_conversions: Vec<(Uuid, bool, bool)>,
    /// 있으면 `convert_tpm_state`가 이 상태 디렉터리의 TPM 상태 파일을 바꿔 쓴다
    tpm_state_dir: Option<PathBuf>,
    /// `set_firmware_caps`로 정한 능력(없으면 TPM·Secure Boot 모두)
    firmware_caps: Option<FirmwareCaps>,
    /// `set_confidential_caps`로 정한 기밀 컴퓨팅 능력(없으면 None — 계획 106)
    confidential_caps: Option<orbivisor_types::cvm::NodeConfidential>,
    /// 켠 기밀 VM의 증명 재료(계획 106 — [`MockHypervisor::mock_cvm_launch`])
    cvm_launches: HashMap<Uuid, orbivisor_types::cvm::VmConfidentialStatus>,
    /// `uefi_vars_template_bytes`가 알릴 크기(없으면 모름)
    vars_template_bytes: Option<u64>,
    /// `set_cpu_catalog`로 정한 탐침 결과(없으면 [`mock_cpu_probe`]), 문자열은 실패
    cpu_catalog: Option<Result<CpuProbe, String>>,
    /// `cpu_catalog` 호출 수
    cpu_probes: usize,
    /// 호출 기록(`launches`·`stop_requests` 따위 — 시험이 단언에 쓰는 목록)을 VM을 켤 때마다 비운다(오래 도는 시험
    /// 빌드 데몬이 쓴다 — [`MockHypervisor::without_call_records`])
    forget_calls: bool,
}

impl MockState {
    /// 늘기만 하는 호출 기록을 비운다. VM마다의 상태(스냅샷·디스크 형식·비트맵 등)는 그대로다. 빈 스냅샷 목록은 지운다.
    fn clear_calls(&mut self) {
        self.launches.clear();
        self.launch_specs.clear();
        self.live_launches.clear();
        self.incoming_specs.clear();
        self.pauses.clear();
        self.migrations.clear();
        self.incrementals.clear();
        self.fleece_calls.clear();
        self.restore_launches.clear();
        self.pivots.clear();
        self.leftover_clears.clear();
        self.mirror_calls.clear();
        self.disk_moves.clear();
        self.switchovers.clear();
        self.guest_pings.clear();
        self.guest_info_calls.clear();
        self.password_sets.clear();
        self.hotplug_calls.clear();
        self.repins.clear();
        self.replications.clear();
        self.catch_ups.clear();
        self.stop_requests.clear();
        self.quiesce_calls.clear();
        self.snapshots.retain(|_, tags| !tags.is_empty());
    }
}

impl Default for MockHypervisor {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(MockState {
                next_pid: 1000,
                ..Default::default()
            })),
            events: broadcast::channel(64).0,
            save_reached: Notify::new(),
            start_reached: Notify::new(),
            start_released: Notify::new(),
            on_snapshot: Mutex::new(None),
            mirror_reached: Notify::new(),
            mirror_released: Notify::new(),
            incoming_wait_reached: Notify::new(),
            incoming_wait_released: Notify::new(),
            hotplug_reached: Notify::new(),
            hotplug_released: Notify::new(),
            replicate_reached: Notify::new(),
            replicate_released: Notify::new(),
        }
    }
}

impl MockHypervisor {
    /// QEMU가 쥔 USB 자리 `slot`의 연결(시험이 게스트처럼 읽고 쓴다)
    pub fn usb_stream(&self, id: Uuid, slot: u8) -> Option<std::os::unix::net::UnixStream> {
        let st = self.state.lock().unwrap();
        st.usb.get(&(id, slot)).and_then(|s| s.try_clone().ok())
    }

    /// 호출 기록이 끝없이 자라지 않는 가짜 하이퍼바이저(VM을 켤 때마다 기록을 비운다). 시험 빌드 orbivisord(`[test]
    /// fake_hypervisor`)가 장시간 측정에서 쓴다 — 기록은 단언에 쓰이지 않고 RSS 기울기에 잡음만 더한다.
    pub fn without_call_records() -> Self {
        let hv = Self::default();
        hv.state.lock().unwrap().forget_calls = true;
        hv
    }

    /// 다음 `start` 한 번을 이 오류로 실패시킨다. 이미 실행 중인 VM에 대한 `start`에는 쓰이지 않는다.
    pub fn fail_next_start(&self, err: DriverError) {
        self.state.lock().unwrap().fail_next_start = Some(err);
    }

    /// 이후의 `start`를 차례로 이 오류들로 실패시킨다(한 번에 하나씩). `fail_next_start`처럼 이미
    /// 실행 중인 VM에 대한 `start`에는 쓰이지 않는다.
    pub fn fail_next_starts(&self, errs: impl IntoIterator<Item = DriverError>) {
        self.state.lock().unwrap().fail_starts.extend(errs);
    }

    /// 이후의 `start`가 `delay`만큼 기다린 뒤에 동작하게 한다. 시작 도중에 일어나는 일을 흉내 낸다.
    pub fn delay_starts(&self, delay: Duration) {
        self.state.lock().unwrap().start_delay = Some(delay);
    }

    /// 다음 `start`(또는 `start_incoming`) 한 번을 `release_start`까지 멈춘다. 시작 도중에 일어나는
    /// 일을 시간에 기대지 않고 흉내 낸다.
    pub fn hold_next_start(&self) {
        self.state.lock().unwrap().hold_next_start = true;
    }

    /// 멈춘 `start`가 들어올 때까지 기다린다.
    pub async fn start_held(&self) {
        self.start_reached.notified().await;
    }

    /// 멈춘 `start`를 놓아준다.
    pub fn release_start(&self) {
        self.start_released.notify_one();
    }

    /// `build_rootfs`로 만든 것(실패한 것 포함)
    pub fn rootfs_builds(&self) -> Vec<(Uuid, RootfsRequest)> {
        self.state.lock().unwrap().rootfs_builds.clone()
    }

    pub fn fail_next_rootfs(&self, err: DriverError) {
        self.state.lock().unwrap().fail_next_rootfs = Some(err);
    }

    /// 다음 `snapshot_save`나 `snapshot_delete` 한 번을 이 오류로 실패시킨다. `snapshot_save`는
    /// 태그를 남긴 채 실패한다(일부 디스크에 만들었거나, 시간 초과로 작업이 아직 돌고 있는 것처럼).
    pub fn fail_next_snapshot(&self, err: DriverError) {
        self.state.lock().unwrap().fail_next_snapshot = Some(err);
    }

    /// 다음 `snapshot_save` 한 번이 VM이 꺼지거나 [`Self::release_snapshot_save`]까지 끝나지 않게 한다.
    /// 실제 QEMU의 메모리 저장처럼 그동안 조회는 `Busy("snapshot-save")`이고 ACPI 요청은 시간 초과다.
    /// 그동안 VM을 강제로 끄면 QMP가 끊긴 오류로 실패하고 태그를 남기지 않는다.
    pub fn hang_next_snapshot_save(&self) {
        self.state.lock().unwrap().hang_next_save = true;
    }

    /// 멈춘 `snapshot_save`를 끝낸다(스냅샷을 만든다).
    pub fn release_snapshot_save(&self) {
        self.state.lock().unwrap().release_save = true;
    }

    /// 멈춘 `snapshot_save`가 들어올 때까지 기다린다.
    pub async fn snapshot_save_reached(&self) {
        self.save_reached.notified().await;
    }

    /// 게스트 OS 안에서 전원을 끈 것처럼 만든다. `stop(Acpi)` 요청에 게스트가 응한 경우도 이것으로 흉내 낸다.
    pub fn guest_shutdown(&self, id: Uuid) {
        self.remove(
            id,
            EventKind::Stopped {
                guest_initiated: true,
            },
        );
    }

    /// 도는 VM의 게스트가 다시 부팅하거나(`Reset`) 멈췄다 다시 돈 것(`PauseChanged`)처럼 이벤트만 보낸다(VM은
    /// 그대로 돈다).
    pub fn guest_event(&self, id: Uuid, kind: EventKind) {
        assert!(kind.is_guest(), "{kind:?} is not a guest event");
        let _ = self.events.send(HypervisorEvent { id, kind });
    }

    /// 프로세스가 비정상 종료한 것처럼 만든다.
    pub fn crash(&self, id: Uuid) {
        self.remove(id, EventKind::Crashed);
    }

    /// 실행 중인 VM을 살아 있지만 QMP로 다룰 수 없는 VM으로 만들거나(true) 되돌린다(false).
    /// 실제 드라이버처럼 조회에는 `unresponsive`로 드러나고, `start`와 `stop(Acpi)`는 다시 붙지
    /// 못해 실패하며, `stop(Force)`는 프로세스를 죽이므로 종료 이벤트 없이 사라진다.
    pub fn set_unresponsive(&self, id: Uuid, unresponsive: bool) {
        let mut st = self.state.lock().unwrap();
        if unresponsive {
            st.unresponsive.insert(id);
        } else {
            st.unresponsive.remove(&id);
        }
    }

    /// VM을 SIGKILL에도 끝나지 않는(I/O에 묶인 D 상태) VM으로 만들거나(true) 되돌린다(false).
    /// `stop(Force)`와 `stop(Kill)`이 실제 드라이버처럼 `Timeout`으로 실패하고 VM은 그대로 돈다.
    pub fn set_unkillable(&self, id: Uuid, unkillable: bool) {
        let mut st = self.state.lock().unwrap();
        if unkillable {
            st.unkillable.insert(id);
        } else {
            st.unkillable.remove(&id);
        }
    }

    /// `console_endpoint`가 `{dir}/{id}.vnc`를 돌려주게 한다. 테스트가 그 경로에 가짜 VNC 서버를 띄운다.
    pub fn set_console_dir(&self, dir: impl Into<PathBuf>) {
        self.state.lock().unwrap().console_dir = Some(dir.into());
    }

    /// 새로 띄우려 한 VM과 `start`에 준 `restore` 태그를 순서대로 돌려준다. 이미 실행 중이어서
    /// 띄우지 않은 `start`는 빠지고, 주입한 오류로 실패한 시도는 들어간다.
    pub fn launches(&self) -> Vec<(Uuid, Option<String>)> {
        self.state.lock().unwrap().launches.clone()
    }

    /// 실행 중에 `snapshot_save`로 만들고 지우지 않은 스냅샷 (태그, 메모리 포함). VM이 꺼져도 남는다.
    pub fn snapshots(&self, id: Uuid) -> Vec<(String, bool)> {
        let st = self.state.lock().unwrap();
        st.snapshots.get(&id).cloned().unwrap_or_default()
    }

    /// 실행 중인 VM의 `disk_stats`가 돌려줄 카운터를 정한다(정하지 않으면 0).
    pub fn set_disk_stats(&self, id: Uuid, counters: DiskCounters) {
        self.state.lock().unwrap().disk_stats.insert(id, counters);
    }

    /// 실행 중인 VM의 `disk_stats`만 시간 초과로 실패하게 하거나(true) 되돌린다(false). 다른 메서드와
    /// `list()`의 상태는 그대로다(QMP가 `query-blockstats`에만 늦게 답한 것처럼).
    pub fn fail_disk_stats(&self, id: Uuid, fail: bool) {
        let mut st = self.state.lock().unwrap();
        if fail {
            st.failing_disk_stats.insert(id);
        } else {
            st.failing_disk_stats.remove(&id);
        }
    }

    /// `id`가 도는지 알 수 없게 하거나(true) 되돌린다(false): 실제 드라이버처럼 `inspect`는 실패하고 `list`는 그 VM을 뺀다.
    pub fn set_unknown(&self, id: Uuid, unknown: bool) {
        let mut st = self.state.lock().unwrap();
        if unknown {
            st.unknown.insert(id);
        } else {
            st.unknown.remove(&id);
        }
    }

    /// 이후 `list`가 이만큼 기다린 뒤에 답한다(응답 없는 VM 때문에 조회가 늦은 것처럼).
    pub fn delay_lists(&self, delay: Duration) {
        self.state.lock().unwrap().list_delay = Some(delay);
    }

    /// 이후 `disk_stats`가 이만큼 기다린 뒤에 답한다(QMP가 늦게 답한 것처럼).
    pub fn delay_disk_stats(&self, delay: Duration) {
        self.state.lock().unwrap().disk_stats_delay = Some(delay);
    }

    /// 이후 이 VM의 `guest_ping`이 `answer`대로 답한다(다시 켜도 그대로). 정하지 않으면 채널을 달고 띄운
    /// VM은 `Hang`(게스트 OS 없음), 아니면 `None`이다.
    pub fn set_guest_agent(&self, id: Uuid, answer: GuestAnswer) {
        self.state.lock().unwrap().guest_answers.insert(id, answer);
    }

    /// 이후 이 VM의 `guest_health`가 `delay` 뒤 `failed`로 답한다. 정하지 않으면 오류(명령 없음)다.
    pub fn set_guest_health(&self, id: Uuid, failed: Option<Vec<String>>, delay: Duration) {
        let mut st = self.state.lock().unwrap();
        st.guest_healths.insert(id, (failed, delay));
    }

    /// 이 VM에 부른 `guest_ping` 수(실패 포함)
    pub fn guest_pings(&self, id: Uuid) -> usize {
        let st = self.state.lock().unwrap();
        st.guest_pings.iter().filter(|vm| **vm == id).count()
    }

    /// 이후 이 VM의 `read_log(kind)`가 이 글의 끝을 돌려준다(계획 138-2).
    pub fn set_log(&self, id: Uuid, kind: orbivisor_types::vm_log::VmLogKind, text: &str) {
        self.state
            .lock()
            .unwrap()
            .logs
            .insert((id, kind), text.to_string());
    }

    /// 이후 이 VM의 `guest_info`가 이 정보를 돌려준다(에이전트가 `Ok`로 답할 때, 다시 켜도 그대로).
    pub fn set_guest_info(&self, id: Uuid, info: GuestInfo) {
        self.state.lock().unwrap().guest_infos.insert(id, info);
    }

    /// 이 VM에 부른 `guest_info` 수(실패 포함)
    pub fn guest_info_calls(&self, id: Uuid) -> usize {
        let st = self.state.lock().unwrap();
        st.guest_info_calls.iter().filter(|vm| **vm == id).count()
    }

    /// 이후 이 VM의 `guest_file`이 이 가짜 게스트 파일시스템을 쓴다(에이전트가 `Ok`로 답할 때, 다시 켜도 그대로).
    pub fn set_guest_fs(&self, id: Uuid, fs: MockGuestFs) {
        self.state.lock().unwrap().guest_fs.insert(id, fs);
    }

    /// 이후 이 VM의 `guest_exec`가 프로그램 `path`에 종료 코드 0과 이 표준 출력으로 답한다(계획 94-6).
    pub fn set_guest_exec(&self, id: Uuid, path: &str, stdout: &str) {
        let mut st = self.state.lock().unwrap();
        st.guest_exec
            .insert((id, path.to_string()), stdout.to_string());
    }

    /// 이 VM에 부른 `guest_exec`(프로그램과 인자를 띄어 쓴 줄)
    pub fn guest_exec_calls(&self, id: Uuid) -> Vec<String> {
        let st = self.state.lock().unwrap();
        (st.guest_exec_calls.iter())
            .filter(|(vm, _)| *vm == id)
            .map(|(_, line)| line.clone())
            .collect()
    }

    /// 이 VM의 가짜 게스트 파일시스템(지금 내용)
    pub fn guest_fs(&self, id: Uuid) -> Option<MockGuestFs> {
        self.state.lock().unwrap().guest_fs.get(&id).cloned()
    }

    /// 이 VM에 성공한 `set_user_password`의 사용자들(비밀번호는 남기지 않는다)
    pub fn password_sets(&self, id: Uuid) -> Vec<String> {
        let st = self.state.lock().unwrap();
        st.password_sets
            .iter()
            .filter(|(vm, _)| *vm == id)
            .map(|(_, user)| user.clone())
            .collect()
    }

    /// 이 VM에 실제로 보낸 종료 요청(`Acpi`·`Agent`, 에이전트가 답하지 않아 ACPI로 넘어간 것은 `Acpi`)
    pub fn stop_requests(&self, id: Uuid) -> Vec<StopMode> {
        let st = self.state.lock().unwrap();
        st.stop_requests
            .iter()
            .filter(|(vm, _)| *vm == id)
            .map(|(_, mode)| *mode)
            .collect()
    }

    /// 이후 이 VM의 파일 시스템 얼리기가 이 이유로 실패한다(None이면 되돌린다).
    pub fn fail_freeze(&self, id: Uuid, reason: Option<&str>) {
        let mut st = self.state.lock().unwrap();
        match reason {
            Some(r) => st.freeze_failures.insert(id, r.to_string()),
            None => st.freeze_failures.remove(&id),
        };
    }

    /// 이 VM에 시점을 찍는 호출(스냅샷·증분 백업·복제 회차)이 넘긴 `quiesce`들(실패 포함)
    pub fn quiesce_calls(&self, id: Uuid) -> Vec<bool> {
        let st = self.state.lock().unwrap();
        st.quiesce_calls
            .iter()
            .filter(|(vm, _)| *vm == id)
            .map(|(_, q)| *q)
            .collect()
    }

    /// `convert_tpm_state` 호출의 (VM, 옛 키 있음, 새 키 있음)
    pub fn tpm_conversions(&self) -> Vec<(Uuid, bool, bool)> {
        self.state.lock().unwrap().tpm_conversions.clone()
    }

    /// 이후 `convert_tpm_state`가 상태 디렉터리 `dir`의 TPM 상태 파일을 [`Self::converted_tpm`]으로 바꿔 쓴다.
    pub fn set_tpm_state_dir(&self, dir: PathBuf) {
        self.state.lock().unwrap().tpm_state_dir = Some(dir);
    }

    /// Mock `convert_tpm_state`가 쓰는 TPM 상태(VM과 새 키 유무로 정해진다)
    pub fn converted_tpm(id: Uuid, encrypted: bool) -> Vec<u8> {
        format!("tpm:{id}:{encrypted}").into_bytes()
    }

    /// 이후 `firmware_caps`가 이 능력을 돌려준다.
    pub fn set_firmware_caps(&self, caps: FirmwareCaps) {
        self.state.lock().unwrap().firmware_caps = Some(caps);
    }

    /// 이후 `confidential_caps`가 이 능력을 돌려준다(계획 106).
    pub fn set_confidential_caps(&self, caps: Option<orbivisor_types::cvm::NodeConfidential>) {
        self.state.lock().unwrap().confidential_caps = caps;
    }

    /// 가짜 하이퍼바이저가 켠 기밀 VM에 남기는 증명 재료: measurement는 `"mock"`의 hex를 48바이트로 늘린 값, SNP는 확인됨,
    /// 켠 시각은 1.
    pub fn mock_cvm_launch(
        vm: &VmRuntimeSpec,
    ) -> Option<orbivisor_types::cvm::VmConfidentialStatus> {
        use orbivisor_types::cvm::{CvmTech, VmConfidentialStatus, binding_hex};
        let tech = vm.confidential.as_ref()?.tech;
        let snp = tech == CvmTech::SevSnp;
        Some(VmConfidentialStatus {
            tech,
            node: Uuid::nil(),
            started_at: 1,
            measurement: "6d6f636b".repeat(12),
            host_data: binding_hex(tech, vm.id),
            firmware_sha256: "00".repeat(32),
            vcpus: vm.cpu.vcpus(),
            cpu_sig: snp.then(|| "0xa10f11".to_string()),
            policy: snp.then(|| "0x30000".to_string()),
            verified: snp.then_some(true),
        })
    }

    /// 이후 `uefi_vars_template_bytes`가 이 크기를 알린다(계획 90-8 — 받은 변수 파일 크기 견주기).
    pub fn set_vars_template_bytes(&self, bytes: Option<u64>) {
        self.state.lock().unwrap().vars_template_bytes = bytes;
    }

    /// 이후 `cpu_catalog`가 이 결과를 돌려준다(`Err`는 [`DriverError::CpuProbe`]).
    pub fn set_cpu_catalog(&self, probe: Result<CpuProbe, String>) {
        self.state.lock().unwrap().cpu_catalog = Some(probe);
    }

    /// `cpu_catalog` 호출 수(실패 포함)
    pub fn cpu_probes(&self) -> usize {
        self.state.lock().unwrap().cpu_probes
    }

    /// 에이전트가 답하는지: 정한 답, 없으면 채널을 달고 띄운 VM은 `Hang`, 아니면 `None`
    fn agent_answer(st: &MockState, id: Uuid) -> GuestAnswer {
        let channel = st.guest_channels.contains(&id);
        st.guest_answers.get(&id).copied().unwrap_or(if channel {
            GuestAnswer::Hang
        } else {
            GuestAnswer::None
        })
    }

    /// 에이전트 세션을 열 수 있는지(실제 드라이버의 채널 확인과 동기화)
    fn agent_session(st: &MockState, id: Uuid) -> Result<(), DriverError> {
        match Self::agent_answer(st, id) {
            GuestAnswer::None => Err(DriverError::InvalidSpec(format!(
                "VM {id} has no guest agent channel"
            ))),
            GuestAnswer::Hang => Err(DriverError::GuestAgent(
                "the guest agent did not answer guest-sync-delimited in time".into(),
            )),
            GuestAnswer::Busy => Err(DriverError::GuestAgentBusy),
            GuestAnswer::Ok => Ok(()),
        }
    }

    /// 시점을 찍는 호출의 얼림 결과: 에이전트가 답하고 주입한 실패가 없으면 `Yes`다.
    fn quiesce(st: &mut MockState, id: Uuid, quiesce: bool) -> Quiesced {
        st.quiesce_calls.push((id, quiesce));
        if !quiesce {
            return Quiesced::No;
        }
        if let Some(why) = st.freeze_failures.get(&id) {
            return Quiesced::Skipped(why.clone());
        }
        if st.containers.contains(&id) {
            return Quiesced::Yes;
        }
        match Self::agent_session(st, id) {
            Ok(()) => Quiesced::Yes,
            Err(DriverError::InvalidSpec(_)) => {
                Quiesced::Skipped("the VM has no guest agent channel".into())
            }
            Err(e) => Quiesced::Skipped(e.to_string()),
        }
    }

    /// `block_resize`로 마지막에 바꾼 크기
    /// VM `id`의 디스크 `disks`(순번)가 쓸 자리가 없어 멈춘 것으로 알린다(`nospace_disks`).
    pub fn set_nospace(&self, id: Uuid, disks: Vec<usize>) {
        self.state.lock().unwrap().nospace.insert(id, disks);
    }

    /// VM `id`의 디스크 I/O 오류를 알린다(`io_errors`, 계획 109). 빈 목록이면 지운다.
    pub fn set_io_errors(&self, id: Uuid, errors: Vec<DiskIoError>) {
        self.state.lock().unwrap().io_errors.insert(id, errors);
    }

    /// VM `id`의 표본에서 눌리지 않는 몫(%)을 정한다(`sample_writes`, 계획 203).
    pub fn set_write_sample(&self, id: Uuid, share: u8) {
        self.state.lock().unwrap().write_samples.insert(id, share);
    }

    /// VM `id`의 미끼 파일 상태를 정한다(`guest_decoys`). 정하지 않으면 이 명령을 모르는 에이전트다.
    pub fn set_decoys(&self, id: Uuid, decoys: Decoys) {
        self.state.lock().unwrap().decoys.insert(id, decoys);
    }

    /// VM `id`의 미끼 파일 상태를 지운다(답하지 않는 에이전트).
    pub fn clear_decoys(&self, id: Uuid) {
        self.state.lock().unwrap().decoys.remove(&id);
    }

    /// VM `id`에 부른 `guest_decoys`의 (둘지, 번호)(차례대로)
    pub fn decoy_calls(&self, id: Uuid) -> Vec<(bool, u64)> {
        let st = self.state.lock().unwrap();
        (st.decoy_calls.iter())
            .filter(|(vm, _, _)| *vm == id)
            .map(|(_, enabled, epoch)| (*enabled, *epoch))
            .collect()
    }

    /// VM `id`의 에이전트가 포트를 닫거나 연다(`guest_agent_open`).
    pub fn close_guest_agent(&self, id: Uuid, closed: bool) {
        let mut st = self.state.lock().unwrap();
        match closed {
            true => st.agents_closed.insert(id),
            false => st.agents_closed.remove(&id),
        };
    }

    /// VM `id`에 걸린 제한(`restrain`, 계획 203)
    pub fn restraint(&self, id: Uuid) -> Restraint {
        let st = self.state.lock().unwrap();
        st.restraints.get(&id).copied().unwrap_or_default()
    }

    /// `refresh_disk`로 다시 연 (VM, 디스크 순번)(차례대로)
    pub fn refreshed_disks(&self) -> Vec<(Uuid, usize)> {
        self.state.lock().unwrap().refreshed_disks.clone()
    }

    pub fn disk_size(&self, id: Uuid, disk: usize) -> Option<u64> {
        self.state
            .lock()
            .unwrap()
            .disk_sizes
            .get(&(id, disk))
            .copied()
    }

    /// `snapshot_disk`로 디스크 하나에 만들고 지우지 않은 태그(만든 순서)
    pub fn disk_snapshots(&self, id: Uuid, disk: usize) -> Vec<String> {
        self.state
            .lock()
            .unwrap()
            .disk_snapshots
            .get(&(id, disk))
            .cloned()
            .unwrap_or_default()
    }

    /// `pause`로 멈추고 아직 `resume`하지 않았는지
    pub fn is_paused(&self, id: Uuid) -> bool {
        self.state.lock().unwrap().paused.contains(&id)
    }

    /// 이전 opld가 `pause`한 채 죽은 것처럼 VM을 표시와 함께 멈춘다. `resume_left_stopped`가
    /// 이어서 실행한다(지금 `pause`해 둔 VM은 표시가 없는 것으로 본다).
    pub fn leave_paused(&self, id: Uuid) {
        let mut st = self.state.lock().unwrap();
        st.paused.insert(id);
        st.marked.insert(id);
    }

    /// VM에 부른 `pause`·`resume`(실패한 호출 포함)을 순서대로 돌려준다.
    pub fn pause_calls(&self, id: Uuid) -> Vec<&'static str> {
        let st = self.state.lock().unwrap();
        st.pauses
            .iter()
            .filter(|(vm, _)| *vm == id)
            .map(|(_, call)| *call)
            .collect()
    }

    /// 조회(`inspect`·`list`)가 VM의 상태를 `status`로 알리게 한다(`None`이면 되돌린다). QEMU가 스스로
    /// 멈춘 상태(`io-error` 등)를 흉내 낸다. QMP로 다룰 수 없는 VM은 그대로 `unresponsive`다.
    pub fn set_status(&self, id: Uuid, status: Option<RuntimeStatus>) {
        let mut st = self.state.lock().unwrap();
        match status {
            Some(status) => st.statuses.insert(id, status),
            None => st.statuses.remove(&id),
        };
    }

    /// `qemu_version`·`running_qemu_version`이 돌려줄 버전(기본 [`MOCK_QEMU_VERSION`])
    pub fn set_qemu_version(&self, version: &str) {
        self.state.lock().unwrap().qemu_version = Some(version.to_string());
    }

    /// `running_machine`이 돌려줄 판 있는 머신 꼴 이름(계획 143-4, 기본 None)
    pub fn set_running_machine(&self, machine: Option<&str>) {
        self.state.lock().unwrap().running_machine = machine.map(str::to_string);
    }

    /// VM `id`를 받으려 한 마지막 `start_incoming`의 머신 꼴 이름(계획 143-4). 부른 적이 없으면 None.
    pub fn incoming_machine(&self, id: Uuid) -> Option<Option<String>> {
        self.state
            .lock()
            .unwrap()
            .incoming_machines
            .get(&id)
            .cloned()
    }

    /// 다음 `migrate` 한 번을 이 오류로 실패시킨다. 원본은 그대로 돈다.
    pub fn fail_next_migrate(&self, err: DriverError) {
        self.state.lock().unwrap().fail_next_migrate = Some(err);
    }

    /// 다음 `migrate` 한 번을 이 오류로 실패시킨다. QMP 연결이 끊긴 것처럼 마이그레이션은 보내는
    /// 중으로 남는다([`complete_outgoing`](Self::complete_outgoing)이 끝낸다).
    pub fn fail_next_migrate_unfinished(&self, err: DriverError) {
        self.state.lock().unwrap().fail_next_migrate_unfinished = Some(err);
    }

    /// 이후 `migrate`가 이만큼 기다린 뒤에 동작한다(보내는 동안 다른 일이 끼어드는 시험).
    pub fn delay_migrations(&self, delay: Duration) {
        self.state.lock().unwrap().migrate_delay = Some(delay);
    }

    /// 도는 VM이 보내는 중인 마이그레이션을 남긴다(opld가 보내다 죽었다).
    pub fn start_outgoing(&self, id: Uuid) {
        self.state.lock().unwrap().outgoing.insert(id);
    }

    /// 보내는 중인 마이그레이션이 있는지
    pub fn is_outgoing(&self, id: Uuid) -> bool {
        self.state.lock().unwrap().outgoing.contains(&id)
    }

    /// 보내는 중인 마이그레이션이 있으면 끝낸다(원본은 `postmigrate`로 멈춘다).
    pub fn complete_outgoing(&self, id: Uuid) {
        let mut st = self.state.lock().unwrap();
        if st.outgoing.remove(&id) {
            st.migration_status.insert(id, postmigrate());
        }
    }

    /// 이후 `cancel_migration`은 취소하는 사이에 마이그레이션이 끝난 것으로 한다.
    pub fn complete_on_cancel(&self) {
        self.state.lock().unwrap().complete_on_cancel = true;
    }

    /// 다음 `incoming_wait` 한 번을 이 오류로 실패시킨다. 받는 QEMU는 크래시로 끝난다.
    pub fn fail_next_incoming_wait(&self, err: DriverError) {
        self.state.lock().unwrap().fail_next_incoming = Some(err);
    }

    /// `migrate` 호출(실패 포함)을 순서대로 돌려준다.
    /// VM의 더러워지는 속도(바이트/초)를 정한다(계획 118 입장 제어 시험).
    pub fn set_dirty_rate(&self, id: Uuid, bytes_per_sec: u64) {
        self.state
            .lock()
            .unwrap()
            .dirty_rates
            .insert(id, bytes_per_sec);
    }

    /// `migrate` 호출마다의 대역폭 상한(VM, 바이트/초)
    pub fn migrate_bandwidths(&self) -> Vec<(Uuid, Option<u64>)> {
        self.state.lock().unwrap().migrate_bandwidths.clone()
    }

    /// 이 노드에서 함께 보낸 마이그레이션 수의 최댓값
    pub fn max_concurrent_migrations(&self) -> usize {
        self.state.lock().unwrap().max_sending
    }

    pub fn migrations(&self) -> Vec<(Uuid, MigrateTarget)> {
        self.state.lock().unwrap().migrations.clone()
    }

    /// 받는 중 표시가 있는지
    pub fn is_incoming(&self, id: Uuid) -> bool {
        self.state.lock().unwrap().incoming.contains_key(&id)
    }

    /// VM의 디스크마다의 dirty bitmap(꺼져 있어도 남은 것을 본다)
    pub fn bitmaps(&self, id: Uuid) -> Vec<Vec<BitmapInfo>> {
        let st = self.state.lock().unwrap();
        st.bitmaps.get(&id).cloned().unwrap_or_default()
    }

    /// VM의 디스크마다의 dirty bitmap을 바꾼다(없는 비트맵, 남은 비트맵 등).
    pub fn set_bitmaps(&self, id: Uuid, bitmaps: Vec<Vec<BitmapInfo>>) {
        self.state.lock().unwrap().bitmaps.insert(id, bitmaps);
    }

    /// `disk`번째 디스크의 비트맵 `name`을 QEMU가 비정상으로 끝난 뒤 연 것처럼 inconsistent로 만든다.
    pub fn set_bitmap_inconsistent(&self, id: Uuid, disk: usize, name: &str) {
        let mut st = self.state.lock().unwrap();
        let bitmaps = st.bitmaps.get_mut(&id).and_then(|d| d.get_mut(disk));
        for b in bitmaps.into_iter().flatten().filter(|b| b.name == name) {
            b.inconsistent = true;
        }
    }

    /// 다음 `incremental_backup` 한 번을 이 오류로 실패시킨다. 비트맵은 그대로 남는다.
    pub fn fail_next_incremental(&self, err: DriverError) {
        self.state.lock().unwrap().fail_next_incremental = Some(err);
    }

    /// VM `id`의 `fleece_begin`이 내보낼 디스크 이미지(디스크 차례)
    pub fn set_fleece_images(&self, id: Uuid, images: Vec<Vec<u8>>) {
        self.state.lock().unwrap().fleece_images.insert(id, images);
    }

    /// VM `id`의 `fleece_begin`이 부모 비트맵 문맥으로 알릴 디스크마다의 바뀐 (시작, 길이) 범위
    pub fn set_fleece_dirty(&self, id: Uuid, ranges: Vec<Vec<(u64, u64)>>) {
        self.state.lock().unwrap().fleece_dirty.insert(id, ranges);
    }

    /// 성공한 `snapshot_save`마다 `f`를 부른다(가짜 저장소가 같은 디스크에 태그를 남기게).
    pub fn on_snapshot(&self, f: impl Fn(Uuid, &str) + Send + Sync + 'static) {
        *self.on_snapshot.lock().unwrap() = Some(Box::new(f));
    }

    /// 다음 `fleece_begin` 한 번을 이 오류로 실패시킨다(비트맵은 그대로).
    pub fn fail_next_fleece(&self, err: DriverError) {
        self.state.lock().unwrap().fail_next_fleece = Some(err);
    }

    /// `fleece_begin`(`None`)·`fleece_end`(`Some(success)`) 호출(실패 포함)
    pub fn fleece_calls(&self) -> Vec<(Uuid, FleeceRequest, Option<bool>)> {
        self.state.lock().unwrap().fleece_calls.clone()
    }

    /// 파일 복원 도우미 띄우기 호출(실패 포함, 계획 69)
    pub fn restore_launches(&self) -> Vec<crate::file_restore::HelperLaunch> {
        self.state.lock().unwrap().restore_launches.clone()
    }

    /// 다음 `start_restore_helper` 한 번을 실패시킨다
    pub fn fail_next_restore_helper(&self, err: DriverError) {
        self.state.lock().unwrap().fail_next_restore_helper = Some(err);
    }

    /// `sweep_restore_helpers` 호출 수
    pub fn restore_sweeps(&self) -> usize {
        self.state.lock().unwrap().restore_sweeps
    }

    /// 가짜 도우미가 보일 볼륨(에이전트 몸통이 그대로 답한다)
    pub fn set_restore_volumes(&self, volumes: crate::file_restore::FakeVolumes) {
        self.state.lock().unwrap().restore_volumes = Some(volumes);
    }

    /// 쓰기 도우미가 게스트 루트로 볼 디렉터리(계획 96-8)
    pub fn set_restore_root(&self, dir: impl Into<PathBuf>) {
        self.state.lock().unwrap().restore_root = Some(dir.into());
    }

    /// VM의 라이브 복원 배선(없으면 `None`)
    pub fn live_restore_wiring(&self, id: Uuid) -> Option<Vec<LiveRestoreDisk>> {
        self.state.lock().unwrap().live_restore.get(&id).cloned()
    }

    /// 라이브 복원 배선으로 켠 횟수
    pub fn live_launches(&self, id: Uuid) -> usize {
        let st = self.state.lock().unwrap();
        st.live_launches.iter().filter(|v| **v == id).count()
    }

    /// 라이브 복원 mirror가 다 옮긴 것으로 한다(다음 `start_live_restore`가 `ready`를 알린다).
    pub fn finish_live_restore_copy(&self, id: Uuid) {
        self.state.lock().unwrap().live_ready.insert(id);
    }

    /// `start_live_restore`를 부른 횟수
    pub fn live_restore_polls(&self, id: Uuid) -> usize {
        let st = self.state.lock().unwrap();
        st.live_polls.get(&id).copied().unwrap_or(0)
    }

    /// 갈아탄 VM들(`pivot_live_restore` 성공)
    pub fn pivots(&self) -> Vec<Uuid> {
        self.state.lock().unwrap().pivots.clone()
    }

    /// 다음 `pivot_live_restore` 한 번을 `err`로 실패시킨다. 그 뒤로는 `start_live_restore`가 mirror를 다시 걸 때까지
    /// 갈아타지 못한다(`job-complete`가 실패한 실제 QEMU와 같다).
    pub fn fail_next_pivot(&self, err: DriverError) {
        self.state.lock().unwrap().fail_next_pivot = Some(err);
    }

    /// 아직 열린 가짜 fleecing 내보내기가 있는 VM
    pub fn open_fleeces(&self) -> Vec<Uuid> {
        self.state
            .lock()
            .unwrap()
            .fleece_servers
            .keys()
            .copied()
            .collect()
    }

    /// `incremental_backup` 호출(실패 포함)을 순서대로 돌려준다. 대상 파일에는 아무것도 쓰지 않는다.
    pub fn incremental_backups(&self) -> Vec<IncrementalCall> {
        self.state.lock().unwrap().incrementals.clone()
    }

    /// `replicate_disks` 호출(실패 포함)을 순서대로 돌려준다.
    pub fn replications(&self) -> Vec<ReplicationCall> {
        self.state.lock().unwrap().replications.clone()
    }

    /// 다음 `replicate_disks` 한 번을 이 문구의 복제 오류로 실패시킨다. 실제 드라이버처럼 새 비트맵은 남지 않고
    /// 기준 비트맵은 그대로다.
    pub fn fail_next_replicate(&self, msg: &str) {
        self.state.lock().unwrap().fail_next_replicate = Some(DriverError::Replication(msg.into()));
    }

    /// 다음 `replicate_disks` 한 번을 들어온 곳에서 멈춘다(`replicate_held`로 기다리고 `release_replicate`로
    /// 놓는다).
    pub fn hold_next_replicate(&self) {
        self.state.lock().unwrap().hold_next_replicate = true;
    }

    /// 멈춘 `replicate_disks`가 들어올 때까지 기다린다.
    pub async fn replicate_held(&self) {
        self.replicate_reached.notified().await;
    }

    /// 멈춘 `replicate_disks`를 놓아준다.
    pub fn release_replicate(&self) {
        self.replicate_released.notify_one();
    }

    /// 살아 있는 받는 QEMU의 회차와 그 내보내기
    pub fn receivers(&self) -> BTreeMap<Uuid, Vec<ReceiverExport>> {
        self.state.lock().unwrap().receivers.clone()
    }

    /// 다음 `start_replica_receiver` 한 번을 이 오류로 실패시킨다.
    pub fn fail_next_receiver_start(&self, err: DriverError) {
        self.state.lock().unwrap().fail_next_receiver_start = Some(err);
    }

    /// 다음 `finish_replica_receiver` 한 번을 이 오류로 실패시킨다. 받는 QEMU는 남는다.
    pub fn fail_next_receiver_finish(&self, err: DriverError) {
        self.state.lock().unwrap().fail_next_receiver_finish = Some(err);
    }

    /// `catch_up_disks` 호출(실패 포함)을 순서대로 돌려준다.
    pub fn catch_ups(&self) -> Vec<CatchUpCall> {
        self.state.lock().unwrap().catch_ups.clone()
    }

    /// 다음 `catch_up_disks` 한 번을 이 오류로 실패시킨다.
    pub fn fail_next_catch_up(&self, err: DriverError) {
        self.state.lock().unwrap().fail_next_catch_up = Some(err);
    }

    /// 이후 `catch_up_disks`가 이만큼의 패스를 한 것으로 한다(요청의 최댓값까지).
    pub fn set_catch_up_passes(&self, passes: u8) {
        self.state.lock().unwrap().catch_up_passes = Some(passes);
    }

    /// 따라잡기를 마치고 스위치오버를 기다리는 VM의 상태
    pub fn catching_up(&self, id: Uuid) -> Option<CatchUpState> {
        self.state.lock().unwrap().catching_up.get(&id).cloned()
    }

    /// `clear_backup_leftovers`를 부른 VM(실패 포함)을 순서대로 돌려준다.
    pub fn leftover_clears(&self) -> Vec<Uuid> {
        self.state.lock().unwrap().leftover_clears.clone()
    }

    /// 다음 `mirror_disks` 한 번을 이 오류로 실패시킨다. 미러는 남지 않는다.
    pub fn fail_next_mirror(&self, err: DriverError) {
        self.state.lock().unwrap().fail_next_mirror = Some(err);
    }

    /// 다음 `mirror_disks` 한 번이 진행 없이 정체로 실패한다(`opts.stall`을 기다리지 않고 곧바로).
    pub fn stall_next_mirror(&self) {
        self.state.lock().unwrap().stall_next_mirror = true;
    }

    /// 다음 `switchover_mirrors` 마이그레이션 한 번에서 미러가 `error`로 끝난다. 실제 드라이버처럼
    /// 마이그레이션을 취소하고 미러를 치운 뒤 실패한다(원본은 계속 돈다).
    pub fn fail_next_switchover(&self, error: &str) {
        self.state.lock().unwrap().fail_next_switchover = Some(error.to_string());
    }

    /// 다음 `mirror_disks` 한 번이 미러를 시작하고(`mirroring`에 보인다) 진행 없이 `release_mirror`까지
    /// 멈춘다(복사 중에 일어나는 일).
    pub fn hold_next_mirror(&self) {
        self.state.lock().unwrap().hold_next_mirror = true;
    }

    /// 멈춘 `mirror_disks`가 들어올 때까지 기다린다.
    pub async fn mirror_held(&self) {
        self.mirror_reached.notified().await;
    }

    /// 멈춘 `mirror_disks`를 놓아준다.
    pub fn release_mirror(&self) {
        self.mirror_released.notify_one();
    }

    /// 다음 `incoming_wait` 한 번이 받기를 마친 뒤(멈춘 채 받은 QEMU) `release_incoming_wait`까지
    /// 멈춘다(받기 확인과 확정 사이에 일어나는 일).
    pub fn hold_next_incoming_wait(&self) {
        self.state.lock().unwrap().hold_next_incoming_wait = true;
    }

    /// 멈춘 `incoming_wait`가 들어올 때까지 기다린다.
    pub async fn incoming_wait_held(&self) {
        self.incoming_wait_reached.notified().await;
    }

    /// 멈춘 `incoming_wait`를 놓아준다.
    pub fn release_incoming_wait(&self) {
        self.incoming_wait_released.notify_one();
    }

    /// 다음 `cancel_migration` 한 번을 이 오류로 실패시킨다(아무것도 치우지 않는다). 여러 번 부르면
    /// 그 수만큼 차례로 실패한다.
    pub fn fail_next_cancel(&self, err: DriverError) {
        self.state.lock().unwrap().fail_next_cancel.push_back(err);
    }

    /// `mirror_disks` 호출(실패 포함)을 순서대로 돌려준다. 디스크 내용은 복사하지 않는다.
    pub fn mirrors(&self) -> Vec<(Uuid, Vec<MirrorTarget>)> {
        self.state.lock().unwrap().mirror_calls.clone()
    }

    /// 지금까지의 디스크 옮기기(`move_disk`) 호출(계획 121)
    pub fn disk_moves(&self) -> Vec<(Uuid, usize, RuntimeDisk)> {
        self.state.lock().unwrap().disk_moves.clone()
    }

    /// ready인 미러가 남은 디스크(없으면 빈 목록)
    pub fn mirroring(&self, id: Uuid) -> Vec<usize> {
        let st = self.state.lock().unwrap();
        st.mirroring.get(&id).cloned().unwrap_or_default()
    }

    /// 스위치오버에서 미러를 끝내고 성공한 마이그레이션의 VM을 순서대로 돌려준다.
    pub fn switchovers(&self) -> Vec<Uuid> {
        self.state.lock().unwrap().switchovers.clone()
    }

    /// 받는 QEMU가 NBD로 내보내는 디스크(없으면 빈 목록)
    pub fn exports(&self, id: Uuid) -> Vec<usize> {
        let st = self.state.lock().unwrap();
        st.exports.get(&id).cloned().unwrap_or_default()
    }

    /// 새로 띄우려 한 VM의 런타임 스펙(`launches`와 같은 순서, 주입한 오류로 실패한 시도 포함)
    pub fn launch_specs(&self) -> Vec<VmRuntimeSpec> {
        self.state.lock().unwrap().launch_specs.clone()
    }

    /// `repin` 호출(계획 64)
    pub fn repins(&self) -> Vec<(Uuid, RuntimePinning)> {
        self.state.lock().unwrap().repins.clone()
    }

    /// 누가 스레드 친화를 바꾼 것(`taskset`)을 흉내 낸다: 건 고정을 `pin`으로 바꾼다.
    pub fn drift_pinning(&self, id: Uuid, pin: RuntimePinning) {
        self.state.lock().unwrap().pinned.insert(id, pin);
    }

    /// `start_incoming`으로 받으려 한 VM의 런타임 스펙(실패한 시도 포함)
    pub fn incoming_specs(&self) -> Vec<VmRuntimeSpec> {
        self.state.lock().unwrap().incoming_specs.clone()
    }

    /// VM `id`를 받으려 한 마지막 `start_incoming`의 듣는 곳(호스트, 또는 통로 받기의 소켓 디렉터리 — 계획 90-7)
    pub fn incoming_listen(&self, id: Uuid) -> Option<String> {
        self.state
            .lock()
            .unwrap()
            .incoming_listens
            .get(&id)
            .cloned()
    }

    /// 다음 `set_vcpus` 한 번을 들어온 곳에서 멈춘다(`hotplug_reached`로 기다리고 `release_hotplug`로 놓는다). 그
    /// 사이 VM을 다시 켜는 일을 흉내 낸다.
    pub fn hold_next_hotplug(&self) {
        self.state.lock().unwrap().hold_next_hotplug = true;
    }

    /// 멈춘 `set_vcpus`가 들어올 때까지 기다린다.
    pub async fn hotplug_reached(&self) {
        self.hotplug_reached.notified().await;
    }

    /// 멈춘 `set_vcpus`를 놓아준다.
    pub fn release_hotplug(&self) {
        self.hotplug_released.notify_one();
    }

    /// `hotplug_caps`가 돌려줄 능력을 정한다(기본은 vCPU·메모리 모두).
    pub fn set_hotplug_caps(&self, caps: NodeHotplug) {
        self.state.lock().unwrap().hotplug_caps = Some(caps);
    }

    /// `save_hardware`로 남긴 기록을 지운다(기록 파일 없이 도는 VM — 계획 54 전에 켬).
    pub fn forget_saved_hardware(&self, id: Uuid) {
        self.state.lock().unwrap().saved_hardware.remove(&id);
    }

    /// 이 VM의 QEMU가 vCPU 떼기를 거절하게 하거나(true, 게스트가 vCPU 떼기를 켜지 않은 q35) 되돌린다(false).
    pub fn refuse_vcpu_unplug(&self, id: Uuid, refuse: bool) {
        let mut st = self.state.lock().unwrap();
        if refuse {
            st.refuse_vcpu_unplug.insert(id);
        } else {
            st.refuse_vcpu_unplug.remove(&id);
        }
    }

    /// 이 VM의 게스트가 떼기·줄이기를 내려 주지 않게 하거나(true) 되돌린다(false). `set_vcpus`·`set_memory`의
    /// 줄이기는 바꾸지 않은 값을, `remove_disk`·`remove_nic`은 false를 돌려준다(장치는 그대로).
    pub fn hold_unplug(&self, id: Uuid, hold: bool) {
        let mut st = self.state.lock().unwrap();
        if hold {
            st.hold_unplug.insert(id);
        } else {
            st.hold_unplug.remove(&id);
        }
    }

    /// 다음 핫플러그 호출 한 번을 이 문구의 QMP 오류(`GenericError`)로 실패시킨다. 실제 드라이버가 붙이다 실패한
    /// 장치를 되돌리듯 아무것도 바꾸지 않는다.
    pub fn fail_next_hotplug(&self, msg: &str) {
        self.state.lock().unwrap().fail_next_hotplug = Some(msg.to_string());
    }

    /// 핫플러그 호출(실패 포함)을 순서대로 돌려준다.
    pub fn hotplug_calls(&self) -> Vec<HotplugCall> {
        self.state.lock().unwrap().hotplug_calls.clone()
    }

    /// 실행 중인 VM의 켜진 vCPU 수(꺼져 있으면 None)
    pub fn vcpus(&self, id: Uuid) -> Option<u16> {
        self.state.lock().unwrap().hot.get(&id).map(|h| h.vcpus)
    }

    /// 실행 중인 VM의 virtio-mem에 꽂은 크기(MiB, 꺼져 있으면 None)
    pub fn plugged_mib(&self, id: Uuid) -> Option<u32> {
        self.state
            .lock()
            .unwrap()
            .hot
            .get(&id)
            .map(|h| h.plugged_mib)
    }

    /// 실행 중인 VM의 CD-ROM 드라이브마다 넣은 매체 파일(빈 드라이브는 None). 꺼져 있으면 비어 있다.
    pub fn media(&self, id: Uuid) -> Vec<Option<PathBuf>> {
        let st = self.state.lock().unwrap();
        st.hot.get(&id).map(|h| h.media.clone()).unwrap_or_default()
    }

    /// 실행 중인 VM의 게스트 도구 CD 드라이브 매체(계획 96). 드라이브가 없거나 꺼져 있으면 None, 빈 드라이브는 Some(None).
    pub fn tools_medium(&self, id: Uuid) -> Option<Option<PathBuf>> {
        let st = self.state.lock().unwrap();
        st.hot.get(&id).and_then(|h| h.tools.clone())
    }

    /// 실행 중인 VM에 켤 때 넣은 cloud-init 씨앗(없거나 꺼져 있으면 None)
    pub fn seed(&self, id: Uuid) -> Option<CloudInitSeed> {
        let st = self.state.lock().unwrap();
        st.hot.get(&id).and_then(|h| h.seed.clone())
    }

    /// 실행 중인 VM의 장치 id(`disk{i}-dev`·`nic{i}`·`cd{i}-dev`·`cidata-dev`, 이름 순). 꺼져 있으면 비어 있다.
    pub fn devices(&self, id: Uuid) -> Vec<String> {
        let st = self.state.lock().unwrap();
        st.hot
            .get(&id)
            .map(|h| h.devices.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// 핫플러그 호출을 기록하고, 실행 중인 VM이 아니거나 주입한 실패가 있으면 오류다.
    fn hotplug_call(st: &mut MockState, call: HotplugCall) -> Result<(), DriverError> {
        let id = match call {
            HotplugCall::SetVcpus { id, .. }
            | HotplugCall::SetMemory { id, .. }
            | HotplugCall::AddDisk { id, .. }
            | HotplugCall::RemoveDisk { id, .. }
            | HotplugCall::AddNic { id, .. }
            | HotplugCall::RemoveNic { id, .. }
            | HotplugCall::ChangeMedium { id, .. }
            | HotplugCall::SetNicQos { id, .. }
            | HotplugCall::RelinkNic { id, .. } => id,
        };
        st.hotplug_calls.push(call);
        Self::controllable(st, id)?;
        match st.fail_next_hotplug.take() {
            Some(desc) => Err(qmp_error("GenericError", desc)),
            None => Ok(()),
        }
    }

    /// 도는 VM에 장치 `dev`가 있는지
    fn present(st: &MockState, id: Uuid, dev: &str) -> bool {
        st.hot.get(&id).is_some_and(|h| h.devices.contains_key(dev))
    }

    /// 실제 QEMU처럼 장치 `dev`를 빈 루트 포트 `hp{port}`에 붙인다.
    fn plug(st: &mut MockState, id: Uuid, dev: String, port: u8) -> Result<(), DriverError> {
        let hot = st.hot.entry(id).or_default();
        if port >= hot.ports {
            return Err(qmp_error(
                "GenericError",
                format!("Bus 'hp{port}' not found"),
            ));
        }
        if hot.devices.contains_key(&dev) {
            return Err(qmp_error(
                "GenericError",
                format!("Duplicate device ID '{dev}'"),
            ));
        }
        if hot.devices.values().any(|p| *p == Some(port)) {
            return Err(qmp_error(
                "GenericError",
                format!("PCI: slot 0 function 0 not available for hp{port}"),
            ));
        }
        hot.devices.insert(dev, Some(port));
        Ok(())
    }

    /// 실제 QEMU처럼 장치 `dev`를 뗀다. 없으면 뗀 것이고(true), 게스트가 내려 주지 않으면 false다. 켤 때 단 장치는
    /// `pcie.0`에 있어 뗄 수 없다.
    fn unplug(st: &mut MockState, id: Uuid, dev: &str) -> Result<bool, DriverError> {
        let held = st.hold_unplug.contains(&id);
        let hot = st.hot.entry(id).or_default();
        match hot.devices.get(dev) {
            None => Ok(true),
            Some(None) => Err(qmp_error(
                "GenericError",
                "Bus 'pcie.0' does not support hotplugging",
            )),
            Some(Some(_)) if held => Ok(false),
            Some(Some(_)) => {
                hot.devices.remove(dev);
                Ok(true)
            }
        }
    }

    /// QEMU 번호가 `slot`보다 작은 디스크 장치 수(= 그 번호 디스크의 순번)
    fn disk_position(st: &MockState, id: Uuid, slot: usize) -> usize {
        st.hot.get(&id).map_or(0, |hot| {
            hot.devices
                .keys()
                .filter_map(|d| {
                    d.strip_prefix("disk")?
                        .strip_suffix("-dev")?
                        .parse::<usize>()
                        .ok()
                })
                .filter(|&n| n < slot)
                .count()
        })
    }

    /// 새로 띄운 VM의 디스크 형식을 적고, 디스크 수에 맞춰 비트맵 목록을 늘리거나 줄인다.
    fn launched(st: &mut MockState, vm: &VmRuntimeSpec) {
        if let Some(pin) = &vm.pinning {
            st.pinned.insert(vm.id, pin.clone());
        }
        match Self::mock_cvm_launch(vm) {
            Some(status) => st.cvm_launches.insert(vm.id, status),
            None => st.cvm_launches.remove(&vm.id),
        };
        let layout = vm.hotplug.as_ref();
        // 켤 때 단 장치는 `pcie.0`, 배치의 순번 뒤 장치는 그 루트 포트에 있다.
        let port = |boot: Option<u8>, ports: Option<&Vec<u8>>, i: usize| {
            let boot = usize::from(boot?);
            ports?.get(i.checked_sub(boot)?).copied()
        };
        let mut devices = BTreeMap::new();
        for (i, disk) in vm.disks.iter().enumerate() {
            let p = if disk.bus == DiskBus::Scsi {
                Some(NO_PORT)
            } else {
                port(
                    layout.map(|l| l.boot_disks),
                    layout.map(|l| &l.disk_ports),
                    i,
                )
            };
            let n = layout.map_or(i, |l| l.disk_slot(i));
            devices.insert(format!("disk{n}-dev"), p);
        }
        for i in 0..vm.nics.len() {
            let p = port(layout.map(|l| l.boot_nics), layout.map(|l| &l.nic_ports), i);
            devices.insert(format!("nic{i}"), p);
        }
        // CD-ROM·씨앗 드라이브는 컨트롤러 포트에 있어 뗄 수 없다.
        for i in 0..vm.cdroms.len() {
            devices.insert(format!("cd{i}-dev"), None);
        }
        if vm.cloud_init.is_some() {
            devices.insert("cidata-dev".into(), None);
        }
        if vm.tools_cd {
            devices.insert("tools-dev".into(), None);
        }
        let boot_vcpus = u16::try_from(vm.cpu.vcpus()).unwrap_or(u16::MAX);
        st.hot.insert(
            vm.id,
            HotState {
                vcpus: layout.map_or(boot_vcpus, |l| l.vcpus),
                plugged_mib: layout.map_or(0, |l| l.plugged_mib),
                vmem_mib: layout.map_or(0, |l| l.max_memory_mib.saturating_sub(vm.memory_mib)),
                ports: layout.map_or(0, |l| l.ports),
                devices,
                media: vm
                    .cdroms
                    .iter()
                    .map(|c| c.medium.as_ref().map(|m| m.path.clone()))
                    .collect(),
                seed: vm.cloud_init.clone(),
                tools: vm.tools_cd.then(|| vm.tools_iso.clone()),
                scsi: vm.scsi_controller || vm.disks.iter().any(|d| d.bus == DiskBus::Scsi),
            },
        );
        let formats: Vec<ImageFormat> = vm.disks.iter().map(|d| d.format).collect();
        st.bitmaps
            .entry(vm.id)
            .or_default()
            .resize(formats.len(), Vec::new());
        st.disk_formats.insert(vm.id, formats);
        if vm.shares_kernel() {
            st.containers.insert(vm.id);
        } else {
            st.containers.remove(&vm.id);
        }
        if vm.guest_agent {
            st.guest_channels.insert(vm.id);
        } else {
            st.guest_channels.remove(&vm.id);
        }
    }

    /// VM이 꺼지면 이미지에 저장되지 않은 비트맵은 사라진다.
    fn forget_volatile_bitmaps(st: &mut MockState, id: Uuid) {
        for disk in st.bitmaps.get_mut(&id).into_iter().flatten() {
            disk.retain(|b| b.persistent);
        }
    }

    /// 모든 디스크에 비트맵 `name`을 만든다. 하나라도 이미 있으면 아무것도 만들지 않는다(QEMU의
    /// transaction처럼).
    fn add_bitmaps_to(st: &mut MockState, id: Uuid, name: &str) -> Result<(), DriverError> {
        let formats = st.disk_formats.get(&id).cloned().unwrap_or_default();
        let disks = st.bitmaps.entry(id).or_default();
        disks.resize(formats.len(), Vec::new());
        if disks.iter().flatten().any(|b| b.name == name) {
            return Err(DriverError::Qmp(QmpError::Command {
                class: "GenericError".into(),
                desc: format!("Bitmap already exists: {name}"),
            }));
        }
        for (disk, format) in disks.iter_mut().zip(formats) {
            disk.push(BitmapInfo {
                name: name.to_string(),
                recording: true,
                inconsistent: false,
                persistent: format == ImageFormat::Qcow2,
                count: 0,
            });
        }
        Ok(())
    }

    fn version(st: &MockState) -> String {
        st.qemu_version
            .clone()
            .unwrap_or_else(|| MOCK_QEMU_VERSION.to_string())
    }

    /// 실제 드라이버처럼 실행 중인 VM만 다룬다. 살아 있지만 QMP로 다룰 수 없으면 다시 시도할 오류다.
    fn controllable(st: &MockState, id: Uuid) -> Result<(), DriverError> {
        if !st.vms.contains_key(&id) {
            Err(DriverError::NotRunning(id))
        } else if st.unresponsive.contains(&id) {
            Err(DriverError::NotAttached(id))
        } else {
            Ok(())
        }
    }

    fn remove(&self, id: Uuid, kind: EventKind) {
        let mut st = self.state.lock().unwrap();
        if st.vms.contains_key(&id) {
            Self::forget_volatile_bitmaps(&mut st, id);
        }
        st.unresponsive.remove(&id);
        st.paused.remove(&id);
        st.marked.remove(&id);
        st.incoming.remove(&id);
        st.migration_status.remove(&id);
        st.outgoing.remove(&id);
        st.exports.remove(&id);
        st.mirroring.remove(&id);
        st.catching_up.remove(&id);
        st.disk_stats.remove(&id);
        st.failing_disk_stats.remove(&id);
        st.guest_channels.remove(&id);
        st.hot.remove(&id);
        st.saved_hardware.remove(&id);
        st.pinned.remove(&id);
        st.usb.retain(|(vm, _), _| *vm != id);
        if st.vms.remove(&id).is_some() {
            drop(st);
            let _ = self.events.send(HypervisorEvent { id, kind });
        }
    }

    fn state_of(st: &MockState, id: Uuid, pid: u32) -> ActualState {
        let status = if st.unresponsive.contains(&id) {
            RuntimeStatus::Other("unresponsive".into())
        } else if let Some(op) = st.busy.get(&id) {
            RuntimeStatus::Busy(op)
        } else if let Some(status) = st.statuses.get(&id) {
            status.clone()
        } else if let Some(status) = st.migration_status.get(&id) {
            status.clone()
        } else if st.paused.contains(&id) {
            RuntimeStatus::Paused
        } else {
            RuntimeStatus::Running
        };
        ActualState { id, pid, status }
    }
}

#[async_trait]
impl Hypervisor for MockHypervisor {
    async fn start(&self, vm: &VmRuntimeSpec, restore: Option<&str>) -> Result<(), DriverError> {
        let (delay, hold) = {
            let mut st = self.state.lock().unwrap();
            (st.start_delay, std::mem::take(&mut st.hold_next_start))
        };
        if hold {
            self.start_reached.notify_one();
            self.start_released.notified().await;
        }
        if let Some(delay) = delay {
            tokio::time::sleep(delay).await;
        }
        {
            let mut st = self.state.lock().unwrap();
            // 실제 드라이버처럼 이미 실행 중이면 기동을 시도하지 않으므로 주입한 오류도 쓰지 않는다.
            if st.vms.contains_key(&vm.id) {
                if st.unresponsive.contains(&vm.id) {
                    return Err(DriverError::Timeout("reattach to running QEMU"));
                }
                return Ok(());
            }
            if st.forget_calls {
                st.clear_calls();
            }
            st.launches.push((vm.id, restore.map(str::to_string)));
            st.launch_specs.push(vm.clone());
            if st.live_restore.contains_key(&vm.id) {
                st.live_launches.push(vm.id);
            }
            if let Some(err) = st
                .fail_next_start
                .take()
                .or_else(|| st.fail_starts.pop_front())
            {
                return Err(err);
            }
            let pid = st.next_pid;
            st.next_pid += 1;
            st.vms.insert(vm.id, pid);
            Self::launched(&mut st, vm);
        }
        let _ = self.events.send(HypervisorEvent {
            id: vm.id,
            kind: EventKind::Started,
        });
        Ok(())
    }

    async fn stop(&self, id: Uuid, mode: StopMode) -> Result<(), DriverError> {
        {
            let mut st = self.state.lock().unwrap();
            let kills = matches!(mode, StopMode::Force | StopMode::Kill);
            if kills && st.vms.contains_key(&id) && st.unkillable.contains(&id) {
                return Err(DriverError::Timeout("QEMU to exit"));
            }
            if st.vms.contains_key(&id) && st.unresponsive.contains(&id) {
                // 실제 드라이버는 다시 붙지 못한 VM에 ACPI 요청을 보낼 수 없고, 강제 종료는
                // 프로세스를 죽이므로 종료 이벤트가 없다.
                return match mode {
                    StopMode::Acpi | StopMode::Agent => {
                        Err(DriverError::Timeout("reattach to running QEMU"))
                    }
                    StopMode::Force | StopMode::Kill => {
                        Self::forget_volatile_bitmaps(&mut st, id);
                        st.unresponsive.remove(&id);
                        st.paused.remove(&id);
                        st.incoming.remove(&id);
                        st.migration_status.remove(&id);
                        st.outgoing.remove(&id);
                        st.guest_channels.remove(&id);
                        st.hot.remove(&id);
                        st.vms.remove(&id);
                        Ok(())
                    }
                };
            }
        }
        match mode {
            // 실제 QEMU처럼 요청만 보낸다. 게스트는 무시할 수 있으므로 실제 종료는
            // 테스트가 `guest_shutdown`으로 일으킨다. 에이전트가 답하지 않으면 ACPI로 넘어간다.
            StopMode::Acpi | StopMode::Agent => {
                let mut st = self.state.lock().unwrap();
                // QMP를 붙잡는 작업 중인 QEMU는 ACPI 요청에 답하지 않는다.
                if st.vms.contains_key(&id) && st.busy.contains_key(&id) {
                    return Err(DriverError::Timeout("QMP system_powerdown"));
                }
                if st.vms.contains_key(&id) {
                    let sent = match mode {
                        StopMode::Agent if Self::agent_session(&st, id).is_ok() => StopMode::Agent,
                        _ => StopMode::Acpi,
                    };
                    st.stop_requests.push((id, sent));
                }
            }
            StopMode::Force => self.remove(
                id,
                EventKind::Stopped {
                    guest_initiated: false,
                },
            ),
            // 실제 드라이버처럼 SIGKILL은 QMP 연결이 끊긴 크래시로 알려진다.
            StopMode::Kill => self.remove(id, EventKind::Crashed),
        }
        Ok(())
    }

    async fn inspect(&self, id: Uuid) -> Result<Option<ActualState>, DriverError> {
        let st = self.state.lock().unwrap();
        if st.unknown.contains(&id) {
            return Err(DriverError::Io(std::io::Error::other(format!(
                "cannot tell whether QEMU of VM {id} is running"
            ))));
        }
        Ok(st.vms.get(&id).map(|&pid| Self::state_of(&st, id, pid)))
    }

    async fn list(&self) -> Result<Vec<ActualState>, DriverError> {
        let delay = self.state.lock().unwrap().list_delay;
        if let Some(delay) = delay {
            tokio::time::sleep(delay).await;
        }
        let st = self.state.lock().unwrap();
        Ok(st
            .vms
            .iter()
            .filter(|(id, _)| !st.unknown.contains(id))
            .map(|(&id, &pid)| Self::state_of(&st, id, pid))
            .collect())
    }

    async fn build_rootfs(&self, volume: Uuid, req: &RootfsRequest) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        st.rootfs_builds.push((volume, req.clone()));
        st.fail_next_rootfs.take().map_or(Ok(()), Err)
    }

    async fn console_endpoint(&self, id: Uuid) -> Result<PathBuf, DriverError> {
        let st = self.state.lock().unwrap();
        if st.vms.contains_key(&id) {
            Ok(match &st.console_dir {
                Some(dir) => dir.join(format!("{id}.vnc")),
                None => PathBuf::from(format!("/mock/{id}/vnc.sock")),
            })
        } else {
            Err(DriverError::NotRunning(id))
        }
    }

    async fn snapshot_save(
        &self,
        id: Uuid,
        tag: &str,
        memory: bool,
        quiesce: bool,
    ) -> Result<Quiesced, DriverError> {
        let hang = {
            let mut st = self.state.lock().unwrap();
            Self::controllable(&st, id)?;
            std::mem::take(&mut st.hang_next_save)
        };
        if hang {
            self.state.lock().unwrap().busy.insert(id, "snapshot-save");
            self.save_reached.notify_one();
            loop {
                let released = {
                    let mut st = self.state.lock().unwrap();
                    if !st.vms.contains_key(&id) {
                        st.busy.remove(&id);
                        return Err(DriverError::Qmp(QmpError::Disconnected));
                    }
                    let released = std::mem::take(&mut st.release_save);
                    if released {
                        st.busy.remove(&id);
                    }
                    released
                };
                if released {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        let mut st = self.state.lock().unwrap();
        st.snapshots
            .entry(id)
            .or_default()
            .push((tag.to_string(), memory));
        let quiesced = Self::quiesce(&mut st, id, quiesce && !memory);
        if let Some(err) = st.fail_next_snapshot.take() {
            return Err(err);
        }
        drop(st);
        if let Some(f) = &*self.on_snapshot.lock().unwrap() {
            f(id, tag);
        }
        Ok(quiesced)
    }

    /// `snapshot_save`처럼 태그를 남기고, 주입한 실패가 없으면 비트맵도 만든다.
    async fn snapshot_save_with_bitmap(
        &self,
        id: Uuid,
        tag: &str,
        bitmap: &str,
        quiesce: bool,
    ) -> Result<Quiesced, DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        st.snapshots
            .entry(id)
            .or_default()
            .push((tag.to_string(), false));
        let quiesced = Self::quiesce(&mut st, id, quiesce);
        if let Some(err) = st.fail_next_snapshot.take() {
            return Err(err);
        }
        Self::add_bitmaps_to(&mut st, id, bitmap).map(|()| quiesced)
    }

    async fn backup_bitmaps(&self, id: Uuid) -> Result<Vec<DiskBitmaps>, DriverError> {
        let st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        let disks = st.disk_formats.get(&id).map_or(0, Vec::len);
        let bitmaps = st.bitmaps.get(&id);
        Ok((0..disks)
            .map(|i| DiskBitmaps {
                node: format!("disk{i}"),
                bitmaps: bitmaps.and_then(|b| b.get(i)).cloned().unwrap_or_default(),
            })
            .collect())
    }

    async fn add_bitmaps(&self, id: Uuid, name: &str) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        Self::add_bitmaps_to(&mut st, id, name)
    }

    async fn remove_bitmaps(&self, id: Uuid, keep: Option<&str>) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        for disk in st.bitmaps.get_mut(&id).into_iter().flatten() {
            disk.retain(|b| !is_backup_bitmap(&b.name) || keep == Some(b.name.as_str()));
        }
        Ok(())
    }

    async fn remove_named_bitmaps(&self, id: Uuid, names: &[String]) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        for disk in st.bitmaps.get_mut(&id).into_iter().flatten() {
            disk.retain(|b| !names.contains(&b.name));
        }
        Ok(())
    }

    /// 실제 QEMU처럼 디스크마다 `parent`가 있고 inconsistent가 아니어야 한다. 성공하면 `new`를 만들고
    /// `parent`를 지운다. 대상 파일에는 쓰지 않는다.
    async fn incremental_backup(
        &self,
        id: Uuid,
        parent: &str,
        new: &str,
        targets: &[BackupTarget],
        quiesce: bool,
    ) -> Result<Quiesced, DriverError> {
        let mut st = self.state.lock().unwrap();
        st.incrementals
            .push((id, parent.to_string(), new.to_string(), targets.to_vec()));
        Self::controllable(&st, id)?;
        let quiesced = Self::quiesce(&mut st, id, quiesce);
        let disks = st.disk_formats.get(&id).map_or(0, Vec::len);
        let wanted: Vec<String> = (0..disks).map(|i| format!("disk{i}")).collect();
        let nodes: Vec<String> = targets.iter().map(|t| t.node.clone()).collect();
        if nodes != wanted {
            return Err(DriverError::InvalidSpec(format!(
                "backup targets {nodes:?} do not match the disks {wanted:?} of VM {id}"
            )));
        }
        let command = |desc: String| {
            DriverError::Qmp(QmpError::Command {
                class: "GenericError".into(),
                desc,
            })
        };
        for i in 0..disks {
            let found = st
                .bitmaps
                .get(&id)
                .and_then(|d| d.get(i))
                .and_then(|d| d.iter().find(|b| b.name == parent));
            match found {
                None => return Err(command(format!("Bitmap '{parent}' could not be found"))),
                Some(b) if b.inconsistent => {
                    return Err(command(format!(
                        "Bitmap '{parent}' is inconsistent and cannot be used"
                    )));
                }
                Some(_) => {}
            }
        }
        if let Some(err) = st.fail_next_incremental.take() {
            return Err(err);
        }
        Self::add_bitmaps_to(&mut st, id, new)?;
        for disk in st.bitmaps.get_mut(&id).into_iter().flatten() {
            disk.retain(|b| b.name != parent);
        }
        Ok(quiesced)
    }

    /// 남은 증분 백업 작업은 없다. 호출을 기록하고 남은 미러와 따라잡기 비트맵(`opl-mig-*`)을 치운다.
    /// 실제 드라이버처럼 부모 비트맵은 모든 디스크에 있고 inconsistent가 아니어야 하고, 새 비트맵을 만든다. 디스크
    /// 이미지(`set_fleece_images`)를 메모리 NBD 서버로 `/tmp`의 소켓에 내보내고, 부모가 있으면
    /// `qemu:dirty-bitmap:opl-fl-point` 문맥으로 `set_fleece_dirty`의 범위를 알린다.
    async fn fleece_begin(
        &self,
        id: Uuid,
        req: &FleeceRequest,
    ) -> Result<FleeceExport, DriverError> {
        const POINT: &str = "opl-fl-point";
        let (images, dirty, quiesced, stale) = {
            let mut st = self.state.lock().unwrap();
            st.fleece_calls.push((id, req.clone(), None));
            Self::controllable(&st, id)?;
            if let Some(e) = st.fail_next_fleece.take() {
                return Err(e);
            }
            let disks = st.disk_formats.get(&id).map_or(0, Vec::len);
            if let Some(parent) = &req.parent {
                let ok = (0..disks).all(|i| {
                    st.bitmaps
                        .get(&id)
                        .and_then(|b| b.get(i))
                        .is_some_and(|b| b.iter().any(|b| &b.name == parent && !b.inconsistent))
                });
                if !ok || disks == 0 {
                    return Err(DriverError::Backup(format!(
                        "a disk has no usable dirty bitmap {parent}"
                    )));
                }
            }
            Self::add_bitmaps_to(&mut st, id, &req.bitmap)?;
            let quiesced = Self::quiesce(&mut st, id, req.quiesce);
            let images = st
                .fleece_images
                .get(&id)
                .cloned()
                .unwrap_or_else(|| vec![vec![0; 1 << 20]; disks]);
            let dirty = st.fleece_dirty.get(&id).cloned().unwrap_or_default();
            (images, dirty, quiesced, st.fleece_servers.remove(&id))
        };
        if let Some((sock, server)) = stale {
            server.abort();
            let _ = std::fs::remove_file(sock);
        }
        let mut server = orbivisor_store::nbd::NbdServer::new();
        let mut disks = Vec::new();
        for (i, image) in images.into_iter().enumerate() {
            let ctx = req
                .parent
                .as_ref()
                .map(|_| orbivisor_store::nbd::dirty_bitmap_context(POINT));
            let mut bitmaps = BTreeMap::new();
            if let Some(ctx) = &ctx {
                bitmaps.insert(ctx.clone(), dirty.get(i).cloned().unwrap_or_default());
            }
            disks.push(FleeceDisk {
                export: format!("disk{i}"),
                size: image.len() as u64,
                dirty_context: ctx,
            });
            server.add(
                format!("disk{i}"),
                std::sync::Arc::new(orbivisor_store::nbd::export::MemoryExport::new(
                    image, bitmaps,
                )),
            );
        }
        let socket = PathBuf::from(format!("/tmp/opl-mock-{}.sock", req.run.simple()));
        let listener = orbivisor_store::nbd::serve::bind(&socket)
            .map_err(|e| DriverError::Backup(e.to_string()))?;
        let task =
            tokio::spawn(std::sync::Arc::new(server).serve(listener, std::future::pending()));
        self.state
            .lock()
            .unwrap()
            .fleece_servers
            .insert(id, (socket.clone(), task));
        Ok(FleeceExport {
            socket,
            disks,
            quiesced,
        })
    }

    /// 내보내기를 닫고, 성공이면 부모 비트맵을, 아니면 새 비트맵을 지운다.
    async fn fleece_end(
        &self,
        id: Uuid,
        req: &FleeceRequest,
        success: bool,
    ) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        st.fleece_calls.push((id, req.clone(), Some(success)));
        if let Some((sock, server)) = st.fleece_servers.remove(&id) {
            server.abort();
            let _ = std::fs::remove_file(sock);
        }
        Self::controllable(&st, id)?;
        let stale = match (&req.parent, success) {
            (Some(parent), true) => Some(parent.clone()),
            (None, true) => None,
            (_, false) => Some(req.bitmap.clone()),
        };
        if let Some(stale) = stale {
            for disk in st.bitmaps.get_mut(&id).into_iter().flatten() {
                disk.retain(|b| b.name != stale);
            }
        }
        Ok(())
    }

    async fn clear_backup_leftovers(&self, id: Uuid) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        st.leftover_clears.push(id);
        Self::controllable(&st, id)?;
        st.mirroring.remove(&id);
        st.catching_up.remove(&id);
        for disk in st.bitmaps.get_mut(&id).into_iter().flatten() {
            disk.retain(|b| !b.name.starts_with(MIGRATION_BITMAP_PREFIX));
        }
        Ok(())
    }

    /// 실제 QEMU처럼 증분 디스크에는 기준 비트맵이 있고 inconsistent가 아니어야 한다. 성공하면 대상 디스크마다 새
    /// 비트맵을 만들고(기준 비트맵은 그대로) 가짜 바이트를 알린다. 받는 쪽에는 쓰지 않는다.
    async fn replicate_disks(
        &self,
        id: Uuid,
        req: &ReplicateRequest,
    ) -> Result<(u64, Quiesced), DriverError> {
        let record = |st: &mut MockState, bytes| {
            st.replications.push(ReplicationCall {
                vm: id,
                bitmap: req.bitmap.clone(),
                targets: req.targets.clone(),
                bytes,
            });
        };
        let hold = {
            let mut st = self.state.lock().unwrap();
            if let Err(e) = Self::controllable(&st, id) {
                record(&mut st, None);
                return Err(e);
            }
            let disks = st.disk_formats.get(&id).map_or(0, Vec::len);
            let mut error = req
                .targets
                .iter()
                .find(|t| t.disk >= disks)
                .map(|t| DriverError::InvalidSpec(format!("VM {id} has no disk{}", t.disk)));
            let command = |desc: String| {
                DriverError::Qmp(QmpError::Command {
                    class: "GenericError".into(),
                    desc,
                })
            };
            for t in &req.targets {
                let disk = st.bitmaps.get(&id).and_then(|d| d.get(t.disk));
                if disk.is_some_and(|d| d.iter().any(|b| b.name == req.bitmap)) {
                    error.get_or_insert(command(format!("Bitmap already exists: {}", req.bitmap)));
                }
                let Some(base) = &t.base else { continue };
                let found = disk.and_then(|d| d.iter().find(|b| &b.name == base));
                match found {
                    None => {
                        error.get_or_insert(command(format!("Bitmap '{base}' could not be found")));
                    }
                    Some(b) if b.inconsistent => {
                        error.get_or_insert(command(format!(
                            "Bitmap '{base}' is inconsistent and cannot be used"
                        )));
                    }
                    Some(_) => {}
                }
            }
            if let Some(e) = error.or_else(|| st.fail_next_replicate.take()) {
                record(&mut st, None);
                return Err(e);
            }
            std::mem::take(&mut st.hold_next_replicate)
        };
        if hold {
            self.replicate_reached.notify_one();
            self.replicate_released.notified().await;
        }
        let mut st = self.state.lock().unwrap();
        if let Err(e) = Self::controllable(&st, id) {
            record(&mut st, None);
            return Err(e);
        }
        let formats = st.disk_formats.get(&id).cloned().unwrap_or_default();
        let disks = st.bitmaps.entry(id).or_default();
        disks.resize(formats.len(), Vec::new());
        for t in &req.targets {
            disks[t.disk].push(BitmapInfo {
                name: req.bitmap.clone(),
                recording: true,
                inconsistent: false,
                persistent: formats[t.disk] == ImageFormat::Qcow2,
                count: 0,
            });
        }
        let bytes = req
            .targets
            .iter()
            .map(|t| match t.base {
                Some(_) => MOCK_INCREMENT_BYTES,
                None => MOCK_MIRROR_BYTES,
            })
            .sum();
        if let Some(tx) = &req.progress {
            tx.send_replace(MirrorProgress {
                done_bytes: bytes,
                total_bytes: bytes,
            });
        }
        record(&mut st, Some(bytes));
        let quiesced = Self::quiesce(&mut st, id, req.quiesce);
        Ok((bytes, quiesced))
    }

    async fn start_replica_receiver(
        &self,
        run: Uuid,
        exports: &[ReceiverExport],
        _listen_host: &str,
        ports: RangeInclusive<u16>,
    ) -> Result<u16, DriverError> {
        let mut st = self.state.lock().unwrap();
        if let Some(err) = st.fail_next_receiver_start.take() {
            return Err(err);
        }
        if st.receivers.contains_key(&run) {
            return Err(DriverError::Replication(format!(
                "a replica receiver for run {run} is already running"
            )));
        }
        st.receivers.insert(run, exports.to_vec());
        Ok(*ports.start())
    }

    async fn finish_replica_receiver(&self, run: Uuid) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        if !st.receivers.contains_key(&run) {
            return Err(DriverError::Replication(format!(
                "no replica receiver for run {run} on this node"
            )));
        }
        if let Some(err) = st.fail_next_receiver_finish.take() {
            return Err(err);
        }
        st.receivers.remove(&run);
        Ok(())
    }

    async fn stop_replica_receiver(&self, run: Uuid) -> Result<(), DriverError> {
        self.state.lock().unwrap().receivers.remove(&run);
        Ok(())
    }

    async fn replica_receivers(&self) -> Result<Vec<Uuid>, DriverError> {
        Ok(self
            .state
            .lock()
            .unwrap()
            .receivers
            .keys()
            .copied()
            .collect())
    }

    async fn set_live_restore(
        &self,
        id: Uuid,
        disks: Option<&[LiveRestoreDisk]>,
    ) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        match disks {
            Some(d) => {
                st.live_restore.insert(id, d.to_vec());
            }
            None => {
                // 실제 드라이버처럼 오버레이 파일도 지운다.
                for d in st.live_restore.remove(&id).into_iter().flatten() {
                    let _ = std::fs::remove_file(&d.overlay);
                }
                st.live_ready.remove(&id);
            }
        }
        Ok(())
    }

    fn live_restore_wired(&self, id: Uuid) -> bool {
        self.state.lock().unwrap().live_restore.contains_key(&id)
    }

    /// 배선의 NBD 백업마다 연결해 본다(게스트 읽기 흉내). 닿지 않으면 VM이 `io-error`로 멈추고(`rerror=stop`) 작업은
    /// 오류를 알린다. 다 옮긴 것으로 정했으면(`finish_live_restore_copy`) `ready`다.
    async fn start_live_restore(&self, id: Uuid) -> Result<Vec<LiveRestoreJob>, DriverError> {
        let wiring = {
            let mut st = self.state.lock().unwrap();
            Self::controllable(&st, id)?;
            *st.live_polls.entry(id).or_default() += 1;
            st.live_restore.get(&id).cloned().ok_or_else(|| {
                DriverError::LiveRestore(format!("VM {id} has no live restore wiring"))
            })?
        };
        let mut unreachable = None;
        for d in &wiring {
            if let orbivisor_types::runtime::LiveRestoreSource::Nbd { socket, export } = &d.source {
                match orbivisor_store::nbd::NbdClient::connect(socket, export, &[]).await {
                    Ok(c) => {
                        let _ = c.disconnect().await;
                    }
                    Err(e) => unreachable = Some(e.to_string()),
                }
            }
        }
        let mut st = self.state.lock().unwrap();
        if unreachable.is_some() {
            st.statuses
                .insert(id, RuntimeStatus::Other("io-error".into()));
        }
        // 갈아타기가 실패해 작업이 없어졌으면 다시 건다(이번 부름은 아직 `ready`가 아니다).
        let remirrored = st.live_unmirrored.remove(&id);
        let ready = unreachable.is_none() && st.live_ready.contains(&id) && !remirrored;
        Ok((0..wiring.len())
            .map(|disk| LiveRestoreJob {
                disk,
                ready,
                done_bytes: if ready {
                    MOCK_MIRROR_BYTES
                } else {
                    MOCK_MIRROR_BYTES / 2
                },
                total_bytes: MOCK_MIRROR_BYTES,
                error: unreachable
                    .as_ref()
                    .map(|e| format!("the copy of disk {disk} stopped: {e}")),
            })
            .collect())
    }

    async fn pivot_live_restore(&self, id: Uuid) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        if let Some(e) = st.fail_next_pivot.take() {
            st.live_unmirrored.insert(id);
            return Err(e);
        }
        if st.live_unmirrored.contains(&id) {
            return Err(DriverError::LiveRestore(
                "disk 0 has no copy running".into(),
            ));
        }
        if !st.live_ready.contains(&id) {
            return Err(DriverError::LiveRestore(
                "disk 0 is not copied yet (running)".into(),
            ));
        }
        st.pivots.push(id);
        Ok(())
    }

    async fn snapshot_delete(&self, id: Uuid, tag: &str) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        if let Some(err) = st.fail_next_snapshot.take() {
            return Err(err);
        }
        if let Some(snapshots) = st.snapshots.get_mut(&id) {
            snapshots.retain(|(t, _)| t != tag);
        }
        Ok(())
    }

    async fn snapshot_disk(&self, id: Uuid, disk: usize, tag: &str) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        if let Some(err) = st.fail_next_snapshot.take() {
            return Err(err);
        }
        st.disk_snapshots
            .entry((id, disk))
            .or_default()
            .push(tag.to_string());
        Ok(())
    }

    async fn snapshot_disk_delete(
        &self,
        id: Uuid,
        disk: usize,
        tag: &str,
    ) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        if let Some(tags) = st.disk_snapshots.get_mut(&(id, disk)) {
            tags.retain(|t| t != tag);
        }
        Ok(())
    }

    async fn block_resize(
        &self,
        id: Uuid,
        disk: usize,
        size_bytes: u64,
    ) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        st.disk_sizes.insert((id, disk), size_bytes);
        Ok(())
    }

    async fn refresh_disk(&self, id: Uuid, disk: usize) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        st.refreshed_disks.push((id, disk));
        Ok(())
    }

    async fn nospace_disks(&self, id: Uuid) -> Result<Vec<usize>, DriverError> {
        let st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        Ok(st.nospace.get(&id).cloned().unwrap_or_default())
    }

    async fn resume_nospace(&self, id: Uuid) -> Result<bool, DriverError> {
        if self.state.lock().unwrap().paused.contains(&id) {
            return Ok(false);
        }
        self.resume(id).await.map(|()| true)
    }

    async fn io_errors(&self, id: Uuid) -> Result<Vec<DiskIoError>, DriverError> {
        let st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        Ok(st.io_errors.get(&id).cloned().unwrap_or_default())
    }

    async fn restrain(&self, id: Uuid, want: Restraint) -> Result<bool, DriverError> {
        let mut st = self.state.lock().unwrap();
        st.restraints.insert(id, want);
        Ok(st.vms.contains_key(&id))
    }

    async fn sample_writes(&self, id: Uuid, _window: Duration) -> Result<Option<u8>, DriverError> {
        let st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        Ok(st.write_samples.get(&id).copied())
    }

    async fn guest_decoys(
        &self,
        id: Uuid,
        enabled: bool,
        epoch: u64,
    ) -> Result<Option<Decoys>, DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        st.decoy_calls.push((id, enabled, epoch));
        Ok(st.decoys.get(&id).cloned())
    }

    async fn guest_agent_open(&self, id: Uuid) -> Result<Option<bool>, DriverError> {
        let st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        Ok(Some(!st.agents_closed.contains(&id)))
    }

    async fn pause(&self, id: Uuid) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        st.pauses.push((id, "pause"));
        Self::controllable(&st, id)?;
        st.paused.insert(id);
        Ok(())
    }

    async fn resume(&self, id: Uuid) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        st.pauses.push((id, "resume"));
        Self::controllable(&st, id)?;
        st.paused.remove(&id);
        st.marked.remove(&id);
        // 읽기 오류로 멈춘 VM(`rerror=stop`)도 `cont`로 다시 돈다(아직 읽지 못하면 다음 읽기에서 다시 멈춘다).
        if st.statuses.get(&id) == Some(&RuntimeStatus::Other("io-error".into())) {
            st.statuses.remove(&id);
        }
        // 마이그레이션을 보낸 원본도 `cont`로 다시 돈다.
        if st.migration_status.get(&id) == Some(&postmigrate()) {
            st.migration_status.remove(&id);
        }
        Ok(())
    }

    async fn resume_left_stopped(&self, id: Uuid) -> Result<bool, DriverError> {
        let mut st = self.state.lock().unwrap();
        if Self::controllable(&st, id).is_err() {
            return Ok(false);
        }
        if st.marked.remove(&id) {
            st.paused.remove(&id);
        }
        Ok(true)
    }

    async fn qemu_version(&self) -> Result<String, DriverError> {
        Ok(Self::version(&self.state.lock().unwrap()))
    }

    /// 마지막으로 켠 스펙의 해석한 CPU 플래그(없는 이름은 빠진다)를 켜진 vCPU마다 돌려준다.
    async fn vcpu_props(
        &self,
        id: Uuid,
        names: &[String],
    ) -> Result<Vec<BTreeMap<String, bool>>, DriverError> {
        let st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        let spec = st.launch_specs.iter().rfind(|s| s.id == id);
        let props: BTreeMap<String, bool> = spec
            .and_then(|s| s.cpu_resolved.as_ref())
            .map(|r| {
                names
                    .iter()
                    .filter_map(|n| r.flags.get(n).map(|v| (n.clone(), *v)))
                    .collect()
            })
            .unwrap_or_default();
        let vcpus = st
            .hot
            .get(&id)
            .map(|h| u32::from(h.vcpus))
            .or_else(|| spec.map(|s| s.cpu.vcpus()))
            .unwrap_or(1);
        Ok(vec![props; vcpus as usize])
    }

    async fn running_qemu_version(&self, id: Uuid) -> Result<String, DriverError> {
        let st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        Ok(Self::version(&st))
    }

    async fn running_machine(&self, id: Uuid) -> Result<Option<String>, DriverError> {
        let st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        Ok(st.running_machine.clone())
    }

    async fn dirty_rate(&self, id: Uuid) -> Result<u64, DriverError> {
        let st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        Ok(st.dirty_rates.get(&id).copied().unwrap_or(0))
    }

    /// 보내는 중(`migrate` 안)이면 절반을 보낸 것으로 알린다.
    async fn migration_progress(
        &self,
        id: Uuid,
    ) -> Result<Option<crate::MigrationProgress>, DriverError> {
        let st = self.state.lock().unwrap();
        Ok(st
            .sending
            .contains(&id)
            .then_some(crate::MigrationProgress {
                transferred: 512 << 20,
                remaining: 512 << 20,
                total: 1 << 30,
                bytes_per_sec: 100 << 20,
            }))
    }

    async fn disk_stats(&self, id: Uuid) -> Result<DiskCounters, DriverError> {
        let delay = self.state.lock().unwrap().disk_stats_delay;
        if let Some(delay) = delay {
            tokio::time::sleep(delay).await;
        }
        let st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        if st.failing_disk_stats.contains(&id) {
            return Err(DriverError::Timeout("query-blockstats"));
        }
        Ok(st.disk_stats.get(&id).copied().unwrap_or_default())
    }

    /// 범위의 첫 포트(내보낼 디스크가 있으면 NBD에 그다음 포트)를 돌려준다. `fail_next_start`로 주입한
    /// 오류로 실패할 수 있다.
    async fn guest_ping(&self, id: Uuid) -> Result<bool, DriverError> {
        let mut st = self.state.lock().unwrap();
        st.guest_pings.push(id);
        Self::controllable(&st, id)?;
        match Self::agent_answer(&st, id) {
            GuestAnswer::None => Err(DriverError::InvalidSpec(format!(
                "VM {id} has no guest agent channel"
            ))),
            GuestAnswer::Ok => Ok(true),
            GuestAnswer::Hang => Ok(false),
            GuestAnswer::Busy => Err(DriverError::GuestAgentBusy),
        }
    }

    async fn freeze_guest(&self, id: Uuid) -> Result<Box<dyn GuestFreeze>, DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        // 실제 드라이버처럼 멈춘 게스트의 에이전트는 답하지 않는다.
        let quiesced = if st.paused.contains(&id) {
            Quiesced::Skipped("the VM is paused".into())
        } else {
            Self::quiesce(&mut st, id, true)
        };
        st.pauses.push((id, "freeze"));
        Ok(Box::new(MockFreeze {
            state: self.state.clone(),
            id,
            quiesced: Some(quiesced),
        }))
    }

    async fn guest_health(&self, id: Uuid) -> Result<Option<Vec<String>>, DriverError> {
        let (failed, delay) = {
            let st = self.state.lock().unwrap();
            Self::controllable(&st, id)?;
            Self::agent_session(&st, id)?;
            st.guest_healths.get(&id).cloned().ok_or_else(|| {
                DriverError::GuestAgent("the command orbivisor-health has not been found".into())
            })?
        };
        tokio::time::sleep(delay).await;
        Ok(failed)
    }

    /// 에이전트가 `Ok`로 답하면 `set_guest_info`로 정한 정보(없으면 빈 정보)다.
    async fn guest_info(&self, id: Uuid) -> Result<GuestInfo, DriverError> {
        let mut st = self.state.lock().unwrap();
        st.guest_info_calls.push(id);
        Self::controllable(&st, id)?;
        Self::agent_session(&st, id)?;
        let mut info = st.guest_infos.get(&id).cloned().unwrap_or_default();
        info.truncate();
        Ok(info)
    }

    async fn set_user_password(
        &self,
        id: Uuid,
        user: &str,
        _password: &str,
    ) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        Self::agent_session(&st, id)?;
        st.password_sets.push((id, user.to_string()));
        Ok(())
    }

    /// `set_guest_fs`로 정한 가짜 게스트(없으면 모든 명령을 막은 에이전트)
    async fn guest_file(&self, id: Uuid, op: &GuestFileOp) -> Result<GuestFileAnswer, DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        Self::agent_session(&st, id)?;
        let boot = st.vms.get(&id).copied().unwrap_or_default();
        let fs = st.guest_fs.entry(id).or_insert_with(|| MockGuestFs {
            file_write: false,
            exec: false,
            ..MockGuestFs::linux(&[])
        });
        if let Some(p) = &mut fs.patch {
            p.boot = boot;
        }
        let answer = fs.run(op);
        // 바뀐 에이전트는 다시 떠서 새 판을 알린다(계획 140).
        if let GuestFileAnswer::AgentUpdated {
            version: Some(v), ..
        } = &answer
        {
            st.guest_infos.entry(id).or_default().agent_version = Some(v.clone());
        }
        Ok(answer)
    }

    /// `set_guest_exec`로 정한 출력(없으면 에이전트가 거절)
    async fn guest_exec(
        &self,
        id: Uuid,
        path: &str,
        args: &[String],
        _timeout: Duration,
    ) -> Result<GuestExecOutput, DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        Self::agent_session(&st, id)?;
        let line = std::iter::once(path.to_string())
            .chain(args.iter().cloned())
            .collect::<Vec<_>>()
            .join(" ");
        st.guest_exec_calls.push((id, line));
        match st.guest_exec.get(&(id, path.to_string())) {
            Some(stdout) => Ok(GuestExecOutput {
                code: 0,
                stdout: stdout.clone(),
            }),
            None => Err(DriverError::GuestAgent(format!(
                "guest agent error (GenericError): Failed to execute child process {path} (No such file or directory)"
            ))),
        }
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
        {
            let mut st = self.state.lock().unwrap();
            st.incoming_listens.insert(vm.id, listen_host.to_string());
            st.incoming_machines
                .insert(vm.id, machine.map(str::to_string));
        }
        let hold = std::mem::take(&mut self.state.lock().unwrap().hold_next_start);
        if hold {
            self.start_reached.notify_one();
            self.start_released.notified().await;
        }
        {
            let mut st = self.state.lock().unwrap();
            st.incoming_specs.push(vm.clone());
            if st.vms.contains_key(&vm.id) {
                return Err(DriverError::Migration(format!(
                    "VM {} is already running on this node",
                    vm.id
                )));
            }
            if let Some(err) = st.fail_next_start.take() {
                return Err(err);
            }
            let pid = st.next_pid;
            st.next_pid += 1;
            st.vms.insert(vm.id, pid);
            Self::launched(&mut st, vm);
            st.incoming.insert(vm.id, task);
            st.migration_status.insert(vm.id, inmigrate());
            if !exports.is_empty() {
                st.exports.insert(vm.id, exports.to_vec());
            }
        }
        let _ = self.events.send(HypervisorEvent {
            id: vm.id,
            kind: EventKind::Started,
        });
        Ok(IncomingPorts {
            migration: *ports.start(),
            nbd: (!exports.is_empty()).then(|| ports.start() + 1),
        })
    }

    /// 주입한 실패가 없으면 받기를 마친 것으로 본다(멈춘 채).
    async fn incoming_wait(&self, id: Uuid) -> Result<(), DriverError> {
        let hold = {
            let mut st = self.state.lock().unwrap();
            Self::controllable(&st, id)?;
            if !st.incoming.contains_key(&id) {
                return Err(DriverError::Migration(format!(
                    "VM {id} is not receiving a migration"
                )));
            }
            if let Some(err) = st.fail_next_incoming.take() {
                drop(st);
                self.remove(id, EventKind::Crashed);
                return Err(err);
            }
            st.migration_status.insert(id, RuntimeStatus::Paused);
            std::mem::take(&mut st.hold_next_incoming_wait)
        };
        if hold {
            self.incoming_wait_reached.notify_one();
            self.incoming_wait_released.notified().await;
        }
        Ok(())
    }

    /// 실제 드라이버처럼 `bitmap`을 모든 디스크에 만든다(만들지 못해도 넘겨받는다).
    async fn finish_incoming(&self, id: Uuid, bitmap: Option<&str>) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        if !st.incoming.contains_key(&id) {
            return Ok(());
        }
        if st.migration_status.get(&id) == Some(&inmigrate()) {
            return Err(DriverError::Migration(format!(
                "incoming migration of VM {id} has not completed"
            )));
        }
        if let Some(name) = bitmap
            && let Err(e) = Self::add_bitmaps_to(&mut st, id, name)
        {
            tracing::warn!(%id, error = %e, "cannot add the dirty bitmap of the reversed replication");
        }
        st.incoming.remove(&id);
        st.migration_status.remove(&id);
        st.statuses.remove(&id);
        st.exports.remove(&id);
        Ok(())
    }

    async fn list_incoming(&self) -> Result<Vec<(Uuid, Uuid)>, DriverError> {
        let st = self.state.lock().unwrap();
        Ok(st
            .incoming
            .iter()
            .filter(|(id, _)| st.vms.contains_key(id))
            .map(|(&id, &task)| (id, task))
            .collect())
    }

    /// 가짜 진행률(디스크마다 [`MOCK_MIRROR_BYTES`])을 알리고 곧바로 모두 ready가 된다. 실제 드라이버처럼
    /// qcow2 디스크를 raw로 옮기면 그 디스크의 `opl-` 비트맵을 지운다.
    async fn mirror_disks(
        &self,
        id: Uuid,
        targets: &[MirrorTarget],
        opts: &MirrorOptions,
    ) -> Result<(), DriverError> {
        let total = MOCK_MIRROR_BYTES * targets.len() as u64;
        let send = |done_bytes| {
            if let Some(tx) = &opts.progress {
                tx.send_replace(MirrorProgress {
                    done_bytes,
                    total_bytes: total,
                });
            }
        };
        let hold = {
            let mut st = self.state.lock().unwrap();
            st.mirror_calls.push((id, targets.to_vec()));
            Self::controllable(&st, id)?;
            st.mirroring.remove(&id);
            let formats = st.disk_formats.get(&id).cloned().unwrap_or_default();
            for target in targets {
                if formats.get(target.disk) == Some(&ImageFormat::Qcow2)
                    && target.format == ImageFormat::Raw
                    && let Some(disk) = st.bitmaps.get_mut(&id).and_then(|d| d.get_mut(target.disk))
                {
                    disk.retain(|b| !b.name.starts_with(BITMAP_PREFIX));
                }
            }
            send(0);
            if let Some(err) = st.fail_next_mirror.take() {
                return Err(err);
            }
            if std::mem::take(&mut st.stall_next_mirror) {
                return Err(DriverError::Migration(format!(
                    "disk copy made no progress for {}",
                    format_duration(opts.stall)
                )));
            }
            st.mirroring
                .insert(id, targets.iter().map(|t| t.disk).collect());
            std::mem::take(&mut st.hold_next_mirror)
        };
        if hold {
            self.mirror_reached.notify_one();
            self.mirror_released.notified().await;
            // 멈춘 사이 치워졌으면(`cancel_migration`) 실제 드라이버처럼 실패한다.
            if !self.state.lock().unwrap().mirroring.contains_key(&id) {
                return Err(DriverError::Migration(format!(
                    "disk mirror opl-mirror-{} disappeared",
                    targets.first().map_or(0, |t| t.disk)
                )));
            }
        }
        send(total);
        Ok(())
    }

    /// 실제 QEMU처럼 기준 비트맵이 있고 inconsistent가 아니어야 한다. 정한 패스 수(없으면 1)만큼 한 것으로 하고 가짜
    /// 진행률을 알린 뒤 마지막 패스의 임시 비트맵(저장하지 않음)을 대상 디스크에 남긴다. 받는 쪽에는 쓰지 않는다.
    async fn catch_up_disks(&self, id: Uuid, req: &CatchUp) -> Result<CatchUpState, DriverError> {
        let mut st = self.state.lock().unwrap();
        let mut call = CatchUpCall {
            vm: id,
            task: req.task,
            targets: req.targets.clone(),
            base: req.base.clone(),
            done: None,
        };
        if let Err(e) = Self::controllable(&st, id) {
            st.catch_ups.push(call);
            return Err(e);
        }
        st.catching_up.remove(&id);
        let formats = st.disk_formats.get(&id).cloned().unwrap_or_default();
        let mut error = (req.targets.is_empty() || req.base.len() != req.targets.len())
            .then(|| DriverError::InvalidSpec(format!("nothing to catch up for VM {id}")));
        for (t, base) in req.targets.iter().zip(&req.base) {
            if t.disk >= formats.len() {
                error.get_or_insert(DriverError::InvalidSpec(format!(
                    "VM {id} has no disk{}",
                    t.disk
                )));
                continue;
            }
            let Some(base) = base else { continue };
            let found = st
                .bitmaps
                .get(&id)
                .and_then(|d| d.get(t.disk))
                .and_then(|d| d.iter().find(|b| &b.name == base));
            match found {
                None => {
                    error.get_or_insert(qmp_error(
                        "GenericError",
                        format!("Bitmap '{base}' could not be found"),
                    ));
                }
                Some(b) if b.inconsistent => {
                    error.get_or_insert(qmp_error(
                        "GenericError",
                        format!("Bitmap '{base}' is inconsistent and cannot be used"),
                    ));
                }
                Some(_) => {}
            }
        }
        if let Some(e) = error.or_else(|| st.fail_next_catch_up.take()) {
            st.catch_ups.push(call);
            return Err(e);
        }
        let passes = st.catch_up_passes.unwrap_or(1).clamp(1, req.passes.max(1));
        let first: u64 = req
            .base
            .iter()
            .map(|b| match b {
                Some(_) => MOCK_INCREMENT_BYTES,
                None => MOCK_MIRROR_BYTES,
            })
            .sum();
        let bytes = first + u64::from(passes - 1) * MOCK_INCREMENT_BYTES * req.targets.len() as u64;
        let bitmap = migration_bitmap(req.task, passes);
        let disks = st.bitmaps.entry(id).or_default();
        disks.resize(formats.len(), Vec::new());
        for t in &req.targets {
            disks[t.disk].push(BitmapInfo {
                name: bitmap.clone(),
                recording: true,
                inconsistent: false,
                persistent: false,
                count: 0,
            });
        }
        if let Some(tx) = &req.progress {
            tx.send_replace(MirrorProgress {
                done_bytes: bytes,
                total_bytes: bytes,
            });
        }
        let state = CatchUpState {
            disks: req.targets.iter().map(|t| t.disk).collect(),
            bitmap,
            passes,
        };
        st.catching_up.insert(id, state.clone());
        call.done = Some((passes, bytes));
        st.catch_ups.push(call);
        Ok(state)
    }

    /// 주입한 실패가 없으면 원본을 `postmigrate`로 멈춘다. `switchover_mirrors`면 남은 미러를 끝낸다.
    async fn migrate(
        &self,
        id: Uuid,
        target: &MigrateTarget,
        opts: &MigrateOptions,
    ) -> Result<(), DriverError> {
        let delay = {
            let mut st = self.state.lock().unwrap();
            st.migrate_bandwidths.push((id, opts.bandwidth));
            st.sending.insert(id);
            st.max_sending = st.max_sending.max(st.sending.len());
            st.migrate_delay
        };
        if let Some(delay) = delay {
            tokio::time::sleep(delay).await;
        }
        if let Some(hook) = &opts.before_switchover {
            hook.0().await;
        }
        let mut st = self.state.lock().unwrap();
        st.sending.remove(&id);
        st.migrations.push((id, target.clone()));
        Self::controllable(&st, id)?;
        if opts.switchover_mirrors && !st.mirroring.contains_key(&id) {
            return Err(DriverError::Migration(
                "no disk mirrors to switch over".into(),
            ));
        }
        if opts.switchover_catch_up.is_some() && !st.catching_up.contains_key(&id) {
            return Err(DriverError::Migration(
                "no disk copies to switch over".into(),
            ));
        }
        if let Some(err) = st.fail_next_migrate.take() {
            return Err(err);
        }
        if let Some(err) = st.fail_next_migrate_unfinished.take() {
            st.outgoing.insert(id);
            return Err(err);
        }
        if opts.switchover_mirrors {
            if let Some(error) = st.fail_next_switchover.take() {
                let disk = st.mirroring.remove(&id).unwrap_or_default();
                return Err(DriverError::Migration(format!(
                    "disk mirror opl-mirror-{} failed: {error}",
                    disk.first().copied().unwrap_or_default()
                )));
            }
            st.mirroring.remove(&id);
            st.switchovers.push(id);
        }
        if let Some(state) = &opts.switchover_catch_up {
            if let Some(error) = st.fail_next_switchover.take() {
                st.catching_up.remove(&id);
                return Err(DriverError::Migration(format!(
                    "disk copy job opl-catchup-{} failed: {error}",
                    state.disks.first().copied().unwrap_or_default()
                )));
            }
            st.catching_up.remove(&id);
            st.switchovers.push(id);
        }
        st.migration_status.insert(id, postmigrate());
        Ok(())
    }

    async fn stop_migrated(&self, id: Uuid) -> Result<bool, DriverError> {
        let migrated = {
            let st = self.state.lock().unwrap();
            // 끝나지 않는 QEMU(`set_unkillable`)는 실제 드라이버처럼 끄지 못한다.
            if st.unkillable.contains(&id) {
                return Err(DriverError::Timeout("QEMU to exit"));
            }
            st.vms.contains_key(&id) && st.migration_status.get(&id) == Some(&postmigrate())
        };
        if migrated {
            self.remove(
                id,
                EventKind::Stopped {
                    guest_initiated: false,
                },
            );
        }
        Ok(migrated)
    }

    /// 실제 드라이버처럼 도는 VM의 장치와 `expected`를 견준다. Mock은 디스크·NIC·CD-ROM·씨앗 장치(`disk{i}-dev`·
    /// `nic{i}`·`cd{i}-dev`·`cidata-dev`)만 따라가므로 그것만 견준다.
    async fn check_devices(&self, id: Uuid, expected: &[String]) -> Result<(), DriverError> {
        let st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        let tracked = |d: &&String| {
            d.starts_with("nic")
                || *d == "cidata-dev"
                || *d == "tools-dev"
                || d.ends_with("-dev") && (d.starts_with("disk") || d.starts_with("cd"))
        };
        let want: BTreeSet<&String> = expected.iter().filter(tracked).collect();
        let running: BTreeSet<&String> = st
            .hot
            .get(&id)
            .map(|h| h.devices.keys().collect())
            .unwrap_or_default();
        if want != running {
            return Err(DriverError::Migration(format!(
                "the running QEMU devices do not match the VM's hardware record: QEMU has {running:?}, the record has {want:?}"
            )));
        }
        Ok(())
    }

    async fn hotplug_caps(&self) -> NodeHotplug {
        let caps = self.state.lock().unwrap().hotplug_caps;
        caps.unwrap_or(NodeHotplug {
            cpu: true,
            memory: true,
            memory_prealloc: true,
        })
    }

    async fn convert_tpm_state(
        &self,
        id: Uuid,
        from: Option<&orbivisor_types::disk_key::Dek>,
        to: Option<&orbivisor_types::disk_key::Dek>,
    ) -> Result<String, DriverError> {
        use sha2::Digest;
        let dir = {
            let mut st = self.state.lock().unwrap();
            st.tpm_conversions.push((id, from.is_some(), to.is_some()));
            st.tpm_state_dir.clone()
        };
        let bytes = Self::converted_tpm(id, to.is_some());
        if let Some(dir) = dir {
            std::fs::write(crate::tpm::tpm_state_path(&dir, id), &bytes)?;
        }
        Ok(hex::encode(sha2::Sha256::digest(&bytes)))
    }

    async fn firmware_caps(&self) -> FirmwareCaps {
        let caps = self.state.lock().unwrap().firmware_caps;
        caps.unwrap_or(FirmwareCaps {
            tpm: true,
            secure_boot: true,
        })
    }

    async fn uefi_vars_template_bytes(&self, _secure_boot: bool) -> Option<u64> {
        self.state.lock().unwrap().vars_template_bytes
    }

    async fn cpu_catalog(&self) -> Result<CpuProbe, DriverError> {
        let mut st = self.state.lock().unwrap();
        st.cpu_probes += 1;
        match &st.cpu_catalog {
            None => Ok(mock_cpu_probe()),
            Some(probe) => probe.clone().map_err(DriverError::CpuProbe),
        }
    }

    /// 실제 드라이버처럼 켤 때 수 아래·상한 위는 `InvalidSpec`이다(컨테이너에는 상한이 없다). 지금 수에서 `to`로 바꾼다(`from`은 기록만).
    async fn set_vcpus(
        &self,
        id: Uuid,
        cpu: &CpuSpec,
        from: u16,
        to: u16,
        _timeout: Duration,
    ) -> Result<VcpuChange, DriverError> {
        let hold = std::mem::take(&mut self.state.lock().unwrap().hold_next_hotplug);
        if hold {
            self.hotplug_reached.notify_one();
            self.hotplug_released.notified().await;
        }
        let mut st = self.state.lock().unwrap();
        Self::hotplug_call(&mut st, HotplugCall::SetVcpus { id, from, to })?;
        let (boot, max) = (cpu.vcpus(), cpu.max());
        let container = st.containers.contains(&id);
        if !container && (max <= boot || !(boot..=max).contains(&u32::from(to))) {
            return Err(DriverError::InvalidSpec(format!(
                "VM {id} can run {boot} to {max} vCPUs, not {to}"
            )));
        }
        let held = st.hold_unplug.contains(&id);
        let refused = st.refuse_vcpu_unplug.contains(&id);
        let hot = st.hot.entry(id).or_default();
        let shrink = to < hot.vcpus;
        if !shrink || !held && !refused {
            hot.vcpus = to;
        }
        Ok(VcpuChange {
            reached: hot.vcpus,
            refused: shrink && refused,
        })
    }

    /// 게스트가 곧바로 따라온다.
    async fn balloon(&self, id: Uuid, take: Option<u64>) -> Result<u64, DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        let taken = st.balloons.entry(id).or_default();
        *taken = take.unwrap_or(*taken);
        Ok(*taken)
    }

    /// virtio-mem이 없는 VM은 실제 QEMU처럼 `DeviceNotFound`, 크기를 넘으면 오류다. 컨테이너는 virtio-mem 없이 바뀐다.
    async fn set_memory(
        &self,
        id: Uuid,
        plugged_mib: u32,
        _timeout: Duration,
    ) -> Result<u32, DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::hotplug_call(&mut st, HotplugCall::SetMemory { id, plugged_mib })?;
        let held = st.hold_unplug.contains(&id);
        let container = st.containers.contains(&id);
        let hot = st.hot.entry(id).or_default();
        if container {
            hot.plugged_mib = plugged_mib;
            return Ok(plugged_mib);
        }
        if hot.vmem_mib == 0 {
            return Err(qmp_error("DeviceNotFound", "Device 'vmem0-dev' not found"));
        }
        if plugged_mib > hot.vmem_mib {
            return Err(qmp_error(
                "GenericError",
                format!(
                    "'requested-size' cannot exceed the memory backend size ({plugged_mib} MiB)"
                ),
            ));
        }
        if plugged_mib > hot.plugged_mib || !held {
            hot.plugged_mib = plugged_mib;
        }
        Ok(hot.plugged_mib)
    }

    /// 디스크 형식·비트맵 목록도 그 순번까지 늘린다(새 디스크에는 비트맵이 없다). 실제 드라이버처럼 장치가 이미
    /// 있으면 `AlreadyPresent`다.
    async fn add_disk(
        &self,
        id: Uuid,
        index: usize,
        disk: &RuntimeDisk,
        port: u8,
    ) -> Result<AddOutcome, DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::hotplug_call(&mut st, HotplugCall::AddDisk { id, index, port })?;
        if disk.bus == DiskBus::Sata {
            return Err(DriverError::InvalidSpec(
                "only virtio-blk and SCSI disks can be added while the VM is running".into(),
            ));
        }
        let dev = format!("disk{index}-dev");
        if Self::present(&st, id, &dev) {
            return Ok(AddOutcome::AlreadyPresent);
        }
        if disk.bus == DiskBus::Scsi {
            // 실제 QEMU처럼 컨트롤러가 없으면 버스가 없다. LUN은 포트를 쓰지 않는다.
            let hot = st.hot.entry(id).or_default();
            if !hot.scsi {
                return Err(qmp_error(
                    "GenericError",
                    format!("Bus '{SCSI_CONTROLLER}.0' not found"),
                ));
            }
            hot.devices.insert(dev, Some(NO_PORT));
        } else {
            Self::plug(&mut st, id, dev, port)?;
        }
        // 형식·비트맵 목록은 디스크 순번(QEMU 번호 `index`보다 작은 디스크 장치 수 — 계획 88의 가운데 떼기 뒤에도) 자리다.
        let at = Self::disk_position(&st, id, index);
        let formats = st.disk_formats.entry(id).or_default();
        formats.truncate(at);
        formats.push(disk.format);
        st.bitmaps.entry(id).or_default().resize(at + 1, Vec::new());
        Ok(AddOutcome::Added)
    }

    /// 실패(`fail_next_mirror`)·멈춤(`hold_next_mirror` — 풀거나 취소될 때까지)은 마이그레이션 미러와 같은 손잡이를 쓴다.
    /// 끝나면 그 순번의 형식을 새 사본의 형식으로 바꾼다.
    async fn move_disk(
        &self,
        id: Uuid,
        position: usize,
        target: &RuntimeDisk,
        opts: &MirrorOptions,
    ) -> Result<(), DriverError> {
        let cancelled = || DriverError::Migration(crate::migration::MIRROR_CANCELLED.into());
        let send = |done_bytes| {
            if let Some(tx) = &opts.progress {
                tx.send_replace(MirrorProgress {
                    done_bytes,
                    total_bytes: MOCK_MIRROR_BYTES,
                });
            }
        };
        let hold = {
            let mut st = self.state.lock().unwrap();
            Self::controllable(&st, id)?;
            st.disk_moves.push((id, position, target.clone()));
            send(0);
            if let Some(err) = st.fail_next_mirror.take() {
                return Err(err);
            }
            std::mem::take(&mut st.hold_next_mirror)
        };
        if hold {
            self.mirror_reached.notify_one();
            let mut cancel = opts.cancel.clone();
            tokio::select! {
                () = self.mirror_released.notified() => {}
                () = async {
                    match cancel.as_mut() {
                        Some(c) => {
                            let _ = c.wait_for(|v| *v).await;
                        }
                        None => std::future::pending().await,
                    }
                } => return Err(cancelled()),
            }
        }
        if opts.cancel.as_ref().is_some_and(|c| *c.borrow()) {
            return Err(cancelled());
        }
        if let Some(f) = self
            .state
            .lock()
            .unwrap()
            .disk_formats
            .get_mut(&id)
            .and_then(|d| d.get_mut(position))
        {
            *f = target.format;
        }
        send(MOCK_MIRROR_BYTES);
        Ok(())
    }

    async fn settle_disk_move(&self, _id: Uuid) -> Result<Option<bool>, DriverError> {
        Ok(None)
    }

    /// 떼면 디스크 형식·비트맵 목록에서 그 순번 자리를 뺀다(가운데를 떼도 뒤 디스크는 그대로).
    async fn remove_disk(
        &self,
        id: Uuid,
        index: usize,
        _timeout: Duration,
    ) -> Result<bool, DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::hotplug_call(&mut st, HotplugCall::RemoveDisk { id, index })?;
        let at = Self::disk_position(&st, id, index);
        let removed = Self::unplug(&mut st, id, &format!("disk{index}-dev"))?;
        if removed {
            let formats = st.disk_formats.entry(id).or_default();
            if at < formats.len() {
                formats.remove(at);
            }
            let bitmaps = st.bitmaps.entry(id).or_default();
            if at < bitmaps.len() {
                bitmaps.remove(at);
            }
        }
        Ok(removed)
    }

    async fn add_nic(
        &self,
        id: Uuid,
        index: usize,
        _nic: &RuntimeNic,
        port: u8,
    ) -> Result<AddOutcome, DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::hotplug_call(&mut st, HotplugCall::AddNic { id, index, port })?;
        let dev = format!("nic{index}");
        if Self::present(&st, id, &dev) {
            return Ok(AddOutcome::AlreadyPresent);
        }
        Self::plug(&mut st, id, dev, port)?;
        Ok(AddOutcome::Added)
    }

    async fn remove_nic(
        &self,
        id: Uuid,
        index: usize,
        _timeout: Duration,
    ) -> Result<bool, DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::hotplug_call(&mut st, HotplugCall::RemoveNic { id, index })?;
        Self::unplug(&mut st, id, &format!("nic{index}"))
    }

    async fn cancel_migration(&self, id: Uuid) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        if let Some(err) = st.fail_next_cancel.pop_front() {
            return Err(err);
        }
        if st.outgoing.remove(&id) && st.complete_on_cancel {
            st.migration_status.insert(id, postmigrate());
        }
        st.mirroring.remove(&id);
        st.catching_up.remove(&id);
        for disk in st.bitmaps.get_mut(&id).into_iter().flatten() {
            disk.retain(|b| !b.name.starts_with(MIGRATION_BITMAP_PREFIX));
        }
        Ok(())
    }

    /// 실제 드라이버처럼 없는 드라이브는 `InvalidSpec`, 같은 매체는 할 일이 없다.
    async fn change_medium(
        &self,
        id: Uuid,
        index: usize,
        medium: Option<&RuntimeMedium>,
    ) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        let path = medium.map(|m| m.path.clone());
        let call = HotplugCall::ChangeMedium {
            id,
            index,
            medium: path.clone(),
        };
        Self::hotplug_call(&mut st, call)?;
        let drive = st
            .hot
            .get_mut(&id)
            .and_then(|h| h.media.get_mut(index))
            .ok_or_else(|| {
                DriverError::InvalidSpec(format!("the VM has no CD-ROM drive {index}"))
            })?;
        *drive = path;
        Ok(())
    }

    async fn set_tools_medium(
        &self,
        id: Uuid,
        iso: Option<&std::path::Path>,
    ) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        let drive = st
            .hot
            .get_mut(&id)
            .and_then(|h| h.tools.as_mut())
            .ok_or_else(|| DriverError::InvalidSpec("the VM has no guest tools drive".into()))?;
        *drive = iso.map(std::path::Path::to_path_buf);
        Ok(())
    }

    async fn set_nic_qos(
        &self,
        id: Uuid,
        index: usize,
        nic: &RuntimeNic,
    ) -> Result<(), DriverError> {
        let qos = match &nic.backend {
            orbivisor_types::runtime::NicBackend::Tap { qos, .. } => *qos,
            orbivisor_types::runtime::NicBackend::User => None,
        };
        let mut st = self.state.lock().unwrap();
        Self::hotplug_call(&mut st, HotplugCall::SetNicQos { id, index, qos })
    }

    async fn relink_nic(
        &self,
        id: Uuid,
        index: usize,
        from: &RuntimeNic,
        to: &RuntimeNic,
        timeout: Duration,
    ) -> Result<(), DriverError> {
        let _ = (from, timeout);
        let to_ovn = matches!(
            &to.backend,
            orbivisor_types::runtime::NicBackend::Tap {
                ovn_port: Some(_),
                ..
            }
        );
        let mut st = self.state.lock().unwrap();
        Self::hotplug_call(&mut st, HotplugCall::RelinkNic { id, index, to_ovn })
    }

    async fn attach_usb(&self, id: Uuid, slot: u8) -> Result<crate::UsbEnds, DriverError> {
        let mut st = self.state.lock().unwrap();
        if !st.vms.contains_key(&id) {
            return Err(DriverError::NotRunning(id));
        }
        let (near, far) = std::os::unix::net::UnixStream::pair()?;
        let qemu = near.try_clone()?.into();
        st.usb.insert((id, slot), near);
        let relay = far.into();
        Ok(crate::UsbEnds { relay, qemu })
    }

    async fn detach_usb(&self, id: Uuid, slot: u8) -> Result<bool, DriverError> {
        self.state.lock().unwrap().usb.remove(&(id, slot));
        Ok(true)
    }

    async fn usb_slots(&self, id: Uuid) -> Result<Vec<u8>, DriverError> {
        let st = self.state.lock().unwrap();
        Ok(st
            .usb
            .keys()
            .filter(|(v, _)| *v == id)
            .map(|(_, s)| *s)
            .collect())
    }

    fn save_hardware(&self, id: Uuid, hw: &RunningHardware) -> Result<(), DriverError> {
        let mut st = self.state.lock().unwrap();
        if !st.vms.contains_key(&id) {
            return Err(DriverError::NotRunning(id));
        }
        st.saved_hardware.insert(id, hw.clone());
        Ok(())
    }

    fn saved_hardware(&self, id: Uuid) -> Option<RunningHardware> {
        self.state.lock().unwrap().saved_hardware.get(&id).cloned()
    }

    async fn confidential_caps(&self) -> Option<orbivisor_types::cvm::NodeConfidential> {
        self.state.lock().unwrap().confidential_caps.clone()
    }

    fn confidential_launch(&self, id: Uuid) -> Option<orbivisor_types::cvm::VmConfidentialStatus> {
        let st = self.state.lock().unwrap();
        st.vms
            .contains_key(&id)
            .then(|| st.cvm_launches.get(&id).cloned())
            .flatten()
    }

    /// 건 고정과 다르면 바꾼 것 하나로 센다.
    async fn repin(&self, id: Uuid, pin: &RuntimePinning) -> Result<usize, DriverError> {
        let mut st = self.state.lock().unwrap();
        Self::controllable(&st, id)?;
        st.repins.push((id, pin.clone()));
        let changed = st.pinned.get(&id) != Some(pin);
        st.pinned.insert(id, pin.clone());
        Ok(usize::from(changed))
    }

    fn saved_pinning(&self, id: Uuid) -> Option<RuntimePinning> {
        self.state.lock().unwrap().pinned.get(&id).cloned()
    }

    fn forget_pinning(&self, id: Uuid) {
        self.state.lock().unwrap().pinned.remove(&id);
    }

    async fn read_log(
        &self,
        id: Uuid,
        kind: orbivisor_types::vm_log::VmLogKind,
        tail_bytes: u64,
    ) -> Result<orbivisor_types::vm_log::VmLogTail, DriverError> {
        let st = self.state.lock().unwrap();
        let Some(text) = st.logs.get(&(id, kind)) else {
            return Ok(Default::default());
        };
        let want = tail_bytes.min(orbivisor_types::vm_log::MAX_TAIL_BYTES) as usize;
        let truncated = text.len() > want;
        let mut start = text.len().saturating_sub(want);
        while !text.is_char_boundary(start) {
            start += 1;
        }
        let mut tail = &text[start..];
        if truncated {
            tail = tail.split_once('\n').map_or("", |(_, rest)| rest);
        }
        Ok(orbivisor_types::vm_log::VmLogTail {
            exists: true,
            text: tail.to_string(),
            size: text.len() as u64,
            truncated,
        })
    }

    async fn start_restore_helper(
        &self,
        cfg: &crate::file_restore::HelperConfig,
        launch: &crate::file_restore::HelperLaunch,
    ) -> Result<crate::file_restore::RestoreHelper, DriverError> {
        let (volumes, root) = {
            let mut st = self.state.lock().unwrap();
            st.restore_launches.push(launch.clone());
            if let Some(e) = st.fail_next_restore_helper.take() {
                return Err(e);
            }
            (st.restore_volumes.clone(), st.restore_root.clone())
        };
        let volumes = volumes.unwrap_or_else(mock_restore_volumes);
        crate::file_restore::fake_helper(launch, volumes, root, cfg.client).await
    }

    async fn sweep_restore_helpers(&self) -> usize {
        self.state.lock().unwrap().restore_sweeps += 1;
        0
    }

    fn subscribe(&self) -> broadcast::Receiver<HypervisorEvent> {
        self.events.subscribe()
    }
}

/// 따로 정하지 않았을 때 가짜 도우미가 보이는 볼륨: `disk0p1`(ext4, `/etc/hostname`·`/etc/nginx/nginx.conf`·
/// `/home/user/notes.txt`·`/var/log/app.log`(3 MiB)·링크 `/etc/localtime`), `disk0p2`(LVM PV — 마운트 못 함),
/// `lvm/vg0/data`(xfs, 빈 디렉터리 `/srv`), `disk1`(LUKS — 마운트 못 함)
pub fn mock_restore_volumes() -> crate::file_restore::FakeVolumes {
    use orbivisor_restore::agent::MemFs;
    use orbivisor_restore::agent::fs::path_of;
    use orbivisor_restore::proto::{Partition, PartitionTable, Volume, VolumeKind};
    let root = MemFs::new();
    root.file(&path_of("etc/hostname"), "web-01\n")
        .file(&path_of("etc/nginx/nginx.conf"), "worker_processes auto;\n")
        .file(&path_of("home/user/notes.txt"), "remember the milk\n")
        .file(
            &path_of("var/log/app.log"),
            (0..3u32 << 20)
                .map(|i| b"0123456789abcdef"[(i % 16) as usize])
                .collect::<Vec<u8>>(),
        )
        .symlink(&path_of("etc/localtime"), "/usr/share/zoneinfo/UTC");
    let data = MemFs::new();
    data.dir(&path_of("srv"));
    let part = |number: u32, type_name: &str| Partition {
        table: PartitionTable::Gpt,
        number,
        type_name: type_name.into(),
        uuid: None,
    };
    vec![
        (
            Volume {
                id: "disk0p1".into(),
                disk: 0,
                kind: VolumeKind::Partition,
                size: 8 << 30,
                partition: Some(part(1, "Linux filesystem")),
                fs: Some("ext4".into()),
                label: Some("root".into()),
                uuid: None,
                mountable: true,
                note: None,
            },
            Some(std::sync::Arc::new(root) as std::sync::Arc<dyn orbivisor_restore::agent::Fs>),
        ),
        (
            Volume {
                id: "disk0p2".into(),
                disk: 0,
                kind: VolumeKind::Partition,
                size: 2 << 30,
                partition: Some(part(2, "Linux LVM")),
                fs: Some("LVM2_member".into()),
                label: None,
                uuid: None,
                mountable: false,
                note: Some("LVM physical volume".into()),
            },
            None,
        ),
        (
            Volume {
                id: "lvm/vg0/data".into(),
                disk: 0,
                kind: VolumeKind::LogicalVolume,
                size: 1 << 30,
                partition: None,
                fs: Some("xfs".into()),
                label: None,
                uuid: None,
                mountable: true,
                note: None,
            },
            Some(std::sync::Arc::new(data) as std::sync::Arc<dyn orbivisor_restore::agent::Fs>),
        ),
        (
            Volume {
                id: "disk1".into(),
                disk: 1,
                kind: VolumeKind::Disk,
                size: 4 << 30,
                partition: None,
                fs: Some("crypto_LUKS".into()),
                label: None,
                uuid: None,
                mountable: false,
                note: Some("encrypted (LUKS) — not supported".into()),
            },
            None,
        ),
    ]
}

/// QEMU가 명령에 오류로 답한 것
fn qmp_error(class: &str, desc: impl Into<String>) -> DriverError {
    DriverError::Qmp(QmpError::Command {
        class: class.into(),
        desc: desc.into(),
    })
}

fn inmigrate() -> RuntimeStatus {
    RuntimeStatus::Other("inmigrate".into())
}

fn postmigrate() -> RuntimeStatus {
    RuntimeStatus::Other("postmigrate".into())
}

#[cfg(test)]
mod tests {
    use orbivisor_types::vm::{CpuModel, Firmware, MachineType};

    use super::*;

    fn spec() -> VmRuntimeSpec {
        VmRuntimeSpec {
            tpm_key: None,
            gpus: Vec::new(),
            shares: vec![],
            guest_os: None,
            scsi_controller: false,
            id: Uuid::now_v7(),
            name: "t".into(),
            cpu: CpuSpec {
                emulator: None,
                policy: Default::default(),
                thread_policy: None,
                flags: Vec::new(),
                sockets: 1,
                cores: 1,
                model: CpuModel::Host,
                max_vcpus: None,
            },
            memory_mib: 256,
            firmware: Firmware::Uefi,
            machine: MachineType::Virt,
            disks: vec![],
            nics: vec![],
            guest_agent: false,
            agent_port: false,
            tools_cd: false,
            tools_iso: None,
            hotplug: None,
            cdroms: vec![],
            cloud_init: None,
            tpm: None,
            secure_boot: false,
            freeze_fs: false,
            firmware_epoch: 0,
            keep_tpm: false,
            cpu_resolved: None,
            numa: None,
            host_placement: None,
            pinning: None,
            free_page_reporting: false,
            balloon: false,
            hardened: false,
            confidential: None,
            container: None,
            ft: None,
            appliance: None,
        }
    }

    /// 채널 없이 띄운 VM은 오류, 채널을 단 VM은 정한 대로 답한다(정하지 않으면 답하지 않음). 꺼진 VM은 오류다.
    #[tokio::test]
    async fn guest_ping_follows_the_channel_and_the_set_answer() {
        let hv = MockHypervisor::default();
        let plain = spec();
        let watched = VmRuntimeSpec {
            guest_agent: true,
            agent_port: false,
            tools_cd: false,
            tools_iso: None,
            ..spec()
        };
        assert!(hv.guest_ping(watched.id).await.is_err());
        hv.start(&plain, None).await.unwrap();
        hv.start(&watched, None).await.unwrap();
        assert!(hv.guest_ping(plain.id).await.is_err());
        assert!(!hv.guest_ping(watched.id).await.unwrap());
        hv.set_guest_agent(watched.id, GuestAnswer::Ok);
        assert!(hv.guest_ping(watched.id).await.unwrap());
        hv.set_guest_agent(watched.id, GuestAnswer::Hang);
        assert!(!hv.guest_ping(watched.id).await.unwrap());
        hv.set_guest_agent(watched.id, GuestAnswer::None);
        assert!(hv.guest_ping(watched.id).await.is_err());
        assert_eq!(hv.guest_pings(watched.id), 5);
        assert_eq!(hv.guest_pings(plain.id), 1);
    }

    /// 게스트 정보·비밀번호·에이전트 종료·얼리기는 `guest_ping`과 같은 답(채널, `set_guest_agent`)을 따른다.
    #[tokio::test]
    async fn agent_calls_follow_the_set_answer() {
        let hv = MockHypervisor::default();
        let watched = VmRuntimeSpec {
            guest_agent: true,
            agent_port: false,
            tools_cd: false,
            tools_iso: None,
            ..spec()
        };
        hv.start(&watched, None).await.unwrap();
        let id = watched.id;
        assert!(matches!(
            hv.guest_info(id).await,
            Err(DriverError::GuestAgent(_))
        ));
        hv.stop(id, StopMode::Agent).await.unwrap();
        assert_eq!(
            hv.snapshot_save(id, "a", false, true).await.unwrap(),
            Quiesced::Skipped(
                "guest agent unavailable: the guest agent did not answer guest-sync-delimited in time"
                    .into()
            )
        );
        hv.set_guest_agent(id, GuestAnswer::Ok);
        let info = GuestInfo {
            hostname: Some("web-1".into()),
            ..GuestInfo::default()
        };
        hv.set_guest_info(id, info.clone());
        assert_eq!(hv.guest_info(id).await.unwrap(), info);
        assert_eq!(hv.guest_info_calls(id), 2);
        hv.set_user_password(id, "root", "secret").await.unwrap();
        assert_eq!(hv.password_sets(id), ["root"]);
        hv.stop(id, StopMode::Agent).await.unwrap();
        hv.stop(id, StopMode::Acpi).await.unwrap();
        assert_eq!(
            hv.stop_requests(id),
            [StopMode::Acpi, StopMode::Agent, StopMode::Acpi]
        );
        assert_eq!(
            hv.snapshot_save(id, "b", false, true).await.unwrap(),
            Quiesced::Yes
        );
        // 메모리 스냅샷은 얼리지 않는다.
        assert_eq!(
            hv.snapshot_save(id, "c", true, true).await.unwrap(),
            Quiesced::No
        );
        hv.fail_freeze(id, Some("frozen already"));
        let q = hv.snapshot_save(id, "d", false, true).await.unwrap();
        assert_eq!(q, Quiesced::Skipped("frozen already".into()));
        assert!(q.warning().unwrap().contains("crash-consistent"));
        assert_eq!(hv.quiesce_calls(id), [true, true, false, true]);
        assert_eq!(
            hv.firmware_caps().await,
            FirmwareCaps {
                tpm: true,
                secure_boot: true
            }
        );
        hv.set_firmware_caps(FirmwareCaps::default());
        assert_eq!(hv.firmware_caps().await, FirmwareCaps::default());
    }

    /// 기본 탐침 결과는 정렬된 카탈로그이고(해시가 응답 순서에 매이지 않게), 정한 결과·실패로 바꿀 수 있다.
    #[tokio::test]
    async fn cpu_catalog_returns_the_set_probe() {
        use orbivisor_types::cpu::{CpuSource, ResolvedCpu, can_run};
        let hv = MockHypervisor::default();
        let p = hv.cpu_catalog().await.unwrap();
        let c = &p.catalog;
        assert!(c.flags.windows(2).all(|w| w[0] < w[1]));
        assert!(c.models.windows(2).all(|w| w[0].name < w[1].name));
        let cpu = |model: &str| ResolvedCpu {
            model: model.into(),
            flags: BTreeMap::new(),
            enforce: true,
            source: CpuSource::Spec,
            dropped_mask: Vec::new(),
        };
        can_run(&cpu("Skylake-Server-v5"), c).unwrap();
        assert_eq!(
            can_run(&cpu("Icelake-Server-v7"), c).unwrap_err().missing,
            ["avx512vbmi"]
        );
        let mut other = mock_cpu_probe();
        other.catalog.accel = "tcg".into();
        hv.set_cpu_catalog(Ok(other.clone()));
        assert_eq!(hv.cpu_catalog().await.unwrap(), other);
        hv.set_cpu_catalog(Err("no qemu".into()));
        let err = hv.cpu_catalog().await.unwrap_err();
        assert!(
            matches!(&err, DriverError::CpuProbe(m) if m == "no qemu"),
            "{err}"
        );
        assert_eq!(hv.cpu_probes(), 3);
    }

    #[tokio::test]
    async fn start_is_idempotent_and_emits_one_event() {
        let hv = MockHypervisor::default();
        let mut rx = hv.subscribe();
        let vm = spec();
        hv.start(&vm, None).await.unwrap();
        hv.start(&vm, None).await.unwrap();
        assert_eq!(
            rx.recv().await.unwrap(),
            HypervisorEvent {
                id: vm.id,
                kind: EventKind::Started
            }
        );
        assert!(rx.try_recv().is_err());
        let st = hv.inspect(vm.id).await.unwrap().unwrap();
        assert_eq!(st.status, RuntimeStatus::Running);
        assert_eq!(hv.list().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn stop_removes_vm_and_is_idempotent() {
        let hv = MockHypervisor::default();
        let vm = spec();
        hv.start(&vm, None).await.unwrap();
        let mut rx = hv.subscribe();
        hv.stop(vm.id, StopMode::Force).await.unwrap();
        hv.stop(vm.id, StopMode::Force).await.unwrap();
        assert_eq!(
            rx.recv().await.unwrap().kind,
            EventKind::Stopped {
                guest_initiated: false
            }
        );
        assert!(rx.try_recv().is_err());
        assert_eq!(hv.inspect(vm.id).await.unwrap(), None);
        assert!(matches!(
            hv.console_endpoint(vm.id).await,
            Err(DriverError::NotRunning(_))
        ));
    }

    #[tokio::test]
    async fn disk_stats_return_counters_set_by_the_test() {
        let hv = MockHypervisor::default();
        let vm = spec();
        assert!(matches!(
            hv.disk_stats(vm.id).await,
            Err(DriverError::NotRunning(_))
        ));
        hv.start(&vm, None).await.unwrap();
        assert_eq!(hv.disk_stats(vm.id).await.unwrap(), DiskCounters::default());

        let counters = DiskCounters {
            rd_bytes: 4096,
            wr_bytes: 512,
            rd_operations: 2,
            wr_operations: 1,
            total_time_ns: 0,
        };
        hv.set_disk_stats(vm.id, counters);
        assert_eq!(hv.disk_stats(vm.id).await.unwrap(), counters);
        hv.set_unresponsive(vm.id, true);
        assert!(matches!(
            hv.disk_stats(vm.id).await,
            Err(DriverError::NotAttached(_))
        ));
        hv.set_unresponsive(vm.id, false);
        hv.fail_disk_stats(vm.id, true);
        assert!(matches!(
            hv.disk_stats(vm.id).await,
            Err(DriverError::Timeout(_))
        ));
        assert_eq!(hv.list().await.unwrap()[0].status, RuntimeStatus::Running);
        hv.fail_disk_stats(vm.id, false);
        assert_eq!(hv.disk_stats(vm.id).await.unwrap(), counters);
        hv.fail_disk_stats(vm.id, true);

        // 실제 QEMU처럼 다시 켜면 0부터 센다(실패시킨 것도 지워진다).
        hv.stop(vm.id, StopMode::Force).await.unwrap();
        hv.start(&vm, None).await.unwrap();
        assert_eq!(hv.disk_stats(vm.id).await.unwrap(), DiskCounters::default());
    }

    #[tokio::test]
    async fn console_dir_sets_endpoint() {
        let hv = MockHypervisor::default();
        let vm = spec();
        hv.set_console_dir("/tmp/consoles");
        hv.start(&vm, None).await.unwrap();
        assert_eq!(
            hv.console_endpoint(vm.id).await.unwrap(),
            PathBuf::from(format!("/tmp/consoles/{}.vnc", vm.id))
        );
    }

    #[tokio::test]
    async fn injected_failure_applies_once() {
        let hv = MockHypervisor::default();
        let vm = spec();
        hv.fail_next_start(DriverError::StartFailed("boom".into()));
        assert!(matches!(
            hv.start(&vm, None).await,
            Err(DriverError::StartFailed(_))
        ));
        hv.start(&vm, None).await.unwrap();
    }

    #[tokio::test]
    async fn injected_failure_does_not_apply_to_running_vm() {
        let hv = MockHypervisor::default();
        let vm = spec();
        hv.start(&vm, None).await.unwrap();
        hv.fail_next_start(DriverError::StartFailed("boom".into()));
        // 실제 드라이버처럼 이미 실행 중이면 기동을 시도하지 않으므로 실패하지 않는다.
        hv.start(&vm, None).await.unwrap();
        // 주입한 오류는 소비되지 않고 다음 실제 기동에 적용된다.
        hv.crash(vm.id);
        assert!(matches!(
            hv.start(&vm, None).await,
            Err(DriverError::StartFailed(_))
        ));
    }

    #[tokio::test]
    async fn acpi_stop_only_requests_shutdown() {
        let hv = MockHypervisor::default();
        let vm = spec();
        hv.start(&vm, None).await.unwrap();
        let mut rx = hv.subscribe();
        hv.stop(vm.id, StopMode::Acpi).await.unwrap();
        // 게스트가 요청을 무시할 수 있으므로 VM은 그대로 돌고 이벤트도 없다.
        assert!(rx.try_recv().is_err());
        let st = hv.inspect(vm.id).await.unwrap().unwrap();
        assert_eq!(st.status, RuntimeStatus::Running);
        assert_eq!(hv.list().await.unwrap().len(), 1);

        hv.guest_shutdown(vm.id);
        assert_eq!(
            rx.recv().await.unwrap().kind,
            EventKind::Stopped {
                guest_initiated: true
            }
        );
    }

    #[tokio::test]
    async fn kill_ends_the_vm_as_a_crash_unless_it_is_unkillable() {
        let hv = MockHypervisor::default();
        let vm = spec();
        hv.start(&vm, None).await.unwrap();
        let mut rx = hv.subscribe();
        hv.set_unkillable(vm.id, true);
        // D 상태 QEMU는 SIGKILL에도 끝나지 않는다. 다시 시도할 수 있는 오류이고 VM은 그대로 돈다.
        let err = hv.stop(vm.id, StopMode::Kill).await.unwrap_err();
        assert!(matches!(err, DriverError::Timeout(_)), "{err:?}");
        assert!(hv.inspect(vm.id).await.unwrap().is_some());
        assert!(rx.try_recv().is_err());

        hv.set_unkillable(vm.id, false);
        hv.stop(vm.id, StopMode::Kill).await.unwrap();
        assert_eq!(hv.inspect(vm.id).await.unwrap(), None);
        assert_eq!(rx.recv().await.unwrap().kind, EventKind::Crashed);
        // 이미 꺼진 VM은 그대로 성공한다.
        hv.stop(vm.id, StopMode::Kill).await.unwrap();

        // QMP로 다룰 수 없는 VM도 끝낸다.
        hv.start(&vm, None).await.unwrap();
        hv.set_unresponsive(vm.id, true);
        hv.stop(vm.id, StopMode::Kill).await.unwrap();
        assert_eq!(hv.inspect(vm.id).await.unwrap(), None);
    }

    #[tokio::test]
    async fn unresponsive_vm_cannot_be_controlled_but_can_be_killed() {
        let hv = MockHypervisor::default();
        let vm = spec();
        hv.start(&vm, None).await.unwrap();
        let pid = hv.inspect(vm.id).await.unwrap().unwrap().pid;
        let mut rx = hv.subscribe();
        hv.set_unresponsive(vm.id, true);

        let unresponsive = ActualState {
            id: vm.id,
            pid,
            status: RuntimeStatus::Other("unresponsive".into()),
        };
        assert_eq!(hv.inspect(vm.id).await.unwrap(), Some(unresponsive.clone()));
        assert_eq!(hv.list().await.unwrap(), vec![unresponsive]);
        assert!(matches!(
            hv.start(&vm, None).await,
            Err(DriverError::Timeout(_))
        ));
        assert!(matches!(
            hv.stop(vm.id, StopMode::Acpi).await,
            Err(DriverError::Timeout(_))
        ));

        // 다시 붙을 수 있게 되면 그대로 돌고 있다.
        hv.set_unresponsive(vm.id, false);
        hv.start(&vm, None).await.unwrap();
        let st = hv.inspect(vm.id).await.unwrap().unwrap();
        assert_eq!((st.pid, st.status), (pid, RuntimeStatus::Running));

        // 강제 종료는 프로세스를 죽이므로 종료 이벤트가 없다.
        hv.set_unresponsive(vm.id, true);
        hv.stop(vm.id, StopMode::Force).await.unwrap();
        assert_eq!(hv.inspect(vm.id).await.unwrap(), None);
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn records_restore_tag_of_each_launch() {
        let hv = MockHypervisor::default();
        let vm = spec();
        hv.start(&vm, Some("s1")).await.unwrap();
        // 이미 실행 중이면 새로 띄우지 않으므로 기록하지 않는다.
        hv.start(&vm, None).await.unwrap();
        hv.stop(vm.id, StopMode::Force).await.unwrap();
        hv.start(&vm, None).await.unwrap();
        assert_eq!(
            hv.launches(),
            vec![(vm.id, Some("s1".to_string())), (vm.id, None)]
        );
    }

    #[tokio::test]
    async fn snapshot_ops_need_a_running_vm() {
        let hv = MockHypervisor::default();
        let vm = spec();
        for res in [
            hv.snapshot_save(vm.id, "s", true, false).await.map(drop),
            hv.snapshot_delete(vm.id, "s").await,
            hv.block_resize(vm.id, 0, 1 << 30).await,
            hv.pause(vm.id).await,
            hv.resume(vm.id).await,
        ] {
            assert!(matches!(res, Err(DriverError::NotRunning(_))), "{res:?}");
        }

        hv.start(&vm, None).await.unwrap();
        hv.snapshot_save(vm.id, "mem", true, false).await.unwrap();
        hv.snapshot_save(vm.id, "disk", false, false).await.unwrap();
        hv.snapshot_delete(vm.id, "mem").await.unwrap();
        // 없는 태그를 지워도 성공한다.
        hv.snapshot_delete(vm.id, "mem").await.unwrap();
        assert_eq!(hv.snapshots(vm.id), vec![("disk".to_string(), false)]);
        hv.block_resize(vm.id, 1, 2 << 30).await.unwrap();
        assert_eq!(hv.disk_size(vm.id, 1), Some(2 << 30));
        assert_eq!(hv.disk_size(vm.id, 0), None);
        hv.pause(vm.id).await.unwrap();
        assert!(hv.is_paused(vm.id));
        let state = hv.inspect(vm.id).await.unwrap().unwrap();
        assert_eq!(state.status, RuntimeStatus::Paused);
        hv.resume(vm.id).await.unwrap();
        assert!(!hv.is_paused(vm.id));
        let state = hv.inspect(vm.id).await.unwrap().unwrap();
        assert_eq!(state.status, RuntimeStatus::Running);

        // QMP로 다룰 수 없는 VM은 다시 시도할 수 있는 오류로 끝난다.
        hv.set_unresponsive(vm.id, true);
        let err = hv
            .snapshot_save(vm.id, "x", false, false)
            .await
            .unwrap_err();
        assert!(err.is_transient(), "{err:?}");
    }

    #[tokio::test]
    async fn injected_snapshot_failure_applies_once() {
        let hv = MockHypervisor::default();
        let vm = spec();
        hv.start(&vm, None).await.unwrap();
        // 저장은 태그를 남긴 채 실패한다.
        hv.fail_next_snapshot(DriverError::StartFailed("boom".into()));
        assert!(hv.snapshot_save(vm.id, "s", true, false).await.is_err());
        assert_eq!(hv.snapshots(vm.id), vec![("s".to_string(), true)]);
        hv.fail_next_snapshot(DriverError::StartFailed("boom".into()));
        assert!(hv.snapshot_delete(vm.id, "s").await.is_err());
        assert_eq!(hv.snapshots(vm.id).len(), 1);
        hv.snapshot_delete(vm.id, "s").await.unwrap();
        assert!(hv.snapshots(vm.id).is_empty());
    }

    /// qcow2 디스크 하나와 raw 디스크 하나를 가진 VM
    fn spec_with_disks() -> VmRuntimeSpec {
        use orbivisor_types::runtime::{DiskKind, RuntimeDisk};
        use orbivisor_types::vm::DiskBus;
        let disk = |format| RuntimeDisk {
            shared: false,
            secrets: Default::default(),
            read_only: false,
            serial: None,
            wwn: None,
            path: PathBuf::from("/p/d"),
            kind: DiskKind::File,
            rbd: None,
            format,
            bus: DiskBus::VirtioBlk,
            boot_order: None,
            discard: false,
        };
        VmRuntimeSpec {
            disks: vec![disk(ImageFormat::Qcow2), disk(ImageFormat::Raw)],
            ..spec()
        }
    }

    fn names(hv: &MockHypervisor, id: Uuid) -> Vec<Vec<String>> {
        hv.bitmaps(id)
            .iter()
            .map(|d| d.iter().map(|b| b.name.clone()).collect())
            .collect()
    }

    fn targets() -> Vec<BackupTarget> {
        (0..2)
            .map(|i| BackupTarget {
                node: format!("disk{i}"),
                path: PathBuf::from(format!("/b/disk{i}.qcow2.part")),
                size: 1 << 30,
            })
            .collect()
    }

    /// 가짜 fleecing: 부모가 있으면 그 비트맵이 있어야 하고 새 비트맵을 만들며, 내보내기를 NBD로 읽고(부모 문맥 포함)
    /// 끝나면 성공은 부모를, 실패는 새 비트맵을 지운다.
    #[tokio::test]
    async fn fleecing_serves_the_images_and_moves_the_bitmaps() {
        use orbivisor_store::nbd::{NbdClient, STATE_DIRTY};
        let hv = MockHypervisor::default();
        let vm = spec_with_disks();
        let req = |parent: Option<&str>, bitmap: &str| FleeceRequest {
            run: Uuid::now_v7(),
            parent: parent.map(str::to_string),
            bitmap: bitmap.into(),
            quiesce: false,
            reserve_min: 0,
            min_free: 0,
        };
        assert!(matches!(
            hv.fleece_begin(vm.id, &req(None, "opl-a")).await,
            Err(DriverError::NotRunning(_))
        ));
        hv.start(&vm, None).await.unwrap();
        hv.set_fleece_images(vm.id, vec![vec![7; 8192], vec![0; 4096]]);
        hv.set_fleece_dirty(vm.id, vec![vec![(4096, 512)], vec![]]);
        // 부모 비트맵이 없다.
        assert!(matches!(
            hv.fleece_begin(vm.id, &req(Some("opl-a"), "opl-b")).await,
            Err(DriverError::Backup(_))
        ));
        let first = req(None, "opl-a");
        let ex = hv.fleece_begin(vm.id, &first).await.unwrap();
        assert_eq!(ex.disks.len(), 2);
        assert_eq!(ex.disks[0].dirty_context, None);
        let mut c = NbdClient::connect(&ex.socket, "disk0", &[]).await.unwrap();
        assert_eq!(c.read(0, 8192).await.unwrap(), vec![7; 8192]);
        hv.fleece_end(vm.id, &first, true).await.unwrap();
        assert!(hv.open_fleeces().is_empty());
        assert!(!ex.socket.exists());

        let second = req(Some("opl-a"), "opl-b");
        let ex = hv.fleece_begin(vm.id, &second).await.unwrap();
        let ctx = ex.disks[0].dirty_context.clone().unwrap();
        let mut c = NbdClient::connect(&ex.socket, "disk0", &[&ctx])
            .await
            .unwrap();
        let dirty = c.extents(&ctx, 0, 8192).await.unwrap();
        assert_eq!(dirty[1].flags, STATE_DIRTY);
        assert_eq!(dirty[1].length, 512);
        // 실패: 새 비트맵만 지운다.
        hv.fleece_end(vm.id, &second, false).await.unwrap();
        let names = |disks: Vec<DiskBitmaps>| {
            disks[0]
                .bitmaps
                .iter()
                .map(|b| b.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(hv.backup_bitmaps(vm.id).await.unwrap()), ["opl-a"]);
        // 성공: 부모를 지운다.
        let third = req(Some("opl-a"), "opl-c");
        hv.fleece_begin(vm.id, &third).await.unwrap();
        hv.fleece_end(vm.id, &third, true).await.unwrap();
        assert_eq!(names(hv.backup_bitmaps(vm.id).await.unwrap()), ["opl-c"]);
        let calls = hv.fleece_calls();
        assert_eq!(calls.iter().filter(|c| c.2.is_none()).count(), 5);
        hv.fail_next_fleece(DriverError::Backup("x".into()));
        assert!(hv.fleece_begin(vm.id, &req(None, "opl-d")).await.is_err());
    }

    #[tokio::test]
    async fn bitmaps_follow_backups_and_only_persistent_ones_survive_a_restart() {
        let hv = MockHypervisor::default();
        let vm = spec_with_disks();
        for res in [
            hv.add_bitmaps(vm.id, "opl-a").await,
            hv.remove_bitmaps(vm.id, None).await,
            hv.snapshot_save_with_bitmap(vm.id, "t", "opl-a", false)
                .await
                .map(drop),
            hv.incremental_backup(vm.id, "opl-a", "opl-b", &targets(), false)
                .await
                .map(drop),
            hv.clear_backup_leftovers(vm.id).await,
        ] {
            assert!(matches!(res, Err(DriverError::NotRunning(_))), "{res:?}");
        }
        assert_eq!(hv.leftover_clears(), [vm.id]);
        assert!(hv.backup_bitmaps(vm.id).await.is_err());

        hv.start(&vm, None).await.unwrap();
        // 전체 백업: 스냅샷과 비트맵을 한 시점에. qcow2 디스크의 비트맵만 persistent다.
        hv.snapshot_save_with_bitmap(vm.id, "t", "opl-a", false)
            .await
            .unwrap();
        assert_eq!(hv.snapshots(vm.id), [("t".to_string(), false)]);
        let disks = hv.backup_bitmaps(vm.id).await.unwrap();
        assert_eq!(disks.len(), 2);
        assert_eq!(disks[1].node, "disk1");
        let a = &disks[0].bitmaps[0];
        assert_eq!(
            (a.name.as_str(), a.recording, a.inconsistent, a.persistent),
            ("opl-a", true, false, true)
        );
        assert!(!disks[1].bitmaps[0].persistent);
        // 같은 이름은 다시 만들 수 없다.
        assert!(hv.add_bitmaps(vm.id, "opl-a").await.is_err());

        // 증분: 성공하면 새 비트맵만 남는다.
        hv.incremental_backup(vm.id, "opl-a", "opl-b", &targets(), false)
            .await
            .unwrap();
        assert_eq!(names(&hv, vm.id), [["opl-b"], ["opl-b"]]);
        // 실패하면 그대로다.
        hv.fail_next_incremental(DriverError::Qmp(QmpError::JobFailed {
            id: "opl-backup-0".into(),
            error: "No space left on device".into(),
        }));
        assert!(
            hv.incremental_backup(vm.id, "opl-b", "opl-c", &targets(), false)
                .await
                .is_err()
        );
        assert_eq!(names(&hv, vm.id), [["opl-b"], ["opl-b"]]);
        // 없는 비트맵, 디스크와 맞지 않는 대상, inconsistent 비트맵은 실패한다.
        assert!(
            hv.incremental_backup(vm.id, "opl-x", "opl-c", &targets(), false)
                .await
                .is_err()
        );
        assert!(
            hv.incremental_backup(vm.id, "opl-b", "opl-c", &targets()[..1], false)
                .await
                .is_err()
        );
        hv.set_bitmap_inconsistent(vm.id, 1, "opl-b");
        assert!(hv.backup_bitmaps(vm.id).await.unwrap()[1].bitmaps[0].inconsistent);
        assert!(
            hv.incremental_backup(vm.id, "opl-b", "opl-c", &targets(), false)
                .await
                .is_err()
        );
        assert_eq!(names(&hv, vm.id), [["opl-b"], ["opl-b"]]);
        // 꺼진 VM에 부른 것까지 모두 기록한다.
        let calls = hv.incremental_backups();
        assert_eq!(calls.len(), 6);
        assert_eq!(calls[1], (vm.id, "opl-a".into(), "opl-b".into(), targets()));

        // 백업 비트맵 중 keep만 남긴다. 복제 비트맵과 opl이 만들지 않은 비트맵은 건드리지 않는다.
        let old = orbivisor_types::backup::bitmap_name(Uuid::now_v7());
        let keep = orbivisor_types::backup::bitmap_name(Uuid::now_v7());
        let repl = orbivisor_types::replication::replica_bitmap(Uuid::now_v7(), Uuid::now_v7());
        let user = BitmapInfo {
            name: "user".into(),
            recording: true,
            inconsistent: false,
            persistent: false,
            count: 0,
        };
        let mut with_old = hv.bitmaps(vm.id)[0].clone();
        with_old[0].name = old;
        hv.set_bitmaps(vm.id, vec![with_old, vec![user]]);
        hv.add_bitmaps(vm.id, &keep).await.unwrap();
        hv.add_bitmaps(vm.id, &repl).await.unwrap();
        hv.remove_bitmaps(vm.id, Some(&keep)).await.unwrap();
        let (k, r) = (keep.as_str(), repl.as_str());
        assert_eq!(names(&hv, vm.id), [vec![k, r], vec!["user", k, r]]);
        // 이름을 준 것만 지운다(없는 이름은 건너뛴다).
        hv.remove_named_bitmaps(vm.id, &[repl.clone(), "opl-none".into()])
            .await
            .unwrap();
        assert_eq!(names(&hv, vm.id), [vec![k], vec!["user", k]]);

        // 껐다 켜면 persistent인 것(qcow2 디스크)만 남는다.
        hv.stop(vm.id, StopMode::Force).await.unwrap();
        assert_eq!(names(&hv, vm.id), [vec![k], vec![]]);
        assert!(
            hv.remove_named_bitmaps(vm.id, std::slice::from_ref(&keep))
                .await
                .is_err()
        );
        hv.start(&vm, None).await.unwrap();
        let disks = hv.backup_bitmaps(vm.id).await.unwrap();
        assert_eq!(disks[0].bitmaps[0].name, keep);
        assert!(disks[1].bitmaps.is_empty());
        hv.crash(vm.id);
        assert_eq!(names(&hv, vm.id), [vec![k], vec![]]);
    }

    fn replica_target(disk: usize, base: Option<&str>) -> ReplicaDiskTarget {
        ReplicaDiskTarget {
            disk,
            host: "10.0.0.2".into(),
            port: 60000,
            export: format!("v{disk}"),
            tls_hostname: "node-b".into(),
            base: base.map(str::to_string),
        }
    }

    fn replicate(bitmap: &str, targets: Vec<ReplicaDiskTarget>) -> ReplicateRequest {
        ReplicateRequest {
            targets,
            bitmap: bitmap.into(),
            speed: None,
            stall: Duration::from_secs(600),
            progress: None,
            quiesce: false,
        }
    }

    /// 복제 회차: 전체는 디스크마다 [`MOCK_MIRROR_BYTES`], 증분은 [`MOCK_INCREMENT_BYTES`]다. 새 비트맵은 대상
    /// 디스크에만 생기고 기준 비트맵은 그대로다. 실패하면(주입, 없는 기준 비트맵) 새 비트맵이 없다.
    #[tokio::test]
    async fn replication_adds_its_bitmap_to_the_target_disks_only() {
        let hv = MockHypervisor::default();
        let vm = spec_with_disks();
        assert!(
            hv.replicate_disks(
                vm.id,
                &replicate("opl-repl-1", vec![replica_target(0, None)])
            )
            .await
            .is_err()
        );
        hv.start(&vm, None).await.unwrap();

        let (tx, rx) = tokio::sync::watch::channel(MirrorProgress::default());
        let mut req = replicate("opl-repl-1", vec![replica_target(0, None)]);
        req.progress = Some(tx);
        assert_eq!(
            hv.replicate_disks(vm.id, &req).await.unwrap(),
            (MOCK_MIRROR_BYTES, Quiesced::No)
        );
        assert_eq!(rx.borrow().done_bytes, MOCK_MIRROR_BYTES);
        assert_eq!(names(&hv, vm.id), [vec!["opl-repl-1"], vec![]]);
        assert!(hv.bitmaps(vm.id)[0][0].persistent);

        let req = replicate(
            "opl-repl-2",
            vec![
                replica_target(0, Some("opl-repl-1")),
                replica_target(1, None),
            ],
        );
        assert_eq!(
            hv.replicate_disks(vm.id, &req).await.unwrap().0,
            MOCK_INCREMENT_BYTES + MOCK_MIRROR_BYTES
        );
        assert_eq!(
            names(&hv, vm.id),
            [vec!["opl-repl-1", "opl-repl-2"], vec!["opl-repl-2"]]
        );

        hv.fail_next_replicate("link down");
        let req = replicate("opl-repl-3", vec![replica_target(0, Some("opl-repl-2"))]);
        let err = hv.replicate_disks(vm.id, &req).await.unwrap_err();
        assert!(
            matches!(&err, DriverError::Replication(m) if m == "link down"),
            "{err:?}"
        );
        let req = replicate("opl-repl-3", vec![replica_target(1, Some("opl-repl-1"))]);
        assert!(hv.replicate_disks(vm.id, &req).await.is_err());
        let req = replicate("opl-repl-3", vec![replica_target(2, None)]);
        assert!(hv.replicate_disks(vm.id, &req).await.is_err());
        assert_eq!(
            names(&hv, vm.id),
            [vec!["opl-repl-1", "opl-repl-2"], vec!["opl-repl-2"]]
        );
        let calls = hv.replications();
        let bytes: Vec<Option<u64>> = calls.iter().map(|c| c.bytes).collect();
        assert_eq!(
            bytes,
            [
                None,
                Some(MOCK_MIRROR_BYTES),
                Some(MOCK_INCREMENT_BYTES + MOCK_MIRROR_BYTES),
                None,
                None,
                None
            ]
        );
        assert_eq!(calls[2].targets[0].base.as_deref(), Some("opl-repl-1"));

        // 멈춘 회차는 놓아줄 때 끝난다.
        hv.hold_next_replicate();
        let req = replicate("opl-repl-4", vec![replica_target(1, None)]);
        let (held, ()) = tokio::join!(hv.replicate_disks(vm.id, &req), async {
            hv.replicate_held().await;
            assert_eq!(hv.replications().len(), 6);
            hv.release_replicate();
        });
        assert_eq!(held.unwrap().0, MOCK_MIRROR_BYTES);
    }

    /// 받는 QEMU: 회차마다 하나, 끝내기 실패는 받는 QEMU를 남기고, 끄기는 없어도 성공한다.
    #[tokio::test]
    async fn replica_receivers_are_kept_per_run() {
        let hv = MockHypervisor::default();
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let export = ReceiverExport {
            secret: None,
            name: "v".into(),
            source: crate::storage::DiskLocation::Path(
                "/p/v.qcow2".into(),
                orbivisor_types::runtime::DiskKind::File,
            ),
            format: ImageFormat::Qcow2,
            overlay: None,
        };
        let exports = vec![export];
        assert_eq!(
            hv.start_replica_receiver(a, &exports, "10.0.0.2", 60000..=60099)
                .await
                .unwrap(),
            60000
        );
        assert!(
            hv.start_replica_receiver(a, &exports, "10.0.0.2", 60000..=60099)
                .await
                .is_err()
        );
        hv.fail_next_receiver_start(DriverError::StartFailed("boom".into()));
        assert!(
            hv.start_replica_receiver(b, &exports, "10.0.0.2", 60000..=60099)
                .await
                .is_err()
        );
        assert_eq!(hv.replica_receivers().await.unwrap(), [a]);
        assert_eq!(hv.receivers()[&a], exports);

        hv.fail_next_receiver_finish(DriverError::Timeout("QMP blockdev-del"));
        assert!(hv.finish_replica_receiver(a).await.is_err());
        assert_eq!(hv.replica_receivers().await.unwrap(), [a]);
        hv.finish_replica_receiver(a).await.unwrap();
        assert!(hv.finish_replica_receiver(a).await.is_err());
        hv.start_replica_receiver(b, &exports, "10.0.0.2", 60000..=60099)
            .await
            .unwrap();
        hv.stop_replica_receiver(b).await.unwrap();
        hv.stop_replica_receiver(b).await.unwrap();
        assert!(hv.replica_receivers().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn failed_snapshot_with_bitmap_adds_no_bitmap() {
        let hv = MockHypervisor::default();
        let vm = spec_with_disks();
        hv.start(&vm, None).await.unwrap();
        hv.fail_next_snapshot(DriverError::Timeout("QMP transaction"));
        assert!(
            hv.snapshot_save_with_bitmap(vm.id, "t", "opl-a", false)
                .await
                .is_err()
        );
        assert_eq!(names(&hv, vm.id), [Vec::<String>::new(), vec![]]);
    }

    fn target() -> MigrateTarget {
        MigrateTarget {
            host: "10.0.0.2".into(),
            port: 60000,
            tls_hostname: "10.0.0.2".into(),
        }
    }

    fn opts() -> MigrateOptions {
        MigrateOptions {
            bandwidth: None,
            timeout: Duration::from_secs(60),
            switchover_mirrors: false,
            switchover_catch_up: None,
            devices: None,
            before_switchover: None,
        }
    }

    /// 원본 노드와 대상 노드의 하이퍼바이저로 한 번의 마이그레이션을 흉내 낸다.
    #[tokio::test]
    async fn migration_between_two_mocks() {
        let (src, dst) = (MockHypervisor::default(), MockHypervisor::default());
        let vm = spec();
        let task = Uuid::now_v7();
        assert_eq!(src.qemu_version().await.unwrap(), MOCK_QEMU_VERSION);
        assert!(matches!(
            src.running_qemu_version(vm.id).await,
            Err(DriverError::NotRunning(_))
        ));
        src.start(&vm, None).await.unwrap();
        assert_eq!(
            src.running_qemu_version(vm.id).await.unwrap(),
            dst.qemu_version().await.unwrap()
        );

        let mut events = dst.subscribe();
        let port = dst
            .start_incoming(&vm, task, "10.0.0.2", 60000..=60099, &[], None)
            .await
            .unwrap();
        assert_eq!(
            port,
            IncomingPorts {
                migration: 60000,
                nbd: None
            }
        );
        assert_eq!(events.recv().await.unwrap().kind, EventKind::Started);
        assert!(dst.is_incoming(vm.id));
        assert_eq!(dst.list_incoming().await.unwrap(), vec![(vm.id, task)]);
        let status = |hv: &MockHypervisor| {
            let st = hv.state.lock().unwrap();
            st.vms
                .get(&vm.id)
                .map(|&pid| MockHypervisor::state_of(&st, vm.id, pid).status)
        };
        assert_eq!(status(&dst), Some(inmigrate()));
        // 아직 받는 중이면 넘겨받을 수 없다.
        assert!(matches!(
            dst.finish_incoming(vm.id, None).await,
            Err(DriverError::Migration(_))
        ));
        // 이미 돌고 있는 VM은 받을 수 없다.
        assert!(matches!(
            src.start_incoming(&vm, task, "10.0.0.1", 60000..=60099, &[], None)
                .await,
            Err(DriverError::Migration(_))
        ));

        src.migrate(vm.id, &target(), &opts()).await.unwrap();
        assert_eq!(src.migrations(), vec![(vm.id, target())]);
        assert_eq!(status(&src), Some(postmigrate()));
        dst.incoming_wait(vm.id).await.unwrap();
        assert_eq!(status(&dst), Some(RuntimeStatus::Paused));
        dst.finish_incoming(vm.id, None).await.unwrap();
        assert_eq!(status(&dst), Some(RuntimeStatus::Running));
        assert!(!dst.is_incoming(vm.id));
        assert!(dst.list_incoming().await.unwrap().is_empty());
        // 두 번째 넘겨받기는 아무것도 하지 않는다.
        dst.finish_incoming(vm.id, None).await.unwrap();
        // 받는 중 표시가 없으면 기다릴 것이 없다.
        assert!(matches!(
            dst.incoming_wait(vm.id).await,
            Err(DriverError::Migration(_))
        ));

        // 돌고 있는 VM은 끄지 않는다.
        assert!(!dst.stop_migrated(vm.id).await.unwrap());
        assert!(src.stop_migrated(vm.id).await.unwrap());
        assert_eq!(src.inspect(vm.id).await.unwrap(), None);
        assert!(!src.stop_migrated(vm.id).await.unwrap());
    }

    #[tokio::test]
    async fn failed_migration_keeps_source_and_receiver_exits() {
        let (src, dst) = (MockHypervisor::default(), MockHypervisor::default());
        let vm = spec();
        let task = Uuid::now_v7();
        src.start(&vm, None).await.unwrap();
        src.fail_next_migrate(DriverError::Migration("Connection refused".into()));
        assert!(matches!(
            src.migrate(vm.id, &target(), &opts()).await,
            Err(DriverError::Migration(_))
        ));
        let state = src.inspect(vm.id).await.unwrap().unwrap();
        assert_eq!(state.status, RuntimeStatus::Running);

        // 받기에 실패한 QEMU는 크래시로 끝난다.
        dst.start_incoming(&vm, task, "10.0.0.2", 60000..=60099, &[], None)
            .await
            .unwrap();
        let mut events = dst.subscribe();
        dst.fail_next_incoming_wait(DriverError::Migration("TLS handshake failed".into()));
        assert!(dst.incoming_wait(vm.id).await.is_err());
        assert_eq!(events.recv().await.unwrap().kind, EventKind::Crashed);
        assert!(dst.list_incoming().await.unwrap().is_empty());

        // 시작 실패를 주입하면 받기도 실패한다.
        dst.fail_next_start(DriverError::StartFailed("boom".into()));
        assert!(matches!(
            dst.start_incoming(&vm, task, "10.0.0.2", 60000..=60099, &[], None)
                .await,
            Err(DriverError::StartFailed(_))
        ));
        assert_eq!(dst.inspect(vm.id).await.unwrap(), None);

        // 보낸 뒤 확정 전에 실패하면 원본을 이어서 실행한다.
        src.migrate(vm.id, &target(), &opts()).await.unwrap();
        assert_eq!(
            src.inspect(vm.id).await.unwrap().unwrap().status,
            postmigrate()
        );
        src.resume(vm.id).await.unwrap();
        assert_eq!(
            src.inspect(vm.id).await.unwrap().unwrap().status,
            RuntimeStatus::Running
        );
        assert!(!src.stop_migrated(vm.id).await.unwrap());

        // 받는 쪽에서 버전을 다르게 보이게 할 수 있다.
        dst.set_qemu_version("9.0.0");
        assert_eq!(dst.qemu_version().await.unwrap(), "9.0.0");
    }

    #[tokio::test]
    async fn cancelled_migration_does_not_complete_later() {
        let hv = MockHypervisor::default();
        let vm = spec();
        hv.start(&vm, None).await.unwrap();
        let status = |hv: &MockHypervisor| {
            let st = hv.state.lock().unwrap();
            MockHypervisor::state_of(&st, vm.id, st.vms[&vm.id]).status
        };
        // 끝을 기다리지 못한 마이그레이션은 보내는 중으로 남고, 나중에 끝나면 원본이 멈춘다.
        hv.fail_next_migrate_unfinished(DriverError::Timeout("QMP query-migrate"));
        assert!(hv.migrate(vm.id, &target(), &opts()).await.is_err());
        assert!(hv.is_outgoing(vm.id));
        assert_eq!(status(&hv), RuntimeStatus::Running);
        hv.complete_outgoing(vm.id);
        assert_eq!(status(&hv), postmigrate());
        hv.resume(vm.id).await.unwrap();

        // 취소하면 끝나지 않는다.
        hv.start_outgoing(vm.id);
        hv.cancel_migration(vm.id).await.unwrap();
        assert!(!hv.is_outgoing(vm.id));
        hv.complete_outgoing(vm.id);
        assert_eq!(status(&hv), RuntimeStatus::Running);
        // 보내는 중이 아니거나 없는 VM이면 아무것도 하지 않는다.
        hv.cancel_migration(vm.id).await.unwrap();
        hv.cancel_migration(Uuid::now_v7()).await.unwrap();

        // 취소하는 사이에 끝날 수 있다.
        hv.complete_on_cancel();
        hv.start_outgoing(vm.id);
        hv.cancel_migration(vm.id).await.unwrap();
        assert_eq!(status(&hv), postmigrate());
    }

    fn mirror_target(disk: usize, format: ImageFormat) -> MirrorTarget {
        MirrorTarget {
            disk,
            host: "10.0.0.2".into(),
            port: 60001,
            export: format!("disk{disk}"),
            tls_hostname: "10.0.0.2".into(),
            format,
        }
    }

    fn mirror_opts() -> (MirrorOptions, tokio::sync::watch::Receiver<MirrorProgress>) {
        let (tx, rx) = tokio::sync::watch::channel(MirrorProgress::default());
        let opts = MirrorOptions {
            cancel: None,
            speed: None,
            timeout: Duration::from_secs(60),
            stall: Duration::from_secs(600),
            progress: Some(tx),
        };
        (opts, rx)
    }

    /// 로컬 디스크 마이그레이션: 받는 쪽 내보내기와 NBD 포트, 미러 기록·가짜 진행률·비트맵 규칙,
    /// 스위치오버
    #[tokio::test]
    async fn local_disk_migration_between_two_mocks() {
        let (src, dst) = (MockHypervisor::default(), MockHypervisor::default());
        let vm = spec_with_disks();
        let task = Uuid::now_v7();
        src.start(&vm, None).await.unwrap();
        src.add_bitmaps(vm.id, "opl-a").await.unwrap();

        let ports = dst
            .start_incoming(&vm, task, "10.0.0.2", 60000..=60099, &[0, 1], None)
            .await
            .unwrap();
        assert_eq!(
            ports,
            IncomingPorts {
                migration: 60000,
                nbd: Some(60001)
            }
        );
        assert_eq!(dst.exports(vm.id), [0, 1]);

        // 미러 없이 스위치오버를 바라면 실패한다.
        let switchover = MigrateOptions {
            switchover_mirrors: true,
            switchover_catch_up: None,
            devices: None,
            before_switchover: None,
            ..opts()
        };
        assert!(src.migrate(vm.id, &target(), &switchover).await.is_err());

        // qcow2 디스크(disk0)를 raw로 옮기면 그 디스크의 opl- 비트맵을 지운다. raw 디스크(disk1)는 그대로.
        let targets = [
            mirror_target(0, ImageFormat::Raw),
            mirror_target(1, ImageFormat::Raw),
        ];
        let (mirror, rx) = mirror_opts();
        src.mirror_disks(vm.id, &targets, &mirror).await.unwrap();
        assert_eq!(src.mirrors(), vec![(vm.id, targets.to_vec())]);
        assert_eq!(src.mirroring(vm.id), [0, 1]);
        assert_eq!(
            *rx.borrow(),
            MirrorProgress {
                done_bytes: 2 * MOCK_MIRROR_BYTES,
                total_bytes: 2 * MOCK_MIRROR_BYTES
            }
        );
        let bitmaps = src.bitmaps(vm.id);
        assert!(bitmaps[0].is_empty(), "{bitmaps:?}");
        assert_eq!(bitmaps[1].len(), 1);

        src.migrate(vm.id, &target(), &switchover).await.unwrap();
        assert_eq!(src.switchovers(), [vm.id]);
        assert!(src.mirroring(vm.id).is_empty());
        dst.incoming_wait(vm.id).await.unwrap();
        dst.finish_incoming(vm.id, None).await.unwrap();
        assert!(dst.exports(vm.id).is_empty());
        assert!(src.stop_migrated(vm.id).await.unwrap());
    }

    /// 따라잡기: 기준 비트맵이 있어야 하고, 정한 패스 수만큼 한 것으로 하며 마지막 임시 비트맵을 남긴다. 스위치오버는
    /// 따라잡기를 끝내고, 받는 쪽 넘겨받기는 뒤집힌 복제의 비트맵을 만든다. 실패 주입·스위치오버 오류·되돌리기는
    /// 따라잡기를 남기지 않는다.
    #[tokio::test]
    async fn catch_up_between_two_mocks() {
        let (src, dst) = (MockHypervisor::default(), MockHypervisor::default());
        let vm = spec_with_disks();
        let task = Uuid::now_v7();
        src.start(&vm, None).await.unwrap();
        src.add_bitmaps(vm.id, "opl-repl-a").await.unwrap();
        dst.start_incoming(&vm, task, "10.0.0.2", 60000..=60099, &[0, 1], None)
            .await
            .unwrap();
        let targets = vec![
            mirror_target(0, ImageFormat::Qcow2),
            mirror_target(1, ImageFormat::Raw),
        ];
        let req = |base: Vec<Option<String>>| CatchUp {
            targets: targets.clone(),
            base,
            task,
            limit: 64 << 20,
            passes: 5,
            speed: None,
            stall: Duration::from_secs(600),
            timeout: Duration::from_secs(600),
            progress: None,
        };
        let missing = req(vec![Some("opl-nope".into()), None]);
        assert!(src.catch_up_disks(vm.id, &missing).await.is_err());
        src.fail_next_catch_up(DriverError::Migration("Connection reset by peer".into()));
        let good = req(vec![Some("opl-repl-a".into()), None]);
        assert!(src.catch_up_disks(vm.id, &good).await.is_err());
        assert_eq!(src.catching_up(vm.id), None);

        src.set_catch_up_passes(2);
        let state = src.catch_up_disks(vm.id, &good).await.unwrap();
        assert_eq!(
            state,
            CatchUpState {
                disks: vec![0, 1],
                bitmap: migration_bitmap(task, 2),
                passes: 2
            }
        );
        let calls = src.catch_ups();
        assert_eq!(calls.len(), 3);
        assert_eq!(
            calls[2].done,
            Some((
                2,
                MOCK_INCREMENT_BYTES + MOCK_MIRROR_BYTES + 2 * MOCK_INCREMENT_BYTES
            ))
        );
        assert!(
            src.bitmaps(vm.id)[1]
                .iter()
                .any(|b| b.name == state.bitmap && !b.persistent)
        );

        // 스위치오버 오류는 마이그레이션을 실패시키고 따라잡기를 남기지 않는다. 되돌리기는 임시 비트맵을 지운다.
        let switchover = MigrateOptions {
            switchover_catch_up: Some(state.clone()),
            devices: None,
            before_switchover: None,
            ..opts()
        };
        src.fail_next_switchover("Input/output error");
        let err = src
            .migrate(vm.id, &target(), &switchover)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("opl-catchup-0"), "{err}");
        assert!(src.migrate(vm.id, &target(), &switchover).await.is_err());
        src.cancel_migration(vm.id).await.unwrap();
        assert!(
            src.bitmaps(vm.id)
                .iter()
                .flatten()
                .all(|b| !b.name.starts_with("opl-mig-"))
        );

        src.catch_up_disks(vm.id, &good).await.unwrap();
        src.migrate(vm.id, &target(), &switchover).await.unwrap();
        assert_eq!(src.switchovers(), [vm.id]);
        assert_eq!(src.catching_up(vm.id), None);
        dst.incoming_wait(vm.id).await.unwrap();
        dst.finish_incoming(vm.id, Some("opl-repl-back"))
            .await
            .unwrap();
        let back = dst.bitmaps(vm.id);
        assert!(
            back[0]
                .iter()
                .any(|b| b.name == "opl-repl-back" && b.persistent)
        );
        assert!(
            back[1]
                .iter()
                .any(|b| b.name == "opl-repl-back" && !b.persistent)
        );
    }

    /// 미러 실패 주입: 복사 실패·정체는 미러를 남기지 않고, 스위치오버의 미러 오류는 마이그레이션을
    /// 실패시키고 원본은 돈다. 되돌리기(`cancel_migration`)와 VM 끄기는 남은 미러를 치운다.
    #[tokio::test]
    async fn mirror_failures_leave_the_source_running() {
        let hv = MockHypervisor::default();
        let vm = spec_with_disks();
        let targets = [mirror_target(1, ImageFormat::Raw)];
        let (mirror, _rx) = mirror_opts();
        assert!(matches!(
            hv.mirror_disks(vm.id, &targets, &mirror).await,
            Err(DriverError::NotRunning(_))
        ));
        hv.start(&vm, None).await.unwrap();

        hv.fail_next_mirror(DriverError::Migration("Connection reset by peer".into()));
        assert!(hv.mirror_disks(vm.id, &targets, &mirror).await.is_err());
        assert!(hv.mirroring(vm.id).is_empty());
        hv.stall_next_mirror();
        let err = hv.mirror_disks(vm.id, &targets, &mirror).await.unwrap_err();
        assert_eq!(
            err.to_string(),
            "migration failed: disk copy made no progress for 10m"
        );
        assert!(hv.mirroring(vm.id).is_empty());
        assert_eq!(hv.mirrors().len(), 3);

        let switchover = MigrateOptions {
            switchover_mirrors: true,
            switchover_catch_up: None,
            devices: None,
            before_switchover: None,
            ..opts()
        };
        hv.mirror_disks(vm.id, &targets, &mirror).await.unwrap();
        hv.fail_next_switchover("Input/output error");
        let err = hv.migrate(vm.id, &target(), &switchover).await.unwrap_err();
        assert_eq!(
            err.to_string(),
            "migration failed: disk mirror opl-mirror-1 failed: Input/output error"
        );
        assert!(hv.mirroring(vm.id).is_empty());
        assert!(hv.switchovers().is_empty());
        let state = hv.inspect(vm.id).await.unwrap().unwrap();
        assert_eq!(state.status, RuntimeStatus::Running);

        // 메모리 단계가 실패하면 미러가 남고, 되돌리기가 치운다.
        hv.mirror_disks(vm.id, &targets, &mirror).await.unwrap();
        hv.fail_next_migrate(DriverError::Migration("Connection refused".into()));
        assert!(hv.migrate(vm.id, &target(), &switchover).await.is_err());
        assert_eq!(hv.mirroring(vm.id), [1]);
        hv.cancel_migration(vm.id).await.unwrap();
        assert!(hv.mirroring(vm.id).is_empty());

        hv.mirror_disks(vm.id, &targets, &mirror).await.unwrap();
        hv.clear_backup_leftovers(vm.id).await.unwrap();
        assert!(hv.mirroring(vm.id).is_empty());
        hv.mirror_disks(vm.id, &targets, &mirror).await.unwrap();
        hv.crash(vm.id);
        assert!(hv.mirroring(vm.id).is_empty());
    }

    #[tokio::test]
    async fn crash_and_guest_shutdown_emit_events() {
        let hv = MockHypervisor::default();
        let (a, b) = (spec(), spec());
        hv.start(&a, None).await.unwrap();
        hv.start(&b, None).await.unwrap();
        let mut rx = hv.subscribe();
        hv.crash(a.id);
        hv.guest_shutdown(b.id);
        assert_eq!(
            rx.recv().await.unwrap(),
            HypervisorEvent {
                id: a.id,
                kind: EventKind::Crashed
            }
        );
        assert_eq!(
            rx.recv().await.unwrap(),
            HypervisorEvent {
                id: b.id,
                kind: EventKind::Stopped {
                    guest_initiated: true
                }
            }
        );
        assert!(hv.list().await.unwrap().is_empty());
    }

    fn disk(format: ImageFormat) -> RuntimeDisk {
        RuntimeDisk {
            shared: false,
            secrets: Default::default(),
            read_only: false,
            serial: None,
            wwn: None,
            path: "/pools/a/d.qcow2".into(),
            kind: orbivisor_types::runtime::DiskKind::File,
            rbd: None,
            format,
            bus: DiskBus::VirtioBlk,
            boot_order: None,
            discard: false,
        }
    }

    /// 핫플러그 배치로 켠 VM: 켤 때 vCPU 2개·실행 중 붙인 vCPU 하나, virtio-mem 3072 MiB 중 1024 꽂음, 디스크 둘
    /// (둘째는 실행 중 붙여 `hp2`), NIC 하나
    fn hot_spec() -> VmRuntimeSpec {
        VmRuntimeSpec {
            cpu: CpuSpec {
                emulator: None,
                policy: Default::default(),
                thread_policy: None,
                flags: Vec::new(),
                sockets: 1,
                cores: 2,
                model: CpuModel::Max,
                max_vcpus: Some(8),
            },
            memory_mib: 1024,
            disks: vec![disk(ImageFormat::Qcow2), disk(ImageFormat::Qcow2)],
            nics: vec![RuntimeNic {
                mac: "52:54:00:12:34:56".parse().unwrap(),
                model: orbivisor_types::vm::NicModel::Virtio,
                queues: 1,
                backend: orbivisor_types::runtime::NicBackend::User,
            }],
            hotplug: Some(orbivisor_types::runtime::HotplugLayout {
                disk_slots: Vec::new(),
                scsi_controller: false,
                vcpus: 3,
                max_memory_mib: 4096,
                plugged_mib: 1024,
                ports: orbivisor_types::runtime::HOTPLUG_PORTS,
                boot_disks: 1,
                boot_nics: 1,
                disk_ports: vec![2],
                nic_ports: vec![],
            }),
            ..spec()
        }
    }

    /// 켤 때 배치에서 vCPU·virtio-mem·장치를 정하고 핫플러그 호출이 실제 QEMU처럼 바꾼다(켤 때 단 장치는 뗄 수 없고,
    /// 쓰는 포트에는 붙일 수 없다). 끄면 사라진다.
    #[tokio::test]
    async fn hotplug_state_starts_from_the_layout_and_follows_the_calls() {
        let hv = MockHypervisor::default();
        let vm = hot_spec();
        let t = Duration::from_millis(1);
        hv.start(&vm, None).await.unwrap();
        assert_eq!(hv.launch_specs(), std::slice::from_ref(&vm));
        assert_eq!(hv.vcpus(vm.id), Some(3));
        assert_eq!(hv.plugged_mib(vm.id), Some(1024));
        assert_eq!(hv.devices(vm.id), ["disk0-dev", "disk1-dev", "nic0"]);

        assert_eq!(
            hv.set_vcpus(vm.id, &vm.cpu, 3, 5, t).await.unwrap().reached,
            5
        );
        assert!(hv.set_vcpus(vm.id, &vm.cpu, 5, 1, t).await.is_err());
        assert_eq!(hv.set_memory(vm.id, 3072, t).await.unwrap(), 3072);
        assert!(hv.set_memory(vm.id, 3074, t).await.is_err());
        // 포트 2는 실행 중 붙인 디스크가 쓴다.
        assert!(
            hv.add_disk(vm.id, 2, &disk(ImageFormat::Raw), 2)
                .await
                .is_err()
        );
        hv.add_disk(vm.id, 2, &disk(ImageFormat::Raw), 0)
            .await
            .unwrap();
        assert!(hv.remove_disk(vm.id, 0, t).await.is_err());
        hv.add_nic(vm.id, 1, &vm.nics[0], 1).await.unwrap();
        assert_eq!(
            hv.devices(vm.id),
            ["disk0-dev", "disk1-dev", "disk2-dev", "nic0", "nic1"]
        );
        assert_eq!(hv.backup_bitmaps(vm.id).await.unwrap().len(), 3);

        // 게스트가 내려 주지 않으면 떼기·줄이기는 그대로다(늘리기는 된다).
        hv.hold_unplug(vm.id, true);
        assert!(!hv.remove_disk(vm.id, 2, t).await.unwrap());
        assert!(!hv.remove_nic(vm.id, 1, t).await.unwrap());
        assert_eq!(
            hv.set_vcpus(vm.id, &vm.cpu, 5, 2, t).await.unwrap().reached,
            5
        );
        assert_eq!(hv.set_memory(vm.id, 0, t).await.unwrap(), 3072);
        assert_eq!(hv.devices(vm.id).len(), 5);
        hv.hold_unplug(vm.id, false);
        assert!(hv.remove_disk(vm.id, 2, t).await.unwrap());
        assert!(hv.remove_nic(vm.id, 1, t).await.unwrap());
        // 이미 없는 장치는 뗀 것이다.
        assert!(hv.remove_nic(vm.id, 1, t).await.unwrap());
        assert_eq!(
            hv.set_vcpus(vm.id, &vm.cpu, 5, 2, t).await.unwrap().reached,
            2
        );
        assert_eq!(hv.backup_bitmaps(vm.id).await.unwrap().len(), 2);

        // 주입한 실패는 아무것도 바꾸지 않는다.
        hv.fail_next_hotplug("boom");
        let err = hv.add_nic(vm.id, 1, &vm.nics[0], 1).await.unwrap_err();
        assert!(err.to_string().contains("boom"), "{err}");
        assert_eq!(hv.devices(vm.id), ["disk0-dev", "disk1-dev", "nic0"]);
        assert_eq!(hv.hotplug_calls().len(), 17);
        assert_eq!(
            hv.hotplug_calls()[0],
            HotplugCall::SetVcpus {
                id: vm.id,
                from: 3,
                to: 5
            }
        );

        hv.stop(vm.id, StopMode::Force).await.unwrap();
        assert_eq!(hv.vcpus(vm.id), None);
        assert!(hv.devices(vm.id).is_empty());
        assert!(matches!(
            hv.add_nic(vm.id, 1, &vm.nics[0], 1).await,
            Err(DriverError::NotRunning(_))
        ));
    }

    /// 배치 없이 켠 VM은 vCPU가 `sockets × cores`이고 virtio-mem·루트 포트가 없다. 받는 쪽 스펙도 남는다.
    /// 이미 붙은 장치는 그대로 두고 `AlreadyPresent`다. 보내기 전 확인은 디스크·NIC 장치만 견준다.
    #[tokio::test]
    async fn present_devices_and_the_device_check() {
        let hv = MockHypervisor::default();
        let vm = hot_spec();
        hv.start(&vm, None).await.unwrap();
        let ids = |l: &[&str]| l.iter().map(|d| d.to_string()).collect::<Vec<_>>();
        hv.check_devices(vm.id, &ids(&["disk0-dev", "disk1-dev", "nic0", "cpu2"]))
            .await
            .unwrap();
        assert!(matches!(
            hv.check_devices(vm.id, &ids(&["disk0-dev", "nic0"])).await,
            Err(DriverError::Migration(_))
        ));
        let added = hv.add_disk(vm.id, 2, &disk(ImageFormat::Qcow2), 0).await;
        assert_eq!(added.unwrap(), AddOutcome::Added);
        let again = hv.add_disk(vm.id, 2, &disk(ImageFormat::Qcow2), 1).await;
        assert_eq!(again.unwrap(), AddOutcome::AlreadyPresent);
        assert_eq!(hv.devices(vm.id).len(), 4);
    }

    #[tokio::test]
    async fn a_vm_without_a_layout_has_nothing_to_hotplug() {
        let hv = MockHypervisor::default();
        let vm = VmRuntimeSpec {
            hotplug: None,
            ..hot_spec()
        };
        hv.start(&vm, None).await.unwrap();
        assert_eq!(hv.vcpus(vm.id), Some(2));
        assert_eq!(hv.plugged_mib(vm.id), Some(0));
        let t = Duration::from_millis(1);
        let err = hv.set_memory(vm.id, 128, t).await.unwrap_err();
        assert!(err.to_string().contains("vmem0-dev"), "{err}");
        assert!(
            hv.add_disk(vm.id, 2, &disk(ImageFormat::Raw), 0)
                .await
                .is_err()
        );
        assert_eq!(
            hv.hotplug_caps().await,
            NodeHotplug {
                cpu: true,
                memory: true,
                memory_prealloc: true
            }
        );
        hv.set_hotplug_caps(NodeHotplug::default());
        assert_eq!(hv.hotplug_caps().await, NodeHotplug::default());

        let incoming = hot_spec();
        hv.start_incoming(&incoming, Uuid::now_v7(), "127.0.0.1", 1..=2, &[], None)
            .await
            .unwrap();
        assert_eq!(hv.incoming_specs(), std::slice::from_ref(&incoming));
        assert_eq!(hv.vcpus(incoming.id), Some(3));
    }

    /// CD-ROM 드라이브 둘(하나는 빈)과 씨앗을 단 VM: 매체·씨앗을 기록하고 장치 목록·장치 확인에 드러낸다. 매체를
    /// 바꾸고 빼면 기록이 바뀌고, 없는 드라이브는 오류다. 꺼지면 사라진다.
    #[tokio::test]
    async fn cdrom_media_and_the_seed_are_recorded() {
        use orbivisor_types::runtime::RuntimeCdrom;

        let hv = MockHypervisor::default();
        let seed = CloudInitSeed {
            instance_id: "iid-1".into(),
            meta_data: "m".into(),
            user_data: "u".into(),
            vendor_data: None,
            network_config: None,
        };
        let medium = |p: &str| RuntimeMedium { path: p.into() };
        let vm = VmRuntimeSpec {
            cdroms: vec![
                RuntimeCdrom {
                    medium: Some(medium("/pools/iso/a.raw")),
                    boot_order: Some(2),
                },
                RuntimeCdrom {
                    medium: None,
                    boot_order: None,
                },
            ],
            cloud_init: Some(seed.clone()),
            ..spec()
        };
        hv.start(&vm, None).await.unwrap();
        assert_eq!(
            hv.media(vm.id),
            [Some(PathBuf::from("/pools/iso/a.raw")), None]
        );
        assert_eq!(hv.seed(vm.id), Some(seed));
        assert_eq!(hv.devices(vm.id), ["cd0-dev", "cd1-dev", "cidata-dev"]);
        let ids = |l: &[&str]| l.iter().map(|d| d.to_string()).collect::<Vec<_>>();
        hv.check_devices(vm.id, &ids(&["cd0-dev", "cd1-dev", "cidata-dev"]))
            .await
            .unwrap();
        assert!(
            hv.check_devices(vm.id, &ids(&["cd0-dev", "cd1-dev"]))
                .await
                .is_err()
        );

        hv.change_medium(vm.id, 1, Some(&medium("/pools/iso/b.raw")))
            .await
            .unwrap();
        hv.change_medium(vm.id, 0, None).await.unwrap();
        assert_eq!(
            hv.media(vm.id),
            [None, Some(PathBuf::from("/pools/iso/b.raw"))]
        );
        let err = hv.change_medium(vm.id, 2, None).await.unwrap_err();
        assert!(matches!(err, DriverError::InvalidSpec(_)), "{err:?}");
        assert_eq!(
            hv.hotplug_calls()[1],
            HotplugCall::ChangeMedium {
                id: vm.id,
                index: 0,
                medium: None
            }
        );

        hv.stop(vm.id, StopMode::Force).await.unwrap();
        assert!(hv.media(vm.id).is_empty());
        assert_eq!(hv.seed(vm.id), None);
        assert!(hv.change_medium(vm.id, 0, None).await.is_err());
    }
}
