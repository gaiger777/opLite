//! Linux가 아닌 곳(개발 중인 macOS): 파일 시스템 목록·얼리기·지표·끄기·비밀번호는 "unsupported"다(Windows·FreeBSD는 96-7).

use serde_json::Value;

use crate::proto::CmdError;

pub fn os_release_text() -> Option<String> {
    std::fs::read_to_string("/etc/os-release").ok()
}

pub fn hardware_address(_name: &str) -> Option<String> {
    None
}

pub fn fsinfo() -> Result<Value, CmdError> {
    Err(CmdError::unsupported("guest-get-fsinfo"))
}

pub fn freeze() -> Result<u64, CmdError> {
    Err(CmdError::unsupported("guest-fsfreeze-freeze"))
}

/// 얼린 것이 없으니 녹인 수는 0이다(녹이기는 늘 성공).
pub fn thaw() -> u64 {
    0
}

#[derive(Debug, Default)]
pub struct MetricsState;

impl MetricsState {
    pub fn new() -> Self {
        Self
    }
}

pub fn metrics(_state: &mut MetricsState) -> Result<Value, CmdError> {
    Err(CmdError::unsupported("orbivisor-metrics"))
}

pub fn shutdown(_mode: &str) -> Result<(), CmdError> {
    Err(CmdError::unsupported("guest-shutdown"))
}

pub fn set_password(_user: &str, _password: &str, _crypted: bool) -> Result<(), CmdError> {
    Err(CmdError::unsupported("guest-set-user-password"))
}
