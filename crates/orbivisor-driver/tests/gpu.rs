//! 노드 GPU 찾기·묶기(계획 94-2): 가짜 sysfs 고정물 일곱(`fixtures/sysfs-*/`)으로 `discover` 결과를 기대 JSON(`expected.json`)과
//! 비교하고, 쓰기 가능한 가짜 트리에서 묶기·VF·치우기의 쓰기 차례를 본다. 기대 JSON을 다시 만들려면 `UPDATE_GPU_FIXTURES=1`.
#![cfg(unix)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use orbivisor_driver::gpu::{
    FakeNvml, NoNvml, Nvml, NvmlGpu, VendorTypes, bind_vfio, discover, discover_with,
    restore_driver, set_numvfs, sweep,
};
use orbivisor_types::gpu::{MigInstance, MigState};
use uuid::Uuid;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(format!("sysfs-{name}"))
}

/// A100: NVML이 이름·메모리·MIG(3g.40gb + 2g.20gb ×2)를 준다.
fn a100_nvml() -> FakeNvml {
    FakeNvml {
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
                instances: ["3g.40gb", "2g.20gb", "2g.20gb"]
                    .iter()
                    .enumerate()
                    .map(|(n, p)| MigInstance {
                        gi: n as u32 + 1,
                        profile: p.to_string(),
                        placement: [0, 4, 6][n],
                    })
                    .collect(),
                ..Default::default()
            },
        )]),
        ..Default::default()
    }
}

#[test]
fn discover_matches_fixtures() {
    let a100 = a100_nvml();
    let cases: [(&str, &dyn Nvml); 10] = [
        ("a100-mig", &a100),
        ("l40s-vfio", &NoNvml),
        ("t4-mdev", &NoNvml),
        ("mi210-vf", &NoNvml),
        ("flex-vf", &NoNvml),
        ("shared-group", &NoNvml),
        ("no-iommu", &NoNvml),
        // 계획 126: Intel Flex 170 xe SR-IOV·AMD MI300X GIM·Intel GVT-g 내장 GPU
        ("flex170-xe", &NoNvml),
        ("mi300x-gim", &NoNvml),
        ("gvt-igpu", &NoNvml),
    ];
    let update = std::env::var_os("UPDATE_GPU_FIXTURES").is_some();
    for (name, nvml) in cases {
        let dir = fixture(name);
        let got = serde_json::to_value(discover(&dir, nvml)).unwrap();
        let path = dir.join("expected.json");
        if update {
            std::fs::write(&path, serde_json::to_string_pretty(&got).unwrap() + "\n").unwrap();
            continue;
        }
        let want: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            got,
            want,
            "{name}: {}",
            serde_json::to_string_pretty(&got).unwrap()
        );
    }
}

#[test]
fn nvml_error_is_reported() {
    let nvml = FakeNvml {
        error: Some("nvml timed out".into()),
        ..Default::default()
    };
    let gpus = discover(&fixture("a100-mig"), &nvml);
    assert_eq!(gpus.error.as_deref(), Some("nvml timed out"));
    assert_eq!(gpus.devices.len(), 1);
    assert_eq!(gpus.devices[0].mig, None);
}

/// GPU 없는 노드(macOS 개발기 — sysfs 자체가 없음): 장치 없음, IOMMU·vfio·NVIDIA 없음.
#[test]
fn no_sysfs_no_gpus() {
    let dir = tempfile::tempdir().unwrap();
    let gpus = discover(dir.path(), &NoNvml);
    assert!(gpus.devices.is_empty());
    assert_eq!(gpus, Default::default());
}

/// 쓰기 가능한 가짜 장치 트리: `devices/<a>/driver` → `drivers/<driver>`, 드라이버마다 `unbind`, `drivers_probe`
struct Tree(tempfile::TempDir);

impl Tree {
    fn new(devices: &[(&str, Option<&str>)]) -> Self {
        let t = Tree(tempfile::tempdir().unwrap());
        let pci = t.root().join("sys/bus/pci");
        std::fs::create_dir_all(pci.join("drivers/vfio-pci")).unwrap();
        std::fs::write(pci.join("drivers/vfio-pci/unbind"), "").unwrap();
        std::fs::write(pci.join("drivers_probe"), "").unwrap();
        for (a, driver) in devices {
            let d = pci.join("devices").join(a);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("driver_override"), "(null)").unwrap();
            if let Some(driver) = driver {
                std::fs::create_dir_all(pci.join("drivers").join(driver)).unwrap();
                std::fs::write(pci.join("drivers").join(driver).join("unbind"), "").unwrap();
                std::os::unix::fs::symlink(format!("../../drivers/{driver}"), d.join("driver"))
                    .unwrap();
            }
        }
        t
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.root().join(rel)).unwrap()
    }
}

fn writes(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(p, v)| (p.to_string(), v.to_string()))
        .collect()
}

#[test]
fn bind_vfio_write_order() {
    let t = Tree::new(&[
        ("0000:01:00.0", Some("nvidia")),
        ("0000:01:00.1", Some("snd_hda_intel")),
        ("0000:02:00.0", Some("vfio-pci")),
    ]);
    let log = bind_vfio(t.root(), "0000:01:00.0", &["0000:01:00.1".into()]).unwrap();
    assert_eq!(
        log,
        writes(&[
            (
                "sys/bus/pci/devices/0000:01:00.0/driver_override",
                "vfio-pci"
            ),
            (
                "sys/bus/pci/devices/0000:01:00.0/driver/unbind",
                "0000:01:00.0"
            ),
            ("sys/bus/pci/drivers_probe", "0000:01:00.0"),
            (
                "sys/bus/pci/devices/0000:01:00.1/driver_override",
                "vfio-pci"
            ),
            (
                "sys/bus/pci/devices/0000:01:00.1/driver/unbind",
                "0000:01:00.1"
            ),
            ("sys/bus/pci/drivers_probe", "0000:01:00.1"),
        ])
    );
    assert_eq!(t.read("sys/bus/pci/drivers/nvidia/unbind"), "0000:01:00.0");
    assert_eq!(
        t.read("sys/bus/pci/drivers/snd_hda_intel/unbind"),
        "0000:01:00.1"
    );
    assert_eq!(
        t.read("sys/bus/pci/devices/0000:01:00.0/driver_override"),
        "vfio-pci"
    );
    // 이미 vfio-pci면 쓰지 않는다.
    assert!(bind_vfio(t.root(), "0000:02:00.0", &[]).unwrap().is_empty());

    // 되돌리기: vfio-pci에 묶인 것만
    let log = restore_driver(t.root(), "0000:02:00.0", &[]).unwrap();
    assert_eq!(
        log,
        writes(&[
            ("sys/bus/pci/devices/0000:02:00.0/driver_override", "\n"),
            (
                "sys/bus/pci/devices/0000:02:00.0/driver/unbind",
                "0000:02:00.0"
            ),
            ("sys/bus/pci/drivers_probe", "0000:02:00.0"),
        ])
    );
    assert!(
        restore_driver(t.root(), "0000:01:00.0", &[])
            .unwrap()
            .is_empty()
    );
    // 없는 장치는 오류(경로를 담음)
    let err = bind_vfio(t.root(), "0000:09:00.0", &[]).unwrap_err();
    assert!(
        err.to_string().contains("0000:09:00.0/driver_override"),
        "{err}"
    );
}

#[test]
fn numvfs_goes_through_zero() {
    let t = Tree::new(&[("0000:c1:00.0", Some("amdgpu"))]);
    let rel = "sys/bus/pci/devices/0000:c1:00.0/sriov_numvfs";
    std::fs::write(t.root().join(rel), "0\n").unwrap();
    assert_eq!(
        set_numvfs(t.root(), "0000:c1:00.0", 4).unwrap(),
        writes(&[(rel, "4")])
    );
    assert_eq!(set_numvfs(t.root(), "0000:c1:00.0", 4).unwrap(), vec![]);
    assert_eq!(
        set_numvfs(t.root(), "0000:c1:00.0", 2).unwrap(),
        writes(&[(rel, "0"), (rel, "2")])
    );
    assert_eq!(
        set_numvfs(t.root(), "0000:c1:00.0", 0).unwrap(),
        writes(&[(rel, "0")])
    );
}

#[test]
fn sweep_removes_leftovers_only() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    let keep = Uuid::from_u128(1);
    let stale = Uuid::from_u128(2);
    let types =
        root.join("sys/bus/pci/devices/0000:3b:00.0/mdev_supported_types/nvidia-222/devices");
    std::fs::create_dir_all(&types).unwrap();
    for u in [keep, stale] {
        std::fs::write(types.join(u.to_string()), "").unwrap();
        let m = root.join(format!("sys/bus/mdev/devices/{u}"));
        std::fs::create_dir_all(&m).unwrap();
        std::fs::write(m.join("remove"), "").unwrap();
    }
    for (vf, current) in [
        ("0000:41:00.4", "1155"),
        ("0000:41:00.5", "1155"),
        ("0000:41:00.6", "0"),
    ] {
        let d = root.join(format!("sys/bus/pci/devices/{vf}/nvidia"));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("current_vgpu_type"), format!("{current}\n")).unwrap();
    }
    let log = sweep(
        root,
        &["0000:3b:00.0".into()],
        &[
            "0000:41:00.4".into(),
            "0000:41:00.5".into(),
            "0000:41:00.6".into(),
        ],
        &BTreeSet::from([keep]),
        &BTreeSet::from(["0000:41:00.4".to_string()]),
    )
    .unwrap();
    assert_eq!(
        log,
        vec![
            (
                format!("sys/bus/mdev/devices/{stale}/remove"),
                "1".to_string()
            ),
            (
                "sys/bus/pci/devices/0000:41:00.5/nvidia/current_vgpu_type".to_string(),
                "0".to_string()
            ),
        ]
    );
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

/// 94-4: 벤더 VFIO VF가 모두 차면 VF마다 `creatable_vgpu_types`가 빈다. 노드 루프가 들고 있는 형식 표(`VendorTypes`)로
/// PF의 형식 목록과 지금 형식을 잃지 않는다(표가 없으면 비게 보인다 — 94-2의 모양).
#[test]
fn vendor_vfio_types_survive_full_vfs() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().join("root");
    copy_tree(&fixture("l40s-vfio"), &root);
    let mut known = VendorTypes::new();
    let first = discover_with(&root, &NoNvml, &mut known);
    let pf = |g: &orbivisor_types::gpu::NodeGpus| g.device("0000:41:00.0").unwrap().clone();
    let names = |d: &orbivisor_types::gpu::GpuDevice| -> Vec<String> {
        d.vgpu_types.iter().map(|t| t.name.clone()).collect()
    };
    assert_eq!(names(&pf(&first)), ["L40S-4Q", "L40S-12Q"]);
    // 남은 VF에도 L40S-4Q를 쓴다 — 이제 어느 VF도 만들 수 있는 형식을 알리지 않는다.
    let vf = root.join("sys/bus/pci/devices/0000:41:00.4/nvidia");
    std::fs::write(vf.join("current_vgpu_type"), "1155\n").unwrap();
    std::fs::write(vf.join("creatable_vgpu_types"), "ID    : vGPU Name\n").unwrap();
    let full = discover_with(&root, &NoNvml, &mut known);
    assert_eq!(names(&pf(&full)), ["L40S-4Q", "L40S-12Q"]);
    assert_eq!(pf(&full).current_vgpu_type.as_deref(), Some("L40S-4Q"));
    let forgotten = discover(&root, &NoNvml);
    assert!(pf(&forgotten).vgpu_types.is_empty());
    assert_eq!(pf(&forgotten).current_vgpu_type, None);
}

/// 계획 94-6: AMD·Intel sysfs 지표 고정물(`fixtures/metrics-{amd,intel}/`). AMD는 사용률·VRAM·hwmon 온도·전력, Intel은 온도와
/// `gt_act_freq_mhz`이고 사용률이 없다. 장치 디렉터리가 없으면 `None`이다.
#[test]
fn sysfs_metrics_of_amd_and_intel() {
    use orbivisor_driver::gpu::{NvmlSample, sysfs_metrics};
    let dir = |name: &str| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name)
    };
    assert_eq!(
        sysfs_metrics::read(&dir("metrics-amd"), "0000:c1:00.0"),
        Some(NvmlSample {
            util_percent: Some(37.0),
            fb_used_mib: Some(16384),
            fb_total_mib: Some(65520),
            temp_c: Some(61.0),
            power_w: Some(212.0),
            ..Default::default()
        })
    );
    assert_eq!(
        sysfs_metrics::read(&dir("metrics-intel"), "0000:4d:00.0"),
        Some(NvmlSample {
            temp_c: Some(54.0),
            sm_clock_mhz: Some(1650.0),
            ..Default::default()
        })
    );
    assert_eq!(
        sysfs_metrics::read(&dir("metrics-amd"), "0000:99:00.0"),
        None
    );
}
