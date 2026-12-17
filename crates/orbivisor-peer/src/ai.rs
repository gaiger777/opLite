//! AI 운영 도우미의 노드 사이 RPC(계획 84 §4.4): 대화는 집 노드의 로컬 파일이라, 집이 아닌 API 노드가 집 노드에 묻는다.
//! 단항 `AiCall`(찾기·목록·보기·지우기·사용량·제안 읽기·기록·연결 시험 — JSON)과 서버 흐름 `AiStream`(대화 이벤트 —
//! JSON, 첫 메시지는 열림 또는 거절). 인증·`assistant.use`는 API 노드가 보고, 집 노드는 대화 주인만 다시 맞춘다
//! (남의 대화는 없는 것처럼 404). 처리는 orbivisor-api가 [`AiSource`]로 넣는다. 기능 `ai-assistant`를 모든 노드가 알릴
//! 때만 부른다.

use std::collections::BTreeMap;

use async_trait::async_trait;
use futures_util::stream::BoxStream;
use orbivisor_types::ai::{
    AiContextRef, AiConversationMeta, AiConversationView, AiMcpTest, AiProposalView, AiSentView,
    AiSeqEvent, AiSettingsTest,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// 질문한 사람의 자격 증명(도구 호출마다 집 노드가 아직 살아 있는지 다시 본다). 세션은 쿠키 값이 아니라 그 SHA-256
/// (Raft 세션의 이름)만 간다 — 쿠키 값은 받은 노드를 떠나지 않는다. 그래도 `Debug`에 내지 않고, 집 노드도 메모리에만 둔다.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiAsker {
    pub user: Uuid,
    /// 세션으로 온 질문이면 그 쿠키 값의 SHA-256(hex)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// API 토큰으로 온 질문이면 그 토큰 id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<Uuid>,
    /// 질문 요청의 클라이언트 IP
    pub ip: String,
}

impl std::fmt::Debug for AiAsker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AiAsker")
            .field("user", &self.user)
            .field("session", &self.session.as_ref().map(|_| "***"))
            .field("token", &self.token)
            .field("ip", &self.ip)
            .finish()
    }
}

/// 집 노드에 적는 일
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "record", rename_all = "snake_case")]
pub enum AiRecord {
    /// 질문: `conversation`이 없으면 이 노드를 집으로 새 대화를 만든다(egress 노드 넘기기).
    Ask {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation: Option<Uuid>,
        asker: AiAsker,
        question: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<AiContextRef>,
    },
    /// 도는 차례를 멈춘다.
    Cancel {
        conversation: Uuid,
        user: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<Uuid>,
    },
}

/// 제안 하나에 할 일(계획 84 §6.4). 승인은 요청을 받은 노드가 한다 — 집 노드에서 제안을 잡고(`claim` — 답의 `claim`
/// 값이 그 뒤 일의 열쇠다), 그 노드에서 승인한 사람의 주체로 미리 보기를 다시 돌리고, 적용 직전에 집 노드에 적고
/// (`applying` — 파일에 남는다), 적용한 뒤 결과를 적는다(`finish`). 달라졌으면 `stale`, 그만두면 `release`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "act", rename_all = "snake_case")]
pub enum AiProposalAct {
    /// 읽기(만료는 읽을 때 판정한다)
    #[default]
    Get,
    /// 승인하려고 잡는다: 대기 중이고 만료되지 않았고 다른 승인이 잡고 있지 않아야 하고, `preview_hash`(사람이 본
    /// 카드의 것)가 지금 제안의 것과 같아야 한다(다르면 409 `proposal_stale`). 답은 `proposal_claim`.
    Claim {
        preview_hash: String,
    },
    /// 잡은 것을 그대로 놓는다(권한 없음·막힘 — 제안은 대기 중으로 남는다).
    Release {
        claim: String,
    },
    /// 다시 돌린 미리 보기가 달라졌다: 새 미리 보기로 바꾸고 상태 `stale`(사람이 새 차이를 보고 다시 승인).
    Stale {
        claim: String,
        preview: serde_json::Value,
        blocked: bool,
        preview_hash: String,
        #[serde(default)]
        warnings: Vec<orbivisor_types::ai::AiWarning>,
    },
    /// 이제 적용한다: 집 노드가 파일에 적는다. 이 뒤로 결과(`finish`) 없이 집 노드가 다시 뜨거나 잡은 시간이 지나면
    /// 제안은 "결과 모름"으로 실패가 되고 다시 적용되지 않는다.
    Applying {
        claim: String,
    },
    /// 적용했다(`applied`: 보통 API가 2xx) 또는 적용하지 못했다. `result`는 상태 번호·Task id·오류 코드와 문구.
    Finish {
        claim: String,
        applied: bool,
        result: serde_json::Value,
    },
    Reject,
}

/// 집 노드에 할 일
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum AiOp {
    /// 이 노드에 그 대화가 있나
    Locate {
        conversation: Uuid,
    },
    /// 이 노드의 대화 메타(`user`가 없으면 모든 사용자 — admin의 목록). `viewer`는 보는 사람(남의 대화는 제목을
    /// 비운다 — `admin_transcripts`가 꺼져 있으면), `token`은 토큰 요청이면 그 토큰(그 토큰이 만든 대화만).
    List {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        user: Option<Uuid>,
        viewer: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<Uuid>,
    },
    /// 화면 기록(`sent`면 보낸 요청 몸들). `admin`이면 남의 대화도 본다(내용은 `admin_transcripts`일 때만).
    Get {
        conversation: Uuid,
        user: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<Uuid>,
        #[serde(default)]
        admin: bool,
        #[serde(default)]
        sent: bool,
    },
    Delete {
        conversation: Uuid,
        user: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<Uuid>,
    },
    /// 그날(`YYYY-MM-DD`, UTC) 이 노드가 쓴 토큰(사용자별)
    Usage {
        day: String,
    },
    /// 제안에 할 일(주인만 — 남의 제안은 없는 것처럼 404. 토큰 요청은 그 토큰이 만든 대화의 제안만)
    Proposal {
        id: String,
        user: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<Uuid>,
        #[serde(default)]
        act: AiProposalAct,
    },
    Record(AiRecord),
    /// 저장된 설정으로 공급자 연결을 시험한다(egress 노드로 넘긴 `POST /ai/settings/test`).
    Test,
    /// 등록한 바깥 MCP 서버를 시험한다(egress 노드로 넘긴 `POST /ai/mcp-servers/test` — 계획 125-3, 기능 `ai-mcp-client`가
    /// 모든 노드에 있을 때만 보낸다).
    McpTest {
        name: String,
    },
}

/// `AiCall` 요청
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiCallRequest {
    pub op: AiOp,
}

/// 집 노드의 답
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", content = "value", rename_all = "snake_case")]
pub enum AiAnswer {
    /// 대화가 이 노드에 있다(주인)
    Located {
        owner: Uuid,
    },
    Conversations(Vec<AiConversationMeta>),
    Conversation(Box<AiConversationView>),
    Sent(AiSentView),
    Deleted,
    Usage(BTreeMap<Uuid, u64>),
    Proposal(Box<AiProposalView>),
    /// 승인하려고 잡은 제안과, 저장된 미리 보기의 지문, 잡은 표(그 뒤의 `applying`·`finish`·`stale`·`release`에 낸다)
    ProposalClaim {
        proposal: Box<AiProposalView>,
        preview_hash: String,
        claim: String,
    },
    Accepted {
        conversation: Uuid,
        turn: u32,
    },
    Cancelled {
        cancelled: bool,
    },
    Tested(AiSettingsTest),
    McpTested(AiMcpTest),
}

/// 하지 못한 까닭(API 오류 그대로 — 상태 코드·코드·문구)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("{message}")]
pub struct AiFault {
    pub status: u16,
    pub code: String,
    pub message: String,
    /// 다시 시도까지의 초(429 — 하루 예산은 UTC 자정까지). 옛 노드는 보내지 않는다(받는 쪽이 5초로 본다).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after: Option<u64>,
}

impl AiFault {
    pub fn new(status: u16, code: impl Into<String>, message: impl Into<String>) -> Self {
        AiFault {
            status,
            code: code.into(),
            message: message.into(),
            retry_after: None,
        }
    }

    pub fn not_found() -> Self {
        Self::new(404, "not_found", "conversation not found")
    }

    /// 그 노드에 닿지 못했다(503 `node_unreachable`)
    pub fn unreachable(why: impl std::fmt::Display) -> Self {
        Self::new(
            503,
            "node_unreachable",
            format!("the assistant's node did not answer: {why}"),
        )
    }

    /// 그 노드가 이 RPC를 모른다(409 `cluster_upgrading`)
    pub fn unsupported() -> Self {
        Self::new(
            409,
            "cluster_upgrading",
            "that node does not support the AI assistant yet; upgrade it first",
        )
    }
}

/// `AiCall`의 답
pub type AiReply = Result<AiAnswer, AiFault>;

/// `AiStream` 요청: `after`보다 큰 `seq`의 기록을 다시 보내고 그 뒤로 실시간
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiStreamRequest {
    pub conversation: Uuid,
    pub user: Uuid,
    /// 토큰 요청이면 그 토큰(그 토큰이 만든 대화만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<Uuid>,
    #[serde(default)]
    pub admin: bool,
    #[serde(default)]
    pub after: u64,
}

/// `AiStream`의 흐름 메시지: 첫 메시지는 `open` 또는 `fault`, 그 뒤로 `event`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "frame", content = "value", rename_all = "snake_case")]
pub enum AiStreamFrame {
    Open,
    Fault(AiFault),
    Event(Box<AiSeqEvent>),
}

/// 대화 이벤트의 흐름. 끝나면(대화가 지워졌거나 받는 쪽이 밀림) 받는 쪽이 `Last-Event-ID`로 다시 잇는다.
pub type AiEventStream = BoxStream<'static, AiSeqEvent>;

/// 이 노드의 도우미(orbivisor-api의 `AiService`)
#[async_trait]
pub trait AiSource: Send + Sync {
    async fn call(&self, req: AiCallRequest) -> AiReply;

    async fn stream(&self, req: AiStreamRequest) -> Result<AiEventStream, AiFault>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip_and_the_cookie_stays_out_of_debug() {
        let asker = AiAsker {
            user: Uuid::nil(),
            session: Some("c00kie-value".into()),
            token: None,
            ip: "192.0.2.7".into(),
        };
        assert!(!format!("{asker:?}").contains("c00kie"));
        let ops = [
            AiOp::Locate {
                conversation: Uuid::nil(),
            },
            AiOp::List {
                user: None,
                viewer: Uuid::nil(),
                token: None,
            },
            AiOp::Get {
                conversation: Uuid::nil(),
                user: Uuid::nil(),
                token: Some(Uuid::nil()),
                admin: true,
                sent: false,
            },
            AiOp::Delete {
                conversation: Uuid::nil(),
                user: Uuid::nil(),
                token: None,
            },
            AiOp::Usage {
                day: "2026-12-02".into(),
            },
            AiOp::Proposal {
                id: "p-1".into(),
                user: Uuid::nil(),
                token: None,
                act: AiProposalAct::Get,
            },
            AiOp::Proposal {
                id: "p-1".into(),
                user: Uuid::nil(),
                token: None,
                act: AiProposalAct::Stale {
                    claim: "c1".into(),
                    preview: serde_json::json!({ "steps": [] }),
                    blocked: true,
                    preview_hash: "ab".into(),
                    warnings: vec![orbivisor_types::ai::AiWarning::new(
                        "vm_shutdown",
                        "powers off",
                    )],
                },
            },
            AiOp::Proposal {
                id: "p-1".into(),
                user: Uuid::nil(),
                token: None,
                act: AiProposalAct::Applying { claim: "c1".into() },
            },
            AiOp::Proposal {
                id: "p-1".into(),
                user: Uuid::nil(),
                token: None,
                act: AiProposalAct::Finish {
                    claim: "c1".into(),
                    applied: true,
                    result: serde_json::json!({ "status": 202 }),
                },
            },
            AiOp::Record(AiRecord::Ask {
                conversation: None,
                asker,
                question: "why".into(),
                context: None,
            }),
            AiOp::Record(AiRecord::Cancel {
                conversation: Uuid::nil(),
                user: Uuid::nil(),
                token: None,
            }),
            AiOp::Test,
        ];
        for op in ops {
            let req = AiCallRequest { op };
            let back: AiCallRequest =
                serde_json::from_value(serde_json::to_value(&req).unwrap()).unwrap();
            assert_eq!(back, req);
        }
        let replies: [AiReply; 3] = [
            Ok(AiAnswer::Located { owner: Uuid::nil() }),
            Ok(AiAnswer::Usage(BTreeMap::from([(Uuid::nil(), 7)]))),
            Err(AiFault::not_found()),
        ];
        for reply in replies {
            let back: AiReply =
                serde_json::from_value(serde_json::to_value(&reply).unwrap()).unwrap();
            assert_eq!(back, reply);
        }
        for frame in [
            AiStreamFrame::Open,
            AiStreamFrame::Fault(AiFault::unsupported()),
        ] {
            let back: AiStreamFrame =
                serde_json::from_value(serde_json::to_value(&frame).unwrap()).unwrap();
            assert_eq!(back, frame);
        }
    }
}
