//! 노드 GPU(계획 94). 노드 루프 [`keeper::GpuKeeper`] — 찾기·묶기·VF·MIG·`NodeStatus.gpus` 쓰기.

pub mod keeper;

pub use keeper::{GpuConfig, GpuKeeper};
