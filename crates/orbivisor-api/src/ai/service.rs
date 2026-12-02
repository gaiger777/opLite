//! `AppState.ai`(계획 84 §4): 도우미가 노드마다 하나 두는 것 — 도구가 부를 라우터, 이 노드가 집인 대화(파일 + 메모리의
//! 화면 이벤트·API 기록·구독), 도는 차례(동시 한도·취소), 사용량 장부와 예산, 대화 id → 집 노드 캐시.
//!
//! 라우터와 상태는 [`crate::router`]가 끝에 넣는다(라우터는 상태를 만든 뒤에 생긴다). 다른 노드가 묻는 일
//! (`AiCall`·`AiStream`)과 이 노드의 REST 처리기는 같은 [`AiService::local_call`]을 탄다.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::path::PathBuf;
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
    AiEvent, AiLimits, AiProposalCounts, AiProposalState, AiProposalView, AiSentView, AiSeqEvent,
    MAX_QUESTION_CHARS,
};
use orbivisor_types::audit::{AuditAuth, AuditEntry, AuditTarget};
use orbivisor_types::auth::UserSpec;
use orbivisor_types::node::NodeSpec;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, broadcast};
use uuid::Uuid;

use super::client::{AnthropicClient, ClientConfig};
use super::evidence::EvidenceIds;
use super::proposal::{
    CLAIM_TTL, Draft, MAX_PENDING, PROPOSAL_TTL, ProposalSink, StoredProposal, conversation_of,
    proposal_id,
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
/// 제목: 첫 질문 앞 80자
const TITLE_CHARS: usize = 80;

/// 설정 지문(§4.1): 요청의 캐시 앞부분(tools·system)과 생각 블록을 정하는 것들. 대화 파일에 적어 두고, 대화는 그 설정으로
/// 끝까지 간다.
pub fn fingerprint(spec: &AiAssistantSpec) -> String {
    let material = serde_json::json!({
        "provider": spec.provider, "model": spec.model, "effort": spec.effort,
        "max_tokens": spec.max_tokens, "server_fallback": spec.server_fallback,
        "tools": spec.tools, "redaction": spec.redaction,
        "system": super::prompt::SYSTEM_PROMPT,
    });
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
        ca_pem: None,
        egress_nodes: Vec::new(),
        notice: None,
        ..spec.clone()
    }
}

struct Inner {
    file: File,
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
    /// 승인이 잡고 있는 제안(id → 잡은 때)
    claims: HashMap<String, Instant>,
}

/// 이 노드가 집인 대화 하나(파일 + 메모리)
pub struct Conversation {
    pub id: Uuid,
    pub owner: Uuid,
    pub owner_name: String,
    pub title: String,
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
    fn from_loaded(path: PathBuf, file: File, loaded: Loaded) -> Arc<Self> {
        let (last_evidence, known_evidence) = loaded.evidence();
        let (tx, _) = broadcast::channel(STREAM_BUFFER);
        let conversation = Arc::new(Self {
            id: loaded.id,
            owner: loaded.owner,
            owner_name: loaded.owner_name,
            title: loaded.title,
            created: loaded.created,
            settings: loaded.settings,
            fingerprint: loaded.fingerprint,
            path,
            evidence: EvidenceIds::resume(last_evidence),
            inner: Mutex::new(Inner {
                file,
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
        if let Err(e) = store::append(&mut inner.file, &line) {
            tracing::warn!(conversation = %self.id, error = %e, "cannot write the conversation file");
        }
        inner.seq
    }

    /// 화면 이벤트 하나: 파일에 적고 구독자에게 보낸다. `seq`를 돌려준다.
    pub fn emit(&self, turn: u32, event: AiEvent) -> u64 {
        let mut inner = self.inner.lock().unwrap();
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
        claims.retain(|_, at| at.elapsed() < CLAIM_TTL);
        let expired: Vec<String> = proposals
            .values_mut()
            .filter(|p| !claims.contains_key(&p.view.id))
            .filter_map(|p| p.expire(now).then(|| p.view.id.clone()))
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
        let mut inner = self.inner.lock().unwrap();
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
            preview: draft.preview,
            blocked: draft.blocked,
            created: now,
            expires: now + ttl.as_millis() as u64,
            result: None,
        };
        let stored = StoredProposal {
            view: view.clone(),
            preview_hash: draft.preview_hash,
            basis_revision: draft.basis_revision,
            reported: false,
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
        let mut inner = self.inner.lock().unwrap();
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
        if act == AiProposalAct::Get {
            return answer(&inner);
        }
        if act == AiProposalAct::Release {
            inner.claims.remove(id);
            return answer(&inner);
        }
        // 그 밖은 아직 열려 있는 제안에만 한다.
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
        let claimed = inner.claims.contains_key(id);
        match act {
            AiProposalAct::Get | AiProposalAct::Release => unreachable!("handled above"),
            AiProposalAct::Claim | AiProposalAct::Reject if claimed => {
                return Err(ApiError::conflict(
                    "proposal_busy",
                    "this proposal is being approved right now",
                ));
            }
            AiProposalAct::Claim => {
                inner.claims.insert(id.to_string(), Instant::now());
                return Ok(AiAnswer::ProposalClaim {
                    proposal: Box::new(found.view),
                    preview_hash: found.preview_hash,
                });
            }
            AiProposalAct::Reject => {
                let p = inner.proposals.get_mut(id).expect("found above");
                p.view.state = AiProposalState::Rejected;
            }
            AiProposalAct::Stale {
                preview,
                blocked,
                preview_hash,
            } => {
                let p = inner.proposals.get_mut(id).expect("found above");
                p.view.state = AiProposalState::Stale;
                p.view.preview = preview;
                p.view.blocked = blocked;
                p.view.expires = now + ttl.as_millis() as u64;
                p.preview_hash = preview_hash;
            }
            AiProposalAct::Finish { applied, result } => {
                let p = inner.proposals.get_mut(id).expect("found above");
                p.view.state = if applied {
                    AiProposalState::Applied
                } else {
                    AiProposalState::Failed
                };
                p.view.result = Some(result);
            }
        }
        inner.claims.remove(id);
        self.save_proposal(&mut inner, id, true);
        answer(&inner)
    }

    /// 끝난 제안의 결과를 모델에게 한 번씩 알릴 글(다음 차례의 맥락 — §6.4)
    pub fn take_proposal_notes(&self) -> Vec<String> {
        let now = store::now_ms();
        let mut inner = self.inner.lock().unwrap();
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

    /// 다음 차례 번호를 잡는다.
    pub fn next_turn(&self) -> u32 {
        let mut inner = self.inner.lock().unwrap();
        inner.turn += 1;
        inner.turn
    }

    pub fn turn(&self) -> u32 {
        self.inner.lock().unwrap().turn
    }

    /// API 기록에 메시지 하나를 붙인다.
    pub fn push_message(&self, turn: u32, message: Value) {
        let mut inner = self.inner.lock().unwrap();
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
        let mut inner = self.inner.lock().unwrap();
        if inner.history.len() > keep {
            self.write(&mut inner, Record::Cut { turn, keep });
            inner.history.truncate(keep);
        }
    }

    pub fn history(&self) -> Vec<Value> {
        self.inner.lock().unwrap().history.clone()
    }

    pub fn history_len(&self) -> usize {
        self.inner.lock().unwrap().history.len()
    }

    /// 공급자에 보낼 요청 몸을 적는다(`messages`는 API 기록에 이미 있으니 수만, 머리는 앞 요청과 다를 때만).
    pub fn record_sent(&self, turn: u32, body: &Value) {
        let mut head = body.clone();
        let messages = head
            .as_object_mut()
            .and_then(|o| o.remove("messages"))
            .and_then(|m| m.as_array().map(Vec::len))
            .unwrap_or(0);
        let mut inner = self.inner.lock().unwrap();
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
        let table = self.pseudonyms.lock().unwrap().clone();
        let mut inner = self.inner.lock().unwrap();
        if table.len() != inner.saved_pseudonyms {
            inner.saved_pseudonyms = table.len();
            self.write(&mut inner, Record::Pseudonyms { table });
        }
    }

    pub fn knows_evidence(&self, id: &str) -> bool {
        self.inner.lock().unwrap().known_evidence.contains(id)
    }

    /// 마지막 모델 호출의 입력 크기(입력 + 캐시 읽기·쓰기) — 대화 크기 한도(§4.3 4)
    pub fn context_tokens(&self) -> u64 {
        let inner = self.inner.lock().unwrap();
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
        let inner = self.inner.lock().unwrap();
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
        let mut inner = self.inner.lock().unwrap();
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
        let mut inner = self.inner.lock().unwrap();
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

/// 대화를 제안을 둘 곳으로(도구 `propose_change`가 쓴다)
pub struct ConversationProposals<'a> {
    pub conversation: &'a Conversation,
    /// 제안이 사는 시간
    pub ttl: Duration,
}

impl ProposalSink for ConversationProposals<'_> {
    fn room(&self) -> bool {
        let now = store::now_ms();
        let mut inner = self.conversation.inner.lock().unwrap();
        self.conversation.expire_proposals(&mut inner, now);
        Conversation::pending_proposals(&inner) < MAX_PENDING
    }

    fn add(&self, turn: u32, draft: Draft) -> Result<AiProposalView, String> {
        self.conversation.add_proposal(turn, draft, self.ttl)
    }
}

/// 다른 노드들의 사용량 합을 읽은 것: (읽은 때, 날, 사용자별 합)
type PeerUsage = (Instant, String, BTreeMap<Uuid, u64>);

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
        self.service
            .running
            .lock()
            .unwrap()
            .remove(&self.conversation);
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
    client_config: Mutex<ClientConfig>,
    /// 제안이 사는 시간(시험이 줄인다)
    proposal_ttl: Mutex<Duration>,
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
    ApiError {
        retry_after: (status == StatusCode::TOO_MANY_REQUESTS).then_some(5),
        ..ApiError::new(status, code, fault.message)
    }
}

fn to_fault(e: ApiError) -> AiFault {
    AiFault::new(e.status.as_u16(), e.code, e.message)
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
            client_config: Mutex::new(ClientConfig::default()),
            proposal_ttl: Mutex::new(PROPOSAL_TTL),
        }
    }

    /// 제안이 사는 시간(기본 15분 — 시험이 만료를 건너뛴다)
    pub fn set_proposal_ttl(&self, ttl: Duration) {
        *self.proposal_ttl.lock().unwrap() = ttl;
    }

    pub(crate) fn proposal_ttl(&self) -> Duration {
        *self.proposal_ttl.lock().unwrap()
    }

    /// 이 노드의 API 라우터와 상태(처음 것만 — 같은 상태로 라우터를 다시 만들어도 같은 길이다).
    pub(crate) fn attach(&self, state: &Arc<AppState>, router: Router) {
        self.router.lock().unwrap().get_or_insert(router);
        let _ = self.state.set(Arc::downgrade(state));
    }

    pub(crate) fn router(&self) -> Option<Router> {
        self.router.lock().unwrap().clone()
    }

    /// 노드가 내려간다: 도는 차례를 멈추고 라우터를 놓는다(라우터 ↔ 상태의 고리를 끊어 상태가 내려가게).
    pub fn detach(&self) {
        for turn in self.running.lock().unwrap().values() {
            turn.cancel.notify_one();
        }
        self.router.lock().unwrap().take();
    }

    /// 모델 클라이언트의 시한·재시도(시험이 물러남을 줄인다)
    pub fn set_client_config(&self, config: ClientConfig) {
        *self.client_config.lock().unwrap() = config;
    }

    pub(crate) fn client_config(&self) -> ClientConfig {
        self.client_config.lock().unwrap().clone()
    }

    // ---- 대화 찾기 ----

    /// 이 노드의 대화(메모리에 없으면 파일에서 읽는다)
    fn local(&self, id: Uuid) -> Result<Option<Arc<Conversation>>, ApiError> {
        if let Some(found) = self.conversations.lock().unwrap().get(&id) {
            return Ok(Some(found.clone()));
        }
        let Some((path, _)) = store::find(&self.dir, id) else {
            return Ok(None);
        };
        let loaded = store::load(&path).map_err(ApiError::internal)?;
        let file = store::open(&path).map_err(ApiError::internal)?;
        let mut conversations = self.conversations.lock().unwrap();
        // 그사이 다른 요청이 읽어 넣었으면 그것을 쓴다(파일 손잡이·구독이 하나여야 한다).
        Ok(Some(
            conversations
                .entry(id)
                .or_insert_with(|| Conversation::from_loaded(path, file, loaded))
                .clone(),
        ))
    }

    fn is_local(&self, id: Uuid) -> bool {
        self.conversations.lock().unwrap().contains_key(&id) || store::find(&self.dir, id).is_some()
    }

    /// 대화의 집을 찾는다: 이 노드의 파일, 캐시, 아니면 모든 노드에 `Locate`. 어디에도 없으면 404.
    pub(crate) async fn home(&self, state: &AppState, id: Uuid) -> Result<Home, ApiError> {
        if self.is_local(id) {
            return Ok(Home::Local);
        }
        let peers = peer_nodes(state);
        let cached = self.homes.lock().unwrap().get(&id).copied();
        if let Some(node) = cached
            && let Some((node, addr, _)) = peers.iter().find(|p| p.0.0 == node)
        {
            return Ok(Home::Remote(*node, addr.clone()));
        }
        let asks = peers.iter().map(|(node, addr, _)| async move {
            let reply = peer_call(state, *node, addr, AiOp::Locate { conversation: id }).await;
            (*node, addr.clone(), reply)
        });
        let mut unreachable = false;
        for (node, addr, reply) in crate::fan_out::gather(asks.collect()).await {
            match reply {
                Ok(AiAnswer::Located { .. }) => {
                    self.homes.lock().unwrap().insert(id, node.0);
                    return Ok(Home::Remote(node, addr));
                }
                Err(fault) if fault.status != 404 => unreachable = true,
                _ => {}
            }
        }
        if unreachable {
            // 답하지 않은 노드가 집일 수 있다 — 없다고 말하지 않는다.
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "node_unreachable",
                "a node did not answer; the conversation may live there",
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
                    self.homes.lock().unwrap().remove(&id);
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
            AiOp::Locate { conversation } => self
                .local(conversation)?
                .map(|c| AiAnswer::Located { owner: c.owner })
                .ok_or_else(not_found),
            AiOp::List { user } => Ok(AiAnswer::Conversations(self.list_local(state, user))),
            AiOp::Get {
                conversation,
                user,
                admin,
                sent,
            } => {
                let spec = enabled_spec(state)?;
                let found = self.local(conversation)?.ok_or_else(not_found)?;
                let own = found.owner == user;
                if !own && !admin {
                    return Err(not_found());
                }
                let full = own || spec.admin_transcripts;
                if sent {
                    if !full {
                        return Err(ApiError::forbidden());
                    }
                    let (requests, truncated) =
                        store::sent_bodies(&found.path).map_err(ApiError::internal)?;
                    return Ok(AiAnswer::Sent(AiSentView {
                        requests,
                        truncated,
                    }));
                }
                let (events, last_seq) = found.events();
                Ok(AiAnswer::Conversation(Box::new(AiConversationView {
                    meta: found.meta(&node_name(state)),
                    running: self.running.lock().unwrap().contains_key(&conversation),
                    meta_only: !full,
                    events: if full { events } else { Vec::new() },
                    last_seq,
                })))
            }
            AiOp::Delete { conversation, user } => {
                enabled_spec(state)?;
                let found = self
                    .local(conversation)?
                    .filter(|c| c.owner == user)
                    .ok_or_else(not_found)?;
                if let Some(running) = self.running.lock().unwrap().get(&conversation) {
                    running.cancel.notify_one();
                }
                self.conversations.lock().unwrap().remove(&conversation);
                std::fs::remove_file(&found.path).map_err(ApiError::internal)?;
                Ok(AiAnswer::Deleted)
            }
            AiOp::Usage { day } => Ok(AiAnswer::Usage(self.usage.read(&day))),
            AiOp::Proposal { id, user, act } => {
                enabled_spec(state)?;
                let missing = || ApiError::not_found("proposal not found");
                let conversation = conversation_of(&id).ok_or_else(missing)?;
                // 남의 대화의 제안은 없는 것처럼.
                let found = self
                    .local(conversation)?
                    .filter(|c| c.owner == user)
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
            AiOp::Record(AiRecord::Cancel { conversation, user }) => {
                enabled_spec(state)?;
                self.local(conversation)?
                    .filter(|c| c.owner == user)
                    .ok_or_else(not_found)?;
                let running = self.running.lock().unwrap();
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
        }
    }

    /// 이 노드의 대화 흐름(주인, 또는 `admin_transcripts`가 켜진 admin)
    pub(crate) fn local_stream(
        &self,
        state: &AppState,
        req: &AiStreamRequest,
    ) -> Result<AiEventStream, ApiError> {
        let spec = enabled_spec(state)?;
        let found = self.local(req.conversation)?.ok_or_else(not_found)?;
        if found.owner != req.user {
            if !req.admin {
                return Err(not_found());
            }
            if !spec.admin_transcripts {
                return Err(ApiError::forbidden());
            }
        }
        Ok(found.stream(req.after))
    }

    fn list_local(&self, state: &AppState, user: Option<Uuid>) -> Vec<AiConversationMeta> {
        let home = node_name(state);
        store::list(&self.dir, user)
            .into_iter()
            .filter_map(|(_, _, id)| match self.local(id) {
                Ok(found) => found.map(|c| c.meta(&home)),
                Err(_) => None,
            })
            .collect()
    }

    // ---- 사용량과 예산 ----

    /// 다른 노드들이 오늘 쓴 토큰의 합(30초 캐시). 답하지 않은 노드는 빠진다.
    async fn peer_usage(&self, state: &AppState, day: &str) -> BTreeMap<Uuid, u64> {
        if let Some((at, cached_day, sums)) = &*self.peer_usage.lock().unwrap()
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
        *self.peer_usage.lock().unwrap() = Some((Instant::now(), day.to_string(), sums.clone()));
        sums
    }

    /// 노드 이름 → 그날의 사용자별 토큰. `with_local`이면 이 노드도 넣는다. 둘째 값은 답하지 않은 노드다.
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
        for (name, reply) in crate::fan_out::gather(asks.collect()).await {
            match reply {
                Ok(AiAnswer::Usage(users)) => {
                    by_node.insert(name, users);
                }
                _ => unreachable.push(name),
            }
        }
        (by_node, unreachable)
    }

    /// 오늘의 예산(§4.5): 이 노드 값 + 다른 노드 값(30초 캐시). 넘었으면 429 `ai_budget`.
    pub(crate) async fn check_budget(
        &self,
        state: &AppState,
        user: Uuid,
        limits: &AiLimits,
    ) -> Result<(), ApiError> {
        let day = store::day_of(store::now_ms());
        let local = self.usage.read(&day);
        let peers = self.peer_usage(state, &day).await;
        let mine = local.get(&user).copied().unwrap_or(0) + peers.get(&user).copied().unwrap_or(0);
        let all: u64 = local.values().sum::<u64>() + peers.values().sum::<u64>();
        let over = |message: &str| ApiError {
            retry_after: Some(3600),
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
                self.local(id)?
                    .filter(|c| c.owner == caller.user())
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
        if spec.api_key.is_none() {
            return Err(ApiError::conflict(
                "ai_not_configured",
                "no API key is stored; an administrator must set it in Settings",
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
        let client = AnthropicClient::from_spec(&spec, self.client_config())
            .map_err(|e| ApiError::conflict("ai_not_configured", e.message))?;

        // 자리 잡기: 대화당 하나, 사용자당 둘, 노드당 여덟
        let id = existing.as_ref().map_or_else(Uuid::now_v7, |c| c.id);
        let cancel = Arc::new(Notify::new());
        {
            let mut running = self.running.lock().unwrap();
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
        let (found, first) = match existing {
            Some(found) => (found, false),
            None => (self.create(id, &principal, &spec, &question)?, true),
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
        };
        let state = state.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let service = state.ai.clone();
            let started = Instant::now();
            let chars = input.question.chars().count();
            let (principal, ip, by_token) = (
                input.principal.clone(),
                input.caller.ip(),
                input.caller.by_token(),
            );
            let run = std::panic::AssertUnwindSafe(turn::run(&state, &found, &client, input))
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
                turn::TurnReport {
                    stop: stop.into(),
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
                    "turn={turn} chars={chars} calls={} tools={} tokens={} stop={} ms={}",
                    report.calls,
                    report.tools,
                    report.tokens,
                    report.stop,
                    started.elapsed().as_millis()
                ),
            );
        });
        Ok((id, turn))
    }

    fn create(
        &self,
        id: Uuid,
        owner: &Principal,
        spec: &AiAssistantSpec,
        question: &str,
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
        let conversation = Conversation::from_loaded(path, file, loaded);
        self.conversations
            .lock()
            .unwrap()
            .insert(id, conversation.clone());
        Ok(conversation)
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
        let keep: HashSet<Uuid> = self.running.lock().unwrap().keys().copied().collect();
        let retention = Duration::from_secs(u64::from(spec.retention_days) * 86_400);
        let removed = store::sweep(&self.dir, retention, &users, &keep, now);
        let mut conversations = self.conversations.lock().unwrap();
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
        let running: HashSet<Uuid> = self.running.lock().unwrap().keys().copied().collect();
        self.conversations
            .lock()
            .unwrap()
            .retain(|id, c| running.contains(id) || c.inner.lock().unwrap().used.elapsed() < idle);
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
        self.local_stream(&state, &req).map_err(to_fault)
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
}
