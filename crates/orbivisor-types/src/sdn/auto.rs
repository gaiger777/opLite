//! SDN 자동 관리(계획 92 §5~§7): 자동 관리의 뜻(`SdnSpec.auto`)·기록(`SdnStatus.auto`)과 리더의 자동 관리자가 부르는 순수
//! 판단 [`plan`]. 판단은 Raft 입력(`Sdn`·노드·끝나지 않은 SDN Task·투표 멤버)과 지금 시각, 리더 메모리의 "꺼진 지 얼마"만
//! 보고 할 일([`AutoAction`])을 고른다 — 관리자는 그 일을 API와 같은 함수(`sdn_ops`)로 한다.
//!
//! - 첫 세우기: `phase == bootstrapping`이면 첫 노드(정해졌으면 그 노드)에 `sdn-init`.
//! - chassis: 준비된 SDN에서 아직 chassis가 아닌 Linux 노드마다 `sdn-chassis-install`(동시에 [`MAX_PARALLEL_CHASSIS`]개까지,
//!   실패하면 [`backoff`]로 물러서고 영구 오류([`is_permanent`])는 노드 모양이 바뀔 때까지 멈춤).
//! - 중앙: 목표 수(1·3·5)까지 **홀수로만** 늘리고 줄이지 않는다. 오래 꺼진 중앙은 새 중앙을 먼저 더한 뒤 내쫓는다. 목록 밖에서
//!   이 SDN의 DB를 가진 온라인 노드(stray)는 치운다. 중앙 일은 한 번에 하나(`pending`)이고 정족수가 있을 때만 한다.
//! - 하나뿐인 중앙이 죽었으면(정족수를 되찾을 길이 없다) 다른 chassis에 새로 세운다([`rebuild`], 계획 186).

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    CentralHealth, ChassisState, MAX_CENTRALS, NodeSdn, RaftRole, Sdn, SdnCentral, SdnPhase,
    central_address, dead_gateways,
};
use crate::node::{Node, SDN_BUILTIN, SDN_FAILOVER, all_have};
use crate::task::{Task, TaskOp};
use crate::task_failure::code;

/// 중앙 목표 수의 기본값
pub const DEFAULT_CENTRALS: u8 = 3;
/// 꺼진 중앙을 바꾸기까지 기다리는 초의 기본값(30분)
pub const DEFAULT_REPLACE_AFTER_SECS: u32 = 1800;
/// `replace_after_secs`가 될 수 있는 값(5분~24시간)
pub const REPLACE_AFTER_RANGE: RangeInclusive<u32> = 300..=86_400;
/// `no_chassis`·`no_central` 목록의 노드 수 상한
pub const MAX_LISTED_NODES: usize = 64;
/// 실패한 노드 일을 다시 하기까지 기다리는 초(첫 실패 2분, 10분, 30분, 1시간)
pub const BACKOFF: [u64; 4] = [120, 600, 1800, 3600];
/// [`BACKOFF`] 뒤로는 이만큼(6시간)마다 다시 한다.
pub const BACKOFF_TAIL: u64 = 21_600;
/// 동시에 도는 chassis 설치의 상한(저장소 몰림 막기)
pub const MAX_PARALLEL_CHASSIS: usize = 4;
/// 장애 영역 노드 레이블(`orbivisor_cluster::ZONE_LABEL`과 같다 — 이 crate는 그것을 보지 못한다)
pub const ZONE_LABEL: &str = "zone";
/// macOS 노드의 하이퍼바이저(OVN을 돌리지 못한다)
const HVF: &str = "qemu-hvf";
/// 미리 보기가 판단을 되풀이하는 상한(노드마다 일 몇 개 — 넉넉히)
const PREVIEW_ROUNDS: usize = 64;

fn default_centrals() -> u8 {
    DEFAULT_CENTRALS
}

fn default_replace_after() -> u32 {
    DEFAULT_REPLACE_AFTER_SECS
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// 자동 관리의 뜻(`SdnSpec.auto`, 계획 92 §4.1)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct SdnAuto {
    /// 중앙 목표 수: 1·3·5(기본 3). 홀수로만 늘리고 저절로 줄이지 않는다.
    #[serde(default = "default_centrals")]
    #[cfg_attr(feature = "openapi", schema(default = 3, minimum = 1, maximum = 5))]
    pub centrals: u8,
    /// 꺼진 중앙을 바꾸기까지 기다리는 초(기본 1800, 300~86400). 유지보수 노드는 바꾸지 않는다.
    #[serde(default = "default_replace_after")]
    #[cfg_attr(
        feature = "openapi",
        schema(default = 1800, minimum = 300, maximum = 86400)
    )]
    pub replace_after_secs: u32,
    /// 자동으로 chassis를 깔지 않을 노드(손으로 `sdn chassis install`은 된다)
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub no_chassis: BTreeSet<Uuid>,
    /// 자동으로 중앙에 넣지 않을 노드(손으로 중앙에서 뺀 노드가 저절로 들어간다)
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub no_central: BTreeSet<Uuid>,
}

impl Default for SdnAuto {
    fn default() -> Self {
        Self {
            centrals: DEFAULT_CENTRALS,
            replace_after_secs: DEFAULT_REPLACE_AFTER_SECS,
            no_chassis: BTreeSet::new(),
            no_central: BTreeSet::new(),
        }
    }
}

impl SdnAuto {
    /// 검사(API는 400 `invalid_sdn_auto`): 중앙 1·3·5, 바꾸기 300~86400초, 목록마다 노드 64개 이하
    pub fn validate(&self) -> Result<(), String> {
        if ![1, 3, 5].contains(&self.centrals) {
            return Err(format!(
                "centrals must be 1, 3 or 5 (got {}); an odd number of OVN centrals keeps the quorum",
                self.centrals
            ));
        }
        if !REPLACE_AFTER_RANGE.contains(&self.replace_after_secs) {
            return Err(format!(
                "replace_after_secs must be between {} and {} (got {})",
                REPLACE_AFTER_RANGE.start(),
                REPLACE_AFTER_RANGE.end(),
                self.replace_after_secs
            ));
        }
        for (name, list) in [
            ("no_chassis", &self.no_chassis),
            ("no_central", &self.no_central),
        ] {
            if list.len() > MAX_LISTED_NODES {
                return Err(format!(
                    "{name} can list at most {MAX_LISTED_NODES} nodes (got {})",
                    list.len()
                ));
            }
        }
        Ok(())
    }
}

/// 자동 관리자가 노드에서 하는 일
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum AutoRole {
    /// 첫 중앙 세우기(`sdn-init`)
    Init,
    /// chassis 설치(`sdn-chassis-install`)
    Chassis,
    /// 중앙 더하기(`sdn-central-add`)
    Central,
}

impl AutoRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Init => "init",
            Self::Chassis => "chassis",
            Self::Central => "central",
        }
    }
}

/// 노드 하나의 자동 일 기록(`SdnAutoState.nodes`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AutoNodeState {
    pub role: AutoRole,
    /// 관리자가 만든 끝나지 않은(마지막) Task
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub task: Option<Uuid>,
    /// 이어 실패한 수
    #[serde(default, skip_serializing_if = "is_zero")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub attempts: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub last_error: Option<String>,
    /// 마지막 실패의 `TaskFailure` 코드
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub last_code: Option<String>,
    /// 이 시각(유닉스 초) 전에는 다시 하지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub next_at: Option<u64>,
    /// 영구 오류로 멈췄다 — 노드 모양(판·기능·underlay·chassis)이 바뀌거나 손으로 다시 할 때까지
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub blocked: bool,
    /// 멈출 때의 노드 모양([`node_shape`]). 다르면 멈춤을 푼다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub blocked_on: Option<String>,
}

impl AutoNodeState {
    /// `role`의 새 Task `task`를 기다리는 기록(앞 실패의 시도 수·까닭은 그대로 둔다)
    pub fn started(previous: Option<&Self>, role: AutoRole, task: Uuid) -> Self {
        let mut s = previous.cloned().unwrap_or(Self {
            role,
            task: None,
            attempts: 0,
            last_error: None,
            last_code: None,
            next_at: None,
            blocked: false,
            blocked_on: None,
        });
        if s.role != role {
            s.attempts = 0;
            s.last_error = None;
            s.last_code = None;
        }
        s.role = role;
        s.task = Some(task);
        s.next_at = None;
        s.blocked = false;
        s.blocked_on = None;
        s
    }
}

/// 자동 관리자의 기록(`SdnStatus.auto`, 바뀔 때만 쓴다)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SdnAutoState {
    /// `cluster init`이 SDN을 켠 채 만든 클러스터다(화면 문구·SDN 경보 묶음 판단).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub created_with_cluster: bool,
    /// 노드마다의 자동 일 기록
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub nodes: BTreeMap<Uuid, AutoNodeState>,
    /// 마지막으로 한 일(화면 한 줄): "added central n3", "installing chassis on n4 (attempt 2)" …
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_action: Option<String>,
    /// 지금 왜 더 못 하나: "1 central: 2 more ready chassis needed for 3", "no quorum: …" …
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting: Option<String>,
    /// 자동으로 처음 준비될 때 SDN 경보 묶음(계획 67 "SDN 경보 켜기")을 깔았다.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sdn_rules_installed: bool,
}

/// `GET /sdn`의 자동 관리(`SdnView.auto`): 뜻과 기록, 노드 이름
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SdnAutoView {
    pub spec: SdnAuto,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub created_with_cluster: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub last_action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub waiting: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub sdn_rules_installed: bool,
    /// 노드마다의 자동 일 기록(이름 순)
    pub nodes: Vec<SdnAutoNodeView>,
}

/// 노드 하나의 자동 일 기록과 이름
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SdnAutoNodeView {
    pub node: Uuid,
    /// 노드 이름(노드가 없어졌으면 id)
    pub name: String,
    pub state: AutoNodeState,
}

impl SdnAutoView {
    /// 자동 관리가 없으면 None
    pub fn new(sdn: &Sdn, nodes: &[Node]) -> Option<Self> {
        let spec = sdn.spec.auto.clone()?;
        let state = sdn.status.auto.clone().unwrap_or_default();
        let mut list: Vec<SdnAutoNodeView> = state
            .nodes
            .into_iter()
            .map(|(id, s)| SdnAutoNodeView {
                node: id,
                name: nodes
                    .iter()
                    .find(|n| n.id == id)
                    .map_or_else(|| id.to_string(), |n| n.name.clone()),
                state: s,
            })
            .collect();
        list.sort_by(|a, b| a.name.cmp(&b.name));
        Some(Self {
            spec,
            created_with_cluster: state.created_with_cluster,
            last_action: state.last_action,
            waiting: state.waiting,
            sdn_rules_installed: state.sdn_rules_installed,
            nodes: list,
        })
    }
}

/// 자동 관리 켜기 미리 보기(`PUT /sdn/auto?dry_run=true`): 모든 일이 성공한다고 보고 [`plan`]을 끝까지 돌린 결과
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AutoPreview {
    /// 첫 중앙을 세울 노드(이미 섰으면 없다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub init_node: Option<Uuid>,
    /// 차례로 더할 중앙
    pub centrals_to_add: Vec<Uuid>,
    /// chassis를 깔 노드(이름 순)
    pub chassis_to_install: Vec<Uuid>,
    /// 자동으로 깔지 않는 노드와 까닭(이름 순)
    pub skipped: Vec<AutoSkipped>,
}

/// 미리 보기에서 빠진 노드
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AutoSkipped {
    pub node: Uuid,
    pub reason: String,
}

/// 실패 `attempts`번(1부터) 뒤 다시 하기까지 기다리는 초
pub fn backoff(attempts: u32) -> u64 {
    match attempts {
        0 => 0,
        n => BACKOFF.get(n as usize - 1).copied().unwrap_or(BACKOFF_TAIL),
    }
}

/// 다시 해도 같은 결과일 실패(노드가 바뀌거나 손으로 고칠 때까지 멈춘다)
pub fn is_permanent(code: Option<&str>) -> bool {
    matches!(
        code,
        Some(
            code::SDN_UNSUPPORTED_HOST
                | code::SDN_FOREIGN_OVN
                | code::SDN_RELEASE_MISMATCH
                | code::SDN_NO_OVN_PACKAGES
        )
    )
}

/// 멈춤을 풀지 볼 노드 모양: 판·기능·underlay·하이퍼바이저·chassis 상태·OVN 판의 짧은 해시
pub fn node_shape(node: &Node) -> String {
    let s = &node.status;
    let sdn = s.sdn.as_ref();
    let text = format!(
        "{:?}|{}|{:?}|{}|{:?}|{:?}",
        s.version,
        s.features.join(","),
        s.underlay,
        s.hypervisor,
        sdn.map(|x| x.chassis),
        sdn.and_then(|x| x.ovn_version.as_deref()),
    );
    let digest = super::sha256(&[text.as_bytes()]);
    digest.as_ref()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// 끝난 Task의 결과
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome<'a> {
    Succeeded,
    Failed {
        error: &'a str,
        /// `TaskFailure` 코드
        code: Option<&'a str>,
        /// 노드 모양([`node_shape`] — 노드가 없으면 None)
        shape: Option<String>,
    },
}

/// Task `task`가 끝났다: 그 Task를 기다리는 노드 기록을 고친다(성공이면 지우고 — chassis는 노드가 알릴 때까지 기다리는 기록, 실패면 시도 수·까닭·다음 시각·멈춤). 그런
/// 기록이 없으면(손으로 만든 Task, 이미 적음) 아무것도 하지 않는다. 바꿨으면 그 노드
pub fn record_outcome(
    state: &mut SdnAutoState,
    task: Uuid,
    outcome: Outcome,
    now: u64,
) -> Option<Uuid> {
    let node = state
        .nodes
        .iter()
        .find(|(_, s)| s.task == Some(task))
        .map(|(id, _)| *id)?;
    match outcome {
        // chassis는 노드가 chassis를 알리기까지 걸린다(ovn-controller가 SB에 붙을 때까지) — 그 전에 다시 깔지 않게 첫
        // 물러서기만큼 기다리는 기록을 남긴다. 노드가 알리면 `plan`이 지운다.
        Outcome::Succeeded if state.nodes[&node].role == AutoRole::Chassis => {
            let s = state.nodes.get_mut(&node)?;
            *s = AutoNodeState {
                role: AutoRole::Chassis,
                task: None,
                attempts: 0,
                last_error: None,
                last_code: None,
                next_at: Some(now + backoff(1)),
                blocked: false,
                blocked_on: None,
            };
        }
        Outcome::Succeeded => {
            state.nodes.remove(&node);
        }
        Outcome::Failed { error, code, shape } => {
            let s = state.nodes.get_mut(&node)?;
            s.task = None;
            s.attempts += 1;
            s.last_error = Some(error.to_string());
            s.last_code = code.map(str::to_string);
            s.blocked = is_permanent(code);
            if s.blocked {
                s.next_at = None;
                s.blocked_on = shape;
            } else {
                s.next_at = Some(now + backoff(s.attempts));
                s.blocked_on = None;
            }
        }
    }
    Some(node)
}

/// 판단 입력(모두 Raft, 꺼진 지 얼마만 리더 메모리)
pub struct AutoInputs<'a> {
    pub sdn: &'a Sdn,
    pub nodes: &'a [Node],
    /// 끝나지 않은 SDN Task(`op.is_sdn()`)
    pub unfinished_sdn_tasks: &'a [Task],
    /// Raft 투표 멤버
    pub voters: &'a BTreeSet<Uuid>,
    /// 지금(유닉스 초)
    pub now: u64,
    /// 오프라인 노드가 꺼진 것을 처음 본 때(유닉스 초, 리더 메모리 — 리더가 바뀌면 다시 센다)
    pub offline_since: &'a BTreeMap<Uuid, u64>,
}

/// 자동 관리자가 할 일
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoAction {
    /// 첫 중앙 세우기(`sdn-init`)
    Init { node: Uuid },
    /// chassis 설치
    InstallChassis { node: Uuid },
    /// 중앙 더하기
    AddCentral { node: Uuid },
    /// 중앙 빼기: 오래 꺼진(바꾼) 중앙 내쫓기, 목록 밖의 온라인 DB(stray) 치우기
    RemoveCentral { node: Uuid },
    /// 죽은 하나뿐인 중앙 대신 새 중앙 세우기(`sdn-central-rebuild`, 계획 186)
    RebuildCentral { node: Uuid },
    /// 노드 기록을 바꾼다(None은 지움 — 지운 노드, 모양이 바뀌어 멈춤을 푼 노드)
    Record {
        node: Uuid,
        state: Option<AutoNodeState>,
    },
}

/// 판단 결과
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AutoPlan {
    pub actions: Vec<AutoAction>,
    /// 더 못 하는 까닭(없으면 할 일이 다 됐거나 하는 중)
    pub waiting: Option<String>,
}

/// 노드 `node`의 이름(없으면 id)
fn name_of(nodes: &[Node], node: Uuid) -> String {
    nodes
        .iter()
        .find(|n| n.id == node)
        .map_or_else(|| node.to_string(), |n| n.name.clone())
}

/// OVN을 돌릴 수 있는 노드인지(아니면 까닭): 위트니스·macOS·underlay 없음
fn ovn_capable(n: &Node) -> Result<(), &'static str> {
    if n.spec.witness {
        Err("witness node")
    } else if n.status.hypervisor == HVF {
        Err("runs macOS")
    } else if n.status.underlay.is_none() {
        Err("no underlay address ([network] underlay)")
    } else {
        Ok(())
    }
}

/// 분 단위 "41m"·"2h 5m"
fn minutes(secs: u64) -> String {
    let m = secs / 60;
    if m >= 60 {
        format!("{}h {}m", m / 60, m % 60)
    } else {
        format!("{m}m")
    }
}

/// 주·부 판
fn major_minor(v: &str) -> Option<(u32, u32)> {
    let mut it = v.trim().split('.');
    Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
}

/// 목표 `target`과 쓸 수 있는 노드 수 `available`(지금 중앙 + 후보)로 정한 중앙 수: 둘 가운데 작은 것을 넘지 않는 가장 큰 홀수
/// ([`MAX_CENTRALS`]까지). 노드가 둘이면 하나(둘은 하나보다 덜 견딘다).
pub fn target_centrals(target: u8, available: usize) -> usize {
    let m = (target as usize).min(available).min(MAX_CENTRALS);
    if m == 0 || m % 2 == 1 { m } else { m - 1 }
}

/// 중앙 후보(이름 순이 아니라 고를 차례): chassis `ready`·온라인·유지보수 아님·`no_central` 밖·이미 중앙 아님·목록 밖 DB 없음·
/// 중앙 주소 있음·OVN 주·부 판이 SDN과 같음(SDN 판을 모르면 보지 않음)·물러서는 중이 아님. 차례: 투표 멤버 → 지금 중앙과 다른
/// 영역 → 이름.
pub fn central_candidates<'a>(inputs: &AutoInputs<'a>, auto: &SdnAuto) -> Vec<&'a Node> {
    candidates(inputs, auto, |c| c == ChassisState::Ready)
}

/// chassis 상태가 `chassis`에 맞는 중앙 후보([`central_candidates`]의 나머지 조건)
fn candidates<'a>(
    inputs: &AutoInputs<'a>,
    auto: &SdnAuto,
    chassis: impl Fn(ChassisState) -> bool,
) -> Vec<&'a Node> {
    let s = &inputs.sdn.status;
    let release = s.release.as_deref().and_then(major_minor);
    let records = s.auto.as_ref().map(|a| &a.nodes);
    let zones: BTreeSet<&str> = s
        .centrals
        .iter()
        .filter_map(|c| inputs.nodes.iter().find(|n| n.id == c.node))
        .filter_map(|n| n.labels.get(ZONE_LABEL).map(String::as_str))
        .collect();
    let busy = busy_nodes(inputs);
    let mut list: Vec<&Node> = inputs
        .nodes
        .iter()
        .filter(|n| ovn_capable(n).is_ok() && n.status.online && !n.spec.maintenance)
        .filter(|n| !auto.no_central.contains(&n.id))
        .filter(|n| !s.centrals.iter().any(|c| c.node == n.id))
        .filter(|n| s.pending.as_ref().is_none_or(|p| p.node != n.id))
        .filter(|n| central_address(n).is_some())
        .filter(|n| {
            n.status.sdn.as_ref().is_some_and(|x| {
                chassis(x.chassis)
                    && x.central.is_none()
                    && release
                        .is_none_or(|r| x.ovn_version.as_deref().and_then(major_minor) == Some(r))
            })
        })
        .filter(|n| !busy.contains(&n.id))
        .filter(|n| {
            records
                .and_then(|r| r.get(&n.id))
                .is_none_or(|r| due(r, inputs.now) || settled_chassis(r))
        })
        .collect();
    list.sort_by_key(|n| {
        let same_zone = n
            .labels
            .get(ZONE_LABEL)
            .is_some_and(|z| zones.contains(z.as_str()));
        (!inputs.voters.contains(&n.id), same_zone, n.name.clone())
    });
    list
}

/// 기록이 다시 할 때가 됐다(멈추지 않았고 다음 시각이 지났다)
fn due(r: &AutoNodeState, now: u64) -> bool {
    !r.blocked && r.next_at.is_none_or(|t| t <= now)
}

/// chassis 설치가 성공하고 노드가 chassis를 알리기를 기다리는 기록([`record_outcome`])
fn settled_chassis(r: &AutoNodeState) -> bool {
    r.role == AutoRole::Chassis && r.task.is_none() && r.last_error.is_none()
}

/// 끝나지 않은 SDN Task를 돌리는 노드
fn busy_nodes(inputs: &AutoInputs) -> BTreeSet<Uuid> {
    inputs
        .unfinished_sdn_tasks
        .iter()
        .map(|t| t.spec.node)
        .collect()
}

/// 중앙 Task(첫 세우기·중앙 더하기·빼기·내쫓기·잠금)가 돌거나 자리가 잡혀 있다.
fn central_busy(inputs: &AutoInputs) -> bool {
    let tasks = inputs.unfinished_sdn_tasks;
    let pending = inputs
        .sdn
        .status
        .pending
        .as_ref()
        .is_some_and(|p| tasks.iter().any(|t| t.id == p.task));
    pending
        || tasks
            .iter()
            .any(|t| !matches!(t.spec.op, TaskOp::SdnChassisInstall))
}

/// 살아 있는(온라인이고 NB·SB 모두 리더·팔로워인) 중앙 수와 정족수가 있는지
fn quorum(inputs: &AutoInputs) -> (usize, bool) {
    let centrals = &inputs.sdn.status.centrals;
    let member = |r: RaftRole| matches!(r, RaftRole::Leader | RaftRole::Follower);
    let live = centrals
        .iter()
        .filter_map(|c| inputs.nodes.iter().find(|n| n.id == c.node))
        .filter(|n| n.status.online)
        .filter(|n| {
            n.status
                .sdn
                .as_ref()
                .and_then(|s| s.central)
                .is_some_and(|h| member(h.nb) && member(h.sb))
        })
        .count();
    (live, live * 2 > centrals.len())
}

/// chassis 자동 설치를 받지 않는 까닭(받으면 None). 이미 chassis인(또는 맞추는 중인) 노드는 `Some("")`
fn chassis_skip(n: &Node, auto: &SdnAuto) -> Option<String> {
    if let Err(why) = ovn_capable(n) {
        return Some(why.to_string());
    }
    if auto.no_chassis.contains(&n.id) {
        return Some("excluded (no_chassis)".into());
    }
    if n.status
        .sdn
        .as_ref()
        .is_some_and(|s| s.chassis != ChassisState::Missing)
    {
        return Some(String::new());
    }
    if !n.status.online {
        return Some("offline".into());
    }
    None
}

/// 자동 관리자가 지금 할 일을 고른다(순수). 자동 관리가 없으면 아무것도 하지 않고, 모든 노드가 `sdn-builtin`을 알지 않으면
/// 쉰다. 첫 세우기 전에는 첫 중앙만, 준비된 뒤에는 chassis 설치(동시 [`MAX_PARALLEL_CHASSIS`]개까지)와 중앙 일 하나
/// (꺼진 중앙 바꾸기 → stray 치우기 → 늘리기)를 고른다.
pub fn plan(inputs: &AutoInputs) -> AutoPlan {
    let mut out = AutoPlan::default();
    let Some(auto) = inputs.sdn.spec.auto.as_ref() else {
        return out;
    };
    if !all_have(inputs.nodes, SDN_BUILTIN) {
        out.waiting = Some(format!(
            "waiting for every node to be upgraded (feature {SDN_BUILTIN})"
        ));
        return out;
    }
    let now = inputs.now;
    let sdn = inputs.sdn;
    let node = |id: Uuid| inputs.nodes.iter().find(|n| n.id == id);
    // 기록 치우기: 지운 노드, 모양이 바뀐 멈춘 노드, 성공 뒤 chassis를 알린 노드
    let mut records = sdn
        .status
        .auto
        .as_ref()
        .map(|a| a.nodes.clone())
        .unwrap_or_default();
    for (id, r) in records.clone() {
        let clear = match node(id) {
            None => true,
            Some(n) => {
                (r.blocked && r.blocked_on.as_deref() != Some(node_shape(n).as_str()))
                    || (settled_chassis(&r)
                        && n.status
                            .sdn
                            .as_ref()
                            .is_some_and(|s| s.chassis != ChassisState::Missing))
            }
        };
        if clear {
            out.actions.push(AutoAction::Record {
                node: id,
                state: None,
            });
            records.remove(&id);
        }
    }
    let ready = |id: Uuid| records.get(&id).is_none_or(|r| due(r, now));
    let mut waiting: Vec<String> = Vec::new();

    if sdn.status.phase != SdnPhase::Ready || sdn.status.centrals.is_empty() {
        if central_busy(inputs) {
            return out;
        }
        let first = init_node(inputs, auto);
        match first {
            Err(why) => waiting.push(why),
            Ok(n) => match records.get(&n.id) {
                Some(r) if r.blocked => waiting.push(format!(
                    "setting up OVN on {} stopped: {}",
                    n.name,
                    r.last_error.as_deref().unwrap_or("unknown error")
                )),
                Some(r) if !ready(n.id) => waiting.push(format!(
                    "setting up OVN on {} failed (attempt {}); next try in {}: {}",
                    n.name,
                    r.attempts,
                    minutes(r.next_at.unwrap_or(now).saturating_sub(now)),
                    r.last_error.as_deref().unwrap_or("unknown error")
                )),
                _ => out.actions.push(AutoAction::Init { node: n.id }),
            },
        }
        out.waiting = (!waiting.is_empty()).then(|| waiting.join("; "));
        return out;
    }

    // chassis
    let busy = busy_nodes(inputs);
    let running = inputs
        .unfinished_sdn_tasks
        .iter()
        .filter(|t| matches!(t.spec.op, TaskOp::SdnChassisInstall))
        .count();
    let mut slots = MAX_PARALLEL_CHASSIS.saturating_sub(running);
    let mut by_name: Vec<&Node> = inputs.nodes.iter().collect();
    by_name.sort_by(|a, b| a.name.cmp(&b.name));
    for n in &by_name {
        if chassis_skip(n, auto).is_some()
            || sdn.status.centrals.iter().any(|c| c.node == n.id)
            || busy.contains(&n.id)
            || !ready(n.id)
        {
            continue;
        }
        if slots == 0 {
            break;
        }
        slots -= 1;
        out.actions.push(AutoAction::InstallChassis { node: n.id });
    }

    // 중앙: 한 번에 하나, 정족수가 있을 때만
    if !central_busy(inputs) {
        let (live, has_quorum) = quorum(inputs);
        let centrals = &sdn.status.centrals;
        if !has_quorum {
            match rebuild(inputs, auto) {
                Ok(Some(n)) => out.actions.push(AutoAction::RebuildCentral { node: n.id }),
                why => {
                    waiting.push(format!(
                        "no quorum: {live} of {} OVN centrals are in the NB and SB clusters",
                        centrals.len()
                    ));
                    waiting.extend(why.err());
                }
            }
        } else if let Some(action) = central_action(inputs, auto, &mut waiting) {
            out.actions.push(action);
        }
    }
    out.waiting = (!waiting.is_empty()).then(|| waiting.join("; "));
    out
}

/// 하나뿐인 중앙이 죽었으면 새 중앙을 세울 노드(계획 186 §3), 아직 아니면 까닭. 중앙이 여럿이거나 온라인·유지보수면 None.
///
/// 옛 중앙이 살아 있는데 새로 세우면 SDN이 둘로 갈리고 게이트웨이 주소가 두 곳에 생긴다. 그래서 터널이 이어져 있으면 하지 않고,
/// 끊겼으면([`dead_gateways`]) 곧바로, BFD를 켠 게이트웨이가 없어 모르면(외부 라우터가 없음) `replace_after_secs`만큼 기다린다.
fn rebuild<'a>(inputs: &AutoInputs<'a>, auto: &SdnAuto) -> Result<Option<&'a Node>, String> {
    let [old] = inputs.sdn.status.centrals.as_slice() else {
        return Ok(None);
    };
    let Some(old) = inputs.nodes.iter().find(|n| n.id == old.node) else {
        return Ok(None);
    };
    if old.status.online || old.spec.maintenance || !all_have(inputs.nodes, SDN_FAILOVER) {
        return Ok(None);
    }
    let encap = old.status.sdn.as_ref().and_then(|s| s.encap_ip);
    let reachable = inputs.nodes.iter().filter(|n| n.status.online).any(|n| {
        let up = n.status.sdn.as_ref().map(|s| s.tunnels_up.as_slice());
        encap.is_some_and(|ip| up.unwrap_or_default().contains(&ip))
    });
    if reachable {
        return Err(format!(
            "central {} is offline but its tunnels are up",
            old.name
        ));
    }
    if !dead_gateways(inputs.nodes).contains(&old.id) {
        let since = inputs.offline_since.get(&old.id).copied();
        let off = inputs.now.saturating_sub(since.unwrap_or(inputs.now));
        if off < u64::from(auto.replace_after_secs) {
            return Err(format!(
                "central {} is offline ({}); it is replaced after {}",
                old.name,
                minutes(off),
                minutes(auto.replace_after_secs.into())
            ));
        }
    }
    // 중앙이 죽었으므로 후보의 ovn-controller는 끊겨 있다(`Down`).
    match candidates(inputs, auto, |c| c != ChassisState::Missing).first() {
        Some(n) => Ok(Some(n)),
        None => Err(format!("no node can replace central {}", old.name)),
    }
}

/// 첫 세우기 노드: 정해진 첫 노드가 있고 쓸 수 있으면 그것, 꺼진 지 `replace_after_secs`가 넘었거나 지워졌으면 다른 후보(투표
/// 멤버 → 이름), 아니면 까닭
fn init_node<'a>(inputs: &AutoInputs<'a>, auto: &SdnAuto) -> Result<&'a Node, String> {
    let s = &inputs.sdn.status;
    let usable = |n: &Node| ovn_capable(n).is_ok() && n.status.online && !n.spec.maintenance;
    if let Some(id) = s.init_node {
        match inputs.nodes.iter().find(|n| n.id == id) {
            Some(n) if usable(n) => return Ok(n),
            Some(n) if n.status.online && n.spec.maintenance => {
                return Err(format!(
                    "{} is in maintenance; end it to set up OVN there",
                    n.name
                ));
            }
            Some(n) if n.status.online => {
                return Err(format!(
                    "{} cannot run OVN: {}",
                    n.name,
                    ovn_capable(n).err().unwrap_or("")
                ));
            }
            Some(n) => {
                let since = inputs
                    .offline_since
                    .get(&n.id)
                    .copied()
                    .unwrap_or(inputs.now);
                let off = inputs.now.saturating_sub(since);
                if off < u64::from(auto.replace_after_secs) {
                    return Err(format!(
                        "{} is offline ({}); OVN is set up there when it is back",
                        n.name,
                        minutes(off)
                    ));
                }
            }
            None => {}
        }
    }
    let mut list: Vec<&Node> = inputs
        .nodes
        .iter()
        .filter(|n| usable(n) && !auto.no_central.contains(&n.id))
        .filter(|n| Some(n.id) != s.init_node)
        .collect();
    list.sort_by_key(|n| (!inputs.voters.contains(&n.id), n.name.clone()));
    list.first()
        .copied()
        .ok_or_else(|| "no online Linux node can run the first OVN central".to_string())
}

/// 중앙 일 하나: 오래 꺼진 중앙 바꾸기(더한 뒤 빼기) → 목록 밖 온라인 DB 치우기 → 홀수로 늘리기. 못 하면 까닭을 `waiting`에
fn central_action(
    inputs: &AutoInputs,
    auto: &SdnAuto,
    waiting: &mut Vec<String>,
) -> Option<AutoAction> {
    let s = &inputs.sdn.status;
    let centrals = &s.centrals;
    let node = |id: Uuid| inputs.nodes.iter().find(|n| n.id == id);
    let candidates = central_candidates(inputs, auto);

    // 1. 오래 꺼진 중앙(유지보수 아님)
    let mut down: Vec<(&Node, u64)> = centrals
        .iter()
        .filter_map(|c| node(c.node))
        .filter(|n| !n.status.online && !n.spec.maintenance)
        .filter_map(|n| {
            let since = *inputs.offline_since.get(&n.id)?;
            let off = inputs.now.saturating_sub(since);
            (off >= u64::from(auto.replace_after_secs)).then_some((n, off))
        })
        .collect();
    down.sort_by(|a, b| a.0.name.cmp(&b.0.name));
    if let Some((n, off)) = down.first() {
        // 새 중앙을 더했으면(온라인 중앙이 목표만큼) 뺀다 — 막 붙은 중앙은 아직 팔로워가 아닐 수 있어 온라인으로 센다.
        let online = centrals
            .iter()
            .filter(|c| node(c.node).is_some_and(|n| n.status.online))
            .count();
        if online >= usize::from(auto.centrals) {
            return Some(AutoAction::RemoveCentral { node: n.id });
        }
        return match candidates.first() {
            Some(c) if centrals.len() < MAX_CENTRALS => Some(AutoAction::AddCentral { node: c.id }),
            Some(_) => Some(AutoAction::RemoveCentral { node: n.id }),
            None => {
                waiting.push(format!(
                    "central {} offline for {}; no node can replace it",
                    n.name,
                    minutes(*off)
                ));
                None
            }
        };
    }

    // 2. 목록 밖에서 이 SDN의 DB를 가진 온라인 노드(돌아온 옛 중앙, 끝나지 않은 더하기가 남긴 멤버)
    let busy = busy_nodes(inputs);
    let mut strays: Vec<&Node> = inputs
        .nodes
        .iter()
        .filter(|n| n.status.online && !busy.contains(&n.id))
        .filter(|n| !centrals.iter().any(|c| c.node == n.id))
        .filter(|n| s.pending.as_ref().is_none_or(|p| p.node != n.id))
        .filter(|n| n.status.sdn.as_ref().is_some_and(|x| x.central.is_some()))
        .collect();
    strays.sort_by(|a, b| a.name.cmp(&b.name));
    if let Some(n) = strays.first() {
        return Some(AutoAction::RemoveCentral { node: n.id });
    }

    // 3. 홀수로 늘리기(줄이지 않는다)
    let have = centrals.len();
    let target = usize::from(auto.centrals);
    if have >= target {
        return None;
    }
    let want = target_centrals(auto.centrals, have + candidates.len());
    if have < want {
        let c = candidates.first()?;
        waiting.push(format!("adding central {} of {want}", have + 1));
        return Some(AutoAction::AddCentral { node: c.id });
    }
    // 다음 홀수까지 모자란 ready chassis
    let next = if have % 2 == 1 { have + 2 } else { have + 1 }.min(target);
    let need = next.saturating_sub(have + candidates.len());
    waiting.push(format!(
        "{have} central{}: {need} more ready chassis needed for {next}",
        if have == 1 { "" } else { "s" }
    ));
    None
}

/// 모든 일이 성공한다고 보고 [`plan`]을 끝까지 돌린다(미리 보기). 물러서는 중인 기록은 지금 다시 하는 것으로, 멈춘 기록은
/// 빠지는 것으로 본다. 끝나지 않은 Task와 자리(`pending`)는 끝난 것으로 본다.
pub fn preview(inputs: &AutoInputs) -> AutoPreview {
    let mut out = AutoPreview::default();
    let Some(auto) = inputs.sdn.spec.auto.clone() else {
        return out;
    };
    let mut sdn = inputs.sdn.clone();
    sdn.status.pending = None;
    let blocked: BTreeMap<Uuid, String> = sdn
        .status
        .auto
        .as_ref()
        .map(|a| {
            a.nodes
                .iter()
                .filter(|(_, r)| r.blocked)
                .map(|(id, r)| {
                    (
                        *id,
                        format!(
                            "stopped: {}",
                            r.last_error.as_deref().unwrap_or("unknown error")
                        ),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    if let Some(a) = sdn.status.auto.as_mut() {
        a.nodes.retain(|_, r| r.blocked);
    }
    let mut nodes = inputs.nodes.to_vec();
    let mut sorted: Vec<&Node> = inputs.nodes.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    for n in sorted {
        let why = chassis_skip(n, &auto)
            .filter(|w| !w.is_empty())
            .or_else(|| blocked.get(&n.id).cloned());
        if let Some(reason) = why {
            out.skipped.push(AutoSkipped { node: n.id, reason });
        }
    }
    let release = sdn.status.release.clone();
    let ready_sdn = |ovn: Option<String>, central: Option<CentralHealth>| NodeSdn {
        chassis: ChassisState::Ready,
        ovn_version: ovn,
        central,
        ..NodeSdn::default()
    };
    let health = |role| CentralHealth {
        nb: role,
        sb: role,
        northd_active: false,
    };
    for _ in 0..PREVIEW_ROUNDS {
        let p = plan(&AutoInputs {
            sdn: &sdn,
            nodes: &nodes,
            unfinished_sdn_tasks: &[],
            voters: inputs.voters,
            now: inputs.now,
            offline_since: inputs.offline_since,
        });
        let mut worked = false;
        for action in p.actions {
            match action {
                AutoAction::Record { node, state } => {
                    let a = sdn.status.auto.get_or_insert_default();
                    match state {
                        Some(s) => {
                            a.nodes.insert(node, s);
                        }
                        None => {
                            a.nodes.remove(&node);
                        }
                    }
                }
                AutoAction::Init { node } => {
                    worked = true;
                    out.init_node = Some(node);
                    sdn.status.phase = SdnPhase::Ready;
                    sdn.status.init_node = Some(node);
                    let n = nodes.iter_mut().find(|n| n.id == node);
                    let address = n
                        .as_deref()
                        .and_then(central_address)
                        .unwrap_or(IpAddr::from([0, 0, 0, 0]));
                    sdn.status.centrals = vec![SdnCentral { node, address }];
                    if let Some(n) = n {
                        n.status.sdn =
                            Some(ready_sdn(release.clone(), Some(health(RaftRole::Leader))));
                    }
                }
                AutoAction::InstallChassis { node } => {
                    worked = true;
                    out.chassis_to_install.push(node);
                    if let Some(n) = nodes.iter_mut().find(|n| n.id == node) {
                        n.status.sdn = Some(ready_sdn(release.clone(), None));
                    }
                }
                AutoAction::AddCentral { node } => {
                    worked = true;
                    out.centrals_to_add.push(node);
                    let n = nodes.iter_mut().find(|n| n.id == node);
                    let address = n
                        .as_deref()
                        .and_then(central_address)
                        .unwrap_or(IpAddr::from([0, 0, 0, 0]));
                    sdn.status.centrals.push(SdnCentral { node, address });
                    if let Some(n) = n {
                        n.status.sdn =
                            Some(ready_sdn(release.clone(), Some(health(RaftRole::Follower))));
                    }
                }
                AutoAction::RebuildCentral { node } => {
                    worked = true;
                    out.centrals_to_add.push(node);
                    let n = nodes.iter_mut().find(|n| n.id == node);
                    let address = n
                        .as_deref()
                        .and_then(central_address)
                        .unwrap_or(IpAddr::from([0, 0, 0, 0]));
                    sdn.status.centrals = vec![SdnCentral { node, address }];
                    if let Some(n) = n {
                        n.status.sdn =
                            Some(ready_sdn(release.clone(), Some(health(RaftRole::Leader))));
                    }
                }
                AutoAction::RemoveCentral { node } => {
                    worked = true;
                    sdn.status.centrals.retain(|c| c.node != node);
                    if let Some(n) = nodes.iter_mut().find(|n| n.id == node)
                        && let Some(x) = n.status.sdn.as_mut()
                    {
                        x.central = None;
                    }
                }
            }
        }
        if !worked {
            break;
        }
    }
    out.chassis_to_install
        .sort_by_key(|id| name_of(inputs.nodes, *id));
    out
}

#[cfg(test)]
mod tests;
