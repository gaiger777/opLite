//! 경보 무음(계획 111-2). 정한 시간 동안 맞는 경보의 **알림만** 보내지 않는다 — 평가와 화면(`GET /alerts`)은 그대로다
//! (Alertmanager의 silence). 맞춤은 규칙 이름·대상 종류·대상 이름·노드이고 빈 칸은 "모두"다. 끝난 무음은
//! [`SILENCE_KEEP_MS`] 뒤 리더가 지운다.

use serde::{Deserialize, Serialize};

use super::{AlertSubject, SubjectKind};
use crate::resource::{Kind, NameError, Resource, ResourceSpec, validate_name};

pub type AlertSilence = Resource<AlertSilenceSpec, AlertSilenceStatus>;

/// 무음 하나의 최대 길이(30일)
pub const MAX_SILENCE_MS: i64 = 30 * 86_400_000;
/// 끝난 무음을 남겨 두는 시간(7일)
pub const SILENCE_KEEP_MS: i64 = 7 * 86_400_000;
/// 까닭 글 최대 길이
pub const MAX_SILENCE_COMMENT: usize = 512;
/// 목록 칸(규칙·대상·노드) 하나의 최대 이름 수
pub const MAX_SILENCE_NAMES: usize = 64;

/// 경보 무음
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct AlertSilenceSpec {
    /// 이 규칙(이름)들의 경보만. 비면 모든 규칙
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub rules: Vec<String>,
    /// 이 종류의 대상만. 없으면 모든 종류
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub subject_kind: Option<SubjectKind>,
    /// 이 대상(이름 — 노드·VM·풀 …)들만. 비면 모든 대상
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub subjects: Vec<String>,
    /// 이 노드(이름)에서 일어난 경보만. 비면 모든 노드
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub nodes: Vec<String>,
    /// 시작(유닉스 ms)
    pub starts_at: i64,
    /// 끝(유닉스 ms, 시작보다 뒤, 길이 30일까지)
    pub ends_at: i64,
    /// 까닭(1~512자)
    pub comment: String,
}

impl ResourceSpec for AlertSilenceSpec {
    const KIND: Kind = Kind::AlertSilence;
    type Status = AlertSilenceStatus;
}

/// 무음의 상태(API가 만들 때 쓴다)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct AlertSilenceStatus {
    /// 만든 사용자(토큰이면 토큰 이름)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub created_by: Option<String>,
}

/// 무음 검증 오류
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum SilenceError {
    #[error("ends_at must be after starts_at")]
    Order,
    #[error("a silence lasts at most 30 days")]
    TooLong,
    #[error("give a comment (1-{MAX_SILENCE_COMMENT} characters)")]
    Comment,
    #[error("give at most {MAX_SILENCE_NAMES} names in rules, subjects and nodes each")]
    TooManyNames,
    #[error("invalid name: {0}")]
    Name(NameError),
}

impl AlertSilenceSpec {
    pub fn validate(&self) -> Result<(), SilenceError> {
        if self.ends_at <= self.starts_at {
            return Err(SilenceError::Order);
        }
        if self.ends_at - self.starts_at > MAX_SILENCE_MS {
            return Err(SilenceError::TooLong);
        }
        let len = self.comment.trim().chars().count();
        if len == 0 || self.comment.chars().count() > MAX_SILENCE_COMMENT {
            return Err(SilenceError::Comment);
        }
        for list in [&self.rules, &self.subjects, &self.nodes] {
            if list.len() > MAX_SILENCE_NAMES {
                return Err(SilenceError::TooManyNames);
            }
        }
        // 대상 이름은 리소스 이름이 아닐 수 있어(포트·부품 라벨 `노드/포트`) 비지 않았는지만 본다.
        for name in self.rules.iter().chain(&self.nodes) {
            validate_name(name).map_err(SilenceError::Name)?;
        }
        if let Some(s) = self.subjects.iter().find(|s| s.trim().is_empty()) {
            return Err(SilenceError::Name(NameError::new(s)));
        }
        Ok(())
    }

    /// `now`에 켜져 있는지(시작 ≤ now < 끝)
    pub fn active_at(&self, now: i64) -> bool {
        self.starts_at <= now && now < self.ends_at
    }

    /// 규칙 `rule`의 경보 `subject`가 이 무음에 맞는지(시각은 보지 않는다). 대상 이름은 이름이나 라벨
    /// (`노드/포트`)과 견준다.
    pub fn matches(&self, rule: &str, subject: &AlertSubject) -> bool {
        (self.rules.is_empty() || self.rules.iter().any(|r| r == rule))
            && self.subject_kind.is_none_or(|k| k == subject.kind)
            && (self.subjects.is_empty()
                || self
                    .subjects
                    .iter()
                    .any(|s| *s == subject.name || *s == subject.label()))
            && (self.nodes.is_empty()
                || subject
                    .node
                    .as_ref()
                    .is_some_and(|n| self.nodes.iter().any(|x| x == n)))
    }
}

/// `now`에 규칙 `rule`의 경보 `subject`를 가리는 켜진 무음(이름 순 첫째)
pub fn silenced_by<'a>(
    silences: &'a [AlertSilence],
    rule: &str,
    subject: &AlertSubject,
    now: i64,
) -> Option<&'a AlertSilence> {
    silences
        .iter()
        .filter(|s| s.spec.active_at(now) && s.spec.matches(rule, subject))
        .min_by(|a, b| a.name.cmp(&b.name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn spec() -> AlertSilenceSpec {
        AlertSilenceSpec {
            rules: vec![],
            subject_kind: None,
            subjects: vec![],
            nodes: vec![],
            starts_at: 1_000,
            ends_at: 2_000,
            comment: "kernel update".into(),
        }
    }

    fn subject(kind: SubjectKind, name: &str, node: Option<&str>) -> AlertSubject {
        AlertSubject {
            kind,
            id: Uuid::nil(),
            name: name.into(),
            node: node.map(str::to_string),
            port: None,
            component: None,
        }
    }

    #[test]
    fn validation() {
        assert_eq!(spec().validate(), Ok(()));
        let mut s = spec();
        s.ends_at = s.starts_at;
        assert_eq!(s.validate(), Err(SilenceError::Order));
        let mut s = spec();
        s.ends_at = s.starts_at + MAX_SILENCE_MS + 1;
        assert_eq!(s.validate(), Err(SilenceError::TooLong));
        let mut s = spec();
        s.comment = "  ".into();
        assert_eq!(s.validate(), Err(SilenceError::Comment));
        let mut s = spec();
        s.comment = "x".repeat(MAX_SILENCE_COMMENT + 1);
        assert_eq!(s.validate(), Err(SilenceError::Comment));
        let mut s = spec();
        s.rules = vec!["Bad Name".into()];
        assert!(matches!(s.validate(), Err(SilenceError::Name(_))));
        let mut s = spec();
        s.nodes = (0..=MAX_SILENCE_NAMES).map(|i| format!("n{i}")).collect();
        assert_eq!(s.validate(), Err(SilenceError::TooManyNames));
    }

    #[test]
    fn empty_fields_match_everything_and_filled_ones_narrow() {
        let vm = subject(SubjectKind::Vm, "web", Some("svc01"));
        assert!(spec().matches("cpu-high", &vm));

        let mut s = spec();
        s.rules = vec!["disk-full".into()];
        assert!(!s.matches("cpu-high", &vm));
        assert!(s.matches("disk-full", &vm));

        let mut s = spec();
        s.subject_kind = Some(SubjectKind::Node);
        assert!(!s.matches("cpu-high", &vm));
        assert!(s.matches(
            "cpu-high",
            &subject(SubjectKind::Node, "svc01", Some("svc01"))
        ));

        let mut s = spec();
        s.subjects = vec!["db".into()];
        assert!(!s.matches("cpu-high", &vm));
        s.subjects.push("web".into());
        assert!(s.matches("cpu-high", &vm));

        let mut s = spec();
        s.nodes = vec!["svc02".into()];
        assert!(!s.matches("cpu-high", &vm));
        // 노드를 모르는 경보(리더 경보 일부)는 노드를 고른 무음에 맞지 않는다.
        assert!(!s.matches("cpu-high", &subject(SubjectKind::Cluster, "lab", None)));
        s.nodes.push("svc01".into());
        assert!(s.matches("cpu-high", &vm));

        // 포트 경보는 라벨(`노드/포트`)로도 고른다.
        let mut port = subject(SubjectKind::Node, "svc01", Some("svc01"));
        port.port = Some("eth0".into());
        let mut s = spec();
        s.subjects = vec!["svc01/eth0".into()];
        assert!(s.matches("link-down", &port));
    }

    #[test]
    fn only_active_silences_apply_and_the_first_name_wins() {
        let vm = subject(SubjectKind::Vm, "web", Some("svc01"));
        let a = Resource::new("b-maint", spec());
        let mut later = spec();
        later.starts_at = 5_000;
        later.ends_at = 6_000;
        let b = Resource::new("a-later", later);
        let c = Resource::new("a-now", spec());
        let all = vec![a, b, c];
        assert_eq!(silenced_by(&all, "r", &vm, 999), None);
        assert_eq!(
            silenced_by(&all, "r", &vm, 1_000).map(|s| s.name.as_str()),
            Some("a-now")
        );
        assert_eq!(silenced_by(&all, "r", &vm, 2_000), None);
        assert_eq!(
            silenced_by(&all, "r", &vm, 5_500).map(|s| s.name.as_str()),
            Some("a-later")
        );
    }
}
