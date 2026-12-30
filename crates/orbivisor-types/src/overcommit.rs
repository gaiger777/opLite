//! 오버커밋률 설정(계획 86): 노드에 내주는 vCPU·메모리의 한도. 할당 가능 = 물리 × 비율(설계 §3.1). 값은 백분율 정수로
//! 저장한다(Raft에 부동소수를 두지 않는다 — 화면·CLI는 "×4.0"). 설정이 없으면(`SettingsSpec.overcommit` = None) 한도가
//! 없는 옛 동작이다.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::node::Node;
use crate::numa::{CpuPolicy, HostSets};
use crate::vm::{RunningHardware, Vm, VmSpec};

/// CPU 비율(공유 스레드 대비 vCPU, %): 기본 ×4.0, ×1.0~×16.0
pub const DEFAULT_CPU_PCT: u16 = 400;
pub const MIN_CPU_PCT: u16 = 100;
pub const MAX_CPU_PCT: u16 = 1600;
/// 메모리 비율(보통 메모리 대비, %): 기본 ×1.0, ×0.5~×1.5. ×1.0을 넘기려면 위험 확인이 있어야 한다.
pub const DEFAULT_MEMORY_PCT: u16 = 100;
pub const MIN_MEMORY_PCT: u16 = 50;
pub const MAX_MEMORY_PCT: u16 = 150;

/// 클러스터 오버커밋 설정(설계 §4.1)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct OvercommitSettings {
    /// 공유 CPU 스레드 하나에 내주는 vCPU(%, 100~1600)
    #[cfg_attr(feature = "openapi", schema(minimum = 100, maximum = 1600))]
    pub cpu_pct: u16,
    /// 보통 메모리(hugepages 풀 뺀 것) 대비 내주는 메모리(%, 50~150)
    #[cfg_attr(feature = "openapi", schema(minimum = 50, maximum = 150))]
    pub memory_pct: u16,
    /// 메모리 비율이 어디서든 100을 넘으면 있다: 누가·언제·몇 %까지 위험을 안다고 확인했는지(서버가 적는다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub memory_ack: Option<MemoryRiskAck>,
    /// 노드별 덮어쓰기(노드 id → 값). 지운 노드의 항목은 읽을 때 무시하고 다음 설정 쓰기·노드 지우기가 걷어 낸다.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub nodes: BTreeMap<Uuid, NodeOvercommit>,
}

impl Default for OvercommitSettings {
    /// 추천값(×4.0·×1.0, 덮어쓰기 없음)
    fn default() -> Self {
        Self {
            cpu_pct: DEFAULT_CPU_PCT,
            memory_pct: DEFAULT_MEMORY_PCT,
            memory_ack: None,
            nodes: BTreeMap::new(),
        }
    }
}

/// 노드 하나의 덮어쓰기. 없는 칸은 클러스터 값이다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NodeOvercommit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, minimum = 100, maximum = 1600)
    )]
    pub cpu_pct: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, minimum = 50, maximum = 150)
    )]
    pub memory_pct: Option<u16>,
}

impl NodeOvercommit {
    pub fn is_empty(&self) -> bool {
        self.cpu_pct.is_none() && self.memory_pct.is_none()
    }
}

/// 메모리 ×1.0 초과의 위험 확인(설계 §4.3)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct MemoryRiskAck {
    /// 확인한 주체 이름
    pub by: String,
    /// 확인한 때(유닉스 초)
    pub at: u64,
    /// 확인한 가장 큰 메모리 비율(%). 이보다 더 올리면 다시 확인해야 한다.
    pub max_pct: u16,
}

/// 실효 비율이 어디서 왔나
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// 클러스터 값
    Cluster,
    /// 노드 덮어쓰기(CPU나 메모리 가운데 하나라도)
    Node,
}

/// 노드 하나의 할당 가능 몫(설계 §3.1)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Allocatable {
    /// floor(공유 스레드 × CPU % / 100)
    pub vcpus: u32,
    /// floor((보통 메모리 − 호스트 예약) × 메모리 % / 100), MiB
    pub memory_mib: u64,
    pub cpu_pct: u16,
    pub memory_pct: u16,
    /// 공유 스레드 = 스레드 − 예약 − 전용
    pub shared_threads: u32,
    /// 보통 메모리 = 노드 메모리 − hugepages 풀(MiB)
    pub normal_memory_mib: u64,
    /// 호스트 예약 메모리(MiB, 계획 147 — [`host_reserve`]): 보통 메모리에서 빼고 비율을 곱한다.
    #[serde(default)]
    pub host_reserve_mib: u64,
    pub source: Source,
}

/// 설정 검증 실패(400 `invalid_overcommit`)
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OvercommitError {
    #[error("{0}")]
    Range(String),
    #[error("{0}")]
    Node(String),
}

impl OvercommitSettings {
    /// 노드 `node`의 실효 (CPU %, 메모리 %, 출처)
    pub fn effective(&self, node: Uuid) -> (u16, u16, Source) {
        match self.nodes.get(&node).filter(|o| !o.is_empty()) {
            Some(o) => (
                o.cpu_pct.unwrap_or(self.cpu_pct),
                o.memory_pct.unwrap_or(self.memory_pct),
                Source::Node,
            ),
            None => (self.cpu_pct, self.memory_pct, Source::Cluster),
        }
    }

    /// 어디서든 가장 큰 메모리 %(클러스터 값과 덮어쓰기). 100을 넘으면 위험 확인이 있어야 한다.
    pub fn max_memory_pct(&self) -> u16 {
        self.nodes
            .values()
            .filter_map(|o| o.memory_pct)
            .chain([self.memory_pct])
            .max()
            .unwrap_or(self.memory_pct)
    }

    /// 범위(클러스터·노드 값)와 덮어쓴 노드(있는 노드이고 위트니스가 아님)를 본다. `nodes`는 클러스터의 노드 목록이다.
    pub fn validate(&self, nodes: &[Node]) -> Result<(), OvercommitError> {
        check_cpu(self.cpu_pct, "cpu_pct")?;
        check_memory(self.memory_pct, "memory_pct")?;
        for (id, o) in &self.nodes {
            let Some(node) = nodes.iter().find(|n| n.id == *id) else {
                return Err(OvercommitError::Node(format!(
                    "overcommit.nodes: node {id} not found"
                )));
            };
            if node.spec.witness {
                return Err(OvercommitError::Node(format!(
                    "overcommit.nodes: node {:?} is a witness node and runs no VMs",
                    node.name
                )));
            }
            if let Some(p) = o.cpu_pct {
                check_cpu(p, &format!("overcommit.nodes.{}.cpu_pct", node.name))?;
            }
            if let Some(p) = o.memory_pct {
                check_memory(p, &format!("overcommit.nodes.{}.memory_pct", node.name))?;
            }
        }
        Ok(())
    }
}

fn check_cpu(pct: u16, field: &str) -> Result<(), OvercommitError> {
    if (MIN_CPU_PCT..=MAX_CPU_PCT).contains(&pct) {
        return Ok(());
    }
    Err(OvercommitError::Range(format!(
        "{field}: the CPU ratio must be between 1.0 and 16.0 (100-1600 %, got {pct})"
    )))
}

fn check_memory(pct: u16, field: &str) -> Result<(), OvercommitError> {
    if (MIN_MEMORY_PCT..=MAX_MEMORY_PCT).contains(&pct) {
        return Ok(());
    }
    Err(OvercommitError::Range(format!(
        "{field}: the memory ratio must be between 0.5 and 1.5 (50-150 %, got {pct})"
    )))
}

/// 백분율을 "×4.0"·"×1.25"처럼(소수 둘째 자리까지, 끝의 0은 하나만 남김)
pub fn ratio_text(pct: u16) -> String {
    let whole = pct / 100;
    let frac = pct % 100;
    if frac.is_multiple_of(10) {
        format!("×{whole}.{}", frac / 10)
    } else {
        format!("×{whole}.{frac:02}")
    }
}

/// HA 복구의 비상 CPU 천장(%, 설계 §5.3): 설정할 수 있는 최대(×16.0). 설정 값이 더 크면 그것(지금 범위에서는 늘 이 값).
pub const FAILOVER_CPU_PCT: u16 = MAX_CPU_PCT;
/// HA 복구의 비상 메모리 바닥(%, 설계 §5.3): 보통 메모리 그대로(×1.0). 설정 값이 더 크면(위험을 확인한 ×1.3 등) 그것 —
/// 비상이 스스로 물리(보통 메모리)를 넘기지는 않는다.
pub const FAILOVER_MEMORY_PCT: u16 = 100;

impl Allocatable {
    /// HA 복구(`Admission::Failover`)의 비상 천장: CPU = 공유 스레드 × max(설정, ×16.0), 메모리 = (보통 메모리 − 호스트
    /// 예약) × max(설정, ×1.0) — 비상도 호스트 예약은 넘지 않는다(계획 147). 비율 칸은 그 천장의 비율이고 출처는 그대로다.
    pub fn failover(&self) -> Allocatable {
        let cpu_pct = self.cpu_pct.max(FAILOVER_CPU_PCT);
        let memory_pct = self.memory_pct.max(FAILOVER_MEMORY_PCT);
        let vcpus = u64::from(self.shared_threads) * u64::from(cpu_pct) / 100;
        Allocatable {
            vcpus: u32::try_from(vcpus).unwrap_or(u32::MAX),
            memory_mib: self.vm_memory_mib() * u64::from(memory_pct) / 100,
            cpu_pct,
            memory_pct,
            ..*self
        }
    }

    /// 비율을 곱하는 메모리: 보통 메모리 − 호스트 예약(MiB)
    pub fn vm_memory_mib(&self) -> u64 {
        self.normal_memory_mib.saturating_sub(self.host_reserve_mib)
    }
}

/// 노드 하나의 한도 보기(`GET /capacity`의 `limits`, 미리 보기·시뮬레이션의 노드): 할당 가능, 켜기로 된 VM이 쓴 몫(한도에
/// 걸리는 수 — 스케줄러의 `Inventory::room`과 같은 셈), 만든 모든 VM의 몫(꺼진 것 포함, 템플릿 빼고), 넘침
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeLimits {
    /// 실효 CPU 비율(%)
    pub cpu_pct: u16,
    /// 실효 메모리 비율(%)
    pub memory_pct: u16,
    /// 비율이 클러스터 값인지 이 노드의 덮어쓰기인지
    pub source: Source,
    /// 공유 스레드(물리 — 스레드 − 예약 − 전용)
    pub shared_threads: u32,
    /// 보통 메모리(물리 — 노드 메모리 − hugepages 풀, MiB)
    pub normal_memory_mib: u64,
    /// 호스트 예약 메모리(MiB, 계획 147): 보통 메모리에서 빼고 비율을 곱한다. 이 칸 전의 서버에는 없다(0).
    #[serde(default)]
    pub host_reserve_mib: u64,
    /// 할당 가능 vCPU = floor(공유 스레드 × CPU 비율)
    pub vcpus_allocatable: u32,
    /// 할당 가능 메모리 = floor((보통 메모리 − 호스트 예약) × 메모리 비율), MiB
    pub memory_allocatable_mib: u64,
    /// 켜기로 된 VM(마이그레이션 중이면 원본·대상 둘 다)의 공유 vCPU 합 — 한도에 걸리는 수
    pub vcpus_committed: u64,
    /// 켜기로 된 VM의 보통 메모리 합(MiB, hugepages VM은 0)
    pub memory_committed_mib: u64,
    /// 이 노드에 놓인 모든 VM(꺼진 것 포함, 템플릿 빼고)의 공유 vCPU 합 — "모두 켜면". 시뮬레이션의 노드에는 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub vcpus_defined: Option<u64>,
    /// 그 보통 메모리 합(MiB)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub memory_defined_mib: Option<u64>,
    /// 켜기로 된 VM의 vCPU가 할당 가능을 넘는다(비율을 낮춘 뒤나 HA 비상 복구 뒤 — 도는 VM은 그대로, 새 켜기만 막힘)
    pub over_cpu: bool,
    /// 켜기로 된 VM의 메모리가 할당 가능을 넘는다
    pub over_memory: bool,
}

impl NodeLimits {
    /// 할당 가능 `a`와 켜기로 된 VM의 몫 `(vCPU, MiB)`, 만든 모든 VM의 몫(있으면)으로
    pub fn new(a: &Allocatable, committed: (u64, u64), defined: Option<(u64, u64)>) -> Self {
        Self {
            cpu_pct: a.cpu_pct,
            memory_pct: a.memory_pct,
            source: a.source,
            shared_threads: a.shared_threads,
            normal_memory_mib: a.normal_memory_mib,
            host_reserve_mib: a.host_reserve_mib,
            vcpus_allocatable: a.vcpus,
            memory_allocatable_mib: a.memory_mib,
            vcpus_committed: committed.0,
            memory_committed_mib: committed.1,
            vcpus_defined: defined.map(|d| d.0),
            memory_defined_mib: defined.map(|d| d.1),
            over_cpu: committed.0 > u64::from(a.vcpus),
            over_memory: committed.1 > a.memory_mib,
        }
    }

    /// CPU나 메모리 가운데 하나라도 넘친다.
    pub fn over(&self) -> bool {
        self.over_cpu || self.over_memory
    }
}

/// 노드 한도의 합(온라인 노드)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LimitTotals {
    /// 합에 든 노드 수
    pub nodes: u32,
    pub shared_threads: u64,
    pub normal_memory_mib: u64,
    /// 호스트 예약 메모리의 합(MiB, 계획 147). 이 칸 전의 서버에는 없다(0).
    #[serde(default)]
    pub host_reserve_mib: u64,
    pub vcpus_allocatable: u64,
    pub memory_allocatable_mib: u64,
    pub vcpus_committed: u64,
    pub memory_committed_mib: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub vcpus_defined: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub memory_defined_mib: Option<u64>,
    /// 넘친 노드 수(CPU나 메모리)
    pub over_nodes: u32,
}

impl LimitTotals {
    /// 노드 한도들의 합
    pub fn sum<'a>(limits: impl IntoIterator<Item = &'a NodeLimits>) -> Self {
        let add = |a: Option<u64>, b: Option<u64>| match (a, b) {
            (Some(a), Some(b)) => Some(a + b),
            _ => None,
        };
        let mut t = Self {
            vcpus_defined: Some(0),
            memory_defined_mib: Some(0),
            ..Self::default()
        };
        for l in limits {
            t.nodes += 1;
            t.shared_threads += u64::from(l.shared_threads);
            t.normal_memory_mib += l.normal_memory_mib;
            t.host_reserve_mib += l.host_reserve_mib;
            t.vcpus_allocatable += u64::from(l.vcpus_allocatable);
            t.memory_allocatable_mib += l.memory_allocatable_mib;
            t.vcpus_committed += l.vcpus_committed;
            t.memory_committed_mib += l.memory_committed_mib;
            t.vcpus_defined = add(t.vcpus_defined, l.vcpus_defined);
            t.memory_defined_mib = add(t.memory_defined_mib, l.memory_defined_mib);
            t.over_nodes += u32::from(l.over());
        }
        t
    }
}

/// `POST /overcommit/preview`의 몸: 제안하는 설정(없는 칸은 지금 값, 지금 값도 없으면 추천값). 메모리 위험 확인은 보지
/// 않는다(쓰지 않으므로).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct OvercommitPreviewRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, minimum = 100, maximum = 1600)
    )]
    pub cpu_pct: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(nullable = false, default, minimum = 50, maximum = 150)
    )]
    pub memory_pct: Option<u16>,
    /// 노드 id → 덮어쓰기(준 노드는 이것으로 바꿈 — 두 칸이 모두 없으면 지움, 주지 않은 노드는 지금 덮어쓰기 그대로)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub nodes: BTreeMap<Uuid, NodeOvercommit>,
}

/// `POST /overcommit/preview`의 노드 하나(이름 순)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OvercommitPreviewNode {
    pub id: Uuid,
    pub node: String,
    pub online: bool,
    /// 지금(한도가 없으면 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub before: Option<NodeLimits>,
    /// 제안한 설정으로
    pub after: NodeLimits,
}

/// 제안한 설정으로는 켜지 못하게 되는 꺼진 VM(지금은 켤 수 있음)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OvercommitPreviewVm {
    pub id: Uuid,
    pub name: String,
    /// 사람 말 까닭(가장 여유 있는 노드)
    pub reason: String,
}

/// `POST /overcommit/preview`의 답(쓰지 않음): 노드마다 지금 → 제안, 합, 바로 넘치는 노드, 더는 켜지 못하는 꺼진 VM,
/// HA N+1 판정 지금 → 제안
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct OvercommitPreview {
    /// 평가한 설정(제안을 지금 값에 합친 것)
    pub settings: OvercommitSettings,
    /// 위트니스가 아닌 노드(이름 순, 오프라인 포함)
    pub nodes: Vec<OvercommitPreviewNode>,
    /// 온라인 노드의 합(지금 — 한도가 없으면 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub totals_before: Option<LimitTotals>,
    pub totals_after: LimitTotals,
    /// 제안한 설정으로 바로 넘치는 노드 이름(이름 순 — 도는 VM은 그대로, 새 켜기만 막힘)
    pub over: Vec<String>,
    /// 지금은 켤 수 있으나 제안한 설정으로는 어느 노드에도 들지 않는 꺼진 VM(이름 순, 볼 수 있는 것만)
    pub blocked_vms: Vec<OvercommitPreviewVm>,
    /// 볼 수 없어 `blocked_vms`에서 뺀 수
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub hidden_vms: u32,
    /// HA N+1 판정(지금 → 제안). HA 노드가 없으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ha_before: Option<crate::simulate::ReadinessLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ha_after: Option<crate::simulate::ReadinessLevel>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl OvercommitPreviewRequest {
    /// 지금 설정 `current`(없으면 추천값)에 합친 제안. 메모리 위험 확인은 지금 것 그대로다.
    pub fn apply(&self, current: Option<&OvercommitSettings>) -> OvercommitSettings {
        let mut next = current.cloned().unwrap_or_default();
        if let Some(p) = self.cpu_pct {
            next.cpu_pct = p;
        }
        if let Some(p) = self.memory_pct {
            next.memory_pct = p;
        }
        for (id, o) in &self.nodes {
            if o.is_empty() {
                next.nodes.remove(id);
            } else {
                next.nodes.insert(*id, *o);
            }
        }
        next
    }
}

/// 공유 스레드: 노드 스레드 − 예약 CPU − 전용 CPU(`GET /capacity`의 셈과 같다 — `capacity::node_capacity`)
pub fn shared_threads(node: &Node) -> u32 {
    let resources = node.spec.host_resources.as_ref();
    let (reserved, dedicated) = match (node.status.topology.as_ref(), resources) {
        (Some(t), _) => {
            let s = HostSets::new(resources, t);
            (s.reserved.len(), s.dedicated.len())
        }
        (None, Some(r)) => (
            r.reserved_cpus.len(),
            r.dedicated_cpus.difference(&r.reserved_cpus).len(),
        ),
        (None, None) => (0, 0),
    };
    let left = u64::from(node.status.cpus)
        .saturating_sub(reserved as u64)
        .saturating_sub(dedicated as u64);
    u32::try_from(left).unwrap_or(u32::MAX)
}

/// 노드의 보통 메모리: 노드 메모리에서 hugepages 풀을 뺀 것(계획 64 §7). 토폴로지가 없으면 노드 메모리 그대로다.
pub fn normal_memory_mib(node: &Node) -> u64 {
    let pools: u64 = node.status.topology.as_ref().map_or(0, |t| {
        t.nodes
            .iter()
            .map(|n| n.memory_mib.saturating_sub(n.small_memory_mib()))
            .sum()
    });
    node.status.memory_mib.saturating_sub(pools)
}

/// 자동 호스트 예약의 바탕(MiB, 계획 147): 호스트 OS·orbivisord·Raft·sanlock 몫
pub const AUTO_RESERVE_BASE_MIB: u64 = 1024;
/// 자동 호스트 예약에 더하는 노드 메모리의 몫(%): VM마다 QEMU 덧몫·페이지 표·커널 버퍼처럼 메모리와 함께 느는 것
pub const AUTO_RESERVE_PCT: u64 = 5;
/// 자동 호스트 예약의 상한(MiB) — 큰 노드도 8 GiB까지(더 필요하면 노드마다 정한다)
pub const AUTO_RESERVE_MAX_MIB: u64 = 8192;
/// 자동 호스트 예약은 노드 메모리의 이 몫(%)을 넘지 않는다(작은 시험 노드에서 VM 자리가 없어지지 않게)
pub const AUTO_RESERVE_MAX_PCT: u64 = 25;
/// 직접 정한 호스트 예약도 VM에 이만큼(MiB)은 남겨야 한다(400 `invalid_host_resources`)
pub const MIN_VM_MEMORY_MIB: u64 = 512;
/// 메모리를 아직 알리지 않은 노드에 둘 수 있는 예약의 상한(16 TiB)
pub const MAX_RESERVE_UNKNOWN_MIB: u64 = 16 << 20;

/// 자동 호스트 예약(MiB, 계획 147): min(1 GiB + 노드 메모리의 5 %, 8 GiB, 노드 메모리의 25 %). 8 GiB 노드는 1,433 MiB,
/// 64 GiB는 4,300 MiB, 140 GiB부터는 8 GiB다.
pub fn auto_host_reserve_mib(memory_mib: u64) -> u64 {
    (AUTO_RESERVE_BASE_MIB + memory_mib.saturating_mul(AUTO_RESERVE_PCT) / 100)
        .min(AUTO_RESERVE_MAX_MIB)
        .min(memory_mib.saturating_mul(AUTO_RESERVE_MAX_PCT) / 100)
}

/// 호스트 예약이 어디서 왔나
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum ReserveSource {
    /// 자동([`auto_host_reserve_mib`])
    Auto,
    /// 노드 설정 `host_resources.reserved_memory_mib`
    Node,
}

/// 노드의 호스트 예약 메모리(계획 147)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostReserve {
    /// VM 자리에서 빼는 메모리(MiB)
    pub mib: u64,
    pub source: ReserveSource,
}

/// 노드의 호스트 예약 메모리: 노드 설정이 있으면 그것(보통 메모리를 넘지 않게), 없으면 자동. 위트니스는 VM을 돌리지 않아
/// 0이다. 스케줄러·HA·시뮬레이션·예측·`GET /capacity`가 모두 이 값을 쓴다([`vm_memory_mib`]).
pub fn host_reserve(node: &Node) -> HostReserve {
    if node.spec.witness {
        return HostReserve {
            mib: 0,
            source: ReserveSource::Auto,
        };
    }
    match node
        .spec
        .host_resources
        .as_ref()
        .and_then(|r| r.reserved_memory_mib)
    {
        Some(mib) => HostReserve {
            mib: mib.min(normal_memory_mib(node)),
            source: ReserveSource::Node,
        },
        None => HostReserve {
            mib: auto_host_reserve_mib(node.status.memory_mib).min(normal_memory_mib(node)),
            source: ReserveSource::Auto,
        },
    }
}

/// [`host_reserve`]의 MiB
pub fn host_reserve_mib(node: &Node) -> u64 {
    host_reserve(node).mib
}

/// VM에 줄 수 있는 보통 메모리: 보통 메모리 − 호스트 예약(MiB, 계획 147)
pub fn vm_memory_mib(node: &Node) -> u64 {
    normal_memory_mib(node).saturating_sub(host_reserve_mib(node))
}

/// 직접 정한 호스트 예약 `mib`가 노드 `node`에 맞는지: VM에 [`MIN_VM_MEMORY_MIB`]는 남아야 한다. 노드가 메모리를 알리지
/// 않았으면(0) 보지 않는다.
pub fn check_host_reserve(node: &Node, mib: u64) -> Result<(), String> {
    let normal = normal_memory_mib(node);
    if node.status.memory_mib == 0 {
        // 메모리를 아직 모르는 노드: 알린 뒤 VM 자리가 늘 0이 되는 엉뚱한 값만 막는다(보안 검토)
        if mib <= MAX_RESERVE_UNKNOWN_MIB {
            return Ok(());
        }
        return Err(format!(
            "reserved_memory_mib: {mib} MiB is more than {MAX_RESERVE_UNKNOWN_MIB} MiB (node {:?} has not reported its memory yet)",
            node.name
        ));
    }
    if mib.saturating_add(MIN_VM_MEMORY_MIB) <= normal {
        return Ok(());
    }
    Err(format!(
        "reserved_memory_mib: {mib} MiB leaves less than {MIN_VM_MEMORY_MIB} MiB for VMs on node {:?} ({normal} MiB of normal memory)",
        node.name
    ))
}

/// 노드 `node`의 할당 가능 몫(순수 — 설계 §3.1). 전용 CPU·예약 CPU·hugepages·호스트 예약 메모리(계획 147)는 비율과 무관하게
/// 빠진다.
pub fn allocatable(node: &Node, s: &OvercommitSettings) -> Allocatable {
    let (cpu_pct, memory_pct, source) = s.effective(node.id);
    let shared_threads = shared_threads(node);
    let normal_memory_mib = normal_memory_mib(node);
    let host_reserve_mib = host_reserve_mib(node);
    let vcpus = u64::from(shared_threads) * u64::from(cpu_pct) / 100;
    Allocatable {
        vcpus: u32::try_from(vcpus).unwrap_or(u32::MAX),
        memory_mib: normal_memory_mib.saturating_sub(host_reserve_mib) * u64::from(memory_pct)
            / 100,
        cpu_pct,
        memory_pct,
        shared_threads,
        normal_memory_mib,
        host_reserve_mib,
        source,
    }
}

/// 스펙 `spec`(도는 VM이면 그 하드웨어 기록 `hw`)이 공유 vCPU 몫으로 쓰는 vCPU: 전용 정책이면 0, 아니면 스펙과 도는
/// vCPU(핫플러그로 늘린 것) 가운데 큰 것(설계 §3.2). 도는 VM은 켤 때 기록한 정책을 본다.
pub fn shared_vcpus(spec: &VmSpec, hw: Option<&RunningHardware>) -> u32 {
    let policy = hw.map_or(spec.cpu.policy, |hw| hw.cpu.policy);
    if policy == CpuPolicy::Dedicated {
        return 0;
    }
    spec.cpu.vcpus().max(hw.map_or(0, RunningHardware::vcpus))
}

/// VM이 공유 vCPU 몫으로 쓰는 vCPU([`shared_vcpus`])
pub fn vm_shared_vcpus(vm: &Vm) -> u32 {
    shared_vcpus(&vm.spec, vm.status.hardware.as_ref())
}

#[cfg(test)]
mod tests {
    use crate::node::{NodeSpec, NodeStatus};
    use crate::numa::HostResources;
    use crate::resource::Resource;
    use crate::vm::{CpuSpec, MachineType, PowerState};

    use super::*;

    /// 호스트 예약 없음(`reserved_memory_mib: 0` — 계획 147 앞의 셈을 보는 시험). 예약은 [`auto_node`]가 본다.
    fn node(cpus: u32, memory_mib: u64) -> Node {
        let mut n = Resource::new(
            "n1",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: Some(HostResources {
                    reserved_memory_mib: Some(0),
                    ..Default::default()
                }),
                address: "a".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        n.status = NodeStatus {
            online: true,
            cpus,
            memory_mib,
            ..Default::default()
        };
        n
    }

    /// CPU 0..cpus, 한 호스트 노드, 2M 풀 `pages`개, 예약·전용
    fn topo_node(cpus: u32, memory_mib: u64, pages: u64, reserved: &str, dedicated: &str) -> Node {
        let mut n = node(cpus, memory_mib);
        n.status.topology = Some(
            serde_json::from_value(serde_json::json!({
                "sockets": 1, "threads_per_core": 1, "cpus": format!("0-{}", cpus - 1),
                "pinning": true, "cpuset": true, "probed_at": 1,
                "nodes": [{"id": 0, "cpus": format!("0-{}", cpus - 1), "memory_mib": memory_mib,
                           "hugepages": [{"size_kib": 2048, "total": pages}]}],
            }))
            .unwrap(),
        );
        n.spec.host_resources = Some(HostResources {
            reserved_memory_mib: Some(0),
            reserved_cpus: reserved.parse().unwrap(),
            dedicated_cpus: dedicated.parse().unwrap(),
            hugepages: Vec::new(),
        });
        n
    }

    fn settings(cpu_pct: u16, memory_pct: u16) -> OvercommitSettings {
        OvercommitSettings {
            cpu_pct,
            memory_pct,
            ..Default::default()
        }
    }

    /// 할당 가능 = floor(공유 스레드 × CPU %) · floor(보통 메모리 × 메모리 %): 스레드·예약·전용 × 100/125/400/1600,
    /// hugepages 풀 있음·없음 × 50/100/150, 공유 스레드 0
    #[test]
    fn allocatable_is_shared_threads_and_normal_memory_times_the_ratio() {
        let plain = node(8, 16384);
        let topo = topo_node(8, 16384, 0, "", "");
        // 예약 1(cpu 0), 전용 2(cpu 1-2) → 공유 5; 2M 풀 1024개 = 2 GiB → 보통 14 GiB
        let split = topo_node(8, 16384, 1024, "0", "1-2");
        // topology 없이 설정만: 전용에서 예약을 뺀다(0-2 전용, 0 예약 → 전용 2, 예약 1)
        let mut no_topo = node(8, 16384);
        no_topo.spec.host_resources = Some(HostResources {
            reserved_memory_mib: Some(0),
            reserved_cpus: "0".parse().unwrap(),
            dedicated_cpus: "0-2".parse().unwrap(),
            hugepages: Vec::new(),
        });
        let all_dedicated = topo_node(4, 4096, 0, "0", "1-3");
        for (n, threads, normal) in [
            (&plain, 8, 16384),
            (&topo, 8, 16384),
            (&split, 5, 14336),
            (&no_topo, 5, 16384),
            (&all_dedicated, 0, 4096),
        ] {
            for (cpu, vcpus) in [(100, 1), (125, 0), (400, 4), (1600, 16)] {
                let a = allocatable(n, &settings(cpu, 100));
                let want = if cpu == 125 {
                    threads * 125 / 100
                } else {
                    threads * vcpus
                };
                assert_eq!(a.vcpus, want, "{} {cpu}", n.name);
                assert_eq!(a.shared_threads, threads);
            }
            for mem in [50, 100, 150] {
                let a = allocatable(n, &settings(400, mem));
                assert_eq!(a.memory_mib, normal * u64::from(mem) / 100);
                assert_eq!(a.normal_memory_mib, normal);
                assert_eq!((a.cpu_pct, a.memory_pct), (400, mem));
                assert_eq!(a.source, Source::Cluster);
            }
        }
        // floor: 5 × 1.25 = 6.25 → 6, 8 × 1.25 = 10, 14335 MiB × 1.5 = 21502.5 → 21502
        assert_eq!(allocatable(&split, &settings(125, 100)).vcpus, 6);
        assert_eq!(allocatable(&plain, &settings(125, 100)).vcpus, 10);
        assert_eq!(
            allocatable(&node(1, 14335), &settings(100, 150)).memory_mib,
            21502
        );
        assert_eq!(allocatable(&all_dedicated, &settings(1600, 100)).vcpus, 0);
    }

    /// 노드 덮어쓰기는 준 칸만 바꾸고 출처는 `node`다.
    #[test]
    fn node_overrides_replace_only_the_given_ratio() {
        let n = node(8, 16384);
        let mut s = settings(400, 100);
        s.nodes.insert(
            n.id,
            NodeOvercommit {
                cpu_pct: Some(800),
                memory_pct: None,
            },
        );
        let a = allocatable(&n, &s);
        assert_eq!((a.vcpus, a.memory_mib, a.source), (64, 16384, Source::Node));
        s.nodes.insert(n.id, NodeOvercommit::default());
        assert_eq!(allocatable(&n, &s).source, Source::Cluster);
        assert_eq!(s.effective(Uuid::nil()), (400, 100, Source::Cluster));
        s.nodes.insert(
            Uuid::nil(),
            NodeOvercommit {
                cpu_pct: None,
                memory_pct: Some(130),
            },
        );
        assert_eq!(s.max_memory_pct(), 130);
        assert_eq!(s.effective(Uuid::nil()), (400, 130, Source::Node));
    }

    fn vm(cores: u16, policy: CpuPolicy) -> Vm {
        let spec = VmSpec {
            encryption: None,
            guest_os: None,
            scsi_controller: false,
            hugepages: None,
            numa: None,
            cpu: CpuSpec {
                emulator: None,
                policy,
                thread_policy: None,
                flags: Vec::new(),
                sockets: 1,
                cores,
                model: Default::default(),
                max_vcpus: Some(16),
            },
            memory_mib: 1024,
            firmware: Default::default(),
            machine: MachineType::Virt,
            disks: vec![],
            nics: vec![],
            power: PowerState::Running,
            restart: Default::default(),
            node: None,
            snapshot_schedule: None,
            ha: None,
            placement: None,
            max_memory_mib: None,
            replication: Vec::new(),
            cdroms: vec![],
            cloud_init: None,
            template: false,
            tpm: false,
            secure_boot: false,
            guest_agent: None,
            folder: None,
            gpu_guest_metrics: false,
            usb: vec![],
            shares: vec![],
            memory_guarantee_mib: None,
            gpu_policy: None,
            gpus: vec![],
            hardened: false,
            confidential: None,
            container: None,
            ft: None,
            appliance: None,
        };
        Resource::new("v", spec)
    }

    /// 전용 VM은 0, 공유 VM은 스펙과 도는 vCPU(핫플러그로 늘린 것) 가운데 큰 것
    #[test]
    fn shared_vcpus_skip_dedicated_vms_and_count_hotplugged_cpus() {
        let mut v = vm(4, CpuPolicy::Shared);
        assert_eq!(vm_shared_vcpus(&v), 4);
        assert_eq!(vm_shared_vcpus(&vm(4, CpuPolicy::Dedicated)), 0);
        // 도는 하드웨어가 6 vCPU(실행 중 늘림), 스펙은 아직 4
        let mut hw = RunningHardware::legacy(&v.spec);
        hw.layout = Some(serde_json::from_value(serde_json::json!({
            "vcpus": 6, "max_memory_mib": 1024, "plugged_mib": 0, "ports": 0, "boot_disks": 0, "boot_nics": 0
        })).unwrap());
        v.status.hardware = Some(hw.clone());
        assert_eq!(vm_shared_vcpus(&v), 6);
        // 스펙을 8로 늘렸으나 아직 꽂지 않음 → 8
        v.spec.cpu.cores = 8;
        assert_eq!(vm_shared_vcpus(&v), 8);
        // 전용으로 켠 기록이면 스펙이 공유여도 0
        hw.cpu.policy = CpuPolicy::Dedicated;
        v.status.hardware = Some(hw);
        assert_eq!(vm_shared_vcpus(&v), 0);
    }

    /// 범위: CPU 100~1600, 메모리 50~150, 덮어쓰기는 있는 노드·위트니스 아님
    #[test]
    fn validation_checks_ranges_and_override_nodes() {
        let n = node(8, 16384);
        let mut witness = node(1, 1024);
        witness.name = "w".into();
        witness.spec.witness = true;
        let nodes = vec![n.clone(), witness.clone()];
        for (cpu, mem, ok) in [
            (100, 50, true),
            (1600, 150, true),
            (400, 100, true),
            (99, 100, false),
            (1601, 100, false),
            (400, 49, false),
            (400, 151, false),
            (0, 0, false),
        ] {
            assert_eq!(
                settings(cpu, mem).validate(&nodes).is_ok(),
                ok,
                "{cpu} {mem}"
            );
        }
        let mut s = settings(400, 100);
        s.nodes.insert(
            n.id,
            NodeOvercommit {
                cpu_pct: Some(1700),
                memory_pct: None,
            },
        );
        assert!(matches!(s.validate(&nodes), Err(OvercommitError::Range(m)) if m.contains("n1")));
        s.nodes.insert(
            n.id,
            NodeOvercommit {
                cpu_pct: None,
                memory_pct: Some(40),
            },
        );
        assert!(matches!(s.validate(&nodes), Err(OvercommitError::Range(_))));
        s.nodes.clear();
        s.nodes.insert(witness.id, NodeOvercommit::default());
        assert!(
            matches!(s.validate(&nodes), Err(OvercommitError::Node(m)) if m.contains("witness"))
        );
        s.nodes.clear();
        s.nodes.insert(Uuid::nil(), NodeOvercommit::default());
        assert!(
            matches!(s.validate(&nodes), Err(OvercommitError::Node(m)) if m.contains("not found"))
        );
    }

    #[test]
    fn ratios_read_as_multipliers_and_round_trip() {
        assert_eq!(ratio_text(400), "×4.0");
        assert_eq!(ratio_text(1600), "×16.0");
        assert_eq!(ratio_text(125), "×1.25");
        assert_eq!(ratio_text(150), "×1.5");
        assert_eq!(ratio_text(90), "×0.9");
        assert_eq!(ratio_text(105), "×1.05");
        let mut s = settings(400, 130);
        s.memory_ack = Some(MemoryRiskAck {
            by: "alice".into(),
            at: 1,
            max_pct: 130,
        });
        let json = serde_json::to_value(&s).unwrap();
        assert!(json.get("nodes").is_none());
        assert_eq!(
            serde_json::from_value::<OvercommitSettings>(json).unwrap(),
            s
        );
        assert!(
            serde_json::from_value::<OvercommitSettings>(
                serde_json::json!({"cpu_pct": 400, "memory_pct": 100, "x": 1})
            )
            .is_err()
        );
    }

    /// HA 비상 천장(설계 §5.3): CPU는 설정과 상관없이 ×16.0(설정할 수 있는 최대), 메모리는 max(설정, ×1.0) — ×0.5·×0.9는
    /// 보통 메모리까지만(물리를 넘지 않음), 위험을 확인한 ×1.3은 ×1.3. 경계는 floor.
    #[test]
    fn failover_ceiling_is_cpu_x16_and_memory_never_beyond_normal_unless_acknowledged() {
        // 공유 스레드 6(8 − 예약 1 − 전용 1), 보통 메모리 8192 − 2M × 512 = 7168
        let n = topo_node(8, 8192, 512, "0", "1");
        for (cpu, mem, want_vcpus, want_mib) in [
            (100, 50, 96, 7168),
            (400, 90, 96, 7168),
            (400, 100, 96, 7168),
            (1600, 125, 96, 8960),
            (125, 150, 96, 10752),
        ] {
            let a = allocatable(&n, &settings(cpu, mem));
            let f = a.failover();
            assert_eq!(
                (f.vcpus, f.memory_mib),
                (want_vcpus, want_mib),
                "{cpu} {mem}"
            );
            assert_eq!(f.cpu_pct, FAILOVER_CPU_PCT);
            assert_eq!(f.memory_pct, mem.max(FAILOVER_MEMORY_PCT));
            // 보통 메모리(물리)를 넘는 것은 설정이 이미 넘을 때뿐이다.
            assert!(f.memory_mib <= a.normal_memory_mib.max(a.memory_mib));
            assert!(f.vcpus >= a.vcpus && f.memory_mib >= a.memory_mib);
            assert_eq!(
                (f.shared_threads, f.normal_memory_mib, f.source),
                (6, 7168, a.source)
            );
        }
        // floor: 보통 메모리 1001 MiB × 1.25 = 1251.25 → 1251
        let odd = node(3, 1001);
        let f = allocatable(&odd, &settings(100, 125)).failover();
        assert_eq!((f.vcpus, f.memory_mib), (48, 1251));
    }

    /// 한도 보기: 정확히 할당 가능 = 넘침 아님, 1 넘음 = 넘침. 합은 넘친 노드 수와 만든 VM 칸(모두 있을 때만)을 더한다.
    #[test]
    fn node_limits_flag_overflow_past_the_boundary_and_sum() {
        let a = allocatable(&node(4, 8192), &settings(100, 100));
        let at = NodeLimits::new(&a, (4, 8192), Some((8, 9000)));
        assert!(!at.over_cpu && !at.over_memory && !at.over());
        let past = NodeLimits::new(&a, (5, 8193), None);
        assert!(past.over_cpu && past.over_memory);
        let t = LimitTotals::sum([&at, &past]);
        assert_eq!((t.nodes, t.vcpus_allocatable, t.vcpus_committed), (2, 8, 9));
        assert_eq!((t.over_nodes, t.vcpus_defined), (1, None));
        let t = LimitTotals::sum([&at]);
        assert_eq!(
            (t.vcpus_defined, t.memory_defined_mib),
            (Some(8), Some(9000))
        );
        assert_eq!(serde_json::to_value(at).unwrap()["source"], "cluster");
        assert!(
            serde_json::to_value(past)
                .unwrap()
                .get("vcpus_defined")
                .is_none()
        );
    }

    /// 미리 보기 요청: 준 칸만 지금 값(없으면 추천값)에 얹고, 노드 덮어쓰기는 준 노드만 바꾸며 빈 덮어쓰기는 지운다.
    #[test]
    fn preview_requests_merge_onto_the_current_setting() {
        let id = Uuid::from_u128(7);
        let req: OvercommitPreviewRequest =
            serde_json::from_value(serde_json::json!({ "memory_pct": 120 })).unwrap();
        assert_eq!(req.apply(None), settings(400, 120));
        let mut now = settings(800, 100);
        now.nodes.insert(
            id,
            NodeOvercommit {
                cpu_pct: Some(200),
                memory_pct: None,
            },
        );
        let req: OvercommitPreviewRequest = serde_json::from_value(serde_json::json!({
            "cpu_pct": 300, "nodes": { id.to_string(): {} }
        }))
        .unwrap();
        let next = req.apply(Some(&now));
        assert_eq!((next.cpu_pct, next.memory_pct), (300, 100));
        assert!(next.nodes.is_empty());
        assert!(
            serde_json::from_value::<OvercommitPreviewRequest>(serde_json::json!({ "x": 1 }))
                .is_err()
        );
    }

    /// 자동 호스트 예약이 정해진 노드(`host_resources` 없음 — 계획 147)
    fn auto_node(cpus: u32, memory_mib: u64) -> Node {
        let mut n = node(cpus, memory_mib);
        n.spec.host_resources = None;
        n
    }

    /// 자동 예약 = min(1 GiB + 5 %, 8 GiB, 25 %): 작은 노드는 25 %, 8 GiB 시험실 노드는 1,433 MiB, 큰 노드는 8 GiB
    #[test]
    fn the_automatic_host_reserve_grows_with_memory_and_is_capped() {
        for (memory, reserve) in [
            (0, 0),
            (2048, 512),
            (4096, 1024),
            (7680, 1408),
            (8192, 1433),
            (16384, 1843),
            (65536, 4300),
            (143_360, 8192),
            (1_048_576, 8192),
        ] {
            assert_eq!(auto_host_reserve_mib(memory), reserve, "{memory} MiB");
        }
    }

    /// 실효 예약: 설정이 없으면 자동, 있으면 그 값(0 포함, 보통 메모리를 넘지 않게), 위트니스는 0. VM 몫 = 보통 메모리 −
    /// hugepages 풀 − 예약.
    #[test]
    fn host_reserve_is_automatic_unless_the_node_sets_one() {
        let auto = auto_node(8, 16384);
        assert_eq!(
            host_reserve(&auto),
            HostReserve {
                mib: 1843,
                source: ReserveSource::Auto
            }
        );
        assert_eq!(vm_memory_mib(&auto), 16384 - 1843);
        // 2M 풀 1024개(2 GiB)는 예약과 따로 빠진다.
        let mut pools = topo_node(8, 16384, 1024, "", "");
        pools
            .spec
            .host_resources
            .as_mut()
            .unwrap()
            .reserved_memory_mib = None;
        assert_eq!(normal_memory_mib(&pools), 14336);
        assert_eq!(vm_memory_mib(&pools), 14336 - 1843);
        let mut set = auto_node(8, 16384);
        set.spec.host_resources = Some(HostResources {
            reserved_memory_mib: Some(4096),
            ..Default::default()
        });
        assert_eq!(
            host_reserve(&set),
            HostReserve {
                mib: 4096,
                source: ReserveSource::Node
            }
        );
        assert_eq!(vm_memory_mib(&set), 12288);
        assert_eq!(host_reserve_mib(&node(8, 16384)), 0);
        // 보통 메모리보다 큰 값(저장된 뒤 메모리가 줄어든 노드)은 보통 메모리에서 멈춘다.
        set.spec
            .host_resources
            .as_mut()
            .unwrap()
            .reserved_memory_mib = Some(1 << 30);
        assert_eq!(host_reserve_mib(&set), 16384);
        assert_eq!(vm_memory_mib(&set), 0);
        let mut witness = auto_node(2, 4096);
        witness.spec.witness = true;
        assert_eq!(host_reserve_mib(&witness), 0);
    }

    /// 할당 가능 메모리 = (보통 메모리 − 예약) × 비율, HA 비상 천장도 예약을 넘지 않는다. 한도 보기에 예약이 실린다.
    #[test]
    fn allocatable_memory_leaves_the_host_reserve_out_before_the_ratio() {
        let n = auto_node(8, 16384);
        let a = allocatable(&n, &settings(400, 150));
        assert_eq!(a.normal_memory_mib, 16384);
        assert_eq!(a.host_reserve_mib, 1843);
        assert_eq!(a.memory_mib, (16384 - 1843) * 150 / 100);
        let low = allocatable(&n, &settings(400, 50));
        assert_eq!(low.failover().memory_mib, 16384 - 1843);
        let l = NodeLimits::new(&a, (0, a.memory_mib + 1), None);
        assert_eq!(l.host_reserve_mib, 1843);
        assert!(l.over_memory);
    }

    /// 직접 정한 예약은 VM에 512 MiB는 남겨야 한다(hugepages 풀도 빼고 본다). 메모리를 모르는 노드는 보지 않는다.
    #[test]
    fn a_set_host_reserve_must_leave_memory_for_vms() {
        let n = auto_node(8, 16384);
        assert!(check_host_reserve(&n, 0).is_ok());
        assert!(check_host_reserve(&n, 16384 - 512).is_ok());
        let e = check_host_reserve(&n, 16384 - 511).unwrap_err();
        assert!(e.contains("leaves less than 512 MiB for VMs"), "{e}");
        let pools = topo_node(8, 16384, 1024, "", "");
        assert!(check_host_reserve(&pools, 14336 - 512).is_ok());
        assert!(check_host_reserve(&pools, 14336 - 511).is_err());
        // 넘치는 값도 거절(덧셈이 돌아 감기지 않는다)
        assert!(check_host_reserve(&n, u64::MAX).is_err());
        assert!(check_host_reserve(&auto_node(8, 0), 1 << 20).is_ok());
        assert!(check_host_reserve(&auto_node(8, 0), u64::MAX).is_err());
        assert_eq!(auto_host_reserve_mib(u64::MAX), AUTO_RESERVE_MAX_MIB);
    }
}
