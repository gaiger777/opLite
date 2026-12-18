//! 감사 로그의 해시 사슬(계획 127-1). 줄마다 `seq`(1씩 늘어남)·`prev`(앞 줄의 해시, 사슬 첫 줄은 `""`)·`hash`를 둔다.
//!
//! 해시는 **쓴 바이트 그대로**를 덮는다: `hash` 없이 직렬화한 줄 `B`(끝이 `}`)의 SHA-256(소문자 16진)을 `B`의 끝 `}` 앞에
//! `,"hash":"…"`로 붙여 쓴다. 확인은 줄 끝의 `,"hash":"<64자>"}`를 떼어 `}`로 되돌린 바이트를 해시한다 — 다시 직렬화하지
//! 않으므로 뒤 판이 칸을 더해도 옛 확인기가 맞게 확인한다. 확인([`ChainVerifier`])은 API와 서버 없는 CLI가 함께 쓴다.

use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::audit::AuditEntry;

/// 감사 로그 파일 이름(회전한 것은 `audit.log.1`, `.2`… — 수가 클수록 오래됨)
pub const LOG_FILE_NAME: &str = "audit.log";
/// 줄 끝의 해시 칸 앞부분
const HASH_PREFIX: &[u8] = b",\"hash\":\"";
/// 해시 칸 전체 길이: `,"hash":"` + 64자 + `"}`
const HASH_SUFFIX_LEN: usize = HASH_PREFIX.len() + 64 + 2;
/// 보고에 담는 문제의 최대 수(넘는 것은 `problem_count`로만 센다)
pub const MAX_PROBLEMS: usize = 50;

/// 바이트의 SHA-256(소문자 16진)
pub fn sha256_hex(bytes: &[u8]) -> String {
    data_encoding::HEXLOWER.encode(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref())
}

/// 항목에 사슬 칸(`seq`·`prev`)을 넣고 해시를 붙인 줄(줄바꿈 없음)을 돌려준다. `entry.hash`도 채운다.
pub fn seal(entry: &mut AuditEntry, seq: u64, prev: String) -> serde_json::Result<String> {
    entry.seq = Some(seq);
    entry.prev = Some(prev);
    entry.hash = None;
    let body = serde_json::to_string(entry)?;
    let hash = sha256_hex(body.as_bytes());
    let line = format!("{},\"hash\":\"{hash}\"}}", &body[..body.len() - 1]);
    entry.hash = Some(hash);
    Ok(line)
}

/// 줄의 사슬 칸만(확인은 다른 칸을 보지 않는다)
#[derive(Deserialize)]
struct Links {
    seq: Option<u64>,
    prev: Option<String>,
}

/// 줄 하나를 가른 것
#[derive(Debug, PartialEq, Eq)]
pub enum ChainLine {
    /// 사슬 줄: 적힌 해시(`hash`)와 바이트로 다시 센 해시가 같은지(`intact`)
    Chained {
        seq: u64,
        prev: String,
        hash: String,
        intact: bool,
    },
    /// 해시 없는 JSON 줄(사슬 전의 옛 줄)
    Unchained,
    /// JSON 객체가 아닌 줄
    Unparsable,
}

/// 줄 하나(끝 줄바꿈 없이)를 가른다.
pub fn classify(line: &[u8]) -> ChainLine {
    let links = serde_json::from_slice::<Links>(line);
    let n = line.len();
    let suffix = n > HASH_SUFFIX_LEN
        && line.ends_with(b"\"}")
        && &line[n - HASH_SUFFIX_LEN..n - HASH_SUFFIX_LEN + HASH_PREFIX.len()] == HASH_PREFIX;
    let hex = &line[n.saturating_sub(66)..n.saturating_sub(2)];
    match links {
        Ok(Links {
            seq: Some(seq),
            prev: Some(prev),
        }) if suffix && hex.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) => {
            let mut body = line[..n - HASH_SUFFIX_LEN].to_vec();
            body.push(b'}');
            let hash = String::from_utf8_lossy(hex).into_owned();
            ChainLine::Chained {
                seq,
                prev,
                intact: sha256_hex(&body) == hash,
                hash,
            }
        }
        Ok(_) => ChainLine::Unchained,
        Err(_) => ChainLine::Unparsable,
    }
}

/// 노드가 Raft 노드 상태(`NodeStatus.audit`)에 남기는 닻: 이 노드의 감사 사슬 머리(1분마다, 바뀌었을 때만)와 지난 확인.
/// 다른 노드에 남으므로 그 노드의 root가 로그를 통째로 다시 써도 닻과 어긋난다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AuditAnchor {
    /// 디스크에 쓴(fsync한) 마지막 줄의 `seq`
    pub seq: u64,
    /// 그 줄의 해시
    pub hash: String,
    /// 이 닻을 적은 때(유닉스 밀리초)
    pub at: u64,
    /// 노드가 자기 로그 전체를 마지막으로 확인한 때(유닉스 밀리초, 켤 때와 1시간마다). 아직 없으면 0
    #[serde(default)]
    pub checked_at: u64,
    /// 마지막 확인에서 사슬이 깨졌으면 그 까닭(경보 `audit_chain_broken`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub broken: Option<String>,
}

/// 사슬 문제의 종류
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ChainProblemKind {
    /// 줄 내용이 해시와 맞지 않거나(고침) 앞 줄과의 연결이 어긋남(앞 줄을 바꿔 넣음)
    Modified,
    /// `seq`가 건너뜀 — 줄이 지워짐
    Missing,
    /// `seq`가 거꾸로 감 — 순서가 바뀜
    Reordered,
    /// 사슬 중간의 해시 없는 줄 — 끼워 넣음
    Inserted,
    /// 사슬 중간의 JSON이 아닌 줄
    Unparsable,
    /// 사슬 중간에서 새 사슬이 시작됨(`prev`가 빈 줄) — 앞 기록을 버렸을 수 있음
    Restarted,
    /// 로그가 닻(`NodeStatus.audit`)보다 짧음 — 꼬리를 잘라 냄
    Truncated,
    /// 닻의 `seq` 줄의 해시가 닻과 다름 — 다시 씀
    AnchorMismatch,
}

/// 사슬 문제 하나
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ChainProblem {
    /// 파일 이름(`audit.log.2`). 닻 문제는 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub file: Option<String>,
    /// 파일 안의 줄 번호(1부터). 닻 문제는 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub line: Option<u64>,
    /// 그 줄의 `seq`(사슬 줄일 때)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub seq: Option<u64>,
    pub kind: ChainProblemKind,
    /// 영어 설명
    pub message: String,
}

/// 사슬 확인 결과
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ChainReport {
    /// 사슬 줄 수
    pub entries: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub first_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub last_seq: Option<u64>,
    /// 마지막 사슬 줄의 해시
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(nullable = false))]
    pub last_hash: Option<String>,
    /// 사슬 앞의 해시 없는 옛 줄 수(업그레이드 전 기록 — 문제가 아니다)
    pub unchained: u64,
    /// 가장 오래된 줄의 앞 줄이 회전으로 지워짐(정상 — 그 앞은 확인할 수 없다)
    pub starts_after_rotation: bool,
    /// 찾은 문제(앞 [`MAX_PROBLEMS`]개)
    pub problems: Vec<ChainProblem>,
    /// 찾은 문제의 전체 수
    pub problem_count: u64,
}

impl ChainReport {
    /// 문제가 하나라도 있다.
    pub fn broken(&self) -> bool {
        self.problem_count > 0
    }

    /// 경보·감사 항목에 넣을 한 줄 요약
    pub fn summary(&self) -> Option<String> {
        let first = self.problems.first()?;
        let place = match (&first.file, first.line) {
            (Some(f), Some(l)) => format!(" ({f}:{l})"),
            _ => String::new(),
        };
        Some(if self.problem_count > 1 {
            format!(
                "{}{place} and {} more problems",
                first.message,
                self.problem_count - 1
            )
        } else {
            format!("{}{place}", first.message)
        })
    }
}

/// 줄을 오래된 것부터 받아 사슬을 확인한다.
pub struct ChainVerifier {
    anchor: Option<(u64, String)>,
    /// 닻의 `seq` 줄을 같은 해시로 보았다.
    anchor_found: bool,
    report: ChainReport,
    /// 사슬의 마지막 줄(`seq`, 적힌 해시)
    last: Option<(u64, String)>,
    /// 사슬 시작 전에 본 줄이 있다.
    before_chain: bool,
}

impl ChainVerifier {
    /// `anchor`(`seq`, 해시)가 있으면 로그가 그 줄을 같은 해시로 담는지(회전으로 지워졌으면 괜찮다)도 본다.
    pub fn new(anchor: Option<(u64, String)>) -> Self {
        Self {
            anchor,
            anchor_found: false,
            report: ChainReport::default(),
            last: None,
            before_chain: false,
        }
    }

    fn problem(
        &mut self,
        file: &str,
        line: u64,
        seq: Option<u64>,
        kind: ChainProblemKind,
        message: String,
    ) {
        self.report.problem_count += 1;
        if self.report.problems.len() < MAX_PROBLEMS {
            self.report.problems.push(ChainProblem {
                file: (!file.is_empty()).then(|| file.to_string()),
                line: (line > 0).then_some(line),
                seq,
                kind,
                message,
            });
        }
    }

    /// 파일 `file`의 `number`번째 줄(1부터, 끝 줄바꿈 없이). 빈 줄은 건너뛴다.
    pub fn line(&mut self, file: &str, number: u64, bytes: &[u8]) {
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return;
        }
        use ChainProblemKind as K;
        let started = self.last.is_some();
        let (seq, prev, hash, intact) = match classify(bytes) {
            ChainLine::Chained {
                seq,
                prev,
                hash,
                intact,
            } => (seq, prev, hash, intact),
            // 사슬 전의 옛 줄(망가진 옛 줄도 옛 기록이다)
            ChainLine::Unchained | ChainLine::Unparsable if !started => {
                self.report.unchained += 1;
                self.before_chain = true;
                return;
            }
            ChainLine::Unchained => {
                let m = "an entry without a hash inside the chain".to_string();
                return self.problem(file, number, None, K::Inserted, m);
            }
            ChainLine::Unparsable => {
                let m = "a line that is not an audit entry inside the chain".to_string();
                return self.problem(file, number, None, K::Unparsable, m);
            }
        };
        if !intact {
            let m = format!("entry {seq} does not match its hash");
            self.problem(file, number, Some(seq), K::Modified, m);
        }
        match self.last.take() {
            None if prev.is_empty() => {}
            None if self.before_chain => {
                let m = format!(
                    "entry {seq} follows entries without a hash; the chain start is missing"
                );
                self.problem(file, number, Some(seq), K::Missing, m);
            }
            None => self.report.starts_after_rotation = true,
            Some((last, _)) if prev.is_empty() => {
                let m = format!("a new chain starts at entry {seq} after entry {last}");
                self.problem(file, number, Some(seq), K::Restarted, m);
            }
            Some((last, last_hash)) if prev != last_hash || seq != last + 1 => {
                let (kind, m) = if seq > last + 1 {
                    let gap = seq - last - 1;
                    (
                        K::Missing,
                        format!("{gap} entries missing between entry {last} and entry {seq}"),
                    )
                } else if seq <= last {
                    (
                        K::Reordered,
                        format!("entry {seq} comes after entry {last}"),
                    )
                } else {
                    (
                        K::Modified,
                        format!("entry {seq} does not link to entry {last}"),
                    )
                };
                self.problem(file, number, Some(seq), kind, m);
            }
            Some(_) => {}
        }
        if let Some((a, h)) = &self.anchor
            && *a == seq
            && *h == hash
        {
            self.anchor_found = true;
        }
        let r = &mut self.report;
        r.entries += 1;
        r.first_seq.get_or_insert(seq);
        r.last_seq = Some(seq);
        r.last_hash = Some(hash.clone());
        self.last = Some((seq, hash));
    }

    /// 닻과 견주고 결과를 돌려준다.
    pub fn finish(mut self) -> ChainReport {
        if let Some((seq, hash)) = self.anchor.take() {
            let first = self.report.first_seq;
            match self.report.last_seq {
                Some(last) if last < seq => {
                    let m = format!("the log ends at entry {last} but entry {seq} was anchored");
                    self.problem("", 0, Some(seq), ChainProblemKind::Truncated, m);
                }
                None => {
                    let m = format!("the log has no chained entries but entry {seq} was anchored");
                    self.problem("", 0, Some(seq), ChainProblemKind::Truncated, m);
                }
                // 닻 줄이 회전으로 지워졌으면 확인할 수 없다(정상).
                Some(_) if first.is_some_and(|f| f > seq) => {}
                Some(_) if !self.anchor_found => {
                    let short = &hash[..hash.len().min(12)];
                    let m = format!("entry {seq} differs from the anchored hash {short}…");
                    self.problem("", 0, Some(seq), ChainProblemKind::AnchorMismatch, m);
                }
                Some(_) => {}
            }
        }
        self.report
    }

    /// 파일 하나를 줄마다 넣는다. `newest`면 끝의 줄바꿈 없는 조각(쓰는 중인 줄)은 건너뛴다.
    pub fn read(&mut self, name: &str, reader: impl Read, newest: bool) -> io::Result<()> {
        let mut reader = BufReader::new(reader);
        let mut buf = Vec::new();
        let mut number = 0;
        loop {
            buf.clear();
            if reader.read_until(b'\n', &mut buf)? == 0 {
                return Ok(());
            }
            number += 1;
            let complete = buf.last() == Some(&b'\n');
            if !complete && newest {
                return Ok(());
            }
            let line = buf.strip_suffix(b"\n").unwrap_or(&buf);
            self.line(name, number, line);
        }
    }
}

/// 줄들(오래된 것부터)을 확인한다. 각 줄은 (파일 이름, 줄 번호, 바이트)다.
pub fn verify_lines<'a>(
    lines: impl IntoIterator<Item = (&'a str, u64, &'a [u8])>,
    anchor: Option<(u64, String)>,
) -> ChainReport {
    let mut v = ChainVerifier::new(anchor);
    for (file, number, bytes) in lines {
        v.line(file, number, bytes);
    }
    v.finish()
}

/// 디렉터리의 감사 로그 파일(`audit.log`, `audit.log.N`)을 오래된 것부터. 지금 파일이 없어도 회전한 것은 돌려준다.
pub fn log_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let prefix = format!("{LOG_FILE_NAME}.");
    let mut files: Vec<(usize, PathBuf)> = Vec::new();
    for item in std::fs::read_dir(dir)? {
        let item = item?;
        let name = item.file_name();
        let Some(name) = name.to_str() else { continue };
        let n = if name == LOG_FILE_NAME {
            Some(0)
        } else {
            name.strip_prefix(&prefix).and_then(|n| n.parse().ok())
        };
        if let Some(n) = n {
            files.push((n, item.path()));
        }
    }
    files.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
    Ok(files.into_iter().map(|(_, p)| p).collect())
}

/// 파일들(오래된 것부터)을 확인한다. 마지막 파일의 줄바꿈 없는 끝 조각은 쓰는 중인 줄로 보고 건너뛴다.
pub fn verify_files(files: &[PathBuf], anchor: Option<(u64, String)>) -> io::Result<ChainReport> {
    let mut v = ChainVerifier::new(anchor);
    for (i, path) in files.iter().enumerate() {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let file = match std::fs::File::open(path) {
            Ok(f) => f,
            // 읽는 사이에 회전으로 지워졌다.
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        v.read(&name, file, i + 1 == files.len())?;
    }
    Ok(v.finish())
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;
    use crate::audit::AuditAuth;

    fn entry(action: &str) -> AuditEntry {
        AuditEntry {
            id: Uuid::now_v7(),
            time: 1_000,
            node: "n1".into(),
            user: Some("alice".into()),
            user_id: None,
            role: None,
            auth: AuditAuth::Session,
            ip: "127.0.0.1".into(),
            method: "POST".into(),
            path: "/vms".into(),
            action: action.into(),
            target: None,
            status: 201,
            duration_ms: 1,
            detail: None,
            outcome: None,
            task: None,
            folders: Vec::new(),
            seq: None,
            prev: None,
            hash: None,
        }
    }

    /// `n`줄짜리 사슬(`seq` `from`부터, 첫 줄의 prev는 `prev`)
    fn chain(from: u64, n: u64, prev: &str) -> Vec<String> {
        let mut prev = prev.to_string();
        (from..from + n)
            .map(|seq| {
                let mut e = entry(&format!("a{seq}"));
                let line = seal(&mut e, seq, prev.clone()).unwrap();
                prev = e.hash.unwrap();
                line
            })
            .collect()
    }

    fn verify(lines: &[String], anchor: Option<(u64, String)>) -> ChainReport {
        verify_lines(
            lines
                .iter()
                .enumerate()
                .map(|(i, l)| ("audit.log", i as u64 + 1, l.as_bytes())),
            anchor,
        )
    }

    fn kinds(r: &ChainReport) -> Vec<ChainProblemKind> {
        r.problems.iter().map(|p| p.kind).collect()
    }

    fn hash_of(line: &str) -> String {
        match classify(line.as_bytes()) {
            ChainLine::Chained { hash, .. } => hash,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_sealed_line_parses_back_and_hashes_its_bytes() {
        let mut e = entry("x");
        let line = seal(&mut e, 7, "ab".into()).unwrap();
        assert!(line.ends_with(&format!(",\"hash\":\"{}\"}}", e.hash.as_ref().unwrap())));
        let back: AuditEntry = serde_json::from_str(&line).unwrap();
        assert_eq!(back, e);
        assert_eq!(
            classify(line.as_bytes()),
            ChainLine::Chained {
                seq: 7,
                prev: "ab".into(),
                hash: e.hash.clone().unwrap(),
                intact: true
            }
        );
        // 옛 줄(사슬 칸 없음)은 쓰지 않는다.
        let json = serde_json::to_value(entry("x")).unwrap();
        assert!(
            json.get("seq").is_none() && json.get("prev").is_none() && json.get("hash").is_none()
        );
        assert_eq!(classify(b"{\"id\":1}"), ChainLine::Unchained);
        assert_eq!(classify(b"not json"), ChainLine::Unparsable);
    }

    /// 뒤 판이 더한 칸도 다시 직렬화하지 않으므로 맞다.
    #[test]
    fn unknown_fields_of_a_newer_writer_still_verify() {
        let body = r#"{"seq":1,"prev":"","future":{"b":[1,2]},"z":"가"}"#;
        let hash = sha256_hex(body.as_bytes());
        let line = format!("{},\"hash\":\"{hash}\"}}", &body[..body.len() - 1]);
        let r = verify(&[line], None);
        assert!(!r.broken(), "{r:?}");
        assert_eq!((r.entries, r.first_seq, r.last_seq), (1, Some(1), Some(1)));
    }

    #[test]
    fn an_intact_chain_is_ok() {
        let lines = chain(1, 5, "");
        let r = verify(&lines, Some((3, hash_of(&lines[2]))));
        assert!(!r.broken(), "{r:?}");
        assert_eq!((r.entries, r.first_seq, r.last_seq), (5, Some(1), Some(5)));
        assert_eq!(r.last_hash, Some(hash_of(&lines[4])));
        assert!(!r.starts_after_rotation);
        assert_eq!(r.summary(), None);
    }

    #[test]
    fn an_edited_line_is_modified() {
        let mut lines = chain(1, 4, "");
        lines[1] = lines[1].replace("\"alice\"", "\"mallory\"");
        let r = verify(&lines, None);
        assert_eq!(kinds(&r), [ChainProblemKind::Modified]);
        let p = &r.problems[0];
        assert_eq!(
            (p.file.as_deref(), p.line, p.seq),
            (Some("audit.log"), Some(2), Some(2))
        );
        assert_eq!(
            r.summary().unwrap(),
            "entry 2 does not match its hash (audit.log:2)"
        );
    }

    #[test]
    fn deleted_lines_are_missing() {
        let mut lines = chain(1, 6, "");
        lines.drain(2..4);
        let r = verify(&lines, None);
        assert_eq!(kinds(&r), [ChainProblemKind::Missing]);
        assert_eq!(
            r.problems[0].message,
            "2 entries missing between entry 2 and entry 5"
        );
        assert_eq!(r.problems[0].line, Some(3));
    }

    #[test]
    fn swapped_lines_are_reordered() {
        let mut lines = chain(1, 5, "");
        lines.swap(1, 2);
        let r = verify(&lines, None);
        assert!(kinds(&r).contains(&ChainProblemKind::Reordered), "{r:?}");
    }

    #[test]
    fn an_inserted_line_without_a_hash_and_garbage_are_problems() {
        let mut lines = chain(1, 4, "");
        lines.insert(2, serde_json::to_string(&entry("forged")).unwrap());
        lines.insert(4, "garbage".into());
        let r = verify(&lines, None);
        assert_eq!(
            kinds(&r),
            [ChainProblemKind::Inserted, ChainProblemKind::Unparsable]
        );
        // 가짜 줄을 사슬로 끼워 넣어도(해시를 새로 셈) 다음 줄과 이어지지 않는다.
        let mut lines = chain(1, 3, "");
        let mut fake = entry("forged");
        let fake = seal(&mut fake, 2, hash_of(&lines[0])).unwrap();
        lines.insert(1, fake);
        let r = verify(&lines, None);
        assert_eq!(kinds(&r), [ChainProblemKind::Reordered]);
    }

    #[test]
    fn a_shortened_log_is_truncated_against_the_anchor() {
        let lines = chain(1, 5, "");
        let anchor = Some((5, hash_of(&lines[4])));
        let r = verify(&lines[..3], anchor.clone());
        assert_eq!(kinds(&r), [ChainProblemKind::Truncated]);
        assert_eq!(r.problems[0].file, None);
        assert_eq!(
            r.problems[0].message,
            "the log ends at entry 3 but entry 5 was anchored"
        );
        assert_eq!(
            kinds(&verify(&[], anchor.clone())),
            [ChainProblemKind::Truncated]
        );
        // 꼬리를 자르고 새 줄로 다시 채워도(해시를 모두 새로 셈) 닻의 해시와 어긋난다.
        let mut fixed = lines[..3].to_vec();
        let mut prev = hash_of(&lines[2]);
        for seq in 4..=6 {
            let mut e = entry(&format!("b{seq}"));
            fixed.push(seal(&mut e, seq, prev).unwrap());
            prev = e.hash.unwrap();
        }
        assert_eq!(
            kinds(&verify(&fixed, anchor)),
            [ChainProblemKind::AnchorMismatch]
        );
    }

    #[test]
    fn a_rotated_start_is_normal_but_a_start_after_old_lines_is_not() {
        let lines = chain(1, 6, "");
        // 앞 두 줄이 든 파일이 회전으로 지워졌다. 닻이 지워진 줄이어도 괜찮다.
        let r = verify(&lines[2..], Some((1, hash_of(&lines[0]))));
        assert!(!r.broken(), "{r:?}");
        assert!(r.starts_after_rotation);
        assert_eq!(r.first_seq, Some(3));
        // 옛 줄 뒤에 사슬이 처음부터(prev "") 시작하면 정상이고 옛 줄은 센다.
        let legacy = serde_json::to_string(&entry("old")).unwrap();
        let mut with_legacy = vec![legacy.clone(), "broken old line".into(), legacy.clone()];
        with_legacy.extend(lines.iter().cloned());
        let r = verify(&with_legacy, None);
        assert!(!r.broken() && !r.starts_after_rotation, "{r:?}");
        assert_eq!((r.unchained, r.entries), (3, 6));
        // 옛 줄 뒤에 사슬 중간부터 시작하면 사슬의 앞이 지워졌다.
        let mut cut = vec![legacy];
        cut.extend(lines[2..].iter().cloned());
        assert_eq!(kinds(&verify(&cut, None)), [ChainProblemKind::Missing]);
    }

    #[test]
    fn a_new_chain_in_the_middle_is_restarted() {
        let mut lines = chain(1, 3, "");
        lines.extend(chain(1, 2, ""));
        assert_eq!(kinds(&verify(&lines, None)), [ChainProblemKind::Restarted]);
    }

    #[test]
    fn problems_are_capped_but_counted() {
        let mut lines = chain(1, 2, "");
        lines.extend((0..80).map(|_| "x".to_string()));
        let r = verify(&lines, None);
        assert_eq!((r.problems.len(), r.problem_count), (MAX_PROBLEMS, 80));
        assert!(r.summary().unwrap().ends_with("and 79 more problems"));
    }

    #[test]
    fn files_are_read_oldest_first_and_a_partial_tail_is_skipped() {
        let tmp = std::env::temp_dir().join(format!("opl-chain-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&tmp).unwrap();
        let lines = chain(1, 7, "");
        let text = |l: &[String]| l.iter().map(|l| format!("{l}\n")).collect::<String>();
        std::fs::write(tmp.join("audit.log.10"), text(&lines[..2])).unwrap();
        std::fs::write(tmp.join("audit.log.2"), text(&lines[2..4])).unwrap();
        std::fs::write(tmp.join("audit.log.1"), text(&lines[4..6])).unwrap();
        // 지금 파일 끝은 쓰는 중인 조각이다.
        std::fs::write(tmp.join("audit.log"), format!("{}\n{{\"seq\":8,", lines[6])).unwrap();
        std::fs::write(tmp.join("other.txt"), "x").unwrap();
        let files = log_files(&tmp).unwrap();
        let names: Vec<_> = files
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap().to_string())
            .collect();
        assert_eq!(
            names,
            ["audit.log.10", "audit.log.2", "audit.log.1", "audit.log"]
        );
        let r = verify_files(&files, Some((7, hash_of(&lines[6])))).unwrap();
        assert!(!r.broken(), "{r:?}");
        assert_eq!(r.entries, 7);
        // 오래된 파일의 같은 조각은 문제다.
        std::fs::write(
            tmp.join("audit.log.1"),
            format!("{}\n{}\n{{\"seq\":", lines[4], lines[5]),
        )
        .unwrap();
        let r = verify_files(&files, None).unwrap();
        assert_eq!(kinds(&r), [ChainProblemKind::Unparsable]);
        assert_eq!(r.problems[0].file.as_deref(), Some("audit.log.1"));
        assert_eq!(r.problems[0].line, Some(3));
        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
