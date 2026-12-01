//! HA 검사의 다중 조건(계획 82 §8). 잎이 참이면 "실패"다. 노드가 재는 잎(`link`·`ping`·`pool`·`cluster_link`), 노드
//! 레코드로 정하는 잎(`hardware`), 리더가 정하는 잎(`power_off`)을 `all`·`any`·`not`으로 묶는다. 여기에는 타입·형식
//! 검증·3값 평가와 펜싱 안전 규칙(§8.3)의 순수 함수만 둔다 — `HaCheckSpec.when`·노드 보고·리더 연결은 82-7
//! (`orbivisord` 검사기·`orbivisor-api` `ha_health`).

use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::{HaCheckAction, HaCheckError, HaCheckRole, HaCheckTarget};
use crate::alert::Truth;

/// 트리 하나의 잎 수 상한
pub const MAX_HA_LEAVES: usize = 8;
/// 트리 깊이 상한(맨 위 묶음 → 묶음 → 잎)
pub const MAX_HA_DEPTH: usize = 3;
/// 펜싱 안전 검사에서 트리를 펼친 가지(DNF) 수 상한
pub const MAX_HA_BRANCHES: usize = 64;
/// 위험 대응(`fence`·`restart_elsewhere`) 다중 조건 검사의 grace 하한(초)
pub const MIN_DANGEROUS_GRACE_SECS: u32 = 30;
/// 모든 가지가 `power_off` 하나뿐일 때의 grace 하한(초 — 꺼짐 확인이라 짧아도 된다)
pub const MIN_POWER_OFF_GRACE_SECS: u32 = 10;
/// 다중 조건 검사의 위험 대응은 클러스터에서 이 시간(ms) 안에 노드 하나만
pub const DANGEROUS_SPACING_MS: i64 = 600_000;

/// 하드웨어 잎이 보는 부품
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum HaHardwarePart {
    PsuRedundancy,
    Psu,
    Fan,
    Temperature,
    Disk,
    Memory,
    Raid,
}

/// 하드웨어 잎의 문턱 단계(이 단계 이상이면 참)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum HaHardwareLevel {
    Warning,
    #[default]
    Critical,
}

/// HA 검사 조건(잎이 참 = 실패)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum HaCondition {
    /// 항이 모두 참(2~8개)
    All {
        #[cfg_attr(feature = "openapi", schema(no_recursion))]
        of: Vec<HaCondition>,
    },
    /// 항 가운데 하나라도 참(2~8개)
    Any {
        #[cfg_attr(feature = "openapi", schema(no_recursion))]
        of: Vec<HaCondition>,
    },
    /// 항(한 개)이 거짓
    Not {
        #[cfg_attr(feature = "openapi", schema(no_recursion))]
        of: Vec<HaCondition>,
    },
    /// 인터페이스 링크 실패(노드가 잼)
    Link { iface: String },
    /// 핑 실패(노드가 잼 — 지금 검사 대상과 같은 칸)
    Ping {
        #[cfg_attr(feature = "openapi", schema(value_type = Vec<String>, format = "ip"))]
        addresses: Vec<IpAddr>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
        via: Option<String>,
        #[serde(default = "one")]
        #[cfg_attr(feature = "openapi", schema(default = 1))]
        need: u8,
    },
    /// 스토리지 풀 경로 실패(노드가 잼). `degraded`면 저하도 참
    Pool {
        name: String,
        #[serde(default, skip_serializing_if = "is_false")]
        #[cfg_attr(feature = "openapi", schema(default))]
        degraded: bool,
    },
    /// 자동 클러스터 링크 검사 `cluster-link-<n>` 실패(노드가 잼)
    ClusterLink { n: u8 },
    /// 하드웨어 부품이 `level` 이상(노드 레코드로 정함 — 직접 증거가 아니다)
    Hardware {
        component: HaHardwarePart,
        #[serde(default)]
        #[cfg_attr(feature = "openapi", schema(default))]
        level: HaHardwareLevel,
    },
    /// 리스를 잃은 노드의 BMC가 전원 꺼짐이라고 답함(리더가 펜싱 방법으로 읽음)
    PowerOff,
}

fn one() -> u8 {
    1
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl HaCondition {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::All { .. } => "all",
            Self::Any { .. } => "any",
            Self::Not { .. } => "not",
            Self::Link { .. } => "link",
            Self::Ping { .. } => "ping",
            Self::Pool { .. } => "pool",
            Self::ClusterLink { .. } => "cluster_link",
            Self::Hardware { .. } => "hardware",
            Self::PowerOff => "power_off",
        }
    }

    fn terms(&self) -> &[HaCondition] {
        match self {
            Self::All { of } | Self::Any { of } | Self::Not { of } => of,
            _ => &[],
        }
    }

    fn is_group(&self) -> bool {
        matches!(self, Self::All { .. } | Self::Any { .. } | Self::Not { .. })
    }

    /// 노드가 재는 잎(노드 보고 `parts`에 깊이 우선 차례로 실린다)
    pub fn is_node_leaf(&self) -> bool {
        matches!(
            self,
            Self::Link { .. } | Self::Ping { .. } | Self::Pool { .. } | Self::ClusterLink { .. }
        )
    }

    /// 직접 증거(펜싱 안전 규칙 2): 노드가 잰 경로 실패나 BMC의 전원 꺼짐
    pub fn is_evidence(&self) -> bool {
        self.is_node_leaf() || matches!(self, Self::PowerOff)
    }

    /// 노드가 재는 잎을 깊이 우선 차례로(노드 보고 `parts`의 차례)
    pub fn node_leaves(&self) -> Vec<&HaCondition> {
        self.leaves()
            .into_iter()
            .filter(|l| l.is_node_leaf())
            .collect()
    }

    /// 트리에 `power_off` 잎이 있다(리더가 리스를 잃은 노드의 전원을 읽는다).
    pub fn has_power_off(&self) -> bool {
        self.leaves()
            .iter()
            .any(|l| matches!(l, HaCondition::PowerOff))
    }

    /// 잎을 깊이 우선 차례로
    pub fn leaves(&self) -> Vec<&HaCondition> {
        fn walk<'a>(c: &'a HaCondition, out: &mut Vec<&'a HaCondition>) {
            if c.is_group() {
                c.terms().iter().for_each(|t| walk(t, out));
            } else {
                out.push(c);
            }
        }
        let mut out = Vec::new();
        walk(self, &mut out);
        out
    }

    /// 형식: 한도(잎 8·깊이 3·묶음 2~8·not 1), not 아래 not·같은 종류 묶음 금지, 잎 칸(지금 검사 대상과 같은 검사 —
    /// 풀은 스토리지 역할만), 긍정 잎(모든 잎이 거짓일 때 참이면 거절)
    pub fn validate(&self, role: HaCheckRole) -> Result<(), HaTreeError> {
        fn walk(
            c: &HaCondition,
            path: &str,
            depth: usize,
            parent: Option<&'static str>,
            role: HaCheckRole,
            leaves: &mut usize,
        ) -> Result<(), HaTreeError> {
            let at = |error| HaTreeError::At {
                path: path.to_string(),
                error: Box::new(error),
            };
            if depth > MAX_HA_DEPTH {
                return Err(at(HaTreeError::TooDeep));
            }
            if !c.is_group() {
                *leaves += 1;
                let target = match c {
                    HaCondition::Link { iface } => Some(HaCheckTarget::Link {
                        iface: iface.clone(),
                    }),
                    HaCondition::Ping {
                        addresses,
                        via,
                        need,
                    } => Some(HaCheckTarget::Ping {
                        addresses: addresses.clone(),
                        via: via.clone(),
                        need: *need,
                    }),
                    HaCondition::Pool { name, .. } => {
                        Some(HaCheckTarget::Pool { name: name.clone() })
                    }
                    HaCondition::ClusterLink { n } if *n == 0 => {
                        return Err(at(HaTreeError::ClusterLink));
                    }
                    _ => None,
                };
                if let Some(t) = target {
                    t.validate(role).map_err(|e| at(HaTreeError::Leaf(e)))?;
                }
                return Ok(());
            }
            let kind = c.kind();
            let of = c.terms();
            if matches!(c, HaCondition::Not { .. }) {
                if of.len() != 1 {
                    return Err(at(HaTreeError::NotSize(of.len())));
                }
                if parent == Some("not") {
                    return Err(at(HaTreeError::NotNot));
                }
            } else {
                if !(2..=MAX_HA_LEAVES).contains(&of.len()) {
                    return Err(at(HaTreeError::GroupSize(kind, of.len())));
                }
                if parent == Some(kind) {
                    return Err(at(HaTreeError::Flatten(kind)));
                }
            }
            for (i, t) in of.iter().enumerate() {
                walk(
                    t,
                    &format!("{path}.of[{i}]"),
                    depth + 1,
                    Some(kind),
                    role,
                    leaves,
                )?;
            }
            Ok(())
        }
        let mut leaves = 0;
        walk(self, "when", 1, None, role, &mut leaves)?;
        if leaves > MAX_HA_LEAVES {
            return Err(HaTreeError::TooManyLeaves(leaves));
        }
        if self.true_when_nothing() {
            return Err(HaTreeError::NoPositive);
        }
        // 리뷰 2: `power_off`는 리스가 오래된 노드에서만 읽고 노드 잎은 그때 모름이라(`not`을 씌워도 모름), 긍정의 `power_off`와
        // 노드 잎이 함께 있는 가지는 참이 될 수 없다.
        // (가지가 너무 많으면 여기서는 넘어간다 — 위험 대응은 안전 검사가 거절한다.)
        if let Ok(branches) = self.branches() {
            for b in &branches {
                if b.iter()
                    .any(|(l, pos)| *pos && matches!(l, HaCondition::PowerOff))
                    && b.iter().any(|(l, _)| l.is_node_leaf())
                {
                    return Err(HaTreeError::NeverTrue {
                        branch: branch_text(b),
                    });
                }
            }
        }
        Ok(())
    }

    fn true_when_nothing(&self) -> bool {
        match self {
            Self::All { of } => of.iter().all(Self::true_when_nothing),
            Self::Any { of } => of.iter().any(Self::true_when_nothing),
            Self::Not { of } => !of.iter().all(Self::true_when_nothing),
            _ => false,
        }
    }

    /// 3값 평가(Kleene). `leaf`가 잎마다 참(실패)·거짓·모름을 준다 — 리스가 오래된 노드의 노드 잎, 옛 노드의 보고,
    /// 읽지 못한 BMC는 모름이다. 모름은 실패가 아니다(맨 위 모름 → 대응 없음, [`decide`]).
    pub fn eval(&self, leaf: &mut dyn FnMut(&HaCondition) -> Truth) -> Truth {
        match self {
            Self::All { of } => of
                .iter()
                .map(|t| t.eval(leaf))
                .fold(Truth::True, Truth::and),
            Self::Any { of } => of
                .iter()
                .map(|t| t.eval(leaf))
                .fold(Truth::False, Truth::or),
            Self::Not { of } => of
                .iter()
                .map(|t| t.eval(leaf))
                .fold(Truth::Unknown, |_, t| t.not()),
            c => leaf(c),
        }
    }

    /// 트리를 가지(DNF — `not`을 잎까지 밀어 넣고 `any`를 펴서 얻은 `all` 묶음들)로. 가지 하나는 (잎, 긍정인지) 목록이다.
    pub fn branches(&self) -> Result<Vec<Vec<(&HaCondition, bool)>>, HaTreeError> {
        fn dnf(c: &HaCondition, neg: bool) -> Result<Vec<Vec<(&HaCondition, bool)>>, HaTreeError> {
            match c {
                HaCondition::Not { of } => {
                    let mut out = Vec::new();
                    for t in of {
                        out.extend(dnf(t, !neg)?);
                    }
                    Ok(out)
                }
                HaCondition::All { of } | HaCondition::Any { of } => {
                    // 긍정의 all·부정의 any는 곱(그리고), 긍정의 any·부정의 all은 합(또는)
                    let product = matches!(c, HaCondition::All { .. }) != neg;
                    if product {
                        let mut acc: Vec<Vec<(&HaCondition, bool)>> = vec![Vec::new()];
                        for t in of {
                            let part = dnf(t, neg)?;
                            if acc.len().saturating_mul(part.len()) > MAX_HA_BRANCHES {
                                return Err(HaTreeError::TooManyBranches);
                            }
                            acc = acc
                                .iter()
                                .flat_map(|a| {
                                    part.iter().map(move |b| {
                                        let mut v = a.clone();
                                        v.extend(b.iter().copied());
                                        v
                                    })
                                })
                                .collect();
                        }
                        Ok(acc)
                    } else {
                        let mut out = Vec::new();
                        for t in of {
                            out.extend(dnf(t, neg)?);
                            if out.len() > MAX_HA_BRANCHES {
                                return Err(HaTreeError::TooManyBranches);
                            }
                        }
                        Ok(out)
                    }
                }
                leaf => Ok(vec![vec![(leaf, !neg)]]),
            }
        }
        dnf(self, false)
    }
}

/// 위험 대응인지(노드 전원을 끄거나 VM을 강제로 끈다)
pub fn is_dangerous(action: HaCheckAction) -> bool {
    matches!(
        action,
        HaCheckAction::Fence | HaCheckAction::RestartElsewhere
    )
}

/// 펜싱 안전 규칙(계획 82 §8.3)의 형식 쪽: 대응이 위험하면 가지마다 직접 증거(긍정의 `link`·`ping`·`pool`·
/// `cluster_link`·`power_off`)가 하나 이상이어야 하고(하드웨어만·`not`만 가지 거절), grace가 30초(모든 가지가
/// `power_off` 하나뿐이면 10초) 이상이어야 한다. 경고·옮기기는 막지 않는다.
pub fn check_safety(
    when: &HaCondition,
    action: HaCheckAction,
    grace_secs: u32,
) -> Result<(), HaTreeError> {
    if !is_dangerous(action) {
        return Ok(());
    }
    let branches = when.branches()?;
    let mut min = MIN_POWER_OFF_GRACE_SECS;
    for b in &branches {
        if !b.iter().any(|(leaf, pos)| *pos && leaf.is_evidence()) {
            return Err(HaTreeError::NoEvidence {
                branch: branch_text(b),
                action,
            });
        }
        let power_off_only = b
            .iter()
            .all(|(leaf, pos)| *pos && matches!(leaf, HaCondition::PowerOff));
        if !power_off_only {
            min = MIN_DANGEROUS_GRACE_SECS;
        }
    }
    if grace_secs < min {
        return Err(HaTreeError::Grace {
            grace: grace_secs,
            min,
        });
    }
    Ok(())
}

fn branch_text(b: &[(&HaCondition, bool)]) -> String {
    b.iter()
        .map(|(leaf, pos)| {
            let name = leaf_name(leaf);
            if *pos { name } else { format!("not {name}") }
        })
        .collect::<Vec<_>>()
        .join(" and ")
}

/// 잎의 짧은 이름(`link(bond0)`·`pool(nas)`·`hardware(fan)`·`power_off` — 오류·기록 Task 문구)
pub fn leaf_name(leaf: &HaCondition) -> String {
    match leaf {
        HaCondition::Link { iface } => format!("link({iface})"),
        HaCondition::Pool { name, .. } => format!("pool({name})"),
        HaCondition::ClusterLink { n } => format!("cluster_link({n})"),
        HaCondition::Ping { addresses, .. } => format!(
            "ping({})",
            addresses
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        HaCondition::Hardware { component, .. } => {
            format!("hardware({})", super::expr::part_name(*component))
        }
        c => c.kind().to_string(),
    }
}

/// 참인 가지(DNF)의 글(`link(bond0) and pool(nas)`) — 관찰 기록 Task의 "참이 된 가지". `leaf`가 잎마다 참·거짓·모름을 준다.
/// 가지의 긍정 잎은 참, 부정 잎은 거짓이어야 그 가지가 참이다. 가지가 너무 많으면 빈 목록이다.
pub fn true_branches(
    when: &HaCondition,
    leaf: &mut dyn FnMut(&HaCondition) -> Truth,
) -> Vec<String> {
    let Ok(branches) = when.branches() else {
        return Vec::new();
    };
    branches
        .iter()
        .filter(|b| {
            b.iter().all(|(l, pos)| {
                let t = leaf(l);
                if *pos {
                    t == Truth::True
                } else {
                    t == Truth::False
                }
            })
        })
        .map(|b| branch_text(b))
        .collect()
}

/// 리더가 (노드, 검사) 하나의 트리 결과로 내릴 판단
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HaDecision {
    /// 참이 아님(거짓·모름) — grace를 재지 않는다.
    Nothing,
    /// 참이지만 대응 대신 경고만
    Warn(WarnReason),
    /// 대응한다(grace는 따로 잰다).
    Respond,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarnReason {
    /// 대응이 `warn`
    Action,
    /// 보고한 노드의 과반에서 참 — 공유 장비 문제로 본다(규칙 3)
    Shared,
    /// 위험 대응이 클러스터에서 10분 안에 이미 다른 노드에 있었음(규칙 5 — 한 번에 한 노드)
    OneAtATime,
    /// 대상 노드가 리더 자신 — 리더는 자신을 끄지 않는다.
    Leader,
}

/// 펜싱 안전 규칙의 실행 쪽(규칙 1·3·5 — 순수). `truth`는 이 노드의 트리 결과, `true_nodes`·`reporting`은 같은
/// 검사를 보고한 노드 가운데 참인 수와 전체(모름을 낸 노드는 세지 않는다), `last_dangerous`는 다중 조건 검사의 위험
/// 대응을 마지막으로 한 때(ms, 다른 노드), `is_leader`는 대상 노드가 리더 자신인지.
pub fn decide(
    truth: Truth,
    action: HaCheckAction,
    true_nodes: usize,
    reporting: usize,
    last_dangerous: Option<i64>,
    is_leader: bool,
    now: i64,
) -> HaDecision {
    if truth != Truth::True {
        return HaDecision::Nothing;
    }
    if action == HaCheckAction::Warn {
        return HaDecision::Warn(WarnReason::Action);
    }
    if reporting > 0 && true_nodes * 2 > reporting {
        return HaDecision::Warn(WarnReason::Shared);
    }
    if is_dangerous(action) {
        if last_dangerous.is_some_and(|t| now - t < DANGEROUS_SPACING_MS) {
            return HaDecision::Warn(WarnReason::OneAtATime);
        }
        if is_leader && action == HaCheckAction::Fence {
            return HaDecision::Warn(WarnReason::Leader);
        }
    }
    HaDecision::Respond
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum HaTreeError {
    #[error("{path}: {error}")]
    At {
        path: String,
        error: Box<HaTreeError>,
    },
    #[error("{0}")]
    Leaf(HaCheckError),
    #[error("a check has at most {MAX_HA_LEAVES} conditions, not {0}")]
    TooManyLeaves(usize),
    #[error("the condition tree is nested too deeply: use at most {MAX_HA_DEPTH} levels")]
    TooDeep,
    #[error("{0} needs 2-{MAX_HA_LEAVES} conditions, not {1}")]
    GroupSize(&'static str, usize),
    #[error("not needs exactly one condition, not {0}")]
    NotSize(usize),
    #[error("not inside not: remove both")]
    NotNot,
    #[error("{0} inside {0}: flatten it into the outer {0}")]
    Flatten(&'static str),
    #[error("cluster_link n starts at 1")]
    ClusterLink,
    #[error(
        "at least one condition must be a positive 'if ...' condition: this tree is true when nothing fails"
    )]
    NoPositive,
    #[error("the condition has more than {MAX_HA_BRANCHES} branches when expanded: simplify it")]
    TooManyBranches,
    #[error(
        "the branch '{branch}' has no direct evidence (a failed link, ping, pool or cluster link, or power off): hardware warnings or 'not' alone never trigger {action}, use on_fail migrate or warn"
    )]
    NoEvidence {
        branch: String,
        action: HaCheckAction,
    },
    #[error(
        "the branch '{branch}' can never be true: power_off is read only when the node's lease is stale, and link, ping, pool and cluster_link are unknown then; put power_off in its own branch (power_off or (...))"
    )]
    NeverTrue { branch: String },
    #[error("grace_secs {grace} is too short for this check: use at least {min}")]
    Grace { grace: u32, min: u32 },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn c(j: serde_json::Value) -> HaCondition {
        serde_json::from_value(j).unwrap()
    }

    fn link(i: &str) -> serde_json::Value {
        json!({"kind": "link", "iface": i})
    }

    fn hw(part: &str) -> serde_json::Value {
        json!({"kind": "hardware", "component": part})
    }

    /// 설계 §8.1의 예가 오가고 형식·안전 검사를 지난다.
    #[test]
    fn design_example() {
        let j = json!({"kind": "any", "of": [
            {"kind": "power_off"},
            {"kind": "all", "of": [link("bond0"), {"kind": "pool", "name": "ceph-rbd"}]}]});
        let when = c(j.clone());
        assert_eq!(serde_json::to_value(&when).unwrap(), j);
        when.validate(HaCheckRole::Storage).unwrap();
        check_safety(&when, HaCheckAction::Fence, 30).unwrap();
        assert_eq!(
            check_safety(&when, HaCheckAction::Fence, 29),
            Err(HaTreeError::Grace { grace: 29, min: 30 })
        );
        assert_eq!(when.leaves().len(), 3);
        assert_eq!(
            serde_json::to_value(c(hw("psu"))).unwrap(),
            json!({"kind": "hardware", "component": "psu", "level": "critical"})
        );
    }

    /// 리뷰 2: 긍정의 `power_off`와 노드 잎이 한 가지에 있으면 참이 될 수 없어 거절한다(대응과 상관없이).
    #[test]
    fn power_off_with_a_node_leaf_in_one_branch_is_rejected() {
        let never = c(json!({"kind": "all", "of": [{"kind": "power_off"}, link("bond0")]}));
        assert_eq!(
            never.validate(HaCheckRole::Vm).unwrap_err().to_string(),
            "the branch 'power_off and link(bond0)' can never be true: power_off is read only when the node's lease is stale, and link, ping, pool and cluster_link are unknown then; put power_off in its own branch (power_off or (...))"
        );
        // not을 씌워도 그때 모름이다
        assert!(matches!(
            c(json!({"kind": "all", "of": [{"kind": "power_off"}, {"kind": "not", "of": [link("bond0")]}]}))
                .validate(HaCheckRole::Vm),
            Err(HaTreeError::NeverTrue { .. })
        ));
        // 따로 가지면 된다, 하드웨어 잎과는 함께 둬도 된다
        c(json!({"kind": "any", "of": [{"kind": "power_off"}, link("bond0")]}))
            .validate(HaCheckRole::Vm)
            .unwrap();
        c(json!({"kind": "all", "of": [{"kind": "power_off"}, hw("psu")]}))
            .validate(HaCheckRole::Vm)
            .unwrap();
    }

    /// 끄면 안 되는 경우부터: 하드웨어만 가지·not만 가지는 위험 대응에서 거절, 경고·옮기기는 받는다.
    #[test]
    fn branches_need_direct_evidence() {
        let hw_only = c(
            json!({"kind": "any", "of": [link("bond0"), {"kind": "all", "of": [hw("psu_redundancy"), hw("fan")]}]}),
        );
        hw_only.validate(HaCheckRole::Vm).unwrap();
        let e = check_safety(&hw_only, HaCheckAction::Fence, 60).unwrap_err();
        assert_eq!(
            e.to_string(),
            "the branch 'hardware(psu_redundancy) and hardware(fan)' has no direct evidence (a failed link, ping, pool or cluster link, or power off): hardware warnings or 'not' alone never trigger fence, use on_fail migrate or warn"
        );
        check_safety(&hw_only, HaCheckAction::Migrate, 10).unwrap();
        check_safety(&hw_only, HaCheckAction::Warn, 10).unwrap();
        // not 아래 링크는 증거가 아니다: all(hardware, not link) → 가지 하나, 긍정 증거 없음
        let not_only =
            c(json!({"kind": "all", "of": [hw("disk"), {"kind": "not", "of": [link("eth0")]}]}));
        not_only.validate(HaCheckRole::Vm).unwrap();
        assert!(matches!(
            check_safety(&not_only, HaCheckAction::RestartElsewhere, 60),
            Err(HaTreeError::NoEvidence { .. })
        ));
        // not(all(link, pool)) = any(not link, not pool) — 가지 둘 다 증거 없음(그리고 긍정 잎 없음으로 형식부터 거절)
        let neg = c(json!({"kind": "not", "of": [{"kind": "all", "of": [link("a"), link("b")]}]}));
        assert_eq!(neg.validate(HaCheckRole::Vm), Err(HaTreeError::NoPositive));
        assert!(check_safety(&neg, HaCheckAction::Fence, 60).is_err());
        // not(any(hardware, not link)) = all(not hardware, link) — 증거 있음
        let ok = c(
            json!({"kind": "not", "of": [{"kind": "any", "of": [hw("fan"), {"kind": "not", "of": [link("a")]}]}]}),
        );
        check_safety(&ok, HaCheckAction::Fence, 30).unwrap();
        let b = ok.branches().unwrap();
        assert_eq!(b.len(), 1);
        assert_eq!(branch_text(&b[0]), "not hardware(fan) and link(a)");
    }

    /// power_off 하나뿐인 가지만이면 grace 10초, 아니면 30초
    #[test]
    fn grace_floor() {
        let p = c(json!({"kind": "power_off"}));
        check_safety(&p, HaCheckAction::Fence, 10).unwrap();
        let both = c(json!({"kind": "any", "of": [{"kind": "power_off"}, link("x")]}));
        assert_eq!(
            check_safety(&both, HaCheckAction::RestartElsewhere, 10),
            Err(HaTreeError::Grace { grace: 10, min: 30 })
        );
    }

    /// 가지 수 상한(any 셋 × any 셋 × … 곱)
    #[test]
    fn too_many_branches() {
        let any3 = json!({"kind": "any", "of": [link("a"), link("b"), link("c")]});
        let big = c(json!({"kind": "all", "of": [any3, any3, any3, any3]}));
        assert_eq!(big.branches(), Err(HaTreeError::TooManyBranches));
        let any2 = json!({"kind": "any", "of": [link("a"), link("b")]});
        assert_eq!(
            c(json!({"kind": "all", "of": [any2, any2, any2]}))
                .branches()
                .unwrap()
                .len(),
            8
        );
    }

    /// 형식: 한도·잎 칸(풀은 스토리지만)·경로
    #[test]
    fn validation() {
        let l = link("eth0");
        let nine = c(json!({"kind": "any", "of": vec![l.clone(); 9]}));
        assert_eq!(
            nine.validate(HaCheckRole::Vm).unwrap_err().to_string(),
            "when: any needs 2-8 conditions, not 9"
        );
        let deep = c(
            json!({"kind": "all", "of": [l, {"kind": "any", "of": [l, {"kind": "not", "of": [l]}]}]}),
        );
        assert_eq!(
            deep.validate(HaCheckRole::Vm).unwrap_err().to_string(),
            "when.of[1].of[1].of[0]: the condition tree is nested too deeply: use at most 3 levels"
        );
        let leaves9 = c(json!({"kind": "all", "of": [
            {"kind": "any", "of": vec![l.clone(); 5]}, {"kind": "any", "of": vec![l.clone(); 4]}]}));
        assert_eq!(
            leaves9.validate(HaCheckRole::Vm),
            Err(HaTreeError::TooManyLeaves(9))
        );
        let pool = c(json!({"kind": "all", "of": [l, {"kind": "pool", "name": "p"}]}));
        assert_eq!(
            pool.validate(HaCheckRole::Vm).unwrap_err().to_string(),
            "when.of[1]: a pool target needs role storage or node, not vm"
        );
        pool.validate(HaCheckRole::Storage).unwrap();
        let bad = c(json!({"kind": "all", "of": [l, link("a/b")]}));
        assert!(
            bad.validate(HaCheckRole::Vm)
                .unwrap_err()
                .to_string()
                .starts_with("when.of[1]: invalid interface name")
        );
        let flat = c(json!({"kind": "any", "of": [l, {"kind": "any", "of": [l, l]}]}));
        assert_eq!(
            flat.validate(HaCheckRole::Vm).unwrap_err().to_string(),
            "when.of[1]: any inside any: flatten it into the outer any"
        );
        assert!(
            serde_json::from_value::<HaCondition>(json!({"kind": "link", "iface": "a", "x": 1}))
                .is_err()
        );
        assert_eq!(
            c(json!({"kind": "cluster_link", "n": 0})).validate(HaCheckRole::Management),
            Err(HaTreeError::At {
                path: "when".into(),
                error: Box::new(HaTreeError::ClusterLink)
            })
        );
    }

    /// 모름은 실패가 아니다: 리스가 오래된 노드(노드 잎 모름)는 참이 되지 않는다.
    #[test]
    fn unknown_is_never_failure() {
        let when = c(json!({"kind": "all", "of": [link("bond0"), {"kind": "pool", "name": "p"}]}));
        let t = when.eval(&mut |_| Truth::Unknown);
        assert_eq!(t, Truth::Unknown);
        assert_eq!(
            decide(t, HaCheckAction::Fence, 0, 3, None, false, 0),
            HaDecision::Nothing
        );
        // 하나만 실패 → 거짓 → 아무것도 안 함, 둘 다 실패 → 대응
        let mut k = 0;
        let t = when.eval(&mut |_| {
            k += 1;
            Truth::from_bool(k == 1)
        });
        assert_eq!(t, Truth::False);
        assert_eq!(when.eval(&mut |_| Truth::True), Truth::True);
        assert_eq!(
            decide(Truth::True, HaCheckAction::Fence, 1, 3, None, false, 0),
            HaDecision::Respond
        );
        // power_off 모름 or 링크 참 → 참
        let any = c(json!({"kind": "any", "of": [{"kind": "power_off"}, link("x")]}));
        assert_eq!(
            any.eval(&mut |l| if l.is_node_leaf() {
                Truth::True
            } else {
                Truth::Unknown
            }),
            Truth::True
        );
        assert_eq!(
            c(json!({"kind": "not", "of": [link("x")]})).eval(&mut |_| Truth::Unknown),
            Truth::Unknown
        );
    }

    /// 과반 참 → 경고만, 두 노드 동시 → 하나만, 리더 자신 안 끔, warn은 경고
    #[test]
    fn decisions() {
        let d = |a, t, r, last, leader| decide(Truth::True, a, t, r, last, leader, 1_000_000);
        assert_eq!(
            d(HaCheckAction::Fence, 2, 3, None, false),
            HaDecision::Warn(WarnReason::Shared)
        );
        assert_eq!(
            d(HaCheckAction::Fence, 1, 1, None, false),
            HaDecision::Warn(WarnReason::Shared)
        );
        assert_eq!(
            d(HaCheckAction::Fence, 1, 2, None, false),
            HaDecision::Respond
        );
        assert_eq!(
            d(
                HaCheckAction::RestartElsewhere,
                1,
                3,
                Some(1_000_000 - 599_999),
                false
            ),
            HaDecision::Warn(WarnReason::OneAtATime)
        );
        assert_eq!(
            d(HaCheckAction::Fence, 1, 3, Some(1_000_000 - 600_000), false),
            HaDecision::Respond
        );
        assert_eq!(
            d(HaCheckAction::Fence, 1, 3, None, true),
            HaDecision::Warn(WarnReason::Leader)
        );
        assert_eq!(
            d(HaCheckAction::Migrate, 1, 3, Some(999_999), true),
            HaDecision::Respond
        );
        assert_eq!(
            d(HaCheckAction::Warn, 1, 3, None, false),
            HaDecision::Warn(WarnReason::Action)
        );
    }
}
