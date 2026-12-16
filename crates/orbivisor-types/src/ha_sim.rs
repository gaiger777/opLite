//! 장애 미리보기(계획 117 §d, 설계 §5 "HA 미리보기")의 형식. `POST /api/v1/ha/simulate`가 리더의 실제 판단 함수(리스 나이·
//! 자기 펜싱 시간·복구 때·전원 끄기 조건·복구 대상 고르기·동시 시작·과반수)를 모의 시계로 돌린 시간 줄과 VM마다의 결과다.
//! 문장은 화면이 사건 종류로 만든다(서버는 종류와 값만). 목록은 시간 순(같은 시간이면 일어난 차례)이고 같은 입력이면 같은 답이다.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::node::{Fencing, HaProfile};

/// 어떤 장애인지(설계 §5 경우 표)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HaScenario {
    /// #1·#9 전원이 뽑힘. `back_after_secs`면 그만큼 뒤 전원이 돌아와 노드가 다시 뜬다(부팅 시간은 따로 더함).
    PowerLoss {
        node: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        back_after_secs: Option<u64>,
    },
    /// #2~#5 관리망(클러스터 링크 모두)이 끊김. `back_after_secs`면 그만큼 뒤 다시 이어짐(없으면 계속 끊김).
    LinkCut {
        node: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        back_after_secs: Option<u64>,
    },
    /// #14 클러스터 링크 하나만 끊김(다중 링크면 다른 링크로 넘어감, 하나뿐이면 #2와 같음)
    LinkOne { node: String },
    /// #6 플랩: `cut_secs` 끊김과 `gap_secs` 이어짐을 `times`번(1~20)
    Flap {
        node: String,
        cut_secs: u64,
        gap_secs: u64,
        times: u32,
    },
    /// #7 호스트 정상 재부팅(`reboot`) 또는 끄기 — 설정 `shutdown_policy`를 따름
    Shutdown { node: String, reboot: bool },
    /// #8 orbivisord만 죽음. `back_after_secs`(기본 7 — systemd RestartSec 2초 + 시작)에 다시 등록
    DaemonKill {
        node: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        back_after_secs: Option<u64>,
    },
    /// #10 스토리지망만 끊김(리스는 살아 있음 — HA 상태 검사가 있으면 그 대응)
    StorageNet { node: String },
    /// #11 VM망만 끊김(HA 상태 검사의 링크 검사가 있으면 그 대응)
    VmNet { node: String },
    /// #12·#13 클러스터가 둘로 갈라짐: `nodes`가 한쪽(나머지가 다른 쪽). `back_after_secs`면 다시 이어짐.
    Partition {
        nodes: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        back_after_secs: Option<u64>,
    },
}

/// 저장하지 않은 설정 값으로 다시 돌려 보기("바꿔 보기")
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct HaSimOverrides {
    /// 모든 HA 노드의 프로필을 이것으로(따로 적은 시간은 없다고 보고, wdmd 시간은 노드가 알린 그대로)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub profile: Option<HaProfile>,
    /// 장애 노드에 전원 끄기 펜싱(IPMI·Redfish 등)이 있다고/없다고
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub power_fencing: Option<bool>,
    /// 위트니스가 있다고(없으면 하나 더한다)/없다고(있으면 투표에서 뺀다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub witness: Option<bool>,
}

/// `POST /ha/simulate`의 몸
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct HaSimRequest {
    pub scenario: HaScenario,
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub overrides: HaSimOverrides,
    /// 볼 시간(초, 30~1800, 기본 300)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub horizon_secs: Option<u64>,
}

/// 시간 줄의 사건 종류
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum HaSimEventKind {
    /// 장애가 시작됨(`node`)
    Fault,
    /// 장애가 끝남(선·전원·데몬이 돌아옴)
    FaultEnd,
    /// 리더가 그 노드의 리스 갱신을 받지 못하기 시작함
    LeaseLost,
    /// 리스가 돌아옴(`secs` = 끊긴 시간)
    LeaseBack,
    /// 리스 끊김 기록(`node-lease-lost` — 지난 24시간에 보임, `secs`)
    LeaseLossRecorded,
    /// 노드가 리스를 `fence_after` 넘게 잃어 자기 HA VM을 끔(`vms`)
    SelfFence,
    /// 리더를 잃음(`node` = 옛 리더)
    LeaderLost,
    /// 새 리더(`node`)
    LeaderElected,
    /// 끊겼던 투표 멤버(`node`)가 더 높은 임기로 돌아와 다시 뽑기를 일으킴 — 그동안 리스 갱신이 멈추고, 새 임기의
    /// 리스 표는 비어 다시 센다(Raft pre-vote 없음)
    Reelection,
    /// 어느 쪽도 과반수가 아님 — 리더가 없음
    NoQuorum,
    /// 과반수가 돌아옴
    QuorumBack,
    /// 리더가 전원 끄기 펜싱을 시작함
    PowerOffStart,
    /// 전원이 꺼진 것을 확인함(곧바로 복구할 수 있음)
    PowerOffConfirmed,
    /// 리더가 HA VM을 다른 노드(`to`)에서 켜기로 함(`vms`)
    Recover,
    /// 놓을 노드가 없어 기다림(`vms`, `reason`)
    RecoverWaiting,
    /// 동시 시작 상한으로 다음 틱에(`vms`, `to`)
    StartQueued,
    /// VM이 켜짐(QEMU 시작 — 게스트 부팅은 따로, `node`, `vms`)
    Started,
    /// 같은 노드에서 HA VM을 다시 켬(`vms`)
    RestartSameNode,
    /// 노드가 다시 떠서 등록함
    NodeBack,
    /// 노드의 watchdog가 노드를 재시작함
    WatchdogReset,
    /// 데몬이 다시 뜸
    DaemonBack,
    /// 노드가 불안정으로 표시됨(경보 `node_unstable`, `secs` = 창 안의 끊김 수)
    Unstable,
    /// 불안정 노드의 HA VM을 미리 옮김(`vms`, `to`)
    Premigrate,
    /// 호스트 종료 정책(`reason` = 정책)으로 그 노드의 VM을 끔(`vms`)
    ShutdownPolicy,
    /// 비우기(정책 `migrate`)로 라이브 마이그레이션(`vms`, `to`)
    Migrate,
    /// HA 상태 검사가 실패를 봄(`reason` = 검사 이름)
    CheckFailed,
    /// VM이 디스크 I/O 오류로 멈추거나 밖과 끊긴 채 돎(`vms`, `reason`)
    Degraded,
    /// 다른 클러스터 링크로 넘어감(다중 링크)
    LinkFailover,
    /// 데몬 없이 HA VM이 남아(process 펜싱) 복구가 두 벌을 켤 수 있음
    DoubleRunRisk,
}

/// 시간 줄의 사건 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HaSimEvent {
    /// 장애 시작부터(초)
    pub at_secs: u64,
    pub kind: HaSimEventKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub node: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub to: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub vms: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub reason: Option<String>,
}

/// VM 하나의 결과
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum HaSimOutcome {
    /// 영향 없음
    Unaffected,
    /// 같은 노드에서 다시 켜짐
    Restarted,
    /// 다른 노드에서 다시 켜짐(HA 복구·옮기기)
    Moved,
    /// 라이브 마이그레이션으로 옮겨짐(멈춤 없음)
    Migrated,
    /// 볼 시간 끝까지 꺼져 있음(노드가 돌아오면 다시 켜짐 — HA 아닌 VM, 얼린 노드)
    Stopped,
    /// 놓을 노드가 없어 기다림
    Waiting,
    /// 돌지만 밖과 끊김(관리망·VM망) 또는 디스크 I/O 오류
    Degraded,
}

/// VM 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HaSimVm {
    pub vm: Uuid,
    pub name: String,
    pub ha: bool,
    /// 장애 전 노드
    pub node: String,
    pub outcome: HaSimOutcome,
    /// 끝 노드(바뀌었으면)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub end_node: Option<String>,
    /// 꺼져 있던 시간의 합(초, QEMU가 다시 뜰 때까지 — 게스트 부팅은 따로). 끝까지 꺼져 있으면 볼 시간 끝까지.
    pub down_secs: u64,
}

/// 계산에 쓴 노드 하나의 시간
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HaSimNode {
    pub name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub witness: bool,
    /// 펜싱(없으면 HA VM을 돌리지 않는 노드)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub fencing: Option<Fencing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub profile: Option<HaProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub fence_after_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub recover_after_secs: Option<u64>,
    /// 전원 끄기 펜싱이 있다(바꿔 보기 포함).
    pub power_fencing: bool,
    /// 클러스터 링크 수
    pub links: u32,
    /// 지금 리더
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub leader: bool,
}

/// 추정에 쓴 값(초) — 실측에 따라 다르다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HaSimAssumptions {
    /// Raft 새 리더 뽑기
    pub election_secs: u64,
    /// 돌아온 노드가 일으킨 다시 뽑기(선거 제한 시간)
    pub reelection_secs: u64,
    /// 전원 끄기와 꺼짐 확인
    pub power_off_secs: u64,
    /// 옮긴 VM의 QEMU가 뜨기까지(게스트 부팅 빼고)
    pub vm_start_secs: u64,
    /// 노드 전원이 돌아온 뒤 orbivisord가 등록하기까지
    pub node_boot_secs: u64,
    /// 정상 종료 때 게스트 ACPI 종료
    pub acpi_secs: u64,
    /// 죽은 데몬이 다시 등록하기까지(기본)
    pub daemon_restart_secs: u64,
}

/// `POST /ha/simulate`의 답
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct HaSimResponse {
    pub scenario: HaScenario,
    pub overrides: HaSimOverrides,
    pub horizon_secs: u64,
    /// 투표 멤버 수(위트니스 포함, 바꿔 보기 포함)와 과반수
    pub voters: u32,
    pub majority: u32,
    /// 장애 동안 과반수 쪽이 남는다
    pub quorum_kept: bool,
    pub nodes: Vec<HaSimNode>,
    pub events: Vec<HaSimEvent>,
    pub vms: Vec<HaSimVm>,
    /// 요청자가 볼 수 없는 VM이라 이름 없이 뺀 수
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub hidden_vms: u32,
    pub assumptions: HaSimAssumptions,
    /// 실제와 다를 수 있는 점
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub warnings: Vec<String>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl HaScenario {
    /// 장애를 넣는 노드들(갈라짐은 그 한쪽)
    pub fn nodes(&self) -> Vec<&str> {
        match self {
            Self::PowerLoss { node, .. }
            | Self::LinkCut { node, .. }
            | Self::LinkOne { node }
            | Self::Flap { node, .. }
            | Self::Shutdown { node, .. }
            | Self::DaemonKill { node, .. }
            | Self::StorageNet { node }
            | Self::VmNet { node } => vec![node.as_str()],
            Self::Partition { nodes, .. } => nodes.iter().map(String::as_str).collect(),
        }
    }
}
