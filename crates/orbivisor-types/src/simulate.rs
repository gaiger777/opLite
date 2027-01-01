//! HA 시뮬레이션과 N+1 판정의 형식(계획 81 설계 §3.4~§3.6). 계산은 API(`orbivisor-api`의 `simulate`)가 실제 HA 복구와
//! 같은 함수로 하고, 여기는 결과의 모양이다. 목록은 모두 이름 순이다(같은 입력이면 같은 JSON).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 옮기는 HA VM 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SimMove {
    pub vm: Uuid,
    pub vm_name: String,
    /// 죽은 노드
    pub from: Uuid,
    pub from_name: String,
    pub to: Uuid,
    pub to_name: String,
    /// 어기고 놓는 배치 규칙(`ha_may_violate`인 hard 규칙, 이름 순)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub broken_rules: Vec<String>,
    /// 노드 로컬 풀 디스크를 대상의 복제본으로 켠다: 그 복제본의 시점(유닉스 초 — 그 뒤 쓰기는 잃는다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub replica_at: Option<u64>,
    /// `state: stopped` HA VM: 옮기되 켜지 않는다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub stays_stopped: bool,
}

/// 놓을 곳이 없는 HA VM 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SimStranded {
    pub vm: Uuid,
    pub vm_name: String,
    pub from: Uuid,
    pub from_name: String,
    /// 실제 복구가 VM의 `last_error`에 남길 문구(노드 조건·배치 규칙·TPM 사본·복제본)
    pub reason: String,
    /// `state: stopped` HA VM(켜지 않으므로 N+1 판정의 "못 켬"에 세지 않는다)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub stays_stopped: bool,
}

/// 죽은 노드에서 켜져 있던 HA가 아닌 VM(꺼진 채 남는다)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SimVmRef {
    pub vm: Uuid,
    pub vm_name: String,
    pub from: Uuid,
    pub from_name: String,
}

/// 복구 뒤 받을 수 있는 노드 하나의 상태. 메모리는 보통 메모리(hugepages 풀과 hugepages VM은 뺀다)다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SimNodeAfter {
    pub node: Uuid,
    pub name: String,
    /// 이 장애로 옮겨 받은 HA VM 수
    pub received: u32,
    /// 자리 잡은 VM의 vCPU 합
    pub vcpus_alloc: u32,
    /// 자리 잡은 VM에 할당한 보통 메모리 합(MiB)
    pub mem_alloc_mib: u64,
    /// VM이 쓸 수 있는 보통 메모리(MiB, 노드 메모리 − hugepages 풀 − 호스트 예약(계획 147))
    pub mem_usable_mib: u64,
    /// 추정 사용(MiB): 지금 사용 + 옮겨 받은 VM의 지금 RSS(모르면 할당). 노드 부하를 모르면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub mem_used_est_mib: Option<u64>,
    /// 전용 pCPU 수(계획 64 장부의 셈)
    pub dedicated_used: u64,
    /// hugepages 메모리(MiB)
    pub hugepages_used_mib: u64,
    /// 넘침: 오버커밋 한도가 없으면 할당이 쓸 수 있는 메모리를 넘는다(실제 HA는 그래도 켠다). 한도가 있으면(계획 86) 켜기로
    /// 된 VM의 몫이 이 노드의 설정 비율(할당 가능)을 넘는다 — HA 비상 복구가 CPU ×16·메모리 max(설정, ×1.0)까지 허용해 넘긴
    /// 것이다(`limits.over_cpu`·`over_memory`).
    pub overcommitted: bool,
    /// 추정 사용이 보통 메모리(호스트 예약을 빼지 않은 것 — 잰 사용에 호스트 몫이 들어 있다)의 95 %를 넘는다.
    pub oom_risk: bool,
    /// 오버커밋 한도가 있으면 복구 뒤 이 노드의 한도(설정 비율 — 비상 천장이 아님). 만든 모든 VM의 칸은 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub limits: Option<crate::overcommit::NodeLimits>,
}

/// 노드 집합이 죽었을 때 HA 복구가 할 일
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SimFailure {
    /// 죽은 노드 이름(이름 순)
    pub failed: Vec<String>,
    /// 옮기는 HA VM(복구 차례)
    pub moves: Vec<SimMove>,
    /// 놓을 곳이 없는 HA VM(복구 차례)
    pub stranded: Vec<SimStranded>,
    /// 꺼진 채 남는 HA가 아닌 VM(이름 순)
    pub not_ha: Vec<SimVmRef>,
    /// 받을 수 있는 노드의 복구 뒤 상태(이름 순)
    pub nodes_after: Vec<SimNodeAfter>,
    /// 요청자가 볼 수 없는(폴더 권한) VM이라 위 목록에서 이름·id 없이 뺀 수(리뷰 1)
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub hidden_vms: u32,
}

/// N+1 판정
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ReadinessLevel {
    /// 어느 노드 하나가 죽어도 모든 HA VM이 넘침·규칙 위반 없이 켜진다.
    Ok,
    /// 못 켜는 HA VM은 없지만 메모리 넘침(`overcommitted`·`oom_risk`)이나 `ha_may_violate` 위반이 있다.
    Degraded,
    /// 어떤 노드가 죽으면 못 켜는 HA VM이 있다.
    Insufficient,
}

/// 설정 `ha_reserve`가 지금 지켜지는지(HA VM 시작의 409 `ha_capacity`와 같은 메모리 합)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ReserveCheck {
    /// HA 가능·온라인·유지보수 아님·종료 표시 없는 노드의 메모리 합(MiB)
    pub capacity_mib: u64,
    /// 복구 자리로 비워 두는 몫(MiB)
    pub reserve_mib: u64,
    /// 그 노드들에 자리 잡은 켜진 VM과 곧 옮겨 올 HA VM의 메모리 합(MiB)
    pub used_mib: u64,
    /// `used ≤ capacity − reserve`
    pub ok: bool,
}

/// 노드 하나가 죽으면(N+1의 한 경우)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeFailureSummary {
    pub node: Uuid,
    pub name: String,
    /// 그 노드의 HA VM(복구할 것) 수
    pub ha_vms: u32,
    /// 옮기는 수
    pub moves: u32,
    /// 놓을 곳이 없는 HA VM
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub stranded: Vec<SimStranded>,
    /// 어기고 놓는 규칙(이름 순)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub broken_rules: Vec<String>,
    /// 옮겨 받아 할당이 넘치는 노드(이름 순)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub overcommitted_nodes: Vec<String>,
    /// 옮겨 받아 추정 사용이 95 %를 넘는 노드(이름 순)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub oom_risk_nodes: Vec<String>,
    /// 복구 뒤 받을 수 있는 노드들의 `max(0, 쓸 수 있는 − 할당)` 합(MiB)
    pub spare_mib: u64,
    pub level: ReadinessLevel,
    /// 요청자가 볼 수 없는(폴더 권한) VM이라 `stranded`에서 이름·id 없이 뺀 수(리뷰 1)
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub hidden_vms: u32,
}

/// N+1 판정: HA 가능 노드 하나하나가 죽을 때의 결과로
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HaReadiness {
    pub level: ReadinessLevel,
    /// 가장 나쁜 단일 장애 뒤 남는 메모리(MiB): 노드마다 [`NodeFailureSummary::spare_mib`]의 최솟값. "이만큼의 HA VM을
    /// 더해도 N+1"의 근사(조각남은 무시 — 정확한 답은 VM 더하기 시뮬레이션).
    pub spare_mib: u64,
    /// 남는 메모리가 가장 적은 장애 노드
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub worst: Option<String>,
    /// 설정 `ha_reserve`가 있으면 지금 지켜지는지
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub reserve: Option<ReserveCheck>,
    /// HA 가능 노드마다(이름 순)
    pub nodes: Vec<NodeFailureSummary>,
}

/// `GET /ha/readiness`의 응답(리더의 마지막 미리 고르기 결과, 리더가 `ReadPlacement` 답에 싣는다)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HaReadinessReport {
    /// 판정. 리더가 아직 한 번도 미리 고르지 않았으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub readiness: Option<HaReadiness>,
    /// 계산한 때(유닉스 초)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub computed_at: Option<u64>,
    /// 리더가 복구 중이거나(그동안 미리 고르기를 쉰다) 결과가 미리 고르는 간격의 세 배보다 오래됐다.
    pub stale: bool,
}

/// `POST /simulate`의 몸
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct SimulateRequest {
    /// 차례대로 적용할 단계(1~16)
    pub steps: Vec<SimStep>,
    /// 리더가 아는 부하로 순서를 매긴다. false면 할당 메모리만 본다(완전히 결정적).
    #[serde(default = "yes")]
    #[cfg_attr(feature = "openapi", schema(default = true))]
    pub use_load: bool,
    /// 끝 상태에서 N+1을 다시 잰다.
    #[serde(default = "yes")]
    #[cfg_attr(feature = "openapi", schema(default = true))]
    pub readiness: bool,
}

fn yes() -> bool {
    true
}

fn one() -> u32 {
    1
}

/// 시뮬레이션 단계 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SimStep {
    /// 노드 `like`를 본뜬 가짜 노드를 더한다.
    AddNodes(SimAddNodes),
    /// 가짜 VM을 하나씩 스케줄러로 놓는다.
    AddVms(SimAddVms),
    /// 노드를 유지보수로 두고 비운다(비우기 Task의 차례·대상 고르기).
    Drain(SimDrain),
    /// 노드(여럿·레이블의 노드 모두)가 죽는다(HA 복구).
    Fail(SimFail),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct SimAddNodes {
    /// 본뜰 노드 이름(CPU·메모리·토폴로지·아키텍처·브리지·SDN·방화벽·펌웨어 능력·CPU 모델·HA 펜싱). 위트니스는 안 된다.
    pub like: String,
    #[serde(default = "one")]
    #[cfg_attr(feature = "openapi", schema(default = 1, minimum = 1))]
    pub count: u32,
    /// 본뜬 노드의 레이블 위에 덮어쓸 레이블
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub labels: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct SimAddVms {
    #[serde(default = "one")]
    #[cfg_attr(feature = "openapi", schema(default = 1, minimum = 1))]
    pub count: u32,
    #[serde(default = "one")]
    #[cfg_attr(feature = "openapi", schema(default = 1, minimum = 1))]
    pub vcpus: u32,
    pub memory_mib: u32,
    /// 디스크(풀의 프로비전에 더한다)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub disks: Vec<SimDisk>,
    /// HA VM이면 그 정책(`state: started`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ha: Option<SimHa>,
    /// VM 레이블(배치 규칙의 `vm_tag`가 본다)
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub labels: std::collections::BTreeMap<String, String>,
    /// CPU 정책(`dedicated`면 전용 pCPU)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub cpu_policy: Option<crate::numa::CpuPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub hugepages: Option<crate::numa::PageSize>,
    /// GPU 청구(계획 94 — 화면 VM 만들기의 자리 미리 보기). 가짜 VM에는 노드가 없어 수동 장치(`device`)는 받지 않는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub gpus: Vec<crate::gpu::GpuRequest>,
    /// 노드 그룹 배치(`VmSpec.placement`의 `node_group`·`mode`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub placement: Option<crate::vm::VmPlacement>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct SimDisk {
    pub pool: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct SimHa {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub group: Option<String>,
    /// 복구 순서(0~100, 기본 50)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub priority: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct SimDrain {
    pub node: String,
}

/// 죽는 노드: 이름들이나 레이블(`key=value` — 그 레이블의 노드 모두, 영역 장애) 둘 중 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct SimFail {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub nodes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, example = "zone=rack-a")
    )]
    pub node_tag: Option<String>,
}

/// `POST /simulate`의 응답
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SimulateResponse {
    /// 처음 상태의 상태 머신 리비전
    pub revision: u64,
    /// 리더의 부하로 순서를 매겼다(`use_load`이고 리더에 물었다).
    pub scored: bool,
    /// 단계마다(요청 차례)
    pub steps: Vec<SimStepResult>,
    /// 끝 상태의 N+1 판정(`readiness`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub readiness: Option<HaReadiness>,
    /// 끝 상태의 용량(`GET /capacity`와 같은 셈)
    pub capacity_after: crate::capacity::Capacity,
    /// 실제와 다를 수 있는 점
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub warnings: Vec<String>,
}

/// 단계 하나의 결과
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SimStepResult {
    AddNodes(SimAddNodesResult),
    AddVms(SimAddVmsResult),
    Drain(SimDrainResult),
    Fail(SimFailure),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SimAddNodesResult {
    /// 더한 가짜 노드 이름(`sim-<like>-<n>`)
    pub nodes: Vec<String>,
    /// 더한 CPU 스레드·메모리(MiB)
    pub cpus: u32,
    pub memory_mib: u64,
    /// 따라오는 공유 풀(이름 순). 로컬 풀은 따라오지 않는다.
    pub shared_pools: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SimAddVmsResult {
    /// 놓은 VM(차례)
    pub placed: Vec<SimPlaced>,
    /// 놓지 못한 VM(차례): 스케줄러의 문구 또는 `ha_capacity`
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub refused: Vec<SimRefused>,
    /// 디스크를 더한 풀(이름 순)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub pools: Vec<SimPoolAfter>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SimPlaced {
    pub vm_name: String,
    pub node: Uuid,
    pub node_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SimRefused {
    pub vm_name: String,
    /// 영어 문구(API·CLI 사용자, 모르는 `code`를 만난 화면이 그대로 보인다)
    pub reason: String,
    /// 화면이 번역할 까닭의 종류(비우기: `hvf_node`·`placement_rule`·`local_disks`·`no_capacity`·`affinity_partner`·
    /// `affinity_partner_hidden`·`local_cdrom`·`local_cdrom_hidden`, 스케줄러: `cpu_not_migratable`·`node_untrusted`·`cpu_model`·
    /// `numa`·`qemu_version`·`overcommit`). 없으면 `reason`만 있다(VM 더하기, 옛 노드).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub code: Option<String>,
    /// 글에 넣을 값(`rules`·`vm`·`iso`·`pool`, `cpu_not_migratable`의 `flags`, `node_untrusted`·`cpu_model`·`numa`·`qemu_version`의 `node`,
    /// `overcommit`의 `need_vcpus`·`need_mib`·`node`·`left_vcpus`·`vcpus`·`left_mib`·`total_mib`)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub params: BTreeMap<String, String>,
}

impl SimRefused {
    /// code 없는 까닭(영어 문구만)
    pub fn new(vm_name: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            vm_name: vm_name.into(),
            reason: reason.into(),
            code: None,
            params: BTreeMap::new(),
        }
    }
}

/// 디스크를 더한 뒤 풀 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SimPoolAfter {
    pub pool: String,
    /// 볼륨 크기 합(바이트)
    pub provisioned_bytes: u64,
    /// 노드가 잰 풀 전체(바이트, 모르면 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub total_bytes: Option<u64>,
    /// 프로비전이 전체를 넘는다(씬 프로비전이면 실패가 아니라 넘침 시작).
    pub overflows: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SimDrainResult {
    pub node: String,
    /// 옮기는 VM(비우기 차례)
    pub moved: Vec<SimDrainMove>,
    /// 옮기지 못해 남는 VM: 비우기 Task가 남길 이유
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub blocked: Vec<SimRefused>,
    /// 요청자가 볼 수 없는(폴더 권한) VM이라 위 목록에서 이름·id 없이 뺀 수(리뷰 1)
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub hidden_vms: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SimDrainMove {
    pub vm: Uuid,
    pub vm_name: String,
    pub to: Uuid,
    pub to_name: String,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}
