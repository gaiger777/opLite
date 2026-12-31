//! 깨끗한 복구 지점 찾기와 복구 시험(계획 108 설계 §2·§3).
//!
//! [`recovery_points`]는 VM 하나의 백업을 새것부터 판정해(깨끗함·의심 뒤·의심·검증 실패·부팅 실패·체인 깨짐) 권하는 복구
//! 지점을 고르는 순수 함수다. 복구 시험([`RecoveryCheck`])은 백업 후보를 차례로 거품 네트워크(밖과 끊긴 SDN 네트워크)에
//! 복원해 켜 보고 결과를 백업의 `status.boot_check`에 남긴다. 상태 기계 [`plan`]도 순수 함수다: 리더 스케줄러는 몇 초마다
//! 시험과 관찰([`CheckObservation`])을 넣어 다음 할 일 하나([`CheckAction`])를 받고, 할 일을 Task·API 부름으로 바꾼 뒤 그
//! 결과를 [`RecoveryCheckStatus::record`]로 적어 저장한다(`Update`면 그 상태를 그대로 쓴다). 같은 입력이면 같은 출력이라
//! 리더가 바뀌어도 기록에서 이어 간다(DR 실행과 같은 꼴 — [`crate::dr`]).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::backup::{Backup, BackupPhase, BackupTarget, VerifyState};
use crate::dr::{MAX_NAME, TaskOutcome, fit_name, has_global};
use crate::guest::{GuestHealth, GuestInfo};
use crate::resource::{Kind, NameError, Resource, ResourceSpec, validate_name};
use crate::vm::VmSpec;

pub type RecoveryCheck = Resource<RecoveryCheckSpec, RecoveryCheckStatus>;

/// 시험 하나의 백업 후보 수 상한
pub const MAX_CANDIDATES: usize = 5;
/// "후보 차례로 검증"의 기본 후보 수(CLI `--count`)
pub const DEFAULT_CANDIDATES: usize = 3;
/// 켠 뒤 기다림 한도(초)의 기본·범위
pub const DEFAULT_TIMEOUT_SECS: u64 = 900;
pub const MIN_TIMEOUT_SECS: u64 = 60;
pub const MAX_TIMEOUT_SECS: u64 = 3600;
/// 통과하려면 실행이 이어져야 하는 시간(초)의 기본·상한
pub const DEFAULT_SETTLE_SECS: u64 = 60;
pub const MAX_SETTLE_SECS: u64 = 600;
/// 클러스터에 동시에 도는(`pending`·`running`) 시험 수 상한 — 시험 VM이 풀·메모리를 먹는다.
pub const MAX_ACTIVE: usize = 2;
/// 끝났고 남은 것이 없는 시험을 이만큼만 남긴다(리더 틱이 오래된 것부터 지움).
pub const KEEP_FINISHED: usize = 50;

/// 시험 VM·거품 네트워크에 다는 라벨(값은 시험 id). 지우기·치우기는 이 라벨이 맞는 것만 한다.
pub const RECOVERY_CHECK_LABEL: &str = "orbivisor.io/recovery-check";
/// 클러스터가 잠깐 만든 시험 VM(복구 시험, DR 시험)에 다는 라벨. 사용자는 붙이거나 바꿀 수 없다([`drop_test_labels`]): 이 라벨이 있는 VM은
/// 예약 백업과 정기 복구 테스트에서 빠진다.
const TEST_LABELS: [&str; 2] = [RECOVERY_CHECK_LABEL, crate::dr::DR_TEST_LABEL];

/// 클러스터가 시험하려고 잠깐 만든 VM인지
pub fn is_test_vm(labels: &BTreeMap<String, String>) -> bool {
    TEST_LABELS.iter().any(|l| labels.contains_key(*l))
}

/// 사용자가 준 라벨에서 시험 VM의 라벨을 뺀다. 이미 그 값으로 달려 있던 것은 둔다.
pub fn drop_test_labels(current: &BTreeMap<String, String>, next: &mut BTreeMap<String, String>) {
    for l in TEST_LABELS {
        if next.get(l) != current.get(l) {
            next.remove(l);
        }
    }
}
/// 시험 VM 이름 꼬리 `<vm>-chk`
pub const CHECK_VM_SUFFIX: &str = "-chk";
/// 거품 네트워크 이름 머리 `rc-<id 8자>-<n>`
pub const BUBBLE_PREFIX: &str = "rc-";

/// 오류 코드(API `code`)
pub const ERR_INVALID: &str = "recovery_check_invalid";
pub const ERR_NETWORK_REQUIRED: &str = "recovery_check_network_required";
pub const ERR_NOT_ISOLATED: &str = "recovery_check_not_isolated";
pub const ERR_BUSY: &str = "recovery_check_busy";
pub const ERR_NOT_KEPT: &str = "recovery_check_not_kept";
pub const ERR_LEFTOVERS: &str = "recovery_check_leftovers";

fn is_false(b: &bool) -> bool {
    !*b
}

// ---- 복구 지점 찾기(§2.1) ----

/// [`recovery_points`]의 답
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RecoveryPoints {
    /// 그 VM의 `ready` 백업 모두(새것부터)
    pub points: Vec<RecoveryPoint>,
    /// 권하는 복구 지점(백업 id): 자르기 앞의 `clean`·`dismissed` 가운데 가장 새것. 없으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub recommended: Option<Uuid>,
    /// 무엇으로 잘랐나. 자르지 않았으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub cutoff: Option<Cutoff>,
}

/// 자르는 시각: 이 시각 이후(같거나 뒤)에 만든 백업은 믿지 않는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Cutoff {
    /// 유닉스 초
    pub at: u64,
    pub reason: CutoffReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum CutoffReason {
    /// 오탐으로 표시하지 않은 의심 백업 가운데 가장 이른 것
    Suspicion { backup: Uuid, name: String },
    /// 요청의 `before`(공격 시각)
    Before,
}

/// 백업 하나의 판정
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RecoveryPoint {
    pub backup: Uuid,
    pub name: String,
    /// 만든 시각(유닉스 초)
    pub created_at: u64,
    /// 사는 곳: 백업 풀 이름 또는 `store:<저장소 이름>`
    pub target: String,
    pub verdict: PointVerdict,
    /// 신뢰도(`clean`·`dismissed`에서만 뜻이 있다)
    pub confidence: Confidence,
    /// 사람이 읽는 까닭(영어 한 줄)
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum PointVerdict {
    /// 자르기 앞이고 흠이 없다
    Clean,
    /// 의심이었으나 오탐으로 표시함(깨끗하게 본다)
    Dismissed,
    /// 자르는 시각 이후에 만듦(암호화가 시작된 뒤라 믿지 않는다)
    AfterSuspicion,
    /// 오탐으로 표시하지 않은 의심 백업
    Suspicious,
    /// 청크 검증 실패
    VerifyFailed,
    /// 부팅 검증 실패
    BootFailed,
    /// 증분 체인의 조상이 없거나 `ready`가 아니거나 검증에 실패함
    BrokenChain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = PointConfidence))]
#[serde(rename_all = "kebab-case")]
pub enum Confidence {
    /// 부팅 검증 통과
    BootChecked,
    /// 청크 검증 통과
    Verified,
    Unchecked,
}

/// VM `vm`(id — 지운 VM도)의 `ready` 백업(풀·저장소·받은 사본)을 판정하고 권하는 복구 지점을 고른다(설계 §2.1).
/// 자르는 시각은 오탐으로 표시하지 않은 의심 백업 가운데 가장 이른 것의 `created_at`과 `before` 가운데 이른 것이고,
/// 풀 백업도 시각으로 자른다. 만든 시각이 없는 백업은 시각을 견줄 수 없어 뺀다.
pub fn recovery_points(backups: &[Backup], vm: Uuid, before: Option<u64>) -> RecoveryPoints {
    let by_id: HashMap<Uuid, &Backup> = backups.iter().map(|b| (b.id, b)).collect();
    let mut mine: Vec<(&Backup, u64)> = backups
        .iter()
        .filter(|b| b.spec.vm == vm && b.status.phase == BackupPhase::Ready)
        .filter_map(|b| b.status.created_at.map(|at| (b, at)))
        .collect();
    mine.sort_by_key(|(b, at)| Reverse((*at, b.id)));
    // 가장 이른 미해제 의심 — 둘째 의심은 첫 공격이 이어진 것이거나 새 공격이라 첫 의심 앞이 안전하다(설계 §11.1).
    let first = mine
        .iter()
        .filter(|(b, _)| b.status.suspicion.as_ref().is_some_and(|s| s.is_active()))
        .min_by_key(|(b, at)| (*at, b.id));
    let cutoff = match (first, before) {
        (Some((_, at)), Some(t)) if t < *at => Some(Cutoff {
            at: t,
            reason: CutoffReason::Before,
        }),
        (Some((b, at)), _) => Some(Cutoff {
            at: *at,
            reason: CutoffReason::Suspicion {
                backup: b.id,
                name: b.name.clone(),
            },
        }),
        (None, Some(t)) => Some(Cutoff {
            at: t,
            reason: CutoffReason::Before,
        }),
        (None, None) => None,
    };
    let points: Vec<RecoveryPoint> = mine
        .iter()
        .map(|(b, at)| {
            let (verdict, reason) = judge(b, *at, cutoff.as_ref(), &by_id);
            RecoveryPoint {
                backup: b.id,
                name: b.name.clone(),
                created_at: *at,
                target: target(b),
                verdict,
                confidence: confidence(b),
                reason,
            }
        })
        .collect();
    // 신뢰도는 적기만 하고 고르는 순서는 새것 우선이다(설계 §11.2).
    let recommended = points
        .iter()
        .find(|p| matches!(p.verdict, PointVerdict::Clean | PointVerdict::Dismissed))
        .map(|p| p.backup);
    RecoveryPoints {
        points,
        recommended,
        cutoff,
    }
}

/// 판정과 까닭. 앞의 것이 이긴다: 의심 > 의심 뒤 > 검증 실패 > 부팅 실패 > 체인 깨짐 > 오탐 표시 > 깨끗함
fn judge(
    b: &Backup,
    at: u64,
    cutoff: Option<&Cutoff>,
    by_id: &HashMap<Uuid, &Backup>,
) -> (PointVerdict, String) {
    let s = &b.status;
    if let Some(susp) = s.suspicion.as_ref().filter(|x| x.is_active()) {
        return (PointVerdict::Suspicious, susp.reason.clone());
    }
    if let Some(c) = cutoff.filter(|c| at >= c.at) {
        let reason = match &c.reason {
            CutoffReason::Suspicion { name, .. } => {
                format!("made at or after suspicious backup {name}")
            }
            CutoffReason::Before => "made at or after the given time".to_string(),
        };
        return (PointVerdict::AfterSuspicion, reason);
    }
    if let Some(v) = s.verify.as_ref().filter(|v| v.state == VerifyState::Failed) {
        let reason = match (&v.error, v.bad_chunks) {
            (Some(e), _) => format!("verification failed: {e}"),
            (None, 0) => "verification failed".to_string(),
            (None, n) => format!("verification failed: {n} bad chunks"),
        };
        return (PointVerdict::VerifyFailed, reason);
    }
    if let Some(c) = s
        .boot_check
        .as_ref()
        .filter(|c| c.state == BootState::Failed)
    {
        return (
            PointVerdict::BootFailed,
            format!("boot check failed: {}", c.detail),
        );
    }
    if let Some(why) = chain_break(b, by_id) {
        return (PointVerdict::BrokenChain, why);
    }
    if let Some(susp) = &s.suspicion {
        let reason = match &susp.dismissed_by {
            Some(u) => format!("suspicion dismissed by {u}"),
            None => "suspicion dismissed".to_string(),
        };
        return (PointVerdict::Dismissed, reason);
    }
    let base = if b.spec.store.is_some() {
        "no suspicion"
    } else {
        // 풀 백업은 의심 판정이 없다(시각으로만 자른다).
        "pool backup, not assessed for suspicion"
    };
    let reason = match confidence(b) {
        Confidence::BootChecked => format!("{base}; boot check passed"),
        Confidence::Verified => format!("{base}; verified"),
        Confidence::Unchecked => base.to_string(),
    };
    (PointVerdict::Clean, reason)
}

/// 증분 체인(`status.parent`)의 조상 가운데 없거나 `ready`가 아니거나 검증에 실패한 것의 까닭(고리도 깨짐)
fn chain_break(b: &Backup, by_id: &HashMap<Uuid, &Backup>) -> Option<String> {
    let mut cur = b;
    for _ in 0..=by_id.len() {
        let p = cur.status.parent?;
        let Some(parent) = by_id.get(&p) else {
            return Some(format!("parent backup {p} is missing"));
        };
        if parent.status.phase != BackupPhase::Ready {
            return Some(format!("parent backup {} is not ready", parent.name));
        }
        if parent
            .status
            .verify
            .as_ref()
            .is_some_and(|v| v.state == VerifyState::Failed)
        {
            return Some(format!("parent backup {} failed verification", parent.name));
        }
        cur = parent;
    }
    Some("the incremental chain loops".to_string())
}

fn confidence(b: &Backup) -> Confidence {
    if b.status
        .boot_check
        .as_ref()
        .is_some_and(|c| c.state == BootState::Ok)
    {
        Confidence::BootChecked
    } else if b
        .status
        .verify
        .as_ref()
        .is_some_and(|v| v.state == VerifyState::Ok)
    {
        Confidence::Verified
    } else {
        Confidence::Unchecked
    }
}

fn target(b: &Backup) -> String {
    match b.spec.target() {
        Ok(BackupTarget::Pool(p)) => p.to_string(),
        Ok(BackupTarget::Store(s)) => format!("store:{s}"),
        Err(_) => b.spec.pool.clone(),
    }
}

// ---- 부팅 검증 결과(백업 `status.boot_check`) ----

/// 백업 하나의 마지막 부팅 검증 결과(복구 시험이 씀 — 늘 마지막 것 하나)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct BootCheck {
    /// 결과를 쓴 시각(유닉스 초)
    pub at: u64,
    pub state: BootState,
    /// 무엇을 기다렸나
    pub wait: CheckWait,
    /// 통과·실패 까닭
    pub detail: String,
    /// 결과를 낸 복구 시험 id
    pub check: Uuid,
    /// 게스트 에이전트가 알린 OS. 모르면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub os: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum BootState {
    Ok,
    Failed,
}

// ---- 복구 시험 리소스(§3.1) ----

/// 무엇을 보면 통과인가
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum CheckWait {
    /// 실행이 `settle_secs` 동안 이어짐
    #[default]
    Running,
    /// 그 위에 게스트 에이전트가 답함
    Agent,
    /// 그 위에 게스트가 전역 주소를 하나 이상 알림
    Ip,
    /// 에이전트가 답하고 게스트의 앱 건강 검사(`health.d`, 계획 158)가 모두 통과함(계획 202). 검사가 없는 게스트는 에이전트까지만
    /// 보고 통과하며, 그 사실을 [`CheckAttempt::level`]과 `detail`에 적는다.
    App,
}

impl CheckWait {
    /// 백업한 VM에 맞는 기본 기다림: 게스트 에이전트 채널이 있으면 `agent`, 없으면 `running`(설계 §11.7)
    pub fn default_for(spec: &VmSpec) -> Self {
        if spec.agent_channel() {
            Self::Agent
        } else {
            Self::Running
        }
    }

    /// 게스트 에이전트가 있어야 하는 기다림인지(채널 없는 VM에 청하면 400)
    pub fn needs_agent(self) -> bool {
        matches!(self, Self::Agent | Self::Ip | Self::App)
    }
}

/// 시험 하나(Raft 리소스, 이름은 서버가 `<vm 이름>-<YYYYMMDD-HHMMSS>`로 정함, 폴더 없음). spec은 만들 때 정하고 바꾸지 않는다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RecoveryCheckSpec {
    /// 시험할 백업 후보(차례대로, 1~[`MAX_CANDIDATES`]개, 같은 VM)
    pub backups: Vec<Uuid>,
    /// 시험 VM 디스크를 둘 풀
    pub pool: String,
    /// 시험 VM을 둘 노드. 없으면 배치가 고른다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub node: Option<String>,
    /// 원본 네트워크 → 사람이 고른 격리 네트워크. 맵에 없는 원본 네트워크는 거품을 만든다.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub networks: BTreeMap<String, String>,
    /// 무엇을 기다리나(API가 만들 때 [`CheckWait::default_for`]로 채워 늘 쓴다)
    #[serde(default)]
    pub wait: CheckWait,
    /// 켠 뒤 기다림 한도(초, [`MIN_TIMEOUT_SECS`]~[`MAX_TIMEOUT_SECS`])
    #[serde(default = "default_timeout")]
    #[cfg_attr(
        feature = "openapi",
        schema(default = 900, minimum = 60, maximum = 3600)
    )]
    pub timeout_secs: u64,
    /// 실행이 이만큼 이어져야 통과(초, 0~[`MAX_SETTLE_SECS`], `timeout_secs`보다 작게) — 부팅 고리·커널 패닉 뒤 꺼짐을
    /// 잡는다.
    #[serde(default = "default_settle")]
    #[cfg_attr(feature = "openapi", schema(default = 60, minimum = 0, maximum = 600))]
    pub settle_secs: u64,
    /// 격리 복원: 통과한 VM을 치우지 않고 거품 안에서 켜 둔다.
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub keep: bool,
    /// `networks` 맵 대상이 밖과 닿아도(브리지·공급자·라우터) 진행
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub allow_routed_networks: bool,
}

fn default_timeout() -> u64 {
    DEFAULT_TIMEOUT_SECS
}

fn default_settle() -> u64 {
    DEFAULT_SETTLE_SECS
}

impl ResourceSpec for RecoveryCheckSpec {
    const KIND: Kind = Kind::RecoveryCheck;
    type Status = RecoveryCheckStatus;
}

/// spec 검증 오류(API 400 `recovery_check_invalid`)
#[derive(Debug, Error, PartialEq, Eq)]
pub enum RecoveryCheckError {
    #[error("give 1 to {MAX_CANDIDATES} backups")]
    Candidates,
    #[error("backup {0} is listed twice")]
    Duplicate(Uuid),
    #[error(transparent)]
    Name(#[from] NameError),
    #[error("timeout_secs must be {MIN_TIMEOUT_SECS}-{MAX_TIMEOUT_SECS}")]
    Timeout,
    #[error("settle_secs must be 0-{MAX_SETTLE_SECS} and less than timeout_secs")]
    Settle,
}

impl RecoveryCheckSpec {
    /// 형식 검사: 후보 수·겹침, 풀·노드·네트워크 맵 이름, 기다림 한도. 백업이 있는지·`ready`인지·같은 VM인지는 API가 본다.
    pub fn validate(&self) -> Result<(), RecoveryCheckError> {
        if self.backups.is_empty() || self.backups.len() > MAX_CANDIDATES {
            return Err(RecoveryCheckError::Candidates);
        }
        for (i, b) in self.backups.iter().enumerate() {
            if self.backups[..i].contains(b) {
                return Err(RecoveryCheckError::Duplicate(*b));
            }
        }
        validate_name(&self.pool)?;
        if let Some(n) = &self.node {
            validate_name(n)?;
        }
        for (from, to) in &self.networks {
            validate_name(from)?;
            validate_name(to)?;
        }
        if !(MIN_TIMEOUT_SECS..=MAX_TIMEOUT_SECS).contains(&self.timeout_secs) {
            return Err(RecoveryCheckError::Timeout);
        }
        if self.settle_secs > MAX_SETTLE_SECS || self.settle_secs >= self.timeout_secs {
            return Err(RecoveryCheckError::Settle);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = RecoveryCheckState))]
#[serde(rename_all = "kebab-case")]
pub enum CheckState {
    /// 막 만듦(스케줄러가 아직 보지 않음)
    #[default]
    Pending,
    Running,
    /// 후보 하나가 통과함(시험 VM·거품은 치움)
    Passed,
    /// 모든 후보가 실패함
    Failed,
    /// 격리 복원: 통과한 VM을 거품 안에 켜 둠(뒷정리·운영으로 넘기기를 기다림)
    Kept,
    /// 켜 둔 VM을 운영으로 넘김(계획 108-2)
    Promoted,
    Cancelled,
}

impl CheckState {
    /// 끝났는지(스케줄러가 더 하지 않는다)
    pub fn is_finished(self) -> bool {
        matches!(
            self,
            Self::Passed | Self::Failed | Self::Promoted | Self::Cancelled
        )
    }

    /// 도는지([`MAX_ACTIVE`]가 세는 것)
    pub fn is_active(self) -> bool {
        matches!(self, Self::Pending | Self::Running)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct RecoveryCheckStatus {
    pub state: CheckState,
    /// 후보마다 하나(시작한 것만, 차례대로)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub attempts: Vec<CheckAttempt>,
    /// 이 시험이 쓰는 거품: 원본 네트워크 → 거품 이름. 시도들이 함께 쓰고 시험이 끝날 때 지운다(`kept`면 남김).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub bubbles: BTreeMap<String, String>,
    /// 통과한 백업
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub passed: Option<Uuid>,
    #[serde(skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub cancel_requested: bool,
    /// `kept` 시험의 뒷정리를 청함
    #[serde(skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub cleanup_requested: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub started_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub finished_at: Option<u64>,
    /// 치우기·결과 쓰기의 마지막 오류(다음 걸음에 다시 한다). 성공하면 지운다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
    /// 운영으로 넘기기를 청함(`kept`일 때만, 설계 §3.3 — 계획 108-2). 스케줄러가 VM을 끄고 NIC를 되돌리고 라벨을 떼고
    /// 거품을 지운 뒤 `promoted`로 끝낸다.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub promote: Option<PromoteRequest>,
}

/// 운영으로 넘기기 요청(설계 §3.3)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = RecoveryPromoteRequest))]
#[serde(default)]
pub struct PromoteRequest {
    /// 원본 네트워크 → 넘긴 VM의 NIC를 붙일 네트워크. 맵에 없는 원본은 원본 그대로다.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub networks: BTreeMap<String, String>,
    /// NIC를 되돌리고 라벨을 뗐다(남은 일은 거품 지우기)
    #[serde(skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub remapped: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum AttemptPhase {
    /// 거품을 만든다
    Networks,
    Restoring,
    Starting,
    /// 켰고 기다림을 본다
    Waiting,
    /// 통과로 정함(부팅 결과를 쓰고 치우거나 켜 둔다)
    Passed,
    /// 실패로 정함(켜졌던 VM이면 부팅 결과를 쓰고 치운다)
    Failed,
    /// 시험 VM을 끄고 지운다
    Cleaning,
    Cleaned,
}

/// 후보 하나의 시도
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CheckAttempt {
    pub backup: Uuid,
    pub backup_name: String,
    pub phase: AttemptPhase,
    /// 통과·실패. 정하기 전이거나 취소했으면 쓰지 않는다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub result: Option<BootState>,
    /// 시험 VM 이름(복원하기 전에 정함)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub vm: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub vm_id: Option<Uuid>,
    /// 이 시도의 VM이 붙는 거품 이름
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub networks: Vec<String>,
    /// 지금 기다리는 Task(복원·켜기·끄기·디스크 지우기)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub task: Option<Uuid>,
    pub started_at: u64,
    /// 켜진 시각. 켜지 못했으면 없다(그때는 부팅 결과를 백업에 쓰지 않는다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub booted_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub finished_at: Option<u64>,
    /// 게스트 에이전트가 답했으면 본 것
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub guest: Option<GuestSeen>,
    /// 통과·실패 까닭
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub detail: String,
    /// 부팅 결과를 백업에 썼다
    #[serde(default, skip_serializing_if = "is_false")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub boot_recorded: bool,
    /// 통과·실패를 정한 시각(계획 202). 옛 기록에는 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub decided_at: Option<u64>,
    /// 통과했으면 실제로 확인한 단계(계획 202)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub level: Option<CheckWait>,
}

/// 게스트 에이전트가 알린 것
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct GuestSeen {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub os: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub hostname: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<String>, default))]
    pub ips: Vec<IpAddr>,
    /// 앱 건강 검사. 아직 돌리지 않았으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub health: Option<GuestHealth>,
}

impl From<&GuestInfo> for GuestSeen {
    fn from(info: &GuestInfo) -> Self {
        Self {
            os: info.os.as_ref().and_then(|o| o.display()),
            hostname: info.hostname.clone(),
            ips: info
                .interfaces
                .iter()
                .flat_map(|n| n.addresses.iter().map(|a| a.ip))
                .collect(),
            health: info.health.clone(),
        }
    }
}

// ---- 이름 ----

/// 시험 VM 이름 `<vm>-chk`(63자에 맞게 줄이고 해시). `taken`이 참이면(이미 있는 VM) `<vm>-chk-2`, `-3`…
pub fn check_vm_name(vm_name: &str, taken: impl Fn(&str) -> bool) -> String {
    let first = fit_name(vm_name, CHECK_VM_SUFFIX, MAX_NAME);
    if !taken(&first) {
        return first;
    }
    (2u32..)
        .map(|n| fit_name(vm_name, &format!("{CHECK_VM_SUFFIX}-{n}"), MAX_NAME))
        .find(|name| !taken(name))
        .unwrap_or(first)
}

/// 거품 네트워크 이름 `rc-<시험 id 끝 8자>-<n>`(`n`은 1부터). UUIDv7의 앞 8자는 시각이라 같은 1분 안에 만든 시험끼리
/// 겹치므로 무작위인 끝 8자를 쓴다.
pub fn bubble_name(check: Uuid, n: usize) -> String {
    let id = check.simple().to_string();
    format!("{BUBBLE_PREFIX}{}-{n}", &id[id.len() - 8..])
}

// ---- 관찰과 할 일(§3.2) ----

/// 스케줄러가 한 번 본 것. 상태 기계의 입력이다.
#[derive(Debug, Clone, Default)]
pub struct CheckObservation {
    /// 지금(유닉스 초)
    pub now: u64,
    /// 시도가 가리키는 Task의 결과. 없으면(지워짐) VM으로 판단한다.
    pub tasks: BTreeMap<Uuid, TaskOutcome>,
    /// spec의 후보 백업(없어진 것은 빠진다)
    pub backups: BTreeMap<Uuid, BackupSeen>,
    /// 지금 시도의 VM(시도의 `vm` 이름이고 이 시험의 라벨이 붙은 것). 없으면 `None`
    pub vm: Option<VmSeen>,
    /// 이 시험의 라벨이 붙은 네트워크 이름
    pub networks: BTreeSet<String>,
    /// 이 클러스터의 VM 이름 모두(시험 VM 이름 짓기)
    pub taken_names: BTreeSet<String>,
}

/// 후보 백업에서 본 것
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BackupSeen {
    pub name: String,
    /// 만든 때의 VM 이름
    pub vm_name: String,
    pub ready: bool,
    /// 백업한 VM의 NIC 네트워크(나온 차례, 겹치지 않게)
    pub networks: Vec<String>,
}

impl BackupSeen {
    pub fn of(b: &Backup) -> Self {
        let mut networks: Vec<String> = Vec::new();
        for nic in &b.spec.vm_spec.nics {
            if !networks.contains(&nic.network) {
                networks.push(nic.network.clone());
            }
        }
        Self {
            name: b.name.clone(),
            vm_name: b.spec.vm_name.clone(),
            ready: b.status.phase == BackupPhase::Ready,
            networks,
        }
    }
}

/// 시험 VM에서 본 것
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmSeen {
    pub id: Uuid,
    /// QEMU가 돈다
    pub running: bool,
    /// 지금 실행이 시작된 시각(유닉스 초). 모르면 없다.
    pub running_since: Option<u64>,
    /// 게스트 에이전트가 답했으면 그 정보
    pub guest: Option<GuestSeen>,
}

/// 스케줄러가 할 일. 부수 효과가 있는 것의 결과는 [`RecoveryCheckStatus::record`]로 적는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckAction {
    /// 거품 SDN 네트워크 `name`을 만든다(원본 `like`의 서브넷을 본떠 라우터·업링크 없이, 시험 라벨). 이미 이 시험의
    /// 것이면 `Done`.
    CreateBubble { name: String, like: String },
    /// 백업을 `vm_name`으로 복원하는 Task(네트워크 맵·시험 라벨, 풀·노드는 spec). 결과는 `Restored`. 이 시험의 라벨이
    /// 붙은 그 이름의 VM이 이미 있으면 다시 만들지 않는다.
    Restore {
        backup: Uuid,
        vm_name: String,
        networks: BTreeMap<String, String>,
    },
    /// `vm-start` Task. 결과는 `Task`.
    Start { vm: String },
    /// 강제로 끄는 Task. 결과는 `Task`(이미 꺼졌으면 `Done`).
    Stop { vm: String },
    /// 꺼진 시험 VM을 지우고 디스크 지우기 Task를 낸다(라벨 확인 뒤). 결과는 `Task` 또는 `Done`(디스크 없음·이미 없음).
    DeleteVm { vm_id: Uuid },
    /// 거품 네트워크를 지운다(라벨 확인 뒤). 이미 없으면 `Done`.
    DeleteBubble { name: String },
    /// 백업 `status.boot_check`를 쓴다(백업이 없어졌으면 `Done`).
    RecordBoot { backup: Uuid, boot: BootCheck },
    /// 운영으로 넘기기: 꺼진 시험 VM의 NIC 네트워크를 `networks`(지금 네트워크 → 대상)대로 바꾸고 시험 라벨을 뗀다(라벨
    /// 확인 뒤). 결과는 `Done`. 실패하면 넘기기 요청을 거두고 `error`에 적는다(시험은 `kept` 그대로).
    Promote {
        vm_id: Uuid,
        networks: BTreeMap<String, String>,
    },
    /// 상태를 이대로 쓴다.
    Update(Box<RecoveryCheckStatus>),
    /// 할 일 없음(Task·부팅을 기다림, 또는 끝남)
    Wait,
}

/// 할 일의 결과
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckResult {
    Task(Uuid),
    /// 복원 Task와 그 Task가 만들 VM의 id
    Restored {
        task: Uuid,
        vm: Uuid,
    },
    Done,
    Failed(String),
}

impl RecoveryCheckStatus {
    /// `action`의 결과를 적는다. 거품 만들기·복원·켜기가 실패하면 지금 시도가 실패하고, 끄기·지우기·결과 쓰기가 실패하면
    /// `error`에 적고 다음 걸음에 다시 한다.
    pub fn record(&mut self, action: &CheckAction, result: CheckResult) {
        let attempt = self.attempts.last_mut();
        match result {
            CheckResult::Failed(e) => {
                let why = match action {
                    CheckAction::CreateBubble { name, .. } => {
                        format!("cannot create isolated network {name}: {e}")
                    }
                    CheckAction::Restore { .. } => format!("restore failed: {e}"),
                    CheckAction::Start { .. } => format!("cannot start: {e}"),
                    CheckAction::Promote { .. } => {
                        self.promote = None;
                        self.error = Some(format!("cannot promote: {e}"));
                        return;
                    }
                    // 치우기·결과 쓰기는 다음 걸음에 다시 한다.
                    _ => {
                        self.error = Some(e);
                        return;
                    }
                };
                if let Some(a) = attempt.filter(|a| !a.is_closing()) {
                    fail(a, why);
                }
            }
            CheckResult::Task(t) => {
                self.error = None;
                if let Some(a) = attempt {
                    a.task = Some(t);
                }
            }
            CheckResult::Restored { task, vm } => {
                self.error = None;
                if let Some(a) = attempt {
                    a.task = Some(task);
                    a.vm_id = Some(vm);
                }
            }
            CheckResult::Done => {
                self.error = None;
                if let (CheckAction::RecordBoot { .. }, Some(a)) = (action, attempt) {
                    a.boot_recorded = true;
                }
                if let (CheckAction::Promote { .. }, Some(p)) = (action, self.promote.as_mut()) {
                    p.remapped = true;
                }
            }
        }
    }
}

impl CheckAttempt {
    fn new(backup: Uuid, seen: Option<&BackupSeen>, now: u64) -> Self {
        let mut a = Self {
            backup,
            backup_name: seen.map_or_else(|| backup.to_string(), |b| b.name.clone()),
            phase: AttemptPhase::Networks,
            result: None,
            vm: None,
            vm_id: None,
            networks: Vec::new(),
            task: None,
            started_at: now,
            booted_at: None,
            finished_at: None,
            guest: None,
            detail: String::new(),
            boot_recorded: false,
            decided_at: None,
            level: None,
        };
        match seen {
            None => fail(&mut a, "backup is gone".into()),
            Some(b) if !b.ready => fail(&mut a, "backup is not ready".into()),
            Some(_) => {}
        }
        a
    }

    /// 치우는 중이거나 치웠는지
    fn is_closing(&self) -> bool {
        matches!(self.phase, AttemptPhase::Cleaning | AttemptPhase::Cleaned)
    }
}

fn fail(a: &mut CheckAttempt, detail: String) {
    a.phase = AttemptPhase::Failed;
    a.result = Some(BootState::Failed);
    a.detail = detail;
}

/// 사람이 읽는 시간(`15m`·`1h`·`90s`)
fn dur(secs: u64) -> String {
    if secs > 0 && secs.is_multiple_of(3600) {
        format!("{}h", secs / 3600)
    } else if secs > 0 && secs.is_multiple_of(60) {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}

/// Task 결과. Task가 없어졌으면 `done`(그 단계가 바라던 것)으로 판단한다.
fn outcome(obs: &CheckObservation, task: Uuid, done: bool) -> TaskOutcome {
    match obs.tasks.get(&task) {
        Some(o) => o.clone(),
        None if done => TaskOutcome::Succeeded,
        None => TaskOutcome::Failed(format!("task {task} is gone")),
    }
}

fn update(status: RecoveryCheckStatus) -> CheckAction {
    CheckAction::Update(Box::new(status))
}

/// 마지막 시도를 `f`로 바꾼 상태를 쓴다.
fn update_attempt(s: &RecoveryCheckStatus, f: impl FnOnce(&mut CheckAttempt)) -> CheckAction {
    let mut next = s.clone();
    if let Some(a) = next.attempts.last_mut() {
        f(a);
    }
    update(next)
}

/// 이 백업의 NIC 네트워크 가운데 사람이 맵으로 주지 않은 것(거품이 맡을 것)
fn needs<'a>(spec: &RecoveryCheckSpec, b: &'a BackupSeen) -> Vec<&'a String> {
    b.networks
        .iter()
        .filter(|n| !spec.networks.contains_key(*n))
        .collect()
}

/// 다음 할 일 하나(설계 §3.2). 순수 함수다.
pub fn plan(check: &RecoveryCheck, obs: &CheckObservation) -> CheckAction {
    let mut action = step(check, obs);
    if let CheckAction::Update(next) = &mut action
        && let Some(a) = next.attempts.last_mut()
        && a.result.is_some()
    {
        a.decided_at.get_or_insert(obs.now);
    }
    action
}

fn step(check: &RecoveryCheck, obs: &CheckObservation) -> CheckAction {
    let spec = &check.spec;
    let s = &check.status;
    let now = obs.now;
    match s.state {
        CheckState::Passed | CheckState::Failed | CheckState::Promoted | CheckState::Cancelled => {
            return CheckAction::Wait;
        }
        CheckState::Pending => {
            let mut next = s.clone();
            if s.cancel_requested {
                next.state = CheckState::Cancelled;
                next.finished_at = Some(now);
            } else {
                next.state = CheckState::Running;
                next.started_at = Some(now);
                if next.attempts.is_empty()
                    && let Some(b) = spec.backups.first()
                {
                    next.attempts
                        .push(CheckAttempt::new(*b, obs.backups.get(b), now));
                }
            }
            return update(next);
        }
        CheckState::Kept => {
            // 뒷정리(또는 취소)나 넘기기를 청할 때까지 VM·거품을 남긴다.
            if !(s.cleanup_requested || s.cancel_requested) {
                return match (&s.promote, s.attempts.last()) {
                    (Some(p), Some(a)) => promoting(check, a, p, obs),
                    _ => CheckAction::Wait,
                };
            }
            let mut next = s.clone();
            next.state = CheckState::Running;
            if let Some(a) = next.attempts.last_mut() {
                a.phase = AttemptPhase::Cleaning;
            }
            return update(next);
        }
        CheckState::Running => {}
    }
    let Some(a) = s.attempts.last() else {
        return next_or_finish(check, obs);
    };
    if s.cancel_requested && !a.is_closing() {
        return update_attempt(s, |a| {
            a.phase = AttemptPhase::Cleaning;
            if a.result.is_none() {
                a.detail = "cancelled".into();
            }
        });
    }
    match a.phase {
        AttemptPhase::Networks => networks(check, a, obs),
        AttemptPhase::Restoring => restoring(check, a, obs),
        AttemptPhase::Starting => starting(s, a, obs),
        AttemptPhase::Waiting => waiting(check, a, obs),
        AttemptPhase::Passed | AttemptPhase::Failed => decided(check, a, obs),
        AttemptPhase::Cleaning => cleaning(s, a, obs),
        AttemptPhase::Cleaned => next_or_finish(check, obs),
    }
}

/// 거품 이름을 먼저 상태에 적고(리더가 바뀌어도 같은 이름) 없는 것을 만든 뒤 시험 VM 이름을 정한다.
fn networks(check: &RecoveryCheck, a: &CheckAttempt, obs: &CheckObservation) -> CheckAction {
    let s = &check.status;
    let Some(b) = obs.backups.get(&a.backup) else {
        return update_attempt(s, |a| fail(a, "backup is gone".into()));
    };
    let needs = needs(&check.spec, b);
    if let Some(need) = needs.iter().find(|n| !s.bubbles.contains_key(**n)) {
        let mut next = s.clone();
        let name = bubble_name(check.id, s.bubbles.len() + 1);
        next.bubbles.insert((*need).clone(), name);
        return update(next);
    }
    let names: Vec<String> = needs.iter().map(|n| s.bubbles[*n].clone()).collect();
    for (need, name) in needs.iter().zip(&names) {
        if !obs.networks.contains(name) {
            return CheckAction::CreateBubble {
                name: name.clone(),
                like: (*need).clone(),
            };
        }
    }
    let vm = check_vm_name(&b.vm_name, |n| obs.taken_names.contains(n));
    update_attempt(s, |a| {
        a.phase = AttemptPhase::Restoring;
        a.vm = Some(vm);
        a.networks = names;
    })
}

fn restoring(check: &RecoveryCheck, a: &CheckAttempt, obs: &CheckObservation) -> CheckAction {
    let s = &check.status;
    match a.task {
        Some(t) => match outcome(obs, t, obs.vm.is_some()) {
            TaskOutcome::Running => CheckAction::Wait,
            TaskOutcome::Succeeded => {
                let id = obs.vm.as_ref().map(|v| v.id);
                update_attempt(s, |a| {
                    a.phase = AttemptPhase::Starting;
                    a.task = None;
                    a.vm_id = id.or(a.vm_id);
                })
            }
            TaskOutcome::Failed(e) => {
                update_attempt(s, |a| fail(a, format!("restore failed: {e}")))
            }
        },
        None => {
            let (Some(vm_name), Some(b)) = (&a.vm, obs.backups.get(&a.backup)) else {
                return update_attempt(s, |a| fail(a, "backup is gone".into()));
            };
            // 백업 VM에 있는 원본만 맵에 넣는다(복원 맵 검사가 모르는 원본을 거절한다).
            let networks = b
                .networks
                .iter()
                .filter_map(|n| {
                    let to = check.spec.networks.get(n).or_else(|| s.bubbles.get(n))?;
                    Some((n.clone(), to.clone()))
                })
                .collect();
            CheckAction::Restore {
                backup: a.backup,
                vm_name: vm_name.clone(),
                networks,
            }
        }
    }
}

fn starting(s: &RecoveryCheckStatus, a: &CheckAttempt, obs: &CheckObservation) -> CheckAction {
    let Some(vm) = &obs.vm else {
        return update_attempt(s, |a| fail(a, "the restored VM is gone".into()));
    };
    let to_waiting = |s: &RecoveryCheckStatus| {
        let booted = vm.running_since.unwrap_or(obs.now);
        let id = vm.id;
        update_attempt(s, |a| {
            a.phase = AttemptPhase::Waiting;
            a.task = None;
            a.booted_at = Some(booted);
            a.vm_id = Some(id);
        })
    };
    match a.task {
        Some(t) => match outcome(obs, t, vm.running) {
            TaskOutcome::Running => CheckAction::Wait,
            TaskOutcome::Succeeded => to_waiting(s),
            TaskOutcome::Failed(e) => update_attempt(s, |a| fail(a, format!("cannot start: {e}"))),
        },
        // 켜기 Task를 적기 전에 리더가 바뀌었으면 VM이 이미 돈다.
        None if vm.running => to_waiting(s),
        None => match &a.vm {
            Some(name) => CheckAction::Start { vm: name.clone() },
            None => update_attempt(s, |a| fail(a, "the restored VM is gone".into())),
        },
    }
}

/// 통과: 실행이 `settle_secs` 동안 이어지고, `agent`면 에이전트가 답하고, `ip`면 전역 주소가 보임. 실행이 끊기면 곧 실패,
/// 켠 뒤 `timeout_secs`가 지나면 실패.
fn waiting(check: &RecoveryCheck, a: &CheckAttempt, obs: &CheckObservation) -> CheckAction {
    let spec = &check.spec;
    let s = &check.status;
    let now = obs.now;
    let since = a.booted_at.unwrap_or(now);
    let Some(vm) = &obs.vm else {
        return update_attempt(s, |a| fail(a, "the VM is gone".into()));
    };
    if !vm.running {
        let why = format!("VM stopped after {}", dur(now.saturating_sub(since)));
        return update_attempt(s, |a| fail(a, why));
    }
    let up = vm.running_since.unwrap_or(since);
    let settled = now >= up.saturating_add(spec.settle_secs);
    let global = vm
        .guest
        .as_ref()
        .and_then(|g| g.ips.iter().find(|ip| has_global(std::slice::from_ref(ip))));
    let health = vm.guest.as_ref().and_then(|g| g.health.as_ref());
    let met = settled
        && match spec.wait {
            CheckWait::Running => true,
            CheckWait::Agent => vm.guest.is_some(),
            CheckWait::Ip => global.is_some(),
            CheckWait::App => health.is_some_and(|h| h.failed.is_empty()),
        };
    let guest = vm.guest.clone();
    if met {
        let answered = match guest.as_ref().and_then(|g| g.os.as_deref()) {
            Some(os) => format!("guest agent answered ({os})"),
            None => "guest agent answered".to_string(),
        };
        // 검사가 없는 게스트는 에이전트까지만 확인한 것이다.
        let checked = health.is_some_and(|h| h.checked);
        let level = match spec.wait {
            CheckWait::App if !checked => CheckWait::Agent,
            wait => wait,
        };
        let detail = match spec.wait {
            CheckWait::Running => format!("VM kept running for {}", dur(now - up)),
            CheckWait::Agent => answered,
            CheckWait::App => match checked {
                true => format!("{answered}; app health checks passed"),
                false => format!("{answered}; the guest agent has no app health checks to run"),
            },
            CheckWait::Ip => format!(
                "guest reported address {}",
                global.copied().unwrap_or(IpAddr::from([0, 0, 0, 0]))
            ),
        };
        let mut next = s.clone();
        next.passed = Some(a.backup);
        if let Some(x) = next.attempts.last_mut() {
            x.phase = AttemptPhase::Passed;
            x.result = Some(BootState::Ok);
            x.level = Some(level);
            x.detail = detail;
            x.guest = guest;
        }
        return update(next);
    }
    if now >= since.saturating_add(spec.timeout_secs) {
        let within = dur(spec.timeout_secs);
        let why = match spec.wait {
            CheckWait::Running => format!(
                "VM did not keep running for {} within {within}",
                dur(spec.settle_secs)
            ),
            CheckWait::Agent => format!("guest agent did not answer within {within}"),
            CheckWait::Ip => format!("guest reported no global address within {within}"),
            CheckWait::App => match (&vm.guest, health) {
                (None, _) => format!("guest agent did not answer within {within}"),
                (_, None) => format!("app health checks did not finish within {within}"),
                (_, Some(h)) => format!(
                    "app health checks still failing after {within}: {}",
                    h.failed.join(", ")
                ),
            },
        };
        return update_attempt(s, |a| {
            fail(a, why);
            a.guest = guest;
        });
    }
    CheckAction::Wait
}

/// 정한 시도: 켜졌던 VM이면 부팅 결과를 백업에 쓰고, `keep`으로 통과했으면 켜 두고, 아니면 치운다.
fn decided(check: &RecoveryCheck, a: &CheckAttempt, obs: &CheckObservation) -> CheckAction {
    let s = &check.status;
    if let (Some(_), false, Some(state)) = (a.booted_at, a.boot_recorded, a.result) {
        return CheckAction::RecordBoot {
            backup: a.backup,
            boot: BootCheck {
                at: obs.now,
                state,
                wait: a.level.unwrap_or(check.spec.wait),
                detail: a.detail.clone(),
                check: check.id,
                os: a.guest.as_ref().and_then(|g| g.os.clone()),
            },
        };
    }
    if a.phase == AttemptPhase::Passed && check.spec.keep {
        let mut next = s.clone();
        next.state = CheckState::Kept;
        return update(next);
    }
    update_attempt(s, |a| a.phase = AttemptPhase::Cleaning)
}

/// 시험 VM을 끄고 지운다(도는 Task — 복원·끄기·디스크 지우기 — 를 먼저 기다림).
fn cleaning(s: &RecoveryCheckStatus, a: &CheckAttempt, obs: &CheckObservation) -> CheckAction {
    if a.task
        .is_some_and(|t| obs.tasks.get(&t) == Some(&TaskOutcome::Running))
    {
        return CheckAction::Wait;
    }
    match &obs.vm {
        Some(vm) if vm.running => CheckAction::Stop {
            vm: a.vm.clone().unwrap_or_default(),
        },
        Some(vm) => CheckAction::DeleteVm { vm_id: vm.id },
        None => {
            let now = obs.now;
            update_attempt(s, |a| {
                a.phase = AttemptPhase::Cleaned;
                a.task = None;
                a.finished_at = Some(now);
            })
        }
    }
}

/// 운영으로 넘기기(설계 §3.3): 켜진 VM을 강제로 끄고, 꺼지면 NIC를 원본(또는 요청 맵의 대상)으로 되돌리고 라벨을 뗀 뒤,
/// 거품을 지우고 `promoted`로 끝낸다. VM은 꺼진 채 남는다(같은 주소의 원본이 아직 돌 수 있다).
fn promoting(
    check: &RecoveryCheck,
    a: &CheckAttempt,
    p: &PromoteRequest,
    obs: &CheckObservation,
) -> CheckAction {
    let s = &check.status;
    if a.task
        .is_some_and(|t| obs.tasks.get(&t) == Some(&TaskOutcome::Running))
    {
        return CheckAction::Wait;
    }
    if !p.remapped {
        return match &obs.vm {
            Some(vm) if vm.running => CheckAction::Stop {
                vm: a.vm.clone().unwrap_or_default(),
            },
            Some(vm) => CheckAction::Promote {
                vm_id: vm.id,
                networks: promote_networks(check, p),
            },
            None => {
                let mut next = s.clone();
                next.promote = None;
                next.error = Some("cannot promote: the kept VM is gone".into());
                update(next)
            }
        };
    }
    if let Some(name) = s.bubbles.values().find(|n| obs.networks.contains(*n)) {
        return CheckAction::DeleteBubble { name: name.clone() };
    }
    let mut next = s.clone();
    next.state = CheckState::Promoted;
    next.finished_at = Some(obs.now);
    next.error = None;
    if let Some(x) = next.attempts.last_mut() {
        x.task = None;
    }
    update(next)
}

/// 넘길 때 NIC 네트워크 맵(지금 네트워크 → 대상): 거품은 그것이 맡은 원본으로, 사람이 고른 격리 네트워크는 그것을 쓴
/// 원본이 하나뿐이면 그 원본으로. 요청 맵에 그 원본이 있으면 그 대상으로.
pub fn promote_networks(check: &RecoveryCheck, p: &PromoteRequest) -> BTreeMap<String, String> {
    let to = |source: &String| p.networks.get(source).unwrap_or(source).clone();
    let mut map = BTreeMap::new();
    let isolated = &check.spec.networks;
    for (source, iso) in isolated {
        if isolated.values().filter(|v| *v == iso).count() == 1 {
            map.insert(iso.clone(), to(source));
        }
    }
    for (source, bubble) in &check.status.bubbles {
        map.insert(bubble.clone(), to(source));
    }
    map.retain(|from, to| from != to);
    map
}

/// 다음 후보로 가거나(실패했고 남았으면) 거품을 지우고 끝낸다.
fn next_or_finish(check: &RecoveryCheck, obs: &CheckObservation) -> CheckAction {
    let spec = &check.spec;
    let s = &check.status;
    let i = s.attempts.len();
    if !s.cancel_requested && s.passed.is_none() && i < spec.backups.len() {
        let mut next = s.clone();
        let b = spec.backups[i];
        next.attempts
            .push(CheckAttempt::new(b, obs.backups.get(&b), obs.now));
        return update(next);
    }
    if let Some(name) = s.bubbles.values().find(|n| obs.networks.contains(*n)) {
        return CheckAction::DeleteBubble { name: name.clone() };
    }
    let mut next = s.clone();
    next.state = if s.cancel_requested {
        CheckState::Cancelled
    } else if s.passed.is_some() {
        CheckState::Passed
    } else {
        CheckState::Failed
    };
    next.finished_at = Some(obs.now);
    update(next)
}

#[cfg(test)]
mod tests;
