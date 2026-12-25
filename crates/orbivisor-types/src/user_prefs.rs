//! 사용자별 화면 설정(계획 161): 테마·언어·대시보드 배치·표의 칸처럼 웹 화면이 기억하는 것. 어느 노드의 주소로 들어와도 같은 화면이
//! 나오게 클러스터에 둔다. 서버는 값의 뜻을 모른다 — 이름과 글자만 담고 크기만 본다.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::resource::{Kind, Resource, ResourceSpec};

/// 사용자 한 명의 화면 설정. 리소스 이름은 사용자 id 문자열이다. 본인만 읽고 쓴다(`/auth/preferences`).
pub type UserPrefs = Resource<UserPrefsSpec, UserPrefsStatus>;

/// 이름의 길이 상한(바이트)
pub const MAX_PREF_NAME: usize = 200;
/// 값 하나의 상한(바이트)
pub const MAX_PREF_VALUE: usize = 16 * 1024;
/// 한 사용자의 이름과 값을 더한 상한(바이트). 설정은 Raft로 모든 노드에 복제된다.
pub const MAX_PREFS_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserPrefsSpec {
    /// 주인(User id)
    pub user: Uuid,
    #[serde(default)]
    pub values: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserPrefsStatus {}

impl ResourceSpec for UserPrefsSpec {
    const KIND: Kind = Kind::UserPrefs;
    type Status = UserPrefsStatus;
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum UserPrefsError {
    #[error("a preference name must be 1-{MAX_PREF_NAME} bytes without control characters")]
    BadName,
    #[error("a preference value must be at most {MAX_PREF_VALUE} bytes")]
    ValueTooLong,
    #[error("the preferences of a user must be at most {MAX_PREFS_BYTES} bytes in total")]
    TooLarge,
}

impl UserPrefsSpec {
    /// `changes`의 이름만 바꾼다(`None`이면 지운다). 다른 이름은 그대로라 두 브라우저가 서로의 설정을 지우지 않는다.
    /// 줄이는 변경은 이미 상한을 넘었어도 받는다.
    pub fn apply(
        &mut self,
        changes: &BTreeMap<String, Option<String>>,
    ) -> Result<(), UserPrefsError> {
        let before = self.bytes();
        for (name, value) in changes {
            if name.is_empty() || name.len() > MAX_PREF_NAME || name.chars().any(char::is_control) {
                return Err(UserPrefsError::BadName);
            }
            match value {
                Some(v) if v.len() > MAX_PREF_VALUE => return Err(UserPrefsError::ValueTooLong),
                Some(v) => {
                    self.values.insert(name.clone(), v.clone());
                }
                None => {
                    self.values.remove(name);
                }
            }
        }
        let after = self.bytes();
        if after > MAX_PREFS_BYTES && after > before {
            return Err(UserPrefsError::TooLarge);
        }
        Ok(())
    }

    fn bytes(&self) -> usize {
        self.values.iter().map(|(k, v)| k.len() + v.len()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changes(items: &[(&str, Option<&str>)]) -> BTreeMap<String, Option<String>> {
        items
            .iter()
            .map(|(k, v)| (k.to_string(), v.map(String::from)))
            .collect()
    }

    fn spec() -> UserPrefsSpec {
        UserPrefsSpec {
            user: Uuid::nil(),
            values: BTreeMap::new(),
        }
    }

    #[test]
    fn apply_changes_only_the_named_values() {
        let mut s = spec();
        s.apply(&changes(&[
            ("theme", Some("dark")),
            ("language", Some("ko")),
        ]))
        .unwrap();
        s.apply(&changes(&[("theme", None), ("density", Some("compact"))]))
            .unwrap();
        let names: Vec<_> = s.values.keys().map(String::as_str).collect();
        assert_eq!(names, ["density", "language"]);
    }

    #[test]
    fn apply_checks_names_and_sizes() {
        let long_name = "n".repeat(MAX_PREF_NAME + 1);
        for name in ["", "a\nb", long_name.as_str()] {
            assert_eq!(
                spec().apply(&changes(&[(name, Some("x"))])),
                Err(UserPrefsError::BadName)
            );
        }
        let big = "x".repeat(MAX_PREF_VALUE);
        assert_eq!(
            spec().apply(&changes(&[("a", Some(&format!("{big}x")))])),
            Err(UserPrefsError::ValueTooLong)
        );
        let mut s = spec();
        s.apply(&changes(&[
            ("a", Some(&big)),
            ("b", Some(&big)),
            ("c", Some(&big)),
        ]))
        .unwrap();
        // 이름까지 세므로 넷은 상한을 넘는다.
        assert_eq!(
            s.clone().apply(&changes(&[("d", Some(&big))])),
            Err(UserPrefsError::TooLarge)
        );
        s.apply(&changes(&[("a", None), ("d", Some(&big))]))
            .unwrap();
    }
}
