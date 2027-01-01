use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::backup_job::JobSchedule;
use crate::cloud_init::{CloudInit, CloudInitError};
use crate::cpu::{CpuError, CpuFlag, ResolvedCpu, validate_flags};
use crate::numa::{
    CpuPolicy, EmulatorPolicy, HostPlacement, NumaError, NumaSpec, PageSize, ResolvedNuma,
    ThreadPolicy,
};
use crate::replication::{
    MAX_REPLICATION_TARGETS, ReplicaRecovery, ReplicaStatus, ReplicationTarget, parse_interval,
};
use crate::resource::{Kind, Resource, ResourceSpec};
use crate::runtime::{HotplugLayout, ImageFormat};

pub type Vm = Resource<VmSpec, VmStatus>;

pub const MIN_MEMORY_MIB: u32 = 64;

/// `cpu.max_vcpus`의 최댓값
pub const MAX_VCPUS: u16 = 256;

/// 메모리 상한이 있는 VM의 `memory_mib`·`max_memory_mib` 단위(MiB). virtio-mem 블록(2 MiB)과 리눅스 메모리
/// 블록(128 MiB)에 맞는다.
pub const MEMORY_HOTPLUG_ALIGN_MIB: u32 = 128;

/// `max_memory_mib`의 최댓값(512 GiB). 호스트 CPU의 물리 주소 폭을 넘는 `maxmem`은 QEMU가 켜지 않는다.
pub const MAX_HOTPLUG_MEMORY_MIB: u32 = 512 * 1024;

/// VM의 원하는 상태.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct VmSpec {
    pub cpu: CpuSpec,
    pub memory_mib: u32,
    /// 메모리 핫플러그 상한(MiB, 계획 54). 없으면 `memory_mib`와 같다(핫플러그 꺼짐). 없으면 쓰지 않아 옛 노드도
    /// VM을 푼다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub max_memory_mib: Option<u32>,
    #[serde(default)]
    pub firmware: Firmware,
    pub machine: MachineType,
    #[serde(default)]
    pub disks: Vec<DiskSpec>,
    #[serde(default)]
    pub nics: Vec<NicSpec>,
    #[serde(default)]
    pub power: PowerState,
    #[serde(default)]
    pub restart: RestartPolicy,
    /// 배치된 노드의 id. None이면 시작할 때 스케줄러가 고른다.
    #[serde(default)]
    pub node: Option<Uuid>,
    /// 예약 스냅샷. None이면 예약하지 않는다.
    #[serde(default)]
    pub snapshot_schedule: Option<SnapshotSchedule>,
    /// HA VM: 노드가 펜싱되면 다른 노드에서 켠다. HA 가능 노드(펜싱이 켜진 노드)에서만 돈다.
    /// JSON은 옛 bool(`false` = 없음, `true` = 기본 정책)이나 정책 객체다.
    #[serde(default, with = "ha_compat")]
    #[cfg_attr(feature = "openapi", schema(value_type = HaSetting))]
    pub ha: Option<VmHa>,
    /// 최적 배치 옵션(계획 53). 없으면 쓰지 않아 옛 노드도 VM을 푼다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub placement: Option<VmPlacement>,
    /// 로컬 디스크 복제 대상(계획 55, 셋까지). 노드 로컬 풀의 디스크를 이 노드들에 주기적으로 복제한다. 비면 쓰지
    /// 않아 옛 노드도 VM을 푼다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub replication: Vec<ReplicationTarget>,
    /// CD-ROM 드라이브(계획 57, 넷까지, 순번 = 드라이브 번호). 비면 쓰지 않아 옛 노드도 VM을 푼다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub cdroms: Vec<CdromSpec>,
    /// cloud-init NoCloud 씨앗(계획 57). 없으면 쓰지 않아 옛 노드도 VM을 푼다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub cloud_init: Option<CloudInit>,
    /// 템플릿(계획 58): 켤 수 없고 디스크를 바꿀 수 없는 원본. 배포(복제)와 연결 복제의 기반이 된다. 거짓이면 쓰지
    /// 않아 옛 노드도 VM을 푼다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub template: bool,
    /// TPM 2.0(계획 59): VM마다 swtpm 하나를 띄워 단다(q35 `tpm-crb`, virt `tpm-tis-device`). UEFI VM만 쓸 수 있다.
    /// 상태는 노드 로컬 파일이고 `firmware_node`를 따라다닌다. 거짓이면 쓰지 않아 옛 노드도 VM을 푼다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub tpm: bool,
    /// Secure Boot(계획 59): Microsoft 키를 등록한 UEFI 변수로 켜는 secure-boot 펌웨어(x86_64는 SMM). UEFI VM만 쓸 수
    /// 있다. 거짓이면 쓰지 않아 옛 노드도 VM을 푼다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub secure_boot: bool,
    /// 게스트 에이전트(계획 59): 채널을 달고 게스트 정보·에이전트 종료·fs-freeze에 쓴다. 없으면 쓰지 않아 옛 노드도
    /// VM을 푼다(`ha.guest_watch`가 있으면 채널은 그대로 단다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub guest_agent: Option<GuestAgentSpec>,
    /// 든 VM 폴더(계획 62, `Folder` id). 없으면 VM 트리의 루트이고 쓰지 않아 옛 노드도 VM을 푼다. 템플릿도 같은
    /// 트리에 산다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub folder: Option<Uuid>,
    /// 게스트 vNUMA(계획 64). 없으면 전용·hugepages VM은 `auto`, 그 밖은 vNUMA 없음(지금 그대로)이고 쓰지 않아 옛
    /// 노드도 VM을 푼다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub numa: Option<NumaSpec>,
    /// 게스트 메모리를 hugepages로(계획 64, `2M`·`1G`·`any`). 없으면 보통 페이지이고 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub hugepages: Option<PageSize>,
    /// scsi 디스크가 없어도 virtio-scsi 컨트롤러를 켤 때 둔다(계획 88): 켠 뒤 scsi 디스크를 실행 중에 붙이려면 필요하다. scsi
    /// 디스크가 있으면 늘 둔다. 실행 중에 바꾸면 다음 재시작 때 적용한다. 거짓이면 쓰지 않아 옛 노드도 VM을 푼다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub scsi_controller: bool,
    /// 게스트 OS(Windows on Arm). `windows`인 `virt` VM은 Windows ARM64가 드라이버 없이 쓰는 장치로 켠다: 화면은
    /// `virtio-gpu` 대신 `ramfb`, CD-ROM·cloud-init 씨앗은 virtio-scsi 대신 USB 저장 장치(`usb-bot`). `q35`에서는
    /// 명령줄이 그대로다. 실행 중에는 바꿀 수 없다. 없으면 쓰지 않아 옛 노드도 VM을 푼다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub guest_os: Option<VmGuestOs>,
    /// GPU 청구(계획 94 §6.1 — 풀·프로필·개수·수동 장치). 비면 쓰지 않아 옛 노드도 VM을 푼다(넣기는 기능 `gpu` 뒤).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub gpus: Vec<crate::gpu::GpuRequest>,
    /// GPU VM을 라이브로 옮길 수 없을 때의 정책(계획 94 §9 — `block`·`restart`·`stop`). 없으면 클러스터 설정, 그것도 없으면
    /// `block`이고 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub gpu_policy: Option<crate::gpu::GpuMovePolicy>,
    /// passthrough GPU 지표를 게스트 에이전트(`nvidia-smi`)로 읽기(계획 94 §10.1). 거짓이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub gpu_guest_metrics: bool,
    /// 보장 메모리(MiB, 계획 188): 노드의 메모리가 모자라도 이만큼은 되찾지 않는다. 없으면 메모리의 50 %이고 쓰지 않아 옛 노드도
    /// VM을 푼다(넣기는 기능 `memory-reclaim` 뒤).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub memory_guarantee_mib: Option<u32>,
    /// 붙일 USB 장치(계획 187, 2개까지 — 순서가 자리다). 장치가 다른 노드에 꽂혀 있어도 되고, 없어도 VM은 켜진다. 비면 쓰지 않아
    /// 옛 노드도 VM을 푼다(넣기는 기능 `usb-redirect` 뒤).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub usb: Vec<crate::usb::VmUsb>,
    /// 붙인 공유 폴더(계획 194, 4개까지). 켜진 VM에서 바꾸면 껐다 켤 때 적용된다. 비면 쓰지 않아 옛 노드도 VM을 푼다(넣기는 기능
    /// `shared-folders` 뒤).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub shares: Vec<crate::share::VmShare>,
    /// 암호화 VM(계획 103): 있으면 vTPM 상태 DEK를 감싼 것이고 이 VM의 디스크는 모두 암호화 볼륨이다. 없으면 쓰지 않아 옛
    /// 노드도 VM을 푼다(넣기는 기능 `disk-encryption` 뒤).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub encryption: Option<crate::key_provider::VolumeEncryption>,
    /// 강화 VM(계획 104 §5): UEFI·Secure Boot·TPM·암호화를 요구하고 GPU 통과를 막으며([`VmSpec::hardened_missing`]), 강화
    /// 노드에서만 돌고 노드가 KSM을 켰어도 메모리를 합치지 않는다(`mem-merge=off`). 거짓이면 쓰지 않아 옛 노드도 VM을
    /// 푼다(넣기는 기능 `hardened-vm` 뒤).
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub hardened: bool,
    /// 기밀 VM(계획 106 §2 — `sev-snp`·`tdx`): 게스트 메모리를 CPU가 VM마다 다른 키로 암호화해 하이퍼바이저가 읽거나 바꾸지
    /// 못한다. 함께 쓸 수 없는 칸은 [`VmSpec::confidential_conflicts`]. 그 기술이 `ready`인 노드에서만 돌고 라이브로 옮기지
    /// 않는다. 없으면 쓰지 않아 옛 노드도 VM을 푼다(넣기는 기능 `confidential-vm` 뒤).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub confidential: Option<crate::cvm::CvmTech>,
    /// 시스템 컨테이너(계획 175): 있으면 QEMU 대신 `crun`으로 돌린다. 만든 뒤에는 더하거나 뺄 수 없다. 함께 쓸 수 없는 칸은
    /// [`VmSpec::container_conflicts`]. 없으면 쓰지 않아 옛 노드도 VM을 푼다(넣기는 기능 `containers` 뒤).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub container: Option<crate::container::ContainerSpec>,
    /// 무중단 이중화(계획 177): 있으면 두 노드에서 함께 돌려 한쪽을 잃어도 재부팅 없이 이어 간다. 함께 쓸 수 없는 칸은
    /// [`VmSpec::ft_conflicts`]. 없으면 쓰지 않아 옛 노드도 VM을 푼다(넣기는 기능 `vm-ft` 뒤).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ft: Option<crate::ft::VmFt>,
    /// 부하 분산기가 만들고 지우는 프록시 VM(계획 178-2). 서버만 적는다. 없으면 쓰지 않아 옛 노드도 VM을 푼다(넣기는 기능 `lb-proxy` 뒤).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub appliance: Option<crate::lb_proxy::VmAppliance>,
}

/// VM의 게스트 OS(장치를 고르는 데 쓴다 — [`VmSpec::guest_os`])
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum VmGuestOs {
    Windows,
}

/// VM의 게스트 에이전트 설정(계획 59). JSON `{}`은 기본값 그대로 켠다는 뜻이고, 기본값인 칸은 쓰지 않는다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields, default)]
pub struct GuestAgentSpec {
    /// 디스크 스냅샷·백업·복제 회차의 시점을 찍을 때 게스트 파일 시스템을 얼린다(`guest-fsfreeze-freeze`).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    #[cfg_attr(feature = "openapi", schema(default = true))]
    pub freeze_fs: bool,
    /// VM을 끌 때 쓰는 방법
    #[serde(skip_serializing_if = "AgentShutdown::is_agent")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub shutdown: AgentShutdown,
    /// 깔고 먼저 쓸 에이전트(계획 96). 기본 `auto`면 쓰지 않는다.
    #[serde(skip_serializing_if = "AgentKind::is_auto")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub kind: AgentKind,
    /// 만들 때(와 설치가 끝나기 전 켤 때) 게스트 안에 에이전트를 깐다(계획 96 §4). 기본 거짓이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub install: bool,
}

impl Default for GuestAgentSpec {
    fn default() -> Self {
        GuestAgentSpec {
            freeze_fs: true,
            shutdown: AgentShutdown::Agent,
            kind: AgentKind::Auto,
            install: false,
        }
    }
}

impl GuestAgentSpec {
    /// 계획 96의 칸(자동 설치·에이전트 종류)을 쓰는지. 쓰면 모든 노드가 `guest-tools`를 알아야 한다.
    pub fn uses_guest_tools(&self) -> bool {
        self.install || !self.kind.is_auto()
    }

    /// 디스크에 Orbivisor 에이전트를 넣은 VM(계획 96-8)의 설정: 포트를 달고 그 에이전트를 쓴다. 나머지 칸은 그대로다.
    pub fn with_injected(current: Option<Self>) -> Self {
        GuestAgentSpec {
            kind: AgentKind::Orbivisor,
            ..current.unwrap_or_default()
        }
    }

    /// Orbivisor 에이전트 포트(`io.orbivisor.agent.0`)를 다는지: 자동 설치하거나 `qemu_ga`가 아닌 종류를 고른 VM
    pub fn orbivisor_port(&self) -> bool {
        self.install || self.kind == AgentKind::Orbivisor
    }
}

/// 게스트 에이전트의 종류(계획 96 §3.1)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    /// 배포판 qemu-guest-agent를 먼저 깔아 보고, 안 되면 Orbivisor 에이전트. 둘 다 있으면 Orbivisor를 먼저 쓴다.
    #[default]
    Auto,
    /// 배포판 qemu-guest-agent(Windows는 virtio-win의 MSI)만
    QemuGa,
    /// 도구 CD의 Orbivisor 에이전트(망 필요 없음)
    Orbivisor,
}

impl AgentKind {
    fn is_auto(&self) -> bool {
        *self == AgentKind::Auto
    }

    /// 설치 스크립트에 넘기는 이름
    pub fn as_str(&self) -> &'static str {
        match self {
            AgentKind::Auto => "auto",
            AgentKind::QemuGa => "qemu_ga",
            AgentKind::Orbivisor => "orbivisor",
        }
    }
}

/// 게스트 에이전트가 있는 VM을 끄는 방법
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum AgentShutdown {
    /// 에이전트 `guest-shutdown`을 먼저 보내고, 에이전트가 답하지 않으면 ACPI로 끈다.
    #[default]
    Agent,
    /// 지금처럼 ACPI(`system_powerdown`)로만 끈다.
    Acpi,
}

impl AgentShutdown {
    fn is_agent(&self) -> bool {
        *self == AgentShutdown::Agent
    }
}

fn is_true(b: &bool) -> bool {
    *b
}

fn yes() -> bool {
    true
}

/// VM의 최적 배치 옵션
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct VmPlacement {
    /// 균형 조정기가 옮기지 않는다(HA 복구·비우기·사용자 마이그레이션은 그대로 옮긴다).
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub pinned: bool,
    /// 이 노드 그룹의 노드에 놓는다(계획 94 §8.3 — 규칙을 따로 만들지 않는 VM 하나의 지름길). 없으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub node_group: Option<String>,
    /// `node_group`의 세기: hard(기본 — 쓰지 않음)는 그룹 밖 노드에 놓지 않고, soft는 벌점이다.
    #[serde(default, skip_serializing_if = "crate::gpu::Strictness::is_hard")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub mode: crate::gpu::Strictness,
    /// 신뢰된 노드에서만 켜고, 노드가 신뢰를 잃으면 신뢰된 노드로 옮긴다(계획 205). 거짓이면 쓰지 않아 옛 노드도 푼다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub trusted_host: bool,
}

/// 재시작·옮기기 횟수의 최댓값.
pub const MAX_HA_COUNT: u8 = 10;

/// VM의 HA 정책.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields, default)]
pub struct VmHa {
    pub state: HaState,
    /// HA 그룹 이름. 없으면 그룹 없이 아무 노드로 복구한다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub group: Option<String>,
    /// 같은 노드에서 다시 켜는 횟수. 넘으면 다른 노드로 옮긴다.
    pub max_restart: u8,
    /// 다른 노드로 옮기는 횟수. 넘으면 `error` 상태로 둔다.
    pub max_relocate: u8,
    /// 복구 순서(0~100, 클수록 먼저). 기본(50)이면 쓰지 않아 계획 50 노드도 정책을 푼다.
    #[serde(skip_serializing_if = "is_default_priority")]
    #[cfg_attr(feature = "openapi", schema(default = 50, minimum = 0, maximum = 100))]
    pub priority: u8,
    /// 게스트 에이전트 감시. 없으면 쓰지 않는다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub guest_watch: Option<GuestWatch>,
}

/// HA 우선순위의 기본값과 최댓값
pub const DEFAULT_HA_PRIORITY: u8 = 50;
pub const MAX_HA_PRIORITY: u8 = 100;

fn is_default_priority(priority: &u8) -> bool {
    *priority == DEFAULT_HA_PRIORITY
}

impl Default for VmHa {
    fn default() -> Self {
        VmHa {
            state: HaState::Started,
            group: None,
            max_restart: 1,
            max_relocate: 1,
            priority: DEFAULT_HA_PRIORITY,
            guest_watch: None,
        }
    }
}

impl VmHa {
    /// 계획 51의 필드(기본이 아닌 우선순위·게스트 감시)를 쓰는지. 그러면 모든 노드가 `fast-ha`를 알아야 한다.
    pub fn uses_fast_ha(&self) -> bool {
        self.priority != DEFAULT_HA_PRIORITY || self.guest_watch.is_some()
    }

    /// 게스트 감시가 건강 검사도 보는지(계획 158). 그러면 모든 노드가 `guest-watch-app`을 알아야 한다.
    pub fn watches_app(&self) -> bool {
        self.guest_watch
            .is_some_and(|w| w.mode == GuestWatchMode::App)
    }
}

/// 게스트 감시 시간 제한의 범위와 기본값(초). 최솟값은 놓친 재부팅(QMP `RESET`)에서도 게스트가 다시 뜨기를
/// 기다릴 만큼 둔다.
pub const MIN_GUEST_WATCH_SECS: u32 = 30;
pub const MAX_GUEST_WATCH_SECS: u32 = 3600;
pub const DEFAULT_GUEST_WATCH_SECS: u32 = 60;

/// 게스트 에이전트(QGA) 감시: 한 번 답한 에이전트가 `timeout_secs` 동안 답하지 않으면 VM을 강제로 다시 켠다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct GuestWatch {
    #[serde(default = "default_guest_watch_secs")]
    #[cfg_attr(
        feature = "openapi",
        schema(default = 60, minimum = 30, maximum = 3600)
    )]
    pub timeout_secs: u32,
    /// 무엇을 보는지(계획 158). 기본(`agent`)이면 쓰지 않아 옛 노드도 정책을 푼다.
    #[serde(default, skip_serializing_if = "GuestWatchMode::is_agent")]
    pub mode: GuestWatchMode,
}

/// 게스트 감시가 보는 것(계획 158)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum GuestWatchMode {
    /// 에이전트가 답하는지만
    #[default]
    Agent,
    /// 에이전트의 답과 게스트의 건강 검사(`health.d`) 결과
    App,
}

impl GuestWatchMode {
    fn is_agent(&self) -> bool {
        *self == GuestWatchMode::Agent
    }
}

impl Default for GuestWatch {
    fn default() -> Self {
        GuestWatch {
            timeout_secs: DEFAULT_GUEST_WATCH_SECS,
            mode: GuestWatchMode::Agent,
        }
    }
}

fn default_guest_watch_secs() -> u32 {
    DEFAULT_GUEST_WATCH_SECS
}

/// HA가 VM을 어떻게 다루는지.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum HaState {
    /// 노드 장애 때 다른 노드에서 켠다.
    #[default]
    Started,
    /// 노드 장애 때 다른 노드로 옮기기만 하고 켜지 않는다.
    Stopped,
    /// HA를 잠시 끈다(설정은 남김).
    Ignored,
}

/// API 문서의 `ha` 모양: 옛 bool이나 정책 객체. 읽고 쓰기는 `VmSpec.ha`의 손으로 쓴 serde가 한다.
#[derive(Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(untagged)]
pub enum HaSetting {
    Enabled(bool),
    Policy(VmHa),
}

/// `ha`의 JSON: 없음은 `false`, 기본 정책은 `true`, 그 밖은 객체로 써서 옛 노드가 옛 VM을 읽는다.
mod ha_compat {
    use std::fmt;

    use serde::de::{self, MapAccess, Visitor};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::{HaSetting, VmHa};

    pub fn serialize<S: Serializer>(ha: &Option<VmHa>, s: S) -> Result<S::Ok, S::Error> {
        match ha {
            None => HaSetting::Enabled(false),
            Some(ha) if *ha == VmHa::default() => HaSetting::Enabled(true),
            Some(ha) => HaSetting::Policy(ha.clone()),
        }
        .serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<VmHa>, D::Error> {
        struct HaVisitor;

        impl<'de> Visitor<'de> for HaVisitor {
            type Value = Option<VmHa>;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a boolean or an HA policy object")
            }

            fn visit_bool<E: de::Error>(self, v: bool) -> Result<Self::Value, E> {
                Ok(v.then(VmHa::default))
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                VmHa::deserialize(de::value::MapAccessDeserializer::new(map)).map(Some)
            }
        }

        d.deserialize_any(HaVisitor)
    }
}

impl ResourceSpec for VmSpec {
    const KIND: Kind = Kind::Vm;
    type Status = VmStatus;
}

/// VM 하나의 최대 NIC 수. tap 장치 이름(15자)에 순번 두 자리를 넣는다.
pub const MAX_NICS: usize = 16;

/// NIC 하나에 거는 보안 그룹의 최대 수.
pub const MAX_NIC_SECURITY_GROUPS: usize = 8;

/// virtio NIC 하나의 최대 큐 수(계획 139-1)
pub const MAX_NIC_QUEUES: u8 = 16;

/// 예약 스냅샷 보관 개수의 최댓값.
pub const MAX_SCHEDULE_KEEP: u32 = 100;

/// VM 하나의 최대 CD-ROM 드라이브 수
pub const MAX_CDROMS: usize = 4;

/// q35 내장 AHCI의 SATA 포트 수. SATA 디스크 → CD-ROM 드라이브 → cloud-init 드라이브 순으로 나눠 쓴다.
pub const Q35_SATA_PORTS: usize = 6;

impl VmSpec {
    pub fn validate(&self) -> Result<(), ValidationError> {
        if self.cpu.sockets == 0 {
            return Err(ValidationError::ZeroSockets);
        }
        if self.cpu.cores == 0 {
            return Err(ValidationError::ZeroCores);
        }
        if self.memory_mib < MIN_MEMORY_MIB {
            return Err(ValidationError::TooLittleMemory);
        }
        validate_flags(&self.cpu.flags)?;
        if let CpuModel::Level(l) = &self.cpu.model
            && self.machine.arch() != Arch::X86_64
        {
            return Err(CpuError::Arch {
                model: l.as_str().into(),
                arch: self.machine.arch(),
            }
            .into());
        }
        if let Some(max) = self.cpu.max_vcpus {
            let vcpus = self.cpu.vcpus();
            if u32::from(max) < vcpus {
                return Err(ValidationError::MaxVcpusBelow(vcpus));
            }
            if !max.is_multiple_of(self.cpu.sockets) {
                return Err(ValidationError::MaxVcpusSockets);
            }
            if max > MAX_VCPUS {
                return Err(ValidationError::MaxVcpusTooMany);
            }
        }
        if let Some(max) = self.max_memory_mib {
            if max < self.memory_mib {
                return Err(ValidationError::MaxMemoryBelow);
            }
            if max > MAX_HOTPLUG_MEMORY_MIB {
                return Err(ValidationError::MaxMemoryTooMuch);
            }
            if !max.is_multiple_of(MEMORY_HOTPLUG_ALIGN_MIB)
                || !self.memory_mib.is_multiple_of(MEMORY_HOTPLUG_ALIGN_MIB)
            {
                return Err(ValidationError::MemoryAlign);
            }
        }
        if self
            .memory_guarantee_mib
            .is_some_and(|g| g > self.memory_mib)
        {
            return Err(ValidationError::GuaranteeAboveMemory);
        }
        crate::numa::validate(self)?;
        if self.cdroms.len() > MAX_CDROMS {
            return Err(ValidationError::TooManyCdroms);
        }
        // CD-ROM이나 cloud-init이 없는 VM은 지금처럼 명령줄 검사(`check_compat`)가 SATA 디스크 수를 본다.
        let sata = self.disks.iter().filter(|d| d.bus == DiskBus::Sata).count();
        let cloud_init = usize::from(self.cloud_init.is_some());
        // 자동 설치(계획 96)는 켤 때 도구 CD 드라이브 하나를 더 단다.
        let tools = usize::from(self.guest_agent.is_some_and(|g| g.install));
        if self.machine == MachineType::Q35
            && (!self.cdroms.is_empty() || cloud_init + tools > 0)
            && sata + self.cdroms.len() + cloud_init + tools > Q35_SATA_PORTS
        {
            return Err(ValidationError::TooManySataDevices {
                disks: sata,
                cdroms: self.cdroms.len(),
                cloud_init: cloud_init > 0,
                guest_tools: tools > 0,
            });
        }
        let mut seen = BTreeSet::new();
        let orders = self.disks.iter().map(|d| d.boot_order);
        for order in orders
            .chain(self.cdroms.iter().map(|c| c.boot_order))
            .flatten()
        {
            if !seen.insert(order) {
                return Err(ValidationError::DuplicateBootOrder(order));
            }
        }
        crate::usb::validate(&self.usb, self.usb_media())?;
        crate::share::validate(&self.shares)?;
        validate_disk_ids(&self.disks)?;
        let (disks, cdroms) = boot_slots(&self.disk_boot_orders(), &self.cdrom_boot_orders());
        if disks
            .iter()
            .chain(&cdroms)
            .flatten()
            .any(|&o| o > u16::from(u8::MAX))
        {
            return Err(ValidationError::BootOrderOverflow);
        }
        if self.nics.len() > MAX_NICS {
            return Err(ValidationError::TooManyNics);
        }
        let mut macs = BTreeSet::new();
        for mac in self.nics.iter().filter_map(|n| n.mac) {
            if mac.0[0] & 1 == 1 {
                return Err(ValidationError::MulticastMac(mac));
            }
            if !macs.insert(mac) {
                return Err(ValidationError::DuplicateMac(mac));
            }
        }
        for (i, nic) in self.nics.iter().enumerate() {
            if nic.security_groups.len() > MAX_NIC_SECURITY_GROUPS {
                return Err(ValidationError::TooManySecurityGroups(i));
            }
            let mut groups = BTreeSet::new();
            for group in &nic.security_groups {
                if !groups.insert(group) {
                    return Err(ValidationError::DuplicateSecurityGroup(i, group.clone()));
                }
            }
            // IPv4 대응 IPv6(`::ffff:a.b.c.d`)는 IPv4로 센다(리뷰 1 I-3 — 한 NIC에 IPv4 둘이 되지 않게).
            if nic.ips.len() > 2
                || (nic.ips.len() == 2
                    && nic.ips[0].to_canonical().is_ipv4() == nic.ips[1].to_canonical().is_ipv4())
            {
                return Err(ValidationError::NicIps(i));
            }
            if let Some(qos) = &nic.qos {
                qos.validate()
                    .map_err(|e| ValidationError::NicQos(i, e.to_string()))?;
            }
            if let Some(q) = nic.queues {
                nic_queues(
                    i,
                    nic.model,
                    q,
                    self.cpu.max_vcpus.map_or(self.cpu.vcpus(), u32::from),
                )?;
            }
            if nic.allowed_addresses.len() > MAX_ALLOWED_ADDRESSES {
                return Err(ValidationError::TooManyAllowedAddresses(i));
            }
            for (j, a) in nic.allowed_addresses.iter().enumerate() {
                // IPv4 대응 IPv6(`::ffff:0:0/96` 안)는 선 위에 오지 않아 포트 보안에서 아무것도 받지 못한다 — IPv4로 쓰게 한다.
                if let std::net::IpAddr::V6(v6) = a.addr
                    && v6.to_ipv4_mapped().is_some()
                {
                    return Err(ValidationError::AllowedAddressMapped(i, *a));
                }
                if let Some(b) = nic.allowed_addresses[..j].iter().find(|b| a.overlaps(b)) {
                    return Err(ValidationError::AllowedAddressOverlap(i, *b, *a));
                }
            }
        }
        if let Some(schedule) = &self.snapshot_schedule {
            if !(1..=MAX_SCHEDULE_KEEP).contains(&schedule.keep) {
                return Err(ValidationError::ScheduleKeep);
            }
            if !schedule.time_ok() {
                return Err(ValidationError::ScheduleTime);
            }
        }
        if let Some(ha) = &self.ha
            && (ha.max_restart > MAX_HA_COUNT || ha.max_relocate > MAX_HA_COUNT)
        {
            return Err(ValidationError::HaCount);
        }
        if let Some(ha) = &self.ha {
            if ha.priority > MAX_HA_PRIORITY {
                return Err(ValidationError::HaPriority);
            }
            if ha.guest_watch.is_some_and(|w| {
                !(MIN_GUEST_WATCH_SECS..=MAX_GUEST_WATCH_SECS).contains(&w.timeout_secs)
            }) {
                return Err(ValidationError::GuestWatch);
            }
        }
        if self.replication.len() > MAX_REPLICATION_TARGETS {
            return Err(ValidationError::ReplicationTargets);
        }
        let mut targets = BTreeSet::new();
        for target in &self.replication {
            if !targets.insert(target.node) {
                return Err(ValidationError::ReplicationDuplicate(target.node));
            }
            if parse_interval(&target.schedule).is_err() {
                return Err(ValidationError::ReplicationSchedule);
            }
            if self.node == Some(target.node) {
                return Err(ValidationError::ReplicationOwnNode);
            }
        }
        if let Some(ci) = &self.cloud_init {
            ci.validate(self.nics.len())?;
        }
        if self.tpm && self.firmware != Firmware::Uefi {
            return Err(ValidationError::TpmNeedsUefi);
        }
        if self.secure_boot && self.firmware != Firmware::Uefi {
            return Err(ValidationError::SecureBootNeedsUefi);
        }
        Ok(())
    }

    /// virtio-scsi 컨트롤러를 켤 때 두는지(계획 88): `scsi_controller`이거나 scsi 디스크가 있다.
    pub fn wants_scsi_controller(&self) -> bool {
        self.scsi_controller || self.disks.iter().any(|d| d.bus == DiskBus::Scsi)
    }

    /// 계획 88의 디스크 칸(serial·WWN·scsi 버스·`scsi_controller`)을 쓰는지. 쓰면 모든 노드가 `disk-ids`를 알아야 한다.
    pub fn uses_disk_ids(&self) -> bool {
        self.scsi_controller
            || self
                .disks
                .iter()
                .any(|d| d.serial.is_some() || d.wwn.is_some() || d.bus == DiskBus::Scsi)
    }

    /// 계획 88-2의 디스크 칸(`read_only`)을 쓰는지. 쓰면 모든 노드가 `disk-attach`를 알아야 한다.
    pub fn uses_disk_attach(&self) -> bool {
        self.disks.iter().any(|d| d.read_only)
    }

    /// 강화 VM(계획 104 §5)이 갖추지 못한 것(칸 이름, 늘 이 순서): `firmware`(UEFI가 아님)·`secure_boot`·`tpm`·
    /// `encryption`(암호화 VM이 아님)과 막는 `gpus`(GPU 통과가 있음). `hardened`와 상관없이 센다. 기밀 VM(계획 106 §2)은
    /// launch measurement가 펌웨어를 재므로 `secure_boot`·`tpm`을 요구하지 않는다.
    pub fn hardened_missing(&self) -> Vec<&'static str> {
        let confidential = self.confidential.is_some();
        [
            ("firmware", self.firmware == Firmware::Uefi),
            ("secure_boot", self.secure_boot || confidential),
            ("tpm", self.tpm || confidential),
            ("encryption", self.encryption.is_some()),
            ("gpus", self.gpus.is_empty()),
            ("usb", self.usb.is_empty()),
            ("shares", self.shares.is_empty()),
        ]
        .into_iter()
        .filter(|(_, ok)| !ok)
        .map(|(name, _)| name)
        .collect()
    }

    /// 기밀 VM(계획 106 §2)과 함께 쓸 수 없는 칸(이름, 늘 이 순서): `machine`(q35가 아님)·`firmware`(UEFI가 아님)·
    /// `secure_boot`·`tpm`·`gpus`·`hugepages`·`max_memory_mib`(켤 때 메모리와 다른 상한)·`max_vcpus`(켤 때 vCPU 수와 다른
    /// 상한)·`cpu`(모델이 `host`가 아니거나 플래그가 있음)·`numa_memory`(vNUMA 메모리 묶기 — 모양·vCPU 고정은 됨).
    /// `confidential`과 상관없이 센다.
    pub fn confidential_conflicts(&self) -> Vec<&'static str> {
        [
            ("machine", self.machine == MachineType::Q35),
            ("firmware", self.firmware == Firmware::Uefi),
            ("secure_boot", !self.secure_boot),
            ("tpm", !self.tpm),
            ("gpus", self.gpus.is_empty()),
            ("usb", self.usb.is_empty()),
            ("shares", self.shares.is_empty()),
            ("hugepages", self.hugepages.is_none()),
            (
                "max_memory_mib",
                self.max_memory_mib.is_none_or(|m| m == self.memory_mib),
            ),
            (
                "max_vcpus",
                self.cpu
                    .max_vcpus
                    .is_none_or(|m| u32::from(m) == self.cpu.vcpus()),
            ),
            (
                "cpu",
                self.cpu.model == CpuModel::Host && self.cpu.flags.is_empty(),
            ),
            (
                "numa_memory",
                self.numa.as_ref().is_none_or(|n| n.memory.is_none()),
            ),
        ]
        .into_iter()
        .filter(|(_, ok)| !ok)
        .map(|(name, _)| name)
        .collect()
    }

    /// 켤 때 USB 저장 장치로 다는 매체 수(Windows on Arm — 드라이버 없이 읽게 CD를 USB로 단다)
    fn usb_media(&self) -> usize {
        if self.machine != MachineType::Virt || self.guest_os != Some(VmGuestOs::Windows) {
            return 0;
        }
        let tools = self.guest_agent.is_some_and(|g| g.install);
        self.cdroms.len() + usize::from(self.cloud_init.is_some()) + usize::from(tools)
    }

    /// 게스트 에이전트 채널을 다는지(계획 59): `guest_agent`가 있거나 HA 게스트 감시(`ha.guest_watch`)가 있다.
    pub fn agent_channel(&self) -> bool {
        self.guest_agent.is_some() || self.ha.as_ref().is_some_and(|ha| ha.guest_watch.is_some())
    }

    /// Orbivisor 게스트 에이전트 포트를 다는지(계획 96, [`GuestAgentSpec::orbivisor_port`])
    pub fn agent_port(&self) -> bool {
        self.guest_agent.is_some_and(|g| g.orbivisor_port())
    }

    /// 디스크마다 스펙의 `boot_order`
    pub fn disk_boot_orders(&self) -> Vec<Option<u8>> {
        self.disks.iter().map(|d| d.boot_order).collect()
    }

    /// CD-ROM 드라이브마다 스펙의 `boot_order`
    pub fn cdrom_boot_orders(&self) -> Vec<Option<u8>> {
        self.cdroms.iter().map(|c| c.boot_order).collect()
    }

    /// HA가 이 VM을 다루는지(정책이 있고 `ignored`가 아님). 펜싱·HA 가능 노드 조건·복구가 이것을 본다. 템플릿은
    /// 켜지지 않으므로 HA가 다루지 않는다(계획 58, API가 HA를 막지만 방어로).
    pub fn ha_active(&self) -> bool {
        !self.template
            && self
                .ha
                .as_ref()
                .is_some_and(|ha| ha.state != HaState::Ignored)
    }

    /// 균형 조정기가 옮기지 않는 VM인지
    pub fn pinned(&self) -> bool {
        self.placement.as_ref().is_some_and(|p| p.pinned)
    }

    /// 보안 그룹을 걸었거나 IPAM 주소(`ips`, 계획 107 §6 — 포트 보안)가 있는 **단순 네트워크** NIC가 있는지(`networks`는
    /// 클러스터의 네트워크). 이런 VM은 노드의 방화벽(nftables)이 있는 노드에서만 돌고 켜기 직전에 그 규칙을 넣는다. SDN(OVN)
    /// 네트워크 NIC의 그룹·포트 보안은 OVN이 집행하므로 세지 않는다(계획 66 §11.4). 찾지 못한 네트워크의 NIC는 단순 NIC로
    /// 본다(막는 쪽).
    pub fn has_simple_firewall(&self, networks: &[crate::network::Network]) -> bool {
        self.nics.iter().any(|n| {
            (!n.security_groups.is_empty() || !n.ips.is_empty())
                && !networks
                    .iter()
                    .any(|net| net.name == n.network && net.spec.is_sdn())
        })
    }

    /// 노드 내장 DHCP가 답할 NIC([`crate::network::NetworkSpec::kernel_dhcp`])가 있는지(계획 107 §5.3). 이런 VM은 기능
    /// `kernel-dhcp`를 알리는 노드(Linux)에서만 돈다. 찾지 못한 네트워크의 NIC는 세지 않는다(주소를 줄 서브넷을 모른다).
    pub fn has_kernel_dhcp(&self, networks: &[crate::network::Network]) -> bool {
        self.nics.iter().any(|n| {
            networks
                .iter()
                .any(|net| net.name == n.network && net.spec.kernel_dhcp(&n.ips).is_some())
        })
    }

    /// 속도 제한(`qos.out_mbps`·`in_mbps`)을 건 **단순 네트워크** NIC가 있는지(계획 67 §8.2). 이런 VM은 tap의 tc를 걸 수
    /// 있는 노드(`NodeStatus.qos`)에서만 돈다. SDN NIC의 QoS는 OVN이 하고, user NIC는 tap이 없어 세지 않는다. 찾지 못한
    /// 네트워크의 NIC는 단순 NIC로 본다(막는 쪽).
    pub fn has_simple_qos(&self, networks: &[crate::network::Network]) -> bool {
        self.nics.iter().any(|n| {
            n.qos.is_some_and(|q| q.has_rate())
                && n.network != crate::network::USER_NETWORK
                && !networks
                    .iter()
                    .any(|net| net.name == n.network && net.spec.is_sdn())
        })
    }
}

/// 디스크 serial·WWN 검사(계획 88): 꼴, SATA는 WWN 없음, 한 VM 안에서 겹치지 않음
fn validate_disk_ids(disks: &[DiskSpec]) -> Result<(), ValidationError> {
    let mut serials = BTreeSet::new();
    let mut wwns = BTreeSet::new();
    for disk in disks {
        if let Some(serial) = &disk.serial {
            if !valid_disk_serial(serial) {
                return Err(ValidationError::DiskSerial(serial.clone()));
            }
            if !serials.insert(serial.as_str()) {
                return Err(ValidationError::DiskIdConflict(format!(
                    "serial {serial:?}"
                )));
            }
        }
        if let Some(wwn) = disk.wwn {
            if disk.bus == DiskBus::Sata {
                return Err(ValidationError::SataWwn(disk.volume.clone()));
            }
            if !wwn.is_naa5() {
                return Err(ValidationError::DiskWwn(wwn));
            }
            if !wwns.insert(wwn) {
                return Err(ValidationError::DiskIdConflict(format!("WWN {wwn}")));
            }
        }
    }
    Ok(())
}

/// NIC `i`의 큐 수 `queues` 검사(계획 139-1): 1~[`MAX_NIC_QUEUES`], 둘 이상은 virtio만, VM 최대 vCPU `max_vcpus` 이하.
fn nic_queues(
    i: usize,
    model: NicModel,
    queues: u8,
    max_vcpus: u32,
) -> Result<(), ValidationError> {
    let error = |why: String| Err(ValidationError::NicQueues(i, why));
    if !(1..=MAX_NIC_QUEUES).contains(&queues) {
        return error(format!("queues must be between 1 and {MAX_NIC_QUEUES}"));
    }
    if queues > 1 && model != NicModel::Virtio {
        return error("only virtio NICs can have more than one queue".into());
    }
    if u32::from(queues) > max_vcpus {
        return error(format!(
            "queues ({queues}) must not be more than the VM's vCPUs ({max_vcpus}, cpu.max_vcpus when set)"
        ));
    }
    Ok(())
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ValidationError {
    #[error("cpu.sockets must be at least 1")]
    ZeroSockets,
    #[error("cpu.cores must be at least 1")]
    ZeroCores,
    #[error("memory_mib must be at least {MIN_MEMORY_MIB}")]
    TooLittleMemory,
    #[error("cpu.max_vcpus must be at least cpu.sockets × cpu.cores ({0})")]
    MaxVcpusBelow(u32),
    #[error("cpu.max_vcpus must be a multiple of cpu.sockets")]
    MaxVcpusSockets,
    #[error("cpu.max_vcpus must be at most {MAX_VCPUS}")]
    MaxVcpusTooMany,
    #[error("memory_guarantee_mib must be at most memory_mib")]
    GuaranteeAboveMemory,
    #[error("max_memory_mib must be at least memory_mib")]
    MaxMemoryBelow,
    #[error("max_memory_mib must be at most {MAX_HOTPLUG_MEMORY_MIB}")]
    MaxMemoryTooMuch,
    #[error(
        "memory_mib and max_memory_mib must be multiples of {MEMORY_HOTPLUG_ALIGN_MIB} when max_memory_mib is set"
    )]
    MemoryAlign,
    #[error("boot_order {0} is used by more than one disk or CD-ROM drive")]
    DuplicateBootOrder(u8),
    #[error("a VM can have at most {MAX_CDROMS} CD-ROM drives")]
    TooManyCdroms,
    #[error(
        "q35 has {Q35_SATA_PORTS} SATA ports: {disks} SATA disks, {cdroms} CD-ROM drives{}{} do not fit",
        if *cloud_init { " and the cloud-init drive" } else { "" },
        if *guest_tools { " and the guest tools drive" } else { "" }
    )]
    TooManySataDevices {
        disks: usize,
        cdroms: usize,
        cloud_init: bool,
        /// 자동 설치의 도구 CD 드라이브(계획 96)
        guest_tools: bool,
    },
    #[error("boot_order leaves no room for the CD-ROM drives after it")]
    BootOrderOverflow,
    #[error("MAC address {0} is a multicast address")]
    MulticastMac(MacAddr),
    #[error("MAC address {0} is used by more than one NIC")]
    DuplicateMac(MacAddr),
    #[error("a VM can have at most {MAX_NICS} NICs")]
    TooManyNics,
    #[error("snapshot_schedule.keep must be between 1 and {MAX_SCHEDULE_KEEP}")]
    ScheduleKeep,
    #[error(
        "snapshot_schedule.time needs at as HH:MM (UTC); daily takes no days, weekly needs distinct days, and hourly takes no time"
    )]
    ScheduleTime,
    #[error("nics[{0}]: a NIC can have at most {MAX_NIC_SECURITY_GROUPS} security groups")]
    TooManySecurityGroups(usize),
    #[error("nics[{0}]: security group {1:?} is listed more than once")]
    DuplicateSecurityGroup(usize, String),
    #[error("nics[{0}]: a NIC can have at most one IPv4 and one IPv6 address")]
    NicIps(usize),
    #[error("nics[{0}]: {1}")]
    NicQos(usize, String),
    /// NIC 큐 수(계획 139-1, API 400 `invalid_nic`)
    #[error("nics[{0}]: {1}")]
    NicQueues(usize, String),
    /// 허용 주소가 너무 많다(계획 139-2, 400 `invalid_nic`)
    #[error("nics[{0}]: a NIC can have at most {MAX_ALLOWED_ADDRESSES} allowed addresses")]
    TooManyAllowedAddresses(usize),
    /// 허용 주소 둘이 겹친다(같은 대역 포함, 400 `invalid_nic`)
    #[error("nics[{0}]: allowed addresses {1} and {2} overlap")]
    AllowedAddressOverlap(
        usize,
        crate::security_group::Cidr,
        crate::security_group::Cidr,
    ),
    /// IPv4 대응 IPv6 허용 주소(`::ffff:a.b.c.d/n`, 400 `invalid_nic`)
    #[error(
        "nics[{0}]: allowed address {1} is an IPv4-mapped IPv6 range; give it in IPv4 form (a.b.c.d/n)"
    )]
    AllowedAddressMapped(usize, crate::security_group::Cidr),
    /// 주소(`ips`) 없는 NIC의 허용 주소(400 `invalid_nic` — 주소가 없으면 포트 보안도 없다). IPAM이 주소를 채운 뒤
    /// [`VmSpec::check_allowed_addresses_have_ips`]가 본다.
    #[error("nics[{0}]: allowed addresses need NIC addresses (ips)")]
    AllowedAddressesNeedIps(usize),
    #[error("ha.max_restart and ha.max_relocate must be between 0 and {MAX_HA_COUNT}")]
    HaCount,
    #[error("ha.priority must be between 0 and {MAX_HA_PRIORITY}")]
    HaPriority,
    #[error(
        "ha.guest_watch.timeout_secs must be between {MIN_GUEST_WATCH_SECS} and {MAX_GUEST_WATCH_SECS}"
    )]
    GuestWatch,
    #[error("replication: at most {MAX_REPLICATION_TARGETS} targets")]
    ReplicationTargets,
    #[error("replication: node {0} is listed twice")]
    ReplicationDuplicate(Uuid),
    #[error("replication schedule must look like */N with N minutes from 1 to 1440")]
    ReplicationSchedule,
    #[error("replication target cannot be the VM's own node")]
    ReplicationOwnNode,
    #[error(transparent)]
    CloudInit(#[from] CloudInitError),
    #[error("tpm needs UEFI firmware")]
    TpmNeedsUefi,
    #[error("secure_boot needs UEFI firmware")]
    SecureBootNeedsUefi,
    /// CPU 플래그 목록(64개까지, 겹침 없음)·아키텍처에 맞지 않는 수준(계획 63)
    #[error("cpu: {0}")]
    Cpu(#[from] CpuError),
    /// vNUMA·CPU 정책·hugepages(계획 64)
    #[error("{0}")]
    Numa(#[from] NumaError),
    #[error(transparent)]
    Usb(#[from] crate::usb::UsbError),
    #[error(transparent)]
    Share(#[from] crate::share::ShareError),
    /// 디스크 serial 꼴(계획 88)
    #[error(
        "disk serial {0:?} must be 1 to {MAX_DISK_SERIAL} characters from A-Z, a-z, 0-9, '.', '_' and '-'"
    )]
    DiskSerial(String),
    /// NAA-5가 아닌 WWN(계획 88)
    #[error("disk WWN {0} is not an NAA-5 WWN: its first hex digit must be 5")]
    DiskWwn(Wwn),
    /// SATA 디스크의 WWN(계획 88)
    #[error("disk {0:?} is a SATA disk and cannot have a WWN")]
    SataWwn(String),
    /// 한 VM 안에서 겹친 serial·WWN(계획 88, 400 `disk_id_conflict`)
    #[error("disk {0} is used by more than one disk of the VM")]
    DiskIdConflict(String),
}

/// 실제 부팅 순서(QEMU `bootindex`): 디스크와 CD-ROM 드라이브의 `boot_order`에서 정한다. CD-ROM이 없으면 그대로다
/// (CD-ROM이 없는 VM의 명령줄은 바뀌지 않는다). 있으면 아무 장치에도 값이 없을 때 디스크를 순서대로 1, 2, …로 하고
/// 그 뒤에 CD-ROM을, 하나라도 있으면 값 없는 디스크는 그대로 두고 값 없는 CD-ROM을 가장 큰 값 + 1부터 드라이브
/// 순서로 둔다 — 기본은 디스크 → CD-ROM이다(빈 디스크는 펌웨어가 건너뛰어 설치 매체가 뜬다). 단 값이 CD-ROM에만
/// 있으면 디스크를 가장 큰 값 뒤에 차례로 두고 값 없는 CD-ROM은 그 뒤다(CD로 설치하고 매체를 뺀 UEFI VM이 디스크로
/// 켜지게). OVMF는 `bootindex`가 있는 장치만 부팅하므로 CD-ROM에는 늘 값을 준다. 255를 넘는 자리는 없음이다(검증이
/// 먼저 거절한다).
pub fn effective_boot(
    disks: &[Option<u8>],
    cdroms: &[Option<u8>],
) -> (Vec<Option<u8>>, Vec<Option<u8>>) {
    let (disks, cdroms) = boot_slots(disks, cdroms);
    let narrow = |v: Vec<Option<u16>>| -> Vec<Option<u8>> {
        v.into_iter()
            .map(|o| o.and_then(|o| u8::try_from(o).ok()))
            .collect()
    };
    (narrow(disks), narrow(cdroms))
}

/// [`effective_boot`]의 계산(넘침을 볼 수 있게 u16)
fn boot_slots(disks: &[Option<u8>], cdroms: &[Option<u8>]) -> (Vec<Option<u16>>, Vec<Option<u16>>) {
    let wide =
        |v: &[Option<u8>]| -> Vec<Option<u16>> { v.iter().map(|o| o.map(u16::from)).collect() };
    if cdroms.is_empty() {
        return (wide(disks), Vec::new());
    }
    let (disks, first) = match disks.iter().chain(cdroms).flatten().max() {
        None => (
            (1..=disks.len() as u16).map(Some).collect(),
            disks.len() as u16 + 1,
        ),
        // 값이 CD-ROM에만 있으면 디스크를 그 뒤에 차례로
        Some(&max) if disks.iter().all(Option::is_none) => {
            let start = u16::from(max) + 1;
            (
                (start..start + disks.len() as u16).map(Some).collect(),
                start + disks.len() as u16,
            )
        }
        Some(&max) => (wide(disks), u16::from(max) + 1),
    };
    let mut next = first;
    let cdroms = cdroms
        .iter()
        .map(|o| {
            Some(o.map(u16::from).unwrap_or_else(|| {
                next += 1;
                next - 1
            }))
        })
        .collect();
    (disks, cdroms)
}

/// 예약 스냅샷: 주기마다 스냅샷을 만들고, 예약으로 만든 것을 `keep`개만 남긴다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct SnapshotSchedule {
    pub every: ScheduleEvery,
    /// 1부터 `MAX_SCHEDULE_KEEP`까지
    pub keep: u32,
    /// 실행 중이면 메모리도 저장한다.
    #[serde(default)]
    pub memory: bool,
    /// 만들 시각(UTC): `daily`는 요일 없이, `weekly`는 요일과 함께. 없으면 마지막 예약 스냅샷에서 주기가 지났을 때
    /// 만든다. `hourly`에는 쓸 수 없다. 모든 노드가 `snapshot-time`을 알아야 한다(409 `cluster_upgrading`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub time: Option<JobSchedule>,
}

impl SnapshotSchedule {
    fn time_ok(&self) -> bool {
        let Some(time) = &self.time else { return true };
        time.validate().is_ok()
            && match self.every {
                ScheduleEvery::Hourly => false,
                ScheduleEvery::Daily => time.days.is_empty(),
                ScheduleEvery::Weekly => !time.days.is_empty(),
            }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ScheduleEvery {
    Hourly,
    Daily,
    Weekly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CpuSpec {
    #[serde(default = "one")]
    pub sockets: u16,
    pub cores: u16,
    #[serde(default)]
    pub model: CpuModel,
    /// vCPU 핫플러그 상한(계획 54). 없으면 `sockets × cores`와 같다(핫플러그 꺼짐). 실행 중에는 `cores`를 이 안에서
    /// 바꾼다(소켓마다 코어 `max_vcpus / sockets`개 자리).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub max_vcpus: Option<u16>,
    /// 켜고 끌 CPU 플래그(계획 63, `"+aes"`·`"-avx512vbmi"`). 비면 쓰지 않아 옛 노드도 VM을 계속 푼다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub flags: Vec<CpuFlag>,
    /// vCPU 정책(계획 64): `shared`(기본, 쓰지 않음)·`dedicated`(vCPU마다 노드의 전용 pCPU 하나)
    #[serde(default, skip_serializing_if = "CpuPolicy::is_shared")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub policy: CpuPolicy,
    /// 전용 VM의 SMT 형제 스레드 정책(계획 64, 기본 `prefer`). `dedicated`일 때만 준다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub thread_policy: Option<ThreadPolicy>,
    /// 전용 VM의 에뮬레이터 스레드 정책(계획 64, 기본 `shared`). `dedicated`일 때만 준다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub emulator: Option<EmulatorPolicy>,
}

impl CpuSpec {
    /// 켜진 vCPU 수(`sockets × cores`)
    pub fn vcpus(&self) -> u32 {
        u32::from(self.sockets) * u32::from(self.cores)
    }

    /// vCPU 상한. 정하지 않았으면 지금 수다.
    pub fn max(&self) -> u32 {
        self.max_vcpus.map_or(self.vcpus(), u32::from)
    }
}

fn one() -> u16 {
    1
}

pub use crate::cpu::CpuModel;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum Firmware {
    Bios,
    #[default]
    Uefi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum MachineType {
    /// x86_64 전용
    Q35,
    /// aarch64 전용
    Virt,
}

impl MachineType {
    /// 이 머신 타입을 쓸 수 있는 아키텍처
    pub fn arch(self) -> Arch {
        match self {
            MachineType::Q35 => Arch::X86_64,
            MachineType::Virt => Arch::Aarch64,
        }
    }
}

/// CPU 아키텍처. 노드가 등록할 때 기록하고, 머신 타입마다 하나로 정해진다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum Arch {
    X86_64,
    Aarch64,
}

impl Arch {
    /// 이 프로그램이 컴파일된 아키텍처
    pub fn native() -> Self {
        if cfg!(target_arch = "x86_64") {
            Arch::X86_64
        } else {
            Arch::Aarch64
        }
    }

    /// 이 아키텍처에서 쓸 수 있는 머신 타입
    pub fn machine(self) -> MachineType {
        match self {
            Arch::X86_64 => MachineType::Q35,
            Arch::Aarch64 => MachineType::Virt,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct DiskSpec {
    /// Volume 리소스 이름
    pub volume: String,
    pub bus: DiskBus,
    #[serde(default)]
    pub boot_order: Option<u8>,
    /// 게스트가 보는 디스크 serial(계획 88, 1~20자 `[A-Za-z0-9._-]`). 리눅스 게스트는 `/dev/disk/by-id/virtio-<serial>`
    /// (virtio-blk)·`scsi-0QEMU_QEMU_HARDDISK_<serial>`(scsi)로 찾는다. 없으면 달지 않고(지금 명령줄 그대로) 쓰지 않아 옛 노드도
    /// VM을 푼다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub serial: Option<String>,
    /// 게스트가 보는 WWN(계획 88, NAA-5 — 16진 16자리이고 첫 자리가 5, JSON은 `"0x5…"` 문자열). scsi 디스크만 단다
    /// (`/dev/disk/by-id/wwn-0x…`), SATA는 받지 않는다. 없으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<String>, nullable = false, default, example = "0x5000000000000001"))]
    pub wwn: Option<Wwn>,
    /// 게스트에 읽기 전용으로 붙인다(계획 88 — 쿠버네티스 ReadOnlyMany 볼륨). 거짓이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub read_only: bool,
    /// 공유 볼륨의 디스크(계획 121): API가 볼륨의 `shared`로 채운다(요청 값은 무시). 이 줄의 볼륨은 클러스터 배타 값이 아니어서
    /// 여러 VM이 함께 붙인다. 거짓이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub shared: bool,
}

/// 디스크 WWN(계획 88): NAA-5 64비트 값. JSON은 자바스크립트가 정밀도를 잃지 않게 `"0x"`와 소문자 16진 16자리
/// 문자열이다(받을 때는 `0x` 없이도, 대문자도 받는다).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Wwn(pub u64);

impl Wwn {
    /// NAA-5(IEEE Registered) 꼴인지: 맨 앞 4비트가 5다.
    pub fn is_naa5(self) -> bool {
        self.0 >> 60 == 5
    }
}

impl fmt::Display for Wwn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "0x{:016x}", self.0)
    }
}

impl FromStr for Wwn {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let hex = s
            .strip_prefix("0x")
            .or_else(|| s.strip_prefix("0X"))
            .unwrap_or(s);
        if hex.is_empty() || hex.len() > 16 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!(
                "invalid WWN {s:?}: use up to 16 hex digits, like \"0x5000000000000001\""
            ));
        }
        u64::from_str_radix(hex, 16)
            .map(Wwn)
            .map_err(|e| format!("invalid WWN {s:?}: {e}"))
    }
}

impl Serialize for Wwn {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Wwn {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// 디스크 serial의 최대 길이(virtio-blk가 게스트에 주는 serial은 20바이트까지)
pub const MAX_DISK_SERIAL: usize = 20;

/// 디스크 serial이 1~[`MAX_DISK_SERIAL`]자 `[A-Za-z0-9._-]`인지(QEMU 옵션의 `,`·게스트 경로의 `/`를 막는다)
pub fn valid_disk_serial(serial: &str) -> bool {
    (1..=MAX_DISK_SERIAL).contains(&serial.len())
        && serial
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// CD-ROM 드라이브. 매체는 늘 읽기 전용으로 열고, 여러 VM이 같은 ISO를 함께 넣을 수 있다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct CdromSpec {
    /// 넣은 ISO 볼륨(`content: iso`)의 이름. 없으면 빈 드라이브다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub iso: Option<String>,
    /// 부팅 순서. 없으면 디스크 뒤에 둔다(`effective_boot`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub boot_order: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum DiskBus {
    VirtioBlk,
    /// 드라이버 없이 설치하는 Windows 게스트용. q35에서만 쓸 수 있다.
    Sata,
    /// virtio-scsi LUN(계획 88): VM의 virtio-scsi 컨트롤러 하나(`vscsi0`)에 `scsi-hd`로 단다. 실행 중 붙이고 떼기에 PCIe
    /// 루트 포트를 쓰지 않는다. q35·virt 모두 쓸 수 있다.
    Scsi,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NicSpec {
    /// Network 리소스 이름
    pub network: String,
    pub model: NicModel,
    /// virtio NIC의 큐 수(계획 139-1, 2~[`MAX_NIC_QUEUES`], VM 최대 vCPU 이하). 없거나 1이면 큐 하나(지금 그대로). 둘 이상이면
    /// 노드가 tap을 `multi_queue`로 만들고 virtio 장치를 `mq=on`으로 단다. 모든 노드가 `nic-multiqueue`를 알릴 때만 쓴다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, minimum = 1, maximum = 16)
    )]
    pub queues: Option<u8>,
    /// None이면 생성 시 자동 할당한다.
    #[serde(default)]
    pub mac: Option<MacAddr>,
    /// 이 NIC에 거는 보안 그룹 이름(8개 이하, 겹치지 않게). 비어 있지 않으면 방화벽이 켜진다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub security_groups: Vec<String>,
    /// SDN 네트워크 NIC의 주소(주소 체계마다 하나까지, 계획 65). 네트워크에 서브넷이 있으면 API가 IPAM으로 채운다(MAC
    /// 처럼). 비면 쓰지 않아 옛 노드도 VM을 푼다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<String>, default))]
    pub ips: Vec<std::net::IpAddr>,
    /// 포트 보안이 `ips` 밖에서 더 받는 보낸 주소 대역(계획 139-2 — 남의 패킷을 넘겨주는 라우터·방화벽 VM). 들어오는 쪽(SDN
    /// 목적지 검사)도 이 대역을 받는다. [`MAX_ALLOWED_ADDRESSES`]개까지, 서로 겹치지 않게, 주소(`ips`)가 있는 NIC에만. 넣거나
    /// 넓히려면 그 네트워크의 `network.config`가 있어야 한다(API). DHCP·ARP 응답·IPAM은 `ips`만 쓴다. 비면 쓰지 않아 옛 노드도
    /// VM을 푼다(모든 노드가 `nic-allowed-addresses`를 알릴 때만 쓴다).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<String>, default))]
    pub allowed_addresses: Vec<crate::security_group::Cidr>,
    /// 보내기·받기 속도 제한과 DSCP(계획 67). SDN NIC는 OVN `QoS` 행, 단순 NIC는 tap의 tc(속도만). 없으면 쓰지 않아 옛
    /// 노드도 VM을 푼다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub qos: Option<crate::qos::NicQos>,
    /// 켜진 VM에서 주소를 바꾼 뒤 옛 주소도 함께 받는 동안(계획 128). API만 쓴다 — 요청의 값은 버린다. 없으면 쓰지 않아 옛
    /// 노드도 VM을 푼다(모든 노드가 `live-nic-ip`를 알릴 때만 쓴다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ip_transition: Option<NicIpTransition>,
}

/// 켜진 VM의 NIC 주소를 바꾼 뒤의 전환(계획 128 §1). 포트 보안(OVN·노드 nftables)이 새 주소와 함께 `old_ips`도 받고, IPAM·Raft
/// 겹침 키가 옛 주소를 잡아 둔다. VM의 `status.started_at`이 `boot`와 같을 때만 살아 있다([`NicSpec::live_transition`]) —
/// 다시 켠 VM, 복제·복원으로 옮겨 온 칸은 아무 일도 하지 않는다. 리더의 키퍼가 게스트가 새 주소를 쓰거나 VM을 다시 켜거나
/// `expires_at`이 지나면 지운다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NicIpTransition {
    /// 함께 받는 옛 주소(체계마다 둘까지)
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<String>))]
    pub old_ips: Vec<std::net::IpAddr>,
    /// 전환을 시작할 때 VM의 `status.started_at`(유닉스 ms)
    pub boot: u64,
    /// 시작한 시각(유닉스 ms)
    pub started_at: u64,
    /// 이때 끝난다(유닉스 ms)
    pub expires_at: u64,
}

/// 전환 하나에 둘 수 있는 옛 주소 수(체계마다)
pub const MAX_TRANSITION_IPS_PER_FAMILY: usize = 2;

/// NIC 하나의 허용 주소 대역 수(계획 139-2)
pub const MAX_ALLOWED_ADDRESSES: usize = 16;

impl VmSpec {
    /// 허용 주소(계획 139-2)가 있는 NIC는 주소(`ips`)도 있어야 한다. 주소는 API가 IPAM으로 채우므로 [`VmSpec::validate`]가 아니라
    /// 채운 뒤에 부른다. 템플릿은 주소를 두지 않으므로 보지 않는다 — 배포한 VM이 주소를 받은 뒤 본다.
    pub fn check_allowed_addresses_have_ips(&self) -> Result<(), ValidationError> {
        if self.template {
            return Ok(());
        }
        match self
            .nics
            .iter()
            .position(|n| !n.allowed_addresses.is_empty() && n.ips.is_empty())
        {
            Some(i) => Err(ValidationError::AllowedAddressesNeedIps(i)),
            None => Ok(()),
        }
    }
}

impl NicSpec {
    /// 살아 있는 전환(계획 128 §1): `boot`가 VM의 지금 `started_at`과 같다. 시각은 보지 않는다(Raft 겹침 키처럼 결정적인 곳).
    pub fn live_transition(&self, started_at: Option<u64>) -> Option<&NicIpTransition> {
        self.ip_transition
            .as_ref()
            .filter(|t| started_at == Some(t.boot))
    }

    /// 포트 보안이 받는 주소: `ips`와, 살아 있고 `now_ms` 전에 끝나지 않는 전환의 옛 주소
    pub fn allowed_ips(&self, started_at: Option<u64>, now_ms: u64) -> Vec<std::net::IpAddr> {
        let mut out = self.ips.clone();
        if let Some(t) = self
            .live_transition(started_at)
            .filter(|t| t.expires_at > now_ms)
        {
            out.extend(t.old_ips.iter().filter(|ip| !self.ips.contains(ip)));
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum NicModel {
    Virtio,
    E1000e,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum PowerState {
    Running,
    #[default]
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum RestartPolicy {
    #[default]
    Never,
    OnFailure,
}

/// VM의 실제 상태. reconciler만 기록한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct VmStatus {
    pub phase: VmPhase,
    pub node: Option<Uuid>,
    pub pid: Option<u32>,
    pub last_error: Option<String>,
    /// 현재 위치: 마지막으로 만들었거나 되돌린 스냅샷. 다음 스냅샷의 부모가 된다.
    pub snapshot: Option<Uuid>,
    /// 마지막 예약 스냅샷이 실패한 이유. 성공하면 지운다.
    pub schedule_error: Option<ScheduleError>,
    /// 진행 중인 라이브 마이그레이션. 원본 노드의 마이그레이션 Task가 쓰고 지운다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    // 없으면 빼고 쓰므로 API 문서에서도 null·기본값이 아니라 선택 필드다.
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub migration: Option<MigrationStatus>,
    /// 지금 UEFI 변수 파일을 가진 노드. UEFI VM을 켠 노드나 마이그레이션의 대상 노드가 쓴다.
    /// 다른 노드에서 켤 때 이 노드에서 변수를 받아 온다. BIOS VM은 늘 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub firmware_node: Option<Uuid>,
    /// 지금 배치가 어기는 배치 규칙의 이름. 리더의 HA 관리자가 쓴다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub rule_violations: Vec<String>,
    /// HA 재시작·옮기기 기록. 기록이 없으면 빼고 쓴다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ha: Option<VmHaStatus>,
    /// 도는 QEMU의 하드웨어(계획 54). VM을 켠 노드가 `running`을 쓸 때 함께 쓰고 핫플러그 Task가 고치며, QEMU가
    /// 없어지면 지운다. 옛 노드는 이 필드를 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub hardware: Option<RunningHardware>,
    /// 로컬 디스크 복제 대상마다의 상태(계획 55). 원본 노드의 복제 Task, 리더의 HA 복구·스케줄러, 마이그레이션
    /// 확정이 쓴다. 옛 노드는 이 필드를 무시한다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub replication: Vec<ReplicaStatus>,
    /// HA가 이 VM을 복제본으로 다시 켠 마지막 복구(계획 55). 리더의 HA 복구가 쓰고 다음 복구가 덮는다. 옛 노드는 이
    /// 필드를 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub last_recovery: Option<ReplicaRecovery>,
    /// 지금 TPM 영구 상태(`tpm2-00.permall`)의 SHA-256(16진 소문자, 계획 59). 비밀이 아니다. VM을 돌리는 노드가
    /// 멈출 때와 실행 중 주기적으로 쓴다. 없으면(아직 TPM 상태가 없음, 초기화 뒤) 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub tpm_sha256: Option<String>,
    /// `tpm_sha256`과 같은 펌웨어 사본(UEFI 변수 + TPM)을 가진 다른 노드(계획 59). 해시가 바뀌면 비운다. 비면 쓰지
    /// 않는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub firmware_copies: Vec<Uuid>,
    /// 펌웨어 초기화 회차(계획 59). `vm-firmware-reset`이 1씩 올린다. 노드의 파일이 다른 회차의 것이면 낡은 것이다.
    /// 0이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub firmware_epoch: u32,
    /// 지금 TPM 상태를 가진 노드(리뷰 2). TPM VM을 켠 노드·마이그레이션 대상·TPM을 되돌리거나 복원한 노드가 쓰고, TPM을
    /// 초기화하면 지운다. UEFI 변수를 가진 노드(`firmware_node`)와 다를 수 있다(TPM을 끈 채 다른 노드에서 켬). 이 노드의
    /// 파일만 기록된 해시(`tpm_sha256`) 뒤에 바뀌었을 수 있어 해시가 달라도 지금 것으로 본다. 없으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub tpm_node: Option<Uuid>,
    /// 진행 중인 라이브 복원(계획 68 §11). 라이브 복원 Task가 쓰고 갈아타기가 끝나면 지운다. 있는 동안 reconciler·HA가
    /// 이 VM을 켜거나 옮기지 않는다. 없으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub live_restore: Option<crate::backup_store::LiveRestore>,
    /// QEMU를 켠 시각(유닉스 ms). VM을 켠 노드가 `running`을 쓸 때 적고 QEMU가 없어지면(꺼짐·실패·크래시) 지운다.
    /// 라이브 마이그레이션·게스트 재부팅은 그대로 둔다(QEMU가 이어 돈다). 이 판 전에 켠 VM은 다시 켤 때까지 없다. 옛 노드는
    /// 이 필드를 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub started_at: Option<u64>,
    /// 게스트 에이전트가 마지막으로 알린 OS(`Ubuntu 24.04.1 LTS`·`Debian GNU/Linux 13` — `GuestOs::display`). 꺼진 뒤에도
    /// 남는다. VM을 돌리는 노드가 값이 바뀔 때만 쓴다. 옛 노드는 이 필드를 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub guest_os: Option<String>,
    /// 다른 클러스터에서 옮겨 오는 VM의 예약(계획 90 설계 §8.3). 받는 쪽 API가 예약 때 쓰고 확정·되돌림이 지운다.
    /// 없으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub incoming: Option<crate::fleet_move::FleetIncoming>,
    /// 다른 클러스터로 옮기는 중(계획 90 설계 §8.1 2). 원본 노드의 옮기기 Task가 쓰고 지운다. 없으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub fleet_move: Option<crate::fleet_move::FleetMove>,
    /// 켠 노드가 준 GPU(계획 94 §6.2). `running`과 함께 쓰고 QEMU가 없어지면 지운다. 비면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub gpus: Vec<crate::gpu::GpuAssignment>,
    /// 켜진 VM의 USB 자리(계획 187, `spec.usb`의 순서). VM을 돌리는 노드가 쓰고 QEMU가 없어지면 지운다. 비면 쓰지 않는다. 옛 노드는
    /// 이 필드를 무시한다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub usb: Vec<crate::usb::VmUsbStatus>,
    /// 켜진 VM에서 서비스가 끝나 쓸 수 없는 공유 폴더의 태그(계획 194). 껐다 켜면 돌아온다. 비면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub failed_shares: Vec<String>,
    /// 게스트 에이전트 자동 설치 상태(계획 96 §3.2). `guest_agent.install`인 VM만, 없으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub guest_tools: Option<crate::guest_tools::GuestToolsStatus>,
    /// 게스트 OS의 보안 패치 상태(계획 199). 수만 있다: 공지의 목록은 `GET /vms/{key}/os-patches`로 본다. 확인한 적이 없으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub os_patches: Option<crate::os_patch::OsPatchReport>,
    /// 켠 기밀 VM의 증명 재료(계획 106 §5.2 — 예상 measurement·host_data·펌웨어 해시·확인). VM을 켠 노드가 셈해 `running`과
    /// 함께 바뀔 때만 쓰고 QEMU가 없어지면 지운다(웹은 꺼진 VM에 "켜면 계산됨"). 없으면 쓰지 않는다. 옛 노드는 이 필드를 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub confidential: Option<crate::cvm::VmConfidentialStatus>,
    /// 무중단 이중화의 기록(계획 177). [`crate::ft::step`]을 거쳐 리비전 확인으로만 바꾼다. 없으면 쓰지 않는다. 옛 노드는 이 필드를
    /// 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ft: Option<crate::ft::FtStatus>,
    /// 부하 분산 프록시가 알린 모습(계획 178-2). 프록시 VM만, 없으면 쓰지 않는다. 옛 노드는 이 필드를 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub proxy: Option<crate::lb_proxy::LbProxyReport>,
}

impl VmStatus {
    /// 다른 클러스터와 주고받는 중인지(받는 쪽 예약 `incoming` 또는 보내는 쪽 `fleet_move`). 그동안 이 클러스터의 다른
    /// 동작(reconciler·HA·배치·비우기·균형·백업·예약 스냅샷·API)은 VM을 건드리지 않는다(계획 90 설계 §8.3 hold).
    pub fn fleet_held(&self) -> bool {
        self.phase == VmPhase::Incoming || self.incoming.is_some() || self.fleet_move.is_some()
    }

    /// HA를 켰지만 VM을 돌리는 노드가 아직 펜싱을 맡았다고 알리지 않았다(`ha.protect_pending`, 계획 135). 리더는 이 VM을
    /// HA가 아닌 것처럼 다룬다.
    pub fn ha_pending(&self) -> bool {
        self.ha
            .as_ref()
            .is_some_and(|ha| ha.protect_pending.is_some())
    }
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// 도는 QEMU의 하드웨어. CPU 토폴로지·메모리·펌웨어·머신은 켤 때 값이고, 핫플러그로 바뀐 것은 `layout`에 있다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RunningHardware {
    /// 켤 때의 토폴로지·모델·상한. 노드가 CPU 핫플러그를 못 하거나 핫플러그 배치 없이 켰으면 `max_vcpus`가 없다.
    pub cpu: CpuSpec,
    /// 켤 때의 메모리(`-m`, MiB)
    pub memory_mib: u32,
    pub firmware: Firmware,
    pub machine: MachineType,
    /// 핫플러그 배치. 없으면 핫플러그 없이 켠 VM이다(계획 54 전이나 업그레이드 중에 켬).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub layout: Option<HotplugLayout>,
    /// 지금 QEMU에 붙은 디스크(순번 = QEMU의 `disk{i}`). 실행 중 붙이고 떼기를 스펙과 견준다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub disks: Vec<DiskSpec>,
    /// 지금 QEMU에 붙은 NIC(순번 = QEMU의 `nic{i}`). 보안 그룹은 견주지 않는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub nics: Vec<NicSpec>,
    /// 지금 QEMU의 CD-ROM 드라이브와 매체(계획 57, 순번 = QEMU의 `cd{i}-dev`). 켤 때 스펙 그대로이고 매체를 바꾸면
    /// 핫플러그 Task가 고친다. 옛 노드는 이 필드를 무시한다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub cdroms: Vec<CdromSpec>,
    /// 켤 때 넣은 cloud-init 씨앗의 instance-id(계획 57). 없으면 씨앗 드라이브가 없다. 옛 노드는 이 필드를 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub cloud_init: Option<String>,
    /// 떼기를 요청했으나 게스트가 아직 내려 주지 않은 장치의 QEMU id(`disk{i}-dev`, `nic{i}`, `cpu{i}`). 디스크·NIC는
    /// `disks`·`nics`에 남아 있고 vCPU는 `layout.vcpus`에 들어 있으며, 다음 핫플러그 Task가 떼기를 마저 한다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub unplugging: Vec<String>,
    /// 다음 재시작 때 적용할 변경. 핫플러그 Task가 쓴다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub pending: Vec<PendingChange>,
    /// 켤 때 TPM을 달았다(계획 59). 거짓이면 쓰지 않아 옛 노드의 기록 그대로다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub tpm: bool,
    /// 켤 때 Secure Boot 펌웨어로 켰다(계획 59). 거짓이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub secure_boot: bool,
    /// 켤 때 게스트 에이전트 채널을 달았다(계획 59). 거짓이면 쓰지 않는다. 계획 59 전 노드의 기록에는 없으므로
    /// `ha.guest_watch`만 있는 VM은 거짓이어도 채널이 있을 수 있다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub guest_agent: bool,
    /// 켤 때 Orbivisor 게스트 에이전트 포트를 달았다(계획 96). 거짓이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub agent_port: bool,
    /// 켤 때 게스트 도구 CD 드라이브(`tools-dev`, 계획 96 §4.3)를 달았다. 매체를 뺀 뒤에도 드라이브는 이 QEMU에 남는다.
    /// 거짓이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub tools_cd: bool,
    /// 켤 때 실제로 쓴 CPU(계획 63: 해석된 모델·플래그). 없으면 계획 63 전 기록 = `cpu.model`대로 `host`·`max`로
    /// 켰다. 받는 쪽 마이그레이션은 이것을 그대로 쓴다. 옛 노드는 이 필드를 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub cpu_resolved: Option<ResolvedCpu>,
    /// 켤 때 정한 게스트 NUMA 모양·페이지·CPU 정책(계획 64). 없으면 계획 64 전 기록이거나 이 기능을 쓰지 않는 VM이다.
    /// 받는 쪽 마이그레이션은 이것을 그대로 쓴다. 옛 노드는 이 필드를 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub numa: Option<ResolvedNuma>,
    /// 켠 노드의 호스트 NUMA 노드·pCPU(계획 64). 묶는 VM에만 있고 `node`가 지금 노드와 다르면 낡은 기록이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub host_placement: Option<HostPlacement>,
    /// 켤 때 붙인 GPU(계획 94-4 — 켠 노드의 노드 할당기가 고른 장치, mdev UUID·VF). 비면 쓰지 않아 GPU 없는 VM의 기록이
    /// 그대로다. 작업자가 `VmStatus.gpus`로 옮기고, opld가 다시 떴을 때 실행 디렉터리의 기록에서 되살린다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub gpus: Vec<crate::gpu::GpuAssignment>,
    /// 켤 때 단 공유 폴더(계획 194 2부). 받는 쪽도 이대로 켜고, 스펙에서 떼어도 꺼질 때까지 쓴다. 비면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub shares: Vec<crate::share::VmShare>,
    /// 켤 때 빈 메모리 돌려주기 장치(`virtio-balloon-pci,free-page-reporting=on`, 계획 99 §4)를 달았다. 받는 쪽도 같은
    /// 장치로 켠다. 거짓이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub free_page_reporting: bool,
    /// 켤 때 노드가 크기를 바꿀 수 있는 벌룬(`deflate-on-oom=on`, 계획 188)을 달았다. 받는 쪽도 같은 장치로 켠다. 거짓이면
    /// 쓰지 않는다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub balloon: bool,
    /// 이 QEMU의 판(계획 143-4 — 켤 때 그 노드의 QEMU 판, 라이브로 옮긴 뒤에는 대상 노드의 판). 스케줄러가 더 옛 QEMU
    /// 노드로 옮기지 않는 데 쓴다. 없으면(옛 기록) 보지 않는다(받는 쪽이 다시 본다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub qemu_version: Option<String>,
}

/// 실행 중에 적용하지 못해 다음 재시작 때 적용할 변경 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PendingChange {
    /// `vcpus`, `cpu`, `cpu.max_vcpus`, `memory_mib`, `max_memory_mib`, `firmware`, `machine`, `tpm`,
    /// `secure_boot`, `guest_agent`, `numa`, `gpus`, `shares`
    pub field: String,
    /// 도는 값
    pub running: String,
    /// 스펙의 값
    pub wanted: String,
    pub reason: PendingReason,
    /// 이유의 자세한 설명(예: 실패한 까닭)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub detail: Option<String>,
}

/// 실행 중에 적용하지 못한 이유
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum PendingReason {
    /// 켤 때만 정해진다(CPU 토폴로지·모델·상한, 메모리 상한, 펌웨어, 머신).
    Restart,
    /// 이 노드나 이 VM의 배치가 못 한다(CPU 핫플러그·virtio-mem 없음, 핫플러그 없이 켬).
    Unsupported,
    /// 켤 때 정한 범위 밖이다(상한을 넘음, 켤 때보다 줄임).
    Limit,
    /// 해 봤으나 실패했다.
    Failed,
}

/// HA 재시작·옮기기 기록
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct VmHaStatus {
    /// 재시작 횟수를 넘겨 이 노드에서 다른 노드로 옮겨 달라는 요청. reconciler가 쓴다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub relocate_from: Option<Uuid>,
    /// 창 안에서 다른 노드로 옮긴 때(유닉스 초).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub relocations: Vec<u64>,
    /// 마지막으로 옮겨 떠난 노드. 그 노드로 되돌아가면 옮기기 한 번으로 센다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub relocated_from: Option<Uuid>,
    /// HA가 이 VM을 놓거나 옮기지 못한 이유.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
    /// HA가 이 VM을 놓지 못해 기다리는 까닭 코드(계획 94-5 — `insufficient_gpu`: 살아 있는 노드에 GPU 자리가 없음). 놓으면
    /// 지운다. 옛 노드는 이 칸을 무시한다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub waiting: Option<String>,
    /// HA 검사(`restart_elsewhere`)가 실패해 리더가 노드 `from`에 이 VM을 끄라고 한 요청. 그 노드가 QEMU를 강제로
    /// 끈 뒤 지우고 `relocate_from`을 쓴다. 옛 노드는 이 필드를 무시한다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub evict: Option<HaEvict>,
    /// 켜진 VM의 HA를 켰는데(계획 135) VM을 돌리는 노드가 아직 그 VM의 펜싱을 맡았다고 알리지 않았다(보호 준비 중). 값은
    /// 켤 때마다 API가 새로 만든 표다. 이 표가 있는 동안 리더는 VM을 HA가 아닌 것처럼 다룬다(다른 노드에서 켜지 않음 —
    /// 그 노드가 끊겨 HA인 줄 모르면 두 벌이 돈다). 노드는 리스가 살아 있고 watchdog를 연 뒤 status를 쓰며 지운다. 없으면
    /// 보호 중이다(계획 135 전부터 돌던 HA VM 포함). 옛 노드는 이 칸을 모르므로 기능 `ha-live-enable`이 모든 노드에 있을 때만 쓴다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub protect_pending: Option<Uuid>,
}

/// 리더가 노드에 VM을 끄라고 한 요청(HA 검사 `restart_elsewhere`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HaEvict {
    /// VM을 끌 노드
    pub from: Uuid,
    /// 실패한 검사의 이름
    pub check: String,
    pub reason: String,
    /// 요청한 때(유닉스 초)
    pub at: u64,
}

/// 진행 중인 라이브 마이그레이션: 대상 노드와 그 마이그레이션 Task
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MigrationStatus {
    pub node: Uuid,
    pub task: Uuid,
    /// 대상 노드로 복사하는 노드 로컬 풀의 디스크. VM이 대상 노드로 확정되면 적용된 것이 된다.
    /// 비면 빼고 쓰므로 공유 풀만의 마이그레이션은 기록이 옛 모양 그대로다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub disks: Vec<DiskMove>,
}

/// 마이그레이션이 복사하는 디스크 하나: 볼륨 `volume`을 대상 노드의 풀 `pool`에 `format`으로 만든다.
/// 원본 풀·형식은 볼륨 기록에 그대로 있다(확정 전에는 바꾸지 않는다).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DiskMove {
    pub volume: Uuid,
    pub pool: String,
    pub format: ImageFormat,
    /// 대상 노드에 이미 이 볼륨의 복제본이 있다(계획 55): 새로 만들지 않고 복제 뒤 바뀐 것만 보낸다. false면
    /// 빼고 써서 옛 노드도 읽는다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub existing: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// 예약 스냅샷이 실패한 이유. `code`는 거절한 API 오류의 code(`vm_busy` 등)이고, Task가 실패했으면
/// `task_failed`다. 옛 상태의 문자열은 `{ code: "unknown", message: <문자열> }`로 읽는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(from = "ScheduleErrorRepr")]
pub struct ScheduleError {
    pub code: String,
    pub message: String,
}

/// [`ScheduleError`]가 읽는 형식: 지금의 구조나 옛 문자열
#[derive(Deserialize)]
#[serde(untagged)]
enum ScheduleErrorRepr {
    Current { code: String, message: String },
    Old(String),
}

impl From<ScheduleErrorRepr> for ScheduleError {
    fn from(r: ScheduleErrorRepr) -> Self {
        match r {
            ScheduleErrorRepr::Current { code, message } => ScheduleError { code, message },
            ScheduleErrorRepr::Old(message) => ScheduleError {
                code: "unknown".into(),
                message,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum VmPhase {
    #[default]
    Stopped,
    Starting,
    Running,
    Stopping,
    Failed,
    /// 다른 노드로 라이브 마이그레이션 중이다(원본 QEMU가 아직 돈다).
    Migrating,
    /// 다른 클러스터에서 옮겨 오는 중이다(계획 90 설계 §8.3 — `status.incoming`의 예약). 확정 전에는 아직 이 클러스터의
    /// 것이 아니다: reconciler·HA·배치·비우기·균형·백업 작업·예약 스냅샷이 건드리지 않고 API 동작은 409 `vm_busy`다.
    /// 기능 상수 `fleet-migrate`가 모든 노드에 있을 때만 쓴다(옛 노드는 이 값을 풀지 못한다).
    Incoming,
}

/// `52:54:00:12:34:56` 형식의 MAC 주소.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(value_type = String))]
#[serde(try_from = "String", into = "String")]
pub struct MacAddr(pub [u8; 6]);

impl MacAddr {
    /// QEMU/KVM 관례 접두사 `52:54:00`에 난수 3바이트를 붙인 주소를 만든다.
    /// 난수가 24비트라 VM이 많으면 충돌할 수 있다. 호출자(API)는 클러스터 안에서 중복을 확인하고 다시 뽑는다.
    pub fn generate() -> Self {
        let r = Uuid::new_v4().into_bytes();
        MacAddr([0x52, 0x54, 0x00, r[0], r[1], r[2]])
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
#[error("invalid MAC address: {0}")]
pub struct MacParseError(String);

impl FromStr for MacAddr {
    type Err = MacParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || MacParseError(s.to_string());
        let mut bytes = [0u8; 6];
        let mut parts = s.split(':');
        for b in &mut bytes {
            let part = parts.next().ok_or_else(err)?;
            if part.len() != 2 || !part.bytes().all(|c| c.is_ascii_hexdigit()) {
                return Err(err());
            }
            *b = u8::from_str_radix(part, 16).map_err(|_| err())?;
        }
        if parts.next().is_some() {
            return Err(err());
        }
        Ok(MacAddr(bytes))
    }
}

impl fmt::Display for MacAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let b = self.0;
        write!(
            f,
            "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            b[0], b[1], b[2], b[3], b[4], b[5]
        )
    }
}

impl TryFrom<String> for MacAddr {
    type Error = MacParseError;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        s.parse()
    }
}

impl From<MacAddr> for String {
    fn from(m: MacAddr) -> String {
        m.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_json() -> serde_json::Value {
        serde_json::json!({
            "cpu": { "cores": 4 },
            "memory_mib": 8192,
            "machine": "q35",
            "disks": [ { "volume": "web-01-root", "bus": "virtio-blk", "boot_order": 1 } ],
            "nics": [ { "network": "lan", "model": "virtio" } ],
            "power": "running",
            "restart": "on-failure"
        })
    }

    fn sample() -> VmSpec {
        serde_json::from_value(sample_json()).unwrap()
    }

    /// 계획 194: 공유 폴더가 없으면 쓰지 않고(옛 노드가 푼다), 호스트와 메모리를 나누지 못하거나 두 노드에서 갈라지는 VM에는 붙이지 못한다.
    #[test]
    fn a_vm_without_shares_is_unchanged() {
        let mut spec = sample();
        assert!(serde_json::to_value(&spec).unwrap().get("shares").is_none());
        assert!(!spec.hardened_missing().contains(&"shares"));
        let mut json = sample_json();
        json["shares"] = serde_json::json!([{ "share": "docs", "tag": "docs", "read_only": true,
            "owner": { "uid": 1000, "gid": 1000 } }]);
        spec = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(&spec).unwrap()["shares"],
            json["shares"]
        );
        assert_eq!(spec.validate(), Ok(()));
        for list in [
            spec.hardened_missing(),
            spec.confidential_conflicts(),
            spec.ft_conflicts(),
            spec.container_conflicts(),
        ] {
            assert!(list.contains(&"shares"), "{list:?}");
        }
        spec.shares[0].tag = "Docs".into();
        assert!(matches!(
            spec.validate(),
            Err(ValidationError::Share(crate::share::ShareError::Tag(_)))
        ));
    }

    /// 계획 106 §2: `confidential`은 없으면 쓰지 않고(옛 노드가 푼다), `sev-snp`·`tdx`는 오가며, 모르는 값은 거절한다.
    #[test]
    fn confidential_is_omitted_when_unset_and_round_trips() {
        let spec = sample();
        assert_eq!(spec.confidential, None);
        assert!(
            serde_json::to_value(&spec)
                .unwrap()
                .get("confidential")
                .is_none()
        );
        for (name, tech) in [
            ("sev-snp", crate::cvm::CvmTech::SevSnp),
            ("tdx", crate::cvm::CvmTech::Tdx),
        ] {
            let mut json = sample_json();
            json["confidential"] = name.into();
            let spec: VmSpec = serde_json::from_value(json).unwrap();
            assert_eq!(spec.confidential, Some(tech));
            assert_eq!(serde_json::to_value(&spec).unwrap()["confidential"], name);
        }
        for bad in ["sev", "SEV-SNP", "auto"] {
            let mut json = sample_json();
            json["confidential"] = bad.into();
            assert!(serde_json::from_value::<VmSpec>(json).is_err(), "{bad}");
        }
    }

    /// 계획 106 §2: 기밀 VM과 함께 쓸 수 없는 칸 표 — 칸마다 하나씩, 모두(늘 같은 순서), 없음
    #[test]
    fn confidential_conflicts_table() {
        // 기본 스펙(q35·UEFI·host·핫플러그 없음)은 충돌이 없다. `confidential`과 상관없이 센다.
        assert!(sample().confidential_conflicts().is_empty());
        type Tweak = fn(&mut serde_json::Value);
        let cases: [(&str, Tweak); 12] = [
            ("machine", |j| j["machine"] = "virt".into()),
            ("firmware", |j| j["firmware"] = "bios".into()),
            ("secure_boot", |j| j["secure_boot"] = true.into()),
            ("tpm", |j| j["tpm"] = true.into()),
            ("gpus", |j| {
                j["gpus"] = serde_json::json!([{ "pool": "a100" }])
            }),
            ("hugepages", |j| j["hugepages"] = "2M".into()),
            ("max_memory_mib", |j| j["max_memory_mib"] = 16384.into()),
            ("max_vcpus", |j| j["cpu"]["max_vcpus"] = 8.into()),
            ("cpu", |j| j["cpu"]["model"] = "x86-64-v3".into()),
            ("cpu", |j| j["cpu"]["model"] = "cluster".into()),
            ("cpu", |j| j["cpu"]["flags"] = serde_json::json!(["+aes"])),
            ("numa_memory", |j| {
                j["numa"] = serde_json::json!({ "nodes": 2, "memory": "strict" })
            }),
        ];
        for (field, tweak) in cases {
            let mut json = sample_json();
            tweak(&mut json);
            let spec: VmSpec = serde_json::from_value(json).unwrap();
            assert_eq!(spec.confidential_conflicts(), [field], "{field}");
        }
        // 같은 값의 상한·vNUMA 모양만·전용 vCPU는 통과한다.
        let mut json = sample_json();
        json["max_memory_mib"] = 8192.into();
        json["cpu"]["max_vcpus"] = 4.into();
        json["cpu"]["policy"] = "dedicated".into();
        json["numa"] = serde_json::json!({ "nodes": 2 });
        json["cpu"]["sockets"] = 2.into();
        json["cpu"]["cores"] = 2.into();
        let ok: VmSpec = serde_json::from_value(json).unwrap();
        assert!(ok.confidential_conflicts().is_empty());
        // 모두
        let mut json = sample_json();
        json["machine"] = "virt".into();
        json["firmware"] = "bios".into();
        json["secure_boot"] = true.into();
        json["tpm"] = true.into();
        json["gpus"] = serde_json::json!([{ "pool": "a100" }]);
        json["hugepages"] = "1G".into();
        json["max_memory_mib"] = 16384.into();
        json["cpu"]["max_vcpus"] = 8.into();
        json["cpu"]["model"] = "max".into();
        json["numa"] = serde_json::json!({ "nodes": 1, "memory": "preferred" });
        json["confidential"] = "tdx".into();
        let all: VmSpec = serde_json::from_value(json).unwrap();
        assert_eq!(
            all.confidential_conflicts(),
            [
                "machine",
                "firmware",
                "secure_boot",
                "tpm",
                "gpus",
                "hugepages",
                "max_memory_mib",
                "max_vcpus",
                "cpu",
                "numa_memory"
            ]
        );
    }

    /// 계획 106 §2: 강화 + 기밀이면 launch measurement가 Secure Boot·TPM을 대신한다 — 펌웨어·암호화·GPU는 그대로 요구
    #[test]
    fn hardened_confidential_does_not_need_secure_boot_or_tpm() {
        let mut json = sample_json();
        json["hardened"] = true.into();
        json["confidential"] = "sev-snp".into();
        let spec: VmSpec = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(spec.hardened_missing(), ["encryption"]);
        json["firmware"] = "bios".into();
        json["gpus"] = serde_json::json!([{ "pool": "a100" }]);
        let bad: VmSpec = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(bad.hardened_missing(), ["firmware", "encryption", "gpus"]);
        json["firmware"] = "uefi".into();
        json["gpus"] = serde_json::json!([]);
        json["encryption"] = serde_json::json!({ "provider": "main", "kek_id": "kek-1" });
        let good: VmSpec = serde_json::from_value(json).unwrap();
        assert!(good.hardened_missing().is_empty());
        assert!(good.confidential_conflicts().is_empty());
    }

    /// 계획 104 §5: 강화 VM이 갖추지 못한 칸 표(늘 같은 순서). `hardened`는 거짓이면 쓰지 않아 옛 노드도 푼다.
    #[test]
    fn hardened_missing_lists_every_missing_field_in_order() {
        let spec = sample();
        assert!(
            serde_json::to_value(&spec)
                .unwrap()
                .get("hardened")
                .is_none()
        );
        // 기본 펌웨어는 UEFI다.
        assert_eq!(
            spec.hardened_missing(),
            ["secure_boot", "tpm", "encryption"]
        );
        let mut json = sample_json();
        json["firmware"] = "bios".into();
        json["gpus"] = serde_json::json!([{ "pool": "a100" }]);
        json["hardened"] = true.into();
        let bad: VmSpec = serde_json::from_value(json).unwrap();
        assert!(bad.hardened);
        assert_eq!(
            bad.hardened_missing(),
            ["firmware", "secure_boot", "tpm", "encryption", "gpus"]
        );
        let mut json = sample_json();
        json["secure_boot"] = true.into();
        json["tpm"] = true.into();
        json["encryption"] = serde_json::json!({ "provider": "main", "kek_id": "kek-1" });
        json["hardened"] = true.into();
        let good: VmSpec = serde_json::from_value(json.clone()).unwrap();
        assert!(good.hardened_missing().is_empty());
        assert_eq!(serde_json::to_value(&good).unwrap()["hardened"], true);
    }

    /// 계획 88: 새 디스크 칸을 쓰지 않는 스펙은 JSON이 그대로이고(옛 노드가 푼다), 쓰면 오간다. WWN은 문자열이다.
    #[test]
    fn disk_ids_are_omitted_when_unset_and_round_trip() {
        let spec = sample();
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(
            json["disks"][0],
            serde_json::json!({ "volume": "web-01-root", "bus": "virtio-blk", "boot_order": 1 })
        );
        assert!(json.get("scsi_controller").is_none());
        let mut with = spec;
        with.scsi_controller = true;
        with.disks[0].bus = DiskBus::Scsi;
        with.disks[0].serial = Some("ov0123".into());
        with.disks[0].wwn = Some(Wwn(0x5000_0000_0000_00ab));
        let json = serde_json::to_value(&with).unwrap();
        assert_eq!(json["disks"][0]["bus"], "scsi");
        assert_eq!(json["disks"][0]["serial"], "ov0123");
        assert_eq!(json["disks"][0]["wwn"], "0x50000000000000ab");
        assert_eq!(json["scsi_controller"], true);
        assert_eq!(serde_json::from_value::<VmSpec>(json).unwrap(), with);
    }

    #[test]
    fn wwn_parses_hex_with_or_without_prefix() {
        assert_eq!("0x5000000000000001".parse(), Ok(Wwn(0x5000_0000_0000_0001)));
        assert_eq!("0X5ABCDEF012345678".parse(), Ok(Wwn(0x5abc_def0_1234_5678)));
        assert_eq!("5abcdef012345678".parse(), Ok(Wwn(0x5abc_def0_1234_5678)));
        for bad in ["", "0x", "0x5000000000000000ff", "0xg", "-1"] {
            assert!(bad.parse::<Wwn>().is_err(), "{bad}");
        }
        // JSON 숫자는 받지 않는다(자바스크립트가 정밀도를 잃는다).
        assert!(serde_json::from_value::<Wwn>(serde_json::json!(5)).is_err());
        assert!(Wwn(0x5000_0000_0000_0000).is_naa5());
        assert!(!Wwn(0x6000_0000_0000_0000).is_naa5());
        assert!(!Wwn(1).is_naa5());
    }

    /// 계획 88: serial·WWN 검사 표
    #[test]
    fn disk_ids_are_validated() {
        let disk = |bus: DiskBus, serial: Option<&str>, wwn: Option<u64>| DiskSpec {
            shared: false,
            read_only: false,
            volume: format!("v{}", serial.unwrap_or("-")),
            bus,
            boot_order: None,
            serial: serial.map(str::to_string),
            wwn: wwn.map(Wwn),
        };
        let check = |disks: Vec<DiskSpec>| {
            let mut s = sample();
            s.disks = disks;
            s.validate()
        };
        let ok = 0x5000_0000_0000_0001;
        let long = "a".repeat(MAX_DISK_SERIAL);
        assert_eq!(
            check(vec![disk(DiskBus::Scsi, Some(&long), Some(ok))]),
            Ok(())
        );
        assert_eq!(
            check(vec![disk(DiskBus::VirtioBlk, Some("a.b_c-D9"), None)]),
            Ok(())
        );
        assert_eq!(
            check(vec![disk(DiskBus::Sata, Some("sata1"), None)]),
            Ok(())
        );
        assert_eq!(
            check(vec![disk(DiskBus::VirtioBlk, None, Some(ok))]),
            Ok(())
        );
        let too_long = "a".repeat(MAX_DISK_SERIAL + 1);
        for bad in ["", "a,b", "a b", "a/b", "한글", too_long.as_str()] {
            assert_eq!(
                check(vec![disk(DiskBus::Scsi, Some(bad), None)]),
                Err(ValidationError::DiskSerial(bad.into())),
                "{bad:?}"
            );
        }
        assert_eq!(
            check(vec![disk(DiskBus::Scsi, None, Some(0x6000_0000_0000_0001))]),
            Err(ValidationError::DiskWwn(Wwn(0x6000_0000_0000_0001)))
        );
        assert_eq!(
            check(vec![disk(DiskBus::Sata, Some("s"), Some(ok))]),
            Err(ValidationError::SataWwn("vs".into()))
        );
        assert_eq!(
            check(vec![
                disk(DiskBus::Scsi, Some("same"), Some(ok)),
                disk(DiskBus::VirtioBlk, Some("same"), None),
            ]),
            Err(ValidationError::DiskIdConflict("serial \"same\"".into()))
        );
        let e = check(vec![
            disk(DiskBus::Scsi, Some("a"), Some(ok)),
            disk(DiskBus::Scsi, Some("b"), Some(ok)),
        ])
        .unwrap_err();
        assert_eq!(
            e,
            ValidationError::DiskIdConflict("WWN 0x5000000000000001".into())
        );
        assert_eq!(
            e.to_string(),
            "disk WWN 0x5000000000000001 is used by more than one disk of the VM"
        );
        // scsi 디스크가 있거나 컨트롤러를 켜면 컨트롤러를 둔다.
        let mut s = sample();
        assert!(!s.wants_scsi_controller() && !s.uses_disk_ids());
        s.disks[0].bus = DiskBus::Scsi;
        assert!(s.wants_scsi_controller() && s.uses_disk_ids());
        let mut s = sample();
        s.scsi_controller = true;
        assert!(s.wants_scsi_controller() && s.uses_disk_ids());
        let mut s = sample();
        s.disks[0].serial = Some("x".into());
        assert!(!s.wants_scsi_controller() && s.uses_disk_ids());
    }

    #[test]
    fn arch_serializes_as_lowercase_and_pairs_with_machine() {
        assert_eq!(serde_json::to_value(Arch::X86_64).unwrap(), "x86_64");
        assert_eq!(serde_json::to_value(Arch::Aarch64).unwrap(), "aarch64");
        assert_eq!(
            serde_json::from_value::<Arch>(serde_json::json!("aarch64")).unwrap(),
            Arch::Aarch64
        );
        for arch in [Arch::X86_64, Arch::Aarch64] {
            assert_eq!(arch.machine().arch(), arch);
        }
        assert_eq!(MachineType::Q35.arch(), Arch::X86_64);
        assert_eq!(MachineType::Virt.arch(), Arch::Aarch64);
    }

    #[test]
    fn deserializes_with_defaults() {
        let spec = sample();
        assert_eq!(spec.cpu.sockets, 1);
        assert_eq!(spec.cpu.model, CpuModel::Host);
        assert_eq!(spec.firmware, Firmware::Uefi);
        assert_eq!(spec.disks[0].bus, DiskBus::VirtioBlk);
        assert_eq!(spec.nics[0].mac, None);
        assert_eq!(spec.power, PowerState::Running);
        assert_eq!(spec.restart, RestartPolicy::OnFailure);
        assert_eq!(spec.node, None);
        assert_eq!(spec.snapshot_schedule, None);
        assert_eq!(spec.ha, None);
    }

    #[test]
    fn rejects_unknown_fields() {
        let mut json = sample_json();
        json["memroy_mib"] = 1.into();
        assert!(serde_json::from_value::<VmSpec>(json).is_err());
    }

    #[test]
    fn round_trips_through_json() {
        let spec = sample();
        let back: VmSpec = serde_json::from_value(serde_json::to_value(&spec).unwrap()).unwrap();
        assert_eq!(back, spec);
    }

    #[test]
    fn validate_accepts_sample() {
        assert_eq!(sample().validate(), Ok(()));
    }

    #[test]
    fn validate_rejects_bad_values() {
        let mut s = sample();
        s.cpu.cores = 0;
        assert_eq!(s.validate(), Err(ValidationError::ZeroCores));

        let mut s = sample();
        s.cpu.sockets = 0;
        assert_eq!(s.validate(), Err(ValidationError::ZeroSockets));

        let mut s = sample();
        s.memory_mib = MIN_MEMORY_MIB - 1;
        assert_eq!(s.validate(), Err(ValidationError::TooLittleMemory));

        let mut s = sample();
        let mut second = s.disks[0].clone();
        second.volume = "data".into();
        s.disks.push(second);
        assert_eq!(s.validate(), Err(ValidationError::DuplicateBootOrder(1)));

        let mut s = sample();
        let mac: MacAddr = "01:00:5e:00:00:01".parse().unwrap();
        s.nics[0].mac = Some(mac);
        assert_eq!(s.validate(), Err(ValidationError::MulticastMac(mac)));

        let mut s = sample();
        let mac: MacAddr = "52:54:00:12:34:56".parse().unwrap();
        s.nics[0].mac = Some(mac);
        let mut second = s.nics[0].clone();
        second.network = "wan".into();
        s.nics.push(second);
        assert_eq!(s.validate(), Err(ValidationError::DuplicateMac(mac)));

        let mut s = sample();
        s.nics = vec![s.nics[0].clone(); MAX_NICS + 1];
        for nic in &mut s.nics {
            nic.mac = None;
        }
        assert_eq!(s.validate(), Err(ValidationError::TooManyNics));
    }

    /// 계획 139-1: NIC 큐는 1~16, 둘 이상은 virtio만, VM 최대 vCPU(`max_vcpus`가 있으면 그것) 이하. 없거나 1이면 쓰지 않는다.
    #[test]
    fn nic_queues() {
        let mut s = sample();
        s.cpu.sockets = 1;
        s.cpu.cores = 4;
        s.nics.truncate(1);
        let with = |q: u8, model: NicModel| {
            let mut s = s.clone();
            s.nics[0].queues = Some(q);
            s.nics[0].model = model;
            s.validate()
        };
        assert_eq!(with(1, NicModel::Virtio), Ok(()));
        assert_eq!(with(1, NicModel::E1000e), Ok(()));
        assert_eq!(with(4, NicModel::Virtio), Ok(()));
        for (q, model) in [
            (0, NicModel::Virtio),
            (5, NicModel::Virtio),
            (17, NicModel::Virtio),
            (2, NicModel::E1000e),
        ] {
            assert!(
                matches!(with(q, model), Err(ValidationError::NicQueues(0, _))),
                "{q} {model:?}"
            );
        }
        s.cpu.max_vcpus = Some(16);
        s.nics[0].queues = Some(16);
        assert_eq!(s.validate(), Ok(()));

        // 없음은 쓰지 않아 옛 모양 그대로, 있으면 `queues`
        let mut nic = s.nics[0].clone();
        nic.queues = None;
        assert!(serde_json::to_value(&nic).unwrap().get("queues").is_none());
        nic.queues = Some(4);
        assert_eq!(serde_json::to_value(&nic).unwrap()["queues"], 4);
    }

    #[test]
    fn validate_checks_nic_security_groups() {
        let with_groups = |groups: &[&str]| {
            let mut s = sample();
            let mut second = s.nics[0].clone();
            second.network = "wan".into();
            second.security_groups = groups.iter().map(|g| g.to_string()).collect();
            s.nics.push(second);
            s.validate()
        };
        assert_eq!(with_groups(&[]), Ok(()));
        let eight: Vec<String> = (0..MAX_NIC_SECURITY_GROUPS)
            .map(|i| format!("g{i}"))
            .collect();
        let eight: Vec<&str> = eight.iter().map(String::as_str).collect();
        assert_eq!(with_groups(&eight), Ok(()));
        let mut nine = eight.clone();
        nine.push("g8");
        assert_eq!(
            with_groups(&nine),
            Err(ValidationError::TooManySecurityGroups(1))
        );
        assert_eq!(
            with_groups(&["web", "ssh", "web"]),
            Err(ValidationError::DuplicateSecurityGroup(1, "web".into()))
        );
        assert_eq!(
            ValidationError::DuplicateSecurityGroup(1, "web".into()).to_string(),
            "nics[1]: security group \"web\" is listed more than once"
        );
        // 다른 NIC에 같은 그룹을 거는 것은 된다.
        let mut s = sample();
        s.nics[0].security_groups = vec!["web".into()];
        let mut second = s.nics[0].clone();
        second.network = "wan".into();
        s.nics.push(second);
        assert_eq!(s.validate(), Ok(()));
    }

    #[test]
    fn has_simple_firewall_when_a_simple_nic_has_groups() {
        let sdn = crate::resource::Resource::new(
            "tenant",
            serde_json::from_value::<crate::network::NetworkSpec>(serde_json::json!({"sdn": {}}))
                .unwrap(),
        );
        let networks = [sdn];
        let mut s = sample();
        assert!(!s.has_simple_firewall(&networks));
        let mut second = s.nics[0].clone();
        second.security_groups = vec!["web".into()];
        s.nics.push(second.clone());
        // 모르는 네트워크(여기서는 sample의 네트워크)는 단순 NIC다.
        assert!(s.has_simple_firewall(&networks));
        // SDN NIC의 그룹은 OVN이 집행한다.
        s.nics[1].network = "tenant".into();
        assert!(!s.has_simple_firewall(&networks));
        // 계획 107 §6: 그룹이 없어도 주소가 있는 단순 NIC는 포트 보안을 건다. SDN NIC의 주소는 OVN 포트 보안이다.
        s.nics[1].ips = vec!["10.0.0.5".parse().unwrap()];
        assert!(!s.has_simple_firewall(&networks));
        s.nics[0].ips = vec!["10.0.0.6".parse().unwrap()];
        assert!(s.has_simple_firewall(&networks));
    }

    /// 계획 107 §5.3: 내장 DHCP NIC — 커널 네트워크의 DHCP 서브넷 주소만. 모르는 네트워크·SDN·DHCP 끔은 아님.
    #[test]
    fn has_kernel_dhcp_for_kernel_dhcp_subnets() {
        let net = |name: &str, json: serde_json::Value| {
            crate::resource::Resource::new(
                name,
                serde_json::from_value::<crate::network::NetworkSpec>(json).unwrap(),
            )
        };
        let networks = [
            net(
                "lan",
                serde_json::json!({"bridge": "vmbr0", "subnets": [{"cidr": "10.0.0.0/24"}]}),
            ),
            net(
                "fixed",
                serde_json::json!({"bridge": "vmbr0", "subnets": [{"cidr": "10.0.0.0/24", "dhcp": false}]}),
            ),
            net(
                "tenant",
                serde_json::json!({"sdn": {}, "subnets": [{"cidr": "10.0.0.0/24"}]}),
            ),
        ];
        let mut s = sample();
        s.nics[0].ips = vec!["10.0.0.5".parse().unwrap()];
        for (network, want) in [
            ("lan", true),
            ("fixed", false),
            ("tenant", false),
            ("gone", false),
        ] {
            s.nics[0].network = network.into();
            assert_eq!(s.has_kernel_dhcp(&networks), want, "{network}");
        }
        s.nics[0].network = "lan".into();
        s.nics[0].ips.clear();
        assert!(!s.has_kernel_dhcp(&networks));
    }

    #[test]
    fn kernel_nics_with_addresses_need_the_firewall_and_maybe_kernel_dhcp() {
        let net = |name: &str, spec: serde_json::Value| {
            crate::resource::Resource::new(
                name,
                serde_json::from_value::<crate::network::NetworkSpec>(spec).unwrap(),
            )
        };
        let networks = [
            net(
                "tenant",
                serde_json::json!({"sdn": {}, "subnets": [{"cidr": "10.1.0.0/24"}]}),
            ),
            net(
                "lan",
                serde_json::json!({"bridge": "vmbr0", "subnets": [{"cidr": "10.2.0.0/24", "dhcp": false}]}),
            ),
            net(
                "iso",
                serde_json::json!({"vxlan": {"vni": 7}, "subnets": [{"cidr": "10.3.0.0/24"}, {"cidr": "fd00::/64"}]}),
            ),
        ];
        let mut s = sample();
        let on = |s: &mut VmSpec, network: &str, ips: &[&str]| {
            s.nics[0].network = network.into();
            s.nics[0].ips = ips.iter().map(|ip| ip.parse().unwrap()).collect();
        };
        // 주소 없는 커널 NIC·SDN NIC는 방화벽도 내장 DHCP도 필요 없다.
        on(&mut s, "iso", &[]);
        assert!(!s.has_simple_firewall(&networks) && !s.has_kernel_dhcp(&networks));
        on(&mut s, "tenant", &["10.1.0.5"]);
        assert!(!s.has_simple_firewall(&networks) && !s.has_kernel_dhcp(&networks));
        // 고정 서브넷: 방화벽만
        on(&mut s, "lan", &["10.2.0.5"]);
        assert!(s.has_simple_firewall(&networks) && !s.has_kernel_dhcp(&networks));
        // DHCP 서브넷(IPv4 기본 참): 둘 다. IPv6 주소만이면 내장 DHCP는 없다.
        on(&mut s, "iso", &["10.3.0.5", "fd00::5"]);
        assert!(s.has_simple_firewall(&networks) && s.has_kernel_dhcp(&networks));
        on(&mut s, "iso", &["fd00::5"]);
        assert!(s.has_simple_firewall(&networks) && !s.has_kernel_dhcp(&networks));
    }

    #[test]
    fn has_simple_qos_only_for_rates_on_simple_tap_nics() {
        let sdn = crate::resource::Resource::new(
            "tenant",
            serde_json::from_value::<crate::network::NetworkSpec>(serde_json::json!({"sdn": {}}))
                .unwrap(),
        );
        let networks = [sdn];
        let mut s = sample();
        assert!(!s.has_simple_qos(&networks));
        // DSCP만은 tc가 할 일이 없다.
        s.nics[0].qos = Some(crate::qos::NicQos {
            dscp: Some(46),
            ..Default::default()
        });
        assert!(!s.has_simple_qos(&networks));
        s.nics[0].qos = Some(crate::qos::NicQos {
            in_mbps: Some(10),
            ..Default::default()
        });
        assert!(s.has_simple_qos(&networks));
        // SDN NIC는 OVN이, user NIC는 tap이 없다.
        for network in ["tenant", "user"] {
            s.nics[0].network = network.into();
            assert!(!s.has_simple_qos(&networks), "{network}");
        }
    }

    #[test]
    fn nic_security_groups_default_empty_and_are_omitted() {
        // 옛 NIC JSON은 그대로 읽고 그대로 쓴다.
        let old = serde_json::json!({ "network": "lan", "model": "virtio", "mac": null });
        let nic: NicSpec = serde_json::from_value(old.clone()).unwrap();
        assert!(nic.security_groups.is_empty());
        assert_eq!(serde_json::to_value(&nic).unwrap(), old);

        let json = serde_json::json!({
            "network": "lan",
            "model": "virtio",
            "mac": null,
            "security_groups": ["web", "ssh"]
        });
        let nic: NicSpec = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(nic.security_groups, ["web", "ssh"]);
        assert_eq!(serde_json::to_value(&nic).unwrap(), json);
    }

    #[test]
    fn status_missing_fields_default() {
        let st: VmStatus = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(st, VmStatus::default());
        assert_eq!(st.snapshot, None);
        assert_eq!(st.schedule_error, None);
        assert_eq!(st.migration, None);
        assert_eq!(st.firmware_node, None);
    }

    #[test]
    fn firmware_node_is_written_only_when_known() {
        let json = serde_json::to_value(VmStatus::default()).unwrap();
        assert!(json.get("firmware_node").is_none(), "{json}");
        let node = Uuid::now_v7();
        let st = VmStatus {
            firmware_node: Some(node),
            ..Default::default()
        };
        let json = serde_json::to_value(&st).unwrap();
        assert_eq!(json["firmware_node"], serde_json::json!(node));
        assert_eq!(serde_json::from_value::<VmStatus>(json).unwrap(), st);
    }

    #[test]
    fn migration_status_is_written_only_while_migrating() {
        // 마이그레이션이 없으면 필드를 빼고 쓴다.
        let json = serde_json::to_value(VmStatus::default()).unwrap();
        assert!(json.get("migration").is_none(), "{json}");
        let st = VmStatus {
            phase: VmPhase::Migrating,
            migration: Some(MigrationStatus {
                node: Uuid::now_v7(),
                task: Uuid::now_v7(),
                disks: vec![],
            }),
            ..Default::default()
        };
        let m = st.migration.clone().unwrap();
        let json = serde_json::to_value(&st).unwrap();
        assert_eq!(json["phase"], "migrating");
        // 복사할 디스크가 없으면 disks를 빼고 쓴다(옛 모양).
        assert_eq!(
            json["migration"],
            serde_json::json!({ "node": m.node, "task": m.task })
        );
        assert_eq!(serde_json::from_value::<VmStatus>(json).unwrap(), st);
    }

    #[test]
    fn migration_status_carries_the_disk_moves() {
        let volume = Uuid::now_v7();
        let m = MigrationStatus {
            node: Uuid::now_v7(),
            task: Uuid::now_v7(),
            disks: vec![DiskMove {
                volume,
                pool: "fast".into(),
                format: ImageFormat::Raw,
                existing: false,
            }],
        };
        let json = serde_json::to_value(&m).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "node": m.node,
                "task": m.task,
                "disks": [{ "volume": volume, "pool": "fast", "format": "raw" }]
            })
        );
        assert_eq!(serde_json::from_value::<MigrationStatus>(json).unwrap(), m);
    }

    /// 복제본이 있는 디스크(`existing`)만 그 표시를 쓰고, 없으면 옛 모양 그대로다.
    #[test]
    fn disk_moves_mark_existing_replicas_only_when_set() {
        let volume = Uuid::now_v7();
        let old = serde_json::json!({ "volume": volume, "pool": "b", "format": "qcow2" });
        let m: DiskMove = serde_json::from_value(old.clone()).unwrap();
        assert!(!m.existing);
        assert_eq!(serde_json::to_value(&m).unwrap(), old);
        let m = DiskMove {
            existing: true,
            ..m
        };
        let json = serde_json::to_value(&m).unwrap();
        assert_eq!(json["existing"], true);
        assert_eq!(serde_json::from_value::<DiskMove>(json).unwrap(), m);
    }

    #[test]
    fn schedule_error_reads_old_string_and_writes_structure() {
        let e = ScheduleError {
            code: "vm_busy".into(),
            message: "VM web is busy".into(),
        };
        let json = serde_json::to_value(&e).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "code": "vm_busy", "message": "VM web is busy" })
        );
        assert_eq!(serde_json::from_value::<ScheduleError>(json).unwrap(), e);
        // 옛 상태는 문자열이었다. code를 모르므로 unknown으로 읽는다.
        let st: VmStatus =
            serde_json::from_value(serde_json::json!({ "schedule_error": "VM web is busy" }))
                .unwrap();
        assert_eq!(
            st.schedule_error,
            Some(ScheduleError {
                code: "unknown".into(),
                message: "VM web is busy".into(),
            })
        );
        assert_eq!(
            serde_json::to_value(&st).unwrap()["schedule_error"],
            serde_json::json!({ "code": "unknown", "message": "VM web is busy" })
        );
    }

    // 이 계획 전(bf40f46)에 쓴 VM의 JSON 그대로.
    const OLD_VM_JSON: &str = r#"{"cpu":{"sockets":1,"cores":4,"model":"host"},"memory_mib":8192,"firmware":"uefi","machine":"q35","disks":[{"volume":"web-01-root","bus":"virtio-blk","boot_order":1}],"nics":[{"network":"lan","model":"virtio","mac":"52:54:00:12:34:56"}],"power":"running","restart":"on-failure","node":"0193a6f2-7c4e-7d1a-9b3e-2f4c5d6e7f80","snapshot_schedule":null,"ha":false}"#;

    #[test]
    fn ha_reads_old_bools() {
        let mut json = sample_json();
        json["ha"] = false.into();
        assert_eq!(
            serde_json::from_value::<VmSpec>(json.clone()).unwrap().ha,
            None
        );
        json["ha"] = true.into();
        assert_eq!(
            serde_json::from_value::<VmSpec>(json).unwrap().ha,
            Some(VmHa::default())
        );
        // 필드가 없으면 HA가 아니다.
        assert_eq!(sample().ha, None);
    }

    #[test]
    fn old_vm_json_round_trips_byte_for_byte() {
        let spec: VmSpec = serde_json::from_str(OLD_VM_JSON).unwrap();
        assert_eq!(spec.ha, None);
        assert_eq!(serde_json::to_string(&spec).unwrap(), OLD_VM_JSON);
        let old_ha = OLD_VM_JSON.replace(r#""ha":false"#, r#""ha":true"#);
        let spec: VmSpec = serde_json::from_str(&old_ha).unwrap();
        assert_eq!(spec.ha, Some(VmHa::default()));
        assert_eq!(serde_json::to_string(&spec).unwrap(), old_ha);
    }

    /// `placement`가 없으면 옛 VM 그대로 쓰고, 있으면 왕복한다. `{}`은 고정하지 않음이고 모르는 키는 거절한다.
    #[test]
    fn placement_is_written_only_when_set() {
        let spec: VmSpec = serde_json::from_str(OLD_VM_JSON).unwrap();
        assert_eq!(spec.placement, None);
        assert!(!spec.pinned());
        assert_eq!(serde_json::to_string(&spec).unwrap(), OLD_VM_JSON);

        let mut json = sample_json();
        json["placement"] = serde_json::json!({ "pinned": true });
        let spec: VmSpec = serde_json::from_value(json.clone()).unwrap();
        assert!(spec.pinned());
        let back = serde_json::to_value(&spec).unwrap();
        assert_eq!(back["placement"], serde_json::json!({ "pinned": true }));
        assert_eq!(serde_json::from_value::<VmSpec>(back).unwrap(), spec);

        json["placement"] = serde_json::json!({});
        let spec: VmSpec = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(
            spec.placement,
            Some(VmPlacement {
                pinned: false,
                ..Default::default()
            })
        );
        assert!(!spec.pinned());
        json["placement"] = serde_json::json!({ "pinned": true, "weight": 1 });
        assert!(serde_json::from_value::<VmSpec>(json).is_err());
    }

    /// 계획 62: 폴더가 없으면(루트) 옛 VM 그대로 쓰고, 있으면 왕복한다.
    #[test]
    fn folder_is_written_only_when_set() {
        let spec: VmSpec = serde_json::from_str(OLD_VM_JSON).unwrap();
        assert_eq!(spec.folder, None);
        assert_eq!(serde_json::to_string(&spec).unwrap(), OLD_VM_JSON);
        let folder = Uuid::from_u128(7);
        let mut json = sample_json();
        json["folder"] = serde_json::json!(folder.to_string());
        let spec: VmSpec = serde_json::from_value(json).unwrap();
        assert_eq!(spec.folder, Some(folder));
        let back = serde_json::to_value(&spec).unwrap();
        assert_eq!(back["folder"], folder.to_string());
        assert_eq!(serde_json::from_value::<VmSpec>(back).unwrap(), spec);
    }

    /// 복제 대상이 없으면 옛 VM 그대로 쓰고, 있으면 왕복한다(주기 기본 `*/15`).
    #[test]
    fn replication_is_written_only_when_set() {
        let spec: VmSpec = serde_json::from_str(OLD_VM_JSON).unwrap();
        assert!(spec.replication.is_empty());
        assert_eq!(serde_json::to_string(&spec).unwrap(), OLD_VM_JSON);

        let node = Uuid::now_v7();
        let mut json = sample_json();
        json["replication"] = serde_json::json!([{ "node": node, "pool": "b" }]);
        let spec: VmSpec = serde_json::from_value(json).unwrap();
        assert_eq!(
            spec.replication,
            [ReplicationTarget {
                node,
                schedule: "*/15".into(),
                pool: Some("b".into()),
            }]
        );
        let back = serde_json::to_value(&spec).unwrap();
        assert_eq!(
            back["replication"],
            serde_json::json!([{ "node": node, "schedule": "*/15", "pool": "b" }])
        );
        assert_eq!(serde_json::from_value::<VmSpec>(back).unwrap(), spec);
    }

    #[test]
    fn validate_checks_replication_targets() {
        let target = |node: Uuid, schedule: &str| ReplicationTarget {
            node,
            schedule: schedule.into(),
            pool: None,
        };
        let (a, b, c, d) = (
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
        );
        let mut s = sample();
        s.replication = vec![target(a, "*/1"), target(b, "*/1440"), target(c, "*/15")];
        assert_eq!(s.validate(), Ok(()));

        s.replication.push(target(d, "*/15"));
        assert_eq!(s.validate(), Err(ValidationError::ReplicationTargets));
        assert_eq!(
            s.validate().unwrap_err().to_string(),
            "replication: at most 3 targets"
        );

        s.replication = vec![target(a, "*/5"), target(a, "*/10")];
        assert_eq!(s.validate(), Err(ValidationError::ReplicationDuplicate(a)));
        assert_eq!(
            s.validate().unwrap_err().to_string(),
            format!("replication: node {a} is listed twice")
        );

        for bad in ["*/0", "15", "*/1441"] {
            s.replication = vec![target(a, bad)];
            assert_eq!(s.validate(), Err(ValidationError::ReplicationSchedule));
            assert_eq!(
                s.validate().unwrap_err().to_string(),
                "replication schedule must look like */N with N minutes from 1 to 1440"
            );
        }

        s.replication = vec![target(a, "*/15")];
        s.node = Some(a);
        assert_eq!(s.validate(), Err(ValidationError::ReplicationOwnNode));
        assert_eq!(
            s.validate().unwrap_err().to_string(),
            "replication target cannot be the VM's own node"
        );
        s.node = Some(b);
        assert_eq!(s.validate(), Ok(()));
    }

    /// 복제 상태가 없으면 옛 상태 그대로 쓰고, 있으면 왕복한다.
    #[test]
    fn status_replication_is_written_only_when_set() {
        let json = serde_json::to_value(VmStatus::default()).unwrap();
        assert!(json.get("replication").is_none(), "{json}");
        let st = VmStatus {
            replication: vec![ReplicaStatus::pending(Uuid::now_v7())],
            ..Default::default()
        };
        let json = serde_json::to_value(&st).unwrap();
        assert_eq!(json["replication"][0]["state"], "pending");
        assert_eq!(serde_json::from_value::<VmStatus>(json).unwrap(), st);
    }

    /// 복제본으로 한 HA 복구 기록은 없으면 쓰지 않고, 있으면 왕복한다.
    #[test]
    fn status_last_recovery_is_written_only_when_set() {
        let json = serde_json::to_value(VmStatus::default()).unwrap();
        assert!(json.get("last_recovery").is_none(), "{json}");
        let (from, node) = (Uuid::now_v7(), Uuid::now_v7());
        let st = VmStatus {
            last_recovery: Some(crate::replication::ReplicaRecovery {
                from,
                node,
                synced_at: 100,
                at: 200,
            }),
            ..Default::default()
        };
        let json = serde_json::to_value(&st).unwrap();
        assert_eq!(
            json["last_recovery"],
            serde_json::json!({ "from": from, "node": node, "synced_at": 100, "at": 200 })
        );
        assert_eq!(serde_json::from_value::<VmStatus>(json).unwrap(), st);
    }

    #[test]
    fn ha_writes_none_as_false_and_default_as_true() {
        let mut spec = sample();
        assert_eq!(serde_json::to_value(&spec).unwrap()["ha"], false);
        spec.ha = Some(VmHa::default());
        assert_eq!(serde_json::to_value(&spec).unwrap()["ha"], true);
    }

    #[test]
    fn ha_policy_object_round_trips() {
        let mut spec = sample();
        spec.ha = Some(VmHa {
            state: HaState::Stopped,
            group: Some("rack-a".into()),
            max_restart: 3,
            max_relocate: 0,
            ..Default::default()
        });
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(
            json["ha"],
            serde_json::json!({
                "state": "stopped",
                "group": "rack-a",
                "max_restart": 3,
                "max_relocate": 0
            })
        );
        assert_eq!(serde_json::from_value::<VmSpec>(json).unwrap(), spec);

        // 기본과 하나만 달라도 객체로 쓴다. 그룹이 없으면 빼고 쓴다.
        spec.ha = Some(VmHa {
            state: HaState::Ignored,
            ..Default::default()
        });
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(
            json["ha"],
            serde_json::json!({ "state": "ignored", "max_restart": 1, "max_relocate": 1 })
        );
        assert_eq!(serde_json::from_value::<VmSpec>(json).unwrap(), spec);
    }

    #[test]
    fn ha_object_fills_missing_fields_and_rejects_unknown() {
        let mut json = sample_json();
        json["ha"] = serde_json::json!({ "group": "g" });
        assert_eq!(
            serde_json::from_value::<VmSpec>(json.clone()).unwrap().ha,
            Some(VmHa {
                group: Some("g".into()),
                ..Default::default()
            })
        );
        // 빈 객체는 기본 정책이고 다시 쓰면 true다.
        json["ha"] = serde_json::json!({});
        let spec: VmSpec = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(spec.ha, Some(VmHa::default()));
        assert_eq!(serde_json::to_value(&spec).unwrap()["ha"], true);

        for bad in [
            serde_json::json!({ "state": "started", "weight": 1 }),
            serde_json::json!({ "guest_watch": { "timeout_secs": 60, "interval": 5 } }),
            serde_json::json!({ "priority": "high" }),
            serde_json::json!({ "state": "paused" }),
            serde_json::json!("yes"),
            serde_json::json!(1),
            serde_json::Value::Null,
        ] {
            json["ha"] = bad.clone();
            assert!(
                serde_json::from_value::<VmSpec>(json.clone()).is_err(),
                "{bad} should be rejected"
            );
        }
    }

    /// 계획 50 노드가 쓴 그룹 정책 객체는 바이트까지 그대로 읽고 쓴다(새 필드가 기본값이면 쓰지 않는다).
    #[test]
    fn plan50_policy_object_round_trips_byte_for_byte() {
        let old = OLD_VM_JSON.replace(
            r#""ha":false"#,
            r#""ha":{"state":"started","group":"rack-a","max_restart":1,"max_relocate":1}"#,
        );
        let spec: VmSpec = serde_json::from_str(&old).unwrap();
        let ha = spec.ha.clone().unwrap();
        assert_eq!(ha.priority, DEFAULT_HA_PRIORITY);
        assert_eq!(ha.guest_watch, None);
        assert!(!ha.uses_fast_ha());
        assert_eq!(serde_json::to_string(&spec).unwrap(), old);
    }

    /// 우선순위·게스트 감시는 기본이 아니면 객체에 나타나고 다시 읽힌다. 기본 정책은 그대로 `true`다.
    #[test]
    fn priority_and_guest_watch_are_written_only_when_set() {
        let mut spec = sample();
        spec.ha = Some(VmHa {
            priority: DEFAULT_HA_PRIORITY,
            guest_watch: None,
            ..Default::default()
        });
        assert_eq!(serde_json::to_value(&spec).unwrap()["ha"], true);

        spec.ha = Some(VmHa {
            priority: 80,
            ..Default::default()
        });
        assert!(spec.ha.as_ref().unwrap().uses_fast_ha());
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(
            json["ha"],
            serde_json::json!({ "state": "started", "max_restart": 1, "max_relocate": 1, "priority": 80 })
        );
        assert_eq!(serde_json::from_value::<VmSpec>(json).unwrap(), spec);

        spec.ha = Some(VmHa {
            guest_watch: Some(GuestWatch {
                timeout_secs: 120,
                ..Default::default()
            }),
            ..Default::default()
        });
        assert!(spec.ha.as_ref().unwrap().uses_fast_ha());
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(
            json["ha"],
            serde_json::json!({
                "state": "started",
                "max_restart": 1,
                "max_relocate": 1,
                "guest_watch": { "timeout_secs": 120 }
            })
        );
        assert_eq!(serde_json::from_value::<VmSpec>(json).unwrap(), spec);

        // 빈 감시 객체는 기본 60초다.
        let mut json = sample_json();
        json["ha"] = serde_json::json!({ "guest_watch": {} });
        let ha = serde_json::from_value::<VmSpec>(json).unwrap().ha.unwrap();
        assert_eq!(ha.guest_watch, Some(GuestWatch::default()));
    }

    /// 계획 158: 모드가 기본이면 쓰지 않아 옛 노드의 정책과 같고, `app`은 나타나고 다시 읽힌다. 모르는 모드는 거절한다.
    #[test]
    fn guest_watch_mode_is_written_only_for_app() {
        let old = serde_json::json!({ "timeout_secs": 60 });
        let watch: GuestWatch = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(watch.mode, GuestWatchMode::Agent);
        assert_eq!(serde_json::to_value(watch).unwrap(), old);
        let app = serde_json::json!({ "timeout_secs": 60, "mode": "app" });
        let watch: GuestWatch = serde_json::from_value(app.clone()).unwrap();
        assert_eq!(serde_json::to_value(watch).unwrap(), app);
        let ha = |guest_watch| VmHa {
            guest_watch,
            ..Default::default()
        };
        assert!(ha(Some(watch)).watches_app());
        assert!(!ha(Some(GuestWatch::default())).watches_app());
        assert!(!ha(None).watches_app());
        let bad = serde_json::json!({ "mode": "os" });
        assert!(serde_json::from_value::<GuestWatch>(bad).is_err());
    }

    /// 핫플러그 상한이 없으면 옛 VM 그대로 쓰고, 있으면 왕복한다. 소켓·모델을 뺀 CPU 객체도 읽는다.
    #[test]
    fn hotplug_maximums_are_written_only_when_set() {
        let spec: VmSpec = serde_json::from_str(OLD_VM_JSON).unwrap();
        assert_eq!((spec.cpu.max_vcpus, spec.max_memory_mib), (None, None));
        assert_eq!(serde_json::to_string(&spec).unwrap(), OLD_VM_JSON);

        let cpu: CpuSpec =
            serde_json::from_value(serde_json::json!({ "cores": 2, "max_vcpus": 8 })).unwrap();
        assert_eq!(
            cpu,
            CpuSpec {
                emulator: None,
                policy: Default::default(),
                thread_policy: None,
                flags: Vec::new(),
                sockets: 1,
                cores: 2,
                model: CpuModel::Host,
                max_vcpus: Some(8),
            }
        );
        assert_eq!((cpu.vcpus(), cpu.max()), (2, 8));
        let mut json = sample_json();
        json["cpu"] = serde_json::json!({ "cores": 2, "max_vcpus": 8 });
        json["max_memory_mib"] = 16384.into();
        let spec: VmSpec = serde_json::from_value(json).unwrap();
        assert_eq!(spec.max_memory_mib, Some(16384));
        let back = serde_json::to_value(&spec).unwrap();
        assert_eq!(back["cpu"]["max_vcpus"], 8);
        assert_eq!(back["max_memory_mib"], 16384);
        assert_eq!(serde_json::from_value::<VmSpec>(back).unwrap(), spec);
        assert!(
            serde_json::from_value::<CpuSpec>(serde_json::json!({ "cores": 2, "max_cpus": 8 }))
                .is_err()
        );
    }

    #[test]
    fn validate_checks_hotplug_maximums() {
        let with_cpu = |sockets, cores, max| {
            let mut s = sample();
            s.cpu.sockets = sockets;
            s.cpu.cores = cores;
            s.cpu.max_vcpus = Some(max);
            s.validate()
        };
        assert_eq!(with_cpu(1, 4, 4), Ok(()));
        assert_eq!(with_cpu(2, 2, MAX_VCPUS), Ok(()));
        assert_eq!(with_cpu(2, 2, 3), Err(ValidationError::MaxVcpusBelow(4)));
        assert_eq!(with_cpu(2, 2, 6), Ok(()));
        assert_eq!(with_cpu(2, 2, 7), Err(ValidationError::MaxVcpusSockets));
        assert_eq!(
            with_cpu(1, 2, MAX_VCPUS + 1),
            Err(ValidationError::MaxVcpusTooMany)
        );
        assert_eq!(
            ValidationError::MaxVcpusBelow(4).to_string(),
            "cpu.max_vcpus must be at least cpu.sockets × cpu.cores (4)"
        );
        assert_eq!(
            ValidationError::MaxVcpusSockets.to_string(),
            "cpu.max_vcpus must be a multiple of cpu.sockets"
        );
        assert_eq!(
            ValidationError::MaxVcpusTooMany.to_string(),
            "cpu.max_vcpus must be at most 256"
        );

        let with_memory = |memory, max| {
            let mut s = sample();
            s.memory_mib = memory;
            s.max_memory_mib = Some(max);
            s.validate()
        };
        assert_eq!(with_memory(4096, 4096), Ok(()));
        assert_eq!(with_memory(4096, MAX_HOTPLUG_MEMORY_MIB), Ok(()));
        assert_eq!(
            with_memory(4096, 3968),
            Err(ValidationError::MaxMemoryBelow)
        );
        assert_eq!(
            with_memory(4096, MAX_HOTPLUG_MEMORY_MIB + 128),
            Err(ValidationError::MaxMemoryTooMuch)
        );
        assert_eq!(with_memory(4096, 8200), Err(ValidationError::MemoryAlign));
        assert_eq!(with_memory(4000, 8192), Err(ValidationError::MemoryAlign));
        assert_eq!(
            ValidationError::MaxMemoryBelow.to_string(),
            "max_memory_mib must be at least memory_mib"
        );
        assert_eq!(
            ValidationError::MaxMemoryTooMuch.to_string(),
            "max_memory_mib must be at most 524288"
        );
        assert_eq!(
            ValidationError::MemoryAlign.to_string(),
            "memory_mib and max_memory_mib must be multiples of 128 when max_memory_mib is set"
        );
        // 상한이 없으면 메모리 단위를 보지 않는다.
        let mut s = sample();
        s.memory_mib = 4000;
        assert_eq!(s.validate(), Ok(()));
    }

    /// 실행 중 하드웨어 기록이 없으면 옛 상태 그대로 쓰고, 옛 노드처럼 모르는 필드는 버리고 읽는다.
    #[test]
    fn status_hardware_is_written_only_while_running() {
        let json = serde_json::to_value(VmStatus::default()).unwrap();
        assert!(json.get("hardware").is_none(), "{json}");
        let old = serde_json::json!({
            "phase": "running", "node": null, "pid": 7, "last_error": null,
            "snapshot": null, "schedule_error": null
        });
        let st: VmStatus = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(st.hardware, None);
        assert_eq!(serde_json::to_value(&st).unwrap(), old);
        let mut newer = old.clone();
        newer["future"] = serde_json::json!({ "x": 1 });
        assert_eq!(serde_json::from_value::<VmStatus>(newer).unwrap(), st);

        let st = VmStatus {
            phase: VmPhase::Running,
            hardware: Some(RunningHardware::legacy(&sample())),
            ..Default::default()
        };
        let json = serde_json::to_value(&st).unwrap();
        assert_eq!(json["hardware"]["memory_mib"], 8192);
        assert_eq!(json["hardware"]["cpu"]["cores"], 4);
        assert!(json["hardware"].get("layout").is_none(), "{json}");
        assert_eq!(serde_json::from_value::<VmStatus>(json).unwrap(), st);
    }

    #[test]
    fn validate_checks_priority_and_guest_watch() {
        let with = |priority, timeout_secs: Option<u32>| {
            let mut s = sample();
            s.ha = Some(VmHa {
                priority,
                guest_watch: timeout_secs.map(|timeout_secs| GuestWatch {
                    timeout_secs,
                    ..Default::default()
                }),
                ..Default::default()
            });
            s.validate()
        };
        assert_eq!(with(0, None), Ok(()));
        assert_eq!(with(MAX_HA_PRIORITY, Some(30)), Ok(()));
        assert_eq!(with(50, Some(3600)), Ok(()));
        assert_eq!(
            with(MAX_HA_PRIORITY + 1, None),
            Err(ValidationError::HaPriority)
        );
        assert_eq!(with(50, Some(29)), Err(ValidationError::GuestWatch));
        assert_eq!(with(50, Some(3601)), Err(ValidationError::GuestWatch));
        assert_eq!(
            ValidationError::GuestWatch.to_string(),
            "ha.guest_watch.timeout_secs must be between 30 and 3600"
        );
    }

    #[test]
    fn validate_checks_ha_counts() {
        let with = |max_restart, max_relocate| {
            let mut s = sample();
            s.ha = Some(VmHa {
                max_restart,
                max_relocate,
                ..Default::default()
            });
            s.validate()
        };
        assert_eq!(with(0, 0), Ok(()));
        assert_eq!(with(MAX_HA_COUNT, MAX_HA_COUNT), Ok(()));
        assert_eq!(with(MAX_HA_COUNT + 1, 1), Err(ValidationError::HaCount));
        assert_eq!(with(1, MAX_HA_COUNT + 1), Err(ValidationError::HaCount));
    }

    #[test]
    fn ha_active_ignores_ignored_state() {
        let mut s = sample();
        assert!(!s.ha_active());
        for (state, active) in [
            (HaState::Started, true),
            (HaState::Stopped, true),
            (HaState::Ignored, false),
        ] {
            s.ha = Some(VmHa {
                state,
                ..Default::default()
            });
            assert_eq!(s.ha_active(), active, "{state:?}");
        }
        // 템플릿은 HA가 다루지 않는다.
        s.ha = Some(VmHa::default());
        assert!(s.ha_active());
        s.template = true;
        assert!(!s.ha_active());
    }

    #[test]
    fn status_ha_fields_are_written_only_when_set() {
        // 비어 있으면 옛 모양 그대로다.
        let old = serde_json::json!({
            "phase": "running",
            "node": null,
            "pid": 7,
            "last_error": null,
            "snapshot": null,
            "schedule_error": null
        });
        let st: VmStatus = serde_json::from_value(old.clone()).unwrap();
        assert!(st.rule_violations.is_empty());
        assert_eq!(st.ha, None);
        assert_eq!(serde_json::to_value(&st).unwrap(), old);

        let node = Uuid::now_v7();
        let st = VmStatus {
            rule_violations: vec!["keep-apart".into()],
            ha: Some(VmHaStatus {
                relocate_from: Some(node),
                relocations: vec![100, 200],
                relocated_from: Some(node),
                error: Some("gave up after 1 relocations".into()),
                waiting: None,
                evict: None,
                protect_pending: None,
            }),
            ..Default::default()
        };
        let json = serde_json::to_value(&st).unwrap();
        assert_eq!(json["rule_violations"], serde_json::json!(["keep-apart"]));
        assert_eq!(
            json["ha"],
            serde_json::json!({
                "relocate_from": node,
                "relocations": [100, 200],
                "relocated_from": node,
                "error": "gave up after 1 relocations"
            })
        );
        assert_eq!(serde_json::from_value::<VmStatus>(json).unwrap(), st);
        // 빈 기록의 필드는 빼고 쓴다.
        assert_eq!(
            serde_json::to_value(VmHaStatus::default()).unwrap(),
            serde_json::json!({})
        );
        // 끄기 요청은 있을 때만 쓴다.
        let ha = VmHaStatus {
            evict: Some(HaEvict {
                from: node,
                check: "stor".into(),
                reason: "HA check stor failed".into(),
                at: 1_793_000_000,
            }),
            ..Default::default()
        };
        let json = serde_json::to_value(&ha).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "evict": {
                "from": node, "check": "stor", "reason": "HA check stor failed", "at": 1_793_000_000u64
            } })
        );
        assert_eq!(serde_json::from_value::<VmHaStatus>(json).unwrap(), ha);
        // 계획 135: 보호 준비 중 표는 있을 때만 쓰고, 없으면 보호 중이다.
        let mut status = VmStatus::default();
        assert!(!status.ha_pending());
        let token = Uuid::from_u128(7);
        status.ha = Some(VmHaStatus {
            protect_pending: Some(token),
            ..Default::default()
        });
        assert!(status.ha_pending());
        let json = serde_json::to_value(status.ha.as_ref().unwrap()).unwrap();
        assert_eq!(json, serde_json::json!({ "protect_pending": token }));
    }

    #[test]
    fn snapshot_schedule_defaults_to_none() {
        assert_eq!(sample().snapshot_schedule, None);
    }

    #[test]
    fn snapshot_schedule_round_trips() {
        let mut json = sample_json();
        json["snapshot_schedule"] = serde_json::json!({ "every": "daily", "keep": 7 });
        let spec: VmSpec = serde_json::from_value(json).unwrap();
        assert_eq!(
            spec.snapshot_schedule,
            Some(SnapshotSchedule {
                every: ScheduleEvery::Daily,
                keep: 7,
                memory: false,
                time: None,
            })
        );
        let back = serde_json::to_value(&spec).unwrap();
        assert_eq!(
            back["snapshot_schedule"],
            serde_json::json!({ "every": "daily", "keep": 7, "memory": false })
        );
        for (every, text) in [
            (ScheduleEvery::Hourly, "hourly"),
            (ScheduleEvery::Daily, "daily"),
            (ScheduleEvery::Weekly, "weekly"),
        ] {
            assert_eq!(serde_json::to_value(every).unwrap(), text);
        }

        let mut json = sample_json();
        json["snapshot_schedule"] = serde_json::json!({ "every": "monthly", "keep": 7 });
        assert!(serde_json::from_value::<VmSpec>(json).is_err());
    }

    #[test]
    fn validate_checks_schedule_keep() {
        let with_keep = |keep| {
            let mut s = sample();
            s.snapshot_schedule = Some(SnapshotSchedule {
                every: ScheduleEvery::Hourly,
                keep,
                memory: true,
                time: None,
            });
            s.validate()
        };
        assert_eq!(with_keep(1), Ok(()));
        assert_eq!(with_keep(MAX_SCHEDULE_KEEP), Ok(()));
        assert_eq!(with_keep(0), Err(ValidationError::ScheduleKeep));
        assert_eq!(
            with_keep(MAX_SCHEDULE_KEEP + 1),
            Err(ValidationError::ScheduleKeep)
        );
    }

    /// 시각(UTC): 매일은 시각만, 매주는 요일까지, 매시간은 시각이 없다.
    #[test]
    fn validate_checks_schedule_time() {
        let check = |every: &str, time: serde_json::Value| {
            let mut json = sample_json();
            json["snapshot_schedule"] =
                serde_json::json!({ "every": every, "keep": 7, "time": time });
            serde_json::from_value::<VmSpec>(json).unwrap().validate()
        };
        let at = |days: &[&str]| serde_json::json!({ "at": "18:00", "days": days });
        assert_eq!(check("daily", at(&[])), Ok(()));
        assert_eq!(check("weekly", at(&["sun"])), Ok(()));
        assert_eq!(check("weekly", at(&["mon", "thu"])), Ok(()));
        for (every, time) in [
            ("hourly", at(&[])),
            ("daily", at(&["mon"])),
            ("weekly", at(&[])),
            ("weekly", at(&["mon", "mon"])),
            ("daily", serde_json::json!({ "at": "24:00" })),
        ] {
            assert_eq!(
                check(every, time.clone()),
                Err(ValidationError::ScheduleTime),
                "{every} {time}"
            );
        }
    }

    #[test]
    fn mac_parses_and_formats() {
        let mac: MacAddr = "52:54:00:AB:cd:0f".parse().unwrap();
        assert_eq!(mac.0, [0x52, 0x54, 0x00, 0xab, 0xcd, 0x0f]);
        assert_eq!(mac.to_string(), "52:54:00:ab:cd:0f");
        assert_eq!(serde_json::to_value(mac).unwrap(), "52:54:00:ab:cd:0f");
    }

    #[test]
    fn generated_mac_is_unicast_with_qemu_prefix() {
        let a = MacAddr::generate();
        let b = MacAddr::generate();
        assert_eq!(&a.0[..3], &[0x52, 0x54, 0x00]);
        assert_eq!(a.0[0] & 1, 0);
        assert_ne!(a, b);
    }

    #[test]
    fn mac_rejects_malformed() {
        for bad in [
            "",
            "52:54:00:ab:cd",
            "52:54:00:ab:cd:0f:11",
            "5:54:00:ab:cd:0f",
            "zz:54:00:ab:cd:0f",
            "+2:54:00:ab:cd:0f",
        ] {
            assert!(bad.parse::<MacAddr>().is_err(), "{bad} should be rejected");
        }
        assert!(serde_json::from_value::<MacAddr>("nope".into()).is_err());
    }

    /// `cdroms`·`cloud_init`이 없으면 옛 VM 그대로 쓰고, 있으면 왕복한다. 모르는 키는 거절한다.
    #[test]
    fn cdroms_and_cloud_init_are_written_only_when_set() {
        let spec: VmSpec = serde_json::from_str(OLD_VM_JSON).unwrap();
        assert!(spec.cdroms.is_empty());
        assert_eq!(spec.cloud_init, None);
        assert_eq!(serde_json::to_string(&spec).unwrap(), OLD_VM_JSON);

        let mut json = sample_json();
        json["cdroms"] = serde_json::json!([{ "iso": "ubuntu-24-04", "boot_order": 2 }, {}]);
        json["cloud_init"] =
            serde_json::json!({ "user": "orbi", "ssh_keys": ["ssh-ed25519 AAAA"] });
        let spec: VmSpec = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(
            spec.cdroms,
            [
                CdromSpec {
                    iso: Some("ubuntu-24-04".into()),
                    boot_order: Some(2),
                },
                CdromSpec::default(),
            ]
        );
        assert_eq!(
            spec.cloud_init.as_ref().unwrap().user.as_deref(),
            Some("orbi")
        );
        assert_eq!(
            serde_json::to_value(&spec).unwrap()["cdroms"],
            json["cdroms"]
        );
        assert_eq!(
            serde_json::to_value(&spec).unwrap()["cloud_init"],
            json["cloud_init"]
        );
        let back: VmSpec = serde_json::from_value(serde_json::to_value(&spec).unwrap()).unwrap();
        assert_eq!(back, spec);
        assert_eq!(spec.validate(), Ok(()));

        for (field, bad) in [
            ("cdroms", serde_json::json!([{ "isoo": "a" }])),
            ("cdroms", serde_json::json!([{ "iso": "a", "bus": "sata" }])),
            ("cloud_init", serde_json::json!({ "username": "orbi" })),
        ] {
            let mut json = sample_json();
            json[field] = bad.clone();
            assert!(serde_json::from_value::<VmSpec>(json).is_err(), "{bad}");
        }
    }

    #[test]
    fn status_hardware_writes_cdroms_and_seed_only_when_present() {
        let hw = RunningHardware::legacy(&sample());
        assert!(hw.cdroms.is_empty());
        let json = serde_json::to_value(&hw).unwrap();
        assert!(json.get("cdroms").is_none(), "{json}");
        assert!(json.get("cloud_init").is_none(), "{json}");

        let mut s = sample();
        s.cdroms = vec![CdromSpec {
            iso: Some("alpine".into()),
            boot_order: None,
        }];
        let mut hw = RunningHardware::legacy(&s);
        hw.cloud_init = Some("iid-0123456789abcdef".into());
        let json = serde_json::to_value(&hw).unwrap();
        assert_eq!(json["cdroms"], serde_json::json!([{ "iso": "alpine" }]));
        assert_eq!(json["cloud_init"], "iid-0123456789abcdef");
        assert_eq!(serde_json::from_value::<RunningHardware>(json).unwrap(), hw);
    }

    fn cdrom(iso: &str, boot_order: Option<u8>) -> CdromSpec {
        CdromSpec {
            iso: Some(iso.into()),
            boot_order,
        }
    }

    #[test]
    fn validate_checks_cdrom_count_and_sata_ports() {
        let mut s = sample();
        s.cdroms = vec![CdromSpec::default(); MAX_CDROMS];
        assert_eq!(s.validate(), Ok(()));
        s.cdroms.push(CdromSpec::default());
        assert_eq!(s.validate(), Err(ValidationError::TooManyCdroms));
        assert_eq!(
            ValidationError::TooManyCdroms.to_string(),
            "a VM can have at most 4 CD-ROM drives"
        );

        // q35: SATA 디스크 넷 + CD 둘 = 6은 되고, cloud-init 드라이브가 더해지면 넘는다.
        let mut s = sample();
        s.disks = (0..4)
            .map(|i| DiskSpec {
                shared: false,
                read_only: false,
                serial: None,
                wwn: None,
                volume: format!("d{i}"),
                bus: DiskBus::Sata,
                boot_order: None,
            })
            .collect();
        s.cdroms = vec![CdromSpec::default(); 2];
        assert_eq!(s.validate(), Ok(()));
        s.cloud_init = Some(CloudInit::default());
        let err = s.validate().unwrap_err();
        assert_eq!(
            err,
            ValidationError::TooManySataDevices {
                disks: 4,
                cdroms: 2,
                cloud_init: true,
                guest_tools: false,
            }
        );
        assert_eq!(
            err.to_string(),
            "q35 has 6 SATA ports: 4 SATA disks, 2 CD-ROM drives and the cloud-init drive do not fit"
        );
        // 자동 설치의 도구 CD도 한 자리(계획 96).
        s.cloud_init = None;
        s.guest_agent = Some(GuestAgentSpec {
            install: true,
            ..Default::default()
        });
        assert_eq!(
            s.validate().unwrap_err().to_string(),
            "q35 has 6 SATA ports: 4 SATA disks, 2 CD-ROM drives and the guest tools drive do not fit"
        );
        s.guest_agent = None;
        s.cdroms.push(CdromSpec::default());
        assert_eq!(
            s.validate().unwrap_err().to_string(),
            "q35 has 6 SATA ports: 4 SATA disks, 3 CD-ROM drives do not fit"
        );
        // virt는 CD-ROM을 virtio-scsi에 달아 SATA 규칙이 없다.
        s.machine = MachineType::Virt;
        s.cloud_init = Some(CloudInit::default());
        assert_eq!(s.validate(), Ok(()));
    }

    #[test]
    fn validate_checks_boot_order_across_disks_and_cdroms() {
        let mut s = sample();
        s.cdroms = vec![cdrom("a", Some(2)), cdrom("b", Some(1))];
        assert_eq!(s.validate(), Err(ValidationError::DuplicateBootOrder(1)));
        assert_eq!(
            ValidationError::DuplicateBootOrder(1).to_string(),
            "boot_order 1 is used by more than one disk or CD-ROM drive"
        );
        s.cdroms = vec![cdrom("a", Some(3)), cdrom("b", Some(3))];
        assert_eq!(s.validate(), Err(ValidationError::DuplicateBootOrder(3)));

        // 값 없는 CD-ROM이 가장 큰 값 뒤에 들어갈 자리가 없다.
        s.cdroms = vec![cdrom("a", Some(255)), cdrom("b", None)];
        assert_eq!(s.validate(), Err(ValidationError::BootOrderOverflow));
        assert_eq!(
            ValidationError::BootOrderOverflow.to_string(),
            "boot_order leaves no room for the CD-ROM drives after it"
        );
        s.disks[0].boot_order = Some(254);
        s.cdroms = vec![cdrom("a", None)];
        assert_eq!(s.validate(), Ok(()));
        s.cdroms.push(cdrom("b", None));
        assert_eq!(s.validate(), Err(ValidationError::BootOrderOverflow));
        // CD-ROM이 없으면 255도 그대로 된다.
        s.disks[0].boot_order = Some(255);
        s.cdroms.clear();
        assert_eq!(s.validate(), Ok(()));
    }

    #[test]
    fn validate_delegates_cloud_init_checks() {
        let mut s = sample();
        s.cloud_init = Some(CloudInit {
            user: Some("root".into()),
            ..Default::default()
        });
        let err = s.validate().unwrap_err();
        assert_eq!(err, ValidationError::CloudInit(CloudInitError::RootUser));
        assert_eq!(
            err.to_string(),
            "cloud_init.user: use ssh_keys with the default user instead of root"
        );
        // networks는 VM의 NIC 수(1)까지
        s.cloud_init = Some(CloudInit {
            networks: vec![Default::default(); 2],
            ..Default::default()
        });
        assert_eq!(
            s.validate(),
            Err(ValidationError::CloudInit(CloudInitError::TooManyNetworks(
                2, 1
            )))
        );
    }

    #[test]
    fn effective_boot_puts_cdroms_after_disks() {
        // CD-ROM이 없으면 그대로(지금 명령줄)
        assert_eq!(
            effective_boot(&[Some(1), None], &[]),
            (vec![Some(1), None], vec![])
        );
        assert_eq!(
            effective_boot(&[None, None], &[]),
            (vec![None, None], vec![])
        );
        // 아무 값도 없으면 디스크 1..n, 그 뒤 CD-ROM
        assert_eq!(
            effective_boot(&[None, None], &[None, None]),
            (vec![Some(1), Some(2)], vec![Some(3), Some(4)])
        );
        assert_eq!(effective_boot(&[], &[None]), (vec![], vec![Some(1)]));
        // 디스크 하나만 값이 있으면 값 없는 디스크는 그대로 없고 CD-ROM은 가장 큰 값 + 1부터
        assert_eq!(
            effective_boot(&[Some(1), None], &[None, None]),
            (vec![Some(1), None], vec![Some(2), Some(3)])
        );
        // CD-ROM에 값이 있으면 그 값, 값 없는 CD-ROM은 가장 큰 값 뒤
        assert_eq!(
            effective_boot(&[Some(2), None], &[Some(1), None]),
            (vec![Some(2), None], vec![Some(1), Some(3)])
        );
        // 값이 CD-ROM에만 있으면 디스크를 가장 큰 값 뒤에 차례로, 값 없는 CD-ROM은 그 뒤
        assert_eq!(
            effective_boot(&[None], &[Some(5), None]),
            (vec![Some(6)], vec![Some(5), Some(7)])
        );
        assert_eq!(
            effective_boot(&[None, None], &[Some(1)]),
            (vec![Some(2), Some(3)], vec![Some(1)])
        );
        // 255를 넘는 자리는 없음
        assert_eq!(
            effective_boot(&[Some(255)], &[None]),
            (vec![Some(255)], vec![None])
        );
        assert_eq!(
            effective_boot(&[None], &[Some(255)]),
            (vec![None], vec![Some(255)])
        );
    }

    /// `template`이 거짓이면 옛 VM 그대로 쓰고, 참이면 왕복한다.
    #[test]
    fn template_is_written_only_when_set() {
        let spec: VmSpec = serde_json::from_str(OLD_VM_JSON).unwrap();
        assert!(!spec.template);
        assert_eq!(serde_json::to_string(&spec).unwrap(), OLD_VM_JSON);

        let mut json = sample_json();
        json["power"] = "stopped".into();
        json["template"] = true.into();
        let spec: VmSpec = serde_json::from_value(json.clone()).unwrap();
        assert!(spec.template);
        assert_eq!(serde_json::to_value(&spec).unwrap()["template"], true);
        let back: VmSpec = serde_json::from_value(serde_json::to_value(&spec).unwrap()).unwrap();
        assert_eq!(back, spec);

        json["template"] = "yes".into();
        assert!(serde_json::from_value::<VmSpec>(json).is_err());
    }

    /// 계획 59 필드가 없으면 옛 VM 그대로 쓰고, 있으면 왕복한다. 게스트 에이전트 `{}`은 기본값으로 켠다.
    #[test]
    fn firmware_and_guest_agent_fields_are_written_only_when_set() {
        let spec: VmSpec = serde_json::from_str(OLD_VM_JSON).unwrap();
        assert!(!spec.tpm && !spec.secure_boot && spec.guest_agent.is_none());
        assert_eq!(serde_json::to_string(&spec).unwrap(), OLD_VM_JSON);

        let mut json = sample_json();
        json["firmware"] = "uefi".into();
        json["tpm"] = true.into();
        json["secure_boot"] = true.into();
        json["guest_agent"] = serde_json::json!({});
        let spec: VmSpec = serde_json::from_value(json.clone()).unwrap();
        assert!(spec.tpm && spec.secure_boot);
        assert_eq!(spec.guest_agent, Some(GuestAgentSpec::default()));
        assert_eq!(
            spec.guest_agent,
            Some(GuestAgentSpec {
                freeze_fs: true,
                shutdown: AgentShutdown::Agent,
                ..Default::default()
            })
        );
        let out = serde_json::to_value(&spec).unwrap();
        assert_eq!(out["tpm"], true);
        assert_eq!(out["secure_boot"], true);
        assert_eq!(out["guest_agent"], serde_json::json!({}));
        assert_eq!(serde_json::from_value::<VmSpec>(out).unwrap(), spec);
        assert!(spec.validate().is_ok());
        assert!(spec.agent_channel());

        json["guest_agent"] = serde_json::json!({ "freeze_fs": false, "shutdown": "acpi" });
        let spec: VmSpec = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(
            spec.guest_agent,
            Some(GuestAgentSpec {
                freeze_fs: false,
                shutdown: AgentShutdown::Acpi,
                ..Default::default()
            })
        );
        assert_eq!(
            serde_json::to_value(&spec).unwrap()["guest_agent"],
            serde_json::json!({ "freeze_fs": false, "shutdown": "acpi" })
        );
        // 계획 96: 자동 설치·에이전트 종류는 기본값이 아니면만 쓴다.
        json["guest_agent"] = serde_json::json!({ "install": true, "kind": "orbivisor" });
        let spec: VmSpec = serde_json::from_value(json.clone()).unwrap();
        let agent = spec.guest_agent.unwrap();
        assert!(agent.install && agent.kind == AgentKind::Orbivisor);
        assert!(agent.uses_guest_tools() && spec.agent_port());
        assert_eq!(
            serde_json::to_value(&spec).unwrap()["guest_agent"],
            serde_json::json!({ "install": true, "kind": "orbivisor" })
        );
        json["guest_agent"] = serde_json::json!({ "kind": "qemu_ga" });
        let spec: VmSpec = serde_json::from_value(json.clone()).unwrap();
        assert!(spec.guest_agent.unwrap().uses_guest_tools() && !spec.agent_port());
        json["guest_agent"] = serde_json::json!({ "kind": "vmware" });
        assert!(serde_json::from_value::<VmSpec>(json.clone()).is_err());
        json["guest_agent"] = serde_json::json!({ "exec": true });
        assert!(serde_json::from_value::<VmSpec>(json).is_err());
    }

    #[test]
    fn tpm_and_secure_boot_need_uefi() {
        let mut spec = sample();
        spec.firmware = Firmware::Bios;
        spec.tpm = true;
        assert_eq!(spec.validate(), Err(ValidationError::TpmNeedsUefi));
        assert_eq!(
            ValidationError::TpmNeedsUefi.to_string(),
            "tpm needs UEFI firmware"
        );
        spec.tpm = false;
        spec.secure_boot = true;
        assert_eq!(spec.validate(), Err(ValidationError::SecureBootNeedsUefi));
        assert_eq!(
            ValidationError::SecureBootNeedsUefi.to_string(),
            "secure_boot needs UEFI firmware"
        );
        spec.firmware = Firmware::Uefi;
        spec.tpm = true;
        assert_eq!(spec.validate(), Ok(()));
        // 템플릿도 TPM을 가질 수 있다(배포한 VM이 새 TPM을 받는다).
        spec.power = PowerState::Stopped;
        spec.template = true;
        assert_eq!(spec.validate(), Ok(()));
    }

    #[test]
    fn agent_channel_comes_from_guest_agent_or_guest_watch() {
        let mut spec = sample();
        assert!(!spec.agent_channel());
        spec.ha = Some(VmHa {
            guest_watch: Some(GuestWatch::default()),
            ..VmHa::default()
        });
        assert!(spec.agent_channel());
        spec.ha = Some(VmHa::default());
        assert!(!spec.agent_channel());
        spec.guest_agent = Some(GuestAgentSpec::default());
        assert!(spec.agent_channel());
    }

    /// 계획 68: 라이브 복원 상태가 없으면 옛 VM 상태 JSON이 바이트까지 같고, 있으면 왕복한다.
    #[test]
    fn status_live_restore_is_written_only_while_restoring() {
        let old = r#"{"phase":"running","node":null,"pid":12,"last_error":null,"snapshot":null,"schedule_error":null,"firmware_epoch":1}"#;
        let st: VmStatus = serde_json::from_str(old).unwrap();
        assert_eq!(st.live_restore, None);
        assert_eq!(serde_json::to_string(&st).unwrap(), old);
        let st = VmStatus {
            live_restore: Some(crate::backup_store::LiveRestore {
                backup: Uuid::now_v7(),
                task: Uuid::now_v7(),
                phase: crate::backup_store::LiveRestorePhase::Copying,
                done_bytes: 1,
                total_bytes: 2,
                started_at: 3,
                error: None,
                cancel: false,
            }),
            ..st
        };
        let json = serde_json::to_value(&st).unwrap();
        assert_eq!(json["live_restore"]["phase"], "copying");
        assert_eq!(serde_json::from_value::<VmStatus>(json).unwrap(), st);
    }

    /// TPM 해시·사본·회차(계획 59)는 없으면 쓰지 않고 있으면 왕복한다. 하드웨어 기록의 세 칸도 같다.
    #[test]
    fn status_firmware_fields_and_hardware_flags_are_written_only_when_set() {
        let json = serde_json::to_value(VmStatus::default()).unwrap();
        for key in [
            "tpm_sha256",
            "firmware_copies",
            "firmware_epoch",
            "tpm_node",
        ] {
            assert!(json.get(key).is_none(), "{json}");
        }
        let copy = Uuid::now_v7();
        let st = VmStatus {
            tpm_sha256: Some("ab".repeat(32)),
            firmware_copies: vec![copy],
            firmware_epoch: 2,
            tpm_node: Some(copy),
            ..Default::default()
        };
        let json = serde_json::to_value(&st).unwrap();
        assert_eq!(json["firmware_copies"], serde_json::json!([copy]));
        assert_eq!(json["tpm_node"], serde_json::json!(copy));
        assert_eq!(json["firmware_epoch"], 2);
        assert_eq!(serde_json::from_value::<VmStatus>(json).unwrap(), st);

        // 계획 58 노드가 쓴 하드웨어 기록을 그대로 읽고 쓴다.
        let old = serde_json::json!({
            "cpu": { "sockets": 1, "cores": 2, "model": "host" },
            "memory_mib": 2048,
            "firmware": "uefi",
            "machine": "q35"
        });
        let hw: RunningHardware = serde_json::from_value(old.clone()).unwrap();
        assert!(!hw.tpm && !hw.secure_boot && !hw.guest_agent);
        assert_eq!(serde_json::to_value(&hw).unwrap(), old);
        let hw = RunningHardware {
            tpm: true,
            guest_agent: true,
            ..hw
        };
        let json = serde_json::to_value(&hw).unwrap();
        assert_eq!(json["tpm"], true);
        assert_eq!(json["guest_agent"], true);
        assert!(json.get("secure_boot").is_none(), "{json}");
        assert_eq!(serde_json::from_value::<RunningHardware>(json).unwrap(), hw);
    }

    /// 계획 67: QoS가 없는 NIC는 옛 JSON 그대로, QoS는 왕복하고 VM 검증이 본다.
    #[test]
    fn nic_qos_is_omitted_when_absent_and_validated() {
        for old in [
            r#"{"network":"lan","model":"virtio","mac":null}"#,
            r#"{"network":"t","model":"virtio","mac":"52:54:00:12:34:56","security_groups":["web"],"ips":["10.0.0.5"]}"#,
        ] {
            let nic: NicSpec = serde_json::from_str(old).unwrap();
            assert_eq!(nic.qos, None);
            assert_eq!(serde_json::to_string(&nic).unwrap(), old);
        }
        let json = serde_json::json!({
            "network": "lan",
            "model": "virtio",
            "mac": null,
            "qos": { "out_mbps": 100, "dscp": 46 }
        });
        let nic: NicSpec = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(nic.qos.unwrap().out_mbps, Some(100));
        assert_eq!(serde_json::to_value(&nic).unwrap(), json);
        let mut s = sample();
        s.nics[0].qos = nic.qos;
        assert_eq!(s.validate(), Ok(()));
        s.nics[0].qos = Some(crate::qos::NicQos::default());
        assert_eq!(
            s.validate().unwrap_err().to_string(),
            "nics[0]: qos needs out_mbps, in_mbps or dscp (leave qos out for none)"
        );
    }

    /// 계획 139-2: 허용 주소가 없는 NIC는 옛 JSON 그대로, 있으면 왕복하고 16개까지·겹침 없이·주소 있는 NIC에만이다.
    #[test]
    fn nic_allowed_addresses_round_trip_and_are_checked() {
        let old = r#"{"network":"t","model":"virtio","mac":null,"ips":["10.0.0.5"]}"#;
        let nic: NicSpec = serde_json::from_str(old).unwrap();
        assert!(nic.allowed_addresses.is_empty());
        assert_eq!(serde_json::to_string(&nic).unwrap(), old);
        let json = serde_json::json!({
            "network": "t",
            "model": "virtio",
            "mac": null,
            "ips": ["10.0.0.5"],
            "allowed_addresses": ["0.0.0.0/0", "2001:db8::/32"]
        });
        let nic: NicSpec = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(nic.allowed_addresses.len(), 2);
        assert_eq!(serde_json::to_value(&nic).unwrap(), json);
        // 호스트 비트가 켜진 대역은 풀지 않는다.
        let mut bad = json.clone();
        bad["allowed_addresses"] = serde_json::json!(["10.0.0.5/8"]);
        assert!(serde_json::from_value::<NicSpec>(bad).is_err());

        let with = |list: &[&str]| {
            let mut s = sample();
            s.nics[0].ips = vec!["10.0.0.5".parse().unwrap()];
            s.nics[0].allowed_addresses = list.iter().map(|c| c.parse().unwrap()).collect();
            s.validate()?;
            s.check_allowed_addresses_have_ips()
        };
        assert_eq!(with(&[]), Ok(()));
        assert_eq!(with(&["0.0.0.0/0", "::/0"]), Ok(()));
        assert_eq!(with(&["10.1.0.0/16", "10.2.0.0/16"]), Ok(()));
        let sixteen: Vec<String> = (0..16).map(|i| format!("10.{i}.0.0/16")).collect();
        let refs: Vec<&str> = sixteen.iter().map(String::as_str).collect();
        assert_eq!(with(&refs), Ok(()));
        let seventeen: Vec<String> = (0..17).map(|i| format!("10.{i}.0.0/16")).collect();
        let refs: Vec<&str> = seventeen.iter().map(String::as_str).collect();
        assert_eq!(
            with(&refs),
            Err(ValidationError::TooManyAllowedAddresses(0))
        );
        assert_eq!(
            with(&["10.0.0.0/8", "10.1.0.0/16"])
                .unwrap_err()
                .to_string(),
            "nics[0]: allowed addresses 10.0.0.0/8 and 10.1.0.0/16 overlap"
        );
        assert!(matches!(
            with(&["10.1.0.0/16", "10.1.0.0/16"]),
            Err(ValidationError::AllowedAddressOverlap(0, ..))
        ));
        assert!(matches!(
            with(&["192.168.0.0/24", "0.0.0.0/0"]),
            Err(ValidationError::AllowedAddressOverlap(0, ..))
        ));
        // 주소 없는 NIC
        let mut s = sample();
        s.nics[0].allowed_addresses = vec!["0.0.0.0/0".parse().unwrap()];
        assert_eq!(s.validate(), Ok(()));
        assert_eq!(
            s.check_allowed_addresses_have_ips(),
            Err(ValidationError::AllowedAddressesNeedIps(0))
        );
        // 템플릿은 주소 없이 허용 주소를 지닌다(배포한 VM이 주소를 받는다).
        s.template = true;
        assert_eq!(s.check_allowed_addresses_have_ips(), Ok(()));
        // IPv4 대응 IPv6는 IPv4로 쓰게 한다(`::/0`은 된다 — 위).
        for mapped in ["::ffff:0:0/96", "::ffff:10.0.0.0/104", "::ffff:10.0.0.5"] {
            assert!(
                matches!(
                    with(&[mapped]),
                    Err(ValidationError::AllowedAddressMapped(0, _))
                ),
                "{mapped}"
            );
        }
        assert_eq!(
            with(&["::ffff:10.0.0.0/104"]).unwrap_err().to_string(),
            "nics[0]: allowed address ::ffff:10.0.0.0/104 is an IPv4-mapped IPv6 range; give it in IPv4 form (a.b.c.d/n)"
        );
    }

    /// 계획 65: 주소가 없는 NIC는 옛 JSON 그대로, 주소는 왕복하고 체계마다 하나까지다.
    #[test]
    fn nic_ips_are_omitted_when_empty_and_one_per_family() {
        for old in [
            r#"{"network":"lan","model":"virtio","mac":null}"#,
            r#"{"network":"lan","model":"e1000e","mac":"52:54:00:12:34:56","security_groups":["web"]}"#,
        ] {
            let nic: NicSpec = serde_json::from_str(old).unwrap();
            assert!(nic.ips.is_empty());
            assert_eq!(serde_json::to_string(&nic).unwrap(), old);
        }
        let json = serde_json::json!({
            "network": "tenant",
            "model": "virtio",
            "mac": "52:54:00:12:34:56",
            "ips": ["10.0.0.5", "2001:db8::5"]
        });
        let nic: NicSpec = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(nic.ips.len(), 2);
        assert_eq!(serde_json::to_value(&nic).unwrap(), json);

        let with = |ips: &[&str]| {
            let mut s = sample();
            s.nics[0].ips = ips.iter().map(|i| i.parse().unwrap()).collect();
            s.validate()
        };
        assert_eq!(with(&["10.0.0.5"]), Ok(()));
        assert_eq!(with(&["2001:db8::5", "10.0.0.5"]), Ok(()));
        assert_eq!(
            with(&["10.0.0.5", "10.0.0.6"]),
            Err(ValidationError::NicIps(0))
        );
        assert_eq!(
            with(&["10.0.0.5", "2001:db8::5", "2001:db8::6"]),
            Err(ValidationError::NicIps(0))
        );
        // IPv4 대응 IPv6는 IPv4다.
        assert_eq!(
            with(&["::ffff:10.0.0.5", "10.0.0.6"]),
            Err(ValidationError::NicIps(0))
        );
    }
}
