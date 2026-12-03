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
    /// floor(보통 메모리 × 메모리 % / 100), MiB
    pub memory_mib: u64,
    pub cpu_pct: u16,
    pub memory_pct: u16,
    /// 공유 스레드 = 스레드 − 예약 − 전용
    pub shared_threads: u32,
    /// 보통 메모리 = 노드 메모리 − hugepages 풀(MiB)
    pub normal_memory_mib: u64,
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

/// 노드 `node`의 할당 가능 몫(순수 — 설계 §3.1). 전용 CPU·예약 CPU·hugepages는 비율과 무관하게 빠진다.
pub fn allocatable(node: &Node, s: &OvercommitSettings) -> Allocatable {
    let (cpu_pct, memory_pct, source) = s.effective(node.id);
    let shared_threads = shared_threads(node);
    let normal_memory_mib = normal_memory_mib(node);
    let vcpus = u64::from(shared_threads) * u64::from(cpu_pct) / 100;
    Allocatable {
        vcpus: u32::try_from(vcpus).unwrap_or(u32::MAX),
        memory_mib: normal_memory_mib * u64::from(memory_pct) / 100,
        cpu_pct,
        memory_pct,
        shared_threads,
        normal_memory_mib,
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

    fn node(cpus: u32, memory_mib: u64) -> Node {
        let mut n = Resource::new(
            "n1",
            NodeSpec {
                sdn: None,
                host_resources: None,
                address: "a".into(),
                maintenance: false,
                witness: false,
                roles: None,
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
}
