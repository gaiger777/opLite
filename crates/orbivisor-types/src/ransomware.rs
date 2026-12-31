//! 랜섬웨어 자동 대응(계획 203): 켜진 VM의 디스크 쓰기와 미끼 파일을 분 단위로 보고, 의심되면 복구 지점을 지키고 고른 VM을 막는다.
//!
//! 노드가 신호([`Evidence`])를 모아 사건([`RansomwareIncident`])을 열고, 리더가 [`respond`]가 정한 대응을 하나씩 한다. 막기
//! ([`Containment`])는 사건에 적히고 VM을 돌리는 노드가 그대로 맞춘다. 여기 있는 것은 모두 순수 함수다.

pub mod writes;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::backup_job::VmSelector;
use crate::guest_tools::clip;
use crate::recovery_check::is_test_vm;
use crate::resource::{Kind, Resource, ResourceSpec};
use crate::vm::Vm;
use writes::WriteSignal;

pub type RansomwarePolicy = Resource<RansomwarePolicySpec, RansomwarePolicyStatus>;
pub type RansomwareIncident = Resource<RansomwareIncidentSpec, RansomwareIncidentStatus>;

pub const DEFAULT_MAX_CONTAINED: u32 = 3;
pub const MAX_CONTAINED: u32 = 100;
/// 막은 VM을 세는 창(초)
pub const CONTAIN_WINDOW_SECS: u64 = 3600;
/// 닫은 사건을 남기는 날수와 개수
pub const KEEP_DAYS: u64 = 90;
pub const KEEP_CLOSED: usize = 200;
/// 의심이 시작된 때보다 이만큼 앞의 복구 지점부터 믿는다(첫 신호가 잡히기 전에 쓴 것이 있을 수 있다).
pub const TRUST_MARGIN_SECS: u64 = 600;
/// 오탐으로 닫은 양을 봐주는 날수
pub const TOLERATE_DAYS: u64 = 30;

const DAY: u64 = 86_400;
const MAX_PATHS: usize = 8;
const MAX_PATH: usize = 512;
pub const MAX_REASON: usize = 500;
const MAX_EVENTS: usize = 100;

/// 얼마나 확실한가
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ThreatLevel {
    /// 디스크 쓰기가 암호화처럼 보인다.
    #[default]
    Suspected,
    /// 미끼 파일이 바뀌었거나, 의심되는 쓰기 가운데 미끼가 사라지거나 게스트 에이전트가 꺼졌다.
    Attack,
}

/// 정책(Raft 리소스, 폴더 없음). 만들고 고치기는 루트 `cluster.admin`이다. VM 하나에 여럿이 맞으면 이름순 첫째다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RansomwarePolicySpec {
    pub vms: VmSelector,
    #[serde(default = "yes")]
    #[cfg_attr(feature = "openapi", schema(default = true))]
    pub enabled: bool,
    /// 의심되면 보호 스냅샷을 하나 만든다.
    #[serde(default = "yes")]
    #[cfg_attr(feature = "openapi", schema(default = true))]
    pub snapshot: bool,
    /// 게스트에 미끼 파일을 두고 지켜본다(Orbivisor 게스트 에이전트가 있는 VM).
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub canary: bool,
    /// 모든 NIC의 링크를 내린다.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub isolate: bool,
    /// 디스크 쓰기를 초당 1 MiB로 늦춘다.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub limit_writes: bool,
    /// `isolate`·`limit_writes`를 언제 하나
    #[serde(default = "attack")]
    #[cfg_attr(feature = "openapi", schema(default = "attack"))]
    pub contain_at: ThreatLevel,
    /// 한 시간에 폴더마다 스스로 막는 VM 수(1~100). 넘으면 막지 않고 사람의 확인을 기다린다.
    #[serde(default = "default_max")]
    #[cfg_attr(feature = "openapi", schema(default = 3, minimum = 1, maximum = 100))]
    pub max_contained: u32,
}

fn yes() -> bool {
    true
}

fn attack() -> ThreatLevel {
    ThreatLevel::Attack
}

fn default_max() -> u32 {
    DEFAULT_MAX_CONTAINED
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RansomwarePolicyStatus {}

impl ResourceSpec for RansomwarePolicySpec {
    const KIND: Kind = Kind::RansomwarePolicy;
    type Status = RansomwarePolicyStatus;
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum RansomwarePolicyError {
    #[error("vms selects nothing; give all, names or labels")]
    NoVms,
    #[error("max_contained must be 1-{MAX_CONTAINED}")]
    MaxContained,
}

impl RansomwarePolicySpec {
    pub fn validate(&self) -> Result<(), RansomwarePolicyError> {
        let nothing = match &self.vms {
            VmSelector::All => false,
            VmSelector::Names(names) => names.is_empty(),
            VmSelector::Labels(labels) => labels.is_empty(),
        };
        if nothing {
            return Err(RansomwarePolicyError::NoVms);
        }
        if !(1..=MAX_CONTAINED).contains(&self.max_contained) {
            return Err(RansomwarePolicyError::MaxContained);
        }
        Ok(())
    }
}

/// 이 VM을 지키는 정책: 켜진 것 가운데 이름순 첫째. 컨테이너(쓰는 길이 다름)와 복구·DR 시험이 잠깐 만든 VM(이미 격리됨)은 뺀다.
pub fn policy_for<'a>(policies: &'a [RansomwarePolicy], vm: &Vm) -> Option<&'a RansomwarePolicy> {
    if vm.spec.container.is_some() || is_test_vm(&vm.labels) {
        return None;
    }
    policies
        .iter()
        .filter(|p| p.spec.enabled && p.spec.vms.matches(vm))
        .min_by(|a, b| a.name.cmp(&b.name))
}

// ---- 신호 ----

/// 미끼 파일에서 본 것(게스트가 알린 값이라 자르고 센다)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct CanarySignal {
    /// 내용이 바뀐 미끼
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub changed: Vec<String>,
    /// 사라지거나 이름이 바뀐 미끼
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub missing: Vec<String>,
}

impl CanarySignal {
    /// 게스트가 알린 경로를 자르고 제어 문자를 지운다. 볼 것이 없으면 None이다.
    pub fn from_guest(changed: Vec<String>, missing: Vec<String>) -> Option<Self> {
        let clean = |paths: Vec<String>| -> Vec<String> {
            let shown = |p: String| -> String { p.chars().filter(|c| !c.is_control()).collect() };
            let mut out: Vec<String> = (paths.into_iter().take(MAX_PATHS))
                .map(|p| clip(&shown(p), MAX_PATH))
                .collect();
            out.sort();
            out.dedup();
            out
        };
        let signal = Self {
            changed: clean(changed),
            missing: clean(missing),
        };
        (signal != Self::default()).then_some(signal)
    }

    fn merge(&mut self, other: Self) {
        for (mine, more) in [
            (&mut self.changed, other.changed),
            (&mut self.missing, other.missing),
        ] {
            mine.extend(more);
            mine.sort();
            mine.dedup();
            mine.truncate(MAX_PATHS);
        }
    }
}

/// 노드가 본 신호
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema), schema(as = RansomwareEvidence))]
#[serde(default)]
pub struct Evidence {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub writes: Option<WriteSignal>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub canary: Option<CanarySignal>,
    /// 의심되는 쓰기 가운데 게스트 에이전트가 포트를 닫음(늦은 답은 부하일 수 있어 치지 않는다)
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub agent_stopped: bool,
}

impl Evidence {
    /// 신호가 뜻하는 단계. 신호가 없으면 None이다. 미끼가 사라지기만 한 것은 청소나 동기화가 지웠을 수 있어 의심이고, 의심되는
    /// 쓰기와 함께면 공격이다.
    pub fn level(&self) -> Option<ThreatLevel> {
        let changed = (self.canary.as_ref()).is_some_and(|c| !c.changed.is_empty());
        if changed || (self.writes.is_some() && (self.canary.is_some() || self.agent_stopped)) {
            return Some(ThreatLevel::Attack);
        }
        (self.canary.is_some() || self.writes.is_some()).then_some(ThreatLevel::Suspected)
    }

    /// 사람이 읽는 까닭(영어 한 줄)
    pub fn reason(&self) -> String {
        let mut parts = Vec::new();
        if let Some(c) = &self.canary {
            for (what, paths) in [("changed", &c.changed), ("missing", &c.missing)] {
                if let Some(first) = paths.first() {
                    let more = match paths.len() {
                        1 => String::new(),
                        n => format!(" and {} more", n - 1),
                    };
                    parts.push(format!("decoy file {what}: {first}{more}"));
                }
            }
        }
        if let Some(w) = &self.writes {
            parts.push(w.reason());
            if self.agent_stopped {
                parts.push("the guest agent was stopped during these writes".into());
            }
        }
        clip(&parts.join("; "), MAX_REASON)
    }

    /// 새로 본 것을 더한다. 쓰기는 많은 쪽을 남긴다.
    pub fn merge(&mut self, other: Evidence) {
        if let Some(w) = other.writes
            && (self.writes.as_ref()).is_none_or(|mine| mine.written_bytes < w.written_bytes)
        {
            self.writes = Some(w);
        }
        if let Some(c) = other.canary {
            self.canary.get_or_insert_default().merge(c);
        }
        self.agent_stopped |= other.agent_stopped;
    }
}

// ---- 사건 ----

/// VM 하나의 사건. VM마다 열린 것은 하나다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct RansomwareIncidentSpec {
    pub vm: Uuid,
    pub vm_name: String,
    /// 연 정책
    pub policy: Uuid,
    pub policy_name: String,
    /// 연 시각(유닉스 초)
    pub opened_at: u64,
    /// 의심되는 일이 시작된 시각(유닉스 초)
    pub since: u64,
}

impl ResourceSpec for RansomwareIncidentSpec {
    const KIND: Kind = Kind::RansomwareIncident;
    type Status = RansomwareIncidentStatus;
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct RansomwareIncidentStatus {
    pub level: ThreatLevel,
    pub evidence: Evidence,
    /// 까닭(영어 한 줄)
    pub reason: String,
    /// 마지막 깨끗한 백업 잠그기
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub lock: Option<Taken>,
    /// 보호 스냅샷
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub snapshot: Option<Taken>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub containment: Option<Containment>,
    /// 시간 순서의 기록(가장 오래된 것부터 100개까지)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub events: Vec<IncidentEvent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub closed: Option<Closed>,
}

/// 한 대응과 그 결과
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Taken {
    pub at: u64,
    pub result: TakenResult,
    /// 만들거나 잠근 것의 이름, 또는 하지 못한 까닭
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum TakenResult {
    Done,
    /// 할 것이 없거나 해서는 안 됨(깨끗한 백업이 없음, 풀의 여유가 모자람)
    Skipped,
    Failed,
}

/// VM 막기. 노드는 `state`가 `on`인 사건의 VM을 켤 때도 옮겨 받을 때도 이대로 맞춘다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Containment {
    pub state: ContainState,
    pub at: u64,
    /// NIC의 링크를 내림
    pub isolate: bool,
    /// 디스크 쓰기를 늦춤
    pub limit_writes: bool,
    /// 막은 사람. 정책이 막았거나 한도를 넘어 기다리면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub by: Option<String>,
    /// 노드가 실제로 막은 시각. `on`인데 없으면 아직이다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub applied_at: Option<u64>,
    /// 노드가 막지 못한 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ContainState {
    /// 한도를 넘어 사람의 확인을 기다림
    Held,
    On,
    /// 사람이 풀었음. 같은 사건이 다시 막지 않는다.
    Released,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct IncidentEvent {
    pub at: u64,
    pub kind: IncidentEventKind,
    /// 한 사람. 클러스터가 했으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub by: Option<String>,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum IncidentEventKind {
    Opened,
    /// 의심에서 공격으로
    Raised,
    Locked,
    Snapshot,
    Held,
    Contained,
    Released,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Closed {
    pub at: u64,
    pub by: String,
    /// 오탐. 이 VM의 같은 양의 쓰기를 30일 동안 봐준다.
    pub false_alarm: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub note: String,
}

impl RansomwareIncidentStatus {
    pub fn open(evidence: Evidence, now: u64) -> Self {
        let mut s = Self {
            level: evidence.level().unwrap_or_default(),
            reason: evidence.reason(),
            evidence,
            ..Self::default()
        };
        s.note(now, IncidentEventKind::Opened, None, s.reason.clone());
        s
    }

    /// 새 신호를 더한다. 단계가 오르거나 처음 보는 종류의 신호일 때만 바꾸고 true다(분마다 Raft에 쓰지 않는다).
    pub fn add(&mut self, evidence: Evidence, now: u64) -> bool {
        let mut merged = self.evidence.clone();
        merged.merge(evidence);
        let level = merged.level().unwrap_or_default().max(self.level);
        let kinds = |e: &Evidence| (e.writes.is_some(), e.canary.is_some(), e.agent_stopped);
        if self.closed.is_some() || (level == self.level && kinds(&merged) == kinds(&self.evidence))
        {
            return false;
        }
        self.evidence = merged;
        self.reason = self.evidence.reason();
        if level > self.level {
            self.level = level;
            self.note(now, IncidentEventKind::Raised, None, self.reason.clone());
        }
        true
    }

    /// 기록을 더한다. 꽉 차면 연 기록만 남기고 오래된 것부터 버린다.
    pub fn note(&mut self, at: u64, kind: IncidentEventKind, by: Option<String>, detail: String) {
        if self.events.len() >= MAX_EVENTS {
            self.events.remove(1);
        }
        self.events.push(IncidentEvent {
            at,
            kind,
            by,
            detail: clip(&detail, MAX_REASON),
        });
    }

    pub fn is_open(&self) -> bool {
        self.closed.is_none()
    }

    /// 지금 이 VM을 막아야 하는가(닫은 사건은 막지 않는다)
    pub fn contains(&self) -> Option<&Containment> {
        (self.containment.as_ref()).filter(|c| self.is_open() && c.state == ContainState::On)
    }
}

/// 노드가 VM에 거는 제한
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Restraint {
    /// NIC의 링크를 내림
    pub isolate: bool,
    /// 디스크 쓰기를 늦춤
    pub limit_writes: bool,
}

/// 이 VM에 지금 걸려 있어야 하는 제한
pub fn restraint(incidents: &[RansomwareIncident], vm: Uuid) -> Restraint {
    let mut out = Restraint::default();
    for i in incidents.iter().filter(|i| i.spec.vm == vm) {
        if let Some(c) = i.status.contains() {
            out.isolate |= c.isolate;
            out.limit_writes |= c.limit_writes;
        }
    }
    out
}

impl RansomwareIncident {
    /// 이 시각 뒤에 만든 복구 지점은 믿지 않는다. 오탐이면 없다.
    pub fn distrust_after(&self) -> Option<u64> {
        let false_alarm = self.status.closed.as_ref().is_some_and(|c| c.false_alarm);
        (!false_alarm).then(|| self.spec.since.saturating_sub(TRUST_MARGIN_SECS))
    }
}

/// 열린 사건이 있는 VM들과 의심이 시작된 시각. 사건을 닫을 때까지 보존 규칙이 그 앞에 만든 복구 지점을 지우지 않는다. 뒤에 만든 것은
/// 끝없이 쌓이지 않게 평소대로 지운다.
pub fn held(incidents: &[RansomwareIncident]) -> BTreeMap<Uuid, u64> {
    let mut out = BTreeMap::new();
    for i in incidents.iter().filter(|i| i.status.is_open()) {
        let since: &mut u64 = out.entry(i.spec.vm).or_default();
        *since = i.spec.since.max(*since);
    }
    out
}

/// VM `vm`의 열린 사건이 있으면, 이 시각 뒤에 만든 복구 지점은 믿지 않는다.
pub fn distrust_after(incidents: &[RansomwareIncident], vm: Uuid) -> Option<u64> {
    (incidents.iter())
        .filter(|i| i.spec.vm == vm && i.status.is_open())
        .filter_map(RansomwareIncident::distrust_after)
        .min()
}

/// 리더가 할 대응 하나
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Response {
    /// VM을 막는다.
    Contain {
        isolate: bool,
        limit_writes: bool,
    },
    /// 한도를 넘어 막지 않고 기다린다.
    Hold {
        isolate: bool,
        limit_writes: bool,
    },
    /// 마지막 깨끗한 백업을 잠근다.
    Lock,
    Snapshot,
}

/// 열린 사건에 다음으로 할 일. 막기가 가장 급하다. `contained`는 [`contained_recently`]다. 정책이 꺼졌거나 지워졌으면 백업 잠그기만 한다.
pub fn respond(
    status: &RansomwareIncidentStatus,
    policy: Option<&RansomwarePolicySpec>,
    contained: usize,
) -> Option<Response> {
    if !status.is_open() {
        return None;
    }
    let policy = policy.filter(|p| p.enabled);
    if let Some(p) = policy
        && status.containment.is_none()
        && (p.isolate || p.limit_writes)
        && status.level >= p.contain_at
    {
        let (isolate, limit_writes) = (p.isolate, p.limit_writes);
        return Some(match contained < p.max_contained as usize {
            true => Response::Contain {
                isolate,
                limit_writes,
            },
            false => Response::Hold {
                isolate,
                limit_writes,
            },
        });
    }
    if status.lock.is_none() {
        return Some(Response::Lock);
    }
    (status.snapshot.is_none() && policy.is_some_and(|p| p.snapshot)).then_some(Response::Snapshot)
}

/// 정책 `policy`가 지난 한 시간에 `vms`(한 폴더의 VM들) 가운데 스스로 막은 수. 한 VM이 여러 번 막혀도 하나로 세고, 사람이 막은 것은
/// 세지 않는다. 폴더마다 세므로 한 폴더의 주인이 자기 VM으로 다른 폴더의 몫을 쓰지 못한다.
pub fn contained_recently(
    incidents: &[RansomwareIncident],
    policy: Uuid,
    vms: &BTreeSet<Uuid>,
    now: u64,
) -> usize {
    let vms: BTreeSet<Uuid> = incidents
        .iter()
        .filter(|i| i.spec.policy == policy && vms.contains(&i.spec.vm))
        .filter(|i| {
            (i.status.containment.as_ref()).is_some_and(|c| {
                c.state != ContainState::Held && c.by.is_none() && c.at + CONTAIN_WINDOW_SECS > now
            })
        })
        .map(|i| i.spec.vm)
        .collect();
    vms.len()
}

/// 이 VM의 분당 쓰기 가운데 봐주는 양: 지난 30일에 오탐으로 닫은 양의 1.5배
pub fn tolerated(incidents: &[RansomwareIncident], vm: Uuid, now: u64) -> u64 {
    incidents
        .iter()
        .filter(|i| i.spec.vm == vm)
        .filter(|i| {
            (i.status.closed.as_ref())
                .is_some_and(|c| c.false_alarm && c.at + TOLERATE_DAYS * DAY > now)
        })
        .filter_map(|i| i.status.evidence.writes.as_ref())
        .map(|w| w.written_bytes.saturating_add(w.written_bytes / 2))
        .max()
        .unwrap_or(0)
}

/// 지울 사건: 닫은 지 90일이 지났거나, 닫은 것이 200개를 넘어 가장 먼저 닫은 것
pub fn expired(incidents: &[RansomwareIncident], now: u64) -> Vec<Uuid> {
    let mut closed: Vec<(u64, Uuid)> = incidents
        .iter()
        .filter_map(|i| Some((i.status.closed.as_ref()?.at, i.id)))
        .collect();
    closed.sort_unstable_by(|a, b| b.cmp(a));
    (closed.into_iter().enumerate())
        .filter(|(n, (at, _))| *n >= KEEP_CLOSED || at + KEEP_DAYS * DAY < now)
        .map(|(_, (_, id))| id)
        .collect()
}

#[cfg(test)]
mod tests;
