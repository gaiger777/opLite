use std::path::Path;

use orbivisor_types::cpu::{self, CpuError, ResolvedCpu};
use orbivisor_types::cvm::{CvmTech, RuntimeCvm};
use orbivisor_types::numa::{self, HostPlacement, MemoryPolicy, PageKind, ResolvedNuma};
use orbivisor_types::runtime::{
    DiskKind, HOTPLUG_PORTS, HotplugLayout, ImageFormat, NicBackend, RbdTarget, VmRuntimeSpec,
};
pub use orbivisor_types::runtime::{LiveRestoreDisk, LiveRestoreSource};
use orbivisor_types::vm::{
    Arch, DiskBus, Firmware, MAX_CDROMS, MachineType, NicModel, Q35_SATA_PORTS, VmGuestOs, Wwn,
};
use thiserror::Error;

use crate::host::HostProfile;
use crate::paths::RuntimePaths;

/// 핫플러그 루트 포트를 모아 두는 `pcie.0` 슬롯. 멀티펑션 8개(`0x1e.0`~`0x1e.7`)라 자동 주소를 밀지 않는다.
pub const HOTPLUG_SLOT: u8 = 0x1e;

/// virtio-mem 블록 크기. 마이그레이션 양쪽이 같게 박아 둔다.
pub const VIRTIO_MEM_BLOCK: &str = "2M";

/// 메모리를 미리 잡는 스레드 수의 상한(`prealloc-threads`, 계획 64)
pub const PREALLOC_THREADS: u32 = 16;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CmdlineError {
    #[error("machine type {machine:?} is not supported on {arch:?} hosts")]
    MachineArchMismatch { machine: MachineType, arch: Arch },
    #[error("BIOS firmware is not supported on aarch64; use UEFI")]
    BiosOnAarch64,
    #[error("SATA disks require the q35 machine type")]
    SataRequiresQ35,
    #[error(
        "at most {Q35_SATA_PORTS} SATA devices (SATA disks, CD-ROM drives and the cloud-init drive) are supported"
    )]
    TooManySataDevices,
    #[error("the VM has {shares} shared folders but {passed} open connections to them")]
    ShareFds { shares: usize, passed: usize },
    #[error("at most {MAX_CDROMS} CD-ROM drives are supported")]
    TooManyCdroms,
    #[error("disk {0} is an rbd disk without an rbd image")]
    MissingRbdImage(usize),
    #[error("vCPU hotplug is not supported on aarch64")]
    CpuHotplugUnsupported,
    #[error("at most {HOTPLUG_PORTS} hotplug ports are supported")]
    TooManyPorts,
    #[error("{0} {1} was added while running but has no hotplug port")]
    MissingPort(&'static str, usize),
    #[error("Secure Boot needs UEFI firmware")]
    SecureBootNeedsUefi,
    #[error(
        "this node has no Secure Boot firmware (a QEMU firmware descriptor with secure-boot and enrolled-keys)"
    )]
    NoSecureBootFirmware,
    #[error("live restore wiring has {wired} disks but the VM has {disks}")]
    LiveRestoreDisks { disks: usize, wired: usize },
    #[error("a file restore helper takes at most {MAX_HELPER_DISKS} disks (the backup has {0})")]
    TooManyHelperDisks(usize),
    #[error(
        "gpu_vfio_missing: this node has no vfio-pci driver for GPUs; load the vfio-pci module (modprobe vfio-pci) and restart orbivisord"
    )]
    GpuVfioMissing,
    #[error("at most {} GPUs per VM are supported", crate::gpu::MAX_GPUS)]
    TooManyGpus,
    #[error(
        "confidential_unavailable: this node cannot run {0} VMs (see `orbivisorctl node show`)"
    )]
    ConfidentialUnavailable(&'static str),
    #[error("confidential_conflicts: a confidential VM cannot use {0}")]
    ConfidentialConflicts(String),
    #[error("this node has no kernel image for containers with strong isolation")]
    NoBoxImage,
    #[error("a writable helper takes only NBD disks")]
    WritableHelperDisk,
    #[error(transparent)]
    Cpu(#[from] CpuError),
}

/// 켤 때 넘기는 매체의 fd 묶음 번호 시작(디스크 묶음 `(n+1)*100 + k` 뒤)
const MEDIA_FDSETS: usize = 100_000;
/// 직렬 콘솔 기록 파일의 fd 묶음 번호(디스크 묶음 `(n+1)*100` 앞, 계획 138-2)
const SERIAL_LOG_FDSET: usize = 90;

/// 라이브 복원 NBD 백업이 끊겼을 때 QEMU가 요청을 붙잡고 다시 붙는 시간(초, §11.4). 넘기면 읽기 오류 → VM 멈춤.
pub const LIVE_RESTORE_RECONNECT_SECS: u32 = 300;

/// QEMU 인자 목록(바이너리 제외)을 만든다. 부수 효과가 없는 순수 함수다.
///
/// VM은 항상 `-S`(일시정지) 상태로 시작한다. 호출자는 QMP 연결 뒤 `cont`로 실행을 재개한다.
pub fn build_cmdline(
    spec: &VmRuntimeSpec,
    host: &HostProfile,
    paths: &RuntimePaths,
) -> Result<Vec<String>, CmdlineError> {
    build(spec, host, paths, &[], &PassedFds::default())
}

/// 켤 때 opld가 열어 QEMU에 물려주는 디스크(계획 98-2): 열린 fd 번호(자식에서도 같은 번호 — `FD_CLOEXEC`를 푼다)와
/// qcow2 backing 체인(위에서부터, 모두 읽기 전용). QEMU는 `-add-fd`의 fdset(`/dev/fdset/N`)으로 열어 경로를 보지 않는다.
/// 헤더의 backing 이름은 fdset에서 풀리지 않으므로(`/dev/fdset/base.qcow2`) 체인을 노드로 명시한다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassedDisk {
    pub fd: i32,
    pub backing: Vec<PassedImage>,
}

/// [`PassedDisk`]의 backing 이미지 하나
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PassedImage {
    pub fd: i32,
    pub format: ImageFormat,
}

/// tap NIC 하나에 opld가 연 fd(계획 98-4·139-1): 큐마다 tap fd 하나, vhost-net을 쓰면 큐마다 vhost fd 하나(비면 vhost 없이).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PassedTap {
    pub fds: Vec<i32>,
    pub vhostfds: Vec<i32>,
}

impl PassedTap {
    /// `-netdev tap`(그리고 QMP `netdev_add`)의 fd 칸 값: 큐 하나면 `fd`·`vhostfd`, 여럿이면 `fds`·`vhostfds`(`:`로 잇는다).
    /// 같은 꼴로 fd 대신 이름(`getfd`)도 넘긴다. vhost가 있으면 `vhost=on`이 앞선다.
    pub fn netdev_args<T: ToString>(fds: &[T], vhostfds: &[T]) -> Vec<(&'static str, String)> {
        let join = |v: &[T]| {
            v.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(":")
        };
        let single = fds.len() <= 1;
        let mut out = vec![(if single { "fd" } else { "fds" }, join(fds))];
        if !vhostfds.is_empty() {
            out.push(("vhost", "on".into()));
            out.push((if single { "vhostfd" } else { "vhostfds" }, join(vhostfds)));
        }
        out
    }
}

/// 켤 때 opld가 열어 넘기는 것들(계획 98-2·98-3). 비면 경로로 연다.
#[derive(Debug, Default, Clone, Copy)]
pub struct PassedFds<'a> {
    /// 디스크마다(디스크 순서, 파일·블록만)
    pub disks: &'a [Option<PassedDisk>],
    /// 매체를 넣은 CD 드라이브(`cd{i}`·`cidata`·`tools`)마다 매체 파일의 fd. 묶음 이름표는
    /// [`crate::qmp::medium_opaque`]라 실행 중 바꾸기·`query_block_media`와 같은 규칙이다.
    pub media: &'a [(String, i32)],
    /// 라이브 복원 원본이 옛 qcow2 백업 체인인 디스크마다 그 파일들의 fd(체인 순서 — 자식부터)
    pub live_chains: &'a [Option<Vec<i32>>],
    /// tap NIC마다(NIC 순서) opld가 연 tap 큐와 vhost-net의 fd(계획 98-4·139-1). 없으면 QEMU가 이름으로 연다.
    pub taps: &'a [Option<PassedTap>],
    /// 암호화 디스크의 봉한 문구와 마스터 키 파일(계획 103 §5). 없으면 평문 디스크만 있다(명령줄이 그대로다).
    pub secrets: Option<&'a crate::secret::LaunchSecrets>,
    /// 공유 폴더마다(스펙 순서) opld가 virtiofsd에 이은 vhost-user 소켓(계획 194 2부). 공유 폴더 수와 같아야 한다.
    pub shares: &'a [i32],
    /// 직렬 콘솔 기록 파일(계획 138-2 — opld가 `O_APPEND`로 연 `serial.log`)의 fd. `virt` VM만 쓴다(보드에 늘 있는 PL011에
    /// 백엔드만 단다). q35는 직렬 포트가 없으므로 무시한다(`-serial`이 새 장치를 만든다). 없으면 명령줄이 그대로다.
    pub serial_log: Option<i32>,
}

/// VM QEMU의 인자(드라이버가 쓰는 입구): [`build_cmdline`]·[`build_live_restore_cmdline`](`live`가 비지 않으면)·
/// [`build_incoming_cmdline`](`incoming`)과 같되, `passed`에 있는 것은 넘긴 fd로 연다.
pub fn build_vm_cmdline(
    spec: &VmRuntimeSpec,
    host: &HostProfile,
    paths: &RuntimePaths,
    live: &[LiveRestoreDisk],
    passed: &PassedFds,
    incoming: bool,
) -> Result<Vec<String>, CmdlineError> {
    if !live.is_empty() && live.len() != spec.disks.len() {
        return Err(CmdlineError::LiveRestoreDisks {
            disks: spec.disks.len(),
            wired: live.len(),
        });
    }
    let mut args = build(spec, host, paths, live, passed)?;
    if incoming {
        args.push("-incoming".into());
        args.push("defer".into());
    }
    Ok(args)
}

/// 라이브 복원(계획 68 §11.2) 중인 VM의 인자. [`build_cmdline`]의 디스크마다 백업(`disk{i}-lrsrc` — NBD는
/// `reconnect-delay=300`, 옛 qcow2 백업은 체인을 명시한 json)과 그 위 오버레이(`disk{i}-lr`)를 더하고 장치를 오버레이에
/// 붙인다(`rerror=stop,werror=stop` — 백업을 읽지 못하면 게스트가 오류를 보지 않고 VM이 멈춘다). 대상 볼륨(`disk{i}`)은
/// 지금 모양 그대로 두되 장치에 붙이지 않는다(mirror의 대상). 나머지 인자는 [`build_cmdline`]과 같다. `disks`는 VM
/// 디스크마다 하나다.
pub fn build_live_restore_cmdline(
    spec: &VmRuntimeSpec,
    host: &HostProfile,
    paths: &RuntimePaths,
    disks: &[LiveRestoreDisk],
) -> Result<Vec<String>, CmdlineError> {
    if disks.len() != spec.disks.len() {
        return Err(CmdlineError::LiveRestoreDisks {
            disks: spec.disks.len(),
            wired: disks.len(),
        });
    }
    build(spec, host, paths, disks, &PassedFds::default())
}

fn format_name(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Qcow2 => "qcow2",
        ImageFormat::Raw => "raw",
    }
}

/// 형식 노드의 드라이버 옵션(`driver=…`). 문구 secret `key`가 있으면 암호화 볼륨이다(계획 103 §4): qcow2는 내장 LUKS
/// (`encrypt.format=luks,encrypt.key-secret=`), raw는 `luks` 드라이버(`key-secret=`)가 장치 위에 선다.
pub fn format_driver(format: ImageFormat, key: Option<&str>) -> String {
    match (format, key) {
        (ImageFormat::Qcow2, Some(k)) => {
            format!("driver=qcow2,encrypt.format=luks,encrypt.key-secret={k}")
        }
        (ImageFormat::Raw, Some(k)) => format!("driver=luks,key-secret={k}"),
        (f, None) => format!("driver={}", format_name(f)),
    }
}

/// 라이브 복원 백업 노드(`disk{i}-lrsrc`)의 `-blockdev` 값. 옛 qcow2 백업 체인의 파일은 `chain_fds`가 있으면 그 fd로
/// 연다(`-add-fd`를 `a`에 더한다, 계획 98-3).
fn live_restore_source(
    a: &mut Args,
    i: usize,
    source: &LiveRestoreSource,
    chain_fds: Option<&[i32]>,
) -> String {
    let node = format!("disk{i}-lrsrc");
    match source {
        LiveRestoreSource::Nbd { socket, export } => format!(
            "driver=nbd,server.type=unix,server.path={},export={},reconnect-delay={LIVE_RESTORE_RECONNECT_SECS},read-only=on,node-name={node}",
            esc_path(socket),
            esc(export)
        ),
        LiveRestoreSource::Qcow2 { chain } => {
            // 자식부터 전체 백업까지 backing을 명시한다(헤더의 backing 이름은 따르지 않음 — 계획 40 `import_chain`과 같은 뜻).
            let mut node_json = serde_json::Value::Null;
            for (k, file) in chain.iter().enumerate().rev() {
                // 디스크 묶음 번호(`(i+1)*100 + k`, k < 50) 뒤 자리
                let file = match chain_fds.and_then(|fds| fds.get(k)) {
                    Some(fd) => {
                        let set = (i + 1) * 100 + 50 + k;
                        a.opt(
                            "-add-fd",
                            format!("fd={fd},set={set},opaque=disk{i}-lrsrc{k}"),
                        );
                        std::path::PathBuf::from(format!("/dev/fdset/{set}"))
                    }
                    None => file.clone(),
                };
                node_json = serde_json::json!({
                    "driver": "qcow2",
                    "read-only": true,
                    "file": { "driver": "file", "filename": file, "read-only": true },
                    "backing": node_json,
                });
            }
            node_json["node-name"] = serde_json::json!(node);
            node_json.to_string()
        }
    }
}

/// [`build_cmdline`]·[`build_live_restore_cmdline`]의 몸통. `live`가 비면 라이브 복원이 아니다. `passed`는
/// [`build_vm_cmdline`]을 본다.
fn build(
    spec: &VmRuntimeSpec,
    host: &HostProfile,
    paths: &RuntimePaths,
    live: &[LiveRestoreDisk],
    passed: &PassedFds,
) -> Result<Vec<String>, CmdlineError> {
    check_compat(spec, host)?;

    let mut a = Args::default();
    a.opt(
        "-name",
        format!("guest={},debug-threads=on", esc(&spec.name)),
    );
    a.opt("-uuid", spec.id.to_string());
    a.flag("-no-user-config");
    a.flag("-nodefaults");
    a.flag("-S");
    let machine = match spec.machine {
        MachineType::Q35 => "q35",
        MachineType::Virt => "virt",
    };
    // 기밀 VM(계획 106 §4): 펌웨어를 상태 없이(`-bios`) 올리고 SMM이 없다. [`check_compat`]이 노드 값을 먼저 봤다.
    let cvm = match &spec.confidential {
        Some(c) => Some(cvm_launch(c, host)?),
        None => None,
    };
    // Secure Boot는 q35에서 SMM이 있어야 펌웨어의 변수 저장소를 게스트 OS가 바꾸지 못한다.
    let smm = spec.secure_boot && spec.machine == MachineType::Q35;
    let smm_opt = match (smm, &cvm) {
        (_, Some(_)) => ",smm=off",
        (true, None) => ",smm=on",
        (false, None) => "",
    };
    // 큰 BAR GPU(계획 95): virt의 높은 PCIe 창이 기본 512 GiB보다 작으면 넓힌다.
    let high_mmio = match spec.machine {
        MachineType::Virt => crate::gpu::virt_high_mmio_gib(&spec.gpus)
            .map(|g| format!(",highmem-mmio-size={g}G"))
            .unwrap_or_default(),
        MachineType::Q35 => String::new(),
    };
    // 계획 99: KSM 합치기를 끄고(`mem-merge=off`), TCG 번역 캐시 크기는 `-accel`로만 줄 수 있다(`-machine accel=`와 함께
    // 쓰지 못함). 강화 VM(계획 104 §5)은 노드가 KSM을 켰어도 끈다.
    // 기밀 VM은 KSM이 합칠 수 없는 암호화 메모리라 늘 끈다.
    let merge = if host.mem_merge && !spec.hardened && cvm.is_none() {
        ""
    } else {
        ",mem-merge=off"
    };
    // 기밀 VM: TDX는 IRQ 칩을 나누고, 게스트 메모리는 memfd 백엔드(vNUMA면 노드마다 — `-numa`가 가리킨다)다.
    let cvm_opt = match &cvm {
        Some(c) => format!(
            "{}{CVM_MACHINE}{}",
            if c.tdx { ",kernel-irqchip=split" } else { "" },
            if spec.numa.is_none() {
                ",memory-backend=ram0"
            } else {
                ""
            }
        ),
        None => String::new(),
    };
    if passed.shares.len() != spec.shares.len() {
        return Err(CmdlineError::ShareFds {
            shares: spec.shares.len(),
            passed: passed.shares.len(),
        });
    }
    // 공유 폴더(계획 194 2부): virtiofsd가 게스트 메모리를 함께 봐야 하므로 나눠 쓰는 memfd로 켠다. 없는 VM의 명령 줄은 그대로다.
    let shared = !spec.shares.is_empty();
    let share_opt = if shared && spec.numa.is_none() {
        ",memory-backend=ram0"
    } else {
        ""
    };
    let cvm_opt = format!("{cvm_opt}{share_opt}");
    match tcg_accel(host.accel, host.tcg_tb_size_mib) {
        Some(accel) => {
            a.opt(
                "-machine",
                format!("{machine}{smm_opt}{high_mmio}{merge}{cvm_opt}"),
            );
            a.opt("-accel", accel);
        }
        None => a.opt(
            "-machine",
            format!(
                "{machine}{smm_opt}{high_mmio}{merge}{cvm_opt},accel={}",
                host.accel.as_str()
            ),
        ),
    }
    // 켤 때 해석한 CPU(계획 63). 없으면(옛 기록) 모델만 이 노드의 가속기로 편다(`host`는 TCG면 `max`).
    let resolved = match &spec.cpu_resolved {
        Some(r) => r.clone(),
        None => cpu::resolve(&spec.cpu, host.arch, host.accel.into(), None, &[], None)?,
    };
    let cpu = resolved.model.as_str();
    let mut cpu_opt = cpu_option(&resolved);
    // 큰 BAR GPU(계획 95): q35 64비트 창이 게스트 물리 주소 폭 안에 들게 호스트 폭을 쓴다(이름 있는 모델은 40비트).
    if spec.machine == MachineType::Q35
        && host.accel == crate::host::Accel::Kvm
        && crate::gpu::big_bar_window(&spec.gpus).is_some()
        && !cpu_opt.contains("phys-bits")
    {
        cpu_opt.push_str(",host-phys-bits=on");
    }
    a.opt("-cpu", cpu_opt);
    let layout = spec.hotplug.as_ref();
    let boot_vcpus = spec.cpu.vcpus();
    // vCPU 자리: 상한이 켤 때 수보다 크면 소켓마다 `max / sockets`개 코어 자리를 두고 앞에서부터 켠다.
    let max_vcpus = match (layout, spec.cpu.max_vcpus) {
        (Some(_), Some(max)) if u32::from(max) > boot_vcpus => Some(u32::from(max)),
        _ => None,
    };
    match max_vcpus {
        Some(max) => a.opt(
            "-smp",
            format!(
                "{boot_vcpus},sockets={},cores={},threads=1,maxcpus={max}",
                spec.cpu.sockets,
                max / u32::from(spec.cpu.sockets)
            ),
        ),
        None => a.opt(
            "-smp",
            format!(
                "sockets={},cores={},threads=1",
                spec.cpu.sockets, spec.cpu.cores
            ),
        ),
    }
    // virtio-mem: 켤 때 메모리 위로 상한까지의 자리. GPU VM(계획 94-4)은 vfio가 게스트 메모리를 모두 고정하므로 두지
    // 않는다([`check_layout`]).
    let virtio_mem = layout.filter(|l| l.max_memory_mib > spec.memory_mib && spec.gpus.is_empty());
    match virtio_mem {
        Some(l) => a.opt(
            "-m",
            format!("{}M,maxmem={}M", spec.memory_mib, l.max_memory_mib),
        ),
        None => a.opt("-m", format!("{}M", spec.memory_mib)),
    }
    // vNUMA(계획 64): 게스트 노드마다 메모리 백엔드와 `-numa`. 없으면 지금 그대로다.
    if let Some(numa) = &spec.numa {
        numa_args(&mut a, spec, numa, cvm.is_some());
    } else if cvm.is_some() {
        a.opt(
            "-object",
            format!("memory-backend-memfd,id=ram0,size={}M", spec.memory_mib),
        );
    } else if shared {
        a.opt(
            "-object",
            format!(
                "memory-backend-memfd,id=ram0,size={}M,share=on",
                spec.memory_mib
            ),
        );
    }
    if let Some(c) = &cvm {
        a.opt("-object", c.object.clone());
    }
    // 실행 중 붙인 vCPU(원본과 같은 id·자리)
    if let (Some(l), Some(max)) = (layout, max_vcpus) {
        let per_socket = max / u32::from(spec.cpu.sockets);
        for i in boot_vcpus..u32::from(l.vcpus) {
            a.opt(
                "-device",
                format!(
                    "{cpu}-x86_64-cpu,id=cpu{i},socket-id={},core-id={},thread-id=0",
                    i / per_socket,
                    i % per_socket
                ),
            );
        }
    }

    // 강한 격리 컨테이너(계획 176)와 부하 분산 프록시(계획 178-2)는 펌웨어 없이 이미지의 커널로 켠다. 컨테이너 안의 에이전트는 첫
    // 디스크를 루트로 붙이고, 프록시의 에이전트는 PID 1로 남는다.
    let boxed = match (&host.box_image, spec.kernel_boot()) {
        (_, false) => None,
        (Some(image), true) => Some(image),
        (None, true) => return Err(CmdlineError::NoBoxImage),
    };
    if let Some(image) = boxed {
        let tty = match host.arch {
            Arch::X86_64 => "ttyS0",
            Arch::Aarch64 => "ttyAMA0",
        };
        let role = match spec.appliance {
            Some(_) => "proxy",
            None => "box",
        };
        a.opt("-kernel", image.kernel.display().to_string());
        a.opt("-initrd", image.initrd.display().to_string());
        a.opt(
            "-append",
            format!("console={tty} quiet panic=-1 net.ifnames=0 opl.{role}=1"),
        );
    } else if let Some(c) = &cvm {
        // 기밀 VM은 상태 없는 펌웨어 하나 — 변수 저장소(pflash)가 없다.
        a.opt("-bios", esc_path(c.firmware));
    } else if spec.firmware == Firmware::Uefi {
        // Secure Boot면 MS 키를 등록한 펌웨어의 코드다([`check_compat`]이 있는지 먼저 본다).
        let code = match &host.secure_boot {
            Some(pair) if spec.secure_boot => &pair.code,
            _ => &host.uefi_code,
        };
        if smm {
            a.opt(
                "-global",
                "driver=cfi.pflash01,property=secure,value=on".to_string(),
            );
        }
        a.opt(
            "-drive",
            format!(
                "if=pflash,unit=0,format=raw,readonly=on,file={}",
                esc_path(code)
            ),
        );
        // `-drive`의 기본 auto-read-only=on이면 이주를 마칠 때(노드 비활성화) QEMU가 변수 파일을 경로로 읽기 전용으로 다시
        // 연다 — 사용자를 내린 QEMU(계획 98-5)는 데이터 디렉터리에 닿지 못해 이주가 끝나지 않는다. 끄면 연 fd를 그대로 쓴다.
        a.opt(
            "-drive",
            format!(
                "if=pflash,unit=1,format=raw,auto-read-only=off,file={}",
                esc_path(&paths.uefi_vars)
            ),
        );
    }

    // Windows on Arm(`guest_os: windows`인 virt)은 `ramfb`다: Windows 부팅 화면은 선형 프레임 버퍼가 있어야 하는데
    // `virtio-gpu`의 UEFI 화면(GOP)에는 없고, Windows ARM64에는 virtio-gpu 드라이버도 없다.
    let windows_arm = windows_on_arm(spec);
    let video = match host.arch {
        Arch::X86_64 => "VGA,id=video0",
        Arch::Aarch64 if windows_arm => "ramfb,id=video0",
        Arch::Aarch64 => "virtio-gpu-pci,id=video0",
    };
    // 주 화면으로 쓰는 GPU(계획 94-4)가 있으면 흉내 화면을 두지 않는다. 강한 격리 컨테이너는 화면 없이 직렬 콘솔만 있다.
    if !spec.gpus.iter().any(|g| g.display) && boxed.is_none() {
        a.opt("-device", video.to_string());
    }
    if boxed.is_none() {
        a.opt("-device", "qemu-xhci,id=usb".to_string());
        a.opt("-device", "usb-tablet,bus=usb.0".to_string());
        a.opt("-device", "usb-kbd,bus=usb.0".to_string());
    }

    // 빈 루트 포트: 주소를 박아 다른 장치의 자동 주소가 그대로다. 실행 중 붙인 장치가 쓰므로 디스크·NIC보다 먼저 둔다.
    if let Some(l) = layout {
        for k in 0..l.ports {
            let mut port = format!(
                "pcie-root-port,id=hp{k},bus=pcie.0,chassis={},addr={HOTPLUG_SLOT:#x}.{k},io-reserve=0",
                u16::from(k) + 1
            );
            if k == 0 {
                port.push_str(",multifunction=on");
            }
            a.opt("-device", port);
        }
    }

    // 기밀 VM(계획 106 §4)의 virtio 장치는 IOMMU 뒤(`VIRTIO_F_ACCESS_PLATFORM`)다 — 아니면 게스트가 장치를 거절한다.
    let iommu = if cvm.is_some() {
        ",iommu_platform=on"
    } else {
        ""
    };
    // virtio-scsi 디스크 컨트롤러(계획 88): 쓰는 VM에만 디스크 앞에 둔다(쓰지 않는 VM의 명령줄은 그대로다). virt의 CD
    // 컨트롤러(`scsi0`)와 따로라 CD 쪽 주소가 그대로다.
    if wants_scsi_controller(spec) {
        a.opt(
            "-device",
            format!("virtio-scsi-pci,id={SCSI_CONTROLLER}{iommu}"),
        );
    }

    // 계획 103 §5: 디스크 문구를 푸는 실행 마스터 키(파일은 QMP가 붙은 뒤 드라이버가 지운다)
    if let Some(secrets) = passed.secrets {
        a.opt(
            "-object",
            format!(
                "secret,id={},format=raw,file={}",
                crate::secret::MASTER_SECRET,
                esc_path(&secrets.master_file)
            ),
        );
    }
    let mut sata_port = 0;
    for (i, disk) in spec.disks.iter().enumerate() {
        // QEMU 번호: 실행 중 가운데 디스크를 뗀 VM을 받는 마이그레이션 대상은 원본과 같은 번호(배치의 `disk_slots`, 계획 88)
        let n = layout.map_or(i, |l| l.disk_slot(i));
        let sealed = passed.secrets.and_then(|s| s.disks.get(i));
        let sealed_image = sealed.and_then(|s| s.image.as_ref());
        let sealed_layer = |k: usize| sealed.and_then(|s| s.backing.get(k)?.as_ref());
        if let Some(sec) = sealed_image {
            a.opt("-object", sec.object(&format!("disk{n}-sec")));
        }
        let pass = passed.disks.get(i).and_then(Option::as_ref);
        let mut backing = String::new();
        let source = match disk.kind {
            DiskKind::File | DiskKind::Block => {
                let driver = match disk.kind {
                    DiskKind::Block => "host_device",
                    _ => "file",
                };
                match pass {
                    Some(p) => {
                        // fdset 번호는 디스크 노드 번호에서 정한다(체인은 그 뒤 번호 — 한 디스크에 100개까지).
                        let set = |k: usize| (n + 1) * 100 + k;
                        a.opt(
                            "-add-fd",
                            format!("fd={},set={},opaque=disk{n}", p.fd, set(0)),
                        );
                        // 아래(끝)부터 만들어 위 노드가 backing으로 가리킬 수 있게 한다.
                        for (k, img) in p.backing.iter().enumerate().rev() {
                            let node = format!("disk{n}-b{k}");
                            // 층마다 그 볼륨의 문구(연결 복제의 기반은 기반 볼륨의 것)
                            let enc = match sealed_layer(k) {
                                Some(sec) => {
                                    let id = format!("{node}-sec");
                                    a.opt("-object", sec.object(&id));
                                    Some(id)
                                }
                                None => None,
                            };
                            a.opt(
                                "-add-fd",
                                format!("fd={},set={},opaque={node}", img.fd, set(k + 1)),
                            );
                            a.opt(
                                "-blockdev",
                                format!("driver=file,filename=/dev/fdset/{},node-name={node}-file,read-only=on", set(k + 1)),
                            );
                            // 끝 이미지는 헤더에 backing이 없다(드라이버가 확인했다).
                            let below = match p.backing.get(k + 1) {
                                Some(_) => format!(",backing=disk{n}-b{}", k + 1),
                                None => String::new(),
                            };
                            a.opt(
                                "-blockdev",
                                format!(
                                    "{},file={node}-file,node-name={node},read-only=on{below}",
                                    format_driver(img.format, enc.as_deref())
                                ),
                            );
                        }
                        if !p.backing.is_empty() {
                            backing = format!(",backing=disk{n}-b0");
                        }
                        format!("driver={driver},filename=/dev/fdset/{}", set(0))
                    }
                    None => {
                        // 경로로 열면 QEMU가 헤더의 backing을 연다: 층의 문구는 `backing.` 옵션으로 준다.
                        for k in 0..disk.secrets.backing.len() {
                            if let Some(sec) = sealed_layer(k) {
                                let id = format!("disk{n}-b{k}-sec");
                                a.opt("-object", sec.object(&id));
                                let prefix = "backing.".repeat(k + 1);
                                backing.push_str(&format!(
                                    ",{prefix}encrypt.format=luks,{prefix}encrypt.key-secret={id}"
                                ));
                            }
                        }
                        format!("driver={driver},filename={}", esc_path(&disk.path))
                    }
                }
            }
            DiskKind::Rbd => {
                let rbd = disk.rbd.as_ref().ok_or(CmdlineError::MissingRbdImage(i))?;
                rbd_source(rbd)
            }
        };
        // 라이브 복원: 백업 → 오버레이를 앞에 두고 장치는 오버레이에 붙인다(대상 `disk{i}`는 mirror가 채운다).
        let drive = match live.get(i).filter(|lr| !lr.pivoted) {
            Some(lr) => {
                let chain_fds = passed.live_chains.get(i).and_then(Option::as_deref);
                let source = live_restore_source(&mut a, n, &lr.source, chain_fds);
                a.opt("-blockdev", source);
                a.opt(
                    "-blockdev",
                    format!(
                        "driver=qcow2,file.driver=file,file.filename={},backing=disk{n}-lrsrc,node-name=disk{n}-lr",
                        esc_path(&lr.overlay)
                    ),
                );
                format!("disk{n}-lr")
            }
            None => format!("disk{n}"),
        };
        let ro = if disk.read_only { ",read-only=on" } else { "" };
        // 게스트 TRIM을 형식 노드(qcow2 클러스터 비우기)와 파일 노드(장치 BLKDISCARD)로 내린다(공유 LVM — 계획 91 §8.2).
        let trim = if disk.discard { ",discard=unmap" } else { "" };
        // 공유 디스크(계획 121)는 호스트 캐시를 거치지 않는다(다른 VM의 쓰기를 바로 본다).
        let direct = if disk.shared && disk.kind != DiskKind::Rbd {
            ",cache.direct=on"
        } else {
            ""
        };
        a.opt(
            "-blockdev",
            format!("{source},node-name=disk{n}-file{ro}{trim}{direct}"),
        );
        let fmt = format_driver(
            disk.format,
            sealed_image.map(|_| format!("disk{n}-sec")).as_deref(),
        );
        a.opt(
            "-blockdev",
            format!("{fmt},file=disk{n}-file,node-name=disk{n}{backing}{ro}{trim}"),
        );
        let mut dev = match disk.bus {
            DiskBus::VirtioBlk => format!(
                "virtio-blk-pci,drive={drive},id=disk{n}-dev{}",
                hot_bus(layout.map(|l| (l.boot_disks, &l.disk_ports[..])), i)
            ),
            DiskBus::Sata => {
                let d = format!("ide-hd,drive={drive},bus=ide.{sata_port},id=disk{n}-dev");
                sata_port += 1;
                d
            }
            // LUN은 디스크의 QEMU 번호다(실행 중 붙이기도 같은 규칙).
            DiskBus::Scsi => format!(
                "scsi-hd,bus={SCSI_CONTROLLER}.0,channel=0,scsi-id=0,lun={n},drive={drive},id=disk{n}-dev"
            ),
        };
        dev.push_str(&disk_ids(disk.serial.as_deref(), disk.wwn, disk.bus));
        if let Some(order) = disk.boot_order {
            dev.push_str(&format!(",bootindex={order}"));
        }
        if !live.is_empty() {
            dev.push_str(",rerror=stop,werror=stop");
        }
        if disk.bus == DiskBus::VirtioBlk {
            dev.push_str(iommu);
        }
        // 공유 디스크는 다른 QEMU도 쓰기로 연다(이미지 잠금이 막지 않게).
        if disk.shared {
            dev.push_str(",share-rw=on");
        }
        a.opt("-device", dev);
    }

    for (i, nic) in spec.nics.iter().enumerate() {
        let netdev = match &nic.backend {
            NicBackend::User => format!("user,id=net{i}"),
            // `fd=`에는 ifname·script를 함께 줄 수 없다(QEMU).
            NicBackend::Tap { ifname, .. } => match passed.taps.get(i).and_then(Option::as_ref) {
                Some(tap) => {
                    let mut netdev = format!("tap,id=net{i}");
                    for (k, v) in PassedTap::netdev_args(&tap.fds, &tap.vhostfds) {
                        netdev.push_str(&format!(",{k}={v}"));
                    }
                    netdev
                }
                // 이름으로 열면 QEMU가 큐마다 연다(`multi_queue`로 만든 tap, 계획 139-1).
                None if nic.queues > 1 => format!(
                    "tap,id=net{i},ifname={},script=no,downscript=no,queues={}",
                    esc(ifname),
                    nic.queues
                ),
                None => format!(
                    "tap,id=net{i},ifname={},script=no,downscript=no",
                    esc(ifname)
                ),
            },
        };
        a.opt("-netdev", netdev);
        let model = match nic.model {
            NicModel::Virtio => "virtio-net-pci",
            NicModel::E1000e => "e1000e",
        };
        let mut dev = format!(
            "{model},netdev=net{i},mac={},id=nic{i}{}",
            nic.mac,
            hot_bus(layout.map(|l| (l.boot_nics, &l.nic_ports[..])), i)
        );
        // VXLAN 네트워크의 MTU를 게스트에 알린다(virtio만 받는다).
        if let (NicModel::Virtio, NicBackend::Tap { mtu: Some(mtu), .. }) =
            (nic.model, &nic.backend)
        {
            dev.push_str(&format!(",host_mtu={mtu}"));
        }
        if nic.model == NicModel::Virtio {
            dev.push_str(iommu);
        }
        // 멀티큐(계획 139-1): 큐마다 받기·보내기 MSI-X 벡터 둘과 설정·제어 둘(`2N+2`, libvirt와 같다).
        if let (NicModel::Virtio, q @ 2..) = (nic.model, nic.queues) {
            dev.push_str(&format!(",mq=on,vectors={}", 2 * u32::from(q) + 2));
        }
        a.opt("-device", dev);
    }

    // 게스트 에이전트 채널은 NIC 뒤에 단다(앞 장치들의 PCI 주소가 그대로다). 감시하는 VM만 단다.
    if spec.guest_agent {
        a.opt(
            "-chardev",
            format!(
                "socket,id=qga0,path={},server=on,wait=off",
                esc_path(&paths.qga_socket)
            ),
        );
        a.opt("-device", format!("virtio-serial-pci,id=qgaser{iommu}"));
        a.opt(
            "-device",
            "virtserialport,bus=qgaser.0,chardev=qga0,name=org.qemu.guest_agent.0".to_string(),
        );
        // Orbivisor 게스트 에이전트 포트(계획 96)는 같은 virtio-serial의 둘째 포트다(PCI 장치는 늘지 않는다).
        if spec.agent_port {
            a.opt(
                "-chardev",
                format!(
                    "socket,id=oga0,path={},server=on,wait=off",
                    esc_path(&paths.agent_socket)
                ),
            );
            a.opt(
                "-device",
                format!(
                    "virtserialport,bus=qgaser.0,chardev=oga0,name={}",
                    orbivisor_types::guest_tools::AGENT_PORT
                ),
            );
        }
    }

    if spec.appliance.is_some() {
        a.opt(
            "-chardev",
            format!(
                "socket,id=proxy0,path={},server=on,wait=off",
                esc_path(&paths.proxy_socket)
            ),
        );
        a.opt("-device", format!("virtio-serial-pci,id=proxyser{iommu}"));
        a.opt(
            "-device",
            format!("virtserialport,bus=proxyser.0,chardev=proxy0,name={PROXY_PORT}"),
        );
    }

    // virtio-mem도 앞 장치들의 PCI 주소가 그대로이게 뒤에 단다. NUMA 노드는 `maxmem`이 있으면 QEMU가 만든다. vNUMA
    // VM(계획 64)은 게스트 노드마다 장치 하나다.
    if let (Some(l), Some(numa)) = (virtio_mem, &spec.numa) {
        let sizes = numa::split_blocks(l.max_memory_mib - spec.memory_mib, numa.nodes.len());
        let plugged = numa::split_plugged(l.plugged_mib, &sizes);
        for (i, (size, plugged)) in sizes.iter().zip(plugged).enumerate() {
            // 2M 블록이라 1G hugepages는 쓰지 못한다(1G + virtio-mem은 검증이 막고, `any`는 할당기가 2M으로 고른다).
            let page = numa.page.filter(|p| *p == PageKind::Size2M);
            let id = format!("vmem{i}");
            let place = spec.host_placement.as_ref();
            let mut object = backend(numa, place, i, &id, *size, page, shared);
            if page.is_some() {
                // hugetlb mmap은 MAP_NORESERVE 없이는 상한 전체의 페이지를 띄울 때 예약한다(`HugePages_Rsvd`): 꽂을 때
                // 장치의 `prealloc=on`이 잡게 하고 띄울 때는 잡지 않는다(리뷰 1, QEMU 6.1+ `reserve`, 7.1+ 장치 `prealloc`).
                object.push_str(",reserve=off");
            }
            a.opt("-object", object);
            let prealloc = if numa.page == Some(PageKind::Size2M) {
                ",prealloc=on"
            } else {
                ""
            };
            a.opt(
                "-device",
                format!(
                    "virtio-mem-pci,id=vmem{i}-dev,memdev=vmem{i},node={i},block-size={VIRTIO_MEM_BLOCK},requested-size={plugged}M{prealloc}"
                ),
            );
        }
    } else if let Some(l) = virtio_mem {
        a.opt(
            "-object",
            format!(
                "memory-backend-{},id=vmem0,size={}M{}",
                if shared { "memfd" } else { "ram" },
                l.max_memory_mib - spec.memory_mib,
                if shared { ",share=on" } else { "" }
            ),
        );
        a.opt(
            "-device",
            format!(
                "virtio-mem-pci,id=vmem0-dev,memdev=vmem0,block-size={VIRTIO_MEM_BLOCK},requested-size={}M",
                l.plugged_mib
            ),
        );
    }

    // CD-ROM 드라이브와 cloud-init 씨앗도 앞 장치들의 PCI 주소가 그대로이게 맨 뒤에 단다. q35는 내장 AHCI의 SATA
    // 디스크 다음 포트, virt는 새 virtio-scsi 컨트롤러다. 매체는 늘 읽기 전용이고 씨앗은 부팅 장치가 아니다.
    let seed = spec.cloud_init.as_ref().map(|_| paths.cidata.as_path());
    if !spec.cdroms.is_empty() || seed.is_some() || spec.tools_cd {
        // Windows on Arm은 드라이브마다 USB 저장 장치(`usb-bot`)다 — 설치 프로그램이 virtio-scsi CD를 읽지 못한다.
        if spec.machine == MachineType::Virt && !windows_arm {
            a.opt("-device", format!("virtio-scsi-pci,id=scsi0{iommu}"));
        }
        let drives = spec
            .cdroms
            .iter()
            .enumerate()
            .map(|(i, cd)| {
                let medium = cd.medium.as_ref().map(|m| m.path.as_path());
                (format!("cd{i}"), medium, cd.boot_order)
            })
            .chain(seed.map(|p| ("cidata".to_string(), Some(p), None)))
            // 게스트 도구 CD(계획 96 §4.3)는 씨앗 다음 자리다. 매체를 뺀 뒤 받는 쪽은 빈 드라이브로 단다.
            .chain(
                spec.tools_cd
                    .then(|| ("tools".to_string(), spec.tools_iso.as_deref(), None)),
            );
        let mut media_sets = 0;
        for (name, medium, boot_order) in drives {
            let mut dev = match spec.machine {
                MachineType::Q35 => {
                    let d = format!("ide-cd,bus=ide.{sata_port}");
                    sata_port += 1;
                    d
                }
                MachineType::Virt if windows_arm => format!("scsi-cd,bus={name}-usb.0"),
                MachineType::Virt => "scsi-cd,bus=scsi0.0".to_string(),
            };
            if let Some(path) = medium {
                // opld가 연 매체(계획 98-3). 묶음은 꺼낼 때까지 남고 이름표로 경로를 되찾는다.
                let fd = passed
                    .media
                    .iter()
                    .find(|(d, _)| *d == name)
                    .map(|(_, fd)| *fd);
                let filename = match fd {
                    Some(fd) => {
                        let set = MEDIA_FDSETS + media_sets;
                        media_sets += 1;
                        let opaque = crate::qmp::medium_opaque(&name, path);
                        a.opt(
                            "-add-fd",
                            format!("fd={fd},set={set},opaque={}", esc(&opaque)),
                        );
                        format!("/dev/fdset/{set}")
                    }
                    None => esc_path(path),
                };
                a.opt(
                    "-blockdev",
                    format!("driver=file,filename={filename},node-name={name}-file,read-only=on"),
                );
                a.opt(
                    "-blockdev",
                    format!("driver=raw,file={name}-file,node-name={name},read-only=on"),
                );
                dev.push_str(&format!(",drive={name}"));
            }
            dev.push_str(&format!(",id={name}-dev"));
            if let Some(order) = boot_order {
                dev.push_str(&format!(",bootindex={order}"));
            }
            if windows_arm {
                a.opt("-device", format!("usb-bot,id={name}-usb,bus=usb.0"));
            }
            a.opt("-device", dev);
        }
    }

    // TPM도 앞 장치들의 PCI 주소가 그대로이게 맨 뒤에 단다. swtpm은 드라이버가 먼저 띄워 둔다.
    if spec.tpm.is_some() {
        a.opt(
            "-chardev",
            format!("socket,id=chrtpm,path={}", esc_path(&paths.tpm_socket)),
        );
        a.opt("-tpmdev", "emulator,id=tpm0,chardev=chrtpm".to_string());
        let dev = match spec.machine {
            MachineType::Q35 => "tpm-crb,tpmdev=tpm0",
            MachineType::Virt => "tpm-tis-device,tpmdev=tpm0",
        };
        a.opt("-device", dev.to_string());
    }

    // GPU(계획 94-4)도 앞 장치들의 PCI 주소가 그대로이게 맨 뒤에 단다(전용 루트 포트 slot `0x1c`).
    for (flag, value) in crate::gpu::gpu_args(&spec.gpus, spec.machine, spec.firmware) {
        a.opt(flag, value);
    }

    // 빈 메모리 돌려주기(계획 99 §4)와 벌룬(계획 188)도 앞 장치들의 PCI 주소가 그대로이게 맨 뒤에 장치 하나로 단다.
    // 기밀 VM은 풍선을 달지 않는다(게스트 메모리를 호스트가 돌려받지 못한다).
    if (spec.free_page_reporting || spec.balloon) && cvm.is_none() {
        let mut dev = "virtio-balloon-pci,id=balloon0".to_string();
        if spec.free_page_reporting {
            dev.push_str(",free-page-reporting=on");
        }
        if spec.balloon {
            dev.push_str(",deflate-on-oom=on");
        }
        a.opt("-device", dev);
    }

    // 직렬 콘솔 기록(계획 138-2): virt 보드의 PL011(`-nodefaults`여도 있다)에 기록만 하는 백엔드를 단다 — 게스트가 보는 장치는
    // 그대로이고 chardev는 마이그레이션 스트림에 없다. 덧붙여 쓰기라 드라이버가 크기를 줄여도 파일 끝에 이어 쓴다.
    if let (Some(fd), MachineType::Virt, None) = (passed.serial_log, spec.machine, boxed) {
        a.opt(
            "-add-fd",
            format!("fd={fd},set={SERIAL_LOG_FDSET},opaque=serial-log"),
        );
        a.opt(
            "-chardev",
            format!("null,id=serial0,logfile=/dev/fdset/{SERIAL_LOG_FDSET},logappend=on"),
        );
        a.opt("-serial", "chardev:serial0".into());
    }

    if boxed.is_some() {
        a.opt("-device", "virtio-rng-pci,id=rng0".to_string());
        a.opt(
            "-chardev",
            format!(
                "socket,id=serial0,path={},server=on,wait=off",
                esc_path(&paths.serial_socket)
            ),
        );
        a.opt("-serial", "chardev:serial0".into());
        a.opt("-display", "none".into());
    } else {
        a.opt("-vnc", format!("unix:{}", esc_path(&paths.vnc_socket)));
    }
    a.opt(
        "-qmp",
        format!("unix:{},server=on,wait=off", esc_path(&paths.qmp_socket)),
    );
    a.opt("-pidfile", paths.pidfile.display().to_string());
    // 공유 폴더(계획 194 2부)는 맨 뒤다: 앞 장치들의 PCI 주소가 그대로다.
    for (i, (share, fd)) in spec.shares.iter().zip(passed.shares).enumerate() {
        a.opt("-chardev", format!("socket,id=fs{i},fd={fd}"));
        a.opt(
            "-device",
            format!(
                "vhost-user-fs-pci,id=fs{i}-dev,chardev=fs{i},tag={},queue-size={SHARE_QUEUE}",
                share.tag
            ),
        );
    }

    Ok(a.0)
}

/// 공유 폴더 장치의 요청 줄 길이(virtiofsd의 상한)
const SHARE_QUEUE: u32 = 1024;

/// vNUMA(계획 64 §10): 게스트 노드마다 `-object memory-backend-…,id=ram-node<i>` + `-numa node`, 모든 소켓의 `-numa cpu`,
/// 거리가 있으면 `-numa dist`. 백엔드 id가 RAMBlock 이름이라 마이그레이션 양쪽이 같은 모양이어야 한다(기록).
fn numa_args(a: &mut Args, spec: &VmRuntimeSpec, numa: &ResolvedNuma, confidential: bool) {
    for (i, node) in numa.nodes.iter().enumerate() {
        let id = format!("ram-node{i}");
        let mut backend = if confidential {
            // 기밀 VM(계획 106 §4): memfd(비공개 메모리는 KVM `guest_memfd`), 호스트 노드 묶기·hugepages는 막았다.
            format!("memory-backend-memfd,id={id},size={}M", node.memory_mib)
        } else {
            backend(
                numa,
                spec.host_placement.as_ref(),
                i,
                &id,
                node.memory_mib,
                numa.page,
                !spec.shares.is_empty(),
            )
        };
        // 전용·hugepages VM은 켤 때 모두 잡는다(마이그레이션 받는 쪽도 받기 전에 — 옮기는 중 페이지가 모자라지 않게).
        if numa.page.is_some() || !numa.policy.is_shared() {
            let threads = spec.cpu.vcpus().clamp(1, PREALLOC_THREADS);
            backend.push_str(&format!(",prealloc=on,prealloc-threads={threads}"));
        }
        a.opt("-object", backend);
        a.opt("-numa", format!("node,nodeid={i},memdev=ram-node{i}"));
    }
    for (i, node) in numa.nodes.iter().enumerate() {
        for socket in &node.sockets {
            a.opt("-numa", format!("cpu,node-id={i},socket-id={socket}"));
        }
    }
    for (i, row) in numa.distances.iter().enumerate() {
        for (j, d) in row.iter().enumerate().skip(i + 1) {
            a.opt("-numa", format!("dist,src={i},dst={j},val={d}"));
        }
    }
}

/// 게스트 노드 `i`의 메모리 백엔드 `id`(크기 `size_mib`): hugepages(`page`)면 memfd hugetlb, 아니면 ram. 묶는 VM은 그
/// 노드의 호스트 노드에 `policy=bind|preferred`. `shared`(공유 폴더가 있음)면 다른 프로세스와 나눠 볼 수 있는 memfd다.
fn backend(
    numa: &ResolvedNuma,
    placement: Option<&HostPlacement>,
    i: usize,
    id: &str,
    size_mib: u32,
    page: Option<PageKind>,
    shared: bool,
) -> String {
    let mut o = match page {
        Some(p) => {
            format!("memory-backend-memfd,id={id},size={size_mib}M,hugetlb=on,hugetlbsize={p}")
        }
        None if shared => format!("memory-backend-memfd,id={id},size={size_mib}M"),
        None => format!("memory-backend-ram,id={id},size={size_mib}M"),
    };
    if shared {
        o.push_str(",share=on");
    }
    if let (Some(policy), Some(host)) = (numa.memory, placement.and_then(|p| p.host_nodes.get(i))) {
        let policy = match policy {
            MemoryPolicy::Strict => "bind",
            MemoryPolicy::Preferred => "preferred",
        };
        o.push_str(&format!(",host-nodes={host},policy={policy}"));
    }
    o
}

/// `-cpu`의 값: `<model>[,enforce][,<flag>=on|off]…`(플래그는 이름순). 플래그는 그 CPU 형식의 전역 속성이라 실행 중
/// 붙이는 vCPU(`<model>-x86_64-cpu`)에도 똑같이 걸린다.
pub fn cpu_option(cpu: &ResolvedCpu) -> String {
    let mut s = cpu.model.clone();
    if cpu.enforce {
        s.push_str(",enforce");
    }
    for (name, on) in &cpu.flags {
        s.push_str(&format!(",{name}={}", if *on { "on" } else { "off" }));
    }
    s
}

/// 라이브 마이그레이션을 받을 QEMU의 인자. [`build_cmdline`]과 같은 장치에 `-incoming defer`를 더한다.
/// QEMU는 QMP `migrate-incoming`을 받을 때까지 기다리고, 받은 뒤에도 `-S`라 `cont` 전까지 멈춰 있다.
pub fn build_incoming_cmdline(
    spec: &VmRuntimeSpec,
    host: &HostProfile,
    paths: &RuntimePaths,
) -> Result<Vec<String>, CmdlineError> {
    let mut args = build_cmdline(spec, host, paths)?;
    args.push("-incoming".into());
    args.push("defer".into());
    Ok(args)
}

/// 복제본을 받는 QEMU의 인자. 게스트 장치 없이(`-machine none`) 멈춘 채(`-S`) QMP만 연다. 복제본 블록 노드와
/// NBD 서버는 QMP로 만든다.
pub fn build_replica_receiver_cmdline(qmp_socket: &Path, pidfile: &Path) -> Vec<String> {
    [
        "-machine",
        "none",
        "-nodefaults",
        "-display",
        "none",
        "-S",
        "-qmp",
    ]
    .map(String::from)
    .into_iter()
    .chain([
        format!("unix:{},server=on,wait=off", esc_path(qmp_socket)),
        "-pidfile".into(),
        pidfile.display().to_string(),
    ])
    .collect()
}

/// 실행 중 붙인 장치(순번이 켤 때 수 이상)의 루트 포트 버스 옵션. 켤 때 단 장치는 `pcie.0`이라 빈 문자열이다.
/// 포트가 있는지는 [`check_compat`]이 먼저 본다.
/// Windows on Arm의 장치(`ramfb`·USB CD-ROM)로 켜는지: `guest_os: windows`인 virt VM. q35는 명령줄이 그대로다.
fn windows_on_arm(spec: &VmRuntimeSpec) -> bool {
    spec.machine == MachineType::Virt && spec.guest_os == Some(VmGuestOs::Windows)
}

/// virtio-scsi 디스크 컨트롤러의 id(계획 88). 버스는 `vscsi0.0`이다.
pub const SCSI_CONTROLLER: &str = "vscsi0";

/// 디스크 컨트롤러를 두는지: 정의가 원하거나(`scsi_controller`) scsi 디스크가 있다.
fn wants_scsi_controller(spec: &VmRuntimeSpec) -> bool {
    spec.scsi_controller || spec.disks.iter().any(|d| d.bus == DiskBus::Scsi)
}

/// 디스크 장치의 `,serial=…`·`,wwn=…`(계획 88). 값이 없으면 빈 문자열이라 명령줄이 그대로다. WWN은 scsi 디스크만 단다
/// (virtio-blk에는 그 속성이 없고 SATA는 검증이 막는다). serial은 검증된 `[A-Za-z0-9._-]`라 이스케이프가 필요 없다.
pub fn disk_ids(serial: Option<&str>, wwn: Option<Wwn>, bus: DiskBus) -> String {
    let mut out = String::new();
    if let Some(serial) = serial {
        out.push_str(&format!(",serial={}", esc(serial)));
    }
    if let (Some(wwn), DiskBus::Scsi) = (wwn, bus) {
        out.push_str(&format!(",wwn={wwn}"));
    }
    out
}

fn hot_bus(ports: Option<(u8, &[u8])>, i: usize) -> String {
    match ports {
        Some((boot, ports)) if i >= usize::from(boot) => ports
            .get(i - usize::from(boot))
            .map_or_else(String::new, |p| format!(",bus=hp{p}")),
        _ => String::new(),
    }
}

/// RBD 이미지를 여는 `rbd` 블록 드라이버 옵션. 네임스페이스와 conf는 있을 때만 넣는다.
fn rbd_source(rbd: &RbdTarget) -> String {
    let mut s = format!("driver=rbd,pool={}", esc(&rbd.pool));
    if let Some(ns) = &rbd.namespace {
        s.push_str(&format!(",namespace={}", esc(ns)));
    }
    s.push_str(&format!(
        ",image={},user={}",
        esc(&rbd.image),
        esc(&rbd.user)
    ));
    if let Some(conf) = &rbd.conf {
        s.push_str(&format!(",conf={}", esc(conf)));
    }
    s
}

/// 기밀 VM의 `-machine` 덧붙임(설계 §4)
const CVM_MACHINE: &str = ",confidential-guest-support=cvm0";

/// 기밀 VM을 켤 노드 쪽 재료: 기밀 객체(`-object`)·펌웨어(`-bios`)
struct CvmLaunch<'a> {
    object: String,
    firmware: &'a Path,
    tdx: bool,
}

/// `cvm`을 이 노드에서 켤 `-object`와 펌웨어. 노드가 그 기술을 하지 않으면(능력 없음·KVM 아님) `ConfidentialUnavailable`.
fn cvm_launch<'a>(cvm: &RuntimeCvm, host: &'a HostProfile) -> Result<CvmLaunch<'a>, CmdlineError> {
    let unavailable = CmdlineError::ConfidentialUnavailable(cvm.tech.label());
    if host.accel != crate::host::Accel::Kvm {
        return Err(unavailable);
    }
    match cvm.tech {
        CvmTech::SevSnp => {
            let snp = host.confidential.snp.as_ref().ok_or(unavailable)?;
            Ok(CvmLaunch {
                object: format!(
                    "sev-snp-guest,id=cvm0,cbitpos={},reduced-phys-bits={},policy={:#x},host-data={}",
                    snp.cbitpos,
                    snp.reduced_phys_bits,
                    crate::cvm_measure::SNP_POLICY,
                    cvm.host_data
                ),
                firmware: &snp.firmware,
                tdx: false,
            })
        }
        CvmTech::Tdx => {
            let tdx = host.confidential.tdx.as_ref().ok_or(unavailable)?;
            // QGS 소켓은 SocketAddress라 점 표기가 아닌 JSON 꼴로 쓴다(설계 §4).
            let object = match &tdx.qgs {
                Some(path) => serde_json::json!({
                    "qom-type": "tdx-guest",
                    "id": "cvm0",
                    "sept-ve-disable": true,
                    "mrconfigid": cvm.host_data,
                    "quote-generation-socket": {"type": "unix", "path": path.display().to_string()},
                })
                .to_string(),
                None => format!(
                    "tdx-guest,id=cvm0,sept-ve-disable=on,mrconfigid={}",
                    cvm.host_data
                ),
            };
            Ok(CvmLaunch {
                object,
                firmware: &tdx.firmware,
                tdx: true,
            })
        }
    }
}

/// 기밀 VM이 쓸 수 없는 런타임 칸(설계 §2 — [`orbivisor_types::vm::VmSpec::confidential_conflicts`]와 같은 이름·차례).
/// 핫플러그 배치의 루트 포트(디스크·NIC 붙이기)는 막지 않는다.
fn cvm_conflicts(spec: &VmRuntimeSpec) -> Vec<&'static str> {
    let layout = spec.hotplug.as_ref();
    let boot = spec.cpu.vcpus();
    [
        ("machine", spec.machine == MachineType::Q35),
        ("firmware", spec.firmware == Firmware::Uefi),
        ("secure_boot", !spec.secure_boot),
        ("tpm", spec.tpm.is_none()),
        ("gpus", spec.gpus.is_empty()),
        (
            "hugepages",
            spec.numa.as_ref().is_none_or(|n| n.page.is_none()),
        ),
        (
            "max_memory_mib",
            layout.is_none_or(|l| l.max_memory_mib <= spec.memory_mib),
        ),
        (
            "max_vcpus",
            spec.cpu.max() <= boot && layout.is_none_or(|l| u32::from(l.vcpus) <= boot),
        ),
        (
            "cpu",
            spec.cpu.model == orbivisor_types::vm::CpuModel::Host && spec.cpu.flags.is_empty(),
        ),
        (
            "numa_memory",
            spec.numa.as_ref().is_none_or(|n| n.memory.is_none()),
        ),
    ]
    .into_iter()
    .filter(|(_, ok)| !ok)
    .map(|(name, _)| name)
    .collect()
}

fn check_compat(spec: &VmRuntimeSpec, host: &HostProfile) -> Result<(), CmdlineError> {
    match (spec.machine, host.arch) {
        (MachineType::Q35, Arch::X86_64) | (MachineType::Virt, Arch::Aarch64) => {}
        (machine, arch) => return Err(CmdlineError::MachineArchMismatch { machine, arch }),
    }
    if host.arch == Arch::Aarch64 && spec.firmware == Firmware::Bios {
        return Err(CmdlineError::BiosOnAarch64);
    }
    // 기밀 VM(계획 106 §2·§4): API가 막은 칸을 옛 기록으로 켤 때도 다시 보고, 이 노드가 그 기술을 하는지 본다.
    if let Some(c) = &spec.confidential {
        let conflicts = cvm_conflicts(spec);
        if !conflicts.is_empty() {
            return Err(CmdlineError::ConfidentialConflicts(conflicts.join(", ")));
        }
        cvm_launch(c, host)?;
    }
    if spec.secure_boot {
        if spec.firmware != Firmware::Uefi {
            return Err(CmdlineError::SecureBootNeedsUefi);
        }
        if host.secure_boot.is_none() {
            return Err(CmdlineError::NoSecureBootFirmware);
        }
    }
    let sata = spec.disks.iter().filter(|d| d.bus == DiskBus::Sata).count();
    if sata > 0 && spec.machine != MachineType::Q35 {
        return Err(CmdlineError::SataRequiresQ35);
    }
    if spec.cdroms.len() > MAX_CDROMS {
        return Err(CmdlineError::TooManyCdroms);
    }
    // q35는 SATA 디스크·CD-ROM·씨앗이 내장 AHCI 포트를 나눠 쓴다. virt의 CD는 virtio-scsi에 단다.
    let drives =
        spec.cdroms.len() + usize::from(spec.cloud_init.is_some()) + usize::from(spec.tools_cd);
    let sata_devices = match spec.machine {
        MachineType::Q35 => sata + drives,
        MachineType::Virt => sata,
    };
    if sata_devices > Q35_SATA_PORTS {
        return Err(CmdlineError::TooManySataDevices);
    }
    if !spec.gpus.is_empty() && !host.vfio {
        return Err(CmdlineError::GpuVfioMissing);
    }
    if spec.gpus.len() > crate::gpu::MAX_GPUS {
        return Err(CmdlineError::TooManyGpus);
    }
    if let Some(layout) = &spec.hotplug {
        check_layout(spec, host, layout)?;
    }
    Ok(())
}

fn check_layout(
    spec: &VmRuntimeSpec,
    host: &HostProfile,
    layout: &HotplugLayout,
) -> Result<(), CmdlineError> {
    // aarch64 `virt`는 CPU 핫플러그가 없다(QEMU 11.1까지).
    let boot = spec.cpu.vcpus();
    if host.arch == Arch::Aarch64 && (spec.cpu.max() > boot || u32::from(layout.vcpus) > boot) {
        return Err(CmdlineError::CpuHotplugUnsupported);
    }
    if layout.ports > HOTPLUG_PORTS {
        return Err(CmdlineError::TooManyPorts);
    }
    // GPU VM(계획 94-4)은 메모리 상한이 있어도 virtio-mem을 달지 않는다: vfio가 게스트 메모리를 모두 고정(pin)하므로
    // 꽂고 빼는 메모리·balloon이 소용없다(청구 검사가 `max_memory_mib`를 막고, 여기서는 옛 배치로 켤 때도 빠진다).
    let missing = |kind, count: usize, boot: u8, ports: &[u8]| {
        (usize::from(boot)..count)
            .find(|&i| ports.get(i - usize::from(boot)).is_none())
            .map(|i| CmdlineError::MissingPort(kind, i))
    };
    if let Some(e) = missing(
        "disk",
        spec.disks.len(),
        layout.boot_disks,
        &layout.disk_ports,
    )
    .or_else(|| missing("nic", spec.nics.len(), layout.boot_nics, &layout.nic_ports))
    {
        return Err(e);
    }
    Ok(())
}

/// 파일 복원 도우미 VM의 사용자 내리기(계획 69 §7.4). QEMU가 블록 장치·NBD 연결·소켓·로그를 다 연 뒤 바꾼다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperDrop {
    /// `-run-with user=<이름>`(QEMU 9.1+)
    RunWith(String),
    /// `-runas <이름>`(QEMU 9.0까지 — 10.x는 받되 경고)
    Runas(String),
}

/// 파일 복원 도우미 VM의 디스크 하나: 읽기 전용 백업 원본과 그 위 버리는 덮개(qcow2, backing은 명령줄에서만)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperDisk<'a> {
    pub source: &'a LiveRestoreSource,
    pub overlay: &'a Path,
    /// 암호화 풀 백업(계획 103-3)이면 마스터 키로 봉한 원본 문구(체인 층마다 같은 DEK)
    pub secret: Option<&'a crate::SealedSecret>,
}

/// 파일 복원 도우미 VM(계획 69 §7.4)의 인자 재료
#[derive(Debug, Clone)]
pub struct RestoreHelperArgs<'a> {
    /// 세션 id(`-name orbivisor-fr-<id>` — 남은 것 치우기가 명령줄로 알아본다)
    pub id: uuid::Uuid,
    pub arch: Arch,
    pub accel: crate::host::Accel,
    pub kernel: &'a Path,
    pub initrd: &'a Path,
    pub memory_mib: u32,
    pub vcpus: u32,
    pub disks: &'a [HelperDisk<'a>],
    /// 에이전트 채널(virtio-serial)의 호스트 쪽 유닉스 소켓(QEMU가 서버)
    pub ctl_socket: &'a Path,
    /// 직렬 콘솔 로그(덧붙여 씀 — opld 지킴이가 크기를 자른다)
    pub console_log: &'a Path,
    pub drop: Option<HelperDrop>,
    /// seccomp `-sandbox`(seccomp로 빌드한 QEMU만)
    pub sandbox: bool,
    /// TCG 번역 캐시 크기(MiB, 계획 99 §5 — [`crate::HostProfile::tcg_tb_size_mib`]). 0이면 QEMU 기본.
    pub tcg_tb_size_mib: u32,
    /// 봉한 원본 문구가 있으면 그 실행 마스터 키 파일(계획 103-3 — `-object secret,id=master0,file=`)
    pub master_file: Option<&'a Path>,
    /// 게스트 에이전트를 넣는 도우미(계획 96-8): 덮개 없이 NBD 디스크에 바로 쓰고 커널 명령줄에 `opl.write=1`을 준다.
    pub writable: bool,
}

/// 도우미 VM 디스크 수 상한(virtio-blk-pci는 PCI 자리 하나씩 — q35·virt 모두 넉넉히 남는 수)
pub const MAX_HELPER_DISKS: usize = 24;

/// 프록시 VM(계획 178-2)의 virtio-serial 포트. `orbivisor_restore::proxy::PORT_NAME`과 같아야 한다(orbivisor-driver 시험이 본다).
pub const PROXY_PORT: &str = "org.orbivisor.proxy.0";

/// 도우미 이미지의 통신 규약 판(`opl.proto=` — 에이전트가 다르면 끈다). `orbivisor_restore::proto::PROTO_VERSION`과 같아야
/// 한다(orbivisor-driver 시험이 본다).
pub const HELPER_PROTO: u32 = 4;

/// 파일 복원 도우미 VM의 QEMU 인자(바이너리 제외, 계획 69 §7.4). 펌웨어 없이 커널을 바로 올리고(`-kernel`·`-initrd`),
/// 장치는 디스크마다 virtio-blk(읽기 전용 원본 → 덮개), virtio-serial 하나, virtio-rng, 직렬 콘솔(파일)뿐이다 —
/// 네트워크·화면·USB가 없다. 원본은 `read-only=on`(NBD는 다시 붙지 않음 — 끊기면 세션이 실패한다), 옛 풀 백업은 체인을
/// 명시한 json. 디스크마다 `serial=opl-disk{i}`로 에이전트가 번호를 맞춘다. 순수 함수다.
pub fn build_restore_helper_cmdline(
    a: &RestoreHelperArgs<'_>,
) -> Result<Vec<String>, CmdlineError> {
    use crate::host::Accel;
    if a.disks.len() > MAX_HELPER_DISKS {
        return Err(CmdlineError::TooManyHelperDisks(a.disks.len()));
    }
    let mut v = Args::default();
    v.opt("-name", format!("orbivisor-fr-{}", a.id));
    v.flag("-nodefaults");
    v.flag("-no-user-config");
    v.opt("-display", "none".into());
    v.opt("-net", "none".into());
    // TCG 번역 캐시 크기는 `-accel`로만 준다(계획 99 §5) — 그때 `-machine`에는 `accel=`을 적지 않는다.
    let tcg = tcg_accel(a.accel, a.tcg_tb_size_mib);
    let accel = match tcg {
        Some(_) => String::new(),
        None => format!(",accel={}", a.accel.as_str()),
    };
    let (machine, cpu, console) = match a.arch {
        Arch::X86_64 => (
            format!("q35{accel}"),
            match a.accel {
                Accel::Tcg => "max",
                Accel::Kvm | Accel::Hvf => "host",
            },
            "ttyS0",
        ),
        Arch::Aarch64 => (
            match a.accel {
                // HVF는 GICv3를 QEMU 판에 따라 받지 못한다 — 기본(GICv2)으로 둔다.
                Accel::Hvf => format!("virt{accel}"),
                Accel::Kvm | Accel::Tcg => format!("virt{accel},gic-version=max"),
            },
            match a.accel {
                // TCG의 `max`는 포인터 인증(QARMA)을 흉내 내 느리다 — 구현 정의 알고리즘이 훨씬 빠르다(§4).
                Accel::Tcg => "max,pauth-impdef=on",
                Accel::Kvm | Accel::Hvf => "host",
            },
            "ttyAMA0",
        ),
    };
    v.opt("-machine", machine);
    if let Some(tcg) = tcg {
        v.opt("-accel", tcg);
    }
    v.opt("-cpu", cpu.into());
    v.opt("-smp", a.vcpus.to_string());
    v.opt("-m", format!("{}M", a.memory_mib));
    v.opt("-kernel", a.kernel.display().to_string());
    v.opt("-initrd", a.initrd.display().to_string());
    v.opt(
        "-append",
        format!(
            "console={console} panic=-1 quiet opl.session={} opl.proto={HELPER_PROTO}{}",
            a.id,
            if a.writable { " opl.write=1" } else { "" }
        ),
    );
    if let Some(master) = a.master_file {
        v.opt(
            "-object",
            format!(
                "secret,id={},format=raw,file={}",
                crate::MASTER_SECRET,
                esc_path(master)
            ),
        );
    }
    for (i, d) in a.disks.iter().enumerate() {
        if a.writable {
            // 암호화 볼륨은 `qemu-nbd`가 풀어 내보내므로 여기에는 문구가 없다.
            let (LiveRestoreSource::Nbd { socket, export }, None) = (d.source, d.secret) else {
                return Err(CmdlineError::WritableHelperDisk);
            };
            v.opt(
                "-blockdev",
                format!(
                    "driver=nbd,server.type=unix,server.path={},export={},node-name=src{i}",
                    esc_path(socket),
                    esc(export)
                ),
            );
            v.opt(
                "-device",
                format!("virtio-blk-pci,drive=src{i},serial=opl-disk{i}"),
            );
            continue;
        }
        if let Some(sealed) = d.secret {
            v.opt("-object", sealed.object(&format!("src{i}-sec")));
        }
        v.opt(
            "-blockdev",
            helper_source(i, d.source, d.secret.map(|_| format!("src{i}-sec"))),
        );
        // 암호화 원본의 덮개도 같은 문구로 암호화한다(계획 103-3 — 게스트가 쓴 것이 노드 디스크에 평문으로 남지 않게).
        let encrypt = match d.secret {
            Some(_) => format!(",encrypt.format=luks,encrypt.key-secret=src{i}-sec"),
            None => String::new(),
        };
        v.opt(
            "-blockdev",
            format!(
                "driver=qcow2,file.driver=file,file.filename={},backing=src{i},node-name=ov{i}{encrypt}",
                esc_path(d.overlay)
            ),
        );
        v.opt(
            "-device",
            format!("virtio-blk-pci,drive=ov{i},serial=opl-disk{i}"),
        );
    }
    v.opt("-device", "virtio-serial-pci".into());
    v.opt(
        "-chardev",
        format!(
            "socket,id=ctl,path={},server=on,wait=off",
            esc_path(a.ctl_socket)
        ),
    );
    v.opt(
        "-device",
        "virtserialport,chardev=ctl,name=org.orbivisor.restore.0".into(),
    );
    v.opt("-device", "virtio-rng-pci".into());
    v.opt(
        "-chardev",
        format!("file,id=con,path={},append=on", esc_path(a.console_log)),
    );
    v.opt("-serial", "chardev:con".into());
    v.flag("-no-reboot");
    match &a.drop {
        Some(HelperDrop::RunWith(user)) => v.opt("-run-with", format!("user={}", esc(user))),
        Some(HelperDrop::Runas(user)) => v.opt("-runas", user.clone()),
        None => {}
    }
    if a.sandbox {
        // seccomp는 사용자를 바꾸기 전에 걸린다: `elevateprivileges=deny`면 QEMU 자신의 setuid가 SIGSYS로 죽는다(Rocky
        // qemu-kvm 10.1에서 확인). 내린 뒤에는 root로 돌아갈 수 없으므로 그때만 뺀다.
        let sandbox = if a.drop.is_some() {
            HELPER_SANDBOX_DROPPED
        } else {
            HELPER_SANDBOX
        };
        v.opt("-sandbox", sandbox.into());
    }
    Ok(v.0)
}

/// TCG 번역 캐시 크기를 정한 가속기 인자(계획 99 §5, `tcg,tb-size=<MiB>`). TCG가 아니거나 크기가 0이면 없다.
fn tcg_accel(accel: crate::host::Accel, tb_size_mib: u32) -> Option<String> {
    (accel == crate::host::Accel::Tcg && tb_size_mib > 0)
        .then(|| format!("tcg,tb-size={tb_size_mib}"))
}

/// 도우미 VM의 seccomp 설정(§7.2): 옛 시스템 호출·권한 올리기·새 프로세스·자원 바꾸기를 막는다.
pub const HELPER_SANDBOX: &str =
    "on,obsolete=deny,elevateprivileges=deny,spawn=deny,resourcecontrol=deny";
/// 일반 VM QEMU의 seccomp 설정(계획 98-1): 도우미와 같다. `spawn`·`elevateprivileges`를 막으므로 `-daemonize`(fork·setsid)와
/// 함께 쓰지 못한다 — 드라이버가 새 세션으로 띄운다. 미리 잡는 메모리(`prealloc-threads`)와는 함께 된다(QEMU 10.1에서 확인).
pub const VM_SANDBOX: &str = HELPER_SANDBOX;
/// 사용자를 내리는 도우미의 seccomp 설정([`HELPER_SANDBOX`]에서 `elevateprivileges=deny`를 뺌)
pub const HELPER_SANDBOX_DROPPED: &str = "on,obsolete=deny,spawn=deny,resourcecontrol=deny";

/// 도우미 디스크 원본(`src{i}`)의 `-blockdev` 값 — 늘 읽기 전용, NBD는 다시 붙지 않는다.
fn helper_source(i: usize, source: &LiveRestoreSource, secret: Option<String>) -> String {
    let node = format!("src{i}");
    match source {
        LiveRestoreSource::Nbd { socket, export } => format!(
            "driver=nbd,server.type=unix,server.path={},export={},read-only=on,node-name={node}",
            esc_path(socket),
            esc(export)
        ),
        LiveRestoreSource::Qcow2 { chain } => {
            let mut node_json = serde_json::Value::Null;
            for file in chain.iter().rev() {
                node_json = serde_json::json!({
                    "driver": "qcow2",
                    "read-only": true,
                    "file": { "driver": "file", "filename": file, "read-only": true },
                    "backing": node_json,
                });
                if let Some(id) = &secret {
                    node_json["encrypt"] =
                        serde_json::json!({ "format": "luks", "key-secret": id });
                }
            }
            node_json["node-name"] = serde_json::json!(node);
            node_json.to_string()
        }
    }
}

#[derive(Default)]
struct Args(Vec<String>);

impl Args {
    fn flag(&mut self, flag: &str) {
        self.0.push(flag.to_string());
    }

    fn opt(&mut self, flag: &str, value: String) {
        self.0.push(flag.to_string());
        self.0.push(value);
    }
}

/// QEMU 옵션 값 안의 쉼표는 두 번 써서 이스케이프한다.
fn esc(s: &str) -> String {
    s.replace(',', ",,")
}

fn esc_path(p: &Path) -> String {
    esc(&p.display().to_string())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use orbivisor_types::cpu::CpuSource;
    use orbivisor_types::runtime::{
        DiskKind, NO_PORT, RbdTarget, RuntimeCdrom, RuntimeDisk, RuntimeMedium, RuntimeNic,
    };
    use orbivisor_types::vm::{CpuModel, CpuSpec};
    use uuid::Uuid;

    use super::*;
    use crate::host::{Accel, BoxImage};

    /// 강한 격리 컨테이너(계획 176): 펌웨어, 화면, USB 없이 이미지의 커널로 켜고 직렬 포트를 소켓으로 낸다.
    #[test]
    fn a_container_with_its_own_kernel_boots_it_directly() {
        use orbivisor_types::container::{ContainerIsolation, ContainerSpec};
        let image = BoxImage {
            kernel: "/img/vmlinuz".into(),
            initrd: "/img/initrd.img".into(),
        };
        let own = Some(ContainerSpec {
            isolation: ContainerIsolation::Vm,
            ..Default::default()
        });
        for (mut spec, mut host, tty) in [
            (x86_spec(), x86_host(), "ttyS0"),
            (mac_spec(), mac_host(), "ttyAMA0"),
        ] {
            let plain = build_cmdline(&spec, &host, &paths()).unwrap();
            spec.container = own;
            let refused = build_cmdline(&spec, &host, &paths());
            assert_eq!(refused, Err(CmdlineError::NoBoxImage));
            host.box_image = Some(image.clone());
            let args = build_cmdline(&spec, &host, &paths()).unwrap();
            let value = |of: &[String], flag: &str| {
                let at = of.iter().position(|a| a == flag);
                at.map(|i| of[i + 1].clone())
            };
            assert_eq!(value(&args, "-kernel").unwrap(), "/img/vmlinuz");
            assert_eq!(value(&args, "-initrd").unwrap(), "/img/initrd.img");
            assert_eq!(
                value(&args, "-append").unwrap(),
                format!("console={tty} quiet panic=-1 net.ifnames=0 opl.box=1")
            );
            assert_eq!(value(&args, "-serial").unwrap(), "chardev:serial0");
            assert_eq!(value(&args, "-display").unwrap(), "none");
            let all = args.join(" ");
            assert!(all.contains("/tty.sock,server=on,wait=off"), "{all}");
            assert!(all.contains("virtio-rng-pci"), "{all}");
            for gone in ["pflash", "-bios", "-vnc", "usb-", "VGA", "virtio-gpu"] {
                assert!(!all.contains(gone), "{gone}: {all}");
            }
            // 이미지가 있는 노드의 VM은 그대로다.
            spec.container = None;
            assert_eq!(build_cmdline(&spec, &host, &paths()).unwrap(), plain);
            assert!(!plain.iter().any(|a| a == "-kernel" || a == "-display"));
        }
    }

    /// 부하 분산 프록시(계획 178-2)는 컨테이너와 같은 모양에 에이전트 포트가 하나 더 있다.
    #[test]
    fn a_proxy_boots_the_kernel_with_its_own_port() {
        let mut spec = x86_spec();
        let mut host = x86_host();
        spec.disks.clear();
        spec.appliance = Some(orbivisor_types::lb_proxy::VmAppliance {
            load_balancer: Uuid::nil(),
        });
        let refused = build_cmdline(&spec, &host, &paths());
        assert_eq!(refused, Err(CmdlineError::NoBoxImage));
        host.box_image = Some(BoxImage {
            kernel: "/img/vmlinuz".into(),
            initrd: "/img/proxy.img".into(),
        });
        let all = build_cmdline(&spec, &host, &paths()).unwrap().join(" ");
        for part in [
            "-initrd /img/proxy.img",
            "net.ifnames=0 opl.proxy=1",
            "/lbp.sock,server=on,wait=off",
            "virtserialport,bus=proxyser.0,chardev=proxy0,name=org.orbivisor.proxy.0",
            "-display none",
        ] {
            assert!(all.contains(part), "{part}: {all}");
        }
        for gone in ["pflash", "-bios", "-vnc", "virtio-blk", "opl.box"] {
            assert!(!all.contains(gone), "{gone}: {all}");
        }
    }

    /// 이미 갈아탄 디스크(`pivoted`, 리뷰 1 I3)는 다시 켜도 대상(`disk{i}`)에 붙는다 — 다른 디스크는 그대로 오버레이에.
    #[test]
    fn pivoted_live_restore_disks_attach_their_target() {
        let spec = x86_spec();
        let disk = |i: usize, pivoted| LiveRestoreDisk {
            source: LiveRestoreSource::Nbd {
                socket: "/run/orbivisor/bk.sock".into(),
                export: format!("disk{i}"),
            },
            overlay: format!("/var/lib/orbivisor/vm/x/lr-disk{i}.qcow2").into(),
            pivoted,
        };
        let args = build_live_restore_cmdline(
            &spec,
            &x86_host(),
            &paths(),
            &[disk(0, false), disk(1, true)],
        )
        .unwrap();
        assert!(args.iter().any(|a| a.ends_with("node-name=disk0-lr")));
        assert!(!args.iter().any(|a| a.contains("disk1-lr")), "{args:?}");
        let devices: Vec<&str> = args
            .windows(2)
            .filter(|w| w[0] == "-device" && w[1].contains("id=disk"))
            .map(|w| w[1].as_str())
            .collect();
        assert!(devices[0].contains("drive=disk0-lr,"), "{devices:?}");
        assert!(devices[1].contains("drive=disk1,"), "{devices:?}");
    }

    /// 계획 68 §11.2: 라이브 복원 VM은 디스크마다 백업 → 오버레이를 두고 장치를 오버레이에 붙인다(`rerror`·`werror`=stop).
    /// 대상 볼륨 노드(`disk{i}`)는 그대로 있되 장치에 붙지 않는다. 디스크 아닌 인자는 보통 명령줄과 같다.
    #[test]
    fn live_restore_wires_backup_overlay_and_target() {
        let spec = x86_spec();
        let live = [
            LiveRestoreDisk {
                source: LiveRestoreSource::Nbd {
                    socket: "/run/orbivisor/bk,1.sock".into(),
                    export: "disk0".into(),
                },
                overlay: "/var/lib/orbivisor/vm/x/lr-disk0.qcow2".into(),
                pivoted: false,
            },
            LiveRestoreDisk {
                source: LiveRestoreSource::Qcow2 {
                    chain: vec!["/bk/b2/disk1.qcow2".into(), "/bk/b1/disk1.qcow2".into()],
                },
                overlay: "/var/lib/orbivisor/vm/x/lr-disk1.qcow2".into(),
                pivoted: false,
            },
        ];
        let args = build_live_restore_cmdline(&spec, &x86_host(), &paths(), &live).unwrap();
        let plain = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        let blockdevs: Vec<&str> = args
            .windows(2)
            .filter(|w| w[0] == "-blockdev")
            .map(|w| w[1].as_str())
            .collect();
        assert_eq!(
            blockdevs[0],
            "driver=nbd,server.type=unix,server.path=/run/orbivisor/bk,,1.sock,export=disk0,reconnect-delay=300,read-only=on,node-name=disk0-lrsrc"
        );
        assert_eq!(
            blockdevs[1],
            "driver=qcow2,file.driver=file,file.filename=/var/lib/orbivisor/vm/x/lr-disk0.qcow2,backing=disk0-lrsrc,node-name=disk0-lr"
        );
        assert_eq!(
            blockdevs[2],
            "driver=file,filename=/var/lib/orbivisor/pools/local/web-01-root.qcow2,node-name=disk0-file"
        );
        assert_eq!(blockdevs[3], "driver=qcow2,file=disk0-file,node-name=disk0");
        // 옛 백업 체인은 backing을 명시한 json(자식 → 부모 → 끝은 null)
        let chain: serde_json::Value = serde_json::from_str(blockdevs[4]).unwrap();
        assert_eq!(chain["node-name"], "disk1-lrsrc");
        assert_eq!(chain["read-only"], true);
        assert_eq!(chain["file"]["filename"], "/bk/b2/disk1.qcow2");
        assert_eq!(chain["backing"]["file"]["filename"], "/bk/b1/disk1.qcow2");
        assert_eq!(chain["backing"]["backing"], serde_json::Value::Null);
        assert!(blockdevs[5].ends_with("backing=disk1-lrsrc,node-name=disk1-lr"));
        let devices: Vec<&str> = args
            .windows(2)
            .filter(|w| w[0] == "-device" && w[1].contains("id=disk"))
            .map(|w| w[1].as_str())
            .collect();
        assert_eq!(
            devices,
            [
                "virtio-blk-pci,drive=disk0-lr,id=disk0-dev,bootindex=1,rerror=stop,werror=stop",
                "ide-hd,drive=disk1-lr,bus=ide.0,id=disk1-dev,rerror=stop,werror=stop",
            ]
        );
        // 디스크 인자를 빼면 보통 명령줄과 같다.
        let others = |a: &[String]| -> Vec<String> {
            let mut out = Vec::new();
            let mut it = a.iter().peekable();
            while let Some(x) = it.next() {
                if (x == "-blockdev" || x == "-device")
                    && it.peek().is_some_and(|v| v.contains("disk"))
                {
                    it.next();
                    continue;
                }
                out.push(x.clone());
            }
            out
        };
        assert_eq!(others(&args), others(&plain));
        // 보통 명령줄에는 오류 정책을 더하지 않는다(라이브 복원이 아닌 VM은 지금과 같음 — §13).
        assert!(!plain.iter().any(|a| a.contains("rerror")));
        // 디스크 수가 다르면 거절
        assert_eq!(
            build_live_restore_cmdline(&spec, &x86_host(), &paths(), &live[..1]),
            Err(CmdlineError::LiveRestoreDisks { disks: 2, wired: 1 })
        );
    }

    #[test]
    fn replica_receiver_has_no_guest_devices() {
        let args = build_replica_receiver_cmdline(
            Path::new("/run/orbivisor/replica-x,y/qmp.sock"),
            Path::new("/run/orbivisor/replica-x,y/qemu.pid"),
        );
        assert_eq!(
            args,
            [
                "-machine",
                "none",
                "-nodefaults",
                "-display",
                "none",
                "-S",
                "-qmp",
                "unix:/run/orbivisor/replica-x,,y/qmp.sock,server=on,wait=off",
                "-pidfile",
                "/run/orbivisor/replica-x,y/qemu.pid",
            ]
        );
    }

    fn x86_host() -> HostProfile {
        HostProfile {
            vfio: false,
            mem_merge: true,
            tcg_tb_size_mib: 0,
            confidential: Default::default(),
            arch: Arch::X86_64,
            accel: Accel::Kvm,
            box_image: None,
            ft_qemu: None,
            qemu_binary: PathBuf::from("/usr/bin/qemu-system-x86_64"),
            uefi_code: PathBuf::from("/usr/share/OVMF/OVMF_CODE.fd"),
            uefi_vars_template: PathBuf::from("/usr/share/OVMF/OVMF_VARS.fd"),
            secure_boot: None,
        }
    }

    fn mac_host() -> HostProfile {
        HostProfile::homebrew_hvf(Path::new("/opt/homebrew/share/qemu"))
    }

    fn paths() -> RuntimePaths {
        RuntimePaths::new(Path::new("/run/orbivisor"), Uuid::nil()).unwrap()
    }

    fn x86_spec() -> VmRuntimeSpec {
        VmRuntimeSpec {
            tpm_key: None,
            gpus: Vec::new(),
            shares: vec![],
            guest_os: None,
            scsi_controller: false,
            id: Uuid::nil(),
            name: "web-01".into(),
            cpu: CpuSpec {
                emulator: None,
                policy: Default::default(),
                thread_policy: None,
                flags: Vec::new(),
                sockets: 1,
                cores: 4,
                model: CpuModel::Host,
                max_vcpus: None,
            },
            memory_mib: 8192,
            firmware: Firmware::Uefi,
            machine: MachineType::Q35,
            disks: vec![
                RuntimeDisk {
                    shared: false,
                    secrets: Default::default(),
                    read_only: false,
                    serial: None,
                    wwn: None,
                    path: "/var/lib/orbivisor/pools/local/web-01-root.qcow2".into(),
                    kind: DiskKind::File,
                    rbd: None,
                    format: ImageFormat::Qcow2,
                    bus: DiskBus::VirtioBlk,
                    boot_order: Some(1),
                    discard: false,
                },
                RuntimeDisk {
                    shared: false,
                    secrets: Default::default(),
                    read_only: false,
                    serial: None,
                    wwn: None,
                    path: "/var/lib/orbivisor/pools/local/web-01-data.raw".into(),
                    kind: DiskKind::File,
                    rbd: None,
                    format: ImageFormat::Raw,
                    bus: DiskBus::Sata,
                    boot_order: None,
                    discard: false,
                },
            ],
            nics: vec![
                RuntimeNic {
                    mac: "52:54:00:12:34:56".parse().unwrap(),
                    model: NicModel::Virtio,
                    queues: 1,
                    backend: NicBackend::Tap {
                        ifname: "tap0i0".into(),
                        bridge: "vmbr0".into(),
                        vlan: Some(10),
                        mtu: None,
                        ovn_port: None,
                        qos: None,
                    },
                },
                RuntimeNic {
                    mac: "52:54:00:12:34:57".parse().unwrap(),
                    model: NicModel::E1000e,
                    queues: 1,
                    backend: NicBackend::User,
                },
            ],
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

    fn mac_spec() -> VmRuntimeSpec {
        VmRuntimeSpec {
            machine: MachineType::Virt,
            disks: vec![RuntimeDisk {
                shared: false,
                secrets: Default::default(),
                read_only: false,
                serial: None,
                wwn: None,
                path: "/tmp/opl/root.qcow2".into(),
                kind: DiskKind::File,
                rbd: None,
                format: ImageFormat::Qcow2,
                bus: DiskBus::VirtioBlk,
                boot_order: Some(1),
                discard: false,
            }],
            nics: vec![RuntimeNic {
                mac: "52:54:00:12:34:56".parse().unwrap(),
                model: NicModel::Virtio,
                queues: 1,
                backend: NicBackend::User,
            }],
            ..x86_spec()
        }
    }

    #[test]
    fn x86_kvm_uefi_full() {
        let args = build_cmdline(&x86_spec(), &x86_host(), &paths()).unwrap();
        insta::assert_snapshot!(args.join("\n"));
    }

    #[test]
    fn aarch64_hvf_minimal() {
        let args = build_cmdline(&mac_spec(), &mac_host(), &paths()).unwrap();
        insta::assert_snapshot!(args.join("\n"));
    }

    /// 받는 쪽은 원본과 같은 장치(블록 노드 이름·장치 id)에 `-incoming defer`만 더한다.
    #[test]
    fn incoming_adds_defer_to_the_same_devices() {
        let normal = build_cmdline(&x86_spec(), &x86_host(), &paths()).unwrap();
        let incoming = build_incoming_cmdline(&x86_spec(), &x86_host(), &paths()).unwrap();
        assert_eq!(incoming[..normal.len()], normal[..]);
        assert_eq!(incoming[normal.len()..], ["-incoming", "defer"]);
        assert!(incoming.contains(&"-S".to_string()));
        assert!(!normal.contains(&"-incoming".to_string()));
        // 맞지 않는 조합은 똑같이 거절한다.
        assert_eq!(
            build_incoming_cmdline(&x86_spec(), &mac_host(), &paths()).unwrap_err(),
            CmdlineError::MachineArchMismatch {
                machine: MachineType::Q35,
                arch: Arch::Aarch64
            }
        );
    }

    /// 암호화 디스크(계획 103 §5): 마스터 키 파일 객체와 디스크·층마다 봉한 secret 객체, 형식 노드는 qcow2 내장 LUKS·raw는
    /// `luks` 드라이버. 문구 글은 명령줄에 없다. 평문 층은 그대로다.
    #[test]
    fn encrypted_disks_take_sealed_secrets_per_layer() {
        use crate::secret::{LaunchSecrets, MasterKey};
        use orbivisor_types::disk_key::{Dek, DiskSecret};
        use orbivisor_types::runtime::DiskSecrets;
        let (top, base, data) = (
            DiskSecret::from(&Dek::from_bytes([1; 32])),
            DiskSecret::from(&Dek::from_bytes([2; 32])),
            DiskSecret::from(&Dek::from_bytes([3; 32])),
        );
        let mut spec = x86_spec();
        spec.disks[0].secrets = DiskSecrets {
            image: Some(top.clone()),
            backing: vec![Some(base.clone()), None],
        };
        spec.disks[1].secrets.image = Some(data.clone());
        let master = MasterKey::from_bytes([9; 32]);
        let sealed = LaunchSecrets::seal(
            &master,
            "/run/orbivisor/vm/x/master.key".into(),
            &spec.disks,
        )
        .unwrap();
        let passed = [
            Some(PassedDisk {
                fd: 30,
                backing: vec![
                    PassedImage {
                        fd: 31,
                        format: ImageFormat::Qcow2,
                    },
                    PassedImage {
                        fd: 32,
                        format: ImageFormat::Raw,
                    },
                ],
            }),
            None,
        ];
        let fds = PassedFds {
            disks: &passed,
            secrets: Some(&sealed),
            ..Default::default()
        };
        let args = build_vm_cmdline(&spec, &x86_host(), &paths(), &[], &fds, false).unwrap();
        let opts = |flag: &str| -> Vec<String> {
            args.windows(2)
                .filter(|w| w[0] == flag)
                .map(|w| w[1].clone())
                .collect()
        };
        let objects = opts("-object");
        let secrets: Vec<&String> = objects
            .iter()
            .filter(|o| o.starts_with("secret,"))
            .collect();
        assert_eq!(
            secrets[0],
            "secret,id=master0,format=raw,file=/run/orbivisor/vm/x/master.key"
        );
        let d0 = sealed.disks[0].image.as_ref().unwrap();
        assert_eq!(secrets[1], &d0.object("disk0-sec"));
        assert!(
            secrets[1].starts_with("secret,id=disk0-sec,data=")
                && secrets[1].contains(",keyid=master0,iv=")
                && secrets[1].ends_with(",format=base64"),
            "{}",
            secrets[1]
        );
        assert!(secrets[2].starts_with("secret,id=disk0-b0-sec,data="));
        assert!(secrets[3].starts_with("secret,id=disk1-sec,data="));
        assert_eq!(secrets.len(), 4);
        let blockdevs = opts("-blockdev");
        assert_eq!(
            &blockdevs[..7],
            [
                "driver=file,filename=/dev/fdset/102,node-name=disk0-b1-file,read-only=on",
                "driver=raw,file=disk0-b1-file,node-name=disk0-b1,read-only=on",
                "driver=file,filename=/dev/fdset/101,node-name=disk0-b0-file,read-only=on",
                "driver=qcow2,encrypt.format=luks,encrypt.key-secret=disk0-b0-sec,file=disk0-b0-file,node-name=disk0-b0,read-only=on,backing=disk0-b1",
                "driver=file,filename=/dev/fdset/100,node-name=disk0-file",
                "driver=qcow2,encrypt.format=luks,encrypt.key-secret=disk0-sec,file=disk0-file,node-name=disk0,backing=disk0-b0",
                "driver=file,filename=/var/lib/orbivisor/pools/local/web-01-data.raw,node-name=disk1-file",
            ]
        );
        assert_eq!(
            blockdevs[7],
            "driver=luks,key-secret=disk1-sec,file=disk1-file,node-name=disk1"
        );
        let line = args.join(" ");
        for s in [&top, &base, &data] {
            assert!(!line.contains(s.expose()), "passphrase on the command line");
        }
        // 경로로 여는 디스크는 층의 문구를 `backing.` 옵션으로 준다.
        let by_path = PassedFds {
            secrets: Some(&sealed),
            ..Default::default()
        };
        let args = build_vm_cmdline(&spec, &x86_host(), &paths(), &[], &by_path, false).unwrap();
        assert!(args.iter().any(|a| a.starts_with("driver=qcow2,encrypt.format=luks,encrypt.key-secret=disk0-sec,file=disk0-file,node-name=disk0,backing.encrypt.format=luks,backing.encrypt.key-secret=disk0-b0-sec")), "{args:?}");
        // 평문 디스크만 있으면 봉할 것이 없고 명령줄은 지금과 같다.
        assert!(LaunchSecrets::seal(&master, "/m".into(), &x86_spec().disks).is_none());
    }

    /// 넘긴 디스크(계획 98-2)는 fdset으로 열고 backing 체인을 노드로 명시한다(아래부터). 넘기지 않은 디스크는 경로 그대로다.
    #[test]
    fn passed_disks_open_their_fdsets_with_an_explicit_chain() {
        let spec = x86_spec();
        let passed = [
            Some(PassedDisk {
                fd: 30,
                backing: vec![
                    PassedImage {
                        fd: 31,
                        format: ImageFormat::Qcow2,
                    },
                    PassedImage {
                        fd: 32,
                        format: ImageFormat::Raw,
                    },
                ],
            }),
            None,
        ];
        let fds = PassedFds {
            disks: &passed,
            ..Default::default()
        };
        let args = build_vm_cmdline(&spec, &x86_host(), &paths(), &[], &fds, false).unwrap();
        let opts = |flag: &str| -> Vec<String> {
            args.windows(2)
                .filter(|w| w[0] == flag)
                .map(|w| w[1].clone())
                .collect()
        };
        assert_eq!(
            opts("-add-fd"),
            [
                "fd=30,set=100,opaque=disk0",
                "fd=32,set=102,opaque=disk0-b1",
                "fd=31,set=101,opaque=disk0-b0",
            ]
        );
        let blockdevs = opts("-blockdev");
        assert_eq!(
            &blockdevs[..6],
            [
                "driver=file,filename=/dev/fdset/102,node-name=disk0-b1-file,read-only=on",
                "driver=raw,file=disk0-b1-file,node-name=disk0-b1,read-only=on",
                "driver=file,filename=/dev/fdset/101,node-name=disk0-b0-file,read-only=on",
                "driver=qcow2,file=disk0-b0-file,node-name=disk0-b0,read-only=on,backing=disk0-b1",
                "driver=file,filename=/dev/fdset/100,node-name=disk0-file",
                "driver=qcow2,file=disk0-file,node-name=disk0,backing=disk0-b0",
            ]
        );
        assert_eq!(
            blockdevs[6],
            "driver=file,filename=/var/lib/orbivisor/pools/local/web-01-data.raw,node-name=disk1-file"
        );
        // backing 없는 qcow2(헤더에도 없다)는 backing을 적지 않고, 받는 쪽도 같은 디스크 인자다.
        let alone = [Some(PassedDisk {
            fd: 30,
            backing: Vec::new(),
        })];
        let fds = PassedFds {
            disks: &alone,
            ..Default::default()
        };
        let args = build_vm_cmdline(&spec, &x86_host(), &paths(), &[], &fds, true).unwrap();
        assert!(args.contains(&"driver=qcow2,file=disk0-file,node-name=disk0".into()));
        assert_eq!(args[args.len() - 2..], ["-incoming", "defer"]);
        // 넘기지 않으면 지금 명령줄과 같다.
        assert_eq!(
            build_vm_cmdline(
                &spec,
                &x86_host(),
                &paths(),
                &[],
                &PassedFds::default(),
                false
            )
            .unwrap(),
            build_cmdline(&spec, &x86_host(), &paths()).unwrap()
        );
    }

    /// 넘긴 매체(계획 98-3)는 이름표 `medium:<드라이브>:<경로>`의 fdset으로 연다(쉼표는 이스케이프). 넘기지 않은 매체와
    /// 빈 드라이브는 지금과 같다. 옛 qcow2 백업 체인의 라이브 복원 원본도 넘긴 fd로 연다.
    #[test]
    fn passed_media_and_live_restore_chains_open_their_fdsets() {
        let mut spec = x86_spec();
        spec.cdroms = vec![
            cdrom(Some("/pools/iso/a,b.raw"), None),
            cdrom(None, None),
            cdrom(Some("/pools/iso/kept.raw"), None),
        ];
        spec.cloud_init = Some(seed());
        let media = [("cd0".to_string(), 40), ("cidata".to_string(), 41)];
        let fds = PassedFds {
            media: &media,
            ..Default::default()
        };
        let args = build_vm_cmdline(&spec, &x86_host(), &paths(), &[], &fds, false).unwrap();
        let opts = |flag: &str| -> Vec<String> {
            args.windows(2)
                .filter(|w| w[0] == flag)
                .map(|w| w[1].clone())
                .collect()
        };
        let dir = "/run/orbivisor/vm/00000000-0000-0000-0000-000000000000";
        assert_eq!(
            opts("-add-fd"),
            [
                "fd=40,set=100000,opaque=medium:cd0:/pools/iso/a,,b.raw".to_string(),
                format!("fd=41,set=100001,opaque=medium:cidata:{dir}/cidata.iso"),
            ]
        );
        let blockdevs = opts("-blockdev");
        for want in [
            "driver=file,filename=/dev/fdset/100000,node-name=cd0-file,read-only=on",
            "driver=file,filename=/pools/iso/kept.raw,node-name=cd2-file,read-only=on",
            "driver=file,filename=/dev/fdset/100001,node-name=cidata-file,read-only=on",
        ] {
            assert!(
                blockdevs.contains(&want.to_string()),
                "{want}: {blockdevs:?}"
            );
        }

        let spec = x86_spec();
        let live = [
            LiveRestoreDisk {
                source: LiveRestoreSource::Qcow2 {
                    chain: vec!["/bk/b2/disk0.qcow2".into(), "/bk/b1/disk0.qcow2".into()],
                },
                overlay: "/var/lib/orbivisor/vm/x/lr-disk0.qcow2".into(),
                pivoted: false,
            },
            LiveRestoreDisk {
                source: LiveRestoreSource::Nbd {
                    socket: "/run/orbivisor/bk.sock".into(),
                    export: "disk1".into(),
                },
                overlay: "/var/lib/orbivisor/vm/x/lr-disk1.qcow2".into(),
                pivoted: false,
            },
        ];
        let chains = [Some(vec![50, 51]), None];
        let fds = PassedFds {
            live_chains: &chains,
            ..Default::default()
        };
        let args = build_vm_cmdline(&spec, &x86_host(), &paths(), &live, &fds, false).unwrap();
        let adds: Vec<&String> = args
            .windows(2)
            .filter(|w| w[0] == "-add-fd")
            .map(|w| &w[1])
            .collect();
        assert_eq!(
            adds,
            [
                "fd=51,set=151,opaque=disk0-lrsrc1",
                "fd=50,set=150,opaque=disk0-lrsrc0"
            ]
        );
        let source = args
            .windows(2)
            .find(|w| w[0] == "-blockdev" && w[1].contains("disk0-lrsrc\""))
            .map(|w| w[1].clone())
            .unwrap();
        let chain: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(chain["file"]["filename"], "/dev/fdset/150");
        assert_eq!(chain["backing"]["file"]["filename"], "/dev/fdset/151");
        assert_eq!(chain["backing"]["backing"], serde_json::Value::Null);
    }

    /// 계획 138-2: virt VM에 기록 fd를 주면 PL011 백엔드 셋(`-add-fd`·`-chardev null,logfile=`·`-serial`)이 `-vnc` 바로 앞에
    /// 붙고 나머지는 그대로다. q35는 직렬 포트가 없으므로(새 `isa-serial`을 만들지 않게) 주어도 그대로다.
    #[test]
    fn serial_log_backs_the_virt_uart_only() {
        let spec = mac_spec();
        let host = mac_host();
        let without =
            build_vm_cmdline(&spec, &host, &paths(), &[], &PassedFds::default(), false).unwrap();
        let fds = PassedFds {
            serial_log: Some(33),
            ..Default::default()
        };
        let with = build_vm_cmdline(&spec, &host, &paths(), &[], &fds, false).unwrap();
        let at = without.iter().position(|a| a == "-vnc").unwrap();
        let mut want = without.clone();
        want.splice(
            at..at,
            [
                "-add-fd",
                "fd=33,set=90,opaque=serial-log",
                "-chardev",
                "null,id=serial0,logfile=/dev/fdset/90,logappend=on",
                "-serial",
                "chardev:serial0",
            ]
            .map(String::from),
        );
        assert_eq!(with, want);
        assert!(!without.iter().any(|a| a == "-serial"));

        let x86 = x86_spec();
        assert_eq!(
            build_vm_cmdline(&x86, &x86_host(), &paths(), &[], &fds, false).unwrap(),
            build_vm_cmdline(
                &x86,
                &x86_host(),
                &paths(),
                &[],
                &PassedFds::default(),
                false
            )
            .unwrap()
        );
    }

    /// 넘긴 tap(계획 98-4)은 `fd=`로만 연다(QEMU는 fd와 ifname·script를 함께 받지 않는다). 넘기지 않은 tap은 이름이다.
    #[test]
    fn passed_taps_open_by_descriptor() {
        let mut spec = x86_spec();
        let mut second = spec.nics[0].clone();
        second.backend = NicBackend::Tap {
            ifname: "tap0i1".into(),
            bridge: "vmbr0".into(),
            vlan: None,
            mtu: None,
            ovn_port: None,
            qos: None,
        };
        spec.nics.push(second);
        let taps = [
            Some(PassedTap {
                fds: vec![60],
                vhostfds: vec![],
            }),
            None,
            None,
        ];
        let fds = PassedFds {
            taps: &taps,
            ..Default::default()
        };
        let args = build_vm_cmdline(&spec, &x86_host(), &paths(), &[], &fds, false).unwrap();
        assert_eq!(
            opts(&args, "-netdev"),
            [
                "tap,id=net0,fd=60",
                "user,id=net1",
                "tap,id=net2,ifname=tap0i1,script=no,downscript=no"
            ]
        );
    }

    /// `flag` 다음 인자들
    fn opts<'a>(args: &'a [String], flag: &str) -> Vec<&'a str> {
        args.windows(2)
            .filter(|w| w[0] == flag)
            .map(|w| w[1].as_str())
            .collect()
    }

    /// 계획 139-1: 큐 하나는 `fd=`·`vhostfd=`, 여럿은 `fds=`·`vhostfds=`와 virtio `mq=on,vectors=2N+2`. fd 없이 이름으로 열면
    /// `queues=N`. 큐 하나인 NIC의 장치 인자는 그대로다.
    #[test]
    fn multi_queue_and_vhost_netdevs() {
        let mut spec = x86_spec();
        let tap = |name: &str| NicBackend::Tap {
            ifname: name.into(),
            bridge: "vmbr0".into(),
            vlan: None,
            mtu: None,
            ovn_port: None,
            qos: None,
        };
        spec.nics[0].backend = tap("tap0i0");
        spec.nics[0].queues = 1;
        let mut second = spec.nics[0].clone();
        second.backend = tap("tap0i1");
        second.queues = 4;
        let mut third = second.clone();
        third.backend = tap("tap0i2");
        third.queues = 2;
        spec.nics.truncate(1);
        spec.nics.extend([second, third]);
        let taps = [
            Some(PassedTap {
                fds: vec![60],
                vhostfds: vec![61],
            }),
            Some(PassedTap {
                fds: vec![62, 63, 64, 65],
                vhostfds: vec![66, 67, 68, 69],
            }),
            None,
        ];
        let fds = PassedFds {
            taps: &taps,
            ..Default::default()
        };
        let args = build_vm_cmdline(&spec, &x86_host(), &paths(), &[], &fds, false).unwrap();
        assert_eq!(
            opts(&args, "-netdev"),
            [
                "tap,id=net0,fd=60,vhost=on,vhostfd=61",
                "tap,id=net1,fds=62:63:64:65,vhost=on,vhostfds=66:67:68:69",
                "tap,id=net2,ifname=tap0i2,script=no,downscript=no,queues=2",
            ]
        );
        let devices = opts(&args, "-device");
        let nics: Vec<&&str> = devices
            .iter()
            .filter(|d| d.starts_with("virtio-net-pci"))
            .collect();
        assert!(!nics[0].contains("mq="), "{}", nics[0]);
        assert!(nics[1].ends_with(",mq=on,vectors=10"), "{}", nics[1]);
        assert!(nics[2].ends_with(",mq=on,vectors=6"), "{}", nics[2]);
        // vhost 없이 여러 큐
        let taps = [
            None,
            Some(PassedTap {
                fds: vec![62, 63],
                vhostfds: vec![],
            }),
            None,
        ];
        let fds = PassedFds {
            taps: &taps,
            ..Default::default()
        };
        let args = build_vm_cmdline(&spec, &x86_host(), &paths(), &[], &fds, false).unwrap();
        assert_eq!(opts(&args, "-netdev")[1], "tap,id=net1,fds=62:63");
        // e1000e는 큐가 하나뿐이라 mq를 달지 않는다(스펙 검사가 막지만 명령 줄도 지킨다).
        spec.nics[1].model = NicModel::E1000e;
        let args = build_vm_cmdline(&spec, &x86_host(), &paths(), &[], &fds, false).unwrap();
        assert!(
            !args
                .iter()
                .any(|a| a.starts_with("e1000e") && a.contains("mq="))
        );
    }

    /// VXLAN 네트워크의 MTU는 virtio NIC에만 `host_mtu`로 알린다.
    #[test]
    fn tap_mtu_sets_virtio_host_mtu() {
        let mut spec = x86_spec();
        let tap = NicBackend::Tap {
            ifname: "tap0i0".into(),
            bridge: "oplv1000".into(),
            vlan: None,
            mtu: Some(1450),
            ovn_port: None,
            qos: None,
        };
        spec.nics[0].backend = tap.clone();
        spec.nics[1].backend = tap;
        let args = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        assert!(args.contains(
            &"virtio-net-pci,netdev=net0,mac=52:54:00:12:34:56,id=nic0,host_mtu=1450".to_string()
        ));
        assert!(args.contains(&"e1000e,netdev=net1,mac=52:54:00:12:34:57,id=nic1".to_string()));
    }

    /// SDN(OVN) NIC의 명령줄은 같은 MTU의 tap NIC와 바이트까지 같다(계획 65 §10): 논리 포트는 드라이버가 tap을 OVS에
    /// 붙일 때만 쓴다. 그래서 SDN NIC가 없는 VM의 명령줄도 그대로다.
    #[test]
    fn sdn_tap_has_the_command_line_of_a_tap() {
        let tap = |ovn_port: Option<&str>| NicBackend::Tap {
            ifname: "tap0i0".into(),
            bridge: "br-int".into(),
            vlan: None,
            mtu: Some(1442),
            ovn_port: ovn_port.map(Into::into),
            qos: None,
        };
        let mut plain = x86_spec();
        plain.nics[0].backend = tap(None);
        let mut sdn = plain.clone();
        sdn.nics[0].backend = tap(Some("opl-x-525400123456"));
        for build in [build_cmdline, build_incoming_cmdline] {
            let args = build(&sdn, &x86_host(), &paths()).unwrap();
            assert_eq!(args, build(&plain, &x86_host(), &paths()).unwrap());
            assert!(
                args.contains(&"tap,id=net0,ifname=tap0i0,script=no,downscript=no".to_string())
            );
            assert!(!args.iter().any(|a| a.contains("opl-x")), "{args:?}");
        }
    }

    /// 게스트 감시를 켠 VM만 QGA 채널(소켓 서버, virtio-serial 포트)을 단다. 받는 쪽도 같다. aarch64(virt)도
    /// PCI 장치를 쓴다.
    #[test]
    fn guest_agent_adds_a_qga_channel() {
        let qga = [
            "-chardev",
            "socket,id=qga0,path=/run/orbivisor/vm/00000000-0000-0000-0000-000000000000/qga.sock,server=on,wait=off",
            "-device",
            "virtio-serial-pci,id=qgaser",
            "-device",
            "virtserialport,bus=qgaser.0,chardev=qga0,name=org.qemu.guest_agent.0",
        ];
        for (spec, host) in [(x86_spec(), x86_host()), (mac_spec(), mac_host())] {
            let without = build_cmdline(&spec, &host, &paths()).unwrap();
            assert!(!without.iter().any(|a| a.contains("qga")), "{without:?}");
            let watched = VmRuntimeSpec {
                guest_agent: true,
                agent_port: false,
                tools_cd: false,
                tools_iso: None,
                ..spec
            };
            let with = build_cmdline(&watched, &host, &paths()).unwrap();
            let at = with.iter().position(|a| a == "-chardev").unwrap();
            assert_eq!(with[at..at + qga.len()], qga);
            // 앞 장치(디스크·NIC)의 순서는 그대로이고 채널만 끼어든다.
            assert_eq!(with[..at], without[..at]);
            assert_eq!(with[at + qga.len()..], without[at..]);
            let incoming = build_incoming_cmdline(&watched, &host, &paths()).unwrap();
            assert_eq!(incoming[..with.len()], with[..]);
        }
    }

    /// 계획 96: Orbivisor 에이전트 포트는 같은 virtio-serial의 둘째 포트다(QGA 채널 바로 뒤, PCI 장치는 그대로).
    #[test]
    fn agent_port_adds_a_second_serial_port() {
        let oga = [
            "-chardev",
            "socket,id=oga0,path=/run/orbivisor/vm/00000000-0000-0000-0000-000000000000/oga.sock,server=on,wait=off",
            "-device",
            "virtserialport,bus=qgaser.0,chardev=oga0,name=io.orbivisor.agent.0",
        ];
        let qga = VmRuntimeSpec {
            guest_agent: true,
            ..x86_spec()
        };
        let both = VmRuntimeSpec {
            agent_port: true,
            ..qga.clone()
        };
        let one = build_cmdline(&qga, &x86_host(), &paths()).unwrap();
        let two = build_cmdline(&both, &x86_host(), &paths()).unwrap();
        let at = one
            .iter()
            .position(|a| a.contains("name=org.qemu.guest_agent.0"))
            .unwrap()
            + 1;
        assert_eq!(two[at..at + oga.len()], oga);
        assert_eq!(two[..at], one[..at]);
        assert_eq!(two[at + oga.len()..], one[at..]);
        assert_eq!(
            two.iter().filter(|a| a.contains("-pci")).count(),
            one.iter().filter(|a| a.contains("-pci")).count()
        );
    }

    #[test]
    fn bios_omits_pflash() {
        let spec = VmRuntimeSpec {
            firmware: Firmware::Bios,
            ..x86_spec()
        };
        let args = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        assert!(!args.iter().any(|a| a.contains("pflash")));
    }

    #[test]
    fn host_cpu_falls_back_to_max_under_tcg() {
        let host = HostProfile {
            accel: Accel::Tcg,
            ..x86_host()
        };
        let args = build_cmdline(&x86_spec(), &host, &paths()).unwrap();
        let i = args.iter().position(|a| a == "-cpu").unwrap();
        assert_eq!(args[i + 1], "max");
        assert!(args.contains(&"q35,accel=tcg".to_string()));
    }

    fn cpu_arg(args: &[String]) -> &str {
        let i = args.iter().position(|a| a == "-cpu").unwrap();
        &args[i + 1]
    }

    fn resolved(model: &str, flags: &[(&str, bool)], enforce: bool) -> Option<ResolvedCpu> {
        Some(ResolvedCpu {
            model: model.into(),
            flags: flags.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
            enforce,
            source: CpuSource::Spec,
            dropped_mask: Vec::new(),
        })
    }

    /// 켤 때 해석한 CPU(계획 63)가 `-cpu`가 된다: 명명 모델·수준에는 `enforce`, 플래그는 이름순 `=on|off`.
    #[test]
    fn the_resolved_cpu_is_the_cpu_option() {
        let mut spec = x86_spec();
        spec.cpu_resolved = resolved("Icelake-Server-v7", &[("avx512vbmi", false)], true);
        let args = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        assert_eq!(cpu_arg(&args), "Icelake-Server-v7,enforce,avx512vbmi=off");
        // `host`에 숨김(KVM)
        spec.cpu_resolved = resolved("host", &[("avx512vbmi", false)], false);
        let args = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        assert_eq!(cpu_arg(&args), "host,avx512vbmi=off");
        // TCG의 `host`는 `max`로 해석해 둔다(명령줄은 기록을 그대로 쓴다).
        spec.cpu_resolved = resolved("max", &[("avx512vbmi", false)], false);
        let tcg = HostProfile {
            accel: Accel::Tcg,
            ..x86_host()
        };
        let args = build_cmdline(&spec, &tcg, &paths()).unwrap();
        assert_eq!(cpu_arg(&args), "max,avx512vbmi=off");
        // 수준
        let level: CpuModel = "x86-64-v2-aes".parse().unwrap();
        let r = cpu::resolve(
            &CpuSpec {
                model: level,
                ..spec.cpu.clone()
            },
            Arch::X86_64,
            cpu::Accel::Kvm,
            None,
            &[],
            None,
        )
        .unwrap();
        spec.cpu_resolved = Some(r);
        let args = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        assert_eq!(
            cpu_arg(&args),
            "qemu64-v1,enforce,aes=on,pni=on,popcnt=on,sse4.1=on,sse4.2=on,ssse3=on"
        );
        // aarch64
        let mut mac = mac_spec();
        mac.cpu_resolved = resolved("max", &[("sve", false)], false);
        let args = build_cmdline(&mac, &mac_host(), &paths()).unwrap();
        assert_eq!(cpu_arg(&args), "max,sve=off");
    }

    /// 해석이 없으면(계획 63 전 기록) 모델만 이 노드의 가속기로 편다: `host`·`max`는 지금과 같고 명명 모델은 `enforce`다.
    #[test]
    fn without_a_resolution_the_model_is_expanded_here() {
        let mut spec = x86_spec();
        assert_eq!(
            cpu_arg(&build_cmdline(&spec, &x86_host(), &paths()).unwrap()),
            "host"
        );
        spec.cpu.model = CpuModel::Max;
        assert_eq!(
            cpu_arg(&build_cmdline(&spec, &x86_host(), &paths()).unwrap()),
            "max"
        );
        spec.cpu.model = "Skylake-Server-v5".parse().unwrap();
        spec.cpu.flags = vec!["-hle".parse().unwrap()];
        assert_eq!(
            cpu_arg(&build_cmdline(&spec, &x86_host(), &paths()).unwrap()),
            "Skylake-Server-v5,enforce,hle=off"
        );
        // 수준은 aarch64에서 켤 수 없다.
        let mut mac = mac_spec();
        mac.cpu.model = "x86-64-v3".parse().unwrap();
        assert!(matches!(
            build_cmdline(&mac, &mac_host(), &paths()).unwrap_err(),
            CmdlineError::Cpu(_)
        ));
    }

    /// 실행 중 붙인 vCPU(받는 쪽 명령줄)는 해석한 모델의 CPU 형식이다.
    #[test]
    fn hotplugged_vcpus_use_the_resolved_model() {
        let mut spec = hotplug_spec();
        spec.cpu_resolved = resolved("Icelake-Server-v7", &[("avx512vbmi", false)], true);
        let args = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        assert!(args.contains(
            &"Icelake-Server-v7-x86_64-cpu,id=cpu2,socket-id=0,core-id=2,thread-id=0".to_string()
        ));
        assert!(!args.iter().any(|a| a.starts_with("host-x86_64-cpu")));
    }

    #[test]
    fn escapes_commas_in_names_and_paths() {
        let mut spec = x86_spec();
        spec.name = "a,b".into();
        spec.disks[0].path = "/pool/x,y.qcow2".into();
        let args = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        assert!(args.contains(&"guest=a,,b,debug-threads=on".to_string()));
        assert!(
            args.contains(
                &"driver=file,filename=/pool/x,,y.qcow2,node-name=disk0-file".to_string()
            )
        );
    }

    /// 블록 장치 디스크는 `host_device`로 연다. 포맷 노드는 파일 디스크와 같다.
    #[test]
    fn block_disks_use_host_device() {
        let mut spec = x86_spec();
        spec.disks[1].path = "/dev/vg0/opl-a".into();
        spec.disks[1].kind = DiskKind::Block;
        let args = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        assert!(args.contains(
            &"driver=host_device,filename=/dev/vg0/opl-a,node-name=disk1-file".to_string()
        ));
        assert!(args.contains(&"driver=raw,file=disk1-file,node-name=disk1".to_string()));
        assert!(args.contains(
            &"driver=file,filename=/var/lib/orbivisor/pools/local/web-01-root.qcow2,node-name=disk0-file"
                .to_string()
        ));
    }

    /// RBD 디스크는 QEMU의 `rbd` 드라이버로 연다. 네임스페이스와 conf는 있을 때만 넘긴다.
    #[test]
    fn rbd_disks_use_rbd_driver() {
        let mut spec = x86_spec();
        spec.disks[0] = RuntimeDisk {
            path: PathBuf::new(),
            kind: DiskKind::Rbd,
            rbd: Some(RbdTarget {
                pool: "rbd".into(),
                namespace: Some("opl".into()),
                image: "opl-a".into(),
                user: "opl".into(),
                conf: Some("/etc/ceph/opl.conf".into()),
            }),
            format: ImageFormat::Raw,
            ..spec.disks[0].clone()
        };
        spec.disks[1].path = PathBuf::new();
        spec.disks[1].kind = DiskKind::Rbd;
        spec.disks[1].rbd = Some(RbdTarget {
            pool: "rbd".into(),
            namespace: None,
            image: "opl-b".into(),
            user: "admin".into(),
            conf: None,
        });
        let args = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        assert!(args.contains(
            &"driver=rbd,pool=rbd,namespace=opl,image=opl-a,user=opl,conf=/etc/ceph/opl.conf,node-name=disk0-file"
                .to_string()
        ));
        assert!(args.contains(&"driver=raw,file=disk0-file,node-name=disk0".to_string()));
        assert!(args.contains(
            &"driver=rbd,pool=rbd,image=opl-b,user=admin,node-name=disk1-file".to_string()
        ));
        assert!(args.contains(&"driver=raw,file=disk1-file,node-name=disk1".to_string()));
        // 이미지가 없는 RBD 디스크는 열 수 없다.
        spec.disks[1].rbd = None;
        assert_eq!(
            build_cmdline(&spec, &x86_host(), &paths()).unwrap_err(),
            CmdlineError::MissingRbdImage(1)
        );
    }

    /// 핫플러그 배치: 켤 때 vCPU 2·상한 8·지금 4, virtio-mem 4096+12288(꽂은 2048), 포트 8, 실행 중 붙인 디스크(hp0)와
    /// NIC(hp1) 하나씩.
    fn hotplug_spec() -> VmRuntimeSpec {
        let mut spec = x86_spec();
        spec.cpu.cores = 2;
        spec.cpu.max_vcpus = Some(8);
        spec.memory_mib = 4096;
        spec.disks.push(RuntimeDisk {
            shared: false,
            secrets: Default::default(),
            read_only: false,
            serial: None,
            wwn: None,
            path: "/var/lib/orbivisor/pools/local/web-01-hot.qcow2".into(),
            kind: DiskKind::File,
            rbd: None,
            format: ImageFormat::Qcow2,
            bus: DiskBus::VirtioBlk,
            boot_order: None,
            discard: false,
        });
        spec.nics.push(RuntimeNic {
            mac: "52:54:00:12:34:58".parse().unwrap(),
            model: NicModel::Virtio,
            queues: 1,
            backend: NicBackend::User,
        });
        spec.hotplug = Some(HotplugLayout {
            disk_slots: Vec::new(),
            scsi_controller: false,
            vcpus: 4,
            max_memory_mib: 16384,
            plugged_mib: 2048,
            ports: HOTPLUG_PORTS,
            boot_disks: 2,
            boot_nics: 2,
            disk_ports: vec![0],
            nic_ports: vec![1],
        });
        spec
    }

    #[test]
    fn x86_kvm_hotplug_layout() {
        let args = build_cmdline(&hotplug_spec(), &x86_host(), &paths()).unwrap();
        insta::assert_snapshot!(args.join("\n"));
    }

    /// GPU VM(계획 94-4): GPU 인자를 TPM 뒤·`-vnc` 앞에 더하고(앞 장치 주소 그대로), virtio-mem은 빼며(`-m`에 `maxmem`
    /// 없음), 주 화면 GPU면 흉내 화면을 뺀다. vfio-pci가 없는 노드는 켜지 않는다(`gpu_vfio_missing`).
    #[test]
    fn gpu_vms_get_vfio_devices_without_virtio_mem() {
        use orbivisor_types::runtime::{GpuSource, RuntimeGpu};
        let mut host = x86_host();
        host.vfio = true;
        let base = hotplug_spec();
        let before = build_cmdline(&base, &host, &paths()).unwrap();
        let mut spec = base.clone();
        spec.gpus = vec![RuntimeGpu {
            source: GpuSource::Pci("0000:41:00.0".into()),
            functions: vec!["0000:41:00.1".into()],
            display: false,
            bar_bytes: 0,
        }];
        let args = build_cmdline(&spec, &host, &paths()).unwrap();
        // virtio-mem 인자(`maxmem`·`vmem0`)를 빼고 GPU 인자를 `-vnc` 앞에 넣으면 GPU 없는 명령줄과 같다.
        let mut without_mem: Vec<String> = Vec::new();
        for a in &before {
            if a.contains("vmem0") {
                without_mem.pop();
            } else {
                without_mem.push(a.replace(",maxmem=16384M", ""));
            }
        }
        let vnc = without_mem.iter().position(|a| a == "-vnc").unwrap();
        let mut want = without_mem.clone();
        want.splice(
            vnc..vnc,
            [
                "-device",
                "pcie-root-port,id=gpup0,bus=pcie.0,chassis=64,addr=0x1c.0,multifunction=on",
                "-device",
                "vfio-pci,host=0000:41:00.0,id=gpu0,bus=gpup0,addr=0x0.0,multifunction=on",
                "-device",
                "vfio-pci,host=0000:41:00.1,id=gpu0f1,bus=gpup0,addr=0x0.1",
            ]
            .map(String::from),
        );
        assert_eq!(args, want);
        // 주 화면 GPU: 흉내 화면(`VGA`)이 없다.
        spec.gpus[0].display = true;
        let args = build_cmdline(&spec, &host, &paths()).unwrap();
        assert!(!args.contains(&"VGA,id=video0".to_string()));
        assert!(before.contains(&"VGA,id=video0".to_string()));
        assert_eq!(
            build_cmdline(&spec, &x86_host(), &paths()).unwrap_err(),
            CmdlineError::GpuVfioMissing
        );
    }

    /// 큰 BAR GPU 8장(계획 95 — H200 NVL BAR1 256 GiB): q35 KVM은 CPU에 `host-phys-bits=on`(이름 있는 모델도), TCG는 그대로.
    /// aarch64 KVM `virt`는 `-machine`에 `highmem-mmio-size`. 작은 BAR GPU는 명령줄이 계획 94와 같다.
    #[test]
    fn big_bar_gpus_widen_cpu_and_machine() {
        use orbivisor_types::runtime::{GpuSource, RuntimeGpu};
        let h200 = |n: usize, gib: u64| -> Vec<RuntimeGpu> {
            (0..n)
                .map(|i| RuntimeGpu {
                    source: GpuSource::Pci(format!("0000:{:02x}:00.0", 0x18 + i)),
                    functions: vec![],
                    display: false,
                    bar_bytes: (gib << 30) + (32 << 20),
                })
                .collect()
        };
        let mut host = x86_host();
        host.vfio = true;
        let mut spec = x86_spec();
        spec.gpus = h200(8, 256);
        let args = build_cmdline(&spec, &host, &paths()).unwrap();
        assert!(
            cpu_arg(&args).ends_with(",host-phys-bits=on"),
            "{}",
            cpu_arg(&args)
        );
        assert!(args.contains(&"q35-pcihost.pci-hole64-size=8192G".to_string()));
        assert!(args.contains(&"name=opt/ovmf/X-PciMmio64Mb,string=8388608".to_string()));
        // 이름 있는 CPU 모델도 같다(40비트 기본을 넘김).
        spec.cpu.model = CpuModel::Named("EPYC-Genoa".into());
        let args = build_cmdline(&spec, &host, &paths()).unwrap();
        assert!(cpu_arg(&args).starts_with("EPYC-Genoa"));
        assert!(cpu_arg(&args).ends_with(",host-phys-bits=on"));
        // 작은 BAR(8 GiB)는 CPU가 그대로다.
        spec.gpus = h200(1, 8);
        let small = build_cmdline(&spec, &host, &paths()).unwrap();
        assert!(!cpu_arg(&small).contains("phys-bits"));
        // TCG는 호스트 폭을 쓰지 않는다.
        spec.gpus = h200(8, 256);
        host.accel = Accel::Tcg;
        let tcg = build_cmdline(&spec, &host, &paths()).unwrap();
        assert!(!cpu_arg(&tcg).contains("phys-bits"));

        let arm = HostProfile {
            box_image: None,
            ft_qemu: None,
            vfio: true,
            mem_merge: true,
            tcg_tb_size_mib: 0,
            confidential: Default::default(),
            arch: Arch::Aarch64,
            accel: Accel::Kvm,
            qemu_binary: PathBuf::from("/usr/bin/qemu-system-aarch64"),
            uefi_code: PathBuf::from("/usr/share/AAVMF/AAVMF_CODE.fd"),
            uefi_vars_template: PathBuf::from("/usr/share/AAVMF/AAVMF_VARS.fd"),
            secure_boot: None,
        };
        let machine = |gpus| {
            let spec = VmRuntimeSpec { gpus, ..mac_spec() };
            let args = build_cmdline(&spec, &arm, &paths()).unwrap();
            let i = args.iter().position(|a| a == "-machine").unwrap();
            (args[i + 1].clone(), cpu_arg(&args).to_string())
        };
        let (m, cpu) = machine(h200(8, 256));
        assert_eq!(m, "virt,highmem-mmio-size=4096G,accel=kvm");
        assert!(!cpu.contains("phys-bits"));
        assert_eq!(machine(h200(2, 128)).0, "virt,accel=kvm");
    }

    /// 배치가 없으면 상한이 있어도 옛 명령줄과 바이트까지 같다.
    #[test]
    fn without_a_layout_the_maximums_change_nothing() {
        let mut spec = x86_spec();
        let before = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        spec.cpu.max_vcpus = Some(16);
        assert_eq!(build_cmdline(&spec, &x86_host(), &paths()).unwrap(), before);
    }

    /// 상한이 없는 배치는 `-smp`·`-m`이 그대로이고 빈 루트 포트만 더한다.
    #[test]
    fn a_layout_without_maximums_adds_only_root_ports() {
        let mut spec = x86_spec();
        let before = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        spec.hotplug = Some(HotplugLayout {
            disk_slots: Vec::new(),
            scsi_controller: false,
            vcpus: 4,
            max_memory_mib: 8192,
            plugged_mib: 0,
            ports: HOTPLUG_PORTS,
            boot_disks: 2,
            boot_nics: 2,
            disk_ports: vec![],
            nic_ports: vec![],
        });
        let after = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        let ports: Vec<String> = (0..8)
            .flat_map(|k| {
                let mut port = format!(
                    "pcie-root-port,id=hp{k},bus=pcie.0,chassis={},addr=0x1e.{k},io-reserve=0",
                    k + 1
                );
                if k == 0 {
                    port.push_str(",multifunction=on");
                }
                ["-device".to_string(), port]
            })
            .collect();
        let at = after
            .iter()
            .position(|a| a.starts_with("pcie-root-port"))
            .unwrap()
            - 1;
        assert_eq!(after[at..at + ports.len()], ports[..]);
        assert_eq!(after[..at], before[..at]);
        assert_eq!(after[at + ports.len()..], before[at..]);
        assert!(after.contains(&"sockets=1,cores=4,threads=1".to_string()));
        assert!(after.contains(&"8192M".to_string()));
    }

    /// 실행 중 붙인 디스크·NIC는 루트 포트에 놓여 `pcie.0` 슬롯을 먹지 않는다: 그것을 빼면 나머지 인자가 배치만 있는
    /// 명령줄과 같다. 받는 쪽도 같은 배치다.
    #[test]
    fn hot_added_devices_go_on_root_ports() {
        let spec = hotplug_spec();
        let args = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        assert!(args.contains(&"virtio-blk-pci,drive=disk2,id=disk2-dev,bus=hp0".to_string()));
        assert!(args.contains(
            &"virtio-net-pci,netdev=net2,mac=52:54:00:12:34:58,id=nic2,bus=hp1".to_string()
        ));
        // 켤 때 단 장치에는 버스가 없다.
        assert!(args.contains(&"virtio-blk-pci,drive=disk0,id=disk0-dev,bootindex=1".to_string()));
        let mut fewer = spec.clone();
        fewer.disks.pop();
        fewer.nics.pop();
        let layout = fewer.hotplug.as_mut().unwrap();
        layout.disk_ports.clear();
        layout.nic_ports.clear();
        let without = build_cmdline(&fewer, &x86_host(), &paths()).unwrap();
        let hot = |a: &String| a.contains("disk2") || a.contains("net2") || a.contains("nic2");
        let kept: Vec<&String> = args
            .iter()
            .enumerate()
            .filter(|(i, a)| !hot(a) && !args.get(i + 1).is_some_and(hot))
            .map(|(_, a)| a)
            .collect();
        assert_eq!(kept, without.iter().collect::<Vec<_>>());
        let incoming = build_incoming_cmdline(&spec, &x86_host(), &paths()).unwrap();
        assert_eq!(incoming[..args.len()], args[..]);
    }

    /// aarch64(`virt`)는 CPU 핫플러그가 없으므로 vCPU 상한이나 붙인 vCPU가 있는 배치를 거절한다. 디스크·NIC 포트는 된다.
    #[test]
    fn aarch64_rejects_cpu_hotplug() {
        let layout = HotplugLayout {
            disk_slots: Vec::new(),
            scsi_controller: false,
            vcpus: 4,
            max_memory_mib: 8192,
            plugged_mib: 0,
            ports: HOTPLUG_PORTS,
            boot_disks: 1,
            boot_nics: 1,
            disk_ports: vec![],
            nic_ports: vec![],
        };
        let spec = VmRuntimeSpec {
            hotplug: Some(layout.clone()),
            ..mac_spec()
        };
        let args = build_cmdline(&spec, &mac_host(), &paths()).unwrap();
        assert!(args.contains(&"sockets=1,cores=4,threads=1".to_string()));
        assert!(args.iter().any(|a| a.starts_with("pcie-root-port,id=hp7")));
        let mut max = spec.clone();
        max.cpu.max_vcpus = Some(8);
        assert_eq!(
            build_cmdline(&max, &mac_host(), &paths()).unwrap_err(),
            CmdlineError::CpuHotplugUnsupported
        );
        let mut added = spec;
        added.hotplug = Some(HotplugLayout { vcpus: 5, ..layout });
        assert_eq!(
            build_incoming_cmdline(&added, &mac_host(), &paths()).unwrap_err(),
            CmdlineError::CpuHotplugUnsupported
        );
    }

    #[test]
    fn rejects_bad_layouts() {
        let err = |spec: &VmRuntimeSpec| build_cmdline(spec, &x86_host(), &paths()).unwrap_err();
        let mut many = hotplug_spec();
        many.hotplug.as_mut().unwrap().ports = HOTPLUG_PORTS + 1;
        assert_eq!(err(&many), CmdlineError::TooManyPorts);
        let mut no_disk_port = hotplug_spec();
        no_disk_port.hotplug.as_mut().unwrap().disk_ports.clear();
        assert_eq!(err(&no_disk_port), CmdlineError::MissingPort("disk", 2));
        let mut no_nic_port = hotplug_spec();
        no_nic_port.hotplug.as_mut().unwrap().nic_ports.clear();
        assert_eq!(err(&no_nic_port), CmdlineError::MissingPort("nic", 2));
    }

    #[test]
    fn rejects_incompatible_combinations() {
        let err = |spec: &VmRuntimeSpec, host: &HostProfile| {
            build_cmdline(spec, host, &paths()).unwrap_err()
        };
        assert_eq!(
            err(&x86_spec(), &mac_host()),
            CmdlineError::MachineArchMismatch {
                machine: MachineType::Q35,
                arch: Arch::Aarch64
            }
        );
        assert_eq!(
            err(
                &VmRuntimeSpec {
                    firmware: Firmware::Bios,
                    ..mac_spec()
                },
                &mac_host()
            ),
            CmdlineError::BiosOnAarch64
        );
        let mut sata_on_virt = mac_spec();
        sata_on_virt.disks[0].bus = DiskBus::Sata;
        assert_eq!(
            err(&sata_on_virt, &mac_host()),
            CmdlineError::SataRequiresQ35
        );
        let mut many = x86_spec();
        many.disks = (0..7)
            .map(|i| RuntimeDisk {
                shared: false,
                secrets: Default::default(),
                read_only: false,
                serial: None,
                wwn: None,
                path: format!("/d{i}.raw").into(),
                kind: DiskKind::File,
                rbd: None,
                format: ImageFormat::Raw,
                bus: DiskBus::Sata,
                boot_order: None,
                discard: false,
            })
            .collect();
        assert_eq!(err(&many, &x86_host()), CmdlineError::TooManySataDevices);
    }

    fn seed() -> orbivisor_types::cloud_init::CloudInitSeed {
        orbivisor_types::cloud_init::CloudInitSeed {
            instance_id: "iid-0123456789abcdef".into(),
            meta_data: "{}".into(),
            user_data: "#cloud-config\n{}".into(),
            vendor_data: None,
            network_config: None,
        }
    }

    fn cdrom(path: Option<&str>, boot_order: Option<u8>) -> RuntimeCdrom {
        RuntimeCdrom {
            medium: path.map(|p| RuntimeMedium { path: p.into() }),
            boot_order,
        }
    }

    /// `without`에 없던 인자 `added`가 `-vnc` 바로 앞에 끼어들고 나머지는 그대로인지
    fn assert_inserted_before_vnc(with: &[String], without: &[String], added: &[&str]) {
        let at = without.iter().position(|a| a == "-vnc").unwrap();
        assert_eq!(with[..at], without[..at]);
        assert_eq!(with[at..at + added.len()], *added, "{with:#?}");
        assert_eq!(with[at + added.len()..], without[at..]);
    }

    /// q35: SATA 디스크 하나(포트 0) 다음 AHCI 포트에 CD 둘(하나는 빈 드라이브)과 씨앗. bootindex는 기본 규칙
    /// (디스크 1 다음 CD 2·3)이고 씨앗에는 없다. 앞 장치의 인자는 CD 없는 명령줄과 같다.
    #[test]
    fn q35_cdroms_and_seed_follow_the_sata_disks() {
        let without = build_cmdline(&x86_spec(), &x86_host(), &paths()).unwrap();
        let (disks, cds) = orbivisor_types::vm::effective_boot(&[Some(1), None], &[None, None]);
        assert_eq!(disks, [Some(1), None]);
        let mut spec = x86_spec();
        spec.cdroms = vec![
            cdrom(Some("/pools/iso/ubuntu.raw"), cds[0]),
            cdrom(None, cds[1]),
        ];
        spec.cloud_init = Some(seed());
        let with = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        let dir = "/run/orbivisor/vm/00000000-0000-0000-0000-000000000000";
        assert_inserted_before_vnc(
            &with,
            &without,
            &[
                "-blockdev",
                "driver=file,filename=/pools/iso/ubuntu.raw,node-name=cd0-file,read-only=on",
                "-blockdev",
                "driver=raw,file=cd0-file,node-name=cd0,read-only=on",
                "-device",
                "ide-cd,bus=ide.1,drive=cd0,id=cd0-dev,bootindex=2",
                "-device",
                "ide-cd,bus=ide.2,id=cd1-dev,bootindex=3",
                "-blockdev",
                &format!(
                    "driver=file,filename={dir}/cidata.iso,node-name=cidata-file,read-only=on"
                ),
                "-blockdev",
                "driver=raw,file=cidata-file,node-name=cidata,read-only=on",
                "-device",
                "ide-cd,bus=ide.3,drive=cidata,id=cidata-dev",
            ],
        );
        // 받는 쪽도 같은 장치다.
        let incoming = build_incoming_cmdline(&spec, &x86_host(), &paths()).unwrap();
        assert_eq!(incoming[..with.len()], with[..]);
    }

    /// virt: virtio-scsi 컨트롤러와 CD·씨앗을 게스트 에이전트·virtio-mem 뒤에 단다. NIC·디스크의 인자(PCI 주소)는 CD
    /// 없는 명령줄과 같다.
    #[test]
    fn virt_cdroms_go_on_virtio_scsi_after_everything() {
        let mut base = mac_spec();
        base.guest_agent = true;
        base.hotplug = Some(HotplugLayout {
            disk_slots: Vec::new(),
            scsi_controller: false,
            vcpus: 4,
            max_memory_mib: 16384,
            plugged_mib: 0,
            ports: HOTPLUG_PORTS,
            boot_disks: 1,
            boot_nics: 1,
            disk_ports: vec![],
            nic_ports: vec![],
        });
        let without = build_cmdline(&base, &mac_host(), &paths()).unwrap();
        assert!(without.iter().any(|a| a.starts_with("virtio-mem-pci")));
        let mut spec = base;
        spec.cdroms = vec![cdrom(Some("/pools/iso/a,b.raw"), Some(2))];
        spec.cloud_init = Some(seed());
        let with = build_cmdline(&spec, &mac_host(), &paths()).unwrap();
        let dir = "/run/orbivisor/vm/00000000-0000-0000-0000-000000000000";
        assert_inserted_before_vnc(
            &with,
            &without,
            &[
                "-device",
                "virtio-scsi-pci,id=scsi0",
                "-blockdev",
                "driver=file,filename=/pools/iso/a,,b.raw,node-name=cd0-file,read-only=on",
                "-blockdev",
                "driver=raw,file=cd0-file,node-name=cd0,read-only=on",
                "-device",
                "scsi-cd,bus=scsi0.0,drive=cd0,id=cd0-dev,bootindex=2",
                "-blockdev",
                &format!(
                    "driver=file,filename={dir}/cidata.iso,node-name=cidata-file,read-only=on"
                ),
                "-blockdev",
                "driver=raw,file=cidata-file,node-name=cidata,read-only=on",
                "-device",
                "scsi-cd,bus=scsi0.0,drive=cidata,id=cidata-dev",
            ],
        );
    }

    /// Windows on Arm(`guest_os: windows`인 virt): 화면은 `virtio-gpu` 대신 `ramfb`, CD·씨앗은 virtio-scsi 대신 드라이브마다
    /// USB 저장 장치(`usb-bot` + `scsi-cd`, 장치 id는 그대로 `cd{i}-dev`)이고 TPM은 `tpm-tis-device`다. 나머지 인자는 그대로이고
    /// 받는 쪽도 같다. q35에서는 `guest_os`가 명령줄을 바꾸지 않는다.
    #[test]
    fn windows_on_arm_uses_ramfb_and_usb_cdroms() {
        let mut base = mac_spec();
        base.cdroms = vec![
            cdrom(Some("/pools/iso/win11-arm64.raw"), Some(1)),
            cdrom(None, None),
        ];
        base.cloud_init = Some(seed());
        base.tpm = Some(orbivisor_types::runtime::RuntimeTpm {
            fresh: false,
            epoch: 0,
        });
        let linux = build_cmdline(&base, &mac_host(), &paths()).unwrap();
        let spec = VmRuntimeSpec {
            guest_os: Some(VmGuestOs::Windows),
            ..base
        };
        let win = build_cmdline(&spec, &mac_host(), &paths()).unwrap();
        // 리눅스 VM의 명령줄에서: 화면을 바꾸고, virtio-scsi CD 컨트롤러를 빼고, CD마다 앞에 USB 저장 장치를 둔다.
        let mut expected: Vec<String> = Vec::new();
        let mut it = linux.iter().peekable();
        while let Some(a) = it.next() {
            if a == "-device" && it.peek().is_some_and(|n| *n == "virtio-scsi-pci,id=scsi0") {
                it.next();
                continue;
            }
            if let Some(rest) = a.strip_prefix("scsi-cd,bus=scsi0.0") {
                let name = rest
                    .split(",id=")
                    .nth(1)
                    .unwrap()
                    .split("-dev")
                    .next()
                    .unwrap();
                expected.push(format!("usb-bot,id={name}-usb,bus=usb.0"));
                expected.push("-device".into());
                expected.push(format!("scsi-cd,bus={name}-usb.0{rest}"));
                continue;
            }
            expected.push(match a.as_str() {
                "virtio-gpu-pci,id=video0" => "ramfb,id=video0".into(),
                _ => a.clone(),
            });
        }
        assert_eq!(win, expected);
        for dev in [
            "ramfb,id=video0",
            "usb-bot,id=cd0-usb,bus=usb.0",
            "scsi-cd,bus=cd0-usb.0,drive=cd0,id=cd0-dev,bootindex=1",
            "scsi-cd,bus=cd1-usb.0,id=cd1-dev",
            "scsi-cd,bus=cidata-usb.0,drive=cidata,id=cidata-dev",
            "tpm-tis-device,tpmdev=tpm0",
        ] {
            assert!(win.iter().any(|a| a == dev), "{dev}: {win:#?}");
        }
        let incoming = build_incoming_cmdline(&spec, &mac_host(), &paths()).unwrap();
        assert_eq!(incoming[..win.len()], win[..]);
        // q35는 그대로다.
        let mut x86 = x86_spec();
        x86.cdroms = vec![cdrom(Some("/pools/iso/win11.raw"), Some(1))];
        let plain = build_cmdline(&x86, &x86_host(), &paths()).unwrap();
        x86.guest_os = Some(VmGuestOs::Windows);
        assert_eq!(build_cmdline(&x86, &x86_host(), &paths()).unwrap(), plain);
    }

    /// 계획 88: serial·WWN·scsi 칸을 쓰지 않는 VM은 명령줄이 그대로다(위 고정물들이 그 바이트다) — 칸이 없으면 아무것도
    /// 더하지 않는다는 것을 따로 본다.
    #[test]
    fn disks_without_ids_keep_the_old_command_line() {
        for (spec, host) in [(x86_spec(), x86_host()), (mac_spec(), mac_host())] {
            let args = build_cmdline(&spec, &host, &paths()).unwrap();
            assert!(
                !args
                    .iter()
                    .any(|a| a.contains("serial=") || a.contains("wwn=") || a.contains("vscsi"))
            );
        }
    }

    /// 계획 88: virtio-blk에 serial, scsi 디스크는 디스크 앞의 컨트롤러 `vscsi0`에 LUN = 디스크 번호로 serial·WWN과 함께.
    fn scsi_spec(base: VmRuntimeSpec) -> VmRuntimeSpec {
        let mut spec = base;
        spec.disks[0].serial = Some("root-01".into());
        let data = RuntimeDisk {
            shared: false,
            secrets: Default::default(),
            read_only: false,
            serial: Some("ov0193a1b2c3d4e5f6a7".into()),
            wwn: Some(Wwn(0x5019_3a1b_2c3d_4e5f)),
            path: "/pools/a/pvc-1.raw".into(),
            kind: DiskKind::File,
            rbd: None,
            format: ImageFormat::Raw,
            bus: DiskBus::Scsi,
            boot_order: None,
            discard: false,
        };
        spec.disks.push(data.clone());
        spec.disks.push(RuntimeDisk {
            serial: None,
            wwn: Some(Wwn(0x5000_0000_0000_0002)),
            path: "/pools/a/pvc-2.raw".into(),
            ..data
        });
        spec
    }

    #[test]
    fn x86_scsi_disks_with_ids() {
        let args = build_cmdline(&scsi_spec(x86_spec()), &x86_host(), &paths()).unwrap();
        insta::assert_snapshot!(args.join("\n"));
    }

    #[test]
    fn aarch64_scsi_disks_with_ids_and_cdrom() {
        let mut spec = scsi_spec(mac_spec());
        spec.cdroms = vec![cdrom(Some("/pools/iso/a.iso"), None)];
        let args = build_cmdline(&spec, &mac_host(), &paths()).unwrap();
        // CD 컨트롤러(`scsi0`)는 그대로 따로 있다.
        assert!(args.contains(&"virtio-scsi-pci,id=scsi0".to_string()));
        insta::assert_snapshot!(args.join("\n"));
    }

    /// 컨트롤러만(`scsi_controller`) 켜면 디스크 앞에 컨트롤러 하나만 더해지고 나머지는 그대로다. 받는 쪽도 같다.
    #[test]
    fn a_scsi_controller_alone_adds_one_device_before_the_disks() {
        for (base, host) in [(x86_spec(), x86_host()), (mac_spec(), mac_host())] {
            let before = build_cmdline(&base, &host, &paths()).unwrap();
            let mut spec = base;
            spec.scsi_controller = true;
            let after = build_cmdline(&spec, &host, &paths()).unwrap();
            let at = after
                .iter()
                .position(|a| a == "virtio-scsi-pci,id=vscsi0")
                .unwrap()
                - 1;
            assert_eq!(after[..at], before[..at]);
            assert_eq!(after[at + 2..], before[at..]);
            assert!(after[at + 2].starts_with("-blockdev") || after[at + 2] == "-blockdev");
            let incoming = build_incoming_cmdline(&spec, &host, &paths()).unwrap();
            assert_eq!(incoming[..after.len()], after[..]);
        }
    }

    /// 계획 88-2: 가운데 디스크를 뗀 VM을 받는 쪽은 배치의 QEMU 번호(`disk_slots`)로 노드·장치·LUN을 단다(원본과 같다).
    /// `read_only` 디스크는 두 블록 노드가 읽기 전용이다. 표가 비면 순번 그대로다.
    #[test]
    fn disk_numbers_follow_the_layout_and_read_only_disks() {
        // 켤 때 디스크 root(0)와 실행 중 붙인 pvc-1(1)·pvc-2(2) 가운데 pvc-1을 뗐다.
        let mut spec = scsi_spec(x86_spec());
        spec.disks.truncate(1);
        let pvc2 = scsi_spec(x86_spec()).disks.pop().unwrap();
        spec.disks.push(RuntimeDisk {
            read_only: true,
            ..pvc2
        });
        spec.scsi_controller = true;
        spec.hotplug = Some(HotplugLayout {
            disk_slots: vec![0, 2],
            scsi_controller: true,
            vcpus: 4,
            max_memory_mib: 8192,
            plugged_mib: 0,
            ports: HOTPLUG_PORTS,
            boot_disks: 1,
            boot_nics: 2,
            disk_ports: vec![NO_PORT],
            nic_ports: vec![],
        });
        let args = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        let has = |a: &str| args.iter().any(|x| x == a);
        assert!(
            has("driver=file,filename=/pools/a/pvc-2.raw,node-name=disk2-file,read-only=on"),
            "{args:?}"
        );
        assert!(
            has("driver=raw,file=disk2-file,node-name=disk2,read-only=on"),
            "{args:?}"
        );
        assert!(
            has(
                "scsi-hd,bus=vscsi0.0,channel=0,scsi-id=0,lun=2,drive=disk2,id=disk2-dev,wwn=0x5000000000000002"
            ),
            "{args:?}"
        );
        assert!(!args.iter().any(|a| a.contains("disk1")), "{args:?}");
        // 표가 없으면 순번(1)이다.
        spec.hotplug.as_mut().unwrap().disk_slots.clear();
        let args = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        assert!(
            args.iter()
                .any(|a| a.contains("lun=1,drive=disk1,id=disk1-dev"))
        );
    }

    /// 계획 91-2: 공유 LVM 디스크(`discard`)는 두 블록 노드에 `discard=unmap`을 단다. 그 밖의 디스크 인자는 그대로다.
    #[test]
    fn discard_disks_pass_guest_trim_down() {
        let base = x86_spec();
        let before = build_cmdline(&base, &x86_host(), &paths()).unwrap();
        let mut spec = base;
        spec.disks[1] = RuntimeDisk {
            path: "/dev/san/opl-a".into(),
            kind: DiskKind::Block,
            format: ImageFormat::Qcow2,
            discard: true,
            ..spec.disks[1].clone()
        };
        let args = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        let has = |a: &str| args.iter().any(|x| x == a);
        assert!(
            has("driver=host_device,filename=/dev/san/opl-a,node-name=disk1-file,discard=unmap"),
            "{args:?}"
        );
        assert!(
            has("driver=qcow2,file=disk1-file,node-name=disk1,discard=unmap"),
            "{args:?}"
        );
        assert_eq!(args.iter().filter(|a| a.contains("discard")).count(), 2);
        assert!(!before.iter().any(|a| a.contains("discard")), "{before:?}");
    }

    /// 계획 121: 공유 디스크는 파일 노드에 `cache.direct=on`, 장치에 `share-rw=on`을 단다.
    #[test]
    fn shared_disks_open_without_host_cache_and_share_writes() {
        let mut spec = x86_spec();
        spec.disks[1] = RuntimeDisk {
            path: "/mnt/nfs/opl-a.raw".into(),
            kind: DiskKind::File,
            format: ImageFormat::Raw,
            shared: true,
            ..spec.disks[1].clone()
        };
        let args = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        assert!(
            args.iter().any(|a| a
                == "driver=file,filename=/mnt/nfs/opl-a.raw,node-name=disk1-file,cache.direct=on"),
            "{args:?}"
        );
        let dev = args.iter().find(|a| a.contains("id=disk1-dev")).unwrap();
        assert!(dev.ends_with(",share-rw=on"), "{dev}");
        let dev0 = args.iter().find(|a| a.contains("id=disk0-dev")).unwrap();
        assert!(!dev0.contains("share-rw"), "{dev0}");
    }

    /// WWN은 scsi 디스크에만, serial은 쉼표 없이 그대로.
    #[test]
    fn disk_ids_only_put_a_wwn_on_scsi_disks() {
        let wwn = Some(Wwn(0x5000_0000_0000_00ff));
        assert_eq!(disk_ids(None, None, DiskBus::Scsi), "");
        assert_eq!(
            disk_ids(Some("a.b_c-1"), wwn, DiskBus::Scsi),
            ",serial=a.b_c-1,wwn=0x50000000000000ff"
        );
        assert_eq!(disk_ids(Some("x"), wwn, DiskBus::VirtioBlk), ",serial=x");
        assert_eq!(disk_ids(None, wwn, DiskBus::Sata), "");
    }

    /// 씨앗만 있어도 드라이브를 단다. 실행 디렉터리 경로의 쉼표도 이스케이프한다.
    #[test]
    fn a_seed_without_cdroms_gets_its_own_drive() {
        let paths = RuntimePaths::new(Path::new("/run/a,b"), Uuid::nil()).unwrap();
        let spec = VmRuntimeSpec {
            cloud_init: Some(seed()),
            ..mac_spec()
        };
        let args = build_cmdline(&spec, &mac_host(), &paths).unwrap();
        assert!(args.contains(&"virtio-scsi-pci,id=scsi0".to_string()));
        assert!(args.contains(
            &"driver=file,filename=/run/a,,b/vm/00000000-0000-0000-0000-000000000000/cidata.iso,node-name=cidata-file,read-only=on"
                .to_string()
        ));
        assert!(args.contains(&"scsi-cd,bus=scsi0.0,drive=cidata,id=cidata-dev".to_string()));
        assert!(!args.iter().any(|a| a.contains("cd0")));
    }

    /// q35의 AHCI 포트 6개를 SATA 디스크·CD·씨앗이 나눠 쓴다. virt의 CD는 SATA 포트를 쓰지 않는다. CD는 4개까지.
    #[test]
    fn sata_ports_and_cdrom_limits() {
        let err = |spec: &VmRuntimeSpec, host: &HostProfile| {
            build_cmdline(spec, host, &paths()).unwrap_err()
        };
        let mut q35 = x86_spec();
        q35.disks[0].bus = DiskBus::Sata;
        q35.cdroms = vec![cdrom(None, None); 3];
        q35.cloud_init = Some(seed());
        // SATA 디스크 2 + CD 3 + 씨앗 1 = 6
        let args = build_cmdline(&q35, &x86_host(), &paths()).unwrap();
        assert!(args.contains(&"ide-cd,bus=ide.5,drive=cidata,id=cidata-dev".to_string()));
        q35.cdroms.push(cdrom(None, None));
        assert_eq!(err(&q35, &x86_host()), CmdlineError::TooManySataDevices);
        // 씨앗을 빼거나 SATA 디스크를 virtio로 바꾸면 6이다.
        q35.cloud_init = None;
        build_cmdline(&q35, &x86_host(), &paths()).unwrap();
        q35.cloud_init = Some(seed());
        q35.disks[0].bus = DiskBus::VirtioBlk;
        build_cmdline(&q35, &x86_host(), &paths()).unwrap();

        let mut virt = mac_spec();
        virt.cdroms = vec![cdrom(None, None); MAX_CDROMS];
        virt.cloud_init = Some(seed());
        build_cmdline(&virt, &mac_host(), &paths()).unwrap();
        virt.cdroms.push(cdrom(None, None));
        assert_eq!(err(&virt, &mac_host()), CmdlineError::TooManyCdroms);
    }

    fn sb_host(mut host: HostProfile, code: &str, vars: &str) -> HostProfile {
        host.secure_boot = Some(crate::firmware::FirmwarePair {
            code: code.into(),
            vars_template: vars.into(),
        });
        host
    }

    /// TPM은 CD·씨앗 뒤, `-vnc` 바로 앞에 붙고 앞 장치의 인자는 그대로다. q35는 `tpm-crb`, virt는 `tpm-tis-device`다.
    /// 받는 쪽도 같다.
    #[test]
    fn tpm_goes_after_everything_else() {
        let tpm = Some(orbivisor_types::runtime::RuntimeTpm {
            fresh: false,
            epoch: 0,
        });
        let sock =
            "socket,id=chrtpm,path=/run/orbivisor/vm/00000000-0000-0000-0000-000000000000/tpm.sock";
        for (spec, host, dev) in [
            (x86_spec(), x86_host(), "tpm-crb,tpmdev=tpm0"),
            (mac_spec(), mac_host(), "tpm-tis-device,tpmdev=tpm0"),
        ] {
            let mut spec = spec;
            spec.cdroms = vec![cdrom(Some("/pools/iso/x.raw"), None)];
            let without = build_cmdline(&spec, &host, &paths()).unwrap();
            let with_tpm = VmRuntimeSpec { tpm, ..spec };
            let with = build_cmdline(&with_tpm, &host, &paths()).unwrap();
            assert_inserted_before_vnc(
                &with,
                &without,
                &[
                    "-chardev",
                    sock,
                    "-tpmdev",
                    "emulator,id=tpm0,chardev=chrtpm",
                    "-device",
                    dev,
                ],
            );
            let incoming = build_incoming_cmdline(&with_tpm, &host, &paths()).unwrap();
            assert_eq!(incoming[..with.len()], with[..]);
        }
    }

    /// Secure Boot(q35): SMM, secure pflash, MS 키 펌웨어의 코드. 변수 파일 경로는 그대로다. virt는 코드만 바뀐다.
    #[test]
    fn secure_boot_uses_smm_and_the_enrolled_firmware() {
        let host = sb_host(x86_host(), "/usr/share/OVMF/OVMF_CODE_4M.secboot.fd", "/v");
        let plain = build_cmdline(&x86_spec(), &host, &paths()).unwrap();
        let spec = VmRuntimeSpec {
            secure_boot: true,
            ..x86_spec()
        };
        let args = build_cmdline(&spec, &host, &paths()).unwrap();
        assert!(args.contains(&"q35,smm=on,accel=kvm".to_string()));
        let g = args.iter().position(|a| a == "-global").unwrap();
        assert_eq!(args[g + 1], "driver=cfi.pflash01,property=secure,value=on");
        assert_eq!(args[g + 2], "-drive");
        assert_eq!(
            args[g + 3],
            "if=pflash,unit=0,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.secboot.fd"
        );
        assert!(args.contains(
            &"if=pflash,unit=1,format=raw,auto-read-only=off,file=/run/orbivisor/vm/00000000-0000-0000-0000-000000000000/uefi-vars.fd"
                .to_string()
        ));
        // 끄면 Secure Boot 펌웨어가 있어도 계획 58과 같다.
        assert!(plain.contains(&"q35,accel=kvm".to_string()));
        assert!(
            !plain
                .iter()
                .any(|a| a.contains("secboot") || a == "-global")
        );

        let host = sb_host(mac_host(), "/sb/code.fd", "/sb/vars.fd");
        let spec = VmRuntimeSpec {
            secure_boot: true,
            ..mac_spec()
        };
        let args = build_cmdline(&spec, &host, &paths()).unwrap();
        assert!(args.contains(&"virt,accel=hvf".to_string()));
        assert!(!args.contains(&"-global".to_string()));
        assert!(
            args.contains(&"if=pflash,unit=0,format=raw,readonly=on,file=/sb/code.fd".to_string())
        );
    }

    #[test]
    fn secure_boot_needs_uefi_and_the_firmware() {
        let spec = VmRuntimeSpec {
            secure_boot: true,
            ..x86_spec()
        };
        assert_eq!(
            build_cmdline(&spec, &x86_host(), &paths()).unwrap_err(),
            CmdlineError::NoSecureBootFirmware
        );
        let bios = VmRuntimeSpec {
            firmware: Firmware::Bios,
            ..spec
        };
        let host = sb_host(x86_host(), "/c", "/v");
        assert_eq!(
            build_cmdline(&bios, &host, &paths()).unwrap_err(),
            CmdlineError::SecureBootNeedsUefi
        );
    }
    // -------------------------------------------------------------------------------------------------------------
    // vNUMA·메모리 백엔드·hugepages(계획 64)
    // -------------------------------------------------------------------------------------------------------------

    fn guest(sockets: &[u16], memory_mib: u32) -> orbivisor_types::numa::GuestNode {
        orbivisor_types::numa::GuestNode {
            sockets: sockets.to_vec(),
            memory_mib,
        }
    }

    fn shared_numa(nodes: Vec<orbivisor_types::numa::GuestNode>) -> ResolvedNuma {
        ResolvedNuma {
            nodes,
            distances: Vec::new(),
            page: None,
            policy: Default::default(),
            thread_policy: None,
            emulator: None,
            memory: None,
        }
    }

    /// `-m` 다음부터 장치 앞까지의 인자
    fn after_memory(args: &[String]) -> Vec<String> {
        let at = args.iter().position(|a| a == "-m").unwrap() + 2;
        let end = args[at..]
            .iter()
            .position(|a| a == "-device" || a == "-drive")
            .unwrap()
            + at;
        args[at..end].to_vec()
    }

    /// 기능을 쓰지 않는 VM(`host`·`max`, NUMA 없음)은 배치·고정이 있어도 명령줄이 바이트까지 같다.
    #[test]
    fn vms_without_numa_keep_the_old_command_line() {
        for model in [CpuModel::Host, CpuModel::Max] {
            let mut spec = x86_spec();
            spec.cpu.model = model;
            let before = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
            spec.pinning = Some(orbivisor_types::runtime::RuntimePinning {
                emulator: "1".parse().unwrap(),
                vcpus: Vec::new(),
                slots_per_socket: 4,
                scope: None,
            });
            assert_eq!(build_cmdline(&spec, &x86_host(), &paths()).unwrap(), before);
            assert!(
                !before
                    .iter()
                    .any(|a| a == "-numa" || a.contains("memory-backend"))
            );
        }
    }

    fn runtime_share(tag: &str) -> orbivisor_types::share::RuntimeShare {
        orbivisor_types::share::RuntimeShare {
            tag: tag.into(),
            dir: "/srv/share".into(),
            mount: None,
            read_only: false,
            owner: None,
        }
    }

    /// 공유 폴더: 게스트 메모리를 virtiofsd와 나눠 보는 memfd로 켜고, 장치는 맨 뒤에 붙는다.
    #[test]
    fn shared_folders_need_shared_memory_and_come_last() {
        let mut spec = x86_spec();
        let plain = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        spec.shares = vec![runtime_share("data"), runtime_share("docs")];
        assert_eq!(
            build_cmdline(&spec, &x86_host(), &paths()),
            Err(CmdlineError::ShareFds {
                shares: 2,
                passed: 0
            })
        );
        let fds = PassedFds {
            shares: &[31, 32],
            ..PassedFds::default()
        };
        let build =
            |spec: &VmRuntimeSpec| build_vm_cmdline(spec, &x86_host(), &paths(), &[], &fds, false);
        let args = build(&spec).unwrap();
        let ram = format!(
            "memory-backend-memfd,id=ram0,size={}M,share=on",
            spec.memory_mib
        );
        assert!(args.contains(&ram), "{args:?}");
        assert!(
            args.iter().any(|a| a.contains(",memory-backend=ram0")),
            "{args:?}"
        );
        let added = [
            "-chardev",
            "socket,id=fs0,fd=31",
            "-device",
            "vhost-user-fs-pci,id=fs0-dev,chardev=fs0,tag=data,queue-size=1024",
            "-chardev",
            "socket,id=fs1,fd=32",
            "-device",
            "vhost-user-fs-pci,id=fs1-dev,chardev=fs1,tag=docs,queue-size=1024",
        ];
        assert!(args.ends_with(&added.map(String::from)), "{args:?}");
        // 그 밖은 그대로다.
        let rest: Vec<String> = args[..args.len() - added.len()]
            .iter()
            .map(|a| a.replace(",memory-backend=ram0", ""))
            .collect();
        let at = rest.iter().position(|a| *a == ram).unwrap();
        let mut rest = rest;
        rest.drain(at - 1..=at);
        assert_eq!(rest, plain);

        // vNUMA면 노드마다의 백엔드를 나눈다.
        spec.cpu.sockets = 2;
        spec.numa = Some(shared_numa(vec![guest(&[0], 4096), guest(&[1], 4096)]));
        let args = build(&spec).unwrap();
        for i in 0..2 {
            let want = format!("memory-backend-memfd,id=ram-node{i},size=4096M,share=on");
            assert!(args.contains(&want), "{args:?}");
        }
        assert!(!args.iter().any(|a| a.contains("memory-backend=ram0")));
    }

    #[test]
    fn shared_vnuma_has_a_ram_backend_and_the_sockets_of_each_node() {
        let mut spec = x86_spec();
        spec.cpu.sockets = 2;
        spec.cpu.cores = 2;
        let before = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        spec.numa = Some(shared_numa(vec![guest(&[0], 4096), guest(&[1], 4096)]));
        let args = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        assert_eq!(
            after_memory(&args),
            [
                "-object",
                "memory-backend-ram,id=ram-node0,size=4096M",
                "-numa",
                "node,nodeid=0,memdev=ram-node0",
                "-object",
                "memory-backend-ram,id=ram-node1,size=4096M",
                "-numa",
                "node,nodeid=1,memdev=ram-node1",
                "-numa",
                "cpu,node-id=0,socket-id=0",
                "-numa",
                "cpu,node-id=1,socket-id=1",
            ]
        );
        // 그 밖은 그대로다(장치 순서·PCI 주소, `-smp`·`-cpu`).
        let rest: Vec<&String> = args
            .iter()
            .filter(|a| !after_memory(&args).contains(a))
            .collect();
        let old: Vec<&String> = before.iter().collect();
        assert_eq!(rest, old);
    }

    #[test]
    fn dedicated_1g_vms_bind_preallocated_hugetlb_memory_with_distances() {
        let mut spec = x86_spec();
        spec.cpu.sockets = 2;
        spec.cpu.cores = 2;
        let mut numa = shared_numa(vec![guest(&[0], 4096), guest(&[1], 4096)]);
        numa.policy = orbivisor_types::numa::CpuPolicy::Dedicated;
        numa.page = Some(PageKind::Size1G);
        numa.memory = Some(MemoryPolicy::Strict);
        numa.distances = vec![vec![10, 21], vec![21, 10]];
        spec.numa = Some(numa);
        spec.host_placement = Some(HostPlacement {
            node: Uuid::nil(),
            vcpus: vec![4, 5, 12, 13],
            siblings: Default::default(),
            emulator: Default::default(),
            host_nodes: vec![1, 0],
        });
        let args = after_memory(&build_cmdline(&spec, &x86_host(), &paths()).unwrap());
        assert_eq!(
            args[1],
            "memory-backend-memfd,id=ram-node0,size=4096M,hugetlb=on,hugetlbsize=1G,host-nodes=1,policy=bind,prealloc=on,prealloc-threads=4"
        );
        assert_eq!(
            args[5],
            "memory-backend-memfd,id=ram-node1,size=4096M,hugetlb=on,hugetlbsize=1G,host-nodes=0,policy=bind,prealloc=on,prealloc-threads=4"
        );
        assert_eq!(args[args.len() - 2..], ["-numa", "dist,src=0,dst=1,val=21"]);
        // 공유 VM의 `preferred`는 미리 잡지 않는다.
        let numa = spec.numa.as_mut().unwrap();
        numa.policy = Default::default();
        numa.page = None;
        numa.memory = Some(MemoryPolicy::Preferred);
        let args = after_memory(&build_cmdline(&spec, &x86_host(), &paths()).unwrap());
        assert_eq!(
            args[1],
            "memory-backend-ram,id=ram-node0,size=4096M,host-nodes=1,policy=preferred"
        );
    }

    /// 핫플러그 배치의 virtio-mem은 게스트 노드마다 장치이고(`node=`), 2M hugepages VM은 장치가 미리 잡는다.
    #[test]
    fn virtio_mem_is_one_device_per_guest_node() {
        let mut spec = hotplug_spec();
        spec.cpu.sockets = 2;
        spec.cpu.cores = 1;
        let mut numa = shared_numa(vec![guest(&[0], 2048), guest(&[1], 2048)]);
        numa.page = Some(PageKind::Size2M);
        numa.memory = Some(MemoryPolicy::Strict);
        spec.numa = Some(numa);
        spec.host_placement = Some(HostPlacement {
            node: Uuid::nil(),
            vcpus: Vec::new(),
            siblings: Default::default(),
            emulator: Default::default(),
            host_nodes: vec![0, 1],
        });
        let args = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        let has = |s: &str| args.iter().any(|a| a == s);
        // 상한 16384 − 4096 = 12288을 둘로, 꽂은 2048도 둘로. 리뷰 1: 상한의 페이지를 띄울 때 예약하지 않는다(`reserve=off`).
        assert!(has(
            "memory-backend-memfd,id=vmem0,size=6144M,hugetlb=on,hugetlbsize=2M,host-nodes=0,policy=bind,reserve=off"
        ));
        assert!(has(
            "memory-backend-memfd,id=vmem1,size=6144M,hugetlb=on,hugetlbsize=2M,host-nodes=1,policy=bind,reserve=off"
        ));
        // 켤 때 메모리는 그대로 예약하고 미리 잡는다.
        assert!(
            args.iter()
                .filter(|a| a.contains("id=ram-node"))
                .all(|a| !a.contains("reserve=off") && a.contains("prealloc=on")),
            "{args:?}"
        );
        assert!(has(
            "virtio-mem-pci,id=vmem0-dev,memdev=vmem0,node=0,block-size=2M,requested-size=1024M,prealloc=on"
        ));
        assert!(has(
            "virtio-mem-pci,id=vmem1-dev,memdev=vmem1,node=1,block-size=2M,requested-size=1024M,prealloc=on"
        ));
        assert!(
            !args
                .iter()
                .any(|a| a.contains("id=vmem0-dev,memdev=vmem0,block-size"))
        );
        // 실행 중 붙인 vCPU는 그대로다(노드는 QEMU가 매핑에서 채운다).
        assert!(has(
            "host-x86_64-cpu,id=cpu2,socket-id=0,core-id=2,thread-id=0"
        ));
    }

    /// 계획 99 §4: 빈 메모리 돌려주기 장치는 값이 참일 때만, 다른 장치 뒤(`-vnc` 앞)에 하나 붙고 나머지는 그대로다.
    #[test]
    fn free_page_reporting_adds_one_balloon_after_the_other_devices() {
        let mut spec = x86_spec();
        let plain = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        assert!(!plain.iter().any(|x| x.contains("balloon")));
        spec.free_page_reporting = true;
        let args = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        let at = args.iter().position(|x| x == "-vnc").unwrap();
        assert_eq!(
            args[at - 2..at],
            [
                "-device",
                "virtio-balloon-pci,id=balloon0,free-page-reporting=on"
            ]
        );
        let mut without = args.clone();
        without.drain(at - 2..at);
        assert_eq!(without, plain);
        // 계획 188: 노드가 크기를 바꾸는 벌룬도 같은 장치다.
        spec.balloon = true;
        let args = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        assert_eq!(
            args[at - 1],
            "virtio-balloon-pci,id=balloon0,free-page-reporting=on,deflate-on-oom=on"
        );
        spec.free_page_reporting = false;
        let args = build_cmdline(&spec, &x86_host(), &paths()).unwrap();
        assert_eq!(
            args[at - 1],
            "virtio-balloon-pci,id=balloon0,deflate-on-oom=on"
        );
    }

    /// 계획 99 §3·§5: KSM 합치기를 끄면 `mem-merge=off`, TCG 번역 캐시는 `-accel tcg,tb-size=`(그때 `-machine`에 `accel=`
    /// 없음). 기본 시험 노드(`mem_merge`, 크기 0)는 명령줄이 그대로다.
    #[test]
    fn ksm_off_and_tcg_cache_size_change_only_the_machine_options() {
        let spec = x86_spec();
        let mut host = x86_host();
        let plain = build_cmdline(&spec, &host, &paths()).unwrap();
        assert!(plain.contains(&"q35,accel=kvm".to_string()));
        host.mem_merge = false;
        host.tcg_tb_size_mib = 128;
        let kvm = build_cmdline(&spec, &host, &paths()).unwrap();
        assert!(
            kvm.contains(&"q35,mem-merge=off,accel=kvm".to_string()),
            "{kvm:?}"
        );
        assert!(!kvm.contains(&"-accel".to_string()));
        host.accel = Accel::Tcg;
        let tcg = build_cmdline(&spec, &host, &paths()).unwrap();
        let at = tcg.iter().position(|x| x == "-machine").unwrap();
        assert_eq!(
            tcg[at + 1..at + 4],
            ["q35,mem-merge=off", "-accel", "tcg,tb-size=128"]
        );
        let mut same = plain.clone();
        same.retain(|x| x != "q35,accel=kvm");
        let mut changed = kvm.clone();
        changed.retain(|x| x != "q35,mem-merge=off,accel=kvm");
        assert_eq!(same, changed);
    }

    /// 계획 104 §5: 강화 VM은 노드가 KSM을 켰어도(`mem_merge`) `mem-merge=off`이고 다른 인자는 그대로다.
    #[test]
    fn hardened_vm_turns_off_ksm_even_when_the_node_merges() {
        let mut spec = x86_spec();
        let host = x86_host();
        assert!(host.mem_merge);
        let plain = build_cmdline(&spec, &host, &paths()).unwrap();
        spec.hardened = true;
        let hardened = build_cmdline(&spec, &host, &paths()).unwrap();
        assert!(
            hardened.contains(&"q35,mem-merge=off,accel=kvm".to_string()),
            "{hardened:?}"
        );
        let mut same = plain.clone();
        same.retain(|x| x != "q35,accel=kvm");
        let mut changed = hardened.clone();
        changed.retain(|x| x != "q35,mem-merge=off,accel=kvm");
        assert_eq!(same, changed);
    }

    #[test]
    fn aarch64_virt_gets_the_same_numa_options() {
        let mut spec = x86_spec();
        spec.machine = MachineType::Virt;
        spec.disks.retain(|d| d.bus != DiskBus::Sata);
        spec.cpu.sockets = 2;
        spec.cpu.cores = 1;
        spec.numa = Some(shared_numa(vec![guest(&[0], 4096), guest(&[1], 4096)]));
        let args = build_cmdline(&spec, &mac_host(), &paths()).unwrap();
        assert!(args.contains(&"cpu,node-id=1,socket-id=1".to_string()));
        assert!(args.contains(&"memory-backend-ram,id=ram-node1,size=4096M".to_string()));
    }

    fn helper_args<'a>(
        arch: Arch,
        accel: Accel,
        disks: &'a [HelperDisk<'a>],
        drop: Option<HelperDrop>,
        sandbox: bool,
    ) -> RestoreHelperArgs<'a> {
        RestoreHelperArgs {
            master_file: None,
            writable: false,
            id: Uuid::nil(),
            arch,
            accel,
            kernel: Path::new("/usr/share/orbivisor/restore/aarch64/Image"),
            initrd: Path::new("/usr/share/orbivisor/restore/aarch64/initrd.img"),
            memory_mib: 512,
            vcpus: 2,
            disks,
            ctl_socket: Path::new("/run/orbivisor/file-restore/x/ctl.sock"),
            console_log: Path::new("/var/lib/orbivisor/file-restore/x/console.log"),
            drop,
            sandbox,
            tcg_tb_size_mib: 0,
        }
    }

    /// 계획 103-3: 암호화 풀 백업 원본은 마스터 키 객체와 봉한 secret으로 열고(층마다 `encrypt`) 버리는 덮개도 같은
    /// secret으로 암호화한다. 명령줄에 평문 문구는 없다.
    #[test]
    fn restore_helper_opens_encrypted_backups_with_sealed_secrets() {
        let master = crate::MasterKey::from_bytes([3; 32]);
        let sealed = master.seal("plain-passphrase");
        let chain = LiveRestoreSource::Qcow2 {
            chain: vec!["/b/2/disk0.qcow2".into(), "/b/1/disk0.qcow2".into()],
        };
        let disks = [HelperDisk {
            source: &chain,
            overlay: Path::new("/o0.qcow2"),
            secret: Some(&sealed),
        }];
        let mut a = helper_args(Arch::Aarch64, Accel::Kvm, &disks, None, false);
        a.master_file = Some(Path::new("/run/fr/master.key"));
        let line = build_restore_helper_cmdline(&a).unwrap().join(" ");
        assert!(
            line.contains("-object secret,id=master0,format=raw,file=/run/fr/master.key"),
            "{line}"
        );
        assert!(line.contains(&sealed.object("src0-sec")), "{line}");
        assert_eq!(
            line.matches(r#""encrypt":{"format":"luks","key-secret":"src0-sec"}"#)
                .count(),
            2,
            "{line}"
        );
        assert!(
            line.contains("node-name=ov0,encrypt.format=luks,encrypt.key-secret=src0-sec"),
            "{line}"
        );
        assert!(!line.contains("plain-passphrase"), "{line}");
    }

    /// 계획 96-8: 쓰기 도우미는 덮개 없이 NBD 디스크에 바로 붙고 `opl.write=1`을 준다. NBD가 아니면 거절한다.
    #[test]
    fn writable_helper_attaches_the_nbd_disk_directly() {
        let nbd = LiveRestoreSource::Nbd {
            socket: "/run/fr/nbd0.sock".into(),
            export: String::new(),
        };
        let mut disks = [HelperDisk {
            source: &nbd,
            overlay: Path::new("/o0.qcow2"),
            secret: None,
        }];
        let mut a = helper_args(Arch::Aarch64, Accel::Kvm, &disks, None, false);
        a.writable = true;
        let line = build_restore_helper_cmdline(&a).unwrap().join(" ");
        assert!(line.contains(" opl.proto=4 opl.write=1 "), "{line}");
        assert!(line.contains("server.path=/run/fr/nbd0.sock,export=,node-name=src0 -device virtio-blk-pci,drive=src0,serial=opl-disk0"), "{line}");
        assert!(
            !line.contains("read-only") && !line.contains("/o0.qcow2"),
            "{line}"
        );
        let chain = LiveRestoreSource::Qcow2 {
            chain: vec!["/b/disk0.qcow2".into()],
        };
        disks[0].source = &chain;
        let mut a = helper_args(Arch::Aarch64, Accel::Kvm, &disks, None, false);
        a.writable = true;
        assert_eq!(
            build_restore_helper_cmdline(&a),
            Err(CmdlineError::WritableHelperDisk)
        );
    }

    /// 계획 99 §5: TCG 도우미는 번역 캐시 크기를 `-accel`로 받고 `-machine`에는 `accel=`이 없다. KVM은 그대로다.
    #[test]
    fn tcg_helper_gets_a_smaller_translation_cache() {
        let mut a = helper_args(Arch::Aarch64, Accel::Tcg, &[], None, false);
        a.tcg_tb_size_mib = 128;
        let args = build_restore_helper_cmdline(&a).unwrap();
        let at = args.iter().position(|x| x == "-machine").unwrap();
        assert_eq!(args[at + 1], "virt,gic-version=max");
        assert_eq!(args[at + 2..at + 4], ["-accel", "tcg,tb-size=128"]);
        let mut kvm = helper_args(Arch::X86_64, Accel::Kvm, &[], None, false);
        kvm.tcg_tb_size_mib = 128;
        let args = build_restore_helper_cmdline(&kvm).unwrap();
        assert!(args.contains(&"q35,accel=kvm".to_string()));
        assert!(!args.contains(&"-accel".to_string()));
    }

    /// 계획 69 §7.4: aarch64 TCG 도우미 — 펌웨어 없는 직접 부팅, 원본(NBD·qcow2 체인)은 읽기 전용, 덮개에 장치, 네트워크·화면
    /// 없음, `pauth-impdef`, 권한 내림·sandbox는 맨 끝.
    #[test]
    fn restore_helper_cmdline_aarch64_tcg() {
        let nbd = LiveRestoreSource::Nbd {
            socket: "/run/orbivisor/file-restore/x/nbd,1.sock".into(),
            export: "disk0".into(),
        };
        let chain = LiveRestoreSource::Qcow2 {
            chain: vec!["/bk/b2/disk1.qcow2".into(), "/bk/b1/disk1.qcow2".into()],
        };
        let disks = [
            HelperDisk {
                source: &nbd,
                overlay: Path::new("/var/lib/orbivisor/file-restore/x/ov0.qcow2"),
                secret: None,
            },
            HelperDisk {
                source: &chain,
                overlay: Path::new("/var/lib/orbivisor/file-restore/x/ov1.qcow2"),
                secret: None,
            },
        ];
        let args = build_restore_helper_cmdline(&helper_args(
            Arch::Aarch64,
            Accel::Tcg,
            &disks,
            Some(HelperDrop::RunWith("nobody".into())),
            true,
        ))
        .unwrap();
        let line = args.join(" ");
        let expected = [
            "-name orbivisor-fr-00000000-0000-0000-0000-000000000000 -nodefaults -no-user-config -display none -net none",
            " -machine virt,accel=tcg,gic-version=max -cpu max,pauth-impdef=on -smp 2 -m 512M",
            " -kernel /usr/share/orbivisor/restore/aarch64/Image -initrd /usr/share/orbivisor/restore/aarch64/initrd.img",
            " -append console=ttyAMA0 panic=-1 quiet opl.session=00000000-0000-0000-0000-000000000000 opl.proto=4",
            " -blockdev driver=nbd,server.type=unix,server.path=/run/orbivisor/file-restore/x/nbd,,1.sock,export=disk0,read-only=on,node-name=src0",
            " -blockdev driver=qcow2,file.driver=file,file.filename=/var/lib/orbivisor/file-restore/x/ov0.qcow2,backing=src0,node-name=ov0",
            " -device virtio-blk-pci,drive=ov0,serial=opl-disk0",
        ]
        .concat();
        assert!(line.starts_with(&expected), "{line}");
        let src1: serde_json::Value = serde_json::from_str(&args[args.len() - 22]).unwrap();
        assert_eq!(src1["node-name"], "src1");
        assert_eq!(src1["read-only"], true);
        assert_eq!(src1["file"]["filename"], "/bk/b2/disk1.qcow2");
        assert_eq!(src1["backing"]["file"]["filename"], "/bk/b1/disk1.qcow2");
        assert_eq!(src1["backing"]["backing"], serde_json::Value::Null);
        assert!(line.ends_with(concat!(
            " -device virtio-blk-pci,drive=ov1,serial=opl-disk1 -device virtio-serial-pci",
            " -chardev socket,id=ctl,path=/run/orbivisor/file-restore/x/ctl.sock,server=on,wait=off",
            " -device virtserialport,chardev=ctl,name=org.orbivisor.restore.0 -device virtio-rng-pci",
            " -chardev file,id=con,path=/var/lib/orbivisor/file-restore/x/console.log,append=on -serial chardev:con",
            " -no-reboot -run-with user=nobody",
            " -sandbox on,obsolete=deny,spawn=deny,resourcecontrol=deny"
        )), "{line}");
        assert!(!line.contains("reconnect-delay"), "{line}");
        for absent in ["-netdev", "-vnc", "usb", "virtio-net", "-drive", "pflash"] {
            assert!(!line.contains(absent), "{absent}: {line}");
        }
    }

    /// x86 KVM은 `q35`·`-cpu host`·`ttyS0`, HVF는 GIC 판을 정하지 않는다, 옛 QEMU는 `-runas`, 디스크 수 상한.
    #[test]
    fn restore_helper_cmdline_variants() {
        let x86 = build_restore_helper_cmdline(&helper_args(
            Arch::X86_64,
            Accel::Kvm,
            &[],
            Some(HelperDrop::Runas("nobody".into())),
            false,
        ))
        .unwrap()
        .join(" ");
        assert!(x86.contains("-machine q35,accel=kvm -cpu host "), "{x86}");
        assert!(x86.contains("console=ttyS0 "), "{x86}");
        assert!(x86.ends_with("-no-reboot -runas nobody"), "{x86}");
        let x86_tcg =
            build_restore_helper_cmdline(&helper_args(Arch::X86_64, Accel::Tcg, &[], None, true))
                .unwrap()
                .join(" ");
        assert!(
            x86_tcg.contains("-machine q35,accel=tcg -cpu max "),
            "{x86_tcg}"
        );
        // 내리지 않으면 권한 올리기도 막는다.
        assert!(
            x86_tcg.ends_with(
                "-no-reboot -sandbox on,obsolete=deny,elevateprivileges=deny,spawn=deny,resourcecontrol=deny"
            ),
            "{x86_tcg}"
        );
        let hvf =
            build_restore_helper_cmdline(&helper_args(Arch::Aarch64, Accel::Hvf, &[], None, false))
                .unwrap()
                .join(" ");
        assert!(hvf.contains("-machine virt,accel=hvf -cpu host "), "{hvf}");
        let src = LiveRestoreSource::Qcow2 {
            chain: vec!["/bk/d.qcow2".into()],
        };
        let disks: Vec<HelperDisk> = (0..=MAX_HELPER_DISKS)
            .map(|_| HelperDisk {
                source: &src,
                overlay: Path::new("/o.qcow2"),
                secret: None,
            })
            .collect();
        assert_eq!(
            build_restore_helper_cmdline(&helper_args(
                Arch::X86_64,
                Accel::Kvm,
                &disks,
                None,
                false
            )),
            Err(CmdlineError::TooManyHelperDisks(MAX_HELPER_DISKS + 1))
        );
    }

    // -------------------------------------------------------------------------------------------------------------
    // 기밀 VM(계획 106 §4)
    // -------------------------------------------------------------------------------------------------------------

    fn cvm_host() -> HostProfile {
        HostProfile {
            confidential: crate::host::HostCvm {
                snp: Some(crate::host::SnpHost {
                    firmware: "/usr/share/edk2/ovmf/OVMF.amdsev.fd".into(),
                    cbitpos: 51,
                    reduced_phys_bits: 1,
                    cpu_sig: 0x00a1_0f11,
                }),
                tdx: Some(crate::host::TdxHost {
                    firmware: "/usr/share/edk2/ovmf/OVMF.inteltdx.fd".into(),
                    qgs: None,
                }),
            },
            ..x86_host()
        }
    }

    /// 기밀 VM: 4 GiB, 게스트 에이전트(virtio-serial)와 빈 메모리 돌려주기 설정(기밀 VM은 풍선을 달지 않음). 디스크·NIC는
    /// [`x86_spec`] 그대로(virtio-blk·SATA, virtio-net·e1000e).
    fn cvm_spec(tech: orbivisor_types::cvm::CvmTech) -> VmRuntimeSpec {
        VmRuntimeSpec {
            memory_mib: 4096,
            guest_agent: true,
            free_page_reporting: true,
            balloon: false,
            confidential: Some(orbivisor_types::cvm::RuntimeCvm::new(tech, Uuid::nil())),
            ..x86_spec()
        }
    }

    /// virtio PCI 장치(`virtio-*-pci`)마다 `iommu_platform=on`이 붙었는지(기밀 게스트가 `ACCESS_PLATFORM` 없는 장치를 거절)
    fn assert_virtio_behind_iommu(args: &[String]) {
        let virtio: Vec<&String> = args
            .iter()
            .filter(|a| a.starts_with("virtio-") && a.contains("-pci"))
            .collect();
        assert!(virtio.len() >= 3, "{virtio:?}");
        for dev in virtio {
            assert!(dev.ends_with(",iommu_platform=on"), "{dev}");
        }
    }

    #[test]
    fn sev_snp_vm() {
        let args = build_cmdline(
            &cvm_spec(orbivisor_types::cvm::CvmTech::SevSnp),
            &cvm_host(),
            &paths(),
        )
        .unwrap();
        insta::assert_snapshot!(args.join("\n"));
        assert!(
            !args
                .iter()
                .any(|a| a.contains("pflash") || a.contains("balloon"))
        );
        assert_virtio_behind_iommu(&args);
    }

    #[test]
    fn tdx_vm() {
        let args = build_cmdline(
            &cvm_spec(orbivisor_types::cvm::CvmTech::Tdx),
            &cvm_host(),
            &paths(),
        )
        .unwrap();
        insta::assert_snapshot!(args.join("\n"));
        assert!(
            !args
                .iter()
                .any(|a| a.contains("pflash") || a.contains("balloon"))
        );
        assert_virtio_behind_iommu(&args);
    }

    /// QGS가 있으면 TDX 객체를 JSON 꼴로 쓴다(SocketAddress를 점 표기로 쓰지 않게). 나머지는 그대로다.
    #[test]
    fn tdx_with_a_quote_service_uses_a_json_object() {
        let spec = cvm_spec(orbivisor_types::cvm::CvmTech::Tdx);
        let plain = build_cmdline(&spec, &cvm_host(), &paths()).unwrap();
        let mut host = cvm_host();
        host.confidential.tdx.as_mut().unwrap().qgs = Some("/var/run/tdx-qgs/qgs.socket".into());
        let args = build_cmdline(&spec, &host, &paths()).unwrap();
        let at = plain
            .iter()
            .position(|a| a.starts_with("tdx-guest,"))
            .unwrap();
        let object: serde_json::Value = serde_json::from_str(&args[at]).unwrap();
        assert_eq!(
            object,
            serde_json::json!({
                "qom-type": "tdx-guest",
                "id": "cvm0",
                "sept-ve-disable": true,
                "mrconfigid": spec.confidential.as_ref().unwrap().host_data,
                "quote-generation-socket": {"type": "unix", "path": "/var/run/tdx-qgs/qgs.socket"}
            })
        );
        assert_eq!(args[..at], plain[..at]);
        assert_eq!(args[at + 1..], plain[at + 1..]);
    }

    /// vNUMA 기밀 VM: 게스트 노드마다 memfd 백엔드(`host-nodes` 없음)이고 `-machine`에 `memory-backend`가 없다.
    #[test]
    fn confidential_vnuma_uses_a_memfd_per_node() {
        let mut spec = cvm_spec(orbivisor_types::cvm::CvmTech::SevSnp);
        spec.numa = Some(shared_numa(vec![guest(&[0], 2048), guest(&[1], 2048)]));
        spec.cpu.sockets = 2;
        spec.cpu.cores = 2;
        let args = build_cmdline(&spec, &cvm_host(), &paths()).unwrap();
        let m = args.iter().position(|a| a == "-machine").unwrap();
        assert_eq!(
            args[m + 1],
            "q35,smm=off,mem-merge=off,confidential-guest-support=cvm0,accel=kvm"
        );
        let memory = args.iter().position(|a| a == "-m").unwrap();
        assert_eq!(
            args[memory..memory + 14],
            [
                "-m",
                "4096M",
                "-object",
                "memory-backend-memfd,id=ram-node0,size=2048M",
                "-numa",
                "node,nodeid=0,memdev=ram-node0",
                "-object",
                "memory-backend-memfd,id=ram-node1,size=2048M",
                "-numa",
                "node,nodeid=1,memdev=ram-node1",
                "-numa",
                "cpu,node-id=0,socket-id=0",
                "-numa",
                "cpu,node-id=1,socket-id=1",
            ]
        );
        assert!(!args.iter().any(|a| a.contains("id=ram0")));
        assert!(args.iter().any(|a| a.starts_with("sev-snp-guest,id=cvm0,")));
    }

    /// 기밀 VM의 virtio-scsi 디스크 컨트롤러도 IOMMU 뒤다.
    #[test]
    fn confidential_scsi_controllers_are_behind_the_iommu() {
        let spec = scsi_spec(cvm_spec(orbivisor_types::cvm::CvmTech::SevSnp));
        let args = build_cmdline(&spec, &cvm_host(), &paths()).unwrap();
        assert!(
            args.contains(&"virtio-scsi-pci,id=vscsi0,iommu_platform=on".to_string()),
            "{args:#?}"
        );
        assert_virtio_behind_iommu(&args);
    }

    /// 노드가 그 기술을 못 하면 `confidential_unavailable`, 막는 칸은 차례대로 모두 알린다(옛 기록으로 켤 때도).
    #[test]
    fn confidential_vms_check_the_node_and_the_conflicts() {
        use orbivisor_types::cvm::CvmTech;
        let err = |spec: &VmRuntimeSpec, host: &HostProfile| {
            build_cmdline(spec, host, &paths()).unwrap_err()
        };
        let snp = cvm_spec(CvmTech::SevSnp);
        assert_eq!(
            err(&snp, &x86_host()),
            CmdlineError::ConfidentialUnavailable("SEV-SNP")
        );
        let mut tdx_only = cvm_host();
        tdx_only.confidential.snp = None;
        assert_eq!(
            err(&snp, &tdx_only),
            CmdlineError::ConfidentialUnavailable("SEV-SNP")
        );
        assert!(build_cmdline(&cvm_spec(CvmTech::Tdx), &tdx_only, &paths()).is_ok());
        let mut tcg = cvm_host();
        tcg.accel = Accel::Tcg;
        assert_eq!(
            err(&snp, &tcg),
            CmdlineError::ConfidentialUnavailable("SEV-SNP")
        );

        let mut bad = snp.clone();
        bad.secure_boot = true;
        bad.tpm = Some(orbivisor_types::runtime::RuntimeTpm {
            fresh: true,
            epoch: 0,
        });
        bad.gpus = vec![orbivisor_types::runtime::RuntimeGpu {
            source: orbivisor_types::runtime::GpuSource::Pci("0000:41:00.0".into()),
            functions: Vec::new(),
            display: false,
            bar_bytes: 0,
        }];
        let mut numa = shared_numa(vec![guest(&[0], 4096)]);
        numa.page = Some(PageKind::Size2M);
        numa.memory = Some(MemoryPolicy::Strict);
        bad.numa = Some(numa);
        bad.cpu.model = CpuModel::Max;
        bad.hotplug = hotplug_spec().hotplug;
        bad.cpu.max_vcpus = Some(8);
        assert_eq!(
            err(&bad, &cvm_host()),
            CmdlineError::ConfidentialConflicts(
                "secure_boot, tpm, gpus, hugepages, max_memory_mib, max_vcpus, cpu, numa_memory"
                    .into()
            )
        );
        // 포트만 있는 배치(디스크·NIC 핫플러그)는 막지 않는다.
        let mut ports = snp.clone();
        ports.hotplug = Some(HotplugLayout {
            max_memory_mib: 4096,
            plugged_mib: 0,
            vcpus: 4,
            ..hotplug_spec().hotplug.unwrap()
        });
        ports.disks.truncate(1);
        ports.nics.truncate(1);
        let args = build_cmdline(&ports, &cvm_host(), &paths()).unwrap();
        assert!(args.iter().any(|a| a.starts_with("pcie-root-port,id=hp0")));
        assert!(!args.iter().any(|a| a.contains("virtio-mem")));
    }
}
