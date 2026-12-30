//! 게스트 에이전트의 노드 사이 RPC(`GuestAgent`, 계획 59 §8): 한 노드의 API가 VM이 도는 노드의 게스트 정보 캐시를
//! 읽거나(필요하면 지금 묻기) 게스트 비밀번호를 설정한다. 파일 복원 세션 노드는 다른 노드에서 도는 VM에 파일 일
//! 하나씩(`File` — 계획 69 §12)을 보낸다. 처리는 opld가 [`GuestAgentSource`]로 넣는다.

use std::fmt;

use async_trait::async_trait;
use orbivisor_types::file_restore::{GuestFileAnswer, GuestFileOp};
use orbivisor_types::guest::GuestInfoResponse;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// VM 하나에 할 일
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum GuestAgentOp {
    /// 게스트 정보 읽기. `refresh`면 캐시 대신 지금 묻는다(VM마다 5초에 한 번).
    Info { refresh: bool },
    /// 게스트 사용자의 비밀번호 설정. 비밀번호는 저장하지도 적지도 않는다.
    SetPassword { user: String, password: String },
    /// 게스트 파일 일 하나(되돌려 쓰기 — `FileOpen`·`FileWrite`·`FileClose`·`FileExists`·`Exec`·능력). 그 노드가 일마다
    /// 에이전트 잠금을 쥐고 놓는다.
    File { file: GuestFileOp },
    /// Orbivisor 에이전트를 이 노드의 도구 ISO 판으로 바꾼다(계획 140). `dry_run`이면 바꾸지 않고 할 수 있는지와 판만 본다.
    UpdateAgent { dry_run: bool },
    /// 지난 확인에서 본 보안 공지의 목록(계획 199)
    OsPatches,
}

/// 비밀번호는 적지 않는다.
impl fmt::Debug for GuestAgentOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Info { refresh } => f.debug_struct("Info").field("refresh", refresh).finish(),
            Self::SetPassword { user, .. } => f
                .debug_struct("SetPassword")
                .field("user", user)
                .field("password", &"<redacted>")
                .finish(),
            Self::File { file } => f.debug_struct("File").field("file", file).finish(),
            Self::UpdateAgent { dry_run } => f
                .debug_struct("UpdateAgent")
                .field("dry_run", dry_run)
                .finish(),
            Self::OsPatches => f.write_str("OsPatches"),
        }
    }
}

/// `GuestAgent` 요청
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuestAgentRequest {
    pub vm: Uuid,
    pub op: GuestAgentOp,
}

/// 게스트 에이전트 일을 하지 못한 이유
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "error", content = "detail", rename_all = "snake_case")]
pub enum GuestAgentError {
    /// VM이 그 노드에서 돌고 있지 않다.
    #[error("the VM is not running")]
    NotRunning,
    /// VM에 게스트 에이전트 채널이 없다.
    #[error("the VM has no guest agent channel")]
    NoAgent,
    /// 에이전트가 답하지 않았다(API는 409 `guest_agent_unavailable`).
    #[error("guest agent unavailable: {0}")]
    Unavailable(String),
    /// 잘못된 사용자 이름·비밀번호(문구에 비밀번호를 넣지 않는다)
    #[error("{0}")]
    Invalid(String),
    /// 그 노드가 이 RPC를 모른다(옛 노드). 보내는 쪽에서만 생긴다.
    #[error("the node does not support the guest agent")]
    Unsupported,
    /// 그 노드에 닿지 못했다. 보내는 쪽에서만 생긴다.
    #[error("cannot reach the node: {0}")]
    Unreachable(String),
    /// 에이전트 업데이트를 할 수 없다(계획 140 — API는 409, 까닭마다 코드)
    #[error("{0}")]
    UpdateRefused(orbivisor_types::guest_tools::AgentUpdateRefusal),
}

/// `GuestAgent`의 답: 정보 읽기면 `info`, 비밀번호 설정이 됐으면 둘 다 None이다.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GuestAgentReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub info: Option<GuestInfoResponse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<GuestAgentError>,
    /// 파일 일의 답
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<GuestFileAnswer>,
    /// 에이전트 업데이트의 판(계획 140)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<orbivisor_types::guest_tools::AgentUpdate>,
    /// 보안 공지의 목록(계획 199). 그 노드에서 확인한 적이 없으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os_patches: Option<orbivisor_types::os_patch::OsPatchReport>,
}

/// 이 노드에서 도는 VM의 게스트 에이전트를 다루는 처리(opld의 게스트 정보 캐시)
#[async_trait]
pub trait GuestAgentSource: Send + Sync {
    /// VM의 게스트 정보. 이 노드에서 돌지 않으면 `not_running`, 채널이 없거나 에이전트가 답한 적이 없으면 `no_agent`다.
    async fn info(&self, vm: Uuid, refresh: bool) -> GuestInfoResponse;

    /// 게스트 사용자 `user`의 비밀번호를 바꾼다.
    async fn set_password(
        &self,
        vm: Uuid,
        user: &str,
        password: &str,
    ) -> Result<(), GuestAgentError>;

    /// VM의 게스트 에이전트에 파일 일 하나를 한다(계획 69 §12). 기본은 하지 않는다(`Unsupported`).
    async fn file(&self, vm: Uuid, op: GuestFileOp) -> Result<GuestFileAnswer, GuestAgentError> {
        let _ = (vm, op);
        Err(GuestAgentError::Unsupported)
    }

    /// VM의 Orbivisor 에이전트를 이 노드의 도구 ISO 판으로 바꾼다(계획 140). 기본은 하지 않는다(`Unsupported`).
    async fn update_agent(
        &self,
        vm: Uuid,
        dry_run: bool,
    ) -> Result<orbivisor_types::guest_tools::AgentUpdate, GuestAgentError> {
        let _ = (vm, dry_run);
        Err(GuestAgentError::Unsupported)
    }

    /// 이 노드가 지난번에 확인한 VM의 보안 공지(계획 199)
    async fn os_patches(&self, vm: Uuid) -> Option<orbivisor_types::os_patch::OsPatchReport> {
        let _ = vm;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_password_never_shows_in_debug_output() {
        let op = GuestAgentOp::SetPassword {
            user: "Administrator".into(),
            password: "hunter2".into(),
        };
        let shown = format!(
            "{:?}",
            GuestAgentRequest {
                vm: Uuid::nil(),
                op
            }
        );
        assert!(shown.contains("Administrator"), "{shown}");
        assert!(!shown.contains("hunter2"), "{shown}");
    }

    /// 파일 일은 `{"op":"file","file":{"op":…}}`로 가고, 쓰는 데이터는 디버그 출력에 나오지 않는다.
    #[test]
    fn file_ops_round_trip_and_hide_data() {
        let req = GuestAgentRequest {
            vm: Uuid::nil(),
            op: GuestAgentOp::File {
                file: GuestFileOp::Write {
                    handle: 1,
                    data: "c2VjcmV0".into(),
                },
            },
        };
        let json = serde_json::to_value(&req).unwrap();
        assert_eq!(json["op"]["op"], "file");
        assert_eq!(json["op"]["file"]["op"], "write");
        assert_eq!(
            serde_json::from_value::<GuestAgentRequest>(json).unwrap(),
            req
        );
        assert!(!format!("{req:?}").contains("c2VjcmV0"));
        let reply = GuestAgentReply {
            info: None,
            error: None,
            file: Some(GuestFileAnswer::Written { count: 6 }),
            update: None,
            os_patches: None,
        };
        let json = serde_json::to_string(&reply).unwrap();
        assert_eq!(json, r#"{"file":{"answer":"written","count":6}}"#);
        assert_eq!(
            serde_json::from_str::<GuestAgentReply>(&json).unwrap(),
            reply
        );
    }

    /// 에이전트 업데이트 요청·판·거절이 JSON으로 오간다(계획 140).
    #[test]
    fn agent_updates_round_trip_as_json() {
        use orbivisor_types::guest_tools::{AgentUpdate, AgentUpdateRefusal};
        let req = GuestAgentRequest {
            vm: Uuid::nil(),
            op: GuestAgentOp::UpdateAgent { dry_run: true },
        };
        let json = serde_json::to_value(&req).unwrap();
        assert_eq!(
            json["op"],
            serde_json::json!({ "op": "update_agent", "dry_run": true })
        );
        assert_eq!(
            serde_json::from_value::<GuestAgentRequest>(json).unwrap(),
            req
        );
        for reply in [
            GuestAgentReply {
                info: None,
                error: None,
                file: None,
                update: Some(AgentUpdate {
                    from: Some("0.1.0".into()),
                    to: Some("0.1.1".into()),
                }),
                os_patches: None,
            },
            GuestAgentReply {
                info: None,
                error: Some(GuestAgentError::UpdateRefused(
                    AgentUpdateRefusal::Unsupported("no key".into()),
                )),
                file: None,
                update: None,
                os_patches: None,
            },
        ] {
            let json = serde_json::to_string(&reply).unwrap();
            assert_eq!(
                serde_json::from_str::<GuestAgentReply>(&json).unwrap(),
                reply,
                "{json}"
            );
        }
    }

    #[test]
    fn requests_and_errors_round_trip_as_json() {
        let req = GuestAgentRequest {
            vm: Uuid::nil(),
            op: GuestAgentOp::Info { refresh: true },
        };
        let json = serde_json::to_value(&req).unwrap();
        assert_eq!(json["op"]["op"], "info");
        assert_eq!(
            serde_json::from_value::<GuestAgentRequest>(json).unwrap(),
            req
        );
        let reply = GuestAgentReply {
            info: None,
            error: Some(GuestAgentError::Unavailable("timed out".into())),
            file: None,
            update: None,
            os_patches: None,
        };
        let json = serde_json::to_string(&reply).unwrap();
        assert_eq!(
            json,
            r#"{"error":{"error":"unavailable","detail":"timed out"}}"#
        );
        assert_eq!(
            serde_json::from_str::<GuestAgentReply>(&json).unwrap(),
            reply
        );
    }
}
