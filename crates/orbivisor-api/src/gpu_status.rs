//! GPU 상태 관리자(계획 94-3): 리더에서만 노드가 알린 GPU(`NodeStatus.gpus`)·노드 GPU 설정·VM 할당(`VmStatus.gpus`)·풀·노드
//! 그룹을 보고 노드 그룹 멤버(`NodeGroupStatus.members`)와 풀 상태(`GpuPoolStatus{nodes, capacity, warnings}`)를 셈해 바뀔
//! 때만 쓴다. 셈은 순수 함수 [`compute`]다 — 멤버는 [`members`], 장치의 풀은 [`owner`](겹치면 먼저 만든 풀이 갖고, 진
//! 풀에는 경고), 자리는 노드가 켤 때 쓰는 [`gpu_fits`]로 빈 노드에 하나씩 채워 센다.
//!
//! 2초마다 클러스터 revision이 바뀌었으면, 아니어도 30초마다 한 번 본다(계획 92 `SdnAutoKeeper`와 같은 틀).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use orbivisor_types::gpu::pool::owner_on;
use orbivisor_types::gpu::{
    GpuAssignment, GpuHost, GpuMode, GpuPool, GpuPoolSpec, GpuPoolStatus, GpuRequest, GpuVendor,
    GroupNode, NodeGroup, NodeGroupSpec, NodeGroupStatus, PoolCapacity, PoolNodeStatus, gpu_fits,
    members,
};
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::vm::{Vm, VmSpec};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::state::AppState;

/// 프로필 하나의 자리를 셀 때 한 노드에서 채워 보는 수의 상한(vGPU 형식 `max_instances` 합보다 넉넉히)
const MAX_FILL: u32 = 1024;

#[derive(Debug, Clone)]
pub struct GpuStatusKeeperConfig {
    /// 바뀜을 몰아 받는 간격(이 간격마다 revision이 바뀌었으면 다시 본다)
    pub tick: Duration,
    /// 바뀜이 없어도 다시 보는 간격
    pub full: Duration,
}

impl Default for GpuStatusKeeperConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(2),
            full: Duration::from_secs(30),
        }
    }
}

/// GPU 상태 반복 작업. 모든 노드에서 띄우고 리더인 노드에서만 일한다.
pub struct GpuStatusKeeper {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl GpuStatusKeeper {
    pub fn spawn(state: Arc<AppState>, config: GpuStatusKeeperConfig) -> Self {
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run(state, config, rx)),
        }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

async fn run(
    state: Arc<AppState>,
    config: GpuStatusKeeperConfig,
    mut shutdown: oneshot::Receiver<()>,
) {
    let mut interval = tokio::time::interval(config.tick);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let ticker = GpuStatusTicker::new(state.clone());
    // (마지막으로 본 revision, 그때)
    let mut last: Option<(u64, tokio::time::Instant)> = None;
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
        }
        let cluster = &state.cluster;
        if cluster.members().leader != Some(cluster.id()) {
            last = None;
            continue;
        }
        let revision = cluster.revision();
        if last.is_some_and(|(r, at)| r == revision && at.elapsed() < config.full) {
            continue;
        }
        if last.is_none() && cluster.read_barrier().await.is_err() {
            // 새 리더는 앞 커밋을 다 적용한 뒤에 본다.
            continue;
        }
        tokio::select! {
            _ = &mut shutdown => return,
            _ = Box::pin(ticker.tick_once()) => {
                last = Some((state.cluster.revision(), tokio::time::Instant::now()));
            }
        }
    }
}

/// 한 틱의 일(시험이 직접 부른다)
pub struct GpuStatusTicker {
    state: Arc<AppState>,
}

impl GpuStatusTicker {
    pub fn new(state: Arc<AppState>) -> Self {
        Self { state }
    }

    /// 리더면 한 번 셈해 바뀐 노드 그룹·풀 상태만 쓴다. 리더가 아니거나 읽지 못하면 아무것도 하지 않는다. 쓴 것이 있으면 참
    pub async fn tick_once(&self) -> bool {
        let cluster = &self.state.cluster;
        if cluster.members().leader != Some(cluster.id()) {
            return false;
        }
        let (Ok((_, groups)), Ok((_, pools))) = (
            cluster.list::<NodeGroupSpec>(),
            cluster.list::<GpuPoolSpec>(),
        ) else {
            return false;
        };
        // 그룹도 풀도 없으면(거의 모든 클러스터) 노드·VM을 읽지 않는다.
        if groups.is_empty() && pools.is_empty() {
            return false;
        }
        let (Ok((_, nodes)), Ok((_, vms))) = (cluster.list::<NodeSpec>(), cluster.list::<VmSpec>())
        else {
            return false;
        };
        let (mut group_status, pool_status) = compute(&nodes, &pools, &groups, &vms);
        // 계획 101 §3.3: 셀렉터·GPU 자동 멤버가 나중에 겹치게 된 공간 전용 그룹
        let dedicated: Vec<(&str, Uuid, Uuid)> = groups
            .iter()
            .filter_map(|g| {
                orbivisor_types::gpu::group::dedicated_folder(&g.spec)
                    .map(|f| (g.name.as_str(), g.id, f))
            })
            .collect();
        if dedicated.len() > 1
            && let Ok((_, folders)) = cluster.list::<orbivisor_types::folder::FolderSpec>()
        {
            let parents: BTreeMap<Uuid, Option<Uuid>> =
                folders.iter().map(|f| (f.id, f.spec.parent)).collect();
            let empty = BTreeSet::new();
            let member_sets: Vec<BTreeSet<String>> = dedicated
                .iter()
                .map(|(_, id, _)| {
                    group_status
                        .get(id)
                        .map(|s| s.members.iter().cloned().collect())
                        .unwrap_or_else(|| empty.clone())
                })
                .collect();
            let input: Vec<(&str, Uuid, &BTreeSet<String>)> = dedicated
                .iter()
                .zip(&member_sets)
                .map(|((name, _, f), m)| (*name, *f, m))
                .collect();
            let within = |a: Uuid, b: Uuid| orbivisor_types::folder::within(&parents, Some(a), b);
            let overlaps = orbivisor_types::gpu::group::dedicated_overlaps(&input, |a, b| {
                within(a, b) || within(b, a)
            });
            for (name, id, _) in &dedicated {
                if let (Some(st), Some(o)) = (group_status.get_mut(id), overlaps.get(name)) {
                    st.overlaps = o.iter().map(|s| s.to_string()).collect();
                }
            }
        }
        let mut wrote = false;
        for g in &groups {
            if let Some(next) = group_status.get(&g.id)
                && *next != g.status
            {
                match cluster.update_status::<NodeGroupSpec>(g.id, next).await {
                    Ok(_) => wrote = true,
                    Err(e) => tracing::warn!(group = %g.name, "writing node group status: {e}"),
                }
            }
        }
        for p in &pools {
            if let Some(next) = pool_status.get(&p.id)
                && *next != p.status
            {
                match cluster.update_status::<GpuPoolSpec>(p.id, next).await {
                    Ok(_) => wrote = true,
                    Err(e) => tracing::warn!(pool = %p.name, "writing gpu pool status: {e}"),
                }
            }
        }
        wrote
    }
}

/// 노드 그룹 멤버와 풀 상태를 셈한다(그룹 id → 상태, 풀 id → 상태). 풀 셀렉터의 `node_group`은 여기서 셈한 멤버로 본다.
pub fn compute(
    nodes: &[Node],
    pools: &[GpuPool],
    groups: &[NodeGroup],
    vms: &[Vm],
) -> (
    BTreeMap<Uuid, NodeGroupStatus>,
    BTreeMap<Uuid, GpuPoolStatus>,
) {
    let pool_refs: Vec<&GpuPool> = pools.iter().collect();
    let no_exclude: Vec<String> = Vec::new();
    let exclude = |n: &Node| -> Vec<String> {
        n.spec
            .gpu
            .as_ref()
            .map_or_else(|| no_exclude.clone(), |g| g.exclude.clone())
    };
    let excludes: Vec<Vec<String>> = nodes.iter().map(exclude).collect();
    let group_nodes: Vec<GroupNode<'_>> = nodes
        .iter()
        .zip(&excludes)
        .map(|(n, ex)| GroupNode {
            name: &n.name,
            labels: &n.labels,
            gpus: n.status.gpus.as_ref(),
            exclude: ex,
        })
        .collect();
    let mut group_status = BTreeMap::new();
    // 노드 이름 → 든 그룹
    let mut node_groups: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for g in groups {
        let found = members(&g.spec, &group_nodes, &pool_refs);
        for m in &found {
            if let Some(n) = nodes.iter().find(|n| &n.name == m) {
                node_groups
                    .entry(n.name.as_str())
                    .or_default()
                    .insert(g.name.clone());
            }
        }
        group_status.insert(
            g.id,
            NodeGroupStatus {
                overlaps: vec![],
                members: found.into_iter().collect(),
            },
        );
    }
    let none = BTreeSet::new();
    let mut sorted: Vec<(&Node, &Vec<String>)> = nodes.iter().zip(&excludes).collect();
    sorted.sort_by(|a, b| a.0.name.cmp(&b.0.name));
    let mut pool_status = BTreeMap::new();
    for p in pools {
        let mut status = GpuPoolStatus::default();
        let mut hosts = Vec::new();
        for (n, ex) in &sorted {
            let Some(gpus) = n.status.gpus.as_ref() else {
                continue;
            };
            let groups = node_groups.get(n.name.as_str()).unwrap_or(&none);
            let mut mine = Vec::new();
            for d in gpus.devices.iter().filter(|d| !ex.contains(&d.address)) {
                if !p.spec.matches(&n.name, groups, d) {
                    continue;
                }
                match owner_on(&pool_refs, &n.name, groups, gpus, d) {
                    Some(o) if o.id == p.id => mine.push(d),
                    Some(o) => status.warnings.push(format!(
                        "device {} on node {:?} also matches gpu pool {:?}, which was created first and owns it",
                        d.address, n.name, o.name
                    )),
                    None => {}
                }
            }
            if mine.is_empty() {
                continue;
            }
            let ready = n.status.online
                && gpus.error.is_none()
                && match p.spec.mode {
                    GpuMode::Passthrough => {
                        mine.iter().all(|d| d.driver.as_deref() == Some("vfio-pci"))
                    }
                    // NVIDIA는 vGPU 관리자, AMD·Intel은 장치가 형식(SR-IOV 몫·GVT-g)을 냄(계획 126)
                    GpuMode::Vgpu => mine.iter().all(|d| {
                        if d.vendor == GpuVendor::Nvidia {
                            gpus.nvidia.as_ref().is_some_and(|h| h.vgpu_manager)
                        } else {
                            d.vgpu_types.iter().any(|t| !t.mig_backed())
                        }
                    }),
                    GpuMode::Mig => mine
                        .iter()
                        .all(|d| d.mig.as_ref().is_some_and(|m| m.enabled)),
                };
            status.nodes.push(PoolNodeStatus {
                node: n.name.clone(),
                devices: mine.iter().map(|d| d.address.clone()).collect(),
                ready,
                error: gpus.error.clone(),
            });
            hosts.push(GpuHost {
                name: &n.name,
                gpus,
                groups,
                exclude: ex,
            });
        }
        for profile in profiles(p, &hosts) {
            let total = hosts
                .iter()
                .map(|h| fill(h, &pool_refs, &p.name, profile.as_deref()))
                .sum();
            let used = vms
                .iter()
                .flat_map(|v| &v.status.gpus)
                .filter(|a| a.pool == p.name && a.profile == profile)
                .count() as u32;
            status.capacity.push(PoolCapacity {
                profile,
                total,
                used,
            });
        }
        pool_status.insert(p.id, status);
    }
    (group_status, pool_status)
}

/// 풀의 프로필: passthrough는 없음 하나, vgpu는 허용 형식(없으면 풀 장치가 만들 수 있는 형식), mig는 배치의 프로필
fn profiles(p: &GpuPool, hosts: &[GpuHost<'_>]) -> Vec<Option<String>> {
    let names: BTreeSet<String> = match p.spec.mode {
        GpuMode::Passthrough => return vec![None],
        GpuMode::Mig => p.spec.mig_layout.iter().cloned().collect(),
        GpuMode::Vgpu if !p.spec.vgpu_types.is_empty() => {
            p.spec.vgpu_types.iter().cloned().collect()
        }
        GpuMode::Vgpu => hosts
            .iter()
            .flat_map(|h| &h.gpus.devices)
            .flat_map(|d| &d.vgpu_types)
            .map(|t| t.name.clone())
            .collect(),
    };
    names.into_iter().map(Some).collect()
}

/// 빈 노드 `host`에 프로필 `profile` 하나짜리 청구를 몇 개까지 줄 수 있는지([`gpu_fits`]로 하나씩 채움)
fn fill(host: &GpuHost<'_>, pools: &[&GpuPool], pool: &str, profile: Option<&str>) -> u32 {
    let mut want = GpuRequest::new(pool);
    want.profile = profile.map(str::to_string);
    let want = [want];
    let mut running: Vec<GpuAssignment> = Vec::new();
    for n in 0..MAX_FILL {
        match gpu_fits(host, pools, &running, &want, None) {
            Ok(picks) => running.extend(picks.iter().map(|p| p.assignment(Uuid::nil()))),
            Err(_) => return n,
        }
    }
    MAX_FILL
}

#[cfg(test)]
mod tests {
    use orbivisor_types::gpu::{
        GpuAuto, GpuDevice, GpuIsolation, GpuSelector, NodeGpuConfig, NodeGpus, VgpuType,
    };
    use orbivisor_types::resource::Resource;

    use super::*;

    fn device(address: &str, device_id: &str) -> GpuDevice {
        GpuDevice {
            address: address.into(),
            vendor_id: "10de".into(),
            device_id: device_id.into(),
            iommu_group: Some(1),
            isolation: GpuIsolation::Isolated,
            driver: Some("vfio-pci".into()),
            ..Default::default()
        }
    }

    fn node(name: &str, devices: Vec<GpuDevice>) -> Node {
        let mut n: Node = Resource::new(
            name,
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "a".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        n.status.online = true;
        if !devices.is_empty() {
            n.status.gpus = Some(NodeGpus {
                devices,
                ..Default::default()
            });
        }
        n
    }

    fn pool(name: &str, id: u128, mode: GpuMode, device_ids: &[&str]) -> GpuPool {
        let mut p: GpuPool = Resource::new(
            name,
            GpuPoolSpec {
                mode,
                select: Some(GpuSelector {
                    vendor_id: "10de".into(),
                    device_ids: device_ids.iter().map(|s| s.to_string()).collect(),
                    ..Default::default()
                }),
                devices: vec![],
                vgpu_types: vec![],
                mig_layout: vec![],
                allowed_folders: vec![],
                description: None,
                enabled: true,
            },
        );
        p.id = Uuid::from_u128(id);
        p
    }

    /// 그룹 멤버(손·레이블·GPU 자동), 풀의 노드·장치·준비·자리(쓴 것은 VM 할당), 겹친 장치는 먼저 만든 풀이 갖고 진 풀에
    /// 경고, 노드 설정의 제외 장치는 빠진다.
    #[test]
    fn computes_members_and_pool_capacity() {
        let mut a = node(
            "a",
            vec![
                device("0000:41:00.0", "20b5"),
                device("0000:42:00.0", "20b5"),
            ],
        );
        a.spec.gpu = Some(NodeGpuConfig {
            exclude: vec!["0000:42:00.0".into()],
            ..Default::default()
        });
        let mut b = node("b", vec![device("0000:41:00.0", "20b5")]);
        b.status.gpus.as_mut().unwrap().devices[0].driver = Some("nvidia".into());
        let mut c = node("c", vec![]);
        c.labels.insert("rack".into(), "r1".into());
        let first = pool("a100", 1, GpuMode::Passthrough, &["20b5"]);
        let second = pool("any", 2, GpuMode::Passthrough, &[]);
        let mut auto: NodeGroup = Resource::new(
            "gpu",
            NodeGroupSpec {
                auto_gpu: Some(GpuAuto { pool: None }),
                ..Default::default()
            },
        );
        auto.id = Uuid::from_u128(10);
        let mut mixed: NodeGroup = Resource::new(
            "mixed",
            NodeGroupSpec {
                nodes: vec!["z".into()],
                selector: Some("rack=r1".into()),
                ..Default::default()
            },
        );
        mixed.id = Uuid::from_u128(11);
        let spec: VmSpec = serde_json::from_value(serde_json::json!({
            "cpu": { "cores": 1 }, "memory_mib": 256, "machine": "virt"
        }))
        .unwrap();
        let mut vm: Vm = Resource::new("v", spec);
        vm.status.gpus = vec![GpuAssignment {
            pool: "a100".into(),
            profile: None,
            node: a.id,
            address: "0000:41:00.0".into(),
            vgpu: None,
            mig: None,
        }];
        let (groups, pools) = compute(
            &[c, b, a],
            &[second.clone(), first.clone()],
            &[auto, mixed],
            &[vm],
        );
        assert_eq!(groups[&Uuid::from_u128(10)].members, ["a", "b"]);
        assert_eq!(groups[&Uuid::from_u128(11)].members, ["c", "z"]);
        let s = &pools[&first.id];
        assert_eq!(
            s.nodes,
            vec![
                PoolNodeStatus {
                    node: "a".into(),
                    devices: vec!["0000:41:00.0".into()],
                    ready: true,
                    error: None,
                },
                PoolNodeStatus {
                    node: "b".into(),
                    devices: vec!["0000:41:00.0".into()],
                    ready: false,
                    error: None,
                },
            ]
        );
        assert_eq!(
            s.capacity,
            vec![PoolCapacity {
                profile: None,
                total: 2,
                used: 1,
            }]
        );
        assert!(s.warnings.is_empty(), "{:?}", s.warnings);
        let s = &pools[&second.id];
        assert!(s.nodes.is_empty());
        assert_eq!(s.capacity[0].total, 0);
        assert_eq!(s.warnings.len(), 2, "{:?}", s.warnings);
        assert!(
            s.warnings[0].contains("also matches gpu pool \"a100\""),
            "{:?}",
            s.warnings
        );
    }

    /// vgpu 풀의 자리는 프로필마다 `max_instances`를 채운 수다(허용 형식이 없으면 장치가 만들 수 있는 형식 모두).
    #[test]
    fn vgpu_capacity_counts_instances_per_profile() {
        let mut d = device("0000:41:00.0", "26b9");
        d.driver = Some("nvidia".into());
        d.vgpu_types = vec![
            VgpuType {
                id: "1".into(),
                name: "L40S-4Q".into(),
                framebuffer_mib: 4096,
                max_instances: 12,
                mig_profile: None,
                vfs: None,
            },
            VgpuType {
                id: "2".into(),
                name: "L40S-12Q".into(),
                framebuffer_mib: 12288,
                max_instances: 4,
                mig_profile: None,
                vfs: None,
            },
        ];
        let a = node("a", vec![d]);
        let p = pool("l40s", 1, GpuMode::Vgpu, &["26b9"]);
        let (_, pools) = compute(&[a], std::slice::from_ref(&p), &[], &[]);
        assert_eq!(
            pools[&p.id].capacity,
            vec![
                PoolCapacity {
                    profile: Some("L40S-12Q".into()),
                    total: 4,
                    used: 0,
                },
                PoolCapacity {
                    profile: Some("L40S-4Q".into()),
                    total: 12,
                    used: 0,
                },
            ]
        );
    }
}
