//! GPU QEMU 인자(계획 94-4, 설계 §7.3). GPU마다 전용 `pcie-root-port`(slot [`GPU_SLOT`]의 함수 하나씩 — 핫플러그 포트
//! `0x1e`와 따로라 다른 장치의 주소가 그대로다)를 두고 그 아래 `vfio-pci`를 단다.
//!
//! - passthrough: `vfio-pci,host=<BDF>`. 같은 slot의 다른 함수(오디오 `.1`)는 같은 포트의 같은 함수 번호로 붙이고 주
//!   함수에 `multifunction=on`.
//! - 벤더 VFIO vGPU: VF를 `vfio-pci,host=<VF BDF>`로(형식은 노드가 VF에 먼저 씀).
//! - mdev vGPU: `vfio-pci,sysfsdev=/sys/bus/mdev/devices/<uuid>`.
//! - 화면(`display`): 흉내 화면은 부르는 쪽(`cmdline`)이 빼고, BIOS q35의 PCI GPU는 `x-vga=on`(UEFI는 GPU의 GOP).
//! - 큰 BAR: 64비트 BAR 합이 16 GiB를 넘으면 q35는 `-global q35-pcihost.pci-hole64-size=<2^n ≥ 합 × 2>`. aarch64
//!   `virt`는 높은 PCI 창(`highmem`)이 기본이라 더할 것이 없다.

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

const GIB: u64 = 1 << 30;

/// 인자 하나(`-device`·`-global`과 값)
pub type Arg = (&'static str, String);

/// GPU 인자: 큰 BAR 창, GPU마다 루트 포트와 `vfio-pci`. GPU가 없으면 빈 목록이다.
pub fn gpu_args(gpus: &[RuntimeGpu], machine: MachineType, firmware: Firmware) -> Vec<Arg> {
    let mut out = Vec::new();
    if gpus.is_empty() {
        return out;
    }
    let bars: u64 = gpus.iter().map(|g| g.bar_bytes).sum();
    if machine == MachineType::Q35 && bars > BIG_BAR_BYTES {
        let size = bars.saturating_mul(2).next_power_of_two();
        out.push((
            "-global",
            format!("q35-pcihost.pci-hole64-size={}G", size / GIB),
        ));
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
}
