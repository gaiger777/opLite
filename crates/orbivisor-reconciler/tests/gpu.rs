//! GPU VM의 켜기·끄기 생애(계획 94-4): 노드 GPU 할당기가 가짜 sysfs에서 장치를 고르고 vGPU를 만들며(mdev `create`,
//! VF `current_vgpu_type`), 작업자가 `hardware.gpus`·`status.gpus`를 기록하고 런타임 스펙에 장치를 넘긴다. 끄면 치우고
//! 기록을 지우며, 실패하면 만든 것을 되돌린다. 동시에 켜는 두 VM은 다른 장치를 받는다.

mod common;

use std::path::PathBuf;
use std::sync::Arc;

use common::{Env, vm};
use orbivisor_driver::DriverError;
use orbivisor_driver::gpu::vgpu::mdev_uuid;
use orbivisor_reconciler::GpuAllocator;
use orbivisor_reconciler::cpu::CpuRefusal;
use orbivisor_types::gpu::{
    GpuDevice, GpuIsolation, GpuMode, GpuPool, GpuPoolSpec, GpuRequest, GpuVendor, NodeGpus,
    NvidiaHost, PoolDevice, VgpuMode, VgpuType,
};
use orbivisor_types::node::{Node, NodeSpec};
use orbivisor_types::resource::Resource;
use orbivisor_types::runtime::{GpuSource, RuntimeGpu};
use orbivisor_types::vm::{PowerState, Vm, VmPhase};
use tempfile::TempDir;
use uuid::Uuid;

const GIB: u64 = 1 << 30;

/// 가짜 sysfs 뿌리
struct Sys(TempDir);

impl Sys {
    fn new() -> Self {
        let s = Sys(tempfile::tempdir().unwrap());
        for d in ["vfio-pci", "nvidia"] {
            std::fs::create_dir_all(s.root().join("sys/bus/pci/drivers").join(d)).unwrap();
        }
        std::fs::create_dir_all(s.root().join("sys/bus/mdev/devices")).unwrap();
        s
    }

    fn root(&self) -> PathBuf {
        self.0.path().to_path_buf()
    }

    fn dev(&self, address: &str) -> PathBuf {
        self.root().join("sys/bus/pci/devices").join(address)
    }

    /// PCI 장치(드라이버 링크, 64비트 BAR `bar_gib`)
    fn pci(&self, address: &str, driver: &str, bar_gib: u64) {
        let d = self.dev(address);
        std::fs::create_dir_all(&d).unwrap();
        std::os::unix::fs::symlink(format!("../../drivers/{driver}"), d.join("driver")).unwrap();
        let end = 0x38_0000_0000u64 + bar_gib * GIB - 1;
        std::fs::write(
            d.join("resource"),
            format!("0x0000003800000000 0x{end:016x} 0x000000000014220c\n"),
        )
        .unwrap();
    }

    /// mdev 형식(`available_instances`, 빈 `create`)
    fn mdev_type(&self, parent: &str, type_id: &str, available: u32) {
        let t = self.dev(parent).join("mdev_supported_types").join(type_id);
        std::fs::create_dir_all(&t).unwrap();
        std::fs::write(t.join("available_instances"), format!("{available}\n")).unwrap();
        std::fs::write(t.join("create"), "").unwrap();
    }

    /// 벤더 VFIO VF(지금 형식, 만들 수 있는 형식 표)
    fn vf(&self, vf: &str, current: &str, creatable: &str) {
        let d = self.dev(vf).join("nvidia");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("current_vgpu_type"), format!("{current}\n")).unwrap();
        std::fs::write(
            d.join("creatable_vgpu_types"),
            format!("ID    : vGPU Name\n{creatable}"),
        )
        .unwrap();
    }

    /// 커널이 mdev를 만든 것처럼 장치 디렉터리를 둔다(지우기는 `remove`에 씀).
    fn kernel_made(&self, uuid: Uuid) {
        let d = self.root().join(format!("sys/bus/mdev/devices/{uuid}"));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("remove"), "").unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.root().join(rel))
            .unwrap_or_default()
            .trim()
            .to_string()
    }
}

fn device(address: &str) -> GpuDevice {
    GpuDevice {
        address: address.into(),
        vendor_id: "10de".into(),
        device_id: "26b9".into(),
        vendor: GpuVendor::Nvidia,
        iommu_group: Some(1),
        isolation: GpuIsolation::Isolated,
        ..Default::default()
    }
}

fn vgpu_type(id: &str, name: &str, max: u32) -> VgpuType {
    VgpuType {
        id: id.into(),
        name: name.into(),
        framebuffer_mib: 4096,
        max_instances: max,
        mig_profile: None,
        vfs: None,
    }
}

/// 이 노드 기록 `n1`(GPU `devices`, vGPU 방식 `mode`)과 풀(이름, 모드, 장치 주소)
async fn add_node(
    env: &Env,
    devices: Vec<GpuDevice>,
    mode: Option<VgpuMode>,
    pools: &[(&str, GpuMode, &[&str])],
) {
    add_node_with(env, devices, mode, pools, |_| {}).await;
}

/// [`add_node`]에 노드 기록을 만들기 전에 고치는 `edit`
async fn add_node_with(
    env: &Env,
    devices: Vec<GpuDevice>,
    mode: Option<VgpuMode>,
    pools: &[(&str, GpuMode, &[&str])],
    edit: impl FnOnce(&mut Node),
) {
    let mut node: Node = Resource::new(
        "n1",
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
    node.id = env.node;
    node.status.gpus = Some(NodeGpus {
        vfio: true,
        nvidia: Some(NvidiaHost {
            driver: "550.90.05".into(),
            vgpu_manager: mode.is_some(),
            mode,
            nvml: false,
        }),
        devices,
        ..Default::default()
    });
    edit(&mut node);
    env.cluster.create(&node).await.unwrap();
    for (name, mode, addresses) in pools {
        let pool = GpuPool::new(
            *name,
            GpuPoolSpec {
                mode: *mode,
                select: None,
                devices: addresses
                    .iter()
                    .map(|a| PoolDevice {
                        node: "n1".into(),
                        address: a.to_string(),
                    })
                    .collect(),
                vgpu_types: vec![],
                mig_layout: vec![],
                allowed_folders: vec![],
                description: None,
                enabled: true,
            },
        );
        env.cluster.create(&pool).await.unwrap();
    }
}

fn gpu_vm(env: &Env, name: &str, requests: Vec<GpuRequest>) -> Vm {
    let mut v = vm(name, env.node);
    v.spec.gpus = requests;
    v
}

fn request(pool: &str, profile: Option<&str>) -> GpuRequest {
    GpuRequest {
        profile: profile.map(str::to_string),
        ..GpuRequest::new(pool)
    }
}

async fn env_with(sys: &Sys) -> Env {
    let root = sys.root();
    Env::start_with(|c| c.gpu_alloc = Arc::new(GpuAllocator::new(c.node, root))).await
}

async fn running(env: &Env, id: Uuid) -> Vm {
    env.wait(id, "running", |v| {
        v.status.phase == VmPhase::Running && v.status.hardware.is_some()
    })
    .await
}

async fn stopped(env: &Env, id: Uuid) -> Vm {
    env.set_power(id, PowerState::Stopped).await;
    env.wait(id, "stopped", |v| {
        v.status.phase == VmPhase::Stopped && v.status.gpus.is_empty()
    })
    .await
}

fn launched(env: &Env, id: Uuid) -> Vec<RuntimeGpu> {
    env.hv
        .launch_specs()
        .into_iter()
        .rfind(|s| s.id == id)
        .expect("VM was not launched")
        .gpus
}

/// passthrough: vfio-pci에 묶인 GPU와 같은 slot의 오디오 함수, BAR 크기를 런타임 스펙에 넘기고 할당을 기록한다. sysfs에는
/// 쓰지 않는다(묶기는 노드 GPU 루프). 끄면 기록을 지운다.
#[tokio::test]
async fn passthrough_is_recorded_and_cleared() {
    let sys = Sys::new();
    sys.pci("0000:41:00.0", "vfio-pci", 32);
    sys.pci("0000:41:00.1", "vfio-pci", 0);
    let env = env_with(&sys).await;
    let mut gpu = device("0000:41:00.0");
    gpu.functions = vec!["0000:41:00.1".into()];
    add_node(
        &env,
        vec![gpu],
        None,
        &[("pt", GpuMode::Passthrough, &["0000:41:00.0"])],
    )
    .await;
    let mut req = request("pt", None);
    req.display = true;
    let v = gpu_vm(&env, "g", vec![req]);
    env.create(&v).await;
    let got = running(&env, v.id).await;
    assert_eq!(got.status.gpus.len(), 1);
    assert_eq!(got.status.gpus[0].address, "0000:41:00.0");
    assert_eq!(got.status.gpus[0].node, env.node);
    assert_eq!(got.status.hardware.unwrap().gpus, got.status.gpus);
    assert_eq!(
        launched(&env, v.id),
        [RuntimeGpu {
            source: GpuSource::Pci("0000:41:00.0".into()),
            functions: vec!["0000:41:00.1".into()],
            display: true,
            bar_bytes: 32 * GIB,
        }]
    );
    stopped(&env, v.id).await;
    assert!(env.config.gpu_alloc.held().await.is_empty());
}

/// 강제 종료(ACPI를 무시해 `acpi_timeout` 뒤)도 `Stopped`를 쓰는 바로 그 기록에서 GPU를 놓는다. 다음 차례를 기다리면 꺼서
/// 옮기기가 그 사이에 노드를 바꿔 이 노드의 기록과 할당이 남는다(이 노드의 GPU가 계속 쓰이는 것으로 보임).
#[tokio::test]
async fn a_forced_stop_releases_the_gpus_in_the_same_record() {
    let sys = Sys::new();
    sys.pci("0000:41:00.0", "vfio-pci", 32);
    let env = env_with(&sys).await;
    add_node(
        &env,
        vec![device("0000:41:00.0")],
        None,
        &[("pt", GpuMode::Passthrough, &["0000:41:00.0"])],
    )
    .await;
    let v = gpu_vm(&env, "g", vec![request("pt", None)]);
    env.create(&v).await;
    running(&env, v.id).await;
    env.set_power(v.id, PowerState::Stopped).await;
    let got = env
        .wait(v.id, "stopped", |v| v.status.phase == VmPhase::Stopped)
        .await;
    assert!(got.status.gpus.is_empty(), "{:?}", got.status.gpus);
    assert!(env.config.gpu_alloc.held().await.is_empty());
}

/// mdev: 켤 때 VM에서 만든 UUID를 `create`에 쓰고 끌 때 `remove`에 1을 쓴다.
#[tokio::test]
async fn mdev_is_created_and_removed() {
    let sys = Sys::new();
    sys.pci("0000:3b:00.0", "nvidia", 0);
    sys.mdev_type("0000:3b:00.0", "nvidia-222", 4);
    let env = env_with(&sys).await;
    let mut gpu = device("0000:3b:00.0");
    gpu.vgpu_types = vec![vgpu_type("nvidia-222", "T4-4Q", 4)];
    add_node(
        &env,
        vec![gpu],
        Some(VgpuMode::Mdev),
        &[("t4", GpuMode::Vgpu, &["0000:3b:00.0"])],
    )
    .await;
    let v = gpu_vm(&env, "g", vec![request("t4", Some("T4-4Q"))]);
    let uuid = mdev_uuid(v.id, 0);
    env.create(&v).await;
    let got = running(&env, v.id).await;
    assert_eq!(
        sys.read("sys/bus/pci/devices/0000:3b:00.0/mdev_supported_types/nvidia-222/create"),
        uuid.to_string()
    );
    let slot = got.status.gpus[0].vgpu.clone().unwrap();
    assert_eq!(
        (slot.type_id.as_str(), slot.uuid),
        ("nvidia-222", Some(uuid))
    );
    assert_eq!(launched(&env, v.id)[0].source, GpuSource::Mdev(uuid));
    sys.kernel_made(uuid);
    stopped(&env, v.id).await;
    assert_eq!(
        sys.read(&format!("sys/bus/mdev/devices/{uuid}/remove")),
        "1"
    );
}

/// 벤더 VFIO: 빈 VF에 형식 번호를 쓰고 그 VF를 넘기며, 끄면 0을 쓴다. 이미 형식이 있는 VF는 건너뛴다.
#[tokio::test]
async fn vendor_vf_gets_the_type_and_is_cleared() {
    let sys = Sys::new();
    sys.pci("0000:61:00.0", "nvidia", 0);
    sys.vf("0000:61:00.4", "1155", "");
    sys.vf("0000:61:00.5", "0", "1155  : NVIDIA L40S-4Q\n");
    let env = env_with(&sys).await;
    let mut pf = device("0000:61:00.0");
    pf.vgpu_types = vec![vgpu_type("1155", "L40S-4Q", 2)];
    let vfs = ["0000:61:00.4", "0000:61:00.5"].map(|a| GpuDevice {
        vf_of: Some("0000:61:00.0".into()),
        ..device(a)
    });
    let mut devices = vec![pf];
    devices.extend(vfs);
    add_node(
        &env,
        devices,
        Some(VgpuMode::VendorVfio),
        &[("l40s", GpuMode::Vgpu, &["0000:61:00.0"])],
    )
    .await;
    let v = gpu_vm(&env, "g", vec![request("l40s", Some("L40S-4Q"))]);
    env.create(&v).await;
    let got = running(&env, v.id).await;
    let current = "sys/bus/pci/devices/0000:61:00.5/nvidia/current_vgpu_type";
    assert_eq!(sys.read(current), "1155");
    assert_eq!(
        got.status.gpus[0].vgpu.as_ref().unwrap().vf.as_deref(),
        Some("0000:61:00.5")
    );
    assert_eq!(
        launched(&env, v.id)[0].source,
        GpuSource::Pci("0000:61:00.5".into())
    );
    stopped(&env, v.id).await;
    assert_eq!(sys.read(current), "0");
}

/// 실패 되돌림: QEMU가 켜지지 못하면 만든 VF 형식을 0으로 되돌리고 `last_error`를 남긴다. 둘째 청구를 만들지 못하면
/// 첫째 것을 되돌린다(QEMU를 띄우지 않음).
#[tokio::test]
async fn failures_undo_what_was_made() {
    let sys = Sys::new();
    sys.pci("0000:61:00.0", "nvidia", 0);
    sys.pci("0000:62:00.0", "nvidia", 0);
    sys.vf("0000:61:00.4", "0", "1155  : NVIDIA L40S-4Q\n");
    // 둘째 PF의 VF는 그 형식을 만들 수 없다(sysfs가 Raft 기록과 다름).
    sys.vf("0000:62:00.4", "0", "");
    let env = env_with(&sys).await;
    let mut devices = Vec::new();
    for (pf, vf) in [
        ("0000:61:00.0", "0000:61:00.4"),
        ("0000:62:00.0", "0000:62:00.4"),
    ] {
        let mut d = device(pf);
        d.vgpu_types = vec![vgpu_type("1155", "L40S-4Q", 1)];
        devices.push(d);
        devices.push(GpuDevice {
            vf_of: Some(pf.into()),
            ..device(vf)
        });
    }
    add_node(
        &env,
        devices,
        Some(VgpuMode::VendorVfio),
        &[
            ("a", GpuMode::Vgpu, &["0000:61:00.0"]),
            ("b", GpuMode::Vgpu, &["0000:62:00.0"]),
        ],
    )
    .await;
    let current = "sys/bus/pci/devices/0000:61:00.4/nvidia/current_vgpu_type";

    env.hv
        .fail_next_start(DriverError::InvalidSpec("no IOMMU group".into()));
    let one = gpu_vm(&env, "one", vec![request("a", Some("L40S-4Q"))]);
    env.create(&one).await;
    let got = env
        .wait(one.id, "failed", |v| v.status.last_error.is_some())
        .await;
    assert!(
        got.status
            .last_error
            .as_deref()
            .unwrap()
            .contains("no IOMMU group"),
        "{:?}",
        got.status
    );
    assert_eq!(sys.read(current), "0");
    assert!(got.status.gpus.is_empty());
    env.set_power(one.id, PowerState::Stopped).await;

    let two = gpu_vm(
        &env,
        "two",
        vec![request("a", Some("L40S-4Q")), request("b", Some("L40S-4Q"))],
    );
    match env.config.gpu_alloc.claim(&env.cluster, &two, None).await {
        Err(CpuRefusal::Cannot(m)) => assert_eq!(
            m,
            "GPU 0000:62:00.0 has no free VF that can create vGPU type 1155"
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(sys.read(current), "0");
    assert!(env.config.gpu_alloc.held().await.is_empty());
}

/// 동시 켜기: 같은 노드 GPU 잠금 안에서 고르므로 두 VM이 다른 GPU를 받고, 셋째는 모자람 글(노드 이름 없이)로 거절된다.
#[tokio::test]
async fn concurrent_starts_get_different_devices() {
    let sys = Sys::new();
    for a in ["0000:41:00.0", "0000:c1:00.0"] {
        sys.pci(a, "vfio-pci", 0);
    }
    let mut env = env_with(&sys).await;
    add_node(
        &env,
        vec![device("0000:41:00.0"), device("0000:c1:00.0")],
        None,
        &[(
            "pt",
            GpuMode::Passthrough,
            &["0000:41:00.0", "0000:c1:00.0"],
        )],
    )
    .await;
    // 먼저 할당기만으로: 작업자가 꺼진 VM의 예약을 풀지 않게 reconciler를 멈춘다.
    env.stop_reconciler().await;
    let mut a = gpu_vm(&env, "a", vec![request("pt", None)]);
    let mut b = gpu_vm(&env, "b", vec![request("pt", None)]);
    a.spec.power = PowerState::Stopped;
    b.spec.power = PowerState::Stopped;
    env.create(&a).await;
    env.create(&b).await;
    let alloc = env.config.gpu_alloc.clone();
    let (x, y) = tokio::join!(
        alloc.claim(&env.cluster, &a, None),
        alloc.claim(&env.cluster, &b, None)
    );
    let (x, y) = (x.unwrap(), y.unwrap());
    assert_ne!(x.assignments[0].address, y.assignments[0].address);
    let c = gpu_vm(&env, "c", vec![request("pt", None)]);
    match alloc.claim(&env.cluster, &c, None).await {
        Err(CpuRefusal::Waiting(m)) => assert!(m.contains("waiting for other VMs starting"), "{m}"),
        other => panic!("{other:?}"),
    }
    alloc.release(a.id, &[]).await;
    alloc.release(b.id, &[]).await;

    // 작업자 둘이 함께 켜도 같다.
    env.start_reconciler();
    env.set_power(a.id, PowerState::Running).await;
    env.set_power(b.id, PowerState::Running).await;
    let (ga, gb) = (running(&env, a.id).await, running(&env, b.id).await);
    assert_ne!(ga.status.gpus[0].address, gb.status.gpus[0].address);
    match alloc.claim(&env.cluster, &c, None).await {
        Err(CpuRefusal::Cannot(m)) => assert_eq!(
            m,
            "this node has only 0 of 1 GPU free in gpu pool pt (2 in use)"
        ),
        other => panic!("{other:?}"),
    }
}

/// 게스트 GPU 지표를 받는 곳(계획 94-6)
#[derive(Default)]
struct GpuSink(std::sync::Mutex<Vec<(Uuid, Vec<orbivisor_types::metrics::VmGpuSample>)>>);

impl orbivisor_reconciler::GuestInfoSink for GpuSink {
    fn put(&self, _vm: Uuid, _info: orbivisor_types::guest::GuestInfo) {}
    fn remove(&self, _vm: Uuid) {}
    fn put_gpus(&self, vm: Uuid, gpus: Vec<orbivisor_types::metrics::VmGpuSample>) {
        self.0.lock().unwrap().push((vm, gpus));
    }
}

/// 계획 94-6: `gpu_guest_metrics`인 passthrough VM은 게스트 에이전트로 `nvidia-smi`를 돌려(가짜 답) 할당 주소에 붙인 지표를
/// 캐시에 둔다. 설정이 꺼진 VM은 게스트에서 아무것도 돌리지 않는다.
#[tokio::test]
async fn guest_gpu_metrics_come_from_nvidia_smi_in_the_guest() {
    use orbivisor_driver::GuestAnswer;
    use orbivisor_types::metrics::GpuMetricSource;
    use orbivisor_types::vm::GuestAgentSpec;
    let sys = Sys::new();
    sys.pci("0000:41:00.0", "vfio-pci", 1);
    sys.pci("0000:42:00.0", "vfio-pci", 1);
    let sink = Arc::new(GpuSink::default());
    let s: Arc<dyn orbivisor_reconciler::GuestInfoSink> = sink.clone();
    let root = sys.root();
    let env = Env::start_with(|c| {
        c.gpu_alloc = Arc::new(GpuAllocator::new(c.node, root));
        c.guest_info = Some(s);
    })
    .await;
    add_node(
        &env,
        vec![device("0000:41:00.0"), device("0000:42:00.0")],
        None,
        &[(
            "pt",
            GpuMode::Passthrough,
            &["0000:41:00.0", "0000:42:00.0"],
        )],
    )
    .await;
    let mut on = gpu_vm(&env, "on", vec![request("pt", None)]);
    on.spec.guest_agent = Some(GuestAgentSpec::default());
    on.spec.gpu_guest_metrics = true;
    let mut off = gpu_vm(&env, "off", vec![request("pt", None)]);
    off.spec.guest_agent = Some(GuestAgentSpec::default());
    for v in [&on, &off] {
        env.hv.set_guest_agent(v.id, GuestAnswer::Ok);
        env.hv
            .set_guest_exec(v.id, "nvidia-smi", "63, 20, 4096, 46068\n");
        env.create(v).await;
    }
    let got = running(&env, on.id).await;
    running(&env, off.id).await;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !sink.0.lock().unwrap().iter().any(|(v, _)| *v == on.id) {
        assert!(std::time::Instant::now() < deadline, "no guest GPU metrics");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let (_, gpus) = sink
        .0
        .lock()
        .unwrap()
        .iter()
        .find(|(v, _)| *v == on.id)
        .cloned()
        .unwrap();
    assert_eq!(gpus.len(), 1);
    assert_eq!(gpus[0].address, got.status.gpus[0].address);
    assert_eq!(gpus[0].source, GpuMetricSource::Guest);
    assert_eq!(
        (gpus[0].util, gpus[0].fb_used_mib),
        (Some(63.0), Some(4096))
    );
    assert_eq!(
        env.hv.guest_exec_calls(on.id),
        [
            "nvidia-smi --query-gpu=utilization.gpu,utilization.memory,memory.used,memory.total --format=csv,noheader,nounits"
        ]
    );
    assert!(env.hv.guest_exec_calls(off.id).is_empty());
}

/// NUMA에 묶는 VM은 호스트 NUMA 노드가 같은 GPU를 먼저 받는다(설계 §7.1 NUMA, soft). 전용 CPU가 호스트 노드 1에만 있어
/// VM이 노드 1에 묶이고, 주소 순으로 앞인 노드 0의 GPU 대신 노드 1의 GPU를 고른다.
#[tokio::test]
async fn a_numa_bound_vm_gets_the_gpu_of_its_host_node() {
    use orbivisor_types::node::PLACEMENT;
    use orbivisor_types::numa::{CpuPolicy, HostNode, HostResources, NodeTopology};

    let sys = Sys::new();
    sys.pci("0000:41:00.0", "vfio-pci", 1);
    sys.pci("0000:c1:00.0", "vfio-pci", 1);
    let env = env_with(&sys).await;
    let mut far = device("0000:c1:00.0");
    far.numa_node = Some(1);
    let mut near = device("0000:41:00.0");
    near.numa_node = Some(0);
    add_node_with(
        &env,
        vec![near, far],
        None,
        &[(
            "pt",
            GpuMode::Passthrough,
            &["0000:41:00.0", "0000:c1:00.0"],
        )],
        |node| {
            node.spec.host_resources = Some(HostResources {
                reserved_memory_mib: None,
                reserved_cpus: "0".parse().unwrap(),
                dedicated_cpus: "2-3".parse().unwrap(),
                hugepages: Vec::new(),
            });
            node.status.features = vec![PLACEMENT.to_string()];
            node.status.topology = Some(NodeTopology {
                sockets: 2,
                threads_per_core: 1,
                cpus: "0-3".parse().unwrap(),
                nodes: vec![
                    HostNode {
                        id: 0,
                        cpus: "0-1".parse().unwrap(),
                        memory_mib: 16384,
                        hugepages: vec![],
                    },
                    HostNode {
                        id: 1,
                        cpus: "2-3".parse().unwrap(),
                        memory_mib: 16384,
                        hugepages: vec![],
                    },
                ],
                pinning: true,
                cpuset: true,
                ..NodeTopology::default()
            });
        },
    )
    .await;

    let mut v = gpu_vm(&env, "g", vec![request("pt", None)]);
    v.spec.cpu.cores = 2;
    v.spec.cpu.policy = CpuPolicy::Dedicated;
    env.create(&v).await;
    let got = running(&env, v.id).await;
    let hw = got.status.hardware.unwrap();
    assert_eq!(hw.host_placement.unwrap().host_nodes, [1]);
    assert_eq!(got.status.gpus[0].address, "0000:c1:00.0");
}

/// 계획 126 가짜 SR-IOV PF: 드라이버 `driver`, 켜진 VF 수 `enabled`, VF 넷(`.1`~`.4`, IOMMU 그룹, 드라이버 없음)
fn share_pf(sys: &Sys, pf: &str, driver: &str, enabled: u16) {
    sys.pci(pf, driver, 0);
    let d = sys.dev(pf);
    std::fs::write(d.join("sriov_numvfs"), format!("{enabled}\n")).unwrap();
    std::fs::write(d.join("sriov_drivers_autoprobe"), "1\n").unwrap();
    for i in 0..4u32 {
        let vf = format!("{}.{}", &pf[..10], i + 1);
        let v = sys.dev(&vf);
        std::fs::create_dir_all(&v).unwrap();
        std::os::unix::fs::symlink(
            format!("../../../../kernel/iommu_groups/{}", 70 + i),
            v.join("iommu_group"),
        )
        .unwrap();
        std::os::unix::fs::symlink(format!("../{vf}"), d.join(format!("virtfn{i}"))).unwrap();
    }
}

fn share_device(
    pf: &str,
    vendor: GpuVendor,
    vendor_id: &str,
    device_id: &str,
    driver: &str,
    total: u16,
    enabled: u16,
) -> GpuDevice {
    let mut d = GpuDevice {
        vendor,
        vendor_id: vendor_id.into(),
        device_id: device_id.into(),
        driver: Some(driver.into()),
        vfs: Some(orbivisor_types::gpu::SriovVfs { total, enabled }),
        ..device(pf)
    };
    let kind = orbivisor_types::gpu::share_driver(&d, false).unwrap();
    d.vgpu_types = orbivisor_types::gpu::share_types(&d, kind);
    d
}

/// 계획 126 Intel xe: 빈 GPU의 VF 수를 형식(`FLEX170-4`)에 맞춰 바꾸고(autoprobe 0 → 0 → 4) 첫 VF를 vfio-pci에 묶어 넘긴다.
/// 둘째 VM은 다음 VF를 받고, 끄면 VF는 그대로 둔다(VF 수도 그대로).
#[tokio::test]
async fn intel_vf_count_follows_the_profile() {
    let sys = Sys::new();
    let pf = "0000:4d:00.0";
    share_pf(&sys, pf, "xe", 2);
    let env = env_with(&sys).await;
    add_node(
        &env,
        vec![share_device(
            pf,
            GpuVendor::Intel,
            "8086",
            "56c0",
            "xe",
            31,
            2,
        )],
        None,
        &[("flex", GpuMode::Vgpu, &[pf])],
    )
    .await;
    let a = gpu_vm(&env, "a", vec![request("flex", Some("FLEX170-4"))]);
    env.create(&a).await;
    let got = running(&env, a.id).await;
    let dev = "sys/bus/pci/devices/0000:4d:00";
    assert_eq!(sys.read(&format!("{dev}.0/sriov_drivers_autoprobe")), "0");
    assert_eq!(sys.read(&format!("{dev}.0/sriov_numvfs")), "4");
    assert_eq!(sys.read(&format!("{dev}.1/driver_override")), "vfio-pci");
    assert_eq!(sys.read("sys/bus/pci/drivers_probe"), "0000:4d:00.1");
    let slot = got.status.gpus[0].vgpu.as_ref().unwrap();
    assert_eq!(slot.vf.as_deref(), Some("0000:4d:00.1"));
    assert_eq!(slot.type_id, "sriov-4");
    assert_eq!(
        launched(&env, a.id)[0].source,
        GpuSource::Pci("0000:4d:00.1".into())
    );
    let b = gpu_vm(&env, "b", vec![request("flex", Some("FLEX170-4"))]);
    env.create(&b).await;
    running(&env, b.id).await;
    assert_eq!(
        launched(&env, b.id)[0].source,
        GpuSource::Pci("0000:4d:00.2".into())
    );
    stopped(&env, a.id).await;
    assert_eq!(sys.read(&format!("{dev}.0/sriov_numvfs")), "4");
}

/// 계획 126 보안 검토: 노드 설정이 뺀(`exclude`) VF는 주지 않고 다음 VF를 준다.
#[tokio::test]
async fn an_excluded_vf_is_not_handed_out() {
    let sys = Sys::new();
    let pf = "0000:4d:00.0";
    share_pf(&sys, pf, "xe", 4);
    let env = env_with(&sys).await;
    add_node_with(
        &env,
        vec![share_device(
            pf,
            GpuVendor::Intel,
            "8086",
            "56c0",
            "xe",
            31,
            4,
        )],
        None,
        &[("flex", GpuMode::Vgpu, &[pf])],
        |n| {
            n.spec.gpu = Some(orbivisor_types::gpu::NodeGpuConfig {
                exclude: vec!["0000:4d:00.1".into()],
                ..Default::default()
            })
        },
    )
    .await;
    let a = gpu_vm(&env, "a", vec![request("flex", Some("FLEX170-4"))]);
    env.create(&a).await;
    running(&env, a.id).await;
    assert_eq!(
        launched(&env, a.id)[0].source,
        GpuSource::Pci("0000:4d:00.2".into())
    );
}

/// 계획 126 AMD GIM: VF 수는 GIM 것 — 켜진 수(8)의 형식이면 VF를 주고 `sriov_numvfs`에 쓰지 않는다. sysfs의 수가 형식과
/// 다르면(GIM을 다시 올림) 켜지 않고 까닭을 남긴다.
#[tokio::test]
async fn amd_gim_vfs_are_used_as_they_are() {
    let sys = Sys::new();
    let pf = "0000:05:00.0";
    share_pf(&sys, pf, "gim", 8);
    let env = env_with(&sys).await;
    add_node(
        &env,
        vec![share_device(
            pf,
            GpuVendor::Amd,
            "1002",
            "74a1",
            "gim",
            8,
            8,
        )],
        None,
        &[("mi300x", GpuMode::Vgpu, &[pf])],
    )
    .await;
    let a = gpu_vm(&env, "a", vec![request("mi300x", Some("MI300X-8"))]);
    env.create(&a).await;
    running(&env, a.id).await;
    assert_eq!(
        launched(&env, a.id)[0].source,
        GpuSource::Pci("0000:05:00.1".into())
    );
    assert_eq!(
        sys.read("sys/bus/pci/devices/0000:05:00.0/sriov_numvfs"),
        "8"
    );
    assert_eq!(
        sys.read("sys/bus/pci/devices/0000:05:00.0/sriov_drivers_autoprobe"),
        "1"
    );
    stopped(&env, a.id).await;
    std::fs::write(sys.dev(pf).join("sriov_numvfs"), "1\n").unwrap();
    let b = gpu_vm(&env, "b", vec![request("mi300x", Some("MI300X-8"))]);
    env.create(&b).await;
    let refused = env
        .wait(b.id, "refused", |v| {
            v.status
                .last_error
                .as_deref()
                .is_some_and(|e| e.contains("AMD GIM set 1 VFs"))
        })
        .await;
    assert!(refused.status.gpus.is_empty());
}
