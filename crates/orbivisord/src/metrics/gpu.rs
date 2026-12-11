//! GPU 지표 읽기(계획 94-6, 설계 §10.1). 측정기가 5초마다 막히는 쪽(`spawn_blocking`)에서 부른다.
//!
//! - 이 노드가 알린 GPU(`NodeStatus.gpus`)만 본다. 목록이 없거나 비면 아무것도 읽지 않는다(GPU 없는 노드의 표본은 그대로).
//! - NVIDIA는 NVML(2초 제한 — `TimedNvml`), AMD·Intel은 sysfs. 읽지 못한 GPU는 이번 표본에서 뺀다.
//! - Xid는 이벤트 집합을 1초 기다려 받고, GPU마다 Xid 번호별 누적(수, 마지막 때)을 둔다(노드 프로세스가 사는 동안).
//! - vGPU 인스턴스는 VM 할당(`status.gpus`)의 mdev UUID, 아니면 NVML이 아는 VM id(QEMU `-uuid`)로 VM에 잇는다.
//!   통째 넘긴 GPU는 호스트가 볼 수 없어 게스트 에이전트(`nvidia-smi`, [`GuestInfoStore`])의 값을 싣는다.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use orbivisor_cluster::Cluster;
use orbivisor_driver::gpu::{Nvml, NvmlSample, VgpuSample, sysfs_metrics};
use orbivisor_types::gpu::GpuVendor;
use orbivisor_types::metrics::{GpuMetricSource, GpuSample, VmGpuSample, XidCount};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::vm::VmSpec;
use uuid::Uuid;

use crate::guest::GuestInfoStore;

/// Xid 이벤트를 기다리는 시간(ms). NVML 호출은 스레드 하나에 줄을 서므로 기다리지 않고
/// 쌓인 사건만 가져온다(이벤트 세트가 표본 사이 사건을 모아 둔다).
pub const XID_WAIT_MS: u32 = 0;

/// 한 번 읽은 GPU 지표
#[derive(Debug, Default, PartialEq)]
pub struct GpuRead {
    /// 노드 GPU마다(주소 순)
    pub node: Vec<GpuSample>,
    /// VM마다 그 VM의 GPU
    pub vms: HashMap<Uuid, Vec<VmGpuSample>>,
}

pub struct GpuReader {
    nvml: Arc<dyn Nvml>,
    /// sysfs 뿌리(`/`, 시험은 가짜 트리)
    root: PathBuf,
    cluster: Arc<Cluster>,
    guest: Option<Arc<GuestInfoStore>>,
    /// 주소 → Xid → (수, 마지막 때)
    xids: Mutex<HashMap<String, XidSeen>>,
}

/// Xid → (수, 마지막 때)
type XidSeen = BTreeMap<u64, (u64, i64)>;

fn gpu_sample(address: &str, s: NvmlSample) -> GpuSample {
    GpuSample {
        address: address.to_string(),
        util: s.util_percent,
        mem_util: s.mem_util_percent,
        fb_used_mib: s.fb_used_mib,
        fb_total_mib: s.fb_total_mib,
        temp_c: s.temp_c,
        max_temp_c: s.max_temp_c,
        power_w: s.power_w,
        sm_clock_mhz: s.sm_clock_mhz,
        ecc_corrected: s.ecc_corrected,
        ecc_uncorrected: s.ecc_uncorrected,
        xids: Vec::new(),
    }
}

fn vm_gpu_sample(address: &str, v: &VgpuSample) -> VmGpuSample {
    VmGpuSample {
        address: address.to_string(),
        instance: Some(v.instance.clone()),
        source: GpuMetricSource::Host,
        util: v.util_percent,
        mem_util: v.mem_util_percent,
        fb_used_mib: v.fb_used_mib,
        fb_total_mib: None,
        enc_util: v.enc_util_percent,
        dec_util: v.dec_util_percent,
    }
}

impl GpuReader {
    pub fn new(
        nvml: Arc<dyn Nvml>,
        root: PathBuf,
        cluster: Arc<Cluster>,
        guest: Option<Arc<GuestInfoStore>>,
    ) -> Self {
        Self {
            nvml,
            root,
            cluster,
            guest,
            xids: Mutex::default(),
        }
    }

    /// 시각 `t`(유닉스 ms)의 GPU 지표. 막히는 호출이다(NVML 호출마다 최대 2초, Xid 1초).
    pub fn read(&self, t: i64) -> GpuRead {
        let me = self.cluster.id().0;
        let Some(devices) = (self.cluster.get::<NodeSpec>(me).ok().flatten())
            .and_then(|n| n.status.gpus)
            .map(|g| g.devices)
            .filter(|d| !d.is_empty())
        else {
            return GpuRead::default();
        };
        let mut out = GpuRead::default();
        // NVML 번호 → 주소(알린 NVIDIA GPU만)
        let nvidia: Vec<(u32, String)> =
            if self.nvml.available() && devices.iter().any(|d| d.vendor == GpuVendor::Nvidia) {
                match self.nvml.gpus() {
                    Ok(list) => list
                        .into_iter()
                        .filter(|g| devices.iter().any(|d| d.address == g.address))
                        .map(|g| (g.index, g.address))
                        .collect(),
                    Err(e) => {
                        tracing::debug!(error = %e, "cannot list GPUs from NVML");
                        Vec::new()
                    }
                }
            } else {
                Vec::new()
            };
        let mut vgpus: Vec<(String, VgpuSample)> = Vec::new();
        for (index, address) in &nvidia {
            match self.nvml.sample(*index) {
                Ok(s) => out.node.push(gpu_sample(address, s)),
                Err(e) => {
                    tracing::debug!(gpu = %address, error = %e, "cannot read GPU metrics from NVML");
                    continue;
                }
            }
            if let Ok(list) = self.nvml.vgpu_samples(*index) {
                vgpus.extend(list.into_iter().map(|v| (address.clone(), v)));
            }
        }
        for d in &devices {
            // NVIDIA 밖(AMD·Intel·NPU — 계획 95)은 sysfs·hwmon
            if d.vendor != GpuVendor::Nvidia
                && let Some(s) = sysfs_metrics::read(&self.root, &d.address)
            {
                out.node.push(gpu_sample(&d.address, s));
            }
        }
        // Xid(NVIDIA만): 받은 것을 누적하고 그 GPU 표본에 싣는다.
        if !nvidia.is_empty() {
            match self.nvml.xid_events(XID_WAIT_MS) {
                Ok(events) => {
                    let mut xids = self.xids.lock().unwrap();
                    for e in events {
                        if let Some((_, address)) = nvidia.iter().find(|(i, _)| *i == e.index) {
                            let c = xids.entry(address.clone()).or_default().entry(e.xid);
                            let c = c.or_insert((0, t));
                            c.0 += 1;
                            c.1 = t;
                        }
                    }
                }
                Err(e) => tracing::debug!(error = %e, "cannot read Xid events from NVML"),
            }
            let xids = self.xids.lock().unwrap();
            for g in &mut out.node {
                if let Some(seen) = xids.get(&g.address) {
                    g.xids = (seen.iter())
                        .map(|(xid, (count, last_t))| XidCount {
                            xid: *xid,
                            count: *count,
                            last_t: *last_t,
                        })
                        .collect();
                }
            }
        }
        out.node.sort_by(|a, b| a.address.cmp(&b.address));
        self.link_vms(me, &vgpus, &mut out);
        out
    }

    /// vGPU 인스턴스와 게스트 지표를 이 노드에서 도는 GPU VM에 잇는다.
    fn link_vms(&self, me: Uuid, vgpus: &[(String, VgpuSample)], out: &mut GpuRead) {
        let Ok((_, vms)) = self.cluster.list::<VmSpec>() else {
            return;
        };
        for vm in vms
            .iter()
            .filter(|vm| vm.status.gpus.iter().any(|a| a.node == me))
        {
            let mut list = Vec::new();
            let id = vm.id.to_string();
            for a in vm.status.gpus.iter().filter(|a| a.node == me) {
                let mdev = (a.vgpu.as_ref())
                    .and_then(|v| v.uuid)
                    .map(|u| u.to_string());
                // mdev는 같은 물리 GPU의 같은 UUID, VF vGPU는 NVML이 아는 VM id로 찾는다(이미 이은 인스턴스는 건너뜀).
                let found = vgpus.iter().find(|(address, v)| {
                    let mine = (*address == a.address
                        && mdev.as_deref() == Some(v.instance.as_str()))
                        || v.vm.as_deref() == Some(id.as_str());
                    mine && !list
                        .iter()
                        .any(|l: &VmGpuSample| l.instance.as_deref() == Some(v.instance.as_str()))
                });
                if let Some((_, v)) = found {
                    list.push(vm_gpu_sample(&a.address, v));
                }
            }
            // 통째 넘긴 GPU: 게스트 에이전트가 읽은 값(설정 `gpu_guest_metrics`)
            if let Some(guest) = (self.guest.as_ref()).and_then(|g| g.guest_gpus(vm.id)) {
                let more: Vec<_> = (guest.into_iter())
                    .filter(|g| !list.iter().any(|h| h.address == g.address))
                    .collect();
                list.extend(more);
            }
            if !list.is_empty() {
                out.vms.insert(vm.id, list);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use orbivisor_cluster::types::NodeId;
    use orbivisor_driver::gpu::{FakeNvml, NvmlGpu, TimedNvml, XidEvent};
    use orbivisor_types::alert::AlertCondition;
    use orbivisor_types::gpu::{GpuAssignment, GpuDevice, NodeGpus, VgpuSlot};
    use orbivisor_types::metrics::{NodeSample, vm_gpu_values};
    use orbivisor_types::node::NodeStatus;
    use orbivisor_types::resource::Resource;
    use orbivisor_types::vm::Vm;

    use super::*;
    use crate::bootstrap::tests::single_node;

    const NV: &str = "0000:41:00.0";
    const AMD: &str = "0000:c1:00.0";
    const T: i64 = 1_700_000_000_000;

    fn sysfs() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../orbivisor-driver/tests/fixtures/metrics-amd")
    }

    fn nvml() -> FakeNvml {
        FakeNvml {
            gpus: vec![NvmlGpu {
                index: 0,
                address: NV.into(),
                name: "NVIDIA L40S".into(),
                memory_mib: 46068,
            }],
            samples: BTreeMap::from([(
                0,
                NvmlSample {
                    util_percent: Some(80.0),
                    fb_used_mib: Some(8192),
                    fb_total_mib: Some(46068),
                    temp_c: Some(70.0),
                    max_temp_c: Some(90.0),
                    power_w: Some(250.0),
                    ecc_uncorrected: Some(0),
                    ..Default::default()
                },
            )]),
            xids: vec![XidEvent { index: 0, xid: 79 }],
            ..Default::default()
        }
    }

    async fn cluster(dir: &std::path::Path, devices: &[(&str, GpuVendor)]) -> (Arc<Cluster>, Uuid) {
        let (cluster, NodeId(me)) = single_node(dir).await;
        let mut node: Resource<NodeSpec, NodeStatus> = Resource::new(
            "n1",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "h:8006".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        node.id = me;
        node.status.gpus = Some(NodeGpus {
            devices: devices
                .iter()
                .map(|(a, vendor)| GpuDevice {
                    address: a.to_string(),
                    vendor: *vendor,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        });
        cluster.create(&node).await.unwrap();
        (Arc::new(cluster), me)
    }

    /// 켜진 GPU VM(할당 `gpus`)을 둔다.
    async fn gpu_vm(cluster: &Cluster, name: &str, gpus: Vec<GpuAssignment>) -> Uuid {
        let spec: VmSpec = serde_json::from_value(serde_json::json!({
            "cpu": { "cores": 1 }, "memory_mib": 256, "machine": "q35", "disks": [], "nics": [],
            "power": "running",
        }))
        .unwrap();
        let vm: Vm = Resource::new(name, spec);
        cluster.create(&vm).await.unwrap();
        let mut status = vm.status.clone();
        status.gpus = gpus;
        cluster
            .update_status::<VmSpec>(vm.id, &status)
            .await
            .unwrap();
        vm.id
    }

    fn assigned(me: Uuid, mdev: Option<Uuid>) -> GpuAssignment {
        GpuAssignment {
            pool: "p".into(),
            profile: None,
            node: me,
            address: NV.into(),
            vgpu: mdev.map(|u| VgpuSlot {
                type_id: "nvidia-1155".into(),
                uuid: Some(u),
                vf: None,
            }),
            mig: None,
        }
    }

    /// NVIDIA(가짜 NVML)와 AMD(sysfs 고정물)의 표본, Xid 누적, vGPU 인스턴스를 mdev UUID와 NVML VM id로 VM에 잇기, 그리고 Xid가
    /// 기본 `gpu_xid` 조건을 참으로 만든다.
    #[tokio::test]
    async fn reads_samples_links_vgpus_and_counts_xids() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, me) = cluster(
            dir.path(),
            &[(NV, GpuVendor::Nvidia), (AMD, GpuVendor::Amd)],
        )
        .await;
        let mdev = Uuid::from_u128(0xabc);
        let by_mdev = gpu_vm(&cluster, "by-mdev", vec![assigned(me, Some(mdev))]).await;
        let by_vm_id = gpu_vm(&cluster, "by-vm-id", vec![assigned(me, None)]).await;
        let mut fake = nvml();
        fake.vgpus.insert(
            0,
            vec![
                VgpuSample {
                    instance: mdev.to_string(),
                    vm: None,
                    util_percent: Some(40.0),
                    fb_used_mib: Some(2048),
                    ..Default::default()
                },
                VgpuSample {
                    instance: "7".into(),
                    vm: Some(by_vm_id.to_string()),
                    util_percent: Some(10.0),
                    enc_util_percent: Some(5.0),
                    ..Default::default()
                },
            ],
        );
        let reader = GpuReader::new(Arc::new(fake), sysfs(), cluster.clone(), None);
        let read = reader.read(T);
        assert_eq!(read.node.len(), 2);
        let nv = &read.node[0];
        assert_eq!(
            (nv.address.as_str(), nv.util, nv.power_w),
            (NV, Some(80.0), Some(250.0))
        );
        assert_eq!(
            nv.xids,
            [XidCount {
                xid: 79,
                count: 1,
                last_t: T
            }]
        );
        let amd = &read.node[1];
        assert_eq!(
            (amd.address.as_str(), amd.util, amd.fb_used_mib),
            (AMD, Some(37.0), Some(16384))
        );
        assert!(amd.xids.is_empty());
        assert_eq!(read.vms[&by_mdev][0].util, Some(40.0));
        assert_eq!(
            read.vms[&by_mdev][0].instance.as_deref(),
            Some(mdev.to_string().as_str())
        );
        assert_eq!(read.vms[&by_vm_id][0].enc_util, Some(5.0));
        assert_eq!(vm_gpu_values(&read.vms[&by_vm_id]).unwrap()[0], Some(10.0));
        // Xid는 누적된다(가짜는 부를 때마다 같은 사건을 돌려준다).
        assert_eq!(reader.read(T + 5_000).node[0].xids[0].count, 2);
        let seen = AlertCondition::GpuXid {
            critical_set: vec![],
        }
        .observe_gpu(&read.node[0], T + 60_000);
        assert!(seen.is_some_and(|o| o.holds));
        cluster.shutdown().await.unwrap();
    }

    /// GPU 목록이 없는 노드는 NVML을 부르지 않고 아무것도 없다(GPU 없는 노드의 표본 그대로). NVML이 2초 제한에 걸리면 그 GPU의
    /// 표본을 버린다.
    #[tokio::test]
    async fn no_gpus_read_nothing_and_a_stuck_nvml_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let (cluster, NodeId(_)) = single_node(dir.path()).await;
        let cluster = Arc::new(cluster);
        let mut fake = nvml();
        fake.error = Some("must not be called".into());
        let reader = GpuReader::new(Arc::new(fake), sysfs(), cluster.clone(), None);
        assert_eq!(reader.read(T), GpuRead::default());
        cluster.shutdown().await.unwrap();

        let dir = tempfile::tempdir().unwrap();
        let (cluster, _) = cluster_with_nvidia(dir.path()).await;
        let mut fake = nvml();
        fake.stall = Some(Duration::from_millis(400));
        let timed = TimedNvml::with_limit(Arc::new(fake), Duration::from_millis(100));
        let reader = GpuReader::new(Arc::new(timed), sysfs(), cluster.clone(), None);
        assert!(reader.read(T).node.is_empty());
        cluster.shutdown().await.unwrap();
    }

    async fn cluster_with_nvidia(dir: &std::path::Path) -> (Arc<Cluster>, Uuid) {
        cluster(dir, &[(NV, GpuVendor::Nvidia)]).await
    }

    /// GPU 없는 노드 표본은 JSON에 새 칸이 없다(완료 기준 — 노드 표본 바이트가 같다).
    #[test]
    fn samples_without_gpus_keep_their_bytes() {
        let s = NodeSample::from_values(T, &[Some(1.0); 9]);
        let json = serde_json::to_string(&s).unwrap();
        assert!(
            !json.contains("gpus") && !json.contains("power_gpu_w"),
            "{json}"
        );
    }
}
