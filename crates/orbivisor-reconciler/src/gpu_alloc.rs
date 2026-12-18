//! 노드 GPU 할당기(계획 94-4, 설계 §6.2·§7.4 — 전용 CPU의 [`crate::host_alloc`]과 같은 틀): VM을 켤 때 이 노드의 GPU를
//! 노드 GPU 잠금 안에서 고르고(`gpu_fits` — 리더 배치기와 같은 함수, 노드 쪽 `running` = 이 노드 VM의 `status.gpus` +
//! 켜는 중인 예약), vGPU를 만든다(mdev `create` — VM id에서 만든 UUID v5, 벤더 VFIO는 VF `current_vgpu_type`). 만들기
//! 앞에 sysfs로 다시 확인한다(mdev `available_instances`, VF가 비었고 그 형식을 만들 수 있는지, passthrough는 `vfio-pci`에
//! 묶였는지). 실패하면 이번에 만든 것을 되돌린다. 끄기·QEMU 사라짐은 [`GpuAllocator::release`]가 치운다(mdev `remove`·
//! VF 형식 0).
//!
//! 노드 GPU 루프(`GpuKeeper`)도 한 회차 내내 같은 잠금([`GpuAllocator::lock`])을 잡아, 켜는 중인 VM의 vGPU를 남은 것으로
//! 치우거나 MIG 배치를 바꾸지 않는다. 예약은 VM의 기록이 Raft에 같은 할당으로 보이거나 VM이 이 노드를 떠났거나 풀 때
//! 없어진다.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use orbivisor_cluster::Cluster;
use orbivisor_driver::Hypervisor;
use orbivisor_driver::gpu::SysWrite;
use orbivisor_driver::gpu::vgpu;
use orbivisor_types::gpu::{
    GpuAssignment, GpuHost, GpuMode, GpuPool, GpuPoolSpec, GpuVendor, GroupNode, NodeGroupSpec,
    VgpuMode, gpu_fits, members,
};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::runtime::{GpuSource, RuntimeGpu};
use orbivisor_types::vm::{Vm, VmSpec};
use tokio::sync::{Mutex, MutexGuard};
use uuid::Uuid;

use crate::cpu::CpuRefusal;

/// 켜는 중인 VM의 예약(VM → 고른 할당)
pub type Held = BTreeMap<Uuid, Vec<GpuAssignment>>;

/// 고른 것: 기록할 할당과 QEMU에 줄 장치, sysfs에 쓴 것
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GpuClaim {
    pub assignments: Vec<GpuAssignment>,
    pub devices: Vec<RuntimeGpu>,
    pub writes: Vec<SysWrite>,
}

/// opld마다 하나. 작업자들과 노드 GPU 루프가 `Arc`로 나눈다.
pub struct GpuAllocator {
    node: Uuid,
    /// sysfs 뿌리(`{root}/sys`, 실제 노드는 `/`)
    root: PathBuf,
    held: Mutex<Held>,
}

/// 노드 GPU 잠금. 잡고 있는 동안 켜기가 GPU를 고르지 못한다.
pub struct GpuGuard<'a>(MutexGuard<'a, Held>);

impl GpuGuard<'_> {
    /// 켜는 중인 VM의 예약
    pub fn held(&self) -> &Held {
        &self.0
    }
}

impl GpuAllocator {
    pub fn new(node: Uuid, root: impl Into<PathBuf>) -> Self {
        Self {
            node,
            root: root.into(),
            held: Mutex::default(),
        }
    }

    /// 노드 GPU 잠금(노드 GPU 루프가 한 회차 동안)
    pub async fn lock(&self) -> GpuGuard<'_> {
        GpuGuard(self.held.lock().await)
    }

    /// VM `vm`(GPU 청구가 있음)을 이 노드에서 켤 GPU를 고르고 만든다. 켜는 중인 다른 VM의 예약 때문이거나 장치가 아직
    /// `vfio-pci`에 묶이지 않았으면 `Waiting`, 아니면 `Cannot`(노드 이름·까닭)이다. `prefer_numa`는 VM이 묶인 호스트
    /// NUMA 노드(있으면 그 노드의 GPU를 먼저 고름).
    pub async fn claim(
        &self,
        cluster: &Cluster,
        vm: &Vm,
        prefer_numa: Option<u32>,
    ) -> Result<GpuClaim, CpuRefusal> {
        let mut held = self.held.lock().await;
        let me = cluster
            .get::<NodeSpec>(self.node)
            .map_err(|e| CpuRefusal::Waiting(format!("cannot read this node: {e}")))?;
        let Some(me) = me else {
            return Err(CpuRefusal::Waiting(
                "this node is not registered yet".into(),
            ));
        };
        let Some(gpus) = me.status.gpus.as_ref() else {
            return Err(CpuRefusal::Cannot("this node has no GPUs".into()));
        };
        let (_, pools) = cluster
            .list::<GpuPoolSpec>()
            .map_err(|e| CpuRefusal::Waiting(format!("cannot read the gpu pools: {e}")))?;
        let (_, vms) = cluster
            .list::<VmSpec>()
            .map_err(|e| CpuRefusal::Waiting(format!("cannot read the VMs: {e}")))?;
        self.prune(&mut held, &vms);
        held.remove(&vm.id);
        let records: Vec<GpuAssignment> = vms
            .iter()
            .filter(|v| v.id != vm.id && !held.contains_key(&v.id))
            .flat_map(|v| v.status.gpus.iter())
            .filter(|a| a.node == self.node)
            .cloned()
            .collect();
        let starting: Vec<GpuAssignment> = held.values().flatten().cloned().collect();
        let groups = node_groups(cluster, &me.name);
        let exclude = me
            .spec
            .gpu
            .as_ref()
            .map(|g| g.exclude.clone())
            .unwrap_or_default();
        let host = GpuHost {
            name: &me.name,
            gpus,
            groups: &groups,
            exclude: &exclude,
        };
        let pool_refs: Vec<&GpuPool> = pools.iter().collect();
        let all: Vec<GpuAssignment> = records.iter().chain(&starting).cloned().collect();
        // VM 상태는 노드 이름을 볼 수 없는 사용자도 읽는다(모자람 글 앞의 노드 이름을 뺀다).
        let why = |short: orbivisor_types::gpu::GpuShortage| {
            let text = short.to_string();
            text.strip_prefix(&format!("{}: ", short.node))
                .map_or_else(|| text.clone(), str::to_string)
        };
        let picks = match gpu_fits(&host, &pool_refs, &all, &vm.spec.gpus, prefer_numa) {
            Ok(picks) => picks,
            // 켜는 중인 다른 VM의 예약이 없으면 들어간다: 그것이 켜지거나 실패하기를 기다린다.
            Err(short)
                if !starting.is_empty()
                    && gpu_fits(&host, &pool_refs, &records, &vm.spec.gpus, prefer_numa)
                        .is_ok() =>
            {
                return Err(CpuRefusal::Waiting(format!(
                    "waiting for other VMs starting on this node (this node has only {})",
                    why(short)
                )));
            }
            Err(short) => {
                return Err(CpuRefusal::Cannot(format!(
                    "this node has only {}",
                    why(short)
                )));
            }
        };
        let vendor_vfio = gpus.nvidia.as_ref().and_then(|n| n.mode) == Some(VgpuMode::VendorVfio);
        let nvidia = |address: &str| {
            gpus.device(address)
                .is_some_and(|d| d.vendor == GpuVendor::Nvidia)
        };
        // AMD·Intel SR-IOV 몫 형식의 VF 수(계획 126)
        let share = |address: &str, type_id: &str| {
            gpus.device(address)?
                .vgpu_types
                .iter()
                .find(|t| t.id == type_id)?
                .vfs
        };
        // 다른 VM이 쓰는(또는 이번에 고른) VF
        // (passthrough로 VF를 통째로 쓰는 할당의 주소도 — 계획 126 VF 수 바꾸기가 그 VF를 없애지 않게)
        let mut used_vfs: BTreeSet<String> = all
            .iter()
            .filter_map(|a| a.vgpu.as_ref()?.vf.clone())
            .chain(
                all.iter()
                    .filter(|a| a.vgpu.is_none())
                    .map(|a| a.address.clone()),
            )
            .collect();
        let mut claim = GpuClaim::default();
        for (k, pick) in picks.iter().enumerate() {
            let mut a = pick.assignment(self.node);
            let display = vm.spec.gpus.get(pick.request).is_some_and(|r| r.display);
            let mode = pools
                .iter()
                .find(|p| p.name == pick.pool)
                .map(|p| p.spec.mode);
            let made = match (mode, &pick.vgpu_type) {
                (Some(GpuMode::Passthrough), _) => self.passthrough(gpus, &pick.address, display),
                (_, Some(type_id)) if share(&pick.address, type_id).is_some() => {
                    let count = share(&pick.address, type_id).unwrap_or_default();
                    // 노드 설정이 뺀 VF는 쓰는 것으로 센다(주지도, VF 수를 바꿔 없애지도 않음).
                    let mut taken = used_vfs.clone();
                    taken.extend(exclude.iter().cloned());
                    self.share_vf(gpus, &pick.address, count, &taken, display)
                        .map(|(dev, vf, writes)| {
                            used_vfs.insert(vf.clone());
                            if let Some(v) = &mut a.vgpu {
                                v.vf = Some(vf);
                            }
                            (dev, writes)
                        })
                }
                (_, Some(type_id)) if vendor_vfio && nvidia(&pick.address) => self
                    .vendor_vf(gpus, &pick.address, type_id, &used_vfs, display)
                    .map(|(dev, vf, writes)| {
                        used_vfs.insert(vf.clone());
                        if let Some(v) = &mut a.vgpu {
                            v.vf = Some(vf);
                        }
                        (dev, writes)
                    }),
                (_, Some(type_id)) => {
                    let uuid = vgpu::mdev_uuid(vm.id, k);
                    self.mdev(&pick.address, type_id, uuid, display)
                        .map(|(dev, writes)| {
                            if let Some(v) = &mut a.vgpu {
                                v.uuid = Some(uuid);
                            }
                            (dev, writes)
                        })
                }
                (_, None) => Err(CpuRefusal::Cannot(format!(
                    "MIG instance {} of {} needs a MIG-backed vGPU type to reach a VM",
                    pick.profile.as_deref().unwrap_or_default(),
                    pick.address
                ))),
            };
            match made {
                Ok((dev, writes)) => {
                    claim.writes.extend(writes);
                    claim.devices.push(dev);
                    claim.assignments.push(a);
                }
                Err(e) => {
                    // 이번에 만든 것을 되돌린다.
                    self.undo(&claim.assignments);
                    return Err(e);
                }
            }
        }
        held.insert(vm.id, claim.assignments.clone());
        Ok(claim)
    }

    fn passthrough(
        &self,
        gpus: &orbivisor_types::gpu::NodeGpus,
        address: &str,
        display: bool,
    ) -> Result<(RuntimeGpu, Vec<SysWrite>), CpuRefusal> {
        let functions = gpus
            .device(address)
            .map(|d| d.functions.clone())
            .unwrap_or_default();
        if let Some(f) = std::iter::once(address)
            .chain(functions.iter().map(String::as_str))
            .find(|f| !vgpu::on_vfio(&self.root, f))
        {
            return Err(CpuRefusal::Waiting(format!(
                "GPU {f} is not bound to vfio-pci yet"
            )));
        }
        Ok((
            RuntimeGpu {
                source: GpuSource::Pci(address.to_string()),
                functions,
                display,
                bar_bytes: vgpu::bar_bytes(&self.root, address),
            },
            Vec::new(),
        ))
    }

    fn mdev(
        &self,
        parent: &str,
        type_id: &str,
        uuid: Uuid,
        display: bool,
    ) -> Result<(RuntimeGpu, Vec<SysWrite>), CpuRefusal> {
        let dev = RuntimeGpu {
            source: GpuSource::Mdev(uuid),
            functions: Vec::new(),
            display,
            bar_bytes: 0,
        };
        // 앞 시도가 남긴 같은 mdev는 그대로 쓴다.
        if vgpu::mdev_exists(&self.root, uuid) {
            return Ok((dev, Vec::new()));
        }
        let free = vgpu::available_instances(&self.root, parent, type_id).unwrap_or(0);
        if free == 0 {
            return Err(CpuRefusal::Cannot(format!(
                "GPU {parent} has no room for vGPU type {type_id} (available_instances is 0)"
            )));
        }
        let writes = vgpu::create_mdev(&self.root, parent, type_id, uuid)
            .map_err(|e| CpuRefusal::Cannot(format!("cannot create the vGPU: {e}")))?;
        Ok((dev, writes))
    }

    fn vendor_vf(
        &self,
        gpus: &orbivisor_types::gpu::NodeGpus,
        pf: &str,
        type_id: &str,
        used: &BTreeSet<String>,
        display: bool,
    ) -> Result<(RuntimeGpu, String, Vec<SysWrite>), CpuRefusal> {
        let vf = gpus
            .devices
            .iter()
            .filter(|d| d.vf_of.as_deref() == Some(pf) && !used.contains(&d.address))
            .map(|d| d.address.as_str())
            .find(|vf| {
                vgpu::vf_type(&self.root, vf).is_none()
                    && vgpu::vf_creatable(&self.root, vf).contains_key(type_id)
            })
            .ok_or_else(|| {
                CpuRefusal::Cannot(format!(
                    "GPU {pf} has no free VF that can create vGPU type {type_id}"
                ))
            })?;
        let writes = vgpu::set_vf_type(&self.root, vf, type_id)
            .map_err(|e| CpuRefusal::Cannot(format!("cannot create the vGPU: {e}")))?;
        Ok((
            RuntimeGpu {
                source: GpuSource::Pci(vf.to_string()),
                functions: Vec::new(),
                display,
                bar_bytes: vgpu::bar_bytes(&self.root, vf),
            },
            vf.to_string(),
            writes,
        ))
    }

    /// AMD·Intel SR-IOV vGPU(계획 126): PF `pf`의 VF 수가 `count`가 아니면(GPU가 비었을 때만 — 자리 셈이 다른 형식이 있는
    /// GPU를 고르지 않음) 바꾸고, 안 쓰는 VF 하나를 vfio-pci에 묶어 통째로 준다. AMD GIM은 VF 수를 바꾸지 못한다.
    fn share_vf(
        &self,
        gpus: &orbivisor_types::gpu::NodeGpus,
        pf: &str,
        count: u16,
        used: &BTreeSet<String>,
        display: bool,
    ) -> Result<(RuntimeGpu, String, Vec<SysWrite>), CpuRefusal> {
        let mut writes = Vec::new();
        let now = vgpu::numvfs(&self.root, pf);
        if now != count {
            let busy = vgpu::virtfns(&self.root, pf)
                .iter()
                .filter(|v| used.contains(*v))
                .count();
            if busy > 0 {
                return Err(CpuRefusal::Cannot(format!(
                    "GPU {pf} has {busy} of {now} VFs in use; it changes to {count} VFs when it is free"
                )));
            }
            if gpus.device(pf).and_then(|d| d.driver.as_deref()) == Some("gim") {
                return Err(CpuRefusal::Cannot(format!(
                    "AMD GIM set {now} VFs on GPU {pf}; this profile needs {count} (change vf_num or the amd-smi partition)"
                )));
            }
            writes = vgpu::set_share_vfs(&self.root, pf, count).map_err(|e| {
                CpuRefusal::Cannot(format!("cannot enable {count} VFs on GPU {pf}: {e}"))
            })?;
        }
        let vf = vgpu::virtfns(&self.root, pf)
            .into_iter()
            .take(usize::from(count))
            .find(|v| !used.contains(v))
            .ok_or_else(|| CpuRefusal::Cannot(format!("GPU {pf} has no free VF")))?;
        if !vgpu::has_iommu_group(&self.root, &vf) {
            return Err(CpuRefusal::Cannot(format!(
                "VF {vf} of GPU {pf} has no IOMMU group (IOMMU off)"
            )));
        }
        // 노드가 알린 VF가 그룹을 다른 장치와 나누면 주지 않는다(passthrough와 같은 규칙).
        if let Some(orbivisor_types::gpu::GpuIsolation::Shared { others }) =
            gpus.device(&vf).map(|d| &d.isolation)
        {
            return Err(CpuRefusal::Cannot(format!(
                "VF {vf} of GPU {pf} shares its IOMMU group with {}",
                others.join(", ")
            )));
        }
        writes
            .extend(vgpu::bind_vf(&self.root, &vf).map_err(|e| {
                CpuRefusal::Cannot(format!("cannot bind VF {vf} to vfio-pci: {e}"))
            })?);
        Ok((
            RuntimeGpu {
                source: GpuSource::Pci(vf.clone()),
                functions: Vec::new(),
                display,
                bar_bytes: vgpu::bar_bytes(&self.root, &vf),
            },
            vf,
            writes,
        ))
    }

    /// 할당이 만든 vGPU를 치운다(mdev `remove`, VF 형식 0). 실패는 로그만 남긴다(다음 노드 시작의 치우기가 다시 함).
    fn undo(&self, gpus: &[GpuAssignment]) -> Vec<SysWrite> {
        let mut log = Vec::new();
        for a in gpus.iter().filter(|a| a.node == self.node) {
            let Some(v) = &a.vgpu else { continue };
            let result = match (&v.uuid, &v.vf) {
                (Some(uuid), _) => vgpu::remove_mdev(&self.root, *uuid),
                (None, Some(vf)) => vgpu::clear_vf(&self.root, vf),
                (None, None) => continue,
            };
            match result {
                Ok(w) => log.extend(w),
                Err(e) => tracing::warn!(device = %a.address, error = %e, "cannot remove the vGPU"),
            }
        }
        log
    }

    /// VM `vm`의 GPU를 놓는다(켜지 못함·끔·QEMU가 사라짐): 예약과 기록 `gpus`(이 노드 것)의 vGPU를 치운다.
    pub async fn release(&self, vm: Uuid, gpus: &[GpuAssignment]) -> Vec<SysWrite> {
        let mut held = self.held.lock().await;
        let mut all = held.remove(&vm).unwrap_or_default();
        for a in gpus {
            if !all.contains(a) {
                all.push(a.clone());
            }
        }
        self.undo(&all)
    }

    /// 예약이 있는 VM(시험·진단)
    pub async fn held(&self) -> Vec<Uuid> {
        self.held.lock().await.keys().copied().collect()
    }

    /// opld가 다시 떴을 때: 이 노드에서 도는 QEMU의 저장된 기록(`hardware.json`)의 GPU를 예약으로 다시 잡는다(기록이 Raft에
    /// 닿기 전에 opld가 죽은 VM의 장치를 다른 VM에 주지 않게).
    pub async fn hold_saved(&self, hv: &dyn Hypervisor) {
        let ids: Vec<Uuid> = hv
            .list()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|a| a.id)
            .collect();
        let mut held = self.held.lock().await;
        for vm in ids {
            if let Some(hw) = hv.saved_hardware(vm)
                && !hw.gpus.is_empty()
            {
                held.insert(vm, hw.gpus);
            }
        }
    }

    /// 넘겨준 예약을 지운다: VM이 없거나 이 노드를 떠났거나 Raft 기록이 같은 할당이다.
    fn prune(&self, held: &mut Held, vms: &[Vm]) {
        held.retain(|id, gpus| {
            let Some(v) = vms.iter().find(|v| v.id == *id) else {
                return false;
            };
            v.spec.node == Some(self.node) && v.status.gpus != *gpus
        });
    }
}

/// 노드 `name`이 든 노드 그룹(풀 셀렉터의 `node_group`이 본다). 읽지 못하면 빈 집합이다.
pub fn node_groups(cluster: &Cluster, name: &str) -> BTreeSet<String> {
    let Ok((_, groups)) = cluster.list::<NodeGroupSpec>() else {
        return BTreeSet::new();
    };
    if groups.is_empty() {
        return BTreeSet::new();
    }
    let nodes = cluster
        .list::<NodeSpec>()
        .map(|(_, n)| n)
        .unwrap_or_default();
    let excludes: Vec<Vec<String>> = nodes
        .iter()
        .map(|n| {
            n.spec
                .gpu
                .as_ref()
                .map(|g| g.exclude.clone())
                .unwrap_or_default()
        })
        .collect();
    let group_nodes: Vec<GroupNode<'_>> = nodes
        .iter()
        .zip(&excludes)
        .map(|(n, exclude)| GroupNode {
            name: &n.name,
            labels: &n.labels,
            gpus: n.status.gpus.as_ref(),
            exclude,
        })
        .collect();
    let (_, pools) = cluster.list::<GpuPoolSpec>().unwrap_or_default();
    let pools: Vec<&GpuPool> = pools.iter().collect();
    groups
        .iter()
        .filter(|g| members(&g.spec, &group_nodes, &pools).contains(name))
        .map(|g| g.name.clone())
        .collect()
}
