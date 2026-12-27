//! 시스템 컨테이너(계획 175)의 노드 쪽: `crun`이 돌리는 권한 없는 리눅스 컨테이너. 컨테이너마다 systemd 서비스 하나와 그 주 프로세스인
//! 지킴이([`monitor`])가 있어, 데몬이 다시 떠도 컨테이너는 그대로 돈다.

mod build;
mod config;
pub(crate) mod console;
mod driver;
pub(crate) mod ended;
mod ids;
mod isolation;
#[cfg(target_os = "linux")]
pub mod monitor;
#[cfg(target_os = "linux")]
mod netlink;
mod nic;
mod probe;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod rootfs;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) mod unit;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod unpack;

#[cfg(target_os = "linux")]
pub use build::unpack_helper;
pub use build::{CONTAINER_UNPACK_COMMAND, RootfsRequest, build_rootfs};
pub use config::{Launch, oci_config};
pub use driver::{ContainerConfig, ContainerHypervisor};
pub use ended::Ended;
pub use ids::UidRanges;
pub use isolation::IsolationEnv;
pub(crate) use isolation::NO_VIRTUALIZATION;
pub use probe::{LEAVE_OUT_CONTAINERS, ProbeEnv, probe};
pub use unit::{CONTAINER_MONITOR_COMMAND, start, unit_name};

#[cfg(test)]
pub(crate) use driver::tests;
