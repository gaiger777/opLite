//! 게스트 도구(계획 96): 에이전트 자동 설치의 VM 상태(`VmStatus.guest_tools`)와 노드가 가진 도구 ISO(`NodeStatus.guest_tools`).

use serde::{Deserialize, Serialize};

/// 도구 ISO의 볼륨 이름표(게스트 스크립트가 이 이름으로 CD를 찾는다)
pub const ISO_LABEL: &str = "OBVTOOLS";
/// Orbivisor 게스트 에이전트의 virtio-serial 포트 이름(qemu-ga 포트 `org.qemu.guest_agent.0` 옆의 둘째 포트)
pub const AGENT_PORT: &str = "io.orbivisor.agent.0";
/// 설치를 시작한 뒤 에이전트가 답하지 않으면 실패로 보는 시간(설계 §4.5)
pub const INSTALL_TIMEOUT_SECS: u64 = 20 * 60;
/// 게스트가 알린 에이전트 판 글의 상한(바이트, 넘으면 자름)
pub const MAX_VERSION_BYTES: usize = 64;
/// 실패 까닭 글의 상한(바이트)
pub const MAX_ERROR_BYTES: usize = 512;

/// 자동 설치의 단계
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum GuestToolsState {
    /// 아직 켜지 않음(다음 시작 때 도구 CD를 단다)
    #[default]
    Pending,
    /// 도구 CD를 달고 켰고 에이전트의 첫 답을 기다림
    Installing,
    /// 에이전트가 답했다. 다음 시작부터는 깔지 않는다.
    Done,
    /// 시간 안에 답이 없었다(VM은 그대로 돈다)
    Failed,
}

/// 답한 에이전트의 종류
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum InstalledAgent {
    QemuGa,
    Orbivisor,
}

/// VM의 자동 설치 상태(`VmStatus.guest_tools`). VM을 돌리는 노드의 작업자가 쓴다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct GuestToolsStatus {
    pub state: GuestToolsState,
    /// 답한 에이전트(`done`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub agent: Option<InstalledAgent>,
    /// 에이전트가 알린 판(게스트 값 — [`MAX_VERSION_BYTES`]로 자름)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub version: Option<String>,
    /// 이 단계가 된 때(유닉스 초)
    #[serde(default)]
    pub since: u64,
    /// `failed`의 까닭
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false, default))]
    pub error: Option<String>,
}

/// 노드가 가진 도구 ISO(`/usr/share/orbivisor/guest-tools/`). 없으면 그 노드에서는 도구 CD를 달 수 없다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct NodeGuestTools {
    /// ISO의 판(= 그 노드의 Orbivisor 판이 낸 것)
    pub version: String,
    /// ISO 파일의 SHA-256(16진 소문자). 마이그레이션 받는 쪽이 같은 ISO를 가졌는지 본다.
    pub sha256: String,
}

/// 글을 `max` 바이트 안으로 자른다(문자 경계).
pub fn clip(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_round_trips_and_omits_empty_fields() {
        let s = GuestToolsStatus {
            state: GuestToolsState::Installing,
            since: 7,
            ..Default::default()
        };
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "state": "installing", "since": 7 })
        );
        let done = GuestToolsStatus {
            state: GuestToolsState::Done,
            agent: Some(InstalledAgent::QemuGa),
            version: Some("9.2.0".into()),
            since: 9,
            error: None,
        };
        let json = serde_json::to_value(&done).unwrap();
        assert_eq!(
            json,
            serde_json::json!({ "state": "done", "agent": "qemu_ga", "version": "9.2.0", "since": 9 })
        );
        assert_eq!(
            serde_json::from_value::<GuestToolsStatus>(json).unwrap(),
            done
        );
    }

    #[test]
    fn clip_keeps_char_boundaries() {
        assert_eq!(clip("abc", 5), "abc");
        assert_eq!(clip("abcdef", 3), "abc");
        assert_eq!(clip("가나다", 4), "가");
    }
}
