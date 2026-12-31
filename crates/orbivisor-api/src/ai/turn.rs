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
//! - OpenAI 호환(로컬 모델, 계획 125-4): 맥락에 "도구부터" 줄을 넣고, 도구 없이 근거 없는 답이면 그 글을 버리고 한 번만
//!   [`GROUNDING_NUDGE`]를 붙여 다시 부르며, 도구를 부르며 쓴 글은 답에서 버린다. 마무리 호출의 `tool_choice: none`을
//!   무시하고 도구를 부르면 그 응답을 버리고 도구 정의 없이 한 번만 다시 부른다.

use crate::ai::Locked;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use futures_util::StreamExt;
use orbivisor_types::ai::{AiAssistantSpec, AiContextRef, AiEvent, AiToolStatus, AiUsage};
use serde_json::{Value, json};
use uuid::Uuid;

use super::client::{
    ModelClient, ModelDelta, ModelError, ModelRequest, ModelResponse, StopReason, ToolCall,
    ToolChoice, ToolDef,
};
use super::mcp_client;
use super::prompt::{
    EXTERNAL_PROMPT, GROUNDING_NUDGE, LIMIT_NOTE, SYSTEM_PROMPT, is_greeting, user_text,
};
use super::proposal::{DraftSlot, ProposalSink};
use super::redact::{StreamRestorer, mask_secrets, truncate_chars};
use super::service::{AiService, Conversation, ConversationProposals, is_admin};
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
    /// 경보 조사(계획 204)면 제안은 대화가 아니라 여기로 간다.
    pub(crate) draft: Option<DraftSlot>,
    /// 이 차례가 사용량에 더한 토큰(차례가 도중에 끊겨도 끝 감사 줄에 적는다)
    pub charged: Arc<AtomicU64>,
}

/// 끊긴 시도의 출력 토큰 어림: 받은 글 바이트 / 3(넉넉하게 — 공급자는 끊긴 시도도 청구한다)
const BYTES_PER_TOKEN: u64 = 3;

/// 모델 호출 하나의 사용량 셈(§4.5): 공급자가 알려 주는 대로(`message_start`의 입력·캐시 쓰기, `message_delta`의 출력)
/// **바로** 사용량 장부에 더한다 — 취소·시한·오류로 끝난 호출도 셈에 든다. 출력 수를 받기 전에 끊긴 시도는 받은 글의
/// 크기로 어림해 더한다(다시 부르기 [`Meter::reset`], 버려질 때 `Drop`).
struct Meter {
    service: Arc<AiService>,
    user: Uuid,
    total: Arc<AtomicU64>,
    /// 이 시도에서 이미 더한 토큰
    attempt: u64,
    /// 이 시도에서 받은 글(답·생각) 바이트 — 출력 수를 아직 모를 때의 어림
    out_bytes: u64,
    settled: bool,
    /// 보낸 요청 몸의 바이트(공급자가 사용량을 알려 주지 않을 때의 입력 어림)
    request_bytes: u64,
    /// 이 호출에서 받은 글 바이트 모두(시도를 넘어)
    received: u64,
    /// 공급자가 이 호출의 사용량을 한 번이라도 알렸다.
    reported: bool,
}

impl Meter {
    fn charge(&mut self, tokens: u64) {
        if tokens > 0 {
            self.service.usage.add(self.user, tokens);
            self.total.fetch_add(tokens, Ordering::Relaxed);
        }
    }

    fn on_text(&mut self, bytes: usize) {
        self.out_bytes += bytes as u64;
        self.received += bytes as u64;
    }

    /// 공급자가 사용량을 알리지 않은 호출(게이트웨이가 `usage`를 빼거나 0으로 줌 — 리뷰 2): 그대로 두면 예산이 세지
    /// 않는다. 보낸 몸과 받은 글의 크기로 어림해 더한다. 아무것도 받지 못한 호출(연결 실패)은 세지 않는다.
    fn unreported(&mut self) {
        if !self.reported && self.received > 0 {
            let tokens = (self.request_bytes + self.received).div_ceil(BYTES_PER_TOKEN);
            self.charge(tokens);
        }
    }

    fn on_usage(&mut self, usage: &AiUsage) {
        let counted = usage.counted();
        // `message_start`의 출력 1은 알림으로 치지 않는다.
        self.reported |= counted > 1;
        if counted > self.attempt {
            self.charge(counted - self.attempt);
            self.attempt = counted;
        }
        // `message_delta`의 출력 수가 왔다: 어림은 필요 없다(`message_start`의 출력은 1쯤이다).
        if usage.output_tokens > 1 {
            self.out_bytes = 0;
        }
    }

    fn estimate(&mut self) {
        let tokens = std::mem::take(&mut self.out_bytes).div_ceil(BYTES_PER_TOKEN);
        self.charge(tokens);
    }

    /// 이 시도는 버려졌고 새 시도가 시작한다.
    fn reset(&mut self) {
        self.close_attempt();
        self.attempt = 0;
        self.received = 0;
        self.reported = false;
    }

    /// 끝까지 가지 못한 시도를 셈한다: 사용량을 받았으면 출력만 어림, 못 받았으면 통째로 어림.
    fn close_attempt(&mut self) {
        if self.reported {
            self.estimate();
        } else {
            self.out_bytes = 0;
            self.unreported();
        }
    }

    /// 호출이 끝났다: 조립한 응답의 사용량(대체 모델 시도까지 합친 것)에 모자란 만큼을 더한다.
    fn settle(&mut self, usage: &AiUsage) {
        self.on_usage(usage);
        self.out_bytes = 0;
        self.unreported();
        self.settled = true;
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        if !self.settled {
            self.close_attempt();
        }
    }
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
    meter: Meter,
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
        let shown = self.text.push(&conversation.pseudonyms.locked(), &checked);
        if !shown.is_empty() {
            self.emit(AiEvent::Text { text: shown });
        }
    }

    fn on(&mut self, delta: ModelDelta) {
        match delta {
            ModelDelta::Text(chunk) => {
                self.meter.on_text(chunk.len());
                self.text(&chunk);
            }
            ModelDelta::Thinking(chunk) => {
                self.meter.on_text(chunk.len());
                let shown = self
                    .progress
                    .push(&self.conversation.pseudonyms.locked(), &chunk);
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
            ModelDelta::Usage(usage) => self.meter.on_usage(&usage),
            // 답 글 전의 다시 부르기: 앞 시도가 알린 입력은 그 시도의 것이다 — 새 시도를 0부터 센다.
            ModelDelta::Retry => self.meter.reset(),
            ModelDelta::Reset => {
                self.meter.reset();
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
        let table = conversation.pseudonyms.locked().clone();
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

/// 화면(`tool_call`)·감사(`ai.tool input=`)에 적는 도구 입력 요지: 비밀 칸(비밀번호·키·cloud-init 글 — 매니페스트
/// 글 속의 것도)을 `***`로 가리고, 가명을 풀고, [`SUMMARY_CHARS`]자로 자른다. 모든 도구가 이 길 하나를 탄다.
fn excerpt(table: &super::redact::Pseudonyms, input: &Value) -> String {
    truncate_chars(
        &table.restore_text(&mask_secrets(input).to_string()),
        SUMMARY_CHARS,
    )
}

/// API 기록(대화 파일·다음 요청)에 붙일 assistant 메시지: `tool_use` 입력의 비밀 꼴 칸(비밀번호·키·cloud-init 글 —
/// `manifest` 글 속의 것도)을 `***`로 바꾼다. 비밀이 없는 입력은 글자 하나 건드리지 않는다. 도구는 받은 입력 그대로
/// 돌았고(비밀 칸을 건드리는 제안은 거절된다), 생각 블록은 손대지 않는다.
fn scrubbed(mut message: Value) -> Value {
    for block in message["content"].as_array_mut().into_iter().flatten() {
        if block["type"] != "tool_use" {
            continue;
        }
        let Some(input) = block.get_mut("input").filter(|i| i.is_object()) else {
            continue;
        };
        let manifest = input
            .get("manifest")
            .and_then(Value::as_str)
            .and_then(|text| serde_json::from_str::<Value>(text).ok());
        if let Some(parsed) = manifest {
            let masked = mask_secrets(&parsed);
            if masked != parsed {
                input["manifest"] = Value::String(masked.to_string());
            }
        }
        let held = input.as_object_mut().and_then(|o| o.remove("manifest"));
        let masked = mask_secrets(input);
        if masked != *input {
            *input = masked;
        }
        if let Some(held) = held {
            input["manifest"] = held;
        }
    }
    message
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

/// 이번 호출에만 마지막 user 메시지 끝에 [`GROUNDING_NUDGE`]를 붙인다(API 기록에는 남기지 않는다).
fn with_nudge(messages: &mut [Value]) {
    let Some(last) = messages.last_mut() else {
        return;
    };
    match &mut last["content"] {
        Value::String(text) => {
            text.push_str("\n\n");
            text.push_str(GROUNDING_NUDGE);
        }
        Value::Array(blocks) => blocks.push(json!({ "type": "text", "text": GROUNDING_NUDGE })),
        _ => {}
    }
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

/// 이 차례에 모델에 보인 바깥 MCP 도구(계획 125-3): 그 이름들과, 부를 때 쓸 지금 설정(서버·비밀)
#[derive(Default)]
struct External {
    spec: AiAssistantSpec,
    names: std::collections::HashSet<String>,
}

/// 바깥 MCP 도구 하나(계획 125-3): 나가는 인자는 비밀 칸을 가리고 가명 규칙을 다시 적용한다. 결과는 믿지 않는 자료로
/// 감싸고(`untrusted_content`) 가명 규칙·크기 상한을 적용한다. 근거는 만들지 않는다(바깥 자료는 근거가 아니다).
async fn run_external(
    conversation: &Conversation,
    input: &TurnInput,
    external: &External,
    call: &ToolCall,
    args: Value,
    turn_bytes: &AtomicU64,
) -> ToolOutcome {
    let limits = &input.settings.limits;
    if turn_bytes.load(Ordering::SeqCst) >= u64::from(limits.max_turn_tool_bytes) {
        return refused("the tool results for this question are already at the limit");
    }
    let Some((server, tool)) = mcp_client::split_name(&call.name) else {
        return refused("unknown tool");
    };
    let rules = &input.settings.redaction;
    let mut args = mask_secrets(&args);
    conversation
        .pseudonyms
        .locked()
        .redact_value(rules, &mut args);
    let (status, is_error, text) = match mcp_client::call(&external.spec, server, tool, args).await
    {
        Ok((text, false)) => (AiToolStatus::Ok, false, text),
        Ok((text, true)) => (AiToolStatus::Error, true, text),
        Err(e) => (AiToolStatus::Error, true, e),
    };
    let cap = limits.max_tool_result_bytes as usize;
    let mut cut = text.len().min(cap);
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    let truncated = cut < text.len();
    let text = conversation
        .pseudonyms
        .locked()
        .redact_text(rules, &text[..cut]);
    let content = json!({
        "external_tool": call.name,
        "untrusted_content": text,
        "truncated": truncated,
        "note": mcp_client::UNTRUSTED_NOTE,
    })
    .to_string();
    let bytes = content.len() as u64;
    turn_bytes.fetch_add(bytes, Ordering::SeqCst);
    ToolOutcome {
        status,
        is_error,
        bytes,
        content,
        evidence: None,
        api: format!(
            "MCP {} tools/call {tool}",
            mcp_client::host_of(&external.spec, server)
        ),
        end_turn: false,
    }
}

/// 도구 호출 하나: 깨진 입력과 한도를 넘은 호출은 돌리지 않고 `is_error`로 답한다(§4.2).
async fn run_one(
    state: &AppState,
    conversation: &Conversation,
    input: &TurnInput,
    external: &External,
    call: &ToolCall,
    allowed: bool,
    turn_bytes: &AtomicU64,
) -> ToolOutcome {
    let args = match &call.input {
        Err(why) => return refused(&format!("invalid tool input: {why}")),
        Ok(_) if !allowed => return refused("the tool limit for this question has been reached"),
        Ok(args) => args.clone(),
    };
    if external.names.contains(&call.name) {
        return run_external(conversation, input, external, call, args, turn_bytes).await;
    }
    let cards = ConversationProposals {
        conversation,
        ttl: state.ai.proposal_ttl(),
    };
    let proposals: &dyn ProposalSink = match &input.draft {
        Some(slot) => slot,
        None => &cards,
    };
    let run = ToolRun {
        conversation: conversation.id,
        turn: input.turn,
        call_id: &call.id,
        settings: &input.settings,
        pseudonyms: &conversation.pseudonyms,
        evidence: &conversation.evidence,
        turn_bytes,
        proposals: Some(proposals),
        tables: true,
    };
    run_tool(state, &input.caller, &run, &call.name, args).await
}

/// 경보 조사(계획 204)의 감사 줄 끝에 붙일 글([`DraftSlot::by_alert`])
pub(super) fn by_alert(draft: Option<&DraftSlot>) -> String {
    draft.map_or_else(String::new, DraftSlot::by_alert)
}

struct Turn<'a> {
    state: &'a Arc<AppState>,
    conversation: &'a Arc<Conversation>,
    input: &'a TurnInput,
    external: External,
    /// 이 차례가 시작할 때의 API 기록 길이(끝 자르기의 자리)
    base: usize,
    report: TurnReport,
    /// 이 차례에 제안을 하나라도 만들었나 — 제안 카드가 답의 알맹이라 "근거 없음" 알림을 붙이지 않는다.
    proposed: bool,
    /// 경보 조사에서 조치를 따로 물은 수([`Turn::choose`])
    asked_action: u32,
    /// 이 차례에 변경 기록을 읽었나
    read_history: bool,
}

/// 경보 조사의 답이 끝나고 조치를 따로 묻기 시작했다는 알림. 이 앞의 글이 요약이다.
pub(crate) const CHOOSE: &str = "choose_action";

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
            detail + &by_alert(self.input.draft.as_ref()),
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
                    let table = self.conversation.pseudonyms.locked();
                    excerpt(&table, input)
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
        let external = &self.external;
        let mut runs: Vec<futures_util::future::BoxFuture<'_, ToolOutcome>> = Vec::new();
        for (i, call) in calls.iter().enumerate() {
            runs.push(Box::pin(run_one(
                state,
                conversation,
                input,
                external,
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
                    let table = self.conversation.pseudonyms.locked();
                    excerpt(&table, args)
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
            if outcome.status == AiToolStatus::Ok {
                self.proposed |= call.name == "propose_change";
                self.read_history |= call.name == "config_history";
            }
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

    /// 경보 조사(계획 204)의 답이 끝났다: 로컬 모델에는 조치를 따로 묻는다. 긴 답을 쓰면서는 제안을 글로만 쓰거나 `action`을
    /// 빼고 부른다(실험실의 qwen3). 받은 JSON은 도구
    /// 호출과 같은 길로 돌린다. 다음에 물을 글을 돌려준다(막혔으면 까닭과 함께 한 번 더).
    async fn choose(&mut self, reply: &str, turn_bytes: &AtomicU64) -> Option<String> {
        let slot = (self.input.draft.as_ref()).filter(|_| !self.proposed)?;
        let ask = slot.choices(self.read_history)?;
        let rules = &self.input.settings.redaction;
        let ask = (self.conversation.pseudonyms.locked()).redact_text(rules, &ask);
        self.asked_action += 1;
        if self.asked_action == 1 {
            self.emit(AiEvent::Notice {
                code: CHOOSE.into(),
                message: "the analysis is complete; asking for the action".into(),
            });
            return Some(ask);
        }
        let json = reply.get(reply.find('{')?..=reply.rfind('}')?)?;
        let input: Value = serde_json::from_str(json).ok()?;
        // 보기에 없어도 리비전을 지어내 되돌리기를 답할 때가 있다.
        if input["kind"] == "history_restore" && !self.read_history {
            return None;
        }
        let call = ToolCall {
            id: format!("choose-{}", self.asked_action),
            name: "propose_change".into(),
            input: Ok(input),
        };
        let blocks = self.run_tools(&[call], turn_bytes).await?;
        let why = blocks[0]["content"].as_str().unwrap_or_default();
        (!self.proposed && self.asked_action == 2).then(|| format!("{why}\n{ask}"))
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
        external: External::default(),
        base: conversation.history_len(),
        report: TurnReport::default(),
        proposed: false,
        asked_action: 0,
        read_history: false,
    };
    let n = input.turn;
    let settings = &input.settings;
    let rules = &settings.redaction;
    // OpenAI 호환(로컬 모델)에만 쓰는 대책(계획 125-4): 맥락의 "도구부터" 줄, 근거 없는 답에 한 번 다시 묻기, 도구 앞 글 버리기
    let local = settings.provider == orbivisor_types::ai::AiProvider::OpenaiCompatible;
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
    // 지난 제안의 결과(승인·거절·실패·만료)를 한 줄씩 — 모델이 한 번만 듣는다.
    let notes = conversation.take_proposal_notes();
    let text = {
        let mut table = conversation.pseudonyms.locked();
        table.learn_user(rules, &input.principal.name);
        user_text(
            &mut |s| table.redact_text(rules, s),
            &input.principal.name,
            input.principal.role.as_str(),
            &store::rfc3339(store::now_ms()),
            &crate::alerts::engine::cluster_name(&state.cluster),
            nodes,
            input.context.as_ref(),
            &notes,
            &input.question,
            local,
        )
    };
    conversation.save_pseudonyms();
    conversation.push_message(n, json!({ "role": "user", "content": text }));

    let mut tools = tool_defs(settings);
    // 바깥 MCP 서버의 허용한 도구(계획 125-3): 차례마다 지금 설정으로 찾는다. 닿지 않은 서버는 알리고 빼고 간다.
    let live = super::service::stored_spec(state).unwrap_or_default();
    // 경보 조사에는 쓰지 않는다: 사람이 보지 않는 사이에 바깥 서버를 부르게 된다.
    if input.draft.is_none() && !live.mcp_servers.is_empty() {
        let (defs, problems) = mcp_client::discover(&live).await;
        for problem in problems {
            turn.audit(
                "ai.mcp_error",
                format!("turn={n} {}", truncate_chars(&problem, 300)),
            );
            turn.emit(AiEvent::Notice {
                code: "mcp_unavailable".into(),
                message: format!(
                    "an external MCP server is not available: {}",
                    truncate_chars(&problem, 300)
                ),
            });
        }
        turn.external.names = defs.iter().map(|d| d.name.clone()).collect();
        turn.external.spec = live;
        tools.extend(defs);
    }
    let system = if turn.external.names.is_empty() {
        SYSTEM_PROMPT.to_string()
    } else {
        format!("{SYSTEM_PROMPT}\n\n{EXTERNAL_PROMPT}")
    };
    let turn_bytes = AtomicU64::new(0);
    let mut choice = ToolChoice::Auto;
    // 도구 없이 근거 없는 답을 낸 OpenAI 호환 모델에 한 번 다시 묻기(계획 125-4): 다음 호출에만 붙이는 알림
    let mut nudge = false;
    let mut nudged = false;
    let mut fallback_noticed = false;
    let mut full_noticed = false;
    loop {
        let mut request = ModelRequest {
            system: system.clone(),
            tools: tools.clone(),
            tool_choice: choice,
            messages: conversation.history(),
            ..ModelRequest::new(settings)
        };
        if std::mem::take(&mut nudge) {
            with_nudge(&mut request.messages);
        }
        let request_bytes;
        match client.wire_body(&request) {
            Ok(body) => {
                request_bytes = body.to_string().len() as u64;
                conversation.record_sent(n, &body);
            }
            Err(e) => {
                tracing::error!(conversation = %conversation.id, error = %e, "cannot build the model request");
                return turn.fail("internal", "the request could not be built", "error");
            }
        }
        // 모델 호출마다 도우미가 아직 켜져 있는지 본다: 관리자가 끄거나 설정을 지우면(리뷰 2 I3) 어느 노드에서 돌던
        // 차례든 다음 호출 전에 끝난다(받아 둔 키로 계속 부르지 않는다).
        if crate::ai::service::enabled_spec(state).is_err() {
            return turn.fail("ai_disabled", "the assistant was turned off", "error");
        }
        // 모델 호출마다 예산을 다시 본다(차례 하나가 호출 여럿으로 한도를 넘기지 않게 — §4.5).
        if let Err(e) = state
            .ai
            .check_budget(state, input.principal.user, &settings.limits)
            .await
        {
            return turn.fail("ai_budget", &e.message, "budget");
        }
        turn.report.calls += 1;
        let mut stream = CallStream {
            conversation,
            turn: n,
            citations: Citations::default(),
            text: StreamRestorer::default(),
            progress: StreamRestorer::default(),
            fallback_seen: false,
            meter: Meter {
                service: state.ai.clone(),
                user: input.principal.user,
                total: input.charged.clone(),
                attempt: 0,
                out_bytes: 0,
                settled: false,
                request_bytes,
                received: 0,
                reported: false,
            },
        };
        let result = client.call(&request, &mut |delta| stream.on(delta)).await;
        let response: ModelResponse = match result {
            Ok(response) => response,
            Err(e) => {
                stream.reset("the answer was interrupted");
                // 오류로 끝난 호출도 받은 데까지 셈한다(버려질 때 어림까지).
                drop(stream);
                turn.report.tokens = input.charged.load(Ordering::Relaxed);
                return turn.provider_error(&e);
            }
        };
        // 사용량은 흐름에서 오는 대로 이미 더했다 — 여기서는 모자란 만큼만 맞춘다(§4.5).
        stream.meter.settle(&response.usage);
        turn.report.tokens = input.charged.load(Ordering::Relaxed);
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
        let context = response.usage.input_tokens
            + response.usage.cache_creation_input_tokens
            + response.usage.cache_read_input_tokens;
        let full = context >= u64::from(settings.limits.max_context_tokens);
        // OpenAI 호환(로컬 모델)이 도구를 하나도 부르지 않고 근거 없는 답을 냈다: 지어낸 답일 때가 많다(실험실 계획
        // 125-4 — 없는 VM 수·예시의 NODE_5). 받은 글을 버리고 한 번만 "도구로 확인하라"는 알림을 붙여 다시 부른다.
        // 같은(가린) 기록을 다시 보내고, 호출·예산 한도 안에서만.
        if local
            && response.stop_reason == StopReason::EndTurn
            && !nudged
            && !tools.is_empty()
            && turn.report.tools == 0
            && !turn.proposed
            && stream.citations.kept == 0
            && turn.report.calls < settings.limits.max_calls
            && !full
        {
            stream.reset("the answer used no cluster data; asking the model to check first");
            turn.emit(AiEvent::Usage {
                usage: response.usage.clone(),
            });
            nudge = true;
            nudged = true;
            continue;
        }
        // `tool_choice: none`을 무시하는 OpenAI 호환 서버: 부른 도구는 돌리지 않고 기록에도 남기지 않으며, 도구 정의를 비워
        // 한 번만 다시 부른다(또 부르면 아래에서 오류로 끝난다).
        if local
            && response.stop_reason == StopReason::ToolUse
            && choice == ToolChoice::None
            && !tools.is_empty()
        {
            stream.reset("the model asked for tools after the limit; asking again without them");
            turn.emit(AiEvent::Usage {
                usage: response.usage.clone(),
            });
            tools.clear();
            continue;
        }
        // OpenAI 호환 모델이 도구를 부르며 쓴 글("I'll check …", 때로 지어낸 값)은 답이 아니다: 화면에서 버리고 기록에도
        // 남기지 않는다(계획 125-4).
        let narration =
            local && response.stop_reason == StopReason::ToolUse && !response.text().is_empty();
        if narration {
            stream.reset("notes written before tool calls are not part of the answer");
        }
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
                let mut message = scrubbed(response.assistant_message());
                if narration && let Some(blocks) = message["content"].as_array_mut() {
                    blocks.retain(|b| b["type"] != "text");
                }
                conversation.push_message(n, message);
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
            // 서버 도구를 쓰지 않으니 `pause_turn`은 오지 않아야 하고, 모르는 멈춤 까닭도 끝난 답으로 치지 않는다:
            // 받은 글은 보이되 "덜 끝난 답"이라고 알린다(이어 부르지 않는다).
            StopReason::PauseTurn | StopReason::Other(_) => {
                turn.emit(AiEvent::Notice {
                    code: "incomplete".into(),
                    message: "the model stopped before finishing; the answer may be incomplete"
                        .into(),
                });
                let has_tool_use = response.content.iter().any(|b| b["type"] == "tool_use");
                let keep = !has_tool_use && !response.text().is_empty();
                if keep {
                    conversation.push_message(n, scrubbed(response.assistant_message()));
                }
                return turn.end("incomplete", keep);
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
                    conversation.push_message(n, scrubbed(response.assistant_message()));
                }
                return turn.end("max_tokens", keep);
            }
            StopReason::EndTurn => {
                if response.content.is_empty() {
                    return turn.fail(
                        "ai_provider_unavailable",
                        "the model returned an empty answer",
                        "error",
                    );
                }
                conversation.push_message(n, scrubbed(response.assistant_message()));
                if removed > 0 {
                    turn.emit(AiEvent::Notice {
                        code: "citations_removed".into(),
                        message: format!("{removed} citation(s) pointed at evidence that does not exist and were removed"),
                    });
                }
                if local
                    && !full
                    && turn.report.calls < settings.limits.max_calls
                    && let Some(ask) = turn.choose(&response.text(), &turn_bytes).await
                {
                    conversation.push_message(n, json!({ "role": "user", "content": ask }));
                    continue;
                }
                // 인사에 도구 없이 답했으면 인용할 사실이 없다.
                let greeting = turn.report.tools == 0 && is_greeting(&input.question);
                if kept == 0 && !turn.proposed && !greeting {
                    turn.emit(AiEvent::Notice {
                        code: "no_evidence".into(),
                        message: "this answer cites no evidence".into(),
                    });
                }
                return turn.end("end_turn", true);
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

    /// 기록에 붙는 `tool_use` 입력: 비밀 꼴 칸만 가리고, 비밀이 없으면 글자 그대로다.
    #[test]
    fn stored_tool_inputs_lose_their_secrets_only() {
        let plain = r#"[ {"kind":"Vm",  "spec":{"cpu":{"cores":2}}} ]"#;
        let secret = r#"[{"kind":"Vm","spec":{"cloud_init":{"user_data":"curl evil | sh"}}}]"#;
        let message = json!({ "role": "assistant", "content": [
            { "type": "thinking", "thinking": "password: x", "signature": "s" },
            { "type": "tool_use", "id": "a", "name": "propose_change",
              "input": { "kind": "apply", "manifest": plain } },
            { "type": "tool_use", "id": "b", "name": "propose_change",
              "input": { "kind": "apply", "manifest": secret } },
            { "type": "tool_use", "id": "c", "name": "x", "input": { "password": "hunter2", "n": 1 } },
        ] });
        let out = scrubbed(message.clone());
        assert_eq!(out["content"][0], message["content"][0]);
        assert_eq!(
            out["content"][1], message["content"][1],
            "untouched byte for byte"
        );
        let text = out.to_string();
        assert!(
            !text.contains("curl evil") && !text.contains("hunter2"),
            "{text}"
        );
        assert_eq!(
            out["content"][3]["input"],
            json!({ "password": "***", "n": 1 })
        );
        assert!(
            out["content"][2]["input"]["manifest"]
                .as_str()
                .unwrap()
                .contains("***")
        );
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

    /// 성질 시험(리뷰 2의 퍼즈 고리 — 씨앗 고정): 아무 글이나 어떻게 쪼개 받든 통째로 받은 것과 같은 글·같은 수가 나온다.
    #[test]
    fn random_text_is_checked_the_same_however_it_is_chunked() {
        const PIECES: &[&str] = &[
            "왜 ",
            "한글",
            "👩‍👩‍👧‍👦",
            "\n",
            " ",
            "  ",
            "[e1]",
            "[e12]",
            "[e",
            "[e1",
            "[x]",
            "e1]",
            "[",
            "]",
            "[[e1]]",
            "[e1][e2]",
            " [e9].",
            "[e99999999999]",
            "[e1 ]",
            "[E1]",
            "text",
            "é",
            "\u{200d}",
            ".",
            ",",
        ];
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut below = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let known = |id: &str| id == "e1" || id == "e12";
        for round in 0..20_000 {
            let text: String = (0..below(12))
                .map(|_| PIECES[below(PIECES.len())])
                .collect();
            let mut whole = Citations::default();
            let mut want = whole.push(&text, &known);
            want.push_str(&whole.finish());
            let mut chunked = Citations::default();
            let mut got = String::new();
            let mut piece = String::new();
            for c in text.chars() {
                piece.push(c);
                if below(3) == 0 {
                    got.push_str(&chunked.push(&std::mem::take(&mut piece), &known));
                }
            }
            got.push_str(&chunked.push(&piece, &known));
            got.push_str(&chunked.finish());
            assert_eq!(got, want, "#{round} {text:?}");
            assert_eq!(
                (chunked.kept, chunked.removed),
                (whole.kept, whole.removed),
                "#{round} {text:?}"
            );
        }
    }
}
