//! HA 시뮬레이션과 N+1 판정의 형식(계획 81 설계 §3.4~§3.6). 계산은 API(`orbivisor-api`의 `simulate`)가 실제 HA 복구와
//! 같은 함수로 하고, 여기는 결과의 모양이다. 목록은 모두 이름 순이다(같은 입력이면 같은 JSON).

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
    /// VM이 쓸 수 있는 보통 메모리(MiB, 노드 메모리 − hugepages 풀)
    pub mem_usable_mib: u64,
    /// 추정 사용(MiB): 지금 사용 + 옮겨 받은 VM의 지금 RSS(모르면 할당). 노드 부하를 모르면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub mem_used_est_mib: Option<u64>,
    /// 전용 pCPU 수(계획 64 장부의 셈)
    pub dedicated_used: u64,
    /// hugepages 메모리(MiB)
    pub hugepages_used_mib: u64,
    /// 할당이 쓸 수 있는 메모리를 넘는다(실제 HA는 그래도 켠다).
    pub overcommitted: bool,
    /// 추정 사용이 쓸 수 있는 메모리의 95 %를 넘는다.
    pub oom_risk: bool,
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
