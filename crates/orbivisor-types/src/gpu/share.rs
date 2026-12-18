//! AMD MxGPU·Intel SR-IOV vGPU(계획 126, 설계 `2026-12-18-plan126-amd-intel-vgpu-design.md`): GPU 하나를 SR-IOV VF N개로
//! 나누고 VF 하나를 vGPU 하나로 VM에 준다. 하드웨어(GPU 펌웨어·GuC)가 VF 사이 시간을 나누고(MI300X·MI350 분할 모드는 공간
//! 분할), 장치 메모리는 VF마다 따로 떼어 준다. 형식 하나 = "이 GPU를 VF N개로" — 이름 `<모델>-<N>`(`FLEX170-4`), framebuffer
//! = 메모리 ÷ N, 자리 = N. NVIDIA 시분할 규칙(GPU 하나에 형식 하나, 첫 vGPU가 정함)을 그대로 따르므로 자리 셈([`super::gpu_fits`])은
//! 같은 함수다.
//!
//! - **AMD**(PF가 AMD GIM 드라이버 `gim`에 묶임): VF 수는 GIM이 정한다(모듈 인자 `vf_num`, MI300X·MI350은 `amd-smi`
//!   분할 모드) — `sriov_numvfs`로 바꾸지 못하므로 형식은 지금 켜진 수 하나뿐이다.
//! - **Intel**(PF가 커널 `xe`, 또는 `prelim_iov`가 있는 Intel i915 backports): 노드가 GPU가 비었을 때 `sriov_numvfs`를 형식의
//!   수로 바꾼다(드라이버가 VF마다 메모리·문맥·시간 조각을 똑같이 나눔 — 자동 배정). 형식은 1·2·4·8… ≤ 드라이버가 허용한 수.
//! - Intel GVT-g(i915 mdev, Broadwell~Comet Lake 내장 GPU)는 여기가 아니라 mdev 길이다(옛 길, `GVTg_V5_4`).

use super::models::known_model;
use super::node::{GpuDevice, GpuVendor, VgpuType};

/// 몫 형식을 내는 호스트 드라이버
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareDriver {
    /// AMD MxGPU GIM(`gim`) — VF 수는 GIM이 정함
    Gim,
    /// 커널 xe(Battlemage·Panther Lake, `xe.force_probe`로 ATS-M)
    Xe,
    /// Intel i915 backports(`prelim_iov` — Flex·Max)
    I915Iov,
}

impl ShareDriver {
    /// 노드가 `sriov_numvfs`로 VF 수를 바꿀 수 있다.
    pub fn sets_vfs(self) -> bool {
        self != ShareDriver::Gim
    }

    pub fn label(self) -> &'static str {
        match self {
            ShareDriver::Gim => "AMD MxGPU (gim)",
            ShareDriver::Xe => "Intel SR-IOV (xe)",
            ShareDriver::I915Iov => "Intel SR-IOV (i915)",
        }
    }
}

/// 몫 형식 id의 앞말(`sriov-4`)
pub const SHARE_TYPE_PREFIX: &str = "sriov-";

/// PF `d`의 몫 드라이버. `i915_iov`는 PF의 `drm/card*/prelim_iov`(또는 `iov`)가 있는지(찾기가 봄).
pub fn share_driver(d: &GpuDevice, i915_iov: bool) -> Option<ShareDriver> {
    if d.vf_of.is_some() || !d.kind.is_gpu() {
        return None;
    }
    match (d.vendor, d.driver.as_deref()) {
        (GpuVendor::Amd, Some("gim")) => Some(ShareDriver::Gim),
        (GpuVendor::Intel, Some("xe")) => Some(ShareDriver::Xe),
        (GpuVendor::Intel, Some("i915")) if i915_iov => Some(ShareDriver::I915Iov),
        _ => None,
    }
}

/// 형식 이름 앞말: 알려진 모델이면 표의 앞말(`FLEX170`), 아니면 `INTEL-E20B`·`AMD-74A8`
pub fn share_prefix(d: &GpuDevice) -> String {
    match known_model(&d.vendor_id, &d.device_id).and_then(|m| m.share) {
        Some((prefix, _)) => prefix.to_string(),
        None => {
            let vendor = match d.vendor {
                GpuVendor::Amd => "AMD",
                GpuVendor::Intel => "INTEL",
                _ => "GPU",
            };
            format!("{vendor}-{}", d.device_id.to_uppercase())
        }
    }
}

/// 내는 VF 수: GIM은 지금 켜진 수 하나, Intel은 1·2·4·8… ≤ 허용 수(지금 켜진 수가 그 밖이면 더함)
pub fn share_counts(d: &GpuDevice, driver: ShareDriver) -> Vec<u16> {
    let Some(vfs) = d.vfs else {
        return Vec::new();
    };
    if !driver.sets_vfs() {
        return if vfs.enabled > 0 {
            vec![vfs.enabled]
        } else {
            Vec::new()
        };
    }
    let mut counts: Vec<u16> = std::iter::successors(Some(1u16), |n| n.checked_mul(2))
        .take_while(|n| *n <= vfs.total)
        .collect();
    if vfs.enabled > 0 && vfs.enabled <= vfs.total && !counts.contains(&vfs.enabled) {
        counts.push(vfs.enabled);
        counts.sort_unstable();
    }
    counts
}

/// PF `d`의 몫 형식(VF 수 순). framebuffer는 노드가 읽은 메모리, 없으면 모델 표의 메모리를 VF 수로 나눈 값(모르면 0).
pub fn share_types(d: &GpuDevice, driver: ShareDriver) -> Vec<VgpuType> {
    let prefix = share_prefix(d);
    let memory = d.memory_mib.or_else(|| {
        known_model(&d.vendor_id, &d.device_id)
            .and_then(|m| m.share)
            .map(|(_, gib)| gib * 1024)
            .filter(|m| *m > 0)
    });
    share_counts(d, driver)
        .into_iter()
        .map(|n| VgpuType {
            id: format!("{SHARE_TYPE_PREFIX}{n}"),
            name: format!("{prefix}-{n}"),
            framebuffer_mib: memory.map_or(0, |m| m / u64::from(n)),
            max_instances: u32::from(n),
            mig_profile: None,
            vfs: Some(n),
        })
        .collect()
}

/// 몫 PF의 지금 형식: VM이 그 VF를 쓰면(`in_use_by`) 켜진 VF 수의 형식, 아니면 None(빈 GPU — 다음 vGPU가 형식을 정함)
pub fn share_current(d: &GpuDevice) -> Option<String> {
    if d.in_use_by.is_empty() {
        return None;
    }
    let enabled = d.vfs?.enabled;
    d.vgpu_types
        .iter()
        .find(|t| t.vfs == Some(enabled))
        .map(|t| t.name.clone())
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;
    use crate::gpu::node::SriovVfs;

    fn pf(vendor: GpuVendor, vendor_id: &str, device_id: &str, driver: &str) -> GpuDevice {
        GpuDevice {
            address: "0000:4d:00.0".into(),
            vendor,
            vendor_id: vendor_id.into(),
            device_id: device_id.into(),
            driver: Some(driver.into()),
            vfs: Some(SriovVfs {
                total: 31,
                enabled: 0,
            }),
            ..Default::default()
        }
    }

    #[test]
    fn drivers_that_share() {
        let flex = pf(GpuVendor::Intel, "8086", "56c0", "xe");
        assert_eq!(share_driver(&flex, false), Some(ShareDriver::Xe));
        let i915 = pf(GpuVendor::Intel, "8086", "56c0", "i915");
        assert_eq!(share_driver(&i915, false), None);
        assert_eq!(share_driver(&i915, true), Some(ShareDriver::I915Iov));
        let mi = pf(GpuVendor::Amd, "1002", "74a1", "gim");
        assert_eq!(share_driver(&mi, false), Some(ShareDriver::Gim));
        assert_eq!(
            share_driver(&pf(GpuVendor::Amd, "1002", "74a1", "amdgpu"), false),
            None
        );
        let vf = GpuDevice {
            vf_of: Some("0000:4d:00.0".into()),
            ..flex.clone()
        };
        assert_eq!(share_driver(&vf, false), None);
        assert_eq!(
            share_driver(&pf(GpuVendor::Nvidia, "10de", "26b9", "nvidia"), true),
            None
        );
    }

    #[test]
    fn intel_offers_powers_of_two_and_the_current_count() {
        let mut flex = pf(GpuVendor::Intel, "8086", "56c0", "xe");
        let types = share_types(&flex, ShareDriver::Xe);
        let names: Vec<&str> = types.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "FLEX170-1",
                "FLEX170-2",
                "FLEX170-4",
                "FLEX170-8",
                "FLEX170-16"
            ]
        );
        assert_eq!(
            types[2],
            VgpuType {
                id: "sriov-4".into(),
                name: "FLEX170-4".into(),
                framebuffer_mib: 4096,
                max_instances: 4,
                mig_profile: None,
                vfs: Some(4),
            }
        );
        flex.vfs = Some(SriovVfs {
            total: 12,
            enabled: 6,
        });
        assert_eq!(share_counts(&flex, ShareDriver::Xe), vec![1, 2, 4, 6, 8]);
        // 드라이버가 VF를 막으면(xe.max_vfs=0 → sriov_totalvfs 0) 형식이 없다.
        flex.vfs = Some(SriovVfs::default());
        assert!(share_types(&flex, ShareDriver::Xe).is_empty());
        // 모르는 모델은 제조사·장치 id, 메모리를 모르면 framebuffer 0
        let other = pf(GpuVendor::Intel, "8086", "e20b", "xe");
        let t = &share_types(&other, ShareDriver::Xe)[0];
        assert_eq!((t.name.as_str(), t.framebuffer_mib), ("INTEL-E20B-1", 0));
    }

    #[test]
    fn amd_offers_only_what_gim_enabled() {
        let mut mi = pf(GpuVendor::Amd, "1002", "74a1", "gim");
        mi.vfs = Some(SriovVfs {
            total: 8,
            enabled: 8,
        });
        let types = share_types(&mi, ShareDriver::Gim);
        assert_eq!(types.len(), 1);
        assert_eq!(types[0].name, "MI300X-8");
        assert_eq!(types[0].framebuffer_mib, 192 * 1024 / 8);
        mi.vfs = Some(SriovVfs {
            total: 8,
            enabled: 0,
        });
        assert!(share_types(&mi, ShareDriver::Gim).is_empty());
    }

    #[test]
    fn current_type_follows_use() {
        let mut flex = pf(GpuVendor::Intel, "8086", "56c0", "xe");
        flex.vfs = Some(SriovVfs {
            total: 31,
            enabled: 4,
        });
        flex.vgpu_types = share_types(&flex, ShareDriver::Xe);
        assert_eq!(share_current(&flex), None);
        flex.in_use_by = vec![Uuid::from_u128(1)];
        assert_eq!(share_current(&flex).as_deref(), Some("FLEX170-4"));
    }
}
