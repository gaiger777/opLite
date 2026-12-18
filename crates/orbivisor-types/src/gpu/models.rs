//! 알려진 GPU·NPU 모델 표(계획 95, 설계 `2026-12-09-accel-compat-design.md` §3). 출처로 확인한 PCI id만 둔다 — 표에 없는
//! 장치도 클래스(0x0300·0x0302·0x0380·0x1200)로 찾고 같은 길로 쓴다. 표는 이름(NVML이 없을 때), MIG 프로필 검사,
//! HGX NVLink 패브릭 점검에만 쓰인다.
//!
//! - 이름: pciutils `pci.ids`(2026-12-08 판)의 이름에 제조사를 붙임.
//! - MIG 프로필·최대 인스턴스 수: NVIDIA MIG 사용자 안내서 "Supported MIG Profiles"(A100 40/80GB, H100 80/94GB, H200 141GB,
//!   B300 288GB 표). PCI id와 메모리가 한 가지로 맞는 SKU만 표를 단다(A800·H800·H100 64/96GB·GH200·B200은 이름만).
//! - NVSwitch: `pci.ids`의 `1af1 GA100 [A100 NVSwitch]`·`22a3 GH100 [H100 NVSwitch]`. HGX B200·B300의 NVSwitch는 PCI
//!   장치로 보이지 않는다(CX7 다리 뒤 — NVIDIA Fabric Manager 안내서)라 GPU id로 안다.

/// 알려진 모델 하나
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownModel {
    pub vendor_id: &'static str,
    pub device_id: &'static str,
    /// 보일 이름(예: `NVIDIA H100 PCIe`)
    pub name: &'static str,
    /// MIG 프로필과 GPU 하나의 최대 인스턴스 수(NVIDIA MIG 안내서). 비면 모름(검사하지 않음) 또는 MIG 없음.
    pub mig: &'static [(&'static str, u8)],
    /// HGX Blackwell(B200·B300 SXM): NVSwitch가 PCI에 보이지 않고 Fabric Manager와 NVLSM이 NVLink를 맞춘다.
    pub nvlink5_hgx: bool,
    /// AMD MxGPU·Intel SR-IOV vGPU(계획 126): 몫 형식 이름의 앞말(`FLEX170` → `FLEX170-4`)과 장치 메모리(GiB, 0이면 모름 —
    /// framebuffer를 VF 수로 나눌 때). 없으면 앞말은 `INTEL-E20B`처럼 제조사와 장치 id다.
    pub share: Option<(&'static str, u64)>,
}

/// MIG GPU 하나의 계산 조각 수(A100·H100·H200·B200·B300 모두 7)
pub const MIG_COMPUTE_SLICES: u32 = 7;

/// NVIDIA NVSwitch PCI device id(vendor `10de`)
pub const NVSWITCH_IDS: [&str; 2] = ["1af1", "22a3"];

const MIG_A100_40GB: &[(&str, u8)] = &[
    ("1g.5gb", 7),
    ("1g.5gb+me", 1),
    ("1g.10gb", 4),
    ("2g.10gb", 3),
    ("3g.20gb", 2),
    ("4g.20gb", 1),
    ("7g.40gb", 1),
];
/// A100 80GB와 H100 80GB가 같다.
const MIG_80GB: &[(&str, u8)] = &[
    ("1g.10gb", 7),
    ("1g.10gb+me", 1),
    ("1g.20gb", 4),
    ("2g.20gb", 3),
    ("3g.40gb", 2),
    ("4g.40gb", 1),
    ("7g.80gb", 1),
];
const MIG_H100_94GB: &[(&str, u8)] = &[
    ("1g.12gb", 7),
    ("1g.12gb+me", 1),
    ("1g.24gb", 4),
    ("2g.24gb", 3),
    ("3g.47gb", 2),
    ("4g.47gb", 1),
    ("7g.94gb", 1),
];
const MIG_H200_141GB: &[(&str, u8)] = &[
    ("1g.18gb", 7),
    ("1g.18gb+me", 1),
    ("1g.35gb", 4),
    ("2g.35gb", 3),
    ("3g.71gb", 2),
    ("4g.71gb", 1),
    ("7g.141gb", 1),
];
const MIG_B300_288GB: &[(&str, u8)] = &[
    ("1g.34gb", 7),
    ("1g.34gb+me", 1),
    ("1g.67gb", 4),
    ("2g.67gb", 3),
    ("3g.135gb", 2),
    ("4g.135gb", 1),
    ("7g.269gb", 1),
];

const fn m(
    vendor_id: &'static str,
    device_id: &'static str,
    name: &'static str,
    mig: &'static [(&'static str, u8)],
) -> KnownModel {
    KnownModel {
        vendor_id,
        device_id,
        name,
        mig,
        nvlink5_hgx: false,
        share: None,
    }
}

/// SR-IOV vGPU를 내는 AMD·Intel 모델(계획 126): 이름, 몫 형식 앞말, 메모리 GiB(0 = 모름)
const fn sr(
    vendor_id: &'static str,
    device_id: &'static str,
    name: &'static str,
    prefix: &'static str,
    memory_gib: u64,
) -> KnownModel {
    KnownModel {
        vendor_id,
        device_id,
        name,
        mig: &[],
        nvlink5_hgx: false,
        share: Some((prefix, memory_gib)),
    }
}

const fn hgx5(
    device_id: &'static str,
    name: &'static str,
    mig: &'static [(&'static str, u8)],
) -> KnownModel {
    KnownModel {
        vendor_id: "10de",
        device_id,
        name,
        mig,
        nvlink5_hgx: true,
        share: None,
    }
}

/// 알려진 모델(제조사·장치 id 순)
pub const KNOWN_MODELS: &[KnownModel] = &[
    // AMD Instinct(MI210·MI250은 클래스 0x0380, MI300 이후는 0x1200 — 모두 GPU로 본다). MxGPU(GIM) 지원 모델(AMD Instinct
    // virtualization 문서 — MI210·MI300X·MI325X·MI350X·MI355X·MI350P·Radeon PRO V710)은 몫 형식 앞말과 메모리를 단다(계획 126).
    m("1002", "7408", "AMD Instinct MI250X", &[]),
    m("1002", "740c", "AMD Instinct MI250X/MI250", &[]),
    sr("1002", "740f", "AMD Instinct MI210", "MI210", 64),
    sr("1002", "7460", "AMD Radeon PRO V710", "V710", 28),
    m("1002", "7461", "AMD Radeon PRO V710 VF", &[]),
    m("1002", "74a0", "AMD Instinct MI300A", &[]),
    sr("1002", "74a1", "AMD Instinct MI300X", "MI300X", 192),
    sr("1002", "74a2", "AMD Instinct MI308X", "MI308X", 0),
    sr("1002", "74a5", "AMD Instinct MI325X", "MI325X", 256),
    m("1002", "74b5", "AMD Instinct MI300X VF", &[]),
    m("1002", "74b9", "AMD Instinct MI325X VF", &[]),
    sr("1002", "75a0", "AMD Instinct MI350X", "MI350X", 288),
    sr("1002", "75a3", "AMD Instinct MI355X", "MI355X", 288),
    sr("1002", "75a8", "AMD Instinct MI350P", "MI350P", 0),
    m("1002", "75b0", "AMD Instinct MI350X VF", &[]),
    m("1002", "75b3", "AMD Instinct MI355X VF", &[]),
    // NVIDIA Ampere
    m("10de", "20b0", "NVIDIA A100 SXM4 40GB", MIG_A100_40GB),
    m("10de", "20b1", "NVIDIA A100 PCIe 40GB", MIG_A100_40GB),
    m("10de", "20b2", "NVIDIA A100 SXM4 80GB", MIG_80GB),
    m("10de", "20b3", "NVIDIA A100 SXM 64GB", &[]),
    m("10de", "20b5", "NVIDIA A100 PCIe 80GB", MIG_80GB),
    m("10de", "20bd", "NVIDIA A800 SXM4 40GB", &[]),
    m("10de", "20f1", "NVIDIA A100 PCIe 40GB", MIG_A100_40GB),
    m("10de", "20f3", "NVIDIA A800 SXM4 80GB", &[]),
    m("10de", "20f5", "NVIDIA A800 80GB PCIe", &[]),
    m("10de", "20f6", "NVIDIA A800 40GB PCIe", &[]),
    // NVIDIA Hopper
    m("10de", "2321", "NVIDIA H100L 94GB", MIG_H100_94GB),
    m("10de", "2322", "NVIDIA H800 PCIe", &[]),
    m("10de", "2324", "NVIDIA H800", &[]),
    m("10de", "2330", "NVIDIA H100 SXM5 80GB", MIG_80GB),
    m("10de", "2331", "NVIDIA H100 PCIe", MIG_80GB),
    m("10de", "2335", "NVIDIA H200 SXM 141GB", MIG_H200_141GB),
    m("10de", "2337", "NVIDIA H100 SXM5 64GB", &[]),
    m("10de", "2338", "NVIDIA H100 SXM5 96GB", &[]),
    m("10de", "2339", "NVIDIA H100 SXM5 94GB", MIG_H100_94GB),
    m("10de", "233a", "NVIDIA H800L 94GB", &[]),
    m("10de", "233b", "NVIDIA H200 NVL", MIG_H200_141GB),
    m("10de", "233d", "NVIDIA H100 96GB", &[]),
    m("10de", "2342", "NVIDIA GH200 120GB / 480GB", &[]),
    m("10de", "2348", "NVIDIA GH200 144G HBM3e", &[]),
    // NVIDIA Blackwell
    m("10de", "2901", "NVIDIA B200", &[]),
    hgx5("2909", "NVIDIA HGX B200 168GB", &[]),
    m("10de", "290a", "NVIDIA B200", &[]),
    hgx5("3182", "NVIDIA B300 SXM6 AC", MIG_B300_288GB),
    // Intel Gaudi(Habana Labs)
    m("1da3", "1020", "Intel Gaudi2", &[]),
    m("1da3", "1060", "Intel Gaudi3", &[]),
    m("1da3", "1063", "Intel Gaudi3 Add-In", &[]),
    // Tenstorrent
    m("1e52", "401e", "Tenstorrent Wormhole", &[]),
    m("1e52", "b140", "Tenstorrent Blackhole", &[]),
    m("1e52", "faca", "Tenstorrent Grayskull", &[]),
    // FuriosaAI
    m("1ed2", "0000", "FuriosaAI Warboy", &[]),
    m("1ed2", "0001", "FuriosaAI RNGD", &[]),
    m("1ed2", "0002", "FuriosaAI RNGD-P", &[]),
    m("1ed2", "2222", "FuriosaAI RNGD-S", &[]),
    // Rebellions(PF만 — VF는 문서에 없음)
    m("1eff", "1020", "Rebellions RBLN-CA2", &[]),
    m("1eff", "1110", "Rebellions RBLN-CA11", &[]),
    m("1eff", "1120", "Rebellions RBLN-CA12", &[]),
    m("1eff", "1210", "Rebellions RBLN-CA21", &[]),
    m("1eff", "1220", "Rebellions RBLN-CA22", &[]),
    m("1eff", "1250", "Rebellions RBLN-CA25", &[]),
    m("1eff", "2030", "Rebellions RBLN-CR03", &[]),
    m("1eff", "2130", "Rebellions RBLN-CR13", &[]),
    m("1eff", "2230", "Rebellions RBLN-CR23", &[]),
    // Huawei Ascend는 pci.ids에 없어 이름이 없다(클래스 0x1200으로 NPU로 찾음).
    // Intel 데이터센터·워크스테이션 GPU(계획 126 — 이름 pci.ids, id 커널 `include/drm/intel/pciids.h` ATS-M·PVC·BMG):
    // Flex(ATS-M)·Max(PVC)는 Intel i915 backports, Battlemage는 커널 xe가 SR-IOV PF다.
    sr(
        "8086",
        "0bd5",
        "Intel Data Center GPU Max 1550",
        "MAX1550",
        128,
    ),
    sr(
        "8086",
        "0bd6",
        "Intel Data Center GPU Max 1550",
        "MAX1550",
        128,
    ),
    sr(
        "8086",
        "0bda",
        "Intel Data Center GPU Max 1100",
        "MAX1100",
        48,
    ),
    sr(
        "8086",
        "56c0",
        "Intel Data Center GPU Flex 170",
        "FLEX170",
        16,
    ),
    sr(
        "8086",
        "56c1",
        "Intel Data Center GPU Flex 140",
        "FLEX140",
        6,
    ),
    sr(
        "8086",
        "56c2",
        "Intel Data Center GPU Flex 170V",
        "FLEX170V",
        16,
    ),
    sr("8086", "e211", "Intel Arc Pro B60", "B60", 24),
    sr("8086", "e212", "Intel Arc Pro B50", "B50", 16),
    sr("8086", "e222", "Intel Arc Pro B65", "B65", 0),
    sr("8086", "e223", "Intel Arc Pro B70", "B70", 0),
];

/// PCI vendor·device id(16진 소문자)의 알려진 모델
pub fn known_model(vendor_id: &str, device_id: &str) -> Option<&'static KnownModel> {
    KNOWN_MODELS
        .iter()
        .find(|m| m.vendor_id == vendor_id && m.device_id == device_id)
}

/// NVIDIA NVSwitch인지
pub fn is_nvswitch(vendor_id: &str, device_id: &str) -> bool {
    vendor_id == "10de" && NVSWITCH_IDS.contains(&device_id)
}

/// MIG 프로필의 계산 조각 수(`3g.40gb` → 3). 꼴이 아니면 None.
pub fn mig_slices(profile: &str) -> Option<u32> {
    profile.split_once("g.")?.0.parse().ok()
}

/// MIG 배치가 이 모델에서 될 수 없는 까닭(MIG 안내서 표 기준). 표가 없는 모델이면 None(모름).
/// 볼 것: 이 모델에 없는 프로필, 프로필마다 최대 인스턴스 수, 계산 조각 합 ≤ 7. 놓을 자리(placement)까지는 보지 않는다
/// (`nvidia-smi`가 거절함).
pub fn mig_layout_problem(model: &KnownModel, layout: &[String]) -> Option<String> {
    if model.mig.is_empty() {
        return None;
    }
    for p in layout {
        let Some((_, max)) = model.mig.iter().find(|(name, _)| name == p) else {
            let names: Vec<&str> = model.mig.iter().map(|(n, _)| *n).collect();
            return Some(format!(
                "{p} is not a MIG profile of {} ({})",
                model.name,
                names.join(", ")
            ));
        };
        let count = layout.iter().filter(|q| *q == p).count();
        if count > usize::from(*max) {
            return Some(format!(
                "{} allows at most {max} × {p} (layout has {count})",
                model.name
            ));
        }
    }
    let slices: u32 = layout.iter().filter_map(|p| mig_slices(p)).sum();
    (slices > MIG_COMPUTE_SLICES).then(|| {
        format!(
            "the layout takes {slices} compute slices; {} has {MIG_COMPUTE_SLICES}",
            model.name
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(p: &[&str]) -> Vec<String> {
        p.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn table_is_sorted_unique_and_well_formed() {
        for w in KNOWN_MODELS.windows(2) {
            assert!(
                (w[0].vendor_id, w[0].device_id) < (w[1].vendor_id, w[1].device_id),
                "{w:?}"
            );
        }
        for m in KNOWN_MODELS {
            assert!(crate::gpu::is_pci_id(m.vendor_id) && crate::gpu::is_pci_id(m.device_id));
            for (p, max) in m.mig {
                assert!(crate::gpu::is_mig_profile(p), "{p}");
                assert!((1..=7).contains(max));
            }
        }
    }

    /// 사용자가 든 모델(A100·H100·H200·B300)과 NPU를 이름으로 안다.
    #[test]
    fn requested_models_are_known() {
        for (v, d, name) in [
            ("10de", "20b5", "NVIDIA A100 PCIe 80GB"),
            ("10de", "20b0", "NVIDIA A100 SXM4 40GB"),
            ("10de", "2331", "NVIDIA H100 PCIe"),
            ("10de", "2330", "NVIDIA H100 SXM5 80GB"),
            ("10de", "2321", "NVIDIA H100L 94GB"),
            ("10de", "2335", "NVIDIA H200 SXM 141GB"),
            ("10de", "233b", "NVIDIA H200 NVL"),
            ("10de", "3182", "NVIDIA B300 SXM6 AC"),
            ("1eff", "2130", "Rebellions RBLN-CR13"),
            ("1ed2", "0001", "FuriosaAI RNGD"),
            ("1da3", "1060", "Intel Gaudi3"),
            ("1e52", "b140", "Tenstorrent Blackhole"),
            ("1002", "74a1", "AMD Instinct MI300X"),
        ] {
            assert_eq!(known_model(v, d).map(|m| m.name), Some(name));
        }
        assert_eq!(known_model("10de", "26b9"), None);
        assert!(known_model("10de", "3182").unwrap().nvlink5_hgx);
        assert!(!known_model("10de", "2335").unwrap().nvlink5_hgx);
        assert!(is_nvswitch("10de", "22a3") && is_nvswitch("10de", "1af1"));
        assert!(!is_nvswitch("10de", "2330") && !is_nvswitch("1002", "22a3"));
    }

    /// MIG 배치 검사: 모델마다 맞는 배치는 통과, 다른 세대 프로필·최대 수·조각 합은 까닭을 낸다.
    #[test]
    fn mig_layouts_per_model() {
        let a100 = known_model("10de", "20b5").unwrap();
        let a100_40 = known_model("10de", "20b1").unwrap();
        let h100 = known_model("10de", "2331").unwrap();
        let h100_94 = known_model("10de", "2321").unwrap();
        let h200 = known_model("10de", "2335").unwrap();
        let b300 = known_model("10de", "3182").unwrap();
        for (model, ok) in [
            (a100, layout(&["3g.40gb", "2g.20gb", "2g.20gb"])),
            (a100_40, vec!["1g.5gb".to_string(); 7]),
            (
                h100,
                layout(&["4g.40gb", "1g.10gb+me", "1g.10gb", "1g.10gb"]),
            ),
            (h100_94, layout(&["3g.47gb", "3g.47gb"])),
            (h200, layout(&["7g.141gb"])),
            (
                h200,
                layout(&["1g.35gb", "1g.35gb", "1g.35gb", "1g.18gb+me"]),
            ),
            (b300, layout(&["4g.135gb", "3g.135gb"])),
            (b300, layout(&["2g.67gb", "2g.67gb", "2g.67gb", "1g.34gb"])),
        ] {
            assert_eq!(
                mig_layout_problem(model, &ok),
                None,
                "{} {ok:?}",
                model.name
            );
        }
        assert_eq!(
            mig_layout_problem(h200, &layout(&["3g.40gb"])).unwrap(),
            "3g.40gb is not a MIG profile of NVIDIA H200 SXM 141GB (1g.18gb, 1g.18gb+me, 1g.35gb, \
             2g.35gb, 3g.71gb, 4g.71gb, 7g.141gb)"
        );
        assert_eq!(
            mig_layout_problem(h100, &layout(&["1g.10gb+me", "1g.10gb+me"])).unwrap(),
            "NVIDIA H100 PCIe allows at most 1 × 1g.10gb+me (layout has 2)"
        );
        assert_eq!(
            mig_layout_problem(b300, &layout(&["4g.135gb", "4g.135gb"])).unwrap(),
            "NVIDIA B300 SXM6 AC allows at most 1 × 4g.135gb (layout has 2)"
        );
        assert_eq!(
            mig_layout_problem(a100, &layout(&["3g.40gb", "3g.40gb", "1g.20gb", "1g.20gb"]))
                .unwrap(),
            "the layout takes 8 compute slices; NVIDIA A100 PCIe 80GB has 7"
        );
        // 표가 없는 모델(B200·H800)은 보지 않는다.
        let b200 = known_model("10de", "2901").unwrap();
        assert_eq!(mig_layout_problem(b200, &layout(&["9g.1gb"])), None);
        assert_eq!(mig_slices("3g.40gb"), Some(3));
        assert_eq!(mig_slices("x"), None);
    }
}
