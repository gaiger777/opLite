//! 모델별 찾기(계획 95): 실제 장치가 없어 PCI id·클래스를 출처(pci.ids·커널 드라이버·제조사 문서)대로 적은 가짜 sysfs 트리를
//! 시험마다 만든다 — HGX H100(NVSwitch 넷), HGX B300, H200 NVL·A100(NVML 이름이 표보다 앞섬), NPU 한 노드(Rebellions·
//! FuriosaAI·Gaudi·Tenstorrent·Ascend·MI300X·모르는 가속기), NPU hwmon 지표. 찾은 결과로 준비 점검까지 본다.
#![cfg(unix)]

use std::collections::BTreeSet;

use orbivisor_driver::gpu::{FakeNvml, NoNvml, NvmlGpu, NvmlSample, discover, sysfs_metrics};
use orbivisor_types::gpu::{
    AccelKind, CheckState, GpuMode, GpuPool, GpuPoolSpec, GpuSelector, GpuVendor, NodeGpuConfig,
    gpu_check,
};

/// 가짜 장치 하나: 주소, vendor, device, class
type Dev<'a> = (&'a str, &'a str, &'a str, &'a str);

/// IOMMU·vfio가 켜진 노드의 가짜 sysfs. 장치마다 제 IOMMU 그룹(10부터)과 NUMA 0.
fn tree(devices: &[Dev]) -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let w = |rel: &str, text: &str| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    std::fs::create_dir_all(root.join("sys/class/iommu/dmar0")).unwrap();
    std::fs::create_dir_all(root.join("sys/bus/pci/drivers/vfio-pci")).unwrap();
    w("proc/interrupts", " 40: 0 IR-PCI-MSI 524288-edge vfio\n");
    for (n, (address, vendor, device, class)) in devices.iter().enumerate() {
        let dir = format!("sys/bus/pci/devices/{address}");
        w(&format!("{dir}/vendor"), &format!("0x{vendor}\n"));
        w(&format!("{dir}/device"), &format!("0x{device}\n"));
        w(&format!("{dir}/class"), &format!("0x{class}\n"));
        w(&format!("{dir}/numa_node"), "0\n");
        let group = 10 + n;
        w(
            &format!("sys/kernel/iommu_groups/{group}/devices/{address}"),
            "",
        );
        std::os::unix::fs::symlink(
            format!("../../../kernel/iommu_groups/{group}"),
            root.join(&dir).join("iommu_group"),
        )
        .unwrap();
    }
    t
}

fn pool(name: &str, mode: GpuMode, vendor: &str, device: &str) -> GpuPool {
    GpuPool::new(
        name,
        GpuPoolSpec {
            mode,
            select: Some(GpuSelector {
                vendor_id: vendor.into(),
                device_ids: vec![device.into()],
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

/// HGX H100: GPU 여덟(0x0302)과 NVSwitch 넷(`10de:22a3`). NVML이 없어도 표의 이름이 붙고 NVSwitch는 GPU가 아니다.
/// passthrough 풀이면 준비 점검이 Fabric Manager를 안내한다.
#[test]
fn hgx_h100_with_nvswitches() {
    let gpus: Vec<String> = (0..8)
        .map(|i| format!("0000:{:02x}:00.0", 0x18 + i * 0x10))
        .collect();
    let mut devs: Vec<Dev> = gpus
        .iter()
        .map(|a| (a.as_str(), "10de", "2330", "030200"))
        .collect();
    let switches = [
        "0000:05:00.0",
        "0000:06:00.0",
        "0000:07:00.0",
        "0000:08:00.0",
    ];
    devs.extend(switches.iter().map(|a| (*a, "10de", "22a3", "068000")));
    let t = tree(&devs);
    let found = discover(t.path(), &NoNvml);
    assert_eq!(found.devices.len(), 8);
    assert_eq!(found.nvswitches, switches);
    for d in &found.devices {
        assert_eq!(d.model, "NVIDIA H100 SXM5 80GB");
        assert_eq!((d.vendor, d.kind), (GpuVendor::Nvidia, AccelKind::Gpu));
    }
    let pt = pool("h100", GpuMode::Passthrough, "10de", "2330");
    let lines = gpu_check(
        "n1",
        &BTreeSet::new(),
        &found,
        &NodeGpuConfig::default(),
        &[&pt],
    );
    let fabric = lines.iter().find(|l| l.item == "nvlink fabric").unwrap();
    assert_eq!(fabric.state, CheckState::Warn);
    assert!(fabric.detail.starts_with("4 NVSwitches (HGX board)"));
    assert_eq!(
        lines
            .iter()
            .filter(
                |l| l.state == CheckState::Warn && l.detail.ends_with("vfio-pci for gpu pool h100")
            )
            .count(),
        8
    );
}

/// HGX B300: NVSwitch가 PCI에 없다 — GPU id(`3182`)로 Blackwell HGX를 알아 NVLSM까지 안내한다.
#[test]
fn hgx_b300_without_pci_nvswitches() {
    let t = tree(&[
        ("0000:18:00.0", "10de", "3182", "030200"),
        ("0000:2a:00.0", "10de", "3182", "030200"),
    ]);
    let found = discover(t.path(), &NoNvml);
    assert!(found.nvswitches.is_empty());
    assert_eq!(found.devices[0].model, "NVIDIA B300 SXM6 AC");
    let pt = pool("b300", GpuMode::Passthrough, "10de", "3182");
    let lines = gpu_check(
        "n1",
        &BTreeSet::new(),
        &found,
        &NodeGpuConfig::default(),
        &[&pt],
    );
    let fabric = lines.iter().find(|l| l.item == "nvlink fabric").unwrap();
    assert_eq!(fabric.state, CheckState::Warn);
    assert!(fabric.detail.contains("Fabric Manager and NVLSM"));
    // MIG 풀의 배치는 B300 표로 본다.
    let mut mig = pool("b300", GpuMode::Mig, "10de", "3182");
    mig.spec.mig_layout = vec!["7g.180gb".into()];
    let lines = gpu_check(
        "n1",
        &BTreeSet::new(),
        &found,
        &NodeGpuConfig::default(),
        &[&mig],
    );
    let layout = lines
        .iter()
        .find(|l| l.item == "0000:18:00.0 mig layout")
        .unwrap();
    assert_eq!(layout.state, CheckState::Warn);
    assert!(
        layout
            .detail
            .contains("7g.180gb is not a MIG profile of NVIDIA B300 SXM6 AC")
    );
}

/// H200 NVL·A100 PCIe: NVML 이름이 표보다 앞서고, NVML이 모르는 장치는 표 이름이다.
#[test]
fn nvml_name_wins_over_the_table() {
    let t = tree(&[
        ("0000:41:00.0", "10de", "233b", "030200"),
        ("0000:c1:00.0", "10de", "20b5", "030200"),
    ]);
    let nvml = FakeNvml {
        gpus: vec![NvmlGpu {
            index: 0,
            address: "0000:41:00.0".into(),
            name: "NVIDIA H200 NVL".into(),
            memory_mib: 143771,
        }],
        ..Default::default()
    };
    let found = discover(t.path(), &nvml);
    assert_eq!(found.devices[0].model, "NVIDIA H200 NVL");
    assert_eq!(found.devices[0].memory_mib, Some(143771));
    assert_eq!(found.devices[1].model, "NVIDIA A100 PCIe 80GB");
    assert_eq!(found.devices[1].memory_mib, None);
}

/// NPU 한 노드: 처리 가속기(0x1200)는 제조사마다 NPU, AMD Instinct MI300X(0x1200)는 GPU, Huawei iBMC VGA(0x0300)는 GPU,
/// pci.ids에 없는 Ascend와 모르는 제조사의 가속기는 이름 없이 NPU다.
#[test]
fn npus_are_found_by_class() {
    let t = tree(&[
        ("0000:03:00.0", "19e5", "1711", "030000"),
        ("0000:1a:00.0", "1eff", "2130", "120000"),
        ("0000:1b:00.0", "1ed2", "0001", "120000"),
        ("0000:1c:00.0", "1da3", "1060", "120000"),
        ("0000:1d:00.0", "1e52", "b140", "120000"),
        ("0000:1e:00.0", "19e5", "d500", "120000"),
        ("0000:1f:00.0", "1002", "74a1", "120000"),
        ("0000:20:00.0", "1234", "5678", "120000"),
        // GPU 클래스가 아닌 장치(Huawei NIC)는 찾지 않는다.
        ("0000:30:00.0", "19e5", "0200", "020000"),
    ]);
    let found = discover(t.path(), &NoNvml);
    let got: Vec<(&str, GpuVendor, AccelKind, &str)> = found
        .devices
        .iter()
        .map(|d| (d.address.as_str(), d.vendor, d.kind, d.model.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ("0000:03:00.0", GpuVendor::Huawei, AccelKind::Gpu, ""),
            (
                "0000:1a:00.0",
                GpuVendor::Rebellions,
                AccelKind::Npu,
                "Rebellions RBLN-CR13"
            ),
            (
                "0000:1b:00.0",
                GpuVendor::Furiosa,
                AccelKind::Npu,
                "FuriosaAI RNGD"
            ),
            (
                "0000:1c:00.0",
                GpuVendor::Habana,
                AccelKind::Npu,
                "Intel Gaudi3"
            ),
            (
                "0000:1d:00.0",
                GpuVendor::Tenstorrent,
                AccelKind::Npu,
                "Tenstorrent Blackhole"
            ),
            ("0000:1e:00.0", GpuVendor::Huawei, AccelKind::Npu, ""),
            (
                "0000:1f:00.0",
                GpuVendor::Amd,
                AccelKind::Gpu,
                "AMD Instinct MI300X"
            ),
            ("0000:20:00.0", GpuVendor::Other, AccelKind::Npu, ""),
        ]
    );
    assert!(found.nvidia.is_none() && found.nvswitches.is_empty());
    // NPU passthrough 풀은 GPU와 같은 줄이다(vfio-pci에 아직 안 묶임 → 노드가 묶는다는 경고).
    let pt = pool("rbln", GpuMode::Passthrough, "1eff", "2130");
    let lines = gpu_check(
        "n1",
        &BTreeSet::new(),
        &found,
        &NodeGpuConfig::default(),
        &[&pt],
    );
    let line = lines.iter().find(|l| l.item == "0000:1a:00.0").unwrap();
    assert_eq!(line.state, CheckState::Warn);
    assert_eq!(
        line.detail,
        "bound to no driver; the node binds it to vfio-pci for gpu pool rbln"
    );
    assert!(lines.iter().all(|l| !l.item.starts_with("nvidia")));
}

/// NPU 지표: 장치 아래 hwmon의 온도·전력만(사용률·메모리는 제조사 CLI라 없음).
#[test]
fn npu_hwmon_metrics() {
    let t = tree(&[("0000:1d:00.0", "1e52", "b140", "120000")]);
    let hw = t
        .path()
        .join("sys/bus/pci/devices/0000:1d:00.0/hwmon/hwmon4");
    std::fs::create_dir_all(&hw).unwrap();
    std::fs::write(hw.join("temp1_input"), "48500\n").unwrap();
    std::fs::write(hw.join("power1_average"), "75000000\n").unwrap();
    assert_eq!(
        sysfs_metrics::read(t.path(), "0000:1d:00.0"),
        Some(NvmlSample {
            temp_c: Some(48.5),
            power_w: Some(75.0),
            ..Default::default()
        })
    );
    // hwmon이 없는 NPU는 표본이 없다.
    let bare = tree(&[("0000:1a:00.0", "1eff", "2130", "120000")]);
    assert_eq!(sysfs_metrics::read(bare.path(), "0000:1a:00.0"), None);
}
