//! 노드 GPU 찾기(설계 §4.1): sysfs·procfs 뿌리(`{root}/sys`·`{root}/proc`)를 읽어 [`NodeGpus`]를 만든다. 시험은 가짜 트리를 쓴다.
//! 계획 95: NPU도 같은 클래스(0x1200)로 찾아 종류(`kind`)를 달고, NVML이 없으면 알려진 PCI id 표의 이름을 쓰며, HGX
//! NVSwitch를 따로 모은다.
//! 읽기만 한다 — 묶기·VF·MIG는 [`super::bind`]·[`super::nvidia`]. VM 사용(`in_use_by`)은 부르는 쪽(노드 루프)이 채운다.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use orbivisor_types::gpu::{
    AccelKind, GpuDevice, GpuIsolation, GpuVendor, IommuState, NodeGpus, NvidiaHost, SriovVfs,
    VfSchedule, VgpuMode, VgpuType, is_nvswitch, known_model, same_slot, share_driver, share_types,
};

use super::nvidia::{
    Nvml, framebuffer_of, mig_profile_of, parse_creatable, parse_driver_version,
    parse_mdev_description, type_name,
};

/// GPU로 보는 PCI 클래스(앞 네 자리): VGA·3D·표시 기타·가속기
const GPU_CLASSES: [&str; 4] = ["0300", "0302", "0380", "1200"];
/// PCI-PCI 다리 클래스
const PCI_BRIDGE: &str = "0604";

/// 파일 내용(앞뒤 공백 없이). 없거나 못 읽으면 None.
pub(crate) fn read(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
}

/// 링크가 가리키는 곳의 마지막 이름(`driver` → `nvidia`, `iommu_group` → `40`)
pub(crate) fn link_name(path: &Path) -> Option<String> {
    let target = std::fs::read_link(path).ok()?;
    target.file_name()?.to_str().map(str::to_string)
}

/// 디렉터리의 이름들(점으로 시작하는 것 빼고, 이름 순)
pub(crate) fn names(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .filter(|n| !n.starts_with('.'))
        .collect();
    out.sort();
    out
}

/// `0x10de` → `10de`
fn hex_id(text: &str) -> String {
    text.trim_start_matches("0x").to_lowercase()
}

/// `/sys/bus/pci/devices`
pub(crate) fn pci_devices(root: &Path) -> PathBuf {
    root.join("sys/bus/pci/devices")
}

/// 벤더 VFIO PF마다 본 vGPU 형식 표(PF 주소 → 형식 번호 → 이름). VF에 형식을 쓰면 그 VF의 `creatable_vgpu_types`가
/// 비므로, 모든 VF가 차도 형식 목록·지금 형식을 잃지 않게 노드 루프가 들고 있다가 [`discover_with`]에 넘긴다(94-4).
pub type VendorTypes = BTreeMap<String, BTreeMap<String, String>>;

/// 노드의 GPU를 찾는다. GPU가 없으면 `devices`가 빈 값이다(노드 루프가 `gpus: None`으로 쓴다).
pub fn discover(root: &Path, nvml: &dyn Nvml) -> NodeGpus {
    discover_with(root, nvml, &mut VendorTypes::new())
}

/// [`discover`]와 같되 벤더 VFIO 형식 표 `known`에 이번에 본 형식을 더하고 그 표로 PF의 형식·지금 형식을 정한다.
pub fn discover_with(root: &Path, nvml: &dyn Nvml, known: &mut VendorTypes) -> NodeGpus {
    let sys = root.join("sys");
    let devices_dir = pci_devices(root);
    let all = names(&devices_dir);
    let (nvml_gpus, mut error) = match nvml.gpus() {
        Ok(g) => (g, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    let by_address: BTreeMap<&str, _> = nvml_gpus.iter().map(|g| (g.address.as_str(), g)).collect();
    let mut devices = Vec::new();
    let mut nvswitches = Vec::new();
    for address in &all {
        let dir = devices_dir.join(address);
        let class = read(&dir.join("class")).unwrap_or_default();
        let class = hex_id(&class);
        let vendor_id = hex_id(&read(&dir.join("vendor")).unwrap_or_default());
        let device_id = hex_id(&read(&dir.join("device")).unwrap_or_default());
        // HGX NVSwitch(계획 95): GPU가 아니고 클래스도 확인하지 못해 device id로 안다.
        if is_nvswitch(&vendor_id, &device_id) {
            nvswitches.push(address.clone());
            continue;
        }
        if !GPU_CLASSES.iter().any(|c| class.starts_with(c)) {
            continue;
        }
        let iommu_group = link_name(&dir.join("iommu_group")).and_then(|g| g.parse().ok());
        let vf_of = link_name(&dir.join("physfn"));
        let isolation = match iommu_group {
            None => GpuIsolation::NoIommu,
            Some(g) => {
                let others: Vec<String> =
                    names(&sys.join(format!("kernel/iommu_groups/{g}/devices")))
                        .into_iter()
                        .filter(|o| o != address && !same_slot(o, address))
                        // PCI 다리(`pcieport`)는 vfio가 그룹에 함께 있어도 받아 준다.
                        .filter(|o| {
                            !read(&devices_dir.join(o).join("class"))
                                .is_some_and(|c| hex_id(&c).starts_with(PCI_BRIDGE))
                        })
                        .collect();
                if others.is_empty() {
                    GpuIsolation::Isolated
                } else {
                    GpuIsolation::Shared { others }
                }
            }
        };
        // 같은 slot의 다른 함수(VF는 빼고)
        let functions = if vf_of.is_some() {
            Vec::new()
        } else {
            all.iter()
                .filter(|o| *o != address && same_slot(o, address))
                .filter(|o| link_name(&devices_dir.join(o).join("physfn")).is_none())
                .cloned()
                .collect()
        };
        let vfs = read(&dir.join("sriov_totalvfs"))
            .and_then(|t| t.parse().ok())
            .map(|total| SriovVfs {
                total,
                enabled: read(&dir.join("sriov_numvfs"))
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0),
            });
        let nv = by_address.get(address.as_str());
        let memory_mib = nv.map(|g| g.memory_mib).or_else(|| {
            read(&dir.join("mem_info_vram_total"))
                .and_then(|b| b.parse::<u64>().ok())
                .map(|b| b / (1024 * 1024))
        });
        let mig = match nv {
            Some(g) => match nvml.mig(g.index) {
                Ok(m) => m,
                Err(e) => {
                    error.get_or_insert(e);
                    None
                }
            },
            None => None,
        };
        let (vgpu_types, current_vgpu_type) = mdev_types(&dir);
        let vendor = GpuVendor::from_id(&vendor_id);
        let model = match nv {
            Some(g) => g.name.clone(),
            None => known_model(&vendor_id, &device_id)
                .map(|m| m.name.to_string())
                .unwrap_or_default(),
        };
        let mut device = GpuDevice {
            address: address.clone(),
            vendor,
            kind: AccelKind::of(vendor, &class),
            vendor_id,
            device_id,
            model,
            numa_node: read(&dir.join("numa_node")).and_then(|n| n.parse().ok()),
            iommu_group,
            isolation,
            driver: link_name(&dir.join("driver")),
            functions,
            vf_of,
            vfs,
            boot_vga: read(&dir.join("boot_vga")).as_deref() == Some("1"),
            memory_mib,
            mig,
            vgpu_types,
            current_vgpu_type,
            vf_schedule: None,
            in_use_by: Vec::new(),
        };
        // 계획 126: AMD MxGPU(GIM)·Intel SR-IOV(xe, i915 backports) PF의 몫 형식과 VF 시간 조각
        if device.vgpu_types.is_empty()
            && let Some(driver) = share_driver(&device, i915_iov(&dir))
        {
            device.vgpu_types = share_types(&device, driver);
            device.vf_schedule = vf_schedule(&dir);
        }
        devices.push(device);
    }
    let vendor_vfio = vendor_vfio_types(root, &mut devices, known);
    let mdev = devices
        .iter()
        .any(|d| d.vendor == GpuVendor::Nvidia && d.vf_of.is_none() && !d.vgpu_types.is_empty())
        && !vendor_vfio;
    let nvidia = read(&root.join("proc/driver/nvidia/version"))
        .and_then(|t| parse_driver_version(&t))
        .map(|driver| NvidiaHost {
            driver,
            vgpu_manager: mdev || vendor_vfio,
            mode: if vendor_vfio {
                Some(VgpuMode::VendorVfio)
            } else if mdev {
                Some(VgpuMode::Mdev)
            } else {
                None
            },
            nvml: nvml.available(),
        });
    let unsafe_interrupts = matches!(
        read(&sys.join("module/vfio_iommu_type1/parameters/allow_unsafe_interrupts")).as_deref(),
        Some("1" | "Y")
    );
    let remapping = read(&root.join("proc/interrupts")).is_some_and(|t| t.contains("IR-"));
    NodeGpus {
        iommu: IommuState {
            enabled: !names(&sys.join("class/iommu")).is_empty(),
            interrupt_remapping: remapping || unsafe_interrupts,
        },
        vfio: sys.join("bus/pci/drivers/vfio-pci").is_dir(),
        nvidia,
        devices,
        nvswitches,
        error,
    }
}

/// Intel i915 backports의 SR-IOV PF 디렉터리(`drm/card*/prelim_iov`, 옛 이름 `iov`)가 있다.
fn i915_iov(dir: &Path) -> bool {
    names(&dir.join("drm"))
        .iter()
        .filter(|c| c.starts_with("card"))
        .any(|c| {
            let card = dir.join("drm").join(c);
            card.join("prelim_iov").is_dir() || card.join("iov").is_dir()
        })
}

/// 첫 VF의 시간 조각: xe `sriov_admin/vf1/profile/*`(커널 6.19부터), i915 backports `drm/card*/prelim_iov/vf1/gt[0]/*`
fn vf_schedule(dir: &Path) -> Option<VfSchedule> {
    let read_pair = |base: &Path| {
        Some(VfSchedule {
            exec_quantum_ms: read(&base.join("exec_quantum_ms"))?.parse().ok()?,
            preempt_timeout_us: read(&base.join("preempt_timeout_us"))?.parse().ok()?,
        })
    };
    if let Some(s) = read_pair(&dir.join("sriov_admin/vf1/profile")) {
        return Some(s);
    }
    names(&dir.join("drm"))
        .iter()
        .filter(|c| c.starts_with("card"))
        .find_map(|c| {
            let vf = dir.join("drm").join(c).join("prelim_iov/vf1");
            read_pair(&vf.join("gt")).or_else(|| read_pair(&vf.join("gt0")))
        })
}

/// Intel GVT-g mdev 형식(계획 126, 옛 길): 이름 파일이 없어 형식 id(`i915-GVTg_V5_4`)에서 `GVTg_V5_4`, 자리는 이름 끝 수,
/// framebuffer는 `description`의 `low_gm_size`+`high_gm_size`(MB)
fn gvt_type(id: &str, description: &str) -> Option<(String, u64, u32)> {
    let name = id.strip_prefix("i915-")?;
    let max = name.rsplit_once('_')?.1.parse().ok()?;
    let fb = description
        .lines()
        .filter_map(|l| l.split_once(':'))
        .filter(|(k, _)| matches!(k.trim(), "low_gm_size" | "high_gm_size"))
        .filter_map(|(_, v)| v.trim().trim_end_matches("MB").parse::<u64>().ok())
        .sum();
    Some((name.to_string(), fb, max))
}

/// mdev 형식(`mdev_supported_types/*/{name,description}`)과 지금 형식(만든 mdev가 있는 형식)
fn mdev_types(dir: &Path) -> (Vec<VgpuType>, Option<String>) {
    let types_dir = dir.join("mdev_supported_types");
    let mut types = Vec::new();
    let mut current = None;
    for id in names(&types_dir) {
        let t = types_dir.join(&id);
        let description = read(&t.join("description")).unwrap_or_default();
        let (name, framebuffer_mib, max_instances) = match read(&t.join("name")) {
            Some(name) if !name.is_empty() => {
                let (fb, max) = parse_mdev_description(&description);
                (type_name(&name), fb, max)
            }
            _ => match gvt_type(&id, &description) {
                Some(gvt) => gvt,
                None => continue,
            },
        };
        if !names(&t.join("devices")).is_empty() {
            current = Some(name.clone());
        }
        types.push(VgpuType {
            id,
            mig_profile: mig_profile_of(&name),
            vfs: None,
            name,
            framebuffer_mib,
            max_instances,
        });
    }
    (types, current)
}

/// 벤더 VFIO: VF마다 `nvidia/creatable_vgpu_types`를 PF의 형식으로 모으고(`known`에 더해 기억 — VF에 형식을 쓰면 그 VF
/// 목록이 빔), VF `current_vgpu_type`(0 아님)을 그 표로 PF의 지금 형식으로 둔다. 자리 수는 켠 VF 수(장치 메모리를 알면
/// 메모리÷framebuffer와 작은 쪽). 벤더 VFIO VF가 하나라도 있으면 true.
fn vendor_vfio_types(root: &Path, devices: &mut [GpuDevice], known: &mut VendorTypes) -> bool {
    let dir = pci_devices(root);
    let mut found = false;
    // PF 주소 → (형식 번호 → 이름), 지금 형식 번호
    let types = known;
    let mut seen = BTreeSet::new();
    let mut current: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for d in devices.iter() {
        let Some(pf) = &d.vf_of else { continue };
        let nv = dir.join(&d.address).join("nvidia");
        let Some(creatable) = read(&nv.join("creatable_vgpu_types")) else {
            continue;
        };
        found = true;
        seen.insert(pf.clone());
        types
            .entry(pf.clone())
            .or_default()
            .extend(parse_creatable(&creatable));
        if let Some(id) = read(&nv.join("current_vgpu_type")).filter(|t| t != "0" && !t.is_empty())
        {
            current.entry(pf.clone()).or_default().insert(id);
        }
    }
    for d in devices.iter_mut() {
        let Some(table) = types.get(&d.address).filter(|_| seen.contains(&d.address)) else {
            continue;
        };
        let enabled = u64::from(d.vfs.map(|v| v.enabled).unwrap_or(0));
        d.vgpu_types = table
            .iter()
            .map(|(id, name)| {
                let fb = framebuffer_of(name);
                let by_memory = d.memory_mib.filter(|_| fb > 0).map(|m| m / fb);
                let max = by_memory.map_or(enabled, |m| m.min(enabled));
                VgpuType {
                    id: id.clone(),
                    name: name.clone(),
                    framebuffer_mib: fb,
                    max_instances: u32::try_from(max).unwrap_or(u32::MAX),
                    mig_profile: mig_profile_of(name),
                    vfs: None,
                }
            })
            .collect();
        d.current_vgpu_type = current
            .get(&d.address)
            .and_then(|ids| ids.iter().find_map(|id| table.get(id)))
            .cloned();
    }
    found
}
