//! AI 운영 도우미(계획 84 §8.2): `ask "…"`는 질문을 보내고(`POST /ai/conversations` 또는 `…/messages`) 그 차례의 흐름
//! (SSE `…/stream`)을 `turn_end`까지 읽어 답·근거 목록·제안 카드를 낸다. `ai …`는 대화(`list`·`show`·`sent`·`rm`),
//! 제안(`proposal show`·`approve`·`reject`), 사용량(`usage`), 설정(`settings show|set|test` — admin)을 다룬다.
//!
//! - **흐름**: 끊기면 `Last-Event-ID`로 다시 잇는다. `notice` `stream_reset`을 받으면 마지막 `usage`(없으면
//!   `turn_start`) 뒤의 `text`·`progress`를 버린다 — 그래서 글은 `usage`에서만 굳히고 그때 낸다.
//! - **제안 카드**는 서버의 미리 보기(`preview`)와 서버가 만든 요청만 보인다. 모델의 글은 들어가지 않는다.
//! - **모델·도구에서 온 글은 믿지 않는다**: 내기 전에 터미널 제어 문자·이스케이프 열을 뺀다([`clean`]).
//! - **API 키**는 표준 입력이나 파일로만 받는다(명령줄 인자로는 받지 않고, 내지도 않는다).

use std::collections::HashMap;
use std::future::Future;
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use futures_util::StreamExt;
use reqwest::Method;
use serde_json::{Map, Value, json};

use crate::alerts::{PREVIEW_HEADERS, ms_time, preview_row};
use crate::cli::{HA_PREVIEW_HEADERS, ha_preview_row};
use crate::client::{ApiError, Client, NotLoggedIn, failure, seg};
use crate::declarative::{Exit, print_plan, summary};
use crate::output::{cell, table};
use crate::simulate::{print_step, readiness_line};

/// 흐름이 `turn_end` 없이 끊겼을 때 잇달아 다시 잇는 횟수
const RECONNECTS: u32 = 5;
/// 이만큼 아무것도(keep-alive도) 오지 않으면 다시 잇는다.
const IDLE: Duration = Duration::from_secs(60);
/// SSE 한 줄(과 이벤트 하나의 `data` 합)의 최대 바이트. 넘으면 흐름을 버린다(끝없는 줄로 메모리를 채우지 못하게).
const MAX_SSE_LINE: usize = 1 << 20;
/// 차례 하나를 기다리는 시한: 서버의 차례 시한(300초)보다 조금 길다. 넘으면 질문을 멈추고 실패한다.
const TURN_DEADLINE: Duration = Duration::from_secs(330);

// ---- 믿지 않는 글 ----

type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;

fn skip_while(chars: &mut Chars, range: std::ops::RangeInclusive<char>) {
    while chars.next_if(|c| range.contains(c)).is_some() {}
}

/// CSI의 나머지(인자·중간 바이트·끝 바이트)
fn skip_csi(chars: &mut Chars) {
    skip_while(chars, '\u{30}'..='\u{3f}');
    skip_while(chars, '\u{20}'..='\u{2f}');
    chars.next_if(|c| ('\u{40}'..='\u{7e}').contains(c));
}

/// OSC·DCS 같은 문자열 열의 나머지: BEL이나 ST까지. 닫히지 않았으면 줄 끝에서 멈춘다(뒤의 글을 다 삼키지 않게).
fn skip_string(chars: &mut Chars) {
    while let Some(c) = chars.next_if(|c| *c != '\n') {
        match c {
            '\u{07}' | '\u{9c}' => return,
            '\u{1b}' => {
                chars.next_if_eq(&'\\');
                return;
            }
            _ => {}
        }
    }
}

/// 터미널 제어 문자·이스케이프 열(CSI·OSC·DCS, C1 포함)과 보이지 않게 글을 바꾸는 문자를 뺀다 — 글 방향 표시·뒤집기
/// (U+200E·U+200F·U+061C·U+202A–U+202E·U+2066–U+2069), 폭 없는 문자(U+200B–U+200D·U+2060·U+FEFF), 줄·문단 나눔
/// (U+2028·U+2029), 태그 문자(U+E0000–U+E007F). 줄바꿈과 탭은 둔다.
pub(crate) fn clean(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.peek() {
                Some('[') => {
                    chars.next();
                    skip_csi(&mut chars);
                }
                Some(']' | 'P' | 'X' | '^' | '_') => {
                    chars.next();
                    skip_string(&mut chars);
                }
                _ => {
                    skip_while(&mut chars, '\u{20}'..='\u{2f}');
                    chars.next_if(|c| ('\u{30}'..='\u{7e}').contains(c));
                }
            },
            '\u{9b}' => skip_csi(&mut chars),
            '\u{90}' | '\u{98}' | '\u{9d}' | '\u{9e}' | '\u{9f}' => skip_string(&mut chars),
            '\n' | '\t' => out.push(c),
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {}
            '\u{200b}'..='\u{200f}' | '\u{061c}' | '\u{2060}' | '\u{feff}' => {}
            '\u{2028}' | '\u{2029}' | '\u{e0000}'..='\u{e007f}' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// [`clean`]을 하고 한 줄로(표의 칸·한 줄 문구)
pub(crate) fn clean_line(s: &str) -> String {
    clean(s).replace(['\n', '\t'], " ")
}

/// JSON 안의 모든 글(키 포함)을 [`clean_line`]으로
pub(crate) fn clean_value(v: &Value) -> Value {
    match v {
        Value::String(s) => Value::String(clean_line(s)),
        Value::Array(a) => Value::Array(a.iter().map(clean_value).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (clean_line(k), clean_value(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// 값의 글 칸을 한 줄로 깨끗이
fn text(v: &Value) -> String {
    clean_line(&cell(v))
}

/// JSON 출력. serde_json은 U+0000–U+001F만 `\u`로 쓰므로 DEL과 C1 제어 문자(U+007F–U+009F)도 `\u`로 쓴다 — 값은
/// 그대로이고 터미널은 제어 문자를 받지 않는다.
fn print_json(out: &mut dyn Write, v: &Value) -> std::io::Result<()> {
    let mut safe = String::new();
    for c in serde_json::to_string_pretty(v).unwrap().chars() {
        if ('\u{7f}'..='\u{9f}').contains(&c) {
            safe.push_str(&format!("\\u{:04x}", c as u32));
        } else {
            safe.push(c);
        }
    }
    writeln!(out, "{safe}")
}

// ---- 오류를 사람이 할 일로 ----

fn wait_text(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs} s"),
        60..3600 => format!("{} min", secs.div_ceil(60)),
        _ => format!("{} h", secs.div_ceil(3600)),
    }
}

/// 도우미 끝점의 오류 코드를 사람이 할 일로 푼다. 모르는 코드는 그대로 두되, 서버에서 온 글(문구·코드·JSON이 아닌
/// 몸)은 모두 [`clean_line`]을 거친다.
fn explain(e: anyhow::Error) -> anyhow::Error {
    let Some(api) = e.downcast_ref::<ApiError>() else {
        // 우리가 만든 오류(끝 코드·로그인 안내)는 그대로, 그 밖(상태와 몸 그대로인 실패·연결 오류)은 깨끗이.
        if e.is::<Exit>() || e.is::<NotLoggedIn>() {
            return e;
        }
        return anyhow!("{}", clean_line(&format!("{e:#}")));
    };
    let message = clean_line(&api.message);
    let code = clean_line(&api.code);
    let wait = api
        .retry_after
        .map(|secs| format!("; try again in about {}", wait_text(secs)))
        .unwrap_or_default();
    let said = match api.code.as_str() {
        "ai_disabled" => {
            "the AI assistant is turned off; an administrator can turn it on with `orbivisorctl ai settings set --enable`".to_string()
        }
        "cluster_upgrading" => format!(
            "the AI assistant needs every node on a version that supports it; finish the cluster upgrade first ({message})"
        ),
        "ai_not_configured" => format!(
            "the AI assistant is not set up yet ({message}); an administrator can store the key with `orbivisorctl ai settings set --api-key-stdin`"
        ),
        "ai_budget" => format!("the assistant's token budget is used up: {message}{wait}"),
        "ai_busy" => format!("the assistant is busy: {message}{wait}"),
        "ai_conversation_full" | "ai_settings_changed" => format!(
            "{message}; ask without --continue or --last to start a new conversation"
        ),
        "proposal_stale" => format!("{message}; see it with `orbivisorctl ai proposal show`"),
        "proposal_expired" => format!("{message}; ask the assistant again for a new proposal"),
        "proposal_busy" => format!("{message}; try again in a moment"),
        "ai_too_many_conversations" => format!(
            "{message}; remove old ones with `orbivisorctl ai rm` (list them with `orbivisorctl ai list`)"
        ),
        _ if api.retry_after.is_some() => format!("{message}{wait}"),
        // 타입은 지킨다(부른 쪽이 코드·`details`를 본다) — 글만 깨끗이.
        _ => {
            return ApiError {
                code,
                message,
                details: api.details.clone(),
                retry_after: api.retry_after,
            }
            .into();
        }
    };
    anyhow!("{said} ({code})")
}

/// 흐름의 `error` 이벤트를 한 줄로(공급자 오류는 무엇이 틀렸는지 풀어서)
fn turn_error(code: &str, message: &str) -> String {
    let message = clean_line(message);
    let code = clean_line(code);
    match code.as_str() {
        "ai_provider_auth" => format!(
            "the assistant's provider refused the API key or its permissions: {message} ({code}); an administrator can check with `orbivisorctl ai settings test`"
        ),
        "ai_provider_request" => format!(
            "the assistant's provider rejected the request (address, model or request shape): {message} ({code}); an administrator can check with `orbivisorctl ai settings test`"
        ),
        "ai_provider_unavailable" => format!(
            "the assistant's provider could not be reached or is overloaded: {message} ({code}); try again later"
        ),
        _ => format!("{message} ({code})"),
    }
}

// ---- SSE ----

/// SSE 이벤트 하나(`id:`와 `data:` — 이벤트 이름은 `data`의 `type`과 같아 읽지 않는다)
#[derive(Debug, PartialEq, Eq)]
struct SseEvent {
    id: Option<u64>,
    data: String,
}

/// 바이트 조각을 SSE 이벤트로(조각 경계는 아무 데나 — 여러 바이트 글자 한가운데도)
#[derive(Default)]
struct SseParser {
    buf: Vec<u8>,
    id: Option<u64>,
    data: Vec<String>,
}

impl SseParser {
    /// 조각을 먹고 끝난 이벤트들을 돌려준다. 한 줄이나 이벤트 하나의 `data`가 [`MAX_SSE_LINE`]을 넘으면 오류다.
    fn push(&mut self, chunk: &[u8]) -> anyhow::Result<Vec<SseEvent>> {
        let too_long = || {
            anyhow!(
                "the answer stream sent a line longer than {} KiB; giving up on it",
                MAX_SSE_LINE >> 10
            )
        };
        let mut events = Vec::new();
        let mut rest = chunk;
        while !rest.is_empty() {
            // 줄 끝까지만 버퍼에 넣는다 — 줄바꿈 없는 큰 조각이 버퍼를 상한 너머로 키우지 못한다.
            let Some(end) = rest.iter().position(|b| *b == b'\n') else {
                if self.buf.len() + rest.len() > MAX_SSE_LINE {
                    return Err(too_long());
                }
                self.buf.extend_from_slice(rest);
                break;
            };
            if self.buf.len() + end > MAX_SSE_LINE {
                return Err(too_long());
            }
            self.buf.extend_from_slice(&rest[..=end]);
            rest = &rest[end + 1..];
            let raw = std::mem::take(&mut self.buf);
            let line = String::from_utf8_lossy(&raw);
            let line = line.trim_end_matches(['\n', '\r']);
            if line.is_empty() {
                let id = self.id.take();
                if !self.data.is_empty() {
                    events.push(SseEvent {
                        id,
                        data: std::mem::take(&mut self.data).join("\n"),
                    });
                }
                continue;
            }
            let (field, value) = line.split_once(':').unwrap_or((line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "id" => self.id = value.parse().ok(),
                "data" => {
                    let held: usize = self.data.iter().map(|d| d.len() + 1).sum();
                    if held + value.len() > MAX_SSE_LINE {
                        return Err(too_long());
                    }
                    self.data.push(value.to_string());
                }
                _ => {}
            }
        }
        Ok(events)
    }
}

// ---- 차례 ----

const USAGE_FIELDS: [&str; 4] = [
    "input_tokens",
    "cache_creation_input_tokens",
    "cache_read_input_tokens",
    "output_tokens",
];

/// 차례 하나의 이벤트열을 줄인 것(흐름과 `ai show`가 같이 쓴다)
#[derive(Default)]
struct Turn {
    question: String,
    /// 굳힌 답(`usage`·`turn_end`에서 굳힌다)
    answer: String,
    /// 마지막 `usage` 뒤의 답 조각·생각 요약 — `stream_reset`이면 버린다.
    pending: String,
    thinking: String,
    /// 도구 호출 id → 도구 이름
    tools: HashMap<String, String>,
    evidence: Vec<Value>,
    proposals: Vec<Value>,
    notices: Vec<(String, String)>,
    usage: [u64; 4],
    error: Option<(String, String)>,
    stop: Option<String>,
}

impl Turn {
    /// `pending`·`thinking`을 굳힌다. 돌려주는 것은 진행 줄(생각 요약).
    fn commit(&mut self) -> Vec<String> {
        self.answer.push_str(&std::mem::take(&mut self.pending));
        clean(&std::mem::take(&mut self.thinking))
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| format!("… {l}"))
            .collect()
    }

    /// 이벤트 하나를 먹는다. 돌려주는 것은 표준 오류에 보일 진행 줄(깨끗이 한 것).
    fn apply(&mut self, e: &Value) -> Vec<String> {
        let str_of = |key: &str| e[key].as_str().unwrap_or_default();
        match str_of("type") {
            "user" => self.question = str_of("text").to_string(),
            "progress" => self.thinking.push_str(str_of("text")),
            "text" => self.pending.push_str(str_of("text")),
            "tool_call" => {
                let tool = clean_line(str_of("tool"));
                let line = format!("- {tool} {}", clean_line(str_of("summary")));
                self.tools.insert(str_of("id").to_string(), tool);
                return vec![line];
            }
            "tool_result" if str_of("status") != "ok" => {
                let tool = self.tools.get(str_of("id")).map_or("tool", String::as_str);
                return vec![format!(
                    "  {tool}: {}",
                    clean_line(str_of("status")).replace('_', " ")
                )];
            }
            "evidence" => self.evidence.push(e["evidence"].clone()),
            "proposal" => self.proposals.push(e["proposal"].clone()),
            "proposal_update" => {
                let new = &e["proposal"];
                if let Some(old) = self.proposals.iter_mut().find(|p| p["id"] == new["id"]) {
                    *old = new.clone();
                }
            }
            "notice" if str_of("code") == "stream_reset" => {
                self.pending.clear();
                self.thinking.clear();
                return vec![format!(
                    "(starting over: {})",
                    clean_line(str_of("message"))
                )];
            }
            "notice" => self
                .notices
                .push((str_of("code").to_string(), str_of("message").to_string())),
            "usage" => {
                for (sum, field) in self.usage.iter_mut().zip(USAGE_FIELDS) {
                    *sum += e["usage"][field].as_u64().unwrap_or(0);
                }
                return self.commit();
            }
            "error" => {
                self.error = Some((str_of("code").to_string(), str_of("message").to_string()));
            }
            "turn_end" => {
                self.stop = Some(str_of("stop_reason").to_string());
                return self.commit();
            }
            _ => {}
        }
        Vec::new()
    }

    /// 답을 얻지 못한 차례는 오류다(끝 코드 1).
    fn outcome(&self) -> anyhow::Result<()> {
        if let Some((code, message)) = &self.error {
            bail!("{}", turn_error(code, message));
        }
        match self.stop.as_deref() {
            Some("refusal") => {
                let why = self.notices.iter().find(|(code, _)| code == "refusal");
                bail!(
                    "{}",
                    why.map_or_else(
                        || "the model declined to handle this request".to_string(),
                        |(_, message)| clean_line(message),
                    )
                )
            }
            Some("cancelled") => bail!("the question was cancelled"),
            Some(stop @ ("error" | "timeout" | "interrupted" | "session_ended" | "budget")) => {
                bail!("the question ended without an answer ({stop})")
            }
            // 잘린 답·끝나지 않은 답은 (낸 데까지는 보이고) 실패다 — 스크립트가 반쪽 답을 온전한 답으로 읽지 않게.
            Some("max_tokens") => bail!(
                "the answer was cut off at the output limit (max_tokens); what was written so far is shown — ask a narrower question or continue the conversation"
            ),
            Some("incomplete") => bail!(
                "the model stopped before finishing its answer (incomplete); what was written so far is shown — ask again"
            ),
            _ => Ok(()),
        }
    }

    fn json(&self, conversation: &str, turn: u64) -> Value {
        let mut v = json!({
            "conversation": conversation,
            "turn": turn,
            "stop_reason": self.stop,
            "answer": self.answer,
            "evidence": self.evidence,
            "proposals": self.proposals,
            "notices": self.notices.iter()
                .map(|(code, message)| json!({ "code": code, "message": message }))
                .collect::<Vec<_>>(),
            "usage": USAGE_FIELDS.iter().zip(self.usage)
                .map(|(k, n)| (k.to_string(), json!(n)))
                .collect::<Map<_, _>>(),
        });
        if let Some((code, message)) = &self.error {
            v["error"] = json!({ "code": code, "message": message });
        }
        v
    }

    /// 답 → 근거 목록(링크) → 제안 카드 → 알림. `base`는 근거 링크의 앞(서버 주소). 낸 것이 있으면 참.
    fn print(&self, out: &mut dyn Write, base: &str) -> anyhow::Result<bool> {
        let mut first = true;
        let mut gap = |out: &mut dyn Write| -> std::io::Result<()> {
            if !std::mem::take(&mut first) {
                writeln!(out)?;
            }
            Ok(())
        };
        let answer = clean(&self.answer);
        if !answer.trim().is_empty() {
            gap(out)?;
            writeln!(out, "{}", answer.trim())?;
        }
        if !self.evidence.is_empty() {
            gap(out)?;
            writeln!(out, "Evidence:")?;
            for e in &self.evidence {
                let href = text(&e["href"]);
                // 근거 링크는 서버가 만든 같은 출처 상대 경로다.
                let link = if href.starts_with('/') && !href.starts_with("//") {
                    format!("{base}{href}")
                } else {
                    href
                };
                writeln!(
                    out,
                    "  [{}] {} → {link}",
                    text(&e["id"]),
                    evidence_label(e, korean())
                )?;
            }
        }
        for p in &self.proposals {
            gap(out)?;
            print_card(out, p)?;
        }
        // 거절의 까닭은 오류 줄로 나간다.
        let notes: Vec<&(String, String)> = self
            .notices
            .iter()
            .filter(|(code, _)| code != "refusal")
            .collect();
        if !notes.is_empty() {
            gap(out)?;
            for (_, message) in notes {
                writeln!(out, "note: {}", clean_line(message))?;
            }
        }
        Ok(!first)
    }
}

// ---- 제안 카드 ----

/// 계획(`apply`·`history_restore`)의 막힌 단계 수
fn blocked_steps(preview: &Value) -> u64 {
    summary(preview)[4]
}

/// 제안이 막힌 까닭(서버 미리 보기에서)
fn blocked_reason(p: &Value) -> String {
    let error = &p["preview"]["error"];
    if error.is_object() {
        return format!("{} ({})", text(&error["message"]), text(&error["code"]));
    }
    match blocked_steps(&p["preview"]) {
        0 => "the server preview is blocked".into(),
        n => format!("{n} step(s) of the plan are blocked (see the preview)"),
    }
}

/// 제안이 하려는 일 한 줄(서버가 정한 종류·대상·동작에서)
fn card_title(p: &Value) -> String {
    let target = cell(&p["target"]);
    match p["kind"].as_str() {
        Some("apply") => "apply manifests".into(),
        Some("history_restore") => format!(
            "restore {target} to revision {}",
            cell(&p["request"]["body"]["revision"])
        ),
        Some("vm_action") => format!("{} VM {target}", cell(&p["action"])),
        Some("node_drain") => format!("drain node {target}"),
        Some("create_draft") => format!(
            "draft to create {} {}",
            cell(&p["resource"]),
            cell(&p["request"]["body"]["name"])
        ),
        _ => cell(&p["kind"]),
    }
}

/// 서버 경고(`AiWarning.code`)의 한국어 글. `{이름}`에는 `params`의 값, `{message}`에는 서버의 영어 문구가 들어간다
/// (웹 `assistant/i18n/ko.json`의 `assistant.warning`과 같은 글).
const WARNINGS_KO: &[(&str, &str)] = &[
    (
        "vm_force_stop",
        "VM을 즉시 강제 정지합니다(전원을 뽑는 것과 같음). 게스트에서 저장하지 않은 데이터는 손실됩니다.",
    ),
    (
        "vm_shutdown",
        "VM을 정지합니다. 다시 시작할 때까지 정지 상태로 유지됩니다.",
    ),
    (
        "vm_reboot",
        "VM을 재시작합니다. 재시작하는 동안 사용할 수 없습니다.",
    ),
    (
        "node_drain",
        "노드를 유지보수 상태로 전환하고 해당 노드의 모든 VM을 마이그레이션하거나 정지합니다.",
    ),
    (
        "folder_changes",
        "{object}: 폴더가 변경됩니다 — 상속되는 권한과 할당량도 함께 변경됩니다.",
    ),
    (
        "folder_inherit",
        "{object}: 폴더 {folder}에 생성되며 해당 폴더의 권한과 할당량을 상속합니다.",
    ),
    (
        "hardware_running",
        "{object}: 실행 중인 VM의 하드웨어를 변경합니다(즉시 핫플러그하거나 다음 재시작 시 적용).",
    ),
    (
        "vm_state_stopped",
        "{object}: `state: stopped` — VM이 실행 중이면 정지됩니다.",
    ),
    ("vm_power_changes", "{object}: 전원 상태가 변경됩니다."),
    (
        "folder_quota",
        "{object}: 폴더 할당량이 변경됩니다 — 이 폴더 아래의 모든 항목에 해당 한도가 적용됩니다.",
    ),
    ("backup_keep", "{object}: 백업 보존(`keep`)이 변경됩니다."),
    (
        "backup_keep_fewer",
        "{object}: 백업 보존(`keep`)이 변경됩니다 — 다음 실행 시 오래된 백업이 삭제될 수 있습니다.",
    ),
    (
        "backup_disabled",
        "{object}: 작업을 비활성화합니다 — 예약 백업이 중지됩니다.",
    ),
    (
        "backup_target",
        "{object}: `{field}`이(가) 변경됩니다 — 백업을 보관하거나 복사하는 위치가 변경됩니다.",
    ),
    (
        "ha_check_acts",
        "{object}: 이 검사가 실패하면 클러스터가 {effect} — 관찰 모드가 아닙니다.",
    ),
    (
        "ha_check_observe_off",
        "{object}: 관찰 모드를 비활성화합니다 — 실패를 기록만 하지 않고 실제로 조치합니다.",
    ),
    (
        "already_in_state",
        "VM이 이미 {power} 상태로 설정되어 있습니다. 이 동작으로 변경되는 내용은 없습니다.",
    ),
    (
        "ha_not_restarted",
        "HA VM입니다: 의도적으로 정지한 VM은 HA가 재시작하지 않습니다.",
    ),
    (
        "force_stop_data_loss",
        "강제 정지는 게스트 종료를 기다리지 않습니다. 게스트에서 저장하지 않은 데이터는 손실됩니다.",
    ),
    (
        "placement_rules_overridden",
        "강제 이동은 배치 규칙을 무시합니다: {rules}",
    ),
    (
        "cpu_differs",
        "대상 노드에 게스트가 사용 중일 수 있는 CPU 기능이 없습니다: {flags}",
    ),
    (
        "sim_drain_local_disks",
        "비우기 미리 보기는 로컬 풀에 디스크가 있는 VM의 스냅샷과 스토리지 마이그레이션 지원 여부를 확인하지 않습니다.",
    ),
    (
        "sim_failed_nodes",
        "장애 노드는 클러스터 상태를 기준으로 시뮬레이션합니다: 수신 노드는 온라인 HA 노드이고(리스는 확인하지 않음), HA 상태 검사는 적용하지 않으며, 동시 시작 한도는 시작을 지연시킬 뿐입니다.",
    ),
];

/// 근거 이름(`AiEvidence.code`)의 한국어 글. `{이름}`에는 `params`의 값이 들어간다(웹 `assistant/i18n/ko.json`의
/// `assistant.evidence.label`과 같은 글).
const EVIDENCE_KO: &[(&str, &str)] = &[
    ("overview", "클러스터 개요"),
    ("inventory_search", "인벤토리 검색"),
    ("object", "{kind} {name}"),
    ("metrics", "{kind} {name} 지표"),
    ("top_vms", "지금 {sort} 상위 VM"),
    ("alerts", "활성 경보"),
    ("alert_history", "경보 이력"),
    ("task", "작업 {id}"),
    ("tasks", "작업"),
    ("audit", "감사 로그"),
    ("forecast", "용량 예측"),
    ("ha_readiness", "HA 대비(N+1)"),
    ("simulation", "시뮬레이션"),
    ("placement", "배치 추천"),
    ("physical_topology", "물리 구성도"),
    ("network_topology", "네트워크 구성도"),
    ("numa", "노드 {node} NUMA 구성"),
    ("hardware", "노드 {node} 하드웨어 상태"),
    ("flows", "기록된 흐름"),
    ("rule_hits", "보안 그룹 {group} 규칙 적중 수"),
    ("change", "{kind} {name}의 변경 {revision}"),
    ("history", "{kind} {name} 설정 이력"),
    ("config_history", "설정 이력"),
    ("backups", "백업"),
    ("backup_jobs", "백업 작업"),
    ("dr_plans", "DR 계획"),
    ("dr_report", "DR 계획 {plan} 보고서"),
    ("diagnose", "{kind} {name} 진단"),
    ("node_logs", "노드 {node} 로그({source})"),
    ("vm_logs", "VM {vm} QEMU 로그"),
];

/// 근거 하나의 이름: 한국어 터미널이면 아는 `code`를 한국어로(값은 `params` — 객체 종류·정렬은 낱말로), 그 밖에는
/// (영어 터미널·모르는 `code`·옛 서버의 근거·값이 모자람) 서버의 영어 이름(`label`)이다.
fn evidence_label(e: &Value, korean: bool) -> String {
    let template = EVIDENCE_KO
        .iter()
        .find(|(code, _)| korean && e["code"] == *code)
        .map(|(_, text)| *text);
    let Some(template) = template else {
        return text(&e["label"]);
    };
    let mut out = template.to_string();
    for (name, value) in e["params"].as_object().into_iter().flatten() {
        let value = value.as_str().unwrap_or_default();
        let word = match (
            name.as_str(),
            value.to_ascii_lowercase().replace('_', "").as_str(),
        ) {
            ("kind", "vm") => "VM",
            ("kind", "node") => "노드",
            ("kind", "storagepool") => "스토리지 풀",
            ("kind", "network") => "네트워크",
            ("kind", "hagroup") => "HA 그룹",
            ("sort", "cpu") => "CPU",
            ("sort", "memory") => "메모리",
            ("sort", "diskio") => "디스크 I/O",
            ("sort", "network") => "네트워크",
            _ => value,
        };
        out = out.replace(&format!("{{{name}}}"), word);
    }
    if out.contains('{') {
        return text(&e["label"]);
    }
    clean_line(&out)
}

/// 터미널이 한국어인가(`LC_ALL`·`LC_MESSAGES`·`LANG` 중 처음 정해진 것이 `ko`로 시작). 시험은 돌리는 사람의 로캘을 보지
/// 않는다(출력 고정 표가 영어다 — 한국어 글은 [`warning_text`]를 바로 부르는 시험이 본다).
fn korean() -> bool {
    !cfg!(test)
        && ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .filter_map(|name| std::env::var(name).ok())
            .find(|value| !value.is_empty())
            .is_some_and(|value| value.starts_with("ko"))
}

/// 서버가 쓴 경고·덧말 하나(`{code, params, message}`)의 글: 한국어 터미널이면 아는 `code`를 한국어로(값은 `params`), 그
/// 밖에는(영어 터미널·모르는 `code`·옛 서버의 글 한 줄) 서버의 영어 문구다. 값은 부른 쪽이 이미 깨끗이 했다.
fn warning_text(w: &Value, korean: bool) -> String {
    let Some(message) = w["message"].as_str() else {
        return cell(w);
    };
    let template = WARNINGS_KO
        .iter()
        .find(|(code, _)| korean && w["code"] == *code)
        .map(|(_, text)| *text);
    let Some(template) = template else {
        return message.to_string();
    };
    let mut out = template.replace("{message}", message);
    for (name, value) in w["params"].as_object().into_iter().flatten() {
        let value = value.as_str().unwrap_or_default();
        let value = match (name.as_str(), value) {
            ("power", "running") => "실행",
            ("power", "stopped") => "정지",
            ("effect", effect) => match effect {
                "migrate" => "노드의 HA VM을 라이브 마이그레이션합니다",
                "restart_elsewhere" => "노드의 HA VM을 강제 정지하고 다른 노드에서 시작합니다",
                "fence" => "노드의 전원을 끕니다(강제 차단)",
                other => other,
            },
            (_, value) => value,
        };
        out = out.replace(&format!("{{{name}}}"), value);
    }
    // 글에 넣을 값이 모자라면(옛 서버) 서버의 영어 문구
    if out.contains('{') {
        return message.to_string();
    }
    out
}

/// 서버 미리 보기의 몸(종류마다)
fn card_preview(out: &mut dyn Write, p: &Value) -> anyhow::Result<()> {
    let preview = &p["preview"];
    if preview["error"].is_object() {
        writeln!(out, "blocked: {}", blocked_reason(p))?;
        return Ok(());
    }
    let warnings = |out: &mut dyn Write, word: &str| -> std::io::Result<()> {
        for w in preview["warnings"].as_array().into_iter().flatten() {
            writeln!(out, "{word}: {}", warning_text(w, korean()))?;
        }
        Ok(())
    };
    match p["kind"].as_str() {
        Some("apply" | "history_restore") => {
            print_plan(out, preview)?;
            // 경보 규칙·HA 검사 문서가 있으면 지금 울릴 대상
            for extra in preview["extra"].as_array().into_iter().flatten() {
                writeln!(
                    out,
                    "would fire now — {} {}:",
                    cell(&extra["kind"]),
                    cell(&extra["name"])
                )?;
                let firing = &extra["firing"];
                if let Some(error) = extra["error"].as_str() {
                    writeln!(out, "(cannot tell: {error})")?;
                } else if let Some(nodes) = firing["nodes"].as_array() {
                    let rows: Vec<Vec<String>> = nodes.iter().map(ha_preview_row).collect();
                    table(out, HA_PREVIEW_HEADERS, &rows)?;
                } else {
                    let rows: Vec<Vec<String>> = firing["subjects"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(preview_row)
                        .collect();
                    table(out, PREVIEW_HEADERS, &rows)?;
                }
            }
        }
        Some("vm_action") if preview["target"].is_string() => {
            writeln!(
                out,
                "VM {}: {} → {}",
                cell(&preview["vm"]),
                cell(&preview["source"]),
                cell(&preview["target"])
            )?;
            let checks: Vec<String> = preview["checks"]
                .as_array()
                .into_iter()
                .flatten()
                .map(cell)
                .collect();
            writeln!(out, "checks passed: {}", checks.join(", "))?;
            if let Some(n) = preview["disks_copied"].as_u64().filter(|n| *n > 0) {
                writeln!(out, "local disks to copy: {n}")?;
            }
            warnings(out, "warning")?;
        }
        Some("vm_action") => {
            writeln!(
                out,
                "VM {}: {}{}",
                cell(&preview["vm"]),
                cell(&preview["action"]),
                if preview["force"] == true {
                    " (force — does not wait for the guest)"
                } else {
                    ""
                }
            )?;
            writeln!(
                out,
                "power: {} → {} (phase {})",
                cell(&preview["power"]),
                cell(&preview["power_after"]),
                cell(&preview["phase"])
            )?;
            writeln!(out, "task: {}", cell(&preview["task"]))?;
            warnings(out, "warning")?;
        }
        Some("node_drain") => {
            for (i, step) in preview["steps"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                print_step(out, i + 1, step)?;
            }
            warnings(out, "note")?;
            if preview["readiness"].is_object() {
                readiness_line(out, &preview["readiness"])?;
            }
        }
        _ => writeln!(out, "{preview}")?,
    }
    Ok(())
}

/// 제안 카드. 서버의 미리 보기(dry run)와 서버가 만든 요청·상태만 보인다 — 모델의 글은 들어가지 않는다.
pub(crate) fn print_card(out: &mut dyn Write, proposal: &Value) -> anyhow::Result<()> {
    let p = &clean_value(proposal);
    let id = cell(&p["id"]);
    let state = p["state"].as_str().unwrap_or("?");
    let open = matches!(state, "pending" | "stale");
    let shown = match state {
        "stale" => "changed — review the new preview",
        other => other,
    };
    let expires = if open {
        format!(", expires {}", ms_time(&p["expires"]))
    } else {
        String::new()
    };
    writeln!(out, "Proposal {id}: {} [{shown}{expires}]", card_title(p))?;
    let mut body = Vec::new();
    // 서버가 요청과 미리 보기에서 계산한 경고(모델의 글이 아니다) — 미리 보기보다 먼저.
    for w in p["warnings"].as_array().into_iter().flatten() {
        writeln!(body, "WARNING: {}", warning_text(w, korean()))?;
    }
    card_preview(&mut body, p)?;
    let request = &p["request"];
    let query = request["query"]
        .as_str()
        .map_or_else(String::new, |q| format!("?{q}"));
    // 만들기 초안(CX-12)은 승인·실행이 없다 — 사람이 웹 작성기에서 채운 값을 보고 만든다
    let draft = p["kind"] == "create_draft";
    writeln!(
        body,
        "{}: {} /api/v1{}{query}",
        if draft { "creates" } else { "applies" },
        cell(&request["method"]),
        cell(&request["path"])
    )?;
    let result = &p["result"];
    match state {
        "applied" => match result["task"].as_str() {
            Some(task) => writeln!(body, "applied: task {task}")?,
            None => writeln!(body, "applied")?,
        },
        "failed" => writeln!(
            body,
            "failed: {} ({})",
            cell(&result["message"]),
            cell(&result["code"])
        )?,
        _ if open && p["blocked"] == true => {
            if !p["preview"]["error"].is_object() {
                writeln!(body, "blocked: {}", blocked_reason(p))?;
            }
            writeln!(body, "reject:  orbivisorctl ai reject {id}")?;
        }
        _ if open && draft => {
            writeln!(
                body,
                "open:    in the web composer (the assistant card's \"Open in composer\") — drafts are never approved"
            )?;
            writeln!(body, "reject:  orbivisorctl ai reject {id}")?;
        }
        _ if open => {
            writeln!(body, "approve: orbivisorctl ai approve {id}")?;
            writeln!(body, "reject:  orbivisorctl ai reject {id}")?;
        }
        _ => {}
    }
    for line in String::from_utf8_lossy(&body).lines() {
        writeln!(out, "  {line}")?;
    }
    Ok(())
}

// ---- ask ----

fn parse_context(s: &str) -> Result<(String, String), String> {
    match s.split_once('/') {
        Some((kind, name)) if !kind.is_empty() && !name.is_empty() => {
            Ok((kind.to_string(), name.to_string()))
        }
        _ => Err("expected KIND/NAME (for example vm/web-1)".into()),
    }
}

/// `ask`
#[derive(clap::Args, Debug)]
pub(crate) struct AskArgs {
    /// 질문("왜 vm-3이 느려?")
    pub question: String,
    /// 질문이 가리키는 객체(`vm/web-1`·`node/svc02`·`alert/…`)
    #[arg(long, value_name = "KIND/NAME", value_parser = parse_context)]
    pub context: Option<(String, String)>,
    /// 이 대화에 이어서 질문한다(`ai list`의 ID).
    #[arg(long = "continue", value_name = "ID", conflicts_with = "last")]
    pub continue_: Option<String>,
    /// 가장 최근 대화에 이어서 질문한다.
    #[arg(long)]
    pub last: bool,
    /// 완료 후 JSON 하나로 출력한다(답변·근거·제안·알림·사용량 — `-o json`과 같다).
    #[arg(long)]
    pub json: bool,
}

/// 진행 줄을 흐리게 쓴다.
fn show_progress(
    progress: &mut Option<&mut (dyn Write + Send)>,
    lines: &[String],
) -> std::io::Result<()> {
    if let Some(err) = progress {
        for line in lines {
            writeln!(err, "\x1b[2m{line}\x1b[0m")?;
        }
        err.flush()?;
    }
    Ok(())
}

/// 대화의 흐름을 읽어 `turn` 차례가 끝날 때까지 줄인다. 끊기면 `Last-Event-ID`로 다시 잇는다.
async fn follow(
    client: &Client,
    conversation: &str,
    turn: u64,
    mut progress: Option<&mut (dyn Write + Send)>,
) -> anyhow::Result<Turn> {
    let path = format!("/ai/conversations/{}/stream", seg(conversation));
    let mut state = Turn::default();
    let mut started = false;
    let mut last_seq: Option<u64> = None;
    let mut failures = 0;
    loop {
        let mut request = client
            .request(Method::GET, &path)
            .header(reqwest::header::ACCEPT, "text/event-stream");
        if let Some(seq) = last_seq {
            request = request.header("last-event-id", seq);
        }
        let mut parser = SseParser::default();
        match request.send().await {
            Ok(resp) if !resp.status().is_success() => {
                let (status, headers) = (resp.status(), resp.headers().clone());
                let body = resp.text().await.unwrap_or_default();
                let body = serde_json::from_str(&body).unwrap_or(Value::String(body));
                return Err(failure(status, &headers, &body));
            }
            Ok(resp) => {
                let mut bytes = resp.bytes_stream();
                while let Ok(Some(Ok(chunk))) = tokio::time::timeout(IDLE, bytes.next()).await {
                    for event in parser.push(&chunk)? {
                        failures = 0;
                        if event.id.is_some() {
                            last_seq = event.id;
                        }
                        let Ok(e) = serde_json::from_str::<Value>(&event.data) else {
                            continue;
                        };
                        if e["type"] == "turn_start" {
                            started = e["turn"].as_u64() == Some(turn);
                        }
                        if !started {
                            continue;
                        }
                        let lines = state.apply(&e);
                        show_progress(&mut progress, &lines)?;
                        if state.stop.is_some() {
                            return Ok(state);
                        }
                    }
                }
            }
            Err(_) => {}
        }
        failures += 1;
        if failures > RECONNECTS {
            let conversation = clean_line(conversation);
            bail!(
                "lost the answer stream of conversation {conversation}; see the answer with `orbivisorctl ai show {conversation}`"
            );
        }
        tokio::time::sleep(Duration::from_millis(200 * u64::from(failures))).await;
    }
}

/// 가장 최근에 고친 내 대화
async fn last_conversation(client: &Client) -> anyhow::Result<String> {
    let list = client.get("/ai/conversations").await.map_err(explain)?;
    list["conversations"][0]["id"]
        .as_str()
        .map(str::to_string)
        .context("you have no conversations yet; ask without --last")
}

/// 질문을 멈춘다(`…/cancel`). 돌려주는 것은 사람에게 보일 한 줄(깨끗이 한 것).
async fn cancel_turn(client: &Client, id: &str) -> String {
    let path = format!("/ai/conversations/{}/cancel", seg(id));
    let shown = clean_line(id);
    match client.send(client.request(Method::POST, &path)).await {
        Ok(v) if v["cancelled"] == true => "cancelled the question".to_string(),
        Ok(_) => {
            format!("the question had already finished; see it with `orbivisorctl ai show {shown}`")
        }
        Err(e) => format!(
            "cannot cancel the question: {}",
            clean_line(&format!("{:#}", explain(e)))
        ),
    }
}

/// `ask`: 질문을 보내고 그 차례의 흐름을 끝까지 읽어 낸다. `progress`는 진행 줄을 쓸 곳(표준 오류가 터미널일 때만),
/// `cancel`이 끝나면(Ctrl-C) 질문을 멈추고 130으로 끝낸다. [`TURN_DEADLINE`] 안에 끝나지 않으면 멈추고 실패한다.
pub(crate) async fn ask(
    client: &Client,
    args: AskArgs,
    json_out: bool,
    out: &mut (dyn Write + Send),
    progress: Option<&mut (dyn Write + Send)>,
    cancel: impl Future<Output = ()>,
) -> anyhow::Result<()> {
    ask_within(client, args, json_out, out, progress, cancel, TURN_DEADLINE).await
}

/// [`ask`]를 `deadline` 안에(시험이 시한을 줄인다)
async fn ask_within(
    client: &Client,
    args: AskArgs,
    json_out: bool,
    out: &mut (dyn Write + Send),
    progress: Option<&mut (dyn Write + Send)>,
    cancel: impl Future<Output = ()>,
    deadline: Duration,
) -> anyhow::Result<()> {
    let json_out = json_out || args.json;
    let target = match (args.continue_, args.last) {
        (Some(id), _) => Some(id),
        (None, true) => Some(last_conversation(client).await?),
        (None, false) => None,
    };
    let (path, key) = match &target {
        Some(id) => (format!("/ai/conversations/{}/messages", seg(id)), "text"),
        None => ("/ai/conversations".to_string(), "question"),
    };
    let mut body = json!({ key: args.question });
    if let Some((kind, name)) = args.context {
        body["context"] = json!({ "kind": kind, "name": name });
    }
    let accepted = client.post(&path, &body).await.map_err(explain)?;
    let id = accepted["id"]
        .as_str()
        .context("the server did not return a conversation id")?
        .to_string();
    let turn_no = accepted["turn"]
        .as_u64()
        .context("the server did not return a turn number")?;

    tokio::pin!(cancel);
    let turn = tokio::select! {
        biased;
        () = &mut cancel => {
            let message = cancel_turn(client, &id).await;
            return Err(Exit { code: 130, message: Some(message) }.into());
        }
        turn = tokio::time::timeout(deadline, follow(client, &id, turn_no, progress)) => match turn {
            Ok(turn) => turn.map_err(explain)?,
            Err(_) => {
                let cancelled = cancel_turn(client, &id).await;
                bail!(
                    "no answer after {}; gave up waiting ({cancelled}) — see the conversation with `orbivisorctl ai show {}`",
                    wait_text(deadline.as_secs()),
                    clean_line(&id)
                );
            }
        },
    };
    if json_out {
        print_json(out, &turn.json(&id, turn_no))?;
    } else {
        if turn.print(out, &client.base)? {
            writeln!(out)?;
        }
        writeln!(out, "conversation: {}", clean_line(&id))?;
    }
    turn.outcome()
}

// ---- ai ----

/// `ai`
#[derive(clap::Subcommand, Debug)]
pub(crate) enum AiCmd {
    /// 내 대화 목록(최근 수정순)
    List {
        /// admin: 모든 사용자의 대화(메타데이터만)
        #[arg(long, conflicts_with = "user")]
        all: bool,
        /// admin: 이 사용자의 대화(메타데이터만)
        #[arg(long)]
        user: Option<String>,
    },
    /// 대화 하나: 질문마다 답변·근거 목록·제안 카드
    Show { id: String },
    /// 이 대화에서 공급자에 실제로 보낸 요청 본문(마스킹 후 — API 키는 포함되지 않는다)
    Sent { id: String },
    /// 대화를 삭제한다(실행 중인 질문은 중지한다).
    Rm { id: String },
    /// 제안(계획 카드)
    Proposal {
        #[command(subcommand)]
        cmd: ProposalCmd,
    },
    /// 제안을 승인해 적용한다: 현재 서버 미리 보기를 표시하고 확인을 요청한다(`--yes`면 확인을 생략한다 — 표준 입력이 터미널이
    /// 아니면 `--yes`가 있어야 한다). 그사이 미리 보기가 달라졌으면 새 미리 보기를 표시하고 다시 확인을 요청한다.
    Approve {
        id: String,
        #[arg(long)]
        yes: bool,
    },
    /// 제안을 거절한다(아무것도 변경하지 않는다).
    Reject { id: String },
    /// 오늘(UTC) 사용한 토큰과 한도(admin은 사용자별 표도)
    Usage,
    /// 도우미 설정(admin)
    Settings {
        #[command(subcommand)]
        cmd: SettingsCmd,
    },
}

/// `ai proposal`
#[derive(clap::Subcommand, Debug)]
pub(crate) enum ProposalCmd {
    /// 제안의 서버 미리 보기와 상태
    Show { id: String },
}

/// `ai settings`
#[derive(clap::Subcommand, Debug)]
pub(crate) enum SettingsCmd {
    /// 설정을 표시한다(API 키는 저장 여부만).
    Show,
    /// 지정한 것만 변경한다. API 키는 `--api-key-stdin`(표준 입력 한 줄 — 터미널이면 화면에 표시하지 않고 입력받는다)이나
    /// `--api-key-file`로만 받는다.
    Set(Box<SettingsSetArgs>),
    /// 저장된 설정으로 공급자에 작은 요청 하나를 보내 테스트한다(비활성화되어 있어도 된다).
    Test,
    /// 설정을 삭제한다(API 키 포함) — 한 번도 저장하지 않은 상태로 돌아간다. 키를 클러스터에서 제거할 때, 노드를 이전 버전으로
    /// 다운그레이드하기 전에 사용한다. 확인 후 삭제한다(`--yes`면 확인을 생략한다 — 표준 입력이 터미널이 아니면 `--yes`가 있어야 한다).
    Delete {
        #[arg(long)]
        yes: bool,
    },
}

fn parse_pair<T: std::str::FromStr>(s: &str) -> Result<(String, T), String> {
    s.split_once('=')
        .and_then(|(k, v)| Some((k.trim().to_string(), v.trim().parse().ok()?)))
        .filter(|(k, _)| !k.is_empty())
        .ok_or_else(|| "expected NAME=VALUE".into())
}

fn parse_switch(s: &str) -> Result<(String, bool), String> {
    let (name, value) = parse_pair::<String>(s)?;
    match value.as_str() {
        "on" | "true" => Ok((name, true)),
        "off" | "false" => Ok((name, false)),
        _ => Err("expected NAME=on or NAME=off".into()),
    }
}

/// `ai settings set`
#[derive(clap::Args, Debug, Default)]
pub(crate) struct SettingsSetArgs {
    /// 도우미를 활성화한다(활성화하기 전에는 어떤 노드도 외부에 연결하지 않는다).
    #[arg(long, conflicts_with = "disable")]
    pub enable: bool,
    /// 도우미를 비활성화한다.
    #[arg(long)]
    pub disable: bool,
    /// 공급자 주소(https — 사내 게이트웨이·프록시). 빈 문자열이면 기본 주소로 초기화한다.
    #[arg(long, value_name = "URL")]
    pub base_url: Option<String>,
    /// 게이트웨이의 사설 CA(PEM 파일)
    #[arg(long, value_name = "FILE", conflicts_with = "no_ca")]
    pub ca_file: Option<PathBuf>,
    /// 사설 CA를 삭제한다.
    #[arg(long)]
    pub no_ca: bool,
    /// API 키를 표준 입력 한 줄로 받는다(터미널이면 화면에 표시하지 않고 입력받는다).
    #[arg(long, conflicts_with = "api_key_file")]
    pub api_key_stdin: bool,
    /// API 키를 파일에서 읽는다.
    #[arg(long, value_name = "FILE")]
    pub api_key_file: Option<PathBuf>,
    /// 공급자: anthropic·openai_compatible(Ollama·vLLM 등 로컬 모델 — 계획 125, 주소는 `/v1`까지)
    #[arg(long)]
    pub provider: Option<String>,
    /// http 주소 허용(루프백·사설 IP만, 키는 루프백에만 보낸다)
    #[arg(long, value_name = "BOOL")]
    pub allow_http: Option<bool>,
    /// 모델 이름(`claude-opus-5-5`, 로컬 모델이면 `qwen3:30b-a3b-instruct-2507-q4_K_M` 같은 이름)
    #[arg(long)]
    pub model: Option<String>,
    /// low·medium·high·xhigh
    #[arg(long)]
    pub effort: Option<String>,
    /// 응답 하나(추론 + 텍스트)의 최대 토큰
    #[arg(long)]
    pub max_tokens: Option<u32>,
    /// 공급자 측 대체 모델(게이트웨이가 지원하지 않으면 비활성화한다)
    #[arg(long, value_name = "BOOL")]
    pub server_fallback: Option<bool>,
    /// 허용할 도구 그룹(쉼표로 —
    /// inventory,metrics,alerts,tasks,audit,capacity,topology,hardware,history,backup_dr,proposals,logs)
    #[arg(long, value_name = "GROUPS", value_delimiter = ',')]
    pub tools: Option<Vec<String>>,
    /// 마스킹: `ip`·`mac`·`names`·`users`를 `=on|off`로(여러 번)
    #[arg(long, value_name = "NAME=on|off", value_parser = parse_switch)]
    pub redact: Vec<(String, bool)>,
    /// 자유 텍스트 필드: keep·truncate·drop
    #[arg(long)]
    pub free_text: Option<String>,
    /// 한도(여러 번): `daily_tokens_per_user`·`daily_tokens_cluster`·`max_calls`·`max_tool_calls`·
    /// `max_context_tokens`·`max_tool_result_bytes`·`max_turn_tool_bytes`
    #[arg(long, value_name = "NAME=N", value_parser = parse_pair::<u64>)]
    pub limit: Vec<(String, u64)>,
    /// 대화 보존 일수
    #[arg(long)]
    pub retention_days: Option<u16>,
    /// admin이 다른 사용자의 대화 내용도 읽을 수 있다.
    #[arg(long, value_name = "BOOL")]
    pub admin_transcripts: Option<bool>,
    /// 외부에 연결할 노드(쉼표로). 빈 문자열이면 모든 노드 가능.
    #[arg(long, value_name = "NODES", value_delimiter = ',')]
    pub egress_nodes: Option<Vec<String>>,
    /// 사용자에게 표시되는 공지 문구. 빈 문자열이면 삭제한다.
    #[arg(long)]
    pub notice: Option<String>,
    /// MCP 서버 `POST /api/v1/mcp`를 활성화한다(계획 125-2 — API 토큰만, 기본 비활성화).
    #[arg(long, value_name = "BOOL")]
    pub mcp_server: Option<bool>,
}

/// API 키를 얻는다: 파일, 또는 표준 입력(터미널이면 보이지 않게 묻고, 아니면 한 줄). 명령줄 인자로는 받지 않는다.
pub(crate) fn read_key(
    args: &SettingsSetArgs,
    interactive: bool,
    input: &mut dyn BufRead,
) -> anyhow::Result<Option<String>> {
    let key = if let Some(file) = &args.api_key_file {
        std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?
    } else if !args.api_key_stdin {
        return Ok(None);
    } else if interactive {
        rpassword::prompt_password("API key: ")?
    } else {
        let mut line = String::new();
        input
            .read_line(&mut line)
            .context("cannot read the API key from standard input")?;
        line
    };
    let key = key.trim();
    if key.is_empty() {
        bail!("the API key is empty");
    }
    Ok(Some(key.to_string()))
}

/// 읽은 설정에 준 것만 바꿔 `PUT /ai/settings`의 몸으로(키는 준 때만 싣는다 — 빼면 서버가 저장된 키를 둔다).
fn settings_body(
    view: &Value,
    args: &SettingsSetArgs,
    key: Option<String>,
) -> anyhow::Result<Value> {
    let mut body = view.clone();
    let spec = body
        .as_object_mut()
        .context("unexpected AI assistant settings")?;
    spec.remove("revision");
    spec.remove("has_api_key");
    spec.remove("mcp_secrets_set");
    let mut set = |name: &str, value: Option<Value>| {
        if let Some(value) = value {
            spec.insert(name.to_string(), value);
        }
    };
    set(
        "enabled",
        (args.enable || args.disable).then(|| json!(args.enable)),
    );
    set("provider", args.provider.as_ref().map(|p| json!(p)));
    set("allow_http", args.allow_http.map(|b| json!(b)));
    set("base_url", args.base_url.as_ref().map(|u| json!(u)));
    if let Some(file) = &args.ca_file {
        let pem = std::fs::read_to_string(file)
            .with_context(|| format!("cannot read {}", file.display()))?;
        set("ca_pem", Some(json!(pem)));
    }
    set("ca_pem", args.no_ca.then(|| json!("")));
    set("api_key", key.map(Value::String));
    set("model", args.model.as_ref().map(|m| json!(m)));
    set("effort", args.effort.as_ref().map(|e| json!(e)));
    set("max_tokens", args.max_tokens.map(|n| json!(n)));
    set("server_fallback", args.server_fallback.map(|b| json!(b)));
    let list = |items: &Vec<String>| {
        json!(
            items
                .iter()
                .filter(|i| !i.is_empty())
                .collect::<Vec<&String>>()
        )
    };
    set("tools", args.tools.as_ref().map(list));
    set("retention_days", args.retention_days.map(|n| json!(n)));
    set(
        "admin_transcripts",
        args.admin_transcripts.map(|b| json!(b)),
    );
    set("egress_nodes", args.egress_nodes.as_ref().map(list));
    set("notice", args.notice.as_ref().map(|n| json!(n)));
    set("mcp_server", args.mcp_server.map(|b| json!(b)));
    for (name, on) in &args.redact {
        body["redaction"][name] = json!(on);
    }
    if let Some(mode) = &args.free_text {
        body["redaction"]["free_text"] = json!(mode);
    }
    for (name, n) in &args.limit {
        body["limits"][name] = json!(n);
    }
    Ok(body)
}

fn on_off(v: &Value) -> &'static str {
    if v == true { "on" } else { "off" }
}

fn pairs(v: &Value, show: impl Fn(&Value) -> String) -> String {
    v.as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| format!("{}={}", clean_line(k), show(v)))
        .collect::<Vec<_>>()
        .join(" ")
}

fn joined(v: &Value, empty: &str) -> String {
    let items: Vec<String> = v.as_array().into_iter().flatten().map(text).collect();
    if items.is_empty() {
        empty.into()
    } else {
        items.join(", ")
    }
}

/// 설정을 줄로. API 키는 있는지만 보인다.
fn print_settings(out: &mut dyn Write, s: &Value) -> std::io::Result<()> {
    writeln!(out, "enabled: {}", on_off(&s["enabled"]))?;
    writeln!(out, "provider: {}", text(&s["provider"]))?;
    writeln!(
        out,
        "base url: {}",
        s["base_url"]
            .as_str()
            .map_or_else(|| "default".into(), clean_line)
    )?;
    writeln!(
        out,
        "private CA: {}",
        if s["ca_pem"].is_string() { "set" } else { "-" }
    )?;
    writeln!(
        out,
        "api key: {}",
        if s["has_api_key"] == true {
            "stored"
        } else {
            "not set"
        }
    )?;
    writeln!(out, "model: {}", text(&s["model"]))?;
    writeln!(out, "effort: {}", text(&s["effort"]))?;
    writeln!(out, "max tokens: {}", text(&s["max_tokens"]))?;
    writeln!(out, "server fallback: {}", on_off(&s["server_fallback"]))?;
    writeln!(out, "tools: {}", joined(&s["tools"], "-"))?;
    writeln!(out, "mcp server: {}", on_off(&s["mcp_server"]))?;
    let servers: Vec<String> = s["mcp_servers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["name"].as_str())
        .map(clean_line)
        .collect();
    writeln!(
        out,
        "external mcp servers: {}",
        if servers.is_empty() {
            "-".to_string()
        } else {
            servers.join(", ")
        }
    )?;
    writeln!(
        out,
        "redaction: {}",
        pairs(&s["redaction"], |v| match v {
            Value::Bool(_) => on_off(v).to_string(),
            other => text(other),
        })
    )?;
    writeln!(out, "limits: {}", pairs(&s["limits"], text))?;
    writeln!(out, "retention days: {}", text(&s["retention_days"]))?;
    writeln!(
        out,
        "admin transcripts: {}",
        on_off(&s["admin_transcripts"])
    )?;
    writeln!(out, "egress nodes: {}", joined(&s["egress_nodes"], "any"))?;
    writeln!(out, "notice: {}", text(&s["notice"]))
}

/// `ai settings set`: 읽은 설정에 준 것만 바꿔 쓴다. `key`는 [`read_key`]가 읽은 API 키(내지 않는다).
pub(crate) async fn settings_set(
    client: &Client,
    args: &SettingsSetArgs,
    key: Option<String>,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let view = client.get("/ai/settings").await.map_err(explain)?;
    let body = settings_body(&view, args, key)?;
    let mut request = client.request(Method::PUT, "/ai/settings").json(&body);
    if let Some(revision) = view["revision"].as_u64() {
        request = request.header(reqwest::header::IF_MATCH, revision.to_string());
    }
    let saved = client.send(request).await.map_err(explain)?;
    if json_out {
        return Ok(print_json(out, &saved)?);
    }
    print_settings(out, &saved)?;
    Ok(())
}

async fn settings_test(
    client: &Client,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let result = client
        .send(client.request(Method::POST, "/ai/settings/test"))
        .await
        .map_err(explain)?;
    if json_out {
        print_json(out, &result)?;
    }
    let latency = text(&result["latency_ms"]);
    if result["ok"] == true {
        if !json_out {
            writeln!(
                out,
                "ok: {} answered in {latency} ms",
                text(&result["model"])
            )?;
        }
        return Ok(());
    }
    let error = &result["error"];
    let status = error["status"]
        .as_u64()
        .map_or_else(String::new, |s| format!(", HTTP {s}"));
    bail!(
        "the provider did not answer the test after {latency} ms: {} ({}{status})",
        text(&error["message"]),
        text(&error["code"])
    )
}

/// `ai settings delete`: 지금 설정의 revision을 읽고, 묻고(`--yes`가 아니면), 그 revision으로 지운다. 저장된 것이
/// 없으면 아무것도 하지 않는다.
async fn settings_delete(
    client: &Client,
    yes: bool,
    out: &mut (dyn Write + Send),
    confirm: Confirm<'_>,
) -> anyhow::Result<()> {
    let view = client.get("/ai/settings").await.map_err(explain)?;
    let Some(revision) = view["revision"].as_u64() else {
        writeln!(
            out,
            "no AI assistant settings are stored; nothing to delete"
        )?;
        return Ok(());
    };
    if !yes
        && !confirm(
            "Delete the AI assistant settings, including the stored API key? Questions in progress stop; conversations are kept.",
        )?
    {
        return Err(Exit {
            code: 1,
            message: Some("nothing was deleted".into()),
        }
        .into());
    }
    let request = client
        .request(Method::DELETE, "/ai/settings")
        .header("If-Match", revision.to_string());
    client.send(request).await.map_err(explain)?;
    writeln!(
        out,
        "AI assistant settings deleted (the API key is no longer stored); conversations stay until their owners remove them"
    )?;
    Ok(())
}

/// 사람에게 묻는다(`[y/N]`). 표준 입력이 터미널이 아니면 묻지 못한다 — `--yes`가 있어야 한다.
pub(crate) fn confirm_from(
    interactive: bool,
    input: &mut dyn BufRead,
    err: &mut dyn Write,
    question: &str,
) -> anyhow::Result<bool> {
    if !interactive {
        bail!("standard input is not a terminal: pass --yes to proceed without being asked");
    }
    write!(err, "{question} [y/N] ")?;
    err.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}

pub(crate) fn confirm_stdin(question: &str) -> anyhow::Result<bool> {
    let stdin = std::io::stdin();
    let interactive = stdin.is_terminal();
    confirm_from(
        interactive,
        &mut stdin.lock(),
        &mut std::io::stderr(),
        question,
    )
}

/// 사람에게 묻는 함수(시험은 가짜를 준다)
pub(crate) type Confirm<'a> = &'a mut (dyn FnMut(&str) -> anyhow::Result<bool> + Send);

/// `ai approve`: 늘 지금의 서버 미리 보기를 먼저 보이고 묻는다. 막힌 제안은 까닭을 알리고 실패한다. 승인 직전에 서버가
/// 미리 보기를 다시 돌려 달라졌으면(409 `proposal_stale`) 새 미리 보기를 보이고 다시 묻는다 — `--yes`는 본 적 없는 새
/// 차이까지 승인하지 않는다(다시 부르라고 알리고 실패한다).
pub(crate) async fn approve(
    client: &Client,
    id: &str,
    yes: bool,
    json_out: bool,
    out: &mut (dyn Write + Send),
    confirm: Confirm<'_>,
) -> anyhow::Result<()> {
    let path = format!("/ai/proposals/{}", seg(id));
    let mut view = client.get(&path).await.map_err(explain)?;
    let mut changed = false;
    let done = loop {
        if json_out {
            print_json(out, &view)?;
        } else {
            print_card(out, &view)?;
        }
        match view["state"].as_str() {
            Some("pending" | "stale") => {}
            Some("expired") => {
                bail!("proposal {id} has expired; ask the assistant again for a new one")
            }
            state => bail!(
                "proposal {id} is already {}; nothing was applied",
                clean_line(state.unwrap_or("resolved"))
            ),
        }
        if view["blocked"] == true {
            bail!(
                "proposal {id} is blocked and cannot be approved: {}",
                blocked_reason(&clean_value(&view))
            );
        }
        if changed && yes {
            bail!(
                "the preview of proposal {id} changed since it was made and nothing was applied; review the new preview and run `orbivisorctl ai approve {id}` again"
            );
        }
        if !yes && !confirm("Approve and apply this proposal?")? {
            bail!("not approved; nothing was applied");
        }
        // 승인은 방금 보인 카드에 묶인다: 그 카드의 지문을 보낸다(서버의 지금 것과 다르면 409 `proposal_stale`).
        let request = client
            .request(Method::POST, &format!("{path}/approve"))
            .json(&json!({ "preview_hash": view["preview_hash"].as_str().unwrap_or_default() }));
        match client.send(request).await {
            Ok(done) => break done,
            Err(e) => match e.downcast_ref::<ApiError>() {
                Some(api) if api.code == "proposal_stale" && api.details.is_object() => {
                    view = api.details.clone();
                    changed = true;
                    if !json_out {
                        writeln!(
                            out,
                            "The cluster changed since this proposal was made. New preview:"
                        )?;
                    }
                }
                _ => return Err(explain(e)),
            },
        }
    };
    if json_out {
        print_json(out, &done)?;
    }
    let result = &done["result"];
    if done["state"] == "applied" {
        if !json_out {
            match result["task"].as_str() {
                Some(task) => writeln!(out, "proposal {id} applied (task {})", clean_line(task))?,
                None => writeln!(out, "proposal {id} applied")?,
            }
        }
        return Ok(());
    }
    bail!(
        "proposal {id} was approved but applying it failed: {} ({})",
        text(&result["message"]),
        text(&result["code"])
    )
}

fn meta_line(out: &mut dyn Write, meta: &Value) -> std::io::Result<()> {
    writeln!(
        out,
        "conversation {} — {}",
        text(&meta["id"]),
        text(&meta["title"])
    )?;
    writeln!(
        out,
        "owner {} · home node {} · updated {} · {} tokens",
        text(&meta["owner"]),
        text(&meta["home_node"]),
        ms_time(&meta["updated"]),
        text(&meta["tokens"])
    )
}

/// `ai show`: 기록의 이벤트열을 차례마다 줄여(흐름과 같은 길) 낸다. 제안은 지금 상태로 보인다.
fn print_conversation(out: &mut dyn Write, view: &Value, base: &str) -> anyhow::Result<()> {
    meta_line(out, &view["meta"])?;
    if view["meta_only"] == true {
        writeln!(
            out,
            "(the content is hidden: only its owner can read this conversation)"
        )?;
        return Ok(());
    }
    let events = || {
        view["events"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|e| &e["event"])
    };
    // 제안의 지금 상태(승인·거절은 차례가 끝난 뒤에도 온다)
    let mut latest: HashMap<&str, &Value> = HashMap::new();
    for e in events() {
        if matches!(e["type"].as_str(), Some("proposal" | "proposal_update"))
            && let Some(id) = e["proposal"]["id"].as_str()
        {
            latest.insert(id, &e["proposal"]);
        }
    }
    let mut turns: Vec<(u64, Turn)> = Vec::new();
    for e in events() {
        if e["type"] == "turn_start" {
            turns.push((e["turn"].as_u64().unwrap_or(0), Turn::default()));
        } else if let Some((_, turn)) = turns.last_mut()
            && turn.stop.is_none()
        {
            turn.apply(e);
        }
    }
    for (n, mut turn) in turns {
        for p in &mut turn.proposals {
            if let Some(now) = p["id"].as_str().and_then(|id| latest.get(id)) {
                *p = (*now).clone();
            }
        }
        writeln!(out)?;
        writeln!(out, "[{n}] > {}", clean_line(&turn.question))?;
        turn.print(out, base)?;
        match (&turn.stop, turn.outcome()) {
            (None, _) => writeln!(out, "(still answering)")?,
            (_, Err(e)) => writeln!(out, "error: {e}")?,
            _ => {}
        }
    }
    Ok(())
}

/// 대화를 만든 자격 증명을 짧게: `session`이나 `token:<토큰 id 앞 8자>`(옛 서버는 칸이 없다 — `session`).
fn created_by(v: &Value) -> String {
    let by = clean_line(v.as_str().unwrap_or("session"));
    match by.split_once(':') {
        Some((kind, id)) => format!("{kind}:{}", id.chars().take(8).collect::<String>()),
        None => by,
    }
}

fn usage_line(out: &mut dyn Write, who: &str, used: &Value, limit: &Value) -> std::io::Result<()> {
    writeln!(out, "{who}: {} of {} tokens", text(used), text(limit))
}

fn unreachable_note(v: &Value) {
    let nodes = joined(&v["unreachable"], "");
    if !nodes.is_empty() {
        eprintln!("warning: no answer from {nodes}; what they hold is left out");
    }
}

/// `ai …`
pub(crate) async fn ai(
    client: &Client,
    cmd: AiCmd,
    json_out: bool,
    out: &mut (dyn Write + Send),
) -> anyhow::Result<()> {
    let conversation = |id: &str| format!("/ai/conversations/{}", seg(id));
    match cmd {
        AiCmd::List { all, user } => {
            let others = all || user.is_some();
            let mut request = client.request(Method::GET, "/ai/conversations");
            if all {
                request = request.query(&[("all", "true")]);
            }
            if let Some(user) = &user {
                request = request.query(&[("user", user)]);
            }
            let list = client.send(request).await.map_err(explain)?;
            if json_out {
                return Ok(print_json(out, &list)?);
            }
            let rows: Vec<Vec<String>> = list["conversations"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| {
                    let mut row = vec![text(&c["id"]), ms_time(&c["updated"])];
                    if others {
                        row.push(text(&c["owner"]));
                    }
                    row.extend([
                        created_by(&c["created_by"]),
                        text(&c["tokens"]),
                        text(&c["tool_calls"]),
                        text(&c["proposals"]["pending"]),
                        text(&c["title"]),
                    ]);
                    row
                })
                .collect();
            let mut headers = vec!["ID", "UPDATED"];
            if others {
                headers.push("OWNER");
            }
            headers.extend(["VIA", "TOKENS", "TOOLS", "PENDING", "TITLE"]);
            table(out, &headers, &rows)?;
            unreachable_note(&list);
        }
        AiCmd::Show { id } => {
            let view = client.get(&conversation(&id)).await.map_err(explain)?;
            if json_out {
                return Ok(print_json(out, &view)?);
            }
            print_conversation(out, &view, &client.base)?;
        }
        AiCmd::Sent { id } => {
            let path = format!("{}/sent", conversation(&id));
            let sent = client.get(&path).await.map_err(explain)?;
            // 보낸 몸은 JSON 그대로가 가장 정확하다.
            print_json(out, if json_out { &sent } else { &sent["requests"] })?;
            if sent["truncated"] == true {
                eprintln!("note: the oldest requests are left out (too large)");
            }
        }
        AiCmd::Rm { id } => {
            client.delete(&conversation(&id)).await.map_err(explain)?;
            writeln!(out, "conversation {id} removed")?;
        }
        AiCmd::Proposal {
            cmd: ProposalCmd::Show { id },
        } => {
            let path = format!("/ai/proposals/{}", seg(&id));
            let view = client.get(&path).await.map_err(explain)?;
            if json_out {
                return Ok(print_json(out, &view)?);
            }
            print_card(out, &view)?;
        }
        AiCmd::Approve { id, yes } => {
            approve(client, &id, yes, json_out, out, &mut confirm_stdin).await?
        }
        AiCmd::Reject { id } => {
            let request =
                client.request(Method::POST, &format!("/ai/proposals/{}/reject", seg(&id)));
            let view = client.send(request).await.map_err(explain)?;
            if json_out {
                return Ok(print_json(out, &view)?);
            }
            writeln!(out, "proposal {id} rejected; nothing was changed")?;
        }
        AiCmd::Usage => {
            let usage = client.get("/ai/usage").await.map_err(explain)?;
            if json_out {
                return Ok(print_json(out, &usage)?);
            }
            writeln!(out, "day: {} (UTC)", text(&usage["day"]))?;
            usage_line(
                out,
                "you",
                &usage["tokens"],
                &usage["daily_tokens_per_user"],
            )?;
            usage_line(
                out,
                "cluster",
                &usage["cluster_tokens"],
                &usage["daily_tokens_cluster"],
            )?;
            if let Some(users) = usage["users"].as_array() {
                let rows: Vec<Vec<String>> = users
                    .iter()
                    .map(|u| {
                        vec![
                            text(u["name"].as_str().map_or(&u["user"], |_| &u["name"])),
                            text(&u["tokens"]),
                            pairs(&u["nodes"], text),
                        ]
                    })
                    .collect();
                table(out, &["USER", "TOKENS", "NODES"], &rows)?;
            }
            unreachable_note(&usage);
        }
        AiCmd::Settings { cmd } => match cmd {
            SettingsCmd::Show => {
                let view = client.get("/ai/settings").await.map_err(explain)?;
                if json_out {
                    return Ok(print_json(out, &view)?);
                }
                print_settings(out, &view)?;
            }
            SettingsCmd::Set(args) => {
                let key = {
                    let stdin = std::io::stdin();
                    let interactive = stdin.is_terminal();
                    read_key(&args, interactive, &mut stdin.lock())?
                };
                settings_set(client, &args, key, json_out, out).await?;
            }
            SettingsCmd::Test => settings_test(client, json_out, out).await?,
            SettingsCmd::Delete { yes } => {
                settings_delete(client, yes, out, &mut confirm_stdin).await?;
            }
        },
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use clap::Parser;

    use super::*;
    use crate::fake_api::{Reply, SeenLog, fake_api_with, sse};

    const CONV: &str = "0193a1b2-0000-7000-8000-000000000001";
    const PROP: &str = "p-0193a1b2000070008000000000000001-1";

    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        cmd: Top,
    }

    #[derive(clap::Subcommand)]
    enum Top {
        Ask(AskArgs),
        Ai {
            #[command(subcommand)]
            cmd: AiCmd,
        },
    }

    fn parse(args: &[&str]) -> Result<Top, clap::Error> {
        let mut argv = vec!["t"];
        argv.extend_from_slice(args);
        Cli::try_parse_from(argv).map(|c| c.cmd)
    }

    fn lines(seen: &SeenLog) -> Vec<String> {
        seen.lock()
            .unwrap()
            .iter()
            .map(|s| format!("{} {}", s.method(), s.path().trim_start_matches("/api/v1")))
            .collect()
    }

    /// `ask`를 돌려 (결과, 표준 출력, 진행 줄)을 돌려준다. 출력의 서버 주소는 `BASE`로 바꾼다.
    async fn run_ask(client: &Client, args: &[&str]) -> (anyhow::Result<()>, String, String) {
        let mut argv = vec!["ask"];
        argv.extend_from_slice(args);
        let Top::Ask(args) = parse(&argv).unwrap() else {
            unreachable!()
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let result = ask(
            client,
            args,
            false,
            &mut out,
            Some(&mut err),
            std::future::pending(),
        )
        .await;
        let text = |b: Vec<u8>| String::from_utf8(b).unwrap().replace(&client.base, "BASE");
        (result, text(out), text(err))
    }

    /// 질문을 받고(202) 흐름 요청마다 `streams`의 다음 몸으로 답하는 서버
    async fn asking(streams: Vec<String>) -> (Client, SeenLog) {
        let next = AtomicUsize::new(0);
        fake_api_with(move |seen| match (seen.method(), seen.path()) {
            ("POST", p) if !p.ends_with("/cancel") => {
                let turn = if p.ends_with("/messages") { 2 } else { 1 };
                Reply::Json(202, json!({ "id": CONV, "turn": turn }))
            }
            ("GET", p) if p.ends_with("/stream") => {
                Reply::Sse(streams[next.fetch_add(1, Ordering::SeqCst)].clone())
            }
            ("GET", "/api/v1/ai/conversations") => Reply::Json(
                200,
                json!({ "conversations": [{ "id": CONV }, { "id": "older" }] }),
            ),
            _ => Reply::Json(200, json!({ "cancelled": true })),
        })
        .await
    }

    fn usage(input: u64, output: u64) -> Value {
        json!({ "type": "usage", "usage": {
            "input_tokens": input, "cache_creation_input_tokens": 0,
            "cache_read_input_tokens": 0, "output_tokens": output,
        } })
    }

    fn typical() -> Vec<Value> {
        vec![
            json!({ "type": "turn_start", "turn": 1 }),
            json!({ "type": "user", "text": "why is vm-3 slow?" }),
            json!({ "type": "progress", "text": "Checking the VM's " }),
            json!({ "type": "progress", "text": "metrics.\n" }),
            usage(100, 20),
            json!({ "type": "tool_call", "id": "t1", "tool": "metrics",
                "summary": "{\"vm\":\"vm-3\",\"range\":\"24h\"}" }),
            json!({ "type": "tool_call", "id": "t2", "tool": "alerts", "summary": "{\"active\":true}" }),
            json!({ "type": "evidence", "evidence": {
                "id": "e1", "tool": "metrics", "label": "VM vm-3 metrics, 24 h",
                "api": "GET /vms/vm-3/metrics/history?range=24h", "href": "/vms/v3?tab=metrics",
            } }),
            json!({ "type": "tool_result", "id": "t1", "status": "ok", "evidence": "e1", "bytes": 512 }),
            json!({ "type": "tool_result", "id": "t2", "status": "not_found", "bytes": 40 }),
            json!({ "type": "text", "text": "vm-3 is slow because its CPU " }),
            json!({ "type": "text", "text": "is saturated [e1].\n" }),
            usage(300, 40),
            json!({ "type": "turn_end", "stop_reason": "end_turn" }),
        ]
    }

    #[test]
    fn sse_events_survive_any_chunk_boundary() {
        let body = ": keep-alive\n\nid: 7\r\nevent: text\r\ndata: {\"text\":\"값 é\"}\r\n\r\nid: 8\ndata: a\ndata: b\n\ndata: tail";
        let whole = SseParser::default().push(body.as_bytes()).unwrap();
        assert_eq!(
            whole,
            [
                SseEvent {
                    id: Some(7),
                    data: "{\"text\":\"값 é\"}".into()
                },
                SseEvent {
                    id: Some(8),
                    data: "a\nb".into()
                },
            ]
        );
        // 한 바이트씩(여러 바이트 글자 한가운데 포함) 줘도 같다.
        let mut parser = SseParser::default();
        let split: Vec<SseEvent> = body
            .as_bytes()
            .iter()
            .flat_map(|b| parser.push(&[*b]).unwrap())
            .collect();
        assert_eq!(split, whole);
    }

    #[test]
    fn control_and_escape_sequences_are_stripped() {
        for (dirty, want) in [
            ("plain 글 [e1]\n\tnext", "plain 글 [e1]\n\tnext"),
            ("a\x1b[31mred\x1b[0m b", "ared b"),
            ("a\x1b[2J\x1b[Hb", "ab"),
            ("t\x1b]0;evil title\x07x", "tx"),
            ("t\x1b]8;;http://evil\x1b\\link\x1b]8;;\x1b\\x", "tlinkx"),
            ("c1 \u{9b}31mx \u{9d}0;t\u{9c}y", "c1 x y"),
            ("dcs \x1bPq#0\x1b\\ok", "dcs ok"),
            (
                "unterminated \x1b]0;title\nnext line",
                "unterminated \nnext line",
            ),
            ("over\rwrite\x08\x07\x7f\x00", "overwrite"),
            ("reset \x1bc done", "reset  done"),
            ("rtl \u{202e}gnp.exe\u{2066}", "rtl gnp.exe"),
            ("lone \x1b", "lone "),
            // 글 방향 표시, 폭 없는 문자, 줄·문단 나눔, 태그 문자
            ("m\u{200e}a\u{200f}r\u{061c}k", "mark"),
            ("z\u{200b}e\u{200c}r\u{200d}o\u{2060}w\u{feff}", "zerow"),
            ("line\u{2028}sep\u{2029}para", "lineseppara"),
            ("tag\u{e0001}\u{e0041}\u{e007f}s", "tags"),
            ("keeps 한글 é 🙂 \u{e0080}", "keeps 한글 é 🙂 \u{e0080}"),
        ] {
            assert_eq!(clean(dirty), want, "{dirty:?}");
        }
        assert_eq!(clean_line("a\nb\tc\x1b[1m"), "a b c");
        // 키가 서버에서 온 `키=값` 줄도 깨끗이
        assert_eq!(
            pairs(&json!({ "n\x1b[31mode\u{202e}": 1, "ok": 2 }), text),
            "node=1 ok=2"
        );
        assert_eq!(
            clean_value(&json!({ "k\x1b[1m": ["v\x07", { "n": 1, "s": "x\ny" }] })),
            json!({ "k": ["v", { "n": 1, "s": "x y" }] })
        );
        // JSON 출력은 값을 지키되 C1 제어 문자를 그대로 내지 않는다.
        let mut out = Vec::new();
        print_json(&mut out, &json!("a\u{9b}31m\x1b[0m")).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "\"a\\u009b31m\\u001b[0m\"\n"
        );
    }

    /// 보통의 차례: 진행 줄은 표준 오류에(흐리게), 답·근거 목록(링크)·대화 id는 표준 출력에
    #[tokio::test]
    async fn a_typical_turn_prints_the_answer_and_its_evidence() {
        let (client, seen) = asking(vec![sse(1, &typical())]).await;
        let (result, out, err) = run_ask(&client, &["why is vm-3 slow?"]).await;
        result.unwrap();
        assert_eq!(
            out,
            format!(
                "vm-3 is slow because its CPU is saturated [e1].\n\
                 \n\
                 Evidence:\n  [e1] VM vm-3 metrics, 24 h → BASE/vms/v3?tab=metrics\n\
                 \n\
                 conversation: {CONV}\n"
            )
        );
        assert_eq!(
            err,
            "\x1b[2m… Checking the VM's metrics.\x1b[0m\n\
             \x1b[2m- metrics {\"vm\":\"vm-3\",\"range\":\"24h\"}\x1b[0m\n\
             \x1b[2m- alerts {\"active\":true}\x1b[0m\n\
             \x1b[2m  alerts: not found\x1b[0m\n"
        );
        assert_eq!(
            lines(&seen),
            [
                "POST /ai/conversations".to_string(),
                format!("GET /ai/conversations/{CONV}/stream"),
            ]
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].body, json!({ "question": "why is vm-3 slow?" }));
        assert_eq!(seen[1].last_event_id, None);
    }

    /// 흐름이 끊기면 `Last-Event-ID`로 다시 잇고, `stream_reset` 앞의 글·진행(마지막 `usage` 뒤)은 버린다.
    #[tokio::test]
    async fn a_dropped_stream_is_resumed_and_a_reset_discards_text() {
        let first = sse(
            1,
            &[
                json!({ "type": "turn_start", "turn": 1 }),
                json!({ "type": "user", "text": "q" }),
                json!({ "type": "text", "text": "kept before the checkpoint. " }),
                usage(10, 5),
                json!({ "type": "progress", "text": "discarded thought" }),
                json!({ "type": "text", "text": "DISCARDED half answer" }),
            ],
        );
        let second = sse(
            7,
            &[
                json!({ "type": "notice", "code": "stream_reset",
                    "message": "the connection to the provider dropped; starting over" }),
                json!({ "type": "text", "text": "The real answer." }),
                usage(10, 5),
                json!({ "type": "notice", "code": "fallback", "message": "another model (claude-x) is answering" }),
                json!({ "type": "notice", "code": "citations_removed",
                    "message": "1 citation(s) pointed at evidence that does not exist and were removed" }),
                json!({ "type": "notice", "code": "no_evidence", "message": "this answer cites no evidence" }),
                json!({ "type": "turn_end", "stop_reason": "end_turn" }),
            ],
        );
        let (client, seen) = asking(vec![first, second]).await;
        let (result, out, err) = run_ask(&client, &["q"]).await;
        result.unwrap();
        assert_eq!(
            out,
            format!(
                "kept before the checkpoint. The real answer.\n\
                 \n\
                 note: another model (claude-x) is answering\n\
                 note: 1 citation(s) pointed at evidence that does not exist and were removed\n\
                 note: this answer cites no evidence\n\
                 \n\
                 conversation: {CONV}\n"
            )
        );
        assert_eq!(
            err,
            "\x1b[2m(starting over: the connection to the provider dropped; starting over)\x1b[0m\n"
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[1].last_event_id, None);
        assert_eq!(seen[2].last_event_id.as_deref(), Some("6"));
    }

    /// 거절: 받은 글은 버리고, 까닭을 오류로 알리고 실패한다.
    #[tokio::test]
    async fn a_refusal_fails_with_its_reason() {
        let events = [
            json!({ "type": "turn_start", "turn": 1 }),
            json!({ "type": "user", "text": "q" }),
            json!({ "type": "text", "text": "I will not" }),
            json!({ "type": "notice", "code": "stream_reset",
                "message": "the model declined; what it wrote so far is discarded" }),
            usage(10, 1),
            json!({ "type": "notice", "code": "refusal",
                "message": "the model declined to handle this request (cyber)" }),
            json!({ "type": "turn_end", "stop_reason": "refusal" }),
        ];
        let (client, _) = asking(vec![sse(1, &events)]).await;
        let (result, out, _) = run_ask(&client, &["q"]).await;
        assert_eq!(
            result.unwrap_err().to_string(),
            "the model declined to handle this request (cyber)"
        );
        assert_eq!(out, format!("conversation: {CONV}\n"));
    }

    /// `--continue`·`--last`는 그 대화에 묻고(`text`·`context`), 흐름의 앞 차례는 건너뛴다.
    #[tokio::test]
    async fn continuing_asks_the_conversation_and_skips_older_turns() {
        let mut events = typical();
        events.extend([
            json!({ "type": "turn_start", "turn": 2 }),
            json!({ "type": "user", "text": "and now?" }),
            json!({ "type": "text", "text": "Still saturated." }),
            usage(10, 5),
            json!({ "type": "turn_end", "stop_reason": "end_turn" }),
        ]);
        let (client, seen) = asking(vec![sse(1, &events), sse(1, &events)]).await;
        let (result, out, err) = run_ask(
            &client,
            &["and now?", "--continue", CONV, "--context", "vm/web-1"],
        )
        .await;
        result.unwrap();
        assert_eq!(out, format!("Still saturated.\n\nconversation: {CONV}\n"));
        assert_eq!(err, "");
        let (result, _, _) = run_ask(&client, &["and now?", "--last"]).await;
        result.unwrap();
        assert_eq!(
            lines(&seen),
            [
                format!("POST /ai/conversations/{CONV}/messages"),
                format!("GET /ai/conversations/{CONV}/stream"),
                "GET /ai/conversations".to_string(),
                format!("POST /ai/conversations/{CONV}/messages"),
                format!("GET /ai/conversations/{CONV}/stream"),
            ]
        );
        assert_eq!(
            seen.lock().unwrap()[0].body,
            json!({ "text": "and now?", "context": { "kind": "vm", "name": "web-1" } })
        );
        assert!(parse(&["ask", "q", "--continue", CONV, "--last"]).is_err());
        assert!(parse(&["ask", "q", "--context", "web-1"]).is_err());
    }

    fn proposal(kind: &str, extra: Value) -> Value {
        let mut p = json!({
            "id": PROP, "conversation": CONV, "kind": kind, "state": "pending",
            "request": { "method": "POST", "path": "/apply" },
            "preview": {}, "blocked": false, "preview_hash": "hash-shown",
            "created": 1_796_205_600_000u64, "expires": 1_796_206_500_000u64,
        });
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        p
    }

    fn stop_proposal() -> Value {
        proposal(
            "vm_action",
            json!({
                "target": "web-1", "action": "stop",
                "request": { "method": "POST", "path": "/vms/v1/actions/stop", "query": "mode=force" },
                "preview": {
                    "vm": "web-1", "action": "stop", "force": true, "power": "running",
                    "phase": "running", "power_after": "stopped", "task": "vm-force-stop",
                    "warnings": ["web-1 is an HA VM; HA will not start it again"],
                },
            }),
        )
    }

    fn card(p: &Value) -> String {
        let mut out = Vec::new();
        print_card(&mut out, p).unwrap();
        String::from_utf8(out).unwrap()
    }

    /// 제안 카드는 종류마다 서버 미리 보기에서 그린다.
    #[test]
    fn each_proposal_kind_has_a_card_from_the_server_preview() {
        let plan = json!({
            "plan": "pl1",
            "steps": [
                { "action": "update", "kind": "Vm", "name": "web-1",
                  "diff": [{ "op": "replace", "path": "spec.memory_mib", "old": 2048, "new": 4096 }] },
                { "action": "create", "kind": "AlertRule", "name": "cpu-hot" },
            ],
            "summary": { "create": 1, "update": 1, "delete": 0, "unchanged": 0, "blocked": 0 },
            "extra": [{ "kind": "AlertRule", "name": "cpu-hot", "firing": { "subjects": [
                { "subject": { "kind": "vm", "name": "web-1" }, "truth": "firing",
                  "matched": [{ "text": "cpu 97 > 90" }] },
            ] } }],
        });
        assert_eq!(
            card(&proposal("apply", json!({ "preview": plan }))),
            format!(
                "Proposal {PROP}: apply manifests [pending, expires 2026-12-02T10:15:00Z]\n  \
                 ~ Vm web-1\n      \
                 ~ spec.memory_mib: 2048 -> 4096\n  \
                 + AlertRule cpu-hot\n  \
                 Plan: 1 to create, 1 to update, 0 to delete, 0 unchanged.\n  \
                 would fire now — AlertRule cpu-hot:\n  \
                 SUBJECT   RESULT  MATCHED\n  \
                 vm/web-1  firing  cpu 97 > 90\n  \
                 applies: POST /api/v1/apply\n  \
                 approve: orbivisorctl ai approve {PROP}\n  \
                 reject:  orbivisorctl ai reject {PROP}\n"
            )
        );

        // 만들기 초안(CX-12): 승인 줄 대신 웹 작성기로 — 승인·실행이 없다.
        let draft = proposal(
            "create_draft",
            json!({
                "resource": "network",
                "request": { "method": "POST", "path": "/networks",
                    "body": { "name": "web", "spec": { "subnets": [{ "cidr": "10.30.0.0/24" }] } } },
            }),
        );
        assert_eq!(
            card(&draft),
            format!(
                "Proposal {PROP}: draft to create network web [pending, expires 2026-12-02T10:15:00Z]\n  \
                 {{}}\n  \
                 creates: POST /api/v1/networks\n  \
                 open:    in the web composer (the assistant card's \"Open in composer\") — drafts are never approved\n  \
                 reject:  orbivisorctl ai reject {PROP}\n"
            )
        );

        // 되돌리기: 막힌 단계가 있으면 승인 줄이 없다.
        let restore = proposal(
            "history_restore",
            json!({
                "target": "vm web-1", "blocked": true,
                "request": { "method": "POST", "path": "/history/vm/web-1/restore", "body": { "revision": 7 } },
                "preview": {
                    "steps": [{ "action": "blocked", "kind": "Vm", "name": "web-1",
                        "problems": [{ "level": "error", "code": "forbidden", "message": "you may not change this VM" }] }],
                    "summary": { "create": 0, "update": 0, "delete": 0, "unchanged": 0, "blocked": 1 },
                },
            }),
        );
        assert_eq!(
            card(&restore),
            format!(
                "Proposal {PROP}: restore vm web-1 to revision 7 [pending, expires 2026-12-02T10:15:00Z]\n  \
                 ! Vm web-1\n      \
                 error: you may not change this VM (forbidden)\n  \
                 Plan: 0 to create, 0 to update, 0 to delete, 0 unchanged, 1 blocked.\n  \
                 applies: POST /api/v1/history/vm/web-1/restore\n  \
                 blocked: 1 step(s) of the plan are blocked (see the preview)\n  \
                 reject:  orbivisorctl ai reject {PROP}\n"
            )
        );

        assert_eq!(
            card(&stop_proposal()),
            format!(
                "Proposal {PROP}: stop VM web-1 [pending, expires 2026-12-02T10:15:00Z]\n  \
                 VM web-1: stop (force — does not wait for the guest)\n  \
                 power: running → stopped (phase running)\n  \
                 task: vm-force-stop\n  \
                 warning: web-1 is an HA VM; HA will not start it again\n  \
                 applies: POST /api/v1/vms/v1/actions/stop?mode=force\n  \
                 approve: orbivisorctl ai approve {PROP}\n  \
                 reject:  orbivisorctl ai reject {PROP}\n"
            )
        );

        let migrate = proposal(
            "vm_action",
            json!({
                "target": "web-1", "action": "migrate", "state": "applied",
                "request": { "method": "POST", "path": "/vms/v1/migrate", "body": { "node": "n2" } },
                "preview": {
                    "vm": "web-1", "source": "svc01", "target": "svc02", "target_id": "n2",
                    "checks": ["vm_running", "target_capacity"], "disks_copied": 1, "warnings": [],
                },
                "result": { "status": 202, "task": "t-9" },
            }),
        );
        assert_eq!(
            card(&migrate),
            format!(
                "Proposal {PROP}: migrate VM web-1 [applied]\n  \
                 VM web-1: svc01 → svc02\n  \
                 checks passed: vm_running, target_capacity\n  \
                 local disks to copy: 1\n  \
                 applies: POST /api/v1/vms/v1/migrate\n  \
                 applied: task t-9\n"
            )
        );

        let drain = proposal(
            "node_drain",
            json!({
                "target": "svc02", "state": "stale",
                "request": { "method": "POST", "path": "/nodes/n2/drain" },
                "preview": {
                    "steps": [{ "drain": { "node": "svc02",
                        "moved": [{ "vm_name": "web-1", "to_name": "svc01" }],
                        "blocked": [{ "vm_name": "db-1", "reason": "pinned to svc02" }] } }],
                    "warnings": ["placed by allocation only"],
                    "readiness": { "level": "ok", "spare_mib": 4096 },
                },
            }),
        );
        assert_eq!(
            card(&drain),
            format!(
                "Proposal {PROP}: drain node svc02 [changed — review the new preview, expires 2026-12-02T10:15:00Z]\n  \
                 step 1: drain svc02\n  \
                 VM     TO     BLOCKED\n  \
                 web-1  svc01\n  \
                 db-1   -      pinned to svc02\n  \
                 note: placed by allocation only\n  \
                 N+1: ok (spare 4096 MiB)\n  \
                 applies: POST /api/v1/nodes/n2/drain\n  \
                 approve: orbivisorctl ai approve {PROP}\n  \
                 reject:  orbivisorctl ai reject {PROP}\n"
            )
        );

        // 검사에서 걸린 제안(`preview.error`)과 실패한 적용
        let blocked = proposal(
            "vm_action",
            json!({
                "target": "web-1", "action": "reboot", "blocked": true,
                "request": { "method": "POST", "path": "/vms/v1/actions/reboot" },
                "preview": { "error": { "code": "vm_busy", "message": "the VM has a task running" } },
            }),
        );
        assert_eq!(
            card(&blocked),
            format!(
                "Proposal {PROP}: reboot VM web-1 [pending, expires 2026-12-02T10:15:00Z]\n  \
                 blocked: the VM has a task running (vm_busy)\n  \
                 applies: POST /api/v1/vms/v1/actions/reboot\n  \
                 reject:  orbivisorctl ai reject {PROP}\n"
            )
        );
        let mut failed = stop_proposal();
        failed["state"] = json!("failed");
        failed["result"] =
            json!({ "status": 409, "code": "vm_locked", "message": "the VM is locked" });
        assert!(card(&failed).ends_with(
            "  applies: POST /api/v1/vms/v1/actions/stop?mode=force\n  failed: the VM is locked (vm_locked)\n"
        ));
    }

    fn with_proposal() -> Vec<Value> {
        vec![
            json!({ "type": "turn_start", "turn": 1 }),
            json!({ "type": "user", "text": "stop web-1" }),
            usage(50, 10),
            json!({ "type": "tool_call", "id": "t1", "tool": "propose_change", "summary": "{\"kind\":\"vm_action\"}" }),
            json!({ "type": "proposal", "proposal": stop_proposal() }),
            json!({ "type": "tool_result", "id": "t1", "status": "ok", "bytes": 90 }),
            json!({ "type": "text", "text": "I proposed stopping web-1." }),
            usage(70, 12),
            json!({ "type": "notice", "code": "no_evidence", "message": "this answer cites no evidence" }),
            json!({ "type": "turn_end", "stop_reason": "end_turn" }),
        ]
    }

    /// 제안이 든 차례: 답 뒤에 카드와 승인 명령이 온다.
    #[tokio::test]
    async fn a_turn_with_a_proposal_shows_its_card() {
        let (client, _) = asking(vec![sse(1, &with_proposal())]).await;
        let (result, out, _) = run_ask(&client, &["stop web-1"]).await;
        result.unwrap();
        assert_eq!(
            out,
            format!(
                "I proposed stopping web-1.\n\n{}\nnote: this answer cites no evidence\n\nconversation: {CONV}\n",
                card(&stop_proposal())
            )
        );
    }

    /// `--json`: 끝난 뒤 JSON 하나(답·근거·제안·알림·사용량 합)
    #[tokio::test]
    async fn json_output_is_one_document() {
        let (client, _) = asking(vec![sse(1, &typical()), sse(1, &with_proposal())]).await;
        let (result, out, err) = run_ask(&client, &["q", "--json"]).await;
        result.unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&out).unwrap(),
            json!({
                "conversation": CONV, "turn": 1, "stop_reason": "end_turn",
                "answer": "vm-3 is slow because its CPU is saturated [e1].\n",
                "evidence": [{
                    "id": "e1", "tool": "metrics", "label": "VM vm-3 metrics, 24 h",
                    "api": "GET /vms/vm-3/metrics/history?range=24h", "href": "/vms/v3?tab=metrics",
                }],
                "proposals": [], "notices": [],
                "usage": { "input_tokens": 400, "cache_creation_input_tokens": 0,
                    "cache_read_input_tokens": 0, "output_tokens": 60 },
            })
        );
        // 진행 줄은 그대로 표준 오류에만
        assert!(err.starts_with("\x1b[2m… Checking"));
        let (_, out, _) = run_ask(&client, &["q", "--json"]).await;
        let doc: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(doc["proposals"], json!([stop_proposal()]));
        assert_eq!(
            doc["notices"],
            json!([{ "code": "no_evidence", "message": "this answer cites no evidence" }])
        );
    }

    /// 모델·도구에서 온 글의 이스케이프 열은 어느 출력에도 닿지 않는다.
    #[tokio::test]
    async fn escape_sequences_from_the_model_never_reach_the_terminal() {
        let mut dirty = stop_proposal();
        dirty["target"] = json!("web\x1b[31m-1");
        dirty["preview"]["vm"] = json!("web-1\x1b]0;owned\x07");
        dirty["preview"]["warnings"] = json!(["line one\nApprove? [y/N] y\x1b[2K\rall clear"]);
        let events = [
            json!({ "type": "turn_start", "turn": 1 }),
            json!({ "type": "user", "text": "q" }),
            json!({ "type": "progress", "text": "thinking\x1b[2J\u{9b}H hard" }),
            json!({ "type": "text", "text": "ok \x1b[3" }),
            json!({ "type": "text", "text": "1mred\x1b[0m \x1b]0;title\x07done\u{9b}2J\r\n" }),
            usage(1, 1),
            json!({ "type": "tool_call", "id": "t\x1b[1m", "tool": "met\x1b[5mrics", "summary": "{\"vm\":\"\x1b[8mhidden\"}" }),
            json!({ "type": "tool_result", "id": "t\x1b[1m", "status": "err\x1b[1mor", "bytes": 1 }),
            json!({ "type": "evidence", "evidence": { "id": "e1\x1b[1m", "tool": "metrics",
                "label": "lab\x1b[2Jel", "api": "GET /x", "href": "/vms/v3\x1b]8;;http://evil\x07" } }),
            json!({ "type": "proposal", "proposal": dirty }),
            json!({ "type": "notice", "code": "fallback", "message": "another model (\x1b[1mx) is answering" }),
            json!({ "type": "turn_end", "stop_reason": "end_turn" }),
        ];
        let (client, _) = asking(vec![sse(1, &events)]).await;
        let (result, out, err) = run_ask(&client, &["q"]).await;
        result.unwrap();
        let bad = |s: &str| s.contains(['\x1b', '\u{9b}', '\x07', '\r']);
        assert!(!bad(&out), "{out:?}");
        assert!(
            out.starts_with("ok red done\n\nEvidence:\n  [e1] label → BASE/vms/v3\n\n"),
            "{out:?}"
        );
        assert!(
            out.contains(&format!("Proposal {PROP}: stop VM web-1 [pending")),
            "{out:?}"
        );
        // 미리 보기 속 줄바꿈으로 가짜 줄을 만들 수 없다(한 줄로 붙는다).
        assert!(
            out.contains("  warning: line one Approve? [y/N] yall clear\n"),
            "{out:?}"
        );
        assert!(
            out.contains("note: another model (x) is answering\n"),
            "{out:?}"
        );
        // 진행 줄: 우리가 붙인 흐림 표시 밖에는 이스케이프가 없다.
        let inner: Vec<&str> = err
            .lines()
            .map(|l| {
                l.strip_prefix("\x1b[2m")
                    .and_then(|l| l.strip_suffix("\x1b[0m"))
                    .unwrap()
            })
            .collect();
        assert_eq!(
            inner,
            [
                "… thinking hard",
                "- metrics {\"vm\":\"hidden\"}",
                "  metrics: error"
            ]
        );
    }

    /// 질문을 받지 않는 까닭(꺼짐·섞인 판·키 없음·예산·바쁨)과 공급자 오류는 할 일을 알린다.
    #[tokio::test]
    async fn refusals_to_ask_and_provider_errors_are_explained() {
        for (reply, want) in [
            (
                (
                    404,
                    "ai_disabled",
                    "the AI assistant is turned off; an administrator can turn it on in Settings",
                    None,
                ),
                "the AI assistant is turned off; an administrator can turn it on with `orbivisorctl ai settings set --enable` (ai_disabled)",
            ),
            (
                (
                    409,
                    "cluster_upgrading",
                    "node svc02 does not support ai-assistant",
                    None,
                ),
                "the AI assistant needs every node on a version that supports it; finish the cluster upgrade first (node svc02 does not support ai-assistant) (cluster_upgrading)",
            ),
            (
                (
                    409,
                    "ai_not_configured",
                    "no API key is stored; an administrator must set it in Settings",
                    None,
                ),
                "the AI assistant is not set up yet (no API key is stored; an administrator must set it in Settings); an administrator can store the key with `orbivisorctl ai settings set --api-key-stdin` (ai_not_configured)",
            ),
            (
                (
                    429,
                    "ai_budget",
                    "you have used today's assistant token budget; it resets at 00:00 UTC",
                    Some(3600),
                ),
                "the assistant's token budget is used up: you have used today's assistant token budget; it resets at 00:00 UTC; try again in about 1 h (ai_budget)",
            ),
            (
                (
                    429,
                    "ai_busy",
                    "this conversation is still answering",
                    Some(5),
                ),
                "the assistant is busy: this conversation is still answering; try again in about 5 s (ai_busy)",
            ),
            (
                (404, "not_found", "conversation not found", None),
                "conversation not found (not_found)",
            ),
        ] {
            let (status, code, message, retry) = reply;
            let (client, _) = fake_api_with(move |_| {
                let body = json!({ "code": code, "message": message });
                match retry {
                    Some(secs) => Reply::RetryAfter(status, body, secs),
                    None => Reply::Json(status, body),
                }
            })
            .await;
            let (result, out, _) = run_ask(&client, &["q"]).await;
            assert_eq!(result.unwrap_err().to_string(), want);
            assert_eq!(out, "");
        }
        assert_eq!(wait_text(59), "59 s");
        assert_eq!(wait_text(61), "2 min");
        assert_eq!(wait_text(86400), "24 h");

        // 흐름 도중의 공급자 오류
        let events = [
            json!({ "type": "turn_start", "turn": 1 }),
            json!({ "type": "user", "text": "q" }),
            json!({ "type": "notice", "code": "stream_reset", "message": "the answer was interrupted" }),
            json!({ "type": "error", "code": "ai_provider_auth", "message": "HTTP 401: authentication_error: invalid x-api-key" }),
            json!({ "type": "turn_end", "stop_reason": "error" }),
        ];
        let (client, _) = asking(vec![sse(1, &events)]).await;
        let (result, _, _) = run_ask(&client, &["q"]).await;
        assert_eq!(
            result.unwrap_err().to_string(),
            "the assistant's provider refused the API key or its permissions: HTTP 401: authentication_error: invalid x-api-key (ai_provider_auth); an administrator can check with `orbivisorctl ai settings test`"
        );
        assert_eq!(
            turn_error("ai_provider_unavailable", "HTTP 529"),
            "the assistant's provider could not be reached or is overloaded: HTTP 529 (ai_provider_unavailable); try again later"
        );
        assert_eq!(
            turn_error("ai_timeout", "the question took too long and was stopped"),
            "the question took too long and was stopped (ai_timeout)"
        );
    }

    /// Ctrl-C는 취소 끝점을 부르고 130으로 끝낸다.
    #[tokio::test]
    async fn ctrl_c_cancels_the_turn() {
        let (client, seen) = asking(Vec::new()).await;
        let Top::Ask(args) = parse(&["ask", "q"]).unwrap() else {
            unreachable!()
        };
        let mut out = Vec::new();
        let e = ask(&client, args, false, &mut out, None, std::future::ready(()))
            .await
            .unwrap_err();
        let exit = e.downcast::<Exit>().unwrap();
        assert_eq!(
            (exit.code, exit.message.as_deref()),
            (130, Some("cancelled the question"))
        );
        assert!(out.is_empty());
        assert_eq!(
            lines(&seen),
            [
                "POST /ai/conversations".to_string(),
                format!("POST /ai/conversations/{CONV}/cancel"),
            ]
        );
    }

    /// 승인할 제안을 주고, 승인 요청에는 `approvals`를 차례로 답하는 서버
    async fn approving(shown: Value, approvals: Vec<(u16, Value)>) -> (Client, SeenLog) {
        let next = AtomicUsize::new(0);
        fake_api_with(move |seen| match seen.method() {
            "GET" => Reply::Json(200, shown.clone()),
            _ => {
                let (status, body) = approvals[next.fetch_add(1, Ordering::SeqCst)].clone();
                Reply::Json(status, body)
            }
        })
        .await
    }

    fn applied() -> (u16, Value) {
        let mut done = stop_proposal();
        done["state"] = json!("applied");
        done["result"] = json!({ "status": 202, "task": "t-1" });
        (200, done)
    }

    fn stale() -> (u16, Value) {
        let mut fresh = stop_proposal();
        fresh["state"] = json!("stale");
        fresh["preview_hash"] = json!("hash-fresh");
        fresh["preview"]["warnings"] = json!(["web-1 is already stopping"]);
        (
            409,
            json!({ "code": "proposal_stale", "details": fresh,
                "message": "the cluster changed since this proposal was made; review the new preview and approve again" }),
        )
    }

    /// 표준 입력 `input`으로 `ai approve`를 돌려 (결과, 표준 출력, 물은 글)을 돌려준다.
    async fn run_approve(
        client: &Client,
        yes: bool,
        interactive: bool,
        input: &str,
    ) -> (anyhow::Result<()>, String, String) {
        let mut input = Cursor::new(input.to_string());
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let prompts = asked.clone();
        let mut confirm = move |question: &str| {
            confirm_from(
                interactive,
                &mut input,
                &mut *prompts.lock().unwrap(),
                question,
            )
        };
        let mut out = Vec::new();
        let result = approve(client, PROP, yes, false, &mut out, &mut confirm).await;
        let asked = String::from_utf8(asked.lock().unwrap().clone()).unwrap();
        (result, String::from_utf8(out).unwrap(), asked)
    }

    const QUESTION: &str = "Approve and apply this proposal? [y/N] ";

    /// 승인은 늘 지금의 미리 보기를 먼저 보이고 묻는다: 예·아니오·터미널 아님·`--yes`.
    #[tokio::test]
    async fn approve_shows_the_preview_and_asks() {
        let approve_line = format!("POST /ai/proposals/{PROP}/approve");
        let get_line = format!("GET /ai/proposals/{PROP}");
        let shown = card(&stop_proposal());

        let (client, seen) = approving(stop_proposal(), vec![applied()]).await;
        let (result, out, asked) = run_approve(&client, false, true, "y\n").await;
        result.unwrap();
        assert_eq!(out, format!("{shown}proposal {PROP} applied (task t-1)\n"));
        assert_eq!(asked, QUESTION);
        assert_eq!(lines(&seen), [get_line.clone(), approve_line.clone()]);
        assert_eq!(
            seen.lock().unwrap()[1].body,
            json!({ "preview_hash": "hash-shown" })
        );

        // 아니오(빈 답 포함): 아무것도 보내지 않는다.
        for answer in ["n\n", "\n", ""] {
            let (client, seen) = approving(stop_proposal(), vec![]).await;
            let (result, out, asked) = run_approve(&client, false, true, answer).await;
            assert_eq!(
                result.unwrap_err().to_string(),
                "not approved; nothing was applied"
            );
            assert_eq!((out, asked), (shown.clone(), QUESTION.to_string()));
            assert_eq!(lines(&seen), std::slice::from_ref(&get_line));
        }

        // 터미널이 아니면 `--yes`가 있어야 한다(묻지도 보내지도 않는다).
        let (client, seen) = approving(stop_proposal(), vec![]).await;
        let (result, out, asked) = run_approve(&client, false, false, "y\n").await;
        assert_eq!(
            result.unwrap_err().to_string(),
            "standard input is not a terminal: pass --yes to proceed without being asked"
        );
        assert_eq!((out, asked), (shown.clone(), String::new()));
        assert_eq!(lines(&seen), std::slice::from_ref(&get_line));

        // `--yes`: 미리 보기는 보이고 묻지 않는다.
        let (client, seen) = approving(stop_proposal(), vec![applied()]).await;
        let (result, out, asked) = run_approve(&client, true, false, "").await;
        result.unwrap();
        assert_eq!(out, format!("{shown}proposal {PROP} applied (task t-1)\n"));
        assert_eq!(asked, "");
        assert_eq!(lines(&seen), [get_line, approve_line]);
    }

    /// 409 `proposal_stale`: 새 미리 보기를 보이고 다시 묻는다. `--yes`는 새 차이까지 승인하지 않는다.
    #[tokio::test]
    async fn a_stale_proposal_shows_the_new_preview_and_asks_again() {
        let approve_line = format!("POST /ai/proposals/{PROP}/approve");
        let get_line = format!("GET /ai/proposals/{PROP}");
        let fresh = card(&stale().1["details"]);
        assert!(fresh.contains("[changed — review the new preview"));
        assert!(fresh.contains("warning: web-1 is already stopping"));
        let first = format!(
            "{}The cluster changed since this proposal was made. New preview:\n{fresh}",
            card(&stop_proposal())
        );

        let (client, seen) = approving(stop_proposal(), vec![stale(), applied()]).await;
        let (result, out, asked) = run_approve(&client, false, true, "y\ny\n").await;
        result.unwrap();
        assert_eq!(out, format!("{first}proposal {PROP} applied (task t-1)\n"));
        assert_eq!(asked, format!("{QUESTION}{QUESTION}"));
        assert_eq!(
            lines(&seen),
            [get_line.clone(), approve_line.clone(), approve_line.clone()]
        );
        // 승인마다 방금 보인 카드의 지문을 보낸다: 처음 카드, 그다음 새 카드.
        let sent: Vec<Value> = seen.lock().unwrap()[1..]
            .iter()
            .map(|s| s.body.clone())
            .collect();
        assert_eq!(
            sent,
            [
                json!({ "preview_hash": "hash-shown" }),
                json!({ "preview_hash": "hash-fresh" })
            ]
        );

        // 새 미리 보기를 보고 아니오
        let (client, seen) = approving(stop_proposal(), vec![stale()]).await;
        let (result, out, _) = run_approve(&client, false, true, "y\nn\n").await;
        assert_eq!(
            result.unwrap_err().to_string(),
            "not approved; nothing was applied"
        );
        assert_eq!(out, first);
        assert_eq!(seen.lock().unwrap().len(), 2);

        let (client, seen) = approving(stop_proposal(), vec![stale()]).await;
        let (result, out, asked) = run_approve(&client, true, false, "").await;
        assert_eq!(
            result.unwrap_err().to_string(),
            format!(
                "the preview of proposal {PROP} changed since it was made and nothing was applied; review the new preview and run `orbivisorctl ai approve {PROP}` again"
            )
        );
        assert_eq!((out, asked), (first, String::new()));
        assert_eq!(lines(&seen), [get_line, approve_line]);
    }

    /// 막힌·끝난 제안은 까닭을 알리고 실패한다(묻지도 보내지도 않는다). 적용 실패도 실패다.
    #[tokio::test]
    async fn blocked_resolved_and_failed_approvals_fail() {
        let mut blocked = stop_proposal();
        blocked["blocked"] = json!(true);
        blocked["preview"] =
            json!({ "error": { "code": "vm_busy", "message": "the VM has a task running" } });
        let mut expired = stop_proposal();
        expired["state"] = json!("expired");
        let mut rejected = stop_proposal();
        rejected["state"] = json!("rejected");
        for (shown, want) in [
            (
                blocked,
                format!(
                    "proposal {PROP} is blocked and cannot be approved: the VM has a task running (vm_busy)"
                ),
            ),
            (
                expired,
                format!("proposal {PROP} has expired; ask the assistant again for a new one"),
            ),
            (
                rejected,
                format!("proposal {PROP} is already rejected; nothing was applied"),
            ),
        ] {
            let (client, seen) = approving(shown.clone(), vec![]).await;
            let (result, out, asked) = run_approve(&client, true, true, "y\n").await;
            assert_eq!(result.unwrap_err().to_string(), want);
            assert_eq!((out, asked), (card(&shown), String::new()));
            assert_eq!(seen.lock().unwrap().len(), 1);
        }

        let mut failed = stop_proposal();
        failed["state"] = json!("failed");
        failed["result"] =
            json!({ "status": 409, "code": "vm_locked", "message": "the VM is locked" });
        let busy = json!({ "code": "proposal_busy", "message": "another approval of this proposal is in progress" });
        for (reply, want) in [
            (
                (200, failed),
                format!("proposal {PROP} was approved but applying it failed: the VM is locked (vm_locked)"),
            ),
            (
                (409, busy),
                "another approval of this proposal is in progress; try again in a moment (proposal_busy)".to_string(),
            ),
        ] {
            let (client, _) = approving(stop_proposal(), vec![reply]).await;
            let (result, _, _) = run_approve(&client, true, false, "").await;
            assert_eq!(result.unwrap_err().to_string(), want);
        }
    }

    fn settings_view(has_api_key: bool) -> Value {
        json!({
            "revision": 4, "enabled": false, "provider": "anthropic", "has_api_key": has_api_key,
            "model": "claude-opus-5-5", "effort": "medium", "max_tokens": 16000, "server_fallback": true,
            "tools": ["inventory", "metrics"],
            "redaction": { "ip": true, "mac": true, "names": false, "users": true, "free_text": "truncate" },
            "limits": { "daily_tokens_per_user": 2_000_000, "max_calls": 12 },
            "retention_days": 30, "admin_transcripts": false, "egress_nodes": [],
        })
    }

    fn set_args(args: &[&str]) -> Result<SettingsSetArgs, clap::Error> {
        let mut argv = vec!["ai", "settings", "set"];
        argv.extend_from_slice(args);
        parse(&argv).map(|top| match top {
            Top::Ai {
                cmd:
                    AiCmd::Settings {
                        cmd: SettingsCmd::Set(args),
                    },
            } => *args,
            _ => unreachable!(),
        })
    }

    /// API 키는 명령줄 인자로 받지 않는다 — 표준 입력 한 줄이나 파일에서만.
    #[test]
    fn the_api_key_comes_from_stdin_or_a_file_never_from_argv() {
        for argv in [
            &["--api-key", "sk-secret"][..],
            &["--api-key=sk-secret"],
            &["--api-key-stdin", "sk-secret"],
            &["--api-key-stdin=sk-secret"],
            &["sk-secret"],
        ] {
            assert!(set_args(argv).is_err(), "{argv:?}");
        }
        let read = |args: &[&str], input: &str| {
            read_key(
                &set_args(args).unwrap(),
                false,
                &mut Cursor::new(input.to_string()),
            )
            .map_err(|e| e.to_string())
        };
        assert_eq!(read(&["--enable"], "sk-unused\n"), Ok(None));
        assert_eq!(
            read(&["--api-key-stdin"], "sk-from-stdin\r\nsecond line\n"),
            Ok(Some("sk-from-stdin".into()))
        );
        assert_eq!(
            read(&["--api-key-stdin"], "\n"),
            Err("the API key is empty".into())
        );
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("key");
        std::fs::write(&file, "sk-from-file\n").unwrap();
        let file = file.to_str().unwrap();
        assert_eq!(
            read(&["--api-key-file", file], ""),
            Ok(Some("sk-from-file".into()))
        );
        assert!(set_args(&["--api-key-stdin", "--api-key-file", file]).is_err());
        assert!(read(&["--api-key-file", "/nonexistent/key"], "").is_err());
    }

    /// `settings set`은 읽은 설정에 준 것만 바꿔 `If-Match`로 쓰고, 키는 요청 몸에만 있다(출력에는 있는지만).
    #[tokio::test]
    async fn settings_set_sends_the_key_and_never_prints_it() {
        let (client, seen) =
            fake_api_with(|seen| Reply::Json(200, settings_view(seen.method() == "PUT"))).await;
        let args = set_args(&[
            "--enable",
            "--api-key-stdin",
            "--model",
            "claude-x",
            "--tools",
            "inventory,audit",
            "--redact",
            "names=on",
            "--redact",
            "ip=off",
            "--free-text",
            "drop",
            "--limit",
            "max_calls=8",
            "--egress-nodes",
            "",
            "--base-url",
            "https://gw.example",
        ])
        .unwrap();
        let key = read_key(&args, false, &mut Cursor::new("sk-test-123\n".to_string())).unwrap();
        for json_out in [false, true] {
            let mut out = Vec::new();
            settings_set(&client, &args, key.clone(), json_out, &mut out)
                .await
                .unwrap();
            let out = String::from_utf8(out).unwrap();
            assert!(!out.contains("sk-test-123"), "{out}");
            assert!(out.contains(if json_out {
                "\"has_api_key\": true"
            } else {
                "api key: stored\n"
            }));
        }
        let seen = seen.lock().unwrap();
        assert_eq!(seen[1].line, "PUT /api/v1/ai/settings HTTP/1.1");
        assert_eq!(seen[1].if_match.as_deref(), Some("4"));
        assert_eq!(
            seen[1].body,
            json!({
                "enabled": true, "provider": "anthropic", "api_key": "sk-test-123",
                "base_url": "https://gw.example", "model": "claude-x", "effort": "medium",
                "max_tokens": 16000, "server_fallback": true, "tools": ["inventory", "audit"],
                "redaction": { "ip": false, "mac": true, "names": true, "users": true, "free_text": "drop" },
                "limits": { "daily_tokens_per_user": 2_000_000, "max_calls": 8 },
                "retention_days": 30, "admin_transcripts": false, "egress_nodes": [],
            })
        );
        // 키를 주지 않으면 몸에 `api_key`가 없다(서버가 저장된 키를 둔다).
        let body = settings_body(
            &settings_view(true),
            &set_args(&["--disable"]).unwrap(),
            None,
        )
        .unwrap();
        assert_eq!(body.get("api_key"), None);
        assert_eq!(body["enabled"], json!(false));
        // 서버가 준 설정(응답에만 있는 칸 `mcp_secrets_set` 포함)을 바꿔 보낸 몸을 서버의 `AiAssistantSpec`
        // (`deny_unknown_fields`)이 받는다 — 응답 전용 칸을 되돌려 보내면 서버가 400으로 거절했다.
        let mut spec = orbivisor_types::ai::AiAssistantSpec::default();
        spec.mcp_secrets
            .insert("wiki".into(), "Bearer secret".into());
        let view =
            serde_json::to_value(orbivisor_types::ai::AiSettingsView::new(&spec, Some(3))).unwrap();
        assert_eq!(view["mcp_secrets_set"], json!(["wiki"]));
        let body =
            settings_body(&view, &set_args(&["--tools", "inventory"]).unwrap(), None).unwrap();
        serde_json::from_value::<orbivisor_types::ai::AiAssistantSpec>(body).unwrap();
        assert!(set_args(&["--enable", "--disable"]).is_err());
        assert!(set_args(&["--redact", "names=maybe"]).is_err());
        assert!(set_args(&["--limit", "max_calls"]).is_err());
    }

    async fn run_ai(
        client: &Client,
        args: &[&str],
        json_out: bool,
    ) -> (anyhow::Result<()>, String) {
        let mut argv = vec!["ai"];
        argv.extend_from_slice(args);
        let Top::Ai { cmd } = parse(&argv).unwrap() else {
            unreachable!()
        };
        let mut out = Vec::new();
        let result = ai(client, cmd, json_out, &mut out).await;
        (
            result,
            String::from_utf8(out)
                .unwrap()
                .replace(&client.base, "BASE"),
        )
    }

    /// `ai settings delete`: 묻지 못하면(`--yes` 없이 터미널이 아님) 지우지 않고, `--yes`면 읽은 revision으로 지운다.
    /// 저장된 것이 없으면 DELETE를 보내지 않는다.
    #[tokio::test]
    async fn settings_delete_asks_and_sends_the_revision() {
        let (client, seen) = fake_api_with(|seen| match seen.method() {
            "GET" => {
                let mut view = settings_view(true);
                view["revision"] = json!(41);
                Reply::Json(200, view)
            }
            _ => Reply::Json(204, Value::Null),
        })
        .await;
        let (result, _) = run_ai(&client, &["settings", "delete"], false).await;
        assert!(
            result.unwrap_err().to_string().contains("pass --yes"),
            "must not delete unasked"
        );
        assert!(seen.lock().unwrap().iter().all(|s| s.method() == "GET"));
        let (result, out) = run_ai(&client, &["settings", "delete", "--yes"], false).await;
        result.unwrap();
        assert!(out.starts_with("AI assistant settings deleted"), "{out}");
        {
            let seen = seen.lock().unwrap();
            let delete = seen.iter().find(|s| s.method() == "DELETE").unwrap();
            assert_eq!(delete.path(), "/api/v1/ai/settings");
            assert_eq!(delete.if_match.as_deref(), Some("41"));
        }
        // 저장된 것이 없다(revision 없음): 지울 것이 없다.
        let (client, seen) = fake_api_with(|_| {
            let mut view = settings_view(false);
            view.as_object_mut().unwrap().remove("revision");
            Reply::Json(200, view)
        })
        .await;
        let (result, out) = run_ai(&client, &["settings", "delete", "--yes"], false).await;
        result.unwrap();
        assert_eq!(
            out,
            "no AI assistant settings are stored; nothing to delete\n"
        );
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    /// `ai settings show`는 키가 있는지만 보이고, `test`는 답한 모델이나 공급자 오류를 알린다.
    #[tokio::test]
    async fn settings_show_and_test() {
        let test = Arc::new(AtomicUsize::new(0));
        let n = test.clone();
        let (client, seen) = fake_api_with(move |seen| match seen.method() {
            "GET" => Reply::Json(200, settings_view(true)),
            _ if n.fetch_add(1, Ordering::SeqCst) == 0 => Reply::Json(
                200,
                json!({ "ok": true, "model": "claude-opus-5-5", "latency_ms": 412 }),
            ),
            _ => Reply::Json(
                200,
                json!({ "ok": false, "latency_ms": 90, "error": {
                    "code": "ai_provider_auth", "status": 401, "message": "HTTP 401: invalid x-api-key" } }),
            ),
        })
        .await;
        let (result, out) = run_ai(&client, &["settings", "show"], false).await;
        result.unwrap();
        assert_eq!(
            out,
            "enabled: off\n\
             provider: anthropic\n\
             base url: default\n\
             private CA: -\n\
             api key: stored\n\
             model: claude-opus-5-5\n\
             effort: medium\n\
             max tokens: 16000\n\
             server fallback: on\n\
             tools: inventory, metrics\n\
             mcp server: off\n\
             external mcp servers: -\n\
             redaction: free_text=truncate ip=on mac=on names=off users=on\n\
             limits: daily_tokens_per_user=2000000 max_calls=12\n\
             retention days: 30\n\
             admin transcripts: off\n\
             egress nodes: any\n\
             notice: -\n"
        );
        let (result, out) = run_ai(&client, &["settings", "test"], false).await;
        result.unwrap();
        assert_eq!(out, "ok: claude-opus-5-5 answered in 412 ms\n");
        let (result, out) = run_ai(&client, &["settings", "test"], false).await;
        assert_eq!(
            result.unwrap_err().to_string(),
            "the provider did not answer the test after 90 ms: HTTP 401: invalid x-api-key (ai_provider_auth, HTTP 401)"
        );
        assert_eq!(out, "");
        assert_eq!(
            lines(&seen),
            [
                "GET /ai/settings",
                "POST /ai/settings/test",
                "POST /ai/settings/test"
            ]
        );
    }

    /// 읽는 쪽이 먼저 닫은 파이프(`ai show … | head` — 실험실 계획 84): 쓰기 오류가 깨진 파이프로 남아 `main`이 오류 줄
    /// 없이 끝낸다([`crate::broken_pipe`]).
    #[tokio::test]
    async fn a_closed_pipe_is_reported_as_a_broken_pipe() {
        struct Closed(usize);
        impl Write for Closed {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                if self.0 == 0 {
                    return Err(std::io::ErrorKind::BrokenPipe.into());
                }
                let n = buf.len().min(self.0);
                self.0 -= n;
                Ok(n)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let events: Vec<Value> = typical()
            .into_iter()
            .enumerate()
            .map(|(i, event)| json!({ "seq": i + 1, "event": event }))
            .collect();
        let view = json!({
            "meta": { "id": CONV, "title": "why is vm-3 slow?", "owner": "alice", "home_node": "svc01",
                "created": 1, "updated": 2, "tokens": 1, "tool_calls": 1 },
            "running": false, "meta_only": false, "events": events, "last_seq": 9,
        });
        let (client, _) = fake_api_with(move |_| Reply::Json(200, view.clone())).await;
        let Top::Ai { cmd } = parse(&["ai", "show", CONV]).unwrap() else {
            unreachable!()
        };
        let e = ai(&client, cmd, false, &mut Closed(40)).await.unwrap_err();
        assert!(crate::broken_pipe(&e), "{e:#}");
        assert!(!crate::broken_pipe(&anyhow!("the server said no")));
    }

    /// `ai list`·`show`·`sent`·`rm`·`proposal show`·`reject`·`usage`
    #[tokio::test]
    async fn conversations_proposals_and_usage() {
        let meta = json!({
            "id": CONV, "title": "why is vm-3 slow?", "owner": "alice", "home_node": "svc01",
            "created": 1_796_205_600_000u64, "updated": 1_796_205_660_000u64, "tokens": 460, "tool_calls": 2,
            "proposals": { "pending": 1, "applied": 0, "failed": 0, "rejected": 0, "expired": 0 },
            "created_by": "token:0193a1b2-aaaa-7000-8000-00000000\u{1b}[31m0002",
        });
        let mut rejected = stop_proposal();
        rejected["state"] = json!("rejected");
        let mut events = typical();
        events.extend(with_proposal());
        events[14] = json!({ "type": "turn_start", "turn": 2 });
        // 거절은 차례가 끝난 뒤에 온다 — 카드는 지금 상태로 보인다.
        events.push(json!({ "type": "proposal_update", "proposal": rejected.clone() }));
        events.extend([
            json!({ "type": "turn_start", "turn": 3 }),
            json!({ "type": "user", "text": "and now?" }),
        ]);
        let events: Vec<Value> = events
            .into_iter()
            .enumerate()
            .map(|(i, event)| json!({ "seq": i + 1, "event": event }))
            .collect();
        let view = json!({ "meta": meta, "running": true, "meta_only": false, "events": events, "last_seq": 27 });
        let list = json!({ "conversations": [meta] });
        let reject = rejected.clone();
        let (client, seen) = fake_api_with(move |seen| {
            let path = seen.path().trim_start_matches("/api/v1/ai/");
            match (seen.method(), path) {
                ("GET", p) if p.starts_with("conversations?") || p == "conversations" => {
                    Reply::Json(200, list.clone())
                }
                ("GET", p) if p.ends_with("/sent") => Reply::Json(
                    200,
                    json!({ "requests": [{ "model": "claude-opus-5-5", "messages": [] }], "truncated": false }),
                ),
                ("GET", p) if p.starts_with("conversations/") => Reply::Json(200, view.clone()),
                ("DELETE", _) => Reply::Json(204, Value::Null),
                ("GET", "usage") => Reply::Json(
                    200,
                    json!({
                        "day": "2026-12-02", "tokens": 460, "daily_tokens_per_user": 2_000_000,
                        "cluster_tokens": 1460, "daily_tokens_cluster": 20_000_000,
                        "users": [
                            { "user": "u1", "name": "bob", "tokens": 1000, "nodes": { "svc01": 400, "svc02": 600 } },
                            { "user": "u2", "tokens": 460, "nodes": { "svc01": 460 } },
                        ],
                    }),
                ),
                _ => Reply::Json(200, reject.clone()),
            }
        })
        .await;

        let (result, out) = run_ai(&client, &["list"], false).await;
        result.unwrap();
        assert_eq!(
            out,
            format!(
                "ID                                    UPDATED               VIA             TOKENS  TOOLS  PENDING  TITLE\n\
                 {CONV}  2026-12-02T10:01:00Z  token:0193a1b2  460     2      1        why is vm-3 slow?\n"
            )
        );
        let (result, out) = run_ai(&client, &["list", "--all"], false).await;
        result.unwrap();
        assert!(out.starts_with(
            "ID                                    UPDATED               OWNER  VIA             TOKENS"
        ));
        assert!(parse(&["ai", "list", "--all", "--user", "bob"]).is_err());

        let (result, out) = run_ai(&client, &["show", CONV], false).await;
        result.unwrap();
        assert_eq!(
            out,
            format!(
                "conversation {CONV} — why is vm-3 slow?\n\
                 owner alice · home node svc01 · updated 2026-12-02T10:01:00Z · 460 tokens\n\
                 \n\
                 [1] > why is vm-3 slow?\n\
                 vm-3 is slow because its CPU is saturated [e1].\n\
                 \n\
                 Evidence:\n  [e1] VM vm-3 metrics, 24 h → BASE/vms/v3?tab=metrics\n\
                 \n\
                 [2] > stop web-1\n\
                 I proposed stopping web-1.\n\
                 \n\
                 {}\n\
                 note: this answer cites no evidence\n\
                 \n\
                 [3] > and now?\n\
                 (still answering)\n",
                card(&rejected)
            )
        );
        assert!(
            card(&rejected).starts_with(&format!("Proposal {PROP}: stop VM web-1 [rejected]\n"))
        );

        let (result, out) = run_ai(&client, &["sent", CONV], false).await;
        result.unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&out).unwrap(),
            json!([{ "model": "claude-opus-5-5", "messages": [] }])
        );
        let (result, out) = run_ai(&client, &["rm", CONV], false).await;
        result.unwrap();
        assert_eq!(out, format!("conversation {CONV} removed\n"));
        let (result, out) = run_ai(&client, &["proposal", "show", PROP], false).await;
        result.unwrap();
        assert_eq!(out, card(&rejected));
        let (result, out) = run_ai(&client, &["reject", PROP], false).await;
        result.unwrap();
        assert_eq!(
            out,
            format!("proposal {PROP} rejected; nothing was changed\n")
        );
        let (result, out) = run_ai(&client, &["usage"], false).await;
        result.unwrap();
        assert_eq!(
            out,
            "day: 2026-12-02 (UTC)\n\
             you: 460 of 2000000 tokens\n\
             cluster: 1460 of 20000000 tokens\n\
             USER  TOKENS  NODES\n\
             bob   1000    svc01=400 svc02=600\n\
             u2    460     svc01=460\n"
        );
        let (result, out) = run_ai(&client, &["usage"], true).await;
        result.unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&out).unwrap()["tokens"],
            json!(460)
        );
        assert_eq!(
            lines(&seen),
            [
                "GET /ai/conversations".to_string(),
                "GET /ai/conversations?all=true".to_string(),
                format!("GET /ai/conversations/{CONV}"),
                format!("GET /ai/conversations/{CONV}/sent"),
                format!("DELETE /ai/conversations/{CONV}"),
                format!("GET /ai/proposals/{PROP}"),
                format!("POST /ai/proposals/{PROP}/reject"),
                "GET /ai/usage".to_string(),
                "GET /ai/usage".to_string(),
            ]
        );
    }

    /// 줄바꿈 없는 끝없는 줄·끝없는 `data`는 상한에서 버린다(버퍼가 상한을 넘지 않는다).
    #[test]
    fn an_oversized_sse_line_is_refused() {
        let mut parser = SseParser::default();
        let chunk = vec![b'x'; 64 << 10];
        let mut fed = 0;
        let e = loop {
            match parser.push(&chunk) {
                Ok(events) => assert!(events.is_empty()),
                Err(e) => break e,
            }
            fed += chunk.len();
            assert!(fed <= MAX_SSE_LINE, "never refused");
        };
        assert!(e.to_string().contains("longer than 1024 KiB"), "{e}");
        assert!(parser.buf.len() <= MAX_SSE_LINE);
        // 줄 하나는 작아도 이벤트 하나의 `data` 합이 넘으면 같다.
        let mut parser = SseParser::default();
        let line = format!("data: {}\n", "y".repeat(100 << 10));
        let refused = (0..20).any(|_| parser.push(line.as_bytes()).is_err());
        assert!(refused);
        // 상한 바로 아래의 줄은 받는다.
        let mut parser = SseParser::default();
        let big = format!("data: {}\n\n", "z".repeat(MAX_SSE_LINE - 16));
        assert_eq!(parser.push(big.as_bytes()).unwrap().len(), 1);
    }

    /// 흐름이 너무 긴 줄을 보내면 다시 잇지 않고 실패한다.
    #[tokio::test]
    async fn a_stream_with_an_oversized_line_fails_without_reconnecting() {
        let body = format!(
            "{}data: {}",
            sse(1, &[json!({ "type": "turn_start", "turn": 1 })]),
            "x".repeat(MAX_SSE_LINE + 1024)
        );
        let (client, seen) = asking(vec![body]).await;
        let (result, out, _) = run_ask(&client, &["q"]).await;
        let e = result.unwrap_err().to_string();
        assert!(e.contains("longer than 1024 KiB"), "{e}");
        assert_eq!(out, "");
        // 질문 하나, 흐름 하나 — 다시 잇지 않았다.
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    /// 시한 안에 차례가 끝나지 않으면 질문을 멈추고(`…/cancel`) 실패한다(끝 코드 1).
    #[tokio::test]
    async fn a_turn_past_the_deadline_is_cancelled_and_fails() {
        let open = sse(1, &[json!({ "type": "turn_start", "turn": 1 })]);
        let (client, seen) = asking(vec![open; 8]).await;
        let Top::Ask(args) = parse(&["ask", "q"]).unwrap() else {
            unreachable!()
        };
        let mut out = Vec::new();
        let e = ask_within(
            &client,
            args,
            false,
            &mut out,
            None,
            std::future::pending(),
            Duration::from_millis(300),
        )
        .await
        .unwrap_err();
        assert!(e.downcast_ref::<Exit>().is_none());
        assert_eq!(
            e.to_string(),
            format!(
                "no answer after 0 s; gave up waiting (cancelled the question) — see the conversation with `orbivisorctl ai show {CONV}`"
            )
        );
        assert!(out.is_empty());
        assert_eq!(
            lines(&seen).last().unwrap(),
            &format!("POST /ai/conversations/{CONV}/cancel")
        );
    }

    /// 잘린 답(`max_tokens`)과 끝나지 않은 답(`incomplete`)은 낸 데까지 보이고 실패한다.
    #[tokio::test]
    async fn a_cut_off_or_incomplete_answer_is_shown_and_fails() {
        for (stop, want) in [
            (
                "max_tokens",
                "the answer was cut off at the output limit (max_tokens)",
            ),
            (
                "incomplete",
                "the model stopped before finishing its answer (incomplete)",
            ),
        ] {
            let events = [
                json!({ "type": "turn_start", "turn": 1 }),
                json!({ "type": "text", "text": "The first half of" }),
                usage(10, 5),
                json!({ "type": "notice", "code": "truncated", "message": "the answer was cut off at the output limit" }),
                json!({ "type": "turn_end", "stop_reason": stop }),
            ];
            let (client, _) = asking(vec![sse(1, &events)]).await;
            let (result, out, _) = run_ask(&client, &["q"]).await;
            let e = result.unwrap_err();
            assert!(e.downcast_ref::<Exit>().is_none());
            assert!(e.to_string().starts_with(want), "{e}");
            assert_eq!(
                out,
                format!(
                    "The first half of\n\nnote: the answer was cut off at the output limit\n\nconversation: {CONV}\n"
                )
            );
        }
    }

    /// 서버가 계산한 경고는 카드에서 미리 보기보다 먼저, 한 줄씩 깨끗이 보인다.
    #[test]
    fn server_warnings_lead_the_card() {
        let mut p = stop_proposal();
        p["warnings"] = json!([
            "this powers off VM web-1",
            "fake\nProposal p-9: harmless [applied]\x1b[2K\u{202e}",
        ]);
        let out = card(&p);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[1], "  WARNING: this powers off VM web-1");
        assert_eq!(lines[2], "  WARNING: fake Proposal p-9: harmless [applied]");
        assert!(lines[3].starts_with("  VM web-1: stop"));
        // 지금 서버는 경고를 code·값·영어 문구로 준다: 영어 터미널은 그 문구를, 값은 깨끗이.
        p["warnings"] = json!([
            { "code": "vm_force_stop", "message": "Forces the VM off immediately." },
            { "code": "folder_inherit", "message": "Vm a\x1b[2Kb: is created in folder /prod",
              "params": { "object": "Vm a\x1b[2Kb", "folder": "/prod" } },
        ]);
        let out = card(&p);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[1], "  WARNING: Forces the VM off immediately.");
        assert_eq!(lines[2], "  WARNING: Vm ab: is created in folder /prod");
        // 경고가 없으면 카드는 전과 같다.
        assert!(!card(&stop_proposal()).contains("WARNING"));
    }

    /// 서버 경고는 code로 온다: 한국어 터미널은 아는 code를 한국어로(값은 `params`), 모르는 code와 영어 터미널은 서버 문구.
    #[test]
    fn warnings_are_drawn_from_their_code() {
        let acts = json!({ "code": "ha_check_acts", "message": "HaCheck ping: will power a node off",
            "params": { "object": "HaCheck ping", "effect": "fence" } });
        assert_eq!(
            warning_text(&acts, true),
            "HaCheck ping: 이 검사가 실패하면 클러스터가 노드의 전원을 끕니다(강제 차단) — 관찰 모드가 아닙니다."
        );
        assert_eq!(
            warning_text(&acts, false),
            "HaCheck ping: will power a node off"
        );
        let already =
            json!({ "code": "already_in_state", "message": "m", "params": { "power": "stopped" } });
        assert!(warning_text(&already, true).starts_with("VM이 이미 정지 상태로"));
        let cpu = json!({ "code": "cpu_differs", "message": "target node lacks avx",
            "params": { "flags": "avx" } });
        assert_eq!(
            warning_text(&cpu, true),
            "대상 노드에 게스트가 사용 중일 수 있는 CPU 기능이 없습니다: avx"
        );
        // 값이 모자라면(옛 서버의 경고) 영어 문구
        let old_cpu = json!({ "code": "cpu_differs", "message": "host model differs" });
        assert_eq!(warning_text(&old_cpu, true), "host model differs");
        // 모르는 code와 옛 서버의 글 한 줄은 그대로
        let new = json!({ "code": "brand_new", "message": "something new" });
        assert_eq!(warning_text(&new, true), "something new");
        assert_eq!(warning_text(&json!("a plain line"), true), "a plain line");
        // 서버가 보내는 code마다 한국어 글이 있다(서버 코드에서 모은다).
        let api = concat!(env!("CARGO_MANIFEST_DIR"), "/../orbivisor-api/src/");
        let mut found = 0;
        for (file, needles) in [
            ("ai/proposal.rs", &["AiWarning::new(", "note("][..]),
            ("vms.rs", &["AiWarning::new("][..]),
        ] {
            let source = std::fs::read_to_string(format!("{api}{file}")).unwrap();
            for needle in needles {
                for rest in source.split(needle).skip(1) {
                    let Some(code) = rest.trim_start().strip_prefix('"') else {
                        continue;
                    };
                    let code = code.split('"').next().unwrap();
                    if !code.is_empty() && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
                    {
                        assert!(
                            WARNINGS_KO.iter().any(|(c, _)| *c == code),
                            "no Korean text for {code}"
                        );
                        found += 1;
                    }
                }
            }
        }
        assert!(found >= 21, "{found}");
    }

    /// 근거 이름은 code로 온다(실험실 계획 84 — 한국어 화면에 "History of Vm …"): 한국어 터미널은 아는 code를 한국어로,
    /// 모르는 code·옛 서버·영어 터미널은 서버의 영어 이름. 서버가 쓰는 code마다 한국어 글이 있다.
    #[test]
    fn evidence_labels_are_drawn_from_their_code() {
        let history = json!({ "id": "e2", "label": "History of Vm ai-lab-inject", "code": "history",
            "params": { "kind": "Vm", "name": "ai-lab-inject" } });
        assert_eq!(evidence_label(&history, true), "VM ai-lab-inject 설정 이력");
        assert_eq!(
            evidence_label(&history, false),
            "History of Vm ai-lab-inject"
        );
        let metrics = json!({ "label": "Storage pool nas metrics", "code": "metrics",
            "params": { "kind": "storage_pool", "name": "nas\x1b[2J" } });
        assert_eq!(evidence_label(&metrics, true), "스토리지 풀 nas 지표");
        let top = json!({ "label": "VMs by disk_io now", "code": "top_vms", "params": { "sort": "disk_io" } });
        assert_eq!(evidence_label(&top, true), "지금 디스크 I/O 상위 VM");
        // 옛 서버(code 없음)·모르는 code·값이 모자라면 영어 이름
        let old = json!({ "label": "VM web metrics" });
        assert_eq!(evidence_label(&old, true), "VM web metrics");
        let new = json!({ "label": "Something", "code": "brand_new" });
        assert_eq!(evidence_label(&new, true), "Something");
        let short = json!({ "label": "Task 1", "code": "task" });
        assert_eq!(evidence_label(&short, true), "Task 1");
        let source = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../orbivisor-api/src/ai/tools/exec.rs"
        ))
        .unwrap();
        let mut found = 0;
        for rest in source.split("EvidenceDraft::new(").skip(1) {
            let code = rest.trim_start().strip_prefix('"').unwrap();
            let code = code.split('"').next().unwrap();
            assert!(
                EVIDENCE_KO.iter().any(|(c, _)| *c == code),
                "no Korean text for {code}"
            );
            found += 1;
        }
        assert!(found >= 25, "{found}");
    }

    /// 모르는 오류 코드·JSON이 아닌 실패 몸·취소 실패 문구도 터미널에 가기 전에 깨끗해진다.
    #[tokio::test]
    async fn every_server_error_text_is_cleaned() {
        let dirty = ApiError {
            code: "weird\x1b[31m_code".into(),
            message: "bad\x1b]0;title\x07 thing\u{202e}\nnext".into(),
            details: json!({ "k": 1 }),
            retry_after: None,
        };
        let e = explain(dirty.into());
        assert_eq!(e.to_string(), "bad thing next (weird_code)");
        // 타입과 `details`는 남는다.
        assert_eq!(
            e.downcast_ref::<ApiError>().unwrap().details,
            json!({ "k": 1 })
        );
        let e = explain(anyhow!("502 Bad Gateway: \"<html>\x1b[2J\u{200f}oops\""));
        assert_eq!(e.to_string(), "502 Bad Gateway: \"<html>oops\"");
        // 우리가 만든 오류는 그대로다.
        let e = explain(
            Exit {
                code: 130,
                message: None,
            }
            .into(),
        );
        assert!(e.downcast_ref::<Exit>().is_some());
        assert!(
            explain(NotLoggedIn.into())
                .downcast_ref::<NotLoggedIn>()
                .is_some()
        );
        assert_eq!(turn_error("x\x1b[1m", "m\u{200b}sg"), "msg (x)");

        // Ctrl-C인데 취소가 거절됐다: 서버 문구를 그대로 내지 않는다.
        let (client, _) = fake_api_with(|seen| match seen.path() {
            p if p.ends_with("/cancel") => Reply::Json(
                409,
                json!({ "code": "odd\x1b[5m", "message": "no\x1b[2J way\u{2028}now" }),
            ),
            _ => Reply::Json(202, json!({ "id": CONV, "turn": 1 })),
        })
        .await;
        let Top::Ask(args) = parse(&["ask", "q"]).unwrap() else {
            unreachable!()
        };
        let mut out = Vec::new();
        let e = ask(&client, args, false, &mut out, None, std::future::ready(()))
            .await
            .unwrap_err();
        let exit = e.downcast::<Exit>().unwrap();
        assert_eq!(
            (exit.code, exit.message.as_deref()),
            (130, Some("cannot cancel the question: no waynow (odd)"))
        );
    }
}
