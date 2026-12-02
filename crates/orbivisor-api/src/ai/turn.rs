//! 차례(질문 하나)의 루프(계획 84 §4.2·§4.3): 모델 호출 → 도구(동시 4개) → 다시 호출 … 답.
//!
//! - **멈춤 까닭을 먼저 본다**: `end_turn`은 답, `tool_use`는 도구를 돌리고 `tool_result`(같은 id, 실패는 `is_error`)를
//!   한 user 메시지로 붙여 다시 부른다. `max_tokens`는 잘린 `tool_use`를 돌리지 않고, `refusal`은 도구를 돌리지 않는다.
//! - **API 기록은 덧붙이기만** 한다: assistant 메시지는 받은 블록 그대로([`ModelResponse::assistant_message`] — 생각
//!   블록의 서명 포함). 예외는 끝 자르기뿐이다 — 거절·오류·취소·시한·끝난 세션이면 이 차례가 붙인 메시지를 잘라 내어
//!   답 없는 `tool_use`가 남지 않고 다음 질문이 깨끗한 user 메시지로 이어진다(화면 기록에는 남는다).
//! - 한도: 모델 호출 `max_calls`·도구 호출 `max_tool_calls`·대화 크기 `max_context_tokens`에 이르면 마지막
//!   `tool_result` 메시지 끝에 [`LIMIT_NOTE`]를 붙이고 `tool_choice: none`으로 한 번 더 부른다.
//! - 공급자에게 가는 글(질문·맥락·도구 결과)은 기록에 들어가기 **전에** 가리고, 사용자에게 가는 글(답·진행 요약)은 가명을
//!   풀어 보낸다. 답의 인용 `[e7]`은 흐름에서 검사해 없는 근거 id를 지운다([`Citations`]).

use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use futures_util::StreamExt;
use orbivisor_types::ai::{AiAssistantSpec, AiContextRef, AiEvent, AiToolStatus};
use serde_json::{Value, json};

use super::client::{
    ModelClient, ModelDelta, ModelError, ModelRequest, ModelResponse, StopReason, ToolCall,
    ToolChoice, ToolDef, request_body,
};
use super::prompt::{LIMIT_NOTE, SYSTEM_PROMPT, user_text};
use super::redact::{StreamRestorer, truncate_chars};
use super::service::{Conversation, ConversationProposals, is_admin};
use super::store;
use super::tools::dispatch::{Caller, ToolOutcome, ToolRun, learn_visible_names, run_tool};
use crate::auth::Principal;
use crate::state::AppState;

/// 한 응답의 도구를 동시에 돌리는 수(§4.2)
pub const TOOL_CONCURRENCY: usize = 4;
/// 화면·감사에 적는 도구 입력 요지의 최대 글자 수
const SUMMARY_CHARS: usize = 160;
/// 감사 줄에 적는 "부른 길"의 최대 글자 수
const AUDIT_API_CHARS: usize = 300;
/// 인용 id의 숫자 자리 상한(`[e123456789]`)
const MAX_CITATION_DIGITS: usize = 9;

pub struct TurnInput {
    pub turn: u32,
    pub principal: Principal,
    pub caller: Caller,
    pub question: String,
    pub context: Option<AiContextRef>,
    /// 대화의 설정(도구 묶음·모델·가리기는 대화를 시작할 때의 것, 한도는 지금 것)
    pub settings: AiAssistantSpec,
    /// 대화의 첫 차례
    pub first: bool,
}

/// 차례가 끝난 뒤 감사 줄에 적는 것
#[derive(Debug, Default)]
pub struct TurnReport {
    pub stop: String,
    pub calls: u32,
    pub tools: u32,
    pub tokens: u64,
}

/// 답 글의 인용 검사(§5.5): `[e7]` 꼴에서 이 대화에 없는 근거 id를 지운다. 흐름 조각 경계에 걸린 인용은 끝날 때까지
/// 붙잡아 둔다.
#[derive(Debug, Default)]
pub struct Citations {
    held: String,
    /// 남긴(있는 근거) 인용 수
    pub kept: u32,
    /// 지운(없는 근거) 인용 수
    pub removed: u32,
}

enum Bracket {
    /// 온전한 인용: (바이트 길이, id)
    Citation(usize, String),
    /// 인용의 앞부분일 수 있다 — 더 받아야 안다.
    Partial,
    No,
}

/// `rest`는 `[`로 시작한다.
fn bracket(rest: &str) -> Bracket {
    let mut chars = rest.char_indices().skip(1);
    match chars.next() {
        None => return Bracket::Partial,
        Some((_, 'e')) => {}
        Some(_) => return Bracket::No,
    }
    let mut digits = 0;
    for (i, c) in chars {
        match c {
            '0'..='9' if digits < MAX_CITATION_DIGITS => digits += 1,
            ']' if digits > 0 => return Bracket::Citation(i + 1, rest[1..i].to_string()),
            _ => return Bracket::No,
        }
    }
    Bracket::Partial
}

impl Citations {
    /// 조각을 받고, 지금 내보내도 되는 글을 돌려준다.
    pub fn push(&mut self, chunk: &str, known: &dyn Fn(&str) -> bool) -> String {
        self.held.push_str(chunk);
        let text = std::mem::take(&mut self.held);
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        while let Some(found) = text[at..].find('[') {
            let open = at + found;
            out.push_str(&text[at..open]);
            match bracket(&text[open..]) {
                Bracket::Citation(len, id) => {
                    if known(&id) {
                        self.kept += 1;
                        out.push_str(&text[open..open + len]);
                    } else {
                        self.removed += 1;
                        // "…올랐다 [e9]." → "…올랐다."
                        if out.ends_with(' ') {
                            out.pop();
                        }
                    }
                    at = open + len;
                }
                Bracket::Partial => {
                    self.held = text[open..].to_string();
                    self.hold_space(&mut out);
                    return out;
                }
                Bracket::No => {
                    out.push('[');
                    at = open + 1;
                }
            }
        }
        out.push_str(&text[at..]);
        self.hold_space(&mut out);
        out
    }

    /// 끝의 빈칸 하나는 붙잡아 둔다 — 다음 조각이 지울 인용으로 시작하면 함께 지운다("…올랐다 [e9]." → "…올랐다.").
    fn hold_space(&mut self, out: &mut String) {
        if out.ends_with(' ') {
            out.pop();
            self.held.insert(0, ' ');
        }
    }

    /// 흐름이 끝났다: 붙잡아 둔 글(끝의 빈칸·끝나지 않은 인용 꼴)을 그대로 내보낸다.
    pub fn finish(&mut self) -> String {
        std::mem::take(&mut self.held)
    }
}

/// 모델 호출 하나의 흐름을 화면 이벤트로: 답 글은 인용 검사 → 가명 풀기 → `text`, 생각 요약은 가명 풀기 → `progress`.
struct CallStream<'a> {
    conversation: &'a Conversation,
    turn: u32,
    citations: Citations,
    text: StreamRestorer,
    progress: StreamRestorer,
    fallback_seen: bool,
}

impl CallStream<'_> {
    fn emit(&self, event: AiEvent) {
        self.conversation.emit(self.turn, event);
    }

    fn text(&mut self, chunk: &str) {
        let conversation = self.conversation;
        let checked = self
            .citations
            .push(chunk, &|id| conversation.knows_evidence(id));
        let shown = self
            .text
            .push(&conversation.pseudonyms.lock().unwrap(), &checked);
        if !shown.is_empty() {
            self.emit(AiEvent::Text { text: shown });
        }
    }

    fn on(&mut self, delta: ModelDelta) {
        match delta {
            ModelDelta::Text(chunk) => self.text(&chunk),
            ModelDelta::Thinking(chunk) => {
                let shown = self
                    .progress
                    .push(&self.conversation.pseudonyms.lock().unwrap(), &chunk);
                if !shown.is_empty() {
                    self.emit(AiEvent::Progress { text: shown });
                }
            }
            ModelDelta::Fallback(fallback) => {
                self.fallback_seen = true;
                self.emit(AiEvent::Notice {
                    code: "fallback".into(),
                    message: format!("another model ({}) is answering", fallback.to),
                });
            }
            ModelDelta::Reset => {
                self.reset("the connection to the provider dropped; starting over")
            }
        }
    }

    /// 이 호출에서 지금까지 내보낸 글·진행을 버리라고 알린다(받는 쪽은 마지막 `usage`·`turn_start` 뒤의 `text`·
    /// `progress`를 버린다).
    fn reset(&mut self, why: &str) {
        self.citations = Citations::default();
        self.text = StreamRestorer::default();
        self.progress = StreamRestorer::default();
        self.emit(AiEvent::Notice {
            code: "stream_reset".into(),
            message: why.into(),
        });
    }

    /// 호출이 끝났다: 붙잡아 둔 조각을 내보낸다.
    fn finish(&mut self) {
        let rest = self.citations.finish();
        let conversation = self.conversation;
        let table = conversation.pseudonyms.lock().unwrap().clone();
        let mut shown = self.text.push(&table, &rest);
        shown.push_str(&self.text.finish(&table));
        if !shown.is_empty() {
            self.emit(AiEvent::Text { text: shown });
        }
        let progress = self.progress.finish(&table);
        if !progress.is_empty() {
            self.emit(AiEvent::Progress { text: progress });
        }
    }
}

fn tool_defs(settings: &AiAssistantSpec) -> Vec<ToolDef> {
    super::tools::definitions(&settings.tools)
        .into_iter()
        .map(|d| ToolDef {
            name: d.name.to_string(),
            description: d.description.to_string(),
            input_schema: d.input_schema,
        })
        .collect()
}

/// 도구 호출 하나의 `tool_result` 블록
fn tool_result(id: &str, content: &str, is_error: bool) -> Value {
    let mut block = json!({ "type": "tool_result", "tool_use_id": id, "content": content });
    if is_error {
        block["is_error"] = json!(true);
    }
    block
}

/// 돌리지 않은 도구의 결과(깨진 입력·한도)
fn refused(message: &str) -> ToolOutcome {
    let content = json!({ "error": "error", "message": message }).to_string();
    ToolOutcome {
        status: AiToolStatus::Error,
        is_error: true,
        bytes: content.len() as u64,
        content,
        evidence: None,
        api: String::new(),
        end_turn: false,
    }
}

/// 모델이 준 도구 이름을 화면·감사에 적을 꼴로(영숫자·`_`만, 64자)
fn tool_name(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .take(64)
        .collect()
}

fn status_str(status: AiToolStatus) -> &'static str {
    match status {
        AiToolStatus::Ok => "ok",
        AiToolStatus::NotFound => "not_found",
        AiToolStatus::Forbidden => "forbidden",
        AiToolStatus::Error => "error",
    }
}

/// 도구 호출 하나: 깨진 입력과 한도를 넘은 호출은 돌리지 않고 `is_error`로 답한다(§4.2).
async fn run_one(
    state: &AppState,
    conversation: &Conversation,
    input: &TurnInput,
    call: &ToolCall,
    allowed: bool,
    turn_bytes: &AtomicU64,
) -> ToolOutcome {
    let args = match &call.input {
        Err(why) => return refused(&format!("invalid tool input: {why}")),
        Ok(_) if !allowed => return refused("the tool limit for this question has been reached"),
        Ok(args) => args.clone(),
    };
    let proposals = ConversationProposals {
        conversation,
        ttl: state.ai.proposal_ttl(),
    };
    let run = ToolRun {
        conversation: conversation.id,
        turn: input.turn,
        call_id: &call.id,
        settings: &input.settings,
        pseudonyms: &conversation.pseudonyms,
        evidence: &conversation.evidence,
        turn_bytes,
        proposals: Some(&proposals),
    };
    run_tool(state, &input.caller, &run, &call.name, args).await
}

struct Turn<'a> {
    state: &'a Arc<AppState>,
    conversation: &'a Arc<Conversation>,
    input: &'a TurnInput,
    /// 이 차례가 시작할 때의 API 기록 길이(끝 자르기의 자리)
    base: usize,
    report: TurnReport,
}

impl Turn<'_> {
    fn emit(&self, event: AiEvent) {
        self.conversation.emit(self.input.turn, event);
    }

    fn audit(&self, action: &str, detail: String) {
        self.state.ai.audit(
            self.state,
            &self.input.principal,
            self.input.caller.ip(),
            self.input.caller.by_token(),
            action,
            self.conversation.id,
            detail,
        );
    }

    /// 차례를 끝낸다. `keep`이 거짓이면 이 차례가 붙인 메시지를 API 기록에서 잘라 낸다.
    fn end(mut self, stop: &str, keep: bool) -> TurnReport {
        if !keep {
            self.conversation.cut(self.input.turn, self.base);
        }
        self.emit(AiEvent::TurnEnd {
            stop_reason: stop.into(),
        });
        self.report.stop = stop.into();
        self.report
    }

    fn fail(self, code: &str, message: &str, stop: &str) -> TurnReport {
        self.emit(AiEvent::Error {
            code: code.into(),
            message: message.into(),
        });
        self.end(stop, false)
    }

    fn provider_error(self, e: &ModelError) -> TurnReport {
        self.audit(
            "ai.provider_error",
            format!(
                "turn={} code={} status={} {}",
                self.input.turn,
                e.code(),
                e.status.map_or_else(|| "-".into(), |s| s.to_string()),
                e.message
            ),
        );
        // 공급자 문구는 관리자에게만 보인다.
        let message = if is_admin(self.state, &self.input.principal) {
            e.message.clone()
        } else {
            "the assistant cannot reach its provider; an administrator must check the connection settings"
                .to_string()
        };
        self.fail(e.code(), &message, "error")
    }

    /// 한 응답의 도구들을 돌려(동시 [`TOOL_CONCURRENCY`]개) `tool_result` 블록을 만든다. 주체가 더는 유효하지 않으면
    /// None이다(차례를 끝낸다).
    async fn run_tools(
        &mut self,
        calls: &[ToolCall],
        turn_bytes: &AtomicU64,
    ) -> Option<Vec<Value>> {
        let limits = &self.input.settings.limits;
        let allowed = (limits.max_tool_calls.saturating_sub(self.report.tools)) as usize;
        for call in calls {
            let summary = match &call.input {
                Ok(input) => {
                    let table = self.conversation.pseudonyms.lock().unwrap();
                    truncate_chars(&table.restore_text(&input.to_string()), SUMMARY_CHARS)
                }
                Err(_) => "invalid input".to_string(),
            };
            self.emit(AiEvent::ToolCall {
                id: call.id.clone(),
                tool: tool_name(&call.name),
                summary,
            });
        }
        let (state, conversation, input) = (self.state, self.conversation, self.input);
        let mut runs: Vec<futures_util::future::BoxFuture<'_, ToolOutcome>> = Vec::new();
        for (i, call) in calls.iter().enumerate() {
            runs.push(Box::pin(run_one(
                state,
                conversation,
                input,
                call,
                i < allowed,
                turn_bytes,
            )));
        }
        let mut outcomes = futures_util::stream::iter(runs).buffered(TOOL_CONCURRENCY);
        let mut blocks = Vec::with_capacity(calls.len());
        let mut ended = false;
        let mut done = 0;
        while let Some(outcome) = outcomes.next().await {
            let call = &calls[done];
            done += 1;
            if let Some(evidence) = &outcome.evidence {
                self.emit(AiEvent::Evidence {
                    evidence: evidence.clone(),
                });
            }
            self.emit(AiEvent::ToolResult {
                id: call.id.clone(),
                status: outcome.status,
                evidence: outcome.evidence.as_ref().map(|e| e.id.clone()),
                bytes: outcome.bytes,
            });
            let args = match &call.input {
                Ok(args) => {
                    let table = self.conversation.pseudonyms.lock().unwrap();
                    truncate_chars(&table.restore_text(&args.to_string()), SUMMARY_CHARS)
                }
                Err(_) => "invalid".to_string(),
            };
            self.audit(
                "ai.tool",
                format!(
                    "turn={} call={} tool={} status={} bytes={} input={args} api={}",
                    self.input.turn,
                    super::tools::dispatch::AiCallTag::new(conversation.id, input.turn, &call.id)
                        .tool_call,
                    tool_name(&call.name),
                    status_str(outcome.status),
                    outcome.bytes,
                    truncate_chars(&outcome.api, AUDIT_API_CHARS)
                ),
            );
            blocks.push(tool_result(&call.id, &outcome.content, outcome.is_error));
            if outcome.end_turn {
                ended = true;
                break;
            }
        }
        drop(outcomes);
        self.report.tools += done.min(allowed) as u32;
        self.conversation.save_pseudonyms();
        (!ended).then_some(blocks)
    }
}

/// 질문 하나를 끝까지 돈다. 오류는 화면 이벤트(`error`)로 가고, 돌려주는 것은 감사에 적을 요약이다.
pub async fn run(
    state: &Arc<AppState>,
    conversation: &Arc<Conversation>,
    client: &dyn ModelClient,
    input: TurnInput,
) -> TurnReport {
    let mut turn = Turn {
        state,
        conversation,
        input: &input,
        base: conversation.history_len(),
        report: TurnReport::default(),
    };
    let n = input.turn;
    let settings = &input.settings;
    let rules = &settings.redaction;
    turn.emit(AiEvent::TurnStart { turn: n });
    turn.emit(AiEvent::User {
        text: input.question.clone(),
    });

    // 질문과 맥락을 가려 API 기록에 붙인다.
    if input.first {
        learn_visible_names(
            state,
            &input.caller,
            conversation.id,
            settings,
            &conversation.pseudonyms,
        )
        .await;
    }
    let nodes = state
        .cluster
        .list::<orbivisor_types::node::NodeSpec>()
        .map_or(0, |(_, nodes)| nodes.len());
    let text = user_text(
        &input.principal.name,
        input.principal.role.as_str(),
        &store::rfc3339(store::now_ms()),
        &crate::alerts::engine::cluster_name(&state.cluster),
        nodes,
        input.context.as_ref(),
        // 지난 제안의 결과(승인·거절·실패·만료)를 한 줄씩 — 모델이 한 번만 듣는다.
        &conversation.take_proposal_notes(),
        &input.question,
    );
    let text = {
        let mut table = conversation.pseudonyms.lock().unwrap();
        table.learn_user(rules, &input.principal.name);
        table.redact_text(rules, &text)
    };
    conversation.save_pseudonyms();
    conversation.push_message(n, json!({ "role": "user", "content": text }));

    let tools = tool_defs(settings);
    let turn_bytes = AtomicU64::new(0);
    let mut choice = ToolChoice::Auto;
    let mut paused = false;
    let mut fallback_noticed = false;
    let mut full_noticed = false;
    loop {
        let request = ModelRequest {
            system: SYSTEM_PROMPT.to_string(),
            tools: tools.clone(),
            tool_choice: choice,
            messages: conversation.history(),
            ..ModelRequest::new(settings)
        };
        match request_body(&request) {
            Ok(body) => conversation.record_sent(n, &body),
            Err(e) => {
                tracing::error!(conversation = %conversation.id, error = %e, "cannot build the model request");
                return turn.fail("internal", "the request could not be built", "error");
            }
        }
        turn.report.calls += 1;
        let mut stream = CallStream {
            conversation,
            turn: n,
            citations: Citations::default(),
            text: StreamRestorer::default(),
            progress: StreamRestorer::default(),
            fallback_seen: false,
        };
        let result = client.call(&request, &mut |delta| stream.on(delta)).await;
        let response: ModelResponse = match result {
            Ok(response) => response,
            Err(e) => {
                stream.reset("the answer was interrupted");
                return turn.provider_error(&e);
            }
        };
        // 모델 호출마다 끝난 뒤 사용량에 더한다(§4.5).
        let counted = response.usage.counted();
        state.ai.usage.add(input.principal.user, counted);
        turn.report.tokens += counted;
        if response.stop_reason == StopReason::Refusal {
            // 받은 글은 버리고, 도구를 돌리지 않고, 이 차례를 API 기록에서 잘라 낸다.
            stream.reset("the model declined; what it wrote so far is discarded");
            turn.emit(AiEvent::Usage {
                usage: response.usage.clone(),
            });
            let category = response.refusal_category().unwrap_or("unspecified");
            turn.audit("ai.refusal", format!("turn={n} category={category}"));
            turn.emit(AiEvent::Notice {
                code: "refusal".into(),
                message: format!("the model declined to handle this request ({category})"),
            });
            return turn.end("refusal", false);
        }
        stream.finish();
        let (kept, removed, fallback_seen) = (
            stream.citations.kept,
            stream.citations.removed,
            stream.fallback_seen,
        );
        turn.emit(AiEvent::Usage {
            usage: response.usage.clone(),
        });
        if response.served_by_fallback && !fallback_seen && !fallback_noticed {
            turn.emit(AiEvent::Notice {
                code: "fallback".into(),
                message: format!("another model ({}) is answering", response.model),
            });
        }
        fallback_noticed |= response.served_by_fallback || fallback_seen;
        let context = response.usage.input_tokens
            + response.usage.cache_creation_input_tokens
            + response.usage.cache_read_input_tokens;
        let full = context >= u64::from(settings.limits.max_context_tokens);
        if full && !full_noticed {
            full_noticed = true;
            turn.emit(AiEvent::Notice {
                code: "conversation_full".into(),
                message: "this conversation has reached its size limit; start a new one for the next question".into(),
            });
        }

        match &response.stop_reason {
            StopReason::ToolUse if choice == ToolChoice::Auto => {
                let calls = response.tool_calls();
                if calls.is_empty() {
                    // 대체 모델로 넘어가기 전의 tool_use뿐이다 — 되돌려 보낼 것이 없다.
                    return turn.fail(
                        "ai_provider_unavailable",
                        "the model stopped without an answer",
                        "error",
                    );
                }
                conversation.push_message(n, response.assistant_message());
                let Some(mut blocks) = turn.run_tools(&calls, &turn_bytes).await else {
                    return turn.fail(
                        "ai_session_ended",
                        "the session or token that asked this question is no longer valid",
                        "session_ended",
                    );
                };
                let limits = &settings.limits;
                if turn.report.calls >= limits.max_calls
                    || turn.report.tools >= limits.max_tool_calls
                    || full
                {
                    blocks.push(json!({ "type": "text", "text": LIMIT_NOTE }));
                    choice = ToolChoice::None;
                    turn.emit(AiEvent::Notice {
                        code: "tool_limit".into(),
                        message: "the tool limit for this question was reached; answering from what was gathered".into(),
                    });
                }
                conversation.push_message(n, json!({ "role": "user", "content": blocks }));
            }
            // `tool_choice: none`인데도 도구를 불렀다 — 돌리지 않는다.
            StopReason::ToolUse => {
                return turn.fail(
                    "ai_provider_unavailable",
                    "the model asked for tools after the limit was reached",
                    "error",
                );
            }
            StopReason::PauseTurn if !paused => {
                // 서버 도구를 쓰지 않으므로 오지 않아야 한다 — 받은 내용 그대로 붙여 한 번 이어 부른다.
                paused = true;
                conversation.push_message(n, response.assistant_message());
            }
            StopReason::PauseTurn => {
                return turn.fail(
                    "ai_provider_unavailable",
                    "the model paused twice without an answer",
                    "error",
                );
            }
            StopReason::MaxTokens => {
                turn.emit(AiEvent::Notice {
                    code: "truncated".into(),
                    message: "the answer was cut off at the output limit".into(),
                });
                // 잘린 tool_use가 든 응답은 그대로 되돌려 보낼 수 없다 — 이 차례를 잘라 낸다. 글뿐이면 남긴다.
                let has_tool_use = response.content.iter().any(|b| b["type"] == "tool_use");
                let keep = !has_tool_use && !response.text().is_empty();
                if keep {
                    conversation.push_message(n, response.assistant_message());
                }
                return turn.end("max_tokens", keep);
            }
            StopReason::EndTurn | StopReason::Other(_) => {
                if response.content.is_empty() {
                    return turn.fail(
                        "ai_provider_unavailable",
                        "the model returned an empty answer",
                        "error",
                    );
                }
                conversation.push_message(n, response.assistant_message());
                if removed > 0 {
                    turn.emit(AiEvent::Notice {
                        code: "citations_removed".into(),
                        message: format!("{removed} citation(s) pointed at evidence that does not exist and were removed"),
                    });
                }
                if kept == 0 {
                    turn.emit(AiEvent::Notice {
                        code: "no_evidence".into(),
                        message: "this answer cites no evidence".into(),
                    });
                }
                let stop = response.stop_reason.as_str().to_string();
                return turn.end(&truncate_chars(&stop, 64), true);
            }
            StopReason::Refusal => unreachable!("handled above"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(chunks: &[&str], known: &[&str]) -> (String, u32, u32) {
        let mut citations = Citations::default();
        let known = |id: &str| known.contains(&id);
        let mut out = String::new();
        for chunk in chunks {
            out.push_str(&citations.push(chunk, &known));
        }
        out.push_str(&citations.finish());
        (out, citations.kept, citations.removed)
    }

    #[test]
    fn unknown_citations_are_removed_and_known_ones_stay() {
        let text =
            "CPU rose to 95% [e1]. Disk was fine [e9]. See [e2][e12] and [x] [e] [e1x] [E1].";
        let want = "CPU rose to 95% [e1]. Disk was fine. See [e2] and [x] [e] [e1x] [E1].";
        assert_eq!(check(&[text], &["e1", "e2"]), (want.to_string(), 2, 2));
        // 근거가 하나도 없으면 모두 지운다.
        assert_eq!(check(&["a [e1] b"], &[]), ("a b".to_string(), 0, 1));
        // 끝나지 않은 인용 꼴은 그대로 둔다.
        assert_eq!(
            check(&["tail [e1"], &["e1"]),
            ("tail [e1".to_string(), 0, 0)
        );
        assert_eq!(
            check(&["[e1234567890]"], &[]),
            ("[e1234567890]".to_string(), 0, 0)
        );
    }

    /// 조각을 어디서 잘라도 같은 결과다.
    #[test]
    fn citations_survive_any_chunk_boundary() {
        let text = "가 [e1] 나 [e22] 다 [e3]. [not] [e4";
        let known = ["e1", "e3"];
        let whole = check(&[text], &known);
        assert_eq!(whole.0, "가 [e1] 나 다 [e3]. [not] [e4");
        let chars: Vec<char> = text.chars().collect();
        for size in 1..=5 {
            let chunks: Vec<String> = chars.chunks(size).map(|c| c.iter().collect()).collect();
            let chunks: Vec<&str> = chunks.iter().map(String::as_str).collect();
            let got = check(&chunks, &known);
            assert_eq!(got, whole, "size {size}");
        }
    }

    #[test]
    fn tool_results_mark_errors_only_when_they_are() {
        assert_eq!(
            tool_result("t1", "{}", false),
            json!({ "type": "tool_result", "tool_use_id": "t1", "content": "{}" })
        );
        assert_eq!(tool_result("t1", "x", true)["is_error"], true);
        let no = refused("nope");
        assert!(no.is_error && !no.end_turn && no.content.contains("nope"));
    }
}
