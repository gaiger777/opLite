//! 복구 증명(계획 202): 정한 시각마다 백업을 격리된 네트워크에서 켜 보고 결과를 서명한 보고서로 남긴다.
//!
//! 일정([`RecoveryProof`])의 회차는 오래 증명하지 않은 VM부터 [`choose`]로 고르고, 차례로 복구 시험
//! ([`crate::recovery_check`])을 하나씩 돌린다. 상태 기계 [`plan`]은 순수 함수라 리더가 바뀌어도 기록에서 이어 간다.
//! 고른 VM은 결과가 무엇이든 보고서([`report`])에 남는다.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::backup::Backup;
use crate::backup_job::{BackupJobError, JobSchedule, VmSelector, next_run};
use crate::guest_tools::clip;
use crate::recovery_check::{
    BootState, CheckState, CheckWait, DEFAULT_SETTLE_SECS, DEFAULT_TIMEOUT_SECS, MAX_SETTLE_SECS,
    MAX_TIMEOUT_SECS, MIN_TIMEOUT_SECS, RecoveryCheck, is_test_vm, recovery_points,
};
use crate::resource::{Kind, NameError, Resource, ResourceSpec, validate_name};
use crate::vm::Vm;

pub mod report;

pub type RecoveryProof = Resource<RecoveryProofSpec, RecoveryProofStatus>;

/// 회차가 만든 복구 시험에 다는 라벨(값은 `<일정 id>/<회차>`)
pub const RECOVERY_PROOF_LABEL: &str = "orbivisor.io/recovery-proof";

pub const MAX_PER_RUN: u32 = 100;
pub const DEFAULT_PER_RUN: u32 = 10;
pub const MAX_AGE_DAYS: u32 = 365;
pub const DEFAULT_AGE_DAYS: u32 = 30;
/// 회차 하나의 시간 상한(초). 넘으면 남은 VM은 건너뛰고 다음 회차가 그 VM부터 한다.
pub const WINDOW_SECS: u64 = 6 * 3600;

const DAY: u64 = 86_400;
/// 상태에 남기는 까닭의 최대 바이트
const MAX_DETAIL: usize = 500;

/// 어디까지 확인하나
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ProofLevel {
    /// VM마다 할 수 있는 데까지: 게스트 에이전트가 있으면 앱 검사까지(검사가 없으면 에이전트까지), 없으면 계속 켜져 있는지
    #[default]
    Auto,
    Running,
    Agent,
    App,
}

/// 복구 증명 일정(Raft 리소스, 폴더 없음). 만들고 고치기는 루트 `cluster.admin`이다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RecoveryProofSpec {
    /// 증명할 VM
    pub vms: VmSelector,
    pub schedule: JobSchedule,
    #[serde(default = "yes")]
    #[cfg_attr(feature = "openapi", schema(default = true))]
    pub enabled: bool,
    /// 시험 VM 디스크를 둘 풀
    pub pool: String,
    /// 원본 네트워크 → 격리 네트워크. 맵에 없는 것은 회차가 거품 네트워크를 만든다.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub networks: BTreeMap<String, String>,
    #[serde(default)]
    pub level: ProofLevel,
    /// 회차마다 시험할 VM 수(1~100)
    #[serde(default = "default_per_run")]
    #[cfg_attr(feature = "openapi", schema(default = 10, minimum = 1, maximum = 100))]
    pub per_run: u32,
    /// 이 날수 안에 증명하지 못한 VM은 기한이 지난 것이다(1~365).
    #[serde(default = "default_age")]
    #[cfg_attr(feature = "openapi", schema(default = 30, minimum = 1, maximum = 365))]
    pub max_age_days: u32,
    #[serde(default = "default_timeout")]
    #[cfg_attr(
        feature = "openapi",
        schema(default = 900, minimum = 60, maximum = 3600)
    )]
    pub timeout_secs: u64,
    #[serde(default = "default_settle")]
    #[cfg_attr(feature = "openapi", schema(default = 60, minimum = 0, maximum = 600))]
    pub settle_secs: u64,
    /// 복원을 시작해 판정까지 걸려도 되는 시간(초). 넘으면 `slow`로 적는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub target_rto_secs: Option<u64>,
}

fn yes() -> bool {
    true
}

fn default_per_run() -> u32 {
    DEFAULT_PER_RUN
}

fn default_age() -> u32 {
    DEFAULT_AGE_DAYS
}

fn default_timeout() -> u64 {
    DEFAULT_TIMEOUT_SECS
}

fn default_settle() -> u64 {
    DEFAULT_SETTLE_SECS
}

impl ResourceSpec for RecoveryProofSpec {
    const KIND: Kind = Kind::RecoveryProof;
    type Status = RecoveryProofStatus;
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum RecoveryProofError {
    #[error("vms selects nothing; give all, names or labels")]
    NoVms,
    #[error(transparent)]
    Schedule(#[from] BackupJobError),
    #[error(transparent)]
    Name(#[from] NameError),
    #[error("per_run must be 1-{MAX_PER_RUN}")]
    PerRun,
    #[error("max_age_days must be 1-{MAX_AGE_DAYS}")]
    MaxAge,
    #[error("timeout_secs must be {MIN_TIMEOUT_SECS}-{MAX_TIMEOUT_SECS}")]
    Timeout,
    #[error("settle_secs must be 0-{MAX_SETTLE_SECS} and less than timeout_secs")]
    Settle,
    #[error("target_rto_secs must be at least 1")]
    TargetRto,
}

impl RecoveryProofSpec {
    pub fn validate(&self) -> Result<(), RecoveryProofError> {
        let nothing = match &self.vms {
            VmSelector::All => false,
            VmSelector::Names(names) => names.is_empty(),
            VmSelector::Labels(labels) => labels.is_empty(),
        };
        if nothing {
            return Err(RecoveryProofError::NoVms);
        }
        self.schedule.validate()?;
        validate_name(&self.pool)?;
        for (from, to) in &self.networks {
            validate_name(from)?;
            validate_name(to)?;
        }
        if !(1..=MAX_PER_RUN).contains(&self.per_run) {
            return Err(RecoveryProofError::PerRun);
        }
        if !(1..=MAX_AGE_DAYS).contains(&self.max_age_days) {
            return Err(RecoveryProofError::MaxAge);
        }
        if !(MIN_TIMEOUT_SECS..=MAX_TIMEOUT_SECS).contains(&self.timeout_secs) {
            return Err(RecoveryProofError::Timeout);
        }
        if self.settle_secs > MAX_SETTLE_SECS || self.settle_secs >= self.timeout_secs {
            return Err(RecoveryProofError::Settle);
        }
        if self.target_rto_secs == Some(0) {
            return Err(RecoveryProofError::TargetRto);
        }
        Ok(())
    }

    /// 이 VM의 백업으로 확인할 단계. 에이전트 채널이 없으면 `agent`·`app`을 청했어도 하지 못하므로 None이다.
    pub fn wait_for(&self, backup: &Backup) -> Option<CheckWait> {
        let channel = backup.spec.vm_spec.agent_channel();
        match (self.level, channel) {
            (ProofLevel::Running, _) | (ProofLevel::Auto, false) => Some(CheckWait::Running),
            (ProofLevel::Agent, true) => Some(CheckWait::Agent),
            (ProofLevel::App | ProofLevel::Auto, true) => Some(CheckWait::App),
            (ProofLevel::Agent | ProofLevel::App, false) => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct RecoveryProofStatus {
    /// 다음 회차(유닉스 초). 꺼진 일정이면 없다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub next_run: Option<u64>,
    /// 도는 회차
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub run: Option<ProofRun>,
    /// 끝낸 회차 수(마지막 보고서의 번호)
    pub runs: u64,
    /// 마지막 보고서 본문의 SHA-256. 다음 보고서가 가리킨다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub last_report: Option<String>,
    /// VM id → 마지막 증명
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub proven: BTreeMap<Uuid, Proven>,
    /// VM id → 마지막 시도의 결과(건너뛴 것은 뺀다). 늘 실패하는 VM이 다른 VM의 차례를 막지 않게 한다.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub last: BTreeMap<Uuid, ProofOutcome>,
    /// 다음 회차가 차례와 상관없이 시험할 VM(사람이 청한 것). 비면 차례대로 고른다.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub wanted: Vec<Uuid>,
}

/// 증명된 VM
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Proven {
    /// 판정한 시각(유닉스 초)
    pub at: u64,
    /// 켜 본 백업을 만든 시각
    pub point_at: u64,
    pub level: CheckWait,
    /// 복원을 시작해 판정까지(초)
    pub secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ProofRun {
    /// 회차 번호(1부터)
    pub number: u64,
    pub started_at: u64,
    pub items: Vec<ProofItem>,
}

/// 회차가 고른 VM 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ProofItem {
    pub vm: Uuid,
    pub name: String,
    /// 켜 볼 백업. 믿을 백업이 없으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub point: Option<ProofPoint>,
    /// 만든 복구 시험 id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub check: Option<Uuid>,
    /// 정하기 전이면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub outcome: Option<ProofOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ProofPoint {
    pub backup: Uuid,
    pub name: String,
    pub created_at: u64,
    /// 사는 곳: 백업 풀 이름 또는 `store:<저장소 이름>`
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct ProofOutcome {
    pub result: ProofResult,
    /// 정한 시각(유닉스 초)
    pub at: u64,
    /// 확인한 단계. 켜지 못했으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub level: Option<CheckWait>,
    /// 복원을 시작해 판정까지(초)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub secs: Option<u64>,
    /// 목표 시간을 넘김
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub slow: bool,
    /// 까닭(영어 한 줄)
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ProofResult {
    Proven,
    Failed,
    /// 믿을 백업이 없음
    NoPoint,
    /// 시험하지 못함(회차 시간·풀의 여유가 모자람, 일정을 끔). 다음 회차의 처음이다.
    Skipped,
}

impl ProofOutcome {
    /// 켜 보지 못하고 정한 결과
    pub fn unchecked(result: ProofResult, now: u64, detail: impl Into<String>) -> Self {
        Self {
            result,
            at: now,
            level: None,
            secs: None,
            slow: false,
            detail: detail.into(),
        }
    }
}

impl RecoveryProof {
    /// 이 일정이 맡는 VM인지. 템플릿과 복구 시험·DR 시험이 잠깐 만든 VM은 뺀다.
    pub fn covers(&self, vm: &Vm) -> bool {
        self.spec.vms.matches(vm) && !vm.spec.template && !is_test_vm(&vm.labels)
    }

    /// 회차 `number`의 복구 시험에 다는 라벨 값
    pub fn label(&self, number: u64) -> String {
        format!("{}/{number}", self.id)
    }
}

/// 회차에 시험할 VM을 고른다: 마지막 시도가 오래된 것부터(한 적 없는 것이 먼저, 같으면 이름) `per_run`대. 사람이 청한 VM이
/// 있으면 그것 모두.
pub fn choose(proof: &RecoveryProof, vms: &[Vm], backups: &[Backup], now: u64) -> Vec<ProofItem> {
    let (spec, status) = (&proof.spec, &proof.status);
    let mut mine: Vec<&Vm> = (vms.iter().filter(|vm| proof.covers(vm)))
        .filter(|vm| status.wanted.is_empty() || status.wanted.contains(&vm.id))
        .collect();
    mine.sort_by_key(|vm| (status.last.get(&vm.id).map_or(0, |o| o.at), &vm.name));
    if status.wanted.is_empty() {
        mine.truncate(spec.per_run as usize);
    }
    mine.into_iter()
        .map(|vm| {
            let point = choose_point(backups, vm.id, now);
            ProofItem {
                vm: vm.id,
                name: vm.name.clone(),
                point: point.as_ref().ok().cloned(),
                check: None,
                outcome: point.err(),
            }
        })
        .collect()
}

/// 이 VM에서 켜 볼 백업. 믿을 것이 없으면 그 결과다.
pub fn choose_point(backups: &[Backup], vm: Uuid, now: u64) -> Result<ProofPoint, ProofOutcome> {
    let found = recovery_points(backups, vm, None);
    let mut points = found.points.iter();
    if let Some(p) = points.find(|p| Some(p.backup) == found.recommended) {
        return Ok(ProofPoint {
            backup: p.backup,
            name: p.name.clone(),
            created_at: p.created_at,
            target: p.target.clone(),
        });
    }
    let detail = match found.points.first() {
        None => "the VM has no backup".into(),
        Some(newest) => format!(
            "no backup can be trusted; the newest one is {}: {}",
            newest.name, newest.reason
        ),
    };
    let detail = clip(&detail, MAX_DETAIL);
    Err(ProofOutcome::unchecked(ProofResult::NoPoint, now, detail))
}

/// 기한이 지난 VM: 고른 VM 가운데 `max_age_days` 안에 증명하지 못한 것(이름 차례). 만든 지 그만큼 되지 않은 VM은 뺀다.
pub fn overdue<'a>(proof: &RecoveryProof, vms: &'a [Vm], now: u64) -> Vec<&'a Vm> {
    let since = now.saturating_sub(u64::from(proof.spec.max_age_days) * DAY);
    let mut late: Vec<&Vm> = vms
        .iter()
        .filter(|vm| proof.covers(vm))
        .filter(|vm| match proof.status.proven.get(&vm.id) {
            Some(p) => p.at < since,
            None => created_at(vm.id).is_some_and(|at| at < since),
        })
        .collect();
    late.sort_by(|a, b| a.name.cmp(&b.name));
    late
}

/// UUIDv7에 든 만든 시각(유닉스 초)
fn created_at(id: Uuid) -> Option<u64> {
    id.get_timestamp().map(|t| t.to_unix().0)
}

/// [`plan`]이 보는 것
#[derive(Debug, Clone, Default)]
pub struct ProofObservation {
    pub now: u64,
    /// 이 회차가 만든 복구 시험(id → 시험). 지워졌으면 없다.
    pub checks: HashMap<Uuid, RecoveryCheck>,
    /// 다른 복구 시험이 돌고 있다(사람이 부른 것이 먼저다).
    pub busy: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProofAction {
    /// 회차를 시작한다: [`choose`]로 고른 것을 적는다.
    Begin,
    /// `items[index]`의 복구 시험을 만든다.
    Check {
        index: usize,
    },
    /// `items[index]`의 결과를 적는다.
    Record {
        index: usize,
        outcome: ProofOutcome,
    },
    /// 보고서를 만들고 회차를 닫는다.
    Finish,
    /// 다음 회차 시각만 적는다.
    Schedule(Option<u64>),
    Wait,
}

/// 다음 할 일 하나
pub fn plan(proof: &RecoveryProof, obs: &ProofObservation) -> ProofAction {
    let (spec, status, now) = (&proof.spec, &proof.status, obs.now);
    let Some(run) = &status.run else {
        // 일정을 고치면 API가 `next_run`을 비운다.
        return match (spec.enabled, status.next_run) {
            (false, None) => ProofAction::Wait,
            (false, Some(_)) => ProofAction::Schedule(None),
            (true, None) => ProofAction::Schedule(Some(next_run(&spec.schedule, now))),
            (true, Some(at)) if at <= now => ProofAction::Begin,
            (true, Some(_)) => ProofAction::Wait,
        };
    };
    let Some((index, item)) = (run.items.iter().enumerate()).find(|(_, i)| i.outcome.is_none())
    else {
        return ProofAction::Finish;
    };
    let undecided = |result, detail: &str| ProofAction::Record {
        index,
        outcome: ProofOutcome::unchecked(result, now, detail),
    };
    let Some(check) = item.check else {
        if now >= run.started_at + WINDOW_SECS {
            return undecided(ProofResult::Skipped, "the run took longer than 6 hours");
        }
        if !spec.enabled {
            return undecided(ProofResult::Skipped, "the schedule was turned off");
        }
        return match obs.busy {
            true => ProofAction::Wait,
            false => ProofAction::Check { index },
        };
    };
    let Some(check) = obs.checks.get(&check) else {
        return undecided(ProofResult::Failed, "the recovery check was deleted");
    };
    // 뒷정리가 끝나지 않는 시험이 일정을 붙잡지 않게 한다. 판정이 났으면 그것을 적는다.
    let decided = (check.status.attempts.last()).is_some_and(|a| a.result.is_some());
    let late = |windows: u64| now >= run.started_at + windows * WINDOW_SECS;
    match check.status.state {
        CheckState::Cancelled => {
            undecided(ProofResult::Skipped, "the recovery check was cancelled")
        }
        state if state.is_finished() || (decided && late(1)) => ProofAction::Record {
            index,
            outcome: judged(spec, check, now),
        },
        _ if late(2) => undecided(ProofResult::Failed, "the recovery check did not finish"),
        _ => ProofAction::Wait,
    }
}

/// 끝난 복구 시험의 결과
fn judged(spec: &RecoveryProofSpec, check: &RecoveryCheck, now: u64) -> ProofOutcome {
    let attempt = check.status.attempts.last();
    let level = attempt.and_then(|a| a.level);
    // `app`을 청한 일정은 검사가 없는 게스트를 증명된 것으로 치지 않는다.
    let short = spec.level == ProofLevel::App && level.is_some_and(|l| l != CheckWait::App);
    let passed = !short && attempt.is_some_and(|a| a.result == Some(BootState::Ok));
    let secs = attempt.and_then(|a| Some(a.decided_at?.saturating_sub(a.started_at)));
    ProofOutcome {
        result: match passed {
            true => ProofResult::Proven,
            false => ProofResult::Failed,
        },
        at: attempt.and_then(|a| a.decided_at).unwrap_or(now),
        level,
        secs,
        slow: passed && spec.target_rto_secs.is_some_and(|max| secs > Some(max)),
        detail: match level {
            // 시험의 글에는 게스트가 알린 OS 이름이 있다. 게스트가 보고서의 뜻을 바꾸지 못하게 우리 글만 적는다.
            Some(level) if passed || short => confirmed(level, check.spec.wait).into(),
            _ => attempt.map_or_else(String::new, |a| clip(&a.detail, MAX_DETAIL)),
        },
    }
}

/// 확인한 단계의 글
fn confirmed(level: CheckWait, wanted: CheckWait) -> &'static str {
    match level {
        CheckWait::Running => "the VM kept running",
        CheckWait::Agent if wanted == CheckWait::App => {
            "the guest agent answered; the guest has no app health checks to run"
        }
        CheckWait::Agent => "the guest agent answered",
        CheckWait::Ip => "the guest reported an address",
        CheckWait::App => "the app health checks passed",
    }
}

impl RecoveryProofStatus {
    /// 고른 VM들로 회차를 시작한다. 켜 볼 백업이 없는 VM은 결과를 곧바로 남긴다.
    pub fn begin(&mut self, items: Vec<ProofItem>, now: u64) {
        let decided = (items.iter()).filter_map(|i| Some((i.vm, i.outcome.clone()?)));
        self.last.extend(decided);
        self.run = Some(ProofRun {
            number: self.runs + 1,
            started_at: now,
            items,
        });
        self.wanted.clear();
        self.next_run = None;
    }

    /// 시험해 보려 했으나 할 수 없던 것(백업 없음, 풀의 여유가 모자람)을 적는다. 늘 그런 VM이 다른 VM의 차례를 막지 않게 건너뛴 것도 시도로 친다.
    pub fn record_tried(&mut self, index: usize, outcome: ProofOutcome) {
        if let Some(item) = self.run.as_ref().and_then(|r| r.items.get(index)) {
            self.last.insert(item.vm, outcome.clone());
        }
        self.record(index, outcome);
    }

    /// 다음 회차를 다시 정하게 한다(일정이 바뀜). 청해 둔 VM도 함께 물린다.
    pub fn reschedule(&mut self) {
        self.next_run = None;
        self.wanted.clear();
    }

    /// `items[index]`의 결과를 적고 VM의 마지막 시도·증명을 고친다.
    pub fn record(&mut self, index: usize, outcome: ProofOutcome) {
        let Some(item) = self.run.as_mut().and_then(|r| r.items.get_mut(index)) else {
            return;
        };
        if let (ProofResult::Proven, Some(level), Some(secs), Some(point)) =
            (outcome.result, outcome.level, outcome.secs, &item.point)
        {
            let proven = Proven {
                at: outcome.at,
                point_at: point.created_at,
                level,
                secs,
            };
            self.proven.insert(item.vm, proven);
        }
        // 건너뛴 VM은 다음 회차의 처음이다.
        if outcome.result != ProofResult::Skipped {
            self.last.insert(item.vm, outcome.clone());
        }
        item.outcome = Some(outcome);
    }

    /// 없어진 VM의 기록을 지운다.
    pub fn forget(&mut self, exists: impl Fn(Uuid) -> bool) {
        self.proven.retain(|id, _| exists(*id));
        self.last.retain(|id, _| exists(*id));
    }
}

#[cfg(test)]
mod tests;
