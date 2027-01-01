use std::collections::BTreeMap;
use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::cpu::NodeCpu;
use crate::ha_check::{CheckReport, CheckState};
use crate::numa::{HostResources, NodeTopology};
use crate::resource::{Kind, Resource, ResourceSpec};
use crate::sdn::{NodeSdn, NodeSdnConfig};
use crate::vm::Arch;

/// 클러스터 노드. 리소스 id는 그 노드의 Raft 노드 id와 같다.
pub type Node = Resource<NodeSpec, NodeStatus>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NodeSpec {
    /// API 주소 (`host:port`)
    pub address: String,
    /// 유지보수 중인 노드에는 스케줄러가 VM을 새로 배치하지 않는다.
    #[serde(default)]
    pub maintenance: bool,
    /// 위트니스 노드: Raft 투표만 하고 VM을 돌리지 않는다. 합류할 때 정해지고 바뀌지 않는다.
    #[serde(default)]
    pub witness: bool,
    /// 이 노드의 역할. 없으면 기본 역할(위트니스가 아니면 `api`)이다. 옛 노드는 이 필드를 모르므로 기본이면
    /// 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub roles: Option<Vec<NodeRole>>,
    /// 예약·전용 CPU와 hugepages 예약(계획 64 §7). 없으면 공유 = 모든 CPU — 지금과 같고 쓰지 않아 옛 노드도 푼다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub host_resources: Option<HostResources>,
    /// SDN physnet 연결과 게이트웨이 노드(계획 66 §7). 없으면 쓰지 않아 옛 노드도 푼다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub sdn: Option<NodeSdnConfig>,
    /// GPU 설정 — SR-IOV VF 수·제외 장치(계획 94 §5.4). 없으면 쓰지 않아 옛 노드도 푼다(넣기는 기능 `gpu` 뒤).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub gpu: Option<crate::gpu::NodeGpuConfig>,
    /// 호스트 폴더나 공간(계획 101). 없으면 루트이고 쓰지 않아 옛 노드도 푼다. 바꾸기는 `POST /folders/{id}/members`로만.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub folder: Option<uuid::Uuid>,
}

/// 노드의 역할
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum NodeRole {
    /// 앞단(로드 밸런서·VIP)이 부르는 API 노드. 헬스 체크(`?ready`)는 이 역할이 없으면 503이다.
    Api,
}

impl NodeSpec {
    /// 이 노드의 역할. 정하지 않았으면 위트니스가 아닌 노드는 `api`, 위트니스는 없음이다.
    pub fn roles(&self) -> Vec<NodeRole> {
        match &self.roles {
            Some(roles) => roles.clone(),
            None if self.witness => Vec::new(),
            None => vec![NodeRole::Api],
        }
    }

    /// API 노드인지(위트니스는 API가 없으므로 늘 아니다)
    pub fn is_api(&self) -> bool {
        !self.witness && self.roles().contains(&NodeRole::Api)
    }
}

impl ResourceSpec for NodeSpec {
    const KIND: Kind = Kind::Node;
    type Status = NodeStatus;
}

/// 노드가 시작할 때 스스로 기록한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct NodeStatus {
    pub online: bool,
    pub cpus: u32,
    /// 쓸 수 있는 메모리(MiB, Linux `MemTotal`). 용량·할당·배치는 이것을 본다.
    pub memory_mib: u64,
    /// 장착 메모리(MiB, 켜진 메모리 블록 × 블록 크기). 노드가 등록할 때 쓴다. 모르면(macOS·옛 노드) None이다.
    /// `memory_mib`와의 차이는 kdump 예약(`memory_kdump_mib`)과 커널·펌웨어 예약이다(화면용).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub memory_installed_mib: Option<u64>,
    /// kdump(crashkernel) 예약 메모리(MiB, `/sys/kernel/kexec_crash_size`). 노드가 등록할 때 쓴다. 없거나 0이면 None이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub memory_kdump_mib: Option<u64>,
    /// 이 노드의 Ceph 클라이언트 키링에 쓴 가장 새 키 세대(계획 131-3 — Ceph 에이전트가 쓴다). 키 교체 Task는 온라인 노드가 모두
    /// 새 세대를 알린 뒤에 풀 사용자를 바꾼다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ceph_key_gen: Option<u32>,
    /// 예: `qemu-hvf`, `qemu-kvm`, `qemu-tcg`
    pub hypervisor: String,
    /// 이 노드에 있는 Linux 브리지. 스케줄러가 브리지 네트워크를 쓰는 VM을 배치할 때 본다.
    pub bridges: Vec<BridgeInfo>,
    /// 이 노드의 CPU 아키텍처. 옛 버전 노드는 기록하지 않아 None이다.
    pub arch: Option<Arch>,
    /// 이 노드가 쓸 수 있는 스토리지 풀(풀 이름 → 상태). 노드가 주기적으로 기록한다.
    pub pools: BTreeMap<String, PoolState>,
    /// 공유 볼륨 그룹의 잠금 준비(계획 181). 노드가 풀과 함께 주기적으로 기록한다. LVM이 없거나 옛 노드면 None이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub san: Option<SanNodeState>,
    /// 이 노드의 HA 펜싱. None이면 펜싱이 꺼져 HA VM을 돌리지 않는다(위트니스는 늘 None).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    // 없으면 빼고 쓰므로 API 문서에서도 null·기본값이 아니라 선택 필드다.
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ha: Option<NodeHa>,
    /// VXLAN 패킷을 주고받는 이 노드의 주소. 없으면 이 노드에 VXLAN 장치를 만들지 않는다(위트니스는 늘
    /// None).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(value_type = String, format = "ip", nullable = false, default)
    )]
    pub underlay: Option<IpAddr>,
    /// 이 노드에 VM 방화벽(nftables)이 있다. 보안 그룹을 건 NIC가 있는 VM은 이런 노드에서만 돈다
    /// (위트니스는 늘 false).
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub firewall: bool,
    /// 이 노드에서 도는 orbivisord의 빌드 버전. 노드가 등록할 때 쓴다(옛 버전 노드는 None).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub version: Option<String>,
    /// 이 노드의 APT 업데이트 확인 결과. 업데이트가 켜진 노드는 등록할 때 `Some`(아직 확인 전이면
    /// 빈 값)이고, 꺼진 노드(위트니스, macOS 등)와 옛 노드는 None이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub updates: Option<NodeUpdates>,
    /// 이 노드 OS의 보안 패치 상태(계획 199). dnf나 apt가 있는 노드만 알린다(옛 노드·위트니스는 None).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub os_patches: Option<crate::os_patch::OsPatchReport>,
    /// 이 노드의 orbivisord가 아는 기능(예: `node-drain`). 노드가 등록할 때 쓴다(옛 노드는 비어 있다). 새 기능을
    /// 쓰는 API는 모든 노드가 그 기능을 적었는지 본다(버전이 섞여도 된다).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub features: Vec<String>,
    /// 이 노드가 원하는 클러스터 링크(`host:port`, 앞이 우선). 노드가 등록할 때 설정의 `cluster_addresses`로
    /// 쓴다(옛 노드는 비어 있다). 리더가 Raft 멤버십의 링크를 이것에 맞춘다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub cluster_addresses: Vec<String>,
    /// 호스트가 꺼지는 중이라 이 노드가 종료 정책대로 정리하며 남긴 표시. 노드가 다시 등록할 때 지운다. 리더는
    /// `freeze` 표시가 있는 오프라인 노드의 HA VM을 옮기지 않는다(옛 노드는 이 필드를 무시한다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub shutdown: Option<NodeShutdown>,
    /// 이웃 노드가 이 노드의 전원 끄기 펜싱 방법으로 전원을 읽어 본 마지막 결과. 이 노드가 쓴다(`NodeFence`가
    /// 없으면 None). 옛 노드는 이 필드를 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub fence_check: Option<FenceCheck>,
    /// 이 노드의 네트워크 인터페이스(루프백·tap·opld가 만든 장치 빼고 64개까지). 노드가 쓴다. HA 검사를 고를 때
    /// 보고, 본딩 포트 상태를 보인다. 옛 노드는 이 필드를 무시한다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub interfaces: Vec<NodeInterface>,
    /// 노드가 기억하는 포트(계획 75 리뷰 2, [`crate::physical::KnownPort`]): 역할이 업링크·underlay·service였던 포트를
    /// 이름으로 기억해, 링크가 끊길 때 주소가 떨어지거나 netdev가 사라져도 물리 관계·링크 경보가 그 포트를 그 역할 그대로
    /// 끊김으로 본다. 노드가 쓰고(지난 값에서 이어 가므로 다시 시작해도 남음), 리더는 `POST /nodes/{key}/forget-ports`로
    /// 일부러 뺀 포트를 지운다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub known_ports: Vec<crate::physical::KnownPort>,
    /// 이 노드의 HA 검사 결과(화면용, 바뀔 때만 쓴다). 리더는 리스 갱신에 실린 결과로 판단한다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub checks: Vec<CheckReport>,
    /// 이 노드의 QEMU가 할 수 있는 핫플러그(계획 54). 노드가 시작할 때 쓴다. 없으면(옛 노드·위트니스) 모두 못 한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub hotplug: Option<NodeHotplug>,
    /// 이 노드가 켤 수 있는 펌웨어 장치(계획 59: swtpm·Secure Boot 펌웨어). 노드가 시작할 때와 노드 검사가 쓴다.
    /// 없으면(옛 노드·위트니스) 모두 못 한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub firmware_caps: Option<FirmwareCaps>,
    /// 이 노드의 QEMU CPU 카탈로그(계획 63: 해시와 QEMU·가속기·호스트 CPU). 노드가 시작할 때와 QEMU가 바뀔 때 쓴다.
    /// 없으면(옛 노드·위트니스) `host`·`max`만 켤 수 있다. 옛 노드는 이 필드를 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub cpu: Option<NodeCpu>,
    /// 이 노드의 CPU·메모리 NUMA 토폴로지(계획 64: 소켓·코어·스레드·NUMA 노드·hugepages·거리·L3). 노드가 시작할
    /// 때와 검사 루프가 바뀔 때만 쓴다. 없으면(옛 노드·macOS·위트니스) 게스트 vNUMA만 된다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub topology: Option<NodeTopology>,
    /// 이 노드의 SDN(OVN) chassis·중앙 상태(계획 65). 노드의 SDN 에이전트가 바뀔 때만, 모든 노드가 `sdn`을 알릴 때만
    /// 쓴다. 없으면(SDN 설정 전·옛 노드·macOS·위트니스) chassis가 아니다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub sdn: Option<NodeSdn>,
    /// 이 노드의 OVN 인증서(계획 173): 지금 것과 갈 때의 다음 것. SDN이 있고 모든 노드가 `ovn-pins`를 알릴 때만 쓴다. OVN 판을
    /// 잠깐 읽지 못해도 지워지지 않게 `sdn`과 따로 둔다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub ovn_pins: Vec<crate::sdn::pin::OvnPin>,
    /// 이 노드가 단순 NIC의 tap에 tc 속도 제한(`clsact`·police, 계획 67 §8.2)을 걸 수 있다. 검사 루프가 쓴다. 거짓이면
    /// 쓰지 않는다(옛 노드·macOS·위트니스). 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub qos: bool,
    /// 이 노드가 virtio NIC에 vhost-net을 쓴다(계획 139-1): 가속이 KVM이고 시작할 때 `/dev/vhost-net`을 열어 보았다. 거짓이면
    /// QEMU가 패킷을 나른다(TCG·장치 없음·옛 노드·macOS·위트니스). 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub vhost_net: bool,
    /// 이 노드가 쓸 수 있는 백업 저장소마다 닿는지(계획 68 §6 — 60초마다 `store.json` 읽기). 비면 쓰지 않는다(옛 노드·
    /// 저장소 없음). 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub backup_stores: Vec<crate::backup_store::NodeStoreState>,
    /// 파일 복원 도우미(계획 69 §8.4): 이미지가 있고 검사를 지난 노드만 알린다(세션 수가 바뀔 때만 쓴다). 없으면 이
    /// 노드에서 세션을 열지 않는다(옛 노드·이미지 없음·위트니스). 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub file_restore: Option<crate::file_restore::FileRestoreNode>,
    /// 이 노드의 하드웨어 요약(계획 82 §7.2 — 부품별 건강 단계, 값은 없음). 노드의 하드웨어 수집기가 바뀔 때만, 모든 노드가
    /// `hardware-health`를 알릴 때만 쓴다. 없으면(옛 노드·macOS·위트니스·아직 읽지 않음) 모른다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub hardware: Option<crate::hardware::HardwareStatus>,
    /// 흐름 수집기 상태(계획 89-3). 관측 NIC가 있는 노드의 수집기가 1분에 한 번 바뀔 때만, 모든 노드가 `flow-observe`를
    /// 알릴 때만 쓴다. 없으면(관측 없음·옛 노드·macOS·위트니스) 수집하지 않는다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub flows: Option<crate::flow::NodeFlows>,
    /// 전력 요약(계획 93-1 — 원천·값 있는 원천·유휴 W·WoL 포트, W 값은 없음). 노드가 바뀔 때만, 모든 노드가 `power-metrics`를
    /// 알릴 때만 쓴다. 없으면(옛 노드·macOS·위트니스·아직 읽지 않음) 모른다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub power: Option<crate::power::NodePowerInfo>,
    /// 찾은 GPU(계획 94 §4.2 — PCI·IOMMU·vfio·NVIDIA·MIG·SR-IOV). 노드가 바뀔 때만, 모든 노드가 `gpu`를 알릴 때만 쓴다.
    /// GPU가 없으면(옛 노드·macOS·위트니스·GPU 없음) None이고 빈 목록이 아니다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub gpus: Option<crate::gpu::NodeGpus>,
    /// 이 노드가 가진 게스트 도구 ISO(계획 96 §4.1). 없으면 쓰지 않는다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub guest_tools: Option<crate::guest_tools::NodeGuestTools>,
    /// 이 노드가 켜는 VM QEMU의 격리(계획 98): seccomp, 내리는 사용자. 없으면 쓰지 않는다(옛 노드·macOS·위트니스).
    /// 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub qemu_isolation: Option<QemuIsolation>,
    /// 디스크 암호화 키(계획 103): 이 노드 메모리에 있는 KEK. 키 공급자가 있을 때만 쓴다. 없으면(옛 노드·공급자 없음) 모른다.
    /// 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub crypto: Option<NodeCrypto>,
    /// 잠금 모드에 맞춘 결과(계획 104 §2.3). 설정이 `off`이고 비상 해제·오류가 없으면 없다(macOS도). 바뀔 때만 쓴다. 옛 노드는
    /// 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub lockdown: Option<crate::lockdown::NodeLockdown>,
    /// 보안 기준 점검이 보는 노드 사실(계획 104 §3). Linux 노드의 검사 루프가 5분마다 읽어 바뀔 때만 쓴다. 없으면(옛 노드·
    /// macOS·위트니스·아직 읽지 않음) 모른다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub security: Option<NodeSecurity>,
    /// TPM quote(계획 105 §3.1): 리더가 쓴 최신 challenge에 답한 것. 노드가 새 nonce일 때만 쓴다. 없으면(TPM 없음·옛 노드·
    /// macOS·위트니스·아직 challenge 없음) 답이 없다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub attestation: Option<crate::host_trust::NodeAttestation>,
    /// 이번 부팅의 id(계획 205). 노드가 등록할 때 쓴다. 옛 노드·macOS는 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub boot_id: Option<String>,
    /// 실행 파일 감시(계획 170). RPM 노드의 검사 루프가 바뀔 때만 쓴다. 없으면(옛 노드·macOS·위트니스) 모른다. 옛 노드는
    /// 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub exec_watch: Option<crate::host_trust::NodeExecWatch>,
    /// 도는 데몬이 쓰는 클러스터 CA와 교체의 진행(계획 171 §6). `CertKeeper`가 바뀔 때만 쓴다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ca: Option<crate::ca::NodeCa>,
    /// 기밀 컴퓨팅 능력(계획 106 §3 — SEV-SNP·TDX마다 상태·까닭·자리·펌웨어). x86_64 Linux KVM 노드가 시작할 때와 검사 루프가
    /// 바뀌었다고 볼 때만 쓴다. 없으면(aarch64·macOS·위트니스·옛 노드) 기밀 VM을 켜지 못한다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub confidential: Option<crate::cvm::NodeConfidential>,
    /// 시스템 컨테이너를 켤 수 있는지(계획 175). 없으면(macOS·위트니스·옛 노드) 켜지 못한다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub containers: Option<crate::container::NodeContainers>,
    /// 공유 폴더가 있는 VM을 켤 수 있는지(계획 194). 없으면(macOS·위트니스·옛 노드) 켜지 못한다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub shares: Option<crate::share::NodeShares>,
    /// FT VM을 돌릴 수 있는지(계획 177). 없으면(macOS·위트니스·옛 노드) 돌리지 못한다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ft: Option<crate::ft::NodeFt>,
    /// 내장 DHCP(계획 107 §5.3): 답하는 tap 수와 소켓을 열지 못한 tap의 까닭. Linux 노드의 DHCP 에이전트가 바뀔 때만
    /// 쓴다. 없으면(macOS·위트니스·옛 노드·아직 돌지 않음) 쓰지 않는다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub dhcp: Option<DhcpStatus>,
    /// 이 노드의 HA 프로필(계획 117 §c): 실제 프로필, 링크 수로 고른 기본값인지, wdmd 시간. 노드가 등록할 때 쓴다(펜싱이
    /// 꺼졌으면·위트니스·옛 노드는 없음). 장애 미리보기가 프로필을 바꿔 셀 때 쓴다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ha_profile: Option<NodeHaProfile>,
    /// 리더가 본 이 노드의 최근 리스 끊김 시각(유닉스 초, 오래된 것부터, 플랩 창 안의 것만 — 계획 117 §b). 리더가 쓰고 노드
    /// 등록은 지키며 이어 간다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub lease_losses: Vec<u64>,
    /// 불안정 표시(계획 117 §b): 플랩 창 안의 리스 끊김이 문턱 이상이다. 리더가 쓰고 지운다(경보 `node_unstable`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub unstable: Option<NodeUnstable>,
    /// 이 노드의 orbivisord가 시작한 시각(유닉스 ms, 계획 118). 노드가 등록할 때 쓴다. 클러스터 업그레이드가 노드가 다시
    /// 켜졌는지를 이것으로 안다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub started_at: Option<u64>,
    /// 이 노드의 데이터 형식 번호(`{data_dir}/data-format`, 계획 118). 노드가 등록할 때 쓴다. 클러스터 업그레이드 점검이 보인다
    /// (번호가 오른 노드는 앞 판으로 되돌릴 수 없다). 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub data_format: Option<u32>,
    /// 감사 로그 해시 사슬의 닻(계획 127-1): 이 노드가 1분마다(바뀌었을 때만) 사슬 머리와 지난 확인 결과를 쓴다. 모든 노드가
    /// `audit-chain`을 알릴 때만 쓴다. 없으면(옛 노드·감사 로그 꺼짐·위트니스) 닻이 없다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub audit: Option<crate::audit_chain::AuditAnchor>,
    /// 구성 요소 판(계획 143-5): `qemu`·`kernel`·`ovs`·`ovn`·`swtpm`·`redb`·`orbivisord` → 판. 노드가 켤 때와 하루 한 번 다시
    /// 재어 바뀔 때만 쓴다. 없는 도구는 키가 없다. 권고 파일 대조가 본다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub components: BTreeMap<String, String>,
    /// 노드 간 암호화(계획 182): 마친 단계, 키를 등록한 상대, 켤 수 없는 까닭. 터널 주소가 있는 노드가 바뀔 때만, 모든 노드가
    /// `wire-encryption`을 알릴 때만 쓴다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub wire: Option<crate::wire::NodeWire>,
    /// 이 노드가 맡은 포트 미러링(계획 183): 복사하는 NIC 수와 하지 못하는 까닭. 바뀔 때만, 모든 노드가 `port-mirror`를 알릴
    /// 때만 쓴다. 옛 노드는 무시한다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub mirrors: Vec<crate::port_mirror::NodeMirror>,
    /// 이 노드가 게이트웨이인 라우터의 BGP 세션(계획 184). 바뀔 때만 쓴다. BGP 라우터는 모든 노드가 `router-bgp`를 알릴 때만
    /// 있으므로 옛 노드는 보지 않는다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub bgp: Vec<crate::router::bgp::NodeBgp>,
    /// 이 노드의 EVPN 세션(계획 185). evpn 영역이 있을 때만, 바뀔 때만 쓴다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub evpn: Option<crate::evpn::NodeEvpn>,
    /// 꽂힌 USB 장치(계획 187, 허브 빼고 포트 순서). 바뀔 때만 쓴다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub usb: Vec<crate::usb::UsbDevice>,
}

/// 불안정 표시(`NodeStatus.unstable`, 계획 117 §b)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeUnstable {
    /// 문턱을 넘은 때(유닉스 초)
    pub since: u64,
    /// 지금 창 안의 리스 끊김 수
    pub losses: u32,
}

/// `[ha] profile`: 리스와 watchdog 시간의 묶음(계획 51 §8.1)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum HaProfile {
    /// 리스 10초·watchdog 10초(복구 약 22초). 링크가 둘 이상이면 기본값(계획 117)
    Fast,
    /// 리스 30초·watchdog 30초(복구 약 62초). 링크가 하나뿐이면 기본값(계획 117)
    Safe,
}

impl HaProfile {
    /// (`fence_after_secs`, `watchdog_timeout_secs`)
    pub fn times(self) -> (u64, u64) {
        match self {
            Self::Fast => (10, 10),
            Self::Safe => (30, 30),
        }
    }

    /// `[ha] profile`을 적지 않은 노드의 프로필(계획 117 §c): 클러스터 링크가 둘 이상이면 `fast`, 하나면 `safe`. 짧은 리스는
    /// 링크가 이중일 때만 맞다 — 링크가 하나면 스위치 재시작(흔히 15~30초)만으로 멀쩡한 노드가 펜싱된다.
    pub fn default_for_links(links: usize) -> Self {
        if links >= 2 { Self::Fast } else { Self::Safe }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Safe => "safe",
        }
    }
}

/// wdmd(sanlock의 watchdog 데몬)의 시간(`wdmd_status`, 계획 109)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WdmdTimes {
    /// wdmd가 클라이언트 기한을 보고 장치를 쓰다듬는 간격(초)
    pub test_interval_secs: u64,
    /// wdmd가 장치에 정한 제한 시간(초) — 쓰다듬기가 멈춘 뒤 이만큼 지나면 노드가 재시작된다.
    pub fire_timeout_secs: u64,
}

impl WdmdTimes {
    /// 클라이언트 기한(쓰다듬을 때마다 지금 + 이 값): 요청한 watchdog 시간과 wdmd 검사 간격 둘의 두 배 중 긴 것.
    /// wdmd는 검사할 때 기한이 이미 지났으면 실패로 보므로 검사 간격보다 넉넉해야 1초 쓰다듬기 사이에 잘못 끊기지 않는다.
    pub fn expire_secs(&self, requested: u64) -> u64 {
        requested.max(self.test_interval_secs.saturating_mul(2))
    }

    /// 쓰다듬기를 멈춘 뒤 노드가 재시작될 때까지의 상한(초): 기한 + `fire_timeout`
    pub fn reset_within_secs(&self, requested: u64) -> u64 {
        self.expire_secs(requested)
            .saturating_add(self.fire_timeout_secs)
    }
}

/// 리더가 옮기기 전에 더 기다리는 여유(초)
pub const RECOVER_MARGIN_SECS: u64 = 2;

/// 노드가 알리는 HA 프로필(`NodeStatus.ha_profile`, 계획 117 §c)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeHaProfile {
    /// 실제 프로필(`[ha] profile`, 적지 않았으면 링크 수로 고른 것)
    pub profile: HaProfile,
    /// `[ha] profile`을 적지 않아 링크 수로 골랐다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub default: bool,
    /// `fence_after_secs`·`watchdog_timeout_secs`를 따로 적어 프로필 값을 이겼다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub overridden: bool,
    /// watchdog를 wdmd로 쓰면 그 시간
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub wdmd: Option<WdmdTimes>,
}

impl NodeHa {
    /// 펜싱 방식·시간에서 노드 기록을 만든다: `recover_after_secs` = `fence_after` + watchdog가 노드를 재시작할 때까지(watchdog
    /// 펜싱만 — wdmd면 기한 + 장치 제한 시간) + [`RECOVER_MARGIN_SECS`]. 노드 등록(orbivisord)과 장애 미리보기가 같은 셈을 쓴다.
    pub fn from_times(
        fencing: Fencing,
        fence_after_secs: u64,
        watchdog_timeout_secs: u64,
        wdmd: Option<WdmdTimes>,
    ) -> Self {
        let watchdog = match fencing {
            Fencing::Watchdog => wdmd.map_or(watchdog_timeout_secs, |t| {
                t.reset_within_secs(watchdog_timeout_secs)
            }),
            Fencing::Process => 0,
        };
        NodeHa {
            fencing,
            recover_after_secs: fence_after_secs
                .saturating_add(watchdog)
                .saturating_add(RECOVER_MARGIN_SECS),
            fence_after_secs: Some(fence_after_secs),
        }
    }
}

/// 노드 내장 DHCP의 상태(`NodeStatus.dhcp`, 계획 107 §5.3)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct DhcpStatus {
    /// 답하고 있는 tap 수
    pub serving: u32,
    /// 소켓을 열지 못한 tap마다 `<tap>: <까닭>`. 없으면 쓰지 않는다.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub errors: Vec<String>,
}

/// 노드의 보안 사실(계획 104 §3). 칸마다 읽지 못하면 None(모름 — 점검은 `unknown`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct NodeSecurity {
    /// SELinux(`/sys/fs/selinux/enforce`). 커널에 SELinux가 없으면 `disabled`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub selinux: Option<SelinuxMode>,
    /// AppArmor가 켜졌다(`/sys/module/apparmor/parameters/enabled`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub apparmor: Option<bool>,
    /// 펌웨어 Secure Boot로 부팅했다(EFI 변수 `SecureBoot`). EFI로 부팅하지 않았으면 거짓.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub secure_boot: Option<bool>,
    /// sshd가 root 로그인을 받는다(`sshd -T`의 `permitrootlogin`이 `no`가 아님). sshd가 설치되지 않았으면 거짓.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub ssh_root_login: Option<bool>,
    /// sshd가 비밀번호 로그인을 받는다(`sshd -T`의 `passwordauthentication yes`). sshd가 설치되지 않았으면 거짓.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub ssh_password_auth: Option<bool>,
    /// 커널이 막지 못한다고 알리는 CPU 취약점(`/sys/devices/system/cpu/vulnerabilities/*`가 `Vulnerable`로 시작, 이름 순)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub cpu_vulnerable: Option<Vec<String>>,
    /// 시계가 NTP로 맞춰졌다(`timedatectl show -p NTPSynchronized`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub time_synced: Option<bool>,
    /// 호스트 방화벽이 돈다(`firewalld`나 `nftables` 유닛이 active).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub host_firewall: Option<bool>,
    /// TPM(계획 105 §2, `/sys/class/tpm/tpm0`). 뿌리를 못 읽으면 None.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub tpm: Option<TpmInfo>,
    /// 측정 부팅 이벤트 로그가 있다(`/sys/kernel/security/tpm0/binary_bios_measurements`가 비지 않음).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub measured_boot: Option<bool>,
    /// IMA 모드(`/sys/kernel/security/ima`·`/proc/cmdline`의 `ima_appraise`)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub ima: Option<ImaMode>,
    /// 커널 lockdown(`/sys/kernel/security/lockdown`의 `[..]`)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub kernel_lockdown: Option<KernelLockdown>,
    /// 커널 모듈 서명을 강제한다(`/sys/module/module/parameters/sig_enforce`가 `Y`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub module_sig_enforce: Option<bool>,
    /// 노드가 TPM으로 quote를 만들 수 있다(AK가 있음 — 계획 105 §3.2). TPM이나 tpm2-tools가 없으면 거짓.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub attest_ready: Option<bool>,
    /// VM 메모리가 평문으로 디스크에 남을 수 있는 스왑이 있다(`/proc/swaps` — dm-crypt도 zram도 아님, 계획 188 §6). 스왑이 없으면
    /// 거짓, 스왑 파일처럼 어느 디스크인지 모르면 None.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub swap_plaintext: Option<bool>,
}

/// 노드의 TPM(계획 105 §2)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TpmInfo {
    /// `/sys/class/tpm/tpm0`가 있다.
    pub present: bool,
    /// `tpm_version_major`로 본 판(`2.0`·`1.2`). 모르면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub version: Option<String>,
}

/// 노드의 IMA 모드(계획 105 §2)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ImaMode {
    /// 측정하지 않는다.
    Off,
    /// 측정만 한다(평가 없음).
    Measure,
    /// 평가하되 어긋남을 기록만 한다(`ima_appraise=log|fix`).
    AppraiseLog,
    /// 평가가 어긋나면 막는다(`ima_appraise=enforce`).
    AppraiseEnforce,
}

/// 커널 lockdown(계획 105 §2)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum KernelLockdown {
    None,
    Integrity,
    Confidentiality,
}

/// 노드의 SELinux 모드
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SelinuxMode {
    Enforcing,
    Permissive,
    Disabled,
}

/// 노드의 디스크 암호화 키 상태(계획 103)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct NodeCrypto {
    /// 이 노드가 가진 KEK id(이름 순). 이 KEK로 감싼 DEK의 볼륨·VM을 이 노드가 열 수 있다.
    #[cfg_attr(feature = "openapi", schema(default))]
    pub ready_keks: Vec<String>,
    /// 지금 KEK를 아직 갖지 못한 공급자와 까닭(계획 103-4 — KMS에 닿지 않음·어느 노드에도 없음). 경보
    /// `key_provider_unreachable`이 본다. 비면 쓰지 않는다.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub provider_errors: Vec<KeyProviderError>,
    /// 파일을 이 노드의 TPM으로 봉인한 KEK id(계획 172). 나머지 builtin KEK의 파일은 평문이다.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub tpm_keks: Vec<String>,
}

/// 노드가 키를 받지 못한 공급자
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KeyProviderError {
    /// 공급자 이름
    pub provider: String,
    pub error: String,
}

/// VM QEMU의 격리(계획 98). 노드가 시작할 때 정하고 그 뒤에 켜는 VM에 건다(이미 돌던 VM은 다시 켤 때 바뀐다).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct QemuIsolation {
    /// seccomp(`-sandbox`, 계획 98-1)
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub seccomp: bool,
    /// QEMU가 디스크·tap을 연 뒤 내리는 사용자(계획 98-5). 없으면 root로 돈다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub user: Option<String>,
    /// 설정한 사용자로 내릴 수 없어 이 노드에서 VM을 켜지 않는 까닭(`qemu_user_unavailable`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub error: Option<String>,
    /// VM QEMU를 SELinux MCS로 가른다(`svirt_t`, VM마다 범주 — 계획 98-6)
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub mcs: bool,
    /// SELinux가 켜졌지만 가르지 못하는 까닭(정책 모듈이 없음 등 — VM은 가르지 않고 돈다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub mcs_error: Option<String>,
    /// SMT 형제 코어 가르기(계획 99 §2 — VM마다 core scheduling 쿠키). 없으면 옛 노드다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub core_scheduling: Option<CoreScheduling>,
    /// VM 메모리를 KSM으로 합치게 둔다(계획 99 §3, `[hypervisor] ksm`). 거짓이면 `mem-merge=off`.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub ksm: bool,
    /// 새로 켜는 VM에 빈 메모리 돌려주기 장치를 단다(계획 99 §4, `[hypervisor] free_page_reporting`).
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub free_page_reporting: bool,
}

impl QemuIsolation {
    /// 강화 노드(계획 104 §5): seccomp를 켜고 QEMU를 내린 사용자로 돌리며(오류 없음), SELinux MCS 오류가 없고 SMT 형제
    /// 코어를 가른다(`on`·`no_smt`). 강화 VM은 이 노드에만 놓는다.
    pub fn hardened(&self) -> bool {
        self.seccomp
            && self.user.is_some()
            && self.error.is_none()
            && self.mcs_error.is_none()
            && matches!(
                self.core_scheduling,
                Some(CoreScheduling::On | CoreScheduling::NoSmt)
            )
    }
}

/// 노드의 core scheduling 상태(계획 99 §2)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum CoreScheduling {
    /// VM마다 다른 쿠키 — SMT 형제 코어에서 다른 VM(과 노드 프로세스)이 함께 돌지 않는다.
    On,
    /// SMT가 없거나 꺼진 노드 — 가를 형제 코어가 없다.
    NoSmt,
    /// 커널이 core scheduling을 못 한다(5.14 전이거나 `CONFIG_SCHED_CORE` 없음) — 가르지 않고 돈다.
    Unsupported,
    /// `[hypervisor] core_scheduling = false`
    Off,
}

/// 노드의 펌웨어 능력(계획 59). 스케줄러가 TPM·Secure Boot VM을 놓을 노드를 거른다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FirmwareCaps {
    /// TPM 2.0: `swtpm`·`swtpm_setup`이 있고 swtpm이 TPM 2.0을 하며 QEMU에 `emulator` TPM 백엔드가 있다.
    #[serde(default)]
    pub tpm: bool,
    /// Secure Boot: `secure-boot`·`enrolled-keys` 펌웨어를 찾았다(firmware descriptor나 설정).
    #[serde(default)]
    pub secure_boot: bool,
}

/// 노드의 핫플러그 능력. 디스크·NIC(루트 포트)는 `hotplug` 기능이 있는 모든 노드가 하므로 적지 않는다.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeHotplug {
    /// vCPU 핫플러그(x86_64만)
    #[serde(default)]
    pub cpu: bool,
    /// virtio-mem 메모리 핫플러그(QEMU에 `virtio-mem-pci`가 있음)
    #[serde(default)]
    pub memory: bool,
    /// virtio-mem 장치가 꽂을 때 메모리를 미리 잡는다(`virtio-mem-pci`의 `prealloc`, QEMU 7.1+, 계획 64 리뷰 2). 없으면
    /// hugepages VM은 메모리 핫플러그 없이 켠다(꽂은 hugepage가 모자라면 게스트가 SIGBUS로 죽는다). 거짓이면 쓰지
    /// 않는다(옛 노드와 같은 JSON).
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub memory_prealloc: bool,
}

/// 이웃 노드의 전원 읽기 결과(설계 §8.1). `error`가 있으면 모든 방법이 실패한 것이다(`fence_unreachable`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FenceCheck {
    /// 읽은 시각(유닉스 초)
    pub at: u64,
    /// 읽은 이웃 노드의 이름
    pub by: String,
    /// 모든 방법이 전원을 읽지 못한 이유(방법마다 `"<종류>: <이유>"`를 `; `로). 하나라도 읽었으면 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
}

/// 호스트 종료 때 노드가 남긴 표시(설계 §8 노드 정상 종료 정책)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeShutdown {
    pub action: ShutdownAction,
    /// 정책(`migrate`)이 노드를 유지보수로 바꿨다. 다시 등록할 때 유지보수를 끈다.
    #[serde(default)]
    pub maintenance: bool,
    /// 표시를 남긴 시각(유닉스 초)
    pub at: u64,
}

/// 호스트 종료 때 노드가 한 일
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum ShutdownAction {
    /// HA VM을 끄고 이 노드에 묶어 둔다. 리더가 옮기지 않는다.
    Freeze,
    /// HA VM을 끄고 리더가 다른 노드에서 켜게 둔다.
    Failover,
    /// 비우기로 VM을 옮긴 뒤 남은 HA VM은 `failover`처럼 끈다.
    Migrate,
}

impl NodeStatus {
    /// 이웃이 이 노드의 펜싱 방법으로 전원을 읽지 못했다(리더가 이 노드를 끌 수 없을 수 있다).
    pub fn fence_unreachable(&self) -> bool {
        self.fence_check.as_ref().is_some_and(|c| c.error.is_some())
    }

    /// 얼린 노드: `freeze` 표시를 남기고 오프라인이다. 리더가 HA VM을 옮기지 않는다.
    pub fn frozen(&self) -> bool {
        !self.online
            && self
                .shutdown
                .is_some_and(|s| s.action == ShutdownAction::Freeze)
    }

    /// 이 노드가 `failing`으로 보고한 HA 검사의 이름
    pub fn failing_checks(&self) -> Vec<&str> {
        self.checks
            .iter()
            .filter(|c| c.state == CheckState::Failing)
            .map(|c| c.name.as_str())
            .collect()
    }
}

/// 노드 인터페이스 목록의 상한
pub const MAX_NODE_INTERFACES: usize = 64;

/// 노드의 네트워크 인터페이스 하나(`ip -d addr`와 sysfs)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeInterface {
    pub name: String,
    pub kind: InterfaceKind,
    /// operstate(`up`, `down`, `unknown`, `lowerlayerdown` …)
    pub state: String,
    /// 링크가 있는지(sysfs `carrier`). 읽지 못했으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub carrier: Option<bool>,
    /// 링크 속도(Mbps). 모르면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub speed_mbps: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub mac: Option<String>,
    /// 이 인터페이스를 묶은 본딩·브리지
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub master: Option<String>,
    /// IP 주소(CIDR, 예: `10.0.0.5/24`)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub addresses: Vec<String>,
    /// 본딩이면 그 포트 상태
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub bond: Option<BondStatus>,
    /// MTU(계획 75). 모르면(옛 노드) 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub mtu: Option<u32>,
    /// VLAN·macvlan의 아래 장치(`ip -j -d`의 `link`, 계획 75). 없으면(옛 노드·아래 장치 없음) 쓰지 않는다 — 물리
    /// 관계는 VLAN 이름 규칙(`eno1.100`)으로 추정한다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub parent: Option<String>,
    /// VLAN 인터페이스의 VLAN id(계획 75)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub vlan_id: Option<u16>,
    /// 이 포트 건너편 스위치(lldpd가 있을 때 `lldpcli`로 읽음, 계획 75). 없으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub lldp: Option<LldpNeighbor>,
    /// 관리자가 올렸는지(`ip -j`의 `flags`에 `UP`, 계획 75 리뷰 1). 모르면(옛 노드) 없다. 업링크가 없는 내부 브리지의
    /// carrier 없음과 `ip link set … down`을 가른다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub admin_up: Option<bool>,
}

/// LLDP 이웃(스위치) 하나(`lldpcli -f json show neighbors`, 계획 75). 모르는 칸은 없다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct LldpNeighbor {
    /// 스위치 이름(sysName)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub chassis_name: Option<String>,
    /// 섀시 id(보통 MAC)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub chassis_id: Option<String>,
    /// 스위치 포트 id(예: `Gi1/0/12`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub port_id: Option<String>,
    /// 스위치 포트 설명
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub port_descr: Option<String>,
    /// 스위치 관리 주소
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub mgmt_ip: Option<String>,
}

/// 인터페이스 종류(`ip -d`의 `info_kind`, 없으면 이더넷)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum InterfaceKind {
    Ethernet,
    Bond,
    Bridge,
    Vlan,
    Dummy,
    Veth,
    /// 그 밖의 종류. 이 빌드가 모르는 값(뒤 버전이 더한 종류)도 이것으로 읽는다.
    #[serde(other)]
    Other,
}

/// 본딩과 그 포트의 상태
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BondStatus {
    /// 본딩 모드(`active-backup`, `802.3ad` …)
    pub mode: String,
    pub state: BondState,
    pub ports: Vec<BondPort>,
}

/// 본딩 전체: 모든 포트가 `up`이면 `up`, 일부만이면 `degraded`(통과지만 경고), 하나도 없으면 `down`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum BondState {
    Up,
    Degraded,
    Down,
    /// 이 빌드가 모르는 값(뒤 버전이 더한 상태). 저하도 정상도 아닌 "모름"으로 본다.
    #[serde(other)]
    Unknown,
}

/// 본딩 포트 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BondPort {
    pub name: String,
    pub state: PortState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub speed_mbps: Option<u32>,
    /// 802.3ad의 aggregator id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub aggregator: Option<u32>,
}

/// 본딩 포트의 상태
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum PortState {
    Up,
    /// 링크가 없음(carrier 0, MII down, operstate down)
    Down,
    /// 802.3ad에서 활성 aggregator가 아닌 것에 묶였거나 상대(LACP partner)가 없음
    LacpMismatch,
    /// 올라온 포트 가운데 가장 빠른 것보다 느림
    SpeedMismatch,
    /// 이 본딩에서 본 적 있는 구성 포트가 노드에서 사라짐(PCIe 장애·드라이버 unbind·핫플러그 제거, 계획 75 리뷰 1).
    /// 옛 노드는 `unknown`으로 읽는다.
    Missing,
    /// 이 빌드가 모르는 값(뒤 버전이 더한 상태). 이상도 정상도 아닌 "모름"으로 본다.
    #[serde(other)]
    Unknown,
}

/// 이 빌드가 아는 기능. 노드가 [`NodeStatus::features`]에 적는다.
pub const FEATURES: &[&str] = &[
    "node-drain",
    "incremental-backup",
    "incremental-replication",
    "storage-migration",
    "metrics",
    "node-roles",
    "shared-sessions",
    "vip",
    "lease-liveness",
    "voter-limit",
    "observer",
    "multi-link",
    HA_PLACEMENT,
    FAST_HA,
    HA_CHECKS,
    PLACEMENT,
    HOTPLUG,
    NODE_REPLICATION,
    CEPH_SETUP,
    INSTALL_MEDIA,
    TEMPLATES,
    VTPM,
    GUEST_AGENT,
    METRICS_HISTORY,
    NOTIFICATIONS,
    FOLDERS,
    TWO_FACTOR,
    CPU_MODELS,
    NUMA,
    SDN,
    SDN_ROUTING,
    SDN_SERVICES,
    BACKUP_STORE,
    FILE_RESTORE,
    VM_CHECK,
    VMWARE_MIGRATE,
    VM_EXPORT,
    DECLARATIVE,
    CONFIG_HISTORY,
    ACME,
    ORBIVISOR_LAYOUT,
    OPERATOR_DASHBOARD,
    LINK_ALERTS,
    RESTORE_REMAP,
    DR_PLANS,
    CHUNKED_UPLOADS,
    BACKUP_LOCKS,
    STORE_RECOVER,
    BACKUP_SUSPICION,
    VM_METRICS_LIST,
    ALERT_SAFETY,
    OVN_CA,
    CAPACITY_FORECAST,
    FOLDER_WORKSPACES,
    RULE_BUILDER,
    HARDWARE_HEALTH,
    AI_ASSISTANT,
    METERING,
    OVERCOMMIT,
    DISK_IDS,
    DISK_ATTACH,
    VOLUME_SNAPSHOTS,
    K8S_INTEGRATION,
    SG_REMOTE_GROUP,
    SG_AUDIT,
    FLOW_OBSERVE,
    FLOW_SUGGESTIONS,
    GUEST_OS,
    FLEET_VIEW,
    FLEET_MIGRATE,
    AI_CREATE_DRAFT,
    ISCSI_CHAP,
    LVM_SHARED_QCOW2,
    LVM_SHARED_IDENTITY,
    SDN_BUILTIN,
    POWER_METRICS,
    DPM,
    USAGE_ENERGY,
    GPU,
    DEPLOY_GPUS,
    GPU_DEFAULT_POLICY,
    GUEST_TOOLS,
    POOL_IMPORT_FILES,
    FOLDER_HOSTS,
    SPACES_ONLY,
    METRICS_STREAM,
    FREE_PAGE_REPORTING,
    DISK_ENCRYPTION,
    LOCKDOWN,
    HARDENED_VM,
    HOST_TRUST,
    CONFIDENTIAL_VM,
    NETWORK_ZONES,
    KERNEL_IPAM,
    RECOVERY_CHECK,
    ALERT_SILENCE,
    BACKUP_API,
    IMAGE_LIBRARY,
    HA_FLAP,
    CLUSTER_UPGRADE,
    LICENSE_KEYS,
    DISK_MOVE,
    SHARED_DISKS,
    API_TOKEN_POLICY,
    PDU_POWER,
    VM_BATCH,
    AI_OPENAI_COMPATIBLE,
    AI_MCP_SERVER,
    AI_MCP_CLIENT,
    LIVE_NIC_IP,
    NIC_MULTIQUEUE,
    CEPH_LIFECYCLE,
    CEPH_MAINTENANCE,
    CEPH_POOL_POLICY,
    VOLUME_WIPE,
    AUDIT_CHAIN,
    LOGIN_POLICY,
    HA_LIVE_ENABLE,
    CEPH_POOL_CHANGE,
    CEPH_CRUSH_TOPOLOGY,
    CEPH_KEY_ROTATION,
    ROUTER_POLICIES,
    NODE_LOGS,
    VM_SERIAL_LOG,
    AI_LOG_TOOLS,
    NIC_ALLOWED_ADDRESSES,
    SINGLE_VOTER,
    GUEST_AGENT_UPDATE,
    GUEST_TOOLS_RERUN,
    MIGRATE_MACHINE_PIN,
    SECURITY_ADVISORIES,
    STATE_BACKUP,
    RESTORE_RUNNING_ON,
    ENCRYPTED_DISK_MOVE,
    HOST_RESERVE,
    GUEST_TOOLS_INJECT,
    AUDIT_HARDENING,
    UPDATE_BUNDLES,
    PDU_FENCE,
    CLONE_SNAPSHOT,
    LB_AUTOSCALE,
    GUEST_WATCH_APP,
    USER_PREFS,
    CLONE_MANY,
    TPM_IDENTITY,
    EXEC_WATCH,
    CA_LOCK,
    SEALED_SECRETS,
    CLUSTER_RENAME,
    OVN_PINS,
    CONTAINERS,
    CONTAINER_VM,
    VM_FT,
    UPGRADE_ROLLBACK,
    OS_PATCHING,
    ROLE_MENUS,
    SAN_CONNECT,
    LB_METRICS,
    LB_PROXY,
    LB_TLS,
    WIRE_ENCRYPTION,
    PORT_MIRROR,
    SDN_FAILOVER,
    ROUTER_BGP,
    EVPN_ZONE,
    USB_REDIRECT,
    MEMORY_RECLAIM,
    FC_SAN,
    VOLUME_RECLAIM,
    STORAGE_BALANCE,
    SAML_SCIM,
    CEPH_FS,
    SHARED_FOLDERS,
    CEPH_S3,
    S3_BUCKETS,
    DR_REPLICATION,
    RECOVERY_PROOF,
    RANSOMWARE_GUARD,
    AI_REMEDIATION,
    TRUST_PLACEMENT,
    SNAPSHOT_TIME,
];

/// VM 사용 목록(계획 80): 노드 사이 지표 읽기의 범위 `vms`(VM 여럿을 한 번에). 옛 노드는 그 범위를 풀지 못하므로
/// `GET /metrics/vms`는 이 기능을 알리는 노드에만 묻고, 나머지 노드는 `unsupported`(그 노드의 VM은 `unsupported`)로 둔다.
/// 웹은 접속한 노드가 알릴 때만 끝점을 쓴다.
pub const VM_METRICS_LIST: &str = "vm-metrics-list";

/// 용량 예측·HA 시뮬레이션(계획 81): 노드 사이 기록 읽기의 범위 `demand`, `GET /forecast`·`POST /simulate`·
/// `GET /ha/readiness`, 경보 조건 `ha_capacity_insufficient`·`capacity_runway`와 대상 종류 `cluster`. 옛 노드는 `demand`를
/// 풀지 못하므로 그 노드에는 묻지 않고(`unsupported`), 끝점은 온라인 노드가 모두 알릴 때만 받는다. 옛 노드는 새 조건을
/// 풀지 못하므로 규칙도 모든 노드가 알릴 때만 받고, 리더는 그때 기본 규칙 둘을 한 번 깐다(설정
/// `status.alerts.capacity_defaults_installed`).
pub const CAPACITY_FORECAST: &str = "capacity-forecast";

/// 운영자 대시보드(계획 75): `GET /topology/physical`·`GET /capacity`, `NodeInterface`의 `mtu`·`parent`·`vlan_id`·
/// `lldp`와 `NodeSample.interfaces` 쓰기. 저장하는 것은 새 칸뿐이지만 옛 노드의 상태에는 그 칸이 없어 섞인 판에서는
/// 웹이 지금 홈을 보이고, 끝점은 모든 노드가 알릴 때만 받는다.
pub const OPERATOR_DASHBOARD: &str = "operator-dashboard";

/// 링크 경보(계획 75): 경보 조건 `node_link_down`·`bond_degraded`. 옛 노드는 새 조건을 풀지 못하므로(`AlertCondition`은
/// `deny_unknown_fields`·태그) 모든 노드가 알릴 때만 쓴다.
pub const LINK_ALERTS: &str = "link-alerts";

/// DR 오케스트레이션(계획 76): 종류 `RecoveryPlan`·`DrRun`, `/dr-plans`·`/dr-runs` 경로, 경보 조건 `dr_rpo_exceeded`·
/// `dr_run_failed`, 설정 `dr_max_parallel`. 옛 노드는 새 종류·조건을 풀지 못하므로 모든 노드가 알릴 때만 쓴다(4단계
/// 엔진으로 다 되어 알린다).
pub const DR_PLANS: &str = "dr-plans";

/// 조각 업로드(계획 77-8): `/uploads` 경로(만들기·조각 쓰기·이어 올리기·끝내기). 업로드와 그 가져오기 Task는 요청을 받은
/// 노드의 것이라 클러스터 전체가 아니라 **접속한 노드**가 알리면 웹이 쓴다(아니면 옛 한 번 올리기 `/volumes/import`).
pub const CHUNKED_UPLOADS: &str = "chunked-uploads";

/// 복원 맵(계획 76 §3.3): 복원 요청의 `networks`·`security_groups`·`cloud_init_networks`·`cloud_init_dns`. 옛 노드의 복원
/// Task는 맵을 모르므로 모든 노드가 알릴 때만 받는다.
pub const RESTORE_REMAP: &str = "restore-remap";

/// 백업 잠금(계획 78 §3): 저장소 `immutability`·풀 `backup_lock_days`·백업 `locked_until`·`lock_reason`, 잠금 API. 옛 노드는
/// 새 칸을 풀지 못하고(`deny_unknown_fields`) 잠금을 지키지 않으므로 모든 노드가 알릴 때만 받는다(정책·손 잠금 쓰기는 그
/// 전에 409 `cluster_upgrading`). 2단계(잠금 API·강제)부터 알린다.
pub const BACKUP_LOCKS: &str = "backup-locks";

/// 의심 백업 탐지(계획 78 §5): 백업 `suspicion`, 경보 조건 `backup_suspicious`, 오탐 표시. 옛 노드는 새 칸·조건을 풀지
/// 못하므로 모든 노드가 알릴 때만 저장소 백업 Task가 판정·자동 잠금하고, 규칙·오탐 표시를 받는다(계획 78-4에서 알린다).
pub const BACKUP_SUSPICION: &str = "backup-suspicion";

/// 경보 안전망(계획 79 §2): 대상 없는 경보 규칙(`targets` 0개 — 화면에만), 조건 `node_joined`, 기본 안전 규칙 설치(리더가
/// 한 번 — 설정 `status.alerts.defaults_installed`). 옛 노드는 대상 없는 규칙을 고치지 못하고(검증 1~16) 새 조건을 풀지
/// 못하므로 모든 노드가 알릴 때만 받고 깐다.
pub const ALERT_SAFETY: &str = "alert-safety";

/// 규칙 빌더(계획 82 §3.5): 경보 조건 `all`·`any`·`not`과 항의 덧붙임 칸(`for_secs`·`on`·`within_secs`), `ActiveAlert.matched`,
/// HA 검사의 `when`, 기본 규칙 이름 목록(`status.alerts.defaults`). 옛 노드는 새 조건·칸을 풀지 못하므로 모든 노드가 알릴 때만
/// 받는다(409 `cluster_upgrading`). 82-2(엔진이 트리를 평가함)부터 알린다.
pub const RULE_BUILDER: &str = "rule-builder";

/// 하드웨어 감시(계획 82 §3.5·§7): `NodeStatus.hardware`, `NodeSample.temp_max_c`, 노드 사이 RPC `ReadHardware`와
/// `GET /nodes/{key}/hardware`, 종류 `NodeHardware`(82-5), 하드웨어 경보 조건(82-6). 옛 노드는 새 종류·조건을 풀지 못하므로
/// 모든 노드가 알릴 때만 노드가 상태를 쓰고 API가 설정·규칙을 받는다(409 `cluster_upgrading`).
pub const HARDWARE_HEALTH: &str = "hardware-health";

/// AI 운영 도우미(계획 84 §9): 종류 `AiAssistant`, 권한 `assistant.use`, 변경 출처 `assistant`, `/ai/*` 끝점, VM 이동·동작의
/// `dry_run`, 노드 사이 RPC `AiCall`·`AiStream`. 옛 노드는 새 종류·권한·출처를 풀지 못하므로 끝점은 모든 노드가 알릴 때만
/// 받는다(409 `cluster_upgrading`).
pub const AI_ASSISTANT: &str = "ai-assistant";

/// VM 사용량 계량(계획 87 §8.1): 설정 `metering`, 상태 머신의 할당 사건과 곁 장부(`metering.redb`), VM·볼륨 status 쓰기를
/// 리더 시각으로 싸기(`Command::Attributed`), 노드 사이 RPC `ReadMeteringRange`, 노드 계량기의 사용 칸 명령 `Command::Meter`와
/// 열린 칸 RPC `ReadOpenUsage`(87-3). 옛 노드는 설정의 새 칸·싼 status 쓰기·`Meter`를 풀지 못하므로 모든 노드가 알릴 때만
/// 리더가 계량을 켜고(한 번) status 쓰기를 싸며 노드가 `Meter`를 낸다(켠 뒤 옛 판으로 되돌리기는 지원하지 않음).
pub const METERING: &str = "metering";
/// 오버커밋률(계획 86): 설정 `overcommit`(CPU·메모리 비율, 노드별 덮어쓰기, 메모리 위험 확인)과 그 한도를 지키는 배치.
/// 옛 노드는 설정의 새 칸을 풀지 못하므로(`deny_unknown_fields`) 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const OVERCOMMIT: &str = "overcommit";
/// 디스크 serial·WWN, virtio-scsi 버스(`DiskBus::Scsi`)·디스크 컨트롤러(`VmSpec.scsi_controller`, 계획 88 §7.1). 옛 노드는 VM
/// 스펙의 새 칸을 풀지 못하므로(`deny_unknown_fields`) 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const DISK_IDS: &str = "disk-ids";
/// 볼륨 붙이기·떼기 끝점(`POST`·`DELETE /vms/{key}/disks`), 권한 `vm.disk`, 실행 중 가운데 디스크 떼기(배치의
/// `disk_slots`)와 `DiskSpec.read_only`(계획 88 §7.2). 옛 노드는 배치·스펙의 새 칸과 권한 이름을 모르므로 모든 노드가 알릴 때만
/// 받는다(409 `cluster_upgrading`).
pub const DISK_ATTACH: &str = "disk-attach";
/// 볼륨 스냅샷(Kind `volume-snapshot`·`/volume-snapshots`)과 출처 있는 볼륨 만들기(`POST /volumes {source}`), Task
/// `volume-snapshot`·`volume-snapshot-delete`·`volume-copy`(계획 88 §7.3). 옛 노드는 새 종류·Task를 풀지 못하므로 모든 노드가
/// 알릴 때만 받는다(409 `cluster_upgrading`).
pub const VOLUME_SNAPSHOTS: &str = "volume-snapshots";
/// 쿠버네티스 연동 바탕(계획 88 §7.4·§7.5): `CloudInit.instance_id`, 복제의 `labels`·`description`·`scsi_controller`, 토큰의
/// `expires_at`·레이블 울타리(`TokenScope.fence`), 경보 조건 `token_expiring`. 옛 노드는 새 칸을 모르고(울타리는 모르고 지나친다)
/// 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const K8S_INTEGRATION: &str = "k8s-integration";
/// 원격 그룹 규칙(계획 89 §7.1): 보안 그룹 `Rule.remote_group`(nftables 이름 있는 집합·OVN `Address_Set`). 옛 노드는 `Rule`의
/// 새 칸을 풀지 못하므로(`deny_unknown_fields`) 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const SG_REMOTE_GROUP: &str = "sg-remote-group";
/// 기록만 보안 그룹(계획 89 §7.2): `SecurityGroupSpec.mode: audit`(막을 것을 기록하고 통과). 옛 노드는 스펙의 새 칸을 풀지
/// 못하므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const SG_AUDIT: &str = "sg-audit";
/// 흐름 관측(계획 89 §14.1): Kind `flow-watch`·`/flow-watches`·권한 `network.flows`(뒤 단계에서 흐름 수집·`/flows`·경보 조건
/// `flow_denied`·피어 RPC `ReadFlows`도). 옛 노드는 새 종류와 권한 이름을 모르므로 모든 노드가 알릴 때만 받는다(409
/// `cluster_upgrading`).
pub const FLOW_OBSERVE: &str = "flow-observe";
/// 흐름 → 보안 그룹 제안(계획 89 §8, §14.1): Kind `flow-suggestion`·Task `flow-suggest`·`/flow-suggestions`. 옛 노드는 새 종류와
/// Task를 풀지 못하므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const FLOW_SUGGESTIONS: &str = "flow-suggestions";
/// 여러 클러스터 한 화면(계획 90 §10.1): 회원 쪽 `GET /fleet/summary`·`/fleet/inventory`(그 노드가 알면 답함 — 로컬 셈이라 섞인
/// 판에서도 됨). 허브 쪽 끝점(`/fleet`·찾기·수집·중계 WebSocket)은 허브의 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const FLEET_VIEW: &str = "fleet-view";
/// 클러스터 사이 옮기기(계획 90 §10.1): VM 단계 `incoming`·`VmStatus.incoming`·`fleet_move`·`VolumeStatus.incoming`·Task
/// `vm-fleet-migrate`·`vm-fleet-move`·권한 `vm.fleet_move`·`/fleet/incoming*`·`PoolState.ceph_fsid`. 옛 노드는 새 값과 권한
/// 이름을 풀지 못하므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`). 원격 클러스터에 없으면 409 `remote_upgrading`.
pub const FLEET_MIGRATE: &str = "fleet-migrate";
/// iSCSI CHAP·상호 CHAP·추가 포털(계획 91-1 §15.1): 공유 LVM 풀의 `iscsi.chap`·`iscsi.portals`, `PATCH /storage-pools/{key}`의
/// `iscsi_chap`·`iscsi_portals`. `IscsiTarget`이 모르는 칸을 거절하므로 옛 노드는 새 칸이 든 풀을 풀지 못한다 — 모든 노드가 알릴
/// 때만 받는다(409 `cluster_upgrading`).
pub const ISCSI_CHAP: &str = "iscsi-chap";
/// 공유 LVM 위 qcow2(계획 91 §6·§15.1): 공유 LVM 풀의 qcow2 볼륨 만들기·가져오기·복사 대상과 그 풀의 기본 형식 qcow2. 옛 노드는
/// 그런 볼륨을 raw만 받는다며 열지 못하므로(VM을 켜지 못함 — 깨뜨리지는 않음) 모든 노드가 알릴 때만 만들고(409
/// `cluster_upgrading`, 기본 형식은 raw로 남음) 배치는 알리지 않는 노드를 거른다.
pub const LVM_SHARED_QCOW2: &str = "lvm-shared-qcow2";
/// 공유 LVM도 클러스터 사이 같은 저장소(계획 91-4 — 설계 §9·§15.1): `PoolState.shared_vg`(VG UUID·잠금 종류·sanlock
/// host_id), 공유 LVM의 `pool_identity`(`lvm-shared://<VG UUID>`, sanlock만), 예약 요청 디스크의 `lock_host_ids`·
/// `volume_group_uuid`, 409 `lock_host_conflict`·`same_volume_group`, 경보 조건 `pool_lock_host_conflict`. 노드 상태의
/// 선택 칸은 옛 노드가 버린다. 같은 저장소 모드는 두 클러스터 모두 알아야 한다(로컬 409 `cluster_upgrading`, 원격 409
/// `remote_upgrading`).
pub const LVM_SHARED_IDENTITY: &str = "lvm-shared-identity";

/// 게스트 OS(`VmSpec.guest_os` — Windows on Arm의 `ramfb` 화면·USB CD-ROM). 옛 노드는 VM 스펙의 새 칸을 풀지 못하므로
/// (`deny_unknown_fields`) 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const GUEST_OS: &str = "guest-os";

/// 도우미 만들기 초안(만들기 개편 CX-12): 제안 종류 `create_draft`(승인·실행 없음 — 웹 작성기가 채워 보인다)와 `AiProposalView.resource`.
/// 옛 노드는 새 제안 종류를 풀지 못하므로(대화는 노드 사이로 오간다) 모든 노드가 알릴 때만 도우미가 초안을 낸다.
pub const AI_CREATE_DRAFT: &str = "ai-create-draft";

/// SDN 내장화(계획 92): `SdnSpec.auto`·`SdnStatus.auto`(리더의 SDN 자동 관리), 소켓 `/v1/init`의 `sdn`, `PUT/DELETE /sdn/auto`·
/// `DELETE /sdn`, Task 실패 코드 `sdn_unsupported_host`·`sdn_foreign_ovn`·`sdn_release_mismatch`·`sdn_no_ovn_packages`, 경보
/// 조건 `sdn_auto_failed`(기본 안전 규칙 `default-sdn-auto-failed`). 옛 노드는 `SdnSpec`의 새 칸을 풀지 못하므로(모르는 칸
/// 거절) 모든 노드가 알릴 때만 쓰고, 자동 관리자도 그때만 일한다.
pub const SDN_BUILTIN: &str = "sdn-builtin";

/// 노드 전력 지표(계획 93-1): `NodeSample.power_w`·`power_source`·`power_age_s`·`power_estimated`, `VmSample.power_w`,
/// `NodeStatus.power`, `NodeHardwareSpec.power`, `ReadHardware` 답의 `power`, `GET /nodes/{key}/power`. 옛 노드는
/// `NodeHardwareSpec`의 모르는 칸을 거절하므로 `power` 설정은 모든 노드가 알릴 때만 받고(409 `cluster_upgrading`), 노드는
/// 모든 노드가 알릴 때만 `NodeStatus.power`를 쓴다. 표본 칸은 노드 메모리에만 있다(Raft·기록 파일 아님).
pub const POWER_METRICS: &str = "power-metrics";
/// DPM(계획 93 §16.1): 종류 `NodePower`, 설정 `SettingsSpec.energy.dpm`, Task `node-standby`·`node-wake`(93-5), 펜싱 명령
/// `CommandFence.on`, 경보 조건 `node_wake_failed`, 배치 자리 모자람 신호, 리더 `PowerManager`(93-6). 옛 노드는 새 종류·칸을 풀지
/// 못하므로 모든 노드가 알릴 때만 받고(409 `cluster_upgrading`), 섞인 판에서는 관리자가 쉰다(대기 노드가 있으면 깨우기만).
pub const DPM: &str = "dpm";
/// VM 사용량의 전력(계획 93-3 §12): `UsageSlot`·`UsageTotals`의 `energy_mwh`·`co2_mg`, 품질 비트 `power_estimated`, 사용량 응답의
/// `energy_kwh`·`co2_kg`, 내보내기 `include=energy`. 옛 노드는 장부 줄의 새 판을 풀지 못하고 `Meter`의 모르는 칸을 버려 장부가
/// 갈라지므로 노드는 모든 노드가 알릴 때만 칸을 채운다.
pub const USAGE_ENERGY: &str = "usage-energy";
/// GPU(계획 94 §13): 종류 `GpuPool`·`NodeGroup`, `NodeStatus.gpus`·`NodeSpec.gpu`, VM `gpus`·`gpu_policy`·`placement.node_group`·
/// `gpu_guest_metrics`·`status.gpus`, 배치 규칙·HA 그룹 `node_group`, 할당량 `gpus`, 권한 `gpu.use`. 옛 노드는 새 종류·칸을 풀지
/// 못하므로(모르는 칸 거절) 모든 노드가 알릴 때만 받고(409 `cluster_upgrading`), 배치기는 이 기능이 없는 노드에 GPU VM을 놓지 않는다.
pub const GPU: &str = "gpu";
/// 템플릿 배포의 GPU 청구 바꾸기(계획 94 남은 것): 복제 Task 덮어쓰기 `CloneOverrides.gpus`. 옛 노드는 덮어쓰기의 모르는 칸을
/// 거절해 그 Task를 풀지 못하므로 모든 노드가 알릴 때만 배포 요청의 `gpus`를 받는다(409 `cluster_upgrading`).
pub const DEPLOY_GPUS: &str = "deploy-gpus";
/// 클러스터 기본 GPU 이동 정책(계획 94 남은 것): 설정 `gpu_policy`. 옛 노드는 설정의 모르는 칸을 거절하므로 모든 노드가 알릴
/// 때만 받는다(409 `cluster_upgrading`).
pub const GPU_DEFAULT_POLICY: &str = "gpu-default-policy";
/// 게스트 도구(계획 96): VM 스펙 `guest_agent.install`·`guest_agent.kind`와 `VmStatus.guest_tools`. 옛 노드는 게스트 에이전트
/// 설정의 모르는 칸을 거절해 그 VM을 풀지 못하므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const GUEST_TOOLS: &str = "guest-tools";
/// 풀 가져오기 폴더(계획 97): `PoolState.import_files`와 `POST /volumes/import/pool-file`. 옛 노드는 가져오기 폴더를 읽지 않고
/// 그 Task 길(이름 바꾸기·되돌림)을 모르므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const POOL_IMPORT_FILES: &str = "pool-import-files";

/// OVN 전용 CA(계획 79 리뷰 2): `ClusterSpec.ovn_ca`와 `NodeSdn.ovn_tls`. 옛 노드는 `ClusterSpec`의 새 칸을 풀지 못하므로(모르는
/// 칸 거절) 모든 노드가 알릴 때만 리더가 OVN CA를 만든다.
pub const OVN_CA: &str = "ovn-ca";

/// 공간(계획 83): 폴더 종류 `workspace`(세 트리의 리소스를 함께 담는 폴더)와 종류 폴더 ↔ 공간 바꾸기. 옛 노드는 그
/// 종류를 풀지 못하고(상태 머신이 없는 폴더로 본다) 종류가 다른 부모·내용을 거절하므로 모든 노드가 알릴 때만 공간을
/// 만들고 바꾼다(409 `cluster_upgrading`).
pub const FOLDER_WORKSPACES: &str = "folder-workspaces";

/// 호스트 폴더(계획 101): 폴더 종류 `host`, `NodeSpec.folder`·`NodeGroupSpec.folder`·`ha_reserve`, 예약 `for: folder`. 옛
/// 노드는 그 종류·칸을 풀지 못하므로(모르는 칸 거절) 모든 노드가 알릴 때만 만들고 쓴다(409 `cluster_upgrading`).
pub const FOLDER_HOSTS: &str = "folder-hosts";

/// 공간 하나로(계획 102-2): 모든 노드가 알리면 리더가 종류 폴더(`vm`·`network`·`storage`·`host`)를 공간으로 바꾸고
/// (`orbivisor-api` `spaces`), API는 종류 폴더 만들기를 공간 만들기로 받는다. 저장 형식은 그대로다(공간은 이미 아는 종류).
pub const SPACES_ONLY: &str = "spaces-only";

/// 지표 스트림(계획 100-2): 노드 사이 서버 스트림 `StreamMetrics`(틱마다 새 표본). 알리지 않는 노드(옛 노드)는 API 노드가
/// 지금처럼 `ReadMetrics`로 묻는다.
pub const METRICS_STREAM: &str = "metrics-stream";

/// 빈 메모리 돌려주기(계획 99 §4): `RunningHardware.free_page_reporting`·`VmRuntimeSpec.free_page_reporting`
/// (`virtio-balloon-pci,free-page-reporting=on`). 모든 노드가 알릴 때만 새로 켜는 VM에 단다(옛 노드는 그 장치로 받지 못한다).
pub const FREE_PAGE_REPORTING: &str = "free-page-reporting";

/// 디스크 암호화(계획 103): 종류 `KeyProvider`, `VolumeSpec.encryption`·`VmSpec.encryption`, 노드 사이 `KekFetch`. 옛 노드는
/// 그 종류·칸을 풀지 못하므로(모르는 칸 거절) 모든 노드가 알릴 때만 공급자 만들기·암호화 볼륨을 받는다(409
/// `cluster_upgrading`).
pub const DISK_ENCRYPTION: &str = "disk-encryption";

/// 잠금 모드(계획 104 §2): 설정 `SettingsSpec.lockdown`, `NodeStatus.lockdown`, 경보 조건 `node_lockdown_overridden`. 옛 노드는
/// 설정의 모르는 칸을 거절하므로 모든 노드가 알릴 때만 `off`가 아닌 값을 받는다(409 `feature_unavailable`). 이 빌드의 모든
/// 노드가 알린다(설정을 풀 수 있다) — 맞추기는 Linux + systemd 노드만 하고, macOS 노드는 `NodeStatus.lockdown`을 쓰지 않는다.
pub const LOCKDOWN: &str = "lockdown";
/// 강화 VM(계획 104 §5): `VmSpec.hardened`·`VmRuntimeSpec.hardened`. 옛 노드는 그 칸을 풀지 못하므로(모르는 칸 거절) 모든
/// 노드가 알릴 때만 강화 VM을 받는다(409 `cluster_upgrading`).
pub const HARDENED_VM: &str = "hardened-vm";
/// 호스트 신뢰(계획 105): 설정 `SettingsSpec.host_trust`, 종류 `NodeTrust`, `NodeSecurity`의 커널 무결성 칸,
/// `NodeStatus.attestation`, 경보 조건 `node_untrusted`·`node_trust_unapproved`. 노드가 attest 루프와 새 칸을 알 때 알린다
/// (계획 105-2부터 — TPM이 없는 노드·macOS 노드도 알린다: 판정은 `unavailable`). 옛 노드는 설정의 모르는 칸과 새 종류를
/// 풀지 못하므로 모든 노드가 알릴 때만 `off`가 아닌 모드를 받고 `NodeTrust`를 쓴다(409 `feature_unavailable`).
pub const HOST_TRUST: &str = "host-trust";
/// TPM 신원 확인(계획 168): `TrustApproval.ek`, `HostTrustSettings`의 `tpm_ca_pem`·`require_tpm_cert`. 옛 노드는 모르는 칸을
/// 거절하므로 위트니스까지 모든 노드가 알릴 때만 쓴다(409 `feature_unavailable`).
pub const TPM_IDENTITY: &str = "tpm-identity";
/// 실행 파일 감시(계획 170): `HostTrustSettings.exec_watch_keys`, `NodeTrustSpec.approved_files`, 경보 조건
/// `node_unknown_executable`. 옛 노드는 모르는 칸과 조건을 거절하므로 위트니스까지 모든 노드가 알릴 때만 쓴다(409
/// `feature_unavailable`).
pub const EXEC_WATCH: &str = "exec-watch";
/// 기밀 VM(계획 106): `VmSpec.confidential`·`VmRuntimeSpec.confidential`·`VmStatus.confidential`·`NodeStatus.confidential`.
/// 노드가 새 칸과 기밀 VM 명령줄을 알 때 알린다(능력과 상관없이 — 능력은 `CvmSupport.state`, 계획 106-2부터 [`FEATURES`]
/// 끝). 옛 노드는 VM 스펙의 모르는 칸을 거절하므로 모든 노드가 알릴 때만 기밀 VM을 받는다(409
/// `cluster_upgrading`).
pub const CONFIDENTIAL_VM: &str = "confidential-vm";
/// 네트워크 영역(계획 107 §2·§3): 종류 `NetworkZone`·`/network-zones`, 네트워크 만들기의 `zone`·`tag` 꼴, Raft 겹침 키
/// `zone-backing`·`vni`. 옛 노드는 새 종류를 풀지 못하므로 모든 노드가 알릴 때만 쓴다(409 `cluster_upgrading`).
pub const NETWORK_ZONES: &str = "network-zones";
/// 커널 네트워크 IPAM(계획 107 §4): bridge·vxlan 네트워크의 `subnets`와 그 NIC의 `ips`. 옛 노드는 칸은 풀지만 뜻을 모르므로
/// 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const KERNEL_IPAM: &str = "kernel-ipam";
/// 내장 DHCP(계획 107 §5): 노드가 VM tap 위에서 커널 네트워크의 DHCP 서브넷 주소를 준다. `AF_PACKET`이 있는 Linux 노드만
/// 덧붙여 알리므로 [`FEATURES`]에 없다 — 스케줄러가 내장 DHCP NIC가 있는 VM을 이 기능의 노드에만 놓는다.
pub const KERNEL_DHCP: &str = "kernel-dhcp";
/// 복구 시험(계획 108 §4): 종류 `RecoveryCheck`·`/recovery-checks`, 백업 `boot_check`, 경보 조건 `recovery_check_failed`,
/// Raft 겹침 키 `recovery-check-backup`. 옛 노드는 새 종류·조건을 풀지 못하므로 모든 노드가 알릴 때만 시험·규칙을 만든다
/// (409 `cluster_upgrading`). `boot_check`는 없으면 쓰지 않아 옛 노드도 백업을 푼다.
pub const RECOVERY_CHECK: &str = "recovery-check";
/// 경보 무음(계획 111-2): 종류 `AlertSilence`·`/alert-silences`, `GET /alerts`의 `silenced_by`. 옛 노드는 새 종류를 풀지 못하고
/// 무음을 모른 채 알림을 보내므로 모든 노드가 알릴 때만 만든다(409 `cluster_upgrading`).
pub const ALERT_SILENCE: &str = "alert-silence";
/// 공개 백업 API(계획 113 §5): Task `backup-api-session`, `/vms/{key}/backup-sessions`·`/volumes/{key}/restore-sessions`·
/// `/backup-sessions`·`/backup-data/{id}`. 옛 노드는 새 Task를 풀지 못하므로 모든 노드가 알릴 때만 세션을 연다(409
/// `cluster_upgrading`).
pub const BACKUP_API: &str = "backup-api";
/// 이미지 라이브러리(계획 116): 설정 `images`(이미지 저장소 풀·폐쇄망). 옛 노드는 설정의 새 칸을 풀지 못하므로 모든 노드가 알릴
/// 때만 받는다(409 `cluster_upgrading`). 이미지 표시 자체는 볼륨 레이블이라 기능과 상관없다.
pub const IMAGE_LIBRARY: &str = "image-library";
/// HA 플랩 감지와 장애 미리보기(계획 117): 노드 `lease_losses`·`unstable`, 설정 `ha_flap`, 경보 조건 `node_unstable`, 기록 Task
/// `node-lease-lost`, `POST /ha/simulate`. 옛 노드는 새 조건·Task를 풀지 못하므로 모든 노드가 알릴 때만 리더가 셈·기록을 쓰고 기본
/// 규칙을 깔며, 설정과 미리보기는 409 `cluster_upgrading`이다.
pub const HA_FLAP: &str = "ha-flap";
/// 클러스터 업그레이드 조율과 이동 입장 제어(계획 118): 종류 `ClusterUpgrade`·`/cluster-upgrades`, Task `node-restart`, 설정
/// `migration`. 옛 노드는 새 종류·Task를 풀지 못하고 설정의 새 칸을 모르므로 모든 노드가 알릴
/// 때만 만들고 쓴다(409 `cluster_upgrading`). 입장 제어 자체(기다리기·몫)는 기능과 상관없이 새 노드의 이동에 늘 걸린다.
pub const CLUSTER_UPGRADE: &str = "cluster-upgrade";
/// 라이선스 키 목록(계획 119): 설정 `licenses`(여러 키, `opl2`), `/license/keys` 넣기·지우기, 옛 `PUT·DELETE /subscription`.
/// 옛 노드는 새 칸이 든 설정을 풀지 못하므로 모든 노드가 알릴 때만 키 목록을 쓴다(409 `cluster_upgrading`).
pub const LICENSE_KEYS: &str = "license-keys";
/// 디스크 옮기기(계획 121): Task `volume-move`, 마이그레이션 `pools`, Task 취소(`POST /tasks/{id}/cancel`). 옛 노드는 새 Task·칸을
/// 풀지 못하고 취소 레이블을 보지 않으므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const DISK_MOVE: &str = "disk-move";
/// 암호화 볼륨 옮기기(계획 145): 암호화 볼륨의 `volume-move`. 옛 실행기는 켜진 디스크의 새 사본을 평문으로 만들므로 모든 노드가
/// 알릴 때만 받는다(409 `cluster_upgrading`).
pub const ENCRYPTED_DISK_MOVE: &str = "encrypted-disk-move";
/// 호스트 예약 메모리(계획 147): 노드 설정 `host_resources.reserved_memory_mib`. 옛 노드는 이 칸이 든 Node를 풀지
/// 못하므로(`deny_unknown_fields`) 모든 노드가 알릴 때만 쓴다(409 `cluster_upgrading`). 자동 예약 셈 자체는 기능과
/// 상관없이 새 노드의 스케줄러에 늘 걸린다.
pub const HOST_RESERVE: &str = "host-reserve";
/// 공유 디스크(계획 121): 볼륨·VM 디스크의 `shared`와 Raft 배타 검사의 공유 디스크 예외. 상태 머신이 같은 규칙이어야 하므로 모든
/// 노드가 알릴 때만 공유 볼륨을 만들고 붙인다(409 `cluster_upgrading`).
pub const SHARED_DISKS: &str = "shared-disks";
/// API 토큰 정책과 자동 교체(계획 122): 설정 `api_tokens`, 토큰 `rotation`(교체 가능·계열·재사용 폐기),
/// `POST /auth/tokens/self/rotate`, 경보 조건 `remote_token_expiring`·`token_reuse_detected`와 대상 종류 `remote`. 옛 노드는 새
/// 칸·조건을 풀지 못하므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`·`feature_unavailable`). 만료 기본값(90일)은
/// `k8s-integration` 기준이다.
pub const API_TOKEN_POLICY: &str = "api-token-policy";
/// 로그인 정책(계획 127): 설정 `passwords`·`sessions`·`login_notice`, `UserSpec.password`, `UserStatus.lockout`,
/// `POST /users/{key}/unlock`, `LoginRequest.acknowledge_notice`. 옛 노드는 새 칸을 풀지 못하므로 모든 노드가 알릴 때만 설정을
/// 받고(409 `cluster_upgrading`) 사용자 칸·잠금을 쓴다. 비밀번호 길이·종류 검사와 유휴 끊기는 기능과 상관없이 새 노드가 건다.
pub const LOGIN_POLICY: &str = "login-policy";
/// 스마트 랙 PDU(계획 123): 종류 `Pdu`·`/pdus`, `NodeHardwareSpec.power.outlets`, 원천 `pdu`, 깨우기 방법 `pdu`, 노드 사이 RPC
/// `PduPower`, `NodePowerInfo.pdu_check`. 옛 노드는 새 종류·칸·변형을 풀지 못하므로 모든 노드가 알릴 때만 받고(409
/// `cluster_upgrading`), 리더는 그때만 PDU를 읽는다.
pub const PDU_POWER: &str = "pdu-power";
/// 여러 VM 한꺼번에 만들기(계획 124): `POST /vm-batches`·`/vm-batch-checks`와 Task `vm-batch-create`. 옛 노드는 새 Task 종류를 풀지
/// 못하므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const VM_BATCH: &str = "vm-batch";
/// AI 도우미의 OpenAI 호환 공급자(계획 125-1): 설정 `provider: openai_compatible`·`allow_http`. 옛 노드는 새 변형·칸을 풀지
/// 못하므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const AI_OPENAI_COMPATIBLE: &str = "ai-openai-compatible";
/// Orbivisor MCP 서버(계획 125-2): 설정 `mcp_server`와 `POST /mcp`. 옛 노드는 새 칸을 풀지 못하므로 모든 노드가 알릴 때만
/// 켠다(409 `cluster_upgrading`).
pub const AI_MCP_SERVER: &str = "ai-mcp-server";
/// 도우미의 바깥 MCP 서버(계획 125-3): 설정 `mcp_servers`·`mcp_secrets`와 노드 사이 `AiOp::McpTest`. 옛 노드는 새 칸을 풀지
/// 못하므로 모든 노드가 알릴 때만 등록한다(409 `cluster_upgrading`).
pub const AI_MCP_CLIENT: &str = "ai-mcp-client";
/// 켜진 VM의 NIC 주소 바꾸기(계획 128): `NicSpec.ip_transition`, `POST /vms/{key}/nics/{index}/guest-apply`, 게스트 파일 일
/// `NetApply`. 옛 노드는 NIC 스펙의 모르는 칸을 거절하므로 모든 노드가 알릴 때만 켜진 VM의 주소 바꾸기를 받는다(아니면 지금처럼
/// 409 `vm_running`, 에이전트로 적용은 409 `cluster_upgrading`).
pub const LIVE_NIC_IP: &str = "live-nic-ip";
/// virtio NIC 멀티큐(계획 139-1): `NicSpec.queues`. 옛 노드는 NIC 스펙의 모르는 칸을 거절하므로 모든 노드가 알릴 때만
/// 받는다(409 `cluster_upgrading`). vhost-net은 노드 안의 일이라 상수가 없다(`NodeStatus.vhost_net`).
pub const NIC_MULTIQUEUE: &str = "nic-multiqueue";
/// Ceph 수명 관리(계획 130-2): Task `ceph-osd-remove`·`ceph-osd-replace`·`ceph-mon-remove`·`ceph-mgr-remove`와 노드 사이 RPC
/// `CephAdmin`. 옛 노드는 그 Task와 RPC를 모르므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const CEPH_LIFECYCLE: &str = "ceph-lifecycle";
/// Ceph 유지보수 연동·차례 재시작(계획 130-3): Task `ceph-rolling-restart`·`ceph-node-restart`, `Ceph` 상태 `noout`, 관리 일
/// `osd-ok-to-stop`·`mon-ok-to-stop`. 옛 노드는 그 Task를 풀지 못하고 `noout`을 버리므로 모든 노드가 알릴 때만 Task를 만들고
/// noout을 맞추고 유지보수 전 Ceph 확인을 한다.
pub const CEPH_MAINTENANCE: &str = "ceph-maintenance";
/// Ceph 풀 저장 정책(계획 130-4): Task `ceph-pool-create`의 `policy`(이레이저 코딩·장치 종류·장애 영역). 옛 노드는 정책을 버리고
/// 복제 풀을 만들므로 모든 노드가 알릴 때만 받는다.
pub const CEPH_POOL_POLICY: &str = "ceph-pool-policy";
/// 이미 있는 Ceph 풀의 정책 바꾸기(계획 131-1): Task `ceph-pool-change`와 `POST /ceph/pools/{pool}/preview`·`/policy`. 옛 노드는 그
/// Task를 풀지 못하므로 모든 노드가 알릴 때만 받는다.
pub const CEPH_POOL_CHANGE: &str = "ceph-pool-change";
/// 노드 레이블로 짓는 CRUSH 계층과 랙·줄·방 장애 영역(계획 131-2): Task `ceph-crush-sync`, `POST /ceph/crush`, 풀 만들기·정책
/// 바꾸기의 장애 영역 `rack`·`row`·`room`. 옛 노드는 그 Task와 값을 풀지 못하므로 모든 노드가 알릴 때만 받는다.
pub const CEPH_CRUSH_TOPOLOGY: &str = "ceph-crush-topology";
/// Ceph 클라이언트 키 교체(계획 131-3): `CephKeys`의 새 칸(옛 노드는 모르는 칸을 거절한다), 노드 상태 `ceph_key_gen`, Task
/// `ceph-key-rotate`·`ceph-key-revoke`. 모든 노드가 알릴 때만 받는다.
pub const CEPH_KEY_ROTATION: &str = "ceph-key-rotation";
/// 라우터 정책(계획 139-3): `RouterSpec.policies`. 옛 노드는 라우터 스펙의 모르는 칸을 거절하므로 정책이 든 스펙은 모든 노드가
/// 알릴 때만 받는다(409 `cluster_upgrading`).
pub const ROUTER_POLICIES: &str = "router-policies";
/// 노드 로그(계획 138-1): 노드 사이 RPC `ReadLogs`·`LogSources`와 `GET /nodes/{key}/logs`. 옛 노드는 그 RPC를 모르므로 이 기능을
/// 알리지 않는 노드의 로그는 묻지 않는다(409 `node_too_old`). 저장하는 것은 없다.
pub const NODE_LOGS: &str = "node-logs";
/// VM 로그(계획 138-2): QEMU 로그·직렬 콘솔 기록을 VM 상태 디렉터리에 돌려 쓰고(이번·지난 실행) 노드 사이 RPC `ReadVmLog`로
/// 읽어 준다. 옛 노드는 그 RPC를 모르므로 옛 노드에 있는 VM의 로그 읽기는 409 `node_too_old`다(새 칸·Task는 없다).
pub const VM_SERIAL_LOG: &str = "vm-serial-log";
/// 도우미의 로그 도구 묶음(계획 138-4): 설정 `tools`의 새 값 `logs`(도구 `diagnose`·`read_logs`). 옛 노드는 새 값을 풀지 못하므로
/// 모든 노드가 알릴 때만 켠다(409 `cluster_upgrading`).
pub const AI_LOG_TOOLS: &str = "ai-log-tools";
/// NIC 허용 주소(계획 139-2): `NicSpec.allowed_addresses` — 포트 보안(커널 NIC nftables·OVN `port_security`)이 `ips` 밖에서 더 받는
/// 대역. 옛 노드는 NIC 스펙의 모르는 칸을 거절하므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const NIC_ALLOWED_ADDRESSES: &str = "nic-allowed-addresses";
/// 투표 멤버 상한 1(2026-12-21): 설정 `voters` 1. 옛 노드는 1을 고를 수 없는 값으로 보고 기본(5)을 쓰므로 모든 노드가 알릴
/// 때만 받는다(409 `cluster_upgrading`).
pub const SINGLE_VOTER: &str = "single-voter";
/// 게스트 에이전트를 호스트에서 업데이트(계획 140): `POST /vms/{key}/guest/tools/update`, Task `vm-guest-agent-update`, 노드 사이
/// `GuestAgentOp::UpdateAgent`·게스트 파일 일 `AgentUpdate`. 옛 노드는 그 Task·RPC를 풀지 못하므로 모든 노드가 알릴 때만
/// 받는다(409 `cluster_upgrading`).
pub const GUEST_AGENT_UPDATE: &str = "guest-agent-update";
/// 다시 깔기가 설치를 다시 돌게(계획 141): `GuestToolsStatus.reinstall`(다시 깔기 표). 옛 노드는 그 칸을 풀지 못하므로 모든
/// 노드가 알릴 때만 다시 깔기가 표를 쓴다(아니면 표 없이 지금처럼).
pub const GUEST_TOOLS_RERUN: &str = "guest-tools-rerun";

/// 템플릿에 게스트 에이전트 넣기(계획 96-8): `POST /vms/{key}/template?guest_tools=true`, Task `vm-template-tools`, 이미지 받기 →
/// 템플릿 초안의 `guest_tools`. 옛 노드는 새 Task와 칸을 풀지 못하므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const GUEST_TOOLS_INJECT: &str = "guest-tools-inject";
/// QEMU 판 사이 라이브 이동(계획 143-4): 원본이 마이그레이션 요청에 판 있는 머신 꼴 이름(`machine`)을 보내고 대상이 그
/// 이름으로 받는다. 옛 노드는 그 이름을 모르고 별칭(`q35`·`virt`)으로 켜므로 모든 노드가 알릴 때만 다른 판(대상이 같거나
/// 더 새 판) 사이 이동을 받는다(아니면 같은 판만).
pub const MIGRATE_MACHINE_PIN: &str = "migrate-machine-pin";
/// 취약점 권고 파일(계획 143-5b): 종류 `advisories`, 경보 조건 `security_advisory`. 옛 노드는 새 종류·조건을 풀지 못하므로 가져오기와
/// 그 조건의 규칙은 모든 노드가 알릴 때만 받는다(리더도 그때 기본 규칙을 깐다).
pub const SECURITY_ADVISORIES: &str = "security-advisories";
/// 클러스터 상태 백업(계획 143-2): 종류 `StateBackup`, Task `state-backup`, `/cluster/state-backup` API. 옛 노드는 새 종류·Task를
/// 풀지 못하므로 모든 노드가 알릴 때만 설정·키·실행을 받고(409 `cluster_upgrading`) 리더가 일정을 돌린다.
pub const STATE_BACKUP: &str = "state-backup";
/// 복구 보류의 `running_on`(계획 143 남은 빈틈): 되살린 상태에서는 다른 노드에 배정됐는데 이 노드에서 도는 VM을 노드가 적는다.
/// `RestoreHold`는 모르는 칸을 거절하므로(옛 노드가 클러스터 정보를 읽지 못함) 모든 노드가 알릴 때만 적는다.
pub const RESTORE_RUNNING_ON: &str = "restore-running-on";
/// 볼륨을 지울 때 남은 데이터 지우기(계획 127-5): 풀 `wipe_on_delete`. 옛 노드는 풀의 새 칸을 풀지 못하므로 `none`이 아닌 값은
/// 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const VOLUME_WIPE: &str = "volume-wipe";
/// 감사 로그 해시 사슬의 확인(계획 127-1): 노드 사이 RPC `VerifyAudit`, 노드 상태 `audit`(닻), 경보 조건 `audit_chain_broken`.
/// 옛 노드는 새 RPC·칸·조건을 모르므로 확인은 그 노드를 `unsupported`로 보이고, 닻·조건은 모든 노드가 알릴 때만 쓴다. 사슬
/// 쓰기 자체는 노드 로컬이라 기능과 상관없이 늘 한다.
pub const AUDIT_CHAIN: &str = "audit-chain";
/// 감사 기록 강화(계획 151): 닻의 서명 키 지문·실패·보존 칸, 설정 `audit`, 역할 `auditor`와 권한 `audit.read`, 경보 조건
/// `audit_write_failed`·`audit_retention_short`. 옛 노드는 이것들을 풀지 못하거나 버리므로 모든 노드가 알릴 때만 쓴다. 줄 서명과
/// 실패한 줄 다시 쓰기는 노드 로컬이라 늘 한다.
pub const AUDIT_HARDENING: &str = "audit-hardening";
/// 업데이트 묶음(계획 152): 종류 `UpdateBundle`, Task `node-update-prepare`·`node-package-install`, 업그레이드의 `packages: file`·
/// `bundle`, 노드 사이 RPC `UpdateBundleFile`. 옛 노드는 이것들을 풀지 못하므로 모든 노드가 알릴 때만 받는다.
pub const UPDATE_BUNDLES: &str = "update-bundles";
/// PDU 콘센트 강제 차단(계획 154): 펜싱 방법 `pdu`와 그 기록(`FenceKind::Pdu`). 옛 노드는 모르는 방법이 든 `NodeFence`를 풀지
/// 못하므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const PDU_FENCE: &str = "pdu-fence";
/// 임시 스냅샷에서 복제(계획 157): `vm-clone` Task의 `auto_snapshot`. 옛 노드는 그 칸이 든 Task를 풀지 못하므로 모든 노드가
/// 알릴 때만 만든다(꺼진 VM은 앞처럼 지금 상태에서 복제하고, 켜진 VM은 409 `cluster_upgrading`).
pub const CLONE_SNAPSHOT: &str = "clone-snapshot";
/// 부하 분산 자동 확장(계획 156): 부하 분산기 스펙·상태의 `autoscale`. 옛 노드는 새 칸이 든 스펙을 풀지 못하므로 모든 노드가
/// 알릴 때만 받는다(409 `cluster_upgrading`).
pub const LB_AUTOSCALE: &str = "lb-autoscale";
/// 부하 분산기의 `proxy` 방식과 HTTP 규칙(계획 178-2): 부하 분산기 스펙의 `proxy`·`http`·`health.http_path`. 옛 노드는
/// 새 칸이 든 스펙을 풀지 못하므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const LB_PROXY: &str = "lb-proxy";
/// 부하 분산기의 TLS와 올린 인증서(계획 178-3): 종류 `TlsCertificate`, 리스너의 `tls`·`http.redirect_https`, 인증서 `install`의
/// `load_balancer`. 옛 노드는 이것들을 풀지 못하므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const LB_TLS: &str = "lb-tls";
/// 노드 간 암호화(계획 182): 설정 `wire_encryption`, `NodeStatus.wire`. 옛 노드는 새 칸이 든 설정을 풀지 못하고 암호화된 터널을
/// 받지 못하므로 모든 노드가 알릴 때만 켠다(409 `cluster_upgrading`).
pub const WIRE_ENCRYPTION: &str = "wire-encryption";
/// 포트 미러링(계획 183): 종류 `port-mirror`, `NodeStatus.mirrors`. 옛 노드는 새 종류를 풀지 못하므로 모든 노드가 알릴 때만
/// 만든다(409 `cluster_upgrading`).
pub const PORT_MIRROR: &str = "port-mirror";
/// SDN 장애 조치(계획 186): 죽은 게이트웨이 빼기(`NodeSdn.tunnels_down`)와 하나뿐인 중앙 다시 세우기(Task
/// `sdn-central-rebuild`, `SdnStatus.filling`). 모든 노드가 알릴 때만 적는다(옛 리더가 모르는 칸을 지우고 다시 쓰기를
/// 되풀이하지 않게).
pub const SDN_FAILOVER: &str = "sdn-failover";
/// SDN 라우터의 BGP(계획 184): `RouterSpec.bgp`, `NodeStatus.bgp`. 옛 노드는 새 칸이 든 라우터를 풀지 못하므로 모든 노드가 알릴
/// 때만 받는다(409 `cluster_upgrading`).
pub const ROUTER_BGP: &str = "router-bgp";
/// EVPN 영역(계획 185): 영역 종류 `evpn`, `Vxlan.evpn`, `NodeStatus.evpn`. 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const EVPN_ZONE: &str = "evpn-zone";
/// USB 장치 연결(계획 187): `VmSpec.usb`, `NodeStatus.usb`. 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const USB_REDIRECT: &str = "usb-redirect";
/// 메모리 회수(계획 188): 설정 `memory_reclaim`, `VmSpec.memory_guarantee_mib`. 옛 노드는 새 칸을 풀지 못하고 메모리를 되찾지
/// 못하므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const MEMORY_RECLAIM: &str = "memory-reclaim";
/// FC SAN(계획 189): `SanNodeState.fc`, 볼륨 그룹 늘리기와 LUN 더하기. 옛 노드는 새 칸을 버리고 새 Task를 풀지 못하므로 모든
/// 노드가 알릴 때만 쓰고 받는다(409 `cluster_upgrading`).
pub const FC_SAN: &str = "fc-san";
/// 스냅샷 공간 회수(계획 190): Task `volume-reclaim`. 옛 노드는 새 Task를 풀지 못하고 도는 동안 VM을 켤 수 있으므로 모든 노드가
/// 알릴 때만 만든다(409 `cluster_upgrading`).
pub const VOLUME_RECLAIM: &str = "volume-reclaim";
/// 스토리지 균형(계획 192): 설정 `storage_balance`, 최적 배치 상태의 `storage`. 옛 노드는 새 칸이 든 설정을 풀지 못하므로 모든
/// 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const STORAGE_BALANCE: &str = "storage-balance";
/// SAML 로그인과 SCIM 프로비저닝(계획 193): 영역 종류 `saml`, `RealmSpec.scim`, `UserSpec.scim`, 종류 `ScimGroup`. 옛 노드는 새
/// 칸과 종류를 풀지 못하고 IdP가 끈 사용자를 막지 못하므로 모든 노드가 알릴 때만 쓴다(409 `cluster_upgrading`).
pub const SAML_SCIM: &str = "saml-scim";
/// CephFS(계획 194): 풀 백엔드 `cephfs`, Task `ceph-mds-add`·`ceph-mds-remove`·`ceph-fs-create`, `CephKeys.fs`, `CephStatus`의
/// `mds`·`fs`. 옛 노드는 새 백엔드·Task·키 칸을 풀지 못하므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const CEPH_FS: &str = "ceph-fs";
/// VM 공유 폴더(계획 194): 종류 `SharedFolder`, `VmSpec.shares`, Task `share-*`. 옛 노드는 새 종류와 칸을 풀지 못하므로 모든 노드가
/// 알릴 때만 받는다(409 `cluster_upgrading`). `virtiofsd`가 없는 노드도 알린다(배치가 뺀다).
pub const SHARED_FOLDERS: &str = "shared-folders";
/// S3 게이트웨이(계획 195): `CephSpec.s3`, `CephStatus`의 `rgw`·`rgw_down`, Task `ceph-rgw-*`·`ceph-s3-*`, 인증서의 쓰임 `s3`.
/// 옛 노드는 새 칸과 Task를 풀지 못하므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const CEPH_S3: &str = "ceph-s3";
/// S3 버킷과 접근 키(계획 195 2부): 종류 `S3Bucket`, Task `bucket-*`, 권한 `bucket.keys`, 노드 사이 `CephAdminOp`의 `s3_*`. 옛 노드는 새
/// 종류와 Task를 풀지 못하므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const S3_BUCKETS: &str = "s3-buckets";
/// 클러스터 사이 연속 복제(계획 196): 백업 API 세션의 사슬(`TaskOp::BackupApiSession.chain`). 옛 노드는 새 칸을 풀지 못하므로 모든 노드가
/// 알릴 때만 받는다(409 `cluster_upgrading`).
pub const DR_REPLICATION: &str = "dr-replication";
/// 복구 증명(계획 202): 종류 `RecoveryProof`·`RecoveryReport`, 복구 시험의 기다림 `app`, 경보 조건 `recovery_proof_*`. 옛 노드는 새 종류와
/// 값을 풀지 못하므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const RECOVERY_PROOF: &str = "recovery-proof";
/// 랜섬웨어 자동 대응(계획 203): 종류 `RansomwarePolicy`·`RansomwareIncident`, 경보 조건 `ransomware_suspected`. 옛 노드는 새 종류를 풀지
/// 못하고 막은 VM을 그대로 켜므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const RANSOMWARE_GUARD: &str = "ransomware-guard";
/// 승인형 AI 운영(계획 204): 종류 `RemediationPolicy`·`Remediation`, 경보 조건 `remediation_waiting`. 옛 노드는 새 종류를 풀지 못하므로 모든
/// 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const AI_REMEDIATION: &str = "ai-remediation";
/// 신뢰 기반 배치(계획 205): VM `placement.trusted_host`, 폴더 `trusted_hosts`, 경보 조건 `vm_trust_violated`. 옛 노드는 새 칸을 풀지 못하고
/// 요구를 보지 않고 켜므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const TRUST_PLACEMENT: &str = "trust-placement";
/// 예약 스냅샷의 시각: VM `snapshot_schedule.time`. 옛 노드는 새 칸을 풀지 못하므로 모든 노드가 알릴 때만 받는다(409
/// `cluster_upgrading`).
pub const SNAPSHOT_TIME: &str = "snapshot-time";
/// HA 게스트 감시의 건강 검사(계획 158): `ha.guest_watch.mode` = `app`. 옛 노드는 새 칸이 든 정책을 풀지 못하므로 모든 노드가
/// 알릴 때만 받는다(409 `cluster_upgrading`).
pub const GUEST_WATCH_APP: &str = "guest-watch-app";
/// 사용자별 화면 설정(계획 161): 종류 `UserPrefs`, `/auth/preferences`. 옛 노드는 새 종류를 풀지 못하므로 모든 노드가 알릴 때만
/// 쓴다(409 `cluster_upgrading` — 웹은 그동안 브라우저에만 두었다가 나중에 보낸다).
pub const USER_PREFS: &str = "user-prefs";
/// 잠근 클러스터 CA 키(계획 171): `ClusterSpec`의 `ca_key_locked`·`shared_key`·`identity`·`tag`·`ca_history`와 새 꼴의 합류
/// 토큰, 종류 `CaRequest`. 옛 노드는 모르는 칸이 든 클러스터 정보를 풀지 못하므로 위트니스까지 모든 노드가 알릴 때만 쓴다
/// (409 `cluster_upgrading`).
pub const CA_LOCK: &str = "ca-lock";
/// 저장된 비밀 잠그기(계획 172): `ClusterSpec.secrets`와 잠근 비밀 값(`oplsec1:…`), 경보 조건 `node_secrets_locked`. 옛 노드는
/// 모르는 칸이 든 클러스터 정보와 잠근 값을 풀지 못하므로 위트니스까지 모든 노드가 알릴 때만 켠다(409 `cluster_upgrading`).
pub const SEALED_SECRETS: &str = "sealed-secrets";
/// 클러스터 이름 바꾸기(계획 174): `ClusterSpec.display_name`. 옛 노드는 모르는 칸이 든 클러스터 정보를 풀지 못하므로
/// 위트니스까지 모든 노드가 알릴 때만 바꾼다(409 `cluster_upgrading`).
pub const CLUSTER_RENAME: &str = "cluster-rename";
/// 서로 고정한 OVN 인증서(계획 173): `NodeStatus.ovn_pins`와 OVN CA 없는 OVN TLS. 옛 노드는 고정한 인증서를 믿지 않으므로 모든
/// 노드가 알릴 때만 옮기기를 시작한다.
pub const OVN_PINS: &str = "ovn-pins";
/// 한 번에 여러 대 복제(계획 162): `vm-clone` Task의 `more`. 옛 노드는 그 칸이 든 Task를 풀지 못하므로 모든 노드가 알릴 때만
/// 받는다(409 `cluster_upgrading`).
pub const CLONE_MANY: &str = "clone-many";
/// 시스템 컨테이너(계획 175): `VmSpec.container`, 볼륨 내용 `rootfs`, 카탈로그 항목의 종류, 권한 `vm.container`. 옛 노드는 이것들을
/// 풀지 못하거나 버리므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const CONTAINERS: &str = "containers";
/// 강한 격리(계획 176): `ContainerSpec.isolation`의 `vm`, 볼륨 내용 `guest-rootfs`, `NodeContainers.isolation`. 옛 노드는 이것들을 풀지
/// 못하므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const CONTAINER_VM: &str = "container-vm";
/// 무중단 이중화(계획 177): `VmSpec.ft`·`VmStatus.ft`. 옛 노드는 `ft`가 든 VM을 풀지 못하므로 모든 노드가 알릴 때만 받는다(409
/// `cluster_upgrading`).
pub const VM_FT: &str = "vm-ft";

/// OS 보안 패치(계획 199): Task `node-os-patch-check`·`node-os-patch`, 업그레이드의 `packages: os`와 `start_at`. 옛 노드는 풀지
/// 못하므로 모든 노드가 알릴 때만 만든다.
pub const OS_PATCHING: &str = "os-patching";

/// 역할별 메뉴: 설정 `hidden_menus`. 옛 노드는 이 칸을 버리므로 모든 노드가 알릴 때만 받는다(409 `cluster_upgrading`).
pub const ROLE_MENUS: &str = "role-menus";

/// 업그레이드 롤백(계획 179): Task `node-rollback-check`, 묶음 `status.nodes[].rollback`, 업그레이드의 `rollback`. 옛 노드는 그
/// Task를 풀지 못하고 새 칸을 버리므로 모든 노드가 알릴 때만 만든다.
pub const UPGRADE_ROLLBACK: &str = "upgrade-rollback";

/// SAN 연결(계획 181): 공유 LVM 풀의 `nvme` 접속. 옛 노드는 새 칸이 든 풀을 풀지 못하므로 모든 노드가 알릴 때만 받는다(409
/// `cluster_upgrading`).
pub const SAN_CONNECT: &str = "san-connect";

/// 부하 분산 모니터링(계획 178): 노드 사이 기록 읽기의 범위 `lb`·`lb_scale`·`lb_list`. 옛 노드는 그 범위를 풀지 못하므로 알리는
/// 노드에만 묻는다.
pub const LB_METRICS: &str = "lb-metrics";

/// S3 저장소의 시점 되돌리기(계획 78 §4.2): Task `backup-store-recover`, 저장소 `protection`·`last_recover`. 옛 노드는
/// 그 Task를 풀지 못하고 새 칸을 버리므로 모든 노드가 알릴 때만 Task를 만들고 칸을 쓴다(계획 78-3에서 알린다).
pub const STORE_RECOVER: &str = "store-recover";

/// 디렉터리 배치 이름 바꾸기(계획 74): 이 노드에는 `/etc/orbivisor` 등 새 이름의 디렉터리가 있다(옛 이름은 링크).
/// 다른 노드가 여는 경로(RBD 풀의 관리 conf)를 새 이름으로 적고 ACME 훅 경로에 새 디렉터리를 받는 것은 모든 노드가
/// 알릴 때만이다(그 전에는 옛 이름 — [`crate::layout::to_legacy`]).
pub const ORBIVISOR_LAYOUT: &str = "orbivisor-layout";

/// 켜진 VM의 HA 켜기(계획 135): `VmHaStatus.protect_pending`(보호 준비 중 표)과 `POST /vms/{key}/ha`. 옛 리더는 표를 모르고
/// 그 VM을 복구하며 옛 노드는 status를 쓸 때 표를 버리므로 모든 노드가 알릴 때만 켜진 VM의 HA를 켠다(아니면 지금처럼 409
/// `vm_running`).
pub const HA_LIVE_ENABLE: &str = "ha-live-enable";

/// 배치 규칙·HA 그룹·HA 정책 객체·종료 정책(계획 50). 모든 노드가 알릴 때만 쓴다.
pub const HA_PLACEMENT: &str = "ha-placement";

/// 빠른 HA(계획 51): VM 우선순위·게스트 감시, HA 용량 예약·동시 시작 설정, 전원 끄기 펜싱. 모든 노드가 알릴 때만 쓴다.
pub const FAST_HA: &str = "fast-ha";

/// HA 상태 검사(계획 52): `HaCheck` 만들기·바꾸기, 기록 Task `ha-check`·`bond-degraded`, 리더의 경고 아닌 대응과
/// `VmHaStatus.evict`. 모든 노드가 알릴 때만 쓴다.
pub const HA_CHECKS: &str = "ha-checks";

/// 최적 배치(계획 53): 설정 `placement`, VM `spec.placement`, 균형 조정기의 동작. 모든 노드가 알릴 때만 쓴다.
pub const PLACEMENT: &str = "placement";

/// VM 무중단 유형 변경(계획 54): VM `cpu.max_vcpus`·`max_memory_mib`, Task `vm-hotplug`, 켤 때의 핫플러그 배치.
/// 모든 노드가 알릴 때만 쓴다.
pub const HOTPLUG: &str = "hotplug";

/// 로컬 디스크 복제(계획 55): VM `spec.replication`, Task `vm-replicate`, 복제 peer RPC, 복제본으로 하는 HA 복구와
/// 마이그레이션. 모든 노드가 알릴 때만 쓴다.
pub const NODE_REPLICATION: &str = "node-replication";

/// Ceph 자동 구성(계획 56): `Ceph` 리소스, Task `ceph-*`, 디스크·Ceph 상태 peer RPC. 모든 노드가 알릴 때만 쓴다.
pub const CEPH_SETUP: &str = "ceph-setup";

/// 설치 매체와 cloud-init(계획 57): `content: iso` 볼륨, Task `volume-download`, VM `cdroms`·`cloud_init`, CD 매체
/// 넣기·빼기. 모든 노드가 알릴 때만 쓴다.
pub const INSTALL_MEDIA: &str = "install-media";

/// 템플릿·연결 복제·이미지 라이브러리(계획 58): VM `template`, 볼륨 `base`, `vm-clone`의 `linked`·`overrides`,
/// `volume-download`의 `sha512`·`checksum_url`·`template`, Task `volume-flatten`·`vm-untemplate`, 설정
/// `image_catalog`. 모든 노드가 알릴 때만 쓴다.
pub const TEMPLATES: &str = "templates";

/// vTPM·Secure Boot(계획 59): VM `tpm`·`secure_boot`, Task `vm-firmware-reset`, peer RPC `TpmState`·`PushFirmware`,
/// 백업의 TPM 상태. 모든 노드가 알릴 때만 쓴다.
pub const VTPM: &str = "vtpm";

/// 게스트 에이전트(계획 59): VM `guest_agent`, peer RPC `GuestAgent`. 모든 노드가 알릴 때만 쓴다.
pub const GUEST_AGENT: &str = "guest-agent";

/// 지표 기록(계획 60): 노드 로컬 RRD 기록, peer RPC `ReadMetricsHistory`·`PushMetricsHistory`, 기록 조회 API, 설정
/// `prometheus`. 설정 쓰기는 모든 노드가 알릴 때만 받는다(옛 노드는 기록 조회에서 `unsupported`).
pub const METRICS_HISTORY: &str = "metrics-history";

/// 경보·알림(계획 60): 종류 `AlertRule`·`NotificationTarget`, peer RPC `ReadAlerts`. 모든 노드가 알릴 때만 쓴다.
pub const NOTIFICATIONS: &str = "notifications";

/// 폴더·객체 권한·폴더 할당량(계획 62): 종류 `Folder`·`Grant`·`AccessRole`·`Group`, VM·네트워크·풀 `folder`,
/// `Role::None`, 사용자 `external_groups`, 토큰 `scope`. 옛 노드는 grant를 모르고 전역 역할만 보므로 모든 노드가
/// 알릴 때만 쓴다.
pub const FOLDERS: &str = "folders";

/// 2단계 인증(계획 62): 종류 `TwoFactor`, 세션 `pending`, 설정 `two_factor`. 모든 노드가 알릴 때만 쓴다(옛 노드가
/// 대기 세션을 정식 세션으로 받지 않게).
pub const TWO_FACTOR: &str = "two-factor";

/// 게스트 CPU 모델(계획 63): `host`·`max`가 아니거나 플래그가 있는 VM `cpu`, 설정 `cpu`, 종류 `CpuCatalog`,
/// `ClusterStatus.cpu_baselines`, Task `cpu-baseline`·`node-cpu-probe`. 옛 노드는 새 모델 문자열·`flags`가 든 VM을
/// 풀지 못하므로 모든 노드가 알릴 때만 쓴다.
pub const CPU_MODELS: &str = "cpu-models";

/// NUMA·전용 CPU·hugepages(계획 64): VM `cpu.policy`·`cpu.thread_policy`·`cpu.emulator`·`numa`·`hugepages`, 노드
/// `host_resources`, `NodeStatus.topology` 쓰기, 할당량 `dedicated_vcpus`, 노드 사이 RPC `ReadTopology`. 옛 노드는 이
/// 칸이 든 VM·노드·폴더를 풀지 못하므로 모든 노드가 알릴 때만 쓴다.
pub const NUMA: &str = "numa";

/// SDN(OVN)(계획 65): 종류 `Sdn`, 네트워크 `sdn`·`subnets`, NIC `ips`, `NodeStatus.sdn` 쓰기, Task `sdn-*`. 옛 노드는 이
/// 칸이 든 네트워크·VM을 풀지 못하므로 모든 노드가 알릴 때만 쓴다.
pub const SDN: &str = "sdn";

/// SDN 라우팅(계획 66): 네트워크 `sdn.provider`, 서브넷 `floating_pools`·`ipv6_mode`, 노드 `sdn`, `NodeStatus.sdn`의
/// `physnets`·`gateway` 쓰기, 종류 `Router`·`FloatingIp`, 할당량 `routers`·`floating_ips`, SDN NIC의 `security_groups`.
/// 옛 노드는 이 칸·종류를 풀지 못하므로 모든 노드가 알릴 때만 쓴다.
pub const SDN_ROUTING: &str = "sdn-routing";

/// SDN 서비스(계획 67): 종류 `LoadBalancer`·`NetworkMigration`, NIC `qos`, `SdnSpec.lockdown`, 경보 조건 `sdn_*`, 할당량
/// `networks`·`load_balancers`, `NodeStatus.qos`·`NodeSdn.lockdown` 쓰기. 옛 노드는 이 칸·종류를 풀지 못하고(잠금은 중앙
/// 에이전트가 단위 파일을 다시 쓰는 일이라 옛 에이전트가 되돌린다) 모든 노드가 알릴 때만 쓴다.
pub const SDN_SERVICES: &str = "sdn-services";

/// 백업 저장소 2(계획 68): 종류 `BackupStore`, `BackupSpec.store`·`source`, `BackupStatus`의 `base`·`store_stats`·`verify`,
/// `BackupJobSpec.store`·`copy_to`, 복원의 `live`·`VmStatus.live_restore`, 저장소 Task 일곱, 경보 조건 `backup_verify_failed`·
/// `backup_store_unavailable`, 할당량 `backup_bytes`, `NodeStatus.backup_stores`, 받는 쪽의 저장소 사본. 옛 노드는 이 칸·
/// 종류를 풀지 못하고(`BackupSpec`·`BackupJobSpec`은 `deny_unknown_fields`) 저장소 백업을 읽는 코드(복원·GC·검증·지우기)가
/// 모든 노드에 있어야 하므로 모든 노드가 알릴 때만 쓴다.
pub const BACKUP_STORE: &str = "backup-store";

/// 파일 단위 복원(계획 69): Task `file-restore-session`·`file-restore-to-guest`, 권한 `backup.file_restore`을 쓴 역할·토큰
/// 범위, `NodeStatus.file_restore`, 파일 복원 경로, 노드 사이 RPC `FileRestore`. 옛 노드는 새 Task를 풀지 못하고 새 권한
/// 이름을 버려(권한 판단이 노드마다 달라진다) 모든 노드가 알릴 때만 쓴다. 기능을 아는 것과 도우미 이미지가 있는 것은
/// 다르다(이미지는 `NodeStatus.file_restore`).
pub const FILE_RESTORE: &str = "file-restore";

/// VM 만들기 미리 확인(계획 71): `POST /vm-checks`. 저장하는 것은 없지만 섞인 클러스터에서 웹이 옛 노드에 확인을 보내
/// 404를 받거나 노드마다 다른 규칙으로 답하지 않게 모든 노드가 알릴 때만 받는다.
pub const VM_CHECK: &str = "vm-check";

/// VMware 이전 2(계획 72): 종류 `VmwareSource`·`VmwareMigration`·`VmwareVm`, Task `vmware-sync`·`vmware-cutover`·
/// `vmware-revert`·`vmware-cleanup`, 원본·인벤토리·계획·항목 경로. 옛 노드는 새 종류·Task를 풀지 못하고 이어 가는 동기화·
/// 전환이 어느 노드에서든 돌 수 있어야 하므로 모든 노드가 알릴 때만 쓴다.
pub const VMWARE_MIGRATE: &str = "vmware-migrate";

/// VM 내보내기(계획 72): 종류 `VmExport`, Task `vm-export`·`vm-export-delete`, 권한 `vm.export`을 쓴 역할·토큰 범위,
/// 내보내기·내려받기 경로. 옛 노드는 새 종류·Task를 풀지 못하고 새 권한 이름을 버려(권한 판단이 노드마다 달라진다) 모든
/// 노드가 알릴 때만 쓴다.
pub const VM_EXPORT: &str = "vm-export";

/// 선언형 적용(계획 73): 종류 `ApplySet`, Task `apply`, `/apply`·`/manifests`·`/apply-sets` 경로. 옛 노드는 새 종류·Task를
/// 풀지 못하고 같은 문서를 노드마다 다르게 계획하지 않게 모든 노드가 알릴 때만 쓴다.
pub const DECLARATIVE: &str = "declarative";

/// 설정 이력(계획 73): Raft 명령 `attributed`(출처를 단 쓰기)와 상태 머신의 이력 표, 이력·되돌리기 경로, 설정
/// `history`. 옛 노드는 모르는 명령을 적용하지 못하므로 모든 노드가 알릴 때만 쓰기를 싼다 — 그 전 바뀜은 이력에 없다.
pub const CONFIG_HISTORY: &str = "config-history";

/// ACME 인증서(계획 73): 종류 `AcmeAccount`·`AcmeDns`·`Certificate`, Task `acme-order`, HTTP-01 리스너, 설정 `acme`,
/// 경보 조건 `certificate_*`. 옛 노드는 새 종류·Task를 풀지 못하고 도전 값에 답하지 못하므로 모든 노드가 알릴 때만 쓴다.
pub const ACME: &str = "acme";
/// 노드가 포트 80 HTTP-01 리스너(`[api] http_listen`)를 연다(계획 73 §11.3). 빌드 기능이 아니라 노드 설정이라 `FEATURES`에
/// 없고, 리스너를 켠 노드만 `features`에 더해 알린다.
pub const HTTP01: &str = "http01";

/// 노드의 APT 업데이트 확인 결과(`apt-get -s dist-upgrade`가 올릴 패키지)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct NodeUpdates {
    /// 마지막으로 확인한 시각(유닉스 초). 아직 확인하지 않았으면 None
    pub checked_at: Option<u64>,
    /// 올릴 수 있는 패키지. 너무 많으면 앞의 것만 담고 `truncated`가 true다.
    pub packages: Vec<PackageUpdate>,
    #[serde(skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub truncated: bool,
    /// 확인이 실패한 이유(명령과 오류 출력 끝). 실패하면 `packages`는 비어 있다.
    pub error: Option<String>,
}

/// 올릴 수 있는 패키지 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PackageUpdate {
    pub name: String,
    /// 설치된 버전. 새로 설치할 패키지(새 의존성)는 None이다.
    pub current: Option<String>,
    /// 올릴 버전
    pub candidate: String,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// 노드가 등록할 때 쓰는 HA 펜싱 설정
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeHa {
    pub fencing: Fencing,
    /// 마지막 리스 갱신 뒤 이만큼 지나면 이 노드의 HA VM이 꺼졌다고 보고 리더가 옮긴다(초).
    pub recover_after_secs: u64,
    /// 리스가 이만큼 끊기면 이 노드가 스스로 HA VM을 끈다(초, `[ha]`의 실제 값). 계획 51 전 노드는 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fence_after_secs: Option<u64>,
}

/// 리스를 잃은 노드가 HA VM을 끄는 방법
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Fencing {
    /// opld가 HA VM을 끄고, opld가 멈추면 watchdog가 노드를 재시작한다.
    Watchdog,
    /// opld가 HA VM을 끄는 것만 한다(시험·개발용).
    Process,
}

/// 모든 노드(위트니스·관찰 노드 포함)가 기능 `feature`([`FEATURES`])를 알린다. 노드 목록이 비면(읽지 못함) 아니라고
/// 본다.
pub fn all_have(nodes: &[Node], feature: &str) -> bool {
    !nodes.is_empty()
        && nodes
            .iter()
            .all(|n| n.status.features.iter().any(|f| f == feature))
}

/// HA 가능 노드: 위트니스가 아니고 펜싱이 켜진 노드. HA VM은 이런 노드에서만 돈다.
pub fn ha_capable(node: &Node) -> bool {
    !node.spec.witness && node.status.ha.is_some()
}

/// 한 노드에서 본 스토리지 풀 상태
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct PoolState {
    /// 이 상태를 적을 때의 풀 id. 같은 이름으로 다시 만든 풀에 옛 상태를 쓰지 않게, 쓰는 쪽은 이 값이
    /// 풀 id와 같을 때만 믿는다. 이 필드 전의 상태는 nil이다.
    pub pool_id: Uuid,
    /// 이 노드에서 풀에 볼륨을 만들고 VM 디스크로 쓸 수 있는지
    pub ready: bool,
    /// 준비되지 않은 이유(예: 마운트 실패 메시지)
    pub error: Option<String>,
    pub total_bytes: u64,
    pub available_bytes: u64,
    /// 풀이 놓인 파일시스템·장치(노드 안에서만 뜻이 있다): dir 풀은 풀 경로의 `st_dev`(`dev:64768`), LVM-thin은
    /// `lvm-thin:{vg}/{thinpool}`, ZFS는 `zfs:{dataset}`. 같은 값의 로컬 풀은 디스크 하나를 나눠 쓴다(`GET /capacity`가 한
    /// 번만 센다). 준비되지 않았거나 이 칸 전의 노드면 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub device: Option<String>,
    /// 풀 자체가 쓴 바이트: dir 풀은 풀 디렉터리 아래 파일의 할당 블록 합(5분마다 잰다 — 64 MiB·1 % 넘게 바뀌어야 다시
    /// 쓴다), LVM-thin·ZFS는 `total − available`. 아직 재지 않았거나 이 칸 전의 노드면 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub data_bytes: Option<u64>,
    /// RBD·CephFS 풀이 놓인 Ceph 클러스터의 fsid(`ceph fsid`, 계획 90 §8.4 — 같은 저장소 판정의 정체). 노드가 풀을 확인할 때
    /// 읽는다. 둘 다 아니거나 읽지 못했으면 없고 쓰지 않는다(옛 노드는 이 칸을 버린다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub ceph_fsid: Option<String>,
    /// iSCSI 공유 LVM 풀의 이 노드 쪽(계획 91 §4.2): 이니시에이터 이름과 그 타깃의 세션 수. iSCSI가 아니면 없고 쓰지 않는다
    /// (옛 노드는 이 칸을 버린다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub iscsi: Option<IscsiState>,
    /// NVMe/TCP 공유 LVM 풀의 이 노드 쪽(계획 181): 호스트 NQN과 포털마다의 연결. NVMe가 아니면 없고 쓰지 않는다(옛 노드는 이
    /// 칸을 버린다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub nvme: Option<NvmeState>,
    /// 공유 LVM 풀의 VG 정체와 이 노드의 sanlock host_id(계획 91-4 §9.2 — 같은 저장소 판정·host_id 겹침 검사). 노드가 풀을
    /// 확인할 때 `vgs`·`lvmconfig`로 읽는다. 공유 LVM이 아니거나 읽지 못했으면 없고 쓰지 않는다(옛 노드는 이 칸을 버린다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub shared_vg: Option<SharedVgState>,
    /// 따로 접속하지 않는 공유 LVM 풀의 FC 경로(계획 189 — 포트·대상 순). 사라진 경로도 그 포트나 대상이 끊긴 동안은 `down`으로
    /// 남는다. FC가 아니면 쓰지 않는다(옛 노드는 이 칸을 버린다).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub fc: Vec<FcPath>,
    /// 파일 풀의 가져오기 폴더 `<풀 루트>/import/`에 운영자가 넣은 파일(계획 97 — 이름 순, 최대 [`MAX_IMPORT_FILES`]). 비었거나
    /// 파일 풀이 아니면 쓰지 않는다(옛 노드는 이 칸을 버린다).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub import_files: Vec<PoolImportFile>,
}

/// 파일 풀의 가져오기 폴더 이름(풀 루트 아래)
pub const IMPORT_DIR: &str = "import";
/// 풀 하나의 가져오기 폴더에서 알리는 파일 수 상한
pub const MAX_IMPORT_FILES: usize = 200;

/// 가져오기 폴더의 파일 하나(계획 97)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PoolImportFile {
    /// 폴더 안 파일 이름(`/` 없음)
    pub name: String,
    pub size_bytes: u64,
    /// 고친 시각(유닉스 밀리초)
    pub modified_ms: u64,
    /// 머리로 알아본 형식
    pub format: ImportFileFormat,
}

/// 가져오기 폴더 파일의 알아본 형식. `unknown`은 가져올 때 원본 형식을 주어야 한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ImportFileFormat {
    Qcow2,
    Vmdk,
    Raw,
    Iso,
    Unknown,
}

/// 노드의 iSCSI 로그인 상태(계획 91)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct IscsiState {
    /// 이 노드의 이니시에이터 이름(`/etc/iscsi/initiatorname.iscsi`의 `InitiatorName=` — 타깃 ACL에 넣는다). 읽지 못했으면 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub initiator: Option<String>,
    /// 그 타깃에 로그인된 세션 수(포털마다 하나)
    pub sessions: u32,
}

/// 노드가 공유 볼륨 그룹(lvmlockd)을 쓸 준비가 되었는지(계획 181)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct SanNodeState {
    /// LVM이 lvmlockd를 쓰게 되어 있고 lvmlockd가 돈다. 아니면 `san-prepare` Task로 준비한다.
    pub locking: bool,
    /// 이 노드의 sanlock host_id(`local/host_id`, 1~2000). 정하지 않았으면 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub host_id: Option<u16>,
    /// 이 노드의 FC HBA 포트(계획 189 — WWPN 순, [`MAX_FC_PORTS`]개까지). 없으면 쓰지 않는다. 오류 계수처럼 늘 바뀌는 값은 넣지
    /// 않는다(지표로 낸다).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub fc: Vec<FcPort>,
}

/// 노드 하나가 알리는 FC 포트 수 상한
pub const MAX_FC_PORTS: usize = 16;
/// 포트 하나가 알리는 대상 수 상한
pub const MAX_FC_TARGETS: usize = 64;
/// 풀마다 적는 FC 경로 수(끊긴 채 기억하는 것 포함). 노드 상태는 Raft로 복제된다.
pub const MAX_FC_PATHS: usize = 256;

/// FC HBA 포트 하나(계획 189)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FcPort {
    /// 스위치의 조닝과 배열의 호스트에 넣을 이름(`50:01:43:80:…`)
    pub wwpn: String,
    pub wwnn: String,
    pub state: FcPortState,
    /// 커널이 알린 링크 속도(`32 Gbit`). 링크가 없으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub speed: Option<String>,
    /// 이 포트가 보는 배열의 포트(WWPN 순, [`MAX_FC_TARGETS`]개까지)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub targets: Vec<FcTarget>,
    /// 대상이 더 있으나 잘랐다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub truncated: bool,
    /// 링크가 있던 적이 있다. 케이블을 꽂은 적 없는 포트는 경보 `node_fc_port_down`이 울리지 않는다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub seen_online: bool,
}

impl FcPort {
    /// 켜져 있던 링크가 끊겼는지. 고장 난 HBA의 상태(`Error`)는 [`FcPortState::Other`]다.
    pub fn is_lost(&self) -> bool {
        self.seen_online && self.state != FcPortState::Online
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum FcPortState {
    Online,
    /// 케이블이나 스위치 포트가 끊겼다.
    Linkdown,
    Offline,
    Other,
}

/// FC 포트가 보는 배열의 포트 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FcTarget {
    pub wwpn: String,
    pub state: FcTargetState,
    /// NVMe/FC를 말한다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub nvme: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum FcTargetState {
    Online,
    /// 방금 끊겨 커널이 돌아오기를 기다린다.
    Blocked,
    /// 끊겼다.
    Lost,
}

/// 이 노드의 FC 포트에서 배열의 포트로 가는 경로 하나(계획 189). LUN이 여럿이면 가장 나쁜 상태다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct FcPath {
    /// 이 노드의 포트(WWPN)
    pub port: String,
    /// 배열의 포트(WWPN)
    pub target: String,
    pub state: SanPathState,
    /// 끊긴 채로 두기로 한 경로(`accept-paths`): 끊긴 것으로 세지 않는다. 다시 살아나면 지워진다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub accepted: bool,
}

impl FcPath {
    /// 끊겼고 관리자가 받아들이지 않았다.
    pub fn is_missing(&self) -> bool {
        self.state != SanPathState::Live && !self.accepted
    }
}

/// 노드의 NVMe/TCP 연결 상태(계획 181)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct NvmeState {
    /// 이 노드의 호스트 NQN(`/etc/nvme/hostnqn` — 배열의 허용 목록에 넣는다). 읽지 못했으면 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub host_nqn: Option<String>,
    /// 풀에 적은 포털마다 하나(적은 차례)
    pub paths: Vec<SanPath>,
}

/// 스토리지로 가는 경로 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SanPath {
    pub portal: String,
    pub state: SanPathState,
}

/// 뒤로 갈수록 나쁘다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SanPathState {
    Live,
    /// 커널이 붙는 중이거나 끊긴 뒤 다시 붙는 중
    Connecting,
    /// 연결이 없다
    Down,
}

/// 한 노드에서 본 공유 VG(계획 91-4 §9.2)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SharedVgState {
    /// VG UUID(`vgs -o vg_uuid` 그대로 — 대소문자 구분). 같은 VG를 보는 모든 호스트에서 같다.
    pub uuid: String,
    /// 잠금 종류(`vg_lock_type`): `sanlock`·`dlm`
    pub lock_type: String,
    /// 이 노드의 lvmlockd host_id(`lvmconfig local/host_id`, 1~2000). 같은 sanlock VG를 보는 모든 호스트에서 달라야 한다.
    /// 읽지 못했으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub host_id: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BridgeInfo {
    pub name: String,
    /// VLAN-aware 브리지(`vlan_filtering 1`)인지. VLAN 태그를 쓰는 네트워크에 필요하다.
    pub vlan_filtering: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_have_needs_every_node_and_at_least_one() {
        let node = |features: &[&str]| {
            let mut n: Node = Resource::new(
                "n",
                NodeSpec {
                    folder: None,
                    sdn: None,
                    host_resources: None,
                    address: "a".into(),
                    maintenance: false,
                    witness: false,
                    roles: None,
                    gpu: None,
                },
            );
            n.status.features = features.iter().map(|f| f.to_string()).collect();
            n
        };
        assert!(!all_have(&[], HOTPLUG));
        assert!(all_have(&[node(&[PLACEMENT, HOTPLUG])], HOTPLUG));
        assert!(!all_have(&[node(&[HOTPLUG]), node(&[PLACEMENT])], HOTPLUG));
        assert!(all_have(&[node(&[HOTPLUG]), node(&[HOTPLUG])], HOTPLUG));
    }

    #[test]
    fn spec_defaults_maintenance_and_status_defaults() {
        let spec: NodeSpec =
            serde_json::from_value(serde_json::json!({ "address": "10.0.0.1:8006" })).unwrap();
        assert!(!spec.maintenance);
        assert!(!spec.witness);
        let witness: NodeSpec = serde_json::from_value(
            serde_json::json!({ "address": "10.0.0.1:8006", "witness": true }),
        )
        .unwrap();
        assert!(witness.witness);
        let status: NodeStatus = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(status, NodeStatus::default());
        assert_eq!(status.ha, None);
    }

    #[test]
    fn roles_default_to_api_unless_witness_and_are_omitted_when_unset() {
        let spec: NodeSpec =
            serde_json::from_value(serde_json::json!({ "address": "10.0.0.1:8006" })).unwrap();
        assert_eq!(spec.roles, None);
        assert_eq!(spec.roles(), [NodeRole::Api]);
        assert!(spec.is_api());
        // 기본이면 쓰지 않는다(옛 노드가 읽을 수 있게).
        let json = serde_json::to_value(&spec).unwrap();
        assert!(json.get("roles").is_none(), "{json}");
        let witness = NodeSpec {
            witness: true,
            ..spec.clone()
        };
        assert!(witness.roles().is_empty());
        assert!(!witness.is_api());

        let none = NodeSpec {
            roles: Some(vec![]),
            ..spec.clone()
        };
        assert!(!none.is_api());
        let json = serde_json::to_value(&none).unwrap();
        assert_eq!(json["roles"], serde_json::json!([]));
        let api: NodeSpec = serde_json::from_value(
            serde_json::json!({ "address": "10.0.0.1:8006", "roles": ["api"] }),
        )
        .unwrap();
        assert_eq!(api.roles, Some(vec![NodeRole::Api]));
        assert!(api.is_api());
        // 위트니스는 `api`를 적어도 API 노드가 아니다.
        assert!(
            !NodeSpec {
                witness: true,
                ..api
            }
            .is_api()
        );
        assert!(
            serde_json::from_value::<NodeSpec>(
                serde_json::json!({ "address": "a", "roles": ["observer"] })
            )
            .is_err()
        );
    }

    #[test]
    fn status_ha_round_trips_and_is_omitted_when_off() {
        let off = serde_json::to_value(NodeStatus::default()).unwrap();
        assert!(off.get("ha").is_none(), "{off}");
        let status = NodeStatus {
            ha: Some(NodeHa {
                fencing: Fencing::Watchdog,
                recover_after_secs: 65,
                fence_after_secs: None,
            }),
            ..Default::default()
        };
        // 옛 노드의 기록(`fence_after_secs` 없음)은 그대로 쓰고 읽는다.
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(
            json["ha"],
            serde_json::json!({ "fencing": "watchdog", "recover_after_secs": 65 })
        );
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), status);
        let mut status = status;
        status.ha = Some(NodeHa {
            fencing: Fencing::Watchdog,
            recover_after_secs: 22,
            fence_after_secs: Some(10),
        });
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(
            json["ha"],
            serde_json::json!({ "fencing": "watchdog", "recover_after_secs": 22, "fence_after_secs": 10 })
        );
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), status);
        assert_eq!(
            serde_json::to_value(Fencing::Process).unwrap(),
            serde_json::json!("process")
        );
    }

    #[test]
    fn status_fence_check_round_trips_and_marks_unreachable_fencing() {
        let none = serde_json::to_value(NodeStatus::default()).unwrap();
        assert!(none.get("fence_check").is_none(), "{none}");
        assert!(!NodeStatus::default().fence_unreachable());
        let ok = NodeStatus {
            fence_check: Some(FenceCheck {
                at: 7,
                by: "node2".into(),
                error: None,
            }),
            ..Default::default()
        };
        let json = serde_json::to_value(&ok).unwrap();
        assert_eq!(
            json["fence_check"],
            serde_json::json!({ "at": 7, "by": "node2" })
        );
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), ok);
        assert!(!ok.fence_unreachable());
        let mut bad = ok;
        bad.fence_check.as_mut().unwrap().error = Some("ipmi: timed out".into());
        assert!(bad.fence_unreachable());
        let json = serde_json::to_value(&bad).unwrap();
        assert_eq!(json["fence_check"]["error"], "ipmi: timed out");
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), bad);
    }

    /// 인터페이스·검사 결과가 없으면 옛 기록 그대로 쓰고 읽으며, 있으면 그대로 오간다.
    #[test]
    fn status_interfaces_and_checks_round_trip_and_are_omitted_when_empty() {
        let old = serde_json::json!({
            "online": true, "cpus": 4, "memory_mib": 8192, "hypervisor": "qemu-kvm",
            "bridges": [], "arch": null, "pools": {}
        });
        let status: NodeStatus = serde_json::from_value(old.clone()).unwrap();
        assert!(status.interfaces.is_empty() && status.checks.is_empty());
        assert_eq!(serde_json::to_value(&status).unwrap(), old);

        let status = NodeStatus {
            interfaces: vec![
                NodeInterface {
                    mtu: None,
                    parent: None,
                    vlan_id: None,
                    lldp: None,
                    admin_up: None,
                    name: "bond0".into(),
                    kind: InterfaceKind::Bond,
                    state: "up".into(),
                    carrier: Some(true),
                    speed_mbps: Some(10000),
                    mac: Some("52:54:00:12:34:56".into()),
                    master: Some("br0".into()),
                    addresses: vec![],
                    bond: Some(BondStatus {
                        mode: "802.3ad".into(),
                        state: BondState::Degraded,
                        ports: vec![
                            BondPort {
                                name: "eno1".into(),
                                state: PortState::Up,
                                speed_mbps: Some(10000),
                                aggregator: Some(1),
                            },
                            BondPort {
                                name: "eno2".into(),
                                state: PortState::LacpMismatch,
                                speed_mbps: None,
                                aggregator: Some(2),
                            },
                        ],
                    }),
                },
                NodeInterface {
                    mtu: None,
                    parent: None,
                    vlan_id: None,
                    lldp: None,
                    admin_up: None,
                    name: "eno3".into(),
                    kind: InterfaceKind::Ethernet,
                    state: "down".into(),
                    carrier: None,
                    speed_mbps: None,
                    mac: None,
                    master: None,
                    addresses: vec!["10.0.0.5/24".into()],
                    bond: None,
                },
            ],
            checks: vec![
                CheckReport::new("stor", CheckState::Ok, None, None),
                CheckReport::new(
                    "vmnet",
                    CheckState::Failing,
                    Some("no carrier".into()),
                    Some(9),
                ),
                CheckReport::new("cluster-link-1", CheckState::Failing, None, Some(8)),
                CheckReport::new("nfs", CheckState::Degraded, None, Some(7)),
            ],
            ..Default::default()
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(
            json["interfaces"][0]["bond"]["ports"][1],
            serde_json::json!({ "name": "eno2", "state": "lacp_mismatch", "aggregator": 2 })
        );
        assert_eq!(json["interfaces"][0]["bond"]["state"], "degraded");
        assert_eq!(
            json["interfaces"][1],
            serde_json::json!({ "name": "eno3", "kind": "ethernet", "state": "down",
                                "addresses": ["10.0.0.5/24"] })
        );
        assert_eq!(
            json["checks"][0],
            serde_json::json!({ "name": "stor", "state": "ok" })
        );
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), status);
        assert_eq!(status.failing_checks(), ["vmnet", "cluster-link-1"]);
        assert!(NodeStatus::default().failing_checks().is_empty());
        assert_eq!(
            serde_json::to_value(PortState::SpeedMismatch).unwrap(),
            "speed_mismatch"
        );
    }

    /// 계획 75: MTU·아래 장치·VLAN id·LLDP가 없으면 옛 인터페이스 JSON이 바이트까지 같고, 있으면 그대로 오간다.
    #[test]
    fn interface_link_fields_round_trip_and_old_json_is_unchanged() {
        let old =
            r#"{"name":"eno1.100","kind":"vlan","state":"up","carrier":true,"master":"vmbr100"}"#;
        let i: NodeInterface = serde_json::from_str(old).unwrap();
        assert_eq!(
            (i.mtu, &i.parent, i.vlan_id, &i.lldp),
            (None, &None, None, &None)
        );
        assert_eq!(serde_json::to_string(&i).unwrap(), old);
        let i = NodeInterface {
            mtu: Some(9000),
            parent: Some("eno1".into()),
            vlan_id: Some(100),
            lldp: Some(LldpNeighbor {
                chassis_name: Some("tor-a".into()),
                port_id: Some("Gi1/0/12".into()),
                ..Default::default()
            }),
            ..i
        };
        let json = serde_json::to_value(&i).unwrap();
        assert_eq!(json["mtu"], 9000);
        assert_eq!(json["parent"], "eno1");
        assert_eq!(json["vlan_id"], 100);
        assert_eq!(
            json["lldp"],
            serde_json::json!({ "chassis_name": "tor-a", "port_id": "Gi1/0/12" })
        );
        assert_eq!(serde_json::from_value::<NodeInterface>(json).unwrap(), i);
        // 칸이 빈 이웃은 `{}`이다.
        assert_eq!(
            serde_json::to_value(LldpNeighbor::default()).unwrap(),
            serde_json::json!({})
        );
    }

    /// 뒤 버전이 더한 본딩·포트 상태는 `unknown`으로 읽는다(노드 상태 읽기를 깨지 않게).
    #[test]
    fn unknown_bond_and_port_states_read_as_unknown() {
        let bond: BondStatus = serde_json::from_value(serde_json::json!({
            "mode": "802.3ad", "state": "flapping",
            "ports": [{ "name": "eno1", "state": "churned" }, { "name": "eno2", "state": "up" }]
        }))
        .unwrap();
        assert_eq!(bond.state, BondState::Unknown);
        assert_eq!(bond.ports[0].state, PortState::Unknown);
        assert_eq!(bond.ports[1].state, PortState::Up);
    }

    /// 뒤 버전이 더한 인터페이스 종류는 `other`로 읽는다.
    #[test]
    fn unknown_interface_kinds_read_as_other() {
        let i: NodeInterface = serde_json::from_value(
            serde_json::json!({ "name": "wg0", "kind": "wireguard", "state": "unknown" }),
        )
        .unwrap();
        assert_eq!(i.kind, InterfaceKind::Other);
    }

    #[test]
    fn status_underlay_round_trips_and_is_omitted_when_none() {
        let none = serde_json::to_value(NodeStatus::default()).unwrap();
        assert!(none.get("underlay").is_none(), "{none}");
        for ip in ["10.0.0.11", "fd00::11"] {
            let status = NodeStatus {
                underlay: Some(ip.parse().unwrap()),
                ..Default::default()
            };
            let json = serde_json::to_value(&status).unwrap();
            assert_eq!(json["underlay"], ip);
            assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), status);
        }
    }

    #[test]
    fn status_firewall_round_trips_and_is_omitted_when_false() {
        let none = serde_json::to_value(NodeStatus::default()).unwrap();
        assert!(none.get("firewall").is_none(), "{none}");
        let status = NodeStatus {
            firewall: true,
            ..Default::default()
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["firewall"], true);
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), status);
    }

    #[test]
    fn status_version_round_trips_and_is_omitted_when_none() {
        let none = serde_json::to_value(NodeStatus::default()).unwrap();
        assert!(none.get("version").is_none(), "{none}");
        let status = NodeStatus {
            version: Some("0.2.0~ci7".into()),
            ..Default::default()
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["version"], "0.2.0~ci7");
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), status);
    }

    #[test]
    fn status_updates_round_trip_and_are_omitted_when_none() {
        let none = serde_json::to_value(NodeStatus::default()).unwrap();
        assert!(none.get("updates").is_none(), "{none}");
        // 켜졌지만 아직 확인하지 않은 노드
        let status = NodeStatus {
            updates: Some(NodeUpdates::default()),
            ..Default::default()
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(
            json["updates"],
            serde_json::json!({ "checked_at": null, "packages": [], "error": null })
        );
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), status);
        let status = NodeStatus {
            updates: Some(NodeUpdates {
                checked_at: Some(1_793_000_000),
                packages: vec![
                    PackageUpdate {
                        name: "orbivisor".into(),
                        current: Some("0.2.0".into()),
                        candidate: "0.2.1".into(),
                    },
                    PackageUpdate {
                        name: "libnew1".into(),
                        current: None,
                        candidate: "1.0-1".into(),
                    },
                ],
                truncated: true,
                error: None,
            }),
            ..Default::default()
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["updates"]["truncated"], true);
        assert_eq!(
            json["updates"]["packages"][1],
            serde_json::json!({ "name": "libnew1", "current": null, "candidate": "1.0-1" })
        );
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), status);
    }

    #[test]
    fn status_features_round_trip_and_are_omitted_when_empty() {
        let none = serde_json::to_value(NodeStatus::default()).unwrap();
        assert!(none.get("features").is_none(), "{none}");
        let status = NodeStatus {
            features: FEATURES.iter().map(|f| f.to_string()).collect(),
            ..Default::default()
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(
            json["features"],
            serde_json::Value::from(vec![
                "node-drain",
                "incremental-backup",
                "incremental-replication",
                "storage-migration",
                "metrics",
                "node-roles",
                "shared-sessions",
                "vip",
                "lease-liveness",
                "voter-limit",
                "observer",
                "multi-link",
                "ha-placement",
                "fast-ha",
                "ha-checks",
                "placement",
                "hotplug",
                "node-replication",
                "ceph-setup",
                "install-media",
                "templates",
                "vtpm",
                "guest-agent",
                "metrics-history",
                "notifications",
                "folders",
                "two-factor",
                "cpu-models",
                "numa",
                "sdn",
                "sdn-routing",
                "sdn-services",
                "backup-store",
                "file-restore",
                "vm-check",
                "vmware-migrate",
                "vm-export",
                "declarative",
                "config-history",
                "acme",
                "orbivisor-layout",
                "operator-dashboard",
                "link-alerts",
                "restore-remap",
                "dr-plans",
                "chunked-uploads",
                "backup-locks",
                "store-recover",
                "backup-suspicion",
                "vm-metrics-list",
                "alert-safety",
                "ovn-ca",
                "capacity-forecast",
                "folder-workspaces",
                "rule-builder",
                "hardware-health",
                "ai-assistant",
                "metering",
                "overcommit",
                "disk-ids",
                "disk-attach",
                "volume-snapshots",
                "k8s-integration",
                "sg-remote-group",
                "sg-audit",
                "flow-observe",
                "flow-suggestions",
                "guest-os",
                "fleet-view",
                "fleet-migrate",
                "ai-create-draft",
                "iscsi-chap",
                "lvm-shared-qcow2",
                "lvm-shared-identity",
                "sdn-builtin",
                "power-metrics",
                "dpm",
                "usage-energy",
                "gpu",
                "deploy-gpus",
                "gpu-default-policy",
                "guest-tools",
                "pool-import-files",
                "folder-hosts",
                "spaces-only",
                "metrics-stream",
                "free-page-reporting",
                "disk-encryption",
                "lockdown",
                "hardened-vm",
                "host-trust",
                "confidential-vm",
                "network-zones",
                "kernel-ipam",
                "recovery-check",
                "alert-silence",
                "backup-api",
                "image-library",
                "ha-flap",
                "cluster-upgrade",
                "license-keys",
                "disk-move",
                "shared-disks",
                "api-token-policy",
                "pdu-power",
                "vm-batch",
                "ai-openai-compatible",
                "ai-mcp-server",
                "ai-mcp-client",
                "live-nic-ip",
                "nic-multiqueue",
                "ceph-lifecycle",
                "ceph-maintenance",
                "ceph-pool-policy",
                "volume-wipe",
                "audit-chain",
                "login-policy",
                "ha-live-enable",
                "ceph-pool-change",
                "ceph-crush-topology",
                "ceph-key-rotation",
                "router-policies",
                "node-logs",
                "vm-serial-log",
                "ai-log-tools",
                "nic-allowed-addresses",
                "single-voter",
                "guest-agent-update",
                "guest-tools-rerun",
                "migrate-machine-pin",
                "security-advisories",
                "state-backup",
                "restore-running-on",
                "encrypted-disk-move",
                "host-reserve",
                "guest-tools-inject",
                "audit-hardening",
                "update-bundles",
                "pdu-fence",
                "clone-snapshot",
                "lb-autoscale",
                "guest-watch-app",
                "user-prefs",
                "clone-many",
                "tpm-identity",
                "exec-watch",
                "ca-lock",
                "sealed-secrets",
                "cluster-rename",
                "ovn-pins",
                "containers",
                "container-vm",
                "vm-ft",
                "upgrade-rollback",
                "os-patching",
                "role-menus",
                "san-connect",
                "lb-metrics",
                "lb-proxy",
                "lb-tls",
                "wire-encryption",
                "port-mirror",
                "sdn-failover",
                "router-bgp",
                "evpn-zone",
                "usb-redirect",
                "memory-reclaim",
                "fc-san",
                "volume-reclaim",
                "storage-balance",
                "saml-scim",
                "ceph-fs",
                "shared-folders",
                "ceph-s3",
                "s3-buckets",
                "dr-replication",
                "recovery-proof",
                "ransomware-guard",
                "ai-remediation",
                "trust-placement",
                "snapshot-time",
            ])
        );
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), status);
    }

    /// 핫플러그 능력이 없으면(옛 노드) 쓰지 않고, 있으면 그대로 오간다. 빠진 칸은 못 함이다.
    #[test]
    fn status_hotplug_round_trips_and_is_omitted_when_unknown() {
        let none = serde_json::to_value(NodeStatus::default()).unwrap();
        assert!(none.get("hotplug").is_none(), "{none}");
        let status = NodeStatus {
            hotplug: Some(NodeHotplug {
                cpu: true,
                memory: false,
                memory_prealloc: false,
            }),
            ..Default::default()
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(
            json["hotplug"],
            serde_json::json!({ "cpu": true, "memory": false })
        );
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), status);
        let partial: NodeStatus =
            serde_json::from_value(serde_json::json!({ "hotplug": { "memory": true } })).unwrap();
        assert_eq!(
            partial.hotplug,
            Some(NodeHotplug {
                cpu: false,
                memory: true,
                memory_prealloc: false
            })
        );
    }

    #[test]
    fn status_cluster_addresses_round_trip_and_are_omitted_when_empty() {
        let none = serde_json::to_value(NodeStatus::default()).unwrap();
        assert!(none.get("cluster_addresses").is_none(), "{none}");
        // 옛 노드가 쓴 status(필드 없음)도 읽는다.
        let old: NodeStatus = serde_json::from_value(serde_json::json!({"online": true})).unwrap();
        assert!(old.cluster_addresses.is_empty());
        let status = NodeStatus {
            cluster_addresses: vec!["10.0.0.5:8007".into(), "10.1.0.5:8007".into()],
            ..Default::default()
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(
            json["cluster_addresses"],
            serde_json::json!(["10.0.0.5:8007", "10.1.0.5:8007"])
        );
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), status);
    }

    /// 종료 표시는 없으면 쓰지 않고, 얼린 노드는 `freeze` 표시가 있는 오프라인 노드뿐이다.
    #[test]
    fn status_shutdown_round_trips_and_freezes_only_offline_nodes() {
        let none = serde_json::to_value(NodeStatus::default()).unwrap();
        assert!(none.get("shutdown").is_none(), "{none}");
        let mut status = NodeStatus {
            online: true,
            shutdown: Some(NodeShutdown {
                action: ShutdownAction::Freeze,
                maintenance: false,
                at: 1_793_000_000,
            }),
            ..Default::default()
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(
            json["shutdown"],
            serde_json::json!({ "action": "freeze", "maintenance": false, "at": 1_793_000_000u64 })
        );
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), status);
        assert!(!status.frozen());
        status.online = false;
        assert!(status.frozen());
        for action in [ShutdownAction::Failover, ShutdownAction::Migrate] {
            status.shutdown = Some(NodeShutdown {
                action,
                maintenance: true,
                at: 1,
            });
            assert!(!status.frozen());
        }
        status.shutdown = None;
        assert!(!status.frozen());
        assert_eq!(
            serde_json::to_value(ShutdownAction::Migrate).unwrap(),
            "migrate"
        );
    }

    #[test]
    fn ha_capable_needs_fencing_and_no_witness() {
        let mut node: Node = Resource::new(
            "n",
            NodeSpec {
                folder: None,
                sdn: None,
                host_resources: None,
                address: "a".into(),
                maintenance: false,
                witness: false,
                roles: None,
                gpu: None,
            },
        );
        assert!(!ha_capable(&node));
        node.status.ha = Some(NodeHa {
            fencing: Fencing::Process,
            recover_after_secs: 7,
            fence_after_secs: None,
        });
        assert!(ha_capable(&node));
        node.spec.witness = true;
        assert!(!ha_capable(&node));
    }

    #[test]
    fn status_arch_is_optional() {
        // 옛 노드는 arch를 기록하지 않았다.
        let old: NodeStatus =
            serde_json::from_value(serde_json::json!({ "online": true, "cpus": 2 })).unwrap();
        assert_eq!(old.arch, None);
        assert!(old.pools.is_empty());
        let status = NodeStatus {
            arch: Some(Arch::X86_64),
            ..Default::default()
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["arch"], "x86_64");
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), status);
    }

    #[test]
    fn status_pools_round_trip() {
        let mut status = NodeStatus::default();
        status.pools.insert(
            "nas".into(),
            PoolState {
                pool_id: Uuid::now_v7(),
                ready: false,
                error: Some("mount.nfs: access denied".into()),
                total_bytes: 0,
                available_bytes: 0,
                ..Default::default()
            },
        );
        status.pools.insert(
            "local".into(),
            PoolState {
                pool_id: Uuid::now_v7(),
                ready: true,
                error: None,
                total_bytes: 100 << 30,
                available_bytes: 40 << 30,
                ..Default::default()
            },
        );
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["pools"]["local"]["ready"], true);
        assert_eq!(json["pools"]["nas"]["error"], "mount.nfs: access denied");
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), status);
    }

    #[test]
    fn pool_state_without_pool_id_reads_as_nil() {
        // pool_id를 적기 전의 상태. 어느 풀의 상태인지 모르므로 쓰는 쪽이 믿지 않는다.
        let old: PoolState = serde_json::from_value(serde_json::json!({ "ready": true })).unwrap();
        assert_eq!(old.pool_id, Uuid::nil());
        assert!(old.ready);
    }

    /// 펌웨어 능력(계획 59)이 없으면(옛 노드) 쓰지 않고, 있으면 그대로 오간다. 빠진 칸은 못 함이다.
    #[test]
    fn status_firmware_caps_round_trip_and_are_omitted_when_unknown() {
        let none = serde_json::to_value(NodeStatus::default()).unwrap();
        assert!(none.get("firmware_caps").is_none(), "{none}");
        let status = NodeStatus {
            firmware_caps: Some(FirmwareCaps {
                tpm: true,
                secure_boot: false,
            }),
            ..Default::default()
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(
            json["firmware_caps"],
            serde_json::json!({ "tpm": true, "secure_boot": false })
        );
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), status);
        let partial: NodeStatus =
            serde_json::from_value(serde_json::json!({ "firmware_caps": { "secure_boot": true } }))
                .unwrap();
        assert_eq!(
            partial.firmware_caps,
            Some(FirmwareCaps {
                tpm: false,
                secure_boot: true
            })
        );
    }

    /// SDN 상태(계획 65)가 없으면 옛 노드 상태 JSON이 바이트까지 같고, 있으면 그대로 오간다.
    #[test]
    fn status_sdn_round_trips_and_old_json_is_unchanged() {
        let old = r#"{"online":true,"cpus":8,"memory_mib":16384,"hypervisor":"qemu-kvm","bridges":[],"arch":"x86_64","pools":{},"underlay":"10.0.0.11","firewall":true,"version":"0.64.0","features":["node-drain","numa"]}"#;
        let status: NodeStatus = serde_json::from_str(old).unwrap();
        assert_eq!(status.sdn, None);
        assert_eq!(serde_json::to_string(&status).unwrap(), old);
        let status = NodeStatus {
            sdn: Some(crate::sdn::NodeSdn {
                chassis: crate::sdn::ChassisState::Configuring,
                ..Default::default()
            }),
            ..Default::default()
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["sdn"], serde_json::json!({ "chassis": "configuring" }));
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), status);
        assert!(FEATURES.contains(&SDN_BUILTIN));
        assert!(FEATURES.contains(&HOST_TRUST));
        assert!(FEATURES.contains(&CONFIDENTIAL_VM));
    }

    /// 계획 107-1: 영역·커널 IPAM은 `FEATURES` 끝에 알리고, 내장 DHCP(`kernel-dhcp`)는 Linux 노드만 덧붙여 알리므로
    /// `FEATURES`에 없다.
    #[test]
    fn network_zone_features() {
        assert_eq!(NETWORK_ZONES, "network-zones");
        assert_eq!(KERNEL_IPAM, "kernel-ipam");
        assert_eq!(KERNEL_DHCP, "kernel-dhcp");
        assert!(
            FEATURES
                .windows(2)
                .any(|w| w == [NETWORK_ZONES, KERNEL_IPAM])
        );
        assert!(!FEATURES.contains(&KERNEL_DHCP));
    }

    /// 계획 108-1: 복구 시험은 `FEATURES`에 알린다.
    #[test]
    fn recovery_check_feature() {
        assert_eq!(RECOVERY_CHECK, "recovery-check");
        assert!(FEATURES.contains(&RECOVERY_CHECK));
    }

    /// 계획 111-2: 경보 무음은 `FEATURES`에 알린다.
    #[test]
    fn alert_silence_feature() {
        assert_eq!(ALERT_SILENCE, "alert-silence");
        assert!(FEATURES.contains(&ALERT_SILENCE));
    }

    /// 계획 113: 공개 백업 API는 `FEATURES`에 알린다.
    #[test]
    fn backup_api_feature() {
        assert_eq!(BACKUP_API, "backup-api");
        assert!(FEATURES.contains(&BACKUP_API));
    }

    /// 계획 116: 이미지 라이브러리를 알린다.
    #[test]
    fn image_library_feature() {
        assert_eq!(IMAGE_LIBRARY, "image-library");
        assert!(FEATURES.contains(&IMAGE_LIBRARY));
    }

    /// 계획 117: 플랩 감지·장애 미리보기를 알린다.
    #[test]
    fn ha_flap_feature() {
        assert_eq!(HA_FLAP, "ha-flap");
        assert!(FEATURES.contains(&HA_FLAP));
    }

    /// 계획 118: 클러스터 업그레이드를 알린다.
    #[test]
    fn cluster_upgrade_feature() {
        assert_eq!(CLUSTER_UPGRADE, "cluster-upgrade");
        assert_eq!(DISK_MOVE, "disk-move");
        assert_eq!(ENCRYPTED_DISK_MOVE, "encrypted-disk-move");
        assert!(FEATURES.contains(&ENCRYPTED_DISK_MOVE));
        assert_eq!(HOST_RESERVE, "host-reserve");
        assert!(FEATURES.contains(&HOST_RESERVE));
        assert_eq!(SHARED_DISKS, "shared-disks");
        assert!(FEATURES.contains(&SHARED_DISKS));
    }

    /// 계획 119: 라이선스 키 목록을 알린다.
    #[test]
    fn license_keys_feature() {
        assert_eq!(LICENSE_KEYS, "license-keys");
        assert!(FEATURES.contains(&LICENSE_KEYS));
    }

    /// 계획 122: 토큰 정책·자동 교체를 알린다.
    #[test]
    fn api_token_policy_feature() {
        assert_eq!(API_TOKEN_POLICY, "api-token-policy");
        assert!(FEATURES.contains(&API_TOKEN_POLICY));
    }

    /// 계획 123: 스마트 PDU는 `FEATURES` 끝에 알린다.
    #[test]
    fn pdu_power_feature() {
        assert_eq!(PDU_POWER, "pdu-power");
        assert!(FEATURES.contains(&PDU_POWER));
    }

    /// 계획 124: 묶음 만들기는 `FEATURES` 끝에 알린다.
    #[test]
    fn vm_batch_feature() {
        assert_eq!(VM_BATCH, "vm-batch");
        assert!(FEATURES.contains(&VM_BATCH));
    }

    /// 계획 125: 로컬 모델·MCP 서버·MCP 클라이언트는 `FEATURES` 끝에 알린다.
    #[test]
    fn ai_local_and_mcp_features() {
        assert_eq!(AI_OPENAI_COMPATIBLE, "ai-openai-compatible");
        assert_eq!(AI_MCP_SERVER, "ai-mcp-server");
        assert_eq!(AI_MCP_CLIENT, "ai-mcp-client");
        assert!(
            FEATURES
                .windows(3)
                .any(|w| w == [AI_OPENAI_COMPATIBLE, AI_MCP_SERVER, AI_MCP_CLIENT])
        );
        assert_eq!(LIVE_NIC_IP, "live-nic-ip");
        assert!(FEATURES.contains(&LIVE_NIC_IP));
        assert_eq!(NIC_MULTIQUEUE, "nic-multiqueue");
        assert!(FEATURES.contains(&NIC_MULTIQUEUE));
    }

    /// 계획 130: Ceph 수명 관리는 `FEATURES`에 알린다.
    #[test]
    fn ceph_lifecycle_feature() {
        assert_eq!(CEPH_LIFECYCLE, "ceph-lifecycle");
        assert!(FEATURES.contains(&CEPH_LIFECYCLE));
        assert!(FEATURES.contains(&CEPH_MAINTENANCE));
        assert!(FEATURES.contains(&CEPH_POOL_POLICY));
    }

    /// 계획 127-5: 지울 때 지우기는 `FEATURES`에 알린다.
    #[test]
    fn volume_wipe_feature() {
        assert_eq!(VOLUME_WIPE, "volume-wipe");
        assert!(FEATURES.contains(&VOLUME_WIPE));
    }

    /// 계획 151: 감사 기록 강화는 `FEATURES`에 알린다.
    #[test]
    fn audit_hardening_feature() {
        assert_eq!(AUDIT_HARDENING, "audit-hardening");
        assert!(FEATURES.contains(&AUDIT_HARDENING));
    }

    /// 계획 127-1: 감사 사슬 확인은 `FEATURES`에 알리고, 닻이 없으면 옛 노드 상태 그대로다.
    #[test]
    fn audit_chain_feature_and_anchor() {
        assert_eq!(AUDIT_CHAIN, "audit-chain");
        assert!(FEATURES.contains(&AUDIT_CHAIN));
        let json = serde_json::to_value(NodeStatus::default()).unwrap();
        assert!(json.get("audit").is_none(), "{json}");
        let status = NodeStatus {
            audit: Some(crate::audit_chain::AuditAnchor {
                seq: 9,
                hash: "ab".into(),
                oldest_seq: Some(4),
                at: 1,
                checked_at: 2,
                broken: None,
                key: None,
                failing: None,
                retention: None,
            }),
            ..Default::default()
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(
            json["audit"],
            serde_json::json!({"seq": 9, "hash": "ab", "oldest_seq": 4, "at": 1, "checked_at": 2})
        );
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), status);
    }

    /// 계획 127: 로그인 정책(비밀번호·세션·경고문)은 `FEATURES`에 알린다.
    #[test]
    fn login_policy_feature() {
        assert_eq!(LOGIN_POLICY, "login-policy");
        assert!(FEATURES.contains(&LOGIN_POLICY));
    }

    /// 계획 135: 켜진 VM의 HA 켜기는 `FEATURES`에 알린다.
    #[test]
    fn ha_live_enable_feature() {
        assert_eq!(HA_LIVE_ENABLE, "ha-live-enable");
        assert!(FEATURES.contains(&HA_LIVE_ENABLE));
    }

    /// 계획 131: 풀 정책 바꾸기와 CRUSH 계층은 `FEATURES`에 알린다.
    #[test]
    fn ceph_131_features() {
        assert_eq!(CEPH_POOL_CHANGE, "ceph-pool-change");
        assert_eq!(CEPH_CRUSH_TOPOLOGY, "ceph-crush-topology");
        assert!(FEATURES.contains(&CEPH_POOL_CHANGE));
        assert!(FEATURES.contains(&CEPH_CRUSH_TOPOLOGY));
        assert_eq!(CEPH_KEY_ROTATION, "ceph-key-rotation");
        assert!(FEATURES.contains(&CEPH_KEY_ROTATION));
        assert_eq!(NODE_LOGS, "node-logs");
        assert!(FEATURES.contains(&NODE_LOGS));
        // 계획 138-2: VM 로그
        assert_eq!(VM_SERIAL_LOG, "vm-serial-log");
        assert!(FEATURES.contains(&VM_SERIAL_LOG));
        // 계획 138-4: 도우미 로그 도구 묶음
        assert_eq!(AI_LOG_TOOLS, "ai-log-tools");
        assert!(FEATURES.contains(&AI_LOG_TOOLS));
    }

    /// 계획 139-2: NIC 허용 주소는 `FEATURES`에 알린다.
    #[test]
    fn nic_allowed_addresses_feature() {
        assert_eq!(NIC_ALLOWED_ADDRESSES, "nic-allowed-addresses");
        assert!(FEATURES.contains(&NIC_ALLOWED_ADDRESSES));
    }

    /// 투표 멤버 상한 1을 알린다.
    #[test]
    fn single_voter_feature() {
        assert_eq!(SINGLE_VOTER, "single-voter");
        assert!(FEATURES.contains(&SINGLE_VOTER));
    }

    /// 계획 140: 에이전트 업데이트를 알린다.
    #[test]
    fn guest_agent_update_feature() {
        assert_eq!(GUEST_AGENT_UPDATE, "guest-agent-update");
        assert!(FEATURES.contains(&GUEST_AGENT_UPDATE));
    }

    /// 계획 141: 다시 깔기 표를 알린다.
    #[test]
    fn guest_tools_rerun_feature() {
        assert_eq!(GUEST_TOOLS_RERUN, "guest-tools-rerun");
        assert!(FEATURES.contains(&GUEST_TOOLS_RERUN));
    }

    /// 계획 143-4: QEMU 판 사이 라이브 이동을 알린다.
    #[test]
    fn migrate_machine_pin_feature() {
        assert_eq!(MIGRATE_MACHINE_PIN, "migrate-machine-pin");
        assert!(FEATURES.contains(&MIGRATE_MACHINE_PIN));
    }

    /// 계획 143-5b: 권고 파일 가져오기와 경보 조건을 알린다.
    #[test]
    fn security_advisories_feature() {
        assert_eq!(SECURITY_ADVISORIES, "security-advisories");
        assert!(FEATURES.contains(&SECURITY_ADVISORIES));
    }

    /// 계획 143: 상태 백업을 알린다.
    #[test]
    fn state_backup_feature() {
        assert_eq!(STATE_BACKUP, "state-backup");
        assert!(FEATURES.contains(&STATE_BACKUP));
    }

    /// 계획 107-1: 내장 DHCP 상태가 없으면 옛 노드 상태 그대로, 있으면 왕복한다(오류가 없으면 쓰지 않는다).
    #[test]
    fn dhcp_status_is_optional() {
        let old = NodeStatus::default();
        let json = serde_json::to_value(&old).unwrap();
        assert!(json.get("dhcp").is_none(), "{json}");
        let status = NodeStatus {
            dhcp: Some(DhcpStatus {
                serving: 3,
                errors: Vec::new(),
            }),
            ..Default::default()
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["dhcp"], serde_json::json!({ "serving": 3 }));
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), status);
        let failing = DhcpStatus {
            serving: 1,
            errors: vec!["op0123456789n0: permission denied".into()],
        };
        let json = serde_json::to_value(&failing).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "serving": 1, "errors": ["op0123456789n0: permission denied"] })
        );
        assert_eq!(serde_json::from_value::<DhcpStatus>(json).unwrap(), failing);
        assert_eq!(
            serde_json::from_value::<DhcpStatus>(serde_json::json!({})).unwrap(),
            DhcpStatus::default()
        );
    }

    /// 계획 91-4: 공유 VG 칸이 없으면 옛 풀 상태 JSON이 바이트까지 같고, 있으면 그대로 오간다(host_id는 모르면 빠짐).
    #[test]
    fn pool_state_shared_vg_is_optional() {
        let old = r#"{"pool_id":"00000000-0000-0000-0000-000000000000","ready":true,"error":null,"total_bytes":10,"available_bytes":5}"#;
        let state: PoolState = serde_json::from_str(old).unwrap();
        assert_eq!(state.shared_vg, None);
        assert_eq!(serde_json::to_string(&state).unwrap(), old);
        let state = PoolState {
            shared_vg: Some(SharedVgState {
                uuid: "Ab1cD2-eF3g".into(),
                lock_type: "sanlock".into(),
                host_id: Some(7),
            }),
            ..Default::default()
        };
        let json = serde_json::to_value(&state).unwrap();
        assert_eq!(
            json["shared_vg"],
            serde_json::json!({ "uuid": "Ab1cD2-eF3g", "lock_type": "sanlock", "host_id": 7 })
        );
        assert_eq!(serde_json::from_value::<PoolState>(json).unwrap(), state);
        let unknown: SharedVgState =
            serde_json::from_value(serde_json::json!({ "uuid": "u", "lock_type": "dlm" })).unwrap();
        assert_eq!(unknown.host_id, None);
        assert!(FEATURES.contains(&LVM_SHARED_IDENTITY));
    }

    /// 계획 80-4: VM 사용 목록을 알린다.
    #[test]
    fn vm_metrics_list_is_announced() {
        assert_eq!(VM_METRICS_LIST, "vm-metrics-list");
        assert!(FEATURES.contains(&VM_METRICS_LIST));
    }

    /// 계획 77-8: 조각 업로드를 알린다.
    #[test]
    fn chunked_uploads_are_announced() {
        assert_eq!(CHUNKED_UPLOADS, "chunked-uploads");
        assert!(FEATURES.contains(&CHUNKED_UPLOADS));
    }

    /// 계획 78: 백업 잠금(2단계)·시점 되돌리기(3단계)·의심 백업 탐지(4단계)는 API가 된 단계에서 알린다.
    #[test]
    fn ransomware_features_are_announced_when_done() {
        assert_eq!(BACKUP_LOCKS, "backup-locks");
        assert_eq!(BACKUP_SUSPICION, "backup-suspicion");
        assert_eq!(STORE_RECOVER, "store-recover");
        for f in [BACKUP_LOCKS, STORE_RECOVER, BACKUP_SUSPICION] {
            assert!(FEATURES.contains(&f), "{f}");
        }
    }

    /// 계획 76: 복원 맵(2단계)과 복구 계획(4단계 — API·엔진)을 알린다.
    #[test]
    fn dr_features_are_announced() {
        assert_eq!(DR_PLANS, "dr-plans");
        assert_eq!(RESTORE_REMAP, "restore-remap");
        assert!(FEATURES.contains(&DR_PLANS));
        assert!(FEATURES.contains(&RESTORE_REMAP));
    }

    /// 계획 69: 파일 복원 도우미가 없으면(옛 노드·이미지 없음) 쓰지 않아 옛 노드 상태 JSON이 바이트까지 같다.
    #[test]
    fn status_file_restore_is_written_only_when_reported() {
        let old = r#"{"online":true,"cpus":8,"memory_mib":16384,"hypervisor":"qemu-tcg","bridges":[],"arch":"aarch64","pools":{},"features":["backup-store"]}"#;
        let status: NodeStatus = serde_json::from_str(old).unwrap();
        assert!(status.file_restore.is_none());
        assert_eq!(serde_json::to_string(&status).unwrap(), old);
        let status = NodeStatus {
            file_restore: Some(crate::file_restore::FileRestoreNode {
                image_version: "0.69.0+3f2a".into(),
                arch: Arch::Aarch64,
                accel: "tcg".into(),
                sessions: 1,
                max_sessions: 4,
            }),
            ..status
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(
            json["file_restore"],
            serde_json::json!({ "image_version": "0.69.0+3f2a", "arch": "aarch64", "accel": "tcg", "sessions": 1,
                                "max_sessions": 4 })
        );
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), status);
    }

    /// 계획 68: 저장소 닿음 보고가 없으면(옛 노드) 쓰지 않아 옛 노드 상태 JSON이 바이트까지 같다.
    #[test]
    fn status_backup_stores_are_written_only_when_reported() {
        let old = r#"{"online":true,"cpus":8,"memory_mib":16384,"hypervisor":"qemu-kvm","bridges":[],"arch":"x86_64","pools":{},"firewall":true,"features":["sdn"],"qos":true}"#;
        let status: NodeStatus = serde_json::from_str(old).unwrap();
        assert!(status.backup_stores.is_empty());
        assert_eq!(serde_json::to_string(&status).unwrap(), old);
        let store = uuid::Uuid::now_v7();
        let status = NodeStatus {
            backup_stores: vec![crate::backup_store::NodeStoreState {
                store,
                ok: false,
                error: Some("connection refused".into()),
                checked_at: 1_790_000_000,
            }],
            ..status
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(
            json["backup_stores"],
            serde_json::json!([{ "store": store, "ok": false, "error": "connection refused", "checked_at": 1_790_000_000u64 }])
        );
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), status);
    }

    /// 계획 67: tc를 쓸 수 없으면(옛 노드) `qos`를 쓰지 않아 옛 노드 상태 JSON이 바이트까지 같다.
    #[test]
    fn status_qos_is_written_only_when_true() {
        let old = r#"{"online":true,"cpus":8,"memory_mib":16384,"hypervisor":"qemu-kvm","bridges":[],"arch":"x86_64","pools":{},"firewall":true,"features":["sdn"]}"#;
        let status: NodeStatus = serde_json::from_str(old).unwrap();
        assert!(!status.qos);
        assert_eq!(serde_json::to_string(&status).unwrap(), old);
        let status = NodeStatus {
            qos: true,
            ..status
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["qos"], true);
        assert_eq!(serde_json::from_value::<NodeStatus>(json).unwrap(), status);
    }

    /// 계획 66: 노드 SDN 설정이 없으면 옛 노드 스펙 JSON이 바이트까지 같고, 있으면 그대로 오간다.
    #[test]
    fn spec_sdn_round_trips_and_old_json_is_unchanged() {
        let old =
            r#"{"address":"10.0.0.1:8006","maintenance":false,"witness":false,"roles":["api"]}"#;
        let spec: NodeSpec = serde_json::from_str(old).unwrap();
        assert_eq!(spec.sdn, None);
        assert_eq!(serde_json::to_string(&spec).unwrap(), old);
        let spec: NodeSpec = serde_json::from_value(serde_json::json!({
            "address": "10.0.0.1:8006",
            "sdn": { "physnets": { "ext": "vmbr1" }, "gateway": 100 }
        }))
        .unwrap();
        let sdn = spec.sdn.as_ref().unwrap();
        assert_eq!(sdn.physnets["ext"], "vmbr1");
        assert_eq!(sdn.gateway, Some(100));
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(serde_json::from_value::<NodeSpec>(json).unwrap(), spec);
        assert!(
            serde_json::from_value::<NodeSpec>(serde_json::json!({
                "address": "a", "sdn": { "bridges": {} }
            }))
            .is_err()
        );
    }
}
