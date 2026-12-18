//! 노드 GPU 루프 `GpuKeeper`(계획 94-2, 설계 §4.2·§5.3·§5.4·§7.2): 시작할 때, 60초마다, GPU 풀·VM·노드가 바뀔 때 GPU를 찾고
//! (`orbivisor_driver::gpu::discover`), 풀 셀렉터로 이 노드 장치를 정해 묶기·VF·MIG를 맞춘 뒤 `NodeStatus.gpus`를 **바뀔 때만**
//! (모든 노드가 기능 `gpu`를 알릴 때만) 쓴다. 시작 때 한 번 남은 mdev·VF 형식을 치운다(`gpu-sweep`).
//!
//! - GPU가 없는 노드는 `gpus: None`이고 쓰지 않는다(상태 바이트·Raft 쓰기 그대로). sysfs 쓰기도 없다.
//! - sysfs 쓰기는 풀(또는 노드 설정 `vfs`)이 그 장치를 요구할 때만이고, VM이 쓰는 장치(`in_use_by`)는 건드리지 않는다.
//! - 묶은 장치는 `{state_dir}/bound`에 적어 두고, 풀에서 빠지면 그 장치만 원래 드라이버로 되돌린다(사람이 묶은 것은 그대로).
//! - 한 회차 내내 노드 GPU 잠금(`GpuAllocator::lock`, 94-4)을 잡아 켜기와 겹치지 않고, 켜는 중인 VM의 예약도 쓰는 것으로 센다.
//! - 벤더 VFIO PF의 형식 표(`{state_dir}/vgpu-types.json`)를 기억해 VF가 모두 차도 형식 목록·지금 형식을 잃지 않는다(94-4).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use orbivisor_cluster::Cluster;
use orbivisor_cluster::watch::{Watch, WatchEvent};
use orbivisor_driver::ceph::{Cmd, CommandRunner};
use orbivisor_driver::gpu::{
    MigOutcome, Nvml, SysWrite, VendorTypes, apply_mig_layout, bind_vfio, discover_with,
    restore_driver, set_numvfs, sweep,
};
use orbivisor_reconciler::GpuAllocator;
use orbivisor_reconciler::gpu_alloc::node_groups;
use orbivisor_types::gpu::{
    GpuIsolation, GpuMode, GpuPool, GpuPoolSpec, GpuVendor, NodeGpuConfig, NodeGpus,
    pool::owner_on, share_current,
};
use orbivisor_types::node::{GPU, NodeSpec};
use orbivisor_types::resource::Kind;
use orbivisor_types::vm::VmSpec;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::bootstrap;

/// 다시 찾는 간격
pub const REFRESH: Duration = Duration::from_secs(60);
/// NVIDIA SR-IOV VF를 켜고 끄는 스크립트(NVIDIA vGPU 안내서 — `sriov_numvfs`에 쓰지 않음)
pub const SRIOV_MANAGE: &str = "/usr/lib/nvidia/sriov-manage";

/// 노드 GPU 루프 설정
#[derive(Clone)]
pub struct GpuConfig {
    /// sysfs·procfs 뿌리(`{root}/sys`·`{root}/proc`, 실제 노드는 `/`)
    pub root: PathBuf,
    /// 묶은 장치 기록(`{data_dir}/gpu`)
    pub state_dir: PathBuf,
    pub nvml: Arc<dyn Nvml>,
    /// `nvidia-smi`·`sriov-manage`
    pub runner: Arc<dyn CommandRunner>,
    /// 노드 GPU 할당기(94-4): 회차마다 그 잠금을 잡고 켜는 중인 VM의 예약을 본다. 없으면(시험) 잠그지 않는다.
    pub alloc: Option<Arc<GpuAllocator>>,
    /// 감사 로그(계획 94-7): vfio 묶기 `node.gpu-bind`·MIG 배치 바꿈 `node.mig-layout`. 없으면(시험) 적지 않는다.
    pub audit: Option<Arc<orbivisor_api::audit::AuditLog>>,
}

/// 노드 GPU 루프 작업
pub struct GpuKeeper {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl GpuKeeper {
    pub fn spawn(cluster: Arc<Cluster>, config: GpuConfig) -> Self {
        let mut keeper = Keeper::new(cluster, config);
        let (shutdown, mut rx) = oneshot::channel();
        let me = keeper.cluster.id().0;
        let task = tokio::spawn(async move {
            let mut interval = tokio::time::interval(REFRESH);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut watch = None;
            loop {
                tokio::select! {
                    _ = &mut rx => return,
                    _ = interval.tick() => {}
                    () = changed(&mut watch, me) => {}
                }
                // 이 회차가 읽을 목록 뒤의 변경을 놓치지 않게 먼저 구독한다.
                if watch.is_none() {
                    watch = keeper
                        .cluster
                        .list::<GpuPoolSpec>()
                        .ok()
                        .and_then(|(revision, _)| keeper.cluster.watch(revision).ok());
                }
                tokio::select! {
                    _ = &mut rx => return,
                    () = keeper.round() => {}
                }
            }
        });
        Self { shutdown, task }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

/// GPU 풀·노드 그룹·VM·이 노드(`me` — GPU 설정)가 바뀔 때까지 기다린다. 구독이 끊기면 버리고 돌아가 새로 고친 뒤 다시
/// 구독한다.
async fn changed(watch: &mut Option<Watch>, me: Uuid) {
    let Some(w) = watch else {
        return std::future::pending().await;
    };
    loop {
        match w.next().await {
            Ok(WatchEvent::Put { kind, resource } | WatchEvent::Deleted { kind, resource, .. })
                if matches!(kind, Kind::GpuPool | Kind::NodeGroup | Kind::Vm)
                    || (kind == Kind::Node && resource.id == me) =>
            {
                return;
            }
            Ok(WatchEvent::Reset { .. }) | Err(_) => {
                *watch = None;
                return;
            }
            Ok(_) => {}
        }
    }
}

/// 한 회차에 필요한 것
struct Keeper {
    cluster: Arc<Cluster>,
    config: GpuConfig,
    /// 시작 때 치우기를 했다.
    swept: bool,
    /// 이 노드가 vfio-pci에 묶은 장치(`{state_dir}/bound`)
    bound: BTreeSet<String>,
    /// 벤더 VFIO PF의 형식 표(`{state_dir}/vgpu-types.json`)
    vendor_types: VendorTypes,
}

impl Keeper {
    fn new(cluster: Arc<Cluster>, config: GpuConfig) -> Self {
        let bound = std::fs::read_to_string(bound_file(&config.state_dir))
            .map(|t| t.lines().map(str::to_string).collect())
            .unwrap_or_default();
        let vendor_types = std::fs::read(types_file(&config.state_dir))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self {
            cluster,
            config,
            swept: false,
            bound,
            vendor_types,
        }
    }

    /// 찾기 → 치우기(처음 한 번) → 맞추기 → 바뀌었으면 쓰기
    async fn round(&mut self) {
        // 노드 GPU 잠금: 켜기가 vGPU를 만드는 사이 치우기·MIG 배치가 끼어들지 않는다.
        let alloc = self.config.alloc.clone();
        let guard = match &alloc {
            Some(a) => Some(a.lock().await),
            None => None,
        };
        let held: Vec<(Uuid, orbivisor_types::gpu::GpuAssignment)> = guard
            .iter()
            .flat_map(|g| g.held().iter())
            .flat_map(|(vm, gpus)| gpus.iter().map(move |a| (*vm, a.clone())))
            .collect();
        let me = self.cluster.id().0;
        let Ok(Some(node)) = self.cluster.get::<NodeSpec>(me) else {
            return;
        };
        let pools = match self.cluster.list::<GpuPoolSpec>() {
            Ok((_, p)) => p,
            Err(e) => {
                tracing::warn!(error = %e, "cannot read gpu pools");
                return;
            }
        };
        let vms = self
            .cluster
            .list::<VmSpec>()
            .map(|(_, v)| v)
            .unwrap_or_default();
        // VM 할당(이 노드): 장치 주소 → VM, mdev UUID·VF 주소
        let mut users: BTreeMap<String, Vec<Uuid>> = BTreeMap::new();
        let mut keep_mdev = BTreeSet::new();
        let mut keep_vf = BTreeSet::new();
        let records = vms
            .iter()
            .flat_map(|vm| vm.status.gpus.iter().map(move |a| (vm.id, a.clone())));
        for (vm, a) in records.chain(held).filter(|(_, a)| a.node == me) {
            users.entry(a.address.clone()).or_default().push(vm);
            if let Some(v) = &a.vgpu {
                keep_mdev.extend(v.uuid);
                if let Some(vf) = &v.vf {
                    users.entry(vf.clone()).or_default().push(vm);
                    keep_vf.insert(vf.clone());
                }
            }
        }
        let mut gpus = self.discover(&users).await;
        if !gpus.devices.is_empty() {
            let config = node.spec.gpu.clone().unwrap_or_default();
            let groups = node_groups(&self.cluster, &node.name);
            let pools: Vec<&GpuPool> = pools.iter().collect();
            let mut acted = false;
            if !self.swept {
                self.swept = true;
                let (pfs, vfs): (Vec<_>, Vec<_>) =
                    gpus.devices.iter().partition(|d| d.vf_of.is_none());
                let pfs: Vec<String> = pfs.into_iter().map(|d| d.address.clone()).collect();
                let vfs: Vec<String> = vfs.into_iter().map(|d| d.address.clone()).collect();
                acted |= self.log(
                    "gpu-sweep",
                    sweep(&self.config.root, &pfs, &vfs, &keep_mdev, &keep_vf),
                );
            }
            let (more, mig) = self
                .apply(&node.name, &groups, &config, &pools, &gpus)
                .await;
            acted |= more;
            if acted {
                gpus = self.discover(&users).await;
            }
            for (address, outcome) in mig {
                if let Some(m) = gpus
                    .devices
                    .iter_mut()
                    .find(|d| d.address == address)
                    .and_then(|d| d.mig.as_mut())
                {
                    m.reset_required |= outcome == MigOutcome::ResetRequired;
                    m.layout_pending = outcome == MigOutcome::LayoutPending;
                }
            }
        }
        let want = (!gpus.devices.is_empty()).then_some(gpus);
        if node.status.gpus == want || !crate::hardware::ready(&self.cluster, me, GPU) {
            return;
        }
        let written = bootstrap::update_node_status(&self.cluster, |status| {
            if status.gpus == want {
                return false;
            }
            status.gpus = want.clone();
            true
        })
        .await;
        if let Err(e) = written {
            tracing::warn!(error = format!("{e:#}"), "cannot record the node gpus");
        }
    }

    /// sysfs를 읽고(막히는 일이라 따로 둔 스레드에서) VM 사용을 채운다.
    async fn discover(&mut self, users: &BTreeMap<String, Vec<Uuid>>) -> NodeGpus {
        let root = self.config.root.clone();
        let nvml = self.config.nvml.clone();
        let mut known = self.vendor_types.clone();
        let found = tokio::task::spawn_blocking(move || {
            let gpus = discover_with(&root, nvml.as_ref(), &mut known);
            (gpus, known)
        })
        .await;
        let mut gpus = match found {
            Ok((g, known)) => {
                if known != self.vendor_types {
                    self.vendor_types = known;
                    self.save_types();
                }
                g
            }
            Err(e) => {
                tracing::warn!(error = %e, "gpu discovery panicked");
                return NodeGpus::default();
            }
        };
        for d in &mut gpus.devices {
            if let Some(vms) = users.get(&d.address) {
                d.in_use_by = vms.clone();
                d.in_use_by.sort();
                d.in_use_by.dedup();
            }
            // AMD·Intel SR-IOV vGPU(계획 126): VM이 VF를 쓰면 켜진 VF 수의 형식이 지금 형식이다.
            if d.vgpu_types.iter().any(|t| t.vfs.is_some()) {
                d.current_vgpu_type = share_current(d);
            }
        }
        gpus
    }

    /// 노드 설정 VF 수, 풀이 요구하는 묶기·MIG 배치, 풀에서 빠진 장치 되돌리기. (sysfs·명령을 바꿨는지, MIG 결과)
    async fn apply(
        &mut self,
        node: &str,
        groups: &BTreeSet<String>,
        config: &NodeGpuConfig,
        pools: &[&GpuPool],
        gpus: &NodeGpus,
    ) -> (bool, Vec<(String, MigOutcome)>) {
        let root = self.config.root.clone();
        let mut acted = false;
        let mut mig = Vec::new();
        for (address, want) in &config.vfs {
            let Some(d) = gpus.device(address) else {
                continue;
            };
            let Some(vfs) = d.vfs else { continue };
            // 계획 126: GIM PF의 VF 수는 GIM이 정하고, vgpu 풀이 가진 AMD·Intel PF의 VF 수는 VM을 켤 때 형식이 정한다
            // (준비 점검이 알림).
            let share_pool = (!config.exclude.contains(address))
                .then(|| owner_on(pools, node, groups, gpus, d))
                .flatten()
                .is_some_and(|p| p.spec.mode == GpuMode::Vgpu);
            if d.driver.as_deref() == Some("gim") || (share_pool && d.vendor != GpuVendor::Nvidia) {
                continue;
            }
            let busy = !d.in_use_by.is_empty()
                || gpus
                    .devices
                    .iter()
                    .any(|v| v.vf_of.as_deref() == Some(address) && !v.in_use_by.is_empty());
            if vfs.enabled == *want || busy || *want > vfs.total {
                continue;
            }
            if d.vendor == GpuVendor::Nvidia {
                // NVIDIA는 수를 고르지 못한다 — 켜거나 끈다.
                if (*want > 0) != (vfs.enabled > 0) {
                    let flag = if *want > 0 { "-e" } else { "-d" };
                    acted |= self.run(Cmd::new(SRIOV_MANAGE, &[flag, address])).await;
                }
            } else {
                acted |= self.log("sriov", set_numvfs(&root, address, *want));
            }
        }
        let nvml_index: BTreeMap<String, u32> = self
            .config
            .nvml
            .gpus()
            .unwrap_or_default()
            .into_iter()
            .map(|g| (g.address, g.index))
            .collect();
        for d in &gpus.devices {
            let pool = (!config.exclude.contains(&d.address))
                .then(|| owner_on(pools, node, groups, gpus, d))
                .flatten();
            let passthrough = pool.is_some_and(|p| p.spec.mode == GpuMode::Passthrough);
            let in_use = !d.in_use_by.is_empty();
            if !in_use && !passthrough && self.bound.contains(&d.address) {
                acted |= self.log(
                    "gpu-restore",
                    restore_driver(&root, &d.address, &d.functions),
                );
                self.bound.remove(&d.address);
                self.save_bound();
            }
            let Some(pool) = pool else { continue };
            match pool.spec.mode {
                GpuMode::Passthrough => {
                    // 그룹이 격리돼야 하고, 호스트 콘솔(boot_vga)은 묶지 않는다(점검이 경고).
                    if in_use
                        || d.isolation != GpuIsolation::Isolated
                        || d.boot_vga
                        || d.driver.as_deref() == Some("vfio-pci")
                    {
                        continue;
                    }
                    let bound = self.log("gpu-bind", bind_vfio(&root, &d.address, &d.functions));
                    if bound {
                        self.audit(
                            "node.gpu-bind",
                            node,
                            format!("{} -> vfio-pci (gpu pool {})", d.address, pool.name),
                        );
                    }
                    acted |= bound;
                    if self.bound.insert(d.address.clone()) {
                        self.save_bound();
                    }
                }
                // VM이 쓰면 apply_mig_layout이 바꾸지 않고 LayoutPending이다.
                GpuMode::Mig => {
                    let (Some(_), Some(index)) = (&d.mig, nvml_index.get(&d.address)) else {
                        continue;
                    };
                    match apply_mig_layout(
                        self.config.runner.as_ref(),
                        *index,
                        d,
                        &pool.spec.mig_layout,
                    )
                    .await
                    {
                        Ok(outcome) => {
                            let changed =
                                matches!(outcome, MigOutcome::Applied | MigOutcome::ResetRequired);
                            if changed {
                                self.audit(
                                    "node.mig-layout",
                                    node,
                                    format!("{} {:?} (gpu pool {})", d.address, outcome, pool.name),
                                );
                            }
                            acted |= changed;
                            mig.push((d.address.clone(), outcome));
                        }
                        Err(e) => tracing::warn!(
                            device = %d.address,
                            error = %e,
                            "cannot apply the MIG layout"
                        ),
                    }
                }
                // vGPU는 장치를 nvidia 드라이버에 둔다(만들기는 VM을 켤 때, 94-4).
                GpuMode::Vgpu => {}
            }
        }
        (acted, mig)
    }

    /// 노드 GPU 바꿈을 감사 로그에 적는다(대상은 노드).
    fn audit(&self, action: &str, node: &str, detail: String) {
        if let Some(audit) = &self.config.audit {
            let target = orbivisor_types::audit::AuditTarget {
                kind: "nodes".into(),
                key: node.into(),
            };
            audit.record(orbivisor_api::audit::system_entry(action, target, detail));
        }
    }

    /// sysfs 쓰기 결과를 남긴다. 무언가 썼으면 true.
    fn log(&self, what: &str, result: std::io::Result<Vec<SysWrite>>) -> bool {
        match result {
            Ok(writes) => {
                for (path, value) in &writes {
                    tracing::info!(what, path = %path, value = %value.trim(), "gpu sysfs write");
                }
                !writes.is_empty()
            }
            Err(e) => {
                tracing::warn!(what, error = %e, "gpu sysfs write failed");
                true
            }
        }
    }

    /// 명령을 돌린다. 돌렸으면(성공·실패 모두) true.
    async fn run(&self, cmd: Cmd) -> bool {
        match self.config.runner.run(&cmd).await {
            Ok(out) if out.success() => tracing::info!(command = %cmd.line(), "gpu command"),
            Ok(out) => tracing::warn!(
                command = %cmd.line(),
                stderr = %String::from_utf8_lossy(&out.stderr).trim(),
                "gpu command failed"
            ),
            Err(e) => tracing::warn!(command = %cmd.line(), error = %e, "gpu command failed"),
        }
        true
    }

    fn save_types(&self) {
        let path = types_file(&self.config.state_dir);
        let saved = std::fs::create_dir_all(&self.config.state_dir).and_then(|()| {
            std::fs::write(
                &path,
                serde_json::to_vec(&self.vendor_types).unwrap_or_default(),
            )
        });
        if let Err(e) = saved {
            tracing::warn!(path = %path.display(), error = %e, "cannot record the vgpu types");
        }
    }

    fn save_bound(&self) {
        let text: String = self.bound.iter().map(|a| format!("{a}\n")).collect();
        let path = bound_file(&self.config.state_dir);
        let saved = std::fs::create_dir_all(&self.config.state_dir)
            .and_then(|()| std::fs::write(&path, text));
        if let Err(e) = saved {
            tracing::warn!(path = %path.display(), error = %e, "cannot record bound gpus");
        }
    }
}

fn bound_file(state_dir: &Path) -> PathBuf {
    state_dir.join("bound")
}

fn types_file(state_dir: &Path) -> PathBuf {
    state_dir.join("vgpu-types.json")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use orbivisor_cluster::types::NodeId;
    use orbivisor_driver::ceph::{CmdOutput, FakeRunner};
    use orbivisor_driver::gpu::{FakeNvml, NoNvml, NvmlGpu};
    use orbivisor_types::gpu::{GpuAssignment, GpuSelector, MigInstance, MigState, NodeGpuConfig};
    use orbivisor_types::node::Node;
    use orbivisor_types::resource::Resource;
    use orbivisor_types::vm::Vm;

    use super::*;
    use crate::bootstrap::tests::single_node;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../orbivisor-driver/tests/fixtures")
            .join(format!("sysfs-{name}"))
    }

    /// 고정물을 쓰기 가능한 곳에 링크째 옮긴다.
    fn copy_tree(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let (src, dst) = (e.path(), to.join(e.file_name()));
            let kind = e.file_type().unwrap();
            if kind.is_symlink() {
                std::os::unix::fs::symlink(std::fs::read_link(&src).unwrap(), &dst).unwrap();
            } else if kind.is_dir() {
                copy_tree(&src, &dst);
            } else {
                std::fs::copy(&src, &dst).unwrap();
            }
        }
    }

    struct Setup {
        _dir: tempfile::TempDir,
        root: PathBuf,
        cluster: Arc<Cluster>,
        node: Uuid,
        runner: Arc<FakeRunner>,
        keeper: Keeper,
    }

    /// 한 노드 클러스터(`features`를 알림, 노드 GPU 설정 `gpu`)와 고정물 `fixture`(없으면 빈 뿌리)의 쓰기 가능한 복사본
    async fn setup(
        features: &[&str],
        fixture_name: Option<&str>,
        gpu: Option<NodeGpuConfig>,
        nvml: Arc<dyn Nvml>,
    ) -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, NodeId(node)) = single_node(&dir.path().join("cluster")).await;
        let cluster = Arc::new(cluster);
        let mut me: Node = Resource::new(
            "n1",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "h:8006".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu,
            },
        );
        me.id = node;
        me.status.features = features.iter().map(|f| f.to_string()).collect();
        cluster.create(&me).await.unwrap();
        let root = dir.path().join("root");
        match fixture_name {
            Some(f) => copy_tree(&fixture(f), &root),
            None => std::fs::create_dir_all(&root).unwrap(),
        }
        let runner = Arc::new(FakeRunner::new());
        let keeper = Keeper::new(
            cluster.clone(),
            GpuConfig {
                root: root.clone(),
                state_dir: dir.path().join("state"),
                nvml,
                runner: runner.clone(),
                alloc: None,
                audit: None,
            },
        );
        Setup {
            _dir: dir,
            root,
            cluster,
            node,
            runner,
            keeper,
        }
    }

    impl Setup {
        /// (revision, 노드 상태 JSON)
        fn stored(&self) -> (u64, String) {
            let me = self.cluster.get::<NodeSpec>(self.node).unwrap().unwrap();
            (me.revision, serde_json::to_string(&me.status).unwrap())
        }

        fn gpus(&self) -> Option<NodeGpus> {
            self.cluster
                .get::<NodeSpec>(self.node)
                .unwrap()
                .unwrap()
                .status
                .gpus
        }

        fn read(&self, rel: &str) -> String {
            std::fs::read_to_string(self.root.join(rel)).unwrap_or_default()
        }

        async fn pool(&self, name: &str, mode: GpuMode, device_id: &str, mig_layout: &[&str]) {
            let pool = GpuPool::new(
                name,
                GpuPoolSpec {
                    mode,
                    select: Some(GpuSelector {
                        vendor_id: "10de".into(),
                        device_ids: vec![device_id.into()],
                        ..Default::default()
                    }),
                    devices: vec![],
                    vgpu_types: vec![],
                    mig_layout: mig_layout.iter().map(|s| s.to_string()).collect(),
                    allowed_folders: vec![],
                    description: None,
                    enabled: true,
                },
            );
            self.cluster.create(&pool).await.unwrap();
        }

        /// 이 노드에서 `address`를 쓰는 VM
        async fn vm_on(&self, address: &str) -> Uuid {
            let mut vm: Vm = Resource::new(
                "gpu-vm",
                serde_json::from_value(serde_json::json!({
                    "cpu": {"cores": 1}, "memory_mib": 512, "machine": "q35"
                }))
                .unwrap(),
            );
            vm.status.gpus = vec![GpuAssignment {
                pool: "p".into(),
                profile: None,
                node: self.node,
                address: address.into(),
                vgpu: None,
                mig: None,
            }];
            self.cluster.create(&vm).await.unwrap();
            vm.id
        }
    }

    /// GPU 없는 노드(macOS·위트니스·GPU 없는 Linux): 회차를 몇 번 돌려도 노드 상태 바이트·revision이 그대로다.
    #[tokio::test]
    async fn no_gpu_node_changes_nothing() {
        let mut s = setup(&[GPU], None, None, Arc::new(NoNvml)).await;
        s.pool("pt", GpuMode::Passthrough, "24b0", &[]).await;
        let before = s.stored();
        for _ in 0..3 {
            s.keeper.round().await;
        }
        assert_eq!(s.stored(), before);
        assert_eq!(s.gpus(), None);
        assert!(s.runner.calls().is_empty());
        // 뿌리에 아무것도 쓰지 않았다.
        assert_eq!(std::fs::read_dir(&s.root).unwrap().count(), 0);
    }

    /// 찾은 GPU를 한 번 쓰고, 같으면 다시 쓰지 않는다. 기능 `gpu`를 모르는 노드가 있으면 쓰지 않는다.
    #[tokio::test]
    async fn writes_gpus_only_when_changed() {
        let mut old = setup(&[GPU], Some("shared-group"), None, Arc::new(NoNvml)).await;
        // 기능 `gpu`를 모르는 다른 노드
        let other: Node = Resource::new(
            "n2",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "h2:8006".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        old.cluster.create(&other).await.unwrap();
        let before = old.stored();
        old.keeper.round().await;
        assert_eq!(old.stored(), before, "a node without the gpu feature");

        let mut s = setup(&[GPU], Some("shared-group"), None, Arc::new(NoNvml)).await;
        s.keeper.round().await;
        let (rev, _) = s.stored();
        let gpus = s.gpus().expect("written");
        assert_eq!(gpus.devices.len(), 2);
        s.keeper.round().await;
        assert_eq!(s.stored().0, rev, "unchanged");

        // VM이 장치를 쓰면 in_use_by가 바뀌어 다시 쓴다.
        let vm = s.vm_on("0000:02:00.0").await;
        s.keeper.round().await;
        let gpus = s.gpus().unwrap();
        assert_eq!(gpus.device("0000:02:00.0").unwrap().in_use_by, vec![vm]);
    }

    /// passthrough 풀: 격리된 장치(와 오디오 함수)만 vfio-pci에 묶고, 그룹을 나누는 장치·VM이 쓰는 장치는 건드리지 않는다.
    /// 풀이 사라지면 묶은 장치만 되돌린다.
    #[tokio::test]
    async fn passthrough_pool_binds_free_isolated_devices() {
        let mut s = setup(&[GPU], Some("shared-group"), None, Arc::new(NoNvml)).await;
        // 02:00.0을 nvidia에 묶인 것으로 바꾼다.
        let dev = s.root.join("sys/bus/pci/devices/0000:02:00.0");
        std::fs::remove_file(dev.join("driver")).unwrap();
        std::os::unix::fs::symlink("../../drivers/nvidia", dev.join("driver")).unwrap();
        s.pool("pt", GpuMode::Passthrough, "24b0", &[]).await;
        s.keeper.round().await;
        let o = |s: &Setup, a: &str| s.read(&format!("sys/bus/pci/devices/{a}/driver_override"));
        assert_eq!(o(&s, "0000:02:00.0"), "vfio-pci");
        assert_eq!(o(&s, "0000:02:00.1"), "", "already on vfio-pci");
        assert_eq!(s.read("sys/bus/pci/drivers/nvidia/unbind"), "0000:02:00.0");
        assert_eq!(s.read("sys/bus/pci/drivers_probe"), "0000:02:00.0");
        assert_eq!(o(&s, "0000:01:00.0"), "", "shared IOMMU group");
        assert_eq!(
            std::fs::read_to_string(s._dir.path().join("state/bound")).unwrap(),
            "0000:02:00.0\n"
        );

        // VM이 쓰면 건드리지 않는다.
        let mut busy = setup(&[GPU], Some("shared-group"), None, Arc::new(NoNvml)).await;
        let dev = busy.root.join("sys/bus/pci/devices/0000:02:00.0");
        std::fs::remove_file(dev.join("driver")).unwrap();
        std::os::unix::fs::symlink("../../drivers/nvidia", dev.join("driver")).unwrap();
        busy.pool("pt", GpuMode::Passthrough, "24b0", &[]).await;
        busy.vm_on("0000:02:00.0").await;
        busy.keeper.round().await;
        assert_eq!(
            busy.read("sys/bus/pci/devices/0000:02:00.0/driver_override"),
            ""
        );

        // 풀이 사라지면 묶은 장치(가짜 트리에서는 vfio-pci로 보이게 함)를 되돌린다.
        std::fs::remove_file(s.root.join("sys/bus/pci/devices/0000:02:00.0/driver")).unwrap();
        std::os::unix::fs::symlink(
            "../../drivers/vfio-pci",
            s.root.join("sys/bus/pci/devices/0000:02:00.0/driver"),
        )
        .unwrap();
        let (_, pools) = s.cluster.list::<GpuPoolSpec>().unwrap();
        s.cluster
            .delete::<GpuPoolSpec>(pools[0].id, None)
            .await
            .unwrap();
        s.keeper.round().await;
        assert_eq!(o(&s, "0000:02:00.0"), "\n");
        assert_eq!(
            s.read("sys/bus/pci/drivers/vfio-pci/unbind"),
            "0000:02:00.1"
        );
        assert!(
            std::fs::read_to_string(s._dir.path().join("state/bound"))
                .unwrap()
                .is_empty()
        );
    }

    fn a100_nvml(profiles: &[&str]) -> Arc<dyn Nvml> {
        Arc::new(FakeNvml {
            gpus: vec![NvmlGpu {
                index: 0,
                address: "0000:41:00.0".into(),
                name: "NVIDIA A100 80GB PCIe".into(),
                memory_mib: 81920,
            }],
            mig: BTreeMap::from([(
                0,
                MigState {
                    enabled: true,
                    instances: profiles
                        .iter()
                        .enumerate()
                        .map(|(n, p)| MigInstance {
                            gi: n as u32 + 1,
                            profile: p.to_string(),
                            placement: 0,
                        })
                        .collect(),
                    ..Default::default()
                },
            )]),
            ..Default::default()
        })
    }

    /// MIG 풀: 배치가 다르면 지우고 다시 만들고, VM이 쓰면 바꾸지 않고 `layout_pending`을 알린다.
    #[tokio::test]
    async fn mig_pool_applies_layout_unless_in_use() {
        let mut s = setup(&[GPU], Some("a100-mig"), None, a100_nvml(&["7g.80gb"])).await;
        s.pool("mig", GpuMode::Mig, "20b5", &["3g.40gb", "3g.40gb"])
            .await;
        s.keeper.round().await;
        assert_eq!(
            s.runner.calls(),
            [
                "nvidia-smi mig -i 0 -dci",
                "nvidia-smi mig -i 0 -dgi",
                "nvidia-smi mig -i 0 -cgi 3g.40gb,3g.40gb -C"
            ]
        );

        let mut busy = setup(&[GPU], Some("a100-mig"), None, a100_nvml(&["7g.80gb"])).await;
        busy.pool("mig", GpuMode::Mig, "20b5", &["3g.40gb", "3g.40gb"])
            .await;
        busy.vm_on("0000:41:00.0").await;
        busy.keeper.round().await;
        assert!(busy.runner.calls().is_empty());
        let mig = busy.gpus().unwrap().devices[0].mig.clone().unwrap();
        assert!(mig.layout_pending, "{mig:?}");

        // 리셋이 필요하면 상태에 알린다.
        let mut off = setup(&[GPU], Some("a100-mig"), None, {
            let nvml = FakeNvml {
                gpus: vec![NvmlGpu {
                    index: 0,
                    address: "0000:41:00.0".into(),
                    ..Default::default()
                }],
                mig: BTreeMap::from([(0, MigState::default())]),
                ..Default::default()
            };
            Arc::new(nvml)
        })
        .await;
        off.runner.reply(
            "nvidia-smi -i 0 -mig 1",
            CmdOutput::ok("Warning: MIG mode is in pending enable state for GPU 00000000:41:00.0:In use by another client\n"),
        );
        off.pool("mig", GpuMode::Mig, "20b5", &["7g.80gb"]).await;
        off.keeper.round().await;
        assert_eq!(off.runner.calls(), ["nvidia-smi -i 0 -mig 1"]);
        assert!(
            off.gpus().unwrap().devices[0]
                .mig
                .as_ref()
                .unwrap()
                .reset_required
        );
    }

    /// 노드 설정 `vfs`: AMD는 `sriov_numvfs`(0을 거쳐), NVIDIA는 `sriov-manage -e`. 제외 장치는 풀에 들지 않는다.
    #[tokio::test]
    async fn node_config_vfs_and_exclude() {
        let config = NodeGpuConfig {
            vfs: BTreeMap::from([("0000:c1:00.0".to_string(), 4)]),
            exclude: vec![],
        };
        let mut s = setup(&[GPU], Some("mi210-vf"), Some(config), Arc::new(NoNvml)).await;
        s.keeper.round().await;
        assert_eq!(s.read("sys/bus/pci/devices/0000:c1:00.0/sriov_numvfs"), "4");

        let config = NodeGpuConfig {
            vfs: BTreeMap::from([("0000:41:00.0".to_string(), 20)]),
            exclude: vec!["0000:41:00.0".into()],
        };
        let mut nv = setup(
            &[GPU],
            Some("a100-mig"),
            Some(config),
            a100_nvml(&["7g.80gb"]),
        )
        .await;
        nv.pool("mig", GpuMode::Mig, "20b5", &["3g.40gb"]).await;
        nv.keeper.round().await;
        // 제외라 MIG 명령은 없고, VF만 켠다.
        assert_eq!(
            nv.runner.calls(),
            ["/usr/lib/nvidia/sriov-manage -e 0000:41:00.0"]
        );
    }

    /// 시작 때 한 번: 도는 VM이 없는 mdev를 치운다.
    #[tokio::test]
    async fn sweeps_leftover_mdevs_once() {
        let mut s = setup(&[GPU], Some("t4-mdev"), None, Arc::new(NoNvml)).await;
        let remove = "sys/bus/mdev/devices/6f5d0e2a-1b3c-4d5e-8f90-a1b2c3d4e5f6/remove";
        s.keeper.round().await;
        assert_eq!(s.read(remove), "1");
        std::fs::write(s.root.join(remove), "").unwrap();
        s.keeper.round().await;
        assert_eq!(s.read(remove), "", "only at start");
    }

    /// 계획 126: vgpu 풀이 가진 Intel PF는 노드 설정 VF 수를 쓰지 않고(VF 수는 VM 켜기가 형식대로 맞춤), 몫 형식을 알리며, VM이
    /// VF를 쓰면 지금 형식이 켜진 VF 수의 형식이다. 풀이 아니면 노드 설정대로 쓴다.
    #[tokio::test]
    async fn intel_share_pf_follows_the_vgpu_pool() {
        let cfg = NodeGpuConfig {
            vfs: BTreeMap::from([("0000:4d:00.0".to_string(), 2)]),
            ..Default::default()
        };
        let mut s = setup(
            &[GPU],
            Some("flex170-xe"),
            Some(cfg.clone()),
            Arc::new(NoNvml),
        )
        .await;
        let pool = GpuPool::new(
            "flex",
            GpuPoolSpec {
                mode: GpuMode::Vgpu,
                select: Some(GpuSelector {
                    vendor_id: "8086".into(),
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
        s.cluster.create(&pool).await.unwrap();
        let vm = s.vm_on("0000:4d:00.0").await;
        s.keeper.round().await;
        let numvfs = "sys/bus/pci/devices/0000:4d:00.0/sriov_numvfs";
        assert_eq!(s.read(numvfs).trim(), "4");
        let gpus = s.gpus().unwrap();
        let pf = gpus.device("0000:4d:00.0").unwrap();
        assert_eq!(pf.vgpu_types.len(), 5);
        assert_eq!(pf.current_vgpu_type.as_deref(), Some("FLEX170-4"));
        assert_eq!(pf.in_use_by, vec![vm]);
        // 풀 없는 노드: 노드 설정대로 0 → 2
        let mut plain = setup(&[GPU], Some("flex170-xe"), Some(cfg), Arc::new(NoNvml)).await;
        plain.keeper.round().await;
        assert_eq!(plain.read(numvfs).trim(), "2");
        let pf_plain = plain.gpus().unwrap();
        assert_eq!(
            pf_plain.device("0000:4d:00.0").unwrap().current_vgpu_type,
            None
        );
    }
}
