//! 노드가 찾아 알리는 GPU(`NodeStatus.gpus`, 설계 §4.2)와 노드 GPU 설정(`NodeSpec.gpu`, 설계 §5.4).
//! 찾기(sysfs·NVML)는 orbivisor-driver가 한다(94-2). GPU가 없는 노드는 `gpus: None`이고 빈 목록이 아니다.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{GpuError, is_false, is_pci_address};

/// 노드의 GPU 찾기 결과
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct NodeGpus {
    pub iommu: IommuState,
    /// `vfio-pci` 드라이버가 실려 있다(`/sys/bus/pci/drivers/vfio-pci`).
    pub vfio: bool,
    /// NVIDIA 드라이버가 있으면 그 판과 vGPU 관리자. 없으면 쓰지 않는다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub nvidia: Option<NvidiaHost>,
    /// 찾은 GPU(클래스 0x0300·0x0302·0x0380·0x1200, 주소 순). VF는 `vf_of`가 있는 장치 줄이다.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub devices: Vec<GpuDevice>,
    /// HGX 보드의 NVIDIA NVSwitch(device id `1af1`·`22a3`, 주소 순, 계획 95). GPU로 쓰지 않고 준비 점검이 Fabric Manager를 안내한다.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub nvswitches: Vec<String>,
    /// 찾기가 일부 실패한 까닭(NVML 시간 넘김 따위). 없으면 쓰지 않는다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
}

impl NodeGpus {
    /// 이 주소의 장치
    pub fn device(&self, address: &str) -> Option<&GpuDevice> {
        self.devices.iter().find(|d| d.address == address)
    }
}

/// IOMMU 상태
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct IommuState {
    /// `/sys/class/iommu/*`가 있다.
    pub enabled: bool,
    /// 인터럽트 재매핑이 켜져 있다(`/proc/interrupts`의 `IR-`) 또는 `allow_unsafe_interrupts=1`.
    pub interrupt_remapping: bool,
}

/// NVIDIA 호스트 드라이버
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct NvidiaHost {
    /// 드라이버 판(`/proc/driver/nvidia/version`, 예: `550.90.05`)
    pub driver: String,
    /// vGPU 관리자가 있다(`nvidia-vgpu-mgr`와 형식 목록).
    pub vgpu_manager: bool,
    /// vGPU 형식이 드러나는 방식. 관리자가 없으면 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub mode: Option<VgpuMode>,
    /// NVML(`libnvidia-ml.so.1`)을 열었다.
    pub nvml: bool,
}

/// vGPU 형식이 드러나는 방식(설계 §2)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum VgpuMode {
    /// `mdev_supported_types/nvidia-NNN`(Ampere 이전·커널 6.8 이전)
    Mdev,
    /// VF의 `nvidia/current_vgpu_type`(vGPU 17 이후 Ada·Hopper·Blackwell)
    VendorVfio,
}

/// GPU·NPU 제조사. 계획 95가 NPU 제조사를 더했다(앞 판은 모르는 값을 `other`로 읽는다).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    /// Intel Gaudi(Habana Labs, vendor `1da3`)
    Habana,
    /// Huawei Ascend(`19e5`)
    Huawei,
    /// Rebellions ATOM·REBEL(`1eff`)
    Rebellions,
    /// FuriosaAI Warboy·RNGD(`1ed2`)
    Furiosa,
    /// Tenstorrent(`1e52`)
    Tenstorrent,
    #[default]
    #[serde(other)]
    Other,
}

impl GpuVendor {
    /// PCI vendor id로
    pub fn from_id(id: &str) -> GpuVendor {
        match id {
            "10de" => GpuVendor::Nvidia,
            "1002" => GpuVendor::Amd,
            "8086" => GpuVendor::Intel,
            "1da3" => GpuVendor::Habana,
            "19e5" => GpuVendor::Huawei,
            "1eff" => GpuVendor::Rebellions,
            "1ed2" => GpuVendor::Furiosa,
            "1e52" => GpuVendor::Tenstorrent,
            _ => GpuVendor::Other,
        }
    }

    /// NPU(AI 가속기)만 만드는 제조사
    pub fn makes_npus(self) -> bool {
        matches!(
            self,
            GpuVendor::Habana
                | GpuVendor::Huawei
                | GpuVendor::Rebellions
                | GpuVendor::Furiosa
                | GpuVendor::Tenstorrent
        )
    }
}

/// 장치 종류(계획 95). 모두 같은 풀·passthrough 길을 쓰고, 화면·점검의 이름과 vGPU·MIG 가능 여부만 다르다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum AccelKind {
    #[default]
    Gpu,
    /// NPU·AI 가속기(Gaudi·Ascend·ATOM·RNGD·Tenstorrent, 제조사를 모르는 클래스 0x1200 장치)
    Npu,
}

impl AccelKind {
    /// PCI 클래스(16진 소문자, 예: `120000`)와 제조사로. 처리 가속기(0x1200)는 NVIDIA·AMD·Intel 것(Instinct MI300 따위)이
    /// 아니면 NPU다. NPU 제조사의 화면 장치(0x03xx — Huawei iBMC VGA 따위)는 GPU로 둔다.
    pub fn of(vendor: GpuVendor, class: &str) -> AccelKind {
        let gpu_maker = matches!(
            vendor,
            GpuVendor::Nvidia | GpuVendor::Amd | GpuVendor::Intel
        );
        if (class.starts_with("1200") && !gpu_maker)
            || (vendor.makes_npus() && !class.starts_with("03"))
        {
            AccelKind::Npu
        } else {
            AccelKind::Gpu
        }
    }

    pub fn is_gpu(&self) -> bool {
        *self == AccelKind::Gpu
    }
}

/// GPU 하나(설계 §4.2)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct GpuDevice {
    /// PCI 주소(`0000:41:00.0`)
    pub address: String,
    /// PCI vendor id(16진 소문자 네 자리, 예: `10de`)
    pub vendor_id: String,
    /// PCI device id(예: `20b5`)
    pub device_id: String,
    pub vendor: GpuVendor,
    /// GPU인지 NPU(AI 가속기)인지(계획 95). GPU면 쓰지 않는다.
    #[serde(skip_serializing_if = "AccelKind::is_gpu")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub kind: AccelKind,
    /// 모델 이름(예: `NVIDIA A100 80GB PCIe`). NVML이 주고, 없으면 알려진 PCI id 표(계획 95)의 이름. 모르면 빈 글.
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub numa_node: Option<u32>,
    /// IOMMU 그룹 번호. IOMMU가 꺼져 있으면 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub iommu_group: Option<u32>,
    pub isolation: GpuIsolation,
    /// 지금 묶인 드라이버(`nvidia`·`vfio-pci`·`amdgpu`). 없으면 묶이지 않았다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub driver: Option<String>,
    /// 같은 slot의 다른 함수(오디오 `.1` 따위) — passthrough에서 함께 묶고 붙인다.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub functions: Vec<String>,
    /// SR-IOV VF면 그 PF 주소(`physfn`)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub vf_of: Option<String>,
    /// SR-IOV PF면 VF 수
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub vfs: Option<SriovVfs>,
    /// 펌웨어가 화면으로 쓴 장치(`boot_vga=1`) — 호스트 콘솔이라 풀에서 빼기를 권한다.
    #[serde(skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub boot_vga: bool,
    /// 장치 메모리(MiB, NVML·sysfs). 모르면 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub memory_mib: Option<u64>,
    /// MIG를 할 수 있는 GPU의 MIG 상태
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub mig: Option<MigState>,
    /// 이 GPU가 만들 수 있는 vGPU 형식(시분할과 MIG-backed)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub vgpu_types: Vec<VgpuType>,
    /// 지금 이 GPU에 있는 시분할 vGPU 형식 이름(첫 vGPU가 정함). 없으면 빈 GPU다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub current_vgpu_type: Option<String>,
    /// Intel SR-IOV PF의 VF 시간 조각(계획 126 — 첫 VF의 값, xe `sriov_admin/vf1/profile`·i915 `prelim_iov/vf1/gt`). VF가
    /// 없거나 드라이버가 알리지 않으면 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub vf_schedule: Option<VfSchedule>,
    /// 지금 이 장치(또는 그 vGPU·MIG)를 쓰는 VM
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub in_use_by: Vec<Uuid>,
}

impl GpuDevice {
    /// 이름의 vGPU 형식
    pub fn vgpu_type(&self, name: &str) -> Option<&VgpuType> {
        self.vgpu_types.iter().find(|t| t.name == name)
    }
}

/// IOMMU 그룹 격리(설계 §4.1)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum GpuIsolation {
    /// 그룹에 이 GPU와 같은 slot의 함수만 있다 — passthrough할 수 있다.
    Isolated,
    /// 그룹에 다른 장치가 있다 — 그룹 전체를 줘야 하므로 passthrough를 막는다(ACS override는 쓰지 않음).
    Shared { others: Vec<String> },
    /// IOMMU가 꺼져 있어 그룹이 없다.
    #[default]
    NoIommu,
}

/// SR-IOV VF 수
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct SriovVfs {
    /// `sriov_totalvfs`
    pub total: u16,
    /// `sriov_numvfs`
    pub enabled: u16,
}

/// SR-IOV VF의 GPU 시간 조각(Intel GuC 스케줄러, 계획 126). 0은 "제한 없음"이다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct VfSchedule {
    /// 한 번에 GPU를 쥐는 시간(ms)
    pub exec_quantum_ms: u32,
    /// 시간이 다 된 뒤 선점을 기다리는 시간(µs)
    pub preempt_timeout_us: u32,
}

/// MIG 상태
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct MigState {
    pub enabled: bool,
    /// MIG 모드를 바꿨으나 GPU 리셋 전이다(`nvidia-smi -mig 1`의 "reset required").
    #[serde(skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub reset_required: bool,
    /// 지금 배치가 풀의 `mig_layout`과 다르나 쓰는 VM이 있어 바꾸지 않았다(설계 §5.3).
    #[serde(skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub layout_pending: bool,
    /// GPU 인스턴스(GI 번호 순)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub instances: Vec<MigInstance>,
}

/// MIG GPU 인스턴스 하나
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct MigInstance {
    /// GPU 인스턴스 번호
    pub gi: u32,
    /// 프로필(`3g.40gb`)
    pub profile: String,
    /// 시작 슬롯(0~7)
    pub placement: u32,
}

/// vGPU 형식 하나
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct VgpuType {
    /// 형식 id(mdev `nvidia-NNN`, 벤더 VFIO는 번호)
    pub id: String,
    /// 이름(`L40S-4Q`, `A100-3-20C`)
    pub name: String,
    pub framebuffer_mib: u64,
    /// GPU 하나(시분할) 또는 MIG 인스턴스 하나(MIG-backed)에 둘 수 있는 수
    pub max_instances: u32,
    /// MIG-backed 형식이면 바탕 MIG 프로필(`3g.40gb`). 없으면 시분할이다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub mig_profile: Option<String>,
    /// AMD MxGPU·Intel SR-IOV 몫 형식(계획 126): 이 형식이 GPU에 켜는 VF 수(`FLEX170-4`면 4 — VF 하나 = vGPU 하나,
    /// framebuffer와 시간 조각을 VF 수로 나눔). NVIDIA 형식은 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub vfs: Option<u16>,
}

impl VgpuType {
    pub fn mig_backed(&self) -> bool {
        self.mig_profile.is_some()
    }
}

/// 노드 GPU 설정(`NodeSpec.gpu`, 설계 §5.4)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NodeGpuConfig {
    /// SR-IOV VF 수(PF 주소 → 수). 노드가 다시 시작해도 다시 쓴다.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub vfs: BTreeMap<String, u16>,
    /// 이 노드에서 GPU로 쓰지 않을 장치(호스트 콘솔 따위)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub exclude: Vec<String>,
}

impl NodeGpuConfig {
    pub fn validate(&self) -> Result<(), GpuError> {
        for address in self.vfs.keys() {
            if !is_pci_address(address) {
                return Err(GpuError::Address(address.clone()));
            }
        }
        let mut seen = BTreeSet::new();
        for address in &self.exclude {
            if !is_pci_address(address) {
                return Err(GpuError::Address(address.clone()));
            }
            if !seen.insert(address) {
                return Err(GpuError::DuplicateDevice(address.clone()));
            }
        }
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.vfs.is_empty() && self.exclude.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_gpus_wire_shape() {
        // 빈 값은 짧게 쓰고 왕복한다.
        let empty = NodeGpus::default();
        assert_eq!(
            serde_json::to_value(&empty).unwrap(),
            serde_json::json!({
                "iommu": {"enabled": false, "interrupt_remapping": false},
                "vfio": false
            })
        );
        let full = NodeGpus {
            iommu: IommuState {
                enabled: true,
                interrupt_remapping: true,
            },
            vfio: true,
            nvidia: Some(NvidiaHost {
                driver: "550.90.05".into(),
                vgpu_manager: true,
                mode: Some(VgpuMode::VendorVfio),
                nvml: true,
            }),
            devices: vec![GpuDevice {
                address: "0000:41:00.0".into(),
                vendor_id: "10de".into(),
                device_id: "26b9".into(),
                vendor: GpuVendor::Nvidia,
                kind: AccelKind::Gpu,
                model: "NVIDIA L40S".into(),
                numa_node: Some(1),
                iommu_group: Some(40),
                isolation: GpuIsolation::Shared {
                    others: vec!["0000:40:01.0".into()],
                },
                driver: Some("nvidia".into()),
                functions: vec!["0000:41:00.1".into()],
                vf_of: None,
                vfs: Some(SriovVfs {
                    total: 32,
                    enabled: 16,
                }),
                boot_vga: true,
                memory_mib: Some(46068),
                mig: Some(MigState {
                    enabled: true,
                    reset_required: false,
                    layout_pending: false,
                    instances: vec![MigInstance {
                        gi: 1,
                        profile: "3g.40gb".into(),
                        placement: 0,
                    }],
                }),
                vgpu_types: vec![VgpuType {
                    id: "nvidia-1155".into(),
                    name: "L40S-4Q".into(),
                    framebuffer_mib: 4096,
                    max_instances: 12,
                    mig_profile: None,
                    vfs: None,
                }],
                current_vgpu_type: Some("L40S-4Q".into()),
                vf_schedule: None,
                in_use_by: vec![Uuid::from_u128(3)],
            }],
            nvswitches: vec!["0000:05:00.0".into()],
            error: Some("nvml timed out".into()),
        };
        let json = serde_json::to_value(&full).unwrap();
        assert_eq!(
            json["devices"][0]["isolation"],
            serde_json::json!({"state": "shared", "others": ["0000:40:01.0"]})
        );
        assert_eq!(json["nvidia"]["mode"], "vendor_vfio");
        assert_eq!(
            serde_json::from_value::<NodeGpus>(json.clone()).unwrap(),
            full
        );
        // 모르는 제조사 값은 other로 읽는다.
        assert_eq!(
            serde_json::from_value::<GpuVendor>("matrox".into()).unwrap(),
            GpuVendor::Other
        );
        assert_eq!(GpuVendor::from_id("1002"), GpuVendor::Amd);
        assert_eq!(json["nvswitches"], serde_json::json!(["0000:05:00.0"]));
        // GPU는 `kind`를 쓰지 않고(계획 94 전과 같은 바이트), NPU만 쓴다.
        assert!(json["devices"][0].get("kind").is_none());
    }

    /// 계획 95: NPU 제조사와 종류
    #[test]
    fn npu_vendors_and_kind() {
        for (id, vendor) in [
            ("1da3", GpuVendor::Habana),
            ("19e5", GpuVendor::Huawei),
            ("1eff", GpuVendor::Rebellions),
            ("1ed2", GpuVendor::Furiosa),
            ("1e52", GpuVendor::Tenstorrent),
        ] {
            assert_eq!(GpuVendor::from_id(id), vendor);
            assert!(vendor.makes_npus());
            assert_eq!(AccelKind::of(vendor, "120000"), AccelKind::Npu);
        }
        // NVIDIA·AMD는 클래스 0x1200이어도 GPU, 모르는 제조사의 0x1200은 NPU, 0x0302는 GPU
        assert_eq!(AccelKind::of(GpuVendor::Amd, "120000"), AccelKind::Gpu);
        assert_eq!(AccelKind::of(GpuVendor::Nvidia, "030200"), AccelKind::Gpu);
        assert_eq!(AccelKind::of(GpuVendor::Other, "120000"), AccelKind::Npu);
        assert_eq!(AccelKind::of(GpuVendor::Other, "030000"), AccelKind::Gpu);
        // Huawei iBMC VGA(19e5:1711, 0x0300)는 GPU
        assert_eq!(AccelKind::of(GpuVendor::Huawei, "030000"), AccelKind::Gpu);
        let npu = GpuDevice {
            vendor: GpuVendor::Rebellions,
            kind: AccelKind::Npu,
            ..Default::default()
        };
        let json = serde_json::to_value(&npu).unwrap();
        assert_eq!(json["kind"], "npu");
        assert_eq!(json["vendor"], "rebellions");
        assert_eq!(serde_json::from_value::<GpuDevice>(json).unwrap(), npu);
    }

    #[test]
    fn node_gpu_config_validates() {
        let ok = NodeGpuConfig {
            vfs: BTreeMap::from([("0000:41:00.0".into(), 8)]),
            exclude: vec!["0000:03:00.0".into()],
        };
        assert_eq!(ok.validate(), Ok(()));
        assert_eq!(
            serde_json::to_value(NodeGpuConfig::default()).unwrap(),
            serde_json::json!({})
        );
        let bad = NodeGpuConfig {
            vfs: BTreeMap::from([("41:00.0".into(), 8)]),
            ..Default::default()
        };
        assert_eq!(bad.validate(), Err(GpuError::Address("41:00.0".into())));
        let dup = NodeGpuConfig {
            exclude: vec!["0000:03:00.0".into(), "0000:03:00.0".into()],
            ..Default::default()
        };
        assert_eq!(
            dup.validate(),
            Err(GpuError::DuplicateDevice("0000:03:00.0".into()))
        );
        assert!(serde_json::from_value::<NodeGpuConfig>(serde_json::json!({"vf": {}})).is_err());
    }
}
