//! 클러스터 업그레이드 조율(계획 118 — 설계 2026-12-17 §4 "클러스터 업그레이드").
//!
//! 업그레이드 하나는 리소스 [`ClusterUpgrade`]다. spec은 만들 때 고른 것(꾸러미 단계·다시 켜기·되돌리기·노드 차례·VM별 처리)이고,
//! status는 노드별 단계 진행과 사람의 요청(일시정지·중단·다시 시도·건너뛰기)이다. 리더의 실행기가 틱마다 관찰([`Observation`])을
//! 모아 순수 상태 기계 [`next`]에 넣고, 나온 할 일([`Action`])을 한 뒤 결과를 [`record`]로 적어 Raft에 쓴다. 상태가 모두 Raft에
//! 있으므로 리더가 바뀌면 새 리더가 그 자리에서 이어 간다(낸 Task는 id로 기록해 다시 내지 않는다).
//!
//! 노드마다: 유지보수 → 비우기 → 꾸러미 → 다시 켜기 → 건강 확인 → 유지보수 풀기 → (고르면) VM 되돌리기 → 끝. 한 단계가 실패하면
//! 그 노드에서 멈추고(`blocked`) 사람이 다시 시도·이 노드 건너뛰기·중단을 고른다.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::os_patch::OsPatchScope;
use crate::resource::{Kind, Resource, ResourceSpec};

pub type ClusterUpgrade = Resource<ClusterUpgradeSpec, ClusterUpgradeStatus>;

/// 다시 켜진 노드를 기다리는 한도(데몬만): 10분
pub const RESTART_TIMEOUT_MS: u64 = 10 * 60_000;
/// 재부팅한 노드를 기다리는 한도: 30분
pub const REBOOT_TIMEOUT_MS: u64 = 30 * 60_000;
/// 건강 확인을 기다리는 한도: 5분
pub const HEALTH_TIMEOUT_MS: u64 = 5 * 60_000;
/// 건강해야 하는 연속 시간
pub const HEALTHY_FOR_MS: u64 = 5_000;
/// 끝난 업그레이드를 남겨 두는 수
pub const KEEP_FINISHED: usize = 20;

/// 예상 시간 어림: apt 꾸러미 단계(초)
pub const PACKAGES_SECS: u64 = 120;
/// 예상 시간 어림: 이미 받아 둔 묶음 깔기(초)
pub const FILE_PACKAGES_SECS: u64 = 30;
/// 예상 시간 어림: 데몬 다시 켜기(초)
pub const RESTART_SECS: u64 = 30;
/// 예상 시간 어림: 재부팅(초)
pub const REBOOT_SECS: u64 = 240;
/// 예상 시간 어림: 건강 확인·유지보수(초)
pub const HEALTH_SECS: u64 = 15;
/// 예상 시간 어림: OS 패치(초)
pub const OS_PACKAGES_SECS: u64 = 300;
/// 예약한 시각에 시작하지 못하면 이 동안만 다시 해 본다. 그 뒤로는 시작하지 않는다: 새벽에 잡은 일이 낮에 시작하면 안 된다.
pub const START_WINDOW_MS: u64 = 30 * 60_000;

/// 꾸러미 단계
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum PackageStep {
    /// 노드 업데이트 Task(`node-upgrade` — `apt-get dist-upgrade`)
    #[default]
    Apt,
    /// 꾸러미는 이미 다른 방법(RPM·바이너리 복사)으로 깔았다 — 다시 켜기만 한다.
    Skip,
    /// 올린 업데이트 묶음(`bundle`, 계획 152)의 패키지를 깐다.
    File,
    /// 노드 OS의 보안 패치(`os_scope`, 계획 199). Orbivisor 자신은 올리지 않는다.
    Os,
}

/// 다시 켜기
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum RestartMode {
    /// 노드 업데이트에 커널 꾸러미가 있었으면 재부팅, 아니면 orbivisord만
    #[default]
    Auto,
    /// orbivisord만 다시 켠다(VM은 그대로 돈다).
    Daemon,
    /// 호스트를 재부팅한다.
    Reboot,
}

/// 옮길 수 없는(또는 고른) VM의 처리
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum VmAction {
    /// 라이브 마이그레이션(로컬 디스크는 복사)
    Live,
    /// 꺼서 다른 노드로 옮겨 켠다(`vm-move-cold`).
    Cold,
    /// 노드와 함께 잠깐 멈춤: 옮기지 않는다. 데몬만 다시 켜면 VM은 그대로 돌고, 재부팅이면 그동안 멈췄다 다시 켜진다.
    Stay,
    /// 그 노드를 업그레이드하지 않는다.
    Skip,
}

/// 업그레이드를 미리 보거나 만들 때 고르는 것
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct UpgradeOptions {
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub packages: PackageStep,
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub restart: RestartMode,
    /// 노드를 올린 뒤 옮겼던 VM을 원래 노드로 되돌린다.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub move_back: bool,
    /// VM(id)별 처리. 없는 VM은 옮길 수 있으면 `live`, 없으면 `stay`다.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub vm_actions: BTreeMap<Uuid, VmAction>,
    /// 사전 점검의 "노드 하나를 빼면 과반수가 없음"을 알고도 시작한다(노드가 다시 켜지는 몇 초 동안 쓰기가 멈추고, HA 리스가
    /// 끊길 수 있다).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub allow_no_quorum_margin: bool,
    /// `packages: file`에서 깔 업데이트 묶음(id 또는 이름)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub bundle: Option<String>,
    /// 묶음의 판으로 내려간다(계획 179). `packages: file`에서만 쓴다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub rollback: bool,
    /// 앞 판이 다시 쓸 때 잃는 칸(사전 점검 `rollback_lossy`)을 알고도 내려간다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub accept_loss: bool,
    /// `packages: os`의 범위
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub os_scope: Option<OsPatchScope>,
    /// 이때(유닉스 ms)까지 기다렸다가 시작한다(계획 199). 때가 되면 사전 점검을 다시 하고, 막히면 시작하지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub start_at: Option<u64>,
}

/// 업그레이드: 만들 때 고른 것과 정한 노드 차례
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ClusterUpgradeSpec {
    pub packages: PackageStep,
    pub restart: RestartMode,
    #[serde(default)]
    pub move_back: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub vm_actions: BTreeMap<Uuid, VmAction>,
    /// 노드 차례(위트니스 처음, 만들 때의 리더 마지막). 실행 중 리더가 바뀌면 리더는 남은 노드 가운데 마지막이다.
    pub nodes: Vec<UpgradeNode>,
    /// 만들 때 노드들의 판(가장 낮은 것)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub from_version: Option<String>,
    /// 노드 업데이트가 알린 새 판(apt). 모르면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub to_version: Option<String>,
    /// `packages: file`에서 깔 업데이트 묶음
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub bundle: Option<Uuid>,
    /// 앞 판으로 내려가는 것이면(계획 179). 옛 노드는 이 칸을 거절하므로 모든 노드가 `upgrade-rollback`을 알 때만 적는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub rollback: Option<RollbackSpec>,
    /// `packages: os`의 범위. 옛 노드는 이 칸을 거절하므로 모든 노드가 `os-patching`을 알 때만 적는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub os_scope: Option<OsPatchScope>,
    /// 예약한 시작 시각(유닉스 ms, 계획 199). `os_scope`처럼 모든 노드가 알 때만 적는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub start_at: Option<u64>,
    /// 예약한 것의 사전 점검을 시작할 때 다시 하므로 `allow_no_quorum_margin`을 기억한다. 예약하지 않은 것에는 적지 않는다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub allow_no_quorum_margin: bool,
}

/// 내려가는 동안 지킬 것(계획 179)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RollbackSpec {
    /// 내려갈 판이 아는 기능(그 판이 확인 때 알린 것). 끝날 때까지 이 밖의 기능은 쓰지 못한다: 앞 판이 읽지 못할 기록이 새로 생기지
    /// 않게 한다.
    pub features: Vec<String>,
    /// 잃는 칸을 알고도 내려간다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub accept_loss: bool,
}

impl ResourceSpec for ClusterUpgradeSpec {
    const KIND: Kind = Kind::ClusterUpgrade;
    type Status = ClusterUpgradeStatus;
}

/// 차례의 노드 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct UpgradeNode {
    pub node: Uuid,
    pub name: String,
    /// 이 노드는 조율하지 않는다(위트니스 — 직접 올림, VM 처리 `skip`). 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub skip: Option<String>,
}

/// 업그레이드 상태
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum UpgradeState {
    #[default]
    Running,
    /// 사람이 멈췄다. 하던 단계(돌고 있는 Task)는 끝까지 가고 다음 단계를 시작하지 않는다.
    Paused,
    /// 한 노드의 단계가 실패해 그 자리에서 멈췄다 — 다시 시도·건너뛰기·중단을 기다린다.
    Blocked,
    /// 중단하는 중: 지금 노드를 유지보수에서 풀고 끝낸다(꾸러미·다시 켜기가 이미 시작했으면 그 노드는 끝까지 한다).
    Aborting,
    Succeeded,
    Aborted,
    /// 예약한 시각(`start_at`)을 기다린다(계획 199). 아직 아무 노드도 건드리지 않았다.
    Scheduled,
}

impl UpgradeState {
    pub fn is_finished(self) -> bool {
        matches!(self, UpgradeState::Succeeded | UpgradeState::Aborted)
    }

    /// 노드를 비우고 다시 켜는 중(멈춰 있는 것도). 예약만 한 것은 다른 일을 막지 않는다.
    pub fn is_active(self) -> bool {
        !self.is_finished() && self != UpgradeState::Scheduled
    }
}

/// 노드 한 줄의 단계
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum UpgradeStep {
    #[default]
    Maintenance,
    Evacuate,
    Packages,
    Restart,
    Health,
    ExitMaintenance,
    MoveBack,
    Done,
}

/// 노드 한 줄의 상태
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum NodeState {
    #[default]
    Pending,
    Running,
    Done,
    Failed,
    Skipped,
}

/// 옮긴 VM 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MovedVm {
    pub vm: Uuid,
    /// 옮겨 간 노드
    pub to: Uuid,
}

/// 노드 한 줄의 진행
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct UpgradeNodeStatus {
    pub node: Uuid,
    pub name: String,
    pub state: NodeState,
    pub step: UpgradeStep,
    /// 이 단계의 Task(비우기·꾸러미·다시 켜기)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub task: Option<Uuid>,
    /// 되돌리기 Task들
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub tasks: Vec<Uuid>,
    /// 실패한 까닭(멈춘 단계), 건너뛴 까닭
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
    /// 되돌리기에서 옮기지 못한 VM 따위 — 멈추지 않는 알림
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub warnings: Vec<String>,
    /// 시작·끝·지금 단계 시작(유닉스 ms)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub started_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub finished_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub step_started_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub version_before: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub version_after: Option<String>,
    /// 시작할 때 이 노드가 알린 기능 — 다시 켠 뒤 줄면 건강하지 않다.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub features_before: Vec<String>,
    /// 다시 켜기 전 노드의 `started_at` — 이보다 뒤면 다시 켜졌다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub restarted_after: Option<u64>,
    /// 재부팅으로 다시 켰다.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub rebooted: bool,
    /// 비우기를 시작할 때 이 노드에서 돌던(옮길) VM
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub evacuating: Vec<Uuid>,
    /// 비우기가 옮긴 VM과 간 곳
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub moved: Vec<MovedVm>,
    /// 건강 확인이 처음 지난 때
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub healthy_since: Option<u64>,
    /// 사람이 건너뛰기를 골랐다(유지보수를 푼 뒤 `skipped`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub skipping: bool,
}

/// 사람의 결정(멈춘 노드에)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    /// 실패한 단계를 다시 한다.
    Retry,
    /// 이 노드를 건너뛴다(유지보수를 풀고 다음 노드로).
    Skip,
}

/// 업그레이드의 상태
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct ClusterUpgradeStatus {
    pub state: UpgradeState,
    pub nodes: Vec<UpgradeNodeStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub started_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub finished_at: Option<u64>,
    /// 만든 사용자
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub created_by: Option<String>,
    /// 사람의 요청: 일시정지(다음 단계 전에 멈춤)
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pause_requested: bool,
    /// 사람의 요청: 중단
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub abort_requested: bool,
    /// 사람의 요청: 멈춘 노드에 대한 결정
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub decision: Option<Decision>,
    /// 끝났을 때의 요약(감사 기록과 같은 글)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub summary: Option<String>,
    /// 예약한 시각이 되었는데 시작하지 못한 까닭(사전 점검). [`START_WINDOW_MS`] 동안 다시 해 본다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub start_error: Option<String>,
}

impl ClusterUpgradeStatus {
    /// 만들 때의 상태: 노드 줄을 차례대로, 조율하지 않는 노드는 `skipped`
    pub fn new(spec: &ClusterUpgradeSpec, now: u64, created_by: Option<String>) -> Self {
        let scheduled = spec.start_at.is_some_and(|at| at > now);
        Self {
            state: if scheduled {
                UpgradeState::Scheduled
            } else {
                UpgradeState::Running
            },
            nodes: spec
                .nodes
                .iter()
                .map(|n| UpgradeNodeStatus {
                    node: n.node,
                    name: n.name.clone(),
                    state: if n.skip.is_some() {
                        NodeState::Skipped
                    } else {
                        NodeState::Pending
                    },
                    step: if n.skip.is_some() {
                        UpgradeStep::Done
                    } else {
                        UpgradeStep::Maintenance
                    },
                    error: n.skip.clone(),
                    ..Default::default()
                })
                .collect(),
            started_at: (!scheduled).then_some(now),
            created_by,
            ..Default::default()
        }
    }

    /// 옮긴 VM 수(모든 노드)
    pub fn moved_vms(&self) -> usize {
        self.nodes.iter().map(|n| n.moved.len()).sum()
    }
}

/// 노드 하나를 본 것
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NodeSeen {
    pub online: bool,
    pub maintenance: bool,
    pub started_at: Option<u64>,
    pub version: Option<String>,
    pub features: Vec<String>,
    /// 노드 업데이트(apt)가 커널 꾸러미를 알렸다.
    pub kernel_update: bool,
    /// 설치한 OS 패치가 재부팅해야 적용된다(계획 199).
    pub reboot_required: bool,
}

/// Task 하나를 본 것
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskSeen {
    Running,
    Succeeded,
    Failed(String),
    /// 없다(청소가 지웠다 — 끝난 지 오래)
    Gone,
}

/// 실행기가 틱마다 모으는 관찰
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Observation {
    pub now: u64,
    /// 지금 리더
    pub leader: Option<Uuid>,
    /// 과반수가 살아 있고 리더가 있다.
    pub quorum: bool,
    pub nodes: BTreeMap<Uuid, NodeSeen>,
    pub tasks: BTreeMap<Uuid, TaskSeen>,
    /// 켜진 VM이 지금 도는 노드
    pub running_vms: BTreeMap<Uuid, Uuid>,
}

impl Observation {
    fn task(&self, id: Uuid) -> TaskSeen {
        self.tasks.get(&id).cloned().unwrap_or(TaskSeen::Gone)
    }
}

/// 실행기가 할 일
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// 할 일이 없다(Task·노드를 기다림).
    Wait,
    /// 예약한 시각이 됐다: 사전 점검을 다시 하고 시작한다.
    Start,
    /// 상태만 바꾼다.
    Update(Box<ClusterUpgradeStatus>),
    /// 노드 유지보수 들어가기·풀기
    Maintenance { node: Uuid, on: bool },
    /// 비우기 Task(`node-drain`)를 낸다. `vms`는 지금 그 노드에서 도는 VM(되돌리기에 쓴다).
    Drain { node: Uuid, vms: Vec<Uuid> },
    /// 꾸러미 Task(`node-upgrade`)
    Packages { node: Uuid },
    /// 다시 켜기 Task(`node-restart`). `started_at`은 지금 노드의 시작 시각이다.
    Restart {
        node: Uuid,
        reboot: bool,
        started_at: Option<u64>,
    },
    /// 옮겼던 VM을 원래 노드로 되돌리는 마이그레이션들
    MoveBack { node: Uuid, vms: Vec<Uuid> },
    /// 끝(감사 기록을 남기고 상태를 쓴다)
    Finish(Box<ClusterUpgradeStatus>),
}

/// 할 일의 결과
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActResult {
    Done,
    /// 예약한 것을 시작한다. 다시 세운 계획의 노드 줄
    Started(Vec<UpgradeNodeStatus>),
    Task(Uuid),
    Tasks(Vec<Uuid>, Vec<String>),
    Failed(String),
}

fn current(s: &ClusterUpgradeStatus) -> Option<usize> {
    s.nodes.iter().position(|n| n.state == NodeState::Running)
}

/// 다음에 올릴 노드: 기다리는 노드 가운데 차례가 앞인 것, 다만 지금 리더는 다른 노드가 남아 있으면 뒤로 미룬다.
fn pick_next(s: &ClusterUpgradeStatus, leader: Option<Uuid>) -> Option<usize> {
    let pending: Vec<usize> = s
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.state == NodeState::Pending)
        .map(|(i, _)| i)
        .collect();
    pending
        .iter()
        .copied()
        .find(|&i| Some(s.nodes[i].node) != leader)
        .or_else(|| pending.first().copied())
}

/// 노드 `i`를 실패로 두고 업그레이드를 멈춘다.
fn fail(mut s: ClusterUpgradeStatus, i: usize, error: String) -> Action {
    let n = &mut s.nodes[i];
    n.state = NodeState::Failed;
    n.error = Some(error);
    s.state = UpgradeState::Blocked;
    Action::Update(Box::new(s))
}

/// 노드 `i`의 단계를 `step`으로 넘긴다.
fn advance(mut s: ClusterUpgradeStatus, i: usize, step: UpgradeStep, now: u64) -> Action {
    let n = &mut s.nodes[i];
    n.step = step;
    n.task = None;
    n.step_started_at = Some(now);
    n.healthy_since = None;
    Action::Update(Box::new(s))
}

/// 요약 한 줄: "클러스터 업그레이드 0.1.0 → 0.2.0, 노드 3, 이동 VM 41, 47분"(영어 — 감사 기록)
pub fn summary(spec: &ClusterUpgradeSpec, s: &ClusterUpgradeStatus, now: u64) -> String {
    let done = s
        .nodes
        .iter()
        .filter(|n| n.state == NodeState::Done)
        .count();
    let skipped = s
        .nodes
        .iter()
        .filter(|n| n.state == NodeState::Skipped)
        .count();
    let minutes = now
        .saturating_sub(s.started_at.unwrap_or(now))
        .div_ceil(60_000);
    let versions = match (&spec.from_version, &spec.to_version) {
        (Some(a), Some(b)) => format!(" {a} -> {b}"),
        (Some(a), None) => format!(" from {a}"),
        _ => String::new(),
    };
    let outcome = if s.state == UpgradeState::Aborting || s.abort_requested {
        "aborted"
    } else {
        "finished"
    };
    let (what, verb) = match (&spec.rollback, spec.packages) {
        (Some(_), _) => ("rollback", "rolled back"),
        (None, PackageStep::Os) => ("OS patching", "patched"),
        (None, _) => ("upgrade", "upgraded"),
    };
    format!(
        "cluster {what}{versions} {outcome}: {done} node(s) {verb}, {skipped} skipped, {} VM(s) moved, {minutes} min",
        s.moved_vms()
    )
}

/// 다음 할 일. 같은 업그레이드·관찰이면 같은 답이다.
pub fn next(spec: &ClusterUpgradeSpec, s: &ClusterUpgradeStatus, obs: &Observation) -> Action {
    let now = obs.now;
    if s.state.is_finished() {
        return Action::Wait;
    }
    // 사람의 요청부터
    if s.abort_requested && s.state != UpgradeState::Aborting {
        let mut n = s.clone();
        n.abort_requested = false;
        n.pause_requested = false;
        n.decision = None;
        n.state = UpgradeState::Aborting;
        // 멈춰 있던(실패한) 노드는 유지보수를 풀러 간다.
        if let Some(i) = n.nodes.iter().position(|x| x.state == NodeState::Failed) {
            let x = &mut n.nodes[i];
            x.state = NodeState::Running;
            x.step = UpgradeStep::ExitMaintenance;
            x.task = None;
            x.step_started_at = Some(now);
        }
        return Action::Update(Box::new(n));
    }
    if let Some(d) = s.decision {
        let mut n = s.clone();
        n.decision = None;
        if s.state == UpgradeState::Blocked
            && let Some(i) = n.nodes.iter().position(|x| x.state == NodeState::Failed)
        {
            let x = &mut n.nodes[i];
            x.state = NodeState::Running;
            x.task = None;
            x.step_started_at = Some(now);
            x.healthy_since = None;
            match d {
                Decision::Retry => x.error = None,
                Decision::Skip => {
                    x.skipping = true;
                    x.error = Some("skipped by the operator".into());
                    x.step = UpgradeStep::ExitMaintenance;
                }
            }
            n.state = UpgradeState::Running;
        }
        return Action::Update(Box::new(n));
    }
    if s.pause_requested {
        let mut n = s.clone();
        n.pause_requested = false;
        if n.state == UpgradeState::Running {
            n.state = UpgradeState::Paused;
        }
        return Action::Update(Box::new(n));
    }
    if matches!(s.state, UpgradeState::Paused | UpgradeState::Blocked) {
        return Action::Wait;
    }
    if s.state == UpgradeState::Scheduled {
        let at = spec.start_at.unwrap_or(now);
        if now < at {
            return Action::Wait;
        }
        if now < at.saturating_add(START_WINDOW_MS) {
            return Action::Start;
        }
        let mut n = s.clone();
        let why = s.start_error.as_deref();
        let why = why.unwrap_or("the cluster was not ready at the scheduled time");
        n.summary = Some(format!("did not start at the scheduled time: {why}"));
        n.state = UpgradeState::Aborted;
        n.finished_at = Some(now);
        return Action::Finish(Box::new(n));
    }
    let aborting = s.state == UpgradeState::Aborting;
    let Some(i) = current(s) else {
        if aborting {
            let mut n = s.clone();
            for x in n.nodes.iter_mut().filter(|x| x.state == NodeState::Pending) {
                x.state = NodeState::Skipped;
                x.error = Some("the upgrade was aborted".into());
            }
            n.summary = Some(summary(spec, s, now));
            n.state = UpgradeState::Aborted;
            n.finished_at = Some(now);
            return Action::Finish(Box::new(n));
        }
        return match pick_next(s, obs.leader) {
            Some(i) => {
                let mut n = s.clone();
                let seen = obs.nodes.get(&n.nodes[i].node).cloned().unwrap_or_default();
                let x = &mut n.nodes[i];
                x.state = NodeState::Running;
                x.step = UpgradeStep::Maintenance;
                x.started_at = Some(now);
                x.step_started_at = Some(now);
                x.version_before = seen.version;
                x.features_before = seen.features;
                Action::Update(Box::new(n))
            }
            None => {
                let mut n = s.clone();
                n.summary = Some(summary(spec, s, now));
                n.state = UpgradeState::Succeeded;
                n.finished_at = Some(now);
                Action::Finish(Box::new(n))
            }
        };
    };
    let x = &s.nodes[i];
    let node = x.node;
    let seen = obs.nodes.get(&node).cloned().unwrap_or_default();
    let since = now.saturating_sub(x.step_started_at.unwrap_or(now));
    match x.step {
        UpgradeStep::Maintenance => {
            if aborting {
                return advance(s.clone(), i, UpgradeStep::ExitMaintenance, now);
            }
            if !seen.online {
                return fail(s.clone(), i, "the node is offline".into());
            }
            if seen.maintenance {
                advance(s.clone(), i, UpgradeStep::Evacuate, now)
            } else {
                Action::Maintenance { node, on: true }
            }
        }
        UpgradeStep::Evacuate => {
            if aborting {
                // 비우기 Task는 유지보수가 풀리면 멈춘다.
                return advance(s.clone(), i, UpgradeStep::ExitMaintenance, now);
            }
            let Some(task) = x.task else {
                let mut vms: Vec<Uuid> = obs
                    .running_vms
                    .iter()
                    .filter(|(vm, on)| {
                        **on == node && spec.vm_actions.get(vm) != Some(&VmAction::Stay)
                    })
                    .map(|(vm, _)| *vm)
                    .collect();
                vms.sort();
                return Action::Drain { node, vms };
            };
            match obs.task(task) {
                TaskSeen::Running => Action::Wait,
                TaskSeen::Failed(e) => fail(s.clone(), i, format!("drain: {e}")),
                TaskSeen::Succeeded | TaskSeen::Gone => {
                    let mut n = s.clone();
                    n.nodes[i].moved = x
                        .evacuating
                        .iter()
                        .filter_map(|vm| {
                            let to = *obs.running_vms.get(vm)?;
                            (to != node).then_some(MovedVm { vm: *vm, to })
                        })
                        .collect();
                    advance(n, i, UpgradeStep::Packages, now)
                }
            }
        }
        UpgradeStep::Packages => {
            if spec.packages == PackageStep::Skip {
                return advance(s.clone(), i, UpgradeStep::Restart, now);
            }
            let Some(task) = x.task else {
                if aborting {
                    return advance(s.clone(), i, UpgradeStep::ExitMaintenance, now);
                }
                return Action::Packages { node };
            };
            match obs.task(task) {
                TaskSeen::Running => Action::Wait,
                TaskSeen::Failed(e) => fail(s.clone(), i, format!("packages: {e}")),
                TaskSeen::Succeeded | TaskSeen::Gone => {
                    advance(s.clone(), i, UpgradeStep::Restart, now)
                }
            }
        }
        UpgradeStep::Restart => {
            let Some(task) = x.task else {
                if aborting && spec.packages == PackageStep::Skip {
                    return advance(s.clone(), i, UpgradeStep::ExitMaintenance, now);
                }
                let reboot = match spec.restart {
                    // 묶음에는 커널이 없다(노드가 알린 apt 커널 꾸러미는 이번에 깔지 않았다).
                    RestartMode::Auto => match spec.packages {
                        PackageStep::File => false,
                        PackageStep::Os => seen.reboot_required,
                        PackageStep::Apt | PackageStep::Skip => seen.kernel_update,
                    },
                    RestartMode::Daemon => false,
                    RestartMode::Reboot => true,
                };
                return Action::Restart {
                    node,
                    reboot,
                    started_at: seen.started_at,
                };
            };
            if let TaskSeen::Failed(e) = obs.task(task) {
                return fail(s.clone(), i, format!("restart: {e}"));
            }
            let back = seen.online
                && seen
                    .started_at
                    .is_some_and(|t| x.restarted_after.is_none_or(|before| t > before));
            if back {
                return advance(s.clone(), i, UpgradeStep::Health, now);
            }
            let limit = if x.rebooted {
                REBOOT_TIMEOUT_MS
            } else {
                RESTART_TIMEOUT_MS
            };
            if since > limit {
                return fail(
                    s.clone(),
                    i,
                    format!(
                        "the node did not come back within {} minutes",
                        limit / 60_000
                    ),
                );
            }
            Action::Wait
        }
        UpgradeStep::Health => {
            let mut problems = health_problems(spec, x, &seen, obs);
            // 묶음은 올릴 판을 정확히 안다. 다른 판이 돌면 새 바이너리가 돌지 않는 것이다.
            if spec.packages == PackageStep::File
                && let (Some(now), Some(want)) = (&seen.version, &spec.to_version)
                && now != want
            {
                problems.push(format!("the node runs {now}, not {want}"));
            }
            // 재부팅했는데 아직 재부팅이 필요하면 새 커널로 켜지지 못한 것이다. 다음 노드로 번지지 않게 여기서 멈춘다.
            let unapplied = spec.packages == PackageStep::Os && seen.reboot_required;
            if unapplied && x.rebooted {
                problems.push(
                    "it rebooted but does not run the installed patches (it may have started an older kernel)".into(),
                );
            }
            if problems.is_empty() {
                match x.healthy_since {
                    None => {
                        let mut n = s.clone();
                        n.nodes[i].healthy_since = Some(now);
                        Action::Update(Box::new(n))
                    }
                    Some(t) if now.saturating_sub(t) >= HEALTHY_FOR_MS => {
                        let mut n = s.clone();
                        n.nodes[i].version_after = seen.version.clone();
                        if unapplied {
                            n.nodes[i]
                                .warnings
                                .push("reboot this node to apply the installed patches".into());
                        }
                        advance(n, i, UpgradeStep::ExitMaintenance, now)
                    }
                    Some(_) => Action::Wait,
                }
            } else if since > HEALTH_TIMEOUT_MS {
                fail(
                    s.clone(),
                    i,
                    format!("the node is not healthy: {}", problems.join("; ")),
                )
            } else if x.healthy_since.is_some() {
                let mut n = s.clone();
                n.nodes[i].healthy_since = None;
                Action::Update(Box::new(n))
            } else {
                Action::Wait
            }
        }
        UpgradeStep::ExitMaintenance => {
            if seen.maintenance {
                if !seen.online {
                    // 꺼진 노드의 유지보수는 그 노드가 돌아온 뒤에 푼다 — 중단·건너뛰기면 기다리지 않는다.
                    if aborting || x.skipping {
                        let mut n = s.clone();
                        let y = &mut n.nodes[i];
                        y.state = NodeState::Skipped;
                        y.warnings.push(
                            "the node is offline; take it out of maintenance yourself".into(),
                        );
                        y.finished_at = Some(now);
                        y.step = UpgradeStep::Done;
                        return Action::Update(Box::new(n));
                    }
                    return Action::Wait;
                }
                return Action::Maintenance { node, on: false };
            }
            let mut n = s.clone();
            if aborting || x.skipping {
                let y = &mut n.nodes[i];
                y.state = if y.step_started_at.is_some() && x.version_after.is_some() {
                    NodeState::Done
                } else {
                    NodeState::Skipped
                };
                if aborting && y.error.is_none() && y.state == NodeState::Skipped {
                    y.error = Some("the upgrade was aborted".into());
                }
                y.skipping = false;
                y.step = UpgradeStep::Done;
                y.finished_at = Some(now);
                return Action::Update(Box::new(n));
            }
            if spec.move_back && !x.moved.is_empty() {
                advance(n, i, UpgradeStep::MoveBack, now)
            } else {
                advance(n, i, UpgradeStep::Done, now)
            }
        }
        UpgradeStep::MoveBack => {
            if x.tasks.is_empty() && x.step_started_at.is_some() && !moved_back_started(x) {
                let vms: Vec<Uuid> = x
                    .moved
                    .iter()
                    .filter(|m| obs.running_vms.get(&m.vm) == Some(&m.to))
                    .map(|m| m.vm)
                    .collect();
                if vms.is_empty() || aborting {
                    return advance(s.clone(), i, UpgradeStep::Done, now);
                }
                return Action::MoveBack { node, vms };
            }
            let mut pending = false;
            let mut failed = Vec::new();
            for t in &x.tasks {
                match obs.task(*t) {
                    TaskSeen::Running => pending = true,
                    TaskSeen::Failed(e) => failed.push(e),
                    TaskSeen::Succeeded | TaskSeen::Gone => {}
                }
            }
            if pending {
                return Action::Wait;
            }
            let mut n = s.clone();
            for e in failed {
                n.nodes[i].warnings.push(format!("move back: {e}"));
            }
            advance(n, i, UpgradeStep::Done, now)
        }
        UpgradeStep::Done => {
            let mut n = s.clone();
            let y = &mut n.nodes[i];
            y.state = NodeState::Done;
            y.finished_at = Some(now);
            Action::Update(Box::new(n))
        }
    }
}

/// 되돌리기를 이미 낸 적이 있는지(Task 목록이 비어도 — 옮길 VM이 없었으면 — 낸 것으로 본다: 경고에 적힌다)
fn moved_back_started(x: &UpgradeNodeStatus) -> bool {
    x.warnings.iter().any(|w| w.starts_with("move back"))
}

/// 노드가 건강하지 않은 까닭(비면 건강): 오프라인, 쿼럼 없음, 판을 알리지 않음, 앞에 알린 기능이 줄었음(내려가면 그 판이 아는 것만 본다)
pub fn health_problems(
    spec: &ClusterUpgradeSpec,
    x: &UpgradeNodeStatus,
    seen: &NodeSeen,
    obs: &Observation,
) -> Vec<String> {
    let mut out = Vec::new();
    if !seen.online {
        out.push("offline".into());
    }
    if !obs.quorum {
        out.push("the cluster has no quorum".into());
    }
    if seen.version.is_none() {
        out.push("the node did not report its version".into());
    }
    let now: BTreeSet<&str> = seen.features.iter().map(String::as_str).collect();
    let lost: Vec<&str> = x
        .features_before
        .iter()
        .map(String::as_str)
        .filter(|f| !now.contains(f))
        .filter(|f| {
            let target = spec.rollback.as_ref();
            target.is_none_or(|r| r.features.iter().any(|t| t == f))
        })
        .collect();
    if !lost.is_empty() {
        out.push(format!("features went missing: {}", lost.join(", ")));
    }
    out
}

/// 할 일의 결과를 상태에 적는다(Task id·옮길 VM·실패).
pub fn record(s: &mut ClusterUpgradeStatus, action: &Action, result: ActResult, now: u64) {
    let node = match action {
        Action::Maintenance { node, .. }
        | Action::Drain { node, .. }
        | Action::Packages { node }
        | Action::Restart { node, .. }
        | Action::MoveBack { node, .. } => *node,
        Action::Start => {
            match result {
                ActResult::Started(nodes) => {
                    s.nodes = nodes;
                    s.state = UpgradeState::Running;
                    s.started_at = Some(now);
                    s.start_error = None;
                }
                ActResult::Failed(e) => s.start_error = Some(e),
                _ => {}
            }
            return;
        }
        Action::Wait | Action::Update(_) | Action::Finish(_) => return,
    };
    let Some(i) = s.nodes.iter().position(|n| n.node == node) else {
        return;
    };
    let step = match action {
        Action::Maintenance { on: true, .. } => "maintenance",
        Action::Maintenance { on: false, .. } => "leaving maintenance",
        Action::Drain { .. } => "drain",
        Action::Packages { .. } => "packages",
        Action::Restart { .. } => "restart",
        Action::MoveBack { .. } => "move back",
        _ => "",
    };
    match result {
        ActResult::Done | ActResult::Started(_) => {}
        ActResult::Failed(e) => {
            // 되돌리기 실패는 멈추지 않는다.
            if matches!(action, Action::MoveBack { .. }) {
                s.nodes[i].warnings.push(format!("move back: {e}"));
                s.nodes[i].step = UpgradeStep::Done;
                return;
            }
            // 유지보수 풀기를 못하면 다음 틱에 다시 해 본다(멈추지 않는다).
            if matches!(action, Action::Maintenance { on: false, .. }) {
                return;
            }
            let x = &mut s.nodes[i];
            x.state = NodeState::Failed;
            x.error = Some(format!("{step}: {e}"));
            s.state = UpgradeState::Blocked;
        }
        ActResult::Task(task) => {
            let x = &mut s.nodes[i];
            x.task = Some(task);
            x.step_started_at = Some(now);
            match action {
                Action::Drain { vms, .. } => x.evacuating = vms.clone(),
                Action::Restart {
                    reboot, started_at, ..
                } => {
                    x.rebooted = *reboot;
                    x.restarted_after = *started_at;
                }
                _ => {}
            }
        }
        ActResult::Tasks(tasks, errors) => {
            let x = &mut s.nodes[i];
            x.tasks = tasks;
            x.warnings.push(format!(
                "move back started ({} VM(s){})",
                x.tasks.len(),
                if errors.is_empty() {
                    String::new()
                } else {
                    format!("; not moved: {}", errors.join("; "))
                }
            ));
        }
    }
}

/// 노드 차례: 위트니스 처음, 그다음 노드 이름 순, 리더 마지막
pub fn order_nodes(nodes: &[(Uuid, String, bool)], leader: Option<Uuid>) -> Vec<Uuid> {
    let mut v: Vec<&(Uuid, String, bool)> = nodes.iter().collect();
    v.sort_by(|a, b| {
        let rank = |n: &(Uuid, String, bool)| {
            if n.2 {
                0
            } else if Some(n.0) == leader {
                2
            } else {
                1
            }
        };
        rank(a).cmp(&rank(b)).then(a.1.cmp(&b.1))
    });
    v.into_iter().map(|n| n.0).collect()
}

/// 판 문자열의 (주, 부) 번호(`1:0.2.1~rc1` → (0, 2)). 못 읽으면 None
pub fn major_minor(version: &str) -> Option<(u64, u64)> {
    let v = version.split_once(':').map_or(version, |(_, v)| v);
    let mut it = v.split(|c: char| !c.is_ascii_digit());
    let major = it.next()?.parse().ok()?;
    let minor = it.next()?.parse().ok()?;
    Some((major, minor))
}

/// 건너뛰는 업그레이드인지: 주 번호가 바뀌거나 부 번호가 둘 이상 오른다(시험한 길은 바로 앞 판 → 이 판).
pub fn skips_versions(from: &str, to: &str) -> bool {
    match (major_minor(from), major_minor(to)) {
        (Some((a, b)), Some((c, d))) => c != a || d > b + 1,
        _ => false,
    }
}

// ---- 사전 점검·계획(API 응답) ----

/// 점검 결과의 무게
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum CheckLevel {
    Ok,
    Warning,
    /// 이것이 있으면 시작할 수 없다.
    Blocking,
}

/// 사전 점검 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpgradeCheck {
    /// `quorum_margin`·`evacuation`·`unmovable_vms`·`busy`·`version_skip`·`data_format`·`updates`·`offline`·`maintenance` 등
    pub code: String,
    pub level: CheckLevel,
    /// 영어 한 줄(화면은 code로 제 말을 고른다)
    pub message: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub nodes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub vms: Vec<String>,
    /// 화면이 제 말로 옮길 때 넣을 값(예: `quorum_margin`의 `voters`, `backups`의 `count`). 없으면 비었다.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub params: BTreeMap<String, String>,
}

/// 계획의 VM 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PlanVm {
    pub vm: Uuid,
    pub name: String,
    pub memory_mib: u64,
    /// 로컬 풀에서 복사할 디스크(바이트)
    #[serde(default)]
    pub disk_bytes: u64,
    pub action: VmAction,
    /// 고를 수 있는 처리
    pub choices: Vec<VmAction>,
    /// 라이브로 옮길 수 없는 까닭(GPU·기밀·로컬 ISO·HVF), 또는 옮길 곳이 없는 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub reason: Option<String>,
    /// `reason`의 갈래(화면이 제 말로 옮긴다): `hvf`·`gpu`·`confidential`·`local_cdrom`, 옮길 곳이 없으면 비우기의 갈래(`placement_rule`·`local_disks`·`no_capacity`·`affinity_partner`·`cpu_model`·`numa`·`overcommit`… — `SimRefused.code`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub reason_code: Option<String>,
    /// `reason_code`의 값(`local_cdrom`의 `iso`·`pool`, `placement_rule`의 `rules`, `affinity_partner`의 `vm`, 스케줄러 갈래의 값 — `SimRefused.params`). 없으면 비었다.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub reason_params: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub to: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub to_name: Option<String>,
    /// 이동 예상 시간(초 — 옮기지 않으면 없음)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub eta_secs: Option<u64>,
}

/// 계획의 노드 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PlanNode {
    pub node: Uuid,
    pub name: String,
    /// `witness`·`leader`·`node`
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub version: Option<String>,
    /// 노드 업데이트가 알린 새 판(orbivisor 꾸러미)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub candidate: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub data_format: Option<u32>,
    /// 올릴 꾸러미 수(apt)
    #[serde(default)]
    pub packages: u32,
    /// 재부팅한다(고른 것·커널 꾸러미).
    pub reboot: bool,
    /// 조율하지 않는 까닭(위트니스·VM 처리 `skip`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub skip: Option<String>,
    pub vms: Vec<PlanVm>,
    /// 이 노드의 예상 시간(초): 비우기 + 꾸러미 + 다시 켜기 + 건강 + (되돌리기)
    pub eta_secs: u64,
}

/// 사전 점검과 계획
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpgradePlan {
    pub checks: Vec<UpgradeCheck>,
    /// 막는 점검이 없다.
    pub can_start: bool,
    pub nodes: Vec<PlanNode>,
    /// 전체 예상 시간(초)
    pub eta_secs: u64,
    /// 이동 입장 제어 한도
    pub limits: crate::admission::Limits,
    /// 링크 속도를 어림한 노드(알리지 않음)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub assumed_links: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub from_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub to_version: Option<String>,
}

/// 노드 하나의 예상 시간: 옮기기(보내기 칸으로 목록 스케줄링) + 꾸러미 + 다시 켜기 + 건강, 되돌리기면 옮기기를 한 번 더
pub fn node_eta_secs(
    moves: &[(u64, u32)],
    send: u32,
    packages: PackageStep,
    reboot: bool,
    move_back: bool,
) -> u64 {
    let moving = crate::admission::makespan_secs(moves, send);
    let packages = match packages {
        PackageStep::Apt => PACKAGES_SECS,
        PackageStep::File => FILE_PACKAGES_SECS,
        PackageStep::Os => OS_PACKAGES_SECS,
        PackageStep::Skip => 0,
    };
    let restart = if reboot { REBOOT_SECS } else { RESTART_SECS };
    moving * if move_back { 2 } else { 1 } + packages + restart + HEALTH_SECS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn spec(nodes: &[u128]) -> ClusterUpgradeSpec {
        ClusterUpgradeSpec {
            packages: PackageStep::Apt,
            restart: RestartMode::Auto,
            move_back: false,
            vm_actions: BTreeMap::new(),
            nodes: nodes
                .iter()
                .map(|&n| UpgradeNode {
                    node: id(n),
                    name: format!("n{n}"),
                    skip: None,
                })
                .collect(),
            from_version: Some("0.1.0".into()),
            to_version: Some("0.2.0".into()),
            bundle: None,
            rollback: None,
            os_scope: None,
            start_at: None,
            allow_no_quorum_margin: false,
        }
    }

    fn seen(online: bool, maintenance: bool, started_at: u64) -> NodeSeen {
        NodeSeen {
            online,
            maintenance,
            started_at: Some(started_at),
            version: Some("0.1.0".into()),
            features: vec!["a".into(), "b".into()],
            kernel_update: false,
            reboot_required: false,
        }
    }

    fn obs(nodes: &[u128], leader: u128, now: u64) -> Observation {
        Observation {
            now,
            leader: Some(id(leader)),
            quorum: true,
            nodes: nodes
                .iter()
                .map(|&n| (id(n), seen(true, false, 100)))
                .collect(),
            tasks: BTreeMap::new(),
            running_vms: BTreeMap::new(),
        }
    }

    /// 상태 기계를 흉내 낸 세계로 끝까지 돌린다: 할 일을 세계에 적용하고 결과를 기록한다.
    struct World {
        obs: Observation,
        next_task: u128,
        log: Vec<String>,
        /// 이 노드의 꾸러미 Task는 실패한다.
        fail_packages: Option<Uuid>,
        /// 예약한 것의 사전 점검이 막힌다.
        refuse_start: Option<String>,
        /// OS 패치를 깔면 재부팅이 필요해지는 노드
        needs_reboot: Vec<Uuid>,
        /// 재부팅해도 옛 커널로 켜진다.
        old_kernel: bool,
    }

    impl World {
        fn new(nodes: &[u128], leader: u128) -> Self {
            Self {
                obs: obs(nodes, leader, 1_000),
                next_task: 1_000,
                log: Vec::new(),
                fail_packages: None,
                refuse_start: None,
                needs_reboot: Vec::new(),
                old_kernel: false,
            }
        }

        fn task(&mut self, state: TaskSeen) -> Uuid {
            self.next_task += 1;
            let t = id(self.next_task);
            self.obs.tasks.insert(t, state);
            t
        }

        /// 한 걸음: 시계를 1초 앞으로, 할 일을 적용한다. 끝나면 false
        fn step(&mut self, spec: &ClusterUpgradeSpec, s: &mut ClusterUpgradeStatus) -> bool {
            self.obs.now += 1_000;
            let now = self.obs.now;
            let action = next(spec, s, &self.obs);
            match &action {
                Action::Wait => {}
                Action::Start => {
                    self.log.push("start".into());
                    let result = match &self.refuse_start {
                        Some(e) => ActResult::Failed(e.clone()),
                        None => {
                            ActResult::Started(ClusterUpgradeStatus::new(spec, now, None).nodes)
                        }
                    };
                    record(s, &action, result, now);
                }
                Action::Update(n) => *s = (**n).clone(),
                Action::Finish(n) => {
                    *s = (**n).clone();
                    return false;
                }
                Action::Maintenance { node, on } => {
                    self.log
                        .push(format!("{}:maintenance:{on}", node.as_u128()));
                    self.obs.nodes.get_mut(node).unwrap().maintenance = *on;
                    record(s, &action, ActResult::Done, now);
                }
                Action::Drain { node, vms } => {
                    self.log
                        .push(format!("{}:drain:{}", node.as_u128(), vms.len()));
                    // 다른 노드로 옮긴다(이름이 가장 작은 다른 노드).
                    let other = *self.obs.nodes.keys().find(|n| *n != node).unwrap();
                    for vm in vms {
                        self.obs.running_vms.insert(*vm, other);
                    }
                    let t = self.task(TaskSeen::Succeeded);
                    record(s, &action, ActResult::Task(t), now);
                }
                Action::Packages { node } => {
                    self.log.push(format!("{}:packages", node.as_u128()));
                    let state = if self.fail_packages == Some(*node) {
                        TaskSeen::Failed("apt failed".into())
                    } else {
                        TaskSeen::Succeeded
                    };
                    let t = self.task(state);
                    if self.needs_reboot.contains(node) {
                        self.obs.nodes.get_mut(node).unwrap().reboot_required = true;
                    }
                    record(s, &action, ActResult::Task(t), now);
                }
                Action::Restart { node, reboot, .. } => {
                    self.log
                        .push(format!("{}:restart:{reboot}", node.as_u128()));
                    let t = self.task(TaskSeen::Succeeded);
                    record(s, &action, ActResult::Task(t), now);
                    let n = self.obs.nodes.get_mut(node).unwrap();
                    n.started_at = Some(now);
                    if spec.to_version.is_some() {
                        n.version = spec.to_version.clone();
                    }
                    n.reboot_required &= !*reboot || self.old_kernel;
                    if let Some(r) = &spec.rollback {
                        n.features.retain(|f| r.features.contains(f));
                    }
                    // 리더가 다시 켜지면 리더가 바뀐다.
                    if self.obs.leader == Some(*node) {
                        self.obs.leader = self.obs.nodes.keys().find(|n| *n != node).copied();
                    }
                }
                Action::MoveBack { node, vms } => {
                    self.log
                        .push(format!("{}:moveback:{}", node.as_u128(), vms.len()));
                    let mut tasks = Vec::new();
                    for vm in vms {
                        self.obs.running_vms.insert(*vm, *node);
                        tasks.push(self.task(TaskSeen::Succeeded));
                    }
                    record(s, &action, ActResult::Tasks(tasks, vec![]), now);
                }
            }
            true
        }

        fn run(&mut self, spec: &ClusterUpgradeSpec, s: &mut ClusterUpgradeStatus, max: usize) {
            for _ in 0..max {
                if !self.step(spec, s) {
                    return;
                }
                if matches!(s.state, UpgradeState::Blocked | UpgradeState::Paused) {
                    return;
                }
            }
        }
    }

    fn os_spec(nodes: &[u128]) -> ClusterUpgradeSpec {
        ClusterUpgradeSpec {
            packages: PackageStep::Os,
            os_scope: Some(OsPatchScope::Security),
            from_version: None,
            to_version: None,
            ..spec(nodes)
        }
    }

    fn restarts(w: &World) -> Vec<&str> {
        let log = w.log.iter().map(String::as_str);
        log.filter(|l| l.contains(":restart:")).collect()
    }

    /// OS 패치(계획 199): 재부팅이 필요해진 노드만 재부팅한다.
    #[test]
    fn os_patching_reboots_only_the_nodes_that_need_it() {
        let spec = os_spec(&[1, 2]);
        let mut s = ClusterUpgradeStatus::new(&spec, 0, None);
        let mut w = World::new(&[1, 2], 1);
        w.needs_reboot = vec![id(2)];
        w.run(&spec, &mut s, 500);
        assert_eq!(s.state, UpgradeState::Succeeded, "{s:#?}");
        assert_eq!(restarts(&w), ["2:restart:true", "1:restart:false"]);
        let text = s.summary.unwrap();
        assert!(
            text.starts_with("cluster OS patching finished: 2 node(s) patched"),
            "{text}"
        );
    }

    /// 재부팅했는데 옛 커널로 켜지면 그 노드에서 멈추고 다음 노드를 건드리지 않는다.
    #[test]
    fn a_node_that_boots_the_old_kernel_stops_the_patching() {
        let spec = os_spec(&[1, 2]);
        let mut s = ClusterUpgradeStatus::new(&spec, 0, None);
        let mut w = World::new(&[1, 2], 1);
        w.needs_reboot = vec![id(1), id(2)];
        w.old_kernel = true;
        w.run(&spec, &mut s, 1000);
        assert_eq!(s.state, UpgradeState::Blocked, "{s:#?}");
        assert_eq!(s.nodes[1].state, NodeState::Failed);
        assert!(s.nodes[1].error.as_ref().unwrap().contains("older kernel"));
        assert_eq!(s.nodes[0].state, NodeState::Pending);
        assert!(!w.log.iter().any(|l| l.starts_with("1:")), "{:?}", w.log);
    }

    /// 데몬만 다시 켜기로 골랐으면 재부팅하지 않고, 남은 일을 알린다.
    #[test]
    fn choosing_not_to_reboot_leaves_a_warning() {
        let spec = ClusterUpgradeSpec {
            restart: RestartMode::Daemon,
            ..os_spec(&[1, 2])
        };
        let mut s = ClusterUpgradeStatus::new(&spec, 0, None);
        let mut w = World::new(&[1, 2], 1);
        w.needs_reboot = vec![id(2)];
        w.run(&spec, &mut s, 500);
        assert_eq!(s.state, UpgradeState::Succeeded, "{s:#?}");
        assert!(s.nodes[1].warnings[0].starts_with("reboot this node"));
        assert!(s.nodes[0].warnings.is_empty());
    }

    /// 예약: 때가 되기 전에는 아무 노드도 건드리지 않고, 때가 되면 사전 점검을 지난 뒤 시작한다.
    #[test]
    fn a_scheduled_upgrade_waits_and_then_starts() {
        let spec = ClusterUpgradeSpec {
            start_at: Some(100_000),
            ..os_spec(&[1, 2])
        };
        let mut s = ClusterUpgradeStatus::new(&spec, 0, None);
        assert_eq!(s.state, UpgradeState::Scheduled);
        assert!(s.started_at.is_none() && !s.state.is_active() && !s.state.is_finished());
        let mut w = World::new(&[1, 2], 1);
        w.run(&spec, &mut s, 90);
        assert_eq!((s.state, w.log.len()), (UpgradeState::Scheduled, 0));
        // 때가 됐지만 막힌다: 까닭을 적고 다시 해 본다.
        w.refuse_start = Some("some nodes are offline".into());
        w.run(&spec, &mut s, 20);
        assert_eq!(s.state, UpgradeState::Scheduled);
        assert_eq!(s.start_error.as_deref(), Some("some nodes are offline"));
        w.refuse_start = None;
        w.run(&spec, &mut s, 500);
        assert_eq!(s.state, UpgradeState::Succeeded, "{s:#?}");
        assert!(s.started_at.unwrap() >= 100_000 && s.start_error.is_none());
    }

    /// 시작하지 못한 채 30분이 지나면(그동안 클러스터가 꺼져 있었어도) 시작하지 않고 끝낸다.
    #[test]
    fn a_missed_schedule_never_starts_late() {
        let spec = ClusterUpgradeSpec {
            start_at: Some(100_000),
            ..os_spec(&[1, 2])
        };
        let mut s = ClusterUpgradeStatus::new(&spec, 0, None);
        let mut w = World::new(&[1, 2], 1);
        w.obs.now = 100_000 + START_WINDOW_MS;
        w.run(&spec, &mut s, 5);
        assert_eq!(s.state, UpgradeState::Aborted);
        assert!(
            s.summary
                .as_ref()
                .unwrap()
                .contains("not ready at the scheduled time")
        );
        assert!(w.log.is_empty());
        // 예약을 취소해도 노드를 건드리지 않는다.
        let mut s = ClusterUpgradeStatus::new(&spec, 0, None);
        s.abort_requested = true;
        let mut w = World::new(&[1, 2], 1);
        w.run(&spec, &mut s, 5);
        assert_eq!(s.state, UpgradeState::Aborted);
        assert!(w.log.is_empty(), "{:?}", w.log);
    }

    #[test]
    fn nodes_go_one_by_one_through_every_step_with_the_leader_last() {
        let spec = spec(&[1, 2, 3]);
        let mut s = ClusterUpgradeStatus::new(&spec, 0, None);
        let mut w = World::new(&[1, 2, 3], 1);
        w.obs.running_vms.insert(id(50), id(1));
        w.obs.running_vms.insert(id(51), id(2));
        w.run(&spec, &mut s, 500);
        assert_eq!(s.state, UpgradeState::Succeeded, "{s:#?}");
        assert!(s.nodes.iter().all(|n| n.state == NodeState::Done));
        assert!(
            s.nodes
                .iter()
                .all(|n| n.version_after.as_deref() == Some("0.2.0"))
        );
        // 리더(1)는 마지막
        let order: Vec<&str> = w
            .log
            .iter()
            .filter(|l| l.ends_with("maintenance:true"))
            .map(|l| l.split(':').next().unwrap())
            .collect();
        assert_eq!(order, ["2", "3", "1"]);
        // 노드마다 차례: 유지보수 → 비우기 → 꾸러미 → 다시 켜기 → 유지보수 풀기
        let n2: Vec<&str> = w
            .log
            .iter()
            .filter(|l| l.starts_with("2:"))
            .map(String::as_str)
            .collect();
        assert_eq!(
            n2,
            [
                "2:maintenance:true",
                "2:drain:1",
                "2:packages",
                "2:restart:false",
                "2:maintenance:false"
            ]
        );
        assert_eq!(s.moved_vms(), 3);
        let summary = s.summary.as_deref().unwrap();
        assert!(
            summary.contains("0.1.0 -> 0.2.0") && summary.contains("3 node(s) upgraded"),
            "{summary}"
        );
    }

    #[test]
    fn a_failed_step_blocks_and_retry_or_skip_go_on() {
        let spec = spec(&[1, 2, 3]);
        let mut s = ClusterUpgradeStatus::new(&spec, 0, None);
        let mut w = World::new(&[1, 2, 3], 1);
        w.fail_packages = Some(id(2));
        w.run(&spec, &mut s, 500);
        assert_eq!(s.state, UpgradeState::Blocked);
        let n2 = &s.nodes[1];
        assert_eq!(
            (n2.state, n2.step),
            (NodeState::Failed, UpgradeStep::Packages)
        );
        assert!(n2.error.as_deref().unwrap().contains("apt failed"));
        // 멈춘 동안은 아무것도 하지 않는다.
        assert_eq!(next(&spec, &s, &w.obs), Action::Wait);
        // 다시 시도: 같은 단계를 다시 낸다(이번엔 성공)
        w.fail_packages = None;
        s.decision = Some(Decision::Retry);
        w.run(&spec, &mut s, 3);
        assert_eq!(s.nodes[1].state, NodeState::Running);
        assert_eq!(w.log.iter().filter(|l| *l == "2:packages").count(), 2);
        w.run(&spec, &mut s, 500);
        assert_eq!(s.state, UpgradeState::Succeeded);

        // 건너뛰기: 유지보수를 풀고 그 노드는 skipped, 다음 노드로
        let mut s = ClusterUpgradeStatus::new(&spec, 0, None);
        let mut w = World::new(&[1, 2, 3], 1);
        w.fail_packages = Some(id(2));
        w.run(&spec, &mut s, 500);
        s.decision = Some(Decision::Skip);
        w.run(&spec, &mut s, 500);
        assert_eq!(s.state, UpgradeState::Succeeded);
        assert_eq!(s.nodes[1].state, NodeState::Skipped);
        assert!(!w.obs.nodes[&id(2)].maintenance);
        assert!(!w.log.contains(&"2:restart:false".to_string()));
        assert!(s.summary.unwrap().contains("1 skipped"));
    }

    #[test]
    fn abort_releases_the_current_node_and_skips_the_rest() {
        let spec = spec(&[1, 2, 3]);
        let mut s = ClusterUpgradeStatus::new(&spec, 0, None);
        let mut w = World::new(&[1, 2, 3], 1);
        // 노드 2가 유지보수에 들어간 뒤 중단
        for _ in 0..3 {
            w.step(&spec, &mut s);
        }
        assert!(w.obs.nodes[&id(2)].maintenance);
        s.abort_requested = true;
        w.run(&spec, &mut s, 50);
        assert_eq!(s.state, UpgradeState::Aborted);
        assert!(!w.obs.nodes[&id(2)].maintenance);
        assert!(
            s.nodes.iter().all(|n| n.state == NodeState::Skipped),
            "{s:#?}"
        );
        assert!(!w.log.iter().any(|l| l.contains("packages")));
        assert!(s.summary.unwrap().contains("aborted"));
    }

    #[test]
    fn pause_stops_before_the_next_step_and_resume_continues() {
        let spec = spec(&[1, 2]);
        let mut s = ClusterUpgradeStatus::new(&spec, 0, None);
        let mut w = World::new(&[1, 2], 1);
        w.step(&spec, &mut s);
        s.pause_requested = true;
        w.run(&spec, &mut s, 10);
        assert_eq!(s.state, UpgradeState::Paused);
        let before = w.log.len();
        assert_eq!(next(&spec, &s, &w.obs), Action::Wait);
        assert_eq!(w.log.len(), before);
        // 다시: API가 상태를 running으로 바꾼다.
        s.state = UpgradeState::Running;
        w.run(&spec, &mut s, 500);
        assert_eq!(s.state, UpgradeState::Succeeded);
    }

    /// 리더가 바뀌어도(새 리더가 같은 Raft 상태에서 이어 감) 낸 Task를 다시 내지 않는다: 상태 기계는 기록된 Task id만 본다.
    #[test]
    fn a_new_leader_resumes_from_the_record() {
        let spec = spec(&[1, 2]);
        let mut s = ClusterUpgradeStatus::new(&spec, 0, None);
        let mut w = World::new(&[1, 2], 1);
        // 노드 2의 꾸러미 Task를 낸 뒤 그 Task가 아직 돈다.
        w.run(&spec, &mut s, 6);
        let n2 = s.nodes.iter().find(|n| n.node == id(2)).unwrap().clone();
        assert_eq!(n2.step, UpgradeStep::Packages);
        let t = n2.task.unwrap();
        w.obs.tasks.insert(t, TaskSeen::Running);
        // 리더가 바뀜
        w.obs.leader = Some(id(2));
        assert_eq!(next(&spec, &s, &w.obs), Action::Wait);
        w.obs.tasks.insert(t, TaskSeen::Succeeded);
        w.run(&spec, &mut s, 500);
        assert_eq!(s.state, UpgradeState::Succeeded);
        assert_eq!(w.log.iter().filter(|l| *l == "2:packages").count(), 1);
    }

    #[test]
    fn restart_waits_for_a_new_start_and_times_out() {
        let spec = ClusterUpgradeSpec {
            packages: PackageStep::Skip,
            restart: RestartMode::Reboot,
            ..spec(&[1, 2])
        };
        let mut s = ClusterUpgradeStatus::new(&spec, 0, None);
        let mut o = obs(&[1, 2], 1, 1_000);
        // 노드 2: 유지보수·비우기를 끝낸 상태로 둔다.
        let x = &mut s.nodes[1];
        x.state = NodeState::Running;
        x.step = UpgradeStep::Restart;
        x.step_started_at = Some(1_000);
        let a = next(&spec, &s, &o);
        assert_eq!(
            a,
            Action::Restart {
                node: id(2),
                reboot: true,
                started_at: Some(100)
            }
        );
        record(&mut s, &a, ActResult::Task(id(77)), 1_000);
        o.tasks.insert(id(77), TaskSeen::Succeeded);
        // 아직 같은 시작 시각이면 기다린다.
        o.now = 60_000;
        assert_eq!(next(&spec, &s, &o), Action::Wait);
        // 재부팅 한도(30분)를 넘으면 실패
        o.now = 1_000 + REBOOT_TIMEOUT_MS + 1;
        match next(&spec, &s, &o) {
            Action::Update(n) => {
                assert_eq!(n.state, UpgradeState::Blocked);
                assert!(n.nodes[1].error.as_deref().unwrap().contains("30 minutes"));
            }
            other => panic!("{other:?}"),
        }
        // 다시 켜졌으면 건강 확인으로
        o.now = 70_000;
        o.nodes.get_mut(&id(2)).unwrap().started_at = Some(65_000);
        match next(&spec, &s, &o) {
            Action::Update(n) => assert_eq!(n.nodes[1].step, UpgradeStep::Health),
            other => panic!("{other:?}"),
        }
    }

    /// 묶음으로 올렸으면 그 판이 돌아야 건강하다(다른 유닛·다른 바이너리가 떴으면 멈춘다).
    #[test]
    fn a_bundle_upgrade_is_healthy_only_on_the_bundles_version() {
        let mut spec = spec(&[1, 2]);
        spec.packages = PackageStep::File;
        spec.to_version = Some("9.9.9".into());
        let mut s = ClusterUpgradeStatus::new(&spec, 0, None);
        let mut o = obs(&[1, 2], 1, 10_000);
        let x = &mut s.nodes[1];
        x.state = NodeState::Running;
        x.step = UpgradeStep::Health;
        x.step_started_at = Some(10_000);
        o.nodes.get_mut(&id(2)).unwrap().version = Some("0.1.0".into());
        assert_eq!(next(&spec, &s, &o), Action::Wait);
        o.now += HEALTH_TIMEOUT_MS + 1;
        let Action::Update(n) = next(&spec, &s, &o) else {
            panic!()
        };
        let error = n.nodes[1].error.as_deref().unwrap();
        assert!(error.contains("the node runs 0.1.0, not 9.9.9"), "{error}");
        o.nodes.get_mut(&id(2)).unwrap().version = Some("9.9.9".into());
        let Action::Update(n) = next(&spec, &s, &o) else {
            panic!()
        };
        assert_eq!(n.nodes[1].healthy_since, Some(o.now));
    }

    /// 내려가면 새 판만 아는 기능은 없어져도 된다. 앞 판이 아는 것이 없어지면 여전히 문제다.
    #[test]
    fn rolling_back_may_lose_only_the_newer_features() {
        let mut spec = spec(&[1, 2]);
        spec.rollback = Some(RollbackSpec {
            features: vec!["a".into(), "b".into(), "c".into()],
            accept_loss: false,
        });
        let mut s = ClusterUpgradeStatus::new(&spec, 0, None);
        let o = obs(&[1, 2], 1, 10_000);
        let mut problems = |before: &[&str]| {
            s.nodes[1].features_before = before.iter().map(|f| f.to_string()).collect();
            health_problems(&spec, &s.nodes[1], &o.nodes[&id(2)], &o)
        };
        assert!(problems(&["a", "b", "new"]).is_empty());
        assert_eq!(problems(&["a", "c", "new"]), ["features went missing: c"]);
    }

    /// 셋 가운데 하나가 이미 앞 판이면 건너뛰고, 나머지는 하나씩 내려가 끝난다.
    #[test]
    fn a_rollback_goes_down_node_by_node() {
        let mut spec = spec(&[1, 2, 3]);
        spec.packages = PackageStep::File;
        spec.bundle = Some(id(99));
        spec.from_version = Some("0.1.1".into());
        spec.to_version = Some("0.1.0".into());
        spec.nodes[1].skip = Some("already".into());
        spec.rollback = Some(RollbackSpec {
            features: vec!["a".into(), "b".into()],
            accept_loss: false,
        });
        let mut w = World::new(&[1, 2, 3], 1);
        for n in [1, 3] {
            let seen = w.obs.nodes.get_mut(&id(n)).unwrap();
            seen.version = Some("0.1.1".into());
            seen.features.push("new".into());
        }
        let mut s = ClusterUpgradeStatus::new(&spec, 0, None);
        w.run(&spec, &mut s, 500);
        assert_eq!(s.state, UpgradeState::Succeeded, "{:?}", w.log);
        let states: Vec<_> = s.nodes.iter().map(|n| n.state).collect();
        assert_eq!(
            states,
            [NodeState::Done, NodeState::Skipped, NodeState::Done]
        );
    }

    #[test]
    fn the_summary_says_rollback() {
        let mut spec = spec(&[1]);
        spec.from_version = Some("0.1.25".into());
        spec.to_version = Some("0.1.24".into());
        let s = ClusterUpgradeStatus::new(&spec, 0, None);
        assert!(
            summary(&spec, &s, 0)
                .starts_with("cluster upgrade 0.1.25 -> 0.1.24 finished: 0 node(s) upgraded")
        );
        spec.rollback = Some(RollbackSpec::default());
        assert!(
            summary(&spec, &s, 0)
                .starts_with("cluster rollback 0.1.25 -> 0.1.24 finished: 0 node(s) rolled back")
        );
    }

    #[test]
    fn health_needs_quorum_and_the_same_features_for_a_while() {
        let spec = spec(&[1, 2]);
        let mut s = ClusterUpgradeStatus::new(&spec, 0, None);
        let mut o = obs(&[1, 2], 1, 10_000);
        let x = &mut s.nodes[1];
        x.state = NodeState::Running;
        x.step = UpgradeStep::Health;
        x.step_started_at = Some(10_000);
        x.features_before = vec!["a".into(), "b".into(), "c".into()];
        let problems = health_problems(&spec, &s.nodes[1], &o.nodes[&id(2)], &o);
        assert_eq!(problems, ["features went missing: c"]);
        s.nodes[1].features_before.pop();
        o.quorum = false;
        assert_eq!(next(&spec, &s, &o), Action::Wait);
        o.quorum = true;
        let Action::Update(n) = next(&spec, &s, &o) else {
            panic!()
        };
        assert_eq!(n.nodes[1].healthy_since, Some(10_000));
        s = *n;
        o.now = 12_000;
        assert_eq!(next(&spec, &s, &o), Action::Wait);
        o.now = 10_000 + HEALTHY_FOR_MS;
        let Action::Update(n) = next(&spec, &s, &o) else {
            panic!()
        };
        assert_eq!(n.nodes[1].step, UpgradeStep::ExitMaintenance);
    }

    #[test]
    fn move_back_returns_the_moved_vms() {
        let spec = ClusterUpgradeSpec {
            move_back: true,
            ..spec(&[1, 2])
        };
        let mut s = ClusterUpgradeStatus::new(&spec, 0, None);
        let mut w = World::new(&[1, 2], 1);
        w.obs.running_vms.insert(id(50), id(2));
        w.obs.running_vms.insert(id(51), id(2));
        w.run(&spec, &mut s, 500);
        assert_eq!(s.state, UpgradeState::Succeeded);
        assert!(w.log.contains(&"2:moveback:2".to_string()), "{:?}", w.log);
        assert_eq!(w.obs.running_vms[&id(50)], id(2));
    }

    #[test]
    fn stay_vms_are_not_drained_and_skipped_nodes_are_not_touched() {
        let mut spec = spec(&[1, 2, 3]);
        spec.vm_actions.insert(id(50), VmAction::Stay);
        spec.nodes[2].skip = Some("witness".into());
        let mut s = ClusterUpgradeStatus::new(&spec, 0, None);
        assert_eq!(s.nodes[2].state, NodeState::Skipped);
        let mut w = World::new(&[1, 2, 3], 1);
        w.obs.running_vms.insert(id(50), id(2));
        w.obs.running_vms.insert(id(51), id(2));
        w.run(&spec, &mut s, 500);
        assert_eq!(s.state, UpgradeState::Succeeded);
        assert!(w.log.contains(&"2:drain:1".to_string()));
        assert!(!w.log.iter().any(|l| l.starts_with("3:")));
    }

    #[test]
    fn order_and_versions() {
        let nodes = vec![
            (id(1), "b".to_string(), false),
            (id(2), "w".to_string(), true),
            (id(3), "a".to_string(), false),
            (id(4), "c".to_string(), false),
        ];
        assert_eq!(
            order_nodes(&nodes, Some(id(3))),
            [id(2), id(1), id(4), id(3)]
        );
        assert_eq!(major_minor("1:0.2.1~rc1"), Some((0, 2)));
        assert_eq!(major_minor("0.10.3"), Some((0, 10)));
        assert!(!skips_versions("0.1.0", "0.2.0"));
        assert!(skips_versions("0.1.0", "0.3.0"));
        assert!(skips_versions("0.9.0", "1.0.0"));
        assert!(!skips_versions("0.1.0", "x"));
        assert_eq!(
            node_eta_secs(
                &[(10, 1), (10, 1), (10, 1)],
                2,
                PackageStep::Apt,
                false,
                true
            ),
            40 + PACKAGES_SECS + RESTART_SECS + HEALTH_SECS
        );
    }

    #[test]
    fn spec_and_status_round_trip() {
        let spec = spec(&[1]);
        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(
            serde_json::from_value::<ClusterUpgradeSpec>(json).unwrap(),
            spec
        );
        let s = ClusterUpgradeStatus::new(&spec, 5, Some("admin".into()));
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["nodes"][0]["state"], "pending");
        assert_eq!(
            serde_json::from_value::<ClusterUpgradeStatus>(json).unwrap(),
            s
        );
        let o: UpgradeOptions =
            serde_json::from_value(serde_json::json!({"packages":"skip","restart":"daemon"}))
                .unwrap();
        assert_eq!(
            (o.packages, o.restart, o.move_back),
            (PackageStep::Skip, RestartMode::Daemon, false)
        );
        assert!(serde_json::from_value::<UpgradeOptions>(serde_json::json!({"x":1})).is_err());
    }
}
