//! GPU QEMU 인자(계획 94-4, 설계 §7.3). GPU마다 전용 `pcie-root-port`(slot [`GPU_SLOT`]의 함수 하나씩 — 핫플러그 포트
//! `0x1e`와 따로라 다른 장치의 주소가 그대로다)를 두고 그 아래 `vfio-pci`를 단다.
//!
//! - passthrough: `vfio-pci,host=<BDF>`. 같은 slot의 다른 함수(오디오 `.1`)는 같은 포트의 같은 함수 번호로 붙이고 주
//!   함수에 `multifunction=on`.
//! - 벤더 VFIO vGPU: VF를 `vfio-pci,host=<VF BDF>`로(형식은 노드가 VF에 먼저 씀).
//! - mdev vGPU: `vfio-pci,sysfsdev=/sys/bus/mdev/devices/<uuid>`.
//! - 화면(`display`): 흉내 화면은 부르는 쪽(`cmdline`)이 빼고, BIOS q35의 PCI GPU는 `x-vga=on`(UEFI는 GPU의 GOP).
//! - 큰 BAR: 64비트 BAR 합이 16 GiB를 넘으면 창 [`big_bar_window`] = `2^n ≥ 합 × 2`(계획 95에서 A100·H100·H200·B200·B300
//!   8장까지 시험). q35는 `-global q35-pcihost.pci-hole64-size=<창>`(QEMU 기본 32 GiB), UEFI면 OVMF 64비트 창도
//!   `-fw_cfg name=opt/ovmf/X-PciMmio64Mb,string=<창 MiB>`(OVMF 기본 32 GiB, 상한 16 TiB — edk2 `MemDetect.c`), 그리고
//!   부르는 쪽(`cmdline`)이 KVM CPU에 `host-phys-bits=on`을 단다(이름 있는 CPU 모델은 40비트 = 1 TiB라 QEMU가
//!   "phys-bits too low"로 끝남 — QEMU `hw/i386/pc.c`). aarch64 `virt`는 높은 PCIe 창이 기본 512 GiB라 필요한 창
//!   [`virt_high_mmio_gib`]이 더 크면 부르는 쪽이 `-machine …,highmem-mmio-size=<창>`(QEMU 10.0부터, 2의 거듭제곱 ≥ 512 GiB)을 단다.

use orbivisor_types::runtime::{GpuSource, RuntimeGpu};
use orbivisor_types::vm::{Firmware, MachineType};

/// GPU 루트 포트를 모아 두는 `pcie.0` slot(멀티펑션 8개 — VM당 GPU 상한 [`MAX_GPUS`])
pub const GPU_SLOT: u8 = 0x1c;
/// GPU 루트 포트의 chassis 시작 번호(핫플러그 포트 1..=8과 겹치지 않게)
pub const GPU_CHASSIS: u16 = 0x40;
/// VM당 GPU 상한(포트 slot 하나의 함수 수)
pub const MAX_GPUS: usize = 8;
/// 이보다 큰 BAR 합이면 q35의 64비트 PCI 창을 늘린다.
pub const BIG_BAR_BYTES: u64 = 16 << 30;
/// aarch64 `virt`의 높은 PCIe 창 기본 크기(QEMU `DEFAULT_HIGH_PCIE_MMIO_SIZE_GB`)
pub const VIRT_HIGH_MMIO_BYTES: u64 = 512 << 30;
/// OVMF `X-PciMmio64Mb`가 받는 가장 큰 값(MiB, 16 TiB — 넘으면 OVMF가 무시함)
pub const OVMF_MMIO64_MAX_MIB: u64 = 0x100_0000;

const GIB: u64 = 1 << 30;

/// GPU 64비트 BAR를 담을 창(바이트): BAR 합이 [`BIG_BAR_BYTES`]를 넘으면 `2^n ≥ 합 × 2`(BAR는 제 크기로 줄을 맞추므로 두 배
/// 여유), 아니면 None(QEMU·펌웨어 기본 창으로 넉넉함).
pub fn big_bar_window(gpus: &[RuntimeGpu]) -> Option<u64> {
    let bars: u64 = gpus.iter().map(|g| g.bar_bytes).sum();
    (bars > BIG_BAR_BYTES).then(|| bars.saturating_mul(2).next_power_of_two())
}

/// aarch64 `virt`의 `highmem-mmio-size`(GiB): 필요한 창이 기본 512 GiB보다 클 때만(QEMU 10.0 이전은 이 속성이 없다).
/// `virt`의 창은 제 크기로 줄을 맞추므로(QEMU `virt.c`) GPU마다 BAR 합을 2의 거듭제곱 칸으로 올려 더한 것의 2의
/// 거듭제곱이면 담긴다(루트 포트 창이 가장 큰 BAR로 줄을 맞춤) — H100 둘(칸 256 GiB씩)은 기본 창에 든다.
pub fn virt_high_mmio_gib(gpus: &[RuntimeGpu]) -> Option<u64> {
    let slots: u64 = gpus
        .iter()
        .filter(|g| g.bar_bytes > 0)
        .map(|g| g.bar_bytes.next_power_of_two())
        .fold(0, u64::saturating_add);
    let need = slots.next_power_of_two();
    (need > VIRT_HIGH_MMIO_BYTES).then_some(need / GIB)
}

/// 인자 하나(`-device`·`-global`과 값)
pub type Arg = (&'static str, String);

/// GPU 인자: 큰 BAR 창, GPU마다 루트 포트와 `vfio-pci`. GPU가 없으면 빈 목록이다.
pub fn gpu_args(gpus: &[RuntimeGpu], machine: MachineType, firmware: Firmware) -> Vec<Arg> {
    let mut out = Vec::new();
    if gpus.is_empty() {
        return out;
    }
    if let Some(size) = big_bar_window(gpus).filter(|_| machine == MachineType::Q35) {
        out.push((
            "-global",
            format!("q35-pcihost.pci-hole64-size={}G", size / GIB),
        ));
        if firmware == Firmware::Uefi {
            let mib = (size >> 20).min(OVMF_MMIO64_MAX_MIB);
            out.push((
                "-fw_cfg",
                format!("name=opt/ovmf/X-PciMmio64Mb,string={mib}"),
            ));
        }
    }
    for (i, gpu) in gpus.iter().enumerate() {
        let mut port = format!(
            "pcie-root-port,id=gpup{i},bus=pcie.0,chassis={},addr={GPU_SLOT:#x}.{i}",
            GPU_CHASSIS + i as u16
        );
        if i == 0 {
            port.push_str(",multifunction=on");
        }
        out.push(("-device", port));
        let mut dev = match &gpu.source {
            GpuSource::Pci(host) => {
                format!("vfio-pci,host={host},id=gpu{i},bus=gpup{i},addr=0x0.0")
            }
            GpuSource::Mdev(uuid) => format!(
                "vfio-pci,sysfsdev=/sys/bus/mdev/devices/{uuid},id=gpu{i},bus=gpup{i},addr=0x0.0"
            ),
        };
        let pci = matches!(gpu.source, GpuSource::Pci(_));
        let functions: Vec<&String> = if pci {
            gpu.functions.iter().collect()
        } else {
            Vec::new()
        };
        if !functions.is_empty() {
            dev.push_str(",multifunction=on");
        }
        if gpu.display && pci && firmware == Firmware::Bios && machine == MachineType::Q35 {
            dev.push_str(",x-vga=on");
        }
        out.push(("-device", dev));
        for f in functions {
            let n = function_of(f);
            out.push((
                "-device",
                format!("vfio-pci,host={f},id=gpu{i}f{n},bus=gpup{i},addr=0x0.{n}"),
            ));
        }
    }
    out
}

/// PCI 주소의 함수 번호(`0000:41:00.1` → 1)
fn function_of(address: &str) -> &str {
    address.rsplit('.').next().unwrap_or("0")
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;

    fn pci(host: &str, functions: &[&str], bar_gib: u64) -> RuntimeGpu {
        RuntimeGpu {
            source: GpuSource::Pci(host.into()),
            functions: functions.iter().map(|f| f.to_string()).collect(),
            display: false,
            bar_bytes: bar_gib * GIB,
        }
    }

    fn flat(args: &[Arg]) -> Vec<String> {
        args.iter()
            .flat_map(|(f, v)| [f.to_string(), v.clone()])
            .collect()
    }

    #[test]
    fn no_gpu_no_args() {
        assert!(gpu_args(&[], MachineType::Q35, Firmware::Uefi).is_empty());
    }

    /// passthrough + 같은 slot의 오디오 함수: 전용 포트, 주 함수 `multifunction=on`, 오디오는 같은 포트의 `.1`
    #[test]
    fn passthrough_with_its_audio_function() {
        let args = gpu_args(
            &[pci("0000:41:00.0", &["0000:41:00.1"], 1)],
            MachineType::Q35,
            Firmware::Uefi,
        );
        assert_eq!(
            flat(&args),
            [
                "-device",
                "pcie-root-port,id=gpup0,bus=pcie.0,chassis=64,addr=0x1c.0,multifunction=on",
                "-device",
                "vfio-pci,host=0000:41:00.0,id=gpu0,bus=gpup0,addr=0x0.0,multifunction=on",
                "-device",
                "vfio-pci,host=0000:41:00.1,id=gpu0f1,bus=gpup0,addr=0x0.1",
            ]
        );
    }

    /// mdev vGPU 둘: 포트 둘(첫 포트만 slot의 multifunction), sysfsdev
    #[test]
    fn mdev_vgpus() {
        let a = Uuid::parse_str("8c4c3f39-1a0e-5c6b-9a59-4d1c39a8d6f1").unwrap();
        let b = Uuid::parse_str("1b0a7e43-5f0d-5e2a-8d55-0a7d39f1c2e9").unwrap();
        let gpu = |u| RuntimeGpu {
            source: GpuSource::Mdev(u),
            functions: vec!["0000:41:00.1".into()],
            display: true,
            bar_bytes: 0,
        };
        let args = gpu_args(&[gpu(a), gpu(b)], MachineType::Q35, Firmware::Bios);
        assert_eq!(
            flat(&args),
            [
                "-device",
                "pcie-root-port,id=gpup0,bus=pcie.0,chassis=64,addr=0x1c.0,multifunction=on",
                "-device",
                "vfio-pci,sysfsdev=/sys/bus/mdev/devices/8c4c3f39-1a0e-5c6b-9a59-4d1c39a8d6f1,id=gpu0,bus=gpup0,addr=0x0.0",
                "-device",
                "pcie-root-port,id=gpup1,bus=pcie.0,chassis=65,addr=0x1c.1",
                "-device",
                "vfio-pci,sysfsdev=/sys/bus/mdev/devices/1b0a7e43-5f0d-5e2a-8d55-0a7d39f1c2e9,id=gpu1,bus=gpup1,addr=0x0.0",
            ]
        );
    }

    /// 벤더 VFIO vGPU: VF를 PCI 장치로
    #[test]
    fn vendor_vfio_vf() {
        let args = gpu_args(
            &[pci("0000:41:00.4", &[], 0)],
            MachineType::Q35,
            Firmware::Uefi,
        );
        assert_eq!(
            args[1],
            (
                "-device",
                "vfio-pci,host=0000:41:00.4,id=gpu0,bus=gpup0,addr=0x0.0".to_string()
            )
        );
        assert_eq!(args.len(), 2);
    }

    /// 큰 BAR: 합 48 GiB × 2 → 128G 창(q35만, 16 GiB 이하는 그대로)
    #[test]
    fn big_bars_widen_the_q35_hole() {
        let gpus = [pci("0000:41:00.0", &[], 32), pci("0000:c1:00.0", &[], 16)];
        let args = gpu_args(&gpus, MachineType::Q35, Firmware::Uefi);
        assert_eq!(
            args[0],
            ("-global", "q35-pcihost.pci-hole64-size=128G".to_string())
        );
        let small = gpu_args(
            &[pci("0000:41:00.0", &[], 16)],
            MachineType::Q35,
            Firmware::Uefi,
        );
        assert!(small.iter().all(|(f, _)| *f != "-global"));
    }

    /// 화면: BIOS q35의 PCI GPU만 `x-vga=on`(UEFI는 GOP)
    #[test]
    fn display_adds_x_vga_only_for_bios() {
        let mut gpu = pci("0000:41:00.0", &[], 1);
        gpu.display = true;
        let bios = gpu_args(std::slice::from_ref(&gpu), MachineType::Q35, Firmware::Bios);
        assert_eq!(
            bios[1].1,
            "vfio-pci,host=0000:41:00.0,id=gpu0,bus=gpup0,addr=0x0.0,x-vga=on"
        );
        let uefi = gpu_args(&[gpu], MachineType::Q35, Firmware::Uefi);
        assert_eq!(
            uefi[1].1,
            "vfio-pci,host=0000:41:00.0,id=gpu0,bus=gpup0,addr=0x0.0"
        );
    }

    /// aarch64 virt: 같은 포트 모양, 큰 BAR에도 창 인자가 없다(highmem 기본).
    #[test]
    fn aarch64_virt() {
        let args = gpu_args(
            &[pci("0000:01:00.0", &["0000:01:00.1"], 64)],
            MachineType::Virt,
            Firmware::Uefi,
        );
        assert_eq!(
            flat(&args),
            [
                "-device",
                "pcie-root-port,id=gpup0,bus=pcie.0,chassis=64,addr=0x1c.0,multifunction=on",
                "-device",
                "vfio-pci,host=0000:01:00.0,id=gpu0,bus=gpup0,addr=0x0.0,multifunction=on",
                "-device",
                "vfio-pci,host=0000:01:00.1,id=gpu0f1,bus=gpup0,addr=0x0.1",
            ]
        );
    }

    const MIB: u64 = 1 << 20;

    /// GPU 하나의 64비트 BAR 합: BAR1 + BAR3 32 MiB(BAR0 16 MiB는 32비트라 세지 않음 — 제품 설명서)
    fn bars(bar1_gib: u64) -> RuntimeGpu {
        RuntimeGpu {
            bar_bytes: bar1_gib * GIB + 32 * MIB,
            ..pci("0000:41:00.0", &[], 0)
        }
    }

    /// 계획 95: 모델별 8장 VM의 창. BAR1은 NVIDIA 제품 설명서(A100 80GB·H100 PCIe 128 GiB, H200 NVL 256 GiB)이고 B300은
    /// 공개 수치가 없어 NVIDIA vGPU 안내서의 "VM에 줄 MMIO 768 GB"를 넘는 512 GiB BAR로 셈한다. q35 창은 NVIDIA가 권하는 VM MMIO
    /// (GPU당 A100 80GB·H100 256 GB, H200 512 GB, B300 768 GB) 합 이상이고, 46비트(64 TiB) 호스트에 RAM 4 TiB와 함께 든다.
    #[test]
    fn eight_gpu_windows_per_model() {
        for (model, bar1, nvidia_mmio_gib, window_gib, ovmf_mib, virt_gib) in [
            ("A100 80GB", 128, 256, 4096, 4 << 20, Some(2048)),
            ("H100", 128, 256, 4096, 4 << 20, Some(2048)),
            ("H200 NVL", 256, 512, 8192, 8 << 20, Some(4096)),
            ("B300", 512, 768, 16384, OVMF_MMIO64_MAX_MIB, Some(8192)),
        ] {
            let gpus = vec![bars(bar1); 8];
            let window = big_bar_window(&gpus).unwrap();
            assert_eq!(window / GIB, window_gib, "{model}");
            assert!(window / GIB >= 8 * nvidia_mmio_gib, "{model}");
            assert!(window + (4 << 40) <= 1 << 46, "{model}");
            let args = gpu_args(&gpus, MachineType::Q35, Firmware::Uefi);
            assert_eq!(
                args[..2],
                [
                    (
                        "-global",
                        format!("q35-pcihost.pci-hole64-size={window_gib}G")
                    ),
                    (
                        "-fw_cfg",
                        format!("name=opt/ovmf/X-PciMmio64Mb,string={ovmf_mib}")
                    ),
                ],
                "{model}"
            );
            // BIOS(SeaBIOS)는 OVMF 창이 없다.
            let bios = gpu_args(&gpus, MachineType::Q35, Firmware::Bios);
            assert!(bios.iter().all(|(f, _)| *f != "-fw_cfg"));
            assert_eq!(virt_high_mmio_gib(&gpus), virt_gib, "{model}");
            // aarch64 virt는 gpu_args에 창 인자가 없다(부르는 쪽이 -machine에 단다).
            let virt = gpu_args(&gpus, MachineType::Virt, Firmware::Uefi);
            assert!(virt.iter().all(|(f, _)| *f == "-device"));
        }
        // 한두 장은 virt 기본 창(512 GiB)에 든다 — QEMU 10.0 전도 켤 수 있다.
        assert_eq!(virt_high_mmio_gib(&[bars(128)]), None);
        assert_eq!(virt_high_mmio_gib(&vec![bars(128); 2]), None);
        assert_eq!(virt_high_mmio_gib(&[bars(256)]), None);
        assert_eq!(virt_high_mmio_gib(&vec![bars(256); 2]), Some(1024));
        // 작은 BAR(L4·T4 따위)는 아무것도 더하지 않는다.
        assert_eq!(big_bar_window(&[bars(8)]), None);
        assert_eq!(virt_high_mmio_gib(&[bars(8)]), None);
    }
}
