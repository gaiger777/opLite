//! 승인형 AI 운영(계획 204): 경보가 울리면 도우미가 먼저 조사해 원인과 조치 하나를 올려 두고([`Remediation`]), 사람이 승인하면 실행하고,
//! 경보가 정말 풀렸는지 확인한다. 승인 없이 바뀌는 것은 없다.
//!
//! 여기 있는 것은 모두 순수 함수다: 무엇을 조사할지([`to_open`]), 승인을 세기([`approve`]), 나았는지 보기([`verify`]).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::ai::{AiEvidence, AiProposalKind, AiProposalRequest};
use crate::alert::{AlertState, AlertSubject, AlertView, Severity, SubjectKind};
use crate::authz::Privilege;
use crate::guest_tools::clip;
use crate::resource::{Kind, Resource, ResourceSpec};

pub type RemediationPolicy = Resource<RemediationPolicySpec, RemediationPolicyStatus>;
pub type Remediation = Resource<RemediationSpec, RemediationStatus>;

/// 이만큼 울린 경보부터 조사한다(초).
pub const SETTLE_SECS: u64 = 120;
/// 같은 대상을 다시 조사하기까지 쉬는 시간(초)
pub const REST_SECS: u64 = 6 * 3600;
/// 조사하지 못한(연결 오류, 한도) 대상을 쉬는 시간(초)
pub const RETRY_SECS: u64 = 1800;
/// 묶음을 연 뒤 이만큼 안에 울린 것까지 같은 일로 본다(초).
pub const FOLLOW_SECS: u64 = 600;
/// 이보다 많은 대상이 한꺼번에 울리면 하나로 묶는다.
pub const STORM: usize = 6;
/// 함께 울린 경보를 적는 수
pub const MAX_RELATED: usize = 20;
/// 승인을 기다리는 시간(초)
pub const PROPOSAL_SECS: u64 = 24 * 3600;
/// 경보가 이만큼 다시 울리지 않아야 풀린 것으로 본다(초).
pub const CLEAR_SECS: u64 = 300;
/// 끝난 것을 남기는 날수와 개수
pub const KEEP_DAYS: u64 = 90;
pub const KEEP_CLOSED: usize = 500;
pub const MAX_SUMMARY: usize = 4 << 10;
/// 저장하는 요청의 크기. 넘으면 제안하지 않는다.
pub const MAX_REQUEST: usize = 24 << 10;

const HOUR: u64 = 3600;
const DAY: u64 = 86_400;
const MAX_RULES: usize = 64;
const MAX_DETAIL: usize = 500;

/// 정책이 허용하는 조치. 삭제, 권한, 비밀은 제안 종류에 아예 없다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum RemediationAction {
    VmStart,
    VmReboot,
    VmMigrate,
    VmShutdown,
    /// 강제 정지
    VmStop,
    /// 설정을 이전 리비전으로 되돌리기
    HistoryRestore,
    /// 매니페스트 적용
    Apply,
    NodeDrain,
}

impl RemediationAction {
    /// 도우미의 제안이 어느 조치인가. 만들기 초안은 승인할 수 없으므로 없다.
    pub fn of(kind: AiProposalKind, action: Option<&str>) -> Option<Self> {
        Some(match (kind, action) {
            (AiProposalKind::VmAction, Some("start")) => Self::VmStart,
            (AiProposalKind::VmAction, Some("reboot")) => Self::VmReboot,
            (AiProposalKind::VmAction, Some("migrate")) => Self::VmMigrate,
            (AiProposalKind::VmAction, Some("shutdown")) => Self::VmShutdown,
            (AiProposalKind::VmAction, Some("stop")) => Self::VmStop,
            (AiProposalKind::HistoryRestore, _) => Self::HistoryRestore,
            (AiProposalKind::Apply, _) => Self::Apply,
            (AiProposalKind::NodeDrain, _) => Self::NodeDrain,
            _ => return None,
        })
    }

    /// VM 조치의 동작 이름(`AiProposalView.action`)
    pub fn vm_action(self) -> Option<&'static str> {
        self.as_str().strip_prefix("vm-")
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::VmStart => "vm-start",
            Self::VmReboot => "vm-reboot",
            Self::VmMigrate => "vm-migrate",
            Self::VmShutdown => "vm-shutdown",
            Self::VmStop => "vm-stop",
            Self::HistoryRestore => "history-restore",
            Self::Apply => "apply",
            Self::NodeDrain => "node-drain",
        }
    }

    /// 설정을 바꾸는 조치인가. 경보가 그대로면 되돌리기를 권한다.
    pub fn changes_settings(self) -> bool {
        matches!(self, Self::HistoryRestore | Self::Apply)
    }
}

/// 정책(Raft 리소스, 폴더 없음). 만들고 고치기는 루트 `cluster.admin`이다. 경보 하나에 여럿이 맞으면 이름순 첫째다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RemediationPolicySpec {
    /// 켜면 경보가 울릴 때 클러스터 자료가 도우미의 공급자로 간다(기본 꺼짐).
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub enabled: bool,
    /// 경보 규칙 이름. 비우면 모든 규칙이다.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub rules: Vec<String>,
    #[serde(default = "warning")]
    #[cfg_attr(feature = "openapi", schema(default = "warning"))]
    pub min_severity: Severity,
    /// 조사 계정(사용자 id). 이 계정이 볼 수 있는 대상만 조사하고, 할 수 있는 조치만 제안한다.
    pub account: Uuid,
    #[serde(default = "default_actions")]
    pub actions: BTreeSet<RemediationAction>,
    /// 필요한 승인 수(1 또는 2). 2면 서로 다른 사용자여야 한다.
    #[serde(default = "one")]
    #[cfg_attr(feature = "openapi", schema(default = 1, minimum = 1, maximum = 2))]
    pub approvals: u32,
    /// 실행한 뒤 경보가 풀리기를 기다리는 시간(5~120분)
    #[serde(default = "ten")]
    #[cfg_attr(feature = "openapi", schema(default = 10, minimum = 5, maximum = 120))]
    pub verify_minutes: u32,
    /// 한 시간에 시작하는 조사 수(1~20)
    #[serde(default = "four")]
    #[cfg_attr(feature = "openapi", schema(default = 4, minimum = 1, maximum = 20))]
    pub max_per_hour: u32,
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub language: RemediationLanguage,
}

/// AI가 요약을 쓰는 언어
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "lowercase")]
pub enum RemediationLanguage {
    #[default]
    Ko,
    En,
}

fn warning() -> Severity {
    Severity::Warning
}

fn default_actions() -> BTreeSet<RemediationAction> {
    use RemediationAction::{HistoryRestore, VmMigrate, VmReboot, VmStart};
    BTreeSet::from([VmStart, VmReboot, VmMigrate, HistoryRestore])
}

fn one() -> u32 {
    1
}

fn ten() -> u32 {
    10
}

fn four() -> u32 {
    4
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RemediationPolicyStatus {}

impl ResourceSpec for RemediationPolicySpec {
    const KIND: Kind = Kind::RemediationPolicy;
    type Status = RemediationPolicyStatus;
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum RemediationPolicyError {
    #[error("rules must be at most {MAX_RULES} alert rule names")]
    Rules,
    #[error("actions is empty; allow at least one")]
    NoActions,
    #[error("approvals must be 1 or 2")]
    Approvals,
    #[error("verify_minutes must be 5-120")]
    VerifyMinutes,
    #[error("max_per_hour must be 1-20")]
    MaxPerHour,
}

impl RemediationPolicySpec {
    pub fn validate(&self) -> Result<(), RemediationPolicyError> {
        use RemediationPolicyError as E;
        let bad_name = |r: &String| r.is_empty() || r.len() > 128;
        if self.rules.len() > MAX_RULES || self.rules.iter().any(bad_name) {
            return Err(E::Rules);
        }
        if self.actions.is_empty() {
            return Err(E::NoActions);
        }
        if !(1..=2).contains(&self.approvals) {
            return Err(E::Approvals);
        }
        if !(5..=120).contains(&self.verify_minutes) {
            return Err(E::VerifyMinutes);
        }
        if !(1..=20).contains(&self.max_per_hour) {
            return Err(E::MaxPerHour);
        }
        Ok(())
    }

    fn matches(&self, a: &AlertView) -> bool {
        self.enabled
            && a.severity >= self.min_severity
            && (self.rules.is_empty() || self.rules.contains(&a.rule_name))
    }
}

// ---- 조치 제안 ----

/// 경보 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RemediationAlert {
    pub rule: Uuid,
    pub rule_name: String,
    pub severity: Severity,
    pub condition: String,
    pub subject: AlertSubject,
    /// 조건이 참이 된 때(유닉스 초)
    pub since: u64,
}

impl RemediationAlert {
    fn of(a: &AlertView) -> Self {
        Self {
            rule: a.rule,
            rule_name: a.rule_name.clone(),
            severity: a.severity,
            condition: a.condition.clone(),
            subject: a.subject.clone(),
            since: secs(a.since),
        }
    }

    /// [`AlertSubject::key`]
    pub fn key(&self) -> String {
        self.subject.key(self.rule)
    }
}

fn secs(ms: i64) -> u64 {
    u64::try_from(ms / 1000).unwrap_or(0)
}

/// 조치 제안(리더가 만든다). 이름은 `fix-<시각>-<번호>` 꼴이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RemediationSpec {
    pub policy: Uuid,
    pub policy_name: String,
    pub account: Uuid,
    /// 조사를 맡은 노드(도우미의 공급자에 연결할 수 있는 노드)
    pub node: Uuid,
    /// 조사하는 경보
    pub alert: RemediationAlert,
    /// 함께 울린 경보(20개까지)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub related: Vec<RemediationAlert>,
    /// 함께 울린 경보의 수
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub related_total: u32,
    /// 한꺼번에 울린 경보를 하나로 묶었다.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub storm: bool,
    pub opened: u64,
    /// 만들 때의 정책 값
    pub approvals: u32,
    pub verify_minutes: u32,
    pub language: RemediationLanguage,
}

impl ResourceSpec for RemediationSpec {
    const KIND: Kind = Kind::Remediation;
    type Status = RemediationStatus;
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum RemediationState {
    /// 도우미가 조사하는 중
    #[default]
    Investigating,
    /// 승인을 기다림
    Proposed,
    Applying,
    /// 실행했고 경보가 풀리는지 보는 중
    Verifying,
    Resolved,
    /// 실행이 실패했거나 경보가 그대로임
    Unresolved,
    /// 조치할 것을 찾지 못함
    NoAction,
    /// 조사하지 못함
    Failed,
    Rejected,
    Expired,
    /// 승인하기 전에 경보가 풀림
    Cleared,
}

impl RemediationState {
    pub fn is_open(self) -> bool {
        matches!(
            self,
            Self::Investigating | Self::Proposed | Self::Applying | Self::Verifying
        )
    }
}

/// 제안한 조치. 미리 보기는 저장하지 않고 볼 때마다 보는 사람의 권한으로 다시 계산한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ProposedAction {
    pub action: RemediationAction,
    pub kind: AiProposalKind,
    /// 승인하면 부를 요청
    pub request: AiProposalRequest,
    /// 대상의 이름(서버가 찾은 것)
    pub target: String,
    pub at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = RemediationApproval))]
pub struct Approval {
    pub user: Uuid,
    pub name: String,
    pub at: u64,
    /// 이 사람이 본 미리 보기의 지문
    pub preview_hash: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RemediationStatus {
    pub state: RemediationState,
    /// AI가 쓴 요약
    #[serde(default)]
    pub summary: String,
    /// 요약과 근거를 보는 데 루트에 있어야 하는 권한: 조사 계정이 로그나 감사 기록을 읽는 데 쓴 것. 없는 사람에게는 비워서 준다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<String>))]
    pub needs: Vec<Privilege>,
    /// 요약의 `[e1]`이 가리키는 근거(표는 뺀다)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<AiEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub proposal: Option<ProposedAction>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approvals: Vec<Approval>,
    /// 실행을 시작한 때
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub applied_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub task: Option<Uuid>,
    /// 경보가 풀린 때(다시 울리면 없어진다)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub clear_since: Option<u64>,
    /// 끝난 때
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub closed_at: Option<u64>,
    /// 끝난 까닭이나 실패한 까닭(영어 한 줄)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// 거절한 사람
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub rejected_by: Option<String>,
}

impl RemediationStatus {
    /// 다음 단계로 넘긴다. 끝나는 단계면 끝난 때를 적는다.
    pub fn enter(&mut self, state: RemediationState, now: u64, detail: &str) {
        self.state = state;
        self.detail = clip(detail, MAX_DETAIL);
        if !state.is_open() {
            self.closed_at = Some(now);
        }
    }

    /// 조사의 결과를 적는다. `allowed`에 없는 조치는 제안하지 않는다.
    pub fn investigated(
        &mut self,
        summary: &str,
        evidence: Vec<AiEvidence>,
        proposal: Option<ProposedAction>,
        allowed: &BTreeSet<RemediationAction>,
        now: u64,
    ) {
        self.summary = clip(summary.trim(), MAX_SUMMARY);
        self.evidence = evidence.into_iter().take(MAX_RELATED).collect();
        for e in &mut self.evidence {
            e.table = None;
            e.objects.clear();
        }
        let Some(p) = proposal else {
            return self.enter(RemediationState::NoAction, now, "");
        };
        let size = serde_json::to_vec(&p.request).map_or(usize::MAX, |b| b.len());
        if !allowed.contains(&p.action) {
            self.enter(
                RemediationState::NoAction,
                now,
                "the policy does not allow the proposed action",
            );
        } else if size > MAX_REQUEST {
            self.enter(
                RemediationState::NoAction,
                now,
                "the proposed change is too large to review here",
            );
        } else {
            self.proposal = Some(p);
            self.enter(RemediationState::Proposed, now, "");
        }
    }
}

/// 새로 조사할 것. `alerts`는 지금 울리는 모든 경보고, `sees`는 그 정책의 조사 계정이 그 경보를 볼 수 있는가다. `node`가 조사를
/// 맡는다.
///
/// 대상마다 하나로 묶고, 꺼진 노드의 VM은 그 노드로 묶고, [`STORM`]보다 많은 대상이 울리면 모두 하나로 묶는다.
pub fn to_open(
    policies: &[RemediationPolicy],
    alerts: &[AlertView],
    all: &[Remediation],
    sees: impl Fn(&RemediationPolicy, &AlertView) -> bool,
    node: Uuid,
    now: u64,
) -> Vec<RemediationSpec> {
    // 조사하고 있거나 쉬고 있는 대상(함께 묶인 것도)
    let resting: BTreeSet<(SubjectKind, Uuid)> = (all.iter())
        .filter(|r| rests(r, now))
        .flat_map(|r| std::iter::once(&r.spec.alert).chain(&r.spec.related))
        .map(|a| (a.subject.kind, a.subject.id))
        .collect();
    let mut by_policy: BTreeMap<&str, (&RemediationPolicy, Vec<&AlertView>)> = BTreeMap::new();
    for a in alerts {
        let ready = a.state == AlertState::Firing
            && a.clear_since.is_none()
            && a.silenced_by.is_none()
            // 이 기능 자신의 경보로는 조사하지 않는다.
            && a.subject.kind != SubjectKind::Remediation
            && secs(a.since) + SETTLE_SECS <= now
            && !resting.contains(&(a.subject.kind, a.subject.id));
        if !ready {
            continue;
        }
        let wants = |p: &&RemediationPolicy| p.spec.matches(a) && sees(p, a);
        if let Some(p) = policies.iter().filter(wants).min_by_key(|p| &p.name) {
            by_policy
                .entry(&p.name)
                .or_insert((p, Vec::new()))
                .1
                .push(a);
        }
    }
    let mut out = Vec::new();
    for (policy, mut found) in by_policy.into_values() {
        let mine = || all.iter().filter(|r| r.spec.policy == policy.id);
        found.retain(|a| !mine().any(|r| rests(r, now) && covers(r, a)));
        let used = mine().filter(|r| r.spec.opened + HOUR > now).count();
        let room = (policy.spec.max_per_hour as usize).saturating_sub(used);
        found.sort_by_key(|a| (rank(a.subject.kind), std::cmp::Reverse(a.severity), a.since));
        out.extend(
            groups(&found)
                .into_iter()
                .take(room)
                .map(|(storm, group)| open(policy, &group, storm, node, now)),
        );
    }
    out
}

/// 열려 있거나 끝나고 쉬는 중이다.
fn rests(r: &Remediation, now: u64) -> bool {
    let rest = match r.status.state {
        RemediationState::Failed => RETRY_SECS,
        _ => REST_SECS,
    };
    r.status.closed_at.is_none_or(|at| at + rest > now)
}

/// 이미 연 묶음과 같은 일인가: 몰려온 경보를 묶은 것이거나 그 노드의 VM이다. 조사하는 동안과 연 지 얼마 안 돼 울린 것만이다 —
/// 승인을 기다리는 동안 새로 생긴 일은 따로 조사한다.
fn covers(r: &Remediation, a: &AlertView) -> bool {
    let together = r.status.state == RemediationState::Investigating
        || secs(a.since) <= r.spec.opened + FOLLOW_SECS;
    together && (r.spec.storm || runs_on(&a.subject, &r.spec.alert.subject))
}

/// `vm`이 노드 `node`의 VM인가
fn runs_on(vm: &AlertSubject, node: &AlertSubject) -> bool {
    node.kind == SubjectKind::Node
        && vm.kind == SubjectKind::Vm
        && vm.node.as_deref() == Some(node.name.as_str())
}

/// 원인에 가까운 대상부터
fn rank(kind: SubjectKind) -> u8 {
    match kind {
        SubjectKind::Node => 0,
        SubjectKind::Pool => 1,
        SubjectKind::Vm => 2,
        _ => 3,
    }
}

/// 차례대로 놓인 경보를 조사할 묶음으로 나눈다. 묶음의 첫째가 조사할 경보다.
fn groups<'a>(found: &[&'a AlertView]) -> Vec<(bool, Vec<&'a AlertView>)> {
    let mut out: Vec<Vec<&AlertView>> = Vec::new();
    for a in found {
        let home = out.iter_mut().find(|g| {
            let head = &g[0].subject;
            let same = (head.kind, head.id) == (a.subject.kind, a.subject.id);
            same || runs_on(&a.subject, head)
        });
        match home {
            Some(g) => g.push(a),
            None => out.push(vec![a]),
        }
    }
    if out.len() > STORM {
        return vec![(true, found.to_vec())];
    }
    out.into_iter().map(|g| (false, g)).collect()
}

fn open(
    policy: &RemediationPolicy,
    group: &[&AlertView],
    storm: bool,
    node: Uuid,
    now: u64,
) -> RemediationSpec {
    let related = &group[1..];
    RemediationSpec {
        policy: policy.id,
        policy_name: policy.name.clone(),
        account: policy.spec.account,
        node,
        alert: RemediationAlert::of(group[0]),
        related: (related.iter().take(MAX_RELATED))
            .map(|a| RemediationAlert::of(a))
            .collect(),
        related_total: u32::try_from(related.len()).unwrap_or(u32::MAX),
        storm,
        opened: now,
        approvals: policy.spec.approvals,
        verify_minutes: policy.spec.verify_minutes,
        language: policy.spec.language,
    }
}

/// 승인 하나를 더한 결과
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Approved {
    /// 필요한 수가 찼다. 실행한다.
    Ready,
    /// 다른 사람의 승인을 더 기다린다.
    Waiting,
    /// 이 사람은 같은 미리 보기를 이미 승인했다.
    Already,
}

/// 승인을 더한다. 앞사람이 본 미리 보기와 다르면 앞의 승인은 버리고 처음부터 다시 받는다.
pub fn approve(approvals: &mut Vec<Approval>, new: Approval, needed: u32) -> Approved {
    approvals.retain(|a| a.preview_hash == new.preview_hash);
    if approvals.iter().any(|a| a.user == new.user) {
        return Approved::Already;
    }
    approvals.push(new);
    match approvals.len() >= needed as usize {
        true => Approved::Ready,
        false => Approved::Waiting,
    }
}

/// 지금 그 경보가 어떤가
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertNow {
    Firing,
    Clear,
    /// 평가하는 노드가 답하지 않음
    Unknown,
}

/// 승인을 기다리는 것과 확인하는 것을 앞으로 넘긴다. 바뀐 것이 있으면 새 상태다. `acted`는 조치가 끝난 때다.
pub fn verify(r: &Remediation, alert: AlertNow, acted: u64, now: u64) -> Option<RemediationStatus> {
    use RemediationState as S;
    let mut next = r.status.clone();
    match alert {
        AlertNow::Firing => next.clear_since = None,
        AlertNow::Clear => {
            next.clear_since.get_or_insert(now);
        }
        AlertNow::Unknown => {}
    }
    let settled = next.clear_since.is_some_and(|at| at + CLEAR_SECS <= now);
    match r.status.state {
        S::Proposed if settled => next.enter(S::Cleared, now, "the alert cleared before approval"),
        S::Proposed
            if (r.status.proposal.as_ref()).is_some_and(|p| p.at + PROPOSAL_SECS <= now) =>
        {
            next.enter(S::Expired, now, "nobody decided within 24 hours");
        }
        S::Verifying if settled => next.enter(S::Resolved, now, ""),
        S::Verifying => {
            let until = acted + u64::from(r.spec.verify_minutes) * 60;
            // 막 풀린 경보는 다시 울리지 않는지 마저 본다.
            let waiting = next.clear_since.is_some() && now < until + CLEAR_SECS;
            if now >= until && !waiting {
                let why = match alert {
                    AlertNow::Unknown => "the node that evaluates the alert did not answer",
                    _ => "the alert is still firing after the action",
                };
                next.enter(S::Unresolved, now, why);
            }
        }
        S::Proposed => {}
        _ => return None,
    }
    (next != r.status).then_some(next)
}

/// 지울 것: 끝난 지 90일이 지났거나, 끝난 것이 500개를 넘어 가장 먼저 끝난 것
pub fn expired(all: &[Remediation], now: u64) -> Vec<Uuid> {
    let mut closed: Vec<(u64, Uuid)> = (all.iter())
        .filter_map(|r| Some((r.status.closed_at?, r.id)))
        .collect();
    closed.sort_unstable_by(|a, b| b.cmp(a));
    (closed.into_iter().enumerate())
        .filter(|(n, (at, _))| *n >= KEEP_CLOSED || at + KEEP_DAYS * DAY < now)
        .map(|(_, (_, id))| id)
        .collect()
}

#[cfg(test)]
mod tests;
