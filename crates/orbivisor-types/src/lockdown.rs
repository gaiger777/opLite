//! 잠금 모드(계획 104 §2): 클러스터 설정 하나로 모든 노드의 원격 셸(SSH·Cockpit)을 끈다. 노드는 설정에 맞추고
//! 맞춘 결과를 `NodeStatus.lockdown`에 알린다.

use serde::{Deserialize, Serialize};

/// 예외 사용자 수 상한
pub const MAX_EXCEPTION_USERS: usize = 16;
/// 예외 사용자 이름 길이 상한(POSIX 사용자 이름)
pub const MAX_USER_NAME: usize = 32;

/// 잠금 모드
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum LockdownMode {
    /// 노드를 처음 상태로 둔다.
    #[default]
    Off,
    /// SSH(예외 사용자만)·Cockpit을 끈다. 로컬 콘솔은 비상용으로 남긴다.
    Normal,
    /// `normal`에 더해 로컬 콘솔 로그인(getty)까지 막는다.
    Strict,
}

impl LockdownMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Normal => "normal",
            Self::Strict => "strict",
        }
    }
}

/// 클러스터 설정의 잠금 모드(`SettingsSpec.lockdown`). `off`는 설정에 쓰지 않는다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct LockdownSettings {
    pub mode: LockdownMode,
    /// SSH로 들어올 수 있는 노드 사용자(POSIX 이름, 16개까지, `root`는 안 됨). 비면 SSH를 끈다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub exception_users: Vec<String>,
}

/// 예외 사용자 목록을 검사한다(설계 §2.1): `[a-z_][a-z0-9_-]*`, 32자 이하, 16개까지, `root`·겹침은 안 됨.
pub fn check_exception_users(users: &[String]) -> Result<(), String> {
    if users.len() > MAX_EXCEPTION_USERS {
        return Err(format!(
            "at most {MAX_EXCEPTION_USERS} exception users (got {})",
            users.len()
        ));
    }
    for (i, u) in users.iter().enumerate() {
        if u == "root" {
            return Err(
                "root cannot be an exception user; lockdown always refuses remote root logins"
                    .into(),
            );
        }
        if !user_name_ok(u) {
            return Err(format!(
                "exception user {u:?} is not a user name ([a-z_][a-z0-9_-]*, at most {MAX_USER_NAME} characters)"
            ));
        }
        if users[..i].contains(u) {
            return Err(format!("exception user {u} is given twice"));
        }
    }
    Ok(())
}

fn user_name_ok(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    name.len() <= MAX_USER_NAME
        && (first.is_ascii_lowercase() || first == '_')
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// 노드의 SSH 상태
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum SshState {
    /// sshd가 돌지 않는다.
    Off,
    /// 드롭인으로 예외 사용자만 받고 root 로그인을 막는다(`sshd -T`로 확인).
    Restricted,
    /// 제한 없이 돈다.
    On,
}

/// 노드의 Cockpit 상태
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum CockpitState {
    Off,
    On,
    /// 설치되지 않았다.
    Absent,
}

/// 노드의 로컬 콘솔 로그인(getty) 상태
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ConsoleState {
    On,
    /// getty가 mask되었다(`strict`).
    Off,
}

/// 노드가 잠금 모드에 맞춘 결과(설계 §2.3, `NodeStatus.lockdown`). 바뀔 때만 쓴다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NodeLockdown {
    /// 노드가 본 설정의 모드
    pub mode: LockdownMode,
    pub ssh: SshState,
    pub cockpit: CockpitState,
    pub console: ConsoleState,
    /// 이 노드에 없는 예외 사용자(`getent passwd`) — 들어오지 못한다.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub missing_users: Vec<String>,
    /// 비상 해제(`orbivisord lockdown release`) 중이라 설정을 따르지 않는다.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(default))]
    pub overridden: bool,
    /// 맞추지 못한 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn users(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    /// 이름 꼴·길이·수·root·겹침을 거른다.
    #[test]
    fn exception_users_are_checked() {
        assert!(check_exception_users(&users(&["admin", "_ops", "a-b_1"])).is_ok());
        assert!(check_exception_users(&[]).is_ok());
        assert!(check_exception_users(&users(&[&"a".repeat(32)])).is_ok());
        for bad in ["", "Admin", "1ops", "a.b", "a b", &"a".repeat(33)] {
            assert!(check_exception_users(&users(&[bad])).is_err(), "{bad:?}");
        }
        assert!(
            check_exception_users(&users(&["root"]))
                .unwrap_err()
                .contains("root")
        );
        assert!(
            check_exception_users(&users(&["a", "a"]))
                .unwrap_err()
                .contains("twice")
        );
        let many: Vec<String> = (0..17).map(|i| format!("u{i}")).collect();
        assert!(check_exception_users(&many[..16]).is_ok());
        assert!(check_exception_users(&many).unwrap_err().contains("16"));
    }

    /// 빈 칸은 쓰지 않고, 모르는 칸은 거절한다.
    #[test]
    fn settings_and_status_round_trip() {
        let s = LockdownSettings {
            mode: LockdownMode::Normal,
            exception_users: vec![],
        };
        assert_eq!(
            serde_json::to_value(&s).unwrap(),
            serde_json::json!({"mode": "normal"})
        );
        assert!(
            serde_json::from_value::<LockdownSettings>(
                serde_json::json!({"mode": "strict", "confirm": "strict"})
            )
            .is_err()
        );
        let n = NodeLockdown {
            mode: LockdownMode::Strict,
            ssh: SshState::Restricted,
            cockpit: CockpitState::Absent,
            console: ConsoleState::Off,
            missing_users: vec![],
            overridden: false,
            error: None,
        };
        let v = serde_json::to_value(&n).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"mode": "strict", "ssh": "restricted", "cockpit": "absent", "console": "off"})
        );
        assert_eq!(serde_json::from_value::<NodeLockdown>(v).unwrap(), n);
    }
}
