//! 경보 조건 트리(계획 82 §3). 조건 종류 `all`(그리고)·`any`(또는)·`not`(아님)이 항([`Term`] — 조건 하나와 덧붙임 칸
//! `for_secs`·`on`·`within_secs`)을 묶는다. 단일 조건 규칙은 잎 하나짜리 트리로 읽되 JSON·평가·문구가 그대로다.
//! 여기에는 검증(한도·대상 하나·평가 자리 하나·긍정 잎·경로 붙은 오류)과 순수 평가(3값 논리·잎 타이머·맞은 조건)만
//! 둔다. 엔진이 잎마다 본 것을 [`LeafSeen`]으로 주면 [`evaluate`]가 규칙 단계([`super::advance`])에 넣을 결과를 낸다.

use std::collections::BTreeMap;

use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{
    AlertCondition, AlertOp, AlertRuleError, Evaluator, MAX_FOR_SECS, Observation, SubjectKind,
};

/// 트리 하나의 잎 수 상한
pub const MAX_TREE_LEAVES: usize = 16;
/// 트리 깊이 상한(맨 위 묶음 → 묶음 → 묶음 → 잎, `not`도 한 단)
pub const MAX_TREE_DEPTH: usize = 4;
/// 묶음(`all`·`any`) 하나의 항 수 상한(하한 2)
pub const MAX_GROUP_TERMS: usize = 16;
/// 조건 JSON 전체의 크기 상한(바이트)
pub const MAX_TREE_BYTES: usize = 16 * 1024;
/// 트리 안 이벤트 잎의 `within_secs` 기본값과 상한(하한 1)
pub const DEFAULT_WITHIN_SECS: u32 = 300;
pub const MAX_WITHIN_SECS: u32 = 3600;
/// 맞은 조건([`Match`]) 수 상한과 한 줄의 길이 상한(바이트)
pub const MAX_MATCHED: usize = 8;
pub const MAX_MATCH_TEXT: usize = 120;

// ---- 항 ----

/// 잎이 보는 것
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub enum TermOn {
    /// 규칙의 대상 자신
    #[default]
    #[serde(rename = "self")]
    Subject,
    /// VM 규칙에서 그 VM이 도는 노드(노드 잎만)
    #[serde(rename = "host")]
    Host,
}

/// 트리의 항 하나: 조건(잎이나 묶음)과 덧붙임 칸. JSON은 조건의 칸에 덧붙임 칸을 나란히 둔 맵이다
/// (`{"kind": "node_metric", …, "for_secs": 300}`). serde `flatten`은 `deny_unknown_fields`와 같이 쓰지 못해
/// 손으로 푼다 — 덧붙임 칸을 꺼낸 나머지를 [`AlertCondition`]으로 풀므로 모르는 칸 거절은 그대로다.
#[derive(Debug, Clone, PartialEq)]
pub struct Term {
    pub condition: AlertCondition,
    /// 이만큼(초) 이어 참이어야 참(0~86400, 0이면 바로). 상태 잎과 묶음만
    pub for_secs: u32,
    pub on: TermOn,
    /// 이벤트 잎: 지난 이만큼(초) 안에 일어났으면 참(1~3600, 없으면 [`DEFAULT_WITHIN_SECS`])
    pub within_secs: Option<u32>,
}

impl Term {
    pub fn new(condition: AlertCondition) -> Self {
        Self {
            condition,
            for_secs: 0,
            on: TermOn::Subject,
            within_secs: None,
        }
    }

    pub fn as_ref(&self) -> TermRef<'_> {
        TermRef {
            condition: &self.condition,
            for_secs: self.for_secs,
            on: self.on,
            within_secs: self.within_secs,
        }
    }
}

impl From<AlertCondition> for Term {
    fn from(condition: AlertCondition) -> Self {
        Self::new(condition)
    }
}

/// 빌린 항. 맨 위 조건(덧붙임 칸 없음 — 맨 위의 지속 시간은 규칙의 `for_secs`)도 이것으로 본다.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TermRef<'a> {
    pub condition: &'a AlertCondition,
    pub for_secs: u32,
    pub on: TermOn,
    pub within_secs: Option<u32>,
}

impl<'a> TermRef<'a> {
    /// 규칙의 맨 위 조건
    pub fn top(condition: &'a AlertCondition) -> Self {
        Self {
            condition,
            for_secs: 0,
            on: TermOn::Subject,
            within_secs: None,
        }
    }

    /// 이벤트 잎의 창(ms)
    pub fn within_ms(&self) -> i64 {
        i64::from(self.within_secs.unwrap_or(DEFAULT_WITHIN_SECS)) * 1000
    }
}

#[derive(Serialize)]
struct TermOut<'a> {
    #[serde(flatten)]
    condition: &'a AlertCondition,
    #[serde(skip_serializing_if = "is_zero")]
    for_secs: u32,
    #[serde(skip_serializing_if = "is_subject")]
    on: TermOn,
    #[serde(skip_serializing_if = "Option::is_none")]
    within_secs: Option<u32>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn is_subject(on: &TermOn) -> bool {
    *on == TermOn::Subject
}

impl Serialize for Term {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        TermOut {
            condition: &self.condition,
            for_secs: self.for_secs,
            on: self.on,
            within_secs: self.within_secs,
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for Term {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        fn take<T: DeserializeOwned, E: serde::de::Error>(
            map: &mut serde_json::Map<String, serde_json::Value>,
            key: &str,
        ) -> Result<Option<T>, E> {
            map.remove(key)
                .map(|v| serde_json::from_value(v).map_err(|e| E::custom(format!("{key}: {e}"))))
                .transpose()
        }
        let mut map = serde_json::Map::<String, serde_json::Value>::deserialize(d)?;
        let for_secs = take::<u32, D::Error>(&mut map, "for_secs")?.unwrap_or(0);
        let on = take::<TermOn, D::Error>(&mut map, "on")?.unwrap_or_default();
        let within_secs = take::<Option<u32>, D::Error>(&mut map, "within_secs")?.flatten();
        let condition =
            serde_json::from_value(serde_json::Value::Object(map)).map_err(D::Error::custom)?;
        Ok(Self {
            condition,
            for_secs,
            on,
            within_secs,
        })
    }
}

// API 문서: 조건(`AlertCondition`)과 덧붙임 칸의 allOf. 조건 쪽은 이름으로만 가리켜 되돌이를 끊는다.
#[cfg(feature = "openapi")]
impl utoipa::PartialSchema for Term {
    fn schema() -> utoipa::openapi::RefOr<utoipa::openapi::schema::Schema> {
        use utoipa::openapi::schema::{AllOfBuilder, ObjectBuilder, Ref, Type};
        AllOfBuilder::new()
            .item(Ref::from_schema_name("AlertCondition"))
            .item(
                ObjectBuilder::new()
                    .property(
                        "for_secs",
                        ObjectBuilder::new()
                            .schema_type(Type::Integer)
                            .minimum(Some(0))
                            .maximum(Some(MAX_FOR_SECS))
                            .description(Some(
                                "true only after the term has been true this long (state conditions and groups)",
                            )),
                    )
                    .property("on", Ref::from_schema_name("TermOn"))
                    .property(
                        "within_secs",
                        ObjectBuilder::new()
                            .schema_type(Type::Integer)
                            .minimum(Some(1))
                            .maximum(Some(MAX_WITHIN_SECS))
                            .description(Some(
                                "event conditions: true when the event happened this long ago or less (default 300)",
                            )),
                    ),
            )
            .description(Some(
                "one term of a condition tree: a condition with optional for_secs, on and within_secs",
            ))
            .into()
    }
}

#[cfg(feature = "openapi")]
impl utoipa::ToSchema for Term {
    fn schemas(
        schemas: &mut Vec<(
            String,
            utoipa::openapi::RefOr<utoipa::openapi::schema::Schema>,
        )>,
    ) {
        use utoipa::PartialSchema;
        schemas.push(("TermOn".into(), TermOn::schema()));
    }
}

// ---- 평가 자리·대상 ----

/// 잎을 평가하는 자리(계획 82 §3.3)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locality {
    /// 그 노드의 표본·장부로(지표·로컬 풀·VM 상태·노드 인증서·노드 이벤트)
    Node,
    /// 리더가 Raft·리더 메모리로(노드 오프라인·합류·백업·SDN·DR·인증서 갱신·적용 묶음)
    Leader,
    /// 노드 레코드 하나로 정해지는 순수 판정(링크·본딩·하드웨어 `hw_*`) — 어느 쪽에서나
    Either,
}

impl AlertCondition {
    /// 잎의 평가 자리. 묶음은 [`evaluator`]로 본다(여기서는 `Either`).
    pub fn locality(&self) -> Locality {
        match self {
            Self::NodeMetric { .. }
            | Self::VmMetric { .. }
            | Self::PoolUsage { .. }
            | Self::VmFailed
            | Self::FlowDenied { .. }
            | Self::CertificateExpiring { .. }
            | Self::TaskFailed { .. }
            | Self::HaRecovery => Locality::Node,
            Self::NodeLinkDown { .. } | Self::BondDegraded => Locality::Either,
            c if c.is_hw() => Locality::Either,
            Self::All { .. } | Self::Any { .. } | Self::Not { .. } => Locality::Either,
            _ => Locality::Leader,
        }
    }
}

/// 묶음의 평가자: 리더 잎이 있으면 리더, 노드 잎만 있으면 노드, 모두 `either`면 리더(하나짜리 링크 규칙과 같음).
/// 자리가 섞인 트리는 [`validate`]가 거절한다.
pub(super) fn evaluator(c: &AlertCondition) -> Evaluator {
    let leaves = leaves(c);
    let has = |l| leaves.iter().any(|(_, t)| t.condition.locality() == l);
    if !has(Locality::Leader) && has(Locality::Node) {
        Evaluator::Node
    } else {
        Evaluator::Leader
    }
}

/// 잎이 볼 수 있는 대상. 트리 안의 `task_failed`·`ha_recovery`는 그 일이 일어난 노드나 VM으로 읽는다.
fn leaf_subjects(t: &TermRef<'_>) -> &'static [SubjectKind] {
    if t.on == TermOn::Host {
        return &[SubjectKind::Vm];
    }
    match t.condition {
        AlertCondition::TaskFailed { .. } | AlertCondition::HaRecovery => {
            &[SubjectKind::Node, SubjectKind::Vm]
        }
        c => match c.subject_kind() {
            SubjectKind::Node => &[SubjectKind::Node],
            SubjectKind::Vm => &[SubjectKind::Vm],
            SubjectKind::Pool => &[SubjectKind::Pool],
            SubjectKind::Task => &[SubjectKind::Task],
            SubjectKind::BackupJob => &[SubjectKind::BackupJob],
            SubjectKind::Sdn => &[SubjectKind::Sdn],
            SubjectKind::Router => &[SubjectKind::Router],
            SubjectKind::LoadBalancer => &[SubjectKind::LoadBalancer],
            SubjectKind::Backup => &[SubjectKind::Backup],
            SubjectKind::BackupStore => &[SubjectKind::BackupStore],
            SubjectKind::Certificate => &[SubjectKind::Certificate],
            SubjectKind::ApplySet => &[SubjectKind::ApplySet],
            SubjectKind::RecoveryPlan => &[SubjectKind::RecoveryPlan],
            SubjectKind::Cluster => &[SubjectKind::Cluster],
            SubjectKind::ApiToken => &[SubjectKind::ApiToken],
            SubjectKind::GpuPool => &[SubjectKind::GpuPool],
            SubjectKind::RecoveryCheck => &[SubjectKind::RecoveryCheck],
            SubjectKind::RecoveryProof => &[SubjectKind::RecoveryProof],
            SubjectKind::Remediation => &[SubjectKind::Remediation],
            SubjectKind::Remote => &[SubjectKind::Remote],
            SubjectKind::Realm => &[SubjectKind::Realm],
            SubjectKind::SharedFolder => &[SubjectKind::SharedFolder],
            SubjectKind::S3Bucket => &[SubjectKind::S3Bucket],
        },
    }
}

/// 묶음의 대상: 대상이 하나로 정해진 첫 잎의 것, 모두 노드·VM 둘 다 되는 잎이면 노드
pub(super) fn subject(c: &AlertCondition) -> SubjectKind {
    leaves(c)
        .iter()
        .map(|(_, t)| leaf_subjects(t))
        .find(|s| s.len() == 1)
        .map_or(SubjectKind::Node, |s| s[0])
}

/// 잎을 깊이 우선 차례로, 경로(`condition.of[1].of[0]`)와 함께. 맨 위가 잎이면 그 하나(경로 `condition`)
pub fn leaves(c: &AlertCondition) -> Vec<(String, TermRef<'_>)> {
    fn walk<'a>(t: TermRef<'a>, path: String, out: &mut Vec<(String, TermRef<'a>)>) {
        if t.condition.is_tree() {
            for (i, child) in t.condition.terms().iter().enumerate() {
                walk(child.as_ref(), format!("{path}.of[{i}]"), out);
            }
        } else {
            out.push((path, t));
        }
    }
    let mut out = Vec::new();
    walk(TermRef::top(c), "condition".into(), &mut out);
    out
}

// ---- 검증 ----

/// 묶음 조건(맨 위가 `all`·`any`·`not`)의 모양·잎 형식·대상·평가 자리·긍정 잎을 본다. 잎의 오류에는 경로를 붙인다.
pub(super) fn validate(c: &AlertCondition) -> Result<(), AlertRuleError> {
    let bytes = serde_json::to_vec(c).map_or(usize::MAX, |b| b.len());
    if bytes > MAX_TREE_BYTES {
        return Err(AlertRuleError::TooLarge(bytes));
    }
    let mut count = 0;
    shape(TermRef::top(c), "condition", 1, None, &mut count)?;
    if count > MAX_TREE_LEAVES {
        return Err(AlertRuleError::TooManyLeaves(count));
    }
    let leaves = leaves(c);
    // 대상 하나: 하나로 정해진 잎끼리 같고, 노드·VM 둘 다 되는 잎은 그 대상이 노드나 VM일 때만
    let fixed = leaves
        .iter()
        .find(|(_, t)| leaf_subjects(t).len() == 1)
        .map(|(p, t)| (p, leaf_subjects(t)[0]));
    if let Some((first, kind)) = fixed {
        for (path, t) in &leaves {
            let can = leaf_subjects(t);
            if !can.contains(&kind) {
                return Err(AlertRuleError::MixedSubjects {
                    a: first.clone(),
                    a_kind: kind.as_str(),
                    b: path.clone(),
                    b_kind: if can.len() == 1 {
                        can[0].as_str()
                    } else {
                        "node or vm"
                    },
                });
            }
        }
    }
    // 평가 자리 하나
    let first = |l| {
        leaves
            .iter()
            .find(|(_, t)| t.condition.locality() == l)
            .map(|(p, t)| (p.clone(), leaf_label(t.condition)))
    };
    if let (Some((node, node_leaf)), Some((leader, leader_leaf))) =
        (first(Locality::Node), first(Locality::Leader))
    {
        return Err(AlertRuleError::MixedEvaluators {
            node,
            node_leaf,
            leader,
            leader_leaf,
        });
    }
    if true_when_nothing(c) {
        return Err(AlertRuleError::NoPositive);
    }
    Ok(())
}

/// 오류 문구에 쓰는 잎 이름(지표 잎은 지표 이름)
fn leaf_label(c: &AlertCondition) -> &'static str {
    match c {
        AlertCondition::NodeMetric { metric, .. } => metric.as_str(),
        AlertCondition::VmMetric { metric, .. } => metric.as_str(),
        c => c.kind(),
    }
}

fn shape(
    t: TermRef<'_>,
    path: &str,
    depth: usize,
    parent: Option<&'static str>,
    leaves: &mut usize,
) -> Result<(), AlertRuleError> {
    if depth > MAX_TREE_DEPTH {
        return Err(AlertRuleError::TooDeep.at(path));
    }
    let c = t.condition;
    if t.for_secs > MAX_FOR_SECS {
        return Err(AlertRuleError::ForSecs(t.for_secs).at(path));
    }
    if t.on == TermOn::Host && c.subject_kind() != SubjectKind::Node {
        return Err(AlertRuleError::Host(c.kind()).at(path));
    }
    if !c.is_tree() {
        *leaves += 1;
        c.validate_leaf().map_err(|e| e.at(path))?;
        // 리더가 보는 이벤트(백업 작업·DR 실행 실패, 게이트웨이 옮김)는 대상마다 일어난 때를 기억하지 않아 트리에 넣지 않는다.
        if c.is_event() && c.locality() == Locality::Leader {
            return Err(AlertRuleError::TreeEvent(c.kind()).at(path));
        }
        // 용량 조건(계획 81)은 리더가 미리 고를 때·1시간마다 한 번 보는 판정이라 다른 잎과 같은 때에 맞춰 보지 않는다.
        if c.is_capacity() || c.is_overcommit() {
            return Err(AlertRuleError::TreeCapacity(c.kind()).at(path));
        }
        // 흐름 조건(계획 89)은 VM 노드의 수집기 분 칸으로 1분마다 세는 값이라 트리의 잎 세계(`NodeWorld`)에 없다.
        if c.is_flow() {
            return Err(AlertRuleError::TreeFlow(c.kind()).at(path));
        }
        // GPU 조건(계획 94-6)은 GPU 주소마다·풀마다 보는 판정이라 트리의 잎 세계에 없다.
        if c.is_gpu() {
            return Err(AlertRuleError::TreeGpu(c.kind()).at(path));
        }
        if c.is_event() {
            if t.for_secs != 0 {
                return Err(AlertRuleError::EventFor(c.kind()).at(path));
            }
            if t.within_secs
                .is_some_and(|w| !(1..=MAX_WITHIN_SECS).contains(&w))
            {
                return Err(AlertRuleError::Range("within_secs", "use 1-3600").at(path));
            }
        } else if t.within_secs.is_some() {
            return Err(AlertRuleError::Within(c.kind()).at(path));
        }
        return Ok(());
    }
    let kind = c.kind();
    let of = c.terms();
    if t.within_secs.is_some() {
        return Err(AlertRuleError::Within(kind).at(path));
    }
    if matches!(c, AlertCondition::Not { .. }) {
        if of.len() != 1 {
            return Err(AlertRuleError::NotSize(of.len()).at(path));
        }
        if parent == Some("not") {
            return Err(AlertRuleError::NotNot.at(path));
        }
    } else {
        if !(2..=MAX_GROUP_TERMS).contains(&of.len()) {
            return Err(AlertRuleError::GroupSize(kind, of.len()).at(path));
        }
        // 지속 시간이 붙은 같은 종류 묶음은 펴면 뜻이 바뀌므로 둔다.
        if parent == Some(kind) && t.for_secs == 0 {
            return Err(AlertRuleError::Flatten(kind).at(path));
        }
    }
    for (i, child) in of.iter().enumerate() {
        shape(
            child.as_ref(),
            &format!("{path}.of[{i}]"),
            depth + 1,
            Some(kind),
            leaves,
        )?;
    }
    Ok(())
}

/// 모든 잎이 거짓일 때 트리가 참인지(`not`만으로 참이 되는 트리 — 모든 대상에 늘 울린다)
fn true_when_nothing(c: &AlertCondition) -> bool {
    match c {
        AlertCondition::All { of } => of.iter().all(|t| true_when_nothing(&t.condition)),
        AlertCondition::Any { of } => of.iter().any(|t| true_when_nothing(&t.condition)),
        AlertCondition::Not { of } => !of.iter().all(|t| true_when_nothing(&t.condition)),
        _ => false,
    }
}

// ---- 평가 ----

/// 3값 논리(Kleene)의 값
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Truth {
    True,
    False,
    /// 값을 모름(지표가 빠짐·응답 없음). 거짓으로 새지 않는다.
    Unknown,
}

impl Truth {
    pub fn from_bool(b: bool) -> Self {
        if b { Self::True } else { Self::False }
    }

    /// 그리고: 거짓이 하나라도 있으면 거짓, 아니면 모름이 있으면 모름
    pub fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::False, _) | (_, Self::False) => Self::False,
            (Self::True, Self::True) => Self::True,
            _ => Self::Unknown,
        }
    }

    /// 또는: 참이 하나라도 있으면 참, 아니면 모름이 있으면 모름
    pub fn or(self, other: Self) -> Self {
        match (self, other) {
            (Self::True, _) | (_, Self::True) => Self::True,
            (Self::False, Self::False) => Self::False,
            _ => Self::Unknown,
        }
    }

    /// 아님: 모름은 모름
    #[allow(clippy::should_implement_trait)]
    pub fn not(self) -> Self {
        match self {
            Self::True => Self::False,
            Self::False => Self::True,
            Self::Unknown => Self::Unknown,
        }
    }
}

/// 엔진이 잎 하나에서 본 것
#[derive(Debug, Clone, PartialEq)]
pub enum LeafSeen {
    /// 상태 잎: 참·거짓·모름, 본 값(지표·풀), 덧붙일 설명(링크 잎의 `eno1 down, eno2 down` 등)
    State {
        truth: Truth,
        value: Option<f64>,
        detail: Option<String>,
    },
    /// 이벤트 잎: 이 대상에서 그 일이 마지막으로 일어난 때(ms). 없으면 거짓(모름이 아니다)
    Event { last: Option<i64> },
}

impl LeafSeen {
    pub fn unknown() -> Self {
        Self::State {
            truth: Truth::Unknown,
            value: None,
            detail: None,
        }
    }

    /// 지금의 `observe_*` 결과(`None`은 모름)
    pub fn observed(seen: Option<Observation>) -> Self {
        match seen {
            Some(o) => Self::State {
                truth: Truth::from_bool(o.holds),
                value: o.value,
                detail: None,
            },
            None => Self::unknown(),
        }
    }
}

/// (규칙, 대상) 하나의 잎·묶음 타이머: 경로 → 안쪽이 처음 참이 된 때(ms). 메모리에만 둔다 — 노드 재시작·리더 교체 뒤
/// 처음부터 다시 재므로 늦게 울릴 뿐 두 번 울리지 않는다. 규칙이 바뀌면(경로가 다른 잎을 가리킬 수 있다) 엔진이 비운다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LeafTimers {
    since: BTreeMap<String, i64>,
}

impl LeafTimers {
    /// `path`의 항이 참이 된 때
    pub fn since(&self, path: &str) -> Option<i64> {
        self.since.get(path).copied()
    }

    pub fn is_empty(&self) -> bool {
        self.since.is_empty()
    }
}

/// 맞은(참인) 조건 하나 — 알림 본문 `Matched:`·webhook `matched`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Match {
    /// 트리 안 경로(`condition.of[0]`)
    pub path: String,
    /// 사람이 읽는 한 줄(120바이트까지, 예: `cpu 93.4 > 90 (for 6m 10s)`)
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub value: Option<f64>,
}

/// 트리와 같은 모양의 평가 결과(미리 평가 화면이 카드마다 점을 단다)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TermResult {
    pub truth: Truth,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub value: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub threshold: Option<f64>,
    /// 묶음의 항마다(잎이면 비어 있음)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default, no_recursion))]
    pub of: Vec<TermResult>,
}

/// 트리 하나를 한 번 평가한 결과
#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub truth: Truth,
    /// 잎 하나짜리(단일 조건)면 그 값, 묶음이면 없음
    pub value: Option<f64>,
    /// 맞은 조건(묶음일 때만, [`MAX_MATCHED`]개까지). 단일 조건 규칙은 비어 있다(경보·알림이 지금과 같다).
    pub matched: Vec<Match>,
    pub result: TermResult,
}

impl Verdict {
    /// 규칙 단계([`super::advance`])에 넣을 것: 모름이면 `None`(단계를 바꾸지 않음)
    pub fn observation(&self) -> Option<Observation> {
        match self.truth {
            Truth::True => Some(Observation::new(true, self.value)),
            Truth::False => Some(Observation::new(false, self.value)),
            Truth::Unknown => None,
        }
    }
}

/// 조건(맨 위 — 맨 위의 지속 시간은 규칙 `for_secs`라 여기서 재지 않는다)을 대상 하나에 대해 평가한다. `leaf`는 잎의
/// 경로와 항을 받아 본 것을 돌려준다. 묶음은 Kleene로 셈하고 짧게 끊지 않는다(모든 잎을 본다 — `matched`·미리 보기).
/// 항의 `for_secs`는 `timers`로 잰다: 안쪽이 참이면 타이머를 (없으면) 걸고 그만큼 지났을 때만 참, 거짓이면 지우고 거짓,
/// 모름이면 그대로 두고 모름.
pub fn evaluate(
    c: &AlertCondition,
    timers: &mut LeafTimers,
    now: i64,
    leaf: &mut dyn FnMut(&str, TermRef<'_>) -> LeafSeen,
) -> Verdict {
    let mut ctx = Ctx { timers, now, leaf };
    let (truth, mut matched, result) = ctx.term(TermRef::top(c), "condition");
    let value = if c.is_tree() {
        matched.truncate(MAX_MATCHED);
        for m in &mut matched {
            clip(&mut m.text, MAX_MATCH_TEXT);
        }
        None
    } else {
        matched.clear();
        result.value
    };
    Verdict {
        truth,
        value,
        matched,
        result,
    }
}

struct Ctx<'t, 'l> {
    timers: &'t mut LeafTimers,
    now: i64,
    leaf: &'l mut dyn FnMut(&str, TermRef<'_>) -> LeafSeen,
}

impl Ctx<'_, '_> {
    fn term(&mut self, t: TermRef<'_>, path: &str) -> (Truth, Vec<Match>, TermResult) {
        let c = t.condition;
        let mut matched = Vec::new();
        let mut of = Vec::new();
        let (raw, value, threshold) = match c {
            AlertCondition::All { of: terms } | AlertCondition::Any { of: terms } => {
                let all = matches!(c, AlertCondition::All { .. });
                let mut acc = Truth::from_bool(all);
                for (i, child) in terms.iter().enumerate() {
                    let (truth, m, r) = self.term(child.as_ref(), &format!("{path}.of[{i}]"));
                    acc = if all { acc.and(truth) } else { acc.or(truth) };
                    if truth == Truth::True {
                        matched.extend(m);
                    }
                    of.push(r);
                }
                (acc, None, None)
            }
            AlertCondition::Not { of: terms } => {
                let mut acc = Truth::Unknown;
                for (i, child) in terms.iter().enumerate() {
                    let (truth, _, r) = self.term(child.as_ref(), &format!("{path}.of[{i}]"));
                    acc = truth.not();
                    if acc == Truth::True {
                        matched.push(Match {
                            path: path.to_string(),
                            text: format!("not {}", super::expr::print_term(child.as_ref(), true)),
                            value: None,
                        });
                    }
                    of.push(r);
                }
                (acc, None, None)
            }
            _ => {
                let (truth, value, detail) = match (self.leaf)(path, t) {
                    LeafSeen::State {
                        truth,
                        value,
                        detail,
                    } => (truth, value, detail),
                    LeafSeen::Event { last } => match last {
                        Some(at) if self.now - at <= t.within_ms() => (
                            Truth::True,
                            None,
                            Some(format!("{} ago", elapsed(self.now - at))),
                        ),
                        _ => (Truth::False, None, None),
                    },
                };
                if truth == Truth::True {
                    matched.push(Match {
                        path: path.to_string(),
                        text: leaf_text(t, value, detail.as_deref()),
                        value,
                    });
                }
                (truth, value, c.threshold())
            }
        };
        let truth = self.hold(t.for_secs, raw, path);
        if truth == Truth::True && t.for_secs > 0 && !c.is_tree() {
            let since = self.timers.since(path).unwrap_or(self.now);
            for m in &mut matched {
                m.text = format!("{} (for {})", m.text, elapsed(self.now - since));
            }
        }
        if truth != Truth::True {
            matched.clear();
        }
        let result = TermResult {
            truth,
            value,
            threshold,
            of,
        };
        (truth, matched, result)
    }

    /// 항의 `for_secs`
    fn hold(&mut self, for_secs: u32, raw: Truth, path: &str) -> Truth {
        if for_secs == 0 {
            return raw;
        }
        match raw {
            Truth::True => {
                let since = *self
                    .timers
                    .since
                    .entry(path.to_string())
                    .or_insert(self.now);
                Truth::from_bool(self.now - since >= i64::from(for_secs) * 1000)
            }
            Truth::False => {
                self.timers.since.remove(path);
                Truth::False
            }
            Truth::Unknown => Truth::Unknown,
        }
    }
}

/// 맞은 잎 한 줄: 지표·풀은 `cpu 93.4 > 90`(호스트 잎은 `host cpu …`), 그밖은 식 언어의 잎(`node_link_down(role=any)`)과
/// 엔진이 준 설명
fn leaf_text(t: TermRef<'_>, value: Option<f64>, detail: Option<&str>) -> String {
    let cmp = |name: &str, op: AlertOp, th: f64| {
        let op = match op {
            AlertOp::Gt => ">",
            AlertOp::Lt => "<",
        };
        let pre = if t.on == TermOn::Host { "host " } else { "" };
        match value {
            Some(v) => format!("{pre}{name} {} {op} {}", round1(v), round1(th)),
            None => format!("{pre}{name} {op} {}", round1(th)),
        }
    };
    let base = match t.condition {
        AlertCondition::NodeMetric { metric, op, value } => cmp(metric.as_str(), *op, *value),
        AlertCondition::VmMetric { metric, op, value } => cmp(metric.as_str(), *op, *value),
        AlertCondition::PoolUsage { percent } => cmp("usage", AlertOp::Gt, *percent),
        _ => super::expr::print_leaf(t),
    };
    match detail {
        Some(d) if !d.is_empty() => format!("{base}: {d}"),
        _ => base,
    }
}

/// 소수 한 자리로(`93.4`, `90`)
fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// 지난 시간(ms)을 `6m 10s`·`45s`·`1h 2m`으로
pub fn elapsed(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    match (h, m, s) {
        (0, 0, s) => format!("{s}s"),
        (0, m, 0) => format!("{m}m"),
        (0, m, s) => format!("{m}m {s}s"),
        (h, 0, _) => format!("{h}h"),
        (h, m, _) => format!("{h}h {m}m"),
    }
}

/// 글자 경계에서 `max`바이트 안으로 자르고 `…`를 붙인다.
fn clip(s: &mut String, max: usize) {
    if s.len() <= max {
        return;
    }
    let mut end = max - '…'.len_utf8();
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
    s.push('…');
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alert::{AlertRuleSpec, LinkRole, NodeAlertMetric, Severity};
    use serde_json::json;

    fn cpu(v: f64) -> AlertCondition {
        AlertCondition::NodeMetric {
            metric: NodeAlertMetric::Cpu,
            op: AlertOp::Gt,
            value: v,
        }
    }

    fn mem(v: f64) -> AlertCondition {
        AlertCondition::NodeMetric {
            metric: NodeAlertMetric::MemPercent,
            op: AlertOp::Gt,
            value: v,
        }
    }

    fn rule(condition: serde_json::Value) -> AlertRuleSpec {
        serde_json::from_value(json!({
            "condition": condition, "severity": "warning", "targets": ["ops"]
        }))
        .unwrap()
    }

    fn err(condition: serde_json::Value) -> String {
        rule(condition).validate().unwrap_err().to_string()
    }

    /// 설계 §3.1의 예: 트리 JSON이 그대로 오간다(덧붙임 칸은 조건 칸 뒤, 기본값은 쓰지 않음).
    #[test]
    fn tree_json_round_trips() {
        let j = json!({"kind": "all", "of": [
            {"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 90.0, "for_secs": 300},
            {"kind": "any", "of": [
                {"kind": "node_metric", "metric": "mem_percent", "op": "gt", "value": 95.0},
                {"kind": "bond_degraded"}]}]});
        let c: AlertCondition = serde_json::from_value(j.clone()).unwrap();
        let AlertCondition::All { of } = &c else {
            panic!("{c:?}")
        };
        assert_eq!(of[0].for_secs, 300);
        assert_eq!(of[0].condition, cpu(90.0));
        assert_eq!(serde_json::to_value(&c).unwrap(), j);
        let text = serde_json::to_string(&of[0]).unwrap();
        assert_eq!(
            text,
            r#"{"kind":"node_metric","metric":"cpu","op":"gt","value":90.0,"for_secs":300}"#
        );
        // on·within_secs
        let t: Term = serde_json::from_value(
            json!({"kind": "task_failed", "within_secs": 600, "on": "self"}),
        )
        .unwrap();
        assert_eq!(t.within_secs, Some(600));
        assert_eq!(
            serde_json::to_value(&t).unwrap(),
            json!({"kind": "task_failed", "within_secs": 600})
        );
        let t: Term = serde_json::from_value(
            json!({"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 1, "on": "host"}),
        )
        .unwrap();
        assert_eq!(t.on, TermOn::Host);
    }

    /// 모르는 칸은 트리 안에서도 거절한다(잎·묶음·덧붙임 칸 값). 칸 없는 잎(`node_offline` 등)은 serde의 내부 태그
    /// 한계로 원래부터 남는 칸을 버린다(이 판 전과 같음).
    #[test]
    fn unknown_fields_are_rejected_inside_trees() {
        for j in [
            json!({"kind": "all", "of": [{"kind": "pool_usage", "percent": 1, "extra": 1}, {"kind": "node_joined"}]}),
            json!({"kind": "all", "of": [], "extra": 1}),
            json!({"kind": "all", "of": [{"kind": "node_offline", "on": "elsewhere"}]}),
            json!({"kind": "all", "of": [{"kind": "node_offline", "for_secs": -1}]}),
            json!({"kind": "all", "of": [{"kind": "nope"}]}),
            // 맨 위는 항이 아니다 — 맨 위 지속 시간은 규칙의 for_secs
            json!({"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 1, "for_secs": 30}),
            json!({"kind": "all", "of": [], "within_secs": 30}),
        ] {
            assert!(
                serde_json::from_value::<AlertCondition>(j.clone()).is_err(),
                "{j}"
            );
        }
    }

    /// 단일 조건 규칙은 바이트 하나 바뀌지 않는다(쓰기·읽기·식).
    #[test]
    fn single_condition_rules_are_byte_identical() {
        for text in [
            r#"{"condition":{"kind":"node_metric","metric":"cpu","op":"gt","value":90.0},"for_secs":300,"severity":"warning","targets":["ops"]}"#,
            r#"{"condition":{"kind":"node_link_down","role":"uplink"},"for_secs":30,"severity":"critical","targets":[]}"#,
            r#"{"enabled":false,"condition":{"kind":"task_failed","ops":["vm-start"]},"severity":"info","targets":["a","b"],"repeat_secs":0,"send_resolved":false,"nodes":["svc01"]}"#,
            r#"{"condition":{"kind":"vm_metric","metric":"mem_rss","op":"lt","value":12.5},"severity":"warning","targets":["ops"],"vms":["web"]}"#,
        ] {
            let spec: AlertRuleSpec = serde_json::from_str(text).unwrap();
            spec.validate().unwrap();
            assert_eq!(serde_json::to_string(&spec).unwrap(), text);
            assert!(!spec.condition.is_tree());
        }
        for (_, spec) in crate::alert::default_safety_rules() {
            let text = serde_json::to_string(&spec).unwrap();
            let back: AlertRuleSpec = serde_json::from_str(&text).unwrap();
            assert_eq!(back, spec);
            assert_eq!(serde_json::to_string(&back).unwrap(), text);
        }
    }

    /// 단일 조건의 평가: 값은 그 잎의 것, matched는 비어 있음(경보·알림이 지금과 같다), 타이머를 쓰지 않음.
    #[test]
    fn single_condition_evaluates_like_observe() {
        let c = cpu(90.0);
        let mut timers = LeafTimers::default();
        let v = evaluate(&c, &mut timers, 1000, &mut |path, t| {
            assert_eq!(path, "condition");
            assert_eq!(t.for_secs, 0);
            LeafSeen::observed(Some(Observation::new(true, Some(93.0))))
        });
        assert_eq!(v.truth, Truth::True);
        assert_eq!(v.value, Some(93.0));
        assert!(v.matched.is_empty());
        assert_eq!(v.observation(), Some(Observation::new(true, Some(93.0))));
        assert!(timers.is_empty());
        let v = evaluate(&c, &mut timers, 1000, &mut |_, _| LeafSeen::observed(None));
        assert_eq!(v.observation(), None);
    }

    /// Kleene 표: 그리고·또는·아님 × 참·거짓·모름
    #[test]
    fn kleene_tables() {
        use Truth::{False as F, True as T, Unknown as U};
        let all = [T, F, U];
        let and = [[T, F, U], [F, F, F], [U, F, U]];
        let or = [[T, T, T], [T, F, U], [T, U, U]];
        for (i, a) in all.iter().enumerate() {
            for (j, b) in all.iter().enumerate() {
                assert_eq!(a.and(*b), and[i][j], "{a:?} and {b:?}");
                assert_eq!(a.or(*b), or[i][j], "{a:?} or {b:?}");
            }
        }
        assert_eq!([T.not(), F.not(), U.not()], [F, T, U]);
        // 트리로도: 잎 두 개의 모든 조합이 같은 표를 낸다.
        for (i, a) in all.iter().enumerate() {
            for (j, b) in all.iter().enumerate() {
                let vals = [*a, *b];
                let run = |c: &AlertCondition| {
                    let mut k = 0;
                    evaluate(c, &mut LeafTimers::default(), 0, &mut |_, _| {
                        k += 1;
                        LeafSeen::State {
                            truth: vals[k - 1],
                            value: None,
                            detail: None,
                        }
                    })
                    .truth
                };
                let of = vec![Term::new(cpu(1.0)), Term::new(mem(1.0))];
                assert_eq!(run(&AlertCondition::All { of: of.clone() }), and[i][j]);
                assert_eq!(run(&AlertCondition::Any { of }), or[i][j]);
            }
        }
        // 모름은 거짓으로 새지 않는다: not(모름)은 모름, 규칙 단계에는 None
        let c = AlertCondition::All {
            of: vec![
                Term::new(cpu(1.0)),
                Term::new(AlertCondition::Not {
                    of: vec![Term::new(mem(1.0))],
                }),
            ],
        };
        let v = evaluate(&c, &mut LeafTimers::default(), 0, &mut |path, _| {
            if path == "condition.of[0]" {
                LeafSeen::observed(Some(Observation::new(true, Some(2.0))))
            } else {
                LeafSeen::unknown()
            }
        });
        assert_eq!(v.truth, Truth::Unknown);
        assert_eq!(v.observation(), None);
        assert!(v.matched.is_empty());
    }

    /// 잎 타이머: 참 → 모름(그대로) → 참(이어짐), 거짓이면 지운다. 다 차야 참이고 matched에 지난 시간이 붙는다.
    #[test]
    fn leaf_timers_survive_unknown_and_reset_on_false() {
        let mut cpu5 = Term::new(cpu(90.0));
        cpu5.for_secs = 300;
        let c = AlertCondition::All {
            of: vec![cpu5, Term::new(mem(95.0))],
        };
        let mut timers = LeafTimers::default();
        let mut step = |now: i64, cpu: Option<bool>| {
            evaluate(&c, &mut timers, now, &mut |path, _| {
                if path == "condition.of[0]" {
                    LeafSeen::observed(cpu.map(|h| Observation::new(h, Some(93.4))))
                } else {
                    LeafSeen::observed(Some(Observation::new(true, Some(96.1))))
                }
            })
        };
        assert_eq!(step(0, Some(true)).truth, Truth::False);
        assert_eq!(step(100_000, None).truth, Truth::Unknown);
        assert_eq!(step(299_000, Some(true)).truth, Truth::False);
        let v = step(370_000, Some(true));
        assert_eq!(v.truth, Truth::True);
        assert_eq!(v.value, None);
        assert_eq!(
            v.matched,
            vec![
                Match {
                    path: "condition.of[0]".into(),
                    text: "cpu 93.4 > 90 (for 6m 10s)".into(),
                    value: Some(93.4)
                },
                Match {
                    path: "condition.of[1]".into(),
                    text: "mem_percent 96.1 > 95".into(),
                    value: Some(96.1)
                },
            ]
        );
        assert_eq!(v.result.of[0].threshold, Some(90.0));
        // 거짓 한 번이면 처음부터
        assert_eq!(step(371_000, Some(false)).truth, Truth::False);
        assert_eq!(step(372_000, Some(true)).truth, Truth::False);
        assert_eq!(step(672_000, Some(true)).truth, Truth::True);
        assert_eq!(timers.since("condition.of[0]"), Some(372_000));
    }

    /// 묶음의 for_secs도 잰다.
    #[test]
    fn group_for_secs() {
        let mut g = Term::new(AlertCondition::Any {
            of: vec![Term::new(cpu(1.0)), Term::new(mem(1.0))],
        });
        g.for_secs = 60;
        let c = AlertCondition::All {
            of: vec![g, Term::new(AlertCondition::VmFailed)],
        };
        let mut timers = LeafTimers::default();
        let mut at = |now| {
            evaluate(&c, &mut timers, now, &mut |_, _| LeafSeen::State {
                truth: Truth::True,
                value: None,
                detail: None,
            })
            .truth
        };
        assert_eq!(at(0), Truth::False);
        assert_eq!(at(60_000), Truth::True);
    }

    /// 이벤트 잎은 within 안이면 참, 일어나지 않았으면 거짓(모름이 아님).
    #[test]
    fn event_leaves_use_within() {
        let mut ev = Term::new(AlertCondition::TaskFailed { ops: vec![] });
        ev.within_secs = Some(600);
        let c = AlertCondition::All {
            of: vec![ev, Term::new(cpu(90.0))],
        };
        let run = |last: Option<i64>| {
            evaluate(&c, &mut LeafTimers::default(), 1_000_000, &mut |path, _| {
                if path == "condition.of[0]" {
                    LeafSeen::Event { last }
                } else {
                    LeafSeen::observed(Some(Observation::new(true, Some(91.0))))
                }
            })
        };
        let v = run(Some(1_000_000 - 600_000));
        assert_eq!(v.truth, Truth::True);
        assert_eq!(v.matched[0].text, "task_failed: 10m ago");
        assert_eq!(run(Some(1_000_000 - 600_001)).truth, Truth::False);
        assert_eq!(run(None).truth, Truth::False);
    }

    /// 리더가 한 번 보내는 이벤트(백업 작업·DR 실행 실패, 게이트웨이 옮김)는 트리에 넣지 않는다(계획 82-2 — 대상마다 일어난
    /// 때를 기억하지 않음). 노드 이벤트(`task_failed`·`ha_recovery`)는 된다.
    #[test]
    fn leader_events_stay_out_of_trees() {
        let e = err(json!({"kind": "any", "of": [
            {"kind": "backup_verify_failed"}, {"kind": "backup_job_failed"}]}));
        assert_eq!(
            e,
            "condition.of[1]: backup_job_failed is an event the leader sends once; it cannot go in a condition tree, keep it as its own rule"
        );
        assert!(
            rule(json!({"kind": "any", "of": [
                {"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 90},
                {"kind": "ha_recovery", "within_secs": 60}]}))
            .validate()
            .is_ok()
        );
    }

    /// matched: 참인 가지만, 8개까지, 한 줄 120바이트까지, not은 "not …" 한 줄
    #[test]
    fn matched_is_bounded() {
        let of: Vec<Term> = (0..16).map(|i| Term::new(cpu(f64::from(i)))).collect();
        let c = AlertCondition::Any { of };
        let v = evaluate(&c, &mut LeafTimers::default(), 0, &mut |_, _| {
            LeafSeen::State {
                truth: Truth::True,
                value: Some(99.0),
                detail: None,
            }
        });
        assert_eq!(v.matched.len(), MAX_MATCHED);
        let c = AlertCondition::Any {
            of: vec![
                Term::new(AlertCondition::NodeLinkDown {
                    ports: None,
                    role: LinkRole::Any,
                    speed_drop: false,
                }),
                Term::new(cpu(1.0)),
            ],
        };
        let v = evaluate(&c, &mut LeafTimers::default(), 0, &mut |path, _| {
            if path == "condition.of[0]" {
                LeafSeen::State {
                    truth: Truth::True,
                    value: None,
                    detail: Some("가".repeat(100)),
                }
            } else {
                LeafSeen::observed(Some(Observation::new(false, Some(0.5))))
            }
        });
        assert_eq!(v.matched.len(), 1);
        assert!(v.matched[0].text.len() <= MAX_MATCH_TEXT);
        assert!(
            v.matched[0]
                .text
                .starts_with("node_link_down(role=any): 가")
        );
        assert!(v.matched[0].text.ends_with('…'));
        let c = AlertCondition::All {
            of: vec![
                Term::new(cpu(1.0)),
                Term::new(AlertCondition::Not {
                    of: vec![Term::new(mem(1.0))],
                }),
            ],
        };
        let v = evaluate(&c, &mut LeafTimers::default(), 0, &mut |path, _| {
            LeafSeen::observed(Some(Observation::new(path == "condition.of[0]", Some(2.0))))
        });
        assert_eq!(v.truth, Truth::True);
        assert_eq!(v.matched[1].text, "not node.mem_percent > 1");
        assert_eq!(v.matched[1].path, "condition.of[1]");
    }

    /// 한도: 잎 17, 깊이 5, 빈 묶음·항 하나, not 두 겹·not 항 둘, 같은 종류 묶음, 16 KiB
    #[test]
    fn limits() {
        let leaf = json!({"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 1});
        let many = |n: usize| json!({"kind": "any", "of": vec![leaf.clone(); n]});
        rule(many(16)).validate().unwrap();
        assert_eq!(
            err(json!({"kind": "all", "of": [many(16), leaf]})),
            "a condition tree has at most 16 conditions, not 17"
        );
        assert_eq!(
            err(many(17)),
            "condition: any needs 2-16 conditions, not 17"
        );
        assert_eq!(
            err(json!({"kind": "all", "of": []})),
            "condition: all needs 2-16 conditions, not 0"
        );
        assert_eq!(
            err(json!({"kind": "all", "of": [leaf]})),
            "condition: all needs 2-16 conditions, not 1"
        );
        assert_eq!(
            err(json!({"kind": "not", "of": [leaf, leaf]})),
            "condition: not needs exactly one condition, not 2"
        );
        assert_eq!(
            err(
                json!({"kind": "all", "of": [leaf, {"kind": "not", "of": [{"kind": "not", "of": [leaf]}]}]})
            ),
            "condition.of[1].of[0]: not inside not: remove both"
        );
        assert_eq!(
            err(json!({"kind": "all", "of": [leaf, {"kind": "all", "of": [leaf, leaf]}]})),
            "condition.of[1]: all inside all: flatten it into the outer all"
        );
        // 지속 시간이 붙은 같은 종류 묶음은 뜻이 달라 받는다.
        rule(json!({"kind": "all", "of": [leaf, {"kind": "all", "of": [leaf, leaf], "for_secs": 60}]}))
            .validate()
            .unwrap();
        let depth4 = json!({"kind": "all", "of": [leaf, {"kind": "any", "of": [leaf,
            {"kind": "all", "of": [leaf, leaf]}]}]});
        rule(depth4).validate().unwrap();
        let depth5 = json!({"kind": "all", "of": [leaf, {"kind": "any", "of": [leaf,
            {"kind": "all", "of": [leaf, {"kind": "not", "of": [leaf]}]}]}]});
        assert_eq!(
            err(depth5),
            "condition.of[1].of[1].of[1].of[0]: the condition tree is nested too deeply: use at most 4 levels"
        );
        let big = json!({"kind": "any", "of": [
            {"kind": "task_failed", "ops": vec!["a".repeat(63); 64]},
            {"kind": "task_failed", "ops": vec!["b".repeat(63); 64]},
            {"kind": "task_failed", "ops": vec!["c".repeat(63); 64]},
            {"kind": "task_failed", "ops": vec!["d".repeat(63); 64]},
            {"kind": "task_failed", "ops": vec!["e".repeat(63); 64]}]});
        assert!(err(big).ends_with("bytes: use at most 16384 bytes"));
    }

    /// 잎의 형식 오류·덧붙임 칸 오류에 경로가 붙는다.
    #[test]
    fn leaf_errors_carry_paths() {
        let leaf = json!({"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 1});
        assert_eq!(
            err(
                json!({"kind": "all", "of": [leaf, {"kind": "any", "of": [leaf, {"kind": "pool_usage", "percent": 101}]}]})
            ),
            "condition.of[1].of[1]: percent 101 is out of range: use 0-100"
        );
        assert_eq!(
            err(json!({"kind": "all", "of": [leaf, {"kind": "task_failed", "for_secs": 60}]})),
            "condition.of[1]: task_failed is an event condition: for_secs must be 0"
        );
        assert_eq!(
            err(json!({"kind": "all", "of": [leaf, {"kind": "task_failed", "within_secs": 3601}]})),
            "condition.of[1]: within_secs is out of range: use 1-3600"
        );
        assert_eq!(
            err(json!({"kind": "all", "of": [leaf, {"kind": "vm_failed", "within_secs": 60}]})),
            "condition.of[1]: within_secs only works with event conditions, not vm_failed"
        );
        assert_eq!(
            err(
                json!({"kind": "all", "of": [leaf, {"kind": "any", "of": [leaf, leaf], "within_secs": 60}]})
            ),
            "condition.of[1]: within_secs only works with event conditions, not any"
        );
        assert_eq!(
            err(json!({"kind": "all", "of": [leaf, {"kind": "vm_failed", "on": "host"}]})),
            "condition.of[1]: on: host only works with node conditions, not vm_failed"
        );
        assert_eq!(
            err(
                json!({"kind": "all", "of": [{"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 1, "for_secs": 86401}, leaf]})
            ),
            "condition.of[0]: for_secs 86401 is out of range: use 0-86400"
        );
    }

    /// 대상 하나·평가 자리 하나·긍정 잎
    #[test]
    fn subjects_evaluators_and_positive_leaves() {
        let node = json!({"kind": "node_metric", "metric": "cpu", "op": "gt", "value": 90});
        let vm = json!({"kind": "vm_metric", "metric": "cpu", "op": "gt", "value": 95});
        assert_eq!(
            err(json!({"kind": "all", "of": [node, vm]})),
            "condition.of[0] is about a node and condition.of[1] about a vm: one rule watches one kind of subject, split it into two rules"
        );
        assert_eq!(
            err(
                json!({"kind": "all", "of": [{"kind": "pool_usage", "percent": 80}, {"kind": "task_failed"}]})
            ),
            "condition.of[0] is about a pool and condition.of[1] about a node or vm: one rule watches one kind of subject, split it into two rules"
        );
        assert_eq!(
            err(json!({"kind": "all", "of": [node, {"kind": "node_offline"}]})),
            "condition.of[0] (cpu) is evaluated on each node and condition.of[1] (node_offline) on the leader; split them into two rules"
        );
        assert_eq!(
            err(json!({"kind": "not", "of": [{"kind": "node_offline"}]})),
            "at least one condition must be a positive 'if ...' condition: this tree is true when nothing happens"
        );
        assert_eq!(
            err(
                json!({"kind": "any", "of": [node, {"kind": "not", "of": [{"kind": "vm_failed", "on": "host"}]}]})
            ),
            "condition.of[1].of[0]: on: host only works with node conditions, not vm_failed"
        );
        // VM 규칙의 호스트 잎, 노드·VM 둘 다 되는 이벤트 잎
        let mut host = node.clone();
        host["on"] = json!("host");
        let spec = rule(json!({"kind": "all", "of": [vm, host, {"kind": "task_failed"}]}));
        spec.validate().unwrap();
        assert_eq!(spec.condition.subject_kind(), SubjectKind::Vm);
        assert_eq!(spec.condition.evaluator(), Evaluator::Node);
        // 링크(either) + 리더 → 리더, 링크 + 노드 → 노드, 링크만 → 리더
        let link = json!({"kind": "bond_degraded"});
        let c = rule(json!({"kind": "any", "of": [link, {"kind": "node_offline"}]}));
        c.validate().unwrap();
        assert_eq!(c.condition.evaluator(), Evaluator::Leader);
        let c = rule(json!({"kind": "all", "of": [link, node]}));
        c.validate().unwrap();
        assert_eq!(c.condition.evaluator(), Evaluator::Node);
        let c = rule(json!({"kind": "any", "of": [link, {"kind": "node_link_down"}]}));
        c.validate().unwrap();
        assert_eq!(c.condition.evaluator(), Evaluator::Leader);
        assert_eq!(c.condition.subject_kind(), SubjectKind::Node);
        // 긍정 잎이 있으면 not을 섞어도 된다.
        rule(json!({"kind": "all", "of": [node, {"kind": "not", "of": [link]}]}))
            .validate()
            .unwrap();
    }

    /// 거르기: vms는 VM 트리만, nodes는 잎 하나라도 금지면 금지
    #[test]
    fn filters_on_trees() {
        let vm = json!({"kind": "vm_metric", "metric": "cpu", "op": "gt", "value": 95});
        let mut spec = rule(json!({"kind": "all", "of": [vm, {"kind": "vm_failed"}]}));
        spec.vms = vec!["web".into()];
        spec.nodes = vec!["svc01".into()];
        spec.validate().unwrap();
        let mut spec = rule(
            json!({"kind": "any", "of": [{"kind": "bond_degraded"}, {"kind": "node_offline"}]}),
        );
        spec.vms = vec!["web".into()];
        assert_eq!(
            spec.validate().unwrap_err().to_string(),
            "vms only works with vm conditions, not any"
        );
        let mut spec = rule(json!({"kind": "any", "of": [
            {"kind": "dr_rpo_exceeded"}, {"kind": "dr_source_returned"}]}));
        spec.validate().unwrap();
        spec.nodes = vec!["svc01".into()];
        assert_eq!(
            spec.validate().unwrap_err().to_string(),
            "nodes does not work with dr_rpo_exceeded"
        );
        // 규칙 for_secs는 맨 위 묶음의 것 — 받는다.
        let mut spec = rule(json!({"kind": "all", "of": [vm, {"kind": "vm_failed"}]}));
        spec.for_secs = 300;
        spec.severity = Severity::Critical;
        spec.validate().unwrap();
    }
}
