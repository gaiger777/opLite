//! 노드 GPU(계획 94-2, 설계 §4·§5.3·§7.2): sysfs 찾기([`discover`]), 드라이버 묶음·VF 수·남은 vGPU 치우기([`bind`]),
//! NVML 트레이트와 MIG 배치([`nvidia`]), VM을 켜고 끌 때 vGPU 만들기·치우기([`vgpu`], 94-4). 노드 루프(`GpuKeeper`)는 orbivisord에 있다. 모두 sysfs 뿌리를 인자로 받아 시험은
//! 가짜 트리를 쓰고, 명령은 [`crate::ceph::CommandRunner`]로 돌려 시험은 가짜 실행기를 쓴다.

pub mod bind;
pub mod discover;
pub mod nvidia;
pub mod vgpu;

pub use bind::{SysWrite, bind_vfio, restore_driver, set_numvfs, sweep};
pub use discover::{VendorTypes, discover, discover_with};
pub use nvidia::{
    FakeNvml, MigOutcome, NVIDIA_SMI, NoNvml, Nvml, NvmlGpu, NvmlSample, VgpuSample, XidEvent,
    apply_mig_layout,
};
