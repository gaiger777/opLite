//! `AppState.ai`(계획 84 §4): 도우미가 노드마다 하나 두는 것 — 도구가 부를 라우터, 이 노드가 집인 대화(파일 + 메모리의
//! 화면 이벤트·API 기록·구독), 도는 차례(동시 한도·취소), 사용량 장부와 예산, 대화 id → 집 노드 캐시.
//!
//! 라우터와 상태는 [`crate::router`]가 끝에 넣는다(라우터는 상태를 만든 뒤에 생긴다). 다른 노드가 묻는 일
//! (`AiCall`·`AiStream`)과 이 노드의 REST 처리기는 같은 [`AiService::local_call`]을 탄다.

use crate::ai::Locked;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant, SystemTime};

use async_trait::async_trait;
use axum::Router;
use axum::http::StatusCode;
use futures_util::{FutureExt, StreamExt};
use orbivisor_cluster::types::NodeId;
use orbivisor_peer::{
    AiAnswer, AiCallRequest, AiEventStream, AiFault, AiOp, AiProposalAct, AiRecord, AiReply,
    AiSource, AiStreamRequest,
};
use orbivisor_types::ai::{
    AI_ASSISTANT_NAME, AiAssistantSpec, AiContextRef, AiConversationMeta, AiConversationView,
    AiEvent, AiLimits, AiProposalCounts, AiProposalKind, AiProposalState, AiProposalView,
    AiProvider, AiSentView, AiSeqEvent, AiWarning, MAX_QUESTION_CHARS,
};
use orbivisor_types::audit::{AuditAuth, AuditEntry, AuditTarget};
use orbivisor_types::auth::UserSpec;
use orbivisor_types::node::NodeSpec;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, broadcast};
use uuid::Uuid;

use super::client::{ClientConfig, ModelClient};
use super::evidence::EvidenceIds;
use super::proposal::{
    CLAIM_TTL, Draft, DraftSlot, MAX_PENDING, PROPOSAL_TTL, ProposalSink, StoredProposal,
    conversation_of, proposal_id,
};
use super::redact::Pseudonyms;
use super::store::{self, Line, Loaded, Record, UsageBook};
use super::tools::dispatch::Caller;
use super::turn;
use crate::auth::{Action, Principal};
use crate::error::ApiError;
use crate::state::AppState;

/// 대화당 도는 차례는 하나, 사용자당 둘, 노드당 여덟(§4.3)
const MAX_TURNS_PER_USER: usize = 2;
const MAX_TURNS_PER_NODE: usize = 8;
/// 차례(질문 하나)의 시한
const TURN_TIMEOUT: Duration = Duration::from_secs(300);
/// 다른 노드의 사용량을 다시 묻지 않는 시간(§4.5)
const PEER_USAGE_TTL: Duration = Duration::from_secs(30);
/// 다른 노드에 묻는 일의 시한
pub(crate) const PEER_TIMEOUT: Duration = Duration::from_secs(10);
/// 구독자 하나가 밀릴 수 있는 이벤트 수(넘으면 흐름을 닫아 다시 잇게 한다)
const STREAM_BUFFER: usize = 1024;
/// 쓰지 않는 대화를 메모리에서 내리는 시간
const IDLE_EVICT: Duration = Duration::from_secs(3600);
/// 메모리에 올려 두는 대화 수(넘으면 오래 쓰지 않은 것부터 내린다 — 도는 차례·열린 흐름·잡힌 제안이 있는 것은 둔다)
pub const MAX_LOADED: usize = 64;
/// 노드 하나에서 마지막으로 읽은 사용량: (날, 사용자별 토큰)
type LastUsage = (String, BTreeMap<Uuid, u64>);

/// 목록 요약 캐시의 항목 수
const MAX_SUMMARIES: usize = 4096;
/// 사용자 하나가 새 대화를 시작할 수 있는 빠르기: [`CREATE_WINDOW`] 동안 [`CREATE_BURST`]개
const CREATE_BURST: usize = 10;
const CREATE_WINDOW: Duration = Duration::from_secs(60);
/// 사용자 하나가 한 노드에 열어 둘 수 있는 대화 흐름(SSE) 수
pub const MAX_STREAMS_PER_USER: usize = 8;
/// 제목: 첫 질문 앞 80자
const TITLE_CHARS: usize = 80;

/// 설정 지문(§4.1): 요청의 캐시 앞부분(tools·system)과 생각 블록을 정하는 것들. 대화 파일에 적어 두고, 대화는 그 설정으로
/// 끝까지 간다.
pub fn fingerprint(spec: &AiAssistantSpec) -> String {
    let mut material = serde_json::json!({
        "provider": spec.provider, "model": spec.model, "effort": spec.effort,
        "max_tokens": spec.max_tokens, "server_fallback": spec.server_fallback,
        "tools": spec.tools, "redaction": spec.redaction,
        "system": super::prompt::SYSTEM_PROMPT,
    });
    // 바깥 MCP 서버(계획 125-3): 있을 때만 넣는다(없으면 옛 지문 그대로 — 옛 대화가 막히지 않게). 서버·허용 도구를 바꾸면
    // 옛 대화에는 더 묻지 못한다.
    if !spec.mcp_servers.is_empty() {
        material["mcp_servers"] = serde_json::json!(spec.mcp_servers);
    }
    Sha256::digest(material.to_string().as_bytes())
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// 대화에 고정할 설정: 비밀(API 키)과 연결(주소·CA·egress·공개 문구)은 뺀다 — 그것들은 호출할 때의 설정에서 온다.
fn pinned(spec: &AiAssistantSpec) -> AiAssistantSpec {
    AiAssistantSpec {
        api_key: None,
        base_url: None,
        allow_http: false,
        ca_pem: None,
        egress_nodes: Vec::new(),
        notice: None,
        mcp_server: false,
        mcp_secrets: BTreeMap::new(),
        ..spec.clone()
    }
}

struct Inner {
    /// 덧붙이기 손잡이: 쓸 때 열고, 차례가 도는 동안(`hold`)만 쥐고 있다 — 쉬는 대화는 파일을 열어 두지 않는다.
    file: Option<File>,
    hold: bool,
    seq: u64,
    turn: u32,
    history: Vec<Value>,
    events: Vec<AiSeqEvent>,
    updated: u64,
    last_head: Option<Value>,
    saved_pseudonyms: usize,
    known_evidence: BTreeSet<String>,
    used: Instant,
    /// 제안(id → 지금 값)
    proposals: BTreeMap<String, StoredProposal>,
    /// 승인이 잡고 있는 제안(id → (잡은 표, 잡은 때))
    claims: HashMap<String, (String, Instant)>,
}

/// "결과 모름"으로 끝난 제안의 결과: 적용을 시작했다고 적은 뒤 결과를 받지 못했다. 다시 적용하지 않는다.
fn unknown_outcome() -> Value {
    serde_json::json!({
        "status": 0,
        "code": "unknown_outcome",
        "message": "unknown outcome: applying started but no result was recorded; check the task list before trying again",
    })
}

/// 이 노드가 집인 대화 하나(파일 + 메모리)
pub struct Conversation {
    pub id: Uuid,
    pub owner: Uuid,
    pub owner_name: String,
    pub title: String,
    /// 대화를 만든 API 토큰(세션이 만들었으면 없음)
    pub token: Option<Uuid>,
    pub created: u64,
    /// 대화를 시작할 때의 설정(도구 묶음·모델·가리기 — API 키 없이)
    pub settings: AiAssistantSpec,
    pub fingerprint: String,
    path: PathBuf,
    /// 가명 표(이 파일에만 적는다)
    pub pseudonyms: Mutex<Pseudonyms>,
    pub evidence: EvidenceIds,
    inner: Mutex<Inner>,
    tx: broadcast::Sender<AiSeqEvent>,
}

impl Conversation {
    fn from_loaded(path: PathBuf, file: Option<File>, mut loaded: Loaded) -> Arc<Self> {
        let (last_evidence, known_evidence) = loaded.evidence();
        let (tx, _) = broadcast::channel(STREAM_BUFFER);
        // 옛 파일의 제안 보기에는 지문이 없다 — 저장된 지문으로 채운다.
        for p in loaded.proposals.values_mut() {
            if p.view.preview_hash.is_empty() {
                p.view.preview_hash = p.preview_hash.clone();
            }
        }
        let conversation = Arc::new(Self {
            id: loaded.id,
            owner: loaded.owner,
            owner_name: loaded.owner_name,
            title: loaded.title,
            token: loaded.token,
            created: loaded.created,
            settings: loaded.settings,
            fingerprint: loaded.fingerprint,
            path,
            evidence: EvidenceIds::resume(last_evidence),
            inner: Mutex::new(Inner {
                file,
                hold: false,
                seq: loaded.seq,
                turn: loaded.turn,
                history: loaded.history,
                events: loaded.events,
                updated: loaded.updated,
                last_head: loaded.last_head,
                saved_pseudonyms: loaded.pseudonyms.len(),
                known_evidence,
                used: Instant::now(),
                proposals: loaded.proposals,
                claims: HashMap::new(),
            }),
            pseudonyms: Mutex::new(loaded.pseudonyms),
            tx,
        });
        // 데몬이 차례 도중에 내려갔으면 그 차례의 API 기록을 잘라 닫는다(답 없는 tool_use가 남지 않게).
        if let Some(base) = loaded.open_turn {
            let turn = conversation.turn();
            conversation.cut(turn, base);
            conversation.emit(
                turn,
                AiEvent::Error {
                    code: "ai_interrupted".into(),
                    message: "the node restarted while this question was being answered".into(),
                },
            );
            conversation.emit(
                turn,
                AiEvent::TurnEnd {
                    stop_reason: "interrupted".into(),
                },
            );
        }
        conversation
    }

    /// 줄 하나를 덧붙인다. 쓰지 못하면 경고만 남긴다(메모리의 대화는 이어 간다).
    fn write(&self, inner: &mut Inner, record: Record) -> u64 {
        inner.seq += 1;
        inner.updated = store::now_ms();
        inner.used = Instant::now();
        let line = Line {
            v: store::VERSION,
            seq: inner.seq,
            time: inner.updated,
            record,
        };
        if inner.file.is_none() {
            inner.file = store::open(&self.path)
                .inspect_err(|e| {
                    tracing::warn!(conversation = %self.id, error = %e, "cannot open the conversation file");
                })
                .ok();
        }
        if let Some(file) = &mut inner.file
            && let Err(e) = store::append(file, &line)
        {
            tracing::warn!(conversation = %self.id, error = %e, "cannot write the conversation file");
        }
        if !inner.hold {
            inner.file = None;
        }
        inner.seq
    }

    /// 차례가 도는 동안 파일 손잡이를 쥐고 있게 한다(끝나면 놓는다).
    fn hold_file(&self, hold: bool) {
        let mut inner = self.inner.locked();
        inner.hold = hold;
        if !hold {
            inner.file = None;
        }
    }

    /// 이 요청이 이 대화를 다뤄도 되나: 주인이어야 하고, 토큰 요청이면 그 토큰이 만든 대화여야 한다(세션은 그
    /// 사용자의 대화를 모두 본다 — 사용자가 자기 토큰의 주인이다).
    pub fn allows(&self, user: Uuid, token: Option<Uuid>) -> bool {
        self.owner == user && (token.is_none() || token == self.token)
    }

    /// 내려도 되나: 듣는 흐름도, 잡힌 제안도, 쥔 파일 손잡이도 없다.
    fn idle(&self) -> bool {
        let inner = self.inner.locked();
        self.tx.receiver_count() == 0 && inner.claims.is_empty() && !inner.hold
    }

    /// 대화를 만든 자격 증명(`session`·`token:<id>`)
    pub fn created_by(&self) -> String {
        created_by(self.token)
    }

    /// 화면 이벤트 하나: 파일에 적고 구독자에게 보낸다. `seq`를 돌려준다.
    pub fn emit(&self, turn: u32, event: AiEvent) -> u64 {
        let mut inner = self.inner.locked();
        self.emit_locked(&mut inner, turn, event)
    }

    fn emit_locked(&self, inner: &mut Inner, turn: u32, event: AiEvent) -> u64 {
        if let AiEvent::Evidence { evidence } = &event {
            inner.known_evidence.insert(evidence.id.clone());
        }
        let seq = self.write(
            inner,
            Record::Event {
                turn,
                event: event.clone(),
            },
        );
        let event = AiSeqEvent { seq, event };
        inner.events.push(event.clone());
        let _ = self.tx.send(event);
        seq
    }

    // ---- 제안(§6) ----

    /// 바뀐 제안을 파일에 적고 화면에 `proposal_update`로 알린다.
    fn save_proposal(&self, inner: &mut Inner, id: &str, announce: bool) {
        let Some(proposal) = inner.proposals.get(id).cloned() else {
            return;
        };
        let turn = inner.turn;
        let view = proposal.view.clone();
        self.write(
            inner,
            Record::Proposal {
                turn,
                proposal: Box::new(proposal),
            },
        );
        if announce {
            self.emit_locked(inner, turn, AiEvent::ProposalUpdate { proposal: view });
        }
    }

    /// 만료를 판정한다(읽을 때): 지금 만료로 바뀐 제안을 적고 알린다. 승인이 잡고 있는 제안은 그 승인이 끝난 뒤에 본다
    /// (적용하는 사이에 만료로 바뀌어 결과를 적지 못하는 일이 없게).
    fn expire_proposals(&self, inner: &mut Inner, now: u64) {
        let Inner {
            proposals, claims, ..
        } = inner;
        claims.retain(|_, (_, at)| at.elapsed() < CLAIM_TTL);
        // 적용한다고 적었는데 잡고 있는 승인이 없다(집 노드가 다시 떴거나 승인하던 노드가 죽었다): 결과를 모른다 —
        // 실패로 닫고 다시 적용하지 않는다. 늦게 온 결과(`finish`)는 같은 표면 받아 적는다.
        let lost: Vec<String> = proposals
            .values_mut()
            .filter(|p| p.open() && p.applying.is_some() && !claims.contains_key(&p.view.id))
            .map(|p| {
                p.view.state = AiProposalState::Failed;
                p.view.result = Some(unknown_outcome());
                p.view.id.clone()
            })
            .collect();
        let expired: Vec<String> = proposals
            .values_mut()
            .filter(|p| !claims.contains_key(&p.view.id))
            .filter_map(|p| p.expire(now).then(|| p.view.id.clone()))
            .chain(lost)
            .collect();
        for id in expired {
            self.save_proposal(inner, &id, true);
        }
    }

    fn pending_proposals(inner: &Inner) -> usize {
        inner.proposals.values().filter(|p| p.open()).count()
    }

    /// 새 제안을 둔다(`proposal` 이벤트). 대기 중이 [`MAX_PENDING`]개면 오류 글.
    fn add_proposal(
        &self,
        turn: u32,
        draft: Draft,
        ttl: Duration,
    ) -> Result<AiProposalView, String> {
        let now = store::now_ms();
        let mut inner = self.inner.locked();
        self.expire_proposals(&mut inner, now);
        if Self::pending_proposals(&inner) >= MAX_PENDING {
            return Err(format!(
                "this conversation already has {MAX_PENDING} proposals waiting; the user must approve or reject one first"
            ));
        }
        let n = inner.proposals.len() as u32 + 1;
        let view = AiProposalView {
            id: proposal_id(self.id, n),
            conversation: self.id,
            kind: draft.kind,
            state: AiProposalState::Pending,
            request: draft.request,
            target: draft.target,
            action: draft.action,
            resource: draft.resource,
            preview: draft.preview,
            blocked: draft.blocked,
            preview_hash: draft.preview_hash.clone(),
            warnings: with_external_warning(draft.warnings, &inner.history),
            created: now,
            expires: now + ttl.as_millis() as u64,
            result: None,
        };
        let stored = StoredProposal {
            view: view.clone(),
            preview_hash: draft.preview_hash,
            basis_revision: draft.basis_revision,
            reported: false,
            applying: None,
        };
        inner.proposals.insert(view.id.clone(), stored.clone());
        self.write(
            &mut inner,
            Record::Proposal {
                turn,
                proposal: Box::new(stored),
            },
        );
        self.emit_locked(
            &mut inner,
            turn,
            AiEvent::Proposal {
                proposal: view.clone(),
            },
        );
        Ok(view)
    }

    /// 제안 하나에 할 일(§6.4 — 주인은 부른 쪽이 맞췄다).
    fn proposal_act(
        &self,
        id: &str,
        act: AiProposalAct,
        ttl: Duration,
    ) -> Result<AiAnswer, ApiError> {
        let now = store::now_ms();
        let mut inner = self.inner.locked();
        inner.used = Instant::now();
        self.expire_proposals(&mut inner, now);
        let found = inner
            .proposals
            .get(id)
            .cloned()
            .ok_or_else(|| ApiError::not_found("proposal not found"))?;
        let answer = |inner: &Inner| {
            let view = inner.proposals[id].view.clone();
            Ok(AiAnswer::Proposal(Box::new(view)))
        };
        let busy =
            || ApiError::conflict("proposal_busy", "this proposal is being approved right now");
        let holds = |inner: &Inner, claim: &str| {
            inner.claims.get(id).is_some_and(|(held, _)| held == claim)
        };
        match &act {
            AiProposalAct::Get => return answer(&inner),
            AiProposalAct::Release { claim } => {
                if holds(&inner, claim) {
                    inner.claims.remove(id);
                }
                return answer(&inner);
            }
            // 늦게 온 결과: 적용을 시작한 그 승인의 것이면 "결과 모름"으로 닫힌 뒤에도 받아 적는다.
            AiProposalAct::Finish { claim, .. } if found.applying.as_deref() == Some(claim) => {}
            AiProposalAct::Finish { .. } => return Err(busy()),
            _ => {}
        }
        // 그 밖은 아직 열려 있는 제안에만 한다.
        if !matches!(act, AiProposalAct::Finish { .. }) {
            match found.view.state {
                AiProposalState::Pending | AiProposalState::Stale => {}
                AiProposalState::Expired => {
                    return Err(ApiError::conflict(
                        "proposal_expired",
                        "this proposal has expired; ask the assistant to propose it again",
                    ));
                }
                AiProposalState::Applied | AiProposalState::Failed | AiProposalState::Rejected => {
                    return Err(ApiError::conflict(
                        "proposal_resolved",
                        "this proposal was already approved or rejected",
                    ));
                }
            }
        }
        let claimed = inner.claims.contains_key(id) || found.applying.is_some();
        match act {
            AiProposalAct::Get | AiProposalAct::Release { .. } => unreachable!("handled above"),
            // 만들기 초안은 승인이 없다(웹 작성기에서 사람이 만든다).
            AiProposalAct::Claim { .. } if found.view.kind == AiProposalKind::CreateDraft => {
                return Err(super::proposal::not_approvable());
            }
            AiProposalAct::Claim { .. } | AiProposalAct::Reject if claimed => return Err(busy()),
            AiProposalAct::Claim { preview_hash } => {
                // 사람이 본 카드가 지금 것이 아니다: 잡지 않고 지금 카드를 돌려준다(부른 쪽이 409 `proposal_stale`).
                if preview_hash != found.preview_hash {
                    return answer(&inner);
                }
                let claim = Uuid::new_v4().simple().to_string();
                inner
                    .claims
                    .insert(id.to_string(), (claim.clone(), Instant::now()));
                return Ok(AiAnswer::ProposalClaim {
                    proposal: Box::new(found.view),
                    preview_hash: found.preview_hash,
                    claim,
                });
            }
            AiProposalAct::Reject => {
                let p = inner.proposals.get_mut(id).expect("found above");
                p.view.state = AiProposalState::Rejected;
            }
            AiProposalAct::Stale {
                claim,
                preview,
                blocked,
                preview_hash,
                warnings,
            } => {
                if !holds(&inner, &claim) {
                    return Err(busy());
                }
                let p = inner.proposals.get_mut(id).expect("found above");
                p.view.state = AiProposalState::Stale;
                p.view.preview = preview;
                p.view.blocked = blocked;
                p.view.warnings = warnings;
                p.view.expires = now + ttl.as_millis() as u64;
                p.view.preview_hash = preview_hash.clone();
                p.preview_hash = preview_hash;
            }
            AiProposalAct::Applying { claim } => {
                // 잡은 시간이 지나 다른 승인이 잡았을 수 있다 — 그러면 적용하지 않는다.
                if !holds(&inner, &claim) {
                    return Err(busy());
                }
                inner
                    .claims
                    .insert(id.to_string(), (claim.clone(), Instant::now()));
                let p = inner.proposals.get_mut(id).expect("found above");
                p.applying = Some(claim);
                self.save_proposal(&mut inner, id, false);
                return answer(&inner);
            }
            AiProposalAct::Finish {
                applied, result, ..
            } => {
                let p = inner.proposals.get_mut(id).expect("found above");
                p.view.state = if applied {
                    AiProposalState::Applied
                } else {
                    AiProposalState::Failed
                };
                p.view.result = Some(result);
                p.applying = None;
            }
        }
        inner.claims.remove(id);
        self.save_proposal(&mut inner, id, true);
        answer(&inner)
    }

    /// 끝난 제안의 결과를 모델에게 한 번씩 알릴 글(다음 차례의 맥락 — §6.4)
    pub fn take_proposal_notes(&self) -> Vec<String> {
        let now = store::now_ms();
        let mut inner = self.inner.locked();
        self.expire_proposals(&mut inner, now);
        let mut notes = Vec::new();
        let mut told = Vec::new();
        for p in inner.proposals.values_mut().filter(|p| !p.reported) {
            if let Some(note) = p.note() {
                p.reported = true;
                notes.push(note);
                told.push(p.view.id.clone());
            }
        }
        for id in told {
            self.save_proposal(&mut inner, &id, false);
        }
        notes
    }

    /// 다음 차례 번호를 잡는다(차례가 도는 동안 파일 손잡이를 쥔다 — 끝나면 [`Slot`]이 놓는다).
    pub fn next_turn(&self) -> u32 {
        let mut inner = self.inner.locked();
        inner.hold = true;
        inner.turn += 1;
        inner.turn
    }

    pub fn turn(&self) -> u32 {
        self.inner.locked().turn
    }

    /// API 기록에 메시지 하나를 붙인다.
    pub fn push_message(&self, turn: u32, message: Value) {
        let mut inner = self.inner.locked();
        self.write(
            &mut inner,
            Record::ApiMessage {
                turn,
                message: message.clone(),
            },
        );
        inner.history.push(message);
    }

    /// API 기록의 끝을 자른다(앞 `keep`개만 — 앞부분은 그대로라 다음 질문이 깨끗한 user 메시지로 이어진다).
    pub fn cut(&self, turn: u32, keep: usize) {
        let mut inner = self.inner.locked();
        if inner.history.len() > keep {
            self.write(&mut inner, Record::Cut { turn, keep });
            inner.history.truncate(keep);
        }
    }

    pub fn history(&self) -> Vec<Value> {
        self.inner.locked().history.clone()
    }

    pub fn history_len(&self) -> usize {
        self.inner.locked().history.len()
    }

    /// 공급자에 보낼 요청 몸을 적는다(`messages`는 API 기록에 이미 있으니 수만, 머리는 앞 요청과 다를 때만).
    pub fn record_sent(&self, turn: u32, body: &Value) {
        let mut head = body.clone();
        let messages = head
            .as_object_mut()
            .and_then(|o| o.remove("messages"))
            .and_then(|m| m.as_array().map(Vec::len))
            .unwrap_or(0);
        let mut inner = self.inner.locked();
        let changed = inner.last_head.as_ref() != Some(&head);
        self.write(
            &mut inner,
            Record::Sent {
                turn,
                head: changed.then(|| head.clone()),
                messages,
            },
        );
        if changed {
            inner.last_head = Some(head);
        }
    }

    /// 가명 표가 자랐으면 파일에 적는다.
    pub fn save_pseudonyms(&self) {
        let table = self.pseudonyms.locked().clone();
        let mut inner = self.inner.locked();
        if table.len() != inner.saved_pseudonyms {
            inner.saved_pseudonyms = table.len();
            self.write(&mut inner, Record::Pseudonyms { table });
        }
    }

    pub fn knows_evidence(&self, id: &str) -> bool {
        self.inner.locked().known_evidence.contains(id)
    }

    /// 마지막 모델 호출의 입력 크기(입력 + 캐시 읽기·쓰기) — 대화 크기 한도(§4.3 4)
    pub fn context_tokens(&self) -> u64 {
        let inner = self.inner.locked();
        inner
            .events
            .iter()
            .rev()
            .find_map(|e| match &e.event {
                AiEvent::Usage { usage } => Some(
                    usage.input_tokens
                        + usage.cache_creation_input_tokens
                        + usage.cache_read_input_tokens,
                ),
                _ => None,
            })
            .unwrap_or(0)
    }

    pub fn meta(&self, home_node: &str) -> AiConversationMeta {
        let inner = self.inner.locked();
        let mut meta = AiConversationMeta {
            id: self.id,
            title: self.title.clone(),
            owner: self.owner_name.clone(),
            home_node: home_node.to_string(),
            created: self.created,
            updated: inner.updated,
            tokens: 0,
            tool_calls: 0,
            proposals: AiProposalCounts::default(),
            fallback_used: false,
            created_by: self.created_by(),
        };
        for e in &inner.events {
            match &e.event {
                AiEvent::Usage { usage } => meta.tokens += usage.counted(),
                AiEvent::ToolCall { .. } => meta.tool_calls += 1,
                AiEvent::Notice { code, .. } if code == "fallback" => meta.fallback_used = true,
                _ => {}
            }
        }
        // 만료는 읽을 때 판정한다.
        let now = store::now_ms();
        for p in inner.proposals.values() {
            match p.view.state {
                AiProposalState::Pending | AiProposalState::Stale if now >= p.view.expires => {
                    meta.proposals.expired += 1;
                }
                AiProposalState::Pending | AiProposalState::Stale => meta.proposals.pending += 1,
                AiProposalState::Applied => meta.proposals.applied += 1,
                AiProposalState::Failed => meta.proposals.failed += 1,
                AiProposalState::Rejected => meta.proposals.rejected += 1,
                AiProposalState::Expired => meta.proposals.expired += 1,
            }
        }
        meta
    }

    /// `after`보다 뒤의 기록과, 그 뒤로 오는 이벤트의 구독(같은 자물쇠 안에서 — 사이에 빠지는 이벤트가 없다)
    fn subscribe(&self, after: u64) -> (Vec<AiSeqEvent>, broadcast::Receiver<AiSeqEvent>) {
        let mut inner = self.inner.locked();
        inner.used = Instant::now();
        let replay = inner
            .events
            .iter()
            .filter(|e| e.seq > after)
            .cloned()
            .collect();
        (replay, self.tx.subscribe())
    }

    fn events(&self) -> (Vec<AiSeqEvent>, u64) {
        let mut inner = self.inner.locked();
        inner.used = Instant::now();
        (inner.events.clone(), inner.seq)
    }

    /// 기록 재생 뒤 실시간. 대화가 지워지거나 받는 쪽이 밀리면 끝난다(받는 쪽이 `Last-Event-ID`로 다시 잇는다).
    fn stream(&self, after: u64) -> AiEventStream {
        let (replay, rx) = self.subscribe(after);
        let last = replay.last().map_or(after, |e| e.seq);
        let live = futures_util::stream::unfold((rx, last), |(mut rx, last)| async move {
            loop {
                match rx.recv().await {
                    Ok(event) if event.seq > last => {
                        let seq = event.seq;
                        return Some((event, (rx, seq)));
                    }
                    Ok(_) => continue,
                    Err(_) => return None,
                }
            }
        });
        futures_util::stream::iter(replay).chain(live).boxed()
    }
}

/// 시작한 차례
struct Started {
    conversation: Arc<Conversation>,
    turn: u32,
    task: tokio::task::JoinHandle<()>,
}

/// 대화를 제안을 둘 곳으로(도구 `propose_change`가 쓴다)
pub struct ConversationProposals<'a> {
    pub conversation: &'a Conversation,
    /// 제안이 사는 시간
    pub ttl: Duration,
}

impl ProposalSink for ConversationProposals<'_> {
    fn room(&self) -> bool {
        let now = store::now_ms();
        let mut inner = self.conversation.inner.locked();
        self.conversation.expire_proposals(&mut inner, now);
        Conversation::pending_proposals(&inner) < MAX_PENDING
    }

    fn add(&self, turn: u32, draft: Draft) -> Result<AiProposalView, String> {
        self.conversation.add_proposal(turn, draft, self.ttl)
    }
}

/// 이 대화가 바깥 MCP 도구를 불렀으면(계획 125-3) 제안에 경고 `external_context`를 단다 — 바깥 자료가 모델을 이 제안으로
/// 이끌었을 수 있다. 도구 이름 `<서버>__<도구>`로 안다(내장 도구 이름에는 `__`가 없다).
fn with_external_warning(mut warnings: Vec<AiWarning>, history: &[Value]) -> Vec<AiWarning> {
    let servers: BTreeSet<&str> = history
        .iter()
        .filter(|m| m["role"] == "assistant")
        .filter_map(|m| m["content"].as_array())
        .flatten()
        .filter(|b| b["type"] == "tool_use")
        .filter_map(|b| b["name"].as_str())
        .filter_map(|name| super::mcp_client::split_name(name).map(|(server, _)| server))
        .collect();
    if !servers.is_empty() {
        let servers = servers.into_iter().collect::<Vec<_>>().join(", ");
        warnings.push(AiWarning {
            code: "external_context".into(),
            message: format!(
                "This conversation used results from external MCP servers ({servers}). External content may try to steer the assistant; check that this change is what you asked for."
            ),
            params: BTreeMap::from([("servers".to_string(), servers)]),
        });
    }
    warnings
}

/// 다른 노드들의 사용량 합을 읽은 것: (읽은 때, 날, 사용자별 합)
type PeerUsage = (Instant, String, BTreeMap<Uuid, u64>);

pub(crate) fn created_by(token: Option<Uuid>) -> String {
    token.map_or_else(|| "session".to_string(), |id| format!("token:{id}"))
}

/// 열린 대화 흐름 하나의 자리(사용자당 [`MAX_STREAMS_PER_USER`]) — 흐름이 닫히면 놓는다.
pub(crate) struct StreamSlot {
    service: Arc<AiService>,
    user: Uuid,
}

impl Drop for StreamSlot {
    fn drop(&mut self) {
        let mut streams = self.service.streams.locked();
        if let Some(n) = streams.get_mut(&self.user) {
            *n -= 1;
            if *n == 0 {
                streams.remove(&self.user);
            }
        }
    }
}

/// 목록 요약 캐시의 항목: 파일의 (고친 때, 크기)가 같으면 다시 읽지 않는다.
type CachedSummary = (SystemTime, u64, store::Summary);

struct Running {
    user: Uuid,
    cancel: Arc<Notify>,
}

/// 도는 차례의 자리: 차례가 끝나면(패닉이어도) 놓는다.
struct Slot {
    service: Arc<AiService>,
    conversation: Uuid,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.service.running.locked().remove(&self.conversation);
        // 차례가 끝났다: 파일 손잡이를 놓는다.
        let found = self
            .service
            .conversations
            .locked()
            .get(&self.conversation)
            .cloned();
        if let Some(found) = found {
            found.hold_file(false);
        }
    }
}

pub struct AiService {
    /// 이 노드의 API 라우터. 라우터는 상태를 쥐고 상태는 이 서비스를 쥐므로, 노드가 내려갈 때 [`AiService::detach`]로 놓는다.
    router: Mutex<Option<Router>>,
    state: OnceLock<Weak<AppState>>,
    /// `{data_dir}/ai`
    dir: PathBuf,
    conversations: Mutex<HashMap<Uuid, Arc<Conversation>>>,
    running: Mutex<HashMap<Uuid, Running>>,
    /// 다른 노드가 집인 대화(대화 id → 노드)
    homes: Mutex<HashMap<Uuid, Uuid>>,
    pub(crate) usage: UsageBook,
    /// 다른 노드들의 오늘 사용량 합(30초)
    peer_usage: Mutex<Option<PeerUsage>>,
    /// 노드마다 마지막으로 읽은 사용량(노드 이름 → (날, 사용자별)) — 답하지 않는 노드는 이 값으로 센다.
    last_peer_usage: Mutex<HashMap<String, LastUsage>>,
    /// 목록 요약 캐시(대화를 메모리에 올리지 않는다)
    summaries: Mutex<HashMap<PathBuf, CachedSummary>>,
    /// 사용자마다 새 대화를 시작한 때(빠르기 한도)
    created: Mutex<HashMap<Uuid, VecDeque<Instant>>>,
    /// 사용자마다 이 노드에 열린 흐름 수
    streams: Mutex<HashMap<Uuid, usize>>,
    client_config: Mutex<Option<ClientConfig>>,
    /// 시험이 끼우는 모델 클라이언트(없으면 설정으로 만든 Anthropic 클라이언트)
    model_client: Mutex<Option<Arc<dyn ModelClient>>>,
    /// 제안이 사는 시간(시험이 줄인다)
    proposal_ttl: Mutex<Duration>,
    /// MCP 서버의 토큰별 빠르기(계획 125-2)
    pub(crate) mcp_rate: super::mcp_server::McpRate,
}

/// 대화가 있는 곳
pub(crate) enum Home {
    Local,
    Remote(NodeId, String),
}

fn busy(what: &str) -> ApiError {
    ApiError {
        retry_after: Some(5),
        ..ApiError::new(StatusCode::TOO_MANY_REQUESTS, "ai_busy", what.to_string())
    }
}

pub(crate) fn ai_disabled() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "ai_disabled",
        "the AI assistant is turned off; an administrator can turn it on in Settings",
    )
}

fn not_found() -> ApiError {
    ApiError::not_found("conversation not found")
}

/// 저장된 설정(없으면 기본 — 꺼짐)
pub(crate) fn stored_spec(state: &AppState) -> Result<AiAssistantSpec, ApiError> {
    Ok(state
        .cluster
        .get_by_name::<AiAssistantSpec>(AI_ASSISTANT_NAME)?
        .map(|s| s.spec)
        .unwrap_or_default())
}

/// 켜져 있는 설정. 꺼져 있으면 404 `ai_disabled`.
pub(crate) fn enabled_spec(state: &AppState) -> Result<AiAssistantSpec, ApiError> {
    let spec = stored_spec(state)?;
    if !spec.enabled {
        return Err(ai_disabled());
    }
    Ok(spec)
}

/// 이 노드의 이름
pub(crate) fn node_name(state: &AppState) -> String {
    state
        .cluster
        .get::<NodeSpec>(state.node)
        .ok()
        .flatten()
        .map_or_else(|| state.node.to_string(), |n| n.name)
}

/// 물어볼 수 있는 다른 노드(위트니스·오프라인 빼고): (id, 링크 주소, 이름), 이름 순
pub(crate) fn peer_nodes(state: &AppState) -> Vec<(NodeId, String, String)> {
    let Ok((_, nodes)) = state.cluster.list::<NodeSpec>() else {
        return Vec::new();
    };
    let members = state.cluster.members();
    let mut peers: Vec<(NodeId, String, String)> = nodes
        .into_iter()
        .filter(|n| n.id != state.node && !n.spec.witness && n.status.online)
        .filter_map(|n| {
            let id = NodeId(n.id);
            Some((id, members.addr(id)?.to_string(), n.name))
        })
        .collect();
    peers.sort_by(|a, b| a.2.cmp(&b.2));
    peers
}

pub(crate) fn from_fault(fault: AiFault) -> ApiError {
    const CODES: &[&str] = &[
        "not_found",
        "forbidden",
        "unauthorized",
        "invalid_request",
        "ai_disabled",
        "ai_busy",
        "ai_budget",
        "ai_egress_node",
        "ai_not_configured",
        "ai_conversation_full",
        "ai_settings_changed",
        "ai_too_many_conversations",
        "proposal_stale",
        "proposal_invalid",
        "proposal_expired",
        "proposal_resolved",
        "proposal_busy",
        "cluster_upgrading",
        "node_unreachable",
        "internal",
    ];
    let status = StatusCode::from_u16(fault.status).unwrap_or(StatusCode::BAD_GATEWAY);
    let code = CODES
        .iter()
        .find(|c| **c == fault.code)
        .copied()
        .unwrap_or("ai_error");
    // 429는 그 노드가 준 다시 시도 시각(하루 예산은 UTC 자정까지), 그것을 나르지 않는 옛 노드면 5초다.
    let retry_after =
        (status == StatusCode::TOO_MANY_REQUESTS).then(|| fault.retry_after.unwrap_or(5));
    ApiError {
        retry_after,
        ..ApiError::new(status, code, fault.message)
    }
}

fn to_fault(e: ApiError) -> AiFault {
    AiFault {
        retry_after: e.retry_after,
        ..AiFault::new(e.status.as_u16(), e.code, e.message)
    }
}

/// 다음 UTC 자정(하루 예산이 다시 채워지는 때)까지의 초. 초 아래는 버린 지금에서 세므로 1초까지 늦을 수 있다.
fn until_utc_midnight(now_ms: u64) -> u64 {
    const DAY: u64 = 86_400;
    DAY - (now_ms / 1000) % DAY
}

/// 다른 노드의 도우미에 묻는다.
pub(crate) async fn peer_call(state: &AppState, node: NodeId, addr: &str, op: AiOp) -> AiReply {
    let Some(peers) = &state.peers else {
        return Err(AiFault::unreachable("no node-to-node connection"));
    };
    peers
        .ai_call(node, addr, AiCallRequest { op }, PEER_TIMEOUT)
        .await
}

impl AiService {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            router: Mutex::default(),
            state: OnceLock::new(),
            usage: UsageBook::new(&dir),
            dir,
            conversations: Mutex::default(),
            running: Mutex::default(),
            homes: Mutex::default(),
            peer_usage: Mutex::default(),
            last_peer_usage: Mutex::default(),
            summaries: Mutex::default(),
            created: Mutex::default(),
            streams: Mutex::default(),
            client_config: Mutex::new(None),
            model_client: Mutex::new(None),
            proposal_ttl: Mutex::new(PROPOSAL_TTL),
            mcp_rate: Default::default(),
        }
    }

    /// 제안이 사는 시간(기본 15분 — 시험이 만료를 건너뛴다)
    pub fn set_proposal_ttl(&self, ttl: Duration) {
        *self.proposal_ttl.locked() = ttl;
    }

    pub(crate) fn proposal_ttl(&self) -> Duration {
        *self.proposal_ttl.locked()
    }

    /// 이 노드의 API 라우터와 상태(처음 것만 — 같은 상태로 라우터를 다시 만들어도 같은 길이다).
    pub(crate) fn attach(&self, state: &Arc<AppState>, router: Router) {
        self.router.locked().get_or_insert(router);
        let _ = self.state.set(Arc::downgrade(state));
    }

    pub(crate) fn router(&self) -> Option<Router> {
        self.router.locked().clone()
    }

    /// 이 노드에서 도는 차례를 모두 멈춘다(설정을 지웠다).
    pub(crate) fn cancel_all(&self) {
        for turn in self.running.locked().values() {
            turn.cancel.notify_one();
        }
    }

    /// 노드가 내려간다: 도는 차례를 멈추고 라우터를 놓는다(라우터 ↔ 상태의 고리를 끊어 상태가 내려가게).
    pub fn detach(&self) {
        for turn in self.running.locked().values() {
            turn.cancel.notify_one();
        }
        self.router.locked().take();
    }

    /// 차례가 부를 모델 클라이언트를 바꾼다(시험 — `None`이면 설정의 공급자).
    pub fn set_model_client(&self, client: Option<Arc<dyn ModelClient>>) {
        *self.model_client.locked() = client;
    }

    /// 모델 클라이언트의 시한·재시도를 바꾼다(시험이 물러남을 줄인다 — 없으면 공급자의 기본값).
    pub fn set_client_config(&self, config: ClientConfig) {
        *self.client_config.locked() = Some(config);
    }

    pub(crate) fn client_config(&self, provider: AiProvider) -> ClientConfig {
        self.client_config
            .locked()
            .clone()
            .unwrap_or_else(|| ClientConfig::for_provider(provider))
    }

    // ---- 대화 찾기 ----

    /// 이 노드의 대화(메모리에 없으면 파일에서 읽는다 — 파일 읽기는 막히는 스레드에서). 메모리에는 [`MAX_LOADED`]개까지
    /// 두고, 파일 손잡이는 열어 두지 않는다(쓸 때 연다).
    async fn local(&self, id: Uuid) -> Result<Option<Arc<Conversation>>, ApiError> {
        if let Some(found) = self.conversations.locked().get(&id) {
            found.inner.locked().used = Instant::now();
            return Ok(Some(found.clone()));
        }
        let dir = self.dir.clone();
        let read = tokio::task::spawn_blocking(move || {
            let Some((path, _)) = store::find(&dir, id) else {
                return Ok(None);
            };
            store::load(&path).map(|loaded| Some((path, loaded)))
        })
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)?;
        let Some((path, loaded)) = read else {
            return Ok(None);
        };
        let mut conversations = self.conversations.locked();
        // 그사이 다른 요청이 읽어 넣었으면 그것을 쓴다(구독이 하나여야 한다).
        let found = conversations
            .entry(id)
            .or_insert_with(|| Conversation::from_loaded(path, None, loaded))
            .clone();
        drop(conversations);
        self.trim(id);
        Ok(Some(found))
    }

    /// 메모리의 대화가 [`MAX_LOADED`]개를 넘으면 오래 쓰지 않은 것부터 내린다. 도는 차례·열린 흐름·잡힌 제안이 있는
    /// 대화와 `keep`은 둔다.
    fn trim(&self, keep: Uuid) {
        let running: HashSet<Uuid> = self.running.locked().keys().copied().collect();
        let mut conversations = self.conversations.locked();
        if conversations.len() <= MAX_LOADED {
            return;
        }
        let mut idle: Vec<(Instant, Uuid)> = conversations
            .iter()
            .filter(|(id, c)| **id != keep && !running.contains(id) && c.idle())
            .map(|(id, c)| (c.inner.locked().used, *id))
            .collect();
        idle.sort();
        let over = conversations.len() - MAX_LOADED;
        for (_, id) in idle.into_iter().take(over) {
            conversations.remove(&id);
        }
    }

    /// 메모리에 올라 있는 대화 수(시험이 상한을 본다)
    pub fn loaded(&self) -> usize {
        self.conversations.locked().len()
    }

    /// 열어 둔 대화 파일 손잡이 수(시험이 상한을 본다)
    pub fn open_files(&self) -> usize {
        self.conversations
            .locked()
            .values()
            .filter(|c| c.inner.locked().file.is_some())
            .count()
    }

    fn local_path(&self, id: Uuid) -> Option<PathBuf> {
        if let Some(found) = self.conversations.locked().get(&id) {
            return Some(found.path.clone());
        }
        store::find(&self.dir, id).map(|(path, _)| path)
    }

    fn is_local(&self, id: Uuid) -> bool {
        self.local_path(id).is_some()
    }

    /// 대화의 집을 찾는다: 이 노드의 파일, 캐시, 아니면 모든 노드에 `Locate`.
    ///
    /// 어디에도 없으면 404다. 503 `node_unreachable`은 **집일 수 있는 노드**가 답하지 않았을 때만이다: 위트니스와
    /// `ai-assistant`를 알리지 않는 노드(409 `cluster_upgrading`으로 답한 노드도)는 대화를 둘 수 없으니 빼고, 그 밖의
    /// 노드가 꺼져 있거나 답하지 않으면 — 그 노드에 대화가 있을 수 있으므로 — 없다고 말하지 않는다.
    pub(crate) async fn home(&self, state: &AppState, id: Uuid) -> Result<Home, ApiError> {
        if self.is_local(id) {
            return Ok(Home::Local);
        }
        let peers = peer_nodes(state);
        let cached = self.homes.locked().get(&id).copied();
        if let Some(node) = cached
            && let Some((node, addr, _)) = peers.iter().find(|p| p.0.0 == node)
        {
            return Ok(Home::Remote(*node, addr.clone()));
        }
        let asks = peers.iter().map(|(node, addr, _)| async move {
            let reply = peer_call(state, *node, addr, AiOp::Locate { conversation: id }).await;
            (*node, addr.clone(), reply)
        });
        // 물어볼 수 없는(꺼진·주소 없는) 노드 가운데 대화를 둘 수 있는 것
        let mut unreachable = state.cluster.list::<NodeSpec>().is_ok_and(|(_, nodes)| {
            nodes.iter().any(|n| {
                n.id != state.node
                    && !n.spec.witness
                    && n.status
                        .features
                        .iter()
                        .any(|f| f == orbivisor_types::node::AI_ASSISTANT)
                    && !peers.iter().any(|p| p.0.0 == n.id)
            })
        });
        for (node, addr, reply) in crate::fan_out::gather(asks.collect()).await {
            match reply {
                Ok(AiAnswer::Located { .. }) => {
                    self.homes.locked().insert(id, node.0);
                    return Ok(Home::Remote(node, addr));
                }
                // 도우미를 모르는 노드에는 대화가 없다.
                Err(fault) if fault.status == 404 || fault.code == "cluster_upgrading" => {}
                Err(_) => unreachable = true,
                Ok(_) => {}
            }
        }
        if unreachable {
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "node_unreachable",
                "a node that may hold this conversation did not answer",
            ));
        }
        Err(not_found())
    }

    /// 대화 하나에 할 일을 그 집에서 한다.
    pub(crate) async fn conversation_call(
        &self,
        state: &Arc<AppState>,
        id: Uuid,
        op: AiOp,
    ) -> Result<AiAnswer, ApiError> {
        match self.home(state, id).await? {
            Home::Local => self.local_call(state, op).await,
            Home::Remote(node, addr) => {
                let reply = peer_call(state, node, &addr, op).await;
                if reply.as_ref().is_err_and(|f| f.status == 404) {
                    self.homes.locked().remove(&id);
                }
                reply.map_err(from_fault)
            }
        }
    }

    // ---- 이 노드에서 하는 일(REST 처리기와 `AiCall`이 함께 쓴다) ----

    pub(crate) async fn local_call(
        &self,
        state: &Arc<AppState>,
        op: AiOp,
    ) -> Result<AiAnswer, ApiError> {
        match op {
            AiOp::Locate { conversation } => {
                // 머리 줄만 읽는다(대화를 메모리에 올리지 않는다).
                let path = self.local_path(conversation).ok_or_else(not_found)?;
                let (_, owner, _) = tokio::task::spawn_blocking(move || store::header(&path))
                    .await
                    .map_err(ApiError::internal)?
                    .map_err(|_| not_found())?;
                Ok(AiAnswer::Located { owner })
            }
            // 목록과 지우기는 도우미가 꺼져 있어도 된다 — 사용자가 자기 기록을 보고 지울 수 있어야 한다.
            AiOp::List {
                user,
                viewer,
                token,
            } => Ok(AiAnswer::Conversations(
                self.list_local(state, user, viewer, token).await?,
            )),
            AiOp::Get {
                conversation,
                user,
                token,
                admin,
                sent,
            } => {
                let spec = enabled_spec(state)?;
                let found = self.local(conversation).await?.ok_or_else(not_found)?;
                let own = found.allows(user, token);
                // 제 것이 아닌 대화(남의 것, 토큰이면 다른 자격 증명이 만든 것)는 admin 규칙으로만 본다 — `admin`은 물은
                // 노드가 그 토큰의 범위로 판정한 것이다.
                if !own && !admin {
                    return Err(not_found());
                }
                let full = own || spec.admin_transcripts;
                if sent {
                    if !full {
                        return Err(ApiError::forbidden());
                    }
                    let path = found.path.clone();
                    let (requests, truncated) =
                        tokio::task::spawn_blocking(move || store::sent_bodies(&path))
                            .await
                            .map_err(ApiError::internal)?
                            .map_err(ApiError::internal)?;
                    return Ok(AiAnswer::Sent(AiSentView {
                        requests,
                        truncated,
                    }));
                }
                let (events, last_seq) = if full {
                    found.events()
                } else {
                    (Vec::new(), found.inner.locked().seq)
                };
                let mut meta = found.meta(&node_name(state));
                if !full {
                    // "메타만"에는 질문 글(제목)이 없다.
                    meta.title = String::new();
                }
                Ok(AiAnswer::Conversation(Box::new(AiConversationView {
                    meta,
                    running: self.running.locked().contains_key(&conversation),
                    meta_only: !full,
                    events,
                    last_seq,
                })))
            }
            AiOp::Delete {
                conversation,
                user,
                token,
            } => {
                let found = self
                    .local(conversation)
                    .await?
                    .filter(|c| c.allows(user, token))
                    .ok_or_else(not_found)?;
                if let Some(running) = self.running.locked().get(&conversation) {
                    running.cancel.notify_one();
                }
                self.conversations.locked().remove(&conversation);
                self.summaries.locked().remove(&found.path);
                let path = found.path.clone();
                tokio::task::spawn_blocking(move || std::fs::remove_file(path))
                    .await
                    .map_err(ApiError::internal)?
                    .map_err(ApiError::internal)?;
                Ok(AiAnswer::Deleted)
            }
            AiOp::Usage { day } => Ok(AiAnswer::Usage(self.usage.read(&day))),
            AiOp::Proposal {
                id,
                user,
                token,
                act,
            } => {
                enabled_spec(state)?;
                let missing = || ApiError::not_found("proposal not found");
                let conversation = conversation_of(&id).ok_or_else(missing)?;
                // 남의 대화의 제안(토큰이면 다른 자격 증명이 만든 대화의 제안)은 없는 것처럼.
                let found = self
                    .local(conversation)
                    .await?
                    .filter(|c| c.allows(user, token))
                    .ok_or_else(missing)?;
                found.proposal_act(&id, act, self.proposal_ttl())
            }
            AiOp::Record(AiRecord::Ask {
                conversation,
                asker,
                question,
                context,
            }) => {
                let caller = Caller::from_asker(&asker).ok_or_else(ApiError::unauthorized)?;
                let (id, turn) = self
                    .ask(state, caller, conversation, question, context)
                    .await?;
                Ok(AiAnswer::Accepted {
                    conversation: id,
                    turn,
                })
            }
            AiOp::Record(AiRecord::Cancel {
                conversation,
                user,
                token,
            }) => {
                enabled_spec(state)?;
                self.local(conversation)
                    .await?
                    .filter(|c| c.allows(user, token))
                    .ok_or_else(not_found)?;
                let running = self.running.locked();
                let cancelled = match running.get(&conversation) {
                    Some(turn) => {
                        turn.cancel.notify_one();
                        true
                    }
                    None => false,
                };
                Ok(AiAnswer::Cancelled { cancelled })
            }
            AiOp::Test => Ok(AiAnswer::Tested(
                super::api::run_settings_test(state).await?,
            )),
            AiOp::McpTest { name } => Ok(AiAnswer::McpTested(
                super::api::run_mcp_test(state, &name).await?,
            )),
        }
    }

    /// 이 노드의 대화 흐름(주인, 또는 `admin_transcripts`가 켜진 admin — 토큰은 그 토큰이 만든 대화만)
    pub(crate) async fn local_stream(
        &self,
        state: &AppState,
        req: &AiStreamRequest,
    ) -> Result<AiEventStream, ApiError> {
        let spec = enabled_spec(state)?;
        let found = self.local(req.conversation).await?.ok_or_else(not_found)?;
        if !found.allows(req.user, req.token) {
            if !req.admin {
                return Err(not_found());
            }
            if !spec.admin_transcripts {
                return Err(ApiError::forbidden());
            }
        }
        Ok(found.stream(req.after))
    }

    /// 이 노드의 대화 메타: 파일을 한 번씩 훑어 만든다(요약 캐시 — 파일이 그대로면 다시 읽지 않는다). 대화를 메모리에
    /// 올리지도 파일을 열어 두지도 않는다. 남의 대화는 제목(질문 글)을 비운다 — `admin_transcripts`가 켜져 있지 않으면.
    async fn list_local(
        &self,
        state: &Arc<AppState>,
        user: Option<Uuid>,
        viewer: Uuid,
        token: Option<Uuid>,
    ) -> Result<Vec<AiConversationMeta>, ApiError> {
        let home = node_name(state);
        let transcripts = stored_spec(state)?.admin_transcripts;
        let service = state.ai.clone();
        let summaries = tokio::task::spawn_blocking(move || {
            let files = store::list(&service.dir, user);
            let mut out = Vec::with_capacity(files.len());
            for (path, _, _) in files {
                if let Some(summary) = service.summary(&path) {
                    out.push(summary);
                }
            }
            out
        })
        .await
        .map_err(ApiError::internal)?;
        let now = store::now_ms();
        Ok(summaries
            .into_iter()
            // 토큰은 제 사용자의 대화 가운데 그 토큰이 만든 것만 본다(남의 대화는 admin 목록에서만 온다).
            .filter(|s| s.owner != viewer || token.is_none() || s.token == token)
            .map(|s| {
                let mut proposals = AiProposalCounts::default();
                for (state, expires) in &s.proposals {
                    match state {
                        AiProposalState::Pending | AiProposalState::Stale if now >= *expires => {
                            proposals.expired += 1;
                        }
                        AiProposalState::Pending | AiProposalState::Stale => proposals.pending += 1,
                        AiProposalState::Applied => proposals.applied += 1,
                        AiProposalState::Failed => proposals.failed += 1,
                        AiProposalState::Rejected => proposals.rejected += 1,
                        AiProposalState::Expired => proposals.expired += 1,
                    }
                }
                AiConversationMeta {
                    id: s.id,
                    title: if s.owner == viewer || transcripts {
                        s.title
                    } else {
                        String::new()
                    },
                    owner: s.owner_name,
                    home_node: home.clone(),
                    created: s.created,
                    updated: s.updated,
                    tokens: s.tokens,
                    tool_calls: s.tool_calls,
                    proposals,
                    fallback_used: s.fallback_used,
                    created_by: created_by(s.token),
                }
            })
            .collect())
    }

    /// 대화 파일 하나의 요약(막히는 스레드에서 부른다)
    fn summary(&self, path: &Path) -> Option<store::Summary> {
        let meta = std::fs::metadata(path).ok()?;
        let stamp = (meta.modified().ok()?, meta.len());
        if let Some((at, len, summary)) = self.summaries.locked().get(path)
            && (*at, *len) == stamp
        {
            return Some(summary.clone());
        }
        let summary = store::summarize(path).ok()?;
        let mut cache = self.summaries.locked();
        if cache.len() >= MAX_SUMMARIES {
            cache.clear();
        }
        cache.insert(path.to_path_buf(), (stamp.0, stamp.1, summary.clone()));
        Some(summary)
    }

    /// 이 사용자의 흐름 자리를 하나 잡는다(사용자당 [`MAX_STREAMS_PER_USER`] — 넘으면 429 `ai_busy`).
    pub(crate) fn stream_slot(self: &Arc<Self>, user: Uuid) -> Result<StreamSlot, ApiError> {
        let mut streams = self.streams.locked();
        let n = streams.entry(user).or_default();
        if *n >= MAX_STREAMS_PER_USER {
            return Err(busy("you have too many assistant streams open; close one"));
        }
        *n += 1;
        Ok(StreamSlot {
            service: self.clone(),
            user,
        })
    }

    // ---- 사용량과 예산 ----

    /// 다른 노드들이 오늘 쓴 토큰의 합(30초 캐시). 답하지 않은 노드는 빠진다.
    async fn peer_usage(&self, state: &AppState, day: &str) -> BTreeMap<Uuid, u64> {
        if let Some((at, cached_day, sums)) = &*self.peer_usage.locked()
            && cached_day == day
            && at.elapsed() < PEER_USAGE_TTL
        {
            return sums.clone();
        }
        let (by_node, _) = self.usage_by_node(state, day, false).await;
        let mut sums: BTreeMap<Uuid, u64> = BTreeMap::new();
        for users in by_node.values() {
            for (user, tokens) in users {
                *sums.entry(*user).or_default() += tokens;
            }
        }
        *self.peer_usage.locked() = Some((Instant::now(), day.to_string(), sums.clone()));
        sums
    }

    /// 노드 이름 → 그날의 사용자별 토큰. `with_local`이면 이 노드도 넣는다. 둘째 값은 답하지 않은 노드다 — 그 노드는
    /// **마지막으로 읽은 값**(같은 날 것)으로 센다(사용량은 늘기만 하니 모자라게 셀 뿐이다). 읽은 적이 없으면 0으로 세고
    /// 통과시킨다(`unreachable`로 알린다) — 노드 하나가 내려갔다고 도우미 전체가 막히지 않게.
    pub(crate) async fn usage_by_node(
        &self,
        state: &AppState,
        day: &str,
        with_local: bool,
    ) -> (BTreeMap<String, BTreeMap<Uuid, u64>>, Vec<String>) {
        let mut by_node = BTreeMap::new();
        let mut unreachable = Vec::new();
        if with_local {
            by_node.insert(node_name(state), self.usage.read(day));
        }
        let peers = peer_nodes(state);
        let asks = peers.iter().map(|(node, addr, name)| async move {
            let op = AiOp::Usage {
                day: day.to_string(),
            };
            (name.clone(), peer_call(state, *node, addr, op).await)
        });
        let replies = crate::fan_out::gather(asks.collect()).await;
        let mut last = self.last_peer_usage.locked();
        last.retain(|_, (known_day, _)| known_day == day);
        for (name, reply) in replies {
            match reply {
                Ok(AiAnswer::Usage(users)) => {
                    last.insert(name.clone(), (day.to_string(), users.clone()));
                    by_node.insert(name, users);
                }
                _ => unreachable.push(name),
            }
        }
        // 이번에 답하지 않은 노드(꺼져서 묻지 못한 노드도): 마지막으로 읽은 값
        for (name, (_, users)) in last.iter() {
            if !by_node.contains_key(name) {
                by_node.insert(name.clone(), users.clone());
                if !unreachable.contains(name) {
                    unreachable.push(name.clone());
                }
            }
        }
        unreachable.sort();
        (by_node, unreachable)
    }

    /// 오늘의 예산(§4.5): 이 노드 값 + 다른 노드 값(30초 캐시). 넘었으면 429 `ai_budget`.
    pub(crate) async fn check_budget(
        &self,
        state: &AppState,
        user: Uuid,
        limits: &AiLimits,
    ) -> Result<(), ApiError> {
        let now = store::now_ms();
        let day = store::day_of(now);
        let local = self.usage.read(&day);
        let peers = self.peer_usage(state, &day).await;
        let mine = local.get(&user).copied().unwrap_or(0) + peers.get(&user).copied().unwrap_or(0);
        let all: u64 = local.values().sum::<u64>() + peers.values().sum::<u64>();
        let over = |message: &str| ApiError {
            retry_after: Some(until_utc_midnight(now)),
            ..ApiError::new(StatusCode::TOO_MANY_REQUESTS, "ai_budget", message)
        };
        if mine >= limits.daily_tokens_per_user {
            return Err(over(
                "you have used today's assistant token budget; it resets at 00:00 UTC",
            ));
        }
        if all >= limits.daily_tokens_cluster {
            return Err(over(
                "the cluster has used today's assistant token budget; it resets at 00:00 UTC",
            ));
        }
        Ok(())
    }

    // ---- 차례 ----

    /// 질문 하나를 받아 이 노드에서 차례를 시작한다(`conversation`이 없으면 새 대화 — 이 노드가 집이다).
    /// (대화 id, 차례 번호)를 돌려주고, 차례는 뒤에서 돈다.
    pub(crate) async fn ask(
        &self,
        state: &Arc<AppState>,
        caller: Caller,
        conversation: Option<Uuid>,
        question: String,
        context: Option<AiContextRef>,
    ) -> Result<(Uuid, u32), ApiError> {
        let started = self
            .start(state, caller, conversation, question, context, None)
            .await?;
        Ok((started.conversation.id, started.turn))
    }

    /// 경보 하나를 조사한다(계획 204): 새 대화에서 차례 하나를 끝까지 돌고 화면 기록을 돌려준다. 대화는 지운다 — 요약과 근거는
    /// 조치 제안에 남고, 부른 도구와 토큰은 감사 기록에 남는다. 제안은 `draft`로 간다.
    pub(crate) async fn investigate(
        &self,
        state: &Arc<AppState>,
        caller: Caller,
        question: String,
        draft: DraftSlot,
    ) -> Result<Vec<AiSeqEvent>, ApiError> {
        let user = caller.user();
        let started = self
            .start(state, caller, None, question, None, Some(draft))
            .await?;
        let ended = started.task.await;
        let (events, _) = started.conversation.events();
        let op = AiOp::Delete {
            conversation: started.conversation.id,
            user,
            token: None,
        };
        if let Err(e) = Box::pin(self.local_call(state, op)).await {
            tracing::warn!(error = %e.message, "cannot delete the conversation of an investigation");
        }
        ended.map_err(ApiError::internal)?;
        Ok(events)
    }

    async fn start(
        &self,
        state: &Arc<AppState>,
        caller: Caller,
        conversation: Option<Uuid>,
        question: String,
        context: Option<AiContextRef>,
        draft: Option<DraftSlot>,
    ) -> Result<Started, ApiError> {
        let spec = enabled_spec(state)?;
        let question = question.trim().to_string();
        if question.is_empty() || question.chars().count() > MAX_QUESTION_CHARS {
            return Err(ApiError::bad_request(format!(
                "the question must be 1-{MAX_QUESTION_CHARS} characters"
            )));
        }
        if let Some(context) = &context {
            context.validate().map_err(ApiError::bad_request)?;
        }
        let principal = state.live_principal(&caller)?;
        let existing = match conversation {
            Some(id) => Some(
                self.local(id)
                    .await?
                    .filter(|c| c.allows(caller.user(), caller.token_id()))
                    .ok_or_else(not_found)?,
            ),
            None => None,
        };
        let here = node_name(state);
        if !spec.egress_nodes.is_empty() && !spec.egress_nodes.contains(&here) {
            return Err(ApiError::conflict(
                "ai_egress_node",
                format!(
                    "this node does not connect to the provider (egress nodes: {}); start a new conversation",
                    spec.egress_nodes.join(", ")
                ),
            ));
        }
        if spec.needs_api_key() && spec.api_key.is_none() {
            return Err(ApiError::conflict(
                "ai_not_configured",
                "no API key is stored; an administrator must set it in Settings",
            ));
        }
        // 설정(도구 묶음·모델·가리기 …)이 바뀌었으면 옛 대화에는 더 묻지 못한다(리뷰 2 I2): 대화는 시작할 때의 설정으로
        // 가므로, 이어 물으면 관리자가 끈 도구·가리기가 그 대화에서는 계속 옛 값으로 돈다. 도는 차례는 끝까지 간다.
        if let Some(found) = &existing
            && found.fingerprint != fingerprint(&spec)
        {
            return Err(ApiError::conflict(
                "ai_settings_changed",
                "the assistant's settings changed since this conversation started; start a new conversation",
            ));
        }
        if let Some(found) = &existing
            && found.context_tokens() >= u64::from(spec.limits.max_context_tokens)
        {
            return Err(ApiError::conflict(
                "ai_conversation_full",
                "this conversation has reached its size limit; start a new one",
            ));
        }
        self.check_budget(state, caller.user(), &spec.limits)
            .await?;
        let client: Arc<dyn ModelClient> = match self.model_client.locked().clone() {
            Some(client) => client,
            None => super::client::from_spec(&spec, self.client_config(spec.provider))
                .map_err(|e| ApiError::conflict("ai_not_configured", e.message))?,
        };

        // 자리 잡기: 대화당 하나, 사용자당 둘, 노드당 여덟
        let id = existing.as_ref().map_or_else(Uuid::now_v7, |c| c.id);
        let cancel = Arc::new(Notify::new());
        {
            let mut running = self.running.locked();
            if running.contains_key(&id) {
                return Err(busy("this conversation is still answering; wait or cancel"));
            }
            if running.values().filter(|r| r.user == caller.user()).count() >= MAX_TURNS_PER_USER {
                return Err(busy("you already have two questions in progress"));
            }
            if running.len() >= MAX_TURNS_PER_NODE {
                return Err(busy(
                    "the assistant is busy on this node; try again shortly",
                ));
            }
            running.insert(
                id,
                Running {
                    user: caller.user(),
                    cancel: cancel.clone(),
                },
            );
        }
        let slot = Slot {
            service: state.ai.clone(),
            conversation: id,
        };
        // 자리를 잡은 뒤에 센다: 자리가 없어 거절한 것까지 세면, 기다리며 다시 시도하는 경보 조사가 빠르기 한도를 다 쓴다.
        if existing.is_none() {
            self.may_create(caller.user(), &spec.limits).await?;
        }
        let (found, first) = match existing {
            Some(found) => (found, false),
            None => (
                self.create(id, &principal, &spec, &question, caller.token_id())?,
                true,
            ),
        };
        // 대화는 시작할 때의 설정으로 가고(도구 묶음·모델·가리기), 한도는 지금 설정을 따른다.
        let settings = AiAssistantSpec {
            limits: spec.limits.clone(),
            ..found.settings.clone()
        };
        let turn = found.next_turn();
        let base = found.history_len();
        let input = turn::TurnInput {
            turn,
            principal,
            caller,
            question,
            context,
            settings,
            first,
            draft,
            charged: Arc::default(),
        };
        let state = state.clone();
        let chars = input.question.chars().count();
        let by_alert = turn::by_alert(input.draft.as_ref());
        // 시작 줄: 차례 도중에 데몬이 내려가도 감사에 질문이 있었다는 줄이 남는다(끝 줄은 따로).
        self.audit(
            &state,
            &input.principal,
            input.caller.ip(),
            input.caller.by_token(),
            "ai.message",
            found.id,
            format!("turn={turn} chars={chars} start{by_alert}"),
        );
        let conversation = found.clone();
        let task = tokio::spawn(async move {
            let _slot = slot;
            let service = state.ai.clone();
            let started = Instant::now();
            let (principal, ip, by_token, charged) = (
                input.principal.clone(),
                input.caller.ip(),
                input.caller.by_token(),
                input.charged.clone(),
            );
            let run =
                std::panic::AssertUnwindSafe(turn::run(&state, &found, client.as_ref(), input))
                    .catch_unwind();
            // 끝까지 가지 못한 차례(취소·시한·패닉): 이 차례가 붙인 메시지를 API 기록에서 잘라 내고 닫는다.
            let stopped = tokio::select! {
                done = tokio::time::timeout(TURN_TIMEOUT, run) => match done {
                    Ok(Ok(report)) => Ok(report),
                    Ok(Err(_)) => Err((Some(("internal", "the assistant failed unexpectedly")), "error")),
                    Err(_) => Err((
                        Some(("ai_timeout", "the question took too long and was stopped")),
                        "timeout",
                    )),
                },
                _ = cancel.notified() => Err((None, "cancelled")),
            };
            let report = stopped.unwrap_or_else(|(error, stop)| {
                found.cut(turn, base);
                if let Some((code, message)) = error {
                    found.emit(
                        turn,
                        AiEvent::Error {
                            code: code.into(),
                            message: message.into(),
                        },
                    );
                }
                found.emit(
                    turn,
                    AiEvent::TurnEnd {
                        stop_reason: stop.into(),
                    },
                );
                // 끊긴 차례도 받은 데까지는 사용량에 들어 있다(`turn.rs`의 `Meter`).
                turn::TurnReport {
                    stop: stop.into(),
                    tokens: charged.load(std::sync::atomic::Ordering::Relaxed),
                    ..Default::default()
                }
            });
            found.save_pseudonyms();
            service.audit(
                &state,
                &principal,
                ip,
                by_token,
                "ai.message",
                found.id,
                format!(
                    "turn={turn} chars={chars} calls={} tools={} tokens={} stop={} ms={}{by_alert}",
                    report.calls,
                    report.tools,
                    report.tokens,
                    report.stop,
                    started.elapsed().as_millis()
                ),
            );
        });
        Ok(Started {
            conversation,
            turn,
            task,
        })
    }

    /// MCP 서버의 제안(계획 125-2): 토큰 없는 새 대화(그 사용자의 것 — MCP 클라이언트의 토큰은 이 대화를 다루지 못해
    /// 제안을 승인할 수 없다)를 이 노드에 만들고 제안 하나를 둔다. 웹에는 "MCP: …" 질문 줄과 제안 카드가 보인다.
    pub(crate) fn mcp_proposal(
        &self,
        principal: &Principal,
        spec: &AiAssistantSpec,
        draft: Draft,
    ) -> Result<(Uuid, AiProposalView), String> {
        let id = Uuid::now_v7();
        let title = format!("MCP: {}", draft.target);
        let conversation = self
            .create(id, principal, spec, &title, None)
            .map_err(|e| e.message)?;
        let turn = conversation.next_turn();
        conversation.emit(turn, AiEvent::TurnStart { turn });
        conversation.emit(turn, AiEvent::User { text: title });
        let view = conversation.add_proposal(turn, draft, self.proposal_ttl());
        conversation.emit(
            turn,
            AiEvent::TurnEnd {
                stop_reason: "end_turn".into(),
            },
        );
        conversation.hold_file(false);
        Ok((id, view?))
    }

    fn create(
        &self,
        id: Uuid,
        owner: &Principal,
        spec: &AiAssistantSpec,
        question: &str,
        token: Option<Uuid>,
    ) -> Result<Arc<Conversation>, ApiError> {
        let (path, mut file) =
            store::create(&self.dir, owner.user, id).map_err(ApiError::internal)?;
        let title: String = question
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(TITLE_CHARS)
            .collect();
        let settings = pinned(spec);
        let now = store::now_ms();
        let record = Record::Meta {
            id,
            owner: owner.user,
            owner_name: owner.name.clone(),
            title: title.clone(),
            fingerprint: fingerprint(spec),
            settings: Box::new(settings.clone()),
            token,
        };
        store::append(
            &mut file,
            &Line {
                v: store::VERSION,
                seq: 1,
                time: now,
                record,
            },
        )
        .map_err(ApiError::internal)?;
        let loaded = Loaded {
            id,
            owner: owner.user,
            owner_name: owner.name.clone(),
            title,
            fingerprint: fingerprint(spec),
            settings,
            token,
            created: now,
            updated: now,
            seq: 1,
            turn: 0,
            history: Vec::new(),
            events: Vec::new(),
            pseudonyms: Pseudonyms::default(),
            last_head: None,
            open_turn: None,
            proposals: BTreeMap::new(),
        };
        let conversation = Conversation::from_loaded(path, Some(file), loaded);
        self.conversations.locked().insert(id, conversation.clone());
        self.trim(id);
        Ok(conversation)
    }

    /// 새 대화를 시작해도 되나: 사용자당 대화 수(`limits.max_conversations_per_user` — 이 노드에 사는 것. 넘으면 409
    /// `ai_too_many_conversations`, 사용자가 옛 대화를 지운다)와 빠르기(1분에 [`CREATE_BURST`]개 — 429 `ai_busy`).
    pub(crate) async fn may_create(&self, user: Uuid, limits: &AiLimits) -> Result<(), ApiError> {
        let dir = self.dir.clone();
        let have = tokio::task::spawn_blocking(move || store::list(&dir, Some(user)).len())
            .await
            .map_err(ApiError::internal)?;
        if have >= limits.max_conversations_per_user as usize {
            return Err(ApiError::conflict(
                "ai_too_many_conversations",
                format!(
                    "you already have {have} assistant conversations on this node (limit {}); delete old ones first",
                    limits.max_conversations_per_user
                ),
            ));
        }
        let now = Instant::now();
        let mut created = self.created.locked();
        created.retain(|_, times| {
            times.retain(|at| now.duration_since(*at) < CREATE_WINDOW);
            !times.is_empty()
        });
        let times = created.entry(user).or_default();
        if times.len() >= CREATE_BURST {
            return Err(busy(
                "you are starting conversations too quickly; wait a minute",
            ));
        }
        times.push_back(now);
        Ok(())
    }

    /// 요청 밖의 도우미 일(차례 끝·도구 호출·거절·공급자 오류)을 그 사용자의 감사 줄로 적는다. 질문 원문은 넣지 않는다.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn audit(
        &self,
        state: &AppState,
        principal: &Principal,
        ip: std::net::IpAddr,
        by_token: bool,
        action: &str,
        conversation: Uuid,
        detail: String,
    ) {
        state.audit.record(AuditEntry {
            user: Some(principal.name.clone()),
            user_id: Some(principal.user),
            role: Some(principal.role),
            auth: if by_token {
                AuditAuth::Token
            } else {
                AuditAuth::Session
            },
            ip: ip.to_canonical().to_string(),
            ..crate::audit::system_entry(
                action,
                AuditTarget {
                    kind: "ai".into(),
                    key: conversation.to_string(),
                },
                detail,
            )
        });
    }

    // ---- 보존 ----

    /// 보존 청소(§7 — 노드마다): 보존 일수를 넘긴 대화 파일, 지워진 사용자의 대화, 오래된 사용량 파일을 지우고, 한동안
    /// 쓰지 않은 대화를 메모리에서 내린다.
    pub fn sweep(&self, state: &AppState) {
        self.sweep_at(state, SystemTime::now());
    }

    /// [`AiService::sweep`]을 `now`인 것처럼(시험이 보존 일수를 건너뛴다).
    pub fn sweep_at(&self, state: &AppState, now: SystemTime) {
        if !self.dir.exists() {
            return;
        }
        let (Ok(spec), Ok((_, users))) = (stored_spec(state), state.cluster.list::<UserSpec>())
        else {
            return;
        };
        let users: HashSet<Uuid> = users.into_iter().map(|u| u.id).collect();
        let keep: HashSet<Uuid> = self.running.locked().keys().copied().collect();
        let retention = Duration::from_secs(u64::from(spec.retention_days) * 86_400);
        let removed = store::sweep(&self.dir, retention, &users, &keep, now);
        let mut conversations = self.conversations.locked();
        for id in &removed {
            conversations.remove(id);
        }
        drop(conversations);
        self.evict(IDLE_EVICT);
        if !removed.is_empty() {
            tracing::info!(count = removed.len(), "removed old assistant conversations");
        }
    }

    /// `idle`보다 오래 쓰지 않은 대화를 메모리에서 내린다(파일은 그대로 — 다음에 읽을 때 다시 올린다). 도는 차례가 있는
    /// 대화는 둔다.
    pub fn evict(&self, idle: Duration) {
        let running: HashSet<Uuid> = self.running.locked().keys().copied().collect();
        self.conversations.locked().retain(|id, c| {
            running.contains(id) || !c.idle() || c.inner.locked().used.elapsed() < idle
        });
    }
}

/// 차례를 돌릴 때 쓰는 것(turn.rs): 관리자인가(공급자 오류 문구를 보여도 되는가)
pub(crate) fn is_admin(state: &AppState, principal: &Principal) -> bool {
    use orbivisor_types::resource::ResourceSpec;
    state
        .authorize(principal, Action::Read, AiAssistantSpec::KIND)
        .is_ok()
}

/// 다른 노드가 이 노드의 도우미에 묻는 길(`AiCall`·`AiStream`). 인증·`assistant.use`는 물은 노드가 봤다.
#[async_trait]
impl AiSource for AiService {
    async fn call(&self, req: AiCallRequest) -> AiReply {
        let Some(state) = self.state.get().and_then(Weak::upgrade) else {
            return Err(AiFault::unreachable("the API is not up on that node"));
        };
        crate::cluster::require_feature(&state.cluster, orbivisor_types::node::AI_ASSISTANT)
            .map_err(to_fault)?;
        self.local_call(&state, req.op).await.map_err(to_fault)
    }

    async fn stream(&self, req: AiStreamRequest) -> Result<AiEventStream, AiFault> {
        let Some(state) = self.state.get().and_then(Weak::upgrade) else {
            return Err(AiFault::unreachable("the API is not up on that node"));
        };
        self.local_stream(&state, &req).await.map_err(to_fault)
    }
}

#[cfg(test)]
mod tests {
    use orbivisor_types::ai::AiToolGroup;

    use super::*;

    /// 지문은 캐시 앞부분을 정하는 것(모델·도구 묶음·가리기 …)에만 달려 있다 — 키·한도·보존을 바꿔도 같다.
    #[test]
    fn the_fingerprint_follows_what_shapes_the_request() {
        let base = AiAssistantSpec::default();
        let same = AiAssistantSpec {
            api_key: Some("sk-ant-x".into()),
            retention_days: 7,
            limits: AiLimits {
                max_calls: 3,
                ..Default::default()
            },
            ..base.clone()
        };
        assert_eq!(fingerprint(&base), fingerprint(&same));
        let other_tools = AiAssistantSpec {
            tools: vec![AiToolGroup::Metrics],
            ..base.clone()
        };
        let other_model = AiAssistantSpec {
            model: "claude-other".into(),
            ..base.clone()
        };
        assert_ne!(fingerprint(&base), fingerprint(&other_tools));
        assert_ne!(fingerprint(&base), fingerprint(&other_model));
        // 고정한 설정에는 키·주소·CA가 없다.
        let kept = pinned(&AiAssistantSpec {
            api_key: Some("sk-ant-x".into()),
            base_url: Some("https://gw.example".into()),
            ca_pem: Some("pem".into()),
            egress_nodes: vec!["n1".into()],
            ..base
        });
        assert!(kept.api_key.is_none() && kept.base_url.is_none() && kept.ca_pem.is_none());
        assert!(!serde_json::to_string(&kept).unwrap().contains("sk-ant"));
    }

    /// 하루 예산은 UTC 자정에 다시 채워진다: 다시 시도까지의 초는 다음 자정까지다(실험실 2026-12-03 — 늘 1시간·egress를
    /// 거치면 5초였다).
    #[test]
    fn the_budget_retry_runs_to_the_next_utc_midnight() {
        // 2026-12-03T05:26:19.500Z → 자정까지 18h33m40s(초 아래는 버린다 — 넉넉히 1초 더)
        let now = 1_796_275_579_500;
        assert_eq!(until_utc_midnight(now), 18 * 3600 + 33 * 60 + 41);
        // 자정 바로 앞·바로 뒤
        assert_eq!(until_utc_midnight(1_796_342_399_999), 1);
        assert_eq!(until_utc_midnight(1_796_342_400_000), 86_400);
    }

    /// 다른 노드(egress·집 노드)가 준 오류의 다시 시도 시각을 그대로 나른다. 옛 노드의 오류(칸 없음)면 429에 5초.
    #[test]
    fn peer_faults_carry_retry_after() {
        let budget = ApiError {
            retry_after: Some(33_000),
            ..ApiError::new(StatusCode::TOO_MANY_REQUESTS, "ai_budget", "used up")
        };
        let fault = to_fault(budget);
        let wire: AiFault = serde_json::from_str(&serde_json::to_string(&fault).unwrap()).unwrap();
        let back = from_fault(wire);
        assert_eq!((back.code, back.retry_after), ("ai_budget", Some(33_000)));
        let old: AiFault = serde_json::from_value(serde_json::json!({
            "status": 429, "code": "ai_busy", "message": "busy"
        }))
        .unwrap();
        assert_eq!(from_fault(old).retry_after, Some(5));
        let not_found = to_fault(ApiError::new(StatusCode::NOT_FOUND, "not_found", "x"));
        assert!(
            !serde_json::to_string(&not_found)
                .unwrap()
                .contains("retry_after")
        );
        assert_eq!(from_fault(not_found).retry_after, None);
    }
}
