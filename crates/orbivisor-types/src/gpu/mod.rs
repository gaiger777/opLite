//! GPU(계획 94 설계): 노드가 찾은 GPU([`node`]), 클러스터 자원 GPU 풀([`pool`]), VM의 GPU 청구·할당([`request`]),
//! 자리 셈 [`fit::gpu_fits`], 노드 그룹([`group`]), 준비 점검 [`check::gpu_check`]. 모두 타입과 순수 판단이다 —
//! sysfs·NVML·QEMU·Raft는 다른 크레이트가 한다. 배치기(리더)와 VM을 켜는 노드가 같은 함수를 쓴다(설계 §7.1).
//!
//! 새 칸은 모두 비면 쓰지 않는다: GPU를 쓰지 않는 클러스터의 VM·노드·규칙·HA 그룹·폴더 JSON은 계획 94 전과 바이트까지 같다.

pub mod check;
pub mod fit;
pub mod group;
pub mod list;
pub mod models;
pub mod node;
pub mod pool;
pub mod request;
pub mod share;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use check::{CheckLine, CheckState, gpu_check};
pub use fit::{GpuHost, GpuShortage, Pick, gpu_fits};
pub use group::{
    GpuAuto, GroupNode, NodeGroup, NodeGroupSpec, NodeGroupStatus, Reserve, ReserveEffect,
    ReserveFor, groups_of, is_member, members, reserve_effect,
};
pub use list::{GpuBind, GpuCheckReply, GpuList, GpuPoolPreview, GpuRow, GpuUse};
pub use models::{KnownModel, is_nvswitch, known_model, mig_layout_problem};
pub use node::{
    AccelKind, GpuDevice, GpuIsolation, GpuVendor, IommuState, MigInstance, MigState,
    NodeGpuConfig, NodeGpus, NvidiaHost, SriovVfs, VfSchedule, VgpuMode, VgpuType,
};
pub use pool::{
    GpuMode, GpuPool, GpuPoolSpec, GpuPoolStatus, GpuSelector, PoolCapacity, PoolDevice,
    PoolNodeStatus, owner_on,
};
pub use request::{GpuAssignment, GpuMovePolicy, GpuRequest, MigSlot, VgpuSlot};
pub use share::{ShareDriver, share_current, share_driver, share_types};

/// 한 VM의 GPU 청구 수 상한, 청구 하나의 `count` 상한
pub const MAX_GPU_REQUESTS: usize = 8;
pub const MAX_GPU_COUNT: u8 = 8;
/// GPU 하나의 MIG 인스턴스 상한(A100·H100·B200 모두 7)
pub const MAX_MIG_INSTANCES: usize = 7;
/// 노드 그룹 아끼기 벌점 기본값(설계 §19 물음 5 — soft·80)
pub const DEFAULT_RESERVE_WEIGHT: u8 = 80;
/// 설명 글 상한(글자)
pub const MAX_DESCRIPTION: usize = 200;
/// vGPU 형식 이름·메타데이터 키/값 상한(바이트)
pub const MAX_NAME_LEN: usize = 64;

/// 반드시(hard) 또는 되도록(soft). 수동 고정 `pin`, VM `placement.mode`, 노드 그룹 아끼기 `reserve.mode`가 쓴다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Strictness {
    #[default]
    Hard,
    Soft,
}

impl Strictness {
    pub fn is_hard(&self) -> bool {
        *self == Strictness::Hard
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Strictness::Hard => "hard",
            Strictness::Soft => "soft",
        }
    }
}

/// PCI 주소 꼴 `^[0-9a-f]{4}:[0-9a-f]{2}:[0-9a-f]{2}\.[0-7]$`(도메인:버스:장치.함수, 소문자)
pub fn is_pci_address(s: &str) -> bool {
    let b = s.as_bytes();
    let hex =
        |r: std::ops::Range<usize>| b[r].iter().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'));
    b.len() == 12
        && hex(0..4)
        && b[4] == b':'
        && hex(5..7)
        && b[7] == b':'
        && hex(8..10)
        && b[10] == b'.'
        && matches!(b[11], b'0'..=b'7')
}

/// 같은 slot(도메인:버스:장치)인지 — 함수 번호만 다름(GPU와 그 오디오 함수 `.1`)
pub fn same_slot(a: &str, b: &str) -> bool {
    is_pci_address(a) && is_pci_address(b) && a[..10] == b[..10]
}

/// MIG 프로필 꼴 `^\d+g\.\d+gb(\+me|\+me\.all|-me|\+gfx)?$`(예: `3g.40gb`, `1g.10gb+me`, `7g.269gb`). 붙임말은 NVIDIA MIG
/// 안내서의 것(`+me` 미디어 엔진, RTX PRO Blackwell의 `+me.all`·`-me`·`+gfx` — 계획 95).
pub fn is_mig_profile(s: &str) -> bool {
    fn digits(s: &str) -> bool {
        !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())
    }
    let s = MIG_SUFFIXES
        .iter()
        .find_map(|x| s.strip_suffix(x))
        .unwrap_or(s);
    let Some((g, rest)) = s.split_once("g.") else {
        return false;
    };
    let Some(gb) = rest.strip_suffix("gb") else {
        return false;
    };
    digits(g) && digits(gb)
}

/// MIG 프로필 붙임말(긴 것 먼저)
const MIG_SUFFIXES: [&str; 4] = ["+me.all", "+me", "-me", "+gfx"];

/// PCI vendor·device id 꼴: 16진 소문자 네 자리(예: `10de`, `20b5`)
pub fn is_pci_id(s: &str) -> bool {
    s.len() == 4 && s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// vGPU 형식 이름 꼴: 1~64바이트, 공백·제어 문자 없음(예: `L40S-4Q`, `A100-3-20C`)
pub fn is_type_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_NAME_LEN
        && s.chars().all(|c| !c.is_whitespace() && !c.is_control())
}

/// GPU 풀·노드 그룹·VM 청구·노드 GPU 설정의 검사 오류(API는 400으로 낸다).
#[derive(Debug, Error, PartialEq, Eq)]
pub enum GpuError {
    #[error("give exactly one of select and devices")]
    PoolSelector,
    #[error("{0:?} is not a PCI id (4 lowercase hex digits, e.g. 10de)")]
    PciId(String),
    #[error("{0:?} is not a PCI address (e.g. 0000:41:00.0)")]
    Address(String),
    #[error("device {0:?} is listed more than once")]
    DuplicateDevice(String),
    #[error("node {0:?} is not a valid node name")]
    NodeName(String),
    #[error("node {0:?} is listed more than once")]
    DuplicateNode(String),
    #[error("{0:?} is not a valid name")]
    Name(String),
    #[error("model_contains must not be empty")]
    EmptyModel,
    #[error("{0:?} is not a vGPU type name (1-64 characters without spaces)")]
    TypeName(String),
    #[error("vGPU type {0:?} is listed more than once")]
    DuplicateType(String),
    #[error("passthrough pools take no vgpu_types or mig_layout")]
    ProfilesOnPassthrough,
    #[error("vgpu pools take no mig_layout")]
    MigLayoutOnVgpu,
    #[error("mig pools need a mig_layout")]
    MigLayoutMissing,
    #[error("mig_layout has at most {MAX_MIG_INSTANCES} instances")]
    MigLayoutTooLong,
    #[error("{0:?} is not a MIG profile (e.g. 3g.40gb)")]
    MigProfile(String),
    #[error("select.vf is only for passthrough pools")]
    VfNotPassthrough,
    #[error("description must be at most {MAX_DESCRIPTION} characters")]
    Description,
    #[error("count must be between 1 and {MAX_GPU_COUNT}")]
    Count,
    #[error("a VM takes at most {MAX_GPU_REQUESTS} GPU requests")]
    TooManyRequests,
    #[error("pin is only for a request with a device")]
    PinWithoutDevice,
    #[error("a GPU request with a device needs the VM's node")]
    DeviceWithoutNode,
    #[error("passthrough GPUs take no profile (gpu pool {0:?})")]
    ProfileOnPassthrough(String),
    #[error("{mode} gpu pool {pool:?} needs a profile")]
    ProfileRequired { pool: String, mode: &'static str },
    #[error("profile {profile:?} is not allowed in gpu pool {pool:?}")]
    ProfileNotAllowed { pool: String, profile: String },
    #[error("gpu pool {0:?} not found")]
    PoolNotFound(String),
    #[error("a VM takes one vGPU type per gpu pool ({0:?})")]
    MixedVgpuTypes(String),
    #[error("GPU VMs pin all their memory; max_memory_mib (memory hotplug) cannot be used")]
    MemoryNotPinnable,
    #[error("tag {0:?} must be key=value")]
    Tag(String),
    #[error("give at least one of nodes, selector and auto_gpu")]
    EmptyGroup,
    #[error("weight must be between 1 and 100")]
    Weight,
    #[error("reserve for folder needs the group in a folder")]
    ReserveNeedsFolder,
    #[error("ha_reserve must be 1-8 nodes or 1-90 percent")]
    HaReserve,
    #[error("metadata key {0:?} must be 1-64 characters and values at most 256")]
    Metadata(String),
}

/// 이름이 리소스 이름 규칙에 맞는지(풀·노드 그룹·노드)
pub(crate) fn check_name(name: &str, bad: fn(String) -> GpuError) -> Result<(), GpuError> {
    crate::resource::validate_name(name).map_err(|_| bad(name.to_string()))
}

pub(crate) fn check_description(d: &Option<String>) -> Result<(), GpuError> {
    if d.as_ref()
        .is_some_and(|d| d.chars().count() > MAX_DESCRIPTION)
    {
        return Err(GpuError::Description);
    }
    Ok(())
}

pub(crate) fn is_false(b: &bool) -> bool {
    !*b
}

pub(crate) fn yes() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_and_profile_shapes() {
        for ok in ["0000:41:00.0", "abcd:ef:1f.7", "0000:00:02.1"] {
            assert!(is_pci_address(ok), "{ok}");
        }
        for bad in [
            "",
            "41:00.0",
            "0000:41:00.8",
            "0000:41:00.00",
            "0000:41:0g.0",
            "0000-41:00.0",
            "0000:41:00.0 ",
            "0000:4A:00.0",
        ] {
            assert!(!is_pci_address(bad), "{bad}");
        }
        assert!(same_slot("0000:41:00.0", "0000:41:00.1"));
        assert!(!same_slot("0000:41:00.0", "0000:41:01.0"));
        for ok in [
            "3g.40gb",
            "1g.10gb+me",
            "7g.80gb",
            "10g.141gb",
            "7g.269gb",
            "1g.24gb+me.all",
            "1g.24gb-me",
            "2g.48gb+gfx",
        ] {
            assert!(is_mig_profile(ok), "{ok}");
        }
        for bad in [
            "",
            "3g40gb",
            "g.40gb",
            "3g.gb",
            "3g.40GB",
            "3g.40gb+mex",
            "3g.40gb+me+me",
            "a3g.40gb",
            "1g.24gb+gfx+me",
            "1g.24gb+me.al",
            "1g.24gb-gfx",
        ] {
            assert!(!is_mig_profile(bad), "{bad}");
        }
        assert!(is_pci_id("10de") && is_pci_id("20b5"));
        for bad in ["10DE", "10d", "0x10de", "10dex"] {
            assert!(!is_pci_id(bad), "{bad}");
        }
        assert!(is_type_name("L40S-4Q") && !is_type_name("L40S 4Q") && !is_type_name(""));
        assert_eq!(serde_json::to_value(Strictness::Soft).unwrap(), "soft");
        assert_eq!(Strictness::default(), Strictness::Hard);
    }

    /// 계획 94 전 모양 고정물: GPU 칸이 없는 VM·노드·배치 규칙·HA 그룹·폴더 JSON은 읽고 다시 쓰면 바이트까지 같다
    /// (새 칸은 비면 쓰지 않음 — VM `gpus`·`gpu_policy`·`gpu_guest_metrics`·`placement.node_group`·`status.gpus`, 노드
    /// `gpu`·`gpus`, 규칙·HA 그룹 `node_group`, 할당량 `gpus`).
    #[test]
    fn old_resources_keep_their_bytes() {
        fn same<T: serde::de::DeserializeOwned + Serialize>(old: &str) {
            let value: T = serde_json::from_str(old).unwrap();
            assert_eq!(serde_json::to_string(&value).unwrap(), old);
        }
        same::<crate::vm::Vm>(
            r#"{"id":"01890000-0000-7000-8000-000000000001","name":"web-01","revision":7,"labels":{"app":"web"},"spec":{"cpu":{"sockets":1,"cores":4,"model":"host"},"memory_mib":8192,"firmware":"uefi","machine":"q35","disks":[{"volume":"web-01-root","bus":"virtio-blk","boot_order":1}],"nics":[{"network":"lan","model":"virtio","mac":null}],"power":"running","restart":"on-failure","node":"01890000-0000-7000-8000-000000000001","snapshot_schedule":null,"ha":false,"placement":{"pinned":true},"folder":"01890000-0000-7000-8000-000000000001"},"status":{"phase":"running","node":"01890000-0000-7000-8000-000000000001","pid":42,"last_error":null,"snapshot":null,"schedule_error":null,"started_at":1700000000000}}"#,
        );
        same::<crate::node::Node>(
            r#"{"id":"01890000-0000-7000-8000-000000000001","name":"svc01","revision":3,"spec":{"address":"192.168.0.181:8006","maintenance":false,"witness":false},"status":{"online":true,"cpus":8,"memory_mib":16000,"hypervisor":"qemu-kvm","bridges":[],"arch":"aarch64","pools":{},"version":"0.94.0","features":["node-drain","dpm"]}}"#,
        );
        same::<crate::placement::PlacementRule>(
            r#"{"id":"01890000-0000-7000-8000-000000000001","name":"db-rack","revision":1,"spec":{"kind":"soft-node-affinity","vms":[],"vm_tag":"app=db","nodes":[],"node_tag":"zone=rack-a","weight":30,"enabled":true,"ha_may_violate":false},"status":{}}"#,
        );
        same::<crate::placement::HaGroup>(
            r#"{"id":"01890000-0000-7000-8000-000000000001","name":"prod","revision":1,"spec":{"nodes":[{"node":"svc01","priority":10},{"node":"svc02","priority":0}],"restricted":true,"nofailback":false},"status":{}}"#,
        );
        same::<crate::folder::Folder>(
            r#"{"id":"01890000-0000-7000-8000-000000000001","name":"team-a","revision":1,"spec":{"name":"Team A","kind":"vm","quota":{"vcpus":16,"memory_mib":65536,"vms":10}},"status":{}}"#,
        );
    }

    /// 새 칸을 쓰면 왕복한다.
    #[test]
    fn new_fields_round_trip() {
        let mut vm: crate::vm::VmSpec = serde_json::from_value(serde_json::json!({
            "cpu": {"cores": 4}, "memory_mib": 8192, "machine": "q35"
        }))
        .unwrap();
        vm.gpus = vec![GpuRequest {
            profile: Some("L40S-4Q".into()),
            ..GpuRequest::new("l40s")
        }];
        vm.gpu_policy = Some(GpuMovePolicy::Restart);
        vm.gpu_guest_metrics = true;
        vm.placement = Some(crate::vm::VmPlacement {
            pinned: false,
            node_group: Some("gpu-a100".into()),
            mode: Strictness::Soft,
            trusted_host: false,
        });
        let json = serde_json::to_value(&vm).unwrap();
        assert_eq!(
            json["gpus"],
            serde_json::json!([{"pool": "l40s", "profile": "L40S-4Q"}])
        );
        assert_eq!(json["gpu_policy"], "restart");
        assert_eq!(json["gpu_guest_metrics"], true);
        assert_eq!(
            json["placement"],
            serde_json::json!({"pinned": false, "node_group": "gpu-a100", "mode": "soft"})
        );
        assert_eq!(
            serde_json::from_value::<crate::vm::VmSpec>(json).unwrap(),
            vm
        );

        let quota = crate::folder::FolderQuota {
            gpus: [("a100".to_string(), 4)].into(),
            ..Default::default()
        };
        let json = serde_json::to_value(&quota).unwrap();
        assert_eq!(json, serde_json::json!({"gpus": {"a100": 4}}));
        assert!(!quota.is_empty());
        assert_eq!(
            serde_json::from_value::<crate::folder::FolderQuota>(json).unwrap(),
            quota
        );

        let status = crate::node::NodeStatus {
            gpus: Some(NodeGpus::default()),
            ..Default::default()
        };
        let json = serde_json::to_value(&status).unwrap();
        assert!(json["gpus"].is_object());
        assert_eq!(
            serde_json::from_value::<crate::node::NodeStatus>(json).unwrap(),
            status
        );
    }
}
