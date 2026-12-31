//! VM 사용량 계량(계획 87 — 빌링 지표): VM·볼륨의 "청구 모양"(할당)과 그 바뀜 사건, 노드가 낼 시간 사용 칸, 그리고
//! 그것들을 기간에 맞춰 셈하는 순수 함수. 저장하는 쪽은 `orbivisor-cluster`의 곁 장부(`metering.redb`)이고, 이 모듈은
//! IO 없는 꼴과 셈만 둔다(설계 `docs/superpowers/specs/2026-12-03-metering-design.md` §3·§5·§6).
//!
//! 셈은 모두 정수다: vCPU·ms, MiB·ms, 바이트·ms(u128). 반올림은 마지막 한 번([`round_div3`] — 소수 셋째 자리, 반 올림).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::history::{ChangeMeta, ChangeSource};
use crate::network::USER_NETWORK;
use crate::numa::{CpuPolicy, PageSize};
use crate::runtime::ImageFormat;
use crate::storage::VolumeContent;
use crate::vm::VmPhase;

/// 시간 칸 보존(일) 기본값과 범위(설정 `metering.hourly_retention_days`)
pub const DEFAULT_HOURLY_RETENTION_DAYS: u32 = 400;
pub const HOURLY_RETENTION_DAYS: std::ops::RangeInclusive<u32> = 31..=1100;
/// 날 합·바뀜 사건 보존(년) 기본값과 범위(설정 `metering.retention_years`)
pub const DEFAULT_RETENTION_YEARS: u32 = 5;
pub const RETENTION_YEARS: std::ops::RangeInclusive<u32> = 1..=10;

pub const MS_PER_HOUR: u64 = 3_600_000;
pub const MS_PER_DAY: u64 = 86_400_000;
/// `Command::Meter` 하나에 싣는 시간 칸 수 상한(설계 §4.1 — 노드 하나·시간 하나에 엔트리 하나, VM 256개마다 나눔)
pub const MAX_METER_SLOTS: usize = 256;
/// 보존의 "해"(윤년 평균, 365.25일)
pub const MS_PER_YEAR: u64 = 31_557_600_000;

/// 계량 설정(`SettingsSpec.metering`). 리더가 모든 노드가 기능 `metering`을 알 때 한 번 `enabled: true`로 쓴다(설계 §8.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct MeteringSettings {
    /// 켜져 있으면 상태 머신이 할당 사건을, 노드가 사용 칸을 낸다. 끄면 그동안은 빈 구간이다.
    #[serde(default = "yes")]
    #[cfg_attr(feature = "openapi", schema(default = true))]
    pub enabled: bool,
    /// 시간 칸을 남기는 날 수(31~1100). 지나면 날 합으로 접는다.
    #[serde(default = "default_hourly")]
    #[cfg_attr(
        feature = "openapi",
        schema(default = 400, minimum = 31, maximum = 1100)
    )]
    pub hourly_retention_days: u32,
    /// 날 합과 바뀜 사건을 남기는 해 수(1~10)
    #[serde(default = "default_years")]
    #[cfg_attr(feature = "openapi", schema(default = 5, minimum = 1, maximum = 10))]
    pub retention_years: u32,
}

fn yes() -> bool {
    true
}
fn default_hourly() -> u32 {
    DEFAULT_HOURLY_RETENTION_DAYS
}
fn default_years() -> u32 {
    DEFAULT_RETENTION_YEARS
}

impl Default for MeteringSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            hourly_retention_days: DEFAULT_HOURLY_RETENTION_DAYS,
            retention_years: DEFAULT_RETENTION_YEARS,
        }
    }
}

impl MeteringSettings {
    /// 범위 안인지
    pub fn valid(&self) -> bool {
        HOURLY_RETENTION_DAYS.contains(&self.hourly_retention_days)
            && RETENTION_YEARS.contains(&self.retention_years)
    }

    /// 범위 밖 보존 값은 기본값으로(켜짐은 그대로)
    pub fn effective(self) -> Self {
        if self.valid() {
            self
        } else {
            Self {
                enabled: self.enabled,
                ..Self::default()
            }
        }
    }

    pub fn hourly_retention_ms(&self) -> u64 {
        u64::from(self.hourly_retention_days) * MS_PER_DAY
    }

    pub fn retention_ms(&self) -> u64 {
        u64::from(self.retention_years) * MS_PER_YEAR
    }
}

// ---- 청구 모양 ----

/// 청구에서 본 전원: QEMU가 도는지(일시 정지·마이그레이션 중 포함)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = MeterPower))]
#[serde(rename_all = "snake_case")]
pub enum Power {
    Running,
    Stopped,
    /// 지운 뒤(사건 `deleted`의 모양에만)
    Deleted,
}

/// 사건의 주체 종류. 곁 장부 열쇠의 첫 칸(u8)이다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = MeterSubjectKind))]
#[serde(rename_all = "snake_case")]
pub enum SubjectKind {
    Vm,
    Volume,
}

impl SubjectKind {
    pub fn code(self) -> u8 {
        match self {
            Self::Vm => 1,
            Self::Volume => 2,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Vm),
            2 => Some(Self::Volume),
            _ => None,
        }
    }
}

/// VM 하나의 청구 모양(설계 §3.1 (가)). 앞 값과 다를 때만 사건이 된다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BillingShape {
    pub power: Power,
    /// 실효 vCPU: 돌면 도는 QEMU의 값(핫플러그 포함), 꺼져 있으면 스펙
    pub vcpus: u32,
    /// 실효 메모리(MiB): 돌면 `memory_now()`(virtio-mem 꽂은 것 포함), 꺼져 있으면 스펙
    pub memory_mib: u32,
    /// 다음 재시작 때 될 vCPU(스펙) — 실효와 다를 때만
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub configured_vcpus: Option<u32>,
    /// 다음 재시작 때 될 메모리(스펙) — 실효와 다를 때만
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub configured_memory_mib: Option<u32>,
    #[serde(default, skip_serializing_if = "CpuPolicy::is_shared")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub cpu_policy: CpuPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub hugepages: Option<PageSize>,
    /// 붙은 볼륨 id(디스크 순서). 크기는 볼륨 사건에서 맞춘다([`attach_join`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub disks: Vec<Uuid>,
    /// NIC 수와 그중 tap이 있는 것(사용자 모드 `user` 제외)
    pub nics: u32,
    pub nics_tap: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub folder: Option<Uuid>,
    pub name: String,
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub template: bool,
    /// 돌던 노드(정보용 — 청구 기준이 아님)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub node: Option<Uuid>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// 볼륨이 든 풀(그때의 이름·종류)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PoolRef {
    /// 풀 id. 풀 기록이 없으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub id: Option<Uuid>,
    pub name: String,
    /// 백엔드 종류(`dir`·`nfs`·`lvm-thin`·`zfs`·`rbd`·`lvm-shared` — 저장소 등급)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub backend: Option<String>,
}

/// 볼륨 하나의 청구 모양
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct VolumeShape {
    pub size_bytes: u64,
    pub pool: PoolRef,
    pub format: ImageFormat,
    /// 연결 복제(기반 볼륨이 있음)
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub linked: bool,
    #[serde(default, skip_serializing_if = "VolumeContent::is_disk")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub content: VolumeContent,
    /// 풀의 폴더(붙지 않은 볼륨의 귀속)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub folder: Option<Uuid>,
    pub name: String,
}

/// 모양 하나(VM 또는 볼륨)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Shape {
    Vm(BillingShape),
    Volume(VolumeShape),
}

impl Shape {
    pub fn subject_kind(&self) -> SubjectKind {
        match self {
            Shape::Vm(_) => SubjectKind::Vm,
            Shape::Volume(_) => SubjectKind::Volume,
        }
    }
}

// ---- 저장된 리소스를 읽는 좁은 보기(모르는 칸은 건너뜀 — 적용 길에서 VM 전체를 풀지 않는다) ----

/// VM 리소스(JSON)에서 청구 모양에 쓰는 칸만
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct VmView {
    #[serde(default)]
    pub name: String,
    pub spec: VmSpecView,
    #[serde(default)]
    pub status: VmStatusView,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct VmSpecView {
    pub cpu: CpuView,
    pub memory_mib: u32,
    #[serde(default)]
    pub disks: Vec<DiskRef>,
    #[serde(default)]
    pub nics: Vec<NicRef>,
    #[serde(default)]
    pub folder: Option<Uuid>,
    #[serde(default)]
    pub template: bool,
    #[serde(default)]
    pub hugepages: Option<PageSize>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CpuView {
    #[serde(default = "one")]
    pub sockets: u16,
    pub cores: u16,
    #[serde(default)]
    pub policy: CpuPolicy,
}

fn one() -> u16 {
    1
}

impl CpuView {
    pub fn vcpus(&self) -> u32 {
        u32::from(self.sockets) * u32::from(self.cores)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DiskRef {
    pub volume: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct NicRef {
    pub network: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct VmStatusView {
    #[serde(default)]
    pub phase: VmPhase,
    #[serde(default)]
    pub node: Option<Uuid>,
    #[serde(default)]
    pub hardware: Option<HardwareView>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct HardwareView {
    pub cpu: CpuView,
    pub memory_mib: u32,
    #[serde(default)]
    pub layout: Option<LayoutView>,
    #[serde(default)]
    pub disks: Vec<DiskRef>,
    #[serde(default)]
    pub nics: Vec<NicRef>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LayoutView {
    pub vcpus: u16,
    #[serde(default)]
    pub plugged_mib: u32,
}

impl HardwareView {
    /// 지금 켜진 vCPU(`RunningHardware::vcpus`와 같은 규칙)
    pub fn vcpus(&self) -> u32 {
        self.layout
            .as_ref()
            .map_or(self.cpu.vcpus(), |l| u32::from(l.vcpus))
    }

    /// 지금 메모리(`RunningHardware::memory_now`와 같은 규칙)
    pub fn memory_now(&self) -> u32 {
        self.memory_mib + self.layout.as_ref().map_or(0, |l| l.plugged_mib)
    }
}

/// 볼륨 리소스(JSON)에서 청구 모양에 쓰는 칸만
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct VolumeView {
    #[serde(default)]
    pub name: String,
    pub spec: VolumeSpecView,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct VolumeSpecView {
    pub pool: String,
    pub size_bytes: u64,
    pub format: ImageFormat,
    #[serde(default)]
    pub content: VolumeContent,
    #[serde(default)]
    pub base: Option<Uuid>,
}

/// QEMU가 도는 VM인지: 도는 하드웨어 기록이 있거나(켤 때 쓰고 QEMU가 없어지면 지운다) 단계가 QEMU가 있는 것
pub fn is_running(status: &VmStatusView) -> bool {
    status.hardware.is_some()
        || matches!(
            status.phase,
            VmPhase::Running | VmPhase::Migrating | VmPhase::Stopping
        )
}

/// VM의 청구 모양(설계 §3.1·§6.2). 돌면 실효 값(도는 QEMU의 vCPU·메모리·붙은 디스크)이고 스펙이 다르면 `configured_*`,
/// 꺼져 있으면 스펙 값이다. `resolve_volume`은 볼륨 이름 → id(없는 이름은 빠진다).
pub fn shape_of(vm: &VmView, mut resolve_volume: impl FnMut(&str) -> Option<Uuid>) -> BillingShape {
    let spec = &vm.spec;
    let running = is_running(&vm.status);
    let hw = vm.status.hardware.as_ref().filter(|_| running);
    let (vcpus, memory_mib, disks, nics) = match hw {
        Some(hw) => (hw.vcpus(), hw.memory_now(), &hw.disks, &hw.nics),
        None => (spec.cpu.vcpus(), spec.memory_mib, &spec.disks, &spec.nics),
    };
    let spec_vcpus = spec.cpu.vcpus();
    BillingShape {
        power: if running {
            Power::Running
        } else {
            Power::Stopped
        },
        vcpus,
        memory_mib,
        configured_vcpus: (spec_vcpus != vcpus).then_some(spec_vcpus),
        configured_memory_mib: (spec.memory_mib != memory_mib).then_some(spec.memory_mib),
        cpu_policy: spec.cpu.policy,
        hugepages: spec.hugepages,
        disks: disks
            .iter()
            .filter_map(|d| resolve_volume(&d.volume))
            .collect(),
        nics: nics.len() as u32,
        nics_tap: nics.iter().filter(|n| n.network != USER_NETWORK).count() as u32,
        folder: spec.folder,
        name: vm.name.clone(),
        template: spec.template,
        node: if running { vm.status.node } else { None },
    }
}

/// 볼륨의 청구 모양. `pool`은 풀 이름으로 찾은 풀(id·백엔드 종류·폴더 — 없으면 이름만).
pub fn volume_shape(
    volume: &VolumeView,
    pool: Option<(Uuid, String, Option<Uuid>)>,
) -> VolumeShape {
    let spec = &volume.spec;
    let (id, backend, folder) = match pool {
        Some((id, backend, folder)) => (Some(id), Some(backend), folder),
        None => (None, None, None),
    };
    VolumeShape {
        size_bytes: spec.size_bytes,
        pool: PoolRef {
            id,
            name: spec.pool.clone(),
            backend,
        },
        format: spec.format,
        linked: spec.base.is_some(),
        content: spec.content,
        folder,
        name: volume.name.clone(),
    }
}

/// 사건 종류
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// 계량을 켠 순간 있던 VM·볼륨의 모양(설계 C15)
    Baseline,
    Created,
    Changed,
    /// 지움 — 구간을 닫는다(모양은 지우기 직전 것). 기록은 남는다.
    Deleted,
}

/// 앞 모양과 새 모양을 견준다: 없음 → 있음은 만들기, 있음 → 없음은 지우기, 다르면 바뀜, 같으면 사건 없음.
pub fn diff<S: PartialEq>(old: Option<&S>, new: Option<&S>) -> Option<EventKind> {
    match (old, new) {
        (None, Some(_)) => Some(EventKind::Created),
        (Some(_), None) => Some(EventKind::Deleted),
        (Some(a), Some(b)) if a != b => Some(EventKind::Changed),
        _ => None,
    }
}

/// 누가·무엇으로 바꿨나(출처를 단 쓰기의 `ChangeMeta`에서)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ChangedBy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub actor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub user_id: Option<Uuid>,
    pub source: ChangeSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub task: Option<Uuid>,
    /// 감사 줄 id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub request: Option<Uuid>,
}

impl From<&ChangeMeta> for ChangedBy {
    fn from(m: &ChangeMeta) -> Self {
        Self {
            actor: m.actor.user.clone(),
            user_id: m.actor.user_id,
            source: m.source,
            task: m.actor.task,
            request: m.request,
        }
    }
}

/// 곁 장부의 사건 하나(설계 §4.3 `events`). 열쇠는 (주체 종류, 주체, Raft index) — 한 엔트리가 주체마다 사건 하나
/// 이하라 정확히 한 번이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MeterEvent {
    pub subject: Uuid,
    /// 리더가 찍은 시각(유닉스 ms) — 주체마다 앞 사건보다 작지 않게 올린다
    pub at_ms: u64,
    pub raft_index: u64,
    pub kind: EventKind,
    pub shape: Shape,
    /// 그때 폴더의 경로(`/prod/web`, VM만 — 루트면 `/`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub folder_path: Option<String>,
    /// 출처를 단 쓰기면 그 출처(출처 없는 쓰기는 없음 — 시스템)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub changed_by: Option<ChangedBy>,
    /// 리더 시각이 없는 쓰기(출처를 달지 않은 엔트리)라 앞서 본 리더 시각을 썼다
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub approx_time: bool,
}

// ---- 사용 칸(노드가 시간마다 — 87-3에서 채움) ----

/// 자료 품질 비트(설계 §5.6)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(transparent)]
pub struct Quality(pub u16);

impl Quality {
    pub const PARTIAL: u16 = 1;
    pub const COUNTER_RESET: u16 = 1 << 1;
    pub const ESTIMATED: u16 = 1 << 2;
    pub const LATE: u16 = 1 << 3;
    pub const CLOCK_SKEW: u16 = 1 << 4;
    pub const NO_TAP: u16 = 1 << 5;
    pub const NO_BLOCKSTATS: u16 = 1 << 6;
    pub const BEFORE_START: u16 = 1 << 7;
    /// 전력 몫의 원천이 추정(RAPL·모델)이다(계획 93-3, 설계 §12.2)
    pub const POWER_ESTIMATED: u16 = 1 << 8;

    const NAMES: [(u16, &'static str); 9] = [
        (Self::PARTIAL, "partial"),
        (Self::COUNTER_RESET, "counter_reset"),
        (Self::ESTIMATED, "estimated"),
        (Self::LATE, "late"),
        (Self::CLOCK_SKEW, "clock_skew"),
        (Self::NO_TAP, "no_tap"),
        (Self::NO_BLOCKSTATS, "no_blockstats"),
        (Self::BEFORE_START, "before_start"),
        (Self::POWER_ESTIMATED, "power_estimated"),
    ];

    pub fn has(self, bit: u16) -> bool {
        self.0 & bit != 0
    }

    pub fn with(self, bit: u16) -> Self {
        Self(self.0 | bit)
    }

    /// 켜진 표시의 이름(고정 차례)
    pub fn names(self) -> Vec<&'static str> {
        Self::NAMES
            .iter()
            .filter(|(bit, _)| self.has(*bit))
            .map(|(_, n)| *n)
            .collect()
    }
}

/// VM 하나·UTC 시간 하나·노드 하나·QEMU 인스턴스 하나의 사용 합(설계 §3.1 (나)). 칸 열쇠는 `(vm, hour, node, instance)`이고
/// 같은 열쇠는 덮어쓴다(높은 `rev`가 이김).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UsageSlot {
    pub vm: Uuid,
    /// UTC 시간 번호(유닉스 ms ÷ 3,600,000)
    pub hour: u64,
    pub node: Uuid,
    /// QEMU 인스턴스(켠 시각 ms — 같은 시간에 다시 켠 VM은 칸이 따로)
    pub instance: u64,
    pub rev: u32,
    pub cpu_ns: u64,
    pub disk_read_bytes: u64,
    pub disk_write_bytes: u64,
    pub disk_read_ops: u64,
    pub disk_write_ops: u64,
    /// 게스트 기준(호스트 tap의 tx)
    pub net_rx_bytes: u64,
    pub net_tx_bytes: u64,
    pub net_rx_packets: u64,
    pub net_tx_packets: u64,
    /// 성공한 측정이 덮은 시간(ms)
    pub measured_ms: u64,
    pub quality: Quality,
    /// VM 전력 몫의 적분(mWh, 계획 93-3 — 기능 `usage-energy`가 모든 노드에 있을 때만 쓴다). 0이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub energy_mwh: u64,
    /// 그 전력의 탄소(mg — 잰 때의 강도). 0이면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub co2_mg: u64,
    /// GPU 사용 시간(계획 94 §11 — 풀·프로필마다 GPU 단위 × 초, 풀·프로필 차례). 켠 VM에 GPU 할당이 있고 기능 `gpu`가 모든
    /// 노드에 있을 때만 쓴다. 비면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub gpu: Vec<GpuUsage>,
}

/// GPU 사용 시간 한 줄(계획 94 §11)
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GpuUsage {
    pub pool: String,
    /// vGPU 형식·MIG 프로필(passthrough는 없다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub profile: Option<String>,
    /// GPU 단위 × 초
    pub seconds: u64,
}

/// `list`(풀·프로필 차례)에 `pool`·`profile`의 `seconds`를 더한다(0이면 그대로).
pub fn add_gpu(list: &mut Vec<GpuUsage>, pool: &str, profile: Option<&str>, seconds: u64) {
    if seconds == 0 {
        return;
    }
    let key = (pool, profile);
    match list.binary_search_by(|g| (g.pool.as_str(), g.profile.as_deref()).cmp(&key)) {
        Ok(i) => list[i].seconds = list[i].seconds.saturating_add(seconds),
        Err(i) => list.insert(
            i,
            GpuUsage {
                pool: pool.to_string(),
                profile: profile.map(str::to_string),
                seconds,
            },
        ),
    }
}

/// 사용 칸 합(시간 칸 여럿 또는 날 합)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UsageTotals {
    pub cpu_ns: u64,
    pub disk_read_bytes: u64,
    pub disk_write_bytes: u64,
    pub disk_read_ops: u64,
    pub disk_write_ops: u64,
    pub net_rx_bytes: u64,
    pub net_tx_bytes: u64,
    pub net_rx_packets: u64,
    pub net_tx_packets: u64,
    pub measured_ms: u64,
    pub quality: Quality,
    /// 계획 93-3(0이면 쓰지 않는다)
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub energy_mwh: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub co2_mg: u64,
    /// GPU 사용 시간(계획 94 — 풀·프로필마다 초, 시간 칸을 날 합으로 접어도 남는다). 비면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub gpu: Vec<GpuUsage>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl UsageTotals {
    pub fn add_slot(&mut self, s: &UsageSlot) {
        self.cpu_ns = self.cpu_ns.saturating_add(s.cpu_ns);
        self.disk_read_bytes = self.disk_read_bytes.saturating_add(s.disk_read_bytes);
        self.disk_write_bytes = self.disk_write_bytes.saturating_add(s.disk_write_bytes);
        self.disk_read_ops = self.disk_read_ops.saturating_add(s.disk_read_ops);
        self.disk_write_ops = self.disk_write_ops.saturating_add(s.disk_write_ops);
        self.net_rx_bytes = self.net_rx_bytes.saturating_add(s.net_rx_bytes);
        self.net_tx_bytes = self.net_tx_bytes.saturating_add(s.net_tx_bytes);
        self.net_rx_packets = self.net_rx_packets.saturating_add(s.net_rx_packets);
        self.net_tx_packets = self.net_tx_packets.saturating_add(s.net_tx_packets);
        self.measured_ms = self.measured_ms.saturating_add(s.measured_ms);
        self.quality = Quality(self.quality.0 | s.quality.0);
        self.energy_mwh = self.energy_mwh.saturating_add(s.energy_mwh);
        self.co2_mg = self.co2_mg.saturating_add(s.co2_mg);
        for g in &s.gpu {
            add_gpu(&mut self.gpu, &g.pool, g.profile.as_deref(), g.seconds);
        }
    }

    pub fn add(&mut self, o: &UsageTotals) {
        self.cpu_ns = self.cpu_ns.saturating_add(o.cpu_ns);
        self.disk_read_bytes = self.disk_read_bytes.saturating_add(o.disk_read_bytes);
        self.disk_write_bytes = self.disk_write_bytes.saturating_add(o.disk_write_bytes);
        self.disk_read_ops = self.disk_read_ops.saturating_add(o.disk_read_ops);
        self.disk_write_ops = self.disk_write_ops.saturating_add(o.disk_write_ops);
        self.net_rx_bytes = self.net_rx_bytes.saturating_add(o.net_rx_bytes);
        self.net_tx_bytes = self.net_tx_bytes.saturating_add(o.net_tx_bytes);
        self.net_rx_packets = self.net_rx_packets.saturating_add(o.net_rx_packets);
        self.net_tx_packets = self.net_tx_packets.saturating_add(o.net_tx_packets);
        self.measured_ms = self.measured_ms.saturating_add(o.measured_ms);
        self.quality = Quality(self.quality.0 | o.quality.0);
        self.energy_mwh = self.energy_mwh.saturating_add(o.energy_mwh);
        self.co2_mg = self.co2_mg.saturating_add(o.co2_mg);
        for g in &o.gpu {
            add_gpu(&mut self.gpu, &g.pool, g.profile.as_deref(), g.seconds);
        }
    }
}

/// 날 하나의 시간 칸들을 날 합 하나로 접는다(보존 기간이 지난 시간 칸 — 합은 그대로)
pub fn fold_day<'a>(slots: impl IntoIterator<Item = &'a UsageSlot>) -> UsageTotals {
    let mut t = UsageTotals::default();
    for s in slots {
        t.add_slot(s);
    }
    t
}

/// UTC 날 번호(유닉스 ms ÷ 86,400,000)
pub fn utc_day(ms: u64) -> u32 {
    (ms / MS_PER_DAY) as u32
}

/// 시간 번호의 UTC 날 번호
pub fn day_of_hour(hour: u64) -> u32 {
    (hour / 24) as u32
}

// ---- 구간 셈 ----

/// 값 하나가 이어진 시간 구간 [from_ms, until_ms)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Span<S> {
    pub from_ms: u64,
    pub until_ms: u64,
    pub value: S,
    /// 이 구간을 연 바뀜의 출처
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_by: Option<ChangedBy>,
    /// 이 구간을 연 사건의 Raft index
    pub raft_index: u64,
}

impl<S> Span<S> {
    pub fn len_ms(&self) -> u64 {
        self.until_ms.saturating_sub(self.from_ms)
    }
}

/// 한 주체의 사건(Raft index 차례)을 [from, until)의 구간으로 바꾼다. 사건 하나가 다음 사건(또는 `until`)까지의
/// 구간을 열고, 지우기는 닫는다. `from` 앞의 마지막 사건이 첫 구간의 값이다. 길이 0인 구간은 뺀다.
pub fn spans<S: Clone>(
    events: &[MeterEvent],
    from_ms: u64,
    until_ms: u64,
    pick: impl Fn(&Shape) -> Option<&S>,
) -> Vec<Span<S>> {
    let mut out = Vec::new();
    for (i, e) in events.iter().enumerate() {
        if e.kind == EventKind::Deleted {
            continue;
        }
        let Some(value) = pick(&e.shape) else {
            continue;
        };
        let end = events.get(i + 1).map_or(until_ms, |n| n.at_ms);
        let (a, b) = (e.at_ms.max(from_ms), end.min(until_ms));
        if a < b {
            out.push(Span {
                from_ms: a,
                until_ms: b,
                value: value.clone(),
                changed_by: e.changed_by.clone(),
                raft_index: e.raft_index,
            });
        }
    }
    out
}

/// VM 사건의 구간
pub fn vm_spans(events: &[MeterEvent], from_ms: u64, until_ms: u64) -> Vec<Span<BillingShape>> {
    spans(events, from_ms, until_ms, |s| match s {
        Shape::Vm(v) => Some(v),
        Shape::Volume(_) => None,
    })
}

/// 볼륨 사건의 구간
pub fn volume_spans(events: &[MeterEvent], from_ms: u64, until_ms: u64) -> Vec<Span<VolumeShape>> {
    spans(events, from_ms, until_ms, |s| match s {
        Shape::Volume(v) => Some(v),
        Shape::Vm(_) => None,
    })
}

/// VM에 붙어 있던 볼륨 하나의 크기 구간
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DiskSpan {
    pub volume: Uuid,
    pub from_ms: u64,
    pub until_ms: u64,
    pub size_bytes: u64,
    pub pool: PoolRef,
    /// 그 동안 VM의 전원(꺼진 VM의 디스크도 센다 — 결정 3)
    pub power: Power,
}

/// VM이 볼륨을 붙이고 있던 구간 ∩ 볼륨 크기 구간(설계 §3.1). 볼륨 사건이 없는 볼륨은 빠진다(계량 전에 지운 것).
pub fn attach_join(
    vm: &[Span<BillingShape>],
    volumes: &BTreeMap<Uuid, Vec<Span<VolumeShape>>>,
) -> Vec<DiskSpan> {
    let mut out = Vec::new();
    for seg in vm {
        for id in &seg.value.disks {
            let Some(sizes) = volumes.get(id) else {
                continue;
            };
            for v in sizes {
                let (a, b) = (seg.from_ms.max(v.from_ms), seg.until_ms.min(v.until_ms));
                if a < b {
                    out.push(DiskSpan {
                        volume: *id,
                        from_ms: a,
                        until_ms: b,
                        size_bytes: v.value.size_bytes,
                        pool: v.value.pool.clone(),
                        power: seg.value.power,
                    });
                }
            }
        }
    }
    out
}

/// 할당 적분(정수). 할당 기준 = VM이 있는 동안, 실행 기준 = `power = running`인 동안. 디스크는 전원과 무관.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AllocTotals {
    /// VM이 있던 시간(ms)
    pub present_ms: u64,
    /// 돌던 시간(ms)
    pub running_ms: u64,
    pub vcpu_ms_allocated: u128,
    pub vcpu_ms_running: u128,
    pub memory_mib_ms_allocated: u128,
    pub memory_mib_ms_running: u128,
    pub disk_byte_ms: u128,
}

impl AllocTotals {
    pub fn add(&mut self, o: &AllocTotals) {
        self.present_ms += o.present_ms;
        self.running_ms += o.running_ms;
        self.vcpu_ms_allocated += o.vcpu_ms_allocated;
        self.vcpu_ms_running += o.vcpu_ms_running;
        self.memory_mib_ms_allocated += o.memory_mib_ms_allocated;
        self.memory_mib_ms_running += o.memory_mib_ms_running;
        self.disk_byte_ms += o.disk_byte_ms;
    }

    /// vCPU·시간(소수 셋째 자리 천분수)
    pub fn vcpu_hours_milli(&self, running: bool) -> u128 {
        let v = if running {
            self.vcpu_ms_running
        } else {
            self.vcpu_ms_allocated
        };
        round_div3(v, u128::from(MS_PER_HOUR))
    }

    /// 메모리 GiB·시간(천분수, GiB = 1024 MiB)
    pub fn memory_gib_hours_milli(&self, running: bool) -> u128 {
        let v = if running {
            self.memory_mib_ms_running
        } else {
            self.memory_mib_ms_allocated
        };
        round_div3(v, 1024 * u128::from(MS_PER_HOUR))
    }

    /// 디스크 GiB·시간(천분수)
    pub fn disk_gib_hours_milli(&self) -> u128 {
        round_div3(self.disk_byte_ms, (1u128 << 30) * u128::from(MS_PER_HOUR))
    }

    /// 실행 시간(천분수 시간)
    pub fn running_hours_milli(&self) -> u128 {
        round_div3(u128::from(self.running_ms), u128::from(MS_PER_HOUR))
    }
}

/// VM 구간과 디스크 구간의 할당 적분
pub fn alloc_totals(vm: &[Span<BillingShape>], disks: &[DiskSpan]) -> AllocTotals {
    let mut t = AllocTotals::default();
    for s in vm {
        let len = s.len_ms();
        let len128 = u128::from(len);
        t.present_ms += len;
        t.vcpu_ms_allocated += u128::from(s.value.vcpus) * len128;
        t.memory_mib_ms_allocated += u128::from(s.value.memory_mib) * len128;
        if s.value.power == Power::Running {
            t.running_ms += len;
            t.vcpu_ms_running += u128::from(s.value.vcpus) * len128;
            t.memory_mib_ms_running += u128::from(s.value.memory_mib) * len128;
        }
    }
    for d in disks {
        t.disk_byte_ms += u128::from(d.size_bytes) * u128::from(d.until_ms - d.from_ms);
    }
    t
}

/// `num ÷ den`을 소수 셋째 자리까지 반 올림한 천분수(마지막 한 번만 반올림한다 — 합은 정수에서 낸다)
pub fn round_div3(num: u128, den: u128) -> u128 {
    if den == 0 {
        return 0;
    }
    (num * 1000 + den / 2) / den
}

/// 천분수를 `12.345` 글로(고정 소수 셋째 자리)
pub fn fmt3(milli: u128) -> String {
    format!("{}.{:03}", milli / 1000, milli % 1000)
}

/// 덮은 비율(0~1): 측정이 덮은 시간 ÷ 돌던 시간. 돌던 시간이 0이면 1.
pub fn coverage(measured_ms: u64, running_ms: u64) -> f64 {
    if running_ms == 0 {
        return 1.0;
    }
    (measured_ms as f64 / running_ms as f64).min(1.0)
}

// ---- 기간 자르기 ----

/// 계량 셈의 잘못
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum MeteringError {
    #[error("unknown time zone {0:?}")]
    TimeZone(String),
    #[error("the period is out of range")]
    Range,
    #[error("unknown period {0:?}")]
    Period(String),
}

/// 단계 막대의 단위
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Hour,
    Day,
    /// ISO 주(월요일 시작)
    Week,
    Month,
    Year,
}

/// 기간 조각 하나 [from_ms, until_ms) — `label`은 그 조각이 시작한 지역 날짜·시각
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Period {
    pub from_ms: u64,
    pub until_ms: u64,
    pub label: String,
}

/// 기간을 자른 결과. 사용 칸은 UTC 정시 칸이라 경계가 정시가 아니면(+05:30 등) `hour_aligned`가 거짓이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Periods {
    pub periods: Vec<Period>,
    pub hour_aligned: bool,
}

fn zone(tz: &str) -> Result<jiff::tz::TimeZone, MeteringError> {
    if tz.is_empty() || tz == "UTC" {
        return Ok(jiff::tz::TimeZone::UTC);
    }
    jiff::tz::TimeZone::get(tz).map_err(|_| MeteringError::TimeZone(tz.to_string()))
}

fn zoned(ms: u64, tz: &jiff::tz::TimeZone) -> Result<jiff::ZonedDateTime, MeteringError> {
    let ts =
        jiff::Timestamp::from_millisecond(i64::try_from(ms).map_err(|_| MeteringError::Range)?)
            .map_err(|_| MeteringError::Range)?;
    Ok(ts.to_zoned_datetime(tz.clone()))
}

fn ms_of(z: &jiff::ZonedDateTime) -> Result<u64, MeteringError> {
    u64::try_from(z.timestamp().as_millisecond()).map_err(|_| MeteringError::Range)
}

/// `z`가 든 단계의 시작(지역 달력)
fn step_start(z: &jiff::ZonedDateTime, step: Step) -> Result<jiff::ZonedDateTime, MeteringError> {
    let r = match step {
        Step::Hour => z.with().minute(0).second(0).subsec_nanosecond(0).build(),
        Step::Day => z.start_of_day(),
        Step::Week => {
            let back = i64::from(z.weekday() as i8 - 1);
            z.start_of_day()
                .and_then(|d| d.checked_sub(jiff::Span::new().days(back)))
                .and_then(|d| d.start_of_day())
        }
        Step::Month => z.first_of_month().and_then(|d| d.start_of_day()),
        Step::Year => z.first_of_year().and_then(|d| d.start_of_day()),
    };
    r.map_err(|_| MeteringError::Range)
}

fn step_span(step: Step) -> jiff::Span {
    match step {
        Step::Hour => jiff::Span::new().hours(1),
        Step::Day => jiff::Span::new().days(1),
        Step::Week => jiff::Span::new().weeks(1),
        Step::Month => jiff::Span::new().months(1),
        Step::Year => jiff::Span::new().years(1),
    }
}

fn label(z: &jiff::ZonedDateTime, step: Step) -> String {
    let d = z.date();
    match step {
        Step::Hour => format!("{d} {:02}:00", z.hour()),
        Step::Day | Step::Week => d.to_string(),
        Step::Month => format!("{:04}-{:02}", d.year(), d.month()),
        Step::Year => format!("{:04}", d.year()),
    }
}

/// 가장 많이 자르는 조각 수(한도 — 설계 §7.1 단계 점 수)
pub const MAX_PERIODS: usize = 1000;

/// [from, until)를 시간대 `tz`(IANA 이름, 빈 글이나 `UTC`는 UTC)의 달력 단계로 자른다(첫·끝 조각은 잘린 채). 날의 길이는
/// DST에 따라 23·25시간일 수 있다. 조각이 [`MAX_PERIODS`]를 넘으면 `Range`.
pub fn periods(
    from_ms: u64,
    until_ms: u64,
    step: Step,
    tz: &str,
) -> Result<Periods, MeteringError> {
    let tz = zone(tz)?;
    let mut out = Vec::new();
    let mut hour_aligned = true;
    if from_ms >= until_ms {
        return Ok(Periods {
            periods: out,
            hour_aligned,
        });
    }
    let mut start = step_start(&zoned(from_ms, &tz)?, step)?;
    loop {
        let next = start
            .checked_add(step_span(step))
            .map_err(|_| MeteringError::Range)?;
        let (a, b) = (ms_of(&start)?, ms_of(&next)?);
        let (from, until) = (a.max(from_ms), b.min(until_ms));
        if from < until {
            for edge in [a, b] {
                if edge > from_ms && edge < until_ms && edge % MS_PER_HOUR != 0 {
                    hour_aligned = false;
                }
            }
            out.push(Period {
                from_ms: from,
                until_ms: until,
                label: label(&start, step),
            });
            if out.len() > MAX_PERIODS {
                return Err(MeteringError::Range);
            }
        }
        if b >= until_ms {
            break;
        }
        start = next;
    }
    Ok(Periods {
        periods: out,
        hour_aligned,
    })
}

/// 이름 붙은 기간: 지금에서 거꾸로 잰 롤링 다섯과 달력 여덟(설계 §7.1)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum NamedPeriod {
    #[serde(rename = "1h")]
    LastHour,
    #[serde(rename = "1d")]
    LastDay,
    #[serde(rename = "1w")]
    LastWeek,
    #[serde(rename = "1mo")]
    LastMonth,
    #[serde(rename = "1y")]
    LastYear,
    Today,
    Yesterday,
    ThisWeek,
    PrevWeek,
    ThisMonth,
    PrevMonth,
    ThisYear,
    PrevYear,
}

impl NamedPeriod {
    pub const ALL: [NamedPeriod; 13] = [
        Self::LastHour,
        Self::LastDay,
        Self::LastWeek,
        Self::LastMonth,
        Self::LastYear,
        Self::Today,
        Self::Yesterday,
        Self::ThisWeek,
        Self::PrevWeek,
        Self::ThisMonth,
        Self::PrevMonth,
        Self::ThisYear,
        Self::PrevYear,
    ];

    /// 질의 문자열 이름(`1h`·`this_month`·`prev_month` …)
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LastHour => "1h",
            Self::LastDay => "1d",
            Self::LastWeek => "1w",
            Self::LastMonth => "1mo",
            Self::LastYear => "1y",
            Self::Today => "today",
            Self::Yesterday => "yesterday",
            Self::ThisWeek => "this_week",
            Self::PrevWeek => "prev_week",
            Self::ThisMonth => "this_month",
            Self::PrevMonth => "prev_month",
            Self::ThisYear => "this_year",
            Self::PrevYear => "prev_year",
        }
    }

    pub fn parse(s: &str) -> Result<Self, MeteringError> {
        Self::ALL
            .into_iter()
            .find(|p| p.as_str() == s)
            .ok_or_else(|| MeteringError::Period(s.to_string()))
    }

    /// 지금 `now_ms`, 시간대 `tz`에서의 [from, until). 롤링은 지역 달력으로 거꾸로 잰다(1달 = 같은 날짜·시각의 앞 달).
    /// 달력 기간 중 "이번"은 지금에서 끝난다.
    pub fn resolve(self, now_ms: u64, tz: &str) -> Result<(u64, u64), MeteringError> {
        let tz = zone(tz)?;
        let now = zoned(now_ms, &tz)?;
        let back = |span: jiff::Span| -> Result<(u64, u64), MeteringError> {
            let from = now.checked_sub(span).map_err(|_| MeteringError::Range)?;
            Ok((ms_of(&from)?, now_ms))
        };
        let calendar = |step: Step, prev: bool| -> Result<(u64, u64), MeteringError> {
            let start = step_start(&now, step)?;
            if prev {
                let before = start
                    .checked_sub(step_span(step))
                    .map_err(|_| MeteringError::Range)?;
                Ok((ms_of(&before)?, ms_of(&start)?))
            } else {
                Ok((ms_of(&start)?, now_ms))
            }
        };
        match self {
            Self::LastHour => back(jiff::Span::new().hours(1)),
            Self::LastDay => back(jiff::Span::new().days(1)),
            Self::LastWeek => back(jiff::Span::new().weeks(1)),
            Self::LastMonth => back(jiff::Span::new().months(1)),
            Self::LastYear => back(jiff::Span::new().years(1)),
            Self::Today => calendar(Step::Day, false),
            Self::Yesterday => calendar(Step::Day, true),
            Self::ThisWeek => calendar(Step::Week, false),
            Self::PrevWeek => calendar(Step::Week, true),
            Self::ThisMonth => calendar(Step::Month, false),
            Self::PrevMonth => calendar(Step::Month, true),
            Self::ThisYear => calendar(Step::Year, false),
            Self::PrevYear => calendar(Step::Year, true),
        }
    }
}

#[cfg(test)]
mod tests;
