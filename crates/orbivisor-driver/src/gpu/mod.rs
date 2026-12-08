//! 노드 GPU(계획 94-2, 설계 §4·§5.3·§7.2): sysfs 찾기([`discover`]), 드라이버 묶음·VF 수·남은 vGPU 치우기([`bind`]),
//! NVML 트레이트와 MIG 배치([`nvidia`]), VM을 켜고 끌 때 vGPU 만들기·치우기([`vgpu`], 94-4), 진짜 NVML(`nvml`, 기능
//! `gpu-nvml`)·호출 시간 제한([`timed`])·AMD/Intel sysfs 지표([`sysfs_metrics`], 94-6). 노드 루프(`GpuKeeper`)는 orbivisord에 있다. 모두 sysfs 뿌리를 인자로 받아 시험은
//! 가짜 트리를 쓰고, 명령은 [`crate::ceph::CommandRunner`]로 돌려 시험은 가짜 실행기를 쓴다.

pub mod bind;
pub mod discover;
pub mod nvidia;
#[cfg(feature = "gpu-nvml")]
pub mod nvml;
pub mod sysfs_metrics;
pub mod timed;
pub mod vgpu;

pub use bind::{SysWrite, bind_vfio, restore_driver, set_numvfs, sweep};
pub use discover::{VendorTypes, discover, discover_with};
pub use nvidia::{
    FakeNvml, MigOutcome, NVIDIA_SMI, NoNvml, Nvml, NvmlGpu, NvmlSample, VgpuSample, XidEvent,
    apply_mig_layout,
};
pub use timed::TimedNvml;

/// 이 노드의 NVML(계획 94-6): 기능 `gpu-nvml`이고 `libnvidia-ml.so.1`을 열 수 있으면 진짜 NVML을 2초 제한([`TimedNvml`])으로
/// 감싼 것, 아니면 [`NoNvml`]이다.
pub fn open_nvml() -> std::sync::Arc<dyn Nvml> {
    #[cfg(feature = "gpu-nvml")]
    if let Some(real) = nvml::open() {
        tracing::info!("opened NVML ({})", nvml::LIB);
        return std::sync::Arc::new(TimedNvml::new(std::sync::Arc::new(real)));
    }
    std::sync::Arc::new(NoNvml)
}
