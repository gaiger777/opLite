use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::cloud_init::CloudInitSeed;
use crate::cpu::ResolvedCpu;
use crate::numa::{CpuSet, HostPlacement, ResolvedNuma};
use crate::vm::{CpuSpec, DiskBus, Firmware, MacAddr, MachineType, NicModel, VmGuestOs, Wwn};

/// 하이퍼바이저 드라이버가 받는, 이름 참조가 모두 풀린 VM 정의.
/// Volume 이름은 파일 경로로, Network 이름은 백엔드로, MAC은 실제 값으로 바뀌어 있다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmRuntimeSpec {
    pub id: Uuid,
    pub name: String,
    pub cpu: CpuSpec,
    pub memory_mib: u32,
    pub firmware: Firmware,
    pub machine: MachineType,
    pub disks: Vec<RuntimeDisk>,
    pub nics: Vec<RuntimeNic>,
    /// 게스트 에이전트(QGA) 채널을 단다(`guest_agent`나 `ha.guest_watch`가 있는 VM, [`VmSpec::agent_channel`]).
    /// 장치가 바뀌므로 받는 쪽도 같은 값이어야 마이그레이션된다.
    ///
    /// [`VmSpec::agent_channel`]: crate::vm::VmSpec::agent_channel
    #[serde(default)]
    pub guest_agent: bool,
    /// 게스트 에이전트 채널에 Orbivisor 에이전트 포트(`io.orbivisor.agent.0`, 계획 96)도 단다. 장치가 바뀌므로 받는 쪽도
    /// 같은 값이어야 마이그레이션된다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_port: bool,
    /// 게스트 도구 CD 드라이브(`tools-dev`, 계획 96 §4.3)를 단다. 받는 쪽도 같은 값이어야 마이그레이션된다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tools_cd: bool,
    /// 도구 CD의 매체(노드의 `orbivisor-guest-tools-<판>.iso`). 없으면 빈 드라이브다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools_iso: Option<std::path::PathBuf>,
    /// 핫플러그 배치(계획 54). 없으면 옛 명령줄 그대로(vCPU 자리·virtio-mem·루트 포트 없음). 받는 쪽도 같은 값이어야
    /// 마이그레이션된다.
    #[serde(default)]
    pub hotplug: Option<HotplugLayout>,
    /// CD-ROM 드라이브(계획 57, 순번 = QEMU의 `cd{i}-dev`). 없으면(옛 정의) 드라이브가 없다.
    #[serde(default)]
    pub cdroms: Vec<RuntimeCdrom>,
    /// cloud-init NoCloud 씨앗(계획 57). 있으면 드라이버가 실행 디렉터리에 `cidata.iso`로 써서 읽기 전용 드라이브로
    /// 넣는다. 없으면(옛 정의) 씨앗 드라이브가 없다.
    #[serde(default)]
    pub cloud_init: Option<CloudInitSeed>,
    /// TPM 2.0(계획 59): 드라이버가 swtpm을 먼저 띄우고 명령줄 끝에 TPM 장치를 단다. 없으면(옛 정의) TPM이 없고
    /// 명령줄은 계획 58과 같다.
    #[serde(default)]
    pub tpm: Option<RuntimeTpm>,
    /// 암호화 VM의 vTPM 상태 키(계획 103 §6 — VM의 TPM DEK, swtpm `--key`). 직렬화하지 않는다.
    #[serde(skip)]
    pub tpm_key: Option<crate::disk_key::Dek>,
    /// Secure Boot 펌웨어(계획 59, UEFI만): secure-boot 펌웨어와 MS 키 vars 템플릿, x86_64는 SMM과 secure pflash.
    #[serde(default)]
    pub secure_boot: bool,
    /// 시점을 찍는 동작(디스크 스냅샷·백업·복제 회차)에서 게스트 파일 시스템을 얼린다(계획 59, `guest_agent.freeze_fs`).
    #[serde(default)]
    pub freeze_fs: bool,
    /// VM의 펌웨어 초기화 회차(`VmStatus.firmware_epoch`, 리뷰 1 I1). TPM이 없는 UEFI VM도 노드의 `firmware.epoch`와
    /// 다르면 그 노드의 UEFI 변수를 지우고 템플릿에서 새로 만든다. TPM VM은 `RuntimeTpm.epoch`와 같다.
    #[serde(default)]
    pub firmware_epoch: u32,
    /// 이 노드의 회차가 `firmware_epoch`와 달라 펌웨어 파일을 지울 때 TPM 상태는 남긴다(리뷰 2): 이 노드가 `tpm_node`이거나
    /// 이 노드의 파일 해시가 VM의 `tpm_sha256`과 같다(지금 것이다). TPM이 없는 UEFI VM도 같다(TPM을 끈 동안 유일한
    /// 지금 상태일 수 있다).
    #[serde(default)]
    pub keep_tpm: bool,
    /// 켤 때 해석한 CPU(계획 63, `RunningHardware.cpu_resolved`). 명령줄의 `-cpu`가 이것이다. 없으면(계획 63 전 기록,
    /// 클러스터 업그레이드 중) `cpu.model`을 이 노드의 가속기로 펴되 기준·숨김 목록 없이 켠다(`host`·`max`는 지금과 같다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_resolved: Option<ResolvedCpu>,
    /// 켤 때 정한 게스트 NUMA 모양(계획 64, `RunningHardware.numa`). 있으면 명령줄에 노드마다 메모리 백엔드와 `-numa`를
    /// 둔다. 없으면 지금 명령줄 그대로다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub numa: Option<ResolvedNuma>,
    /// 이 노드의 배치(계획 64, `RunningHardware.host_placement`): 메모리 백엔드의 `host-nodes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_placement: Option<HostPlacement>,
    /// 스레드 고정(계획 64). 있으면 드라이버가 스코프 `AllowedCPUs`·자식 친화·vCPU 스레드 친화를 건다. 없으면 걸지
    /// 않는다(`host_resources`가 없는 노드의 묶지 않는 VM — 지금 그대로).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinning: Option<RuntimePinning>,
    /// virtio-scsi 디스크 컨트롤러(`vscsi0`, 계획 88)를 둔다. scsi 디스크가 있으면 이것과 상관없이 둔다. 거짓이면 쓰지 않아
    /// 옛 정의와 바이트까지 같다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scsi_controller: bool,
    /// 게스트 OS([`crate::vm::VmSpec::guest_os`]). `virt`의 Windows는 화면 `ramfb`·USB CD-ROM이다. 없으면 쓰지 않아 옛
    /// 정의와 바이트까지 같다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guest_os: Option<VmGuestOs>,
    /// 붙일 GPU(계획 94-4, 노드 할당기가 고르고 만든 것). 비면 쓰지 않아 옛 정의·명령줄과 바이트까지 같다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gpus: Vec<RuntimeGpu>,
    /// 공유 폴더(계획 194). 있으면 드라이버가 QEMU보다 먼저 `virtiofsd`를 띄우고 게스트 메모리를 나눠 볼 수 있게 켠다. 받는 쪽도 같은
    /// 값이어야 마이그레이션된다. 비면 쓰지 않아 옛 정의·명령줄과 바이트까지 같다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shares: Vec<crate::share::RuntimeShare>,
    /// 빈 메모리 돌려주기 장치(`virtio-balloon-pci,free-page-reporting=on`, 계획 99 §4)를 단다. 받는 쪽도 같은 값이어야
    /// 마이그레이션된다. 거짓이면 쓰지 않아 옛 정의·명령줄과 바이트까지 같다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub free_page_reporting: bool,
    /// 노드가 크기를 바꾸는 벌룬(계획 188): 같은 장치에 `deflate-on-oom=on`을 더한다(게스트가 모자라면 스스로 되가져간다).
    /// 게스트가 보는 기능이라 받는 쪽도 같은 값이어야 한다. 거짓이면 쓰지 않아 옛 정의·명령줄과 바이트까지 같다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub balloon: bool,
    /// 강화 VM(계획 104 §5): 노드가 KSM을 켰어도 `mem-merge=off`(다른 VM과 같은 페이지를 나누지 않음). 메모리 합치기는 장치가
    /// 아니라 받는 쪽과 달라도 마이그레이션된다. 거짓이면 쓰지 않아 옛 정의와 바이트까지 같다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hardened: bool,
    /// 기밀 VM(계획 106 §4): 기술과 VM을 가리키는 값(reconciler가 VM id로 채움). 드라이버가 기밀 VM 명령줄(`-bios`·memfd·
    /// `sev-snp-guest`/`tdx-guest`)로 켠다. 없으면 쓰지 않아 옛 정의·명령줄과 바이트까지 같다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidential: Option<crate::cvm::RuntimeCvm>,
    /// 시스템 컨테이너(계획 175). 없으면 VM이고 쓰지 않아 옛 정의와 바이트까지 같다. UID 범위는 여기 두지 않는다:
    /// 켜는 노드의 드라이버가 고른다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<crate::container::ContainerSpec>,
    /// 무중단 이중화(계획 177): FT용 QEMU로 켜고 vhost를 쓰지 않는다. 없으면 쓰지 않아 옛 정의와 바이트까지 같다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ft: Option<crate::ft::VmFt>,
    /// 부하 분산 프록시(계획 178-2): 디스크 없이 도우미 이미지의 `proxy.img`로 켠다. 없으면 쓰지 않아 옛 정의와 바이트까지 같다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appliance: Option<crate::lb_proxy::VmAppliance>,
}

impl VmRuntimeSpec {
    /// 강한 격리 컨테이너(계획 176)와 프록시(계획 178-2): 펌웨어 없이 이미지의 커널로 바로 켠다.
    pub fn kernel_boot(&self) -> bool {
        self.appliance.is_some() || self.container.is_some_and(|c| !c.isolation.is_shared())
    }

    /// 노드의 커널을 함께 쓰는 컨테이너
    pub fn shares_kernel(&self) -> bool {
        self.container.is_some() && !self.kernel_boot()
    }
}

/// QEMU에 붙일 GPU 하나(`vfio-pci`, 계획 94-4)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeGpu {
    pub source: GpuSource,
    /// 같은 slot의 다른 함수(오디오 `.1` 따위) — passthrough만, 같은 루트 포트에 함수로 붙인다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub functions: Vec<String>,
    /// 이 GPU가 주 화면이다(흉내 화면을 빼고 BIOS면 `x-vga=on`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub display: bool,
    /// 장치의 64비트 BAR 합(바이트, sysfs `resource`). q35의 `pci-hole64-size`를 정한다. 모르면 0.
    #[serde(default)]
    pub bar_bytes: u64,
}

/// GPU를 QEMU에 넘기는 길
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuSource {
    /// PCI 장치(`vfio-pci,host=`) — passthrough GPU나 벤더 VFIO vGPU의 VF
    Pci(String),
    /// mdev vGPU(`vfio-pci,sysfsdev=/sys/bus/mdev/devices/<uuid>`)
    Mdev(Uuid),
}

/// QEMU 스레드를 둘 호스트 CPU(계획 64 §10). 작업자·받는 쪽이 이 노드의 세 집합과 배치로 셈해 드라이버에 준다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimePinning {
    /// vCPU가 아닌 스레드(에뮬레이터·일꾼·vhost)와 swtpm의 CPU: 전용 VM의 `isolate` 에뮬레이터 pCPU, 아니면 공유 집합
    pub emulator: CpuSet,
    /// vCPU 자리(소켓 순, 핫플러그 상한까지)마다 CPU. 비면 vCPU도 `emulator`에서 돈다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vcpus: Vec<CpuSet>,
    /// 소켓마다 vCPU 자리 수(QMP의 `socket-id`·`core-id`를 자리로 바꾼다)
    pub slots_per_socket: u32,
    /// 스코프의 `AllowedCPUs`(cgroup v2 cpuset이 있을 때만). 없으면 걸지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<CpuSet>,
}

impl RuntimePinning {
    /// vCPU 자리 `slot`의 CPU(자리별 고정이 없으면 에뮬레이터 집합)
    pub fn vcpu(&self, slot: usize) -> &CpuSet {
        self.vcpus.get(slot).unwrap_or(&self.emulator)
    }

    /// 이 VM의 스레드가 쓰는 모든 CPU
    pub fn all(&self) -> CpuSet {
        self.vcpus
            .iter()
            .fold(self.emulator.clone(), |acc, s| acc.union(s))
    }
}

/// 켤 때의 TPM 상태 규칙(계획 59)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeTpm {
    /// 이 노드에 TPM 상태 파일이 없으면 새로 만든다(`swtpm_setup`, EK와 인증서). 거짓인데 파일이 없으면 몰래 새로
    /// 만들지 않고 실패한다. 있는 파일은 늘 그대로 쓴다.
    pub fresh: bool,
    /// VM의 펌웨어 초기화 회차(`VmStatus.firmware_epoch`). 노드의 `firmware.epoch`(없으면 0)와 다르면 그 노드의
    /// UEFI 변수·TPM은 초기화 전의 것이라 지우고 새로 만든다.
    pub epoch: u32,
}

/// 이름이 풀린 CD-ROM 드라이브
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeCdrom {
    /// 넣은 매체. 없으면 빈 드라이브다.
    pub medium: Option<RuntimeMedium>,
    /// QEMU `bootindex`(실제 부팅 순서 `effective_boot`로 채운 값)
    pub boot_order: Option<u8>,
}

/// CD-ROM 매체(ISO 볼륨). 파일 풀에만 있으므로 경로뿐이고 늘 읽기 전용으로 연다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeMedium {
    pub path: PathBuf,
}

/// 핫플러그 배치가 켤 때 두는 빈 PCIe 루트 포트 수
pub const HOTPLUG_PORTS: u8 = 8;

/// 실행 중 붙인 scsi 디스크(계획 88)의 `disk_ports` 자리: 루트 포트를 쓰지 않는다(LUN은 디스크의 QEMU 번호).
pub const NO_PORT: u8 = u8::MAX;

/// 핫플러그 배치(계획 54): 켤 때 둔 vCPU 자리·virtio-mem·빈 루트 포트와 지금 그 안에서 바뀐 것. 마이그레이션 대상은
/// 같은 배치로 켠다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HotplugLayout {
    /// 지금 켜진 vCPU 수(켤 때 수 이상, 상한 이하)
    pub vcpus: u16,
    /// 메모리 상한(MiB). 켤 때 `memory_mib`와 같으면 virtio-mem 장치가 없다.
    pub max_memory_mib: u32,
    /// virtio-mem에 꽂은 크기(`requested-size`, MiB)
    pub plugged_mib: u32,
    /// 빈 루트 포트 수(`hp0`부터)
    pub ports: u8,
    /// 켤 때 단 디스크 수. 이 뒤의 디스크는 실행 중 붙인 것이다.
    pub boot_disks: u8,
    /// 켤 때 단 NIC 수. 이 뒤의 NIC는 실행 중 붙인 것이다.
    pub boot_nics: u8,
    /// 실행 중 붙인 디스크(순번 `boot_disks`부터)마다 그 루트 포트. scsi 디스크는 루트 포트를 쓰지 않아 255(`NO_PORT`)다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub disk_ports: Vec<u8>,
    /// 실행 중 붙인 NIC(순번 `boot_nics`부터)마다 그 루트 포트
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub nic_ports: Vec<u8>,
    /// 켤 때 virtio-scsi 디스크 컨트롤러(`vscsi0`)를 두었다(계획 88). 실행 중 scsi 디스크는 이것이 있어야 붙이고, 마이그레이션
    /// 대상도 같은 컨트롤러로 켠다. 거짓이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub scsi_controller: bool,
    /// 기록의 디스크(순번)마다 QEMU 번호(`disk{n}`·`disk{n}-dev`, scsi LUN — 계획 88). 실행 중 가운데 디스크를 떼면 뒤 디스크의
    /// 번호가 그대로라 순번과 달라진다. 늘 커지는 차례이고 비면 순번 그대로다(가운데를 뗀 적이 없다).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub disk_slots: Vec<u16>,
}

impl HotplugLayout {
    /// 쓰지 않는 루트 포트 하나(잠깐 붙이는 장치 — 가장 큰 번호라 핫플러그가 고르는 것과 겹치지 않는다)
    pub fn spare_port(&self) -> Option<u8> {
        let used = |p: &u8| self.disk_ports.contains(p) || self.nic_ports.contains(p);
        (0..self.ports).rev().find(|p| !used(p))
    }

    /// 기록의 `i`번째 디스크의 QEMU 번호
    pub fn disk_slot(&self, i: usize) -> usize {
        self.disk_slots.get(i).map_or(i, |&n| usize::from(n))
    }

    /// 디스크가 `disks`개일 때 끝에 붙일 디스크의 QEMU 번호(마지막 번호 다음)
    pub fn next_disk_slot(&self, disks: usize) -> usize {
        self.disk_slots
            .last()
            .map_or(disks, |&n| usize::from(n) + 1)
    }

    /// 끝에 붙인 디스크(QEMU 번호 `slot`)를 적는다. 디스크는 이미 `disks`개(붙인 것 포함)다.
    pub fn push_disk_slot(&mut self, disks: usize, slot: usize) {
        if !self.disk_slots.is_empty() || slot + 1 != disks {
            if self.disk_slots.is_empty() {
                self.disk_slots = (0..disks.saturating_sub(1)).map(slot_number).collect();
            }
            self.disk_slots.push(slot_number(slot));
        }
    }

    /// 기록의 `i`번째 디스크(전부 `disks`개)를 뗀 것을 적는다: 켤 때 단 디스크면 `boot_disks`를, 실행 중 붙인 것이면 그
    /// 포트 자리를 줄이고, 뒤 디스크의 QEMU 번호는 그대로 둔다(번호가 다시 순번과 같아지면 표를 비운다).
    pub fn remove_disk(&mut self, disks: usize, i: usize) {
        let boot = usize::from(self.boot_disks);
        if i < boot {
            self.boot_disks -= 1;
        } else if i - boot < self.disk_ports.len() {
            self.disk_ports.remove(i - boot);
        }
        if self.disk_slots.is_empty() {
            self.disk_slots = (0..disks).map(slot_number).collect();
        }
        if i < self.disk_slots.len() {
            self.disk_slots.remove(i);
        }
        if self
            .disk_slots
            .iter()
            .enumerate()
            .all(|(i, &n)| usize::from(n) == i)
        {
            self.disk_slots.clear();
        }
    }
}

fn slot_number(n: usize) -> u16 {
    u16::try_from(n).unwrap_or(u16::MAX)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeDisk {
    /// 파일·블록 디스크의 경로. RBD 디스크는 비어 있고 `rbd`를 쓴다.
    pub path: PathBuf,
    /// 디스크 소스가 파일인지, 블록 장치인지, RBD 이미지인지
    #[serde(default)]
    pub kind: DiskKind,
    /// RBD 디스크(`kind`가 `rbd`)의 이미지
    #[serde(default)]
    pub rbd: Option<RbdTarget>,
    pub format: ImageFormat,
    pub bus: DiskBus,
    pub boot_order: Option<u8>,
    /// 게스트가 보는 serial(계획 88). 없으면 달지 않고 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial: Option<String>,
    /// 게스트가 보는 WWN(계획 88, scsi 디스크만). 없으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wwn: Option<Wwn>,
    /// 읽기 전용으로 붙인다(계획 88). 거짓이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    /// 게스트 TRIM을 저장소까지 내린다(형식·파일 노드의 `discard=unmap`, 계획 91 §8.2 — 공유 LVM 디스크). 거짓이면 쓰지
    /// 않는다(다른 풀의 디스크는 계획 91 전과 같다).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub discard: bool,
    /// 여러 VM이 함께 쓰는 공유 디스크(계획 121): 장치 `share-rw=on`, 호스트 캐시 없이(`cache.direct=on`), SELinux는 범주 없는
    /// 라벨. 거짓이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
    /// 암호화 볼륨의 LUKS 문구(계획 103 §5 — 이 노드가 KEK로 푼 것). 직렬화하지 않는다.
    #[serde(skip)]
    pub secrets: DiskSecrets,
}

/// 디스크 하나의 LUKS 문구들(계획 103 §5). 평문 디스크는 비어 있다.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DiskSecrets {
    /// 디스크 볼륨 자신(있으면 암호화 볼륨)
    pub image: Option<crate::disk_key::DiskSecret>,
    /// qcow2 backing 사슬의 층마다(위에서부터 — 연결 복제의 기반 볼륨). 층마다 그 볼륨의 문구, 평문 층은 None.
    pub backing: Vec<Option<crate::disk_key::DiskSecret>>,
}

impl DiskSecrets {
    /// 사슬 어느 층이든 암호화되어 있다.
    pub fn any(&self) -> bool {
        self.image.is_some() || self.backing.iter().any(Option::is_some)
    }
}

/// 디스크 소스의 종류. QEMU에 `driver=file`, `driver=host_device` 또는 `driver=rbd`로 넘긴다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum DiskKind {
    /// 이미지 파일(dir, nfs 풀)
    #[default]
    File,
    /// 블록 장치(LVM LV 등)
    Block,
    /// Ceph RBD 이미지(rbd 풀). QEMU가 네트워크로 직접 연다.
    Rbd,
}

/// QEMU가 여는 RBD 이미지. 값은 풀을 만들 때 검증된 Ceph 이름과 conf 경로다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RbdTarget {
    pub pool: String,
    pub namespace: Option<String>,
    /// 이미지 이름(`opl-{id}`)
    pub image: String,
    /// Ceph 클라이언트 id(`client.` 없이)
    pub user: String,
    /// ceph.conf 경로. 없으면 Ceph 기본.
    pub conf: Option<String>,
}

/// 라이브 복원(계획 68 §11.2) 중인 디스크 하나의 배선: 게스트는 오버레이(`disk{i}-lr`, 게스트가 쓴 블록만)를 보고, 오버레이의
/// backing(`disk{i}-lrsrc`)은 백업이다. 대상 볼륨(`disk{i}`)은 장치에 붙지 않고 mirror가 채운 뒤 갈아탄다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveRestoreDisk {
    pub source: LiveRestoreSource,
    /// 오버레이 qcow2(헤더에 backing 없음 — backing은 명령줄에서만)
    pub overlay: PathBuf,
    /// 이 디스크는 이미 대상으로 갈아탔다(리뷰 1 I3): 다른 디스크의 갈아타기가 실패해 다시 옮기는 동안 QEMU가 다시 떠도 이
    /// 디스크는 대상(`disk{i}`)에 붙는다 — 갈아탄 뒤 게스트가 대상에만 쓴 것이 있다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pivoted: bool,
}

/// 라이브 복원이 읽는 백업
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LiveRestoreSource {
    /// 저장소 백업: `backup-serve` 헬퍼의 유닉스 소켓 NBD 내보내기(헬퍼가 죽으면 QEMU가 다시 붙는다)
    Nbd { socket: PathBuf, export: String },
    /// 옛 풀 백업(§11.5): qcow2 파일 체인(자식부터, 마지막이 전체 백업). backing은 헤더를 따르지 않고 명시한다.
    Qcow2 { chain: Vec<PathBuf> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ImageFormat {
    Qcow2,
    Raw,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeNic {
    pub mac: MacAddr,
    pub model: NicModel,
    pub backend: NicBackend,
    /// 큐 수(계획 139-1, 스펙 `queues` — 없으면 1). 1이면 쓰지 않아 옛 정의와 바이트까지 같다.
    #[serde(default = "one_queue", skip_serializing_if = "is_one_queue")]
    pub queues: u8,
}

fn one_queue() -> u8 {
    1
}

fn is_one_queue(q: &u8) -> bool {
    *q == 1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum NicBackend {
    /// QEMU user-mode NAT
    User,
    /// 드라이버가 만들어 브리지에 붙이는 tap 장치
    Tap {
        ifname: String,
        bridge: String,
        vlan: Option<u16>,
        /// VXLAN·SDN 네트워크의 MTU. virtio NIC에 `host_mtu`로 알린다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mtu: Option<u16>,
        /// SDN(OVN) 네트워크의 논리 포트 이름(계획 65, [`crate::sdn::port_name`]). 있으면 `bridge`는 OVS 통합 브리지
        /// `br-int`이고, 드라이버가 tap을 OVS 포트로 붙여 `external_ids:iface-id`를 이 이름으로 둔다. 없으면 Linux 브리지 tap
        /// 그대로다(옛 정의는 바이트까지 같다).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ovn_port: Option<String>,
        /// 단순 NIC의 속도 제한(계획 67 §8.2 — 드라이버가 tap의 tc로 건다). SDN NIC는 늘 None이다(OVN `QoS` 행이 한다).
        /// 없으면 옛 정의와 바이트까지 같다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        qos: Option<crate::qos::NicQos>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_kind_defaults_to_file() {
        // kind가 없는 옛 정의(이전 opld가 남긴 것)는 파일 디스크다.
        let disk: RuntimeDisk = serde_json::from_value(serde_json::json!({
            "path": "/pools/a.qcow2", "format": "qcow2", "bus": "virtio-blk", "boot_order": null
        }))
        .unwrap();
        assert_eq!(disk.kind, DiskKind::File);
        let block = RuntimeDisk {
            path: "/dev/vg0/opl-a".into(),
            kind: DiskKind::Block,
            ..disk
        };
        let json = serde_json::to_value(&block).unwrap();
        assert_eq!(json["kind"], "block");
        assert_eq!(json.get("discard"), None);
        assert_eq!(serde_json::from_value::<RuntimeDisk>(json).unwrap(), block);
        // 계획 91-2: 공유 LVM 디스크만 TRIM을 내린다. 거짓은 쓰지 않아 옛 모양 그대로다.
        let trim = RuntimeDisk {
            discard: true,
            ..block
        };
        let json = serde_json::to_value(&trim).unwrap();
        assert_eq!(json["discard"], true);
        assert_eq!(serde_json::from_value::<RuntimeDisk>(json).unwrap(), trim);
    }

    /// 계획 139-1: 큐 하나인 런타임 NIC는 옛 정의와 바이트까지 같고, 큐 칸이 없는 옛 정의는 큐 하나다.
    #[test]
    fn nic_queues_default_to_one() {
        let nic: RuntimeNic = serde_json::from_value(serde_json::json!({
            "mac": "52:54:00:12:34:56", "model": "virtio", "backend": { "kind": "user" }
        }))
        .unwrap();
        assert_eq!(nic.queues, 1);
        assert!(serde_json::to_value(&nic).unwrap().get("queues").is_none());
        let mq = RuntimeNic { queues: 4, ..nic };
        let json = serde_json::to_value(&mq).unwrap();
        assert_eq!(json["queues"], 4);
        assert_eq!(serde_json::from_value::<RuntimeNic>(json).unwrap(), mq);
    }

    #[test]
    fn rbd_disk_round_trips() {
        // rbd가 없는 옛 정의는 RBD 이미지가 없다.
        let disk: RuntimeDisk = serde_json::from_value(serde_json::json!({
            "path": "/dev/vg0/opl-a", "kind": "block", "format": "raw", "bus": "virtio-blk",
            "boot_order": null
        }))
        .unwrap();
        assert_eq!(disk.rbd, None);
        let rbd = RuntimeDisk {
            path: PathBuf::new(),
            kind: DiskKind::Rbd,
            rbd: Some(RbdTarget {
                pool: "rbd".into(),
                namespace: Some("opl".into()),
                image: "opl-a".into(),
                user: "admin".into(),
                conf: None,
            }),
            ..disk
        };
        let json = serde_json::to_value(&rbd).unwrap();
        assert_eq!(json["kind"], "rbd");
        assert_eq!(json["rbd"]["image"], "opl-a");
        assert_eq!(serde_json::from_value::<RuntimeDisk>(json).unwrap(), rbd);
    }

    #[test]
    fn hotplug_layout_defaults_to_none() {
        // hotplug이 없는 옛 정의(계획 54 전 opld가 남긴 것)는 배치가 없다.
        let old = serde_json::json!({
            "id": uuid::Uuid::nil(), "name": "a", "cpu": { "cores": 1 }, "memory_mib": 256,
            "firmware": "uefi", "machine": "virt", "disks": [], "nics": []
        });
        let spec: VmRuntimeSpec = serde_json::from_value(old).unwrap();
        assert_eq!(spec.hotplug, None);
        assert!(spec.cdroms.is_empty());
        let layout = HotplugLayout {
            disk_slots: Vec::new(),
            scsi_controller: false,
            vcpus: 2,
            max_memory_mib: 4096,
            plugged_mib: 0,
            ports: HOTPLUG_PORTS,
            boot_disks: 1,
            boot_nics: 0,
            disk_ports: vec![],
            nic_ports: vec![],
        };
        let spec = VmRuntimeSpec {
            hotplug: Some(layout.clone()),
            ..spec
        };
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(json["hotplug"]["ports"], 8);
        assert_eq!(
            serde_json::from_value::<VmRuntimeSpec>(json)
                .unwrap()
                .hotplug,
            Some(layout)
        );
    }

    #[test]
    fn tap_mtu_is_optional() {
        // mtu가 없는 옛 정의(브리지 네트워크)는 None이고, 다시 쓰면 그대로다.
        let old = serde_json::json!({
            "kind": "tap", "ifname": "op0123456789n0", "bridge": "vmbr0", "vlan": null
        });
        let tap: NicBackend = serde_json::from_value(old.clone()).unwrap();
        assert!(matches!(tap, NicBackend::Tap { mtu: None, .. }));
        assert_eq!(serde_json::to_value(&tap).unwrap(), old);
        let vxlan = NicBackend::Tap {
            ifname: "op0123456789n0".into(),
            bridge: "oplv1000".into(),
            vlan: None,
            mtu: Some(1450),
            ovn_port: None,
            qos: None,
        };
        let json = serde_json::to_value(&vxlan).unwrap();
        assert_eq!(json["mtu"], 1450);
        assert_eq!(serde_json::from_value::<NicBackend>(json).unwrap(), vxlan);
    }

    #[test]
    fn runtime_nic_ovn_port_is_optional() {
        // 계획 65 전의 정의(브리지·VXLAN tap, user)는 ovn_port 없이 읽히고 다시 쓰면 바이트까지 같다.
        for old in [
            r#"{"mac":"52:54:00:12:34:56","model":"virtio","backend":{"kind":"tap","ifname":"op0123456789n0","bridge":"vmbr0","vlan":10}}"#,
            r#"{"mac":"52:54:00:12:34:56","model":"virtio","backend":{"kind":"tap","ifname":"op0123456789n0","bridge":"oplv1000","vlan":null,"mtu":1450}}"#,
            r#"{"mac":"52:54:00:12:34:56","model":"e1000e","backend":{"kind":"user"}}"#,
        ] {
            let nic: RuntimeNic = serde_json::from_str(old).unwrap();
            assert!(
                !matches!(
                    nic.backend,
                    NicBackend::Tap {
                        ovn_port: Some(_),
                        ..
                    }
                ),
                "{old}"
            );
            assert_eq!(serde_json::to_string(&nic).unwrap(), old);
        }
        let sdn = RuntimeNic {
            mac: "52:54:00:12:34:56".parse().unwrap(),
            model: NicModel::Virtio,
            queues: 1,
            backend: NicBackend::Tap {
                ifname: "op0123456789n0".into(),
                bridge: "br-int".into(),
                vlan: None,
                mtu: Some(1442),
                ovn_port: Some("opl-x-525400123456".into()),
                qos: None,
            },
        };
        let json = serde_json::to_value(&sdn).unwrap();
        assert_eq!(json["backend"]["ovn_port"], "opl-x-525400123456");
        assert_eq!(serde_json::from_value::<RuntimeNic>(json).unwrap(), sdn);
    }

    #[test]
    fn cdroms_and_seed_round_trip() {
        let old = serde_json::json!({
            "id": uuid::Uuid::nil(), "name": "a", "cpu": { "cores": 1 }, "memory_mib": 256,
            "firmware": "uefi", "machine": "virt", "disks": [], "nics": []
        });
        let spec: VmRuntimeSpec = serde_json::from_value(old).unwrap();
        assert_eq!(spec.cloud_init, None);
        let spec = VmRuntimeSpec {
            cloud_init: Some(CloudInitSeed {
                instance_id: "iid-1".into(),
                meta_data: "{}".into(),
                user_data: "#cloud-config\n{}".into(),
                vendor_data: None,
                network_config: Some("{}".into()),
            }),
            cdroms: vec![
                RuntimeCdrom {
                    medium: Some(RuntimeMedium {
                        path: "/pools/iso/a.raw".into(),
                    }),
                    boot_order: Some(2),
                },
                RuntimeCdrom {
                    medium: None,
                    boot_order: None,
                },
            ],
            ..spec
        };
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(json["cdroms"][0]["medium"]["path"], "/pools/iso/a.raw");
        assert_eq!(json["cdroms"][1]["medium"], serde_json::Value::Null);
        assert_eq!(json["cloud_init"]["instance_id"], "iid-1");
        assert_eq!(serde_json::from_value::<VmRuntimeSpec>(json).unwrap(), spec);
    }
}
