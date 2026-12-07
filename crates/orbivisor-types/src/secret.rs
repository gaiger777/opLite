//! 비밀 문자열([`Secret`]) — VMware 연결 비밀번호(계획 72)·ACME 키(계획 83)·iSCSI CHAP 비밀(계획 91)이 함께 쓴다.

use std::fmt;

use serde::{Deserialize, Serialize};

/// 비밀 문자열. JSON은 문자열 그대로(Raft에 저장)이고 `Debug`는 `<redacted>`다. API 보기·watch·감사에는 내지 않는다.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// 원본에 로그인할 때만 쓴다(로그·응답에 넣지 않는다).
    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

impl From<String> for Secret {
    fn from(value: String) -> Self {
        Self(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_hides_the_value_and_json_keeps_it() {
        let s = Secret::new("hunter2-hunter2");
        assert_eq!(format!("{s:?}"), "<redacted>");
        assert_eq!(serde_json::to_value(&s).unwrap(), "hunter2-hunter2");
        assert_eq!(s.expose(), "hunter2-hunter2");
        // 옛 경로도 같은 타입이다.
        let _: crate::vmware::Secret = s;
    }
}
