//! 대화 파일과 사용량 파일(계획 84 §4.5·§7). 대화는 **집 노드의 로컬 파일**이다 — Raft에 두지 않는다.
//!
//! - `{dir}/conversations/{user_id}/{conversation_id}.jsonl`(0600, 디렉터리 0700), 한 줄 = [`Line`](`v: 1`, `seq`).
//!   **덧붙이기만** 한다. 화면 기록(`event` 줄 — SSE 이벤트 그대로, `seq`가 SSE `id:`)과 API 기록(`api_message` 줄 —
//!   공급자와 주고받은 메시지 그대로, 가린 뒤)은 같은 파일의 다른 보기다. API 기록의 끝 자르기(취소·거절·오류)도 줄을
//!   지우지 않고 `cut` 줄을 덧붙인다.
//! - `sent` 줄은 모델 호출마다 하나다: 요청 몸에서 `messages`를 뺀 머리(앞 호출과 같으면 생략)와 메시지 수. 보낸 몸은
//!   파일을 처음부터 따라가며 그때의 API 기록으로 다시 만든다([`sent_bodies`]) — 몸을 통째로 적으면 호출마다 기록 전체가
//!   되풀이된다. API 키는 요청 머리에만 있어 어느 줄에도 없다.
//! - `{dir}/usage/{YYYY-MM-DD}.json`: 그날(UTC) 이 노드가 쓴 토큰의 사용자별 합.

use crate::ai::Locked;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use orbivisor_types::ai::{AiAssistantSpec, AiEvent, AiSeqEvent};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::proposal::StoredProposal;
use super::redact::Pseudonyms;

/// 대화 파일 줄의 판
pub const VERSION: u8 = 1;
/// 사용량 파일을 두는 날 수
pub const USAGE_DAYS: u64 = 90;
/// `sent` 보기의 최대 바이트(넘으면 오래된 요청부터 뺀다)
pub const MAX_SENT_BYTES: usize = 8 << 20;

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// 유닉스 밀리초의 날(`YYYY-MM-DD`, UTC)
pub fn day_of(ms: u64) -> String {
    let date = time::OffsetDateTime::from_unix_timestamp((ms / 1000) as i64)
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH)
        .date();
    format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        u8::from(date.month()),
        date.day()
    )
}

/// 유닉스 밀리초의 RFC 3339 시각(UTC, 초까지)
pub fn rfc3339(ms: u64) -> String {
    let t = time::OffsetDateTime::from_unix_timestamp((ms / 1000) as i64)
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    format!(
        "{}T{:02}:{:02}:{:02}Z",
        day_of(ms),
        t.hour(),
        t.minute(),
        t.second()
    )
}

/// 대화 파일의 한 줄
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub v: u8,
    pub seq: u64,
    /// 유닉스 밀리초
    pub time: u64,
    #[serde(flatten)]
    pub record: Record,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum Record {
    /// 첫 줄: 주인·제목·대화를 시작할 때의 설정(API 키·CA 없이)과 그 지문. 대화는 이 설정으로 끝까지 간다.
    Meta {
        id: Uuid,
        owner: Uuid,
        owner_name: String,
        title: String,
        fingerprint: String,
        settings: Box<AiAssistantSpec>,
        /// 대화를 만든 API 토큰(세션이 만들었으면 없음 — 이 칸이 없는 옛 파일도 세션이 만든 것으로 본다). 토큰 요청은
        /// 그 토큰이 만든 대화만 본다.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<Uuid>,
    },
    /// 화면 이벤트(SSE로 나간 것 그대로 — 가명을 푼 글)
    Event { turn: u32, event: AiEvent },
    /// API 기록에 붙인 메시지(가린 뒤). assistant 메시지는 받은 블록 그대로다.
    ApiMessage { turn: u32, message: Value },
    /// API 기록의 끝을 잘랐다: 앞 `keep`개만 남는다.
    Cut { turn: u32, keep: usize },
    /// 공급자에 보낸 요청 하나: `messages`를 뺀 몸(앞 요청과 같으면 없음)과 그때의 메시지 수
    Sent {
        turn: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head: Option<Value>,
        messages: usize,
    },
    /// 가명 표(더해졌을 때 통째로 — 마지막 줄이 지금 표다). 이 파일 밖으로 나가지 않는다.
    Pseudonyms { table: Pseudonyms },
    /// 제안(만들 때와 바뀔 때마다 통째로 — 같은 id의 마지막 줄이 지금 값이다). 화면에는 `proposal`·`proposal_update`
    /// 이벤트로 따로 나간다.
    Proposal {
        turn: u32,
        proposal: Box<StoredProposal>,
    },
}

/// 파일에서 읽어 낸 대화
#[derive(Debug, Clone)]
pub struct Loaded {
    pub id: Uuid,
    pub owner: Uuid,
    pub owner_name: String,
    pub title: String,
    pub fingerprint: String,
    pub settings: AiAssistantSpec,
    /// 대화를 만든 API 토큰(세션이면 없음)
    pub token: Option<Uuid>,
    pub created: u64,
    pub updated: u64,
    pub seq: u64,
    pub turn: u32,
    /// API 기록(자르기를 적용한 지금 꼴)
    pub history: Vec<Value>,
    pub events: Vec<AiSeqEvent>,
    pub pseudonyms: Pseudonyms,
    /// 마지막 `sent` 머리
    pub last_head: Option<Value>,
    /// 마지막 차례가 `turn_end` 없이 끝났다(데몬이 도중에 내려감) — 그 차례가 시작할 때의 API 기록 길이
    pub open_turn: Option<usize>,
    /// 제안(id → 지금 값)
    pub proposals: BTreeMap<String, StoredProposal>,
}

impl Loaded {
    /// 근거 번호의 마지막(`e{n}`)과 아는 근거 id
    pub fn evidence(&self) -> (u32, BTreeSet<String>) {
        let ids: BTreeSet<String> = self
            .events
            .iter()
            .filter_map(|e| match &e.event {
                AiEvent::Evidence { evidence } => Some(evidence.id.clone()),
                _ => None,
            })
            .collect();
        let last = ids
            .iter()
            .filter_map(|id| id.strip_prefix('e')?.parse::<u32>().ok())
            .max()
            .unwrap_or(0);
        (last, ids)
    }
}

fn private_dir(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn private_file(path: &Path, create_new: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.append(true);
    if create_new {
        options.create_new(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

pub fn conversations_dir(dir: &Path) -> PathBuf {
    dir.join("conversations")
}

pub fn conversation_path(dir: &Path, owner: Uuid, id: Uuid) -> PathBuf {
    conversations_dir(dir)
        .join(owner.to_string())
        .join(format!("{id}.jsonl"))
}

/// 새 대화 파일을 만든다(디렉터리 0700, 파일 0600).
pub fn create(dir: &Path, owner: Uuid, id: Uuid) -> io::Result<(PathBuf, File)> {
    private_dir(dir)?;
    private_dir(&conversations_dir(dir))?;
    let path = conversation_path(dir, owner, id);
    private_dir(path.parent().expect("has a parent"))?;
    let file = private_file(&path, true)?;
    Ok((path, file))
}

/// 있는 대화 파일을 덧붙이기로 연다.
pub fn open(path: &Path) -> io::Result<File> {
    private_file(path, false)
}

pub fn append(file: &mut File, line: &Line) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(line).map_err(io::Error::other)?;
    bytes.push(b'\n');
    file.write_all(&bytes)
}

/// 대화 id로 파일을 찾는다(사용자 디렉터리를 훑는다): (경로, 주인)
pub fn find(dir: &Path, id: Uuid) -> Option<(PathBuf, Uuid)> {
    let name = format!("{id}.jsonl");
    for user in fs::read_dir(conversations_dir(dir)).ok()?.flatten() {
        let Ok(owner) = user.file_name().to_string_lossy().parse::<Uuid>() else {
            continue;
        };
        let path = user.path().join(&name);
        if path.is_file() {
            return Some((path, owner));
        }
    }
    None
}

/// 이 노드의 대화 파일들(`user`가 있으면 그 사용자 것만): (경로, 주인, 대화 id)
pub fn list(dir: &Path, user: Option<Uuid>) -> Vec<(PathBuf, Uuid, Uuid)> {
    let mut found = Vec::new();
    let Ok(users) = fs::read_dir(conversations_dir(dir)) else {
        return found;
    };
    for entry in users.flatten() {
        let Ok(owner) = entry.file_name().to_string_lossy().parse::<Uuid>() else {
            continue;
        };
        if user.is_some_and(|u| u != owner) {
            continue;
        }
        let Ok(files) = fs::read_dir(entry.path()) else {
            continue;
        };
        for file in files.flatten() {
            let name = file.file_name().to_string_lossy().into_owned();
            if let Some(id) = name
                .strip_suffix(".jsonl")
                .and_then(|s| s.parse::<Uuid>().ok())
            {
                found.push((file.path(), owner, id));
            }
        }
    }
    found
}

/// 파일의 줄들(하나씩 읽는다 — 파일 전체를 메모리에 올리지 않는다). 끝의 덜 쓰인 줄(데몬이 쓰다 내려감)과 모르는
/// 판의 줄은 건너뛴다. 풀지 못한 줄이 있었으면 다 읽고 나서(버려질 때) 그 수를 경고로 남긴다 — 줄이 조용히 빠지면 대화의
/// 일부(제안·가명 표)가 없는 채로 보인다(리뷰 2).
fn lines(path: &Path) -> io::Result<Lines> {
    Ok(Lines {
        raw: BufReader::new(File::open(path)?).lines(),
        path: path.to_path_buf(),
        unreadable: 0,
    })
}

struct Lines {
    raw: io::Lines<BufReader<File>>,
    path: PathBuf,
    /// JSON으로(이 판의 줄로) 풀지 못한 줄 수
    unreadable: usize,
}

impl Iterator for Lines {
    type Item = Line;

    fn next(&mut self) -> Option<Line> {
        loop {
            let raw = self.raw.next()?.ok()?;
            match serde_json::from_str::<Line>(&raw) {
                Ok(line) if line.v == VERSION => return Some(line),
                Ok(_) => {}
                Err(_) => self.unreadable += 1,
            }
        }
    }
}

impl Drop for Lines {
    fn drop(&mut self) {
        if self.unreadable > 0 {
            tracing::warn!(
                file = %self.path.display(),
                lines = self.unreadable,
                "skipped conversation lines that could not be parsed"
            );
        }
    }
}

/// 목록에 쓰는 대화 요약([`summarize`]) — 대화를 메모리에 올리지 않고 파일을 한 번 훑어 만든다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub id: Uuid,
    pub owner: Uuid,
    pub owner_name: String,
    pub title: String,
    pub token: Option<Uuid>,
    pub created: u64,
    pub updated: u64,
    pub tokens: u64,
    pub tool_calls: u32,
    pub fallback_used: bool,
    /// 제안마다 지금 상태와 만료 시각(만료는 읽을 때 판정한다)
    pub proposals: Vec<(orbivisor_types::ai::AiProposalState, u64)>,
}

/// 대화 파일의 머리(첫 줄)만 읽는다: (대화 id, 주인, 만든 토큰). 파일을 끝까지 읽지 않는다.
pub fn header(path: &Path) -> io::Result<(Uuid, Uuid, Option<Uuid>)> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "not a conversation file");
    let mut first = String::new();
    BufReader::new(File::open(path)?).read_line(&mut first)?;
    match serde_json::from_str::<Line>(&first).map(|l| l.record) {
        Ok(Record::Meta {
            id, owner, token, ..
        }) => Ok((id, owner, token)),
        _ => Err(bad()),
    }
}

/// 대화 파일을 한 번 훑어 목록용 요약을 만든다(줄을 하나씩 읽고 버린다 — 기록을 쌓지 않는다).
pub fn summarize(path: &Path) -> io::Result<Summary> {
    let mut lines = lines(path)?;
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "not a conversation file");
    let first = lines.next().ok_or_else(bad)?;
    let Record::Meta {
        id,
        owner,
        owner_name,
        title,
        token,
        ..
    } = first.record
    else {
        return Err(bad());
    };
    let mut summary = Summary {
        id,
        owner,
        owner_name,
        title,
        token,
        created: first.time,
        updated: first.time,
        tokens: 0,
        tool_calls: 0,
        fallback_used: false,
        proposals: Vec::new(),
    };
    let mut proposals: BTreeMap<String, (orbivisor_types::ai::AiProposalState, u64)> =
        BTreeMap::new();
    for line in lines {
        summary.updated = summary.updated.max(line.time);
        match line.record {
            Record::Event { event, .. } => match event {
                AiEvent::Usage { usage } => summary.tokens += usage.counted(),
                AiEvent::ToolCall { .. } => summary.tool_calls += 1,
                AiEvent::Notice { code, .. } if code == "fallback" => summary.fallback_used = true,
                _ => {}
            },
            Record::Proposal { proposal, .. } => {
                let view = proposal.view;
                proposals.insert(view.id, (view.state, view.expires));
            }
            _ => {}
        }
    }
    summary.proposals = proposals.into_values().collect();
    Ok(summary)
}

/// 대화 파일을 읽는다. 첫 줄이 `meta`가 아니면 오류다.
pub fn load(path: &Path) -> io::Result<Loaded> {
    let mut lines = lines(path)?;
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "not a conversation file");
    let first = lines.next().ok_or_else(bad)?;
    let Record::Meta {
        id,
        owner,
        owner_name,
        title,
        fingerprint,
        settings,
        token,
    } = first.record
    else {
        return Err(bad());
    };
    let mut loaded = Loaded {
        id,
        owner,
        owner_name,
        title,
        fingerprint,
        settings: *settings,
        token,
        created: first.time,
        updated: first.time,
        seq: first.seq,
        turn: 0,
        history: Vec::new(),
        events: Vec::new(),
        pseudonyms: Pseudonyms::default(),
        last_head: None,
        open_turn: None,
        proposals: BTreeMap::new(),
    };
    for line in lines {
        loaded.seq = loaded.seq.max(line.seq);
        loaded.updated = loaded.updated.max(line.time);
        match line.record {
            Record::Meta { .. } => {}
            Record::Event { turn, event } => {
                loaded.turn = loaded.turn.max(turn);
                match &event {
                    AiEvent::TurnStart { .. } => loaded.open_turn = Some(loaded.history.len()),
                    AiEvent::TurnEnd { .. } => loaded.open_turn = None,
                    _ => {}
                }
                loaded.events.push(AiSeqEvent {
                    seq: line.seq,
                    event,
                });
            }
            Record::ApiMessage { message, .. } => loaded.history.push(message),
            Record::Cut { keep, .. } => loaded.history.truncate(keep),
            Record::Sent { head, .. } => {
                if head.is_some() {
                    loaded.last_head = head;
                }
            }
            Record::Pseudonyms { table } => loaded.pseudonyms = table,
            Record::Proposal { proposal, .. } => {
                loaded.proposals.insert(proposal.view.id.clone(), *proposal);
            }
        }
    }
    Ok(loaded)
}

/// 이 대화에서 공급자에 보낸 요청 몸들(보낸 차례대로). 너무 크면 오래된 것부터 뺀다(`truncated`).
///
/// 파일을 한 번 훑어 요청마다 "그때의 API 기록"을 메시지 번호로만 적어 두고, 몸은 **끝에서부터** 만들다가
/// [`MAX_SENT_BYTES`]에 이르면 멈춘다 — 큰 대화에서 호출마다 기록 전체를 되풀이해 만들지 않는다. 파일을 읽으므로
/// 부르는 쪽이 `spawn_blocking`에서 부른다.
pub fn sent_bodies(path: &Path) -> io::Result<(Vec<Value>, bool)> {
    // 붙인 메시지 모두(자른 것도)와 그 크기, 지금 기록(메시지 번호), 요청마다 (머리 번호, 그때의 기록)
    let mut all: Vec<(Value, usize)> = Vec::new();
    let mut history: Vec<usize> = Vec::new();
    let mut heads: Vec<(Value, usize)> = Vec::new();
    let mut requests: Vec<(Option<usize>, Vec<usize>)> = Vec::new();
    for line in lines(path)? {
        match line.record {
            Record::ApiMessage { message, .. } => {
                let size = message.to_string().len();
                history.push(all.len());
                all.push((message, size));
            }
            Record::Cut { keep, .. } => history.truncate(keep),
            Record::Sent {
                head: new,
                messages,
                ..
            } => {
                if let Some(head) = new {
                    let size = head.to_string().len();
                    heads.push((head, size));
                }
                let sent = history[..messages.min(history.len())].to_vec();
                requests.push((heads.len().checked_sub(1), sent));
            }
            _ => {}
        }
    }
    let size_of = |(head, sent): &(Option<usize>, Vec<usize>)| {
        head.map_or(2, |h| heads[h].1) + sent.iter().map(|m| all[*m].1 + 1).sum::<usize>()
    };
    let mut total = 0;
    let mut keep_from = requests.len();
    for (i, request) in requests.iter().enumerate().rev() {
        total += size_of(request);
        if total > MAX_SENT_BYTES && i + 1 < requests.len() {
            break;
        }
        keep_from = i;
    }
    let truncated = keep_from > 0;
    let bodies = requests[keep_from..]
        .iter()
        .map(|(head, sent)| {
            let mut body = head.map_or_else(|| serde_json::json!({}), |h| heads[h].0.clone());
            body["messages"] = Value::Array(sent.iter().map(|m| all[*m].0.clone()).collect());
            body
        })
        .collect();
    Ok((bodies, truncated))
}

// ---- 사용량 ----

#[derive(Debug, Default, Serialize, Deserialize)]
struct UsageFile {
    v: u8,
    /// 사용자 → 셈한 토큰(입력 + 캐시 쓰기 입력 + 출력)
    users: BTreeMap<Uuid, u64>,
}

/// 이 노드의 사용량 장부(오늘 것은 메모리에도 둔다)
pub struct UsageBook {
    dir: PathBuf,
    today: Mutex<(String, BTreeMap<Uuid, u64>)>,
}

impl UsageBook {
    pub fn new(ai_dir: &Path) -> Self {
        Self {
            dir: ai_dir.join("usage"),
            today: Mutex::default(),
        }
    }

    fn path(&self, day: &str) -> PathBuf {
        self.dir.join(format!("{day}.json"))
    }

    fn read_file(&self, day: &str) -> BTreeMap<Uuid, u64> {
        fs::read(self.path(day))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<UsageFile>(&bytes).ok())
            .map(|f| f.users)
            .unwrap_or_default()
    }

    /// 그날 이 노드가 쓴 토큰(사용자별). `day`는 `YYYY-MM-DD`여야 한다(아니면 빈 표 — 경로로 쓰지 않는다).
    pub fn read(&self, day: &str) -> BTreeMap<Uuid, u64> {
        if !is_day(day) {
            return BTreeMap::new();
        }
        let mut today = self.today.locked();
        if today.0 != day {
            if day != day_of(now_ms()) {
                return self.read_file(day);
            }
            *today = (day.to_string(), self.read_file(day));
        }
        today.1.clone()
    }

    /// 모델 호출 하나가 쓴 토큰을 더하고 파일을 고쳐 쓴다(임시 파일 → 이름 바꾸기).
    pub fn add(&self, user: Uuid, tokens: u64) {
        let day = day_of(now_ms());
        let mut today = self.today.locked();
        if today.0 != day {
            *today = (day.clone(), self.read_file(&day));
        }
        *today.1.entry(user).or_default() += tokens;
        let file = UsageFile {
            v: VERSION,
            users: today.1.clone(),
        };
        let write = || -> io::Result<()> {
            private_dir(&self.dir)?;
            let tmp = self.dir.join(format!(".{day}.json.tmp"));
            fs::write(&tmp, serde_json::to_vec(&file).map_err(io::Error::other)?)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
            }
            fs::rename(tmp, self.path(&day))
        };
        if let Err(e) = write() {
            tracing::warn!(error = %e, "cannot write the assistant usage file");
        }
    }
}

fn is_day(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            _ => c.is_ascii_digit(),
        })
}

// ---- 보존 ----

/// 보존 청소(§7): 마지막으로 쓴 지 `retention`보다 오래된 대화 파일, 지워진 사용자의 디렉터리, [`USAGE_DAYS`]일보다
/// 오래된 사용량 파일을 지운다. `keep`(도는 차례가 있는 대화)은 두고, 지운 대화 id를 돌려준다.
pub fn sweep(
    dir: &Path,
    retention: Duration,
    users: &HashSet<Uuid>,
    keep: &HashSet<Uuid>,
    now: SystemTime,
) -> Vec<Uuid> {
    let mut removed = Vec::new();
    for (path, owner, id) in list(dir, None) {
        if keep.contains(&id) {
            continue;
        }
        let old = fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|at| now.duration_since(at).ok())
            .is_some_and(|age| age > retention);
        if (old || !users.contains(&owner)) && fs::remove_file(&path).is_ok() {
            removed.push(id);
        }
    }
    // 빈 사용자 디렉터리(지워진 사용자·다 지워진 대화)
    if let Ok(entries) = fs::read_dir(conversations_dir(dir)) {
        for entry in entries.flatten() {
            let _ = fs::remove_dir(entry.path());
        }
    }
    let oldest = day_of(
        now.duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
            .saturating_sub(USAGE_DAYS * 86_400_000),
    );
    if let Ok(entries) = fs::read_dir(dir.join("usage")) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(day) = name.strip_suffix(".json")
                && is_day(day)
                && day < oldest.as_str()
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn line(seq: u64, record: Record) -> Line {
        Line {
            v: VERSION,
            seq,
            time: 1_000 + seq,
            record,
        }
    }

    fn meta(id: Uuid, owner: Uuid) -> Record {
        Record::Meta {
            id,
            owner,
            owner_name: "alice".into(),
            title: "why".into(),
            fingerprint: "f".into(),
            settings: Box::default(),
            token: None,
        }
    }

    #[test]
    fn days_and_times() {
        assert_eq!(day_of(0), "1970-01-01");
        assert_eq!(day_of(1_796_169_600_000), "2026-12-02");
        assert_eq!(
            rfc3339(1_796_169_600_000 + 3_723_000),
            "2026-12-02T01:02:03Z"
        );
        assert!(is_day("2026-12-02"));
        for bad in ["2026-12-2", "../../etc/x", "2026/12/02", ""] {
            assert!(!is_day(bad), "{bad}");
        }
    }

    /// 파일은 0600·디렉터리는 0700이고, 덧붙인 줄을 다시 읽으면 화면 기록과 API 기록(자르기 적용)이 나온다. 끝의 덜 쓰인
    /// 줄은 건너뛴다.
    #[test]
    fn a_conversation_file_is_private_append_only_and_reloads() {
        let dir = tempfile::tempdir().unwrap();
        let ai = dir.path().join("ai");
        let (owner, id) = (Uuid::now_v7(), Uuid::now_v7());
        let (path, mut file) = create(&ai, owner, id).unwrap();
        assert_eq!(path, conversation_path(&ai, owner, id));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&path), 0o600);
            assert_eq!(mode(path.parent().unwrap()), 0o700);
            assert_eq!(mode(&conversations_dir(&ai)), 0o700);
        }
        // 같은 id로 다시 만들지 못한다.
        assert!(create(&ai, owner, id).is_err());
        let user = json!({ "role": "user", "content": "q1" });
        let answer = json!({ "role": "assistant", "content": [{ "type": "text", "text": "a1" }] });
        let records = vec![
            meta(id, owner),
            Record::Event {
                turn: 1,
                event: AiEvent::TurnStart { turn: 1 },
            },
            Record::ApiMessage {
                turn: 1,
                message: user.clone(),
            },
            Record::Sent {
                turn: 1,
                head: Some(json!({ "model": "m", "system": "s" })),
                messages: 1,
            },
            Record::ApiMessage {
                turn: 1,
                message: answer.clone(),
            },
            Record::Event {
                turn: 1,
                event: AiEvent::TurnEnd {
                    stop_reason: "end_turn".into(),
                },
            },
            Record::Event {
                turn: 2,
                event: AiEvent::TurnStart { turn: 2 },
            },
            Record::ApiMessage {
                turn: 2,
                message: json!({ "role": "user", "content": "q2" }),
            },
            Record::Sent {
                turn: 2,
                head: None,
                messages: 3,
            },
            Record::Cut { turn: 2, keep: 2 },
        ];
        for (i, record) in records.into_iter().enumerate() {
            append(&mut file, &line(i as u64 + 1, record)).unwrap();
        }
        file.write_all(b"{\"v\":1,\"seq\":99,\"ti").unwrap();
        let before = fs::read(&path).unwrap();

        let loaded = load(&path).unwrap();
        assert_eq!((loaded.id, loaded.owner), (id, owner));
        assert_eq!(loaded.seq, 10);
        assert_eq!(loaded.turn, 2);
        assert_eq!(loaded.history, vec![user.clone(), answer.clone()]);
        assert_eq!(loaded.events.len(), 3);
        assert_eq!(loaded.events[0].seq, 2);
        // 둘째 차례는 `turn_end`가 없다 — 그 차례가 시작할 때의 길이
        assert_eq!(loaded.open_turn, Some(2));
        assert_eq!(
            loaded.last_head,
            Some(json!({ "model": "m", "system": "s" }))
        );

        // 보낸 몸: 자르기 전의 기록 그대로(둘째 요청은 머리를 앞 것에서)
        let (bodies, truncated) = sent_bodies(&path).unwrap();
        assert!(!truncated);
        assert_eq!(bodies.len(), 2);
        assert_eq!(
            bodies[0],
            json!({ "model": "m", "system": "s", "messages": [user] })
        );
        assert_eq!(bodies[1]["messages"].as_array().unwrap().len(), 3);
        assert_eq!(bodies[1]["system"], "s");

        // 다시 열어 덧붙여도 앞부분은 그대로다.
        let mut again = open(&path).unwrap();
        append(&mut again, &line(11, Record::Cut { turn: 2, keep: 0 })).unwrap();
        assert!(fs::read(&path).unwrap().starts_with(&before));

        assert_eq!(find(&ai, id), Some((path.clone(), owner)));
        assert_eq!(find(&ai, Uuid::now_v7()), None);
        assert_eq!(list(&ai, Some(owner)), vec![(path.clone(), owner, id)]);
        assert!(list(&ai, Some(Uuid::now_v7())).is_empty());
    }

    #[test]
    fn usage_adds_up_per_user_and_day() {
        let dir = tempfile::tempdir().unwrap();
        let book = UsageBook::new(dir.path());
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let today = day_of(now_ms());
        assert!(book.read(&today).is_empty());
        book.add(a, 10);
        book.add(a, 5);
        book.add(b, 7);
        assert_eq!(book.read(&today), BTreeMap::from([(a, 15), (b, 7)]));
        // 다시 띄워도 파일에서 읽는다.
        let book = UsageBook::new(dir.path());
        assert_eq!(book.read(&today)[&a], 15);
        book.add(a, 1);
        assert_eq!(book.read(&today)[&a], 16);
        assert!(book.read("1999-01-01").is_empty());
        assert!(book.read("../x").is_empty());
    }

    #[test]
    fn the_sweep_removes_old_conversations_deleted_users_and_old_usage() {
        let dir = tempfile::tempdir().unwrap();
        let ai = dir.path();
        let (alive, gone) = (Uuid::now_v7(), Uuid::now_v7());
        let mut ids = Vec::new();
        for owner in [alive, alive, gone] {
            let id = Uuid::now_v7();
            let (_, mut file) = create(ai, owner, id).unwrap();
            append(&mut file, &line(1, meta(id, owner))).unwrap();
            ids.push(id);
        }
        fs::create_dir_all(ai.join("usage")).unwrap();
        fs::write(ai.join("usage/2020-01-01.json"), b"{}").unwrap();
        let today = day_of(now_ms());
        fs::write(ai.join(format!("usage/{today}.json")), b"{}").unwrap();

        let users = HashSet::from([alive]);
        // 지금: 지워진 사용자의 대화와 오래된 사용량 파일만
        let removed = sweep(
            ai,
            Duration::from_secs(86_400),
            &users,
            &HashSet::new(),
            SystemTime::now(),
        );
        assert_eq!(removed, vec![ids[2]]);
        assert!(!conversations_dir(ai).join(gone.to_string()).exists());
        assert!(!ai.join("usage/2020-01-01.json").exists());
        assert!(ai.join(format!("usage/{today}.json")).exists());

        // 이틀 뒤: 보존을 넘긴 대화(도는 것은 둔다)
        let later = SystemTime::now() + Duration::from_secs(2 * 86_400);
        let keep = HashSet::from([ids[0]]);
        let removed = sweep(ai, Duration::from_secs(86_400), &users, &keep, later);
        assert_eq!(removed, vec![ids[1]]);
        assert!(find(ai, ids[0]).is_some());
    }

    /// 풀지 못한 줄은 건너뛰되 센다(버려질 때 경고로 남는다). 모르는 판의 줄은 세지 않는다.
    #[test]
    fn unreadable_lines_are_skipped_and_counted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.jsonl");
        let (id, owner) = (Uuid::new_v4(), Uuid::new_v4());
        let good = |seq| serde_json::to_string(&line(seq, meta(id, owner))).unwrap();
        let mut newer = serde_json::to_value(line(3, meta(id, owner))).unwrap();
        newer["v"] = json!(VERSION + 1);
        let text = format!(
            "{}\nnot json at all\n{newer}\n{{\"v\":1,\"seq\":4,\"time\":1,\"type\":\"nonsense\"}}\n{}\n{{\"v\":1,\"se",
            good(1),
            good(5)
        );
        std::fs::write(&path, text).unwrap();
        let mut read = lines(&path).unwrap();
        let seqs: Vec<u64> = read.by_ref().map(|l| l.seq).collect();
        assert_eq!(seqs, [1, 5]);
        // 글 한 줄, 모르는 종류의 줄, 덜 쓰인 끝 줄 — 모르는 판의 줄(셋째)은 아니다.
        assert_eq!(read.unreadable, 3);
    }
}
