//! qemu-guest-agent 줄 규약: 요청 `{"execute": "...", "arguments": {...}, "id"?: ...}` 한 줄, 답 `{"return": ...}` 또는
//! `{"error": {"class", "desc"}}` 한 줄. 0xFF 바이트는 "앞서 받다 만 것을 버려라"는 뜻이다(호스트가 `guest-sync-delimited`
//! 앞에 보낸다). `guest-sync-delimited`의 답 앞에는 에이전트가 0xFF를 쓴다.

use serde_json::{Value, json};

/// 구분 바이트(qemu-ga `QGA_SENTINEL_BYTE`)
pub const DELIMITER: u8 = 0xFF;
/// 요청 한 줄의 상한. 호스트 파일 복원이 1 MiB 날 바이트를 base64로 한 줄에 보내므로(약 1.34 MiB) 2 MiB다.
/// 넘으면 그 줄을 버리고 오류로 답한다.
pub const MAX_REQUEST_BYTES: usize = 2 << 20;
/// 답 한 줄의 상한(호스트 `qga::MAX_REPLY_BYTES`와 같음). 넘는 답은 오류로 바꾼다.
pub const MAX_REPLY_BYTES: usize = 1 << 20;

// 게스트가 보내는 값의 상한(호스트 orbivisor-types `guest.rs`와 같음, 설계 §9.1)
/// 문자열 하나(바이트, 글자 경계에서 자름)
pub const MAX_STRING: usize = 256;
/// NIC 수
pub const MAX_NICS: usize = 64;
/// NIC 하나의 주소 수
pub const MAX_ADDRESSES: usize = 32;
/// 파일 시스템 수
pub const MAX_FILESYSTEMS: usize = 64;
/// 상위 프로세스 수
pub const MAX_PROCESSES: usize = 10;

/// 받은 줄 하나
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Request(Vec<u8>),
    /// [`MAX_REQUEST_BYTES`]를 넘은 줄(내용은 버렸다)
    TooLong,
}

/// 바이트 흐름을 줄로 자른다. 0xFF를 만나면 받다 만 줄을 버린다.
#[derive(Debug, Default)]
pub struct LineReader {
    buf: Vec<u8>,
    overflow: bool,
}

impl LineReader {
    pub fn feed(&mut self, data: &[u8]) -> Vec<Line> {
        let mut out = Vec::new();
        for &b in data {
            match b {
                DELIMITER => {
                    self.buf.clear();
                    self.overflow = false;
                }
                b'\n' => {
                    if std::mem::take(&mut self.overflow) {
                        out.push(Line::TooLong);
                    } else if !self.buf.iter().all(u8::is_ascii_whitespace) {
                        out.push(Line::Request(std::mem::take(&mut self.buf)));
                    }
                    self.buf.clear();
                }
                _ if self.overflow => {}
                _ if self.buf.len() >= MAX_REQUEST_BYTES => {
                    self.buf = Vec::new();
                    self.overflow = true;
                }
                _ => self.buf.push(b),
            }
        }
        out
    }
}

/// 명령의 오류 답
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CmdError {
    pub class: &'static str,
    pub desc: String,
}

impl CmdError {
    pub fn generic(desc: impl Into<String>) -> Self {
        Self {
            class: "GenericError",
            desc: desc.into(),
        }
    }

    /// 모르는 명령(qemu-ga와 같은 class)
    pub fn not_found(cmd: &str) -> Self {
        Self {
            class: "CommandNotFound",
            desc: format!("The command {cmd} has not been found"),
        }
    }

    /// 정책이나 얼린 상태가 막은 명령(qemu-ga 문구)
    pub fn disabled(cmd: &str, why: &str) -> Self {
        Self::generic(format!("The command {cmd} has been disabled: {why}"))
    }

    /// 이 운영체제에서 내지 않는 명령
    pub fn unsupported(cmd: &str) -> Self {
        Self::generic(format!(
            "The command {cmd} is unsupported on {}",
            std::env::consts::OS
        ))
    }

    /// 인자가 없거나 틀림(qemu-ga 문구)
    pub fn param(name: &str) -> Self {
        Self::generic(format!("Invalid parameter '{name}'"))
    }
}

/// 읽은 요청
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub execute: String,
    /// 없으면 빈 객체
    pub arguments: Value,
    /// 있으면 답에 그대로 붙인다(qemu-ga와 같음).
    pub id: Option<Value>,
}

pub fn parse_request(line: &[u8]) -> Result<Request, CmdError> {
    let v: Value = serde_json::from_slice(line)
        .map_err(|e| CmdError::generic(format!("JSON parse error: {e}")))?;
    let Value::Object(mut obj) = v else {
        return Err(CmdError::generic("Expected a JSON object"));
    };
    let execute = match obj.remove("execute") {
        Some(Value::String(s)) => s,
        _ => return Err(CmdError::generic("Missing or invalid 'execute'")),
    };
    let arguments = match obj.remove("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(a @ Value::Object(_)) => a,
        Some(_) => return Err(CmdError::generic("Invalid 'arguments': expected an object")),
    };
    Ok(Request {
        execute,
        arguments,
        id: obj.remove("id"),
    })
}

/// 답 한 줄(끝 줄바꿈 포함). `delimited`면 앞에 0xFF를 붙인다. [`MAX_REPLY_BYTES`]를 넘는 답은 오류 답으로 바꾼다.
pub fn encode(result: Result<Value, CmdError>, id: Option<&Value>, delimited: bool) -> Vec<u8> {
    let make = |result: Result<Value, CmdError>| {
        let mut msg = match result {
            Ok(v) => json!({ "return": v }),
            Err(e) => json!({ "error": { "class": e.class, "desc": e.desc } }),
        };
        if let Some(id) = id {
            msg["id"] = id.clone();
        }
        msg.to_string()
    };
    let mut line = make(result);
    if line.len() > MAX_REPLY_BYTES {
        line = make(Err(CmdError::generic(format!(
            "the reply is over {MAX_REPLY_BYTES} bytes"
        ))));
    }
    let mut out = Vec::with_capacity(line.len() + 2);
    if delimited {
        out.push(DELIMITER);
    }
    out.extend_from_slice(line.as_bytes());
    out.push(b'\n');
    out
}

/// 문자열을 [`MAX_STRING`] 바이트로 글자 경계에서 자른다.
pub fn cap(s: impl Into<String>) -> String {
    let mut s = s.into();
    if s.len() > MAX_STRING {
        let mut end = MAX_STRING;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(s: &str) -> Line {
        Line::Request(s.as_bytes().to_vec())
    }

    #[test]
    fn lines_are_split_and_the_delimiter_drops_a_partial_line() {
        let mut r = LineReader::default();
        assert_eq!(r.feed(b"{\"a\"").len(), 0);
        // 0xFF가 받다 만 `{"a"`를 버린다.
        let mut data = vec![DELIMITER];
        data.extend_from_slice(b"{\"x\":1}\n\n  \n{\"y\"");
        assert_eq!(r.feed(&data), [req("{\"x\":1}")]);
        assert_eq!(r.feed(b":2}\n"), [req("{\"y\":2}")]);
    }

    #[test]
    fn an_overlong_line_is_dropped_once_and_the_next_line_works() {
        let mut r = LineReader::default();
        let big = vec![b'a'; MAX_REQUEST_BYTES + 10];
        assert!(r.feed(&big).is_empty());
        assert_eq!(r.feed(b"tail\n{}\n"), [Line::TooLong, req("{}")]);
        // 0xFF는 넘친 상태도 지운다.
        assert!(r.feed(&big).is_empty());
        assert_eq!(r.feed(&[DELIMITER, b'{', b'}', b'\n']), [req("{}")]);
    }

    #[test]
    fn requests_are_parsed() {
        let r = parse_request(br#"{"execute":"guest-ping","id":"x1"}"#).unwrap();
        assert_eq!(r.execute, "guest-ping");
        assert_eq!(r.arguments, json!({}));
        assert_eq!(r.id, Some(json!("x1")));
        let r = parse_request(br#"{"execute":"guest-sync","arguments":{"id":5}}"#).unwrap();
        assert_eq!(r.arguments["id"], 5);
        for bad in [
            &b"not json"[..],
            b"[1]",
            b"{\"arguments\":{}}",
            b"{\"execute\":1}",
            b"{\"execute\":\"x\",\"arguments\":[1]}",
        ] {
            let e = parse_request(bad).unwrap_err();
            assert_eq!(e.class, "GenericError", "{bad:?}");
        }
    }

    #[test]
    fn replies_carry_the_id_and_the_delimiter() {
        let id = json!(7);
        let out = encode(Ok(json!(42)), Some(&id), true);
        assert_eq!(out[0], DELIMITER);
        let v: Value = serde_json::from_slice(&out[1..]).unwrap();
        assert_eq!(v, json!({ "return": 42, "id": 7 }));
        assert_eq!(*out.last().unwrap(), b'\n');
        let out = encode(Err(CmdError::not_found("x")), None, false);
        let v: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["error"]["class"], "CommandNotFound");
    }

    #[test]
    fn an_overlong_reply_becomes_an_error() {
        let out = encode(Ok(json!("a".repeat(MAX_REPLY_BYTES))), None, false);
        assert!(out.len() < 200);
        let v: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["error"]["class"], "GenericError");
    }

    #[test]
    fn strings_are_capped_on_a_char_boundary() {
        assert_eq!(cap("abc"), "abc");
        let s = cap("가".repeat(200)); // 600바이트
        assert!(s.len() <= MAX_STRING && s.len() > MAX_STRING - 3);
        assert!(s.chars().all(|c| c == '가'));
    }
}
