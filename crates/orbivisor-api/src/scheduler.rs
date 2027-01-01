//! `spec.node`가 비어 있는 VM을 시작할 때 노드를 고른다(설계 3.3).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_reconciler::cpu::{CpuContext, CpuRefusal};
use orbivisor_types::cluster::ClusterSpec;
use orbivisor_types::cpu::{self, Baseline, CpuCatalogSpec};
use orbivisor_types::ft::MAX_FT_GUESTS;
use orbivisor_types::gpu::{
    GpuAssignment, GpuHost, GpuPool, GpuPoolSpec, GpuShortage, NodeGpus, NodeGroup, NodeGroupSpec,
    ReserveEffect, ReserveFor, Strictness, gpu_fits, groups_of, is_member, reserve_effect,
};
use orbivisor_types::hotplug;
use orbivisor_types::lb_proxy::PROXY_LABEL;
use orbivisor_types::network::{Network, NetworkSpec, USER_NETWORK};
use orbivisor_types::node::{
    CPU_MODELS, GPU, MIGRATE_MACHINE_PIN, Node, NodeSpec, ShutdownAction, all_have, ha_capable,
};
use orbivisor_types::numa::{
    self, Demand, HostFree, HostLimits, HostPlacement, HostSets, HostUsage, HostView, NodeTopology,
    NumaRefusal, ResolvedNuma,
};
use orbivisor_types::overcommit::{self, Allocatable, OvercommitSettings};
use orbivisor_types::placement::{
    HaGroup, HaGroupSpec, PlacementRule, PlacementRuleSpec, RuleKind,
};
use orbivisor_types::qemu_version;
use orbivisor_types::reclaim;
use orbivisor_types::replication::{ReplicaVolume, replica_ready};
use orbivisor_types::sdn::ChassisState;
use orbivisor_types::settings::{HaReserve, SETTINGS_NAME, SettingsSpec};
use orbivisor_types::share::{ShareSpec, SharedFolder};
use orbivisor_types::simulate::ReserveCheck;
use orbivisor_types::storage::{
    StoragePool, StoragePoolSpec, Volume, VolumeSpec, is_shared, pool_format_known_on,
    pool_formats, pool_usable_on,
};
use orbivisor_types::vm::{Arch, DiskMove, HaState, PowerState, RunningHardware, Vm, VmSpec};
use uuid::Uuid;

use crate::placement::{self, Assign, Load, Seat};
use crate::score::Scorer;
use crate::tasks::ft_protect::cannot_pair;

/// [`schedule`]가 노드를 고르지 못한 이유
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ScheduleError {
    /// 노드 조건([`node_fits`])에 맞는 노드가 없다.
    #[error(
        "no node can run this VM (needs an online node that is not a witness or in maintenance, has the architecture of its machine type, can reach its storage pools, has the bridges of its networks, is an SDN (OVN) chassis for VMs on SDN networks, has the physical networks (physnets) of its provider networks, has a firewall (nftables) for VMs with security groups, can run its CPU model, has room for its dedicated CPUs, hugepages and NUMA layout, has free GPUs of its gpu pools (and room for its memory without overcommit) for a GPU VM, is in its node group and not reserved by a node group for other VMs and, for an HA VM, has HA fencing)"
    )]
    NoNode,
    /// GPU VM: 노드 조건에 맞는 노드가 없고, GPU 자리가 모자란 노드가 있다(409 `insufficient_gpu`, 계획 94-3). 글은
    /// [`GpuShortage::summary`]다.
    #[error("{0}")]
    InsufficientGpu(String),
    /// 노드 조건에 맞는 노드는 있지만 모두 이 hard 규칙(이름 순)을 어긴다.
    #[error("placement rules leave no node for this VM: {}", .0.join(", "))]
    PlacementRule(Vec<String>),
}

/// 스케줄러가 보는 클러스터 상태
#[derive(Debug, Clone, Default)]
pub struct Inventory {
    pub nodes: Vec<Node>,
    pub vms: Vec<Vm>,
    pub volumes: Vec<Volume>,
    pub pools: Vec<StoragePool>,
    pub networks: Vec<Network>,
    /// 배치 규칙과 HA 그룹([`crate::placement`])
    pub rules: Vec<PlacementRule>,
    pub groups: Vec<HaGroup>,
    /// CPU 카탈로그(이름 = 해시, 계획 63). 모든 노드가 `cpu-models`를 알릴 때만 읽는다.
    pub cpu_catalogs: BTreeMap<String, Arc<CpuCatalogSpec>>,
    /// 아키텍처마다 클러스터 CPU 기준(`ClusterStatus.cpu_baselines`)
    pub cpu_baselines: BTreeMap<Arch, Baseline>,
    /// 클러스터 숨김 목록(설정 `cpu.mask`)
    pub cpu_mask: Vec<String>,
    /// 오버커밋 한도(설정 `overcommit`, 계획 86). 없으면 한도 없는 옛 동작이다 — [`Inventory::room`]이 지금 셈 그대로를
    /// 돌려주고 노드 조건이 한도를 보지 않는다.
    pub limits: Option<OvercommitSettings>,
    /// 메모리 회수가 켜졌다(설정 `memory_reclaim`, 계획 188): 한도가 있으면 보장 메모리의 합도 본다([`Inventory::room_check`]).
    pub reclaim: bool,
    /// GPU 풀(계획 94). GPU 청구가 없는 VM은 보지 않는다.
    pub gpu_pools: Vec<GpuPool>,
    /// 노드 그룹(계획 94 §8 — 멤버는 리더가 계산한 `status.members`). 비면 그룹이 배치에 주는 영향이 없다.
    pub node_groups: Vec<NodeGroup>,
    /// 폴더 id → 부모(계획 101 — 예약 `for: folder`의 하위 트리 판정). 그런 예약이 있는 그룹이 없으면 읽지 않아 비어 있다.
    pub folder_parents: BTreeMap<Uuid, Option<Uuid>>,
    /// 호스트 신뢰의 모드와 지금 신뢰되지 않은 노드 → 까닭(모드가 off면 비었다). `enforce`면 모든 VM에(계획 105 §3.5), 아니면
    /// 신뢰를 요구하는 VM에만(계획 205) 건다([`Inventory::not_trusted`]).
    pub trust_mode: orbivisor_types::host_trust::HostTrustMode,
    pub untrusted: BTreeMap<Uuid, String>,
    pub trust_folders: orbivisor_types::host_trust::TrustFolders,
    /// 공유 폴더(계획 194). VM에 붙인 것의 풀을 찾는 데 쓴다.
    pub shares: Vec<SharedFolder>,
    /// 아직 만들지 않은 볼륨(계획 175 컨테이너 루트): 풀을 쓸 수 있으면 어느 노드에든 만들 수 있다.
    pub unplaced: BTreeSet<Uuid>,
}

/// 부하 분산기마다 그 프록시들을 되도록 서로 다른 노드에 놓는 규칙(저장하지 않는다, 계획 178-2). 노드가 모자라 겹치면 다른 규칙처럼
/// `rule_violations`에 보인다. 푸는 것은 [`crate::lb_proxy`]다.
fn proxy_rules(vms: &[Vm]) -> Vec<PlacementRule> {
    let lbs: BTreeSet<Uuid> = (vms.iter())
        .filter_map(|v| Some(v.spec.appliance?.load_balancer))
        .collect();
    lbs.into_iter()
        .map(|lb| {
            let spec = PlacementRuleSpec {
                kind: RuleKind::SoftAntiAffinity,
                vms: vec![],
                vm_tag: Some(format!("{PROXY_LABEL}={lb}")),
                nodes: vec![],
                node_tag: None,
                node_group: None,
                weight: Some(100),
                enabled: true,
                ha_may_violate: false,
            };
            PlacementRule::new(PROXY_RULE, spec)
        })
        .collect()
}

/// [`proxy_rules`]의 이름
const PROXY_RULE: &str = "load-balancer-proxies";

/// 풀어 둔 CPU 카탈로그(이름 = 내용의 해시라 한 번 풀면 바뀌지 않는다). `Inventory::load`는 VM API·HA·균형 조정·건강
/// tick마다 불리고 x86 카탈로그 하나가 40 KB이므로 해시마다 한 번만 푼다(리뷰 2 #9).
static CATALOG_CACHE: std::sync::LazyLock<std::sync::Mutex<BTreeMap<String, Arc<CpuCatalogSpec>>>> =
    std::sync::LazyLock::new(Default::default);

/// 캐시가 이보다 커지면 지금 노드가 알린 것만 남긴다.
const CATALOG_CACHE_MAX: usize = 64;

/// 노드들이 알린 카탈로그(이름 = 해시). 노드가 알리지 않은 카탈로그(정리 작업이 1시간 뒤 지움)는 읽지 않는다. 리소스가
/// 아직 없는 해시는 빠진다(작업자처럼 "카탈로그가 아직 없음"으로 본다). 풀어 둔 것은 다시 풀지 않는다.
pub(crate) fn node_catalogs(
    cluster: &Cluster,
    nodes: &[Node],
) -> Result<BTreeMap<String, Arc<CpuCatalogSpec>>, ClusterError> {
    let hashes: BTreeSet<&str> = nodes
        .iter()
        .filter_map(|n| n.status.cpu.as_ref())
        .map(|c| c.catalog.as_str())
        .filter(|h| !h.is_empty())
        .collect();
    let mut out = BTreeMap::new();
    let mut missing = Vec::new();
    {
        let cache = CATALOG_CACHE.lock().unwrap();
        for h in &hashes {
            match cache.get(*h) {
                Some(c) => {
                    out.insert(h.to_string(), c.clone());
                }
                None => missing.push(*h),
            }
        }
    }
    let mut found = Vec::new();
    for h in missing {
        if let Some(c) = cluster.get_by_name::<CpuCatalogSpec>(h)? {
            found.push((c.name, Arc::new(c.spec)));
        }
    }
    if !found.is_empty() {
        let mut cache = CATALOG_CACHE.lock().unwrap();
        for (name, c) in found {
            cache.insert(name.clone(), c.clone());
            out.insert(name, c);
        }
        if cache.len() > CATALOG_CACHE_MAX {
            cache.retain(|k, _| hashes.contains(k.as_str()));
        }
    }
    Ok(out)
}

/// 노드 조건이 보는 VM의 CPU
#[derive(Debug, Clone, Copy)]
enum VmCpu<'a> {
    /// 새로 켠다(켜기·HA 복구·복제): 스펙을 그 노드에서 지금 기준·숨김 목록으로 해석한다.
    Start,
    /// 도는 VM을 옮긴다: 켤 때 기록한 CPU 그대로다(받는 쪽은 기록으로 켠다). 둘째는 지금 도는 노드다.
    Running(&'a RunningHardware, Option<Uuid>),
}

impl<'a> VmCpu<'a> {
    /// 하드웨어 기록이 있으면(도는 VM) 그것, 없으면 새로 켜는 것으로 본다.
    fn of(vm: &'a Vm) -> Self {
        vm.status
            .hardware
            .as_ref()
            .map_or(VmCpu::Start, |hw| VmCpu::Running(hw, vm.status.node))
    }
}

impl Inventory {
    /// 모든 노드가 공유 LVM 위 qcow2([`LVM_SHARED_QCOW2`](orbivisor_types::node::LVM_SHARED_QCOW2))를 아는지(계획 91
    /// §15.3 — 모르는 노드가 있는 동안 공유 LVM은 raw만 담는다)
    pub fn lvm_shared_qcow2(&self) -> bool {
        self.nodes.iter().all(|n| {
            n.status
                .features
                .iter()
                .any(|f| f == orbivisor_types::node::LVM_SHARED_QCOW2)
        })
    }

    pub fn load(cluster: &Cluster) -> Result<Self, ClusterError> {
        let mut inv = Self {
            nodes: cluster.list::<NodeSpec>()?.1,
            vms: cluster.list::<VmSpec>()?.1,
            volumes: cluster.list::<VolumeSpec>()?.1,
            pools: cluster.list::<StoragePoolSpec>()?.1,
            networks: cluster.list::<NetworkSpec>()?.1,
            rules: cluster.list::<PlacementRuleSpec>()?.1,
            groups: cluster.list::<HaGroupSpec>()?.1,
            gpu_pools: cluster.list::<GpuPoolSpec>()?.1,
            node_groups: cluster.list::<NodeGroupSpec>()?.1,
            shares: cluster.list::<ShareSpec>()?.1,
            ..Self::default()
        };
        inv.rules.extend(proxy_rules(&inv.vms));
        let folders = cluster.list::<orbivisor_types::folder::FolderSpec>()?.1;
        inv.trust_folders = orbivisor_types::host_trust::TrustFolders::new(&folders);
        if inv.node_groups.iter().any(|g| {
            g.spec
                .reserve
                .as_ref()
                .is_some_and(|r| r.for_ == ReserveFor::Folder)
        }) {
            inv.folder_parents = folders.iter().map(|f| (f.id, f.spec.parent)).collect();
        }
        let settings = cluster
            .get_by_name::<SettingsSpec>(SETTINGS_NAME)?
            .map(|s| s.spec);
        inv.limits = settings.as_ref().and_then(|s| s.overcommit.clone());
        inv.reclaim = settings
            .as_ref()
            .and_then(|s| s.memory_reclaim)
            .is_some_and(|r| r.enabled);
        inv.trust_mode = settings
            .as_ref()
            .map(|s| s.host_trust().mode)
            .unwrap_or_default();
        inv.untrusted = crate::host_trust::untrusted_nodes(cluster, inv.trust_mode, &inv.nodes)?;
        // 업그레이드 중에는 작업자도 CPU를 보지 않는다(카탈로그·기준도 아직 없다).
        if all_have(&inv.nodes, CPU_MODELS) {
            inv.cpu_catalogs = node_catalogs(cluster, &inv.nodes)?;
            inv.cpu_baselines = cluster
                .list::<ClusterSpec>()?
                .1
                .into_iter()
                .next()
                .map(|c| c.status.cpu_baselines)
                .unwrap_or_default();
            inv.cpu_mask = settings
                .and_then(|s| s.cpu)
                .map(|c| c.mask)
                .unwrap_or_default();
        }
        Ok(inv)
    }

    /// 노드가 신뢰되지 않아 `spec`의 VM을 새로 받지 못하면 그 까닭(`node_untrusted`): 호스트 신뢰가 `enforce`거나(계획 105 §3.5) VM이나
    /// 폴더가 신뢰된 노드를 요구한다(계획 205).
    pub(crate) fn not_trusted(&self, spec: &VmSpec, node: &Node) -> Option<String> {
        use orbivisor_types::host_trust::HostTrustMode;
        let rule = match self.trust_mode {
            HostTrustMode::Enforce => "host trust is enforced".to_string(),
            _ => self.trust_folders.requirement(spec)?.to_string(),
        };
        let why = match self.trust_mode {
            HostTrustMode::Off => "host trust is off",
            _ => self.untrusted.get(&node.id)?,
        };
        Some(format!(
            "node {:?} is not trusted: {why} (node_untrusted: {rule})",
            node.name
        ))
    }

    /// 노드 `node`의 CPU 해석 문맥. 작업자가 켤 때 쓰는 것과 같은 규칙이다([`CpuContext::from_parts`]) — 그래야 고른
    /// 노드가 켜기를 거절하지 않는다. 업그레이드 중이거나 노드의 아키텍처·가속기를 모르면 None(작업자도 CPU를 보지
    /// 않는다).
    pub fn cpu_context(&self, node: &Node) -> Option<CpuContext> {
        CpuContext::from_parts(
            &self.nodes,
            node,
            |hash| self.cpu_catalogs.get(hash).cloned(),
            &self.cpu_baselines,
            &self.cpu_mask,
        )
    }

    /// VM의 CPU를 노드가 켤 수 있는지(계획 63 §10). `host`·`max`는 늘 된다. 그 밖에는 노드가 카탈로그를 알렸고 그
    /// 리소스가 있으며 `can_run`이어야 한다 — `NodeStatus.cpu`가 없거나 빈 해시이거나 카탈로그가 아직 없는 노드는
    /// `host`·`max`만 켠다.
    fn cpu_fits(&self, spec: &VmSpec, node: &Node, cpu: VmCpu<'_>) -> Result<(), String> {
        // 라이브 마이그레이션을 막는 플래그(`+invtsc`)로 도는 VM은 어디로도 옮기지 못한다(리뷰 2 #3). 비우기·균형
        // 조정·HA 검사가 이 까닭을 보인다.
        if let VmCpu::Running(hw, Some(from)) = cpu
            && from != node.id
            && let Some(r) = &hw.cpu_resolved
        {
            let blockers = r.migration_blockers();
            if !blockers.is_empty() {
                return Err(migration_blocked(&blockers));
            }
        }
        if let VmCpu::Running(hw, Some(from)) = cpu
            && from != node.id
        {
            self.qemu_fits(hw, node)?;
        }
        let Some(ctx) = self.cpu_context(node) else {
            return Ok(());
        };
        let name = &node.name;
        let resolved = match cpu {
            VmCpu::Start => ctx.resolve(&spec.cpu),
            VmCpu::Running(hw, _) => match &hw.cpu_resolved {
                Some(r) => Ok(r.clone()),
                // 계획 63 전 기록: 명령줄처럼 모델만 편다.
                None => cpu::resolve(&hw.cpu, ctx.arch, ctx.accel, None, &[], None),
            },
        }
        .map_err(|e| format!("node {name:?} cannot use the VM's CPU: {e}"))?;
        ctx.check(&resolved).map_err(|e| match e {
            CpuRefusal::Cannot(message) => message,
            CpuRefusal::Waiting(_) => format!(
                "node {name:?} has no CPU catalog yet; only the host and max CPU models can run there"
            ),
        })?;
        // 켤 때 그 노드의 QEMU가 몰라 뺀 숨김 이름을 대상의 QEMU가 알면(또는 대상의 카탈로그를 모르면) 받는 쪽의
        // `-cpu host`가 숨긴 기능을 준다(리뷰 2 #1 — 제자리 QEMU 올리기 뒤 원본의 지금 카탈로그로는 알 수 없다).
        if let VmCpu::Running(_, Some(from)) = cpu
            && from != node.id
        {
            ctx.check_exposed(&resolved, "if the VM moved there")?;
        }
        Ok(())
    }

    /// 도는 VM의 QEMU(`hardware.qemu_version`)에서 노드의 QEMU로 라이브로 옮길 수 있는지(계획 143-4): 받는 쪽 검사와 같은
    /// 규칙이다 — 같은 판, 또는 모든 노드가 `migrate-machine-pin`을 알릴 때 같거나 더 새 판. VM이나 노드의 판을 모르면 보지
    /// 않는다(받는 쪽이 다시 본다).
    fn qemu_fits(&self, hw: &RunningHardware, node: &Node) -> Result<(), String> {
        let Some(source) = &hw.qemu_version else {
            return Ok(());
        };
        let Some(target) = node
            .status
            .cpu
            .as_ref()
            .map(|c| &c.qemu)
            .filter(|q| !q.is_empty())
        else {
            return Ok(());
        };
        qemu_version::may_receive(
            source,
            target,
            true,
            all_have(&self.nodes, MIGRATE_MACHINE_PIN),
        )
        .map_err(|e| format!("node {:?} cannot receive the VM live: {e}", node.name))
    }

    /// 이 VM의 네트워크가 쓰는 브리지(VXLAN이면 `oplv<vni>`)가 모두 이 노드에 있는지.
    /// VLAN을 쓰면 VLAN-aware여야 한다. SDN 네트워크(OVS `br-int`)는 [`Self::has_sdn`]이 본다.
    fn has_bridges(&self, spec: &VmSpec, node: &Node) -> bool {
        spec.nics
            .iter()
            .filter(|nic| nic.network != USER_NETWORK)
            .all(|nic| {
                let Some(network) = self.networks.iter().find(|n| n.name == nic.network) else {
                    return false;
                };
                if network.spec.is_sdn() {
                    return true;
                }
                node.status.bridges.iter().any(|b| {
                    b.name == network.spec.bridge_name()
                        && (network.spec.vlan.is_none() || b.vlan_filtering)
                })
            })
    }

    /// SDN(OVN) 네트워크 NIC가 있는 VM이면 이 노드가 준비된 chassis인지(계획 65 §10). 위트니스·macOS·chassis를 깔지 않은
    /// 노드는 `NodeStatus.sdn`이 없거나 `Ready`가 아니다. SDN NIC가 없는 VM은 보지 않는다.
    fn has_sdn(&self, spec: &VmSpec, node: &Node) -> bool {
        let sdn = spec.nics.iter().any(|nic| {
            self.networks
                .iter()
                .any(|n| n.name == nic.network && n.spec.is_sdn())
        });
        !sdn || node
            .status
            .sdn
            .as_ref()
            .is_some_and(|s| s.chassis == ChassisState::Ready)
    }

    /// 공급자 네트워크 NIC가 있는 VM이면 그 physnet이 모두 이 노드에서 준비됐는지(`NodeStatus.sdn.physnets`의 `ready`,
    /// 계획 66 §7). 없으면 그 physnet 이름(처음 하나). 공급자 NIC가 없는 VM은 보지 않는다.
    fn missing_physnet<'a>(&'a self, spec: &VmSpec, node: &Node) -> Option<&'a str> {
        spec.nics.iter().find_map(|nic| {
            let physnet = self
                .networks
                .iter()
                .find(|n| n.name == nic.network)?
                .spec
                .physnet()?;
            let ready = node
                .status
                .sdn
                .as_ref()
                .is_some_and(|s| s.physnet_ready(physnet));
            (!ready).then_some(physnet)
        })
    }

    /// 이 VM의 디스크가 있는 풀을 모두 쓸 수 있는 노드인지. 공유가 아닌 풀의 볼륨은 그 파일이 있는
    /// 노드(볼륨을 만든 노드)에서만 쓸 수 있다. 그 노드를 모르면 풀이 그 노드 하나에만 있을 때만 쓸 수 있다(파일이 어느
    /// 노드에 있는지 모르는 볼륨을 다른 노드에서 켜지 않는다). 공유 LVM qcow2 볼륨은 그것을 아는 노드에서만 쓴다(계획 91
    /// §15.3 — [`pool_format_known_on`]). `moves`의 볼륨(옮길 디스크)은 보지 않는다. CD-ROM에 넣은
    /// ISO도 같다(노드 로컬 풀의 ISO는 그 노드에서만).
    fn reaches_disks(&self, spec: &VmSpec, node: &Node, moves: &[DiskMove]) -> bool {
        let media = spec.cdroms.iter().filter_map(|c| c.iso.as_ref());
        spec.disks
            .iter()
            .map(|d| &d.volume)
            .chain(media)
            .all(|name| {
                let Some(volume) = self.volumes.iter().find(|v| &v.name == name) else {
                    return true;
                };
                if moves.iter().any(|m| m.volume == volume.id) {
                    return true;
                }
                let Some(pool) = self.pools.iter().find(|p| p.name == volume.spec.pool) else {
                    return true;
                };
                let here = match volume.status.node {
                    Some(n) => n == node.id,
                    None => pool.spec.nodes == [node.id],
                };
                pool_usable_on(pool, node)
                    && (is_shared(pool) || here || self.unplaced.contains(&volume.id))
                    && pool_format_known_on(&pool.spec.backend, volume.spec.format, node)
            })
    }

    /// 실행하기로 된 다른 VM에 배정되지 않은 보통 메모리. hugepages 풀은 노드 메모리에서 빼고 hugepages VM의 메모리는
    /// 풀에서 센다(계획 64 §7 — [`small_memory_mib`]·[`vm_small_mib`]). 오버커밋 한도가 있으면 할당 가능 메모리에서
    /// 뺀다([`Inventory::room`]).
    pub fn free_memory_mib(&self, node: &Node, vm: Uuid) -> i64 {
        self.room(node, &[vm], &Assign::default()).memory_mib
    }

    /// 노드 `node`에 남은 자리(계획 86 — "들어가나·얼마 남았나"의 하나의 셈): `skip`은 세지 않을 VM, 자리는 `assign`을 따른다.
    /// 한도가 없으면 지금 셈 그대로다 — 메모리 = 보통 메모리 − 실행하기로 된 VM(`spec.node`)의 [`vm_small_mib`], vCPU는
    /// 끝없음. 한도가 있으면 할당 가능([`overcommit::allocatable`]) − 자리 잡은 VM(마이그레이션 중이면 원본·대상 둘 다 —
    /// [`placement::occupied`])의 몫([`overcommit::vm_shared_vcpus`]·[`vm_small_mib`])이다. 넘친 노드(비율을 낮춘 뒤)는 음수다.
    pub fn room(&self, node: &Node, skip: &[Uuid], assign: &Assign) -> Room {
        match &self.limits {
            None => Room {
                vcpus: i64::MAX,
                memory_mib: placement::small_free(node, self, assign, skip),
                allocatable: None,
            },
            Some(limits) => {
                let a = overcommit::allocatable(node, limits);
                let (vcpus, memory) = placement::committed(node, self, assign, skip);
                Room {
                    vcpus: i64::from(a.vcpus) - vcpus as i64,
                    memory_mib: a.memory_mib as i64 - memory as i64,
                    allocatable: Some(a),
                }
            }
        }
    }

    /// 한도가 있을 때 `need`가 노드 `node`의 남은 자리([`Inventory::room`])에 드는지. 한도가 없으면 늘 든다. 정확히 한도와
    /// 같으면 든다.
    pub fn room_check(
        &self,
        node: &Node,
        need: RoomNeed,
        skip: &[Uuid],
        assign: &Assign,
    ) -> Result<(), RoomRefusal> {
        self.room_check_as(node, need, skip, assign, Admission::Normal)
    }

    /// [`Inventory::room_check`]와 같되 `admission`의 천장으로 본다: HA 복구(`Failover`)는 CPU ×16.0·메모리 max(설정,
    /// ×1.0)까지([`Allocatable::failover`] — 설계 §5.3), `Unlimited`는 늘 든다.
    pub fn room_check_as(
        &self,
        node: &Node,
        need: RoomNeed,
        skip: &[Uuid],
        assign: &Assign,
        admission: Admission,
    ) -> Result<(), RoomRefusal> {
        if self.limits.is_none() || admission == Admission::Unlimited {
            return Ok(());
        }
        let mut room = self.room(node, skip, assign);
        let Some(mut a) = room.allocatable else {
            return Ok(());
        };
        if admission == Admission::Failover {
            let f = a.failover();
            room.vcpus += i64::from(f.vcpus) - i64::from(a.vcpus);
            room.memory_mib += f.memory_mib as i64 - a.memory_mib as i64;
            a = f;
        }
        let failover = admission == Admission::Failover;
        let refusal = |resource, left: i64, total: u64| RoomRefusal {
            failover,
            node: node.name.clone(),
            resource,
            left,
            allocatable: total,
            used: (total as i64 - left).max(0) as u64,
            base: match resource {
                Resource::Cpu => u64::from(a.shared_threads),
                Resource::Memory | Resource::Guarantee => a.normal_memory_mib,
            },
            reserve: match resource {
                Resource::Cpu => 0,
                Resource::Memory | Resource::Guarantee => a.host_reserve_mib,
            },
            pct: match resource {
                Resource::Cpu => a.cpu_pct,
                Resource::Memory => a.memory_pct,
                Resource::Guarantee => 100,
            },
            need: match resource {
                Resource::Cpu => u64::from(need.vcpus),
                Resource::Memory => u64::from(need.memory_mib),
                Resource::Guarantee => u64::from(need.guaranteed_mib),
            },
        };
        if need.vcpus > 0 && room.vcpus < i64::from(need.vcpus) {
            return Err(refusal(Resource::Cpu, room.vcpus, u64::from(a.vcpus)));
        }
        if need.memory_mib > 0 && room.memory_mib < i64::from(need.memory_mib) {
            return Err(refusal(Resource::Memory, room.memory_mib, a.memory_mib));
        }
        // 보장 메모리의 합은 비율과 상관없이 물리 안이다(계획 188 §4): 회수가 지킬 수 없는 약속을 하지 않는다. HA 비상 복구는
        // 보지 않는다: 남의 VM이 크게 잡은 보장 때문에 죽은 채로 두지 않는다.
        if self.reclaim && !failover && need.guaranteed_mib > 0 {
            let total = a.vm_memory_mib();
            let left = total as i64 - placement::guaranteed(node, self, assign, skip) as i64;
            if left < i64::from(need.guaranteed_mib) {
                return Err(refusal(Resource::Guarantee, left, total));
            }
        }
        Ok(())
    }

    /// 노드 `node`의 장부(계획 64 §9의 둘째 층, 어림): 그 노드에 자리 잡은 VM(`skip` 빼고, [`Assign`]을 따름 — 그
    /// 노드로 오는 마이그레이션 포함)이 잡은 것과 그 요구 합. 도는 VM은 기록된 배치(`hardware.host_placement`, 정확)로,
    /// 아직 켜지 않은 VM(놓였으나 켜지 않음, HA 회차의 자리)과 오는 마이그레이션은 그 모양을 지금 빈 자원에 맞춰 본
    /// 배치로 센다. 합은 Raft 장부와 같이 스펙의 [`numa::demand`]다.
    pub fn host_usage(
        &self,
        node: &Node,
        topology: &NodeTopology,
        sets: &HostSets,
        skip: Uuid,
        assign: &Assign,
    ) -> (HostUsage, Demand) {
        let mut total = Demand::default();
        let mut records: Vec<(ResolvedNuma, &HostPlacement)> = Vec::new();
        let mut pending = Vec::new();
        let caps = node.status.hotplug.unwrap_or_default();
        for v in self.vms.iter().filter(|v| v.id != skip) {
            if placement::seat_on(v, node.id, assign, true).is_none() {
                continue;
            }
            let start = hotplug::start_spec(&v.spec, caps);
            let mut d = numa::demand(&start, Some(topology));
            // Raft 장부처럼 이 노드에서 도는 `any` VM은 켤 때 고른 크기로 센다(다른 노드의 기록 — HA가 옮기는 VM — 은
            // 보지 않는다, 리뷰 2 N1).
            d.resolve_any(
                v.status
                    .hardware
                    .as_ref()
                    .filter(|hw| {
                        v.status.node == Some(node.id)
                            && hw.host_placement.as_ref().map(|p| p.node) == Some(node.id)
                    })
                    .and_then(|hw| hw.numa.as_ref())
                    .and_then(|n| n.page),
            );
            total.add(&d);
            match &v.status.hardware {
                // 꽂은 virtio-mem 메모리까지 센다(리뷰 2 N2).
                Some(hw) => match (numa::now(hw), &hw.host_placement) {
                    (Some(n), Some(p)) if p.node == node.id => records.push((n, p)),
                    // 이 노드로 오는 마이그레이션은 지금 모양으로 다시 맞춘다.
                    (Some(n), _)
                        if n.memory.is_some()
                            && v.status.migration.as_ref().map(|m| m.node) == Some(node.id) =>
                    {
                        pending.push(VmShape::Fixed(n, &hw.cpu));
                    }
                    // 다른 노드의 기록을 가진 채 이 노드에 놓인 VM(HA가 옮김)은 스펙으로 새로 켠다(리뷰 2 N1).
                    _ if v.status.node != Some(node.id) => {
                        pending.push(VmShape::Spec(Box::new(start)))
                    }
                    _ => {}
                },
                None => pending.push(VmShape::Spec(Box::new(start))),
            }
        }
        let mut usage = numa::usage(records.iter().map(|(n, p)| (n, *p)), node.id);
        for shape in pending {
            let free = HostFree::new(topology, sets, &usage);
            let view = HostView {
                node: node.id,
                topology,
                sets,
                free: &free,
            };
            let fit = match &shape {
                VmShape::Fixed(n, cpu) => numa::fit_fixed(n, cpu, Some(&view)).ok(),
                VmShape::Spec(spec) => match numa::layout(spec, Some(topology)) {
                    Ok(Some(l)) if l.binds() => numa::fit(&l, Some(&view)).ok(),
                    _ => None,
                },
            };
            if let Some(numa::Fit {
                numa,
                placement: Some(p),
            }) = fit
            {
                usage.add(&numa::usage([(&numa, &p)], node.id));
            }
        }
        (usage, total)
    }

    /// VM의 NUMA 모양이 노드에 맞는지(계획 64 §9). 묶지 않는 VM(`numa` 없는 공유 VM, 공유 vNUMA)은 늘 된다. 새로 켜면
    /// 스펙의 모양을 빈 자원에 [`numa::fit`]으로 맞춰 본 뒤 Raft 장부와 같은 합계([`numa::exceeded`])도 보고, 도는 VM을
    /// 옮기면 켤 때 기록한 모양을 [`numa::fit_fixed`]로 맞춰 본다 — 노드 할당기와 같은 함수다. `skip`은 이 VM(자리로 세지 않는다).
    fn numa_fits(
        &self,
        skip: Uuid,
        spec: &VmSpec,
        node: &Node,
        cpu: VmCpu<'_>,
        assign: &Assign,
    ) -> Result<(), String> {
        self.numa_plan(skip, spec, node, cpu, assign).map(drop)
    }

    /// [`Self::numa_fits`]이고 맞춘 배치(묶는 VM만, 아니면 None)를 돌려준다(`GET /vms/{key}/numa`의 계획).
    fn numa_plan(
        &self,
        skip: Uuid,
        spec: &VmSpec,
        node: &Node,
        cpu: VmCpu<'_>,
        assign: &Assign,
    ) -> Result<Option<numa::Fit>, String> {
        let name = &node.name;
        let topology = node.status.topology.as_ref();
        // 이 노드가 메모리 핫플러그 없이 켜면 상한 없는 모양으로 맞춘다(리뷰 2 N9).
        let start = hotplug::start_spec(spec, node.status.hotplug.unwrap_or_default());
        let spec: &VmSpec = &start;
        let mut boot = None;
        let shape = match cpu {
            // 옮기는 VM은 꽂은 메모리까지 받는 쪽에 잡는다(리뷰 2 N2). 돌려주는 모양은 켤 때 기록이다.
            VmCpu::Running(hw, _) => match (&hw.numa, numa::now(hw)) {
                (Some(b), Some(n)) if n.memory.is_some() => {
                    boot = Some(b.clone());
                    VmShape::Fixed(n, &hw.cpu)
                }
                _ => return Ok(None),
            },
            VmCpu::Start => match numa::layout(spec, topology) {
                Ok(Some(l)) if l.binds() => {
                    VmShape::Spec(Box::new(std::borrow::Cow::Borrowed(spec)))
                }
                Ok(_) => return Ok(None),
                Err(e) => return Err(format!("the VM's NUMA settings are invalid: {e}")),
            },
        };
        let Some(topology) = topology else {
            return Err(NumaRefusal::NoTopology.for_node(name));
        };
        let sets = HostSets::new(node.spec.host_resources.as_ref(), topology);
        let (usage, total) = self.host_usage(node, topology, &sets, skip, assign);
        let free = HostFree::new(topology, &sets, &usage);
        let view = HostView {
            node: node.id,
            topology,
            sets: &sets,
            free: &free,
        };
        let fit = match &shape {
            VmShape::Fixed(n, cpu) => numa::fit_fixed(n, cpu, Some(&view)),
            VmShape::Spec(spec) => match numa::layout(spec, Some(topology)) {
                Ok(Some(l)) => numa::fit(&l, Some(&view)),
                Ok(None) => return Ok(None),
                Err(e) => return Err(format!("the VM's NUMA settings are invalid: {e}")),
            },
        };
        let mut fit = fit.map_err(|e| e.for_node(name))?;
        if let Some(boot) = boot {
            fit.numa = boot;
        }
        // 새로 켜면 Raft 장부가 볼 합계도(맞춰 보지 못한 앞 VM, `isolate`·`any`의 셈이 배치와 다를 때)
        if let VmShape::Spec(spec) = &shape {
            let mut after = total.clone();
            after.add(&numa::demand(spec, Some(topology)));
            let limits = HostLimits::new(node.spec.host_resources.as_ref(), Some(topology));
            if let Some(e) = numa::exceeded(&limits, &total, &after) {
                return Err(format!("node {name:?} {e}"));
            }
        }
        Ok(Some(fit))
    }
}

impl Inventory {
    /// 폴더 `folder`(VM 폴더)가 `ancestor`이거나 그 하위 트리에 드는지(계획 101). 어느 쪽이든 없으면 거짓이다.
    pub fn within_folder(&self, folder: Option<Uuid>, ancestor: Option<Uuid>) -> bool {
        ancestor.is_some_and(|a| orbivisor_types::folder::within(&self.folder_parents, folder, a))
    }

    /// 노드 `node`가 노드 그룹 `group`의 멤버인지(상태 멤버)
    pub fn in_node_group(&self, group: &str, node: &Node) -> bool {
        is_member(&self.node_groups, group, &node.name)
    }

    /// 노드 조건의 GPU·노드 그룹 단계(계획 94-3, `numa_fits` 뒤·오버커밋 한도 앞): GPU VM이면 ① 노드가 기능 `gpu`를 알리고
    /// ② 청구가 그 노드의 GPU 자리에 들고([`gpu_fits`] — 노드가 켤 때 쓰는 함수) ③ 메모리가 오버커밋 없이(×1.0) 들어야
    /// 한다(GPU는 메모리를 고정한다). 모든 VM은 ④ hard `placement.node_group` 밖 노드와 ⑤ hard 아끼기(`reserve`) 그룹
    /// 노드에 놓이지 않는다(soft는 [`placement`]의 벌점). GPU 청구도 노드 그룹도 없으면 아무것도 보지 않는다 — 계획 94
    /// 전과 같다.
    #[allow(clippy::too_many_arguments)]
    fn gpu_step(
        &self,
        spec: &VmSpec,
        labels: &BTreeMap<String, String>,
        node: &Node,
        cpu: VmCpu<'_>,
        skip: Uuid,
        assign: &Assign,
        admission: Admission,
    ) -> Result<(), FitError> {
        let name = &node.name;
        let gpu_vm = !spec.gpus.is_empty();
        if gpu_vm {
            if !node.status.features.iter().any(|f| f == GPU) {
                return Err(FitError::GpuFeatureMissing { node: name.clone() });
            }
            self.gpu_picks(spec, node, skip, assign)
                .map_err(FitError::InsufficientGpu)?;
            if admission != Admission::Unlimited {
                let need = RoomNeed::fits(spec, cpu).memory_mib;
                let total = small_memory_mib(node);
                let left =
                    total as i64 - placement::committed(node, self, assign, &[skip]).1 as i64;
                if need > 0 && left < i64::from(need) {
                    return Err(FitError::GpuMemory {
                        node: name.clone(),
                        left,
                        total,
                        need,
                    });
                }
            }
        }
        if let Some((group, Strictness::Hard)) = spec
            .placement
            .as_ref()
            .and_then(|p| p.node_group.as_ref().map(|g| (g, p.mode)))
            && !self.in_node_group(group, node)
        {
            return Err(FitError::NodeGroup {
                node: name.clone(),
                group: group.clone(),
            });
        }
        for g in self
            .node_groups
            .iter()
            .filter(|g| g.spec.reserve.is_some() && self.in_node_group(&g.name, node))
        {
            let in_folder = self.within_folder(spec.folder, g.spec.folder);
            if reserve_effect(&g.spec, gpu_vm, labels, in_folder) == ReserveEffect::Forbidden {
                let tag = match g.spec.reserve.as_ref().map(|r| &r.for_) {
                    Some(ReserveFor::Labels(tag)) => Some(tag.clone()),
                    Some(ReserveFor::Folder) => {
                        return Err(FitError::FolderReserved {
                            node: name.clone(),
                            group: g.name.clone(),
                        });
                    }
                    _ => None,
                };
                return Err(FitError::GpuReserved {
                    node: name.clone(),
                    group: g.name.clone(),
                    tag,
                });
            }
        }
        Ok(())
    }

    /// GPU VM의 청구를 노드 `node`에서 고른다([`gpu_fits`]). 그 노드에서 이미 쓰는 것(설계 §7.1의 리더 쪽 `running`)은
    /// 그 노드에 자리 잡은 다른 VM([`placement::occupied`] — `skip` 빼고)의 `status.gpus`(이 노드의 할당)와, 아직 장치가
    /// 없는 VM(켜는 중·놓였으나 켜지 않음)의 `spec.gpus`를 id 순으로 그 노드에서 골라 본 것이다.
    pub fn gpu_picks(
        &self,
        spec: &VmSpec,
        node: &Node,
        skip: Uuid,
        assign: &Assign,
    ) -> Result<Vec<orbivisor_types::gpu::Pick>, GpuShortage> {
        let empty = NodeGpus::default();
        let groups = groups_of(&self.node_groups, &node.name);
        let host = GpuHost {
            name: &node.name,
            gpus: node.status.gpus.as_ref().unwrap_or(&empty),
            groups: &groups,
            exclude: node.spec.gpu.as_ref().map_or(&[][..], |g| &g.exclude[..]),
        };
        let pools: Vec<&GpuPool> = self.gpu_pools.iter().collect();
        let mut running: Vec<GpuAssignment> = Vec::new();
        let mut pending: Vec<&Vm> = Vec::new();
        for v in self
            .vms
            .iter()
            .filter(|v| v.id != skip && !(v.spec.gpus.is_empty() && v.status.gpus.is_empty()))
            .filter(|v| placement::occupied(v, assign).contains(&node.id))
        {
            let here: Vec<&GpuAssignment> =
                v.status.gpus.iter().filter(|a| a.node == node.id).collect();
            if here.is_empty() {
                if !v.spec.gpus.is_empty() {
                    pending.push(v);
                }
            } else {
                running.extend(here.into_iter().cloned());
            }
        }
        pending.sort_by_key(|v| v.id);
        for v in pending {
            if let Ok(picks) = gpu_fits(&host, &pools, &running, &v.spec.gpus, None) {
                running.extend(picks.iter().map(|p| p.assignment(node.id)));
            }
        }
        gpu_fits(&host, &pools, &running, &spec.gpus, None)
    }
}

/// 노드 조건의 계획 94 단계가 거절한 까닭(코드는 409·대기 까닭에 쓴다). 다른 조건은 [`FitError::Other`]다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FitError {
    Other(String),
    /// GPU VM인데 노드가 기능 `gpu`를 모른다(옛 판).
    GpuFeatureMissing {
        node: String,
    },
    /// GPU 자리가 모자란다.
    InsufficientGpu(GpuShortage),
    /// GPU VM의 메모리가 오버커밋 없이(×1.0) 들지 않는다.
    GpuMemory {
        node: String,
        left: i64,
        total: u64,
        need: u32,
    },
    /// VM의 hard `placement.node_group` 밖 노드
    NodeGroup {
        node: String,
        group: String,
    },
    /// hard 아끼기 그룹의 노드(`tag`는 레이블 아끼기의 레이블, 없으면 GPU 아끼기)
    GpuReserved {
        node: String,
        group: String,
        tag: Option<String>,
    },
    /// 다른 폴더(공간) 전용 그룹의 노드(계획 101 — 예약 `for: folder` hard)
    FolderReserved {
        node: String,
        group: String,
    },
}

impl FitError {
    pub fn code(&self) -> &'static str {
        match self {
            FitError::Other(_) => "no_node",
            FitError::GpuFeatureMissing { .. } => "gpu_feature_missing",
            FitError::InsufficientGpu(_) => "insufficient_gpu",
            FitError::GpuMemory { .. } => "overcommit_memory",
            FitError::NodeGroup { .. } => "node_group",
            FitError::GpuReserved { .. } => "gpu_reserved",
            FitError::FolderReserved { .. } => "folder_reserved",
        }
    }
}

impl std::fmt::Display for FitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FitError::Other(why) => f.write_str(why),
            FitError::GpuFeatureMissing { node } => write!(
                f,
                "node {node:?} does not support GPUs yet (feature gpu); upgrade it to run GPU VMs"
            ),
            FitError::InsufficientGpu(s) => write!(f, "node {s}"),
            FitError::GpuMemory {
                node,
                left,
                total,
                need,
            } => write!(
                f,
                "node {node:?} has {} of {total} MiB memory left without overcommit; a GPU VM pins its memory and needs {need} MiB",
                (*left).max(0)
            ),
            FitError::NodeGroup { node, group } => {
                write!(f, "node {node:?} is not in node group {group:?}")
            }
            FitError::GpuReserved { node, group, tag } => match tag {
                Some(tag) => write!(
                    f,
                    "node {node:?} is reserved by node group {group:?} for VMs labeled {tag}"
                ),
                None => write!(
                    f,
                    "node {node:?} is reserved by node group {group:?} for GPU VMs"
                ),
            },
            FitError::FolderReserved { node, group } => write!(
                f,
                "node {node:?} is dedicated by node group {group:?} to VMs in its folder"
            ),
        }
    }
}

/// [`Inventory::host_usage`]·[`Inventory::numa_fits`]가 맞추는 VM의 모양
enum VmShape<'a> {
    /// 도는 VM의 지금 모양(켤 때 기록 + 꽂은 메모리, [`numa::now`])
    Fixed(ResolvedNuma, &'a orbivisor_types::vm::CpuSpec),
    /// 스펙에서 새로 정함(켜기, 그 노드에서 켤 모양 — [`hotplug::start_spec`])
    Spec(Box<std::borrow::Cow<'a, VmSpec>>),
}

/// 노드에서 VM에 줄 수 있는 보통 메모리: 노드 메모리에서 hugepages 풀(계획 64 §7)과 호스트 예약(계획 147 —
/// [`overcommit::host_reserve`])을 뺀 것
pub fn small_memory_mib(node: &Node) -> u64 {
    overcommit::vm_memory_mib(node)
}

/// 메모리가 모자란 까닭에 붙이는 말: 호스트 예약이 있으면 ` (after its 1433 MiB host reserve)`, 없으면 빈 글
pub fn reserve_note(node: &Node) -> String {
    match overcommit::host_reserve_mib(node) {
        0 => String::new(),
        r => format!(" (after its {r} MiB host reserve)"),
    }
}

/// 오버커밋 한도가 없을 때의 노드 메모리 기준(HA 여유·균형 조정): 노드 메모리 − 호스트 예약(계획 147). hugepages 풀은
/// 지금처럼 빼지 않는다.
pub fn memory_less_reserve_mib(node: &Node) -> u64 {
    node.status
        .memory_mib
        .saturating_sub(overcommit::host_reserve_mib(node))
}

/// [`Inventory::room`]: 노드에 남은 vCPU·보통 메모리(MiB)와, 한도가 있으면 그 할당 가능 몫
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Room {
    /// 남은 공유 vCPU(한도가 없으면 `i64::MAX`)
    pub vcpus: i64,
    pub memory_mib: i64,
    pub allocatable: Option<Allocatable>,
}

/// VM 하나가 오버커밋 한도에서 쓰는 몫: 공유 vCPU(전용이면 0)와 보통 메모리(hugepages면 0)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RoomNeed {
    pub vcpus: u32,
    pub memory_mib: u32,
    /// 보통 메모리 가운데 보장 메모리([`reclaim::guarantee_mib`], 계획 188). 회수가 켜졌을 때만 본다.
    pub guaranteed_mib: u32,
}

impl RoomNeed {
    /// 저장된 VM의 몫(도는 VM은 도는 크기까지 — [`overcommit::vm_shared_vcpus`]·[`vm_small_mib`])
    pub fn of(vm: &Vm) -> Self {
        Self {
            vcpus: overcommit::vm_shared_vcpus(vm),
            memory_mib: vm_small_mib(vm),
            guaranteed_mib: vm_small_mib(vm).min(reclaim::guarantee_mib(
                &vm.spec,
                vm.status.hardware.as_ref(),
            )),
        }
    }

    /// 스펙 `spec`으로 새로 켤 때의 몫(다음 껐다 켜기에 적용될 크기)
    pub fn fits_start(spec: &VmSpec) -> Self {
        Self::fits(spec, VmCpu::Start)
    }

    /// 도는 QEMU가 지금 쓰는 몫(하드웨어 기록 — 없으면 0): 스펙이 이보다 크면 다음 껐다 켜기에 늘어난다.
    pub fn running(vm: &Vm) -> Self {
        let Some(hw) = &vm.status.hardware else {
            return Self::default();
        };
        let hugepages = hw.numa.as_ref().is_some_and(|n| n.page.is_some());
        Self {
            vcpus: if hw.cpu.policy == orbivisor_types::numa::CpuPolicy::Dedicated {
                0
            } else {
                hw.vcpus()
            },
            memory_mib: if hugepages { 0 } else { hw.memory_now() },
            guaranteed_mib: if hugepages {
                0
            } else {
                reclaim::guarantee_mib(&vm.spec, Some(hw)).min(hw.memory_now())
            },
        }
    }

    /// 노드 조건이 보는 몫: 새로 켜면 스펙, 도는 VM을 옮기면 스펙과 도는 하드웨어 가운데 큰 것
    fn fits(spec: &VmSpec, cpu: VmCpu<'_>) -> Self {
        let hw = match cpu {
            VmCpu::Start => None,
            VmCpu::Running(hw, _) => Some(hw),
        };
        let hugepages = match hw {
            Some(hw) => hw.numa.as_ref().is_some_and(|n| n.page.is_some()),
            None => spec.hugepages.is_some(),
        };
        Self {
            vcpus: overcommit::shared_vcpus(spec, hw),
            memory_mib: if hugepages {
                0
            } else {
                hw.map_or(spec.memory_mib, |hw| spec.memory_mib.max(hw.memory_now()))
            },
            guaranteed_mib: if hugepages {
                0
            } else {
                reclaim::guarantee_mib(spec, hw)
            },
        }
    }
}

/// 오버커밋 한도를 어느 천장으로 보나(계획 86 §5.3)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Admission {
    /// 보통 켜기·옮기기: 설정 비율
    #[default]
    Normal,
    /// HA 복구(죽은 노드의 VM 다시 켜기, 미리 고르기·N+1·시뮬레이션): CPU는 ×16.0까지, 메모리는 max(설정, ×1.0)까지 —
    /// 비상이 스스로 보통 메모리(물리)를 넘기지는 않는다.
    Failover,
    /// 한도를 보지 않는다(한도가 아니었으면 들었는지 까닭을 가릴 때)
    Unlimited,
}

/// 한도의 자원
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resource {
    Cpu,
    Memory,
    /// 보장 메모리의 합(계획 188)
    Guarantee,
}

/// 오버커밋 한도 때문에 들지 않음(409 `overcommit_cpu`·`overcommit_memory`, 노드 조건의 까닭)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomRefusal {
    /// HA 복구의 비상 천장으로 본 것([`Admission::Failover`])
    pub failover: bool,
    pub node: String,
    pub resource: Resource,
    /// 남은 몫(넘친 노드는 음수)
    pub left: i64,
    pub allocatable: u64,
    pub used: u64,
    /// 공유 스레드 수나 보통 메모리(MiB)
    pub base: u64,
    /// 메모리면 보통 메모리에서 뺀 호스트 예약(MiB, 계획 147), CPU면 0
    pub reserve: u64,
    pub pct: u16,
    pub need: u64,
}

impl RoomRefusal {
    pub fn code(&self) -> &'static str {
        match self.resource {
            Resource::Cpu => "overcommit_cpu",
            Resource::Memory => "overcommit_memory",
            Resource::Guarantee => "memory_guarantee",
        }
    }
}

impl std::fmt::Display for RoomRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let ratio = overcommit::ratio_text(self.pct);
        let ratio = ratio.trim_start_matches('×');
        let left = self.left.max(0);
        let what = if self.failover {
            " for a failover restart"
        } else {
            ""
        };
        match self.resource {
            Resource::Cpu => write!(
                f,
                "node {:?} has {left} of {} allocatable vCPUs left{what} ({} used; {} shared threads × {ratio}); the VM needs {} vCPUs",
                self.node, self.allocatable, self.used, self.base, self.need
            ),
            Resource::Guarantee => write!(
                f,
                "node {:?} has {left} of {} MiB left to guarantee{what} ({} MiB guaranteed to other VMs; {} MiB normal memory − {} MiB host reserve); the VM needs {} MiB guaranteed",
                self.node, self.allocatable, self.used, self.base, self.reserve, self.need
            ),
            Resource::Memory if self.reserve > 0 => write!(
                f,
                "node {:?} has {left} of {} MiB allocatable memory left{what} ({} MiB used; ({} MiB normal memory − {} MiB host reserve) × {ratio}); the VM needs {} MiB",
                self.node, self.allocatable, self.used, self.base, self.reserve, self.need
            ),
            Resource::Memory => write!(
                f,
                "node {:?} has {left} of {} MiB allocatable memory left{what} ({} MiB used; {} MiB normal memory × {ratio}); the VM needs {} MiB",
                self.node, self.allocatable, self.used, self.base, self.need
            ),
        }
    }
}

/// 꺼진 VM을 노드에서 새로 켤 때 오버커밋 한도에 드는지(한도가 없으면 늘 든다)
pub fn room_starts(vm: &Vm, inv: &Inventory, node: &Node) -> Result<(), RoomRefusal> {
    let need = RoomNeed::fits(&vm.spec, VmCpu::Start);
    inv.room_check(node, need, &[vm.id], &Assign::default())
}

/// 도는 VM을 노드로 옮길 때 오버커밋 한도에 드는지(한도가 없으면 늘 든다)
pub fn room_receives(vm: &Vm, inv: &Inventory, node: &Node) -> Result<(), RoomRefusal> {
    let need = RoomNeed::fits(&vm.spec, VmCpu::of(vm));
    inv.room_check(node, need, &[vm.id], &Assign::default())
}

/// 한도가 있고, 이 VM을 받을 노드가 한도만 아니면 있을 때의 사람 말 까닭(가장 여유 있는 노드): `/vm-checks` 경고와 비우기의
/// 까닭. 도는 VM이면 옮기기(노드 `from` 빼고), 아니면 켜기로 본다. 한도 말고도 막는 것이 있으면 None이다(다른 까닭).
pub fn overcommit_hint(vm: &Vm, inv: &Inventory, from: Option<Uuid>) -> Option<String> {
    overcommit_shortfall(vm, inv, from).map(|s| s.message)
}

/// [`overcommit_hint`]의 글과 그 값(화면이 제 말로 옮길 때 — `/vm-checks`의 `overcommit` 경고 `params`)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OvercommitShortfall {
    pub message: String,
    /// 몫(`need_vcpus`·`need_mib`)과 가장 여유 있는 노드(`node`)의 남은 자리(`left_vcpus`/`vcpus`, `left_mib`/`total_mib`)
    pub params: BTreeMap<String, String>,
}

/// [`overcommit_hint`]와 같되 값도 함께
pub fn overcommit_shortfall(
    vm: &Vm,
    inv: &Inventory,
    from: Option<Uuid>,
) -> Option<OvercommitShortfall> {
    inv.limits.as_ref()?;
    let unlimited = Inventory {
        limits: None,
        ..inv.clone()
    };
    overcommit_hint_for(
        std::slice::from_ref(vm),
        inv,
        &unlimited,
        from,
        &Assign::default(),
    )
}

/// [`overcommit_hint`]와 같되 한도 없는 사본 `unlimited`(`inv`와 같은 것에 `limits`만 없음)와 자리 `assign`을 부르는 쪽이
/// 준다 — 많은 VM의 까닭을 낼 때(미리 보기) 사본을 VM마다 만들지 않고 노드별 합의 표([`Assign::indexed`])를 쓴다.
pub fn overcommit_hint_with(
    vm: &Vm,
    inv: &Inventory,
    unlimited: &Inventory,
    from: Option<Uuid>,
    assign: &Assign,
) -> Option<String> {
    overcommit_hint_for(std::slice::from_ref(vm), inv, unlimited, from, assign).map(|s| s.message)
}

/// 함께 옮기는 묶음(비우기 — 첫째와 그 hard `affinity` 상대, 리뷰 M6)의 [`overcommit_hint`]: 한 노드가 묶음 전체를 받아야
/// 하므로 몫은 구성원의 합이고 자리는 구성원 모두를 빼고 센다. 한도 말고도 막는 것이 있으면 None이다.
pub fn overcommit_bundle_hint(
    bundle: &[Vm],
    inv: &Inventory,
    from: Option<Uuid>,
) -> Option<OvercommitShortfall> {
    inv.limits.as_ref()?;
    let unlimited = Inventory {
        limits: None,
        ..inv.clone()
    };
    overcommit_hint_for(bundle, inv, &unlimited, from, &Assign::default())
}

fn overcommit_hint_for(
    vms: &[Vm],
    inv: &Inventory,
    unlimited: &Inventory,
    from: Option<Uuid>,
    assign: &Assign,
) -> Option<OvercommitShortfall> {
    inv.limits.as_ref()?;
    let lead = vms.first()?;
    let running = from.is_some();
    // 앞 구성원이 그 노드로 간 것으로 보고(전용 CPU·hugepages) 모두가 한도 말고 노드 조건에 맞아야 한다.
    let fits_without = |n: &Node| {
        if Some(n.id) == from {
            return false;
        }
        let mut ahead = assign.clone();
        vms.iter().all(|v| {
            let ok = if running {
                migration_fits_with(v, unlimited, n, &[], &ahead).is_ok()
            } else {
                vm_fits(v, unlimited, n, &ahead).is_ok()
            };
            ahead.place(v.id, n.id);
            ok
        })
    };
    let need = vms.iter().fold(RoomNeed::default(), |acc, v| {
        let one = if running {
            RoomNeed::fits(&v.spec, VmCpu::of(v))
        } else {
            RoomNeed::fits(&v.spec, VmCpu::Start)
        };
        RoomNeed {
            vcpus: acc.vcpus + one.vcpus,
            memory_mib: acc.memory_mib + one.memory_mib,
            guaranteed_mib: acc.guaranteed_mib + one.guaranteed_mib,
        }
    });
    let skip: Vec<Uuid> = vms.iter().map(|v| v.id).collect();
    let (node, room) = inv
        .nodes
        .iter()
        .filter(|n| fits_without(n))
        .map(|n| (n, inv.room(n, &skip, assign)))
        .max_by_key(|(n, r)| {
            (
                r.vcpus.min(i64::from(u32::MAX)),
                r.memory_mib,
                std::cmp::Reverse(n.id),
            )
        })?;
    let a = room.allocatable?;
    let who = match &vms[1..] {
        [] => format!("VM {:?}", lead.name),
        rest => format!(
            "VM {:?} and its affinity partners {}",
            lead.name,
            rest.iter()
                .map(|v| format!("{:?}", v.name))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    let it = if vms.len() > 1 {
        "together they need"
    } else {
        "it needs"
    };
    // 막은 것이 보장 메모리면(계획 188) 메모리 숫자도 보장 메모리의 것이다.
    let (need_mib, left_mib, total_mib, unit) = match inv.room_check(node, need, &skip, assign) {
        Err(r) if r.resource == Resource::Guarantee => {
            (r.need, r.left, r.allocatable, "MiB guaranteed")
        }
        _ => (
            u64::from(need.memory_mib),
            room.memory_mib,
            a.memory_mib,
            "MiB",
        ),
    };
    let message = format!(
        "no node has room for {who} within the overcommit limits ({it} {} vCPUs and {} {unit}); most room: node {:?} with {} of {} vCPUs and {} of {} {unit} left",
        need.vcpus,
        need_mib,
        node.name,
        room.vcpus.max(0),
        a.vcpus,
        left_mib.max(0),
        total_mib
    );
    let params = [
        ("need_vcpus", need.vcpus.to_string()),
        ("need_mib", need_mib.to_string()),
        ("node", node.name.clone()),
        ("left_vcpus", room.vcpus.max(0).to_string()),
        ("vcpus", a.vcpus.to_string()),
        ("left_mib", left_mib.max(0).to_string()),
        ("total_mib", total_mib.to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    Some(OvercommitShortfall { message, params })
}

/// HA 복구가 VM을 놓을 곳이 없을 때(계획 86 §5.3), 한도가 아니었으면 받았을 노드(`eligible`이고 한도 말고 노드 조건에
/// 맞음 — `replicas`면 복제본 노드도)가 있으면 사람 말 까닭: `no node has memory room even for a failover restart; most
/// room: node "b" has …`(메모리가 막은 노드가 하나라도 있으면 메모리, 아니면 vCPU). 한도가 없거나 다른 까닭이면 None이다.
pub fn failover_shortfall(
    vm: &Vm,
    inv: &Inventory,
    assign: &Assign,
    eligible: impl Fn(&Node) -> bool,
    replicas: bool,
) -> Option<String> {
    inv.limits.as_ref()?;
    let need = RoomNeed::fits(&vm.spec, VmCpu::Start);
    let refusals: Vec<RoomRefusal> = inv
        .nodes
        .iter()
        .filter(|n| eligible(n))
        .filter(|n| {
            if replicas {
                replica_fits_admit(vm, inv, n, assign, Admission::Unlimited).is_ok()
            } else {
                vm_fits_admit(vm, inv, n, assign, Admission::Unlimited).is_ok()
            }
        })
        .filter_map(|n| {
            inv.room_check_as(n, need, &[vm.id], assign, Admission::Failover)
                .err()
        })
        .collect();
    let memory = refusals.iter().any(|r| r.resource == Resource::Memory);
    let resource = if memory {
        Resource::Memory
    } else {
        Resource::Cpu
    };
    let best = refusals
        .iter()
        .filter(|r| r.resource == resource)
        .max_by_key(|r| (r.left, std::cmp::Reverse(r.node.clone())))?;
    Some(format!(
        "no node has {} room even for a failover restart; most room: {best}",
        if memory { "memory" } else { "vCPU" }
    ))
}

/// GPU VM인지(청구가 있거나 지금 장치를 잡고 있음 — 계획 94-5). 라이브로 옮기지 않는다.
pub fn gpu_vm(vm: &Vm) -> bool {
    !vm.spec.gpus.is_empty() || !vm.status.gpus.is_empty()
}

/// 라이브로 옮기지 못하는 VM이면 그 까닭(`has GPUs` — 계획 94-5, `confidential VM` — 계획 106 §6: SNP·TDX 이주가 QEMU·KVM에
/// 없다, `container` — 노드의 커널을 함께 쓰는 컨테이너, 계획 175). 균형 조정·DPM·비우기·HA 되돌아가기·마이그레이션이 같은 길을 탄다 — 옮기려면 끄고 다른 노드에서 켠다(정책
/// `gpu_policy`).
pub fn cold_only(vm: &Vm) -> Option<&'static str> {
    if gpu_vm(vm) {
        Some("has GPUs")
    } else if vm.spec.confidential.is_some() || vm.status.confidential.is_some() {
        Some("confidential VM")
    } else if vm.spec.shares_kernel() {
        Some("container")
    } else {
        None
    }
}

/// GPU VM의 이동 정책(계획 94-5 — VM의 `gpu_policy`, 없으면 클러스터 설정 `gpu_policy`, 그것도 없으면 `block`). 컨테이너는
/// 클러스터 설정과 상관없이 꺼서 옮긴다.
pub fn gpu_policy(
    vm: &Vm,
    cluster_default: Option<orbivisor_types::gpu::GpuMovePolicy>,
) -> orbivisor_types::gpu::GpuMovePolicy {
    let default = match vm.spec.container {
        Some(_) => Some(orbivisor_types::gpu::GpuMovePolicy::Restart),
        None => cluster_default,
    };
    vm.spec.gpu_policy.or(default).unwrap_or_default()
}

/// 클러스터 설정의 기본 GPU 이동 정책(읽지 못하면 없음 — `block`)
pub fn cluster_gpu_policy(cluster: &Cluster) -> Option<orbivisor_types::gpu::GpuMovePolicy> {
    crate::settings::current(cluster)
        .ok()
        .and_then(|s| s.spec.gpu_policy)
}

/// GPU VM을 받을 노드가 없을 때(`eligible` 가운데) GPU 자리가 모자라 받지 못한 노드가 있으면 무엇이 왜 모자란지
/// ([`GpuShortage::summary`], 노드 이름 순 — 계획 94-5 HA 대기 `insufficient_gpu`). GPU 청구가 없거나 그런 노드가 없으면 None.
pub fn gpu_shortfall(
    vm: &Vm,
    inv: &Inventory,
    assign: &Assign,
    eligible: impl Fn(&Node) -> bool,
    admission: Admission,
) -> Option<String> {
    if vm.spec.gpus.is_empty() {
        return None;
    }
    let mut shortages: Vec<GpuShortage> = inv
        .nodes
        .iter()
        .filter(|n| eligible(n))
        .filter_map(|n| {
            match fits_as(
                &vm.spec,
                &vm.labels,
                inv,
                n,
                &[],
                VmCpu::Start,
                vm.id,
                assign,
                admission,
            ) {
                Err(FitError::InsufficientGpu(s)) => Some(s),
                _ => None,
            }
        })
        .collect();
    shortages.sort_by(|a, b| a.node.cmp(&b.node));
    (!shortages.is_empty()).then(|| GpuShortage::summary(&shortages))
}

/// VM이 쓰는 보통 메모리: hugepages VM(도는 VM은 기록, 아니면 스펙)은 풀에서 쓰므로 0, 아니면
/// [`hotplug::allocated_memory_mib`]다.
pub fn vm_small_mib(vm: &Vm) -> u32 {
    let hugepages = match &vm.status.hardware {
        Some(hw) => hw.numa.as_ref().is_some_and(|n| n.page.is_some()),
        None => vm.spec.hugepages.is_some(),
    };
    if hugepages {
        0
    } else {
        hotplug::allocated_memory_mib(vm)
    }
}

/// 라이브 마이그레이션을 막는 플래그로 도는 VM의 까닭(리뷰 2 #3)
pub fn migration_blocked(flags: &[&str]) -> String {
    format!(
        "the VM runs with the CPU flags {} that QEMU cannot live-migrate; power cycle it on another node instead",
        flags
            .iter()
            .map(|f| format!("+{f}"))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// [`schedule_with`]와 같되 부하를 모른다(할당 메모리만 본다).
pub fn schedule(vm: &Vm, inv: &Inventory) -> Result<Uuid, ScheduleError> {
    schedule_with(vm, inv, &Scorer::default())
}

/// 위트니스가 아니고 온라인이고 유지보수 중이 아니며 머신 타입의 아키텍처이고 디스크의 풀을 쓸 수 있고 네트워크의 브리지가 있는 노드
/// (HA VM이면 HA 가능 노드, 보안 그룹을 건 NIC가 있으면 방화벽이 있는 노드) 가운데 hard 배치 규칙을 어기지 않는 노드를
/// [`placement::compare`] 순서(HA 그룹 우선순위 → soft 벌점 → 부하 점수 → 미할당 메모리 → id)로 고른다. 메모리가
/// 모자라도 고른다(오버커밋 정책은 범위 밖). arch를 모르는 노드(옛 버전)는 고르지 않는다. 저장소의 이 VM(같은 id)은
/// 자리로 세지 않는다.
pub fn schedule_with(vm: &Vm, inv: &Inventory, scorer: &Scorer) -> Result<Uuid, ScheduleError> {
    let assign = Assign::default();
    match placement::best(&placement::candidates_with(vm, inv, &assign, scorer)) {
        Some(c) => Ok(c.node),
        None => Err(blocked(vm, inv, &assign)),
    }
}

/// 놓을 노드가 없을 때의 이유: 노드 조건에 맞는 노드가 있으면 그 노드들에서 어기는 hard 규칙이다.
pub fn blocked(vm: &Vm, inv: &Inventory, assign: &Assign) -> ScheduleError {
    let fits: Vec<&Node> = inv
        .nodes
        .iter()
        .filter(|n| vm_fits(vm, inv, n, assign).is_ok())
        .collect();
    if fits.is_empty() {
        // 계획 94: GPU 자리가 모자란 노드가 있으면 무엇이 왜 모자란지(409 `insufficient_gpu`, 노드 이름 순)
        if !vm.spec.gpus.is_empty() {
            let mut shortages: Vec<GpuShortage> = inv
                .nodes
                .iter()
                .filter_map(|n| match vm_fits_why(vm, inv, n, assign) {
                    Err(FitError::InsufficientGpu(s)) => Some(s),
                    _ => None,
                })
                .collect();
            shortages.sort_by(|a, b| a.node.cmp(&b.node));
            if !shortages.is_empty() {
                return ScheduleError::InsufficientGpu(GpuShortage::summary(&shortages));
            }
        }
        return ScheduleError::NoNode;
    }
    let rules: BTreeSet<String> = fits
        .into_iter()
        .flat_map(|n| placement::hard_violations(vm, n, inv, assign))
        .collect();
    ScheduleError::PlacementRule(rules.into_iter().collect())
}

/// 스펙 `spec`의 VM을 이 노드에서 켤 수 있는지. 아니면 그 이유다. 메모리는 보지 않는다. 전용 CPU·hugepages는 저장소의
/// 어느 VM도 이 VM으로 보지 않고 센다 — 저장된 VM은 [`vm_fits`]를 쓴다.
pub fn node_fits(spec: &VmSpec, inv: &Inventory, node: &Node) -> Result<(), String> {
    node_fits_with(spec, inv, node, &[])
}

/// [`node_fits`]와 같되 오버커밋 한도를 `admission`의 천장으로 본다(꺼진 채 옮기는 HA VM은 [`Admission::Unlimited`]).
pub fn node_fits_admit(
    spec: &VmSpec,
    inv: &Inventory,
    node: &Node,
    admission: Admission,
) -> Result<(), String> {
    fits(
        spec,
        &BTreeMap::new(),
        inv,
        node,
        &[],
        VmCpu::Start,
        Uuid::nil(),
        &Assign::default(),
        admission,
    )
}

/// [`schedule`]가 이 노드를 후보로 보는지(새로 켬): [`node_fits`]와 같되 저장소의 이 VM(같은 id)은 자리로 세지 않고
/// 전용 CPU·hugepages·NUMA는 `assign`(HA 회차·묶음의 자리)을 따른다(계획 64 §9).
pub fn vm_fits(vm: &Vm, inv: &Inventory, node: &Node, assign: &Assign) -> Result<(), String> {
    vm_fits_admit(vm, inv, node, assign, Admission::Normal)
}

/// [`vm_fits`]이고 까닭을 [`FitError`]로 준다(계획 94 — GPU·노드 그룹 까닭의 코드).
pub fn vm_fits_why(vm: &Vm, inv: &Inventory, node: &Node, assign: &Assign) -> Result<(), FitError> {
    fits_as(
        &vm.spec,
        &vm.labels,
        inv,
        node,
        &[],
        VmCpu::Start,
        vm.id,
        assign,
        Admission::Normal,
    )
}

/// 꺼진 VM을 노드에서 새로 켤 때 계획 94 단계(GPU 자리·GPU 메모리·노드 그룹·아끼기)만 본다(고정 노드 켜기 — 다른
/// 조건은 [`cpu_receives`]·[`numa_receives`]·[`room_starts`]가 본다).
pub fn gpu_starts(vm: &Vm, inv: &Inventory, node: &Node) -> Result<(), FitError> {
    inv.gpu_step(
        &vm.spec,
        &vm.labels,
        node,
        VmCpu::Start,
        vm.id,
        &Assign::default(),
        Admission::Normal,
    )
}

/// [`vm_fits`]와 같되 오버커밋 한도를 `admission`의 천장으로 본다(HA 복구는 [`Admission::Failover`]).
pub fn vm_fits_admit(
    vm: &Vm,
    inv: &Inventory,
    node: &Node,
    assign: &Assign,
    admission: Admission,
) -> Result<(), String> {
    fits(
        &vm.spec,
        &vm.labels,
        inv,
        node,
        &[],
        VmCpu::Start,
        vm.id,
        assign,
        admission,
    )
}

/// 마이그레이션이 옮길 디스크(노드 로컬 풀의 디스크): 디스크마다 대상 풀(`pool`, 없으면 같은 이름의
/// 풀)과 대상 형식. 대상 풀이 지금 형식을 담으면([`pool_formats`]) 그대로, 아니면 그 풀의 기본 형식(raw만 담는 블록
/// 풀은 raw)이다. 공유 풀의 디스크와 볼륨·풀 기록이 없는 디스크는 옮기지 않는다.
pub fn disk_moves(spec: &VmSpec, inv: &Inventory, pool: Option<&StoragePool>) -> Vec<DiskMove> {
    let qcow2_ok = inv.lvm_shared_qcow2();
    spec.disks
        .iter()
        .filter_map(|disk| {
            let volume = inv.volumes.iter().find(|v| v.name == disk.volume)?;
            let source = inv.pools.iter().find(|p| p.name == volume.spec.pool)?;
            if is_shared(source) {
                return None;
            }
            let target = pool.unwrap_or(source);
            let formats = pool_formats(&target.spec.backend, qcow2_ok);
            let format = if formats.contains(&volume.spec.format) {
                volume.spec.format
            } else {
                formats[0]
            };
            Some(DiskMove {
                volume: volume.id,
                pool: target.name.clone(),
                format,
                existing: false,
            })
        })
        .collect()
}

/// 노드 `node`에 VM의 쓸 수 있는 복제본([`replica_ready`])이 있으면 노드 로컬 풀 디스크마다 그 복제본으로 옮기는
/// 이동(`existing`): 대상 풀은 그 복제 대상의 `pool`(없으면 같은 이름), 형식은 [`disk_moves`]의 규칙이다. 복제본의 크기
/// 비교는 볼륨의 `spec.size_bytes`(회차가 적는 가상 크기와 같다)로 한다. `node`가 복제 대상이 아니거나, 대상 풀이 없거나,
/// 쓸 수 있는 복제본이 없거나, 옮길 볼륨 가운데 어느 노드에 있는지 모르는 것(`status.node` 없음 — 승격이 거절한다)이
/// 있으면 None이다.
pub fn replica_moves(vm: &Vm, inv: &Inventory, node: Uuid) -> Option<Vec<DiskMove>> {
    let target = vm.spec.replication.iter().find(|t| t.node == node)?;
    let pool = match &target.pool {
        Some(name) => Some(inv.pools.iter().find(|p| &p.name == name)?),
        None => None,
    };
    let mut moves = disk_moves(&vm.spec, inv, pool);
    let volumes: Vec<&Volume> = moves
        .iter()
        .filter_map(|m| inv.volumes.iter().find(|v| v.id == m.volume))
        .collect();
    if volumes.iter().any(|v| v.status.node.is_none()) {
        return None;
    }
    let local: Vec<ReplicaVolume> = volumes
        .iter()
        .map(|v| ReplicaVolume {
            id: v.id,
            size_bytes: v.spec.size_bytes,
        })
        .collect();
    replica_ready(vm, node, &local)?;
    for m in &mut moves {
        m.existing = true;
    }
    Some(moves)
}

/// VM을 노드 `node`로 옮길 때의 디스크 이동. `node`가 VM의 복제 대상이면(계획 55) 노드 로컬 풀 디스크마다 그 대상의 풀(없으면
/// 같은 이름)에 있는 복제본으로의 이동(`existing` — 새로 만들지 않고 복제 뒤 바뀐 것만 보낸다)이다. 그때 `pool`이 있으면 그
/// 복제본의 풀과 같아야 한다(아니면 오류 문구). 대상 풀을 찾지 못하면 복제본이 아닌 것처럼 본다. 복제 대상이 아니면
/// [`disk_moves`]와 같다.
pub fn migration_moves(
    vm: &Vm,
    inv: &Inventory,
    node: Uuid,
    pool: Option<&StoragePool>,
) -> Result<Vec<DiskMove>, String> {
    let replica = vm.spec.replication.iter().find(|t| t.node == node);
    let replica_pool = match replica.map(|t| &t.pool) {
        None => return Ok(disk_moves(&vm.spec, inv, pool)),
        Some(None) => None,
        Some(Some(name)) => match inv.pools.iter().find(|p| &p.name == name) {
            Some(p) => Some(p),
            None => return Ok(disk_moves(&vm.spec, inv, pool)),
        },
    };
    let mut moves = disk_moves(&vm.spec, inv, replica_pool);
    if let Some(pool) = pool
        && let Some(m) = moves.iter().find(|m| m.pool != pool.name)
    {
        let name = inv
            .nodes
            .iter()
            .find(|n| n.id == node)
            .map_or_else(|| node.to_string(), |n| n.name.clone());
        return Err(format!(
            "node {name:?} holds the replica of VM {:?} in pool {:?}; migrate without --pool or remove the node from the replication targets",
            vm.name, m.pool
        ));
    }
    for m in &mut moves {
        m.existing = true;
    }
    Ok(moves)
}

/// 마이그레이션 디스크별 대상 풀(계획 121 §5.4): `pools`(볼륨 id → 풀 이름)에 적힌 디스크의 대상 풀·형식을 바꾼다(형식은
/// [`disk_moves`]의 규칙). 복사하지 않는 디스크(공유 풀)나 대상의 복제본으로 옮기는 디스크면, 없는 풀이면 오류다.
pub fn override_pools(
    moves: &mut [DiskMove],
    inv: &Inventory,
    pools: &BTreeMap<Uuid, String>,
) -> Result<(), String> {
    let qcow2_ok = inv.lvm_shared_qcow2();
    for (volume, name) in pools {
        let label = inv
            .volumes
            .iter()
            .find(|v| v.id == *volume)
            .map_or_else(|| volume.to_string(), |v| v.name.clone());
        let Some(m) = moves.iter_mut().find(|m| m.volume == *volume) else {
            return Err(format!(
                "volume {label:?} is not a node-local disk of the VM; only disks that are copied can get a target pool"
            ));
        };
        if m.existing {
            return Err(format!(
                "volume {label:?} moves to its replica on the target node; it cannot get another pool"
            ));
        }
        let pool = inv
            .pools
            .iter()
            .find(|p| &p.name == name)
            .ok_or_else(|| format!("storage pool {name:?} not found"))?;
        let source = inv
            .volumes
            .iter()
            .find(|v| v.id == *volume)
            .map(|v| v.spec.format);
        let formats = pool_formats(&pool.spec.backend, qcow2_ok);
        m.format = match source {
            Some(f) if formats.contains(&f) => f,
            _ => formats[0],
        };
        m.pool = pool.name.clone();
    }
    Ok(())
}

/// [`node_fits`]와 같되 노드 로컬 풀 디스크가 있어 그 노드에서 쓸 수 없는 VM은 그 노드에 쓸 수 있는 복제본이 있으면
/// 그 복제본의 풀로 본다([`replica_moves`]). HA 복구가 쓴다(새로 켜므로 CPU는 스펙을 해석한다). 도는 VM을 옮기는
/// 되돌아가기·균형 조정기는 [`replica_migration_fits`]다.
pub fn replica_fits(vm: &Vm, inv: &Inventory, node: &Node) -> Result<(), String> {
    replica_fits_with(vm, inv, node, &Assign::default())
}

/// [`replica_fits`]와 같되 전용 CPU·hugepages·NUMA는 `assign`(HA 회차의 자리)을 따른다.
pub fn replica_fits_with(
    vm: &Vm,
    inv: &Inventory,
    node: &Node,
    assign: &Assign,
) -> Result<(), String> {
    replica_fits_admit(vm, inv, node, assign, Admission::Normal)
}

/// [`replica_fits_with`]와 같되 오버커밋 한도를 `admission`의 천장으로 본다(HA 복구는 [`Admission::Failover`]).
pub fn replica_fits_admit(
    vm: &Vm,
    inv: &Inventory,
    node: &Node,
    assign: &Assign,
    admission: Admission,
) -> Result<(), String> {
    replica_fits_as(vm, inv, node, VmCpu::Start, assign, admission)
}

/// [`replica_fits`]와 같되 CPU·NUMA는 도는 VM의 기록이다([`migration_fits`]).
pub fn replica_migration_fits(vm: &Vm, inv: &Inventory, node: &Node) -> Result<(), String> {
    replica_migration_fits_with(vm, inv, node, &Assign::default())
}

/// [`replica_migration_fits`]와 같되 전용 CPU·hugepages·NUMA는 `assign`(계획한 옮기기)을 따른다.
pub fn replica_migration_fits_with(
    vm: &Vm,
    inv: &Inventory,
    node: &Node,
    assign: &Assign,
) -> Result<(), String> {
    replica_fits_as(vm, inv, node, VmCpu::of(vm), assign, Admission::Normal)
}

fn replica_fits_as(
    vm: &Vm,
    inv: &Inventory,
    node: &Node,
    cpu: VmCpu<'_>,
    assign: &Assign,
    admission: Admission,
) -> Result<(), String> {
    let labels = &vm.labels;
    let plain = fits(
        &vm.spec,
        labels,
        inv,
        node,
        &[],
        cpu,
        vm.id,
        assign,
        admission,
    );
    if plain.is_ok() {
        return plain;
    }
    match replica_moves(vm, inv, node.id) {
        Some(moves) if !moves.is_empty() => fits(
            &vm.spec, labels, inv, node, &moves, cpu, vm.id, assign, admission,
        ),
        _ => plain,
    }
}

/// [`node_fits`]와 같되 `moves`의 디스크([`disk_moves`])는 볼륨이 있는 노드 대신 대상 풀을 이 노드에서
/// 쓸 수 있는지 본다.
pub fn node_fits_with(
    spec: &VmSpec,
    inv: &Inventory,
    node: &Node,
    moves: &[DiskMove],
) -> Result<(), String> {
    fits(
        spec,
        &BTreeMap::new(),
        inv,
        node,
        moves,
        VmCpu::Start,
        Uuid::nil(),
        &Assign::default(),
        Admission::Normal,
    )
}

/// 도는 VM을 옮길 대상(라이브 마이그레이션·비우기·균형 조정·되돌아가기): [`node_fits_with`]와 같되 CPU는 스펙을 새로
/// 해석하지 않고 켤 때 기록한 것(`status.hardware.cpu_resolved`)을 본다 — 받는 쪽은 원본과 같은 CPUID로 켠다. 하드웨어
/// 기록이 없으면(꺼진 VM) [`node_fits_with`]와 같다. NUMA도 켤 때 기록한 모양(`hardware.numa`)을 대상에 맞춰 본다(계획 64
/// §11 — 받는 쪽 할당기가 같은 함수로 고른다).
pub fn migration_fits(
    vm: &Vm,
    inv: &Inventory,
    node: &Node,
    moves: &[DiskMove],
) -> Result<(), String> {
    migration_fits_with(vm, inv, node, moves, &Assign::default())
}

/// [`migration_fits`]와 같되 전용 CPU·hugepages·NUMA는 `assign`(함께 옮기는 묶음)을 따른다.
pub fn migration_fits_with(
    vm: &Vm,
    inv: &Inventory,
    node: &Node,
    moves: &[DiskMove],
    assign: &Assign,
) -> Result<(), String> {
    fits(
        &vm.spec,
        &vm.labels,
        inv,
        node,
        moves,
        VmCpu::of(vm),
        vm.id,
        assign,
        Admission::Normal,
    )
}

/// 보조를 둘 노드가 없는 까닭
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoSecondary {
    /// VM을 읽는 사람 모두에게 보일 글. 노드의 이름과 사정, 다른 VM의 일은 넣지 않는다.
    pub why: String,
    /// 노드마다의 까닭(로그에만)
    pub detail: String,
}

impl From<String> for NoSecondary {
    fn from(why: String) -> Self {
        let detail = why.clone();
        Self { why, detail }
    }
}

impl From<&str> for NoSecondary {
    fn from(why: &str) -> Self {
        why.to_string().into()
    }
}

/// 주 노드 `me`에서 도는 FT VM(계획 177)의 보조를 둘 노드: 정해 둔 노드, 없으면 조건이 맞는 노드 가운데 지난 짝, 장애 구역(노드 레이블
/// `zone`)이 주와 다른 노드, 메모리가 많이 남은 노드 차례다. 이 VM이 이어 갈 곳이므로 마이그레이션을 받을 때의 조건과 hard 배치 규칙을
/// 모두 지켜야 한다.
pub fn pick_ft_secondary(vm: &Vm, inv: &Inventory, me: Uuid) -> Result<Uuid, NoSecondary> {
    let mine = inv.nodes.iter().find(|n| n.id == me);
    let mine = mine.ok_or("the node of the VM is gone")?;
    let none = Assign::default();
    let full = |n: &Node| {
        let on = |v: &&Vm| {
            v.id != vm.id
                && v.spec.ft.is_some()
                && placement::seat_on(v, n.id, &none, false).is_some()
        };
        inv.vms.iter().filter(on).count() >= MAX_FT_GUESTS
    };
    if full(mine) {
        let runs = format!("already runs {MAX_FT_GUESTS} fault tolerant VMs");
        return Err(NoSecondary {
            why: format!("the node of the VM {runs}"),
            detail: format!("node {:?} {runs}", mine.name),
        });
    }
    let pool = match vm.spec.ft.as_ref().and_then(|ft| ft.pool) {
        None => None,
        Some(id) => {
            let pool = inv.pools.iter().find(|p| p.id == id);
            Some(pool.ok_or("the storage pool of the standby is gone")?)
        }
    };
    let mut pools: Vec<&StoragePool> = Vec::new();
    for disk in &vm.spec.disks {
        let volume = inv.volumes.iter().find(|v| v.name == disk.volume);
        let volume = volume.ok_or_else(|| format!("volume {:?} not found", disk.volume))?;
        let its = || inv.pools.iter().find(|p| p.name == volume.spec.pool);
        let pool = pool.or_else(its);
        pools.push(pool.ok_or("the storage pool of the standby is gone")?);
    }
    let moves = disk_moves(&vm.spec, inv, pool);
    let need = Load::of(vm, Seat::Second);
    let refusal = |n: &Node| -> Option<NoSecondary> {
        if n.id == me {
            return Some("it is the node the VM runs on".into());
        }
        if let Some(why) = cannot_pair(mine.status.ft.as_ref(), n.status.ft.as_ref()) {
            return Some(NoSecondary {
                why: "it cannot run fault tolerant VMs together with the node of the VM".into(),
                detail: why,
            });
        }
        if let Some(p) = pools.iter().find(|p| !pool_usable_on(p, n)) {
            return Some(format!("storage pool {:?} is not on it", p.name).into());
        }
        if let Err(why) = migration_fits(vm, inv, n, &moves) {
            return Some(NoSecondary {
                why: "it does not meet the requirements of the VM".into(),
                detail: why,
            });
        }
        let rules = placement::hard_violations(vm, n, inv, &none);
        if !rules.is_empty() {
            return Some(NoSecondary {
                why: "it breaks a placement rule".into(),
                detail: format!("it breaks placement rule {}", rules.join(", ")),
            });
        }
        if full(n) {
            return Some(format!("it already runs {MAX_FT_GUESTS} fault tolerant VMs").into());
        }
        let room = inv.room(n, &[vm.id], &none);
        let short = |why: String, left: i64| NoSecondary {
            detail: format!("{why}, {} MiB is left", left.max(0)),
            why,
        };
        if room.memory_mib < need.small_mib as i64 {
            let why = format!(
                "the standby needs twice the memory of the VM ({} MiB)",
                need.small_mib
            );
            return Some(short(why, room.memory_mib));
        }
        // 보장의 합은 배율과 상관없이 물리 안이다([`Inventory::room_check_as`]). 보조의 보장에는 사본도 든다.
        let a = room.allocatable.filter(|_| inv.reclaim)?;
        let used = placement::guaranteed(n, inv, &none, &[vm.id]);
        let left = a.vm_memory_mib() as i64 - used as i64;
        (left < need.guaranteed_mib as i64).then(|| {
            let why = format!(
                "the standby needs {} MiB of guaranteed memory",
                need.guaranteed_mib
            );
            short(why, left)
        })
    };
    if let Some(wanted) = vm.spec.ft.as_ref().and_then(|ft| ft.secondary_node) {
        let node = inv.nodes.iter().find(|n| n.id == wanted);
        let node = node.ok_or("the node chosen for the standby is gone")?;
        return match refusal(node) {
            Some(e) => Err(NoSecondary {
                why: format!("the node chosen for the standby cannot hold it: {}", e.why),
                detail: format!("node {:?} cannot hold the standby: {}", node.name, e.detail),
            }),
            None => Ok(wanted),
        };
    }
    let last = vm.status.ft.as_ref().and_then(|ft| ft.secondary);
    let zone = |n: &Node| n.labels.get("zone").cloned();
    let near = |n: &Node| zone(n).is_some() && zone(n) == zone(mine);
    let fit = inv.nodes.iter().filter(|n| refusal(n).is_none());
    let best = fit.min_by_key(|n| {
        let left = inv.room(n, &[vm.id], &none).memory_mib;
        (Some(n.id) != last, near(n), -left, n.name.clone())
    });
    if let Some(node) = best {
        return Ok(node.id);
    }
    let others = inv.nodes.iter().filter(|n| n.id != me);
    let (mut why, mut detail) = (BTreeSet::new(), Vec::new());
    for (n, e) in others.filter_map(|n| Some((n, refusal(n)?))) {
        why.insert(e.why);
        detail.push(format!("{}: {}", n.name, e.detail));
    }
    let none = |list: String| format!("no node can hold the standby of the VM ({list})");
    let why: Vec<String> = why.into_iter().collect();
    Err(NoSecondary {
        why: none(why.join("; ")),
        detail: none(detail.join("; ")),
    })
}

/// `host`·`max` VM을 `from`에서 `to`로 옮길 때의 경고(계획 63 §10, 막지 않는다): 두 노드의 카탈로그가 다르고 대상
/// `supported`에 원본 `supported`의 플래그(VM이 끈 것 빼고)가 빠졌으면 `target node "n3" lacks avx512vbmi, amx-tile that
/// the guest may be using`이다. 게스트는 켤 때 본 CPUID를 쓰므로 대상이 원본의 상위 집합이면 경고가 없다. 같은 해시,
/// 카탈로그를 모르는 노드, 명명 모델·수준·`cluster` VM(대상이 켤 수 있는지를 노드 조건이 본다)도 None이다.
pub fn host_cpu_warning(vm: &Vm, inv: &Inventory, from: &Node, to: &Node) -> Option<String> {
    let lacks = host_cpu_lacks(vm, inv, from, to)?;
    Some(format!(
        "target node {:?} lacks {} that the guest may be using",
        to.name,
        lacks.join(", ")
    ))
}

/// [`host_cpu_warning`]의 빠진 플래그(원본 카탈로그 순). 경고가 없으면 None이다.
pub fn host_cpu_lacks(vm: &Vm, inv: &Inventory, from: &Node, to: &Node) -> Option<Vec<String>> {
    let (model, off): (&str, Vec<&str>) = match &vm.status.hardware {
        Some(hw) => match &hw.cpu_resolved {
            Some(r) => (
                r.model.as_str(),
                r.flags
                    .iter()
                    .filter(|(_, on)| !**on)
                    .map(|(f, _)| f.as_str())
                    .collect(),
            ),
            None => (hw.cpu.model.as_str(), Vec::new()),
        },
        None => (vm.spec.cpu.model.as_str(), Vec::new()),
    };
    if !matches!(model, "host" | "max") {
        return None;
    }
    let hash = |n: &Node| n.status.cpu.as_ref().map(|c| c.catalog.clone());
    let (source, target) = (hash(from)?, hash(to)?);
    if source == target {
        return None;
    }
    let source = inv.cpu_catalogs.get(&source)?;
    let target = inv.cpu_catalogs.get(&target)?;
    let there: BTreeSet<&str> = target.names(&target.supported).collect();
    let lacks: Vec<String> = source
        .names(&source.supported)
        .filter(|f| !there.contains(f) && !off.contains(f))
        .map(str::to_string)
        .collect();
    (!lacks.is_empty()).then_some(lacks)
}

/// VM의 스펙을 노드에서 새로 켤 수 있는지 CPU만 본다(껐다 켜기 — 리뷰 1 I2). 다른 조건은 그 노드에서 이미 도는
/// VM이라 보지 않는다(메모리를 두 번 세지 않게).
pub fn cpu_starts(spec: &VmSpec, inv: &Inventory, node: &Node) -> Result<(), String> {
    inv.cpu_fits(spec, node, VmCpu::Start)
}

/// 도는 VM의 기록된 CPU(꺼진 VM이면 스펙의 해석)를 노드가 켤 수 있는지만 본다([`migration_fits`]의 CPU 부분). 다른
/// 조건을 따로 보는 라이브 마이그레이션 후보 거름(HA 검사의 옮기기)이 쓴다.
pub fn cpu_receives(vm: &Vm, inv: &Inventory, node: &Node) -> Result<(), String> {
    inv.cpu_fits(&vm.spec, node, VmCpu::of(vm))
}

/// 도는 VM의 기록된 NUMA 모양(꺼진 VM이면 스펙)을 노드의 빈 전용 CPU·hugepages에 맞출 수 있는지만 본다([`migration_fits`]의
/// NUMA 부분, 계획 64). [`cpu_receives`]와 함께 쓴다.
pub fn numa_receives(vm: &Vm, inv: &Inventory, node: &Node) -> Result<(), String> {
    inv.numa_fits(vm.id, &vm.spec, node, VmCpu::of(vm), &Assign::default())
}

/// [`numa_receives`]와 같은 판정이고 맞춘 배치(묶는 VM만)다: 도는 VM은 기록 모양으로 옮길 때, 아니면 스펙으로 켤 때
/// (`GET /vms/{key}/numa`).
pub fn numa_plan(vm: &Vm, inv: &Inventory, node: &Node) -> Result<Option<numa::Fit>, String> {
    inv.numa_plan(vm.id, &vm.spec, node, VmCpu::of(vm), &Assign::default())
}

/// VM의 스펙을 노드에서 새로 켤 때 NUMA 모양이 맞는지만 본다(껐다 켜기, 계획 64). 이 VM이 잡은 것은 세지 않는다.
pub fn numa_starts(vm: &Vm, inv: &Inventory, node: &Node) -> Result<(), String> {
    inv.numa_fits(vm.id, &vm.spec, node, VmCpu::Start, &Assign::default())
}

/// 도는 VM을 노드 `from`에서 옮길 수 있는 다른 노드(온라인, 유지보수·위트니스가 아님, 머신의 아키텍처)가 모두 호스트 신뢰(계획 205),
/// CPU나 NUMA(전용 CPU·hugepages, 계획 64) 때문에 받지 못하면 그 첫 까닭이다(리뷰 2 #5). 비우기·호스트 종료가 "no node with
/// capacity" 대신 보인다. 받을 수 있는 노드가 하나라도 있거나 후보가 없으면 None이다(다른 까닭이다).
pub fn blocks_every_move(vm: &Vm, inv: &Inventory, from: Uuid) -> Option<MoveBlocked> {
    let arch = vm.spec.machine.arch();
    let mut first = None;
    for n in inv.nodes.iter().filter(|n| {
        n.id != from
            && !n.spec.witness
            && !n.spec.maintenance
            && n.status.online
            && n.status.arch == Some(arch)
    }) {
        if let Some(message) = inv.not_trusted(&vm.spec, n) {
            first.get_or_insert(MoveBlocked::on("node_untrusted", n, message));
            continue;
        }
        // QEMU 판(계획 143-4)은 [`cpu_receives`]가 함께 보지만 화면이 제 말로 옮기게 갈래를 따로 둔다.
        let qemu = match (&vm.status.hardware, vm.status.node) {
            (Some(hw), Some(at)) if at != n.id => inv.qemu_fits(hw, n).err(),
            _ => None,
        };
        let blocked = match cpu_receives(vm, inv, n) {
            Err(message) if qemu.as_ref() == Some(&message) => {
                Some(MoveBlocked::on("qemu_version", n, message))
            }
            Err(message) => Some(cpu_blocked(vm, n, message)),
            Ok(()) => numa_receives(vm, inv, n)
                .err()
                .map(|message| MoveBlocked::on("numa", n, message)),
        };
        first.get_or_insert(blocked?);
    }
    first
}

/// [`blocks_every_move`]의 까닭: 영어 글과 화면이 제 말로 옮길 갈래·값 — `cpu_not_migratable`(`flags`: QEMU가 라이브로
/// 옮기지 못하는 CPU 플래그), `node_untrusted`(`node`: 신뢰되지 않은 노드), `cpu_model`(`node`: VM의 CPU를 켤 수 없는 노드), `numa`(`node`: 전용 CPU·hugepages·NUMA
/// 자리가 없는 노드), `qemu_version`(`node`: VM의 QEMU보다 옛 판이거나 판이 달라 받지 못하는 노드, 계획 143-4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveBlocked {
    pub code: &'static str,
    pub params: BTreeMap<String, String>,
    pub message: String,
}

impl MoveBlocked {
    fn on(code: &'static str, node: &Node, message: String) -> Self {
        Self {
            code,
            params: BTreeMap::from([("node".to_string(), node.name.clone())]),
            message,
        }
    }
}

/// [`cpu_receives`]가 막은 까닭의 갈래: 기록된 CPU의 플래그가 라이브 마이그레이션을 막으면 `cpu_not_migratable`, 아니면
/// 그 노드가 VM의 CPU를 켤 수 없음(`cpu_model`)
fn cpu_blocked(vm: &Vm, node: &Node, message: String) -> MoveBlocked {
    let blockers = vm
        .status
        .hardware
        .as_ref()
        .and_then(|hw| hw.cpu_resolved.as_ref())
        .map(|r| r.migration_blockers())
        .unwrap_or_default();
    if !blockers.is_empty() && message == migration_blocked(&blockers) {
        let flags = blockers
            .iter()
            .map(|f| format!("+{f}"))
            .collect::<Vec<_>>()
            .join(", ");
        return MoveBlocked {
            code: "cpu_not_migratable",
            params: BTreeMap::from([("flags".to_string(), flags)]),
            message,
        };
    }
    MoveBlocked::on("cpu_model", node, message)
}

/// 노드 조건. `labels`는 VM의 레이블(노드 그룹 아끼기), `skip`은 자리로 세지 않을 VM(이 VM), `assign`은 전용 CPU·
/// hugepages·NUMA·GPU를 셀 때 따를 자리, `admission`은 오버커밋 한도의 천장이다.
#[allow(clippy::too_many_arguments)]
fn fits(
    spec: &VmSpec,
    labels: &BTreeMap<String, String>,
    inv: &Inventory,
    node: &Node,
    moves: &[DiskMove],
    cpu: VmCpu<'_>,
    skip: Uuid,
    assign: &Assign,
    admission: Admission,
) -> Result<(), String> {
    fits_as(spec, labels, inv, node, moves, cpu, skip, assign, admission).map_err(|e| e.to_string())
}

/// [`fits`]이고 까닭을 [`FitError`]로 준다(계획 94 단계의 코드).
#[allow(clippy::too_many_arguments)]
fn fits_as(
    spec: &VmSpec,
    labels: &BTreeMap<String, String>,
    inv: &Inventory,
    node: &Node,
    moves: &[DiskMove],
    cpu: VmCpu<'_>,
    skip: Uuid,
    assign: &Assign,
    admission: Admission,
) -> Result<(), FitError> {
    base_fits(spec, inv, node, moves, cpu, skip, assign).map_err(FitError::Other)?;
    // 계획 94: GPU·노드 그룹(GPU 청구도 그룹도 없으면 보지 않는다)
    inv.gpu_step(spec, labels, node, cpu, skip, assign, admission)?;
    // 계획 86: 오버커밋 한도(설정이 있을 때만 — 없으면 옛 동작). HA 복구는 비상 천장(`Admission::Failover`)이다.
    if inv.limits.is_some() {
        inv.room_check_as(node, RoomNeed::fits(spec, cpu), &[skip], assign, admission)
            .map_err(|e| FitError::Other(e.to_string()))?;
    }
    Ok(())
}

/// 암호화 VM(계획 103 §7)의 vTPM·디스크 볼륨의 KEK 가운데 노드가 알리지 않은(`status.crypto.ready_keks`) 첫 것
pub(crate) fn missing_kek<'a>(
    spec: &'a VmSpec,
    inv: &'a Inventory,
    node: &Node,
) -> Option<&'a str> {
    let ready = node
        .status
        .crypto
        .as_ref()
        .map_or(&[][..], |c| &c.ready_keks[..]);
    let disks = spec.disks.iter().filter_map(|d| {
        inv.volumes
            .iter()
            .find(|v| v.name == d.volume)
            .and_then(|v| v.spec.encryption.as_ref())
    });
    spec.encryption
        .iter()
        .chain(disks)
        .map(|e| e.kek_id.as_str())
        .find(|k| !ready.iter().any(|r| r == k))
}

/// 내장 DHCP NIC(커널 네트워크·IPv4 DHCP 서브넷·IPv4 주소 — 계획 107 §5.3)가 있는 VM인데 노드가 `kernel-dhcp`를 알리지
/// 않으면(macOS·옛 노드) 까닭 `kernel_dhcp_unsupported`
pub(crate) fn no_kernel_dhcp(spec: &VmSpec, inv: &Inventory, node: &Node) -> Option<String> {
    let has = node
        .status
        .features
        .iter()
        .any(|f| f == orbivisor_types::node::KERNEL_DHCP);
    (!has && spec.has_kernel_dhcp(&inv.networks)).then(|| {
        format!(
            "node {:?} has no built-in DHCP for the VM's DHCP subnets (kernel_dhcp_unsupported: needs a Linux node with feature kernel-dhcp)",
            node.name
        )
    })
}

/// 강화 VM(계획 104 §5)인데 노드가 강화 노드([`QemuIsolation::hardened`])가 아니면 그 까닭(`not_hardened`)
///
/// [`QemuIsolation::hardened`]: orbivisor_types::node::QemuIsolation::hardened
pub(crate) fn not_hardened(spec: &VmSpec, node: &Node) -> Option<String> {
    let hardened = node
        .status
        .qemu_isolation
        .as_ref()
        .is_some_and(|q| q.hardened());
    (spec.hardened && !hardened).then(|| {
        format!(
            "node {:?} is not hardened for the hardened VM (not_hardened: needs seccomp, a QEMU user, SELinux labels without errors and core scheduling)",
            node.name
        )
    })
}

/// 노드가 VM의 공유 폴더(계획 194 2부)를 쓰지 못하는 까닭: virtiofsd가 없거나 폴더의 풀이 그 노드에서 준비되지 않았다. 도는 VM이면
/// 스펙에서 떼었어도 꺼질 때까지 쓰는 것을 함께 본다(실시간 마이그레이션의 대상도 그것을 연다).
fn no_shares(spec: &VmSpec, inv: &Inventory, node: &Node, vm: Uuid) -> Option<String> {
    let name = &node.name;
    let running = (inv.vms.iter().find(|v| v.id == vm)).and_then(|v| v.status.hardware.as_ref());
    let running = running.map_or(&[][..], |hw| &hw.shares);
    let mut shares = spec.shares.iter().chain(running).peekable();
    shares.peek()?;
    let status = node.status.shares.as_ref();
    if !status.is_some_and(|s| s.ready) {
        let why = status.and_then(|s| s.reason.as_deref());
        let why = why.unwrap_or("not reported by the node");
        return Some(format!("node {name:?} cannot use shared folders: {why}"));
    }
    let pool = |share: &str| {
        let share = inv.shares.iter().find(|s| s.name == share)?;
        inv.pools.iter().find(|p| p.name == share.spec.pool)
    };
    let missing = shares.find(|s| pool(&s.share).is_some_and(|p| !pool_usable_on(p, node)))?;
    Some(format!(
        "node {name:?} cannot use the storage pool of shared folder {:?}",
        missing.share
    ))
}

/// 컨테이너(계획 175)나 강한 격리로 도는 부하 분산 프록시(계획 178)인데 노드가 켤 수 없거나, 컨테이너와 강화 VM이 한 노드에 있게 되면 그 까닭. 컨테이너는 노드의 커널을 함께 쓰므로
/// 강화 VM이 막으려는 이웃이다.
pub(crate) fn no_container(
    spec: &VmSpec,
    inv: &Inventory,
    node: &Node,
    skip: Uuid,
    assign: &Assign,
) -> Option<String> {
    let name = &node.name;
    if spec.container.is_some() || spec.appliance.is_some() {
        let status = node.status.containers.as_ref();
        let (ready, reason, what) = if spec.shares_kernel() {
            let c = status.map(|c| (c.ready, c.reason.as_deref()));
            (c.is_some_and(|c| c.0), c.and_then(|c| c.1), "containers")
        } else {
            let i = status.and_then(|c| c.isolation.as_ref());
            (
                i.is_some_and(|i| i.ready),
                i.and_then(|i| i.reason.as_deref()),
                match spec.appliance {
                    Some(_) => "load balancer proxies",
                    None => "containers with strong isolation",
                },
            )
        };
        if !ready {
            let why = reason.unwrap_or("not reported by the node");
            return Some(format!("node {name:?} cannot run {what}: {why}"));
        }
    }
    // 자기 커널을 쓰는 컨테이너는 VM과 같은 이웃이다.
    let (clashes, what): (fn(&VmSpec) -> bool, _) = if spec.shares_kernel() {
        (|s| s.hardened, "a hardened VM")
    } else if spec.hardened {
        (VmSpec::shares_kernel, "a container")
    } else {
        return None;
    };
    inv.vms
        .iter()
        .any(|v| {
            v.id != skip && clashes(&v.spec) && placement::occupied(v, assign).contains(&node.id)
        })
        .then(|| {
            format!("node {name:?} runs {what}; hardened VMs and containers do not share a node")
        })
}

/// 기밀 VM(계획 106 §6)인데 노드가 그 기술을 켤 수 없으면 그 까닭: `ready`가 아님(`not_confidential_capable`), 자리(`slots`)가
/// 있고 그 노드에 켜기로 된 같은 기술 VM(`skip` 빼고, [`Assign`]을 따름)이 다 채움(`confidential_slots_full`). 기밀 VM이
/// 아니면 None.
pub(crate) fn not_confidential(
    spec: &VmSpec,
    inv: &Inventory,
    node: &Node,
    skip: Uuid,
    assign: &Assign,
) -> Option<String> {
    use orbivisor_types::cvm::CvmState;
    let tech = spec.confidential?;
    let name = &node.name;
    let label = tech.label();
    let Some(support) = node.status.confidential.as_ref().map(|c| c.get(tech)) else {
        return Some(format!(
            "node {name:?} cannot run {label} VMs: not reported by the node (not_confidential_capable)"
        ));
    };
    let why = match support.state {
        CvmState::Ready => None,
        CvmState::Unsupported => Some("the CPU does not support it"),
        CvmState::Disabled => Some(support.reason.as_deref().unwrap_or("disabled")),
    };
    if let Some(why) = why {
        return Some(format!(
            "node {name:?} cannot run {label} VMs: {why} (not_confidential_capable)"
        ));
    }
    let slots = support.slots?;
    let used = inv
        .vms
        .iter()
        .filter(|v| v.id != skip && v.spec.confidential == Some(tech))
        .filter(|v| placement::occupied(v, assign).contains(&node.id))
        .count();
    (used >= slots as usize).then(|| {
        format!(
            "node {name:?} has no free {label} slot ({used} of {slots} in use) (confidential_slots_full)"
        )
    })
}

/// [`fits`]의 계획 94 전 조건(오버커밋 한도 빼고 — 템플릿·노드 상태·arch·디스크·네트워크·방화벽·QoS·TPM/SB·CPU·NUMA)
fn base_fits(
    spec: &VmSpec,
    inv: &Inventory,
    node: &Node,
    moves: &[DiskMove],
    cpu: VmCpu<'_>,
    skip: Uuid,
    assign: &Assign,
) -> Result<(), String> {
    // 템플릿(계획 58)은 켜지 않는다: 어느 노드에도 놓지 않는다(스케줄러·HA·균형 조정기·마이그레이션 대상 모두).
    // API가 켜기를 막지만 방어로.
    if spec.template {
        return Err("the VM is a template and is never started".into());
    }
    let name = &node.name;
    // 위트니스는 투표만 하는 노드다. 다른 조건과 상관없이 VM을 돌리지 않는다.
    if node.spec.witness {
        return Err(format!("node {name:?} is a witness node"));
    }
    if !node.status.online {
        return Err(format!("node {name:?} is offline"));
    }
    if node.spec.maintenance {
        return Err(format!("node {name:?} is in maintenance"));
    }
    // 호스트 종료 중인 노드는 `mark_offline`까지 온라인·리스가 살아 있다. 다시 등록하면 표시가 지워진다.
    if node.status.shutdown.is_some() {
        return Err(format!("node {name:?} is shutting down"));
    }
    if spec.ha_active() && !ha_capable(node) {
        return Err(format!(
            "node {name:?} does not support HA (fencing is off)"
        ));
    }
    if node.status.arch != Some(spec.machine.arch()) {
        let arch = format!("{:?}", spec.machine.arch()).to_lowercase();
        return Err(format!(
            "node {name:?} does not have the {arch} architecture of the VM's machine type"
        ));
    }
    if !inv.reaches_disks(spec, node, moves) {
        return Err(format!(
            "node {name:?} cannot use the storage pools of the VM's disks"
        ));
    }
    if let Some(why) = no_shares(spec, inv, node, skip) {
        return Err(why);
    }
    if let Some(why) = not_hardened(spec, node) {
        return Err(why);
    }
    if let Some(why) = not_confidential(spec, inv, node, skip, assign) {
        return Err(why);
    }
    if let Some(why) = no_container(spec, inv, node, skip, assign) {
        return Err(why);
    }
    if let Some(why) = inv.not_trusted(spec, node) {
        return Err(why);
    }
    if let Some(kek) = missing_kek(spec, inv, node) {
        return Err(format!(
            "node {name:?} does not have the key encryption key {kek:?} of the encrypted VM (key provider unreachable or the key not shared yet)"
        ));
    }
    for m in moves {
        let usable = inv
            .pools
            .iter()
            .find(|p| p.name == m.pool)
            .is_some_and(|p| pool_usable_on(p, node));
        if !usable {
            let disk = inv
                .volumes
                .iter()
                .find(|v| v.id == m.volume)
                .map_or_else(|| m.volume.to_string(), |v| v.name.clone());
            return Err(format!(
                "node {name:?} cannot use storage pool {:?} for disk {disk:?}",
                m.pool
            ));
        }
    }
    if !inv.has_bridges(spec, node) {
        return Err(format!(
            "node {name:?} does not have the bridges of the VM's networks"
        ));
    }
    if !inv.has_sdn(spec, node) {
        return Err(format!(
            "node {name:?} is not a ready SDN (OVN) chassis for the VM's SDN networks"
        ));
    }
    if let Some(physnet) = inv.missing_physnet(spec, node) {
        return Err(format!(
            "node {name:?} does not have physnet {physnet:?} ready for the VM's provider network"
        ));
    }
    if spec.has_simple_firewall(&inv.networks) && !node.status.firewall {
        return Err(format!(
            "node {name:?} does not have a firewall (nftables) for the VM's security groups"
        ));
    }
    if let Some(why) = no_kernel_dhcp(spec, inv, node) {
        return Err(why);
    }
    // 계획 67 §8.2: 단순 NIC의 속도 제한은 tap의 tc(`NodeStatus.qos`)
    if spec.has_simple_qos(&inv.networks) && !node.status.qos {
        return Err(format!(
            "node {name:?} cannot rate-limit NICs (tc) for the VM's QoS"
        ));
    }
    // 계획 59: TPM·Secure Boot 능력. 능력을 알리지 않은 노드(옛 노드)는 없는 것으로 본다.
    let caps = node.status.firmware_caps.unwrap_or_default();
    if spec.tpm && !caps.tpm {
        return Err(format!(
            "node {name:?} has no swtpm for the VM's TPM (install swtpm and swtpm-tools)"
        ));
    }
    if spec.secure_boot && !caps.secure_boot {
        return Err(format!(
            "node {name:?} has no Secure Boot firmware for the VM (install ovmf with Secure Boot keys)"
        ));
    }
    // 계획 63: CPU 모델·플래그(작업자의 켤 때 확인과 같은 규칙)
    inv.cpu_fits(spec, node, cpu)?;
    // 계획 64: 전용 CPU·hugepages·NUMA 모양(노드 할당기와 같은 맞춤)
    inv.numa_fits(skip, spec, node, cpu, assign)?;
    Ok(())
}

/// HA 용량 예약을 넘는다: 예약을 뺀 메모리에 이 VM이 들어가지 않는다(MiB).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HaCapacity {
    /// HA 가능·온라인·유지보수 아님·종료 표시 없는 노드의 메모리 합
    pub capacity_mib: u64,
    /// 복구 자리로 비워 두는 몫
    pub reserve_mib: u64,
    /// 그 노드들에 자리 잡은 다른 VM(켜진 것, HA 아닌 것도)과 유지보수·종료 중 노드에서 곧 옮겨 올 HA VM의
    /// 메모리 합
    pub used_mib: u64,
    /// 이 VM의 메모리
    pub need_mib: u64,
    /// 모자란 것이 노드 그룹의 N+1(계획 101 §3.4)이면 그 그룹 이름. 없으면 클러스터 설정 `ha_reserve`다.
    pub group: Option<String>,
}

/// HA를 켠(`started`) VM을 켜도 HA 용량 예약(설정 `ha_reserve`)이 남는지 메모리 합으로 본다(조합은 보지
/// 않는다). 예약이 없거나 HA로 켜지 않는 VM은 늘 통과한다. 대상 노드는 HA 가능·온라인·유지보수 아님·종료
/// 표시 없는 노드이고, `used`는 그 노드들에 놓인 켜진 VM(이 VM 빼고, 마이그레이션 중이면 원본에 한 번)과
/// 유지보수(비우기)·종료 중인(얼리기 빼고) HA 가능 노드에 놓인 켜진 `started` HA VM(곧 대상 노드로 온다)이다.
pub fn ha_capacity(inv: &Inventory, settings: &SettingsSpec, vm: &Vm) -> Result<(), HaCapacity> {
    if !vm
        .spec
        .ha
        .as_ref()
        .is_some_and(|ha| ha.state == HaState::Started)
    {
        return Ok(());
    }
    // 오버커밋 한도가 있으면 보통 메모리끼리 견준다(hugepages VM은 풀에서 쓴다 — 계획 86).
    let need_mib = match inv.limits {
        Some(_) => u64::from(vm_small_mib(vm)),
        None => u64::from(vm.spec.memory_mib),
    };
    let fits = |reserve: HaReserve, members: Option<&[String]>, group: Option<&String>| {
        let (capacity_mib, reserve_mib, used_mib) = ha_room(inv, reserve, vm.id, members);
        if used_mib + need_mib <= capacity_mib.saturating_sub(reserve_mib) {
            return Ok(());
        }
        Err(HaCapacity {
            capacity_mib,
            reserve_mib,
            used_mib,
            need_mib,
            group: group.cloned(),
        })
    };
    if let Some(reserve) = settings.ha_reserve {
        fits(reserve, None, None)?;
    }
    // 계획 101 §3.4: hard로 놓이는 그룹에 N+1이 있으면 그 그룹 멤버만으로 같은 셈
    if let Some(p) = &vm.spec.placement
        && p.mode == Strictness::Hard
        && let Some(name) = &p.node_group
        && let Some(g) = inv.node_groups.iter().find(|g| &g.name == name)
        && let Some(reserve) = g.spec.ha_reserve
    {
        fits(reserve, Some(&g.status.members), Some(name))?;
    }
    Ok(())
}

/// HA 용량 예약이 지금 지켜지는지(N+1 판정의 `reserve`, 계획 81): [`ha_capacity`]와 같은 메모리 합으로 켜진 VM 모두를 센다.
pub fn reserve_check(inv: &Inventory, reserve: HaReserve) -> ReserveCheck {
    let (capacity_mib, reserve_mib, used_mib) = ha_room(inv, reserve, Uuid::nil(), None);
    ReserveCheck {
        capacity_mib,
        reserve_mib,
        used_mib,
        ok: used_mib <= capacity_mib.saturating_sub(reserve_mib),
    }
}

/// [`ha_capacity`]의 셈: 대상 노드의 메모리 합, 예약 몫, `skip` 말고 쓰는 메모리(MiB). 오버커밋 한도가 있으면(계획 86)
/// 노드 메모리 대신 할당 가능 메모리(보통 메모리 × 비율)를, 할당 대신 보통 메모리 몫([`vm_small_mib`])을 센다 — 두
/// 분모(hugepages 포함·보통 메모리)가 섞이지 않게. 없으면 지금 셈 그대로다. `members`가 있으면 그 이름의 노드만
/// 본다(계획 101 그룹 N+1).
fn ha_room(
    inv: &Inventory,
    reserve: HaReserve,
    skip: Uuid,
    members: Option<&[String]>,
) -> (u64, u64, u64) {
    let member = |n: &Node| members.is_none_or(|m| m.contains(&n.name));
    let memory = |n: &Node| match &inv.limits {
        Some(l) => overcommit::allocatable(n, l).memory_mib,
        // 호스트 예약(계획 147)은 한도가 없어도 VM 자리가 아니다.
        None => memory_less_reserve_mib(n),
    };
    let targets: Vec<&Node> = inv
        .nodes
        .iter()
        .filter(|n| {
            member(n)
                && ha_capable(n)
                && n.status.online
                && !n.spec.maintenance
                && n.status.shutdown.is_none()
        })
        .collect();
    let capacity_mib: u64 = targets.iter().map(|n| memory(n)).sum();
    let reserve_mib = match reserve {
        HaReserve::Nodes(count) => {
            let mut sizes: Vec<u64> = targets.iter().map(|n| memory(n)).collect();
            sizes.sort_unstable_by(|a, b| b.cmp(a));
            sizes.into_iter().take(usize::from(count)).sum()
        }
        HaReserve::Percent(p) => capacity_mib * u64::from(p) / 100,
    };
    let leaving = |id: Uuid| {
        inv.nodes.iter().any(|n| {
            n.id == id
                && member(n)
                && ha_capable(n)
                && (n.spec.maintenance
                    || n.status
                        .shutdown
                        .is_some_and(|s| s.action != ShutdownAction::Freeze))
        })
    };
    let started = |v: &Vm| {
        v.spec
            .ha
            .as_ref()
            .is_some_and(|ha| ha.state == HaState::Started)
    };
    let target = |id: Uuid| targets.iter().any(|n| n.id == id);
    let used_mib: u64 = inv
        .vms
        .iter()
        .filter(|v| v.id != skip && v.spec.power == PowerState::Running)
        .flat_map(|v| {
            let at = v.spec.node;
            let main = at.filter(|id| target(*id) || (started(v) && leaving(*id)));
            let second = placement::ft_secondary(v).filter(|id| Some(*id) != at && target(*id));
            let main = main.map(|_| Load::of(v, Seat::Main));
            main.into_iter()
                .chain(second.map(|_| Load::of(v, Seat::Second)))
        })
        .map(|l| match inv.limits {
            Some(_) => l.small_mib,
            None => l.allocated_mib,
        })
        .sum();
    (capacity_mib, reserve_mib, used_mib)
}

#[cfg(test)]
mod tests {
    use orbivisor_types::network::Vxlan;
    use orbivisor_types::node::{
        BridgeInfo, Fencing, NodeHa, NodeShutdown, NodeStatus, PoolState, ShutdownAction,
    };
    use orbivisor_types::placement::RuleKind;
    use orbivisor_types::resource::Resource;
    use orbivisor_types::runtime::ImageFormat;
    use orbivisor_types::settings::PlacementPolicy;
    use orbivisor_types::storage::PoolBackend;
    use orbivisor_types::vm::{
        Arch, CdromSpec, CpuSpec, DiskBus, DiskSpec, MachineType, NicModel, NicSpec,
        RunningHardware, VmHa,
    };

    use super::ScheduleError::NoNode;
    use super::*;

    /// 이 spec을 가진 새 VM(규칙에 들지 않는 이름)의 노드를 고른다.
    fn sched(spec: &VmSpec, inv: &Inventory) -> Result<Uuid, ScheduleError> {
        schedule(&Resource::new("me", spec.clone()), inv)
    }

    /// 이 이름의 FT를 돌릴 수 있는 노드
    fn ft_node(name: &str, memory_mib: u64, zone: &str) -> Node {
        let mut n = node(memory_mib);
        n.name = name.into();
        n.labels.insert("zone".into(), zone.into());
        n.status.ft = Some(orbivisor_types::ft::NodeFt {
            ready: true,
            reason: None,
            qemu: Some("11.1.2-1".into()),
            emulated: false,
        });
        n
    }

    fn ft_vm(name: &str, on: &Node) -> Vm {
        let mut vm: Vm = Resource::new(name, spec(1024, Some(on.id), PowerState::Running));
        vm.spec.ft = Some(Default::default());
        vm
    }

    /// Q-2000: 보조가 켠 뒤 지킬 보장(손님의 보장 + 사본)도 물리 메모리 안이어야 한다. 메모리 배율은 보장에 쓰지 않는다.
    #[test]
    fn the_secondary_needs_physical_memory_for_its_copy() {
        let (a, b) = (ft_node("a", 16384, "east"), ft_node("b", 8192, "west"));
        let mut vm = ft_vm("vm", &a);
        vm.spec.memory_mib = 5120;
        let mut inv = Inventory {
            nodes: vec![a.clone(), b.clone()],
            vms: vec![vm.clone()],
            limits: limits(400, 150),
            reclaim: true,
            ..Default::default()
        };
        assert_eq!(inv.room(&b, &[vm.id], &Assign::default()).memory_mib, 12288);
        let refused = pick_ft_secondary(&vm, &inv, a.id).unwrap_err();
        assert!(
            refused.detail.contains("10240 MiB") && refused.detail.contains("8192 MiB"),
            "{refused:?}"
        );
        // 두 벌이 물리 메모리에 들어가면 받는다.
        vm.spec.memory_mib = 4096;
        inv.vms = vec![vm.clone()];
        assert_eq!(pick_ft_secondary(&vm, &inv, a.id), Ok(b.id));
    }

    #[test]
    fn the_secondary_avoids_the_primary_zone() {
        use orbivisor_types::ft::FtStatus;
        let (a, near, far) = (
            ft_node("a", 8192, "east"),
            ft_node("near", 16384, "east"),
            ft_node("far", 4096, "west"),
        );
        let mut vm = ft_vm("vm", &a);
        let mut inv = Inventory {
            nodes: vec![a.clone(), near.clone(), far.clone()],
            vms: vec![vm.clone()],
            ..Default::default()
        };
        let pick = |vm: &Vm, inv: &Inventory| {
            pick_ft_secondary(vm, inv, a.id).map_err(|e| {
                // VM을 읽는 사람 모두에게 보이는 글에는 노드와 다른 VM의 일이 없다.
                for secret in ["near", "far", "\"a\"", "apart", "maintenance", "is left"] {
                    assert!(!e.why.contains(secret), "{}", e.why);
                }
                e.detail
            })
        };
        assert_eq!(pick(&vm, &inv), Ok(far.id));
        // 메모리가 손님의 두 배 남지 않으면 같은 구역이라도 다른 노드다.
        inv.nodes[2].status.memory_mib = 2047;
        assert_eq!(pick(&vm, &inv), Ok(near.id));
        inv.nodes[2].status.memory_mib = 2048;
        assert_eq!(pick(&vm, &inv), Ok(far.id));
        // 지난 짝에는 볼륨이 남아 있다.
        vm.status.ft = Some(FtStatus {
            secondary: Some(near.id),
            ..FtStatus::new(a.id)
        });
        assert_eq!(pick(&vm, &inv), Ok(near.id));
        vm.status.ft = None;
        // 비우는 노드, 이중화할 수 없는 노드, 지킬 규칙을 어기는 노드
        inv.nodes[2].spec.maintenance = true;
        assert_eq!(pick(&vm, &inv), Ok(near.id));
        inv.nodes[1].status.ft.as_mut().unwrap().qemu = Some("11.1.2-2".into());
        let why = pick(&vm, &inv).unwrap_err();
        assert!(
            why.contains("near: the QEMU for fault tolerance differs"),
            "{why}"
        );
        assert!(why.contains("far: node \"far\" is in maintenance"), "{why}");
        inv.nodes[2].spec.maintenance = false;
        let mut other: Vm = Resource::new("other", spec(512, Some(far.id), PowerState::Running));
        other.spec.node = Some(far.id);
        inv.vms.push(other);
        inv.nodes[2].status.memory_mib = 8192;
        assert_eq!(pick(&vm, &inv), Ok(far.id));
        inv.rules = vec![Resource::new(
            "apart",
            PlacementRuleSpec {
                kind: RuleKind::AntiAffinity,
                vms: vec!["vm".into(), "other".into()],
                ..serde_json::from_value(serde_json::json!({ "kind": "anti-affinity" })).unwrap()
            },
        )];
        let why = pick(&vm, &inv).unwrap_err();
        assert!(why.contains("far: it breaks placement rule apart"), "{why}");
        inv.nodes[2].status.memory_mib = 1;
        inv.rules.clear();
        assert!(pick(&vm, &inv).unwrap_err().contains("is left"));
        // 정해 둔 노드는 바꾸지 않고 까닭을 말한다.
        inv.rules.clear();
        vm.spec.ft.as_mut().unwrap().secondary_node = Some(near.id);
        let why = pick(&vm, &inv).unwrap_err();
        assert!(why.starts_with("node \"near\" cannot hold"), "{why}");
        vm.spec.ft.as_mut().unwrap().secondary_node = Some(a.id);
        assert!(pick(&vm, &inv).is_err());
    }

    #[test]
    fn four_ft_guests_per_node() {
        let (a, b, c) = (
            ft_node("a", 65536, "x"),
            ft_node("b", 65536, "y"),
            ft_node("c", 65536, "y"),
        );
        let vm = ft_vm("vm", &a);
        let mut inv = Inventory {
            nodes: vec![a.clone(), b.clone()],
            vms: vec![vm.clone()],
            ..Default::default()
        };
        // 주와 보조를 함께 센다.
        for i in 0..4 {
            assert_eq!(pick_ft_secondary(&vm, &inv, a.id), Ok(b.id), "{i}");
            let mut v = ft_vm(&format!("v{i}"), if i % 2 == 0 { &b } else { &c });
            v.spec.ft.as_mut().unwrap().secondary_node = Some(if i % 2 == 0 { c.id } else { b.id });
            inv.vms.push(v);
        }
        let why = pick_ft_secondary(&vm, &inv, a.id).unwrap_err().detail;
        assert!(
            why.contains("b: it already runs 4 fault tolerant VMs"),
            "{why}"
        );
        // 꺼진 손님은 세지 않는다.
        inv.vms[1].spec.power = PowerState::Stopped;
        assert_eq!(pick_ft_secondary(&vm, &inv, a.id), Ok(b.id));
        for i in 0..4 {
            inv.vms.push(ft_vm(&format!("w{i}"), &a));
        }
        let why = pick_ft_secondary(&vm, &inv, a.id).unwrap_err().detail;
        assert!(why.contains("node \"a\" already runs 4"), "{why}");
    }

    /// 호스트 예약 없음(`reserved_memory_mib: 0` — 계획 147 앞의 셈을 보는 시험)
    fn node(memory_mib: u64) -> Node {
        let mut n = Resource::new(
            "n",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: Some(orbivisor_types::numa::HostResources {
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
            boot_id: None,
            ovn_pins: Vec::new(),
            os_patches: None,
            san: None,
            ha_profile: None,
            lease_losses: Vec::new(),
            unstable: None,
            crypto: None,
            lockdown: None,
            security: None,
            attestation: None,
            exec_watch: None,
            ca: None,
            confidential: None,
            containers: None,
            shares: None,
            ft: None,
            dhcp: None,
            sdn: None,
            qos: false,
            vhost_net: false,
            topology: None,
            cpu: None,
            online: true,
            cpus: 4,
            memory_mib,
            memory_installed_mib: None,
            memory_kdump_mib: None,
            ceph_key_gen: None,
            hypervisor: "mock".into(),
            bridges: vec![],
            arch: Some(Arch::Aarch64),
            pools: Default::default(),
            ha: None,
            underlay: None,
            firewall: false,
            version: None,
            updates: None,
            features: vec![],
            known_ports: Default::default(),
            cluster_addresses: vec![],
            shutdown: None,
            fence_check: None,
            interfaces: vec![],
            checks: vec![],
            hotplug: None,
            firmware_caps: None,
            backup_stores: Vec::new(),
            file_restore: None,
            hardware: None,
            flows: None,
            power: None,
            gpus: None,
            guest_tools: None,
            qemu_isolation: None,
            started_at: None,
            data_format: None,
            audit: None,
            components: Default::default(),
            wire: None,
            mirrors: Vec::new(),
            bgp: Vec::new(),
            evpn: None,
            usb: Vec::new(),
        };
        n
    }

    /// 노드가 알린 풀 상태
    fn with_pool(mut node: Node, pool: &StoragePool, ready: bool) -> Node {
        let state = PoolState {
            pool_id: pool.id,
            ready,
            ..Default::default()
        };
        node.status.pools.insert(pool.name.clone(), state);
        node
    }

    fn pool(name: &str, shared: bool) -> StoragePool {
        Resource::new(
            name,
            StoragePoolSpec {
                backend: PoolBackend::Dir {
                    path: "/pool".into(),
                },
                nodes: vec![],
                shared,
                backups: false,
                folder: None,
                backup_lock_days: None,
                wipe_on_delete: Default::default(),
            },
        )
    }

    fn volume(name: &str, pool: &str, node: Option<Uuid>) -> Volume {
        let mut v: Volume = Resource::new(
            name,
            VolumeSpec {
                shared: false,
                encryption: None,
                pool: pool.into(),
                size_bytes: 1,
                format: ImageFormat::Qcow2,
                content: Default::default(),
                base: None,
                replica_of: None,
            },
        );
        v.status.node = node;
        v
    }

    fn spec(memory_mib: u32, node: Option<Uuid>, power: PowerState) -> VmSpec {
        VmSpec {
            encryption: None,
            guest_os: None,
            scsi_controller: false,
            hugepages: None,
            numa: None,
            cpu: CpuSpec {
                emulator: None,
                policy: Default::default(),
                thread_policy: None,
                flags: Vec::new(),
                sockets: 1,
                cores: 1,
                model: Default::default(),
                max_vcpus: None,
            },
            memory_mib,
            firmware: Default::default(),
            machine: MachineType::Virt,
            disks: vec![],
            nics: vec![],
            power,
            restart: Default::default(),
            node,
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
        }
    }

    /// GPU 이동 정책: VM의 정책이 먼저, 없으면 클러스터 기본, 그것도 없으면 block
    #[test]
    fn gpu_policy_prefers_the_vm_then_the_cluster_default() {
        use orbivisor_types::gpu::GpuMovePolicy::{Block, Restart, Stop};
        let mut vm = Resource::new("v", spec(1024, None, PowerState::Running));
        assert_eq!(gpu_policy(&vm, None), Block);
        assert_eq!(gpu_policy(&vm, Some(Restart)), Restart);
        vm.spec.gpu_policy = Some(Stop);
        assert_eq!(gpu_policy(&vm, Some(Restart)), Stop);
    }

    #[test]
    fn picks_node_with_most_unassigned_memory() {
        let (a, b) = (node(8192), node(4096));
        let mut inv = Inventory {
            nodes: vec![a.clone(), b.clone()],
            ..Default::default()
        };
        let me = spec(1024, None, PowerState::Running);
        assert_eq!(sched(&me, &inv), Ok(a.id));

        // a에 6 GiB를 쓰는 VM이 돌면 b가 더 비어 있다. 꺼진 VM은 세지 않는다.
        inv.vms.push(Resource::new(
            "big",
            spec(6144, Some(a.id), PowerState::Running),
        ));
        inv.vms.push(Resource::new(
            "off",
            spec(6144, Some(b.id), PowerState::Stopped),
        ));
        assert_eq!(sched(&me, &inv), Ok(b.id));
    }

    /// 메모리 줄이기가 끝나지 않아 도는 메모리가 스펙보다 큰 VM은 도는 메모리로 센다(할당 셈 모두).
    #[test]
    fn running_memory_above_the_spec_counts_as_allocated() {
        let a = node(8192);
        let mut big: Vm = Resource::new("big", spec(2048, Some(a.id), PowerState::Running));
        let (mut hw, _) =
            RunningHardware::at_start(big.id, &big.name, &big.spec, Default::default(), true);
        hw.memory_mib = 1024;
        hw.layout.as_mut().unwrap().plugged_mib = 3072;
        big.status.hardware = Some(hw);
        let inv = Inventory {
            nodes: vec![a.clone()],
            vms: vec![big.clone()],
            ..Default::default()
        };
        assert_eq!(inv.free_memory_mib(&a, Uuid::now_v7()), 8192 - 4096);
        assert_eq!(
            crate::placement::allocated_mib(&a, &inv, &Default::default(), &[]),
            4096
        );

        // 스펙이 더 크면 스펙으로 센다.
        let mut inv = inv;
        inv.vms[0].spec.memory_mib = 6144;
        assert_eq!(inv.free_memory_mib(&a, Uuid::now_v7()), 8192 - 6144);
    }

    #[test]
    fn picks_the_node_with_less_cpu_load_when_memory_is_equal() {
        let (a, b) = (node(8192), node(8192));
        let inv = Inventory {
            nodes: vec![a.clone(), b.clone()],
            ..Default::default()
        };
        let me = Resource::new("me", spec(1024, None, PowerState::Running));
        // 부하를 모르면 id 순이다. id가 큰 노드가 한가하면 그 노드다.
        let (first, second) = (a.id.min(b.id), a.id.max(b.id));
        assert_eq!(schedule(&me, &inv), Ok(first));
        let mut nodes = std::collections::BTreeMap::new();
        for (n, cpu) in [(first, 0.7), (second, 0.2)] {
            let load = crate::score::NodeLoad {
                cpu5: Some(cpu),
                mem_used_mib: Some(1000),
                ..Default::default()
            };
            nodes.insert(n, load);
        }
        let loads = crate::score::Loads::new(nodes);
        let balance = Scorer {
            loads: &loads,
            ..Scorer::default()
        };
        assert_eq!(schedule_with(&me, &inv, &balance), Ok(second));
        // `pack`은 넘치지 않는 한 바쁜 노드에 모은다.
        let pack = Scorer {
            policy: PlacementPolicy::Pack,
            ..balance
        };
        assert_eq!(schedule_with(&me, &inv, &pack), Ok(first));
        // 바쁜 노드가 넘치면(CPU 90%) 덜 바쁜 노드다.
        let mut nodes = loads.nodes.clone();
        nodes.get_mut(&first).unwrap().cpu5 = Some(0.9);
        let loads = crate::score::Loads::new(nodes);
        let pack = Scorer {
            loads: &loads,
            policy: PlacementPolicy::Pack,
        };
        assert_eq!(schedule_with(&me, &inv, &pack), Ok(second));
    }

    fn rule(name: &str, kind: RuleKind, vms: &[&str], nodes: &[&str]) -> PlacementRule {
        Resource::new(
            name,
            PlacementRuleSpec {
                kind,
                vms: vms.iter().map(|v| v.to_string()).collect(),
                vm_tag: None,
                nodes: nodes.iter().map(|n| n.to_string()).collect(),
                node_tag: None,
                weight: None,
                enabled: true,
                ha_may_violate: false,
                node_group: None,
            },
        )
    }

    #[test]
    fn hard_rules_steer_the_choice_and_name_the_rules_when_no_node_is_left() {
        let mut big = node(8192);
        big.name = "big".into();
        let mut small = node(4096);
        small.name = "small".into();
        let mut inv = Inventory {
            nodes: vec![big.clone(), small.clone()],
            ..Default::default()
        };
        let me: Vm = Resource::new("me", spec(512, None, PowerState::Running));
        assert_eq!(schedule(&me, &inv), Ok(big.id));

        // anti-affinity 상대가 big에서 돌면 메모리가 적어도 small로 간다.
        inv.vms.push(Resource::new(
            "peer",
            spec(512, Some(big.id), PowerState::Running),
        ));
        inv.rules = vec![rule("apart", RuleKind::AntiAffinity, &["me", "peer"], &[])];
        assert_eq!(schedule(&me, &inv), Ok(small.id));
        // small도 막히면 두 노드에서 어긴 규칙의 이름이다.
        inv.rules.push(rule(
            "not-small",
            RuleKind::NodeAntiAffinity,
            &["me"],
            &["small"],
        ));
        assert_eq!(
            schedule(&me, &inv),
            Err(ScheduleError::PlacementRule(vec![
                "apart".into(),
                "not-small".into()
            ]))
        );
        assert_eq!(
            schedule(&me, &inv).unwrap_err().to_string(),
            "placement rules leave no node for this VM: apart, not-small"
        );
        // 노드 조건이 먼저다: 조건에 맞는 노드가 없으면 규칙과 상관없이 NoNode.
        let mut offline = inv.nodes.clone();
        offline.iter_mut().for_each(|n| n.status.online = false);
        let dark = Inventory {
            nodes: offline,
            vms: inv.vms.clone(),
            rules: inv.rules.clone(),
            ..Default::default()
        };
        assert_eq!(schedule(&me, &dark), Err(NoNode));
        // 조건에 맞지 않는 노드의 규칙 위반은 이유에 넣지 않는다.
        inv.nodes[1].status.online = false;
        assert_eq!(
            schedule(&me, &inv),
            Err(ScheduleError::PlacementRule(vec!["apart".into()]))
        );

        // soft 규칙은 벌점이라 어길 수밖에 없으면 어기고 고른다.
        inv.nodes[1].status.online = true;
        inv.rules = vec![
            rule(
                "avoid-big",
                RuleKind::SoftNodeAntiAffinity,
                &["me"],
                &["big"],
            ),
            rule(
                "avoid-small",
                RuleKind::SoftNodeAntiAffinity,
                &["me"],
                &["small"],
            ),
        ];
        inv.rules[0].spec.weight = Some(10);
        inv.rules[1].spec.weight = Some(20);
        assert_eq!(schedule(&me, &inv), Ok(big.id));
        inv.rules[0].spec.weight = Some(30);
        assert_eq!(schedule(&me, &inv), Ok(small.id));
    }

    #[test]
    fn skips_offline_maintenance_and_unreachable_pools() {
        let mut offline = node(64000);
        offline.status.online = false;
        let mut maint = node(64000);
        maint.spec.maintenance = true;
        let near = node(1024);
        let pool = Resource::new(
            "local",
            StoragePoolSpec {
                backend: PoolBackend::Dir {
                    path: "/pool".into(),
                },
                nodes: vec![near.id],
                shared: false,
                backups: false,
                folder: None,
                backup_lock_days: None,
                wipe_on_delete: Default::default(),
            },
        );
        let far = with_pool(node(32000), &pool, true);
        let near = with_pool(near, &pool, true);
        let volume = Resource::new(
            "root",
            VolumeSpec {
                shared: false,
                encryption: None,
                pool: "local".into(),
                size_bytes: 1,
                format: ImageFormat::Qcow2,
                content: Default::default(),
                base: None,
                replica_of: None,
            },
        );
        let inv = Inventory {
            nodes: vec![offline, maint, far, near.clone()],
            vms: vec![],
            volumes: vec![volume],
            pools: vec![pool],
            networks: vec![],
            rules: vec![],
            groups: vec![],
            ..Inventory::default()
        };
        let mut me = spec(512, None, PowerState::Running);
        me.disks.push(DiskSpec {
            shared: false,
            read_only: false,
            serial: None,
            wwn: None,
            volume: "root".into(),
            bus: DiskBus::VirtioBlk,
            boot_order: Some(1),
        });
        assert_eq!(sched(&me, &inv), Ok(near.id));

        let empty = Inventory::default();
        assert_eq!(sched(&me, &empty), Err(NoNode));
    }

    #[test]
    fn never_places_a_template() {
        let n = node(64000);
        let inv = Inventory {
            nodes: vec![n.clone()],
            ..Default::default()
        };
        let mut me = spec(512, None, PowerState::Running);
        assert_eq!(sched(&me, &inv), Ok(n.id));
        me.template = true;
        assert_eq!(sched(&me, &inv), Err(NoNode));
        assert_eq!(
            node_fits(&me, &inv, &n),
            Err("the VM is a template and is never started".into())
        );
    }

    #[test]
    fn skips_witness_nodes() {
        // 위트니스는 메모리가 많고 다른 조건을 갖춰도 VM을 돌리지 않는다.
        let mut witness = node(64000);
        witness.spec.witness = true;
        let small = node(1024);
        let mut inv = Inventory {
            nodes: vec![witness, small.clone()],
            ..Default::default()
        };
        let me = spec(512, None, PowerState::Running);
        assert_eq!(sched(&me, &inv), Ok(small.id));
        inv.nodes.pop();
        assert_eq!(sched(&me, &inv), Err(NoNode));
    }

    #[test]
    fn ha_vms_go_only_to_ha_capable_nodes() {
        // 메모리가 가장 많은 노드도 펜싱이 꺼져 있으면 HA VM을 받지 않는다.
        let off = node(64000);
        let mut fenced = node(1024);
        fenced.status.ha = Some(NodeHa {
            fencing: Fencing::Process,
            recover_after_secs: 7,
            fence_after_secs: None,
        });
        let mut inv = Inventory {
            nodes: vec![off.clone(), fenced.clone()],
            ..Default::default()
        };
        let mut me = spec(512, None, PowerState::Running);
        assert_eq!(sched(&me, &inv), Ok(off.id));
        me.ha = Some(VmHa::default());
        assert_eq!(sched(&me, &inv), Ok(fenced.id));
        assert_eq!(
            node_fits(&me, &inv, &off),
            Err("node \"n\" does not support HA (fencing is off)".into())
        );
        inv.nodes.pop();
        assert_eq!(sched(&me, &inv), Err(NoNode));
    }

    fn ha_node(memory_mib: u64) -> Node {
        let mut n = node(memory_mib);
        n.status.ha = Some(NodeHa {
            fencing: Fencing::Process,
            recover_after_secs: 12,
            fence_after_secs: Some(10),
        });
        n
    }

    fn placed(memory_mib: u32, node: &Node, ha: bool) -> Vm {
        let mut s = spec(memory_mib, Some(node.id), PowerState::Running);
        s.ha = ha.then(VmHa::default);
        Resource::new("other", s)
    }

    fn reserve(r: Option<HaReserve>) -> SettingsSpec {
        SettingsSpec {
            ha_reserve: r,
            ..SettingsSpec::default()
        }
    }

    #[test]
    fn ha_capacity_passes_without_a_reservation_or_for_non_ha_vms() {
        let a = ha_node(1000);
        let inv = Inventory {
            nodes: vec![a.clone()],
            vms: vec![placed(1000, &a, false)],
            ..Default::default()
        };
        let mut me: Vm = Resource::new("me", spec(4000, None, PowerState::Running));
        me.spec.ha = Some(VmHa::default());
        assert_eq!(ha_capacity(&inv, &reserve(None), &me), Ok(()));
        // HA가 아니거나 `stopped`·`ignored` 정책이면 예약을 보지 않는다.
        let nodes = reserve(Some(HaReserve::Nodes(1)));
        assert!(ha_capacity(&inv, &nodes, &me).is_err());
        for ha in [
            None,
            Some(VmHa {
                state: HaState::Stopped,
                ..Default::default()
            }),
            Some(VmHa {
                state: HaState::Ignored,
                ..Default::default()
            }),
        ] {
            me.spec.ha = ha;
            assert_eq!(ha_capacity(&inv, &nodes, &me), Ok(()));
        }
    }

    #[test]
    fn ha_capacity_reserves_the_largest_nodes_or_a_percentage() {
        let a = ha_node(4000);
        let b = ha_node(2000);
        let c = ha_node(2000);
        // HA 아닌 VM도 자리를 차지한다.
        let inv = Inventory {
            nodes: vec![a.clone(), b.clone(), c.clone()],
            vms: vec![placed(1000, &b, false), placed(1000, &c, true)],
            ..Default::default()
        };
        let mut me: Vm = Resource::new("me", spec(2000, None, PowerState::Running));
        me.spec.ha = Some(VmHa::default());
        // 8000 - 가장 큰 4000 = 4000: 2000 + 2000이 들어간다.
        let one = reserve(Some(HaReserve::Nodes(1)));
        assert_eq!(ha_capacity(&inv, &one, &me), Ok(()));
        me.spec.memory_mib = 2001;
        assert_eq!(
            ha_capacity(&inv, &one, &me),
            Err(HaCapacity {
                group: None,
                capacity_mib: 8000,
                reserve_mib: 4000,
                used_mib: 2000,
                need_mib: 2001,
            })
        );
        // 두 대: 4000 + 2000을 비운다.
        me.spec.memory_mib = 1;
        let two = reserve(Some(HaReserve::Nodes(2)));
        assert_eq!(ha_capacity(&inv, &two, &me).unwrap_err().reserve_mib, 6000);
        // 노드보다 많이 예약하면 아무것도 켜지 않는다.
        let many = reserve(Some(HaReserve::Nodes(8)));
        assert_eq!(ha_capacity(&inv, &many, &me).unwrap_err().reserve_mib, 8000);
        // 25% = 2000: 8000 - 2000 - 2000 = 4000까지
        let quarter = reserve(Some(HaReserve::Percent(25)));
        me.spec.memory_mib = 4000;
        assert_eq!(ha_capacity(&inv, &quarter, &me), Ok(()));
        me.spec.memory_mib = 4001;
        assert_eq!(
            ha_capacity(&inv, &quarter, &me).unwrap_err().reserve_mib,
            2000
        );
        // 이 VM이 이미 자리를 잡고 있어도 한 번만 센다.
        let mut inv = inv;
        me.spec.memory_mib = 2000;
        me.spec.node = Some(a.id);
        inv.vms.push(me.clone());
        assert_eq!(ha_capacity(&inv, &one, &me), Ok(()));
    }

    #[test]
    fn ha_capacity_counts_only_usable_ha_nodes() {
        let a = ha_node(4000);
        let mut maintenance = ha_node(4000);
        maintenance.spec.maintenance = true;
        let mut offline = ha_node(4000);
        offline.status.online = false;
        let mut witness = ha_node(4000);
        witness.spec.witness = true;
        let mut shutting = ha_node(4000);
        shutting.status.shutdown = Some(NodeShutdown {
            action: ShutdownAction::Failover,
            maintenance: false,
            at: 1,
        });
        let plain = node(64000);
        let inv = Inventory {
            nodes: vec![
                a.clone(),
                maintenance.clone(),
                offline.clone(),
                witness,
                shutting,
                plain.clone(),
            ],
            // 쓸 수 없는 노드에 놓인 VM은 `used`에 들지 않는다. 꺼진 VM도 세지 않는다.
            vms: vec![
                placed(3000, &maintenance, false),
                placed(3000, &plain, false),
                Resource::new("off", spec(3000, Some(a.id), PowerState::Stopped)),
                placed(1000, &a, false),
            ],
            ..Default::default()
        };
        let mut me: Vm = Resource::new("me", spec(1000, None, PowerState::Running));
        me.spec.ha = Some(VmHa::default());
        let half = reserve(Some(HaReserve::Percent(50)));
        assert_eq!(ha_capacity(&inv, &half, &me), Ok(()));
        me.spec.memory_mib = 1001;
        assert_eq!(
            ha_capacity(&inv, &half, &me),
            Err(HaCapacity {
                group: None,
                capacity_mib: 4000,
                reserve_mib: 2000,
                used_mib: 1000,
                need_mib: 1001,
            })
        );
    }

    /// 유지보수(비우기)·종료 중인 노드의 켜진 `started` HA VM은 곧 대상 노드로 오므로 `used`에 센다. 그 노드는
    /// `capacity`에 들지 않고, 그 노드의 HA 아닌 VM·`stopped` 정책 VM·꺼진 VM, 얼리는 노드와 오프라인 노드의 VM은
    /// 세지 않는다.
    #[test]
    fn ha_capacity_counts_ha_vms_leaving_maintenance_or_shutting_down_nodes() {
        let a = ha_node(8000);
        let mut maintenance = ha_node(4000);
        maintenance.spec.maintenance = true;
        let mut shutting = ha_node(4000);
        shutting.status.shutdown = Some(NodeShutdown {
            action: ShutdownAction::Migrate,
            maintenance: true,
            at: 1,
        });
        let mut offline = ha_node(4000);
        offline.status.online = false;
        let mut freezing = ha_node(4000);
        freezing.status.shutdown = Some(NodeShutdown {
            action: ShutdownAction::Freeze,
            maintenance: false,
            at: 1,
        });
        let mut parked = placed(500, &maintenance, true);
        parked.spec.ha = Some(VmHa {
            state: HaState::Stopped,
            ..Default::default()
        });
        let inv = Inventory {
            nodes: vec![
                a.clone(),
                maintenance.clone(),
                shutting.clone(),
                offline.clone(),
                freezing.clone(),
            ],
            vms: vec![
                placed(1000, &maintenance, true),
                placed(2000, &shutting, true),
                placed(3000, &maintenance, false),
                parked,
                Resource::new("off", {
                    let mut s = spec(3000, Some(shutting.id), PowerState::Stopped);
                    s.ha = Some(VmHa::default());
                    s
                }),
                placed(3000, &offline, true),
                placed(3000, &freezing, true),
            ],
            ..Default::default()
        };
        let mut me: Vm = Resource::new("me", spec(1000, None, PowerState::Running));
        me.spec.ha = Some(VmHa::default());
        // 8000 - 25% 2000 - 옮겨 올 1000 + 2000 = 3000이 남는다.
        let quarter = reserve(Some(HaReserve::Percent(25)));
        assert_eq!(ha_capacity(&inv, &quarter, &me), Ok(()));
        me.spec.memory_mib = 3001;
        assert_eq!(
            ha_capacity(&inv, &quarter, &me),
            Err(HaCapacity {
                group: None,
                capacity_mib: 8000,
                reserve_mib: 2000,
                used_mib: 3000,
                need_mib: 3001,
            })
        );
    }

    /// 마이그레이션 중인 VM은 원본 노드(`spec.node`)에서 한 번만 센다.
    #[test]
    fn ha_capacity_counts_a_migrating_vm_once() {
        let a = ha_node(4000);
        let b = ha_node(4000);
        let mut moving = placed(2000, &a, true);
        moving.status.migration = Some(orbivisor_types::vm::MigrationStatus {
            node: b.id,
            task: Uuid::nil(),
            disks: vec![],
        });
        let inv = Inventory {
            nodes: vec![a.clone(), b.clone()],
            vms: vec![moving],
            ..Default::default()
        };
        let mut me: Vm = Resource::new("me", spec(2000, None, PowerState::Running));
        me.spec.ha = Some(VmHa::default());
        // 8000 - 4000 예약 - 2000 = 2000이 남는다.
        let one = reserve(Some(HaReserve::Nodes(1)));
        assert_eq!(ha_capacity(&inv, &one, &me), Ok(()));
        me.spec.memory_mib = 2001;
        assert_eq!(ha_capacity(&inv, &one, &me).unwrap_err().used_mib, 2000);
    }

    #[test]
    fn vms_with_plain_nic_rate_limits_go_only_to_nodes_with_tc() {
        // 계획 67 §8.2: 단순 NIC 속도 제한은 `NodeStatus.qos`(tc)가 있는 노드만
        let bare = node(64000);
        let mut shaped = node(1024);
        shaped.status.qos = true;
        let mut inv = Inventory {
            nodes: vec![bare.clone(), shaped.clone()],
            networks: vec![Resource::new(
                "lan",
                serde_json::from_value(serde_json::json!({ "bridge": "vmbr0" })).unwrap(),
            )],
            ..Default::default()
        };
        for n in &mut inv.nodes {
            n.status.bridges = vec![BridgeInfo {
                name: "vmbr0".into(),
                vlan_filtering: false,
            }];
        }
        let mut me = spec(512, None, PowerState::Running);
        me.nics = vec![
            serde_json::from_value(serde_json::json!({
                "network": "lan", "model": "virtio", "qos": { "dscp": 10 }
            }))
            .unwrap(),
        ];
        // DSCP만은 tc가 할 일이 없다(단순 NIC의 DSCP는 API가 막는다).
        assert_eq!(sched(&me, &inv), Ok(bare.id));
        me.nics[0].qos = Some(orbivisor_types::qos::NicQos {
            out_mbps: Some(100),
            ..Default::default()
        });
        assert_eq!(sched(&me, &inv), Ok(shaped.id));
        assert_eq!(
            node_fits(&me, &inv, &inv.nodes[0]),
            Err("node \"n\" cannot rate-limit NICs (tc) for the VM's QoS".into())
        );
    }

    #[test]
    fn vms_with_security_groups_go_only_to_nodes_with_a_firewall() {
        // 메모리가 가장 많은 노드도 방화벽이 없으면 보안 그룹 NIC가 있는 VM을 받지 않는다.
        let bare = node(64000);
        let mut guarded = node(1024);
        guarded.status.firewall = true;
        let mut inv = Inventory {
            nodes: vec![bare.clone(), guarded.clone()],
            networks: vec![Resource::new(
                "lan",
                NetworkSpec {
                    sdn: None,
                    subnets: Vec::new(),
                    bridge: Some("vmbr0".into()),
                    vlan: None,
                    vxlan: None,
                    mtu: None,
                    folder: None,
                },
            )],
            ..Default::default()
        };
        for n in &mut inv.nodes {
            n.status.bridges = vec![BridgeInfo {
                name: "vmbr0".into(),
                vlan_filtering: false,
            }];
        }
        let mut me = spec(512, None, PowerState::Running);
        me.nics = vec![NicSpec {
            ips: Vec::new(),
            allowed_addresses: Vec::new(),
            qos: None,
            network: "lan".into(),
            model: NicModel::Virtio,
            queues: None,
            mac: None,
            security_groups: Vec::new(),
            ip_transition: None,
        }];
        assert_eq!(sched(&me, &inv), Ok(bare.id));
        me.nics[0].security_groups = vec!["web".into()];
        assert_eq!(sched(&me, &inv), Ok(guarded.id));
        assert_eq!(
            node_fits(&me, &inv, &inv.nodes[0]),
            Err(
                "node \"n\" does not have a firewall (nftables) for the VM's security groups"
                    .into()
            )
        );
        inv.nodes.pop();
        assert_eq!(sched(&me, &inv), Err(NoNode));
    }

    /// 공유 폴더는 virtiofsd와 그 풀이 모두 준비된 노드에서만 쓴다. 도는 VM은 스펙에서 뗀 것도 꺼질 때까지 쓴다.
    #[test]
    fn shared_folders_need_a_node_that_can_serve_them() {
        let nas = pool("nas", true);
        let ready = |mut n: Node, reason: Option<&str>| {
            n.status.shares = Some(orbivisor_types::share::NodeShares {
                ready: reason.is_none(),
                reason: reason.map(Into::into),
            });
            n
        };
        let old = ready(with_pool(node(64000), &nas, true), Some("too old"));
        let no_pool = ready(with_pool(node(32000), &nas, false), None);
        let good = ready(with_pool(node(1024), &nas, true), None);
        let docs: SharedFolder = Resource::new(
            "docs",
            serde_json::from_value(serde_json::json!({ "pool": "nas" })).unwrap(),
        );
        let used = vec![
            serde_json::from_value(serde_json::json!({ "share": "docs", "tag": "docs" })).unwrap(),
        ];
        let mut me = Resource::new("me", spec(512, None, PowerState::Running));
        let mut inv = Inventory {
            nodes: vec![old.clone(), no_pool.clone(), good.clone()],
            pools: vec![nas],
            shares: vec![docs],
            ..Default::default()
        };
        assert_eq!(sched(&me.spec, &inv), Ok(old.id));
        me.spec.shares = used;
        assert_eq!(sched(&me.spec, &inv), Ok(good.id));
        let why = |inv: &Inventory, n: &Node, vm: &Vm| no_shares(&vm.spec, inv, n, vm.id);
        assert!(why(&inv, &old, &me).unwrap().contains("too old"));
        assert!(why(&inv, &no_pool, &me).is_some());

        let mut hw = RunningHardware::legacy(&me.spec);
        hw.shares = std::mem::take(&mut me.spec.shares);
        me.status.hardware = Some(hw);
        inv.vms = vec![me.clone()];
        assert!(why(&inv, &old, &me).is_some());
        assert!(why(&inv, &no_pool, &me).is_some());
        assert_eq!(why(&inv, &good, &me), None);
    }

    #[test]
    fn local_volumes_stay_on_their_node_and_shared_pools_need_a_ready_node() {
        let big = node(64000);
        let mid = node(32000);
        let small = node(1024);
        let mut me = spec(512, None, PowerState::Running);
        me.disks.push(DiskSpec {
            shared: false,
            read_only: false,
            serial: None,
            wwn: None,
            volume: "root".into(),
            bus: DiskBus::VirtioBlk,
            boot_order: Some(1),
        });
        let inv = |pool: StoragePool, volume: Volume, ready: [bool; 3]| Inventory {
            nodes: [&big, &mid, &small]
                .into_iter()
                .zip(ready)
                .map(|(n, r)| with_pool(n.clone(), &pool, r))
                .collect(),
            volumes: vec![volume],
            pools: vec![pool],
            ..Default::default()
        };

        // 공유가 아닌 풀은 모든 노드가 쓸 수 있어도 볼륨 파일이 있는 노드로 간다.
        let local = inv(
            pool("local", false),
            volume("root", "local", Some(small.id)),
            [true; 3],
        );
        assert_eq!(sched(&me, &local), Ok(small.id));
        // 그 노드에서 풀이 준비되지 않았으면 갈 곳이 없다.
        let local = inv(
            pool("local", false),
            volume("root", "local", Some(small.id)),
            [true, true, false],
        );
        assert_eq!(sched(&me, &local), Err(NoNode));

        // 공유 풀은 준비된 노드 가운데 메모리가 가장 많은 노드로 간다.
        let shared = inv(
            pool("nas", true),
            volume("root", "nas", Some(small.id)),
            [false, true, true],
        );
        assert_eq!(sched(&me, &shared), Ok(mid.id));
        // RBD 풀은 `shared` 값과 상관없이 공유다. 볼륨을 만든 노드에 묶이지 않는다.
        let mut ceph = pool("ceph", false);
        ceph.spec.backend = PoolBackend::Rbd {
            pool: "rbd".into(),
            namespace: None,
            user: None,
            conf: None,
        };
        let rbd = inv(
            ceph,
            volume("root", "ceph", Some(small.id)),
            [false, true, true],
        );
        assert_eq!(sched(&me, &rbd), Ok(mid.id));
        // 상태를 알리지 않은 노드(옛 노드, 첫 새로 고침 전)는 NFS 풀에는 후보가 아니고, 디렉터리
        // 풀에는 후보다.
        let mut nfs = pool("nas", true);
        nfs.spec.backend = PoolBackend::Nfs {
            server: "nas".into(),
            export: "/srv/vm".into(),
            options: None,
        };
        let mut unknown = inv(nfs, volume("root", "nas", None), [true; 3]);
        for n in &mut unknown.nodes {
            n.status.pools.clear();
        }
        assert_eq!(sched(&me, &unknown), Err(NoNode));
        unknown.pools[0] = pool("nas", true);
        assert_eq!(sched(&me, &unknown), Ok(big.id));
    }

    /// 노드 로컬 풀의 볼륨인데 어느 노드에 있는지 모르면(`status.node` 없음) 아무 노드에서나 켜지 않는다. 풀이 한
    /// 노드에만 있으면 그 노드다.
    #[test]
    fn local_volumes_on_unknown_nodes_are_reached_only_where_the_pool_is() {
        let (a, b) = (node(4096), node(4096));
        let mut me = spec(512, None, PowerState::Running);
        me.disks.push(DiskSpec {
            shared: false,
            read_only: false,
            serial: None,
            wwn: None,
            volume: "root".into(),
            bus: DiskBus::VirtioBlk,
            boot_order: None,
        });
        let mut inv = Inventory {
            nodes: vec![a.clone(), b.clone()],
            volumes: vec![volume("root", "local", None)],
            pools: vec![pool("local", false)],
            ..Default::default()
        };
        assert!(node_fits(&me, &inv, &a).is_err());
        assert!(node_fits(&me, &inv, &b).is_err());
        inv.pools[0].spec.nodes = vec![b.id];
        assert!(node_fits(&me, &inv, &a).is_err());
        assert_eq!(node_fits(&me, &inv, &b), Ok(()));
    }

    /// 계획 91-2: 공유 LVM의 qcow2 디스크는 `lvm-shared-qcow2`를 알리는 노드에만 놓는다(옛 노드는 그 디스크를 열지
    /// 못한다). raw 디스크는 어느 노드든 된다. 옮기는 디스크의 형식은 대상 풀이 담으면 그대로다(모두 앎일 때).
    #[test]
    fn shared_lvm_qcow2_disks_skip_nodes_without_the_feature() {
        let (a, mut b) = (node(4096), node(4096));
        b.status.features = vec![orbivisor_types::node::LVM_SHARED_QCOW2.into()];
        let mut san = pool("san", true);
        san.spec.backend = PoolBackend::LvmShared {
            vg: "san".into(),
            iscsi: None,
            nvme: None,
        };
        let mut me = spec(512, None, PowerState::Running);
        me.disks.push(DiskSpec {
            shared: false,
            read_only: false,
            serial: None,
            wwn: None,
            volume: "root".into(),
            bus: DiskBus::VirtioBlk,
            boot_order: None,
        });
        let mut root = volume("root", "san", None);
        root.spec.format = ImageFormat::Qcow2;
        let mut inv = Inventory {
            nodes: vec![
                with_pool(a.clone(), &san, true),
                with_pool(b.clone(), &san, true),
            ],
            volumes: vec![root],
            pools: vec![san.clone()],
            ..Default::default()
        };
        assert!(!inv.lvm_shared_qcow2());
        assert_eq!(
            node_fits(&me, &inv, &inv.nodes[0]),
            Err("node \"n\" cannot use the storage pools of the VM's disks".into())
        );
        assert_eq!(node_fits(&me, &inv, &inv.nodes[1]), Ok(()));
        inv.volumes[0].spec.format = ImageFormat::Raw;
        assert_eq!(node_fits(&me, &inv, &inv.nodes[0]), Ok(()));

        // 노드 로컬 qcow2 디스크를 공유 LVM으로 옮기면: 모두 알면 qcow2 그대로, 아니면 raw.
        me.disks[0].volume = "data".into();
        let data = volume("data", "local", Some(a.id));
        inv.volumes = vec![data.clone()];
        inv.pools.push(pool("local", false));
        let moved = |inv: &Inventory| disk_moves(&me, inv, Some(&san))[0].format;
        assert_eq!(moved(&inv), ImageFormat::Raw);
        inv.nodes[0]
            .status
            .features
            .push(orbivisor_types::node::LVM_SHARED_QCOW2.into());
        assert!(inv.lvm_shared_qcow2());
        assert_eq!(moved(&inv), ImageFormat::Qcow2);
    }

    /// CD-ROM의 ISO도 디스크처럼 본다: 노드 로컬 풀의 ISO는 그 노드에서만, 공유 풀의 ISO는 어디서나. 빈 드라이브는
    /// 노드를 묶지 않는다.
    #[test]
    fn local_isos_keep_the_vm_on_their_node() {
        let (a, b) = (node(64000), node(1024));
        let mut me = spec(512, None, PowerState::Running);
        me.cdroms = vec![
            CdromSpec {
                iso: Some("installer".into()),
                boot_order: None,
            },
            CdromSpec::default(),
        ];
        let local = pool("local", false);
        let nas = pool("nas", true);
        let mut inv = Inventory {
            nodes: [&a, &b]
                .into_iter()
                .map(|n| with_pool(with_pool(n.clone(), &local, true), &nas, true))
                .collect(),
            volumes: vec![volume("installer", "local", Some(b.id))],
            pools: vec![local, nas],
            ..Default::default()
        };
        assert_eq!(sched(&me, &inv), Ok(b.id));
        assert_eq!(
            node_fits(&me, &inv, &inv.nodes[0]),
            Err("node \"n\" cannot use the storage pools of the VM's disks".into())
        );
        inv.volumes[0].spec.pool = "nas".into();
        assert_eq!(sched(&me, &inv), Ok(a.id));
        me.cdroms[0].iso = None;
        inv.volumes[0].spec.pool = "local".into();
        assert_eq!(sched(&me, &inv), Ok(a.id));
    }

    #[test]
    fn disk_moves_copy_only_local_disks_to_the_same_or_given_pool() {
        let node1 = node(4096);
        let mut me = spec(512, Some(node1.id), PowerState::Running);
        for name in ["root", "data", "shared"] {
            me.disks.push(DiskSpec {
                shared: false,
                read_only: false,
                serial: None,
                wwn: None,
                volume: name.into(),
                bus: DiskBus::VirtioBlk,
                boot_order: None,
            });
        }
        let mut raw = volume("data", "local", Some(node1.id));
        raw.spec.format = ImageFormat::Raw;
        let root = volume("root", "local", Some(node1.id));
        let mut thin = pool("thin", false);
        thin.spec.backend = PoolBackend::LvmThin {
            vg: "vg0".into(),
            thinpool: "tp".into(),
        };
        let inv = Inventory {
            nodes: vec![node1],
            volumes: vec![root.clone(), raw.clone(), volume("shared", "nas", None)],
            pools: vec![pool("local", false), pool("nas", true), thin.clone()],
            ..Default::default()
        };
        let mv = |v: &Volume, pool: &str, format| DiskMove {
            volume: v.id,
            pool: pool.into(),
            format,
            existing: false,
        };
        // 공유 풀의 디스크는 옮기지 않는다. 풀을 주지 않으면 같은 이름의 풀, 같은 형식이다.
        assert_eq!(
            disk_moves(&me, &inv, None),
            [
                mv(&root, "local", ImageFormat::Qcow2),
                mv(&raw, "local", ImageFormat::Raw)
            ]
        );
        // 블록 풀은 raw만 담는다. 바뀌는 것은 qcow2 → raw뿐이다(파일 풀의 raw는 raw 그대로).
        assert_eq!(
            disk_moves(&me, &inv, Some(&thin)),
            [
                mv(&root, "thin", ImageFormat::Raw),
                mv(&raw, "thin", ImageFormat::Raw)
            ]
        );
        let nas = pool("nas", true);
        assert_eq!(
            disk_moves(&me, &inv, Some(&nas)),
            [
                mv(&root, "nas", ImageFormat::Qcow2),
                mv(&raw, "nas", ImageFormat::Raw)
            ]
        );
        // 로컬 디스크가 없으면 계획이 비고, 풀을 줘도 그렇다.
        me.disks.clear();
        assert_eq!(disk_moves(&me, &inv, Some(&nas)), []);
    }

    /// TPM·Secure Boot VM은 그 능력을 알린 노드에만 놓는다(옛 노드는 능력이 없는 것으로 본다).
    #[test]
    fn tpm_and_secure_boot_vms_need_the_node_capabilities() {
        use orbivisor_types::node::FirmwareCaps;
        let mut n = node(4096);
        n.name = "a".into();
        let inv = Inventory::default();
        let mut me = spec(512, None, PowerState::Running);
        me.firmware = orbivisor_types::vm::Firmware::Uefi;
        assert_eq!(node_fits(&me, &inv, &n), Ok(()));
        me.tpm = true;
        assert_eq!(
            node_fits(&me, &inv, &n),
            Err("node \"a\" has no swtpm for the VM's TPM (install swtpm and swtpm-tools)".into())
        );
        n.status.firmware_caps = Some(FirmwareCaps {
            tpm: true,
            secure_boot: false,
        });
        assert_eq!(node_fits(&me, &inv, &n), Ok(()));
        me.secure_boot = true;
        assert!(
            node_fits(&me, &inv, &n)
                .unwrap_err()
                .contains("has no Secure Boot firmware"),
        );
        n.status.firmware_caps = Some(FirmwareCaps {
            tpm: true,
            secure_boot: true,
        });
        assert_eq!(node_fits(&me, &inv, &n), Ok(()));
    }

    #[test]
    fn node_fits_with_moves_checks_the_target_pool_instead_of_the_volume_node() {
        let mut source = node(4096);
        source.name = "node1".into();
        let mut target = node(4096);
        target.name = "node2".into();
        let mut me = spec(512, Some(source.id), PowerState::Running);
        me.disks.push(DiskSpec {
            shared: false,
            read_only: false,
            serial: None,
            wwn: None,
            volume: "root".into(),
            bus: DiskBus::VirtioBlk,
            boot_order: Some(1),
        });
        let local = pool("local", false);
        let mut fast = pool("fast", false);
        fast.spec.nodes = vec![source.id];
        let root = volume("root", "local", Some(source.id));
        let mut inv = Inventory {
            nodes: vec![source.clone(), target.clone()],
            volumes: vec![root.clone()],
            pools: vec![local, fast],
            ..Default::default()
        };
        // 옮기지 않으면 로컬 볼륨은 그 파일이 있는 노드에서만 쓸 수 있다.
        assert_eq!(
            node_fits(&me, &inv, &target),
            Err("node \"node2\" cannot use the storage pools of the VM's disks".into())
        );
        let moves = disk_moves(&me, &inv, None);
        assert_eq!(node_fits_with(&me, &inv, &target, &moves), Ok(()));
        // 대상 풀을 그 노드에서 쓸 수 없으면 그 풀과 디스크를 알린다.
        inv.nodes[1] = with_pool(target.clone(), &inv.pools[0], false);
        assert_eq!(
            node_fits_with(&me, &inv, &inv.nodes[1], &moves),
            Err("node \"node2\" cannot use storage pool \"local\" for disk \"root\"".into())
        );
        let fast = inv.pools[1].clone();
        let moves = disk_moves(&me, &inv, Some(&fast));
        assert_eq!(
            node_fits_with(&me, &inv, &target, &moves),
            Err("node \"node2\" cannot use storage pool \"fast\" for disk \"root\"".into())
        );
        inv.pools[1].spec.nodes.clear();
        let moves = disk_moves(&me, &inv, Some(&inv.pools[1]));
        assert_eq!(node_fits_with(&me, &inv, &target, &moves), Ok(()));
    }

    /// 복제 대상으로 옮기면(계획 55) 로컬 디스크는 그 대상 풀의 복제본으로의 이동(`existing`)이고, 다른 풀을 주면 거절한다.
    /// 복제 대상이 아니면 [`disk_moves`]와 같다.
    #[test]
    fn migration_moves_use_the_replica_of_a_replication_target() {
        let mut source = node(4096);
        source.name = "node1".into();
        let mut target = node(4096);
        target.name = "node2".into();
        let other = node(4096);
        let mut me = spec(512, Some(source.id), PowerState::Running);
        me.disks.push(DiskSpec {
            shared: false,
            read_only: false,
            serial: None,
            wwn: None,
            volume: "root".into(),
            bus: DiskBus::VirtioBlk,
            boot_order: Some(1),
        });
        me.replication = vec![orbivisor_types::replication::ReplicationTarget {
            node: target.id,
            schedule: "*/15".into(),
            pool: Some("b".into()),
        }];
        let vm: Vm = Resource::new("web", me.clone());
        let root = volume("root", "a", Some(source.id));
        let inv = Inventory {
            nodes: vec![source, target.clone(), other.clone()],
            volumes: vec![root.clone()],
            pools: vec![pool("a", false), pool("b", false), pool("c", false)],
            ..Default::default()
        };
        let mv = |pool: &str, existing| DiskMove {
            volume: root.id,
            pool: pool.into(),
            format: ImageFormat::Qcow2,
            existing,
        };
        assert_eq!(
            migration_moves(&vm, &inv, target.id, None),
            Ok(vec![mv("b", true)])
        );
        assert_eq!(
            migration_moves(&vm, &inv, target.id, Some(&inv.pools[1])),
            Ok(vec![mv("b", true)])
        );
        assert_eq!(
            migration_moves(&vm, &inv, target.id, Some(&inv.pools[2])),
            Err("node \"node2\" holds the replica of VM \"web\" in pool \"b\"; migrate without --pool or remove the node from the replication targets".into())
        );
        // 복제 대상이 아닌 노드는 계획 42 그대로(같은 이름의 풀 또는 준 풀에 새로 만든다).
        assert_eq!(
            migration_moves(&vm, &inv, other.id, None),
            Ok(vec![mv("a", false)])
        );
        assert_eq!(
            migration_moves(&vm, &inv, other.id, Some(&inv.pools[2])),
            Ok(vec![mv("c", false)])
        );
        // 풀을 두지 않은 대상은 디스크마다 같은 이름의 풀이다.
        let mut same = vm.clone();
        same.spec.replication[0].pool = None;
        assert_eq!(
            migration_moves(&same, &inv, target.id, Some(&inv.pools[0])),
            Ok(vec![mv("a", true)])
        );
    }

    #[test]
    fn needs_the_bridges_of_its_networks() {
        let bridge = |name: &str, vlan_filtering| BridgeInfo {
            name: name.into(),
            vlan_filtering,
        };
        let mut none = node(64000);
        none.status.bridges = vec![bridge("vmbr1", true)];
        let mut plain = node(32000);
        plain.status.bridges = vec![bridge("vmbr0", false)];
        let mut aware = node(1024);
        aware.status.bridges = vec![bridge("vmbr0", true)];
        let network = |name: &str, vlan| -> Network {
            Resource::new(
                name,
                NetworkSpec {
                    sdn: None,
                    subnets: Vec::new(),
                    bridge: Some("vmbr0".into()),
                    vlan,
                    vxlan: None,
                    mtu: None,
                    folder: None,
                },
            )
        };
        let inv = Inventory {
            nodes: vec![none, plain.clone(), aware.clone()],
            networks: vec![network("lan", None), network("dmz", Some(20))],
            ..Default::default()
        };
        let nic = |network: &str| NicSpec {
            ips: Vec::new(),
            allowed_addresses: Vec::new(),
            qos: None,
            network: network.into(),
            model: NicModel::Virtio,
            queues: None,
            mac: None,
            security_groups: Vec::new(),
            ip_transition: None,
        };
        let mut me = spec(512, None, PowerState::Running);
        me.nics = vec![nic("user"), nic("lan")];
        assert_eq!(sched(&me, &inv), Ok(plain.id));
        // VLAN을 쓰려면 VLAN-aware 브리지가 있어야 한다.
        me.nics.push(nic("dmz"));
        assert_eq!(sched(&me, &inv), Ok(aware.id));
        // 없는 네트워크는 어디서도 돌 수 없다.
        me.nics.push(nic("gone"));
        assert_eq!(sched(&me, &inv), Err(NoNode));
    }

    #[test]
    fn needs_the_managed_bridge_of_a_vxlan_network() {
        let bridge = |name: &str| BridgeInfo {
            name: name.into(),
            vlan_filtering: false,
        };
        // 이 노드에는 아직 VXLAN 장치가 없다(underlay가 없는 노드 등).
        let mut bare = node(64000);
        bare.status.bridges = vec![bridge("vmbr0")];
        let mut ready = node(1024);
        ready.status.bridges = vec![bridge("vmbr0"), bridge("oplv1000")];
        let inv = Inventory {
            nodes: vec![bare, ready.clone()],
            networks: vec![Resource::new(
                "overlay",
                NetworkSpec {
                    sdn: None,
                    subnets: Vec::new(),
                    bridge: None,
                    vlan: None,
                    vxlan: Some(Vxlan {
                        vni: 1000,
                        evpn: false,
                    }),
                    mtu: None,
                    folder: None,
                },
            )],
            ..Default::default()
        };
        let mut me = spec(512, None, PowerState::Running);
        me.nics = vec![NicSpec {
            ips: Vec::new(),
            allowed_addresses: Vec::new(),
            qos: None,
            network: "overlay".into(),
            model: NicModel::Virtio,
            queues: None,
            mac: None,
            security_groups: Vec::new(),
            ip_transition: None,
        }];
        assert_eq!(sched(&me, &inv), Ok(ready.id));
    }

    /// SDN(OVN) NIC가 있는 VM은 준비된 chassis에만 간다(br-int는 Linux 브리지 목록에 없다). SDN NIC가 없는 VM은
    /// chassis를 보지 않는다.
    #[test]
    fn sdn_vms_need_a_ready_chassis() {
        use orbivisor_types::sdn::NodeSdn;
        let chassis = |n: &mut Node, state: ChassisState| {
            n.status.sdn = Some(NodeSdn {
                chassis: state,
                ..Default::default()
            });
        };
        // 가장 넉넉한 노드부터: 없음, 구성 중, 끊김, 준비됨(가장 작다)
        let none = node(64000);
        let mut configuring = node(32000);
        chassis(&mut configuring, ChassisState::Configuring);
        let mut down = node(16000);
        chassis(&mut down, ChassisState::Down);
        let mut ready = node(1024);
        chassis(&mut ready, ChassisState::Ready);
        let tenant: Network = Resource::new(
            "tenant",
            serde_json::from_value(serde_json::json!({ "sdn": {} })).unwrap(),
        );
        let inv = Inventory {
            nodes: vec![none.clone(), configuring.clone(), down, ready.clone()],
            networks: vec![tenant],
            ..Default::default()
        };
        let mut me = spec(512, None, PowerState::Running);
        assert_eq!(sched(&me, &inv), Ok(none.id));
        me.nics = vec![NicSpec {
            ips: Vec::new(),
            allowed_addresses: Vec::new(),
            qos: None,
            network: "tenant".into(),
            model: NicModel::Virtio,
            queues: None,
            mac: None,
            security_groups: Vec::new(),
            ip_transition: None,
        }];
        assert_eq!(sched(&me, &inv), Ok(ready.id));
        assert_eq!(
            node_fits(&me, &inv, &configuring),
            Err("node \"n\" is not a ready SDN (OVN) chassis for the VM's SDN networks".into())
        );
        let inv = Inventory {
            nodes: vec![none, configuring],
            ..inv
        };
        assert_eq!(sched(&me, &inv), Err(NoNode));
    }

    /// 공급자 네트워크 NIC가 있는 VM은 그 physnet이 준비된 chassis에만 간다(계획 66 §7). 오버레이 SDN NIC만 있는 VM은
    /// physnet을 보지 않는다.
    #[test]
    fn provider_vms_need_their_physnet() {
        use orbivisor_types::sdn::{NodeSdn, PhysnetState};
        let with = |memory: u64, physnets: &[(&str, bool)]| {
            let mut n = node(memory);
            n.status.sdn = Some(NodeSdn {
                chassis: ChassisState::Ready,
                physnets: physnets
                    .iter()
                    .map(|(name, ready)| PhysnetState {
                        name: name.to_string(),
                        bridge: "vmbr1".into(),
                        ready: *ready,
                        error: None,
                    })
                    .collect(),
                ..Default::default()
            });
            n
        };
        // 가장 넉넉한 노드부터: physnet 없음, 준비 안 됨, 다른 physnet, 준비됨(가장 작다)
        let bare = with(64000, &[]);
        let broken = with(32000, &[("ext", false)]);
        let other = with(16000, &[("dmz", true)]);
        let ready = with(1024, &[("ext", true), ("dmz", true)]);
        let net = |name: &str, sdn: serde_json::Value| -> Network {
            Resource::new(
                name,
                serde_json::from_value(serde_json::json!({ "sdn": sdn })).unwrap(),
            )
        };
        let inv = Inventory {
            nodes: vec![bare.clone(), broken.clone(), other, ready.clone()],
            networks: vec![
                net("tenant", serde_json::json!({})),
                net(
                    "ext",
                    serde_json::json!({ "provider": { "physnet": "ext", "vlan": 100 } }),
                ),
            ],
            ..Default::default()
        };
        let nic = |network: &str| NicSpec {
            ips: Vec::new(),
            allowed_addresses: Vec::new(),
            qos: None,
            network: network.into(),
            model: NicModel::Virtio,
            queues: None,
            mac: None,
            security_groups: Vec::new(),
            ip_transition: None,
        };
        let mut me = spec(512, None, PowerState::Running);
        me.nics = vec![nic("tenant")];
        assert_eq!(sched(&me, &inv), Ok(bare.id));
        me.nics.push(nic("ext"));
        assert_eq!(sched(&me, &inv), Ok(ready.id));
        assert_eq!(
            node_fits(&me, &inv, &broken),
            Err(
                "node \"n\" does not have physnet \"ext\" ready for the VM's provider network"
                    .into()
            )
        );
        let inv = Inventory {
            nodes: vec![bare, broken],
            ..inv
        };
        assert_eq!(sched(&me, &inv), Err(NoNode));
    }

    #[test]
    fn needs_the_architecture_of_its_machine() {
        let x86 = {
            let mut n = node(64000);
            n.status.arch = Some(Arch::X86_64);
            n
        };
        let unknown = {
            let mut n = node(32000);
            n.status.arch = None;
            n
        };
        let arm = node(1024);
        let inv = Inventory {
            nodes: vec![x86.clone(), unknown, arm.clone()],
            ..Default::default()
        };
        // virt는 aarch64 노드에서만 돈다. arch를 모르는 노드(옛 버전)는 후보가 아니다.
        let mut me = spec(512, None, PowerState::Running);
        assert_eq!(sched(&me, &inv), Ok(arm.id));
        me.machine = MachineType::Q35;
        assert_eq!(sched(&me, &inv), Ok(x86.id));
        let inv = Inventory {
            nodes: vec![arm],
            ..Default::default()
        };
        assert_eq!(sched(&me, &inv), Err(NoNode));
    }

    /// 노드 로컬 풀에 아직 만들지 않은 볼륨은 풀을 쓸 수 있는 어느 노드에든 만들 수 있다. 자리를 모르는 있는 볼륨은 그렇지 않다.
    #[test]
    fn a_volume_to_be_made_fits_every_node_of_its_pool() {
        let (a, b) = (node(8192), node(8192));
        let pool: StoragePool = Resource::new(
            "local",
            serde_json::from_value(serde_json::json!({
                "backend": { "kind": "dir", "path": "/pools/local" }, "nodes": [b.id, a.id],
            }))
            .unwrap(),
        );
        let volume: Volume = Resource::new(
            "root",
            serde_json::from_value(serde_json::json!({
                "pool": "local", "size_bytes": 1, "format": "raw", "content": "rootfs",
            }))
            .unwrap(),
        );
        let mut ct = spec(256, None, PowerState::Running);
        ct.disks = serde_json::from_value(serde_json::json!([
            { "volume": "root", "bus": "virtio-blk" },
        ]))
        .unwrap();
        let mut inv = Inventory {
            nodes: vec![a.clone(), b.clone()],
            pools: vec![pool],
            volumes: vec![volume.clone()],
            ..Default::default()
        };
        assert_eq!(sched(&ct, &inv), Err(NoNode));
        inv.unplaced.insert(volume.id);
        assert!(node_fits(&ct, &inv, &a).is_ok() && node_fits(&ct, &inv, &b).is_ok());
        inv.pools[0].spec.nodes = vec![b.id];
        assert_eq!(sched(&ct, &inv), Ok(b.id));
    }

    /// 컨테이너는 준비된 노드에만 가고, 강화 VM과 한 노드에 있지 않는다(어느 쪽이 먼저든).
    #[test]
    fn containers_need_a_ready_node_without_hardened_vms() {
        use orbivisor_types::container::NodeContainers;
        use orbivisor_types::node::{CoreScheduling, QemuIsolation};
        let ready = |name: &str| {
            let mut n = node(8192);
            n.name = name.into();
            n.status.containers = Some(NodeContainers {
                ready: true,
                reason: None,
                lxcfs: false,
                no_selinux: false,
                isolation: None,
            });
            n.status.qemu_isolation = Some(QemuIsolation {
                seccomp: true,
                user: Some("orbivisor-qemu".into()),
                core_scheduling: Some(CoreScheduling::On),
                ..Default::default()
            });
            n
        };
        let (a, b, plain) = (ready("a"), ready("b"), node(8192));
        let mut ct = spec(256, None, PowerState::Running);
        ct.container = Some(Default::default());
        let mut hard = spec(256, None, PowerState::Running);
        hard.hardened = true;
        for (first, second) in [(&ct, &hard), (&hard, &ct)] {
            let mut on_a = first.clone();
            on_a.node = Some(a.id);
            let inv = Inventory {
                nodes: vec![plain.clone(), a.clone(), b.clone()],
                vms: vec![Resource::new("first", on_a)],
                ..Default::default()
            };
            assert_eq!(sched(second, &inv), Ok(b.id));
            let why = node_fits(second, &inv, &a).unwrap_err();
            assert!(why.contains("do not share a node"), "{why}");
            assert!(node_fits(first, &inv, &a).is_ok());
        }
        let inv = Inventory {
            nodes: vec![plain.clone()],
            ..Default::default()
        };
        let why = node_fits(&ct, &inv, &plain).unwrap_err();
        assert!(why.contains("cannot run containers"), "{why}");
    }

    /// 계획 104 §5: 강화 VM은 강화 노드(seccomp·QEMU 사용자·오류 없음·core scheduling `on`/`no_smt`)에만 놓고, 없으면
    /// `no_node`(까닭 `not_hardened`). 보통 VM은 어느 노드든.
    #[test]
    fn hardened_vm_goes_only_to_hardened_nodes() {
        use orbivisor_types::node::{CoreScheduling, QemuIsolation};
        let isolation = QemuIsolation {
            seccomp: true,
            user: Some("orbivisor-qemu".into()),
            core_scheduling: Some(CoreScheduling::On),
            ..Default::default()
        };
        let mut plain = node(8192);
        plain.name = "plain".into();
        let mut hard = node(8192);
        hard.name = "hard".into();
        hard.status.qemu_isolation = Some(isolation.clone());
        let mut me = spec(512, None, PowerState::Running);
        let inv = Inventory {
            nodes: vec![plain.clone()],
            ..Default::default()
        };
        assert_eq!(sched(&me, &inv), Ok(plain.id));
        me.hardened = true;
        assert_eq!(sched(&me, &inv), Err(NoNode));
        let why = node_fits(&me, &inv, &plain).unwrap_err();
        assert!(why.contains("not_hardened"), "{why}");
        let inv = Inventory {
            nodes: vec![plain.clone(), hard.clone()],
            ..Default::default()
        };
        assert_eq!(sched(&me, &inv), Ok(hard.id));
        // 하나라도 빠지면 강화 노드가 아니다(`no_smt`는 강화).
        let broken = [
            QemuIsolation {
                seccomp: false,
                ..isolation.clone()
            },
            QemuIsolation {
                user: None,
                ..isolation.clone()
            },
            QemuIsolation {
                error: Some("qemu_user_unavailable".into()),
                ..isolation.clone()
            },
            QemuIsolation {
                mcs_error: Some("no policy".into()),
                ..isolation.clone()
            },
            QemuIsolation {
                core_scheduling: Some(CoreScheduling::Unsupported),
                ..isolation.clone()
            },
            QemuIsolation {
                core_scheduling: None,
                ..isolation.clone()
            },
        ];
        for q in broken {
            let mut n = hard.clone();
            n.status.qemu_isolation = Some(q.clone());
            assert!(node_fits(&me, &inv, &n).is_err(), "{q:?}");
        }
        let mut no_smt = hard.clone();
        no_smt.status.qemu_isolation = Some(QemuIsolation {
            core_scheduling: Some(CoreScheduling::NoSmt),
            ..isolation
        });
        assert_eq!(node_fits(&me, &inv, &no_smt), Ok(()));
    }

    /// 계획 106 §6: 기밀 VM은 그 기술이 `ready`인 노드에만 놓고(까닭 `not_confidential_capable` — 값 없음·unsupported·
    /// disabled 까닭), 자리(`slots`)가 있으면 그 노드에 켜기로 된 같은 기술 VM(자기 빼고)이 다 채우면 건너뛴다(까닭
    /// `confidential_slots_full`). 다른 기술 VM은 자리를 쓰지 않는다. 보통 VM은 어느 노드든.
    #[test]
    fn confidential_vm_goes_only_to_ready_nodes_with_free_slots() {
        use orbivisor_types::cvm::{CvmState, CvmSupport, CvmTech, NodeConfidential};
        let support = |state, reason: Option<&str>, slots| CvmSupport {
            state,
            reason: reason.map(Into::into),
            slots,
            firmware: None,
            firmware_sha256: None,
            qgs: false,
        };
        let caps = |snp: CvmSupport| NodeConfidential {
            sev_snp: snp,
            tdx: support(CvmState::Unsupported, None, None),
        };
        let mut plain = node(8192);
        plain.name = "plain".into();
        let mut off = node(8192);
        off.name = "off".into();
        off.status.confidential = Some(caps(support(
            CvmState::Disabled,
            Some("kvm_amd sev_snp is off"),
            None,
        )));
        let mut snp = node(8192);
        snp.name = "snp".into();
        snp.status.confidential = Some(caps(support(CvmState::Ready, None, Some(1))));
        let mut me = spec(512, None, PowerState::Running);
        let inv = Inventory {
            nodes: vec![plain.clone(), off.clone()],
            ..Default::default()
        };
        assert_eq!(sched(&me, &inv), Ok(plain.id));
        me.confidential = Some(CvmTech::SevSnp);
        assert_eq!(sched(&me, &inv), Err(NoNode));
        let why = node_fits(&me, &inv, &plain).unwrap_err();
        assert_eq!(
            why,
            "node \"plain\" cannot run SEV-SNP VMs: not reported by the node (not_confidential_capable)"
        );
        let why = node_fits(&me, &inv, &off).unwrap_err();
        assert_eq!(
            why,
            "node \"off\" cannot run SEV-SNP VMs: kvm_amd sev_snp is off (not_confidential_capable)"
        );
        // TDX는 unsupported
        me.confidential = Some(CvmTech::Tdx);
        let why = node_fits(&me, &inv, &snp).unwrap_err();
        assert!(
            why.contains(
                "cannot run TDX VMs: the CPU does not support it (not_confidential_capable)"
            ),
            "{why}"
        );
        me.confidential = Some(CvmTech::SevSnp);
        // 자리 하나: 켜기로 된 SNP VM이 있으면 찬다(꺼진 VM·TDX VM은 세지 않는다).
        let mut inv = Inventory {
            nodes: vec![plain.clone(), snp.clone()],
            ..Default::default()
        };
        assert_eq!(sched(&me, &inv), Ok(snp.id));
        let mut stopped = Resource::new("stopped", me.clone());
        stopped.spec.node = Some(snp.id);
        stopped.spec.power = PowerState::Stopped;
        let mut tdx = Resource::new("tdx", me.clone());
        tdx.spec.node = Some(snp.id);
        tdx.spec.confidential = Some(CvmTech::Tdx);
        inv.vms = vec![stopped, tdx];
        assert_eq!(sched(&me, &inv), Ok(snp.id));
        let mut running = Resource::new("running", me.clone());
        running.spec.node = Some(snp.id);
        inv.vms.push(running.clone());
        assert_eq!(sched(&me, &inv), Err(NoNode));
        let why = node_fits(&me, &inv, &snp).unwrap_err();
        assert_eq!(
            why,
            "node \"snp\" has no free SEV-SNP slot (1 of 1 in use) (confidential_slots_full)"
        );
        // 그 VM 자신은 자리로 세지 않는다.
        assert_eq!(vm_fits(&running, &inv, &snp, &Assign::default()), Ok(()));
        // 보통 VM은 상관없다.
        me.confidential = None;
        assert_eq!(node_fits(&me, &inv, &snp), Ok(()));
    }

    /// 계획 106 §6: 라이브로 못 옮기는 VM — GPU(청구·잡은 장치)와 기밀 VM
    #[test]
    fn cold_only_names_gpu_and_confidential_vms() {
        use orbivisor_types::cvm::CvmTech;
        let mut vm = Resource::new("v", spec(1024, None, PowerState::Running));
        assert_eq!(cold_only(&vm), None);
        vm.spec.confidential = Some(CvmTech::Tdx);
        assert_eq!(cold_only(&vm), Some("confidential VM"));
        vm.spec.gpus = vec![orbivisor_types::gpu::GpuRequest::new("a100")];
        assert_eq!(cold_only(&vm), Some("has GPUs"));
    }

    /// 계획 175: 컨테이너는 꺼서만 옮긴다. GPU VM을 위한 클러스터 기본 정책은 컨테이너에 쓰지 않는다.
    #[test]
    fn containers_are_moved_by_a_restart() {
        use orbivisor_types::gpu::GpuMovePolicy::{Block, Restart};
        let mut vm = Resource::new("c", spec(1024, None, PowerState::Running));
        vm.spec.container = Some(Default::default());
        assert_eq!(cold_only(&vm), Some("container"));
        assert_eq!(gpu_policy(&vm, Some(Block)), Restart);
        vm.spec.gpu_policy = Some(Block);
        assert_eq!(gpu_policy(&vm, None), Block);
        // 자기 커널을 쓰면 VM처럼 켜진 채 옮긴다(계획 176).
        vm.spec.container = Some(orbivisor_types::container::ContainerSpec {
            isolation: orbivisor_types::container::ContainerIsolation::Vm,
            ..Default::default()
        });
        assert_eq!(cold_only(&vm), None);
    }

    #[test]
    fn node_fits_names_why_a_node_cannot_run_the_vm() {
        let pool = pool("nas", true);
        let ready = with_pool(node(8192), &pool, true);
        let inv = Inventory {
            nodes: vec![ready.clone()],
            volumes: vec![volume("root", "nas", None)],
            pools: vec![pool.clone()],
            networks: vec![Resource::new(
                "lan",
                NetworkSpec {
                    sdn: None,
                    subnets: Vec::new(),
                    bridge: Some("vmbr0".into()),
                    vlan: None,
                    vxlan: None,
                    mtu: None,
                    folder: None,
                },
            )],
            ..Default::default()
        };
        let mut me = spec(512, None, PowerState::Running);
        me.disks.push(DiskSpec {
            shared: false,
            read_only: false,
            serial: None,
            wwn: None,
            volume: "root".into(),
            bus: DiskBus::VirtioBlk,
            boot_order: Some(1),
        });
        assert_eq!(node_fits(&me, &inv, &ready), Ok(()));

        let mut offline = ready.clone();
        offline.status.online = false;
        assert_eq!(
            node_fits(&me, &inv, &offline),
            Err("node \"n\" is offline".into())
        );
        let mut maint = ready.clone();
        maint.spec.maintenance = true;
        assert_eq!(
            node_fits(&me, &inv, &maint),
            Err("node \"n\" is in maintenance".into())
        );
        let mut closing = ready.clone();
        closing.status.shutdown = Some(NodeShutdown {
            action: ShutdownAction::Freeze,
            maintenance: false,
            at: 1,
        });
        assert_eq!(
            node_fits(&me, &inv, &closing),
            Err("node \"n\" is shutting down".into())
        );
        // 위트니스는 다른 조건보다 먼저 거절한다.
        let mut witness = offline.clone();
        witness.spec.witness = true;
        assert_eq!(
            node_fits(&me, &inv, &witness),
            Err("node \"n\" is a witness node".into())
        );
        let mut x86 = ready.clone();
        x86.status.arch = Some(Arch::X86_64);
        assert_eq!(
            node_fits(&me, &inv, &x86),
            Err(
                "node \"n\" does not have the aarch64 architecture of the VM's machine type".into()
            )
        );
        let not_ready = with_pool(node(8192), &pool, false);
        assert_eq!(
            node_fits(&me, &inv, &not_ready),
            Err("node \"n\" cannot use the storage pools of the VM's disks".into())
        );
        me.nics.push(NicSpec {
            ips: Vec::new(),
            allowed_addresses: Vec::new(),
            qos: None,
            network: "lan".into(),
            model: NicModel::Virtio,
            queues: None,
            mac: None,
            security_groups: Vec::new(),
            ip_transition: None,
        });
        assert_eq!(
            node_fits(&me, &inv, &ready),
            Err("node \"n\" does not have the bridges of the VM's networks".into())
        );
    }

    // ---- 계획 63: CPU 모델 ----

    /// Mock 카탈로그(`Icelake-Server-v7`은 `avx512vbmi`가 없어 못 켬)와, 그것을 켤 수 있는 강한 카탈로그
    fn catalogs() -> (CpuCatalogSpec, CpuCatalogSpec) {
        let weak = orbivisor_driver::mock_cpu_probe().catalog;
        let mut strong = weak.clone();
        for m in &mut strong.models {
            m.missing = cpu::Bits::default();
        }
        strong.supported = cpu::Bits::from_indices(0..strong.flags.len());
        (strong, weak)
    }

    /// `cpu-models`를 아는 x86_64 KVM 노드. `catalog`가 None이면 `NodeStatus.cpu`가 없다.
    fn x86(name: &str, catalog: Option<&CpuCatalogSpec>) -> Node {
        let mut n = node(8192);
        n.name = name.into();
        n.status.arch = Some(Arch::X86_64);
        n.status.hypervisor = "qemu-kvm".into();
        n.status.features = orbivisor_types::node::FEATURES
            .iter()
            .map(|f| f.to_string())
            .collect();
        n.status.cpu = catalog.map(|c| cpu::NodeCpu {
            catalog: c.hash(),
            qemu: c.qemu.clone(),
            accel: "kvm".into(),
            vendor: Some("GenuineIntel".into()),
            model_id: None,
            probed_at: 0,
            error: None,
        });
        n
    }

    fn cpu_inv(nodes: Vec<Node>, catalogs: &[&CpuCatalogSpec]) -> Inventory {
        Inventory {
            nodes,
            cpu_catalogs: catalogs
                .iter()
                .map(|c| (c.hash(), Arc::new((*c).clone())))
                .collect(),
            ..Default::default()
        }
    }

    fn x86_spec(model: &str, flags: &[&str]) -> VmSpec {
        let mut me = spec(512, None, PowerState::Running);
        me.machine = MachineType::Q35;
        me.cpu.model = model.parse().unwrap();
        me.cpu.flags = flags.iter().map(|f| f.parse().unwrap()).collect();
        me
    }

    fn baseline(model: &str) -> Baseline {
        Baseline {
            model: model.into(),
            flags: Default::default(),
            mode: cpu::BaselineSource::Auto,
            nodes: vec![],
            limited_by: vec![],
            since: 0,
            previous: None,
            warnings: vec![],
        }
    }

    #[test]
    fn named_cpu_models_need_a_node_whose_catalog_can_run_them() {
        let (strong, weak) = catalogs();
        let mut missing = x86("missing", Some(&strong));
        missing.status.cpu.as_mut().unwrap().catalog = "0".repeat(64);
        let mut empty = x86("empty", Some(&strong));
        empty.status.cpu.as_mut().unwrap().catalog = String::new();
        let nodes = vec![
            x86("strong", Some(&strong)),
            x86("weak", Some(&weak)),
            x86("none", None),
            missing,
            empty,
        ];
        let inv = cpu_inv(nodes.clone(), &[&strong, &weak]);
        let icelake = x86_spec("Icelake-Server-v7", &[]);
        assert_eq!(node_fits(&icelake, &inv, &nodes[0]), Ok(()));
        assert_eq!(
            node_fits(&icelake, &inv, &nodes[1]),
            Err("node \"weak\" cannot run CPU model Icelake-Server-v7 (missing avx512vbmi)".into())
        );
        assert_eq!(
            node_fits(&icelake, &inv, &nodes[2]),
            Err(
                "node \"none\" has no CPU catalog; only the host and max CPU models can run there"
                    .into()
            )
        );
        assert_eq!(
            node_fits(&icelake, &inv, &nodes[3]),
            Err("node \"missing\" has no CPU catalog yet; only the host and max CPU models can run there".into())
        );
        assert!(node_fits(&icelake, &inv, &nodes[4]).is_err());
        // 스케줄러는 켤 수 있는 노드만 고른다.
        assert_eq!(sched(&icelake, &inv), Ok(nodes[0].id));
        // 빠진 기능을 끄면 약한 노드도 켠다.
        let hidden = x86_spec("Icelake-Server-v7", &["-avx512vbmi"]);
        assert_eq!(node_fits(&hidden, &inv, &nodes[1]), Ok(()));
        // host·max는 카탈로그가 없어도 어디서나 된다.
        for model in ["host", "max"] {
            let me = x86_spec(model, &[]);
            for n in &nodes {
                assert_eq!(node_fits(&me, &inv, n), Ok(()), "{model} on {}", n.name);
            }
        }
        // 지원하지 않는 플래그를 켜면 못 켠다.
        let plus = x86_spec("Skylake-Server-v5", &["+avx512vbmi"]);
        assert!(node_fits(&plus, &inv, &nodes[1]).is_err());
        assert_eq!(node_fits(&plus, &inv, &nodes[0]), Ok(()));
        // 업그레이드 중(한 노드가 `cpu-models`를 모름)에는 작업자처럼 CPU를 보지 않는다.
        let mut old = inv.clone();
        old.nodes[2].status.features.clear();
        assert_eq!(node_fits(&icelake, &old, &old.nodes[1]), Ok(()));
        // 수준은 qemu64-v1 위의 플래그다(Mock 카탈로그에는 qemu64-v1이 없다).
        let level = x86_spec("x86-64-v3", &[]);
        assert!(
            node_fits(&level, &inv, &nodes[0])
                .unwrap_err()
                .contains("cannot run CPU model qemu64-v1")
        );
    }

    #[test]
    fn cluster_vms_resolve_the_recorded_baseline_and_mask_on_each_node() {
        let (strong, weak) = catalogs();
        let nodes = vec![x86("strong", Some(&strong)), x86("weak", Some(&weak))];
        let mut inv = cpu_inv(nodes.clone(), &[&strong, &weak]);
        let me = x86_spec("cluster", &[]);
        // 기준이 없으면 host처럼 어디서나 켠다.
        assert_eq!(node_fits(&me, &inv, &nodes[1]), Ok(()));
        inv.cpu_baselines
            .insert(Arch::X86_64, baseline("Icelake-Server-v7"));
        assert_eq!(node_fits(&me, &inv, &nodes[0]), Ok(()));
        assert!(
            node_fits(&me, &inv, &nodes[1])
                .unwrap_err()
                .contains("cannot run CPU model Icelake-Server-v7")
        );
        // 클러스터 숨김 목록이 빠진 기능을 끄면 약한 노드도 켠다.
        inv.cpu_mask = vec!["avx512vbmi".into()];
        assert_eq!(node_fits(&me, &inv, &nodes[1]), Ok(()));
        inv.cpu_mask.clear();
        inv.cpu_baselines
            .insert(Arch::X86_64, baseline("Skylake-Server-v5"));
        assert_eq!(node_fits(&me, &inv, &nodes[1]), Ok(()));
    }

    #[test]
    fn running_vms_move_only_where_their_recorded_cpu_runs() {
        let (strong, weak) = catalogs();
        let nodes = vec![x86("strong", Some(&strong)), x86("weak", Some(&weak))];
        let mut inv = cpu_inv(nodes.clone(), &[&strong, &weak]);
        // 약한 노드가 들어와 기준이 내려갔다. VM은 앞 기준(Icelake)으로 돈다.
        inv.cpu_baselines
            .insert(Arch::X86_64, baseline("Skylake-Server-v5"));
        let mut vm: Vm = Resource::new("web", x86_spec("cluster", &[]));
        let mut hw = RunningHardware::legacy(&vm.spec);
        hw.cpu_resolved = Some(cpu::ResolvedCpu {
            model: "Icelake-Server-v7".into(),
            flags: Default::default(),
            enforce: true,
            source: cpu::CpuSource::Cluster,
            dropped_mask: Vec::new(),
        });
        vm.status.hardware = Some(hw);
        // 새로 켜면(HA 복구) 새 기준이라 약한 노드도 되지만, 도는 VM은 기록대로 옮긴다.
        assert_eq!(node_fits(&vm.spec, &inv, &nodes[1]), Ok(()));
        assert_eq!(replica_fits(&vm, &inv, &nodes[1]), Ok(()));
        assert!(migration_fits(&vm, &inv, &nodes[1], &[]).is_err());
        assert!(replica_migration_fits(&vm, &inv, &nodes[1]).is_err());
        assert!(cpu_receives(&vm, &inv, &nodes[1]).is_err());
        // 비우기의 까닭은 화면이 옮길 갈래 `cpu_model`과 받지 못한 노드다.
        let b = blocks_every_move(&vm, &inv, nodes[0].id).unwrap();
        assert_eq!((b.code, b.params["node"].as_str()), ("cpu_model", "weak"));
        assert!(b.message.starts_with("node \"weak\" "), "{}", b.message);
        assert_eq!(migration_fits(&vm, &inv, &nodes[0], &[]), Ok(()));
        // 계획 63 전 기록(host)은 어디로든 옮긴다.
        let mut legacy: Vm = Resource::new("old", x86_spec("host", &[]));
        legacy.status.hardware = Some(RunningHardware::legacy(&legacy.spec));
        assert_eq!(migration_fits(&legacy, &inv, &nodes[1], &[]), Ok(()));
        // 꺼진 VM(기록 없음)은 스펙을 해석한다.
        let mut off = vm.clone();
        off.status.hardware = None;
        assert_eq!(migration_fits(&off, &inv, &nodes[1], &[]), Ok(()));
    }

    /// 리뷰 1 C1: QEMU를 차례로 올리는 중 숨김 목록에 새 이름(`avx512vbmi`)이 있고 옛 노드의 QEMU는 그 이름을 모른다.
    #[test]
    fn hidden_flags_unknown_to_an_old_qemu_neither_break_starts_nor_leak_on_migration() {
        let (strong, _) = catalogs();
        let mut old_qemu = strong.clone();
        old_qemu.flags.retain(|f| f != "avx512vbmi");
        old_qemu.supported = cpu::Bits::from_indices(0..old_qemu.flags.len());
        old_qemu.qemu = "9.2.0".into();
        let nodes = vec![
            x86("new", Some(&strong)),
            x86("old", Some(&old_qemu)),
            x86("none", None),
            x86("twin", Some(&strong)),
        ];
        let mut inv = cpu_inv(nodes.clone(), &[&strong, &old_qemu]);
        inv.cpu_mask = vec!["avx512vbmi".into()];
        // 새로 켜기: 옛 노드는 모르는 숨김 이름을 빼고 켠다. 카탈로그가 없는 노드는 숨김을 확인할 수 없어 거절한다.
        let host = x86_spec("host", &[]);
        assert_eq!(node_fits(&host, &inv, &nodes[0]), Ok(()));
        assert_eq!(node_fits(&host, &inv, &nodes[1]), Ok(()));
        assert!(
            node_fits(&host, &inv, &nodes[2])
                .unwrap_err()
                .contains("has no CPU catalog, so the CPU flags avx512vbmi cannot be checked")
        );
        // VM이 스스로 끈 이름은 빼지 않는다 — 옛 노드는 못 켠다.
        let own = x86_spec("host", &["-avx512vbmi"]);
        assert!(
            node_fits(&own, &inv, &nodes[1])
                .unwrap_err()
                .contains("unknown flag avx512vbmi")
        );
        let running = |on: &Node, flags: &[(&str, bool)], dropped: &[&str]| {
            let mut vm: Vm = Resource::new("web", x86_spec("host", &[]));
            let mut hw = RunningHardware::legacy(&vm.spec);
            hw.cpu_resolved = Some(cpu::ResolvedCpu {
                model: "host".into(),
                flags: flags.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
                enforce: false,
                source: cpu::CpuSource::Spec,
                dropped_mask: dropped.iter().map(|d| d.to_string()).collect(),
            });
            vm.status.hardware = Some(hw);
            vm.status.node = Some(on.id);
            vm
        };
        // 새 노드에서 켠 기록(avx512vbmi=off)은 옛 노드의 QEMU가 거절한다.
        let on_new = running(&nodes[0], &[("avx512vbmi", false)], &[]);
        assert!(
            migration_fits(&on_new, &inv, &nodes[1], &[])
                .unwrap_err()
                .contains("unknown flag avx512vbmi")
        );
        assert_eq!(migration_fits(&on_new, &inv, &nodes[3], &[]), Ok(()));
        // 옛 노드에서 켠 기록(이름을 뺌)을 새 노드로 옮기면 -cpu host가 숨긴 기능을 준다 — 막는다.
        let on_old = running(&nodes[1], &[], &["avx512vbmi"]);
        let e = migration_fits(&on_old, &inv, &nodes[0], &[]).unwrap_err();
        assert!(
            e.starts_with(
                "node \"new\" would expose the hidden CPU flags avx512vbmi if the VM moved there"
            ),
            "{e}"
        );
        assert!(cpu_receives(&on_old, &inv, &nodes[0]).is_err());
        // 리뷰 2 #1 경우 B: 카탈로그가 없는 대상은 확인할 수 없으니 막는다.
        assert!(
            migration_fits(&on_old, &inv, &nodes[2], &[])
                .unwrap_err()
                .contains("cannot be checked")
        );
        // 리뷰 2 #1 경우 A(제자리 QEMU 올리기): 옛 QEMU로 켠 VM이 도는 노드가 이제 그 이름을 아는 카탈로그를 알려도
        // 기록이 뺀 이름을 기억하므로 같은 새 QEMU 노드로도 옮기지 않는다.
        let upgraded = running(&nodes[3], &[], &["avx512vbmi"]);
        assert!(migration_fits(&upgraded, &inv, &nodes[0], &[]).is_err());
        // 숨김을 켜기 전에 켠 VM(뺀 이름 없음)은 이미 드러나 있다 — 옮겨도 달라지지 않는다(보류로 껐다 켜기를 알린다).
        let before_mask = running(&nodes[0], &[], &[]);
        assert_eq!(migration_fits(&before_mask, &inv, &nodes[3], &[]), Ok(()));
        assert_eq!(migration_fits(&before_mask, &inv, &nodes[2], &[]), Ok(()));
    }

    /// 계획 143-4: 도는 VM의 QEMU보다 옛 판 노드로는 옮기지 않는다(노드 판이 아니라 VM이 도는 QEMU의 판과 견준다). 모든
    /// 노드가 `migrate-machine-pin`을 알리지 않으면 같은 판만이다.
    #[test]
    fn scheduler_skips_older_qemu_nodes() {
        let (strong, _) = catalogs();
        let with_qemu = |name: &str, qemu: &str| {
            let mut n = x86(name, Some(&strong));
            n.status.cpu.as_mut().unwrap().qemu = qemu.into();
            n
        };
        // VM이 도는 노드는 제자리에서 10.0.0으로 올렸지만 VM의 QEMU는 아직 9.2.3이다.
        let nodes = vec![
            with_qemu("here", "10.0.0"),
            with_qemu("old", "9.2.0"),
            with_qemu("same", "9.2.3"),
            with_qemu("new", "10.0.0"),
        ];
        let mut inv = cpu_inv(nodes.clone(), &[&strong]);
        let mut vm: Vm = Resource::new("db", x86_spec("host", &[]));
        let mut hw = RunningHardware::legacy(&vm.spec);
        hw.qemu_version = Some("9.2.3".into());
        vm.status.hardware = Some(hw);
        vm.status.node = Some(nodes[0].id);
        let e = migration_fits(&vm, &inv, &nodes[1], &[]).unwrap_err();
        assert!(e.contains("older than the source's 9.2.3"), "{e}");
        assert_eq!(migration_fits(&vm, &inv, &nodes[2], &[]), Ok(()));
        assert_eq!(migration_fits(&vm, &inv, &nodes[3], &[]), Ok(()));
        // 옛 판 노드만 남으면 비우기가 그 까닭을 보인다.
        inv.nodes = nodes[..2].to_vec();
        let b = blocks_every_move(&vm, &inv, nodes[0].id).unwrap();
        assert_eq!(b.code, "qemu_version");
        assert_eq!(b.params["node"], "old");
        // 판을 모르는 옛 기록은 보지 않는다.
        let mut legacy = vm.clone();
        legacy.status.hardware.as_mut().unwrap().qemu_version = None;
        assert_eq!(blocks_every_move(&legacy, &inv, nodes[0].id), None);
        // 업그레이드 중(기능을 모르는 노드가 있음)이면 더 새 판으로도 옮기지 않는다.
        let mut mixed = nodes.clone();
        mixed[1]
            .status
            .features
            .retain(|f| f != MIGRATE_MACHINE_PIN);
        let inv = cpu_inv(mixed, &[&strong]);
        assert!(migration_fits(&vm, &inv, &nodes[3], &[]).is_err());
        assert_eq!(migration_fits(&vm, &inv, &nodes[2], &[]), Ok(()));
    }

    /// 리뷰 2 #3: 라이브 마이그레이션을 막는 플래그로 도는 VM은 어느 대상에도 맞지 않고 까닭을 말한다.
    #[test]
    fn a_vm_running_with_invtsc_is_not_live_migratable() {
        let (mut strong, _) = catalogs();
        strong.flags.push("invtsc".into());
        strong.flags.sort();
        strong.supported = cpu::Bits::from_indices(0..strong.flags.len());
        let nodes = vec![x86("a", Some(&strong)), x86("b", Some(&strong))];
        let inv = cpu_inv(nodes.clone(), &[&strong]);
        let mut vm: Vm = Resource::new("tsc", x86_spec("host", &["+invtsc"]));
        let mut hw = RunningHardware::legacy(&vm.spec);
        hw.cpu_resolved = Some(cpu::ResolvedCpu {
            model: "host".into(),
            flags: [("invtsc".to_string(), true)].into(),
            enforce: false,
            source: cpu::CpuSource::Spec,
            dropped_mask: Vec::new(),
        });
        vm.status.hardware = Some(hw);
        vm.status.node = Some(nodes[0].id);
        let e = migration_fits(&vm, &inv, &nodes[1], &[]).unwrap_err();
        assert_eq!(e, migration_blocked(&["invtsc"]));
        assert!(e.contains("+invtsc that QEMU cannot live-migrate"), "{e}");
        assert!(replica_migration_fits(&vm, &inv, &nodes[1]).is_err());
        assert!(cpu_receives(&vm, &inv, &nodes[1]).is_err());
        // 꺼진 뒤 다시 켜기(HA 복구)는 막지 않는다.
        assert_eq!(node_fits(&vm.spec, &inv, &nodes[1]), Ok(()));
        // 리뷰 2 #5: 비우기는 "no node with capacity" 대신 CPU 까닭을 보인다.
        assert_eq!(
            blocks_every_move(&vm, &inv, nodes[0].id),
            Some(MoveBlocked {
                code: "cpu_not_migratable",
                params: BTreeMap::from([("flags".into(), "+invtsc".into())]),
                message: migration_blocked(&["invtsc"]),
            })
        );
        if let Some(hw) = &mut vm.status.hardware {
            hw.cpu_resolved.as_mut().unwrap().flags.clear();
        }
        assert_eq!(blocks_every_move(&vm, &inv, nodes[0].id), None);
    }

    /// 계획 205: 갈 수 있는 노드가 모두 신뢰되지 않으면 "no node with capacity" 대신 그 까닭을 말한다.
    #[test]
    fn an_untrusted_cluster_says_so_instead_of_no_capacity() {
        use orbivisor_types::host_trust::HostTrustMode;
        let nodes = vec![x86("here", None), x86("there", None), x86("third", None)];
        let mut inv = cpu_inv(nodes.clone(), &[]);
        inv.trust_mode = HostTrustMode::Audit;
        inv.untrusted = BTreeMap::from([
            (nodes[0].id, "unapproved".to_string()),
            (nodes[1].id, "unapproved".to_string()),
        ]);
        let mut vm: Vm = Resource::new("safe", x86_spec("host", &[]));
        vm.spec.placement.get_or_insert_default().trusted_host = true;
        // 신뢰된 노드가 하나라도 있으면 신뢰가 까닭이 아니다.
        assert_eq!(blocks_every_move(&vm, &inv, nodes[0].id), None);
        inv.untrusted.insert(nodes[2].id, "unapproved".into());
        let b = blocks_every_move(&vm, &inv, nodes[0].id).unwrap();
        assert_eq!(b.code, "node_untrusted");
        assert_eq!(b.params["node"], "there");
        assert!(
            b.message.contains("\"there\" is not trusted: unapproved"),
            "{b:?}"
        );
        // 요구하지 않는 VM은 막지 않는다.
        vm.spec.placement = None;
        assert_eq!(blocks_every_move(&vm, &inv, nodes[0].id), None);
    }

    #[test]
    fn ha_recovery_picks_only_nodes_that_can_run_the_cpu() {
        let (strong, weak) = catalogs();
        let mut big_weak = x86("weak", Some(&weak));
        big_weak.status.memory_mib = 65536;
        let nodes = vec![x86("strong", Some(&strong)), big_weak];
        let inv = cpu_inv(nodes.clone(), &[&strong, &weak]);
        let vm: Vm = Resource::new("web", x86_spec("Icelake-Server-v7", &[]));
        let pick = crate::ha::pick(
            &vm,
            &inv,
            &Assign::default(),
            |_| true,
            &Scorer::default(),
            true,
            Admission::Normal,
        );
        assert_eq!(pick, crate::ha::Pick::Node(nodes[0].id));
        // 메모리가 넉넉한 약한 노드라도 host VM이면 고른다(CPU 확인이 막는 것은 명명 모델뿐).
        let vm: Vm = Resource::new("web", x86_spec("host", &[]));
        let pick = crate::ha::pick(
            &vm,
            &inv,
            &Assign::default(),
            |_| true,
            &Scorer::default(),
            true,
            Admission::Normal,
        );
        assert_eq!(pick, crate::ha::Pick::Node(nodes[1].id));
        // 리뷰 1 I3: HA 검사의 라이브 옮기기는 켤 때 기록한 CPU로 본다. Skylake로 도는 VM의 스펙이 Icelake로 바뀌었어도
        // (보류) 약한 노드로 옮길 수 있다. 새로 켜는 복구는 스펙을 본다.
        let mut vm: Vm = Resource::new("db", x86_spec("Icelake-Server-v7", &[]));
        let mut hw = RunningHardware::legacy(&vm.spec);
        hw.cpu_resolved = Some(cpu::ResolvedCpu {
            model: "Skylake-Server-v5".into(),
            flags: Default::default(),
            enforce: true,
            source: cpu::CpuSource::Spec,
            dropped_mask: Vec::new(),
        });
        vm.status.hardware = Some(hw);
        vm.status.node = Some(nodes[0].id);
        let away = |n: &Node| n.id != nodes[0].id;
        let scorer = Scorer::default();
        assert!(matches!(
            crate::ha::pick(
                &vm,
                &inv,
                &Assign::default(),
                away,
                &scorer,
                true,
                Admission::Normal
            ),
            crate::ha::Pick::NoNode(_)
        ));
        assert_eq!(
            crate::ha::pick_live(&vm, &inv, &Assign::default(), away, &scorer),
            crate::ha::Pick::Node(nodes[1].id)
        );
    }

    #[test]
    fn host_vms_warn_when_the_target_lacks_flags_of_the_source() {
        let (strong, weak) = catalogs();
        let nodes = vec![
            x86("strong", Some(&strong)),
            x86("weak", Some(&weak)),
            x86("twin", Some(&weak)),
            x86("none", None),
        ];
        let inv = cpu_inv(nodes.clone(), &[&strong, &weak]);
        let mut vm: Vm = Resource::new("web", x86_spec("host", &[]));
        vm.status.hardware = Some(RunningHardware::legacy(&vm.spec));
        assert_eq!(
            host_cpu_warning(&vm, &inv, &nodes[0], &nodes[1]).as_deref(),
            Some("target node \"weak\" lacks avx512vbmi that the guest may be using")
        );
        // 대상이 상위 집합, 같은 카탈로그, 카탈로그를 모르는 노드는 경고하지 않는다.
        assert_eq!(host_cpu_warning(&vm, &inv, &nodes[1], &nodes[0]), None);
        assert_eq!(host_cpu_warning(&vm, &inv, &nodes[1], &nodes[2]), None);
        assert_eq!(host_cpu_warning(&vm, &inv, &nodes[0], &nodes[3]), None);
        // 게스트에게 숨긴 플래그는 쓰지 않는다.
        let mut masked = vm.clone();
        masked.status.hardware.as_mut().unwrap().cpu_resolved = Some(cpu::ResolvedCpu {
            model: "host".into(),
            flags: [("avx512vbmi".to_string(), false)].into(),
            enforce: false,
            source: cpu::CpuSource::Spec,
            dropped_mask: Vec::new(),
        });
        assert_eq!(host_cpu_warning(&masked, &inv, &nodes[0], &nodes[1]), None);
        // 명명 모델은 노드 조건이 본다.
        let mut named: Vm = Resource::new("db", x86_spec("Skylake-Server-v5", &[]));
        named.status.hardware = Some(RunningHardware::legacy(&named.spec));
        assert_eq!(host_cpu_warning(&named, &inv, &nodes[0], &nodes[1]), None);
    }

    // -------------------------------------------------------------------------------------------------------------
    // 계획 64: 전용 CPU·hugepages·NUMA
    // -------------------------------------------------------------------------------------------------------------

    /// CPU 0-7(호스트 노드 하나, 16 GiB, 2M 풀 512개 = 1 GiB), 전용 `dedicated`
    fn numa_node(name: &str, dedicated: &str) -> Node {
        let mut n = node(16384);
        n.name = name.into();
        n.spec.host_resources = Some(numa::HostResources {
            reserved_memory_mib: Some(0),
            reserved_cpus: Default::default(),
            dedicated_cpus: dedicated.parse().unwrap(),
            hugepages: Vec::new(),
        });
        n.status.topology = Some(
            serde_json::from_value(serde_json::json!({
                "sockets": 1, "threads_per_core": 1, "cpus": "0-7", "pinning": true, "cpuset": true,
                "probed_at": 1,
                "nodes": [{"id": 0, "cpus": "0-7", "memory_mib": 16384,
                           "hugepages": [{"size_kib": 2048, "total": 512}]}],
            }))
            .unwrap(),
        );
        n
    }

    /// `cores`개 vCPU의 전용 VM
    fn dedicated_spec(cores: u16, node: Option<Uuid>, power: PowerState) -> VmSpec {
        let mut s = spec(512, node, power);
        s.cpu.cores = cores;
        s.cpu.policy = numa::CpuPolicy::Dedicated;
        s
    }

    /// 노드에서 켠 것처럼 기록을 채운다(노드 할당기 대신 같은 맞춤 함수로).
    fn started_on(vm: &mut Vm, node: &Node, inv: &Inventory) {
        let topo = node.status.topology.as_ref().unwrap();
        let sets = HostSets::new(node.spec.host_resources.as_ref(), topo);
        let (usage, _) = inv.host_usage(node, topo, &sets, vm.id, &Assign::default());
        let free = HostFree::new(topo, &sets, &usage);
        let view = HostView {
            node: node.id,
            topology: topo,
            sets: &sets,
            free: &free,
        };
        let layout = numa::layout(&vm.spec, Some(topo)).unwrap().unwrap();
        let fit = numa::fit(&layout, Some(&view)).unwrap();
        let mut hw = RunningHardware::legacy(&vm.spec);
        hw.numa = Some(fit.numa);
        hw.host_placement = fit.placement;
        vm.status.hardware = Some(hw);
        vm.status.node = Some(node.id);
        vm.status.phase = orbivisor_types::vm::VmPhase::Running;
        vm.spec.node = Some(node.id);
        vm.spec.power = PowerState::Running;
    }

    /// 스케줄러는 전용 CPU가 남은 노드만 고르고(토폴로지 없는 노드·전용 집합 없는 노드는 빼고), 도는 VM의 기록된
    /// pCPU와 놓였으나 아직 켜지 않은 VM의 요구를 센다. 남은 노드가 없으면 노드마다 까닭이다.
    #[test]
    fn scheduler_places_dedicated_vms_only_where_cpus_are_free() {
        let plain = node(16384);
        let n1 = numa_node("n1", "4-7");
        let n2 = numa_node("n2", "");
        let mut inv = Inventory {
            nodes: vec![plain.clone(), n1.clone(), n2.clone()],
            ..Inventory::default()
        };
        let want = dedicated_spec(2, None, PowerState::Stopped);
        assert_eq!(sched(&want, &inv), Ok(n1.id));
        assert_eq!(
            node_fits(&want, &inv, &plain),
            Err(r#"node "n" cannot pin vCPUs or bind memory (no topology)"#.into())
        );
        assert_eq!(
            node_fits(&want, &inv, &n2),
            Err(r#"node "n2" has no dedicated CPUs"#.into())
        );
        // n1에서 도는 2 vCPU 전용 VM(기록 4-5)과 놓였으나 아직 켜지 않은 1 vCPU VM
        let mut a: Vm = Resource::new("a", dedicated_spec(2, None, PowerState::Stopped));
        started_on(&mut a, &n1, &inv);
        assert_eq!(
            a.status
                .hardware
                .as_ref()
                .unwrap()
                .host_placement
                .as_ref()
                .unwrap()
                .vcpus,
            vec![4, 5]
        );
        inv.vms.push(a);
        assert_eq!(sched(&want, &inv), Ok(n1.id));
        let b: Vm = Resource::new("b", dedicated_spec(1, Some(n1.id), PowerState::Running));
        inv.vms.push(b);
        assert_eq!(sched(&want, &inv), Err(NoNode));
        assert_eq!(
            node_fits(&want, &inv, &n1),
            Err(
                r#"node "n1" has 1 free dedicated CPUs on host NUMA node 0; the VM needs 2 on one"#
                    .into()
            )
        );
        // 1 vCPU는 아직 들어간다.
        assert_eq!(
            sched(&dedicated_spec(1, None, PowerState::Stopped), &inv),
            Ok(n1.id)
        );
        // 공유 VM은 이 모든 것과 상관없다.
        assert!(sched(&spec(512, None, PowerState::Stopped), &inv).is_ok());
    }

    /// HA 회차의 자리(`Assign`)도 센다: 앞서 옮긴 전용 VM이 잡은 CPU에 다음 VM을 놓지 않는다.
    #[test]
    fn assigned_vms_take_their_dedicated_cpus() {
        let n1 = numa_node("n1", "4-7");
        let dead = numa_node("dead", "4-7");
        let a: Vm = Resource::new("a", dedicated_spec(3, Some(dead.id), PowerState::Running));
        let b: Vm = Resource::new("b", dedicated_spec(2, Some(dead.id), PowerState::Running));
        let inv = Inventory {
            nodes: vec![n1.clone()],
            vms: vec![a.clone(), b.clone()],
            ..Inventory::default()
        };
        let mut assign = Assign::default();
        assign.unplace(a.id);
        assign.unplace(b.id);
        assert!(vm_fits(&b, &inv, &n1, &assign).is_ok());
        assign.place(a.id, n1.id);
        assert_eq!(
            vm_fits(&b, &inv, &n1, &assign),
            Err(
                r#"node "n1" has 1 free dedicated CPUs on host NUMA node 0; the VM needs 2 on one"#
                    .into()
            )
        );
        assert!(replica_fits_with(&b, &inv, &n1, &assign).is_err());
    }

    /// 도는 VM을 옮길 때는 켤 때 기록한 모양을 대상에 맞춘다(`fit_fixed`): 대상의 전용 CPU가 모자라면 그 까닭이고, 그
    /// 노드로 오는 다른 마이그레이션의 몫도 센다. 다른 노드가 모두 막으면 비우기가 그 첫 까닭을 보인다.
    #[test]
    fn migrations_fit_the_recorded_shape() {
        let n1 = numa_node("n1", "4-7");
        let n2 = numa_node("n2", "6-7");
        let n3 = numa_node("n3", "4-7");
        let mut inv = Inventory {
            nodes: vec![n1.clone(), n2.clone(), n3.clone()],
            ..Inventory::default()
        };
        let mut a: Vm = Resource::new("a", dedicated_spec(2, None, PowerState::Stopped));
        started_on(&mut a, &n1, &inv);
        // 기록 뒤 스펙을 3 vCPU로 바꿔도(보류) 옮기기는 기록(2)으로 본다.
        a.spec.cpu.cores = 3;
        inv.vms.push(a.clone());
        assert_eq!(migration_fits(&a, &inv, &n2, &[]), Ok(()));
        assert_eq!(numa_receives(&a, &inv, &n2), Ok(()));
        // 같은 2 vCPU VM이 n2로 옮겨 가는 중이면 n2에 자리가 없다.
        let mut b: Vm = Resource::new("b", dedicated_spec(2, None, PowerState::Stopped));
        started_on(&mut b, &n3, &inv);
        b.status.migration = Some(orbivisor_types::vm::MigrationStatus {
            node: n2.id,
            task: Uuid::nil(),
            disks: Vec::new(),
        });
        inv.vms.push(b);
        assert_eq!(
            numa_receives(&a, &inv, &n2),
            Err(
                r#"node "n2" has 0 free dedicated CPUs on host NUMA node 0; the VM needs 2 on one"#
                    .into()
            )
        );
        assert!(migration_fits(&a, &inv, &n2, &[]).is_err());
        // n3는 b가 떠나는 중이라 아직 잡혀 있고(4-5) 6-7이 남는다.
        assert_eq!(migration_fits(&a, &inv, &n3, &[]), Ok(()));
        let mut full3 = n3.clone();
        full3.spec.host_resources.as_mut().unwrap().dedicated_cpus = "4-5".parse().unwrap();
        inv.nodes = vec![n1.clone(), n2.clone(), full3];
        assert_eq!(
            blocks_every_move(&a, &inv, n1.id),
            Some(MoveBlocked {
                code: "numa",
                params: BTreeMap::from([("node".into(), "n2".into())]),
                message:
                    r#"node "n2" has 0 free dedicated CPUs on host NUMA node 0; the VM needs 2 on one"#
                        .into(),
            })
        );
    }

    /// hugepages: 크기 풀이 없는 노드는 빼고, 보통 메모리(`free_memory_mib`)는 풀을 빼고 hugepages VM을 세지 않는다.
    #[test]
    fn hugepages_need_a_pool_and_leave_small_memory_alone() {
        let n1 = numa_node("n1", "");
        let mut big = spec(1024, None, PowerState::Stopped);
        big.hugepages = Some(numa::PageSize::Size1G);
        let inv = Inventory {
            nodes: vec![n1.clone()],
            ..Inventory::default()
        };
        assert_eq!(
            node_fits(&big, &inv, &n1),
            Err(r#"node "n1" has no 1G hugepages"#.into())
        );
        let mut small = spec(1024, Some(n1.id), PowerState::Running);
        small.hugepages = Some(numa::PageSize::Size2M);
        let mut inv = inv;
        assert_eq!(small_memory_mib(&n1), 16384 - 1024);
        assert_eq!(inv.free_memory_mib(&n1, Uuid::nil()), 16384 - 1024);
        inv.vms.push(Resource::new("hp", small.clone()));
        inv.vms.push(Resource::new(
            "plain",
            spec(2048, Some(n1.id), PowerState::Running),
        ));
        assert_eq!(inv.free_memory_mib(&n1, Uuid::nil()), 16384 - 1024 - 2048);
        // 풀(1 GiB)은 이미 다 잡혔다.
        let mut more = spec(2, None, PowerState::Stopped);
        more.hugepages = Some(numa::PageSize::Size2M);
        assert_eq!(
            node_fits(&more, &inv, &n1),
            Err(
                r#"node "n1" has 0 free 2M hugepages on host NUMA node 0; the VM needs 1 on one"#
                    .into()
            )
        );
        // 기록된 배치 없이 놓인 VM이 맞춰지지 않아도(이미 넘친 노드) 합계는 Raft 장부처럼 센다.
        let mut over = spec(2048, Some(n1.id), PowerState::Running);
        over.hugepages = Some(numa::PageSize::Size2M);
        inv.vms.retain(|v| v.name != "hp");
        inv.vms.push(Resource::new("over", over));
        assert_eq!(
            node_fits(&more, &inv, &n1),
            Err(r#"node "n1" would use 2050 of 1024 MiB of 2M hugepages"#.into())
        );
    }

    /// `pools`(크기 KiB, 수)의 풀이 노드 0에 있는 [`numa_node`]
    fn pool_node(name: &str, pools: serde_json::Value) -> Node {
        let mut n = numa_node(name, "");
        n.status.topology.as_mut().unwrap().nodes[0].hugepages =
            serde_json::from_value(pools).unwrap();
        n
    }

    /// 리뷰 2 N1: HA가 1G 풀만 있던 죽은 노드에서 2M 풀만 있는 n2로 옮기는 `any` VM은 옛 기록(1G)으로 세지 않는다. 먼저
    /// 놓인 VM은 스펙(2M)으로 맞춰 n2의 2M 풀에 센다.
    #[test]
    fn moved_any_vms_are_counted_by_their_spec_on_the_new_node() {
        let dead = pool_node(
            "dead",
            serde_json::json!([{"size_kib": 1048576, "total": 4}]),
        );
        let n2 = pool_node("n2", serde_json::json!([{"size_kib": 2048, "total": 512}]));
        let moved = |name: &str| {
            let mut s = spec(512, Some(dead.id), PowerState::Running);
            s.hugepages = Some(numa::PageSize::Any);
            let mut v: Vm = Resource::new(name, s);
            let mut hw = RunningHardware::legacy(&v.spec);
            hw.numa = Some(numa::ResolvedNuma {
                nodes: vec![numa::GuestNode {
                    sockets: vec![0],
                    memory_mib: 512,
                }],
                distances: Vec::new(),
                page: Some(numa::PageKind::Size1G),
                policy: Default::default(),
                thread_policy: None,
                emulator: None,
                memory: Some(numa::MemoryPolicy::Strict),
            });
            hw.host_placement = Some(numa::HostPlacement {
                node: dead.id,
                vcpus: Vec::new(),
                siblings: Default::default(),
                emulator: Default::default(),
                host_nodes: vec![0],
            });
            v.status.hardware = Some(hw);
            v
        };
        let (a, b) = (moved("a"), moved("b"));
        let inv = Inventory {
            nodes: vec![n2.clone()],
            vms: vec![a.clone(), b.clone()],
            ..Inventory::default()
        };
        let mut assign = Assign::default();
        assign.place(a.id, n2.id);
        assign.unplace(b.id);
        let topo = n2.status.topology.as_ref().unwrap();
        let sets = HostSets::new(None, topo);
        let (usage, total) = inv.host_usage(&n2, topo, &sets, b.id, &assign);
        assert_eq!(usage.pages.get(&(0, numa::PageKind::Size2M)), Some(&256));
        assert_eq!((total.any_mib, total.mib(numa::PageKind::Size1G)), (512, 0));
        assert_eq!(vm_fits(&b, &inv, &n2, &assign), Ok(()));
    }

    /// 리뷰 2 N9: `any` + 메모리 상한은 메모리 핫플러그로 켜는 노드에서만 2M이다. 1G 풀만 있는 노드는 virtio-mem이 없거나
    /// 미리 잡지 못하면 받는다.
    #[test]
    fn any_with_a_memory_maximum_fits_1g_where_memory_hotplug_is_off() {
        let mut want = spec(1024, None, PowerState::Stopped);
        want.hugepages = Some(numa::PageSize::Any);
        want.max_memory_mib = Some(4096);
        let mut n1 = pool_node("n1", serde_json::json!([{"size_kib": 1048576, "total": 4}]));
        for (caps, fits) in [
            (
                orbivisor_types::node::NodeHotplug {
                    cpu: true,
                    memory: true,
                    memory_prealloc: true,
                },
                false,
            ),
            (
                orbivisor_types::node::NodeHotplug {
                    cpu: true,
                    memory: true,
                    memory_prealloc: false,
                },
                true,
            ),
            (orbivisor_types::node::NodeHotplug::default(), true),
        ] {
            n1.status.hotplug = Some(caps);
            let inv = Inventory {
                nodes: vec![n1.clone()],
                ..Inventory::default()
            };
            assert_eq!(node_fits(&want, &inv, &n1).is_ok(), fits, "{caps:?}");
        }
    }

    // -------------------------------------------------------------------------------------------------------------
    // 계획 86: 오버커밋 한도(하나의 셈 — `Inventory::room`)
    // -------------------------------------------------------------------------------------------------------------

    fn limits(cpu_pct: u16, memory_pct: u16) -> Option<OvercommitSettings> {
        Some(OvercommitSettings {
            cpu_pct,
            memory_pct,
            ..Default::default()
        })
    }

    /// `cores` vCPU·`memory_mib`의 VM(노드에서 켜기로 됨)
    fn sized(name: &str, cores: u16, memory_mib: u32, node: &Node) -> Vm {
        let mut s = spec(memory_mib, Some(node.id), PowerState::Running);
        s.cpu.cores = cores;
        Resource::new(name, s)
    }

    /// 새로 켤 VM(노드 없음)
    fn wanted(cores: u16, memory_mib: u32) -> Vm {
        let mut s = spec(memory_mib, None, PowerState::Stopped);
        s.cpu.cores = cores;
        Resource::new("new", s)
    }

    /// 한도가 없으면 vCPU는 끝없고 메모리는 지금 셈, 있으면 할당 가능 − 켜기로 된 VM의 몫(꺼진 VM은 세지 않음)
    #[test]
    fn room_is_the_old_free_memory_without_limits_and_allocatable_minus_committed_with_them() {
        let n = node(8192);
        let mut off = sized("off", 4, 4096, &n);
        off.spec.power = PowerState::Stopped;
        let mut inv = Inventory {
            nodes: vec![n.clone()],
            vms: vec![sized("a", 3, 1024, &n), off],
            ..Inventory::default()
        };
        let none = Assign::default();
        let room = inv.room(&n, &[], &none);
        assert_eq!(
            (room.vcpus, room.memory_mib, room.allocatable),
            (i64::MAX, 7168, None)
        );
        assert_eq!(inv.free_memory_mib(&n, Uuid::nil()), 7168);
        inv.limits = limits(400, 100);
        let room = inv.room(&n, &[], &none);
        // 4 스레드 × 4 = 16 vCPU − 3, 8192 × 1.0 − 1024
        assert_eq!((room.vcpus, room.memory_mib), (13, 7168));
        assert_eq!(room.allocatable.unwrap().vcpus, 16);
        inv.limits = limits(125, 50);
        let room = inv.room(&n, &[], &none);
        // floor(4 × 1.25) = 5 − 3, 4096 − 1024
        assert_eq!((room.vcpus, room.memory_mib), (2, 3072));
        // 같은 답: 표가 있는 덮어쓰기
        assert_eq!(inv.room(&n, &[], &Assign::indexed(&inv)), room);
    }

    /// 경계: 한도와 같으면 들고, 하나 넘으면 노드 조건이 그 노드를 뺀다(까닭 글). 메모리도 같다.
    #[test]
    fn fits_refuses_nodes_over_the_vcpu_or_memory_limit_at_the_boundary() {
        let n = node(8192);
        let inv = Inventory {
            nodes: vec![n.clone()],
            vms: vec![sized("a", 2, 4096, &n)],
            limits: limits(100, 100),
            ..Inventory::default()
        };
        let none = Assign::default();
        assert_eq!(vm_fits(&wanted(2, 4096), &inv, &n, &none), Ok(()));
        let err = vm_fits(&wanted(3, 512), &inv, &n, &none).unwrap_err();
        assert_eq!(
            err,
            r#"node "n" has 2 of 4 allocatable vCPUs left (2 used; 4 shared threads × 1.0); the VM needs 3 vCPUs"#
        );
        let err = vm_fits(&wanted(1, 4097), &inv, &n, &none).unwrap_err();
        assert_eq!(
            err,
            r#"node "n" has 4096 of 8192 MiB allocatable memory left (4096 MiB used; 8192 MiB normal memory × 1.0); the VM needs 4097 MiB"#
        );
        let refusal = room_starts(&wanted(3, 512), &inv, &n).unwrap_err();
        assert_eq!(refusal.code(), "overcommit_cpu");
        assert_eq!(
            room_starts(&wanted(1, 9000), &inv, &n).unwrap_err().code(),
            "overcommit_memory"
        );
        // 스케줄러도 그 노드를 고르지 않는다.
        assert_eq!(schedule(&wanted(3, 512), &inv), Err(NoNode));
        // 한도가 없으면 넘쳐도 놓는다(옛 동작).
        let old = Inventory {
            limits: None,
            ..inv.clone()
        };
        assert_eq!(schedule(&wanted(30, 50_000), &old), Ok(n.id));
    }

    /// 계획 147: 호스트 예약(자동 — 8 GiB 노드는 1,433 MiB)은 남은 자리에서 빠지고, 한도의 거절 글이 예약을 말한다. 예약을
    /// 넘은 노드(도는 VM은 그대로)는 새 켜기를 받지 않고, 예약 0은 옛 셈이다.
    #[test]
    fn the_host_reserve_comes_out_of_the_room_and_refusals_name_it() {
        let mut n = node(8192);
        n.spec.host_resources = None;
        let none = Assign::default();
        let mut inv = Inventory {
            nodes: vec![n.clone()],
            limits: limits(100, 100),
            ..Inventory::default()
        };
        assert_eq!(inv.room(&n, &[], &none).memory_mib, 8192 - 1433);
        assert_eq!(vm_fits(&wanted(1, 6759), &inv, &n, &none), Ok(()));
        let err = vm_fits(&wanted(1, 6760), &inv, &n, &none).unwrap_err();
        assert_eq!(
            err,
            r#"node "n" has 6759 of 6759 MiB allocatable memory left (0 MiB used; (8192 MiB normal memory − 1433 MiB host reserve) × 1.0); the VM needs 6760 MiB"#
        );
        assert_eq!(
            room_starts(&wanted(1, 6760), &inv, &n).unwrap_err().code(),
            "overcommit_memory"
        );
        // HA 비상 천장도 예약을 넘지 않는다.
        let refusal = inv
            .room_check_as(
                &n,
                RoomNeed {
                    vcpus: 0,
                    memory_mib: 6760,
                    guaranteed_mib: 0,
                },
                &[],
                &none,
                Admission::Failover,
            )
            .unwrap_err();
        assert!(refusal.failover);
        // 예약을 넘어 도는 VM(예약이 생기기 전에 켠 것): 노드는 넘침(음수)이고 새 켜기는 거절이다.
        inv.vms = vec![sized("big", 1, 7000, &n)];
        assert_eq!(inv.room(&n, &[], &none).memory_mib, 6759 - 7000);
        assert_eq!(
            room_starts(&wanted(1, 128), &inv, &n).unwrap_err().code(),
            "overcommit_memory"
        );
        // 한도가 없어도 남은 메모리(옮기기·늘리기·HA 여유가 보는 것)에서 빠진다.
        let old = Inventory {
            limits: None,
            vms: Vec::new(),
            ..inv.clone()
        };
        assert_eq!(old.free_memory_mib(&n, Uuid::nil()), 6759);
        assert_eq!(reserve_note(&n), " (after its 1433 MiB host reserve)");
        // 예약 0이면 옛 셈 그대로
        let mut zero = n.clone();
        zero.spec.host_resources = Some(numa::HostResources {
            reserved_memory_mib: Some(0),
            ..Default::default()
        });
        assert_eq!(old.free_memory_mib(&zero, Uuid::nil()), 8192);
        assert_eq!(reserve_note(&zero), "");
    }

    /// 전용 CPU의 VM과 hugepages VM은 공유 vCPU·보통 메모리 몫에 들지 않고, 할당 가능도 전용 CPU·풀을 뺀 것이다.
    #[test]
    fn guaranteed_memory_stays_within_the_physical_memory() {
        let n = node(8192);
        let mut inv = Inventory {
            nodes: vec![n.clone()],
            vms: vec![sized("a", 1, 8192, &n)],
            limits: limits(400, 150),
            reclaim: true,
            ..Default::default()
        };
        let mut new = wanted(1, 4096);
        // 4096(8192의 절반) + 2048
        room_starts(&new, &inv, &n).unwrap();
        new.spec.memory_guarantee_mib = Some(4096);
        room_starts(&new, &inv, &n).unwrap();
        inv.vms[0].spec.memory_guarantee_mib = Some(4097);
        let refusal = room_starts(&new, &inv, &n).unwrap_err();
        assert_eq!(refusal.code(), "memory_guarantee");
        assert_eq!(
            refusal.to_string(),
            r#"node "n" has 4095 of 8192 MiB left to guarantee (4097 MiB guaranteed to other VMs; 8192 MiB normal memory − 0 MiB host reserve); the VM needs 4096 MiB guaranteed"#
        );
        let hint = overcommit_hint(&new, &inv, None).unwrap();
        assert!(
            hint.contains("4096 MiB guaranteed)")
                && hint.contains("4095 of 8192 MiB guaranteed left"),
            "{hint}"
        );
        // 미리 센 표로도 같고, HA 비상 복구는 막지 않는다.
        let assign = Assign::indexed(&inv);
        let check = |admission| {
            let need = RoomNeed::fits_start(&new.spec);
            inv.room_check_as(&n, need, &[new.id], &assign, admission)
        };
        assert_eq!(check(Admission::Normal).unwrap_err().left, 4095);
        check(Admission::Failover).unwrap();
        // 회수가 꺼져 있으면 보지 않는다.
        inv.reclaim = false;
        room_starts(&new, &inv, &n).unwrap();
    }

    #[test]
    fn dedicated_cpus_and_hugepages_are_never_overcommitted() {
        // CPU 0-7, 전용 0-3 → 공유 4; 2M 풀 512 = 1 GiB → 보통 15 GiB
        let mut n = numa_node("n1", "0-3");
        n.status.cpus = 8;
        let mut inv = Inventory {
            nodes: vec![n.clone()],
            limits: limits(100, 100),
            ..Inventory::default()
        };
        let mut dedicated = Resource::new("d", dedicated_spec(2, Some(n.id), PowerState::Running));
        started_on(&mut dedicated, &n, &inv);
        let mut hp = spec(512, Some(n.id), PowerState::Running);
        hp.hugepages = Some(numa::PageSize::Size2M);
        inv.vms = vec![dedicated, Resource::new("hp", hp)];
        let room = inv.room(&n, &[], &Assign::default());
        assert_eq!(room.allocatable.unwrap().vcpus, 4);
        assert_eq!(room.allocatable.unwrap().memory_mib, 16384 - 1024);
        // 전용 VM의 vCPU와 hugepages VM의 메모리는 빠진다: 공유 vCPU는 hugepages VM의 1, 보통 메모리는 전용 VM의 512
        assert_eq!((room.vcpus, room.memory_mib), (3, 16384 - 1024 - 512));
        // 공유 3 vCPU는 들고, 넷은 안 든다(전용 CPU가 비어 있어도).
        assert_eq!(
            vm_fits(&wanted(3, 512), &inv, &n, &Assign::default()),
            Ok(())
        );
        assert!(vm_fits(&wanted(4, 512), &inv, &n, &Assign::default()).is_err());
        // 전용 VM은 비율과 무관하게 NUMA 맞춤만 본다.
        let more = Resource::new("d2", dedicated_spec(2, None, PowerState::Stopped));
        assert_eq!(vm_fits(&more, &inv, &n, &Assign::default()), Ok(()));
    }

    /// 마이그레이션 중인 VM은 원본과 대상 둘 다에서 센다(한도의 셈만 — 한도 없는 지금 셈은 원본만).
    #[test]
    fn a_migrating_vm_counts_on_both_nodes() {
        let (a, b) = (node(8192), node(8192));
        let mut moving = sized("m", 2, 2048, &a);
        moving.status.migration = Some(orbivisor_types::vm::MigrationStatus {
            node: b.id,
            task: Uuid::nil(),
            disks: Vec::new(),
        });
        let mut inv = Inventory {
            nodes: vec![a.clone(), b.clone()],
            vms: vec![moving],
            limits: limits(100, 100),
            ..Inventory::default()
        };
        for indexed in [false, true] {
            let assign = if indexed {
                Assign::indexed(&inv)
            } else {
                Assign::default()
            };
            for n in [&a, &b] {
                let room = inv.room(n, &[], &assign);
                assert_eq!((room.vcpus, room.memory_mib), (2, 6144), "{indexed}");
            }
            // 덮어쓰기가 원본에만 두면 대상은 빈다.
            let mut here = assign.clone();
            here.place(inv.vms[0].id, a.id);
            assert_eq!(inv.room(&b, &[], &here).vcpus, 4);
            assert_eq!(inv.room(&a, &[], &here).vcpus, 2);
            // skip
            assert_eq!(inv.room(&b, &[inv.vms[0].id], &assign).vcpus, 4);
        }
        inv.limits = None;
        assert_eq!(inv.room(&b, &[], &Assign::default()).memory_mib, 8192);
        assert_eq!(inv.room(&a, &[], &Assign::default()).memory_mib, 6144);
    }

    /// 노드 덮어쓰기는 그 노드의 한도만 바꾼다.
    #[test]
    fn node_overrides_change_only_their_node() {
        let (a, b) = (node(8192), node(8192));
        let mut l = limits(100, 100).unwrap();
        l.nodes.insert(
            b.id,
            orbivisor_types::overcommit::NodeOvercommit {
                cpu_pct: Some(400),
                memory_pct: None,
            },
        );
        let inv = Inventory {
            nodes: vec![a.clone(), b.clone()],
            limits: Some(l),
            ..Inventory::default()
        };
        let none = Assign::default();
        assert!(vm_fits(&wanted(8, 512), &inv, &a, &none).is_err());
        assert_eq!(vm_fits(&wanted(8, 512), &inv, &b, &none), Ok(()));
        assert_eq!(schedule(&wanted(8, 512), &inv), Ok(b.id));
    }

    /// 도는 VM을 옮길 때는 도는 크기(핫플러그로 늘린 메모리)까지 센다.
    #[test]
    fn migrations_need_room_for_the_running_size() {
        let (a, b) = (node(8192), node(8192));
        let mut vm = sized("m", 1, 1024, &a);
        let mut hw = RunningHardware::legacy(&vm.spec);
        hw.memory_mib = 6144;
        vm.status.hardware = Some(hw);
        vm.status.node = Some(a.id);
        let inv = Inventory {
            nodes: vec![a.clone(), b.clone()],
            vms: vec![vm.clone(), sized("x", 1, 4096, &b)],
            limits: limits(100, 100),
            ..Inventory::default()
        };
        let err = room_receives(&vm, &inv, &b).unwrap_err();
        assert_eq!(
            (err.code(), err.need, err.left),
            ("overcommit_memory", 6144, 4096)
        );
        assert!(migration_fits(&vm, &inv, &b, &[]).is_err());
    }

    /// HA 용량 예약은 한도가 있으면 할당 가능 메모리(보통 메모리 × 비율)와 보통 메모리 몫으로 센다.
    #[test]
    fn ha_reserve_counts_allocatable_memory_under_limits() {
        let (a, b) = (ha_node(8192), ha_node(8192));
        let mut inv = Inventory {
            nodes: vec![a.clone(), b.clone()],
            vms: vec![placed(4096, &a, true)],
            ..Inventory::default()
        };
        let settings = reserve(Some(HaReserve::Nodes(1)));
        let mut vm = placed(4096, &b, true);
        vm.spec.power = PowerState::Stopped;
        assert!(ha_capacity(&inv, &settings, &vm).is_ok());
        // ×0.5: 용량 8192, 예약 4096, 쓰는 4096 → 들지 않음
        inv.limits = limits(400, 50);
        let err = ha_capacity(&inv, &settings, &vm).unwrap_err();
        assert_eq!(
            (
                err.capacity_mib,
                err.reserve_mib,
                err.used_mib,
                err.need_mib
            ),
            (8192, 4096, 4096, 4096)
        );
        let check = reserve_check(&inv, HaReserve::Nodes(1));
        assert_eq!(
            (check.capacity_mib, check.used_mib, check.ok),
            (8192, 4096, true)
        );
    }

    /// 한도만 막을 때 가장 여유 있는 노드를 알린다. 다른 까닭(아키텍처)으로 막히면 알리지 않는다.
    #[test]
    fn overcommit_hints_name_the_node_with_most_room() {
        let (mut a, mut b) = (node(8192), node(8192));
        a.name = "a".into();
        b.name = "b".into();
        let inv = Inventory {
            nodes: vec![a.clone(), b.clone()],
            vms: vec![sized("x", 3, 1024, &a), sized("y", 2, 1024, &b)],
            limits: limits(100, 100),
            ..Inventory::default()
        };
        let hint = overcommit_hint(&wanted(4, 512), &inv, None).unwrap();
        assert_eq!(
            hint,
            r#"no node has room for VM "new" within the overcommit limits (it needs 4 vCPUs and 512 MiB); most room: node "b" with 2 of 4 vCPUs and 7168 of 8192 MiB left"#
        );
        let mut x86 = wanted(4, 512);
        x86.spec.machine = MachineType::Q35;
        assert_eq!(overcommit_hint(&x86, &inv, None), None);
        let old = Inventory {
            limits: None,
            ..inv.clone()
        };
        assert_eq!(overcommit_hint(&wanted(4, 512), &old, None), None);
    }

    /// 리뷰 M6: 묶음(비우기의 hard affinity 상대)은 몫을 합해 본다 — 구성원 하나는 들어도 묶음이 들지 않으면 그 까닭이고
    /// 글에 상대를 적는다.
    #[test]
    fn overcommit_hints_for_a_bundle_add_up_the_members() {
        let (mut a, mut b) = (node(8192), node(8192));
        a.name = "a".into();
        b.name = "b".into();
        let inv = Inventory {
            nodes: vec![a.clone(), b.clone()],
            vms: vec![
                sized("web", 2, 512, &a),
                sized("db", 2, 512, &a),
                sized("y", 1, 1024, &b),
            ],
            limits: limits(100, 100),
            ..Inventory::default()
        };
        let bundle = vec![inv.vms[0].clone(), inv.vms[1].clone()];
        assert_eq!(
            overcommit_bundle_hint(&bundle, &inv, Some(a.id))
                .unwrap()
                .message,
            r#"no node has room for VM "web" and its affinity partners "db" within the overcommit limits (together they need 4 vCPUs and 1024 MiB); most room: node "b" with 3 of 4 vCPUs and 7168 of 8192 MiB left"#
        );
        // 하나만이면 든다 — 한도 까닭이 아니다(그 VM 혼자의 글).
        assert!(room_receives(&bundle[0], &inv, &b).is_ok());
    }

    // ---------------------------------------------------------------------------------------------------------
    // 계획 94-3: GPU·노드 그룹 단계
    // ---------------------------------------------------------------------------------------------------------

    use orbivisor_types::gpu::{
        GpuDevice, GpuIsolation, GpuMode, GpuRequest, GpuSelector, NodeGroupStatus, Reserve,
    };

    /// 기능 `gpu`를 알리고 격리된 A100(`20b5`) `count`개를 가진 노드
    fn gpu_node(name: &str, memory_mib: u64, count: u8) -> Node {
        let mut n = node(memory_mib);
        n.name = name.into();
        n.status.features = vec![GPU.into()];
        n.status.gpus = Some(NodeGpus {
            devices: (0..count)
                .map(|i| GpuDevice {
                    address: format!("0000:4{i}:00.0"),
                    vendor_id: "10de".into(),
                    device_id: "20b5".into(),
                    iommu_group: Some(u32::from(i)),
                    isolation: GpuIsolation::Isolated,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        });
        n
    }

    fn a100_pool() -> GpuPool {
        Resource::new(
            "a100",
            GpuPoolSpec {
                mode: GpuMode::Passthrough,
                select: Some(GpuSelector {
                    vendor_id: "10de".into(),
                    device_ids: vec!["20b5".into()],
                    ..Default::default()
                }),
                devices: vec![],
                vgpu_types: vec![],
                mig_layout: vec![],
                allowed_folders: vec![],
                description: None,
                enabled: true,
            },
        )
    }

    fn gpu_spec(memory_mib: u32, node: Option<Uuid>, power: PowerState) -> VmSpec {
        VmSpec {
            gpus: vec![GpuRequest::new("a100")],
            ..spec(memory_mib, node, power)
        }
    }

    fn node_group(name: &str, members: &[&str], reserve: Option<Reserve>) -> NodeGroup {
        let mut g: NodeGroup = Resource::new(
            name,
            NodeGroupSpec {
                nodes: members.iter().map(|m| m.to_string()).collect(),
                reserve,
                ..Default::default()
            },
        );
        g.status = NodeGroupStatus {
            overlaps: vec![],
            members: members.iter().map(|m| m.to_string()).collect(),
        };
        g
    }

    fn gpu_reserve(mode: Strictness) -> Option<Reserve> {
        Some(Reserve {
            for_: ReserveFor::Gpu,
            mode,
            weight: 80,
        })
    }

    fn in_group(mut spec: VmSpec, group: &str, mode: Strictness) -> VmSpec {
        spec.placement = Some(orbivisor_types::vm::VmPlacement {
            pinned: false,
            node_group: Some(group.into()),
            mode,
            trusted_host: false,
        });
        spec
    }

    /// 새 VM `me`를 노드 `n`에 켤 수 있는지(까닭 코드)
    fn fit_code(spec: &VmSpec, inv: &Inventory, n: &Node) -> Result<(), &'static str> {
        vm_fits_why(
            &Resource::new("me", spec.clone()),
            inv,
            n,
            &Assign::default(),
        )
        .map_err(|e| e.code())
    }

    /// 계획 94-5: GPU VM의 복제 대상 가운데 GPU 자리가 없는 노드마다 경고(막지 않음). GPU 청구가 없으면 없다.
    #[test]
    fn replication_targets_without_gpu_room_are_warned() {
        let g1 = gpu_node("g1", 8192, 1);
        let g2 = gpu_node("g2", 8192, 1);
        let mut c1 = node(8192);
        c1.name = "c1".into();
        let inv = Inventory {
            nodes: vec![g1.clone(), g2.clone(), c1.clone()],
            gpu_pools: vec![a100_pool()],
            ..Default::default()
        };
        let mut vm: Vm = Resource::new("train", gpu_spec(1024, Some(g1.id), PowerState::Running));
        vm.spec.replication = [g2.id, c1.id]
            .into_iter()
            .map(|node| orbivisor_types::replication::ReplicationTarget {
                node,
                schedule: "*/15".into(),
                pool: None,
            })
            .collect();
        let warnings = crate::vms::replica_gpu_warnings(&vm, &inv);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with("replication target node \"c1\" cannot run the VM's GPUs"),
            "{warnings:?}"
        );
        vm.spec.gpus.clear();
        assert!(crate::vms::replica_gpu_warnings(&vm, &inv).is_empty());
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(500))]

        /// 계획 94-5: 아무렇게나 켜고 끄고 꺼서 옮겨도(켤 노드와 옮길 노드는 [`vm_fits_why`]가 허락할 때만 — API와
        /// `vm-move-cold`의 검사, 못 들면 원래 노드에서 다시 켬) 어느 노드에서도 도는 GPU VM 청구가 장치 수를 넘지 않는다.
        #[test]
        fn random_cold_moves_never_overfill_gpu_nodes(
            ops in proptest::collection::vec((0usize..4, 0usize..4), 1..40)
        ) {
            let g1 = gpu_node("g1", 65536, 1);
            let g2 = gpu_node("g2", 65536, 2);
            let mut c1 = node(65536);
            c1.name = "c1".into();
            c1.status.features = vec![GPU.into()];
            let nodes = [g1, g2, c1];
            let mut inv = Inventory {
                nodes: nodes.to_vec(),
                gpu_pools: vec![a100_pool()],
                vms: (0..4)
                    .map(|i| {
                        Resource::new(format!("v{i}"), gpu_spec(1024, None, PowerState::Stopped))
                    })
                    .collect(),
                ..Default::default()
            };
            for (v, act) in ops {
                let vm = inv.vms[v].clone();
                if act == 3 {
                    // 끄기
                    inv.vms[v].spec.power = PowerState::Stopped;
                } else {
                    // 켜기(꺼졌으면) 또는 꺼서 옮기기: 먼저 끄고 대상 조건을 본다.
                    let source = vm.spec.node.filter(|_| vm.spec.power == PowerState::Running);
                    inv.vms[v].spec.power = PowerState::Stopped;
                    let target = &nodes[act];
                    let stopped = inv.vms[v].clone();
                    if vm_fits_why(&stopped, &inv, target, &Assign::default()).is_ok() {
                        inv.vms[v].spec.node = Some(target.id);
                        inv.vms[v].spec.power = PowerState::Running;
                    } else if let Some(source) = source {
                        inv.vms[v].spec.node = Some(source);
                        inv.vms[v].spec.power = PowerState::Running;
                    }
                }
                for n in &nodes {
                    let devices = n.status.gpus.as_ref().map_or(0, |g| g.devices.len());
                    let running = inv
                        .vms
                        .iter()
                        .filter(|v| {
                            v.spec.power == PowerState::Running && v.spec.node == Some(n.id)
                        })
                        .count();
                    proptest::prop_assert!(
                        running <= devices,
                        "{} runs {running} GPU VMs on {devices} devices",
                        n.name
                    );
                }
            }
        }
    }

    /// `fits` 표: GPU 자리 있음/없음(도는 VM의 할당·아직 장치 없는 청구가 자리를 씀), 기능 `gpu` 없는 노드, GPU 없는 노드,
    /// GPU VM 메모리는 오버커밋 없이(한도가 없어도·×1.5여도), VM 노드 그룹 hard/soft, 아끼기 hard/soft와 GPU VM.
    #[test]
    fn gpu_step_table() {
        let g1 = gpu_node("g1", 8192, 1);
        let mut old = gpu_node("old", 8192, 1);
        old.status.features.clear();
        let mut plain = node(8192);
        plain.name = "plain".into();
        plain.status.features = vec![GPU.into()];
        let base = Inventory {
            nodes: vec![g1.clone(), old.clone(), plain.clone()],
            gpu_pools: vec![a100_pool()],
            ..Default::default()
        };
        let want = gpu_spec(1024, None, PowerState::Running);
        let none = spec(1024, None, PowerState::Running);
        assert_eq!(fit_code(&want, &base, &g1), Ok(()));
        assert_eq!(fit_code(&want, &base, &old), Err("gpu_feature_missing"));
        assert_eq!(fit_code(&want, &base, &plain), Err("insufficient_gpu"));
        // GPU 청구가 없는 VM은 기능·GPU를 보지 않는다.
        assert_eq!(fit_code(&none, &base, &old), Ok(()));
        assert_eq!(fit_code(&none, &base, &plain), Ok(()));

        // 도는 VM의 할당이 자리를 쓴다(꺼지면 놓임).
        let mut taken = base.clone();
        let mut user: Vm = Resource::new("user", gpu_spec(1024, Some(g1.id), PowerState::Running));
        user.status.gpus = vec![GpuAssignment {
            pool: "a100".into(),
            profile: None,
            node: g1.id,
            address: "0000:40:00.0".into(),
            vgpu: None,
            mig: None,
        }];
        taken.vms.push(user.clone());
        let got = vm_fits_why(
            &Resource::new("me", want.clone()),
            &taken,
            &g1,
            &Assign::default(),
        );
        assert_eq!(
            got.unwrap_err().to_string(),
            "node g1: 0 of 1 GPU free in gpu pool a100 (1 in use)"
        );
        // 자기 자신(같은 id)의 할당은 세지 않는다.
        assert_eq!(vm_fits_why(&user, &taken, &g1, &Assign::default()), Ok(()));
        taken.vms[0].spec.power = PowerState::Stopped;
        assert_eq!(fit_code(&want, &taken, &g1), Ok(()));
        // 아직 장치 없는 청구(놓였으나 켜지 않음)도 자리를 쓴다.
        let mut pending = base.clone();
        pending.vms.push(Resource::new(
            "starting",
            gpu_spec(1024, Some(g1.id), PowerState::Running),
        ));
        assert_eq!(fit_code(&want, &pending, &g1), Err("insufficient_gpu"));
        // Assign이 그 VM을 다른 곳으로 옮기면 비었다.
        let mut away = Assign::default();
        away.place(pending.vms[0].id, plain.id);
        assert_eq!(
            vm_fits_why(&Resource::new("me", want.clone()), &pending, &g1, &away)
                .map_err(|e| e.code()),
            Ok(())
        );

        // GPU VM 메모리는 hard: 한도가 없어도 보통 메모리를 넘지 못한다(GPU 없는 VM은 옛 동작 그대로).
        let mut full = base.clone();
        full.vms.push(Resource::new(
            "big",
            spec(6144, Some(g1.id), PowerState::Running),
        ));
        let big = gpu_spec(4096, None, PowerState::Running);
        let got = vm_fits_why(
            &Resource::new("me", big.clone()),
            &full,
            &g1,
            &Assign::default(),
        );
        assert_eq!(
            got.unwrap_err().to_string(),
            "node \"g1\" has 2048 of 8192 MiB memory left without overcommit; a GPU VM pins its memory and needs 4096 MiB"
        );
        assert_eq!(
            fit_code(&spec(4096, None, PowerState::Running), &full, &g1),
            Ok(())
        );
        assert_eq!(
            fit_code(&gpu_spec(2048, None, PowerState::Running), &full, &g1),
            Ok(())
        );
        // 메모리 ×1.5 한도여도 GPU VM은 ×1.0
        full.limits = limits(400, 150);
        assert_eq!(fit_code(&big, &full, &g1), Err("overcommit_memory"));
        assert_eq!(
            fit_code(&spec(4096, None, PowerState::Running), &full, &g1),
            Ok(())
        );
        // 한도를 보지 않는 셈(`Unlimited`)은 GPU 메모리도 보지 않는다.
        assert!(
            vm_fits_admit(
                &Resource::new("me", big),
                &full,
                &g1,
                &Assign::default(),
                Admission::Unlimited
            )
            .is_ok()
        );

        // VM의 노드 그룹: hard는 밖 노드를 거르고, soft는 거르지 않는다(벌점은 placement).
        let mut grouped = base.clone();
        grouped.node_groups = vec![node_group("gpu", &["g1"], None)];
        let hard = in_group(none.clone(), "gpu", Strictness::Hard);
        assert_eq!(fit_code(&hard, &grouped, &g1), Ok(()));
        assert_eq!(fit_code(&hard, &grouped, &plain), Err("node_group"));
        let soft = in_group(none.clone(), "gpu", Strictness::Soft);
        assert_eq!(fit_code(&soft, &grouped, &plain), Ok(()));
        // 없는 그룹(hard)은 어디에도 놓지 않는다.
        let missing = in_group(none.clone(), "nope", Strictness::Hard);
        assert_eq!(fit_code(&missing, &grouped, &g1), Err("node_group"));

        // 아끼기 hard: GPU를 청하지 않는 VM은 그룹 노드에 놓이지 않는다. GPU VM은 된다. soft는 거르지 않는다.
        let mut reserved = base.clone();
        reserved.node_groups = vec![node_group("gpu", &["g1"], gpu_reserve(Strictness::Hard))];
        let got = vm_fits_why(
            &Resource::new("me", none.clone()),
            &reserved,
            &g1,
            &Assign::default(),
        );
        assert_eq!(
            got.unwrap_err().to_string(),
            "node \"g1\" is reserved by node group \"gpu\" for GPU VMs"
        );
        assert_eq!(fit_code(&none, &reserved, &plain), Ok(()));
        assert_eq!(fit_code(&want, &reserved, &g1), Ok(()));
        reserved.node_groups = vec![node_group("gpu", &["g1"], gpu_reserve(Strictness::Soft))];
        assert_eq!(fit_code(&none, &reserved, &g1), Ok(()));
    }

    /// 배치: GPU VM은 메모리가 더 적어도 GPU 노드로, 자리가 없으면 `InsufficientGpu`(무엇이 왜 모자란지). soft 아끼기는
    /// GPU 없는 VM을 다른 노드로 밀되(벌점 80 — 메모리보다 앞) 자리가 그 노드뿐이면 들인다. soft 노드 그룹도 같다.
    #[test]
    fn gpu_vms_go_to_gpu_nodes_and_reserve_steers_others() {
        let g1 = gpu_node("g1", 4096, 1);
        let mut plain = node(16384);
        plain.name = "plain".into();
        plain.status.features = vec![GPU.into()];
        let mut inv = Inventory {
            nodes: vec![g1.clone(), plain.clone()],
            gpu_pools: vec![a100_pool()],
            ..Default::default()
        };
        let want = gpu_spec(1024, None, PowerState::Running);
        assert_eq!(sched(&want, &inv), Ok(g1.id));
        let mut user: Vm = Resource::new("user", gpu_spec(1024, Some(g1.id), PowerState::Running));
        user.status.gpus = vec![GpuAssignment {
            pool: "a100".into(),
            profile: None,
            node: g1.id,
            address: "0000:40:00.0".into(),
            vgpu: None,
            mig: None,
        }];
        inv.vms.push(user);
        assert_eq!(
            sched(&want, &inv),
            Err(ScheduleError::InsufficientGpu(
                "no node has 1 free GPU in gpu pool a100 (g1: 1 in use; plain: no device of gpu pool a100 on this node)".into()
            ))
        );
        inv.vms.clear();

        // GPU 없는 VM: 메모리가 많은 plain이 먼저 — 아끼기가 없으면 그대로
        let none = spec(1024, None, PowerState::Running);
        let mut small = plain.clone();
        small.status.memory_mib = 2048;
        inv.nodes = vec![g1.clone(), small.clone()];
        assert_eq!(sched(&none, &inv), Ok(g1.id));
        inv.node_groups = vec![node_group("gpu", &["g1"], gpu_reserve(Strictness::Soft))];
        assert_eq!(sched(&none, &inv), Ok(small.id));
        let me: Vm = Resource::new("me", none.clone());
        assert_eq!(
            placement::soft_violations(&me, &g1, &inv, &Assign::default()),
            ["reserve:gpu"]
        );
        assert_eq!(
            placement::soft_penalty(&me, &g1, &inv, &Assign::default()),
            80
        );
        inv.nodes = vec![g1.clone()];
        assert_eq!(sched(&none, &inv), Ok(g1.id));
        inv.node_groups = vec![node_group("gpu", &["g1"], gpu_reserve(Strictness::Hard))];
        assert_eq!(sched(&none, &inv), Err(ScheduleError::NoNode));
        // GPU VM은 아끼기 그룹에 벌점 없이
        let gpu_me: Vm = Resource::new("me", want.clone());
        assert_eq!(
            placement::soft_penalty(&gpu_me, &g1, &inv, &Assign::default()),
            0
        );

        // soft 노드 그룹: 밖 노드는 벌점 50
        inv.nodes = vec![g1.clone(), small.clone()];
        inv.node_groups = vec![node_group("cold", &[&small.name], None)];
        let soft = in_group(none.clone(), "cold", Strictness::Soft);
        assert_eq!(sched(&soft, &inv), Ok(small.id));
        let me: Vm = Resource::new("me", soft);
        assert_eq!(
            placement::soft_violations(&me, &g1, &inv, &Assign::default()),
            ["node-group:cold"]
        );
    }

    /// 규칙 `node_group`과 HA 그룹 `node_group`은 노드 그룹의 상태 멤버를 본다.
    #[test]
    fn rules_and_ha_groups_use_node_group_members() {
        let (mut a, mut b) = (node(16384), node(4096));
        a.name = "a".into();
        b.name = "b".into();
        let mut inv = Inventory {
            nodes: vec![a.clone(), b.clone()],
            node_groups: vec![node_group("small", &["b"], None)],
            ..Default::default()
        };
        let none = spec(1024, None, PowerState::Running);
        assert_eq!(sched(&none, &inv), Ok(a.id));
        inv.rules = vec![Resource::new(
            "to-small",
            PlacementRuleSpec {
                kind: RuleKind::NodeAffinity,
                vms: vec!["me".into()],
                vm_tag: None,
                nodes: vec![],
                node_tag: None,
                weight: None,
                enabled: true,
                ha_may_violate: false,
                node_group: Some("small".into()),
            },
        )];
        assert_eq!(sched(&none, &inv), Ok(b.id));
        inv.node_groups[0].status.members.clear();
        assert_eq!(
            sched(&none, &inv),
            Err(ScheduleError::PlacementRule(vec!["to-small".into()]))
        );
        inv.rules.clear();
        inv.node_groups[0].status.members = vec!["b".into()];

        // HA 그룹: 멤버는 우선순위 0, restricted면 밖 노드는 안 됨
        for n in &mut inv.nodes {
            n.status.ha = Some(NodeHa {
                fencing: Fencing::Process,
                recover_after_secs: 7,
                fence_after_secs: None,
            });
        }
        inv.groups = vec![Resource::new(
            "ha",
            HaGroupSpec {
                nodes: vec![],
                node_group: Some("small".into()),
                restricted: true,
                nofailback: false,
            },
        )];
        let mut ha = none.clone();
        ha.ha = Some(VmHa {
            group: Some("ha".into()),
            ..Default::default()
        });
        let me: Vm = Resource::new("me", ha.clone());
        assert_eq!(placement::priority(&me, &inv.nodes[1], &inv), Some(0));
        assert_eq!(placement::priority(&me, &inv.nodes[0], &inv), None);
        assert_eq!(sched(&ha, &inv), Ok(b.id));
    }
}
